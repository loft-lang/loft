// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @I58 — `@FR-E-Place` with `@FR-P-Cap-View` — a write through a pattern's capture, beside an
//! operand that moves the list the capture was found in.
//!
//! ```text
//! if e.ds[1]!.s is Box { c } { c += [grow(e)] }
//!
//!   i = 1;  c = e.ds[i].s.c
//!   __place_7 = e.ds[i].s.c;  __place_7 += [grow(e)];  c = e.ds[i].s.c
//! ```
//!
//! Such a write names its place by the path the capture was found by, so it is a written place as
//! any other: [`Parser::follow_written_places`] keeps `i` with its element, and
//! `scopes::held_places` finds the place again where the list has a new room.  Which writes are
//! asked for is `scopes::capture_writes`.  Where the operand may take the element away or replace
//! it, the statement ends the capture, which keeps the value it matched.

use super::{Body, Function, Ops, Parser, Stopped, Value, v_set};
use crate::fxhash::FxHashMap;
use crate::scopes::{CaptureWrite, capture_root};

/// The prefix of the variable that holds the index a capture was found by.
pub(super) const HELD_INDEX: &str = "_follow_at_held_";

const SHAPE: Stopped = "a captured place of another shape";

/// The bind of a capture or of a subject's temp, its place written so that it can be read again.
struct Bound {
    /// What stands in front of the bind, and the place it is given.
    front: Vec<Value>,
    place: Value,
    /// The path to it from a name.
    path: Value,
}

/// What the writes of one body become.
struct Plan<'a> {
    writes: Vec<&'a CaptureWrite>,
    bound: FxHashMap<u16, Bound>,
    /// The name each write holds its place in, where it names the place more than once.
    held: Vec<Option<u16>>,
    /// The bind of the captured text each write gives back.
    texts: Vec<Option<Value>>,
}

impl Parser {
    /// `@FR-E-Place` — gives each write through a capture that one of its operands moves the path
    /// the capture was found by.
    pub(crate) fn place_captured_writes(&mut self) {
        if !super::enabled() {
            return;
        }
        let Some(ops) = Ops::of(&self.data) else {
            return;
        };
        for (d, writes) in crate::scopes::moving_writes(&self.data, &self.database) {
            let def_body = &mut self.data.bodies[d as usize];
            // The writes are known by where they stand, so the code is changed in place.
            let mut code = std::mem::replace(&mut def_body.code, Value::Null);
            let mut vars = def_body.variables.clone();
            let body = self.body_facts(&vars, &code);
            let mut plan = Plan {
                writes: Vec::new(),
                bound: FxHashMap::default(),
                held: Vec::new(),
                texts: Vec::new(),
            };
            for write in &writes {
                let mut trial = vars.clone();
                let mut new = FxHashMap::default();
                match self.bound_at(
                    &mut trial,
                    &code,
                    write.through,
                    &body,
                    ops,
                    &plan,
                    &mut new,
                ) {
                    Ok(()) => {
                        vars = trial;
                        plan.bound.extend(new);
                        let path = &plan.bound[&write.through].path;
                        plan.held
                            .push(held_in(&mut vars, &code, write, path, &self.data));
                        plan.texts.push(text_bind(&code, write));
                        plan.writes.push(write);
                    }
                    Err(why) => self.note(&vars, why),
                }
            }
            if !plan.writes.is_empty() {
                plan.rewrite(&mut code);
                self.data.bodies[d as usize].variables = vars;
            }
            self.data.bodies[d as usize].code = code;
        }
    }

    /// Finds the path of `v` and of each name it was found through, for [`Plan::bound`].
    #[expect(
        clippy::too_many_arguments,
        reason = "the body, and what is known of it"
    )]
    fn bound_at(
        &mut self,
        vars: &mut Function,
        code: &Value,
        v: u16,
        body: &Body,
        ops: Ops,
        plan: &Plan,
        new: &mut FxHashMap<u16, Bound>,
    ) -> Result<(), Stopped> {
        if plan.bound.contains_key(&v) || new.contains_key(&v) {
            return Ok(());
        }
        let mut place = only_bind(code, v).ok_or(SHAPE)?.clone();
        let (mut front, mut given) = (Vec::new(), Vec::new());
        if self.starts_at_a_link(&place) {
            self.past_link_call(vars, &mut place, Some(&mut front), ops, 0)?;
        }
        self.settle(vars, &mut place, false, &mut front, &mut given, body, ops)?;
        for i in given.iter().flatten() {
            vars.rename(*i, &format!("{HELD_INDEX}{i}"));
        }
        let mut path = self.matched(&place);
        let root = capture_root(&path, &self.data).ok_or(SHAPE)?;
        if crate::scopes::names_a_matched_place(vars, root) {
            self.bound_at(vars, code, root, body, ops, plan, new)?;
            let base = &new.get(&root).or(plan.bound.get(&root)).ok_or(SHAPE)?.path;
            replace(&mut path, root, base);
        } else if given.is_empty() {
            return Err("a captured place in no list");
        }
        new.insert(v, Bound { front, place, path });
        Ok(())
    }

    /// `place` with each `x!` in it as the plain read: the pattern matched, so the element was
    /// there.
    fn matched(&self, place: &Value) -> Value {
        if let Some((_, read, _)) = super::unwrapped(place) {
            return self.matched(read);
        }
        match place.unspan() {
            Value::Call(d, args) if crate::use_analysis::names_a_place(&self.data, *d) => {
                let mut args = args.clone();
                args[0] = self.matched(&args[0]);
                self.plain_read(Value::Call(*d, args))
            }
            other => other.clone(),
        }
    }
}

/// The place `v` is bound to where a statement of a block binds it, and nothing else does.
fn only_bind(code: &Value, v: u16) -> Option<&Value> {
    let binds =
        |n: &Value| matches!(n, Value::Set(x, p) if *x == v && !matches!(p.unspan(), Value::Null));
    let (mut all, mut found) = (0, Vec::new());
    code.walk(&mut |n| {
        all += usize::from(binds(n));
        if let Value::Block(b) | Value::Loop(b) = n {
            found.extend(b.operators.iter().map(Value::unspan).filter(|op| binds(op)));
        } else if let Value::Insert(ops) = n {
            found.extend(ops.iter().map(Value::unspan).filter(|op| binds(op)));
        }
    });
    match found.as_slice() {
        [Value::Set(_, place)] if all == 1 => Some(place),
        _ => None,
    }
}

/// The name for the place of `write`, whose path is `path`; `None` where one operator names it
/// once, or a name of the parser's holds a place below it already.
fn held_in(
    vars: &mut Function,
    code: &Value,
    write: &CaptureWrite,
    path: &Value,
    data: &super::Data,
) -> Option<u16> {
    let holds = |op: &&Value| matches!(op.unspan(), Value::Set(p, _) if vars.is_place_temp(*p));
    let placed = write.ops_in(code).iter().any(holds);
    let host = capture_root(path, data)?;
    let tp = vars.tp(write.through).without_deps();
    let view = tp.depending(host);
    let joined = vars.tp(write.through).joined_deps(&view);
    vars.set_type(write.through, joined);
    if placed || write.ops.len() == 1 {
        return None;
    }
    let held = vars.add_unique("_place", &view, u16::MAX);
    vars.defined(held);
    Some(held)
}

/// The bind of the captured text that `write` gives back to the subject.
fn text_bind(code: &Value, write: &CaptureWrite) -> Option<Value> {
    let v = (write.ops_in(code).into_iter()).find_map(crate::scopes::given_back)?;
    Some(v_set(v, only_bind(code, v)?.clone()))
}

fn replace(v: &mut Value, name: u16, by: &Value) {
    v.map_nodes(&mut |n| {
        if matches!(n, Value::Var(x) if *x == name) {
            *n = by.clone();
        }
    });
}

impl Plan<'_> {
    fn rewrite(&self, v: &mut Value) {
        // Where the operators stand is read before any of them is moved.
        let list = match v {
            Value::Block(b) | Value::Loop(b) => &mut b.operators,
            Value::Insert(ops) => ops,
            _ => return v.for_each_child_mut(&mut |c| self.rewrite(c)),
        };
        let part: Vec<Option<usize>> = list
            .iter()
            .map(|op| {
                let at = std::ptr::from_ref(op);
                self.writes.iter().position(|w| w.ops.contains(&at))
            })
            .collect();
        let mut out = Vec::with_capacity(list.len());
        for (k, mut op) in std::mem::take(list).into_iter().enumerate() {
            self.rewrite(&mut op);
            if let Value::Set(x, place) = op.unspan_mut()
                && let Some(bound) = self.bound.get(x)
                && !matches!(place.unspan(), Value::Null)
            {
                out.extend(bound.front.iter().cloned());
                **place = bound.place.clone();
            }
            let Some(w) = part[k] else {
                out.push(op);
                continue;
            };
            let (name, path) = (
                self.writes[w].through,
                &self.bound[&self.writes[w].through].path,
            );
            match self.held[w] {
                Some(held) => {
                    if !part[..k].contains(&Some(w)) {
                        out.push(v_set(held, path.clone()));
                    }
                    replace(&mut op, name, &Value::Var(held));
                }
                None => replace(&mut op, name, path),
            }
            if crate::scopes::given_back(&op).is_some()
                && let Value::Block(b) = op.unspan_mut()
            {
                b.name = crate::scopes::WRITE_TO_PLACE;
            }
            out.push(op);
            if !self.writes[w].ends && !part[k + 1..].contains(&Some(w)) {
                out.push(v_set(name, path.clone()));
                out.extend(self.texts[w].clone());
            }
        }
        *list = out;
    }
}
