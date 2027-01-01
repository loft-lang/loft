// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Closures and captured variables: a function field other files write closures into

//! `@FR-L-Escape`, `@FR-L-CapOwn` — the record a function field holds its closures in, in a
//! program whose files are built apart.
//!
//! Where every closure of a field is written in the file that declares the field, they share a
//! record as in any program ([`Parser::unite_field_closure_records`]).  Where another file
//! writes one, the field's record is the program's: it has room for what each closure captures,
//! file by file, whichever of those files this process reads.  A closure's file is parsed, placed
//! from its header, or known only from the program's sum (`program_fills`); the record comes out
//! the same.

use super::Parser;
use crate::data::{
    Attribute, DefType, Deps, EXIT_SLOT, FieldFill, Holds, IntegerSpec, PROGRAM_RECORD, STAND_IN,
    Type,
};
use crate::headers::FileKeys;
use crate::program_fills::{CELL, Given, Slot, host_key};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The numbers that stand for the functions of files this process does not read: no definition
/// has one.
const UNREAD: u32 = 0x4000_0000;

/// A closure written into a field, as the record is made from it.
enum Filler {
    Read { lambda: u32, own: u32, frame: u32 },
    Unread(Given),
}

impl Parser {
    /// Each function field's closure record, once every file is read (pass 1 of a program built
    /// file by file): what [`Parser::deferred_lambda_fields`] and the placed headers say, with
    /// the program's sum for the files that are not here.
    pub(super) fn settle_field_fills(&mut self) {
        let given = self.given_field_fills();
        if self.deferred_lambda_fields.is_empty()
            && self.data.placed_fills.is_empty()
            && given.is_empty()
        {
            return;
        }
        let files = FileKeys::new(&self.data);
        let mut host_of: HashMap<String, u32> = HashMap::new();
        for d in 0..self.data.definitions() {
            if matches!(self.data.def_type(d), DefType::Struct | DefType::EnumValue) {
                host_of.entry(host_key(&self.data, &files, d)).or_insert(d);
            }
        }
        // By the field and the closure's file: the files in the order of their names, the
        // closures of one in the order they are written.
        let mut fields: BTreeMap<(u32, usize), BTreeMap<String, Vec<Filler>>> = BTreeMap::new();
        let mut seen: HashSet<(u32, usize, u32)> = HashSet::new();
        let mut read: Vec<(u32, String, u32, u32, u32)> = Vec::new();
        for (d, field, lambda) in std::mem::take(&mut self.deferred_lambda_fields) {
            let own = self.data.def(lambda).closure_record();
            let frame = self.lambda_frames.get(&lambda).copied();
            read.push((d, field, lambda, own, frame.unwrap_or(u32::MAX)));
        }
        for p in std::mem::take(&mut self.data.placed_fills) {
            if let Some(&d) = host_of.get(&p.host) {
                read.push((d, p.field, p.lambda, p.own, p.frame));
            }
        }
        read.sort_by_key(|r| r.2);
        for (d, field, lambda, own, frame) in read {
            let Some(at) = self.fn_field_named_first(d, &field) else {
                continue;
            };
            if own == u32::MAX || !seen.insert((at.0, at.1, lambda)) {
                continue;
            }
            let file = files.of(&self.data, self.data.def(lambda).source);
            fields
                .entry(at)
                .or_default()
                .entry(file)
                .or_default()
                .push(Filler::Read { lambda, own, frame });
        }
        for g in given {
            if let Some(&d) = host_of.get(&g.host)
                && let Some(at) = self.fn_field_named_first(d, &g.field)
            {
                fields
                    .entry(at)
                    .or_default()
                    .entry(g.file.clone())
                    .or_default()
                    .push(Filler::Unread(g));
            }
        }
        for ((d, f_nr), by_file) in fields {
            let home = files.of(&self.data, self.data.def(d).source);
            if by_file.keys().all(|f| *f == home) {
                self.fill_from_its_own_file(d, f_nr, &files, by_file.into_values().flatten());
            } else {
                self.fill_from_other_files(d, f_nr, &files, by_file);
            }
            self.assign_to_every_variant(d, f_nr);
        }
        self.note_fill_slots();
    }

    /// What the program's sum says of the files this process does not read.
    fn given_field_fills(&self) -> Vec<Given> {
        let Some(dir) = &self.headers_dir else {
            return Vec::new();
        };
        if crate::per_file::unit_ids().is_empty() {
            return Vec::new();
        }
        let mut given = crate::program_fills::given(dir);
        if !given.is_empty() {
            // The program's own file is none of a library's process: what runs in its place there
            // writes no closure.
            let files = FileKeys::new(&self.data);
            let here: HashSet<String> = (crate::headers::files_of(&self.data).into_iter())
                .filter(|(source, _)| *source != crate::data::MAIN_SOURCE)
                .map(|(source, _)| files.of(&self.data, source))
                .collect();
            given.retain(|g| !here.contains(&g.file));
        }
        given
    }

    /// Function field `field` of `d`; where `d` is a variant, that of the first variant of its
    /// enum that has the field, since one name reads them all (`@FR-L-Enum`).
    fn fn_field_named_first(&self, d: u32, field: &str) -> Option<(u32, usize)> {
        if !matches!(self.data.def_type(d), DefType::Struct | DefType::EnumValue) {
            return None;
        }
        let f_nr = self.data.attr(d, field);
        if f_nr == usize::MAX || !is_function(&self.data.def(d).attributes()[f_nr]) {
            return None;
        }
        Some(
            self.same_field_of_variants(d, f_nr)
                .first()
                .copied()
                .unwrap_or((d, f_nr)),
        )
    }

    /// The field in each variant that declares it, for a field of a variant.
    fn same_field_of_variants(&self, d: u32, f_nr: usize) -> Vec<(u32, usize)> {
        if self.data.def_type(d) != DefType::EnumValue {
            return Vec::new();
        }
        let of = &self.data.def(d).attributes()[f_nr];
        let tp = of.typedef.without_deps();
        let parent = self.data.def(d).parent;
        (self.data.def(parent).attributes().iter())
            .map(|v| self.data.variant_of(parent, &v.name))
            .filter(|&v| v != u32::MAX)
            .filter_map(|v| {
                let a = self.data.attr(v, &of.name);
                let same = a != usize::MAX
                    && self.data.def(v).attributes()[a].typedef.without_deps() == tp;
                same.then_some((v, a))
            })
            .collect()
    }

    fn assign_to_every_variant(&mut self, d: u32, f_nr: usize) {
        let lambda = self.data.def(d).attributes()[f_nr].assigned_lambda_d_nr;
        for (v, a) in self.same_field_of_variants(d, f_nr) {
            self.data.definitions[v as usize].attributes[a].assigned_lambda_d_nr = lambda;
        }
    }

    /// Every closure of the field is its own file's: one record, or the union of several.
    fn fill_from_its_own_file(
        &mut self,
        d: u32,
        f_nr: usize,
        files: &FileKeys,
        fillers: impl Iterator<Item = Filler>,
    ) {
        let mut first = u32::MAX;
        for filler in fillers {
            let Filler::Read { lambda, own, .. } = filler else {
                continue;
            };
            self.note_fill(d, f_nr, files, &filler);
            if first == u32::MAX {
                first = lambda;
            } else if own != self.data.def(first).closure_record() {
                self.unite_field_closure_records(first, lambda);
            }
        }
        self.data.definitions[d as usize].attributes[f_nr].assigned_lambda_d_nr = first;
    }

    /// The field's record is the program's: the slots of each closure, file by file.
    fn fill_from_other_files(
        &mut self,
        d: u32,
        f_nr: usize,
        files: &FileKeys,
        by_file: BTreeMap<String, Vec<Filler>>,
    ) {
        let name = format!(
            "{PROGRAM_RECORD}{}_{}",
            host_key(&self.data, files, d).replace("::", "_"),
            self.data.attr_name(d, f_nr)
        );
        let (pos, source) = (*self.data.def(d).position(), self.data.def(d).source);
        let parsing = std::mem::replace(&mut self.data.source, source);
        let record = self.data.add_made_def(&name, &pos, DefType::Struct);
        self.data.source = parsing;
        let mut unread = UNREAD;
        for fillers in by_file.into_values() {
            let mut frames: HashMap<String, u32> = HashMap::new();
            for filler in fillers {
                self.note_fill(d, f_nr, files, &filler);
                match filler {
                    Filler::Read { lambda, own, frame } => {
                        let attrs = self.own_capture_slots(own);
                        self.merge_closure_slots(record, attrs, lambda, frame, own);
                        self.take_program_record(lambda, own, record);
                    }
                    Filler::Unread(g) => {
                        let frame = *frames.entry(g.frame).or_insert_with(|| {
                            unread += 1;
                            unread
                        });
                        unread += 1;
                        let attrs = (g.slots.into_iter())
                            .map(|(slot, how, holds)| (slot, self.unread_slot(how, holds), false))
                            .collect();
                        self.merge_closure_slots(record, attrs, unread, frame, u32::MAX);
                    }
                }
            }
        }
        // The record answers for the closures of the field, those of files not read here too.
        self.data.definitions[record as usize].closure_record = record;
        self.data.definitions[d as usize].attributes[f_nr].assigned_lambda_d_nr = record;
    }

    /// The slots of closure record `own` that hold a capture, or stand beside one; the exit slots
    /// are the field's record's (`add_field_exit_slots`).
    fn own_capture_slots(&self, own: u32) -> Vec<(String, Type, bool)> {
        (self.data.def(own).attributes().iter())
            .filter(|a| !a.name.ends_with(EXIT_SLOT))
            .map(|a| (a.name.clone(), a.typedef.clone(), a.value_const))
            .collect()
    }

    /// Closure `lambda` is built as `record`.  A placed one's closure parameter names its own
    /// record, as its header does.
    fn take_program_record(&mut self, lambda: u32, own: u32, record: u32) {
        self.own_closure_record.entry(lambda).or_insert(own);
        let def = &mut self.data.definitions[lambda as usize];
        def.closure_record = record;
        for a in &mut def.attributes {
            if let Type::Reference(held, deps) = a.typedef.base()
                && *held == own
            {
                a.typedef = Type::Reference(record, deps.clone());
            }
        }
    }

    /// The type a slot of a closure that is not read here has in the record: one that lies there
    /// as the closure's own does.
    fn unread_slot(&mut self, how: Slot, holds: Holds) -> Type {
        let plain = holds == Holds::default();
        match how {
            Slot::Exit | Slot::Store => {
                let d = self.unread_record(&format!("{STAND_IN}{}", holds.mark()), 1, 1);
                Type::Reference(d, Deps::share_sentinel())
            }
            Slot::Function => Type::Reference(self.fn_record_def(), Deps::share_sentinel()),
            Slot::Cell => {
                let cell = self.unread_record(&format!("{CELL}unread"), 1, 1);
                Type::Reference(cell, Deps::share_sentinel())
            }
            Slot::Inline(size, align) if plain && size == u16::from(align) => word(align),
            Slot::Inline(size, align) => {
                let name = format!("{STAND_IN}{size}_{align}_{}", holds.mark());
                let d = self.unread_record(&name, size, align);
                Type::Reference(d, Deps::none())
            }
        }
    }

    /// A record of `size` bytes at `align`, standing for one whose file is not read here.
    fn unread_record(&mut self, name: &str, size: u16, align: u8) -> u32 {
        let known = self.data.made_nr(name);
        if known != u32::MAX {
            return known;
        }
        let pos = *self.lexer.pos();
        let d = self.data.add_made_def(name, &pos, DefType::Struct);
        let width = u16::from(align.max(1));
        for i in 0..size / width {
            let slot = format!("w{i}");
            self.data
                .add_attribute(&mut self.lexer, d, &slot, word(align));
        }
        for i in 0..size % width {
            let slot = format!("b{i}");
            self.data.add_attribute(&mut self.lexer, d, &slot, word(1));
        }
        d
    }

    fn note_fill(&mut self, d: u32, f_nr: usize, files: &FileKeys, filler: &Filler) {
        if let Filler::Read { lambda, own, frame } = *filler {
            let fill = FieldFill {
                host: host_key(&self.data, files, d),
                field: self.data.attr_name(d, f_nr),
                lambda,
                own,
                record: u32::MAX,
                frame,
                slots: Vec::new(),
            };
            self.data.field_fills.push(fill);
        }
    }

    /// Where each closure's own slots lie in the record it is built as.
    fn note_fill_slots(&mut self) {
        for i in 0..self.data.field_fills.len() {
            let (lambda, own) = {
                let f = &self.data.field_fills[i];
                (f.lambda, f.own)
            };
            let slots: Vec<(String, String)> = (self.own_capture_slots(own).into_iter())
                .map(|(slot, ..)| {
                    let spelled = self.spelled_slot(lambda, &slot);
                    let at = self.capture_alias.get(&(lambda, spelled)).cloned();
                    let at = at.unwrap_or_else(|| slot.clone());
                    (slot, at)
                })
                .collect();
            let fill = &mut self.data.field_fills[i];
            fill.record = self.data.definitions[lambda as usize].closure_record;
            fill.slots = slots;
        }
    }
}

fn is_function(a: &Attribute) -> bool {
    matches!(a.typedef.base(), Type::Function(..))
}

/// A whole number of `width` bytes.
fn word(width: u8) -> Type {
    Type::Integer(IntegerSpec {
        min: 0,
        max: match width {
            1 => 0xff,
            2 => 0xffff,
            _ => 0xffff_ffff,
        },
        not_null: true,
        forced_size: std::num::NonZeroU8::new(width),
    })
}
