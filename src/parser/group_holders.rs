// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-Col-Group` — which record a collection field is read from, and what a write through one
//! member of a linked group owes the others.  A field of a struct has one record type; a field of a
//! struct enum's value has one for each variant that keeps it at that place, and the variants'
//! groups may differ, so what is owed is made for each and the value's tag picks it.

use super::{DefType, Parser, Parts, Type, Value, v_if};
use crate::data::{Deps, v_set};
use crate::use_analysis::through_null_arm;

/// One record type a collection field may be read from.
#[derive(Clone)]
pub(crate) struct GroupHolder {
    /// The tag `value` must bear; unused where the record is no variant.
    tag: i32,
    value: Value,
    /// The field read, its guard kept: `OpGetField(base, off, ..)`.
    pub(crate) place: Value,
    pub(crate) tp: u16,
    pub(crate) off: u16,
    /// The link the list was named by, where it may name another list of the record: the member is
    /// not known, and the place written is the link's.
    pub(crate) link: Option<Value>,
}

impl GroupHolder {
    pub(super) fn base(&self) -> Value {
        match &self.place {
            Value::Call(_, args) => args.first().cloned().unwrap_or(Value::Null),
            _ => Value::Null,
        }
    }
}

impl Parser {
    /// The record types the collection `coll` may be read from; `parent_tp`, where the caller has
    /// it, is the type of the record the read names.  Empty for a place that is no record's field.
    pub(crate) fn group_holders(&self, coll: &Value, parent_tp: Option<&Type>) -> Vec<GroupHolder> {
        if self.first_pass {
            return Vec::new();
        }
        let place = through_null_arm(&self.data, coll).unspan();
        match place {
            // A pattern's payload binding, or a `&` link: the field it was bound from.
            Value::Var(v) => {
                self.note_link_write(*v);
                match self.vars.mv_field_origin.get(v) {
                    Some((origin, parent)) if !matches!(origin.unspan(), Value::Var(_)) => {
                        let mut hs = self.group_holders(origin, Some(parent));
                        if self.link_names_several(*v) {
                            for h in &mut hs {
                                h.link = Some(Value::Var(*v));
                            }
                        }
                        hs
                    }
                    _ => Vec::new(),
                }
            }
            Value::Call(nr, args)
                if self.data.def(*nr).name() == "OpGetDbRef"
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(c)) if *c == self.closure_param) =>
            {
                if let Some(Value::Int(off)) = args.get(1).map(Value::unspan) {
                    self.note_captured_link_write(*off);
                    return self.captured_several(place);
                }
                Vec::new()
            }
            Value::Block(bl) if bl.name == Self::VARIANT_FIELD => match bl.operators.as_slice() {
                [chain] => self.getter_holders(chain),
                _ => Vec::new(),
            },
            Value::Call(nr, args)
                if args.len() == 3 && self.data.def(*nr).name() == "OpGetField" =>
            {
                let tags = self.tags_tested(&args[0]);
                // A read that names one variant is of that one: a literal's record, whose tag is
                // written last, or an arm's root capture.
                if tags.is_empty()
                    && let Some(tp) = parent_tp
                    && matches!(tp.base(), Type::Reference(d, _)
                        if self.data.def_type(*d) == DefType::EnumValue)
                    && let Some((tp, off)) = self.field_owner_and_offset(place, tp)
                {
                    return self.field_holder(place, tp, off).into_iter().collect();
                }
                let value = if tags.is_empty() {
                    args[0].unspan()
                } else {
                    through_null_arm(&self.data, &args[0]).unspan()
                };
                let variants = self.variant_holders(place, value, &tags);
                if !variants.is_empty() {
                    return variants;
                }
                parent_tp
                    .and_then(|tp| self.field_site(place, tp))
                    .or_else(|| self.keyed_field_site(place))
                    .and_then(|(tp, off)| self.field_holder(place, tp, off))
                    .into_iter()
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn field_holder(&self, place: &Value, tp: u16, off: u16) -> Option<GroupHolder> {
        self.database.field_index_at(tp, off)?;
        Some(GroupHolder {
            tag: 0,
            value: Value::Null,
            place: place.clone(),
            tp,
            off,
            link: None,
        })
    }

    /// The holders of `read` where `value` is a struct enum's: the variants that keep a field of
    /// this type at this place, less those `tags` — or the arm the read stands in — rule out.
    fn variant_holders(&self, read: &Value, value: &Value, tags: &[i32]) -> Vec<GroupHolder> {
        let Value::Call(_, args) = read else {
            return Vec::new();
        };
        let (Some(Value::Int(off)), Some(Value::Int(content))) = (
            args.get(1).map(Value::unspan),
            args.get(2).map(Value::unspan),
        ) else {
            return Vec::new();
        };
        let (off, content) = (*off as u16, *content as u16);
        let Some(enum_tp) = self.enum_of(value) else {
            return Vec::new();
        };
        let Some(row) = self.database.types.get(enum_tp as usize) else {
            return Vec::new();
        };
        let Parts::Enum(variants) = &row.parts else {
            return Vec::new();
        };
        if row.name.starts_with("__nullable<") {
            return Vec::new();
        }
        let held: Vec<i32> = if tags.is_empty() {
            self.known_tags(value)
        } else {
            tags.to_vec()
        };
        let mut out = Vec::new();
        for (nr, (tp, _)) in variants.iter().enumerate() {
            let tag = i32::try_from(nr).unwrap_or(-1) + 1;
            if (!held.is_empty() && !held.contains(&tag))
                || self.database.field_index_at(*tp, off).is_none()
                || self.database.field_content_at(*tp, off) != Some(content)
            {
                continue;
            }
            out.push(GroupHolder {
                tag,
                value: value.clone(),
                place: read.clone(),
                tp: *tp,
                off,
                link: None,
            });
        }
        out
    }

    /// The schema type of the struct enum the place `value` holds, or of the record it is.
    fn enum_of(&self, value: &Value) -> Option<u16> {
        match value {
            Value::Var(v) => match self.vars.tp(*v).peel_link().base() {
                Type::Enum(e, true, _) => Some(self.data.def(*e).known_type()),
                _ => None,
            },
            _ => self.holder_type(&self.vars, value),
        }
    }

    /// The tags `value` is proven to bear where it stands: a match arm's root capture holds the
    /// variant its pattern fixed, and an `is` test proves its subject.  Empty where nothing is known.
    fn known_tags(&self, value: &Value) -> Vec<i32> {
        if let Value::Var(v) = value
            && let Some(&variant) = self.capture_variant.get(v)
        {
            let e_nr = self.data.def(variant).parent();
            return vec![self.variant_disc(e_nr, true, variant, "")];
        }
        self.variant_proven
            .iter()
            .rev()
            .find(|(p, _)| crate::data::same_read_place(&self.data, p, value))
            .map_or_else(Vec::new, |(_, discs)| discs.clone())
    }

    /// The holders behind the read of a field the variants keep at different places
    /// ([`Self::VARIANT_FIELD`]): one read per place, each under its own tag test.
    fn getter_holders(&self, chain: &Value) -> Vec<GroupHolder> {
        let base_of = |read: &Value| match read {
            Value::Call(_, args) => args.first().map(|a| a.unspan().clone()),
            _ => None,
        };
        match chain.unspan() {
            Value::If(cond, read, rest) => {
                let read = read.unspan();
                let mut out = base_of(read).map_or_else(Vec::new, |base| {
                    self.variant_holders(read, &base, &self.tags_of(cond))
                });
                out.extend(self.getter_holders(rest));
                out
            }
            // (The last place needs no test where every variant has the field; a place no variant
            // fills reads the null record and holds nothing.)
            read => base_of(read)
                .filter(|base| !self.calls_op(base, "OpNullRefSentinel"))
                .map_or_else(Vec::new, |base| self.variant_holders(read, &base, &[])),
        }
    }

    fn calls_op(&self, v: &Value, op: &str) -> bool {
        matches!(v.unspan(), Value::Call(d, _) if self.data.def(*d).name() == op)
    }

    /// The tags the guard around a variant field's receiver admits (`guard_variant_receiver`);
    /// empty for a receiver without one.
    fn tags_tested(&self, recv: &Value) -> Vec<i32> {
        match recv.unspan() {
            Value::If(cond, _, rest) if self.calls_op(rest, "OpNullRefSentinel") => {
                self.tags_of(cond)
            }
            _ => Vec::new(),
        }
    }

    /// `tag == a`, or a chain of them (`if tag == a { true } else { tag == b }`).
    fn tags_of(&self, cond: &Value) -> Vec<i32> {
        match cond.unspan() {
            Value::If(first, _, rest) => {
                let mut out = self.tags_of(first);
                out.extend(self.tags_of(rest));
                out
            }
            Value::Call(d, args)
                if self.data.def(*d).name() == "OpEqInt"
                    && args.len() == 2
                    && self.calls_op(&args[0], "OpConvIntFromEnum") =>
            {
                match args[1].unspan() {
                    Value::Int(tag) => vec![*tag],
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    /// The list a checked read reads where it is present: `x.es` for `x.es!`, `x.es?` and
    /// `x.es ?? []`, and the name itself where one is checked.  `None` for any other value.
    pub(crate) fn checked_read(code: &Value) -> Option<&Value> {
        let (ops, tail) = match code.unspan() {
            Value::Block(bl) if matches!(bl.name, "ncr" | "ncc") => {
                (bl.operators.as_slice(), bl.operators.last()?.unspan())
            }
            tail @ Value::If(..) => (&[][..], tail),
            _ => return None,
        };
        let present = match tail {
            Value::If(test, present, _) => {
                let present = present.unspan();
                let asks = |n: &Value| {
                    matches!(n.unspan(), Value::Call(_, a)
                        if a.len() == 1 && a[0].unspan() == present)
                };
                if !test.any_node(&mut |n| asks(n)) {
                    return None;
                }
                present
            }
            _ => tail,
        };
        let Value::Var(held) = present else {
            return None;
        };
        let read = ops.iter().find_map(|op| match op.unspan() {
            Value::Set(v, read) if v == held => Some(read.unspan()),
            _ => None,
        });
        Some(read.unwrap_or(present))
    }

    /// The field a checked read of a member of a linked group reads, as
    /// `Function::mv_field_origin` keeps it, and the bind of the record held for it — none for a
    /// link, which holds its own.
    pub(crate) fn hold_checked(
        &mut self,
        code: &mut Value,
        tp: &Type,
    ) -> Option<((Value, Type), Option<Value>)> {
        let read = Self::checked_read(code)?.clone();
        if self.first_pass || !self.in_group(&self.group_holders(&read, None)) {
            return None;
        }
        if let Value::Var(link) = read {
            return Some((self.vars.mv_field_origin.get(&link)?.clone(), None));
        }
        let held = self.hold_group_record(code, tp, u16::MAX)?;
        let Value::Set(record, _) = &held else {
            return None;
        };
        let origin = (
            Self::checked_read(code)?.clone(),
            self.vars.tp(*record).clone(),
        );
        Some((origin, Some(held)))
    }

    /// `@FR-Col-Group` — a write to `x.es!`, `x.es?` or `x.es ?? []` owes the group what a write to
    /// `x.es` owes it.  The check is made ahead of the write, in what this answers, and `place` is a
    /// name for the list it found from then on, so the path runs once.  A path with a call in it that
    /// checks nothing is held at its record ([`Self::hold_calling_place`]; `beside` is its).  Empty for
    /// any other.
    pub(crate) fn open_checked(
        &mut self,
        place: &mut Value,
        tp: &Type,
        beside: &[Value],
    ) -> Vec<Value> {
        let Some((origin, held)) = self.hold_checked(place, tp) else {
            return self
                .hold_calling_place(place, tp, beside)
                .into_iter()
                .collect();
        };
        let opened = self.create_unique("opened", tp);
        self.vars.set_type(opened, tp.clone());
        self.vars.set_skip_free(opened);
        self.vars.set_amp_link(opened);
        self.vars.defined(opened);
        self.vars.mv_field_origin.insert(opened, origin);
        let checked = std::mem::replace(place, Value::Var(opened));
        held.into_iter().chain([v_set(opened, checked)]).collect()
    }

    /// `@FR-E-Place` — a write to `place`, a member of a linked group, names the record it lies in
    /// again for every other member.  Where the path to that record calls something (`pick(e, 0).es`,
    /// `e.ds[next(e)].es`), the record is held in a variable first, so the path runs once.  Where
    /// something `beside` it, an index, a key or the value written, may move the record, only what a
    /// `-> &T` call answers is held, under a name of its own: whether that call has an effect, and
    /// whether the record does move, is judged when every body is known (`scopes::acting_links`).
    pub(crate) fn hold_calling_place(
        &mut self,
        place: &mut Value,
        tp: &Type,
        beside: &[Value],
    ) -> Option<Value> {
        if self.first_pass || !self.addressing_has_effects(place) {
            return None;
        }
        let name = if !beside.iter().any(|v| self.may_move_a_record(v)) {
            "held"
        } else if place
            .any_node(&mut |n| matches!(n, Value::Call(d, _) if self.data.def(*d).returned_ref))
        {
            "called"
        } else {
            return None;
        };
        self.hold_record_as(place, tp, u16::MAX, name)
    }

    /// `@FR-Col-Group`, `@FR-E-Place` — a write to a member of a linked group beside something that may move
    /// the record its list lies in: `grouped` reaches every member, `alone` this one.  Which of them holds
    /// is asked once every body is parsed (`scopes::acting_links::choose_group_writes`), so the node keeps
    /// both, the place, and what stands `beside` it.
    pub(crate) fn grouped_or_alone(
        &mut self,
        place: &Value,
        beside: &[Value],
        grouped: Value,
        alone: impl FnOnce(&mut Self) -> Value,
        tp: &Type,
    ) -> Value {
        // Behind a `-> &T` call the record is found again, or the write is refused
        // (`scopes::acting_links`).
        let linked = place
            .any_node(&mut |n| matches!(n, Value::Call(d, _) if self.data.def(*d).returned_ref));
        if linked || !self.moved_behind_a_longer_path(place, beside) {
            return grouped;
        }
        let mut forms = vec![grouped, alone(self), place.clone()];
        forms.extend_from_slice(beside);
        crate::data::v_block(forms, tp.clone(), crate::scopes::GROUP_WRITE)
    }

    /// [`Self::grouped_or_alone`] of a write to `to`, an element of a list, given `val`.
    pub(crate) fn elem_grouped_or_alone(
        &mut self,
        to: &Value,
        val: &Value,
        grouped: Vec<Value>,
        alone: impl FnOnce(&mut Self) -> Value,
    ) -> Value {
        let grouped = Value::Insert(grouped);
        let Value::Call(_, args) = to.unspan() else {
            return grouped;
        };
        let Some((list, index)) = args.split_first() else {
            return grouped;
        };
        let beside = [index, std::slice::from_ref(val)].concat();
        let mut write = self.grouped_or_alone(list, &beside, grouped, alone, &Type::Void);
        if let Value::Block(b) = &mut write
            && b.name == crate::scopes::GROUP_WRITE
        {
            b.name = crate::scopes::GROUP_ELEM_WRITE;
        }
        write
    }

    /// Is the list at `place` reached by more than fields and elements of a variable (a `!`, a `?? d`, a
    /// call, a record found by its key), beside something that may move the record it lies in?  Whether
    /// it does is known once every body is parsed.
    fn moved_behind_a_longer_path(&self, place: &Value, beside: &[Value]) -> bool {
        !self.first_pass
            && !self.plainly_reached(place)
            && beside.iter().any(|v| self.may_move_a_record(v))
    }

    fn plainly_reached(&self, v: &Value) -> bool {
        match through_null_arm(&self.data, v).unspan() {
            Value::Var(_) => true,
            Value::Call(d, args) => {
                matches!(
                    self.data.def(*d).name(),
                    "OpGetField"
                        | "OpVectorRef"
                        | "OpVectorRefNullable"
                        | "OpGetVector"
                        | "OpGetVectorNullable"
                ) && args.first().is_some_and(|base| self.plainly_reached(base))
            }
            _ => false,
        }
    }

    /// Does `v` add to or take from a list of the program, or call something that is handed more than a
    /// scalar or a text to write, so that a record held over it may have moved?
    fn may_move_a_record(&self, v: &Value) -> bool {
        v.any_node(&mut |n| match n {
            Value::CallRef(..) | Value::Yield(_) | Value::Parallel(_) => true,
            Value::Call(d, args) => {
                let def = self.data.def(*d);
                if def.name().starts_with("Op") {
                    return crate::scopes::moves_the_room(def.name())
                        && args
                            .first()
                            .and_then(|to| crate::pure_reuse::root(to, &self.data))
                            .is_some_and(|to| !self.vars.is_compiler_generated(to));
                }
                def.attributes().iter().any(|a| {
                    // (A hidden one is the buffer the call answers in, and a `const` one is not
                    // written.)
                    !a.hidden
                        && !a.value_const
                        && !matches!(
                            a.typedef.base(),
                            Type::Integer(_)
                                | Type::Boolean
                                | Type::Float
                                | Type::Single
                                | Type::Character
                                | Type::Text(_)
                                | Type::Enum(_, false, _)
                        )
                })
            }
            _ => false,
        })
    }

    /// What a write to an opened list owes the group (`owed`), made only where the list it found is
    /// the group's: one a default gave in its place shares its records with nothing.
    pub(crate) fn owed_where_present(&mut self, place: &Value, owed: Vec<Value>) -> Vec<Value> {
        let read = match place {
            Value::Var(v) if self.vars.name(*v).starts_with("_opened") => self
                .vars
                .mv_field_origin
                .get(v)
                .map(|(read, _)| read.clone()),
            _ => None,
        };
        let (Some(read), false) = (read, owed.is_empty()) else {
            return owed;
        };
        let absent = self.cl("OpVectorIsNull", &[read]);
        vec![v_if(absent, Value::Null, Value::Insert(owed))]
    }

    /// `@FR-Col-Group` — `sort` and `sort_by` move what the records hold from one to another, so a
    /// key stands in another record after the call: the other members are filled again from the list.
    pub(crate) fn refile_after_sort(&mut self, call: &mut Value, tp: &Type) {
        if self.first_pass {
            return;
        }
        let mut sort = call.clone();
        let Value::Call(d, args) = sort.unspan_mut() else {
            return;
        };
        if !super::walk_position::is_stdlib_sort_fn(&self.data, *d) || args.is_empty() {
            return;
        }
        let (list, beside) = args.split_at_mut(1);
        let mut ops = self.open_checked(&mut list[0], tp, beside);
        let holders = self.group_holders(&args[0], None);
        let resets = self.group_sibling_resets(&holders);
        if resets.is_empty() {
            return;
        }
        ops.push(sort);
        ops.extend(resets);
        ops.extend(self.group_sibling_fills(&holders));
        *call = Value::Insert(ops);
    }

    /// Is the collection a member of a group in any record it may be read from?
    pub(crate) fn in_group(&self, holders: &[GroupHolder]) -> bool {
        holders
            .iter()
            .any(|h| self.database.keyed_group_members(h.tp, h.off).len() >= 2)
    }

    /// Hold the record that `code`, a read of a member of a linked group, takes its field from:
    /// `code` reads the field through a variable from then on, and the answer binds that variable.
    /// A write through a `&` link or in a walk owes the other members, and what the path named may
    /// be another record by then: an index has moved, or the link was bound again.  `tp` is the
    /// type of the read, whose dependencies are the record's too.  `link` is the
    /// link the read is bound to, whose variable moves with it (`u16::MAX` for a walk's source).
    /// `None` where nothing is to be held.
    pub(crate) fn hold_group_record(
        &mut self,
        code: &mut Value,
        tp: &Type,
        link: u16,
    ) -> Option<Value> {
        self.hold_record_as(code, tp, link, "held")
    }

    /// [`Self::hold_group_record`], with the variable of a walk's source or a write named `name`.
    fn hold_record_as(
        &mut self,
        code: &mut Value,
        tp: &Type,
        link: u16,
        name: &str,
    ) -> Option<Value> {
        let holders = self.group_holders(Self::checked_read(code).unwrap_or(code), None);
        if !self.in_group(&holders) {
            return None;
        }
        let first = &holders[0];
        let (record, record_tp) = if first.value == Value::Null {
            (first.base().unspan().clone(), first.tp)
        } else {
            let tp = self.enum_of(&first.value)?;
            (first.value.clone(), tp)
        };
        let source = record.clone();
        let def = (0..self.data.definitions()).find(|&d| {
            self.data.def(d).known_type() == record_tp
                && matches!(
                    self.data.def_type(d),
                    DefType::Struct | DefType::EnumValue | DefType::Enum
                )
        })?;
        let deps = Deps::frame(tp.depend());
        let view = if self.data.def_type(def) == DefType::Enum {
            Type::Enum(def, true, deps)
        } else {
            Type::Reference(def, deps)
        };
        // Bound as the place it is, never as a value: `held = r` would copy the record.
        let projection = matches!(&record, Value::Call(d, _)
            if crate::use_analysis::is_projection_op(&self.data, *d));
        let record = if projection {
            record
        } else {
            let at = [record, Value::Int(0), Value::Int(i32::from(record_tp))];
            self.cl("OpGetField", &at)
        };
        let view = self.viewing_its_holder(&record, view);
        let known = (link != u16::MAX)
            .then(|| self.held_records.get(&(self.context, link)).copied())
            .flatten()
            .filter(|&h| self.vars.tp(h).is_equal(&view));
        let held = known.unwrap_or_else(|| {
            // Named after its link: it fills the slot of a closure that captures the link, and a
            // slot is matched to its local by name (`Function::holds_record_of`).
            let name = if link == u16::MAX {
                name.to_string()
            } else {
                format!("held_{}", self.vars.name(link))
            };
            let held = self.create_unique(&name, &view);
            self.vars.set_type(held, view.clone());
            self.vars.set_skip_free(held);
            self.vars.set_amp_link(held);
            if link != u16::MAX {
                self.held_records.insert((self.context, link), held);
            }
            held
        });
        self.vars.defined(held);
        code.map_nodes(&mut |n| {
            if n.unspan() == &source {
                *n = Value::Var(held);
            }
        });
        if link != u16::MAX {
            self.vars.mv_field_origin.insert(link, (code.clone(), view));
        }
        Some(v_set(held, record))
    }

    /// Has a literal of `td_nr` that gave records to the fields `given` filed any in the group of
    /// its field `field`?
    pub(crate) fn group_given(
        &mut self,
        td_nr: u32,
        field: &str,
        given: &std::collections::HashSet<String>,
    ) -> bool {
        if self.first_pass || given.is_empty() {
            return false;
        }
        let off = self.field_position(td_nr, field);
        let members = self
            .database
            .keyed_group_members(self.data.def(td_nr).known_type(), off);
        let before: Vec<u16> = given
            .iter()
            .map(|other| self.field_position(td_nr, other))
            .collect();
        members
            .iter()
            .any(|(o, _, _)| *o != off && before.contains(o))
    }

    /// Does a literal that gives records to the members at `handed` fill this group through more
    /// than one of them?
    pub(crate) fn group_filled_twice(
        &self,
        holders: &[GroupHolder],
        handed: &std::collections::HashSet<u16>,
    ) -> bool {
        holders.iter().any(|h| {
            self.database
                .keyed_group_members(h.tp, h.off)
                .iter()
                .filter(|(off, _, _)| handed.contains(off))
                .count()
                > 1
        })
    }

    /// Does `op` fill the list `to` past its group's other members?  `OpAppendVector` moves records
    /// in bulk, an optional list takes its value with `OpReplaceVector`, `[x; n]` repeats `x` with
    /// `OpAppendCopy`, and a `[for …]` makes each
    /// element in the list and files it in no other member.
    pub(crate) fn writes_in_bulk(&self, op: &Value, to: &Value) -> bool {
        let append = self.data.def_nr("OpAppendVector");
        let replace = self.data.def_nr("OpReplaceVector");
        let repeat = self.data.def_nr("OpAppendCopy");
        let record = self.data.def_nr("OpNewRecord");
        match op.unspan() {
            Value::Call(d, args) => {
                (*d == append || *d == replace || *d == repeat)
                    && args.len() == 3
                    && *args[0].unspan() == *to.unspan()
            }
            Value::Loop(_) => op.any_node(&mut |n| {
                matches!(n.unspan(), Value::Call(d, args)
                    if *d == record && *args[0].unspan() == *to.unspan()
                        && matches!(args[2].unspan(), Value::Int(65535)))
            }),
            _ => false,
        }
    }

    /// Does one of `ops` make a record in a member of the group?  `OpFinishRecord` files it in
    /// every keyed member at once, so a re-index that follows owes them a reset first, or files
    /// the record twice (`@FR-Col-Group`).  `LOFT_NO_GROUP_RESET_AFTER_FILING=1` answers no.
    pub(crate) fn files_in_group(&self, ops: &[Value], holders: &[GroupHolder]) -> bool {
        if crate::env_once!(std::env::var_os("LOFT_NO_GROUP_RESET_AFTER_FILING").is_some()) {
            return false;
        }
        let finish = self.data.def_nr("OpFinishRecord");
        holders.iter().any(|h| {
            let Value::Call(_, place) = h.place.unspan() else {
                return false;
            };
            let members: Vec<i32> = self
                .database
                .keyed_group_members(h.tp, h.off)
                .iter()
                .filter_map(|(off, _, _)| self.database.field_index_at(h.tp, *off))
                .map(i32::from)
                .collect();
            ops.iter().any(|op| {
                op.any_node(&mut |n| {
                    matches!(n.unspan(), Value::Call(d, args)
                        if *d == finish && args.len() == 4
                            && *args[0].unspan() == *place[0].unspan()
                            && matches!(args[3].unspan(), Value::Int(f) if members.contains(f)))
                })
            })
        })
    }

    /// What `build` makes for each record type the collection may be read from.  The types whose
    /// field has the same group beside it take one form; where they differ, the value's tag picks
    /// it.  Empty where every form is.
    fn by_holder(
        &mut self,
        holders: &[GroupHolder],
        mut build: impl FnMut(&mut Self, &GroupHolder) -> Vec<Value>,
    ) -> Vec<Value> {
        type Form<'a> = ((u16, Vec<(u16, u16, bool)>), Vec<&'a GroupHolder>);
        let mut forms: Vec<Form> = Vec::new();
        for h in holders {
            let form = (h.off, self.database.keyed_group_members(h.tp, h.off));
            match forms.iter_mut().find(|(f, _)| *f == form) {
                Some((_, of)) => of.push(h),
                None => forms.push((form, vec![h])),
            }
        }
        if let [(_, of)] = forms.as_slice() {
            return build(self, of[0]);
        }
        let mut chain = Value::Null;
        for (_, of) in forms.iter().rev() {
            let mut cond = Value::Null;
            for h in of {
                let tag = self.elem_tag_int(h.value.clone());
                let test = self.cl("OpEqInt", &[tag, Value::Int(h.tag)]);
                cond = if cond == Value::Null {
                    test
                } else {
                    v_if(cond, Value::Boolean(true), test)
                };
            }
            let ops = build(self, of[0]);
            if !ops.is_empty() {
                chain = v_if(cond, Value::Insert(ops), chain);
            }
        }
        if chain == Value::Null {
            Vec::new()
        } else {
            vec![chain]
        }
    }

    /// `rec` leaves every other member of the group — one `OpHashRemove` with the
    /// [`crate::database::CLEAR_KEYED_VIEW`] bit per sibling, which unlinks and never frees,
    /// because the member the operation is spelled through (or the write that follows) owns what
    /// happens to the record.
    ///
    /// The one home for that loop: every removal spelling and every element-level write through the
    /// vector member emits it — `coll[key] = null`, `e#remove`, `v.remove(i)`, `v[i] = e` and
    /// `v[i] = null`.  Each unlink reads the record's KEY out of the record, so the caller runs
    /// these before anything changes or frees it.
    pub(crate) fn group_sibling_unlinks(
        &mut self,
        holders: &[GroupHolder],
        rec: &Value,
    ) -> Vec<Value> {
        self.each_sibling(holders, |this, _, field, tp| {
            let view = i32::from(tp | crate::database::CLEAR_KEYED_VIEW);
            this.cl("OpHashRemove", &[field, rec.clone(), Value::Int(view)])
        })
    }

    /// Every other member of the group forgets its records: they accompany freeing the records
    /// reached through this member, and a re-index from it.  The other members include the PRIMARY
    /// when this is a second vector — it lists the same records, so its slot list goes and this one
    /// holds them.
    pub(crate) fn group_sibling_resets(&mut self, holders: &[GroupHolder]) -> Vec<Value> {
        self.each_sibling(holders, |this, _, field, tp| {
            let view = i32::from(tp | crate::database::CLEAR_KEYED_VIEW);
            this.cl("OpClearKeyed", &[field, Value::Int(view)])
        })
    }

    /// The re-index that must FOLLOW a whole-vector write: one `OpIndexGroup` per other member.
    /// The struct and this member's field let the op settle a
    /// repeated key across every keyed member.
    pub(crate) fn group_sibling_fills(&mut self, holders: &[GroupHolder]) -> Vec<Value> {
        self.by_holder(holders, |this, h| {
            let fld = this
                .database
                .field_index_at(h.tp, h.off)
                .unwrap_or(u16::MAX);
            let mut ops = Vec::new();
            for (off, tp, _) in this.database.keyed_group_members(h.tp, h.off) {
                if off == h.off {
                    continue;
                }
                let field = Self::field_at(&h.place, off, tp);
                ops.push(this.cl(
                    "OpIndexGroup",
                    &[
                        h.place.clone(),
                        field,
                        Value::Int(i32::from(tp)),
                        Value::Int(i32::from(h.tp)),
                        Value::Int(i32::from(fld)),
                    ],
                ));
            }
            ops
        })
    }

    fn each_sibling(
        &mut self,
        holders: &[GroupHolder],
        op: impl Fn(&mut Self, &GroupHolder, Value, u16) -> Value,
    ) -> Vec<Value> {
        self.by_holder(holders, |this, h| {
            let mut ops = Vec::new();
            for (off, tp, _) in this.database.keyed_group_members(h.tp, h.off) {
                if off != h.off || h.link.is_some() {
                    ops.push(op(this, h, Self::field_at(&h.place, off, tp), tp));
                }
            }
            ops
        })
    }

    /// The record `rec`, written in this member, handed to every other member under the key it now
    /// carries (`OpLinkRecord`).
    pub(crate) fn group_relink(&mut self, holders: &[GroupHolder], rec: &Value) -> Vec<Value> {
        self.by_holder(holders, |this, h| {
            if this.database.keyed_group_members(h.tp, h.off).len() < 2 {
                return Vec::new();
            }
            vec![this.on_field("OpLinkRecord", h, &[h.base(), rec.clone()], 0)]
        })
    }

    /// `op(args…, record type, field)` for the holder's field; `flag` goes with the record type.
    pub(super) fn on_field(
        &mut self,
        op: &str,
        h: &GroupHolder,
        args: &[Value],
        flag: u16,
    ) -> Value {
        let fld = self.database.field_index_at(h.tp, h.off).unwrap_or(0);
        let mut args = args.to_vec();
        args.push(Value::Int(i32::from(h.tp | flag)));
        args.push(Value::Int(i32::from(fld)));
        self.cl(op, &args)
    }

    /// The new record `rec` filed in the collection field `place` and in every other member of its
    /// group.  `own` is the `OpFinishRecord` made for the record type the append names; it stands
    /// unless the groups of the variants the value may hold differ.
    pub(crate) fn finish_field_record(
        &mut self,
        place: &Value,
        parent_tp: &Type,
        rec: &Value,
        own: Value,
    ) -> Value {
        let holders = self.group_holders(place, Some(parent_tp));
        self.own_or_chosen(own, &holders, |this, h| {
            this.on_field("OpFinishRecord", h, &[h.base(), rec.clone()], 0)
        })
    }

    fn own_or_chosen(
        &mut self,
        own: Value,
        holders: &[GroupHolder],
        op: impl Fn(&mut Self, &GroupHolder) -> Value,
    ) -> Value {
        if holders.len() < 2 {
            return own;
        }
        match self.by_holder(holders, |this, h| vec![op(this, h)]).pop() {
            Some(chosen @ Value::If(..)) => chosen,
            _ => own,
        }
    }

    /// `OpFillKeyed` of the records of `src` into the keyed collection `to`, each filed as
    /// [`Self::finish_field_record`] files one.  `flag` tells the op what its source is.
    ///
    /// The bulk fill places each record through `Stores::record_finish`, the same chokepoint the
    /// element-wise `+= [r]` spelling reaches, and that walk maintains a linked collection group only
    /// when it is given the field the write is spelled through — a field NUMBER, which a field ref (an
    /// `OpGetField` naming a byte offset) does not carry.  A place that is no record's field is a
    /// lone collection: it is its own parent, and there are no siblings to maintain.
    pub(crate) fn fill_keyed_op(
        &mut self,
        to: &Value,
        parent_tp: &Type,
        kt: u16,
        tp_val: i32,
        src: &Value,
        flag: u16,
    ) -> Value {
        let holders = if matches!(to.unspan(), Value::Call(..)) {
            self.group_holders(to, Some(parent_tp))
        } else {
            Vec::new()
        };
        let own = match holders.first() {
            Some(h) => self.on_field(
                "OpFillKeyed",
                h,
                &[h.base(), src.clone(), Value::Int(tp_val)],
                flag,
            ),
            None => self.cl(
                "OpFillKeyed",
                &[
                    to.clone(),
                    src.clone(),
                    Value::Int(tp_val),
                    Value::Int(i32::from(kt | flag)),
                    Value::Int(i32::from(u16::MAX)),
                ],
            ),
        };
        self.own_or_chosen(own, &holders, |this, h| {
            this.on_field(
                "OpFillKeyed",
                h,
                &[h.base(), src.clone(), Value::Int(tp_val)],
                flag,
            )
        })
    }

    /// Empty the collection the holders name: in a group, every VIEW's spine (its hash table,
    /// `Ordered` slot list, or b-tree root), then the member that owns the records, whose free is the
    /// only one that may happen.  Views first, so no step reads a spine naming records an earlier step
    /// already freed.  Outside a group, the collection alone.
    pub(crate) fn group_clear(&mut self, holders: &[GroupHolder]) -> Vec<Value> {
        self.by_holder(holders, |this, h| {
            let members = this.database.keyed_group_members(h.tp, h.off);
            if members.is_empty() {
                let tp = this
                    .database
                    .field_content_at(h.tp, h.off)
                    .unwrap_or(u16::MAX);
                return this.clear_owner(&h.place, tp);
            }
            let mut ops = Vec::new();
            for (off, tp, _) in members.iter().filter(|(_, _, view)| *view) {
                let view = i32::from(tp | crate::database::CLEAR_KEYED_VIEW);
                let field = Self::field_at(&h.place, *off, *tp);
                ops.push(this.cl("OpClearKeyed", &[field, Value::Int(view)]));
            }
            if let Some((off, tp, _)) = members.iter().find(|(_, _, view)| !view) {
                ops.extend(this.clear_owner(&Self::field_at(&h.place, *off, *tp), *tp));
            }
            ops
        })
    }

    /// The clear of the member that OWNS the records, by the op its kind needs: a plain `vector`
    /// takes `OpClearVector`, one of linked records releases them first (`@FR-H-Removed`), every keyed
    /// kind takes `OpClearKeyed` (loft#898).
    fn clear_owner(&mut self, field: &Value, tp: u16) -> Vec<Value> {
        match self
            .database
            .types
            .get(tp as usize)
            .map(|t| t.parts.clone())
        {
            Some(Parts::Array(elem)) => vec![
                self.keep_none(field, elem),
                self.cl("OpClearVector", std::slice::from_ref(field)),
            ],
            Some(Parts::Vector(_)) => vec![self.cl("OpClearVector", std::slice::from_ref(field))],
            _ => vec![self.cl("OpClearKeyed", &[field.clone(), Value::Int(i32::from(tp))])],
        }
    }
}
