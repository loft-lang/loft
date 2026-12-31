// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#2961, `@FR-L-CapOwn` — a vector local a closure captures in a loop has ONE backing.
//!
//! Every vector literal mints a backing local of its own, so a captured local bound again on
//! some paths (`x = [k]; for … { if c { x = [i]; } g = fn(q) { q + x[0] }; … }`) names one of
//! two, and which one a leaving closure captured is a fact of the run.  Here the later literals
//! fill the first one's backing instead: the local names that one on every path, and the
//! releases the frame places around the closure (`closure_keep`, `leaving_exit`) are decided by
//! the text alone.
//!
//! Only where every such bind lies AHEAD of every build that captures the local: a bind after a
//! build leaves the captured elements to the closure, which still reads them.
//!
//! loft#3002 — and a struct local two structs' closures share lives as long as those structs
//! ([`live_as_long_as_the_holders`]).  Neither closure can own the value alone, so the frame
//! releases it; at the end of the block that made it, the structs of an outer block still read it.

use super::backings::literal_backing_of;
use super::pass_handover::built_for;
use super::reshape_refusals::ReshapeRefusal;
use crate::data::{Data, DefType, Deps, Type, Value, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::parser::collections::rename_var;
use crate::variables::Function;

/// Give each vector local captured in a loop one backing, where its binds allow it.
pub(super) fn one_backing_per_capture(code: &mut Value, vars: &mut Function, data: &Data) {
    if !crate::keys::captured_vector_one_backing() {
        return;
    }
    let mut found = Found::default();
    found.walk(code, vars, data, 0);
    let mut locals: Vec<u16> = found.built.keys().copied().collect();
    locals.sort_unstable();
    for x in locals {
        let (first_build, in_loop) = found.built[&x];
        let Some(binds) = found.binds.get(&x) else {
            continue;
        };
        let home = binds[0].0;
        let others: HashSet<u16> = binds.iter().map(|b| b.0).filter(|b| *b != home).collect();
        if !in_loop
            || others.is_empty()
            || found.bound_otherwise.contains(&x)
            || binds.iter().any(|&(_, at, _)| at > first_build)
            // The home lives where the first bind stands, which must hold every pass.
            || binds[0].2 != 0
            || names_another(vars, x, home, &others)
        {
            continue;
        }
        for &b in &others {
            rename_var(code, b, home);
        }
        let tp = vars.tp(x).with_deps(&Deps::frame1(home));
        vars.set_type(x, tp);
    }
}

/// Does a local the program declared, beside `x`, view it or one of its backings?  It would read
/// the elements of the later literal where it named those of the one before.
fn names_another(vars: &Function, x: u16, home: u16, others: &HashSet<u16>) -> bool {
    (0..vars.count()).any(|v| {
        v != x
            && !vars.is_compiler_generated(v)
            && vars
                .tp(v)
                .depend()
                .iter()
                .any(|d| *d == x || *d == home || others.contains(d))
    })
}

/// Where the body binds and captures its vector locals, in the order of the text.
#[derive(Default)]
struct Found {
    at: usize,
    /// Per local: each literal bind, `(backing, position, loop depth)`.
    binds: HashMap<u16, Vec<(u16, usize, usize)>>,
    /// Locals bound to a value that is no literal of their own.
    bound_otherwise: HashSet<u16>,
    /// Per captured local: the first build that captures it, and whether one lies in a loop.
    built: HashMap<u16, (usize, bool)>,
}

impl Found {
    fn walk(&mut self, n: &Value, vars: &Function, data: &Data, depth: usize) {
        self.at += 1;
        match n.unspan() {
            Value::Loop(bl) => {
                for op in &bl.operators {
                    self.walk(op, vars, data, depth + 1);
                }
            }
            Value::Set(x, rhs) => {
                if let Some(b) = literal_backing_of(rhs, vars, data) {
                    self.binds.entry(*x).or_default().push((b, self.at, depth));
                } else if !matches!(rhs.unspan(), Value::Null) {
                    self.bound_otherwise.insert(*x);
                }
                self.walk(rhs, vars, data, depth);
            }
            Value::Call(d, args) => {
                if *d == data.def_nr("OpSetDbRef")
                    && let (Some(Value::Var(r)), Some(Value::Var(x))) = (
                        args.first().map(Value::unspan),
                        args.get(2).map(Value::unspan),
                    )
                    && vars.label(*r).starts_with("___clos_")
                {
                    let e = self.built.entry(*x).or_insert((self.at, false));
                    e.1 |= depth > 0;
                }
                for a in args {
                    self.walk(a, vars, data, depth);
                }
            }
            other => other.for_each_child(&mut |c| self.walk(c, vars, data, depth)),
        }
    }
}

/// loft#3002, `@FR-L-CapOwn` — a struct local that the closures of several structs capture is
/// declared where the first of those structs is, so the frame's release of it comes after theirs.
///
/// Not across a loop: a struct from outside it keeps closures of one pass, and `pass_handover`
/// says what each of them reads.
pub(super) fn live_as_long_as_the_holders(code: &mut Value, vars: &Function, data: &Data) {
    let mut lifts: Vec<(usize, usize, u16)> = shared_captures(code, vars, data)
        .into_iter()
        // A vector's store has a backing local, which the frame declares: only the hooks of its
        // elements go by its own name.
        .filter(|Shared { x, .. }| {
            matches!(
                vars.tp(*x).base(),
                Type::Reference(..) | Type::Enum(_, true, _)
            ) || data.type_owns_droppable_anywhere(vars.tp(*x))
        })
        .filter_map(|Shared { x, homes, .. }| {
            let first = homes.iter().filter(|h| !h.across_a_loop);
            let home = first.min_by_key(|h| (h.depth, h.at))?;
            Some((home.list, home.at, x))
        })
        .collect();
    // The later ones of a list first: each place counts the statements the text has.
    lifts.sort_unstable_by(|a, b| b.cmp(a));
    if !lifts.is_empty() {
        declare(code, &lifts, &mut 0);
    }
}

/// The values of definition `d_nr` that two closures of a pass share past its end, and that no copy
/// for each can stand for.
///
/// `@FR-L-CapOwn` — in two structs, where a closure writes the value: the other one has to see the
/// write, and which of the two reads the value last is a fact of the run.  `@FR-H-Drop` — where
/// releasing the value runs a `drop`: the hook has to wait for the last of them, and would run once
/// per copy.
pub(super) fn refusals(data: &Data, d_nr: u32) -> Vec<ReshapeRefusal> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !matches!(def.def_type, DefType::Function) || matches!(def_body.code, Value::Null) {
        return Vec::new();
    }
    let vars = &def_body.variables;
    shared_captures(&def_body.code, vars, data)
        .into_iter()
        .filter_map(|s| {
            let x = vars.name(s.x);
            let kept = s.homes.iter().any(|h| h.across_a_loop);
            let message = if kept && data.type_owns_droppable_anywhere(vars.tp(s.x)) {
                format!(
                    "closures made in this loop share `{x}` and are kept after its pass, and \
                     releasing `{x}` runs a `drop`, which has to wait for the last of them — read \
                     what they need of `{x}` into a variable of the loop first, or make them \
                     after the loop"
                )
            } else if s.written_by_one {
                format!(
                    "closures made in this loop share `{x}`, one of them writes it, and they are \
                     kept after its pass in two structs — give one of them a value of its own, or \
                     make `{x}` before the loop"
                )
            } else {
                return None;
            };
            Some(ReshapeRefusal {
                file: def.position.file.to_string(),
                line: if s.line == 0 {
                    def.position.line
                } else {
                    s.line
                },
                message,
            })
        })
        .collect()
}

/// A local that several closures kept in structs capture.
struct Shared {
    x: u16,
    /// The line of the first build.
    line: u32,
    /// Where the structs from outside its block are declared.
    homes: Vec<Home>,
    /// May two structs from outside the pass each hold a closure of it, one of which writes it?
    written_by_one: bool,
}

fn shared_captures(code: &Value, vars: &Function, data: &Data) -> Vec<Shared> {
    if !crate::keys::shared_capture_outlives_block()
        || !(0..vars.count()).any(|v| vars.label(v).starts_with("___clos_"))
    {
        return Vec::new();
    }
    let mut held = Held::default();
    held.walk(code, 0, &[], vars, data);
    held.captures.retain(|c| held.hosts.contains_key(&c.record));
    let mut shared: Vec<(u16, u32)> = Vec::new();
    for c in &held.captures {
        if held.captures.iter().filter(|o| o.local == c.local).count() > 1
            && shared.iter().all(|s| s.0 != c.local)
            && !vars.is_argument(c.local)
        {
            shared.push((c.local, c.line));
        }
    }
    if shared.is_empty() {
        return Vec::new();
    }
    let mut places = Places::default();
    places.walk(code);
    shared
        .into_iter()
        .filter_map(|(x, line)| {
            let made = places.of.get(&x)?;
            let holders = held.holders(x);
            let homes = holders
                .iter()
                .filter_map(|h| outside(places.of.get(h)?, made));
            Some(Shared {
                x,
                line,
                homes: homes.collect(),
                written_by_one: held.written_by_one(x, made, &places, vars, data),
            })
        })
        .collect()
}

/// Where a holder is declared outside the block that made the value it holds.
struct Home {
    /// How many lists lie around the one it is declared in, that list, and the statement in it.
    depth: usize,
    list: usize,
    at: usize,
    across_a_loop: bool,
}

/// The place of the holder declared at `holder`, where it lies outside the block of `made`.
fn outside(holder: &[Step], made: &[Step]) -> Option<Home> {
    let (own, around) = holder.split_last()?;
    let depth = around.len();
    let inside = made.get(depth + 1..)?;
    (made[depth].list == own.list && !inside.is_empty()).then(|| Home {
        depth,
        list: own.list,
        at: own.at,
        across_a_loop: inside.iter().any(|s| s.of_loop),
    })
}

/// A closure record's build takes a local.
struct Taken {
    record: u16,
    local: u16,
    /// The offset of the slot the closure reads it from.
    slot: i32,
    line: u32,
    /// The loops and the arms around the build, the outermost first.
    around: Vec<Around>,
}

/// A loop, or one arm of a branch, by its number in the text.
#[derive(Clone, PartialEq)]
enum Around {
    Loop(usize),
    Arm(usize, bool),
}

/// How many loops lie around both places.
fn loops_around_both(a: &[Around], b: &[Around]) -> usize {
    let same = a.iter().zip(b).take_while(|(p, q)| p == q);
    same.filter(|(p, _)| matches!(p, Around::Loop(_))).count()
}

/// Can one pass of the `loops` loops around the value they capture run both builds?  Opposite arms
/// of a branch need two, which a loop inside those makes.
fn in_one_pass(a: &Taken, b: &Taken, loops: usize) -> bool {
    let inner = loops_around_both(&a.around, &b.around) > loops;
    let same = a.around.iter().zip(&b.around);
    let at = same.take_while(|(p, q)| p == q).count();
    let apart = matches!(
        (a.around.get(at), b.around.get(at)),
        (Some(Around::Arm(p, _)), Some(Around::Arm(q, _))) if p == q
    );
    inner || !apart
}

/// A local handed whole to another, and the loops and arms around that.
struct Moved {
    from: u16,
    to: u16,
    around: Vec<Around>,
}

/// What the structs of a frame hold by their closures.
#[derive(Default)]
struct Held {
    /// The struct in whose field each closure record is built.
    hosts: HashMap<u16, u16>,
    /// The lambda each closure record is built for.
    lambdas: HashMap<u16, u32>,
    captures: Vec<Taken>,
    /// A local handed whole to another.
    moved: Vec<Moved>,
    /// How many loops and branches the walk has met.
    met: usize,
}

impl Held {
    fn walk(&mut self, n: &Value, line: u32, around: &[Around], vars: &Function, data: &Data) {
        let n = n.unspan();
        if let Value::If(test, a, b) = n {
            self.met += 1;
            let nr = self.met;
            self.walk(test, line, around, vars, data);
            self.walk(
                a,
                line,
                &[around, &[Around::Arm(nr, true)]].concat(),
                vars,
                data,
            );
            self.walk(
                b,
                line,
                &[around, &[Around::Arm(nr, false)]].concat(),
                vars,
                data,
            );
            return;
        }
        match n {
            Value::Block(b) => {
                if let Some((record, lambda)) = built_for(b, vars) {
                    self.lambdas.insert(record, lambda);
                }
            }
            Value::Set(to, rhs) => match rhs.unspan() {
                Value::Var(from) => self.moved(*from, *to, around),
                Value::Call(d, args) if data.def(*d).name() == "OpChildRec" => {
                    if let Some(h) = args.first().and_then(Value::base_var) {
                        self.hosts.insert(*to, h);
                    }
                }
                _ => {}
            },
            Value::Call(d, args) => {
                let var = |i: usize| match args.get(i).map(Value::unspan) {
                    Some(Value::Var(v)) => Some(*v),
                    _ => None,
                };
                match data.def(*d).name() {
                    "OpCopyRecord" => {
                        if let (Some(from), Some(to)) = (var(0), var(1)) {
                            self.moved(from, to, around);
                        }
                    }
                    "OpSetDbRef" => {
                        if let (Some(record), Some(Value::Int(slot)), Some(local)) =
                            (var(0), args.get(1).map(Value::unspan), var(2))
                        {
                            self.captures.push(Taken {
                                record,
                                local,
                                slot: *slot,
                                line,
                                around: around.to_vec(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        let inner = matches!(n, Value::Loop(_)).then(|| {
            self.met += 1;
            [around, &[Around::Loop(self.met)]].concat()
        });
        let around = inner.as_deref().unwrap_or(around);
        let mut line = line;
        n.for_each_child(&mut |c| {
            if let Value::Line(l) = c.unspan() {
                line = *l;
            }
            self.walk(c, line, around, vars, data);
        });
    }

    fn moved(&mut self, from: u16, to: u16, around: &[Around]) {
        let around = around.to_vec();
        self.moved.push(Moved { from, to, around });
    }

    /// The structs that may hold a closure over `x`, by a build or by a move.
    fn holders(&self, x: u16) -> Vec<u16> {
        self.holders_of(self.captures.iter().filter(|c| c.local == x), |_| true)
    }

    /// May two structs from outside the pass that made `x` each hold a closure over it, one of
    /// which writes it?
    fn written_by_one(
        &self,
        x: u16,
        made: &[Step],
        places: &Places,
        vars: &Function,
        data: &Data,
    ) -> bool {
        let loops = made.iter().filter(|s| s.of_loop).count();
        let kept = |h: &u16| {
            !vars.is_compiler_generated(*h)
                && places
                    .of
                    .get(h)
                    .and_then(|p| outside(p, made))
                    .is_some_and(|h| h.across_a_loop)
        };
        let writes = |c: &Taken| {
            let lambda = self.lambdas.get(&c.record);
            lambda.is_none_or(|&l| crate::use_analysis::writes_captured(data, l, c.slot))
        };
        let built: Vec<&Taken> = self.captures.iter().filter(|c| c.local == x).collect();
        built.iter().enumerate().any(|(i, a)| {
            built[i + 1..].iter().any(|b| {
                let held = self.holders_of([*a, *b].into_iter(), |m| {
                    // Moved after the loop, it is the one closure the passes left.
                    loops_around_both(&a.around, &m.around) >= loops
                });
                in_one_pass(a, b, loops)
                    && held.iter().filter(|h| kept(h)).count() > 1
                    && (writes(a) || writes(b))
            })
        })
    }

    /// The structs that may hold one of the closures `built`, by the moves `counts` takes.
    fn holders_of<'a>(
        &self,
        built: impl Iterator<Item = &'a Taken>,
        counts: impl Fn(&Moved) -> bool,
    ) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        for h in built.filter_map(|c| self.hosts.get(&c.record)) {
            if !out.contains(h) {
                out.push(*h);
            }
        }
        let mut i = 0;
        while i < out.len() {
            let h = out[i];
            for m in self.moved.iter().filter(|m| m.from == h && counts(m)) {
                if !out.contains(&m.to) {
                    out.push(m.to);
                }
            }
            i += 1;
        }
        out
    }
}

/// One list of statements around a statement: its number in the text, the statement in it, and
/// whether it is the body of a loop.
#[derive(Clone)]
struct Step {
    list: usize,
    at: usize,
    of_loop: bool,
}

/// Where the text first binds each local: the lists around it, the outermost first.
#[derive(Default)]
struct Places {
    lists: usize,
    around: Vec<Step>,
    of: HashMap<u16, Vec<Step>>,
}

impl Places {
    fn walk(&mut self, n: &Value) {
        let n = n.unspan();
        if let Value::Set(x, _) = n
            && !self.of.contains_key(x)
        {
            self.of.insert(*x, self.around.clone());
        }
        let Some(ops) = statements(n) else {
            n.for_each_child(&mut |c| self.walk(c));
            return;
        };
        self.lists += 1;
        self.around.push(Step {
            list: self.lists,
            at: 0,
            of_loop: matches!(n, Value::Loop(_)),
        });
        for (at, op) in ops.iter().enumerate() {
            if let Some(own) = self.around.last_mut() {
                own.at = at;
            }
            self.walk(op);
        }
        self.around.pop();
    }
}

fn statements(n: &Value) -> Option<&Vec<Value>> {
    match n.unspan() {
        Value::Block(b) | Value::Loop(b) => Some(&b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    }
}

/// Declare each local of `early` ahead of statement `at` of list `list`, both as [`Places`]
/// numbers them.
fn declare(n: &mut Value, early: &[(usize, usize, u16)], lists: &mut usize) {
    let n = n.unspan_mut();
    let own = statements(n).is_some().then(|| {
        *lists += 1;
        *lists
    });
    n.for_each_child_mut(&mut |c| declare(c, early, lists));
    let ops = match n {
        Value::Block(b) | Value::Loop(b) => &mut b.operators,
        Value::Insert(ops) => ops,
        _ => return,
    };
    for &(_, at, x) in early.iter().filter(|e| Some(e.0) == own) {
        ops.insert(at, v_set(x, Value::Null));
    }
}
