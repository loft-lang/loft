// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): which self-calls sit in tail position, and whether a frame can be reused by a jump

//! `@FR-R-TailSelf`'s PREDICATE — the one answer to "does this function call itself in tail
//! position, and can its frame be reused by a jump?" — asked twice: by the parser, which
//! REFUSES a frame it cannot reuse (@C155, `definitions.rs`, on the source shape), and by the
//! rewrite (`opt::tail_self`, on the lowered shape), so that what compiles is exactly what
//! jumps.  It reads both shapes: a `return`'s value, an `if` arm's or a block's value in that
//! position, the last statement of a void body, and the value written to a DELIVERY PLACE — a
//! compiler temporary (`__ret_N`, the join's `__ref_p2_N` and `___ret_join_N`, the hidden
//! `&text` buffer `___acc_N`) before the releases and the `return` of it.  Here, below the
//! parser in the crate's layers, because the parser may not name the optimiser.

use crate::data::{Data, Definition, Type, Value, is_scalar};
use crate::lexer::Position;
use crate::variables::Function;

/// `LOFT_NO_TAIL_SELF=1` switches the whole rule off — the jump AND the parser's refusal — so a
/// tail-recursive program can be bisected as the plain call.
pub(crate) fn off() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_TAIL_SELF").is_ok_and(|v| v != "0"))
}

/// The declared parameters, as variable numbers: the definition's attributes that are not
/// hidden, in order.  A hidden attribute is a buffer a lowering added after the signature (a
/// promoted text local, a return buffer, an apart vector), and the table's own `argument` flag
/// marks those too, so neither is the test for "a parameter the call binds".
pub(crate) fn declared_params(def: &Definition) -> Vec<u16> {
    def.attributes()
        .iter()
        .enumerate()
        .filter(|(_, a)| !a.hidden)
        .map(|(i, _)| i as u16)
        .collect()
}

/// Can this frame be reused by a jump?  The one predicate for the parser's refusal (@C155,
/// `definitions.rs`, on the source shape) and for this pass (on the lowered one): a result
/// that is a scalar, nothing, a text, a store-held value or a tuple of scalars and store-held
/// values (the kinds the scope pass delivers through a temporary or a buffer); no `&` local; every argument a tail self-call hands to a
/// parameter held in a store is a pointer the frame does not own (a parameter or a projection
/// of one), a text or `&` parameter only itself (a parameter is never rebound,
/// `@FR-F-ParamNoAssign`), a parameter the frame holds a copy of only that copy, by every
/// tail call (`held_copy`); no generator, `parallel` block or closure in the body.  A local may be held in a store — the
/// jump releases it.  `params` is `declared_params`' list.  `Err` names what blocks it, with
/// the variable and its type, for the refusal's text.
pub(crate) fn admit_frame(
    vars: &Function,
    result: &Type,
    code: &Value,
    data: &Data,
    params: &[u16],
    d: u32,
) -> Result<(), String> {
    admit_frame_at(vars, result, code, data, params, d).map_err(|(_, _, why)| why)
}

/// [`admit_frame`] with the CLAUSE that refused beside its text: what the decline census counts.
pub(crate) fn admit_frame_clause(
    vars: &Function,
    result: &Type,
    code: &Value,
    data: &Data,
    params: &[u16],
    d: u32,
) -> Result<(), (&'static str, String)> {
    admit_frame_at(vars, result, code, data, params, d).map_err(|(_, clause, why)| (clause, why))
}

/// [`admit_frame`] with WHERE it was refused: the self-call whose argument blocks the jump,
/// or `None` for a reason the whole frame carries (its result, a `&` local, a rebound
/// parameter, a generator).  The refusal is reported at that call, because its text names
/// that call's argument — reported at another tail call, it told the author to write what
/// that call already wrote.
pub(crate) fn admit_frame_at(
    vars: &Function,
    result: &Type,
    code: &Value,
    data: &Data,
    params: &[u16],
    d: u32,
) -> Result<(), (Option<Position>, &'static str, String)> {
    // A tuple of such values is delivered by value as each of them is: the IR's value
    // records (`src/value_record.rs`) answer one from a function whose source returns a record.
    let by_value = |t: &Type| is_scalar(t) || crate::data::is_dbref(t.base());
    let delivered = by_value(result)
        || matches!(result.base(), Type::Void | Type::Null | Type::Text(_))
        || matches!(result.base(), Type::Tuple(es) if es.iter().all(by_value));
    if !delivered {
        return Err((
            None,
            "a result the jump cannot deliver",
            format!(
                "its result is a `{}`, which the jump cannot yet deliver",
                result.source_name(data)
            ),
        ));
    }
    // A `&` LOCAL has no raw pointer move; the hidden `&text` buffer of a text result is an
    // argument (hidden, so not a declared parameter) and the delivery place, not a local.
    for v in 0..vars.count() {
        if matches!(vars.tp(v).base(), Type::RefVar(_)) && !vars.is_argument(v) {
            return Err((
                None,
                "a local that is a `&` reference",
                format!("local `{}` is a `&` reference", vars.name(v)),
            ));
        }
    }
    let calls = tail_calls(code, d, vars, data);
    for call in &calls {
        for (i, &p) in params.iter().enumerate() {
            let tp = vars.tp(p);
            if is_scalar(tp) {
                continue;
            }
            let Some(arg) = call.args.get(i) else {
                continue;
            };
            let identity = matches!(arg.unspan(), Value::Var(q) if *q == p);
            if identity {
                continue;
            }
            // The refusal is about this ARGUMENT, so it stands on the argument when it has a
            // position of its own; the call's position is the token after its `(`.
            let at = arg.span_pos().copied().or(call.at);
            if let Some(refused) = copy_refusal(vars, params, &calls, p, arg, data) {
                return Err((at, refused.0, refused.1));
            }
            if copy_of(vars, p, arg).is_some() {
                continue;
            }
            // A text and a `&` parameter have no raw pointer move in the bytecode (a text's
            // assignment owns, a `&` assignment writes through), so they pass through only
            // as themselves.
            if !crate::data::is_dbref_slot(tp.base()) {
                return Err((
                    at,
                    "a text or `&` parameter not passed through as itself",
                    format!(
                        "parameter `{}` (a `{}`) can only be passed through as itself here",
                        vars.name(p),
                        tp.source_name(data)
                    ),
                ));
            }
            if !borrows_from_params(arg, params, code, data) {
                return Err((
                    at,
                    "an argument that makes a value the frame would own",
                    format!(
                        "the call's argument for parameter `{}` (a `{}`) makes a value this \
                         frame would have to own — a fresh value, or a local the jump releases \
                         — where a call only shares; pass the parameter itself or a part of it \
                         (`{0}`, `{0}.field`, `{0}[i]`, a `match` binding of one)",
                        vars.name(p),
                        tp.source_name(data)
                    ),
                ));
            }
        }
    }
    let blocked = code.any_node(&mut |n| {
        matches!(
            n,
            Value::Yield(_) | Value::Parallel(_) | Value::FnRef(_, _, _) | Value::FnRefDnr(_)
        )
    });
    if blocked {
        return Err((
            None,
            "a generator, a `parallel` block or a closure in the body",
            "the body holds a generator, a `parallel` block or a closure".to_string(),
        ));
    }
    Ok(())
}

/// An op that takes the variable `v` as its destination — not a field or element written
/// through it (`OpSetInt(p, …)` is a mutation through the pointer, `@FR-F-ParamGrow`).
fn op_writes_variable(code: &Value, v: u16, data: &Data) -> bool {
    code.any_node(&mut |n| match n {
        Value::Call(op, items) if !items.is_empty() => {
            let name = data.def(*op).name();
            matches!(items[0].unspan(), Value::Var(x) if *x == v)
                && (name.starts_with("OpInit")
                    || name.starts_with("OpDatabase")
                    || name.starts_with("OpFree")
                    || name.starts_with("OpClear")
                    || name.starts_with("OpAppend")
                    || name.starts_with("OpCreate")
                    || name == "OpPutRef")
        }
        _ => false,
    })
}

/// Is `arg` a pointer the frame does not own: a parameter, or a part of one (`@FR-R-TailSelf`'s
/// "projection rooted at one")?  A part has three spellings: a projection op (a field, an
/// element, a reference read) on a part; the variant check a field read of an ENUM lowers to,
/// `if <tag test> P else OpNullRefSentinel()`, whose other arm is the null pointer and owns
/// nothing; and a local every write of which is a part, which is how a `match` payload binding
/// (`_mv_<name>_N = OpGetField(p, …)`) holds one.  Anything else — a call's result, a literal,
/// an operator's result, any other local — is a value the frame makes or releases, which a
/// call never hands over into the callee's ownership either, so the fallback answers no.
fn borrows_from_params(arg: &Value, params: &[u16], code: &Value, data: &Data) -> bool {
    part_of_params(arg, params, code, data, 0)
}

/// `borrows_from_params` at binding depth `depth`: a local is followed to its writes at most
/// a few levels deep (a binding of a binding), which also ends a local written from itself.
fn part_of_params(arg: &Value, params: &[u16], code: &Value, data: &Data, depth: u8) -> bool {
    match arg.unspan() {
        Value::Var(q) if params.contains(q) => true,
        Value::Var(q) => depth < 4 && binds_a_part(*q, params, code, data, depth + 1),
        Value::Call(op, items) if !items.is_empty() => {
            let name = data.def(*op).name();
            // An element read through its nullable spelling (`v[i]!`, `v[i] ?? …`) is the same
            // element, and a stored reference read the record it names.
            (crate::use_analysis::is_projection_op(data, *op)
                || name == "OpGetDbRef"
                || name == "OpGetVectorNullable")
                && part_of_params(&items[0], params, code, data, depth)
        }
        // The non-null unwrap of a part (`p.items[i]!`, `p.next ?? return …`): the `ncr` block
        // answers its tail — the local its test bound to the value, or the value itself — and
        // its exit runs before the jump binds any parameter, so the block is the part it holds.
        Value::Block(bl) if bl.name == "ncr" => bl
            .operators
            .last()
            .is_some_and(|tail| part_of_params(tail, params, code, data, depth)),
        Value::If(_, a, b) => {
            let sentinel_a = is_null_ref_sentinel(a, data);
            let sentinel_b = is_null_ref_sentinel(b, data);
            !(sentinel_a && sentinel_b)
                && (sentinel_a || part_of_params(a, params, code, data, depth))
                && (sentinel_b || part_of_params(b, params, code, data, depth))
        }
        _ => false,
    }
}

fn is_null_ref_sentinel(v: &Value, data: &Data) -> bool {
    matches!(v.unspan(), Value::Call(op, items)
        if items.is_empty() && data.def(*op).name() == "OpNullRefSentinel")
}

/// Is local `q` a part of a parameter wherever it is read: written only by `Set`s whose value
/// is null or a part, and by no op (a store claim, a free, a raw pointer write)?  An op that
/// writes it makes it a store this frame owns or releases, so the answer is no.
fn binds_a_part(q: u16, params: &[u16], code: &Value, data: &Data, depth: u8) -> bool {
    if op_writes_variable(code, q, data) {
        return false;
    }
    let mut parts = true;
    code.any_node(&mut |n| {
        if let Value::Set(x, e) = n
            && *x == q
            && !matches!(e.unspan(), Value::Null)
            && !part_of_params(e, params, code, data, depth)
        {
            parts = false;
        }
        false
    });
    parts
}

/// The frame's copy of parameter `p` that `arg` names, if it names one.
fn copy_of(vars: &Function, p: u16, arg: &Value) -> Option<u16> {
    match arg.unspan() {
        Value::Var(q) if vars.promoted_from(*q) == p => Some(*q),
        _ => None,
    }
}

/// Why a tail call's argument `arg` for parameter `p` blocks the jump, where a copy the frame
/// holds is involved.  The frame's own copy of the parameter, handed on as itself, is the
/// parameter the call would bind; then every tail call must hand it on so, because the jump
/// seeds the copy once (`held_copies`).  Another parameter's copy handed to this one is a swap
/// of copies, which needs a move the jump does not make.
fn copy_refusal(
    vars: &Function,
    params: &[u16],
    calls: &[TailCall],
    p: u16,
    arg: &Value,
    data: &Data,
) -> Option<(&'static str, String)> {
    let tp = vars.tp(p);
    if let Some(q) = copy_of(vars, p, arg) {
        return (held_copy(vars, p) != Some(q)).then(|| {
            (
                "a parameter the frame holds a copy of that the jump cannot hand on",
                format!(
                    "parameter `{}` (a `{}`) is copied into this frame, and the jump cannot yet \
                     hand that copy on",
                    vars.name(p),
                    tp.source_name(data)
                ),
            )
        });
    }
    if let Value::Var(x) = arg.unspan()
        && let r = vars.promoted_from(*x)
        && r != p
        && params.contains(&r)
    {
        return Some((
            "another parameter's copy handed to a parameter",
            format!(
                "the call hands parameter `{}` (a `{}`) this frame's copy of parameter `{}`, and \
                 the jump cannot yet move a copy into another parameter's place",
                vars.name(p),
                tp.source_name(data),
                vars.name(r)
            ),
        ));
    }
    held_copies(vars, params, calls)
        .iter()
        .any(|&(hp, _)| hp == p)
        .then(|| {
            (
                "a parameter the frame holds a copy of, handed another value",
                format!(
                    "parameter `{}` (a `{}`) is a copy this frame holds, which another tail call \
                     hands on as itself; a tail call can hand it on only as itself",
                    vars.name(p),
                    tp.source_name(data)
                ),
            )
        })
}

/// `@FR-R-TailSelf` — the copy this frame holds of parameter `p`, if it holds one the jump
/// can hand on: the shadow the parser gives a value-struct parameter, or a text parameter the
/// body writes (`__tp_<name>`, a local seeded from the parameter at entry, the body's uses
/// renamed to it).  Where the function returns the copy, the parser promotes it onto the
/// hidden result buffer (a record's, or the `&text` one), an argument the jump already
/// forwards to the next pass.  A tuple's copy brings backings of its own and is not held.
pub(crate) fn held_copy(vars: &Function, p: u16) -> Option<u16> {
    let kind = |t: &Type| match t.base() {
        Type::RefVar(inner) => matches!(inner.base(), Type::Text(_)),
        _ => matches!(t.base(), Type::Text(_) | Type::Reference(..)),
    };
    if !kind(vars.tp(p)) {
        return None;
    }
    (0..vars.count()).find(|&q| {
        q != p
            && vars.promoted_from(q) == p
            && vars.label(q).starts_with("__tp_")
            && kind(vars.tp(q))
    })
}

/// The parameters whose frame copy a tail call hands on as itself, each with that copy:
/// the jump seeds such a copy once, before its loop, and leaves it to the next pass as the
/// parameter (`opt::tail_self`).
pub(crate) fn held_copies(vars: &Function, params: &[u16], calls: &[TailCall]) -> Vec<(u16, u16)> {
    params
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| {
            let q = held_copy(vars, p)?;
            calls
                .iter()
                .any(|c| matches!(c.args.get(i).map(Value::unspan), Some(Value::Var(x)) if *x == q))
                .then_some((p, q))
        })
        .collect()
}

/// Is `v` a release the scope pass emits at a scope's end — a free, a clear, a closure drop,
/// a type's drop hook or cascade (`op_sets::is_release_statement`, the reading the C writer
/// and the store records share) — or one it guards (`if OpDistinctStore(…)
/// OpFreeRefIfDistinct(…) else null`, the return buffer's witness test)?  A release the jump
/// does not recognise here hides the tail call behind it, which then stays a call that nothing
/// warns about (`@FR-R-TailSelf`: a local whose type has `operator drop`).
pub(crate) fn is_release(data: &Data, v: &Value) -> bool {
    if crate::op_sets::is_release_statement(data, v) {
        return true;
    }
    match v.unspan() {
        Value::Call(op, _) => {
            let name = data.def(*op).name();
            name.starts_with("OpFree") || name.starts_with("OpClear") || name == "OpDropFnRef"
        }
        Value::If(_, a, b) => {
            is_release(data, a) && (matches!(b.unspan(), Value::Null) || is_release(data, b))
        }
        _ => false,
    }
}

fn is_line(v: &Value) -> bool {
    matches!(v.unspan(), Value::Line(_))
}

/// The index of a block's value: its last operator that is not a source-line marker.
pub(crate) fn last_value(ops: &[Value]) -> Option<usize> {
    ops.iter().rposition(|op| !is_line(op))
}

/// Is `x` a place the scope pass DELIVERS the result through: a compiler temporary — `__ret_N`,
/// `__ret_tail_N`, the join's `___ret_join_N` and `__ref_p2_N`, the hidden `&text` buffer
/// `___acc_N` / `___tret_N` — which is any variable whose name the compiler minted (`__…`)?  A
/// user local promoted to the buffer keeps its own name, so `t = f(…); t` stays the bound
/// spelling that keeps a call, whatever the result's type.
pub(crate) fn is_delivery_place(x: u16, vars: &Function) -> bool {
    x < vars.count() && vars.label(x).starts_with("__")
}

/// The scope pass's delivery shape in a block: the terminal at `ops[j]` — `return x`, or in
/// value position (`in_value`) the bare `x` the block answers, which is the same shape before
/// the scope pass wraps the body's tail in its `return` (a generic instance is asked at its
/// instantiation, before that) — `x` a delivery place, preceded by releases (and line markers)
/// only, preceded at `ops[m]` by the statement that WRITES `x` — `x = E` itself, or an `if`
/// whose arms write it.  Every `x = E` in that statement puts `E` in value position, with those
/// releases as the epilogue a jump must run.  Answers `(m, j, x)`.  Where that statement is the
/// second step of a two-step delivery (`tmp = E; x = tmp`: a text result's buffer written from
/// the call's temporary, which is released after), the first step is the delivery: answers
/// `(k, j, tmp)`, `E` in value position.  There `x` may be the author's own local, which the
/// parser made the result's buffer: the temporary says that a `return` wrote it.
pub(crate) fn delivery(
    ops: &[Value],
    vars: &Function,
    data: &Data,
    in_value: bool,
) -> Option<(usize, usize, u16)> {
    let j = last_value(ops)?;
    let e = match ops[j].unspan() {
        Value::Return(e) => e.unspan(),
        bare @ Value::Var(_) if in_value => bare,
        _ => return None,
    };
    let Value::Var(x) = e else {
        return None;
    };
    let mut m = j;
    while m > 0 && (is_release(data, &ops[m - 1]) || is_line(&ops[m - 1])) {
        m -= 1;
    }
    if m == 0 {
        return None;
    }
    let m = m - 1;
    if !writes_place(&ops[m], *x) {
        return None;
    }
    if let Some(k) = ops[..m]
        .iter()
        .rposition(|op| !is_line(op) && !is_release(data, op))
        && let Some(tmp) = two_step(ops, k, *x, vars, data)
    {
        return Some((k, j, tmp));
    }
    (is_delivery_place(*x, vars) || chain_writes(&ops[m], *x)).then_some((m, j, *x))
}

/// The call that makes a block's value, where the parser wrote the block around the bare call the
/// source has in value position:
/// - `{ w = f(…, w); w }`, named `one_buffer_chain`: the call written into the function's one
///   buffer.  `w` may be the author's own local, whose own bind (`w = f(…); w`) is no such block;
/// - `{ r = f(…); { b.0 = r.0; …; b } }`, named `tuple_unbox` around a `synthetic_tuple_return`: a
///   tuple answered as its record, read as its members and put in a record again, where another
///   arm builds its tuple.
///
/// Answers the variable the call is written into, and the call; `None` for any other block, whose
/// statements are the program's own.
fn wrapped_call(v: &Value) -> Option<(u16, &Value)> {
    let Value::Block(bl) = v.unspan() else {
        return None;
    };
    let [set, then] = bl.operators.as_slice() else {
        return None;
    };
    let Value::Set(w, call) = set.unspan() else {
        return None;
    };
    let hands_it_on = match bl.name {
        "one_buffer_chain" => matches!(then.unspan(), Value::Var(x) if x == w),
        "tuple_unbox" => {
            matches!(then.unspan(), Value::Block(b) if b.name == "synthetic_tuple_return")
        }
        _ => false,
    };
    (hands_it_on && matches!(call.unspan(), Value::Call(..))).then_some((*w, call))
}

/// [`wrapped_call`] where the call is one of function `d` to itself; `None` for any other.
pub(crate) fn wrapped_self_call(v: &Value, d: u32) -> Option<&Value> {
    let (_, call) = wrapped_call(v)?;
    matches!(call.unspan(), Value::Call(c, _) if *c == d).then_some(call)
}

/// Does `v` write `x` by a `one_buffer_chain` block, itself or in an arm?
fn chain_writes(v: &Value, x: u16) -> bool {
    match v.unspan() {
        Value::If(_, a, b) => chain_writes(a, x) || chain_writes(b, x),
        Value::Block(bl) => {
            wrapped_call(v).is_some_and(|(w, _)| w == x)
                || bl.operators.iter().any(|op| chain_writes(op, x))
        }
        _ => false,
    }
}

/// The join lowering delivers in two steps — `tmp = E; x = tmp`, `tmp` a compiler
/// temporary: at `ops[i]` the first step whose second follows at the next operator (line
/// markers and releases of what `E` read aside), so `E` is in value position.  Answers `tmp`.
pub(crate) fn two_step(
    ops: &[Value],
    i: usize,
    x: u16,
    vars: &Function,
    data: &Data,
) -> Option<u16> {
    let Value::Set(tmp, _) = ops[i].unspan() else {
        return None;
    };
    if *tmp == x || !is_delivery_place(*tmp, vars) {
        return None;
    }
    let next = ops[i + 1..]
        .iter()
        .find(|op| !is_line(op) && !is_release(data, op))?;
    matches!(next.unspan(), Value::Set(y, e) if *y == x && matches!(e.unspan(), Value::Var(z) if z == tmp))
        .then_some(*tmp)
}

/// Does statement `v` write `x` — itself, or through an `if` arm or a block it holds?
pub(crate) fn writes_place(v: &Value, x: u16) -> bool {
    match v.unspan() {
        Value::Set(y, _) => *y == x,
        Value::If(_, a, b) => writes_place(a, x) || writes_place(b, x),
        Value::Block(bl) => bl.operators.iter().any(|op| writes_place(op, x)),
        _ => false,
    }
}

/// The scope pass's return shape inside a block in VALUE position: `ops[k]` is `__ret_N = E`
/// (or the join's `__ref_p2_N = E`), then releases (and line markers) only, then that
/// temporary as the block's last operator.  `E` is then in value position with those releases
/// as the epilogue.  Answers `(k, j)`.
pub(crate) fn ret_pattern(ops: &[Value], vars: &Function, data: &Data) -> Option<(usize, usize)> {
    let last = last_value(ops);
    for (k, op) in ops.iter().enumerate() {
        let Value::Set(r, _) = op.unspan() else {
            continue;
        };
        if !is_delivery_place(*r, vars) {
            continue;
        }
        let mut j = k + 1;
        while j < ops.len() && (is_release(data, &ops[j]) || is_line(&ops[j])) {
            j += 1;
        }
        if j >= ops.len() {
            return None;
        }
        if matches!(ops[j].unspan(), Value::Var(x) if x == r) && Some(j) == last {
            return Some((k, j));
        }
    }
    None
}

/// The last operator of a void body that is not a release: a self-call there is the tail,
/// and the releases after it are its epilogue.
pub(crate) fn void_tail(ops: &[Value], data: &Data) -> Option<usize> {
    ops.iter()
        .rposition(|op| !is_line(op) && !is_release(data, op))
}

/// A self-call in tail position: where it stands (the innermost `Span` on the way to it) and
/// the arguments it passes.
pub(crate) struct TailCall {
    pub(crate) at: Option<Position>,
    pub(crate) args: Vec<Value>,
}

/// Every self-call in tail position of `code` (a function's body).  The gate for the pass and
/// for the parser's refusal, so it reads both the source shape and the lowered one: a
/// `return`'s value, an `if` arm's or a block's value in that position, the last statement of
/// a void body, and the value written to a delivery place (`__ret_N`, the hidden text buffer)
/// before the releases and the `return` of it.
pub(crate) fn tail_calls(code: &Value, d: u32, vars: &Function, data: &Data) -> Vec<TailCall> {
    let f = Finder { d, vars, data };
    let mut out = Vec::new();
    f.body(code.unspan(), &mut out);
    out
}

struct Finder<'a> {
    d: u32,
    vars: &'a Function,
    data: &'a Data,
}

impl Finder<'_> {
    /// A function's body: a block, or the `Insert` the join lowering splices around one
    /// (`___ret_join_N = null` before the block).
    fn body(&self, v: &Value, out: &mut Vec<TailCall>) {
        match v.unspan() {
            Value::Block(b) => self.ops(&b.operators, true, None, out),
            Value::Insert(items) => self.ops(items, true, None, out),
            _ => {}
        }
    }

    /// `in_value`: the block's last value is a tail (a result or a void body's last statement).
    fn block(&self, v: &Value, in_value: bool, at: Option<Position>, out: &mut Vec<TailCall>) {
        if let Value::Block(b) = v.unspan() {
            self.ops(&b.operators, in_value, at, out);
        }
    }

    fn ops(&self, ops: &[Value], in_value: bool, at: Option<Position>, out: &mut Vec<TailCall>) {
        let last = last_value(ops);
        let deliver = delivery(ops, self.vars, self.data, in_value);
        let pat = if in_value && deliver.is_none() {
            ret_pattern(ops, self.vars, self.data)
        } else {
            None
        };
        let vtail = if in_value {
            void_tail(ops, self.data)
        } else {
            None
        };
        for (i, op) in ops.iter().enumerate() {
            if let Some((m, _, x)) = deliver
                && i == m
            {
                self.deliver(op, x, at, out);
            } else if deliver.is_some_and(|(_, j, _)| j == i) {
                // The delivery's own `return x`, no tail of its own.
            } else if let Some((k, _)) = pat
                && i == k
                && let Value::Set(_, e) = op.unspan()
            {
                self.value(e, at, out);
            } else if pat.is_some_and(|(_, j)| j == i) {
                // The pattern's own `__ret_N`, no tail of its own.
            } else if in_value && (Some(i) == last || Some(i) == vtail) {
                self.value(op, at, out);
            } else {
                self.statement(op, at, out);
            }
        }
    }

    /// The statement that writes the delivery place `x`: every `x = E` puts `E` in value
    /// position.
    fn deliver(&self, v: &Value, x: u16, at: Option<Position>, out: &mut Vec<TailCall>) {
        match v {
            Value::Span(bx) => self.deliver(&bx.1, x, Some(bx.0), out),
            Value::Set(y, e) if *y == x => self.value(e, at, out),
            Value::If(_, a, b) => {
                self.deliver(a, x, at, out);
                self.deliver(b, x, at, out);
            }
            Value::Block(bl) => {
                let ops = &bl.operators;
                for (i, op) in ops.iter().enumerate() {
                    if two_step(ops, i, x, self.vars, self.data).is_some()
                        && let Value::Set(_, e) = op.unspan()
                    {
                        self.value(e, at, out);
                    } else if writes_place(op, x) {
                        self.deliver(op, x, at, out);
                    } else {
                        self.statement(op, at, out);
                    }
                }
            }
            other => self.statement(other, at, out),
        }
    }

    fn value(&self, v: &Value, at: Option<Position>, out: &mut Vec<TailCall>) {
        match v {
            Value::Span(bx) => self.value(&bx.1, Some(bx.0), out),
            Value::Call(c, args) if *c == self.d => out.push(TailCall {
                at,
                args: args.clone(),
            }),
            Value::If(_, a, b) => {
                self.value(a, at, out);
                self.value(b, at, out);
            }
            Value::Block(_) => match wrapped_self_call(v, self.d) {
                Some(call) => self.value(call, at, out),
                None => self.block(v, true, at, out),
            },
            // A block's second spelling: the scope pass splices a hoisted declaration in front
            // of an arm (`_mv_deeper_1 = null; if …`), and its last operator is the value.
            Value::Insert(items) => self.ops(items, true, at, out),
            Value::Return(e) => self.value(e, at, out),
            other => self.statement(other, at, out),
        }
    }

    fn statement(&self, v: &Value, at: Option<Position>, out: &mut Vec<TailCall>) {
        match v {
            Value::Span(bx) => self.statement(&bx.1, Some(bx.0), out),
            Value::Return(e) => self.value(e, at, out),
            Value::Block(_) => self.block(v, false, at, out),
            other => other.for_each_child(&mut |c| self.statement(c, at, out)),
        }
    }
}

/// What a value position means to the value that is not a jump.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pos {
    /// The value the function answers: it becomes `return value`.
    Return,
    /// The value of a `__ret_N = …` whose releases and `return` follow: it stays the value,
    /// so the releases run on that path.
    Keep,
    /// The last statement of a void body: it stays a statement.
    Void,
}
