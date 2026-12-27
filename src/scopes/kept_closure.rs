// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@C211`, `@FR-L-CapKeep`, `@FR-L-CapOwn` (loft#2961) — a closure built in a loop that captures
//! a closure it cannot take a copy of ([`super::capture_copy`]) stays in its pass: storing it in
//! a variable from outside the loop is refused, and so is returning it where the loop gives the
//! captured local another closure.
//!
//! Such a build shares the captured closure's record with the frame and with the passes beside
//! it, so which of them releases it last is a fact of the run.  A closure the caller passed in is
//! the caller's to release and is never refused, and a `return` ends every pass: where the
//! captured local still holds what it held, one owner is left.
//!
//! `LOFT_NO_KEPT_CLOSURE_REFUSAL=1` withholds the refusal.
//!
//! `@C216`, `@FR-L-CapOnce` (loft#3075) — a name another closure captured is not bound again, and a name
//! given a closure over a closure is bound once ([`rebound_closure_refusals`]).

use super::capture_copy::Held;
use super::reshape_refusals::ReshapeRefusal;
use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::FxHashSet as HashSet;
use crate::variables::Function;

/// Where a node lies: the loops around it, outermost first, and its source line.
#[derive(Clone, Default)]
pub(super) struct At {
    pub(super) loops: Vec<u32>,
    pub(super) line: u32,
}

impl At {
    pub(super) fn in_innermost_of(&self, build: &At) -> bool {
        build.loops.last().is_some_and(|l| self.loops.contains(l))
    }

    /// Is this code that runs around the innermost loop of `build`, not in a loop beside it?
    fn around(&self, build: &At) -> bool {
        self.loops.len() < build.loops.len() && build.loops.starts_with(&self.loops)
    }

    fn shares_a_loop(&self, build: &At) -> bool {
        !build.loops.is_empty() && self.loops.first() == build.loops.first()
    }
}

/// The closure of fn local `x` written into the closure record `record`.
struct Capture {
    record: u16,
    x: u16,
    at: At,
    /// How many of the body's assignments the text writes ahead of it.
    after: usize,
}

/// The assignments, captured closures and returns of one body.
#[derive(Default)]
pub(super) struct Body<'a> {
    sets: Vec<(u16, &'a Value, At)>,
    captures: Vec<Capture>,
    /// `(from, to)`: the struct in `from` is copied into a place of `to`.
    copies: Vec<(u16, u16)>,
    returns: Vec<(&'a Value, At)>,
    loops: u32,
}

impl<'a> Body<'a> {
    pub(super) fn walk(&mut self, n: &'a Value, at: &At, data: &Data) {
        let n = n.unspan();
        match n {
            Value::Set(t, rhs) => self.sets.push((*t, rhs, at.clone())),
            Value::Return(v) => self.returns.push((v, at.clone())),
            Value::Call(op, args) => {
                if *op == data.def_nr("OpCopyRecord")
                    && let [from, to, ..] = args.as_slice()
                    && let (Some(from), Some(to)) = (copied_local(from), to.base_var())
                {
                    self.copies.push((from, to));
                }
                if let Some((record, x)) = capture_of(n, data) {
                    self.captures.push(Capture {
                        record,
                        x,
                        at: at.clone(),
                        after: self.sets.len(),
                    });
                }
            }
            _ => {}
        }
        let mut inside = at.clone();
        let list = match n {
            Value::Block(b) => &b.operators,
            Value::Insert(ops) => ops,
            Value::Loop(b) => {
                self.loops += 1;
                inside.loops.push(self.loops);
                &b.operators
            }
            _ => {
                n.for_each_child(&mut |c| self.walk(c, at, data));
                return;
            }
        };
        for op in list {
            if let Value::Line(l) = op.unspan() {
                inside.line = *l;
            }
            self.walk(op, &inside, data);
        }
    }

    /// The locals that may hold the closure whose record is `record`.
    fn holders(&self, record: u16, vars: &Function) -> HashSet<u16> {
        let mut held = HashSet::default();
        loop {
            let before = held.len();
            for (t, rhs, _) in &self.sets {
                if matches!(vars.tp(*t).base(), Type::Function(..)) && hands_on(rhs, record, &held)
                {
                    held.insert(*t);
                }
            }
            if held.len() == before {
                return held;
            }
        }
    }

    /// Is `t` a variable from outside the innermost loop around `build`: a parameter, or one the
    /// code around the loop assigned ahead of it?  Loops beside each other may each have a local
    /// of one name, which is one variable here.
    fn outlives(&self, t: u16, build: &Capture, vars: &Function) -> bool {
        vars.is_argument(t)
            || self.sets[..build.after]
                .iter()
                .any(|(v, _, at)| *v == t && at.around(&build.at))
    }

    /// The variable from outside its loop that keeps the closure of `c`, and the line that
    /// stores it.
    fn kept_by(&self, c: &Capture, held: &HashSet<u16>, vars: &Function) -> Option<(u16, u32)> {
        self.sets.iter().find_map(|(t, rhs, at)| {
            if !at.in_innermost_of(&c.at) {
                return None;
            }
            // A struct's closure field: the record is made in place, inside the struct.
            let host = if *t == c.record {
                place_base(rhs)?
            } else if held.contains(t) && hands_on(rhs, c.record, held) {
                *t
            } else {
                return None;
            };
            self.written_into(host, vars)
                .into_iter()
                .find(|h| self.outlives(*h, c, vars))
                .map(|h| (h, at.line))
        })
    }

    /// Do two variables from outside the innermost loop around the build of `record` take its
    /// closure in that loop (`f = fn() { … }; if c { g = f; }`)?
    pub(super) fn kept_twice(&self, record: u16, at: &At, after: usize, vars: &Function) -> bool {
        let build = Capture {
            record,
            x: u16::MAX,
            at: at.clone(),
            after,
        };
        let held = self.holders(record, vars);
        let mut keepers = HashSet::default();
        for (t, rhs, set) in &self.sets {
            if set.in_innermost_of(at)
                && held.contains(t)
                && hands_on(rhs, record, &held)
                && !vars.name(*t).starts_with("__")
                && self.outlives(*t, &build, vars)
            {
                keepers.insert(*t);
            }
        }
        keepers.len() > 1
    }

    /// The variables of the text a closure put in `host` reaches: `host` itself, or what a
    /// struct built in a temporary (`Q { o: O { f: … } }`) is copied into.
    fn written_into(&self, host: u16, vars: &Function) -> Vec<u16> {
        let mut reached = vec![host];
        let mut at = 0;
        while let Some(&h) = reached.get(at) {
            at += 1;
            if vars.name(h).starts_with("__") {
                for (from, to) in &self.copies {
                    if *from == h && !reached.contains(to) {
                        reached.push(*to);
                    }
                }
            }
        }
        reached.retain(|h| !vars.name(*h).starts_with("__"));
        reached
    }

    /// Does a loop around `build` give one of `names` another closure than it held?
    fn replaced(&self, names: &HashSet<u16>, build: &Capture, vars: &Function) -> bool {
        names.iter().any(|n| {
            let (mut given, mut looped) = (usize::from(vars.is_argument(*n)), false);
            for (i, (t, rhs, at)) in self.sets.iter().enumerate() {
                if t != n || matches!(rhs.unspan(), Value::Null) {
                    continue;
                }
                let in_loop = at.shares_a_loop(&build.at);
                looped |= in_loop;
                given += usize::from(in_loop || (i < build.after && at.loops.is_empty()));
            }
            given > 1 && looped
        })
    }
}

/// The record local and the captured fn local of a capture write `OpSetDbRef(r, _,
/// OpFnRefClosure(x))`.
fn capture_of(n: &Value, data: &Data) -> Option<(u16, u16)> {
    let Value::Call(set, args) = n else {
        return None;
    };
    if *set != data.def_nr("OpSetDbRef") {
        return None;
    }
    let (Value::Var(r), Value::Call(read, of)) = (args.first()?.unspan(), args.get(2)?.unspan())
    else {
        return None;
    };
    if *read != data.def_nr("OpFnRefClosure") {
        return None;
    }
    match of.first()?.unspan() {
        Value::Var(x) => Some((*r, *x)),
        _ => None,
    }
}

/// May the value `v` be the closure whose record is `record`, or one a local of `held` holds?
/// A call handed it may answer it.
fn hands_on(v: &Value, record: u16, held: &HashSet<u16>) -> bool {
    match v.unspan() {
        Value::FnRef(_, built, _) => *built == record,
        Value::Var(local) => held.contains(local),
        Value::If(_, then, other) => hands_on(then, record, held) || hands_on(other, record, held),
        Value::Block(b) => b
            .operators
            .last()
            .is_some_and(|l| hands_on(l, record, held)),
        Value::Insert(ops) => ops.last().is_some_and(|l| hands_on(l, record, held)),
        Value::Call(_, args) | Value::CallRef(_, args) => {
            args.iter().any(|a| hands_on(a, record, held))
        }
        // Every other value is no closure: a number, a text, a record.
        _ => false,
    }
}

/// The local a struct copy reads: named, or the last value of the block that built it.
fn copied_local(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Block(b) => b.operators.last().and_then(Value::base_var),
        other => other.base_var(),
    }
}

/// The variable the place `v` lies in: `o` of `OpChildRec(OpGetField(o, …), …)`.
fn place_base(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Call(_, args) => match args.first()?.unspan() {
            Value::Var(o) => Some(*o),
            inner => place_base(inner),
        },
        _ => None,
    }
}

/// The refusals of definition `d_nr`.
pub(super) fn kept_closure_refusals(data: &Data, d_nr: u32) -> Vec<ReshapeRefusal> {
    let mut out: Vec<ReshapeRefusal> = Vec::new();
    let def = data.def(d_nr);
    if crate::env_once!(std::env::var_os("LOFT_NO_KEPT_CLOSURE_REFUSAL").is_some())
        || !matches!(def.def_type, DefType::Function)
        || matches!(def.code, Value::Null)
    {
        return out;
    }
    let vars = &def.variables;
    let mut body = Body::default();
    let start = At {
        loops: Vec::new(),
        line: def.position.line,
    };
    body.walk(&def.code, &start, data);
    body.captures.retain(|c| !c.at.loops.is_empty());
    if body.captures.is_empty() {
        return out;
    }
    let given = Held::of(&def.code, vars);
    let returns_a_closure = matches!(def.returned().base(), Type::Function(..));
    let mut told: HashSet<(u16, u16)> = HashSet::default();
    for c in &body.captures {
        if !given.is_shared(c.x, vars, data) || !told.insert((c.record, c.x)) {
            continue;
        }
        let x = vars.name(c.x);
        let held = body.holders(c.record, vars);
        let found = if let Some((t, line)) = body.kept_by(c, &held, vars) {
            let t = vars.name(t);
            Some((
                line,
                format!(
                    "`{t}` is from outside the loop, so it cannot keep a closure made in the loop \
                     that calls `{x}`: `{x}` holds more than plain values and cannot be copied \
                     for each pass — write what `{x}` does inside the closure, or call the \
                     closure in the pass that makes it"
                ),
            ))
        } else if returns_a_closure && body.replaced(&given.names(c.x), c, vars) {
            body.returns
                .iter()
                .find(|(v, at)| at.in_innermost_of(&c.at) && hands_on(v, c.record, &held))
                .map(|(_, at)| {
                    (
                        at.line,
                        format!(
                            "a closure that calls `{x}` cannot be returned from this loop: the \
                             loop replaces `{x}`, which holds more than plain values and cannot \
                             be copied for each pass — write what `{x}` does inside the closure"
                        ),
                    )
                })
        } else {
            None
        };
        if let Some((line, message)) = found {
            out.push(ReshapeRefusal {
                file: def.position.file.to_string(),
                line,
                message,
            });
        }
    }
    out
}

impl Body<'_> {
    /// The assignments that give `x` a value, in the order of the text, each with its place in it.
    fn binds(&self, x: u16) -> impl Iterator<Item = (usize, &Value, &At)> {
        self.sets
            .iter()
            .enumerate()
            .filter(move |(_, (t, rhs, _))| *t == x && !matches!(rhs.unspan(), Value::Null))
            .map(|(i, (_, rhs, at))| (i, *rhs, at))
    }

    /// The name that is given the closure of `record`, where the text gives it one.
    fn named_holder(&self, record: u16, vars: &Function) -> Option<u16> {
        let none = HashSet::default();
        self.sets
            .iter()
            .find(|(t, rhs, _)| {
                !vars.name(*t).starts_with("__")
                    && matches!(vars.tp(*t).base(), Type::Function(..))
                    && hands_on(rhs, record, &none)
            })
            .map(|(t, _, _)| *t)
    }

    /// The first assignment that gives `c.x` another closure once `c` captured it: one the text
    /// writes after the capture, or one a loop comes back to while the name lives on around it.
    fn rebound_after(&self, c: &Capture, vars: &Function) -> Option<&At> {
        let first = self.binds(c.x).next().map(|(_, _, at)| at);
        self.binds(c.x)
            .find(|(i, _, at)| {
                *i >= c.after
                    || at
                        .loops
                        .iter()
                        .zip(&c.at.loops)
                        .take_while(|(a, b)| a == b)
                        .last()
                        .is_some_and(|(l, _)| {
                            vars.is_argument(c.x) || first.is_some_and(|f| !f.loops.contains(l))
                        })
            })
            .map(|(_, _, at)| at)
    }
}

/// `@FR-L-CapOnce` — the refusals of definition `d_nr`: each closure a chain of closures holds
/// has one name, so which record releases it is read off the text.
pub(super) fn rebound_closure_refusals(data: &Data, d_nr: u32) -> Vec<ReshapeRefusal> {
    let def = data.def(d_nr);
    if crate::env_once!(std::env::var_os("LOFT_NO_REBOUND_CLOSURE_REFUSAL").is_some())
        || !matches!(def.def_type, DefType::Function)
        || matches!(def.code, Value::Null)
    {
        return Vec::new();
    }
    let vars = &def.variables;
    let mut body = Body::default();
    let start = At {
        loops: Vec::new(),
        line: def.position.line,
    };
    body.walk(&def.code, &start, data);
    let spelled = |v: u16| {
        let name = vars.name(v);
        name.split('#').next().unwrap_or(name).to_string()
    };
    let none = HashSet::default();
    let mut told: HashSet<(u16, u32)> = HashSet::default();
    let mut out = Vec::new();
    let mut refuse = |x: u16, line: u32, message: String| {
        if told.insert((x, line)) {
            out.push(ReshapeRefusal {
                file: def.position.file.to_string(),
                line,
                message,
            });
        }
    };
    for c in &body.captures {
        if vars.name(c.x).starts_with("__") {
            continue;
        }
        let x = spelled(c.x);
        if let Some(at) = body.rebound_after(c, vars) {
            let holder = body
                .named_holder(c.record, vars)
                .filter(|h| *h != c.x)
                .map_or_else(
                    || format!("the closure made on line {}", c.at.line),
                    |h| format!("the closure in `{}`", spelled(h)),
                );
            refuse(
                c.x,
                at.line,
                format!(
                    "`{x}` cannot be given another closure: {holder} captured the one it holds and \
                     would go on calling that one. Give the new closure a name of its own \
                     (`{x}2 = fn(…)`)"
                ),
            );
        }
        for (g, rhs, _) in &body.sets {
            if vars.name(*g).starts_with("__")
                || !matches!(vars.tp(*g).base(), Type::Function(..))
                || !hands_on(rhs, c.record, &none)
            {
                continue;
            }
            let mut binds = body.binds(*g);
            let before = if vars.is_argument(*g) {
                None
            } else {
                binds.next()
            };
            let Some((_, _, at)) = binds.next() else {
                continue;
            };
            let holds = before.is_some_and(|(_, first, _)| hands_on(first, c.record, &none));
            let g_name = spelled(*g);
            refuse(
                *g,
                at.line,
                if holds {
                    format!(
                        "`{g_name}` cannot be given another closure: the one it holds captured the \
                         closure in `{x}`. Give the new closure a name of its own \
                         (`{g_name}2 = fn(…)`)"
                    )
                } else {
                    format!(
                        "`{g_name}` holds a closure already, so it cannot be given one that \
                         captured the closure in `{x}`. Give each a name of its own \
                         (`{g_name}2 = fn(…)`)"
                    )
                },
            );
        }
    }
    out
}
