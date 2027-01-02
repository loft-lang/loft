// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-Drop` for a vector a call answers and no local names: `len(mk(1))` is given the
//! spelling a program would write for it, `{ arg = mk(1); len(arg) }`.
//!
//! The elements of a call's vector are released through the local that names it
//! ([`super::drops::drop_hook`]), so one nobody named was released by nobody.  With a name every
//! later step sees the bound form, a `!`, a `?? return` and a `??` around the call included, and
//! the elements are released where the call that reads them ends.
//!
//! `parser::read_values` gives a value a statement or a test only reads a holder around the whole
//! expression.  It leaves the value a block answers, one under a `!` or a `??`, and one that a call
//! ran before: moved ahead, each would run out of its order or its arm.  Here the vector is bound
//! where it stands, so those three are named too; what the parser named is a local by now.
//!
//! Only an answer that is READ: an operator that takes the elements into another vector or a
//! record hands them over, and is left alone.

use super::backings::call_buffer_of;
use crate::data::{Block, Data, Deps, Type, Value, v_set};
use crate::variables::Function;

struct Namer<'a> {
    data: &'a Data,
    vars: &'a mut Function,
    count: usize,
    /// The locals the reader's block declares, for a bind that stands in a block of its own.
    declared: Vec<u16>,
    /// The owners made for lists no buffer names, declared at the body's head.
    minted: Vec<u16>,
}

/// Stands for the buffer of a call that names none, until [`Namer::own_lists`] makes its owner.
const UNOWNED: u16 = u16::MAX;

/// Name every droppable vector `code` reads straight out of a call.
/// `LOFT_NO_UNNAMED_VECTOR=1` leaves them out.
pub(super) fn name_read_answers(code: &mut Value, vars: &mut Function, data: &Data) {
    if crate::keys::no_unnamed_vector() {
        return;
    }
    if (0..vars.count()).any(|v| droppable_vector(vars.tp(v), data)) {
        let mut namer = Namer {
            data,
            vars,
            count: 0,
            declared: Vec::new(),
            minted: Vec::new(),
        };
        namer.visit(code);
        if let Value::Block(bl) = code.unspan_mut() {
            for &w in namer.minted.iter().rev() {
                bl.operators.insert(0, v_set(w, Value::Null));
            }
        }
    }
}

pub(super) fn droppable_vector(tp: &Type, data: &Data) -> bool {
    matches!(tp.base(), Type::Vector(elem, _)
        if data.drop_cascade_nr(data.collection_def_nr(elem)) != u32::MAX)
}

/// A value that keeps nothing of what it was computed from.
fn is_scalar(tp: &Type) -> bool {
    matches!(
        tp.base(),
        Type::Integer(..)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Enum(_, false, _)
    )
}

impl Namer<'_> {
    fn visit(&mut self, node: &mut Value) {
        node.for_each_child_mut(&mut |child| self.visit(child));
        if let Value::Set(v, rhs) = node
            && self.is_choice_of_calls(rhs)
            && !self.vars.is_argument(*v)
            && !self.vars.is_compiler_generated(*v)
            && droppable_vector(self.vars.tp(*v), self.data)
        {
            let v = *v;
            let delivered = self.answer_type(rhs).map(|tp| tp.depend());
            let bound = self.bound_by(rhs, v);
            // The holders are `v` itself now: it views the buffers they viewed.
            let mut deps = self.vars.tp(v).depend();
            deps.retain(|&d| !self.vars.label(d).starts_with("__ncc_"));
            for buffer in delivered.unwrap_or_default() {
                if !deps.contains(&buffer) {
                    deps.push(buffer);
                }
            }
            let tp = self.vars.tp(v).with_deps(&Deps::frame(deps));
            self.vars.set_type(v, tp);
            *node = Value::Insert(bound);
            return;
        }
        if let Value::Set(tuple, rhs) = node
            && let Value::Tuple(members) = rhs.unspan_mut()
        {
            let tp = self.vars.tp(*tuple).clone();
            self.bind_members(&tp, members);
        }
        if let Some(result) = self.reader_result(node)
            && self.name_args(node, false)
        {
            let read = std::mem::replace(node, Value::Null);
            let mut operators: Vec<Value> = std::mem::take(&mut self.declared)
                .into_iter()
                .map(|v| v_set(v, Value::Null))
                .collect();
            operators.push(read);
            *node = Value::Block(Box::new(Block {
                name: "read answer",
                operators,
                result,
                scope: 0,
                var_size: 0,
            }));
        }
    }

    /// `@FR-T-Cons` — a tuple local's vector member has a local of its own, which the member's type
    /// names; an answer under a `!` or a `??` is bound to it as a bare call's is.
    fn bind_members(&mut self, tuple: &Type, members: &mut [Value]) {
        let Type::Tuple(types) = tuple.base() else {
            return;
        };
        for (member, tp) in members.iter_mut().zip(types) {
            if let Value::Tuple(inner) = member.unspan_mut() {
                self.bind_members(tp, inner);
            } else if let Value::Block(bl) = member.unspan()
                && is_holder_block(bl.name)
                && let [holder] = tp.depend()[..]
                && !self.vars.is_compiler_generated(holder)
                && !self.vars.is_argument(holder)
                && let Some(own) = self.answer_type(member)
            {
                self.vars.set_type(holder, own);
                let mut ops = self.bound_by(member, holder);
                ops.push(Value::Var(holder));
                *member = Value::Insert(ops);
            }
        }
    }

    /// Is `value` a `!` or a `?? return` over a choice, each arm of which a call delivers?  Bound
    /// as one value, no buffer names what the local holds.
    fn is_choice_of_calls(&self, value: &Value) -> bool {
        matches!(value.unspan(), Value::Block(bl) if bl.name == "ncr"
            && !matches!(bl.operators.first().map(Value::unspan), Some(Value::Set(_, s))
                if call_buffer_of(s, self.vars).is_some()))
            && self.buffers_of(value, &mut Vec::new())
    }

    /// The type of a call that reads its arguments and keeps nothing of them, or `None`.
    fn reader_result(&self, node: &Value) -> Option<Type> {
        match node.unspan() {
            Value::Call(d, _) => {
                let def = self.data.def(*d);
                let result = def.returned();
                // The text read out of an element is copied before the element goes.
                if matches!(def.name(), "OpAppendText" | "OpFormatText") {
                    return Some(Type::Void);
                }
                (is_scalar(result)
                    || matches!(result.base(), Type::Void) && self.data.loft_defined(*d))
                .then(|| result.without_deps())
            }
            Value::CallRef(f, _) => match self.vars.tp(*f).base() {
                Type::Function(_, ret, ..)
                    if is_scalar(ret) || matches!(ret.base(), Type::Void) =>
                {
                    Some(ret.without_deps())
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Bind each droppable vector answer below the arguments of `node` to a local, where it stands:
    /// what is evaluated ahead of it stays ahead of it.  `inner`: `node` stands in a block of its
    /// own, which ends before the reader does.
    fn name_args(&mut self, node: &mut Value, inner: bool) -> bool {
        let mut any = false;
        match node.unspan_mut() {
            Value::Call(_, args) | Value::CallRef(_, args) => {
                for arg in args {
                    any |= self.name_arg(arg, inner);
                }
            }
            Value::If(_, then, other) => {
                any |= self.name_arg(then, true);
                any |= self.name_arg(other, true);
            }
            Value::Block(bl) => {
                // The subject of a `!` or a `??`, read through its holder.
                if is_holder_block(bl.name)
                    && let Some(Value::Set(holder, subject)) =
                        bl.operators.first_mut().map(Value::unspan_mut)
                {
                    let before = self.minted.len();
                    any |= self.name_arg(subject, true);
                    self.holder_views(*holder, before);
                }
                if let Some(tail) = bl.operators.last_mut() {
                    any |= self.name_arg(tail, true);
                }
            }
            _ => {}
        }
        any
    }

    fn name_arg(&mut self, arg: &mut Value, inner: bool) -> bool {
        if let Some(tp) = self.answer_type(arg) {
            self.count += 1;
            let v = self.vars.add_temp_var(&format!("arg#{}", self.count), &tp);
            if inner {
                self.declared.push(v);
            }
            let mut ops = self.bound_by(arg, v);
            ops.push(Value::Var(v));
            *arg = Value::Insert(ops);
            return true;
        }
        if let Some(holder) = held_choice(arg, self.vars, self.data) {
            if let Value::Block(bl) = arg.unspan_mut() {
                bl.operators
                    .iter_mut()
                    .for_each(|op| declared_by_the_reader(op, holder));
            }
            self.declared.push(holder);
            return true;
        }
        let reads_on = match arg.unspan() {
            Value::Call(d, _) => {
                self.data.op_sets().projections.contains(d)
                    || self.data.loft_defined(*d)
                    || self.data.def(*d).name() == "OpGetText"
            }
            Value::CallRef(..) | Value::If(..) => true,
            Value::Block(bl) => !matches!(bl.name, "Object" | "Vector" | "read answer"),
            _ => false,
        };
        reads_on && self.name_args(arg, inner)
    }

    /// The type of a local that names `value`, where that is a droppable vector its calls deliver.
    /// A list no buffer names is given its owner here.
    fn answer_type(&mut self, value: &mut Value) -> Option<Type> {
        let mut buffers = Vec::new();
        self.buffers_of(value, &mut buffers).then_some(())?;
        if buffers.contains(&UNOWNED) {
            self.own_lists(value);
            buffers.clear();
            self.buffers_of(value, &mut buffers);
            if buffers.contains(&UNOWNED) {
                return None;
            }
        }
        let tp = self.vars.tp(*buffers.first()?);
        droppable_vector(tp, self.data).then(|| tp.base().with_deps(&Deps::frame(buffers)))
    }

    /// Each call [`Self::buffers_of`] found unowned is held in an owner of its own
    /// (`@FR-O-Owner`, loft#3554): `g(1)` becomes `{ __ref_p2_N = g(1); __ref_p2_N }`.
    fn own_lists(&mut self, value: &mut Value) {
        let value = value.unspan_mut();
        match value {
            Value::Call(..) | Value::CallRef(..) if self.data.answers_own_list(value) => {
                let tp = match value {
                    Value::Call(d, _) => self.data.def(*d).returned(),
                    Value::CallRef(f, _) => match self.vars.tp(*f).base() {
                        Type::Function(_, ret, _, consts) if !consts.ret_ref() => ret,
                        _ => return,
                    },
                    _ => return,
                };
                let tp = tp.base().without_deps();
                if droppable_vector(&tp, self.data) {
                    let w = super::arm_binds::owned_list(self.vars, &tp, value);
                    self.minted.push(w);
                }
            }
            Value::If(_, then, other) => {
                self.own_lists(then);
                self.own_lists(other);
            }
            Value::Block(bl) if bl.name != "Object" => {
                if is_holder_block(bl.name)
                    && let Some(Value::Set(_, subject)) =
                        bl.operators.first_mut().map(Value::unspan_mut)
                {
                    self.own_lists(subject);
                }
                if let Some(tail) = bl.operators.last_mut() {
                    self.own_lists(tail);
                }
            }
            _ => {}
        }
    }

    /// The buffers `value` is delivered through; false where some path answers anything else.
    fn buffers_of(&self, value: &Value, out: &mut Vec<u16>) -> bool {
        if let Some(owner) = super::backings::value_call_owner(value) {
            out.push(owner);
            return true;
        }
        match value.unspan() {
            n if self.data.answers_own_list(n) => {
                out.push(UNOWNED);
                true
            }
            Value::Call(d, _) => {
                let def = self.data.def(*d);
                // A read of the buffer (`OpLengthVector(__ref_1)`) is handed it as well.
                let own = matches!(def.returned().base(), Type::Vector(..))
                    && !def.returned_ref
                    && !def.returns_borrowed_view();
                let buffer = call_buffer_of(value, self.vars).filter(|_| own);
                out.extend(buffer);
                buffer.is_some()
            }
            Value::If(_, then, other) => self.buffers_of(then, out) && self.buffers_of(other, out),
            Value::Block(bl) if is_holder_block(bl.name) => {
                let (Some(Value::Set(holder, subject)), Some(tail)) =
                    (bl.operators.first().map(Value::unspan), bl.operators.last())
                else {
                    return false;
                };
                self.buffers_of(subject, out) && self.arms_of(tail, *holder, out)
            }
            Value::Block(bl) if bl.name != "Object" => bl
                .operators
                .last()
                .is_some_and(|tail| self.buffers_of(tail, out)),
            _ => false,
        }
    }

    /// The arms of a `??`: its holder, or a call.
    fn arms_of(&self, tail: &Value, holder: u16, out: &mut Vec<u16>) -> bool {
        match tail.unspan() {
            Value::Var(v) => *v == holder,
            Value::If(_, then, other) => {
                self.arms_of(then, holder, out) && self.arms_of(other, holder, out)
            }
            other => self.buffers_of(other, out),
        }
    }

    /// `v = value` as statements, each call of `value` ([`Self::buffers_of`]) bound by a `Set` of
    /// its own: a holder is `v` itself, and a choice writes the bind out into its arms.
    fn bound_by(&mut self, value: &Value, v: u16) -> Vec<Value> {
        if super::backings::value_call_owner(value).is_some() {
            return vec![v_set(v, value.clone())];
        }
        match value.unspan() {
            Value::If(test, then, other) => {
                let mut arm = |a: &Value| {
                    Box::new(Value::Block(Box::new(Block {
                        name: "sunk arm",
                        operators: self.bound_by(a, v),
                        result: Type::Void,
                        scope: 0,
                        var_size: 0,
                    })))
                };
                let (then, other) = (arm(then), arm(other));
                vec![Value::If(test.clone(), then, other)]
            }
            Value::Block(bl) => {
                let Some((tail, before)) = bl.operators.split_last() else {
                    return Vec::new();
                };
                let mut out = Vec::new();
                let mut holder = None;
                for op in before {
                    match op.unspan() {
                        Value::Set(h, subject) if holder.is_none() && is_holder_block(bl.name) => {
                            holder = Some(*h);
                            out.extend(self.bound_by(subject, v));
                        }
                        _ => out.push(op.clone()),
                    }
                }
                out.extend(self.bound_by(tail, v));
                if let Some(h) = holder {
                    for op in &mut out {
                        crate::parser::collections::replace_var_in_ir(op, h, &Value::Var(v));
                    }
                    self.views_now_name(h, v);
                }
                out
            }
            // The holder: `v` has it already.
            Value::Var(_) => Vec::new(),
            _ => vec![v_set(v, value.clone())],
        }
    }

    /// Holder `h` of a value read out of lists that were given owners (those minted from `before`
    /// on) views the owners: typed as owning its value, it released what they release.
    // @FR-O-Proxy asks free — given the owners as deps, `h` leaves the release to them.
    fn holder_views(&mut self, h: u16, before: usize) {
        let owners = self.minted[before..].to_vec();
        let tp = self.vars.tp(h);
        if owners.is_empty()
            || !tp.depend().is_empty()
            || !matches!(
                tp.base(),
                Type::Reference(..) | Type::Vector(..) | Type::Enum(_, true, _)
            )
        {
            return;
        }
        let tp = tp.with_deps(&Deps::frame(owners));
        self.vars.set_type(h, tp);
    }

    /// What viewed the holder `h` views `v`, which took its place.
    fn views_now_name(&mut self, h: u16, v: u16) {
        for x in 0..self.vars.count() {
            let deps = self.vars.tp(x).depend();
            if x != v && x != h && deps.contains(&h) {
                let deps = deps.iter().map(|&d| if d == h { v } else { d }).collect();
                let tp = self.vars.tp(x).with_deps(&Deps::frame(deps));
                self.vars.set_type(x, tp);
            }
        }
    }
}

/// The holder of a droppable list a subscript reads (`{ h = mk(1); h }`), however it is bound: a
/// choice is written out into its arms by now (`{ h = null; if c { h = mk(1) } else { … }; h }`).
/// The list ends after the read and not with this block, whose answer is a view of it
/// (`@FR-H-Drop`): the reader declares the holder (loft#3775).
/// `LOFT_NO_READ_HOLDER=1` leaves the holder in the block.
pub(super) fn list_holder(node: &Value, vars: &Function, data: &Data) -> Option<u16> {
    if let Value::Block(bl) = node.unspan()
        && bl.name == "inline_container"
        && let Some(Value::Var(holder)) = bl.operators.last().map(Value::unspan)
        && vars.is_compiler_generated(*holder)
        && droppable_vector(vars.tp(*holder), data)
        && super::scan::reader_keeps_holder()
    {
        return Some(*holder);
    }
    None
}

/// [`list_holder`] of a choice that is written out.
fn held_choice(node: &Value, vars: &Function, data: &Data) -> Option<u16> {
    let holder = list_holder(node, vars, data)?;
    matches!(node.unspan(), Value::Block(bl)
        if matches!(bl.operators.first().map(Value::unspan), Some(Value::Insert(_))))
    .then_some(holder)
}

/// Take the null `holder` starts from out of the statements of its choice.
fn declared_by_the_reader(op: &mut Value, holder: u16) {
    if let Value::Insert(ops) = op.unspan_mut() {
        ops.retain(|o| {
            !matches!(o.unspan(), Value::Set(v, null)
                if *v == holder && matches!(null.unspan(), Value::Null))
        });
    }
}

/// A block that takes a value into a holder first and answers the holder.
fn is_holder_block(name: &str) -> bool {
    matches!(name, "ncr" | "ncc" | "inline_container")
}
