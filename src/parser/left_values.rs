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

use super::{Parser, Value};
use crate::data::{Deps, Type};
use crate::lexer::Position;

impl Parser {
    /// An exit is read: out of `levels` loops and the one around them, or out of the function
    /// (`None`).  Marks the assignments whose right side it stands in, on pass 1.
    pub(super) fn value_left(&mut self, levels: Option<u16>) {
        if !self.first_pass || self.open_assigns.is_empty() {
            return;
        }
        let ended = levels.map(|lv| self.vars.loops_out(lv));
        for open in &mut self.open_assigns {
            open.leave(self.context, ended.as_deref());
        }
    }

    /// `@FR-E-Left` — the steps that go before the write to `to`, a place of type `place`, where
    /// pass 1 found that the right side at `at` can leave the statement: the place's indices, and
    /// the value, which the write then takes by its name (`preset_rhs`).  A name bound here for
    /// the first time holds nothing yet, and a number, a `fn` or a file is written once it is
    /// there.
    pub(super) fn value_before_place(
        &mut self,
        op: &str,
        place: &Type,
        to: &mut Value,
        at: &Position,
    ) -> Option<(u16, Vec<Value>)> {
        if let Value::Var(v) = to.unspan()
            && (!self.vars.is_defined(*v)
                || self.first_bind_targets.last().map(String::as_str) == Some(self.vars.name(*v)))
        {
            return None;
        }
        let (name, bind, tp) = self.value_first(op, place, at)?;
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
    /// statement: the name, the bind and the type it got.
    pub(super) fn value_first(
        &mut self,
        op: &str,
        place: &Type,
        at: &Position,
    ) -> Option<(u16, Value, Type)> {
        let key = (self.context, at.line, at.pos);
        if self.first_pass || self.preset_rhs.is_some() || !self.left_values.contains(&key) {
            return None;
        }
        let held = self.held_type(op, place)?;
        self.left_values.remove(&key);
        let name = self.create_unique("value", &held);
        self.vars.defined(name);
        let mut bind = Value::Var(name);
        let own = Value::Var(name);
        self.parse_assign_op(&mut bind, "=", &held, &own, held.clone(), name, false);
        self.left_values.insert(key);
        Some((name, bind, self.vars.tp(name).clone()))
    }

    /// The type of the value `op` gives to a place of type `place`, where it may be built in it.
    fn held_type(&self, op: &str, place: &Type) -> Option<Type> {
        let place = match place.base() {
            Type::RefVar(named) => named.as_ref(),
            _ => place,
        };
        match place.base() {
            Type::Text(_) if matches!(op, "=" | "+=") => Some(Type::Text(Deps::none())),
            Type::Reference(..) | Type::Enum(_, true, _) | Type::Vector(..) | Type::Tuple(..)
                if op == "=" =>
            {
                Some(place.without_deps())
            }
            _ if op == "=" && crate::data::is_keyed(place) => Some(place.without_deps()),
            Type::Vector(..) if op == "+=" => Some(place.base().without_deps()),
            _ if op == "+=" && crate::data::is_keyed(place) => {
                let record = Box::new(place.content().without_deps());
                Some(Type::Vector(record, Deps::none()))
            }
            _ => None,
        }
    }
}
