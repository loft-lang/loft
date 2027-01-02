// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR)

//! What a closure captured, and which function a function value is (`@FR-L-CapHeap`,
//! `@FR-L-CapWrite`): asked by the walk that ends a pattern's capture (`scopes::closure_reach`).
//!
//! In a closure the values of the function around it are fields of the closure's record; a
//! [`Frame`] gives each of them a variable number of its own, so one walk answers for code in a
//! function and for code in a closure.

use crate::data::{Data, Type, Value};
use crate::fxhash::FxHashSet;
use crate::variables::Function;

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
pub(crate) struct Run {
    pub(crate) names: Vec<u16>,
    pub(crate) fields: Vec<(Value, i32)>,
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
    pub(crate) fn collect(&mut self, code: &Value, vars: &Function, data: &Data) {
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

pub(crate) fn is_function(vars: &Function, v: u16) -> bool {
    v < vars.count() && matches!(vars.tp(v).base(), Type::Function(..))
}

/// The function value `n` writes the number of into the field at `off` of `place`, or `None`
/// where it is no such write.
pub(crate) fn function_put<'v>(
    n: &'v Value,
    place: &Value,
    off: i32,
    data: &Data,
) -> Option<&'v Value> {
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

    pub(crate) fn names_a_capture(&self, place: &Value) -> bool {
        place.any_node(&mut |n| matches!(n, Value::Var(v) if *v >= self.vars.count()))
    }

    /// `place` by the names it has in the function that filled the closure's record with `fills`.
    pub(crate) fn place_around(&self, place: &Value, fills: &[(i32, Value)]) -> Value {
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

    /// Is `Set(v, rhs)` a write through the link `v`, not a bind of it?
    pub(crate) fn writes_through_link(&self, v: u16, rhs: &Value, data: &Data) -> bool {
        v < self.vars.count()
            && matches!(self.vars.tp(v).base(), Type::RefVar(_))
            && !crate::scopes::link_set_repoints(data, self.vars, v, rhs)
    }

    /// The places the variable `v` was made a name of, in `body` or else in the whole function:
    /// none for a plain bind, which copies.
    pub(crate) fn named_by(&self, v: u16, body: &Value, data: &Data) -> Vec<u16> {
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
    pub(crate) fn field_functions(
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

/// Every value `body` assigns to `v` (`Set(v, rhs)`), in order.
pub(crate) fn values_assigned(body: &Value, v: u16) -> Vec<&Value> {
    let mut out = Vec::new();
    collect_assigned(body, v, &mut out);
    out
}

fn collect_assigned<'a>(code: &'a Value, v: u16, out: &mut Vec<&'a Value>) {
    if let Value::Set(x, rhs) = code
        && *x == v
    {
        out.push(rhs);
    }
    code.for_each_child(&mut |c| collect_assigned(c, v, out));
}
