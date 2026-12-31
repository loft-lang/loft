// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-B-Ref-Alias`, `@FR-Col-Group` — which list a `&` link names where it is used.  A link may be
//! bound again, in a branch or a loop, and a write through it owes the other members of the group
//! the list is in: that group is known where every bind that reaches the write names a list of one
//! struct, and the write is refused where they differ.
//!
//! `@FR-L-CapRef` — a closure that captures such a link captures the record its path named
//! (`Parser::hold_group_record`).  The slot of the link holds that record, and the lambda reads the
//! list as the record's field, so a write in it reaches the other members as one in the frame does.

use super::{DefType, Parser, Type, Value};
use crate::diagnostics::diagnostic_format;
use crate::lexer::Position;
use crate::variables::{Function, VarName};
use std::collections::HashMap;

/// One bind of a `&` link to a collection.
#[derive(Clone, PartialEq)]
pub(crate) struct LinkBind {
    /// The field it named, read from the record held for it, and that record's type; `None` for a
    /// list that is no struct's field.
    origin: Option<(Value, Type)>,
    held: Option<u16>,
    /// The list is `origin`, or another list of the same record.
    several: bool,
}

/// The binds that reach a point of the body, by function and link.
pub(crate) type LinkBinds = HashMap<(u32, u16), Vec<LinkBind>>;

/// How the list a link names is read from the record held for it.
#[derive(Clone)]
pub(crate) struct LinkRead {
    held: u16,
    read: Value,
    /// The type of the record.
    record: Type,
    /// The list may be another of the record: the link itself is in the slot beside.
    several: bool,
}

/// What a lambda knows of a link it captured.
#[derive(Clone)]
pub(crate) enum CapturedLink {
    /// Its slot holds the record.
    Record(LinkRead),
    /// Its slot holds the link: the binds that reach the lambda differ.
    Link {
        owner: (u32, u16),
        binds: Vec<LinkBind>,
    },
}

/// A write through a link, kept until the body ends: a bind further down in the same loop reaches
/// it as well.
#[derive(Clone)]
pub(crate) struct LinkWrite {
    link: (u32, u16),
    name: String,
    at: Position,
    path: Vec<u32>,
    binds: Vec<LinkBind>,
    reported: bool,
}

impl LinkBind {
    /// Do two binds name a list of one struct?  Its lists of one element type are one group.
    fn same_struct(&self, other: &Self) -> bool {
        let (Some((_, a)), Some((_, b))) = (&self.origin, &other.origin) else {
            return self == other;
        };
        match (a.base(), b.base()) {
            (a @ Type::Reference(..), b @ Type::Reference(..)) => a.is_equal(b),
            _ => self == other,
        }
    }
}

/// Do `binds` name more than one list, all of one struct?
fn names_several(binds: &[LinkBind]) -> bool {
    let off = |b: &LinkBind| match b.origin.as_ref().map(|(r, _)| r.unspan()) {
        Some(Value::Call(_, a)) => a.get(1).cloned(),
        _ => None,
    };
    binds.iter().all(|b| b.same_struct(&binds[0]))
        && binds.iter().any(|b| b.several || off(b) != off(&binds[0]))
}

impl Parser {
    /// The `&` bind of the collection link `link` was read: from here on it names this list alone.
    pub(crate) fn note_link_bind(&mut self, link: u16) {
        let key = (self.context, link);
        let first = self
            .bound_in_block
            .get(&(self.first_pass, self.context, link))
            .copied();
        let moved = first.is_some_and(|(_, l)| l != self.vars.current_loop_ord());
        if self.first_pass {
            let name = (self.context, self.vars.name(link).to_string());
            let origin = self.vars.mv_field_origin.get(&link);
            let of = origin.map_or(u32::MAX, |(_, tp)| self.data.type_def_nr(tp));
            if self.link_structs.contains_key(&name) {
                self.links_bound_again.insert(name.clone());
            }
            let before = *self.link_structs.entry(name.clone()).or_insert(of);
            if moved && (of == u32::MAX || of != before) {
                self.links_moved_in_loop.insert(name);
            }
            return;
        }
        let held = self.held_records.get(&key).copied();
        let bind = LinkBind {
            origin: self.vars.mv_field_origin.get(&link).cloned(),
            held,
            several: false,
        };
        if moved {
            self.refuse_writes_before(key, first.and_then(|(b, _)| b), &bind);
        }
        self.link_binds.insert(key, vec![bind]);
    }

    /// A bind of `link` in a loop reaches the writes further up in that loop too.  `outer` is the
    /// block the link was bound in first.
    fn refuse_writes_before(&mut self, link: (u32, u16), outer: Option<u32>, bind: &LinkBind) {
        let depth = outer
            .and_then(|b| self.block_path.iter().position(|&p| p == b))
            .map_or(0, |i| i + 1);
        let here = self.block_path.clone();
        for write in self.link_writes.get_mut() {
            let shared = here
                .iter()
                .zip(&write.path)
                .take_while(|(a, b)| a == b)
                .count();
            if write.link == link && shared > depth && !write.binds.contains(bind) {
                write.binds.push(bind.clone());
            }
        }
    }

    /// The binds behind the links after a block: those that reached it, and what it left.
    pub(super) fn join_link_binds(&mut self, before: LinkBinds, after: Option<LinkBinds>) {
        let mut joined = before;
        for (link, binds) in after.into_iter().flatten() {
            let known = joined.entry(link).or_default();
            for bind in binds {
                if !known.contains(&bind) {
                    known.push(bind);
                }
            }
        }
        self.set_link_binds(joined);
    }

    /// `binds` reach what is parsed next.
    pub(super) fn set_link_binds(&mut self, binds: LinkBinds) {
        for ((context, link), all) in &binds {
            if *context != self.context {
                continue;
            }
            match all.last().and_then(|b| b.origin.clone()) {
                Some(origin) => self.vars.mv_field_origin.insert(*link, origin),
                None => self.vars.mv_field_origin.remove(link),
            };
        }
        self.link_binds = binds;
    }

    /// Does the block `code` always leave the function?  Then its binds reach nothing after it.
    pub(super) fn leaves_function(&self, code: &Value) -> bool {
        matches!(code.unspan(), Value::Block(bl)
            if bl.operators.iter().any(|o| matches!(o.unspan(), Value::Return(_))))
            || super::control::ends_in_halt(&self.data, code)
    }

    /// May `link` name another list of its record here than the one it was bound to first?
    pub(super) fn link_names_several(&self, link: u16) -> bool {
        self.link_binds
            .get(&(self.context, link))
            .is_some_and(|binds| names_several(binds))
    }

    /// The slot of this lambda that holds the captured link `name` itself.
    fn captured_link_slot(&self, name: &str) -> Option<usize> {
        let rec = self.data.def(self.context).closure_record();
        let slot = self.capture_attr(
            self.context,
            rec,
            &format!("{name}{}", super::closures::LINK_SLOT),
        );
        (slot != usize::MAX).then_some(slot)
    }

    /// The groups a write to `place` owes, read from the slot at `off` that holds a captured link
    /// beside its record.
    pub(super) fn captured_several(&self, place: &Value) -> Vec<super::group_holders::GroupHolder> {
        let Some((read, record)) = self.captured_several_read(place) else {
            return Vec::new();
        };
        let mut holders = self.group_holders(&read, Some(&record));
        for h in &mut holders {
            h.link = Some(place.clone());
        }
        holders
    }

    /// The place `place` reads from the slot of a captured link that may name one of several lists: one of
    /// those lists as a field of the record in the slot beside it, and the record's type.
    pub(super) fn captured_several_read(&self, place: &Value) -> Option<(Value, Type)> {
        let Value::Call(d, args) = place.unspan() else {
            return None;
        };
        if self.data.def(*d).name() != "OpGetDbRef"
            || !matches!(args.first().map(Value::unspan), Some(Value::Var(c)) if *c == self.closure_param)
        {
            return None;
        }
        let Some(Value::Int(off)) = args.get(1).map(Value::unspan) else {
            return None;
        };
        let (name, _) = self.captured_slot(*off)?;
        let name = name.strip_suffix(super::closures::LINK_SLOT)?;
        let Some(CapturedLink::Record(link)) = self.capture_links.get(name) else {
            return None;
        };
        let rec = self.data.def(self.context).closure_record();
        let slot = self.capture_attr(self.context, rec, name);
        let at = self.database.position(
            self.data.def(rec).known_type(),
            &self.data.attr_name(rec, slot),
        );
        let mut record = place.unspan().clone();
        if let Value::Call(_, args) = &mut record {
            args[1] = Value::Int(i32::from(at));
        }
        Some((Self::read_from(link, &record), link.record.clone()))
    }

    /// The slots of the links this function binds more than once, in every lambda that captures one.
    pub(super) fn add_captured_link_slots(&mut self, parent: u32) {
        if !self.first_pass {
            return;
        }
        let mut names: Vec<String> = self
            .links_bound_again
            .iter()
            .filter(|(c, _)| *c == parent)
            .map(|(_, n)| n.clone())
            .collect();
        names.sort();
        let mut todo = self.fn_lambdas.get(&parent).cloned().unwrap_or_default();
        let mut seen: Vec<u32> = Vec::new();
        while let Some(lam) = todo.pop() {
            if seen.contains(&lam) {
                continue;
            }
            seen.push(lam);
            todo.extend(self.fn_lambdas.get(&lam).cloned().unwrap_or_default());
            let rec = self.data.def(lam).closure_record();
            if rec == u32::MAX {
                continue;
            }
            for name in &names {
                let a = self.data.attr(rec, name);
                let slot = format!("{name}{}", super::closures::LINK_SLOT);
                if a == usize::MAX || self.data.attr(rec, &slot) != usize::MAX {
                    continue;
                }
                let tp = self.data.attr_type(rec, a);
                let o = self.data.add_attribute(&mut self.lexer, rec, &slot, tp);
                self.data.definitions[rec as usize].attributes[o].hidden = true;
            }
        }
    }

    /// Parameter `link` of a version is handed a list of the record in parameter `record`: `field`, or
    /// another of its lists of one element type.
    pub(super) fn link_parameter(&mut self, link: &str, record: &str, field: &str) {
        let (v, held) = (
            self.vars.var(VarName::written(link)),
            self.vars.var(VarName::written(record)),
        );
        let tp = self.vars.tp(held).clone();
        let Type::Reference(def, _) = tp.base() else {
            return;
        };
        if self.first_pass {
            let name = (self.context, link.to_string());
            self.link_structs.insert(name.clone(), *def);
            self.links_bound_again.insert(name);
            return;
        }
        let nr = self.data.attr(*def, field);
        let read = self.get_field(*def, nr, Value::Var(held));
        self.vars.mv_field_origin.insert(v, (read, tp));
        let key = (self.context, v);
        self.held_records.insert(key, held);
        let bind = LinkBind {
            origin: self.vars.mv_field_origin.get(&v).cloned(),
            held: Some(held),
            several: true,
        };
        self.link_binds.insert(key, vec![bind]);
    }

    /// A write to a member of the group behind the link `link`.
    pub(super) fn note_link_write(&self, link: u16) {
        let key = (self.context, link);
        if let Some(binds) = self.link_binds.get(&key) {
            self.push_link_write(key, self.vars.shown_name(link).to_string(), binds);
        }
    }

    /// The same for a link this lambda captured whose slot at `off` holds the link itself.
    pub(super) fn note_captured_link_write(&self, off: i32) {
        if let Some((name, CapturedLink::Link { owner, binds })) = self
            .captured_slot(off)
            .and_then(|(name, _)| self.capture_links.get_key_value(&name))
        {
            self.push_link_write(*owner, name.clone(), binds);
        }
    }

    fn push_link_write(&self, link: (u32, u16), name: String, binds: &[LinkBind]) {
        self.link_writes.borrow_mut().push(LinkWrite {
            link,
            name,
            at: *self.lexer.pos(),
            path: self.block_path.clone(),
            binds: binds.to_vec(),
            reported: false,
        });
    }

    /// The argument `code` of a `&` collection parameter: a link to a member of a group is handed
    /// over as the member it names here, read from the record held for it, so that the callee's
    /// writes reach the group (`parser/group_versions.rs`).  It is a write through the link, and is
    /// refused where one would be.
    pub(super) fn hand_over_link(&mut self, code: &mut Value) {
        if self.first_pass {
            return;
        }
        if let Some(off) = self.captured_member(code) {
            if let Some((read, record)) = self.captured_several_read(code)
                && let Type::Reference(def, _) = record.base()
                && let Value::Call(_, args) = read.unspan()
                && let [slot, Value::Int(at), ..] = args.as_slice()
            {
                let tp = self.data.def(*def).known_type();
                if let Some(field) = self.database.field_index_at(tp, *at as u16) {
                    let field = self
                        .database
                        .name_of_field(tp, field)
                        .unwrap_or_default()
                        .to_string();
                    self.captured_handed
                        .insert((self.context, off), (slot.clone(), *def, field));
                }
                return;
            }
            if let Some(record) = self.captured_record_type(off) {
                self.captured_records.insert((self.context, off), record);
            }
            return;
        }
        let Value::Var(v) = code.unspan() else {
            return;
        };
        let v = *v;
        self.note_link_write(v);
        self.end_proofs_of(v);
        let Some(binds) = self.link_binds.get(&(self.context, v)) else {
            return;
        };
        // Where the binds name lists of two structs the write above is refused.
        if !binds.iter().any(|b| self.owes_a_group(b))
            || !binds.iter().all(|b| b.same_struct(&binds[0]))
        {
            return;
        }
        if self.link_names_several(v)
            && let Some(held) = binds[0].held
            && binds.iter().all(|b| b.held == Some(held))
            && let Type::Reference(def, _) = self.vars.tp(held).base()
            && let Some(Value::Int(off)) =
                binds[0]
                    .origin
                    .as_ref()
                    .and_then(|(r, _)| match r.unspan() {
                        Value::Call(_, a) => a.get(1).map(Value::unspan),
                        _ => None,
                    })
        {
            let (def, tp) = (*def, self.data.def(*def).known_type());
            if let Some(field) = self.database.field_index_at(tp, *off as u16) {
                let field = self
                    .database
                    .name_of_field(tp, field)
                    .unwrap_or_default()
                    .to_string();
                self.several_handed
                    .insert((self.context, v), (held, def, field));
                return;
            }
        }
        let member = |b: &LinkBind| {
            let Value::Call(d, args) = b.origin.as_ref()?.0.unspan() else {
                return None;
            };
            let mut args = args.clone();
            *args.first_mut()? = Value::Var(b.held?);
            Some(Value::Call(*d, args))
        };
        let read =
            member(&binds[0]).filter(|r| binds.iter().all(|b| member(b).as_ref() == Some(r)));
        if let Some(read) = read {
            self.link_handed_over = true;
            *code = read;
        } else if binds.len() == 1 {
            if let Some((read, _)) = &binds[0].origin {
                self.link_handed_over = true;
                *code = read.clone();
            }
        } else {
            let of = self.list_named(&binds[0]);
            let name = self.vars.shown_name(v).to_string();
            diagnostic!(
                self.lexer,
                super::Level::Error,
                "cannot hand `{name}` over here: it links {of} or a list of another record, and \
                 what is written enters the other lists as well. Make the call in the block that binds \
                 `{name}`, or give each list a link of its own"
            );
        }
    }

    /// The slot of this lambda's closure record that `code` reads a list's record from.
    pub(super) fn captured_member(&self, code: &Value) -> Option<i32> {
        let mut found = None;
        code.walk(&mut |n| {
            if let Value::Call(d, args) = n
                && self.data.def(*d).name() == "OpGetDbRef"
                && matches!(args.first().map(Value::unspan), Some(Value::Var(c)) if *c == self.closure_param)
                && let Some(Value::Int(off)) = args.get(1).map(Value::unspan)
            {
                found = Some(*off);
            }
        });
        found
    }

    /// Refuse the writes noted so far whose list may be one of two structs, where a group is owed;
    /// `last` where no bind can follow.
    pub(super) fn report_link_writes(&mut self, last: bool) {
        let mut writes = std::mem::take(self.link_writes.get_mut());
        let mut told = std::collections::HashSet::new();
        for write in &mut writes {
            let Some(other) = write
                .binds
                .iter()
                .find(|b| !b.same_struct(&write.binds[0]))
                .filter(|_| !write.reported && write.binds.iter().any(|b| self.owes_a_group(b)))
            else {
                continue;
            };
            write.reported = true;
            if !told.insert((write.name.clone(), write.at.line)) {
                continue;
            }
            let (one, two) = (self.list_named(&write.binds[0]), self.list_named(other));
            let name = &write.name;
            self.lexer.pos_diagnostic(
                super::Level::Error,
                &write.at,
                &format!(
                    "cannot write through `{name}` here: it links {one} or {two}, and what is \
                     written enters the other lists of the struct as well. Write it in the block \
                     that binds `{name}`, or give each list a link of its own"
                ),
            );
        }
        if !last {
            *self.link_writes.get_mut() = writes;
        }
    }

    fn owes_a_group(&self, bind: &LinkBind) -> bool {
        bind.origin
            .as_ref()
            .is_some_and(|(read, record)| self.in_group(&self.group_holders(read, Some(record))))
    }

    fn list_named(&self, bind: &LinkBind) -> String {
        match &bind.origin {
            Some((_, record)) => format!(
                "a list of `{}`",
                record.without_deps().source_name(&self.data)
            ),
            None => "a list that is no struct's".to_string(),
        }
    }

    /// The links among the captures `names` of a lambda entered in `outer`, by name.
    pub(super) fn captured_links(
        &self,
        names: &[(String, Type)],
        outer: &Function,
        context: u32,
    ) -> HashMap<String, CapturedLink> {
        if self.first_pass || self.data.def_type(context) == DefType::Generic {
            return HashMap::new();
        }
        names
            .iter()
            .filter_map(|(name, _)| {
                let relayed = self.capture_owner.get(name).is_some_and(|d| *d != context);
                let known = if relayed && self.capture_links.contains_key(name) {
                    self.capture_links.get(name).cloned()
                } else {
                    self.captured_link(outer, context, name)
                };
                known.map(|k| (name.clone(), k))
            })
            .collect()
    }

    /// What a lambda entered here knows of the link `name` of this body.
    fn captured_link(&self, vars: &Function, context: u32, name: &str) -> Option<CapturedLink> {
        let link = vars.var(VarName::written(name));
        let binds = self.link_binds.get(&(context, link))?;
        let moved = self
            .links_moved_in_loop
            .contains(&(context, vars.name(link).to_string()));
        if let Some(bind) = binds.last()
            && !moved
            && binds
                .iter()
                .all(|b| b.held == bind.held && b.same_struct(bind))
        {
            let (read, record) = bind.origin.as_ref()?;
            let several = names_several(binds);
            assert!(
                !several
                    || self
                        .links_bound_again
                        .contains(&(context, vars.name(link).to_string())),
                "the first pass saw one bind of the captured link `{name}`, the second several"
            );
            return Some(CapturedLink::Record(LinkRead {
                held: bind.held?,
                read: read.clone(),
                record: record.without_deps(),
                several,
            }));
        }
        Some(CapturedLink::Link {
            owner: (context, link),
            binds: binds.clone(),
        })
    }

    /// What the slot of the captured link `name` is filled with: the record held for it.
    pub(super) fn captured_link_fill(&self, name: &str) -> Option<u16> {
        match self.captured_link(&self.vars, self.context, name)? {
            CapturedLink::Record(read) => Some(read.held),
            CapturedLink::Link { .. } => None,
        }
    }

    /// The list of the captured link `name`, whose slot reads as `slot`.
    pub(super) fn captured_link_place(&self, name: &str, slot: Value) -> Value {
        let Some(CapturedLink::Record(link)) = self.capture_links.get(name) else {
            return slot;
        };
        if link.several
            && let Some(at) = self.captured_link_slot(name)
        {
            let rec = self.data.def(self.context).closure_record();
            let at = self.database.position(
                self.data.def(rec).known_type(),
                &self.data.attr_name(rec, at),
            );
            let mut itself = slot.unspan().clone();
            if let Value::Call(_, args) = &mut itself {
                args[1] = Value::Int(i32::from(at));
            }
            return itself;
        }
        Self::read_from(link, &slot)
    }

    /// The list of `link`, its record read by `slot`.
    fn read_from(link: &LinkRead, slot: &Value) -> Value {
        // `slot` names variables of the lambda, whose numbers the frame uses for others.
        const HELD: Value = Value::Var(u16::MAX);
        let mut read = link.read.clone();
        for (from, to) in [(&Value::Var(link.held), &HELD), (&HELD, slot)] {
            read.map_nodes(&mut |n| {
                if n.unspan() == from {
                    *n = to.clone();
                }
            });
        }
        read
    }

    /// The type of the record the list `place` of a captured link is read from, where the write
    /// that names the link alone says no `parent` type.
    pub(super) fn captured_link_record(&self, place: &Value, parent: &Type) -> Option<Type> {
        if self.data.type_def_nr(parent) != u32::MAX {
            return None;
        }
        let Value::Call(_, args) = place.unspan() else {
            return None;
        };
        let Value::Call(slot, slot_args) = args.first()?.unspan() else {
            return None;
        };
        if self.data.def(*slot).name() != "OpGetDbRef"
            || !matches!(slot_args.first().map(Value::unspan), Some(Value::Var(c)) if *c == self.closure_param)
        {
            return None;
        }
        let Value::Int(off) = slot_args.get(1)?.unspan() else {
            return None;
        };
        self.captured_record_type(*off)
    }

    /// The capture whose slot is at `off` of this lambda's closure record: its name and attribute.
    pub(super) fn captured_slot(&self, off: i32) -> Option<(String, usize)> {
        let closure = self.data.def(self.context).closure_record();
        if closure == u32::MAX {
            return None;
        }
        let known = self.data.def(closure).known_type();
        let slot = (0..self.data.attributes(closure)).find(|&a| {
            i32::from(
                self.database
                    .position(known, &self.data.attr_name(closure, a)),
            ) == off
        })?;
        let name = self.spelled_slot(self.context, &self.data.attr_name(closure, slot));
        Some((name, slot))
    }

    /// The type of the record this lambda reads from the slot at `off` of its closure record.
    pub(super) fn captured_record_type(&self, off: i32) -> Option<Type> {
        if let Some(record) = self.captured_records.get(&(self.context, off)) {
            return Some(record.clone());
        }
        let (name, slot) = self.captured_slot(off)?;
        Some(match self.capture_links.get(&name) {
            Some(CapturedLink::Record(link)) => link.record.clone(),
            _ => self
                .data
                .attr_type(self.data.def(self.context).closure_record(), slot)
                .clone(),
        })
    }
}
