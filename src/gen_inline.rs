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
//! A function parameter whose argument is a function by number is called directly, and so is
//! one whose argument is a closure made in place that captured values alone (the CAPTURE
//! clause): it is bound where the generator was made and every call hands its record to its
//! function.  The arguments are evaluated where the generator was made, in their order.
//!
//! Before the scope pass (the VECTOR clause) a vector parameter given as a place of the caller
//! is read there, so the generator's walk is the caller's.  Its item may then be a record or a
//! text (the VIEW clause): the consumer's element variable IS the element the walk reads,
//! where no program can tell that from the copy a `yield` places (`@FR-G-Own`, `@FR-B-View`)
//! — asked with `@FR-R-CopyView`'s reach of types and `@FR-R-TextBorrow`'s text-value read.
//! Copying the item out reads it, and a write into a store of another owner of the frame is
//! no write of the walked vector (`Apart`), so a chain collected into a vector reads each
//! element in place.  A text that is no element read in place is bound at the `yield`.
//!
//! `LOFT_NO_GEN_INLINE=1` keeps every generator; `LOFT_NO_GEN_CAPTURE=1` keeps every closure
//! a function value; `LOFT_TRACE_GEN_INLINE=1` names each site inlined or declined, and why.

use crate::data::{Block, Data, DefType, Type, Value};
use crate::variables::Function;
use std::collections::HashMap;

fn off() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_GEN_INLINE").is_ok_and(|v| v != "0"))
}

fn trace() -> bool {
    crate::env_once!(std::env::var("LOFT_TRACE_GEN_INLINE").is_ok_and(|v| v != "0"))
}

/// `LOFT_NO_GEN_CAPTURE=1` keeps every closure a function value (the CAPTURE clause off).
fn capture_off() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_GEN_CAPTURE").is_ok_and(|v| v != "0"))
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
    /// The function whose sites are rewritten.
    current: u32,
    /// The parameters that are the function's hidden result buffers ([`result_buffers`]).
    result_buffers: Vec<u16>,
}

/// A function parameter called directly: the function, and the variable that holds the
/// closure record it is handed (none for a function that captures nothing).
type Direct = (u32, Option<u16>);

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
    /// A vector a call answers: bound to a fresh local of the caller where the generator was
    /// made, as `t = f(..)` binds it, and read there.  The type is that local's.
    Held(Type),
    /// A closure made in place that captured values alone (the CAPTURE clause): bound where
    /// the generator was made, as any function value is, so its record lives as the scope
    /// pass has every closure's live; every call through the parameter calls the function
    /// by number with that record, the variable the closure's block fills.
    Captured(u32, u16),
}

/// The type of a local bound to the vector the call `f(args)` answers, as in `t = f(..)`: a
/// view of the buffer of the caller the answer is delivered into (`Parser::call_dependencies`
/// reads a return's dependencies as the callee's attributes, and the buffer's argument as
/// that variable).  Fallback `None`: an answer that may be null, one that views a parameter
/// the program wrote, or one no buffer of the caller holds keeps its cursor.
fn held_vector(data: &Data, f: u32, args: &[Value]) -> Option<Type> {
    let def = data.def(f);
    let (returned, nullable) = def.returned.peel_optional();
    let Type::Vector(item, _) = returned.base() else {
        return None;
    };
    if def.def_type != DefType::Function || nullable {
        return None;
    }
    let mut buffers = Vec::new();
    for at in returned.depend() {
        if !def.attributes.get(at as usize)?.hidden {
            return None;
        }
        buffers.push(var(args.get(at as usize)?)?);
    }
    (!buffers.is_empty()).then(|| Type::Vector(item.clone(), crate::data::Deps::frame(buffers)))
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

/// The closures' functions the plan calls by number, in any generator of its chain.
fn captured(pl: &Plan, out: &mut Vec<u32>) {
    for p in &pl.params {
        match p {
            Param::Captured(d, _) => out.push(*d),
            Param::Inline(inner) => captured(inner, out),
            _ => {}
        }
    }
}

/// Does the plan read a vector in place, in any generator of its chain?
fn in_place(pl: &Plan) -> bool {
    pl.params.iter().any(|p| match p {
        Param::InPlace(_) | Param::Place(..) | Param::Held(_) => true,
        Param::Inline(inner) => in_place(inner),
        Param::Bound | Param::Direct(_) | Param::Captured(..) => false,
    })
}

struct Plan {
    f: u32,
    args: Vec<Value>,
    params: Vec<Param>,
    /// The callee leaves by a `return` before its last statement.
    returns: bool,
    /// The VIEW clause: the generator's variable whose value its `yield` hands over, which
    /// the consumer's element variable then IS — a record or a text read where the walked
    /// vector holds it.  `None` for a number, bound by value at the yield.
    item: Option<u16>,
}

/// Who takes a generator's items: the code that runs at its `yield` (the consuming loop's
/// statements after its header) and the variable bound there.  A generator that is itself
/// walked by another receiver names it in `outer`, and its function parameters that are
/// called directly in `directs`.
struct Recv<'a> {
    vars: &'a Function,
    x: u16,
    body: &'a [Value],
    directs: &'a HashMap<u16, Direct>,
    outer: Option<&'a Recv<'a>>,
}

/// The verdict of a site whose item is no number and cannot be read in place.
const KEPT_COPY: &str =
    "the item is a record or a text the loop cannot read where the vector holds it";

/// The reasons the VIEW clause keeps an item's copy, and with it the generator.
const VIEW_WHY: [&str; 6] = [
    KEPT_COPY,
    "the loop does more with a text item than read its value",
    "the loop writes, keeps or hands on a record item",
    "the turn can write a record of the item's type",
    "the turn calls a function value while the item is held",
    "the turn suspends or forks while the item is held",
];

/// An item the VIEW clause can hand over in place: a plain record or a text, never a
/// nullable one (`@FR-N-Shape` asks that on its own).
fn viewable(t: &Type) -> bool {
    let (base, nullable) = t.peel_optional();
    !nullable && matches!(base, Type::Reference(..) | Type::Text(_))
}

/// The variable whose EXISTING value `yield e` hands over: `yield v`, or the copy of `v`
/// that `@FR-G-Own` places, as the parser spells it —
/// `{ t = null; { OpDatabase(t, τ); OpCopyRecord(v, t, τ) }; t }`.
fn yielded_var(data: &Data, yielded: &Value) -> Option<u16> {
    match yielded.unspan() {
        Value::Var(v) => Some(*v),
        Value::Block(copy) if copy.name == "yield_copy" => {
            let [init, fill, tail] = copy.operators.as_slice() else {
                return None;
            };
            let (Value::Set(made, null), Value::Block(fill), Value::Var(answered)) =
                (init.unspan(), fill.unspan(), tail.unspan())
            else {
                return None;
            };
            let [_, copied] = fill.operators.as_slice() else {
                return None;
            };
            let Value::Call(op, args) = copied.unspan() else {
                return None;
            };
            (made == answered
                && matches!(null.unspan(), Value::Null)
                && data.def(*op).name == "OpCopyRecord"
                && args.len() == 3
                && var(&args[1]) == Some(*made))
            .then(|| var(&args[0]))
            .flatten()
        }
        _ => None,
    }
}

/// Does loft function `f` only READ the heap value it is handed at position `i`?  It, and
/// what it calls, write nothing through that parameter, and it is no `&` link.  A function
/// without a loft body is taken to write: every fallback here keeps the copy.  So is one handed
/// a value that can carry a function: calling it is no write through the parameter, and its
/// captures are written.  And so is one that hands the argument to a function value, or to a
/// closure of its own that writes it, or that can tell it from a copy of it.
fn reads_argument(data: &Data, f: u32, i: usize) -> bool {
    let def = data.def(f);
    let def_body = data.body(f);
    if def.name.starts_with("Op")
        || !def.is_loft_defined(def_body)
        || matches!(def_body.code(), Value::Null)
    {
        return false;
    }
    let Some(&p) = def_body.variables.arguments().get(i) else {
        return false;
    };
    let tp = def_body.variables.tp(p);
    !matches!(tp.base(), Type::RefVar(_))
        && !crate::copy_view::carries_a_function(data, tp)
        && !crate::use_analysis::params_written_through(data, f).contains(&p)
        && !crate::use_analysis::hands_to_a_value_call(data, f, p, &mut Vec::new())
        && !crate::use_analysis::tells_copy(data, f, p)
}

/// The variable whose value expression `e` is: itself, or a block of that one expression (a
/// comprehension's body, `{ x }`).
fn value_var(e: &Value) -> Option<u16> {
    match e.unspan() {
        Value::Var(v) => Some(*v),
        Value::Block(b) => {
            let mut ops = b.operators.iter().filter(|o| !matches!(o, Value::Line(_)));
            match (ops.next(), ops.next()) {
                (Some(one), None) => value_var(one),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The receiver's NAMES for its item `x`: `x`, and each local the code binds once, to the
/// value of a name (`_comp = { x }`).  Such a local is a second name of the same record, so
/// what is asked of `x` is asked of it.  A local bound twice is no name: its bind keeps the
/// item, and `reads_only` says so.
fn item_names(code: &Value, x: u16) -> Vec<u16> {
    let mut names = vec![x];
    loop {
        let mut found = None;
        code.walk(&mut |n| {
            if found.is_none()
                && let Value::Set(y, e) = n
                && !names.contains(y)
                && value_var(e).is_some_and(|v| names.contains(&v))
                && count(code, &mut |o| matches!(o, Value::Set(z, _) if z == y)) == 1
            {
                found = Some(*y);
            }
        });
        let Some(y) = found else {
            return names;
        };
        names.push(y);
    }
}

/// A text a function answers as its own value: nothing of it is the record it read.
fn own_text(t: &Type) -> bool {
    matches!(t.base(), Type::Text(_)) && t.depend().is_empty()
}

/// Is every mention of record variable `x` under `node` a READ: the first operand of a field
/// getter, through field projections, the source of a copy (`OpCopyRecord`'s first operand),
/// the bind of another of the item's `names`, or an argument a loft function only reads and
/// cannot answer (its result is a number, a text or nothing: a text is at most the value of
/// a text field, which a getter reads too)?  A bind of anything
/// else, a store, a return, a capture and a hand-off to anything else are not: each could
/// keep the record past the turn or write it, and the fallback for every shape not named
/// here is that it does.
fn reads_only(data: &Data, node: &Value, x: u16, under: bool, names: &[u16]) -> bool {
    match node.unspan() {
        Value::Set(y, e)
            if names[1..].contains(y) && value_var(e).is_some_and(|v| names.contains(&v)) =>
        {
            true
        }
        Value::Var(y) if *y == x => under,
        Value::Set(y, _)
        | Value::TupleGet(y, _)
        | Value::TuplePut(y, _, _)
        | Value::FnRefDnr(y)
        | Value::CallRef(y, _)
        | Value::Iter(y, _, _, _)
        | Value::FnRef(_, y, _)
            if *y == x =>
        {
            false
        }
        Value::Call(op, args) => {
            let def = data.def(*op);
            let name = def.name.as_str();
            let getter = name == "OpGetText"
                || (crate::parser::work_buffer::is_scalar_accessor(name)
                    && name.starts_with("OpGet"));
            let projection = name == "OpGetField";
            let reader = !name.starts_with("Op")
                && (scalar(&def.returned)
                    || matches!(def.returned.base(), Type::Void)
                    || matches!(def.returned.peel_optional().0, Type::Text(_)));
            let copier = name == "OpCopyRecord";
            args.iter().enumerate().all(|(i, a)| {
                if reader && var(a) == Some(x) {
                    return reads_argument(data, *op, i);
                }
                if copier && i == 0 && var(a) == Some(x) {
                    return true;
                }
                reads_only(
                    data,
                    a,
                    x,
                    i == 0 && (getter || (projection && under)),
                    names,
                )
            })
        }
        other => {
            let mut ok = true;
            other.for_each_child(&mut |c| {
                if ok {
                    ok = reads_only(data, c, x, false, names);
                }
            });
            ok
        }
    }
}

/// The call through a function parameter, made to function `d` by number.  A call through a
/// function value hands over the text buffers the widest function of its signature could
/// want, and the call trims them to what its target declares (`fnref_text_buffer_vars`); a
/// call by number hands over what `d` declares: its visible parameters, then its buffers.
/// `clos` is the record a function that captured takes, placed where it declares it.
fn direct_call(data: &Data, d: u32, args: Vec<Value>, mut clos: Option<Value>) -> Value {
    let mut given = args.into_iter();
    let mut out = Vec::new();
    for a in &data.def(d).attributes {
        if a.label() == "__closure" {
            out.extend(clos.take());
        } else if (!a.hidden || text_buffer(a))
            && let Some(g) = given.next()
        {
            out.push(g);
        }
    }
    Value::Call(d, out)
}

/// A hidden parameter that is a text buffer the function writes its text into.
fn text_buffer(a: &crate::data::Attribute) -> bool {
    a.hidden && matches!(a.typedef.base(), Type::RefVar(t) if matches!(t.base(), Type::Text(_)))
}

/// The receiver's code as it runs once every generator of the chain is inlined: a function
/// parameter called directly is that call, and a receiving generator's own `yield` is the
/// value it computes — nothing at all when it hands on the item it was given.  The record a
/// captured function is handed stands as the parameter that held the function.
fn received(data: &Data, recv: &Recv) -> Value {
    fn go(data: &Data, recv: &Recv, v: &mut Value) {
        let mut v = v.unspan_mut();
        if recv.outer.is_some()
            && let Value::Yield(e) = v
        {
            *v = if yielded_var(data, e) == Some(recv.x) {
                Value::Null
            } else {
                std::mem::replace(&mut **e, Value::Null)
            };
            v = v.unspan_mut();
        }
        if let Value::CallRef(p, a) = v
            && let Some((d, clos)) = recv.directs.get(p)
        {
            let record = clos.map(|_| Value::Var(*p));
            *v = direct_call(data, *d, std::mem::take(a), record);
        }
        v.for_each_child_mut(&mut |c| go(data, recv, c));
    }
    let mut code = Value::Insert(recv.body.to_vec());
    go(data, recv, &mut code);
    code
}

/// The consumer's places that hold a store the walked vector is not in: its owner locals
/// (`@FR-R-CopyView`'s walk clause: two owners an activation holds never share a store), and
/// its hidden result buffers (`@FR-O-Buffer`, `@FR-R-AppendTwin`: a caller never hands a
/// buffer one of its other arguments reaches).
struct Apart<'a> {
    vars: &'a Function,
    /// The walk's sources with everything they depend on, and the item's names.
    barred: Vec<u16>,
    result_buffers: &'a [u16],
}

impl Apart<'_> {
    fn new<'a>(
        vars: &'a Function,
        sources: &[u16],
        names: &[u16],
        result_buffers: &'a [u16],
    ) -> Apart<'a> {
        let mut barred = names.to_vec();
        let mut stack = sources.to_vec();
        while let Some(x) = stack.pop() {
            if !barred.contains(&x) {
                barred.push(x);
                stack.extend(vars.tp(x).depend());
            }
        }
        Apart {
            vars,
            barred,
            result_buffers,
        }
    }

    /// Is operand `a` a place in such a store: a local, or a field read rooted at one, whose
    /// every chain of dependencies ends at an owner local of this frame or at its result
    /// buffer, none at a source, the item or any other parameter?  The fallback is no: an operand that names no local, and a
    /// local one of whose roots this cannot place, is judged by its type.
    fn holds(&self, a: &Value, data: &Data) -> bool {
        let Some(v) = crate::copy_view::operand_root(a, data) else {
            return false;
        };
        let mut seen = Vec::new();
        let mut stack = vec![v];
        while let Some(x) = stack.pop() {
            if self.barred.contains(&x)
                || (self.vars.is_argument(x) && !self.result_buffers.contains(&x))
            {
                return false;
            }
            if !seen.contains(&x) {
                seen.push(x);
                stack.extend(self.vars.tp(x).depend());
            }
        }
        true
    }
}

/// Why something a turn runs can change, move or free a record of type `rd` — the receiver's
/// code and that of every receiver around it — or `Ok`.  Asked of TYPES, as `@FR-R-CopyView`
/// asks it: an operation reaches only the records its operands' types can hold, and an
/// operand whose type is not known here (a block's result aside) is taken to reach.  Two
/// operands are not judged by their type: the source of a copy, which is read, and — in the
/// consumer's own frame, where `sources` are the vectors the chain walks — a place an
/// operation writes in a store of another owner (`Apart`).
fn undisturbed(
    pass: &Pass,
    rd: u32,
    recv: &Recv,
    sources: Option<&[u16]>,
) -> Result<(), &'static str> {
    let data = pass.data;
    let reach = crate::copy_view::Reach::new(data, rd);
    let mut at = Some(recv);
    while let Some(r) = at {
        let code = received(data, r);
        let apart = match (r.outer, sources) {
            (None, Some(src)) => Some(Apart::new(
                r.vars,
                src,
                &item_names(&code, r.x),
                &pass.result_buffers,
            )),
            _ => None,
        };
        let mut why = None;
        code.walk(&mut |n| {
            if why.is_some() {
                return;
            }
            match n {
                Value::Call(op, args) => {
                    let def = data.def(*op);
                    let def_body = data.body(*op);
                    let name = def.name.as_str();
                    if crate::copy_view::reads_store(name) {
                        return;
                    }
                    let operation = !def.is_loft_defined(def_body) || name.starts_with("Op");
                    for (i, a) in args.iter().enumerate() {
                        if (name == "OpCopyRecord" && i == 0)
                            || (operation && apart.as_ref().is_some_and(|ap| ap.holds(a, data)))
                        {
                            continue;
                        }
                        if crate::copy_view::operand_reaches(a, r.vars, data, &reach)
                            && !reads_argument(data, *op, i)
                        {
                            why = Some("the turn can write a record of the item's type");
                            return;
                        }
                    }
                }
                Value::CallRef(..) => {
                    why = Some("the turn calls a function value while the item is held");
                }
                Value::Yield(_) | Value::Parallel(_) => {
                    why = Some("the turn suspends or forks while the item is held");
                }
                // The caller's own text, which a turn adds to, is a field of no record.
                Value::Set(x, _)
                    if apart
                        .as_ref()
                        .is_some_and(|ap| ap.result_buffers.contains(x)) => {}
                _ if crate::copy_view::writes_through_link(n, r.vars, &reach) => {
                    why = Some("the turn can write a record of the item's type");
                }
                _ => {}
            }
        });
        if let Some(why) = why {
            return Err(why);
        }
        at = r.outer;
    }
    Ok(())
}

/// Every bind of a variable's value through a block (`_comp = { x }`) under `n`, written as
/// the plain bind it is (`_comp = x`), for a reader that knows only that spelling.
fn plain_binds(n: &mut Value) {
    if let Value::Set(_, e) = n.unspan_mut()
        && let Some(v) = value_var(e)
    {
        **e = Value::Var(v);
    }
    n.for_each_child_mut(&mut plain_binds);
}

/// The VIEW clause's question of one receiver: may its element variable BE the item where
/// the walked vector holds it?  A text is the value the walk read at its step, as in a `for`
/// the program wrote, so its variable need only be read as a text value
/// (`@FR-R-TextBorrow`'s question).  A record there is a view, where the generator's `yield`
/// placed a copy (`@FR-G-Own`): no program can tell the two apart when the receiver only
/// reads it and nothing the turn runs can disturb a record of its type.
fn views_item(
    pass: &Pass,
    item: &Type,
    recv: &Recv,
    sources: Option<&[u16]>,
) -> Result<(), &'static str> {
    let code = received(pass.data, recv);
    let (item, nullable) = item.peel_optional();
    if nullable {
        return Err(KEPT_COPY);
    }
    match item {
        Type::Text(_) => {
            // A second name's bind (`_comp = { x }`) reads the item as `_comp = x` does.
            let mut plain = code.clone();
            plain_binds(&mut plain);
            let escapes = item_names(&code, recv.x)
                .iter()
                .any(|&n| crate::ir_shape::text_escapes(&plain, n, pass.data).is_some());
            if escapes {
                Err("the loop does more with a text item than read its value")
            } else {
                Ok(())
            }
        }
        Type::Reference(rd, _) => {
            let names = item_names(&code, recv.x);
            if !names
                .iter()
                .all(|&n| reads_only(pass.data, &code, n, false, &names))
            {
                return Err("the loop writes, keeps or hands on a record item");
            }
            undisturbed(pass, *rd, recv, sources)
        }
        _ => Err(KEPT_COPY),
    }
}

/// Is generator variable `v` a view of a vector the caller gave in place: every chain of what
/// it depends on ends at such a parameter, none at a store the generator owns?
fn views_given_vector(callee: &Function, params: &[u16], kinds: &[Param], v: u16) -> bool {
    let mut seen = Vec::new();
    let mut stack = vec![v];
    let mut given = false;
    while let Some(x) = stack.pop() {
        if seen.contains(&x) {
            continue;
        }
        seen.push(x);
        if let Some(i) = params.iter().position(|p| *p == x) {
            if !matches!(
                kinds[i],
                Param::InPlace(_) | Param::Place(..) | Param::Held(_)
            ) {
                return false;
            }
            given = true;
            continue;
        }
        let deps = callee.tp(x).depend();
        if deps.is_empty() {
            return false;
        }
        stack.extend(deps);
    }
    given
}

/// The loop that steps cursor `p` among `stmts`, outside every loop and `if`: its element
/// variable and its statements after the header.
fn walk_of<'a>(ops: &Ops, stmts: &'a [Value], p: u16) -> Option<(u16, &'a [Value])> {
    stmts.iter().find_map(|s| match s.unspan() {
        Value::Loop(b) => header(ops, b, p).map(|(x, from)| (x, &b.operators[from..])),
        Value::Block(b) => walk_of(ops, &b.operators, p),
        _ => None,
    })
}

/// The callee's statements, its last `return e` read as `e` and a closing `return null`
/// dropped: what is left of a `return` is an early one.
fn callee_statements(def_body: &crate::data::Body) -> Option<Vec<Value>> {
    let Value::Block(body) = def_body.code().unspan() else {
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

/// What the generator's statements must be for it to run as a loop: one `yield`, at one
/// statement, no release of a value of its own and no cursor bookkeeping.  Answers whether it
/// leaves by an early `return`, and the variable its `yield` hands over (`yielded_var`).
fn body_shape(
    pass: &Pass,
    callee: &Function,
    params: &[u16],
    body: &Value,
) -> Result<(bool, Option<u16>), &'static str> {
    let ops = &pass.ops;
    let mut yields = 0;
    let mut placed = 0;
    let mut early = false;
    let mut refused = None;
    let mut yielded = None;
    body.walk(&mut |v| match v {
        Value::Yield(e) => {
            yields += 1;
            yielded = yielded_var(pass.data, e);
        }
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
    Ok((early, yielded))
}

/// The function parameters called directly, known before any cursor parameter is judged:
/// what the generator does with an item it is handed is read through them.
fn direct_params(
    pass: &Pass,
    callee: &Function,
    params: &[u16],
    args: &[Value],
    body: &Value,
) -> HashMap<u16, Direct> {
    let mut directs = HashMap::new();
    for (&p, a) in params.iter().zip(args) {
        if !matches!(callee.tp(p).base(), Type::Function(..))
            || count(body, &mut |v| matches!(v, Value::CallRef(x, _) if *x == p))
                != mentions(body, p)
        {
            continue;
        }
        if let Value::Int(d) = a.unspan() {
            directs.insert(p, (*d as u32, None));
        } else if let Some((d, clos)) = closure_made(a)
            && calls_with_record(pass, d)
        {
            directs.insert(p, (d, Some(clos)));
        }
    }
    directs
}

/// The closure the argument `arg` makes in place: the block the parser writes for a lambda
/// that captures — the statements that fill its record, then the function with that record.
/// Answers the function and the variable of its record.
fn closure_made(arg: &Value) -> Option<(u32, u16)> {
    let Value::Block(bl) = arg.unspan() else {
        return None;
    };
    if bl.name != "fn_ref_with_closure" {
        return None;
    }
    let last = bl
        .operators
        .iter()
        .rfind(|o| !matches!(o, Value::Line(_)))?;
    match last.unspan() {
        Value::FnRef(d, clos, _) => Some((*d as u32, *clos)),
        _ => None,
    }
}

/// The CAPTURE clause's question of a closure's function `d`: can every call through the
/// parameter be a call of `d` with the record?  It takes that record as its one made
/// parameter beside its text buffers, and the record holds VALUES alone — numbers and texts,
/// each a copy the function reads.  Such a call can reach no vector the loop walks and no
/// record it reads.  A record, a vector or a variable the callback changes is captured as a
/// reference: what a write through one reaches is no fact of the call, and the fallback keeps
/// the function value, whose every call the turn's questions take to write.
fn calls_with_record(pass: &Pass, d: u32) -> bool {
    let data = pass.data;
    let def = data.def(d);
    let def_body = data.body(d);
    if capture_off()
        || d == pass.current
        || def.def_type != DefType::Function
        || *def_body.code() == Value::Null
    {
        return false;
    }
    let mut record = None;
    for a in &def.attributes {
        if a.label() == "__closure" {
            let Type::Reference(r, _) = a.typedef.base() else {
                return false;
            };
            if record.replace(*r).is_some() {
                return false;
            }
        } else if a.hidden && !text_buffer(a) {
            return false;
        }
    }
    record.is_some_and(|r| {
        data.def(r)
            .attributes
            .iter()
            .all(|a| scalar(&a.typedef) || matches!(a.typedef.base(), Type::Text(_)))
    })
}

/// A generator as its plan knows it once every parameter is judged.
struct Given<'a> {
    callee: &'a Function,
    params: &'a [u16],
    kinds: &'a [Param],
    stmts: &'a [Value],
}

/// The VIEW clause's variable: the one the generator's `yield` hands over, when it is the
/// item of a cursor the generator walks in place or the element of its own walk of a vector
/// the caller gave, and its receiver may read it there (`views_item`).
fn item_in_place(
    pass: &Pass,
    given: &Given,
    yielded: Option<u16>,
    item: &Type,
    recv: &Recv,
) -> Result<u16, &'static str> {
    let Some(v) = yielded else {
        return Err(KEPT_COPY);
    };
    let handed_on = given.params.iter().zip(given.kinds).any(|(&p, k)| {
        matches!(k, Param::Inline(inner) if inner.item.is_some())
            && walk_of(&pass.ops, given.stmts, p).is_some_and(|(x, _)| x == v)
    });
    let sets: usize = given
        .stmts
        .iter()
        .map(|s| count(s, &mut |n| matches!(n, Value::Set(x, _) if *x == v)))
        .sum();
    if given.params.contains(&v)
        || sets != 1
        || !(handed_on || views_given_vector(given.callee, given.params, given.kinds, v))
    {
        return Err(KEPT_COPY);
    }
    let mut sources = Vec::new();
    let known = walked_vectors(given.kinds, &mut sources);
    views_item(pass, item, recv, known.then_some(sources.as_slice()))?;
    Ok(v)
}

/// The consumer's variables the chain's generators walk a vector of, each read in place: the
/// variable, or the record a field is read from.  `false` when one walks a vector no variable
/// of the consumer names (a call's answer).
fn walked_vectors(kinds: &[Param], out: &mut Vec<u16>) -> bool {
    kinds.iter().all(|k| match k {
        Param::InPlace(a) | Param::Place(a, _) => {
            out.push(*a);
            true
        }
        Param::Inline(inner) => walked_vectors(&inner.params, out),
        Param::Held(_) => false,
        Param::Bound | Param::Direct(_) | Param::Captured(..) => true,
    })
}

/// Why the generator call `f(args)` cannot run as its consumer's loop, or its plan.
fn plan(
    pass: &Pass,
    f: u32,
    args: &[Value],
    exits: bool,
    stack: &mut Vec<u32>,
    recv: &Recv,
) -> Result<Plan, &'static str> {
    let def = pass.data.def(f);
    let def_body = pass.data.body(f);
    if def.def_type != DefType::Function || matches!(def_body.code(), Value::Null) {
        return Err("the generator is no loft function");
    }
    // Its own statements are being rewritten: a copy of them would hold this very site.
    if f == pass.current {
        return Err("the generator walks itself");
    }
    if pass.early && def_body.variables.done {
        return Err("the generator's walks are decided already");
    }
    let Type::Iterator(item, ..) = def.returned.base() else {
        return Err("the call makes no generator");
    };
    let in_place = !scalar(item);
    if in_place && !(pass.early && viewable(item)) {
        return Err(KEPT_COPY);
    }
    // A chain may name one generator twice (`filter(filter(c, f), g)`): each is inlined with
    // locals of its own, and an argument is always a smaller expression than its call.
    if stack.len() >= MAX_CHAIN {
        return Err("the chain of generators is too long");
    }
    let Some(stmts) = callee_statements(def_body) else {
        return Err("the generator's body is no block");
    };
    let body = Value::Insert(stmts.clone());
    let callee = &def_body.variables;
    let params = callee.arguments();
    if params.len() != args.len() {
        return Err("the call does not give every parameter");
    }
    let (early, yielded) = body_shape(pass, callee, &params, &body)?;
    let directs = direct_params(pass, callee, &params, args, &body);
    stack.push(f);
    let mut out = Vec::new();
    for (&p, a) in params.iter().zip(args) {
        let shape = Shape {
            body: &body,
            stmts: &stmts,
            leaves_early: exits || early,
            vars: callee,
            directs: &directs,
            recv,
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
    let item = if in_place {
        let given = Given {
            callee,
            params: &params,
            kinds: &out,
            stmts: &stmts,
        };
        match item_in_place(pass, &given, yielded, item, recv) {
            Ok(v) => Some(v),
            // A text that is no element read in place — one the generator builds
            // (`yield f(x)`), or one the receiver does more with than read — is bound at
            // the `yield` as a number is: the receiver's variable owns the copy `(G-Own)`
            // places.
            Err(_) if own_text(item) => None,
            Err(why) => return Err(why),
        }
    } else {
        None
    };
    Ok(Plan {
        f,
        args: args.to_vec(),
        params: out,
        returns: early,
        item,
    })
}

/// What `param_kind` reads of the generator: its body, its statements, and whether the loop
/// can be left before the generator's end (by the consuming body or the generator itself).
struct Shape<'a> {
    body: &'a Value,
    stmts: &'a [Value],
    leaves_early: bool,
    /// The generator's own variables and directly called parameters, and who takes its items.
    vars: &'a Function,
    directs: &'a HashMap<u16, Direct>,
    recv: &'a Recv<'a>,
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
        if !pass.early || !(scalar(item) || viewable(item)) || sets != 0 {
            return Err("a parameter is no number, function or cursor");
        }
        // The generator's walk of a vector of records views each element: what its consumers
        // run at the `yield` may not disturb one (`@FR-R-CopyView`'s question).
        if let (Type::Reference(rd, _), false) = item.peel_optional() {
            let source = match (arg.unspan(), field_root(pass.data, arg)) {
                (Value::Var(a), _) => Some([*a]),
                (_, Some(root)) => Some([root]),
                _ => None,
            };
            undisturbed(
                pass,
                *rd,
                shape.recv,
                source.as_ref().map(<[u16; 1]>::as_slice),
            )?;
        }
        return match (arg.unspan(), field_root(pass.data, arg)) {
            (Value::Var(a), _) => Ok(Param::InPlace(*a)),
            // Read where the generator read its parameter, which is where its walk starts:
            // the one read keeps the field read once.
            (_, Some(root)) if mentions(shape.body, p) == 1 => Ok(Param::Place(root, arg.clone())),
            (Value::Call(f, fa), _) => held_vector(pass.data, *f, fa)
                .map(Param::Held)
                .ok_or("a vector argument is a call whose answer no local can hold"),
            _ => Err("a vector argument is no variable, no field and no call"),
        };
    }
    if matches!(tp, Type::Function(..)) {
        let calls = count(
            shape.body,
            &mut |v| matches!(v, Value::CallRef(x, _) if *x == p),
        );
        let only_called = calls == mentions(shape.body, p);
        return match arg.unspan() {
            Value::Int(d) if only_called => Ok(Param::Direct(*d as u32)),
            Value::Int(_) => Err("a function parameter is used as a value"),
            _ => match closure_made(arg) {
                Some((d, clos)) if only_called && calls_with_record(pass, d) => {
                    Ok(Param::Captured(d, clos))
                }
                _ if pass.early => Err("a function argument is a value"),
                _ => Ok(Param::Bound),
            },
        };
    }
    if !matches!(tp, Type::Iterator(..)) {
        return Err("a parameter is no number, function or cursor");
    }
    let frees = count(shape.body, &mut |v| is_free_of(ops, v, p));
    let walked = top_walk(ops, shape.stmts, p) && mentions(shape.body, p) == 2 + frees;
    let inner = match (arg.unspan(), walk_of(ops, shape.stmts, p)) {
        (Value::Call(g, ga), Some((x, taken))) if walked => {
            let recv = Recv {
                vars: shape.vars,
                x,
                body: taken,
                directs: shape.directs,
                outer: Some(shape.recv),
            };
            Some(plan(pass, *g, ga, true, stack, &recv))
        }
        _ => None,
    };
    // A cursor whose item is kept as a copy stays a cursor, and says why.
    if let Some(Err(why)) = &inner
        && VIEW_WHY.contains(why)
    {
        return Err(why);
    }
    match (inner.and_then(Result::ok), arg.unspan()) {
        (Some(pl), _) => Ok(Param::Inline(Box::new(pl))),
        (None, Value::Call(..)) if !shape.leaves_early && !pass.early => Ok(Param::Bound),
        _ => Err(
            "a cursor argument stays a cursor, and the loop can be left early or the cursor is shared",
        ),
    }
}

/// What a generator's variables are in the caller: the caller's variable for each that has
/// one, and the parameters that are called directly.
struct Renames {
    map: HashMap<u16, u16>,
    direct: HashMap<u16, Direct>,
}

/// Rename the callee's variables in `v` to the caller's fresh ones, give its blocks the
/// caller's scope, drop its line marks and make every call through a directly called
/// parameter that call.  One walk: the record such a call is handed is the caller's own
/// variable, which is no name of the generator's to rename.
fn renamed(data: &Data, v: &mut Value, m: &Renames, scope: u16, note: u32) {
    let v = v.unspan_mut();
    if let Value::CallRef(x, a) = v
        && let Some((d, clos)) = m.direct.get(x)
    {
        let mut args = std::mem::take(a);
        for c in &mut args {
            renamed(data, c, m, scope, note);
        }
        *v = direct_call(data, *d, args, clos.map(Value::Var));
        return;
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
            if let Some(t) = m.map.get(x) {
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
            b.result = redep(&b.result, &m.map);
        }
        _ => {}
    }
    v.for_each_child_mut(&mut |c| renamed(data, c, m, scope, note));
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

/// The two scopes of an inlined site: the one the consuming loop stood in, which the
/// generator's own blocks and locals take, and the loop's own, which its body keeps.
#[derive(Clone, Copy)]
struct Site {
    around: u16,
    body: u16,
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
    item: Option<(u16, u16)>,
    named: Option<&[Value]>,
) -> Renames {
    let callee = &pass.data.body(pl.f).variables;
    let params = callee.arguments();
    let mut map = HashMap::new();
    let mut direct = HashMap::new();
    for (i, &p) in params.iter().enumerate() {
        match &pl.params[i] {
            Param::Direct(d) => {
                direct.insert(p, (*d, None));
            }
            Param::Captured(d, clos) => {
                direct.insert(p, (*d, Some(*clos)));
            }
            _ => {}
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
    // The VIEW clause: the generator's yielded variable is the receiver's element variable.
    if let Some((v, x)) = item {
        map.insert(v, x);
    }
    let mut made = Vec::new();
    for v in 0..callee.count() {
        // A function by number has no variable; a closure keeps the one it is bound to.
        if matches!(direct.get(&v), Some((_, None))) || map.contains_key(&v) {
            continue;
        }
        // A variable the statements do not name (the yield's copy, under the view clause)
        // gets no local: one nothing binds would be released unbound.
        if named.is_some_and(|stmts| stmts.iter().all(|s| mentions(s, v) == 0)) {
            continue;
        }
        let name = callee.name(v);
        let made_name = callee.label(v);
        let prefix = if pass.early && !made_name.is_empty() {
            // The walk decision, the hoist and the buffer rules know a compiler's variable by
            // how its name begins (`_vector_`, `__ref_p2_`), so the name leads whole:
            // `add_unique` puts one `_` before it.
            format!("{}_ig", made_name.strip_prefix('_').unwrap_or(made_name))
        } else if made_name.starts_with("__") {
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
    // A vector a call answers: its local is typed as `t = f(..)` types `t`.  A closure's is
    // typed as its block is: a function that depends on the record the block fills, which
    // the frame owns — the local is a second name of it and releases nothing.
    for (i, &p) in params.iter().enumerate() {
        match (&pl.params[i], pl.args[i].unspan()) {
            (Param::Held(tp), _) => vars.set_type(map[&p], tp.clone()),
            (Param::Captured(..), Value::Block(bl)) => vars.set_type(map[&p], bl.result.clone()),
            _ => {}
        }
    }
    // The element variable takes the type the generator's own has: a view of the vector the
    // walk reads, which the scope pass then releases nothing for.
    if let Some((v, x)) = item {
        let tp = redep(callee.tp(v), &map);
        vars.set_type(x, tp);
    }
    Renames { map, direct }
}

/// The VIEW clause's statements: the `yield` hands over its variable as it is — the copy
/// `@FR-G-Own` placed is not made — and the null inits of the variables only that copy named
/// go with it.
fn yield_in_place(data: &Data, stmts: &mut Vec<Value>, v: u16) {
    fn go(data: &Data, s: &mut Value, v: u16) {
        if let Value::Yield(e) = s.unspan_mut()
            && yielded_var(data, e) == Some(v)
        {
            **e = Value::Var(v);
        }
        s.for_each_child_mut(&mut |c| go(data, c, v));
    }
    for s in stmts.iter_mut() {
        go(data, s, v);
    }
    let dead: Vec<bool> = stmts
        .iter()
        .map(|s| match s.unspan() {
            Value::Set(t, e) if matches!(e.unspan(), Value::Null) => {
                stmts.iter().map(|o| mentions(o, *t)).sum::<usize>() == 1
            }
            _ => false,
        })
        .collect();
    let mut at = 0;
    stmts.retain(|_| {
        at += 1;
        !dead[at - 1]
    });
}

/// The statement that replaces the consuming loop: the generator `pl` as code, with `body`
/// (the loop's statements after its header) at the yield and `x` bound to the yielded value.
/// The arguments' bindings go to `prologue`.
///
/// `@FR-B-Scope` — `at.body` is the consumed loop's own scope.  The body's locals were
/// declared in it, so the block that holds the body once for each item carries it: that block
/// is where they end, as the loop's round was.  Given the scope AROUND the loop, a local of
/// the body that holds a store was used in a block its scope does not enclose.
fn expand(
    pass: &Pass,
    vars: &mut Function,
    at: Site,
    pl: &Plan,
    x: u16,
    mut body: Vec<Value>,
    prologue: &mut Vec<Value>,
) -> Value {
    let scope = at.around;
    let def_body = pass.data.body(pl.f);
    let callee = &def_body.variables;
    let params = callee.arguments();
    let mut stmts = callee_statements(def_body).expect("plan read the generator's statements");
    if let Some(v) = pl.item {
        yield_in_place(pass.data, &mut stmts, v);
    }
    let m = import_vars(
        pass,
        vars,
        scope,
        pl,
        pl.item.map(|v| (v, x)),
        pl.item.map(|_| stmts.as_slice()),
    );
    let note = if pass.early {
        pass.ops.set_pos
    } else {
        u32::MAX
    };
    for s in &mut stmts {
        renamed(pass.data, s, &m, scope, note);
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
                // A number is bound by value; an item read in place IS the generator's variable.
                let mut ops = if pl.item.is_some() {
                    Vec::new()
                } else {
                    vec![Value::Set(x, e)]
                };
                let mut b = slot.take().expect("plan counted one yield");
                for st in &mut b {
                    rejump(st, 0, d, once, wrap);
                }
                ops.extend(b);
                *v = if once == 1 {
                    ops.push(Value::Break(0));
                    once_loop(ops, at.body)
                } else {
                    Value::Block(Box::new(Block {
                        name: "Inline yield",
                        operators: ops,
                        result: Type::Void,
                        scope: at.body,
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
            Param::Bound | Param::Held(_) | Param::Captured(..) => {
                prologue.push(Value::Set(m.map[&p], Box::new(pl.args[i].clone())));
            }
            Param::Inline(inner) => {
                let g = m.map[&p];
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
                    let at = Site {
                        around: scope,
                        body: b.scope,
                    };
                    *s = expand(pass, vars, at, pl, x, body, prologue);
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

/// The plan of the site whose loop `lp` walks `cursor`, made by `callee(args)`; `None` where
/// the early pass leaves the site to the pass after the scope pass.
fn site_plan(
    pass: &Pass,
    vars: &Function,
    lp: &Block,
    cursor: u16,
    callee: u32,
    args: &[Value],
) -> Option<Result<Plan, &'static str>> {
    let (elem, from) = header(&pass.ops, lp, cursor).expect("the site's loop steps its cursor");
    let left = leaves(&lp.operators[from..]);
    let none = HashMap::new();
    let recv = Recv {
        vars,
        x: elem,
        body: &lp.operators[from..],
        directs: &none,
        outer: None,
    };
    let pl = plan(
        pass,
        callee,
        args,
        left.out || left.far,
        &mut Vec::new(),
        &recv,
    );
    if !pass.early {
        return Some(pl);
    }
    // Why an item keeps its copy is known here alone: the pass after the scope pass reads
    // no walk.
    if trace()
        && let Err(why) = &pl
        && VIEW_WHY.contains(why)
    {
        eprintln!(
            "gen-inline: {} {} copies its item: {why}",
            pass.fname,
            pass.data.def(callee).name
        );
    }
    pl.as_ref().is_ok_and(in_place).then_some(pl)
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
                let Some(pl) = site_plan(pass, vars, lp, cursor, callee, &args) else {
                    // No vector is read in place: the pass after the scope pass decides.
                    at += 1;
                    continue;
                };
                pl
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
                    let site = Site {
                        around: scope,
                        body: lp.scope,
                    };
                    strip_frees(&pass.ops, &mut body, cursor);
                    let mut prologue = Vec::new();
                    *slot = expand(pass, vars, site, &pl, elem, body, &mut prologue);
                    let added = prologue.len();
                    list.splice(at..=at, prologue);
                    strip_frees(&pass.ops, list, cursor);
                    if trace() {
                        eprintln!(
                            "gen-inline: {} {} inlined",
                            pass.fname,
                            pass.data.def(callee).name
                        );
                        let mut with_record = Vec::new();
                        captured(&pl, &mut with_record);
                        for d in with_record {
                            eprintln!(
                                "gen-inline: {} {} called with its record",
                                pass.fname,
                                pass.data.def(d).name
                            );
                        }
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

/// The hidden parameters `def` delivers a list or a text into.  None for a record, whose buffer
/// may be the record a by-value parameter names (`@FR-H-CopySelf`, `x = f(x)`).
fn result_buffers(def: &crate::data::Definition, vars: &Function) -> Vec<u16> {
    let list = def
        .hidden_return_buffer_attr()
        .filter(|&i| matches!(def.attributes()[i].typedef.base(), Type::Vector(..)));
    def.attributes()
        .iter()
        .enumerate()
        .filter(|(i, a)| Some(*i) == list || a.is_text_buffer())
        .map(|(_, a)| vars.var(a.var_name()))
        .filter(|&v| v != u16::MAX)
        .collect()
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
    // What a function writes of its parameters, a closure it builds included ([`reads_argument`]).
    let _written_params = crate::use_analysis::written_params_summary_lazy(data);
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function || matches!(def_body.code(), Value::Null) {
            continue;
        }
        if early && def_body.variables.done {
            continue;
        }
        if !def_body
            .code()
            .any_node(&mut |n| matches!(n, Value::Call(op, _) if *op == next))
        {
            continue;
        }
        let fname = def.name.clone();
        let result_buffers = result_buffers(def, &def_body.variables);
        // The body stays where it is while its sites are judged: what a turn can write is
        // asked of every function it reaches, this one too (a helper that calls back).
        let mut code = def_body.code().clone();
        let mut vars = data.bodies[d as usize].variables.clone();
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
            current: d,
            result_buffers,
        };
        let n = rewrite_in(&pass, &mut vars, &root_counts, &mut code);
        if n > 0 {
            crate::use_analysis::settle_written_params(data);
            data.bodies[d as usize].code = code;
            data.set_body(d, vars);
            if !early {
                data.bodies[d as usize].variables.reset_intervals();
                crate::scopes::compute_function_intervals(data, d);
                crate::scopes::assign_function_slots(data, d);
            }
            total += n;
        }
    }
    crate::rewrite_census::fired("R-GenInline", total);
    total
}
