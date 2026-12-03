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

/// Every variable `v` names, and every variable it sets.
fn names(v: &Value) -> (BTreeSet<u16>, BTreeSet<u16>) {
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
    (named, set)
}

/// The walk over `vec` at index `idx` the loop `lp` is: its element variable, the element read
/// operator, and where its body starts in `lp.operators`.
#[expect(
    clippy::similar_names,
    reason = "`elem` / `elm`: the IR's own names for the read element and the walk variable"
)]
fn match_walk(ops: &Ops, lp: &Block, vec: u16, idx: u16) -> Option<(u16, u32, usize)> {
    let st = statements(&lp.operators);
    if st.len() < 2 {
        return None;
    }
    let Value::Set(elm, next) = lp.operators[st[0]].unspan() else {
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
    if gargs.len() != 2 || int(&gargs[1])? != 0 || !ops.pairs.iter().any(|(_, g)| g == get) {
        return None;
    }
    let elem = call(&gargs[0], ops.get_vector_nullable)?;
    if var(&elem[0])? != vec || var(&elem[2])? != idx {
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
    Some((*elm, *get, last + 1))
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

/// Where `r` is pushed in `comp`: the path of operator positions down to the one push, and its
/// operator.  The push must be the last statement of a loop's own list, a loop that lies in no
/// other loop of the comprehension.  `None` for no push, two, or a push anywhere else.
#[expect(
    clippy::similar_names,
    reason = "`list` / `last`: the statement list and its last statement"
)]
fn push_site(ops: &Ops, comp: &Block, r: u16) -> Option<(Vec<usize>, u32)> {
    struct Found {
        path: Vec<usize>,
        op: u32,
        ok: bool,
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
        let last = statements(list).last().copied();
        for (i, v) in list.iter().enumerate() {
            path.push(i);
            match v.unspan() {
                Value::Call(d, a) if ops.is_push(*d) && a.first().and_then(var) == Some(r) => {
                    out.push(Found {
                        path: path.clone(),
                        op: *d,
                        ok: depth == 1 && loop_list && last == Some(i),
                    });
                }
                Value::Loop(b) => find(ops, &b.operators, r, depth + 1, true, path, out),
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
        [f] if f.ok => Some((f.path.clone(), f.op)),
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

/// Why the walk body `body` is not LOCAL against the producer, or `None` when it is.
#[expect(
    clippy::too_many_arguments,
    clippy::similar_names,
    reason = "the walk's facts read from the pattern, each its own argument; `named` / `names` \
              count one thing two ways"
)]
fn walk_not_local(
    data: &Data,
    ops: &Ops,
    vars: &Function,
    body: &[Value],
    elm: u16,
    hidden: &[u16],
    fresh: &[u16],
    producer: (&BTreeSet<u16>, &BTreeSet<u16>),
) -> Option<&'static str> {
    let (p_named, p_set) = producer;
    let mut named = BTreeSet::new();
    let mut set = BTreeSet::new();
    let mut pushed = BTreeSet::new();
    let mut why = None;
    for v in body {
        v.walk(&mut |n| {
            if let Some(x) = n.var_named_here() {
                named.insert(x);
            }
            match n {
                Value::Set(x, _) => {
                    set.insert(*x);
                }
                Value::Call(d, a) => {
                    let name = data.def(*d).name();
                    if !name.starts_with("Op") {
                        why.get_or_insert("the walk calls a function");
                    } else if ops.is_push(*d)
                        && let Some(t) = a.first().and_then(var)
                    {
                        pushed.insert(t);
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
    for x in &named {
        if *x == elm {
            continue;
        }
        if hidden.contains(x) {
            return Some("the walk names the vector, its result or its index");
        }
        if fresh.contains(x) && pushed.contains(x) && !p_named.contains(x) {
            // A push target: the result of a comprehension enclosing the pattern.  Every naming
            // of it must be a push's target.
            let (mut names, mut pushes) = (0, 0);
            for v in body {
                v.walk(&mut |n| {
                    names += usize::from(n.names_var_here(*x));
                    if let Value::Call(d, a) = n
                        && ops.is_push(*d)
                        && a.first().and_then(var) == Some(*x)
                    {
                        pushes += 1;
                    }
                });
            }
            if names != pushes {
                return Some("the walk reads the result it pushes into");
            }
            continue;
        }
        if !crate::data::is_scalar(vars.tp(*x)) {
            return Some("the walk names a variable that is not a scalar");
        }
        if set.contains(x) {
            if p_named.contains(x) {
                return Some("the walk sets a variable the producer names");
            }
        } else if p_set.contains(x) {
            return Some("the walk reads a variable the producer sets");
        }
    }
    None
}

/// Why the producer `prod` is not LOCAL (needed when the walk can break out, which skips its
/// later turns), or `None`.  Local: it calls only operators that neither write nor raise, and
/// writes only its result `r`, its store, and variables named nowhere outside it (`counts`
/// holds each variable's namings in the whole function).
fn producer_not_local(
    data: &Data,
    ops: &Ops,
    prod: &Value,
    r: u16,
    store: u16,
    counts: &HashMap<u16, usize>,
) -> Option<&'static str> {
    let mut inside: HashMap<u16, usize> = HashMap::new();
    prod.walk(&mut |n| {
        if let Some(x) = n.var_named_here() {
            *inside.entry(x).or_insert(0) += 1;
        }
    });
    let own = |x: u16| x == r || x == store || inside.get(&x) == counts.get(&x);
    let mut why = None;
    prod.walk(&mut |n| match n {
        Value::Set(x, _) if !own(*x) => {
            why.get_or_insert("the walk breaks and the producer sets a variable named outside it");
        }
        Value::Call(d, a) => {
            let name = data.def(*d).name();
            if !name.starts_with("Op") {
                why.get_or_insert("the walk breaks and the producer calls a function");
            } else if !pure_op(name, a) {
                let target = a.first().and_then(var);
                let pushes_r = ops.is_push(*d) && target == Some(r);
                if !pushes_r && !target.is_some_and(own) {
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

/// Fuse every pattern in `list` whose parts pass; answers how many.
#[expect(
    clippy::too_many_lines,
    clippy::many_single_char_names,
    clippy::similar_names,
    reason = "one pass over a statement list, matching the pattern in order; positions are \
              short names (`k`, `at`), `list` / `last` the list and its last statement"
)]
fn fuse_list(
    data: &Data,
    ops: &Ops,
    vars: &Function,
    list: &mut Vec<Value>,
    fresh: &[u16],
    fname: &str,
    counts: &HashMap<u16, usize>,
) -> usize {
    let mut fused = 0;
    let mut at = 0;
    loop {
        let st = statements(list);
        let Some(k) = st.iter().position(|i| *i >= at) else {
            break;
        };
        if k + 2 >= st.len() {
            break;
        }
        let (a, b, c) = (st[k], st[k + 1], st[k + 2]);
        at = a + 1;
        let (Value::Set(vec, prod), Value::Set(idx, start), Value::Loop(lp)) =
            (list[a].unspan(), list[b].unspan(), list[c].unspan())
        else {
            continue;
        };
        let Value::Block(comp) = prod.unspan() else {
            continue;
        };
        if comp.name != COMPREHENSION || int(start) != Some(-1) {
            continue;
        }
        let (vec, idx) = (*vec, *idx);
        let Some((elm, get, body_at)) = match_walk(ops, lp, vec, idx) else {
            continue;
        };
        let scope = lp.scope;
        let decline = |why: &'static str| {
            crate::rewrite_census::declined_in("R-Stream", fname, &format!("loop{scope}"), why);
            if trace() {
                eprintln!("stream: {fname} loop{scope} declined: {why}");
            }
        };
        let Some((r, store)) = comprehension_result(ops, comp) else {
            decline("the producer's result is not a fresh vector");
            continue;
        };
        let Some((path, push_op)) = push_site(ops, comp, r) else {
            decline("the producer does not push once, last, in its outer loop");
            continue;
        };
        if !ops.pairs.iter().any(|(p, g)| *p == push_op && *g == get) {
            decline("the walk reads another kind than the producer pushes");
            continue;
        }
        // `r` named only where the comprehension makes, fills and answers it.
        let r_names = {
            let mut n = 0;
            comp.operators
                .iter()
                .for_each(|v| v.walk(&mut |x| n += usize::from(x.names_var_here(r))));
            n
        };
        if r_names != 3 {
            decline("the producer's result is named elsewhere");
            continue;
        }
        let body = &lp.operators[body_at..];
        let after_named = list[c + 1..]
            .iter()
            .any(|v| v.reads_var(vec) || v.reads_var(idx));
        if after_named {
            decline("the vector or its index is named after the walk");
            continue;
        }
        let (p_named, p_set) = names(prod);
        if let Some(why) = walk_not_local(
            data,
            ops,
            vars,
            body,
            elm,
            &[vec, idx, r],
            fresh,
            (&p_named, &p_set),
        ) {
            decline(why);
            continue;
        }
        if breaks_out(body)
            && let Some(why) = producer_not_local(data, ops, prod, r, store, counts)
        {
            decline(why);
            continue;
        }
        // Admitted: the walk's body replaces the push, the element bound to the pushed value.
        let body: Vec<Value> = body.to_vec();
        let Value::Set(_, prod) = list[a].unspan_mut() else {
            unreachable!()
        };
        let Value::Block(comp) = prod.unspan_mut() else {
            unreachable!()
        };
        let Some(push_list) = list_at(comp, &path) else {
            unreachable!("push_site's path leads to the push");
        };
        let last = *path.last().unwrap();
        let Value::Call(_, args) = push_list[last].unspan_mut() else {
            unreachable!()
        };
        let pushed = std::mem::replace(&mut args[1], Value::Null);
        let mut with = vec![Value::Set(elm, Box::new(pushed))];
        with.extend(body);
        push_list.splice(last..=last, with);
        list.remove(c);
        list.remove(b);
        fused += 1;
        if trace() {
            eprintln!("stream: {fname} loop{scope} fused");
        }
    }
    fused
}

/// Bottom-up over `v`: the lists inside are fused first, so a chain fuses stage by stage.
/// `fresh` holds the results of the comprehensions that enclose the node.
fn rewrite(
    data: &Data,
    ops: &Ops,
    vars: &Function,
    v: &mut Value,
    fresh: &mut Vec<u16>,
    fname: &str,
    counts: &HashMap<u16, usize>,
) -> usize {
    let mut n = 0;
    let own = match v.unspan() {
        Value::Block(b) if b.name == COMPREHENSION => comprehension_result(ops, b).map(|(r, _)| r),
        _ => None,
    };
    if let Some(r) = own {
        fresh.push(r);
    }
    v.for_each_child_mut(&mut |c| n += rewrite(data, ops, vars, c, fresh, fname, counts));
    let list = match v {
        Value::Block(b) | Value::Loop(b) => Some(&mut b.operators),
        Value::Span(s) => match &mut s.1 {
            Value::Block(b) | Value::Loop(b) => Some(&mut b.operators),
            _ => None,
        },
        _ => None,
    };
    if let Some(list) = list {
        n += fuse_list(data, ops, vars, list, fresh, fname, counts);
    }
    if own.is_some() {
        fresh.pop();
    }
    n
}

/// `@FR-R-Stream` over every function: answers how many vectors are no longer built.
pub fn rewrite_program(data: &mut Data) -> usize {
    if off() {
        return 0;
    }
    let ops = Ops::new(data);
    let mut total = 0;
    for d in 0..data.definitions() {
        let def = data.def(d);
        if def.def_type != DefType::Function || matches!(def.code(), Value::Null) {
            continue;
        }
        let has = def
            .code()
            .any_node(&mut |n| matches!(n, Value::Block(b) if b.name == COMPREHENSION));
        if !has {
            continue;
        }
        let fname = def.name().to_string();
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        let vars = data.definitions[d as usize].variables.clone();
        let names = name_counts(&code);
        let n = rewrite(
            data,
            &ops,
            &vars,
            &mut code,
            &mut Vec::new(),
            &fname,
            &names,
        );
        data.definitions[d as usize].code = code;
        if n > 0 {
            data.definitions[d as usize].variables.reset_intervals();
            crate::scopes::compute_function_intervals(data, d);
            crate::scopes::assign_function_slots(data, d);
            total += n;
        }
    }
    crate::rewrite_census::fired("R-Stream", total);
    total
}
