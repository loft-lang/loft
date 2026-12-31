// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-E-Asgn`, `@FR-E-Asgn-Compound` — a value that a `break`, `continue` or `return` can leave is
//! made before its place is touched.
//!
//! An assignment computes its value and writes it after.  A literal, a list and a text are
//! built straight into the place they go to, which shows no difference as long as the value is
//! always finished.  Where the right side can leave the statement, the part built so far would
//! stay in the place, so such a value gets a name of its own first: `v += [x, y ?? continue]`
//! reads as `t = [x, y ?? continue]; v += t`.  Asked once, for every way to build in place.
//! Part of assignment (`@F15`).
//!
//! What stands around the exit says whether the place is touched by then (`touched_by`): a text or
//! a list that is written whole is emptied first, whatever its value is; items are added one by
//! one; a record is filled field by field, and what it held is released before a block or an arm
//! runs; and `e = v[i] ?? return` has written nothing.

use super::{Parser, Value};
use crate::data::{Deps, Type};
use crate::lexer::Position;

/// What an exit stands in, the outermost of these inside the right side: a set of the `IN_` bits.
pub(super) type Standing = u8;

/// Nothing: the right side is the exit, or a `??` with one.
const BARE: Standing = 1;
/// The arguments of a call.
pub(super) const IN_CALL: Standing = 2;
/// The fields of a record or the members of a tuple.
pub(super) const IN_RECORD: Standing = 4;
/// The items of a list.
pub(super) const IN_ITEMS: Standing = 8;
/// A hole of a text.
pub(super) const IN_TEXT: Standing = 16;
/// The right operand of an operator, whose left one is there already.
pub(super) const IN_JOIN: Standing = 32;
/// A block, or the condition or an arm of an `if` or a `match`.
pub(super) const IN_CHOICE: Standing = 64;

/// `@FR-I-Break` — a call that is handed a loop's cursor as argument `arg`, and leaves the
/// assignment if `callee` (a definition name) breaks it.
pub(super) struct BreakingCall {
    pub callee: String,
    pub arg: usize,
    pub stands: Standing,
}

/// The exits read so far in the right side of an open assignment.
#[derive(Default)]
pub(crate) struct Exits {
    /// What is being read now, `None` until something opens.
    around: Option<Standing>,
    left: Vec<Standing>,
    calls: Vec<BreakingCall>,
}

impl Parser {
    /// Something opens in the innermost right side.  What stands around it already wins: the
    /// items of a list in a call's argument are not the place's.  Answers what
    /// [`Self::stands_again`] puts back at its end.
    pub(super) fn stands_in(&mut self, what: Standing) -> Option<Standing> {
        let exits = &mut self.open_assigns.last_mut()?.exits;
        let was = exits.around;
        exits.around = was.or(Some(what));
        was
    }

    pub(super) fn stands_again(&mut self, was: Option<Standing>) {
        if let Some(open) = self.open_assigns.last_mut() {
            open.exits.around = was;
        }
    }

    /// How many exits the innermost right side has, for [`Self::exits_since_stand_in`].
    pub(super) fn exits_so_far(&self) -> (usize, usize) {
        self.open_assigns
            .last()
            .map_or((0, 0), |o| (o.exits.left.len(), o.exits.calls.len()))
    }

    /// The exits read since stood in `what` after all: `(` opens a tuple once its `,` is read.
    pub(super) fn exits_since_stand_in(&mut self, since: (usize, usize), what: Standing) {
        if let Some(open) = self.open_assigns.last_mut()
            && open.exits.around.is_none()
        {
            for stands in open.exits.left.iter_mut().skip(since.0) {
                *stands = what;
            }
            for call in open.exits.calls.iter_mut().skip(since.1) {
                call.stands = what;
            }
        }
    }

    /// An exit is read: out of `levels` loops and the one around them, or out of the function
    /// (`None`).  Marks the assignments whose right side it stands in, on pass 1.
    pub(super) fn value_left(&mut self, levels: Option<u16>) {
        self.each_left(levels, |exits| {
            exits.left.push(exits.around.unwrap_or(BARE));
        });
    }

    /// The call of `callee`, handed a loop's cursor as argument `arg`, ends that loop (`levels`
    /// out, or the function that was itself handed it, `None`) if `callee` breaks it.
    pub(super) fn value_may_leave(&mut self, levels: Option<u16>, callee: &str, arg: usize) {
        self.each_left(levels, |exits| {
            exits.calls.push(BreakingCall {
                callee: callee.to_string(),
                arg,
                stands: exits.around.unwrap_or(BARE),
            });
        });
    }

    fn each_left(&mut self, levels: Option<u16>, mark: impl Fn(&mut Exits)) {
        if !self.first_pass || self.open_assigns.is_empty() {
            return;
        }
        let ended = levels.map(|lv| self.vars.loops_out(lv));
        for open in &mut self.open_assigns {
            if open.is_left(self.context, ended.as_deref()) {
                mark(&mut open.exits);
            }
        }
    }

    /// The right side that starts at `key` is read: its exits are kept for pass 2.
    pub(super) fn keep_exits(&mut self, key: (u32, u32, u32), exits: Exits) {
        if !exits.left.is_empty() {
            let stands = exits.left.iter().fold(0, |all, s| all | s);
            *self.left_values.entry(key).or_default() |= stands;
        }
        self.may_leave
            .extend(exits.calls.into_iter().map(|call| (key, call)));
    }

    /// `@FR-E-Left` — the steps that go before the write to `to`, a place of type `place` in one of
    /// type `held_by`, where pass 1 found that the right side at `at` can leave the statement: the
    /// place's indices, and the value, which the write then takes by its name (`preset_rhs`).  A
    /// name bound here for the first time holds nothing yet, and a number, a `fn` or a file is
    /// written once it is there.
    pub(super) fn value_before_place(
        &mut self,
        op: &str,
        place: &Type,
        held_by: &Type,
        to: &mut Value,
        at: &Position,
    ) -> Option<(u16, Vec<Value>)> {
        if let Value::Var(v) = to.unspan()
            && (!self.vars.exists(*v)
                || !self.vars.is_defined(*v)
                || self.first_bind_targets.last().map(String::as_str) == Some(self.vars.name(*v)))
        {
            return None;
        }
        let face = self.declared_face(to, place, held_by);
        let place = face.as_ref().unwrap_or(place);
        let (name, bind, tp) = self.value_first(op, place, false, at)?;
        self.preset_rhs = Some((Value::Var(name), tp));
        let mut lifted = to.clone();
        let mut steps = Vec::new();
        if let Some(sets) = self.lift_index_temps_where(&mut lifted, &|_, index| {
            !matches!(index.unspan(), Value::Int(_))
        }) {
            steps = sets;
            *to = lifted;
        }
        steps.push(bind);
        Some((name, steps))
    }

    /// The right side at `at`, read as the bind of a name of its own where it can leave the
    /// statement: the name, the bind and the type it got.  `member`: the place is a tuple's member.
    pub(super) fn value_first(
        &mut self,
        op: &str,
        place: &Type,
        member: bool,
        at: &Position,
    ) -> Option<(u16, Value, Type)> {
        let key = (self.context, at.line, at.pos);
        if self.first_pass || self.preset_rhs.is_some() {
            return None;
        }
        let stands = *self.left_values.get(&key)?;
        // A slot that holds `S?` in place gives and takes the `S?` a program names.
        let slot = self.data.slot_value_type(place);
        let in_slot = member || slot.is_some();
        let held = Self::held_type(op, slot.as_ref().unwrap_or(place), in_slot, stands)?;
        self.left_values.remove(&key);
        let name = self.create_unique("value", &held);
        self.vars.defined(name);
        self.vars.set_annotated(name);
        let mut bind = Value::Var(name);
        let own = Value::Var(name);
        self.parse_assign_op(&mut bind, "=", &held, &own, held.clone(), name, false);
        self.left_values.insert(key, stands);
        Some((name, bind, self.vars.tp(name).clone()))
    }

    /// The type of the value `op` gives to a place of type `place`, where one that is left at
    /// `stands` would have touched it.
    fn held_type(op: &str, place: &Type, in_slot: bool, stands: Standing) -> Option<Type> {
        let place = match place.base() {
            Type::RefVar(named) => named.as_ref(),
            _ => place,
        };
        if stands & Self::touched_by(op, place, in_slot) == 0 {
            return None;
        }
        if op == "=" {
            return Some(place.without_deps());
        }
        Some(match place.base() {
            tp @ (Type::Text(_) | Type::Vector(..)) => tp.without_deps(),
            // A keyed list takes the items of a plain one.
            _ => Type::Vector(Box::new(place.content().without_deps()), Deps::none()),
        })
    }

    /// The exits at which a place of type `place` is written by then.  `in_slot`: a tuple's member,
    /// or a field or an element that holds an `S?`.
    fn touched_by(op: &str, place: &Type, in_slot: bool) -> Standing {
        let list = matches!(place.base(), Type::Vector(..)) || crate::data::is_keyed(place);
        match (op, place.base()) {
            ("=", Type::Text(_) | Type::Tuple(..)) => Standing::MAX,
            ("=", _) if list || in_slot => Standing::MAX,
            ("=", Type::Enum(_, true, _)) => !BARE,
            ("=", Type::Reference(..)) => IN_RECORD | IN_CHOICE,
            ("+=", Type::Text(_)) => IN_TEXT | IN_JOIN,
            ("+=", _) if list => IN_ITEMS | IN_JOIN,
            _ => 0,
        }
    }
}
