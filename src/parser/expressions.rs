// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

use super::{
    AmpHead, Level, LexItem, Parser, Parts, Type, Value, diagnostic_format, v_block, v_if, v_loop,
    v_set,
};
use crate::data::{DefType, Deps};

/// loft#1961 — the parser's backstop behind [`crate::limits::LIMIT`]: the deepest expression
/// tree a body may hold, `Span` wrappers counted, so that the passes after it — which may
/// double a tree's depth by their rewrites — stay inside [`crate::limits::TREE_DEPTH`].  An
/// expression within the 300 levels the parser counts stays far inside it; this catches only a
/// shape the count does not see.
pub(crate) const SCOPE_TREE_EDGE: usize = crate::limits::TREE_DEPTH / 2;

/// @PLN86 2.4 — the leftmost base variable of a field/index LHS: `s.heading` /
/// `v[i]` / `a.b.c` all descend through the `OpGet*` chain (the base is arg 0) to
/// the root `s` / `v` / `a`.  `None` when the base is not rooted in a variable.
fn lhs_root_var(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Var(slot) => Some(*slot),
        Value::Call(_, args) => args.first().and_then(lhs_root_var),
        _ => None,
    }
}

/// P194 helper — extract the host reference and base position from
/// the leftmost `OpGet*` leaf of a tuple-typed field read.  Returns
/// `(host_ref, first_element_position)` where `first_element_position`
/// equals `host_field_pos + element_offset[0]`.  For nested-tuple
/// reads, recurses into the inner `Value::Tuple`.
pub(crate) fn leaf_tuple_lhs(v: &Value) -> Option<(Value, i32)> {
    // Plan-07 phase 1: unspan() so wraps on `.` (step 1.12) don't
    // hide the field-read shape of the tuple-LHS.
    match v.unspan() {
        Value::Call(_, args) if args.len() >= 2 => {
            if let Value::Int(p) = &args[1] {
                Some((args[0].clone(), *p))
            } else {
                None
            }
        }
        // A link-word member's read, `OpRefFromChildRec(OpGetField(host, pos, kt))` (`@C182`).
        Value::Call(_, args) if args.len() == 1 => leaf_tuple_lhs(&args[0]),
        Value::Tuple(inner) if !inner.is_empty() => leaf_tuple_lhs(&inner[0]),
        // An `S?` member's read (`@FR-L-Null-Tag`): its tag asked, then the payload in its slot.
        Value::If(_, present, _) => match present.unspan() {
            Value::Call(_, args) => args.first().and_then(leaf_tuple_lhs),
            _ => None,
        },
        _ => None,
    }
}

/// The value an uncomputable result takes in a slot of type `tp` whose range is `spec` —
/// the one place that chooses between the two rules `@FR-E-Uncomp` and `@FR-E-Uncomp-NN`.
///
/// @FR-E-Uncomp answers **null**, and that is the answer wherever the slot can hold one:
/// `null` says "this did not happen", which is what an overflow or a divide by zero is.
/// @FR-E-Uncomp-NN is the completion for a slot that CANNOT hold null — it takes the
/// type's DEFAULT instead, the value it would have had if nobody had assigned.
///
/// Which of the two applies is decided by the WRAPPER, not by the width spelling, and
/// that is the whole content of this function: `integer limit(0,255)?` and `u8?` are the
/// same range and the same nullability, so they take the same answer.  Read off the two
/// range paths separately they did not — the `limit(…)` spelling asked `Type::Optional`
/// and the narrow ALIAS asked nothing at all, so a `u8?` overflow answered `0` where the
/// rule requires null and `??`, the documented recovery, was inert on it (D-op-8).
/// A local's slot is a full i64, and `OpRangeDefault` passes `i64::MIN`
/// through untouched, so the null reaches a narrow FIELD as the field store's own
/// sentinel rather than as a number.
///
/// The non-nullable ANSWER is not decided here: `IntegerSpec::default_value` is its one
/// home, shared with `data::to_default` and the native generator.
/// Does the slot this store TARGETS hold null?
///
/// The one home for a question `Type::Optional` on a write target cannot answer, because it
/// means two different things there.  For a variable or a field it is the DECLARED
/// nullability and the answer.  For an ELEMENT it is not: `(N-Domain)` makes an index
/// expression nullable for the MISS, so `v[i]` on a NON-nullable `vector<u8>` presents its
/// target as `u8?` — *"this read may miss"* wearing the spelling of *"this slot holds null"*.
///
/// `parent` is what the place is read out of, so a collection there carries the DECLARED
/// element type and `Type::content` is the existing home that unwraps it: `vector<u8>` says
/// no, `vector<u8?>` says yes, and everything that is not a collection falls back to the
/// target's own wrapper.
///
/// Bounding the store seam by the target's `Optional`
/// looked right and wrote the null sentinel into a non-null `vector<u8>` element, which the
/// store flattened to `0` — measured in published `hex_field`, where `255` became `0`.
pub(crate) fn target_holds_null(target: &Type, parent: &Type) -> bool {
    // `&τ` first: `AssignPlace::parent_tp` is documented as `&S` for a write inside a
    // `&`-parameter, and the referent is what carries the element type.  Missing this peel
    // read a `&vector<u8>` as "not a collection" and fell through to the target's own
    // wrapper — which for an element write is the out-of-bounds one — so published `assets`
    // wrote a fully-opaque alpha of `255` into a non-null `vector<u8>` and got `null`.
    let parent = match parent {
        Type::RefVar(inner) => inner.as_ref(),
        other => other,
    };
    if crate::parser::vectors::is_collection(parent) {
        matches!(parent.content(), Type::Optional(_))
    } else {
        matches!(target, Type::Optional(_))
    }
}

/// The slot a value written to a place of type `target` is stored into, as the integer
/// range checks see it.
///
/// @FR-B-Ref-Uniform — a value written to a `&τ` link or a `&τ` parameter is stored into the
/// linked slot, whose type is `τ`: `c = c + 10` through a `&u8` is the store `w = w + 10`
/// into the `u8`, so `(I-Narrow)` refuses it and a compound step past the range takes the
/// slot's default, exactly as for the variable.  A `source` that is itself a link is a
/// repoint (`c = &other`) or a link copy, not a write through `c`, and keeps the link type.
/// Only an integer is peeled, because the range question exists only for an integer; every
/// other scalar written through a link meets the same type-change check the variable meets.
pub(crate) fn linked_store_target<'a>(target: &'a Type, source: &Type) -> &'a Type {
    match target.base() {
        Type::RefVar(inner)
            if matches!(inner.base(), Type::Integer(_))
                && !matches!(source.base(), Type::RefVar(_)) =>
        {
            inner
        }
        _ => target,
    }
}

fn uncomputable_default(nullable: bool, spec: &crate::data::IntegerSpec) -> i64 {
    // @FR-E-Uncomp-NN, @FR-N-Reserve, C127 — a DECLARED narrow range has no null in its
    // non-nullable form, so a value that does not fit takes the type's DEFAULT whatever that
    // range does with the storage width.  `limit(-100, 100) size(1)` leaves 55 codes unused
    // and `limit(-128, 127) size(1)` leaves none, and that arithmetic is not something the
    // author did: before C127 the first answered null and the second `0`, so widening a range
    // for an unrelated reason flipped an overflow from detectable to silent.
    //
    // Two families keep @C85's in-band sentinel:
    //
    //   * a NULLABLE slot, which has a null by declaration;
    //   * the plain `integer` and `i32` TEMPLATES, whose reserved code lies OUTSIDE the range
    //     they report (`[i64::MIN + 1, MAX]`, `[i32::MIN + 1, MAX]`).  That is what makes
    //     their sentinel a real absence rather than a code that decodes to a number: it is
    //     not a value of the type, and no widening of the declaration can make it one.
    //
    // ⚠ Asked with the template predicates and NOT through `non_null_reads_null`, which is
    // the same two clauses behind an early `if self.not_null { return false }`.  The two
    // questions differ on exactly that flag: `not_null` is a claim about the SLOT, and every
    // non-nullable struct field's spec carries it, while this asks what the REPRESENTATION
    // keeps a code for — and a field declared `c: i32` still has the range
    // `[i32::MIN + 1, MAX]`, so `i32::MIN` is still spare in its bytes.  Routed through
    // `non_null_reads_null` for one build, the `i32` FIELD answered `0` while its local and
    // its element answered null: the disagreement `@FR-N-Reserve` settles, reopened from the other side
    // (`1030-compound-range-both-spellings`).
    if nullable || spec.is_wide_template() || spec.is_signed32_template() {
        i64::MIN
    } else {
        spec.default_value()
    }
}

/// The DECLARED range of a store target, and the default a value outside it
/// takes: `(lo, hi, default)`.  The default is `uncomputable_default`'s; this function
/// answers only which range applies.
///
/// `None` when the question does not arise — the target declares no range of its own (the
/// plain `integer` / i32 templates), or it is not an integer at all.
///
/// ⚠ **It answers the `limit(lo, hi)` spelling and NOT the narrow ALIASES.** It returns `None`
/// the moment `forced_size` is set, which is exactly what `u8` / `i8` / `u16` / `i16` / `u32`
/// are — so a caller reaching for this to guard a narrow width silently guards nothing, with
/// no error to notice. [`Parser::compound_range`] is the one that partitions both, and is what
/// a caller wanting *"whatever range this target declares, however it was spelled"* must use.
/// Measured: a guard written against this function claimed no store at all until it was
/// switched (@PLN152 step 2).
fn declared_range(tp: &Type, nullable: bool) -> Option<(i64, i64, i64)> {
    let Type::Integer(spec) = tp.base() else {
        return None;
    };
    if spec.is_wide_template() || spec.is_signed32_template() {
        return None;
    }
    // The `limit(lo, hi)` spelling, and a NULLABLE narrow alias.
    //
    // A NON-NULLABLE narrow ALIAS (`u8`/`i8`/`u16`/`i16`/`i32`, which is what `forced_size`
    // marks) is already guarded at COMPILE time — storing a plain integer into one is an
    // error demanding `as u8` — so a runtime default there would be redundant where the
    // check holds and WRONG where it does not: it fired 24 times inside the stdlib's own
    // `i8` stores and handed them `-128`.  Neither half of that reasoning survives the `?`.
    // The compile-time check does not fire (@FR-I-Narrow-Opt makes the narrowing implicit
    // and CHECKED for a nullable target), and the slot has a reserved edge a value can land
    // on — so this is the seam that has to bound it (@FR-N-Reserve).
    //
    // `nullable` is the CALLER's answer and not `matches!(tp, Optional(_))`, which is what
    // makes this safe: an element write on a non-null `vector<u8>` presents its target as
    // `u8?` for the out-of-bounds MISS, and bounding that by the usable range wrote the
    // sentinel into a slot that cannot hold one.  `target_holds_null` is the one home.
    if spec.forced_size.is_some() && !nullable {
        return None;
    }
    // @FR-N-Reserve — a nullable narrow slot's bound is its USABLE range: the sentinel is a
    // value of the type, so a `u8?` is `0..=254`.  `usable_*` answers the
    // declared bound unchanged for every non-nullable spec and for every width with a spare
    // code, so passing `nullable` here only adds the case that reserves an edge.
    let lo = i64::from(spec.usable_min(nullable));
    let hi = spec.usable_max(nullable);
    // @FR-E-Uncomp / @FR-E-Uncomp-NN — `uncomputable_default` is the one home for which
    // of the two applies, shared with the compound path.  The default is NOT the range's
    // floor: `lo` is zero for `u8` and so looked right, while an `i16` answered `-32768`
    // and an `i32` `-2147483647` — in range, type-correct, and as unrelated to the
    // computation as a wrapped value would be.
    Some((lo, hi, uncomputable_default(nullable, spec)))
}

/// The base variable at the root of an lvalue access chain, or `u16::MAX` if the
/// chain does not bottom out in a plain variable.  A field/element access lowers to
/// `Call(op, [inner, …])` whose FIRST argument is the object being accessed
/// (`s.a.b[i]` → `Call(idx, [Call(f_b, [Call(f_a, [Var(s), …]), …]), i])`), so the
/// base is found by walking `args[0]` to the leaf `Var`.  The const check uses this to
/// find which binding a component write (`p.x = …`, `p[i] = …`) mutates THROUGH, so a
/// write through a value-const binding can be rejected at its root.
pub(crate) fn lhs_base_var(v: &Value, data: &crate::parser::Data) -> u16 {
    match v.unspan() {
        Value::Var(nr) => *nr,
        // Exactly two `if`s reach the left of an assignment, and both name their place through
        // the THEN arm.  The variant-field guard — `if tag(c) ∈ declaring { c } else
        // { null }` — carries the receiver there, and a bare-variable NULL DISCHARGE carries
        // its SUBJECT there (`v?.x = …`, whose else arm is the type's default instead of the
        // sentinel).  The subject is what a write through the discharge reaches on the path
        // that reaches anything, so resolving to it is what keeps `const` binding through
        // `h.i?.x = …`: while this answered "no variable at all", `validate_write` had no base
        // to check and mutated a `const` parameter in silence.
        Value::If(_, then, _) => lhs_base_var(then, data),
        // …and a discharge whose subject is NOT a bare variable binds it to a temp inside an
        // `ncc`/`ncr` block instead.  Only a discharge block is seen through: a
        // `fn_ref_field_read` / `tuple_unbox` block is a different question, and answering it
        // here would be guessing.
        // A field of an OPEN instance (`Parser::TV_FIELD`, deferred to each monomorph) is the
        // other spelling of `OpGetField`: its receiver is the place it projects from, so a
        // write through a `const` parameter is refused as the concrete field write is
        // (`@FR-Const-Value`).
        Value::Block(bl) if bl.name == crate::parser::Parser::TV_FIELD => bl
            .operators
            .get(2)
            .map_or(u16::MAX, |r| lhs_base_var(r, data)),
        Value::Block(_) => {
            null_discharge_subject(v, data).map_or(u16::MAX, |s| lhs_base_var(s, data))
        }
        Value::Call(_, args) if !args.is_empty() => lhs_base_var(&args[0], data),
        _ => u16::MAX,
    }
}

/// The right-hand side `code` binds to `dst`: the statement's own `Set(dst, rhs)`, found
/// through the `Insert` a lowering may wrap it in (the last `Set` to `dst` is the bind).
/// The variables `node` binds to a VALUE — a `Set` whose value is not a bare null pre-init.
fn bound_to_a_value_in(node: &Value, out: &mut Vec<u16>) {
    if let Value::Set(v, value) = node.unspan()
        && !matches!(value.unspan(), Value::Null)
    {
        out.push(*v);
    }
    node.for_each_child(&mut |c| bound_to_a_value_in(c, out));
}

fn bound_rhs(code: &Value, dst: u16) -> Option<&Value> {
    match code.unspan() {
        Value::Set(v, rhs) if *v == dst => Some(rhs.as_ref()),
        Value::Insert(ops) => ops.iter().rev().find_map(|o| bound_rhs(o, dst)),
        _ => None,
    }
}

/// The SUBJECT a NULL DISCHARGE was applied to — `e` in `e?`, `e ?? d`, `e ?? return` — when
/// `v` is one, and `None` when it is not.
///
/// ONE home for the shapes the discharge lowering produces, because two questions read it
/// and each used to carry its own matcher: which variable a place ROOTED in a discharge writes
/// through ([`lhs_base_var`], so `const` still binds through `h.i?.x = …`), and which place a
/// discharge that IS the target was reading ([`Parser::peel_place_discharge`], `@FR-E-Asgn-Discharge`).
/// A non-trivial subject is bound to a `__ncc_N` / `ncr_N` temp by the block's own head
/// statement; a bare VARIABLE subject can be read twice for free, so it lowers to a plain `if`
/// with no temp and the subject stands in the then arm — or, where the other arm never answers
/// (`n!`), to that arm's test ahead of the variable.
fn null_discharge_subject<'a>(v: &'a Value, data: &crate::parser::Data) -> Option<&'a Value> {
    match v.unspan() {
        Value::Block(bl) if bl.name == "ncc" || bl.name == "ncr" => {
            match bl.operators.first().map(Value::unspan) {
                Some(Value::Set(_, subject)) => Some(subject),
                // `n!` on a bare variable: the halt where it is absent, then the variable.
                Some(Value::If(..)) => bl
                    .operators
                    .last()
                    .filter(|tail| matches!(tail.unspan(), Value::Var(_))),
                _ => None,
            }
        }
        // The variant-field guard is the other `if` that reaches a left-hand side; its
        // zero-argument null-sentinel ELSE arm is what tells the two apart.  A discharge's else
        // arm is the type's DEFAULT, so the guard is the only `if` this must not claim — its
        // then arm is the receiver, and peeling to it would write through the wrong place.
        //
        // ⚠ Sound on a LEFT-hand side only, where no author's `if` can stand.  A reader of a
        // right-hand side meets every value-`if` an author writes in this same node, and must
        // ask the builder instead (`Parser::bare_variable_discharge`).
        Value::If(_, then, els)
            if !matches!(els.unspan(), Value::Call(d, a)
                if a.is_empty() && data.def(*d).name() == "OpNullRefSentinel") =>
        {
            Some(then)
        }
        _ => None,
    }
}

/// Returns true if `val` contains a `Set(r, _)` node at any depth.
/// Used to find which block statement first assigns an inline-ref temporary.
/// Descent comes from `Value::for_each_child`, the one place that knows the IR
/// tree's shape, so every compound variant is reached and a new one is inherited
/// rather than needing an arm here (A15).  The answer is deliberately the WIDE
/// one: a `Set` at any depth counts, because the first statement that assigns the
/// temporary is the correct null-init insertion point wherever it sits.
fn inline_ref_set_in(val: &Value, r: u16) -> bool {
    val.any_node(&mut |n| matches!(n, Value::Set(v, _) if *v == r))
}

/// P248 — extracted nested-tuple LHS shape for assignment.
///
/// `t.0.1.2 = …` parses to either a single `Value::TupleGet` (depth 1)
/// or a chain of `Block[Set(w_k, …), TupleGet(w_k, idx)]` nodes (depth
/// ≥ 2 — operators.rs case 3 materialises the intermediate reads
/// through work vars).  This struct flattens both shapes so the
/// assignment dispatcher can rewrite them uniformly.
///
/// For `t.0.1 = 99`:
///   - root = t_var_nr
///   - chain = [(w0, 0)]   // w0 = t.0
///   - leaf_idx = 1        // …w0.1 = rhs
///
/// For `t.0 = 99`:
///   - root = t_var_nr
///   - chain = []
///   - leaf_idx = 0
pub(super) struct NestedTupleLhs {
    pub(super) root: u16,
    /// Pairs of `(work_var, index_into_parent)`, ordered root → leaf.
    pub(super) chain: Vec<(u16, u16)>,
    pub(super) leaf_idx: u16,
}

/// Walk a Value that might be a chained tuple read (single `TupleGet`
/// or nested `Block[Set(w, source), TupleGet(w, idx)]`) and return a
/// flattened `NestedTupleLhs`.  Returns `None` for any other shape.
pub(super) fn extract_nested_tuple_lhs(code: &Value) -> Option<NestedTupleLhs> {
    match code.unspan() {
        Value::TupleGet(var_nr, idx) => Some(NestedTupleLhs {
            root: *var_nr,
            chain: vec![],
            leaf_idx: *idx,
        }),
        Value::Block(b) if b.operators.len() == 2 => {
            let (set_op, tail) = (&b.operators[0], &b.operators[1]);
            if let (Value::Set(w_set, source), Value::TupleGet(w_get, leaf_idx)) = (set_op, tail)
                && w_set == w_get
            {
                let inner = extract_nested_tuple_lhs(source)?;
                let mut chain = inner.chain;
                chain.push((*w_set, inner.leaf_idx));
                Some(NestedTupleLhs {
                    root: inner.root,
                    chain,
                    leaf_idx: *leaf_idx,
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Build the assignment IR for `<lhs> = rhs`.  For depth-1 it's a
/// plain `TuplePut(root, leaf_idx, rhs)`.  For depth ≥ 2 we keep the
/// existing Block's `Set` ops (they read intermediates into the same
/// work vars), strip the trailing `TupleGet`, write the leaf via
/// `TuplePut(deepest_w, leaf_idx, rhs)`, then write each intermediate
/// back to its parent in reverse so the modification propagates up
/// to `root`.
pub(super) fn build_nested_tuple_assign(
    orig_code: &Value,
    lhs: &NestedTupleLhs,
    rhs: Value,
) -> Value {
    if lhs.chain.is_empty() {
        return Value::TuplePut(lhs.root, lhs.leaf_idx, Box::new(rhs));
    }
    // Reuse the Set ops the existing Block already emitted (read
    // chain into the same work-var slots).  Strip the trailing
    // TupleGet — we're replacing it with writes.
    let mut ops: Vec<Value> = if let Value::Block(b) = orig_code.unspan() {
        let mut clone = b.operators.clone();
        if matches!(clone.last(), Some(Value::TupleGet(_, _))) {
            clone.pop();
        }
        clone
    } else {
        // Defensive — shouldn't happen since chain.len() >= 1 implies
        // we matched the Block arm above.  Reconstruct the reads.
        let mut prev = lhs.root;
        let mut acc = Vec::with_capacity(lhs.chain.len());
        for (w, idx) in &lhs.chain {
            acc.push(crate::data::v_set(*w, Value::TupleGet(prev, *idx)));
            prev = *w;
        }
        acc
    };
    let last_w = lhs.chain.last().expect("chain non-empty").0;
    // Leaf: write rhs into the deepest work var at leaf_idx.
    ops.push(Value::TuplePut(last_w, lhs.leaf_idx, Box::new(rhs)));
    // Writebacks in reverse — propagate the modified intermediate
    // back up the chain so the change reaches `root`.
    for (k, (w, idx)) in lhs.chain.iter().enumerate().rev() {
        let parent = if k == 0 { lhs.root } else { lhs.chain[k - 1].0 };
        ops.push(Value::TuplePut(parent, *idx, Box::new(Value::Var(*w))));
    }
    crate::data::v_block(ops, Type::Void, "nested_tuple_assign")
}

/// Recursively replace every occurrence of `from` in `into` with a clone
/// of `to`.  Used by the `field += elem` keyed-collection branch to
/// retarget a struct-literal's field-init steps from the LHS field
/// expression onto a freshly-allocated element variable.
/// Does `val` reference `Value::Var(target)` anywhere (a READ of the
/// variable)?  Mirrors `replace_var_in_ir`'s traversal so it covers every `Value`
/// variant soundly.  Used to detect a self-aliasing slice-assign (`v = v[a..b]`),
/// where the materialise-into-iterator would read the same variable it is about
/// to `OpClearVector`.  `Set`/`TuplePut` slots are NOT counted (they are writes,
/// matching the walker) — only `Var(target)` reads.
pub(super) fn ir_mentions_var(val: &Value, target: u16) -> bool {
    match val {
        Value::Var(v) => *v == target,
        Value::Int(_)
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
        | Value::Null => false,
        Value::Call(_, args)
        | Value::CallRef(_, args)
        | Value::Insert(args)
        | Value::Tuple(args)
        | Value::Parallel(args) => args.iter().any(|a| ir_mentions_var(a, target)),
        Value::Block(bl) | Value::Loop(bl) => {
            bl.operators.iter().any(|op| ir_mentions_var(op, target))
        }
        Value::Set(_, body)
        | Value::Return(body)
        | Value::Drop(body)
        | Value::TuplePut(_, _, body)
        | Value::Yield(body) => ir_mentions_var(body, target),
        Value::If(cond, t, f) => {
            ir_mentions_var(cond, target)
                || ir_mentions_var(t, target)
                || ir_mentions_var(f, target)
        }
        Value::Iter(_, a, b, c) => {
            ir_mentions_var(a, target) || ir_mentions_var(b, target) || ir_mentions_var(c, target)
        }
        Value::Span(b) => ir_mentions_var(&b.1, target),
    }
}

/// The type of the tuple `Parser::convert` rebuilt member by member into `code`: a heap member
/// names the copy the rebuild made of it, which the declared type cannot say (loft#3370).
fn converted_members(code: &Value) -> Option<&Type> {
    match code.unspan() {
        Value::Block(b) if b.name == "tuple_convert" => Some(&b.result),
        _ => None,
    }
}

/// The member list of a tuple VALUE: a literal tuple of member reads, or the tuple an unboxed
/// `vector<(…)>` element ends in (`Parser::unbox_tuple_from_dbref`).
fn unboxed_members(code: &mut Value) -> Option<&mut Vec<Value>> {
    match code.unspan_mut() {
        Value::Tuple(ms) => Some(ms),
        Value::Block(b) if b.name == "tuple_unbox" && b.operators.len() == 2 => {
            match b.operators[1].unspan_mut() {
                Value::Tuple(ms) => Some(ms),
                _ => None,
            }
        }
        _ => None,
    }
}

pub(crate) fn substitute_value(into: &mut Value, from: &Value, to: &Value) {
    if into == from {
        *into = to.clone();
        return;
    }
    match into {
        Value::Call(_, args) | Value::CallRef(_, args) => {
            for a in args {
                substitute_value(a, from, to);
            }
        }
        Value::Block(bl) | Value::Loop(bl) => {
            for s in &mut bl.operators {
                substitute_value(s, from, to);
            }
        }
        Value::Insert(steps) => {
            for s in steps {
                substitute_value(s, from, to);
            }
        }
        Value::If(c, t, e) => {
            substitute_value(c, from, to);
            substitute_value(t, from, to);
            substitute_value(e, from, to);
        }
        Value::Set(_, v)
        | Value::Return(v)
        | Value::Drop(v)
        | Value::Yield(v)
        | Value::TuplePut(_, _, v) => substitute_value(v, from, to),
        Value::Iter(_, a, b, c) => {
            substitute_value(a, from, to);
            substitute_value(b, from, to);
            substitute_value(c, from, to);
        }
        Value::Tuple(vs) | Value::Parallel(vs) => {
            for v in vs {
                substitute_value(v, from, to);
            }
        }
        // Plan-07 phase 1 — Span is transparent; recurse into the
        // wrapped node.
        Value::Span(b) => substitute_value(&mut b.1, from, to),
        // Plan-06 spine step 3 — recurse into all child Values.
        // Leaf variants.
        Value::Null
        | Value::Int(_)
        | Value::Enum(_, _)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Long(_)
        | Value::Single(_)
        | Value::Text(_)
        | Value::Var(_)
        | Value::Line(_)
        | Value::Break(_)
        | Value::Continue(_)
        | Value::Keys(_)
        | Value::TupleGet(_, _)
        | Value::FnRef(_, _, _)
        | Value::FnRefDnr(_) => {}
        // Phase 09 phase 00 step 0.7 — codegen-internal.
        Value::RawExpr(_) => {}
    }
}

/// @PLN85 D-own-1 / @C86 — the whole-value VECTOR bind verdict (see
/// `classify_vec_bind`).  @C86: a whole-value heap bind
/// COPIES by contract; aliasing exists only as the post-parse last-use
/// ELISION (`use_analysis::elision_plans` → `scopes::elide_borrows` —
/// the rustc rule, as an optimization).  Projections stay views (#426).
enum VecBind {
    /// `v = v` — the identity: emit nothing (a clear + re-append off the
    /// same storage would free the store the RHS is about to read).
    SelfAssign,
    /// `b = a` — a whole-var vector bind COPIES: give `b` its own store
    /// and deep-copy `a`'s elements (aliasing dangled when `a`'s scope
    /// exited, and left `b` slot-less on first assignment).
    CopyVar,
    /// `af = bx.v` where the base struct OWNS its store (empty deps) —
    /// the #415 whole-value field bind copies like `b = a` (@C86).  A
    /// BORROWED base (non-empty deps) never reaches this verdict: its
    /// field read stays a view so an in-place write-through
    /// (`cells = sc.v; cells[i] = h`) reaches the source (@PLN25 p379).
    /// The owns-vs-borrows split is the `deps` ownership fact — the same
    /// answer `use_analysis::ownership_of` reconstructs post-parse
    /// (Owned ⇒ copy, Borrowed/Join ⇒ view); the parser reads the var's
    /// incrementally-maintained deps because the oracle's whole-body
    /// `Defs` walk does not exist mid-parse.
    CopyOwnedField,
    /// Not a whole-value vector bind: vector INDEX reads (`a = vv[0]`)
    /// and NESTED field reads (`c = o.inner.v`) stay ALIASED until the
    /// store-reuse substrate is fixed (#426 routed forward — widening
    /// the copy freed the source at the read and a 3-deep build into
    /// the recycled store corrupted, `185-nested-boolean-vector`), and
    /// every other RHS shape belongs to a different branch.
    NotABind,
}

/// What the walk that keeps a loop's call buffers apart (`Parser::rotate_loop_retbufs`)
/// carries.
#[derive(Default)]
struct RetbufWalk {
    /// Each buffer that is exchanged, with its second one.
    partners: Vec<(u16, u16)>,
    /// The calls compiler temps hold, by temp.
    held: Vec<(u16, Value)>,
}

impl Parser {
    /// Does this expression hand back storage it did NOT allocate — so a temp bound
    /// to it only NAMES that storage and must not free it?
    ///
    /// The question is about the expression's PRODUCER, so it looks at the call and
    /// not at the value's type: a `vector<T>` from a call and a `vector<T>` from an
    /// allocating cast have the same type and opposite ownership.
    ///
    /// There are two ways to be handed something you do not own, and the ownership
    /// fact lives in a different place for each.
    ///
    /// **A return buffer** (loft#906). A heap-returning function writes its result
    /// into a caller-allocated buffer passed as a hidden trailing `__retbuf`
    /// parameter (the NRVO ABI), so the value it answers IS that buffer — allocated
    /// once at the call site and, inside a loop, reused across every iteration.
    /// Binding it to a temp that owns therefore frees the buffer once per iteration
    /// while its real owner still holds it. The test is the parameter's `hidden`
    /// FLAG, not its name: a function whose tail promotes a work-ref to BE the
    /// buffer has that parameter RENAMED after the variable it promoted (`fn add(v,
    /// x, out)` rather than `…, __retbuf`), so a name test sees a retbuf on one
    /// shape of heap-returning function and not on the other — which is half a fix,
    /// and the half that still crashes.
    ///
    /// **A view of something else's record** (loft#939). `src.items` answers a
    /// projection into `src`'s record, and the synthetic `Set(tmp, src.items)` this
    /// arm builds after the fact bypasses the parse-time vector deep-copy lowering
    /// — the same reason the borrowed-`Var` arm below builds its temp by
    /// element-append instead — so the temp ALIASES that record rather than copying
    /// out of it. Freeing it at scope exit frees the record's owner: the caller's
    /// argument, or a local that outlives the temp's inner scope.
    ///
    /// The fact is the RHS type's own `deps`, which is what the parser already uses
    /// to answer owns-vs-borrows mid-parse (see [`VecBind::CopyOwnedField`]) —
    /// non-empty deps mean the value names storage reached through something else.
    /// It is read from the TYPE rather than from a list of projection opcodes
    /// because a list is a second copy of the same fact, and the projection op a
    /// later change forgets to add to it is exactly the one that then corrupts in
    /// silence. Both the wrapper and the peeled type are asked, so a `vector<T>?`
    /// (`Optional(Vector(…))`) cannot hide its deps behind the `?`.
    ///
    /// The two arms do not overlap: a return buffer's dep is on a HIDDEN parameter
    /// and does not reach the RHS type as a borrow, which is why the first arm
    /// exists and why neither subsumes the other.
    ///
    /// [`VecBind::CopyOwnedField`]: VecBind::CopyOwnedField
    fn borrows_its_storage(data: &crate::data::Data, rhs: &Value, rhs_tp: &Type) -> bool {
        if !rhs_tp.depend().is_empty() || !rhs_tp.base().depend().is_empty() {
            return true;
        }
        let Value::Call(d_nr, _) = rhs.unspan() else {
            return false;
        };
        data.def(*d_nr)
            .attributes()
            .last()
            .is_some_and(|a| a.hidden)
    }

    /// Does a call to `d_nr` return its text through the shared-store bridge — a cdylib text
    /// function, or one that WILL be one?  Such a call writes its result into a destination
    /// the caller hands over, so in value position it needs a temporary to write into.
    ///
    /// @PLN199 A2 — a `use`d library's functions are marked for the bridge after the whole
    /// program is parsed (`native_adopt::probe_and_mark_exports`), and so are the standard
    /// library's compiled bodies (`compiled_stdlib::mark`, named in [`Self::compiled_bridges`]),
    /// so `def.native` is still empty
    /// when the calls to them are parsed: [`text_calls::is_cdylib_text_call`] alone answered
    /// no, the call went unwrapped, and a function whose text it does not own (a field read,
    /// a literal, `"/a/b".basename()`) answered `""` in every value position (loft#773).  A
    /// BUFFERLESS text function that is to be compiled is wrapped too
    /// (`Definition::returns_bufferless_text`); a buffered one already writes into the call's
    /// own work buffer.  When it ends up interpreted, the temporary costs one copy.
    ///
    /// [`text_calls::is_cdylib_text_call`]: crate::text_calls::is_cdylib_text_call
    pub(crate) fn crosses_text_bridge(&self, d_nr: u32) -> bool {
        let def = self.data.def(d_nr);
        let def_body = self.data.body(d_nr);
        crate::text_calls::is_cdylib_text_call(def)
            || (def.returns_bufferless_text(def_body)
                && def.native().is_empty()
                && def.c_sig.is_empty()
                && (self.compiled_bridges.contains(def.name())
                    || (self.library_bridges
                        && def.pub_visible
                        && self.pending_native_compile.iter().any(|dir| {
                            crate::file_access::is_under(def.position().file.as_str(), dir)
                        }))))
    }

    /// @PLN10 — wrap every text-dest native called in *value position* in a
    /// scope-bound work-text temp, so its result lives in a freed local instead
    /// of the never-cleared `stores.scratch` buffer.  Replaces
    /// `Call(native, args)` with `Block([Set(w, native()), Var(w)])` where `w`
    /// is a fresh `work_text` — reusing the proven `set_var` dest-pass for the
    /// inner `Set`.  The two codegen fast paths already dest-pass their shapes
    /// directly, so we skip wrapping a *bare* native that is the value of a
    /// `Set` (set_var) or the appended operand of `OpAppendText`
    /// (try_text_dest_pass) — but still recurse into their sub-arguments.
    pub(super) fn wrap_value_text_dest(&mut self, v: &mut Value) {
        // A text-dest native reached here (not via a fast-path skip) is in
        // value position — recurse into its args (nested natives), then wrap.
        let wrap_here = matches!(
            &*v,
            Value::Call(op, _) if crate::text_calls::is_text_dest_def(self.data.def(*op))
                || self.crosses_text_bridge(*op)
                // @PLN24 arc D — a `#c` binding returning text is a value-position
                // producer like the other two, and needs the same work-text temp.
                || crate::text_calls::is_c_text_call(self.data.def(*op))
        );
        if wrap_here {
            if let Value::Call(_, args) = v {
                for a in args.iter_mut() {
                    self.wrap_value_text_dest(a);
                }
            }
            // Pass-2-only mint (loft#665 piece 2): drawing from the both-pass
            // `__work_N` sequence here would shift every later buffer relative to
            // pass 1.  Its own sequence cannot perturb anyone else's numbering.
            let w = self.vars.work_text_p2(&mut self.lexer);
            let call = std::mem::replace(v, Value::Null);
            *v = v_block(
                vec![v_set(w, call), Value::Var(w)],
                Type::Text(Deps::frame1(w)),
                "synth text dest",
            );
            return;
        }
        match v {
            Value::Call(op, args)
                if self.data.def(*op).name() == "OpAppendText" && args.len() == 2 =>
            {
                self.wrap_value_text_dest(&mut args[0]);
                self.descend_skip_direct(&mut args[1]);
            }
            Value::Call(_, args) | Value::CallRef(_, args) => {
                for a in args.iter_mut() {
                    self.wrap_value_text_dest(a);
                }
            }
            Value::Set(_, rhs) => self.descend_skip_direct(rhs),
            Value::Block(bl) | Value::Loop(bl) => {
                for s in &mut bl.operators {
                    self.wrap_value_text_dest(s);
                }
            }
            Value::Insert(steps) => {
                for s in steps {
                    self.wrap_value_text_dest(s);
                }
            }
            Value::If(c, t, e) => {
                self.wrap_value_text_dest(c);
                self.wrap_value_text_dest(t);
                self.wrap_value_text_dest(e);
            }
            Value::Return(x) | Value::Drop(x) | Value::Yield(x) | Value::TuplePut(_, _, x) => {
                self.wrap_value_text_dest(x)
            }
            Value::Iter(_, a, b, c) => {
                self.wrap_value_text_dest(a);
                self.wrap_value_text_dest(b);
                self.wrap_value_text_dest(c);
            }
            Value::Tuple(vs) | Value::Parallel(vs) => {
                for x in vs {
                    self.wrap_value_text_dest(x);
                }
            }
            Value::Span(b) => self.wrap_value_text_dest(&mut b.1),
            _ => {}
        }
    }

    /// Descend into a fast-path position (a `Set` value or `OpAppendText`'s
    /// appended operand): a *bare* text-dest native here is dest-passed
    /// directly by codegen, so don't wrap it — only recurse into its args
    /// (nested natives still need a temp).  Any other shape walks normally.
    fn descend_skip_direct(&mut self, v: &mut Value) {
        if let Value::Call(op, args) = v.unspan_mut() {
            let is_dest = crate::text_calls::is_text_dest_def(self.data.def(*op))
                || self.crosses_text_bridge(*op);
            if is_dest {
                for a in args.iter_mut() {
                    self.wrap_value_text_dest(a);
                }
                return;
            }
        }
        self.wrap_value_text_dest(v);
    }

    // <code> = '{' <block> '}'
    /// Parse the code on the last inserted definition.
    /// This way we can use recursion with the definition itself.
    pub(crate) fn parse_code(&mut self) -> Type {
        let reading = self.row_open();
        let mut v = Value::Null;
        let result = if self.context == u32::MAX {
            Type::Void
        } else {
            self.data.def(self.context).returned().clone()
        };
        self.parse_block("return from block", &mut v, &result);
        self.finish_mid_return_prune();
        self.refuse_too_deep_tree(&mut v);
        self.check_result(&v);
        let tp = self.finish_body(v, result);
        self.row_close(reading);
        tp
    }

    /// `@FR-F-Ret` — the D-own-2 prune of a function whose `return`s are all mid-body: a
    /// visible parameter dep that no `return` justified is dropped, now that every `return`
    /// has been seen (`ref_return` defers it there; a tail runs it itself, over the whole body).
    fn finish_mid_return_prune(&mut self) {
        if self.context == u32::MAX
            || !self
                .mid_return_prune_pending
                .remove(&(self.context, self.first_pass))
        {
            return;
        }
        let ctx = self.context;
        let pass = self.first_pass;
        let ret = self.data.def(ctx).returned().clone();
        let attrs = self.data.def(ctx).attributes();
        let Some(deps) = ret.deps_ref() else {
            return;
        };
        let kept: Vec<u16> = deps
            .iter()
            .copied()
            .filter(|&d| {
                attrs.get(d as usize).is_none_or(|at| at.hidden)
                    || self.mid_return_justified.contains(&(ctx, pass, d))
                    || self.mid_return_param_deps.contains(&(ctx, pass, d))
            })
            .collect();
        if kept.len() != deps.len() {
            self.data.definitions[ctx as usize].returned =
                ret.with_deps(&crate::data::Deps::attrs(kept));
        }
    }

    /// A `__vdb_N` no statement names holds nothing: a list copied into a tuple member had it, and
    /// the return that copies the member itself took the copy away again
    /// (`tuple_member_copy_source`).  It takes no init and no release.
    fn retire_unnamed_vdbs(&mut self, ls: &[Value]) {
        let mut made: Vec<u16> = self.vars.work_references();
        made.retain(|&r| {
            self.vars.label(r).starts_with("__vdb_") && self.work_ref_takes_preamble(r)
        });
        if made.is_empty() {
            return;
        }
        let mut named = crate::fxhash::FxHashSet::default();
        for op in ls {
            op.walk(&mut |n| {
                named.extend(n.var_named_here());
            });
        }
        for r in made {
            if !named.contains(&r) {
                self.vars.unregister_work_ref(r);
            }
        }
    }

    /// The null inits of the work refs at the head of a body: the slot allocator wants a
    /// `first_def` for each (`work_ref_takes_preamble` says which).
    fn work_ref_preamble(&mut self, ls: &mut Vec<Value>) {
        for r in self.vars.work_references() {
            if crate::env_once!(std::env::var("LOFT_TRACE_PREAMBLE").is_ok()) {
                eprintln!(
                    "[preamble] fn={} pass1={} r={r} name={} arg={} inline={} deps={:?} chb={}",
                    self.data.def(self.context).name(),
                    self.first_pass,
                    self.vars.name(r),
                    self.vars.is_argument(r),
                    self.vars.is_inline_ref(r),
                    self.vars.tp(r).depend(),
                    self.vars.is_caller_hidden_buf(r),
                );
            }
            if self.work_ref_takes_preamble(r) {
                // A TEXT work ref takes the EMPTY text, not `null`.  The preamble exists so
                // the slot allocator sees a `first_def` and codegen does not panic, and for
                // a reference `= null` costs nothing.  For a `text` it is not free: it
                // lowers to `OpConvTextFromNull` plus an `OpAppendText` that ALLOCATES, and
                // a work ref the parser later substitutes out is retired by
                // `Vars::unregister_work_ref` as never-free — on the stated premise that
                // *"a variable with no uses holds no store"*, which is true of a reference
                // and false of a text.  The allocation is then orphaned, and the frame slot
                // it shares with the next text variable is re-initialised over it: 8 bytes
                // definitely lost, visible to valgrind alone, since the corpus leak gate
                // counts STORES (loft#1671).  `Scopes::pre_inits` already makes exactly
                // this choice for the same question, so the two decoders now agree.
                let init = if matches!(self.vars.tp(r).base(), Type::Text(_)) {
                    Value::Text(String::new())
                } else {
                    Value::Null
                };
                ls.insert(0, v_set(r, init));
            }
        }
        crate::parser::work_buffer::order_head_work_inits(
            &self.vars,
            ls,
            self.data.def(self.context).name(),
        );
    }

    /// Finish a function body: everything a parsed `{ … }` needs before it can be
    /// stored as the current definition's code — the entry preamble (work-text and
    /// work-ref null-inits, promoted-argument seeds, rebind witnesses), the
    /// value-position text-destination wrapping, and the loop return-buffer rotation.
    ///
    /// Split out of [`parse_code`](Self::parse_code) so a body the parser BUILDS can
    /// get the same treatment as one it reads from source: a field default that needs
    /// a temporary is lowered into a function of its own (loft#698), and its body is
    /// one expression rather than a braced block, so there is no `{` for
    /// `parse_block` to consume.  The preamble is exactly what such a body needs —
    /// its temporaries are work-refs, and an uninitialised work-ref is a wild store
    /// pointer — so sharing this is what makes the generated function identical to the
    /// hand-written one it stands in for.
    pub(crate) fn finish_body(&mut self, mut v: Value, result: Type) -> Type {
        // @PLN10 — synth a scope-bound work-text destination for every text-dest
        // native called in *value position*, so its result lives in a freed temp
        // instead of the never-cleared `stores.scratch` buffer.  Runs on the final
        // pass before the work_texts null-init loop below, so the synthesized
        // temps get null-inited + slot-allocated + freed like any work-text.
        if !self.first_pass {
            self.check_held_defaults(&v);
            self.wrap_value_text_dest(&mut v);
        }
        self.fill_buffer_bound_to_forwarder(&mut v);
        self.fill_buffer_at_exits(&mut v);
        if let Value::Block(bl) = &mut v {
            let ls = &mut bl.operators;
            // @PLN87 P2.1 — stash each rebindable heap param's caller-supplied
            // DbRef into its witness at function entry, as two ordered ops:
            //   Set(__orig, Null)  — first-def for slot assignment; the witness
            //                        is inline_ref so this lowers to a
            //                        non-allocating `OpInitRefSentinel`, NOT the
            //                        store-allocating `OpInitRef` (whose store the
            //                        stash would then orphan — a leak).
            //   OpPutRef(__orig, param) — a RAW DbRef copy (same store_nr as
            //                        param), NOT `Set(__orig, param)` which would
            //                        DEEP-COPY param into a fresh store and defeat
            //                        the distinctness check.
            // It snapshots param's ENTRY store; later rebinds change param's slot
            // but not the witness, so the function-exit `OpFreeRefIfDistinct`
            // (emitted by `scopes::check`) frees a rebound store and never the
            // caller's original.  Inserted before the null-init loops, so a `Set`
            // first-def is present for the inline_ref preamble to anchor on.
            for (param, orig) in self.vars.rebind_params() {
                ls.insert(
                    0,
                    self.cl("OpPutRef", &[Value::Var(orig), Value::Var(param)]),
                );
                ls.insert(0, v_set(orig, Value::Null));
            }
            for wt in self.vars.work_texts() {
                ls.insert(0, v_set(wt, Value::Text(String::new())));
            }
            self.head_cell_preamble(ls);
            // copy promoted arguments into their shadow locals at function entry.
            // #685 — a shadow that was flipped to a `__cell_<T>` (a scalar argument a
            // closure mutates) needs its cell ALLOCATED here as well: the seed is the
            // only assignment it is guaranteed to have, since the mutation lives
            // inside the closure and may be its sole write.  Text shadows keep the
            // plain copy.
            for (shadow, original) in self.vars.promoted_text_args() {
                let seed = self.promoted_arg_seed(ls, shadow, original);
                ls.insert(0, seed);
            }
            // @C168: declared by variable number, which follows where a callee stands in the
            // file (its buffer is numbered on pass 2 when it is declared below).  Allowed: the
            // order of these hidden stores is nothing a program observes.  Guard:
            // `loft-suite/rules/heap/H-Drop/a-callee-declared-below-its-caller-changes-nothing-a-program-can-see.loft`.
            if !self.first_pass {
                self.retire_unnamed_vdbs(ls);
            }
            self.work_ref_preamble(ls);
            // Inline-ref temporaries (parse_part work-refs for chained ref calls):
            // Insert null-init for each temp immediately BEFORE the statement that
            // first assigns it (the statement containing {Set(r, call_result)}).
            // This ensures scan_set encounters them AFTER the body variables whose
            // stores precede theirs (e.g. `p`), so reversed var_order frees the
            // inline-ref temps BEFORE those body variables — satisfying LIFO.
            //
            // For temps used in the same statement we insert in descending var_nr order
            // so that lower var_nrs end up first in ls (allocated first = freed last).
            {
                let inline_refs = self.vars.inline_ref_references();
                // Build (first_use_position, var_nr) pairs.
                let mut insertions: Vec<(usize, u16)> = Vec::new();
                // Fallback position: after the first non-Line-marker stmt in ls.
                let mut fallback = 0usize;
                while fallback < ls.len() && matches!(ls[fallback], Value::Line(_)) {
                    fallback += 1;
                }
                // …but never past a `return`: an init after it is dead code, and `--native`
                // cannot even compile it (`return let …`).  A temp nothing assigns lands there
                // when a later rewrite retargeted its one use onto the return buffer — a body
                // that is only `return mkw().inner.rs;`.
                if fallback < ls.len() && !matches!(ls[fallback].unspan(), Value::Return(_)) {
                    fallback += 1;
                }
                // @FR-O-Proxy asks alloc — the same null-init question as above, for the
                // inline-ref temporaries, placed at each temp's first use rather than in the
                // preamble.  It chooses where an init lands, never whether a store is freed.
                // A temp this body names NOWHERE takes no init either: pass 1 minted it at a site
                // pass 2 builds another way (`e = b.items` through an `_elm_N` alias on pass 1
                // only), so it is no variable of this body (`@FR-O-Borrow-Final`): an init for
                // it would land after a tail match and make the match a statement, so the
                // function would answer null on C.
                for r in &inline_refs {
                    if !self.vars.is_argument(*r)
                        && self.vars.tp(*r).depend().is_empty()
                        && ls.iter().any(|stmt| stmt.reads_var(*r))
                    {
                        let pos = ls
                            .iter()
                            .position(|stmt| inline_ref_set_in(stmt, *r))
                            .unwrap_or(fallback);
                        insertions.push((pos, *r));
                    }
                }
                // Insert from end to start to avoid index invalidation; within the
                // same position insert higher var_nr first so lower var_nr lands first.
                insertions.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
                for (pos, r) in insertions {
                    if !self.declared_in_its_block(ls, r) {
                        ls.insert(pos, v_set(r, Value::Null));
                    }
                }
            }
            // Auto-lock the stores for every const Reference/Vector argument at the very
            // start of the function body (after work-variable initialisations).
            // Applies in all build profiles so that writes to const parameters panic in
            // release builds too (S22 — previously guarded by #[cfg(debug_assertions)]).
            // detect variables that remain Unknown(0) after the second pass.
            // These are names from the first pass that were never resolved — likely typos.
            // Note: `known_var_or_type()` in objects.rs already emits "Unknown variable"
            // during expression parsing for variables with Unknown type or undefined status.
            // This post-parse check catches the complementary case: variables that were
            // assigned (is_defined) but whose type remained Unknown after both passes.
            if !self.first_pass {
                let n_vars = self.vars.next_var();
                for v_nr in 0..n_vars {
                    if self.vars.tp(v_nr).is_unknown()
                        && !self.vars.is_argument(v_nr)
                        && self.vars.is_defined(v_nr)
                        && !self.vars.label(v_nr).starts_with('_')
                    {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Variable '{}' has unknown type — possible typo or missing definition",
                            self.vars.name(v_nr)
                        );
                    }
                }
            }
            // Formerly emitted `n_set_store_lock(p, true)`
            // at function entry for every `const` Reference/Vector parameter.
            // The intent was a defense-in-depth tripwire for compile-time
            // const-check bugs.  In practice, the compile-time check catches
            // every mutation path (`p = X`, `p.f = X`, `p.h[k] = v`,
            // `p.h += ...`, non-`const`-method calls on `p`), and the
            // function-entry lock fires SPURIOUSLY on legitimate iteration
            // over a hash field of `p`: `for x in p.h` calls
            // `build_hash_sorted_vec` which (by C60 piece-3 edit-A design)
            // allocates sort scratch IN THE HASH'S STORE — i.e. `p`'s store —
            // and panics on the locked claim.  Par-worker safety is
            // INDEPENDENT and untouched: `clone_locked` /
            // `borrow_locked_for_light_worker` set `read_only = true` on
            // the worker's borrowed store, so a
            // worker that writes through a `const` arg still panics on
            // `addr_mut`: par-worker silent mutation in release stays
            // addressed by the clone-side lock.
        }
        if !self.first_pass {
            self.rotate_loop_retbufs(&mut v);
            self.own_fresh_binds(&mut v);
            self.release_read_values(&mut v);
        }
        // Plan-22 phase 02a (2026-05-12): also save body in pass 1
        // so the closure mutation walker can run in pass 1 BEFORE
        // synthesize_closure_record sets attribute types.  The body
        // gets overwritten in pass 2 with the properly-typed
        // version; pass 1's body is only consulted by phase 01's
        // walker (`collect_mutated_captures`) and never by codegen.
        //
        // Risk: any other code path that assumes
        // `data.def(d_nr).code` is Null in pass 1 would break.
        // Verified clean against the regression net (633 issues +
        // 47 wrap + 22 closure_matrix + 6 mut_closure_matrix); if
        // a future regression surfaces, narrow this to only-save
        // when `self.in_lambda` is true.
        if self.context != u32::MAX {
            // loft#1023 — the body of `self.context` now exists for this pass.  A generic
            // instantiated BEFORE this point took the pass-1 body, which is what
            // `rebuild_stale_monomorphs` goes back for.
            if !self.first_pass {
                self.pass2_bodies.insert(self.context);
            }
            self.row_walked();
            self.data.bodies[self.context as usize].code = v;
        }
        result
    }

    /// A vector local that BORROWS its store at some bind — the literal `p = ["z"]` makes it a
    /// view of the record `__vdb_N` owns — and at another bind adopts a FRESH store from a call
    /// (`p = s.split(',')`, `p = arguments()`, `p = j.keys()`): that store gets an owner of its
    /// own, a work-ref, and `p` views it.  A local has ONE type, so once it borrows anywhere
    /// neither a rebind's displacement free nor the scope-exit sweep counts it as an owner
    /// anywhere, and every store it adopted leaked — once per evaluation, on both backends,
    /// unbounded in a loop, whichever of the two binds came first.  @FR-O-Owner: every store
    /// has exactly one owner.  A loft function's result is already delivered this way, into
    /// the caller buffer its call mints; this gives a native result the same shape.
    ///
    /// Run once the body is complete (pass 2), because only then is the local's type final:
    /// its dep list grows as the body parses and the first bind precedes the one that borrows.
    /// A local that never borrows is untouched — it owns what it adopts, and its rebind frees
    /// the store it displaces.  A bare `Call` whose declared result is a dep-free vector is the
    /// fresh-store proxy the bind itself reads; a call handing back a view carries its source
    /// in its deps, and a loft function's buffered result arrives as a block, not a bare call.
    fn own_fresh_binds(&mut self, body: &mut Value) {
        let mut owned = Vec::new();
        self.own_fresh_bind_sites(body, &mut owned);
        self.name_arm_owners(&owned);
        let owners: Vec<u16> = owned.into_iter().map(|(_, w)| w).collect();
        // Each owner is declared at the top of the frame, null: it then lives as long as the
        // frame, which outlives `p` wherever `p` is read, and its scope-exit free releases the
        // last store it adopted (a rebind releases the one it displaces).  Declared where its
        // bind sits instead, an owner in a branch was freed at the branch's end while `p` still
        // viewed it.  `inline_ref`: the declaration holds the null sentinel rather than a store
        // minted only to be displaced by the call.  `p`'s own type is left as it is — it already
        // borrows, which is what keeps it from freeing, and a second dep would make it a
        // multi-store local whose literal record the block-confinement pass frees at the
        // literal's block.
        if let Value::Block(bl) = body {
            for w in owners.into_iter().rev() {
                self.vars.mark_inline_ref(w);
                bl.operators.insert(0, crate::data::v_set(w, Value::Null));
            }
        }
    }

    /// `@FR-O-Complete` — a local bound per arm (`sink_vec_bind_into_arms`) holds whichever
    /// arm's store ran, so the owner made for an arm's call is one of its join owners, and a
    /// capture of the local settles by identity which store its record took.  A local that
    /// borrowed nowhere else views the owners alone, as one bound from direct calls views the
    /// buffers of those calls.
    fn name_arm_owners(&mut self, owned: &[(u16, u16)]) {
        if !crate::keys::opaque_call_tail_lift() {
            return;
        }
        for (i, &(p, _)) in owned.iter().enumerate() {
            if !self.bound_per_arm(p) || owned[..i].iter().any(|(q, _)| *q == p) {
                continue;
            }
            let mine: Vec<u16> = owned
                .iter()
                .filter(|(q, _)| *q == p)
                .map(|(_, w)| *w)
                .collect();
            // @FR-O-Proxy asks free — a `p` the proxy calls owning would release the arms' stores
            // itself; given the owners as deps, it leaves the release to them.
            if self.vars.proxy_says_owned(p) {
                let mut deps = self.vars.tp(p).depend();
                deps.extend_from_slice(&mine);
                self.vars.depend_on_all(p, &deps);
                if mine.len() > 1 {
                    self.vars.add_join_owners(p, &mine);
                }
            } else {
                let mut all = self.vars.tp(p).depend();
                all.retain(|d| *d != p);
                all.extend_from_slice(&mine);
                self.vars.add_join_owners(p, &all);
            }
        }
    }

    /// Was `p`'s bind written out in the arms of a value branch?
    fn bound_per_arm(&self, p: u16) -> bool {
        self.branch_sunk_vectors
            .contains(&(self.context, self.vars.name(p).to_string()))
    }

    fn own_fresh_bind_sites(&mut self, node: &mut Value, owners: &mut Vec<(u16, u16)>) {
        // `@FR-N-Shape`: `vector<τ>?` is the same store as `vector<τ>`, so both types are PEELED
        // — a nullable local or a nullable native result leaked exactly as the dense one did.
        // `deps_ref` and `with_deps` see through the wrapper themselves.
        if let Value::Set(p, rhs) = node
            && let Some(returned) = self.fresh_vector_result(rhs.unspan())
            && !self.vars.is_argument(*p)
            && matches!(self.vars.tp(*p).base(), Type::Vector(_, _))
            && (self.vars.tp(*p).deps_ref().is_some_and(|d| !d.is_empty())
                // `@FR-O-Proxy` — deps that name only a GUARDED backing (an append's
                // conditional mint, loft#1486) are not a borrow: the local owns what it names
                // on every path and frees it, so a work-ref owner beside it freed the call's
                // store a second time.
                && (fresh_bind_owner_beside_guarded() || !self.vars.proxy_says_owned(*p))
                // …but a local bound per arm is declared ahead of its arms, and declared
                // owning nothing it was given an empty store no arm's bind releases.
                || crate::keys::opaque_call_tail_lift()
                    && matches!(rhs.unspan(), Value::CallRef(..))
                    && self.bound_per_arm(*p))
        {
            let Type::Vector(elm, _) = returned.base() else {
                return;
            };
            let w = self
                .vars
                .work_refs_p2(&Type::Vector(elm.clone(), Deps::none()), &mut self.lexer);
            let owned = returned.with_deps(&Deps::frame1(w));
            let call = std::mem::replace(rhs.as_mut(), Value::Null);
            **rhs = crate::data::v_block(
                vec![crate::data::v_set(w, call), Value::Var(w)],
                owned,
                "owned_fresh_bind",
            );
            owners.push((*p, w));
            return;
        }
        node.for_each_child_mut(&mut |c| self.own_fresh_bind_sites(c, owners));
    }

    /// The declared result of `rhs` when it is a call answering a FRESH vector, one that
    /// borrows nothing, so whoever binds it owns it: a function whose result is a dep-free
    /// vector, or any vector a call through a function value answers by value.  Every function
    /// made a value answers its vector in the buffer the call hands it (`@PLN239` P4 S7,
    /// `variants::vector_forwarder`), whatever deps its type records; a place return (`-> &…`)
    /// answers a place, not a buffer.
    fn fresh_vector_result(&self, rhs: &Value) -> Option<Type> {
        if let Value::CallRef(v, _) = rhs {
            return match self.vars.tp(*v).base() {
                Type::Function(_, ret, _, consts)
                    if matches!(ret.base(), Type::Vector(..))
                        && !consts.ret_ref()
                        && !crate::parser::vector_value_body_off()
                        && !value_call_owner_off() =>
                {
                    Some(ret.with_deps(&Deps::none()))
                }
                _ => None,
            };
        }
        let returned = match rhs {
            // A call handed the caller's hidden return buffer delivers INTO it: the buffer is
            // the store's owner already, and a second owner freed it again (`@FR-H-FreeTwice`,
            // a library function shadowing a stdlib name, F-Surface/2331).
            Value::Call(d, call_args)
                if fresh_bind_beside_buffer()
                    || !call_args.iter().any(|a| {
                        matches!(a.unspan(), Value::Var(b)
                            if *b < self.vars.count() && self.vars.is_caller_hidden_buf(*b))
                    }) =>
            {
                self.data.def(*d).returned()
            }
            _ => return None,
        };
        matches!(returned.base(), Type::Vector(_, deps) if deps.is_empty())
            .then(|| returned.clone())
    }

    /// H7 — give a loop-carried return buffer a partner and rotate the two.
    ///
    /// A function returning a heap value takes a caller-allocated return buffer
    /// as a hidden trailing argument and CLEARS it on entry.  The caller mints
    /// one buffer per call SITE and binds the assignment target to that buffer
    /// (`a["__ref_1"] = n_add(a, x, __ref_1)`), so after one execution `a` *is*
    /// `__ref_1`.  Straight-line code is safe — every statement has its own
    /// buffer — but a loop runs the one site again: the callee clears the buffer
    /// that its own `v` argument now aliases, and every append but the last is
    /// lost, with no diagnostic.
    ///
    /// Mint a SECOND buffer for such a site and rotate the pair after each call:
    ///
    /// ```text
    ///   a = n_add(a, x, __ref_1);      // a now holds __ref_1's store
    ///   OpPutRef(__ref_1, __ref_2);    // the site's next call writes the OTHER store
    ///   OpPutRef(__ref_2, a);          // which parks the live one out of reach
    /// ```
    ///
    /// The two stores ping-pong for the life of the loop, so the buffer a call
    /// writes into is never the one the live target holds.  That costs one extra
    /// store per site and no copy at all — O(1) per iteration, where routing the
    /// result through a temp (the consumer workaround) is O(len) and so
    /// quadratic over the loop.  Both buffers are ordinary `__ref_N` work-refs,
    /// so each is freed once at scope exit and the target, a view, is not freed
    /// at all — the ownership plan is unchanged.
    fn rotate_loop_retbufs(&mut self, body: &mut Value) {
        let mut walk = RetbufWalk::default();
        self.rotate_retbufs_in(body, false, &mut walk);
        if walk.partners.is_empty() {
            return;
        }
        // Null-init each partner beside the buffer it rotates with, so the slot
        // allocator sees a first definition and the two stay adjacent in
        // `var_order` (scope exit frees in reverse declaration order).
        let Value::Block(bl) = body else { return };
        for (buf, partner) in walk.partners {
            let init = v_set(partner, Value::Null);
            let at = bl
                .operators
                .iter()
                .position(
                    |op| matches!(op, Value::Set(s, val) if *s == buf && **val == Value::Null),
                )
                .map_or(0, |p| p + 1);
            bl.operators.insert(at, init);
        }
    }

    /// Walk one IR node for `rotate_loop_retbufs`, rewriting statement lists in
    /// place.  `in_loop` is true once the walk is inside a `Loop` body — the
    /// re-entry that makes a single per-site buffer unsafe.
    fn rotate_retbufs_in(&mut self, node: &mut Value, in_loop: bool, walk: &mut RetbufWalk) {
        match node {
            Value::Loop(bl) => self.rotate_retbufs_list(&mut bl.operators, true, walk),
            Value::Block(bl) => self.rotate_retbufs_list(&mut bl.operators, in_loop, walk),
            Value::Insert(ops) | Value::Call(_, ops) | Value::CallRef(_, ops) => {
                for op in ops.iter_mut() {
                    self.rotate_retbufs_in(op, in_loop, walk);
                }
            }
            Value::If(c, t, e) => {
                self.rotate_retbufs_in(c, in_loop, walk);
                // The exchange is two statements, so the bind it follows stands in a list.  The
                // bind may be of a temp (`v = maybe(v) ?? f(v)`), which only the walk knows.
                for arm in [&mut **t, &mut **e] {
                    if in_loop && self.self_feeding_call(arm, &walk.held).is_some() {
                        let bound = std::mem::replace(arm, Value::Null);
                        *arm = v_block(vec![bound], Self::no_answer(), "branch bind");
                    }
                }
                self.rotate_retbufs_in(t, in_loop, walk);
                self.rotate_retbufs_in(e, in_loop, walk);
            }
            Value::Span(b) => self.rotate_retbufs_in(&mut b.1, in_loop, walk),
            Value::Set(_, b) | Value::Return(b) | Value::Drop(b) => {
                self.rotate_retbufs_in(b, in_loop, walk);
            }
            _ => {}
        }
    }

    /// Statement-list half of `rotate_retbufs_in`: recurse into each statement,
    /// then splice the two rotate ops in after any statement that is a
    /// loop-carried self-feeding call.
    fn rotate_retbufs_list(&mut self, ops: &mut Vec<Value>, in_loop: bool, walk: &mut RetbufWalk) {
        let mut i = 0;
        while i < ops.len() {
            if in_loop {
                self.bind_where_the_value_is(&mut ops[i]);
                self.note_held_call(&ops[i], &mut walk.held);
            }
            self.rotate_retbufs_in(&mut ops[i], in_loop, walk);
            // `@FR-O-Owner` — a vector whose elements have a drop cascade is not rotated: its
            // rebind takes the buffer aside before the call (`Scopes::producer_owned_rebind`,
            // or the identity form `vector_call_rebind`), so the callee mints and never clears
            // the value it reads, and the buffer names the one value its local holds.
            if in_loop
                && let Some((target, buf)) = self.self_feeding_call(&ops[i], &walk.held)
                && !self.drops_elements(target)
            {
                let partner = if let Some((_, p)) = walk.partners.iter().find(|(b, _)| *b == buf) {
                    *p
                } else {
                    let tp = self.vars.tp(buf).clone();
                    let p = self.vars.work_refs(&tp, &mut self.lexer);
                    self.vars.mark_caller_hidden_buf(p);
                    walk.partners.push((buf, p));
                    p
                };
                let park = self.cl("OpPutRef", &[Value::Var(partner), Value::Var(target)]);
                let rotate = self.cl("OpPutRef", &[Value::Var(buf), Value::Var(partner)]);
                ops.insert(i + 1, rotate);
                ops.insert(i + 2, park);
                i += 2;
            }
            i += 1;
        }
    }

    /// `@FR-O-Buffer`, the caller's half — a loop-carried bind whose VALUE is a branch or a
    /// block with a self-feeding call where its value is (`v = if c { f(v) } else { v }`, a
    /// `match`, `v = { n = len(v); f(v) }`) is written as the statements it stands for: the
    /// bind moves to each place the value is (`if c { v = f(v) } else {}`).  There the call
    /// is the plain `v = f(v)` that [`Self::self_feeding_call`] and the scope pass's rebind
    /// read, so the buffer it is handed is never the store `v` lives in: left as a value, the
    /// site handed the same buffer every pass and the callee cleared its own argument
    /// (loft#2988).  The arm that answers `v` itself binds nothing.  A `??` holds its call in a
    /// temp (`{ t = f(v); if t? { t } else { v } }`): the arm that answers the temp answers the
    /// call, and is the one arm whose store is the call's buffer.  Fallback: a value with
    /// no self-feeding call, or with a leaf this does not name, is left as it is.
    fn bind_where_the_value_is(&self, stmt: &mut Value) {
        let Value::Set(target, value) = stmt.unspan() else {
            return;
        };
        let target = *target;
        if !matches!(value.unspan(), Value::Block(_) | Value::If(..)) {
            return;
        }
        let mut held = Vec::new();
        self.held_calls(value, &mut held);
        let mut feeds = false;
        let mut plain = true;
        Self::value_leaves(value, &mut |leaf| match leaf {
            Value::Call(..) | Value::Var(_) => {
                feeds |= self
                    .self_feeding_call(&v_set(target, leaf.clone()), &held)
                    .is_some();
            }
            Value::CallRef(..) | Value::Return(_) | Value::Break(_) | Value::Continue(_) => {}
            _ => plain = false,
        });
        if !feeds || !plain {
            return;
        }
        let Value::Set(_, value) = std::mem::replace(stmt.unspan_mut(), Value::Null) else {
            unreachable!("the statement was read as a bind above");
        };
        *stmt.unspan_mut() = Self::bind_leaves(target, *value);
    }

    /// Every call a compiler temp holds on the way to a value of `v` (`__ncc_N = f(x)` ahead
    /// of the branch of a `??`), through the blocks and branches [`Self::value_leaves`] reads.
    fn held_calls(&self, v: &Value, held: &mut Vec<(u16, Value)>) {
        match v.unspan() {
            Value::Block(bl) => {
                for op in &bl.operators {
                    self.note_held_call(op, held);
                }
                if let Some(last) = bl.operators.last() {
                    self.held_calls(last, held);
                }
            }
            Value::If(_, t, e) => {
                self.held_calls(t, held);
                self.held_calls(e, held);
            }
            _ => {}
        }
    }

    /// Remember the call `stmt` binds a compiler temp to.
    fn note_held_call(&self, stmt: &Value, held: &mut Vec<(u16, Value)>) {
        if let Value::Set(t, call) = stmt.unspan()
            && self.vars.is_compiler_generated(*t)
            && matches!(call.unspan(), Value::Call(..))
        {
            held.push((*t, call.unspan().clone()));
        }
    }

    /// The expressions whose value a block or branch answers: a block's last expression,
    /// both arms of an `if`, through any nesting of the two.
    fn value_leaves(v: &Value, f: &mut impl FnMut(&Value)) {
        match v.unspan() {
            Value::Block(bl) => match bl
                .operators
                .iter()
                .rev()
                .find(|o| !matches!(o, Value::Line(_)))
            {
                Some(last) => Self::value_leaves(last, f),
                None => f(&Value::Null),
            },
            Value::If(_, t, e) => {
                Self::value_leaves(t, f);
                Self::value_leaves(e, f);
            }
            leaf => f(leaf),
        }
    }

    /// What a block answers once its value is bound inside it.
    fn no_answer() -> Type {
        Type::Void
    }

    /// `value` with the bind of `target` at each of its [`Self::value_leaves`]: a block and a
    /// branch answer nothing, a leaf that leaves the statement stays as it is, and the leaf
    /// that is `target` itself binds nothing.
    fn bind_leaves(target: u16, value: Value) -> Value {
        match value {
            Value::Span(mut inner) => {
                inner.1 = Self::bind_leaves(target, std::mem::replace(&mut inner.1, Value::Null));
                Value::Span(inner)
            }
            Value::Block(mut bl) => {
                if let Some(at) = bl
                    .operators
                    .iter()
                    .rposition(|o| !matches!(o, Value::Line(_)))
                {
                    let last = std::mem::replace(&mut bl.operators[at], Value::Null);
                    bl.operators[at] = Self::bind_leaves(target, last);
                }
                bl.result = Self::no_answer();
                Value::Block(bl)
            }
            Value::If(c, t, e) => {
                // A bind is a statement: in a list, where the rotation and the scope pass
                // read it.
                let arm = |a: Value| {
                    let bound = Self::bind_leaves(target, a);
                    if matches!(bound.unspan(), Value::Set(..)) {
                        v_block(vec![bound], Self::no_answer(), "branch bind")
                    } else {
                        bound
                    }
                };
                v_if(*c, arm(*t), arm(*e))
            }
            Value::Var(x) if x == target => Value::Null,
            leave @ (Value::Return(_) | Value::Break(_) | Value::Continue(_)) => leave,
            leaf => v_set(target, leaf),
        }
    }

    /// Is `v` a vector whose elements own a droppable (`OpDrop` on the element type or a member
    /// of it)?  Asked of the TYPE: the cascade functions are synthesized after the parse.
    fn drops_elements(&self, v: u16) -> bool {
        let tp = self.vars.tp(v).base();
        matches!(tp, Type::Vector(..)) && self.data.type_owns_droppable_anywhere(tp)
    }

    /// Is `stmt` an assignment whose value is a user call that both writes into
    /// a hidden return buffer AND reads the variable being assigned?  Returns
    /// `(target, buffer)`.  Both halves are required: without the buffer there
    /// is nothing to alias, and without the self-read (`a = mk(k)`) the target
    /// aliasing the buffer is harmless.  A temp of `held` stands for the call it holds.
    fn self_feeding_call(&self, stmt: &Value, held: &[(u16, Value)]) -> Option<(u16, u16)> {
        let Value::Set(target, value) = stmt.unspan() else {
            return None;
        };
        let target = *target;
        // A hidden buffer or a parameter as the target is the callee-side NRVO
        // shape, which owns its storage differently — leave it alone.
        if self.vars.is_argument(target) || self.vars.is_caller_hidden_buf(target) {
            return None;
        }
        // Vector targets only.  A struct (`Reference`) target is already safe:
        // native's assignment-from-call frees the store the target held, so the
        // two handles cannot ping-pong — and it does not need to, because a
        // struct-returning callee copies its argument by value rather than
        // clearing the buffer it was handed.
        // `@FR-N-Shape` — a `vector<T>?` is the same store as a `vector<T>`.
        if !matches!(self.vars.tp(target).base(), Type::Vector(_, _)) {
            return None;
        }
        let value = match value.unspan() {
            Value::Var(t) => &held.iter().rev().find(|(h, _)| h == t)?.1,
            call => call,
        };
        let Value::Call(fn_nr, args) = value else {
            return None;
        };
        // A loft-defined callee: only those take a caller-allocated buffer.
        if !self.data.loft_defined(*fn_nr) {
            return None;
        }
        let buf = args.iter().rev().find_map(|a| match a.unspan() {
            Value::Var(w)
                if self.vars.is_caller_hidden_buf(*w)
                    && self.vars.label(*w).starts_with("__ref_") =>
            {
                Some(*w)
            }
            _ => None,
        })?;
        let feeds_itself = args.iter().any(|a| {
            !matches!(a.unspan(), Value::Var(w) if *w == buf) && ir_mentions_var(a, target)
        });
        if feeds_itself {
            Some((target, buf))
        } else {
            None
        }
    }

    /// Does a value follow the control word just read — `break`, `return`, `?? return`?  Not
    /// when the next token ENDS the form the word stands in: a statement (`;`), a block
    /// (`}`), a match arm or a list element (`,`), a group or an argument list (`)`), a vector
    /// literal (`]`), or the input.  The one answer for all three words, so a bare word reads
    /// alike in every position a value does (@FR-C-Never): with only `;` and `}` asked, the
    /// `, _ => i` after `4 => break` was parsed as the break's value and returned.
    pub(crate) fn control_value_follows(&self) -> bool {
        ![";", "}", ",", ")", "]"]
            .iter()
            .any(|t| self.lexer.peek_token(t))
            && !matches!(self.lexer.peek().has, crate::lexer::LexItem::None)
    }

    // <expression> ::= <for> | 'continue' | 'break' | 'return' | 'yield' | '{' <block> | <operators>
    /// Depth-guarded entry to expression parsing: it bounds the nesting depth at
    /// [`crate::limits::LIMIT`], in every def, sandboxed or not, so a deep `((((…))))` is a clean
    /// parse error, never a native stack overflow.  Recursion into nested sub-expressions routes
    /// back through here (parens, arithmetic, indexing → `parse_single` → `expression`); the
    /// forms that recurse without it — an operator chain, a postfix chain, a vector or struct
    /// literal — call [`Self::enter_depth`] themselves.
    pub(crate) fn expression(&mut self, val: &mut Value) -> Type {
        if !self.enter_depth() {
            return Type::Unknown(0);
        }
        // `@FR-B-Ref-Write` — a `&` belongs to the operand it is written on.  An index, an
        // argument, a group or a statement inside that operand is an expression of its own: it
        // reads none of the `&` (a plain bind there copies), and takes none of it away.
        let amp_outside = std::mem::take(&mut self.amp_pending);
        let for_body = std::mem::take(&mut self.names_for_body);
        let result = self.expression_inner(val);
        if !for_body && !self.is_capture_aliases.is_empty() {
            let names = self.take_is_captures();
            self.place_is_captures(names, &mut Value::Null);
        }
        self.amp_pending = amp_outside;
        self.leave_depth();
        result
    }

    /// One more level of depth ([`crate::limits::LIMIT`]): `true` when it fits, otherwise the
    /// expression is refused — once per def — and the rest of its group is read past, and the
    /// caller returns without parsing deeper.  The caller that entered undoes it with
    /// [`Self::leave_depth`] (a refused entry has already undone itself).
    pub(crate) fn enter_depth(&mut self) -> bool {
        self.parse_depth += 1;
        // A statement's own expression is level 0 (it enters at 1), so `x = f(f(…))` with 300
        // nested calls is 300 deep.
        if self.parse_depth > self.data.limits.count + 1 {
            self.parse_depth -= 1;
            self.refuse_depth_nesting();
            return false;
        }
        true
    }

    pub(crate) fn leave_depth(&mut self) {
        self.parse_depth -= 1;
    }

    /// The depth limit tripped: refuse, naming it.
    pub(crate) fn refuse_depth_nesting(&mut self) {
        let message = format!(
            "expression nesting too deep: more than {} levels — split it with locals or a \
             function (each bracket, call argument, block, branch, element, chained operator \
             and postfix step is one level)",
            self.data.limits.count
        );
        self.refuse_depth(&message);
    }

    /// Refuse an expression too deep for the passes that follow the parser, and read past the
    /// group it stands in, so the frames above it unwind over balanced tokens and parse what
    /// follows as written.  One report per def (the latch, reset in `parse_function`), and the
    /// mark `parse_function` rewinds to once the body is read, dropping what the unwinding
    /// frames report after it.
    pub(crate) fn refuse_depth(&mut self, message: &str) {
        if !self.depth_overflowed {
            self.depth_overflowed = true;
            diagnostic!(self.lexer, Level::Error, "{message}");
            self.depth_trip_mark = Some(self.lexer.diagnostics().mark());
        }
        self.skip_rest_of_group();
    }

    /// loft#1961 — refuse a body whose expression tree is deeper than half of
    /// [`crate::limits::TREE_DEPTH`], which the recursive passes after the parser cannot hold,
    /// and drop it so they never see it.  A backstop: every form the depth count sees builds a
    /// tree far below it, so only a shape the count misses reaches this refusal instead of
    /// crashing a later pass.  Every body is measured, once, by a walk that stops at the bound.
    fn refuse_too_deep_tree(&mut self, body: &mut Value) {
        if self.depth_overflowed {
            return;
        }
        if !body.deeper_than(SCOPE_TREE_EDGE) {
            return;
        }
        let name = self.data.def(self.context).display_name().to_string();
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{name}` holds an expression deeper than the compiler can follow — split \
             a long chain or a deep nesting with locals (`a = x1 + … + x200; b = …; x = a + b`)"
        );
        *body = Value::Null;
    }

    /// After the nesting bound trips: read past the rest of the bracket group the refused
    /// expression stands in, stopping BEFORE the closer that ends it.  Left unread, those
    /// tokens met every enclosing frame — each expecting its own `)` / `]` / `}` — and one
    /// refusal became a cascade of syntax errors naming columns the author never wrote a
    /// mistake at.  With the group consumed, each enclosing frame finds its closer and the def
    /// carries exactly one error.
    ///
    /// A `{` met after the first token is left for the enclosing frame as well: a refused
    /// `if` condition must not take the body the `if` is about to read, or the frames above
    /// lose their braces and the next definition with them.  Each call still consumes at least
    /// one token, unless the next one is a closer, `;` or `,`, which the caller reads.
    fn skip_rest_of_group(&mut self) {
        let mut depth = 0usize;
        let mut first = true;
        loop {
            match &self.lexer.peek().has {
                LexItem::None => return,
                LexItem::Token(t) if depth == 0 && !first && *t == "{" => return,
                LexItem::Token(t) if matches!(*t, "(" | "[" | "{") => depth += 1,
                LexItem::Token(t) if matches!(*t, ")" | "]" | "}") => {
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                }
                LexItem::Token(t) if depth == 0 && matches!(*t, ";" | ",") => return,
                _ => {}
            }
            first = false;
            self.lexer.cont();
        }
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn expression_inner(&mut self, val: &mut Value) -> Type {
        // Start of the expression — an "Unknown variable" caret on a bare-Var
        // expression (e.g. a single call argument) must point here, not at the
        // cursor that has drifted to the closing `)` / `;` by detection time.
        let expr_pos = *self.lexer.peek_pos();
        // `@FR-F-Mark` — a marker read at this statement's start belongs to this loop; taken
        // whatever the context, so it never reaches a later one.
        let mut bound_before = None;
        if let Some(kind) = self.pending_loop_mark.take()
            && self.context != u32::MAX
        {
            // `@FR-F-Bound`, `@FR-F-Decreases` — checked outside a shipped build; in one, the
            // marker's expression is an assertion's, which `ship_assertions` strips (@C202).
            let shipped = crate::ship_tier::shipped_units();
            match &kind {
                crate::data::LoopMarkKind::Bound(b) if shipped => {
                    bound_before = Some(vec![self.loop_mark_shipped(b.clone(), &expr_pos)]);
                }
                crate::data::LoopMarkKind::Bound(b) => {
                    let (before, round) = self.loop_bound_check(b.clone(), &expr_pos);
                    self.loop_round = Some(round);
                    bound_before = Some(before);
                }
                crate::data::LoopMarkKind::Decreases(m) if shipped => {
                    self.loop_round = Some(self.loop_mark_shipped(m.clone(), &expr_pos));
                }
                crate::data::LoopMarkKind::Decreases(m) => {
                    let (before, round) = self.loop_decreases_check(m.clone(), &expr_pos);
                    self.loop_round = Some(round);
                    bound_before = Some(before);
                }
                _ => {}
            }
            self.data.definitions[self.context as usize]
                .loop_marks
                .push(crate::data::LoopMark { at: expr_pos, kind });
        }
        if self.lexer.has_token("for") {
            self.loop_keyword_pos = Some(expr_pos);
            self.parse_for(val);
            Self::add_bound_before(val, bound_before);
            Type::Void
        } else if self.lexer.has_token("while") {
            self.loop_keyword_pos = Some(expr_pos);
            self.parse_while(val);
            Self::add_bound_before(val, bound_before);
            Type::Void
        // @F31 — break / continue (+ labelled forms)
        } else if self.lexer.has_token("continue") {
            if !self.in_loop {
                diagnostic!(self.lexer, Level::Error, "Cannot continue outside a loop");
            }
            self.value_left(Some(0));
            *val = Value::Continue(0);
            Type::Never
        } else if self.lexer.has_token("break") {
            if !self.in_loop {
                diagnostic!(self.lexer, Level::Error, "Cannot break outside a loop");
            }
            // `break expr` — break with a value.  Desugars to `return expr`
            // since loft loops are currently void-typed.  Covers the common
            // find/search pattern where break-with-value exits the function.
            // TODO: implement for...else for the general case.
            if self.control_value_follows() {
                let mut break_val = Value::Null;
                let break_tp = self.expression(&mut break_val);
                let ret_tp = self.data.def(self.context).returned().clone();
                if !self.first_pass && matches!(ret_tp, Type::Void) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`break <value>` requires a non-void function — \
                         the value is returned from the enclosing function"
                    );
                } else if !self.first_pass
                    && !matches!(ret_tp, Type::Void)
                    && !break_tp.is_same(&ret_tp)
                    && !break_tp.is_unknown()
                {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`break` value type {} does not match function return type {}",
                        break_tp.source_name(&self.data),
                        ret_tp.source_name(&self.data)
                    );
                }
                self.value_left(None);
                *val = Value::Return(Box::new(break_val));
            } else {
                self.value_left(Some(0));
                *val = Value::Break(0);
            }
            Type::Never
        } else if self.lexer.has_token("return") {
            self.parse_return(val);
            Type::Never
        } else if self.lexer.peek_token("debug_assert") {
            // `debug_assert` is a RESERVED name with no definition behind it yet: a later step
            // adds `debug_assert(test, message)` as the `assert` companion that `--release`
            // elides, and reserving the word early is what keeps user code from taking it in
            // the meantime.  Every other keyword either has a parser arm or is defined in the
            // default library, so without this one a statement starting with `debug_assert`
            // fell through the whole chain and was reported as a missing `;` — at the
            // PREVIOUS statement's line, naming neither the word nor the reason (loft#1167).
            //
            // Consume the call so one clear refusal is the whole output, rather than the
            // first of a cascade.
            self.lexer.has_token("debug_assert");
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`debug_assert` is reserved for a future release and does nothing yet — \
                     use `assert(…)`, which is checked in every build"
                );
            }
            if self.lexer.has_token("(") {
                while !self.lexer.peek_token(")") && !self.lexer.peek_token(";") {
                    let mut arg = Value::Null;
                    self.expression(&mut arg);
                    if !self.lexer.has_token(",") {
                        break;
                    }
                }
                self.lexer.has_token(")");
            }
            Type::Void
        } else if self.lexer.has_keyword("parallel") {
            self.parse_parallel(val);
            Type::Void
        } else if self.lexer.has_token("yield") {
            // CO1.3c: yield expr — only valid inside generator functions.
            // M11-a: also forbidden inside a par() body (worker runs in a
            // separate thread; there is no safe coroutine resumption path).
            if self.in_par_body && !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "yield is not allowed inside a par(...) parallel body"
                );
                // Consume the expression tokens to keep the lexer in sync, but
                // emit Value::Null so no coroutine IR is generated — generating
                // yield state-machine code outside a coroutine context confuses
                // scope analysis (ref variables without matching OpFreeRef).
                if !self.lexer.has_keyword("from") {
                    let mut discarded = Value::Null;
                    self.expression(&mut discarded);
                }
                return Type::Void;
            }
            // `@FR-G-Yield` — a `yield` whose enclosing return type is not `iterator<T>` is a
            // STATIC error: there is no type for it to produce into.  This reaches a plain
            // helper called from a generator too, which is what `@FR-G-YieldDepth` means when
            // it says "stackful" is a property of the saved FRAME and not a licence to write
            // `yield` at any depth: the realised surface for a deeper yield is `yield from`
            // (`@FR-G-Delegate`), where the deeper frame is a generator of its own.
            let r_type = self.data.def(self.context).returned().clone();
            if !matches!(r_type, Type::Iterator(..)) && !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "yield is only allowed inside generator functions (return type must be iterator<T>)"
                );
            } else if let Type::Iterator(_, _, keeps) = &r_type
                && !self.first_pass
                && self.data.def(self.context).source != crate::data::STD_SOURCE
            {
                if keeps.has(crate::data::CursorKeeps::INDEX) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a user generator has no underlying positioned source for `#index` — \
                         only a cursor made by `as` over a vector, slice, or text keeps `#index`"
                    );
                }
                if keeps.has(crate::data::CursorKeeps::REMOVE) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a user generator has no underlying mutable collection for `#remove` — \
                         only a cursor made by `as` over a mutable collection keeps `#remove`"
                    );
                }
            }
            if self.lexer.has_keyword("from") {
                // CO1.4: yield from sub_gen — desugar to:
                //   __sub = sub;
                //   loop { __item = next(__sub); if exhausted(__sub) break; yield __item; }
                //
                // The break asks the SUB-GENERATOR whether it is exhausted.  It used to ask
                // whether the yielded VALUE is truthy (`if !__item break`), which is a
                // different question that only coincides with exhaustion for the types whose
                // falsy value happens to be their null sentinel.  Where it did not coincide,
                // the interpreter got it wrong twice over and `--native` — which compares
                // against a per-channel exhaust sentinel — stayed right:
                //
                //   iterator<boolean>  a delegation TRUNCATED at the first `false`
                //                      (`true,false,true` delivered `true`), silently
                //   iterator<float>    / `single`: NaN is not falsy, so the break never
                //                      fired and the loop ran forever
                //
                // `OpCoroutineExhausted` is the question actually being asked, and it is the
                // same pair the streaming for-loop uses (`parser/control.rs`), so the two
                // consumers of a generator cannot disagree about when one has ended.
                let mut sub = Value::Null;
                let sub_type = self.expression(&mut sub);
                self.slice_as_cursor(&mut sub, &sub_type, &sub_type);
                if let Type::Iterator(inner, ..) = &sub_type {
                    let elem_tp = (**inner).clone();
                    let sub_var = self.create_unique("__yf_sub", &sub_type);
                    self.vars.defined(sub_var);
                    // The sub-generator hands each value over (`(G-Own)`), so the item OWNS
                    // it, and yielding it hands it on: `__yf_item` is the temp the yield
                    // forgets (`coroutine_layout::yield_handed_temps`), so neither this
                    // generator nor the item's scope exit releases what the consumer now owns.
                    let item_tp = elem_tp.clone();
                    let item_var = self.create_unique("__yf_item", &item_tp);
                    self.vars.defined(item_var);
                    let op = self.data.def_nr("OpCoroutineNext");
                    // The advance's operands from the ONE home both consumers of a generator
                    // ask — the channel tag and a tuple's slot kinds, beside the byte size
                    // (`coroutine_layout::next_operands`, what a `for` over a generator
                    // emits).  The bare byte size lost the channel, so a delegated fn-ref was
                    // read down the scalar path on `--native` (`coroutine_next_i64(…) as i32`
                    // for a `(u32, DbRef)`, a compile error), and the interpreter's
                    // exhausted advance pushed zero bytes for it rather than the fn-ref null.
                    let mut next_args = vec![Value::Var(sub_var)];
                    next_args.extend(self.step_operands(&elem_tp));
                    let next_call = Value::Call(op, next_args);
                    let test = self.cl("OpCoroutineExhausted", &[Value::Var(sub_var)]);
                    let lp = vec![
                        crate::data::v_set(item_var, next_call),
                        crate::data::v_if(
                            test,
                            crate::data::v_block(vec![Value::Break(0)], Type::Void, "break"),
                            Value::Null,
                        ),
                        Value::Yield(Box::new(Value::Var(item_var))),
                    ];
                    let steps = vec![
                        crate::data::v_set(sub_var, sub),
                        crate::data::v_loop(lp, "yield from"),
                    ];
                    *val = crate::data::v_block(steps, Type::Void, "yield from block");
                } else if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "yield from requires an iterator expression"
                    );
                }
                Type::Void
            } else {
                let mut v = Value::Null;
                // A yielded value LEAVES the function against a type the
                // declaration already names, exactly as a `return` does, so it takes the
                // same `⇐` seeding.  Without it a keyed literal (`yield [K { … }]`) had
                // nothing to resolve against and was built as a `vector<K>`: the consumer
                // got a collection with the wrong length and no keys, on both backends and
                // with no diagnostic, while the identical literal BOUND to a declared local
                // first was correct — that position reads its destination from `var_tp` and
                // never needed the channel.
                let saved_expected = std::mem::replace(&mut self.expected, Type::Unknown(0));
                if let Type::Iterator(elem_tp, ..) = &r_type {
                    let elem = (**elem_tp).clone();
                    self.seed_leaving_value_hint(&elem);
                }
                let expr_start = self.lexer.peek().clone();
                let v_tp = self.expression(&mut v);
                self.expected = saved_expected;
                // @FR-G-Yield — and it is a STORE into the element type, as a `return` is into
                // the return type, so it takes the same store face.  Without it nothing
                // converted or refused the value: an `integer` yielded into `iterator<u8>`
                // came out as 300 (`@FR-I-Narrow`), into `iterator<float>` as the integer's
                // bits read as a float, a `null` or a `text` crashed the interpreter and broke
                // the native build, and a nullable ended the loop early on `--native` only.
                // The yielded value's type from here on: the element type once the store face
                // converted it.  A call's tuple result is a `__tuple` RECORD that the
                // conversion unboxes into a stack tuple, so asking the hand-over below about
                // the pre-conversion type copied that stack tuple as if it were the record
                // (`OpCopyRecord` over a tuple value: SIGSEGV, loft#1903).
                let mut v_tp = v_tp;
                // @FR-B-Ref-Uniform — a `&τ` local is used exactly like a `τ`, so a yield of
                // one yields the value it links to, as a `return` or a block tail does.  Left
                // as the link, the channel carried the link's own slot: a scalar came out as
                // garbage (no value, a bogus free, a SIGBUS), a text parameter's link crashed,
                // and a record skipped `@FR-G-Own`'s copy — the consumer's value tracked the
                // generator's later writes, on both backends.
                if matches!(v_tp.base(), Type::RefVar(_)) {
                    self.un_ref(&mut v_tp, &mut v);
                }
                if let Type::Iterator(elem_tp, ..) = r_type.base() {
                    let elem = (**elem_tp).clone();
                    let value_at = Some(&expr_start.position);
                    if v_tp == Type::Null {
                        self.n_store_violation(&v_tp, &elem, "the yielded value", value_at);
                        v = self.null_value(&elem);
                    } else if !self.convert_store_dense(
                        &mut v,
                        &v_tp,
                        &elem,
                        "the yielded value",
                        value_at,
                    ) {
                        self.validate_convert("yield", &v_tp, &elem, &expr_start.position);
                    } else if matches!(elem.base(), Type::Tuple(_)) {
                        v_tp = elem;
                    }
                }
                // When yielding a NON-CAPTURING closure into an
                // `iterator<fn(...) -> ...>` generator, the expression
                // parser leaves the lambda as a bare `Value::Int(d_nr)`
                // (the closure DbRef would be the null sentinel anyway).
                // But the generator's yielded type is `Function(...)`
                // which the coroutine machinery treats as 20 bytes
                // (8B d_nr + 12B closure DbRef).  Pushing only 4 bytes
                // for the bare Int crashes the consumer's
                // `OpCoroutineNext(gen, 20)` (interp SIGBUS) and
                // mis-types the native channel.  Wrap the bare Int as
                // a proper `Value::FnRef(d_nr, u16::MAX, _)` so the
                // yielded value is a full 20-byte fn-ref.  Capturing
                // closures already arrive as a Block ending in
                // `FnRef(d_nr, closure_var, _)`, so no rewrite needed.
                if let Type::Iterator(elem_tp, ..) = &r_type
                    && matches!(**elem_tp, Type::Function(..))
                {
                    let unspanned = v.unspan().clone();
                    if let Value::Int(d_nr) = unspanned {
                        v = Value::FnRef(d_nr, u16::MAX, Box::new((**elem_tp).clone()));
                    } else if let Value::Long(d_nr) = unspanned {
                        v = Value::FnRef(d_nr as i32, u16::MAX, Box::new((**elem_tp).clone()));
                    }
                }
                // A tuple YIELD materialises into the coroutine's buffer, and that buffer
                // copies its members — so a member the tuple literal already wrapped in a
                // frame-local copy (`tuple_member_copy`) is copied TWICE and the wrapper's
                // store is claimed by nobody.  The RETURN path meets the same fact
                // and unwraps it at `synthetic_tuple_return`; a yield does not go through
                // that rewrite, so it unwraps here.  Without it a generator yielding a keyed
                // collection leaks one store per kind.
                if !self.first_pass
                    && let Value::Tuple(members) = v.unspan_mut()
                {
                    for m in members.iter_mut() {
                        if let Some(src) = self.tuple_member_copy_source(m) {
                            *m = src;
                        }
                    }
                }
                self.refuse_yielded_closure_holder(&v, &r_type);
                self.yield_owned_closure(&mut v);
                self.yield_owned_value(&mut v, &v_tp);
                *val = Value::Yield(Box::new(v));
                Type::Void
            }
        } else {
            // @FR-F-Block — a block at the start of a statement is an expression like any other:
            // it yields its last expression, and a binary operator after it reads that value
            // (`{ { 4 } - 1 }` is 3).  Parsed as a statement with a `Void` result, the tail
            // would be dropped and `- 1` start a statement of its own.  A void block still ends the statement: the operator loop stops at
            // a void left operand, as it does after an `if`.
            // `const x = expr` — mark the resulting local variable as const after initialisation.
            let const_decl = self.has_const();
            let prev_const_decl = self.in_const_decl;
            self.in_const_decl = const_decl;
            let res = self.parse_assign(val);
            self.in_const_decl = prev_const_decl;
            if const_decl && !self.first_pass {
                let v_nr = match val {
                    Value::Set(nr, _) => Some(*nr),
                    Value::Insert(ls) => ls.iter().find_map(|v| {
                        if let Value::Set(nr, _) = v {
                            Some(*nr)
                        } else {
                            None
                        }
                    }),
                    _ => None,
                };
                if let Some(v_nr) = v_nr {
                    self.vars.set_const_binding(v_nr);
                } else if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "const keyword requires a variable assignment"
                    );
                }
            }
            // `@C112` — not for a name in a `( … ) =` LHS.  Those names are BEING
            // BOUND, and this check asks whether a name being READ resolves: it
            // reported `(a, b, c) = later(…)` as three unknown variables whenever
            // `later` was declared below the caller, because the binding's type is
            // only settled once the destructuring below has the callee's return
            // type — which pass 1 does not have for a forward reference.  The plain
            // `a = later(…)` form never came through here (its own LHS is the
            // assignment target), so the two spellings disagreed about a name that
            // is legal in both, and the message named the LEFT-hand names while the
            // cure was to move the callee.
            //
            // `at_binding_name` is the one home for "is this a binding occurrence?",
            // and its tuple arm is true exactly while the LHS list is being parsed
            // (`in_tuple_lhs`, cursor on the `,` or `)`).  A destructuring the
            // parser cannot lower is still refused below — "Cannot destructure a
            // non-tuple value" — so nothing is silenced, only re-homed.
            // A name reported here is poisoned, so the statement that takes the value
            // does not explain it a second time — `w.f = undefined` reported the name once as
            // the right-hand side and again as the whole statement's value.
            if !self.at_binding_name()
                && !matches!(res.base(), Type::Never)
                && self.known_var_or_type(val, &expr_pos)
            {
                return Type::Never;
            }
            res
        }
    }

    /// L10: `while <cond> { <body> }` desugars to an infinite loop with a break guard.
    ///
    /// The emitted IR is equivalent to:
    ///   loop { if !cond { break }; body }
    ///
    /// `@FR-I-While`: the condition is reduced before every round, the last one included —
    /// the desugaring writes it once, inside the loop, and nothing hoists it out.
    /// `@FR-F-Bound` — the statements a `#bound` reads before its loop, in one block with it.
    fn add_bound_before(code: &mut Value, before: Option<Vec<Value>>) {
        if let Some(mut ops) = before
            && !matches!(code, Value::Null)
        {
            ops.push(std::mem::replace(code, Value::Null));
            *code = v_block(ops, Type::Void, "bound");
        }
    }

    pub(crate) fn parse_while(&mut self, code: &mut Value) {
        let round = self.loop_round.take();
        let keyword_pos = self.loop_keyword_pos.take().unwrap_or(*self.lexer.pos());
        // `@FR-N-Guard` — the condition runs again after the body: what the body writes is not
        // proven here, before the condition is read.
        let loop_writes = self.loop_writes_begin(&keyword_pos);
        // @PLN86 3.1 — the `while`'s position, taken before the condition so an
        // unbounded-loop diagnostic points at the `while` itself.
        let while_pos = *self.lexer.peek_pos();
        let mut cond = Value::Null;
        // loft#986 — see `in_control_head`: the `{` after the condition opens the body.
        let outer_head = self.in_control_head;
        self.in_control_head = true;
        let cond_at = self.lexer.peek().position;
        // `@FR-F-Target-Pos` — a condition is no destination (as `parse_if_expecting`'s).
        let outer_expected = std::mem::replace(&mut self.expected, Type::Unknown(0));
        self.names_for_body = true;
        let cond_tp = self.expression(&mut cond);
        self.expected = outer_expected;
        self.in_control_head = outer_head;
        // The same coercion `if` performs — a `while` over a collection handle is the
        // identical position, and reading a pointer's first byte as the flag is how the
        // loop ran the wrong number of times.
        self.convert_condition_at(&mut cond, &cond_tp, "`while`", Some(&cond_at));
        if !self.first_pass && matches!(cond, Value::Null) {
            diagnostic!(self.lexer, Level::Error, "Expected condition after 'while'");
            return;
        }
        // @PLN86 3.1, `@FR-F-Counted` — keep the raw condition (pass 2 only) to check for a
        // decreasing variant once the body is parsed; the proof needs both.
        let raw_cond = if self.first_pass {
            Value::Null
        } else {
            cond.clone()
        };
        // @PLN25 DN3 — a `while` body is the condition's THEN branch: it runs only while the
        // condition holds, so a non-null proof narrows the proven var inside it exactly as
        // `if`'s does (`parse_if`, the same two lists on the same push/truncate discipline).
        // Without it the two spellings of ONE guard disagreed — `if cur != null { cur.value }`
        // narrowed and `while cur != null { cur.value }` did not — so under `(N-Chain)` the
        // canonical linked-list walk could not read its own node, which is the idiom the
        // nullable pointer field exists for.
        //
        // A reassignment inside the body drops the proof at the write (`narrowed_non_null` is
        // retained-against on assignment), which is what keeps the `cur = cur.next` step
        // honest: the proof covers the reads BEFORE the advance, and nothing after it.
        self.refuse_negated_captures();
        let while_facts = self.assume_condition(&cond, true);
        let captures = self.take_is_captures();
        let not_cond = self.cl("OpNot", &[cond]);
        let break_if = v_if(
            not_cond,
            v_block(vec![Value::Break(0)], Type::Void, "break"),
            Value::Null,
        );
        let loop_nr = self.vars.start_loop();
        let in_loop = self.in_loop;
        self.in_loop = true;
        let mut body = Value::Null;
        let loop_write_state = self.vars.save_and_clear_write_state();
        self.parse_block("while", &mut body, &Type::Void);
        self.loop_writes_end(loop_writes);
        Self::add_loop_round(&mut body, round);
        self.place_is_captures(captures, &mut body);
        self.forget_facts(while_facts);
        self.vars.restore_write_state(&loop_write_state);
        self.in_loop = in_loop;
        self.vars.finish_loop(loop_nr);
        // `@FR-F-Ends`, `@FR-F-Counted` (@C203) — a `while` has no end of its own unless the compiler
        // proves one: it says what ends it (and the coding standard's census counts it), and a
        // proved one says nothing.
        let counted =
            !self.first_pass && crate::sandbox::while_is_bounded(&self.data, &raw_cond, &body);
        if counted {
            self.check_counted_loop(&keyword_pos);
        } else if !self.first_pass {
            let kind = if matches!(raw_cond.unspan(), Value::Boolean(true)) {
                "while-true"
            } else {
                "while"
            };
            self.check_loop_end(kind, &keyword_pos);
        }
        // @PLN86 3.1 — on pass 2 (complete IR), a sandboxed `while` is admitted only
        // if it carries a compiler-checked decreasing variant; otherwise it is an
        // unbounded loop, recorded for the totality admission.  The parser uniquely
        // knows this is a `while` (the IR can't tell it from a bounded comprehension
        // `Loop`).  Keyed by def; the bound result is stable so re-entry is safe.
        if self.in_sandbox && !self.first_pass && !counted {
            self.sandbox_unbounded_loops
                .entry(self.context)
                .or_insert(while_pos);
        }
        *code = v_loop(vec![break_if, body], "while");
    }

    pub(crate) fn change_var(&mut self, code: &Value, tp: &Type) -> bool {
        if let Value::Var(v_nr) = code {
            // #328: `x = x.next` would give x a SELF-dep ("x borrows from
            // x") — a degenerate borrow that flips the var into the
            // dependent-view codegen class (InitCreateStack) and corrupts
            // the frame.  Strip the self-entry; the remaining deps (if
            // any) still carry the real borrow sources.  The pre-Set free
            // stays safe: codegen's S1 guard skips it whenever the RHS
            // reads `v` itself.
            //
            // Both RECORD kinds, and only those.  A struct-enum is a record reached
            // through a `DbRef` exactly as a struct is (`data::is_dbref` names the two
            // together), and `Type::Enum` was outside the pattern: `e: Sh = Circle{r: 1}`
            // gave `e` the dep `[e]`, `owns_displaced_store` read the non-empty list as
            // BORROWED (`@FR-O-Proxy`), and a later join reassignment never freed the store
            // it displaced — one leak per execution on both backends.  The
            // COLLECTION kinds are deliberately not here: for a `vector` or a `text` the
            // self-dep is the re-init-in-place ownership marker that
            // `formal/ownership.md` (g) reads as `Owned` (`t = "{t}x"`), not a degenerate
            // borrow — 6418 of them in the corpus against no `Enum` at all.  `retain`
            // rather than `Deps::frame`, so a list keeps the dep SPACE it arrived in.
            let stripped: Type;
            let tp = if let Some(deps) = tp.borrow_deps()
                && matches!(tp, Type::Reference(_, _) | Type::Enum(_, true, _))
                && deps.contains(v_nr)
            {
                let mut kept = deps.clone();
                kept.retain(|d2| d2 != v_nr);
                stripped = tp.with_deps(&kept);
                &stripped
            } else {
                tp
            };
            if self.first_pass && self.vars.exists(*v_nr) {
                // A declared local's type is its declaration's, never stale.
                let untyped = tp.is_unknown()
                    && !self.vars.tp(*v_nr).is_unknown()
                    && !self.vars.is_declared(*v_nr);
                self.vars.note_pass1_bind(*v_nr, untyped);
            }
            self.change_var_type(*v_nr, tp);
            true
        } else {
            false
        }
    }

    pub(crate) fn change_var_type(&mut self, v_nr: u16, tp: &Type) {
        // Plan-22 phase 02d-iii.c — preserve the boxed scalar's
        // `Reference(__cell_<T>, _)` type when an assignment's
        // RHS would otherwise revert it.  `parse_assign_op`
        // calls `change_var(to, &s_type)` after parsing the
        // RHS; without this guard, every `n = expr` line in
        // the body would undo the type flip the moment the
        // body walk begins.  Fires only when the current type
        // is a `__cell_*` Reference AND the new type is the
        // cell's value type (the safe "scalar-into-boxed-scalar"
        // overwrite), leaving every other re-typing untouched.
        //
        // Dormant in production today (02d-iii.a's flip is
        // dormant — no variable carries `Reference(__cell_*, _)`).
        // Activates in 02d-iii.e together with the flip.
        if !self.first_pass
            && self.vars.exists(v_nr)
            && let Some(d) = crate::parser::vectors::boxed_cell_def(self.vars.tp(v_nr), &self.data)
            && let Some(value_attr) = self.data.def(d).attributes().first()
            && value_attr.name == "value"
            // Compared through `.base()`: assigning a dense `Ï` into a `Ï?` cell is the
            // scalar-into-boxed-scalar overwrite this guard exists for, and without the peel
            // the flip is reverted on the first `x = â¦` in the body.
            && (value_attr.typedef.base().is_equal(tp.base())
                || self.data.same_nullable_struct(&value_attr.typedef, tp).is_some()
                || self.data.nullable_struct_payload(&value_attr.typedef).is_some_and(
                    |s| matches!(tp.base(), Type::Reference(d, _) if *d == s),
                )
                || (matches!(value_attr.typedef.base(), Type::Integer(_))
                    && matches!(tp.base(), Type::Integer(_))))
        {
            return;
        }
        let chg = self
            .vars
            .change_var_type(v_nr, tp, &self.data, &mut self.lexer);
        if chg
            && !tp.is_unknown()
            && let Type::Vector(elm, _) = tp
        {
            self.data.vector_def(&mut self.lexer, elm);
        }
    }

    /// Check for iteration-safety violation on `+=` to collections; emit diagnostics.
    /// Only a VECTOR walk refuses it: the walk reads each appended element in turn, so a
    /// body that appends to the vector it walks never ends (`@FR-I-For` states the refusal).
    /// A keyed walk has a meaning for the append and keeps it: a `sorted` or an `index`
    /// resumes by key (`@FR-I-Resume`), and a `hash`, `spatial` or `trie` walks the snapshot
    /// it took at its first step, which a record added later is not in (`@FR-I-Snapshot`).
    pub(crate) fn check_iter_safety(&mut self, to: &Value, f_type: &Type, op: &str) {
        // `@FR-B-Ref-Uniform`: a `&` collection parameter is the collection it links — the
        // shape is asked of the peeled type, or an append to a walked `&vector` went unrefused.
        if self.first_pass || op != "+=" || !matches!(f_type.peel_link(), Type::Vector(_, _)) {
            return;
        }
        if let Value::Var(lhs_nr) = to
            && self.vars.is_iterated_var(*lhs_nr)
        {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Cannot add elements to '{}' while it is being iterated — \
use a separate collection or add after the loop",
                self.vars.name(*lhs_nr)
            );
        } else if !matches!(to, Value::Var(_)) && self.vars.is_iterated_value(to) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Cannot add elements to a collection while it is being iterated — \
use a separate collection or add after the loop"
            );
        }
    }

    /// `@FR-I-For` — warn when a loop body writes a place its loop's source read.  The loop
    /// took its range bounds and its text source once, before the first round, so the write
    /// cannot change how many rounds run or what text is walked; a program that expected it
    /// to (a queue grown under `0..len(q)`) now computes something else, which is why this is
    /// a warning and not advice.  Asked at the assignment path's one entry, beside the const
    /// guard, so every route that lowers a write is covered.  A write through a callee is not
    /// seen: the loop's answer is still the rule's, only the notice is missing.
    fn check_loop_source_write(&mut self, to: &Value, op: &str, f_type: &Type) {
        // An append to a vector a loop walks is refused outright (`check_iter_safety`), and
        // one to a `sorted` or an `index` is seen by the walk (`@FR-I-Resume`); only a
        // REPLACING write is this notice's.
        if op != "="
            && (matches!(f_type.peel_link().base(), Type::Vector(..))
                || crate::data::is_keyed(f_type.peel_link().base()))
        {
            return;
        }
        let Some((place, innermost)) = self.vars.loop_source_written(to) else {
            return;
        };
        let root = lhs_base_var(&place, &self.data);
        if root == u16::MAX || self.first_pass {
            return;
        }
        let name = self.vars.written_name(root).to_string();
        // A store-kind text link is spelled as the field it names, but the author wrote `t`.
        let what = if matches!(place.unspan(), Value::Var(_)) || self.vars.is_store_text_link(root)
        {
            format!("`{name}`")
        } else {
            format!("a field of `{name}`")
        };
        // Held to the end of the statement: a write the loop leaves right after (a `return`,
        // or a `break` of the loop that read the place) runs no further round, so nothing
        // computes differently and the notice would only be noise (`settle_loop_write`).
        self.settle_loop_write();
        self.pending_loop_write = Some((
            self.lexer.report_position(),
            what,
            innermost,
            self.block_path.len(),
        ));
    }

    /// Raise the held `loop-source-written` notice — unless the statement that follows the
    /// write leaves the loop before another round: a `return`, or a `break` out of the loop
    /// whose source the write changed.  Asked where a block's next statement starts, so a
    /// block that ends after the write (its loop body going round again) raises it — but only
    /// by the block that holds the writing statement or one around it: a block INSIDE the
    /// write (a comprehension's body on its right-hand side) is not what follows it.
    pub(crate) fn settle_loop_write(&mut self) {
        if self
            .pending_loop_write
            .as_ref()
            .is_some_and(|p| self.block_path.len() > p.3)
        {
            return;
        }
        let Some((at, what, innermost, _)) = self.pending_loop_write.take() else {
            return;
        };
        if self.lexer.peek_token("return") || (innermost && self.lexer.peek_token("break")) {
            return;
        }
        diagnostic_at!(
            self.lexer,
            &at,
            Level::Warning,
            code = "loop-source-written",
            "the loop read {what} once, before its first round, so this write does not change \
             what the loop walks — to loop until a condition changes, use `while`"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("take {what} into a local before the loop"),
            condition: Some(
                "if the loop is meant to run over the value it started with, the local says so \
                 and the write no longer reads as if it moved the loop"
                    .to_string(),
            ),
            edit: None,
            concept: "for loops",
            concept_ref: "@F28",
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "loop with `while`, testing the end each round".to_string(),
            condition: Some(
                "if the loop is meant to follow the end as the body moves it — a queue that \
                 grows while it is read"
                    .to_string(),
            ),
            edit: None,
            concept: "for loops",
            concept_ref: "@F28",
        });
    }

    /// Decides @FR-B-Copy vs @FR-B-View / @FR-B-View-Base for a whole-value vector bind:
    /// off an OWNED base a collection projection copies, off a BORROWED one it views.
    ///
    /// The pure selector for the @C86 whole-value vector bind at `parse_assign_op`'s copy
    /// branch — the rule rationale lives on the `VecBind` variants, and the branch applies
    /// mechanics only.  Runs on BOTH passes: `change_var` re-types per pass, and emission
    /// is pass-2, so a pass-1 answer that differs is a re-type, not a disagreement.
    #[allow(clippy::too_many_arguments)]
    fn classify_vec_bind(
        &self,
        code: &Value,
        op: &str,
        var_nr: u16,
        f_type: &Type,
        s_type: &Type,
    ) -> VecBind {
        // Read both sides through `base()`.  `vector<τ>?` is `Optional(Vector(τ))` — the
        // same storage behind a nullability marker (`@FR-L-Null`) — and matching the bare
        // spelling alone answered `NotABind` for it, so the whole-value copy this selector
        // exists to pick never ran and the bind stayed an ALIAS: `b = a; a[1] = 99` then
        // read 99 through `b`, against `@FR-B-Copy`.  Nullability is not one of
        // that rule's three exceptions — a struct PROJECTION, a BORROWED base, an INDEX or
        // nested read — and this selector already distinguishes all three.  The keyed kinds
        // take the same peel and copy correctly; this is
        // their sibling, and `@FR-L-Null` is the reason both are the same question.
        if op != "="
            || var_nr == u16::MAX
            || !matches!(f_type.base(), Type::Unknown(_) | Type::Vector(_, _))
            || !matches!(s_type.base(), Type::Vector(_, _))
        {
            return VecBind::NotABind;
        }
        self.collection_bind_source(code, var_nr)
    }

    /// Is this keyed bind's source a PROJECTION that `@FR-B-View-Depth` / `@FR-B-View-Base`
    /// make a view — a field read or a tuple member that `collection_bind_source` does not
    /// answer as a copy?  Only projections are asked: a call or a branch is a value of its
    /// own, whatever the classifier says about it.  So is a call that answers a place
    /// (`@FR-B-RefType-Return`): a plain bind of it copies what the place holds.
    fn keyed_projection_views(&self, code: &Value, var_nr: u16) -> bool {
        let projection = matches!(code.unspan(), Value::TupleGet(_, _))
            || matches!(code.unspan(), Value::Call(d, _) if *d == self.data.def_nr("OpGetField"));
        projection && matches!(self.collection_bind_source(code, var_nr), VecBind::NotABind)
    }

    fn owned_base_place_arg(&self, arg: &Value) -> bool {
        match arg.unspan() {
            Value::Var(bv) if matches!(self.vars.tp(*bv).base(), Type::Reference(_, _)) => {
                // @FR-O-Proxy asks copy — chooses copy-vs-alias; authorises no free
                self.vars.tp(*bv).base().depend().is_empty()
            }
            Value::Var(bv) if matches!(self.vars.tp(*bv).base(), Type::Tuple(_)) => {
                !self.vars.is_argument(*bv)
            }
            // A fresh temporary record (`mk_box().vec_mut()`) owns its store for the
            // statement; copying detaches `cp` before that temporary store is released.
            Value::Call(cd, _)
                if (*cd as usize) < self.data.definitions.len()
                    && !self.data.def(*cd).returned_ref
                    && !self.data.def(*cd).returns_borrowed_view() =>
            {
                true
            }
            _ => false,
        }
    }

    fn place_call_bind_from_param_type(
        &self,
        param_tp: &Type,
        arg: &Value,
        var_nr: u16,
    ) -> VecBind {
        if crate::parser::vectors::is_collection(param_tp.peel_link().base()) {
            let res = self.collection_bind_source(arg, var_nr);
            return if matches!(res, VecBind::SelfAssign) {
                VecBind::CopyVar
            } else {
                res
            };
        }
        if self.owned_base_place_arg(arg) {
            VecBind::CopyOwnedField
        } else {
            VecBind::NotABind
        }
    }

    /// `@FR-B-RefType-Return`, `@FR-B-Copy`, `@FR-B-View-Base`, `@FR-B-View-Depth` — classify a
    /// plain collection bind whose source is a `-> &…` place-returning call (`cp = b.vec_mut()`)
    /// by substituting the caller's argument into the callee's returned place shape: a direct
    /// `&collection` parameter forwards `collection_bind_source` on that argument, a one-level
    /// field/tuple read copies when the argument is an owned base (`CopyOwnedField`) and views
    /// when borrowed (`NotABind`), and a deeper or indexed projection views (`NotABind`).
    fn place_call_bind_source(&self, code: &Value, var_nr: u16, depth: u8) -> Option<VecBind> {
        if depth > 8 {
            return Some(VecBind::NotABind);
        }
        let (callee_def, args): (Option<u32>, &[Value]) = match code.unspan() {
            Value::Call(d, args)
                if (*d as usize) < self.data.definitions.len()
                    && self.data.def(*d).returned_ref =>
            {
                (Some(*d), args)
            }
            Value::CallRef(fv, args)
                if self
                    .vars
                    .tp(*fv)
                    .function_consts()
                    .is_some_and(crate::data::ConstParams::ret_ref) =>
            {
                (self.vars.fn_lambda_of(*fv), args)
            }
            _ => return None,
        };
        let Some(d) = callee_def else {
            // Dynamic `fn(…) -> &collection` with no known lambda body: inspect the parameter
            // index recorded on the function's return deps (or parameter 0 when unambiguous).
            if let Value::CallRef(fv, _) = code.unspan()
                && let Type::Function(params, ret, ..) = self.vars.tp(*fv).base()
                && let Some(idx) = ret
                    .depend()
                    .first()
                    .map(|p| *p as usize)
                    .or_else(|| (params.len() == 1).then_some(0))
                && let Some(arg) = args.get(idx)
            {
                return Some(self.place_call_bind_from_param_type(&params[idx], arg, var_nr));
            }
            return Some(VecBind::NotABind);
        };
        let n_params = self.data.def(d).attributes.len();
        let body = &self.data.body(d).code;
        if matches!(body, Value::Null) {
            if n_params > 0
                && let Some(arg) = args.first()
            {
                let p0_tp = &self.data.def(d).attributes[0].typedef;
                return Some(self.place_call_bind_from_param_type(p0_tp, arg, var_nr));
            }
            return Some(VecBind::NotABind);
        }
        let mut leaves = Vec::new();
        Self::collect_return_place_leaves(body, &mut leaves);
        if leaves.is_empty() {
            return Some(VecBind::NotABind);
        }
        let mut combined: Option<VecBind> = None;
        for leaf in leaves {
            let verdict = self.classify_callee_place_leaf(leaf, n_params, args, var_nr, depth);
            let verdict = if matches!(verdict, VecBind::SelfAssign) {
                VecBind::CopyVar
            } else {
                verdict
            };
            match &combined {
                None => combined = Some(verdict),
                Some(prev)
                    if matches!(
                        (prev, &verdict),
                        (VecBind::NotABind, _) | (_, VecBind::NotABind)
                    ) =>
                {
                    return Some(VecBind::NotABind);
                }
                Some(_) => {}
            }
        }
        Some(combined.unwrap_or(VecBind::NotABind))
    }

    fn collect_return_place_leaves<'a>(val: &'a Value, out: &mut Vec<&'a Value>) {
        match val.unspan() {
            Value::Return(inner) => {
                if !matches!(inner.unspan(), Value::Null) {
                    Self::collect_return_place_leaves(inner, out);
                }
            }
            Value::Block(bl) => {
                if bl.name == "ncr"
                    && let Some(Value::Set(tmp, rhs)) = bl.operators.first().map(Value::unspan)
                    && matches!(bl.operators.last().map(Value::unspan), Some(Value::Var(v)) if v == tmp)
                {
                    Self::collect_return_place_leaves(rhs, out);
                    return;
                }
                for op in &bl.operators {
                    Self::scan_explicit_returns(op, out);
                }
                if let Some(last) = bl.operators.last()
                    && !matches!(last.unspan(), Value::Return(_))
                {
                    Self::collect_return_place_leaves(last, out);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    Self::scan_explicit_returns(op, out);
                }
                if let Some(last) = ops.last()
                    && !matches!(last.unspan(), Value::Return(_))
                {
                    Self::collect_return_place_leaves(last, out);
                }
            }
            Value::If(_, t, e) => {
                Self::collect_return_place_leaves(t, out);
                if !matches!(e.unspan(), Value::Null) {
                    Self::collect_return_place_leaves(e, out);
                }
            }
            other => out.push(other),
        }
    }

    fn scan_explicit_returns<'a>(val: &'a Value, out: &mut Vec<&'a Value>) {
        match val.unspan() {
            Value::Return(inner) => {
                if !matches!(inner.unspan(), Value::Null) {
                    Self::collect_return_place_leaves(inner, out);
                }
            }
            Value::Block(bl) => {
                for op in &bl.operators {
                    Self::scan_explicit_returns(op, out);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    Self::scan_explicit_returns(op, out);
                }
            }
            Value::If(_, t, e) => {
                Self::scan_explicit_returns(t, out);
                Self::scan_explicit_returns(e, out);
            }
            _ => {}
        }
    }

    fn peel_callee_param_var(&self, v: &Value, n_params: usize) -> Option<usize> {
        match v.unspan() {
            Value::Var(p) if (*p as usize) < n_params => Some(*p as usize),
            Value::Call(d, a)
                if (*d as usize) < self.data.definitions.len()
                    && self.data.def(*d).name() == "OpVarRef"
                    && a.len() == 1 =>
            {
                self.peel_callee_param_var(&a[0], n_params)
            }
            Value::Call(d, a)
                if (*d as usize) < self.data.definitions.len()
                    && self.data.def(*d).name() == "OpGetField"
                    && a.len() >= 2
                    && matches!(a[1].unspan(), Value::Int(0))
                    && matches!(a[0].unspan(), Value::Call( inner_d, _)
                        if (*inner_d as usize) < self.data.definitions.len()
                            && self.data.def(*inner_d).name() == "OpVarRef") =>
            {
                self.peel_callee_param_var(&a[0], n_params)
            }
            _ => None,
        }
    }

    fn classify_callee_place_leaf(
        &self,
        leaf: &Value,
        n_params: usize,
        args: &[Value],
        var_nr: u16,
        depth: u8,
    ) -> VecBind {
        if let Some(p) = self.peel_callee_param_var(leaf, n_params) {
            return args.get(p).map_or(VecBind::NotABind, |arg| {
                self.collection_bind_source(arg, var_nr)
            });
        }
        match leaf.unspan() {
            Value::Call(op_d, op_args)
                if *op_d == self.data.def_nr("OpGetField") && !op_args.is_empty() =>
            {
                let Some(p) = self.peel_callee_param_var(&op_args[0], n_params) else {
                    return VecBind::NotABind;
                };
                let Some(arg) = args.get(p) else {
                    return VecBind::NotABind;
                };
                if self.owned_base_place_arg(arg) {
                    VecBind::CopyOwnedField
                } else {
                    VecBind::NotABind
                }
            }
            Value::TupleGet(p, _) if (*p as usize) < n_params => {
                if args
                    .get(*p as usize)
                    .is_some_and(|arg| self.owned_base_place_arg(arg))
                {
                    VecBind::CopyOwnedField
                } else {
                    VecBind::NotABind
                }
            }
            Value::Call(inner_d, inner_args)
                if (*inner_d as usize) < self.data.definitions.len()
                    && self.data.def(*inner_d).returned_ref =>
            {
                // Substitute any bare parameter args of the outer callee with the outer caller's
                // arguments; any non-param projection inside `inner_args` means >= 2 hops -> view.
                let mut subst_args = Vec::with_capacity(inner_args.len());
                for ia in inner_args {
                    if let Some(p) = self.peel_callee_param_var(ia, n_params)
                        && let Some(outer_arg) = args.get(p)
                    {
                        subst_args.push(outer_arg.clone());
                    } else {
                        subst_args.push(Value::Null);
                    }
                }
                let synthetic = Value::Call(*inner_d, subst_args);
                self.place_call_bind_source(&synthetic, var_nr, depth + 1)
                    .unwrap_or(VecBind::NotABind)
            }
            _ => VecBind::NotABind,
        }
    }

    /// `@FR-B-Copy` vs `@FR-B-View` / `@FR-B-View-Base` / `@FR-B-View-Depth` for a bind of a
    /// whole COLLECTION, asked of its source alone — one home for the vector and the keyed
    /// kinds, whose answers are the same rule.  A whole variable (a capture, a constant read)
    /// and a one-level projection off an OWNED record or tuple copy; every other projection —
    /// a nested field read, a read through an element, a read off a borrowed base — is a view
    /// (`NotABind`), as is every shape that is not a projection at all.
    fn collection_bind_source(&self, code: &Value, var_nr: u16) -> VecBind {
        // The bare-Var test is deliberately NOT unspanned (a Span-wrapped RHS
        // lowers elsewhere); the field-read and self-assign tests are.
        //
        // …and a CAPTURE is that same whole value wearing a different op.  A closure reads
        // its capture out of the closure record, so the source arrives as
        // `OpGetDbRef(__closure, off)` rather than as a `Var`, and the selector answered
        // `NotABind`: `e = q` inside a closure stayed an ALIAS, so `e += […]` grew the
        // captured `q` and `e[0].a = 99` reached it — against `@FR-B-Copy`, which makes a
        // plain bind of a whole heap value INDEPENDENT (loft#1489).  The two passes did not
        // even agree: on pass 1 the capture is still a placeholder `Var`, so pass 1 answered
        // `CopyVar` and pass 2 `NotABind` for one body.  This is the FIFTH time this family's
        // selector has been the narrow part while its lowering was already right — P261 and
        // the field, capture and keyed-capture readers are the others, and `reads_a_capture_whole` is
        // where the shape now lives so a sixth reader does not re-spell it.
        // loft#1686 — a top-level VECTOR constant's use site answers `OpConstRef(k)`, a
        // view of the write-locked constant store, and bound to a local it is a whole-value
        // read exactly like a bare variable: the bind COPIES (@C86, `@FR-B-Copy`).  Left an
        // alias, the first write through the local reached the lock — "Write to read-only
        // store … locked by: Store::lock" on both backends, in every spelling (`v = NAMES`,
        // a `??` or `if` arm, a typed local, a parameter the callee appends to).  The view a
        // read-only bind could keep is `(R-Const)`'s elision, decided post-parse from the
        // local's uses, never this verdict's; a literal-bodied function stays the road to it.
        let is_bare_var = matches!(code, Value::Var(_))
            || self.reads_a_capture_whole(code)
            || self.is_const_view(code);
        // A field of an OPEN instance (`Parser::TV_FIELD`, deferred to each monomorph) is the
        // other spelling of the `OpGetField` read below, and its receiver is the base asked
        // about: `v = b.items` in a generic body copies as its twin does (@PLN236 P4-D15).
        let open_root = Self::open_field_place(code).map(|(_, _, receiver)| receiver);
        let owned_field_read = if let Some(receiver) = &open_root {
            if let Value::Var(bv) = receiver.unspan() {
                // @FR-O-Proxy asks copy — a receiver that owns its record is no view, so the
                // bind copies the field; it chooses copy-vs-alias and authorises no free.
                matches!(self.vars.tp(*bv).base(), Type::Reference(_, _))
                    && self.vars.tp(*bv).base().depend().is_empty()
            } else {
                false
            }
        } else if let Value::Call(d, args) = code.unspan() {
            let root_arg = if *d == self.data.def_nr("OpGetField") {
                args.first()
            } else if (*d as usize) < self.data.definitions.len() && self.data.def(*d).returned_ref
            {
                let p = if self.data.def(*d).returned_ref_param == u16::MAX {
                    0
                } else {
                    self.data.def(*d).returned_ref_param as usize
                };
                args.get(p)
            } else {
                None
            };
            matches!(
                root_arg.map(Value::unspan),
                Some(Value::Var(bv))
                    if matches!(self.vars.tp(*bv).base(), Type::Reference(_, _))
                        // @FR-O-Proxy asks copy — chooses copy-vs-alias; authorises no free.
                        && self.vars.tp(*bv).base().depend().is_empty()
            )
        } else {
            false
        };
        // A vector member read off an OWNED tuple local (`a = t.0`) is the same one-level
        // projection — `@FR-L-Tuple` makes the tuple a struct — and copies for the same
        // reason; off a parameter or a linked local it stays the view
        // `@FR-B-View-Base` says.
        // The base's own member deps name its frame-local backings (a copied member depends
        // on the store it was copied into), never a borrow of another variable — a `&` link
        // is a `RefVar`, not a `Tuple` — so ownership here is "a local that is not a parameter".
        let owned_tuple_member = matches!(code.unspan(), Value::TupleGet(bv, _)
            if matches!(self.vars.tp(*bv).base(), Type::Tuple(_)) && !self.vars.is_argument(*bv));
        if is_bare_var {
            if matches!(code.unspan(), Value::Var(rhs) if *rhs == var_nr) {
                return VecBind::SelfAssign;
            }
            return VecBind::CopyVar;
        }
        if owned_field_read
            || owned_tuple_member
            || (self.has_no_one_lift(var_nr) && self.reads_a_made_choice(code))
        {
            return VecBind::CopyOwnedField;
        }
        if let Some(v) = self.place_call_bind_source(code, var_nr, 0) {
            return v;
        }
        VecBind::NotABind
    }

    /// Does `code` read a member of a `??` whose subject is a record made for it
    /// (`(may(k) ?? mk(7)).l`)?  A local bound to it alone views the subject's temporary; one that
    /// another bind gives a value too owns its store, so the member is copied into it, as
    /// [`Parser::name_rebound_record`] has a call's (`@FR-B-Copy`).
    fn reads_a_made_choice(&self, code: &Value) -> bool {
        let Value::Call(d, args) = code.unspan() else {
            return false;
        };
        *d == self.data.def_nr("OpGetField")
            && matches!(args.first().map(Value::unspan), Some(Value::Block(bl))
                if bl.name == "ncc"
                    && matches!(bl.operators.last().map(Value::unspan), Some(Value::If(_, subject, _))
                        if matches!(subject.unspan(), Value::Var(t)
                            // @FR-O-Proxy asks copy — chooses copy-vs-alias; authorises no free.
                            if self.vars.tp(*t).depend().is_empty())))
    }

    /// Does the copy refill a FRESH store of the local's own, rather than the one the local
    /// holds?  `@FR-O-Proxy` answers by ownership (`vector_needs_db`: a local with no deps owns
    /// the store it holds, so that store is cleared and refilled), and one place cannot ask the
    /// proxy: an ARM of a value branch, where the local carries the branch's JOIN deps and so
    /// reads as a borrower of a store it may not hold at all — a nullable local's sentinel, or
    /// the other arm's source — so refilling it in place cleared through a null or into a
    /// variable the other arm names.  A by-value parameter is never the destination: it is not
    /// the target of `=` (`@FR-F-ParamNoAssign`).
    fn vec_copy_needs_db(&self, var_nr: u16, elm_tp: &Type, in_arm: bool) -> bool {
        in_arm || self.vector_needs_db(var_nr, elm_tp, true)
    }

    /// Is `src`, the source of a whole-value bind, a PLACE — a variable, or a projection
    /// chain out of one — so the bind COPIES it (`(B-Copy)`, loft#1840)?  A call is never one,
    /// whatever its first argument: a fresh value from a call or a literal BUILDS the local.
    /// A source this declines (a `??` over a place, a call handing its argument back) keeps
    /// the local unmarked, which costs a `lost-write` that might have fired and never one
    /// that names a copy that did not happen.
    fn is_copied_place(&self, src: &Value) -> bool {
        match src.unspan() {
            Value::Var(_) => true,
            // A text field read is a VALUE read to the projection walk, and a place all the
            // same: `t = s.name` copies the field's text.
            Value::Call(d, args) if self.data.def(*d).name() == "OpGetText" => {
                args.first().is_some_and(|base| self.is_copied_place(base))
            }
            _ => crate::use_analysis::projection_container_var(&self.data, src).is_some(),
        }
    }

    /// The lowering a whole-value vector bind's verdict asks for, applied in place to
    /// `code`, the source, for the local `to` (`var_nr`): nothing for the identity, else the
    /// local's own store — allocated when it owns none, cleared when it does — refilled with
    /// a deep copy of the source's elements.  Fires on BOTH passes (`change_var` types the
    /// local each pass and the field-read strip advances the `_elm_N` counter on the first,
    /// so the `__vdb_N` dep is created identically); the ops are emitted on the second.
    #[allow(clippy::too_many_arguments)] // the copy arm's own inputs, plus where it sits
    fn lower_vec_copy_bind(
        &mut self,
        code: &mut Value,
        vec_bind: &VecBind,
        to: &Value,
        var_nr: u16,
        s_type: &Type,
        lhs_parent_tp: &Type,
        in_arm: bool,
    ) {
        let Type::Vector(elm_tp, _) = s_type.base() else {
            return;
        };

        // `v = v` self-assign — emit nothing rather than clear+reappend
        // off the same storage.
        if matches!(vec_bind, VecBind::SelfAssign) {
            *code = Value::Insert(Vec::new());
            return;
        }
        // loft#1840 — `(B-Copy)`: this local now holds a COPY of a place, so a `+=` into it
        // that nothing reads is a lost write.  A source that is no place (a literal, a call's
        // fresh value) builds the local rather than copying into it.
        if self.is_copied_place(code) && var_nr < self.vars.count() {
            self.vars.mark_copy_bound(var_nr);
        }
        let elm_tp_clone = (**elm_tp).clone();
        let dense = Type::Vector(Box::new(elm_tp_clone.clone()), Deps::none());
        // The COPY is what the selector decided; whether the value may be ABSENT is the
        // source's own fact and survives it.  Dropping the marker here would make the
        // destination non-null and lose the null arm.
        let vec_tp = if matches!(s_type, Type::Optional(_)) {
            Type::Optional(Box::new(dense))
        } else {
            dense
        };
        self.change_var(to, &vec_tp);
        let field_read = matches!(vec_bind, VecBind::CopyOwnedField);
        // #426 — a struct vector-FIELD read (`af = bx.v`, `field_read`) must
        // strip `af`'s inherited base dep on BOTH passes, then consume one
        // `elm`-name slot on both.  `Function::unique`'s per-prefix counter has
        // to advance IDENTICALLY across passes: a family created on only one
        // pass shifts every other family's numbering, so a later `_elm_N`
        // re-resolves to a pass-1 var backed by a different store — silent
        // corruption (a nested vector literal `[[…]]` after `af = bx.v` built
        // its inner element into an orphaned store, reading back len 0).  The
        // field-read used to take the whole pass-2-only branch below, so on
        // pass 1 its dep stayed non-empty (`vector_needs_db` false → no `elm`)
        // while pass 2 stripped it (`vector_needs_db` true → one `elm`): a
        // one-slot drift.  Stripping + advancing the counter on pass 1 too
        // removes the drift.  The var-copy case (`b = a`) is untouched here —
        // its strip stays pass-2-only (line below), since it never had the
        // pass-1 dep-mismatch (the RHS var already owns an independent store).
        if field_read && self.first_pass {
            let inherited = self.vars.tp(var_nr).depend();
            for d in inherited {
                self.vars.make_independent(var_nr, d);
            }
            if self.vec_copy_needs_db(var_nr, &elm_tp_clone, in_arm) {
                self.unique_elm_var(lhs_parent_tp, &elm_tp_clone, var_nr);
            }
            return;
        }
        // A copy written into a branch ARM allocates on pass 2 whatever the local
        // holds (`vec_copy_needs_db`'s `in_arm` leg), so its `_elm_N` has to be minted on pass
        // 1 as well, or every later element temp in the function shifts by one between the
        // passes and one of them meets a different element type: `v = x ?? mk(i)` sunk into
        // its arms inside a loop, then `u += [[7]]` and a nested push, was refused with
        // "Variable '_elm_3' cannot change type …" — an internal name, on a valid program, on
        // both backends.  Only the `in_arm` leg is mirrored: it is the one that answers the
        // same on both passes, where the plain bind's own allocation test does not (it asks
        // whether a `__vdb` already exists, which pass 1 is what creates).
        if in_arm && self.first_pass {
            self.unique_elm_var(lhs_parent_tp, &elm_tp_clone, var_nr);
        }
        if !self.first_pass {
            // Break the alias.  The standard type-inference copied the RHS
            // var's store dep onto v (making v *borrow* rhs's storage — the
            // dangling-on-scope-exit hazard, and the no-own-store
            // crash on first assignment).  Strip rhs's deps from v so v gets
            // its OWN store.  This is a no-op when v already owns an
            // independent store (`v = [9]; v = a` reassignment), so that case
            // still takes the clear+refill path below.  (Mirrors the keyed
            // var-to-var deep-copy dep-strip.)
            if let Value::Var(rhs_var) = code.unspan() {
                self.vars.make_independent(var_nr, *rhs_var);
                for d in self.vars.tp(*rhs_var).depend() {
                    self.vars.make_independent(var_nr, d);
                }
            } else {
                // #415 — field-read RHS (`af = bx.v`): there is no rhs_var,
                // but `af` inherited the base's dep ({bx}) during type
                // resolution.  Strip af's own inherited deps so
                // `vector_needs_db` below sees an empty dep and allocates af
                // its OWN store; otherwise it takes the reassignment/clear arm,
                // af never owns a store, and the alias to bx's field persists.
                // The OpAppendVector then deep-copies the field's elements in.
                let inherited = self.vars.tp(var_nr).depend();
                for d in inherited {
                    self.vars.make_independent(var_nr, d);
                }
            }
            // Narrow-aware element type (see `append_elem_tp`).
            let rec_tp = Value::Int(self.append_elem_tp(&elm_tp_clone));
            let mut stmts = Vec::new();
            let op = if matches!(self.vars.tp(var_nr), Type::Optional(_)) {
                "OpReplaceVector"
            } else {
                "OpAppendVector"
            };
            if self.vec_copy_needs_db(var_nr, &elm_tp_clone, in_arm) {
                // First assignment: v owns no store yet — allocate one.
                let elm_var = self.unique_elm_var(lhs_parent_tp, &elm_tp_clone, var_nr);
                let db = self.insert_new(var_nr, elm_var, &elm_tp_clone, &mut stmts);
                self.vars.depend(var_nr, db);
                stmts.push(self.cl(op, &[to.clone(), code.clone(), rec_tp]));
            } else if code.reads_var(var_nr) {
                // Reassignment whose RHS reads `var_nr` (`cp = id_vec(cp)`): copy the RHS into
                // a scratch store before clearing `var_nr` so the clear does not wipe the source.
                let dep_free = Type::Vector(Box::new(elm_tp_clone.clone()), Deps::none());
                let tmp = self.create_unique("_vcopy_rhs", &dep_free);
                self.vars.defined(tmp);
                stmts.extend(self.vector_db(&elm_tp_clone, tmp));
                stmts.push(self.cl(op, &[Value::Var(tmp), code.clone(), rec_tp.clone()]));
                stmts.push(self.cl("OpClearVector", std::slice::from_ref(to)));
                stmts.push(self.cl(op, &[to.clone(), Value::Var(tmp), rec_tp]));
            } else {
                // Reassignment: v already owns a store — clear, then refill.
                stmts.push(self.cl("OpClearVector", std::slice::from_ref(to)));
                stmts.push(self.cl(op, &[to.clone(), code.clone(), rec_tp]));
            }
            *code = Value::Insert(stmts);
        }
    }

    /// Copy a collection VALUE into a fresh local that owns its own buffer, and answer that
    /// local.  `tail` becomes `Insert([<buffer alloc>, OpAppendVector(tmp, <value>, …), tmp])`,
    /// so it still yields a collection wherever it stood.
    ///
    /// The collection counterpart of [`Parser::materialize_view_value`], and the way to make a
    /// collection expression independent of the store it was read OUT of.  The copy itself
    /// stays in [`Parser::lower_vec_copy_bind`] — its one home — rather than being restated
    /// here: that routine owns the dep-strip, the buffer allocation and the two-pass counter
    /// parity, and a second copy of any of the three would drift from it.
    ///
    /// Answers `u16::MAX` when no local could be minted, which leaves `tail` untouched.
    pub(crate) fn materialize_collection_value(&mut self, tail: &mut Value, s_type: &Type) -> u16 {
        let tmp = self.create_unique("__blk_val", &s_type.without_deps());
        if tmp == u16::MAX {
            return u16::MAX;
        }
        self.vars.defined(tmp);
        // The KEYED kinds are not `Type::Vector`, and their deep copy is `OpReplaceKeyed`
        // rather than an element append, so they take their own leg.  The temp is minted
        // ABOVE this split, on both passes and for either kind: `create_unique`'s per-prefix
        // counter has to advance identically across the two passes, and a leg that minted on
        // pass 2 alone would shift every later `__blk_val` by one.
        if crate::parser::vectors::is_keyed(s_type) {
            return self.materialize_keyed_value(tail, s_type, tmp);
        }
        let to = Value::Var(tmp);
        let mut code = std::mem::replace(tail, Value::Null);
        // `CopyOwnedField` is what this IS — a projection read out of a record the caller
        // owns — and it is the verdict that strips the inherited dep so the temp is given a
        // buffer of its own instead of aliasing the field.
        self.lower_vec_copy_bind(
            &mut code,
            &VecBind::CopyOwnedField,
            &to,
            tmp,
            s_type,
            &Type::Void,
            false,
        );
        // Pass 1 emits nothing (it only advances the counters), so there is no `Insert` to
        // extend and the tail keeps the value it had — the shape both passes must agree on.
        if let Value::Insert(ops) = &mut code {
            ops.push(Value::Var(tmp));
            *tail = code;
        } else {
            *tail = code;
            return u16::MAX;
        }
        tmp
    }

    /// The keyed half of [`Parser::materialize_collection_value`]: deep-copy a keyed
    /// collection value into `tmp` through `OpReplaceKeyed`, the same copy a keyed local's
    /// `s = other` bind takes.
    ///
    /// The leading `Set(tmp, Null)` is what gives a first-assigned keyed local its store
    /// (codegen's `gen_set_first_keyed_null`), and the dep-strip is what stops scope analysis
    /// reading `tmp` as a borrow of the record the value was read out of — the two halves the
    /// keyed bind pairs for the same reason.
    ///
    /// No source-free bit and no bracket: the value here is a PROJECTION out of a
    /// record, never a call or a join, so there is no callee-minted store to release and
    /// nothing whose ownership a runtime witness would have to settle.
    fn materialize_keyed_value(&mut self, tail: &mut Value, s_type: &Type, tmp: u16) -> u16 {
        let Some(kt) = self.keyed_type_id(s_type) else {
            return u16::MAX;
        };
        let src = std::mem::replace(tail, Value::Null);
        let replace = self.cl(
            "OpReplaceKeyed",
            &[src, Value::Var(tmp), Value::Int(i32::from(kt))],
        );
        for d in self.vars.tp(tmp).depend() {
            self.vars.make_independent(tmp, d);
        }
        *tail = Value::Insert(vec![
            Value::Set(tmp, Box::new(Value::Null)),
            replace,
            Value::Var(tmp),
        ]);
        tmp
    }

    /// `@FR-O-Complete` — a vector local bound from a value branch: write the bind out per
    /// arm, so every path binds the local the way a single bind of that arm's tail would.
    /// `true` when the rewrite happened; `false` where the branch has no arm a plain bind
    /// would copy (every arm keeps the value it has, and the value form is that already) or
    /// an arm cannot be written out as a bind at all.
    fn sink_vec_bind_into_arms(
        &mut self,
        code: &mut Value,
        to: &Value,
        var_nr: u16,
        f_type: &Type,
        s_type: &Type,
        lhs_parent_tp: &Type,
    ) -> bool {
        let mut hoists = Vec::new();
        if !matches!(
            code.unspan(),
            Value::If(_, _, _) | Value::Block(_) | Value::Insert(_)
        ) || Self::open_field_place(code).is_some()
        {
            return false;
        }
        let names = !self.first_pass
            && !crate::env_once!(std::env::var_os("LOFT_NO_ARM_MEMBER_COPY").is_some());
        if names && self.has_no_one_lift(var_nr) {
            self.name_arm_records(code);
        }
        if self.vec_arm_copies(code, var_nr, f_type, s_type, &mut hoists) != Some(true)
            || self.discharges_a_viewed_list(code, var_nr, f_type, s_type)
        {
            return false;
        }
        // Beside an arm that is copied the local owns, so no arm hands it a view.
        if names {
            self.name_arm_records(code);
        }
        let reads_itself = code.reads_var(var_nr);
        let mut hoists = Vec::new();
        self.sink_vec_arms(code, to, var_nr, f_type, s_type, lhs_parent_tp, &mut hoists);
        // Each arm binds the local to a store of its own (a copy arm its `__vdb`,
        // a literal arm its buffer), and the local's type names the last one written.  The
        // local holds whichever arm ran, so every arm's store is a JOIN OWNER — the same fact
        // a `??` records, which the scope pass settles by store identity.  Not a
        // dep: a union of deps moves the native declaration into the arms.
        if !self.first_pass {
            let mut owners = Vec::new();
            self.arm_bind_stores(code, var_nr, &mut owners);
            owners.sort_unstable();
            owners.dedup();
            if owners.len() > 1 {
                self.vars.add_join_owners(var_nr, &owners);
            }
        }
        self.branch_sunk_vectors
            .insert((self.context, self.vars.name(var_nr).to_string()));
        // A wrapper BLOCK opens a scope — a `??` hoist's, a `match` subject's — and a local
        // whose first `Set` now sits inside it would be homed there, out of reach of the
        // statement's own scope where its next use is.  The bind is made at the statement:
        // a null `Set` ahead of the block declares the local here, which is the pre-init
        // the post-parse scan writes for a local first assigned in sibling arms, and which
        // that scan elides on a local already in scope (a reassignment).  A parameter is
        // never first-bound here and holds the caller's value on a self arm.
        // `@FR-H-Drop` — nor is a local the value reads: it is bound already, and a null
        // ahead of the block released the elements an arm was still to read.
        if matches!(code.unspan(), Value::Block(_))
            && !reads_itself
            && !self.vars.is_argument(var_nr)
        {
            let sunk = std::mem::replace(code, Value::Null);
            *code = Value::Insert(vec![Value::Set(var_nr, Box::new(Value::Null)), sunk]);
        }
        true
    }

    /// Is this `v[i] ?? d` over a list of lists: a `??` whose subject a plain bind views?  Its
    /// value is one of two lists that stand elsewhere, and the scope pass copies it where
    /// something disturbs either (`@FR-B-View`).  Written out per arm, the present arm bound the
    /// local to the element itself, and a later write of the element showed in the local.
    fn discharges_a_viewed_list(
        &self,
        code: &Value,
        var_nr: u16,
        f_type: &Type,
        s_type: &Type,
    ) -> bool {
        let Value::Block(bl) = code.unspan() else {
            return false;
        };
        bl.name == "ncc"
            && matches!(bl.operators.first().map(Value::unspan), Some(Value::Set(_, src))
            if self.views_a_list(src)
                && matches!(
                    self.classify_vec_bind(src.unspan(), "=", var_nr, f_type, s_type),
                    VecBind::NotABind
                ))
    }

    /// Does `src` read a list out of a place the program can write?
    fn views_a_list(&self, src: &Value) -> bool {
        let places = crate::scopes::value_view_places_depth(src, &self.data, &self.vars);
        !places.is_empty()
            && places
                .iter()
                .all(|((root, _), _)| !self.vars.is_compiler_generated(*root))
    }

    /// The store each arm of a sunk bind binds `var_nr` to: a copy arm's `__vdb` (its
    /// `var_nr = OpGetField(__vdb, …)`), a whole arm's own buffer (a block or temp yielding
    /// `_vec_N`).  Read off the IR `sink_vec_arms` wrote, so it names exactly the arms that
    /// bind.
    fn arm_bind_stores(&self, node: &Value, var_nr: u16, out: &mut Vec<u16>) {
        match node.unspan() {
            Value::If(_, t, f) => {
                self.arm_bind_stores(t, var_nr, out);
                self.arm_bind_stores(f, var_nr, out);
            }
            Value::Block(bl) => {
                for op in &bl.operators {
                    self.arm_bind_stores(op, var_nr, out);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    self.arm_bind_stores(op, var_nr, out);
                }
            }
            Value::Set(v, rhs) if *v == var_nr => {
                let get_field_nr = self.data.def_nr("OpGetField");
                match rhs.unspan() {
                    Value::Call(d, args) if *d == get_field_nr => {
                        if let Some(Value::Var(db)) = args.first().map(Value::unspan) {
                            out.push(*db);
                        }
                    }
                    Value::Block(bl) => {
                        if let Some(Value::Var(x)) = bl.operators.last().map(Value::unspan) {
                            out.push(*x);
                        }
                    }
                    Value::Var(x) if self.vars.is_compiler_generated(*x) => out.push(*x),
                    // A call arm delivers into its hidden return buffer, the store the local
                    // holds on that path (loft#2131: left out, a sunk bind of a call and a copy
                    // recorded one owner and no join, and an escaping closure over the local
                    // read the call's buffer after the frame freed it).
                    Value::Call(_, args) => {
                        if let Some(b) = args.iter().find_map(|a| match a.unspan() {
                            Value::Var(b)
                                if self.vars.is_compiler_generated(*b)
                                    && self.vars.label(*b).starts_with("__ref_")
                                    && matches!(self.vars.tp(*b).base(), Type::Vector(_, _)) =>
                            {
                                Some(*b)
                            }
                            _ => None,
                        }) {
                            out.push(b);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// The compiler temps the operators AHEAD of a branch bind, with what each was bound
    /// from — a `??` hoist (`__ncc_N = s.v`) is the one this serves.  Pushed onto `hoists`,
    /// which the arm verdict reads.
    fn note_hoists(&self, ops: &[Value], hoists: &mut Vec<(u16, Value)>) {
        for op in ops {
            if let Value::Set(t, src) = op.unspan()
                && self.vars.is_compiler_generated(*t)
                // A collection's own buffer is bound from the store it minted
                // (`_vec_N = OpGetField(__vdb_N, 0, …)`, a comprehension's result the same):
                // a read rooted at a compiler temp is nothing the author wrote, and nothing
                // the selector copies.
                && !self
                    .field_place(src)
                    .is_some_and(|(root, _)| self.vars.is_compiler_generated(root))
            {
                hoists.push((*t, (**src).clone()));
            }
        }
    }

    /// Does any arm of this value branch end in a tail a plain bind would COPY, or in a call
    /// through a function value?  `Some(true)` if one does, `Some(false)` where every arm keeps the value it has, `None` where an arm
    /// cannot be written out as a bind: a bare `null` (which the post-parse scan elides on a
    /// local already in scope), a block that yields nothing (a diverging arm), an empty one.
    /// A value branch is seen through its wrappers — a `Span`, a value block (a plain arm, or a
    /// `match` behind its subject binding), an `Insert` — each yielding its LAST operator.
    fn vec_arm_copies(
        &self,
        node: &Value,
        var_nr: u16,
        f_type: &Type,
        s_type: &Type,
        hoists: &mut Vec<(u16, Value)>,
    ) -> Option<bool> {
        match node.unspan() {
            Value::If(_, t, f) => {
                let then_copies = self.vec_arm_copies(t, var_nr, f_type, s_type, hoists)?;
                let else_copies = self.vec_arm_copies(f, var_nr, f_type, s_type, hoists)?;
                Some(then_copies || else_copies)
            }
            // A deferred field (`Parser::TV_FIELD`) is a block whose last operand is its
            // RECEIVER, not its value: it is an arm's tail, judged as the field read it is.
            Value::Block(bl) if bl.name != Self::TV_FIELD => {
                if matches!(bl.result, Type::Void | Type::Null) {
                    return None;
                }
                let (last, ahead) = bl.operators.split_last()?;
                self.note_hoists(ahead, hoists);
                self.vec_arm_copies(last, var_nr, f_type, s_type, hoists)
            }
            Value::Insert(ops) => {
                let (last, ahead) = ops.split_last()?;
                self.note_hoists(ahead, hoists);
                self.vec_arm_copies(last, var_nr, f_type, s_type, hoists)
            }
            Value::Null => None,
            // A call through a function value has no buffer of the caller's to deliver into, so
            // the store it answers belongs to nobody the joined value could name: the bind is
            // written out in the arm, which gives the answer the owner `x = f()` gives it.
            // One that answers a place (`fn(&vector<E>) -> &vector<E>`) has an owner, the
            // argument's: it is judged as the same call by name is (`@FR-B-RefType-Return`), and
            // a bind of its own would release that owner's store (loft#3624).
            // `LOFT_NO_PLACE_ANSWER_ARM=1` writes it out.
            Value::CallRef(_, args)
                if crate::keys::opaque_call_tail_lift()
                    && (crate::env_once!(
                        std::env::var_os("LOFT_NO_PLACE_ANSWER_ARM").is_some()
                    ) || !crate::use_analysis::callref_answers_a_place(&self.vars, node)
                        || args.iter().any(|a| a.reads_var(var_nr))) =>
            {
                Some(true)
            }
            // `@FR-O-Detach` — so is one that reads the local it replaces: from the second
            // evaluation the local views the buffer the call is handed, and only a bind of its
            // own swaps that buffer for another before the call clears it.
            Value::Call(d, args)
                if crate::keys::opaque_call_tail_lift()
                    && self.data.loft_defined(*d)
                    && args.iter().any(|a| a.reads_var(var_nr)) =>
            {
                Some(true)
            }
            tail => Some(matches!(
                self.vec_arm_verdict(tail, var_nr, f_type, s_type, hoists),
                VecBind::CopyVar | VecBind::CopyOwnedField
            )),
        }
    }

    /// The selector's verdict for one arm tail.  A compiler temp is judged by what it was
    /// bound FROM: a `??` hoist of a projection (`__ncc_N = s.v`) stands for that read, so
    /// the arm copies from the temp exactly where `x = s.v` copies (`@FR-B-Copy`: off an
    /// owned base a collection projection copies) and views where it views; a temp bound
    /// from nothing the selector copies — a literal's `_vec_N`, the arm's own buffer — keeps
    /// the value it has.
    fn vec_arm_verdict(
        &self,
        tail: &Value,
        var_nr: u16,
        f_type: &Type,
        s_type: &Type,
        hoists: &[(u16, Value)],
    ) -> VecBind {
        let tail = tail.unspan();
        if let Value::Var(x) = tail
            && self.vars.is_compiler_generated(*x)
        {
            let copies_source = hoists.iter().any(|(t, src)| {
                *t == *x
                    && matches!(
                        self.classify_vec_bind(src.unspan(), "=", var_nr, f_type, s_type),
                        VecBind::CopyVar | VecBind::CopyOwnedField
                    )
            });
            return if copies_source {
                VecBind::CopyVar
            } else {
                VecBind::NotABind
            };
        }
        self.classify_vec_bind(tail, "=", var_nr, f_type, s_type)
    }

    /// The statement form of a vector local's value-branch bind: every arm tail becomes the
    /// bind of that tail — the copy lowering where the selector says copy, a plain `Set`
    /// otherwise — and the arms stop yielding a value.
    #[allow(clippy::too_many_arguments)] // the bind's inputs, threaded to every arm
    fn sink_vec_arms(
        &mut self,
        node: &mut Value,
        to: &Value,
        var_nr: u16,
        f_type: &Type,
        s_type: &Type,
        lhs_parent_tp: &Type,
        hoists: &mut Vec<(u16, Value)>,
    ) {
        match node {
            Value::Span(b) => {
                self.sink_vec_arms(&mut b.1, to, var_nr, f_type, s_type, lhs_parent_tp, hoists);
            }
            Value::If(_, t, f) => {
                self.sink_vec_arms(t, to, var_nr, f_type, s_type, lhs_parent_tp, hoists);
                self.sink_vec_arms(f, to, var_nr, f_type, s_type, lhs_parent_tp, hoists);
                Self::list_bound_call(t);
                Self::list_bound_call(f);
            }
            // A block that yields its OWN buffer — a literal's `_vec_N`, a comprehension's
            // result — is the arm's value as it stands: bound whole, so the buffer stays
            // homed with the binding (a void block would take it, and free it at the
            // block's end while the local still names it).
            Value::Block(bl)
                if bl.operators.last().is_some_and(|last| {
                    matches!(last.unspan(), Value::Var(x) if self.vars.is_compiler_generated(*x))
                        && matches!(
                            self.vec_arm_verdict(last, var_nr, f_type, s_type, hoists),
                            VecBind::NotABind
                        )
                }) =>
            {
                let t = std::mem::replace(node, Value::Null);
                *node = Value::Set(var_nr, Box::new(t));
            }
            // A deferred field (`Parser::TV_FIELD`) is a tail, not a sequence: its last
            // operand is the receiver.
            Value::Block(bl) if bl.name != Self::TV_FIELD => {
                if let Some((last, ahead)) = bl.operators.split_last_mut() {
                    self.note_hoists(ahead, hoists);
                    self.sink_vec_arms(last, to, var_nr, f_type, s_type, lhs_parent_tp, hoists);
                }
                bl.result = Type::Void;
            }
            Value::Insert(ops) => {
                if let Some((last, ahead)) = ops.split_last_mut() {
                    self.note_hoists(ahead, hoists);
                    self.sink_vec_arms(last, to, var_nr, f_type, s_type, lhs_parent_tp, hoists);
                }
            }
            tail => {
                let mut verdict = self.vec_arm_verdict(tail, var_nr, f_type, s_type, hoists);
                // `@FR-B-Copy` — beside an arm that is copied the local owns its list, so the
                // temporary of a `??` over an element hands it a copy of that element.
                if matches!(verdict, VecBind::NotABind)
                    && let Value::Var(x) = tail.unspan()
                    && hoists
                        .iter()
                        .any(|(t, src)| t == x && self.views_a_list(src))
                {
                    verdict = VecBind::CopyVar;
                }
                if matches!(verdict, VecBind::NotABind) {
                    let t = std::mem::replace(tail, Value::Null);
                    *tail = Value::Set(var_nr, Box::new(t));
                } else {
                    self.lower_vec_copy_bind(
                        tail,
                        &verdict,
                        to,
                        var_nr,
                        s_type,
                        lhs_parent_tp,
                        true,
                    );
                }
            }
        }
    }

    /// `@FR-O-Buffer`, `@FR-O-Detach` — an arm that became the bind of a call is a statement:
    /// it stands in a list, where the exchange of a call's two buffers
    /// ([`Self::rotate_loop_retbufs`]) and the release of what the local held are written
    /// around it.  A `match` arm without braces brings no list of its own.  Any other bind
    /// stays as it is: one of a literal's buffer would home that buffer in the block.
    fn list_bound_call(arm: &mut Value) {
        if let Value::Set(_, rhs) = arm.unspan()
            && matches!(rhs.unspan(), Value::Call(..) | Value::CallRef(..))
        {
            let bound = std::mem::replace(arm, Value::Null);
            *arm = v_block(vec![bound], Self::no_answer(), "branch bind");
        }
    }

    /// Is the next thing in the source the struct literal `<name> { … }`, without
    /// consuming it?  Used to decide, BEFORE the right-hand side is parsed, that it is a
    /// fresh construction and can therefore be built directly into its destination
    /// record rather than into a throwaway one (@PLN135 arc A).
    ///
    /// The name is compared verbatim, so a qualified or generic spelling of the same
    /// type answers `false` — the caller then keeps its ordinary by-copy path.
    fn peek_literal_of(&mut self, name: &str) -> bool {
        if !matches!(&self.lexer.peek().has, crate::lexer::LexItem::Identifier(n) if n == name) {
            return false;
        }
        let saved = self.lexer.link();
        self.lexer.cont();
        let braced = self.lexer.peek_token("{");
        self.lexer.revert(saved);
        braced
    }

    /// Does this store put a value of the wrong type into a struct FIELD?
    ///
    /// A field store is the one assignment form with no variable to re-type, so the
    /// `change_var_type` rejection that refuses `v = make()` for a local never sees it.
    /// The checks that DO cover fields sit further down `parse_assign_op`, behind an
    /// early return that a `text` or collection target takes first — so `h.v = make()`
    /// stored nothing, `h.s = 3` on a `text` field walked into `OpSetText` with an
    /// integer and took SIGSEGV, and both went unreported.
    ///
    /// Answers on the pair of TYPES only, so that adding the diagnostic cannot move
    /// codegen. `convert` is the right predicate — it is what both the constructor path
    /// and the scalar-target check already ask — but it is a `&mut self` EMITTER, so it
    /// is asked here in the shape-only form it already understands: a `Value::Null`
    /// expression, which every rewriting arm guards against and no verdict depends on.
    /// `conv_owned_result` is saved and restored around the call because a cast arm sets
    /// it to mark an allocating conversion, and the next real conversion `take()`s it —
    /// a probe that left it set would hand its answer to an unrelated expression.
    ///
    /// Compound assignments are excluded — `h.v += x` appends an ELEMENT, so the
    /// source is legitimately not the field's type, and the operator's own attribute
    /// list types it.
    /// `@FR-O-Detach` for a TUPLE: when `code` — the value about to be written to the tuple local
    /// `t`, or to one of its members — reads `t`, and `t` holds a heap member, bind a snapshot of
    /// `t` first (each heap member copied, as a whole-tuple bind copies it) and read the snapshot
    /// instead.  The snapshot's bind is left in [`Parser::tuple_self_snapshot`], which
    /// `parse_assign_op` runs as a statement ahead of the assignment.  A tuple literal's member copies and fresh builds land in stores the literal SITE
    /// reuses, which from the second evaluation are the stores `t`'s members live in; the reads
    /// therefore have to be taken before the first of those stores is cleared (loft#2261).
    /// Run the snapshot [`Self::snapshot_tuple_self_read`] left for this assignment as a
    /// statement ahead of it, and restore the enclosing assignment's (`outer`).
    fn prefix_tuple_snapshot(&mut self, code: &mut Value, outer: Option<Value>) {
        if let Some(snapshot) = std::mem::replace(&mut self.tuple_self_snapshot, outer) {
            let statement = std::mem::replace(code, Value::Null);
            *code = Value::Insert(vec![snapshot, statement]);
        }
    }

    pub(crate) fn snapshot_tuple_self_read(&mut self, t: u16, code: &mut Value) {
        if self.first_pass || t == u16::MAX || t >= self.vars.count() {
            return;
        }
        let Type::Tuple(elems) = self.vars.tp(t).base().clone() else {
            return;
        };
        if !elems.iter().any(|e| !crate::data::is_scalar(e.base())) || !code.reads_var(t) {
            return;
        }
        let mut types = elems.clone();
        let mut members = Vec::with_capacity(elems.len());
        for (i, tp) in elems.iter().enumerate() {
            let mut m = Value::TupleGet(t, i as u16);
            if let Some(owned) = self.tuple_member_owned_copy(&mut m, tp) {
                types[i] = owned;
            }
            members.push(m);
        }
        let snap_tp = Type::Tuple(types);
        let snap = self.create_unique("tsnap", &snap_tp);
        if snap == u16::MAX {
            return;
        }
        self.vars.defined(snap);
        code.map_nodes(&mut |n| match n {
            Value::Var(x) | Value::TupleGet(x, _) if *x == t => *x = snap,
            _ => {}
        });
        self.tuple_self_snapshot = Some(v_set(snap, Value::Tuple(members)));
    }

    pub(crate) fn field_store_mismatch(
        &mut self,
        op: &str,
        var_nr: u16,
        f_type: &Type,
        s_type: &Type,
    ) -> bool {
        // Only a plain `=` into a non-variable target, once both types are resolved.
        // Pass 1 sees forward references as `Unknown`; pass 2 re-runs with every def
        // visible, which is where a genuine mismatch is reported.
        if op != "=" || var_nr != u16::MAX || self.first_pass {
            return false;
        }
        // A `never` target has no value to store into: it is what an element of an
        // unresolved call's result reads as (`v = missing(); v[0] = 2.5`), whose own error
        // is already reported, and `as never` is no cure.
        if f_type.is_unknown() || s_type.is_unknown() || matches!(f_type.base(), Type::Never) {
            return false;
        }
        // A bare `null` is exempt because the targets that legitimately take one reach
        // here: a `τ?` field, a `text` field, and a COLLECTION field, where `null` is the
        // empty collection (loft#922).  A `fn(…)` target is not one of them — a fn-ref
        // slot holds a d_nr and has no encoding for absence, which is why the struct
        // LITERAL refuses `Holder { f: null }` outright.  Without naming the exception the
        // assignment wrote d_nr `0` and the next call through the field SIGSEGV'd
        // (the literal and the assignment must accept the same values).
        if matches!(s_type, Type::Null) && !matches!(f_type.base(), Type::Function(..)) {
            return false;
        }
        // A narrowing integer store has its OWN diagnostic further down; running
        // `convert` here as well would report the same store twice.  The STORE test, to
        // stay paired with the site that reports — `integer` → `i32` is a
        // narrowing that range containment cannot see, and reading it with the narrower
        // test here let both sites fire for one assignment.
        if Self::is_narrowing_int_store(s_type, f_type) {
            return false;
        }
        if f_type.is_equal(s_type) {
            return false;
        }
        // Building a keyed collection FROM a vector of its elements is the supported
        // idiom (`h.m = [E{…}, E{…}]` for a `hash<E[k]>` field) and is what the
        // `OpReplaceKeyed` / keyed-append path exists to serve. The two spellings are
        // deliberately not `is_equal`, and `convert` has no arm for the pair, so the
        // carve-out is named here rather than widened into either of them.
        if let Type::Vector(src_elem, _) = s_type
            && crate::parser::vectors::keyed_kind(f_type)
            && f_type.peel_link().content().is_equal(src_elem)
        {
            return false;
        }
        let saved_owned = self.conv_owned_result.take();
        // A TRIAL of the fit, on a placeholder — @FR-N-Store is asked where the value is
        // actually stored, not here.
        let accepted = self.convert_admitting(&mut Value::Null, s_type, f_type);
        self.conv_owned_result = saved_owned;
        !accepted
    }

    /// The refusal a wrong-typed FIELD store reports, with a cure the reader can follow: a
    /// scalar has the explicit cast; a COLLECTION has none (there is no `as vector<integer>`),
    /// so its cure is to give the value the field's type where the value is built.  One home
    /// for the assignment and the struct literal, which accept the same values
    /// and so refuse the same ones in the same words.
    ///
    /// `field` names the field when the site knows it (a struct literal: `S.a`).  The type a
    /// cast cure names is spelled as the author writes it (`as u8?`): `source_name` spells a
    /// ranged integer `integer(0, 255)`, which does not parse.  Only a SCALAR has a cast; a
    /// record, a fn-ref or a text field is refused with the diagnosis alone.
    pub(crate) fn field_store_refusal(
        &mut self,
        s_type: &Type,
        f_type: &Type,
        field: Option<&str>,
    ) {
        let got = s_type.source_name(&self.data);
        let want = self.data.written_type_name(f_type);
        let target = field.map_or_else(|| "a field".to_string(), |f| format!("field {f}"));
        if matches!(f_type.base(), Type::Vector(..)) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Cannot assign {got} to {target} of type {want} — build the value at the \
                 field's type (declare it `: {want}` where it is made)"
            );
        } else if crate::data::is_scalar(f_type) && crate::data::is_scalar(s_type) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Cannot assign {got} to {target} of type {want} — use 'as {want}' to cast \
                 explicitly"
            );
        } else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Cannot assign {got} to {target} of type {want}{}",
                self.data.fewer_parameters_cure(s_type, f_type)
            );
        }
    }

    /// The `(struct type, byte offset)` of `to` when it is an
    /// `OpGetField(base, off, ..)` read of a struct field — the pair every schema
    /// question about that field needs. `None` for any other lvalue shape.
    ///
    /// The struct type comes from `parent_tp`, which the assign already holds:
    /// deriving it from the base EXPRESSION instead only resolved a bare
    /// `Value::Var` base, so a group one level down (`o.inner.by_k`) read as "not
    /// a group" and took the unsafe clear. The offset still comes from the call,
    /// because it is relative to whatever struct `parent_tp` names.
    pub(super) fn field_site(&self, to: &Value, parent_tp: &Type) -> Option<(u16, u16)> {
        let Value::Call(gf_nr, gf_args) = to.unspan() else {
            return None;
        };
        if self.data.def(*gf_nr).name() != "OpGetField" {
            return None;
        }
        let Some(Value::Int(byte_off)) = gf_args.get(1) else {
            return None;
        };
        let d_nr = match parent_tp.base() {
            Type::Reference(d, _) => *d,
            Type::RefVar(inner) => match inner.base() {
                Type::Reference(d, _) => *d,
                _ => return None,
            },
            _ => return None,
        };
        let struct_tp = self.data.def(d_nr).known_type();
        if struct_tp == u16::MAX {
            return None;
        }
        Some((struct_tp, *byte_off as u16))
    }

    /// The database collection-type id behind a KEYED type — `sorted` / `hash` / `index` /
    /// `spatial` / `trie` — or `None` for anything else, including a keyed type whose
    /// element record has no runtime type yet (pass 1).
    ///
    /// [`Parser::keyed_known_type`] is the home; this is its name at the expression sites.
    /// It carries the one list of the keyed kinds and the `?` peel, so the two cannot give
    /// different answers about the same collection — which is what they did while each
    /// spelled the five kinds itself.
    pub(super) fn keyed_type_id(&mut self, tp: &Type) -> Option<u16> {
        self.keyed_known_type(tp)
    }

    /// The clear that must run before a whole-collection literal is built into the
    /// keyed struct field `to` of collection type `kt` (loft#898).
    ///
    /// Two or more keyed fields over one element type are auto-linked by `types.rs`
    /// into several routes to a SINGLE record set (`Field.other_indexes`). **An
    /// operation spelled through any member acts on the group**, which is not a
    /// choice made here — `h.view += [e]` already appends to every member, and has
    /// since the group was built. So `=` replaces the group's whole record set whichever member
    /// it is spelled through, and the members never disagree.
    ///
    /// That decides the shape: reset every VIEW's spine (its hash table, `Ordered`
    /// slot list, or b-tree root), then clear the PRIMARY, which is the one member
    /// that owns the records and so the one free that may happen. Views first, so no
    /// step reads a spine naming records an earlier step already freed.
    ///
    /// The alternative — letting a view be emptied on its own — cannot be made
    /// coherent for a NON-EMPTY literal: the elements must still be inserted into
    /// the group, so `h.view = [e]` would leave the view holding `e` while the
    /// primary holds `e` and everything it had before. A model that works only for
    /// the empty literal is not a model, and the state it produces (an index that
    /// silently does not index the records) has no operation that repairs it.
    ///
    /// An ungrouped field yields the single clear it always had.
    pub(crate) fn keyed_group_clear(
        &mut self,
        to: &Value,
        kt: u16,
        parent_tp: &Type,
    ) -> Vec<Value> {
        let holders = self.group_holders(to, Some(parent_tp));
        if holders.is_empty() {
            return vec![self.cl("OpClearKeyed", &[to.clone(), Value::Int(i32::from(kt))])];
        }
        self.group_clear(&holders)
    }

    /// `@FR-Col-Group` — the clear of the keyed place the link `var` names: of its whole group,
    /// where the link was bound to a member of one.
    fn keyed_place_clear(&mut self, var: u16, kt: u16) -> Value {
        let mut ops = self.keyed_group_clear(&Value::Var(var), kt, &Type::Null);
        if ops.len() == 1 {
            ops.remove(0)
        } else {
            Value::Insert(ops)
        }
    }

    /// `@FR-Col-Group` — `write`, which gives a field that a literal omits its declared default,
    /// as every member of the field's linked group is to have it.  A vector's records are filed
    /// in the members beside it, as `x.v += rows` does, with those the literal gave them, which
    /// the vector holds.  A keyed default is filed record by record.  The record of type `td_nr`
    /// lies `base` bytes into the one that `code` is.
    pub(crate) fn grouped_default(
        &mut self,
        write: Value,
        td_nr: u32,
        aid: usize,
        base: u16,
        code: &Value,
    ) -> Vec<Value> {
        let tp = self.data.attr_type(td_nr, aid);
        if self.first_pass || !crate::parser::vectors::is_collection(&tp) {
            return vec![write];
        }
        let name = self.data.attr_name(td_nr, aid);
        let struct_tp = self.data.def(td_nr).known_type();
        let off = self.database.position(struct_tp, &name);
        let members = self.database.keyed_group_members(struct_tp, off);
        let (Some((_, own_tp, _)), Some(field), true) = (
            members.iter().find(|(o, _, _)| *o == off),
            self.database.field_index_at(struct_tp, off),
            members.len() > 1,
        ) else {
            return vec![write];
        };
        let parent = if base == 0 {
            code.clone()
        } else {
            let at = Value::Int(i32::from(base));
            let whole = Value::Int(i32::from(struct_tp));
            self.cl("OpGetField", &[code.clone(), at, whole])
        };
        if !matches!(tp.base(), Type::Vector(_, _)) {
            let Value::Call(d, args) = write.unspan() else {
                return vec![write];
            };
            let ([src, _, Value::Int(kt)], true) =
                (args.as_slice(), *d == self.data.def_nr("OpReplaceKeyed"))
            else {
                return vec![write];
            };
            let flagged = i32::from(struct_tp | crate::database::FILL_KEYED_SOURCE);
            let (src, kt) = (src.clone(), Value::Int(*kt & 0x7FFF));
            let (flagged, field) = (Value::Int(flagged), Value::Int(i32::from(field)));
            return vec![self.cl("OpFillKeyed", &[parent, src, kt, flagged, field])];
        }
        let own_tp = Value::Int(i32::from(own_tp & !crate::database::CLEAR_KEYED_VIEW));
        let to = self.cl("OpGetField", &[parent, Value::Int(i32::from(off)), own_tp]);
        let parent_ty = Type::Reference(td_nr, crate::data::Deps::none());
        let holders = self.group_holders(&to, Some(&parent_ty));
        let mut ops = self.group_sibling_resets(&holders);
        ops.push(write);
        ops.extend(self.group_sibling_fills(&holders));
        ops
    }
    /// The group re-index that must FOLLOW a whole-vector write into a struct
    /// field: one `OpIndexGroup` per VIEW member.
    ///
    /// The mirror of [`Self::group_sibling_resets`], and deliberately the same SHAPE.
    /// `Stores::record_finish` keeps a group's members agreeing by walking `other_indexes`
    /// per record, and every route that adds records one at a time reaches it. A whole-vector
    /// write does not: `OpAppendVector` reaches `vector_add` → `vector_add_array`, which moves
    /// the records in bulk. The views were left empty and nothing said so — `len` answered `0`
    /// and a lookup answered `null`, both legal values for a group that happens to be empty.
    ///
    /// ⚠ **The obvious runtime fix is not available, and the reason decides this shape.**
    /// `record_finish` can maintain a group because it is handed `(data, rec, parent_tp,
    /// field)`. `vector_add_array` has only the vector field's `DbRef` and the element type;
    /// `OpAppendVector` carries neither the parent type nor the field index, and recovering
    /// them from the `DbRef` is not a route — `db.pos` is a byte offset into a record whose
    /// type would be a guess.
    ///
    /// The unit of work is what makes the call site the right home anyway: the MEMBERS are
    /// known at emit time, so the parser names them exactly as the clear does, while the
    /// per-RECORD loop lives inside the op, where the records exist. Naming the members here
    /// and looping there is the split loft#898 already made for the clear.
    pub(crate) fn keyed_sibling_view_fills(&mut self, to: &Value, parent_tp: &Type) -> Vec<Value> {
        let holders = self.group_holders(to, Some(parent_tp));
        self.group_sibling_fills(&holders)
    }

    /// Wrap a statement that wrote a whole VECTOR VALUE into a grouped struct
    /// field with the group maintenance that write skipped.
    ///
    /// Runs on the finished IR of every assignment rather than at the individual arms,
    /// because a vector field is written from several of them — `=` from an owned var, from
    /// a borrowed var, from an arbitrary expression, `+=`, and the iterator
    /// materialisations — and each builds its own op list. The question they all answer the
    /// same way is *"did this statement `OpAppendVector` into that field?"*, which is a
    /// property of the emitted code, so it is asked once, here.
    ///
    /// The RESET is conditional and the reason is duplicates: the re-index walks the whole
    /// primary, so a view that still holds the previous records would be handed them twice.
    /// A `=` already reset its views (`clear_vector_field`), and an `OpClearKeyed` in the
    /// statement is exactly that receipt; a `+=` has none, so it gets one here. Resetting a
    /// VIEW frees only its spine — its hash table, `Ordered` slot list, or b-tree root — and
    /// never a record, so rebuilding it costs nothing the group owns.
    ///
    /// A record made in the field AFTER that clear is filed in every view as it is finished
    /// (`o.v = [E { … }] + more` makes its first operand so), and the walk would file it again:
    /// the views are reset once more ahead of it (`@FR-Col-Group`).
    /// `LOFT_NO_GROUP_RESET_AFTER_FILING=1` keeps the first reset only.
    fn group_reindex_after_vector_write(&mut self, code: &mut Value, to: &Value, parent_tp: &Type) {
        let clear_keyed_nr = self.data.def_nr("OpClearKeyed");
        let holders = self.group_holders(to, Some(parent_tp));
        // (A list written through a `&` link is named by the link or by the record that holds it.)
        let in_bulk = |v: &Value| {
            self.writes_in_bulk(v, to) || holders.iter().any(|h| self.writes_in_bulk(v, &h.place))
        };
        // @PLN164 C2 — the second way a statement fills this field: it handed the place to a
        // call as its RETURN BUFFER, so the elements arrive through the callee and no
        // `OpAppendVector` names the field here at all.  The shape is exact and is only ever
        // this rewrite's — a `Set` of the destination into a variable the call site minted as a
        // hidden buffer.  Without it the fill went in and the group was never re-indexed:
        // `len(g.es)` read 3 while `g.by_x` read 0, which is the silence `(Col-Group)` exists
        // to prevent and is what the C2 cells caught.
        let fills_via_buffer = |p: &Self, v: &Value| {
            matches!(v.unspan(), Value::Set(w, rhs)
                if p.vars.is_caller_hidden_buf(*w) && *rhs.unspan() == *to.unspan())
        };
        let (wrote, mut already_reset) = match &*code {
            Value::Insert(ls) => (
                ls.iter().any(in_bulk) || ls.iter().any(|o| fills_via_buffer(self, o)),
                ls.iter()
                    .rposition(|o| resets_a_member(o, clear_keyed_nr))
                    .is_some_and(|at| !self.files_in_group(&ls[at..], &holders)),
            ),
            other => (in_bulk(other), false),
        };
        // A whole write through a `&` link empties the list by the link's own clear.
        if !already_reset && matches!(to.unspan(), Value::Var(_)) {
            let clear_nr = self.data.def_nr("OpClearVector");
            let clears = |v: &Value| {
                matches!(v.unspan(), Value::Call(d, args)
                    if *d == clear_nr && args[0].unspan() == to.unspan())
            };
            let at = match &*code {
                Value::Insert(ls) => ls.iter().position(clears),
                other => clears(other).then_some(0),
            };
            if let Some(at) = at {
                let holders = self.group_holders(to, Some(parent_tp));
                let resets = if holders.iter().any(|h| h.link.is_some()) {
                    self.group_clear(&holders)
                } else {
                    self.group_sibling_resets(&holders)
                };
                let mut ls = match std::mem::replace(code, Value::Null) {
                    Value::Insert(ls) => ls,
                    other => vec![other],
                };
                already_reset = !self.files_in_group(&ls[at..], &holders);
                ls.splice(at..at, resets);
                *code = Value::Insert(ls);
            }
        }
        if let Some(h) = holders.iter().find(|h| h.link.is_some()) {
            self.append_by_record(code, to, h);
            return;
        }
        if !wrote {
            return;
        }
        let fills = self.keyed_sibling_view_fills(to, parent_tp);
        if fills.is_empty() {
            return;
        }
        let resets = if already_reset {
            Vec::new()
        } else {
            let holders = self.group_holders(to, Some(parent_tp));
            self.group_sibling_resets(&holders)
        };
        let body = match std::mem::replace(code, Value::Null) {
            Value::Insert(ls) => ls,
            other => vec![other],
        };
        // (What is written may read the other members: they are emptied after it.)
        let mut ops = [body, resets].concat();
        ops.extend(fills);
        *code = Value::Insert(ops);
    }

    /// `OpClearVector(to)` for a struct field, preceded by the sibling-view resets
    /// of [`Self::group_sibling_resets`] when that vector is the record
    /// holder of a linked collection group (loft#898).
    ///
    /// Every arm of the vector-field replace goes through here, so a group whose
    /// primary is a `vector` cannot be emptied by one arm and left with live views
    /// by another.
    /// @PLN164 C2 (@FR-R-Place) — hand a call the destination place as its return buffer, so
    /// its vector result is built where it will live.
    ///
    /// `h.v = mkints(n)` mints a buffer store, fills it, clears `h.v` and copies every element
    /// in, then frees the buffer.  The destination already exists, so the copy buys nothing:
    /// the rule says that when the place EXISTS at the call and no argument reaches it, the
    /// buffer IS the place and nothing moves.
    ///
    /// The buffer stays the VARIABLE the call site minted — only what it HOLDS changes, from a
    /// store of its own to the destination's `DbRef`.  That is what keeps this a pure-IR
    /// rewrite: the call's result type still carries `Deps::frame1(vr)`, so B1's adopt, the
    /// delivery arms and the free sweep all read what they already read.  The variable is
    /// re-pointed the way `group_elem_write` re-points its own borrowed temp — `inline_ref`
    /// plus `skip_free`, because the place is not ours to free (@FR-O-Buffer's clause for a
    /// buffer that IS a place: not a store of the caller's, never freed, no identity guard).
    ///
    /// The caller's clear stays.  The callee's first op clears its buffer too, so the
    /// `OpClearVector` is redundant — but `clear_vector_field` also emits the KEYED SIBLING
    /// RESETS a grouped destination needs, and those are not.  The re-index on the other side
    /// is added by `keyed_sibling_view_fills`, which wraps the finished statement.
    ///
    /// Admission is POSITIVE and narrow: a direct call to a loft-defined callee whose LAST
    /// argument is the hidden buffer this site minted.  The one decline is any other argument
    /// that reaches the destination's base, and it is true by construction rather than by
    /// measurement: the callee clears its buffer BEFORE reading its arguments, so
    /// `h.v = grow(h.v)` would read an emptied vector.
    fn buffer_is_the_place(
        &mut self,
        to: &Value,
        rhs: &Value,
        parent_tp: &Type,
        rec_tp: &Value,
    ) -> Option<Vec<Value>> {
        let (vr, foreign) = self.place_buffer_of(to, rhs)?;
        let mut ops = self.clear_vector_field(to, parent_tp);
        self.vars.mark_inline_ref(vr);
        self.vars.set_skip_free(vr);
        ops.push(v_set(vr, to.clone()));
        if foreign {
            ops.extend(self.place_answer_copy(to, rhs, vr, rec_tp));
        } else {
            ops.push(rhs.clone());
        }
        Some(ops)
    }

    /// `(R-Place)`'s foreign-exit clause — the call handed the place, then its answer copied in
    /// where the exit taken answered another store (`return NAMES`, a parameter, a field of
    /// one).  The callee's own first act clears its buffer, so the place is empty or holds
    /// what an exit wrote before it answered elsewhere; the clear here drops that, and the
    /// append is the copy the unplaced call made.  An answer that IS the place is a
    /// `DbRef` equal to it, which `OpEqRef` reads, and copies nothing.  Such an answer is
    /// never a store the caller owns, so the answer local frees nothing.
    pub(crate) fn place_answer_copy(
        &mut self,
        to: &Value,
        rhs: &Value,
        vr: u16,
        elem_tp: &Value,
    ) -> Vec<Value> {
        let tp = self.vars.tp(vr).with_deps(&Deps::frame(vec![vr]));
        let ans = self.vars.unique("__pans", &tp, &mut self.lexer);
        self.vars.set_skip_free(ans);
        // `vr` holds the place: compared through it, the place's base is named only where the
        // place is written (`exit_record`'s receivers).
        let same = self.cl("OpEqRef", &[Value::Var(ans), Value::Var(vr)]);
        let clear = self.cl("OpClearVector", std::slice::from_ref(to));
        let append = self.cl(
            "OpAppendVector",
            &[to.clone(), Value::Var(ans), elem_tp.clone()],
        );
        let copy = v_block(vec![clear, append], Type::Void, "place_copy");
        vec![v_set(ans, rhs.clone()), v_if(same, Value::Null, copy)]
    }

    /// `(R-Place)`'s admission for "the buffer IS the place", shared by the assignment
    /// (`h.v = f(…)`) and the struct literal (`H { v: f(…) }`): the hidden buffer variable
    /// `rhs` was handed, when `to` may be handed to the call in its stead — a direct call to a
    /// loft-defined callee that fills its buffer and never mints into it, a place that exists
    /// unconditionally, and no other argument reaching the place's base.  The caller re-points
    /// the buffer (`inline_ref` + `skip_free`) and drops its copy — or, where the second half
    /// answers `true` (an exit answers a store the caller never owns), keeps the copy behind
    /// the answer's identity with the place ([`Self::place_answer_copy`]).
    pub(crate) fn place_buffer_of(&self, to: &Value, rhs: &Value) -> Option<(u16, bool)> {
        if !crate::keys::buffer_is_the_place_enabled() || self.first_pass {
            return None;
        }
        let Value::Call(d_nr, args) = rhs.unspan() else {
            return None;
        };
        if !self.data.def(*d_nr).name.starts_with("n_") || args.is_empty() {
            return None;
        }
        let Some(Value::Var(vr)) = args.last().map(Value::unspan) else {
            return None;
        };
        let vr = *vr;
        if !self.vars.is_caller_hidden_buf(vr) {
            return None;
        }
        // The callee must FILL the buffer it is handed, never MINT into it.  `(R-Place)` says
        // so — *"a callee that may hand back a store it did not mint"* — and it is not the
        // vacuous clause it looks: a projection chain (`return g().inner.v`) lowers to
        // `OpDatabase(__retbuf)` INTO its buffer parameter, replacing whatever DbRef the caller
        // put there.  Handed the destination, it mints over it and the record holding the place
        // takes the callee's writes — the caller's other fields answer the callee's values.  So
        // the admission READS THE CALLEE and declines a body that mints into any argument slot
        // — the positive form of the rule's decline, as B2 unit 1 is for records.
        // A WRAPPER mint — a returned collection literal's `main_vector<T>` — is not one: on a
        // live place it answers the place, the collection there released
        // (`Stores::mint_at_place`, both backends), so the literal FILLS what it is handed.
        let foreign = self.callee_buffer_exits(*d_nr, &mut Vec::new())?;
        // The place must EXIST at the call, unconditionally.  A field of a struct-ENUM VARIANT
        // does not: it lowers through a variant check — `OpGetField(if <tag == V> { subj } else
        // { OpNullRefSentinel() }, …)` — so on any other variant the base is the sentinel and
        // the "place" is a record that was never written.  Handing that to a callee as its
        // buffer makes the callee write into it: measured, `payload_bytes` refused with
        // *"record N claims size 0 … it has been freed or was never written"*, which is
        // the store's claim guard catching this unit rather than a value going quietly wrong.
        // `projection_container_place` sees THROUGH the variant check by design (it answers
        // which container a view came out of), so the sentinel is what this has to look for.
        let sentinel = self.data.def_nr("OpNullRefSentinel");
        if to.any_node(&mut |n| matches!(n, Value::Call(d, a) if *d == sentinel && a.is_empty())) {
            return None;
        }
        let (base, _) = crate::use_analysis::projection_container_place(&self.data, to)?;
        let rest: Vec<Value> = args[..args.len() - 1].to_vec();
        if rest.iter().any(|a| a.reads_var(base)) {
            return None;
        }
        // A place held in a name of the compiler's (`e.defs[0]!.list = f(e)`) hides whose record
        // it is, so any heap argument may reach it: the callee would read the list just cleared.
        if self.vars.is_place_temp(base)
            && rest.iter().any(|a| {
                a.any_node(
                &mut |n| matches!(n, Value::Var(v) if crate::scopes::by_place(self.vars.tp(*v))),
            )
            })
        {
            return None;
        }
        Some((vr, foreign))
    }

    /// The callee half of "the buffer IS the place", with the foreign-exit clause: `None`
    /// where the callee may not be placed, `Some(false)` where every exit answers the buffer,
    /// `Some(true)` where some exit instead answers a store the caller never owns — a global
    /// constant (`OpConstRef`), a parameter, a field of either — which the call site copies
    /// in after the call ([`Self::place_answer_copy`]).  A store the callee minted is never
    /// such an answer: it would be the caller's to free, and placed it would be nobody's.
    /// `@FR-F-Order` — a body this walk has not finished holds the last pass's reading, so
    /// it is asked nothing: the callee declines (`Parser::row_of`).
    pub(super) fn callee_buffer_exits(&self, d_nr: u32, active: &mut Vec<u32>) -> Option<bool> {
        buffer_exits(&self.data, &self.database, d_nr, active, &|d| {
            self.row_of(d) == crate::rows::Row::Final
        })
    }

    fn clear_vector_field(&mut self, to: &Value, parent_tp: &Type) -> Vec<Value> {
        let holders = self.group_holders(to, Some(parent_tp));
        self.clear_vector_at(to, &holders, None)
    }

    /// The clear of the vector at `to`, whose records — when it is a field — are `holders`'
    /// and whose type, when the caller has it, is `vec_tp`: the sibling views reset
    /// when it holds a group's records, then those records released when its element type is
    /// linked (`linked_clear_release`), then the length reset.  `v.clear()`, `clear(v)` and
    /// `v = …` empty a vector through here, so the three spellings answer alike
    /// (`@FR-Col-Group`, `@FR-H-Removed`).
    pub(crate) fn clear_vector_at(
        &mut self,
        to: &Value,
        holders: &[super::group_holders::GroupHolder],
        vec_tp: Option<&Type>,
    ) -> Vec<Value> {
        // `@FR-Col-Group` — a clear through a second vector empties the group, as one through a
        // keyed view does: the primary releases the records.
        if !holders.is_empty() {
            return self.group_clear(holders);
        }
        let mut ops = Vec::new();
        ops.extend(self.linked_clear_release(to, vec_tp));
        ops.push(self.cl("OpClearVector", std::slice::from_ref(to)));
        ops
    }

    /// `@FR-H-RefHome`, `@FR-H-Removed` — a reassignment `p = value` of a named local whose
    /// OWN record a stored reference names ([`Parser::referenced_record_local`]): the store
    /// stays `p`'s, so the reference never names a freed one.  The value is built in a temp
    /// first (it may read `p`), then a present value is written INTO `p`'s record, which the
    /// reference reads as it reads a field overwritten in place; an absent `p` takes a record
    /// first.  A null removes the record: the reference reads null, and a later value is a
    /// new record.  `p`'s store goes with the null, so each holder field that still names the
    /// record is set to null first ([`Parser::HOME_REMOVE`]).
    fn referenced_record_write(
        &mut self,
        code: &mut Value,
        v: u16,
        d: u32,
        f_type: &Type,
        parent_tp: Type,
        skip_validate: bool,
    ) -> Type {
        let tmp = self.create_unique("__home_val", &f_type.without_deps());
        self.vars.defined(tmp);
        let tmp_v = Value::Var(tmp);
        // `code` is the destination hint a literal builds into: the temp, not `p`.
        *code = tmp_v.clone();
        let tp =
            self.parse_assign_op_inner(code, "=", f_type, &tmp_v, parent_tp, tmp, skip_validate);
        let kt = Value::Int(i32::from(self.data.def(d).known_type()));
        let p = Value::Var(v);
        let present = |s: &mut Self, r: &Value| s.cl("OpConvBoolFromRef", std::slice::from_ref(r));
        let p_absent = {
            let b = present(self, &p);
            self.cl("OpNot", &[b])
        };
        let mint = self.cl("OpDatabase", &[p.clone(), kt.clone()]);
        let write = v_block(
            vec![
                v_if(p_absent, mint, Value::Null),
                self.cl("OpCopyRecord", &[tmp_v.clone(), p.clone(), kt.clone()]),
            ],
            Type::Void,
            "home_write",
        );
        let stmt = if f_type.is_optional() {
            // The removal itself — each holder field the compiler proves still names the
            // record set to null — is prepended by `scopes::insert_home_removals`, which knows
            // the holders; the null frees `p`'s store as any null does.
            let null = self.cl("OpNullRefSentinel", &[]);
            let remove = v_block(vec![v_set(v, null)], Type::Void, Self::HOME_REMOVE);
            let test = present(self, &tmp_v);
            v_if(test, write, remove)
        } else {
            write
        };
        let assign = std::mem::replace(code, Value::Null);
        *code = Value::Insert(vec![assign, stmt]);
        tp
    }

    /// The block a null written into a referenced home local is lowered in
    /// ([`Parser::referenced_record_write`]); `scopes::insert_home_removals` finds it.
    pub(crate) const HOME_REMOVE: &'static str = "home_remove";

    /// `@FR-H-RefHome` — the in-place clear a reassignment of a referenced local owes: the
    /// vector's `clear_vector_at`, or a keyed collection's `OpClearKeyed`; both send each
    /// record through `Store::delete` (`@FR-H-Removed`).  `None` for any other type.
    fn referenced_local_clear(&mut self, to: &Value, f_type: &Type) -> Option<Vec<Value>> {
        if matches!(f_type.base(), Type::Vector(_, _)) {
            return Some(self.clear_vector_at(to, &[], Some(f_type)));
        }
        let kt = self.keyed_type_id(f_type)?;
        Some(vec![self.cl(
            "OpClearKeyed",
            &[to.clone(), Value::Int(i32::from(kt))],
        )])
    }

    /// `@C145`, `@FR-H-Removed` — the release a clear of the vector at `to` owes when its
    /// element type is linked: each element is a record of its own (an `array`), and the
    /// length reset `OpClearVector` performs would strand those records in the store — still
    /// claimed, and still read through a stored reference that named one.  Keeping the range
    /// `[0, 0)` sends every record through `Store::delete`, which leaves the mark the
    /// reference reads as null.  For a place that is no record's field ([`Self::group_clear`] has
    /// those) — a local, an element of an outer vector — by its type, `vec_tp` or the local's.  `None` for
    /// an inline element type, whose elements die with the length reset.
    pub(crate) fn linked_clear_release(
        &mut self,
        to: &Value,
        vec_tp: Option<&Type>,
    ) -> Option<Value> {
        if self.first_pass {
            return None;
        }
        let tp = match (vec_tp, to.unspan()) {
            (Some(tp), _) => tp.clone(),
            (None, Value::Var(v)) => self.vars.tp(*v).clone(),
            _ => return None,
        };
        let Type::Vector(content, _) = tp.peel_link().base() else {
            return None;
        };
        let content = content.as_ref().clone();
        let elem = self
            .data
            .vector_element_type(&content, &mut self.database)?;
        if !self.database.is_linked(elem) {
            return None;
        }
        Some(self.keep_none(to, elem))
    }

    /// `OpKeepVectorRange(to, elem, 0, 0)`: every element released, the length zero.
    pub(super) fn keep_none(&mut self, to: &Value, elem: u16) -> Value {
        self.cl(
            "OpKeepVectorRange",
            &[
                to.clone(),
                Value::Int(i32::from(elem)),
                Value::Int(0),
                Value::Int(0),
            ],
        )
    }

    /// The `(open, field, receiver)` of a field place of an OPEN instance
    /// (`Parser::TV_FIELD`, deferred to each monomorph) — the second spelling of a field
    /// place beside `OpGetField`, which [`Parser::is_field`] matches.
    /// Is `to` a place inside a field of an OPEN instance — the deferred field itself, or a
    /// place projected from it (`q.ps[0].s`)?  Such a place names a variable only once each
    /// instance lowers it, so [`lhs_base_var`] finds none.  `false` for every other shape:
    /// only a projection's FIRST argument carries the place it projects from.
    pub(crate) fn roots_in_open_field(to: &Value) -> bool {
        match to.unspan() {
            Value::Block(bl) => bl.name == Self::TV_FIELD,
            Value::Call(_, args) => args.first().is_some_and(Self::roots_in_open_field),
            _ => false,
        }
    }

    pub(crate) fn open_field_place(to: &Value) -> Option<(i32, i32, Value)> {
        match to.unspan() {
            Value::Block(bl) if bl.name == Self::TV_FIELD => match &bl.operators[..] {
                [Value::Int(open), Value::Int(f_nr), receiver] => {
                    Some((*open, *f_nr, receiver.clone()))
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// The whole write `s.v = value` of a plain vector FIELD (`@FR-B-Copy`, `(E-Asgn)`): the
    /// field is emptied and refilled from the value, so `=` never means `+=`.  `true` when
    /// `code` now holds the write; `false` for a right side that is no vector, which the
    /// caller lowers as before.  Shared by a concrete field and by each instance of a
    /// generic struct's field (`lower_open_field_set`), which reaches it with the right
    /// side built apart and no snapshot (`snapshot_len` 0).
    #[expect(
        clippy::too_many_lines,
        reason = "one write, lowered by what its value is: null, a literal, a value built in place, an owned or borrowed local, a call or a projection"
    )]
    pub(crate) fn assign_vector_field(
        &mut self,
        code: &mut Value,
        to: &Value,
        f_type: &Type,
        s_type: &Type,
        lhs_parent_tp: &Type,
        snapshot_len: usize,
    ) -> bool {
        // Read the `?` BEFORE `.base()` peels it away — it is the whole difference
        // between a field that may record absence and one that may not.
        let declared_nullable = matches!(f_type, Type::Optional(_));
        let f_type = f_type.base();
        // `q.xs = null` on a `vector<T>?` field emitted a discarded null
        // sentinel: the field kept its records (leaking them) and kept its length, so
        // the clear the author asked for did not happen at all.  What the storage can
        // express today is exactly the empty vector — a vector field holds a record id
        // and `0` means "no records", with no room left to say *absent* rather than
        // *empty* — so `= null` does what `= []` does, and the reader half of this
        // issue (`q.xs == null` still answering false) waits on that representation.
        // Freeing what the field holds is the part the write side owns, and it is
        // strictly better than dropping the statement.
        //
        // loft#922 — and it does NOT depend on the `?`.  Under the null model only the
        // SCALAR default flips to non-null: a heap type stays nullable, so `vector<T>`
        // and `vector<T>?` are one type with one layout, and (N-Store) has nothing to
        // say about a `null` reaching either.  Gating the clear on the `?` therefore
        // split one type's behaviour in two — the declared-nullable field cleared while
        // the identical field spelled without the `?` dropped the statement in silence,
        // keeping the records it was told to release.
        if matches!(s_type.base(), Type::Null) {
            // And now it also MARKS the field absent, which is what makes
            // the reader half work: `= null` and `= []` both release the records, and
            // only the first leaves the reserved id behind.
            let ops = self.clear_vector_field_as(to, lhs_parent_tp, f_type, declared_nullable);
            *code = Value::Insert(ops);
            return true;
        }
        let is_empty_literal = matches!(code, Value::Insert(ls) if ls.is_empty());
        let is_nonempty_literal = matches!(code, Value::Insert(ls) if !ls.is_empty());
        // A vector LITERAL assigned to a CAPTURED collection arrives as a `Block` that
        // builds its elements STRAIGHT INTO the destination — @PLN93's build-into-target,
        // which is what makes `coll += [x]` work through a capture — where a struct field
        // gets a `Value::Insert` of the same ops.  Different wrapper, same situation, and
        // the cure is P261's either way: run the clear FIRST and let the construction
        // fill an emptied collection.  Treating it as an ordinary value RHS instead is
        // what read back EMPTY — the clear ran after the build and erased it.
        let literal_builds_into_dest =
            matches!(code, Value::Block(_)) && self.value_writes_into(code, to);
        let rhs_is_vector = matches!(s_type.base(), Type::Vector(_, _));
        if is_empty_literal {
            *code = Value::Insert(self.clear_vector_field(to, lhs_parent_tp));
            return true;
        }
        if is_nonempty_literal {
            let clear = self.clear_vector_field(to, lhs_parent_tp);
            if let Value::Insert(ls) = code {
                // After the literal's snapshot of this field, when it took one
                // (`snapshot_read_destination`): the clear is the detach it precedes.
                let at = snapshot_len;
                for (i, op) in clear.into_iter().enumerate() {
                    ls.insert(at + i, op);
                }
            }
            return true;
        }
        if literal_builds_into_dest {
            let clear = self.clear_vector_field(to, lhs_parent_tp);
            // After the literal's snapshot of this destination, when it took one: the
            // clear is the detach the snapshot must precede (`@FR-O-Detach`).  Put it
            // INSIDE the block at the snapshot's end rather than ahead of the whole
            // block, or the snapshot copies an already-emptied destination and the build
            // reads its own result — which is what a CAPTURED collection did, the one
            // destination that reaches this arm and reads itself.
            if snapshot_len > 0
                && let Value::Block(bl) = code
            {
                for (i, op) in clear.into_iter().enumerate() {
                    bl.operators.insert(snapshot_len + i, op);
                }
            } else {
                let mut ops = clear;
                ops.push(code.clone());
                *code = Value::Insert(ops);
            }
            return true;
        }
        if !is_nonempty_literal
            && rhs_is_vector
            && let Type::Vector(elm_tp, _) = f_type
        {
            // `s.v = s.v` is a no-op; don't
            // emit a clear (which would wipe the field) + append (which
            // would then see an empty source).
            // Plan-07 phase 1: compare via unspan() so the same
            // expression wrapped at two different source positions
            // (LHS `s.v` at one column, RHS `s.v` at another) still
            // compares equal.
            if *code.unspan() == *to.unspan() {
                *code = Value::Insert(Vec::new());
                return true;
            }
            let elm_tp_clone = (**elm_tp).clone();
            // Narrow-aware element type (see `append_elem_tp`).
            let rec_tp = Value::Int(self.append_elem_tp(&elm_tp_clone));
            // When the RHS may alias the destination, the OpClearVector
            // below would wipe that data before OpAppendVector can copy
            // it — capture the RHS into a fresh local first so its
            // storage is independent of the clear.  Two aliasing shapes:
            // - a non-Var RHS (e.g. `s.v = pop_tail(s.v, 1)`), and
            // - #320: a Var that BORROWS the destination (`w = s.v;
            //   w += [43]; s.v = w` — w and the field share one store;
            //   clear+append emptied the field).  A borrow is visible in
            //   the var's type deps; only a dep-free (owned) var is
            //   provably alias-free and may take the direct fast path.
            // @FR-O-Proxy asks copy — an ALIASING question: only a dep-free var is
            // provably independent of the destination, so only it may take the direct
            // clear+append.  The other arm materialises into a temp; neither frees.
            let owned_var_rhs = matches!(
                code.unspan(),
                Value::Var(rv) if self.vars.tp(*rv).depend().is_empty()
            );
            // A field that may record absence takes the whole-value REPLACE for every
            // copy below, temp fills included: an append cannot make its target absent,
            // so `o.v = o2.v` with `o2.v` null read back `[]`.  The rule the local
            // destination follows (`lower_vec_copy_bind`) and the keyed field's
            // `OpReplaceKeyed` carries; a dense field keeps the append and its IR.
            let whole = if declared_nullable {
                "OpReplaceVector"
            } else {
                "OpAppendVector"
            };
            if owned_var_rhs {
                let mut ops = self.clear_vector_field(to, lhs_parent_tp);
                let append = self.cl(whole, &[to.clone(), code.clone(), rec_tp]);
                ops.push(append);
                *code = Value::Insert(ops);
            } else if matches!(code.unspan(), Value::Var(_)) {
                // Borrowed Var: a synthetic `Set(tmp, Var(w))` would alias
                // again (it bypasses the parse-time vector deep-copy
                // lowering) — build the temp as a fresh empty vector and
                // element-append the borrow into it BEFORE the clear.
                let rhs_saved = code.clone();
                let dep_free_tp = Type::Vector(Box::new(elm_tp_clone.clone()), Deps::none());
                let tmp = self.vars.unique("_p154_rhs", &dep_free_tp, &mut self.lexer);
                let init_tmp = v_set(tmp, Value::Null);
                let fill_tmp = self.cl(whole, &[Value::Var(tmp), rhs_saved, rec_tp.clone()]);
                let clear = self.clear_vector_field(to, lhs_parent_tp);
                let append = self.cl(whole, &[to.clone(), Value::Var(tmp), rec_tp]);
                let mut ops = vec![init_tmp, fill_tmp];
                ops.extend(clear);
                ops.push(append);
                *code = Value::Insert(ops);
            } else if !(declared_nullable && matches!(s_type, Type::Optional(_)))
                && let Some(ops) =
                    self.buffer_is_the_place(to, &code.clone(), lhs_parent_tp, &rec_tp)
            {
                // Not for a `?` field fed by a `?` call: the field is handed over as the
                // callee's return BUFFER, and a `return null` answers the null VALUE and
                // leaves the buffer untouched, so the field read back `[]`.  The general
                // arm below binds the result and replaces, which sees the null.
                *code = Value::Insert(ops);
            } else {
                let rhs_saved = code.clone();
                // Dep-free, like the borrowed-Var arm above: the temp holds the
                // RHS's OWN storage, so its type must say it owns it.  Built from
                // `f_type` — the destination FIELD's type — it inherited the
                // field's deps, read as a borrow of the struct, and was never
                // freed at scope end.  An RHS that allocates then leaked its store
                // for the lifetime of the program: `b.d = f#read(8) as
                // vector<single>` (loft#897), where binding the same expression to
                // a local first was clean, because a user local has no such dep.
                let dep_free_tp = Type::Vector(Box::new(elm_tp_clone.clone()), Deps::none());
                let tmp = self.vars.unique("_p154_rhs", &dep_free_tp, &mut self.lexer);
                // …but that is only true when the RHS ALLOCATED what it hands
                // back.  Where it hands back storage someone else owns — a
                // return buffer the caller allocated, or a projection into a
                // record the temp merely names — the `Set` below aliases that
                // storage, and owning it here frees it at the temp's scope exit
                // while its real owner is still live.  Inside a loop that scope
                // exit is once per ITERATION (loft#906); across a call it is the
                // caller's argument (loft#939).  The real owner still frees it.
                //
                // Silent in a release build until the slot is REUSED, which is
                // what turns it from a dangling read into a wrong answer: the
                // `LOFT_POISON` gate makes the loop shape a SIGSEGV instead,
                // because `b.items = add(b.items, k)` then reads a record
                // overwritten with 0xDEADBEEF.
                //
                // @FR-H-CopySelf — and a PROJECTION may be the destination itself
                // (`o.inner.sub = o.inner.sub`) or live inside it (`n.kids =
                // n.kids[0].kids`), so a temp that only names it is emptied or freed by
                // the clear below before the append reads it.  A projection
                // is COPIED into a fresh temp first, as the borrowed-Var arm above does;
                // the temp then owns its copy and frees it.
                // The type's deps are one spelling of a projection; the value's SHAPE is the
                // other — a destructured tuple member (`(s.n, s.t, s.v) = trio(…)` reads
                // `OpGetField(__ref_N, …)`) carries no dep, and staged as an owner the temp
                // freed the call's tuple store beside `__ref_N` (`@FR-H-FreeTwice`).
                // `LOFT_NO_UNTYPED_PROJECTION_COPY=1` reads the type only.
                let projection = !s_type.depend().is_empty()
                    || !s_type.base().depend().is_empty()
                    || (matches!(rhs_saved.unspan(), Value::Call(d, _)
                        if crate::use_analysis::is_projection_op(&self.data, *d))
                        && !crate::env_once!(
                            std::env::var_os("LOFT_NO_UNTYPED_PROJECTION_COPY").is_some()
                        ));
                let fill_tmp = if projection {
                    vec![
                        v_set(tmp, Value::Null),
                        self.cl(whole, &[Value::Var(tmp), rhs_saved, rec_tp.clone()]),
                    ]
                } else {
                    if Self::borrows_its_storage(&self.data, &rhs_saved, s_type) {
                        self.vars.set_skip_free(tmp);
                    }
                    vec![v_set(tmp, rhs_saved)]
                };
                let clear = self.clear_vector_field(to, lhs_parent_tp);
                let append = self.cl(whole, &[to.clone(), Value::Var(tmp), rec_tp]);
                let mut ops = fill_tmp;
                ops.extend(clear);
                ops.push(append);
                *code = Value::Insert(ops);
            }
            return true;
        }
        false
    }

    /// The clear a `= null` performs, plus the mark that says *absent*.
    ///
    /// Releasing the records is the same work `= []` does and is not in question — the
    /// field was told to let go of them either way. What `null` adds is the DISTINCTION:
    /// afterwards the field holds `DbRef::ABSENT_REC` rather than the `0` that means an
    /// empty collection, so `f.xs == null` can finally answer true without `f.xs = []`
    /// answering it too.
    ///
    /// Marked only when the field's declared type carries the `?`. The clear itself
    /// deliberately does NOT depend on it (loft#922 — a heap field is one type and one
    /// layout whichever way it is spelled, and gating the RELEASE on the `?` silently kept
    /// records the author had let go). The MARK is the opposite case: `?` is exactly the
    /// declaration that this field may be absent, so writing the marker into a field
    /// declared without one would let it read back as a null its own type forbids.
    fn clear_vector_field_as(
        &mut self,
        to: &Value,
        parent_tp: &Type,
        f_type: &Type,
        nullable: bool,
    ) -> Vec<Value> {
        let mut ops = self.clear_vector_field(to, parent_tp);
        if !nullable || !Self::is_collection_type(f_type.base()) {
            return ops;
        }
        #[allow(clippy::cast_possible_wrap)]
        let absent = Value::Int(crate::keys::DbRef::ABSENT_REC as i32);
        // A captured list is the pointer its closure record keeps, and that pointer names the
        // variable's own word: the mark goes there, and never over the pointer (loft#3328).
        if self.is_captured_dbref(to) && crate::keys::captured_list_null_enabled() {
            ops.push(self.cl("OpSetInt4", &[to.clone(), Value::Int(0), absent]));
            return ops;
        }
        // Write into the HOLDER's 4-byte field word, not through the field READ.
        // `to` is `OpGetField(holder, offset, struct_tp)`, and its VALUE is a reference to
        // the collection — writing at offset 0 of that lands in the collection record's own
        // header. The slot that has to carry the marker is the one the struct literal
        // writes, `OpSetInt4(holder, offset, …)`, so rebuild it from the same two arguments.
        if let Value::Call(_, args) = to.unspan()
            && args.len() >= 2
        {
            let holder = args[0].clone();
            let offset = args[1].clone();
            ops.push(self.cl("OpSetInt4", &[holder, offset, absent]));
        }
        ops
    }
    /// The write of a whole KEYED value `src` into the keyed struct field `to`
    /// when that field is a member of a linked group; `None` for any other destination,
    /// which keeps its `OpReplaceKeyed`.
    ///
    /// `OpReplaceKeyed` is handed the member's place and type and nothing of the group, so
    /// its copy filled the one member and left the others out of step (`@FR-Col-Group`): a
    /// vector member read length 0 beside lookups that answered.  `OpFillKeyed` files each
    /// record through `record_finish`, which is the route that keeps a group's members
    /// agreeing, and `FILL_KEYED_SOURCE` tells it the source is keyed.  The caller emits the
    /// group clear in front when the write REPLACES (`=`); a literal's field is new.
    pub(crate) fn keyed_group_fill(
        &mut self,
        to: &Value,
        parent_tp: &Type,
        kt: u16,
        tp_val: i32,
        src: &Value,
    ) -> Option<Value> {
        if !self.in_group(&self.group_holders(to, Some(parent_tp))) {
            return None;
        }
        // No source-free bit: the scope pass releases a call's result itself.
        let flag = crate::database::FILL_KEYED_SOURCE;
        Some(self.fill_keyed_op(to, parent_tp, kt, tp_val & 0x7FFF, src, flag))
    }

    /// The source of a whole-collection write into a keyed struct field, read BEFORE the
    /// destination is cleared: the ops that stage it, and the value the fill then reads.
    ///
    /// `=` replaces, so the clear comes first — and a source that reads the destination
    /// (`x.by_k = keep(x, 6)`, a projection of the group itself) was evaluated after it, over
    /// a collection already emptied: the write answered nothing, in silence.  Only an OWNED
    /// local is provably independent of the destination (a borrow shows in its deps) and is
    /// read where it stands; every other source is copied into a temp of its own first —
    /// what `__p154_rhs` does for a vector field (`@FR-H-CopySelf`).
    fn staged_keyed_field_source(&mut self, val: &Value, src_tp: &Type) -> (Vec<Value>, Value) {
        // @FR-O-Proxy asks copy — an aliasing question: a dep-free local is read in place,
        // every other source is copied first; neither arm frees.
        if matches!(val.unspan(), Value::Var(v) if self.vars.tp(*v).depend().is_empty()) {
            return (Vec::new(), val.clone());
        }
        if let Type::Vector(elm, _) = src_tp.base() {
            let elm = (**elm).clone();
            let rec_tp = Value::Int(self.append_elem_tp(&elm));
            let tmp_tp = Type::Vector(Box::new(elm), Deps::none());
            let tmp = self.vars.unique("_kfill_rhs", &tmp_tp, &mut self.lexer);
            let fill = self.cl("OpAppendVector", &[Value::Var(tmp), val.clone(), rec_tp]);
            return (vec![v_set(tmp, Value::Null), fill], Value::Var(tmp));
        }
        let Some(kt) = self.keyed_type_id(src_tp) else {
            return (Vec::new(), val.clone());
        };
        let tmp = self
            .vars
            .unique("_kfill_rhs", src_tp.base(), &mut self.lexer);
        for d in self.vars.tp(tmp).depend() {
            self.vars.make_independent(tmp, d);
        }
        let tp_val = if self.call_gives_away_its_store(val) {
            i32::from(kt) | 0x8000
        } else {
            i32::from(kt)
        };
        let copy = self.cl(
            "OpReplaceKeyed",
            &[val.clone(), Value::Var(tmp), Value::Int(tp_val)],
        );
        (vec![v_set(tmp, Value::Null), copy], Value::Var(tmp))
    }

    /// The whole of `field = <collection value>` for a keyed struct field that is filled
    /// record by record: the source staged, the group-aware clear, then the fill.
    pub(crate) fn keyed_field_replace(
        &mut self,
        to: &Value,
        parent_tp: &Type,
        kt: u16,
        tp_val: i32,
        val: &Value,
        src_tp: &Type,
    ) -> Option<Value> {
        let keyed = crate::parser::vectors::is_keyed(src_tp);
        if keyed {
            // Outside a linked group a keyed value keeps its `OpReplaceKeyed`.
            self.keyed_group_fill(to, parent_tp, kt, tp_val, val)?;
            if *to.unspan() == *val.unspan() {
                // A member assigned to itself keeps what it holds.
                return Some(Value::Insert(Vec::new()));
            }
        }
        let (mut ops, src) = self.staged_keyed_field_source(val, src_tp);
        // A staged source is the temp's to release; one read in place keeps its bit.
        let tp_val = if ops.is_empty() {
            tp_val
        } else {
            tp_val & 0x7FFF
        };
        let fill = if keyed {
            self.keyed_group_fill(to, parent_tp, kt, tp_val, &src)?
        } else {
            self.fill_keyed_op(to, parent_tp, kt, tp_val, &src, 0)
        };
        ops.extend(self.keyed_group_clear(to, kt, parent_tp));
        ops.push(fill);
        Some(Value::Insert(ops))
    }

    /// `to`, a read of one member of a linked group (`OpGetField(base, off, tp)`), turned into
    /// the read of the member at `off`, whose type is `tp`.
    pub(super) fn field_at(to: &Value, off: u16, tp: u16) -> Value {
        let mut out = to.unspan().clone();
        if let Value::Call(_, args) = &mut out
            && let Some(slot) = args.get_mut(1)
        {
            *slot = Value::Int(i32::from(off));
            // The field's own type, as a read of it names it (the sibling's was copied in).
            if let Some(t) = args.get_mut(2) {
                *t = Value::Int(i32::from(tp & !crate::database::CLEAR_KEYED_VIEW));
            }
        }
        out
    }

    /// The place a postfix `x?` on an assignment left-hand side was reading, if `to` is
    /// that discharge.
    ///
    /// [`Parser::build_null_coalesce_default`] emits two shapes for one meaning: a
    /// temp-bound `ncc` block when the subject is non-trivial (`b.d?` — the temp keeps the
    /// subject from being evaluated twice), and a bare null-check `if` when it is trivial
    /// (`v?`).  Both name their subject in the position this reads, and that subject is the
    /// place the assignment writes.
    ///
    /// Callers must check [`Parser::last_place_discharge`] first: an explicit `a ?? d`
    /// builds the identical shape and names no place (loft#1205).
    ///
    /// Reads [`null_discharge_subject`], the one home for what a discharge looks like, which
    /// [`lhs_base_var`] also consults — so "which place was this discharge reading?" and "which
    /// binding does a write through a discharge reach?" cannot drift apart.  That home also
    /// declines the variant-field guard, the OTHER `if` that reaches a left-hand side:
    /// its then arm is the receiver rather than a place, so a guard reached with the flag set
    /// by a `?` elsewhere in the same left-hand side is left alone instead of peeled into.
    fn peel_place_discharge(to: &Value, data: &crate::parser::Data) -> Option<Value> {
        null_discharge_subject(to, data).cloned()
    }

    /// The subject of a discharge sitting at the RECEIVER of a KEYED element accessor —
    /// `h?[k]`, `n.h?[k]` — when the place is one, and `None` when it is not.
    ///
    /// `@FR-E-Asgn-Discharge` says the write lands in `place`, and for a collection the `?`
    /// asks for exactly what the place already does.  That holds one level in as well: the
    /// discharge here is the RECEIVER of the target rather than the target, and the place the
    /// write must reach is still the collection the `?` was reading.  Left unpeeled, the null
    /// path writes into the fresh default the discharge builds for its `else` arm — a
    /// collection nobody holds, dropped at the end of the statement.
    ///
    /// A KEYED accessor only.  A keyed element write is the one element write that CREATES its
    /// slot, so it is the only one for which "build the empty collection first" changes the
    /// answer; a vector element write addresses an EXISTING slot, and on the null path there is
    /// no element either side of the peel.  A struct-field walk (`OpGetField`) is excluded on
    /// the rule's own grounds — `h.i?.x = …` has no "build the empty one first" on its null
    /// path, which is why it is resolved through [`lhs_base_var`] instead.
    ///
    /// Reads [`null_discharge_subject`], the one home for what a discharge looks like, so this
    /// and the whole-place spelling cannot drift apart about which shapes carry one.
    fn keyed_receiver_discharge<'a>(
        to: &'a Value,
        data: &crate::parser::Data,
    ) -> Option<&'a Value> {
        let Value::Call(d_nr, args) = to.unspan() else {
            return None;
        };
        if data.def(*d_nr).name() != "OpGetRecord" {
            return None;
        }
        null_discharge_subject(args.first()?, data)
    }

    /// Does this assignment PLACE read through a null discharge, in either position?
    ///
    /// The one predicate both readers of a discharged left-hand side ask: the refusal of an
    /// explicit `(a ?? d)`, which names two values and no place, and the peel that rewrites a
    /// postfix `x?` to the place it was reading.  While the refusal saw only the whole-place
    /// spelling, `(n.h ?? [])[k] = v` was neither refused nor peeled — it lowered to a write
    /// into the coalesce's throwaway default and lost it in silence.
    fn place_reads_through_discharge(to: &Value, data: &crate::parser::Data) -> bool {
        null_discharge_subject(to, data).is_some()
            || Self::keyed_receiver_discharge(to, data).is_some()
    }

    /// Seed `place` with type `base`'s default when — and only when — it is null, so a
    /// compound assignment written `place? op= e` reads the default the `?` asked for.
    ///
    /// GUARDED, rather than the shorter `place = place?`: that spelling reads the place on
    /// its own right-hand side, and a `text` local's store CLEARS the destination before it
    /// copies, so the copy read a buffer the clear had just emptied — `t? += "cd"` on
    /// `t = "ab"` answered `"cd"`.  The guard's store takes a CONSTANT, so no place is
    /// ever its own source.  `None` when the type has no default (`(D-NoRef)`) or the place
    /// is a shape [`Parser::place_store`] cannot write, which leaves the statement as the
    /// peel alone made it.
    fn discharge_seed(&mut self, place: &Value, base: &Type) -> Option<Value> {
        let (default, _) = self.build_default(base)?;
        let store = self.place_store(place, default)?;
        let present = self.coalesce_not_null(place, base);
        let absent = self.cl("OpNot", &[present]);
        Some(v_if(absent, store, Value::Insert(Vec::new())))
    }

    /// Emit a store of `value` into `place`, where `place` is the left-hand side of an
    /// assignment as the expression parser built it.
    ///
    /// The two shapes an assignment place takes: a bare local (`Value::Var`), and a heap
    /// read (`OpGet<T>(base, offset)`) whose writing twin
    /// [`Parser::call_to_set_op`] already names.  `None` for anything else, which leaves
    /// the caller with no seed rather than a store to a place it could not identify.
    fn place_store(&mut self, place: &Value, value: Value) -> Option<Value> {
        match place.unspan().clone() {
            Value::Var(v) if v != u16::MAX => Some(v_set(v, value)),
            Value::Call(d, args) => {
                let name = self.data.def(d).name().to_string();
                if !name.starts_with("OpGet") {
                    return None;
                }
                Some(self.call_to_set_op(&name, &args, value, "="))
            }
            _ => None,
        }
    }

    /// @FR-N-Decl — an assignment's TARGET is a PLACE, not a value read, so a flow
    /// narrowing has nothing to say about it: the proof describes what the slot currently
    /// HOLDS and it dies at this write (`parse_assign_op_inner` drops it once the store is
    /// built).  The target was parsed as an expression, which peels a proven-non-null
    /// variable to its base — so a declared `τ?` slot answered `τ`, and writing a `τ?` into
    /// its own declared type was reported as a nullable reaching a non-null slot.  Restoring
    /// just the marker keeps the deps and the reference spelling the read derived.
    pub(super) fn declared_face(
        &self,
        to: &Value,
        f_type: &Type,
        parent_tp: &Type,
    ) -> Option<Type> {
        match to.unspan() {
            Value::Var(v_nr)
                if self.vars.exists(*v_nr)
                    && self.narrowed_non_null.contains(v_nr)
                    && matches!(self.vars.tp(*v_nr), Type::Optional(_))
                    && !matches!(f_type, Type::Optional(_)) =>
            {
                Some(Type::Optional(Box::new(f_type.clone())))
            }
            // The same through a link (`@FR-B-Ref-Write`): `s = null` inside `if s != null` writes
            // the `S?` that `s: &S?` names.
            Value::Var(v_nr)
                if self.vars.exists(*v_nr)
                    && self.narrowed_non_null.contains(v_nr)
                    && !crate::env_once!(crate::keys::env_set("LOFT_NO_LINK_DECLARED_FACE"))
                    && matches!(self.vars.tp(*v_nr).base(), Type::RefVar(d) if d.is_optional())
                    && matches!(f_type.base(), Type::RefVar(n) if !n.is_optional()) =>
            {
                match f_type.base() {
                    Type::RefVar(n) => Some(Type::RefVar(Box::new(Type::optional((**n).clone())))),
                    _ => None,
                }
            }
            // A keyed ELEMENT place answers the element's own type, never the receiver's `?`.
            // `@FR-N-Domain` gives a keyed READ through an absent collection `τ?`,
            // and that `?` describes the READ: `(Col-Insert-Absent)` makes the WRITE total — an
            // absent keyed destination is materialised by the write itself, which
            // is what makes the bare `h[k] = v` and the discharged `h?[k] = v` agree.  Carried
            // into the place, the receiver's `?` left the target unrecognised as one and the
            // write lowered to a READ, losing it in silence.
            Value::Call(d_nr, _)
                if self.data.def(*d_nr).name() == "OpGetRecord"
                    && matches!(f_type, Type::Optional(_)) =>
            {
                Some(f_type.base().clone())
            }
            // The same for a VECTOR element place and for a field reached through one: the `?`
            // an untrusted index puts on the READ (`@FR-N-Domain`, @C80 — an overrun reads null)
            // says nothing about the SLOT, whose type is what the collection or the record
            // declares.  Carried into the place it made the target `τ?`, so `@FR-N-Store` was
            // never asked: `v[i] = x as integer?` stored the null with no warning, and a narrow
            // `v[i] = 300 as u8?` stored the default `0` where `v[0] = …` is refused — the
            // check hung on how the index was SPELLED.
            _ if matches!(f_type, Type::Optional(_))
                && self.element_slot_is_non_null(to, parent_tp) =>
            {
                Some(f_type.base().clone())
            }
            _ => None,
        }
    }

    /// Apply the operator `op` to an already-parsed LHS and parse the RHS, then rewrite
    /// `code` into the assignment IR.  Returns `Type::Void`.
    // threads LHS context (to, f_type, parent_tp, var_nr) alongside op and &mut self
    #[allow(clippy::too_many_arguments)]
    /// Every assignment form routes through here; the body is
    /// [`Self::parse_assign_op_inner`], and this wraps it with the linked-group
    /// maintenance a whole-vector field write skips (see
    /// [`Self::group_reindex_after_vector_write`]).
    /// Is the place `to` a slot declared NON-null, reached through a vector element?  Two
    /// shapes: the element itself (`parent` is the vector, its content says whether the slot
    /// is `τ` or `τ?`), and a field of an element (`parent` is the element record, `S?` because
    /// the element READ may be absent; the field's own declaration answers, found by the
    /// offset the getter reads).  Anything else answers `false` and keeps its type.
    fn element_slot_is_non_null(&self, to: &Value, parent: &Type) -> bool {
        // The parent's SHAPE: a `&vector<τ>` parameter's place is the vector it points at,
        // and the `?` an element read puts on a record parent is the read's, not the slot's.
        let shape = parent.peel_link();
        match shape {
            Type::Vector(elem, _) => !matches!(elem.as_ref(), Type::Optional(_)),
            Type::Reference(d_nr, _) => {
                let Value::Call(get, args) = to.unspan() else {
                    return false;
                };
                let (true, Some(Value::Int(off))) = (
                    self.data.def(*get).name().starts_with("OpGet"),
                    args.get(1).map(Value::unspan),
                ) else {
                    return false;
                };
                let known = self.data.def(*d_nr).known_type;
                if known == u16::MAX {
                    return false;
                }
                let attrs = self.data.def(*d_nr).attributes();
                attrs.iter().enumerate().any(|(a, attr)| {
                    !attr.hidden
                        && i32::from(self.database.position(known, &attr.name)) == *off
                        && !self.data.attr_nullable(*d_nr, a)
                        && !matches!(self.data.attr_type(*d_nr, a), Type::Optional(_))
                })
            }
            _ => false,
        }
    }

    /// The tuple a `&(…)` link `to` names, as the type a whole write's right-hand side is
    /// parsed against: its members for a stack-backed link, the `__tuple<…>` record's member
    /// types for a record-backed one.  `None` for any other target, and for the link BIND
    /// `q = &t`, which makes the link rather than writing through it.
    fn ref_tuple_expected(&self, op: &str, to: &Value) -> Option<Type> {
        if op != "=" || self.amp_pending {
            return None;
        }
        let Value::Var(p) = to.unspan() else {
            return None;
        };
        if !self.vars.exists(*p) {
            return None;
        }
        let Type::RefVar(inner) = self.vars.tp(*p).base() else {
            return None;
        };
        match inner.base() {
            Type::Tuple(_) => Some(inner.base().clone()),
            Type::Reference(d, _) if self.data.def(*d).name().starts_with("__tuple<") => {
                Some(Type::Tuple(
                    self.data
                        .def(*d)
                        .attributes
                        .iter()
                        .map(|a| a.typedef.clone())
                        .collect(),
                ))
            }
            _ => None,
        }
    }

    /// The out-of-line field a `&` bind's place names: `OpRefFromChildRec(OpGetField(…))`,
    /// with the field's known type (0 in pass 1, before the layout exists).
    fn child_rec_place(&self, place: &Value) -> Option<(Value, i32)> {
        let Value::Call(d, args) = place.unspan() else {
            return None;
        };
        if self.data.def(*d).name() != "OpRefFromChildRec" {
            return None;
        }
        let field = args.first()?;
        // @FR-B-RefType-Return — a call that hands back an out-of-line field's link word, by
        // name or through a function value (`Parser::link_slot_call`).
        if let Some(kt) = self.link_slot_call(field) {
            return Some((field.clone(), kt));
        }
        let Value::Call(g, gargs) = field.unspan() else {
            return None;
        };
        let gdef = self.data.def(*g);
        if gdef.name() != "OpGetField" {
            return None;
        }
        match gargs.get(2).map(Value::unspan) {
            Some(Value::Int(kt)) => Some((field.clone(), *kt)),
            _ => None,
        }
    }

    /// P3-D8 — `slot.f` read off an OPEN instance in a generic template (`Parser::TV_FIELD`),
    /// wrapped as the field address its instances lower (`Parser::TV_SLOT_FIELD`).
    fn open_slot_field(place: &Value) -> Option<Value> {
        let Value::Block(bl) = place.unspan() else {
            return None;
        };
        (bl.name == Self::TV_FIELD).then(|| {
            v_block(
                vec![place.unspan().clone()],
                bl.result.clone(),
                Self::TV_SLOT_FIELD,
            )
        })
    }

    /// Pass 1 — what each `&` link is bound to and whether it is written whole
    /// ([`Parser::slot_links`]).
    fn note_slot_link(&mut self, op: &str, to: &Value, rhs: &Value) {
        if !self.first_pass || op != "=" {
            return;
        }
        let Value::Var(v) = to.unspan() else {
            return;
        };
        // A `&` PARAMETER keeps its own path: it holds its caller's place from the first line,
        // so a slot set only at a re-point would leave a whole write before it with no field.
        if !self.vars.exists(*v) || self.vars.is_argument(*v) {
            return;
        }
        if !self.amp_pending {
            self.slot_links
                .whole_write(self.context, *v, self.vars.name(*v));
            return;
        }
        // C18 step 3 — a local that may live in a head node: its facts wait for that decision.
        if let Value::Var(src) = rhs.unspan()
            && self.head_candidate(*src)
        {
            self.slot_links.note(self.context, *v, self.vars.name(*v));
            let link = self.vars.name(*v).to_string();
            self.head_links.push((self.context, link, *src));
            if matches!(self.vars.tp(*v).base(), Type::Unknown(0))
                && matches!(self.vars.tp(*src).base(), Type::Unknown(0))
            {
                self.late_link_binds.push((self.context, *v, *src));
            }
            return;
        }
        // `(F-Order)` — a field read off a node type declared below is judged once it is known.
        if self.defer_unresolved_bind(*v, rhs) {
            return;
        }
        let field = self.child_rec_place(rhs).is_some()
            || self.tagged_element_place(rhs)
            || matches!(rhs.unspan(), Value::Call(d, _)
            if (*d as usize) < self.data.definitions.len()
                && self.data.def(*d).returned_ref
                && !self.data.def(*d).attributes.iter().any(|a| !a.hidden && matches!(a.typedef.base(), Type::RefVar(_)))
                && self.data.def(*d).returned().is_optional()
                && matches!(
                    self.data.def(*d).returned().base(),
                    Type::Reference(_, _) | Type::Enum(_, true, _)
                ));
        let inline = !field && !matches!(rhs.unspan(), Value::Var(_));
        let facts = self.slot_links.note(self.context, *v, self.vars.name(*v));
        if field {
            facts.field = true;
        } else {
            facts.other = true;
            facts.inline |= inline;
        }
    }

    /// `@C182` — is `place` an element of a `vector<τ?>` for a struct `τ` on a size cycle?  The
    /// element is a tagged `__nullable<τ>` record held in line, which a link names as it names a
    /// place return's: a re-point from it into a child is a step from field to field.
    fn tagged_element_place(&self, place: &Value) -> bool {
        let Value::Call(d, args) = place.unspan() else {
            return false;
        };
        if self.data.def(*d).name() != "OpGetVector" {
            return false;
        }
        let Some(Value::Var(vec)) = args.first().map(Value::unspan) else {
            return false;
        };
        let Type::Vector(elm, _) = self.vars.tp(*vec).base() else {
            return false;
        };
        let (inner, nullable) = elm.peel_optional();
        let d = match inner.base() {
            Type::Reference(t, _) => *t,
            Type::Enum(t, true, _) => self.data.nullable_payload_struct(*t).unwrap_or(u32::MAX),
            _ => return false,
        };
        (nullable || matches!(inner.base(), Type::Enum(..)))
            && d != u32::MAX
            && self.data.def_type(d) == DefType::Struct
            && self.data.on_size_cycle(d)
    }

    /// `@FR-B-Ref-Write` — a `&` bind of `var` to an out-of-line field: the link
    /// keeps the FIELD in a slot local, set before the bind's statement, and views the record
    /// the field holds through it.  Only for a link bound to such fields alone and written
    /// whole somewhere, or handed to a `&` parameter of a type held out of line: a whole write
    /// then has a field to land in ([`Self::slot_link_whole_write`],
    /// `Self::slot_cell_argument`, @PLN219).
    fn bind_slot_link(&mut self, var: u16, code: &mut Value, view: &Type) {
        if self.first_pass || var == u16::MAX {
            return;
        }
        let Some(facts) = self.slot_links.get(self.context, self.vars.name(var)) else {
            return;
        };
        if !facts.field || facts.other || !(facts.whole || facts.passed) {
            return;
        }
        let Some((field, kt)) = self.child_rec_place(code) else {
            return;
        };
        if kt == 0 {
            return;
        }
        let slot = if let Some((slot, _)) = self.slot_vars.get(&(self.context, var)) {
            *slot
        } else {
            let name = format!("slot_{}", self.vars.name(var));
            let slot = self.create_unique(&name, view);
            self.vars.set_type(slot, view.clone());
            self.vars.set_skip_free(slot);
            self.slot_vars.insert((self.context, var), (slot, kt));
            slot
        };
        self.vars.defined(slot);
        self.pending_link_slot.push(v_set(slot, field));
        *code = self.cl("OpRefFromChildRec", &[Value::Var(slot)]);
    }

    /// The link a slot-link or slot-parameter write names: a local that keeps an out-of-line
    /// field ([`Parser::slot_vars`]) or a `&` parameter of a type held out of line, with the
    /// definition of the node it names.
    pub(super) fn slot_link_node(&self, v: u16) -> Option<u32> {
        if v == u16::MAX || !self.vars.exists(v) {
            return None;
        }
        if self.vars.is_argument(v) {
            return self.data.slot_link_def(self.vars.tp(v));
        }
        self.slot_vars.get(&(self.context, v))?;
        let d = self.data.type_def_nr(self.vars.tp(v).base());
        // A link to a field holding a tagged `__nullable<S>` record (`@C182`) names an `S` node.
        let d = self.data.nullable_payload_struct(d).unwrap_or(d);
        (d != u32::MAX).then_some(d)
    }

    /// Record `cur.g = null` for the `walk-or-write` warning: the field `g` of the node `cur`
    /// names holds nothing a later whole write of `cur` could drop.
    pub(crate) fn note_slot_nulled(&mut self, field: &Value) {
        if self.first_pass {
            return;
        }
        let Value::Call(g, args) = field.unspan() else {
            return;
        };
        if self.data.def(*g).name() != "OpGetField" {
            return;
        }
        let (Some(base), Some(Value::Int(pos))) = (args.first(), args.get(1).map(Value::unspan))
        else {
            return;
        };
        let Some(v) = self.link_root(base) else {
            return;
        };
        if self.slot_link_node(v).is_some() {
            self.slot_nulled
                .entry((self.context, v))
                .or_default()
                .push(*pos);
        }
    }

    /// The out-of-line field of node `d` at `pos` a `walk-or-write` write names, and the other
    /// out-of-line fields it would drop — every one not written null since the link's last
    /// write.  `None` when nothing is dropped.
    fn dropped_siblings(&self, d: u32, pos: i32, nulled: &[i32]) -> Option<(String, Vec<String>)> {
        let kt = self.data.def(d).known_type();
        let mut written = String::new();
        let mut dropped: Vec<String> = Vec::new();
        for a in 0..self.data.attributes(d) {
            if !self.data.field_is_out_of_line(d, a) {
                continue;
            }
            let name = self.data.attr_name(d, a);
            let at = i32::from(self.database.position(kt, &name));
            if at == pos {
                written = name;
            } else if !nulled.contains(&at) {
                dropped.push(name);
            }
        }
        (!dropped.is_empty() && !written.is_empty()).then_some((written, dropped))
    }

    /// The local a field read's host names: itself, or — for a link to a field that holds a
    /// tagged `__nullable<S>` record (`@C182`) — the link read through its tag.
    pub(super) fn link_root(&self, base: &Value) -> Option<u16> {
        match base.unspan() {
            Value::Var(b) => Some(*b),
            Value::If(c, t, e) => {
                let payload = crate::data::tag_read_payload(&self.data, c, t, e)?;
                let Value::Call(_, pa) = payload.unspan() else {
                    return None;
                };
                match pa.first()?.unspan() {
                    Value::Var(b) => Some(*b),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// @PLN219 `walk-or-write` — inside a loop, a whole write `cur = cur.f` through a field link
    /// or a slot parameter that drops a sibling subtree not known to be null: the author meant
    /// the step `cur = &cur.f`, which Rust's types would have told apart.  "Inside a loop" is a
    /// loop the link was bound OUTSIDE of, so the link is carried from one iteration to the
    /// next; a write anywhere else is the unlink it reads as (`remove_key`, `take_min`, also
    /// when that shape stands inside an outer loop that binds the link afresh); a node with no other
    /// out-of-line field (a list) drops nothing; `cur.g = null;` before the write says the
    /// drop is meant.  Every `=` to the link ends what was recorded for it.
    fn warn_walk_or_write(&mut self, op: &str, to: &Value, rhs: &Value) {
        // A read of a field that holds a tagged `__nullable<S>` record (`@C182`) arrives stashed
        // (`{ tmp = <field read>; <tag test of tmp> }`): the walk names the field the stash reads.
        let rhs = stashed_slot_read(rhs).unwrap_or(rhs);
        // `@C192` — `slot#remove` says the removal is meant.
        if self.first_pass || op != "=" || self.unlink_word {
            return;
        }
        let Value::Var(v) = to.unspan() else {
            return;
        };
        let v = *v;
        let nulled = self
            .slot_nulled
            .remove(&(self.context, v))
            .unwrap_or_default();
        let depth = self.vars.loop_depth();
        if self.amp_pending {
            // A fresh bind (`cur = &t.left`) starts the walk at this depth; a step
            // (`cur = &cur.left`) continues it.
            let step = self
                .out_of_line_place(rhs)
                .and_then(|(f, _)| match f.unspan() {
                    Value::Call(_, a) => a.first().map(|b| self.link_root(b) == Some(v)),
                    _ => None,
                })
                .unwrap_or(false);
            if !step {
                self.slot_bound_depth.insert((self.context, v), depth);
            }
            return;
        }
        // A parameter is bound at the function's entry.
        let bound = self
            .slot_bound_depth
            .get(&(self.context, v))
            .copied()
            .unwrap_or(0);
        if depth <= bound {
            return;
        }
        let Some(d) = self.slot_link_node(v) else {
            return;
        };
        let Some((field, _)) = self.out_of_line_place(rhs) else {
            return;
        };
        let Value::Call(_, gargs) = field.unspan() else {
            return;
        };
        let (Some(base), Some(Value::Int(pos))) = (gargs.first(), gargs.get(1).map(Value::unspan))
        else {
            return;
        };
        if self.link_root(base) != Some(v) {
            return;
        }
        let Some((written, dropped)) = self.dropped_siblings(d, *pos, &nulled) else {
            return;
        };
        let link = self.vars.name(v).to_string();
        let gone = dropped
            .iter()
            .map(|f| format!("`{link}.{f}`"))
            .collect::<Vec<_>>()
            .join(" and ");
        let clear = dropped
            .iter()
            .map(|f| format!("{link}.{f} = null;"))
            .collect::<Vec<_>>()
            .join(" ");
        diagnostic!(
            self.lexer,
            Level::Warning,
            code = "walk-or-write",
            "to step down, write `{link} = &{link}.{written}` — `{link} = {link}.{written}` writes \
             the field `{link}` names and drops {gone} with the node; to drop it on purpose, \
             write `{clear}` first"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("step with `{link} = &{link}.{written}`"),
            condition: Some("the loop walks down the tree".to_string()),
            edit: None,
            concept: "references `&T`",
            concept_ref: "@F21",
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("write `{clear}` before it"),
            condition: Some(format!("the node and {gone} are meant to go")),
            edit: None,
            concept: "references `&T`",
            concept_ref: "@F21",
        });
    }

    /// @PLN219 `@FR-B-Ref-Repoint`, `@FR-F-ParamRef` — `slot = &slot.f` on a `&S` PARAMETER
    /// whose `S` is held out of line re-points the parameter to the FIELD: the field's address
    /// goes into a cell of this frame ([`crate::keys::SLOT_FIELD_BIT`]) and the parameter points
    /// at the cell, so a later read sees the child and a whole write is the field write.
    /// Written as the write-through it was, the re-point rebound the caller's variable.
    ///
    /// `@FR-B-OutOfLine` — a local `&S` link to a whole variable that keeps its frame slot (a
    /// parameter, `cur = &l; cur = &cur.next`) is typed as such a parameter is and read through
    /// the same cell test, so it re-points the same way; a whole write through it has no one
    /// place to land and is refused ([`Self::slot_link_whole_write`]).
    fn repoint_slot_param(&mut self, var: u16, code: &mut Value) {
        if self.first_pass || var == u16::MAX || !self.vars.exists(var) {
            return;
        }
        if !self.vars.is_argument(var) && !matches!(self.vars.tp(var).base(), Type::RefVar(_)) {
            return;
        }
        let Some(d) = self.data.slot_link_def(self.vars.tp(var)) else {
            return;
        };
        let (field, kt) = if let Some(open) = Self::open_slot_field(code) {
            // P3-D8 — a template's child field of an open instance has no position yet: the
            // instance lowers the marker to the field the twin's tag takes.
            (open, -1)
        } else {
            let Some((field, kt)) = self.child_rec_place(code) else {
                return;
            };
            (field, kt)
        };
        if kt == 0 {
            return;
        }
        let cell = if let Some((cell, _)) = self.slot_vars.get(&(self.context, var)) {
            *cell
        } else {
            let name = format!("slot_{}", self.vars.name(var));
            let tp = Type::Reference(d, Deps::none());
            let cell = self.create_unique(&name, &tp);
            self.vars.set_type(cell, tp);
            self.vars.set_skip_free(cell);
            self.slot_vars.insert((self.context, var), (cell, kt));
            cell
        };
        self.vars.defined(cell);
        let tag = self.cl("OpSlotTag", &[field]);
        self.pending_link_slot.push(v_set(cell, tag));
        *code = self.cl("OpCreateStack", &[Value::Var(cell)]);
    }

    /// `@FR-B-Ref-Write` — a WHOLE write through a link to an out-of-line field
    /// (`cur = cur.right`, `cur = null`) writes the field the link names, then views what the
    /// field holds now.  Without the slot the write rebound the local and the field kept its
    /// record.  A link also bound to a whole variable has no one place for the write, and is
    /// refused rather than rebound.
    fn slot_link_whole_write(
        &mut self,
        op: &str,
        to: &Value,
        rhs: &Value,
        rhs_tp: &Type,
    ) -> Option<Value> {
        if self.first_pass || op != "=" || self.amp_pending {
            return None;
        }
        let Value::Var(v) = to.unspan() else {
            return None;
        };
        let v = *v;
        // A `&` parameter's cell is written through the parameter (`OpSetSlotRef`).
        if self.vars.is_argument(v) {
            return None;
        }
        // A local `&S` link to a whole variable keeps a cell only for its re-points into a field
        // (`Self::repoint_slot_param`): before one it names the variable, so a whole write has
        // no one place to land.
        let cell = if matches!(self.vars.tp(v).base(), Type::RefVar(_)) {
            None
        } else {
            self.slot_vars.get(&(self.context, v))
        };
        let Some(&(slot, kt)) = cell else {
            let facts = self
                .slot_links
                .get(self.context, self.vars.name(v))
                .unwrap_or_default();
            if facts.field && facts.other && facts.whole && facts.inline {
                // `@FR-B-OutOfLine` — a field of a holder stored in line is a place of the
                // holder's record, a child's field a slot of its own: no one kind of place.
                let name = self.vars.name(v).to_string();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "'{name}' is linked to a record stored in line at one `&` bind and to a \
                     field holding its record apart at another, so writing it whole has no \
                     one place to land — declare the first field nullable (`τ?`), which \
                     holds its record apart too, or keep the parent and write its field \
                     (`p.left = …`)"
                );
                // The refused write is lowered to nothing: lowered as a plain whole write it
                // is refused a second time, as the overwrite of the link's own place.
                return Some(Value::Null);
            } else if facts.field && facts.other && facts.whole && !self.head_link_refused(v) {
                let name = self.vars.name(v).to_string();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "'{name}' is linked to a variable at one `&` bind and to a field at another, \
                     so writing it whole has no one place to land — keep the parent and write \
                     its field (`p.left = …`), or link only fields"
                );
            }
            return None;
        };
        if !matches!(rhs_tp.base(), Type::Null | Type::Reference(..)) {
            return None;
        }
        let write = self.out_of_line_set(Value::Var(slot), kt, rhs);
        let read = self.cl("OpRefFromChildRec", &[Value::Var(slot)]);
        Some(Value::Insert(vec![write, v_set(v, read)]))
    }

    /// `p = (a, b)` where `p` is a `&(…)` link: `@FR-B-Ref-Uniform` makes a `&τ` written exactly
    /// as a `τ` is, so the whole value is written THROUGH the link — each element into the
    /// caller's tuple, as `p.0 = a; p.1 = b` writes it.  The right-hand side is
    /// evaluated into a temporary first, so `p = (p.1, p.0)` swaps.  Both representations
    /// `(T-Ref-Rep)` gives the link write the same way: a STACK-backed tuple through `TuplePut`,
    /// a `__tuple<…>` RECORD through its fields (`set_field`, what `p.i = v` lowers to there).
    /// `None` for every other assignment.
    fn ref_tuple_whole_write(
        &mut self,
        op: &str,
        to: &Value,
        rhs: &Value,
        rhs_tp: &Type,
    ) -> Option<Value> {
        if op != "=" {
            return None;
        }
        let Value::Var(p) = to.unspan() else {
            return None;
        };
        let p = *p;
        if !self.vars.exists(p) || !matches!(rhs_tp.base(), Type::Tuple(_)) {
            return None;
        }
        // The link BIND `q = &t` (the `&` below lowers it to `OpCreateStack(t)`) makes the
        // link; it does not write through one.
        if self.amp_pending {
            return None;
        }
        // A local linked to a stored tuple (`e = &v[0]`) is typed by the tuple's record itself.
        let declared = match self.vars.tp(p).base() {
            Type::RefVar(inner) => inner.base().clone(),
            linked if self.vars.is_amp_link(p) => linked.clone(),
            _ => return None,
        };
        let (record, members) = match &declared {
            Type::Tuple(elems) => (None, elems.clone()),
            Type::Reference(d, _) if self.data.def(*d).name().starts_with("__tuple<") => {
                (Some(*d), self.stored_tuple_elements(&declared))
            }
            _ => return None,
        };
        // The link's tuple keeps its type, so each member is converted to the declared one, as
        // in a declared local (`@FR-C-Tuple`), or the write is refused.
        let n = members.len();
        let want = Type::Tuple(members).without_deps();
        let mut value = rhs.clone();
        let given = matches!(rhs_tp.base(), Type::Tuple(m) if m.len() == n);
        if self.first_pass && !given {
            return Some(Value::Null);
        }
        if !self.first_pass {
            if !given || self.tuple_misfit(&declared, rhs_tp) {
                self.vars
                    .reject_retype(p, rhs_tp, &self.data, &mut self.lexer);
                return Some(Value::Null);
            }
            self.narrow_store_checks(&mut value, &want, rhs_tp);
            if record.is_none() || self.changes_representation(rhs_tp, &want) {
                self.convert(&mut value, rhs_tp, &want);
            }
        }
        // RECORD-backed: the right-hand side is built as a record of the link's OWN
        // `__tuple<…>` type — the builder a record-backed tuple local's `t = (…)` uses, which
        // converts each member into the member type (a list literal into a `hash` member) and
        // gives every heap member storage of its own, so `p = (p.1, p.0)` reads nothing this
        // write clears — and then copied over the linked record whole, which replaces what
        // each member held.  Written member by member instead, `set_field` (a FRESH record's
        // initialiser) appended to a live vector member (`["old"]` became `["old", "new"]`)
        // and filled a `hash` member with nothing.
        if let Some(d) = record {
            let rec = Type::Reference(d, Deps::none());
            let w = self.vars.work_refs(&rec, &mut self.lexer);
            let kt = self.data.def(d).known_type();
            let mut built = value;
            self.rewrite_tail_tuple_with_work_ref(d, kt, w, &mut built);
            let copy = self.copy_ref(&Value::Var(p), &Value::Var(w), &rec);
            return Some(v_block(vec![built, copy], Type::Void, "ref_tuple_write"));
        }
        let tmp = self.create_unique("wtuple", &want);
        let mut steps = vec![v_set(tmp, value)];
        for i in 0..n {
            steps.push(Value::TuplePut(
                p,
                i as u16,
                Box::new(Value::TupleGet(tmp, i as u16)),
            ));
        }
        Some(v_block(steps, Type::Void, "ref_tuple_write"))
    }

    /// The variable an `=` names as its whole target, or `u16::MAX`.
    ///
    /// loft#1816 — the TARGET of `x = …` is written, not read.  `parse_var` counted its
    /// mention as a use, and only the scalar route (`towards_set`) took that back, so on
    /// every other route — a struct literal built in place, a vector, a call into a buffer —
    /// a reassignment read as a read of its own target: `dead-assignment` and `never-read`
    /// were blind to every heap local and heap parameter.  The LINTS take it back here, for
    /// every route, as a target mention (`Function::reads`).  `uses` itself is left as each
    /// route has it: code generation reads it (a single-use local's store MOVES), and a
    /// reassignment after such a move must still count against it.
    ///
    /// A LINK is the exception: `c = a` on a `&` local or parameter writes THROUGH it, which
    /// reads the binding — it is the one use the link exists for.
    fn assign_target(&self, to: &Value, op: &str, var_nr: u16) -> u16 {
        match to.unspan() {
            Value::Var(v)
                if op == "="
                    && *v == var_nr
                    && self.vars.exists(var_nr)
                    && !self.assign_writes_through(var_nr) =>
            {
                var_nr
            }
            _ => u16::MAX,
        }
    }

    /// After an `=` to `target`: take its mention back for the lints when the route left it
    /// counted (`untaken`), then ask whether the previous write was read — after the RHS is
    /// parsed, so its reads are counted, and here rather than inside one route, so the routes
    /// that return early are tracked too.
    fn assign_target_written(&mut self, target: u16, untaken: bool) {
        if target == u16::MAX {
            return;
        }
        if untaken {
            self.vars.add_target_mention(target);
            // loft#1837 — a returned `text` parameter's shadow is the return buffer, typed
            // `&text`, and `parse_assign_inner` counts a `&` left side once more (a link's
            // write reads its binding).  That `&` is the buffer's, not the author's: the
            // statement wrote the parameter and read nothing, so take that use back too.
            if matches!(self.vars.tp(target).base(), Type::RefVar(_))
                && !matches!(self.vars.declared_type(target).base(), Type::RefVar(_))
            {
                self.vars.add_target_mention(target);
            }
        }
        // `@FR-H-Drop` — a value whose type runs an `OpDrop` hook is read by that hook when the
        // next write displaces it or its scope ends, so no write to it is dead: deleting
        // `p = w.pass(c)` would delete the pass the hook ends.
        if !self.first_pass
            && self.vars.exists(target)
            && !self
                .data
                .type_owns_droppable_anywhere(&self.vars.tp(target).clone())
        {
            self.vars.track_write(target, &mut self.lexer);
        }
    }

    /// Does `x = …` on `v` write THROUGH a link rather than rebind `v` (`@FR-B-Ref-Write`)?  A
    /// `&` parameter or annotated `&` local is a `RefVar`; a collection local linked by `c = &h`
    /// carries the container-link mark (a keyed one is never in `amp_vector_locals`, and was
    /// reported as a dead store — loft#1836); a vector link and its source are registered in
    /// `amp_vector_locals`; a link to a text field or element is a store text link.
    fn assign_writes_through(&self, v: u16) -> bool {
        // Through `base()` (`@FR-N-Shape`): a link to a `vector<T>?` is a link all the same.
        let tp = self.vars.tp(v).base();
        // The DECLARED type for the `&`: a returned `text` parameter's shadow is the return
        // buffer, typed `&text`, and that `&` is the buffer's, not the author's (loft#1837).
        matches!(self.vars.declared_type(v).base(), Type::RefVar(_))
            || self.vars.is_store_text_link(v)
            || self.vars.is_amp_container_link(v)
            // A link to an out-of-line field writes the field (`@FR-B-Ref-Write`).
            || self.slot_vars.contains_key(&(self.context, v))
            || (matches!(tp, Type::Vector(..)) && {
                // A scan rather than a keyed lookup: the key is an owned `String`, and building
                // one per assignment is an allocation the front end does not otherwise make.
                let name = self.vars.name(v);
                self.amp_vector_locals
                    .iter()
                    .any(|(c, n)| *c == self.context && n == name)
            })
    }

    /// `@FR-B-Ref-StoredRef` / `@FR-B-Ref-Reshape` — a `&` reached a record place
    /// that is not a stored reference: a plain record field, an element, a tuple member.  Such
    /// a place holds the record itself, so a link has nothing to bind there, and loft refuses
    /// it rather than copying in its place.  The struct literal and the assignment both ask
    /// this, so the two spellings of one field write answer alike.
    /// Is this place a stored reference — a `reference<τ>` field, read as the whole DbRef it
    /// holds (`OpGetDbRef`, `(L-Ref)`)?  An inline record field reads as `OpGetField`, an
    /// element as `OpGetVector`; neither holds a pointer, so neither can take a link.  The
    /// FALLBACK is `false`: a place this does not recognise is treated as holding its record,
    /// and a `&` into it is refused rather than stored — the conservative answer, since a
    /// refusal names its cure and a stored stack address names nothing.
    ///
    /// A closure's shared capture is read with the same op from the lambda's `__closure`
    /// record, and it is the variable, not a link: `x = A { … }` inside the closure rebinds
    /// the captured enum (`@FR-L-CapHeap`) rather than repointing a `reference<E>`.
    pub(crate) fn is_stored_ref_read(&self, place: &Value) -> bool {
        matches!(place.unspan(), Value::Call(d, a) if self.data.def(*d).name() == "OpGetDbRef"
            && !(self.closure_param != u16::MAX
                && matches!(a.first().map(Value::unspan), Some(Value::Var(r)) if *r == self.closure_param)))
    }

    pub(crate) fn refuse_link_into_record_place(&mut self, at: &crate::lexer::Position) {
        diagnostic_at!(
            self.lexer,
            at,
            Level::Error,
            "`&` has nothing to bind here: this place holds the record itself, not a link to \
             one — assign the record (a copy), or declare the field `reference<T>` to hold a \
             link"
        );
    }

    #[allow(clippy::too_many_arguments)] // the inner fn's parameter list, forwarded
    pub(crate) fn parse_assign_op(
        &mut self,
        code: &mut Value,
        op: &str,
        f_type: &Type,
        to: &Value,
        parent_tp: Type,
        var_nr: u16,
        skip_validate: bool,
    ) -> Type {
        let divided = (matches!(op, "/=" | "%=") && Self::is_number(f_type)).then(|| {
            let place = std::mem::take(&mut self.divided_place);
            ((!place.is_empty()).then_some(place), *self.lexer.peek_pos())
        });
        let right_at = *self.lexer.peek_pos();
        let mut place = to.clone();
        let before = self.value_before_place(op, f_type, &parent_tp, &mut place, &right_at);
        let made_before = before.as_ref().map(|(name, steps)| (steps.len(), *name));
        let to = &place;
        let tp = self.parse_assign_op_body(code, op, f_type, to, parent_tp, var_nr, skip_validate);
        if let Some((place, right_start)) = divided {
            self.refuse_defaulted_divisor(op, place, &right_start, true);
        }
        // `@FR-L-CapWrite` — a literal built in place leaves the body early; a record's cell
        // still comes into existence with its first bind.
        if !self.first_pass && self.stack_kind_cell_base(to).is_some() {
            *code = self.maybe_prepend_cell_alloc(std::mem::replace(code, Value::Null), to);
        }
        self.steps_before = made_before;
        if let Some((_, mut steps)) = before {
            steps.push(std::mem::replace(code, Value::Null));
            *code = Value::Insert(steps);
        }
        self.refuse_chained_assignment(op);
        tp
    }

    /// `@FR-E-Asgn` — an assignment answers no value, so it is never the right side of another:
    /// `x = y = 5` reads `x = y` and then meets a second `=`.  Said once, at that operator, with
    /// the cure; the rest of the line is read so the statement ends where it does.  Without it
    /// the line was refused as "Expect token ;", which names a token and not the reason.
    fn refuse_chained_assignment(&mut self, op: &str) {
        let Some(next) = ["=", "+=", "-=", "*=", "/=", "%="]
            .into_iter()
            .find(|t| self.lexer.peek_token(t))
        else {
            return;
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            "An assignment answers no value, so `{op}` cannot be followed by `{next}`: \
             write each assignment as its own statement"
        );
        self.lexer.has_token(next);
        let mut rest = Value::Null;
        self.expression(&mut rest);
    }

    #[allow(clippy::too_many_arguments)] // the inner fn's parameter list, forwarded
    #[expect(
        clippy::too_many_lines,
        reason = "the assignment's bracketing steps around its inner parse, one per concern"
    )]
    fn parse_assign_op_body(
        &mut self,
        code: &mut Value,
        op: &str,
        f_type: &Type,
        to: &Value,
        parent_tp: Type,
        var_nr: u16,
        skip_validate: bool,
    ) -> Type {
        // `@FR-B-Ref-StoredRef` — a stored `reference<E>` field is WRITTEN as the field it is:
        // its read answers `E` for a struct-enum (`Data::stored_ref_read`, `@FR-E-Eq`), but the
        // assignment's target is the pointer, so it is typed as the field's `Reference(E)`
        // again.  Typed by the read, `h.s = c` and `h.s = &c` copied `c` into whatever the field
        // pointed at — a null field stored nothing — instead of repointing it, and `h.s = &c`
        // was refused as a bare `&`.
        let place_tp = if self.is_stored_ref_read(to) {
            self.data.stored_ref_place(f_type.clone())
        } else {
            f_type.clone()
        };
        let f_type = &place_tp;
        // `x = ;` and `x += ;` — an assignment with no value.  The right side parsed as
        // nothing, so `x = ;` silently bound null and `x += ;` compiled to a program whose
        // later output vanished: the compiler accepted what no grammar of loft allows.
        if self.preset_rhs.is_none() && self.operand_absent() {
            diagnostic!(self.lexer, Level::Error, "Expected a value after `{op}`");
            // A stray `?` (`k = ? 4`) is read past, and a binary operator (`k = or true`)
            // parses on with its left side absent, so the line is refused once (loft#2543);
            // only a closer ends the value here.
            if !self.lexer.has_token("?") && self.peek_binary_operator().is_none() {
                *code = Value::Null;
                return Type::Void;
            }
        }
        let declared_face = self.declared_face(to, f_type, &parent_tp);
        let f_type = declared_face.as_ref().unwrap_or(f_type);
        let group_parent = parent_tp.clone();
        let group_to = to.clone();
        let target = self.assign_target(to, op, var_nr);
        // Only a mention that was COUNTED can be taken back.
        let counted = target != u16::MAX && self.vars.reads(target) > 0;
        let outer_target = std::mem::replace(&mut self.assign_target_discounted, target);
        let outer_taken = std::mem::replace(&mut self.assign_target_taken, false);
        // @PLN187 — the place's abstract alias (its read settled it) against the value's.
        let place_fact = std::mem::take(&mut self.operand_fact);
        let outer_snapshot = self.tuple_self_snapshot.take();
        self.last_forward_call = None;
        self.last_forward_value = None;
        self.assign_rhs_link = false;
        let unresolved_mark = self.pass1_unresolved;
        self.open_assign(to, op);
        let rhs_at = *self.lexer.peek_pos();
        let tp = self.parse_assign_op_inner(code, op, f_type, to, parent_tp, var_nr, skip_validate);
        self.close_assign(code, op, &rhs_at);
        if op == "="
            && let Value::Var(dst) = to.unspan()
        {
            self.note_unresolved_bind(*dst, unresolved_mark);
        }
        // `@FR-B-Ref-Write` — a `&` RECORD link (`l = &h.a`) is written through by every value
        // not spelled with a `&` (`towards_set`), and that write reads the binding.  Only the
        // parsed value says which it was, so it is asked here, after the parse, and the earlier
        // bind is neither taken back nor reported as dead.
        let target = if target != u16::MAX && self.vars.is_amp_link(target) && !self.assign_rhs_link
        {
            u16::MAX
        } else {
            target
        };
        let counted = counted && target != u16::MAX;
        self.fix_place_before_value(code, to);
        self.prefix_tuple_snapshot(code, outer_snapshot);
        if let Some(held) = self.held_record.take() {
            let bind = std::mem::replace(code, Value::Null);
            *code = Value::Insert(vec![held, bind]);
        }
        let value_fact = std::mem::take(&mut self.operand_fact);
        self.check_assignment(op, to, &place_fact, &value_fact);
        let taken = std::mem::replace(&mut self.assign_target_taken, outer_taken);
        self.assign_target_discounted = outer_target;
        // `x = x` is the identity (#330): the statement is erased and writes nothing, so it is
        // neither a write to track nor a target mention to take back.
        if !matches!(code, Value::Insert(items) if items.is_empty()) {
            self.assign_target_written(target, counted && !taken);
        }
        // loft#1540 — a whole-variable bind that VIEWS a value-const value makes the variable
        // read-only too (`mark_const_view`).
        if op == "="
            && let Value::Var(dst) = to.unspan()
            && let Some(rhs) = bound_rhs(code, *dst)
        {
            let (dst, rhs) = (*dst, rhs.clone());
            self.mark_const_view(dst, &rhs, false);
        }
        if self.first_pass && op == "=" {
            let rhs = match to.unspan() {
                Value::Var(dst) => bound_rhs(code, *dst),
                _ => None,
            };
            self.note_forward_bind(to, rhs);
        }
        self.note_late_call_join(op, to);
        self.group_reindex_after_vector_write(code, &group_to, &group_parent);
        // @C118 — `r = null` on a vector LOCAL is a whole-value write of the ABSENT
        // collection, so it takes the whole-value route `r = []` takes — a fresh backing —
        // marked ABSENT, instead of the value-level null `convert` gives a null in flight.
        // `vector::is_absent_collection` states why: a collection local is addressed AT its
        // slot, so the value-level null "can never appear there", and one that did left the
        // next append nowhere to land — `r = [x]; r = null; r += [y]` answered 0, directly,
        // through a capture and through a `&` parameter.  A first bind keeps the sentinel: a
        // local that starts null is given its slot where one is first needed.
        //
        // A `&`-LINKED vector local shares its slot with its partner (`amp_vector_locals`), so
        // there the null is written INTO the shared slot, as `s.items = null` writes a field's:
        // emptied and marked ABSENT in place.  A fresh backing would re-point one name and
        // leave the other holding the old list (@FR-B-Ref-Alias).
        //
        // A KEYED local's store IS its collection, and a `&` link shares that store, so every
        // keyed local takes the in-place route: a sentinel re-pointed only one name, and the
        // store it let go of was released by nobody.
        if op == "="
            && let Value::Var(r) = *to.unspan()
            && let Some(linked) = self.nulls_a_backed_collection_local(code, r)
        {
            #[allow(clippy::cast_possible_wrap)]
            let absent = crate::keys::DbRef::ABSENT_REC as i32;
            let slot = match self.vars.tp(r).base() {
                Type::RefVar(inner) => inner.as_ref().clone(),
                _ => self.vars.tp(r).clone(),
            };
            if crate::parser::vectors::is_keyed(&slot) {
                let kt = slot;
                if let Some(kt) = self.keyed_known_type(&kt) {
                    let clear =
                        self.cl("OpClearKeyed", &[Value::Var(r), Value::Int(i32::from(kt))]);
                    let mark = self.cl(
                        "OpSetInt4",
                        &[Value::Var(r), Value::Int(0), Value::Int(absent)],
                    );
                    let test = self.cl("OpRefIsNull", &[Value::Var(r)]);
                    *code = crate::data::v_if(test, Value::Null, Value::Insert(vec![clear, mark]));
                }
            } else if linked {
                let clear = self.cl("OpClearVector", &[Value::Var(r)]);
                let mark = self.cl(
                    "OpSetInt4",
                    &[Value::Var(r), Value::Int(0), Value::Int(absent)],
                );
                let test = self.cl("OpRefIsNull", &[Value::Var(r)]);
                *code = crate::data::v_if(test, Value::Null, Value::Insert(vec![clear, mark]));
            } else {
                let elm = match self.vars.tp(r).base() {
                    Type::Vector(elm, _) => (**elm).clone(),
                    _ => unreachable!("checked by nulls_a_backed_collection_local"),
                };
                let ls = self.vector_db_init(&elm, r, absent, false);
                if !ls.is_empty() {
                    *code = Value::Insert(ls);
                }
            }
        }
        // @C118 — the slot `parse_assign_op_inner` built for a `&` bind's source goes before
        // the bind's statement: the bind reads its source as a plain variable.
        let bind_slot = std::mem::take(&mut self.pending_link_slot);
        if !bind_slot.is_empty() {
            let mut ls = bind_slot;
            ls.push(std::mem::replace(code, Value::Null));
            *code = Value::Insert(ls);
        }
        tp
    }

    /// Is `code` the bind `r = null` of a nullable COLLECTION local, or of a `&` link or
    /// parameter that names one, and not this variable's first bind — the shape the @C118
    /// rewrite above replaces?  `Some(true)` when `r` shares its slot with another name (a
    /// `&`-linked vector, a `&` link), `Some(false)` otherwise, `None` when the shape does not
    /// apply.
    fn nulls_a_backed_collection_local(&self, code: &Value, r: u16) -> Option<bool> {
        if self.first_pass || r == u16::MAX {
            return None;
        }
        // `@FR-B-Ref-Uniform` — a `&` parameter or link names its caller's slot, so the null is
        // written into that slot; the sentinel re-pointed the caller's name, whose store was
        // then released twice, and a field handed over kept its old list.
        // `LOFT_NO_LINK_NULL_IN_PLACE=1` writes the sentinel, as before.
        let through_link = matches!(self.vars.tp(r).base(), Type::RefVar(_));
        if through_link
            && crate::env_once!(std::env::var_os("LOFT_NO_LINK_NULL_IN_PLACE").is_some())
        {
            return None;
        }
        let slot = match self.vars.tp(r).base() {
            Type::RefVar(inner) => inner.as_ref(),
            _ => self.vars.tp(r),
        };
        if (self.vars.is_argument(r) && !through_link)
            || !matches!(slot, Type::Optional(_))
            || !crate::parser::vectors::is_collection(slot)
        {
            return None;
        }
        if !matches!(code.unspan(), Value::Set(s, rhs) if *s == r
            && matches!(rhs.unspan(), Value::Call(d, a)
                if a.is_empty() && self.data.def(*d).name() == "OpNullRefSentinel"))
        {
            return None;
        }
        let name = self.vars.name(r);
        if self.first_bind_targets.last().map(String::as_str) == Some(name) {
            return None;
        }
        Some(
            through_link
                || self
                    .amp_vector_locals
                    .contains(&(self.context, name.to_string())),
        )
    }

    /// Pass 1: an inferred local bound from a call whose return type is not known yet — a
    /// callee declared further down — is recorded for [`Self::widen_late_call_joins`].
    fn note_late_call_join(&mut self, op: &str, to: &Value) {
        if !self.first_pass
            || op != "="
            || crate::env_once!(std::env::var_os("LOFT_NO_LATE_CALL_JOIN").is_some())
        {
            return;
        }
        let Value::Var(v) = to.unspan() else {
            return;
        };
        if self.vars.is_declared(*v) || self.vars.is_argument(*v) {
            return;
        }
        // `@FR-B-Scope` — a bind after the name's block ended starts a new binding, which pass
        // 2 gives a variable of its own once it knows the type (`rebind_after_block`).
        // Joined here, the ENDED binding's variable was widened between the passes: pass 2
        // then met a `τ?` variable and a `τ?` value, saw no difference to split on, and the
        // ended block's own non-null bind read as nullable.
        if self.late_join_ended.take() == Some(*v) {
            self.last_forward_call = None;
            return;
        }
        if let Some(callee) = self.last_forward_call.take() {
            self.late_call_joins
                .push((self.context, *v, callee, self.lexer.at().0));
        }
    }

    /// Record that this lambda rebinds a captured name whole-value.
    ///
    /// Only the FACT is recorded here; whether it is legal depends on what the name is
    /// bound to in the enclosing scope, which this frame cannot see — the lambda's own
    /// variable table holds a placeholder. `reject_rebound_heap_parameter_captures` asks
    /// that question at the lambda's exit.
    fn note_captured_rebind(&mut self, var_nr: u16, op: &str) {
        if op != "=" || var_nr == u16::MAX || self.captured_names.is_empty() {
            return;
        }
        let name = self.vars.name(var_nr).to_string();
        if !self.captured_names.iter().any(|(n, _)| *n == name) {
            return;
        }
        let noted = self.rebound_captures.entry(self.context).or_default();
        if !noted.contains(&name) {
            noted.push(name);
        }
    }

    /// Does a slot of type `slot` take a value whose non-null base is `base` — the same
    /// type, or (`@FR-C-Var`) a VARIANT of the slot's enum?  The question `@FR-N-Store` asks
    /// before it reports a nullable write: a `Circle?` stored into a `Shape` slot is the same
    /// breach as a `Shape?` is, and reading only equality left it unreported.
    fn slot_takes_base(&self, slot: &Type, base: &Type) -> bool {
        slot.is_equal(base)
            || matches!(
                (self.variant_parent_enum(base), slot.base()),
                (Some(Type::Enum(v, _, _)), Type::Enum(e, _, _)) if v == *e
            )
    }

    /// `@FR-L-CapRebind` — the mint a keyed whole-value rebind of local `v` owes:
    /// `if <a closure record built over v still holds v's store> { fresh store for v }`.
    ///
    /// `(L-CapRebind)`: a rebind is not a mutation-through, so a record keeps the store it was
    /// built with.  A keyed rebind otherwise clears and refills the local's store IN PLACE
    /// (`gen_keyed_null(first = false)` keeps `store_nr`), which the record reads too: it
    /// answered the new contents, and once `@FR-O-Latest` let the frame free the store the
    /// local named last, an escaping record read a released store.  Asked by STORE IDENTITY at
    /// run time, so the mint happens exactly while a record shares the store: a second rebind
    /// finds the local on its own fresh store and clears that in place, rather than minting
    /// again and leaving the first fresh store to nobody.
    ///
    /// `None` while no record over `v` has been built earlier in this pass — every assignment
    /// after such a build is a REASSIGNMENT, which keeps a declaration's own init untouched.
    pub(crate) fn keyed_rebind_mint(&mut self, v: u16, kt: u16) -> Option<Value> {
        if self.first_pass || !self.vars.rebind_must_mint(v) {
            return None;
        }
        let records = self.capture_records.get(&(false, self.context, v))?.clone();
        let mut held = Value::Boolean(false);
        for (w, pos) in records.into_iter().rev() {
            let is_null = self.cl("OpRefIsNull", &[Value::Var(w)]);
            let built = self.cl("OpConvBoolFromRef", &[Value::Var(w)]);
            let slot = self.cl("OpGetDbRef", &[Value::Var(w), Value::Int(i32::from(pos))]);
            let distinct = self.cl("OpDistinctStore", &[slot, Value::Var(v)]);
            let shares = v_if(distinct, Value::Boolean(false), Value::Boolean(true));
            let this = v_if(
                is_null,
                Value::Boolean(false),
                v_if(built, shares, Value::Boolean(false)),
            );
            held = v_if(this, Value::Boolean(true), held);
        }
        let init = self.cl("OpInitRefSentinel", &[Value::Var(v)]);
        let alloc = self.cl("OpDatabase", &[Value::Var(v), Value::Int(i32::from(kt))]);
        Some(v_if(held, Value::Insert(vec![init, alloc]), Value::Null))
    }

    #[allow(clippy::too_many_arguments)] // the wrapper's list, unchanged from before the split
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_assign_op_inner(
        &mut self,
        code: &mut Value,
        op: &str,
        f_type: &Type,
        to: &Value,
        mut parent_tp: Type,
        mut var_nr: u16,
        skip_validate: bool,
    ) -> Type {
        // @PLN236 value-or-place census: `=` / `⊕=` on a binder.  A `&` parameter's `=` is
        // counted after its value is read, which says whether it re-points; one on a
        // closure's captured name at the lambda's exit.
        self.vp_note_capture_assign(to, var_nr, op);
        if self.first_pass
            && op != "="
            && let Value::Var(tv) = to.unspan()
        {
            self.note_compound_param(*tv, op);
        }
        if !self.first_pass
            && crate::vp_census::on()
            && let Value::Var(tv) = to.unspan()
            && let Some(binder) = self.vp_binder(*tv)
            && !(binder == "linkparam" && op == "=")
        {
            let tv = *tv;
            let kind = format!(
                "assign:{binder}:{}",
                if op == "=" { "set" } else { "compound" }
            );
            let tp = self.vars.tp(self.vp_declared(tv)).source_name(&self.data);
            self.vp_report(&kind, tv, &tp);
        }
        // A field the variants lay out at different offsets is READ through the
        // tag-switching getter (`variant_field_getter`); a write has no such route, so it is
        // refused rather than landing in another field's bytes.
        if let Value::Block(bl) = to.unspan()
            && bl.name == Self::VARIANT_FIELD
        {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "this field sits at a different offset in each variant that declares it, so a \
                     write through the enum cannot name one place — declare it FIRST in every \
                     variant, so they lay it out at one offset, and the write is a plain field write"
                );
            }
            // One mistake, one error: the value is still parsed (and dropped), so the
            // statement ends where it does — left unread, `= 5` reported `Expect token ;`.
            if self.preset_rhs.take().is_none() {
                let mut dropped = Value::Null;
                let _ = self.parse_operators(f_type, &mut dropped, &mut parent_tp, 0);
            }
            *code = Value::Null;
            return Type::Void;
        }
        // The literal `null` is no place to store into.  Saying so here keeps the generic
        // refusals below from naming a "field of type null" the program does not have.  Only
        // the literal: a LOCAL bound to a bare `null` has type `null` too, until a later bind
        // widens it (`p = null; if k > 0 { p = P { … } }`, `@FR-N-Join`).
        if matches!(to.unspan(), Value::Null) && matches!(f_type.base(), Type::Null) {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "the left side of `{op}` is not a place: it is a value of type null, so \
                     nothing can be stored into it — assign to a variable or a field"
                );
            }
            if self.preset_rhs.take().is_none() {
                let mut dropped = Value::Null;
                let _ = self.parse_operators(f_type, &mut dropped, &mut parent_tp, 0);
            }
            *code = Value::Null;
            return Type::Void;
        }
        self.check_iter_safety(to, f_type, op);
        self.check_loop_source_write(to, op, f_type);
        self.record_replace_write(to, op, f_type);
        // `@FR-H-RefHome`, `@FR-H-Removed` — a local vector a stored reference names into is
        // emptied IN PLACE when reassigned, as a field's `v = …` is: its records are removed,
        // so the reference reads null, where a fresh store would free them under it.
        let reassigned_home = if op == "="
            && !self.first_pass
            && let Value::Var(v) = to.unspan()
            && self.referenced_locals.contains(&(self.context, *v))
            && !self.referenced_assigned.insert((self.context, *v))
        {
            Some(*v)
        } else {
            None
        };
        // `LOFT_NO_HOME_IN_PLACE=1` reassigns such a local as any other: the bisect step.
        if let Some(v) = reassigned_home
            && let Type::Reference(d, _) = f_type.base()
            && self.data.def(*d).def_type == DefType::Struct
            && !crate::env_once!(std::env::var_os("LOFT_NO_HOME_IN_PLACE").is_some())
        {
            let d = *d;
            self.guard_const_write(var_nr, op);
            return self.referenced_record_write(code, v, d, f_type, parent_tp, skip_validate);
        }
        if reassigned_home.is_some()
            && let Some(mut ops) = self.referenced_local_clear(to, f_type)
        {
            let tp = self.parse_assign_op_inner(
                code,
                "+=",
                f_type,
                to,
                parent_tp,
                var_nr,
                skip_validate,
            );
            ops.push(std::mem::replace(code, Value::Null));
            *code = Value::Insert(ops);
            return tp;
        }
        // @FR-Const-Value / @FR-Const-Bind — ask the const question ONCE, here, ahead of
        // every route below.  Whether a write is allowed is a property of the BINDING, not
        // of the route that lowers it, so a guard held inside a route is only as complete
        // as that route's target-shape test and every shape it declines falls through
        // unchecked.  Two did.
        self.guard_const_write(var_nr, op);
        if !self.first_pass && !self.amp_pending {
            // @FR-B-RefType-Return, @FR-Const-Value — direct write through a `-> const &T` call
            // (`ro_first(s).hp = 99`), where no local binding holds `foreign_bound`.
            let mut cur = to.unspan();
            loop {
                // `@FR-H-WriteLocked-Static` — a write whose place is inside a constant
                // (`NAMES[0] = …`, `ROWS[0]!.n = …`, `NAMES += …`, a write through the variable
                // of a loop over it) is refused when the program is built.  A bind copies
                // (`v = NAMES`), and so does a writing parameter, so neither reaches here; nor
                // does the loop variable itself as the target, which is a name of its own.
                if !matches!(to.unspan(), Value::Var(_))
                    && let Some(name) = self.constant_place(cur)
                {
                    self.refuse_constant_write(&name);
                    break;
                }
                match cur {
                    Value::Call(d, args) => {
                        if (*d as usize) < self.data.definitions.len()
                            && self.data.def(*d).returned_ref
                            && self.data.def(*d).returned_const
                        {
                            let fn_name = self.data.def(*d).original_name();
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "Cannot modify place returned by '{fn_name}': it is declared `-> const &…`"
                            );
                            break;
                        }
                        if let Some(first) = args.first() {
                            cur = first.unspan();
                        } else {
                            break;
                        }
                    }
                    Value::CallRef(fv, _)
                        if self
                            .vars
                            .tp(*fv)
                            .function_consts()
                            .is_some_and(crate::data::ConstParams::ret_const) =>
                    {
                        let fn_name = self.vars.written_name(*fv).to_string();
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Cannot modify place returned by '{fn_name}': it is declared `-> const &…`"
                        );
                        break;
                    }
                    _ => break,
                }
            }
        }
        // @PLN130 F4 — and ask the KEY-WRITE question here too, for exactly the reason the
        // const guard above gives.  Whether `c.k = …` re-keys a record a keyed collection
        // indexes is a property of the PLACE, not of the route that lowers the store, and
        // this guard used to live inside ONE route: the `OpGet<T>` -> `OpSet<T>` seam in
        // `call_to_set_op`.  Its own comment said "on a scalar field", which was honest and
        // was the whole hole — `assign_text` builds `OpSetText` directly and never reaches
        // that seam, so a `text` KEY was never asked about.
        //
        // Measured, silently, on both backends: `c = &h["aa"]; c.name = "zz"` on a
        // `hash<Nm[name]>` left the record reachable by NO key (`h["aa"]` and `h["zz"]` both
        // miss) while `len` still said 1; on a `sorted` the record moved but the tree order
        // it is searched by did not.  `trie` is the kind that can only ever be hit, since a
        // trie keys on exactly one `text` field.
        //
        // The extraction is the same `(base, offset)` the seam read, taken from `to` before
        // any route claims it — so a route added later inherits the guard instead of having
        // to remember it.
        let key_field_write = if let Value::Call(d, args) = to.unspan() {
            let is_getter = self.data.def(*d).name().starts_with("OpGet");
            match (
                is_getter,
                args.first().map(Value::unspan),
                args.get(1).map(Value::unspan),
            ) {
                (true, Some(Value::Var(base)), Some(Value::Int(off))) => {
                    Some((*base, i64::from(*off)))
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some((base, off)) = key_field_write {
            self.note_key_field_write(base, off);
        }
        // …and note a whole-value rebind of a CAPTURE here for the same reason: this is the
        // point that still knows the assignment replaces the whole binding.  By the time the
        // lambda closes, a vector rebind is a clear plus appends and the `Value::Set` that
        // said so is gone.
        self.note_captured_rebind(var_nr, op);
        // Save parent struct type before the RHS parse overwrites parent_tp.
        let lhs_parent_tp = parent_tp.clone();
        // …and, for the same reason, the attribute a `fn(…)` field read on the LEFT came
        // from: the RHS parsed below may itself read a fn-ref field (`a.f = b.g`) and
        // would leave that attribute behind instead.
        let lhs_fn_attr = self.fn_ref_read_attr.take();
        // #330: `x = x` is the identity — emit nothing.  Letting it through
        // produced a deep-copy-onto-self whose pre-Set free released the
        // store the RHS was about to read (silent corruption on the
        // interpreter, null on native — and the two diverged).  Killing it
        // here covers BOTH backends and keeps the store identity stable
        // for any live borrows.
        // …except where the identity is a COPY that takes a lease: `p = p` of a PARAMETER whose
        // type declares `OpCopy` makes a structure of the callee's own (`(H-Copy-Lease)`), so it is
        // parsed as the rebind it spells and the hook runs on the new structure.
        // Not where this statement STARTS the binding: there `x` holds nothing to keep, and
        // the read is refused like any other (`read-in-own-binding`).
        if op == "="
            && let Value::Var(lhs) = to
            && !self.starts_binding(*lhs)
            && self.lexer.peek().has
                == crate::lexer::LexItem::Identifier(self.vars.name(*lhs).to_string())
            && !(self.vars.is_argument(*lhs)
                && self
                    .vars
                    .tp(*lhs)
                    .base()
                    .heap_def_nr()
                    .is_some_and(|d| crate::lease::leases_whole(&self.data, d)))
        {
            let link = self.lexer.link();
            let rhs_at = *self.lexer.peek_pos();
            self.lexer.cont();
            if self.lexer.peek_token(";") {
                if !self.first_pass {
                    self.warn_self_assign(&rhs_at);
                }
                // Nothing is left for the copy census to find, so tell it here (@PLN163).
                if !self.first_pass {
                    crate::copy_manifest::note_self_bind(
                        &self.data,
                        self.context,
                        *lhs,
                        self.lexer.pos().line,
                    );
                }
                *code = Value::Insert(Vec::new());
                return Type::Void;
            }
            self.lexer.revert(link);
        }
        // `local_keyed += [literal]`.  Without this branch, the
        // RHS parse below descends into `parse_vector` (vectors.rs:1372)
        // which at line ~1434 calls `change_var_type(vec, Vector<T>, …)`
        // and fires "Variable 'x' cannot change type from sorted<…> to
        // vector<…>" — the LHS's declared keyed-collection type is lost.
        // The P188 scalar branch below (line ~870) runs AFTER the RHS
        // parse, so by then the diagnostic has already fired.  Intercept
        // here, manually tokenise the literal, parse each item against
        // the element type, and dispatch via `new_record` (vectors.rs:1745)
        // which already routes per-kind (sorted_finish / hash::add /
        // btree::add / ordered_finish) via its P188-followup `lhs_known`
        // lookup at lines 1783-1822.  The struct-field twin at lines
        // ~1159-1194 handles the same shape for fields after-the-fact;
        // we cannot do that here because the LHS-local path errors out
        // before reaching it.
        //
        // A keyed collection CAPTURED into a closure is a destination this
        // branch owns too.  It is reached through an `OpGetDbRef` of the closure record
        // rather than by name, so `var_nr == u16::MAX` and the local gate alone skipped it.
        // The RHS then parsed as a free-standing `[…]`, which against a keyed hint builds a
        // WHOLE `hash<E[k]>`, and the assignment REBOUND the capture to that fresh
        // one-element collection: every append destroyed the previous contents (and the
        // records the caller put there before the lambda existed), leaving only the last —
        // silent, both backends.  A one-append test reads correct, which is how it stayed
        // unfound.
        //
        // The other three place kinds all parse this literal per-element already — a local
        // here, a field through the after-the-fact twin — and the capture's own BARE
        // spelling (`h += E { … }`) is routed by the `dbref_append_target` arm below.  So
        // this is the one cell of place-kind × spelling that reached no per-element route,
        // and the cure is to let the capture in rather than to add a fourth route.
        //
        // `is_captured_dbref` alone is too weak — a struct-field read is an `OpGetDbRef`
        // too.  The gate is the one `dbref_append_target` uses below, so the interception
        // and the routes it feeds cannot disagree about what a captured collection is.
        let captured_keyed = var_nr == u16::MAX
            && self.closure_param != u16::MAX
            && Self::is_collection_type(f_type)
            && f_type.depend().contains(&self.closure_param)
            && self.is_captured_dbref(to);
        // A tuple's member takes a comprehension as the vector it is, and one of a tuple in a
        // tuple every literal: the literal's own route puts its store into the outer member.
        let keyed_member = var_nr == u16::MAX
            && op == "+="
            && crate::parser::vectors::keyed_kind(f_type)
            && extract_nested_tuple_lhs(to)
                .is_some_and(|l| !l.chain.is_empty() || self.comprehension_follows());
        if op == "+="
            && (var_nr != u16::MAX || captured_keyed || keyed_member)
            && crate::parser::vectors::keyed_kind(f_type)
            && self.lexer.peek_token("[")
        {
            let elm_tp = f_type.peel_link().content();
            let before = self.lexer.link();
            self.lexer.token("[");
            // Empty literal `+= []` — no-op append.
            if self.lexer.has_token("]") {
                *code = Value::Insert(Vec::new());
                return Type::Void;
            }
            // `(I-Comp)` — `h += [for …]` cannot know a record's key before its body runs: it
            // is built as the `vector<E>` value it is and each record filed by its key, the
            // route `h += <vector>` takes (@PLN236 P4-D18).
            if keyed_member || self.lexer.peek_token("for") {
                self.lexer.revert(before);
                let vec_tp = Type::Vector(Box::new(elm_tp.clone()), Deps::none());
                let mut src = Value::Null;
                let mut src_parent = Type::Null;
                self.parse_operators(&vec_tp, &mut src, &mut src_parent, 0);
                if self.first_pass {
                    *code = Value::Insert(Vec::new());
                    return Type::Void;
                }
                // `keyed_type_id` peels a `&`: a `&hash<E[k]>` parameter is filled in place.
                let Some(kt) = self.keyed_type_id(f_type) else {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a keyed collection whose type is not resolved here cannot be appended to"
                    );
                    *code = Value::Null;
                    return Type::Void;
                };
                // A capture has no owning struct: it is the collection the fill names, as
                // the literal's capture arm below has it.
                let fill = if captured_keyed {
                    self.cl(
                        "OpFillKeyed",
                        &[
                            to.clone(),
                            src,
                            Value::Int(i32::from(kt)),
                            Value::Int(i32::from(kt)),
                            Value::Int(i32::from(u16::MAX)),
                        ],
                    )
                } else {
                    self.fill_keyed_op(to, &lhs_parent_tp, kt, i32::from(kt), &src, 0)
                };
                let absent = self.absent_keyed_mint(to, kt, f_type);
                *code = Value::Insert(absent.into_iter().chain([fill]).collect());
                return Type::Void;
            }
            // Every item is parsed into ONE element variable and the items are built by ONE
            // `new_record`, as a field's literal is: `(E-Asgn-Compound)` reduces the whole
            // right-hand side before anything is appended, and the build stages every item's
            // reads of the destination ahead of the first mint only when it sees them all —
            // built one call per item, `h += [K{n: len(h)}, K{n: len(h)}]` read 0 then 1.
            let elm = self.unique_elm_var(&lhs_parent_tp, &elm_tp, var_nr);
            let mut items: Vec<Value> = Vec::new();
            // `@FR-N-Store`, `@FR-N-Dense` — an item is a store into the element's slot, asked
            // where every literal's item is (`parse_item`): the item's type is checked against
            // the element's, and a nullable one is reported and read through its tag.
            // (A tagged element is built inline, so it is offered as its enum.)
            let mut item_tp = match elm_tp.heap_def_nr() {
                Some(d) if self.data.is_nullable_wrapper(&elm_tp) => {
                    Type::Enum(d, true, Deps::frame(elm_tp.depend()))
                }
                _ => elm_tp.clone(),
            };
            loop {
                if self
                    .parse_item(elm, &mut item_tp, true, None, &mut items)
                    .is_some()
                {
                    // The item ended the literal, its `]` read.
                    *code = Value::Insert(Vec::new());
                    return Type::Void;
                }
                if !self.lexer.has_token(",") {
                    break;
                }
                if self.lexer.peek_token("]") {
                    // trailing comma
                    break;
                }
            }
            self.lexer.token("]");
            let mut all_steps: Vec<Value> = Vec::new();
            if !self.first_pass {
                // A capture has no owning struct and no name: it is placed by the
                // `OpGetDbRef` itself, and `record_new`'s kind dispatch reads the
                // COLLECTION type when the field is `u16::MAX` — the same two
                // substitutions the `dbref_append_target` routes below make.
                // loft#1664 — `resolved_group_write` is the one home for *"spell this
                // write against its origin field instead"*, and this LIST spelling of the
                // keyed append is the third site that builds an appended record.  A
                // capture is excluded for the reason above: it has no owning struct to
                // resolve to.
                all_steps = if captured_keyed {
                    self.new_record(&mut to.clone(), f_type, elm, u16::MAX, &items, &elm_tp)
                } else {
                    let (mut dest, parent) = match self.resolved_group_write(var_nr) {
                        Some((origin, parent)) => (origin, parent),
                        None => (Value::Var(var_nr), f_type.clone()),
                    };
                    self.new_record(&mut dest, &parent, elm, var_nr, &items, &elm_tp)
                };
            }
            *code = Value::Insert(all_steps);
            return Type::Void;
        }
        // @PLN135 arc A — `local_keyed += Struct { … }` (no brackets) builds the entry
        // IN PLACE, the way the bracketed `+= [Struct { … }]` above already does.
        //
        // The P188 branch below runs AFTER the RHS parse and retargets the literal's
        // field writes onto the fresh element (`substitute_value(Var(var_nr) →
        // Var(elm))`).  That retarget never fired: the RHS parses with the COLLECTION
        // local as its target, and `parse_object` rejects a target whose type is not
        // `Reference(<this struct>)` — a `hash<Entry[key]>` is not — so it allocates a
        // throwaway work-ref instead, and the append became claim-scratch, write fields,
        // `OpCopyRecord` into the entry, free scratch.  Handing the parse a target of the
        // ELEMENT type removes all three: the literal writes straight into the slot
        // `OpNewRecord` carved out of the collection.  Measured on 1M `integer`-keyed
        // inserts, `--ship`: 933ms → 555ms.
        //
        // Gated on the RHS being a fresh literal of exactly the element type, peeked as
        // `<element-name> {`:
        //  - a variable / call / field read must keep the deep copy (it names a record
        //    that already exists elsewhere), and reaches `new_record`'s `OpCopyRecord`
        //    arm unchanged;
        //  - a qualified (`pkg::Entry {`) or generic (`Pair<integer> {`) spelling does
        //    not match the bare name and keeps the copy — slower, never wrong;
        //  - a `__nullable<S>` element (@PLN25 E2) is excluded: its literal is written
        //    `S { … }` but the element var is typed as the `Some` VARIANT, so the names
        //    do not correspond and the transparent-construction path owns that shape.
        if op == "+="
            && var_nr != u16::MAX
            && crate::parser::vectors::keyed_kind(f_type)
            && let elm_tp = f_type.peel_link().content()
            && let Type::Reference(elm_d, _) = &elm_tp
            && !self.data.def(*elm_d).name.starts_with("__nullable<")
            && self.peek_literal_of(&self.data.def(*elm_d).name.clone())
        {
            let elm = self.unique_elm_var(&lhs_parent_tp, &elm_tp, var_nr);
            let mut item = Value::Var(elm);
            let mut item_parent = Type::Null;
            let item_tp = self.parse_operators(&elm_tp, &mut item, &mut item_parent, 0);
            if !elm_tp.is_equal(&item_tp) {
                // Unreachable in practice — the peek matched the element type's own
                // name.  It becomes reachable if that name resolves to a DIFFERENT
                // definition (a shadowing import), and a silent `OpCopyRecord` against
                // the element's layout would then mis-lay the other struct's fields
                // into the entry.  Refuse instead.
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot append {item_tp} to a collection of {elm_tp}"
                );
                *code = Value::Insert(Vec::new());
                return Type::Void;
            }
            let mut steps: Vec<Value> = Vec::new();
            if !self.first_pass {
                // loft#1664 — the second site that builds an appended record, and it asked
                // nothing: a `&` link or a payload binding onto a KEYED group member added
                // through the link alone, so the vector beside it never saw the record while
                // the same link to the VECTOR member reached both.  `resolved_group_write` is
                // the one home for *"spell this write against its origin field instead"*.
                let (mut dest, parent) = match self.resolved_group_write(var_nr) {
                    Some((origin, parent)) => (origin, parent),
                    None => (Value::Var(var_nr), f_type.clone()),
                };
                steps = self.new_record(&mut dest, &parent, elm, var_nr, &[item], &elm_tp);
            }
            *code = Value::Insert(steps);
            return Type::Void;
        }
        // Hint the RHS that the destination has this type — `f#read`
        // (no parens, no cast) picks it up so `s.field = f#read` matches
        // the symmetry of `f += s.field` (which already takes the field's
        // declared width).  Restored to Unknown after the RHS parse so
        // it doesn't leak into unrelated sub-expressions.
        // @PLN87 P2.4 — `v = [..]` whole-binding REPLACE on a `&`-vector param
        // WRITES BACK to the caller.  A `&`-vector ref shares the caller's backing
        // in place (it cannot repoint at a fresh store), so the write-back is a
        // CLEAR + refill of that backing: prepend `OpClearVector(v)` so the
        // literal — which appends to v's (the caller's) store — yields a replace,
        // not a grow.  `+=` keeps the grow (handled by `assign_refvar_vector` /
        // the parse_block expansion).  Detected by peeking the leading `[`.
        let amp_vector_replace = !self.first_pass
            && op == "="
            && var_nr != u16::MAX
            && matches!(f_type.base(), Type::RefVar(inner) if matches!(inner.base(), Type::Vector(_, _)))
            && self.vars.is_argument(var_nr)
            && self.lexer.peek_token("[");
        // `@FR-Col-Insert` — what a keyed collection's `+=` adds is a VECTOR of its elements, so a
        // literal inside a value block, an arm or a `??` default is one.  Read at the
        // collection's own type it built a second collection, which then replaced the first.  A
        // literal written directly after the `+=` is built through the collection itself.
        let read_target = if op == "+="
            && crate::data::is_keyed(f_type.peel_link().base())
            && !self.lexer.peek_token("[")
        {
            Type::Vector(Box::new(f_type.peel_link().base().content()), Deps::none())
        } else {
            self.assignment_expects(f_type, var_nr)
        };
        let prev_read_target = std::mem::replace(&mut self.expected, read_target);
        let rhs_pos = *self.lexer.peek_pos();
        // @PLN87 B-Ref-AnnotationOnly — a plain `=` RHS is the one expression position
        // where a leading `&` binds a reference, so open the head there.  A COMPOUND
        // assignment (`b += &a`) is excluded on purpose: it mutates `b`, it does not
        // give `b` a reference type, so it is not a bind site.
        // `@FR-B-Ref-StoredRef` — a FIELD or ELEMENT place of a record type is
        // the struct literal's third `&` position, met on an assignment: `d.r = &p`.  Open the
        // field head, so the `&` is read as the literal reads it; whether the place honours
        // the link (a `reference<τ>` field) or refuses it (a place holding the record itself)
        // is decided once the right side is parsed, below — the two answers
        // `parse_object_field` gives.  A VARIABLE destination keeps the plain head: `a = &b`
        // is a link binding.  Opened as `AssignRhs`, the `&` reached the stack-link lowering,
        // which has no field destination: the interpreter stored a stack address where the
        // field holds a DbRef, and `--native` did not compile.
        let record_place =
            op == "=" && var_nr == u16::MAX && matches!(f_type.base(), Type::Reference(_, _));
        // Whether that place holds a POINTER is read off the place itself: a `reference<τ>`
        // field is read as `OpGetDbRef(rec, pos)`, the 12-byte DbRef the layout gives it
        // (`(L-Ref)`), where an inline record field is read as `OpGetField`.  The field's
        // declared type carried the pointer marker; the type a READ of it answers does not.
        let stored_ref_place = record_place && self.is_stored_ref_read(to);
        // `@FR-B-Ref-AnnotationOnly` — `=` binds a `&` only into a VARIABLE (`a = &b`); a
        // field or element place that is no record (`n.k = &x`, `n.t = &s`, `v[0].k = &x`) is
        // no bind site, and the `&` is the parse error the literal spelling already gets.
        self.amp_head = if record_place {
            AmpHead::StoredRefField
        } else if op == "=" && var_nr != u16::MAX {
            AmpHead::AssignRhs
        } else {
            AmpHead::No
        };
        // Name the destination this assignment writes, for this RHS only, along with
        // whether it REPLACES it.  A comprehension that reads its own destination needs
        // both: `=` repoints the target at a fresh store, `+=` appends into what it already
        // holds, and the two need different deliveries (`I-Comp`).  Saved and restored
        // because the RHS may contain assignments of its own.
        // Taken before the right side parses: a bind inside it would overwrite the note.  A
        // bind after the name's block ended may become a binding of its own once the value's
        // type is known (loft#1700), so the value is not built INTO the ended one meanwhile.
        // loft#1145's per-loop split owns a body local bound again in ANOTHER loop; that
        // program compiles today and keeps its binding (and its loop-record admission).
        // Asked by loop ORDINAL, which both passes agree on — loop numbers are not.
        // A loop's VARIABLE is never that body local: its binding ended with its own loop.
        // The same note before that filter: the per-loop split asks it too, of a bind that
        // differs from the ended one only in absence.
        let ended_any = self.bind_after_end.map(|(v, _)| v);
        let ended_bind = self
            .bind_after_end
            .take()
            .filter(|(v, ended_in)| {
                let now = self.vars.current_loop_ord();
                self.vars.was_loop_var(*v)
                    || !(now.is_some() && ended_in.is_some() && now != *ended_in)
            })
            .map(|(v, _)| v);
        // A list written out after the block of a list ended is a binding of its own
        // (`@FR-B-Scope`), and may hold another type of element: it is made in a variable of its
        // own from the start, for its elements are checked as it is built (loft#3661).
        let (list_binding, list_type);
        let (to, f_type, ended_bind, ended_any) = if op == "="
            && var_nr != u16::MAX
            && ended_any == Some(var_nr)
            && !self.vars.was_loop_var(var_nr)
            && crate::parser::vectors::is_collection(self.vars.tp(var_nr).base())
            && self.lexer.peek_token("[")
            && self.declaring_typed != var_nr
        {
            var_nr = if ended_bind.is_some() {
                self.rebind_after_block(var_nr, &Type::Unknown(0))
            } else {
                self.loop_rebind(var_nr, &Type::Unknown(0))
            };
            list_binding = Value::Var(var_nr);
            list_type = self.vars.tp(var_nr).clone();
            *code = list_binding.clone();
            parent_tp = Type::Null;
            self.expected = self.assignment_expects(&list_type, var_nr);
            (&list_binding, &list_type, None, None)
        } else {
            (to, f_type, ended_bind, ended_any)
        };
        // A literal builds INTO the value it starts from, and retypes it on the way: into
        // an ended SCALAR binding that retype is the refusal this split exists to lift, so
        // it starts from nothing.  A heap or text binding keeps building in place, which is
        // what a same-type rebind compiles to today.
        //
        // `(E-Asgn-Compound)` — a COMPOUND write to a record place reads the place as `v₁` and
        // the right side as `v₂`, so the right side is a value of its own and is never built
        // into the place: `a -= V { x: 3 }` built the literal over `a` and answered `3` for
        // `50 - 3`, on a local, a field and an element alike (loft#1819).  A collection's
        // `+=` keeps building in place, which is how it appends.
        let place_tp = match f_type.base() {
            Type::RefVar(inner) => inner.as_ref(),
            _ => f_type,
        };
        // A TEXT place's `+=` appends a rendering, so a bracket literal on its right is a
        // vector of its own (`t += [1, 2]` appends "[1,2]", as `t + [1, 2]` does), never a
        // list built into the text (`(E-Asgn-Compound)`).
        let compound_record = op != "="
            && (matches!(
                place_tp.base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            ) || (matches!(place_tp.base(), Type::Text(_)) && self.lexer.peek_token("[")));
        // `(E-Asgn)` — a whole write to a vector field of an OPEN instance
        // (`Parser::TV_FIELD`) builds its value apart, and each instance replaces the field with
        // it (`lower_open_field_set`), as the twin's write does.  Built into the deferred place,
        // a literal appended to what the field held, and any other value was dropped.
        let open_vector_field = op == "="
            && matches!(to.unspan(), Value::Block(bl) if bl.name == Self::TV_FIELD)
            && matches!(place_tp.base(), Type::Vector(_, _));
        if compound_record || open_vector_field {
            *code = Value::Null;
        }
        // Nor does it take its deps from the place's record: it owns its storage.
        if open_vector_field {
            parent_tp = Type::Null;
        }
        // An ended LOOP variable views an element of the collection it walked, so building
        // into it would write that element: it starts from nothing too.  So does an
        // `iterator<T>` (or `&iterator<T>`) target: a `[…]` or `S { … }` at the head of its
        // RHS is an operand of `as iterator<…>` or a method call, never built into the cursor.
        let cursor_target = matches!(place_tp.base(), Type::Iterator(..));
        let build_into = if cursor_target
            || (ended_bind == Some(var_nr)
                && (crate::data::is_scalar(self.vars.tp(var_nr).base())
                    || self.vars.was_loop_var(var_nr)))
            // Nor does a list go into an ended text or record (loft#3410).
            || (op == "="
                && ended_any == Some(var_nr)
                && self.lexer.peek_token("[")
                && !crate::parser::vectors::is_collection(self.vars.tp(var_nr).base()))
        {
            if matches!(code.unspan(), Value::Var(v) if *v == var_nr) {
                *code = Value::Null;
            }
            u16::MAX
        } else {
            var_nr
        };
        let prev_target = std::mem::replace(&mut self.assign_target, build_into);
        let prev_replaces = std::mem::replace(&mut self.assign_replaces, op == "=");
        let prev_snapshot_len = std::mem::take(&mut self.build_snapshot_len);
        // A whole write through a `&(…)` link (`p = (…)`) expects the TUPLE the link
        // names, member by member, so a list literal for a `hash` member is built as that hash
        // exactly as it is for a tuple local declared with the same type.  Expected as the link
        // itself, the literal had no member types to steer it.
        let link_tuple = self.ref_tuple_expected(op, to);
        let expect = link_tuple.as_ref().unwrap_or(f_type);
        let prev_bind_rhs =
            std::mem::replace(&mut self.in_bind_rhs, op == "=" && var_nr != u16::MAX);
        let prev_append_dest = std::mem::replace(
            &mut self.append_dest,
            if op == "+=" { var_nr } else { u16::MAX },
        );
        // The right-hand side's first token: where a diagnostic about the stored value goes
        // when the value carries no span of its own (a local read).  A preset value was parsed
        // elsewhere and has none here.
        let mut rhs_at: Option<crate::lexer::Position> = None;
        let errors_before_rhs = self.lexer.diagnostics().error_count();
        let mut s_type = if let Some((value, tp)) = self.preset_rhs.take() {
            *code = value;
            tp
        } else {
            rhs_at = Some(*self.lexer.peek_pos());
            self.parse_operators(expect, code, &mut parent_tp, 0)
        };
        self.in_bind_rhs = prev_bind_rhs;
        self.append_dest = prev_append_dest;
        // `@FR-B-Ref-Repoint` against `@FR-B-Ref-Write` — was the value spelled with a `&`
        // (or bound under a `&` annotation)?  Asked here, while the parse still knows: a `&`
        // at a struct projection is invisible in the IR (`l = &g.a` and `l = g.a` emit the
        // same ops, @PLN130 F9), and the steps below clear `amp_pending`.  `towards_set`
        // reads it to tell a re-point of a `&` link from a write through it.
        let rhs_link = op == "=" && self.amp_pending;
        self.assign_rhs_link = rhs_link;
        // `@FR-B-Ref-Source` — a local bound as a link (`l = &p`, `l: &T = p`) is not made a
        // link of a binder whole.  Asked at the bind and not at the `&`: a `&` feeding a
        // reference field (`d.r = &o`, `D { r: &o }`) stores the record, as `d.r = o` does.
        if rhs_link
            && matches!(to.unspan(), Value::Var(_))
            && let Value::Var(v) = code.unspan()
        {
            let at = rhs_at.unwrap_or(*self.lexer.pos());
            self.refuse_binder_link(*v, &crate::parser::binder_assign::LinkOf::Bind, &at);
        }
        if !self.first_pass
            && op == "="
            && crate::vp_census::on()
            && let Value::Var(tv) = to.unspan()
            && self.vp_binder(*tv) == Some("linkparam")
        {
            let tv = *tv;
            let kind = if rhs_link {
                "repoint:linkparam"
            } else {
                "assign:linkparam:set"
            };
            let tp = self.vars.tp(tv).source_name(&self.data);
            self.vp_report(kind, tv, &tp);
        }
        if self.first_pass
            && op == "="
            && !rhs_link
            && matches!(to.unspan(), Value::Var(_))
            && let Value::Var(src) = code.unspan()
            // `(F-Order)` — `x = x` is no copy: it is the destination a value pass 1 cannot
            // build yet (a literal or call of an item declared below) left in place.
            && !matches!(to.unspan(), Value::Var(t) if t == src)
            && self.head_candidate(*src)
        {
            self.head_copied.push((self.context, *src));
        }
        // A right-hand side that reported its own error answers `void` because it failed:
        // that error is the one mistake, so the bind below adds none.
        let rhs_failed = self.lexer.diagnostics().error_count() > errors_before_rhs;
        // @C168: a bind whose value pass 1 cannot type yet (see `append_leaves_untyped`).
        if self.first_pass && op == "=" && var_nr != u16::MAX && s_type.is_unknown() {
            self.vars.mark_untyped_bind(var_nr);
            // `@FR-O-Borrow-Final` — a value pass 1 could not type that is a READ it could not
            // follow may be a VIEW, and pass 1's list has no root for it: the lookahead must not
            // read the local as an owner.  `x = r!.f` with `r`'s type in a module not parsed yet
            // leaves either nothing (`Null`: the access dropped whole) or only `r`'s read (a
            // record local).  A call to a function declared further down, or through a closure,
            // mints or names its own answer and stays out, so its in-place rebuilds are kept.
            // `LOFT_NO_UNRESOLVED_PASS1_VIEW=1` reads it as an owner again (the falsifier).
            if (matches!(code.unspan(), Value::Null) || self.reads_a_record_local(code, var_nr))
                && !matches!(code.unspan(), Value::Call(..) | Value::CallRef(..))
                && !crate::env_once!(std::env::var_os("LOFT_NO_UNRESOLVED_PASS1_VIEW").is_some())
            {
                self.vars.mark_unresolved_pass1_read(var_nr);
            }
        }
        // A value that answers nothing has nothing to bind.  Admitted, `s = f()` of a function
        // with no result left `s` a `void` local, and each later read misfired far from the
        // cause: `s + 1` reported `Expect token ;`, `"{s + 1}"` five syntax errors.  Named here,
        // and the local poisoned `never` as any failed binding is, so its reads add nothing.
        // Asked on pass 1 as well: the misread `+` derails that pass, which then never reaches
        // pass 2 — and a `void` result is known there (a later callee reads `unknown`).
        if op == "="
            && !rhs_failed
            && matches!(s_type.base(), Type::Void)
            && let Some(at) = rhs_at
            && let Value::Var(v) = to.unspan()
        {
            let name = self.vars.name(*v).to_string();
            // A call names its function, whose missing result is the usual cause.
            let cure = match code.unspan() {
                Value::Call(d, _) if !self.data.def(*d).name().starts_with("Op") => {
                    let f = self.data.def(*d).original_name();
                    format!(
                        " — `{f}` declares no result: give it one (`-> T`), or call it as a \
                         statement, `{f}(…);`"
                    )
                }
                _ => String::new(),
            };
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "`{name} = …` binds nothing: the right-hand side answers no value{cure}"
            );
            s_type = Type::Never;
        }
        // `p.n = []`: the later lowerings of an `Insert` take the empty marker for a finished value.
        if Self::is_untyped_empty_literal(code, &s_type) && self.refuses_empty_vector(f_type) {
            *code = Value::Null;
            return Type::Void;
        }
        // `@FR-B-Ref-StoredRef` — the `&` a record place was handed, resolved as
        // the struct literal resolves it: a `reference<τ>` field (the pointer marker) holds
        // the link, so the write below stores the source's DbRef exactly as `d.r = p` does
        // and the `&` is consumed here; any other record place holds the record itself, so
        // there is nothing the `&` can bind — refused, never a silent copy
        // (`@FR-B-Ref-Reshape`).
        if record_place && self.amp_pending {
            self.amp_pending = false;
            if !stored_ref_place && !self.first_pass {
                self.refuse_link_into_record_place(&rhs_pos);
            }
        }
        // `@FR-Op-EnumNum` — a plain enum is no integer at any position, a local DECLARED
        // `integer` included: `y: integer = Colour.Green` says `as integer`.  Refused here with
        // that cure, and typed as the integer it asks for, so the re-type check says nothing more.
        if op == "="
            && let Value::Var(v) = to.unspan()
            && *v < self.vars.count()
            && self.vars.is_annotated(*v)
            && matches!(self.vars.tp(*v).base(), Type::Integer(_))
            && !matches!(s_type, Type::Optional(_))
            && matches!(s_type.base(), Type::Enum(_, false, _))
        {
            let declared = self.vars.tp(*v).clone();
            let local = self.vars.name(*v).to_string();
            self.refuse_enum_as_number(&s_type, &declared, &local, &rhs_pos);
            s_type = crate::data::I64.clone();
        }
        if op == "="
            && let Value::Var(v) = to.unspan()
            && *v < self.vars.count()
            && (!self.vars.is_argument(*v) || self.is_renamed_return_buffer(*v))
        {
            self.name_rebound_record(*v, code, &mut s_type);
        }
        if op == "+="
            && self.first_pass
            && let Value::Var(v) = to.unspan()
        {
            *self.collection_binds.entry((self.context, *v)).or_insert(0) += 1;
        }
        // `@FR-Cap-Own` — note whether this assignment to a sandboxed local is a struct literal
        // built into it (`Parser::sandbox_built`); one other assignment anywhere in the body
        // makes the local's provenance unknown.
        if self.in_sandbox
            && self.first_pass
            && op == "="
            && let Value::Var(v) = to.unspan()
        {
            // A literal built INTO the local: `Set(v, null); OpDatabase(v, …); field sets…`.
            let op_database = self.data.def_nr("OpDatabase");
            let literal = match code.unspan() {
                Value::Insert(ops) => matches!(
                    (ops.first().map(Value::unspan), ops.get(1).map(Value::unspan)),
                    (Some(Value::Set(s, init)), Some(Value::Call(d, args)))
                        if *s == *v && matches!(init.unspan(), Value::Null)
                            && *d == op_database
                            && matches!(args.first().map(Value::unspan), Some(Value::Var(a)) if *a == *v)
                ),
                Value::Block(b) => b.name == "Object",
                _ => false,
            };
            *self.sandbox_built.entry((self.context, *v)).or_insert(true) &= literal;
        }
        // loft#1840 — `(B-Copy)` for a text: `t = s.name` copies the text into `t`, so a `+=`
        // into it that nothing reads is a lost write.  A text has no copy lowering of its own
        // (the bind is the `Set`), so the verdict is recorded here, from the same place test
        // the collection binds use.
        if op == "="
            && matches!(s_type.base(), Type::Text(_))
            && let Value::Var(v) = to.unspan()
            && *v < self.vars.count()
            && self.is_copied_place(code)
        {
            self.vars.mark_copy_bound(*v);
        }
        // `@FR-L-Null-Which` — a LOCAL spells `S?` as the POINTER (`Optional(Reference(S))`,
        // `nullref` for absence); the tagged `__nullable<S>` is a SLOT's spelling — an embedded
        // field, a vector element, a tuple member.  A projection of such a slot bound to a
        // local is therefore read THROUGH THE TAG here, at the bind, so the local's IR type is
        // the pointer in both passes (pass 1 types the field read as `Optional(Reference(S))`
        // already; the synth arrives in pass 2, after `fill_all`).  Left as the slot's
        // spelling, the binding took whichever spelling parsed LAST and the other assignment's
        // value went in unconverted: `x = y; x = o.opt` read the pointer `y` as a tagged record
        // and freed its store, `x = o.opt; x = y` wrote `x.n` onto the tag byte.
        // A `&` link keeps the slot (it IS the slot), and a TAGGED field or element target is a
        // slot-to-slot copy with its own lowering.  A DENSE one is no slot of `S?`: the value
        // stored there is the pointer, as a local's is, so `(N-Store)` reports it and an absent
        // one leaves the slot type's default (@C163).
        let dense_place = self.tagged_for_dense(&s_type, f_type);
        if op == "=" && !self.amp_pending && (dense_place || matches!(to.unspan(), Value::Var(_))) {
            self.read_through_tag(code, &mut s_type);
        }
        // A capture a guard proved present links the record the slot holds, as `&u!` does: pass 1
        // met it as a variable, whose type is the record's.
        if op == "="
            && self.amp_pending
            && let Value::Var(link) = *to.unspan()
            && self.tagged_for_dense(&s_type, self.vars.tp(link))
        {
            let mut held = s_type.clone();
            if self.read_through_tag(code, &mut held) {
                s_type = held.base().clone();
            }
        }
        // `@FR-B-Scope`, loft#1700 — a bind after the name's block ended, at a type its old
        // binding refuses, is a new binding with a variable of its own.  Split HERE, as soon
        // as the value's type is known and before any route chooses by the target's type: a
        // collection on either side of the split takes a route of its own further down.
        //
        // A loop's VARIABLE splits at ANY type, on both passes whether or not pass 1 knows
        // the value's type yet: it views an element of the walked collection, so a bind that
        // reused it wrote the new value through that view into the collection, or made the
        // view an owner that freed the walked store on every pass of an enclosing loop.
        // The bind this statement makes stands after its name's block ended: a late join
        // (`note_late_call_join`) is of ONE binding, and this one is new.
        self.late_join_ended = ended_any;
        let ended_loop_var = ended_bind == Some(var_nr) && self.vars.was_loop_var(var_nr);
        // `@FR-B-Scope`, `@FR-B-Ref-Repoint` — a `&` link is part of its BINDING: a bind after
        // the name's binding ended whose link-ness differs from the ended one's is a new
        // binding, in another loop as well (`ended_any`, where loft#1145 keeps one binding of a
        // body local whose kind does not change).  Kept on one variable, the link mark the
        // earlier `&` set turned the later plain bind into a write through that link — the
        // copy landed in the place the ended link named (`for … { e = &a[i] } for … { e =
        // b[i]? }` wrote `b`'s elements into `a`) — and a `&` after a plain binding marked the
        // plain one a link too.  Records only: a scalar `&` is a `RefVar` of its own type.
        // `LOFT_NO_LINK_SPLIT=1` keeps the one variable.
        let link_changes = op == "="
            && var_nr != u16::MAX
            && ended_any == Some(var_nr)
            && !self.vars.was_loop_var(var_nr)
            && (self.vars.is_amp_link(var_nr) != self.amp_pending
                // Nor is a second link the one a closure captured (loft#3017).
                || self.amp_pending && self.captured_vars.contains(&(self.context, var_nr)))
            && matches!(s_type.base(), Type::Reference(..) | Type::Enum(_, true, _))
            && !crate::keys::env_set("LOFT_NO_LINK_SPLIT")
            || op == "="
                && var_nr != u16::MAX
                && ended_any == Some(var_nr)
                && !self.vars.was_loop_var(var_nr)
                && self.spelled_apart(var_nr, self.amp_pending, &s_type);
        let (new_binding, new_binding_type);
        let (to, f_type) = if link_changes
            || op == "="
                && !self.amp_pending
                && var_nr != u16::MAX
                && ended_bind == Some(var_nr)
                // (A declared type is the binding's, whatever the value's is: `x: float = 1`.)
                && self.declaring_typed != var_nr
                && (ended_loop_var
                    || (!s_type.is_unknown()
                        && (self
                        .vars
                        .retype_would_be_refused(var_nr, &s_type, &self.data)
                        || self.rebind_split_unforced(var_nr, &s_type)
                        // `@FR-N-Join` joins the writes of ONE binding.  Asked of a binding
                        // that has ended, it widened the ended one's variable: every read in
                        // the block that bound it non-null then stored "a nullable" value,
                        // and a later block's non-null bind stayed nullable.
                        || self.vars.rebind_differs_in_absence(var_nr, &s_type)
                        // `@FR-B-Scope`: a view of another base is another binding's type.
                        || self.vars.rebind_views_another_base(var_nr, &s_type))))
        {
            let ended = var_nr;
            let starts_as = Self::type_before_link(self.amp_pending, &s_type);
            var_nr = self.rebind_after_block(var_nr, &starts_as);
            // The value was parsed before the split, and a literal builds IN PLACE into the
            // variable its bind named (`OpDatabase(jt)`, `OpSetInt(jt, …)`): the ended one.  The
            // value cannot READ the ended binding (`@FR-B-Scope` refuses that), so every mention
            // of it is the build target, and it is the new binding's — left on the ended
            // variable, the read after the bind met a variable nothing set (a codegen ICE).
            if var_nr != u16::MAX {
                crate::parser::collections::rename_var(code, ended, var_nr);
            }
            new_binding = Value::Var(var_nr);
            new_binding_type = self.vars.tp(var_nr).clone();
            (&new_binding, &new_binding_type)
        } else {
            (to, f_type)
        };
        if op == "=" && self.first_pass && var_nr != u16::MAX && ended_any == Some(var_nr) {
            self.rebound_at
                .insert((self.context, var_nr), self.assign_at);
        }
        if op == "="
            && let Value::Var(v) = to
        {
            self.check_bind_spelling(*v, &s_type);
            let constant = self.in_const_decl || self.declaring_const == *v;
            self.bound_as
                .entry((self.context, *v))
                .or_insert((self.amp_pending, constant));
        }
        // `@FR-O-Detach` — a tuple LITERAL rebinding the tuple it reads (`t = (t.1, t.0)`,
        // `t = ([for x in t.0 { x + 1 }], t.1)`) reads a snapshot taken first.  Each member's
        // copy and each fresh member's build lands in a store this literal SITE reuses on every
        // evaluation, which from the second pass is the store the old member still lives in:
        // the clear ran before the read, so a loop emptied or crossed the members (loft#2261).
        if op == "="
            && let Value::Var(t) = to
            && matches!(code.unspan(), Value::Tuple(_))
        {
            self.snapshot_tuple_self_read(*t, code);
        }
        // `@FR-B-Copy` (with `@FR-T-Cons`) — a whole-tuple bind `u = t` COPIES every heap
        // member.  It is lowered onto the literal's own per-member copy: the source
        // becomes the tuple of its member reads and `tuple_member_owned_copy` gives each heap
        // member a frame-local backing, so both backends bind an INDEPENDENT value.  A bind
        // used to copy the tuple's stack words, and a heap member's word is a handle, so
        // `u = t; t.0 += [9]` grew `u.0` too.  A local TARGET only (a field or
        // element write has its own lowering), never a `&` link, and a parameter source copies
        // like every plain bind off a parameter does.
        if op == "="
            && !self.amp_pending
            && matches!(to, Value::Var(_))
            && let Value::Var(src) = code.unspan()
            && let Type::Tuple(elems) = self.vars.tp(*src).clone()
            && elems.iter().any(|e| !crate::data::is_scalar(e.base()))
        {
            let (copy, owned) = self.tuple_whole_bind_copy(*src, &elems);
            *code = copy;
            s_type = owned;
        } else if op == "="
            && !self.amp_pending
            && matches!(to, Value::Var(_))
            && (matches!(code.unspan(), Value::TupleGet(..))
                || crate::use_analysis::nested_member_read(code).is_some()
                || self.tuple_choice_answers_place(code))
            && matches!(s_type.base(), Type::Tuple(_))
        {
            // A member that is itself a tuple (`m = t.0`, `(m, z) = t`) is bound as a tuple
            // literal takes it: each heap member copied (loft#3129).  So is the tuple a branch, a
            // block, a `!` or a `??` answers, once it has answered (loft#3341, loft#3355).
            if let Some(owned) = self.tuple_member_bound_copy(code, &s_type.clone()) {
                s_type = owned;
            }
        } else if op == "="
            && !self.amp_pending
            && matches!(to, Value::Var(_))
            && unboxed_members(code).is_some()
            && let Type::Tuple(elems) = s_type.base()
            && elems.iter().any(|e| !crate::data::is_scalar(e.base()))
        {
            // The same bind with a tuple-typed FIELD or ELEMENT as its source:
            // `t = k.p` reads the field as the tuple of its member reads
            // (`(OpGetInt(k, 8), OpGetField(k, 16, …))`), so it never matched the `Var` arm
            // above and bound the record's own members — a vector member was a second name
            // for the field's store and a text member a borrow of the record, on both
            // backends: replacing the record, rewriting the field or removing the element
            // showed through `t`, and writing a member through the record panicked.  Each
            // member takes `@FR-T-Cons`'s copy, which is idempotent on a literal (its members
            // were copied, or are fresh, when it was parsed).  A COPY, not the `(H-Move)`
            // above: the record keeps its members.  An element of a `vector<(…)>` arrives
            // unboxed (`{ __ref = v[i]; (member reads off __ref) }`), and its members are the
            // element record's own, so they take the same copy inside the unbox.
            self.copy_unboxed_members(code, &mut s_type);
        }
        // tuples.md T-Ref — a tuple LITERAL bound to a local that is the SOURCE OF A `&` LINK
        // (recorded in pass 1 at the link or the call) and carries a heap element is built as
        // the `__tuple<…>` RECORD a heap-tuple return and a loop variable already are, so the
        // link can name it.  Every other tuple local keeps its stack form.  Built by the
        // return path's own builder.
        if op == "="
            && let Value::Var(lhs) = to
            && matches!(code.unspan(), Value::Tuple(_))
            && let Type::Tuple(ref types) = s_type
            && crate::data::ref_tuple_is_record(types)
            && self
                .ref_linked_tuple_locals
                .contains(&(self.context, self.vars.name(*lhs).to_string()))
        {
            // The record is the LOCAL's, so its members are the local's own types wherever the
            // literal's members convert into them: a variant satisfies its enum (@FR-C-Var),
            // and `w: (integer, Entity) = (1, IceWall { … })` is the `__tuple<integer,Entity>`
            // a `&(integer, Entity)` names.  Minted from the literal it was
            // `__tuple<integer,IceWall>`, and the call was refused, as was a later
            // `w.1 = Fireball { … }` (`@FR-T-Ref-Rep`).  `f_type` is pass 1's answer: the declared
            // tuple on a first bind, the record itself on a rebind.  A member the local does
            // not accept keeps the literal's types, so the bind's own check still refuses it.
            let local: Option<Vec<Type>> = match f_type.base() {
                Type::Tuple(want) => Some(want.clone()),
                Type::Reference(d, _) if self.data.def(*d).name().starts_with("__tuple<") => Some(
                    self.data
                        .def(*d)
                        .attributes
                        .iter()
                        .map(|a| a.typedef.clone())
                        .collect(),
                ),
                _ => None,
            };
            let got = types.clone();
            // An integer member takes the local's declared width whatever the literal's: the
            // store of the value into it is the narrowing every integer store is
            // (`@FR-L-Narrow`), checked where the member is written.
            let types = match local {
                Some(want)
                    if want.len() == got.len()
                        && want.iter().zip(got.iter()).all(|(w, g)| {
                            self.can_convert(g, w)
                                || matches!(
                                    (w.base(), g.base()),
                                    (Type::Integer(_), Type::Integer(_))
                                )
                        }) =>
                {
                    want
                }
                _ => got,
            };
            let synth = self.data.tuple_def(&mut self.lexer, &types);
            if synth != u32::MAX {
                crate::typedef::lay_out_late(&mut self.data, &mut self.database, synth);
                let synth_ref = Type::Reference(synth, Deps::none());
                let w = self.vars.work_refs(&synth_ref, &mut self.lexer);
                let kt = self.data.def(synth).known_type();
                self.rewrite_tail_tuple_with_work_ref(synth, kt, w, code);
                s_type = Type::Reference(synth, Deps::frame1(w));
                // The local was typed from the literal while the RHS parsed; it IS the record
                // now, and the stack-tuple type would otherwise unbox the record back.
                self.vars
                    .set_type(*lhs, Type::Reference(synth, Deps::none()));
            }
        }
        self.assign_target = prev_target;
        self.assign_replaces = prev_replaces;
        // The count the right-hand side's literal recorded, for the detach sites below.
        let snapshot_len = std::mem::replace(&mut self.build_snapshot_len, prev_snapshot_len);
        self.amp_head = AmpHead::No;
        self.expected = prev_read_target;
        if op == "=" && !self.amp_pending {
            self.refuse_null_into_dense_head(to, &s_type);
        }
        if let Some(steps) = self.ref_tuple_whole_write(op, to, code, &s_type) {
            *code = steps;
            return Type::Void;
        }
        if self.refuse_list_unlink(op, to, code) {
            *code = Value::Null;
            return Type::Void;
        }
        self.warn_walk_or_write(op, to, code);
        self.note_slot_link(op, to, code);
        if let Some(steps) = self.slot_link_whole_write(op, to, code, &s_type) {
            *code = steps;
            return Type::Void;
        }
        // A `& vector` bind (`d = &v` / `d = &self.data`): the source is a vector lvalue
        // and the `&` opts INTO aliasing (B-Ref-Write — the write-through "north star" —
        // for a vector, which plain `d = v` deliberately does NOT give: it COPIES,
        // H-Copy).  Capture it BEFORE `amp_pending` is cleared below so the vector-copy
        // classifier is told to SHARE instead — `d` binds to the source's DbRef with no
        // deep copy and is NON-OWNING (its dep names the source, so `owns = dep.is_empty()`
        // is false and it never frees the source's store).  `d[i] = x` then writes THROUGH.
        // Asked through the `RefVar` wrapper: the ANNOTATED spelling (`pe: &vector<T> = e`)
        // arrives with `s_type` already coerced to the annotation's target, so an unpeeled
        // test saw no vector, took the whole vector COPY lowering, and still left the
        // variable carrying the annotation's `RefVar` over a value — the interpreter then
        // read the vector's buffer as a stack ref and panicked.
        let amp_source = match &s_type {
            Type::RefVar(inner) => inner.base(),
            other => other.base(),
        };
        // @FR-B-Ref-Alias is stated over ANY binding, so the set of sources whose `&` bind
        // SHARES the handle is every store-backed collection — `vectors::is_collection`,
        // which @FR-Col-Store already defines as the `is_keyed` set plus `Vector`.  Asked as
        // `matches!(source, Type::Vector(_, _))` it was a set of ONE, and the five keyed
        // kinds took the deep-copy path instead: `a = &h` gave `a` its own store and
        // `OpReplaceKeyed`-copied `h` into it, so the two were independent from the bind on
        // and a write through either was invisible to the other.  From an EMPTY collection
        // that reads as "the alias drops every append", which is what it was
        // filed as; `len` through the ALIAS is what says the append landed somewhere.
        if op == "=" && self.amp_pending {
            self.note_link(var_nr, code);
        } else if op == "=" && self.in_sandbox && self.views_reference(code) {
            self.sandbox_views.insert((self.context, var_nr));
        }
        let amp_collection_bind =
            op == "=" && self.amp_pending && crate::parser::vectors::is_collection(amp_source);
        // The VECTOR half needs one thing more, which is why it stays a separate fact: its
        // whole-value write must clear the SHARED store in place (`OpClearVector`, driven by
        // `amp_vector_locals`).  A keyed whole-value write already replaces contents rather
        // than minting, so it needs no such registration.
        let amp_vector_bind = amp_collection_bind && matches!(amp_source, Type::Vector(_, _));
        // @FR-B-Ref-Alias — record on the VARIABLE that the `&` was written at a COLLECTION
        // bind.  The IR does not carry it: `d = &cv.data` and `d = cv.data` off a BORROWED
        // base emit the same ops and BOTH alias, so nothing downstream can tell the live link
        // from the plain view that `(B-View)` may quietly copy.  The view-materialise walk
        // needs exactly that distinction to spare a link naming a whole container from its
        // own container's growth.
        //
        // A fact of its own rather than `set_amp_link`: that flag is scoped to a struct-typed
        // projection and its readers are shaped that way, so widening it would change which
        // programs the whole-record write route and the two refusals decline.  Whether a
        // collection link should ALSO reach `(B-Ref-Reshape)` — `c = &s.h; s = Host{…}` is a
        // silent downgrade the rules say to refuse — is that separate question, left open.
        // @C118 — the share copies the source's handle, so a NULL collection local is given its
        // slot first (`null_local_slot`, as a closure capture is): a slot-less null handed the
        // link nothing to append into, and the append was lost on both sides.
        if amp_collection_bind && let Value::Var(src) = *code.unspan() {
            self.pending_link_slot = self.null_local_slot(src);
        }
        if amp_collection_bind && var_nr != u16::MAX {
            self.vars.set_amp_container_link(var_nr);
            // `@FR-B-Ref-Alias`, `@FR-H-FreeTwice` — the link shares its source's store and every
            // whole-value write goes THROUGH it (`assign_writes_through`), so it never owns one:
            // a write-through `c = a` retyped it as an owner, and the scope end freed the
            // source's store under both names.  `LOFT_NO_LINK_NEVER_FREE=1` lets it free.
            if !self.first_pass && !link_never_free_off() {
                self.vars.set_skip_free(var_nr);
            }
            // @FR-Col-Group, loft#1664 — and this is the OTHER half of the question left open
            // above.  `(Col-Group)` says a record entering through one member of a linked group
            // is in every member, BY ANY WRITE ROUTE, and a `&` link is a write route:
            // `d = &p.p_data; d += [r]` reached `p_data` and never `p_look`, because
            // `record_finish` walks `other_indexes` off an (owning record, field) pair and a
            // link carries neither.  The payload binding already resolves back to its field for
            // exactly this (loft#1160); registering the link's origin in the same table gives it
            // the same route.
            //
            // It is sound here for the reason the clause above now establishes: a collection
            // link reaches `(B-Ref-Reshape)`, so it can never be quietly downgraded to a copy,
            // and the field it named at the bind is the field it still names at every write.
            // That is exactly what a MATERIALISED binding cannot promise — the
            // write, spelled against the field, could not follow the copy — so the two halves
            // had to land together or not at all.
            if let Some(held) = self.hold_group_record(code, amp_source, var_nr) {
                self.pending_link_slot.push(held);
            } else if let Some(parent) = self.field_read_parent_type(code) {
                self.vars
                    .mv_field_origin
                    .insert(var_nr, (code.clone(), parent));
            } else {
                self.vars.mv_field_origin.remove(&var_nr);
            }
            self.note_link_bind(var_nr);
        }
        // The share aliases element writes and appends, but a WHOLE-VALUE write
        // (`pe = [2, 2]`) would mint a fresh store and re-point `pe` at it, leaving the
        // source untouched with nothing said.  Name the local here so `create_vector` clears
        // the SHARED store and refills it in place instead — `@FR-B-Ref-Write`, and the
        // lowering a `&vector` PARAMETER already takes.
        if amp_vector_bind && var_nr != u16::MAX && !self.first_pass {
            let name = self.vars.name(var_nr).to_string();
            self.amp_vector_locals.insert((self.context, name));
            // @FR-B-Ref-Alias — the link is live in BOTH directions, so the SOURCE's own
            // whole-value write is the same question as the link's.  A vector link shares the
            // source's `DbRef`, and a fresh backing on either side re-points one of them: with
            // only the link registered, `q = &v; v = [7, 8, 9]` left `q` on the store `v` held
            // AT THE BIND — `len(q)` answered 2 where `v` answered 3, on both backends and
            // with nothing said.  Registering the source makes its rebuild clear
            // and refill the shared store in place, which is what every other spelling of the
            // link already does: a `&` to a struct or a text local follows a rebind through
            // `OpCreateStack`, and a link to a FIELD follows one because a field rebuild is
            // in place already.  Only a plain local source needs it — a field or an element
            // source is that in-place case.
            if let Value::Var(src) = code.unspan() {
                let src_name = self.vars.name(*src).to_string();
                self.amp_vector_locals
                    .insert((self.context, src_name.clone()));
                // The pair is one place, so record it both ways: `(I-Comp)` asks whether a
                // build reads its destination, and under `r = &a` the build `a = [for i in
                // 0..r.len() { r[i] }]` reads it without naming it.
                let link_name = self.vars.name(var_nr).to_string();
                self.amp_vector_link_partners
                    .entry((self.context, link_name.clone()))
                    .or_default()
                    .push(src_name.clone());
                self.amp_vector_link_partners
                    .entry((self.context, src_name))
                    .or_default()
                    .push(link_name);
            }
            // `pe: &vector<T> = e` IS `pe = &e` (@PLN87 #2), and a vector link is the SHARED
            // `DbRef` rather than a stack deref — so both spellings give the variable the
            // same vector type.  Kept as `RefVar(vector<T>)` the annotation described a link
            // the bind never built, and every read went through a deref that had nothing
            // behind it.
            if let Type::RefVar(inner) = self.vars.tp(var_nr).clone() {
                self.change_var_type(var_nr, &inner);
            }
            if let Type::RefVar(inner) = s_type.clone() {
                s_type = *inner;
            }
        }
        // @PLN130 F9 step 2 — track whether the `&` finds a lowering below.  A STRUCT-typed
        // projection (`c = &v[0]`, `c = &o.inner`) finds none: it is already a VIEW under
        // B-View, so both spellings emit byte-identical IR and the `&` was dropped as
        // redundant.  It stopped being redundant when F2 made a view MATERIALISE on a
        // reshape — from then on `&` also says *"and do not silently copy it"*.
        let mut amp_unlowered = op == "=" && self.amp_pending && !amp_collection_bind;
        // @PLN87 L1 / #2 — a local `&`-binding to a SCALAR lvalue (`b = &a` or
        // `b: &integer = a`) makes `b` a LIVE reference to the source's stack slot:
        // lower it to `b: &T = OpCreateStack(a)` — the SAME stack-ref mechanism a `&T`
        // parameter uses, so reading (L1) and writing (L2) `b` deref to `a`'s slot.
        // `amp_pending` is set by the prefix `&` (`b = &a`) OR the typed-annotation
        // `&` (`b: &integer = a`); we gate on the SOURCE var's actual type (`s_type`
        // is coerced to the RefVar target in the annotated form).  A non-scalar source
        // keeps the single-indirect view from P1; a non-`Var` source is a later rung.
        if op == "=" && self.amp_pending {
            if let Value::Var(src) = code.unspan() {
                self.note_linked_local(*src);
            }
            self.note_dense_head_link(var_nr, code);
            // C18 step 3 — a local that keeps its frame slot cannot share a link with a field.
            if !self.first_pass
                && let (Value::Var(link), Value::Var(src)) = (to.unspan(), code.unspan())
            {
                self.refuse_mixed_head_link(*link, *src);
            }
            // C18 step 3 — a link to a head-node local is a field link: pass 1 typed it as a
            // link to a variable, before the local had its head node.
            if !self.first_pass
                && var_nr != u16::MAX
                && self.head_cell_of(code).is_some()
                && matches!(self.vars.tp(var_nr).base(), Type::RefVar(_))
            {
                self.vars.set_type(var_nr, Type::Unknown(0));
            }
            // Through `base()`: a nullable source reaches the `&` lowering like its non-null
            // twin — and is then DECLINED there (`ref_var_type`), loudly.  Asked bare, the `?`
            // fell past every arm below and the `&` was silently a copy: `p = 7` left
            // `x: integer?` unchanged on both backends (`@FR-B-Ref-Reshape`: loft declines a
            // link it cannot honour, it never downgrades it to a copy).
            // The shared predicate, which counts a value enum: `(T-Ref-El)` names it a scalar
            // tuple element, and its slot and store place are one byte read and written with
            // the enum ops, so it links like any other scalar.
            let is_scalar = crate::data::is_scalar;
            // L1 / #2 — a scalar stack LOCAL source (`b = &a` / `b: &T = a`).
            // L5 — a HEAP whole-value source (`p = &o`, `o: Reference`): a NON-OWNING
            // alias of the source's record.  A heap local COPIES on `p = o` (value type),
            // so the `&` makes `p` share `o` instead.  Both lower to `OpCreateStack(src)`
            // — a reference to `src`'s slot, the SAME stack-ref a `&T` PARAMETER uses
            // (interp: `GetStackRef` deref; native: the record DbRef by value, the #257
            // alias shape).  A heap source additionally marks `p` non-owning (skip_free):
            // `o` frees the record, not the alias.
            // A TUPLE local joins the scalars here rather than the heap sources below:
            // it lives in the frame, so `OpCreateStack` gives exactly the stack ref a
            // `&(…)` PARAMETER is already handed at its call site, and the element ops
            // read it at the same `(ref, offset)` pair.  Without this arm the `&` reached
            // no lowering at all — `b = &a` silently COPIED the tuple (B-Ref-Alias says
            // it must LINK), and `b: &(integer, integer) = a` typed `b` as a reference
            // over a value, so the interpreter read an element as a store index and
            // `--native` handed the user a raw compile error (D-tup-2).
            // @FR-B-Ref-Uniform — the link is carried by the TYPE, and the source's type
            // kind does not narrow which sources may have one: a `&` local bind takes the
            // SAME `RefVar(τ)` + `OpCreateStack(src)` form for every τ the `&` PARAMETER
            // channel already carries (calls.md F-ParamRef), TEXT and VECTOR included.
            // Asked for `Reference | Tuple` alone, a TEXT source reached no lowering at
            // all: the `&` was dropped and the bind COPIED, so neither a read nor a write
            // crossed the link, and the annotated spelling (`pc: &text = c`) typed the
            // variable as a link over a value and read the buffer as a stack ref.
            // A VECTOR source keeps the DbRef share below — it aliases the
            // element writes and the appends already — and only its whole-value write
            // needs the link.  A STRUCT-ENUM source is a heap record like a struct's, and the
            // `&` parameter carries it; left out of this list its local `&` was dropped and
            // the bind copied, so `c = &n; c = Sq {…}` left `n` alone (loft#1836).  A LOCAL
            // link only: a `reference<E>` field or element given `&e` holds the record, as it
            // always has (`1579-…`).
            // `@FR-B-Ref-Lvalue` — a link to a text PARAMETER links its owned copy, as a write
            // to it does: the parameter itself is the caller's borrowed view (loft#2422).
            // Both spellings, `c = &t` and `c: &text = t`, reach here; pass 1 promotes, and
            // pass 2 reads the name as the copy.
            let const_link_decl = self.in_const_decl || self.declaring_const == var_nr;
            if let Some((setup, call, tail)) = Self::peel_place_ref_call(code) {
                if !self.first_pass
                    && var_nr != u16::MAX
                    && !const_link_decl
                    && self.call_is_const_place_ref(&call)
                {
                    let name = self.vars.written_name(var_nr).to_string();
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot bind mutable link '{name}' to a `const &` return place — \
                         declare `const {name} = &…` or copy without `&`"
                    );
                }
                self.pending_link_slot.extend(setup);
                *code = tail;
            } else if !self.first_pass
                && var_nr != u16::MAX
                && !const_link_decl
                && self.call_is_const_place_ref(code)
            {
                let name = self.vars.written_name(var_nr).to_string();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Cannot bind mutable link '{name}' to a `const &` return place — \
                     declare `const {name} = &…` or copy without `&`"
                );
            }
            if self.first_pass
                && let Value::Var(p) = *code.unspan()
                && p < self.vars.count()
                && self.vars.is_argument(p)
                && matches!(self.vars.tp(p).base(), Type::Text(_))
            {
                *code = Value::Var(self.promote_text_param(p));
            }
            let stack_src = match *code.unspan() {
                // `@FR-L-CapHeap` — a captured record is read out of the closure on pass 2, so
                // the link is a view of that record, as a link to a field of it is.
                Value::Var(src) if self.is_captured_record(src) => {
                    // One that may be null can get another record, by its name or through the
                    // link: it is one variable for both, as one the closure writes whole is.
                    if matches!(self.vars.tp(src), Type::Optional(_)) {
                        let name = self.vars.name(src).to_string();
                        self.linked_captures.insert((self.context, name));
                        self.note_captured_rebind(src, "=");
                    }
                    None
                }
                Value::Var(src)
                    if is_scalar(self.vars.tp(src))
                        || matches!(
                            self.vars.tp(src).base(),
                            Type::Reference(..)
                                | Type::Tuple(_)
                                | Type::Text(_)
                                | Type::Function(..)
                        )
                        || (var_nr != u16::MAX
                            && matches!(self.vars.tp(src).base(), Type::Enum(_, true, _)))
                        // `(F-Order)` — a local of a type declared below links as it will
                        // once the type is known, or pass 2 reads the link as a retype.
                        || (self.first_pass && self.names_undeclared_type(self.vars.tp(src))) =>
                {
                    Some(src)
                }
                _ => None,
            };
            // L3 / L4 — a scalar HEAP-place source: a vector ELEMENT (`c = &v[0]`) or a
            // struct FIELD (`r = &s.x`).  Both lower to a scalar value-read
            // `OpGet*(<base>, fld)`; the place's DbRef is:
            //   element — the inner `OpGetVector`/`OpVectorRef` accessor itself
            //             (`OpGet*(OpGetVector(v,..), 0)` → strip to the inner)
            //   field   — `OpGetField(<base>, fld)`, the record at the field's offset.
            // Bind `c`/`r` to that ref; reads/writes deref it the same as L1/L4.
            // tuples.md T-Ref — the source of a `&(…)` link with a heap element must be a
            // record; say so for pass 2's bind (see `ref_linked_tuple_locals`).
            if let Some(src) = stack_src
                && let Type::Tuple(elems) = self.vars.tp(src)
                && crate::data::ref_tuple_is_record(elems)
            {
                let name = self.vars.name(src).to_string();
                self.ref_linked_tuple_locals.insert((self.context, name));
            }
            let heap_ref = if stack_src.is_none() && is_scalar(&s_type) {
                self.scalar_place_ref(code)
            } else {
                None
            };
            // @PLN167 C1 — a text FIELD or ELEMENT (`t = &o.s`, `t = &a[0]`): the STORE kind of
            // a text link.  It holds the slot's `DbRef`, the place `scalar_place_ref` gives a
            // scalar, and every later mention of the link is parsed as that field
            // (`Parser::store_text_link_place`).  The annotated spelling (`t: &text = o.s`)
            // arrives with `s_type` already the link type, hence the peel.
            let text_place_ref = if stack_src.is_none()
                && heap_ref.is_none()
                && matches!(
                    if let Type::RefVar(inner) = s_type.base() {
                        inner.base()
                    } else {
                        s_type.base()
                    },
                    Type::Text(_)
                )
                && self.is_text_place(code)
            {
                self.scalar_place_ref(code)
            } else {
                None
            };
            // `c = &b` where `b` is itself a link: `c` takes the link `b` holds — a re-point on a
            // reassignment (`@FR-B-Ref-Repoint`), a link copy on a first bind.  Spelled
            // `OpVarRef(b)` so it cannot be read as `c = b`, which writes `b`'s value through `c`
            // (`@FR-B-Ref-Write`); as one IR the two meant one thing to each backend
            // (`formal/binding.md` D-bind-41).
            // A COLLECTION source is not a link copied: a `&vector` / `&hash` PARAMETER names
            // the caller's handle, and a link to it SHARES that handle, the lowering
            // `amp_collection_bind` takes (`@FR-B-Ref-Alias`).  Copied as a link, both spellings broke.
            let link_src = match *code.unspan() {
                Value::Var(src)
                    if matches!(self.vars.tp(src).base(), Type::RefVar(_))
                        && !amp_collection_bind =>
                {
                    Some(src)
                }
                // A store-kind text link is parsed as its field, so `c = &t` arrives in that
                // spelling rather than as `Var(t)`.
                _ => self.store_text_link_of(code),
            };
            // `@FR-B-Ref-Lvalue` — a MEMBER of a tuple LOCAL is an lvalue (`t.0 = 5` assigns it),
            // so it is a place a link names, as a field or an element is: `c = &t.0`.  The link
            // is the tuple's frame slot at the member's offset (`OpCreateStack(TupleGet(t, i))`),
            // and the tuple must outlive it like any linked local.
            let member_src = match *code.unspan() {
                Value::TupleGet(t, i)
                    if matches!(self.vars.tp(t).base(), Type::Tuple(_))
                        || matches!(self.vars.tp(t).base(), Type::RefVar(inner)
                            if matches!(inner.base(), Type::Tuple(_))) =>
                {
                    Some((t, i))
                }
                _ => None,
            };
            if let Some((t, i)) = member_src {
                amp_unlowered = false;
                self.record_heap_member_link(t, i);
                // A link to a text member of a by-value PARAMETER can write it: the parameter
                // takes its owned copy first (`@FR-F-ParamTuple`), and on this pass the link names it.
                let mut t = t;
                if let Type::Tuple(elems) = self.vars.tp(t).base()
                    && elems
                        .get(i as usize)
                        .is_some_and(|e| matches!(e.base(), Type::Text(_)))
                    && let Some(shadow) = self.promote_written_tuple_param(t)
                {
                    t = shadow;
                }
                match self.linkable_tuple_member(t, i) {
                    Ok(elem) => {
                        self.vars.record_amp_link(var_nr, t);
                        *code = self.cl("OpCreateStack", &[Value::TupleGet(t, i)]);
                        s_type = if var_nr != u16::MAX && self.vars.is_annotated(var_nr) {
                            if matches!(self.vars.tp(var_nr), Type::RefVar(_)) {
                                Type::RefVar(Box::new(elem))
                            } else {
                                elem
                            }
                        } else {
                            self.ref_var_type(elem)
                        };
                    }
                    Err(elem) => self.refuse_tuple_member_link(t, &elem, i),
                }
            } else if let Some(src) = link_src {
                amp_unlowered = false;
                // `@FR-O-Borrow-Scalar` — the link this one copies must live as long, and the
                // place behind it with it: the slot allocator follows the chain from the
                // record on each target.  Unrecorded, `x = 250; c = &x; d = &c` let a later
                // local take `x`'s slot once `c` was last named, and the interpreter read
                // the usurper's value through `d` while native answered 250.
                self.vars.record_amp_link(var_nr, src);
                if self.vars.is_store_text_link(src) {
                    self.bind_text_link_kind(var_nr, true);
                } else if matches!(self.vars.tp(src).base(), Type::RefVar(inner) if matches!(inner.base(), Type::Text(_)))
                {
                    self.bind_text_link_kind(var_nr, false);
                }
                *code = self.cl("OpVarRef", &[Value::Var(src)]);
                s_type = self.vars.tp(src).clone();
            } else if let Some(src) = stack_src {
                amp_unlowered = false;
                // @PLN167 decision 1 — a `&` names this local, so a narrow one holds its
                // field encoding from here on (`Variable::linked_narrow`).
                self.vars.set_linked_narrow(src);
                // `@FR-B-Ref-Lvalue` — and the local it names must outlive the link, which
                // the slot allocator can only know from a record of the pair.  A HEAP inner
                // publishes it below as a dep; a SCALAR one owns no store and carries none,
                // so it is recorded here for both.
                self.vars.record_amp_link(var_nr, src);
                if matches!(self.vars.tp(src).base(), Type::Text(_)) {
                    self.bind_text_link_kind(var_nr, false);
                }
                let mut inner = self.vars.tp(src).clone();
                // tuples.md T-Ref — a linked tuple local with a heap element is the
                // `__tuple<…>` record.  On pass 1 its bind has not been rewritten yet (the fact
                // was recorded a moment ago), so derive the link's type from the record the
                // bind WILL build, or an annotated `c: &(…) = a` disagrees with itself.
                if let Type::Tuple(elems) = &inner
                    && crate::data::ref_tuple_is_record(elems)
                {
                    let elems = elems.clone();
                    let d = self.data.tuple_def(&mut self.lexer, &elems);
                    if d != u32::MAX {
                        inner = Type::Reference(d, Deps::none());
                    }
                }
                // Every HEAP inner — a record, a text buffer, a vector — makes the link
                // NON-OWNING: the borrow fact rides `deps` (@FR-O-Borrow), so the source
                // frees its store and the link frees nothing.  A scalar inner carries no
                // `Deps` slot and owns no store, so there is no free decision to derive.
                let is_ref = matches!(
                    inner.base(),
                    Type::Reference(..) | Type::Enum(_, true, _) | Type::Text(_)
                );
                // @C118 — the slot a null collection local needs before a link can share it.
                let mut ls = self.null_local_slot(src);
                let create = self.cl("OpCreateStack", &[Value::Var(src)]);
                *code = if ls.is_empty() {
                    create
                } else {
                    ls.push(create);
                    Value::Insert(ls)
                };
                // @PLN85 D-own-5 — the borrow fact rides `deps` (O-Borrow), not a
                // side-flag: a heap whole-value alias (`p = &o`, L5) is NON-OWNING
                // because its type deps name the source, and the free suppression
                // derives from `owns = dep.is_empty()` (`scopes::get_free_vars`) —
                // the same read every other borrow uses (this replaced the
                // `set_skip_free(var_nr)` side-channel).  A scalar inner carries
                // no `Deps` slot (`depending` is the identity there), which is
                // consistent: a scalar `&` binder owns no store, so there is no
                // free decision to derive.
                let linked = if is_ref { inner.depending(src) } else { inner };
                // An ANNOTATED binding was already gated when the annotation was parsed —
                // and that is the site that has to hold it, because a `&(…) = <not a
                // variable>` never reaches this lowering at all.  Here the gate covers the
                // other spelling, `b = &a`, whose element types nothing has looked at yet.
                // …and a declined annotation (`r: &integer? = x`) left the binding PLAIN, so
                // the seam keeps it plain too rather than reporting the same link twice.
                s_type = if var_nr != u16::MAX && self.vars.is_annotated(var_nr) {
                    if matches!(self.vars.tp(var_nr), Type::RefVar(_)) {
                        Type::RefVar(Box::new(linked))
                    } else {
                        linked
                    }
                } else {
                    self.ref_var_type(linked)
                };
            } else if let Some(eref) = text_place_ref {
                amp_unlowered = false;
                self.bind_text_link_kind(var_nr, true);
                *code = eref;
                // The link says what the place holds, its `?` included (`@FR-N-Shape`).
                let text = if let Type::RefVar(inner) = s_type.base() {
                    inner.as_ref().clone()
                } else {
                    s_type.clone()
                };
                s_type = Type::RefVar(Box::new(text));
            } else if let Some(eref) = heap_ref {
                amp_unlowered = false;
                // `c`/`r` holds the field/element DbRef; interp reads/writes it via the
                // uniform RefVar deref (`OpGet*/OpSet*(c,0)`), and native keys its
                // pointer construction off this `OpGetField`/`OpGetVector` value — so no
                // per-variable flag is needed and the link survives an IR snapshot.
                // A NULLABLE scalar place links like its non-null twin:
                // `Optional(τ)` shares `τ`'s storage, so the same `OpGet*/OpSet*(c, 0)`
                // deref serves it and the null rides the slot's own sentinel.  This site
                // used to decline it (D-bind-17).
                *code = eref;
                s_type = Type::RefVar(Box::new(s_type));
            }
        }
        // `@FR-B-Ref-Lvalue` — a link to a heap PLACE (a vector element, a struct field) is that
        // place's record VIEW, a `&` spelling and an annotated one alike: `b: &P = v[1]` IS
        // `b = &v[1]`, as `pe: &vector<T> = e` is `pe = &e` above.  Kept as the annotation's
        // `RefVar` over the bare `DbRef`, every read went through a deref with nothing behind
        // it — the write was lost on the interpreter, a field panicked, and `--native` did not
        // compile.  A tuple place arrives read WITH its address (`tuple_unbox`), and the link
        // names that record (`@FR-T-Ref-Src`).  A captured record is read out of the closure
        // (`@FR-L-CapHeap`), and pass 1, which met it as a variable, typed the link as one's.
        let mut place_linked = false;
        if amp_unlowered {
            let place = Self::stored_tuple_dest(code).unwrap_or_else(|| code.clone());
            let record = match (self.vars.tp(var_nr).clone(), s_type.base()) {
                (Type::RefVar(inner), _)
                    if var_nr != u16::MAX
                        && matches!(inner.base(), Type::Reference(..) | Type::Enum(_, true, _)) =>
                {
                    Some(*inner)
                }
                (_, Type::Tuple(elems)) if crate::data::ref_tuple_is_record(elems) => {
                    let elems = elems.clone();
                    let d = self.data.tuple_def(&mut self.lexer, &elems);
                    (d != u32::MAX).then(|| Type::Reference(d, Deps::none()))
                }
                _ => None,
            };
            if let Some(record) = record
                && !matches!(*place.unspan(), Value::Var(v) if !self.is_captured_record(v))
                && (place.is_place_read(&self.data) || self.reads_a_capture_whole(&place))
                && let Some(root) = place.base_var()
            {
                let view = record.base().clone().depending(root);
                if var_nr != u16::MAX {
                    // Pass 1 typed the variable from the stack read or the annotation; it IS the
                    // place's record now, as the literal builder's linked local is.
                    self.vars.set_type(var_nr, view.clone());
                }
                *code = place;
                s_type = view;
                place_linked = true;
            }
        }
        // @C186, `@FR-B-Ref-Repoint` — a `&` bind of a variable that IS a record link re-points it, and
        // the bind must lower to a link of the kind it holds.  A keyed element (`&h[k]`, a
        // hash, sorted or index lookup) lowers to no link of a variable's kind: left to fall
        // through, the bind was a whole write INTO the place the link named, which installed
        // the element's own record there — `p = &l; p = &h["k"]` made `l` the element and
        // released it twice.  Refused, as a re-point between a variable and a field or a
        // vector element already is.
        if amp_unlowered
            && !place_linked
            && !self.first_pass
            && var_nr != u16::MAX
            && matches!(code.unspan(), Value::Call(d, _) if self.data.def(*d).name() == "OpGetRecord")
            && matches!(self.vars.tp(var_nr).base(), Type::RefVar(inner)
                if matches!(inner.base(), Type::Reference(..) | Type::Enum(_, true, _)))
            && !crate::keys::env_set("LOFT_NO_RECORD_LINK_KIND")
        {
            let name = self.vars.name(var_nr).to_string();
            diagnostic!(
                self.lexer,
                Level::Error,
                code = "record-link-kind",
                "`{name}` links a record of another kind of place, so it cannot also link this \
                 one — a link to a variable and a link to an element of a keyed collection are \
                 different places to a link. Use a second link for it"
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("bind a second `&` link for the element: `{name}_elem = &…`"),
                condition: Some(
                    "both places are wanted: a link keeps the kind of place it was first bound \
                     to (a record variable, a field or vector element, or an element of a keyed \
                     collection), so one link cannot serve both"
                        .to_string(),
                ),
                edit: None,
                concept: "references",
                concept_ref: "@F21",
            });
        }
        // What is left of a tuple `&` here names no place — a literal, a call result: there is
        // nothing to link, and `@FR-B-Ref-Reshape` declines rather than downgrade the link to a
        // copy (`@FR-T-Ref-Src`).  A copy is the SILENT alternative: `b.0 = 9` would write it
        // while the source stands, with both backends agreeing (D-tup-2).
        if amp_unlowered
            && matches!(
                s_type.base(),
                Type::Tuple(_) | Type::RefVar(_) if matches!(
                    if let Type::RefVar(ref i) = *s_type.base() { i.base() } else { s_type.base() },
                    Type::Tuple(_)
                )
            )
        {
            if !self.first_pass {
                self.refuse_tuple_value_link();
            }
            // The refusal is the one diagnostic: an annotated link keeps its declared type, so
            // the bind is not reported a second time as a retype.
            if var_nr != u16::MAX && matches!(self.vars.tp(var_nr).base(), Type::RefVar(_)) {
                s_type = self.vars.tp(var_nr).clone();
            }
        }
        // @PLN130 F9 step 2 — the `&` reached no lowering, so record it on the VARIABLE:
        // the IR is about to lose it entirely.  A marker rather than `Type::RefVar` on
        // purpose — RefVar would re-route every read and write through the double
        // indirection parameters use, paying on every access to carry a compile-time
        // fact, which is exactly what loft's own advice warns about for a redundant `&`
        // param.  INERT: nothing reads it yet (step 3, the refusal, is what will).
        //
        // Through `base()`: a `&` onto a KEYED point lookup (`c = &s[30]`) sources an
        // `Optional(Reference(E))` once `@FR-Col-Lookup` gives the lookup its `?`,
        // and the bare spelling answered no — so the marker was never set and
        // every `is_amp_link` reader downgraded the link to a copy in silence.  Measured:
        // `c = &s[30]; c.key = 5` fell from `B-Ref-Reshape`'s REFUSAL to the copy-out
        // advice, which is @PLN130 F9's explicit "the alternative is not a lesser `&`, it
        // is a SILENT one" — the write stopped reaching `s` and the `&` said nothing.  The
        // marker is what the four reshape refusals gate on (`scopes.rs::is_amp_link`, the
        // rekey arm in `note_key_field_write`), so ONE unpeeled test silenced all of them
        // for keyed views while the vector views they are usually written against passed.
        if amp_unlowered
            && var_nr != u16::MAX
            && matches!(s_type.base(), Type::Reference(..) | Type::Enum(_, true, _))
        {
            self.vars.set_amp_link(var_nr);
            if !self.first_pass && s_type.is_optional() && self.place_is_dense(code) {
                self.vars.set_dense_link(var_nr);
            }
            // `@FR-Col-Assign` — a link to an element of a keyed collection: its place sits
            // under the key it was looked up by.
            if matches!(code.unspan(), Value::Call(d, _) if self.data.def(*d).name() == "OpGetRecord")
            {
                self.vars.set_keyed_link(var_nr);
            }
            let view = s_type.clone();
            self.bind_slot_link(var_nr, code, &view);
            self.repoint_slot_param(var_nr, code);
        }
        // `amp_pending` is a one-shot per binding — clear it here so a `&` that did
        // NOT take the scalar-reference path (a heap `&`-view, a non-`Var` source, an
        // already-reported error) cannot leak the flag into the NEXT statement and
        // wrongly turn `y = scalarvar` into a reference.
        self.amp_pending = false;
        // @PLN85 poison-green — a fn-ref FIELD READ bound to a local
        // (`c = k.cb`) is a BORROWED fn-ref: its closure half points at the
        // base struct's child record, OWNED by the struct.  Without the mark,
        // `get_free_vars`' Function arm frees the closure through the alias at
        // scope exit ("fn-ref variables OWN their closure store") — freeing
        // the CALLER's record; the next `k.cb` read hit poisoned memory
        // (d_nr = 0xDEADBEEF, the issue_313 cross-fn shape).  `skip_free` is
        // the established borrowed-fn-ref carrier (the vector-element read
        // path marks its `__fn_ref_tmp` the same way).  Only a field that holds no closure
        // record reaches here: a bind of one that does is refused at the read
        // (`@FR-L-FieldCall`).
        if op == "="
            && var_nr != u16::MAX
            && !self.first_pass
            && matches!(&s_type, Type::Function(..))
            && matches!(code.unspan(), Value::Block(b) if b.name == "fn_ref_field_read")
        {
            self.vars.set_skip_free(var_nr);
        }
        // loft#1585 — the same for a generator handle read out of a field or an element
        // (`h = t.g`, `h = tasks[i]`): a VIEW of a member (`(B-View)`, `(H-View-Drop)`), so
        // advancing it advances the container's generator and the container alone releases
        // the frame.  Without the mark the local's scope end freed the frame under the
        // container, whose next advance answered exhausted.  A local given a handle of its
        // own elsewhere — on another assignment, or on another arm of this one — keeps the
        // mark here and has it lifted by the scope pass, which tracks it per path.
        if op == "="
            && var_nr != u16::MAX
            && matches!(s_type.base(), Type::Iterator(..))
            && crate::scopes::handle_rhs_kinds(code, &self.data).0
        {
            self.vars.set_skip_free(var_nr);
        }
        if amp_vector_replace
            && (matches!(code, Value::Insert(_))
                || (matches!(code, Value::Block(_))
                    && self.value_writes_into(code, &Value::Var(var_nr))))
        {
            // An operand after the literal that reads the destination (`walls = [9] + walls`)
            // is read into a copy ahead of the clear (`@FR-B-Ref-Write`): read after it,
            // `[9] + walls` gave `[9, 9]`.
            let copies = self.copy_out_destination_reads(code, f_type, var_nr);
            let clear = self.cl("OpClearVector", &[Value::Var(var_nr)]);
            // After the build's snapshot of the destination, when it took one
            // (`build_snapshot_len`): the clear is the detach the snapshot must precede, as
            // `create_vector` places it — ahead of the snapshot, the build reads its own
            // emptied destination (`(I-Comp)`).
            *code = match code {
                Value::Insert(ls) if snapshot_len > 0 && snapshot_len <= ls.len() => {
                    let mut ls = std::mem::take(ls);
                    ls.insert(snapshot_len, clear);
                    Value::Insert(ls)
                }
                _ => Value::Insert(vec![clear, code.clone()]),
            };
            if !copies.is_empty()
                && let Value::Insert(ls) = code
            {
                ls.splice(0..0, copies);
            }
        }
        // POISON an errored whole-RHS that resolves to `Unknown` (pass 2)
        // so the assigned variable doesn't cascade.  In the final pass an Unknown
        // whole-RHS is always an unresolved-name error — an undefined variable
        // (`p = qqq`), an undefined function (`p = nofn(1)`), or an unknown
        // struct (`p = Plyer {…}`, already `Never` via the construction).  The
        // root error is reported (by `known_var_or_type` / the call resolver /
        // the type lookup); leaving the variable `Unknown` makes every downstream
        // use (`p.name`, the `{p.name}` format string, the post-parse sweep)
        // re-report — an 8-9 error pileup ending in a format-string fatal.
        // `Never` makes it the silent poison.  Pass 1 defers, and a forward ref
        // resolves to a concrete type in pass 2, so its RHS is not `Unknown`
        // there; a partly-bad RHS that still types (`p = qqq + 1` → integer) is
        // not unknown, so it is untouched.
        let poison = !self.first_pass && s_type.is_unknown();
        // Check the RHS for unresolved variables — but NOT when `code` IS the
        // assignment target: a failed struct construction / call leaves its
        // discarded target `Var(var_nr)` as `code`, and re-validating it reports
        // the spurious "Unknown variable '<target>'" (the cascade tail).  A
        // genuine RHS variable (`p = qqq`) has `code != Var(var_nr)`, so its real
        // "Unknown variable 'qqq'" still fires.
        let code_is_target = matches!(code, Value::Var(c) if *c == var_nr);
        let skip_rhs_check = matches!(s_type, Type::Never) || (poison && code_is_target);
        if !skip_rhs_check && self.known_var_or_type(code, &rhs_pos) {
            // The name is reported; left in `code` it is the statement's value too, and a
            // lowering that keeps it there (a vector field's) had `expression()` report it a
            // second time at the statement's start.
            *code = Value::Null;
            s_type = Type::Never;
        }
        if poison {
            s_type = Type::Never;
        }
        if let Type::Rewritten(tp) = s_type {
            s_type = *tp;
        }
        // @FR-N-Store / @FR-N-Join — a bare `null` written to a LOCAL is the same store a `τ?`
        // is, and takes the same two arms the `τ?` takes further down: a DECLARED local keeps
        // its type and asks the store face (a warning at full width, the local then holds the
        // null; an error at a narrow one), an INFERRED one widens to `τ?` through
        // `change_var_type`'s join arm.  Left as `Null`, it met `change_var_type`'s "cannot
        // hold both" refusal — the one position a bare `null` was refused at full width, and
        // the inferred `x = 5; x = null` refused where `(N-Join)` widens.  A narrow inferred
        // integer is left to that refusal: its join with `null` has no width of its own.
        if s_type == Type::Null
            && op == "="
            && var_nr != u16::MAX
            && self.vars.exists(var_nr)
            && matches!(to.unspan(), Value::Var(vn) if *vn == var_nr)
            && !self.vars.is_nullable_text_buffer(var_nr)
            && !matches!(
                f_type,
                Type::Optional(_) | Type::RefVar(_) | Type::Null | Type::Void | Type::Never
            )
            && !f_type.is_unknown()
            && (Self::is_non_null_scalar(f_type)
                || crate::data::is_dbref(f_type)
                || matches!(f_type, Type::Enum(_, false, _)))
        {
            if self.author_declared(var_nr) {
                let what = format!(
                    "{} `{}`",
                    if self.vars.is_argument(var_nr) {
                        "the parameter"
                    } else {
                        "the local"
                    },
                    self.vars.name(var_nr)
                );
                self.convert_store(code, &Type::Null, f_type, &what, rhs_at.as_ref());
                s_type = f_type.clone();
            } else if !Self::nstore_narrow(f_type, false) {
                // The join is the local's OWN type made nullable.  `f_type` is the type of a
                // READ of the local, which names the local as the place it reads; carried into
                // the local's type that dep makes it a borrower of itself, and nothing
                // releases what such a local holds.
                let joined = Type::optional(self.vars.tp(var_nr).clone());
                self.convert_store(
                    code,
                    &Type::Null,
                    &joined,
                    "the assignment target",
                    rhs_at.as_ref(),
                );
                s_type = joined;
            }
        }
        // Convert untyped null to typed null for scalar assignments (not collections).
        // `is_dbref`, not a spelled list: the list this used to carry named six heap kinds
        // and not `spatial` or `trie`, so `g.sp = null` took the SCALAR sentinel path —
        // found when @FR-N-Store's one home started asking here.  The store face asks the bare-null half
        // for the scalar slot; a HEAP slot's `= null` is asked where it LOWERS, which is the
        // only place the five things that spelling can mean are told apart
        // (`Parser::copy_ref`).
        // A `&` link to a record is no scalar slot either: a whole `null` through it is refused
        // as a retype of the link (`Variables::change_var_type`), so there is no store to warn
        // about — and pass 1 refuses it before this pass runs when the record is declared above
        // (`(F-Order)`).
        if s_type == Type::Null
            && op == "="
            && !crate::data::is_dbref(f_type)
            && !matches!(f_type.base(), Type::RefVar(inner) if crate::data::is_dbref(inner))
        {
            // loft#1616 — a `text?` local promoted to a hidden `&text` work buffer keeps its `?`
            // (`@FR-N-Shape`): the store is converted against the NULLABLE slot it is, which
            // lowers `null` to the sentinel without reporting an `@FR-N-Store` breach.
            let slot = if var_nr != u16::MAX
                && self.vars.exists(var_nr)
                && self.vars.is_nullable_text_buffer(var_nr)
            {
                Type::optional(f_type.clone())
            } else {
                f_type.clone()
            };
            self.convert_store(
                code,
                &Type::Null,
                &slot,
                "the assignment target",
                rhs_at.as_ref(),
            );
        }
        if var_nr == u16::MAX && !skip_validate {
            // Use the LHS target's parent type saved BEFORE the RHS parse — the RHS
            // parse above overwrites `parent_tp` (to the RHS's last field-access type),
            // which made a write like `arr[i] = … + e.const_field` falsely resolve to
            // the RHS struct and flag its const/key field, a false positive.
            // `skip_validate` is set when the F2 place-once hoist already validated the
            // ORIGINAL place (the hoist rewrites `to` to a temp, hiding its const base).
            self.validate_write(to, &lhs_parent_tp, op);
        }
        // materialise a collection iterator (e.g. v[a..b] slice) into a vector
        // variable.  CO1.3c: the original "second type Null = coroutine, skip"
        // heuristic was wrong — `parse_vector_index` also returns
        // `Iterator<T, Null>` for slices, and slice → vector is exactly the
        // case we want to materialise.  Instead detect coroutine iters
        // structurally: a coroutine `yield`-driven iter does NOT carry a
        // `Value::Iter(_, _, Block(_), _)` shape — its `next` is the
        // resume-call.  Materialise only when the `next` is a Block (the
        // slice / range / collection-iteration shape).
        // `@FR-Slice-Value` — a slice reached through a block's TAIL (`b = { src[1..3] }`) is
        // the fresh vector the bare spelling binds.  The routes below recognise only a bare
        // `Value::Iter`, so the block's iterator reached the scopes pass outside the loop its
        // `break` belongs to — an internal compiler error on both backends, as was the
        // `if`-arm spelling.  Materialised through the one home for the
        // coercion, it binds as any vector does.
        // `@FR-B-Ref-Uniform` — a `&vector` destination takes a bare slice the same way: its `=`
        // is a whole-value write-back (below), so the slice is first the fresh vector it binds.
        // The bare-slice routes below admit only a vector-typed destination, and `v = v[1..3]`
        // through a `&vector<T>` parameter, the cure a parameter's refusal prints, was refused
        // as a type change to `iterator<T>`.
        // A destination that holds a CURSOR takes none of these: the slice is refused there.
        if op == "=" && self.slice_as_cursor(code, &s_type, f_type) {
            return Type::Void;
        }
        let link_dest = matches!(f_type.base(), Type::RefVar(_))
            && matches!(f_type.peel_link(), Type::Vector(..));
        if op == "="
            && (!matches!(code, Value::Iter(..)) || link_dest)
            && Self::slice_shaped(code)
            && let Type::Iterator(elm, ..) = s_type.base().clone()
        {
            let want = Type::Vector(elm, Deps::none());
            let is_tp = s_type.clone();
            // `@FR-O-Detach` — the slice's buffer is emptied before its bounds are read, and in
            // a loop that buffer may be the destination's store (`snapshot_replaced_local`).
            let outer = (self.assign_target, self.assign_replaces);
            if let Value::Var(v) = to {
                (self.assign_target, self.assign_replaces) = (*v, true);
            }
            if let Some(vt) = self.iterator_as_vector(code, &is_tp, &want) {
                s_type = vt;
            }
            (self.assign_target, self.assign_replaces) = outer;
        }
        // Materialisable iter detection — by IR shape, NOT by s_type.  The
        // `s_type` is the type the RHS *evaluates to*, but parse_operators
        // may silently convert `Iterator<T>` to `Vector<T>` when the LHS
        // expects a vector (`+=` case especially) — leaving `code` as the
        // raw iter IR even though s_type now claims Vector.  We trust the
        // IR shape: a `Value::Iter` with a `Block` next is the
        // slice / range / collection-iter shape we can materialise into a
        // vector via the per-element record-allocator loop.  Coroutine
        // iters have a different `next` shape (resume-call) and don't
        // match.
        let materialisable_iter_shape = matches!(code,
            Value::Iter(_, _, n, _) if matches!(n.as_ref(), Value::Block(_)));
        // Recover the element type from either s_type or the iter's annotation.
        let iter_elm_tp: Option<Type> = if let Type::Iterator(elm, ..) = &s_type {
            Some((**elm).clone())
        } else if let Type::Vector(elm, _) = &s_type {
            // s_type was silently converted; pull element type from there.
            Some((**elm).clone())
        } else {
            None
        };
        // `v = v[a..b]` self-slice-assign.  The plain materialise emits
        // `OpClearVector(var)` BEFORE the loop reads `v[i]` from the SAME record,
        // so every element reads back null (length preserved, values lost).  When
        // the slice source IS this variable, route through a temp local first (the
        // proven struct-field pattern), then `OpClearVector + OpAppendVector`
        // on the destination — the temp breaks the alias.  Scoped to TRUE aliasing
        // (`ir_mentions_var`) so the non-aliased `t = v[a..b]` keeps the direct
        // fast path; `+=` never clears, so it stays on the direct path below too.
        // A vector linked to another (`b = &a`) is that other's store under a second name, so
        // a slice read through ANY other name — `b = a[1..3]`, `a = b[1..3]`, `b = h.v[1..3]` of
        // `b = &h.v` — may read what the clear empties (`@FR-B-Ref-Write`).
        // Read through `base()` here and below: a `vector<T>?` destination is a vector
        // (`@FR-L-Null`), and a slice with a nullable bound binds one (loft#2306).
        if materialisable_iter_shape
            && let Some(elm_tp) = iter_elm_tp.clone()
            && matches!(f_type.base(), Type::Unknown(_) | Type::Vector(_, _))
            && var_nr != u16::MAX
            && op == "="
            && !self.first_pass
            && (ir_mentions_var(code, var_nr) || self.is_amp_vector_local(var_nr))
        {
            // A slice of THIS vector over a scalar element kind keeps its range in place
            // (`OpKeepRange`): the clamped bounds the prelude computes, then one move inside
            // the vector's own record — no temporary, no release, no copy back.  The same
            // admission as the block-copy form (`slice_copy_form`); every other element
            // kind, and `LOFT_NO_SLICE_COPY=1`, keeps the temporary below.
            // A store a closure record holds is not reshaped in place (`@FR-L-CapRebind`):
            // the temporary below refills a FRESH store then.
            let held = self.capture_record_holds(var_nr);
            if !held
                && crate::env_once!(std::env::var_os("LOFT_NO_SLICE_COPY").is_none())
                && Self::copied_as_bytes(&elm_tp)
                && !self.is_type_var_element(&elm_tp)
                && let Value::Iter(_, init, _, _) = code.clone()
                && let Some((subject, lo_var, hi_var)) = self.slice_plan(&init)
                && matches!(subject.unspan(), Value::Var(v) if *v == var_nr)
            {
                let row = Value::Int(self.append_elem_tp(&elm_tp));
                let keep = self.cl(
                    "OpKeepRange",
                    &[
                        Value::Var(var_nr),
                        Value::Var(lo_var),
                        Value::Var(hi_var),
                        row,
                    ],
                );
                *code = Value::Insert(vec![*init, keep]);
                return Type::Void;
            }
            let iter_tp = Type::Iterator(
                Box::new(elm_tp.clone()),
                Box::new(Type::Null),
                crate::data::CursorKeeps::NONE,
            );
            let vec_tp = Type::Vector(Box::new(elm_tp.clone()), Deps::none());
            let tmp = self.create_unique("__p390_tmp", &vec_tp);
            self.vars.defined(tmp);
            // (1) materialise the slice iterator into the fresh temp (reads the
            //     source — still intact — and appends to tmp; tmp != source).
            self.materialize_iterator(code, &iter_tp, &Value::Var(tmp), &lhs_parent_tp, tmp, "=");
            // (2) clear the destination and append the temp's contents.  The append's
            // element row is the one every append takes (`append_elem_tp`): a scalar
            // element's own definition answers 0 here, which `vector_add` sizes at eight
            // bytes — a `vector<u8>` parameter rebound from its own slice copied an 8-byte
            // stride per element, over-reading the temp (silent on a copy, refused on a
            // foreign view; @PLN174 F4b found it).
            let rec_tp = Value::Int(self.append_elem_tp(&elm_tp));
            let mut ls = vec![code.clone()];
            if held {
                ls.extend(self.vector_db(&elm_tp, var_nr));
            } else {
                ls.push(self.cl("OpClearVector", &[Value::Var(var_nr)]));
            }
            ls.push(self.cl(
                "OpAppendVector",
                &[Value::Var(var_nr), Value::Var(tmp), rec_tp],
            ));
            *code = Value::Insert(ls);
            return Type::Void;
        }
        // `@FR-F-ParamRef`, `@FR-Slice-Value` — a slice written whole through a `&vector`
        // (`v = o[1..3]`, `v = v[1..]`) replaces the vector the link names: the elements are
        // materialised into a temporary first, which also reads a slice of `v` itself before
        // anything clears it, then `v` is emptied and refilled in place, as a field is below.
        // Left to the plain bind, the link was asked to take the ITERATOR's type (loft#2900).
        if materialisable_iter_shape
            && let Some(elm_tp) = iter_elm_tp.clone()
            && var_nr != u16::MAX
            && op == "="
            && matches!(f_type.base(), Type::RefVar(_))
            && matches!(f_type.peel_link(), Type::Vector(_, _))
        {
            if self.first_pass {
                return Type::Void;
            }
            let iter_tp = Type::Iterator(
                Box::new(elm_tp.clone()),
                Box::new(Type::Null),
                crate::data::CursorKeeps::NONE,
            );
            let vec_tp = Type::Vector(Box::new(elm_tp.clone()), Deps::none());
            let tmp = self.create_unique("__slice_tmp", &vec_tp);
            self.vars.defined(tmp);
            self.materialize_iterator(code, &iter_tp, &Value::Var(tmp), &lhs_parent_tp, tmp, op);
            let row = Value::Int(self.append_elem_tp(&elm_tp));
            let clear = self.cl("OpClearVector", &[Value::Var(var_nr)]);
            let append = self.cl(
                "OpAppendVector",
                &[Value::Var(var_nr), Value::Var(tmp), row],
            );
            *code = Value::Insert(vec![code.clone(), clear, append]);
            return Type::Void;
        }
        // A `&vector` parameter appends a slice as a local does (`@FR-Slice-Value`); its `=`
        // is a whole-value write-back and keeps the routes above.
        if materialisable_iter_shape
            && let Some(elm_tp) = iter_elm_tp.clone()
            && (matches!(f_type.base(), Type::Unknown(_) | Type::Vector(_, _))
                || (op == "+=" && matches!(f_type.peel_link(), Type::Vector(_, _))))
            && var_nr != u16::MAX
            && matches!(op, "=" | "+=")
        {
            // Rebuild a real Iterator type so materialize_iterator's destructure works.
            let iter_tp = Type::Iterator(
                Box::new(elm_tp),
                Box::new(Type::Null),
                crate::data::CursorKeeps::NONE,
            );
            self.materialize_iterator(code, &iter_tp, to, &lhs_parent_tp, var_nr, op);
            return Type::Void;
        }
        // #410 — a DIRECT `#native`-decl call returning a vector delivers a
        // FOREIGN-store value: the FFI bridge wraps the return into the
        // return-only null store (`extensions.rs::bridge_push_ref`).  Bound
        // to a local with a plain `Set`, the local BORROWS that foreign
        // store and never gets its own `__vdb` buffer — so the first
        // in-place `+=` runs `vector_db` (build_vector_list /
        // operators.rs), which allocates a FRESH EMPTY buffer and repoints
        // the local, silently DROPPING the returned elements (len 4 → 1).
        // #409 fixed the loft-WRAPPER shape at the return site; a direct
        // call has no wrapper, so materialise HERE at the assignment: mint
        // the local's own `vector_db` buffer and COPY the foreign return
        // into it (the clear+append delivery the self-slice and struct-field paths use),
        // so by the `+=` the local is shaped like any owned vector and
        // appends in place.  A `#native` decl is `code()==Null &&
        // !native().is_empty()`; an empty `native()` is a builtin op (e.g.
        // `split`), whose vector return is already owned (data.rs::
        // native_symbol_collisions draws the same line).
        let native_vec_elm: Option<Type> = if !self.first_pass
            && op == "="
            && var_nr != u16::MAX
            && !self.vars.is_argument(var_nr)
            && matches!(f_type, Type::Unknown(_) | Type::Vector(_, _))
        {
            match code.unspan() {
                Value::Call(d, _) => {
                    let def = self.data.def(*d);
                    let def_body = self.data.body(*d);
                    if *def_body.code() == Value::Null
                        && !def.native().is_empty()
                        && let Type::Vector(elm, _) = def.returned()
                    {
                        Some((**elm).clone())
                    } else {
                        None
                    }
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some(elm_tp) = native_vec_elm {
            let rec_tp = self.append_elem_tp(&elm_tp);
            // Route the foreign return through a named local `__fwd` (the
            // #409 shape, control.rs::fwd_copy_409) — NOT the call inline.
            // A named local is what scope analysis recognises as an owned
            // temporary and frees (`OpFreeRef(__fwd)`); appending the call
            // inline copies the elements but orphans the foreign source
            // store (a per-assignment leak, ×N in a loop).
            let fwd = self.create_unique(
                "__fwd",
                &Type::Vector(Box::new(elm_tp.clone()), Deps::none()),
            );
            self.vars.defined(fwd);
            let set_fwd = v_set(fwd, code.clone());
            // `vector_db` takes the ELEMENT type, mints a fresh owned store
            // for the local (OpDatabase + `Set(v, field)` + length 0) and
            // records the `__vdb` dep, so the later `+=` skips its own
            // (destructive) `vector_db`.
            let mut ls = vec![set_fwd];
            ls.extend(self.vector_db(&elm_tp, var_nr));
            // @PLN174 F5 — a foreign answer is VIEWED, an owned one copied as before.
            ls.push(self.cl(
                "OpAdoptVector",
                &[Value::Var(var_nr), Value::Var(fwd), Value::Int(rec_tp)],
            ));
            *code = Value::Insert(ls);
            return Type::Void;
        }
        // `@FR-O-Complete`, `@FR-I-Reduce` — a non-argument vector local that holds a frame
        // backing (`__vdb_N` / `__ref_N`) on another assignment in this function cannot also
        // take an OWNED vector (`deps.is_empty()` — `#reduce`, a generic `-> U` monomorph
        // without `__retbuf`, or a `CallRef` returning a vector) by bare pointer `Set`: keeping
        // the backing dep suppresses freeing the owned store (`leak`), while stripping it frees
        // the `__vdb` store on rebind (`re-free` at exit).  Route the owned result through a
        // named `__fwd` local (which scope exit frees) and refill the local's own backing.
        let owned_vec_into_buffered: Option<Type> = if !self.first_pass
            && op == "="
            && var_nr != u16::MAX
            && !amp_vector_bind
            && !self.vars.is_argument(var_nr)
            && matches!(f_type.base(), Type::Unknown(_) | Type::Vector(_, _))
            && let Type::Vector(elm, deps) = &s_type
            && deps.is_empty()
            && matches!(
                code.unspan(),
                Value::Call(_, _) | Value::CallRef(_, _) | Value::Block(_)
            )
            && !matches!(code.unspan(), Value::Block(bl) if bl.name != "reduce")
            && self.vars.tp(var_nr).depend().iter().any(|&d| {
                let nm = self.vars.label(d);
                nm.starts_with("__vdb_") || nm.starts_with("__ref_")
            }) {
            Some((**elm).clone())
        } else {
            None
        };
        if let Some(elm_tp) = owned_vec_into_buffered {
            let rec_tp = self.append_elem_tp(&elm_tp);
            let fwd = self.create_unique(
                "__fwd",
                &Type::Vector(Box::new(elm_tp.clone()), Deps::none()),
            );
            self.vars.defined(fwd);
            let mut ls = vec![v_set(fwd, code.clone())];
            if self.is_amp_vector_local(var_nr) {
                ls.push(self.cl("OpClearVector", &[Value::Var(var_nr)]));
            } else {
                ls.extend(self.vector_db(&elm_tp, var_nr));
            }
            let copy_op = if matches!(self.vars.tp(var_nr), Type::Optional(_)) {
                "OpReplaceVector"
            } else {
                "OpAppendVector"
            };
            ls.push(self.cl(
                copy_op,
                &[Value::Var(var_nr), Value::Var(fwd), Value::Int(rec_tp)],
            ));
            *code = Value::Insert(ls);
            return Type::Void;
        }
        // Same materialisation, but the LHS is a struct field (`s.v = slice`), or a list a
        // closure captured, so var_nr is u16::MAX.  Three-step lower:
        //  (1) allocate a temp local vector,
        //  (2) materialise the iterator into the temp via the existing
        //      `materialize_iterator` helper,
        //  (3) emit `OpClearVector(field) + OpAppendVector(field, tmp)` —
        //      the same shape that lines ~1020-1033 below build for
        //      `s.v = fresh_vec` whole-vector field-replace.
        if materialisable_iter_shape
            && let Some(elm_tp) = iter_elm_tp
            && matches!(f_type.base(), Type::Vector(_, _))
            && var_nr == u16::MAX
            && op == "="
            && !self.first_pass
            && (self.is_field(to)
                || self.is_captured_dbref(to)
                || Self::open_field_place(to).is_some())
        {
            let iter_tp = Type::Iterator(
                Box::new(elm_tp.clone()),
                Box::new(Type::Null),
                crate::data::CursorKeeps::NONE,
            );
            let vec_tp = Type::Vector(Box::new(elm_tp.clone()), Deps::none());
            let tmp = self.create_unique("__p287_tmp", &vec_tp);
            self.vars.defined(tmp);
            // (2) materialise iter → tmp (mutates *code into the materialise IR).
            //     Pass the rebuilt iter_tp so materialize_iterator's destructure
            //     succeeds even when s_type was silently converted upstream.
            self.materialize_iterator(code, &iter_tp, &Value::Var(tmp), &lhs_parent_tp, tmp, op);
            // (3) a field of an OPEN instance (`Parser::TV_FIELD`) is written by each
            // instance, which replaces it with the temp (`lower_open_field_set`).
            if let Some((open, f_nr, receiver)) = Self::open_field_place(to) {
                let write = v_block(
                    vec![
                        Value::Int(open),
                        Value::Int(f_nr),
                        Value::Text("=".to_string()),
                        receiver,
                        v_block(vec![Value::Var(tmp)], vec_tp, Self::TV_SELECT_ARG),
                    ],
                    Type::Void,
                    Self::TV_FIELD_SET,
                );
                *code = Value::Insert(vec![code.clone(), write]);
                return Type::Void;
            }
            // (3) emit clear + append on the destination field.
            let rec_tp = Value::Int(self.append_elem_tp(&elm_tp));
            // A `vector<T>?` field (`.base()` above) takes the same two ops: the clear
            // releases what it held and leaves it present, absent or not.
            let clear = self.cl("OpClearVector", std::slice::from_ref(to));
            let append = self.cl("OpAppendVector", &[to.clone(), Value::Var(tmp), rec_tp]);
            *code = Value::Insert(vec![code.clone(), clear, append]);
            return Type::Void;
        }
        // P188 — local-var collection `+= elem` for keyed collections
        // (sorted/hash/index/spatial) ONLY.  Routes the singleton element
        // through OpNewRecord + OpFinishRecord (per-kind dispatch via
        // record_finish: hash::add / sorted_finish / btree::add /
        // ordered_finish).  Returns Type::Void before change_var fires
        // the "cannot change type from sorted<…> to T" diagnostic that
        // would otherwise reject this shape.
        //
        // Vector
        // LHS REMOVED from this branch.  Vector `+= elem` is ambiguous
        // with concat for nested-vector cases (`vec<vec<T>> += vec<T>` —
        // bare element type matches both element_type AND a sub-shape of
        // the LHS type).  Strict rule: vector push MUST use `+= [elem]`
        // (explicit brackets).  Falls through to the diagnostic below
        // when the RHS doesn't match the concat shape.
        if op == "+=" && var_nr != u16::MAX && crate::parser::vectors::keyed_kind(f_type) {
            let elm_tp = f_type.peel_link().content();
            if !elm_tp.is_unknown() && elm_tp.is_equal(&s_type) {
                if !self.first_pass {
                    let elm = self.unique_elm_var(f_type, &elm_tp, var_nr);
                    let mut scalar = code.clone();
                    // Mirror of the field-+= retarget at line ~755:
                    // a struct-literal RHS pre-parses with the LHS local
                    // (`Var(var_nr)`) as its target.  After allocating a
                    // fresh element via new_record, retarget the inits
                    // onto `Var(elm)` so the writes land in the new
                    // record instead of the local-var's storage.
                    substitute_value(&mut scalar, &Value::Var(var_nr), &Value::Var(elm));
                    let ls = self.new_record(
                        &mut Value::Var(var_nr),
                        f_type,
                        elm,
                        var_nr,
                        &[scalar],
                        &elm_tp,
                    );
                    *code = Value::Insert(ls);
                }
                return Type::Void;
            }
        }
        // Strict
        // rule — VECTOR `+= elem` (bare element) is rejected.  Use
        // `+= [elem]` to push a single element, or `+= other_vec`
        // (typeof must equal LHS) to concatenate.  This eliminates the
        // ambiguity class where `vec<vec<T>> += vec<T>` is BOTH
        // "push one element of element-type" AND syntactically resembles
        // "concat" (RHS is vector-typed) — the parser branch order used
        // to misroute the latter.
        //
        // @PLN25 — matched on the target's STORAGE, so a `vector<T>?` is refused the same
        // way and gets the same cure.  Unpeeled, the ambiguity was not recognised on a
        // nullable vector and the reader met whatever the fall-through said instead —
        // *"Variable 'v' cannot change type from vector<integer>? to integer"* for a
        // local, *"No matching operator 'Add'"* for a field, neither of which mentions
        // `+= [elem]`.
        // "is the source ONE element of this vector" is asked of the same home the
        // append routes ask (`holds_element`), because the element type has more than one
        // spelling and a bare `is_equal` knows only the first.  @FR-C-Var makes a VARIANT an
        // element of a vector over its enum, so `b.items += Named { … }` is a bare element
        // append and owes the reader this message.  Asked with `is_equal` it was none of the
        // routes' business: `Reference(Named)` and `Enum(Tagged, …)` read as unrelated, the
        // statement fell past every branch, and the generic path grew the vector by THREE.
        // The SOURCE is read through `.base()` for exactly the reason @PLN25 gave
        // for the destination one paragraph up: the rule is a blanket requirement on the
        // SPELLING, and `τ?` occupies τ's storage plus one reserved null, so nullability does
        // not decide whether a bare element is ambiguous with a concat.  Asked unpeeled, the
        // `?` spelling of one statement was MORE permissive than the plain one — `d.c += n`
        // with `n: integer?` was accepted where the dense `d.c += i` is refused, which is
        // backwards for a nullability marker.  It reached the vector single-element push, and
        // was the ONLY shape in the corpus that did.
        //
        // The two questions stay separate and both still reach the reader: this one says WRITE
        // THE BRACKETS, and `(N-Store)` below says the value may be null where a non-null is
        // expected.  The cure named here (`+= [n]`) earns that warning on its own.
        // And the destination is read through `peel_link` for the reason
        // @PLN25 gives one paragraph up about `?`: the ambiguity is a fact about the
        // SPELLING of the append, and `&τ` records how the vector is reached, never what
        // it is.  Read through `base`, the `&vector<τ>` twin of this exact statement was
        // told *"cannot change type from &vector<Row> to Row"* — a message about a type
        // change nobody wrote, where the plain spelling is told to write the brackets.
        // @FR-B-Ref-Uniform: a `&τ` variable is used exactly like a `τ` variable, and that
        // has to include which diagnostic it earns.
        if op == "+="
            && let Type::Vector(_, _) = f_type.peel_link()
            && !s_type.is_unknown()
            && {
                let content = f_type.peel_link().content();
                let src = s_type.base().clone();
                self.holds_element(&content, &src)
            }
            && !s_type.base().is_equal(f_type.peel_link())
        {
            diagnostic!(
                self.lexer,
                Level::Error,
                "vector `+= elem` is ambiguous; use `+= [elem]` to push one \
                 element, or `+= other_vec` (typeof must match) to concatenate"
            );
            *code = Value::Insert(Vec::new());
            return Type::Void;
        }
        // @PLN25 (N-Store) — an UN-DISCHARGED nullable source appended to a
        // non-null collection.  `(N-Store)` rejects storing `e:τ?` into a `τ` slot, and the
        // rule is already enforced one place-kind over: the same store into a dense LOCAL is
        // refused with a message naming both cures.  A FIELD destination asked nobody, so the
        // value was written raw — the interpreter panicked writing a read-only const store and
        // `--native` emitted `set_int(…, v)` with a `DbRef` for `v`, neither of which describes
        // the statement that caused it.  A keyed field took the null quietly instead.
        //
        // Placed here because it is the ONE point where both destinations are still in play:
        // the vector-push, the vector-concat and the keyed-fill routes are all downstream, so a
        // check at any of them is a third copy of the same question.  Discharging is what the
        // reader is told to do (`c += s?` / `c += s ?? []`), and `n_store_violation` names it.
        //
        // The BASE has to be acceptable for this to be the null's fault rather than an
        // ordinary type error: a `text?` appended to a `vector<integer>` is a mismatch that
        // discharging does not fix, and it keeps the plain message it already had.
        // @FR-B-Ref-Uniform — the destination is read through `peel_link`, not `base`.  Every
        // question below is about WHAT the destination is (which kind, which element type),
        // never about how it is reached, and `&τ` records only the route.  Read through
        // `base` the link stayed on, so a `&hash<τ[k]>` was not a collection to any of these
        // routes: `c += [rec]` fell past all of them to the generic assignment and was
        // refused as *"cannot change type from &hash<Row,["id"]> to vector<Row>"*, naming a
        // vector the program never wrote.
        //
        // ⚠ The peel belongs at the DESTINATION as well as at the predicate, and a build that
        // does one without the other is worse than neither.  Teaching only `is_keyed` /
        // `is_collection` to peel routes the statement here and then hands `append_source` a
        // `RefVar` destination, which matches no arm: the `&vector<τ>` twin that had always
        // worked started answering *"cannot append `vector<Row>` to `&vector<Row>`"* — a
        // REGRESSION in the control, bought with the fix.  Measured, and it is why `dest`
        // below reads the same way.
        let f_shape = f_type.peel_link();
        let nullable_append_source = op == "+="
            && !self.first_pass
            && !s_type.is_unknown()
            && matches!(&s_type, Type::Optional(_))
            && crate::parser::vectors::is_collection(f_shape)
            && {
                let base = s_type.base().clone();
                base.is_equal(f_shape)
                    || matches!(f_shape, Type::Vector(elm, _) if (**elm).is_equal(&base))
                    || matches!(&base, Type::Vector(elm, _)
                        if crate::parser::vectors::keyed_kind(f_shape)
                            && (**elm).is_equal(&f_shape.content()))
            };
        if nullable_append_source {
            // The rule decides the severity, and it is not a refusal.  `(N-Store)`'s split is
            // REPRESENTABILITY: a hard error only where the null sentinel collides with a real
            // value of τ — the narrow widths, and nothing else — and a warning everywhere the
            // null is representable-and-distinct, where the store COMPILES AND RUNS.  A
            // collection is stored out-of-band (`nullref`), so it is on the warning side, and
            // `d.c = s` one operator over already warns and proceeds.
            if self.n_store_violation(&s_type, f_type.base(), "the appended value", None) {
                *code = Value::Insert(Vec::new());
                return Type::Void;
            }
            // So make it proceed.  The append routes below read `s_type` to choose between
            // concat, single-element push and the keyed fill, and an `Optional` matched none of
            // them: the value fell to the push, which writes whatever it is given as ONE
            // element of the element type.  A `vector<integer>?` was written where an `integer`
            // belongs — the interpreter panicked into a read-only const store and `--native`
            // emitted `set_int(…, v)` with a `DbRef` for `v`, neither naming the statement.  A
            // keyed destination took it quietly.  Peeling here is what `convert` already does
            // for `=`, so both operators reach the same reading of the same value.
            let peeled = s_type.base().clone();
            // Asked just above; this peel is the store proceeding, not a second store.
            self.convert_admitting(code, &s_type, &peeled);
            s_type = peeled;
        }
        // The append routes below are a partial list, and nothing said so.  A
        // source that matches none of them used to reach whichever route tests LEAST: the
        // vector single-element push, which compares its source with the element type
        // nowhere and writes whatever it is handed as one element.  A `float` came back as
        // its IEEE-754 bits read as an `i64`, a `boolean` as 8705, a `text` panicked the
        // allocator, a struct source and a `vector<text>` element both ended in a SIGSEGV,
        // and `--native` refused to compile any of them — so the two backends disagreed
        // about the same program.  A KEYED destination has no catch-all route, so the same
        // source fell past everything to a statement that emitted no write at all and the
        // append vanished with `len` reading 0.
        //
        // @FR-C-Only settles it without a design call: `⤳` is the only implicit coercion, and
        // no `⤳` relates a `float` to an `integer` slot.  So this is an ordinary type
        // error, and the reference route is one operator over — `d.c = f` has always been
        // one.
        //
        // Placed at the ONE point where every destination kind and every route are still in
        // play, beside `(N-Store)`'s check for the same reason: the vector push, the vector
        // concat, the keyed fill and the record-literal routes are all downstream, so a
        // check at any of them is one more copy of a question this file already asks in
        // four places.  [`Parser::append_source`] is that question's home.
        // ⚠ A bare `null` source is NOT the classifier's question and is excluded here.
        // `null` is not a type the destination can or cannot HOLD — it is a value every
        // element slot has a reading for, and the routes below have handled it since long
        // before this check: `c += null` appends one absent element, at a nullable element
        // type and at a dense one alike.  Whether it may occupy a DENSE slot is `(N-Store)`'s
        // question, not a routing refusal's.
        //
        // Measured the hard way: without this clause the classifier called `null` `Unrelated`
        // at every element type and refused four shapes the parent accepts — which broke the
        // published `arguments 0.2.1` on `self.results += null` into a `vector<text?>`.  Five
        // green `make ci` runs and a whole-corpus value differential said nothing, because no
        // `.loft` file in this repository appends a bare `null` to a collection; only
        // `scripts/revalidate_libs_local.sh` sees it.
        if op == "+="
            && !self.first_pass
            && !matches!(s_type, Type::Null)
            && crate::parser::vectors::is_collection(f_type.peel_link())
        {
            let dest = f_type.peel_link().clone();
            // `@FR-Slice-Value` — a vector slice is a value wherever a vector is expected, and
            // a `+=` source is such a place at every destination kind: `t.a += t.a[1..4]` and
            // `p += p[1..4]` through a `&` parameter take the fresh vector a bind would make.
            if let Some(vt) = self.iterator_as_vector(code, &s_type, &dest) {
                s_type = vt;
            }
            let kind = self.append_source(&dest, &s_type);
            // A keyed destination has no route for the WHOLE collection at any place kind, and
            // the two place kinds fail differently — which is why neither one alone settles it.
            // A keyed FIELD emitted no write: `d.h += other_h` left `len` reading 0 in silence.
            // Between two keyed LOCALS the statement is claimed, and what it does is REBIND:
            // the IR is a plain `b = a`, so `b` is repointed at `a`'s store and takes a dep on
            // it.  From an EMPTY destination that reads exactly like a successful merge; from a
            // POPULATED one the destination's own records are simply gone — measured,
            // `d[1] = …; d += c` leaves `d[1]` ABSENT and `d[9]` (the source's) present — and
            // mutating the source afterwards moves the destination, which is the cell that
            // shows the alias rather than either appearance.  Its own `= []` store is orphaned
            // (`1 stores not freed`).
            //
            // So there is no merge here to preserve.  @FR-Col-Insert is stated over records
            // joining a collection and says nothing about merging two; no rule admits an
            // aliasing rebind either, so refusing is the rule-consistent answer at every place
            // kind, and implementing a real merge is a design call and a new op.
            //
            // ⚠ This deliberately does NOT carry a `var_nr == u16::MAX` clause, and a build that
            // adds one has been told the LOCAL spelling works.  It does not: it looks correct
            // only from an empty destination, and no `.loft` file in the tree merges two keyed
            // locals, so a whole-corpus differential runs clean over the difference.
            //
            // The vector twin is the control — there `Whole` IS concatenation at every place
            // kind, it copies rather than rebinds, and it must stay.
            //
            // ...and only when the source NAMES a collection.  `append_source` answers with
            // TYPES, and a keyed literal is built THROUGH its destination, so
            // `t.0 += [E { … }]` at a TUPLE ELEMENT reports the destination's own type and
            // reads as `Whole`.  That is a one-element append, not a merge — the three place
            // kinds above never reach here because they parse the literal per element first,
            // and the tuple element does because it builds through a `__kvb_N` accumulator.
            // A merge can only be written with a source that names an existing collection.
            let unroutable_whole = kind == crate::parser::vectors::AppendSource::Whole
                && crate::parser::vectors::is_keyed(&dest)
                && !s_type.is_unknown()
                && self.source_names_a_collection(code);
            if unroutable_whole {
                let content = dest.content().source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot append a whole `{}` to another — a keyed collection's `+=` takes \
                     one `{}` element written `[…]`, or a `vector<{}>` of them",
                    dest.source_name(&self.data),
                    content,
                    content
                );
                *code = Value::Insert(Vec::new());
                return Type::Void;
            }
            if kind == crate::parser::vectors::AppendSource::Unrelated
                && matches!(s_type.base(), Type::Never)
            {
                // A source poisoned by a reported error is not a second one.
                *code = Value::Insert(Vec::new());
                return Type::Void;
            }
            if kind == crate::parser::vectors::AppendSource::Unrelated {
                // The two spellings named are the two that were MEASURED to work at every
                // destination kind: `+= [elem]` and `+= <vector of elem>`.  For a vector the
                // second IS the collection, so one sentence serves both kinds.  What is
                // deliberately NOT offered is "the whole collection, to concatenate" at a
                // KEYED destination: `d.h += other_h` between two `hash<E[k]>` is itself a
                // silent drop, and a refusal whose cure is broken sends the reader to a dead
                // end — that one is the routes that drop an ADMISSIBLE source.
                let content = dest.content().source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot append `{}` to `{}` — a `+=` source must be one `{}` element \
                     written `[…]`, or a `vector<{}>` of them",
                    s_type.source_name(&self.data),
                    dest.source_name(&self.data),
                    content,
                    content
                );
                *code = Value::Insert(Vec::new());
                return Type::Void;
            }
        }
        // C54.A incremental 2a — if the variable carries an annotated
        // target type `: Long` with a narrower `Integer` RHS
        // (e.g. `x: u32 = 100` where `u32` promoted to Long), run
        // `convert()` BEFORE `change_var` fires the "cannot change
        // type" diagnostic.  Narrowly scoped to Integer → Long so
        // other cross-category conversions (e.g. Enum → Integer via
        // OpConvIntFromEnum, which would silently pass but IS a real
        // type mismatch) still fall through to the existing error
        // path.  Similar widens for single→float etc. stay handled
        // by the later convert at op == "=".
        // Post-2c round 10c: Type::Long was folded into Type::Integer;
        // any Integer↔Integer assignment is a no-op and needs no early widen.
        let _ = op;
        let _ = f_type;
        // loft#822 — a declared STACK-tuple target assigned the STORED spelling of the
        // same tuple: `t: (integer, text) = make_pair(3)`, where the heap-carrying return
        // is a `Reference(__tuple<…>)`.  Unbox through `convert` BEFORE `change_var`, then
        // retype so the var-type-change check compares the tuple with itself instead of
        // erroring "cannot change type from (integer, text) to __tuple<integer,text>".
        // tuples.md T-Ref — a linked tuple local IS the record now; pass 1 typed it as the
        // stack tuple, and unboxing the record back to that would undo the representation the
        // link needs.  `f_type` is pass 1's answer for it.
        // A link to a stored tuple PLACE is that record too.
        let keeps_record = place_linked
            || var_nr != u16::MAX
                && self
                    .ref_linked_tuple_locals
                    .contains(&(self.context, self.vars.name(var_nr).to_string()));
        // A local first bound to the record a call answers and then to a tuple written out, or
        // read off a field, is the tuple: pass 2 reads the record into it (loft#3379).
        if op == "="
            && self.first_pass
            && !keeps_record
            && var_nr != u16::MAX
            && !matches!(s_type, Type::Optional(_))
            && matches!(s_type.base(), Type::Tuple(_))
            && self.unboxes_stored_tuple(self.vars.tp(var_nr), &s_type)
        {
            self.vars.set_type(var_nr, s_type.without_deps());
        }
        if op == "="
            && !keeps_record
            && (self.unboxes_stored_tuple(&s_type, f_type)
                || matches!(f_type.base(), Type::Tuple(_))
                    && self.stored_tuple_widens(&s_type, f_type))
        {
            let names_a_place = self.tuple_choice_answers_place(code);
            if self.convert(code, &s_type, f_type) {
                s_type = f_type.clone();
                if let Type::Tuple(elems) = f_type.base() {
                    s_type = Type::Tuple(Self::unboxed_member_types(code, elems));
                }
                if names_a_place {
                    self.copy_unboxed_members(code, &mut s_type);
                }
            }
        }
        // @PLN85 cluster V — a vector `+=` is an IN-PLACE append: `buf` keeps its OWN
        // backing store; the appended source is COPIED in and consumed.  `change_var`
        // below copies the RHS type's deps onto `buf`, so for `+=` it re-points `buf`
        // onto the LAST appended source (e.g. a `["??"]`-returning call's hidden
        // `__ref_N`).  That mis-dep then collides with NRVO promotion: ref_return
        // promotes `__ref_N` to `__retbuf`, but `__ref_N` is ALSO that append call's
        // scratch buffer — so the call writes into `buf`'s own backing and clobbers it
        // (native: `encode_map_ic`'s second `+= head()` clips the result to len 1;
        // interp tolerated the aliasing).  Preserve `buf`'s pre-append backing dep
        // across `change_var` so the append never changes ownership.
        let preserve_append_backing = op == "+="
            && var_nr != u16::MAX
            && matches!(self.vars.tp(var_nr).base(), Type::Vector(_, _));
        let saved_backing: Vec<u16> = if preserve_append_backing {
            self.vars.tp(var_nr).depend()
        } else {
            Vec::new()
        };
        // …and the append does not make `buf` a view of its source either, so a source that is
        // an argument is not recorded as one `buf` viewed (`Function::has_viewed_argument`, the
        // return-buffer rename's question): `b: vector<u8> = []; b += v; b` stays renamable.
        let viewed_argument_before =
            preserve_append_backing && self.vars.has_viewed_argument(var_nr);
        // `&τ` is a PARAMETER-PASSING MODE, not a value type: it says the callee shares
        // the caller's store in place, which only the argument slot can express.  Reading
        // a `&` parameter as a value (`w = v`) yields `τ` BORROWED FROM that parameter,
        // so the peel names the parameter as the dep — the declared `&τ` carries none of
        // its own, and dropping the mode without recording the borrow would make `w` an
        // owner, silently turning the shared store into a copy.  Without the peel the
        // local inherited `&τ` itself, and a variable read as an argument gets no stack
        // slot: `w` came out at slot 65535, which surfaced as a wrong answer (`w += […]`
        // appended into nothing), an ICE, or a SIGSEGV depending on what the body did
        // with it next.
        //
        // A bare read of a LOCAL link peels too, to the bare value: `y = e` with `e = &z`
        // copies what the link reads (@FR-B-Copy through @FR-C-Ref), where keeping `&τ` made
        // `y` a second link (`binding.md` D-bind-51).  A record is COPIED there, so `y` owns
        // the copy and carries no dep (D-bind-52).  An explicit `&`-binding (`d = &c`,
        // `d = &b`) never reaches this match as a bare `Var`: it is lowered above to
        // `OpCreateStack` / `OpVarRef`, which is what keeps it a live link.
        let s_type = match (&s_type, code.unspan()) {
            (Type::RefVar(inner), Value::Var(src))
                if self.vars.is_argument(*src)
                    && matches!(self.vars.tp(*src), Type::RefVar(_))
                    && !matches!(to.unspan(), Value::Var(d) if self.vars.is_argument(*d)) =>
            {
                // A RECORD is copied at this bind (@FR-B-Copy — codegen reads the source through
                // the link, `binding.md` D-bind-52), so `w` OWNS that copy and borrows nothing.
                if inner.heap_def_nr().is_some() {
                    inner.without_deps()
                } else {
                    inner.depending(*src)
                }
            }
            (Type::RefVar(inner), Value::Var(src))
                if matches!(self.vars.tp(*src).base(), Type::RefVar(_)) =>
            {
                inner.without_deps()
            }
            (Type::RefVar(inner), _)
                if Self::peel_place_ref_call(code).is_some()
                    || matches!(code.unspan(), Value::Call(d, _) if self.data.def(*d).returned_ref)
                    || matches!(
                        code.unspan(),
                        Value::CallRef(fv, _)
                            if self
                                .vars
                                .tp(*fv)
                                .function_consts()
                                .is_some_and(crate::data::ConstParams::ret_ref)
                    )
                    || matches!(code.unspan(), Value::Null) =>
            {
                // @FR-B-RefType-Return, @FR-B-Copy — a plain bind of a `-> &scalar` / `-> &text`
                // call copies what the place holds instead of creating a second link.
                inner.without_deps()
            }
            _ => s_type,
        };
        // A wrong-typed FIELD store, reported at the one point every store
        // form still reaches. The checks further down cover a scalar target only, and
        // a `text` or collection target returns before them, so this is the chokepoint.
        // A write through a link to a record of ONE variant (`@FR-B-Ref-Write`) is a store into
        // that place too: it has no room for another variant.
        let through_variant = var_nr != u16::MAX
            && !rhs_link
            && self.vars.is_amp_link(var_nr)
            && self.variant_parent_enum(f_type).is_some();
        let store_nr = if through_variant { u16::MAX } else { var_nr };
        if self.field_store_mismatch(op, store_nr, f_type, &s_type) {
            if matches!(s_type, Type::Null) {
                // The only mismatch a bare `null` can be here is a `fn(…)` target (every
                // other null-taking target is exempted in `field_store_mismatch`), and
                // "use `as fn(integer) -> integer` to cast explicitly" is advice that
                // cannot be followed — the cast does not exist and would not help if it
                // did.  Name what is actually true of the slot instead.
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Cannot assign null to a slot of type {} — a fn-ref holds a \
                     function's identity and has no encoding for absence, so the slot \
                     cannot be cleared; assign another function, or keep the absent \
                     case in a separate field",
                    f_type.source_name(&self.data),
                );
            } else {
                self.field_store_refusal(&s_type, f_type, None);
            }
        }
        // A TUPLE target reaches `convert` too.
        //
        // `scalar_target` above lists the types whose annotation drives a conversion, and
        // a tuple is not one of them, so `c: (text?, integer) = ("c0", 3)` never converted
        // the literal against what the annotation asked for.  That had two consequences,
        // one loud and one silent:
        //
        //   * `change_var_type` then compared the declared `(text?, integer)` against the
        //     literal's own inferred `(text, integer)` and refused the declaration —
        //     "cannot change type from (text?, integer) to (text, integer)" — for a
        //     widening that is legal in every other position;
        //   * a `null` ELEMENT stayed a bare null instead of becoming the element type's
        //     sentinel, so `(null, 3)` stored the empty text (`h.0 == null` answered
        //     false) and would not compile at all on `--native`, which emitted `()`.
        //
        // The RETURN position always converted — `convert`'s own Tuple arm walks the
        // elements and applies each one's coercion — which is exactly why the identical
        // type was accepted there and the issue read as a local-only refusal.  Routing the
        // local through the same function is what makes the two positions agree, rather
        // than teaching this site a second opinion about tuples.
        //
        // Adopting `f_type` on success is what lets `change_var` below, and the rest of
        // this function, see the declared type rather than the literal's.
        //
        // ⚠ ORDER IS THE CONTRACT, and it is why this sits immediately above
        // `change_var`.  `change_var_type` decides acceptance with `decl_accepts`, which
        // answers `(N-Decl)` — a `τ?` slot admits a `τ` — and nothing else.  A member
        // needing a REAL coercion is not in that relation, so a conversion performed
        // AFTER the retype arrives too late to prevent the refusal: `t: (Shape, integer)
        // = (Shape::Circle { r: 7 }, 9)` was rejected *"cannot change type from
        // (Shape, integer) to (Circle, integer)"* even though `convert` — running a few
        // hundred lines below — then answered yes to the very same question.  The two
        // positions that always worked, RETURN and ARGUMENT, convert before anything
        // records a type; this is that same order.
        //
        // BOTH passes, for the same reason.  A pass-1 refusal aborts before pass 2 runs,
        // so gating the conversion on `!first_pass` left it permanently unreachable for
        // exactly the programs it exists to accept.  Pass-1 IR is rebuilt from source in
        // pass 2, so the coercions emitted here are discarded rather than duplicated.
        // `@FR-I-Keep` — a cursor bound to a declared type that keeps more: made here when it
        // is a fresh generator, refused otherwise (`convert_cursor_keeps`).
        if op == "=" {
            self.convert_cursor_keeps(code, &s_type, f_type);
        }
        let s_type = if op == "="
            && matches!(f_type, Type::Tuple(_))
            && matches!(s_type, Type::Tuple(_))
            && !f_type.is_equal(&s_type)
            && self.convert(code, &s_type, f_type)
        {
            // The declared type says the SHAPE, and it cannot say what the value in hand
            // owns — it was written before that value existed.  `Type::with_deps_of` states
            // that rule for the shapes it reaches, and a TUPLE is not one of them: a tuple
            // carries no dep list of its own (`deps_ref` answers `None`), so calling it here
            // would be a silent no-op.  `with_member_deps_of` is the tuple-aware form and
            // pairs the members up, which is what keeps *which work-ref backs which member*
            // readable afterwards (`scopes::tuple_member_backing`).  Handing every member the
            // UNION instead — the shape this site carried first — closed the nullable member
            // and left a `text` member releasing twice, because a union cannot be taken
            // apart again.
            //
            // Without this the backing is dropped for a member the annotation makes
            // NULLABLE, and only for that member: a declared `(S, integer)` is `is_equal` to
            // the literal's own type — `is_equal` collapses deps — so it never reaches this
            // branch and keeps its dep by not being converted at all.  The `?` is what makes
            // the two types differ, which is what routes it here, which is what loses the
            // backing.  A copy of the tuple then had no work-ref to hand its release to and
            // released the member's resource TWICE (`formal/heap-history.md` D-heap-1).
            //
            // The shape is the local's OWN type where it has one: `f_type` is the type of a READ
            // of the local, whose members name the local as the place they read.  Carried into
            // the local's type that dep made the tuple a borrower of itself, so a member write
            // released nothing first and disarmed no work-ref, and the store went twice.
            let shape = match to.unspan() {
                Value::Var(v) if matches!(self.vars.tp(*v).base(), Type::Tuple(_)) => {
                    self.vars.tp(*v).clone()
                }
                _ => f_type.clone(),
            };
            shape.with_member_deps_of(converted_members(code).unwrap_or(&s_type))
        } else {
            s_type
        };
        // loft#1145 — the other half of the per-loop binding.  That gave a `for` loop's VARIABLE
        // its own binding per loop, so two loops may spell one name at their own element
        // types; a local declared in the BODY kept a single function-wide binding, so the
        // second loop's `e = y` re-typed the first loop's slot and was REFUSED.  #915's own
        // argument applies unchanged: the binding is what splits, not the scope — `e` is
        // still readable after the loop (measured: it is, and any fix has to keep that), and
        // the name resolves to whichever loop most recently bound it, exactly as the loop
        // variable does.
        //
        // ⚠ It fires where `retype_would_be_refused` says the program is rejected, where the
        // two binds differ in absence, and on pass 1 where the ended binding has no type yet
        // (`loop_split_unforced`) — never between two typed binds that agree.  The gate
        // matters: an unconditional per-loop rebind would break the accumulator idiom — `for … { total = total + x.v }
        // for … { total = total + 1 }` re-types nothing, so it must keep ONE binding, and a
        // fresh one would read an unwritten slot.  That predicate is conservative on
        // purpose; see its doc for why it is not a second opinion about `change_var_type`.
        let cur_loop = self.vars.current_loop();
        let born_in = if var_nr == u16::MAX {
            u16::MAX
        } else {
            self.vars.created_in_loop(var_nr)
        };
        let rebound_to;
        let to_before = match to.unspan() {
            Value::Var(v) => Some(*v),
            _ => None,
        };
        let to = if op == "="
            && !s_type.is_unknown()
            && cur_loop != u16::MAX
            && born_in != u16::MAX
            && born_in != cur_loop
            // Only of a binding the name's own resolution saw ENDED (`bind_after_end`,
            // `@FR-B-Scope`: another loop's body local cannot be read here).  A loop NUMBER is
            // not the same on both passes, so `born_in` alone also holds for the LIVE binding
            // of this very loop: split there, a write to it from a nested block (`if c { tp =
            // TInt { min: 50 } }`) became a binding of that block, and the read after the
            // block was refused as out of scope.
            && ended_any == Some(var_nr)
            && self.declaring_typed != var_nr
            && (self
                .vars
                .retype_would_be_refused(var_nr, &s_type, &self.data)
                // A bind that differs from the ended one in absence starts a binding too:
                // `@FR-N-Join` joins the writes of one binding, not of two loops.
                || self.vars.rebind_differs_in_absence(var_nr, &s_type)
                // Pass 1 cannot type the ended binding yet (it reads a struct or calls a
                // function declared below), so it cannot tell a refusal from an acceptance.
                // Bound onto the ended variable, the new binding's type became the ended
                // one's, and pass 2's first bind of the ENDED binding met it as a type change
                // (loft#2913).  Splitting there is the statement's split on both passes:
                // pass 2's `start_loop` hands each loop the binding pass 1 gave it.
                || self.loop_split_unforced(var_nr))
        {
            var_nr = self.loop_rebind(var_nr, &s_type);
            rebound_to = Value::Var(var_nr);
            &rebound_to
        } else {
            to
        };
        // A split re-targets the store: from here on the target IS the new binding, so its
        // type is the one the value is checked against (loft#1700, loft#1145).
        let retargeted_type;
        let f_type = if matches!(to, Value::Var(v) if Some(*v) != to_before) {
            retargeted_type = self.vars.tp(var_nr).clone();
            &retargeted_type
        } else {
            f_type
        };
        // `keyed_local += <vector VALUE>`, the third place kind of loft#1159's
        // question.  That issue gave a keyed FIELD the route that inserts every record a
        // vector holds, each placed by its own key, and gated it on `var_nr == u16::MAX`.  A
        // keyed LOCAL is the other spelling and reached no route at all: the statement fell
        // through to `change_var` immediately below, which reads it as `h = <vector>` and
        // refuses it as a TYPE CHANGE — *"Variable 'h' cannot change type from hash<E,[k]> to
        // vector<E>"*.  Nothing in that message says `+=` was understood as an append, and
        // both cures it names are wrong here: a new variable name does not help, and `as`
        // cannot convert a `vector<E>` to a `hash<E[k]>`.
        //
        // `(Col-Insert)` is written over `c += [rec, …]` and says a keyed kind places each
        // record by its key.  It does not distinguish how the destination is REACHED, so the
        // local owes the same answer the field gives — the same argument loft#1159 made for
        // the field, and the capture owes it too.
        //
        // It has to sit ABOVE `change_var` rather than beside its field twin further down,
        // because for a local the refusal fires first and the twin is never reached.  The
        // source is validated before this point: the source classifier answers
        // `ElementVector` for exactly the vector-of-the-element-type shape and refuses the
        // rest, so reaching here already means the records fit.
        //
        // Claims the statement on BOTH passes — pass 1 must not fall into the refusal either
        // — and emits only on pass 2, the way the keyed literal interception does.
        //
        // ⚠ The gate is the TYPE SHAPE, and the keyed type-table id is resolved only when
        // emitting.  `keyed_field_kt` reads the element def's `known_type`, which is still
        // `u16::MAX` during PASS 1 — so a gate that asked for the id refused to claim the
        // statement on the very pass whose refusal is the bug, and pass 2 was never reached.
        // `holds_element` is the same predicate the append classifier uses and answers on
        // both passes.
        // A tuple's member is such a place too: it is no field, so no twin further down takes it.
        let keyed_member = var_nr == u16::MAX && extract_nested_tuple_lhs(to).is_some();
        let keyed_local_fill = op == "+="
            && (var_nr != u16::MAX || keyed_member)
            && crate::parser::vectors::keyed_kind(f_type)
            && !matches!(code, Value::Insert(_))
            && match s_type.base() {
                Type::Vector(elm, _) => {
                    let content = f_type.peel_link().content();
                    let elm = (**elm).clone();
                    self.holds_element(&content, &elm)
                }
                _ => false,
            };
        if keyed_local_fill {
            // `(Col-Insert)` through a link as well: a `&hash<E[k]>` parameter is the caller's
            // collection (`(B-Ref-Alias)`), so the id is the one `keyed_type_id` reads past the
            // `&` — `h += w` files `w`'s records into it as it does into a local.
            match (self.first_pass, self.keyed_type_id(f_type)) {
                (false, Some(kt)) => {
                    #[cfg(not(feature = "wasm"))]
                    let tp_val = if self.call_gives_away_its_store(code) {
                        i32::from(kt) | 0x8000
                    } else {
                        i32::from(kt)
                    };
                    #[cfg(feature = "wasm")]
                    let tp_val = i32::from(kt);
                    let src = code.clone();
                    let absent = self.absent_keyed_mint(to, kt, f_type);
                    let fill = self.fill_keyed_op(to, &lhs_parent_tp, kt, tp_val, &src, 0);
                    *code = Value::Insert(absent.into_iter().chain([fill]).collect());
                    return Type::Void;
                }
                // Pass 1 emits nothing and still CLAIMS the statement — pass 1's IR is
                // regenerated in pass 2, and letting it fall through is exactly the refusal
                // this route exists to remove.
                (true, _) => {
                    *code = Value::Insert(Vec::new());
                    return Type::Void;
                }
                // Pass 2 with no resolvable keyed id: fall through rather than emit a write
                // against an unknown type.  The statement then meets whatever the generic
                // path says, which is the behaviour it had before this route existed.
                (false, None) => {}
            }
        }
        // @FR-N-Decl / @FR-N-Store — a DECLARED local (or a parameter) written a nullable
        // value keeps its type and the store is asked, here, through the one store face: a
        // WARNING at full width (the store proceeds and the slot holds the null sentinel),
        // an ERROR at a narrow one.  Converted BEFORE `change_var` for the reason the tuple
        // coercion above gives — a retype decided first would refuse the program outright,
        // and "cannot change type from integer to integer?" was a third spelling of the rule
        // that erred where the rule warns.  Both passes, so pass 1's retype never sees the
        // `τ?` either.  An INFERRED local takes the other arm: `change_var_type` widens it to
        // the join (`@FR-N-Join`), and nothing is asked until that `τ?` reaches a non-null slot.
        // A write-back `&τ` parameter is the same slot one link away — `x = v[i]` through
        // `x: &integer` lands in the caller's non-null `integer` — so it is asked against the
        // type it links to.
        // The element of a template's `vector<T?>` is the `T?` its read says it is.
        let element_tp = Self::element_place(to).cloned();
        let slot_tp: &Type = match (f_type, &element_tp) {
            (_, Some(element)) => element,
            (Type::RefVar(inner), None) => inner,
            (other, None) => other,
        };
        // A whole write through a link lands in the place, so it is asked below as a write of
        // that place is.
        let through_link = op == "="
            && !self.assign_rhs_link
            && matches!(to.unspan(), Value::Var(vn) if *vn == var_nr)
            && matches!(s_type, Type::Optional(_))
            && !slot_tp.is_unknown()
            && self.slot_takes_base(slot_tp.base(), s_type.base())
            && self.writes_a_dense_place(var_nr);
        // A link to a local of a written type writes that local (`l = &b; l = absent`).
        let links_declared = var_nr != u16::MAX
            && !self.assign_rhs_link
            && matches!(f_type.base(), Type::RefVar(_))
            && self
                .vars
                .linked_names(var_nr)
                .iter()
                .any(|&t| self.author_declared(t));
        let declared_nullable_write = op == "="
            && !through_link
            && var_nr != u16::MAX
            && matches!(to.unspan(), Value::Var(vn) if *vn == var_nr)
            && (self.author_declared(var_nr) || links_declared)
            && matches!(s_type, Type::Optional(_))
            && !matches!(slot_tp, Type::Optional(_) | Type::RefVar(_))
            && !slot_tp.is_unknown()
            && self.slot_takes_base(slot_tp, s_type.base());
        let mut s_type = if declared_nullable_write {
            let name = self.vars.name(var_nr);
            let what = if self.vars.is_argument(var_nr) {
                format!("the parameter `{name}`")
            } else if links_declared {
                format!("the place that `{name}` names")
            } else {
                format!("the local `{name}`")
            };
            let reported = self.convert_store(code, &s_type, slot_tp, &what, rhs_at.as_ref());
            // (Through a link the value is still written as one that may be absent.)
            if reported && !links_declared {
                // The declaration says the SHAPE; what the value BORROWS is the value's
                // (`Type::with_deps_of`, `@FR-B-View`).  `dd: S = o.opt` reads a parameter's
                // nullable field into a dense local: retyped to the bare declaration, `dd`
                // owned the caller's record and its scope end freed it.
                // `LOFT_NO_REPR_KEEPS_DEPS=1` drops the borrow.
                if repr_keeps_deps_off() {
                    slot_tp.clone()
                } else {
                    slot_tp.with_deps_of(&s_type)
                }
            } else {
                s_type
            }
        } else if through_link && self.first_pass {
            // The second pass asks (below); this one only keeps the link's type.
            s_type.base().clone()
        } else {
            s_type
        };
        // @FR-N-Store at a PLACE — a field or an element written a nullable value.  A scalar
        // slot is asked at the typed store further down; a `text`, an enum and a record slot
        // never reach it (a text leaves for `assign_text`, the others for `towards_set`'s
        // copy), so they were written in silence.  A text or plain-enum slot then
        // holds null; a dense record, which has no null to hold, keeps the value it had —
        // the consequence `@FR-N-Store` gives a bare `null` there.
        if op == "="
            && !self.first_pass
            && (through_link || !matches!(to.unspan(), Value::Var(_)))
            && let Type::Optional(inner) = &s_type
            && matches!(
                slot_tp.base(),
                Type::Text(_) | Type::Enum(..) | Type::Reference(..)
            )
            && !self.data.is_nullable_wrapper(slot_tp)
            // A `τ?` SLOT holds the null: `.base()` above peels the `?`, and an `Entity?` field
            // read as a dense struct-enum slot took the default for a null handle written into
            // it (`h.e = absent`, `absent: Fireball? = null`) — the attic program
            // a-null-struct-enum-slot-leaves-its-slot-as-null.  `@FR-N-Store`, @C163.
            // (A link to an element by an index that may be past the end is typed `E?` itself.)
            && (through_link
                || (!matches!(slot_tp, Type::Optional(_)) && self.slot_takes_base(slot_tp, inner)))
        {
            // A `reference<T>` POINTER field repoints, so it does hold null; it is told apart by
            // the lvalue's shape, as `towards_set`'s repoint arm tells it — the share marker is
            // gone from the type by now.
            let pointer = matches!(to.unspan(),
                Value::Call(d, _) if self.data.def(*d).name() == "OpGetDbRef");
            let kept = match slot_tp.base() {
                Type::Reference(..) => !pointer,
                Type::Enum(_, payload, _) => *payload,
                _ => false,
            };
            let inner = (**inner).clone();
            // What the store does with a null, by slot (the warning's consequence clause):
            //   * a text, a plain enum or a POINTER field holds the null;
            //   * a keyed collection's element: absence under a key is a state the collection
            //     has, so a null value removes the key, as `c[k] = null` does (`(Col-Assign)`,
            //     `(Col-Remove)`);
            //   * @C163 — a DENSE record or struct-enum slot has no null to hold, so the null is
            //     the slot type's default, as `e?` gives it (`(N-Default)`); a type with no
            //     default refuses the store, as it refuses `e?`.
            let keyed = kept && self.is_keyed_element_place(to);
            let dense = kept && !keyed;
            let no_default = if dense {
                self.data.has_default(slot_tp.base()).err()
            } else {
                None
            };
            let spelled = slot_tp.base().source_name(&self.data);
            if let Some(reason) = no_default {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a nullable value is stored into a `{spelled}` slot, which has no null and \
                     no default ({reason}) — discharge it with `?? <value>` or `!`, or declare the \
                     field `{spelled}?`"
                );
                if through_link {
                    s_type = s_type.base().clone();
                }
            } else {
                let consequence = if keyed {
                    Some(
                        "when it is null the key is removed, as `c[k] = null` removes it"
                            .to_string(),
                    )
                } else if dense {
                    Some(format!(
                        "when it is null the slot takes `{spelled}`'s default, as `?` gives it"
                    ))
                } else {
                    None
                };
                let what = if through_link {
                    format!("the place that `{}` names", self.vars.name(var_nr))
                } else {
                    "the assignment target".to_string()
                };
                self.nstore_unwrap_report_as(
                    &inner,
                    slot_tp.base(),
                    &what,
                    None,
                    false,
                    consequence.as_deref(),
                    None,
                );
                if dense {
                    // The default is the SLOT's: a `Circle?` written into a `Shape` field takes
                    // `Shape`'s first variant, not `Circle`'s zero.  A variant's value is a
                    // `Shape` value, so reading it as `Shape?` changes no representation; the
                    // value keeps its own deps, which say whose store it is to free.
                    let mut tp = Type::Optional(Box::new(slot_tp.base().with_deps_of(&inner)));
                    self.handle_default_fallback(slot_tp, code, &mut tp);
                    s_type = tp;
                }
            }
        }
        // @FR-O-Latest, `(O-Witness)` — on pass 2 a binding's borrow list is rebuilt from its
        // first assignment from a CALL: what the pass's earlier assignments to it contributed is
        // cleared there.  A dep list is one per binding, flow-insensitively, so without the
        // clear a local that viewed a store before it took a call's result (`x: H = s.h ?? b;
        // x.id = 7; x = mk(9)`) still read as that view at the rebind, and the store it
        // displaced was dropped one rebind late (loft-suite `H-Move/1628`, both backends).
        // First, and not last: replacing at every assignment drops what the binding's other
        // assignments contributed — that form freed the caller's vector under a sibling
        // `t = head_dense(qd)` (`USE AFTER FREE`).
        //
        // It was written to drop the guess pass 1 published for a callee it had not read;
        // pass 2 now starts every list empty (`@FR-O-Borrow-Final`), so no pass-1 entry is left
        // for it to drop, and that cell passes without it.
        //
        // A CALL, and only a call, opens it: that is the producer whose deps are not the
        // caller's to know.  Every other
        // right-hand side is made of things pass 1 can already see, and clearing on pass 1's
        // behalf where it was right is how the stdlib stopped loading (`Unknown variable
        // 'result'`) when this was first written as a pass-1 strip.
        //
        // "A call" means one to a function with a BODY.  An operator or a bodiless `#rust`
        // native publishes fixed deps that pass 1 reads correctly — and `Value::Call` covers
        // those too, `v[0]` among them — so the test is on the CALLEE, not on the node.
        //
        // And it means one whose callee this site can READ.  A `CallRef` goes through a fn-ref
        // whose target is not known statically, so the premise above — "pass 1 published a guess
        // and pass 2 has the truth" — cannot be established for it; clearing there is done on
        // the assumption that pass 1 was wrong.  Measured: it is not always.  A `??`-joining
        // lambda called through a local (`g = fn(q: vector<integer>?) -> vector<integer>
        // { q ?? [7, 8] }`) returns its ARGUMENT's store on the non-null arm, and the borrow
        // recording that is contributed by the `??` materialisation, not by the call at all —
        // so the clear wiped a dep no call-result guess had put there and nothing re-added it.
        // The binding then read OWNS, the loop freed the caller's vector, and the second pass
        // through that arm saw an empty one.
        //
        // A dep list is one list per binding for every route that writes it, so a wholesale
        // clear can only be justified where the site knows which route it is correcting.  For a
        // direct call it does; for a `CallRef` it does not, and the conservative answer there is
        // to leave pass 1's list alone — an over-kept borrow leaks at worst, while an
        // over-cleared one frees a store somebody else still holds.
        let call_has_body = match code.unspan() {
            Value::Call(d, _) => {
                // Asked on pass 2, where pass 1 has given every callee its body, one the walk
                // reads after this body too: so a placed callee has its own.
                !matches!(self.data.body(*d).code(), Value::Null)
                    || self.data.bodied_elsewhere.contains(d)
            }
            _ => false,
        };
        let rebuild_call_deps = match to.unspan() {
            Value::Var(v_nr)
                if !self.first_pass
                    && op == "="
                    && call_has_body
                    && self.vars.exists(*v_nr)
                    && !self.vars.is_argument(*v_nr)
                    // A `&` link's deps name the PLACE it links, which a whole write copies
                    // into (`@FR-B-Ref-Write`): the call's result never becomes the binding's,
                    // so there is no guess of the call's to correct.  Cleared, the link read
                    // OWNS, its bind copied the field, and the write landed in the copy.
                    && !self.vars.is_amp_link(*v_nr)
                    && !s_type.is_unknown()
                    // …and the SLOT must be resolved too.  `is_equal(Unknown, τ)` is TRUE, so
                    // without this a generic's still-unknown local passes the equality test and
                    // is rewritten to `Unknown` carrying an empty dep list.
                    && !self.vars.tp(*v_nr).is_unknown()
                    && self.vars.tp(*v_nr).is_equal(&s_type)
                    && self.vars.tp(*v_nr).depend() != s_type.depend()
                    && self.vars.mark_pass2_rebuilt(*v_nr) =>
            {
                Some(*v_nr)
            }
            _ => None,
        };
        if let Some(v_nr) = rebuild_call_deps {
            let kept: Vec<u16> = self
                .vars
                .tp(v_nr)
                .depend()
                .into_iter()
                .filter(|&d| self.vars.label(d).starts_with("__vdb_"))
                .collect();
            let cleared = self
                .vars
                .tp(v_nr)
                .with_deps(&crate::data::Deps::frame(kept));
            self.vars.set_type(v_nr, cleared);
        }
        // `@FR-B-Copy` — a plain bind out of a CAPTURE copies, and the RECORD former had no
        // lowering that did.  A closure reaches its capture through the closure record, so the
        // source arrives as `OpGetDbRef(__closure, off)` carrying a dep on that record: right
        // for the READ, wrong for the BINDING it initialises, because a dep is what every
        // owns-vs-borrows site reads as *this names storage reached through something else*.
        // `e = c` inside a closure was therefore an alias and `e.a = 99` reached the captured
        // `c`, where the same bind out of a PARAMETER — the same shared heap value, arriving
        // as a bare `Var` — has always copied (loft#1489, the record twin of the collection
        // cell `classify_vec_bind` answers).
        //
        // Copied into a WORK-REF rather than into the binding's own store, which is the shape
        // `materialize_view_return` already uses for this question at a RETURN.  The binding
        // then views a record THIS frame owns and frees, so no record decoder has to learn a
        // new source spelling — and there are two of them, one per backend, which is how a
        // divergence starts.  Stripping the dep instead was measured: it leaves an owner whose
        // "own" store is the CAPTURE's, and the frame's release then kills it under the
        // closure (`USE AFTER FREE … type=S` on both backends).
        //
        // `@FR-N-Shape` — `τ` and `τ?` take the same road, so the scrutinee is PEELED and a
        // nullable capture copies exactly as its dense twin does.  What the `?` changes is that
        // the source may hold NOTHING, and `OpCopyRecord` of an absent source leaves the
        // destination an allocated EMPTY record: presence standing in for absence.  So the copy
        // runs under the same guard `materialize_view_arms` uses at a return — an
        // absent source hands on the null sentinel and allocates nothing.  Measured: without it
        // `c: S? = null; e = c; e.a ?? -1` inside a closure answered 0 where the same two lines
        // outside one answer -1, on both backends.
        //
        // The capture read is `OpGetDbRef(__closure, off)`, a pure read of a record field, so
        // evaluating it in the test and again in the copy is a duplicate load and nothing else.
        // A struct-enum is shared as a struct is (`Parser::closure_attr_type`), so its bind
        // copies the same way, and the binding keeps the enum's type.
        if op == "=" && var_nr != u16::MAX {
            s_type = self.copy_captured_record(code, s_type);
        }
        // `@FR-C-Num` — a numeric WIDENING into a variable is the same implicit conversion it is
        // into an argument, a field, an element or a return, all of which reach `convert`; the
        // variable seam instead retyped the variable to the value's type, so `f: float = a`
        // (and `f = a` on a `float` local) was refused as "cannot change type from float to
        // integer" — naming the change backwards, for a program the conversion table admits.
        if op == "="
            && let Value::Var(v) = to.unspan()
            && let target = self.vars.tp(*v).clone()
            && self.changes_representation(&s_type, &target)
            && self.convert(code, &s_type, &target)
        {
            s_type = match converted_members(code) {
                Some(members) => target.with_member_deps_of(members),
                None => target,
            };
        }
        // `(E-Asgn-Compound)` — a compound write stores `v₁ op v₂`, never the right side itself,
        // so the right side's type says nothing about the place's.  Retyping the variable to it
        // refused `f += 1` on a `float` as a change "from float to integer" and `a -= 1` over
        // `OpMin(self: V, o: integer)` as one "from V to integer" (loft#1819); the composed
        // value is judged against the place in `towards_set` instead.  A record place never
        // takes the right side's type, even an equal one: its DEPS would make `a -= b` a
        // borrow of `b`, and `a` would no longer free the record it owns.  A collection or a
        // text place keeps this seam: its `+=` appends, and its element type may be decided
        // here.
        let place_tp = match f_type.base() {
            Type::RefVar(inner) => inner.as_ref(),
            _ => f_type,
        };
        let compound_keeps_place = op != "="
            && matches!(
                place_tp.base(),
                Type::Integer(_)
                    | Type::Float
                    | Type::Single
                    | Type::Boolean
                    | Type::Character
                    | Type::Reference(_, _)
                    | Type::Enum(_, _, _)
            )
            && (matches!(
                place_tp.base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            ) || !matches!(
                (place_tp.base(), s_type.base()),
                (Type::Integer(_), Type::Integer(_))
                    | (Type::Float, Type::Float)
                    | (Type::Single, Type::Single)
                    | (Type::Boolean, Type::Boolean)
                    | (Type::Character, Type::Character)
            ));
        // A TEXT place's `+=` appends the right side's rendering, as `t + x` does, so a right
        // side that is not text leaves the place a text.
        let text_appends_rendering = op != "="
            && matches!(place_tp.base(), Type::Text(_))
            && Self::appends_rendering(&s_type);
        // A tagged-slot read the store's conversion built (`enum_slot_read_named`) names the
        // record it reads in its own result type; the bind adopts that borrow (`@FR-B-View`),
        // which the conversion — answering only yes or no — cannot hand back itself.
        let s_type = match code.unspan() {
            Value::Block(bl)
                if op == "="
                    && bl.name == "enum_slot_read_named"
                    && !bl.result.depend().is_empty() =>
            {
                s_type.with_deps_of(&bl.result)
            }
            _ => s_type,
        };
        // @C168: a compound assignment (`h += …`, `x *= …`) changes what its target holds and
        // never says what KIND of thing it is; where pass 1 could not type the target's bind (a
        // function declared further down), the operand must not type it in the bind's place —
        // `h = mk(); h += [R { … }]` made `h` a `vector<R>` on pass 1, and pass 2 refused the
        // hash, sorted or index the function answers as a type change.
        let leaves_untyped = op != "=" && self.untyped_on_pass1(var_nr);
        // `@FR-Col-Insert`, @PLN85 cluster V — a vector `+=` appends INTO the place, so the
        // place keeps its own type as it keeps its own backing: a nullable source
        // (`s: vector<integer>?`) appends nothing when absent and never makes the destination
        // a `τ?` (it was widened by `(N-Join)`'s nullable arm, as a WRITE of the source would
        // be, and `len(c)` then warned about a null `c` that cannot be).  The element type
        // still comes from the source, where pass 1 left it to decide.
        let append_source =
            if preserve_append_backing && matches!(s_type.base(), Type::Vector(_, _)) {
                s_type.base().clone()
            } else {
                s_type.clone()
            };
        // `@FR-B-Ref-Write` — a whole write THROUGH a `&` link writes its place and leaves the
        // link what it was, so the link keeps its type; only a re-point (`r = &q`, the `&` the
        // parse saw on the value) binds it anew.  Re-typed to the value, a link of a tagged slot
        // (`r = &p.inner`, typed `__nullable<I>`) became the pointer `I?` it holds no copy of,
        // and the slot write `towards_set` emits for it was refused as one ending the link
        // (@PLN236 P2-D7).
        let writes_through_link = op == "="
            && matches!(to.unspan(), Value::Var(v) if self.vars.is_amp_link(*v))
            && (!self.assign_rhs_link || self.produces_whole_record(code))
            && !crate::env_once!(std::env::var_os("LOFT_NO_TAGGED_LINK_WRITE").is_some());
        if !compound_keeps_place
            && !text_appends_rendering
            && !leaves_untyped
            && !writes_through_link
        {
            self.change_var(to, &append_source);
        }
        // `@FR-F-Order` — a local that pass 1 could not type (its value reads an item declared
        // further down) has its type from `change_var` above by now, and every route below asks
        // the target what it is; asked with pass 1's `Unknown`, a vector concatenation was built
        // into a local nothing created.  Read here, the route is the declared-first program's.
        let settled_type;
        let f_type = if !self.first_pass
            && var_nr != u16::MAX
            && matches!(f_type.base(), Type::Unknown(_))
            && matches!(to.unspan(), Value::Var(v) if *v == var_nr)
        {
            settled_type = self.vars.tp(var_nr).clone();
            &settled_type
        } else {
            f_type
        };
        // A local holding a character count (`n = len(p)`, `i += len(pat)`): a text
        // bound read from it counts characters.  Another plain assignment ends that.
        if let Value::Var(lhs) = to.unspan() {
            let chars = self.counts_text_chars(code);
            if chars && matches!(op, "=" | "+=" | "-=") {
                self.vars.char_count_locals.insert(*lhs);
            } else if op == "=" {
                self.vars.char_count_locals.remove(lhs);
            }
            // One holding a byte offset (`i = s.find(x)!`, `i += size(pat)`) is its mirror; it
            // stays one while only plain numbers are added to it.
            let steps = matches!(op, "+=" | "-=");
            if self.holds_byte_offset(code) && (steps || op == "=") {
                self.vars.byte_offset_locals.insert(*lhs);
            } else if !steps || chars {
                self.vars.byte_offset_locals.remove(lhs);
            }
        }
        // @PLN110 3a — track `n = len(s)` so `for i in 0..n` keeps the strict-index
        // bound.  Any OTHER assignment to `n` drops the entry: a miss is the right
        // failure for an advisory lint, a false warning is not.
        if let Value::Var(lhs) = to.unspan() {
            let bound = match code.unspan() {
                Value::Call(d, largs)
                    if op == "="
                        && matches!(
                            self.data.def(*d).original_name().as_str(),
                            "len" | "LengthVector"
                        )
                        && largs.len() == 1 =>
                {
                    crate::parser::operators::vec_key(&largs[0], &self.data)
                }
                _ => None,
            };
            match bound {
                Some(vk) => {
                    self.vars.len_bound_locals.insert(*lhs, vk);
                }
                None => {
                    self.vars.len_bound_locals.remove(lhs);
                }
            }
        }
        if preserve_append_backing {
            for d in self.vars.tp(var_nr).depend() {
                self.vars.make_independent(var_nr, d);
            }
            self.vars.depend_on_all(var_nr, &saved_backing);
            if !viewed_argument_before {
                self.vars.forget_viewed_argument(var_nr);
            }
        }
        // Plan-22 phase 02d-vi — bypass the text-special branch
        // when the LHS is auto-deref'd boxed text.  The general
        // path (towards_set + call_to_set_op + maybe_prepend_cell_alloc)
        // already has the right OpGetText → OpSetText mapping
        // (added in 02d-iv) and alloc-preamble logic (02d-iii.d/v).
        // The text-special branch's argument-promotion + work-buffer
        // logic doesn't apply to boxed-text locals — they're
        // already a Reference(__cell_text, _), not an argument
        // and not a plain text Var.
        // `.base()`, matching the `+=` test six lines below: a boxed `text?` local is a
        // boxed text local (`@FR-N-Shape`), and the text-special branch applies to neither.  Spelled
        // bare here, it sent a nullable one down that branch and emitted `Set(65535, â¦)`.
        let is_boxed_text_lhs = matches!(f_type.base(), Type::Text(_))
            && self.extract_boxed_var_from_lhs(to).is_some_and(|v_nr| {
                self.vars.exists(v_nr)
                    && crate::parser::vectors::boxed_cell_def(self.vars.tp(v_nr), &self.data)
                        .is_some()
            });
        // A TUPLE ELEMENT of text type takes its own lowering, because text concat
        // is inherently variable-based: every route below builds through a destination VARIABLE
        // (`OpAppendText(var, …)`) and a tuple slot is not one.  Minting a work variable and
        // appending into it — which is what this branch used to do here — produced an append
        // that was never written back: codegen then saw a variable naming no slot, SIGSEGV on
        // the interpreter and a compile error on native.
        //
        // So build the sequence the `=` branch already builds for a self-reference — clear a
        // work text, append the CURRENT value, append the operand — and finish it with the
        // `TuplePut` a tuple slot is written through.  Reading the place for the append and
        // writing it back addresses it twice, which `(E-Asgn-Compound)` permits here: a tuple
        // root is a plain variable and the index is a constant, so there is no addressing to
        // duplicate.
        // `@FR-L-CapWrite` — `s += x` on a text a closure writes.  The local is a cell, so the
        // text branch below (which appends into a destination VARIABLE) does not apply and the
        // general path has no text `+=` (loft#2297).  The tuple element's sequence serves: a
        // work text gets the current value and the operand, and the cell takes it back.
        if op == "+="
            && is_boxed_text_lhs
            && let Some(cell) = self.extract_boxed_var_from_lhs(to)
        {
            let work = self.vars.work_text_of(f_type, &mut self.lexer);
            let mut ls = vec![
                self.cl("OpClearText", &[Value::Var(work)]),
                self.cl("OpAppendText", &[Value::Var(work), to.clone()]),
            ];
            ls.extend(self.text_append_ops(code, &s_type, work));
            ls.push(self.cl(
                "OpSetText",
                &[Value::Var(cell), Value::Int(0), Value::Var(work)],
            ));
            *code = Value::Insert(ls);
            return Type::Void;
        }
        if op == "+="
            && matches!(f_type.base(), Type::Text(_))
            && !self.first_pass
            && let Some(tuple_lhs) = extract_nested_tuple_lhs(to)
        {
            let work = self.vars.work_text_of(f_type, &mut self.lexer);
            let mut ls = vec![
                self.cl("OpClearText", &[Value::Var(work)]),
                self.cl("OpAppendText", &[Value::Var(work), to.clone()]),
            ];
            ls.extend(self.text_append_ops(code, &s_type, work));
            ls.push(build_nested_tuple_assign(to, &tuple_lhs, Value::Var(work)));
            *code = Value::Insert(ls);
            return Type::Void;
        }
        if matches!(f_type.base(), Type::Text(_)) && !is_boxed_text_lhs {
            // A text assignment needs somewhere to assign TO. Every other type
            // falls through to the general operator dispatch, which refuses a
            // non-place left side ("Not implemented operation = for type
            // integer" is what `5 = 6` gets); this arm intercepts text first and
            // used to hand `assign_text` a target that names no variable — which
            // reached codegen as a load of variable 65535 and took the whole
            // compiler down with an index-out-of-bounds.
            //
            // The case that finds this is not the silly one. A file-scope
            // `W: text = ""` is a CONSTANT, inlined at each use, so `W = "x"`
            // from inside a function is an assignment to a literal — and it is
            // an easy thing to write, because the same declaration for an
            // `integer` is refused with a message.
            if var_nr == u16::MAX
                && lhs_base_var(to, &self.data) == u16::MAX
                && !Self::roots_in_open_field(to)
            {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "the left side of this assignment is a value, not a variable. A \
                         file-scope `NAME: text = …` is a CONSTANT — it is inlined at every \
                         use, so there is nothing to assign to. Declare it inside a function, \
                         or wrap it in a zero-argument function and call that"
                    );
                }
                return Type::Void;
            }
            // @PLN25 slice (c): `.base()` so a `text?` accumulator routes to assign_text
            // (`OpAppendText`) like plain text. `s += x` on a null `text?` is ignored at
            // runtime (the append skips a null dest — a non-null text can never be null);
            // a non-null `text?` appends normally. Propagate: null stays null.
            // auto-promote text argument to local String on first mutation.
            let effective_var = if self.first_pass
                && var_nr != u16::MAX
                && self.vars.is_argument(var_nr)
                && (op == "=" || op == "+=")
            {
                self.promote_text_param(var_nr)
            } else {
                var_nr
            };
            self.assign_text(code, &s_type, to, op, effective_var);
            return Type::Void;
        }
        if self.assign_refvar_text(code, f_type, &s_type, op, var_nr) {
            return Type::Void;
        }
        if self.assign_refvar_vector(code, f_type, &s_type, op, var_nr, amp_collection_bind) {
            return Type::Void;
        }
        // @C185 — a template's `&T` whole write keeps its value as written for the instances
        // that write into the place: the copy below is the template's own lowering.
        let template_value = (op == "="
            && var_nr != u16::MAX
            && !self.first_pass
            && self.template_param_write(var_nr))
        .then(|| code.clone());
        // Rewrites `code` into an owned copy and returns false, so the general path
        // still emits the `Set(out, …)` that transfers it: what is published is a store, not a view.
        self.assign_refvar_reference(code, f_type, &s_type, op, var_nr);
        if var_nr != u16::MAX && self.create_vector(code, f_type, op, var_nr, snapshot_len) {
            return Type::Void;
        }
        // P193: rewrite `local: keyed_collection<T> = []` to
        // `Set(v, Null)` so codegen's gen_set_first_keyed_null fires
        // at the declaration site (not lazily on first write).
        // Falls through to the standard assign path which emits
        // Set(v, code) — codegen then takes the Null arm.
        if var_nr != u16::MAX && !self.first_pass && Self::create_keyed(code, f_type, op, var_nr) {
            // `@FR-B-Ref-Write`, `@FR-B-RefType-Return` — a `&`-linked keyed container
            // (`a = &b.h` or a hoisted `-> &hash/sorted/index` place-return `__vplace_N`)
            // shares its host's slot rather than owning a dedicated wrapper store: `Set(v, Null)`
            // would either no-op (`inline_ref`) or reset the host's whole store (`OpDatabase`).
            // Clear the keyed claim pointer in place instead.
            if self.keyed_place(var_nr, f_type)
                && let Some(kt) = self.keyed_type_id(place_type(f_type))
            {
                let clear = self.keyed_place_clear(var_nr, kt);
                if matches!(f_type, Type::Optional(_)) {
                    let reset = self.cl(
                        "OpSetInt4",
                        &[Value::Var(var_nr), Value::Int(0), Value::Int(0)],
                    );
                    let test = self.cl("OpRefIsNull", &[Value::Var(var_nr)]);
                    *code = crate::data::v_if(test, Value::Null, Value::Insert(vec![clear, reset]));
                } else {
                    *code = Value::Insert(vec![clear]);
                }
                return Type::Void;
            }
            // `@FR-L-CapRebind` — `c = []` over a store a closure record holds empties a FRESH
            // store, as every other keyed rebind does ([`Parser::keyed_rebind_mint`]).
            if crate::parser::vectors::owns_keyed_store(f_type)
                && let Some(kt) = self.keyed_type_id(f_type)
                && let Some(mint) = self.keyed_rebind_mint(var_nr, kt)
            {
                *code = Value::Insert(vec![mint, v_set(var_nr, Value::Null)]);
                return Type::Void;
            }
            // Don't return here — let the standard pipeline emit
            // Set(v, Null) so codegen sees it.  No further special-
            // case handling needed: the rest of the pipeline tolerates
            // `code == Value::Null`.
        }
        // vector-typed field whole-replacement.
        // `s.v = fresh` (RHS is a vector variable/expr) used to silently drop
        // the assignment because towards_set's vector branch returned bare
        // `val`.  `s.v = []` likewise leaked through to the Insert bypass at
        // the end of this function with no SET operator emitted.  Both cases
        // are now rewritten to `OpClearVector(s.v)` (+ `OpAppendVector` when
        // there is RHS data to copy in).
        //
        // P261 (2026-05-13): the third case — `s.v = [literal items]` —
        // previously fell through to the Insert bypass without an
        // OpClearVector prefix, so the literal's element-construction
        // ops appended to the existing items instead of replacing them.
        // Fixed by prepending OpClearVector to the literal's
        // statement list — the existing element-construction ops then
        // run on a fresh-empty field.
        //
        // Skipped:
        // - RHS type is non-Vector (e.g. `b.data = f#read(...)` where f#read
        //   returns text) — preserve the historical silent no-op rather than
        //   emit a type-mismatched OpAppendVector.
        //
        // `.base()` peels the `?`.  A `vector<T>?` field is
        // `Optional(Vector(...))`, which this selector did not match, so the whole
        // replace was skipped and `q.xs = [9]` left the literal's element-construction
        // ops appending to what the field already held: `=` silently meant `+=`, and
        // assigning `[9]` over `[7, 8]` read back as three elements on both backends.
        // An `Optional(τ)` field lays out exactly like `τ` (@PLN25 slice (b)), so the
        // replace it needs is the same one — the `?` is about what the field may hold,
        // not about how it is stored.
        //
        // And a CAPTURED collection is the same lvalue wearing a different op.
        // @PLN93 taught the APPEND path that a capture resolves to `OpGetDbRef` of the
        // closure-record field rather than to `OpGetField` (`is_captured_dbref` exists for
        // exactly that), and the REPLACE path was never told.  Both of this site's symptoms
        // followed from the one omission: a LITERAL right-hand side still had @PLN93's
        // build-into-the-target path to run, so it appended to what was already there
        // (`v = [7,7]` over `[1,2]` read back `[1,2,7,7]`), while every other right-hand
        // side had nothing to run at all and the statement collapsed to a bare read of its
        // RHS — the emitted lambda for `c = src` is one `OpGetDbRef` and no store, a write
        // dropped in silence.  This is P261's case and the field's case a third time: the
        // selector, not the lowering, is what keeps being too narrow.
        if !self.first_pass
            && op == "="
            && var_nr == u16::MAX
            && matches!(f_type.base(), Type::Vector(_, _))
            && (self.is_field(to) || self.is_captured_dbref(to))
            && self.assign_vector_field(code, to, f_type, &s_type, &lhs_parent_tp, snapshot_len)
        {
            return Type::Void;
        }
        // Keyed-collection STRUCT FIELD replace: `s.h = [..]` where
        // `s.h: sorted`/`hash`/`index<T[K]>`.  The vector-field branch above
        // handles `s.v = [..]`; the keyed analog used to fall through to the
        // Insert bypass with no op emitted (silent no-op + leak) AND the
        // keyed-field write was never recognised by `check_ref_mutations`
        // (rejecting a `&` param as unmodified — see find_field_written_vars).
        // Prefix the literal with `OpClearKeyed(field, kt)`, which
        // `remove_claims`-frees the contents and zeroes the field's claim
        // pointer; the literal's element-construction ops then run on an empty
        // collection.  Mirrors the keyed-LOCAL clear (via OpDatabase)
        // but for the in-struct claim shape.
        //
        // This covers a NON-EMPTY literal for the same reason the
        // vector branch above does.  Only the empty one was cleared, so
        // `s.h = [a, b]` appended to whatever the field already held and `=`
        // silently meant `+=`: assigning twice left four elements rather than
        // the two just written.
        //
        // loft#898 — a MULTI-INDEXED field is no longer excluded.  Its records are
        // shared with a sibling view, so the clear used to free what the sibling
        // still held and the exclusion traded that use-after-free for an append
        // (`=` silently meaning `+=` on a group).  `keyed_group_clear` now emits a
        // clear that releases the records exactly once, through their owner, and
        // resets the other routes to them — so the group takes the same replace
        // every other keyed field gets.
        //
        // loft#922 — `s.h = null` takes the same clear, for the same reason the vector
        // field above does: a keyed field holds a claim pointer with no spelling for
        // *absent* that is not *empty*, so releasing what it holds is the closest honest
        // meaning the storage has, and dropping the statement left the field holding
        // records the author had said to let go.
        //
        // The kinds are all five, not the three this selector used to name: `spatial`
        // (Radix) and the text-keyed trie fell out of the match and so kept the whole
        // defect this branch exists to fix — on a `spatial` field `=` still
        // meant `+=` (a one-element literal over one element read back as two) and `= []`
        // still did nothing at all.  The keyed-LOCAL path below already lists all five.
        //
        // And a CAPTURED keyed collection is the same lvalue wearing a different
        // op, which is the fourth time this family's selector has been the narrow part while
        // the lowering was right (P261, this).  A capture resolves to
        // `OpGetDbRef` of the closure-record field rather than to the `OpGetField` a struct
        // field gives, so `is_field` alone answered "not a field" and the whole branch was
        // skipped: `m = [Row { … }]` inside a closure read back EMPTY at every keyed kind,
        // while the identical rebind of a captured VECTOR was correct (the vector branch
        // above knows this same difference) and the identical keyed collection
        // reached through a captured STRUCT FIELD was correct throughout.
        //
        // The literal ARRIVES differently through a capture, and that is the second half: it
        // is a `Block` whose ops build straight into the destination (@PLN93's
        // build-into-target), where a struct field gets a `Value::Insert` of the same ops.
        // Both want the clear FIRST — the construction then fills an emptied collection —
        // and asking "does this right-hand side construct in place?" through
        // `value_writes_into` is the same question the vector branch asks, for the same
        // reason: a comprehension that merely NAMES its destination builds a fresh
        // collection and must not be cleared before it reads its source.
        let captured_dest = self.is_captured_dbref(to);
        let builds_into_dest =
            matches!(&*code, Value::Block(_)) && captured_dest && self.value_writes_into(code, to);
        let keyed_field_write = !self.first_pass
            && op == "="
            && var_nr == u16::MAX
            && (self.is_field(to) || captured_dest)
            && (matches!(&*code, Value::Insert(_))
                || builds_into_dest
                || matches!(s_type, Type::Null));
        if keyed_field_write && let Some(kt) = self.keyed_type_id(f_type) {
            let clear = self.keyed_group_clear(to, kt, &lhs_parent_tp);
            if builds_into_dest {
                // The construction is one opaque block: put the clear in front of it rather
                // than at its end, or the clear erases what the block has just built.  A
                // literal that stages its reads of the destination (`build_snapshot_len`) takes
                // the clear right after them, ahead of its first element (P17-D10).
                if let Value::Block(bl) = code
                    && snapshot_len > 0
                    && snapshot_len <= bl.operators.len()
                {
                    for (i, op) in clear.into_iter().enumerate() {
                        bl.operators.insert(snapshot_len + i, op);
                    }
                    return Type::Void;
                }
                let mut ops = clear;
                ops.push(code.clone());
                *code = Value::Insert(ops);
                return Type::Void;
            }
            // A literal: run the clear before the element-construction ops, so they build into
            // an empty collection instead of appending to the old one — after the literal's
            // staged reads of the destination (`build_snapshot_len`), which `(E-Asgn)` reduces
            // before the write (P17-D10).
            if let Value::Insert(ls) = code {
                let at = snapshot_len.min(ls.len());
                for (i, op) in clear.into_iter().enumerate() {
                    ls.insert(at + i, op);
                }
            } else {
                // `= null`: the clear, and then — for a nullable field — the ABSENT mark in its
                // slot, as `s.items = null` writes a vector field's.  The clear alone left
                // `s.h == null` answering false after `s.h = null` (@C118, `(F-Render)` and
                // `==` read absence from the slot).
                let mut ops = clear;
                if matches!(f_type, Type::Optional(_)) {
                    #[allow(clippy::cast_possible_wrap)]
                    let absent = crate::keys::DbRef::ABSENT_REC as i32;
                    ops.push(self.cl(
                        "OpSetInt4",
                        &[to.clone(), Value::Int(0), Value::Int(absent)],
                    ));
                }
                *code = Value::Insert(ops);
            }
            return Type::Void;
        }
        // `local_v = other_var_v` where the RHS is a bare vector
        // Var read (not a fresh-storage Block / Call / slice).  The standard Set
        // path would emit `Set(v, Var(rhs))`, which makes v ALIAS rhs's storage:
        //  - when rhs later goes out of scope its storage is freed → v
        //    dangles → next `len(v)` returns 0 or SEGVs.
        //  - when this is v's FIRST assignment (its own store not yet
        //    allocated) the alias path never gives v a stack slot → v lands on
        //    u16::MAX → `generate_var` asserts (codegen.rs:2669), or with a
        //    trailing `+=` v silently stays empty and rhs corrupts.
        // Fix (mirrors the slice-materialise branch above): give v its OWN store
        // — `insert_new` when v doesn't own one yet (first assignment), else
        // clear v's existing store (reassignment) — then `OpAppendVector` deep-
        // copies rhs's elements in.  Vectors are copy-semantics, so v is fully
        // independent of rhs afterwards.  Fires on BOTH passes (change_var sets
        // v's type each pass — preserving an existing dep; the alloc/append emit
        // on the second), so the __vdb_N dep is created consistently, exactly as
        // the materialise path at lines ~995 does.  Element type is read from the
        // RHS (s_type) so an untyped `b = a` (f_type Unknown) is covered too.
        // @PLN85 D-own-1 / @C86 — classify ONCE (the pure selector), then apply
        // the one mechanism per verdict.  Rule rationale lives on the `VecBind`
        // variants (the @C86 whole-value-copy contract, the p379 borrowed-base
        // view, the #426 routed-forward exclusions).
        // A `& vector` bind opts into aliasing (B-Ref-Write): SKIP the @C86 deep-copy so
        // the plain-assign path shares the source's DbRef and marks `d` non-owning (its
        // dep names the source).  Plain `d = v` (no `&`) still classifies + copies.
        // `@FR-B-Copy` / `@FR-O-Complete` — a vector local bound from a VALUE BRANCH
        // (`x = if c { a } else { b }`, a `match`, a `??`) is written out per arm, so each
        // arm's tail gets the lowering a single bind of that tail has: a whole variable and
        // an owned field read are COPIED through the selector below, and every other arm
        // keeps the value it has (a literal's or a call's own buffer, an index read's view).
        // Bound as one value, the branch handed the local the chosen arm's STORE — a write
        // through `x` reached `a` — on every spelling, whether or not `x` held a value
        // before.  The vector copy has its one home in this routine, which is why the
        // rewrite happens here and not in the post-parse per-arm lift that serves records.
        if !amp_vector_bind
            && op == "="
            && var_nr != u16::MAX
            && matches!(to.unspan(), Value::Var(v) if *v == var_nr)
            && matches!(f_type.base(), Type::Unknown(_) | Type::Vector(_, _))
            && matches!(s_type.base(), Type::Vector(_, _))
            // Not a promoted return buffer (calls.md F-Ret): the caller receives the value
            // THROUGH it, so every arm fills it in place and the return adopts or
            // materialises the join — the value form is that mechanism.
            && !self.is_hidden_param(var_nr)
            && self.sink_vec_bind_into_arms(code, to, var_nr, f_type, &s_type, &lhs_parent_tp)
        {
            return Type::Void;
        }
        let vec_bind = if amp_vector_bind {
            VecBind::NotABind
        } else {
            self.classify_vec_bind(code, op, var_nr, f_type, &s_type)
        };
        if !matches!(vec_bind, VecBind::NotABind) && matches!(s_type.base(), Type::Vector(_, _)) {
            self.lower_vec_copy_bind(code, &vec_bind, to, var_nr, &s_type, &lhs_parent_tp, false);
            return Type::Void;
        }
        // `local_s = keyed_expr` where the LHS is a KEYED-collection
        // LOCAL (`sorted`/`hash`/`index`).  The standard Set path emits
        // `Set(s, …)` which `gen_put_var` cannot lower (no `OpPut*` arm for
        // keyed kinds → `Unknown var … type sorted<…>` panic), and a naive
        // alias would dangle when a loop-local RHS is freed (the vector
        // bug, for keyed kinds).  Fix: deep-copy via `OpReplaceKeyed`, which does
        // `remove_claims(dest)` (frees s's prior collection + resets its
        // store header) then `copy_claims(src, dest)` — the per-kind
        // deep-copy that rebuilds the bucket/tree index from scratch
        // (`copy_claims_seq_vector` / `_hash_body` / `_index_body`).  This is
        // the same machinery that deep-copies a keyed FIELD when its owning
        // struct is copied; here we route the local-assignment shape through
        // it.  NOTE: unlike `OpCopyRecord` there is NO `copy_block` step —
        // a keyed local's slot is a `DbRef` to a dedicated store, so the
        // collection header lives at (store, 1, 8); copy_block'ing
        // `size(tp)` bytes there corrupts the store (the failure mode of the
        // first attempt).  `s = []` (empty literal) and first-declaration
        // go through `create_keyed` above and are unaffected.
        //
        // @PLN48 — a Radix (spatial) reassignment deep-copies through the same
        // `OpReplaceKeyed` as the other keyed kinds; `copy_claims_radix_body` backs it.
        // Replaces the old "not yet supported" gate.  All five kinds come from
        // `keyed_type_id`, the one list, so this site and the FIELD site above cannot
        // drift apart again (loft#922).
        // And NOT through a `&`.  `keyed_type_id` answers the KIND question and
        // peels the link, because the append routes need a `&hash<E[k]>` to resolve to the
        // hash's id.  This site asks something else: may the destination's own contents be
        // REPLACED in place.  A `&` parameter's whole-value assignment is a rebind
        // — it installs a store the callee minted and displaces the caller's binding, with a
        // witness protecting the entry store — so replacing through it writes the callee's
        // records into a collection two frames down.  Measured: `fn set(x: &hash<E[k]>) { x =
        // mk(9); }` reached through a PLAIN forwarder left the caller's hash reading `9:9`
        // where it must still read `1:1,2:2` (`1291-a-keyed-write-back-does-not-release-the-
        // callers-store`).
        let keyed_kt = if !self.first_pass
            && op == "="
            && var_nr != u16::MAX
            && (crate::parser::vectors::owns_keyed_store(f_type)
                || self.keyed_place(var_nr, f_type))
        {
            self.keyed_type_id(place_type(f_type))
        } else {
            None
        };
        // Keyed-collection LOCAL replace: `s = [a, b]` where
        // `s: sorted`/`hash`/`index`/`radix`/`trie<T[K]>`.  The literal arrives
        // as element-construction ops that APPEND, so without a clear in front
        // `=` meant `+=` on a local exactly as it did on a field: assigning
        // twice left both literals' elements.  `Set(s, Null)` is the local
        // clear — the same lowering `s = []` takes (P193 `create_keyed`),
        // which codegen turns into the `OpDatabase` store reset.  It also gives
        // the slot its init when a literal is the local's FIRST assignment,
        // which is what `create_keyed` does for the empty one.
        //
        // The var-RHS branch below stays separate: `s = other` deep-copies via
        // `OpReplaceKeyed`, which clears as part of the copy.
        if let Some(kt) = keyed_kt
            && matches!(code, Value::Insert(ls) if !ls.is_empty())
        {
            // `@FR-B-Ref-Write`, `@FR-B-RefType-Return` — a `&`-linked keyed container clears
            // its shared slot in place with `OpClearKeyed` rather than `Set(v, Null)` (which
            // resets a standalone wrapper store via `OpDatabase`).
            // `@FR-L-CapRebind` (loft#1447) — a store a closure record holds is
            // not cleared in place: the rebind mints a fresh one first, see
            // [`Parser::keyed_rebind_mint`].  The `Set(v, Null)` stays, after the mint:
            // `@FR-O-Latest`'s scan reads `Value::Set` nodes to learn that a local was
            // reassigned after its capture was built, which is what makes the frame free the
            // store the local now names (`1324-a-reassigned-capture-suppresses-the-store-the-
            // record-holds`); ordered mint-then-clear so the clear lands on the FRESH store.
            let clear = if self.keyed_place(var_nr, f_type) {
                let clear = self.keyed_place_clear(var_nr, kt);
                if matches!(f_type, Type::Optional(_)) {
                    let reset = self.cl(
                        "OpSetInt4",
                        &[Value::Var(var_nr), Value::Int(0), Value::Int(0)],
                    );
                    Value::Insert(vec![clear, reset])
                } else {
                    clear
                }
            } else {
                match self.keyed_rebind_mint(var_nr, kt) {
                    Some(mint) => Value::Insert(vec![mint, v_set(var_nr, Value::Null)]),
                    None => v_set(var_nr, Value::Null),
                }
            };
            // After the literal's snapshot (`build_snapshot_len`): a build that reads the
            // local it replaces reads what it held, as the vector routes' clear does.
            if let Value::Insert(ls) = code {
                ls.insert(snapshot_len.min(ls.len()), clear);
            }
            return Type::Void;
        }
        // @FR-H-Materialise — the view the branch below declines to copy is recorded, so the
        // scope pass opens it in the disturbance walk and copies it with `OpReplaceKeyed` where
        // its container is reassigned, grown or shrunk while it is live.  Left unrecorded, the
        // same programs panicked (`hash`, `sorted`, `index`) or read garbage (`trie`).
        if keyed_kt.is_some()
            && crate::parser::vectors::is_keyed(&s_type)
            && !matches!(code, Value::Insert(_) | Value::Null)
            && !amp_collection_bind
            && !self.keyed_place(var_nr, f_type)
            && self.keyed_projection_views(code, var_nr)
        {
            self.vars.keyed_views.insert(var_nr);
        }
        if let Some(kt) = keyed_kt
            && crate::parser::vectors::is_keyed(&s_type)
            && !matches!(code, Value::Insert(_) | Value::Null)
            // @FR-B-Ref-Alias — a `&` bind opts INTO aliasing, so it must NOT deep-copy:
            // falling through leaves the plain `Set(var, src)` handle share, and the dep on
            // the source survives (it is this branch's `make_independent` that strips it),
            // which is exactly the non-owning shape the vector twin already has.
            && !amp_collection_bind
            // @FR-B-View-Depth / @FR-B-View-Base — a PROJECTION the vector twin reads as a view
            // (a nested field read, a read through an element, a read off a borrowed base)
            // is a view for the keyed kinds too, and takes the same handle share.  Deep-copied
            // here, `g = n.inn.h; n.inn.h += [r]` left `g` one record short.  A
            // call, a branch and a whole variable are not projections and keep the copy — as
            // does a write THROUGH an existing `&` container link (`@FR-B-Ref-Write`).
            && (self.keyed_place(var_nr, f_type)
                || !self.keyed_projection_views(code, var_nr))
        {
            // `s = s` self-assign — emit nothing rather than clear+recopy
            // off the same storage.
            if matches!(code.unspan(), Value::Var(rhs) if *rhs == var_nr) {
                *code = Value::Insert(Vec::new());
                return Type::Void;
            }
            // `@FR-Col-Group` — through a `&` link to a member of a linked group: as the same
            // write to the field itself, which reaches the other members.
            if self.vars.is_amp_container_link(var_nr)
                && let Some((origin, record)) = self.resolved_group_write(var_nr)
            {
                #[cfg(not(feature = "wasm"))]
                let frees = self.call_gives_away_its_store(code);
                #[cfg(feature = "wasm")]
                let frees = false;
                let tp_val = i32::from(kt) | if frees { 0x8000 } else { 0 };
                if let Some(ops) =
                    self.keyed_field_replace(&origin, &record, kt, tp_val, code, &s_type)
                {
                    *code = ops;
                    return Type::Void;
                }
            }
            // 0x8000 high bit frees the source store after the deep copy when
            // the RHS is a fresh-storage call (`s = build()`), matching
            // `copy_ref`'s leak guard.  Plain Var-RHS aliases a live local —
            // no source-free (its own scope frees it).
            //
            // @FR-O-Move — a store the callee only BORROWED is not the callee's to give
            // away, so releasing "the source" here has to know which it is.
            //
            // loft#1140 — "a fresh-storage call" is what this comment says and is NOT what
            // `is_struct_returning_call` asks: it answers *is the RHS a call*, and a call
            // that hands back a BORROW of its own parameter (`fn id(x: hash<T[k]>) ->
            // hash<T[k]> { x }`) passed it.  The bit then freed the caller's collection,
            // which every call after the first read as empty.  `call_return_frees_source`
            // is the canonical answer to exactly this question — it was written for this
            // bit — it reads the callee's return deps AND whether this
            // site's bracket covers every ref argument.  Its licence is conditional on that
            // bracket actually being emitted, which this site did not do, so the bracket is
            // emitted below.  Answering the callee-side half alone would also close the
            // use-after-free, but conservatively: the minting arm of a borrowing signature
            // (`if c { x } else { […] }`) would then leak one store per call, which the
            // bracket instead resolves at runtime — protected store, free refused;
            // callee-minted store, freed.
            //
            // A JOIN reaches the same decision through `join_source_frees`, which
            // answers per ARM: a fresh-storage call's store is nobody else's, and a nameable
            // arm is protected so the runtime refuses its free.  Without it the gate asked
            // *is the RHS a call*, a `Value::If` is not one, and the store the taken arm's
            // callee minted was copied out of and abandoned.
            // NOT feature-gated, for the reason `is_struct_returning_call` gives about itself:
            // the free bit's BEHAVIOUR differs under wasm, the query does not.  Gating the
            // binding and not its use below broke the wasm build alone — which `make ci`
            // catches and no targeted suite does.
            let join_witnesses = self.join_source_frees(code);
            #[cfg(not(feature = "wasm"))]
            let tp_val = if (self.is_struct_returning_call(code)
                && crate::use_analysis::call_return_frees_source(&self.data, self.context, code))
                || join_witnesses.is_some()
            {
                i32::from(kt) | 0x8000
            } else {
                i32::from(kt)
            };
            #[cfg(feature = "wasm")]
            let tp_val = i32::from(kt);
            // `@FR-L-CapRebind` — a right-hand side that reads the local runs BEFORE the mint
            // (`@FR-O-Detach`): the mint rides in the destination operand, which is evaluated
            // after the source.  Its `Set(v, Null)` lands on the fresh store and is what tells
            // `@FR-O-Latest`'s scan that the local was reassigned.
            let mint = self.keyed_rebind_mint(var_nr, kt);
            let dest = match &mint {
                Some(m) if code.reads_var(var_nr) => {
                    let Value::If(held, then, _) = m.clone() else {
                        unreachable!("keyed_rebind_mint answers an `if`")
                    };
                    let mut then = vec![*then];
                    then.push(v_set(var_nr, Value::Null));
                    v_block(
                        vec![v_if(*held, Value::Insert(then), Value::Null), to.clone()],
                        f_type.clone(),
                        "keyed rebind",
                    )
                }
                _ => to.clone(),
            };
            let replace = self.cl("OpReplaceKeyed", &[code.clone(), dest, Value::Int(tp_val)]);
            // loft#1840 — `(B-Copy)` for the keyed kinds, as `lower_vec_copy_bind` records it.
            if self.is_copied_place(code)
                && let Value::Var(v) = to.unspan()
                && *v < self.vars.count()
            {
                self.vars.mark_copy_bound(*v);
            }
            // The deep-copy gives `s` its OWN store, so it no longer borrows
            // the RHS.  Strip the `s["ns"]` lifetime dep the assignment set
            // up — otherwise scope analysis treats `s` as a borrow and
            // suppresses its own `OpFreeRef` (store leak) while deferring the
            // RHS's free (loop accumulation).  Mirrors the Reference var-to-
            // var deep-copy dep-strip in `scopes.rs::scan_set`.
            //
            // Vec/Hash/Sorted/Index `??`: the original
            // form below only stripped a single Var-RHS dep, but `??` lowers
            // to a `Block` RHS, so the dep stays in place.  Native
            // `emit_null_dbref` then sees `owns_store=false` and emits the
            // null-DbRef sentinel, which crashes `OpReplaceKeyed`'s
            // `stores.allocations[u16::MAX]` lookup.  Strip ALL deps for
            // any non-Var RHS — after the deep copy `var_nr` owns its store
            // regardless of how the RHS was shaped.
            //
            // `Type::depend` is the declared home for "which vars does this type borrow?"
            // and it is dep-transparent through `Optional` (@PLN25), which is why the list
            // is asked for rather than restated.  @FR-L-Null: `layout(τ) = layout(τ?)`, so
            // a nullable keyed local owns its store exactly as its dense twin does and must
            // be stripped by the same rule.  `make_independent` already peels the wrapper on
            // the WRITE side; a hand-rolled five-variant match here left the
            // READ side an `Optional` short, so `hash<S[k]>?` kept the borrow it had just
            // deep-copied away from and took the sentinel path the paragraph above describes.
            if !self.keyed_place(var_nr, f_type) {
                if let Value::Var(rhs) = code.unspan() {
                    self.vars.make_independent(var_nr, *rhs);
                } else {
                    for d in self.vars.tp(var_nr).depend() {
                        self.vars.make_independent(var_nr, d);
                    }
                }
            }
            // Prepend `Set(v, Null)` so the destination keeps a
            // recordable `Value::Set` node.  `compute_intervals` only
            // records `first_def` from a `Set`, so without it a FIRST
            // assignment (`x = mk()`) leaves `x` slot-less → the
            // `Incorrect var x[65535]` panic in `generate_var`.
            // `scan_set` (`scopes.rs`) makes the prepend do the right
            // thing for free: on a FIRST assignment `x` is not yet in
            // scope so the `Set(x, Null)` survives → codegen's keyed-Null
            // arm allocates an empty store (`gen_set_first_keyed_null`);
            // on a REASSIGNMENT `v` is already in scope so `scan_set`
            // elides the redundant `Set(v, Null)`, leaving just
            // `OpReplaceKeyed` (whose `remove_claims` clears `v`'s
            // existing store before `copy_claims`).  No parse-time
            // first-vs-reassign discriminator needed.
            // loft#1140 — whether a borrowing callee hands back the argument's store or one it
            // minted itself is a RUNTIME fact no static bit can carry, so the free compares
            // the answer's store against each argument's, as the copy binds do: free, always,
            // and `fn id(x) -> hash<T[k]> { x }` takes the caller's collection; never, and
            // the minting arm leaks one store per call.  `protectable_ref_args` is the same
            // derivation the source-free gate above consults, so the two cannot drift.
            //
            // ⚠ The elision that paragraph relies on does not happen for a KEYED local:
            // `scan_set` keeps a keyed `Set(v, Null)` on reassignment on purpose, because
            // `s = []` lowers to exactly that and is a genuine clear.  So the prepend
            // reached codegen as a clear that ran BEFORE the right-hand side — and a right-hand
            // side that reads the local (`a = add(a, x)`) was handed an empty collection:
            // `a` read back empty after one call and held only the last element after a loop,
            // on every keyed kind and both backends, where the vector twin was right
            // (`@FR-B-Copy`: the bind copies the VALUE the right-hand side computed).  A first
            // assignment cannot read its own local, so a right-hand side that does is a
            // reassignment, and there the prepend is dropped: `OpReplaceKeyed` clears as part
            // of its copy, after the right-hand side ran.
            let mut seq = if code.reads_var(var_nr) || self.keyed_place(var_nr, f_type) {
                Vec::new()
            } else {
                mint.clone()
                    .into_iter()
                    .chain([Value::Set(var_nr, Box::new(Value::Null))])
                    .collect()
            };
            // A JOIN's witnesses are its ARMS' — `protectable_ref_args` reads a call's
            // arguments and a join has none of its own.
            let mut guarded: Vec<u16> = if tp_val & 0x8000 == 0 {
                Vec::new()
            } else if let Some(w) = join_witnesses {
                w
            } else {
                crate::use_analysis::bracketed_ref_args(&self.data, self.context, code)
            };
            // The compare names no variable the value binds itself: a block argument's root is
            // its tail, BOUND to a value inside the value (`set(["c", "a"])` names the
            // literal's `_vec_1`), whose scope ends inside it.  A buffer the value only
            // pre-initialises (`Set(__kvb_N, Null)` before its `OpDatabase`, an empty keyed
            // literal) is declared ahead of the statement and stays: dropping it re-freed that
            // store (G-Mono's `addi([], 4)`).
            let mut inner = Vec::new();
            bound_to_a_value_in(code, &mut inner);
            guarded.retain(|v| !inner.contains(v));
            // `@FR-O-Move` — the source-free spares a store a guarded argument holds AFTER the
            // call: each rides on the replace as a trailing operand, read once the destination
            // is evaluated, and both writers compare the answer's store against it.
            let mut held: Vec<Value> = guarded.iter().map(|v| Value::Var(*v)).collect();
            // `@FR-L-CapRebind` — a mint inside the destination moves the local off the store
            // the call may have answered.  The records its build captured still name that
            // store, so the compare reads each built one's slot as well.
            if mint.is_some() && guarded.contains(&var_nr) && code.reads_var(var_nr) {
                let records = self
                    .capture_records
                    .get(&(false, self.context, var_nr))
                    .cloned()
                    .unwrap_or_default();
                for (w, pos) in records {
                    let is_null = self.cl("OpRefIsNull", &[Value::Var(w)]);
                    let built = self.cl("OpConvBoolFromRef", &[Value::Var(w)]);
                    let slot = self.cl("OpGetDbRef", &[Value::Var(w), Value::Int(i32::from(pos))]);
                    held.push(v_if(
                        is_null,
                        Value::Var(var_nr),
                        v_if(built, slot, Value::Var(var_nr)),
                    ));
                }
            }
            let replace = match replace {
                Value::Call(d, mut args) => {
                    args.extend(held);
                    Value::Call(d, args)
                }
                other => other,
            };
            seq.push(replace);
            *code = Value::Insert(seq);
            return Type::Void;
        }
        // `lhs += other_vec` where both sides are vectors: append all elements
        // in-place via OpAppendVector.
        //
        // STRICT rule — concat is
        // legal only when `typeof(rhs) == typeof(lhs)` exactly.  Any mismatch
        // (element-type, narrow-type, or otherwise) is rejected.  Single-
        // element-push case (RHS type == LHS element type) is already caught
        // by the diagnostic just before this branch.
        //
        // `@FR-N-Shape` — the DESTINATION is read through `.base()`, the reading
        // `vectors::is_keyed` already takes: a `vector<τ>?` field is stored as the vector it
        // names plus one reserved null, so which vector to append to does not depend on the
        // wrapper.
        //
        // This is the PASS-2 half of that reading and it does not stand alone.  The refusal a
        // nullable vector append used to earn is decided a pass earlier, in
        // `vectors::is_collection`: `towards_set`'s collection interception is asked in pass 1,
        // and while that predicate matched its `Vector` arm bare it denied a `vector<τ>?`, so
        // the statement fell through to the generic operator lookup as *"No matching operator
        // 'Add' on 'vector<E>?'"* before any `!first_pass` branch could claim it.  With the
        // pass-1 half alone the statement compiles and routes here; with this half alone the
        // pass-1 refusal still fires.  Both are load-bearing, and each is measured so by
        // reverting it against the guard.
        //
        // The SOURCE is deliberately left unpeeled.  A `τ?` value stored into a `τ` slot is
        // `(N-Store)`'s question, not this branch's, and peeling here would ADMIT it: in the
        // dense-destination direction the interpreter panics writing a
        // read-only store and `--native` emits Rust that will not compile.  Widening the
        // destination must not quietly widen the source with it.
        // …unless the right-hand side ALREADY appended into the destination.
        //
        // A vector literal is parsed with the left-hand PLACE as its accumulator.  For a bare
        // variable or a struct field `build_vector_list` builds the elements straight into it
        // and hands back a `Value::Insert`, which the guard below excludes — that is why both
        // of those place-kinds were always correct.  A TUPLE ELEMENT is neither, so the literal
        // opens a block by ADOPTING the place's store (`_vec_N = t.0`) and builds into that;
        // the block is a `Value::Block`, the exclusion misses it, and this concat then appends
        // the destination to ITSELF.
        //
        // Measured: `t.0 += [7]` on an empty element answered `[7, 7]`, on `[1, 2]` it answered
        // `[1, 2, 7, 1, 2, 7]`, and `+= [7, 8]` answered `[7, 8, 7, 8]` — the correct result
        // concatenated with itself, which is the signature of one append too many rather than
        // of a wrong element.  `(E-Asgn-Compound)` is the rule: the place is addressed exactly
        // once, and here it was the accumulator AND the destination.
        //
        // The test is that the block's head adopts exactly `to`.  A destination is a PLACE, so
        // it can never be the fresh-storage temp the adopt exists for, and the two cannot be
        // confused.
        //
        // Gated on the PLACE-KIND, not on the adopt shape alone: a CAPTURED collection
        // (`OpGetDbRef`) reaches the same shape and NEEDS the append — suppressing it there
        // sent the write into the const store (`505-collection-capture.loft`: *"Write to
        // read-only store … (CONST_STORE init)"*).  The shape is shared; the correct lowering
        // is not.
        //
        // The place-kind is asked through [`extract_nested_tuple_lhs`], which is the one home
        // for what a tuple place looks like, because a tuple projection has TWO IR spellings —
        // a bare `TupleGet` at depth 1 and a `Block[Set(w, …), TupleGet(w, idx)]` chain deeper —
        // and matching `TupleGet` here saw only the first.  Measured: with that narrower test
        // `t.0 += [7]` was fixed while `n.0.0 += [7]` still answered `[7, 7]`.  The
        // `spellings` screen is what named it — the audit row moved, and the cell built to
        // answer *why* found the half-fix.
        // A generic struct's field (`Parser::TV_FIELD`, deferred to each monomorph) is the
        // other place a literal is built through: appending the built vector again doubled
        // the field once per `+=` — `b.items += [x]` twice in a `Bag<T>` template left six
        // elements.
        let place_builds_literals = extract_nested_tuple_lhs(to).is_some()
            || matches!(to.unspan(), Value::Block(bl) if bl.name == Self::TV_FIELD);
        // Built INTO the place means the block's accumulator is bound to the place and kept:
        // a comprehension binds it there and then re-points it at a fresh store, and that
        // vector still has to be appended.  What the literal's items read of the place is taken
        // ahead of the bind (`snapshot_read_destination`), so the bind need not come first.
        let rhs_built_into_place = place_builds_literals
            && matches!(code.unspan(), Value::Block(bl)
            if matches!(bl.operators.last().map(Value::unspan), Some(Value::Var(acc))
                if {
                    let mut binds = bl.operators.iter().filter_map(|o| match o.unspan() {
                        Value::Set(w, from) if w == acc => Some(from),
                        _ => None,
                    });
                    binds.next().is_some_and(|from| from.unspan() == to.unspan())
                        && binds.next().is_none()
                }));
        if !self.first_pass
            && op == "+="
            && let Type::Vector(elm_tp, _) = &f_type.base().clone()
            && matches!(s_type, Type::Vector(_, _))
            && !matches!(code, Value::Insert(_))
            && !rhs_built_into_place
        {
            if !s_type.is_equal(f_type.base()) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "vector `+= other_vec` requires equal types ({} != {})",
                    f_type.base().source_name(&self.data),
                    s_type.source_name(&self.data)
                );
                *code = Value::Insert(Vec::new());
                return Type::Void;
            }
            // Narrow-aware element type (see `append_elem_tp`).
            let elm = (**elm_tp).clone();
            let rec_tp = self.append_elem_tp(&elm);
            *code = Value::Insert(vec![self.cl(
                "OpAppendVector",
                &[to.clone(), code.clone(), Value::Int(rec_tp)],
            )]);
            return Type::Void;
        }
        // @PLN93 (#511): a BARE captured collection is a DbRef append target too — just
        // not a *field*.  `h += …` inside a closure reaches the collection via an
        // `OpGetDbRef` of the closure-record field, so `var_nr == u16::MAX` and
        // `is_field(to)` is false, which is why the keyed-`+=` insert below never fired
        // and the append silently no-op'd.  Treat a captured-collection target (closure
        // param in its deps) the same as a field target: `new_record(&mut to.clone(), …)`
        // inserts into the shared store (Step 0 proved inserts persist across grows with
        // no header write-back).
        // @PLN93 (#511): a struct-field target (`is_field`) OR a bare collection captured into a
        // closure (an `OpGetDbRef` whose type still depends on the closure param) is a
        // DbRef-producing append lvalue — the keyed-`+=` inserts below must target the shared
        // store, not a throwaway local (`var_nr == u16::MAX` for both).
        let dbref_append_target = self.is_field(to)
            || (self.closure_param != u16::MAX
                && Self::is_collection_type(f_type)
                && f_type.depend().contains(&self.closure_param));
        // Scalar `field += elem` where field is a vector field (var_nr == u16::MAX)
        // and the RHS is a single expression (variable, function call) — NOT
        // a struct literal.  Struct-literal RHS is handled by the keyed-
        // collection branch below, which also covers vectors.
        //
        // ⚠ **Measured UNREACHABLE, and deliberately kept.**  Zero callers
        // across every `.loft` file in the repository, and unreachable by
        // argument too: for a `Type::Vector` destination every source shape is claimed
        // earlier — an ELEMENT by the bracket refusal (which reads both sides through
        // `.base()`, so the nullable spelling no longer slips past), a VECTOR
        // by the concat branch, and anything else by the source classifier.  Its last caller
        // was the un-bracketed nullable element, which is now refused.
        //
        // Kept rather than deleted because the two failure modes are not symmetric.  A dead
        // branch costs a reader's attention.  A WRONG deletion costs a silent wrong answer:
        // the shape would fall through to the generic assignment path, which for a collection
        // destination emits no write — a write dropped in silence.  The argument above
        // rests on the ordering of four separate checks, any of which a later change may move,
        // and this same branch was called dead once before on a reading that a measurement
        // then contradicted.  Delete it behind a fresh probe, not behind this comment.
        if !self.first_pass
            && var_nr == u16::MAX
            && op == "+="
            && dbref_append_target
            && let Type::Vector(elm_tp, _) = f_type.base()
            && !matches!(code, Value::Insert(_))
        {
            let elm_tp = (**elm_tp).clone();
            let elm = self.unique_elm_var(&lhs_parent_tp, &elm_tp, u16::MAX);
            let scalar = code.clone();
            // @PLN93 (#511): captured-vector target — pass the collection type so `new_record`
            // resolves the vector db-type against the shared store (see the keyed branch below).
            let np = if self.is_captured_dbref(to) {
                f_type.clone()
            } else {
                lhs_parent_tp.clone()
            };
            let ls = self.new_record(&mut to.clone(), &np, elm, u16::MAX, &[scalar], &elm_tp);
            *code = Value::Insert(ls);
            return Type::Void;
        }
        // loft#1159 — `keyed_field += <vector VALUE>`: insert every record the vector holds,
        // each placed by its own key.
        //
        // The keyed twin of the vector-field arm above, and it was simply absent.  That arm
        // is gated on `let Type::Vector(elm_tp, _) = f_type`, so a keyed destination never
        // matched it; the struct-literal arm below is gated on `matches!(code,
        // Value::Insert(_))` with a SINGLE element's type, so a vector-valued expression
        // never matched that either.  `h.a += rows()` fell past both to a statement that
        // emitted no write at all — `introspect` showed the call and then nothing — while
        // `h.a += [E{…}, E{…}]` was correct, because a literal is parsed into per-element
        // construction and never becomes a vector value.
        //
        // `@FR-Col-Insert` is written over `c += [ rec, … ]` and says
        // keyed kinds place each record by key.  It does not distinguish how that vector is
        // spelled, so the two spellings owe the same answer.  No clear: `+=` adds.
        if !self.first_pass
            && var_nr == u16::MAX
            && op == "+="
            && dbref_append_target
            && !matches!(code, Value::Insert(_))
            && matches!(s_type.base(), Type::Vector(_, _))
            && let Some(kt) = self.keyed_field_kt(f_type)
        {
            #[cfg(not(feature = "wasm"))]
            let tp_val = if self.call_gives_away_its_store(code) {
                i32::from(kt) | 0x8000
            } else {
                i32::from(kt)
            };
            #[cfg(feature = "wasm")]
            let tp_val = i32::from(kt);
            let src = code.clone();
            let fill = self.fill_keyed_op(to, &lhs_parent_tp, kt, tp_val, &src, 0);
            *code = Value::Insert(vec![fill]);
            return Type::Void;
        }
        // P192 follow-up: `field += elem` for keyed-collection fields
        // (hash/sorted/index/spatial<T[key]>) AND vector fields when
        // the RHS is a struct literal (Value::Insert).  Without this,
        // `db.h += Score{...}` emitted raw `OpSetText` / `OpSetInt`
        // writes targeting the field itself — which for hash/index
        // fields overwrote the root pointer (4-byte ref) and for
        // vector fields wrote into the length-prefix word.  The
        // pre-parsed struct-literal steps target `to` (the LHS field
        // expression); after allocating a new element via
        // `new_record_field_op`, walk the steps and substitute `to`
        // → `Var(elm)` so each field write lands in the new record.
        if !self.first_pass
            && var_nr == u16::MAX
            && op == "+="
            && dbref_append_target
            && crate::parser::vectors::is_collection(f_type)
            // A KEYED destination takes an element however it is SPELLED.  The
            // `Insert` requirement is a vector's: for a vector a bare element is
            // ambiguous and the brackets are required, so only a struct LITERAL can reach a
            // vector here.  A keyed kind has no such ambiguity — `h += rec` is the spelling
            // its own LOCAL has always accepted — and requiring `Insert` of it left the
            // FIELD form owned by nothing: `d.h += e` for a plain local `e` of the element
            // type fell past every route to a statement that emitted no write, and the
            // append vanished with `len` reading 0.
            && (matches!(code, Value::Insert(_)) || crate::parser::vectors::is_keyed(f_type))
        {
            let elm_tp = f_type.content();
            // Only fire for single-element append (RHS type matches the
            // collection's element type — e.g. `Score{}` for `hash<Score>`).
            // Multi-element append (RHS is a vector literal of element-typed
            // values like `[1, 2, 3]` for `vector<i32>`) keeps its
            // pre-existing handling further down (OpAppendVector / direct
            // bulk inits).
            if !elm_tp.is_unknown() && elm_tp.is_equal(&s_type) {
                let elm = self.unique_elm_var(&lhs_parent_tp, &elm_tp, u16::MAX);
                let mut scalar = code.clone();
                substitute_value(&mut scalar, to, &Value::Var(elm));
                // @PLN93 (#511): a captured-collection target (`to` = `OpGetDbRef`) has no owning
                // struct, so the record-kind dispatch (`record_new` keys off `parent_tp` when the
                // field is `u16::MAX`) must read the COLLECTION type, not the null lhs-parent —
                // pass `f_type` so `new_record` looks up the keyed `known_type` (hash/sorted/…).
                let np = if self.is_captured_dbref(to) {
                    f_type.clone()
                } else {
                    lhs_parent_tp.clone()
                };
                let ls = self.new_record(&mut to.clone(), &np, elm, u16::MAX, &[scalar], &elm_tp);
                *code = Value::Insert(ls);
                return Type::Void;
            }
        }
        // route the RHS of a simple assignment through `convert()`
        // so it picks up the same widening-with-explicit-narrowing policy
        // the constructor path (`handle_field`) and return-type path
        // (`parse_return`) already use.  `convert()` wraps `code` with an
        // `OpConv*FromY` call when a matching widening op is registered
        // (`integer → long`, `integer → float`, `single → float`, …) and
        // returns false on unrelated / narrowing mismatches — which we
        // surface as a clean diagnostic rather than silent runtime
        // corruption.  Guarded to `op == "="`: compound assignments
        // (`+=`, `-=`, …) flow through `compute_op_code` which type-checks
        // via the operator's own attribute list.  Skip when either side
        // is `Unknown` — generic / bounded-template bodies carry
        // placeholder types until monomorphisation; letting convert()
        // fire there would report spurious "cannot assign X to
        // unknown(0)" errors.
        // Restrict to scalar target types: collection targets
        // (`vector`, `hash`, `sorted`, `index`, `spatial`) and
        // `Reference` / `RefVar` compound types have their own
        // handling paths (`towards_set`, `copy_ref`, …).  Running
        // `convert()` on them would flag legitimate initialisations
        // (e.g. `h.field = [...]` for a hash field) as mismatches.
        let scalar_target = matches!(
            f_type,
            Type::Integer(_)
                | Type::Float
                | Type::Single
                | Type::Boolean
                | Type::Character
                | Type::Text(_)
        );
        // (I-Join) D4 — an INFERRED scalar integer local reassigned a WIDER integer widens
        // to the full `integer` (the join of its writes), instead of erroring on the
        // narrowing (the #433-residual: `arg = bytes[i]; arg = arg*256+…`).  An explicitly
        // annotated `x: u8` is NOT widened (it stays constrained).  Gated to a plain
        // whole-variable target (not `v[i]`/`s.field`).  Pass 1 widens the var directly
        // (`change_var_type` no-ops because `is_equal` collapses integer widths);
        // `add_variable` preserves the widened type into pass 2, so the convert / narrowing
        // checks below then see the joined type.
        let widened_int;
        let f_type: &Type = if op == "="
            && var_nr != u16::MAX
            && matches!(to.unspan(), Value::Var(vn) if *vn == var_nr)
            && matches!(f_type, Type::Integer(_))
            && !self.vars.is_annotated(var_nr)
            && Self::is_narrowing_int(&s_type, f_type)
            // Only widen when the value genuinely does NOT fit the narrow type — i.e.
            // exactly when the assignment would otherwise be a narrowing error.  A wider
            // value that PROVABLY fits (a constant) needs no widen; widening it anyway
            // over-widens width-sensitive locals, of which the engine_host kernel is one.
            && !self.int_shape_fits(code, f_type)
        {
            self.vars.widen_int(var_nr, &crate::data::I64);
            widened_int = crate::data::I64.clone();
            &widened_int
        } else {
            f_type
        };
        // @PLN25 (N-Store): a typed scalar STORE — an un-discharged nullable into a non-null
        // target is a violation (emitted here; `convert` below still unwraps, so no
        // double-diagnose). This is a store site, NOT a comparison, so `x == null` is unaffected.
        let typed_scalar_store = op == "="
            && scalar_target
            && !self.first_pass
            && !f_type.is_unknown()
            && !s_type.is_unknown();
        // @FR-N-Store: a bare `null` is asked where its sentinel conversion lowers, a few
        // lines down; a value is asked by the store face where it converts.
        if typed_scalar_store
            && !matches!(s_type, Type::Null)
            && !f_type.is_equal(&s_type)
            && !self.convert_store(code, &s_type, f_type, "the assignment target", rhs_at.as_ref())
            // A FIELD target was already refused at the field-store chokepoint above, in these
            // words; reporting it here too printed the same error twice at one position.
            && !self.field_store_mismatch(op, var_nr, f_type, &s_type)
        {
            self.field_store_refusal(&s_type, f_type, None);
        }
        // A write THROUGH a link stores into the linked slot, so the narrowing refusal and the
        // range guard below are asked of that slot's type (`linked_store_target`, loft#1604).
        let store_tp = linked_store_target(f_type, &s_type);
        // A NULLABLE narrow target takes the implicit CHECKED narrowing instead of the
        // refusal below — `implicit_checked_narrow` is the one home, and this seam has to
        // ask it by hand because `is_equal` above kept it out of `convert`.
        if op == "=" && !matches!(s_type, Type::Null) {
            self.implicit_checked_narrow(code, &s_type, store_tp);
        }
        // `x: i32 = some_integer` narrows (loses data) but integer and
        // i32 are `is_equal`, so it bypasses the convert-based check above.  Require
        // an explicit `as` unless the RHS is a constant that provably fits.
        //
        // The STORE test: `integer` and `i32` share BOUNDS as well, differing
        // in `forced_size` alone, so range containment saw nothing here either and this
        // site — which covers both the annotated local and the field WRITE — was the last
        // place `b.v = n` could be caught before it silently stored 705032704.
        // @PLN152 — a `??` in the stored expression names what happens when the value does
        // not fit, so guard inside the discharge and leave this store alone: neither the
        // refusal below nor the outside-the-expression guard after it applies.
        let discharged = op == "=" && self.narrow_store_checks(code, store_tp, &s_type);
        // A store into a slot that DECLARES a range guards the value: one
        // outside `lo..=hi` takes the slot's default rather than being wrapped, aliased
        // or dropped.  This site is deliberately the same one the narrowing check above
        // uses, because its own comment records what it reaches: "both the annotated
        // local and the field WRITE".  A `limit(...)` slot never sets `forced_size`, so
        // `is_narrowing_int_store` above cannot see it — which is why a declared range on
        // a LOCAL went unenforced entirely, not merely mis-stored.
        if !discharged && op == "=" && !self.first_pass {
            let holds_null = target_holds_null(store_tp, &lhs_parent_tp);
            self.guard_declared_range(code, store_tp, &s_type, holds_null);
        }
        // The const guard for `var_nr` is the one `guard_const_write` call above, asked
        // before any of these routes: the `Value::Insert` path (a struct constructor)
        // bypasses `towards_set` and used to need its own copy here.
        if !matches!(code, Value::Insert(_)) {
            let lhs = crate::parser::collections::AssignPlace {
                parent_tp: &lhs_parent_tp,
                fn_attr: lhs_fn_attr,
                rhs_link,
            };
            *code = self.towards_set(to, code, f_type, &s_type, &op[0..1], &lhs);
            // @C185 — a whole write through a template's `&T` parameter is decided per
            // instance: its record instances write into the place, as a concrete `&R` does.
            if !rhs_link
                && let Some(value) = template_value
                && let Value::Var(v) = to.unspan()
            {
                *code = v_block(
                    vec![
                        Value::Int(i32::from(*v)),
                        std::mem::replace(code, Value::Null),
                        v_block(vec![value], s_type.clone(), Self::TV_SELECT_ARG),
                    ],
                    Type::Void,
                    Self::TV_PARAM_SET,
                );
            }
            // Plan-22 phase 02d-iii.e — wrap a first-set boxed-
            // scalar write with the cell-allocation preamble.
            // No-op for any other LHS shape (subsequent sets,
            // closure-body writes via `get_field`, non-boxed
            // locals, struct field writes).
            *code = self.maybe_prepend_cell_alloc(code.clone(), to);
        }
        // emit field constraint check after assignment to a constrained field.
        if !self.first_pass
            && let Type::Reference(struct_dnr, _) = &parent_tp
            && let Value::Call(_, to_args) = to.unspan()
            && to_args.len() >= 2
            && let Value::Int(field_offset) = to_args[1].unspan()
        {
            let sd = *struct_dnr;
            let off = *field_offset;
            // Find the field by matching its database offset.
            for a_nr in 0..self.data.def(sd).attributes().len() {
                let nm = self.data.attr_name(sd, a_nr);
                let fpos = self.database.position(self.data.def(sd).known_type(), &nm);
                if i32::from(fpos) == off && self.field_check(sd, a_nr) != Value::Null {
                    let check = self.field_check(sd, a_nr);
                    let ref_val = to_args[0].clone();
                    let bound = Self::replace_record_ref(check, &ref_val);
                    let msg = match &self.field_check_message(sd, a_nr) {
                        Value::Text(s) => Value::Text(s.clone()),
                        _ => Value::Text(format!(
                            "field constraint failed on {}.{nm}",
                            self.data.def(sd).name()
                        )),
                    };
                    let assert_dnr = self.data.def_nr("n_assert");
                    let pos = self.lexer.pos();
                    let assert_call = Value::Call(
                        assert_dnr,
                        vec![
                            bound,
                            msg,
                            self.site_file(pos.file.as_str()),
                            Value::Int(pos.line as i32),
                        ],
                    );
                    *code = Value::Insert(vec![code.clone(), assert_call]);
                    break;
                }
            }
        }
        Type::Void
    }

    /// [`Data::nullable_element`] at the current reading position.
    pub(crate) fn e2_nullable_elem(&mut self, elem: Type) -> Type {
        self.data.nullable_element(&mut self.lexer, elem)
    }

    /// `@FR-Cap-Write` — a sandboxed function writes the place `code` with `op`, by whatever form:
    /// an assignment, a compound one, or a member of an unpacked tuple.  Who owns the place
    /// decides (`@FR-Cap-Own`); a write to the host's is recorded for the admission, under the
    /// field's right where one is named and as a raw write otherwise.
    fn judge_written_place(&mut self, code: &Value, op: &str) {
        if !self.in_sandbox || self.first_pass {
            return;
        }
        if op != "=" || !matches!(code.unspan(), Value::Var(_)) {
            self.note_item_write(code);
        }
        if let Value::Var(v) = code.unspan() {
            // `r = &…` names a place and writes none (`note_link`).
            let binds_link = op == "=" && self.lexer.peek_token("&");
            if !binds_link && self.whole_write_is_host_owned(*v, op) {
                let adds =
                    op == "+=" && super::vectors::is_collection(self.vars.tp(*v).peel_link());
                self.note_raw_write(adds);
            }
            return;
        }
        // @PLN86 2.4 — a NON-`Var` LHS here is a field/index target
        // (`e.health = v` / `v[i] = v`).  Ownership-aware: a write to the
        // script's OWN data (a local of a script-defined struct type) is
        // fine — a mod must manage the entities it creates; only a write to
        // HOST data (a parameter, or any host-library struct/vector — the
        // type catches aliasing like `x = player; x.health = …`) is the
        // invariant-breaking raw write we reject.  Bare locals and struct
        // construction never route here.  Keyed by def (idempotent).
        if self.raw_write_is_host_owned(code) {
            let pos = *self.lexer.peek_pos();
            // @PLN86 F5 — a ONE-LEVEL struct field write whose field carries an
            // `#update` link is gated PER-FIELD (admission admits iff the token is
            // granted).  A write to a field with NO update link, an index write, a
            // nested field, or a stale stash falls through to the coarse 2.4 reject
            // (a host field is read-only by default).  Field access uses
            // type-specific ops (not just `OpGetField`), so we identify the write by
            // the stash `field()` set, VERIFIED against the base var's struct type —
            // a base that is not a `Var` of the stash's struct never qualifies.
            let target = self.last_field_target.take();
            let adds = op == "+="
                && target.as_ref().is_some_and(|(sd, field, _)| {
                    let a = self.data.attr(*sd, field);
                    a != usize::MAX
                        && super::vectors::is_collection(self.data.attr_type(*sd, a).base())
                });
            let resolved = target.and_then(|(sd, field, read_count)| {
                let is_append = self.right_of_write(code, sd, &field, op)?;
                Some((sd, field, read_count, is_append))
            });
            if let Some((sd, field, read_count, is_append)) = resolved {
                let ctx = self.context;
                // un-record the spurious F4 read this field's LHS logged — a
                // write is not a read (resolves the F4 read/update overlap).
                if read_count > 0
                    && let Some(v) = self.sandbox_field_reads.get_mut(&ctx)
                {
                    let n = v.len().saturating_sub(read_count);
                    v.truncate(n);
                }
                let map = if is_append {
                    &mut self.sandbox_field_appends
                } else {
                    &mut self.sandbox_field_updates
                };
                map.entry(ctx).or_default().push((sd, field, pos));
            } else {
                self.note_raw_write(adds);
            }
        }
    }

    /// A write into the host's data that no right of a field covers; `adds`: a `+=` to a collection.
    pub(crate) fn note_raw_write(&mut self, adds: bool) {
        let pos = *self.lexer.peek_pos();
        self.sandbox_raw_writes.entry(self.context).or_insert(pos);
        if !adds {
            self.sandbox_raw_changes.entry(self.context).or_insert(pos);
        }
    }

    /// `@FR-Cap-Write` — the right a write with `op` to the place `code` needs, where that place is
    /// the member `field` of the record `sd` and carries it: `Some(true)` for `append`,
    /// `Some(false)` for `update`, `None` where the member grants neither.
    fn right_of_write(&self, code: &Value, sd: u32, field: &str, op: &str) -> Option<bool> {
        // A function field is read in two halves, each from the place (`fn_ref_field_read`).
        let place = match code.unspan() {
            Value::Block(halves) if halves.name == "fn_ref_field_read" => {
                halves.operators.first().map_or(code, Value::unspan)
            }
            other => other,
        };
        let base_var = match place {
            Value::Call(_, args) => match args.first().map(Value::unspan) {
                Some(Value::Var(r)) => Some(*r),
                _ => None,
            },
            _ => None,
        };
        // A record that may be absent carries the rights of its fields as any other does.
        let base_ok = base_var.is_some_and(
            |r| matches!(self.vars.tp(r).base(), Type::Reference(bsd, _) if *bsd == sd),
        );
        if !base_ok {
            return None;
        }
        let has = |right: &str| {
            self.member_links(sd, field)
                .iter()
                .any(|t| t.ends_with(right))
        };
        // @PLN86 F6 — a `+=` to an `#append`-linked field is an APPEND
        // (grow the collection); otherwise an `#update`-linked write is
        // an UPDATE (F5).  Neither → the coarse 2.4 reject.
        // `@FR-Cap-Write`: `r = append ⟹ m : collection` — a scalar `+=`
        // changes the value in place, an UPDATE, whatever link it carries
        // (`@FR-Cap-Write`: `m.sc += 1` is no append).
        let a = self.data.attr(sd, field);
        let collection =
            a != usize::MAX && super::vectors::is_collection(self.data.attr_type(sd, a).base());
        if op == "+=" && collection && has("#append") {
            Some(true)
        } else if has("#update") {
            Some(false)
        } else {
            None
        }
    }

    /// Is `place` a variable or a part read out of one?  What a function answers is neither,
    /// whatever variables it was given.
    fn read_from_variable(&self, place: &Value) -> bool {
        match place.unspan() {
            Value::Var(_) => true,
            Value::Call(op, args) => {
                self.data.def(*op).is_operator()
                    && args.first().is_some_and(|a| self.read_from_variable(a))
            }
            _ => false,
        }
    }

    /// The member of a record that `place` reads from a variable, and the record.
    fn member_read(&self, place: &Value) -> Option<(u32, String)> {
        let Value::Call(op, args) = place.unspan() else {
            return None;
        };
        let [base, Value::Int(offset), ..] = args.as_slice() else {
            return None;
        };
        let Value::Var(v) = base.unspan() else {
            return None;
        };
        let Type::Reference(sd, _) = self.vars.tp(*v).base() else {
            return None;
        };
        if self.data.def(*op).name() != "OpGetField" {
            return None;
        }
        let known = self.data.def(*sd).known_type();
        self.data
            .def(*sd)
            .attributes()
            .iter()
            .find(|a| i32::from(self.database.position(known, &a.name)) == *offset)
            .map(|a| (*sd, a.name.clone()))
    }

    /// `@FR-Cap-Write` — a sandboxed function calls `callee`, a library function that writes the
    /// list `place` it is called on.  The line is that of `place += […]`: the host's list is
    /// changed under the `update` right of the field that holds it, and refused otherwise; one
    /// the function made is its own (`@FR-Cap-Own`).
    pub(crate) fn judge_list_write(&mut self, callee: &str, place: &Value, tp: &Type) {
        if !self.in_sandbox || self.first_pass {
            return;
        }
        self.note_item_write(place);
        let hosts = match place.unspan() {
            _ if self.passes_reference(place) => true,
            Value::Var(v) => self.whole_write_is_host_owned(*v, "+="),
            // A list no variable names is the answer of a function or a literal: the host's where
            // its type says it lies in what a parameter reaches.
            other if !self.read_from_variable(other) => {
                let args = self.given_params();
                tp.depend()
                    .into_iter()
                    .any(|d| self.root_aliases_argument(d, &args))
            }
            other => self.raw_write_is_host_owned(other),
        };
        if !hosts {
            return;
        }
        let ctx = self.context;
        let pos = *self.lexer.peek_pos();
        if let Some((sd, field)) = self.member_read(place)
            && self.right_of_write(place, sd, &field, "=") == Some(false)
        {
            // Naming the field to write it is no read of it.
            let named = self.rights_to_read(sd, &field);
            if let Some(reads) = self.sandbox_field_reads.get_mut(&ctx) {
                for t in &named {
                    if let Some(at) = reads.iter().rposition(|(r, _)| r == t) {
                        reads.remove(at);
                    }
                }
            }
            self.sandbox_field_updates
                .entry(ctx)
                .or_default()
                .push((sd, field, pos));
        } else {
            self.sandbox_list_writes
                .entry(ctx)
                .or_insert_with(|| (callee.to_string(), pos));
        }
    }

    /// Does writing the variable `v` as a whole, or appending to it, change the host's data
    /// (`@FR-Cap-Own`)?  A `&` parameter is the caller's variable, and a link made to a place of
    /// the host's is that place, so every write of them is.  Any other local is the script's to
    /// assign; an append to one goes into the collection it holds, which may be a parameter's.
    fn whole_write_is_host_owned(&self, v: u16, op: &str) -> bool {
        let args = self.given_params();
        if args.contains(&v) && matches!(self.vars.tp(v).base(), Type::RefVar(_)) {
            return true;
        }
        if self
            .sandbox_links
            .iter()
            .any(|&(d, l, _)| d == self.context && l == v)
        {
            return self.root_aliases_argument(v, &args);
        }
        op == "+="
            && super::vectors::is_collection(self.vars.tp(v).peel_link())
            && self.root_aliases_argument(v, &args)
    }

    /// `v` was bound with `&` to `place`: remember the variable it lies in, `u16::MAX` where no
    /// variable names it (`@FR-Cap-Own`), as a link to a number carries no record of what it
    /// names.  Noted on both passes: in a loop a write through the link may stand before the
    /// bind that makes it.
    fn note_link(&mut self, v: u16, place: &Value) {
        if !self.in_sandbox || v == u16::MAX {
            return;
        }
        // A link to a whole local may assign it anew (`Parser::sandbox_built`).
        if let Value::Var(named) = place.unspan() {
            self.sandbox_built.insert((self.context, *named), false);
        }
        match Self::root_of_place(place) {
            Some(_) if self.passes_reference(place) => {
                self.sandbox_links.insert((self.context, v, u16::MAX));
            }
            Some(root) => {
                self.sandbox_links.insert((self.context, v, root));
            }
            None if !self.first_pass => {
                self.sandbox_links.insert((self.context, v, u16::MAX));
            }
            None => {}
        }
    }

    /// The variable `place` lies in.
    fn root_of_place(place: &Value) -> Option<u16> {
        match place.unspan() {
            Value::TupleGet(t, _) => Some(*t),
            other => lhs_root_var(other),
        }
    }

    /// The parameters the function's caller hands its data in: every one but the buffer the
    /// compiler adds for the answer, which holds what the function builds.
    fn given_params(&self) -> Vec<u16> {
        let attributes = &self.data.def(self.context).attributes;
        let mut args = self.vars.arguments();
        args.retain(|&v| {
            let name = self.vars.name(v);
            !attributes.iter().any(|a| a.hidden && a.name == name)
        });
        if let Some(item) = self.upgrade_item() {
            args.retain(|&v| v != item);
        }
        args
    }

    /// `@FR-Cap-Own` — does the way to `place` pass a stored reference (`w.r.z`)?  What lies behind
    /// one is not part of the record the reference stands in, so it is the host's, whoever owns
    /// that record.  A function may answer a place behind a reference in what it is given.
    fn passes_reference(&self, place: &Value) -> bool {
        let Value::Call(d, args) = place.unspan() else {
            return false;
        };
        let def = self.data.def(*d);
        if def.is_operator() {
            // The slot of a captured value in the closure's own record is no step out of it.
            let captured = matches!(args.first().map(Value::unspan), Some(Value::Var(v))
                if *v == self.closure_param);
            return def.name() == "OpGetDbRef" && !captured
                || args.first().is_some_and(|a| self.passes_reference(a));
        }
        args.iter().any(|a| self.passes_reference(a))
            || def
                .attributes()
                .iter()
                .any(|a| crate::data::stored_ref_leads_to(&self.data, &a.typedef, &def.returned))
    }

    /// Is `value` a stored reference itself, in one of its arms at least?
    fn views_reference(&self, value: &Value) -> bool {
        match value.unspan() {
            Value::Call(d, _) => {
                self.data.def(*d).name() == "OpGetDbRef" && self.passes_reference(value)
            }
            Value::If(_, yes, no) => self.views_reference(yes) || self.views_reference(no),
            Value::Block(b) => b.operators.last().is_some_and(|v| self.views_reference(v)),
            _ => false,
        }
    }

    /// Does `place` lie in a parameter, or in what a link or a view of one names, or behind a stored
    /// reference?  One that names no variable counts as the host's.
    pub(crate) fn place_is_the_hosts(&self, place: &Value) -> bool {
        self.place_lies_in(place, &self.given_params())
    }

    /// The same for the variables `args`.
    pub(crate) fn place_lies_in(&self, place: &Value, args: &[u16]) -> bool {
        self.passes_reference(place)
            || Self::root_of_place(place).is_none_or(|r| self.root_aliases_argument(r, args))
    }

    /// @PLN86 2.4 — does this field/index write LHS target HOST data (reject) vs
    /// the script's OWN data (allow)?  HOST when the base root is a PARAMETER, or
    /// its type is anything but a script-defined struct — a host-library struct
    /// (which also catches aliasing, since `x: Player = player` is typed `Player`
    /// regardless of the value), a vector/scalar, or an unresolvable base.  A
    /// non-parameter local of a script-defined struct type is the script's own:
    /// mutable.  Conservative — when ownership can't be proven script, treat as
    /// host.  A struct type is "script-defined" iff its library is NOT a host
    /// allow-listed one (the script's own types live in the program's source,
    /// which is never `allow_libs`).
    fn raw_write_is_host_owned(&self, lhs: &Value) -> bool {
        // `w.r = o` writes the reference itself, which stands in `w`.
        let written = match lhs.unspan() {
            Value::Call(d, args) if self.data.def(*d).name() == "OpGetDbRef" => args.first(),
            _ => Some(lhs),
        };
        if written.is_some_and(|w| self.passes_reference(w)) {
            return true;
        }
        let Some(root) = lhs_root_var(lhs) else {
            return true;
        };
        // A PARAMETER root is host data — `v[i] = …` / `e.f = …` on a parameter mutates the
        // CALLER's value (proven: `fn f(v){ v[0]=99 }` leaves the caller's `orig[0]==99`).
        let args = self.given_params();
        if self.upgrade_item() == Some(root) {
            return false;
        }
        if args.contains(&root) {
            return true;
        }
        match self.vars.tp(root) {
            // `@FR-Cap-Own` is a PROVENANCE fact (`owned(e)`): a struct
            // local that VIEWS a parameter — a `for` variable over one of its collections, an
            // element or field bound to a local, a `&` alias — is the caller's data whatever its
            // type, and a write through it is a host write.  Asked first, as the
            // Vector arm below asks it.
            Type::Reference(_, _) if self.root_aliases_argument(root, &args) => true,
            // Otherwise the TYPE decides: a struct of a library the profile allows may have come
            // from a host call (`x = player(); x.health = …`), so it is host; a struct of the
            // script's own, or of a library the profile cannot reach, can only have been built
            // here, and building is free (Cap-Own, § Construction is unrestricted).
            Type::Reference(struct_def, _) => {
                let Some(lib) = crate::sandbox::def_library(&self.data, *struct_def) else {
                    return true;
                };
                // A library's own function is judged under each profile that reaches it.
                let mut profiles = self.sandbox.profiles.values();
                match self.def_sandbox.get(&self.context) {
                    Some(n) => (self.sandbox.profiles.get(n)).is_none_or(|p| p.allows_lib(&lib)),
                    None => profiles.any(|p| p.allows_lib(&lib)),
                }
            }
            // @PLN86 D-cap-3 + @PLN102 F6 — a NON-parameter local VECTOR is script-owned, so
            // `v[i] = e` is `Cap-Own` — EXCEPT one that ALIASES a parameter through a `&`-bind
            // (`r = &v`, even transitively `b = &a; a = &v`).  Such a local is TYPED `Vector`
            // yet a write through it reaches the caller's vector (proven: `r = &v; r[0] = 99`
            // ⇒ `v[0] == 99` — the earlier "even `r = &v` copies" premise was FALSE).  A
            // genuine copy (`c = v`, a literal, a slice) deps on a FRESH local store and never
            // reaches an argument.  Follow the dep CHAIN: a vector whose deps reach a parameter
            // is host; a genuinely-owned one is script.
            Type::Vector(..) => self.root_aliases_argument(root, &args),
            // A link to a place of the script's own data is that data.
            Type::RefVar(_) => self.root_aliases_argument(root, &args),
            // A scalar or an unresolvable base → host, conservatively.
            _ => true,
        }
    }

    /// True when a local vector `root` ALIASES a parameter through a `&`-bind chain — a write
    /// through it mutates the caller's vector, so it is host, not script-owned.  Follows the
    /// dep chain (`b` deps on `a`, `a` on the param `p`); a genuine copy deps only on a fresh
    /// local store and never reaches an argument.  @PLN102 F6 (closes the `r = &param` launder).
    fn root_aliases_argument(&self, root: u16, args: &[u16]) -> bool {
        let mut stack = vec![root];
        let mut seen: Vec<u16> = Vec::new();
        while let Some(v) = stack.pop() {
            if seen.contains(&v) {
                continue;
            }
            seen.push(v);
            if v == u16::MAX || args.contains(&v) || self.sandbox_views.contains(&(self.context, v))
            {
                return true;
            }
            let deps = self.vars.tp(v).depend();
            // A local that views a part of `d` may view it through a stored reference: a bind, a
            // pattern's capture, an arm of an `if`.  A link says itself what it names.
            let linked = self
                .sandbox_links
                .iter()
                .any(|&(d, l, _)| d == self.context && l == v);
            if !linked
                && deps.iter().any(|&d| {
                    d != v
                        && d != u16::MAX
                        && crate::data::stored_ref_leads_to(
                            &self.data,
                            self.vars.tp(d),
                            self.vars.tp(v),
                        )
                })
            {
                return true;
            }
            stack.extend(deps);
            stack.extend(
                self.sandbox_links
                    .iter()
                    .filter(|&&(d, l, _)| d == self.context && l == v)
                    .map(|&(_, _, root)| root),
            );
        }
        false
    }

    // <assign> ::= <operators> [ '=' | '+=' | '-=' | '*=' | '%=' | '/=' <operators> ]
    /// @PLN102 F2 — does this IR contain a call to a non-builtin (a user fn `n_*`
    /// or method `t_*`) — i.e. a potentially side-effecting / non-idempotent
    /// sub-expression?  Builtin `Op*` accessors/arithmetic are pure given stable
    /// args and may be re-evaluated freely; a place addressing sub-expression that
    /// reaches a user call must be bound once (compound-assign place-once, @C92).
    ///
    /// A WRITE is non-idempotent too, call or no call: `w[{c += 1; c}] -= 1` holds no user
    /// call, and without this arm the block ran for the read and again for the write — the
    /// value read from `w[2]` landed in `w[1]`, on both backends (loft#1825).
    /// Does evaluating this place's ADDRESSING twice differ from once (`(E-Asgn-Compound)`: the
    /// place is addressed exactly once)?  A user call does, and so does a BLOCK anywhere in it:
    /// a block holds statements, and a field write in one (`vi[{ c.calls += 1; 1 }] += j`) is an
    /// `OpSet…`, which [`Self::ir_has_user_call`] does not count (loft#2581 — the block ran
    /// twice in every compound write through such an index).
    /// The once-evaluated INDICES of a projection chain (`OpGetVector(v, size, i)` through
    /// further projections to its root): each index that has an effect
    /// ([`Self::addressing_has_effects`]) becomes an integer temp, set in source order, and the
    /// chain reads the temp.  `None` when an effect stands anywhere else — the chain's root, a
    /// keyed lookup's key — which only the element binding of `@PLN102 F2` keeps to one run.
    pub(crate) fn lift_index_temps(&mut self, chain: &mut Value) -> Option<Vec<Value>> {
        self.lift_index_temps_where(chain, &|p, index| p.addressing_has_effects(index))
    }

    /// [`Self::lift_index_temps`] for the indices `lifts` picks.
    pub(super) fn lift_index_temps_where(
        &mut self,
        chain: &mut Value,
        lifts: &dyn Fn(&Self, &Value) -> bool,
    ) -> Option<Vec<Value>> {
        let target = match chain {
            Value::Span(b) => &mut b.1,
            other => other,
        };
        let Value::Call(d, args) = target else {
            return (!self.addressing_has_effects(target)).then(Vec::new);
        };
        let d = *d;
        if !crate::use_analysis::names_a_place(&self.data, d) {
            return (!self.addressing_has_effects(target)).then(Vec::new);
        }
        let index_at = super::vectors::element_index_arg(self.data.def(d).name());
        let mut sets = self.lift_index_temps_where(args.first_mut()?, lifts)?;
        for (k, arg) in args.iter_mut().enumerate().skip(1) {
            if !lifts(self, arg) {
                continue;
            }
            if Some(k) != index_at {
                return None;
            }
            let tmp = self.create_unique("_index", &crate::data::I32);
            self.vars.defined(tmp);
            let index = std::mem::replace(arg, Value::Var(tmp));
            sets.push(v_set(tmp, index));
        }
        Some(sets)
    }

    /// `@FR-E-Asgn` — a record or struct-enum written into an element or a field of one
    /// (`h.ps[next(h)] = made(h)`): the place's indices reduce first, then the value.  The copy
    /// that writes a record reads its source before the place, so an index that runs code, or
    /// that the value can change, is taken into a temp ahead of the write.  Answers the temps
    /// and the place that reads them; `None` where the order cannot be told, or where a call
    /// stands in the place outside an index.  `LOFT_NO_RECORD_PLACE_TURN=1` answers `None`.
    pub(crate) fn record_place_turn(
        &mut self,
        to: &Value,
        val: &Value,
        f_type: &Type,
    ) -> Option<(Vec<Value>, Value)> {
        if !matches!(f_type.base(), Type::Reference(..) | Type::Enum(_, true, _))
            || !matches!(to.unspan(), Value::Call(..))
            || self.is_null_source(val)
            || crate::env_once!(std::env::var_os("LOFT_NO_RECORD_PLACE_TURN").is_some())
        {
            return None;
        }
        let mut place = to.clone();
        let sets = self.lift_index_temps_where(&mut place, &|p, index| {
            p.addressing_has_effects(index) && !p.addressing_only_reads(index)
                || p.value_changes_index(val, index)
        })?;
        (!sets.is_empty()).then_some((sets, place))
    }

    /// Can evaluating `val` change what `index` reads?  A local by an assignment of it or its `&`
    /// handed on; a record, a collection or a link by any call, which may write what it reaches,
    /// and by a write in a block of `val` itself.
    fn value_changes_index(&self, val: &Value, index: &Value) -> bool {
        let runs_code = self.ir_has_user_call(val);
        index.any_node(&mut |n| {
            let Value::Var(x) = n else {
                return false;
            };
            let tp = self.vars.tp(*x);
            if crate::data::is_dbref(tp.base()) || matches!(tp.base(), Type::RefVar(_)) {
                return runs_code || self.writes_through(val, *x);
            }
            val.any_node(&mut |m| match m {
                Value::Set(y, _) => y == x,
                Value::CallRef(..) => self.vars.is_captured(*x),
                Value::Call(d, args) => {
                    self.data.def(*d).name() == "OpCreateStack"
                        && matches!(args.first().map(Value::unspan), Some(Value::Var(y)) if y == x)
                }
                _ => false,
            })
        })
    }

    /// Does an operator of `val` write a place reached from `x`?
    fn writes_through(&self, val: &Value, x: u16) -> bool {
        val.any_node(&mut |n| {
            matches!(n, Value::Call(d, args)
                if self.data.def(*d).name().starts_with("Op")
                    && !crate::pure_reuse::reads_only(self.data.def(*d).name())
                    && args.first().is_some_and(|a| ir_mentions_var(a, x)))
        })
    }

    /// Does evaluating `v` only READ: every call an operator that reads its operands
    /// ([`crate::pure_reuse::reads_only`]), a native declared `#pure`, or a loft function whose
    /// body calls nothing else (the stdlib's `len` is `OpLengthVector(self)`), and no block,
    /// write or call through a function value?
    pub(crate) fn addressing_only_reads(&self, v: &Value) -> bool {
        let reads = |d: u32| -> bool {
            let def = self.data.def(d);
            let def_body = self.data.body(d);
            if crate::pure_reuse::reads_only(def.name())
                || crate::shared_call::pure_native(&self.data, d)
            {
                return true;
            }
            !matches!(def_body.code(), Value::Null)
                && !def_body.code().any_node(&mut |n| match n {
                    Value::Call(c, _) => !crate::pure_reuse::reads_only(self.data.def(*c).name()),
                    Value::Set(..) | Value::CallRef(..) | Value::Yield(_) => true,
                    _ => false,
                })
        };
        !v.any_node(&mut |n| match n {
            Value::Call(d, _) => (*d as usize) >= self.data.definitions.len() || !reads(*d),
            Value::Set(..)
            | Value::CallRef(..)
            | Value::Yield(_)
            | Value::Insert(_)
            | Value::Parallel(_) => true,
            Value::Block(_) => true,
            _ => false,
        })
    }

    /// Does working `v` out do more than read: a call, a bind, a block that writes, or a removal
    /// that answers (`w[if v.remove(0) { 1 } else { 0 }]`, loft#3685)?
    pub(crate) fn addressing_has_effects(&self, v: &Value) -> bool {
        self.ir_has_user_call(v)
            || v.any_node(&mut |n| match n {
                Value::Call(d, _) => (self.data.def(*d).name()).starts_with("OpRemove"),
                Value::Block(bl) => bl.operators.iter().any(|op| self.writes(op)),
                Value::Insert(ops) => ops.iter().any(|op| self.writes(op)),
                _ => false,
            })
    }

    /// Does evaluating `v` WRITE: a `Set` of a variable, or an operator that is not one of the
    /// reading ones ([`crate::pure_reuse::reads_only`])?  A block that only reads — a generic
    /// template's captured-variable marker (`tvcapture`: the closure, the name, its
    /// `OpGetDbRef`) — has no effect to keep to one run, and hoisting it minted a place temp the
    /// monomorph's lambda never slotted (`n += 1` on a capture, PR #2586's ICE).
    fn writes(&self, v: &Value) -> bool {
        v.any_node(&mut |n| match n {
            Value::Set(..) | Value::CallRef(..) | Value::Yield(_) | Value::Parallel(_) => true,
            Value::Call(d, _) => {
                (*d as usize) >= self.data.definitions.len() || {
                    let name = self.data.def(*d).name();
                    name.starts_with("Op") && !crate::pure_reuse::reads_only(name)
                }
            }
            _ => false,
        })
    }

    pub(crate) fn ir_has_user_call(&self, v: &Value) -> bool {
        match v {
            Value::Set(_, _) => true,
            Value::Call(d, args) => {
                // A generator step runs the generator's code and moves it on (`@FR-G-Next`): read
                // twice, it takes two items.
                !self.data.def(*d).name.starts_with("Op")
                    || self.data.def(*d).name == "OpCoroutineNext"
                    || args.iter().any(|a| self.ir_has_user_call(a))
            }
            // A dynamic call through a fn-ref is always a user call (non-idempotent).
            Value::CallRef(_, _) => true,
            // Every other shape descends through the keystone, so a call the callers must
            // not re-evaluate cannot hide under a wrapper nobody thought to name.  A lifted
            // container is the shape that reaches here: `getv(v)[0]` puts the call inside a
            // `Block("inline_container", [Set(tmp, getv(v)), Var(tmp)])` and hands that to
            // `OpGet…` as the accessor.  Answering FALSE there let @PLN102 F2 skip the
            // once-only hoist, and the accessor's call ran twice.
            other => {
                let mut found = false;
                other.for_each_child(&mut |c| {
                    if !found {
                        found = self.ir_has_user_call(c);
                    }
                });
                found
            }
        }
    }

    /// The ONE home for "is the identifier the lexer is parked on a BINDING
    /// occurrence?" — a name being declared, rather than a name being read.
    ///
    /// A binding name always wins over a definition of the same name: `len = 5`
    /// and `trim = 7` are ordinary locals even though `len` and `trim` are
    /// stdlib functions.  Two shapes bind:
    ///
    /// * `name = …` — the next token is `=` (never `==`).
    /// * the TYPED local `name: T = …`, where the next token is the `:` of the
    ///   annotation.  Once only ONE of the three call sites
    ///   actually peeked the `:` (in the bare-function-reference path of
    ///   `parse_var`).  The site above it — the flat `def_nr(name)` lookup —
    ///   never did, so a `both:` stdlib function, which registers a `Dynamic`
    ///   definition under its RAW spelling as well as `n_<name>`, matched there
    ///   and returned before the `:`-aware site was reached.  `exp: integer = 5`
    ///   then left the `:` unconsumed and the user saw *"Expect token ;"* on a
    ///   line whose syntax is correct.  A `self:` method (no `n_`/raw entry) and
    ///   a plain global (no raw entry) both bound fine, which is why the failure
    ///   read as "stdlib names are reserved" when the real axis is how the
    ///   receiver is declared.
    /// * an element of a tuple destructuring, `(a, trim) = pair()`, where the
    ///   next token is the `,` or `)` of the LHS list.  Missing this made the
    ///   two assignment forms disagree about what a legal binding name is:
    ///   `trim` resolved to the definition, the element was not a plain
    ///   variable, and the user got *"Tuple destructuring requires plain
    ///   variable names"* about a name that is exactly that.
    ///
    /// `in_tuple_lhs` is only ever set for a `( … ) =` statement, so the `,`
    /// and `)` arms cannot fire on an ordinary parenthesised expression.
    ///
    /// The `:` arm excludes `::` and `:=`, which START with a colon and bind
    /// nothing — the same pair [`crate::lexer::Lexer::peek_named_arg`] excludes
    /// when it decides whether an `ident :` opens a named argument.  A named
    /// argument is the other `ident :` that is not a binding, and it never
    /// reaches here: the argument-list parser consumes the name first.
    ///
    /// @C112 — a binding position mints a local whatever else carries that name.
    pub(crate) fn at_binding_name(&self) -> bool {
        (self.lexer.peek_token("=") && !self.lexer.peek_token("=="))
            // In a format hole `:` opens the format spec (`{x:3}`), never an annotation (the
            // annotation parse is skipped there too): read as a declaration, an unknown `zz` in
            // `"{zz:3}"` became a fresh null local and rendered as nothing, unreported.
            || (self.lexer.peek_token(":")
                && !self.in_format_expr
                && !self.lexer.peek_token("::")
                && !self.lexer.peek_token(":="))
            || (self.in_tuple_lhs && (self.lexer.peek_token(",") || self.lexer.peek_token(")")))
    }

    /// Look ahead for a tuple-destructuring LHS: a statement opening with `(`
    /// whose matching `)` is followed by `=`.  Pure lookahead — the lexer is
    /// reverted to where it started, so nothing is parsed twice.
    ///
    /// The scan accepts ONLY what such an LHS can contain — names, commas and
    /// nesting — and gives up the moment it meets anything else.  That bound is
    /// load-bearing, not tidiness: the lexer carries state across a format
    /// string, which `revert` does not restore, so a lookahead that walked into
    /// one desynced the real parse.  `(s.value, "v{s.value}")` is an ordinary
    /// tuple expression and is rejected on the `.`, long before the string.
    fn peek_tuple_lhs(&mut self) -> bool {
        if !self.lexer.peek_token("(") {
            return false;
        }
        let lnk = self.lexer.link();
        self.lexer.cont(); // step over "("
        let mut depth: u32 = 1;
        let mut names_only = true;
        while depth > 0 {
            if self.lexer.peek_token("(") {
                depth += 1;
            } else if self.lexer.peek_token(")") {
                depth -= 1;
            } else if !self.lexer.peek_token(",")
                && !matches!(self.lexer.peek().has, LexItem::Identifier(_))
            {
                names_only = false;
                break;
            }
            self.lexer.cont();
        }
        let binds = names_only && self.lexer.peek_token("=") && !self.lexer.peek_token("==");
        self.lexer.revert(lnk);
        binds
    }

    /// `@FR-O-Owner` (loft#3554) — a list that no buffer names (a generic's answer, a function value's) and
    /// that a pattern takes apart, `(a, c) = (g(1), g(2))`, is held in an owner of its own, as a
    /// plain call's is in its buffer: the tuple's member and the name bound to it both view that
    /// owner.  Typed as owning it, each released the one store.  Answers whether a member was.
    fn own_unnamed_members(&mut self, rhs: &mut Value, types: &mut [Type]) -> bool {
        let Value::Tuple(items) = rhs.unspan_mut() else {
            return false;
        };
        let mut any = false;
        for (item, tp) in items.iter_mut().zip(types) {
            if !matches!(tp.base(), Type::Vector(..))
                || !tp.depend().is_empty()
                || !self.data.answers_own_list(item)
            {
                continue;
            }
            let w = self
                .vars
                .work_refs_p2(&tp.base().without_deps(), &mut self.lexer);
            self.vars.mark_inline_ref(w);
            *tp = tp.with_deps(&Deps::frame1(w));
            let call = std::mem::replace(item, Value::Null);
            *item = v_block(
                vec![v_set(w, call), Value::Var(w)],
                tp.clone(),
                Self::JOIN_ARM_OWNER,
            );
            any = true;
        }
        any
    }

    /// `(T-Destr)` — a CONSTANT member of a tuple-literal right-hand side, read as itself
    /// rather than off the pattern's temp.  A constant cannot depend on the order the members
    /// are stored in, so `(O-Detach)` holds either way, and the store then sees the literal:
    /// `a: u8; (a, b) = (9, 1)` fits as `a = 9` does, where the temp's member is an `integer`
    /// that may not.
    fn destructure_constant_member(&self, rhs: &Value, i: usize) -> Option<Value> {
        let Value::Tuple(members) = rhs.unspan() else {
            return None;
        };
        let m = members.get(i)?;
        (self.const_int(m).is_some()
            || matches!(
                m.unspan(),
                Value::Float(_) | Value::Single(_) | Value::Boolean(_)
            ))
        .then(|| m.clone())
    }

    /// Does the statement begin with a parenthesised LIST — `( a , b … ) =` — whatever its
    /// members are?  `peek_tuple_lhs` asks the narrower "a list of NAMES"; this is the shape a
    /// `(T-Destr)` pattern has, places included, and the one a read of a tuple-typed FIELD
    /// (`p.v = (…)`) never has.  The two lower to the same `Value::Tuple` of reads, so the
    /// source spelling is what tells them apart.
    fn peek_list_lhs(&mut self) -> bool {
        if !self.lexer.peek_token("(") {
            return false;
        }
        let lnk = self.lexer.link();
        self.lexer.cont(); // step over "("
        let mut depth: u32 = 1;
        let mut list = false;
        // Bounded to what a pattern of places is made of — names, `.`, `,`, indexes — for
        // the reason `peek_tuple_lhs` gives: a lookahead that walks into a format string
        // desyncs the lexer, and `(s.value, "v{s.value}")` is an ordinary tuple expression.
        while depth > 0 {
            if self.lexer.peek_token("(") || self.lexer.peek_token("[") {
                depth += 1;
            } else if self.lexer.peek_token(")") || self.lexer.peek_token("]") {
                depth -= 1;
            } else if depth == 1 && self.lexer.peek_token(",") {
                list = true;
            } else if !self.lexer.peek_token(".")
                && !self.lexer.peek_token(",")
                && !matches!(
                    self.lexer.peek().has,
                    LexItem::Identifier(_) | LexItem::Integer(..)
                )
            {
                list = false;
                break;
            }
            self.lexer.cont();
        }
        let binds = list && self.lexer.peek_token("=") && !self.lexer.peek_token("==");
        self.lexer.revert(lnk);
        binds
    }

    /// `(T-Destr)` over PLACES — `(p.x, v[i], b) = e` with a member that is not a plain name.
    /// The right-hand side is evaluated ONCE into a temp before any member is written
    /// (`(O-Detach)`, so `(p.x, p.y) = (p.y, p.x)` swaps), and each member is then an ordinary
    /// assignment of the temp's i-th element: the same `parse_assign_op` a lone `p.x = …`
    /// takes, so every store rule — conversion, narrowing, nullability, copy — is the one that
    /// statement would get.  A pattern of names only keeps the binding path below it.
    ///
    /// The member list is read AFTER the right-hand side: the lexer reads ahead past the `=`,
    /// parses the value, then returns to the `(` for the targets and on to the end.
    fn parse_place_destructure(&mut self, code: &mut Value) -> Type {
        let start = self.lexer.link();
        let members = self.skip_pattern_members();
        self.lexer.token("=");
        let mut rhs = Value::Null;
        let mut rhs_type = self.expression(&mut rhs);
        if let Some((reads, elems)) = self.ref_tuple_subject(&rhs, &rhs_type) {
            rhs = reads;
            rhs_type = Type::Tuple(elems);
        }
        let end = self.lexer.link();
        let Some((elems, ref_def_nr)) = self.place_destructure_elems(&rhs_type) else {
            self.lexer.revert(end);
            drop(start);
            *code = Value::Null;
            return Type::Void;
        };
        if elems.len() != members && !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Tuple arity mismatch: left has {members} names, right has {} elements",
                elems.len()
            );
        }
        let tmp = self.vars.work_refs(&rhs_type, &mut self.lexer);
        if !self.first_pass {
            self.change_var_type(tmp, &rhs_type);
        }
        let constants: Vec<Option<Value>> = (0..elems.len())
            .map(|i| self.destructure_constant_member(&rhs, i))
            .collect();
        let mut steps = vec![Value::Set(tmp, Box::new(rhs))];
        self.lexer.revert(start);
        self.lexer.token("(");
        let saved_tuple_lhs = std::mem::replace(&mut self.in_tuple_lhs, true);
        for (i, constant) in constants.iter().enumerate().take(members) {
            let mut target = Value::Null;
            let mut parent_tp = Type::Unknown(0);
            let member_at = *self.lexer.pos();
            let alias_mark = self.alias_spelled.len();
            let f_type = self.parse_operators(&Type::Unknown(0), &mut target, &mut parent_tp, 0);
            let (read, elem_tp) =
                self.place_destructure_read(tmp, i, &elems, ref_def_nr, constant.as_ref());
            let to = target.clone();
            // A name the pattern binds is defined by this store, as a lone `c = …` defines it.
            if let Value::Var(v) = target
                && !self.first_pass
                && self.vars.exists(v)
            {
                self.vars.defined(v);
            }
            self.judge_written_place(&to, "=");
            let var_nr = self.assign_var_nr(&mut target, "=", &f_type, &mut parent_tp);
            self.refuse_binder_assign(&to, &member_at, alias_mark);
            self.preset_rhs = Some((read, elem_tp));
            self.parse_assign_op(&mut target, "=", &f_type, &to, parent_tp, var_nr, false);
            self.preset_rhs = None;
            steps.push(target);
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.in_tuple_lhs = saved_tuple_lhs;
        self.lexer.revert(end);
        *code = Value::Insert(steps);
        Type::Void
    }

    /// Step over a `( … )` pattern, answering how many members it has at its top level.
    fn skip_pattern_members(&mut self) -> usize {
        self.lexer.token("(");
        let mut depth: u32 = 1;
        let mut members: usize = 1;
        while depth > 0 && self.lexer.peek().has != LexItem::None {
            if self.lexer.peek_token("(")
                || self.lexer.peek_token("[")
                || self.lexer.peek_token("{")
            {
                depth += 1;
            } else if self.lexer.peek_token(")")
                || self.lexer.peek_token("]")
                || self.lexer.peek_token("}")
            {
                depth -= 1;
            } else if depth == 1 && self.lexer.peek_token(",") {
                members += 1;
            }
            self.lexer.cont();
        }
        members
    }

    /// The member types of a place pattern's right-hand side, and the synthetic `__tuple<…>`
    /// definition when the tuple is stored as one (`u32::MAX` otherwise).  `None` after
    /// reporting why it cannot be destructured.  A NULLABLE tuple has no members to store
    /// (`(N-Index)`'s `τ?`), so it is refused with the names path's cure before the shape is
    /// asked of the peeled type.
    fn place_destructure_elems(&mut self, rhs_type: &Type) -> Option<(Vec<Type>, u32)> {
        if self.nullable_tuple_elems(rhs_type).is_some() {
            if !self.first_pass {
                let spelled = rhs_type.source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot destructure `{spelled}` — the tuple may be absent, and an \
                     absent tuple has no members; discharge it first (`(a, b) = t?`, or \
                     `(a, b) = t ?? (…)`)"
                );
            }
            return None;
        }
        match rhs_type.base() {
            Type::Tuple(elems) => Some((elems.clone(), u32::MAX)),
            Type::Reference(d_nr, _) if self.data.def(*d_nr).name().starts_with("__tuple<") => {
                let elems = self
                    .data
                    .def(*d_nr)
                    .attributes
                    .iter()
                    .map(|a| a.typedef.clone());
                Some((elems.collect(), *d_nr))
            }
            _ => {
                if !self.first_pass && !rhs_type.is_unknown() {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot destructure a non-tuple value"
                    );
                }
                None
            }
        }
    }

    /// The value member `i` of a place pattern stores, and its type: the member itself when it
    /// is a constant, else a read off the pattern's temp — a tagged `S?` member read through
    /// its tag, as the names path reads it.
    fn place_destructure_read(
        &mut self,
        tmp: u16,
        i: usize,
        elems: &[Type],
        ref_def_nr: u32,
        constant: Option<&Value>,
    ) -> (Value, Type) {
        let elem = &elems[i];
        let mut read = if let Some(c) = constant {
            c.clone()
        } else if ref_def_nr == u32::MAX {
            Value::TupleGet(tmp, i as u16)
        } else {
            let offset = crate::data::stored_tuple_offsets_for_def(
                &self.data,
                &self.database,
                ref_def_nr,
                elems.len(),
            )
            .map_or_else(
                || crate::data::element_stack_offsets(elems)[i] as u32,
                |offs| u32::from(offs[i]),
            );
            let base = Value::Var(tmp);
            if let Some(read) = self.out_of_line_tuple_member(ref_def_nr, i, elem, offset, &base) {
                read
            } else {
                let nullable = matches!(elem, Type::Optional(_));
                self.get_val(elem, nullable, offset, base, u32::MAX)
            }
        };
        let mut elem_tp = elem.clone();
        if let Some((syn, pointer)) = self.tagged_pointer_type(elem) {
            read = self.emit_nullable_slot_read(syn, read, elem);
            elem_tp = Self::slot_view_type(&read, pointer);
        }
        (read, elem_tp)
    }

    /// Parse an assignment, keeping [`Parser::last_place_discharge`] the answer for the
    /// left-hand side that is being parsed HERE.
    ///
    /// The flag records which of the two spellings built the last discharge — a postfix `x?`,
    /// which names a place, or an explicit `(a ?? d)`, which names two values and none
    /// (`@FR-E-Asgn-Discharge`).  `parse_assign_inner` clears it before parsing its own left
    /// side so an earlier statement's answer cannot be read as this one's, and a left side
    /// re-enters that function for every sub-expression it contains — an index (`h?[k]`), a
    /// call argument.  A nested clear therefore erased the answer the OUTER left side had
    /// already recorded: `b.d? += […]` survived because nothing is parsed after its `?`,
    /// while `h?[k] = v` had its `?` forgotten by the time the place was judged, so the
    /// place read as an explicit coalesce and was refused.
    ///
    /// Restoring on the way out confines each nesting level to its own answer: the inner
    /// parse cannot leak one outward, and cannot destroy the one already standing.
    /// Does this type carry a `text` anywhere inside a tuple — at the top level or through
    /// a NESTED tuple member?
    ///
    /// The question is about TRANSPORT, not about the top-level shape: a tuple argument is
    /// passed with borrowed text elements however deeply they sit, so `((integer, text), …)`
    /// needs the owning promotion exactly as `(integer, text)` does (`@FR-F-ParamTuple`, and the
    /// same one-level-in fact the read side keeps).
    /// `@FR-Const-Foreign` — does `code`, the assignment just built, bind the value of a call to
    /// a `-> const T` producer (`Definition::returned_const`: a mapped file, a library's adopted
    /// buffer)?  Searched through the wrappers an assignment is built in — the `Set` of the
    /// target, a block's tail — because the call is what decides, not how the bind is spelled.
    fn binds_foreign_value(&self, code: &Value, target: u16) -> bool {
        match code.unspan() {
            // A WHOLE-VALUE bind of another local (`w = b`) is a copy, the reader's own
            // (`@FR-B-Copy`) — the very cure the refusal of a write names ("copy it first");
            // reading it as foreign refused the cure for a record (loft#2083).  The coalesce
            // temp and a slice view keep their own arms.
            Value::Set(v, rhs) if *v == target => {
                !matches!(rhs.unspan(), Value::Var(_)) && self.value_is_foreign(rhs, &[])
            }
            // A SLICE of foreign data bound to a local is a view of the same bytes, read in
            // place without a copy (`OpSliceView`, @PLN174 F4b) — foreign itself.
            Value::Call(d, args)
                if self.data.def(*d).name() == "OpSliceView"
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == target)
                    && matches!(args.get(1).map(Value::unspan),
                        Some(Value::Var(src)) if self.foreign_bound.contains(&(self.context, *src))) =>
            {
                true
            }
            Value::Insert(ops) => ops.iter().any(|o| self.binds_foreign_value(o, target)),
            Value::Block(b) => b
                .operators
                .iter()
                .any(|o| self.binds_foreign_value(o, target)),
            _ => false,
        }
    }

    /// `@FR-Const-Foreign` — is `v` foreign data: a call to a `-> const T` producer
    /// (`Definition::returned_const`), a variable bound to foreign data, an `if` either of
    /// whose arms is foreign (a null-coalesce `file_map(p) ?? []` answers the mapped bytes on
    /// one), a block whose tail is, or a variable `scope` (the enclosing block's statements)
    /// bound to such a value — the coalesce's temp.  Anything else is the program's own: a
    /// copy, a literal, a computed value.
    fn value_is_foreign(&self, v: &Value, scope: &[Value]) -> bool {
        self.value_is_foreign_from(v, scope, &mut Vec::new())
    }

    /// [`Self::value_is_foreign`] with the locals already asked: a local's assignments are
    /// followed once.  Locals that are assigned from each other (`y = n; x = y; y = x; y`)
    /// form a cycle, and following it again and again overflowed the stack — a crash of the
    /// compiler on a valid program.  Asked once, a local still contributes every assignment it
    /// has, so the answer is the same wherever the walk ended before.
    fn value_is_foreign_from(&self, v: &Value, scope: &[Value], asked: &mut Vec<u16>) -> bool {
        match v.unspan() {
            Value::Call(d, _) => {
                (*d as usize) < self.data.definitions.len()
                    && !self.data.def(*d).returned_ref
                    && self.data.def(*d).returned_const
            }
            Value::If(_, a, b) => {
                self.value_is_foreign_from(a, scope, asked)
                    || self.value_is_foreign_from(b, scope, asked)
            }
            Value::Block(b) => b
                .operators
                .last()
                .is_some_and(|t| self.value_is_foreign_from(t, &b.operators, asked)),
            Value::Var(x) => {
                if asked.contains(x) {
                    return false;
                }
                asked.push(*x);
                self.foreign_bound.contains(&(self.context, *x))
                    || scope.iter().any(|op| {
                        matches!(op.unspan(), Value::Set(y, rhs)
                            if y == x && self.value_is_foreign_from(rhs, scope, asked))
                    })
            }
            _ => false,
        }
    }

    /// `@FR-Const-Foreign` — a function whose result is foreign data says so: `-> const T`.
    /// Declared `-> T`, it would hand the caller foreign data as a writable value, which
    /// `(Const-Foreign)` forbids (@C139), so it is refused with the cure — the declaration
    /// says `const`, or the function returns a copy.  Asked of the body's tail and of every
    /// `return`.
    pub(crate) fn refuse_unmarked_foreign_return(&mut self) {
        if self.first_pass || self.data.def(self.context).returned_const {
            return;
        }
        let code = self.data.body(self.context).code();
        let mut foreign = match code.unspan() {
            Value::Block(b) => b
                .operators
                .last()
                .is_some_and(|t| self.value_is_foreign(t, &b.operators)),
            _ => false,
        };
        if !foreign {
            code.walk(&mut |n| {
                if let Value::Return(r) = n.unspan()
                    && self.value_is_foreign(r, &[])
                {
                    foreign = true;
                }
            });
        }
        if foreign {
            let name = self
                .data
                .def(self.context)
                .name()
                .trim_start_matches("n_")
                .to_string();
            let tp = self
                .data
                .display_type_name(&self.data.def(self.context).returned().clone());
            diagnostic!(
                self.lexer,
                Level::Error,
                "'{name}' returns read-only data the program does not own (a mapped file or a \
                 library's buffer) as a writable `{tp}` — declare it `-> const {tp}`, or return \
                 a copy"
            );
        }
    }

    /// `@FR-Const-Foreign` / `@FR-Const-Value` — foreign data is never presented as writable
    /// (@C139): a variable whose FIRST binding is a `-> const T` producer's value is
    /// value-const, so every write through it is refused before the program runs.  A later
    /// binding of such a value into a variable that is not value-const would present it as
    /// writable, so it is refused, with the cure: bind it to a name of its own (`w = v` then
    /// binds a copy).
    fn bind_foreign_value(&mut self, v: u16, code: &Value, first_bind: bool) {
        if v as usize >= self.vars.count() as usize || !self.binds_foreign_value(code, v) {
            return;
        }
        if first_bind {
            self.vars.set_value_const(v);
            self.foreign_bound.insert((self.context, v));
        } else if !self.vars.is_value_const(v) && !self.first_pass {
            let name = crate::variables::author_spelling(self.vars.name(v));
            diagnostic!(
                self.lexer,
                Level::Error,
                "'{name}' is writable, and this value is read-only data the program does not own \
                 (a mapped file or a library's buffer) — bind it to a name of its own \
                 (`m = file_map(p)`), and copy that where a writable value is needed (`{name} = m`)"
            );
        }
    }

    /// A text PARAMETER that is written — `t = …`, `t += …` — or LINKED (`c = &t`) takes an
    /// owned local (`__tp_<name>`, seeded at function entry) the first time either names it.
    /// The parameter is the caller's text passed borrowed (a `Str` view), so neither a write
    /// nor a link can land on it: a link to the view read its bytes as a `String` (an empty
    /// result, then a crash, loft#2422).  First pass only — the name is remapped, so the
    /// second pass reads every mention as the owned local, which is `(F-ParamScalar)`'s copy.
    pub(crate) fn promote_text_param(&mut self, var_nr: u16) -> u16 {
        let name = self.vars.name(var_nr).to_string();
        // The copy may be absent where the parameter may be, and says so (`@FR-N-Shape`).
        let tp = if self.vars.may_be_absent(var_nr) {
            Type::Optional(Box::new(Type::Text(Deps::none())))
        } else {
            Type::Text(Deps::none())
        };
        let shadow = self.vars.add_variable(
            crate::variables::VarName::made(&format!("__tp_{name}")),
            &tp,
            &mut self.lexer,
        );
        self.vars.set_promoted_from(shadow, var_nr);
        // A const text arg still promotes to a local String so a rebind
        // (`p = …`) has a slot to write, but the promoted local INHERITS the
        // const axis so the const guard still fires: value-const blocks `+=`
        // (mutation) while allowing `=` (rebind); binding-const the reverse.
        if self.vars.is_value_const(var_nr) {
            self.vars.set_value_const(shadow);
        }
        if self.vars.is_const_binding(var_nr) {
            self.vars.set_const_binding(shadow);
        }
        self.vars.remap_name(
            crate::variables::VarName::new(&name, self.vars.name_kind(var_nr)),
            shadow,
        );
        shadow
    }

    /// `@FR-C-Var` — the type a tuple member of type `member` takes once a value of type `value`
    /// is written into it: the enum, where the member is typed by the VARIANT its literal built
    /// (`(Leaf { … }, 1)`) and the value is another variant or the enum itself.  `None` where the
    /// member's type stands.  A plain local rebound to another variant widens the same way.
    fn member_widened_by(&self, member: &Type, value: &Type) -> Option<Type> {
        let wide = self.variant_parent_enum(member)?;
        let same = matches!(
            (member.base(), value.unrewritten().base()),
            (Type::Reference(m, _), Type::Reference(v, _)) if m == v
        );
        if same || matches!(value.base(), Type::Null) || !self.slot_takes_base(&wide, value.base())
        {
            return None;
        }
        Some(if matches!(member, Type::Optional(_)) {
            Type::optional(wide)
        } else {
            wide
        })
    }

    /// Give the member `lhs` names the type `wide`, in the root tuple's type and in each work
    /// variable the chain reads it through.  In both passes, so a read, a copy or a return of the
    /// member above the write sees the type it can hold too: left typed as the variant, each of
    /// them was laid out as that variant and lost the other's fields.
    fn widen_written_member(&mut self, lhs: &NestedTupleLhs, wide: &Type) {
        fn at_path(tp: &Type, path: &[u16], wide: &Type) -> Type {
            let Some((i, rest)) = path.split_first() else {
                // The deps are the ones the variable's own type holds: the type a READ of the
                // member answers names the tuple as its owner, and stored back it made the
                // tuple a borrower of itself, whose member nothing disarmed.
                let deps = match tp.base() {
                    Type::Reference(_, deps) | Type::Enum(_, _, deps) => deps.clone(),
                    _ => return tp.clone(),
                };
                let Type::Enum(e, heap, _) = wide.base() else {
                    return tp.clone();
                };
                let out = Type::Enum(*e, *heap, deps);
                return if matches!(tp, Type::Optional(_)) {
                    Type::optional(out)
                } else {
                    out
                };
            };
            let Type::Tuple(members) = tp.base() else {
                return tp.clone();
            };
            let mut members = members.clone();
            if let Some(m) = members.get_mut(usize::from(*i)) {
                *m = at_path(m, rest, wide);
            }
            let out = Type::Tuple(members);
            if matches!(tp, Type::Optional(_)) {
                Type::optional(out)
            } else {
                out
            }
        }
        let mut path: Vec<u16> = lhs.chain.iter().map(|(_, i)| *i).collect();
        path.push(lhs.leaf_idx);
        let holders = std::iter::once(lhs.root).chain(lhs.chain.iter().map(|(w, _)| *w));
        for (depth, v) in holders.enumerate() {
            let tp = at_path(self.vars.tp(v), &path[depth..], wide);
            self.vars.set_type(v, tp);
        }
    }

    /// `@FR-F-ParamTuple` — a by-value tuple PARAMETER carrying text whose member is written takes an
    /// owned shadow local (`__tp_<name>`, seeded at function entry), the first time any write
    /// names it: a plain `t.0 = …` and a compound `t.0 += …` alike.  The parameter itself is
    /// the caller's tuple passed borrowed (`&str` members on `--native`), so a write to it
    /// cannot land; the shadow is `(F-ParamScalar)`'s own copy.  First pass only — the name is
    /// remapped, so the second pass reads every mention as the shadow.  `None` when `root`
    /// needs no shadow.
    fn promote_written_tuple_param(&mut self, root: u16) -> Option<u16> {
        if !self.first_pass
            || root >= self.vars.count()
            || !self.vars.is_argument(root)
            || !Self::tuple_carries_text(self.vars.tp(root))
        {
            return None;
        }
        let name = self.vars.name(root).to_string();
        let tp = self.vars.tp(root).clone();
        let shadow = self.vars.add_variable(
            crate::variables::VarName::made(&format!("__tp_{name}")),
            &tp,
            &mut self.lexer,
        );
        self.vars.set_promoted_from(shadow, root);
        // The promoted local inherits the const axis, so the const guard still
        // fires on it — the same pairing the text promotion keeps.
        if self.vars.is_value_const(root) {
            self.vars.set_value_const(shadow);
        }
        if self.vars.is_const_binding(root) {
            self.vars.set_const_binding(shadow);
        }
        self.vars.remap_name(
            crate::variables::VarName::new(&name, self.vars.name_kind(root)),
            shadow,
        );
        Some(shadow)
    }

    /// `@FR-B-Copy` — each heap member of the tuple `code` reads off a record is copied, `tp` its
    /// type after it.
    pub(super) fn copy_unboxed_members(&mut self, code: &mut Value, tp: &mut Type) {
        let Type::Tuple(mut types) = tp.base().clone() else {
            return;
        };
        let Some(slot) = unboxed_members(code) else {
            return;
        };
        let mut members = std::mem::take(slot);
        for (m, t) in members.iter_mut().zip(types.iter_mut()) {
            if let Some(owned) = self.tuple_member_bound_copy(m, t) {
                *t = owned;
            }
        }
        if let Some(slot) = unboxed_members(code) {
            *slot = members;
        }
        // `@FR-N-Shape`: the shape was read through `?`, so a `?` it carried is kept.
        *tp = if tp.peel_optional().1 {
            Type::optional(Type::Tuple(types))
        } else {
            Type::Tuple(types)
        };
    }

    /// `@FR-B-Copy` with `@FR-T-Cons` — the whole-tuple bind `u = src` as the tuple of its
    /// member reads, each heap member given a frame-local backing by
    /// [`tuple_member_owned_copy`](Self::tuple_member_owned_copy), so the bound value is
    /// INDEPENDENT of `src`.  Answers the value and its type.  The one home for that lowering:
    /// a user's bind and the entry seed of a by-value tuple parameter's shadow
    /// (`@FR-F-ParamTuple`) read it.
    pub(crate) fn tuple_whole_bind_copy(&mut self, src: u16, elems: &[Type]) -> (Value, Type) {
        let mut types = elems.to_vec();
        let mut members: Vec<Value> = Vec::with_capacity(elems.len());
        for (i, t) in elems.iter().enumerate() {
            let mut m = Value::TupleGet(src, i as u16);
            if let Some(owned) = self.tuple_member_owned_copy(&mut m, t) {
                types[i] = owned;
                // `(H-Move)`: a whole-tuple bind MOVES the members of a tuple this function
                // owns, while a member read written into a literal (`(t.0, 2)`) is a COPY.
                // The two lower onto the same IR, so the builder names the difference and
                // the scope pass reads the name.
                if let Value::Block(b) = m.unspan_mut() {
                    b.name = "tuple_member_move";
                }
            }
            members.push(m);
        }
        (Value::Tuple(members), Type::Tuple(types))
    }

    /// The statement that seeds the promoted shadow `shadow` of argument `original` at function
    /// entry: a boxed cell's allocation (#685), a tuple's copy ([`Self::tuple_param_seed`]), or
    /// the plain copy of the argument.
    fn promoted_arg_seed(&mut self, ops: &[Value], shadow: u16, original: u16) -> Value {
        let shadow_tp = self.vars.tp(shadow).clone();
        crate::parser::vectors::boxed_cell_def(&shadow_tp, &self.data)
            .and_then(|cell| {
                self.boxed_cell_alloc_and_set(shadow, cell, Value::Var(original))
                    .or_else(|| self.tuple_cell_seed(shadow, cell, original))
            })
            .or_else(|| self.tuple_param_seed(ops, shadow, original))
            .or_else(|| self.value_param_seed(shadow, original))
            .unwrap_or_else(|| v_set(shadow, Value::Var(original)))
    }

    /// P17-R1 stage 1 — the entry seed of a tuple parameter a closure writes: its cell, made
    /// and filled member by member from the argument, as a tuple's first write fills it.
    fn tuple_cell_seed(&mut self, shadow: u16, cell: u32, original: u16) -> Option<Value> {
        let value = self.data.def(cell).attributes().first()?.typedef.clone();
        let Type::Tuple(elems) = value.base().clone() else {
            return None;
        };
        let kt = i32::from(self.data.def(cell).known_type());
        let mut ops = vec![
            v_set(shadow, Value::Null),
            self.cl("OpDatabase", &[Value::Var(shadow), Value::Int(kt)]),
        ];
        ops.extend(self.emit_tuple_set_ops(&Value::Var(shadow), 0, &elems, Value::Var(original)));
        Some(Value::Insert(ops))
    }

    /// `@FR-F-ParamValue` (@C198) — the entry seed of a value-struct parameter's shadow: its
    /// own record, a copy of the argument's (`shadow = null; OpDatabase; OpCopyRecord`), so a
    /// write through the parameter stays in the callee and a write to the argument's place by
    /// another route leaves it.  A `V?` parameter's copy is made only where the argument is
    /// present: a copy of an absent value is absent (`@FR-B-Copy` over `@FR-L-Null`).
    /// `opt::param_value_copy` drops the copy where no call of the function can write a store.
    pub(super) fn value_param_seed(&mut self, shadow: u16, original: u16) -> Option<Value> {
        let tp = self.vars.tp(original).clone();
        if !self.is_value_param(&tp) {
            return None;
        }
        let Type::Reference(d, _) = *tp.base() else {
            return None;
        };
        let kt = i32::from(self.data.def(d).known_type());
        let mint = self.cl("OpDatabase", &[Value::Var(shadow), Value::Int(kt)]);
        let copy = self.cl(
            "OpCopyRecord",
            &[Value::Var(original), Value::Var(shadow), Value::Int(kt)],
        );
        let fill = if tp.peel_optional().1 {
            vec![v_if(
                self.cl("OpConvBoolFromRef", &[Value::Var(original)]),
                Value::Insert(vec![mint, copy]),
                Value::Null,
            )]
        } else {
            vec![mint, copy]
        };
        Some(Value::Insert(
            std::iter::once(v_set(shadow, Value::Null))
                .chain(fill)
                .collect(),
        ))
    }

    /// `@FR-F-ParamTuple` — the entry seed of tuple shadow `shadow` of parameter `original`,
    /// when it has a heap member: the copy built at the start of this pass, unless the finished
    /// body `ops` only reads it — then `None`, the plain alias it would be without the rule, and
    /// the shadow is typed as a view of the parameter's members.
    fn tuple_param_seed(&mut self, ops: &[Value], shadow: u16, original: u16) -> Option<Value> {
        let copy = self
            .tuple_param_seeds
            .iter()
            .find(|(s, _)| *s == shadow)
            .map(|(_, v)| v.clone())?;
        // A returned record or collection is the caller's join to judge (`@FR-O-Oracle`: an
        // answer in an argument's store is copied at the bind); a returned TUPLE has no such
        // join, so one that carries a member escapes.
        let walk = super::passes::MemberWalk {
            data: &self.data,
            p: shadow,
            done: &self.pass2_bodies,
            stdlib_done: !self.default,
            ret_holds_ref: Self::tuple_carries_heap(self.data.def(self.context).returned()),
        };
        if walk.only_read(ops) {
            // A view of the caller's members: each heap member depends on the parameter, so
            // the frame never frees what the caller owns.
            let tp = Self::tuple_view_of(self.vars.tp(original), original);
            self.vars.set_type(shadow, tp);
            None
        } else {
            Some(v_set(shadow, copy))
        }
    }

    /// The type of a tuple that VIEWS parameter `on`'s members: each non-scalar member, at any
    /// tuple depth, depends on `on`, so a frame holding it frees none of them
    /// (`@FR-F-ParamTuple`'s alias seed).
    fn tuple_view_of(tp: &Type, on: u16) -> Type {
        match tp.base() {
            Type::Tuple(ms) => Type::Tuple(ms.iter().map(|m| Self::tuple_view_of(m, on)).collect()),
            b if crate::data::is_scalar(b) => tp.clone(),
            _ => tp.depending(on),
        }
    }

    /// Does a by-value tuple of this type hold a member a write can reach THROUGH — a record,
    /// a collection, at any tuple depth?  A `text` member is the tuple's own value
    /// (`promote_written_tuple_param`), and a scalar one is copied with the slot.
    /// `@FR-F-ParamValue` (@C198) — is a by-value parameter of this type the callee's own value
    /// record: a plain value struct, present or `V?` (`@FR-N-Shape`: the `?` is a presence bit
    /// over the same record).  `LOFT_NO_PARAM_VALUE_COPY=1` leaves it the caller's view.
    /// `@FR-Op-Hook` — is `v` the `self` of the hook being parsed?  A hook acts on that value
    /// itself, so it takes no by-value copy (`@FR-F-ParamValue`).
    pub(crate) fn hook_self(&self, v: u16) -> bool {
        self.vars.name(v) == "self"
            && self.context != u32::MAX
            && crate::data::Data::is_hook_key(self.data.def(self.context).name())
    }

    pub(crate) fn is_value_param(&self, tp: &Type) -> bool {
        matches!(tp.base(), Type::Reference(d, _) if self.data.is_value_struct(*d))
            && !crate::env_once!(std::env::var_os("LOFT_NO_PARAM_VALUE_COPY").is_some())
    }

    pub(crate) fn tuple_carries_heap(tp: &Type) -> bool {
        match tp.base() {
            Type::Tuple(members) => members.iter().any(|m| {
                let b = m.base();
                (!crate::data::is_scalar(b) && !matches!(b, Type::Text(_) | Type::Tuple(_)))
                    || Self::tuple_carries_heap(m)
            }),
            _ => false,
        }
    }

    pub(super) fn tuple_carries_text(tp: &Type) -> bool {
        match tp.base() {
            Type::Tuple(members) => members
                .iter()
                .any(|m| matches!(m.base(), Type::Text(_)) || Self::tuple_carries_text(m)),
            _ => false,
        }
    }

    /// Does `hay` WRITE INTO `needle` — is there a mutating call in its tree whose target
    /// (first argument) is that exact place?
    ///
    /// Asked of a right-hand side and its destination, this is *"does this expression
    /// construct in place?"* — the shape a vector literal takes when the destination is a
    /// collection it can build straight into.  Such an RHS needs the clear BEFORE it and no
    /// append after it.
    ///
    /// ⚠ *Writes into*, not *mentions*.  Asked as "does the RHS name the destination
    /// anywhere?", this also answers yes for a comprehension that READS its own destination
    /// (`s.v = [… for x in s.v]`) — which builds a fresh vector and needs the
    /// ordinary clear-then-append.  Treating that as build-in-place clears the source before
    /// the comprehension reads it and assigns nothing back: seven cells of its guard
    /// answered `[]`.  The mutating-op test is what separates reading the destination from
    /// filling it, and it shares [`crate::parser::op_writes_first_arg`] with the two mutation
    /// walkers so the three cannot drift.
    fn value_writes_into(&self, hay: &Value, needle: &Value) -> bool {
        let hay = hay.unspan();
        if let Value::Call(d, args) = hay
            && (*d as usize) < self.data.definitions.len()
            && crate::parser::op_writes_first_arg(self.data.def(*d).name())
            && let Some(first) = args.first()
            && *first.unspan() == *needle.unspan()
        {
            return true;
        }
        match hay {
            Value::Call(_, args)
            | Value::Insert(args)
            | Value::Tuple(args)
            | Value::Parallel(args)
            | Value::CallRef(_, args) => args.iter().any(|a| self.value_writes_into(a, needle)),
            Value::Block(b) | Value::Loop(b) => b
                .operators
                .iter()
                .any(|o| self.value_writes_into(o, needle)),
            Value::If(c, t, e) => {
                self.value_writes_into(c, needle)
                    || self.value_writes_into(t, needle)
                    || self.value_writes_into(e, needle)
            }
            Value::Set(_, v)
            | Value::Return(v)
            | Value::Drop(v)
            | Value::Yield(v)
            | Value::TuplePut(_, _, v) => self.value_writes_into(v, needle),
            Value::Iter(_, a, b, c) => {
                self.value_writes_into(a, needle)
                    || self.value_writes_into(b, needle)
                    || self.value_writes_into(c, needle)
            }
            _ => false,
        }
    }

    /// `@FR-O-Borrow-Final`: does `value` read a local other than `target` whose type is a heap
    /// record, or not resolved yet — a local a projection of it could view?  The fallback is
    /// `false`: a value naming no such local cannot be a view of one, and a `false` keeps the
    /// in-place rebuild the lookahead allows today.
    fn reads_a_record_local(&self, value: &Value, target: u16) -> bool {
        let mut found = false;
        value.walk(&mut |n| {
            if let Value::Var(r) = n
                && *r != target
                && *r < self.vars.count()
                && !self.vars.is_compiler_generated(*r)
            {
                // `@FR-N-Shape`: `RW?` of a type pass 1 has not resolved is `Optional(Unknown)`,
                // as unresolved as `Unknown` itself.
                let tp = self.vars.tp(*r);
                if tp.base().is_unknown()
                    || matches!(tp.base(), Type::Reference(_, _) | Type::Enum(_, true, _))
                {
                    found = true;
                }
            }
        });
        found
    }

    /// `@FR-H-Move` — a `??` whose join borrows nothing (an OWNED join: the subject is an owned
    /// call's store and every default a store this frame mints) is a FRESH value, and a bind
    /// MOVES it: the local owns that store, as it owns an `if` of fresh arms.  So the local names
    /// none of the join's temps — its rebinds, its release and its return treat it as the owner
    /// it is — and the temps are marked as taken, for the scope pass to reset behind the bind
    /// (`scopes::scan_set`).  Read as a view of the temps, a rebind released nothing it
    /// displaced and the buffer a promoted local is renamed onto was rebuilt over a record
    /// whose hook never ran.  Both passes decide it from the same marks.  A declared parameter
    /// is the caller's and keeps its view; the hidden return buffer a local was renamed onto is
    /// that local.  `LOFT_NO_OWNED_JOIN_BIND=1` keeps every such local a view of the temps.
    pub(super) fn bind_moves_owned_join(&mut self, code: &Value) {
        let Value::Set(v, rhs) = code.unspan() else {
            return;
        };
        let v = *v;
        if v >= self.vars.count()
            || self.vars.is_compiler_generated(v)
            || !matches!(
                self.vars.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            || crate::env_once!(std::env::var_os("LOFT_NO_OWNED_JOIN_BIND").is_some())
        {
            return;
        }
        if self.is_declared_parameter(v) {
            return;
        }
        let tp = self.vars.tp(v).clone();
        let Some(temps) = self.owned_join_temps(rhs).or_else(|| {
            // An `if` with such a join in an arm: the local owns what every arm hands it, unless
            // one of them lends (loft#3291).
            let mut out = Vec::new();
            (self.arm_join_temps(rhs, &mut out)
                && !out.is_empty()
                && tp.depend().iter().all(|d| out.contains(d)))
            .then_some(out)
        }) else {
            return;
        };
        // A local an earlier bind left VIEWING a store it does not own (`x = alt(p) ?? p;
        // x = alt(p) ?? P { … }`) is mixed: the moved store is its owner witness's to release
        // (`@FR-O-Witness`), and its earlier views stay in its deps, so the return promotion
        // never renames it onto the buffer every bind would have to build into.
        let mut kept: Vec<u16> = tp
            .depend()
            .into_iter()
            .filter(|d| !temps.contains(d))
            .collect();
        for d in self
            .earlier_views
            .get(&(self.first_pass, self.context, v))
            .cloned()
            .unwrap_or_default()
        {
            if !kept.contains(&d) {
                kept.push(d);
            }
        }
        self.vars
            .set_type(v, tp.with_deps(&crate::data::Deps::frame(kept)));
        for t in temps {
            self.vars.set_join_moved(t);
        }
    }

    /// Whether `v` is a parameter the program wrote; the hidden return buffer a local was renamed
    /// onto is that local.
    fn is_declared_parameter(&self, v: u16) -> bool {
        if !self.vars.is_argument(v) {
            return false;
        }
        let def = self.data.def(self.context);
        !def.attr_names
            .get(self.vars.name(v))
            .is_some_and(|&a| def.attributes()[a].hidden)
    }

    /// `@FR-B-Copy` / `@FR-H-FreeAll` — a local that has a record of its own and is bound again
    /// to a part of a call's answer, read through its tag (`keep = made(i).h!`), takes a COPY of
    /// that part, as it does of a part that needs no tag: the answer lies in a work-ref the
    /// frame releases (`emit_nullable_slot_read`).  A view of it left the local's own first
    /// record to nobody, and a function that answered the local freed the work-ref's store twice.
    /// Answers the temporary that names the part; a local bound once stays the view it is.
    /// `LOFT_NO_REBOUND_PART_COPY=1` keeps the view.
    fn rebound_to_answer_part(&mut self, code: &Value, first: bool) -> Option<u16> {
        let Value::Set(v, rhs) = code.unspan() else {
            return None;
        };
        let v = *v;
        if first
            || v >= self.vars.count()
            || self.vars.is_compiler_generated(v)
            || self.is_declared_parameter(v)
            || !matches!(
                self.vars.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            || self
                .earlier_views
                .contains_key(&(self.first_pass, self.context, v))
            || crate::env_once!(std::env::var_os("LOFT_NO_REBOUND_PART_COPY").is_some())
        {
            return None;
        }
        let mut lent = Vec::new();
        Self::answer_part_deps(rhs, &mut lent);
        let tp = self.vars.tp(v).clone();
        let held = tp.depend();
        if lent.is_empty() || held.is_empty() || !held.iter().all(|d| lent.contains(d)) {
            return None;
        }
        // No work-ref: those own what they name, and this one views the answer's (`tp` says so).
        let part = self.create_unique("_answer_part", &tp);
        self.vars.defined(part);
        self.vars
            .set_type(v, tp.with_deps(&crate::data::Deps::none()));
        Some(part)
    }

    /// Collects in `out` what a value that ends in a part of a call's answer lends: the
    /// work-ref the answer lies in, and what else the blocks around the read say they view.
    /// Nothing where no such part is read.
    fn answer_part_deps(n: &Value, out: &mut Vec<u16>) {
        match n.unspan() {
            Value::If(_, t, f) => {
                Self::answer_part_deps(t, out);
                Self::answer_part_deps(f, out);
            }
            Value::Block(bl) if bl.name == "nullable_slot_read" => {
                if let Some(Value::Set(owner, _)) = bl.operators.first().map(Value::unspan)
                    && bl.result.depend().contains(owner)
                {
                    out.push(*owner);
                }
            }
            Value::Block(bl) => {
                let before = out.len();
                for op in &bl.operators {
                    match op.unspan() {
                        Value::Set(_, value) => Self::answer_part_deps(value, out),
                        other => Self::answer_part_deps(other, out),
                    }
                }
                if out.len() > before {
                    out.extend(bl.result.depend());
                }
            }
            Value::Insert(ops) => {
                if let Some(tail) = ops.last() {
                    Self::answer_part_deps(tail, out);
                }
            }
            _ => {}
        }
    }

    /// Record the stores this bind left a local viewing that it does not own — an argument, a
    /// user's local, a `??` temp that kept its store, an arm-lift copy — for a later moved bind
    /// of the same local to keep (`bind_moves_owned_join`).  A call's work-ref the local adopted
    /// is its own store, and a moved join's temps were reset behind the bind: neither is kept.
    fn note_earlier_views(&mut self, code: &Value) {
        let Value::Set(v, _) = code.unspan() else {
            return;
        };
        let v = *v;
        if v >= self.vars.count() || self.vars.is_compiler_generated(v) {
            return;
        }
        let views: Vec<u16> = self
            .vars
            .tp(v)
            .depend()
            .into_iter()
            .filter(|&d| {
                d != u16::MAX
                    && d < self.vars.count()
                    && (self.vars.is_argument(d)
                        || !self.vars.is_compiler_generated(d)
                        || self.vars.name(d).starts_with("__lift_")
                        || (self.vars.name(d).starts_with("__ncc_") && !self.vars.is_join_moved(d)))
            })
            .collect();
        if views.is_empty() {
            return;
        }
        let seen = self
            .earlier_views
            .entry((self.first_pass, self.context, v))
            .or_default();
        for d in views {
            if !seen.contains(&d) {
                seen.push(d);
            }
        }
    }

    /// The temps of an owned-join `??` (`bind_moves_owned_join`): the block's own, and those of
    /// a `??` its default arm is (`f() ?? g() ?? P { … }`), whose store the local may hold too.
    /// `None` when any temp's join borrows: the value is then a view of what it borrows.
    fn owned_join_temps(&self, rhs: &Value) -> Option<Vec<u16>> {
        let Value::Block(bl) = rhs.unspan() else {
            return None;
        };
        if bl.name != "ncc" {
            return None;
        }
        let mut out = bl.result.depend();
        if out.is_empty() || !out.iter().all(|&d| self.vars.is_owned_join(d)) {
            return None;
        }
        if let Some(Value::If(_, _, dflt)) = bl.operators.last().map(Value::unspan)
            && let Value::Block(inner) = dflt.unspan()
            && inner.name == "ncc"
        {
            out.extend(self.owned_join_temps(dflt)?);
        }
        Some(out)
    }

    /// Collects in `out` the temps of every owned-join `??` an arm of the `if` `n` ends in
    /// (`owned_join_temps`); `false` when one of those joins borrows.
    fn arm_join_temps(&self, n: &Value, out: &mut Vec<u16>) -> bool {
        match n.unspan() {
            Value::If(_, t, f) => self.arm_join_temps(t, out) && self.arm_join_temps(f, out),
            Value::Block(bl) if bl.name == "ncc" => match self.owned_join_temps(n) {
                Some(temps) => {
                    out.extend(temps);
                    true
                }
                None => false,
            },
            Value::Block(bl) => bl
                .operators
                .last()
                .is_none_or(|tail| self.arm_join_temps(tail, out)),
            Value::Insert(ops) => ops.last().is_none_or(|tail| self.arm_join_temps(tail, out)),
            // Any other tail holds no join of its own; what it lends is in the local's type.
            _ => true,
        }
    }

    pub(crate) fn parse_assign(&mut self, code: &mut Value) -> Type {
        let outer_discharge = self.last_place_discharge;
        let outer_halt = self.last_place_halt.take();
        let at = *self.lexer.peek_pos();
        let outer_discard = self.discard_slot.take();
        let outer_at = std::mem::replace(&mut self.assign_at, (at.line, at.pos));
        let tp = self.parse_assign_inner(code);
        self.assign_at = outer_at;
        let made = self.discard_slot.take();
        self.discard_slot = outer_discard;
        if let Value::Set(v, rhs) = code.unspan_mut()
            && *v < self.vars.count()
        {
            let site = (self.context, *v);
            if self.first_pass {
                *self.record_binds.entry(site).or_insert(0) += 1;
            }
            let rebound = self.record_binds.get(&site).is_some_and(|&n| n > 1);
            let bound = self.vars.tp(*v).clone();
            let taken = self.name_discharged_arms(rhs, &bound, false, rebound);
            // The local views none of the temporaries an arm's name took its record out of.
            if !taken.is_empty() {
                let mut deps = bound.depend();
                deps.retain(|d| !taken.contains(d));
                self.vars
                    .set_type(*v, bound.with_deps(&crate::data::Deps::frame(deps)));
            }
        }
        self.bind_moves_owned_join(code);
        let first = matches!(code.unspan(), Value::Set(v, _)
            if self.first_bind_at.get(&(self.context, *v)) == Some(&(at.line, at.pos)));
        let part = self.rebound_to_answer_part(code, first);
        self.note_earlier_views(code);
        // `@FR-H-Move` — a `??` whose join borrows nothing makes its local an owner only when
        // it is that local's ONLY binding.  A local bound again (`x = mk(3); x = f() ?? d`,
        // `x = f() ?? d; x = mk(5)`, a loop's `x = f(x) ?? d` handing its store to the next
        // pass, `@FR-O-Witness`) releases its other stores through the view it is, so
        // returning it copies as before (loft#2737): every such temp it depends on is cleared.
        if let Value::Set(v, rhs) = code.unspan()
            && *v < self.vars.count()
            && self.first_bind_at.get(&(self.context, *v)) != Some(&(at.line, at.pos))
        {
            let mut joins = self.vars.tp(*v).depend();
            if let Value::Block(bl) = rhs.unspan()
                && bl.name == "ncc"
            {
                joins.extend(bl.result.depend());
            }
            for d in joins {
                if self.vars.is_owned_join(d) {
                    self.vars.set_owned_join(d, false);
                }
            }
        }
        self.last_place_discharge = outer_discharge;
        self.last_place_halt = outer_halt;
        if !self.first_pass
            && let Value::Set(v, _) = code.unspan()
        {
            self.vars.note_bind(*v);
        }
        // `@FR-H-Drop` — `_ = value` is the discard written out (@C201): a fresh value it takes
        // dies at the end of its statement, as `value;` does, not at the end of the function
        // the `_` slot would otherwise be homed in.  The same block the statement discard
        // builds (`Parser::parse_block`): the slot marked as a name the user wrote, so the
        // passes after this one scope it to that block.
        if !self.first_pass
            && let Value::Set(v, rhs) = code.unspan()
            && made == Some(*v)
            && self
                .data
                .type_owns_droppable_anywhere(&self.vars.tp(*v).clone())
            && crate::parser::control::discards_a_fresh_value(rhs, &self.data)
            && !crate::env_once!(std::env::var_os("LOFT_NO_DISCARD_SCOPE").is_some())
        {
            self.vars.mark_user_named(*v);
            *code = v_block(vec![code.clone()], Type::Void, "discard");
        }
        if let Some(part) = part
            && let Value::Set(v, rhs) = code.unspan()
        {
            *code = Value::Insert(vec![
                v_set(part, (**rhs).clone()),
                v_set(*v, Value::Var(part)),
            ]);
        }
        tp
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_assign_inner(&mut self, code: &mut Value) -> Type {
        let mut parent_tp = Type::Null;
        // @PLN87 D-bind-7 — does THIS statement begin with a prefix `&`?  No valid
        // statement does: `&` is only ever a binding RHS (`x = &a`) or a type
        // annotation, both AFTER a name.  Captured before the parse so a nested
        // parse (`&(1+2)` re-enters parse_assign for the inner `1+2`, which begins
        // with `1`) doesn't see the outer `&` — `amp_pending` is a global flag that
        // would otherwise leak into it.  `&&` is its own token, so this never
        // mis-fires on logical-and.  The start position also points the caret below
        // at the `&` (the cursor has drifted to `;`/`}` by detection time).
        let stmt_start_pos = *self.lexer.peek_pos();
        let alias_mark = self.alias_spelled.len();
        let started_with_amp = self.lexer.peek_token("&");
        self.amp_present = None;
        // `@C112` — mark the names in a `( … ) =` LHS as bindings for the whole
        // LHS parse.  Only ever SET here (never cleared): a nested parse_assign
        // inside the list must not un-mark the elements around it.  Restored
        // below, so the RHS — parsed further down — sees the outer state again.
        if self.peek_list_lhs() && !self.peek_tuple_lhs() {
            return self.parse_place_destructure(code);
        }
        let saved_tuple_lhs = self.in_tuple_lhs;
        if self.peek_tuple_lhs() {
            self.in_tuple_lhs = true;
        }
        // @PLN87 B-Ref-AnnotationOnly — a statement may BEGIN with `&` in exactly one
        // shape, `name = &src`, whose `&` is reached through the RHS head opened in
        // `parse_assign_op`.  Open the head here too so a bare `&a;` / block-final
        // `{ &a }` still reaches the D-bind-7 guard below with its own message,
        // instead of being reported here as a sub-expression use.
        self.amp_head = if started_with_amp {
            AmpHead::AssignRhs
        } else {
            AmpHead::No
        };
        // loft#1205 — only a discharge built by THIS left-hand side may be peeled below,
        // so the flag starts clear rather than carrying an earlier statement's answer.
        self.last_place_discharge = false;
        self.last_place_halt = None;
        let vars_before_lhs = self.vars.next_var();
        self.repoint_split_bind();
        let mut f_type = self.parse_operators(&Type::Unknown(0), code, &mut parent_tp, 0);
        // `@C183` — a whole write of a present head-node local writes its field, which can
        // hold absence, not the record in it; the proof it was present ends at the write.
        let head_lhs = if self.lexer.peek_token("=") {
            self.head_cell_unnarrow(code, &mut f_type)
        } else {
            None
        };
        // A left-hand side that CREATED its variable in pass 1 is that variable's first
        // binding — recorded for both passes to read (`first_bind_at`).
        // A `( … ) =` destructure creates each of its names the same way.
        // Read in place, every statement on the first pass: no list of the names is built.
        if self.first_pass {
            let lhs: &[Value] = match code.unspan() {
                Value::Tuple(vs) => vs,
                one @ Value::Var(_) => std::slice::from_ref(one),
                _ => &[],
            };
            for part in lhs {
                if let Value::Var(v) = part.unspan()
                    && *v >= vars_before_lhs
                {
                    self.first_bind_at.insert(
                        (self.context, *v),
                        (stmt_start_pos.line, stmt_start_pos.pos),
                    );
                }
            }
        }
        // `@FR-B-Scope` — a bind after the name's block ended starts a new binding here too;
        // noted now, before the right-hand side's own binds overwrite the note.
        let lhs_after_end = match code.unspan() {
            Value::Var(v) => self.bind_after_end.filter(|(b, _)| b == v).map(|(b, _)| b),
            _ => None,
        };
        let mut lhs_rebound: Option<u16> = None;
        self.amp_head = AmpHead::No;
        self.in_tuple_lhs = saved_tuple_lhs;
        if let (Type::RefVar(_), Value::Var(v_nr)) = (&f_type, &code) {
            self.vars.in_use(*v_nr, true);
        }
        // Type annotation: `v: type = expr`
        // Only attempt outside format-string expressions (where `:` is used for
        // format specifiers like `{c:#}`).  Consume `: type` only when `=`
        // follows, confirming this is an annotated declaration.
        // A capture a closure MUTATES is BOXED (plan-22 02d-iii): the local's type
        // becomes `Reference(__cell_<T>)` and `auto_deref_boxed_scalar` rewrites every
        // occurrence of the name into `OpGet<T>(Var, 0)` — the DECLARATION's own
        // occurrence included.  That shape is the boxed local's place (`towards_set`
        // maps it straight back to `OpSet<T>`), so the annotation is recognised through
        // it as well.  Asking only for a bare `Value::Var` left the `:` unconsumed and
        // reported the well-formed `t: integer = 0` as a missing `;`, on a line whose
        // only fault was that a closure further down assigned `t` (loft#1231).
        let annotated_var = match code {
            Value::Var(v_nr) if self.vars.exists(*v_nr) => Some(*v_nr),
            // C18 step 3 — a head-node local's name reads as its field, the declaration's too.
            _ if self.head_cell_of(code).is_some() => self.head_cell_of(code),
            // A link to a text field or element reads as that field, its declaration's name too
            // (`t: &text = &o.s`, loft#3311).
            _ if self.store_text_link_of(code).is_some() => self.store_text_link_of(code),
            _ => self.extract_boxed_var_from_lhs(code).filter(|&v_nr| {
                self.vars.exists(v_nr)
                    && crate::parser::vectors::boxed_cell_def(self.vars.tp(v_nr), &self.data)
                        .is_some()
            }),
        };
        if let Some(mut v_nr) = annotated_var
            && !self.in_format_expr
            && self.lexer.peek_token(":")
        {
            let lnk = self.lexer.link();
            self.lexer.cont(); // consume ":"
            // @PLN87 #2 — a `&` in the declared type (`b: &T = src`) makes `b` a
            // reference to the addressable `src` — the same as `b = &src`, just with
            // the `&` on the type instead of the value.  Mirror the param parser.
            // @F21 — references &T (parameters + write-back bindings)
            let is_ref = self.lexer.has_token("&");
            // `x: const T` before the type = value-const (`@FR-Const-Value`): a
            // read-only borrow of the value (mutation through `x` is rejected; a
            // rebind is allowed).  Set the flag AFTER the type parse confirms this
            // is a real annotation (`= …` follows), mirroring the param parser.
            let is_value_const = self.has_const();
            let mut got_annotation = false;
            self.type_fact = crate::data::AliasFact::Plain;
            if let Some(tp) = self.parse_type_full(u32::MAX, false)
                && self.lexer.peek_token("=")
            {
                if self.refuse_redeclared_local(v_nr, vars_before_lhs, &stmt_start_pos) {
                    // (Read on as a variable of its own, so the declared type is told no second time.)
                    v_nr = self.rebind_after_block(v_nr, &tp);
                    *code = Value::Var(v_nr);
                }
                self.declare_local_alias(v_nr);
                // @PLN25 E2/E3 — the nullable-element rewrite now happens at the
                // vector-type-resolution chokepoint (definitions.rs `sub_type`
                // `vector` arm), so a `vector<S>` annotation already arrives
                // rewritten; no per-site hook here.
                let tp = if is_ref {
                    // A `&`-linked vector LOCAL is the SHARED `DbRef`, not a stack link:
                    // `pe = &e` gives the variable the plain vector type and aliases
                    // through it, so the annotated spelling gives it the same type rather
                    // than a `RefVar` the bind never builds.  Wrapped, the annotation
                    // described a link that was not there and every read of `pe` derefed a
                    // vector buffer as a stack ref — an interpreter panic.  A
                    // `&vector` PARAMETER keeps its `RefVar`: there the link IS the call
                    // ABI.  Through `base()`: a `&vector<T>?` link is its `&vector<T>` twin
                    // over a nullable slot (D-bind-17), and kept as a `RefVar` it
                    // was the same link-that-was-not-there — a garbage length on the
                    // interpreter, a rustc type error on native (loft#1836).  A KEYED collection
                    // link is the same shared handle (`c = &h`), so its annotated spelling is too.
                    if crate::parser::vectors::is_collection(tp.base()) {
                        tp
                    } else {
                        // D-tup-2 — the SAME admitted-element gate the signature uses;
                        // before it was shared, a `&(text, text)` LOCAL sailed past the
                        // refusal a `&(text, text)` PARAMETER got and reached codegen as
                        // an internal compiler error.
                        self.ref_var_type(tp)
                    }
                } else {
                    tp
                };
                // loft#1700 — a DECLARED bind after the name's block ended, at a type the
                // ended binding refuses, is a new binding like the undeclared one.
                if self.bind_after_end.is_some_and(|(v, _)| v == v_nr)
                    && (is_ref
                        || self.spelled_apart(v_nr, is_ref, &tp)
                        || self.vars.was_loop_var(v_nr)
                        || self.vars.retype_would_be_refused(v_nr, &tp, &self.data)
                        || self.vars.rebind_differs_in_absence(v_nr, &tp)
                        // (A width is part of a written type: a `u8` is no `integer`.)
                        || self.vars.tp(v_nr).source_name(&self.data) != tp.source_name(&self.data)
                        || self.rebind_split_unforced(v_nr, &tp))
                {
                    self.bind_after_end = None;
                    // (A link starts as the first bind of its name does: below, its type is made.)
                    let as_first = if is_ref { &Type::Unknown(0) } else { &tp };
                    v_nr = self.rebind_after_block(v_nr, as_first);
                    lhs_rebound = Some(v_nr);
                    *code = Value::Var(v_nr);
                }
                // `@FR-B-Ref-Lvalue` — pass 1 made a link to a heap PLACE the place's record
                // VIEW (`b: &P = v[1]` IS `b = &v[1]`); the annotation names that record, so
                // the view stands rather than being retyped back to a `RefVar`.
                let place_view = is_ref
                    && matches!((&tp, self.vars.tp(v_nr).base()),
                        (Type::RefVar(inner), Type::Reference(have, _) | Type::Enum(have, true, _))
                            if matches!(inner.base(), Type::Reference(want, _)
                                | Type::Enum(want, true, _) if want == have));
                // loft#2497 — an annotation naming a record declared BELOW is written, not a
                // guess: `out: vector<Memo>` is `vector<Unknown(stub)>` on pass 1, which
                // `change_var_type` reads as unknown and drops, so the local stayed `Unknown`.
                // Pass 1 then never promoted it onto `__retbuf` (the tail had no vector type)
                // and pass 2 did, after the local had minted its own backing store — the
                // two passes disagreed on the frame and the store leaked once per call.  The
                // stub is the type's own name: `resolve_adopted_stubs` makes it the record
                // between the passes, as it does for a parameter's.
                let annotated_stub = self.first_pass
                    && matches!(self.vars.tp(v_nr).base(), Type::Unknown(0))
                    && matches!(tp.base(), Type::Vector(..))
                    && tp.any_node(&mut |t| matches!(t.base(), Type::Unknown(n) if *n != 0));
                let head_cell = self.vars.head_cell(v_nr) != u32::MAX && !self.first_pass;
                if annotated_stub {
                    self.vars.set_type(v_nr, tp.clone());
                } else if head_cell {
                    // C18 step 3 — the local is its head node; the annotation types the field.
                } else if !place_view {
                    self.change_var_type(v_nr, &tp);
                }
                // (I-Join) — an EXPLICIT `: Type` annotation pins the variable's type, so
                // it stays constrained (a wider write is a narrowing error).  An inferred
                // local (no annotation) widens to the join instead (see parse_assign_op).
                if !head_cell {
                    self.vars.set_annotated(v_nr);
                }
                self.declaring_typed = v_nr;
                if is_value_const {
                    self.vars.set_value_const(v_nr);
                    // `@FR-Const-ConstructExempt` — the declaration's own initialising bind
                    // SETS the value; it is not a write the const forbids.  The flag above is
                    // already set (and survives from pass 1), so the guard is told which bind
                    // this is: `x: const integer = 1` was refused as a write to itself.
                    self.declaring_const = v_nr;
                }
                // `@FR-L-CapWrite` — a record's cell keeps the slot's own spelling of `S?`: the
                // annotation names what the author sees, and a literal written into the slot
                // has to give it its tag (`@FR-L-Null-Which`).
                f_type = crate::parser::vectors::boxed_cell_def(self.vars.tp(v_nr), &self.data)
                    .and_then(|c| self.data.def(c).attributes().first())
                    .map(|value| value.typedef.clone())
                    .filter(|value| self.data.is_nullable_wrapper(value))
                    .unwrap_or(tp);
                got_annotation = true;
                // @PLN87 #2 — `b: &T = src` IS `b = &src`: flag the reference bind so
                // the scalar-reference lowering (the `amp_pending` path in
                // `parse_assign_op`) fires.  A later non-annotated `b = x` carries no
                // flag, so it correctly writes THROUGH the reference instead.
                if is_ref {
                    self.amp_pending = true;
                }
            }
            if !got_annotation {
                self.lexer.revert(lnk);
            }
        }
        // T1.2: LHS tuple destructuring — (a, b) = expr
        // P194: tuple-typed field reassignment — `p.v = (...)` where
        // v is a tuple-typed field.  `get_val::Type::Tuple` returns
        // `Value::Tuple([reads])` for a tuple field read; the reads
        // are `OpGet*(host_ref, base_pos + element_offset[i])`.  When
        // the LHS shape is "tuple of reads (not all Var)" AND f_type
        // is `Type::Tuple`, route to `emit_tuple_set_ops` instead of
        // the destructuring branch.
        if let Value::Tuple(vars) = code.unspan()
            && self.lexer.has_token("=")
        {
            if let Type::Tuple(elems) = &f_type
                && !vars.is_empty()
                && !vars.iter().all(|v| matches!(v, Value::Var(_)))
                && let Some((host_ref, first_pos)) = leaf_tuple_lhs(&vars[0])
            {
                self.judge_written_place(&vars[0], "=");
                if !self.first_pass {
                    self.refuse_looked_up_key_write(&vars[0]);
                }
                let elems_vec = elems.clone();
                let host_field_pos =
                    (first_pos as u16).saturating_sub(self.first_leaf_offset(&elems_vec));
                let rhs_pos = *self.lexer.pos();
                let mut rhs = Value::Null;
                let rhs_type = self.expression(&mut rhs);
                // The store meets the field's type like every other store does (`@FR-C-Tuple`
                // over `@FR-C-Num`, and the width rules): the value was written member by
                // member with no conversion and no check, so `w.p = (3, 4)` into a
                // `(float, integer)` field stored the integer's BITS, `(300, 4)` into a
                // `(u8, integer)` one kept 44, and a `text` member was written as a float.
                // A KEYED member given a vector is not a conversion: `emit_tuple_set_ops` fills
                // it by key (loft#1675), so that member is checked at its own type here.
                let want = match rhs_type.base() {
                    Type::Tuple(src) if src.len() == elems_vec.len() => Type::Tuple(
                        elems_vec
                            .iter()
                            .zip(src.iter())
                            .map(|(d, s)| {
                                if crate::parser::vectors::is_keyed(d)
                                    && matches!(s.base(), Type::Vector(_, _))
                                {
                                    s.clone()
                                } else {
                                    d.clone()
                                }
                            })
                            .collect(),
                    ),
                    _ => f_type.clone(),
                };
                if !rhs_type.is_unknown() && !self.convert(&mut rhs, &rhs_type, &want) {
                    self.validate_convert("assignment", &rhs_type, &want, &rhs_pos);
                }
                let name = self.tuple_write_name(&rhs, "tuple_field_set_via_assign");
                let ops = self.tuple_place_write(&host_ref, host_field_pos, &elems_vec, rhs);
                *code = crate::data::v_block(ops, Type::Void, name);
                // P17-R1 stage 1 — the first write of a tuple a closure writes makes its cell.
                *code = self.maybe_prepend_cell_alloc(code.clone(), &host_ref);
                return Type::Void;
            }
            let var_nrs: Vec<u16> = vars
                .iter()
                .filter_map(|v| {
                    if let Value::Var(nr) = v {
                        Some(*nr)
                    } else {
                        None
                    }
                })
                .collect();
            if var_nrs.len() != vars.len() {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Tuple destructuring requires plain variable names"
                );
            }
            // `@FR-F-ParamNoAssign` — a member that names a parameter is a target of `=` too.
            for nr in &var_nrs {
                self.judge_written_place(&Value::Var(*nr), "=");
                self.refuse_binder_assign(&Value::Var(*nr), &stmt_start_pos, alias_mark);
                if !self.first_pass
                    && crate::vp_census::on()
                    && let Some(binder) = self.vp_binder(*nr)
                    && binder != "linkparam"
                {
                    let tp = self.vars.tp(*nr).source_name(&self.data);
                    self.vp_report_at(&format!("assign:{binder}:set"), *nr, &stmt_start_pos, &tp);
                }
            }
            let mut rhs = Value::Null;
            let destr_rhs_pos = *self.lexer.pos();
            // `@FR-B-Scope` — the names this destructure binds first hold nothing yet.
            let starts: Vec<(u32, u16, bool)> = var_nrs
                .iter()
                .filter(|v| {
                    self.first_bind_at.get(&(self.context, **v))
                        == Some(&(stmt_start_pos.line, stmt_start_pos.pos))
                })
                .map(|v| (self.context, *v, false))
                .collect();
            let outer_starts = self.binding_starts.len();
            self.binding_starts.extend(starts);
            let mut rhs_type = self.expression(&mut rhs);
            self.binding_starts.truncate(outer_starts);
            let rhs_fact = std::mem::take(&mut self.operand_fact);
            self.bind_unpacked(&rhs_fact, &var_nrs); // @PLN187
            // `@FR-T-Destr` / `@FR-T-Ref` / `@FR-B-Ref-Uniform` — a `&(…)` binding denotes the
            // bound tuple itself, so `(a, b) = p` unpacks it exactly as `a = p.0; b = p.1` does.  The
            // shape test below asks the type for `Type::Tuple`, which answers NO for a `&`
            // spelling whichever representation `(T-Ref-Rep)` gave the binding, so the
            // destructure was refused with *"Cannot destructure a non-tuple value"* — a
            // message about a value that IS a tuple — and left every name undefined, one
            // further error each.  `ref_tuple_subject` is the one home for reading such a
            // binding AS a tuple; the tuple pattern is its other caller.
            if let Some((reads, elems)) = self.ref_tuple_subject(&rhs, &rhs_type) {
                rhs = reads;
                rhs_type = Type::Tuple(elems);
            }
            // A7.1: accept both `Type::Tuple([…])` and the synthetic
            // `Reference(__tuple<…>)` shape that A7.1's parse_function
            // gate widen produces for tuple returns wider than 8B.
            // For the synthetic-struct shape, element reads go through
            // `get_val` with the struct's per-attribute offset — same
            // path P189b's `.0` / `.1` element access takes (mirrors
            // the for-loop destructure in collections.rs:1289-1304).
            let (rhs_elems_opt, ref_def_nr): (Option<Vec<Type>>, u32) = match &rhs_type {
                Type::Tuple(elems) => (Some(elems.clone()), u32::MAX),
                Type::Reference(d_nr, _) if self.data.def(*d_nr).name().starts_with("__tuple<") => {
                    let elems: Vec<Type> = self
                        .data
                        .def(*d_nr)
                        .attributes
                        .iter()
                        .map(|a| a.typedef.clone())
                        .collect();
                    (Some(elems), *d_nr)
                }
                _ => (None, u32::MAX),
            };
            if let Some(mut rhs_elems) = rhs_elems_opt {
                if rhs_elems.len() != var_nrs.len() {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Tuple arity mismatch: left has {} names, right has {} elements",
                        var_nrs.len(),
                        rhs_elems.len()
                    );
                }
                // @C64 @C65 — a destructured tuple member binds exactly as its own type binds.
                // `@FR-B-Copy` / `@FR-B-View-Base` — a COLLECTION member read off an OWNED
                // tuple local COPIES (`a = t.0` is `af = bx.v`, one level off an owned base), a
                // struct member VIEWS (`@FR-B-View`), and off a BORROWED base — a parameter, a
                // linked local — every member views.  Decided on the source before the temp
                // takes its place: the temp is never an argument.
                // An element of a `vector<(…)>` read off an owned local is the same owned
                // base one level down: `(a, b) = x[0]` copies as `t = x[0]; b = t.1` does;
                // off a parameter's vector it views, as every member off a
                // borrowed base does.
                let owned_base = matches!(rhs.unspan(), Value::Var(s)
                    if !self.vars.is_argument(*s) && matches!(self.vars.tp(*s), Type::Tuple(_)))
                    || Self::stored_tuple_dest(&rhs).is_some_and(|d| {
                        d.is_place_read(&self.data)
                            && d.base_var()
                                .is_some_and(|r| r < self.vars.count() && !self.vars.is_argument(r))
                    });
                // A member that is itself a tuple has no view to take: its words would name the
                // stores of the tuple it is read off, a parameter's too (loft#3129).
                let named = match rhs.unspan() {
                    Value::Var(s) => Some(*s),
                    _ => None,
                };
                let named_tuple = owned_base
                    || named.is_some_and(|s| matches!(self.vars.tp(s).base(), Type::Tuple(_)))
                    || Self::stored_tuple_dest(&rhs).is_some_and(|d| d.is_place_read(&self.data));
                // Read off a field (`(m, z) = h.p`) it is the tuple of that member's reads.
                if let Value::Tuple(items) = rhs.unspan_mut() {
                    for (item, tp) in items.iter_mut().zip(rhs_elems.iter_mut()) {
                        if matches!(tp.base(), Type::Tuple(_))
                            && let Some(owned) = self.tuple_member_owned_copy(item, tp)
                        {
                            *tp = owned;
                        }
                    }
                    rhs_type = Type::Tuple(rhs_elems.clone());
                }
                // What a branch, a block, a `!` or a `??` answers is copied once it has answered.
                if self.tuple_choice_answers_place(&rhs)
                    && let Some(owned) = self.tuple_member_bound_copy(&mut rhs, &rhs_type.clone())
                {
                    if let Type::Tuple(owned) = owned.base() {
                        rhs_elems.clone_from(owned);
                    }
                    rhs_type = owned;
                }
                if !self.first_pass {
                    for (i, e) in rhs_elems.iter_mut().enumerate() {
                        *e = Self::nested_member_type(&rhs, i, e);
                    }
                }
                if !self.first_pass && self.own_unnamed_members(&mut rhs, &mut rhs_elems) {
                    rhs_type = Type::Tuple(rhs_elems.clone());
                }
                // T1.4: create a temp variable for the RHS tuple, then read elements.
                let tmp_tp = rhs_type.clone();
                let tmp = self.vars.work_refs(&tmp_tp, &mut self.lexer);
                if !self.first_pass {
                    self.change_var_type(tmp, &tmp_tp);
                }
                let constants: Vec<Option<Value>> = (0..rhs_elems.len())
                    .map(|i| self.destructure_constant_member(&rhs, i))
                    .collect();
                let mut steps = vec![Value::Set(tmp, Box::new(rhs))];
                for (i, &v_nr) in var_nrs.iter().enumerate() {
                    // The arity mismatch above is already an Error, but it only
                    // REPORTED — lowering carried on and indexed the tuple with an
                    // LHS position it does not have (loft#959).  A scalar tuple got
                    // away with it: `ref_def_nr == u32::MAX` takes the `TupleGet`
                    // branch, which indexes nothing.  Widen the tuple past 8B — one
                    // `vector<T>` element is enough — and it becomes the synthetic
                    // `__tuple<…>` struct, where both `rhs_elems[i]` and `offs[i]`
                    // are real indexes: `(a, b, d, e, f) = <4-tuple>` then panicked
                    // with "the len is 4 but the index is 4" and the user got an ICE
                    // instead of the two errors the scalar form prints.
                    //
                    // Stop at the shorter side.  In a well-formed destructuring the
                    // two lengths are equal and this never fires; in a broken one the
                    // compile is already failing, so a partial lowering is never run.
                    if i >= rhs_elems.len() {
                        break;
                    }
                    // @FR-N-Decl / @FR-N-Store — a DECLARED name in the pattern keeps its
                    // type, and a member that may be null is asked through the store face on
                    // the member's read, exactly as the assignment seam asks for a plain
                    // local (`parse_assign_op_inner`): a WARNING at full width, an ERROR at a
                    // narrow one.  The retype below sees the peeled type, so it never refuses
                    // what the rule only warns about; an inferred name widens to the join.
                    // `@FR-L-Null-Which` — a tagged `__nullable<S>` member is read through the tag
                    // into the local, as the plain bind in `parse_assign_op_inner` does: the
                    // local's spelling is the pointer.
                    let tagged_member = self.tagged_pointer_type(&rhs_elems[i]);
                    let elem_tp = match &tagged_member {
                        Some((_, pointer)) => pointer.clone(),
                        None => rhs_elems[i].clone(),
                    };
                    let declared_nullable_member = self.vars.exists(v_nr)
                        && self.author_declared(v_nr)
                        && matches!(elem_tp, Type::Optional(_))
                        && !matches!(self.vars.tp(v_nr), Type::Optional(_) | Type::RefVar(_))
                        && !self.vars.tp(v_nr).is_unknown()
                        && self.vars.tp(v_nr).is_equal(elem_tp.base());
                    // @FR-N-Decl / @FR-I-Narrow — a DECLARED scalar name keeps its declared
                    // type, and the member is a STORE into it, exactly as `a = v` is: the
                    // conversion, the narrowing refusal and the range check all come from the
                    // store face.  Retyped to the member instead, `a: u8; (a, b) = (n, 1)` held
                    // 300, an `i32?` held 5000000000, and `a: float` refused the integer `a = 3`
                    // widens.  `is_equal` is width-blind, which is why the nullable test above
                    // never asked a narrow declaration.
                    let declared_scalar = self.vars.exists(v_nr)
                        && self.author_declared(v_nr)
                        && !self.vars.tp(v_nr).is_unknown()
                        && crate::data::is_scalar(self.vars.tp(v_nr))
                        && crate::data::is_scalar(&elem_tp);
                    let member_tp = if declared_scalar {
                        self.vars.tp(v_nr).clone()
                    } else if declared_nullable_member {
                        elem_tp.base().clone()
                    } else {
                        elem_tp.clone()
                    };
                    let member_what = if declared_nullable_member || declared_scalar {
                        format!(
                            "{} `{}`",
                            if self.vars.is_argument(v_nr) {
                                "the parameter"
                            } else {
                                "the local"
                            },
                            self.vars.name(v_nr)
                        )
                    } else {
                        String::new()
                    };
                    if self.vars.exists(v_nr) {
                        self.vars.defined(v_nr);
                        self.change_var_type(v_nr, &member_tp);
                    }
                    let step = if ref_def_nr == u32::MAX {
                        let mut read = match &constants[i] {
                            Some(c) if declared_scalar => c.clone(),
                            _ => Value::TupleGet(tmp, i as u16),
                        };
                        if let Some((syn, _)) = tagged_member {
                            read = self.emit_nullable_slot_read(syn, read, &rhs_elems[i]);
                        }
                        if (declared_nullable_member || declared_scalar)
                            && !self.convert_store(
                                &mut read,
                                &elem_tp,
                                &member_tp,
                                &member_what,
                                None,
                            )
                        {
                            self.validate_convert(
                                "assignment",
                                &elem_tp,
                                &member_tp,
                                &destr_rhs_pos,
                            );
                        }
                        if let Some(bind) = self.keyed_member_bind(v_nr, &read, &rhs_elems[i]) {
                            bind
                        } else {
                            let member = rhs_elems[i].base();
                            if (owned_base && Self::is_collection_type(member)
                                || named_tuple && matches!(rhs_elems[i].base(), Type::Tuple(_)))
                                && let Some(owned) =
                                    self.tuple_member_owned_copy(&mut read, &rhs_elems[i])
                                && self.vars.exists(v_nr)
                            {
                                self.change_var_type(v_nr, &owned);
                            }
                            Value::Set(v_nr, Box::new(read))
                        }
                    } else {
                        let elem_offset = if let Some(offs) =
                            crate::data::stored_tuple_offsets_for_def(
                                &self.data,
                                &self.database,
                                ref_def_nr,
                                rhs_elems.len(),
                            ) {
                            u32::from(offs[i])
                        } else {
                            crate::data::element_stack_offsets(&rhs_elems)[i] as u32
                        };
                        // When destructuring a synthetic `__tuple<...>` struct (the
                        // wider-than-8B tuple-return shape), reading an element gives
                        // a VIEW into the tmp's storage: `OpGetField(tmp, offset, ...)`
                        // answers a DbRef sharing tmp's store_nr and rec.  That view
                        // must not become the binding, because tmp belongs to the CALL
                        // SITE, not to the binding — see `materialize_tuple_element`.
                        let base = Value::Var(tmp);
                        let mut view = match self.out_of_line_tuple_member(
                            ref_def_nr,
                            i,
                            &rhs_elems[i],
                            elem_offset,
                            &base,
                        ) {
                            Some(read) => read,
                            None => self.get_val(&rhs_elems[i], false, elem_offset, base, u32::MAX),
                        };
                        if let Some((syn, _)) = tagged_member {
                            view = self.emit_nullable_slot_read(syn, view, &rhs_elems[i]);
                        }
                        if (declared_nullable_member || declared_scalar)
                            && !self.convert_store(
                                &mut view,
                                &elem_tp,
                                &member_tp,
                                &member_what,
                                None,
                            )
                        {
                            self.validate_convert(
                                "assignment",
                                &elem_tp,
                                &member_tp,
                                &destr_rhs_pos,
                            );
                        }
                        match self.keyed_member_bind(v_nr, &view, &elem_tp) {
                            Some(bind) => bind,
                            None => self.materialize_tuple_element(v_nr, tmp, &elem_tp, view),
                        }
                    };
                    steps.push(step);
                }
                *code = Value::Insert(steps);
            } else if !self.first_pass {
                // A NULLABLE tuple is a tuple, and saying it is not sends the author looking at
                // the wrong half of their program: `(a, b) = v[i]` is `(N-Index)`'s `τ?`, which
                // has no representation to destructure (`formal/types-history.md` D-Opt-NoNull),
                // and the cure is the same discharge the member read names.
                if let Some(elems) = self.nullable_tuple_elems(&rhs_type) {
                    let spelled = rhs_type.source_name(&self.data);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "cannot destructure `{spelled}` — the tuple may be absent, and an \
                         absent tuple has no members; discharge it first (`(a, b) = t?`, or \
                         `(a, b) = t ?? (…)`)"
                    );
                    // Bind the targets to the member types anyway, so the refusal is the ONLY
                    // report: left undefined, every later use of a destructured name came back
                    // as "Unknown variable", burying the reason under one error per name.
                    for (v_nr, tp) in var_nrs.iter().zip(elems) {
                        self.vars.set_type(*v_nr, tp);
                        self.vars.defined(*v_nr);
                    }
                } else {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot destructure a non-tuple value"
                    );
                }
            }
            return Type::Void;
        }
        // T1.4-fix-a + P248 — tuple element assignment `t.<chain> = expr`,
        // including nested `t.0.1 = expr`.
        //
        // Plan-07 phase 1: unspan() so the wrap on `.` (step 1.12) does
        // not hide the TupleGet shape.  For depth ≥ 2 the parser
        // materialised the read as `Block[Set(w0, TupleGet(t, 0)),
        // TupleGet(w0, 1)]` (operators.rs case 3 — temporary tuple
        // work var).  Without P248's recursive extractor that Block
        // landed at the assignment dispatcher, didn't match the
        // single-level TupleGet arm, and fell through to the
        // "Not implemented operation = for type integer" diagnostic.
        if let Some(lhs) = extract_nested_tuple_lhs(code)
            && self.lexer.has_token("=")
        {
            if lhs.chain.is_empty() {
                self.refuse_referenced_member_write(lhs.root, lhs.leaf_idx);
                // `@FR-I-Replace` — a member put replaces the value a walk may read.
                let member = Value::TupleGet(lhs.root, lhs.leaf_idx);
                self.record_replace_write(&member, "=", &Type::Void);
            }
            let mut rhs = Value::Null;
            // The member-ASSIGNMENT position.  The declared type of the member being
            // written is an inference context exactly as the tuple LITERAL's member is, so
            // `t.0 = |x| { x + 1 }` should read like `t = (|x| { x + 1 }, 1)` — before this
            // it was the only fn-ref spelling of the statement that did not work, refused
            // with "Cannot infer type for lambda parameter" while the long form beside it
            // compiled.  The container is the root's tuple for `t.0 = …` and the deepest
            // work var's for a chained `t.0.1 = …`, which is the same walk
            // `build_nested_tuple_assign` writes through.
            //
            // Touch the `⇐` channel ONLY where the destination really does name a `fn(…)`
            // member — the scoping matters, because an
            // expression that merely passes through here INHERITS the ambient expectation
            // and clearing it unconditionally silently retypes one.
            let container = match lhs.chain.last() {
                Some((w, _)) => self.vars.tp(*w).clone(),
                None => self.vars.tp(lhs.root).clone(),
            };
            let member_tp = match container.base() {
                Type::Tuple(ms) => ms.get(lhs.leaf_idx as usize).cloned(),
                _ => None,
            };
            let mut member_for_null = member_tp.clone();
            // `@FR-T-Chk` — so does a collection member name what a `[…]` written to it builds.
            let seeding = member_tp.as_ref().is_some_and(|m| {
                Self::seeds_lambda_hint(m)
                    || (crate::parser::vectors::is_keyed(m) || matches!(m.base(), Type::Vector(..)))
                        && self.lexer.peek_token("[")
                    || matches!(m.base(), Type::Tuple(_)) && self.lexer.peek_token("(")
            });
            let saved_expected = if seeding {
                let m = member_tp
                    .expect("seeding implies a member type")
                    .base()
                    .clone();
                Some(std::mem::replace(&mut self.expected, m))
            } else {
                None
            };
            let rhs_at = *self.lexer.peek_pos();
            // `@FR-E-Asgn` — a value the statement can leave is made ahead of the write.
            let first = member_for_null
                .clone()
                .and_then(|m| self.value_ahead("=", &m, true, &rhs_at));
            let mut value_bind = None;
            let mut rhs_tp = if let Some((name, bind, tp)) = first {
                value_bind = Some(bind);
                rhs = Value::Var(name);
                tp
            } else {
                let place = if lhs.chain.is_empty() {
                    Value::TupleGet(lhs.root, lhs.leaf_idx)
                } else {
                    Value::Null
                };
                self.open_assign(&place, "=");
                let tp = self.expression(&mut rhs);
                self.close_assign(&rhs, "=", &rhs_at);
                tp
            };
            if let Some(prev) = saved_expected {
                self.expected = prev;
            }
            // The record a call answers a tuple in is the tuple a written one is (`t.0 = pair(6)`),
            // as it is where a literal takes it (`@FR-T-Record`).
            if member_for_null
                .as_ref()
                .is_some_and(|m| matches!(m.base(), Type::Tuple(_)))
                && let Some(written) = self.record_as_tuple(&mut rhs, &rhs_tp)
            {
                rhs_tp = written;
            }
            if let Some(wide) = member_for_null
                .as_ref()
                .and_then(|m| self.member_widened_by(m, &rhs_tp))
            {
                self.widen_written_member(&lhs, &wide);
                member_for_null = Some(wide);
            }
            // loft#1282 — `t.1 = null` has to become the ELEMENT TYPE's null sentinel, the
            // same `OpConv<T>FromNull()` a struct field write emits.  Left as a bare
            // `Value::Null`, the value generator pushed NOTHING and the `OpPut<T>` below it
            // popped whatever sat beneath on the eval stack: `b: (integer, integer?)` read
            // back an address-shaped number, a `text?` element came back holding part of the
            // format template, and neighbouring shapes reached `Incorrect var` / `var_pos
            // underflow` / `attempt to subtract with overflow` in codegen.  Corruption, not a
            // wrong answer.
            //
            // Unconditional, exactly as the struct-field path is: whether the member is
            // DECLARED nullable is a separate question that `(N-Store)` already answers with
            // its own warning, and storing the sentinel is right either way.
            if let Some(member) = member_for_null.as_ref() {
                // `(N-Store)` covers the direct store, the field, the
                // call-argument site and the branch join, and a TUPLE ELEMENT reached none of
                // them: this branch returns before the general assign path that asks.  So
                // `s.i = null` on a non-null field warned while `c.1 = null` on a non-null
                // element said nothing, for the same store into the same kind of slot.
                self.n_store_violation(&rhs_tp, member, "the tuple element", Some(&rhs_at));
                // loft#1282 — and the null itself becomes the ELEMENT TYPE's sentinel.  The
                // warning above is about whether the slot SHOULD hold null; this is what
                // makes it hold null rather than whatever the eval stack had.
                if matches!(rhs_tp, Type::Null) && !matches!(member.base(), Type::Null) {
                    self.convert(&mut rhs, &Type::Null, member);
                }
                // `@FR-T-Sub` — any other value meets the member's type as a store into a local
                // or a field does: converted where it converts, refused where it does not.
                // An integer of another width is equal to the member's type and is asked below,
                // once: a second look refused the fallback of `t.0 = n ?? 0`.  So is the `?` of a
                // value that may be absent, which the check above reported at the value.
                else if !rhs_tp.is_unknown() && !member.is_unknown() {
                    let have = match &rhs_tp {
                        Type::Optional(inner) if !member.is_optional() => inner.as_ref().clone(),
                        _ => rhs_tp.clone(),
                    };
                    if !have.is_equal(member)
                        && !self.convert_store(
                            &mut rhs,
                            &have,
                            member,
                            "the tuple element",
                            Some(&rhs_at),
                        )
                    {
                        self.validate_convert("assignment", &have, member, &rhs_at);
                    }
                    self.implicit_checked_narrow(&mut rhs, &rhs_tp, member);
                }
            }
            // `@FR-F-ParamTuple` — a by-value tuple PARAMETER carrying text is promoted to an owned
            // shadow local the first time an element is written, which is the same move a
            // plain `text` argument already makes (`__tp_<name>`, seeded at function entry).
            //
            // A tuple ARGUMENT is passed BORROWED — `--native` lowers it with `&str`
            // elements — and
            // nothing gave the callee an owned element when it wrote to one.  A literal
            // write tried to store a `String` into that `&str` slot and a variable
            // write was refused by borrowck for the same reason, while `--interpret` gave
            // the copy semantics the reference promises.  Reading was fine, the integer
            // element was fine, and a tuple LOCAL was fine: the write to a text element
            // THROUGH the parameter is the whole of it.
            //
            // The promotion is what makes the two backends agree, and it agrees with the
            // documented meaning rather than papering over it: `(F-ParamScalar)` gives a
            // value parameter its own copy, so writing the callee's copy is exactly right
            // and the caller's tuple is untouched either way.
            let mut lhs = lhs;
            // A by-value tuple is the callee's own copy; one behind a link is the caller's.
            self.judge_written_place(&Value::Var(lhs.root), "=");
            if let Some(shadow) = self.promote_written_tuple_param(lhs.root) {
                lhs.root = shadow;
            }
            // A heap value written into a member is COPIED in: the tuple literal
            // copies a member (`@FR-T-Cons`) and a struct field write copies its value, and
            // `layout.md (L-Tuple)` makes the member a field.  The write stored the source's
            // handle instead, so `w.1 = s; s.n = 1` answered `1` through `w.1`, on both
            // backends.  A parameter is copied too: its alias is a literal's, not a write's
            // (loft#2975).
            // `@FR-O-Detach` — a member write whose value reads the tuple it writes
            // (`t.0 = [for q in t.0 { q + 1 }]`) reads a snapshot taken first, for the reason a
            // literal rebinding its own tuple does (loft#2261).
            let outer_snapshot = self.tuple_self_snapshot.take();
            self.snapshot_tuple_self_read(lhs.root, &mut rhs);
            let member_snapshot = std::mem::replace(&mut self.tuple_self_snapshot, outer_snapshot);
            if let Some(member) = member_for_null.as_ref() {
                self.tuple_member_write_copy(&mut rhs, member);
            }
            // A tuple MEMBER is a slot, so it owes the same two checks every
            // other narrow slot does, and this branch returns before the general assign path
            // that applies them.  Without them `t: (u8, u8); t.0 = 300` stored `300`, and
            // copying that tuple into a `vector<(u8, u8)>` read `44` — the low byte — with
            // nothing said at either step.  Same shape as the tuple element reaching in here for
            // `(N-Store)`, which is why the refusal now lives in one method rather than being
            // copied a third time.
            if let Some(member) = member_for_null.as_ref() {
                let discharged = self.narrow_store_checks(&mut rhs, member, &rhs_tp);
                if !discharged && !self.first_pass {
                    // The parent is the TUPLE, which is never nullable `(N-Tuple)`, so the
                    // member's own nullability is the whole answer.
                    let holds_null = matches!(member, Type::Optional(_));
                    self.guard_declared_range(&mut rhs, member, &rhs_tp, holds_null);
                }
            }
            // A text member's copy is filled AHEAD of the write and the write reads its work
            // text by name: as the written value the copy block moved the work text out, which
            // native refused the second time a loop came round.  The literal reads the
            // work text the same way through its element conversion.
            let mut fill = None;
            if let Value::Block(bl) = rhs.unspan()
                && bl.name == "tuple_member_copy"
                && matches!(bl.result.base(), Type::Text(_))
                && let [pre, Value::Var(w)] = bl.operators.as_slice()
            {
                fill = Some(pre.clone());
                rhs = Value::Var(*w);
            }
            // `@FR-H-Free` — a member that is a view of its owner's record (a branch bound to a
            // local first) releases nothing, so what a call writes there gets an owner too.
            let owned_apart = member_for_null
                .as_ref()
                // @FR-O-Proxy asks free — the member names the local that releases it.
                .is_some_and(|m| !m.depend().is_empty());
            self.hold_unowned_members(&mut rhs, &rhs_tp, owned_apart || !lhs.chain.is_empty());
            self.member_names_its_list(&lhs, &rhs, &rhs_tp);
            let write = build_nested_tuple_assign(code, &lhs, rhs);
            let mut ops: Vec<Value> = value_bind.into_iter().collect();
            ops.extend(member_snapshot);
            ops.extend(fill);
            *code = if ops.is_empty() {
                write
            } else {
                ops.push(write);
                Value::Insert(ops)
            };
            return Type::Void;
        }
        // T1.11b: compound assignment on a tuple LHS is not supported.
        // (a, b) = expr is handled above; (a, b) += expr has no defined semantics.
        // Return early in both passes to prevent downstream "No matching operator" errors.
        // Consume the operator and RHS so the parser state stays clean after the early exit.
        if matches!(code, Value::Tuple(_))
            && ["+=", "-=", "*=", "%=", "/="]
                .iter()
                .any(|op| self.lexer.peek_token(op))
        {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "compound assignment is not supported for tuple destructuring — use (a, b) = expr instead"
                );
            }
            for op in ["+=", "-=", "*=", "%=", "/="] {
                if self.lexer.has_token(op) {
                    break;
                }
            }
            let mut discard = Value::Null;
            self.expression(&mut discard);
            return Type::Void;
        }
        if self.refuse_scalar_constant_write(&stmt_start_pos, code) {
            return Type::Void;
        }
        let mut to = code.clone();
        for op in ["=", "+=", "-=", "*=", "%=", "/="] {
            if matches!(op, "/=" | "%=") && self.lexer.peek_token(op) {
                let sign = *self.lexer.peek_pos();
                self.divided_place = self
                    .lexer
                    .text_between(&stmt_start_pos, &sign)
                    .unwrap_or_default();
            }
            if self.lexer.has_token(op) {
                // The `@FR-F-ParamTuple` promotion for the routes past the member-assignment branch above:
                // a compound write to a parameter tuple's member (`t.0 += "!"`) writes it too.
                // The second pass reads `t` as the shadow, so the answer is not needed here.
                if let Value::TupleGet(root, _) = to.unspan() {
                    let _ = self.promote_written_tuple_param(*root);
                }
                // @PLN167 C1 — `t = &…` BINDS the link: its target is the variable itself,
                // not the text field every other mention of a store-kind link is spelled as.  So
                // does its declaration, `t: &text = o.s` (`@FR-B-Ref-Alias`).
                if op == "="
                    && (self.amp_pending || self.lexer.peek_token("&"))
                    && let Some(link) = self.store_text_link_of(&to)
                {
                    to = Value::Var(link);
                    *code = Value::Var(link);
                    f_type = self.vars.tp(link).clone();
                }
                // loft#1840 — the program's own append into a collection or a text, recorded
                // on the local it lands in (a scalar's `+=` rewrites the whole value instead): every lowering below emits ops a copy's own fill emits too,
                // so the `lost-write` lint reads this mark rather than the ops.
                if op == "+="
                    && (Self::is_collection_type(&f_type) || matches!(f_type.base(), Type::Text(_)))
                    && let Some(root) = lhs_root_var(&to)
                    && root < self.vars.count()
                {
                    self.vars.mark_user_appended(root);
                }
                // An EXPLICIT `??` coalesce is not a place.  `(E-Asgn-Discharge)`
                // (@FR-E-Asgn-Discharge) says so in as many words: *"an explicit `(a ?? d)`
                // names two values and no place; it takes no assignment at all"*, and
                // `(N-Default)` says why — on the absent path the coalesce answers a FRESHLY
                // CONSTRUCTED default, so a write through it lands somewhere nothing can read
                // back.  The rule was written and the site was missing, so the statement fell
                // through to the machinery below and produced four different wrong answers,
                // all on both backends: a present vector field was appended to ITSELF and its
                // keyed sibling never re-indexed (`vec=4 hash=1` where the group holds two),
                // a null one lost the write in silence, a `text` target reached codegen
                // through a minted work variable and raised an ICE, and a scalar was turned
                // away by arithmetic dispatch — *"Not implemented operation + for type
                // integer"* — a message about the operator when the target is what is wrong.
                //
                // Refused HERE, at the one point every assignment form still shares a target,
                // because each per-type path below answers its own way and `assign_var_nr`
                // mints the text work variable that turns the `text` face into an ICE.  The
                // postfix `x?` is the OTHER branch of this gate and is a place: it names one
                // slot and says what to READ when that slot is null, so it peels below.
                // Consume the right-hand side so the statement is finished before returning,
                // matching the tuple-compound refusal above.
                if !self.last_place_discharge
                    && Self::place_reads_through_discharge(&to, &self.data)
                {
                    if !self.first_pass {
                        diagnostic_at!(
                            self.lexer,
                            &stmt_start_pos,
                            Level::Error,
                            "the left side of this assignment is a `??` coalesce, which names \
                             two values and no place — on the null path it answers a fresh \
                             default, so there is nothing to write through. Name the place \
                             itself (`x {op} …`), with `?` if the read needs discharging \
                             (`x? {op} …`)"
                        );
                    }
                    let mut discard = Value::Null;
                    self.expression(&mut discard);
                    return Type::Void;
                }
                // Mark the variable as defined only once we have confirmed the `=` token
                // is actually present. Doing this before the token check caused any bare
                // `Value::Var` (e.g. `{cd}` inside a format string) to be marked defined
                // prematurely, hiding the "use before assignment" diagnostic.
                if op == "="
                    && let Value::Var(v_nr) = code
                    && !self.first_pass
                    && self.vars.exists(*v_nr)
                {
                    self.vars.defined(*v_nr);
                }
                self.judge_written_place(code, op);
                // loft#1205 — `P? op= e` / `P? = e`.  A `?` discharges a READ: on an
                // assignment place it says what to read when `P` is null, it does not make
                // the discharge itself the destination.  The LHS parse lowered it to the
                // same null-check the expression form uses, and that null-check is
                // RE-EVALUABLE, so every form below saw a value where a place should be.
                // Measured, all silent and on both backends: the vector `+=` path adopted
                // the check as the literal's own backing store and appended the destination
                // to itself (`b.d? += [r]` on a one-element field answered len 4), a null
                // place threw the write away entirely, a `text` place reached codegen with
                // no variable to write and took the compiler down, and a scalar place was
                // refused as *"Not implemented operation + for type integer"*.
                //
                // Peel to the place the discharge was reading, so the field / local being
                // written is what the machinery below is handed.  `(E-Asgn-Compound)` is
                // what that buys: the place's addressing then evaluates exactly once, and
                // the @PLN102 F2 hoist under this can still do its half for a place whose
                // addressing calls a function.
                //
                // Only the postfix `x?` peels.  An explicit `(a ?? b)` names two values and
                // no place — there is nothing to peel to — and stays refused.
                //
                // The rule this site enforces is `@FR-E-Asgn-Discharge`.
                //
                // Peeling alone answers for a COLLECTION and for `=`.  A collection's own
                // `op=` already reads through the discharge — `b.d += [r]` on a null field
                // builds the empty collection and appends into it — and a plain `=` has no
                // read to discharge, so in both the `?` asks for what the place already
                // does.  A scalar or `text` place PROPAGATES instead (`(N-Prop)`: null + 3
                // is null), so there the read is discharged explicitly by the seed built
                // below the F2 hoist.  `i? += 3` on a null `i` is 3, which is what the `?`
                // said; without the seed it would be null, and the `?` would be noise.
                //
                // `place! op= e` says the value is there, so nothing is seeded: an absent place
                // halts naming it, whatever its type, as reading `place!` does.  A plain `=` reads
                // nothing and asks nothing.
                let mut seed_wanted = false;
                let mut halt = None;
                if self.last_place_discharge
                    && let Some(place) = Self::peel_place_discharge(&to, &self.data)
                {
                    halt = self.last_place_halt.take().filter(|_| op != "=");
                    seed_wanted = op != "="
                        && halt.is_none()
                        && !crate::parser::vectors::is_collection(f_type.base())
                        && (crate::data::is_scalar(f_type.base())
                            || matches!(f_type.base(), Type::Text(_)));
                    to = place.clone();
                    *code = place;
                } else if self.last_place_discharge
                    && let Some(subject) = Self::keyed_receiver_discharge(&to, &self.data).cloned()
                {
                    // The same rule one level in: the discharge is the RECEIVER of the
                    // target, and the write still lands in the collection the `?` was
                    // reading.  Unpeeled, the null path wrote into the fresh collection the
                    // discharge builds for its `else` arm — one nobody holds, dropped at the
                    // end of the statement, so `n.h?[k] = v` on an absent field answered
                    // length 0 with nothing reported.
                    //
                    // No seed, unlike the whole-place branch above: a keyed insert already IS
                    // "build the empty collection first", because the write itself
                    // materialises an absent keyed destination.  That is also what makes
                    // the bare `n.h[k] = v` correct, and this peel is what makes the two
                    // spellings agree.
                    if let Value::Call(_, args) = to.unspan_mut()
                        && let Some(recv) = args.first_mut()
                    {
                        *recv = subject;
                    }
                    *code = to.clone();
                }
                // @PLN102 F2 (@C92) — a compound assign evaluates its place ONCE.
                // When the place reads a heap scalar slot through a NON-idempotent
                // accessor (`w[idx()]`, `m[i()][j()]`, `getvec()[0]` — the index or
                // base calls a fn/method), bind that accessor's DbRef to a `_place`
                // RefVar temp evaluated ONCE and retarget the compound to it — the
                // internal form of `p = &w[idx()]; p op= rhs`.  A const/var index
                // carries no user call → no rewrite → byte-identical; `=` reads the
                // place once already.  The temp reads/writes via the uniform RefVar
                // deref (`OpGet*/OpSet*(place, 0)`), so the accessor's calls run once.
                // `to` is `OpGet<T>(accessor, offset)`: `accessor` produces the element
                // reference (and carries the fn/method call), `offset` is the field position
                // within it (0 for a scalar element, e.g. 8 for the 2nd field of a struct).
                // loft#2580 — a whole COLLECTION written to such a place addresses it once per op
                // that rebuilds it (the clear, then each item's mint and finish on the parent, or
                // the append), so `h.ws[at(c, 1)].items = [P {…}]` called `at` three times: under
                // `(E-Asgn)` the place is addressed once, so `=` of a collection takes the hoist
                // too.  A scalar `=` addresses its place once and keeps it inline.
                // An index that only READS (`out[len(out) - 1] = last + pt`) is not hoisted for
                // `=` when the right side has no call and no block: evaluating it again is then
                // unobservable, and the inline element read keeps R-Range and R-Wrapper (a temp
                // index hides the `len - 1` bound from them).  A right side that may write what
                // the index reads (`out[len(out) - 1] = grow(out)`) takes the index temp, so the
                // place is the one `(E-Asgn)` reduced first (loft#2584).  The right side is
                // parsed after this decision, so the fact is pass 1's (`effect_free_rhs`).
                let collection_write = op == "="
                    && crate::parser::vectors::is_collection(f_type.base())
                    && !(self.addressing_only_reads(&to)
                        && self.effect_free_rhs.contains(&(
                            self.context,
                            stmt_start_pos.line,
                            stmt_start_pos.pos,
                        )));
                if !self.first_pass {
                    self.refuse_looked_up_key_write(&to);
                }
                let f2_place = if (op != "=" || collection_write) && !self.first_pass {
                    match to.unspan() {
                        Value::Call(get_d, gargs)
                            if self.data.def(*get_d).name.starts_with("OpGet")
                                && gargs.len() == 2
                                && self.addressing_has_effects(&gargs[0]) =>
                        {
                            Some((*get_d, gargs[0].clone(), gargs[1].clone(), None))
                        }
                        // A COLLECTION field's place is `OpGetField(rec, off, tp)`,
                        // and an append of record items writes through it twice per item
                        // (`OpNewRecord(<place>, …)`, `OpFinishRecord(<place>, …)`): left
                        // unhoisted, `k[bump()].mpts += [Pt { … }, Pt { … }]` called `bump` four
                        // times.  A narrow integer is read with its range's start as a third
                        // operand.  The same once-evaluated binding, the third operand kept
                        // (`@FR-E-Asgn-Compound`: the place's addressing runs EXACTLY ONCE).
                        Value::Call(get_d, gargs)
                            if gargs.len() == 3
                                && (self.data.def(*get_d).name == "OpGetField"
                                    || crate::data::NarrowIntKind::is_get_op(
                                        &self.data.def(*get_d).name,
                                    ))
                                && self.addressing_has_effects(&gargs[0]) =>
                        {
                            Some((
                                *get_d,
                                gargs[0].clone(),
                                gargs[1].clone(),
                                Some(gargs[2].clone()),
                            ))
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                let mut f_type = f_type;
                let mut f2_setup: Vec<Value> = Vec::new();
                let mut f2_hoisted = false;
                // A member of a tuple read below a call's answer (`mk().t[1]!.1 += [9]`): the tuple
                // is in a temp already, so the append asks that temp and the call runs once.
                if op != "="
                    && !self.first_pass
                    && let Value::Block(b) = to.unspan()
                    && b.name == "tuple_tmp"
                    && self.reads_an_answer(&to)
                    && let [hold, member] = b.operators.as_slice()
                {
                    f2_setup.push(hold.clone());
                    let member = member.clone();
                    *code = member.clone();
                    to = member;
                }
                if let Some((setup, call, tail)) = Self::peel_place_ref_call(&to) {
                    if !self.first_pass && self.call_is_const_place_ref(&call) {
                        let fn_name = match call.unspan() {
                            Value::Call(d, _) => self.data.def(*d).original_name(),
                            Value::CallRef(fv, _) => self.vars.written_name(*fv).to_string(),
                            _ => String::new(),
                        };
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Cannot modify place returned by '{fn_name}': it is declared `-> const &…`"
                        );
                    }
                    if let Value::Var(tmp) = tail.unspan() {
                        f_type = self.vars.tp(*tmp).clone();
                    }
                    f2_setup.extend(setup);
                    to = tail.clone();
                    *code = tail;
                } else if self.is_collection_place_ref_call(&to, &f_type) {
                    // `@FR-B-RefType-Return`, `@FR-B-Ref-Write`, `@FR-E-Asgn-Compound` — a
                    // collection place-returning call (`-> &vector<T>`, `-> &hash<T[k]>`, …)
                    // carries no `place_ref_call` `RefVar` wrapper because a collection handle is
                    // already its own `DbRef`.  Bind that handle once into a non-owning `&`
                    // container-link temp (`__vplace_N`) ahead of the statement so whole-value
                    // `=` and compound `+=` evaluate the call once and clear/append into the
                    // returned collection place in place rather than doubling, appending without
                    // clearing, or dropping the write.
                    if !self.first_pass && self.call_is_const_place_ref(&to) {
                        let fn_name = match to.unspan() {
                            Value::Call(d, _) => self.data.def(*d).original_name(),
                            Value::CallRef(fv, _) => self.vars.written_name(*fv).to_string(),
                            _ => String::new(),
                        };
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Cannot modify place returned by '{fn_name}': it is declared `-> const &…`"
                        );
                    }
                    let tmp = self.create_unique("_vplace", &f_type);
                    if tmp != u16::MAX {
                        self.vars.defined(tmp);
                        self.vars.set_amp_container_link(tmp);
                        if !self.first_pass {
                            self.vars.set_skip_free(tmp);
                            self.vars.mark_inline_ref(tmp);
                            if matches!(f_type.base(), Type::Vector(_, _)) {
                                let name = self.vars.name(tmp).to_string();
                                self.amp_vector_locals.insert((self.context, name));
                            }
                            f2_setup.push(v_set(tmp, to.clone()));
                        }
                        f2_hoisted = true;
                        to = Value::Var(tmp);
                        *code = Value::Var(tmp);
                    }
                }
                if let Some((get_d, accessor, offset, field_tp)) = f2_place {
                    // The hoist rewrites `to` to reference a fresh temp, which hides the
                    // ORIGINAL place's const / value-const base from `validate_write` (it walks
                    // the expression). Run the write-legality check on the original place NOW,
                    // and tell parse_assign_op to skip its own (it would re-fire on the rewrite).
                    // `=` of a collection: its INDICES are evaluated once into temps and the
                    // place stays the chain it was, addressed afresh by each op that rebuilds it.
                    // An element reference bound once points into the container's storage, and
                    // a right side that grows the container moves that storage: the write was
                    // lost (`out[len(out) - 1] = grow(out)`).  Evaluated into a temp before the
                    // right side, the index also keeps `(E-Asgn)`'s order, and the element read
                    // keeps its shape for the rewrites that read it.  A place whose effect is
                    // not an index (a call at its root, a keyed lookup) keeps the binding.
                    let lifted = if op == "=" {
                        let mut chain = accessor.clone();
                        self.lift_index_temps(&mut chain).map(|sets| (chain, sets))
                    } else {
                        None
                    };
                    if let Some((chain, sets)) = lifted {
                        f2_setup = sets;
                        let mut rebuilt_args = vec![chain, offset];
                        rebuilt_args.extend(field_tp);
                        let rebuilt = Value::Call(get_d, rebuilt_args);
                        to = rebuilt.clone();
                        *code = rebuilt;
                    } else {
                        self.validate_write(&to, &parent_tp, op);
                        f2_hoisted = true;
                        // Hoist the ELEMENT reference and rebuild the field access on it,
                        // preserving `offset`.  Without this the accessor — and its call — was
                        // emitted twice, so a divergent index silently read from one element and
                        // wrote another (the exact @C92 corruption).  The element is a
                        // `Reference(struct)`; strip the dynamic-index `?` (OOB safety on the
                        // read, not the slot type) via `base()`.
                        //
                        // ONE shape for every offset, including 0.  A separate offset-0 arm used
                        // to bind the accessor straight into a scalar `RefVar` on the reasoning
                        // that "the accessor IS a `&element` ref" — true for `w[idx()]`, false for
                        // a call that RETURNS a struct, where it aliased the callee's source
                        // instead of the returned copy.  `pick(ps).x += 5` then wrote into
                        // `ps[0]` while `.y` correctly did not, and native emitted a `_place` it
                        // never declared.  This arm answers both offsets correctly, so there is
                        // nothing for a second one to add.
                        let mut elem_tp = parent_tp.base().clone();
                        // A TUPLE element is reached as the `__tuple<…>` RECORD the accessor answers
                        // (`@FR-T-Ref-Rep`: a `vector<(…)>` element is that record), so the place
                        // binding holds a reference to it.  Typed as the stack tuple, the binding
                        // held a record reference under a by-value type: the interpreter wrote
                        // through it by accident of layout and `--native-c` refused the program.
                        if let Type::Tuple(elems) = elem_tp.base()
                            && crate::data::ref_tuple_is_record(elems)
                        {
                            let elems = elems.clone();
                            let d = self.data.tuple_def(&mut self.lexer, &elems);
                            // A VIEW of the container's element, as a struct element's binding is
                            // (`@FR-B-View`): it borrows the container's root, or the bind would
                            // copy the element and the write land in the copy.
                            let root = crate::use_analysis::projection_container_var(
                                &self.data,
                                accessor.unspan(),
                            );
                            if d != u32::MAX {
                                elem_tp =
                                    Type::Reference(d, root.map_or_else(Deps::none, Deps::frame1));
                            }
                        }
                        if elem_tp.depend().is_empty()
                            && let Some(holder) = self.held_answer(&accessor)
                        {
                            elem_tp = elem_tp.depending(holder);
                        }
                        let elem_var = self.create_unique("_place", &elem_tp);
                        self.mark_constant_view(elem_var, &accessor);
                        f2_setup = vec![v_set(elem_var, accessor)];
                        let mut rebuilt_args = vec![Value::Var(elem_var), offset];
                        rebuilt_args.extend(field_tp);
                        let rebuilt = Value::Call(get_d, rebuilt_args);
                        to = rebuilt.clone();
                        *code = rebuilt;
                    }
                }
                // loft#1205 — the seed is built HERE, from the place the F2 hoist may just
                // have rewritten, because it reads the place a second time: once to ask
                // whether it is null, once to write the default in.  Read off the original
                // `w[idx()]`, that second read would call `idx()` again — measured, with the
                // seed built above instead: two calls, the value read from element 0 and
                // written to element 1, silently.  Through `_place` it is one call, which is
                // the whole point of the hoist and `(E-Asgn-Compound)`.
                let halts = halt.is_some();
                let discharge_seed = if let Some(halt) = halt.filter(|_| !self.first_pass) {
                    let base = f_type.base().clone();
                    let present = self.coalesce_not_null(&to, &base);
                    let absent = self.cl("OpNot", &[present]);
                    Some(v_if(absent, halt, Value::Insert(Vec::new())))
                } else if seed_wanted && !self.first_pass {
                    let base = f_type.base().clone();
                    self.discharge_seed(&to, &base)
                } else {
                    None
                };
                let lhs_parent = parent_tp.clone();
                let var_nr = self.assign_var_nr(code, op, &f_type, &mut parent_tp);
                // `@FR-Const-Value` — a COMPONENT target that `assign_var_nr` routes through a
                // working variable (a `text` field append, `h.v += "z"`) is validated here,
                // against the parent read before that routing reset it: the check inside the
                // assignment runs only for a write with no variable, and a `v: const text`
                // field was appended to in silence.
                if var_nr != u16::MAX
                    && !f2_hoisted
                    && !self.first_pass
                    && !matches!(to.unspan(), Value::Var(_))
                {
                    self.validate_write(&to, &lhs_parent, op);
                }
                // Handle `f += X` for a File place before type-changing logic: a local or a
                // FIELD (`b.h += "y"`), which the local it could be read into takes the same
                // write as (loft#2088).
                if op == "+=" && self.is_file_var_type(&f_type) {
                    let file = to.clone();
                    self.append_to_file(code, file);
                    return Type::Void;
                }
                // record closure association if the RHS was a capturing lambda.
                // NOTE: must come AFTER parse_assign_op because that is where the RHS
                // lambda is parsed and last_closure_work_var gets set by emit_lambda_code.
                // The target's FIRST binding is this statement when pass 1 created the variable
                // at this statement's left-hand side (`first_bind_at`); both passes ask it.
                let first_bind = if op == "="
                    && let Value::Var(v) = to.unspan()
                    && self.vars.exists(*v)
                    && self.first_bind_at.get(&(self.context, *v))
                        == Some(&(stmt_start_pos.line, stmt_start_pos.pos))
                {
                    Some(self.vars.name(*v).to_string())
                } else {
                    None
                };
                if let Some(name) = &first_bind {
                    self.first_bind_targets.push(name.clone());
                }
                // `@FR-L-CapSelf`: a rebinding of a function value is no capture of the lambdas
                // on its right-hand side either.
                let self_target = first_bind.clone().map(|n| (n, false)).or_else(|| {
                    if op == "="
                        && let Value::Var(v) = to.unspan()
                        && self.vars.exists(*v)
                        && matches!(self.vars.tp(*v).base(), Type::Function(..))
                    {
                        Some((self.vars.name(*v).to_string(), true))
                    } else {
                        None
                    }
                });
                if let Some((name, bound)) = &self_target {
                    self.lambda_self_targets
                        .push((name.clone(), self.context, *bound));
                }
                let starts = if op == "="
                    && let Value::Var(v) = to.unspan()
                    && (first_bind.is_some()
                        || lhs_after_end == Some(*v)
                        || lhs_rebound == Some(*v))
                {
                    self.binding_starts
                        .push((self.context, *v, first_bind.is_none()));
                    true
                } else {
                    false
                };
                if op == "=" {
                    self.refuse_binder_assign(&to, &stmt_start_pos, alias_mark);
                }
                // The variable of its own that pass 1 split this bind off to starts here too
                // (`@FR-B-Scope`).
                let binds_first = first_bind.is_some()
                    || matches!(to.unspan(), Value::Var(v)
                        if self.split_off_at(&stmt_start_pos, *v));
                let forms_before = self.lexer.call_forms;
                let result =
                    self.parse_assign_op(code, op, &f_type, &to, parent_tp, var_nr, f2_hoisted);
                if self.first_pass && self.lexer.call_forms == forms_before {
                    self.effect_free_rhs.insert((
                        self.context,
                        stmt_start_pos.line,
                        stmt_start_pos.pos,
                    ));
                }
                self.declaring_const = u16::MAX;
                self.declaring_typed = u16::MAX;
                if first_bind.is_some() {
                    self.first_bind_targets.pop();
                }
                if self_target.is_some() {
                    self.lambda_self_targets.pop();
                }
                if starts {
                    self.binding_starts.pop();
                }
                if op == "="
                    && let Value::Var(v) = to.unspan()
                {
                    self.bind_foreign_value(*v, code, binds_first);
                }
                // loft#1205 — the discharged read runs before the compound, which was built
                // for a place the seed has just made non-null.  Prepended FIRST so the F2
                // binding below ends up in front of it: the seed reads and writes THROUGH
                // that binding, so a `_place` bound after it is a `_place` it cannot see —
                // native reported `cannot find value var___place_1`, and the interpreter
                // quietly seeded the wrong slot.
                if let Some(mut seed) = discharge_seed {
                    // A place the assignment binds itself, first, is tested through that binding:
                    // addressed again here, a call in it would run twice.
                    let bound = match &*code {
                        Value::Insert(ops) if halts => match ops.first().map(Value::unspan) {
                            Some(Value::Set(p, at)) if at.unspan() == to.unspan() => Some(*p),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(place) = bound
                        && let Value::If(absent, ..) = &mut seed
                    {
                        let present = self.coalesce_not_null(&Value::Var(place), f_type.base());
                        **absent = self.cl("OpNot", &[present]);
                    }
                    let mut assign = std::mem::replace(code, Value::Null);
                    *code = if bound.is_some()
                        && let Value::Insert(ops) = &mut assign
                    {
                        ops.insert(1, seed);
                        assign
                    } else {
                        Value::Insert(vec![seed, assign])
                    };
                }
                if op == "+="
                    && let Some(home) = self.absent_list_home(&to, &f_type, code)
                {
                    f2_setup.push(home);
                }
                // @PLN102 F2 — run the once-evaluated place binding before the compound.
                if !f2_setup.is_empty() {
                    let assign = std::mem::replace(code, Value::Null);
                    f2_setup.push(assign);
                    *code = Value::Insert(f2_setup);
                }
                // #673 — a write to a struct-enum `text` payload binding lands in the
                // binding's own copy of the characters, so mirror it straight back into
                // the subject's field.  A heap payload binding is a DbRef into the
                // subject and needs nothing; only the text copy does.  See
                // `record_text_payload_view` for which bindings are registered.
                if let Value::Var(v) = to.unspan()
                    && let Some(read) = self.text_payload_views.get(&(self.context, *v)).cloned()
                    && let Value::Call(_, read_args) = &read
                {
                    // The place the write goes to where only one branch gave the field a new
                    // value (`scopes::capture_keep`, loft#3132).
                    self.ensure_cell_struct(crate::scopes::TEXT_CELL, &Type::Text(Deps::none()));
                    // Marked, so the scope pass can drop it where `(B-View)` materialises the
                    // binding — the subject disturbed while the binding is still used — and
                    // tell it from an author's own `e.v = v`, which is the same op (loft#1665).
                    let write = v_block(
                        vec![self.cl(
                            "OpSetText",
                            &[read_args[0].clone(), read_args[1].clone(), Value::Var(*v)],
                        )],
                        Type::Void,
                        "text_mirror",
                    );
                    let assign = std::mem::replace(code, Value::Null);
                    *code = Value::Insert(vec![assign, write]);
                }
                // `@FR-N-Guard` — the proof ends at a write to the name.  The RHS above was
                // parsed WITH the narrowing (so `if a!=null { a = a+1 }` reads `a` non-null),
                // but any read AFTER this point widens back to `τ?`.
                if let Some(h) = head_lhs {
                    self.end_proofs_of(h);
                }
                if var_nr != u16::MAX {
                    if self.assign_rhs_link && !self.vars.is_argument(var_nr) {
                        self.end_proofs_of_pointed(var_nr);
                    } else {
                        self.end_proofs_of(var_nr);
                    }
                }
                if var_nr != u16::MAX && matches!(self.vars.tp(var_nr).base(), Type::Function(..)) {
                    // The lambda the local holds is the one the ASSIGNED VALUE answers, never
                    // merely the last one built: a lambda built inside the value (an argument, one
                    // arm) or before it (another function's tail) is not what `var_nr` holds, and
                    // a closure capturing `var_nr` would release its record as the wrong type's
                    // (`@FR-L-CapOwn`).
                    let lambda = self.last_closure_lambda;
                    let held = op == "="
                        && lambda != u32::MAX
                        && assigned_fn_ref(code, var_nr) == Some(lambda);
                    self.vars.note_fn_lambda(var_nr, held.then_some(lambda));
                    if op == "=" {
                        self.bind_given_closure(code);
                        if !self.keeps_in_own_arm(code, var_nr) {
                            self.name_arm_closures(code, var_nr);
                        }
                    }
                    if !(op == "=" && self.keep_in_own_arm(code, var_nr)) {
                        self.note_assigned_closure(code, var_nr, op == "=");
                    }
                }
                self.last_closure_lambda = u32::MAX;
                // `@FR-B-Ref-Lvalue` — `x = &E!` links the place `E` and then halts where it is
                // absent, as `!` does; past the check the rest of the block reads `x` present,
                // the guard clause's narrowing (`if x == null { panic(…) }`).
                if let Some(halt) = self.amp_present.take()
                    && op == "="
                    && var_nr != u16::MAX
                    && let tp = self.vars.tp(var_nr).clone()
                    && let Some(test) =
                        self.null_test(Value::Var(var_nr), &tp, false).or_else(|| {
                            // A record whose type says present (an index loft bounds) still names
                            // no record past the end: the link itself is tested.
                            matches!(tp.base(), Type::Reference(..))
                                .then(|| self.cl("OpRefIsNull", &[Value::Var(var_nr)]))
                        })
                {
                    let check = Value::If(
                        Box::new(test),
                        Box::new(v_block(vec![halt], Type::Void, "present")),
                        Box::new(Value::Null),
                    );
                    let assign = std::mem::replace(code, Value::Null);
                    *code = Value::Insert(vec![assign, check]);
                    if !self.narrowed_non_null.contains(&var_nr) {
                        self.narrowed_non_null.push(var_nr);
                    }
                }
                if op == "=" && self.last_closure_work_var != u16::MAX && var_nr != u16::MAX {
                    // The one home: the FUNCTION's own map.  A parser-wide map keyed by variable
                    // number outlived the function that filled it, so a later function's
                    // non-capturing fn-ref in the same slot read as capturing and was refused
                    // (`… not yet supported when the source closure may capture`).
                    self.vars
                        .set_closure_var_of(var_nr, self.last_closure_work_var);
                    self.last_closure_work_var = u16::MAX;
                }
                return result;
            }
        }
        self.declaring_const = u16::MAX;
        self.declaring_typed = u16::MAX;
        // @PLN87 D-bind-7 — a statement that BEGAN with `&` whose `&` was not
        // consumed by an assignment: a bare `&a;` statement or a block-final
        // `{ &a }`.  Both are non-binding positions the VITAL rule (binding.md
        // B-Ref-AnnotationOnly) forbids — `&` binds a reference only as an
        // assignment RHS (`name = &a`); a standalone `&a` discards it.  The
        // operators.rs guard clears `amp_pending` when it has already reported the
        // `&` (a sub-expression `&a + 1`, a non-place `&(1+2)`), so the flag is
        // still set here ONLY in the unreported bare/block-final case; the
        // `started_with_amp` gate keeps a leaked flag from a nested `&(…)` parse
        // from mis-firing.  Report once on pass 2.
        if started_with_amp && self.amp_pending {
            if !self.first_pass {
                diagnostic_at!(
                    self.lexer,
                    &stmt_start_pos,
                    Level::Error,
                    "`&` is not a general operator — it binds a reference only as the \
                     whole right-hand side of an assignment (`a = &b`); a bare `&a` \
                     discards the reference. Drop it, or write `name = &a` to bind one"
                );
            }
            self.amp_pending = false;
        }
        *code = to;
        f_type
    }

    /// Does `t += x` append an OPERAND that is not a text — the concatenation's other
    /// operand kinds?  `(E-Asgn-Compound)` makes `t += x` the `t + x` it abbreviates, and
    /// `t + x` renders any formattable `x` the way `"{x}"` does — except that a
    /// NULL operand makes it null (`@FR-E-NullArg`).  A character is one of those
    /// operands: a `character?` reached the text append as a code point, and was refused as
    /// a retype of the text.
    pub(crate) fn appends_rendering(rhs: &Type) -> bool {
        let rhs = match rhs.base() {
            Type::RefVar(inner) => inner.as_ref(),
            _ => rhs,
        };
        !matches!(
            rhs.base(),
            Type::Text(_) | Type::Unknown(_) | Type::Null | Type::Never
        )
    }

    /// Append the rendering of `value` (of type `tp`) to the text `var_nr`, through the one
    /// dispatch `"{x}"` interpolation and `t + x` use (`append_data`).  Before, `t += 5`
    /// was refused on a local and, on a field or an element, appended the integer's BITS as
    /// if they were text: `r.s += 5` left `r.s` unchanged and `v[1] += 7` appended U+0007.
    pub(crate) fn append_rendering(&mut self, var_nr: u16, tp: &Type, value: &Value) -> Vec<Value> {
        let tp = match tp.base() {
            Type::RefVar(inner) => inner.as_ref().clone(),
            _ => tp.clone(),
        };
        let mut ls = Vec::new();
        // The concatenation's one operand home: a null operand makes the text null, and an
        // absent text stays absent.  `value` runs whichever it is (`(E-Asgn-Compound)` step 3).
        self.append_concat_operand(&mut ls, var_nr, value, &tp);
        ls
    }

    pub(crate) fn append_to_text(
        &mut self,
        code: &mut Value,
        op: &str,
        var_nr: u16,
        s_type: &Type,
    ) {
        // The const guard is `parse_assign_op_inner`'s, asked before it routed here.
        if let Value::Insert(ls) = code {
            // P217: same self-append handling as `Parser::assign_text`
            // (operators.rs).  When the RHS expression was `var + parts`,
            // `parse_append_text` emits the first op as
            // `OpAppendText(var, Var(var))` (self-append).  Without
            // detection, the downstream emit clears the destination
            // before the appends and so destroys the existing value
            // (interp's `out = out + "y"` produced "xxy"; native rejected
            // because `*var += &*(&*var)` is a borrow conflict).
            // The check unspans both args so a `Span(Var(...))` operand
            // (the parser's source-position wrapper) doesn't slip past.
            if op == "=" {
                let self_append = ls.first().is_some_and(|first| {
                    if let Value::Call(_, args) = first.unspan() {
                        args.len() >= 2
                            && matches!(args[0].unspan(), Value::Var(v) if *v == var_nr)
                            && matches!(args[1].unspan(), Value::Var(v) if *v == var_nr)
                    } else {
                        false
                    }
                });
                if self_append {
                    ls.remove(0);
                }
            }
        } else if op == "=" {
            // P223: when the RHS Block (or any expression) reads the
            // destination var, the interpreter's text-Set clears the
            // destination before evaluating the RHS, so the read sees
            // the cleared value.  Wrap in a work-text so the Block is
            // fully evaluated into the work, then assigned to the
            // destination after the read has happened.  Mirrors the
            // analogous wrap in `Parser::assign_text` (operators.rs)
            // — local-text path — but for the RefVar(Text) parameter
            // path that lands here.
            // Same bind-site rule as the local-text path in `operators::assign_text`:
            // a branch RHS delivers per ARM into the destination.
            if self.try_branch_text_bind(code, var_nr) {
                // `code` is now a void branch of `Set(var_nr, …)`.
            } else if !self.first_pass && var_nr != u16::MAX && code.reads_var(var_nr) {
                // Pass-2-only mint (loft#665 piece 2) — this arm is `!first_pass`.
                let work = self.vars.work_text_p2(&mut self.lexer);
                let ls = vec![
                    self.cl("OpClearText", &[Value::Var(work)]),
                    self.cl("OpAppendText", &[Value::Var(work), code.clone()]),
                    v_set(var_nr, Value::Var(work)),
                ];
                *code = Value::Insert(ls);
            } else {
                *code = v_set(var_nr, code.clone());
            }
        } else if self.format_append_in_place(var_nr, code, true) {
            // `@FR-R-FormatAppend` — the format's parts are written into the destination
            // through their stack twins, this being a `&text` target.
        } else if Self::appends_rendering(s_type) {
            *code = Value::Insert(self.append_rendering(var_nr, s_type, code));
        } else if s_type == &Type::Character {
            *code = self.cl(
                "OpAppendStackCharacter",
                &[Value::Var(var_nr), code.clone()],
            );
        } else {
            *code = self.cl("OpAppendStackText", &[Value::Var(var_nr), code.clone()]);
        }
    }

    pub(crate) fn append_to_file(&mut self, code: &mut Value, file_v: Value) {
        let mut rhs_code = Value::Null;
        let mut unused = Type::Null; // parent_tp, this is normally used to unpack the vector fill
        // Clear any leftover cast marker so we only pick up a cast parsed as
        // part of THIS rhs expression.
        self.last_cast_alias = u32::MAX;
        let mut rhs_type = self.parse_operators(&Type::Unknown(0), &mut rhs_code, &mut unused, 0);
        if let Type::Rewritten(tp) = rhs_type {
            rhs_type = *tp;
        }
        let cast_alias = self.last_cast_alias;
        self.last_cast_alias = u32::MAX;
        *code = self.write_to_file(file_v, rhs_code, &rhs_type, cast_alias);
    }

    /// `(E-Asgn-Compound)` step 5 writes the composed `v₁ op v₂` through the place, so the
    /// value the operator answers must be one the place holds (loft#1819).  `i += 1.5` on an
    /// `integer` composes a `float`, and the place keeps its type: the refusal names the three
    /// types, where the variable seam used to name the RIGHT side's type as a type change the
    /// place would make.  An integer of another width is the range guard's question, not
    /// this one, and a composition that failed was reported where the operator was resolved.
    pub(crate) fn check_compound_result(
        &mut self,
        op: &str,
        place: &Type,
        rhs: &Type,
        composed: &Type,
    ) {
        let place = match place.base() {
            Type::RefVar(inner) => inner.as_ref(),
            _ => place,
        };
        if composed.is_unknown()
            || place.is_unknown()
            || rhs.is_unknown()
            || matches!(
                composed.base(),
                Type::Null | Type::Never | Type::Void | Type::Unknown(_)
            )
        {
            return;
        }
        let (c, p) = (composed.base(), place.base());
        let fits = match (composed.base(), place.base()) {
            (Type::Integer(_), Type::Integer(_))
            | (Type::Float, Type::Float)
            | (Type::Single, Type::Single)
            | (Type::Boolean, Type::Boolean)
            | (Type::Character, Type::Character) => true,
            (Type::Reference(a, _), Type::Reference(b, _))
            | (Type::Enum(a, _, _), Type::Enum(b, _, _)) => a == b,
            _ => {
                self.data.key_identity(c).is_some()
                    && self.data.key_identity(c) == self.data.key_identity(p)
            }
        };
        if !fits {
            let (p_name, r_name, c_name) = (
                place.source_name(&self.data),
                rhs.source_name(&self.data),
                composed.source_name(&self.data),
            );
            let cure = if crate::data::is_scalar(p) {
                format!("write it out and convert the result (`x = (x {op} e) as {p_name}`)")
            } else {
                format!("declare the operator on {p_name} to return {p_name}")
            };
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{op}=` on {p_name} with {r_name} computes {c_name}, which the {p_name} place \
                 cannot hold; {cure}"
            );
        }
    }

    /// Plan-22 phase 02d-v — extract the boxed-scalar `v_nr`
    /// from an auto-deref'd LHS expression.  Recognises two
    /// shapes that phase 02d-iii.b's `auto_deref_boxed_scalar`
    /// produces:
    ///
    /// - **Direct** (Integer / Float / Single / Character /
    ///   Text / plain Enum):
    ///   `Call(OpGet<T>, [Var(v_nr), Int(0)])`
    /// - **Boolean** (byte-storage with bool conversion):
    ///   `Call(OpEqInt, [Call(OpGetByte, [Var(v_nr), Int(0),
    ///   Int(0)]), Int(1)])`
    ///
    /// Returns `None` for any other shape (struct field reads,
    /// non-zero offsets, plain `Var` LHS, closure-body `get_field`
    /// inner — the closure-body case doesn't need the alloc
    /// preamble because the cell was already allocated by the
    /// parent's first-set).
    /// Wrap `code` in the declared-range guard when the value it computes is
    /// not PROVABLY inside the target's declared range.
    ///
    /// The proof is the range the source type already carries, so ordinary in-range code
    /// emits nothing and pays nothing: `x.b = 7` into a `limit(0, 255)` is a constant whose
    /// own range is `[7, 7]`, and `p.r = q.r` between two `limit(0, 255)` fields is
    /// range-for-range. What gets guarded is the case that actually goes wrong — a value
    /// whose range is wider than the slot's.
    ///
    /// Guarding the VALUE rather than the store is what lets one op reach both a FIELD and
    /// a VARIABLE. A field write carries its range in the store op (`min` only, which is
    /// why the top of the range escaped it); a local has no store op at all, which is why
    /// `a: integer limit(0,255) = 7; a = 300` kept 300.
    /// loft#1009 — clamp a COMPOUND assignment's result to a narrow-alias local's own range.
    ///
    /// Only for a plain whole-variable target: a field or an element goes through the store,
    /// which already applies this and is the oracle the bounds come from — an out-of-range
    /// compound write on a narrow FIELD leaves the type's minimum, on both backends and
    /// whether it overflowed or underflowed. A local is a stack slot and reaches no such
    /// layer, so `l: u8 = 250; l += 10;` kept 260 and `b: u8 = 5; b -= 10;` kept -5.
    ///
    /// Deliberately NOT the `=` path: there the value is judged at compile time
    /// (`is_narrowing_int_store`), and `declared_range`'s own comment records what happens
    /// when a runtime default is added on top of a check that already holds — it handed 24
    /// of the stdlib's own `i8` stores a `-128`.
    ///
    /// Answers the range it applied, so a caller that must know whether this store is
    /// bounded — and whether the bound has a code for its own failure — reads it off the
    /// one site that decided rather than asking again (@PLN152 step 5). `None` means no
    /// guard was added: an unbounded target, or a value already carrying one.
    pub(crate) fn guard_compound_range(
        &mut self,
        code: &mut Value,
        target: &Type,
        nullable: bool,
    ) -> Option<(i64, i64, i64)> {
        let (lo, hi, dflt) = Self::compound_range(target, nullable)?;
        // Two seams can reach one store, so never wrap a guard in a guard: harmless
        // arithmetically (the inner already answers a value in range) but it would judge
        // the same write twice.  Mirrors `guard_declared_range`.
        if let Value::Call(d, _) = code.unspan()
            && self.data.def(*d).name() == "OpRangeDefault"
        {
            return None;
        }
        // @PLN204 — a 32-bit operation's result is already inside the whole `i32` range with
        // null as its default, which is all a guard for that range would check.
        if let Value::Call(d, _) = code.unspan()
            && self.data.def(*d).name() == "OpNarrow32"
            && lo <= i64::from(i32::MIN) + 1
            && hi >= i64::from(i32::MAX)
            && dflt == i64::MIN
        {
            return None;
        }
        let guarded = self.cl(
            "OpRangeDefault",
            &[
                code.clone(),
                Value::Long(lo),
                Value::Long(hi),
                Value::Long(dflt),
            ],
        );
        *code = guarded;
        Some((lo, hi, dflt))
    }

    /// The bounded range a compound assignment's target declares — `None` when it
    /// declares none, which is the plain `integer` case and the only unbounded one.
    ///
    /// **One range, whatever the spelling.** `@FR-C-Int` puts width
    /// INSIDE the conversion relation — "an integer flows into another integer iff its
    /// range fits", with no separate width authority — so `u8` and `integer limit(0,255)`
    /// are the same range and must bound a write the same way.  Keying the guard on the
    /// width SPELLING instead is how they came apart: `guard_narrow_alias_local` tested
    /// `forced_size`, which only a narrow ALIAS sets, so the `limit(...)` spelling reached
    /// no guard on the compound path at all and `l: integer limit(0,255) = 250; l += 10`
    /// kept 260 while the `u8` spelling of that identical range clamped.
    ///
    /// The default a value outside the range takes is `uncomputable_default`'s, not this
    /// function's: @FR-E-Uncomp for a slot that can hold null and @FR-E-Uncomp-NN for one
    /// that cannot.  Both arms ask it, so the two spellings of one range cannot answer
    /// differently.
    /// The range a compound-assignment target declares, in EITHER spelling: the
    /// `limit(lo, hi)` form via [`declared_range`], and the narrow ALIASES (`u8`, `i8`, `u16`,
    /// `i16`, `u32`, `i32`) that `declared_range` deliberately cannot see because it stops at
    /// `forced_size`.
    ///
    /// Reach for THIS when the question is *"whatever range this target declares"*; reach for
    /// [`declared_range`] only when the `limit(...)` spelling is specifically what is meant.
    /// Getting that backwards is silent — the guard simply never fires (@PLN152 step 2).
    fn compound_range(tp: &Type, nullable: bool) -> Option<(i64, i64, i64)> {
        // `declared_range` answers the `limit(lo, hi)` spelling and deliberately nothing
        // else — it returns `None` the moment `forced_size` is set.  So the two arms
        // below partition the bounded types rather than overlapping.
        if let Some(r) = declared_range(tp, nullable) {
            return Some(r);
        }
        let Type::Integer(spec) = tp.base() else {
            return None;
        };
        // `forced_size` marks a narrow ALIAS (`u8`/`i8`/`u16`/`i16`/`i32`/`u32`).
        //
        // There is deliberately no `is_signed32_template()` test here.  It reads like a
        // guard against the plain `integer` type, but that carries no `forced_size` and
        // has already returned above — so by this line the only spec whose range IS the
        // signed-32 range is the `i32` ALIAS, and testing for it excluded exactly one
        // alias of the six (loft#1009).
        //
        // Plain `integer` and the wide template stay unbounded ON PURPOSE: 447564a1
        // measured that a guard clamping every integer satisfies every other assertion in
        // the regression file, so `integer` running past the 4-byte range is a live cell
        // there, not an oversight.
        if spec.forced_size.is_none() || spec.is_wide_template() {
            return None;
        }
        // @FR-N-Reserve, as in `declared_range` — a nullable narrow alias is bounded by its
        // usable range, and this arm is the one every `u8?` / `i16?` reaches.
        let lo = i64::from(spec.usable_min(nullable));
        let hi = spec.usable_max(nullable);
        // @FR-E-Uncomp / @FR-E-Uncomp-NN through the same home the `limit(…)` arm uses.
        // Asking it HERE rather than answering `range_default` directly is what makes a
        // nullable narrow alias answer null: this arm is the only one a `u8?` reaches.
        Some((lo, hi, uncomputable_default(nullable, spec)))
    }

    /// @PLN152 — an author-written `??` IS the answer for a value that does not fit, so
    /// guard INSIDE the discharge rather than around it, and report nothing.
    ///
    /// `x = (x + 10) ?? 255` into a `u8` is refused today as a narrowing that may lose data,
    /// which is true of the coalesce's RESULT — `x + 10` can be 265 — and false of what the
    /// author wrote: the `??` names exactly what happens when it does not fit. Wrapping the
    /// whole discharge cannot express that, because by then the out-of-range value has
    /// already been chosen as the coalesce's non-null answer.
    ///
    /// So the guard goes on the discharge's SUBJECT, with the SENTINEL as its default rather
    /// than the type's: an out-of-range subject then reads null, the existing coalesce
    /// supplies the author's value, and what reaches the slot is always in range. The
    /// sentinel never lands anywhere — it lives in the `__ncc_N` temp, which is a full
    /// `integer` — so no narrow storage is asked to hold a value it has no code for.
    ///
    /// Returns true when it claimed the store, so the caller skips both the narrowing
    /// refusal and the ordinary outside-the-expression guard.
    /// The cures for an implicit narrowing store that does not provably fit — @PLN152 N1.
    ///
    /// `as <dst>` is deliberately NOT among them, and it used to be the only thing offered.
    /// This error fires exactly when the value does not provably fit, which is also exactly
    /// when the explicit cast is refused (*"narrowing cast ... may not fit at runtime; use
    /// `<dst>?` for a checked cast"*). So the old advice cost the reader a second refusal to
    /// discover the first was unusable — two hops to a cure the first message could name.
    ///
    /// The `??` cure is real rather than aspirational: a discharge at the ROOT of the stored
    /// expression supplies the fallback (`range_guard_inside_discharge`), so the position it
    /// is offered in is the position it works in.  Every cure here is held to that:
    ///
    /// - The refusal only ever meets a NON-null slot — a nullable one takes the checked
    ///   narrowing instead (`@FR-I-Narrow-Opt`, loft#1812).  So the checked cast is offered
    ///   as a change to the DESTINATION: `as u8?` written into a `u8` is a nullable store
    ///   into a narrow width, which `@FR-N-Store` refuses.
    /// - An `if` range check is not offered: loft does not narrow a value's type after a
    ///   test, so the store inside it is refused the same way (loft#1804).
    /// - The mask is spelled out, and only when one fits the range (`narrowing_mask`).
    /// - A `dense` slot — a `yield` into `iterator<τ>`, whose element cannot be `τ?` — is not
    ///   offered the nullable destination.
    pub(crate) fn narrowing_cures(
        &self,
        code: &Value,
        dst_tp: &Type,
        dst: &str,
        dense: bool,
    ) -> String {
        use std::fmt::Write as _;
        let mut out = if dense {
            "give it a fallback with `?? <value>`".to_string()
        } else {
            format!(
                "give it a fallback with `?? <value>`, or make the destination `{dst}?` so a \
                 value that does not fit reads null"
            )
        };
        if let Some(mask) = Self::narrowing_mask(dst_tp, self.data.width32()) {
            let _ = write!(
                out,
                ", or make the value provably fit with a mask (`& {mask}`)"
            );
        }
        // @PLN152 N2 — a `??` that discharges a SUB-expression reads, to its author, as if it
        // should have covered the store. Only a discharge at the root does. Shallow on
        // purpose: the shape this is for is `(v[0] ?? 0) + 10`, where the discharge is a direct
        // operand of the root, and a deeper walk would start claiming coincidences.
        if !Self::is_root_discharge(code)
            && let Value::Call(_, args) = code.unspan()
            && args.iter().any(Self::is_root_discharge)
        {
            out.push_str(
                " — the `??` already here discharges a value INSIDE the expression, not the \
                 store, so it cannot supply the fallback; move it outside",
            );
        }
        out
    }

    /// The narrowing refusal every narrow STORE owes, in ONE place — answers whether the
    /// value was DISCHARGED (a `??` inside it already named what happens when it does not
    /// fit), which is what the caller's range guard keys off.
    ///
    /// It is a method because the assignment dispatcher is not the only site that stores into
    /// a slot, and the ones that are not it have to ask by hand.  A TUPLE MEMBER is the case
    /// that proved it: `t.0 = …` is handled on its own branch that returns before the general
    /// path, so it reached neither this refusal nor the declared-range guard, and
    /// `t: (u8, u8); t.0 = 300` stored `300` — with `t.0 <= 255`, the type's own range written
    /// out, reading FALSE for a value the type was holding.
    ///
    /// That branch already carried the same repair for a DIFFERENT question: it had to
    /// reach into it to ask `(N-Store)`, whose comment records the shape — *"`(N-Store)`
    /// covers the direct store, the field, the call-argument site and the branch join, and a
    /// TUPLE ELEMENT reached none of them"*.  Two questions, one hole, patched once each.
    /// This is the second one given a home rather than a second copy, so the third slot kind
    /// that reaches neither has one place to be added to.
    ///
    /// `(N-Reserve)` is why a tuple member is a slot at all: it names "a local, a field, an
    /// element, a parameter and a return alike", and a member is one of those in everything
    /// but that list — `layout.md` `(L-Tuple)` makes it a field.
    /// `@FR-I-Narrow-U32` — a value narrowed into a non-null `u32` that does not provably fit
    /// is not refused: it is guarded, and where it does not fit it takes 0, the `u32`'s default
    /// (a `u32` spends its whole four bytes on values, so it has no null to answer with), as a
    /// store of a null into one already does.  The guard is `OpRangeDefault`, which logs the
    /// miss (@C80: null or a default and a log, never a run-time error).  A CONSTANT that does
    /// not fit is still refused — a literal the author can see is no value a run computed —
    /// and a value whose range is proven gets no guard (`int_value_fits`, asked first).
    /// Answers whether it guarded `code`.
    pub(crate) fn narrow_into_u32_with_default(&mut self, code: &mut Value, dst: &Type) -> bool {
        // A `u32?` has its null and keeps `@FR-I-Narrow-Opt`'s checked narrowing to it.
        if matches!(dst, Type::Optional(_)) {
            return false;
        }
        let Type::Integer(spec) = dst.base() else {
            return false;
        };
        let is_u32 = spec.min == 0
            && spec.max == i64::from(u32::MAX)
            && spec.forced_size.map(std::num::NonZeroU8::get) == Some(4);
        if !is_u32 || self.const_int(code).is_some() {
            return false;
        }
        if let Value::Call(d, _) = code.unspan()
            && self.data.def(*d).name() == "OpRangeDefault"
        {
            return true;
        }
        *code = self.cl(
            "OpRangeDefault",
            &[
                code.clone(),
                Value::Long(0),
                Value::Long(i64::from(u32::MAX)),
                Value::Long(0),
            ],
        );
        true
    }

    pub(crate) fn narrow_store_checks(
        &mut self,
        code: &mut Value,
        store_tp: &Type,
        s_type: &Type,
    ) -> bool {
        if self.first_pass {
            return false;
        }
        if let (Type::Tuple(slots), Type::Tuple(values)) = (store_tp.base(), s_type.base()) {
            let (slots, values) = (slots.clone(), values.clone());
            self.narrow_tuple_members(code, &slots, &values);
            return false;
        }
        if let Some(msg) = self.nullable_narrow_constant_refusal(code, store_tp) {
            self.refuse_nullable_narrow_constant(&msg);
            return false;
        }
        if self.range_guard_inside_discharge(code, store_tp) {
            return true;
        }
        if Self::is_narrowing_int_store(s_type, store_tp)
            // @PLN204 — a plain `integer` into an `i32` under the 32-bit regime is narrowed.
            && !self.width32_narrow_store(code, s_type, store_tp)
        {
            let dst = self.int_type_name(store_tp);
            if !self.int_value_fits(code, store_tp)
                && !self.narrow_into_u32_with_default(code, store_tp)
            {
                // Refused where the author can choose what an unfitting value becomes (@C127).
                let src = self.narrow_source_name(code, s_type);
                let cures = self.narrowing_cures(code, store_tp, &dst, false);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot implicitly narrow {src} to {dst} (may lose data) — {cures}"
                );
            }
        }
        false
    }

    /// `@FR-I-Narrow` per MEMBER — a tuple is stored member by member, so each member owes the
    /// narrowing its own slot would (`layout.md` `(L-Tuple)` makes a member a field).  The member
    /// WRITE `t.1 = 300` has this check; the whole-tuple store did not look inside,
    /// and `t: (integer, u8) = (1, 256)` held 256.  A literal tuple is asked value by value (a
    /// nullable member takes the checked narrowing); any other tuple by its member types.
    ///
    /// `@FR-N-Reserve` — a literal's member is then BOUNDED as the member write `t.0 = e` bounds
    /// it (two checks, the second being the declared-range guard): a member is a slot,
    /// and a slot spends a nullable narrow's edge code.  The narrowing check alone left a value
    /// already typed `u8?` untouched — nothing narrows `u8?` into `u8?` — so the in-flight `255`
    /// of `m as u8?` was KEPT as a value, and `u: (u8?, integer) = (m as u8?, 2)` read `u.0`
    /// as `255` with `u.0 == null` false, through a declared local, a return and an argument
    /// alike, on both backends.  A member the checked narrowing already rewrote
    /// answers null for an unfitting value itself, and a `null` member has no value to bound.
    pub(crate) fn narrow_tuple_members(
        &mut self,
        code: &mut Value,
        slots: &[Type],
        values: &[Type],
    ) {
        if slots.len() != values.len() {
            return;
        }
        match code.unspan_mut() {
            Value::Tuple(members) if members.len() == slots.len() => {
                for (i, member) in members.iter_mut().enumerate() {
                    let nullable = matches!(slots[i], Type::Optional(_));
                    let handled = if nullable {
                        self.implicit_checked_narrow(member, &values[i], &slots[i])
                    } else {
                        self.narrow_store_checks(member, &slots[i], &values[i])
                    };
                    if !handled
                        && !self.first_pass
                        && !matches!(values[i].base(), Type::Null)
                        && !self.is_null_source(member)
                    {
                        self.guard_declared_range(member, &slots[i], &values[i], nullable);
                    }
                }
                return;
            }
            // A join passes the slot to each arm, as `int_value_fits` asks an `if`'s arms:
            // `if z { (null, 7) } else { (4, 5) }` fits `(u8?, u8)` arm by arm while the joined
            // member type is `integer`.
            Value::If(_, then, other) => {
                self.narrow_tuple_members(then, slots, values);
                self.narrow_tuple_members(other, slots, values);
                return;
            }
            Value::Block(bl) if bl.name != "ncc" => {
                if let Some(last) = bl.operators.last_mut() {
                    self.narrow_tuple_members(last, slots, values);
                }
                return;
            }
            _ => {}
        }
        self.refuse_narrow_members(slots, values);
    }

    /// The members of a tuple of `values` that may not fit the slots they are stored in, each
    /// refused (`@FR-I-Narrow`); a slot written `τ?` takes any value.
    pub(crate) fn refuse_narrow_members(&mut self, slots: &[Type], values: &[Type]) -> Vec<usize> {
        let mut unfit = Vec::new();
        for (i, (slot, value)) in slots.iter().zip(values).enumerate() {
            if !matches!(slot, Type::Optional(_))
                && Self::is_narrowing_int_store(value.base(), slot)
            {
                let src = self.int_type_name(value);
                let dst = self.int_type_name(slot);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot implicitly narrow member {i} ({src}) to {dst} (may lose data) — build \
                     the tuple with a value that fits, or make the member `{dst}?` so a value \
                     that does not fit reads null"
                );
                unfit.push(i);
            }
        }
        unfit
    }

    /// `@FR-C-Num` — the numeric widenings the conversion table makes implicit: an integer or
    /// a `single` into a `float`, and an integer into a `single`.  Asked of the BASE types, so
    /// a nullable side takes the same answer (the null rules are asked apart).
    pub(crate) fn is_numeric_widening(from: &Type, to: &Type) -> bool {
        matches!(
            (from.base(), to.base()),
            (Type::Integer(_), Type::Float | Type::Single) | (Type::Single, Type::Float)
        )
    }

    /// The mask a narrowing cure can name for `dst`: the largest `2^k - 1` inside its non-null
    /// range, so `v & mask` provably fits whatever `v` is.  None when no such mask exists — a
    /// range that excludes 0 (`limit(10, 20)`) holds no `v & m` for every `v`, and offering
    /// "a mask" there names a cure that does not compile (loft#1804).  Spelled as the cure
    /// writes it: under the 32-bit regime a mask past i32 carries the `l` suffix, which
    /// `@FR-W-Lit` asks of such a literal — and the wide literal makes the `&` a 64-bit
    /// operation (`@FR-W-Op`), so a negative `i32` keeps its low bits.
    pub(crate) fn narrowing_mask(dst: &Type, regime: bool) -> Option<String> {
        let Type::Integer(spec) = dst.base() else {
            return None;
        };
        let (lo, hi) = (i64::from(spec.usable_min(false)), spec.usable_max(false));
        if lo > 0 || hi < 1 {
            return None;
        }
        // The bit length of `hi + 1`, less one: `u8` (255) answers 255, `u32` (4294967295)
        // answers 4294967295, `limit(0, 300)` answers 255.
        let bits = 63 - hi.checked_add(1)?.leading_zeros();
        let mask = (1_i64 << bits) - 1;
        let wide = regime && mask > i64::from(i32::MAX);
        Some(format!("{mask}{}", if wide { "l" } else { "" }))
    }

    /// Is this expression itself a null discharge (`a ?? b`)?
    fn is_root_discharge(v: &Value) -> bool {
        matches!(v.unspan(), Value::Block(bl) if bl.name == "ncc")
    }

    pub(crate) fn range_guard_inside_discharge(&mut self, code: &mut Value, target: &Type) -> bool {
        // A nullable target already answers null for a value that does not fit, and its own
        // `??` reads that today — there is nothing here to add and claiming it would move a
        // shape that works.
        if matches!(target, Type::Optional(_)) {
            return false;
        }
        // `compound_range`, not `declared_range`: the latter answers the `limit(lo, hi)`
        // spelling and returns None the moment `forced_size` is set, which is exactly what a
        // narrow ALIAS is — so it cannot see the five widths this exists for.
        if Self::compound_range(target, false).is_none() {
            return false;
        }
        let Type::Integer(spec) = *target.base() else {
            return false;
        };
        // Only the block-shaped discharge carries a subject that can be guarded once. A bare
        // variable subject lowers to a plain `if` that reads it twice (see
        // `null_discharge_subject`), and guarding there would evaluate the range test on one
        // read and not the other.
        // A discharge reaches here in TWO shapes, and taking only the first is why an
        // author's `b ?? 255` on a bare variable stayed refused while `(b + 1) ?? 255`
        // worked.  `null_discharge_subject` above is the one home for what they look like:
        // a non-trivial subject is bound to an `__ncc_N` temp by the block's head statement,
        // while a bare VARIABLE subject can be read twice for free and so lowers to a plain
        // `if` with the subject standing in the condition AND the then arm.
        //
        // Both reads are guarded in the second shape.  That is sound because the checked cast
        // is PURE and SILENT — it raises nothing, so evaluating it twice costs a range test
        // and reports nothing twice.  With `OpRangeDefault` it would have reported the same
        // store twice, which is one more reason this path does not use it.
        let subjects: Vec<Value> = match code.unspan() {
            Value::Block(bl) if bl.name == "ncc" => match bl.operators.first().map(Value::unspan) {
                Some(Value::Set(_, subject)) => vec![(**subject).clone()],
                _ => return false,
            },
            // The bare-variable spelling, and ONLY that: the `if` is asked whether it is the
            // lowering of `v ?? d` (`bare_variable_discharge`), never assumed to be one for
            // being an `if`.  Every value-`if` an author writes reaches this seam in the same
            // node, and claiming it guarded the then arm — a checked cast, so a `u8` local
            // read null and a `limit(…)` slot lost its default — and range-cast the first
            // operand of the author's own CONDITION, so `c: u8 = if k == 1000 { a } else { b }`
            // took the else arm.  For the coalesce itself both reads of the
            // subject are guarded: the condition `coalesce_not_null` built, and the then arm.
            Value::If(cond, then, _) => {
                if self.bare_variable_discharge(cond, then).is_none() {
                    return false;
                }
                let mut v = vec![(**then).clone()];
                if let Value::Call(_, args) = cond.unspan()
                    && let Some(first) = args.first()
                {
                    v.push(first.clone());
                }
                v
            }
            _ => return false,
        };
        // Already guarded — the two seams that reach one store must not judge it twice.
        if subjects.iter().any(|sub| {
            matches!(sub.unspan(), Value::Call(d, _) if self.data.def(*d).name() == "OpRangeDefault")
        }) {
            return true;
        }
        self.refuse_unfitting_coalesce_default(code, &Type::Integer(spec));
        let guarded: Vec<Value> = subjects
            .into_iter()
            .map(|mut sub| {
                self.dn4_checked_cast(&mut sub, &Type::Integer(spec), &crate::data::I64);
                sub
            })
            .collect();
        match code.unspan_mut() {
            Value::Block(bl) => {
                if let Some(Value::Set(_, subject)) =
                    bl.operators.first_mut().map(Value::unspan_mut)
                {
                    **subject = guarded[0].clone();
                }
            }
            Value::If(cond, then, _) => {
                **then = guarded[0].clone();
                if let Some(g) = guarded.get(1)
                    && let Value::Call(_, args) = cond.unspan_mut()
                    && let Some(first) = args.first_mut()
                {
                    *first = g.clone();
                }
            }
            _ => return false,
        }
        true
    }

    /// `@FR-I-Narrow` — the default of a `??` is stored into the slot whenever the subject is
    /// absent or does not fit, so it owes the slot's narrowing check itself: a constant must
    /// fit, and any other default must not be wider than the slot.  The discharge exempts the
    /// SUBJECT, whose miss the default answers; nothing answers a default that misses, and
    /// `x: u8 = g() ?? 300` held 300.
    fn refuse_unfitting_coalesce_default(&mut self, code: &mut Value, target: &Type) {
        let slot = match code.unspan_mut() {
            Value::Block(bl) => match bl.operators.last_mut().map(Value::unspan_mut) {
                Some(Value::If(_, _, d)) => d,
                _ => return,
            },
            Value::If(_, _, d) => d,
            _ => return,
        };
        let mut default = (**slot).clone();
        // A chain `a ?? b ?? c` is `a ?? (b ?? c)`: the default is itself a discharge, whose
        // subject is guarded and whose own default is asked, exactly as the outer one's are.
        if self.range_guard_inside_discharge(&mut default, target) {
            if let Value::Block(bl) = code.unspan_mut()
                && let Some(Value::If(_, _, d)) = bl.operators.last_mut().map(Value::unspan_mut)
            {
                **d = default;
            } else if let Value::If(_, _, d) = code.unspan_mut() {
                **d = default;
            }
            return;
        }
        if self.int_value_fits(&default, target) || self.is_null_source(&default) {
            return;
        }
        // The arm's own type, recorded where the `??` was built; a stale record (another
        // `??` built since) leaves only the constant question, which needs no type.
        let recorded = self
            .coalesce_defaults
            .iter()
            .rev()
            .find(|(v, _)| v.unspan() == default.unspan())
            .map(|(_, t)| t.clone());
        let constant = self.const_int(&default).is_some();
        let wider = recorded
            .as_ref()
            .is_some_and(|t| Self::is_narrowing_int_store(t.base(), target));
        if !constant && !wider {
            return;
        }
        let dst = self.int_type_name(target);
        let what = match self.const_int(&default) {
            Some(n) => format!("{n}"),
            None => recorded.map_or_else(|| "integer".to_string(), |t| self.int_type_name(&t)),
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            "the `??` default ({what}) does not fit {dst} — it is stored when the value is \
             absent or does not fit, so give a default within {dst}'s range"
        );
    }

    /// `@FR-N-Coal` — the variable `v` when this `if` is the lowering of `v ?? d` for a BARE
    /// variable, and `None` for every other `if`.
    ///
    /// The `??` lowering reads a bare variable twice for free, so it builds a plain
    /// `if coalesce_not_null(v) { v } else { d }` and leaves no marker on it — the same node
    /// an author's value-`if` is.  So the shape is asked of the BUILDER rather than read off
    /// the node: the then arm must be a plain read of `v`, and the condition must be exactly
    /// what `coalesce_not_null` builds for `v`'s type.  An author's `if` fails one or the
    /// other — its condition is its own, or its then arm is an expression — and an author's
    /// `if x != null { x } else { d }` fails too, because `!= null` lowers to `OpNeInt(x, null)`
    /// where the builder spells `OpConvBoolFromInt(x)`: that spelling asked for no coalesce
    /// and is judged as the narrowing it is.
    ///
    /// Only an integer subject is asked, because only a narrow integer TARGET reaches the one
    /// caller; the builder's other arms (a collection, a tagged enum, a type variable) are
    /// not re-run here.  The LEFT-hand-side readers of a discharge ([`null_discharge_subject`])
    /// keep a looser test, and that is sound where they read: no author's `if` can stand on
    /// the left of `=`.
    fn bare_variable_discharge(&mut self, cond: &Value, then: &Value) -> Option<u16> {
        let Value::Var(v) = then.unspan() else {
            return None;
        };
        let v = *v;
        if v >= self.vars.count() {
            return None;
        }
        let tp = self.vars.tp(v).clone();
        if !matches!(tp.base(), Type::Integer(_)) {
            return None;
        }
        let expected = self.coalesce_not_null(&Value::Var(v), &tp);
        (*cond.unspan() == expected).then_some(v)
    }
    /// `@FR-B-Ref-Lvalue` — can a link name member `i` of the tuple local `t`?  `Ok` with the
    /// member's type when it can, `Err` with it when it cannot.  A tuple is a record
    /// (`@FR-T-Record`), so a scalar member is a field a link names: a NARROW member of a
    /// by-value tuple holds its field encoding once a link names it
    /// (`tuple_links::linked_narrow_members`, both backends), as a linked narrow LOCAL does.
    /// A narrow member reached through a `&(…)` link is still refused: that tuple is the
    /// caller's, in either of its two representations, and neither encodes the member.  A heap
    /// member is no frame-slot place: it is linked through the tuple's RECORD
    /// ([`Parser::record_heap_member_link`]), so this answers `Err` for it.
    pub(crate) fn linkable_tuple_member(&self, t: u16, i: u16) -> Result<Type, Type> {
        // A member of a `&(…)` link (a parameter, or a local link) is the CALLER's tuple at the
        // member's offset: the link's reference plus that offset, as the member read through
        // the link addresses it.
        let elem = match self.vars.tp(t).base() {
            Type::Tuple(elems) => elems.get(i as usize).cloned(),
            Type::RefVar(inner) => match inner.base() {
                Type::Tuple(elems) => elems.get(i as usize).cloned(),
                _ => None,
            },
            _ => None,
        };
        let elem = elem.unwrap_or(Type::Unknown(0));
        let by_value = matches!(self.vars.tp(t).base(), Type::Tuple(_));
        // A TEXT member is the tuple's own text where the tuple owns it (`@FR-T-Record`,
        // `Function::tuple_owns_text`): a link names that `String` as `&s` names a text local.
        let owned_text = matches!(elem.base(), Type::Text(_)) && self.vars.tuple_owns_text(t);
        if owned_text
            || (crate::data::is_scalar(&elem)
                && (by_value || crate::data::NarrowSlot::of_type(&elem).is_none()))
        {
            Ok(elem)
        } else {
            Err(elem)
        }
    }

    /// `@FR-T-Record` / `@FR-B-Ref-Lvalue` — a link names a HEAP member of a by-value tuple
    /// LOCAL (`flip(t.0)`, `c = &t.0`, the member a struct, a struct-enum or a collection) as
    /// `&r.f` names a record's field: the local is built as its `__tuple<…>` record — the
    /// representation `@FR-T-Ref-Rep` gives a tuple local a `&(…)` names — and the member is
    /// then that record's field, linked the way every field is.  Recorded on pass 1, where the
    /// link is seen, so pass 2's bind builds the record before any link reads it.  A member
    /// the record cannot lay out (`ref_tuple_is_record`) is left to the refusal.
    pub(crate) fn record_heap_member_link(&mut self, t: u16, i: u16) {
        if t >= self.vars.count() || self.vars.is_argument(t) {
            return;
        }
        let Type::Tuple(elems) = self.vars.tp(t).base() else {
            return;
        };
        let heap_member = elems
            .get(i as usize)
            .is_some_and(|e| !crate::data::is_scalar(e) && !matches!(e.base(), Type::Text(_)));
        if heap_member && crate::data::ref_tuple_is_record(elems) {
            // The record's definition is minted here, on the pass that sees the link, so its
            // layout is computed between the passes as every record's is.
            let elems = elems.clone();
            self.data.tuple_def(&mut self.lexer, &elems);
            let name = self.vars.name(t).to_string();
            self.ref_linked_tuple_locals.insert((self.context, name));
        }
    }

    /// `@FR-T-Ref-Src` — the source of a `&(…)` is a tuple PLACE: a variable, a vector element
    /// or a struct field.  A literal or a call result is a value that names no place; refused
    /// at a `&` bind and at a `&(…)` argument alike, with the cure, never copied
    /// (`(B-Ref-Reshape)`).
    pub(crate) fn refuse_tuple_value_link(&mut self) {
        diagnostic!(
            self.lexer,
            Level::Error,
            "a `&` to a tuple names a place — a tuple variable, a vector element or a struct \
             field; a literal or a call result of tuple type is a value with no place for the \
             link to name.  Bind it to a local and link that: `t = make(); c = &t;`"
        );
    }

    /// The refusal for a tuple member [`Parser::linkable_tuple_member`] declines, at a `&` bind
    /// and at a `&` argument alike.  `(B-Ref-Reshape)`: never downgraded to a copy that would
    /// drop the write.
    pub(crate) fn refuse_tuple_member_link(&mut self, t: u16, elem: &Type, i: u16) {
        if self.first_pass {
            return;
        }
        let tp = self.data.written_type_name(elem);
        let why = if !crate::data::is_scalar(elem) && self.vars.is_argument(t) {
            "the tuple is a by-value parameter, and a link to a heap member of it is not \
             supported; take the parameter as `&(…)` to write the caller's tuple"
        } else if !crate::data::is_scalar(elem) {
            "a link names a heap member through the tuple's record, and this tuple holds a \
             member a record cannot lay out (a nullable, a fn-ref or a nested tuple)"
        } else if crate::data::NarrowSlot::of_type(elem).is_some() {
            "the tuple is reached through a `&` link, and a link to a narrow member of a linked \
             tuple is not supported"
        } else {
            "the tuple is itself reached through a `&` link, and a link into it is not supported"
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            "a `&` link to a tuple member of type `{tp}` is not supported — {why}.  Bind the \
             member to a local first (`m = t.{i}; c = &m;`) and write it back"
        );
    }

    /// The place a scalar read names, as the reference a `&` link to it holds: a vector
    /// element's own `OpGetVector` / `OpVectorRef`, or `OpGetField(base, fld)` for a field read
    /// `OpGet*(base, fld)`.  `None` for a read that names no place this way.
    ///
    /// @FR-B-Ref-Lvalue — the ONE lowering of a scalar field or element to a link, asked by the
    /// `&` bind (`c = &p.n`) and by a `&` parameter's argument (`bump(p.n)`), so the two cannot
    /// link to different places.  The caller decides whether the place may be linked at all
    /// (a narrow store place may not: D-bind-39).
    pub(crate) fn scalar_place_ref(&mut self, code: &Value) -> Option<Value> {
        match code.unspan() {
            // `@FR-B-Ref-Lvalue` — a tuple member: a LOCAL's frame slot at the member's offset,
            // or a `&(…)` link's reference at it.  A member no link can honour answers `None`;
            // its callers refuse it.
            Value::TupleGet(t, i)
                if matches!(self.vars.tp(*t).base(), Type::Tuple(_))
                    || matches!(self.vars.tp(*t).base(), Type::RefVar(inner)
                        if matches!(inner.base(), Type::Tuple(_))) =>
            {
                // A link to a text member of a by-value PARAMETER can write it, so the parameter
                // takes the owned copy a write to the member gives it (`@FR-F-ParamTuple`); the second
                // pass reads every mention of it as that copy.
                // On this (first) pass the link names the copy it just created, so both passes
                // type the link alike.
                let mut t = *t;
                if let Type::Tuple(elems) = self.vars.tp(t).base()
                    && elems
                        .get(*i as usize)
                        .is_some_and(|e| matches!(e.base(), Type::Text(_)))
                    && let Some(shadow) = self.promote_written_tuple_param(t)
                {
                    t = shadow;
                }
                self.linkable_tuple_member(t, *i)
                    .ok()
                    .map(|_| self.cl("OpCreateStack", &[Value::TupleGet(t, *i)]))
            }
            // The bare element op IS the place.  An enum element arrives in this spelling on
            // the first pass, before its enum getter wraps it; without this arm the first pass
            // typed the local as the enum and the second as its link.  It sits above the
            // `OpGet*` arm, whose prefix test would otherwise take `OpGetVector` itself.
            Value::Call(g, _)
                if matches!(self.data.def(*g).name(), "OpGetVector" | "OpVectorRef") =>
            {
                Some(code.unspan().clone())
            }
            Value::Call(g, gargs) if self.data.def(*g).name().starts_with("OpGet") => {
                // The FIELD operand, which every `OpGet*` place read carries second.  A NARROW
                // read carries a third as well — the `min` its encoding is biased by
                // (`OpGetByte(v1, fld, min)`) — and that one is decoding information, not part
                // of the address, so every arm below reads `gargs[1]` and ignores the arity.
                // Written as one test rather than a narrow-only arm beside the
                // two-argument one, because the address question is the same at every width and
                // two arms would have to agree about it forever.
                let fld_zero = matches!(gargs.get(1).map(Value::unspan), Some(Value::Int(0)));
                if gargs.first().is_some_and(|a| {
                    matches!(a.unspan(), Value::Call(d, _)
                        if matches!(
                            self.data.def(*d).name(),
                            "OpGetVector" | "OpVectorRef" | "OpVarRef"
                        ) || self.data.def(*d).returned_ref)
                }) {
                    // A read THROUGH an element accessor.  The element is the place only when
                    // the field operand is zero, where the element's base address and the
                    // field's ARE the same address — which is what lets `vector<integer>`'s
                    // `&v[0]` and a struct element's `&v[0].f` share one IR shape.  At any
                    // other offset the field has to be named, and dropping it wrote a
                    // DIFFERENT field of the right element: with `E { a: u8, b: u8, c: integer }`
                    // (whose layout puts `c` at 0, `a` at 8, `b` at 9) `&v[0].a` and `&v[0].b`
                    // both wrote `c`, on both backends, and `&v[0].c` was right by accident
                    // because its offset is zero.  Found by loft3-ca (D-bind-53) on the wide
                    // spelling; the narrow spelling reached it only once a narrow store
                    // place stopped being refused, so the lift is what made it reachable.
                    if fld_zero {
                        Some(gargs[0].clone())
                    } else {
                        Some(self.cl("OpGetField", &[gargs[0].clone(), gargs[1].clone()]))
                    }
                } else if gargs.len() >= 2 {
                    Some(self.cl("OpGetField", &[gargs[0].clone(), gargs[1].clone()]))
                } else {
                    None
                }
            }
            // The other spelling of a projection, declined on purpose: a tuple member is read
            // element by element into a value, so there is no reference to hand out (D-tup-2 —
            // the `&` of a tuple place is refused rather than linked to a copy).
            Value::TupleGet(..) => None,
            // Anything else is a value, not a place: a literal, a computed value, a call result.
            _ => None,
        }
    }

    /// `@FR-B-RefType-Return` — extract `(setup_ops, last_call, tail)` from a `place_ref_call`
    /// block synthesized for a `-> &scalar`, `-> &text`, or `-> &S?` out-of-line slot call.
    pub(crate) fn peel_place_ref_call(val: &Value) -> Option<(Vec<Value>, Value, Value)> {
        let Value::Block(bl) = val.unspan() else {
            return None;
        };
        if bl.name != "place_ref_call" || bl.operators.len() < 2 {
            return None;
        }
        let n = bl.operators.len();
        let call = bl.operators[..n - 1]
            .iter()
            .rev()
            .find_map(|op| match op.unspan() {
                Value::Set(_, c) if matches!(c.unspan(), Value::Call(..) | Value::CallRef(..)) => {
                    Some((**c).clone())
                }
                _ => None,
            })?;
        Some((
            bl.operators[..n - 1].to_vec(),
            call,
            bl.operators[n - 1].clone(),
        ))
    }

    /// `@FR-B-RefType-Return` — does `call` invoke a `-> &…` callee returning a collection place?
    pub(crate) fn is_collection_place_ref_call(&self, call: &Value, f_type: &Type) -> bool {
        crate::parser::vectors::is_collection(f_type.base())
            && match call.unspan() {
                Value::Call(d, _) => {
                    (*d as usize) < self.data.definitions.len() && self.data.def(*d).returned_ref
                }
                Value::CallRef(fv, _) => self
                    .vars
                    .tp(*fv)
                    .function_consts()
                    .is_some_and(crate::data::ConstParams::ret_ref),
                _ => false,
            }
    }

    /// `@FR-B-RefType-Return`, `@FR-Const-Value` — does `call` invoke a `-> const &T` callee?
    pub(crate) fn call_is_const_place_ref(&self, call: &Value) -> bool {
        match call.unspan() {
            Value::Call(d, _) => {
                (*d as usize) < self.data.definitions.len()
                    && self.data.def(*d).returned_ref
                    && self.data.def(*d).returned_const
            }
            Value::CallRef(fv, _) => self
                .vars
                .tp(*fv)
                .function_consts()
                .is_some_and(crate::data::ConstParams::ret_const),
            _ => false,
        }
    }

    /// Would [`guard_declared_range`](Parser::guard_declared_range) bound a value of `source`
    /// stored into a MEMBER slot typed `target` — does the member declare a range (`@FR-N-Reserve`:
    /// a nullable narrow's usable range, or a `limit`) that `source` is not already inside?
    /// Asked of the two TYPES, for a tuple that is not a literal: such a tuple has no member
    /// expression to wrap, so `convert` rebuilds it from its members when one owes the guard.
    ///
    /// Not for a tuple whose every value position is a LITERAL (the tuple itself, the arms of an
    /// `if`, a block's tail — the shapes [`narrow_tuple_members`](Parser::narrow_tuple_members)
    /// descends): those members were bounded there, each with its own proof, and a rebuild
    /// would replace a constant that provably fits by a member READ that cannot prove it.
    pub(crate) fn member_owes_range_guard(code: &Value, source: &Type, target: &Type) -> bool {
        fn literal_tails(code: &Value) -> bool {
            match code.unspan() {
                Value::Tuple(_) => true,
                Value::If(_, then, other) => literal_tails(then) && literal_tails(other),
                Value::Block(bl) if bl.name != "ncc" => {
                    bl.operators.last().is_some_and(literal_tails)
                }
                _ => false,
            }
        }
        if literal_tails(code) {
            return false;
        }
        let Some((lo, hi, _)) = declared_range(target, matches!(target, Type::Optional(_))) else {
            return false;
        };
        !matches!(source.base(), Type::Integer(src) if i64::from(src.min) >= lo && src.max <= hi)
    }

    pub(crate) fn guard_declared_range(
        &mut self,
        code: &mut Value,
        target: &Type,
        source: &Type,
        nullable: bool,
    ) {
        let Some((lo, hi, dflt)) = declared_range(target, nullable) else {
            return;
        };
        // Two seams reach the same store — the assignment path and `convert` — so guard
        // against wrapping a guard.  Harmless arithmetically (the inner already answers a
        // value in range) but it would report the same out-of-range write twice.
        if let Value::Call(d, _) = code.unspan()
            && self.data.def(*d).name() == "OpRangeDefault"
        {
            return;
        }
        // @PLN204 — a 32-bit operation's result is already inside the whole `i32` range, null
        // its default: a guard for that range has nothing to check.
        if let Value::Call(d, _) = code.unspan()
            && self.data.def(*d).name() == "OpNarrow32"
            && lo <= i64::from(i32::MIN) + 1
            && hi >= i64::from(i32::MAX)
            && dflt == i64::MIN
        {
            return;
        }
        // A CONSTANT has its answer now: itself inside the range, the guard's default outside
        // it.  A guard left around a literal is a runtime test that can never differ, and the
        // `u8?` parameter default it wrapped looked unreplayable to pass 2 only.
        if let Some(n) = self.const_int(code) {
            if n < lo || n > hi {
                *code = if nullable {
                    self.cl("OpConvIntFromNull", &[])
                } else {
                    Value::Long(dflt)
                };
            }
            return;
        }
        // Already inside the slot's range for every value the source can take → no guard.
        if let Type::Integer(src) = source.base()
            && i64::from(src.min) >= lo
            && src.max <= hi
        {
            return;
        }
        let guarded = self.cl(
            "OpRangeDefault",
            &[
                code.clone(),
                Value::Long(lo),
                Value::Long(hi),
                Value::Long(dflt),
            ],
        );
        *code = guarded;
    }

    fn extract_boxed_var_from_lhs(&self, lhs: &Value) -> Option<u16> {
        // P17-R1 stage 1 — a cell of a stack kind is read as its `value` field, whatever that
        // read lowers to; its base is the cell local, a fact of the local's TYPE.
        if let Some(v) = self.stack_kind_cell_base(lhs) {
            return Some(v);
        }
        let Value::Call(op_d, args) = lhs.unspan() else {
            return None;
        };
        let op_name = self.data.def(*op_d).name();
        // Direct shape: Call(OpGet<T>, [Var(v_nr), Int(0)])
        if args.len() == 2
            && matches!(args[1].unspan(), Value::Int(0))
            && op_name.starts_with("OpGet")
            && let Value::Var(v_nr) = args[0].unspan()
        {
            return Some(*v_nr);
        }
        // Boolean shape: Call(OpEqInt, [Call(OpGetByte, [Var, 0, 0]), Int(1)])
        if op_name == "OpEqInt"
            && args.len() == 2
            && matches!(args[1].unspan(), Value::Int(1))
            && let Value::Call(inner_op, inner_args) = args[0].unspan()
            && self.data.def(*inner_op).name() == "OpGetByte"
            && inner_args.len() == 3
            && matches!(inner_args[1].unspan(), Value::Int(0))
            && matches!(inner_args[2].unspan(), Value::Int(0))
            && let Value::Var(v_nr) = inner_args[0].unspan()
        {
            return Some(*v_nr);
        }
        None
    }

    /// P17-R1 stage 1 — the local a read of a stack-kind cell's `value` reads through: the
    /// first local the read names, when its type is a cell whose `value` is not a scalar.
    /// `None` for every other read, which the scalar shapes below answer.
    fn stack_kind_cell_base(&self, lhs: &Value) -> Option<u16> {
        let mut first = None;
        lhs.walk(&mut |n| {
            if first.is_none()
                && let Value::Var(v) = n.unspan()
            {
                first = Some(*v);
            }
        });
        let v = first?;
        if !self.vars.exists(v) {
            return None;
        }
        let cell = crate::parser::vectors::boxed_cell_def(self.vars.tp(v), &self.data)?;
        let value = self.data.def(cell).attributes().first()?;
        (matches!(value.typedef.base(), Type::Tuple(_))
            || crate::parser::vectors::record_cell_value(&value.typedef, &self.data))
        .then_some(v)
    }

    /// Plan-22 phase 02d-iii.d — prepend cell allocation when a
    /// first-set assignment targets an uninitialised boxed-scalar
    /// local in the parent body.
    ///
    /// Context: phase 02d-iii.b's auto-deref wraps every read of
    /// a boxed-scalar local as `Call(OpGet<T>, [Var(v_nr),
    /// Int(0)])`.  When that shape lands on the LHS of an
    /// assignment, the existing `towards_set` →
    /// `call_to_set_op` machinery (parser/operators.rs:283)
    /// correctly maps `OpGet<T>` → `OpSet<T>` and yields
    /// `Call(OpSet<T>, [Var(v_nr), Int(0), rhs])`.  But for the
    /// FIRST set, `v_nr`'s slot holds an uninitialised DbRef —
    /// writing through it would crash the runtime.
    ///
    /// This helper detects that pattern and wraps the result in
    /// `Insert([v_set(v_nr, Null), OpDatabase(v_nr, cell_kt),
    /// result])` so the cell is allocated before the first
    /// write.  Marks `v_nr` as defined; subsequent writes hit
    /// the same OpSet directly without the prepend.
    ///
    /// CLOSURE-BODY case: when the LHS auto-deref's `inner` is
    /// NOT a `Var` (e.g. `get_field(closure, n_field)` for a
    /// captured boxed scalar), the helper is a no-op — the
    /// cell was already allocated by the parent's first-set,
    /// the closure record holds the shared DbRef, and the
    /// closure's write goes through that DbRef directly via the
    /// existing `Call(OpSet<T>, [get_field, Int(0), rhs])` IR.
    /// This is the missing-write-rewrite that 02d-iii.d delivers
    /// FOR FREE via 02d-iii.b's auto-deref + the existing
    /// `call_to_set_op` machinery.
    ///
    /// Dormant in production (02d-iii.a's flip is dormant — no
    /// variable carries `Reference(__cell_*, _)`).  Activates in
    /// 02d-iii.e.
    #[allow(
        dead_code,
        reason = "Helper invoked from tests; parse_assign_op hook activates with 02d-iii.e."
    )]
    pub(crate) fn maybe_prepend_cell_alloc(&mut self, result: Value, lhs: &Value) -> Value {
        let Some(v_nr) = self.extract_boxed_var_from_lhs(lhs) else {
            return result;
        };
        if !self.vars.exists(v_nr) {
            return result;
        }
        let tp = self.vars.tp(v_nr).clone();
        let Some(cell_d_nr) = crate::parser::vectors::boxed_cell_def(&tp, &self.data) else {
            return result;
        };
        if self.vars.is_defined(v_nr) {
            // Subsequent: cell already exists, no alloc needed.
            return result;
        }
        // First-set: prepend cell allocation.
        let op_db = self.data.def_nr("OpDatabase");
        if op_db == u32::MAX {
            return result;
        }
        let cell_kt = i32::from(self.data.def(cell_d_nr).known_type());
        self.vars.defined(v_nr);
        Value::Insert(vec![
            v_set(v_nr, Value::Null),
            Value::Call(op_db, vec![Value::Var(v_nr), Value::Int(cell_kt)]),
            result,
        ])
    }

    /// Plan-22 phase 02d-iii.c — build the rewrite IR for an
    /// assignment to a boxed-scalar local.  Returns `Some(IR)`
    /// when `var_nr`'s type is `Reference(__cell_<T>, _)` and
    /// the cell's value-field type is one of the supported
    /// primitives; `None` otherwise.
    ///
    /// Shapes:
    /// - **First assignment** (`!is_defined(var_nr)`):
    ///   `Insert([v_set(n, Null), OpDatabase(n, cell_kt),
    ///   OpSet<T>(Var(n), 0, rhs)])` — allocate a fresh cell
    ///   record + initialise the `value` field.  Mirrors the
    ///   pattern `parse_object` uses for struct literals
    ///   (objects.rs:1306-1361).
    /// - **Subsequent assignment** (`is_defined(var_nr)`):
    ///   `Call(OpSet<T>, [Var(n), Int(0), rhs])` — write the
    ///   `value` field of the existing cell.
    ///
    /// Op handling: only `=` is rewritten by this helper.
    /// Compound `+=` / `-=` / etc. need read + compute + write,
    /// which the parser already builds via
    /// `n = n + 1` lowering (the read side uses 02d-iii.b's
    /// auto-deref; the write hits this helper as a plain `=`).
    ///
    /// Boolean cells fall through to None — `OpSetByte` takes
    /// 4 args (ref, fld, min, val) instead of 3, and the
    /// boolean-to-byte conversion needs different IR.  Phase
    /// 02d-iii.e (or later) extends to boolean if needed.
    ///
    /// Dormant in production today (02d-iii.a's flip is dormant).
    /// 02d-iii.e activates the flip + this helper fires for real
    /// on every assignment to a boxed scalar.
    #[allow(
        dead_code,
        reason = "Helper invoked from tests; parse_assign_op hook activates with 02d-iii.e."
    )]
    pub(crate) fn boxed_scalar_assign_rewrite(
        &self,
        var_nr: u16,
        op: &str,
        rhs: Value,
    ) -> Option<Value> {
        if op != "=" || var_nr == u16::MAX || !self.vars.exists(var_nr) {
            return None;
        }
        let tp = self.vars.tp(var_nr).clone();
        let cell_d_nr = crate::parser::vectors::boxed_cell_def(&tp, &self.data)?;
        let value_attr = self.data.def(cell_d_nr).attributes().first()?;
        if value_attr.name != "value" {
            return None;
        }
        let op_set_d_nr = self.cell_value_set_op(cell_d_nr)?;
        if self.vars.is_defined(var_nr) {
            // Subsequent: write value field of existing cell.
            Some(Value::Call(
                op_set_d_nr,
                vec![Value::Var(var_nr), Value::Int(0), rhs],
            ))
        } else {
            // First-set: allocate cell + fill value field.
            self.boxed_cell_alloc_and_set(var_nr, cell_d_nr, rhs)
        }
    }

    /// The `OpSet<T>` that writes a `__cell_<T>`'s `value` field, or `None` for a
    /// cell whose payload type has no such op.
    ///
    /// Boolean is in the table because the working path emits `OpSetBoolean` for a
    /// boxed boolean local — this is the same op, read off that lowering rather
    /// than re-derived (the earlier "boolean needs a 4-arg `OpSetByte`" note
    /// described a different write path).
    /// The `OpSet<T>` a boxed capture's `value` field is written through — the write half of
    /// `@FR-L-CapWrite`, whose read half is `Parser::auto_deref_boxed_scalar`.
    fn cell_value_set_op(&self, cell_d_nr: u32) -> Option<u32> {
        let value_attr = self.data.def(cell_d_nr).attributes().first()?;
        if value_attr.name != "value" {
            return None;
        }
        // `.base()` for the same reason the read side peels: a nullable cell's `value` shares
        // its dense twin's storage, so it takes the same WRITE op.
        let op_set_name = match value_attr.typedef.base() {
            Type::Integer(_) => "OpSetInt",
            Type::Float => "OpSetFloat",
            Type::Single => "OpSetSingle",
            Type::Text(_) => "OpSetText",
            Type::Character => "OpSetCharacter",
            Type::Boolean => "OpSetBoolean",
            Type::Enum(_, false, _) => "OpSetEnum",
            _ => return None,
        };
        let d = self.data.def_nr(op_set_name);
        if d == u32::MAX { None } else { Some(d) }
    }

    /// Allocate a fresh `__cell_<T>` for `var_nr` and initialise its `value` field
    /// from `rhs` — the ONE home for "a boxed scalar comes into existence".
    ///
    /// Two callers need exactly this: the first assignment to a boxed local
    /// ([`Self::boxed_scalar_assign_rewrite`]), and the function-entry seed for a
    /// boxed scalar PARAMETER promoted to a shadow local (#685), which has no
    /// assignment of its own to hang the allocation on.
    pub(crate) fn boxed_cell_alloc_and_set(
        &self,
        var_nr: u16,
        cell_d_nr: u32,
        rhs: Value,
    ) -> Option<Value> {
        let op_set_d_nr = self.cell_value_set_op(cell_d_nr)?;
        let op_db_d_nr = self.data.def_nr("OpDatabase");
        if op_db_d_nr == u32::MAX {
            return None;
        }
        let cell_kt = i32::from(self.data.def(cell_d_nr).known_type());
        Some(Value::Insert(vec![
            v_set(var_nr, Value::Null),
            Value::Call(op_db_d_nr, vec![Value::Var(var_nr), Value::Int(cell_kt)]),
            Value::Call(op_set_d_nr, vec![Value::Var(var_nr), Value::Int(0), rhs]),
        ]))
    }

    /// Determine the variable number for an assignment target.
    /// For text `+=`, creates a unique temporary variable.
    ///
    /// `.base()` on the text test, because a `text?` accumulator appends exactly like a
    /// dense one (`@FR-N-Shape`) — the same reading `parse_assign_op_inner`'s routing already
    /// takes (@PLN25 slice (c)).  Spelled `Type::Text` here and `f_type.base()` there, the two
    /// disagreed about one notion: the router sent a nullable field's `+=` down the
    /// text-append path while this left it with no variable to append THROUGH, so
    /// `n.t += "cd"` on a `t: text?` field emitted `Set(65535, …)` and the scope pass
    /// asserted on it — an internal compiler error on both backends for an ordinary
    /// append to an ordinary field.
    pub(crate) fn assign_var_nr(
        &mut self,
        code: &mut Value,
        op: &str,
        f_type: &Type,
        parent_tp: &mut Type,
    ) -> u16 {
        if let Value::Var(v_nr) = *code {
            v_nr
        } else if extract_nested_tuple_lhs(code).is_some() {
            // A TUPLE ELEMENT keeps `u16::MAX` and takes the general path, whose
            // `towards_set` now has a `TuplePut` route for it.  Minting the text work variable
            // below put the append in a local that is never written back, so the statement
            // reached codegen with a variable naming no slot — SIGSEGV on the interpreter and
            // a compile error on `--native`.
            u16::MAX
        } else if op == "+=" && matches!(f_type.base(), Type::Text(_)) {
            // The temp holds what the field holds, NULL INCLUDED, so it is typed the way
            // the field is.  `--native` decides whether an append propagates a null from
            // the DESTINATION VARIABLE's static type, while the interpreter tests the value it finds at run time; typed dense, the
            // temp told native there was nothing to propagate and `n.t += "cd"` on a null
            // `text?` field appended onto the null sentinel — `"\0cd"`, reported non-null,
            // where the interpreter left the field null.  One notion, two spellings, and a
            // shape that only became reachable when the `+=` above stopped being an ICE.
            let tmp_tp = if f_type.link_nullable() {
                Type::Optional(Box::new(Type::Text(Deps::none())))
            } else {
                Type::Text(Deps::none())
            };
            let v = self.vars.unique("field", &tmp_tp, &mut self.lexer);
            *code = Value::Var(v);
            *parent_tp = Type::Null;
            v
        } else {
            u16::MAX
        }
    }

    /// Handle assignment into a `RefVar(Text)` target; returns true if handled.
    pub(crate) fn assign_refvar_text(
        &mut self,
        code: &mut Value,
        f_type: &Type,
        s_type: &Type,
        op: &str,
        var_nr: u16,
    ) -> bool {
        let Type::RefVar(t) = f_type.base() else {
            return false;
        };
        // A `&text?` parameter is the same text slot, nullable: `s += x` appends, and on a
        // null `s` it stays null (the local `text?`'s rule).  `base` peels the pointee's `?`.
        if !matches!(t.base(), Type::Text(_)) {
            return false;
        }
        self.append_to_text(code, op, var_nr, s_type);
        true
    }

    /// Does the call `code` name an argument in what its definition answers?
    fn may_answer_an_argument(&self, code: &Value) -> bool {
        matches!(code.unspan(), Value::Call(d, _) if {
            let def = self.data.def(*d);
            def.returned.depend().iter().any(|&a| {
                def.attributes.get(a as usize).is_some_and(|attr| !attr.hidden)
            })
        })
    }

    /// Is a `&` write-through's right-hand side a READ of another record — which the caller's
    /// binding must receive as a COPY (`@FR-B-Copy`, `@FR-B-Ref-Write`)?  Every spelling of one
    /// held in line or as an element: a field, a vector element (`OpGetVector`, `OpVectorRef`
    /// for a record element, the `!` unwrap's `OpGetVectorNullable`), a keyed element
    /// (`OpGetRecord` on a hash, a sorted or an index), an in-line optional field behind its
    /// tag test, and each of those under a `!` (`ncr`) or a `??` (`ncc`, whose fallback is
    /// copied as well: a copy of a value is that value).  Installed, any of them made the
    /// linked local NAME that record (`p = &l; p = v[0]!` aliased `l` to the element and
    /// released it twice).  Not an out-of-line child (`OpRefFromChildRec`): a link that walks
    /// a chain (`cur = cur.next`) or a front push repoints there, and a copy per step copied
    /// the whole list each time.
    /// A construction or a call's result is a store of its own, installed as it is.
    fn amp_rhs_is_place(&self, code: &Value) -> bool {
        match code.unspan() {
            Value::Call(d, _) => matches!(
                self.data.def(*d).name(),
                "OpGetField"
                    | "OpGetVector"
                    | "OpGetVectorNullable"
                    | "OpVectorRef"
                    | "OpGetRecord"
            ),
            Value::Block(bl) if bl.name == "ncr" || bl.name == "ncc" => {
                match bl.operators.first().map(Value::unspan) {
                    Some(Value::Set(_, subject)) => self.amp_rhs_is_place(subject),
                    _ => false,
                }
            }
            // An in-line optional field; one whose tag sits in an out-of-line child is the
            // chain step above in another spelling.
            Value::If(..) => code
                .variant_guarded_receiver(&self.data)
                .is_some_and(|recv| {
                    let mut child = false;
                    recv.walk(&mut |n| {
                        child |= matches!(n.unspan(), Value::Call(d, _)
                        if self.data.def(*d).name() == "OpRefFromChildRec");
                    });
                    !child && self.amp_rhs_is_place(recv)
                }),
            _ => false,
        }
    }

    /// Handle `out = <struct field>` where `out: &T` and `T` is a struct; returns true
    /// if handled.
    ///
    /// A `&` parameter is the callee's second way to hand a value back (the first is
    /// `return`), and a whole-binding write TRANSFERS a store to the caller, who then
    /// owns and frees it (@PLN87 P2.2).  A FIELD READ is not a store — it is a VIEW
    /// into the record that holds the field, so `out = ld.wl_world` published a pointer
    /// into a local the frame frees on the way out.  The caller kept reading it, and the
    /// next allocation landed on top: a four-chunk world became a one-chunk world with
    /// its edit clock running BACKWARDS, across a call that never touched its argument.
    /// `--interpret` reported the store as unfreed and faulted under
    /// `LOFT_POISON=1`; `--native` silently answered with whatever was allocated next.
    ///
    /// Publish an owned COPY instead — the same materialise-the-view move
    /// `materialize_view_return` makes for `return ld.wl_world`, which is why that
    /// direction was already safe and this one was not.  The copy is marked
    /// `skip_free`: the caller owns it now, exactly as it owns a fresh record built in
    /// place (`o = Obj{…}`), so freeing it here would orphan the caller's binding.
    pub(crate) fn assign_refvar_reference(
        &mut self,
        code: &mut Value,
        f_type: &Type,
        s_type: &Type,
        op: &str,
        var_nr: u16,
    ) -> bool {
        let Type::RefVar(inner) = f_type else {
            return false;
        };
        // C18 step 4 — the write is copied into the linked record (`towards_set`), straight from
        // the source: nothing is installed, so nothing is materialised for it.
        if var_nr != u16::MAX
            && (self.vars.is_argument(var_nr) || !self.written_into(var_nr))
            && self.param_writes_into(var_nr, s_type)
        {
            return false;
        }
        // The bind that declares a link to a heap PLACE made the variable the place's VIEW
        // (`b: &P = h.rec` IS `b = &h.rec`); that is the link, not a write through one.
        if var_nr != u16::MAX && !matches!(self.vars.tp(var_nr).base(), Type::RefVar(_)) {
            return false;
        }
        // A struct-ENUM is the same record shape one former over — `Type::Enum(_, true, _)` is
        // exactly what the write-back emitter's own allow-list names beside `Type::Reference`
        // — and it reached the identical defect: `x = o` left the caller aliasing the source
        // and, from a callee local, reading a freed record (loft#1303).  A PLAIN enum
        // (`Enum(_, false, _)`) is a byte with no store and is not here.
        // `base()` rather than the bare inner: @FR-L-Null gives `layout(τ) = layout(τ?)`, so a
        // `&S?` displaces a store exactly as its dense twin does.  It is the peel
        // `Type::is_amp_rebindable_heap` — the one home for *which heap kinds does the `&`
        // write-back repoint?* — already uses to answer the same question.
        let (td, is_senum) = match inner.base() {
            Type::Reference(td, _) => (*td, false),
            Type::Enum(td, true, _) => (*td, true),
            _ => return false,
        };
        let record_tp = |td: u32, deps: Deps| {
            if is_senum {
                Type::Enum(td, true, deps)
            } else {
                Type::Reference(td, deps)
            }
        };
        // A bare VARIABLE right-hand side needs the same materialisation as a field, and
        // for the same reason one level up: @FR-B-Copy makes a plain heap whole-value bind
        // a COPY, so the caller's binding must end up owning a store no live binding in
        // the callee still names.  Installing the source's own store instead gives one
        // store two owners — @FR-O-Owner — and which half breaks depends only on who else
        // holds it: a caller-reachable source (`x = o`) leaves the caller aliasing its own
        // argument and orphans the displaced store, while a callee-LOCAL one (`x = m`) is
        // freed at the callee's scope exit and the caller reads a freed store (loft#1303).
        // `x = x` is excluded: it would copy a store onto itself and free the original.
        //
        // For a `&` PARAMETER and a `&` LOCAL link alike.  A `&` bind that must LINK rather
        // than copy (`(B-Ref-Alias)`) has already been lowered when it reaches this function —
        // `q = &p` to `OpCreateStack(p)`, and `q = &b` with `b` itself a link to `OpVarRef(b)`
        // (`formal/binding.md` D-bind-41) — so a bare variable here is always the whole-value
        // write-through, which `@FR-B-Ref-Write` makes a copy into the linked record.  Left to
        // parameters only, a local link installed the source's own record and the two became one
        // (`formal/binding.md` D-bind-42).  The field arm above materialises a VIEW, which is right
        // for both.
        let bare_var_rhs = matches!(code.unspan(), Value::Var(rv) if *rv != var_nr);
        // `@FR-B-Copy` — a PLACE is copied whatever its spelling: an element read
        // (`out = args[1]!`, `out = h.items[1]!`) is the same view of another record a field
        // read is, and installed as it was, the caller's local named that record — it aliased
        // it, and its release freed the record's store under its owner.
        let place_rhs = if crate::keys::amp_field_only() {
            self.is_field(code)
        } else {
            self.amp_rhs_is_place(code)
        };
        // A call that may answer an argument hands back a store the caller's binding names
        // already.  Whether it does is known on the second pass, which mints the work-ref alone.
        let call_rhs = inner.is_optional()
            && !crate::env_once!(crate::keys::env_set("LOFT_NO_LINK_LENT_CALL_COPY"))
            && matches!(code.unspan(), Value::Call(d, _)
                if !self.data.def(*d).name().starts_with("Op"));
        if op != "="
            || !(place_rhs || bare_var_rhs || call_rhs)
            || (call_rhs && (self.first_pass || !self.may_answer_an_argument(code)))
        {
            return false;
        }
        // Keyed on the IR SHAPE, not on the right-hand side's deps: deps accumulate
        // while a body parses, so a deps test would mint the work-ref on pass 2 only
        // and shift every later `__ref_N` — the cross-pass divergence the H5 contract
        // catches.  A field read is a field read on both passes, and so is a bare var.
        let kt = self.data.def(td).known_type();
        let rec_tp = record_tp(td, Deps::none());
        let w = if call_rhs {
            self.vars.work_refs_p2(&rec_tp, &mut self.lexer)
        } else {
            self.vars.work_refs(&rec_tp, &mut self.lexer)
        };
        self.vars.set_skip_free(w);
        // (A link that turned out to link a link is written into, as above; the work ref is
        // minted all the same, for the first pass may have read the write before that bind.)
        if self.first_pass || (var_nr != u16::MAX && self.written_into(var_nr)) {
            return false;
        }
        let view = std::mem::replace(code, Value::Null);
        let tp = record_tp(td, Deps::frame1(w));
        *code = self.materialized_view(view, w, (kt, tp), s_type, inner.is_optional(), call_rhs);
        // @PLN130 — a NECESSARY copy that was nonetheless invisible: a program whose only
        // copies are these executes two record copies and `--report-copies` still answers
        // `none`. Being emitted into the IR is not the same as producing a user-facing row.
        crate::copy_manifest::record(
            &self.data,
            self.context,
            w,
            kt,
            crate::copy_manifest::Origin::ParserMaterialise,
        );
        false
    }

    /// The copy `assign_refvar_reference` hands over: `view`, of type `s_type`, in a record of its
    /// own, the work ref `w` of the record type `tp` (`kt` in the schema).  Where the place may be
    /// null (`nullable`) and the value is absent, `w` stays null (`@FR-B-Ref-Write`).  A value that
    /// runs code is held first, and what a call answers (`lent`) may be a fresh record, so its
    /// local owns it as any bind would.
    fn materialized_view(
        &mut self,
        view: Value,
        w: u16,
        (kt, tp): (u16, Type),
        s_type: &Type,
        nullable: bool,
        lent: bool,
    ) -> Value {
        let copy_d = self.data.def_nr("OpCopyRecord");
        let absent = nullable
            && s_type.is_optional()
            && !crate::env_once!(crate::keys::env_set("LOFT_NO_LINK_ABSENT_WRITE"));
        let mut ops = vec![v_set(w, Value::Null)];
        let source = if absent && !Self::reads_only_value(&self.data, &view) {
            let held = self.create_unique(
                "amp_src",
                &if lent {
                    s_type.without_deps()
                } else {
                    s_type.clone()
                },
            );
            self.vars.defined(held);
            if !lent {
                self.vars.set_skip_free(held);
            }
            ops.insert(0, v_set(held, view));
            Value::Var(held)
        } else {
            view
        };
        let make = [
            self.cl("OpDatabase", &[Value::Var(w), Value::Int(i32::from(kt))]),
            Value::Call(
                copy_d,
                vec![source.clone(), Value::Var(w), Value::Int(i32::from(kt))],
            ),
        ];
        let test = if absent {
            self.null_test(source, s_type, false)
        } else {
            None
        };
        match test {
            Some(is_null) => ops.push(v_if(
                is_null,
                Value::Null,
                v_block(make.to_vec(), Type::Void, "materialized_amp_fill"),
            )),
            None => ops.extend(make),
        }
        ops.push(Value::Var(w));
        v_block(ops, tp, "materialized_amp_field")
    }

    /// Materialise a `&`-KEYED-parameter write-back's right-hand side into its own store.
    ///
    /// Is `v` a `&T` parameter of a template, `T` a type variable?  Its whole write is
    /// deferred to each instance ([`Parser::TV_PARAM_SET`]), where [`Self::written_into`]
    /// answers with the instance's type (@C185, @PLN236 P3-D29).
    pub(crate) fn template_param_write(&self, v: u16) -> bool {
        self.vars.is_argument(v)
            && matches!(self.vars.tp(v).base(), Type::RefVar(inner)
                if matches!(inner.base(), Type::Reference(d, _) if self.data.is_type_var_placeholder(*d)))
            && !crate::env_once!(std::env::var_os("LOFT_NO_PARAM_WRITE_INTO").is_some())
    }

    /// C18 step 4, @C185, `@FR-F-ParamRef` — is a whole write to `v` written INTO the record its link
    /// names?  A `&R`, `&R?`, `&E` or `&E?` PARAMETER of a record or struct-enum type: its link
    /// names the caller's place (a variable, a field or an element stored in line, a link's
    /// source), and the write copies into it instead of swapping the parameter's handle.  A
    /// local link that links such a name, or any other link (`Function::links_a_link`), the same:
    /// the record is not this frame's to replace.  A collection keeps its own lowering.
    /// `LOFT_NO_PARAM_WRITE_INTO=1` answers no.
    pub(crate) fn written_into(&self, v: u16) -> bool {
        self.names_record_place(v)
            && (self.vars.is_argument(v)
                || (!matches!(self.vars.tp(v).base(), Type::RefVar(i) if i.is_optional())
                    && self.vars.links_a_link(v)))
    }

    /// Is `v` a `&` variable naming a place that holds a record or a struct-enum value, dense or
    /// nullable, which a whole write can copy into?
    pub(crate) fn names_record_place(&self, v: u16) -> bool {
        // A template's TYPE VARIABLE (`slot: &B.Item`) is no record yet: its instances take the
        // lowering the template chose, and an `integer` instance cannot take a record copy.
        let record = |tp: &Type| match tp.base() {
            Type::Reference(d, _) => !self.data.is_type_var_placeholder(*d),
            Type::Enum(_, true, _) => {
                !crate::env_once!(std::env::var_os("LOFT_NO_ENUM_NULLABLE_WRITE_INTO").is_some())
            }
            _ => false,
        };
        // A `&S?` of a struct held out of line is a SLOT link: its whole write is the slot's
        // own (`linked_tag_set`, @C182), which already lands in the place.
        matches!(self.vars.tp(v).base(), Type::RefVar(inner) if match &**inner {
            Type::Optional(rec) => {
                record(rec)
                    && self.data.slot_link_def(self.vars.tp(v)).is_none()
                    && !crate::env_once!(std::env::var_os("LOFT_NO_ENUM_NULLABLE_WRITE_INTO").is_some())
            }
            rec => record(rec),
        }) && !crate::env_once!(std::env::var_os("LOFT_NO_PARAM_WRITE_INTO").is_some())
    }

    /// Does `x = <a value of type src>` through parameter `v` write INTO its place?  As
    /// [`Self::written_into`], and for a `&R?` only a value that cannot be null: a
    /// nullable value may end the record, which the place's own release does (the swap).
    ///
    /// A link LOCAL to a tuple's `__tuple<…>` record the same: the linked local's release is that of
    /// the record it was built as (`ref_linked_tuple_locals`), so another one in its place is
    /// never released.
    pub(crate) fn param_writes_into(&self, v: u16, src: &Type) -> bool {
        (self.written_into(v) || self.links_tuple_record(v))
            && (!matches!(self.vars.tp(v), Type::RefVar(inner) if matches!(**inner, Type::Optional(_)))
                || !matches!(src, Type::Optional(_) | Type::Null))
    }

    fn links_tuple_record(&self, v: u16) -> bool {
        matches!(self.vars.tp(v).base(), Type::RefVar(inner)
            if matches!(**inner, Type::Reference(d, _)
                if self.data.def(d).name().starts_with("__tuple<")))
    }

    /// Is `var_nr` a keyed PLACE — a `&` link to a collection (`d = &x.h`) or a `&` keyed
    /// parameter — whose whole write replaces the place's contents, as a `&vector`'s does
    /// (`@FR-F-ParamRef`, `@FR-F-ParamHeap`)?  A plain parameter is never handed on to a `&`
    /// whole (`@FR-B-Ref-Source`), so the place is one the writing frame may replace.
    pub(crate) fn keyed_place(&self, var_nr: u16, f_type: &Type) -> bool {
        self.vars.is_amp_container_link(var_nr)
            || (var_nr != u16::MAX
                && self.vars.is_argument(var_nr)
                && matches!(f_type.base(), Type::RefVar(inner) if crate::parser::vectors::is_keyed(inner)))
    }

    /// `@FR-B-Copy`, `@FR-H-FreeTwice` — a keyed member a destructure binds is copied into the
    /// local's own store, as `a = t.0` copies it: the tuple it is read off releases the member
    /// itself.  `None` for any other member, and for a `&` place, whose write goes through.
    fn keyed_member_bind(&mut self, v_nr: u16, read: &Value, elem: &Type) -> Option<Value> {
        if self.first_pass
            || !crate::parser::vectors::is_keyed(elem.base())
            || !self.vars.exists(v_nr)
            || self.keyed_place(v_nr, elem)
            // `LOFT_NO_KEYED_MEMBER_COPY=1` (STORE_RECORDS.md § The checks) binds the raw member.
            || crate::env_once!(crate::keys::env_set("LOFT_NO_KEYED_MEMBER_COPY"))
        {
            return None;
        }
        let kt = self.keyed_type_id(elem)?;
        self.change_var_type(v_nr, &elem.without_deps());
        for d in self.vars.tp(v_nr).depend() {
            self.vars.make_independent(v_nr, d);
        }
        let mut ops: Vec<Value> = self.keyed_rebind_mint(v_nr, kt).into_iter().collect();
        ops.push(v_set(v_nr, Value::Null));
        ops.push(self.cl(
            "OpReplaceKeyed",
            &[read.clone(), Value::Var(v_nr), Value::Int(i32::from(kt))],
        ));
        Some(Value::Insert(ops))
    }

    /// Bind a destructured tuple element to `v_nr` as a value the binding OWNS,
    /// rather than as a view into the destructured buffer `tmp`.
    ///
    /// A tuple return wider than 8B arrives in a synthetic `__tuple<…>` record held
    /// by a work-ref belonging to the CALL SITE, so one site reuses one buffer.
    /// Reassigning that work-ref frees the store it named — and reassigning it is
    /// exactly what the next turn of a loop does, before the call it feeds.  A
    /// binding left pointing into the buffer therefore dangles from the second
    /// iteration on, in two shapes that are one defect: reading a freed store answers
    /// its cleared contents, so `(xs, n) = f(xs)` silently reports `len` 0 and a
    /// struct field 0 while `--native` answers correctly, and appending onto a record
    /// the arena has since recycled panics in `vector_append` (loft#941).
    ///
    /// P250 gave a `Reference` element a DEPENDENCY on `tmp` so scope analysis would
    /// not emit a second `OpFreeRef` for the binding.  That stops a double free, but a
    /// dependency cannot lengthen the buffer's life past the reassignment; the binding
    /// still outlives the record it was read from.  So copy it out — the same
    /// materialise-the-view move `return <field>` (#306) and `&out = <field>`
    /// already make, which is why those two directions were safe and this
    /// one was not.
    ///
    /// Value-typed elements (integer, boolean, …) are read by value and pass through
    /// untouched; only a record and a vector read back as a pointer into the buffer.
    ///
    /// Answers the whole assignment STATEMENT, not a value to assign: the allocation
    /// writes through `v_nr` itself, so wrapping it as `Set(v_nr, <block ending in
    /// v_nr>)` would make the binding its own initialiser — legal in the IR, but the
    /// native backend renders a first binding as `let mut var_v = <init>` and rustc
    /// rejects the `var_v` inside it.  A flat `Insert` is the shape
    /// [`Self::boxed_cell_alloc_and_set`] already uses for the same reason.
    fn materialize_tuple_element(
        &mut self,
        v_nr: u16,
        tmp: u16,
        elem: &Type,
        view: Value,
    ) -> Value {
        match elem {
            Type::Reference(td, _) => {
                let td = *td;
                let copy_d = self.data.def_nr("OpCopyRecord");
                if copy_d == u32::MAX {
                    // No copy op to reach for: fall back to P250's dependency, which
                    // at least stops scope analysis freeing the buffer's store a
                    // second time through the binding.  `def_nr` answers the same on
                    // both passes, so this arm cannot be a cross-pass difference.
                    self.vars.depend(v_nr, tmp);
                    return Value::Set(v_nr, Box::new(view));
                }
                // The copy is built into a compiler WORK-REF and the binding is then bound
                // to it — the shape a plain assignment into the same local already takes
                // (`m = Inner { … }` builds into `__ref_p2_N` and binds).  Minting through
                // the BINDING instead was loft#1557: `Set(v, Null)` is elided for a local
                // already in scope (`scopes::scan_set`, the deliberate in-place reuse a
                // `[]` / loop-buffer re-init wants), which leaves `OpDatabase(v, tp)` on a
                // local still holding a VIEW — and its reuse arm resets the store the view
                // points INTO.  Measured on `m = o.inner; (m, _x) = bump(m)`: `o`'s record
                // came back as a bare `Inner`, so `o.tag` read past its end (17179869184)
                // and `o.inner` took the copy; on an ELEMENT view the container grew a
                // second element instead.  The work-ref owns what it mints whatever the
                // binding holds, so the reuse arm is right for IT on every later turn.
                //
                // Allocated on BOTH passes: a slot taken on pass 2 alone renumbers every
                // later variable, which is the divergence the H5 contract catches.
                let w = self.vars.work_refs(elem, &mut self.lexer);
                if self.first_pass {
                    return Value::Set(v_nr, Box::new(view));
                }
                let kt = i32::from(self.data.def(td).known_type());
                Value::Insert(vec![
                    v_set(w, Value::Null),
                    self.cl("OpDatabase", &[Value::Var(w), Value::Int(kt)]),
                    Value::Call(copy_d, vec![view, Value::Var(w), Value::Int(kt)]),
                    Value::Set(v_nr, Box::new(Value::Var(w))),
                ])
            }
            Type::Vector(elm_tp, _) => {
                let elm_tp = (**elm_tp).clone();
                // `vector_db` gives `v_nr` its own backing store and repoints it there
                // (it is pass-2-only, and answers an empty list for a case that must
                // keep the caller's backing — an argument, a keyed local — where the
                // view is already not the buffer's).
                let mut ops = self.vector_db(&elm_tp, v_nr);
                if ops.is_empty() {
                    return Value::Set(v_nr, Box::new(view));
                }
                let rec_tp = Value::Int(self.append_elem_tp(&elm_tp));
                ops.push(self.cl("OpAppendVector", &[Value::Var(v_nr), view, rec_tp]));
                Value::Insert(ops)
            }
            // A list that may be absent is copied where it is there, and stays absent where not.
            Type::Optional(inner) if matches!(**inner, Type::Vector(..)) => {
                let mut read = view;
                if let Some(owned) = self.tuple_member_bound_copy(&mut read, elem) {
                    self.change_var_type(v_nr, &owned);
                }
                Value::Set(v_nr, Box::new(read))
            }
            _ => self.materialize_nested_tuple(v_nr, tmp, elem, view),
        }
    }

    /// Bind `v_nr` to a member that is itself a tuple: held once, and each of ITS heap members
    /// copied.  Any other member is bound as it is read.
    fn materialize_nested_tuple(&mut self, v_nr: u16, tmp: u16, elem: &Type, view: Value) -> Value {
        let Type::Tuple(elems) = elem.base() else {
            return v_set(v_nr, view);
        };
        if self.first_pass || elems.iter().all(|e| crate::data::is_scalar(e.base())) {
            return v_set(v_nr, view);
        }
        let held = self.create_unique("_tup_link", &elem.depending(tmp));
        self.vars.defined(held);
        let (copy, owned) = self.tuple_whole_bind_copy(held, elems);
        self.change_var_type(v_nr, &owned);
        Value::Insert(vec![v_set(held, view), v_set(v_nr, copy)])
    }

    /// Handle `v += expr` and `v = expr` where `v: &vector<T>`; returns true if handled.
    ///
    /// A `&` vector parameter shares the CALLER's store in place (`OpCreateStack` /
    /// `OpGetStackRef`), so there is no op that re-points it at a different store.
    /// `=` therefore means *replace what the caller sees*: clear the shared store and
    /// deep-copy the right-hand side back into it, which is exactly what the literal
    /// form (`v = [1, 2, 3]`, lowered by `create_vector`) already emits.  Every other
    /// right-hand side used to fall through to a plain `Set(v, …)` that codegen
    /// discarded — the write vanished with no diagnostic when some *other* statement
    /// kept the `&` alive, and was reported as "never modified" when it did not.
    ///
    /// NOTE: does NOT intercept `Value::Insert` / `Value::Block` — bracket-form
    /// literals and comprehensions are already handled by the Insert-expansion in
    /// `parse_block` → `OpFinishRecord`, and `create_vector` puts the `=` clear in
    /// front of them.
    pub(crate) fn assign_refvar_vector(
        &mut self,
        code: &mut Value,
        f_type: &Type,
        s_type: &Type,
        op: &str,
        var_nr: u16,
        link_bind: bool,
    ) -> bool {
        // A `&vector` PARAMETER, or an annotated `&vector` local, is `RefVar(Vector)`.  A local linked
        // by `c = &n` is a PLAIN vector sharing `n`'s store, registered in `amp_vector_locals`; its
        // `c = a` must refill that store the same way, or the link is rebound to a copy and the write
        // never reaches `n` (`formal/binding.md` D-bind-43).  Its `+=` already appends to the shared
        // store, so only `=` is taken for it.
        // `link_bind` is the statement that MAKES the link (`c = &n`): it registers `c` a moment
        // earlier in the same statement, and it is the share lowering's, not a write-through.
        let linked_local = op == "="
            && !link_bind
            && !self.first_pass
            && var_nr != u16::MAX
            && self
                .amp_vector_locals
                .contains(&(self.context, self.vars.name(var_nr).to_string()));
        // `@FR-O-Buffer` — and the function's own RETURN BUFFER, when it is a local the buffer
        // was renamed onto (a lambda's tail local, grown into the buffer on the first pass):
        // its store is the one the caller handed over, so `r = xs.map(…)` refills it.  Rebound,
        // the caller's store was dropped and the function answered the `map`'s own.  Only a
        // BLOCK whose value lives in a store it MINTS (a comprehension, a `map`: its
        // `OpDatabase`) builds a store of its own: a call, or a block whose value is a work ref
        // a call fills (`b(k) ?? return null`, renamed onto the buffer later), fills the
        // buffer, so clearing it after would empty it.
        let mints_its_value = || {
            let db = self.data.def_nr("OpDatabase");
            matches!(code.unspan(), Value::Block(b)
            if !b.result.depend().is_empty()
                && b.result.depend().iter().all(|&d| b.operators.iter().any(|o| matches!(
                    o.unspan(),
                    Value::Call(c, a) if *c == db
                        && a.first().is_some_and(|f| matches!(f.unspan(), Value::Var(v) if *v == d))
                ))))
        };
        let buffer_arg = op == "="
            && !link_bind
            && !self.first_pass
            && var_nr != u16::MAX
            && self.vars.is_argument(var_nr)
            && self.return_buffer().is_some_and(|(_, v)| v == var_nr)
            && mints_its_value()
            && !crate::env_once!(std::env::var_os("LOFT_NO_BUFFER_ARG_REFILL").is_some());
        // Through `base()` at both levels (`@FR-N-Shape`): a link to a `vector<T>?` is a link to
        // a vector, and its write replaces the source's contents as any `&τ` write does
        // (`(B-Ref-Write)`, `(B-Ref-Uniform)`; loft#1836 — it re-pointed the link at a copy).
        let elm_tp = match f_type.base() {
            Type::RefVar(inner) => match inner.base() {
                Type::Vector(elm_tp, _) => elm_tp.clone(),
                _ => return false,
            },
            Type::Vector(elm_tp, _) if linked_local || buffer_arg => elm_tp.clone(),
            _ => return false,
        };
        if op != "+=" && op != "=" {
            return false;
        }
        // In-place bracket literals (`Value::Insert`) and blocks that already constructed into
        // `var_nr` stay on the `create_vector` / `OpFinishRecord` path; a value-producing
        // `Value::Block` (an own-buffer comprehension, a staged literal, a `match`, a `??`, or a
        // slice) has not touched `var_nr` yet and must clear + refill the shared store instead of
        // re-pointing `var_nr` (`@FR-B-Ref-Write`).  A block that writes `var_nr` in a statement
        // and then answers a vector of its own (`v = { v = [9]; [4] }`, `v += { v.clear(); [4] }`)
        // is value-producing too: only a block whose value IS `var_nr` (its result borrows it, or
        // it answers none) was built into it.  Left as a plain `Set`, `v` pointed into the
        // block's store, freed at the function's end (@PLN236 P15-D3).
        // `LOFT_NO_AMP_BLOCK_VALUE=1` takes every block that writes `var_nr` as built into it.
        let built_into = |b: &crate::data::Block| {
            !crate::keys::amp_block_value_enabled()
                || !matches!(b.result.base(), Type::Vector(..) | Type::RefVar(_))
                || b.result.depend().contains(&var_nr)
        };
        if matches!(code, Value::Insert(_))
            || (matches!(code, Value::Block(b) if self.first_pass || built_into(b))
                && (self.first_pass || self.value_writes_into(code, &Value::Var(var_nr))))
        {
            return false;
        }
        // A non-vector right-hand side is a type error the general path reports; do not
        // lower it to a shape-mismatched `OpAppendVector` here.
        if op == "=" && !matches!(s_type.base(), Type::Vector(_, _) | Type::RefVar(_)) {
            return false;
        }
        if self.first_pass {
            return true;
        }
        // Narrow-aware element type (see `append_elem_tp`).
        let elm = (*elm_tp).clone();
        let rec_tp = self.append_elem_tp(&elm);
        if op == "+=" {
            *code = self.cl(
                "OpAppendVector",
                &[Value::Var(var_nr), code.clone(), Value::Int(rec_tp)],
            );
            return true;
        }
        // `v = v` replaces the store with itself: a no-op.  Emitting the clear would
        // wipe it and the append would then read an empty source.
        if matches!(code.unspan(), Value::Var(r) if *r == var_nr) {
            *code = Value::Insert(Vec::new());
            return true;
        }
        let fill = Self::vector_fill_op(
            Self::nullable_place(f_type) || Self::nullable_place(self.vars.tp(var_nr)),
        );
        let clear = self.cl("OpClearVector", &[Value::Var(var_nr)]);
        // The clear runs BEFORE the copy, so a right-hand side that reads `v` must be
        // materialised into its own store first.  Only a dep-free (owned) variable is
        // provably independent of `v`; a borrow (`w = v; v = w`) and any expression
        // (`v = tail(v)`) are not.  Same three-way split as the struct-field vector
        // replacement above, which is the same invariant one level down.
        // @FR-O-Proxy asks copy — the same aliasing question one level down, for a `&`-bound
        // vector rather than a struct field.  It chooses direct-append vs materialise.
        let owned_var_rhs = matches!(
            code.unspan(),
            Value::Var(rv) if self.vars.tp(*rv).depend().is_empty()
        );
        if owned_var_rhs {
            let append = self.cl(
                fill,
                &[Value::Var(var_nr), code.clone(), Value::Int(rec_tp)],
            );
            *code = Value::Insert(vec![clear, append]);
            return true;
        }
        let rhs_saved = code.clone();
        let dep_free_tp = Type::Vector(Box::new(elm), Deps::none());
        let tmp = self.create_unique("_refvec_rhs", &dep_free_tp);
        self.vars.defined(tmp);
        let mut ls = self.vector_db(&dep_free_tp.content(), tmp);
        ls.push(self.cl(fill, &[Value::Var(tmp), rhs_saved, Value::Int(rec_tp)]));
        ls.push(clear);
        ls.push(self.cl(
            fill,
            &[Value::Var(var_nr), Value::Var(tmp), Value::Int(rec_tp)],
        ));
        *code = Value::Insert(ls);
        true
    }

    /// The operator that fills a vector place just cleared.  A nullable place may be given an
    /// absent value (`@FR-B-Ref-Write`): the replace carries the absence into the slot, where an
    /// append to the cleared place leaves an empty vector.
    fn vector_fill_op(nullable: bool) -> &'static str {
        if nullable {
            "OpReplaceVector"
        } else {
            "OpAppendVector"
        }
    }

    /// Is the place `tp` names nullable — a `τ?`, or a `&` link to one?
    pub(crate) fn nullable_place(tp: &Type) -> bool {
        match tp {
            Type::Optional(_) => true,
            Type::RefVar(inner) => Self::nullable_place(inner),
            _ => false,
        }
    }

    /// loft#1540 — mark `view` value-const when `source` READS it out of a value-const place,
    /// and record what that place is, for the refusal.
    ///
    /// `Const-Value` makes a value read-only through its name, and plan 40's coherence rule 2
    /// says how far that reaches: *"reading a field/element of a `const` value yields a `const`
    /// view, so immutability can't be laundered by extracting a part"*.  A view is exactly a
    /// bind the rules make an ALIAS: a projection (`p = ps[0]`, `q = w.p`, `(B-View)`), a `&`
    /// link (`(B-Ref-Alias)`), and a loop variable over the value's elements
    /// (`bare_var_views`).  A plain bind of a whole variable COPIES (`(B-Copy)`) and a call's
    /// result is moved or copied into the local (`(O-Move)`), so neither is a view of anything:
    /// `v2 = ps; v2 += […]` and `a = pick(ps, i); a.x = 1` stay legal.  Only a record or a
    /// collection can be a view; a scalar or a `text` read out of one is its own copy.
    ///
    /// Marking the VIEW is what makes this one change rather than one per write route: every
    /// guard that refuses a write through a value-const name (`validate_write`,
    /// `const_write_blocked`, the closure capture, `#remove`) now refuses it through the view.
    pub(crate) fn mark_const_view(&mut self, view: u16, source: &Value, bare_var_views: bool) {
        // A `&` link is a view at EVERY type (`(B-Ref-Alias)`): a link to a scalar writes
        // through it, where a scalar read out of a value is the reader's own copy.
        let is_link = view != u16::MAX
            && self.vars.exists(view)
            && matches!(self.vars.tp(view).base(), Type::RefVar(_));
        if view == u16::MAX
            || !self.vars.exists(view)
            || !is_link
                && !matches!(
                    self.vars.tp(view).peel_link().base(),
                    Type::Reference(_, _)
                        | Type::Enum(_, true, _)
                        | Type::Vector(_, _)
                        | Type::Sorted(_, _, _)
                        | Type::Index(_, _, _)
                        | Type::Radix(_, _, _)
                        | Type::Trie(_, _, _)
                        | Type::Hash(_, _, _)
                )
        {
            return;
        }
        // `@FR-I-LoopWord` — a link to a loop word is refused where it is made; it is no view.
        if let (_, Some(root)) = self.const_view_root(source, bare_var_views)
            && self.vars.exists(root)
            && self.vars.is_loop_word(root)
        {
            return;
        }
        let Some(place) = self.const_view_place(source, bare_var_views) else {
            return;
        };
        self.vars.set_value_const(view);
        // A view of foreign data holds foreign data: its refusal is `@FR-Const-Foreign`'s, which
        // names no `const` the author never wrote.
        if let (_, Some(root)) = self.const_view_root(source, bare_var_views)
            && self.foreign_bound.contains(&(self.context, root))
        {
            self.foreign_bound.insert((self.context, view));
        }
        self.const_views.insert((self.context, view), place);
    }

    /// The node `source` arrives as, unwrapped, and the variable it reads out of, when it
    /// reads one — the root [`Self::const_view_place`] describes.
    fn const_view_root<'v>(
        &self,
        source: &'v Value,
        bare_var_views: bool,
    ) -> (&'v Value, Option<u16>) {
        let mut node = source.unspan();
        // The wrappers a right-hand side arrives in, and nothing else.
        loop {
            match node {
                Value::Insert(ops) if ops.len() == 1 => node = ops[0].unspan(),
                Value::Block(bl) if bl.operators.len() == 1 => node = bl.operators[0].unspan(),
                _ => break,
            }
        }
        let root = match node {
            Value::Var(v) if bare_var_views => Some(*v),
            Value::Call(d, args)
                if matches!(self.data.def(*d).name(), "OpCreateStack" | "OpVarRef") =>
            {
                match args.first().map(Value::unspan) {
                    Some(Value::Var(v)) => Some(*v),
                    _ => None,
                }
            }
            other => crate::use_analysis::view_source_place(&self.data, other).map(|(v, _)| v),
        };
        (node, root)
    }

    /// The value-const place `source` reads out of, described for a refusal, or `None` when it
    /// reads none — see [`Self::mark_const_view`] for which shapes count.
    pub(crate) fn const_view_place(&self, source: &Value, bare_var_views: bool) -> Option<String> {
        let (node, root) = self.const_view_root(source, bare_var_views);
        // `@FR-I-LoopWord` — a loop word handed to a `&` parameter or linked is a write too.
        if let Some(root) = root
            && self.vars.exists(root)
            && self.vars.is_loop_word(root)
        {
            return Some(format!(
                "`{}` (the loop's own state)",
                self.loop_word_spelling(root)
            ));
        }
        // `@FR-Const-Foreign` — data the program does not own: the author wrote no `const`.
        if let Some(root) = root
            && self.foreign_bound.contains(&(self.context, root))
        {
            return Some(format!(
                "'{}', data the program does not own",
                self.vars.written_name(root)
            ));
        }
        if let Some(root) = root
            && self.vars.exists(root)
            && self.vars.is_value_const(root)
        {
            if let Some(place) = self.const_views.get(&(self.context, root)) {
                return Some(place.clone());
            }
            let report = self.vars.const_report_var(root);
            return Some(format!(
                "{} '{}'",
                self.const_noun(report),
                self.vars.written_name(report)
            ));
        }
        // `@FR-Const-ScalarCollapse` — a by-value scalar has no interior distinct from its
        // binding, so binding-const freezes it as fully as value-const: a link to it or a `&`
        // argument of it is a write past the `const`.
        if let Some(root) = root
            && self.vars.exists(root)
            && self.vars.is_const_binding(root)
            && crate::data::is_scalar(self.vars.var_type(root))
        {
            let report = self.vars.const_report_var(root);
            return Some(format!(
                "{} '{}'",
                self.const_noun(report),
                self.vars.written_name(report)
            ));
        }
        self.frozen_through(node, true).map(|(field, value)| {
            // A capture is a field of the closure's record; the author wrote the captured name.
            if let Some((_, captured)) = field
                .strip_prefix("__closure_")
                .and_then(|rest| rest.split_once('.'))
            {
                format!("'{captured}', which the closure captured read-only,")
            } else if value {
                format!("value-const field '{field}'")
            } else {
                format!("const field '{field}'")
            }
        })
    }

    /// Reject a write that a `const` binding forbids, for a COMPONENT target.
    ///
    /// Enforces @FR-Const-Value where the mutation is *through* a name rather than *to*
    /// it — `p.x = …`, `p[i] = …`, `p.a.b = …` — by resolving the write back to its base
    /// binding.  The bare-variable case has no `Value::Var` target here and is
    /// `Parser::const_write_blocked`'s instead; between them the two cover every write.
    ///
    /// ⚠ Construction does NOT come through here (@FR-Const-ConstructExempt): a literal
    /// lowers via `Value::Insert`, so a const field is SET at construction rather than
    /// CHECKED there, and `T{ v: 1 }` is always admitted however `v` is qualified.
    pub(crate) fn validate_write(&mut self, to: &Value, parent_tp: &Type, op: &str) {
        // Value-const base-resolution.  `validate_write` fires only for
        // a COMPONENT write (`p.x = …`, `p[i] = …`, `p.a.b = …`; the whole-var case has
        // a `Value::Var` target and never reaches here), so any write whose base binding
        // is value-const is a mutation THROUGH a read-only value — reject it at the root.
        // A rebind of the binding itself (`p = other`) re-points the slot and is allowed;
        // it is a bare-`Var` write handled by `const_write_blocked`, not this path.
        if !self.first_pass {
            let base = lhs_base_var(to, &self.data);
            if base != u16::MAX && self.vars.is_value_const(base) {
                self.report_const_write(base);
            } else if let Some(frozen) = self.lhs_frozen_through(to) {
                // The write DEREFERENCES THROUGH a value-const field
                // (`s.v[i]=`, `s.v.x=`, deeper): its value is read-only at every depth.
                // A rebind/append of the field ITSELF (`s.v=` / `s.v+=`) is the outermost
                // node — not flagged here — and is decided by the leaf-field block below.
                // loft#1540 — a closure reaches a capture through its record (`__closure_N.x`),
                // and a capture of a read-only value is a value-const field of that record; the
                // author wrote the captured NAME, so that is what the message names.
                if let Some((_, captured)) = frozen
                    .strip_prefix("__closure_")
                    .and_then(|rest| rest.split_once('.'))
                {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot modify '{captured}' from a closure: the value it captures is \
                         read-only where '{captured}' is bound — change a local copy instead, or \
                         drop the `const` that makes it read-only"
                    );
                } else {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot modify value-const field '{}'; its value is read-only",
                        frozen
                    );
                }
            }
        }
        if let Value::Call(_, vars) = to.unspan()
            && vars.len() > 1
            && let Value::Int(pos) = vars[1].unspan()
        {
            let pos = *pos;
            let d_nr = self.data.type_def_nr(parent_tp);
            if d_nr != u32::MAX {
                let known = self.data.def(d_nr).known_type();
                // @PLN102 K1 — a `const` / value-const field is enforced identically whether it
                // lives on a struct (`Parts::Struct`) or an enum VARIANT (`Parts::EnumValue`).
                // The variant def's `attributes()[f_nr]` aligns with its `EnumValue` field order,
                // so the same const_field / value_const checks below apply unchanged.
                // A layout the database does not hold yet (the stdlib's own parse, before its
                // types are registered) has no const field to check.
                if known != u16::MAX
                    && let Some(Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
                        self.database.types.get(known as usize).map(|t| &t.parts)
                {
                    // @PLN102 K1 — name the owner accurately: an enum-variant owner is a
                    // "variant", a struct owner a "struct" (the struct wording is unchanged).
                    let owner_kind =
                        if self.data.def(d_nr).def_type() == crate::data::DefType::EnumValue {
                            "variant"
                        } else {
                            "struct"
                        };
                    // Owned names: the checks below report through `&mut self`.
                    let written: Vec<String> = fields
                        .iter()
                        .filter(|f| f.position == pos as u16)
                        .map(|f| f.name.clone())
                        .collect();
                    for name in written {
                        // The record's layout carries fields with no attribute of their own
                        // (a fn field's `<name>__closure_rec`), so a field's index there is
                        // not its attribute index: resolve it by name.
                        let f_nr = self.data.attr(d_nr, &name);
                        if f_nr == usize::MAX {
                            continue;
                        }
                        self.check_field_write(d_nr, f_nr, &name, owner_kind, op);
                    }
                }
            }
        }
    }

    /// The checks a write to one field of a record answers: a key field is not written (a record
    /// is made instead), a `const` field is write-once at construction, and a value-const field's
    /// value is read-only.  `field_name` is the field as the author spelled it, and `owner_kind`
    /// says whether it sits on a struct or an enum variant.
    fn check_field_write(
        &mut self,
        d_nr: u32,
        f_nr: usize,
        field_name: &str,
        owner_kind: &str,
        op: &str,
    ) {
        if !self.data.def(d_nr).attributes()[f_nr].mutable {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Cannot write to key field {}.{} create a record instead",
                self.data.def(d_nr).name(),
                field_name
            );
        } else if self.data.def(d_nr).attributes()[f_nr].const_field {
            // @PLN40 — a `const` field is write-once at construction.  The
            // constructor lowers via Value::Insert (a separate path that does
            // not reach here), so only a later write lands in this guard.
            // Reject a rebind of the whole value: `=` (any type) or a compound
            // op (`+=`) on a SCALAR.  ALLOW a compound op on a collection/text
            // field — that is an in-place append (contents mutation), consistent
            // with the already-allowed element write `t.v[0] = x`.
            // `@FR-N-Shape` — through `base()`: a `const v: text?` field
            // appends exactly as its dense twin does.
            let contents_append = op != "="
                && matches!(
                    self.data.def(d_nr).attributes()[f_nr].typedef.base(),
                    Type::Text(_)
                        | Type::Vector(_, _)
                        | Type::Sorted(_, _, _)
                        | Type::Index(_, _, _)
                        | Type::Radix(_, _, _)
                        | Type::Trie(_, _, _)
                        | Type::Hash(_, _, _)
                );
            if !contents_append {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot reassign const field '{}' of {} '{}' — const fields are write-once-at-construction",
                    field_name,
                    owner_kind,
                    self.data.def(d_nr).name()
                );
            }
        }
        // A value-const field (`v: const T`).  This is the
        // LEAF write to `s.v` itself.  Reject a contents mutation (a compound
        // op `+=` append) while ALLOWING a rebind (`=`) that re-points the
        // slot.  A by-value SCALAR collapses (no interior distinct from its
        // binding), so value-const freezes it fully — reject `=` too.  Writes
        // THROUGH the field (`s.v[i]=`, `s.v.x=`) are inner derefs already
        // rejected by `lhs_frozen_through` above.  Independent `if` (not
        // `else`): it COMPOSES with `const_field` so `const v: const T` is
        // fully frozen — const_field blocks the rebind, value_const the append.
        if self.data.def(d_nr).attributes()[f_nr].value_const {
            // `@FR-Const-ScalarCollapse` — every by-value scalar, the plain
            // enum included: `is_scalar` is the one home for which types.
            let collapses = crate::data::is_scalar(&self.data.def(d_nr).attributes()[f_nr].typedef);
            if op != "=" || collapses {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot mutate value-const field '{}' of {} '{}' — its value is read-only (rebind with '=' to re-point, or drop 'const')",
                    field_name,
                    owner_kind,
                    self.data.def(d_nr).name()
                );
            }
        }
    }

    /// Walk a COMPONENT write's LHS access chain from the base
    /// variable toward the leaf, tracking each node's type, and return the name of the
    /// first value-const FIELD the chain DEREFERENCES THROUGH (an inner step — the
    /// field has a further field-get or an index applied to it: `s.v[i]=`, `s.v.x=`,
    /// `s.v[i].x=`).  Such a write mutates a read-only value and must be rejected.
    ///
    /// The OUTERMOST node is the write TARGET itself, not a dereference, so it is
    /// deliberately skipped: a rebind `s.v = other` re-points the slot (allowed) and a
    /// leaf append `s.v += …` is an op-distinguished contents mutation handled at the
    /// leaf-field block below.  Base-variable value-const (`p.x=` where `p` is a
    /// value-const binding) is handled by the base-resolution block in `validate_write`.
    ///
    /// Read-only.  INERT until wired into `validate_write` (Step 3).  The type-tracking
    /// mirrors the leaf block's `parent_tp`→`known_type`→`Parts::Struct` field lookup,
    /// but applied at every node so an inner field's `value_const` is reachable.
    fn lhs_frozen_through(&self, to: &Value) -> Option<String> {
        self.frozen_through(to, false).map(|(field, _)| field)
    }

    /// [`Self::lhs_frozen_through`], with `include_leaf` also counting the OUTERMOST field.  A
    /// READ of `w.ps` where the field `ps` is value-const hands out that field's value, so a
    /// view bound from it is read-only (loft#1540); a WRITE to `w.ps` itself is the slot's own
    /// rebind or append, which the leaf-field block in `validate_write` decides.
    fn frozen_through(&self, to: &Value, include_leaf: bool) -> Option<(String, bool)> {
        if self.first_pass {
            return None;
        }
        // Collect the chain outermost→base by following `args[0]` (as `lhs_base_var`).
        let mut nodes: Vec<&Value> = Vec::new();
        let mut cur = to.unspan();
        while let Value::Call(_, args) = cur {
            if args.is_empty() {
                break;
            }
            nodes.push(cur);
            cur = args[0].unspan();
        }
        let Value::Var(base) = cur else {
            return None;
        };
        if !self.vars.exists(*base) {
            return None;
        }
        // Walk base→leaf, interpreting each node by the CURRENT type: a struct expects a
        // field-get (its `Int(pos)` names the field), a collection expects an index.
        let mut cur_type = self.vars.var_type(*base).clone();
        nodes.reverse();
        let n = nodes.len();
        for (i, node) in nodes.iter().enumerate() {
            let is_leaf = i + 1 == n;
            let Value::Call(_, args) = node.unspan() else {
                return None;
            };
            match cur_type.base() {
                Type::Reference(d_nr, _) => {
                    let d_nr = *d_nr;
                    let Some(Value::Int(pos)) = args.get(1).map(Value::unspan) else {
                        return None;
                    };
                    let known = self.data.def(d_nr).known_type();
                    if known == u16::MAX {
                        return None;
                    }
                    // @PLN102 K1 — a value-const field is read-only through whether it lives on a
                    // struct or an enum variant; walk both `Parts::Struct` and `Parts::EnumValue`.
                    let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
                        &self.database.types[known as usize].parts
                    else {
                        return None;
                    };
                    let field = fields.iter().find(|f| f.position == *pos as u16)?;
                    // By name: a layout field need not have an attribute (`<f>__closure_rec`).
                    let attr = self
                        .data
                        .def(d_nr)
                        .attributes()
                        .get(self.data.attr(d_nr, &field.name))?;
                    if (include_leaf || !is_leaf) && attr.value_const {
                        return Some((
                            format!("{}.{}", self.data.def(d_nr).name(), attr.name),
                            true,
                        ));
                    }
                    // `@FR-Const-ScalarCollapse` — a binding-const SCALAR leaf is frozen as
                    // fully: read out as a view (a `&` link, a `&` argument), it is read-only.
                    if include_leaf
                        && is_leaf
                        && attr.const_field
                        && crate::data::is_scalar(&attr.typedef)
                    {
                        return Some((
                            format!("{}.{}", self.data.def(d_nr).name(), attr.name),
                            false,
                        ));
                    }
                    cur_type = attr.typedef.clone();
                }
                Type::Vector(_, _)
                | Type::Sorted(_, _, _)
                | Type::Index(_, _, _)
                | Type::Radix(_, _, _)
                | Type::Trie(_, _, _)
                | Type::Hash(_, _, _) => {
                    cur_type = cur_type.content();
                }
                _ => return None,
            }
        }
        None
    }

    /// Materialise an iterator (e.g. `v[a..b]` slice) into a vector variable.
    /// Promotes the LHS variable to `Vector<elm_tp>` and builds a loop that appends
    /// each element in-place.
    /// @PLN174 F4a — the subject and the clamped-bound variables of a SLICE iterator, read
    /// off its prelude: the `slice_len` variable is bound from `OpLengthVector(subject)`,
    /// and `slice_lo` / `slice_hi` are the clamps.  `None` for any other iterator, and for a
    /// reversed slice, which the block copy would read forward.
    fn slice_plan(&self, init: &Value) -> Option<(Value, u16, u16)> {
        let Value::Insert(stmts) = init.unspan() else {
            return None;
        };
        // `(Slice-Value)`: the block copy and the element walk are the same value only for a
        // FORWARD slice.  A reversed one (`v[rev(a..b)]`, as its builder recorded it in
        // `slice_cursors` under the walk's index, the prelude's last write) keeps the walk,
        // which reads the elements in the order `rev` gives them.
        if let Some(Value::Set(iv, _)) = stmts.last().map(Value::unspan)
            && self
                .slice_cursors
                .get(&(self.context, *iv))
                .is_some_and(|spec| spec.rev)
        {
            return None;
        }
        let len_nr = self.data.def_nr("OpLengthVector");
        let mut subject = None;
        let mut lo = None;
        let mut hi = None;
        for st in stmts {
            let Value::Set(v, rhs) = st.unspan() else {
                continue;
            };
            let name = self.vars.name(*v).trim_start_matches('_');
            if name.starts_with("slice_len")
                && let Value::Call(d, args) = rhs.unspan()
                && *d == len_nr
                && let Some(data) = args.first()
            {
                subject = Some(data.clone());
            } else if name.starts_with("slice_lo") {
                lo = Some(*v);
            } else if name.starts_with("slice_hi") {
                hi = Some(*v);
            }
        }
        Some((subject?, lo?, hi?))
    }

    /// The `_slice_null` flag a slice prelude sets when one of its nullable bounds is null
    /// (`Parser::parse_in_range_body`), or `None` for a slice whose bounds cannot be.
    fn slice_null_flag(&self, init: &Value) -> Option<u16> {
        let Value::Insert(stmts) = init.unspan() else {
            return None;
        };
        stmts.iter().find_map(|st| match st.unspan() {
            Value::Set(v, _)
                if self
                    .vars
                    .name(*v)
                    .trim_start_matches('_')
                    .starts_with("slice_null") =>
            {
                Some(*v)
            }
            _ => None,
        })
    }

    /// `@FR-H-Stride` — are an item's bytes all there is of it, so a range is copied in one
    /// block?  A scalar's are, and so is the number a list keeps of a function.
    fn copied_as_bytes(elm_tp: &Type) -> bool {
        crate::data::is_scalar(elm_tp) || matches!(elm_tp.base(), Type::Function(..))
    }

    /// The block-copy form of a scalar-element slice bound to `var_nr` (@PLN174 F4a): the
    /// slice prelude `init` (the clamped bounds), then ONE `OpSliceVector` from `subject`
    /// over `lo_var..hi_var` into the local — the statements `materialize_iterator` puts
    /// in place of its per-element loop.
    fn slice_copy_form(
        &mut self,
        init: Value,
        elm_tp: &Type,
        var_nr: u16,
        elm_var: u16,
        op: &str,
        (subject, lo_var, hi_var): (Value, u16, u16),
    ) -> Value {
        let row = Value::Int(self.append_elem_tp(elm_tp));
        let needs_db = self.vector_needs_db_at_bind(var_nr, elm_tp);
        let mut stmts = Vec::new();
        if op == "=" && !needs_db {
            stmts.push(self.cl("OpClearVector", &[Value::Var(var_nr)]));
        }
        stmts.push(init);
        // @PLN174 F4b — a bind whose backing is the local's OWN store may take a VIEW of a
        // foreign source (`OpSliceView`, which locks that store); an append, an argument
        // or a field keeps the copy, since their store holds more than this vector.
        let owns_backing = needs_db || self.owns_vdb_backing(var_nr);
        let slice_op = if op == "=" && owns_backing {
            "OpSliceView"
        } else {
            "OpSliceVector"
        };
        stmts.push(self.cl(
            slice_op,
            &[
                Value::Var(var_nr),
                subject,
                Value::Var(lo_var),
                Value::Var(hi_var),
                row,
            ],
        ));
        if needs_db {
            let db = self.insert_new(var_nr, elm_var, elm_tp, &mut stmts);
            self.vars.depend(var_nr, db);
        }
        Value::Insert(stmts)
    }

    /// Is `var`'s backing store its own `__vdb_N` — a store that holds nothing but this
    /// vector, so a view may lock it (@PLN174 F4b)?  An argument's backing is the caller's
    /// and may be a field's store; a keyed or linked local's holds more than one vector.
    fn owns_vdb_backing(&self, var: u16) -> bool {
        if self.vars.is_argument(var) {
            return false;
        }
        let deps = self.vars.tp(var).depend();
        deps.len() == 1 && self.vars.label(deps[0]).starts_with("__vdb_")
    }

    /// Append one element `src` to the vector `var_nr` as a fresh record `elm_var`: the
    /// `OpNewRecord` / write / `OpFinishRecord` triple, with the write the ELEMENT TYPE needs —
    /// a `vector<T>` element deep-copied (`OpCopyRecord`), a type variable in the shape each
    /// monomorph re-lowers, a narrow integer at its own width, anything else through
    /// `set_field`.  The one home for that choice: the comprehension and the `match` stream
    /// buffer both append through it.
    pub(crate) fn append_element_ops(
        &mut self,
        var_nr: u16,
        elm_tp: &Type,
        elm_var: u16,
        src: Value,
    ) -> Vec<Value> {
        // `@C182` — a link-word element is appended as an absent slot, filled as a `τ?` field.
        if let Some(kt) = self.link_word_elem_kt(elm_tp) {
            let (push, field) = self.link_word_push(&Value::Var(var_nr), kt);
            let set = self.out_of_line_set(field, kt, &src);
            return vec![push, set];
        }
        let elm_tp = elm_tp.clone();
        let ed_nr = self.data.type_def_nr(&elm_tp);
        let fld = Value::Int(i32::from(u16::MAX));
        let mut ops = Vec::new();
        let container_id = Value::Int(i32::from(self.vector_of(&elm_tp)));
        let element_id = Value::Int(i32::from(
            self.data
                .vector_element_type(&elm_tp, &mut self.database)
                .unwrap_or(u16::MAX),
        ));
        ops.push(v_set(
            elm_var,
            self.cl(
                "OpNewRecord",
                &[Value::Var(var_nr), container_id.clone(), fld.clone()],
            ),
        ));
        // A `vector<T>` element is an AGGREGATE — deep-copy the whole element into the fresh
        // record (as the struct/Reference case does).  `set_field(ed_nr, f_nr=MAX, …)` PEELS
        // `vector<τ>` to its inner `τ` and emits a scalar `OpSetInt4`, storing the element's
        // 12-byte vector DbRef as a 4-byte int — SIGSEGV on interpret, a compile error on native.
        // `OpCopyRecord` recurses through nesting.  Scalar / struct elements keep set_field.
        // @FR-N-Shape: asked of the peeled element, so `vector<vector<T>?>` slices copy too
        // — an absent element stays absent through the copy.
        if matches!(elm_tp.base(), Type::Vector(_, _)) {
            ops.push(self.cl("OpCopyRecord", &[src, Value::Var(elm_var), element_id]));
        } else if matches!(elm_tp.base(), Type::Function(..)) {
            // The element holds the function's number (`fn_ref_slot_dnr`), as a literal's does.
            ops.push(self.fn_element_put(Value::Var(elm_var), Value::Int(0), &src, &elm_tp));
        } else if self.is_type_var_element(&elm_tp) {
            // @FR-G-Mono — a TYPE VARIABLE's element is written in the shape the append
            // `v += [x]` writes it (`OpCopyRecord(src, elm, row)` on the fresh element),
            // which each monomorph re-lowers at its concrete element type
            // (`rewrite_vector_write_triplets`).  `set_field` below wraps the destination
            // in a field read the rewrite does not match, so every scalar instance kept a
            // RECORD copy of its integer: `dst += v[i..j]` inside a generic wrote into the
            // constant store on the interpreter and a compile error on native.
            let row = i32::from(self.data.def(ed_nr).known_type())
                | i32::from(crate::keys::COPY_FRESH_DEST);
            ops.push(self.cl("OpCopyRecord", &[src, Value::Var(elm_var), Value::Int(row)]));
        } else if let Some(op) = self.narrow_elm_set(&elm_tp, elm_var, &src) {
            // #624 — a narrow element needs the WIDTH-matched store op; `set_field`
            // below peels to the wide `OpSetInt`, whose 8-byte write covers eight
            // 1-byte element slots at once.  Shared with the `+=` append site.
            ops.push(op);
        } else {
            ops.push(self.set_field(ed_nr, usize::MAX, 0, Value::Var(elm_var), src));
        }
        ops.push(self.cl(
            "OpFinishRecord",
            &[Value::Var(var_nr), Value::Var(elm_var), container_id, fld],
        ));
        ops
    }

    /// `@FR-L-CapOne` — `a = if c { fwd } else { fn(q) { q + k } }`: give the lambda an arm
    /// answers a name of its own, as `oth = fn(q) { q + k }` before the branch would, so a
    /// lambda that captures `a` can capture every closure the branch chose from
    /// ([`Self::capture_chosen_closures`]).
    fn name_arm_closures(&mut self, code: &mut Value, var: u16) {
        if !crate::keys::chosen_closure_capture() {
            return;
        }
        let value = match code {
            Value::Set(v, value) if *v == var => &mut **value,
            Value::Insert(ops) => match ops.iter_mut().find_map(|op| match op {
                Value::Set(v, value) if *v == var => Some(&mut **value),
                _ => None,
            }) {
                Some(value) => value,
                None => return,
            },
            _ => return,
        };
        // Which assignment of `var` this is, the same on both passes: a call has no name to spell
        // its answer's from.
        let at = format!(
            "{}:{}",
            self.vars.name(var),
            self.vars.fn_sources(var).map_or(0, |s| s.binds)
        );
        self.rename_arm_locals(value, false, &at, &mut 0);
        let named = answers_a_name(value);
        let mut arms = Vec::new();
        if !unnamed_arm_closures(value, &self.vars, &self.data, false, &mut arms) {
            return;
        }
        // Where every arm is a call, `var` is the one name of each answer.
        if !named && arms.iter().all(|(_, lambda)| lambda.is_none()) {
            return;
        }
        let mut unset = Vec::new();
        for (nr, (arm, lambda)) in arms.into_iter().enumerate() {
            let tp = match arm.unspan() {
                Value::Block(bl) => bl.result.clone(),
                _ => self.vars.tp(var).clone(),
            };
            // One of the program's names to every pass, for it holds a closure the program wrote,
            // with a spelling no program can write: the lambda's own, the same on both passes.
            let spelling = match lambda {
                Some(d) => format!("arm closure {}", self.data.def(d).name),
                None => format!("arm closure {at}:{nr}"),
            };
            let name = self.vars.add_variable(
                crate::variables::VarName::written(&spelling),
                &tp,
                &mut self.lexer,
            );
            self.vars.defined(name);
            unset.push(v_set(name, Value::Null));
            self.vars.note_fn_lambda(name, lambda);
            self.vars.note_fn_sources(
                name,
                crate::variables::FnSources {
                    unnamed: true,
                    made: lambda.into_iter().collect(),
                    opaque: lambda.is_none(),
                    ..Default::default()
                },
            );
            let closure = std::mem::replace(arm, Value::Null);
            *arm = v_block(
                vec![v_set(name, closure), Value::Var(name)],
                tp,
                "arm closure",
            );
        }
        // Another arm leaves the name unset, and the lambda that captures it reads it.
        if !unset.is_empty() {
            unset.push(std::mem::replace(code, Value::Null));
            *code = Value::Insert(unset);
        }
    }

    /// `@FR-L-CapOne` — `a = if c { fwd } else { oth = made(3); oth }`: `oth` ends with its arm, so
    /// no lambda after the branch can name it.  In the arm it takes the name
    /// [`Self::name_arm_closures`] gives a call's closure there.
    fn rename_arm_locals(&mut self, value: &mut Value, in_arm: bool, at: &str, nr: &mut u32) {
        match value.unspan_mut() {
            Value::If(_, t, f) => {
                self.rename_arm_locals(t, true, at, nr);
                self.rename_arm_locals(f, true, at, nr);
                return;
            }
            Value::Block(bl) if bl.operators.len() > 1 && in_arm => {}
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.rename_arm_locals(last, in_arm, at, nr);
                }
                return;
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.rename_arm_locals(last, in_arm, at, nr);
                }
                return;
            }
            _ => return,
        }
        let Value::Block(bl) = value.unspan_mut() else {
            return;
        };
        let Some(Value::Var(w)) = bl.operators.last().map(Value::unspan) else {
            return;
        };
        let w = *w;
        let mut binds = 0;
        let mut own = true;
        value.walk(&mut |n| {
            if let Value::Set(v, given) = n
                && *v == w
            {
                binds += 1;
                own = own
                    && (assigned_fn_ref(n, w).is_some()
                        || crate::scopes::answers_own_closure(given, &self.vars, &self.data));
            }
        });
        if binds != 1
            || !own
            || self.vars.is_captured(w)
            || !self.binding_ended_in(&self.vars, self.context, w)
        {
            return;
        }
        let spelling = format!("arm closure of {at}:{nr}");
        *nr += 1;
        let tp = self.vars.tp(w).clone();
        let name = self.vars.add_variable(
            crate::variables::VarName::written(&spelling),
            &tp,
            &mut self.lexer,
        );
        self.vars.defined(name);
        self.vars.restore_mentions(name, self.vars.save_mentions(w));
        self.vars
            .note_fn_lambda(name, self.vars.fn_lambda_of(w).filter(|&d| d != u32::MAX));
        let made = self.vars.fn_lambda_of(w).filter(|&d| d != u32::MAX);
        self.vars.note_fn_sources(
            name,
            crate::variables::FnSources {
                unnamed: true,
                made: made.into_iter().collect(),
                opaque: made.is_none(),
                ..Default::default()
            },
        );
        value.renumber_frame_var(w, name);
    }

    /// Is `code` an assignment [`Self::keep_in_own_arm`] writes arm by arm?  Not where `var` may hold
    /// the closure of another name: an arm's release of what it held would release that one's.
    pub(super) fn keeps_in_own_arm(&self, code: &Value, var: u16) -> bool {
        let mut given = crate::variables::FnSources::default();
        assigned_fn_sources(code, var, &self.data, &mut given);
        super::given_closure::has_own_arm(code, var)
            && given.named.iter().all(|&n| n == var)
            && !self.vars.is_argument(var)
            && self
                .vars
                .fn_sources(var)
                .is_some_and(|s| s.named.is_empty())
    }

    /// Note what the assignment `code` gives the fn local `var` (`bind`: by `=`).
    pub(super) fn note_assigned_closure(&mut self, code: &Value, var: u16, bind: bool) {
        let mut given = crate::variables::FnSources::default();
        assigned_fn_sources(code, var, &self.data, &mut given);
        if bind {
            self.name_displaced_closure(var, &given);
        }
        self.vars.note_fn_sources(var, given);
    }

    /// `@FR-L-CapOne` — `fwd = made(1); if c { fwd = oth; }`: from here on `fwd` may hold either
    /// closure, and a lambda that captures it captures both, each under a name that holds it on
    /// every run.  The first one gets such a name here; where a lambda takes it, it is bound ahead
    /// of `fwd` (`scopes::held_answer`).
    fn name_displaced_closure(&mut self, var: u16, given: &crate::variables::FnSources) {
        if !crate::keys::chosen_closure_capture()
            || given.unnamed
            || given.named.iter().all(|&n| n == var)
            || self.vars.is_argument(var)
            || !self
                .vars
                .fn_sources(var)
                .is_some_and(|s| s.unnamed && s.binds == 1 && s.named.is_empty())
        {
            return;
        }
        let spelling = format!("arm closure first {}", self.vars.name(var));
        let tp = self.vars.tp(var).clone();
        let name = self.vars.add_variable(
            crate::variables::VarName::written(&spelling),
            &tp,
            &mut self.lexer,
        );
        self.vars.defined(name);
        self.vars
            .note_fn_lambda(name, self.vars.fn_lambda_of(var).filter(|&d| d != u32::MAX));
        self.vars.name_first_closure(var, name);
    }

    pub(crate) fn materialize_iterator(
        &mut self,
        code: &mut Value,
        s_type: &Type,
        to: &Value,
        lhs_parent_tp: &Type,
        var_nr: u16,
        op: &str,
    ) {
        let Type::Iterator(elm_tp, ..) = s_type.clone() else {
            unreachable!()
        };
        let elm_tp = *elm_tp;
        let vec_tp = Type::Vector(Box::new(elm_tp.clone()), Deps::none());
        // A slice with a nullable bound may be ABSENT (`@FR-N-Store`, loft#2306): the local is
        // `vector<T>?`, and where the prelude's `_slice_null` says a bound was null it is left
        // pointing at an absent slot instead of a copy.
        let null_flag = match code.unspan() {
            Value::Iter(_, init, _, _) => self.slice_null_flag(init),
            _ => None,
        };
        let bind_tp = if null_flag.is_some() {
            Type::optional(vec_tp.clone())
        } else {
            vec_tp.clone()
        };
        self.change_var(to, &bind_tp);
        if !self.first_pass
            && let Value::Iter(_, init, next, _) = code.clone()
            && matches!(*next, Value::Block(_))
        {
            let elm_var = self.unique_elm_var(lhs_parent_tp, &elm_tp, var_nr);
            let for_var = self.create_unique("slice_elm", &elm_tp);
            // The per-element source is `for_var = next`, a READ of `subject[i]`.  `for_var`
            // carries the read's borrow-dep on the subject (`ref(T)["v"]`), so the free-analysis
            // treats it as BORROWED — never freeing it — and native emits a borrow (no owned
            // copy).  The element is materialised ONCE, by `set_field` deep-copying it into the
            // fresh `elm_var` record.  (Historically an intermediate `comp_var = for_var` sat
            // between the read and the copy; the `= for_var` assignment DROPPED the borrow-dep,
            // so `comp_var` typed as a plain `ref(T)` looked OWNED: the free-analysis emitted
            // `OpFreeRef(comp_var)` — a harmless no-op for an inline struct, but for a STRUCT-ENUM
            // (whose read DEREFERENCES the record pointer) it freed the subject's OWN record,
            // corrupting it on any later read of the same range.  That was an interpret-only
            // miscompile of `v[lo..hi]` on struct-enum vectors; native kept its owned copy so it
            // did not corrupt but paid a redundant copy+free.  Copying `for_var` directly keeps
            // the borrow-dep and removes both faults.)
            // @PLN174 F4a — a SCALAR element kind copies its span in one block
            // (`OpSliceVector`): the prelude names the subject (the `slice_len` read) and the
            // clamped bounds (`slice_lo`, `slice_hi`), and the loop below is the form kept
            // for a heap, struct, type-variable or linked element.  `LOFT_NO_SLICE_COPY=1`
            // keeps the loop everywhere — the A/B.
            let bulk = crate::env_once!(std::env::var_os("LOFT_NO_SLICE_COPY").is_none());
            if bulk
                && Self::copied_as_bytes(&elm_tp)
                && !self.is_type_var_element(&elm_tp)
                && let Some(plan) = self.slice_plan(&init)
            {
                let prelude = (*init).clone();
                *code = self.slice_copy_form(*init, &elm_tp, var_nr, elm_var, op, plan);
                if let Some(flag) = null_flag {
                    self.absent_unless(code, &prelude, flag, &elm_tp, var_nr);
                }
                return;
            }
            let for_next = v_set(for_var, *next);
            let mut lp = vec![for_next];
            // Two DIFFERENT types, one per role — sharing one id here is what let
            // the slice stride differently from the `s += [a[i]]` append it must
            // agree with:
            //   * `OpNewRecord` / `OpFinishRecord` take the CONTAINER being appended
            //     to and stride its slots by that type's content size, so they need
            //     `vector<elm_tp>`;
            //   * `OpCopyRecord` deep-copies ONE element record, so it needs the
            //     ELEMENT type itself.
            // Both come from the shared resolver, so a narrow element (#624 —
            // `u8`/`u16`/4-byte subtypes pack at 1/2/4 bytes, not the wide integer
            // row) and a nested `vector<T>` element (#553 — a 4-byte handle row)
            // land on the same ids the append uses.
            lp.extend(self.append_element_ops(var_nr, &elm_tp, elm_var, Value::Var(for_var)));
            let needs_db = self.vector_needs_db_at_bind(var_nr, &elm_tp);
            let mut stmts = Vec::new();
            if op == "=" && !needs_db {
                stmts.push(self.cl("OpClearVector", &[Value::Var(var_nr)]));
            }
            let prelude = (*init).clone();
            stmts.push(*init);
            // #493 — null-init the transient accumulator BEFORE the loop.  The
            // slice iterator's exhaustion branch frees the accumulator
            // (`OpFreeText(for_var)`), which on an EMPTY slice (loop body never
            // runs) would otherwise hit an uninitialised frame slot: garbage
            // DbRef under a normal build, a first-Set self-reference + free_text
            // double-free assert under debug-assertions.  Only text carries the
            // free; the null-init also makes the loop's `for_var = next` a
            // reassignment (text replace), not a self-referencing first-Set.
            if matches!(elm_tp, Type::Text(_)) {
                stmts.push(v_set(for_var, Value::Text(String::new())));
            }
            stmts.push(v_loop(lp, "Slice materialise"));
            if needs_db {
                let db = self.insert_new(var_nr, elm_var, &elm_tp, &mut stmts);
                self.vars.depend(var_nr, db);
            }
            *code = Value::Insert(stmts);
            if let Some(flag) = null_flag {
                self.absent_unless(code, &prelude, flag, &elm_tp, var_nr);
            }
        }
    }

    /// [`Self::materialize_iterator`]'s absent form: `code` is the built copy, whose statements
    /// hold the slice prelude `init` whole; everything after it — the copy — runs only where
    /// `flag` says no bound was null, and otherwise the local takes a backing of its own with
    /// an ABSENT slot (`vector_db_init`, the one home of a null vector local).
    fn absent_unless(
        &mut self,
        code: &mut Value,
        init: &Value,
        flag: u16,
        elm_tp: &Type,
        var_nr: u16,
    ) {
        let Value::Insert(stmts) = code else {
            return;
        };
        let Some(at) = stmts.iter().position(|st| st == init) else {
            return;
        };
        let copy = stmts.split_off(at + 1);
        #[allow(clippy::cast_possible_wrap)]
        let absent = crate::keys::DbRef::ABSENT_REC as i32;
        // The local names one of two backings — the copy's, or this absent one — so it borrows
        // both: `vector_db_init`'s `depend` REPLACES the list, and a backing the local no
        // longer names is one the free analysis may release while the local still reads it.
        let held = self.vars.tp(var_nr).depend();
        let absent_form = self.vector_db_init(elm_tp, var_nr, absent, false);
        let mut both = held;
        for d in self.vars.tp(var_nr).depend() {
            if !both.contains(&d) {
                both.push(d);
            }
        }
        let tp = self.vars.tp(var_nr).with_deps(&Deps::frame(both));
        self.vars.set_type(var_nr, tp);
        stmts.push(v_if(
            Value::Var(flag),
            Value::Insert(absent_form),
            Value::Insert(copy),
        ));
    }
}

/// The callee half of "the buffer IS the place", with the foreign-exit clause — the body of
/// [`Parser::callee_buffer_exits`], over the program's definitions alone so a pass after the
/// parser asks the same rule (@PLN239 P1 S5): `None` where the callee may not be placed,
/// `Some(false)` where every exit answers the buffer, `Some(true)` where some exit instead
/// answers a store the caller never owns.  A body `final_body` does not admit — one the walk
/// asking has not finished — declines, chained callees included.
pub(crate) fn buffer_exits(
    data: &crate::data::Data,
    database: &crate::database::Stores,
    d_nr: u32,
    active: &mut Vec<u32>,
    final_body: &dyn Fn(u32) -> bool,
) -> Option<bool> {
    data.trace_row_read(d_nr, "code", "buffer_exits");
    if active.contains(&d_nr) || !final_body(d_nr) {
        return None;
    }
    // A callee placed from its header answers as its body did (@PLN249 B10).
    if let Some(answer) = crate::scopes::placed_fact(data, d_nr, crate::scopes::FACT_BUFFER_EXITS) {
        return match answer {
            Some("fills") => Some(false),
            Some("exits") => Some(true),
            _ => None,
        };
    }
    let callee = data.def(d_nr);
    let callee_body = data.body(d_nr);
    let cvars = &callee_body.variables;
    let mint = data.def_nr("OpDatabase");
    if callee_body.code.any_node(&mut |n| {
        matches!(n, Value::Call(d, a) if *d == mint
            && matches!(a.first().map(Value::unspan), Some(Value::Var(w)) if cvars.is_argument(*w))
            && !matches!(a.get(1).map(Value::unspan),
                Some(Value::Int(tp)) if u16::try_from(*tp).is_ok_and(|tp| database.is_vector_wrapper(tp))))
    }) {
        return None;
    }
    let buf = callee
        .hidden_return_buffer_attr()
        .and_then(|i| callee.attributes().get(i))
        .map(|a| cvars.var(a.var_name()))
        .filter(|&v| v != u16::MAX)?;
    let Value::Block(body) = callee_body.code.unspan() else {
        return None;
    };
    let mut assigns: std::collections::HashMap<u16, Vec<&Value>> = std::collections::HashMap::new();
    let mut exits: Vec<&Value> = Vec::new();
    callee_body.code.any_node(&mut |n| {
        match n {
            Value::Set(v, val) => assigns.entry(*v).or_default().push(val),
            Value::Return(e) => exits.push(e),
            _ => {}
        }
        false
    });
    if let Some(tail) = body.operators.last()
        && !matches!(tail.unspan(), Value::Return(_))
    {
        exits.push(tail);
    }
    active.push(d_nr);
    let mut cx = BufferExits {
        data,
        database,
        vars: cvars,
        buf,
        assigns: &assigns,
        seen: Vec::new(),
        active,
        final_body,
    };
    let mut foreign = false;
    let mut placed = !exits.is_empty();
    for e in &exits {
        match cx.exit_kind(e) {
            Some(f) => foreign |= f,
            None => placed = false,
        }
        if !placed {
            break;
        }
    }
    active.pop();
    // `LOFT_NO_PLACE_FOREIGN_EXIT` declines the foreign-exit clause, as before it existed.
    (placed && (!foreign || crate::keys::place_foreign_exit_enabled())).then_some(foreign)
}

/// The exit walk of [`buffer_exits`]: does a value answer the buffer?  An exit answers it as
/// the buffer variable, a local every assignment of which answers it, the field view
/// `OpGetField(buf, 0, …)`, a block or both arms of an `if` that do, or a CHAIN call handed the
/// buffer to a callee every exit of which answers its own (`Some(false)`, the strict form: a
/// cycle declines).
struct BufferExits<'a> {
    data: &'a crate::data::Data,
    database: &'a crate::database::Stores,
    vars: &'a crate::variables::Function,
    buf: u16,
    assigns: &'a std::collections::HashMap<u16, Vec<&'a Value>>,
    seen: Vec<u16>,
    active: &'a mut Vec<u32>,
    final_body: &'a dyn Fn(u32) -> bool,
}

impl BufferExits<'_> {
    /// `Some(false)` — the exit answers the buffer; `Some(true)` — it may answer a store the
    /// caller never owns instead ([`Self::foreign`]); `None` — anything else.
    fn exit_kind(&mut self, v: &Value) -> Option<bool> {
        if self.answers(v) {
            return Some(false);
        }
        match v.unspan() {
            Value::Return(e) => self.exit_kind(e),
            Value::Block(b) => b.operators.last().and_then(|last| self.exit_kind(last)),
            Value::Insert(ls) => ls.last().and_then(|last| self.exit_kind(last)),
            Value::If(_, then, other) => {
                let a = self.exit_kind(then)?;
                let b = self.exit_kind(other)?;
                Some(a || b)
            }
            _ => self.foreign(v).then_some(true),
        }
    }

    /// A store the caller never owns: a global constant, a parameter other than the buffer,
    /// a field of either, or a local every assignment of which is one.
    fn foreign(&mut self, v: &Value) -> bool {
        match v.unspan() {
            Value::Var(x) if *x == self.buf => false,
            Value::Var(x) if self.vars.is_argument(*x) => true,
            Value::Var(x) => {
                if self.seen.contains(x) {
                    return false;
                }
                let Some(vals) = self.assigns.get(x) else {
                    return false;
                };
                self.seen.push(*x);
                let all = vals.iter().all(|val| self.foreign(val));
                self.seen.pop();
                all
            }
            Value::Call(d, args) => match self.data.def(*d).name.as_str() {
                "OpConstRef" => true,
                "OpGetField" => args.first().is_some_and(|a| self.foreign(a)),
                _ => false,
            },
            _ => false,
        }
    }

    fn answers(&mut self, v: &Value) -> bool {
        match v.unspan() {
            Value::Var(x) if *x == self.buf => true,
            Value::Var(x) => {
                if self.seen.contains(x) {
                    return false;
                }
                let Some(vals) = self.assigns.get(x) else {
                    return false;
                };
                self.seen.push(*x);
                let all = vals.iter().all(|val| self.answers(val));
                self.seen.pop();
                all
            }
            Value::Return(e) => self.answers(e),
            Value::Block(b) => b.operators.last().is_some_and(|last| self.answers(last)),
            Value::Insert(ls) => ls.last().is_some_and(|last| self.answers(last)),
            Value::If(_, then, other) => self.answers(then) && self.answers(other),
            Value::Call(d, args) => {
                let def = self.data.def(*d);
                if def.name == "OpGetField" {
                    matches!(args.get(1).map(Value::unspan), Some(Value::Int(0)))
                        && args.first().is_some_and(|a| self.answers(a))
                } else if def.name.starts_with("n_") {
                    // The argument in the callee's return-buffer slot: the work buffers
                    // `patch_callers_in` appends after it come last once every body is read,
                    // and the answer must not depend on whether they are there yet.
                    def.hidden_return_buffer_attr()
                        .and_then(|i| args.get(i))
                        .is_some_and(|a| self.answers(a))
                        && buffer_exits(self.data, self.database, *d, self.active, self.final_body)
                            == Some(false)
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}

/// `LOFT_FRESH_BIND_OWNER_BESIDE_GUARDED=1` (STORE_RECORDS.md § The checks): `own_fresh_binds`
/// gives a work-ref owner to a local that already owns what it names through a guarded backing
/// — the re-free the store records must then report.
fn fresh_bind_owner_beside_guarded() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LOFT_FRESH_BIND_OWNER_BESIDE_GUARDED").is_ok_and(|v| v != "0")
    })
}

/// `LOFT_NO_REPR_KEEPS_DEPS=1` (STORE_RECORDS.md § The checks): a value converted into a
/// declared local's representation takes the bare declared type, dropping what it borrows —
/// the wrong free the store records must then report.
fn repr_keeps_deps_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_REPR_KEEPS_DEPS").is_some())
}

/// `LOFT_NO_VALUE_CALL_OWNER=1` (STORE_RECORDS.md § The checks): `own_fresh_binds` gives no
/// owner to a call through a function value, so a local that borrows elsewhere holds the
/// answer by a bare pointer — the leak the store records must then report.
fn value_call_owner_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_VALUE_CALL_OWNER").is_some())
}

/// `LOFT_FRESH_BIND_BESIDE_BUFFER=1` (STORE_RECORDS.md § The checks): `own_fresh_binds` gives a
/// work-ref owner to a call's result even where the call delivers into a hidden buffer — the
/// re-free the store records must then report.
fn fresh_bind_beside_buffer() -> bool {
    crate::env_once!(std::env::var_os("LOFT_FRESH_BIND_BESIDE_BUFFER").is_some())
}

/// `LOFT_NO_LINK_NEVER_FREE=1` (STORE_RECORDS.md § The checks): a `&` link to a collection may
/// be freed as an owner — the re-free the store records must then report.
fn link_never_free_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_LINK_NEVER_FREE").is_some())
}

/// The read a `nullable_slot_read` block stashes into its temp before testing that temp's
/// tag, or `None` for any other value.
pub(super) fn stashed_slot_read(v: &Value) -> Option<&Value> {
    let Value::Block(bl) = v.unspan() else {
        return None;
    };
    if bl.name != "nullable_slot_read" {
        return None;
    }
    match bl.operators.first()?.unspan() {
        Value::Set(_, read) => Some(read),
        _ => None,
    }
}

/// The definition of the function value `var` is assigned in `code`: the `FnRef` the assigned
/// value ends in, through the blocks and inserts an assignment's lowering wraps it in.  `None`
/// for any other value — a call, a branch, a variable — whose function is a run-time fact, so
/// a caller reading it as "no one known lambda" is never wrong, only less precise.
fn assigned_fn_ref(code: &Value, var: u16) -> Option<u32> {
    fn tail(v: &Value) -> Option<u32> {
        match v.unspan() {
            Value::FnRef(d, _, _) => u32::try_from(*d).ok(),
            Value::Block(bl) => bl.operators.last().and_then(tail),
            _ => None,
        }
    }
    match code.unspan() {
        Value::Set(v, value) if *v == var => tail(value),
        Value::Insert(ops) => ops.iter().find_map(|op| assigned_fn_ref(op, var)),
        Value::Block(bl) => bl.operators.iter().find_map(|op| assigned_fn_ref(op, var)),
        _ => None,
    }
}

/// The closures with no name that `v` answers in an arm of a branch: a capturing lambda literal,
/// with its definition, and a call whose closure is the caller's.  Answers whether every arm has a
/// name then: a call that may answer a closure it was handed has none.
fn unnamed_arm_closures<'a>(
    v: &'a mut Value,
    vars: &crate::variables::Function,
    data: &crate::data::Data,
    in_arm: bool,
    out: &mut Vec<(&'a mut Value, Option<u32>)>,
) -> bool {
    // The first pass has the definition's number alone where the second builds the record.
    let made = |v: &Value| {
        let (Value::FnRef(d, _, _) | Value::Int(d)) = v.unspan() else {
            return None;
        };
        u32::try_from(*d).ok().filter(|&d| d < data.definitions())
    };
    let literal = match v.unspan() {
        // The record's build: the statements that fill it, then the closure.
        Value::Block(bl) => bl
            .operators
            .last()
            .filter(|last| matches!(last.unspan(), Value::FnRef(..)))
            .and_then(made),
        n => made(n),
    };
    if let Some(d) = literal {
        if in_arm && data.def(d).closure_record() != u32::MAX {
            out.push((v, Some(d)));
        }
        return true;
    }
    if in_arm
        && !crate::keys::displaced_closure_release_off()
        && crate::scopes::answers_own_closure(v, vars, data)
    {
        out.push((v, None));
        return true;
    }
    match v.unspan_mut() {
        Value::If(_, t, f) => {
            let then = unnamed_arm_closures(t, vars, data, true, out);
            unnamed_arm_closures(f, vars, data, true, out) && then
        }
        Value::Block(bl) => bl
            .operators
            .last_mut()
            .is_none_or(|last| unnamed_arm_closures(last, vars, data, in_arm, out)),
        Value::Insert(ops) => ops
            .last_mut()
            .is_none_or(|last| unnamed_arm_closures(last, vars, data, in_arm, out)),
        Value::Var(_) | Value::Null => true,
        _ => false,
    }
}

/// Is a variable one of the values `v` answers?
fn answers_a_name(v: &Value) -> bool {
    match v.unspan() {
        Value::Var(_) => true,
        Value::If(_, t, f) => answers_a_name(t) || answers_a_name(f),
        Value::Block(bl) => bl.operators.last().is_some_and(answers_a_name),
        Value::Insert(ops) => ops.last().is_some_and(answers_a_name),
        _ => false,
    }
}

/// What `var` may be assigned in `code`, one entry per arm of a branch.
fn assigned_fn_sources(
    code: &Value,
    var: u16,
    data: &crate::data::Data,
    out: &mut crate::variables::FnSources,
) {
    fn tail(v: &Value, data: &crate::data::Data, out: &mut crate::variables::FnSources) {
        let captures = |d: i64| {
            u32::try_from(d)
                .is_ok_and(|d| d < data.definitions() && data.def(d).closure_record() != u32::MAX)
        };
        match v.unspan() {
            Value::Var(w) => out.named.push(*w),
            Value::If(_, t, f) => {
                tail(t, data, out);
                tail(f, data, out);
            }
            Value::Block(bl) if !bl.operators.is_empty() => {
                tail(&bl.operators[bl.operators.len() - 1], data, out);
            }
            Value::Insert(ops) if !ops.is_empty() => tail(&ops[ops.len() - 1], data, out),
            Value::Null => {}
            Value::Int(d) | Value::FnRef(d, _, _) if *d >= 0 => {
                out.made.push(*d as u32);
                if captures(i64::from(*d)) {
                    out.unnamed = true;
                } else {
                    out.plain = true;
                }
            }
            _ => {
                out.unnamed = true;
                out.opaque = true;
            }
        }
    }
    match code.unspan() {
        Value::Set(v, value) if *v == var => tail(value, data, out),
        Value::Insert(ops) => {
            for op in ops {
                assigned_fn_sources(op, var, data, out);
            }
        }
        Value::Block(bl) => {
            for op in &bl.operators {
                assigned_fn_sources(op, var, data, out);
            }
        }
        _ => {}
    }
}

/// The type a place holds: a `&` parameter's referent, any other type itself.
fn place_type(tp: &Type) -> &Type {
    match tp.base() {
        Type::RefVar(inner) => inner,
        _ => tp,
    }
}

/// Does the statement `op` clear a member of a linked group: an `OpClearKeyed`, or one under the
/// tag test that picks the variant ([`Parser::group_clear`])?
fn resets_a_member(op: &Value, clear_keyed: u32) -> bool {
    match op.unspan() {
        Value::Call(d, _) => *d == clear_keyed,
        Value::If(_, then, other) => {
            resets_a_member(then, clear_keyed) || resets_a_member(other, clear_keyed)
        }
        Value::Insert(ops) => ops.iter().any(|o| resets_a_member(o, clear_keyed)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::inline_ref_set_in;
    use crate::data::{Block, Type, Value};

    /// Deep nesting must neither overflow the stack nor change the answer.
    #[test]
    fn inline_ref_set_in_deep_nesting_is_safe() {
        let mut v: Value = Value::Null;
        for _ in 0..1100 {
            v = Value::Block(Box::new(Block {
                name: "",
                operators: vec![v],
                result: Type::Void,
                scope: 0,
                var_size: 0,
            }));
        }
        assert!(!inline_ref_set_in(&v, 0), "no Set node anywhere");
        let mut w: Value = Value::Set(7, Box::new(Value::Null));
        for _ in 0..1100 {
            w = Value::Block(Box::new(Block {
                name: "",
                operators: vec![w],
                result: Type::Void,
                scope: 0,
                var_size: 0,
            }));
        }
        assert!(inline_ref_set_in(&w, 7), "deeply nested Set must be found");
    }
}
