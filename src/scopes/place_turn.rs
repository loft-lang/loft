// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-E-Asgn` — a place whose path starts at a call or a choice is reduced before the value
//! that is written into it.
//!
//! `made(c)[i(c)] = v(c)` copies a record, and a copy takes its source first; a slot that may be
//! absent and a tuple are written from a value held ahead, member by member.  In each of them the
//! receiver `made(c)` and the indices are taken into temps ahead of the value here.  An index in
//! a path that starts at a variable has its turn from the parser (`Parser::record_place_turn`), up
//! to the first `!`: `v.rows[i(v)]![j(v)] = made(v)` goes here.  Each `!` is tested ahead of the
//! value too, and the element is found again behind it, as the value may move the list.
//!
//! The place a `-> &T` call answers may lie in a list, so it is held only where the value moves
//! none.  `LOFT_NO_RECORD_PLACE_TURN=1` leaves the order the write was built in.

use super::args::{
    held_bind_at, held_element, lift_indices, may_move_here, moves_an_argument, receiver_type,
    runs_a_call,
};
use super::{DisturbedParams, Scopes};
use crate::data::{Block, Data, Type, Value, v_set};
use crate::variables::Function;

fn kept_in_order() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_RECORD_PLACE_TURN").is_some())
}

/// What the path of a place starts at, below its fields, elements and the blocks a `!` or a `?`
/// holds an element in.
fn path_start<'v>(v: &'v Value, data: &Data) -> Option<&'v Value> {
    match v.unspan() {
        Value::Call(d, args) if crate::use_analysis::names_a_place(data, *d) => {
            path_start(args.first()?, data)
        }
        Value::Block(b) if held_element(b, data).is_some() => {
            match b.operators[held_bind_at(b)?].unspan() {
                Value::Set(_, held) => path_start(held, data),
                _ => None,
            }
        }
        other => Some(other),
    }
}

/// Does the path of a place go through a `!` or a `?`?  The parser gives no index behind one its turn.
fn passes_a_check(v: &Value, data: &Data) -> bool {
    match v.unspan() {
        Value::Call(d, args) if crate::use_analysis::names_a_place(data, *d) => {
            args.first().is_some_and(|a| passes_a_check(a, data))
        }
        Value::Block(b) => held_element(b, data).is_some(),
        _ => false,
    }
}

/// Does the path of `place` start at a call, or go through a test: what the write runs ahead of the
/// value?
fn takes_a_turn(place: &Value, data: &Data) -> bool {
    path_start(place, data).is_some_and(|s| runs_a_call(s, data)) || passes_a_check(place, data)
}

/// [`path_start`], to be replaced.
fn path_start_mut<'v>(v: &'v mut Value, data: &Data) -> Option<&'v mut Value> {
    let place = v.unspan_mut();
    let below = match place {
        Value::Call(d, args) => crate::use_analysis::names_a_place(data, *d) && !args.is_empty(),
        Value::Block(b) => held_element(b, data).is_some() && held_bind_at(b).is_some(),
        _ => false,
    };
    if !below {
        return Some(place);
    }
    match place {
        Value::Call(_, args) => path_start_mut(args.first_mut()?, data),
        Value::Block(b) => {
            let at = held_bind_at(b)?;
            match b.operators[at].unspan_mut() {
                Value::Set(_, held) => path_start_mut(held, data),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The type of the place a `-> &T` call answers, the call itself or the one an `inline_container`
/// holds for the read of an element; `None` for another value.
fn link_answer_type(v: &Value, data: &Data) -> Option<Type> {
    match v.unspan() {
        Value::Call(d, _) if data.def(*d).returned_ref => {
            Some(match data.def(*d).returned().base() {
                Type::RefVar(inner) => inner.base().without_deps(),
                tp => tp.without_deps(),
            })
        }
        Value::Block(b) if b.name == "inline_container" => match b.operators.first()?.unspan() {
            Value::Set(_, held) => link_answer_type(held, data),
            _ => None,
        },
        _ => None,
    }
}

/// May `v` move the elements of a list the program names?  A record copied into a buffer the
/// compiler made, as a literal's member is, moves none.  A callee may move one through a name of its
/// own (`ds = &e.ds; ds += [x]`), which the disturbance summary does not say.
fn moves_a_list(
    v: &Value,
    function: &Function,
    data: &Data,
    disturbed: Option<&DisturbedParams>,
) -> bool {
    let copy = data.def_nr("OpCopyRecord");
    v.any_node(&mut |n| {
        if let Value::Call(d, args) = n
            && *d == copy
            && let Some(Value::Var(b)) = args.get(1).and_then(|to| path_start(to, data))
            && function.is_compiler_generated(*b)
            && !function.is_argument(*b)
        {
            // @FR-O-Proxy asks copy: a buffer that views nothing is a place of its own; no free is decided here.
            return !function.tp(*b).depend().is_empty();
        }
        may_move_here(n, data, disturbed)
            || matches!(n, Value::Call(d, args) if moves_an_argument(*d, args, data))
    })
}

/// What takes the start of a place ahead of the value.
enum Ahead {
    /// A temp of this type, for the place a `-> &T` call answers.
    Link(Type),
    /// `lift_indices`, with the indices.
    Lift,
}

/// How the start of `place` goes ahead of `values`; `None` where nothing has to or nothing may.
fn taken_ahead(
    place: &Value,
    values: &[Value],
    function: &Function,
    data: &Data,
    disturbed: Option<&DisturbedParams>,
) -> Option<Ahead> {
    let start = path_start(place, data)?;
    if !takes_a_turn(place, data) || !values.iter().any(|v| runs_a_call(v, data)) || kept_in_order()
    {
        return None;
    }
    let link = link_answer_type(start, data);
    if link.is_some()
        && values
            .iter()
            .any(|v| moves_a_list(v, function, data, disturbed))
    {
        return None;
    }
    Some(link.map_or(Ahead::Lift, Ahead::Link))
}

/// Bind the start of `place`, which a `-> &T` call answers, to a temp that owns nothing.
fn hold_link(
    place: &mut Value,
    tp: &Type,
    function: &mut Function,
    data: &Data,
    temp: &mut dyn FnMut(&mut Function, &Type) -> u16,
) -> Option<Value> {
    let at = path_start_mut(place, data)?;
    let held = temp(function, tp);
    function.set_skip_free(held);
    Some(v_set(held, std::mem::replace(at, Value::Var(held))))
}

impl Scopes<'_> {
    /// The operands of a record copy, `ls[0]` into `ls[1]`: what the place's path starts at and its
    /// indices go to `preamble` ahead of what was hoisted out of the value.  `written` is the place
    /// before the scan, and `hoisted_from` where each operand's part of `preamble` starts.
    pub(super) fn turn_copied_place(
        &mut self,
        written: &Value,
        hoisted_from: &[usize],
        preamble: &mut Vec<Value>,
        ls: &mut [Value],
        function: &mut Function,
        data: &Data,
    ) -> bool {
        let (value_from, value_to, place_to) = match hoisted_from {
            [a, b, c, ..] => (*a, *b, *c),
            _ => (0, 0, 0),
        };
        if !takes_a_turn(written, data) {
            return false;
        }
        let mut values = preamble[value_from..value_to].to_vec();
        values.push(ls[0].clone());
        let Some(ahead) = taken_ahead(written, &values, function, data, self.disturbed) else {
            return false;
        };
        let mut turn: Vec<Value> = preamble.drain(value_to..place_to).collect();
        if let Ahead::Link(tp) = ahead {
            turn.extend(hold_link(&mut ls[1], &tp, function, data, &mut |f, tp| {
                self.new_lift_var(f, tp)
            }));
        }
        lift_indices(
            &mut ls[1],
            &mut turn,
            function,
            data,
            (true, true),
            &mut |f, tp| self.new_lift_var(f, tp),
        );
        preamble.splice(value_from..value_from, turn);
        true
    }
}

fn at_temp(f: &mut Function, tp: &Type) -> u16 {
    let nr = f.next_var();
    f.add_temp_var(&format!("__at_{nr}"), tp)
}

/// The block that writes a slot which may be absent, or a tuple, with the start of the slot's path
/// and its indices taken ahead of the value; `None` where the block stays as it is.
pub(super) fn turned_slot_write(
    bl: &Block,
    function: &mut Function,
    data: &Data,
    disturbed: Option<&DisturbedParams>,
) -> Option<Block> {
    let (name, operators) = match bl.name {
        "nullable_elem_convert" => (
            bl.name,
            turned_nullable(&bl.operators, function, data, disturbed)?,
        ),
        // (The name says it had its turn: the block is scanned again.)
        "tuple_elem_index_set" | "tuple_field_set_via_assign" => (
            "tuple_set_in_turn",
            turned_tuple(&bl.operators, function, data, disturbed)?,
        ),
        _ => return None,
    };
    Some(Block {
        name,
        operators,
        ..bl.clone()
    })
}

/// The bind of a name that views a place.  Declared null first: a bind that is a name's first copies the
/// record a call answers, and the write would land in the copy.
fn viewed(bind: Value) -> Vec<Value> {
    match &bind {
        Value::Set(held, _) => vec![v_set(*held, Value::Null), bind],
        _ => vec![bind],
    }
}

/// `[…, v = <value>, p = <place>, …]`: the two change places.
fn turned_nullable(
    ops: &[Value],
    function: &mut Function,
    data: &Data,
    disturbed: Option<&DisturbedParams>,
) -> Option<Vec<Value>> {
    let (write, values) = ops.split_last()?;
    let Value::Insert(steps) = write.unspan() else {
        return None;
    };
    let Value::Set(to, place) = steps.first()?.unspan() else {
        return None;
    };
    let ahead = taken_ahead(place, values, function, data, disturbed)?;
    if let Value::Call(d, _) = path_start(place, data)?.unspan()
        && matches!(ahead, Ahead::Lift)
    {
        // A field of the record a call answers: no index, so the slot itself is bound first.  A
        // record the answer borrows may lie in a list the value moves.
        if !data.def(*d).returned().depend().is_empty()
            && values
                .iter()
                .any(|v| moves_a_list(v, function, data, disturbed))
        {
            return None;
        }
        let mut out = vec![steps[0].clone()];
        out.extend_from_slice(values);
        out.extend_from_slice(&steps[1..]);
        return Some(out);
    }
    let mut place = place.as_ref().clone();
    let mut out = Vec::new();
    if let Ahead::Link(tp) = ahead {
        let bind = hold_link(&mut place, &tp, function, data, &mut at_temp)?;
        out.extend(viewed(bind));
    }
    lift_indices(
        &mut place,
        &mut out,
        function,
        data,
        (true, true),
        &mut at_temp,
    );
    out.extend_from_slice(values);
    out.push(v_set(*to, place));
    out.extend_from_slice(&steps[1..]);
    Some(out)
}

/// `[<index temps>, t = <value>, <a write per member>]`: every write names the slot by its own copy
/// of the path (`@FR-E-Asgn`), so what the path starts at, its indices and its tests run once, ahead
/// of the value.  Where the value moves the list a `-> &T` call's place may lie in, the start runs
/// after the value.  A block with a followed index stays: it is moved where the value moves the list.
fn turned_tuple(
    ops: &[Value],
    function: &mut Function,
    data: &Data,
    disturbed: Option<&DisturbedParams>,
) -> Option<Vec<Value>> {
    if kept_in_order() || ops.iter().any(|op| super::args::is_followed(op, function)) {
        return None;
    }
    let first = ops.iter().position(|op| written_slot(op, data).is_some())?;
    let slots: Vec<&Value> = ops[first..]
        .iter()
        .map(|op| written_slot(op, data))
        .collect::<Option<_>>()?;
    let start = path_start(slots[0], data)?.clone();
    if !slots.iter().all(|p| path_start(p, data) == Some(&start)) {
        return None;
    }
    let mut out = ops.to_vec();
    let named = index_in_place(&mut out, first, data)?;
    let first = first - named;
    let mut held = Vec::new();
    let mut after = false;
    if runs_a_call(&start, data) {
        let link = link_answer_type(&start, data);
        after = link.is_some()
            && ops
                .iter()
                .any(|op| moves_a_list(op, function, data, disturbed));
        let tp = link.or_else(|| receiver_type(&start, function, data))?;
        let at = at_temp(function, &tp);
        function.set_skip_free(at);
        for op in &mut out[first..] {
            *path_start_mut(written_slot_mut(op, data)?, data)? = Value::Var(at);
        }
        held = viewed(v_set(at, start));
    }
    let runs = out[..first].iter().any(|op| runs_a_call(op, data))
        || out[first..].iter().any(|op| written_value_runs(op, data));
    let ahead = one_turn(&mut out[first..], (runs, runs && !after), function, data)?;
    if held.is_empty() && ahead.is_empty() {
        return None;
    }
    if after {
        out.splice(first..first, held);
        out.splice(0..0, ahead);
    } else {
        out.splice(0..0, held.into_iter().chain(ahead));
    }
    Some(out)
}

/// The parser names the last index of a slot ahead of the block's writes (`Parser::hoist_index_arg`),
/// so ahead of the indices before it too.  Puts it back where each write reads the name, for the
/// indices to run in the order they stand; answers how many binds went.
fn index_in_place(out: &mut Vec<Value>, first: usize, data: &Data) -> Option<usize> {
    let slot = written_slot(&out[first], data)?;
    let Value::Set(name, index) = out[0].unspan() else {
        return Some(0);
    };
    let name = *name;
    if first == 0 || !slot.any_node(&mut |n| matches!(n, Value::Var(v) if *v == name)) {
        return Some(0);
    }
    let index = index.as_ref().clone();
    for op in &mut out[first..] {
        super::args::replace_name(written_slot_mut(op, data)?, name, &index, &mut false);
    }
    out.remove(0);
    Some(1)
}

/// Which argument of a member's write is the slot?
fn slot_at(op: &Value, data: &Data) -> Option<usize> {
    let Value::Call(d, args) = op.unspan() else {
        return None;
    };
    let name = data.def(*d).name();
    if name == "OpCopyRecord" && args.len() > 1 {
        Some(1)
    } else {
        (name.starts_with("OpSet") && !args.is_empty()).then_some(0)
    }
}

fn written_slot<'v>(op: &'v Value, data: &Data) -> Option<&'v Value> {
    let at = slot_at(op, data)?;
    match op.unspan() {
        Value::Call(_, args) => args.get(at),
        _ => None,
    }
}

fn written_slot_mut<'v>(op: &'v mut Value, data: &Data) -> Option<&'v mut Value> {
    let at = slot_at(op, data)?;
    match op.unspan_mut() {
        Value::Call(_, args) => args.get_mut(at),
        _ => None,
    }
}

/// Does what a member's write puts in its slot run a call?
fn written_value_runs(op: &Value, data: &Data) -> bool {
    let slot = slot_at(op, data);
    matches!(op.unspan(), Value::Call(_, args)
        if args.iter().enumerate().any(|(i, a)| Some(i) != slot && runs_a_call(a, data)))
}

/// The indices and the tests of the slot `writes` share, to run once: each write reads the temps of
/// the first.  `None` where two of them do not have the same indices.
fn one_turn(
    writes: &mut [Value],
    which: (bool, bool),
    function: &mut Function,
    data: &Data,
) -> Option<Vec<Value>> {
    let mut temps = Vec::new();
    let mut ahead = Vec::new();
    for (n, op) in writes.iter_mut().enumerate() {
        let slot = written_slot_mut(op, data)?;
        let mut mine = Vec::new();
        let mut next = 0;
        lift_indices(slot, &mut mine, function, data, which, &mut |f, tp| {
            next += 1;
            if n > 0 && next <= temps.len() {
                return temps[next - 1];
            }
            let temp = at_temp(f, tp);
            temps.push(temp);
            temp
        });
        if n == 0 {
            ahead = mine;
        } else if !binds(&mine).eq(binds(&ahead)) {
            return None;
        }
    }
    Some(ahead)
}

fn binds(ops: &[Value]) -> impl Iterator<Item = (u16, &Value)> {
    ops.iter().filter_map(|op| match op.unspan() {
        Value::Set(v, index) => Some((*v, index.unspan())),
        _ => None,
    })
}
