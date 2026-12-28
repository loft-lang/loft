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
        .filter(|(x, ..)| {
            matches!(
                vars.tp(*x).base(),
                Type::Reference(..) | Type::Enum(_, true, _)
            ) || data.type_owns_droppable_anywhere(vars.tp(*x))
        })
        .filter_map(|(x, _, homes)| {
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

/// `@FR-H-Drop`, `@FR-L-CapOwn` — the values of definition `d_nr` that two closures of a pass
/// share past its end and whose release runs a `drop`: the hook has to wait for the last closure,
/// which is a fact of the run, and a copy for each would run it once per copy.
pub(super) fn refusals(data: &Data, d_nr: u32) -> Vec<ReshapeRefusal> {
    let def = data.def(d_nr);
    if !matches!(def.def_type, DefType::Function) || matches!(def.code, Value::Null) {
        return Vec::new();
    }
    let vars = &def.variables;
    shared_captures(&def.code, vars, data)
        .into_iter()
        .filter(|(x, _, homes)| {
            homes.iter().any(|h| h.across_a_loop) && data.type_owns_droppable_anywhere(vars.tp(*x))
        })
        .map(|(x, line, _)| {
            let x = vars.name(x);
            ReshapeRefusal {
                file: def.position.file.to_string(),
                line: if line == 0 { def.position.line } else { line },
                message: format!(
                    "closures made in this loop share `{x}` and are kept after its pass, and \
                     releasing `{x}` runs a `drop`, which has to wait for the last of them — read \
                     what they need of `{x}` into a variable of the loop first, or make them \
                     after the loop"
                ),
            }
        })
        .collect()
}

/// Each local several builds in fields capture, with the line of the first build and where
/// the structs from outside its block are declared.
fn shared_captures(code: &Value, vars: &Function, data: &Data) -> Vec<(u16, u32, Vec<Home>)> {
    if !crate::keys::shared_capture_outlives_block()
        || !(0..vars.count()).any(|v| vars.label(v).starts_with("___clos_"))
    {
        return Vec::new();
    }
    let mut held = Held::default();
    held.walk(code, 0, vars, data);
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
            Some((x, line, homes.collect()))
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
    line: u32,
}

/// What the structs of a frame hold by their closures.
#[derive(Default)]
struct Held {
    /// The struct in whose field each closure record is built.
    hosts: HashMap<u16, u16>,
    captures: Vec<Taken>,
    /// A local handed whole to another.
    moved: Vec<(u16, u16)>,
}

impl Held {
    fn walk(&mut self, n: &Value, line: u32, vars: &Function, data: &Data) {
        let n = n.unspan();
        match n {
            Value::Set(to, rhs) => match rhs.unspan() {
                Value::Var(from) => self.moved.push((*from, *to)),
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
                            self.moved.push((from, to));
                        }
                    }
                    "OpSetDbRef" => {
                        if let (Some(record), Some(local)) = (var(0), var(2)) {
                            self.captures.push(Taken {
                                record,
                                local,
                                line,
                            });
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        let mut line = line;
        n.for_each_child(&mut |c| {
            if let Value::Line(l) = c.unspan() {
                line = *l;
            }
            self.walk(c, line, vars, data);
        });
    }

    /// The structs that may hold a closure over `x`, by a build or by a move.
    fn holders(&self, x: u16) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        let built = self.captures.iter().filter(|c| c.local == x);
        for h in built.filter_map(|c| self.hosts.get(&c.record)) {
            if !out.contains(h) {
                out.push(*h);
            }
        }
        let mut i = 0;
        while i < out.len() {
            let h = out[i];
            for (_, to) in self.moved.iter().filter(|(from, _)| *from == h) {
                if !out.contains(to) {
                    out.push(*to);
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
    match n {
        Value::Block(b) | Value::Loop(b) => Some(&b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    }
}

/// Declare each local of `lifts` ahead of statement `at` of list `list`, both as [`Places`]
/// numbers them.
fn declare(n: &mut Value, lifts: &[(usize, usize, u16)], lists: &mut usize) {
    let n = n.unspan_mut();
    let own = statements(n).is_some().then(|| {
        *lists += 1;
        *lists
    });
    n.for_each_child_mut(&mut |c| declare(c, lifts, lists));
    let ops = match n {
        Value::Block(b) | Value::Loop(b) => &mut b.operators,
        Value::Insert(ops) => ops,
        _ => return,
    };
    for &(_, at, x) in lifts.iter().filter(|l| Some(l.0) == own) {
        ops.insert(at, v_set(x, Value::Null));
    }
}
