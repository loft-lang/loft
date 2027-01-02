// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-C-ParInput` — a `par` body writes nothing its workers read: the source and each context
//! argument, by any name of the place.
//!
//! Every worker runs before the body (`@FR-C-Par`), so such a write would reach none of them,
//! where the sequential loop it equals gives each round's worker the value the round before
//! wrote.  Refused, never run with the two readings apart.
//!
//! What a closure writes stands in the closure's own body, and is known once every body is final:
//! each loop is kept until then.  In a closure the values of the function around it are fields of
//! the closure's record; a [`Frame`] gives each of them a variable number of its own, so one walk
//! answers for a loop in a function and for one in a closure.

use crate::data::{Data, Type, Value};
use crate::diagnostics::{Level, diagnostic_format};
use crate::fxhash::FxHashSet;
use crate::parser::Parser;
use crate::parser::match_arms::values_assigned;
use crate::variables::Function;

/// The body of one `par` loop with what its workers read, recorded on pass 2.
pub(crate) struct ParBodyCheck {
    pub(crate) def_nr: u32,
    pub(crate) body: Value,
    pub(crate) source: Value,
    pub(crate) extras: Vec<Value>,
    /// The variable that stands for the element of the round.
    pub(crate) element: u16,
    pub(crate) at: crate::lexer::Position,
}

/// A function's code with every capture read as a variable: the one at `captures[i]` of the
/// closure's record is number `vars.count() + i`.
pub(crate) struct Frame<'a> {
    pub(crate) def_nr: u32,
    pub(crate) vars: &'a Function,
    pub(crate) closure: Option<u16>,
    pub(crate) captures: Vec<i32>,
    pub(crate) code: Value,
}

/// The closures a piece of code runs or hands on: the function values it names, and the function
/// fields it reads (the record and the field's offset).
#[derive(Default)]
struct Run {
    names: Vec<u16>,
    fields: Vec<(Value, i32)>,
}

/// What the closures of a [`Run`] write, and whether one of them is not known: a parameter, or the
/// answer of a call.
#[derive(Default)]
struct Ran {
    written: FxHashSet<u16>,
    unknown: bool,
}

/// The functions a function value may be, and whether it may be one that nothing here names: a
/// parameter, an element of a list, the answer of a call.
#[derive(Clone, Default)]
pub(crate) struct Functions {
    pub(crate) known: Vec<u32>,
    pub(crate) unknown: bool,
}

impl Functions {
    fn one(d_nr: i32) -> Functions {
        u32::try_from(d_nr).map_or_else(
            |_| Functions::default(),
            |d| Functions {
                known: vec![d],
                unknown: false,
            },
        )
    }

    fn not_known() -> Functions {
        Functions {
            known: Vec::new(),
            unknown: true,
        }
    }

    pub(crate) fn join(mut self, other: Functions) -> Functions {
        for d in other.known {
            if !self.known.contains(&d) {
                self.known.push(d);
            }
        }
        self.unknown |= other.unknown;
        self
    }
}

impl Run {
    fn collect(&mut self, code: &Value, vars: &Function, data: &Data) {
        code.walk(&mut |n| match n {
            Value::CallRef(f, _) | Value::FnRefDnr(f) => self.name(*f),
            Value::Var(v) if is_function(vars, *v) => self.name(*v),
            Value::Call(get, args) if data.def(*get).name() == "OpGetInt4" => {
                self.number(args);
            }
            _ => {}
        });
    }

    /// The function number read out of a field: `OpGetInt4(place, offset)`.
    fn number(&mut self, args: &[Value]) {
        if let [place, off] = args
            && let Value::Int(off) = off.unspan()
        {
            let field = (place.unspan().clone(), *off);
            if !self.fields.contains(&field) {
                self.fields.push(field);
            }
        }
    }

    fn name(&mut self, v: u16) {
        if !self.names.contains(&v) {
            self.names.push(v);
        }
    }
}

fn is_function(vars: &Function, v: u16) -> bool {
    v < vars.count() && matches!(vars.tp(v).base(), Type::Function(..))
}

/// Does `given`, bound to a function value, say which function it is?  One that does not is the
/// answer of a call or an element of a list.
fn names_a_function(given: &Value, vars: &Function) -> bool {
    given.any_node(&mut |n| match n {
        Value::Null | Value::FnRef(..) | Value::FnRefDnr(_) | Value::Int(_) => true,
        Value::Var(v) => is_function(vars, *v),
        Value::Block(b) => b.name == "fn_ref_field_read",
        _ => false,
    })
}

/// The function value `n` writes the number of into the field at `off` of `place`, or `None`
/// where it is no such write.
fn function_put<'v>(n: &'v Value, place: &Value, off: i32, data: &Data) -> Option<&'v Value> {
    let Value::Call(set, args) = n else {
        return None;
    };
    let [p, o, v] = args.as_slice() else {
        return None;
    };
    (data.def(*set).name() == "OpSetInt4"
        && p.unspan() == place
        && matches!(o.unspan(), Value::Int(o) if *o == off)
        && matches!(v.unspan(), Value::FnRefDnr(_)))
    .then_some(v)
}

impl<'a> Frame<'a> {
    pub(crate) fn of(data: &'a Data, def_nr: u32) -> Frame<'a> {
        let def_body = data.body(def_nr);
        let vars = def_body.variables();
        let mut frame = Frame {
            def_nr,
            vars,
            closure: (0..vars.count()).find(|v| vars.label(*v) == "__closure"),
            captures: Vec::new(),
            code: Value::Null,
        };
        frame.code = frame.with_captures_named(def_body.code(), data);
        frame
    }

    pub(crate) fn with_captures_named(&mut self, code: &Value, data: &Data) -> Value {
        let mut out = code.clone();
        let Some(closure) = self.closure else {
            return out;
        };
        let (captures, count) = (&mut self.captures, self.vars.count());
        out.map_nodes(&mut |n| {
            let Value::Call(op, args) = n else {
                return;
            };
            let [record, slot, rest @ ..] = args.as_mut_slice() else {
                return;
            };
            if !matches!(record.unspan(), Value::Var(v) if *v == closure) {
                return;
            }
            let (Value::Int(off), name) = (slot.unspan(), data.def(*op).name()) else {
                return;
            };
            let set = name == "OpSetDbRef" && rest.len() == 1;
            if !set && name != "OpGetDbRef" {
                return;
            }
            let at = captures.iter().position(|c| c == off).unwrap_or_else(|| {
                captures.push(*off);
                captures.len() - 1
            });
            let named = count + at as u16;
            *n = if set {
                Value::Set(
                    named,
                    Box::new(std::mem::replace(&mut rest[0], Value::Null)),
                )
            } else {
                Value::Var(named)
            };
        });
        out
    }

    /// A piece of this function's own code, its captures read as the variables of this frame.
    pub(crate) fn renamed(&self, code: &Value, data: &Data) -> Value {
        let mut frame = Frame {
            def_nr: self.def_nr,
            vars: self.vars,
            closure: self.closure,
            captures: self.captures.clone(),
            code: Value::Null,
        };
        frame.with_captures_named(code, data)
    }

    fn names_a_capture(&self, place: &Value) -> bool {
        place.any_node(&mut |n| matches!(n, Value::Var(v) if *v >= self.vars.count()))
    }

    /// `place` by the names it has in the function that filled the closure's record with `fills`.
    fn place_around(&self, place: &Value, fills: &[(i32, Value)]) -> Value {
        let count = self.vars.count();
        let mut there = place.clone();
        there.map_nodes(&mut |n| {
            if let Value::Var(v) = n
                && *v >= count
                && let Some((_, v)) = fills
                    .iter()
                    .find(|(at, _)| *at == self.captures[usize::from(*v - count)])
            {
                *n = v.unspan().clone();
            }
        });
        there
    }

    fn capture(&self, off: i32) -> Option<u16> {
        let at = self.captures.iter().position(|c| *c == off)?;
        Some(self.vars.count() + at as u16)
    }

    /// Is `Set(v, rhs)` a write through the link `v`, not a bind of it?
    fn writes_through_link(&self, v: u16, rhs: &Value, data: &Data) -> bool {
        v < self.vars.count()
            && matches!(self.vars.tp(v).base(), Type::RefVar(_))
            && !crate::scopes::link_set_repoints(data, self.vars, v, rhs)
    }

    /// The places the variable `v` was made a name of, in `body` or else in the whole function:
    /// none for a plain bind, which copies.
    fn named_by(&self, v: u16, body: &Value, data: &Data) -> Vec<u16> {
        if v >= self.vars.count() {
            return Vec::new();
        }
        let binds = |code| {
            let mut given = values_assigned(code, v);
            given.retain(|rhs| !self.writes_through_link(v, rhs, data));
            given
        };
        let mut given = binds(body);
        if given.is_empty() {
            given = binds(&self.code);
        }
        given
            .into_iter()
            .filter(|rhs| !crate::scopes::plain_bind(self.vars, v, rhs))
            .flat_map(|rhs| crate::use_analysis::arg_roots(data, rhs))
            .collect()
    }

    /// `names` with every place one of them was made a name of.
    pub(crate) fn with_places(
        &self,
        names: impl IntoIterator<Item = u16>,
        data: &Data,
    ) -> FxHashSet<u16> {
        let mut out = FxHashSet::default();
        let mut todo: Vec<u16> = names.into_iter().collect();
        while let Some(v) = todo.pop() {
            if out.insert(v) {
                todo.extend(self.named_by(v, &self.code, data));
            }
        }
        out
    }

    /// The names of the places the workers read in `code`, each with the one the author wrote
    /// there: a link stands for what it names, the walk's own view (`_vector_N`) for the source,
    /// and a `&` parameter for every other one the caller may have handed the same variable.
    fn read_by(&self, code: &Value, data: &Data) -> Vec<(u16, u16)> {
        let mut seen = FxHashSet::default();
        super::closures::collect_vars_in(code, &mut seen);
        let mut todo: Vec<(u16, Option<u16>)> = seen.iter().map(|v| (*v, None)).collect();
        todo.sort_unstable();
        let mut names = Vec::new();
        let mut at = 0;
        while let Some(&(v, mut shown)) = todo.get(at) {
            at += 1;
            let mut places = self.named_by(v, &self.code, data);
            if v >= self.vars.count() {
                shown = shown.or(Some(v));
            } else {
                if self.vars.label(v).starts_with("_vector_") {
                    places.extend(self.vars.tp(v).depend());
                }
                if !self.vars.is_compiler_generated(v) {
                    shown = shown.or(Some(v));
                }
                if self.vars.is_argument(v) {
                    places.extend(self.vars.same_place_names(v));
                }
            }
            if let Some(shown) = shown {
                names.push((v, shown));
            }
            for p in places {
                if seen.insert(p) {
                    todo.push((p, shown));
                }
            }
        }
        names
    }

    /// The places the call `n` writes, its own arguments only.
    fn written_by_call(&self, n: &Value, data: &Data) -> Vec<u16> {
        let roots = |a: Option<&Value>| {
            a.map_or_else(Vec::new, |a| crate::use_analysis::arg_roots(data, a))
        };
        let linked = |tp: Option<&Type>| tp.is_some_and(|t| matches!(t.base(), Type::RefVar(_)));
        match n.unspan() {
            Value::Call(op, args) if data.def(*op).name().starts_with("Op") => {
                let name = data.def(*op).name();
                let mut out = Vec::new();
                if super::op_writes_first_arg(name) || super::writes_its_first_argument(name) {
                    out = roots(args.first());
                }
                if super::op_writes_second_arg(name) || name == "OpMoveField" {
                    out.extend(roots(args.get(1)));
                }
                out
            }
            Value::Call(callee, args) => {
                let attrs = data.def(*callee).attributes();
                let params = if data.is_native_callee(*callee) {
                    FxHashSet::default()
                } else {
                    crate::use_analysis::params_written_through(data, *callee)
                        .into_iter()
                        .collect()
                };
                let mut out: Vec<u16> = (0..args.len())
                    .filter(|&i| {
                        params.contains(&(i as u16)) || linked(attrs.get(i).map(|a| &a.typedef))
                    })
                    .flat_map(|i| roots(args.get(i)))
                    .collect();
                out.extend(self.written_by_given(n, &[], data, &mut Vec::new()));
                out
            }
            Value::CallRef(f, args) => {
                let params: &[Type] =
                    match (*f < self.vars.count()).then(|| self.vars.tp(*f).base()) {
                        Some(Type::Function(params, ..)) => params,
                        _ => &[],
                    };
                let mut out: Vec<u16> = (0..args.len())
                    .filter(|&i| linked(params.get(i)))
                    .flat_map(|i| roots(args.get(i)))
                    .collect();
                out.extend(self.written_by_given(n, &[], data, &mut Vec::new()));
                out
            }
            _ => Vec::new(),
        }
    }

    /// The places the call `n` writes through a function value: one it calls (`add(bag)`), or one
    /// it gives the function it calls (`apply(add, bag)`).  `given` holds what this function's own
    /// parameters are given, and `visiting` the functions being asked, so a circle of calls ends.
    fn written_by_given(
        &self,
        n: &Value,
        given: &[(u16, Functions)],
        data: &Data,
        visiting: &mut Vec<u32>,
    ) -> Vec<u16> {
        let (params, args) = match n.unspan() {
            Value::CallRef(f, args) => {
                let mut params = FxHashSet::default();
                for d in self.named_functions(*f, given, data, &mut Vec::new()).known {
                    params.extend(written_params_given(d, &[], data, visiting));
                }
                (params, args)
            }
            Value::Call(callee, args) if !data.def(*callee).name().starts_with("Op") => {
                let takes: Vec<(u16, Functions)> = data
                    .def(*callee)
                    .attributes()
                    .iter()
                    .zip(args)
                    .enumerate()
                    .filter(|(_, (a, _))| matches!(a.typedef.base(), Type::Function(..)))
                    .map(|(i, (_, v))| (i as u16, self.functions(v, given, data, &mut Vec::new())))
                    .collect();
                if takes.iter().all(|(_, f)| f.known.is_empty()) {
                    return Vec::new();
                }
                (written_params_given(*callee, &takes, data, visiting), args)
            }
            _ => return Vec::new(),
        };
        (0..args.len())
            .filter(|&i| params.contains(&(i as u16)))
            .flat_map(|i| crate::use_analysis::arg_roots(data, &args[i]))
            .collect()
    }

    /// The functions the value `of` may be.
    pub(crate) fn functions(
        &self,
        of: &Value,
        given: &[(u16, Functions)],
        data: &Data,
        seen: &mut Vec<(u32, u16)>,
    ) -> Functions {
        match of.unspan() {
            Value::Null => Functions::default(),
            // One that captures nothing is its number.
            Value::Int(d) | Value::FnRef(d, _, _) => Functions::one(*d),
            Value::Var(f) | Value::FnRefDnr(f) => self.named_functions(*f, given, data, seen),
            Value::If(_, t, e) => self
                .functions(t, given, data, seen)
                .join(self.functions(e, given, data, seen)),
            Value::Insert(ops) => ops.last().map_or_else(Functions::not_known, |last| {
                self.functions(last, given, data, seen)
            }),
            Value::Block(b) => {
                if let Some((d, _)) = crate::use_analysis::closure_build(of, data) {
                    return Functions::one(d as i32);
                }
                if b.name == "fn_ref_field_read" {
                    let mut run = Run::default();
                    run.collect(of, self.vars, data);
                    return run
                        .fields
                        .first()
                        .map_or_else(Functions::not_known, |(place, off)| {
                            self.field_functions(place, *off, data, seen)
                        });
                }
                b.operators
                    .last()
                    .map_or_else(Functions::not_known, |last| {
                        self.functions(last, given, data, seen)
                    })
            }
            Value::Call(get, args) if data.def(*get).name() == "OpGetInt4" => {
                let mut run = Run::default();
                run.number(args);
                run.fields
                    .first()
                    .map_or_else(Functions::not_known, |(place, off)| {
                        self.field_functions(place, *off, data, seen)
                    })
            }
            _ => Functions::not_known(),
        }
    }

    /// The functions the variable `f` may be: what the caller gave for a parameter, else every
    /// value the function binds to it.
    pub(crate) fn named_functions(
        &self,
        f: u16,
        given: &[(u16, Functions)],
        data: &Data,
        seen: &mut Vec<(u32, u16)>,
    ) -> Functions {
        if f >= self.vars.count() || self.vars.is_argument(f) {
            return given
                .iter()
                .find(|(p, _)| *p == f)
                .map_or_else(Functions::not_known, |(_, g)| g.clone());
        }
        if seen.contains(&(self.def_nr, f)) {
            return Functions::default();
        }
        seen.push((self.def_nr, f));
        let bound = values_assigned(&self.code, f);
        if bound.is_empty() {
            return Functions::not_known();
        }
        bound.into_iter().fold(Functions::default(), |all, rhs| {
            all.join(self.functions(rhs, given, data, seen))
        })
    }

    /// The functions the field at `off` of `place` may hold: what this function puts there, or,
    /// for a capture, what the function that built the closure put into the closure's record.
    fn field_functions(
        &self,
        place: &Value,
        off: i32,
        data: &Data,
        seen: &mut Vec<(u32, u16)>,
    ) -> Functions {
        let mut all = Functions::default();
        let mut put = false;
        self.code.walk(&mut |n| {
            if let Some(v) = function_put(n, place, off, data) {
                put = true;
                let held = self.functions(v, &[], data, seen);
                all = std::mem::take(&mut all).join(held);
            }
        });
        let whole = self.closure.is_some_and(|c| *place == Value::Var(c));
        // The mark of a question asked of the functions around: one on its way ends here.
        let asked = (self.def_nr, u16::MAX);
        if (whole || self.names_a_capture(place)) && !seen.contains(&asked) {
            seen.push(asked);
            for (around, builds) in builders(self.def_nr, data) {
                for fills in &builds {
                    put = true;
                    let held = if whole {
                        fills
                            .iter()
                            .find(|(at, _)| *at == off)
                            .map_or_else(Functions::not_known, |(_, v)| {
                                around.functions(v, &[], data, seen)
                            })
                    } else {
                        let there = self.place_around(place, fills);
                        around.field_functions(&there, off, data, seen)
                    };
                    all = all.join(held);
                }
            }
            seen.retain(|s| *s != asked);
        }
        if put { all } else { Functions::not_known() }
    }

    /// The places `body` writes itself: a name it binds, and what it writes through, by the name
    /// the body made of a place too (`e = &bag.l[0]`, a loop over `bag.l`, a capture of a
    /// `match`).  The element of the round ends the search: each worker reads its own.
    fn written_in(&self, body: &Value, element: u16, data: &Data) -> FxHashSet<u16> {
        let mut written = FxHashSet::default();
        let mut through = Vec::new();
        body.walk(&mut |n| match n {
            Value::Set(v, rhs) => {
                written.insert(*v);
                if self.writes_through_link(*v, rhs, data) {
                    through.push(*v);
                }
            }
            Value::TuplePut(t, ..) => through.push(*t),
            Value::Call(..) | Value::CallRef(..) => through.extend(self.written_by_call(n, data)),
            _ => {}
        });
        let mut followed = FxHashSet::default();
        while let Some(v) = through.pop() {
            if followed.insert(v) {
                written.insert(v);
                if v != element {
                    through.extend(self.named_by(v, body, data));
                }
            }
        }
        written
    }

    /// What the closures of `run` write through what they captured.  A name stands for every
    /// closure the function gives it, by another name of it too, and a closure over a closure
    /// runs the one it captured.
    fn written_by_closures(&self, mut run: Run, data: &Data, inner: &mut Vec<u32>) -> Ran {
        let mut ran = Ran::default();
        let (mut name, mut field) = (0, 0);
        loop {
            if let Some(&f) = run.names.get(name) {
                name += 1;
                let given = values_assigned(&self.code, f);
                ran.unknown |= !given.iter().any(|g| names_a_function(g, self.vars));
                for g in given {
                    ran.written
                        .extend(crate::use_analysis::closure_written_captures(g, data));
                    run.collect(g, self.vars, data);
                }
            } else if let Some((place, off)) = run.fields.get(field).cloned() {
                field += 1;
                self.code.walk(&mut |n| {
                    if let Value::Block(b) = n
                        && (b.name == "fn_ref_field_set"
                            || b.name == crate::parser::FN_FIELD_REPLACE)
                        && n.any_node(&mut |w| function_put(w, &place, off, data).is_some())
                    {
                        ran.written
                            .extend(crate::use_analysis::closure_written_captures(n, data));
                        for op in &b.operators {
                            run.collect(op, self.vars, data);
                        }
                    }
                });
                self.run_around(&place, off, data, inner, &mut ran);
            } else {
                return ran;
            }
        }
    }

    /// A function value this closure captured, by itself or in a record, was made by a function
    /// around it: what that one's closure writes, by the names the captures have here.
    fn run_around(
        &self,
        place: &Value,
        off: i32,
        data: &Data,
        inner: &mut Vec<u32>,
        ran: &mut Ran,
    ) {
        let Some(closure) = self.closure else {
            return;
        };
        let whole = matches!(place, Value::Var(v) if *v == closure);
        if (!whole && !self.names_a_capture(place)) || inner.contains(&self.def_nr) {
            return;
        }
        inner.push(self.def_nr);
        for (around, builds) in builders(self.def_nr, data) {
            for fills in &builds {
                let given = |at: i32| fills.iter().find(|(o, _)| *o == at).map(|(_, v)| v);
                let mut run = Run::default();
                if whole {
                    if let Some(v) = given(off) {
                        run.collect(v, around.vars, data);
                    }
                } else {
                    run.fields.push((self.place_around(place, fills), off));
                }
                let outer = around.written_by_closures(run, data, inner);
                ran.unknown |= outer.unknown;
                let outer = around.with_places(outer.written, data);
                ran.written.extend(
                    fills
                        .iter()
                        .filter(|(_, v)| {
                            crate::use_analysis::arg_roots(data, v)
                                .iter()
                                .any(|r| outer.contains(r))
                        })
                        .filter_map(|(o, _)| self.capture(*o)),
                );
            }
        }
        inner.pop();
    }

    /// `written` with the captures that are the same place as one of them: the function around the
    /// closure may have captured a record beside a `&` link to it.
    fn with_shared_captures(&self, written: &mut FxHashSet<u16>, data: &Data) {
        let count = self.vars.count();
        if !written.iter().any(|v| *v >= count) {
            return;
        }
        for (around, builds) in builders(self.def_nr, data) {
            for fills in &builds {
                let roots = |o: i32| {
                    let filled = fills.iter().filter(|(at, _)| *at == o);
                    let roots = filled.flat_map(|(_, v)| crate::use_analysis::arg_roots(data, v));
                    around.with_places(roots, data)
                };
                let mut there = FxHashSet::default();
                for (at, off) in self.captures.iter().enumerate() {
                    if written.contains(&(count + at as u16)) {
                        there.extend(roots(*off));
                    }
                }
                for (at, off) in self.captures.iter().enumerate() {
                    if roots(*off).iter().any(|r| there.contains(r)) {
                        written.insert(count + at as u16);
                    }
                }
            }
        }
    }
}

/// The parameters `d_nr` writes through, its calls included, where its function parameters are
/// `given`.
fn written_params_given(
    d_nr: u32,
    given: &[(u16, Functions)],
    data: &Data,
    visiting: &mut Vec<u32>,
) -> FxHashSet<u16> {
    if data.is_native_callee(d_nr) {
        return FxHashSet::default();
    }
    let mut out: FxHashSet<u16> = crate::use_analysis::params_written_through(data, d_nr)
        .into_iter()
        .collect();
    if visiting.contains(&d_nr) || *data.body(d_nr).code() == Value::Null {
        return out;
    }
    visiting.push(d_nr);
    let frame = Frame::of(data, d_nr);
    let mut written = Vec::new();
    frame
        .code
        .walk(&mut |n| written.extend(frame.written_by_given(n, given, data, visiting)));
    visiting.pop();
    out.extend(
        frame
            .with_places(written, data)
            .into_iter()
            .filter(|v| *v < frame.vars.count() && frame.vars.is_argument(*v)),
    );
    out
}

/// Every function that builds the closure of lambda `d_nr`, with what each of its builds puts into
/// the fields of the record.
pub(crate) fn builders(d_nr: u32, data: &Data) -> Vec<(Frame<'_>, Vec<Vec<(i32, Value)>>)> {
    let around = data.closure_builders.with_lazy(
        || builders_of(data),
        |by: Option<&mut Builders>| {
            by.map_or_else(
                || builders_of(data).remove(&d_nr),
                |by| by.get(&d_nr).cloned(),
            )
        },
    );
    around
        .unwrap_or_default()
        .into_iter()
        .map(|b| {
            let around = Frame::of(data, b);
            let fills = crate::use_analysis::closure_fills(&around.code, d_nr, data);
            (around, fills)
        })
        .collect()
}

/// Per closure, the functions that build it.
type Builders = crate::fxhash::FxHashMap<u32, Vec<u32>>;

/// Look for the closures each function builds once, until dropped: [`builders`] reads the program
/// for every question otherwise.
pub(crate) fn builders_summary(data: &Data) -> crate::data::ScopedSpan {
    data.closure_builders
        .open(crate::data::Lazy::<Builders>::Pending)
}

fn builders_of(data: &Data) -> Builders {
    let mut by = Builders::default();
    for b in 0..data.definitions.len() as u32 {
        data.body(b).code().walk(&mut |n| {
            if let Some((built, _)) = crate::use_analysis::closure_build(n, data) {
                let around = by.entry(built).or_default();
                if !around.contains(&b) {
                    around.push(b);
                }
            }
        });
    }
    by
}

/// The refusal of a `par` body that writes `name`, which its workers read off the source or a
/// context argument.
fn refusal(name: &str, is_source: bool) -> String {
    let cure = if is_source {
        "walk the copy"
    } else {
        "hand the workers the copy"
    };
    format!(
        "the body of this `par` loop writes `{name}`, which its workers read: every worker runs \
         before the body, so none would see the write — copy it before the loop (`{name}_start = \
         {name}`) and {cure}"
    )
}

impl Parser {
    /// Keep the body of a `par` loop until every body is final (`check_par_bodies`).
    pub(crate) fn note_par_body(
        &mut self,
        body: &Value,
        source: &Value,
        extras: &[Value],
        element: u16,
    ) {
        if crate::env_once!(std::env::var_os("LOFT_NO_PAR_INPUT_WRITE").is_some()) {
            return;
        }
        self.par_body_checks.push(ParBodyCheck {
            def_nr: self.context,
            body: body.clone(),
            source: source.clone(),
            extras: extras.to_vec(),
            element,
            at: *self.lexer.pos(),
        });
    }

    /// `@FR-C-ParInput` — refuse every recorded `par` body that writes what the workers read.
    pub(crate) fn check_par_bodies(&mut self) {
        let _builders = builders_summary(&self.data);
        for c in std::mem::take(&mut self.par_body_checks) {
            if (c.def_nr as usize) < self.data.definitions.len()
                && let Some(message) = self.par_body_refusal(&c)
            {
                diagnostic_at!(self.lexer, &c.at, Level::Error, "{message}");
            }
        }
    }

    fn par_body_refusal(&self, c: &ParBodyCheck) -> Option<String> {
        let data = &self.data;
        let mut frame = Frame::of(data, c.def_nr);
        let body = frame.with_captures_named(&c.body, data);
        let source = frame.with_captures_named(&c.source, data);
        let extras = frame.with_captures_named(&Value::Insert(c.extras.clone()), data);
        let walked = frame.read_by(&source, data);
        let handed = frame.read_by(&extras, data);
        let mut written = frame.written_in(&body, c.element, data);
        let mut run = Run::default();
        run.collect(&body, frame.vars, data);
        let ran = frame.written_by_closures(run, data, &mut Vec::new());
        // A captured link stands for the place it names (`l = &bag`).
        written.extend(frame.with_places(ran.written, data));
        frame.with_shared_captures(&mut written, data);
        // A name some closure writes is held in a cell (P17-R1): a function value the body runs
        // that nothing here names may be that closure.
        let hit = |n: u16| written.contains(&n) || (ran.unknown && self.is_cell(&frame, n));
        // A write to the element of the round reaches the source: no other worker walks to it,
        // but one that is handed the whole source reads it.
        let by_element =
            |n: u16| written.contains(&c.element) && walked.iter().any(|(w, _)| *w == n);
        let (root, is_source) = walked
            .iter()
            .find(|(n, _)| hit(*n))
            .map(|(_, r)| (*r, true))
            .or_else(|| {
                let found = handed.iter().find(|(n, _)| hit(*n) || by_element(*n));
                found.map(|(_, r)| (*r, false))
            })?;
        let name = if root < frame.vars.count() {
            frame.vars.written_name(root).to_string()
        } else {
            self.capture_at(&frame, root)?.name.clone()
        };
        Some(refusal(
            &crate::variables::author_spelling(&name),
            is_source,
        ))
    }

    /// The field of the closure's record that the capture `v` of `frame` is.
    fn capture_at(&self, frame: &Frame, v: u16) -> Option<&crate::data::Attribute> {
        let off = *frame.captures.get(usize::from(v - frame.vars.count()))?;
        let record = self.data.def(self.data.def(frame.def_nr).closure_record());
        let at = (0..record.attributes().len()).find(|i| {
            i32::from(self.database.field_position(record.known_type(), *i as u16)) == off
        })?;
        record.attributes().get(at)
    }

    fn is_cell(&self, frame: &Frame, v: u16) -> bool {
        let tp = if v < frame.vars.count() {
            Some(frame.vars.tp(v))
        } else {
            self.capture_at(frame, v).map(|a| &a.typedef)
        };
        tp.is_some_and(|t| {
            matches!(t.base(), Type::Reference(d, _)
                if self.data.def(*d).name().starts_with("__cell_"))
        })
    }
}
