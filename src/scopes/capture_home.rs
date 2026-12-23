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

use super::backings::literal_backing_of;
use crate::data::{Data, Deps, Value};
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
