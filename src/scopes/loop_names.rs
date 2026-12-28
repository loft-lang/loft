// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#2961, `@FR-B-Scope` — a fn local first bound in a loop is that loop's: the same name
//! bound after the loop is another local.
//!
//! The parser gives one name one variable, so `for … { g = fn… }` twice was one `g`.  The scan
//! splits the other locals where it meets the later bind (`Scopes::split_variable`), but the
//! releases of a fn local are placed at the frame's end, where they are asked of the variable:
//! one `g` answered for the closure records of both loops, and a captured closure was released
//! by each.  Split here, ahead of every pass that reads the closures, each loop's `g` answers for
//! its own.
//!
//! A local whose type runs a drop hook is split the same way per BLOCK (`@FR-H-Drop`'s scope-end
//! clause): `if a { d = … } if b { d = … }` was one `d`, declared around both and bound over by the
//! second, and the first value's hook never ran.

use crate::data::{Data, Deps, Type, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// One mention of a local: the scopes around it that a bind can be local to, outermost first —
/// the loops for a fn local, every block for one whose type runs a hook — whether it binds the
/// local, and what it binds it to: the closure record, or the buffer a vector's elements are in.
struct Mention {
    within: Vec<u32>,
    binds: bool,
    /// A `null` that may yet turn out to lead a construction in place ([`Found::walk`]).
    null: bool,
    record: Option<u16>,
    backing: Option<u16>,
    /// The variables the value bound names.
    reads: Vec<u16>,
    /// What the value bound views ([`views_of_value`]).
    views: Vec<u16>,
    /// A closure built here takes the local's store (`OpSetDbRef` into its record).
    captured: bool,
}

/// Give each fn local a variable per loop that binds its name anew, and each local whose type runs
/// a hook one per block.
pub(super) fn one_local_per_scope(data: &mut Data, fresh: &[u32]) {
    let (per_loop, per_block) = (
        crate::keys::loop_fn_names(),
        crate::keys::block_hook_names(),
    );
    for &d in fresh {
        let vars = &data.def(d).variables;
        let split: Vec<Option<Split>> = (0..vars.count())
            .map(|v| {
                let tp = vars.tp(v);
                if vars.is_argument(v) {
                    None
                } else if matches!(tp.base(), Type::Function(..)) {
                    per_loop.then_some(Split::PerLoop)
                } else {
                    (per_block
                        && !vars.is_compiler_generated(v)
                        && data.type_owns_droppable_anywhere(tp))
                    .then_some(Split::PerBlock)
                }
            })
            .collect();
        if split.iter().all(Option::is_none) {
            continue;
        }
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        let mut vars = data.definitions[d as usize].variables.clone();
        if split_names(&mut code, &mut vars, split, data) {
            data.definitions[d as usize].variables = vars;
        }
        data.definitions[d as usize].code = code;
    }
}

/// The scopes a local's binds are apart in.
#[derive(Clone, Copy, PartialEq)]
enum Split {
    PerLoop,
    PerBlock,
}

/// Whether the variables changed: a name was split, or a local got the type of its own bind.
fn split_names(
    code: &mut Value,
    vars: &mut Function,
    split: Vec<Option<Split>>,
    data: &Data,
) -> bool {
    let mut found = Found {
        vars,
        data,
        database: data.def_nr("OpDatabase"),
        capture: data.def_nr("OpSetDbRef"),
        scopes: 0,
        split,
        mentions: HashMap::default(),
    };
    // The body's own block is the function's scope, which every mention is in.
    if let Value::Block(body) = code.unspan() {
        for op in &body.operators {
            found.walk(op, &mut Vec::new());
        }
    } else {
        found.walk(code, &mut Vec::new());
    }
    let found = found.mentions;
    let mut split: Vec<(u16, Vec<u16>)> = Vec::new();
    let mut retyped = false;
    let mut locals: Vec<u16> = found.keys().copied().collect();
    locals.sort_unstable();
    for g in locals {
        let mentions = &found[&g];
        let Some(scopes) = scopes_of(mentions) else {
            retyped |= view_own_record(code, vars, g, mentions);
            continue;
        };
        let mut names = vec![g; mentions.len()];
        let shared = vars.tp(g).clone();
        let mut locals = vec![g];
        let per_block = !matches!(shared.base(), Type::Function(..));
        let captured = per_block && vars.is_captured(g);
        let by_name = mentions.iter().any(|m| m.captured);
        for (nr, scope) in scopes.iter().enumerate() {
            let local = if nr == 0 { g } else { vars.copy_variable(g) };
            // The local views the record its own last bind built, not the other loops'.
            let last = scope.iter().rfind(|&&m| mentions[m].binds);
            if let Some(record) = last.and_then(|&m| mentions[m].record) {
                let tp = vars.tp(g).with_deps(&Deps::frame1(record));
                vars.set_type(local, tp);
            }
            // What its own binds view (`@FR-O-Complete`), and not what the other blocks' do.
            if per_block {
                let binds = || scope.iter().map(|&m| &mentions[m]).filter(|m| m.binds);
                // The shared type names what the name's LAST bind views, so the others say it
                // themselves.
                let mut deps = shared.depend();
                deps.retain(|d| binds().any(|m| m.reads.contains(d)));
                for &d in binds().flat_map(|m| &m.views) {
                    if d != g && !deps.contains(&d) {
                        deps.push(d);
                    }
                }
                if let Some(b) = binds().filter_map(|m| m.backing).next_back()
                    && !deps.contains(&b)
                {
                    deps.push(b);
                }
                vars.set_type(local, shared.with_deps(&Deps::frame(deps)));
            }
            if captured {
                // The closure's release answers for the store it took, and for no other block's.
                if !by_name || scope.iter().any(|&m| mentions[m].captured) {
                    vars.set_captured(local);
                } else {
                    vars.clear_captured(local);
                }
            }
            if nr > 0 {
                locals.push(local);
            }
            for &m in scope {
                names[m] = local;
            }
        }
        rename(code, g, &mut names.into_iter());
        split.push((g, locals));
    }
    // Once every name is split: a view may be one of them.
    for (g, locals) in &split {
        name_views(code, vars, *g, locals);
    }
    retyped || !split.is_empty()
}

/// An arm of a `parallel` block is a part of the body its variables were made for
/// (`arm_bodies`), and the type of a fn local says which closure record the name's LAST bind
/// built: with one name bound in two arms, a record of the other arm.  Here the local views the
/// record its own last bind built, so that record has one release (`@FR-C-Arms`).
fn view_own_record(code: &Value, vars: &mut Function, g: u16, mentions: &[Mention]) -> bool {
    if !matches!(vars.tp(g).base(), Type::Function(..)) {
        return false;
    }
    let last = mentions.iter().rfind(|m| m.binds);
    if let Some(record) = last.and_then(|m| m.record)
        && !vars.tp(g).depend().iter().any(|&d| names(code, d))
    {
        let tp = vars.tp(g).with_deps(&Deps::frame1(record));
        vars.set_type(g, tp);
        return true;
    }
    false
}

/// A variable whose type names `g` — an element handle, a view — views the one of `locals` that
/// every statement naming it stands with.
fn name_views(code: &Value, vars: &mut Function, g: u16, locals: &[u16]) {
    for x in 0..vars.count() {
        if locals.contains(&x) || !vars.tp(x).depend().contains(&g) {
            continue;
        }
        let Some(&host) =
            innermost_with(code, x).and_then(|within| locals.iter().find(|&&l| names(within, l)))
        else {
            continue;
        };
        let deps = vars.tp(x).depend();
        let deps = deps.iter().map(|d| if *d == g { host } else { *d });
        let tp = vars.tp(x).with_deps(&Deps::frame(deps.collect()));
        vars.set_type(x, tp);
    }
}

/// The innermost block or loop that holds every mention of `x`.
fn innermost_with(n: &Value, x: u16) -> Option<&Value> {
    if !names(n, x) {
        return None;
    }
    if mentioned(n.unspan()) == Some(x) {
        return Some(n);
    }
    let mut holding: Vec<&Value> = Vec::new();
    n.unspan().for_each_child(&mut |c| {
        if names(c, x) {
            holding.push(c);
        }
    });
    let is_scope = matches!(n.unspan(), Value::Block(_) | Value::Loop(_));
    match holding[..] {
        // One child holds them all: the scope is in there, unless no block is.
        [one] => innermost_with(one, x)
            .filter(|b| !is_scope || matches!(b.unspan(), Value::Block(_) | Value::Loop(_)))
            .or(Some(n)),
        _ => Some(n),
    }
}

fn names(n: &Value, x: u16) -> bool {
    let mut hit = false;
    n.walk(&mut |c| hit |= mentioned(c.unspan()) == Some(x));
    hit
}

/// The mentions of one name, one list per binding (`@FR-B-Scope`): a bind in a loop holds the
/// mentions inside that loop (or block), and what follows starts with a bind of its own.  `None`
/// where the name is one local.
fn scopes_of(mentions: &[Mention]) -> Option<Vec<Vec<usize>>> {
    let mut left: Vec<usize> = (0..mentions.len()).collect();
    let mut out = Vec::new();
    while let Some(&first) = left.first() {
        if !mentions[first].binds {
            return None;
        }
        let scope = &mentions[first].within;
        let (mine, other): (Vec<usize>, Vec<usize>) = left
            .iter()
            .partition(|&&m| mentions[m].within.starts_with(scope));
        out.push(mine);
        left = other;
    }
    (out.len() > 1).then_some(out)
}

struct Found<'a> {
    vars: &'a Function,
    data: &'a Data,
    database: u32,
    capture: u32,
    scopes: u32,
    /// How each local's name is split, where it is.
    split: Vec<Option<Split>>,
    mentions: HashMap<u16, Vec<Mention>>,
}

impl Found<'_> {
    fn walk(&mut self, n: &Value, within: &mut Vec<(u32, bool)>) {
        let n = n.unspan();
        if let Some(v) = mentioned(n)
            && let Some(Some(split)) = self.split.get(v as usize).copied()
        {
            let bound = match n {
                Value::Set(_, rhs) if !matches!(rhs.unspan(), Value::Null) => Some(rhs),
                _ => None,
            };
            let record = bound
                .and_then(|rhs| super::capture_copy::built(rhs))
                .map(|(_, w)| w)
                .filter(|w| *w != u16::MAX);
            self.mentions.entry(v).or_default().push(Mention {
                within: within
                    .iter()
                    .filter(|(_, is_loop)| *is_loop || split == Split::PerBlock)
                    .map(|(nr, _)| *nr)
                    .collect(),
                binds: bound.is_some(),
                null: bound.is_none() && matches!(n, Value::Set(..)),
                record,
                backing: bound
                    .filter(|_| matches!(self.vars.tp(v).base(), Type::Vector(_, _)))
                    .and_then(|rhs| super::backings::bind_backing_of(rhs, self.vars, self.data)),
                reads: bound
                    .filter(|_| split == Split::PerBlock)
                    .map_or_else(Vec::new, |rhs| named_in(rhs)),
                views: bound
                    .filter(|_| split == Split::PerBlock && crate::keys::block_hook_views())
                    .map_or_else(Vec::new, |rhs| views_of_value(rhs, self.vars, self.data)),
                captured: false,
            });
        }
        // `d = S { … }` is lowered to a `null` and the record's construction in place: that
        // `null` is the bind, where an author's `d = null` is none.
        if let Value::Call(op, args) = n
            && *op == self.database
            && let Some(Value::Var(v)) = args.first().map(Value::unspan)
            && let Some(last) = self.mentions.get_mut(v).and_then(|m| m.last_mut())
        {
            last.binds |= last.null;
        }
        if matches!(n, Value::Loop(_) | Value::Block(_)) {
            self.scopes += 1;
            within.push((self.scopes, matches!(n, Value::Loop(_))));
            n.for_each_child(&mut |c| self.walk(c, within));
            within.pop();
        } else {
            n.for_each_child(&mut |c| self.walk(c, within));
        }
        if let Value::Call(op, args) = n
            && *op == self.capture
            && let Some(Value::Var(v)) = args.get(2).map(Value::unspan)
            && let Some(last) = self.mentions.get_mut(v).and_then(|m| m.last_mut())
        {
            last.captured = true;
        }
    }
}

/// What a bind of `value` views, as the type of a name bound once says it: the local the place it
/// reads lies in (a droppable is never copied out of one, `@FR-B-View`), or what the compiler's own
/// temp it takes over views (a captured loop variable's `__cur_k`).  A block is read as its last
/// operator (a loop's `{#iter next … }`).  Empty for every other value: a construction and a call
/// answer a value of their own.
fn views_of_value(value: &Value, vars: &Function, data: &Data) -> Vec<u16> {
    match value.unspan() {
        Value::Block(bl) => bl
            .operators
            .last()
            .map_or_else(Vec::new, |last| views_of_value(last, vars, data)),
        Value::Var(t) if vars.is_compiler_generated(*t) => vars.tp(*t).depend(),
        v => crate::use_analysis::view_source_place(data, v)
            .map(|(root, _)| root)
            .into_iter()
            .collect(),
    }
}

fn named_in(n: &Value) -> Vec<u16> {
    let mut out = Vec::new();
    n.walk(&mut |c| out.extend(mentioned(c)));
    out
}

/// The local the node itself names, its children apart.
pub(super) fn mentioned(n: &Value) -> Option<u16> {
    n.frame_var()
}

/// [`mentioned`], to write.
fn mentioned_mut(n: &mut Value) -> Option<&mut u16> {
    match n {
        Value::Var(v)
        | Value::Set(v, _)
        | Value::CallRef(v, _)
        | Value::FnRef(_, v, _)
        | Value::FnRefDnr(v)
        | Value::TupleGet(v, _)
        | Value::TuplePut(v, _, _)
        | Value::Iter(v, ..) => Some(v),
        // As in `mentioned`.
        Value::Span(..) => None,
        _ => None,
    }
}

/// Every mention of `from` names `to`.
pub(super) fn rename_all(n: &mut Value, from: u16, to: u16) {
    rename(n, from, &mut std::iter::repeat(to));
}

/// Give each mention of `from` the next of `names`, in the order of [`Found::walk`].
fn rename(n: &mut Value, from: u16, names: &mut dyn Iterator<Item = u16>) {
    let n = n.unspan_mut();
    if let Some(v) = mentioned_mut(n)
        && *v == from
        && let Some(to) = names.next()
    {
        *v = to;
    }
    n.for_each_child_mut(&mut |c| rename(c, from, names));
}
