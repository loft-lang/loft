// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Which functions `@FR-R-CtorLiteral` replaces by their record literal: the SHAPE of a
//! constructor — a body that mints its return buffer and writes its fields from its
//! parameters — and what a call of one is replaced by.  A pure reading of a definition's
//! body; the rewrite itself is `ctor_literal`.  It sits in the front layer so that a pass
//! that runs before the IR phase can ask what the rewrite will admit: `variants::loop_kept`
//! asks it on the parser's bodies (@C153).
use crate::data::{Data, DefType, Type, Value};
use std::collections::HashMap;

fn off() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_CTOR_LITERAL").is_ok_and(|v| v != "0"))
}

/// What a constructor's body writes, over its own variable numbers.
pub(crate) struct Ctor {
    pub(crate) name: String,
    /// The store type the buffer is minted as.
    pub(crate) tp: i32,
    /// The hidden return buffer's variable.
    pub(crate) buf: u16,
    /// The parameters in call order (the buffer last).
    pub(crate) params: Vec<u16>,
    /// The literal group after the mint, in order: zeros, scalar sets, vector fills.
    pub(crate) group: Vec<Value>,
    /// The record holds a vector field: no value record can carry it, so the literal
    /// replaces a store the call minted anyway.
    pub(crate) has_vectors: bool,
}

pub(crate) fn name(data: &Data, d: u32) -> &str {
    if (d as usize) < data.definitions.len() {
        data.def(d).name()
    } else {
        ""
    }
}

pub(crate) fn is_var(v: &Value, x: u16) -> bool {
    matches!(v.unspan(), Value::Var(w) if *w == x)
}

pub(crate) fn literal(v: &Value) -> bool {
    matches!(
        v.unspan(),
        Value::Int(_)
            | Value::Long(_)
            | Value::Float(_)
            | Value::Single(_)
            | Value::Boolean(_)
            | Value::Null
    )
}

/// An operator over variables and literals that neither writes nor reads a store: the
/// operator families of integer, float and boolean arithmetic, comparison and conversion.
/// Evaluating one earlier or later, or twice, answers the same.  Before the IR phase
/// (`pre_inline`) a call of a scalar leaf over such expressions is one too: `@FR-R-InlineLeaf`
/// replaces it by the `Inline` block this reads after it.
pub(crate) fn scalar_expr(data: &Data, v: &Value, pre_inline: bool) -> bool {
    match v.unspan() {
        Value::Var(_) => true,
        Value::Call(d, args)
            if pre_inline
                && !name(data, *d).starts_with("Op")
                && crate::leaf_shape::is_scalar_leaf(data, *d) =>
        {
            args.iter().all(|a| scalar_expr(data, a, pre_inline))
        }
        Value::Call(op, args) => {
            const FAMILIES: [&str; 22] = [
                "OpAdd", "OpMin", "OpMul", "OpDiv", "OpRem", "OpConv", "OpEq", "OpNe", "OpLt",
                "OpLe", "OpGt", "OpGe", "OpAnd", "OpOr", "OpNot", "OpNeg", "OpEor", "OpLand",
                "OpLor", "OpSLeft", "OpSRight", "OpAbs",
            ];
            let n = name(data, *op);
            FAMILIES.iter().any(|f| n.starts_with(f))
                && !n.contains("Text")
                && args.iter().all(|a| scalar_expr(data, a, pre_inline))
        }
        Value::Block(b) if b.name == "Inline" => {
            b.operators
                .iter()
                .filter(|o| !matches!(o, Value::Line(_)))
                .count()
                == 1
                && b.operators
                    .iter()
                    .filter(|o| !matches!(o, Value::Line(_)))
                    .all(|o| scalar_expr(data, o, pre_inline))
        }
        Value::If(c, t, e) => {
            scalar_expr(data, c, pre_inline)
                && scalar_expr(data, t, pre_inline)
                && scalar_expr(data, e, pre_inline)
        }
        other => literal(other),
    }
}

pub(crate) fn mentions(v: &Value, x: u16) -> bool {
    v.any_node(&mut |n| match n {
        Value::Var(w) | Value::Set(w, _) => *w == x,
        _ => false,
    })
}

/// The type the constructor's prologue mints its buffer as: `if <present> {} else
/// OpDatabase(buf, tp)`.
fn mint_type(data: &Data, prologue: &Value, buf: u16) -> Result<i32, &'static str> {
    match prologue.unspan() {
        Value::If(_, _, f) => match f.unspan() {
            Value::Call(op, a)
                if name(data, *op) == "OpDatabase" && a.len() == 2 && is_var(&a[0], buf) =>
            {
                match a[1].unspan() {
                    Value::Int(t) => Ok(*t),
                    _ => Err("a mint of a computed type"),
                }
            }
            _ => Err("a mint other than the buffer's prologue"),
        },
        _ => Err("a mint other than the buffer's prologue"),
    }
}

/// The literal group's writes: a scalar field from operators over the scalar parameters, a
/// vector field's zero, a vector parameter appended whole into its field — each vector
/// parameter exactly once.
fn check_writes(
    data: &Data,
    writes: &[&Value],
    buf: u16,
    params: &[u16],
    fv: &crate::variables::Function,
    pre_inline: bool,
) -> Result<(), &'static str> {
    let scalar_params: Vec<u16> = params
        .iter()
        .copied()
        .filter(|p| !matches!(fv.tp(*p).base(), Type::Vector(_, _)))
        .collect();
    let mut vec_uses: HashMap<u16, usize> = HashMap::new();
    for w in writes {
        let Value::Call(op, a) = w.unspan() else {
            return Err("a statement in the literal that is not a write");
        };
        let n = name(data, *op);
        if n == "OpAppendVector" {
            // `OpAppendVector(OpGetField(buf, off, vtp), p, 0)` — a vector parameter, whole.
            let field_ok = matches!(a.first().map(Value::unspan), Some(Value::Call(g, ga))
                if name(data, *g) == "OpGetField" && ga.len() == 3 && is_var(&ga[0], buf)
                    && matches!(ga[1].unspan(), Value::Int(_)) && matches!(ga[2].unspan(), Value::Int(_)));
            let Some(Value::Var(p)) = a.get(1).map(Value::unspan) else {
                return Err("a vector field filled from something other than a parameter");
            };
            if !field_ok
                || !params.contains(p)
                || !matches!(a.get(2).map(Value::unspan), Some(Value::Int(0)))
            {
                return Err("a vector field filled from something other than a parameter");
            }
            *vec_uses.entry(*p).or_insert(0) += 1;
            continue;
        }
        if !n.starts_with("OpSet") || n.contains("Text") || a.len() != 3 || !is_var(&a[0], buf) {
            return Err("a write of a kind the literal does not hold");
        }
        if !matches!(a[1].unspan(), Value::Int(_)) {
            return Err("a write at a computed offset");
        }
        let val = &a[2];
        if !scalar_expr(data, val, pre_inline) {
            return Err("a field computed by more than operators");
        }
        let mut bad = false;
        val.any_node(&mut |x| {
            if let Value::Var(v) = x
                && !scalar_params.contains(v)
            {
                bad = true;
            }
            false
        });
        if bad {
            return Err("a field that reads something other than a scalar parameter");
        }
    }
    // Every vector parameter is used exactly once, by its fill; the unused locals stay unused.
    for p in params {
        if matches!(fv.tp(*p).base(), Type::Vector(_, _)) && vec_uses.get(p).copied() != Some(1) {
            return Err("a vector parameter read other than once, whole");
        }
    }
    Ok(())
}

/// The constructor a call of `d` is replaced by, or why not.
/// Is `d` a constructor this rewrite replaces at a declaring call (its body is the literal
/// group over its parameters)?  The variant pass asks it on the parser's bodies
/// (`variants::loop_kept`): a local such a call declares in a loop is the record
/// `@FR-R-LoopRecord` keeps across the passes once the call is its literal.
pub(crate) fn is_constructor(data: &Data, d: u32) -> bool {
    runs(data) && admit(data, d, true).is_ok()
}

/// Does the rewrite run on this program: not switched off, not an open world (a library
/// image others link against) and not a program whose entries are observed one by one (the
/// test runner's)?
pub(crate) fn runs(data: &Data) -> bool {
    !off() && !data.open_world && !data.observes_entries
}

pub(crate) fn admit(data: &Data, d: u32, pre_inline: bool) -> Result<Ctor, &'static str> {
    let def = data.def(d);
    let def_body = data.body(d);
    if def.def_type != DefType::Function {
        return Err("not a function");
    }
    let Value::Block(body) = def_body.code() else {
        return Err("no loft body");
    };
    let Some(bi) = crate::ir_shape::ret_buffer_attr(def) else {
        return Err("no record result");
    };
    if bi + 1 != def.attributes.len() {
        return Err("the return buffer is not the last parameter");
    }
    let fv = &def_body.variables;
    let mut params = Vec::new();
    for a in &def.attributes {
        let v = fv.var(a.var_name());
        if v == u16::MAX || !fv.is_argument(v) || fv.is_captured(v) {
            return Err("a parameter without its variable");
        }
        params.push(v);
    }
    let buf = params[bi];
    // The body: unused locals declared null, then `return <object>` or the object itself.
    let ops: Vec<&Value> = body
        .operators
        .iter()
        .filter(|o| !matches!(o.unspan(), Value::Line(_)))
        .collect();
    let Some((last, init)) = ops.split_last() else {
        return Err("an empty body");
    };
    let mut unused = Vec::new();
    for s in init {
        let Value::Set(v, rhs) = s.unspan() else {
            return Err("a statement before the literal");
        };
        if !matches!(rhs.unspan(), Value::Null) {
            return Err("a statement before the literal");
        }
        unused.push(*v);
    }
    let object = match last.unspan() {
        Value::Return(e) => e.unspan(),
        e => e,
    };
    let Value::Block(obj) = object else {
        return Err("a result other than a record literal");
    };
    let group: Vec<&Value> = obj
        .operators
        .iter()
        .filter(|o| !matches!(o.unspan(), Value::Line(_)))
        .collect();
    let Some((tail, init)) = group.split_last() else {
        return Err("an empty literal");
    };
    if !is_var(tail, buf) {
        return Err("a literal that does not answer its buffer");
    }
    let Some((prologue, writes)) = init.split_first() else {
        return Err("no mint");
    };
    let tp = mint_type(data, prologue, buf)?;
    check_writes(data, writes, buf, &params[..bi], fv, pre_inline)?;
    if unused
        .iter()
        .any(|u| writes.iter().any(|w| mentions(w, *u)))
    {
        return Err("a local the literal reads");
    }
    let has_vectors = match def.returned.peel_link() {
        Type::Reference(r, _) => data
            .def(*r)
            .attributes
            .iter()
            .any(|a| matches!(a.typedef.base(), Type::Vector(_, _))),
        _ => false,
    };
    Ok(Ctor {
        has_vectors,
        name: def.name().to_string(),
        tp,
        buf,
        params,
        group: writes.iter().map(|w| (*w).clone()).collect(),
    })
}
