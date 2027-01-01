// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks

//! `@FR-R-TailSelf` — a SELF-call in tail position becomes a jump to the function's entry,
//! decided in the IR phase for both backends (loft-lang/plans#202 P5a and P5b).
//!
//! The function's body is wrapped in a loop.  Every self-call in TAIL position — the value a
//! `return` answers, the value an `if` arm or a block answers in that position, the last
//! statement of a void body, the value DELIVERED to the result (the `__ret_N` temporary the
//! scope pass hands to a `return`, or the hidden buffer a heap result is written into) — binds
//! its arguments to fresh temporaries, releases what the frame owns (the scope pass's own
//! release ops for the locals, the ones that would have run after the call returned), binds the
//! parameters from the temporaries, and continues the loop; every other value in that position
//! answers as before.  So a `count(n - 1, acc + 1)` that is the last thing a function does
//! takes no frame, and the recursion a compiler's loops are written as runs to any depth.  A
//! self-call anywhere else stays a call, and a tail call inside a user loop continues the
//! function's loop by the loops between.
//!
//! A scalar parameter is rebound by a copy, as a call binds it.  A parameter held in a store
//! (a record, a vector, a collection, an iterator) is a pointer the frame never owned — a call
//! SHARES it with the caller (calls.md `@FR-F-ParamHeap`) — so its rebind is exact when the
//! argument is such a pointer too: the parameter itself (then nothing moves), another
//! parameter, or a part of one (`p.next`, `v[i]`, a projection rooted at a parameter); a text
//! or `&` parameter passes through only as itself.  An argument that MAKES a value — a call, a
//! literal, an operator result — or names a local the jump releases would have to be handed
//! over into the frame's ownership, which a call does not do either, and a parameter the body
//! REBINDS holds a store this frame owns: both are refused.  The frame's LOCALS may be held in
//! a store (a text, a vector, a record, the compiler's own `__work_N` buffers): each is
//! declared afresh by the body, so the jump releases them where the return would have.
//!
//! A heap RESULT needs nothing of its own: the scope pass delivers it through a temporary
//! (`__ret_N`, `__ret_tail_N`) or the compiler's hidden `&text` buffer (`___acc_N`,
//! `___tret_N`), written on every arm and returned after the releases, and a record's hidden
//! `__retbuf` is the caller's to mint into.  In the loop the final arm writes the same
//! temporary or buffer the first iteration would have, so the caller reads exactly what the
//! call would have delivered; the fresh buffer a tail call hands its callee (`__ref_N`) is a
//! hidden argument the jump drops.
//!
//! What this pass cannot make a jump is REFUSED by the parser (@C155, `definitions.rs`), with
//! the same predicate (`admit_frame`), so a self-call in tail position is never silently a
//! call that stops at `MAX_CALL_DEPTH`.
//!
//! Unlike the leaf inliner, this runs in an `open_world` program and in a coverage run too:
//! the depth a program reaches is a property of the language, not of the lane, so an
//! `--interpret` run, a `--native` semantics run (which ships the live tier and so is
//! `open_world`), a shipped binary and `loft test` must agree on it.  A live flip therefore
//! reaches a tail-recursive function at its next entry from outside, as it reaches a `while`
//! loop; coverage still sees the function entered by the call that starts the recursion.
//! `LOFT_NO_TAIL_SELF=1` keeps the calls; `LOFT_TRACE_TAIL_SELF=1` names each rewrite and
//! each decline.

use crate::data::{Data, DefType, Type, Value, v_block, v_loop, v_set};
use crate::lexer::Position;
use crate::tail_frame::{
    Pos, admit_frame_clause, declared_params, delivery, held_copies, is_release, last_value, off,
    ret_pattern, tail_calls, two_step, void_tail, wrapped_self_call,
    writes_place,
};
use crate::variables::Function;

fn trace() -> bool {
    crate::env_once!(std::env::var("LOFT_TRACE_TAIL_SELF").is_ok_and(|v| v != "0"))
}

/// Rewrite every admitted function of the program; answers the number of self-calls made
/// jumps, which the rewrite census records as `R-TailSelf`.
///
/// Where the parser admitted a frame and the lowered body shows no shape the pass can make a
/// jump, the call is kept and warned about here (`warn_kept`).
pub fn rewrite_program(data: &mut Data) -> usize {
    if off() {
        return 0;
    }
    let mut jumps = 0usize;
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function
            || matches!(def_body.code(), Value::Null)
            || def.is_operator()
            || !def.rust().is_empty()
            || !def.native().is_empty()
        {
            continue;
        }
        let name = def.name().to_string();
        splice_to_find(data, d);
        let def = data.def(d);
        let def_body = data.body(d);
        if tail_calls(def_body.code(), d, def_body.variables(), data).is_empty() {
            if data.tail_self_admitted.contains(&d) {
                warn_kept(data, d);
            }
            continue;
        }
        if let Err((clause, why)) = admit_frame_clause(
            def_body.variables(),
            def.returned(),
            def_body.code(),
            data,
            &declared_params(def),
            d,
        ) {
            if trace() {
                eprintln!("tail-self: {name} declined: {why}");
            }
            crate::rewrite_census::declined("R-TailSelf", &name, clause);
            continue;
        }
        let _census_body = crate::rewrite_census::InBody::enter("ir", &name);
        let voids = matches!(data.def(d).returned().base(), Type::Void | Type::Null);
        let params = declared_params(data.def(d));
        let held = held_copies(
            data.body(d).variables(),
            &params,
            &tail_calls(data.body(d).code(), d, data.body(d).variables(), data),
        );
        let mut code = data.body(d).code().clone();
        let scope = match &code {
            Value::Block(b) => b.scope,
            _ => 0,
        };
        let temp_types = temp_types(data, d, &params);
        let kept_vars = data.body(d).variables().clone();
        let vars = &mut data.bodies[d as usize].variables;
        let temps: Vec<u16> = temp_types
            .iter()
            .map(|tp| vars.add_unique("tail", tp, scope))
            .collect();
        let n = {
            let mut cx = Cx {
                d,
                params: &params,
                temps: &temps,
                held: &held,
                data,
                vars: data.body(d).variables(),
                put_ref: data.def_nr("OpPutRef"),
                free_ref_if_distinct: data.def_nr("OpFreeRefIfDistinct"),
                null_ref: data.def_nr("OpNullRefSentinel"),
                jumps: 0,
            };
            if rewrite_body(&mut code, voids, &mut cx) {
                cx.jumps
            } else {
                0
            }
        };
        // A lowered shape the walk does not know leaves the call, and a call that stops at
        // `MAX_CALL_DEPTH` is never left silently (@C155).
        if n == 0 {
            data.bodies[d as usize].variables = kept_vars;
            warn_kept(data, d);
            continue;
        }
        data.bodies[d as usize].code = code;
        if trace() {
            eprintln!("tail-self: fn {name} — {n} self-call(s) made jumps");
        }
        jumps += n;
        data.bodies[d as usize].variables.reset_intervals();
        crate::scopes::compute_function_intervals(data, d);
        crate::scopes::assign_function_slots(data, d);
    }
    crate::rewrite_census::fired("R-TailSelf", jumps);
    jumps
}

/// The types of the temporaries a jump binds its arguments to, in the parameters' order.
/// The temporary holds a POINTER for the length of the jump — never a view into another
/// variable, never a container of its own — so it is typed a plain reference to the
/// parameter's type definition: declared with `null` it is a null pointer, where a
/// container-typed slot declared with `null` is a minted store nothing frees.  A scalar
/// temporary keeps the scalar's type.
fn temp_types(data: &Data, d: u32, params: &[u16]) -> Vec<Type> {
    params
        .iter()
        .map(|&p| {
            let tp = data.body(d).variables().tp(p);
            if crate::data::is_dbref_slot(tp.base()) {
                let def = data.type_def_nr(tp.base());
                if def == u32::MAX {
                    tp.without_deps()
                } else {
                    Type::Reference(def, crate::data::Deps::default())
                }
            } else {
                tp.without_deps()
            }
        })
        .collect()
}

/// A `return` of a buffer the parser made late comes out of the scope pass as one spliced list
/// (`x = f(…); Insert([releases, return x])`), which stands in its block as its items do: where
/// that hides every tail self-call of `d`, the lists are spliced into their blocks.
fn splice_to_find(data: &mut Data, d: u32) {
    let def_body = data.body(d);
    if !calls(def_body.code(), d)
        || !tail_calls(def_body.code(), d, def_body.variables(), data).is_empty()
    {
        return;
    }
    let mut code = def_body.code().clone();
    splice_lists(&mut code);
    if !tail_calls(&code, d, def_body.variables(), data).is_empty() {
        data.bodies[d as usize].code = code;
    }
}

/// Every list in statement position of a block or a loop under `v`, spliced into it.
fn splice_lists(v: &mut Value) {
    v.for_each_child_mut(&mut splice_lists);
    if let Value::Block(b) | Value::Loop(b) = v
        && b.operators.iter().any(|op| matches!(op, Value::Insert(_)))
    {
        b.operators = std::mem::take(&mut b.operators)
            .into_iter()
            .flat_map(|op| match op {
                Value::Insert(items) => items,
                other => vec![other],
            })
            .collect();
    }
}

/// The parser found a tail self-call on the source shape and admitted the frame, so it warned
/// nothing, and the lowered body hides the call or shows no shape the pass can make a jump.
/// The program is right as a call, so it stays one; it would stop at `MAX_CALL_DEPTH`, which
/// the author is told here as the parser tells it of a frame it refuses (@C155).
fn warn_kept(data: &Data, d: u32) {
    let def = data.def(d);
    crate::rewrite_census::declined(
        "R-TailSelf",
        def.name(),
        "a lowered shape the jump does not read",
    );
    if !crate::keys::tail_warn_enabled() {
        return;
    }
    let at = def.position();
    eprintln!(
        "warning[tail-call-not-jumped]: `{}` calls itself in tail position, but this call stays \
         an ordinary call, which a development build stops at 10 000 frames: the compiler does \
         not recognise the call in the code it made of this body.  Write the recursion as a \
         loop (`while`)\n  --> {}:{}:{}",
        def.original_name(),
        at.file,
        at.line,
        at.pos
    );
}

struct Cx<'a> {
    d: u32,
    params: &'a [u16],
    temps: &'a [u16],
    /// The parameters whose frame copy every tail call hands on as itself, each with that
    /// copy (`tail_frame::held_copies`): the copy is seeded once, before the loop, the jump
    /// leaves it to the next pass as the parameter, and only the return releases it.
    held: &'a [(u16, u16)],
    data: &'a Data,
    vars: &'a Function,
    /// `OpPutRef`: the raw slot store the scope pass binds a witness with — a pointer moved
    /// without a release of what the slot held, which is what a shared parameter needs.
    put_ref: u32,
    /// `OpFreeRefIfDistinct` and `OpNullRefSentinel`: what a release that read the delivery
    /// place becomes on the jump path (`for_jump`).
    free_ref_if_distinct: u32,
    null_ref: u32,
    jumps: usize,
}

/// Wrap the body in the loop — the block's operators, or the items of the `Insert` the join
/// lowering splices around the block (its `___ret_join_N = null` runs once per pass, as it
/// would per call).  Answers whether it did: `code` is spoilt where it did not.
fn rewrite_body(code: &mut Value, voids: bool, cx: &mut Cx) -> bool {
    if let Value::Span(bx) = code {
        return rewrite_body(&mut bx.1, voids, cx);
    }
    let mut ops = match code {
        Value::Block(b) => std::mem::take(&mut b.operators),
        Value::Insert(items) => std::mem::take(items),
        _ => return false,
    };
    // `@FR-O-Buffer` — a return buffer's ENTRY witness names the store the caller handed, and
    // the jump forwards the buffer to the next pass, so the snapshot is taken once, before the
    // loop.  Retaken per pass it named what the first pass had allocated into a null buffer,
    // and the release at the final return declined a store nobody else frees.
    // `LOFT_TAIL_JUMP_FREES_BUFFER=1` keeps it in the loop.
    let entry: Vec<Value> = if crate::keys::tail_jump_frees_buffer() {
        Vec::new()
    } else {
        let is_entry = |op: &Value| {
            matches!(op.unspan(), Value::Set(w, val)
                if matches!(val.unspan(), Value::Call(_, a)
                    if matches!(a.first().map(Value::unspan), Some(Value::Var(b))
                        if cx.vars.entry_witness(*b) == Some(*w))))
        };
        let (e, rest): (Vec<Value>, Vec<Value>) = ops.into_iter().partition(|op| is_entry(op));
        ops = rest;
        e
    };
    // `@FR-R-TailSelf` — a held copy is seeded ONCE, before the loop: the next pass's
    // parameter is this pass's copy, which a re-seed from the parameter would overwrite with
    // the caller's value.
    let mut entry = entry;
    for &(p, q) in cx.held {
        let (seed, rest): (Vec<Value>, Vec<Value>) =
            ops.into_iter().partition(|op| is_seed(op, p, q, cx.data));
        ops = rest;
        // Without its seed the copy cannot be made once: no jump.
        if seed.is_empty() {
            return false;
        }
        entry.extend(seed);
    }
    let pos = if voids { Pos::Void } else { Pos::Return };
    let op_walk_begin = cx.data.def_nr("OpWalkBegin");
    let has_walk = op_walk_begin != u32::MAX && {
        let mut found = false;
        for op in &ops {
            op.walk(&mut |n| {
                if matches!(n, Value::Call(d, _) if *d == op_walk_begin) {
                    found = true;
                }
            });
        }
        found
    };
    let mut body = block(ops, Some(pos), &[], 0, cx);
    if has_walk {
        let op_end_frame = cx.data.def_nr("OpWalkEndFrame");
        if op_end_frame != u32::MAX {
            body.insert(0, Value::Call(op_end_frame, Vec::new()));
        }
    }
    if voids {
        // A void body that reaches its end returns; only a jump stays in the loop.
        body.push(Value::Return(Box::new(Value::Null)));
    }
    // A pointer temporary is declared ONCE, before the loop: a `Set` on a store-held slot is
    // an owning assignment, and on a later pass the slot still holds the previous pass's
    // parameter pointer — the caller's store, which that `Set` would free.  Inside the loop
    // the temporary is only ever written by the raw slot store.
    let mut ops: Vec<Value> = cx
        .params
        .iter()
        .zip(cx.temps)
        .filter(|(p, _)| crate::data::is_dbref_slot(cx.vars.tp(**p).base()))
        .map(|(_, t)| v_set(*t, Value::Null))
        .collect();
    ops.extend(entry);
    ops.push(v_loop(body, "tail_self"));
    match code {
        Value::Block(b) => b.operators = ops,
        Value::Insert(items) => *items = ops,
        _ => {}
    }
    true
}

/// The releases among `ops[from..to]`, then `epi`: the epilogue a jump from inside must run.
/// `place` is the delivery place those releases may read: on the jump path the result does
/// not exist yet, so "free this unless it is the result" is "free this" (`for_jump`).
fn releases(
    ops: &[Value],
    from: usize,
    to: usize,
    epi: &[Value],
    place: Option<u16>,
    cx: &Cx,
) -> Vec<Value> {
    let mut f: Vec<Value> = ops[from..to]
        .iter()
        .filter(|op| is_release(cx.data, op))
        .map(|op| match place {
            Some(x) => for_jump(op.clone(), x, cx),
            None => op.clone(),
        })
        .collect();
    f.extend_from_slice(epi);
    // On the jump path the delivery place was never written (a two-step delivery's temporary,
    // released after it is copied out): there is nothing of it to release.
    if let Some(x) = place {
        f.retain(|op| !releases_var(op, x));
    }
    // A held copy is the next pass's parameter: only the return releases it.
    f.retain(|op| !cx.held.iter().any(|&(_, q)| releases_var(op, q)));
    // `@FR-O-Buffer` — the jump hands the function's own return buffer to the next pass as that
    // pass's buffer (a tail call forwards it), so the return-time release of a buffer that
    // moved off its entry store does not belong on the jump: run there, it freed a store the
    // first pass had allocated into a null buffer, and the next pass wrote into it.
    // `LOFT_TAIL_JUMP_FREES_BUFFER=1` keeps the release.
    if !crate::keys::tail_jump_frees_buffer() {
        f.retain(|op| !releases_return_buffer(op, cx));
    }
    f
}

/// Is `op` a release (or a guard around one) of a promoted return buffer — a variable with an
/// entry witness?  A guard whose release is of anything else answers no.
fn releases_return_buffer(op: &Value, cx: &Cx) -> bool {
    match op.unspan() {
        Value::If(_, a, b) => {
            releases_return_buffer(a, cx)
                && matches!(b.unspan(), Value::Null | Value::Block(_) if !is_nonempty(b))
        }
        Value::Call(d, items) => {
            cx.data.def(*d).name().starts_with("OpFreeRef")
                && matches!(items.first().map(Value::unspan), Some(Value::Var(b))
                    if cx.vars.entry_witness(*b).is_some())
        }
        _ => false,
    }
}

/// Is `op` a release (or a guard around one) whose subject is the variable `q`?
fn releases_var(op: &Value, q: u16) -> bool {
    match op.unspan() {
        Value::If(_, a, _) => releases_var(a, q),
        Value::Insert(items) => items.iter().any(|i| releases_var(i, q)),
        Value::Call(_, items) => {
            matches!(items.first().map(Value::unspan), Some(Value::Var(b)) if *b == q)
        }
        _ => false,
    }
}

/// Is `op` one of the statements that seed the frame's copy `q` of parameter `p` at entry:
/// its declaration (`q = null`), a text's `q = p`, a record's mint and copy
/// (`OpDatabase(q, …)`, `OpCopyRecord(p, q, …)`), or a `V?` parameter's guarded fill?
fn is_seed(op: &Value, param: u16, copy: u16, data: &Data) -> bool {
    let var = |v: &Value, x: u16| matches!(v.unspan(), Value::Var(y) if *y == x);
    match op.unspan() {
        Value::Set(x, v) => *x == copy && (matches!(v.unspan(), Value::Null) || var(v, param)),
        Value::Call(d, args) => match data.def(*d).name() {
            "OpDatabase" => args.first().is_some_and(|v| var(v, copy)),
            "OpCopyRecord" => args.len() == 3 && var(&args[0], param) && var(&args[1], copy),
            _ => false,
        },
        Value::If(test, then, other) => {
            matches!(test.unspan(), Value::Call(_, args) if args.len() == 1 && var(&args[0], param))
                && matches!(other.unspan(), Value::Null)
                && match then.unspan() {
                    Value::Insert(fill) => {
                        !fill.is_empty() && fill.iter().all(|o| is_seed(o, param, copy, data))
                    }
                    Value::Block(b) => {
                        !b.operators.is_empty()
                            && b.operators.iter().all(|o| is_seed(o, param, copy, data))
                    }
                    _ => false,
                }
        }
        _ => false,
    }
}

fn is_nonempty(v: &Value) -> bool {
    matches!(v.unspan(), Value::Block(b) if !b.operators.is_empty())
}

/// A release as the jump runs it, where `x` is the delivery place no value has reached:
/// `OpFreeRefIfDistinct(a, x)` ("free `a` unless it is the result") frees `a` when it holds
/// a store — `OpFreeRefIfDistinct(a, null)`, since the
/// placeholder may be null and the plain free does not test for that;
/// `OpFreeRefUnlessEntry(a, x, entry)` frees `a` unless it is the entry's store; the guard
/// `if OpDistinctStore(a, x)` round a drop hook goes, since no result holds what `a` holds; any
/// other guard is kept.  A release that does not read `x` is unchanged.
fn for_jump(op: Value, x: u16, cx: &Cx) -> Value {
    let reads_place = |v: &Value| matches!(v.unspan(), Value::Var(y) if *y == x);
    match op {
        Value::Span(bx) => {
            let (p, inner) = *bx;
            Value::Span(Box::new((p, for_jump(inner, x, cx))))
        }
        Value::If(c, a, _)
            if crate::ir_shape::stores_compared(&c, cx.data).is_some_and(|(_, b)| b == x) =>
        {
            for_jump(*a, x, cx)
        }
        Value::If(c, a, b) => Value::If(
            c,
            Box::new(for_jump(*a, x, cx)),
            Box::new(for_jump(*b, x, cx)),
        ),
        Value::Call(d, mut items) if items.len() >= 2 && reads_place(&items[1]) => {
            let name = cx.data.def(d).name();
            if name == "OpFreeRefIfDistinct" {
                items.truncate(1);
                items.push(Value::Call(cx.null_ref, Vec::new()));
                Value::Call(cx.free_ref_if_distinct, items)
            } else if name == "OpFreeRefUnlessEntry" && items.len() == 3 {
                let entry = items.pop().expect("three arguments");
                items.truncate(1);
                items.push(entry);
                Value::Call(cx.free_ref_if_distinct, items)
            } else {
                Value::Call(d, items)
            }
        }
        other => other,
    }
}

/// A block's operators.  `pos` is `Some` when the block's last value is in value position;
/// `epi` the releases an enclosing delivery runs after this block yields, which a jump from
/// inside it must run first.
fn block(
    ops: Vec<Value>,
    pos: Option<Pos>,
    epi: &[Value],
    depth: usize,
    cx: &mut Cx,
) -> Vec<Value> {
    let last = last_value(&ops);
    let deliver = delivery(&ops, cx.vars, cx.data, pos.is_some());
    let pat = if pos.is_some() && deliver.is_none() {
        ret_pattern(&ops, cx.vars, cx.data)
    } else {
        None
    };
    // A delivery that ends in an explicit `return` already carries the frame's whole exit:
    // the releases before that `return` are every one the function runs on the way out, as
    // an explicit `return` statement's are (`statement`, which hands it no `epi`).  Appending
    // the enclosing delivery's releases too released every local twice on the jump — a
    // `return f(…)` inside an arm of a function whose tail is a `match` freed a call buffer
    // a second time (loft#2629).
    let tail_epi = |j: usize| -> &[Value] {
        if matches!(ops[j].unspan(), Value::Return(_)) {
            &[]
        } else {
            epi
        }
    };
    let frees: Vec<Value> = match (deliver, pat) {
        (Some((m, j, x)), _) => releases(&ops, m + 1, j, tail_epi(j), Some(x), cx),
        (None, Some((k, j))) => {
            let Value::Set(r, _) = ops[k].unspan() else {
                unreachable!("ret_pattern found a `Set`")
            };
            releases(&ops, k + 1, j, tail_epi(j), Some(*r), cx)
        }
        (None, None) => Vec::new(),
    };
    // The value a match arm's bindings are released after (`value_before_releases`): the
    // value stays where it is, and a jump from inside it runs those releases first.
    let held = if pos == Some(Pos::Keep) {
        value_before_releases(&ops, cx)
    } else {
        None
    };
    let held_frees: Vec<Value> = match held {
        Some(k) => releases(&ops, k + 1, ops.len(), epi, None, cx),
        None => Vec::new(),
    };
    let vtail = if pos == Some(Pos::Void) {
        void_tail(&ops, cx.data)
    } else {
        None
    };
    let trailing: Vec<Value> = match vtail {
        Some(m) => releases(&ops, m + 1, ops.len(), epi, None, cx),
        None => Vec::new(),
    };
    let mut out = Vec::with_capacity(ops.len());
    for (i, op) in ops.into_iter().enumerate() {
        let op = if let Some((m, _, x)) = deliver
            && i == m
        {
            deliver_in(op, x, &frees, depth, cx)
        } else if deliver.is_some_and(|(_, j, _)| j == i) {
            // The delivery's own `return x` — or the bare `x` a value block answers, which in
            // `Return` position is what the function returns on the path that did not jump.
            if pos == Some(Pos::Return) && !matches!(op.unspan(), Value::Return(_)) {
                Value::Return(Box::new(op))
            } else {
                op
            }
        } else if let Some((k, _)) = pat
            && i == k
        {
            let (span, set) = unspan_owned(op);
            let Value::Set(r, e) = set else {
                unreachable!("ret_pattern found a `Set`")
            };
            respan(span, keep_set(r, value(*e, Pos::Keep, &frees, depth, cx)))
        } else if pat.is_some_and(|(_, j)| j == i) {
            // The pattern's own trailing `__ret_N`: the value this block answers, which in
            // `Return` position is what the function returns on the path that did not jump.
            if pos == Some(Pos::Return) {
                Value::Return(Box::new(op))
            } else {
                op
            }
        } else if Some(i) == vtail {
            value(op, Pos::Void, &trailing, depth, cx)
        } else if Some(i) == held {
            value(op, Pos::Keep, &held_frees, depth, cx)
        } else if let Some(p) = pos
            && Some(i) == last
        {
            value(op, p, epi, depth, cx)
        } else {
            let mut op = op;
            statement(&mut op, epi, depth, cx);
            op
        };
        let ends = is_jump(&op);
        out.push(op);
        if ends {
            // A standalone jump: the block's remaining operators (the releases it already
            // carries, the `return` of the place) are unreachable.
            break;
        }
    }
    out
}

/// The index of the value of a block in value position that ends in releases with no delivery
/// place between — `V; OpFreeText(_mv_op_1)`, how a match arm that binds a text field ends:
/// the scope pass releases the binding after the value is made, and the block answers `V`.
/// `None` for a block whose last operator is its value, or that delivers through a place
/// (`delivery`, `ret_pattern`), which carry their own releases.
fn value_before_releases(ops: &[Value], cx: &Cx) -> Option<usize> {
    if !is_release(cx.data, &ops[last_value(ops)?])
        || delivery(ops, cx.vars, cx.data, true).is_some()
        || ret_pattern(ops, cx.vars, cx.data).is_some()
    {
        return None;
    }
    void_tail(ops, cx.data)
}

/// A block's operators in value position `pos`, and whether the block still yields a value the
/// caller must `return`.  In `Return` position a block that ends in releases keeps its value in
/// place (`Pos::Keep`) and is returned whole, so the path that does not jump runs them too;
/// one whose value is the jump itself yields nothing.
fn value_block(
    ops: Vec<Value>,
    pos: Pos,
    epi: &[Value],
    depth: usize,
    cx: &mut Cx,
) -> (Vec<Value>, bool) {
    if pos == Pos::Return && value_before_releases(&ops, cx).is_some() {
        let ops = block(ops, Some(Pos::Keep), epi, depth, cx);
        let yields = !ops.last().is_some_and(is_jump);
        (ops, yields)
    } else {
        (block(ops, Some(pos), epi, depth, cx), false)
    }
}

/// The statement that writes the delivery place `x`: every `x = E` — and the first half of
/// the join's two-step `tmp = E; x = tmp` — puts `E` in `Keep` position with `epi` as its
/// epilogue; anything else in it is a statement.  A standalone jump ends its block.
fn deliver_in(v: Value, x: u16, epi: &[Value], depth: usize, cx: &mut Cx) -> Value {
    match v {
        Value::Span(bx) => {
            let (p, inner) = *bx;
            Value::Span(Box::new((p, deliver_in(inner, x, epi, depth, cx))))
        }
        Value::Set(y, e) if y == x => keep_set(y, value(*e, Pos::Keep, epi, depth, cx)),
        Value::If(cond, a, b) => Value::If(
            cond,
            Box::new(deliver_in(*a, x, epi, depth, cx)),
            Box::new(deliver_in(*b, x, epi, depth, cx)),
        ),
        Value::Block(mut bl) => {
            let ops = std::mem::take(&mut bl.operators);
            let steps: Vec<bool> = (0..ops.len())
                .map(|i| two_step(&ops, i, x, cx.vars, cx.data).is_some())
                .collect();
            // What this block releases after the write is skipped by a jump from inside it, so
            // each write carries those releases ahead of the enclosing delivery's.
            // `LOFT_TAIL_JUMP_SKIPS_BLOCK=1` leaves them out.
            let skips = crate::keys::tail_jump_skips_block();
            let after: Vec<Vec<Value>> = (0..ops.len())
                .map(|i| {
                    let from = if skips { ops.len() } else { i + 1 };
                    let own = releases(&ops, from, ops.len(), epi, Some(x), cx);
                    match ops[i].unspan() {
                        Value::Set(tmp, _) if steps[i] => own
                            .into_iter()
                            .map(|op| for_jump(op, *tmp, cx))
                            .filter(|op| !releases_var(op, *tmp))
                            .collect(),
                        _ => own,
                    }
                })
                .collect();
            let mut out = Vec::with_capacity(ops.len());
            for ((op, step), epi) in ops.into_iter().zip(steps).zip(&after) {
                let op = if step {
                    let (span, set) = unspan_owned(op);
                    let Value::Set(tmp, e) = set else {
                        unreachable!("two_step found a `Set`")
                    };
                    respan(span, keep_set(tmp, value(*e, Pos::Keep, epi, depth, cx)))
                } else if writes_place(&op, x) {
                    deliver_in(op, x, epi, depth, cx)
                } else {
                    let mut op = op;
                    statement(&mut op, epi, depth, cx);
                    op
                };
                let ends = is_jump(&op);
                out.push(op);
                if ends {
                    break;
                }
            }
            bl.operators = out;
            Value::Block(bl)
        }
        mut other => {
            statement(&mut other, epi, depth, cx);
            other
        }
    }
}

/// `x = v` in `Keep` position — unless `v` IS the jump, which then stands alone: a `Set` on a
/// store-held place is an OWNING assignment that releases what the slot holds first (for the
/// return buffer, the caller's store), and native writes a conversion around a text place's
/// value that no type fits on a block that never yields.  The operators after a standalone
/// jump are unreachable and dropped (`block`, `deliver_in`), so no read of an unwritten
/// `__ret_N` remains.
fn keep_set(x: u16, v: Value) -> Value {
    if is_jump(&v) {
        v
    } else {
        Value::Set(x, Box::new(v))
    }
}

fn is_jump(v: &Value) -> bool {
    matches!(v.unspan(), Value::Block(b) if b.name == "tail_jump")
}

fn unspan_owned(v: Value) -> (Option<Position>, Value) {
    match v {
        Value::Span(bx) => {
            let (p, inner) = *bx;
            (Some(p), inner)
        }
        other => (None, other),
    }
}

fn respan(span: Option<Position>, v: Value) -> Value {
    match span {
        Some(p) => Value::Span(Box::new((p, v))),
        None => v,
    }
}

/// A value in a value position: a self-call becomes the jump, an `if` or block hands the
/// position to its arms or its value, a `return` is a value position of its own (its releases
/// already ran before it, so it carries none), anything else answers as `pos` says.  The
/// fallback is sound because the value position of a non-void function holds the value: a
/// statement node there (`Set`, `Insert`, a void call) would make the function's value void,
/// which the parser rejects — so every other node is the expression the function answers.  A
/// block visited in `Return` position ends in a terminator on every path, so its result is
/// `never`, matching how the parser types a block ending in `return`.
fn value(v: Value, pos: Pos, epi: &[Value], depth: usize, cx: &mut Cx) -> Value {
    // A value with no self-call in it has nothing to jump: in `Return` position it is
    // `return v` exactly as the parser writes one, its blocks keeping their types.  Rewritten
    // into a block that returns from inside, an `Object` build lost the result type the
    // value-record readers recognise it by, and a record-returning tail-recursive function
    // fell back from its tuple to a return buffer.
    if pos == Pos::Return && !calls(&v, cx.d) {
        return if matches!(v.unspan(), Value::Return(_)) {
            v
        } else {
            Value::Return(Box::new(v))
        };
    }
    match v {
        Value::Span(bx) => {
            let (p, inner) = *bx;
            Value::Span(Box::new((p, value(inner, pos, epi, depth, cx))))
        }
        Value::Call(c, args) if c == cx.d => {
            cx.jumps += 1;
            jump(args, epi, depth, cx)
        }
        Value::If(cond, then, otherwise) => Value::If(
            cond,
            Box::new(value(*then, pos, epi, depth, cx)),
            Box::new(value(*otherwise, pos, epi, depth, cx)),
        ),
        // The parser's own block around the bare call: what it does with the answer is the next
        // pass's to do.
        Value::Block(_) if wrapped_self_call(&v, cx.d).is_some() => {
            let call = wrapped_self_call(&v, cx.d).cloned();
            value(call.unwrap_or(Value::Null), pos, epi, depth, cx)
        }
        Value::Block(mut b) => {
            let ops = std::mem::take(&mut b.operators);
            let (ops, yields) = value_block(ops, pos, epi, depth, cx);
            b.operators = ops;
            if yields {
                return Value::Return(Box::new(Value::Block(b)));
            }
            if pos == Pos::Return {
                b.result = Type::Never;
            }
            Value::Block(b)
        }
        // The `Insert` the scope pass splices around an arm: `Finder::value` reads it as a
        // block, so it is rewritten as one (loft#2208).
        Value::Insert(items) => {
            let (items, yields) = value_block(items, pos, epi, depth, cx);
            if yields {
                Value::Return(Box::new(Value::Insert(items)))
            } else {
                Value::Insert(items)
            }
        }
        Value::Return(e) => value(*e, Pos::Return, &[], depth, cx),
        mut other => {
            statement(&mut other, epi, depth, cx);
            match pos {
                Pos::Return => Value::Return(Box::new(other)),
                Pos::Keep | Pos::Void => other,
            }
        }
    }
}

/// A statement outside a value position: its explicit `return`s are value positions of their
/// own, a block below it may carry a delivery, and a loop below it is one level the jump has
/// to count.
fn statement(v: &mut Value, epi: &[Value], depth: usize, cx: &mut Cx) {
    match v {
        Value::Span(bx) => statement(&mut bx.1, epi, depth, cx),
        Value::Return(e) => {
            let inner = std::mem::replace(&mut **e, Value::Null);
            *v = value(inner, Pos::Return, &[], depth, cx);
        }
        Value::Block(b) => {
            let ops = std::mem::take(&mut b.operators);
            b.operators = block(ops, None, epi, depth, cx);
        }
        Value::Loop(b) => {
            for op in &mut b.operators {
                statement(op, epi, depth + 1, cx);
            }
        }
        Value::Iter(..) => {
            v.for_each_child_mut(&mut |c| statement(c, epi, depth + 1, cx));
        }
        _ => v.for_each_child_mut(&mut |c| statement(c, epi, depth, cx)),
    }
}

/// The jump: every argument into its temporary, the frame's releases (after the reads, as
/// `@FR-O-Detach` asks), every parameter from its temporary — so an argument that reads a
/// parameter reads the value before any rebind — then the loop continues, by the depth of the
/// user loops between the call and the function's own loop.  A parameter passed through as
/// itself is not touched: it already holds what the call would bind.  A hidden argument (the
/// buffer a tail call hands its callee) has no declared parameter and is dropped.
fn jump(args: Vec<Value>, epi: &[Value], depth: usize, cx: &Cx) -> Value {
    let mut ops = Vec::with_capacity(2 * cx.params.len() + epi.len() + 1);
    let mut bound: Vec<(u16, u16, bool)> = Vec::with_capacity(cx.params.len());
    for ((&p, &t), a) in cx.params.iter().zip(cx.temps).zip(args) {
        if matches!(a.unspan(), Value::Var(q) if *q == p || cx.held.contains(&(p, *q))) {
            continue;
        }
        let pointer = crate::data::is_dbref_slot(cx.vars.tp(p).base());
        if pointer {
            // A record `Set` COPIES (`@FR-B-Copy`: a fresh record per pass, which nothing would
            // free) and a `Set` on a store-held slot is an owning assignment (it releases what
            // the slot holds), so a pointer travels by the raw slot store on both sides; the
            // temporary's slot was declared before the loop (`rewrite_body`).
            ops.push(Value::Call(cx.put_ref, vec![Value::Var(t), a]));
        } else {
            // The temporary's `Set` is its first write — a declaration the bytecode stores
            // without a release, and the slot assignment reads as the variable's birth.
            ops.push(v_set(t, a));
        }
        bound.push((p, t, pointer));
    }
    ops.extend_from_slice(epi);
    for (p, t, pointer) in bound {
        if pointer {
            ops.push(Value::Call(cx.put_ref, vec![Value::Var(p), Value::Var(t)]));
        } else {
            ops.push(v_set(p, Value::Var(t)));
        }
    }
    ops.push(Value::Continue(depth as u16));
    v_block(ops, Type::Never, "tail_jump")
}

/// Does `v` call `d` anywhere?
fn calls(v: &Value, d: u32) -> bool {
    v.any_node(&mut |n| matches!(n, Value::Call(c, _) if *c == d))
}
