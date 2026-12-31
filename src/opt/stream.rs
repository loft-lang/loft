// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks
//! `@FR-R-Stream` — a vector that a comprehension builds and one forward walk then reads, and
//! that nothing else names, is not built: the walk's body runs where each element would have
//! been pushed, its element bound to the pushed value.  Decided in the IR phase for both
//! backends.
//!
//! The shape, in any statement list: `V = {Vector comprehension}`, then `I = -1`, then the walk
//! loop whose first statements are the element read over `V` at `I` and the length test (and,
//! for a `for`, the reverse-step test).  `[for …]`, `map`, `filter`, `reduce` and `for x in` all
//! lower to it, so the pass names none of them.  Run bottom-up, so a chain fuses stage by stage.
//!
//! The ORDER clause decides admission: fused, producer turn k+1 runs after walk turn k.  The walk
//! body must be LOCAL — it names only the element, scalars, and the result of a comprehension
//! that encloses the pattern (as a push target only); it sets only variables the producer never
//! names, reads only scalars the producer never sets, and calls only operators.  A `break` that
//! leaves the walk also needs a local producer.  Every other shape keeps the vector.
//!
//! The WALKER clause brings a walk inside a called function to its call: a function whose body
//! names a `const vector` parameter once, as the source of one forward walk, is copied into a
//! call whose argument for it is a comprehension — over fresh locals, the comprehension where the
//! parameter was read — and the copy is kept only when the walk then fuses.  It names no
//! function: `sum`, `sum_by` and a program's own reduction reach it alike.
//!
//! `LOFT_NO_STREAM=1` keeps every vector; `LOFT_TRACE_STREAM=1` names each function fused or
//! declined, and why.

use crate::data::{Block, Data, DefType, Value};
use crate::variables::Function;
use std::collections::{BTreeSet, HashMap};

fn off() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_STREAM").is_ok_and(|v| v != "0"))
}

fn trace() -> bool {
    crate::env_once!(std::env::var("LOFT_TRACE_STREAM").is_ok_and(|v| v != "0"))
}

const COMPREHENSION: &str = "Vector comprehension";

/// The operator numbers the shape is spelled in, and each scalar push with the element read
/// that answers the value it pushed.
struct Ops {
    add_int: u32,
    le_int: u32,
    lt_int: u32,
    length_vector: u32,
    get_vector_nullable: u32,
    get_field: u32,
    new_record: u32,
    copy_record: u32,
    finish_record: u32,
    free_if_distinct: u32,
    free_ref: u32,
    pairs: Vec<(u32, u32)>,
}

impl Ops {
    fn new(data: &Data) -> Self {
        let pair = |push: &str, get: &str| (data.def_nr(push), data.def_nr(get));
        Ops {
            add_int: data.def_nr("OpAddInt"),
            le_int: data.def_nr("OpLeInt"),
            lt_int: data.def_nr("OpLtInt"),
            length_vector: data.def_nr("OpLengthVector"),
            get_vector_nullable: data.def_nr("OpGetVectorNullable"),
            get_field: data.def_nr("OpGetField"),
            new_record: data.def_nr("OpNewRecord"),
            copy_record: data.def_nr("OpCopyRecord"),
            finish_record: data.def_nr("OpFinishRecord"),
            free_if_distinct: data.def_nr("OpFreeRefIfDistinct"),
            free_ref: data.def_nr("OpFreeRef"),
            pairs: vec![
                pair("OpPushInt", "OpGetInt"),
                pair("OpPushFloat", "OpGetFloat"),
                pair("OpPushSingle", "OpGetSingle"),
                pair("OpPushBoolean", "OpGetBoolean"),
                pair("OpPushCharacter", "OpGetCharacter"),
            ],
        }
    }

    fn is_push(&self, d: u32) -> bool {
        self.pairs.iter().any(|(p, _)| *p == d)
    }
}

/// The operators that neither write a store nor raise: reads, comparisons, the arithmetic that
/// does not divide, the widening conversions.  Matched by family; `OpNew…` (a record made) is
/// none of them although it shares `OpNe`'s first letters.
const PURE: [&str; 21] = [
    "OpGet",
    "OpLength",
    "OpEq",
    "OpNe",
    "OpLt",
    "OpLe",
    "OpGt",
    "OpGe",
    "OpAdd",
    "OpMin",
    "OpMul",
    "OpNeg",
    "OpAbs",
    "OpNot",
    "OpAnd",
    "OpOr",
    "OpXor",
    "OpConvFloatFrom",
    "OpConvLongFromInt",
    "OpConvBoolFrom",
    "OpConvTextFrom",
];

fn nonzero_literal(v: &Value) -> bool {
    match v.unspan() {
        Value::Int(k) => *k != 0,
        Value::Long(k) => *k != 0,
        Value::Float(k) => *k != 0.0,
        Value::Single(k) => *k != 0.0,
        _ => false,
    }
}

/// Does the operator `name` over `args` neither write a store nor raise?  A division or a
/// remainder only by a non-zero literal.
fn pure_op(name: &str, args: &[Value]) -> bool {
    if name.starts_with("OpDiv") || name.starts_with("OpRem") {
        return args.get(1).is_some_and(nonzero_literal);
    }
    !name.starts_with("OpNew") && PURE.iter().any(|p| name.starts_with(p))
}

fn int(v: &Value) -> Option<i32> {
    match v.unspan() {
        Value::Int(k) => Some(*k),
        _ => None,
    }
}

fn var(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Var(n) => Some(*n),
        _ => None,
    }
}

fn call(v: &Value, op: u32) -> Option<&[Value]> {
    match v.unspan() {
        Value::Call(d, args) if *d == op => Some(args),
        _ => None,
    }
}

/// `if <c> break else null`, either spelling of the break.
fn break_test(v: &Value) -> Option<&Value> {
    let Value::If(c, then_arm, else_arm) = v.unspan() else {
        return None;
    };
    let brk = match then_arm.unspan() {
        Value::Break(0) => true,
        Value::Block(b) => {
            b.operators.len() == 1 && matches!(b.operators[0].unspan(), Value::Break(0))
        }
        _ => false,
    };
    (brk && matches!(else_arm.unspan(), Value::Null)).then_some(c)
}

/// The non-`Line` statements' positions in `ops`.
fn statements(ops: &[Value]) -> Vec<usize> {
    (0..ops.len())
        .filter(|i| !matches!(ops[*i], Value::Line(_)))
        .collect()
}

/// The variables a producer names and the ones it sets.
struct Producer {
    named: BTreeSet<u16>,
    set: BTreeSet<u16>,
}

/// Every variable `v` names, and every variable it sets.
fn names(v: &Value) -> Producer {
    let mut named = BTreeSet::new();
    let mut set = BTreeSet::new();
    v.walk(&mut |n| {
        if let Some(x) = n.var_named_here() {
            named.insert(x);
        }
        if let Value::Set(x, _) = n {
            set.insert(*x);
        }
    });
    Producer { named, set }
}

/// The walk over `vec` at index `idx` the loop `lp` is: its element variable, the element read
/// operator, and where its body starts in `lp.operators`.
fn match_walk(ops: &Ops, lp: &Block, vec: u16, idx: u16) -> Option<(u16, u32, usize)> {
    let st = statements(&lp.operators);
    if st.len() < 2 {
        return None;
    }
    let Value::Set(element, next) = lp.operators[st[0]].unspan() else {
        return None;
    };
    let Value::Block(nb) = next.unspan() else {
        return None;
    };
    let nst = statements(&nb.operators);
    let [step_at, read_at] = nst.as_slice() else {
        return None;
    };
    let Value::Set(step_var, step) = nb.operators[*step_at].unspan() else {
        return None;
    };
    let step_args = call(step, ops.add_int)?;
    if nb.name != "iter next"
        || *step_var != idx
        || var(&step_args[0])? != idx
        || int(&step_args[1])? != 1
    {
        return None;
    }
    let Value::Call(get, gargs) = nb.operators[*read_at].unspan() else {
        return None;
    };
    // A record element is the vector's own record, read bare (`OpGetVectorNullable`); a scalar
    // one is read out of it (`OpGet<T>(…, 0)`).
    let vec_read = if *get == ops.get_vector_nullable {
        gargs
    } else {
        if gargs.len() != 2 || int(&gargs[1])? != 0 || !ops.pairs.iter().any(|(_, g)| g == get) {
            return None;
        }
        call(&gargs[0], ops.get_vector_nullable)?
    };
    if var(&vec_read[0])? != vec || var(&vec_read[2])? != idx {
        return None;
    }
    let end = call(break_test(&lp.operators[st[1]])?, ops.le_int)?;
    let len = call(&end[0], ops.length_vector)?;
    if var(&len[0])? != vec || var(&end[1])? != idx {
        return None;
    }
    // A `for` also tests the index below zero, which only a reverse step makes true.
    let mut last = st[1];
    if let Some(&at) = st.get(2)
        && let Some(below) = break_test(&lp.operators[at]).and_then(|c| call(c, ops.lt_int))
        && var(&below[0]) == Some(idx)
        && int(&below[1]) == Some(0)
    {
        last = at;
    }
    Some((*element, *get, last + 1))
}

/// The comprehension `comp`'s result variable and the store it is made in: the first statement
/// setting a variable from `OpGetField(<store>, …)`, and the result the block answers.
fn comprehension_result(ops: &Ops, comp: &Block) -> Option<(u16, u16)> {
    let st = statements(&comp.operators);
    let r = var(&comp.operators[*st.last()?])?;
    for i in &st {
        if let Value::Set(x, v) = comp.operators[*i].unspan()
            && *x == r
            && let Some(a) = call(v, ops.get_field)
        {
            return Some((r, var(&a[0])?));
        }
    }
    None
}

/// How the producer pushes: a scalar push operator, or a RECORD append — `E = OpNewRecord(R, …)`,
/// `OpCopyRecord(B, OpGetField(E, …), …)` and `OpFinishRecord(R, E, …)` copying the built record
/// `B` into the vector, the three statements ending at list position `finish_at`.
#[derive(Clone, Copy)]
enum Push {
    Scalar(u32),
    Record {
        built: u16,
        finish_at: usize,
        tp: i32,
    },
}

/// The record append at statement `k` of `list` (whose statement positions are `st`): the
/// built record, the finish's position and the record's type, when the append is the list's
/// last three statements, or those followed only by a free (`OpFreeRef`,
/// `OpFreeRefIfDistinct`) — the built record's or the copy it was lifted into, which the walk's
/// body, reading only, runs before.
fn record_push(ops: &Ops, list: &[Value], st: &[usize], k: usize, r: u16) -> Option<Push> {
    let Value::Set(elm, new) = list[st[k]].unspan() else {
        return None;
    };
    if call(new, ops.new_record)?.first().and_then(var)? != r {
        return None;
    }
    let copy = call(&list[*st.get(k + 1)?], ops.copy_record)?;
    let built = var(copy.first()?)?;
    let place = call(copy.get(1)?, ops.get_field)?;
    if var(place.first()?)? != *elm {
        return None;
    }
    let tp = int(place.get(2)?)?;
    let finish_at = *st.get(k + 2)?;
    let fin = call(&list[finish_at], ops.finish_record)?;
    if var(fin.first()?)? != r || var(fin.get(1)?)? != *elm {
        return None;
    }
    let ends = match &st[k + 3..] {
        [] => true,
        [f] => {
            call(&list[*f], ops.free_if_distinct).is_some()
                || call(&list[*f], ops.free_ref).is_some()
        }
        _ => false,
    };
    ends.then_some(Push::Record {
        built,
        finish_at,
        tp,
    })
}

/// Where `r` is pushed in `comp`: the path of operator positions down to the one push, and how.
/// The push must end a loop's own list — a scalar push its last statement, a record append its
/// last three, before only the free of the built record — a loop that lies in no other loop of
/// the comprehension.  `None` for no push, two, or a push anywhere else.
fn push_site(ops: &Ops, comp: &Block, r: u16) -> Option<(Vec<usize>, Push)> {
    struct Found {
        path: Vec<usize>,
        push: Option<Push>,
    }
    fn find(
        ops: &Ops,
        list: &[Value],
        r: u16,
        depth: usize,
        loop_list: bool,
        path: &mut Vec<usize>,
        out: &mut Vec<Found>,
    ) {
        let st = statements(list);
        let final_at = st.last().copied();
        let in_loop = depth == 1 && loop_list;
        for (i, v) in list.iter().enumerate() {
            path.push(i);
            match v.unspan() {
                Value::Call(d, a) if ops.is_push(*d) && a.first().and_then(var) == Some(r) => {
                    out.push(Found {
                        path: path.clone(),
                        push: (in_loop && final_at == Some(i)).then_some(Push::Scalar(*d)),
                    });
                }
                Value::Set(_, new)
                    if call(new, ops.new_record)
                        .and_then(|a| a.first().and_then(var))
                        .is_some_and(|t| t == r) =>
                {
                    let k = st.iter().position(|x| *x == i).expect("a statement");
                    out.push(Found {
                        path: path.clone(),
                        push: if in_loop {
                            record_push(ops, list, &st, k, r)
                        } else {
                            None
                        },
                    });
                }
                Value::Loop(b) => find(ops, &b.operators, r, depth + 1, true, path, out),
                // An earlier fusion's walk (`fuse`) is the loop's body continued: last in the
                // loop's list, a push last in it is last in the loop.
                Value::Block(b) if b.name == STREAM_WALK => {
                    let tail = loop_list && final_at == Some(i);
                    find(ops, &b.operators, r, depth, tail, path, out);
                }
                Value::Block(b) => find(ops, &b.operators, r, depth, false, path, out),
                Value::Set(_, x) => {
                    if let Value::Block(b) = x.unspan() {
                        find(ops, &b.operators, r, depth, false, path, out);
                    }
                }
                _ => {}
            }
            path.pop();
        }
    }
    let mut out = Vec::new();
    find(ops, &comp.operators, r, 0, false, &mut Vec::new(), &mut out);
    match out.as_slice() {
        [f] => Some((f.path.clone(), f.push?)),
        _ => None,
    }
}

/// The list the push at `path` stands in, found again for the rewrite: the same descent as
/// [`push_site`].
fn list_at<'a>(comp: &'a mut Block, path: &[usize]) -> Option<&'a mut Vec<Value>> {
    let mut list = &mut comp.operators;
    for &i in &path[..path.len() - 1] {
        list = match list.get_mut(i)?.unspan_mut() {
            Value::Loop(b) | Value::Block(b) => &mut b.operators,
            Value::Set(_, x) => match x.unspan_mut() {
                Value::Block(b) => &mut b.operators,
                _ => return None,
            },
            _ => return None,
        };
    }
    Some(list)
}

/// Does `body` hold a `break` that leaves the walk's loop (not only a loop inside the body)?
fn breaks_out(body: &[Value]) -> bool {
    fn walk(v: &Value, depth: u16) -> bool {
        match v.unspan() {
            Value::Break(n) => *n >= depth,
            Value::Loop(b) => b.operators.iter().any(|c| walk(c, depth + 1)),
            other => {
                let mut found = false;
                other.for_each_child(&mut |c| found = found || walk(c, depth));
                found
            }
        }
    }
    body.iter().any(|v| walk(v, 0))
}

/// What every step of the pass reads for one function: the definitions, the operator numbers,
/// the function's name (for the trace and the census) and how many times its code names each
/// variable.
#[derive(Clone, Copy)]
struct Pass<'a> {
    data: &'a Data,
    ops: &'a Ops,
    fname: &'a str,
    counts: &'a HashMap<u16, usize>,
}

/// A walk a pattern may fuse: its body, its element variable, the variables it may not name
/// (the vector, its index and the producer's result) and the results of the comprehensions
/// enclosing the pattern, which it may push into.
struct Walk<'b> {
    body: &'b [Value],
    element: u16,
    hidden: [u16; 3],
    fresh: &'b [u16],
}

/// Why the walk is not LOCAL against the producer, or `None` when it is.
fn walk_not_local(
    pass: &Pass,
    vars: &Function,
    walk: &Walk,
    producer: &Producer,
) -> Option<&'static str> {
    let mut body_named = BTreeSet::new();
    let mut body_set = BTreeSet::new();
    let mut push_targets = BTreeSet::new();
    let mut why = None;
    for v in walk.body {
        v.walk(&mut |n| {
            if let Some(x) = n.var_named_here() {
                body_named.insert(x);
            }
            match n {
                Value::Set(x, _) => {
                    body_set.insert(*x);
                }
                Value::Call(d, a) => {
                    let name = pass.data.def(*d).name();
                    if !name.starts_with("Op") {
                        why.get_or_insert("the walk calls a function");
                    } else if pass.ops.is_push(*d)
                        && let Some(t) = a.first().and_then(var)
                    {
                        push_targets.insert(t);
                    } else if !pure_op(name, a) {
                        why.get_or_insert("the walk may write a store or fault");
                    }
                }
                Value::CallRef(..) => {
                    why.get_or_insert("the walk calls through a function reference");
                }
                Value::Return(_) | Value::Yield(_) => {
                    why.get_or_insert("the walk returns or yields");
                }
                _ => {}
            }
        });
    }
    if why.is_some() {
        return why;
    }
    for x in &body_named {
        if *x == walk.element {
            continue;
        }
        if walk.hidden.contains(x) {
            return Some("the walk names the vector, its result or its index");
        }
        if walk.fresh.contains(x) && push_targets.contains(x) && !producer.named.contains(x) {
            // A push target: the result of a comprehension enclosing the pattern.  Every naming
            // of it must be a push's target.
            if push_target_read(pass, walk.body, *x) {
                return Some("the walk reads the result it pushes into");
            }
            continue;
        }
        if !crate::data::is_scalar(vars.tp(*x)) {
            return Some("the walk names a variable that is not a scalar");
        }
        if body_set.contains(x) {
            if producer.named.contains(x) {
                return Some("the walk sets a variable the producer names");
            }
        } else if producer.set.contains(x) {
            return Some("the walk reads a variable the producer sets");
        }
    }
    None
}

/// Does `body` name the push target `target` anywhere but as a push's target?
fn push_target_read(pass: &Pass, body: &[Value], target: u16) -> bool {
    let (mut mentions, mut push_count) = (0, 0);
    for v in body {
        v.walk(&mut |n| {
            mentions += usize::from(n.names_var_here(target));
            if let Value::Call(d, a) = n
                && pass.ops.is_push(*d)
                && a.first().and_then(var) == Some(target)
            {
                push_count += 1;
            }
        });
    }
    mentions != push_count
}

/// Why the producer `prod` is not LOCAL (needed when the walk can break out, which skips its
/// later turns), or `None`.  Local: it calls only operators that neither write nor raise, and
/// writes only its result `result`, its store, and variables named nowhere outside it
/// (`pass.counts` holds each variable's namings in the whole function).
fn producer_not_local(pass: &Pass, prod: &Value, result: u16, store: u16) -> Option<&'static str> {
    let mut inside: HashMap<u16, usize> = HashMap::new();
    prod.walk(&mut |n| {
        if let Some(x) = n.var_named_here() {
            *inside.entry(x).or_insert(0) += 1;
        }
    });
    let own = |x: u16| x == result || x == store || inside.get(&x) == pass.counts.get(&x);
    let mut why = None;
    prod.walk(&mut |n| match n {
        Value::Set(x, _) if !own(*x) => {
            why.get_or_insert("the walk breaks and the producer sets a variable named outside it");
        }
        Value::Call(d, a) => {
            let name = pass.data.def(*d).name();
            if !name.starts_with("Op") {
                why.get_or_insert("the walk breaks and the producer calls a function");
            } else if !pure_op(name, a) {
                let target = a.first().and_then(var);
                let pushes_result = pass.ops.is_push(*d) && target == Some(result);
                if !pushes_result && !target.is_some_and(own) {
                    why.get_or_insert(
                        "the walk breaks and the producer writes a store or may fault",
                    );
                }
            }
        }
        Value::CallRef(..) => {
            why.get_or_insert("the walk breaks and the producer calls through a reference");
        }
        _ => {}
    });
    why
}

/// How many times each variable is named in `code`.
fn name_counts(code: &Value) -> HashMap<u16, usize> {
    let mut out = HashMap::new();
    code.walk(&mut |n| {
        if let Some(x) = n.var_named_here() {
            *out.entry(x).or_insert(0) += 1;
        }
    });
    out
}

/// A walk over a fresh comprehension in a statement list: `V = {comprehension}` at `set_at`,
/// `I = -1` at `start_at` and the walk's loop at `loop_at`, with the walk's element variable, its
/// element read and where its body starts in the loop.
struct Pattern {
    set_at: usize,
    start_at: usize,
    loop_at: usize,
    vec: u16,
    idx: u16,
    element: u16,
    get: u32,
    body_at: usize,
    scope: u16,
}

/// The pattern at statement positions `set_at`, `start_at` and `loop_at` of `list`, if those
/// statements are one.
fn pattern_at(
    ops: &Ops,
    list: &[Value],
    set_at: usize,
    start_at: usize,
    loop_at: usize,
) -> Option<Pattern> {
    let (Value::Set(vec, prod), Value::Set(idx, start), Value::Loop(lp)) = (
        list[set_at].unspan(),
        list[start_at].unspan(),
        list[loop_at].unspan(),
    ) else {
        return None;
    };
    let Value::Block(comp) = prod.unspan() else {
        return None;
    };
    if comp.name != COMPREHENSION || int(start) != Some(-1) {
        return None;
    }
    let (element, get, body_at) = match_walk(ops, lp, *vec, *idx)?;
    Some(Pattern {
        set_at,
        start_at,
        loop_at,
        vec: *vec,
        idx: *idx,
        element,
        get,
        body_at,
        scope: lp.scope,
    })
}

/// Where the producer of pattern `pat` pushes — the path `fuse` splices the walk's body at — or
/// why the pattern may not fuse: the producer's shape, then the ORDER clause.
fn admit(
    pass: &Pass,
    vars: &Function,
    list: &[Value],
    pat: &Pattern,
    fresh: &[u16],
) -> Result<(Vec<usize>, Push), &'static str> {
    let (Value::Set(_, prod), Value::Loop(lp)) =
        (list[pat.set_at].unspan(), list[pat.loop_at].unspan())
    else {
        unreachable!("pattern_at matched these statements")
    };
    let Value::Block(comp) = prod.unspan() else {
        unreachable!("pattern_at matched a comprehension")
    };
    let (result, store) = comprehension_result(pass.ops, comp)
        .ok_or("the producer's result is not a fresh vector")?;
    let (path, push) = push_site(pass.ops, comp, result)
        .ok_or("the producer does not push once, last, in its outer loop")?;
    let same_kind = match push {
        Push::Scalar(op) => pass
            .ops
            .pairs
            .iter()
            .any(|(p, g)| *p == op && *g == pat.get),
        Push::Record { .. } => pat.get == pass.ops.get_vector_nullable,
    };
    if !same_kind {
        return Err("the walk reads another kind than the producer pushes");
    }
    // The result named only where the comprehension makes, fills and answers it: a record
    // append names it twice, at the new element and at the finish.
    let mut result_names = 0;
    for v in &comp.operators {
        v.walk(&mut |x| result_names += usize::from(x.names_var_here(result)));
    }
    let fills = if matches!(push, Push::Record { .. }) {
        2
    } else {
        1
    };
    if result_names != 2 + fills {
        return Err("the producer's result is named elsewhere");
    }
    let named_after = list[pat.loop_at + 1..]
        .iter()
        .any(|v| v.reads_var(pat.vec) || v.reads_var(pat.idx));
    if named_after {
        return Err("the vector or its index is named after the walk");
    }
    let walk = Walk {
        body: &lp.operators[pat.body_at..],
        element: pat.element,
        hidden: [pat.vec, pat.idx, result],
        fresh,
    };
    if let Some(why) = walk_not_local(pass, vars, &walk, &names(prod)) {
        return Err(why);
    }
    if breaks_out(walk.body)
        && let Some(why) = producer_not_local(pass, prod, result, store)
    {
        return Err(why);
    }
    Ok((path, push))
}

/// The name of the block a fused walk's body runs in, at the push (`fuse`).
const STREAM_WALK: &str = "stream walk";

/// Fuse admitted pattern `pat`: the walk's body replaces the push at `path`, the element bound
/// to the pushed value — for a record append, to a VIEW of the built record (`OpGetField(B, 0,
/// tp)`, the projection a record view is spelled in, so binding it copies nothing), the
/// append's three statements replaced and the built record's free kept after the body — and
/// the index and the walk go.
fn fuse(ops: &Ops, list: &mut Vec<Value>, pat: &Pattern, path: &[usize], push: Push) {
    let Value::Loop(lp) = list[pat.loop_at].unspan() else {
        unreachable!("pattern_at matched the walk's loop")
    };
    let body: Vec<Value> = lp.operators[pat.body_at..].to_vec();
    let walk_scope = lp.scope;
    let Value::Set(_, prod) = list[pat.set_at].unspan_mut() else {
        unreachable!("pattern_at matched the producer's set")
    };
    let Value::Block(comp) = prod.unspan_mut() else {
        unreachable!("pattern_at matched a comprehension")
    };
    let push_list = list_at(comp, path).expect("push_site's path leads to the push");
    let push_at = *path.last().expect("a push path is never empty");
    let (pushed, end) = match push {
        Push::Scalar(_) => {
            let Value::Call(_, args) = push_list[push_at].unspan_mut() else {
                unreachable!("push_site found a push call")
            };
            (std::mem::replace(&mut args[1], Value::Null), push_at)
        }
        Push::Record {
            built,
            finish_at,
            tp,
        } => (
            Value::Call(
                ops.get_field,
                vec![Value::Var(built), Value::Int(0), Value::Int(tp)],
            ),
            finish_at,
        ),
    };
    let mut with = vec![Value::Set(pat.element, Box::new(pushed))];
    with.extend(body);
    // `@FR-B-Scope` — the element and the body's own locals belong to the walk's scope, whose
    // loop goes: they keep it as a block at the push, so every use stays inside its scope.
    let moved = Value::Block(Box::new(crate::data::Block {
        name: STREAM_WALK,
        operators: with,
        result: crate::data::Type::Void,
        scope: walk_scope,
        var_size: 0,
    }));
    push_list.splice(push_at..=end, [moved]);
    list.remove(pat.loop_at);
    list.remove(pat.start_at);
}

/// Fuse every pattern in `list` that `admit` passes; answers how many.
fn fuse_list(pass: &Pass, vars: &mut Function, list: &mut Vec<Value>, fresh: &[u16]) -> usize {
    let mut fused = 0;
    let mut from = 0;
    loop {
        let stmts = statements(list);
        let Some(first) = stmts.iter().position(|i| *i >= from) else {
            break;
        };
        if first + 2 >= stmts.len() {
            break;
        }
        let (set_at, start_at, loop_at) = (stmts[first], stmts[first + 1], stmts[first + 2]);
        from = set_at + 1;
        let Some(pat) = pattern_at(pass.ops, list, set_at, start_at, loop_at) else {
            continue;
        };
        let fname = pass.fname;
        let scope = pat.scope;
        match admit(pass, vars, list, &pat, fresh) {
            Ok((path, push)) => {
                if let Push::Record { built, .. } = push {
                    // The element views the built record now, not the vector's.
                    vars.make_independent(pat.element, pat.vec);
                    vars.depend(pat.element, built);
                }
                fuse(pass.ops, list, &pat, &path, push);
                fused += 1;
                if trace() {
                    eprintln!("stream: {fname} loop{scope} fused");
                }
            }
            Err(why) => {
                crate::rewrite_census::declined_in("R-Stream", fname, &format!("loop{scope}"), why);
                if trace() {
                    eprintln!("stream: {fname} loop{scope} declined: {why}");
                }
            }
        }
    }
    fused
}

/// Bottom-up over `v`: the lists inside are fused first, so a chain fuses stage by stage.
/// `fresh` holds the results of the comprehensions that enclose the node; `scope` is the scope
/// of the block `v` stands in.
fn rewrite(
    pass: &Pass,
    vars: &mut Function,
    v: &mut Value,
    fresh: &mut Vec<u16>,
    scope: u16,
) -> usize {
    let mut n = 0;
    let own = match v.unspan() {
        Value::Block(b) if b.name == COMPREHENSION => {
            comprehension_result(pass.ops, b).map(|(r, _)| r)
        }
        _ => None,
    };
    if let Some(r) = own {
        fresh.push(r);
    }
    let inner = match v.unspan() {
        Value::Block(b) | Value::Loop(b) => b.scope,
        _ => scope,
    };
    v.for_each_child_mut(&mut |c| {
        n += rewrite(pass, vars, c, fresh, inner);
    });
    let list = match v {
        Value::Block(b) | Value::Loop(b) => Some(&mut b.operators),
        Value::Span(s) => match &mut s.1 {
            Value::Block(b) | Value::Loop(b) => Some(&mut b.operators),
            _ => None,
        },
        _ => None,
    };
    if let Some(list) = list {
        n += fuse_list(pass, vars, list, fresh);
    }
    if own.is_some() {
        fresh.pop();
    }
    n + walker_call(pass, vars, v, fresh, scope)
}

/// `p` when `f` is a WALKER of its parameter `p`: a `const vector` of scalars its body names in
/// one place, `X = p`, the source of a forward walk; `f` has a loft body that does not call `f`,
/// yields nothing and returns only as its last statement.
fn walker_param(data: &Data, f: u32) -> Result<u16, &'static str> {
    let def = data.def(f);
    let def_body = data.body(f);
    if def.def_type != DefType::Function {
        return Err("the callee is not a function");
    }
    let Value::Block(body) = def_body.code().unspan() else {
        return Err("the callee has no body block");
    };
    let Some(&last) = statements(&body.operators).last() else {
        return Err("the callee's body is empty");
    };
    let mut bad = false;
    for (i, op) in body.operators.iter().enumerate() {
        op.walk(&mut |n| match n {
            Value::Call(d, _) if *d == f => bad = true,
            Value::Yield(_) => bad = true,
            Value::Return(_) if i != last || !matches!(op.unspan(), Value::Return(_)) => {
                bad = true;
            }
            _ => {}
        });
    }
    if bad {
        return Err("the callee calls itself, yields, or returns before its end");
    }
    let counts = name_counts(def_body.code());
    let attrs = def.attributes();
    let mut why = "no parameter is a vector of scalars";
    for p in 0..attrs.len() as u16 {
        let a = &attrs[p as usize];
        if !matches!(a.typedef.base(), crate::data::Type::Vector(e, _) if crate::data::is_scalar(e))
        {
            continue;
        }
        if !a.value_const {
            why = "the vector parameter is not `const`";
            continue;
        }
        if counts.get(&p) != Some(&1) {
            why = "the vector parameter is named more than once";
            continue;
        }
        let mut sources = 0;
        def_body.code().walk(&mut |n| {
            if let Value::Set(_, e) = n
                && var(e) == Some(p)
            {
                sources += 1;
            }
        });
        if sources != 1 {
            why = "the vector parameter is not a walk's source";
            continue;
        }
        return Ok(p);
    }
    Err(why)
}

/// Why the statements of a walker before its walk could be seen running before the producer
/// instead of after it, or `None`: each calls only operators that neither write a store nor
/// raise (`stmts` are `f`'s own, so the variables they set are its locals), and reads no
/// stored data unless the producer writes nothing outside itself (`prod_local`).
fn prologue_not_quiet(
    data: &Data,
    stmts: &[Value],
    p: u16,
    prod_local: bool,
) -> Option<&'static str> {
    for s in stmts {
        let mut walk_here = false;
        s.walk(&mut |n| {
            if let Value::Set(_, e) = n
                && var(e) == Some(p)
            {
                walk_here = true;
            }
        });
        if walk_here {
            return match s.unspan() {
                Value::Block(b) => prologue_not_quiet(data, &b.operators, p, prod_local),
                Value::Set(..) => None,
                _ => Some("the walker reaches its walk through an expression"),
            };
        }
        if !quiet(data, s) {
            return Some("the walker does work before its walk");
        }
        if !prod_local && reads_store(data, s) {
            return Some("the walker reads stored data before its walk, which the producer writes");
        }
    }
    None
}

/// Does `v` read a store (an element, a field, a length)?
fn reads_store(data: &Data, v: &Value) -> bool {
    v.any_node(&mut |n| {
        matches!(n, Value::Call(d, _) if {
            let name = data.def(*d).name();
            name.starts_with("OpGet") || name.starts_with("OpLength")
        })
    })
}

/// Does `v` call only operators that neither write a store nor raise?
fn quiet(data: &Data, v: &Value) -> bool {
    !v.any_node(&mut |n| match n {
        Value::Call(d, a) => {
            let name = data.def(*d).name();
            !name.starts_with("Op") || !pure_op(name, a)
        }
        Value::CallRef(..) | Value::Return(_) | Value::Yield(_) => true,
        _ => false,
    })
}

/// `v` over the caller's names: each variable through `map`, each block in `scope`, the
/// callee's line markers dropped (its lines are not the caller's).
fn renamed(v: &mut Value, map: &HashMap<u16, u16>, scope: u16) {
    match v {
        Value::Var(x)
        | Value::Set(x, _)
        | Value::TupleGet(x, _)
        | Value::TuplePut(x, _, _)
        | Value::FnRefDnr(x)
        | Value::CallRef(x, _)
        | Value::Iter(x, _, _, _)
        | Value::FnRef(_, x, _) => {
            if let Some(t) = map.get(x) {
                *x = *t;
            }
        }
        Value::Block(b) | Value::Loop(b) => {
            b.scope = scope;
            b.operators.retain(|o| !matches!(o, Value::Line(_)));
        }
        // A span keeps its position; the node inside it is renamed as its child, below.
        Value::Span(_) => {}
        _ => {}
    }
    v.for_each_child_mut(&mut |c| renamed(c, map, scope));
}

/// A call the WALKER clause admits: the walker, its walked parameter `param` (whose argument,
/// at the same position, is the comprehension), and the parameters that are not scalars, each
/// with the caller's variable it reads in place.
struct WalkerSite<'p> {
    def: &'p crate::data::Definition,
    def_body: &'p crate::data::Body,
    param: u16,
    in_place: HashMap<u16, u16>,
}

/// The WALKER clause's admission of the call at `v`: `None` for a node that is no call of a loft
/// function with a comprehension argument, else the site or why the clause declines it.
fn walker_site<'p>(pass: &Pass<'p>, v: &Value) -> Option<Result<WalkerSite<'p>, &'static str>> {
    let Value::Call(f, args) = v.unspan() else {
        return None;
    };
    let at = args
        .iter()
        .position(|a| matches!(a.unspan(), Value::Block(b) if b.name == COMPREHENSION))?;
    let def = pass.data.def(*f);
    let def_body = pass.data.body(*f);
    if def.name().starts_with("Op") || matches!(def_body.code(), Value::Null) {
        return None;
    }
    Some(walker_admits(pass, def, def_body, *f, args, at))
}

/// [`walker_site`]'s tests, in order: the callee is a walker of the comprehension's parameter;
/// the parts that move to before the producer — the walker's statements before its walk and the
/// arguments after the comprehension — see what they read unchanged, which holds when the
/// producer writes nothing outside itself or when they read no stored data and no variable the
/// producer names; and every parameter that is not a scalar can be read in place.
fn walker_admits<'p>(
    pass: &Pass<'p>,
    def: &'p crate::data::Definition,
    def_body: &'p crate::data::Body,
    f: u32,
    args: &[Value],
    at: usize,
) -> Result<WalkerSite<'p>, &'static str> {
    let param = walker_param(pass.data, f)?;
    if usize::from(param) != at || args.len() != def.attributes().len() {
        return Err("the comprehension is not the walked argument");
    }
    let Value::Block(body) = def_body.code().unspan() else {
        return Err("the callee has no body block");
    };
    let producer = &args[at];
    let prod_local = match producer.unspan() {
        Value::Block(comp) => {
            comprehension_result(pass.ops, comp).is_some_and(|(result, store)| {
                producer_not_local(pass, producer, result, store).is_none()
            })
        }
        _ => false,
    };
    if let Some(why) = prologue_not_quiet(pass.data, &body.operators, param, prod_local) {
        return Err(why);
    }
    let named = names(producer).named;
    for a in &args[at + 1..] {
        let mut reads_named = false;
        a.walk(&mut |n| reads_named |= n.var_named_here().is_some_and(|x| named.contains(&x)));
        if !quiet(pass.data, a) || (!prod_local && (reads_named || reads_store(pass.data, a))) {
            return Err("an argument after the comprehension could see it move");
        }
    }
    // A parameter that is not a scalar names the caller's value, as the call's does: its
    // argument must be a plain variable, read in place — bound to a fresh local it would be a
    // copy, made after the scope pass and so never freed.  In place it must still be the value
    // the call was handed: the producer does not name it, and the walker never assigns it.
    let callee = &def_body.variables;
    let mut in_place = HashMap::new();
    for (x, a) in args.iter().enumerate() {
        let x = x as u16;
        if x == param || crate::data::is_scalar(callee.tp(x)) {
            continue;
        }
        let assigned = def_body
            .code()
            .any_node(&mut |n| matches!(n, Value::Set(y, _) if *y == x));
        match var(a) {
            Some(v) if !named.contains(&v) && !assigned => {
                in_place.insert(x, v);
            }
            _ => {
                return Err(
                    "a record or text argument is not a plain variable the producer leaves alone",
                );
            }
        }
    }
    Ok(WalkerSite {
        def,
        def_body,
        param,
        in_place,
    })
}

/// The copy of the walker's body that replaces the call with `args` at `site`, over fresh caller
/// locals added to `vars` in `scope`: every other argument bound first, in order — a bare `null`
/// as its parameter's typed null, since bound by an assignment a bare `null` writes nothing on
/// the interpreter, where a call fills the parameter's sentinel — and the comprehension where
/// the parameter was read.  Answers the copy and each callee variable's caller name.
fn walker_copy(
    pass: &Pass,
    vars: &mut Function,
    site: &WalkerSite,
    args: &[Value],
    scope: u16,
) -> Result<(Value, HashMap<u16, u16>), &'static str> {
    let callee = &site.def_body.variables;
    let mut map = site.in_place.clone();
    for x in 0..callee.count() {
        if x == site.param || map.contains_key(&x) {
            continue;
        }
        // A compiler local's copy stays a compiler local (`__`-named: no user can name it, and
        // codegen's store-span check exempts it as it exempts the original).
        let name = callee.name(x);
        let prefix = if callee.label(x).starts_with("__") {
            format!("_iw{name}")
        } else {
            format!("iw_{name}")
        };
        let t = vars.add_unique(&prefix, callee.tp(x), scope);
        map.insert(x, t);
    }
    let mut operators = Vec::new();
    for (x, a) in args.iter().enumerate() {
        let x = x as u16;
        if x == site.param || site.in_place.contains_key(&x) {
            continue;
        }
        let a = if matches!(a.unspan(), Value::Null) {
            typed_null(pass.data, callee.tp(x)).ok_or("a null argument has no typed null here")?
        } else {
            a.clone()
        };
        operators.push(Value::Set(map[&x], Box::new(a)));
    }
    let Value::Block(body) = site.def_body.code().unspan() else {
        unreachable!("walker_admits read the walker's body block")
    };
    let mut stmts: Vec<Value> = body
        .operators
        .iter()
        .filter(|o| !matches!(o, Value::Line(_)))
        .cloned()
        .collect();
    if let Some(Value::Return(e)) = stmts.last().map(Value::unspan) {
        let e = (**e).clone();
        *stmts.last_mut().expect("the last statement was just read") = e;
    }
    let mut comp = Some(args[usize::from(site.param)].clone());
    for s in &mut stmts {
        renamed(s, &map, scope);
        place_source(s, site.param, &mut comp);
    }
    operators.extend(stmts);
    let copy = Value::Block(Box::new(Block {
        name: "Inline",
        operators,
        result: site.def.returned.clone(),
        scope,
        var_size: 0,
    }));
    Ok((copy, map))
}

/// Does the copy fuse the walker's walk?  The vector it read is then named once more only:
/// where it is set to the comprehension.
fn walker_fused(copy: &Value, map: &HashMap<u16, u16>) -> bool {
    map.values().any(|t| {
        let (mut sets, mut mentions) = (0, 0);
        copy.walk(&mut |n| {
            mentions += usize::from(n.names_var_here(*t));
            if let Value::Set(x, e) = n
                && x == t
                && matches!(e.unspan(), Value::Block(b) if b.name == COMPREHENSION)
            {
                sets += 1;
            }
        });
        sets == 1 && mentions == 1
    })
}

/// The WALKER clause at `v`: a call of a walker whose argument for the walked parameter is a
/// comprehension becomes the walker's body over fresh locals ([`walker_copy`]) when the walk
/// then fuses; a declined copy is dropped whole, the caller's variables with it.  Answers how
/// many vectors that removed (the walk's and any the copy fused besides).
fn walker_call(
    pass: &Pass,
    vars: &mut Function,
    v: &mut Value,
    fresh: &mut Vec<u16>,
    scope: u16,
) -> usize {
    let Some(admitted) = walker_site(pass, v) else {
        return 0;
    };
    let Value::Call(f, args) = v.unspan() else {
        unreachable!("walker_site matched a call")
    };
    let callee = pass.data.def(*f).name();
    let fname = pass.fname;
    let decline = |why: &'static str| {
        crate::rewrite_census::declined_in("R-Stream/walker", fname, callee, why);
        if trace() {
            eprintln!("stream: {fname} walker {callee} declined: {why}");
        }
    };
    let site = match admitted {
        Ok(site) => site,
        Err(why) => {
            decline(why);
            return 0;
        }
    };
    let saved = vars.clone();
    let (mut copy, map) = match walker_copy(pass, vars, &site, args, scope) {
        Ok(made) => made,
        Err(why) => {
            *vars = saved;
            decline(why);
            return 0;
        }
    };
    let counts = name_counts(&copy);
    let inner = Pass {
        counts: &counts,
        ..*pass
    };
    let n = rewrite(&inner, vars, &mut copy, fresh, scope);
    if !walker_fused(&copy, &map) {
        // The call keeps its arguments, whose own fusions were made before the copy.
        *vars = saved;
        decline("the walker's walk does not fuse");
        return 0;
    }
    crate::rewrite_census::fired("R-Stream/walker", 1);
    if trace() {
        eprintln!("stream: {fname} walker {callee} fused");
    }
    *v = copy;
    n
}

/// The typed null a parameter of type `tp` is filled with, for the value types whose null is a
/// sentinel of their own; `None` for any other type.
fn typed_null(data: &Data, tp: &crate::data::Type) -> Option<Value> {
    use crate::data::Type;
    let op = match tp.base() {
        Type::Integer(_) => "OpConvIntFromNull",
        Type::Float => "OpConvFloatFromNull",
        Type::Single => "OpConvSingleFromNull",
        Type::Boolean => "OpConvBoolFromNull",
        Type::Character => "OpConvCharacterFromNull",
        Type::Text(_) => "OpConvTextFromNull",
        _ => return None,
    };
    Some(Value::Call(data.def_nr(op), Vec::new()))
}

/// Put the comprehension where the walker read its parameter: `X = p` becomes `X = A`.
fn place_source(v: &mut Value, p: u16, comp: &mut Option<Value>) {
    if comp.is_none() {
        return;
    }
    if let Value::Set(_, e) = v
        && var(e) == Some(p)
    {
        if let Some(c) = comp.take() {
            **e = c;
        }
        return;
    }
    v.for_each_child_mut(&mut |c| place_source(c, p, comp));
}

/// `@FR-R-Stream` over every function: answers how many vector builds it removes.
pub fn rewrite_program(data: &mut Data) -> usize {
    if off() {
        return 0;
    }
    let ops = Ops::new(data);
    let mut total = 0;
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function || matches!(def_body.code(), Value::Null) {
            continue;
        }
        let has = def_body
            .code()
            .any_node(&mut |n| matches!(n, Value::Block(b) if b.name == COMPREHENSION));
        if !has {
            continue;
        }
        let fname = def.name().to_string();
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        let mut vars = data.bodies[d as usize].variables.clone();
        let counts = name_counts(&code);
        let pass = Pass {
            data,
            ops: &ops,
            fname: &fname,
            counts: &counts,
        };
        let n = rewrite(&pass, &mut vars, &mut code, &mut Vec::new(), 0);
        data.bodies[d as usize].code = code;
        if n > 0 {
            data.set_body(d, vars);
            data.bodies[d as usize].variables.reset_intervals();
            crate::scopes::compute_function_intervals(data, d);
            crate::scopes::assign_function_slots(data, d);
            total += n;
        }
    }
    crate::rewrite_census::fired("R-Stream", total);
    total
}
