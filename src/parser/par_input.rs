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

use crate::closure_frame::{
    Frame, Functions, Run, builders, builders_summary, function_put, is_function, values_assigned,
};
use crate::data::{Data, Type, Value};
use crate::diagnostics::{Level, diagnostic_format};
use crate::fxhash::FxHashSet;
use crate::parser::Parser;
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

/// What the closures of a [`Run`] write, and whether one of them is not known: a parameter, or the
/// answer of a call.
#[derive(Default)]
struct Ran {
    written: FxHashSet<u16>,
    unknown: bool,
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

impl Frame<'_> {
    fn capture(&self, off: i32) -> Option<u16> {
        let at = self.captures.iter().position(|c| *c == off)?;
        Some(self.vars.count() + at as u16)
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
