// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @I60 — the scope and lifetime tracker.  `@FR-B-Copy` — can a call tell a value it is handed from a copy of it,
//! with nothing written?
//!
//! A plain bind is a copy, and is kept as a view of its place where nobody can see the difference.
//! A write is one way to see it (`use_analysis::WrittenParams`).  These are the others:
//!
//! - an identity test, `&a == &b`: a copy is the same record only as itself;
//! - an operation on a file, which is read from the position its record holds (`@FR-H-Handle`);
//! - a native that is handed a record as a `reference`: it asks the store that holds the record
//!   (`store_lazy_faults(r)`), and a copy has one of its own;
//! - a `const` parameter of a library's native, which nobody here can read.
//!
//! These are not: a test against null, since a place is absent where its copy is; `a == b`, the text of a record and
//! its size, which ask what it holds; the walk over a list and what it says of each item
//! (`#index`, `#first`).  A hook that runs on a copy or its release does tell one
//! (`@FR-H-Copy-Lease`), and a bind of such a value is not this module's: it is never kept a view
//! for being unseen (`Data::type_owns_droppable_anywhere`).
//!
//! What a body tells is a set of types: the records its tests compare, and those of each
//! parameter that a function it calls tells.  A parameter is told where its type can hold such a
//! record or be a part of one.  So a place that comes back out of a call, or that a link, a field
//! or a closure holds meanwhile, needs no following.  The functions of a circle of calls all tell
//! the sum of what each of them does.
//!
//! What a function value does is not told here: `use_analysis::hands_to_a_value_call` says a place
//! handed to one counts as written.  The answers are a part of `use_analysis::WrittenParams`, and
//! a header carries them (`scopes::FACT_TELLS_COPY`).

use crate::copy_view::Reach;
use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;
use std::ops::Range;

/// A record no name gives a type: it may be any.
const ANY: u32 = u32::MAX;

/// The types a body tells, each once.
type Types = Vec<u32>;

/// The parameters each function of a program tells from a copy, where it tells any.
#[derive(Clone, Default)]
pub(crate) struct Answers {
    params: HashMap<u32, Vec<u16>>,
    /// How many functions there were when they were read.
    known: u32,
    sites: Sites,
}

/// The functions of a program, gathered body by body and then closed over the calls.
pub(crate) struct Gather {
    /// Per function that tells any itself, the types.
    own: HashMap<u32, Types>,
    /// The functions each body calls or builds a closure of, each once, one body after the other.
    calls: Vec<u32>,
    /// Per function, where its part of `calls` lies.
    calls_of: Vec<Range<u32>>,
    answers: Answers,
}

/// The operations that tell a copy.
#[derive(Clone, Default)]
struct Sites {
    eq: u32,
    ne: u32,
    sentinel: u32,
    file: u32,
    files: Vec<u32>,
}

impl Sites {
    fn of(data: &Data) -> Sites {
        let file = data.def_nr("File");
        let is_file = |tp: &Type| matches!(tp.base(), Type::Reference(d, _) if *d == file);
        let asks = |d: &u32| {
            let def = data.def(*d);
            def.name().starts_with("Op") && def.attributes().iter().any(|a| is_file(&a.typedef))
        };
        Sites {
            eq: data.def_nr("OpEqRef"),
            ne: data.def_nr("OpNeRef"),
            sentinel: data.def_nr("OpNullRefSentinel"),
            file,
            files: (0..data.definitions()).filter(asks).collect(),
        }
    }

    /// Add what the node `n` itself tells to `out`; the function it calls, or the lambda it
    /// builds, goes to `called`, with `out`.
    fn read(
        &self,
        n: &Value,
        vars: &Function,
        data: &Data,
        out: &mut Types,
        called: &mut impl FnMut(u32, &mut Types),
    ) {
        if let Some((lambda, _)) = crate::use_analysis::closure_build(n, data) {
            called(lambda, out);
        }
        let Value::Call(op, args) = n else {
            return;
        };
        if *op == self.eq || *op == self.ne {
            if let [l, r] = &args[..]
                && !self.asks_presence(l, vars)
                && !self.asks_presence(r, vars)
            {
                add(record_named(l, vars).or(record_named(r, vars)), out);
            }
        } else if self.files.contains(op) {
            add(Some(self.file), out);
        } else if !data.def(*op).name().starts_with("Op") {
            called(*op, out);
            if *data.body(*op).code() == Value::Null && !data.bodied_elsewhere.contains(op) {
                for (at, a) in data.def(*op).attributes().iter().zip(args) {
                    if native_tells(data, *op, &at.typedef) {
                        add(record_named(a, vars), out);
                    }
                }
            }
        }
    }

    /// The null a test asks for, or a local of the compiler's, which it compares for what to
    /// release.
    fn asks_presence(&self, x: &Value, vars: &Function) -> bool {
        match x.unspan() {
            Value::Null => true,
            Value::Call(d, a) => *d == self.sentinel && a.is_empty(),
            Value::Var(v) => vars.is_compiler_generated(*v),
            _ => false,
        }
    }
}

/// May native `f` tell what it is handed as a `tp` from a copy of it?
fn native_tells(data: &Data, f: u32, tp: &Type) -> bool {
    data.def_type(f) == DefType::Function
        && holds_a_record(tp)
        && (!data.def(f).is_stdlib() || is_any_reference(data, tp))
}

/// Is `tp` the `reference` a native takes a record of any type as?
fn is_any_reference(data: &Data, tp: &Type) -> bool {
    matches!(tp.base(), Type::Reference(d, _) if data.def_type(*d) != DefType::Struct)
}

impl Gather {
    pub(crate) fn new(data: &Data) -> Gather {
        Gather {
            own: HashMap::default(),
            calls: Vec::new(),
            calls_of: vec![0..0; data.definitions.len()],
            answers: Answers {
                params: HashMap::default(),
                known: data.definitions(),
                sites: Sites::of(data),
            },
        }
    }

    /// Take the answer the header of `d` gives.
    pub(crate) fn placed(&mut self, data: &Data, d: u32) {
        let told = crate::scopes::placed_params(data, d, crate::scopes::FACT_TELLS_COPY)
            .unwrap_or_default();
        if !told.is_empty() {
            self.answers.params.insert(d, told);
        }
    }

    /// Read the body of `d`.
    pub(crate) fn body(&mut self, data: &Data, d: u32) {
        let body = data.body(d);
        let mut own = Types::new();
        let from = self.calls.len();
        let calls = &mut self.calls;
        let sites = &self.answers.sites;
        body.code().walk(&mut |n| {
            sites.read(n, body.variables(), data, &mut own, &mut |f, _| {
                if !calls[from..].contains(&f) {
                    calls.push(f);
                }
            });
        });
        if !own.is_empty() {
            self.own.insert(d, own);
        }
        self.calls_of[d as usize] = from as u32..self.calls.len() as u32;
    }

    /// Close the answers over the calls: one sum for each circle of calls, callees first.
    pub(crate) fn close(mut self, data: &Data) -> Answers {
        if self.own.is_empty() && self.answers.params.is_empty() {
            return self.answers;
        }
        let (calls, calls_of) = (&self.calls, &self.calls_of);
        let of = |d: u32| {
            let part = calls_of.get(d as usize).cloned().unwrap_or_default();
            &calls[part.start as usize..part.end as usize]
        };
        for circle in crate::frame_calls::sccs_of_all(data.definitions(), &of).iter() {
            let mut sum = Types::new();
            for &d in circle {
                for &t in self.own.get(&d).map_or(&[][..], Vec::as_slice) {
                    add(Some(t), &mut sum);
                }
                for &c in of(d) {
                    self.answers.give(data, c, &mut sum);
                }
            }
            if !sum.is_empty() {
                for &d in circle {
                    self.answers.settle(data, d, &sum);
                }
            }
        }
        self.answers
    }
}

impl Answers {
    /// Does `f` tell its parameter `i`?  A body made since the answers were read counts as telling.
    pub(crate) fn tells(&self, data: &Data, f: u32, i: u16) -> bool {
        self.params.get(&f).is_some_and(|p| p.contains(&i)) || self.made_since(data, f)
    }

    fn made_since(&self, data: &Data, f: u32) -> bool {
        f >= self.known && *data.body(f).code() != Value::Null
    }

    /// Does `f` tell any value it is handed, or holds in its closure?
    pub(crate) fn tells_any(&self, f: u32) -> bool {
        self.params.contains_key(&f)
    }

    /// Note the parameters of `d`, its closure among them, that a body telling `types` tells.  A
    /// hidden buffer is none: it holds no value yet.
    fn settle(&mut self, data: &Data, d: u32, types: &Types) {
        let told: Vec<u16> = (data.def(d).attributes().iter().enumerate())
            .filter(|(_, a)| !a.name.starts_with("__") || a.name == "__closure")
            .filter(|(_, a)| is_told(data, &a.typedef, types))
            .map(|(i, _)| i as u16)
            .collect();
        if !told.is_empty() {
            self.params.insert(d, told);
        }
    }

    /// Add what a call of `f`, or a build of its closure, tells: the types of the parameters it
    /// tells.
    fn give(&self, data: &Data, f: u32, out: &mut Types) {
        let all = self.made_since(data, f);
        let told = self.params.get(&f).map_or(&[][..], Vec::as_slice);
        for (i, a) in data.def(f).attributes().iter().enumerate() {
            if (all && holds_a_record(&a.typedef)) || told.iter().any(|&p| usize::from(p) == i) {
                add(record_of(&a.typedef), out);
            }
        }
    }

    /// The locals of `code` that name another variable's place, and that it can tell from a copy
    /// of it.  A value with a drop hook is left out: whether that one may be copied is no matter
    /// of this.
    pub(crate) fn told_locals(&self, code: &Value, vars: &Function, data: &Data) -> Vec<u16> {
        let mut types = Types::new();
        code.walk(&mut |n| {
            self.sites.read(n, vars, data, &mut types, &mut |f, types| {
                self.give(data, f, types);
            });
        });
        if types.is_empty() {
            return Vec::new();
        }
        // @FR-O-Proxy asks copy — whether the local is bound to another variable's place at all.
        (0..vars.count())
            .filter(|&v| !vars.is_argument(v) && !vars.tp(v).depend().is_empty())
            .filter(|&v| is_told(data, vars.tp(v), &types))
            .filter(|&v| !data.type_owns_droppable_anywhere(vars.tp(v)))
            .collect()
    }
}

/// Can a value of type `tp` hold a record of one of `types`, or be a part of one?
fn is_told(data: &Data, tp: &Type, types: &Types) -> bool {
    !types.is_empty()
        && holds_a_record(tp)
        && types
            .iter()
            .any(|&t| t == ANY || Reach::new(data, t).reaches(tp))
}

fn holds_a_record(tp: &Type) -> bool {
    match tp.peel_link().base() {
        Type::Tuple(members) => members.iter().any(holds_a_record),
        Type::Vector(..) => true,
        t => record_of(t).is_some(),
    }
}

/// Add a record, or any where none is named.
fn add(record: Option<u32>, out: &mut Types) {
    let t = record.unwrap_or(ANY);
    if !out.contains(&t) {
        out.push(t);
    }
}

/// The record, or the record of the list, that the name `x` holds.
fn record_named(x: &Value, vars: &Function) -> Option<u32> {
    match x.unspan() {
        Value::Var(v) => record_of(vars.tp(*v)),
        _ => None,
    }
}

fn record_of(tp: &Type) -> Option<u32> {
    match tp.peel_link().base() {
        Type::Reference(d, _)
        | Type::Enum(d, true, _)
        | Type::Sorted(d, ..)
        | Type::Index(d, ..)
        | Type::Hash(d, ..)
        | Type::Radix(d, ..)
        | Type::Trie(d, ..) => Some(*d),
        Type::Vector(inner, _) => record_of(inner),
        _ => None,
    }
}
