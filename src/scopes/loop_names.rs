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

use crate::data::{Data, Deps, Type, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// One mention of a local: the loops around it, outermost first, whether it binds the local, and
/// the closure record it binds it to.
struct Mention {
    loops: Vec<u32>,
    binds: bool,
    record: Option<u16>,
}

/// Give each fn local a variable per loop that binds its name anew.
pub(super) fn one_local_per_loop(data: &mut Data, fresh: &[u32]) {
    if !crate::keys::loop_fn_names() {
        return;
    }
    for &d in fresh {
        let def = &mut data.definitions[d as usize];
        split_names(&mut def.code, &mut def.variables);
    }
}

fn split_names(code: &mut Value, vars: &mut Function) {
    let mut found = Found::default();
    found.walk(code, vars, &mut Vec::new());
    let mut locals: Vec<u16> = found.mentions.keys().copied().collect();
    locals.sort_unstable();
    for g in locals {
        let mentions = &found.mentions[&g];
        let Some(scopes) = scopes_of(mentions) else {
            continue;
        };
        let mut names = vec![g; mentions.len()];
        for (nr, scope) in scopes.iter().enumerate() {
            let local = if nr == 0 { g } else { vars.copy_variable(g) };
            // The local views the record its own last bind built, not the other loops'.
            let last = scope.iter().rfind(|&&m| mentions[m].binds);
            if let Some(record) = last.and_then(|&m| mentions[m].record) {
                let tp = vars.tp(g).with_deps(&Deps::frame1(record));
                vars.set_type(local, tp);
            }
            for &m in scope {
                names[m] = local;
            }
        }
        rename(code, g, &mut names.into_iter());
    }
}

/// The mentions of one name, one list per binding (`@FR-B-Scope`): a bind in a loop holds the
/// mentions inside that loop, and what follows starts with a bind of its own.  `None` where the
/// name is one local.
fn scopes_of(mentions: &[Mention]) -> Option<Vec<Vec<usize>>> {
    let mut left: Vec<usize> = (0..mentions.len()).collect();
    let mut out = Vec::new();
    while let Some(&first) = left.first() {
        if !mentions[first].binds {
            return None;
        }
        let scope = &mentions[first].loops;
        let (mine, other): (Vec<usize>, Vec<usize>) = left
            .iter()
            .partition(|&&m| mentions[m].loops.starts_with(scope));
        out.push(mine);
        left = other;
    }
    (out.len() > 1).then_some(out)
}

#[derive(Default)]
struct Found {
    loops: u32,
    mentions: HashMap<u16, Vec<Mention>>,
}

impl Found {
    fn walk(&mut self, n: &Value, vars: &Function, loops: &mut Vec<u32>) {
        let n = n.unspan();
        if let Some(v) = mentioned(n)
            && v < vars.count()
            && !vars.is_argument(v)
            && matches!(vars.tp(v).base(), Type::Function(..))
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
                loops: loops.clone(),
                binds: bound.is_some(),
                record,
            });
        }
        if matches!(n, Value::Loop(_)) {
            self.loops += 1;
            loops.push(self.loops);
            n.for_each_child(&mut |c| self.walk(c, vars, loops));
            loops.pop();
        } else {
            n.for_each_child(&mut |c| self.walk(c, vars, loops));
        }
    }
}

/// The local the node itself names, its children apart.
fn mentioned(n: &Value) -> Option<u16> {
    match n {
        Value::Var(v)
        | Value::Set(v, _)
        | Value::CallRef(v, _)
        | Value::FnRef(_, v, _)
        | Value::FnRefDnr(v)
        | Value::TupleGet(v, _)
        | Value::TuplePut(v, _, _)
        | Value::Iter(v, ..) => Some(*v),
        // The walk reaches the node under a `Span` by itself.
        Value::Span(..) => None,
        // Every other node names no local, or only through a child.
        _ => None,
    }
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
