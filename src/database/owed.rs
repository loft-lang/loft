// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-F-Default-Field` — the computed defaults of a value read from a text (@I70).
//!
//! The reader has no way to run loft code, so a field the text gives no value and whose default
//! the program computes is listed in [`Owed`], as a converting load lists the fields it added.
//! The program's drain (`Parser::synth_upgrade_drain`) calls each field's fill function once the
//! whole text is read, in the order the records end in the text: a record's fields after those of
//! the values in it.
//!
//! An entry of a list or a keyed collection may need such a field for its key, and moves when
//! the collection grows.  So an entry of a type that can owe is read into a record of its own and
//! filed by the drain after its own fills ([`Stores::file_owed`]).

use super::{DbRef, Parts, Stores, upgrade};
use upgrade::{Owed, owed_key};

/// An owed entry nothing is done for: the text gave its field a value after all.
const DROPPED: i64 = -1;

/// The key of a staged entry the drain files into field `field` of a record of type `tp`
/// (`u16::MAX`: into the collection of type `tp` itself).
fn file_key(tp: u16, field: u16) -> i64 {
    -2 - owed_key(tp, field)
}

impl Stores {
    /// `store_parse_ahead`: [`Stores::record_from_text`], with the computed defaults the text
    /// leaves out owed to the drain around this call.  [`Stores::take_parsed`] answers the record
    /// after it.
    pub fn parse_ahead(&mut self, text: &str, tp: u16, checked: bool) -> bool {
        self.read_ahead(|s| s.record_from_text(text, tp, checked))
    }

    /// `store_parse_ahead_json`: [`Stores::record_from_json_value`] as [`Stores::parse_ahead`].
    pub fn parse_ahead_json(&mut self, src: &DbRef, tp: u16) -> bool {
        self.read_ahead(|s| s.record_from_json_value(src, tp))
    }

    fn read_ahead(&mut self, read: impl FnOnce(&mut Stores) -> DbRef) -> bool {
        self.begin_owed();
        self.owed.reading = true;
        let into = read(self);
        self.owed.reading = false;
        if into.is_null() {
            self.owed.fills.clear();
        }
        self.owed.parsed = Some((into, self.last_json_errors.clone()));
        true
    }

    /// The record the last [`Stores::parse_ahead`] read, complete.
    pub fn take_parsed(&mut self) -> DbRef {
        self.parsed.take().unwrap_or(DbRef::NULL)
    }

    /// Start a list of its own for a call that can owe.  A list the drain is walking stands by
    /// until this one is finished: the call is made by a fill or a routine of it.
    pub(super) fn begin_owed(&mut self) {
        if self.owed.at > 0 {
            let outer = std::mem::take(&mut self.owed);
            self.owed.outer = Some(Box::new(outer));
        } else {
            self.reset_owed();
        }
    }

    /// Has a field of any type a default the program computes?
    #[must_use]
    pub fn any_computed(&self) -> bool {
        self.types.iter().any(|t| {
            matches!(&t.parts, Parts::Struct(fs) | Parts::EnumValue(_, fs)
                if fs.iter().any(|f| f.computed))
        })
    }

    /// Can a read of a `tp` leave out a field whose default the program computes?
    #[must_use]
    pub fn leaves_computed(&self, tp: u16) -> bool {
        self.reaches_computed(tp, &mut Vec::new())
    }

    /// [`Stores::leaves_computed`], remembered for the read under way.
    fn can_owe(&mut self, tp: u16) -> bool {
        if let Some(&(_, owes)) = self.owed.types.iter().find(|(t, _)| *t == tp) {
            return owes;
        }
        let owes = self.leaves_computed(tp);
        self.owed.types.push((tp, owes));
        owes
    }

    fn reaches_computed(&self, tp: u16, seen: &mut Vec<u16>) -> bool {
        if tp as usize >= self.types.len() || seen.contains(&tp) {
            return false;
        }
        seen.push(tp);
        match &self.types[tp as usize].parts {
            Parts::Struct(fs) | Parts::EnumValue(_, fs) => fs
                .iter()
                .any(|f| f.computed || self.reaches_computed(f.content, seen)),
            Parts::Enum(vs) => vs
                .iter()
                .any(|&(v, _)| v != u16::MAX && self.reaches_computed(v, seen)),
            Parts::ChildRec(c) => self.reaches_computed(*c, seen),
            _ => {
                let c = self.content(tp);
                c != u16::MAX && self.reaches_computed(c, seen)
            }
        }
    }

    /// Whether the entries of collection type `content` are staged by the read under way.
    pub(super) fn stages(&mut self, content: u16) -> bool {
        self.owed.reading && self.can_owe(content)
    }

    /// Whether an entry of the collection of type `tp` lies in the collection's own record.
    fn holds_entries(&self, tp: u16) -> bool {
        match self.types[tp as usize].parts {
            Parts::Vector(_) | Parts::Sorted(..) => true,
            Parts::Hash(c, _) => !self.types[c as usize].linked,
            _ => false,
        }
    }

    /// The record the next entry of the collection at (`to`, `rec_tp`, `field`) is read into: one
    /// of its own when `staged`.
    pub(super) fn new_entry(&mut self, staged: bool, to: &DbRef, rec_tp: u16, field: u16) -> DbRef {
        let (parent_tp, parent) = self.nullable_field_parent(to, rec_tp, field);
        let tp = self.sub_record_type(parent_tp, field);
        if !staged || !self.holds_entries(tp) {
            return self.record_new(to, rec_tp, field);
        }
        let size = u32::from(self.size(self.content(tp)));
        let rec = self.claim(&parent, 1 + size.div_ceil(8));
        let store = self.store_mut(&rec);
        store.zero_range(rec.rec, 8, size.next_multiple_of(8));
        store.set_u32_raw(rec.rec, 4, parent.rec);
        rec
    }

    /// [`Stores::record_finish`] of an entry [`Stores::new_entry`] made: put off to the drain
    /// when it is `staged`.
    pub(super) fn finish_entry(
        &mut self,
        staged: bool,
        to: &DbRef,
        rec: &DbRef,
        rec_tp: u16,
        field: u16,
    ) {
        if staged {
            self.owed.fills.push((*rec, file_key(rec_tp, field), *to));
        } else {
            self.record_finish(to, rec, rec_tp, field);
        }
    }

    /// File the staged entry `rec` into the collection its key names, in the record `to`.
    fn file_owed(&mut self, rec: &DbRef, key: i64, to: &DbRef) {
        let of = -2 - key;
        let (rec_tp, field) = ((of >> 16) as u16, (of & 0xFFFF) as u16);
        let (parent_tp, _) = self.nullable_field_parent(to, rec_tp, field);
        let tp = self.sub_record_type(parent_tp, field);
        if !self.holds_entries(tp) {
            self.record_finish(to, rec, rec_tp, field);
            return;
        }
        let size = u32::from(self.size(self.content(tp)));
        let entry = self.record_new(to, rec_tp, field);
        self.copy_block(rec, &entry, size);
        self.record_finish(to, &entry, rec_tp, field);
        self.store_mut(rec).delete(rec.rec);
    }

    /// How much is owed so far: where the part of a value about to be read begins.
    pub(super) fn owed_mark(&self) -> usize {
        self.owed.fills.len()
    }

    /// Forget what was owed since `mark`: the value read there did not fit.
    pub(super) fn owed_back(&mut self, mark: usize) {
        self.owed.fills.truncate(mark);
    }

    /// Note that member `field` of the record being read owes what was listed since `mark`, and
    /// forget what an earlier member of that name owed: the last one stands.
    pub(super) fn owed_member(
        &mut self,
        by: &mut Vec<(u16, usize, usize)>,
        field: u16,
        mark: usize,
    ) {
        if !self.owed.reading {
            return;
        }
        for &(_, from, to) in by.iter().filter(|m| m.0 == field) {
            for f in &mut self.owed.fills[from..to] {
                f.1 = DROPPED;
            }
        }
        by.retain(|m| m.0 != field);
        let now = self.owed.fills.len();
        if now > mark {
            by.push((field, mark, now));
        }
    }

    /// The field `field` of the `rec_tp` at `base` was given its absent value: its default is
    /// owed where the program computes it, and so are those of the fields in it.
    pub(super) fn owe_absent(&mut self, base: &DbRef, rec_tp: u16, field: u16) {
        if !self.owed.reading {
            return;
        }
        let Some(f) = self.record_fields(rec_tp).get(field as usize) else {
            return;
        };
        let (content, computed) = (f.content, f.computed);
        let slot = DbRef {
            pos: base.pos + u32::from(f.position),
            ..*base
        };
        if computed {
            let key = owed_key(rec_tp, field);
            self.owed.fills.push((*base, key, DbRef::NULL));
        } else {
            self.owe_whole(content, &slot);
        }
    }

    /// The value of type `tp` at `to` was given its default as a whole: owe the computed ones in
    /// it.
    pub(super) fn owe_whole(&mut self, tp: u16, to: &DbRef) {
        if !self.owed.reading {
            return;
        }
        let mut fields = Vec::new();
        self.defaulted_fields(tp, to, &mut fields);
        for (rec, tp, i) in fields {
            if self.record_fields(tp)[i as usize].computed {
                self.owed.fills.push((rec, owed_key(tp, i), DbRef::NULL));
            }
        }
    }

    /// `@FR-D-Enum` — is `field` of `rec_tp` one the drain gives its value?
    pub(super) fn fills_later(&self, rec_tp: u16, field: u16) -> bool {
        self.owed.reading
            && self
                .record_fields(rec_tp)
                .get(field as usize)
                .is_some_and(|f| f.computed)
    }

    /// The key of the next owed fill ([`owed_key`]), or -1 when the drain has taken them all;
    /// its record is [`Stores::owed_record`].  An entry staged by the read is filed on the way.
    pub fn owed_next(&mut self) -> i64 {
        while let Some(&(rec, key, to)) = self.owed.fills.get(self.owed.at) {
            self.owed.at += 1;
            if key >= 0 {
                return key;
            }
            if key != DROPPED {
                self.file_owed(&rec, key, &to);
            }
        }
        -1
    }

    /// End a drain: forget the owed fills and release the routines' scratch store.
    /// Answers whether the call the drain follows still succeeds, which it always does once its
    /// fills ran.
    pub fn owed_finish(&mut self) -> bool {
        let mut owed: Owed = std::mem::take(&mut self.owed);
        if let Some(sc) = owed.scratch {
            self.release_scratch(sc);
        }
        if let Some((into, errors)) = owed.parsed.take() {
            // What the read said stays said: a fill may have read a text of its own.
            self.last_json_errors = errors;
            self.parsed = Some(into);
        }
        if let Some(outer) = owed.outer.take() {
            self.owed = *outer;
        }
        true
    }
}
