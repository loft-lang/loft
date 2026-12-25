// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-Drop`, `@FR-O-Owner` (loft#2992) — a tuple member that is a vector whose elements run a
//! drop hook has a local of its own: `t = (f(1), 7)` is written `m = null; t = ({ m = f(1); m }, 7)`.
//!
//! A tuple is no store: its member names the producer the value was made in, a call's buffer or a
//! literal's backing, and no release asked the member.  The local is asked as any other is, so a
//! rebind, a branch, a pass of a loop and every way out of the block release what the member
//! holds.  A tuple handed to a call straight away has such locals too, and a destructuring bind
//! binds the local it names.
//!
//! A tuple rebuilt from its own members reads a snapshot of them (`_tsnap_N`).  The snapshot
//! takes the members over (`@FR-H-Move`) and lives in a block of its own around that statement,
//! so what it displaced is released there.  A write of one member releases what it held without
//! its hook (`@FR-H-Drop-Not`).

use super::arm_binds;
use crate::data::{Block, Data, DefType, Deps, Type, Value};
use crate::variables::Function;

/// A member with a local of its own; `path` leads to it through the tuples it is nested in.
struct Member {
    tuple: u16,
    path: Vec<u16>,
    local: u16,
}

/// A statement that reads a snapshot of the tuple it writes; `put` the one member written,
/// `None` for the whole tuple.
#[derive(Clone, Copy)]
struct Snap {
    local: u16,
    of: u16,
    put: Option<u16>,
}

impl Snap {
    /// Does the snapshot take member `i` over?  One a member write leaves alone is only read.
    fn takes(self, i: u16) -> bool {
        self.put.is_none_or(|p| p == i)
    }
}

struct Binds<'a> {
    data: &'a Data,
    vars: Function,
    members: Vec<Member>,
    snaps: Vec<Snap>,
    /// The variables an enclosing statement list already names.
    named: Vec<u16>,
    /// The locals the statement being written needs declared ahead of it.
    ahead: Vec<u16>,
    /// The producers made for calls through a function value, declared at the body's head.
    minted: Vec<u16>,
}

/// Give each droppable vector member its local, in the bodies `fresh` names.
pub(super) fn bind_members(data: &mut Data, fresh: &[u32]) {
    if !crate::keys::tuple_binds() {
        return;
    }
    for &d in fresh {
        let mut tuples = false;
        data.def(d)
            .code
            .walk(&mut |n| tuples |= matches!(n, Value::Tuple(_)));
        if !tuples || !matches!(data.def(d).def_type, DefType::Function) {
            continue;
        }
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        let mut binds = Binds {
            vars: data.definitions[d as usize].variables.clone(),
            data,
            members: Vec::new(),
            snaps: Vec::new(),
            named: Vec::new(),
            ahead: Vec::new(),
            minted: Vec::new(),
        };
        binds.body(&mut code);
        let vars = binds.vars;
        data.definitions[d as usize].variables = vars;
        data.definitions[d as usize].code = code;
    }
}

impl Binds<'_> {
    fn body(&mut self, code: &mut Value) {
        for t in 0..self.vars.count() {
            if self.is_asked(t) && literals_only(code, &self.vars, t) {
                let tp = self.vars.tp(t).clone();
                let typed = self.typed_members(t, &tp, &[]);
                self.vars.set_type(t, typed);
            }
        }
        self.snapshots(code);
        for sn in self.snaps.clone() {
            let typed = self.snapshot_type(sn);
            self.vars.set_type(sn.local, typed);
        }
        self.walk(code);
        if let Value::Block(bl) = code.unspan_mut() {
            for &w in self.minted.iter().rev() {
                bl.operators.insert(0, Value::Set(w, Box::new(Value::Null)));
            }
        }
    }

    fn is_asked(&self, t: u16) -> bool {
        matches!(self.vars.tp(t).base(), Type::Tuple(_))
            && !self.vars.is_argument(t)
            && !self.vars.is_compiler_generated(t)
            && !self.vars.is_captured(t)
    }

    fn is_member(&self, tp: &Type) -> bool {
        matches!(tp.base(), Type::Vector(_, _)) && self.data.type_owns_droppable_anywhere(tp)
    }

    /// `tp`, the type of `t` at `path`, with a local minted for each member that needs one, and
    /// named by it.
    fn typed_members(&mut self, t: u16, tp: &Type, path: &[u16]) -> Type {
        if let Type::Tuple(elems) = tp.base() {
            let typed = elems.iter().zip(0u16..).map(|(e, i)| {
                let mut at = path.to_vec();
                at.push(i);
                self.typed_members(t, e, &at)
            });
            return Type::Tuple(typed.collect());
        }
        if !self.is_member(tp) {
            return tp.clone();
        }
        // A snapshot's local owns what it took over, so its name is not a temporary's.
        let mut name = self.vars.name(t).trim_start_matches('_').to_string();
        for i in path {
            name = format!("{name}.{i}");
        }
        let local = self
            .vars
            .add_temp_var(&format!("{name}#{t}"), &tp.base().without_deps());
        self.members.push(Member {
            tuple: t,
            path: path.to_vec(),
            local,
        });
        tp.with_deps(&Deps::frame1(local))
    }

    fn local_of(&self, t: u16, path: &[u16]) -> Option<u16> {
        let mut found = self.members.iter();
        found
            .find(|m| m.tuple == t && m.path == path)
            .map(|m| m.local)
    }

    fn has_local(&self, t: u16) -> bool {
        self.members.iter().any(|m| m.tuple == t)
    }

    fn snap_of(&self, v: Option<u16>) -> Option<Snap> {
        self.snaps.iter().find(|s| Some(s.local) == v).copied()
    }

    /// The snapshots of tuples whose members have locals.
    fn snapshots(&mut self, n: &Value) {
        let ops: &[Value] = match n {
            Value::Insert(items) => items,
            Value::Block(bl) | Value::Loop(bl) => &bl.operators,
            _ => &[],
        };
        for pair in ops.windows(2) {
            let Some(snap) = bound_var(&pair[0]) else {
                continue;
            };
            if !self.vars.label(snap).starts_with("_tsnap_") {
                continue;
            }
            let (of, put) = match pair[1].unspan() {
                Value::Set(t, _) => (*t, None),
                Value::TuplePut(t, i, _) => (*t, Some(*i)),
                _ => continue,
            };
            if self.has_local(of) {
                self.snaps.push(Snap {
                    local: snap,
                    of,
                    put,
                });
            }
        }
        n.for_each_child(&mut |k| self.snapshots(k));
    }

    fn snapshot_type(&mut self, sn: Snap) -> Type {
        let tp = self.vars.tp(sn.local).clone();
        let Type::Tuple(elems) = tp.base() else {
            return tp;
        };
        let typed = elems.iter().zip(0u16..).map(|(e, i)| {
            if sn.takes(i) {
                self.typed_members(sn.local, e, &[i])
            } else if let Some(m) = self.local_of(sn.of, &[i]) {
                e.with_deps(&Deps::frame1(m))
            } else {
                e.clone()
            }
        });
        Type::Tuple(typed.collect())
    }

    fn walk(&mut self, n: &mut Value) {
        match n {
            Value::Span(b) => return self.walk(&mut b.1),
            Value::Block(bl) | Value::Loop(bl) => return self.listed(&mut bl.operators),
            // The snapshot and what is rebuilt from it: a block of their own, at whose end it is
            // released.
            Value::Insert(items) => {
                let pair = if items.len() == 2 {
                    self.snap_of(bound_var(&items[0]))
                } else {
                    None
                };
                let Some(sn) = pair else {
                    self.grouped(items);
                    for i in items {
                        self.walk(i);
                    }
                    return;
                };
                let mut ops = std::mem::take(items);
                // A member write runs no hook on what it displaced.
                if let Some(kept) = sn.put.and_then(|p| self.local_of(sn.local, &[p])) {
                    ops.push(self.emptied(kept));
                }
                self.listed(&mut ops);
                *n = block("tuple_self_read", ops, Type::Void);
                return;
            }
            Value::Set(t, value) => {
                if self.has_local(*t) || self.snap_of(Some(*t)).is_some() {
                    self.untaken(value, *t);
                    self.bound(value, *t, &mut Vec::new());
                }
            }
            Value::TuplePut(t, i, value) => {
                if let Some(m) = self.local_of(*t, &[*i]) {
                    // Where the value read the tuple, the snapshot has already taken the old
                    // member over.
                    let mut snaps = self.snaps.iter();
                    let taken = snaps.any(|sn| sn.of == *t && names(value, sn.local));
                    self.held(value, m);
                    self.walk(value);
                    if !taken {
                        let put = std::mem::replace(n, Value::Null);
                        *n = Value::Insert(vec![self.emptied(m), put]);
                    }
                    return;
                }
            }
            Value::Call(d, args) => {
                // A member copied whole is read through its local, so the copy takes its release
                // over.
                let whole = matches!(
                    self.data.def(*d).name.as_str(),
                    "OpAppendVector" | "OpReplaceVector"
                );
                let member = args.get(1).and_then(|a| self.member_read(a));
                if let Some(m) = member.filter(|_| whole) {
                    args[1] = Value::Var(m);
                } else {
                    for a in args {
                        self.handed(a);
                    }
                }
            }
            Value::CallRef(_, args) => {
                for a in args {
                    self.handed(a);
                }
            }
            _ => {}
        }
        n.for_each_child_mut(&mut |k| self.walk(k));
    }

    fn emptied(&self, m: u16) -> Value {
        Value::Call(self.data.def_nr("OpClearVector"), vec![Value::Var(m)])
    }

    /// The local of the tuple member `n` reads.
    fn member_read(&self, n: &Value) -> Option<u16> {
        match n.unspan() {
            Value::TupleGet(t, i) => self.local_of(*t, &[*i]),
            _ => None,
        }
    }

    /// `n`, the value of snapshot `v`, with each member it does not take over read where it is.
    fn untaken(&self, n: &mut Value, v: u16) {
        let Some(sn) = self.snap_of(Some(v)) else {
            return;
        };
        if let Value::Tuple(items) = n.unspan_mut() {
            for (item, i) in items.iter_mut().zip(0u16..) {
                if !sn.takes(i) && self.local_of(sn.of, &[i]).is_some() {
                    *item = Value::TupleGet(sn.of, i);
                }
            }
        }
    }

    /// A statement list with each snapshot and the statement that reads it as one.
    fn grouped(&self, ops: &mut Vec<Value>) {
        let mut out: Vec<Value> = Vec::with_capacity(ops.len());
        for op in ops.drain(..) {
            match out.last_mut() {
                Some(last) if self.snap_of(bound_var(last)).is_some() => {
                    let snapshot = std::mem::replace(last, Value::Null);
                    *last = Value::Insert(vec![snapshot, op]);
                }
                _ => out.push(op),
            }
        }
        *ops = out;
    }

    /// Is `ops` the block made around a snapshot, not a list one stands in?
    fn snap_block(&self, ops: &[Value]) -> bool {
        let clears = self.data.def_nr("OpClearVector");
        let first = ops.first().and_then(bound_var);
        self.snap_of(first).is_some()
            && match ops {
                [_, _] => true,
                [_, _, Value::Call(d, _)] => *d == clears,
                _ => false,
            }
    }

    /// A destructuring bind (`T = (a, b); p = T.0; q = T.1`): each droppable vector it names is
    /// bound where its value is made, in place of the read off `T`.
    fn destructured(&mut self, ops: &mut Vec<Value>) {
        let mut out: Vec<Value> = Vec::with_capacity(ops.len());
        for op in ops.drain(..) {
            if let Value::Set(p, value) = op.unspan()
                && let Value::TupleGet(t, i) = value.unspan()
                && self.vars.is_compiler_generated(*t)
                && self.snap_of(Some(*t)).is_none()
                && self.is_named(*p)
                && let Some(at) = out.iter().rposition(|o| bound_var(o) == Some(*t))
                && binds_fresh(&out[at], *p)
                && !out[at + 1..].iter().any(|o| names(o, *p))
                && let Type::Tuple(mut elems) = self.vars.tp(*t).base().clone()
            {
                self.members.push(Member {
                    tuple: *t,
                    path: vec![*i],
                    local: *p,
                });
                let e = &mut elems[*i as usize];
                *e = e.with_deps(&Deps::frame1(*p));
                self.vars.set_type(*t, Type::Tuple(elems));
                continue;
            }
            out.push(op);
        }
        *ops = out;
    }

    fn is_named(&self, p: u16) -> bool {
        self.is_member(self.vars.tp(p))
            && !self.vars.is_argument(p)
            && !self.vars.is_compiler_generated(p)
            && !self.vars.is_captured(p)
    }

    /// A statement list: a member's local is declared ahead of the statement that names its
    /// tuple first, so it lives as long as the tuple.
    fn listed(&mut self, ops: &mut Vec<Value>) {
        let before = self.named.len();
        let outer = std::mem::take(&mut self.ahead);
        if !self.snap_block(ops) {
            self.grouped(ops);
        }
        self.destructured(ops);
        let mut out = Vec::with_capacity(ops.len());
        for mut op in ops.drain(..) {
            // A snapshot's locals are declared in the block made around it.
            let inner = match &op {
                Value::Insert(items) => self.snap_of(items.first().and_then(bound_var)),
                _ => None,
            };
            for m in &self.members {
                if !self.named.contains(&m.local)
                    && declares(&op, m.tuple)
                    && inner.is_none_or(|sn| sn.local != m.tuple)
                {
                    self.named.push(m.local);
                    out.push(Value::Set(m.local, Box::new(Value::Null)));
                }
            }
            self.walk(&mut op);
            for a in self.ahead.drain(..) {
                out.push(Value::Set(a, Box::new(Value::Null)));
            }
            names_bound(&op, &mut self.named);
            out.push(op);
        }
        self.ahead = outer;
        self.named.truncate(before);
        *ops = out;
    }

    /// The value of a bind of `t`, or of its member at `path`, each member that has a local bound
    /// in it.
    fn bound(&mut self, n: &mut Value, t: u16, path: &mut Vec<u16>) {
        if let Some(m) = self.local_of(t, path) {
            read_back(n, t, path, m);
            self.held(n, m);
            return;
        }
        match n.unspan_mut() {
            Value::Tuple(items) => {
                for (item, i) in items.iter_mut().zip(0u16..) {
                    path.push(i);
                    self.bound(item, t, path);
                    path.pop();
                }
            }
            Value::If(_, a, o) => {
                self.bound(a, t, path);
                self.bound(o, t, path);
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.bound(last, t, path);
                }
            }
            _ => {}
        }
    }

    /// `v` bound to the member's local `m` where it is made, and read back from it.
    fn held(&mut self, v: &mut Value, m: u16) {
        if let Some(one) = arm_binds::bind_value(v, m, &mut self.vars, self.data) {
            self.minted.extend(one.minted);
            arm_binds::views(&mut self.vars, m, one.producers);
            let tp = self.vars.tp(m).without_deps().with_deps(&Deps::frame1(m));
            *v = block("tuple_member_copy", vec![one.stmt, Value::Var(m)], tp);
        } else if !self.vars.made(m) {
            // A name of the program's own is bound whatever its value is.
            let value = std::mem::replace(v, Value::Null);
            let ops = vec![Value::Set(m, Box::new(value)), Value::Var(m)];
            *v = block("tuple_member_copy", ops, self.vars.tp(m).clone());
        }
    }

    /// An argument: a tuple written out there holds its droppable vectors in locals of the
    /// statement list.
    fn handed(&mut self, a: &mut Value) {
        let Value::Tuple(items) = a.unspan_mut() else {
            return;
        };
        for (item, i) in items.iter_mut().zip(0u16..) {
            let tp = self.answered(item);
            if self.is_member(&tp) {
                let mut k = 1;
                while self.vars.has_made(&format!("arg.{i}#{k}")) {
                    k += 1;
                }
                let m = self
                    .vars
                    .add_temp_var(&format!("arg.{i}#{k}"), &tp.base().without_deps());
                self.ahead.push(m);
                self.held(item, m);
            } else {
                self.handed(item);
            }
        }
    }

    /// The type a call answers, straight or in the arms of a branch; `Void` for anything else.
    fn answered(&self, n: &Value) -> Type {
        match n.unspan() {
            Value::Call(d, _) => self.data.def(*d).returned.clone(),
            Value::CallRef(f, _) => match self.vars.tp(*f).base() {
                Type::Function(_, result, _, _) => result.as_ref().clone(),
                _ => Type::Void,
            },
            Value::If(_, t, _) => self.answered(t),
            Value::Block(bl) if bl.name != "Vector" => bl
                .operators
                .last()
                .map_or(Type::Void, |last| self.answered(last)),
            _ => Type::Void,
        }
    }
}

fn block(name: &'static str, operators: Vec<Value>, result: Type) -> Value {
    Value::Block(Box::new(Block {
        name,
        operators,
        result,
        scope: 0,
        var_size: 0,
    }))
}

fn bound_var(n: &Value) -> Option<u16> {
    match n.unspan() {
        Value::Set(v, _) => Some(*v),
        _ => None,
    }
}

/// Is `t` bound to tuples written out alone, none of whose members reads the `t` it replaces
/// behind a member that is bound first?
fn literals_only(n: &Value, vars: &Function, t: u16) -> bool {
    let mut only = true;
    n.walk(&mut |c| match c {
        Value::Set(v, value) if *v == t => only &= writes_out(value, t),
        Value::TuplePut(v, i, value) if *v == t => {
            only &= !names(value, t) && !holds_a_tuple(vars.tp(t), *i);
        }
        _ => {}
    });
    only
}

fn holds_a_tuple(tp: &Type, i: u16) -> bool {
    match tp.base() {
        Type::Tuple(elems) => elems
            .get(i as usize)
            .is_some_and(|e| matches!(e.base(), Type::Tuple(_))),
        _ => true,
    }
}

fn writes_out(n: &Value, t: u16) -> bool {
    match n.unspan() {
        Value::Null | Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
        Value::Tuple(items) => !items.iter().skip(1).any(|i| names(i, t)),
        Value::If(_, a, o) => writes_out(a, t) && writes_out(o, t),
        Value::Block(bl) => bl.operators.last().is_some_and(|last| writes_out(last, t)),
        _ => false,
    }
}

fn binds_fresh(n: &Value, p: u16) -> bool {
    matches!(n.unspan(), Value::Set(_, value) if writes_out(value, p) && !names(value, p))
}

fn names(n: &Value, x: u16) -> bool {
    let mut hit = false;
    n.walk(&mut |c| {
        hit |= matches!(c, Value::Var(v) | Value::Set(v, _) | Value::TupleGet(v, _) | Value::TuplePut(v, _, _) if *v == x);
    });
    hit
}

/// Is `op` the statement of this list that binds `t`, not one of a list inside it?
fn declares(op: &Value, t: u16) -> bool {
    match op.unspan() {
        Value::Set(v, _) => *v == t,
        Value::Insert(items) => items.iter().any(|i| declares(i, t)),
        _ => false,
    }
}

/// The variables statement `op` of a list binds, named from there on.
fn names_bound(op: &Value, named: &mut Vec<u16>) {
    match op.unspan() {
        Value::Set(v, _) if !named.contains(v) => named.push(*v),
        Value::Insert(items) => {
            for i in items {
                names_bound(i, named);
            }
        }
        _ => {}
    }
}

/// `n` with the member it replaces read through its local.
fn read_back(n: &mut Value, t: u16, path: &[u16], m: u16) {
    if let Value::TupleGet(v, i) = n
        && *v == t
        && path == [*i]
    {
        *n = Value::Var(m);
        return;
    }
    n.for_each_child_mut(&mut |k| read_back(k, t, path, m));
}
