// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database (alloc/persistence/journal/snapshot)
//! `@FR-L-Upgrade-Null` for the loaders that read a store page by page: a field, or the elements
//! of one, that had a `?` when the store was written and has none now.  The two layouts are
//! equal otherwise (the gate asks that), so an entry is copied as it stands and a null found in
//! the copy becomes the default, before the entry is filed.
//!
//! No expression runs here, so a default the program computes ([`super::Field::computed`]) cannot
//! be given.  Where a store can hold such a null, every entry asked for is copied into a store of
//! its own first and filled there: a load that would need one is refused before it files anything.
use super::{Field, Parts, Stores};
use crate::keys::DbRef;
use std::collections::{BTreeMap, BTreeSet};

/// Where a store holds a null in a place this program declares without `?`.
pub(crate) struct LostNulls {
    /// The store, as a refusal names it.
    path: String,
    /// The fields of each record type that lost one: the field's number, and which — bit 0 its
    /// own, bit `n` that of its elements `n` levels down.
    fields: BTreeMap<u16, BTreeMap<usize, u32>>,
    /// The types a value of which can hold such a field.
    reach: BTreeSet<u16>,
    /// `@FR-D-Function` — per slot of a function value whose functions the store numbers
    /// otherwise: the name each number has there, and this program's number of it.
    functions: BTreeMap<u16, BTreeMap<u32, (String, Option<u32>)>>,
    /// One of those nulls has no default a page loader can give it.
    refusable: bool,
}

impl Stores {
    /// What the store at `path`, whose sidecar states `facts`, holds nullable where the types
    /// under `root` are not; `None` when nothing.
    pub(super) fn lost_nulls(&self, path: &str, facts: &str, root: u16) -> Option<LostNulls> {
        let mut was: BTreeMap<(&str, &str), u32> = BTreeMap::new();
        for line in facts.lines() {
            let Some((place, fact)) = line.split_once('\t') else {
                continue;
            };
            let Some(field) = place.rsplit_once('.') else {
                continue;
            };
            let bits = if fact == "nullable" {
                1
            } else {
                fact.strip_prefix("elements=")
                    .and_then(|n| n.parse::<u8>().ok())
                    .map_or(0, |n| u32::from(n) << 1)
            };
            *was.entry(field).or_default() |= bits;
        }
        let now = self.layout_descriptor(&[root]);
        let mut fields: BTreeMap<u16, BTreeMap<usize, u32>> = BTreeMap::new();
        for (id, name) in &now.names {
            for (i, f) in self.record_fields(*id).iter().enumerate() {
                let had = was.get(&(name.as_str(), f.name.as_str())).copied();
                let has = u32::from(f.nullable) | (u32::from(f.elem_null) << 1);
                let lost = had.unwrap_or(0) & !has;
                if lost != 0 {
                    fields.entry(*id).or_default().insert(i, lost);
                }
            }
        }
        let functions = Self::moved_functions(facts, &now);
        if fields.is_empty() && functions.is_empty() {
            return None;
        }
        let mut reach: BTreeSet<u16> = fields.keys().chain(functions.keys()).copied().collect();
        loop {
            let found: Vec<u16> = now
                .names
                .keys()
                .copied()
                .filter(|id| !reach.contains(id) && self.holds_any(*id, &reach))
                .collect();
            if found.is_empty() {
                break;
            }
            reach.extend(found);
        }
        let refusable = fields.iter().any(|(tp, lost)| {
            let of = self.record_fields(*tp);
            lost.iter().any(|(i, bits)| {
                of.get(*i)
                    .is_some_and(|f| self.lost_has_no_default(f, *bits))
            })
        }) || now.names.keys().any(|tp| {
            self.record_fields(*tp)
                .iter()
                .any(|f| f.computed && functions.contains_key(&f.content))
        });
        Some(LostNulls {
            functions,
            refusable,
            path: path.to_string(),
            fields,
            reach,
        })
    }

    /// The slots of function values of `now` whose functions a store stating `facts` numbers
    /// otherwise than this program ([`LostNulls::functions`]).
    fn moved_functions(
        facts: &str,
        now: &super::LayoutDesc,
    ) -> BTreeMap<u16, BTreeMap<u32, (String, Option<u32>)>> {
        let mut out = BTreeMap::new();
        for (id, name) in &now.names {
            let Some(here) = now.functions.get(id) else {
                continue;
            };
            let there = facts.lines().find_map(|l| {
                let (what, fact) = l.split_once('\t')?;
                (what == name).then(|| fact.strip_prefix("functions="))?
            });
            let numbers: BTreeMap<u32, (String, Option<u32>)> = there
                .unwrap_or("")
                .split(',')
                .filter_map(|f| {
                    let (nr, name) = f.split_once(' ')?;
                    let to = here.iter().find(|h| h.name == name).map(|h| h.nr);
                    Some((nr.parse().ok()?, (name.to_string(), to)))
                })
                .collect();
            let same =
                numbers.len() == here.len() && numbers.iter().all(|(nr, (_, to))| *to == Some(*nr));
            if !same {
                out.insert(*id, numbers);
            }
        }
        out
    }

    /// Is one of the nulls that field `f` lost its room for (`bits`, as in [`LostNulls`]) without a
    /// default a page loader can write?
    fn lost_has_no_default(&self, f: &Field, bits: u32) -> bool {
        let none = |tp: u16| !self.takes_default(tp) || self.computes_default(tp);
        if bits & 1 != 0 && (f.computed || f.default.is_none() && none(f.content)) {
            return true;
        }
        let (mut tp, mut levels) = (f.content, bits >> 1);
        while levels != 0
            && let Parts::Vector(elem) = self.types[tp as usize].parts
        {
            if levels & 1 != 0 && none(elem) {
                return true;
            }
            (tp, levels) = (elem, levels >> 1);
        }
        false
    }

    /// Does the default of type `tp`, which has one, hold a field the program computes: that of a
    /// record, or of the variant an enum takes?
    fn computes_default(&self, tp: u16) -> bool {
        match &self.types[tp as usize].parts {
            Parts::ChildRec(held) => self.computes_default(*held),
            Parts::Enum(values) => usize::from(self.types[tp as usize].default_tag)
                .checked_sub(1)
                .and_then(|i| values.get(i))
                .is_some_and(|&(v, _)| v != u16::MAX && self.computes_default(v)),
            Parts::Struct(fs) | Parts::EnumValue(_, fs) => fs.iter().any(|f| {
                f.computed || !f.nullable && f.default.is_none() && self.computes_default(f.content)
            }),
            _ => false,
        }
    }

    /// What a store holds that a field cannot take: a null, or a function
    /// ([`Self::needs_whole_load`]).
    const LOST_NULL: &'static str = "holds no null, the store holds a null there";
    const LOST_FUNCTION: &'static str = "holds a function this program does not have";

    /// The refusal of what the store at `path` holds at `place`, whose default only the
    /// program computes.  A store at a web address is saved again by whoever serves it.
    fn needs_whole_load(path: &str, place: &str, holds: &str) -> String {
        let way = if path.starts_with("http://") || path.starts_with("https://") {
            "whoever makes that store loads it whole once with `store_load`, saves it again with \
             `store_persist_copy` and serves the saved one"
        } else {
            "load the store whole once with `store_load` and save it again with \
             `store_persist_copy`"
        };
        format!(
            "`{place}` {holds}, and its default is computed, \
             which a loader that reads page by page does not do: {way}"
        )
    }

    /// Can every entry of `entries`, a record and the place in it, be given what it needs?  Asked
    /// before the first is filed, of copies in a store of their own; false, refused by the field's
    /// name, where one cannot.
    pub(super) fn paged_nulls_fill<P: crate::paged_reader::PageProvider>(
        &mut self,
        reader: &mut crate::paged_reader::PagedReader<P>,
        entries: &[(u32, u32)],
        tp: u16,
    ) -> bool {
        let Some(lost) = reader.lost_nulls.clone() else {
            return true;
        };
        if !lost.refusable {
            return true;
        }
        let bytes = u32::from(self.size(tp));
        let words = (crate::store::RECORD_PAYLOAD + bytes).div_ceil(8);
        let tried = self.database(words);
        let mut fits = true;
        for &(rec, pos) in entries {
            if rec == 0 {
                continue;
            }
            reader.begin_entry();
            let store = &mut self.allocations[tried.store_nr as usize];
            let copy = DbRef {
                store_nr: tried.store_nr,
                rec: store.claim(words),
                pos: crate::store::RECORD_PAYLOAD,
            };
            store.zero_fill(copy.rec);
            for off in (0..bytes).step_by(4) {
                let w = reader.u32_at(rec, pos + off);
                self.allocations[tried.store_nr as usize].set_u32_raw(copy.rec, copy.pos + off, w);
            }
            self.relocate_ptr_fields(reader, copy.rec, copy.pos, rec, pos, tp, tried.store_nr);
            if !self.fill_lost_nulls(&lost, &copy, tp) {
                fits = false;
                break;
            }
        }
        self.free(&tried);
        fits
    }

    /// Does a value of type `tp` hold one of the types `of` directly?
    fn holds_any(&self, tp: u16, of: &BTreeSet<u16>) -> bool {
        match &self.types[tp as usize].parts {
            Parts::Struct(fs) | Parts::EnumValue(_, fs) => {
                fs.iter().any(|f| of.contains(&f.content))
            }
            Parts::Enum(vs) => vs.iter().any(|(v, _)| of.contains(v)),
            Parts::Vector(e) => of.contains(e),
            _ => false,
        }
    }

    /// Give every null in the entry of type `tp` at `at`, just copied out of the store, its
    /// default where its type lost the `?`.  False, refused by the field's name, where that type
    /// has no default.
    pub(super) fn fill_lost_nulls(&mut self, lost: &LostNulls, at: &DbRef, tp: u16) -> bool {
        match self.fill_lost(lost, at, tp, 0, None) {
            Ok(()) => true,
            Err(why) => {
                self.refuse_paged(&lost.path, &why);
                false
            }
        }
    }

    /// [`Self::fill_lost_nulls`] of one value: `elements` says which levels of its elements lost
    /// their `?`, bit 0 its own elements; `of` names the field and the range of its numbers.
    fn fill_lost(
        &mut self,
        lost: &LostNulls,
        at: &DbRef,
        tp: u16,
        elements: u32,
        of: Option<(&str, Option<super::NumberRange>)>,
    ) -> Result<(), String> {
        if elements == 0 && !lost.reach.contains(&tp) {
            return Ok(());
        }
        let store = &self.allocations[at.store_nr as usize];
        match self.types[tp as usize].parts.clone() {
            Parts::Struct(fs) | Parts::EnumValue(_, fs) => {
                for (i, f) in fs.iter().enumerate() {
                    let slot = DbRef {
                        pos: at.pos + u32::from(f.position),
                        ..*at
                    };
                    let bits = lost.fields.get(&tp).and_then(|l| l.get(&i)).copied();
                    let bits = bits.unwrap_or(0);
                    let place = || format!("{}.{}", self.types[tp as usize].name, f.name);
                    if let Some(numbers) = lost.functions.get(&f.content) {
                        let place = place();
                        if !self.renumber_function(numbers, &slot, &place) {
                            if f.computed {
                                let why = Self::LOST_FUNCTION;
                                return Err(Stores::needs_whole_load(&lost.path, &place, why));
                            }
                            self.write_absent_value(f.content, tp, i as u16, &slot);
                        }
                        continue;
                    }
                    if bits & 1 != 0 && self.stored_null(&slot, f.content) {
                        if f.computed
                            || f.default.is_none()
                                && self.takes_default(f.content)
                                && self.computes_default(f.content)
                        {
                            return Err(Stores::needs_whole_load(
                                &lost.path,
                                &place(),
                                Self::LOST_NULL,
                            ));
                        }
                        if f.default.is_none() && !self.takes_default(f.content) {
                            return Err(Stores::needs_routine(&place()));
                        }
                        self.zero_value(&slot, f.content);
                        self.write_absent_value(f.content, tp, i as u16, &slot);
                    } else {
                        let place = place();
                        let of = Some((place.as_str(), f.range));
                        self.fill_lost(lost, &slot, f.content, bits >> 1, of)?;
                    }
                }
            }
            Parts::Enum(values) => {
                let tag = store.get_byte(at.rec, at.pos, 0) as u8;
                if !Stores::enum_is_null(tag)
                    && let Some(&(variant, _)) = values.get(usize::from(tag) - 1)
                    && variant != u16::MAX
                {
                    self.fill_lost(lost, at, variant, 0, None)?;
                }
            }
            Parts::Vector(elem) => {
                let rec = store.get_u32_raw(at.rec, at.pos);
                if rec == 0 || rec == DbRef::ABSENT_REC {
                    return Ok(());
                }
                let size = u32::from(self.size(elem));
                for i in 0..store.get_u32_raw(rec, 4) {
                    let slot = DbRef {
                        store_nr: at.store_nr,
                        rec,
                        pos: 8 + i * size,
                    };
                    if elements & 1 != 0 && self.stored_null(&slot, elem) {
                        if self.takes_default(elem) && self.computes_default(elem) {
                            let place = format!("{}[]", of.map_or("", |(p, _)| p));
                            return Err(Stores::needs_whole_load(
                                &lost.path,
                                &place,
                                Self::LOST_NULL,
                            ));
                        }
                        if !self.takes_default(elem) {
                            let place = of.map_or("", |(p, _)| p);
                            return Err(Stores::needs_routine(&format!("{place}[]")));
                        }
                        self.zero_value(&slot, elem);
                        self.write_default_element(elem, of.and_then(|(_, r)| r), &slot);
                    } else {
                        self.fill_lost(lost, &slot, elem, elements >> 1, of)?;
                    }
                }
            }
            // An element, which has no default of its own.
            Parts::Int(..) => {
                if let Some(numbers) = lost.functions.get(&tp) {
                    self.renumber_function(numbers, at, "an element");
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Give the function value at `at`, just copied out of the store, this program's number of
    /// it.  One this program does not have at `place` is unset, named on stderr, and answered
    /// false.
    fn renumber_function(
        &mut self,
        numbers: &BTreeMap<u32, (String, Option<u32>)>,
        at: &DbRef,
        place: &str,
    ) -> bool {
        let store = &mut self.allocations[at.store_nr as usize];
        let nr = store.get_u32_raw(at.rec, at.pos);
        if nr == 0 {
            return true;
        }
        let known = numbers.get(&nr);
        let to = known.and_then(|(_, to)| *to);
        store.set_u32_raw(at.rec, at.pos, to.unwrap_or(0));
        if to.is_none() {
            let name = known.map(|(name, _)| name.as_str());
            crate::loft_eprintln!("{}", Stores::lost_function(place, name));
        }
        to.is_some()
    }
}
