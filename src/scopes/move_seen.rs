// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Is the place a move builds in read before the store that fills it?  From the build on the
//! place holds the new value, so nothing may read it until the store: not the build itself, not
//! another name of the same record, and not whoever runs while a `yield` waits
//! (`@FR-R-MoveLast`, `@FR-E-Asgn`).  One question for every move rewrite, asked by
//! `move_reach`'s walk.

use super::alias_partition::{Partition, partition_but};
use crate::data::{Data, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// A step into a collection: which element is no fact of the code.
const ELEMENT: i32 = -1;

/// The names of one function that may name one record.
pub(super) struct Names<'a> {
    data: &'a Data,
    vars: &'a Function,
    classes: Partition,
}

/// The place one source is built in: the variable it starts at, the fields and elements from
/// there, and the other names that may reach the same record.
pub(super) struct Place {
    root: u16,
    steps: Vec<i32>,
    others: HashSet<u16>,
}

/// The place each source is built in.
pub(super) struct Places<'a> {
    data: &'a Data,
    of: HashMap<u16, Place>,
}

impl<'a> Names<'a> {
    /// `append` copies its elements, so it hands no name on.
    pub(super) fn new(code: &Value, vars: &'a Function, data: &'a Data, append: u32) -> Self {
        Names {
            data,
            vars,
            classes: partition_but(&[code], vars, data, Some(append)),
        }
    }

    /// The names beside `root` itself and `source` that may reach `root`'s record.
    pub(super) fn others(&mut self, root: u16, source: u16) -> HashSet<u16> {
        let class = self.classes.find(root);
        let mut out: HashSet<u16> = self.vars.store_viewers(root).into_iter().collect();
        out.extend((0..self.vars.next_var()).filter(|&v| self.classes.find(v) == class));
        out.remove(&root);
        out.remove(&source);
        out
    }

    pub(super) fn places(&mut self, dest: &HashMap<u16, Value>) -> Places<'a> {
        let mut of = HashMap::default();
        for (&source, slot) in dest {
            if let Some((root, steps)) = spine(slot, self.data, &mut |_| {}) {
                let others = self.others(root, source);
                of.insert(
                    source,
                    Place {
                        root,
                        steps,
                        others,
                    },
                );
            }
        }
        Places {
            data: self.data,
            of,
        }
    }
}

/// The variable `node` starts at and its steps, where it names a place inside that variable's
/// own record; `side` is given what else it computes on the way (an element's index).  What
/// follows a pointer is no such place.
fn spine<'v>(
    node: &'v Value,
    data: &Data,
    side: &mut impl FnMut(&'v Value),
) -> Option<(u16, Vec<i32>)> {
    match node.unspan() {
        Value::Var(v) => Some((*v, Vec::new())),
        Value::Call(op, args) => {
            let name = data.def(*op).name();
            let element = matches!(
                name,
                "OpGetVector"
                    | "OpGetVectorNullable"
                    | "OpVectorRef"
                    | "OpVectorRefNullable"
                    | "OpGetRecord"
            );
            let field = match args.get(1).map(Value::unspan) {
                Some(Value::Int(offset))
                    if name.starts_with("OpGet")
                        && !matches!(name, "OpGetDbRef" | "OpGetSlotRef" | "OpGetStackRef") =>
                {
                    Some(*offset)
                }
                _ => None,
            };
            if !element && field.is_none() {
                return None;
            }
            let (root, mut steps) = spine(args.first()?, data, side)?;
            args[1..].iter().for_each(&mut *side);
            steps.push(if element { ELEMENT } else { field? });
            Some((root, steps))
        }
        _ => None,
    }
}

/// Can the two be one place, or one hold the other?
fn meet(a: &[i32], b: &[i32]) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| x == y || *x == ELEMENT || *y == ELEMENT)
}

/// Does `node` itself, not what it holds, read one of `names`, or let other code run that may?
/// (An assignment reads nothing of the name it binds.)
pub(super) fn names_here(node: &Value, names: &HashSet<u16>) -> bool {
    match node.unspan() {
        Value::Var(v)
        | Value::CallRef(v, _)
        | Value::TupleGet(v, _)
        | Value::TuplePut(v, _, _)
        | Value::FnRef(_, v, _)
        | Value::FnRefDnr(v)
        | Value::Iter(v, ..) => names.contains(v),
        Value::Yield(_) => true,
        _ => false,
    }
}

impl Places<'_> {
    /// The place `node` reads, with what it computes on the way.
    pub(super) fn read<'v>(&self, node: &'v Value) -> Option<(u16, Vec<i32>, Vec<&'v Value>)> {
        let mut side = Vec::new();
        let (root, steps) = spine(node, self.data, &mut |v| side.push(v))?;
        Some((root, steps, side))
    }

    /// Does the place `steps` of `root` show what `source` builds?
    pub(super) fn shows(&self, source: u16, root: u16, steps: &[i32]) -> bool {
        self.of
            .get(&source)
            .is_some_and(|p| p.others.contains(&root) || (p.root == root && meet(steps, &p.steps)))
    }

    /// Does `node`, no place itself, show what `source` builds?
    pub(super) fn reaches(&self, source: u16, node: &Value) -> bool {
        self.of.get(&source).is_some_and(|p| {
            names_here(node, &p.others) || matches!(node, Value::Set(v, _) if *v == p.root)
        })
    }
}
