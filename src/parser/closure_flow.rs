// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-L-Escape` — a capturing closure passed to a parameter its callee KEEPS (loft#2492).
//!
//! A place that keeps a function value beyond a call — a collection element (@C116) or a
//! struct's fn-ref field (one capture shape per field, `formal/closures.md`) — holds a plain
//! function: its function number, never a closure record.  Where the source is a closure the
//! writing function can see, the parser refuses it on the spot.  A fn-typed PARAMETER is not
//! such a source: nothing in its own function says whether the caller's value captures, so the
//! write stored the number and dropped the closure, and a call through the stored value then
//! read a released or absent record (a corrupt reference on the interpreter, a capture reading
//! nothing on the C backend).
//!
//! The caller is the one that knows what it passes, so the refusal is at the argument.  Each
//! call whose argument may carry a closure (`fn_ref_source_captures`) is recorded on pass 2,
//! and judged once every body is final: refused when the callee keeps that parameter.

use crate::data::{Data, Type, Value};
use crate::diagnostics::{Level, diagnostic_format};
use crate::fxhash::{FxHashMap, FxHashSet};
use crate::lexer::Position;
use crate::parser::Parser;

/// One call argument that may carry a closure record, recorded on pass 2.
pub(crate) struct ClosureArgument {
    callee: u32,
    arg: usize,
    at: Position,
}

/// The variable a value is: itself, or the one an `if` arm or a block yields.
fn sources(v: &Value, out: &mut Vec<u16>) {
    match v.unspan() {
        Value::Var(x) => out.push(*x),
        Value::If(_, t, e) => {
            sources(t, out);
            sources(e, out);
        }
        Value::Block(bl) => {
            if let Some(last) = bl.operators.last() {
                sources(last, out);
            }
        }
        _ => {}
    }
}

/// `start` and every variable it was assigned from (`from`: `(to, x)` per `to = x`), followed
/// back through the assignments.
fn reach_back(from: &[(u16, u16)], mut start: Vec<u16>) -> FxHashSet<u16> {
    let mut seen: FxHashSet<u16> = start.iter().copied().collect();
    while let Some(v) = start.pop() {
        for &(to, x) in from {
            if to == v && seen.insert(x) {
                start.push(x);
            }
        }
    }
    seen
}

/// The fn-typed parameters of `function` that its body KEEPS beyond the call, by number:
/// written to a fn-ref slot as a function number alone (`FnRefDnr`, which is only built to
/// write one), directly or through a local assigned from the parameter.  A write into a
/// closure RECORD is not one: that is a lambda capturing the parameter, and the record keeps
/// the closure half in the `<name>__clos` slot beside it (`@FR-L-Fn`, loft#1869).  `forwards` collects
/// each fn-typed parameter passed on as another call's argument, for the caller's fixpoint.
/// A parameter a generator YIELDS is kept too (`@FR-G-Own`, loft#2909): the consumer owns what
/// an advance produces and releases its closure record while the caller still holds it; those
/// are also added to `yielded`, which only picks the message.
fn kept_here(
    data: &Data,
    function: u32,
    forwards: &mut Vec<(u32, u16, u32, usize)>,
    yielded: &mut FxHashSet<u16>,
) -> FxHashSet<u16> {
    let def = data.def(function);
    let vars = def.variables();
    let is_fn_param =
        |v: u16| vars.is_argument(v) && matches!(vars.tp(v).base(), Type::Function(..));
    let mut written: FxHashSet<u16> = FxHashSet::default();
    let mut from: Vec<(u16, u16)> = Vec::new();
    // A capture's write: `OpSetInt4(record, pos, FnRefDnr(v))` into a `__closure_*` record.
    let into_record = |args: &[Value]| -> bool {
        let [host, _, dnr] = args else { return false };
        let Value::Var(h) = host.unspan() else {
            return false;
        };
        let host_type = vars.tp(*h).base();
        matches!(dnr.unspan(), Value::FnRefDnr(_))
            && matches!(host_type, Type::Reference(r, _) if data.def(*r).label().starts_with("__closure_"))
    };
    fn walk(
        node: &Value,
        data: &Data,
        into_record: &dyn Fn(&[Value]) -> bool,
        written: &mut FxHashSet<u16>,
        from: &mut Vec<(u16, u16)>,
        calls: &mut Vec<(u32, usize, u16)>,
        yields: &mut Vec<u16>,
    ) {
        match node.unspan() {
            Value::FnRefDnr(v) => {
                written.insert(*v);
            }
            Value::Yield(y) if !crate::keys::yield_fn_refuse_off() => sources(y, yields),
            Value::Call(d, args) if data.def(*d).name() == "OpSetInt4" && into_record(args) => {
                for a in &args[..2] {
                    walk(a, data, into_record, written, from, calls, yields);
                }
                return;
            }
            Value::Set(to, val) => {
                let mut s = Vec::new();
                sources(val, &mut s);
                for x in s {
                    from.push((*to, x));
                }
            }
            Value::Call(d, args) => {
                for (k, a) in args.iter().enumerate() {
                    if let Value::Var(x) = a.unspan() {
                        calls.push((*d, k, *x));
                    }
                }
            }
            _ => {}
        }
        node.unspan()
            .for_each_child(&mut |c| walk(c, data, into_record, written, from, calls, yields));
    }
    let mut calls = Vec::new();
    let mut yields = Vec::new();
    walk(
        &def.code,
        data,
        &into_record,
        &mut written,
        &mut from,
        &mut calls,
        &mut yields,
    );
    // A local written as a number, or yielded, reaches back to every variable it was assigned
    // from.
    let mut seen = reach_back(&from, written.iter().copied().collect());
    for v in reach_back(&from, yields) {
        if is_fn_param(v) {
            yielded.insert(v);
            seen.insert(v);
        }
    }
    for (d, k, x) in calls {
        if is_fn_param(x) {
            forwards.push((function, x, d, k));
        }
    }
    seen.into_iter().filter(|&v| is_fn_param(v)).collect()
}

/// Which parameters each of `roots` keeps, by itself or handed on to a callee that keeps it
/// (a fixpoint over the forwards), and which of them it yields.  A function placed from its
/// header (@PLN249) answers as its body did.
pub(crate) fn closure_keeps(
    data: &Data,
    mut queue: Vec<u32>,
) -> (
    FxHashMap<u32, FxHashSet<u16>>,
    FxHashMap<u32, FxHashSet<u16>>,
) {
    let mut kept: FxHashMap<u32, FxHashSet<u16>> = FxHashMap::default();
    let mut yielded: FxHashMap<u32, FxHashSet<u16>> = FxHashMap::default();
    let mut forwards = Vec::new();
    let mut asked: FxHashSet<u32> = FxHashSet::default();
    while let Some(f) = queue.pop() {
        if !asked.insert(f) || (f as usize) >= data.definitions.len() {
            continue;
        }
        if let Some(fact) = crate::scopes::placed_fact(data, f, crate::scopes::FACT_KEEPS_CLOSURE) {
            let (mut k, mut y) = (FxHashSet::default(), FxHashSet::default());
            for t in fact.unwrap_or("").split(' ') {
                if let Some(p) = t.strip_prefix('k').and_then(|p| p.parse().ok()) {
                    k.insert(p);
                } else if let Some(p) = t.strip_prefix('y').and_then(|p| p.parse().ok()) {
                    y.insert(p);
                }
            }
            kept.insert(f, k);
            yielded.insert(f, y);
            continue;
        }
        let start = forwards.len();
        let here = kept_here(data, f, &mut forwards, yielded.entry(f).or_default());
        kept.insert(f, here);
        for &(_, _, d, _) in &forwards[start..] {
            queue.push(d);
        }
    }
    // A parameter handed on to a callee's kept parameter is kept too.
    let mut changed = true;
    while changed {
        changed = false;
        for &(caller, param, callee, arg) in &forwards {
            let callee_keeps = kept
                .get(&callee)
                .is_some_and(|k| u16::try_from(arg).is_ok_and(|a| k.contains(&a)));
            if callee_keeps && kept.entry(caller).or_default().insert(param) {
                changed = true;
            }
        }
    }
    (kept, yielded)
}

/// [`closure_keeps`] of one function as a header carries it: `k<p>` for a kept parameter,
/// `y<p>` for a yielded one.
pub(crate) fn closure_keeps_fact(data: &Data, d: u32) -> Option<String> {
    let (kept, yielded) = closure_keeps(data, vec![d]);
    let mut ks: Vec<u16> = kept
        .get(&d)
        .map(|k| k.iter().copied().collect())
        .unwrap_or_default();
    let mut ys: Vec<u16> = yielded
        .get(&d)
        .map(|y| y.iter().copied().collect())
        .unwrap_or_default();
    ks.sort_unstable();
    ys.sort_unstable();
    let t: Vec<String> = ks
        .iter()
        .map(|p| format!("k{p}"))
        .chain(ys.iter().map(|p| format!("y{p}")))
        .collect();
    (!t.is_empty()).then(|| t.join(" "))
}

impl Parser {
    /// Record each argument of the call to `callee` (`actual`, defaults filled) that may carry a
    /// closure record, for [`Self::check_closure_keeps`].
    pub(crate) fn record_closure_arguments(
        &mut self,
        callee: u32,
        actual: &[Value],
        arg_pos: &[Position],
    ) {
        if self.first_pass || (callee as usize) >= self.data.definitions.len() {
            return;
        }
        for (k, a) in actual.iter().enumerate() {
            if self.fn_ref_source_captures(a) {
                let at = arg_pos.get(k).copied().unwrap_or_else(|| *self.lexer.pos());
                self.closure_arguments
                    .push(ClosureArgument { callee, arg: k, at });
            }
        }
    }

    /// Refuse every recorded closure argument whose callee keeps that parameter: in its own
    /// body, or by passing it on to a callee that keeps it (a fixpoint over the forwards).
    pub(crate) fn check_closure_keeps(&mut self) {
        let checks = std::mem::take(&mut self.closure_arguments);
        if checks.is_empty() {
            return;
        }
        let (kept, yielded) = closure_keeps(&self.data, checks.iter().map(|c| c.callee).collect());
        for c in checks {
            let Ok(arg) = u16::try_from(c.arg) else {
                continue;
            };
            if !kept.get(&c.callee).is_some_and(|k| k.contains(&arg)) {
                continue;
            }
            let def = self.data.def(c.callee);
            let callee = def.name().trim_start_matches("n_").to_string();
            let param = def
                .attributes()
                .get(usize::from(arg))
                .map_or_else(String::new, |a| a.name.clone());
            if yielded.get(&c.callee).is_some_and(|y| y.contains(&arg)) {
                diagnostic_at!(
                    self.lexer,
                    &c.at,
                    Level::Error,
                    "a capturing closure cannot be passed to '{callee}' as '{param}': '{callee}' \
                     yields it, and the consumer then owns the closure this caller still holds — \
                     pass a function that captures nothing, or let '{callee}' yield the lambda \
                     written in place"
                );
                continue;
            }
            diagnostic_at!(
                self.lexer,
                &c.at,
                Level::Error,
                "a capturing closure cannot be passed to '{callee}' as '{param}': '{callee}' keeps \
                 it in a collection or a struct field, which holds a plain function — pass a \
                 function that captures nothing and reads its state from a struct field, or \
                 build the closure where it is stored"
            );
        }
    }
}
