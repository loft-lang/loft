// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: the call shapes it shares with the parser

//! Small readers of the IR's call shapes, asked by the parser and the native generator
//! alike: a call to a definition by name, a bare variable or integer operand, a standard-
//! library function whose whole body is one op (`one_op_wrapper`), and a `split` with a
//! constant separator into a hidden buffer (`split_call`), and the two facts
//! `@FR-R-LoopRecord` reads of a local — the record it may keep and the type its mint names,
//! which the variant pass asks before the IR phase.  Pure functions of `Data`, so they sit in
//! the core layer with it.
use crate::data::{Data, DefType, Type, Value};

pub(crate) fn call_named<'v>(stmt: &'v Value, data: &Data, name: &str) -> Option<&'v [Value]> {
    if let Value::Call(d, args) = stmt.unspan()
        && (*d as usize) < data.definitions.len()
        && data.def(*d).name() == name
    {
        Some(args)
    } else {
        None
    }
}

pub(crate) fn as_var(v: Option<&Value>) -> Option<u16> {
    match v.map(Value::unspan) {
        Some(Value::Var(w)) => Some(*w),
        _ => None,
    }
}

pub(crate) fn as_int(v: Option<&Value>) -> Option<i32> {
    match v.map(Value::unspan) {
        Some(Value::Int(n)) => Some(*n),
        _ => None,
    }
}

/// `OpDistinctStore(a, b)` of two locals: does `a` hold another store than `b`?
pub(crate) fn stores_compared(cond: &Value, data: &Data) -> Option<(u16, u16)> {
    let Value::Call(d, args) = cond.unspan() else {
        return None;
    };
    if data.def(*d).name() != "OpDistinctStore" {
        return None;
    }
    match args.as_slice() {
        [a, b] => match (a.unspan(), b.unspan()) {
            (Value::Var(a), Value::Var(b)) => Some((*a, *b)),
            _ => None,
        },
        _ => None,
    }
}

/// Is `d_nr` a stdlib ONE-OP wrapper: a loft function whose whole body is
/// one native op over its own parameters (`pub fn len(both: vector) -> integer {
/// OpLengthVector(both) }`, `sqrt` = `OpMathFuncFloat(9, both)`)?
///
/// Answers the op and the operand list to emit in the wrapper's place, each operand a
/// PARAMETER INDEX or a constant the body spells.  A body that does anything else — a
/// conversion (`exp` passes `E as single`), a second statement, a call to another loft
/// function, a return buffer — answers `None` and the call is emitted as a call.
/// Emitting the op instead of the call changes nothing the program can observe (the
/// wrapper's Rust body IS the op's template) and lets the registry's header-aware emitters
/// see the op: `len(d)` after a view binding or inside a hoisted loop reads the header's
/// length instead of resolving the store.
#[must_use]
/// Enforces `@FR-R-Wrapper`, the STDLIB qualifier included.
pub fn one_op_wrapper(data: &Data, d_nr: u32) -> Option<(u32, Vec<WrapperOperand>)> {
    let (op, args) = one_op_wrapper_call(data, d_nr)?;
    let operands = args
        .iter()
        .map(|a| match a.unspan() {
            Value::Var(v) => WrapperOperand::Param(*v),
            other => WrapperOperand::Const(other.clone()),
        })
        .collect();
    Some((op, operands))
}

/// [`one_op_wrapper`] without the operand list: the op and the wrapper body's own argument
/// nodes, each a parameter `Var` or an `Int` constant — borrowed, so a caller asking once per
/// call site allocates nothing.
#[must_use]
pub fn one_op_wrapper_call(data: &Data, d_nr: u32) -> Option<(u32, &[Value])> {
    if (d_nr as usize) >= data.definitions.len() {
        return None;
    }
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !def.rust().is_empty() || matches!(def_body.code(), Value::Null) {
        return None;
    }
    if def.hidden_return_buffer_attr().is_some() {
        return None;
    }
    // Only the STDLIB's wrappers.  A user function's CALL is itself observable: the live
    // tier may flip it to the interpreter (`live_flipped`), and its frame is on the shadow
    // call stack — emitting its op in place of the call skips both.  A stdlib wrapper has
    // neither (a `t_` method carries no frame and no live check), so for it and only for
    // it the op IS the call.  Measured: a one-op user function (`fn reader(w: W) -> integer
    // { w.a }`) flipped to the interpreter ran compiled, and the wasm live-dispatch probe
    // counted 0 dispatches where it expected 2.
    // The source id alone does not say it: a REPL input keeps the stdlib's source 0 (its
    // names resolve in that scope, `Parser::parse_str`), so a function typed at the prompt
    // would pass, and its call — the one a breakpoint stops on — vanished.  The definition's
    // FILE is what says "the standard library" (`Definition::is_stdlib`).
    if def.source() != crate::data::STD_SOURCE || !def.is_stdlib() {
        return None;
    }
    // A text parameter or result takes the CALL's conversions (a `String` result handed to
    // a `&str` parameter, a work buffer for the answer) that a template's operands do not
    // get, so `len(t)` and `print(t)` stay calls.
    if def
        .attributes()
        .iter()
        .any(|a| matches!(a.typedef.base(), Type::Text(_)))
        || matches!(def.returned().base(), Type::Text(_))
    {
        return None;
    }
    let params = def.attributes().len();
    // The body: a block of exactly one statement (line markers aside), which is the op
    // call, possibly under a `Return`.
    let mut stmt: Option<&Value> = None;
    match def_body.code().unspan() {
        Value::Block(b) => {
            for op in &b.operators {
                if matches!(op.unspan(), Value::Line(_)) {
                    continue;
                }
                if stmt.is_some() {
                    return None;
                }
                stmt = Some(op);
            }
        }
        other => stmt = Some(other),
    }
    let mut stmt = stmt?.unspan();
    if let Value::Return(inner) = stmt {
        stmt = inner.unspan();
    }
    let Value::Call(op, args) = stmt else {
        return None;
    };
    let callee = data.def(*op);
    let callee_body = data.body(*op);
    if !matches!(callee_body.code(), Value::Null) || callee.rust().is_empty() {
        return None;
    }
    let operand = |a: &Value| match a.unspan() {
        Value::Var(v) => (*v as usize) < params,
        Value::Int(_) => true,
        _ => false,
    };
    args.iter().all(operand).then_some((*op, args.as_slice()))
}

/// One operand of a [`one_op_wrapper`]'s op: the caller's argument at that parameter
/// position, or a constant the wrapper body spells (a libm selector).
#[derive(Clone, Debug, PartialEq)]
pub enum WrapperOperand {
    Param(u16),
    Const(Value),
}

/// The buffer and the separator of a call that is the standard library's `split` with a
/// constant, non-null separator and a hidden return buffer — the call both
/// `(R-LazySplit)` and `(R-SplitTable)` replace — or why it is not one.
pub(crate) fn split_call(
    call: &Value,
    data: &Data,
    vars: &crate::variables::Function,
) -> Result<(u16, char), &'static str> {
    let Some([_src, sep, buf]) = call_named(call, data, "t_4text_split") else {
        return Err("");
    };
    let Value::Call(d, _) = call.unspan() else {
        return Err("");
    };
    if !crate::file_access::is_stdlib_source(data.def(*d).position.file.as_str()) {
        return Err("`split` is not the standard library's");
    }
    let Some(code) = call_named(sep, data, "OpConvCharacterFromInt")
        .and_then(|a| a.first())
        .and_then(|a| match a.unspan() {
            Value::Int(k) => u32::try_from(*k).ok(),
            _ => None,
        })
    else {
        return Err("the separator is not a character constant");
    };
    let Some(separator) = char::from_u32(code).filter(|c| *c != '\0') else {
        return Err("the separator is the null character");
    };
    let Some(buf) = as_var(Some(buf)) else {
        return Err("the call's buffer is not a variable");
    };
    if buf >= vars.count() || !vars.label(buf).starts_with("__ref") {
        return Err("the call's buffer is not a hidden return buffer");
    }
    Ok((buf, separator))
}

/// Does node `n` ITSELF name variable `v` — as a `Var`, or as one of the variants that
/// carry a variable number outside a `Var` node?  Exhaustive, so a variant added later is a
/// compile error here instead of a mention this pass cannot see.
pub(crate) fn names_var(n: &Value, v: u16) -> bool {
    match n {
        Value::Var(x)
        | Value::Set(x, _)
        | Value::CallRef(x, _)
        | Value::Iter(x, ..)
        | Value::TupleGet(x, _)
        | Value::TuplePut(x, ..)
        | Value::FnRef(_, x, _)
        | Value::FnRefDnr(x) => *x == v,
        Value::Null
        | Value::Line(_)
        | Value::Span(_)
        | Value::Int(_)
        | Value::Enum(..)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Long(_)
        | Value::Single(_)
        | Value::Text(_)
        | Value::Call(..)
        | Value::Block(_)
        | Value::Insert(_)
        | Value::Return(_)
        | Value::Break(_)
        | Value::Continue(_)
        | Value::If(..)
        | Value::Loop(_)
        | Value::Drop(_)
        | Value::Keys(_)
        | Value::Tuple(_)
        | Value::Yield(_)
        | Value::Parallel(_)
        | Value::RawExpr(_) => false,
    }
}

/// The type `buf`'s mint names in `def_nr` — the first `OpDatabase(buf, tp)` found.
pub fn mint_type_of(data: &Data, def_nr: u32, buf: u16) -> Option<u16> {
    let mut tp = None;
    data.body(def_nr).code().any_node(&mut |n| {
        if let Some([b, Value::Int(t)]) = call_named(n, data, "OpDatabase")
            && matches!(b.unspan(), Value::Var(x) if *x == buf)
        {
            tp = u16::try_from(*t).ok();
        }
        tp.is_some()
    });
    tp
}

/// `@FR-R-LoopRecord`'s candidate, by what the local is: an author's dense, uncaptured
/// struct local — its struct's definition, or none.  [`loop_records`] asks it of each local a
/// loop declares; the variant pass asks it before any declaration is placed
/// (`variants::loop_kept`), so a record the loop may keep is left to it.
pub(crate) fn record_candidate(
    data: &Data,
    vars: &crate::variables::Function,
    v: u16,
) -> Option<u32> {
    if vars.label(v).starts_with("__")
        || vars.is_captured(v)
        || matches!(vars.tp(v), Type::Optional(_))
    {
        return None;
    }
    match vars.tp(v).peel_link() {
        Type::Reference(d, _) if data.def_type(*d) == DefType::Struct => Some(*d),
        _ => None,
    }
}

/// The hidden RETURN-BUFFER attribute of a record-returning function — the parameter
/// `ref_return` appends, a `Reference` or struct-enum marked hidden — by position, or
/// `None` for a function that has none.  ONE predicate for the four sites that drop it:
/// its NAME is `__retbuf` when the parser minted the buffer and the promoted LOCAL's own
/// name (`__ref_3`, `p`) when the buffer IS that local, so a name test sees half of them
/// (measured: `half_chord`'s buffer is `__ref_3`, and the call site kept passing it to a
/// signature that had dropped it).
#[must_use]
pub fn ret_buffer_attr(def: &crate::data::Definition) -> Option<usize> {
    def.attributes().iter().rposition(|a| {
        a.hidden
            && matches!(
                a.typedef.base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
    })
}

/// `@FR-E-Asgn` — can the value `v` leave the statement it stands in, by a `return` or by a
/// `break` or `continue` of a loop around it?  A jump that ends a loop inside `v` does not.
pub(crate) fn can_leave(v: &Value) -> bool {
    fn within(v: &Value, loops: u16) -> bool {
        match v.unspan() {
            Value::Return(_) => true,
            Value::Break(level) | Value::Continue(level) => *level >= loops,
            _ => {
                let inner = loops + u16::from(matches!(v.unspan(), Value::Loop(_)));
                let mut found = false;
                v.unspan()
                    .for_each_child(&mut |c| found |= within(c, inner));
                found
            }
        }
    }
    within(v, 0)
}

/// The first mention of text variable `p` under `node` that is NOT a text-value read, as
/// `opt::text_borrow::borrowed_text_walks` defines one — or `None` when every mention is.  Walks the tree
/// by hand rather than through `any_node` because the question is about a mention's
/// PARENT: the same `Var(p)` is a value read as a call's `text` operand and an escape as a
/// link's.
pub(crate) fn text_escapes(node: &Value, p: u16, data: &Data) -> Option<&'static str> {
    text_escapes_with(node, p, data, &|_| false)
}

/// [`text_escapes`] with the ONE bind of `p` the caller admits: a `Set(p, to)` for which
/// `bind_ok(to)` holds is the borrow's own binding, not a rebind.  A walk's loop variable
/// is bound in the loop head the walk never hands here; a discharge temp
/// (`opt::text_borrow::borrowed_discharge_temps`) is bound by a statement inside the body it reads.
pub(crate) fn text_escapes_with(
    node: &Value,
    p: u16,
    data: &Data,
    bind_ok: &dyn Fn(&Value) -> bool,
) -> Option<&'static str> {
    let text_escapes = |n: &Value, p: u16, data: &Data| text_escapes_with(n, p, data, bind_ok);
    match node {
        Value::Var(v) if *v == p => Some("read outside a text-value position"),
        Value::Set(v, to) => {
            if *v == p {
                if bind_ok(to) {
                    return text_escapes(to, p, data);
                }
                return Some("rebound in the body");
            }
            // The whole source of a bind into another slot is converted at the bind.
            if matches!(to.unspan(), Value::Var(s) if *s == p) {
                return None;
            }
            text_escapes(to, p, data)
        }
        Value::TuplePut(t, _, to) => {
            if matches!(to.unspan(), Value::Var(s) if *s == p) {
                return None;
            }
            if *t == p {
                return Some("written as a tuple");
            }
            text_escapes(to, p, data)
        }
        Value::Call(d, args) => {
            let known = (*d as usize) < data.definitions.len();
            let name = if known { data.def(*d).name() } else { "" };
            let attrs = if known {
                data.def(*d).attributes()
            } else {
                &[]
            };
            for (i, a) in args.iter().enumerate() {
                if matches!(a.unspan(), Value::Var(s) if *s == p) {
                    // `OpGetRecord`'s keys trail its declared parameters, and each is read
                    // into a `Content` at the call: a text VALUE.
                    let value_position = name == "OpFreeText"
                        || (matches!(name, "OpGetRecord" | "OpSetKeyed") && i >= attrs.len())
                        || attrs.get(i).is_some_and(|at| {
                            !at.constant && matches!(at.typedef.base(), Type::Text(_))
                        });
                    if !value_position {
                        return Some("handed to a call outside a text-value position");
                    }
                } else if let Some(why) = text_escapes(a, p, data) {
                    return Some(why);
                }
            }
            None
        }
        Value::Span(inner) => text_escapes(&inner.1, p, data),
        Value::Block(b) => b.operators.iter().find_map(|o| text_escapes(o, p, data)),
        Value::Loop(b) => b.operators.iter().find_map(|o| text_escapes(o, p, data)),
        Value::Insert(ops) => ops.iter().find_map(|o| text_escapes(o, p, data)),
        // The `?` discharge's own value arm — `if OpConvBoolFromText(p) { p } else { d }`
        // — reads `p` as the value its parent consumes within the statement.
        Value::If(cond, then, otherwise) => {
            let discharge = matches!(then.unspan(), Value::Var(s) if *s == p)
                && call_named(cond, data, "OpConvBoolFromText")
                    .and_then(|a| as_var(a.first()))
                    .is_some_and(|s| s == p);
            text_escapes(cond, p, data)
                .or_else(|| {
                    if discharge {
                        None
                    } else {
                        text_escapes(then, p, data)
                    }
                })
                .or_else(|| text_escapes(otherwise, p, data))
        }
        Value::Drop(inner) => text_escapes(inner, p, data),
        Value::Return(inner) => {
            if matches!(inner.unspan(), Value::Var(s) if *s == p) {
                return Some("returned");
            }
            text_escapes(inner, p, data)
        }
        // A fn-ref call, a parallel body, a yield, a keyed cursor, a tuple literal, a
        // link: any mention of `p` under these is an escape, and a subtree without one
        // is not — so the walk continues through them by the generic mention test.
        _ => {
            if node.any_node(&mut |n| matches!(n, Value::Var(v) if *v == p)) {
                Some("mentioned under a shape the borrow does not read")
            } else {
                None
            }
        }
    }
}
