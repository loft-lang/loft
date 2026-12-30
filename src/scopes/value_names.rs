// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#2929, `@FR-L-CapOne`, `@FR-L-CapRebind` — a captured fn local bound again is a second value.
//!
//! `f = made(1); g = fn() { f() }; f = made(2); h = fn() { f() }`: the two records hold two
//! closures, and the rules pick an owner for each.  Every analysis after this one names a closure
//! by the local that holds it, so the two read as one closure two records adopt: freed twice, or
//! left to an owner that has only the other.  So where two values of one local are captured and no
//! read can see both, the later one gets a variable of its own, under the same name.  A value no
//! record captured stays with the local, whose rebinds the other passes release.
//!
//! A split variable is declared where it is first set, so a group is split off only where one
//! statement list holds every mention of it and begins with its set.  Any other group keeps the
//! local, as before.  `LOFT_NO_VALUE_NAMES=1` splits none.

use crate::data::{Data, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// More sets than this in one body leave the local as it is: the reaching sets are one word.
const MOST_SETS: usize = 63;

/// Give each captured value of a fn local a variable of its own, where no read sees two of them.
pub(super) fn one_name_per_value(code: &mut Value, vars: &mut Function, data: &Data) {
    if crate::env_once!(std::env::var_os("LOFT_NO_VALUE_NAMES").is_some()) {
        return;
    }
    let build = data.def_nr("OpFnRefClosure");
    for f in 0..vars.count() {
        if vars.is_captured(f)
            && !vars.is_argument(f)
            && matches!(vars.tp(f).base(), Type::Function(..))
            && !(0..vars.count()).any(|v| vars.tp(v).depend().contains(&f))
        {
            split(code, f, vars, &|d, args| by_build(d, args, build), false);
        }
    }
}

/// The argument of a call that hands a record the closure of a local.
type Captures<'a> = &'a dyn Fn(u32, &[Value]) -> Vec<usize>;

fn by_build(d: u32, args: &[Value], build: u32) -> Vec<usize> {
    if d == build && !args.is_empty() {
        vec![0]
    } else {
        Vec::new()
    }
}

/// Give every value of fn local `f` a variable of its own, where no read sees two of them and
/// `captures` names an argument one of them is: a closure a call makes over it is a record too.
pub(super) fn one_name_per_wrapped(
    code: &mut Value,
    f: u16,
    vars: &mut Function,
    captures: Captures,
) {
    if !(0..vars.count()).any(|v| vars.tp(v).depend().contains(&f)) {
        split(code, f, vars, captures, true);
    }
}

fn addr(n: &Value) -> usize {
    std::ptr::from_ref(n) as usize
}

fn split(code: &mut Value, f: u16, vars: &mut Function, build: Captures, all: bool) {
    let mut sets: Vec<usize> = Vec::new();
    code.walk(&mut |n| {
        if matches!(n, Value::Set(x, _) if *x == f) {
            sets.push(addr(n));
        }
    });
    if sets.len() < 2 || sets.len() > MOST_SETS {
        return;
    }
    let mut flow = Reach {
        f,
        build,
        of: sets.iter().enumerate().map(|(i, a)| (*a, i)).collect(),
        reads: HashMap::default(),
        captures: HashSet::default(),
        loops: Vec::new(),
    };
    flow.step(code, 0);
    // The sets a read may see are one value; a read before any set is the first's.
    let mut root: Vec<usize> = (0..sets.len()).collect();
    for seen in flow.reads.values() {
        let mut members = (0..sets.len()).filter(|i| seen & (1 << i) != 0);
        let first = members.next().unwrap_or(0);
        for m in members {
            let (a, b) = (find(&root, first), find(&root, m));
            root[a.max(b)] = a.min(b);
        }
    }
    let group = |seen: u64| find(&root, (seen.trailing_zeros() as usize).min(sets.len() - 1));
    let kept = find(&root, 0);
    let mut groups: Vec<HashSet<usize>> = Vec::new();
    for g in (0..sets.len()).filter(|&g| find(&root, g) == g) {
        let mut mentions: HashSet<usize> = (0..sets.len())
            .filter(|&i| find(&root, i) == g)
            .map(|i| sets[i])
            .collect();
        let reads = flow.reads.iter().filter(|(_, seen)| {
            if **seen == 0 {
                g == kept
            } else {
                group(**seen) == g
            }
        });
        mentions.extend(reads.map(|(a, _)| *a));
        if all || mentions.iter().any(|a| flow.captures.contains(a)) {
            groups.push(mentions);
        }
    }
    if all && flow.captures.is_empty() {
        return;
    }
    // One captured value is what the name stands for already: only a second one confuses.  The
    // first keeps the local, with every value no record holds.
    let mut renamed: HashMap<usize, u16> = HashMap::default();
    for mentions in groups.into_iter().skip(1) {
        if begins_its_list(code, &mentions) {
            let own = vars.copy_variable(f);
            if !all {
                vars.set_captured(own);
            }
            renamed.extend(mentions.into_iter().map(|a| (a, own)));
        }
    }
    if !renamed.is_empty() {
        rename(code, &renamed);
    }
}

fn find(root: &[usize], mut i: usize) -> usize {
    while root[i] != i {
        i = root[i];
    }
    i
}

/// Name the mentions of `renamed` by their own variable; the tree keeps its shape.
fn rename(n: &mut Value, renamed: &HashMap<usize, u16>) {
    let n = n.unspan_mut();
    if let Some(own) = renamed.get(&addr(n)) {
        match n {
            Value::Set(x, _) | Value::Var(x) | Value::CallRef(x, _) | Value::FnRefDnr(x) => {
                *x = *own;
            }
            _ => {}
        }
    }
    n.for_each_child_mut(&mut |c| rename(c, renamed));
}

/// Does the innermost statement list that holds every one of `mentions` set the local in the first
/// statement that has one?
fn begins_its_list(n: &Value, mentions: &HashSet<usize>) -> bool {
    let holds = |n: &Value| n.any_node(&mut |m| mentions.contains(&addr(m)));
    let list = |ops: &[Value]| {
        let mut with = ops.iter().filter(|op| holds(op));
        match (with.next(), with.next()) {
            (Some(one), None) if !mentions.contains(&addr(one.unspan())) => {
                begins_its_list(one, mentions)
            }
            (Some(first), _) => {
                matches!(first.unspan(), Value::Set(..)) && mentions.contains(&addr(first.unspan()))
            }
            _ => false,
        }
    };
    match n {
        Value::Span(s) => begins_its_list(&s.1, mentions),
        Value::Block(b) | Value::Loop(b) => list(&b.operators),
        Value::Insert(ops) => list(ops),
        _ if mentions.contains(&addr(n)) => false,
        _ => {
            let mut with = Vec::new();
            n.for_each_child(&mut |c| {
                if holds(c) {
                    with.push(begins_its_list(c, mentions));
                }
            });
            matches!(with.as_slice(), [true])
        }
    }
}

/// The sets that reach each read of `f`, as one bit per set.
struct Reach<'a> {
    f: u16,
    build: Captures<'a>,
    of: HashMap<usize, usize>,
    reads: HashMap<usize, u64>,
    /// The reads that hand the closure to a record.
    captures: HashSet<usize>,
    /// Per enclosing loop: what a `break` and a `continue` of it carry.
    loops: Vec<(u64, u64)>,
}

impl Reach<'_> {
    fn read(&mut self, n: &Value, now: u64) {
        *self.reads.entry(addr(n)).or_insert(0) |= now;
    }

    /// The sets that may have given `f` its value after `n`, from those before it.
    fn step(&mut self, n: &Value, now: u64) -> u64 {
        match n {
            Value::Set(x, v) if *x == self.f => {
                self.step(v, now);
                1 << self.of[&addr(n)]
            }
            Value::Var(x) | Value::FnRefDnr(x) if *x == self.f => {
                self.read(n, now);
                now
            }
            Value::CallRef(x, args) => {
                let now = args.iter().fold(now, |s, a| self.step(a, s));
                if *x == self.f {
                    self.read(n, now);
                }
                now
            }
            Value::If(c, t, e) => {
                let now = self.step(c, now);
                self.step(t, now) | self.step(e, now)
            }
            Value::Loop(b) => {
                self.loops.push((0, 0));
                let mut start = now;
                loop {
                    let end = b.operators.iter().fold(start, |s, op| self.step(op, s));
                    let next = start | end | self.loops.last().map_or(0, |l| l.1);
                    if next == start {
                        break;
                    }
                    start = next;
                }
                self.loops.pop().map_or(0, |l| l.0)
            }
            Value::Break(k) | Value::Continue(k) => {
                let at = self.loops.len().checked_sub(1 + usize::from(*k));
                if let Some(l) = at.and_then(|at| self.loops.get_mut(at)) {
                    if matches!(n, Value::Break(_)) {
                        l.0 |= now;
                    } else {
                        l.1 |= now;
                    }
                }
                0
            }
            Value::Return(v) => {
                self.step(v, now);
                0
            }
            Value::Call(d, args) => {
                for at in (self.build)(*d, args) {
                    if let Some(a) = args.get(at).map(Value::unspan)
                        && matches!(a, Value::Var(x) if *x == self.f)
                    {
                        self.captures.insert(addr(a));
                    }
                }
                args.iter().fold(now, |s, a| self.step(a, s))
            }
            // Arms that run beside one another: a read in one may see a set in another.
            Value::Parallel(arms) => {
                let all = arms.iter().fold(now, |s, a| s | self.step(a, s));
                arms.iter().fold(all, |s, a| s | self.step(a, s))
            }
            _ => {
                let mut now = now;
                n.for_each_child(&mut |c| now = self.step(c, now));
                now
            }
        }
    }
}
