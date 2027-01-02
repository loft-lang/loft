// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#3010, `@FR-L-CapOwn` — a closure built in a loop and kept past its pass owns a COPY of a
//! value it captured from outside the pass.
//!
//! `for e in v { if e.n == k { c = e; f = fn() { c.n + len(v) }; } }`: `c` is the pass's own, and
//! the record of `f` takes it over.  `v` is one value for every pass, so the records of several
//! passes would share it with each other and with the frame, and which of them lets go of it last
//! is a fact of the run.  Where nobody can tell a copy from the original, each build takes one,
//! a local of the pass as `c` is: every capture of the record is then its own, and `v` stays the
//! frame's.  Where somebody can — the value is written after the build, or releasing it runs a
//! `drop` — the program is refused ([`refusals`]).
//!
//! Only a build that needs it copies: one that also captures a value the pass made, in a branch
//! or ahead of another bind of it, or whose closure two variables from outside the loop keep.
//! Every other build in a loop shares what it captured, as one outside a loop does.
//!
//! A loop variable whose vector the body reshapes is a copy of its element (`@FR-B-Copy`), so it
//! is the pass's own too, and the vector the closure captured behind it (`viewed_values`) is
//! left out of the record where the lambda reads nothing of it (loft#3125).
//!
//! A part of a value nothing names (`v = made(i).items`) is copied with every view into it that
//! the closure captures: the views would name the value the frame releases.  Only one call's
//! answer made ahead of every loop, or for a closure that ends with its pass, goes to the record
//! whole.  Where releasing the value runs a `drop` the program is refused: the author names the
//! whole value and the closure captures that (loft#3055, loft#3139).
//!
//! `LOFT_NO_LOOP_CAPTURE_COPY=1` shares it in every build and refuses none.

use super::capture_adoption::{borrowed_beside_its_own, handed_host_records};
use super::capture_builds::captures_rebound_in_a_loop;
use super::closure_keep::pass_confined_records;
use super::disturbance::DisturbedParams;
use super::kept_closure::{At, Body};
use super::nameless_parts::{Nameless, parts_of_nameless};
use super::reshape_refusals::ReshapeRefusal;
use super::view_walk::collect_views_to_materialise;
use crate::data::{Block, Data, DefType, Type, Value, v_if, v_set};
use crate::database::Stores;
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::use_analysis::{lambda_reads_capture, lambda_writes_capture, written_through_locals};
use crate::variables::Function;

/// The block of a closure build: `OpDatabase(record, …)`, the capture writes, the fn-ref.
const BUILD: &str = "fn_ref_with_closure";
/// The block that writes a closure into a struct's field: the record is a child of the struct,
/// and the one it displaces is released whole ahead of the capture writes.
const FIELD_BUILD: &str = crate::parser::closures::FN_FIELD_REPLACE;

/// One closure build in a loop.
struct Build {
    /// The build's block, by address.
    node: *const Value,
    /// Is the closure written into a struct's field?
    field: bool,
    /// The place of that field.
    place: Option<Value>,
    record: u16,
    /// The captured locals written into the record, each with its slot's offset.
    captures: Vec<(i32, u16)>,
    lambda: u32,
    at: At,
    /// How many of the body's assignments the text writes ahead of it.
    after: usize,
}

/// Why a captured value cannot be copied for each pass.
enum Why {
    Written,
    Drops,
    Kind,
    /// The pass's own value, that two closures kept past the pass share.
    TwoKept,
    /// A part of a value nothing names, and releasing that value runs a `drop`.
    Part,
    /// A part of a value nothing names, that needs a copy where it is bound and is bound twice.
    ReboundPart,
    /// A closure in a struct's field may be written over with the value still named or with another
    /// in its place, and only the run knows which.  The field, as the program writes it.
    SomePaths(Option<String>),
}

/// What each build that needs it does with a value from outside its pass.
#[derive(Default)]
struct Plan {
    copies: HashMap<*const Value, Vec<u16>>,
    /// The builds among them whose record ends with its pass: it borrows, so the pass releases
    /// their copies.
    confined: HashSet<*const Value>,
    /// The captures a build leaves out: nothing its closure reads lies in them.
    unread: HashMap<*const Value, Vec<u16>>,
    /// The parts of a nameless value that a closure shares with a write, and the keyed ones, where
    /// a named value would be shared: each is a value of its own from its bind on, as that is.
    owned: Vec<u16>,
    refused: Vec<(u32, u16, u16, Why)>,
    /// The record types, each with a local that the one closure over it takes at its build.
    at_build: Vec<(u32, u16)>,
}

impl Plan {
    /// A closure built at `line` shares `x`, a part of a nameless value: `x` gets a copy at its
    /// bind where it is bound `once`.
    fn own_part(&mut self, x: u16, once: bool, line: u32, vars: &Function, data: &Data) {
        let why = if data.type_owns_droppable_anywhere(vars.tp(x)) {
            Why::Part
        } else if once && !vars.is_argument(x) {
            if !self.owned.contains(&x) {
                self.owned.push(x);
            }
            return;
        } else {
            Why::ReboundPart
        };
        self.refused.push((line, u16::MAX, x, why));
    }
}

/// Give each closure built in a loop a copy of the outer values it captures.
pub(super) fn own_copy_per_build(
    code: &mut Value,
    vars: &mut Function,
    data: &Data,
    database: &Stores,
    disturbed: Option<&DisturbedParams>,
) {
    let plan = plan(code, vars, data, database, disturbed);
    for &x in &plan.owned {
        own_from_bind(x, code, vars, data);
    }
    for &(record, x) in &plan.at_build {
        vars.take_at_build(record, x);
    }
    if plan.copies.is_empty() && plan.unread.is_empty() {
        return;
    }
    let mut left = HashSet::default();
    let mut copied = HashSet::default();
    place(code, &plan, vars, data, &mut copied);
    code.walk(&mut |n| left.extend(captured(n, data).map(|(_, x)| x)));
    for x in copied.difference(&left) {
        // No record holds `x` itself: the frame's own again.
        vars.clear_captured(*x);
    }
}

/// The refusals of definition `d_nr`.
pub(super) fn refusals(
    data: &Data,
    d_nr: u32,
    database: &Stores,
    disturbed: Option<&DisturbedParams>,
) -> Vec<ReshapeRefusal> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !matches!(def.def_type, DefType::Function) || matches!(def_body.code, Value::Null) {
        return Vec::new();
    }
    let vars = &def_body.variables;
    let mut told = HashSet::default();
    plan(&def_body.code, vars, data, database, disturbed)
        .refused
        .into_iter()
        .filter(|(line, _, x, _)| told.insert((*line, *x)))
        .map(|(line, own, x, why)| {
            let x = vars.name(x);
            let read = format!("read what it needs of `{x}` into a variable of the loop first");
            let (why, cure) = match why {
                Why::SomePaths(field) => {
                    let field = field.map_or("a struct's field".to_string(), |f| format!("`{f}`"));
                    return ReshapeRefusal {
                        file: def.position.file.to_string(),
                        line: if line == 0 { def.position.line } else { line },
                        message: format!(
                            "a closure in {field} cannot share `{x}` here: the closure is made, and \
                             `{x}` gets another value, on some paths only, and `{x}` is written in \
                             between — copy it first (`own = {x}`) and use that in the closure"
                        ),
                    };
                }
                Why::Written => (
                    format!("`{x}` is written after the closure is made"),
                    format!(
                        "copy `{x}` into a variable of the loop first (`own = {x}`) and use that \
                         in the closure"
                    ),
                ),
                Why::Drops => (format!("releasing `{x}` runs a `drop`"), read),
                Why::Kind => (format!("`{x}` is not a struct or a vector"), read),
                Why::TwoKept => {
                    return ReshapeRefusal {
                        file: def.position.file.to_string(),
                        line: if line == 0 { def.position.line } else { line },
                        message: format!(
                            "closures made in this loop share `{x}`, which is written after they \
                             are made, and two names keep them after its pass — give each of them \
                             a value of its own"
                        ),
                    };
                }
                Why::Part => {
                    return ReshapeRefusal {
                        file: def.position.file.to_string(),
                        line: if line == 0 { def.position.line } else { line },
                        message: format!(
                            "a closure cannot keep `{x}` here: it is a part of a value that has \
                             no name, and releasing that value runs a `drop` — keep the whole \
                             value in a variable and read the part from it in the closure"
                        ),
                    };
                }
                Why::ReboundPart => {
                    return ReshapeRefusal {
                        file: def.position.file.to_string(),
                        line: if line == 0 { def.position.line } else { line },
                        message: format!(
                            "a closure cannot share `{x}` here: it is a part of a value that has \
                             no name, and another `=` gives `{x}` a value too — keep the whole \
                             value in a variable and read the part from that"
                        ),
                    };
                }
            };
            let with = if own == u16::MAX {
                String::new()
            } else {
                format!(" with `{}`, made in the pass", vars.name(own))
            };
            ReshapeRefusal {
                file: def.position.file.to_string(),
                line: if line == 0 { def.position.line } else { line },
                message: format!(
                    "a closure made in this loop cannot be kept after its pass: it captures \
                     `{x}`, from outside the pass{with}, and {why}, so each pass cannot have a \
                     copy of its own — {cure}, or make the closure after the loop"
                ),
            }
        })
        .collect()
}

/// The loop variables a closure built in a loop captures that are copies of their elements.
fn lifted_walks(
    code: &Value,
    builds: &[Build],
    vars: &Function,
    data: &Data,
    database: &Stores,
    disturbed: Option<&DisturbedParams>,
) -> HashSet<u16> {
    let walks = |x: u16| vars.was_loop_var(x) && matches!(vars.tp(x).base(), Type::Reference(..));
    if !builds
        .iter()
        .any(|b| !b.at.loops.is_empty() && b.captures.iter().any(|c| walks(c.1)))
    {
        return HashSet::default();
    }
    let (views, _) = collect_views_to_materialise(code, vars, data, database, disturbed);
    views.into_keys().filter(|v| walks(*v)).collect()
}

/// What capture `x` views of a value nothing names, itself or through another local, where the
/// build may not take that value over whole.
fn nameless_view(
    x: u16,
    kept: bool,
    parts: &HashMap<u16, Nameless>,
    made: &HashMap<u16, Vec<At>>,
    lifted: &HashSet<u16>,
    vars: &Function,
) -> Option<Nameless> {
    if lifted.contains(&x) || !crate::data::is_dbref(vars.tp(x).base()) {
        return None;
    }
    let (kind, part) = one_chain(x, vars)
        .into_iter()
        .filter_map(|p| Some((*parts.get(&p)?, p)))
        .max()?;
    // One answer made ahead of every loop goes to the closure whole.
    let again = made
        .get(&part)
        .is_some_and(|m| m.iter().any(|at| !at.loops.is_empty()));
    (kind != Nameless::Answer || kept && again).then_some(kind)
}

/// The captures a loop of `code` gives another value.
fn rebound_captures(code: &Value, data: &Data) -> HashSet<u16> {
    let mut rebound = HashSet::default();
    captures_rebound_in_a_loop(
        code,
        data.def_nr("OpSetDbRef"),
        data.def_nr("OpFnRefClosure"),
        &mut rebound,
    );
    rebound
}

/// Read what the builds of `code` do with the values from outside their pass.
#[expect(
    clippy::too_many_lines,
    reason = "one verdict for each capture, over facts of the build that the closures here share"
)]
fn plan(
    code: &Value,
    vars: &Function,
    data: &Data,
    database: &Stores,
    disturbed: Option<&DisturbedParams>,
) -> Plan {
    let mut plan = Plan::default();
    if crate::keys::loop_capture_copy_off()
        || !(0..vars.count()).any(|v| vars.label(v).starts_with("___clos_"))
    {
        return plan;
    }
    let mut body = Body::default();
    body.walk(code, &At::default(), data);
    let mut builds = Vec::new();
    find(code, &At::default(), &mut 0, &mut 0, data, &mut builds);
    let parts = parts_of_nameless(code, data, database);
    // loft#3736 — a write of the field may displace the closure with the local naming the value on
    // one path and another value on another: who ends the value is a fact of the run.
    // The same holds where two closures in fields read one value that the local then leaves.
    let displaced = super::displaced_owner::displaced_while_named(data, vars, code);
    let copyable = |b: &Build, x: u16| {
        !vars.is_argument(x) && refused(code, b, x, &builds, vars, data).is_none()
    };
    // (Of the closures that hold one value in fields, each takes a copy or none does.)
    let displaced_first =
        |b: &Build, x: u16| b.field && displaced.outlived.contains(&(b.record, x));
    let unsettled = |b: &Build, x: u16| {
        copyable(b, x)
            && if displaced_first(b, x) {
                builds.iter().all(|o| {
                    !o.captures.iter().any(|c| c.1 == x) || !displaced_first(o, x) || copyable(o, x)
                })
            } else {
                displaced.mixed.contains(&(b.record, x))
            }
    };
    // Closures that one record type serves, over one value, in the fields of two structs: which of
    // them is the last to hold it no write of either field tells.  Each takes a copy or none does.
    let shared_record = |b: &Build| match vars.tp(b.record).base() {
        Type::Reference(r, _) if b.field && data.def(*r).is_union_record() => Some(*r),
        _ => None,
    };
    let over = |b: &Build, x: u16| shared_record(b).filter(|_| b.captures.iter().any(|c| c.1 == x));
    let apart = |b: &Build, x: u16| {
        let elsewhere = |o: &Build| !same_field(b.place.as_ref(), o.place.as_ref(), data);
        displaced.replaced.contains(&x)
            && over(b, x).is_some()
            && (builds.iter()).any(|o| over(o, x) == over(b, x) && elsewhere(o))
    };
    let none = displaced.mixed.is_empty()
        && displaced.outlived.is_empty()
        && displaced.replaced.is_empty();
    if parts.is_empty() && none && builds.iter().all(|b| b.at.loops.is_empty()) {
        return plan;
    }
    let confined = pass_confined_records(data, vars, code);
    // A struct that stays borrows what the frame names for as long as it lives.
    let whole = handed_host_records(data, vars, code);
    let borrowed = borrowed_beside_its_own(data, vars, code, &whole);
    let rebound = rebound_captures(code, data);
    let lifted = lifted_walks(code, &builds, vars, data, database, disturbed);
    let wrapped = super::wrapper_chains::kept_under_a_wrapper(&body, code, vars, data);
    let mut made: HashMap<u16, Vec<At>> = HashMap::default();
    fills(code, &At::default(), &mut 0, data, &mut made);
    for b in &builds {
        let Type::Reference(record, _) = vars.tp(b.record).base() else {
            continue;
        };
        // A closure that outlives the pass it is made in.
        let kept = !b.at.loops.is_empty() && !confined.contains(record);
        // The pass's own: a record made in it, or a closure or a cell copied for it.
        // @FR-O-Proxy asks copy — whether the pass gives its closure a copy of what lies outside it.
        let own = |x: u16| {
            crate::data::is_dbref(vars.tp(x).base())
                && !matches!(vars.tp(x).base(), Type::Vector(..))
                && (vars.tp(x).depend().is_empty() || lifted.contains(&x))
                && made
                    .get(&x)
                    .is_some_and(|m| m.iter().all(|at| at.in_innermost_of(&b.at)))
        };
        let own_or_list = |x: u16| {
            own(x)
                || matches!(vars.tp(x).base(), Type::Vector(..))
                    && one_chain(x, vars).iter().all(|v| {
                        made.get(v)
                            .is_some_and(|m| m.iter().all(|at| at.in_innermost_of(&b.at)))
                    })
        };
        let nameless = |x: u16| nameless_view(x, kept, &parts, &made, &lifted, vars);
        let among = |x: u16| b.captures.iter().map(|c| c.1).filter(move |&y| y != x);
        let views_of = |x: u16| among(x).filter(move |&y| one_chain(y, vars).contains(&x));
        if b.captures
            .iter()
            .any(|c| nameless(c.1) == Some(Nameless::Drops))
        {
            for &(_, x) in &b.captures {
                if nameless(x) == Some(Nameless::Drops) && views_of(x).next().is_none() {
                    plan.refused.push((b.at.line, u16::MAX, x, Why::Part));
                }
            }
            continue;
        }
        let mut caught = b.captures.iter().map(|c| c.1);
        let crossed = caught.find(|x| kept && own(*x) && rebound.contains(x));
        // Another closure of this pass captured the same value: which of the two is read last is a
        // fact of the run, so the one that outlives the pass cannot own the one value.  A value
        // from outside the loop is the frame's to release where the function does not answer the
        // closure.
        let answers = |o: &Build| body.answers(o.record, code, vars);
        let others = |x: u16| {
            let same = one_store(x, vars);
            builds.iter().filter(move |o| {
                !std::ptr::eq(o.node, b.node)
                    && o.at.in_innermost_of(&b.at)
                    && o.captures.iter().any(|c| same.contains(&c.1))
            })
        };
        let twin = |x: u16| {
            kept && shared(x, vars)
                && others(x).next().is_some()
                && (own(x) || answers(b) || others(x).any(answers))
        };
        let both_kept = |x: u16| {
            others(x).any(|o| {
                matches!(vars.tp(o.record).base(), Type::Reference(r, _) if !confined.contains(r))
            })
        };
        // The pass's own value beside `x`, a list as well: the record of a struct's field releases
        // both with the struct, and a variable's does unless both are lists.
        let beside = |x: u16| {
            if !kept || own_or_list(x) || !shared(x, vars) {
                return None;
            }
            let list = |v: u16| matches!(vars.tp(v).base(), Type::Vector(..));
            among(x).find(|&y| own_or_list(y) && (b.field || list(y) && !list(x)))
        };
        let for_all = crossed.is_some() || kept && body.kept_twice(b.record, &b.at, b.after, vars);
        let copies = for_all || wrapped.contains(&b.record);
        // A closure under another one that is kept has the pass's values to itself.
        let of_pass = |x: u16| {
            let mut sets = body.sets().iter();
            !for_all && sets.any(|(t, _, at)| *t == x && at.in_innermost_of(&b.at))
        };
        // `x` is in the record for the views into it, and each of those is a copy.
        let unread = |at: i32, x: u16| {
            let mut behind = views_of(x).peekable();
            behind.peek().is_some()
                && behind.all(|y| copies || lifted.contains(&y) || nameless(y).is_some())
                && !lambda_reads_capture(data, b.lambda, at)
        };
        let left_out: Vec<u16> = b
            .captures
            .iter()
            .filter(|&&(at, x)| (kept && !own(x) || nameless(x).is_some()) && unread(at, x))
            .map(|c| c.1)
            .collect();
        if !left_out.is_empty() {
            plan.unread.insert(b.node, left_out.clone());
        }
        for &(_, x) in &b.captures {
            if apart(b, x) {
                let mut held = builds.iter().filter(|o| over(o, x).is_some());
                if held.all(|o| copyable(o, x)) {
                    plan.copies.entry(b.node).or_default().push(x);
                    continue;
                }
                plan.at_build.push((*record, x));
            }
            if unsettled(b, x) {
                plan.copies.entry(b.node).or_default().push(x);
                continue;
            }
            // (`@C219` keeps the closure's own writes with the closure: no copy either.)
            let reads = |o: &&Build| o.captures.iter().any(|c| c.1 == x);
            let united = data.def(*record).is_union_record();
            let single = !b.at.loops.is_empty() || builds.iter().filter(reads).count() == 1;
            let only_the_run_knows = !apart(b, x)
                && displaced.unsettled(data, vars, b.record, x)
                && match refused(code, b, x, &builds, vars, data) {
                    Some(Why::Written) => true,
                    // (A `drop` is named ahead of a write.)
                    Some(Why::Drops) => {
                        united && !single && written(code, b, x, &builds, vars, data)
                    }
                    _ => false,
                };
            if only_the_run_knows {
                // In the record that the closures of one field share, the only one over `x` takes
                // what it reads for good, and so do several that a loop makes.
                if united && single {
                    plan.at_build.push((*record, x));
                } else {
                    let place =
                        (b.place.as_ref()).and_then(|p| place_name(p, vars, data, database));
                    let why = Why::SomePaths(place.map(|f| f.0));
                    plan.refused.push((b.at.line, u16::MAX, x, why));
                    continue;
                }
            }
            let part = nameless(x).is_some();
            let twin = twin(x);
            let beside = beside(x);
            if left_out.contains(&x)
                || !part && borrowed.contains(&(*record, x))
                || !part
                    && !twin
                    && beside.is_none()
                    && (!copies || own(x) || of_pass(x) || !shared(x, vars))
            {
                continue;
            }
            match refused(code, b, x, &builds, vars, data) {
                Some(Why::Drops) if part => {
                    plan.refused.push((b.at.line, u16::MAX, x, Why::Part));
                }
                Some(Why::Written | Why::Kind) if part && !copies => {
                    let once = made.get(&x).is_some_and(|m| m.len() == 1);
                    plan.own_part(x, once, b.at.line, vars, data);
                }
                // The two may share it where the next pass takes the kept closure's place.
                Some(why) if twin && beside.is_none() && (!copies || own(x)) => {
                    let outlives = !matches!(why, Why::Kind)
                        && body.kept_past_a_pass(b.record, &b.at, b.after, vars);
                    if outlives && own(x) && matches!(why, Why::Written) && both_kept(x) {
                        plan.refused.push((b.at.line, u16::MAX, x, Why::TwoKept));
                    } else if outlives
                        && !own(x)
                        && answers(b)
                        && !matches!(vars.tp(x).base(), Type::Vector(..))
                    {
                        plan.refused.push((b.at.line, u16::MAX, x, why));
                    }
                }
                Some(why) => {
                    plan.refused
                        .push((b.at.line, beside.or(crossed).unwrap_or(u16::MAX), x, why));
                }
                None => {
                    plan.copies.entry(b.node).or_default().push(x);
                    if confined.contains(record) {
                        plan.confined.insert(b.node);
                    }
                }
            }
        }
    }
    plan
}

/// `y` and what it names a place in, through every name between.
fn one_chain(y: u16, vars: &Function) -> HashSet<u16> {
    let mut seen = HashSet::default();
    let mut work = vec![y];
    while let Some(v) = work.pop() {
        if v < vars.count() && seen.insert(v) {
            work.extend(vars.tp(v).depend());
        }
    }
    seen
}

/// Is `x` a value in a store of this frame?  What an argument lends is the caller's to release.
fn shared(x: u16, vars: &Function) -> bool {
    let mut seen = HashSet::default();
    let mut work = vec![x];
    while let Some(v) = work.pop() {
        if v >= vars.count() || vars.is_argument(v) {
            return false;
        }
        if seen.insert(v) {
            work.extend(vars.tp(v).depend());
        }
    }
    crate::data::is_dbref(vars.tp(x).base())
}

/// Could a program tell a copy of `x`, made at build `b`, from the original?
fn refused(
    code: &Value,
    b: &Build,
    x: u16,
    builds: &[Build],
    vars: &Function,
    data: &Data,
) -> Option<Why> {
    match vars.tp(x).base() {
        Type::Vector(..) | Type::Enum(_, true, _) => {}
        Type::Reference(d, _) if data.def(*d).label().starts_with("__cell_") => {
            return Some(Why::Written);
        }
        Type::Reference(..) => {}
        _ => return Some(Why::Kind),
    }
    if data.type_owns_droppable_anywhere(vars.tp(x)) {
        return Some(Why::Drops);
    }
    written(code, b, x, builds, vars, data).then_some(Why::Written)
}

/// Is `x`'s store written by a closure, or after `b`?
fn written(
    code: &Value,
    b: &Build,
    x: u16,
    builds: &[Build],
    vars: &Function,
    data: &Data,
) -> bool {
    let same = one_store(x, vars);
    let by_closure = builds.iter().any(|o| {
        o.captures
            .iter()
            .any(|(at, y)| same.contains(y) && lambda_writes_capture(data, o.lambda, *at))
    });
    let mut later = Vec::new();
    let _ = after(code, b.node, x, data.def_nr("OpDatabase"), &mut later);
    let by_frame = later.iter().any(|n| {
        written_through_locals(n, data)
            .iter()
            .any(|w| same.contains(w))
    });
    by_closure || by_frame
}

/// The locals that may name `x`'s store or a place in it.
fn one_store(x: u16, vars: &Function) -> HashSet<u16> {
    let mut same = HashSet::default();
    let mut work = vec![x];
    while let Some(v) = work.pop() {
        if v < vars.count() && same.insert(v) {
            work.extend(vars.tp(v).depend());
        }
    }
    loop {
        let before = same.len();
        for v in 0..vars.count() {
            if !matches!(vars.tp(v).base(), Type::Function(..))
                && vars.tp(v).depend().iter().any(|d| same.contains(d))
            {
                same.insert(v);
            }
        }
        if same.len() == before {
            return same;
        }
    }
}

/// The parts of `n` that run after `build` while `x` holds what the build captured: what follows
/// it, and every loop around it that does not bind `x` itself.  A `break` or a `return` behind the
/// build skips the rest of what it leaves (`if hit { f = fn() { … }; break; }`).  Answers how many
/// loops are still being left where `n` holds the build: 0 where the code behind `n` runs next.
/// `fill` is the operation that builds a literal in place, which binds `x` as an assignment does.
fn after<'a>(
    n: &'a Value,
    build: *const Value,
    x: u16,
    fill: u32,
    out: &mut Vec<&'a Value>,
) -> Option<usize> {
    let n = n.unspan();
    if std::ptr::eq(n, build) {
        return Some(0);
    }
    if let Value::If(test, t, f) = n {
        // One arm never runs behind the other.
        if after(test, build, x, fill, out).is_some() {
            out.extend([&**t, &**f]);
            return Some(0);
        }
        return after(t, build, x, fill, out).or_else(|| after(f, build, x, fill, out));
    }
    let mut found = None;
    n.for_each_child(&mut |c| match found {
        None => found = after(c, build, x, fill, out),
        Some(0) => {
            out.push(c);
            found = match c.unspan() {
                Value::Break(up) => Some(*up as usize + 1),
                Value::Return(_) => Some(usize::MAX),
                _ => found,
            };
        }
        Some(_) => {}
    });
    let leaving = found?;
    if !matches!(n, Value::Loop(_)) {
        return found;
    }
    if leaving == 0
        && !n.any_node(&mut |m| match m {
            Value::Set(v, rhs) => *v == x && !matches!(rhs.unspan(), Value::Null),
            Value::Call(d, args) => {
                *d == fill
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == x)
            }
            _ => false,
        })
    {
        out.push(n);
    }
    Some(if leaving == usize::MAX {
        leaving
    } else {
        leaving.saturating_sub(1)
    })
}

/// The lambda and the record local of the closure build `b` is.
fn built(b: &Block, data: &Data) -> Option<(u32, u16)> {
    let last = b.operators.last()?.unspan();
    if b.name == BUILD {
        let Value::FnRef(lambda, record, _) = last else {
            return None;
        };
        return Some((u32::try_from(*lambda).ok()?, *record));
    }
    if b.name != FIELD_BUILD {
        return None;
    }
    let record = b.operators.iter().find_map(|op| match op.unspan() {
        Value::Call(_, args) if captured(op.unspan(), data).is_some() => match args[0].unspan() {
            Value::Var(r) => Some(*r),
            _ => None,
        },
        _ => None,
    })?;
    let mut lambda = None;
    last.walk(&mut |n| {
        if let Value::Set(_, rhs) = n
            && let Value::Int(d) = rhs.unspan()
        {
            lambda = u32::try_from(*d).ok();
        }
    });
    Some((lambda?, record))
}

/// The place of the struct's field that closure build `n` writes: what it takes the record from.
fn field_place(n: &Value, data: &Data) -> Option<Value> {
    let child_rec = data.def_nr("OpChildRec");
    let mut place = None;
    n.walk(&mut |v| {
        if let Value::Call(d, args) = v
            && *d == child_rec
        {
            place = args.first().cloned();
        }
    });
    place
}

/// Place `p` as the program writes it, with its type: a local, or a field of such a place.
fn place_name(
    p: &Value,
    vars: &Function,
    data: &Data,
    database: &Stores,
) -> Option<(String, Type)> {
    match p.unspan() {
        Value::Var(v) => Some((vars.written_name(*v).to_string(), vars.tp(*v).clone())),
        Value::Call(d, args) if data.def(*d).name() == "OpGetField" => {
            let (host, tp) = place_name(args.first()?, vars, data, database)?;
            let (Type::Reference(r, _), Value::Int(at)) = (tp.base(), args.get(1)?.unspan()) else {
                return None;
            };
            let kt = data.def(*r).known_type();
            // (A function's field holds its number, and the closure's record behind that.)
            let a = (0..data.def(*r).attributes().len()).find(|&a| {
                let start = i32::from(database.position(kt, &data.attr_name(*r, a)));
                let function = matches!(data.attr_type(*r, a).base(), Type::Function(..));
                start == *at || function && start + 4 == *at
            })?;
            let field = format!("{host}.{}", data.attr_name(*r, a));
            Some((field, data.attr_type(*r, a).clone()))
        }
        _ => None,
    }
}

/// Is `a` the field `b`: of one local, through the same fields?  An element is a place of the run.
fn same_field(a: Option<&Value>, b: Option<&Value>, data: &Data) -> bool {
    match (a.map(Value::unspan), b.map(Value::unspan)) {
        (Some(Value::Var(a)), Some(Value::Var(b))) => a == b,
        (Some(Value::Call(d, a)), Some(Value::Call(e, b))) => {
            d == e
                && data.def(*d).name() == "OpGetField"
                && a.get(1).map(Value::unspan) == b.get(1).map(Value::unspan)
                && same_field(a.first(), b.first(), data)
        }
        _ => false,
    }
}

/// The closure builds of `n`; `at` as [`Body::walk`] counts loops and assignments.
fn find(n: &Value, at: &At, loops: &mut u32, sets: &mut usize, data: &Data, out: &mut Vec<Build>) {
    let n = n.unspan();
    if matches!(n, Value::Set(..)) {
        *sets += 1;
    }
    if let Value::Block(b) = n
        && let Some((lambda, record)) = built(b, data)
    {
        out.push(Build {
            node: std::ptr::from_ref(n),
            field: b.name == FIELD_BUILD,
            place: field_place(n, data),
            record,
            captures: b
                .operators
                .iter()
                .filter_map(|op| captured(op.unspan(), data))
                .collect(),
            lambda,
            at: at.clone(),
            after: *sets,
        });
    }
    let mut inside = at.clone();
    if matches!(n, Value::Loop(_)) {
        *loops += 1;
        inside.loops.push(*loops);
    }
    let branch = matches!(n, Value::If(..));
    n.for_each_child(&mut |c| {
        if let Value::Line(l) = c.unspan() {
            inside.line = *l;
        }
        find(c, &inside, loops, sets, data, out);
        // The test comes first.
        inside.in_arm |= branch;
    });
}

/// Where each local is given a value: an assignment, or the store a literal is built in.
fn fills(n: &Value, at: &At, loops: &mut u32, data: &Data, out: &mut HashMap<u16, Vec<At>>) {
    let n = n.unspan();
    match n {
        Value::Set(v, rhs) if !matches!(rhs.unspan(), Value::Null) => {
            out.entry(*v).or_default().push(at.clone());
        }
        Value::Call(d, args) if data.def(*d).name() == "OpDatabase" => {
            if let Some(Value::Var(v)) = args.first().map(Value::unspan) {
                out.entry(*v).or_default().push(at.clone());
            }
        }
        _ => {}
    }
    let mut inside = at.clone();
    if matches!(n, Value::Loop(_)) {
        *loops += 1;
        inside.loops.push(*loops);
    }
    n.for_each_child(&mut |c| fills(c, &inside, loops, data, out));
}

/// The slot and the local of a capture write `OpSetDbRef(record, slot, x)`.
fn captured(n: &Value, data: &Data) -> Option<(i32, u16)> {
    let Value::Call(d, args) = n else {
        return None;
    };
    if *d != data.def_nr("OpSetDbRef") {
        return None;
    }
    match (args.get(1)?.unspan(), args.get(2)?.unspan()) {
        (Value::Int(at), Value::Var(x)) => Some((*at, *x)),
        _ => None,
    }
}

/// Put each build's copies ahead of the statement it lies in, and let the build read them.
fn place(n: &mut Value, plan: &Plan, vars: &mut Function, data: &Data, copied: &mut HashSet<u16>) {
    let n = n.unspan_mut();
    let ops = match n {
        Value::Block(b) | Value::Loop(b) if b.name != BUILD && b.name != FIELD_BUILD => {
            &mut b.operators
        }
        Value::Insert(ops) => ops,
        other => {
            other.for_each_child_mut(&mut |c| place(c, plan, vars, data, copied));
            return;
        }
    };
    // The plan knows a build by its address, which an insert ahead of it changes: read the whole
    // list first.
    let mut ahead_of: Vec<Vec<Value>> = Vec::with_capacity(ops.len());
    for op in ops.iter_mut() {
        let mut ahead = Vec::new();
        take(op, plan, vars, data, copied, &mut ahead);
        place(op, plan, vars, data, copied);
        ahead_of.push(ahead);
    }
    if ahead_of.iter().all(Vec::is_empty) {
        return;
    }
    let was = std::mem::take(ops);
    for (op, ahead) in was.into_iter().zip(ahead_of) {
        ops.extend(ahead);
        ops.push(op);
    }
}

/// The builds of statement `n` outside any statement list of its own.
fn take(
    n: &mut Value,
    plan: &Plan,
    vars: &mut Function,
    data: &Data,
    copied: &mut HashSet<u16>,
    ahead: &mut Vec<Value>,
) {
    let n = n.unspan_mut();
    let node = std::ptr::from_ref::<Value>(n);
    if let Some(xs) = plan.unread.get(&node)
        && let Value::Block(b) = n
    {
        copied.extend(xs);
        leave_out(&mut b.operators, xs, data);
    }
    if let Some(xs) = plan.copies.get(&node) {
        let borrowed = plan.confined.contains(&node);
        let mut named: HashMap<u16, u16> = HashMap::default();
        for &x in xs {
            named
                .entry(x)
                .or_insert_with(|| copy(x, borrowed, vars, data, ahead));
            copied.insert(x);
        }
        if let Value::Block(b) = n {
            let fresh = b.name == FIELD_BUILD;
            read_the_copies(&mut b.operators, &named, fresh, borrowed, vars, data);
        }
        return;
    }
    if !matches!(n, Value::Block(_) | Value::Loop(_) | Value::Insert(_)) {
        n.for_each_child_mut(&mut |c| take(c, plan, vars, data, copied, ahead));
    }
}

/// Write nothing for the captures `xs`, and drop the build's release of what their slots held.
fn leave_out(ops: &mut Vec<Value>, xs: &[u16], data: &Data) {
    ops.retain(|op| {
        !(matches!(op.unspan(), Value::If(..))
            && op.any_node(&mut |n| matches!(n, Value::Var(x) if xs.contains(x))))
    });
    for op in ops {
        if captured(op.unspan(), data).is_some_and(|(_, x)| xs.contains(&x))
            && let Value::Call(_, args) = op.unspan_mut()
        {
            args[2] = Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
        }
    }
}

/// Make a build write its copies into the record, which first releases the ones of an earlier
/// pass it still holds.  A record with a `drop` to run releases all it holds in one step
/// (`Scopes::displaced_drop`), these with it; so does the write of a field (`fresh`).
fn read_the_copies(
    ops: &mut Vec<Value>,
    named: &HashMap<u16, u16>,
    fresh: bool,
    borrowed: bool,
    vars: &Function,
    data: &Data,
) {
    let call = |op: &str, args: Vec<Value>| Value::Call(data.def_nr(op), args);
    let set = data.def_nr("OpSetDbRef");
    let mut displaced = Vec::new();
    for op in ops.iter_mut() {
        if let Value::Call(d, args) = op.unspan_mut()
            && *d == set
            && let [record, slot, held] = args.as_mut_slice()
            && let Value::Var(x) = held.unspan()
            && let Some(c) = named.get(x)
        {
            *held = Value::Var(*c);
            if let Value::Var(r) = record.unspan()
                && !fresh
                && !borrowed
                && !data.type_owns_droppable_anywhere(vars.tp(*r))
            {
                let old = call("OpGetDbRef", vec![record.clone(), slot.clone()]);
                let built = v_if(
                    call("OpRefIsNull", vec![record.clone()]),
                    Value::Boolean(false),
                    call("OpConvBoolFromRef", vec![record.clone()]),
                );
                // The copy was made on this pass, so the slot never holds it already.
                let release = call("OpFreeRef", vec![old]);
                displaced.push(v_if(built, release, Value::Null));
            }
        }
    }
    if fresh {
        return;
    }
    // The build's own release of what a slot held named the outer value.
    let mut kept = std::mem::take(ops);
    kept.retain(|op| {
        !(matches!(op.unspan(), Value::If(..))
            && op.any_node(&mut |n| matches!(n, Value::Var(x) if named.contains_key(x))))
    });
    displaced.append(&mut kept);
    *ops = displaced;
}

/// Give `x`, bound once to a part of a value nothing names, a store of its own: another local views
/// the part (`v = made(i)!.items`), and `x` is a copy of that.
fn own_from_bind(x: u16, code: &mut Value, vars: &mut Function, data: &Data) {
    /// The view ahead of the copy, in the list the bind of `x` lies in.
    fn split(n: &mut Value, x: u16, view: u16, tp: &Type, data: &Data) {
        let ops = match n.unspan_mut() {
            Value::Block(b) | Value::Loop(b) => &mut b.operators,
            Value::Insert(ops) => ops,
            other => {
                other.for_each_child_mut(&mut |c| split(c, x, view, tp, data));
                return;
            }
        };
        for at in 0..ops.len() {
            if let Value::Set(v, rhs) = ops[at].unspan_mut()
                && *v == x
                && !matches!(rhs.unspan(), Value::Null)
            {
                *v = view;
                // The field a keyed part is read from names the row of its kind.
                let row = match rhs.unspan() {
                    Value::Call(_, args) => args.get(2).cloned(),
                    _ => None,
                };
                let mut steps = Vec::new();
                copy_into(x, view, tp, row, data, &mut steps);
                let rest = ops.split_off(at + 1);
                ops.extend(steps);
                ops.extend(rest);
                return;
            }
            split(&mut ops[at], x, view, tp, data);
        }
    }
    let tp = vars.tp(x).clone();
    let first = vars.add_temp_var(vars.name(x).to_string().as_str(), &tp);
    let view = vars.copy_variable(first);
    // The value it is a part of is released by what holds that value.
    vars.set_skip_free(view);
    let own = tp.without_deps();
    split(code, x, view, own.base(), data);
    vars.set_type(x, own);
}

/// The statements that copy `x`, into `ahead`; answers the local that holds the copy.
fn copy(x: u16, borrowed: bool, vars: &mut Function, data: &Data, ahead: &mut Vec<Value>) -> u16 {
    let tp = vars.tp(x).base().without_deps();
    // Named as the slot it fills: a capture is looked up by its local's name.
    let name = vars.name(x).to_string();
    let first = vars.add_temp_var(&name, &tp);
    let c = vars.copy_variable(first);
    vars.set_captured(c);
    // The build that follows gives it to the record on every run: the frame has no release of it,
    // unless the record ends with its pass and borrows.
    if !borrowed {
        vars.set_skip_free(c);
    }
    copy_into(c, x, &tp, None, data, ahead);
    c
}

/// The statements that make `to`, of type `tp`, a copy of `from`; `row` is a keyed one's.
fn copy_into(to: u16, from: u16, tp: &Type, row: Option<Value>, data: &Data, out: &mut Vec<Value>) {
    let call = |op: &str, args: Vec<Value>| Value::Call(data.def_nr(op), args);
    let kt = |d: u32| Value::Int(i32::from(data.def(d).known_type()));
    out.push(v_set(to, Value::Null));
    let (from, to) = (Value::Var(from), Value::Var(to));
    if let Some(row) = row
        && crate::data::is_keyed(tp)
    {
        out.push(call("OpReplaceKeyed", vec![from, to, row]));
        return;
    }
    let steps = if let Type::Vector(element, _) = tp.base() {
        let whole = data.def_nr(&data.vector_wrapper_name(element));
        vec![
            call("OpDatabase", vec![to.clone(), kt(whole)]),
            call("OpSetInt4", vec![to.clone(), Value::Int(0), Value::Int(0)]),
            call(
                "OpAppendVector",
                vec![to, from.clone(), kt(data.type_def_nr(element))],
            ),
        ]
    } else {
        let d = tp.heap_def_nr().unwrap_or(u32::MAX);
        vec![
            call("OpDatabase", vec![to.clone(), kt(d)]),
            call("OpCopyRecord", vec![from.clone(), to, kt(d)]),
        ]
    };
    out.push(v_if(
        call("OpConvBoolFromRef", vec![from]),
        Value::Insert(steps),
        Value::Null,
    ));
}
