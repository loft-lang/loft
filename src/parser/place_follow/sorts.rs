// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @I58 — `@FR-E-Place` — a sort beside a written place.  Where the element lands is counted, by the
//! standard library's private `landed`, before the sort puts one element in another's place: the elements
//! that come before it, and its equals that stood in front of it, as the sort is stable.  The compiler's own
//! sort (`OpSortVector`) has the count in front of it; the library's `sort` and `sort_by` have a form
//! (`<name>@pl_0i`) with one statement more.  A sort no written place stands beside is as it was.

use super::{
    Body, Cond, DefType, Event, Follow, Given, Handed, HashSet, Move, Ops, Parser, Stopped, Value,
    below, v_set,
};
use crate::data::{Data, Deps, IntegerSpec, STD_SOURCE, Type};
use crate::database::Parts;
use crate::parser::walk_position::is_stdlib_sort_fn;
use crate::variables::Function;

/// The library's count of where an element lands.
const LANDED: &str = "n_landed";

/// Is `d` the library's `sort` or `sort_by`, or an instance of one?
pub(super) fn is_sort(data: &Data, d: u32) -> bool {
    is_stdlib_sort_fn(data, d)
}

fn element_of(list: &Type) -> Option<Type> {
    match list.peel_link() {
        Type::Vector(elm, _) => Some((**elm).clone()),
        _ => None,
    }
}

impl Parser {
    /// A call of the library's sort `d`: the one list it moves, and what its key function does.
    pub(super) fn sort_event(
        &self,
        vars: &Function,
        d: u32,
        args: &[Value],
        follow: &Follow,
        body: &Body,
    ) -> Event {
        let on_list = self.list_event(vars, args.first(), follow, body, |steps, conds| {
            Event::Move(Move::Sort, steps, conds)
        });
        let sorted = match on_list {
            Event::Move(_, steps, conds) => Some((steps, conds)),
            Event::None => None,
            other => return other,
        };
        let steps = sorted.as_ref().map(|(steps, _)| *steps);
        match args
            .get(1)
            .map(|key| self.key_moves(vars, key, steps, follow, body))
        {
            None | Some(Ok(false)) => {}
            // Which element the place would name then is not said by any order of the list.
            Some(Ok(true)) => return Event::Renew(Vec::new()),
            Some(Err(why)) => return Event::Unknown(why),
        }
        let Some((steps, conds)) = sorted else {
            return Event::None;
        };
        let handed: Vec<Handed> = below(follow, 0, steps, &[], conds).into_iter().collect();
        if handed.is_empty() {
            Event::None
        } else if matches!(self.data.body(d).code.unspan(), Value::Null) {
            self.bodyless_event(d, handed)
        } else {
            Event::Call(d, handed)
        }
    }

    /// Does the key function `key` move a list on the way to `follow`, by what it captured or in the
    /// element it is given, where the sorted list is the one `steps` steps along?
    fn key_moves(
        &self,
        vars: &Function,
        key: &Value,
        steps: Option<usize>,
        follow: &Follow,
        body: &Body,
    ) -> Result<bool, Stopped> {
        let unknown = "a key function that is not known";
        let may_be = match key.unspan() {
            Value::Var(v) if body.functions.contains_key(v) => {
                vec![(body.functions[v], u16::MAX)]
            }
            _ => Self::functions_of(key, &mut |v| body.targets.get(&v).cloned()).ok_or(unknown)?,
        };
        let moves = |d: u32, handed: &[Handed]| {
            let closure = usize::from(self.closure_param(d).is_some());
            self.callee_effect(
                d,
                &Given::nothing(self.data.def(d).attributes().len() - closure),
                handed,
                &mut HashSet::new(),
            )
            .map(|e| e.moves)
        };
        let mut any = false;
        for (d, record) in may_be {
            if d == super::REACHES_NOTHING {
                continue;
            }
            if record != u16::MAX {
                any |= match self.call_event(vars, d, &[], record, follow, body) {
                    Event::None => false,
                    Event::Call(d, handed) => moves(d, &handed)?,
                    Event::Unknown(why) => return Err(why),
                    _ => return Err(unknown),
                };
            }
            // The record it is given may be the one the place lies in.
            let given = steps.and_then(|s| below(follow, 0, s + 1, &[], Vec::<Cond>::new()));
            if let Some(h) = given
                && matches!(self.data.def(d).def_type, DefType::Function)
            {
                any |= moves(d, &[h])?;
            }
        }
        Ok(any)
    }

    /// The element type a list of store row `row` holds, where the compiler sorts such a list itself.
    pub(super) fn sorted_type(&self, row: u16) -> Option<Type> {
        let db = &self.database;
        let narrow = |min: i32, span: i64, width: u8| {
            Type::Integer(IntegerSpec {
                min,
                max: i64::from(min) + span,
                forced_size: std::num::NonZeroU8::new(width),
                ..IntegerSpec::wide()
            })
        };
        Some(match &db.types.get(usize::from(row))?.parts {
            Parts::Base if row == db.name("integer") => Type::Integer(IntegerSpec::wide()),
            Parts::Base if row == db.name("float") => Type::Float,
            Parts::Base if row == db.name("single") => Type::Single,
            Parts::Base if row == db.name("text") => Type::Text(Deps::none()),
            Parts::Byte(min, false) => narrow(*min, 0xff, 1),
            Parts::ShortRaw(min, false) => narrow(*min, 0xffff, 2),
            Parts::Int(min, false) => narrow(*min, i64::from(i32::MAX) - i64::from(*min), 4),
            Parts::IntRaw(min, false) => narrow(*min, 0xffff_ffff, 4),
            _ => return None,
        })
    }

    /// `index = landed(list, index)`, for the elements of type `of`.
    fn landed(&mut self, list: Value, of: &Type, index: u16) -> Option<Value> {
        let template = self.data.source_nr(STD_SOURCE, LANDED);
        if template == u32::MAX {
            return None;
        }
        let types = [
            Type::Vector(Box::new(of.clone()), Deps::none()),
            Type::Integer(IntegerSpec::wide()),
        ];
        // The instance belongs to no function that is being read.
        let context = std::mem::replace(&mut self.context, u32::MAX);
        let count = self.instantiate_template(template, &LANDED[2..], &types);
        self.context = context;
        (count != u32::MAX).then(|| v_set(index, Value::Call(count, vec![list, Value::Var(index)])))
    }

    /// `sort`, an `OpSortVector` of the list the element at `index` stands in, behind the count.
    pub(super) fn count_before_sort(
        &mut self,
        sort: Value,
        index: u16,
        conds: &[Cond],
        ops: Ops,
    ) -> Value {
        let count = match sort.unspan() {
            Value::Call(_, args) => self
                .sorted_type(super::row_of(args))
                .and_then(|of| self.landed(args[0].clone(), &of, index)),
            _ => None,
        };
        match count {
            Some(count) => Value::Insert(vec![ops.when(conds, vec![count]), sort]),
            None => sort,
        }
    }

    /// Puts the count in `code`, the body of a form of the library's sort `d`: `index` names the
    /// element.
    pub(super) fn count_in_sort(
        &mut self,
        d: u32,
        vars: &Function,
        code: &mut Value,
        index: u16,
    ) -> bool {
        let named = |name: &str| {
            (0..vars.count()).find(|&v| vars.name(v) == name && vars.label(v).is_empty())
        };
        // By key, the keys stand in the order of the elements until `pos` is made.
        let by_key = self.data.def(d).source_name() == "sort_by";
        let (list, before) = if by_key {
            (named("keys"), named("pos"))
        } else {
            (Some(0), None)
        };
        let Some(list) = list else { return false };
        let Some(of) = element_of(vars.tp(list)) else {
            return false;
        };
        let Some(count) = self.landed(Value::Var(list), &of, index) else {
            return false;
        };
        let Value::Block(bl) = code else { return false };
        let at = match (by_key, before) {
            (false, _) => Some(0),
            (true, Some(pos)) => (bl.operators.iter())
                .position(|s| s.any_node(&mut |n| matches!(n, Value::Set(v, _) if *v == pos))),
            (true, None) => None,
        };
        let Some(at) = at else { return false };
        bl.operators.insert(at, count);
        true
    }
}
