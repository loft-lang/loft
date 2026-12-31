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
//! `@C218`, `@FR-L-CapOnce` (loft#3075) — a name another closure captured is not bound again, and a name
//! given a closure over a closure is bound once ([`rebound_closure_refusals`]).
//!
//! `@C217`, `@FR-L-CapName` (loft#3224) — a captured name holds the closure of one owner: lambdas of this
//! function, or what calls answered, and not another name's ([`Body::unowned`]).
//! `LOFT_NO_MIXED_CLOSURE_REFUSAL=1` withholds that half.
//!
//! `@C217`, `@FR-L-CapName` (loft#3274) — the mirror: a closure another closure captured is no arm
//! of a choice ([`Body::chosen_after_capture`]).  `LOFT_NO_CHOSEN_CAPTURE_REFUSAL=1` withholds it.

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
    /// Is it in an arm of a branch?
    pub(super) in_arm: bool,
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
    /// The branches.
    choices: Vec<(&'a Value, At)>,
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
        if let Value::If(test, then, other) = n {
            self.choices.push((n, at.clone()));
            self.walk(test, at, data);
            inside.in_arm = true;
            self.walk(then, &inside, data);
            self.walk(other, &inside, data);
            return;
        }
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

    /// The assignments, in the order of the text.
    pub(super) fn sets(&self) -> &[(u16, &'a Value, At)] {
        &self.sets
    }

    /// Where `x` begins: its first assignment, and for a local of the compiler's own the first that
    /// gives it a value.
    pub(super) fn first_bind(&self, x: u16, vars: &Function) -> Option<&At> {
        let first = |(t, rhs, _): &&(u16, &Value, At)| {
            *t == x && !(made_here(vars, x) && matches!(rhs.unspan(), Value::Null))
        };
        self.sets.iter().find(first).map(|s| &s.2)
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

    /// Does a variable from outside the innermost loop around the build of `record` hold its closure
    /// past the next pass: taken in a branch the build is not in, or beside its own value
    /// (`s = if c { f } else { s }`)?
    pub(super) fn kept_past_a_pass(
        &self,
        record: u16,
        at: &At,
        after: usize,
        vars: &Function,
    ) -> bool {
        let build = Capture {
            record,
            x: u16::MAX,
            at: at.clone(),
            after,
        };
        let held = self.holders(record, vars);
        self.sets.iter().any(|(t, rhs, set)| {
            set.in_innermost_of(at)
                && held.contains(t)
                && hands_on(rhs, record, &held)
                && self.outlives(*t, &build, vars)
                && (set.in_arm && !at.in_arm
                    || rhs.any_node(&mut |n| matches!(n, Value::Var(x) if x == t)))
        })
    }

    /// Does the function of body `code` answer the closure of `record`, or a value it is in?
    pub(super) fn answers(&self, record: u16, code: &Value, vars: &Function) -> bool {
        let held = self.holders(record, vars);
        let names = |v: &Value| v.any_node(&mut |n| matches!(n, Value::Var(x) if held.contains(x)));
        let tail = match code.unspan() {
            Value::Block(b) => b.operators.last().is_some_and(names),
            _ => false,
        };
        tail || self.returns.iter().any(|(v, _)| names(v))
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

/// Does the arm `v` answer a closure a name of `held` holds: the name, or a call handed it whose
/// answer is not one of its own?
fn hands_out(v: &Value, held: &HashSet<u16>, vars: &Function, data: &Data) -> bool {
    match v.unspan() {
        Value::Var(y) => held.contains(y),
        Value::If(_, then, other) => {
            hands_out(then, held, vars, data) || hands_out(other, held, vars, data)
        }
        // A block of statements answers nothing.
        Value::Block(b) => {
            matches!(b.result.base(), Type::Function(..))
                && b.operators
                    .last()
                    .is_some_and(|l| hands_out(l, held, vars, data))
        }
        Value::Insert(ops) => ops.last().is_some_and(|l| hands_out(l, held, vars, data)),
        Value::Call(f, args) => {
            matches!(data.def(*f).returned().base(), Type::Function(..)) && given_one(args, held)
        }
        Value::CallRef(f, args) => {
            matches!(vars.tp(*f).base(), Type::Function(_, answer, ..)
                if matches!(answer.base(), Type::Function(..)))
                && given_one(args, held)
        }
        // Every other value is no closure of a name: a lambda written in the arm, a number.
        _ => false,
    }
}

/// Is a closure a name of `held` holds among the arguments `args`?
fn given_one(args: &[Value], held: &HashSet<u16>) -> bool {
    args.iter()
        .any(|a| matches!(a.unspan(), Value::Var(y) if held.contains(y)))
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

/// Does the body build a closure record?  Only such a body captures a closure, which every refusal
/// here is about: no other needs its assignments listed.
fn builds_a_closure(vars: &Function) -> bool {
    (0..vars.count()).any(|v| super::capture_builds::is_record_local(vars, v))
}

/// `@C211`, `@C218`, `@FR-L-CapOwn` (loft#3401) — the refusals of definition `d_nr` for a closure a
/// call makes over one a call made, kept from outside the loop: an inner loop makes the first one,
/// or a block gives its name another ([`super::wrapper_chains`]).
pub(super) fn chain_refusals(data: &Data, d_nr: u32) -> Vec<ReshapeRefusal> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let mut any = false;
    if crate::env_once!(std::env::var_os("LOFT_NO_KEPT_CLOSURE_REFUSAL").is_some())
        || !matches!(def.def_type, DefType::Function)
        || matches!(def_body.code, Value::Null)
    {
        return Vec::new();
    }
    let vars = &def_body.variables;
    def_body.code.walk(&mut |n| {
        if let Value::Set(t, rhs) = n {
            any |= matches!(vars.tp(*t).base(), Type::Function(..))
                && matches!(rhs.unspan(), Value::Call(..));
        }
    });
    if !any {
        return Vec::new();
    }
    let mut body = Body::default();
    let start = At {
        loops: Vec::new(),
        line: def.position.line,
        in_arm: false,
    };
    body.walk(&def_body.code, &start, data);
    let spelled = |v: u16| {
        let name = vars.name(v);
        name.split('#').next().unwrap_or(name).to_string()
    };
    let refusal = |line: u32, message: String| ReshapeRefusal {
        file: def.position.file.to_string(),
        line,
        message,
    };
    let mut out = Vec::new();
    for c in super::wrapper_chains::crossed(&body, vars, data) {
        let (keeper, value) = (spelled(c.keeper), spelled(c.value));
        let made = c.name.filter(|n| !made_here(vars, *n)).map_or_else(
            || "another one".to_string(),
            |n| format!("the closure in `{}`", spelled(n)),
        );
        out.push(refusal(
            c.line,
            format!(
                "`{keeper}` is from outside the loop that gives `{value}`, so it cannot keep a \
                 closure made over {made}: the inner loop makes that one over `{value}` again on \
                 each pass — make it once, beside `{value}` and ahead of the inner loop"
            ),
        ));
    }
    if !out.is_empty()
        || crate::env_once!(std::env::var_os("LOFT_NO_REBOUND_CLOSURE_REFUSAL").is_some())
    {
        return out;
    }
    for r in super::wrapper_chains::rebound(&def_body.code, &body, vars, data) {
        let (keeper, name) = (spelled(r.keeper), spelled(r.name));
        out.push(refusal(
            r.line,
            format!(
                "`{name}` cannot be given another closure here: `{keeper}`, from outside the loop, \
                 keeps one made over the closure it holds. Give the new closure a name of its own \
                 (`{name}2 = …`)"
            ),
        ));
    }
    out
}

/// The refusals of definition `d_nr`.
pub(super) fn kept_closure_refusals(data: &Data, d_nr: u32) -> Vec<ReshapeRefusal> {
    let mut out: Vec<ReshapeRefusal> = Vec::new();
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if crate::env_once!(std::env::var_os("LOFT_NO_KEPT_CLOSURE_REFUSAL").is_some())
        || !matches!(def.def_type, DefType::Function)
        || matches!(def_body.code, Value::Null)
        || !builds_a_closure(&def_body.variables)
    {
        return out;
    }
    let vars = &def_body.variables;
    let mut body = Body::default();
    let start = At {
        loops: Vec::new(),
        line: def.position.line,
        in_arm: false,
    };
    body.walk(&def_body.code, &start, data);
    body.captures.retain(|c| !c.at.loops.is_empty());
    if body.captures.is_empty() {
        return out;
    }
    let given = Held::of(&def_body.code, vars);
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

/// Are `a` and `b` one name to the reader of a chain of closures?  A closure bound in another block
/// has a variable of its own (`@FR-B-Scope`), and `@FR-L-CapOnce` asks for a name of its own too, but
/// not of two closures that each hold a record of their own: which one a name stands for is plain.
fn one_name(vars: &Function, a: u16, b: u16) -> bool {
    let (of_a, of_b) = (vars.tp(a).base(), vars.tp(b).base());
    a == b
        || matches!(of_a, Type::Function(..))
            && of_a.is_equal(of_b)
            && vars.written_name(a) == vars.written_name(b)
            && !apart(&of_a.depend(), &of_b.depend())
}

/// Do both name a base, and none in common?
fn apart(a: &[u16], b: &[u16]) -> bool {
    !a.is_empty() && !b.is_empty() && !a.iter().any(|d| b.contains(d))
}

/// Is `v` a local of the compiler's own?  No program writes a name with a space in it (`arm closure
/// n___lambda_f_0`, which holds the closure an arm made).
fn made_here(vars: &Function, v: u16) -> bool {
    let name = vars.name(v);
    name.starts_with("__") || name.contains(' ')
}

/// Why who releases the closure of a captured name is not read off the text.
#[derive(Clone, Copy)]
enum Origin {
    /// The name was given the closure this other name holds.
    Name(u16),
    /// The name keeps the closure it holds on some runs and is given another on the rest.
    Itself,
    /// A parameter was given another closure.
    Caller,
    /// The name may hold a closure written in this function or one a call answered.
    MadeOrAnswered,
}

impl Body<'_> {
    /// The assignments that give the name `x` a value, in the order of the text, each with its place
    /// in it.
    fn binds(&self, x: u16, vars: &Function) -> impl Iterator<Item = (usize, &Value, &At)> {
        self.sets
            .iter()
            .enumerate()
            .filter(move |(_, (t, rhs, _))| {
                one_name(vars, *t, x) && !matches!(rhs.unspan(), Value::Null)
            })
            .map(|(i, (_, rhs, at))| (i, *rhs, at))
    }

    /// `@FR-L-CapName` — The bind that leaves open who releases the closure `x` holds, and the line it is on: `x` is
    /// given the closure another name holds, or it may hold a closure made here or one a call
    /// answered, or the caller's or one of its own.  A closure without captures belongs to nobody.
    fn unowned(&self, x: u16, vars: &Function) -> Option<(u32, Origin)> {
        let (mut made, mut answered) = (false, false);
        for (_, rhs, at) in self.binds(x, vars) {
            let mut seen = HashSet::default();
            let mut leaves = vec![rhs];
            while let Some(leaf) = leaves.pop() {
                match leaf.unspan() {
                    Value::If(_, then, other) => leaves.extend([&**other, &**then]),
                    Value::Block(b) => leaves.extend(b.operators.last()),
                    Value::Insert(ops) => leaves.extend(ops.last()),
                    Value::FnRef(_, u16::MAX, _) | Value::Int(_) | Value::Null => continue,
                    Value::FnRef(..) => made = true,
                    // The compiler's own local for an arm's closure is no name of the program's.
                    Value::Var(y) if made_here(vars, *y) => {
                        if seen.insert(*y) {
                            leaves.extend(self.binds(*y, vars).map(|(_, rhs, _)| rhs));
                        }
                        continue;
                    }
                    Value::Var(y) if *y == x => return Some((at.line, Origin::Itself)),
                    Value::Var(y) => return Some((at.line, Origin::Name(*y))),
                    _ => answered = true,
                }
                if vars.is_argument(x) {
                    return Some((at.line, Origin::Caller));
                }
                if made && answered {
                    return Some((at.line, Origin::MadeOrAnswered));
                }
            }
        }
        None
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

    /// `@FR-L-CapName` — The line where a choice may hand out the closure `x` holds, which another
    /// closure captured: `x`, a second name of its closure, or a call that may answer it, is an arm
    /// of a branch, or it is given to a name that a condition gives another function.  A
    /// parameter's closure is the caller's, and one without captures belongs to nobody.
    fn chosen_after_capture(&self, x: u16, vars: &Function, data: &Data) -> Option<u32> {
        if vars.is_argument(x) || !self.owns_captures(x, vars, &mut HashSet::default()) {
            return None;
        }
        let mut held: HashSet<u16> = HashSet::default();
        held.insert(x);
        loop {
            let before = held.len();
            for (t, rhs, _) in &self.sets {
                if matches!(rhs.unspan(), Value::Var(y) if held.contains(y)) {
                    held.insert(*t);
                }
            }
            if held.len() == before {
                break;
            }
        }
        let arm = self.choices.iter().find(|(choice, _)| {
            let Value::If(_, then, other) = choice else {
                return false;
            };
            hands_out(then, &held, vars, data) || hands_out(other, &held, vars, data)
        });
        let name = || {
            held.iter()
                .filter(|t| **t != x && !made_here(vars, **t))
                .filter_map(|t| {
                    let binds: Vec<_> = self.binds(*t, vars).collect();
                    let mixed = binds.len() > 1 && binds.iter().any(|(_, _, at)| at.in_arm);
                    binds
                        .iter()
                        .find(|(_, rhs, _)| {
                            mixed && matches!(rhs.unspan(), Value::Var(y) if held.contains(y))
                        })
                        .map(|(_, _, at)| at.line)
                })
                .min()
        };
        arm.map(|(_, at)| at.line).or_else(name)
    }

    /// May `x` hold a closure that captured something?
    fn owns_captures(&self, x: u16, vars: &Function, seen: &mut HashSet<u16>) -> bool {
        if vars.is_argument(x) {
            return false;
        }
        if !seen.insert(x) {
            return false;
        }
        let mut leaves: Vec<&Value> = self.binds(x, vars).map(|(_, rhs, _)| rhs).collect();
        while let Some(leaf) = leaves.pop() {
            match leaf.unspan() {
                Value::If(_, then, other) => leaves.extend([&**other, &**then]),
                Value::Block(b) => leaves.extend(b.operators.last()),
                Value::Insert(ops) => leaves.extend(ops.last()),
                Value::FnRef(_, u16::MAX, _) | Value::Int(_) | Value::Null => {}
                Value::Var(y) => {
                    if self.owns_captures(*y, vars, seen) {
                        return true;
                    }
                }
                _ => return true,
            }
        }
        false
    }

    /// The first assignment that gives `c.x` another closure once `c` captured it: one the text
    /// writes after the capture, or one a loop comes back to while the name lives on around it.
    fn rebound_after(&self, c: &Capture, vars: &Function) -> Option<&At> {
        let first = self.binds(c.x, vars).next().map(|(_, _, at)| at);
        self.binds(c.x, vars)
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

/// Where the captured `x` gets a closure of another owner, and the way out.
fn mixed_origin(x: &str, line: u32, origin: Origin, spelled: &dyn Fn(u16) -> String) -> String {
    let two = format!(
        "Give each closure a name of its own and choose inside the closure that calls \
         them (`if … {{ {x}(…) }} else {{ {x}2(…) }}`)"
    );
    match origin {
        Origin::Name(y) => {
            let y = spelled(y);
            format!(
                "line {line} gives it the closure in `{y}`. Capture `{y}` itself, and make \
                 a choice inside the closure that calls it (`if … {{ {y}(…) }} else {{ … }}`)"
            )
        }
        Origin::Itself => format!(
            "line {line} may leave it the closure it held. Give it the other one in a \
             statement of its own (`if … {{ {x} = … }}`)"
        ),
        Origin::Caller => {
            format!("line {line} gives it another closure than the caller's. {two}")
        }
        Origin::MadeOrAnswered => format!(
            "it may hold a closure written here or one a call answered (line {line}). {two}"
        ),
    }
}

/// The names given a closure over the closure in `x` (`record`) beside another one: the name, the
/// line of its second closure, and the refusal.
fn second_closures(
    body: &Body,
    record: u16,
    x: &str,
    vars: &Function,
    spelled: &dyn Fn(u16) -> String,
) -> Vec<(u16, u32, String)> {
    let none = HashSet::default();
    let mut out = Vec::new();
    for (g, rhs, _) in &body.sets {
        if vars.name(*g).starts_with("__")
            || !matches!(vars.tp(*g).base(), Type::Function(..))
            || !hands_on(rhs, record, &none)
        {
            continue;
        }
        let mut binds = body.binds(*g, vars);
        let before = if vars.is_argument(*g) {
            None
        } else {
            binds.next()
        };
        let Some((_, _, at)) = binds.next() else {
            continue;
        };
        let holds = before.is_some_and(|(_, first, _)| hands_on(first, record, &none));
        let g_name = spelled(*g);
        out.push((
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
        ));
    }
    out
}

/// What a choice that hands out the captured closure of `x` is told (`@FR-L-CapName`), the line of
/// the capture included: that may stand further down than the choice.
fn chosen_refusal(
    body: &Body,
    c: &Capture,
    x: &str,
    vars: &Function,
    spelled: &dyn Fn(u16) -> String,
) -> String {
    let made = c.at.line;
    let holder = body
        .named_holder(c.record, vars)
        .filter(|h| *h != c.x)
        .map_or_else(
            || format!("the closure made on line {made}"),
            |h| format!("the closure in `{}`, made on line {made},", spelled(h)),
        );
    format!(
        "`{x}` cannot be handed out by a choice: {holder} captured the closure it holds. Make the \
         choice inside a closure that calls it \
         (`fn(…) {{ if … {{ … }} else {{ {x}(…) }} }}`)"
    )
}

/// `@FR-L-CapOnce` — the refusals of definition `d_nr`: each closure a chain of closures holds
/// has one name, so which record releases it is read off the text.
pub(super) fn rebound_closure_refusals(data: &Data, d_nr: u32) -> Vec<ReshapeRefusal> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if crate::env_once!(std::env::var_os("LOFT_NO_REBOUND_CLOSURE_REFUSAL").is_some())
        || !matches!(def.def_type, DefType::Function)
        || matches!(def_body.code, Value::Null)
        || !builds_a_closure(&def_body.variables)
    {
        return Vec::new();
    }
    let vars = &def_body.variables;
    let mut body = Body::default();
    let start = At {
        loops: Vec::new(),
        line: def.position.line,
        in_arm: false,
    };
    body.walk(&def_body.code, &start, data);
    let spelled = |v: u16| {
        let name = vars.name(v);
        name.split('#').next().unwrap_or(name).to_string()
    };
    let mixed_too = !crate::env_once!(std::env::var_os("LOFT_NO_MIXED_CLOSURE_REFUSAL").is_some());
    let chosen_too =
        !crate::env_once!(std::env::var_os("LOFT_NO_CHOSEN_CAPTURE_REFUSAL").is_some());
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
    let mut mixed = false;
    for c in &body.captures {
        if made_here(vars, c.x) {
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
        } else if mixed_too && let Some((line, origin)) = body.unowned(c.x, vars) {
            let holder = body
                .named_holder(c.record, vars)
                .filter(|h| *h != c.x)
                .map_or_else(
                    || "this closure".to_string(),
                    |h| format!("the closure in `{}`", spelled(h)),
                );
            mixed = true;
            let why = mixed_origin(&x, line, origin, &spelled);
            refuse(
                c.x,
                c.at.line,
                format!("{holder} cannot capture `{x}`: {why}"),
            );
        }
        for (g, line, message) in second_closures(&body, c.record, &x, vars, &spelled) {
            refuse(g, line, message);
        }
        // A closure over a name a choice gave is refused already, and captures every arm of it.
        if chosen_too
            && !mixed
            && let Some(line) = body.chosen_after_capture(c.x, vars, data)
        {
            refuse(c.x, line, chosen_refusal(&body, c, &x, vars, &spelled));
        }
    }
    out
}
