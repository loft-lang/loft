// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#2961, `@FR-L-CapOwn` — a closure built in a loop owns a COPY of a closure it captures.
//!
//! `x = fn(q) { q + k }; for … { g = fn(q) { x(q) }; if c { kept = g; } }`: a record of `g` that
//! outlives its pass shares `x`'s record with the frame and with the passes beside it, so which
//! of them lets go of it last is a fact of the run.  Where nobody can tell a copy from the
//! original, each build takes one: the record `g` owns is then its own, as a struct made in the
//! pass is, and `x` stays the frame's.
//!
//! A copy cannot be told from the original where every closure the local may hold captures plain
//! values it does not write: a scalar or a text, held in the record itself.  A capture the
//! closure writes is a cell of its own store and a heap capture a handle, both shared by
//! `(L-CapHeap)`, so such a closure is never copied.

use crate::data::{Data, Deps, Type, Value, is_scalar, v_if, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// Give each closure built in a loop a copy of the closures it captures, where a copy cannot be
/// told from the original.
pub(super) fn own_copy_per_build(code: &mut Value, vars: &mut Function, data: &Data) {
    if !crate::keys::captured_closure_copy() {
        return;
    }
    let held = Held::of(code, vars);
    let mut shared = HashSet::default();
    let mut copied = HashSet::default();
    let mut cx = Cx {
        vars,
        data,
        held: &held,
        shared: &mut shared,
        copied: &mut copied,
    };
    cx.lists(code, false);
    for x in copied.difference(&shared) {
        // Every record that captured `x` took a copy: the frame's own again.
        vars.clear_captured(*x);
    }
}

/// What the assignments of the body's fn locals give them.
#[derive(Default)]
pub(super) struct Held {
    /// Per fn local: `(function, closure record)` of each lambda it is bound to.
    lambdas: HashMap<u16, Vec<(i32, u32)>>,
    /// Locals that may also hold a function that captures nothing: it has no record to copy.
    plain: HashSet<u16>,
    /// Per fn local: the locals whose closure it may name (`y = x`).
    named: HashMap<u16, HashSet<u16>>,
    /// Locals bound to a value whose closure the text does not name.
    unknown: HashSet<u16>,
}

impl Held {
    pub(super) fn of(code: &Value, vars: &Function) -> Held {
        let mut held = Held::default();
        held.walk(code, vars);
        held
    }

    /// `x` and the locals whose closure it may name.
    pub(super) fn names(&self, x: u16) -> HashSet<u16> {
        let (mut work, mut seen) = (vec![x], HashSet::default());
        while let Some(y) = work.pop() {
            if seen.insert(y) {
                work.extend(self.named.get(&y).into_iter().flatten());
            }
        }
        seen
    }

    /// Does a build that captures `x` share a closure this frame releases?  Not where the build
    /// takes a copy, and not where every closure `x` may hold was passed in by the caller.
    pub(super) fn is_shared(&self, x: u16, vars: &Function, data: &Data) -> bool {
        self.copyable(x, vars, data).is_none()
            && self
                .names(x)
                .iter()
                .any(|y| self.unknown.contains(y) || self.lambdas.contains_key(y))
    }

    fn walk(&mut self, n: &Value, vars: &Function) {
        if let Value::Set(x, rhs) = n.unspan()
            && matches!(vars.tp(*x).base(), Type::Function(..))
        {
            self.given(*x, rhs, vars);
        }
        n.unspan().for_each_child(&mut |c| self.walk(c, vars));
    }

    /// Note what the assigned value `rhs` may give fn local `x`, arm by arm.
    fn given(&mut self, x: u16, rhs: &Value, vars: &Function) {
        match (built(rhs), rhs.unspan()) {
            (Some((_, u16::MAX)), _) | (None, Value::Int(_)) => {
                self.plain.insert(x);
            }
            (Some((d, w)), _) => {
                if let Type::Reference(rec, _) = vars.tp(w).base() {
                    let of = self.lambdas.entry(x).or_default();
                    if !of.contains(&(d, *rec)) {
                        of.push((d, *rec));
                    }
                } else {
                    self.unknown.insert(x);
                }
            }
            (None, Value::Null) => {}
            (None, Value::Var(y)) => {
                self.named.entry(x).or_default().insert(*y);
            }
            (None, Value::If(_, t, f)) => {
                self.given(x, t, vars);
                self.given(x, f, vars);
            }
            (None, Value::Block(b)) if !b.operators.is_empty() => {
                self.given(x, &b.operators[b.operators.len() - 1], vars);
            }
            _ => {
                self.unknown.insert(x);
            }
        }
    }

    /// The lambdas `x` may hold, and whether it may hold a function without a closure instead —
    /// where a copy of any of them cannot be told from the original.
    fn copyable(&self, x: u16, vars: &Function, data: &Data) -> Option<(Vec<(i32, u32)>, bool)> {
        let (mut of, mut plain) = (Vec::new(), false);
        let (mut work, mut seen) = (vec![x], HashSet::default());
        while let Some(y) = work.pop() {
            if !seen.insert(y) {
                continue;
            }
            if vars.is_argument(y) || self.unknown.contains(&y) {
                return None;
            }
            for l in self.lambdas.get(&y).into_iter().flatten() {
                if !of.contains(l) {
                    of.push(*l);
                }
            }
            plain |= self.plain.contains(&y);
            work.extend(self.named.get(&y).into_iter().flatten());
        }
        // The arms below are written in the order of the text, whatever the walk's.
        of.sort_unstable();
        let all_plain = of.iter().all(|(_, rec)| plain_record(data, *rec));
        (!of.is_empty() && all_plain).then_some((of, plain))
    }
}

/// The function and the record local of the closure build `n`.
pub(super) fn built(n: &Value) -> Option<(i32, u16)> {
    match n.unspan() {
        Value::FnRef(d, w, _) => Some((*d, *w)),
        Value::Block(b) if b.name == "fn_ref_with_closure" => match b.operators.last()?.unspan() {
            Value::FnRef(d, w, _) => Some((*d, *w)),
            _ => None,
        },
        _ => None,
    }
}

/// Does record `rec` hold plain values alone, each in the record itself?
fn plain_record(data: &Data, rec: u32) -> bool {
    data.def(rec)
        .attributes()
        .iter()
        .all(|a| is_scalar(&a.typedef) || matches!(a.typedef.base(), Type::Text(_)))
}

struct Cx<'a> {
    vars: &'a mut Function,
    data: &'a Data,
    held: &'a Held,
    /// Fn locals a build still captures as they are.
    shared: &'a mut HashSet<u16>,
    /// Fn locals a build took a copy of.
    copied: &'a mut HashSet<u16>,
}

impl Cx<'_> {
    /// Walk the statement lists, each build's copies going ahead of the statement it lies in.
    fn lists(&mut self, n: &mut Value, in_loop: bool) {
        match n.unspan_mut() {
            Value::Block(b) if b.name != "fn_ref_with_closure" => {
                self.list(&mut b.operators, in_loop);
            }
            Value::Loop(b) => self.list(&mut b.operators, true),
            Value::Insert(ops) => self.list(ops, in_loop),
            other => other.for_each_child_mut(&mut |c| self.lists(c, in_loop)),
        }
    }

    fn list(&mut self, ops: &mut Vec<Value>, in_loop: bool) {
        let mut out = Vec::with_capacity(ops.len());
        for mut op in std::mem::take(ops) {
            self.lists(&mut op, in_loop);
            let mut ahead = Vec::new();
            self.builds(&mut op, in_loop, &mut ahead);
            out.append(&mut ahead);
            out.push(op);
        }
        *ops = out;
    }

    /// The builds of statement `n` outside any statement list of its own.
    fn builds(&mut self, n: &mut Value, in_loop: bool, ahead: &mut Vec<Value>) {
        match n.unspan_mut() {
            Value::Block(b) if b.name == "fn_ref_with_closure" => {
                let mut taken: HashMap<u16, u16> = HashMap::default();
                for op in &b.operators {
                    if let Some(x) = self.captured(op)
                        && !taken.contains_key(&x)
                    {
                        match self.copy(op, x, in_loop, ahead) {
                            Some(c) => {
                                taken.insert(x, c);
                                self.copied.insert(x);
                            }
                            None => {
                                self.shared.insert(x);
                            }
                        }
                    }
                }
                if !taken.is_empty() {
                    let closure = self.data.def_nr("OpFnRefClosure");
                    for op in &mut b.operators {
                        name_the_copy(op, closure, &taken);
                    }
                }
            }
            Value::Block(_) | Value::Loop(_) | Value::Insert(_) => {}
            other => other.for_each_child_mut(&mut |c| self.builds(c, in_loop, ahead)),
        }
    }

    /// The fn local whose closure the capture write `op` hands to the record.
    fn captured(&self, op: &Value) -> Option<u16> {
        let Value::Call(d, args) = op.unspan() else {
            return None;
        };
        if *d != self.data.def_nr("OpSetDbRef") {
            return None;
        }
        match args.get(2)?.unspan() {
            Value::Call(c, of) if *c == self.data.def_nr("OpFnRefClosure") => {
                match of.first()?.unspan() {
                    Value::Var(x) => Some(*x),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The statements that copy the closure `x` holds, into `ahead`; answers the local that
    /// holds the copy.
    fn copy(&mut self, op: &Value, x: u16, in_loop: bool, ahead: &mut Vec<Value>) -> Option<u16> {
        if !in_loop {
            return None;
        }
        let (of, plain) = self.held.copyable(x, self.vars, self.data)?;
        let Value::Call(_, args) = op.unspan() else {
            return None;
        };
        let Value::Var(r) = args.first()?.unspan() else {
            return None;
        };
        let Type::Reference(record, _) = *self.vars.tp(*r).base() else {
            return None;
        };
        // Named as the slot it fills: a capture is looked up by its local's name.
        let slot = super::capture_builds::local_slot(self.data, self.vars, record, x, "__clos");
        if slot == usize::MAX {
            return None;
        }
        let Type::Reference(held, _) = *self.data.attr_type(record, slot).base() else {
            return None;
        };
        let tp = Type::Reference(held, Deps::none());
        let name = format!("{}__clos", self.vars.written_name(x));
        let first = self.vars.add_temp_var(&name, &tp);
        let c = self.vars.copy_variable(first);
        self.vars.set_captured(c);
        let call = |op: &str, args: Vec<Value>| Value::Call(self.data.def_nr(op), args);
        let closure = || call("OpFnRefClosure", vec![Value::Var(x)]);
        let take = |rec: u32| {
            let kt = Value::Int(i32::from(self.data.def(rec).known_type()));
            Value::Insert(vec![
                call("OpDatabase", vec![Value::Var(c), kt.clone()]),
                call("OpCopyRecord", vec![closure(), Value::Var(c), kt]),
            ])
        };
        ahead.push(v_set(c, Value::Null));
        let mut steps = Value::Null;
        for (d, rec) in of.iter().rev() {
            steps = if of.len() == 1 && !plain {
                take(*rec)
            } else {
                let is = call("OpEqInt", vec![Value::FnRefDnr(x), Value::Int(*d)]);
                v_if(is, take(*rec), steps)
            };
        }
        ahead.push(steps);
        Some(c)
    }
}

/// Make the build statement `op` read each copied closure from its copy.
fn name_the_copy(op: &mut Value, closure: u32, taken: &HashMap<u16, u16>) {
    if let Value::Call(d, args) = op.unspan_mut()
        && *d == closure
        && let Some(Value::Var(x)) = args.first().map(Value::unspan)
        && let Some(c) = taken.get(x)
    {
        *op = Value::Var(*c);
        return;
    }
    op.unspan_mut()
        .for_each_child_mut(&mut |c| name_the_copy(c, closure, taken));
}
