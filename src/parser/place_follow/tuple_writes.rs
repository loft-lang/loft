// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-E-Place` — a tuple written into a list is one write, of one element.
//!
//! `v.one[i]! = (f(v), 7)` is a block with a write per member, each with its own copy of the place.
//! Where a member's value moves the list, the indices of the place go into variables once and
//! every member is written through them.

use super::{Function, HashSet, Parser, Stopped, Value, Writes};
use crate::scopes::tuple_slots::{
    each_slot, first_write, index_in_place, put_values, slots, take_values,
};

/// The variables `front` binds, in order.
fn bound_in(front: &[Value]) -> Vec<u16> {
    let mut out = Vec::new();
    for op in front {
        op.walk(&mut |n| {
            if let Value::Set(v, _) = n
                && !out.contains(v)
            {
                out.push(*v);
            }
        });
    }
    out
}

/// `v` with each variable of `from` named as the one of `to` at the same position.
fn renamed(mut v: Value, from: &[u16], to: &[u16]) -> Value {
    let by = |x: u16| from.iter().position(|f| *f == x).map_or(x, |i| to[i]);
    v.map_nodes(&mut |n| match n {
        Value::Var(x) | Value::Set(x, _) => *x = by(*x),
        _ => {}
    });
    v
}

impl Parser {
    /// The writes inside the values of the tuple write `ops`, the members' own writes aside.
    pub(super) fn follow_in_members(
        &mut self,
        vars: &mut Function,
        ops: &mut Vec<Value>,
        w: &mut Writes,
    ) {
        let Some(first) = first_write(ops, &self.data) else {
            return;
        };
        let writes = ops.split_off(first);
        let mut out = Vec::with_capacity(ops.len());
        for mut op in std::mem::take(ops) {
            let mut front = Vec::new();
            self.follow_writes_in(vars, &mut op, &mut front, true, w);
            out.append(&mut front);
            out.push(op);
        }
        for mut op in writes {
            let mut front = Vec::new();
            let one = std::slice::from_mut(&mut op);
            let mut values = take_values(one, &self.data);
            for v in &mut values {
                self.follow_writes_in(vars, v, &mut front, false, w);
            }
            put_values(one, &self.data, values);
            out.append(&mut front);
            out.push(op);
        }
        *ops = out;
    }

    /// The tuple write `ops` with its place following the element; as it was where nothing moves it.
    pub(super) fn follow_tuple(
        &mut self,
        vars: &mut Function,
        ops: &mut Vec<Value>,
        w: &mut Writes,
    ) {
        match self.tuple_followed(vars, ops, w) {
            Ok(Some(new)) => {
                *ops = new;
                w.changed = true;
            }
            Ok(None) => {}
            Err(why) => self.note(vars, why),
        }
    }

    fn tuple_followed(
        &mut self,
        vars: &mut Function,
        ops: &[Value],
        w: &mut Writes,
    ) -> Result<Option<Vec<Value>>, Stopped> {
        let Some(first) = first_write(ops, &self.data) else {
            return Err("a tuple's write of another shape");
        };
        let mut out = ops.to_vec();
        let first = first - index_in_place(&mut out, first, &self.data);
        let places = slots(&out[first..], &self.data);
        let Some(at) = places.first() else {
            return Ok(None);
        };
        let Some(follow) = self.follow_of(vars, at, &w.body) else {
            return Ok(None);
        };
        // What runs beside the place: what stands in front of the writes, and the values.
        let mut writes = out.split_off(first);
        let mut values = take_values(&mut writes, &self.data);
        let mut seen = HashSet::new();
        let mut e = self.effect_of_indices(vars, at, &w.body, &mut seen)?;
        for x in out.iter().chain(&values) {
            seen.clear();
            let x = match x.unspan() {
                Value::Set(_, value) => value.as_ref(),
                _ => x,
            };
            e.join(self.effect(vars, x, &follow, &w.body, &mut seen)?);
        }
        if !e.moves {
            return Ok(None);
        }
        let (mut front, mut given) = (Vec::new(), Vec::new());
        let mut settled = Vec::with_capacity(places.len());
        for (n, mut place) in places.into_iter().enumerate() {
            let (mut mine, mut found) = (Vec::new(), Vec::new());
            self.settle(
                vars, &mut place, e.ends, &mut mine, &mut found, &w.body, w.ops,
            )?;
            if n == 0 {
                (front, given) = (mine, found);
            } else {
                let (from, to) = (bound_in(&mine), bound_in(&front));
                if from.len() != to.len() || found.len() != given.len() {
                    return Err("a tuple's members in two places");
                }
                place = renamed(place, &from, &to);
            }
            settled.push(place);
        }
        let Some(f) = self.followed_by(vars, &settled[0], &given, &w.body) else {
            return Err("a place of another shape");
        };
        if e.write_is_lost() {
            self.tell_lost(w);
        }
        for x in out.iter_mut().chain(&mut values) {
            self.fix_up(vars, x, &f, &w.body, w.ops);
        }
        put_values(&mut writes, &self.data, values);
        let mut settled = settled.into_iter();
        each_slot(&mut writes, &self.data, &mut |slot| {
            if let Some(place) = settled.next() {
                *slot = place;
            }
        });
        front.append(&mut out);
        front.append(&mut writes);
        Ok(Some(front))
    }
}
