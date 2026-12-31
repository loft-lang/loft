// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Which functions `@FR-R-InlineLeaf` replaces by their bodies: the SHAPE of a scalar leaf,
//! an appender or a reader, and the leaf a call of one is replaced by.  A pure reading of a
//! definition's body; the rewrite itself is `leaf_inline`.  It sits in the front layer so that
//! a pass that runs before the IR phase can ask what the rewrite will admit — `ctor_shape`,
//! which `variants` asks on the parser's bodies (@C153).
use crate::data::{Block, Data, DefType, Type, Value};
use crate::lexer::Position;
use std::collections::HashSet;

/// A body larger than this many nodes stays a call: it is copied into every call site.
const MAX_NODES: usize = 120;

pub(crate) fn off_all() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_INLINE_LEAF").is_ok_and(|v| v != "0"))
}

fn off_appender() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_INLINE_APPENDER").is_ok_and(|v| v != "0"))
}

fn off_reader() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_INLINE_READER").is_ok_and(|v| v != "0"))
}

/// An admitted leaf: what its call is replaced by.
pub(crate) struct Leaf {
    pub(crate) name: String,
    /// The parameters in call order, as variable numbers.
    pub(crate) params: Vec<u16>,
    /// Every variable's name and type, by number.
    pub(crate) vars: Vec<(String, Type)>,
    /// The variables the body assigns: never substituted by a literal argument.
    pub(crate) assigned: HashSet<u16>,
    /// The body's assignments, in order, without line markers.
    pub(crate) stmts: Vec<Value>,
    /// The body's result, a final `return` unwrapped.
    pub(crate) tail: Value,
    pub(crate) result: Type,
    /// The record parameters read in place at the call: the ones the appender clause appends
    /// to, or the `File`s the reader clause reads from; empty for a scalar leaf.
    pub(crate) records: Vec<u16>,
    /// The appender clause: a void body of statements with no result to copy.
    pub(crate) appender: bool,
    /// The appender clause: variables the body never reads (a push's spent element
    /// temporary), which get no local in the caller.
    pub(crate) unused: Vec<u16>,
}

fn scalar(tp: &Type) -> bool {
    match tp {
        Type::Integer(_) | Type::Float | Type::Single | Type::Boolean | Type::Character => true,
        // Deliberately not peeled: a `τ?` admits the null its type allows, which the
        // reductions inside the body would have to prove away; declining keeps the call.
        Type::Optional(_) => false,
        _ => false,
    }
}

pub(crate) fn literal(v: &Value) -> bool {
    matches!(
        v.unspan(),
        Value::Int(_) | Value::Long(_) | Value::Float(_) | Value::Single(_) | Value::Boolean(_)
    )
}

/// Is `v` built only from operators, variables, literals, `if` and blocks of assignments —
/// the shapes a scalar leaf's body may hold?  Counts the nodes into `nodes`.
///
/// Every other shape answers no, and that is the safe direction: a shape this walk does not
/// name might call user code, touch a store or leave the body, and declining only keeps the
/// call.
fn pure(data: &Data, v: &Value, assigned: &mut HashSet<u16>, nodes: &mut usize) -> bool {
    *nodes += 1;
    match v {
        Value::Int(_)
        | Value::Long(_)
        | Value::Float(_)
        | Value::Single(_)
        | Value::Boolean(_)
        | Value::Var(_) => true,
        Value::Span(s) => pure(data, &s.1, assigned, nodes),
        Value::Call(op, args) => {
            (*op as usize) < data.definitions.len()
                && data.def(*op).name().starts_with("Op")
                && args.iter().all(|a| pure(data, a, assigned, nodes))
        }
        Value::If(c, t, e) => {
            pure(data, c, assigned, nodes)
                && pure(data, t, assigned, nodes)
                && pure(data, e, assigned, nodes)
        }
        // A tuple literal of pure elements: the tuple clause's result.
        Value::Tuple(items) => items.iter().all(|i| pure(data, i, assigned, nodes)),
        Value::Block(b) => {
            let body: Vec<&Value> = b
                .operators
                .iter()
                .filter(|o| !matches!(o, Value::Line(_)))
                .collect();
            let Some((last, init)) = body.split_last() else {
                return false;
            };
            init.iter()
                .all(|s| statement(data, s, assigned, nodes) || read(data, s, assigned, nodes))
                && pure(data, last, assigned, nodes)
        }
        _ => false,
    }
}

/// `@FR-R-InlineLeaf`'s reader clause: `OpReadFile(f, OpCreateStack(t), n, tp)` as a
/// statement — a read of `n` bytes from the file `f` into the local `t`, which it assigns.
/// Which variable `f` is, and that the body names it nowhere else, is checked apart
/// ([`file_uses`]); a body with no `File` parameter has no variable this could type-check
/// with.
fn read(data: &Data, v: &Value, assigned: &mut HashSet<u16>, nodes: &mut usize) -> bool {
    *nodes += 1;
    let Value::Call(op, args) = v.unspan() else {
        return false;
    };
    if data.def(*op).name() != "OpReadFile" {
        return false;
    }
    let [file, slot, bytes, tp] = args.as_slice() else {
        return false;
    };
    let Value::Call(address, of) = slot.unspan() else {
        return false;
    };
    let [Value::Var(t)] = of.as_slice() else {
        return false;
    };
    if data.def(*address).name() != "OpCreateStack" || !matches!(file.unspan(), Value::Var(_)) {
        return false;
    }
    assigned.insert(*t);
    literal(tp) && pure(data, bytes, assigned, nodes)
}

/// How often `f` is named in `v`, and how often as the file operand of an `OpReadFile`: equal
/// when the body uses the file parameter for nothing but reads.
fn file_uses(data: &Data, v: &Value, f: u16) -> (usize, usize) {
    let (mut all, mut read) = (0, 0);
    v.any_node(&mut |n| {
        match n {
            Value::Var(x) if *x == f => all += 1,
            // A write of the parameter is a use the read count never matches.
            Value::Set(x, _) if *x == f => all += 1,
            Value::Call(op, args)
                if data.def(*op).name() == "OpReadFile"
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == f) =>
            {
                read += 1;
            }
            _ => {}
        }
        false
    });
    (all, read)
}

/// An assignment of a pure expression — the only statement a leaf's blocks may hold before
/// their result.
fn statement(data: &Data, v: &Value, assigned: &mut HashSet<u16>, nodes: &mut usize) -> bool {
    let Value::Set(x, e) = v else {
        return false;
    };
    assigned.insert(*x);
    pure(data, e, assigned, nodes)
}

/// The scalar appends the appender clause admits: `OpPush…(OpGetField(r, offset, type), …)`.
const PUSH_OPS: [&str; 7] = [
    "OpPushInt",
    "OpPushFloat",
    "OpPushSingle",
    "OpPushBoolean",
    "OpPushEnum",
    "OpPushCharacter",
    "OpPushByte",
];

/// `@FR-R-InlineLeaf`'s appender clause: one element appended to a vector field of a record
/// parameter, `r.f += [e]` — the push's vector is the field read straight off one of
/// `records`, and every other operand is pure.  The count of `r`'s uses is checked apart
/// ([`record_uses`]), so a record read anywhere else in the body still declines.
fn push(
    data: &Data,
    v: &Value,
    records: &[u16],
    assigned: &mut HashSet<u16>,
    nodes: &mut usize,
) -> bool {
    *nodes += 1;
    let Value::Call(op, args) = v.unspan() else {
        return false;
    };
    if !PUSH_OPS.contains(&data.def(*op).name()) {
        return false;
    }
    let Some((target, rest)) = args.split_first() else {
        return false;
    };
    let Value::Call(get, field) = target.unspan() else {
        return false;
    };
    data.def(*get).name() == "OpGetField"
        && field.len() == 3
        && matches!(field[0].unspan(), Value::Var(r) if records.contains(r))
        && literal(&field[1])
        && literal(&field[2])
        && rest.iter().all(|a| pure(data, a, assigned, nodes))
}

/// How often `r` is read in `v`, and how often as a push's record operand: equal when the
/// body uses the record parameter for nothing but its appends.
fn record_uses(data: &Data, v: &Value, r: u16) -> (usize, usize) {
    let (mut all, mut pushed) = (0, 0);
    v.any_node(&mut |n| {
        if matches!(n, Value::Var(x) if *x == r) {
            all += 1;
        }
        if let Value::Call(op, args) = n
            && PUSH_OPS.contains(&data.def(*op).name())
            && let Some(Value::Call(_, field)) = args.first().map(Value::unspan)
            && matches!(field.first().map(Value::unspan), Some(Value::Var(x)) if *x == r)
        {
            pushed += 1;
        }
        false
    });
    (all, pushed)
}

/// `@FR-R-InlineLeaf`'s appender clause: `admit` for a void body — every statement a scalar
/// assignment or a push onto a record parameter's field, and each record read for nothing else.
fn admit_appender(
    data: &Data,
    def: &crate::data::Definition, def_body: &crate::data::Body,
    params: Vec<u16>,
    vars: Vec<(String, Type)>,
    records: Vec<u16>,
    unused: Vec<u16>,
    body: &[&Value],
) -> Result<Leaf, &'static str> {
    let mut assigned = HashSet::new();
    let mut nodes = 0usize;
    for s in body {
        if !statement(data, s, &mut assigned, &mut nodes)
            && !push(data, s, &records, &mut assigned, &mut nodes)
        {
            return Err("an appender statement other than an assignment or a push");
        }
    }
    for &r in &records {
        if assigned.contains(&r) {
            return Err("an appender that rebinds its record");
        }
        let (all, pushed) = record_uses(data, def_body.code(), r);
        if all != pushed {
            return Err("an appender that reads its record other than to push");
        }
    }
    if nodes > MAX_NODES {
        return Err("a body too large to copy into every call site");
    }
    Ok(Leaf {
        name: def.name().to_string(),
        params,
        vars,
        assigned,
        stmts: body.iter().map(|s| (*s).clone()).collect(),
        tail: Value::Null,
        result: Type::Void,
        records,
        appender: true,
        unused,
    })
}

/// A leaf's variables for the caller: every one's name and type, the record parameters read
/// in place at the call (the appender clause's records, the reader clause's files) and the
/// temporaries the body never reads.  Any other variable that is not a scalar declines.
#[expect(clippy::type_complexity, reason = "three plain lists, built together")]
fn variables(
    data: &Data,
    def_body: &crate::data::Body,
    appender: bool,
) -> Result<(Vec<(String, Type)>, Vec<u16>, Vec<u16>), &'static str> {
    let fv = &def_body.variables;
    let mut vars = Vec::new();
    let mut records = Vec::new();
    let mut unused = Vec::new();
    // `@FR-R-InlineLeaf`'s reader clause: the `File` parameters of a leaf with a result.
    let file = if appender || off_reader() {
        u32::MAX
    } else {
        data.def_nr("File")
    };
    for v in 0..fv.count() {
        if fv.is_captured(v) {
            return Err("a captured variable");
        }
        if !scalar(fv.tp(v)) {
            let in_place = fv.is_argument(v)
                && match fv.tp(v) {
                    Type::Reference(d, _) => appender || (*d == file && file != u32::MAX),
                    _ => false,
                };
            if in_place {
                records.push(v);
            } else if appender
                && !fv.is_argument(v)
                && !def_body.code()
                    .any_node(&mut |n| matches!(n, Value::Var(x) if *x == v))
            {
                // Parser-declared temporary unreferenced after fused push
                // (`_elm_1` of `r.f += [e]`): not copied into the caller.
                unused.push(v);
            } else {
                return Err("a non-scalar variable");
            }
        }
        vars.push((fv.name(v).to_string(), fv.tp(v).clone()));
    }
    Ok((vars, records, unused))
}

/// The leaf a call of `d` may be replaced by, or `None` — and why, for the trace.
/// Is `d` a scalar leaf this rewrite replaces by its body — every parameter and its result a
/// scalar, so a call of it over scalar expressions is one (no `File` the reader clause
/// reads)?  `ctor_shape` asks it of a constructor's field values on the parser's bodies,
/// where such a call still stands that the IR phase meets as an `Inline` block.
pub(crate) fn is_scalar_leaf(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    !off_all()
        && scalar(&def.returned)
        && def.attributes.iter().all(|a| scalar(&a.typedef))
        && admit(data, d).is_ok()
}

pub(crate) fn admit(data: &Data, d: u32) -> Result<Leaf, &'static str> {
    let def = data.def(d);
    let def_body = data.body(d);
    let def_body = data.body(d);
    let def_body = data.body(d);
    if def.def_type != DefType::Function {
        return Err("not a function");
    }
    let Value::Block(b) = def_body.code() else {
        return Err("no loft body");
    };
    // A `#c_twin`'s call is how the C backend reaches its C routine: inlined, the body would
    // run there instead (`Data::with_c_twins_bound`).
    if def.is_c_twin() {
        return Err("a #c_twin, whose C routine the C backend calls");
    }
    // `@FR-R-InlineLeaf`'s tuple clause: a result that is a tuple of scalars, built by
    // tuple literals, travels as the inlined block's value like a scalar does.
    let tuple_of_scalars = match &def.returned {
        Type::Tuple(es) => es.iter().all(scalar),
        // Not peeled: a `τ?` result admits the null the reductions would have to prove away.
        Type::Optional(_) => false,
        _ => false,
    };
    // `@FR-R-InlineLeaf`'s appender clause: a void body appending to record parameters.
    let appender = matches!(def.returned, Type::Void) && !off_appender();
    if !scalar(&def.returned) && !tuple_of_scalars && !appender {
        return Err("a non-scalar result");
    }
    let fv = &def_body.variables;
    let (vars, records, unused) = variables(data, def_body, appender)?;
    if appender && records.is_empty() {
        return Err("a void body with no record to append to");
    }
    let mut params = Vec::new();
    for a in &def.attributes {
        let v = fv.var(a.var_name());
        if v == u16::MAX || !fv.is_argument(v) {
            return Err("a parameter without its variable");
        }
        params.push(v);
    }
    let body: Vec<&Value> = b
        .operators
        .iter()
        .filter(|o| !matches!(o, Value::Line(_)))
        .collect();
    if body.is_empty() {
        return Err("an empty body");
    }
    let mut assigned = HashSet::new();
    let mut nodes = 0usize;
    if appender {
        return admit_appender(data, def, def_body, params, vars, records, unused, &body);
    }
    // The line markers go with the call, so each value the body computes carries its own
    // line as a `Span`: a fault inside it reports the leaf's line, not the call's.
    let located = located(&b.operators, def.position.file, def.position.line);
    let body: Vec<&Value> = located
        .iter()
        .filter(|o| !matches!(o, Value::Line(_)))
        .collect();
    let Some((last, init)) = body.split_last() else {
        return Err("an empty body");
    };
    for s in init {
        if !statement(data, s, &mut assigned, &mut nodes) {
            return Err("a statement other than an assignment");
        }
    }
    // A `return` is read as its value, which keeps the span of the statement around it.
    let tail = match last {
        Value::Return(e) => (**e).clone(),
        Value::Span(s) => match &s.1 {
            Value::Return(e) => spanned((**e).clone(), s.0),
            _ => (*last).clone(),
        },
        e => (*e).clone(),
    };
    if !pure(data, &tail, &mut assigned, &mut nodes) {
        return Err("a result other than operators over variables and literals");
    }
    if nodes > MAX_NODES {
        return Err("a body too large to copy into every call site");
    }
    for &f in &records {
        let (all, read) = file_uses(data, def_body.code(), f);
        if all != read {
            return Err("a reader that uses its file other than to read a scalar");
        }
    }
    Ok(Leaf {
        name: def.name().to_string(),
        params,
        vars,
        assigned,
        stmts: init.iter().map(|s| (*s).clone()).collect(),
        tail,
        result: def.returned.clone(),
        records,
        appender: false,
        unused: Vec::new(),
    })
}

/// A leaf body's statements with each computed value wrapped in a `Span` at the line of the
/// marker before it, inside nested blocks and `if` arms too; a value that already has a span
/// keeps it.  `@FR-R-InlineLeaf`: the markers are dropped at the call so the CALLER's lines
/// stay its own, and a fault's position comes from these spans — exact,
/// and the same with the pass off (`LOFT_NO_INLINE_LEAF`), which @C120 asks of every rewrite.
fn located(ops: &[Value], file: crate::lexer::FileName, line: u32) -> Vec<Value> {
    let mut at = line;
    ops.iter()
        .map(|o| {
            if let Value::Line(n) = o {
                at = *n;
                return o.clone();
            }
            let pos = Position {
                file,
                line: at,
                pos: 1,
            };
            match o {
                // Already located: the blocks inside it take ITS line.
                Value::Span(sp) => Value::Span(Box::new((sp.0, locate(&sp.1, file, sp.0.line)))),
                Value::Set(x, e) => Value::Set(*x, Box::new(spanned(locate(e, file, at), pos))),
                Value::Return(e) => Value::Return(Box::new(spanned(locate(e, file, at), pos))),
                other => spanned(locate(other, file, at), pos),
            }
        })
        .collect()
}

/// `v` with the blocks inside it located (see [`located`]).
fn locate(v: &Value, file: crate::lexer::FileName, line: u32) -> Value {
    match v {
        // A spanned value keeps its span; the blocks inside it take its line.
        Value::Span(sp) => Value::Span(Box::new((sp.0, locate(&sp.1, file, sp.0.line)))),
        Value::Block(b) => Value::Block(Box::new(Block {
            operators: located(&b.operators, file, line),
            ..(**b).clone()
        })),
        Value::If(c, t, e) => Value::If(
            c.clone(),
            Box::new(locate(t, file, line)),
            Box::new(locate(e, file, line)),
        ),
        other => other.clone(),
    }
}

/// `v` at `pos`, unless it already carries a span or no line is known.
fn spanned(v: Value, pos: Position) -> Value {
    if pos.line == 0 || matches!(v, Value::Span(_)) {
        v
    } else {
        Value::Span(Box::new((pos, v)))
    }
}
