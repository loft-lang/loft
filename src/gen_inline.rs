// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks
//! `@FR-R-GenInline` — a generator that one `for` makes and walks, and that nothing else
//! names, is not made: its body runs where the loop stood, and the loop's body runs at the
//! `yield`, its element bound to the yielded value.  Decided in the IR phase for both backends.
//!
//! The shape, in one statement list: `G = gen(args)`, later the loop whose first statements
//! are `x = OpCoroutineNext(G)` and the exhausted test, and `OpFreeRef(G)` where the scope
//! pass released it.  `G` is named nowhere else, so nothing can step, peek or count it.
//!
//! The callee is admitted when what it holds needs no release: its parameters are numbers,
//! functions and cursors, it yields a number at ONE statement, and it frees nothing but a
//! cursor parameter.  A cursor parameter whose argument is itself an admitted generator call,
//! and which the callee walks in one loop outside every other loop, is inlined the same way,
//! so a chain becomes one loop.  Any other cursor argument stays a cursor, and then the
//! consuming body may not leave the loop early: the callee's own release would be skipped.
//!
//! A function parameter whose argument is a function by number is called directly.  The
//! arguments are evaluated where the generator was made, in their order.
//!
//! `LOFT_NO_GEN_INLINE=1` keeps every generator; `LOFT_TRACE_GEN_INLINE=1` names each site
//! inlined or declined, and why.

use crate::data::{Block, Data, DefType, Type, Value};
use crate::variables::Function;
use std::collections::HashMap;

fn off() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_GEN_INLINE").is_ok_and(|v| v != "0"))
}

fn trace() -> bool {
    crate::env_once!(std::env::var("LOFT_TRACE_GEN_INLINE").is_ok_and(|v| v != "0"))
}

/// The deepest chain of generators one site may inline.
const MAX_CHAIN: usize = 8;

struct Ops {
    next: u32,
    exhausted: u32,
    free_ref: u32,
    /// `OpCursorSetPos`: the position a collection cursor notes for whoever holds it.
    set_pos: u32,
}

struct Pass<'a> {
    data: &'a Data,
    ops: Ops,
    fname: &'a str,
    /// The pass before the walk decision and the scope pass (the VECTOR clause).
    early: bool,
}

/// A value that needs no release and is copied by its bytes; a nullable one has the same
/// shape (`@FR-N-Shape`).
fn scalar(t: &Type) -> bool {
    matches!(
        t.base(),
        Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Enum(_, false, _)
    )
}

fn var(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Var(x) => Some(*x),
        _ => None,
    }
}

/// How many nodes of `code` name variable `x`, in any of the spellings that carry a variable.
fn mentions(code: &Value, x: u16) -> usize {
    let mut n = 0;
    code.walk(&mut |v| match v {
        Value::Var(y)
        | Value::Set(y, _)
        | Value::TupleGet(y, _)
        | Value::TuplePut(y, _, _)
        | Value::FnRefDnr(y)
        | Value::CallRef(y, _)
        | Value::Iter(y, _, _, _)
        | Value::FnRef(_, y, _)
            if *y == x =>
        {
            n += 1;
        }
        _ => {}
    });
    n
}

fn count(code: &Value, pred: &mut impl FnMut(&Value) -> bool) -> usize {
    let mut n = 0;
    code.walk(&mut |v| {
        if pred(v) {
            n += 1;
        }
    });
    n
}

/// Is the node `v` itself (a span around it does not count) the release of variable `x`?
fn is_free_of(ops: &Ops, v: &Value, x: u16) -> bool {
    matches!(v, Value::Call(op, a) if *op == ops.free_ref && a.len() == 1 && var(&a[0]) == Some(x))
}

/// The element variable of the loop `lp` and where its body starts, when its first statements
/// step cursor `g` and leave at its end.
fn header(ops: &Ops, lp: &Block, g: u16) -> Option<(u16, usize)> {
    let at: Vec<usize> = (0..lp.operators.len())
        .filter(|&i| !matches!(lp.operators[i], Value::Line(_)))
        .collect();
    if at.len() < 2 {
        return None;
    }
    let Value::Set(elem, step) = lp.operators[at[0]].unspan() else {
        return None;
    };
    let Value::Call(step_op, step_args) = step.unspan() else {
        return None;
    };
    if *step_op != ops.next || step_args.len() != 2 || var(&step_args[0]) != Some(g) {
        return None;
    }
    let Value::If(test, then, other) = lp.operators[at[1]].unspan() else {
        return None;
    };
    let Value::Call(test_op, test_args) = test.unspan() else {
        return None;
    };
    if *test_op != ops.exhausted || test_args.len() != 1 || var(&test_args[0]) != Some(g) {
        return None;
    }
    if !matches!(other.unspan(), Value::Null) {
        return None;
    }
    let Value::Block(leaving) = then.unspan() else {
        return None;
    };
    let mut leave = leaving
        .operators
        .iter()
        .filter(|o| !matches!(o, Value::Line(_)));
    if !matches!(leave.next().map(Value::unspan), Some(Value::Break(0))) || leave.next().is_some() {
        return None;
    }
    Some((*elem, at[1] + 1))
}

/// Where a statement holds the loop that steps a cursor.
#[derive(Clone, Copy)]
enum Held {
    /// The statement is that loop.
    Here,
    /// The statement is a block and the loop is this statement of it: where a `for` over a
    /// named cursor puts its loop.
    Inside(usize),
}

/// Where statement `v` holds the loop that steps cursor `g`.
fn site_loop(ops: &Ops, v: &Value, g: u16) -> Option<Held> {
    match v.unspan() {
        Value::Loop(lp) if header(ops, lp, g).is_some() => Some(Held::Here),
        Value::Block(b) => b
            .operators
            .iter()
            .position(|o| matches!(o.unspan(), Value::Loop(lp) if header(ops, lp, g).is_some()))
            .map(Held::Inside),
        _ => None,
    }
}

/// How the statements of a consuming body leave it: `out` for a `break` of the consuming loop,
/// `again` for its `continue`, `far` for a `return` or a jump to a loop around it.
#[derive(Default, Clone, Copy)]
struct Leaves {
    out: bool,
    again: bool,
    far: bool,
}

fn leaves(body: &[Value]) -> Leaves {
    fn walk(v: &Value, depth: u16, l: &mut Leaves) {
        match v.unspan() {
            Value::Break(n) if *n == depth => l.out = true,
            Value::Continue(n) if *n == depth => l.again = true,
            Value::Break(n) | Value::Continue(n) if *n > depth => l.far = true,
            Value::Return(_) => l.far = true,
            Value::Loop(b) => b.operators.iter().for_each(|c| walk(c, depth + 1, l)),
            other => other.for_each_child(&mut |c| walk(c, depth, l)),
        }
    }
    let mut l = Leaves::default();
    for v in body {
        walk(v, 0, &mut l);
    }
    l
}

/// What a parameter of an admitted callee becomes.
enum Param {
    /// Bound to a fresh local where the generator was made.
    Bound,
    /// A function by number: every call through the parameter calls it directly.
    Direct(u32),
    /// A cursor whose generator is inlined into the callee's loop over it.
    Inline(Box<Plan>),
    /// A vector the generator only reads: the caller's variable, read where it lies.
    InPlace(u16),
    /// A vector the generator reads at one place: the caller's field, read there.  The
    /// variable is the record the field is read from.
    Place(u16, Value),
}

/// The variable a chain of field reads starts at (`d.a.items`), when `v` is one.  Fallback
/// `None`: an element read evaluates an index and a call answers a value somebody must hold,
/// so neither is a place that reading later leaves the same.
fn field_root(data: &Data, v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Call(op, a)
            if data.def(*op).name == "OpGetField"
                && a.len() == 3
                && a[1..].iter().all(|x| matches!(x.unspan(), Value::Int(_))) =>
        {
            match a[0].unspan() {
                Value::Var(root) => Some(*root),
                _ => field_root(data, &a[0]),
            }
        }
        _ => None,
    }
}

/// The caller's vectors the plan reads in place, through every generator of its chain.
fn in_place(pl: &Plan, out: &mut Vec<u16>) {
    for p in &pl.params {
        match p {
            Param::InPlace(a) | Param::Place(a, _) => out.push(*a),
            Param::Inline(inner) => in_place(inner, out),
            Param::Bound | Param::Direct(_) => {}
        }
    }
}

struct Plan {
    f: u32,
    args: Vec<Value>,
    params: Vec<Param>,
    /// The callee leaves by a `return` before its last statement.
    returns: bool,
}

/// The callee's statements, its last `return e` read as `e` and a closing `return null`
/// dropped: what is left of a `return` is an early one.
fn callee_statements(def: &crate::data::Definition) -> Option<Vec<Value>> {
    let Value::Block(body) = def.code().unspan() else {
        return None;
    };
    let mut stmts: Vec<Value> = body
        .operators
        .iter()
        .filter(|o| !matches!(o, Value::Line(_)))
        .cloned()
        .collect();
    if let Some(Value::Return(e)) = stmts.last().map(Value::unspan) {
        let e = (**e).clone();
        if matches!(e.unspan(), Value::Null) {
            stmts.pop();
        } else {
            *stmts.last_mut()? = e;
        }
    }
    if let Some(Value::Block(b)) = stmts.last_mut().map(Value::unspan_mut) {
        while matches!(b.operators.last(), Some(Value::Line(_))) {
            b.operators.pop();
        }
        if matches!(b.operators.last().map(Value::unspan), Some(Value::Return(e)) if matches!(e.unspan(), Value::Null))
        {
            b.operators.pop();
        }
    }
    Some(stmts)
}

/// The statement positions of `v`: a block's statements, a loop's one level deeper, both arms
/// of an `if`.  `f` gets each statement that is no block, loop or `if`, with its loop depth.
fn statements_mut(v: &mut Value, depth: u16, f: &mut impl FnMut(&mut Value, u16)) {
    match v.unspan_mut() {
        Value::Block(b) => b
            .operators
            .iter_mut()
            .for_each(|o| statements_mut(o, depth, f)),
        Value::Loop(b) => b
            .operators
            .iter_mut()
            .for_each(|o| statements_mut(o, depth + 1, f)),
        Value::If(_, t, e) => {
            statements_mut(t, depth, f);
            statements_mut(e, depth, f);
        }
        _ => f(v, depth),
    }
}

/// Is a loop that steps cursor `p` among `stmts`, outside every loop and `if`?
fn top_walk(ops: &Ops, stmts: &[Value], p: u16) -> bool {
    stmts.iter().any(|s| match s.unspan() {
        Value::Loop(b) => header(ops, b, p).is_some(),
        Value::Block(b) => top_walk(ops, &b.operators, p),
        _ => false,
    })
}

/// Why the generator call `f(args)` cannot run as its consumer's loop, or its plan.
fn plan(
    pass: &Pass,
    f: u32,
    args: &[Value],
    exits: bool,
    stack: &mut Vec<u32>,
) -> Result<Plan, &'static str> {
    let def = pass.data.def(f);
    if def.def_type != DefType::Function || matches!(def.code(), Value::Null) {
        return Err("the generator is no loft function");
    }
    if pass.early && def.variables.done {
        return Err("the generator's walks are decided already");
    }
    let Type::Iterator(item, ..) = def.returned.base() else {
        return Err("the call makes no generator");
    };
    if !scalar(item) {
        return Err("the generator yields a value that is not a number");
    }
    if stack.contains(&f) || stack.len() >= MAX_CHAIN {
        return Err("the generator is reached through itself, or the chain is too long");
    }
    let Some(stmts) = callee_statements(def) else {
        return Err("the generator's body is no block");
    };
    let body = Value::Insert(stmts.clone());
    let callee = &def.variables;
    let params = callee.arguments();
    if params.len() != args.len() {
        return Err("the call does not give every parameter");
    }
    let ops = &pass.ops;
    let mut yields = 0;
    let mut placed = 0;
    let mut early = false;
    let mut refused = None;
    body.walk(&mut |v| match v {
        Value::Yield(_) => yields += 1,
        Value::Return(e) => {
            if matches!(e.unspan(), Value::Null) {
                early = true;
            } else {
                refused = Some("the generator returns a value before its end");
            }
        }
        Value::Parallel(_) | Value::RawExpr(_) => {
            refused = Some("the generator holds a parallel or a raw statement");
        }
        Value::Call(op, a) => {
            let name = pass.data.def(*op).name.as_str();
            let cursor_free = *op == ops.free_ref
                && a.len() == 1
                && var(&a[0]).is_some_and(|x| {
                    params.contains(&x) && matches!(callee.tp(x).base(), Type::Iterator(..))
                });
            if name.starts_with("OpFree") && !cursor_free {
                refused = Some("the generator releases a value of its own");
            } else if (name.starts_with("OpCursor") && !(pass.early && *op == ops.set_pos))
                || name.starts_with("OpYield")
            {
                refused = Some("the generator sets its cursor position or delegates");
            }
        }
        _ => {}
    });
    if let Some(why) = refused {
        return Err(why);
    }
    let mut probe = body.clone();
    if let Value::Insert(list) = &mut probe {
        for s in list {
            statements_mut(s, 0, &mut |v, _| {
                if matches!(v.unspan(), Value::Yield(_)) {
                    placed += 1;
                }
            });
        }
    }
    if yields != 1 || placed != 1 {
        return Err("the generator does not yield at exactly one statement");
    }
    stack.push(f);
    let mut out = Vec::new();
    for (&p, a) in params.iter().zip(args) {
        let shape = Shape {
            body: &body,
            stmts: &stmts,
            leaves_early: exits || early,
        };
        match param_kind(pass, callee.tp(p), p, a, &shape, stack) {
            Ok(kind) => out.push(kind),
            Err(why) => {
                stack.pop();
                return Err(why);
            }
        }
    }
    stack.pop();
    Ok(Plan {
        f,
        args: args.to_vec(),
        params: out,
        returns: early,
    })
}

/// What `param_kind` reads of the generator: its body, its statements, and whether the loop
/// can be left before the generator's end (by the consuming body or the generator itself).
struct Shape<'a> {
    body: &'a Value,
    stmts: &'a [Value],
    leaves_early: bool,
}

/// How parameter `p` of type `tp` is given its argument `arg`, or why the site is kept.
fn param_kind(
    pass: &Pass,
    tp: &Type,
    p: u16,
    arg: &Value,
    shape: &Shape,
    stack: &mut Vec<u32>,
) -> Result<Param, &'static str> {
    let ops = &pass.ops;
    // A nullable parameter has its type's own shape (`@FR-N-Shape`).
    let tp = tp.base();
    if matches!(arg.unspan(), Value::Null) {
        return Err("a null argument");
    }
    if scalar(tp) {
        return Ok(Param::Bound);
    }
    if let Type::Vector(item, _) = tp {
        let sets = count(
            shape.body,
            &mut |v| matches!(v, Value::Set(x, _) if *x == p),
        );
        if !pass.early || !scalar(item) || sets != 0 {
            return Err("a parameter is no number, function or cursor");
        }
        return match (arg.unspan(), field_root(pass.data, arg)) {
            (Value::Var(a), _) => Ok(Param::InPlace(*a)),
            // Read where the generator read its parameter, which is where its walk starts:
            // the one read keeps the field read once.
            (_, Some(root)) if mentions(shape.body, p) == 1 => Ok(Param::Place(root, arg.clone())),
            _ => Err("a vector argument is no variable and no field"),
        };
    }
    if matches!(tp, Type::Function(..)) {
        let calls = count(
            shape.body,
            &mut |v| matches!(v, Value::CallRef(x, _) if *x == p),
        );
        return match arg.unspan() {
            Value::Int(d) if calls == mentions(shape.body, p) => Ok(Param::Direct(*d as u32)),
            Value::Int(_) => Err("a function parameter is used as a value"),
            _ if pass.early => Err("a function argument is a value"),
            _ => Ok(Param::Bound),
        };
    }
    if !matches!(tp, Type::Iterator(..)) {
        return Err("a parameter is no number, function or cursor");
    }
    let frees = count(shape.body, &mut |v| is_free_of(ops, v, p));
    let walked = top_walk(ops, shape.stmts, p) && mentions(shape.body, p) == 2 + frees;
    let inner = match arg.unspan() {
        Value::Call(g, ga) if walked => plan(pass, *g, ga, true, stack).ok(),
        _ => None,
    };
    match (inner, arg.unspan()) {
        (Some(pl), _) => Ok(Param::Inline(Box::new(pl))),
        (None, Value::Call(..)) if !shape.leaves_early && !pass.early => Ok(Param::Bound),
        _ => Err(
            "a cursor argument stays a cursor, and the loop can be left early or the cursor is shared",
        ),
    }
}

/// Rename the callee's variables in `v` to the caller's fresh ones, give its blocks the
/// caller's scope and drop its line marks; a call through a `Direct` parameter calls the
/// function itself.
fn renamed(
    v: &mut Value,
    map: &HashMap<u16, u16>,
    direct: &HashMap<u16, u32>,
    scope: u16,
    note: u32,
) {
    let v = v.unspan_mut();
    if let Value::CallRef(x, a) = v
        && let Some(d) = direct.get(x)
    {
        *v = Value::Call(*d, std::mem::take(a));
    }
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
            // The cursor is not made, so nobody can ask where it stands.
            b.operators.retain(|o| {
                !matches!(o, Value::Line(_))
                    && !matches!(o.unspan(), Value::Call(op, _) if *op == note)
            });
            b.result = redep(&b.result, map);
        }
        _ => {}
    }
    v.for_each_child_mut(&mut |c| renamed(c, map, direct, scope, note));
}

/// Put the field read `read` where the generator's statements name its record `root`: the one
/// place the generator read the parameter (`param_kind` counted it).
fn put_read(v: &mut Value, root: u16, read: &Value) {
    if matches!(v.unspan(), Value::Var(x) if *x == root) {
        *v.unspan_mut() = read.clone();
        return;
    }
    v.for_each_child_mut(&mut |c| put_read(c, root, read));
}

/// `tp` with the generator's variables in its deps renamed to the caller's.  Two steps, so
/// that a caller's number that is also a generator's is not renamed twice.
fn redep(tp: &Type, map: &HashMap<u16, u16>) -> Type {
    const HELD: u16 = 0x8000;
    if tp.depend().is_empty() {
        return tp.clone();
    }
    let mut t = tp.clone();
    for &from in map.keys() {
        t.renumber_frame_deps(from, HELD | from);
    }
    for (&from, &to) in map {
        t.renumber_frame_deps(HELD | from, to);
    }
    t
}

/// Move the consuming body's jumps to where its loops now are: `once` loops stand between the
/// body and the generator's `d` loops (one when the body continues), and `wrap` around the
/// generator (one when something leaves it).
fn rejump(v: &mut Value, depth: u16, d: u16, once: u16, wrap: u16) {
    if matches!(v.unspan(), Value::Continue(n) if *n == depth) {
        *v.unspan_mut() = Value::Break(depth);
        return;
    }
    match v.unspan_mut() {
        Value::Break(n) if *n == depth => *n = depth + once + d,
        Value::Break(n) | Value::Continue(n) if *n > depth => *n = *n - 1 + once + d + wrap,
        Value::Loop(b) => b
            .operators
            .iter_mut()
            .for_each(|c| rejump(c, depth + 1, d, once, wrap)),
        other => other.for_each_child_mut(&mut |c| rejump(c, depth, d, once, wrap)),
    }
}

fn strip_frees(ops: &Ops, list: &mut Vec<Value>, g: u16) {
    list.retain(|o| !is_free_of(ops, o.unspan(), g));
    for o in list {
        strip_frees_in(ops, o, g);
    }
}

fn strip_frees_in(ops: &Ops, v: &mut Value, g: u16) {
    match v.unspan_mut() {
        Value::Block(b) | Value::Loop(b) => strip_frees(ops, &mut b.operators, g),
        other => other.for_each_child_mut(&mut |c| strip_frees_in(ops, c, g)),
    }
}

fn once_loop(operators: Vec<Value>, scope: u16) -> Value {
    Value::Loop(Box::new(Block {
        name: "Inline generator",
        operators,
        result: Type::Void,
        scope,
        var_size: 0,
    }))
}

/// The caller's variables for generator `pl`'s own: a fresh local each, but a parameter read
/// in place (the caller's vector itself) and one called directly (no variable).  Answers the
/// renaming and the direct calls.
fn import_vars(
    pass: &Pass,
    vars: &mut Function,
    scope: u16,
    pl: &Plan,
) -> (HashMap<u16, u16>, HashMap<u16, u32>) {
    let callee = &pass.data.def(pl.f).variables;
    let params = callee.arguments();
    let mut map = HashMap::new();
    let mut direct = HashMap::new();
    for (i, &p) in params.iter().enumerate() {
        if let Param::Direct(d) = pl.params[i] {
            direct.insert(p, d);
        }
    }
    for (i, &p) in params.iter().enumerate() {
        // A field's parameter is named as its record until `expand` puts the read there:
        // what the generator's variables depend on is then the record, as for a `for` over
        // the field.
        if let Param::InPlace(a) | Param::Place(a, _) = &pl.params[i] {
            map.insert(p, *a);
        }
    }
    let mut made = Vec::new();
    for v in 0..callee.count() {
        if direct.contains_key(&v) || map.contains_key(&v) {
            continue;
        }
        let name = callee.name(v);
        let prefix = if pass.early {
            // The walk decision and the hoist know a walk's variables by how their names
            // begin (`_vector_`), so the generator's name leads.
            format!("{}_ig", name.trim_start_matches('_'))
        } else if callee.label(v).starts_with("__") {
            format!("_ig{name}")
        } else {
            format!("ig_{name}")
        };
        let to = vars.add_unique(&prefix, callee.tp(v), scope);
        map.insert(v, to);
        made.push(to);
    }
    for to in made {
        let tp = redep(vars.tp(to), &map);
        vars.set_type(to, tp);
    }
    (map, direct)
}

/// The statement that replaces the consuming loop: the generator `pl` as code, with `body`
/// (the loop's statements after its header) at the yield and `x` bound to the yielded value.
/// The arguments' bindings go to `prologue`.
fn expand(
    pass: &Pass,
    vars: &mut Function,
    scope: u16,
    pl: &Plan,
    x: u16,
    mut body: Vec<Value>,
    prologue: &mut Vec<Value>,
) -> Value {
    let def = pass.data.def(pl.f);
    let callee = &def.variables;
    let params = callee.arguments();
    let (map, direct) = import_vars(pass, vars, scope, pl);
    let note = if pass.early {
        pass.ops.set_pos
    } else {
        u32::MAX
    };
    let mut stmts = callee_statements(def).expect("plan read the generator's statements");
    for s in &mut stmts {
        renamed(s, &map, &direct, scope, note);
    }
    for p in &pl.params {
        if let Param::Place(root, read) = p {
            for s in &mut stmts {
                put_read(s, *root, read);
            }
        }
    }
    let l = leaves(&body);
    let once = u16::from(l.again);
    let wrap = u16::from(l.out || pl.returns);
    // The body at the yield, then the generator's own early returns.
    let mut slot = Some(std::mem::take(&mut body));
    for s in &mut stmts {
        statements_mut(s, 0, &mut |v, d| {
            let yielded = match v.unspan() {
                Value::Yield(e) => Some(e.clone()),
                Value::Return(_) => {
                    *v = Value::Break(d);
                    None
                }
                _ => None,
            };
            if let Some(e) = yielded {
                let mut ops = vec![Value::Set(x, e)];
                let mut b = slot.take().expect("plan counted one yield");
                for st in &mut b {
                    rejump(st, 0, d, once, wrap);
                }
                ops.extend(b);
                *v = if once == 1 {
                    ops.push(Value::Break(0));
                    once_loop(ops, scope)
                } else {
                    Value::Block(Box::new(Block {
                        name: "Inline yield",
                        operators: ops,
                        result: Type::Void,
                        scope,
                        var_size: 0,
                    }))
                };
            }
        });
    }
    // The arguments, in their order; a cursor that is inlined puts its own in between.
    for (i, &p) in params.iter().enumerate() {
        match &pl.params[i] {
            Param::Direct(_) | Param::InPlace(_) | Param::Place(..) => {}
            Param::Bound => prologue.push(Value::Set(map[&p], Box::new(pl.args[i].clone()))),
            Param::Inline(inner) => {
                let g = map[&p];
                strip_frees(&pass.ops, &mut stmts, g);
                let done = inline_walk(pass, vars, scope, inner, g, &mut stmts, prologue);
                debug_assert!(done, "plan found the walk over the cursor parameter");
            }
        }
    }
    if wrap == 1 {
        stmts.push(Value::Break(0));
        once_loop(stmts, scope)
    } else {
        Value::Block(Box::new(Block {
            name: "Inline generator",
            operators: stmts,
            result: Type::Void,
            scope,
            var_size: 0,
        }))
    }
}

/// Replace the loop over cursor `g` in `list`, outside every other loop, by generator `pl`.
fn inline_walk(
    pass: &Pass,
    vars: &mut Function,
    scope: u16,
    pl: &Plan,
    g: u16,
    list: &mut [Value],
    prologue: &mut Vec<Value>,
) -> bool {
    for s in list {
        match s.unspan_mut() {
            Value::Loop(b) => {
                if let Some((x, from)) = header(&pass.ops, b, g) {
                    let body = b.operators.split_off(from);
                    *s = expand(pass, vars, scope, pl, x, body, prologue);
                    return true;
                }
            }
            Value::Block(b) => {
                if inline_walk(pass, vars, scope, pl, g, &mut b.operators, prologue) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Inline every admitted site whose two statements are in `list`, then the lists inside it.
fn rewrite_list(
    pass: &Pass,
    vars: &mut Function,
    root_counts: &HashMap<u16, (usize, usize)>,
    list: &mut Vec<Value>,
    scope: u16,
) -> usize {
    let mut done = 0;
    let mut at = 0;
    while at < list.len() {
        let site = match list[at].unspan() {
            Value::Set(g, made) => match made.unspan() {
                Value::Call(f, args)
                    if matches!(pass.data.def(*f).returned.base(), Type::Iterator(..))
                        && pass.data.def(*f).def_type == DefType::Function =>
                {
                    Some((*g, *f, args.clone()))
                }
                _ => None,
            },
            _ => None,
        };
        if let Some((cursor, callee, args)) = site
            && let Some((loop_at, inner)) = (at + 1..list.len())
                .find_map(|j| site_loop(&pass.ops, &list[j], cursor).map(|inner| (j, inner)))
        {
            let (named, frees) = root_counts.get(&cursor).copied().unwrap_or((0, 0));
            let verdict = if named == 3 + frees {
                let held = match (list[loop_at].unspan(), inner) {
                    (Value::Block(b), Held::Inside(k)) => b.operators[k].unspan(),
                    (v, _) => v,
                };
                let Value::Loop(lp) = held else {
                    unreachable!("the find above matched a loop")
                };
                let (_, from) = header(&pass.ops, lp, cursor).expect("matched above");
                let left = leaves(&lp.operators[from..]);
                let pl = plan(pass, callee, &args, left.out || left.far, &mut Vec::new());
                if pass.early {
                    let mut read = Vec::new();
                    if let Ok(p) = &pl {
                        in_place(p, &mut read);
                    }
                    if read.is_empty() {
                        // No vector is read in place: the pass after the scope pass decides.
                        at += 1;
                        continue;
                    }
                    pl
                } else {
                    pl
                }
            } else {
                Err("the generator is named beyond its one loop")
            };
            match verdict {
                Ok(pl) => {
                    let (slot, scope) = match (list[loop_at].unspan_mut(), inner) {
                        (Value::Block(b), Held::Inside(k)) => (&mut b.operators[k], b.scope),
                        _ => (&mut list[loop_at], scope),
                    };
                    let Value::Loop(lp) = slot.unspan_mut() else {
                        unreachable!("the find above matched a loop")
                    };
                    let (elem, from) = header(&pass.ops, lp, cursor).expect("matched above");
                    let mut body = lp.operators.split_off(from);
                    strip_frees(&pass.ops, &mut body, cursor);
                    let mut prologue = Vec::new();
                    *slot = expand(pass, vars, scope, &pl, elem, body, &mut prologue);
                    let added = prologue.len();
                    list.splice(at..=at, prologue);
                    strip_frees(&pass.ops, list, cursor);
                    if trace() {
                        eprintln!(
                            "gen-inline: {} {} inlined",
                            pass.fname,
                            pass.data.def(callee).name
                        );
                    }
                    done += 1;
                    at += added;
                    continue;
                }
                Err(why) => {
                    if trace() && !pass.early {
                        eprintln!(
                            "gen-inline: {} {} kept: {why}",
                            pass.fname,
                            pass.data.def(callee).name
                        );
                    }
                }
            }
        }
        at += 1;
    }
    for s in list {
        done += rewrite_in(pass, vars, root_counts, s);
    }
    done
}

fn rewrite_in(
    pass: &Pass,
    vars: &mut Function,
    root_counts: &HashMap<u16, (usize, usize)>,
    v: &mut Value,
) -> usize {
    match v.unspan_mut() {
        Value::Block(b) | Value::Loop(b) => {
            let scope = b.scope;
            rewrite_list(pass, vars, root_counts, &mut b.operators, scope)
        }
        other => {
            let mut n = 0;
            other.for_each_child_mut(&mut |c| n += rewrite_in(pass, vars, root_counts, c));
            n
        }
    }
}

/// Run every generator its one loop makes and walks as that loop.  Answers the sites inlined.
pub fn rewrite_program(data: &mut Data) -> usize {
    rewrite_program_at(data, false)
}

/// The VECTOR clause: the sites whose generator reads a caller's vector in place, taken
/// before the walk decision (`@FR-R-WalkPlain`) and the scope pass, which then judge the
/// walk and place every release as for a `for` the program wrote.
pub fn rewrite_program_early(data: &mut Data) -> usize {
    rewrite_program_at(data, true)
}

fn rewrite_program_at(data: &mut Data, early: bool) -> usize {
    // A run that counts the functions it enters (`loft test`'s coverage) keeps a generator a
    // generator: an inlined one would never be entered.
    if off() || data.observes_entries {
        return 0;
    }
    let next = data.def_nr("OpCoroutineNext");
    let exhausted = data.def_nr("OpCoroutineExhausted");
    let free_ref = data.def_nr("OpFreeRef");
    let set_pos = data.def_nr("OpCursorSetPos");
    if next == u32::MAX || exhausted == u32::MAX || free_ref == u32::MAX {
        return 0;
    }
    let mut total = 0;
    for d in 0..data.definitions() {
        let def = data.def(d);
        if def.def_type != DefType::Function || matches!(def.code(), Value::Null) {
            continue;
        }
        if early && def.variables.done {
            continue;
        }
        if !def
            .code()
            .any_node(&mut |n| matches!(n, Value::Call(op, _) if *op == next))
        {
            continue;
        }
        let fname = def.name.clone();
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        let mut vars = data.definitions[d as usize].variables.clone();
        // Per variable: how often the code names it, and how many of those are its release.
        let mut root_counts: HashMap<u16, (usize, usize)> = HashMap::new();
        code.walk(&mut |v| {
            if let Value::Set(g, e) = v
                && matches!(e.unspan(), Value::Call(..))
            {
                root_counts.entry(*g).or_insert((0, 0));
            }
        });
        let ops = Ops {
            next,
            exhausted,
            free_ref,
            set_pos,
        };
        for (g, c) in &mut root_counts {
            *c = (
                mentions(&code, *g),
                count(&code, &mut |v| is_free_of(&ops, v, *g)),
            );
        }
        let pass = Pass {
            data,
            ops,
            fname: &fname,
            early,
        };
        let n = rewrite_in(&pass, &mut vars, &root_counts, &mut code);
        data.definitions[d as usize].code = code;
        if n > 0 {
            data.set_body(d, vars);
            if !early {
                data.definitions[d as usize].variables.reset_intervals();
                crate::scopes::compute_function_intervals(data, d);
                crate::scopes::assign_function_slots(data, d);
            }
            total += n;
        }
    }
    crate::rewrite_census::fired("R-GenInline", total);
    total
}
