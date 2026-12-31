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
use crate::variables::Function;

/// One call argument that may carry a closure record, recorded on pass 2.
pub(crate) struct ClosureArgument {
    callee: u32,
    arg: usize,
    at: Position,
}

/// P17-D6 — one value pass 2 handed on that may carry a closure record in a field or a
/// variant's payload: a `par` worker's argument, or a call's argument.  Judged once every
/// body is final ([`Parser::check_worker_carriers`]): refused when the value carries a closure
/// that writes its capture and reaches a worker.
pub(crate) struct CarrierArgument {
    /// The function the value is in.
    function: u32,
    /// The variables the value is (`sources`).
    value: Vec<u16>,
    sink: Sink,
    at: Position,
}

pub(crate) enum Sink {
    /// A `par` worker's argument: the worker's name and the parameter's.
    Worker(String, String),
    /// A call's argument: the callee and the argument's number.
    Call(u32, usize),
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

/// The tuples whose members a value reads: `t.i`, and each member of a written tuple.
fn member_sources(v: &Value, out: &mut Vec<u16>) {
    match v.unspan() {
        Value::TupleGet(t, _) => out.push(*t),
        Value::Tuple(members) => {
            for m in members {
                sources(m, out);
                member_sources(m, out);
            }
        }
        _ => {}
    }
}

/// Is a value of `tp` a function, or a tuple with one in it?
fn holds_fn(tp: &Type) -> bool {
    match tp.base() {
        Type::Function(..) => true,
        Type::Tuple(members) => members.iter().any(holds_fn),
        _ => false,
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

/// Is this `OpSetInt4` a capture's write: `OpSetInt4(record, pos, FnRefDnr(v))` into a
/// `__closure_*` record, which keeps the closure half beside the number?
fn into_record(args: &[Value], data: &Data, vars: &Function) -> bool {
    let [host, _, dnr] = args else { return false };
    let Value::Var(h) = host.unspan() else {
        return false;
    };
    matches!(dnr.unspan(), Value::FnRefDnr(_))
        && matches!(vars.tp(*h).base(), Type::Reference(r, _) if data.def(*r).label().starts_with("__closure_"))
}

/// The variable whose fn member an `OpSetInt4` writes into a STORED tuple, which keeps its
/// number alone: the write names the member, or the mirror local that reads it
/// (`tuple_fn_mirror`).
fn member_kept(args: &[Value], vars: &Function) -> Option<u16> {
    match args.get(2)?.unspan() {
        Value::Var(v) if matches!(vars.tp(*v).base(), Type::Function(..)) => Some(*v),
        Value::TupleGet(t, i) => match vars.tp(*t).base() {
            Type::Tuple(members) => members
                .get(usize::from(*i))
                .is_some_and(|m| matches!(m.base(), Type::Function(..)))
                .then_some(*t),
            _ => None,
        },
        _ => None,
    }
}

/// What a body does with its function values, as [`kept_here`] reads it.
#[derive(Default)]
struct Written {
    /// The variables whose function number is written to a slot alone.
    numbers: FxHashSet<u16>,
    /// `(to, x)` for each `to = x`.
    from: Vec<(u16, u16)>,
    /// `(callee, argument, x)` for each variable handed to a call.
    calls: Vec<(u32, usize, u16)>,
    /// The variables a `yield` hands over.
    yields: Vec<u16>,
}

impl Written {
    fn walk(&mut self, node: &Value, data: &Data, vars: &Function) {
        match node.unspan() {
            Value::FnRefDnr(v) => {
                self.numbers.insert(*v);
            }
            Value::Yield(y) if !crate::keys::yield_fn_refuse_off() => {
                sources(y, &mut self.yields);
            }
            Value::Call(d, args)
                if data.def(*d).name() == "OpSetInt4" && into_record(args, data, vars) =>
            {
                for a in &args[..2] {
                    self.walk(a, data, vars);
                }
                return;
            }
            Value::Set(to, val) => {
                let mut s = Vec::new();
                sources(val, &mut s);
                member_sources(val, &mut s);
                self.from.extend(s.into_iter().map(|x| (*to, x)));
            }
            Value::Call(d, args) => {
                if data.def(*d).name() == "OpSetInt4"
                    && let Some(v) = member_kept(args, vars)
                {
                    self.numbers.insert(v);
                }
                for (k, a) in args.iter().enumerate() {
                    if let Value::Var(x) = a.unspan() {
                        self.calls.push((*d, k, *x));
                    }
                }
            }
            _ => {}
        }
        node.unspan()
            .for_each_child(&mut |c| self.walk(c, data, vars));
    }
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
    let def_body = data.body(function);
    let vars = def_body.variables();
    let is_fn_param = |v: u16| vars.is_argument(v) && holds_fn(vars.tp(v));
    let mut found = Written::default();
    found.walk(&def_body.code, data, vars);
    let Written {
        numbers: written,
        from,
        calls,
        yields,
    } = found;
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
        for p in reach_back(&from, vec![x]) {
            if is_fn_param(p) {
                forwards.push((function, p, d, k));
            }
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

/// P17-D6 — the variables of `function` that carry a closure writing its capture, each with
/// the capture it writes: a place rooted at the variable received the lambda's number
/// (`OpSetInt4(x…, pos, FnRefDnr(t))`, `t` set to the lambda), or the variable was assigned
/// from one that carries it.  A struct literal, a variant literal and a field write all lower
/// to that write.  Anything else carries nothing here: a fn-typed value is judged where it
/// is passed (@C93's function-argument refusal, `check_closure_keeps`).
fn carriers_of(data: &Data, function: u32) -> FxHashMap<u16, String> {
    let def = data.def(function);
    let def_body = data.body(function);
    let mut lambda_of: FxHashMap<u16, i32> = FxHashMap::default();
    let mut writes: Vec<(u16, u16)> = Vec::new();
    let mut from: Vec<(u16, u16)> = Vec::new();
    def_body.code.walk(&mut |n| match n {
        Value::Set(t, v) => {
            if let Value::Int(d) = v.unspan() {
                lambda_of.insert(*t, *d);
            }
            let mut s = Vec::new();
            sources(v, &mut s);
            for x in s {
                from.push((*t, x));
            }
        }
        Value::Call(op, args) if data.def(*op).name() == "OpSetInt4" && args.len() == 3 => {
            if let Value::FnRefDnr(t) = args[2].unspan()
                && let Some(root) = args[0].base_var()
            {
                writes.push((root, *t));
            }
        }
        _ => {}
    });
    let mut carriers: FxHashMap<u16, String> = FxHashMap::default();
    for (root, t) in writes {
        let Some(d) = lambda_of.get(&t).and_then(|d| u32::try_from(*d).ok()) else {
            continue;
        };
        if (d as usize) >= data.definitions.len() || data.def(d).closure_record == u32::MAX {
            continue;
        }
        if let Some(name) = crate::scopes::closure_written_captures(data, d)
            .into_iter()
            .next()
        {
            carriers
                .entry(root)
                .or_insert_with(|| crate::variables::author_spelling(&name));
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for &(to, x) in &from {
            if !carriers.contains_key(&to)
                && let Some(name) = carriers.get(&x).cloned()
            {
                carriers.insert(to, name);
                changed = true;
            }
        }
    }
    carriers
}

/// P17-D6 — the parameters of `function` it hands to a `par` worker as an argument, by
/// number, directly or through a local assigned from the parameter.  `forwards` collects each
/// parameter passed on as another call's argument, for the caller's fixpoint.  A worker's
/// arguments follow the worker's number in the stdlib's `parallel_*` call.
fn worker_params_here(
    data: &Data,
    function: u32,
    forwards: &mut Vec<(u32, u16, u32, usize)>,
) -> FxHashSet<u16> {
    let def = data.def(function);
    let def_body = data.body(function);
    let vars = def_body.variables();
    let mut from: Vec<(u16, u16)> = Vec::new();
    let mut extras: Vec<u16> = Vec::new();
    let mut calls: Vec<(u32, usize, u16)> = Vec::new();
    def_body.code.walk(&mut |n| match n {
        Value::Set(t, v) => {
            let mut s = Vec::new();
            sources(v, &mut s);
            for x in s {
                from.push((*t, x));
            }
        }
        Value::Call(d, args) => {
            let callee = data.def(*d);
            if callee.name().starts_with("n_parallel_") && callee.is_stdlib() {
                for a in args.iter().skip(5) {
                    sources(a, &mut extras);
                }
            } else if callee.is_loft_defined() {
                for (k, a) in args.iter().enumerate() {
                    let mut s = Vec::new();
                    sources(a, &mut s);
                    for x in s {
                        calls.push((*d, k, x));
                    }
                }
            }
        }
        _ => {}
    });
    for (d, k, x) in calls {
        for p in reach_back(&from, vec![x]) {
            if vars.is_argument(p) {
                forwards.push((function, p, d, k));
            }
        }
    }
    reach_back(&from, extras)
        .into_iter()
        .filter(|&v| vars.is_argument(v))
        .collect()
}

impl Parser {
    /// P17-D6 — record a value handed on that may carry a closure record in a field: a `par`
    /// worker's argument (`worker`, `param`), for [`Self::check_worker_carriers`].
    pub(crate) fn record_worker_carrier(&mut self, worker: &str, param: &str, val: &Value) {
        if self.first_pass {
            return;
        }
        let mut value = Vec::new();
        sources(val, &mut value);
        if !value.is_empty() {
            self.carrier_arguments.push(CarrierArgument {
                function: self.context,
                value,
                sink: Sink::Worker(worker.to_string(), param.to_string()),
                at: *self.lexer.pos(),
            });
        }
    }

    /// P17-D6 — refuse each recorded value that carries a closure writing its capture into a
    /// `par` worker: at the `par` site, or at a call whose callee hands that parameter to a
    /// worker, itself or through a further call (a fixpoint over the forwards).  A worker
    /// takes no link (@C93), and a written capture is one (P17-R1).
    pub(crate) fn check_worker_carriers(&mut self) {
        let records = std::mem::take(&mut self.carrier_arguments);
        if records.is_empty() {
            return;
        }
        let mut runs: FxHashMap<u32, FxHashSet<u16>> = FxHashMap::default();
        let mut forwards = Vec::new();
        let mut asked: FxHashSet<u32> = FxHashSet::default();
        let mut queue: Vec<u32> = records
            .iter()
            .filter_map(|r| match r.sink {
                Sink::Call(callee, _) => Some(callee),
                Sink::Worker(..) => None,
            })
            .collect();
        while let Some(f) = queue.pop() {
            if !asked.insert(f) || (f as usize) >= self.data.definitions.len() {
                continue;
            }
            let start = forwards.len();
            let here = worker_params_here(&self.data, f, &mut forwards);
            runs.insert(f, here);
            for &(_, _, d, _) in &forwards[start..] {
                queue.push(d);
            }
        }
        let mut changed = true;
        while changed {
            changed = false;
            for &(caller, param, callee, arg) in &forwards {
                let callee_runs = runs
                    .get(&callee)
                    .is_some_and(|k| u16::try_from(arg).is_ok_and(|a| k.contains(&a)));
                if callee_runs && runs.entry(caller).or_default().insert(param) {
                    changed = true;
                }
            }
        }
        let mut carriers: FxHashMap<u32, FxHashMap<u16, String>> = FxHashMap::default();
        for r in records {
            if (r.function as usize) >= self.data.definitions.len() {
                continue;
            }
            let held = carriers
                .entry(r.function)
                .or_insert_with(|| carriers_of(&self.data, r.function));
            let Some(name) = r.value.iter().find_map(|v| held.get(v)).cloned() else {
                continue;
            };
            match r.sink {
                Sink::Worker(worker, param) => diagnostic_at!(
                    self.lexer,
                    &r.at,
                    Level::Error,
                    "par worker '{worker}': '{param}' holds a closure that writes captured \
                     `{name}` — a par worker's captured state is READ-ONLY: a write to shared \
                     parent state is a data race, which loft disallows; give it a closure that \
                     only reads, or make the write outside the parallel loop"
                ),
                Sink::Call(callee, arg) => {
                    let Ok(a) = u16::try_from(arg) else { continue };
                    if !runs.get(&callee).is_some_and(|k| k.contains(&a)) {
                        continue;
                    }
                    let def = self.data.def(callee);
                    let def_body = self.data.body(callee);
                    let callee_name = def.name().trim_start_matches("n_").to_string();
                    let param = def_body.variables().name(a).to_string();
                    diagnostic_at!(
                        self.lexer,
                        &r.at,
                        Level::Error,
                        "a closure that writes captured `{name}` cannot be passed to \
                         '{callee_name}' as '{param}': '{callee_name}' runs it in a par \
                         worker, whose captured state is READ-ONLY — pass a closure that only \
                         reads, or make the write outside the parallel loop"
                    );
                }
            }
        }
    }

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
            // P17-D6 — a record or variant argument may carry a closure in a field.
            if self.data.def(callee).attributes().get(k).is_some_and(|at| {
                at.typedef.heap_def_nr().is_some()
                    && !matches!(at.typedef.base(), Type::Function(..))
            }) {
                let mut value = Vec::new();
                sources(a, &mut value);
                if !value.is_empty() {
                    let at = arg_pos.get(k).copied().unwrap_or_else(|| *self.lexer.pos());
                    self.carrier_arguments.push(CarrierArgument {
                        function: self.context,
                        value,
                        sink: Sink::Call(callee, k),
                        at,
                    });
                }
            }
            if self.fn_ref_source_captures(a) || self.tuple_captures(a) {
                let at = arg_pos.get(k).copied().unwrap_or_else(|| *self.lexer.pos());
                self.closure_arguments
                    .push(ClosureArgument { callee, arg: k, at });
            }
        }
    }

    /// Refuse every recorded closure argument whose callee keeps that parameter: in its own
    /// body, or by passing it on to a callee that keeps it (a fixpoint over the forwards).
    pub(crate) fn check_closure_keeps(&mut self) {
        self.check_worker_carriers();
        self.check_given_answers();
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
            let callee = crate::data::Data::form_of_key(&def.original_name()).to_string();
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
                 it in a collection, a struct field or a stored tuple, which holds a plain \
                 function — pass a function that captures nothing and reads its state from a \
                 struct field, or build the closure where it is stored"
            );
        }
    }
}
