// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-Col-Group` — a write through a `&` link that may name one of several lists of one struct.
//! Which list it is, is not known, and no write asks: the record enters or leaves every member of
//! the group, and the place in the list is the link's own.  `w.insert(i, r)` appends `r` to the
//! group and moves the last slot of the list `w` names to `i`; `w.remove(i)` takes the record at
//! `w[i]` out of every member and releases it; `w[i] = r` writes the record, and files it again; an
//! append of a whole list makes each record in the group.

use super::group_holders::GroupHolder;
use super::{Parser, Parts, Type, Value, v_block, v_if};
use crate::data::{Deps, IntegerSpec, v_loop, v_set};
use crate::database::CLEAR_KEYED_VIEW;

/// The type an append names where it is to no field of a record.
const NO_TYPE: Value = Value::Int(65535);

impl Parser {
    /// A variable that only names a record or list the group holds.
    fn group_view(&mut self, name: &str, tp: &Type) -> u16 {
        let v = self.create_unique(name, tp);
        self.vars.defined(v);
        self.vars.mark_inline_ref(v);
        self.vars.set_skip_free(v);
        v
    }

    fn group_number(&mut self, name: &str) -> u16 {
        let v = self.create_unique(name, &Type::Integer(IntegerSpec::wide()));
        self.vars.defined(v);
        v
    }

    /// The type of the records of the group of `h`, and its number.
    fn group_element(&self, h: &GroupHolder) -> (Type, u16) {
        let list = self
            .database
            .field_content_at(h.tp, h.off)
            .unwrap_or(u16::MAX);
        let tp = self.database.content(list);
        let def = (0..self.data.definitions.len() as u32)
            .find(|d| self.data.def(*d).known_type() == tp)
            .unwrap_or(u32::MAX);
        (Type::Reference(def, Deps::none()), tp)
    }

    /// A new record of the group.
    fn group_made(&mut self, h: &GroupHolder) -> Value {
        self.on_field("OpNewRecord", h, &[h.base()], 0)
    }

    /// `rec` filed in every member.
    fn group_filed(&mut self, h: &GroupHolder, rec: &Value) -> Value {
        self.on_field("OpFinishRecord", h, &[h.base(), rec.clone()], 0)
    }

    /// `rec` leaves the members of the group: the lists, or those with a key.
    fn group_unlinked(&mut self, h: &GroupHolder, rec: &Value, lists: bool) -> Vec<Value> {
        let mut out = Vec::new();
        for (off, tp, _) in self.database.keyed_group_members(h.tp, h.off) {
            let list = matches!(self.database.types[tp as usize].parts, Parts::Array(_));
            if list == lists {
                let field = Self::field_at(&h.place, off, tp);
                let view = Value::Int(i32::from(tp | CLEAR_KEYED_VIEW));
                out.push(self.cl("OpHashRemove", &[field, rec.clone(), view]));
            }
        }
        out
    }

    /// The record `rec` leaves the group and is released.
    pub(super) fn group_removed(&mut self, h: &GroupHolder, rec: &Value) -> Vec<Value> {
        let tp = self
            .database
            .field_content_at(h.tp, h.off)
            .unwrap_or(u16::MAX);
        let field = Self::field_at(&h.place, h.off, tp);
        let mut ops = self.group_unlinked(h, rec, false);
        ops.extend(self.group_unlinked(h, rec, true));
        ops.push(self.cl(
            "OpHashRemove",
            &[field, rec.clone(), Value::Int(i32::from(tp))],
        ));
        ops
    }

    /// `w.remove(index)` with the element in variable `rec`: was there one?
    pub(super) fn group_removal(&mut self, h: &GroupHolder, rec: u16) -> Value {
        let there = self.cl("OpConvBoolFromRef", &[Value::Var(rec)]);
        let mut ops = self.group_removed(h, &Value::Var(rec));
        ops.push(Value::Boolean(true));
        let gone = v_block(ops, Type::Boolean, "remove_several");
        v_if(there, gone, Value::Boolean(false))
    }

    /// `index` counted from the start of `list`, in `at`.
    fn index_from_start(&mut self, at: u16, list: &Value, index: &Value) -> Value {
        let len = self.cl("OpLengthVector", std::slice::from_ref(list));
        let behind = self.cl("OpLtInt", &[index.clone(), Value::Long(0)]);
        let from_end = self.cl("OpAddInt", &[index.clone(), len]);
        v_set(at, v_if(behind, from_end, index.clone()))
    }

    /// The last record of the list `w` names stands at `index`.  Its slot is moved, and the record
    /// stays.
    fn last_to(&mut self, w: &Value, index: &Value) -> Vec<Value> {
        let slot = Value::Int(i32::from(self.database.name("single")));
        let at = self.group_number("place_at");
        let nr = self.group_number("place_nr");
        let (size, last) = (Value::Int(4), Value::Var(at));
        let len = self.cl("OpLengthVector", std::slice::from_ref(w));
        let end = self.cl("OpMinInt", &[len, Value::Long(1)]);
        let read = self.cl(
            "OpGetVectorNullable",
            &[w.clone(), size.clone(), last.clone()],
        );
        let read = self.cl("OpGetInt4Full", &[read, Value::Int(0)]);
        let gone = self.cl("OpRemoveVector", &[w.clone(), slot.clone(), last]);
        let room = self.cl("OpInsertVector", &[w.clone(), size, index.clone(), slot]);
        let write = self.cl("OpSetInt4Raw", &[room, Value::Int(0), Value::Var(nr)]);
        vec![
            v_set(at, end),
            v_set(nr, read),
            Value::Drop(Box::new(gone)),
            write,
        ]
    }

    /// `w.insert(index, …)`: `set` writes the element in variable `rec`.  An index outside the list
    /// makes no record.
    pub(super) fn group_inserted(
        &mut self,
        h: &GroupHolder,
        w: &Value,
        index: &Value,
        rec: u16,
        set: Value,
    ) -> Vec<Value> {
        let at = self.group_number("index_at");
        let bind = self.index_from_start(at, w, index);
        let made = self.group_made(h);
        let mut ops = vec![v_set(rec, made), set, self.group_filed(h, &Value::Var(rec))];
        ops.extend(self.last_to(w, &Value::Var(at)));
        let len = self.cl("OpLengthVector", std::slice::from_ref(w));
        let from = self.cl("OpLeInt", &[Value::Long(0), Value::Var(at)]);
        let to = self.cl("OpLeInt", &[Value::Var(at), len]);
        let inside = v_if(from, to, Value::Boolean(false));
        let write = v_block(ops, Type::Void, "insert_several");
        vec![bind, v_if(inside, write, Value::Null)]
    }

    /// `w[index] = …`: `write` makes the write of the element in variable `rec`, which is null for an
    /// index outside the list.  A record that enters again is the last of each list: in the one `w`
    /// names it goes back.
    pub(super) fn group_replaced(
        &mut self,
        h: &GroupHolder,
        w: &Value,
        index: &Value,
        rec: u16,
        write: impl FnOnce(&mut Self) -> Value,
    ) -> Value {
        let held = Value::Var(rec);
        let there = self.cl("OpConvBoolFromRef", std::slice::from_ref(&held));
        let mut ops = self.group_unlinked(h, &held, false);
        let at = self.group_number("index_at");
        ops.push(self.index_from_start(at, w, index));
        ops.push(write(self));
        ops.extend(self.group_unlinked(h, &held, true));
        ops.push(self.group_filed(h, &held));
        ops.extend(self.last_to(w, &Value::Var(at)));
        let write = v_block(ops, Type::Void, "replace_several");
        v_if(there, write, Value::Null)
    }

    /// The appends to the list `to` in `code`, which `h` holds by a link to one of several lists:
    /// each record is made in the group.  An operation in bulk fills the one list, and which others
    /// are owed is not known.
    pub(super) fn append_by_record(&mut self, code: &mut Value, to: &Value, h: &GroupHolder) {
        let append = self.data.def_nr("OpAppendVector");
        let repeat = self.data.def_nr("OpAppendCopy");
        let record = self.data.def_nr("OpNewRecord");
        let finish = self.data.def_nr("OpFinishRecord");
        let to = to.unspan().clone();
        let tp = self
            .database
            .field_content_at(h.tp, h.off)
            .unwrap_or(u16::MAX);
        let place = Self::field_at(&h.place, h.off, tp);
        code.map_nodes(&mut |n| {
            let Value::Call(d, args) = n.unspan() else {
                return;
            };
            let Some(first) = args.first().map(Value::unspan) else {
                return;
            };
            if *first != to && *first != *place.unspan() && *first != *h.place.unspan() {
                return;
            }
            let (d, args) = (*d, args.clone());
            let alone = args.last() == Some(&NO_TYPE);
            if d == append {
                *n = self.append_each(h, &args[1]);
            } else if d == repeat {
                *n = self.repeat_last(h, &to, &args[1]);
            } else if d == record && alone {
                *n = self.group_made(h);
            } else if d == finish && alone {
                *n = self.group_filed(h, &args[1]);
            }
        });
    }

    /// A copy of every record of the list `from`, in the group.
    fn append_each(&mut self, h: &GroupHolder, from: &Value) -> Value {
        let (elem, tp) = self.group_element(h);
        let list_tp = Type::Vector(Box::new(elem.clone()), Deps::none());
        let list = self.group_view("append_from", &list_tp);
        let i = self.group_number("append_at");
        let source = self.cl("OpVectorRef", &[Value::Var(list), Value::Var(i)]);
        let len = self.cl("OpLengthVector", &[Value::Var(list)]);
        let mut ops = vec![v_set(list, from.clone())];
        ops.extend(self.group_copies(h, len, i, source, (&elem, tp)));
        v_block(ops, Type::Void, "append_each")
    }

    /// `[x; count]`, whose `x` is made: the last record of `w` stands in it `count` times.
    fn repeat_last(&mut self, h: &GroupHolder, w: &Value, count: &Value) -> Value {
        let (elem, tp) = self.group_element(h);
        // A work reference, as `w.remove(i)` has: the record itself and never a copy of it, for
        // it may go.
        let last = self.vars.work_refs(&elem, &mut self.lexer);
        self.change_var_type(last, &elem);
        self.vars.mark_inline_ref(last);
        self.vars.set_skip_free(last);
        let held = Value::Var(last);
        let n = self.group_number("repeat");
        let i = self.group_number("append_at");
        let len = self.cl("OpLengthVector", std::slice::from_ref(w));
        let end = self.cl("OpMinInt", &[len, Value::Long(1)]);
        let read = self.cl("OpVectorRefNullable", &[w.clone(), end]);
        let more = self.cl("OpMinInt", &[count.clone(), Value::Long(1)]);
        let none = self.cl("OpLtInt", &[Value::Var(n), Value::Long(0)]);
        let gone = v_block(self.group_removed(h, &held), Type::Void, "repeat_none");
        let mut ops = vec![
            v_set(n, more),
            v_set(last, read),
            v_if(none, gone, Value::Null),
        ];
        ops.extend(self.group_copies(h, Value::Var(n), i, held, (&elem, tp)));
        v_block(ops, Type::Void, "repeat_last")
    }

    /// `count` new records of the group, the one at `i` a copy of `source`.
    fn group_copies(
        &mut self,
        h: &GroupHolder,
        count: Value,
        i: u16,
        source: Value,
        (elem, tp): (&Type, u16),
    ) -> Vec<Value> {
        let n = self.group_number("append_nr");
        let rec = self.group_view("append_rec", elem);
        let done = self.cl("OpLeInt", &[Value::Var(n), Value::Var(i)]);
        let made = self.group_made(h);
        let tp = Value::Int(i32::from(tp));
        let copy = self.cl("OpCopyRecord", &[source, Value::Var(rec), tp]);
        let filed = self.group_filed(h, &Value::Var(rec));
        let next = self.cl("OpAddInt", &[Value::Var(i), Value::Long(1)]);
        let body = vec![
            v_if(done, Value::Break(0), Value::Null),
            v_set(rec, made),
            copy,
            filed,
            v_set(i, next),
        ];
        vec![
            v_set(n, count),
            v_set(i, Value::Long(0)),
            v_loop(body, "append_records"),
        ]
    }
}
