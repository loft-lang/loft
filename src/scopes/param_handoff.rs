// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@C188`, `@FR-F-ParamRebind` with `@C185` — a PLAIN heap parameter handed to a `&`
//! parameter that the callee writes whole.
//!
//! `(F-ParamRebind)` makes that write the forwarder's own: the caller two frames up keeps its
//! value.  `(F-ParamRef)`/@C185 lowers the callee's whole write INTO the record its link names,
//! and the record a plain heap parameter names is the caller's (`(F-ParamHeap)`), so the
//! write would land there.  The callee cannot tell a parameter's place from any other, so the
//! FORWARDER rebinds: before the call it gives the parameter a copy of its own, which the
//! write then fills.
//!
//! The copy is made where it is the rule's answer, decided whole at compile time.  The callee
//! must write the parameter whole first on every path through it, and nothing written through
//! the parameter before.  The forwarder copies at its own top-level statement that holds the
//! parameter's first hand-off, into a local of its own that every later use names, and the
//! local is released as any local is: no witness, nothing told apart at run time.  So the
//! forwarder must not tell the copy from the caller's record: after that point, a write through
//! the parameter on a path where no hand-off ran yet, or a read of it there after an operation
//! that could reach the caller's record another way, is refused at the call
//! (`handoff_refusals`), as is a hand-off to a callee whose whole write is not first.
//! `LOFT_NO_PARAM_HANDOFF_COPY=1` switches both halves off.

use crate::data::{Data, DefType, Deps, Type, Value, v_set};
use crate::fxhash::FxHashMap as HashMap;

use super::reshape_refusals::{ReshapeRefusal, walk_lined};

fn enabled() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_PARAM_HANDOFF_COPY").is_some())
}

/// How a callee treats its `&` record parameter `i`: `None` when it never writes the record
/// whole, `Some(true)` when the whole write is first on every path (see the module comment),
/// `Some(false)` otherwise.
pub(super) type Memo = HashMap<(u32, usize), Option<bool>>;

fn is_var(v: &Value, p: u16) -> bool {
    matches!(v.unspan(), Value::Var(x) if *x == p)
}

fn mentions(v: &Value, p: u16) -> bool {
    v.any_node(&mut |n| {
        matches!(n, Value::Var(x) if *x == p) || matches!(n, Value::Set(x, _) if *x == p)
    })
}

/// The `&` argument shape: `OpCreateStack(Var(p))`, `OpVarRef(Var(p))`, or `p` itself (a `&`
/// parameter handed on).
fn handed_var(arg: &Value, data: &Data) -> Option<u16> {
    match arg.unspan() {
        Value::Var(v) => Some(*v),
        Value::Call(d, a)
            if a.len() == 1 && matches!(data.def(*d).name(), "OpCreateStack" | "OpVarRef") =>
        {
            match a[0].unspan() {
                Value::Var(v) => Some(*v),
                _ => None,
            }
        }
        _ => None,
    }
}

/// A `&` parameter a whole write fills in place: a record (`@C185`) or a keyed collection
/// (`OpReplaceKeyed` into the place).
fn record_link(tp: &Type) -> bool {
    matches!(tp.base(), Type::RefVar(inner)
        if inner.heap_def_nr().is_some()
            || crate::parser::vectors::is_keyed(inner)
            || matches!(inner.base(), Type::Vector(..)))
}

/// Is `op` a `&vector` parameter `p`'s whole write — the block the parser holds it in
/// (`Parser::VECTOR_REPLACE`), never a bare clear, which is a mutation (`@FR-F-ParamGrow`)?
fn vector_replace(op: &Value, p: u16, data: &Data) -> bool {
    matches!(op.unspan(), Value::Block(bl)
        if bl.name == crate::parser::Parser::VECTOR_REPLACE
            && op.any_node(&mut |n| matches!(n, Value::Call(d, a)
                if data.def(*d).name() == "OpClearVector" && a.first().is_some_and(|a| is_var(a, p)))))
}

/// The whole write of `p` that `op` is, by its op — `OpCopyRecord(src, p, tp)` for a record,
/// `OpReplaceKeyed(src, p, tp, …)` for a keyed collection, and a swap of the link: `p = null`
/// on a `&R?`, `p = p.left` on a recursive one, which ends the record in place — and its
/// source.
fn whole_write_op<'v>(op: &'v Value, p: u16, data: &Data) -> Option<&'v Value> {
    if vector_replace(op, p, data) {
        return Some(op);
    }
    if let Value::Set(x, rhs) = op.unspan()
        && *x == p
        && !super::nested_ref_args::is_repoint(rhs, data)
    {
        return Some(rhs);
    }
    let Value::Call(d, args) = op.unspan() else {
        return None;
    };
    let name = data.def(*d).name();
    let fits = match name {
        "OpCopyRecord" => args.len() == 3,
        "OpReplaceKeyed" => args.len() >= 3,
        _ => false,
    };
    (fits && is_var(&args[1], p)).then(|| &args[0])
}

/// Is `x` a name a record outside this frame is reached through: a parameter or a link?
fn reaches_out(f: &crate::variables::Function, x: u16) -> bool {
    f.is_argument(x) || matches!(f.tp(x).base(), Type::RefVar(_))
}

/// Could evaluating `v` write a record some other name reaches, or leave the frame?  A call
/// of a function (not an operator), a call through a function value, a write whose target
/// mentions a parameter or a link, a parameter set whole, a `return` or a `break`.
fn impure(v: &Value, data: &Data, f: &crate::variables::Function) -> bool {
    v.any_node(&mut |n| match n {
        Value::CallRef(..) | Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
        Value::Set(x, _) => reaches_out(f, *x),
        Value::Call(d, args) => {
            let def = data.def(*d);
            if !def.is_operator() {
                return true;
            }
            crate::parser::writes_its_first_argument(def.name())
                && args.first().is_some_and(|a| {
                    a.any_node(&mut |m| matches!(m, Value::Var(x) if reaches_out(f, *x)))
                })
        }
        _ => false,
    })
}

/// Is `op` the whole write of `p` — [`whole_write_op`], or `p` handed to a callee
/// whose own whole write of it is first — with `dirty` (a write that may reach the record by
/// another way already happened)?  `Some(ok)` when it is the write, `None` when it is not.
fn whole_write(
    op: &Value,
    p: u16,
    dirty: bool,
    data: &Data,
    f: &crate::variables::Function,
    memo: &mut Memo,
) -> Option<bool> {
    // loft#2839 — a function value handed `p` may write it whole, before or after a write
    // through it: which, its body decides, and the call cannot see that body.
    if hands_to_value(op, p, data, f) {
        return Some(false);
    }
    // A vector's whole write fills the place it clears: its source is not apart from it, so
    // it is first only where nothing has written through `p` before.
    if vector_replace(op, p, data) {
        return Some(!dirty);
    }
    if let Some(src) = whole_write_op(op, p, data) {
        return Some((!mentions(src, p) || !dirty) && !writes_through(src, p, data));
    }
    let Value::Call(d, args) = op.unspan() else {
        return None;
    };
    if data.def(*d).is_operator() || !matches!(data.def(*d).def_type, DefType::Function) {
        return None;
    }
    let mut at = None;
    for (j, a) in args.iter().enumerate() {
        if handed_var(a, data) == Some(p) {
            if at.is_some() {
                return Some(false);
            }
            at = Some(j);
        }
    }
    let j = at?;
    let attrs = data.def(*d).attributes();
    if !attrs.get(j).is_some_and(|a| record_link(&a.typedef)) {
        return None;
    }
    into_first(data, *d, j, memo).map(|first| {
        first
            && !dirty
            && args
                .iter()
                .enumerate()
                .all(|(k, a)| k == j || (!mentions(a, p) && !impure(a, data, f)))
    })
}

/// Is `op` a call through a function value, of `f`'s frame, that hands it `p` as a `&` record
/// link?
fn hands_to_value(op: &Value, p: u16, data: &Data, f: &crate::variables::Function) -> bool {
    let Value::CallRef(fv, args) = op.unspan() else {
        return false;
    };
    let Type::Function(params, ..) = f.tp(*fv).base() else {
        return false;
    };
    args.iter()
        .zip(params)
        .any(|(a, t)| handed_var(a, data) == Some(p) && record_link(t))
}

/// Does `callee` hand its parameter `i` to a function value, here or in a callee it hands it
/// on to?  Names the refusal's cause (loft#2839).
fn hands_on_to_value(data: &Data, callee: u32, i: usize, seen: &mut Vec<(u32, usize)>) -> bool {
    if seen.contains(&(callee, i)) || callee as usize >= data.definitions.len() {
        return false;
    }
    seen.push((callee, i));
    let def = data.def(callee);
    let Some(name) = def.attributes().get(i).map(|a| a.name.clone()) else {
        return false;
    };
    let p = def.variables.var(crate::variables::VarName::new(
        &name,
        def.attributes()[i].name_kind(),
    ));
    if p == u16::MAX {
        return false;
    }
    let mut on: Vec<(u32, usize)> = Vec::new();
    let direct = def.code.any_node(&mut |n| {
        if let Value::Call(d, args) = n
            && !data.def(*d).is_operator()
            && matches!(data.def(*d).def_type, DefType::Function)
        {
            for (j, a) in args.iter().enumerate() {
                if handed_var(a, data) == Some(p) {
                    on.push((*d, j));
                }
            }
        }
        hands_to_value(n, p, data, &def.variables)
    });
    direct
        || on
            .into_iter()
            .any(|(d, j)| hands_on_to_value(data, d, j, seen))
}

/// Does `v` write through `p` other than whole: an operator that writes its first argument,
/// handed `p`; `p` handed to any function.
fn writes_through(v: &Value, p: u16, data: &Data) -> bool {
    v.any_node(&mut |n| match n {
        Value::Call(d, args) => {
            let def = data.def(*d);
            if def.is_operator() {
                crate::parser::writes_its_first_argument(def.name())
                    && args.first().is_some_and(|a| mentions(a, p))
            } else {
                args.iter().any(|a| mentions(a, p))
            }
        }
        Value::CallRef(_, args) => args.iter().any(|a| mentions(a, p)),
        _ => false,
    })
}

/// `None`, `Some(true)` or `Some(false)` for parameter `i` of `callee` — see [`Memo`].
fn into_first(data: &Data, callee: u32, i: usize, memo: &mut Memo) -> Option<bool> {
    if let Some(r) = memo.get(&(callee, i)) {
        return *r;
    }
    // A cycle answers "not first": the copy is made only where the answer is known.
    memo.insert((callee, i), Some(false));
    let def = data.def(callee);
    let f = &def.variables;
    let Some(name) = def.attributes().get(i).map(|a| a.name.clone()) else {
        memo.insert((callee, i), None);
        return None;
    };
    let p = f.var(crate::variables::VarName::new(
        &name,
        def.attributes()[i].name_kind(),
    ));
    let writes_whole = p != u16::MAX
        && def.code.any_node(&mut |n| match n {
            // loft#2839 — a function value the parameter is handed to may write it whole
            // (`@C184` takes it to); read as no write, the forwarder made no copy and the
            // write landed in its caller's record.
            Value::CallRef(..) => hands_to_value(n, p, data, f),
            _ if whole_write_op(n, p, data).is_some() => true,
            Value::Call(d, args)
                if !data.def(*d).is_operator()
                    && matches!(data.def(*d).def_type, DefType::Function) =>
            {
                args.iter().enumerate().any(|(j, a)| {
                    handed_var(a, data) == Some(p)
                        && data
                            .def(*d)
                            .attributes()
                            .get(j)
                            .is_some_and(|at| record_link(&at.typedef))
                        && *d != callee
                })
            }
            _ => false,
        });
    if !writes_whole {
        memo.insert((callee, i), None);
        return None;
    }
    let ops: &[Value] = match def.code.unspan() {
        Value::Block(bl) => &bl.operators,
        _ => &[],
    };
    let mut dirty = false;
    let mut answer = Some(false);
    let mut found_into = false;
    for op in ops {
        if let Some(ok) = whole_write(op, p, dirty, data, f, memo) {
            answer = Some(ok);
            found_into = true;
            break;
        }
        if mentions(op, p) && (dirty || writes_through(op, p, data)) {
            break;
        }
        if impure(op, data, f) {
            dirty = true;
        }
    }
    // A callee whose whole write is no `Into` of its own (a hand-on found none) never writes
    // into the record.
    if !found_into && answer == Some(false) && !writes_into_somewhere(data, callee, p, memo) {
        answer = None;
    }
    memo.insert((callee, i), answer);
    answer
}

/// Does `callee` write its parameter `p` INTO its record anywhere — its own whole write
/// into it, or a hand-on to a callee that does?
fn writes_into_somewhere(data: &Data, callee: u32, p: u16, memo: &mut Memo) -> bool {
    let def = data.def(callee);
    let mut hand_ons: Vec<(u32, usize)> = Vec::new();
    let own = def.code.any_node(&mut |n| match n {
        _ if whole_write_op(n, p, data).is_some() => true,
        Value::Call(d, args)
            if !data.def(*d).is_operator()
                && matches!(data.def(*d).def_type, DefType::Function)
                && *d != callee =>
        {
            for (j, a) in args.iter().enumerate() {
                if handed_var(a, data) == Some(p)
                    && data
                        .def(*d)
                        .attributes()
                        .get(j)
                        .is_some_and(|at| record_link(&at.typedef))
                {
                    hand_ons.push((*d, j));
                }
            }
            false
        }
        _ => false,
    });
    own || hand_ons
        .into_iter()
        .any(|(d, j)| into_first(data, d, j, memo).is_some())
}

/// The plain heap parameter `arg` hands to a `&` record parameter, if it is one.
fn plain_heap_param(arg: &Value, data: &Data, d_nr: u32) -> Option<u16> {
    let Value::Call(d, a) = arg.unspan() else {
        return None;
    };
    if a.len() != 1 || data.def(*d).name() != "OpCreateStack" {
        return None;
    }
    let Value::Var(p) = a[0].unspan() else {
        return None;
    };
    let def = data.def(d_nr);
    let f = &def.variables;
    let hidden = def
        .attributes()
        .iter()
        .any(|at| at.hidden && f.var(at.var_name()) == *p);
    (f.is_argument(*p)
        && !hidden
        && !f.is_compiler_generated(*p)
        && !matches!(f.tp(*p).base(), Type::RefVar(_))
        && ((matches!(
            f.tp(*p).base(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        ) && f.tp(*p).heap_def_nr().is_some())
            || crate::parser::vectors::is_keyed(f.tp(*p))
            || matches!(f.tp(*p).base(), Type::Vector(..))))
    .then_some(*p)
}

/// The hand-offs in `node`, a call: `(argument index, parameter, first?)`.
fn handoffs(node: &Value, data: &Data, d_nr: u32, memo: &mut Memo) -> Vec<(usize, u16, bool)> {
    let Value::Call(c, args) = node.unspan() else {
        return Vec::new();
    };
    let cdef = data.def(*c);
    if cdef.is_operator() || !matches!(cdef.def_type, DefType::Function) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (i, a) in args.iter().enumerate() {
        if let Some(p) = plain_heap_param(a, data, d_nr)
            && cdef
                .attributes()
                .get(i)
                .is_some_and(|at| record_link(&at.typedef))
            && let Some(first) = into_first(data, *c, i, memo)
        {
            out.push((i, p, first));
        }
    }
    out
}

/// Where the forwarder `d_nr` copies plain parameter `p`: the index of its top-level statement
/// that holds `p`'s first hand-off.  `Err(())` when the copy would differ from the rules (a
/// hand-off to a callee whose whole write is not first, or a use after that statement the
/// copy would answer otherwise); `Ok(None)` when `p` is handed to no whole writer.
fn plan(data: &Data, d_nr: u32, p: u16, memo: &mut Memo) -> Result<Option<usize>, ()> {
    let def = data.def(d_nr);
    let Value::Block(bl) = def.code.unspan() else {
        return Ok(None);
    };
    let mut first_at = None;
    let mut refused = false;
    for (i, op) in bl.operators.iter().enumerate() {
        op.walk(&mut |n| {
            for (_, q, first) in handoffs(n, data, d_nr, memo) {
                if q == p {
                    refused |= !first;
                    first_at.get_or_insert(i);
                }
            }
        });
    }
    let Some(at) = first_at else {
        return Ok(None);
    };
    if refused {
        return Err(());
    }
    let mut scan = Scan {
        data,
        d_nr,
        f: &def.variables,
        p,
        memo,
        bad: false,
    };
    let (mut done, mut dirty) = (false, false);
    for op in &bl.operators[at..] {
        scan.scan(op, &mut done, &mut dirty);
    }
    if scan.bad { Err(()) } else { Ok(Some(at)) }
}

/// The walk after the copy point: `done` — a hand-off of `p` (or a whole rebind) ran on every
/// path to here, so `p` is the forwarder's own; `dirty` — an operation that could reach the
/// caller's record another way ran where it was not.
struct Scan<'a> {
    data: &'a Data,
    d_nr: u32,
    f: &'a crate::variables::Function,
    p: u16,
    memo: &'a mut Memo,
    bad: bool,
}

impl Scan<'_> {
    fn scan(&mut self, node: &Value, done: &mut bool, dirty: &mut bool) {
        let param = self.p;
        match node.unspan() {
            Value::If(cond, then, other) => {
                self.scan(cond, done, dirty);
                let (mut then_done, mut then_dirty) = (*done, *dirty);
                self.scan(then, &mut then_done, &mut then_dirty);
                let (mut other_done, mut other_dirty) = (*done, *dirty);
                self.scan(other, &mut other_done, &mut other_dirty);
                *done = then_done && other_done;
                *dirty = then_dirty || other_dirty;
            }
            Value::Loop(bl) => {
                // Twice: a pass sees what the previous one left dirty; a loop may run no pass.
                let mut loop_dirty = *dirty;
                for _ in 0..2 {
                    let mut pass_done = *done;
                    for op in &bl.operators {
                        self.scan(op, &mut pass_done, &mut loop_dirty);
                    }
                }
                *dirty = loop_dirty;
            }
            Value::Var(var) if *var == param => {
                if !*done && *dirty {
                    self.bad = true;
                }
            }
            Value::Set(var, val) if *var == param => {
                self.scan(val, done, dirty);
                *done = true;
            }
            _ => {
                let handed = handoffs(node, self.data, self.d_nr, self.memo)
                    .iter()
                    .any(|(_, q, _)| *q == param);
                if !handed && !*done && self.writes_through_here(node) {
                    self.bad = true;
                }
                node.for_each_child(&mut |child| self.scan(child, done, dirty));
                if handed {
                    *done = true;
                } else if !*done && self.impure_here(node) {
                    *dirty = true;
                }
            }
        }
    }

    /// Does this node itself write through `p` other than whole: an operator that writes its
    /// first argument, handed `p`; `p` handed to a parameter its function writes (a body-less
    /// one: a `&` parameter); `p` handed to a function value.
    fn writes_through_here(&self, v: &Value) -> bool {
        let p = self.p;
        match v.unspan() {
            Value::Call(d, args) => {
                let def = self.data.def(*d);
                if def.is_operator() {
                    crate::parser::writes_its_first_argument(def.name())
                        && args.first().is_some_and(|a| mentions(a, p))
                } else {
                    args.iter()
                        .enumerate()
                        .any(|(j, a)| mentions(a, p) && self.writes_param(*d, j))
                }
            }
            Value::CallRef(_, args) => args.iter().any(|a| mentions(a, p)),
            _ => false,
        }
    }

    /// Does function `d` write what its parameter `j` carries?  A scalar carries no record; a
    /// body-less function writes a `&` parameter.
    fn writes_param(&self, d: u32, j: usize) -> bool {
        let def = self.data.def(d);
        let Some(at) = def.attributes().get(j) else {
            return true;
        };
        if scalar(&at.typedef) {
            return false;
        }
        if matches!(def.code, Value::Null) {
            matches!(at.typedef.base(), Type::RefVar(_))
        } else {
            crate::parser::callee_writes_param(d, self.data, j)
        }
    }

    /// Could this node itself write a record another name reaches (see [`impure`])?
    fn impure_here(&self, v: &Value) -> bool {
        let f = self.f;
        match v.unspan() {
            Value::CallRef(..) => true,
            Value::Set(x, _) => reaches_out(f, *x),
            Value::Call(d, args) => {
                let def = self.data.def(*d);
                if !def.is_operator() {
                    // A function changes a record only through a parameter that can carry one
                    // and that it writes.
                    return args.len() > def.attributes().len()
                        || (0..args.len()).any(|j| self.writes_param(*d, j));
                }
                crate::parser::writes_its_first_argument(def.name())
                    && args.first().is_some_and(|a| {
                        a.any_node(&mut |m| matches!(m, Value::Var(x) if reaches_out(f, *x)))
                    })
            }
            _ => false,
        }
    }
}

/// A type no record can be reached through: a scalar, a text, a plain enum.
fn scalar(tp: &Type) -> bool {
    matches!(
        tp.base(),
        Type::Null
            | Type::Void
            | Type::Never
            | Type::Integer(..)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Keys
            | Type::Enum(_, false, _)
    )
}

/// The plain heap parameters of `d_nr` handed to a whole writer, each with its plan.
fn plans(data: &Data, d_nr: u32, memo: &mut Memo) -> Vec<(u16, Result<usize, ()>)> {
    let def = data.def(d_nr);
    let mut params: Vec<u16> = Vec::new();
    def.code.walk(&mut |n| {
        for (_, q, _) in handoffs(n, data, d_nr, memo) {
            if !params.contains(&q) {
                params.push(q);
            }
        }
    });
    params
        .into_iter()
        .filter_map(|p| match plan(data, d_nr, p, memo) {
            Ok(Some(at)) => Some((p, Ok(at))),
            Ok(None) => None,
            Err(()) => Some((p, Err(()))),
        })
        .collect()
}

/// The argument index at which call `node` hands `p` on.
fn i_of(node: &Value, p: u16, data: &Data) -> usize {
    match node.unspan() {
        Value::Call(_, args) => args
            .iter()
            .position(|a| handed_var(a, data) == Some(p))
            .unwrap_or(usize::MAX),
        _ => usize::MAX,
    }
}

/// `@C188` — the hand-offs no copy answers as the rules do, refused at the call.
pub(super) fn handoff_refusals(data: &Data, d_nr: u32, memo: &mut Memo) -> Vec<ReshapeRefusal> {
    let mut out = Vec::new();
    if !enabled() {
        return out;
    }
    let def = data.def(d_nr);
    if !matches!(def.def_type, DefType::Function) || matches!(def.code, Value::Null) {
        return out;
    }
    let refused: Vec<u16> = plans(data, d_nr, memo)
        .into_iter()
        .filter_map(|(p, r)| r.is_err().then_some(p))
        .collect();
    if refused.is_empty() {
        return out;
    }
    let file = def.position.file.to_string();
    let mut reported: Vec<u16> = Vec::new();
    walk_lined(&def.code, def.position.line, &mut |node, line| {
        for (_, p, first) in handoffs(node, data, d_nr, memo) {
            if !refused.contains(&p) || (first && reported.contains(&p)) {
                continue;
            }
            let Value::Call(c, _) = node.unspan() else {
                continue;
            };
            let name = def.variables.name(p);
            let callee = data.def(*c).original_name();
            let message = if first {
                reported.push(p);
                format!(
                    "cannot hand `{name}` to `{callee}` here: `{name}` is not `&`, so from this \
                     call on it is this function's own copy, and a later use of it on a path \
                     that skips the call would read or write that copy instead of the caller's \
                     record. Declare `{name}` `&`, or hand `{callee}` a copy \
                     (`c = {name}; {callee}(c)`)"
                )
            } else if hands_on_to_value(data, *c, i_of(node, p, data), &mut Vec::new()) {
                format!(
                    "cannot hand `{name}` to `{callee}`, which hands it on to a function value \
                     that may write it whole: `{name}` is not `&`, so a whole write stays in \
                     this function while any other write through it reaches the caller, and \
                     which of the two the function value makes is not known here. Declare \
                     `{name}` `&` so the caller sees every write, or hand `{callee}` a copy \
                     (`c = {name}; {callee}(c)`)"
                )
            } else {
                format!(
                    "cannot hand `{name}` to `{callee}`, which writes it whole only on some \
                     paths or after other work on it: `{name}` is not `&`, so its whole write \
                     stays in this function while any other write through it reaches the \
                     caller. Declare `{name}` `&` so the caller sees every write, or hand \
                     `{callee}` a copy (`c = {name}; {callee}(c)`)"
                )
            };
            out.push(ReshapeRefusal {
                file: file.clone(),
                line,
                message,
            });
        }
    });
    out
}

/// `@C188` — give every plain heap parameter handed to a whole writer a copy of its own, in
/// the functions this check is fresh for.
pub(crate) fn rewrite_program(data: &mut Data, fresh: &[u32]) {
    if !enabled() {
        return;
    }
    let mut memo = Memo::default();
    for &d_nr in fresh {
        if matches!(data.def(d_nr).code, Value::Null) {
            continue;
        }
        let params: Vec<u16> = plans(data, d_nr, &mut memo)
            .into_iter()
            .filter_map(|(p, r)| r.is_ok().then_some(p))
            .collect();
        for p in params {
            // Planned again: an earlier parameter's copy moved the statements.
            if let Ok(Some(at)) = plan(data, d_nr, p, &mut memo) {
                copy_at(data, d_nr, p, at);
            }
        }
    }
}

/// Copy `p` into a local of its own before top-level statement `at`, and name that local in
/// every use from there on.  The local is bound there, as a local the author wrote there is:
/// a path that leaves before it has nothing of it to release.
fn copy_at(data: &mut Data, d_nr: u32, p: u16, at: usize) {
    let tp = data.def(d_nr).variables.tp(p).without_deps();
    if let Type::Vector(elm, _) = tp.base() {
        copy_vector_at(data, d_nr, p, at, &elm.clone());
        return;
    }
    // A keyed collection's type id is the one the callee's whole write names; a record's is
    // its definition's.
    let (kt, copy) = if crate::parser::vectors::is_keyed(&tp) {
        let Some(kt) = handed_keyed_tp(data, d_nr, p, at) else {
            return;
        };
        (kt, data.def_nr("OpReplaceKeyed"))
    } else {
        (
            i32::from(data.def(data.type_def_nr(&tp)).known_type()),
            data.def_nr("OpCopyRecord"),
        )
    };
    let (database, copy_record) = (data.def_nr("OpDatabase"), copy);
    let f = &mut data.definitions[d_nr as usize].variables;
    let name = format!("__hoc_{}", f.name(p));
    let h = f.add_temp_var(&name, &tp);
    let mut copy = vec![
        Value::Call(database, vec![Value::Var(h), Value::Int(kt)]),
        Value::Call(
            copy_record,
            vec![Value::Var(p), Value::Var(h), Value::Int(kt)],
        ),
    ];
    // A null `τ?` stays null: the callee may read it before, or instead of, writing it.
    if matches!(tp, Type::Optional(_)) {
        let present = Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(p)]);
        copy = vec![crate::data::v_if(present, Value::Insert(copy), Value::Null)];
    }
    let mut code = std::mem::replace(&mut data.definitions[d_nr as usize].code, Value::Null);
    if let Value::Block(bl) = code.unspan_mut() {
        for op in &mut bl.operators[at..] {
            op.renumber_frame_var(p, h);
        }
        for op in copy.into_iter().rev() {
            bl.operators.insert(at, op);
        }
        bl.operators.insert(at, v_set(h, Value::Null));
    }
    data.definitions[d_nr as usize].code = code;
}

/// The keyed type id of the whole write `p`'s first hand-off reaches: the hand-off in top-level
/// statement `at` of `d_nr`, followed to the callee's own `OpReplaceKeyed` into the parameter.
fn handed_keyed_tp(data: &Data, d_nr: u32, p: u16, at: usize) -> Option<i32> {
    let Value::Block(bl) = data.def(d_nr).code.unspan() else {
        return None;
    };
    let mut handed = None;
    bl.operators.get(at)?.walk(&mut |n| {
        if handed.is_none()
            && let Value::Call(c, args) = n.unspan()
            && let Some(j) = args.iter().position(|a| handed_var(a, data) == Some(p))
            && data
                .def(*c)
                .attributes()
                .get(j)
                .is_some_and(|at| record_link(&at.typedef))
        {
            handed = Some((*c, j));
        }
    });
    let (c, j) = handed?;
    written_keyed_tp(data, c, j, &mut Vec::new())
}

/// The type id of `callee`'s whole write of its parameter `i`, directly or through a hand-on.
fn written_keyed_tp(
    data: &Data,
    callee: u32,
    i: usize,
    seen: &mut Vec<(u32, usize)>,
) -> Option<i32> {
    if seen.contains(&(callee, i)) {
        return None;
    }
    seen.push((callee, i));
    let def = data.def(callee);
    let p = def.variables.var(def.attributes().get(i)?.var_name());
    let mut found = None;
    let mut hand_ons = Vec::new();
    def.code.walk(&mut |n| {
        if found.is_some() {
            return;
        }
        if whole_write_op(n, p, data).is_some()
            && let Value::Call(_, args) = n.unspan()
            && let Some(Value::Int(tp)) = args.get(2).map(Value::unspan)
        {
            found = Some(tp & 0x7FFF);
        } else if let Value::Call(c, args) = n.unspan()
            && let Some(j) = args.iter().position(|a| handed_var(a, data) == Some(p))
            && data
                .def(*c)
                .attributes()
                .get(j)
                .is_some_and(|at| record_link(&at.typedef))
        {
            hand_ons.push((*c, j));
        }
    });
    found.or_else(|| {
        hand_ons
            .into_iter()
            .find_map(|(c, j)| written_keyed_tp(data, c, j, seen))
    })
}

/// [`copy_at`] for a vector: a backing of the frame's own (`main_vector<E>`, minted by the parser
/// where it held the callee's whole write, `Parser::VECTOR_REPLACE`), the vector its field, and
/// `p`'s elements appended — the copy `c = p` makes (`@FR-B-Copy`).  The scope pass releases the
/// backing as any local's.
fn copy_vector_at(data: &mut Data, d_nr: u32, p: u16, at: usize, elm: &Type) {
    let wrapper = data.def_nr(&data.vector_wrapper_name(elm));
    let field = data.def_nr(&Type::Vector(Box::new(elm.clone()), Deps::none()).name(data));
    let content = data.type_def_nr(elm);
    if [wrapper, field, content].contains(&u32::MAX) {
        return;
    }
    let kt = |d: u32| i32::from(data.def(d).known_type());
    let (wrapper_kt, field_kt, elem_kt) = (kt(wrapper), kt(field), kt(content));
    let op = |name: &str| data.def_nr(name);
    let (database, get_field, set_int4, append) = (
        op("OpDatabase"),
        op("OpGetField"),
        op("OpSetInt4"),
        op("OpAppendVector"),
    );
    let f = &mut data.definitions[d_nr as usize].variables;
    let db = f.add_temp_var(
        &format!("__hoc_vdb_{}", f.name(p)),
        &Type::Reference(wrapper, Deps::none()),
    );
    let h = f.add_temp_var(
        &format!("__hoc_{}", f.name(p)),
        &Type::Vector(Box::new(elm.clone()), Deps::frame1(db)),
    );
    let copy = vec![
        v_set(db, Value::Null),
        Value::Call(database, vec![Value::Var(db), Value::Int(wrapper_kt)]),
        v_set(
            h,
            Value::Call(
                get_field,
                vec![Value::Var(db), Value::Int(0), Value::Int(field_kt)],
            ),
        ),
        Value::Call(set_int4, vec![Value::Var(db), Value::Int(0), Value::Int(0)]),
        Value::Call(
            append,
            vec![Value::Var(h), Value::Var(p), Value::Int(elem_kt)],
        ),
    ];
    let mut code = std::mem::replace(&mut data.definitions[d_nr as usize].code, Value::Null);
    if let Value::Block(bl) = code.unspan_mut() {
        for op in &mut bl.operators[at..] {
            op.renumber_frame_var(p, h);
        }
        for op in copy.into_iter().rev() {
            bl.operators.insert(at, op);
        }
    }
    data.definitions[d_nr as usize].code = code;
}
