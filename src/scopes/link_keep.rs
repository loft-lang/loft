// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-E-Place-Held` — an element of a called link's list, held while its list moves.
//!
//! `def(e, 0).list[1]!` names the element in place (`@FR-B-RefType-Return`).  Two readers hold that
//! place over code of somebody else: a function it is handed to, and a loop over a slice.  Where
//! that code moves a list of the same holder (`f(e, def(e, 0).list[1]!)`, `f` growing `e`), the
//! place would name the room the list left.  The record the link names is then copied first:
//!
//! ```text
//! f(e, def(e, 0).list[1]!)   =>   f(e, { __ref_p2_1 = def(e, 0); __ref_p2_1 }.list[1]!)
//! ```
//!
//! A function that WRITES the element gets the place, since a write to a copy is lost; where it
//! also moves the list, `reshape_refusals` refuses the call (`@FR-B-Ref-Reshape`).  Where the summary
//! that refusal reads cannot name the place that moves, and for a function value nothing is known
//! of, the element is a copy.  Runs once every body is parsed, in front of the
//! by-index forms and the refusals.

use super::disturbance::{CAPTURE_SLOT_BIT, DisturbedParams, RemovedParams};
use crate::data::{Data, DefType, Type, Value, v_block, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// What the bodies of the program do to the arguments they are given.
struct Facts<'a> {
    data: &'a Data,
    removed: RemovedParams,
    disturbed: Option<DisturbedParams>,
    loose: HashMap<u32, HashSet<u16>>,
}

/// Is `t` a value held by its place: no number, truth value or text?
pub(crate) fn by_place(t: &Type) -> bool {
    !crate::data::is_scalar(t) && !matches!(t.base(), Type::Text(_) | Type::Null | Type::Void)
}

/// The calls of a `-> &T` function under an element read of `v`, each with the variable that holds
/// the place it answers.  Looks through what hands the element on: a `!`, a `?? d`, the arms
/// of an `if`, and a function that answers a value held by its place.
fn held_links<'v>(v: &'v Value, data: &Data, out: &mut Vec<(&'v Value, u16)>) {
    match v.unspan() {
        Value::Call(d, args) => {
            if crate::use_analysis::names_a_place(data, *d) {
                if data.def(*d).name() == "OpGetField" {
                    if let Some(base) = args.first() {
                        held_links(base, data, out);
                    }
                } else if let Some(link) = args.first().and_then(|b| link_under(b, data)) {
                    out.push(link);
                }
            } else if data.loft_defined(*d) && by_place(data.def(*d).returned()) {
                for (a, p) in args.iter().zip(data.def(*d).attributes()) {
                    if by_place(&p.typedef) {
                        held_links(a, data, out);
                    }
                }
            }
        }
        Value::Set(_, x) => held_links(x, data, out),
        Value::If(_, t, f) => {
            held_links(t, data, out);
            held_links(f, data, out);
        }
        Value::Block(b) => b.operators.iter().for_each(|o| held_links(o, data, out)),
        Value::Insert(ops) => ops.iter().for_each(|o| held_links(o, data, out)),
        _ => {}
    }
}

/// The call of a `-> &T` function the path `v` starts at, and the variable that holds its place.
pub(super) fn link_under<'v>(v: &'v Value, data: &Data) -> Option<(&'v Value, u16)> {
    match v.unspan() {
        n @ Value::Call(d, args) => {
            if data.def(*d).returned_ref {
                holder(data, *d, args).map(|h| (n, h))
            } else if crate::use_analysis::names_a_place(data, *d) {
                link_under(args.first()?, data)
            } else {
                None
            }
        }
        Value::Block(b) if matches!(b.name, "ncr" | "ncc") => match b.operators.first()?.unspan() {
            Value::Set(_, x) => link_under(x, data),
            _ => None,
        },
        _ => None,
    }
}

/// The variable the place a `-> &T` call answers lives in, through further such calls.
fn holder(data: &Data, d: u32, args: &[Value]) -> Option<u16> {
    let def = data.def(d);
    let mut lives_in = def
        .returned()
        .depend()
        .into_iter()
        .filter(|&a| def.attributes().get(a as usize).is_some_and(|p| !p.hidden));
    let (Some(at), None) = (lives_in.next(), lives_in.next()) else {
        return None;
    };
    root(args.get(at as usize)?, data)
}

fn root(v: &Value, data: &Data) -> Option<u16> {
    match v.unspan() {
        Value::Var(x) => Some(*x),
        Value::Call(d, args) if data.def(*d).returned_ref => holder(data, *d, args),
        Value::Call(d, args)
            if data.def(*d).name() == "OpCreateStack"
                || crate::use_analysis::names_a_place(data, *d) =>
        {
            root(args.first()?, data)
        }
        Value::Block(b) if matches!(b.name, "ncr" | "ncc") => match b.operators.first()?.unspan() {
            Value::Set(_, x) => root(x, data),
            _ => None,
        },
        _ => None,
    }
}

/// Does `v` name anything of what `holder` holds?
fn reaches(v: &Value, holder: u16, vars: &Function) -> bool {
    v.any_node(&mut |n| {
        matches!(n, Value::Var(x) if *x == holder
            || vars.tp(*x).depend().contains(&holder)
            || vars.tp(holder).depend().contains(x))
    })
}

/// The parameters each function may move a list under, or replace a part of, closed over the calls.
/// Looser than [`DisturbedParams`], which names the place and so misses a list reached through a
/// name of the body's own (`d = &e.defs[0]!; d.list += [x]`, the walk `for d in e.defs`): here every
/// parameter such a name views counts.
fn loosely_moved(data: &Data) -> HashMap<u32, HashSet<u16>> {
    let mut out: HashMap<u32, HashSet<u16>> = HashMap::default();
    // callee -> (caller, the callee's slot, the caller's parameter handed there)
    let mut callers: HashMap<u32, Vec<(u32, u16, u16)>> = HashMap::default();
    let mut work: Vec<(u32, u16)> = Vec::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        if !def.is_loft_defined() {
            continue;
        }
        let vars = &def.variables;
        def.code.walk(&mut |n| {
            let moved: Vec<u16> = match n {
                Value::CallRef(_, args) => {
                    args.iter().flat_map(|a| parameters_of(a, vars)).collect()
                }
                Value::Call(c, args) => {
                    let name = data.def(*c).name();
                    if matches!(name, "OpCopyRecord" | "OpRemove") {
                        args.get(1).map_or(Vec::new(), |a| parameters_of(a, vars))
                    } else if moves_first(name) {
                        args.first().map_or(Vec::new(), |a| parameters_of(a, vars))
                    } else {
                        if data.loft_defined(*c) {
                            for (i, a) in args.iter().enumerate() {
                                for p in parameters_of(a, vars) {
                                    let i = u16::try_from(i).unwrap_or(u16::MAX);
                                    callers.entry(*c).or_default().push((d, i, p));
                                }
                            }
                        }
                        Vec::new()
                    }
                }
                _ => Vec::new(),
            };
            for p in moved {
                if out.entry(d).or_default().insert(p) {
                    work.push((d, p));
                }
            }
        });
    }
    // A function placed from its header has no body here: what it writes stands for what it moves.
    let placed: Vec<u32> = callers
        .keys()
        .copied()
        .filter(|&d| data.bodied_elsewhere.contains(&d))
        .collect();
    for d in placed {
        for p in data.written_elsewhere.get(&d).into_iter().flatten() {
            if out.entry(d).or_default().insert(*p) {
                work.push((d, *p));
            }
        }
    }
    while let Some((d, slot)) = work.pop() {
        for &(caller, i, p) in callers.get(&d).into_iter().flatten() {
            if i == slot && out.entry(caller).or_default().insert(p) {
                work.push((caller, p));
            }
        }
    }
    out
}

/// Does operator `name` move, remove or replace elements of its first argument?
fn moves_first(name: &str) -> bool {
    moves_the_room(name) || matches!(name, "OpReverseVector" | "OpSortVector")
}

/// [`moves_first`], without the two that put the elements in another order where they are: there a
/// place still names a position of the list.
pub(super) fn moves_the_room(name: &str) -> bool {
    name.starts_with("Op")
        && (super::disturbance::is_growth_op(name)
            || super::args::VECTOR_MUTATORS.contains(&name)
            || name == "OpHashRemove")
}

/// Does function `d` move a list that may hold a record of `target`, reached from its parameter
/// `slot` through a name of its own (`v = &e.ds; v += [x]`, `for t in e.all { t.ds += [x]; }`)?  The
/// disturbance summary names no such place.  Every record counts where `target` is `None`.
pub(super) fn moves_through_a_name(
    data: &Data,
    d: u32,
    slot: u16,
    target: Option<u32>,
    seen: &mut HashSet<(u32, u16)>,
) -> bool {
    if !seen.insert((d, slot)) || !data.def(d).is_loft_defined() {
        return false;
    }
    let vars = &data.def(d).variables;
    data.def(d).code.any_node(&mut |n| {
        let Value::Call(c, args) = n else {
            return false;
        };
        if data.loft_defined(*c) {
            return args.iter().enumerate().any(|(i, a)| {
                parameters_of(a, vars).contains(&slot)
                    && u16::try_from(i)
                        .is_ok_and(|i| moves_through_a_name(data, *c, i, target, seen))
            });
        }
        let Some(list) = args.first().filter(|_| moves_the_room(data.def(*c).name())) else {
            return false;
        };
        let Some(((root, _), _)) = super::places::call_arg_at(list, data) else {
            return false;
        };
        !vars.is_argument(root)
            && parameters_of(list, vars).contains(&slot)
            && target.is_none_or(|t| may_hold(data, vars.tp(root), t))
    })
}

/// May a list in a value of type `tp` hold a record of `target`?  A record is not in itself.
fn may_hold(data: &Data, tp: &Type, target: u32) -> bool {
    let reaches = |t: &Type| {
        crate::typedef::type_reaches(data, t, target, &mut std::collections::HashSet::new())
    };
    match tp.base() {
        Type::Reference(d, _) if *d == target => data
            .def(*d)
            .attributes()
            .iter()
            .any(|a| reaches(&a.typedef)),
        _ => reaches(tp),
    }
}

/// The parameters held by their place that `v` names, or views through locals.
fn parameters_of(v: &Value, vars: &Function) -> Vec<u16> {
    let mut found = Vec::new();
    let mut seen: HashSet<u16> = HashSet::default();
    let mut queue = Vec::new();
    v.walk(&mut |n| {
        if let Value::Var(x) = n {
            queue.push(*x);
        }
    });
    while let Some(x) = queue.pop() {
        if !seen.insert(x) || !by_place(vars.tp(x)) {
            continue;
        }
        if vars.is_argument(x) {
            found.push(x);
        }
        queue.extend(vars.tp(x).depend());
    }
    found
}

/// What the pass does to one body.
#[derive(Default)]
struct Plan {
    /// The link calls whose record is copied, each with its holder.
    links: HashMap<*const Value, u16>,
    /// The arguments and bound values such a link lies in: what they hand over views the copy, not the holder.
    args: HashSet<*const Value>,
    /// The locals bound out of such a link, with that link.
    walks: Vec<(*const Value, Vec<u16>)>,
}

impl Facts<'_> {
    /// Does function `d`, called with `args`, move or replace something `holder` holds, other than
    /// inside argument `but` itself?  `named`: only where the summary names the place, which is
    /// what the refusal reads.
    fn moves(
        &self,
        d: u32,
        args: &[Value],
        but: usize,
        holder: u16,
        vars: &Function,
        named: bool,
    ) -> bool {
        let at = |slot: u16| {
            slot & CAPTURE_SLOT_BIT != 0
                || usize::from(slot) != but
                    && args
                        .get(usize::from(slot))
                        .is_some_and(|a| reaches(a, holder, vars))
        };
        self.removed
            .get(&d)
            .is_some_and(|r| r.iter().any(|&slot| at(slot)))
            || self
                .disturbed
                .as_ref()
                .and_then(|m| m.get(&d))
                .is_some_and(|m| m.keys().any(|&(slot, _)| at(slot)))
            // A slot past the arguments is what the function holds itself: its captures.
            || !named
                && self.loose.get(&d).is_some_and(|m| {
                    m.iter()
                        .any(|&slot| usize::from(slot) >= args.len() || at(slot))
                })
    }

    /// Does anything in `v` move or replace something `holder` holds?
    fn moved_in(&self, v: &Value, holder: u16, vars: &Function) -> bool {
        v.any_node(&mut |n| match n {
            Value::CallRef(..) => true,
            Value::Call(d, args) => {
                let name = self.data.def(*d).name();
                if name.starts_with("Op") {
                    moves_first(name) && args.first().is_some_and(|a| reaches(a, holder, vars))
                } else {
                    self.moves(*d, args, usize::MAX, holder, vars, false)
                }
            }
            _ => false,
        })
    }

    fn plan(&self, code: &Value, vars: &Function) -> Plan {
        let data = self.data;
        let mut out = Plan::default();
        let mut memo: HashMap<u32, HashSet<u16>> = HashMap::default();
        let targets: HashMap<u16, u32> = super::phase::collect_fnref_targets(code, vars)
            .into_iter()
            .filter(|&(_, d)| d != u32::MAX)
            .collect();
        code.walk(&mut |n| {
            let (callee, args) = match n {
                Value::Call(d, args) if data.loft_defined(*d) => (Some(*d), args),
                Value::CallRef(f, args) => (targets.get(f).copied(), args),
                _ => return,
            };
            for (j, arg) in args.iter().enumerate() {
                let mut links = Vec::new();
                held_links(arg, data, &mut links);
                if links.is_empty() {
                    continue;
                }
                let mut written = false;
                if let Some(d) = callee {
                    let def = data.def(d);
                    let Some(p) = def.attributes().get(j) else {
                        continue;
                    };
                    if !by_place(&p.typedef) || matches!(p.typedef.base(), Type::RefVar(_)) {
                        continue;
                    }
                    written = def.returned_ref
                        || !p.constant
                            && crate::use_analysis::callee_written_params(
                                data,
                                d,
                                &mut memo,
                                &mut Vec::new(),
                            )
                            .contains(&u16::try_from(j).unwrap_or(u16::MAX));
                }
                for (link, holder) in links {
                    if callee.is_none_or(|d| {
                        self.moves(d, args, j, holder, vars, false)
                            && !(written && self.moves(d, args, j, holder, vars, true))
                    }) {
                        out.links.insert(std::ptr::from_ref(link), holder);
                        out.args.insert(std::ptr::from_ref(arg));
                    }
                }
            }
        });
        self.names(code, vars, &mut out);
        self.read_beside_a_move(code, vars, &mut memo, &mut out);
        self.beside_a_shift(code, vars, &targets, &mut out);
        out
    }

    /// The link calls whose record an operand of the same form moves otherwise than by adding to its list
    /// (an insert, a removal, another order, an element written over), where the form reads or writes an
    /// element behind the link: the record is copied where the call stands, since the place it answered may
    /// be another element's by then.
    fn beside_a_shift(
        &self,
        code: &Value,
        vars: &Function,
        targets: &HashMap<u16, u32>,
        out: &mut Plan,
    ) {
        let (data, Some(disturbed)) = (self.data, self.disturbed.as_ref()) else {
            return;
        };
        let mut seen = std::collections::HashMap::default();
        let mut shifts = |v: &Value, holder: u16| {
            self.moved_in(v, holder, vars)
                && super::acting_links::calls_that_shift(
                    v, vars, data, disturbed, targets, &mut seen,
                )
        };
        let mut found: Vec<(*const Value, u16)> = Vec::new();
        code.walk(&mut |n| match n {
            Value::Call(d, args) => {
                // The value of a record copy runs before its place.
                let name = data.def(*d).name();
                let copies = name == "OpCopyRecord";
                // The form is the step to an element itself.
                let steps = name == "OpSetKeyed"
                    || name != "OpGetField" && crate::use_analysis::names_a_place(data, *d);
                for (i, path) in args.iter().enumerate() {
                    if let Some((link, holder)) = link_under(path, data)
                        && (steps || super::acting_links::crosses_an_element(path, link, data))
                        && args
                            .iter()
                            .enumerate()
                            .any(|(j, a)| (j > i || copies && j != i) && shifts(a, holder))
                    {
                        found.push((std::ptr::from_ref(link), holder));
                    }
                }
            }
            Value::Insert(ops) => shifted_places(ops, vars, data, &mut shifts, &mut found),
            Value::Block(b) | Value::Loop(b) => {
                shifted_places(&b.operators, vars, data, &mut shifts, &mut found);
            }
            _ => {}
        });
        if found.is_empty() {
            return;
        }
        out.links.extend(found.iter().copied());
        statements_around(
            code,
            &found.iter().map(|f| f.0).collect(),
            code,
            &mut out.args,
        );
    }

    /// The acting link calls an operator reads through before an operand of the same operator moves
    /// something of their holder (`pick(e, 0).h[grow(e, 1)]`).  Where the place is written, it stays
    /// and is refused (`acting_links`).
    fn read_beside_a_move(
        &self,
        code: &Value,
        vars: &Function,
        memo: &mut HashMap<u32, HashSet<u16>>,
        out: &mut Plan,
    ) {
        let mut found: Vec<(*const Value, *const Value, u16)> = Vec::new();
        code.walk(&mut |n| {
            if let Some(at) = super::acting_links::beside(n, self.data)
                && at.later.iter().any(|v| self.moved_in(v, at.holder, vars))
            {
                found.push((
                    std::ptr::from_ref(n),
                    std::ptr::from_ref(at.link),
                    at.holder,
                ));
            }
        });
        if found.is_empty() {
            return;
        }
        let written = super::acting_links::written_places(code, vars, self.data, memo);
        found.retain(|(n, ..)| !written.contains(n));
        for &(_, link, holder) in &found {
            out.links.insert(link, holder);
        }
        statements_around(
            code,
            &found.iter().map(|f| f.1).collect(),
            code,
            &mut out.args,
        );
    }

    /// The locals that hold a called link's element or list while its holder is moved: the work
    /// reference a slice walks, and a name handed to a function beside the holder.
    fn names(&self, code: &Value, vars: &Function, out: &mut Plan) {
        let data = self.data;
        code.walk(&mut |n| {
            let Value::Set(v, value) = n else { return };
            if !by_place(vars.tp(*v)) || matches!(vars.tp(*v).base(), Type::RefVar(_)) {
                return;
            }
            let mut links = Vec::new();
            let slice = vars.is_compiler_generated(*v) && vars.label(*v).starts_with("__ref_");
            if slice {
                links.extend(link_under(value, data));
            } else if !vars.is_compiler_generated(*v) {
                held_links(value, data, &mut links);
            }
            if links.is_empty() {
                return;
            }
            let names = walked_names(code, *v);
            for (link, holder) in links {
                if if slice {
                    self.walked_while_moved(code, *v, holder, vars)
                } else {
                    self.handed_while_moved(code, &names, holder, vars)
                } {
                    out.links.insert(std::ptr::from_ref(link), holder);
                    out.args.insert(std::ptr::from_ref(&**value));
                    out.walks.push((std::ptr::from_ref(link), names.clone()));
                }
            }
        });
    }

    fn walked_while_moved(&self, code: &Value, held: u16, holder: u16, vars: &Function) -> bool {
        code.any_node(&mut |n| {
            matches!(n, Value::Loop(b) if b.operators.iter().any(|o| o.reads_var(held))
                && b.operators.iter().any(|o| self.moved_in(o, holder, vars)))
        })
    }

    /// Is one of `names` an argument of a call that moves something `holder` holds?
    fn handed_while_moved(
        &self,
        code: &Value,
        names: &[u16],
        holder: u16,
        vars: &Function,
    ) -> bool {
        let hands_one = |a: &Value| {
            names
                .iter()
                .any(|&x| by_place(vars.tp(x)) && a.reads_var(x))
        };
        code.any_node(&mut |n| match n {
            Value::CallRef(_, args) => args.iter().any(hands_one),
            Value::Call(d, args) if self.data.loft_defined(*d) => args
                .iter()
                .enumerate()
                .any(|(j, a)| hands_one(a) && self.moves(*d, args, j, holder, vars, false)),
            _ => false,
        })
    }
}

/// The link calls behind an element the lowering named in `ops`, where a call before the last use of that
/// name `shifts` what the link's holder holds.  A linked group holds the record its element is found in, and
/// makes the value in front of it.
fn shifted_places(
    ops: &[Value],
    vars: &Function,
    data: &Data,
    shifts: &mut dyn FnMut(&Value, u16) -> bool,
    found: &mut Vec<(*const Value, u16)>,
) {
    use super::acting_links::{crosses_an_element, holds_a_group_record, is_value_first};
    for (k, op) in ops.iter().enumerate() {
        let Value::Set(v, path) = op.unspan() else {
            continue;
        };
        if !vars.is_compiler_generated(*v) || !by_place(vars.tp(*v)) {
            continue;
        }
        let Some((link, holder)) = link_under(path, data) else {
            continue;
        };
        let Some(last) = ops[k + 1..].iter().rposition(|o| o.reads_var(*v)) else {
            continue;
        };
        let used = &ops[k + 1..=k + 1 + last];
        let grouped = holds_a_group_record(vars, *v);
        let an_element = if grouped {
            used.iter().any(|o| {
                matches!(o.unspan(), Value::Set(_, from) if from.reads_var(*v)
                    && !matches!(from.unspan(), Value::Call(d, _) if data.def(*d).name() == "OpGetField"))
            })
        } else {
            crosses_an_element(path, link, data)
        };
        let made = ops[..k].iter().filter(|o| grouped && is_value_first(o));
        if an_element && used.iter().chain(made).any(|o| shifts(o, holder)) {
            found.push((std::ptr::from_ref(link), holder));
        }
    }
}

/// The innermost statement each of `links` lies in: what it binds views the copy.
fn statements_around(
    v: &Value,
    links: &HashSet<*const Value>,
    statement: &Value,
    out: &mut HashSet<*const Value>,
) {
    if links.contains(&std::ptr::from_ref(v)) {
        out.insert(std::ptr::from_ref(statement));
    }
    let of_its_own = match v {
        Value::Span(b) => return statements_around(&b.1, links, statement, out),
        Value::Block(b) => !matches!(b.name, "ncr" | "ncc"),
        Value::Loop(_) => true,
        _ => false,
    };
    v.for_each_child(&mut |c| {
        statements_around(c, links, if of_its_own { c } else { statement }, out);
    });
}

/// `held` and the locals bound out of it: the element of the walk and its names.
fn walked_names(code: &Value, held: u16) -> Vec<u16> {
    let mut names = vec![held];
    loop {
        let before = names.len();
        code.walk(&mut |n| {
            if let Value::Set(x, from) = n
                && !names.contains(x)
                && names.iter().any(|&v| from.reads_var(v))
            {
                names.push(*x);
            }
        });
        if names.len() == before {
            return names;
        }
    }
}

/// Is an element of a called link's list among what `arg` hands over?
pub(super) fn hands_a_held_link(arg: &Value, data: &Data) -> bool {
    let mut links = Vec::new();
    held_links(arg, data, &mut links);
    !links.is_empty()
}

/// Copies the planned links of `v`, noting each copy; the types around it name the copy.
fn copy_links(
    v: &mut Value,
    plan: &Plan,
    made: &mut Vec<(*const Value, u16, u16)>,
    vars: &mut Function,
    data: &Data,
) {
    let at = std::ptr::from_ref(&*v);
    let from = made.len();
    v.for_each_child_mut(&mut |c| copy_links(c, plan, made, vars, data));
    if let Some(&holder) = plan.links.get(&at)
        && let Value::Call(d, _) = v
    {
        let tp = data.def(*d).returned().without_deps();
        let tp = tp.peel_link().clone();
        let copy = vars.value_call_buffer(&tp);
        let link = std::mem::replace(v, Value::Null);
        *v = v_block(
            vec![v_set(copy, link), Value::Var(copy)],
            tp.depending(copy),
            "inline_container",
        );
        made.push((at, holder, copy));
    }
    if plan.args.contains(&at) {
        for &(_, holder, copy) in &made[from..] {
            view_the_copy(v, holder, copy, vars);
        }
    }
}

/// What `arg` hands over views `copy` where it viewed `holder`, and still `holder` too where a path
/// beside the copied link names it.
fn view_the_copy(arg: &mut Value, holder: u16, copy: u16, vars: &mut Function) {
    let beside = names_beside_copies(arg, holder);
    let mut bound = Vec::new();
    arg.map_nodes(&mut |n| match n {
        Value::Set(x, _) => bound.push(*x),
        Value::Block(b) if b.name != "inline_container" => {
            if let Some(tp) = viewing(&b.result, holder, copy, beside) {
                b.result = tp;
            }
        }
        _ => {}
    });
    for x in bound {
        if let Some(tp) = viewing(vars.tp(x), holder, copy, beside) {
            vars.set_type(x, tp);
        }
    }
}

/// `tp` viewing `copy` where it viewed `holder`, which stays beside it when `beside`.
fn viewing(tp: &Type, holder: u16, copy: u16, beside: bool) -> Option<Type> {
    let mut deps: Vec<u16> = tp.depend();
    if !deps.contains(&holder) {
        return None;
    }
    deps.retain(|&d| beside || d != holder);
    deps.push(copy);
    Some(
        deps.into_iter()
            .fold(tp.without_deps(), |t, d| t.depending(d)),
    )
}

/// Does a bind of `x` name `holder` outside the calls that were copied?
fn bound_beside(code: &Value, x: u16, holder: u16) -> bool {
    code.any_node(
        &mut |n| matches!(n, Value::Set(v, from) if *v == x && names_beside_copies(from, holder)),
    )
}

/// Does `v` name `holder` outside the calls that were copied?
fn names_beside_copies(v: &Value, holder: u16) -> bool {
    if matches!(v, Value::Block(b) if b.name == "inline_container") {
        return false;
    }
    if matches!(v, Value::Var(x) if *x == holder) {
        return true;
    }
    let mut found = false;
    v.for_each_child(&mut |c| found |= names_beside_copies(c, holder));
    found
}

pub(crate) fn rewrite_program(data: &mut Data, database: &crate::database::Stores) {
    super::acting_links::name_idle_paths_again(data, database);
    if !crate::keys::link_in_place_enabled()
        || crate::env_once!(crate::keys::env_set("LOFT_NO_LINK_KEEP"))
    {
        return;
    }
    let candidates: Vec<u32> = (0..data.definitions())
        .filter(|&d| {
            let def = data.def(d);
            matches!(def.def_type, DefType::Function)
                && !def.variables.done
                && def
                    .code
                    .any_node(&mut |n| matches!(n, Value::Call(c, _) if data.def(*c).returned_ref))
        })
        .collect();
    if candidates.is_empty() {
        return;
    }
    let plans: Vec<(u32, Plan)> = {
        let _param_writes = crate::parser::param_writes_summary_lazy(data);
        let _written_params = crate::use_analysis::written_params_summary_lazy(data);
        let facts = Facts {
            data,
            removed: super::disturbance::removed_params_map(data),
            disturbed: crate::keys::callee_disturb_enabled()
                .then(|| super::disturbance::disturbed_params_map(data, Some(database))),
            loose: loosely_moved(data),
        };
        candidates
            .into_iter()
            // A body with a refused write is not run.
            .filter(|&d| {
                super::acting_links::refusals(data, d, facts.disturbed.as_ref()).is_empty()
            })
            .map(|d| (d, facts.plan(&data.def(d).code, &data.def(d).variables)))
            .filter(|(_, plan)| !plan.links.is_empty())
            .collect()
    };
    for (d, plan) in plans {
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        let mut vars = data.definitions[d as usize].variables.clone();
        let mut made = Vec::new();
        copy_links(&mut code, &plan, &mut made, &mut vars, data);
        for (link, names) in &plan.walks {
            for &(at, holder, copy) in &made {
                if at == *link {
                    for &x in names {
                        let beside = bound_beside(&code, x, holder);
                        if let Some(tp) = viewing(vars.tp(x), holder, copy, beside) {
                            vars.set_type(x, tp);
                        }
                    }
                }
            }
        }
        if let Value::Block(b) = code.unspan_mut() {
            // Released at the end of the function, whatever block the copy is made in.
            let entry = made.iter().map(|&(_, _, copy)| v_set(copy, Value::Null));
            b.operators.splice(0..0, entry);
        }
        data.definitions[d as usize].variables = vars;
        data.definitions[d as usize].code = code;
    }
}
