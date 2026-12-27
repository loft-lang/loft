// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database (alloc/persistence/journal/snapshot)
//! `@FR-L-Upgrade-Null` for the loaders that read a store page by page: a field, or the elements
//! of one, that had a `?` when the store was written and has none now.  The two layouts are
//! equal otherwise (the gate asks that), so an entry is copied as it stands and a null found in
//! the copy becomes the default, before the entry is filed.
use super::{Parts, Stores};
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
        if fields.is_empty() {
            return None;
        }
        let mut reach: BTreeSet<u16> = fields.keys().copied().collect();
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
        Some(LostNulls {
            path: path.to_string(),
            fields,
            reach,
        })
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
                    if bits & 1 != 0 && self.stored_null(&slot, f.content) {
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
            _ => {}
        }
        Ok(())
    }

    /// Clear the bytes of the value of type `tp` at `at`.
    pub(super) fn zero_value(&mut self, at: &DbRef, tp: u16) {
        let size = u32::from(self.size(tp));
        let st = &mut self.allocations[at.store_nr as usize];
        for b in 0..size {
            st.set_byte(at.rec, at.pos + b, 0, 0);
        }
    }
}
