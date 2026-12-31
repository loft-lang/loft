// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! @I60 — Scope & dependency/lifetime tracker (deps): the spent-name half of the copy leases.
//!
//! `formal/heap.md` `@FR-H-Spent`: a name whose value has MOVED to a new owner is spent from the
//! end of the statement that moved it, and reading it is a compile-time error that names where
//! the value went.
//!
//! What a move is has one home, `src/lease.rs` (`Frame::spends`, the `(H-Move)` verdict read off
//! the line).  This module asks it at every placement the parser writes, and walks the body in
//! execution order to find the reads that follow.  It reads the body BEFORE the scope pass: that
//! pass adds its own reads of every local — releases, hook calls, displacement snapshots — and
//! an error that fired on one of those would refuse a program the rules permit.
//!
//! A move under a branch spends the name on that path only, and a read reached from any path
//! that spent it is refused: the compiler cannot know which path runs, so the read may be of a
//! value whose release has already moved elsewhere.  A reassignment refills the name.

use crate::data::{Block, Data, DefType, Value};
use crate::lease::{Frame, Placement};
use crate::lexer::Position;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// One read of a spent name.
#[derive(Clone, Debug)]
pub struct SpentRead {
    /// Where the read was written, when the statement carries a full position.
    pub pos: Option<Position>,
    /// The nearest line before the read.
    pub line: u32,
    /// The name as the author wrote it.
    pub name: String,
    /// The line of the statement that moved the value away.
    pub moved_line: u32,
    /// The record type that moved.  The read is raised only if that type still releases
    /// something once the scope pass has run: a closure record's capture is decided ADOPTED or
    /// BORROWED there, and a struct whose fn field only borrows releases nothing, so a copy of
    /// it is a copy of plain data (`@FR-L-CapOwn`).
    pub tp: u32,
}

/// Which function a finding belongs to: its file, line and name.  NOT the definition number —
/// one process parses many programs (the corpus runner does, one after another), and a number
/// is reused by every one of them, so a finding recorded and never raised would be raised
/// against another program's function.  Two definitions with one key are one function parsed
/// twice, whose findings are the same.
type Key = (String, u32, String);

fn key(def: &crate::data::Definition) -> Key {
    (
        def.position.file.to_string(),
        def.position.line,
        def.name.clone(),
    )
}

/// The reads found per function: filled before the scope pass, taken by the census that raises
/// the lease errors (`use_analysis::drop_copy_census`).
static FOUND: Mutex<Option<HashMap<Key, Vec<SpentRead>>>> = Mutex::new(None);

/// Record the spent reads of every function not yet through the scope pass.  Called at the top
/// of `scopes::check`, while each body is still the parser's.
pub fn record_all(data: &Data) {
    // A generator handle owns its frame (`@FR-G-Hold`) without any hook, so a program that
    // declares no `OpDrop` can still move one into a field or an element — and read it after.
    if !crate::keys::lease_refuse_enabled() || !(data.any_release() || data.any_generator_member())
    {
        return;
    }
    let mut found = Vec::new();
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) || def_body.variables.done {
            continue;
        }
        let reads = spent_reads(data, d_nr);
        found.push((key(def), reads));
    }
    let mut guard = FOUND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let map = guard.get_or_insert_with(HashMap::new);
    for (k, reads) in found {
        if reads.is_empty() {
            map.remove(&k);
        } else {
            map.insert(k, reads);
        }
    }
}

/// The spent reads recorded for `def`, removed so each is raised once.
pub fn take(def: &crate::data::Definition) -> Vec<SpentRead> {
    let mut guard = FOUND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .as_mut()
        .and_then(|m| m.remove(&key(def)))
        .unwrap_or_default()
}

/// The reads of a spent name in function `d_nr`'s body.
#[must_use]
pub fn spent_reads(data: &Data, d_nr: u32) -> Vec<SpentRead> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let def_body = data.body(d_nr);
    let mut flow = Flow {
        data,
        frame: Frame::new(data, def, def_body),
        func: &def_body.variables,
        copy_d: data.def_nr("OpCopyRecord"),
        append_d: data.def_nr("OpAppendVector"),
        loops: Vec::new(),
        line: 0,
        pos: None,
        seen: HashSet::new(),
        found: Vec::new(),
        candidate: None,
        met: false,
    };
    flow.stmt(&def_body.code, Some(HashMap::new()));
    flow.found
}

/// `@PLN239` P4 S5 — would moving `t` at the statement `at` (a `Set` the author wrote, `u =
/// f(t)`) be read after?  The same walk as [`spent_reads`], with that one move in place of the
/// ones `(H-Move)` writes: `Some(true)` where a later read on some path reaches `t` before a
/// refill, `Some(false)` where none does, and `None` where `at` is not a statement this walk
/// reads as one, so no later read is known to be late.
#[must_use]
pub fn read_after_move(data: &Data, d_nr: u32, at: &Value, t: u16) -> Option<bool> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let def_body = data.body(d_nr);
    let mut flow = Flow {
        data,
        frame: Frame::new(data, def, def_body),
        func: &def_body.variables,
        copy_d: data.def_nr("OpCopyRecord"),
        append_d: data.def_nr("OpAppendVector"),
        loops: Vec::new(),
        line: 0,
        pos: None,
        seen: HashSet::new(),
        found: Vec::new(),
        candidate: Some((std::ptr::from_ref(at) as usize, t)),
        met: false,
    };
    flow.stmt(&def_body.code, Some(HashMap::new()));
    flow.met.then_some(!flow.found.is_empty())
}

/// The names that may be spent at a point, with the line that moved each, or `None` where the
/// point cannot be reached (after a `return`, a `break` or a `continue`).
type State = Option<HashMap<u16, u32>>;

fn union(a: State, b: State) -> State {
    match (a, b) {
        (None, s) | (s, None) => s,
        (Some(mut a), Some(b)) => {
            for (v, l) in b {
                a.entry(v).or_insert(l);
            }
            Some(a)
        }
    }
}

struct Loop {
    breaks: State,
    continues: State,
}

struct Flow<'a> {
    data: &'a Data,
    frame: Frame<'a>,
    func: &'a crate::variables::Function,
    copy_d: u32,
    append_d: u32,
    loops: Vec<Loop>,
    line: u32,
    pos: Option<Position>,
    seen: HashSet<(u32, u32, u16)>,
    found: Vec<SpentRead>,
    /// [`read_after_move`]'s one move, the `Set` node's address and the name, which then
    /// replaces every move `(H-Move)` writes; `None` for [`spent_reads`].
    candidate: Option<(usize, u16)>,
    /// The candidate was met as a statement of a block this walk reads statement by statement.
    met: bool,
}

/// Is `n` the node at `at` (its span, or the node the span wraps)?
fn is_node(n: &Value, at: usize) -> bool {
    std::ptr::from_ref(n) as usize == at || std::ptr::from_ref(n.unspan()) as usize == at
}

impl Flow<'_> {
    fn locate(&mut self, node: &Value) {
        if let Some(p) = node.span_pos() {
            self.line = p.line;
            self.pos = Some(*p);
        } else if let Value::Line(n) = node {
            self.line = *n;
            self.pos = None;
        }
    }

    /// The operators of a block, grouped into the author's statements.  The parser writes a
    /// construction as SIBLING operators of the statement that holds it (a literal's mint, then
    /// one write per field), so an operator is not a statement: a statement runs from one line
    /// marker to the next.  Its reads are checked against what arrived at its start, and what it
    /// moves is spent at its end — `N { h: c, tag: c.id }` reads `c` after the field write that
    /// moved it, inside the one statement.
    fn block(&mut self, ops: &[Value], mut st: State) -> State {
        let mut group = Group::default();
        for op in ops {
            let starts_statement = matches!(op, Value::Line(_)) || op.span_pos().is_some();
            let control = matches!(
                op.unspan(),
                Value::If(..)
                    | Value::Loop(_)
                    | Value::Break(_)
                    | Value::Continue(_)
                    | Value::Return(_)
            ) || matches!(op.unspan(), Value::Block(b) if holds_statements(b));
            if starts_statement || control {
                st = group.apply(st);
            }
            if let Some((at, _)) = self.candidate
                && is_node(op, at)
            {
                self.met = true;
            }
            if control {
                st = self.stmt(op, st);
            } else {
                self.locate(op);
                if let Some(arrived) = &st {
                    // What this statement already assigned is live again for its later reads;
                    // what it moves is spent only at its end.
                    let mut live = group.start.get_or_insert_with(|| arrived.clone()).clone();
                    for (v, moved) in &group.events {
                        if moved.is_none() {
                            live.remove(v);
                        }
                    }
                    self.check_reads(op.unspan(), &live);
                    self.collect(op.unspan(), &mut group);
                    self.nested_exits(op.unspan(), group.start.as_ref(), 0);
                }
                // A whole-value assignment to a name the AUTHOR wrote ends its statement: the
                // parts of a construction come before the bind that takes them, so nothing of
                // the same statement follows it.  Without this a line holding several
                // statements was one group — `h = mk(); h2 = h; h.tag` on one line moved `h`
                // and read it in the same "statement", and the read was never refused
                // (loft#2283).  A statement the parser splices flat already ends at the
                // `Line` marker it pushes after it.
                if let Value::Set(x, _) = op.unspan()
                    && !self.func.is_compiler_generated(*x)
                {
                    st = group.apply(st);
                }
            }
        }
        group.apply(st)
    }

    fn stmt(&mut self, node: &Value, st: State) -> State {
        self.locate(node);
        match node.unspan() {
            Value::Block(b) => self.block(&b.operators, st),
            Value::Insert(ops) => self.block(ops, st),
            Value::If(test, t, f) => {
                let st = self.leaf(test, st);
                let a = self.stmt(t, st.clone());
                let b = self.stmt(f, st);
                union(a, b)
            }
            Value::Loop(body) => {
                let mut head = st;
                loop {
                    self.loops.push(Loop {
                        breaks: None,
                        continues: None,
                    });
                    let end = self.block(&body.operators, head.clone());
                    let lp = self.loops.pop().expect("loop frame");
                    let next = union(head.clone(), union(end, lp.continues));
                    if next == head {
                        return lp.breaks;
                    }
                    head = next;
                }
            }
            Value::Break(n) => {
                let depth = self.loops.len().checked_sub(1 + *n as usize);
                if let Some(i) = depth {
                    self.loops[i].breaks = union(self.loops[i].breaks.take(), st);
                }
                None
            }
            Value::Continue(n) => {
                let depth = self.loops.len().checked_sub(1 + *n as usize);
                if let Some(i) = depth {
                    self.loops[i].continues = union(self.loops[i].continues.take(), st);
                }
                None
            }
            Value::Return(v) => {
                let st = self.leaf(v, st);
                // The function's own values end with it, a returned one included.
                let _ = st;
                None
            }
            other => self.leaf(other, st),
        }
    }

    /// A lone operator in an expression position (an `if` test, a returned value): one
    /// statement of its own.
    fn leaf(&mut self, node: &Value, st: State) -> State {
        let arrived = st?;
        self.check_reads(node, &arrived);
        self.nested_exits(node, Some(&arrived), 0);
        let mut group = Group {
            start: Some(arrived.clone()),
            ..Group::default()
        };
        self.collect(node, &mut group);
        group.apply(Some(arrived))
    }

    /// A `break` or `continue` inside an expression of a statement — a `for` loop's exit test
    /// sits in its loop variable's iterator expression (`k = {#Iter range … break(0) …}`) —
    /// leaves its loop with the state the statement started from: a move lands at the end of
    /// its statement, so none of this one's has.  `inner` counts the loops of the expression
    /// itself between `node` and the exit, whose exits are their own (loft#2837: without this
    /// a `for` loop never left, and no read after one was checked).
    fn nested_exits(&mut self, node: &Value, st: Option<&HashMap<u16, u32>>, inner: usize) {
        match node.unspan() {
            Value::Break(n) | Value::Continue(n) => {
                let Some(out) = (*n as usize).checked_sub(inner) else {
                    return;
                };
                let Some(i) = self.loops.len().checked_sub(1 + out) else {
                    return;
                };
                let slot = if matches!(node.unspan(), Value::Break(_)) {
                    &mut self.loops[i].breaks
                } else {
                    &mut self.loops[i].continues
                };
                *slot = union(slot.take(), st.cloned());
            }
            Value::Loop(_) => node.for_each_child(&mut |c| self.nested_exits(c, st, inner + 1)),
            _ => node.for_each_child(&mut |c| self.nested_exits(c, st, inner)),
        }
    }

    fn check_reads(&mut self, node: &Value, arrived: &HashMap<u16, u32>) {
        if arrived.is_empty() {
            return;
        }
        let mut reads = Vec::new();
        node.walk(&mut |n| {
            let v = match n.unspan() {
                Value::Var(v)
                | Value::TupleGet(v, _)
                | Value::TuplePut(v, _, _)
                | Value::CallRef(v, _)
                | Value::FnRefDnr(v)
                | Value::Iter(v, _, _, _) => *v,
                _ => return,
            };
            if !reads.contains(&v) {
                reads.push(v);
            }
        });
        for v in reads {
            if let Some(&moved_line) = arrived.get(&v)
                && self.seen.insert((self.line, moved_line, v))
            {
                self.found.push(SpentRead {
                    pos: self.pos,
                    line: self.line,
                    name: self.func.shown_name(v).to_string(),
                    moved_line,
                    tp: self.func.tp(v).base().heap_def_nr().unwrap_or(u32::MAX),
                });
            }
        }
    }

    /// What `node` moves and what it assigns, added to the statement's group: the moves first,
    /// since an assignment's value is computed before it lands.
    fn collect(&self, node: &Value, group: &mut Group) {
        let line = self.line;
        let mut moved: Vec<(u16, u32)> = Vec::new();
        let mut refilled: Vec<u16> = Vec::new();
        if let Some((at, t)) = self.candidate {
            node.walk(&mut |n| {
                if is_node(n, at) {
                    moved.push((t, line));
                }
                if let Value::Set(x, _) = n.unspan() {
                    refilled.push(*x);
                }
            });
            group
                .events
                .extend(moved.into_iter().map(|(v, l)| (v, Some(l))));
            group.events.extend(refilled.into_iter().map(|v| (v, None)));
            return;
        }
        node.walk(&mut |n| match n.unspan() {
            Value::Call(d, args) if *d == self.copy_d && args.len() >= 3 => {
                let placement = match args[1].unspan() {
                    Value::Var(w) if self.func.label(*w).starts_with("__disp_") => return,
                    Value::Var(w) if self.frame.is_buffer(*w) => Placement::Return,
                    _ => Placement::Structure,
                };
                moved.extend(
                    self.frame
                        .spends(&args[0], placement)
                        .into_iter()
                        .map(|v| (v, line)),
                );
            }
            Value::Call(d, args) if *d == self.append_d && args.len() >= 2 => {
                moved.extend(
                    self.frame
                        .spends(&args[1], Placement::Structure)
                        .into_iter()
                        .map(|v| (v, line)),
                );
            }
            // A whole-tuple bind `u = t` moves `t` (`(H-Move)`); the parser lowers it onto one
            // member copy per member and names the block so (`tuple_member_move`).
            Value::Block(b) if b.name == "tuple_member_move" => {
                n.walk(&mut |m| {
                    if let Value::TupleGet(t, _) = m.unspan()
                        && self.frame.written_var_verdict(*t, Placement::Structure)
                            == crate::lease::Lease::Move
                        && !self.func.is_compiler_generated(*t)
                        && self
                            .data
                            .type_owns_droppable_anywhere(self.func.tp(*t).base())
                        && !moved.iter().any(|(v, _)| v == t)
                    {
                        moved.push((*t, line));
                    }
                });
            }
            // `@FR-G-Hold` — a generator local stored into a field or an element MOVES there; the
            // handle is written with `OpSetDbRef`, where a record takes `OpCopyRecord`, so the
            // walk asks the one home that names that store (loft#1585's `handle_handoff`).
            Value::Call(d, args)
                if crate::scopes::handle_handoff(*d, args, self.func, self.data).is_some() =>
            {
                moved.extend(
                    self.frame
                        .spends(&args[2], Placement::Structure)
                        .into_iter()
                        .map(|v| (v, line)),
                );
            }
            Value::Set(x, rhs) => {
                refilled.push(*x);
                if !self.func.is_compiler_generated(*x)
                    && self
                        .data
                        .type_owns_droppable_anywhere(self.func.tp(*x).base())
                {
                    // A stack tuple literal is ONE fresh leaf to the lease walk, so its members
                    // are asked one by one: `t = (g, 1)` places the generator `g` in a tuple
                    // member, which `(H-Move)` names among the positions that move.
                    let members: Vec<&Value> = match rhs.unspan() {
                        Value::Tuple(ms) => ms.iter().collect(),
                        _ => vec![&**rhs],
                    };
                    for m in members {
                        for v in self.frame.spends(m, Placement::Structure) {
                            if v != *x && !moved.iter().any(|(w, _)| *w == v) {
                                moved.push((v, line));
                            }
                        }
                    }
                }
            }
            _ => {}
        });
        group
            .events
            .extend(moved.into_iter().map(|(v, l)| (v, Some(l))));
        group.events.extend(refilled.into_iter().map(|v| (v, None)));
    }
}

/// A block the walk follows statement by statement: one holding the author's statements (a line
/// marker) or control flow of its own — a `{ }` block, an arm, a `for` loop's wrapper.  A `{ }`
/// block on one line has no marker inside; its name says whose it is.  A block that only
/// computes a value (a formatted string, a literal) is part of its statement.
fn holds_statements(b: &Block) -> bool {
    b.name == "block"
        || b.operators.iter().any(|o| {
            matches!(
                o.unspan(),
                Value::Line(_)
                    | Value::If(..)
                    | Value::Loop(_)
                    | Value::Break(_)
                    | Value::Continue(_)
                    | Value::Return(_)
            )
        })
}

/// One author statement being read: the state it started from, and what it moves (`Some(line)`)
/// and assigns (`None`), in the order its operators run.  Order matters because the parser does
/// not mark every statement: `a = mk(); k = Hold { h: a }` can reach this as one group, and there
/// the assignment comes first and the move after it.
#[derive(Default)]
struct Group {
    start: Option<HashMap<u16, u32>>,
    events: Vec<(u16, Option<u32>)>,
}

impl Group {
    /// The state after the statement: its moves spend, then its assignments refill — an
    /// assignment's value is computed before it lands.  The group is emptied for the next one.
    fn apply(&mut self, st: State) -> State {
        let events = std::mem::take(&mut self.events);
        self.start = None;
        let mut st = st?;
        for (v, moved) in events {
            match moved {
                Some(line) => {
                    st.entry(v).or_insert(line);
                }
                None => {
                    st.remove(&v);
                }
            }
        }
        Some(st)
    }
}
