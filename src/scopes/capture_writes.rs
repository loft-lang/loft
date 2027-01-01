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

use super::capture_keep::{CaptureKeeps, ends_with_its_place, views_a_place};
use super::places::is_subject_temp;
use crate::data::{Data, Type, Value};
use crate::fxhash::{FxHashMap, FxHashSet};
use crate::ir_shape::stores_compared;
use crate::variables::Function;

/// A write through a capture: its operators, in the order they run.
pub(crate) struct Write {
    /// The capture, or the subject's temp where the capture holds a text.
    pub(crate) through: u16,
    pub(crate) ops: Vec<*const Value>,
    /// What moves the list in one of the operators may end the capture.
    pub(crate) ends: bool,
}

impl Write {
    /// The operators of this write that stand in `code`.
    pub(crate) fn ops_in<'a>(&self, code: &'a Value) -> Vec<&'a Value> {
        let mut out = Vec::new();
        code.walk(&mut |n| {
            let ops: &[Value] = match n {
                Value::Block(b) | Value::Loop(b) => &b.operators,
                Value::Insert(ops) => ops,
                _ => return,
            };
            out.extend((ops.iter()).filter(|op| self.ops.contains(&std::ptr::from_ref(*op))));
        });
        out
    }
}

/// The writes through a capture, and the nodes that belong to each.
#[derive(Default)]
pub(super) struct Beside {
    nodes: FxHashMap<(*const Value, u16), usize>,
    writes: Vec<Write>,
    /// What is written through that a move written in the statement itself does not end: the temps
    /// an `is` reads its subject from, and the captures found through one.
    spared: FxHashSet<u16>,
    /// The writes that one of their own operators moves, where a pass asks for them; `false` for
    /// one that may be reached with the capture ended already.
    moved: Option<FxHashMap<usize, bool>>,
}

impl Beside {
    /// Is `node` part of a write through `view`?
    pub(super) fn holds(&self, node: *const Value, view: u16) -> bool {
        self.nodes.contains_key(&(node, view))
    }

    /// The captures of an `is` that `stmt`, or a statement inside it, writes through; of any
    /// pattern where the writes are what is asked for.
    pub(super) fn written_in(&self, stmt: &Value) -> Vec<u16> {
        let written = |v: &u16| stmt.any_node(&mut |n| self.holds(std::ptr::from_ref(n), *v));
        self.spared.iter().copied().filter(written).collect()
    }

    /// `node` moves what `view` names.  Answers whether the view has ended for what follows.
    pub(super) fn moves(
        &mut self,
        node: *const Value,
        view: u16,
        grown: bool,
        keeps: Option<&CaptureKeeps>,
    ) -> bool {
        let Some(moved) = &mut self.moved else {
            return false;
        };
        let Some(&w) = self.nodes.get(&(node, view)) else {
            return false;
        };
        // Another statement may have ended it on the way here.
        let own = |at: &*const Value| self.nodes.get(&(*at, view)) == Some(&w);
        let live = keeps.is_none_or(|k| k.enders(view).iter().all(own));
        *moved.entry(w).or_insert(true) &= live;
        self.writes[w].ends |= !grown;
        !grown
    }

    /// From here on [`Self::moves`] keeps what it is told.
    pub(super) fn collect(&mut self) {
        self.moved = Some(FxHashMap::default());
        self.spared = self.nodes.keys().map(|(_, v)| *v).collect();
    }

    /// The writes one of whose own operators moves what they write to.
    pub(super) fn moved(self) -> Vec<Write> {
        let moved = self.moved.unwrap_or_default();
        (self.writes.into_iter().enumerate())
            .filter(|(w, _)| moved.get(w).copied().unwrap_or(false))
            .map(|(_, write)| write)
            .collect()
    }

    /// The write `ops` make: part of the write `same`, or of one that has one of them already.
    fn add(&mut self, through: u16, ops: Vec<&Value>, same: Option<usize>) -> usize {
        let known = |op: &&Value| self.nodes.get(&(std::ptr::from_ref(*op), through)).copied();
        let w = (same.or_else(|| ops.iter().find_map(known))).unwrap_or(self.writes.len());
        if w == self.writes.len() {
            self.writes.push(Write {
                through,
                ops: Vec::new(),
                ends: false,
            });
        }
        // The text the write gives back is written by the operators in front of it.
        let text = ops.first().and_then(|op| given_back(op));
        for op in ops.into_iter().rev() {
            let at = std::ptr::from_ref(op);
            if self.writes[w].ops.contains(&at) {
                continue;
            }
            self.writes[w].ops.push(at);
            op.walk(&mut |n| {
                for v in [Some(through), text].into_iter().flatten() {
                    self.nodes.insert((std::ptr::from_ref(n), v), w);
                    // The walk names a statement by its place in its block, the span around it
                    // included.
                    let ops: &[Value] = match n {
                        Value::Block(b) | Value::Loop(b) => &b.operators,
                        Value::Insert(ops) => ops,
                        _ => &[],
                    };
                    for op in ops {
                        self.nodes.insert((std::ptr::from_ref(op), v), w);
                    }
                    if let Value::If(_, yes, no) = n {
                        self.nodes.insert((std::ptr::from_ref(&**yes), v), w);
                        self.nodes.insert((std::ptr::from_ref(&**no), v), w);
                    }
                }
            });
        }
        self.writes[w].ops.sort_unstable();
        w
    }
}

/// The writes through a capture that move the list it was found in (`@FR-E-Place`), per function.
pub(crate) fn moving_writes(
    data: &Data,
    database: &crate::database::Stores,
) -> Vec<(u32, Vec<Write>)> {
    let asked: Vec<u32> = (0..data.definitions())
        .filter(|&d| {
            let def_body = data.body(d);
            matches!(data.def(d).def_type, crate::data::DefType::Function)
                && !def_body.variables.done
                && !beside_writes(&def_body.code, &def_body.variables, data)
                    .writes
                    .is_empty()
        })
        .collect();
    if asked.is_empty() {
        return Vec::new();
    }
    let removed = super::disturbance::removed_params_map(data);
    let disturbed = crate::keys::callee_disturb_enabled()
        .then(|| super::disturbance::nulled_params_map(data, Some(database)));
    asked
        .into_iter()
        .map(|d| {
            let def_body = data.body(d);
            let walk = super::view_walk::ViewWalk::capture_writes(
                &def_body.code,
                &def_body.variables,
                data,
                &removed,
                disturbed.as_ref(),
                database,
                data.def(d).position.line,
            );
            let mut writes = walk.moved();
            writes.retain(|w| !w.ends || !runs_again(&def_body.code, w));
            (d, writes)
        })
        .filter(|(_, writes)| !writes.is_empty())
        .collect()
}

/// Does `write` stand in a loop of `code` that the capture was bound in front of?  A later round
/// then finds the capture ended by the one before it.
fn runs_again(code: &Value, write: &Write) -> bool {
    let binds = |n: &Value| matches!(n, Value::Set(v, x) if *v == write.through && !matches!(x.unspan(), Value::Null));
    code.any_node(&mut |n| {
        matches!(n, Value::Loop(_))
            && !write.ops_in(n).is_empty()
            && !n.any_node(&mut |op| binds(op))
    })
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
                    && root_of(place, data).is_some_and(|r| out.spared.contains(&r)))
        {
            out.spared.insert(*v);
        }
        let ops: &[Value] = match n {
            Value::Block(b) | Value::Loop(b) => &b.operators,
            Value::Insert(ops) => ops,
            _ => return,
        };
        // Statements are parted by their lines, but for those on one line.
        for ops in ops.split(|op| matches!(op.unspan(), Value::Line(_))) {
            // The operators that add the elements of one literal are one write.
            let mut adding: Option<(u16, usize)> = None;
            for last in 1..=ops.len() {
                let Some(capture) = written(&ops[..last], vars, data) else {
                    continue;
                };
                let adds = adds_to(&ops[last - 1], data);
                let same = adding.filter(|(v, _)| adds == Some(false) && *v == capture);
                let w = out.add(
                    capture,
                    parts(&ops[..last], vars, data),
                    same.map(|(_, w)| w),
                );
                adding = adds.map(|_| (capture, w));
            }
        }
    });
    let written: FxHashSet<u16> = out.nodes.keys().map(|(_, v)| *v).collect();
    out.spared.retain(|v| written.contains(v));
    out
}

/// The capture the last operator of `ops` writes through, or binds a link through.  A captured
/// text is a copy of the characters that is written back to the subject, so there it is the
/// subject.
fn written(ops: &[Value], vars: &Function, data: &Data) -> Option<u16> {
    let (op, before) = ops.split_last()?;
    let place = match op.unspan() {
        // A link to a place is what the writes through it go to.
        Value::Set(link, place) if vars.is_written_link(*link) => place,
        op => written_place(op, data)?,
    };
    let mut root = root_of(place, data)?;
    if vars.is_place_temp(root) {
        // The place of a write that names it more than once.
        root = before.iter().rev().find_map(|op| match op.unspan() {
            Value::Set(held, place) if *held == root => root_of(place, data),
            _ => None,
        })?;
    }
    (views_a_place(vars, root) || is_write_back(op) && names_a_matched_place(vars, root))
        .then_some(root)
}

/// Does `op` add an element to the list a literal is appended to, or, where `true`, make the room
/// for all of them first?
fn adds_to(op: &Value, data: &Data) -> Option<bool> {
    let call = match op.unspan() {
        Value::Set(_, v) => v.unspan(),
        v => v,
    };
    let Value::Call(d, args) = call else {
        return None;
    };
    let name = data.def(*d).name();
    let adds = name.starts_with("OpPush")
        || matches!(name, "OpNewRecord" | "OpFinishRecord" | "OpPreAllocVector");
    (adds && matches!(args.first().map(Value::unspan), Some(Value::Var(_))))
        .then_some(name == "OpPreAllocVector")
}

/// Is `v` a capture, or the temp a pattern reads its subject from?
pub(crate) fn names_a_matched_place(vars: &Function, v: u16) -> bool {
    ends_with_its_place(vars, v) || is_subject_temp(vars, v)
}

/// Does `op` give the subject what a captured text holds now?
fn is_write_back(op: &Value) -> bool {
    matches!(op.unspan(), Value::Block(b) if b.name == WRITE_BACK)
}

/// The name of the block that gives the subject a captured text again.
pub(crate) const WRITE_BACK: &str = "text_mirror";

/// Its name once the place it writes is found another way than through the capture's subject, so
/// that a capture that ended does not take it along.
pub(crate) const WRITE_TO_PLACE: &str = "text_place";

/// The capture whose text `op` gives back to the subject.
pub(crate) fn given_back(op: &Value) -> Option<u16> {
    match op.unspan() {
        Value::Block(b) if b.name == WRITE_BACK => super::scan::mirrored_binding(b),
        _ => None,
    }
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
pub(crate) fn root_of(place: &Value, data: &Data) -> Option<u16> {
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
