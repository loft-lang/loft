// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-FreeTwice` + `@FR-H-Move` — an arm that hands a temporary's store up by name takes it
//! out of the temporary, so the temporary's release after the value is plain on every path.
//!
//! `(if c { ident(V { … }) } else { V { x: 3 } }) ?? d` returned as a block's value binds the
//! `??` temp to the store of whichever arm ran, and the frame's releases follow the value.  A
//! release of the literal's work ref there frees the store handed out on the one run and an empty
//! name on the other.  The arm knows which: it reads the store out through an alias and leaves the
//! work ref the null sentinel, whose release does nothing.  Nothing is asked when the program runs
//! (doc/claude/RUNTIME_LIFETIME.md).
//!
//! A CALL's operands are not handed up by name: a call bound to a name of its own copies an
//! answer that lies in an operand, so the operand's release stays as it is.

use crate::data::{Data, Value, v_set};
use crate::variables::Function;

/// What [`take_in_arms`] did.
#[derive(Default)]
pub(super) struct Taken {
    /// The locals no release frees whose store reaches the return.
    pub(super) handed: Vec<u16>,
    /// The temps the stores were read out through.
    pub(super) held: Vec<u16>,
    /// Handed up where no arm can take them: the releases of these keep their guard.
    pub(super) undecided: Vec<u16>,
}

/// The one variable a leaf names: itself, or through `OpRefAlias`.
fn leaf_name(node: &Value, alias: u32) -> Option<u16> {
    match node.unspan() {
        Value::Var(v) => Some(*v),
        Value::Call(d, args) if *d == alias => match args.first().map(Value::unspan) {
            Some(Value::Var(v)) => Some(*v),
            _ => None,
        },
        _ => None,
    }
}

/// Each leaf of the value `node` hands up: a block's last value, each arm of a branch.
fn each_leaf(node: &mut Value, act: &mut dyn FnMut(&mut Value)) {
    match node {
        Value::Span(b) => each_leaf(&mut b.1, act),
        Value::If(_, then, other) => {
            each_leaf(then, act);
            each_leaf(other, act);
        }
        Value::Block(bl) => last_leaf(&mut bl.operators, act),
        Value::Insert(ops) => last_leaf(ops, act),
        _ => act(node),
    }
}

fn last_leaf(ops: &mut [Value], act: &mut dyn FnMut(&mut Value)) {
    if let Some(last) = ops
        .iter_mut()
        .rev()
        .find(|op| !matches!(op.unspan(), Value::Line(_)))
    {
        each_leaf(last, act);
    }
}

/// Every bind of `to` in `ops`, by its value.
fn each_bind(ops: &mut [Value], to: u16, act: &mut dyn FnMut(&mut Value)) {
    for op in ops {
        if let Value::Set(x, val) = op
            && *x == to
        {
            act(val);
        }
        op.for_each_child_mut(&mut |child| each_bind(std::slice::from_mut(child), to, act));
    }
}

/// How often `node` binds `v` to a value.
fn binds(node: &Value, v: u16) -> usize {
    let mut count = 0;
    node.walk(&mut |m| {
        if let Value::Set(x, val) = m
            && *x == v
            && !matches!(val.unspan(), Value::Null)
        {
            count += 1;
        }
    });
    count
}

/// Each leaf of the value `node` hands up, read only.
fn read_leaves(node: &Value, act: &mut dyn FnMut(&Value)) {
    fn last(ops: &[Value], act: &mut dyn FnMut(&Value)) {
        if let Some(op) = ops
            .iter()
            .rev()
            .find(|op| !matches!(op.unspan(), Value::Line(_)))
        {
            read_leaves(op, act);
        }
    }
    match node.unspan() {
        Value::If(_, then, other) => {
            read_leaves(then, act);
            read_leaves(other, act);
        }
        Value::Block(bl) => last(&bl.operators, act),
        Value::Insert(ops) => last(ops, act),
        leaf => act(leaf),
    }
}

/// The names whose store the binds of `code` hand up into `v`, through any number of names.
fn reached(code: &Value, v: u16, alias: u32) -> Vec<u16> {
    let mut out = vec![v];
    let mut i = 0;
    while let Some(&to) = out.get(i) {
        i += 1;
        let mut found = Vec::new();
        code.walk(&mut |n| {
            if let Value::Set(x, val) = n
                && *x == to
            {
                read_leaves(val, &mut |leaf| found.extend(leaf_name(leaf, alias)));
            }
        });
        for from in found {
            if !out.contains(&from) {
                out.push(from);
            }
        }
    }
    out
}

/// The names the binds of `v` in `ops` hand up, where each of them hands up a whole local by name.
/// None where one reads a part of a value or is a call: its store is not `v`'s to give away.
pub(super) fn chosen_names(ops: &[Value], v: u16, data: &Data) -> Option<Vec<u16>> {
    let alias = data.def_nr("OpRefAlias");
    let (mut names, mut whole) = (Vec::new(), true);
    for op in ops {
        op.walk(&mut |n| {
            if let Value::Set(x, val) = n
                && *x == v
                && !matches!(val.unspan(), Value::Null)
            {
                read_leaves(val, &mut |leaf| match leaf_name(leaf, alias) {
                    Some(name) => names.push(name),
                    None => {
                        whole &= match leaf {
                            Value::Call(d, args) => {
                                args.is_empty() && data.def(*d).name() == "OpNullRefSentinel"
                            }
                            other => matches!(other, Value::Null),
                        }
                    }
                });
            }
        });
    }
    (whole && !names.is_empty()).then_some(names)
}

/// Take the store of each local `released` frees out of it where an arm of `ops` hands it up into
/// `ret`, directly or through a temp the arm's value was bound to.
pub(super) fn take_in_arms(
    ops: &mut [Value],
    ret: u16,
    released: &[u16],
    d_nr: u32,
    function: &mut Function,
    data: &Data,
) -> Taken {
    let alias = data.def_nr("OpRefAlias");
    let sentinel = Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
    let mut out = Taken::default();
    let mut names = vec![ret];
    let mut i = 0;
    while let Some(&to) = names.get(i) {
        i += 1;
        let here: usize = ops.iter().map(|op| binds(op, to)).sum();
        each_bind(ops, to, &mut |val| {
            // A bare name on the right is a bind of its own, which copies.
            if matches!(val.unspan(), Value::Var(_)) {
                return;
            }
            each_leaf(val, &mut |leaf| {
                let Some(from) = leaf_name(leaf, alias) else {
                    return;
                };
                if from == to {
                    return;
                }
                if released.contains(&from) {
                    let held = function.add_temp_var(
                        &format!("__took_{}", function.count()),
                        &function.tp(from).clone(),
                    );
                    function.set_skip_free(held);
                    out.held.push(held);
                    let name = Value::Var(from);
                    *leaf = Value::Insert(vec![
                        v_set(held, Value::Call(alias, vec![name])),
                        v_set(from, sentinel.clone()),
                        Value::Var(held),
                    ]);
                } else if !names.contains(&from) {
                    names.push(from);
                }
            });
        });
        // A name another block binds too holds what those binds hand it.
        if to != ret && binds(data.body(d_nr).code(), to) > here {
            let held = reached(data.body(d_nr).code(), to, alias);
            out.undecided
                .extend(held.into_iter().filter(|v| released.contains(v)));
        }
    }
    names.remove(0);
    out.handed = names;
    out
}
