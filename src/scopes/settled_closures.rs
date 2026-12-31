// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` (loft#3622) — the frames where the text says which name owns each closure.
//!
//! `a = if c { f } else { made(1) }; a = made(2)`: `a` holds `f`'s closure on one path and one of
//! its own on the other, so what the second assignment displaces is not `a`'s to release.  The
//! parser gives each closure a call makes for such a name one of its own (`arm closure …`,
//! `Parser::name_arm_closures`).  Then every closure has one OWNER, which ends with the function or
//! at its own next assignment, and the other names, the BORROWERS, release nothing.  No store is
//! compared.
//!
//! Every other frame keeps what it had: the names go again (`held_answer`), and its releases are
//! decided as before.  `LOFT_NO_SETTLED_CLOSURES=1` settles none.

use super::closure_keep::{Lent, branch_results, fresh_closure, records_move};
use crate::data::{Data, Type, Value, v_block, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// The names of a settled frame.
pub(crate) struct Settled {
    pub(super) owners: HashSet<u16>,
    pub(super) borrowers: HashSet<u16>,
    /// The owners the parser named, whose one bind is where the closure is made.
    sites: Vec<u16>,
    /// The names that give no other one a closure, each with the sites it borrows from.
    ends: HashMap<u16, Vec<u16>>,
    /// The records of the closures written in the frame, and the literals that move with each.
    pub(super) records: Vec<u16>,
    pub(super) backings: HashMap<u16, Vec<u16>>,
}

/// Settle the frame of `d_nr` where its text tells every owner: each name the parser gave a closure
/// is declared for the whole function, since its closure lives past a loop's pass.
pub(super) fn settle(data: &mut Data, d_nr: u32) -> bool {
    fn undeclare(n: &mut Value, sites: &[u16]) {
        if let Value::Block(b) | Value::Loop(b) = n.unspan_mut() {
            b.operators.retain(|op| !declares(op, sites));
        } else if let Value::Insert(ops) = n.unspan_mut() {
            ops.retain(|op| !declares(op, sites));
        }
        n.for_each_child_mut(&mut |c| undeclare(c, sites));
    }
    fn declares(op: &Value, sites: &[u16]) -> bool {
        matches!(op.unspan(), Value::Set(v, none) if sites.contains(v) && matches!(none.unspan(), Value::Null))
    }
    let def = data.def(d_nr);
    let Some(known) = settled(data, def.variables(), &def.code) else {
        return false;
    };
    let code = &mut data.definitions[d_nr as usize].code;
    undeclare(code, &known.sites);
    let tps: HashMap<u16, Type> = {
        let vars = &data.definitions[d_nr as usize].variables;
        known
            .ends
            .keys()
            .map(|&x| (x, vars.tp(x).clone()))
            .collect()
    };
    let code = &mut data.definitions[d_nr as usize].code;
    end_displaced(code, &known.ends, &tps);
    if let Value::Block(body) = code.unspan_mut() {
        let first = known.sites.iter().map(|&n| v_set(n, Value::Null));
        body.operators.splice(0..0, first);
    }
    true
}

/// `a = v` lets go of each closure `a` borrowed from a name the parser gave it, once `v` is made:
/// that name is set to null in each arm of `v` that does not answer it.  So a displaced closure is
/// released, and its drop hooks run, where the assignment displaces it.
fn end_displaced(n: &mut Value, ends: &HashMap<u16, Vec<u16>>, tps: &HashMap<u16, Type>) {
    fn arms(v: &mut Value, sites: &[u16], tp: &Type) {
        let own = site_name(v);
        match v.unspan_mut() {
            Value::If(_, t, e) => {
                arms(t, sites, tp);
                arms(e, sites, tp);
                return;
            }
            Value::Block(b) if own.is_none() && b.name != "fn_ref_with_closure" => {
                if let Some(last) = b.operators.last_mut() {
                    arms(last, sites, tp);
                }
                return;
            }
            _ => {}
        }
        let lets_go = |except: Option<u16>| {
            sites
                .iter()
                .filter(move |&&s| Some(s) != except)
                .map(|&s| v_set(s, Value::Null))
        };
        if own.is_some()
            && let Value::Block(b) = v.unspan_mut()
        {
            b.operators.splice(1..1, lets_go(own));
            return;
        }
        let answer = std::mem::replace(v, Value::Null);
        let mut ops: Vec<Value> = lets_go(None).collect();
        ops.push(answer);
        *v = v_block(ops, tp.clone(), "arm closure ends");
    }
    if let Value::Set(x, value) = n
        && !matches!(value.unspan(), Value::Null)
        && let Some(sites) = ends.get(x)
    {
        arms(value, sites, &tps[x]);
    }
    n.for_each_child_mut(&mut |c| end_displaced(c, ends, tps));
}

/// The names the parser gave a closure in an arm that no code mentions any more
/// (`held_answer::answer_in_place`): they hold nothing, and no release has to ask them.
pub(super) fn folded_names(vars: &Function, code: &Value) -> HashSet<u16> {
    let mut named: HashSet<u16> = (0..vars.count())
        .filter(|&v| {
            matches!(vars.tp(v).base(), Type::Function(..))
                && vars.name(v).starts_with("arm closure")
        })
        .collect();
    if !named.is_empty() {
        code.walk(&mut |n| {
            if let Value::Set(v, _)
            | Value::Var(v)
            | Value::CallRef(v, _)
            | Value::FnRef(_, v, _)
            | Value::FnRefDnr(v) = n.unspan()
            {
                named.remove(v);
            }
        });
    }
    named
}

/// The one name a block binds and answers, as the parser names an arm's closure.
fn site_name(v: &Value) -> Option<u16> {
    let Value::Block(b) = v.unspan() else {
        return None;
    };
    let [bind, .., answer] = b.operators.as_slice() else {
        return None;
    };
    match (bind.unspan(), answer.unspan()) {
        (Value::Set(n, _), Value::Var(w)) if n == w && b.name == "arm closure" => Some(*n),
        _ => None,
    }
}

#[derive(Default)]
struct Facts {
    /// The binds of each fn local that give it something: how many make a closure.
    made: HashMap<u16, usize>,
    /// `(taker, giver)` for each arm of a bind that gives another local's closure.
    lent: Vec<(u16, u16)>,
    /// The locals bound inside a loop, and those bound where the whole function sees them.
    in_loop: HashSet<u16>,
    outermost: HashSet<u16>,
    /// The names the parser gave a closure where it is made.
    sites: HashSet<u16>,
    /// A local one bind gives a name's closure on one path and a call's on another.
    mixed: HashSet<u16>,
    binds: HashMap<u16, usize>,
    /// How often a fn local is read as a value, and how many of those reads are a bind or lend it
    /// to a function that only calls it.
    reads: usize,
    placed: usize,
    /// Is a closure written in the function?
    builds: bool,
    unknown: bool,
}

/// The owners and borrowers of the frame, or `None` where the text does not tell for every closure.
pub(crate) fn settled(data: &Data, vars: &Function, code: &Value) -> Option<Settled> {
    if crate::env_once!(crate::keys::env_set("LOFT_NO_SETTLED_CLOSURES")) {
        return None;
    }
    let is_fn = |v: u16| matches!(vars.tp(v).base(), Type::Function(..));
    let mut f = Facts::default();
    // Cheap first: most frames have no bind that mixes the two.
    code.walk(&mut |n| {
        if let Value::Set(x, value) = n
            && is_fn(*x)
            && !matches!(value.unspan(), Value::Null)
        {
            *f.binds.entry(*x).or_default() += 1;
            let mut tails = Vec::new();
            branch_results(value, &mut tails);
            let mut names = HashSet::default();
            sites_in(value, &mut names);
            let given =
                |t: &&Value| matches!(t.unspan(), Value::Var(w) if w != x && !names.contains(w));
            if !names.is_empty() && tails.iter().any(given) {
                f.mixed.insert(*x);
            }
            f.sites.extend(names);
        }
    });
    if !f.mixed.iter().any(|x| f.binds[x] > 1) {
        return None;
    }
    let lent = Lent::new(data, vars);
    facts(code, false, true, data, vars, &lent, &mut f);
    if let Value::Block(b) = code.unspan()
        && matches!(b.operators.last().map(Value::unspan), Some(Value::Var(v)) if is_fn(*v))
    {
        return None;
    }
    if f.unknown || f.reads != f.placed {
        return None;
    }
    let owners: HashSet<u16> = f.made.keys().copied().collect();
    let borrowers: HashSet<u16> = f.lent.iter().map(|(x, _)| *x).collect();
    let holders = || owners.iter().chain(&borrowers);
    let givers: HashSet<u16> = f.lent.iter().map(|(_, g)| *g).collect();
    if owners.iter().any(|o| borrowers.contains(o))
        || holders().any(|h| vars.is_captured(*h) || vars.is_argument(*h))
        || givers
            .iter()
            .any(|g| !owners.contains(g) && !borrowers.contains(g))
    {
        return None;
    }
    // An owner that is given one closure keeps it to the end.  One that is given more, in a loop,
    // lets the last go where nothing reads it any more: its taker is given the new one there.
    let one_closure = |o: &u16| f.made[o] == 1 && !f.in_loop.contains(o);
    let taken_there = |o: &u16| {
        f.made[o] == 1
            && f.sites.contains(o)
            && f.lent.iter().filter(|(_, g)| g == o).count() == 1
            && f.lent.iter().all(|(x, g)| g != o || !givers.contains(x))
    };
    if !owners
        .iter()
        .all(|o| (f.outermost.contains(o) && one_closure(o)) || taken_there(o))
    {
        return None;
    }
    let (records, backings) = if f.builds {
        records_move(data, vars, code, &owners)?
    } else {
        (Vec::new(), HashMap::default())
    };
    let mut sites: Vec<u16> = f.sites.iter().copied().collect();
    sites.sort_unstable();
    let mut ends: HashMap<u16, Vec<u16>> = HashMap::default();
    for (x, g) in &f.lent {
        if f.sites.contains(g) && !givers.contains(x) && taken_there(g) {
            ends.entry(*x).or_default().push(*g);
        }
    }
    Some(Settled {
        owners,
        borrowers,
        sites,
        ends,
        records,
        backings,
    })
}

/// The names of the closures made in the arms of `v`.
fn sites_in(v: &Value, out: &mut HashSet<u16>) {
    if let Some(n) = site_name(v) {
        out.insert(n);
        return;
    }
    match v.unspan() {
        Value::If(_, t, e) => {
            sites_in(t, out);
            sites_in(e, out);
        }
        Value::Block(b) => {
            if let Some(last) = b.operators.last() {
                sites_in(last, out);
            }
        }
        _ => {}
    }
}

/// Read the binds and the uses of the fn locals of `node`.  `outer`: is `node` a statement of the
/// function's own block?
fn facts(
    node: &Value,
    in_loop: bool,
    outer: bool,
    data: &Data,
    vars: &Function,
    lent: &Lent,
    f: &mut Facts,
) {
    let is_fn = |v: u16| matches!(vars.tp(v).base(), Type::Function(..));
    let held = |v: &Value| matches!(v.unspan(), Value::Var(x) if is_fn(*x));
    match node.unspan() {
        Value::Var(x) if is_fn(*x) => f.reads += 1,
        Value::FnRef(..) | Value::FnRefDnr(_) => f.unknown = true,
        // A closure written here is its name's, when it is built once and takes along what it
        // captured (`records_move`).
        Value::Block(b) if b.name == "fn_ref_with_closure" => {
            f.unknown |= in_loop;
            return;
        }
        Value::Set(x, value) if is_fn(*x) => {
            if outer {
                f.outermost.insert(*x);
            }
            if in_loop && !matches!(value.unspan(), Value::Null) {
                f.in_loop.insert(*x);
            }
            let mut tails = Vec::new();
            branch_results(value, &mut tails);
            for t in tails {
                match t.unspan() {
                    Value::Null | Value::Int(_) => {}
                    Value::Block(b) if b.name == "fn_ref_with_closure" => {
                        *f.made.entry(*x).or_default() += 1;
                        f.builds = true;
                    }
                    Value::Var(g) if g != x && is_fn(*g) => {
                        f.placed += 1;
                        f.lent.push((*x, *g));
                    }
                    _ if fresh_closure(t, *x, vars, data) => {
                        *f.made.entry(*x).or_default() += 1;
                    }
                    _ => f.unknown = true,
                }
            }
        }
        Value::Call(d, args) => {
            f.placed += args
                .iter()
                .enumerate()
                .filter(|(i, a)| held(a) && lent.only_called(data, *d, *i))
                .count();
        }
        _ => {}
    }
    let (in_loop, outer) = match node.unspan() {
        Value::Loop(_) => (true, false),
        Value::Insert(_) => (in_loop, outer),
        // The function's own block, where the walk starts.
        Value::Block(_) => (in_loop, outer),
        _ => (in_loop, false),
    };
    node.unspan().for_each_child(&mut |c| {
        let nested = matches!(c.unspan(), Value::Block(_));
        facts(c, in_loop, outer && !nested, data, vars, lent, f);
    });
}
