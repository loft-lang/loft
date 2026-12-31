// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-P-Cap-View` — the statements that write through a pattern's capture.
//!
//! ```text
//! if e.ds[0]!.s is Box { c } { c[0]!.l = grow(e, 9) }
//! ```
//!
//! `grow` moves the list `c` was found in, inside the write that goes through `c`.  A copy of `c`
//! in front of that statement would take the write, and the subject would not get it, so a call
//! inside such a statement ends no capture the statement writes through.  Nor does a move written in
//! the statement itself (`c[{ e.ds += [d]; 0 }]!.l = 9`), where `c` is found through the temp an
//! `is` reads its subject from.

use super::capture_keep::ends_with_its_place;
use super::places::is_subject_temp;
use crate::data::{Data, Type, Value};
use crate::fxhash::FxHashSet;
use crate::ir_shape::stores_compared;
use crate::variables::Function;

/// What belongs to the writes through captures.
#[derive(Default)]
pub(super) struct Beside {
    /// The nodes that belong to one, each with the capture.
    nodes: FxHashSet<(*const Value, u16)>,
    /// The temps an `is` reads its subject from, and the captures found through one, where
    /// something is written through them.
    by_subject: FxHashSet<u16>,
}

impl Beside {
    /// Does `node` belong to a write through the capture `v`?
    pub(super) fn holds(&self, node: *const Value, v: u16) -> bool {
        self.nodes.contains(&(node, v))
    }

    /// The captures of an `is` that `stmt`, or a statement inside it, writes through.
    pub(super) fn written_in(&self, stmt: &Value) -> Vec<u16> {
        let written = |v: &u16| stmt.any_node(&mut |n| self.holds(std::ptr::from_ref(n), *v));
        self.by_subject.iter().copied().filter(written).collect()
    }
}

/// The statements of `code`, and all they hold, that write through a capture.
pub(super) fn beside_writes(code: &Value, vars: &Function, data: &Data) -> Beside {
    let mut out = Beside::default();
    if !(0..vars.count()).any(|v| ends_with_its_place(vars, v)) {
        return out;
    }
    code.walk(&mut |n| {
        if let Value::Set(v, place) = n
            && (vars.label(*v).starts_with("_is_subj")
                || ends_with_its_place(vars, *v)
                    && root_of(place, data).is_some_and(|r| out.by_subject.contains(&r)))
        {
            out.by_subject.insert(*v);
        }
        let ops: &[Value] = match n {
            Value::Block(b) | Value::Loop(b) => &b.operators,
            Value::Insert(ops) => ops,
            _ => return,
        };
        // Statements are parted by their lines, but for those on one line.
        for ops in ops.split(|op| matches!(op.unspan(), Value::Line(_))) {
            for last in 1..=ops.len() {
                let Some(capture) = written(&ops[..last], vars, data) else {
                    continue;
                };
                for op in parts(&ops[..last], vars, data) {
                    op.walk(&mut |n| {
                        out.nodes.insert((std::ptr::from_ref(n), capture));
                    });
                }
            }
        }
    });
    let written: FxHashSet<u16> = out.nodes.iter().map(|(_, v)| *v).collect();
    out.by_subject.retain(|v| written.contains(v));
    out
}

/// The capture the last operator of `ops` writes through.  A captured text is a copy of the
/// characters that is written back to the subject, so there it is the subject.
fn written(ops: &[Value], vars: &Function, data: &Data) -> Option<u16> {
    let (op, before) = ops.split_last()?;
    let mut root = root_of(written_place(op.unspan(), data)?, data)?;
    if vars.is_place_temp(root) {
        // The place of a write that names it more than once.
        root = before.iter().rev().find_map(|op| match op.unspan() {
            Value::Set(held, place) if *held == root => root_of(place, data),
            _ => None,
        })?;
    }
    (ends_with_its_place(vars, root) || is_write_back(op) && is_subject_temp(vars, root))
        .then_some(root)
}

/// Does `op` give the subject what a captured text holds now?
fn is_write_back(op: &Value) -> bool {
    matches!(op.unspan(), Value::Block(b) if b.name == "text_mirror")
}

/// The last operator of `ops`, a write, and those in front of it that make what it reads from a
/// temporary: the value, the element that is added, the place.  A name of the author's is given its
/// value by a statement of its own.
fn parts<'a>(ops: &'a [Value], vars: &Function, data: &Data) -> Vec<&'a Value> {
    let mut made: Vec<u16> = Vec::new();
    let mut out = Vec::new();
    for op in ops.iter().rev() {
        let bare = op.unspan();
        let makes = match bare {
            Value::Set(v, _) => Some(*v),
            _ => written_place(bare, data).and_then(|place| root_of(place, data)),
        };
        if !out.is_empty() && !makes.is_some_and(|v| made.contains(&v)) {
            continue;
        }
        if let Value::Set(v, _) = bare {
            made.retain(|m| m != v);
        }
        let gives_back = out.is_empty() && is_write_back(op);
        op.walk(&mut |n| {
            if let Value::Var(v) | Value::TupleGet(v, _) = n
                && !made.contains(v)
                && vars.is_compiler_generated(*v)
                && (gives_back || !ends_with_its_place(vars, *v))
            {
                made.push(*v);
            }
        });
        out.push(op);
    }
    out
}

/// The place the operator `op` writes, adds to or makes room in.
fn written_place<'a>(op: &'a Value, data: &Data) -> Option<&'a Value> {
    let call = match op {
        Value::Drop(v) | Value::Set(_, v) => v.unspan(),
        v => v,
    };
    match call {
        // A record a function answered is copied into the new element unless it was built there.
        Value::If(test, copy, _) if stores_compared(test, data).is_some() => {
            written_place(copy.unspan(), data)
        }
        Value::Block(b) if b.name == "text_mirror" => {
            written_place(b.operators.first()?.unspan(), data)
        }
        Value::Block(b) if b.name == "insert" => {
            b.operators.iter().find_map(|op| match op.unspan() {
                Value::Set(..) => written_place(op.unspan(), data),
                _ => None,
            })
        }
        Value::Call(d, args) => {
            let name = data.def(*d).name();
            let writes = |names: &[&str]| names.iter().any(|w| name.starts_with(w));
            if name == "OpCopyRecord" {
                args.get(1)
            } else if writes(&["OpNewRecord", "OpInsertVector"]) {
                args.first()
            } else if matches!(op, Value::Set(..)) {
                None
            } else if name.starts_with("Op") {
                args.first().filter(|_| {
                    writes(&[
                        "OpSet",
                        "OpAppend",
                        "OpPush",
                        "OpClear",
                        "OpFill",
                        "OpFormat",
                        "OpFinishRecord",
                        "OpPreAllocVector",
                        "OpRemoveVector",
                        "OpReverseVector",
                        "OpReplaceVector",
                    ])
                })
            } else {
                // A function that is handed the place may write it.
                args.iter().enumerate().find_map(|(i, arg)| {
                    let takes = data.def(*d).attributes().get(i).is_some_and(|a| {
                        !a.hidden
                            && !a.constant
                            && !a.value_const
                            && (crate::data::holds_dbref(&a.typedef)
                                || matches!(a.typedef.base(), Type::RefVar(_)))
                    });
                    (takes && root_of(arg, data).is_some()).then_some(arg)
                })
            }
        }
        _ => None,
    }
}

/// The variable the path `place` starts at, an element step's `!` included.
fn root_of(place: &Value, data: &Data) -> Option<u16> {
    match place.unspan() {
        Value::Var(v) => Some(*v),
        Value::Call(d, args) if crate::use_analysis::names_a_place(data, *d) => {
            root_of(args.first()?, data)
        }
        Value::Block(b) if b.name == "ncr" => match b.operators.first()?.unspan() {
            Value::Set(_, read) => root_of(read, data),
            _ => None,
        },
        _ => None,
    }
}
