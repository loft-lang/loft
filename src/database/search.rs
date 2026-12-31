// Copyright (c) 2024-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database subsystem (alloc / persistence / journal / snapshot / schema)
//! Find/search operations.

use crate::database::{Parts, Stores};
use crate::keys::{Content, DbRef};
use crate::store::RECORD_PAYLOAD;
use crate::vector;
use crate::{btree, hash, keys};
use std::cmp::Ordering;

#[allow(dead_code)]
fn compare(a: &Content, b: &Content) -> Ordering {
    match (a, b) {
        (Content::Long(a), Content::Long(b)) => i64::cmp(a, b),
        (Content::Single(a), Content::Single(b)) => {
            if a > b {
                Ordering::Greater
            } else {
                Ordering::Less
            }
        }
        (Content::Float(a), Content::Float(b)) => {
            if a > b {
                Ordering::Greater
            } else {
                Ordering::Less
            }
        }
        (Content::Str(a), Content::Str(b)) => str::cmp(a.str(), b.str()),
        _ => panic!("Undefined compare {a:?} vs {b:?}"),
    }
}

/// What [`Stores::remove`] reads of a collection's type row: its kind, and the content id
/// where the removal needs the element's width.  `Copy`, so the row is never cloned.
#[derive(Clone, Copy)]
enum RemoveKind {
    /// `vector` / `sorted`: elements inline, removed by position.
    Inline(u16),
    /// `array` / `ordered`: 4-byte record ids, removed by the record they name.
    ByReference,
    Hash,
    Index,
    Trie,
    Radix,
    NotACollection,
}

impl RemoveKind {
    fn of(parts: &Parts) -> Self {
        match parts {
            Parts::Sorted(c, _) | Parts::Vector(c) => Self::Inline(*c),
            Parts::Ordered(_, _) | Parts::Array(_) => Self::ByReference,
            Parts::Hash(_, _) => Self::Hash,
            Parts::Index(_, _) => Self::Index,
            Parts::Trie(_, _) => Self::Trie,
            Parts::Radix(_, _) => Self::Radix,
            Parts::Base
            | Parts::Struct(_)
            | Parts::Enum(_)
            | Parts::EnumValue(_, _)
            | Parts::Byte(_, _)
            | Parts::Short(_, _)
            | Parts::ShortRaw(_, _)
            | Parts::Int(_, _)
            | Parts::IntRaw(_, _)
            | Parts::DbRef
            | Parts::ChildRec(_) => Self::NotACollection,
        }
    }
}

impl Stores {
    #[allow(dead_code)]
    pub(super) fn get_key(&self, fld: &DbRef, db: u16, keys: &[(u16, bool)]) -> Vec<Content> {
        let mut key = Vec::new();
        for (k, _) in keys {
            key.push(self.field_content(fld, db, *k));
        }
        key
    }

    #[must_use]
    pub fn keys(&self, tp: u16) -> &[crate::keys::Key] {
        &self.types[tp as usize].keys
    }

    #[allow(dead_code)]
    pub(super) fn field_content(&self, rec: &DbRef, db: u16, key: u16) -> Content {
        let store = self.store(rec);
        // Resolve key field `key` to its (content type, absolute byte position) via the
        // SAME `key_field` chokepoint `determine_keys` bakes from — so a synth
        // `__nullable<S>` element's payload base is added identically here and there.
        if let Some((content, position)) = self.key_field(db, key) {
            let pos = rec.pos + u32::from(position);
            return match content {
                0 => Content::Long(store.get_int(rec.rec, pos)),
                6 => Content::Long(i64::from(store.get_u32_raw(rec.rec, pos))),
                1 => Content::Long(store.get_long(rec.rec, pos)),
                2 => Content::Single(store.get_single(rec.rec, pos)),
                3 => Content::Float(store.get_float(rec.rec, pos)),
                4 => Content::Long(i64::from(store.get_byte(rec.rec, pos, 0))),
                5 => Content::Str(crate::keys::Str::new(
                    store.get_str(store.get_u32_raw(rec.rec, pos)),
                )),
                _ => {
                    if let Parts::Enum(_) = self.types[content as usize].parts {
                        Content::Long(i64::from(store.get_byte(rec.rec, pos, 0)))
                    } else {
                        panic!(
                            "Unknown key type {} (field {key} of {})",
                            self.types[content as usize].name, self.types[db as usize].name,
                        )
                    }
                }
            };
        }
        Content::Long(0)
    }

    /**
    Find a record on a given key.
    # Panics
    When the given database type doesn't support searcher.
    */
    #[must_use]
    pub(super) fn find_vector(&self, data: &DbRef, c: u16, key: &[Content]) -> DbRef {
        if let Content::Long(v) = key[0] {
            vector::get_vector(
                data,
                u32::from(self.types[c as usize].size),
                v,
                &self.allocations,
            )
        } else {
            DbRef {
                store_nr: data.store_nr,
                rec: if data.rec == 0 || self.store(data).get_u32_raw(data.rec, 4) == 0 {
                    0
                } else {
                    self.store(data).get_u32_raw(data.rec, 0)
                },
                pos: 8,
            }
        }
    }

    pub(super) fn find_array(&self, data: &DbRef, c: u16, key: &[Content]) -> DbRef {
        if let Content::Long(v) = key[0] {
            let res = vector::get_vector(
                data,
                u32::from(self.types[c as usize].size),
                v,
                &self.allocations,
            );
            DbRef {
                store_nr: res.store_nr,
                rec: if res.rec == 0 {
                    0
                } else {
                    self.store(&res).get_u32_raw(res.rec, res.pos)
                },
                pos: 8,
            }
        } else {
            DbRef {
                store_nr: data.store_nr,
                rec: if data.rec == 0 || self.store(data).get_u32_raw(data.rec, 4) == 0 {
                    0
                } else {
                    let rec = self.store(data).get_u32_raw(data.rec, 0);
                    self.store(data).get_u32_raw(rec, 8)
                },
                pos: 8,
            }
        }
    }

    /**
    Find a record on a given key.
    # Panics
    When the given database type doesn't support searching.
    */
    #[must_use]
    pub fn find(&self, data: &DbRef, db: u16, key: &[Content]) -> DbRef {
        // loft#1213 — an ABSENT collection holds no records, so every lookup MISSES.  Without
        // this the arms below dereference the reserved absent id as if it were a record
        // (`rec=4294967295`), which is out of bounds in every store: appending to a keyed
        // field left absent rather than empty panicked in `hash::find` / `vector::sorted_find`
        // / `btree::find`, all three reached from the DEDUP lookup one line inside
        // `insert_keyed_copy`, on both backends.
        //
        // The same answer `Store::collection_rec` gives on the vector side, where every slot
        // dereference goes through that accessor and absent therefore reads as empty.  Its
        // header names this failure exactly — *"a missed site is a SIGSEGV rather than a wrong
        // answer"* — and the keyed family had none of its twenty sites.  Stated ONCE, in the
        // guard arm below, because the question is the collection's and not each kind's: hash,
        // sorted, index, ordered, trie and radix would otherwise each need it, and the one that
        // was forgotten would be the one that crashes.  It sits under the non-collection arm
        // rather than above the whole match so that it answers only where a collection was
        // actually named.
        match &self.types[db as usize].parts {
            // The TYPE question is asked first, and deliberately so.  A type that reaches this
            // arm is a programming error rather than a miss, and the absent test below would
            // otherwise short-circuit past it: a `DbRef` naming no slot is indistinguishable
            // from an absent collection, so a wrong `db` was answered with a silent miss
            // instead of this diagnostic.
            Parts::Base
            | Parts::Struct(_)
            | Parts::Enum(_)
            | Parts::EnumValue(_, _)
            | Parts::Byte(_, _)
            | Parts::Short(_, _)
            | Parts::ShortRaw(_, _)
            | Parts::Int(_, _)
            | Parts::IntRaw(_, _)
            | Parts::DbRef
            | Parts::ChildRec(_) => panic!(
                "find called on non-collection type: {} (db={})",
                self.types[db as usize].name, db
            ),
            // Every arm below names a COLLECTION, so the absent question is the collection's
            // and is asked ONCE here rather than in each kind.
            _ if crate::vector::is_absent_collection(data, &self.allocations) => DbRef {
                store_nr: data.store_nr,
                rec: 0,
                pos: 0,
            },
            Parts::Vector(c) => self.find_vector(data, *c, key),
            Parts::Array(c) => self.find_array(data, *c, key),
            Parts::Sorted(c, _) => {
                let (pos, found) = vector::sorted_find(
                    data,
                    true,
                    self.types[*c as usize].size,
                    &self.allocations,
                    &self.types[db as usize].keys,
                    key,
                );
                if found {
                    DbRef {
                        store_nr: data.store_nr,
                        rec: self.store(data).get_u32_raw(data.rec, data.pos),
                        pos: 8 + pos * u32::from(self.types[*c as usize].size),
                    }
                } else {
                    DbRef {
                        store_nr: data.store_nr,
                        rec: 0,
                        pos: 0,
                    }
                }
            }
            Parts::Ordered(_, _) => {
                let sorted_rec = self.store(data).get_u32_raw(data.rec, data.pos);
                let (pos, found) = vector::ordered_find(
                    data,
                    true,
                    &self.allocations,
                    &self.types[db as usize].keys,
                    key,
                );
                if found {
                    DbRef {
                        store_nr: data.store_nr,
                        rec: self.store(data).get_u32_raw(sorted_rec, 8 + pos * 4),
                        pos: 8,
                    }
                } else {
                    DbRef {
                        store_nr: data.store_nr,
                        rec: 0,
                        pos: 0,
                    }
                }
            }
            Parts::Hash(_, _) => hash::find(data, &self.allocations, self.keys(db), key),
            Parts::Trie(_, _) => crate::trie_db::find(data, &self.allocations, self.keys(db), key),
            Parts::Radix(_, _) => {
                crate::radix_db::find(data, &self.allocations, self.keys(db), key)
            }
            Parts::Index(_, _) => self.find_index(data, db, key),
        }
    }

    pub(super) fn find_index(&self, data: &DbRef, db: u16, key: &[Content]) -> DbRef {
        // A FULL key names at most one record, so its descent stops there
        // (`btree::find_exact`); a partial key keeps the boundary walk below, which
        // answers the LOWEST of the records it matches.
        if keys::fast_order_enabled() && key.len() == self.keys(db).len() {
            let rec = btree::find_exact(data, &self.allocations, self.keys(db), key);
            if keys::keyed_verify() {
                let walked = self.find_index_boundary(data, db, key).rec;
                assert!(
                    walked == rec,
                    "LOFT_KEYED_VERIFY: the exact descent answers record {rec} where the \
                     boundary walk answers {walked}"
                );
            }
            return DbRef {
                store_nr: data.store_nr,
                rec,
                pos: if rec == 0 { 0 } else { 8 },
            };
        }
        self.find_index_boundary(data, db, key)
    }

    /// [`Self::find_index`]'s general form: the first record at or above `key`, and one
    /// comparison to say whether that record matches.
    fn find_index_boundary(&self, data: &DbRef, db: u16, key: &[Content]) -> DbRef {
        let below = btree::find_record(data, true, &self.allocations, self.keys(db), key);
        let rec = if below == 0 {
            btree::first_record(&self.bt_hints, data, &self.allocations)
        } else {
            btree::next_record(
                &self.bt_hints,
                data,
                &self.allocations,
                self.keys(db),
                below,
            )
        };
        let result = DbRef {
            store_nr: data.store_nr,
            rec,
            pos: 8,
        };
        if rec != 0
            && keys::key_compare(key, &result, &self.allocations, self.keys(db)) == Ordering::Equal
        {
            result
        } else {
            DbRef {
                store_nr: data.store_nr,
                rec: 0,
                pos: 0,
            }
        }
    }

    /// The key content types of `db`, as many as a keyed operation pops off the stack.
    ///
    /// `@FR-R-KeyList`: a fact of the schema, derived on the first lookup of the type and read
    /// from it afterwards instead of being re-derived per lookup.  Re-deriving the type's key
    /// descriptors ([`Self::determine_keys_for`]) resets it, so it never outlives them.
    ///
    /// # Panics
    /// Under `LOFT_KEY_LIST_VERIFY=1`, when the cached list disagrees with the type's parts.
    #[must_use]
    pub fn get_keys(&self, db: u16) -> &[u16] {
        let cached = self.types[db as usize]
            .key_contents
            .0
            .get_or_init(|| self.compute_key_contents(db));
        if key_list_verify() {
            let computed = self.compute_key_contents(db);
            assert!(
                computed == *cached,
                "LOFT_KEY_LIST_VERIFY: type {db} ({}) caches keys {cached:?}, its parts derive {computed:?}",
                self.types[db as usize].name
            );
        }
        cached
    }

    /// The key content types of `db`, derived from its parts: what [`Self::get_keys`] caches.
    #[must_use]
    pub(crate) fn compute_key_contents(&self, db: u16) -> Vec<u16> {
        match &self.types[db as usize].parts {
            Parts::Vector(_) | Parts::Array(_) => vec![0],
            Parts::Sorted(c, key) | Parts::Ordered(c, key) | Parts::Index(c, key) => {
                // Key content TYPES (for `read_key` to pop the right widths).  Route through
                // the `key_field` chokepoint so a synth `__nullable<S>` element resolves the
                // key inside the `Some` payload, and through `key_contents_for_field` so a
                // TUPLE field contributes one entry per element — the same arity
                // `determine_keys` baked.
                key.iter()
                    .filter_map(|(k, _)| self.key_field(*c, *k))
                    .flat_map(|(content, position)| self.key_contents_for_field(content, position))
                    .map(|(content, _)| content)
                    .collect()
            }
            // `Radix` (a `spatial<T[x,y]>`) carries the same `(element, key fields)` shape as
            // `Hash`, and its coordinate axes are as much a key as any other: `read_key` pops
            // one stack value per entry here, so an empty answer pops NOTHING and the very
            // next `get_stack::<DbRef>()` reads a leftover key value as the collection —
            // `sp[3, 3]` then looked up in store #3 (loft#720).  The bytecode was always
            // right (`GetRecord(… no_keys=2)`); only this list disagreed.
            Parts::Trie(c, k) => self
                .key_field(*c, *k)
                .map(|(ct, _)| vec![ct])
                .unwrap_or_default(),
            Parts::Hash(c, key) | Parts::Radix(c, key) => key
                .iter()
                .filter_map(|k| self.key_field(*c, *k))
                .flat_map(|(content, position)| self.key_contents_for_field(content, position))
                .map(|(content, _)| content)
                .collect(),
            // Not a keyed collection — nothing to pop.  Listed out rather than
            // caught by `_`, the way `Stores::remove` lists them: this answer
            // decides an ARITY, so a collection kind missing from it does not
            // lose a feature, it desynchronises the operand stack (loft#720).
            // A `_` let `Radix` go missing silently; spelled out, the next kind
            // added to `Parts` cannot compile until someone decides here.
            Parts::Base
            | Parts::Struct(_)
            | Parts::Enum(_)
            | Parts::EnumValue(_, _)
            | Parts::Byte(_, _)
            | Parts::Short(_, _)
            | Parts::ShortRaw(_, _)
            | Parts::Int(_, _)
            | Parts::IntRaw(_, _)
            | Parts::DbRef
            | Parts::ChildRec(_) => Vec::new(),
        }
    }

    /**
    Get the next record given a specific point in a structure.
    # Panics
    When not in a valid structure
    */
    pub(super) fn next(&self, data: &DbRef, pos: &mut i32, db: u16) -> DbRef {
        match &self.types[db as usize].parts {
            Parts::Vector(c) | Parts::Sorted(c, _) => {
                vector::vector_next(data, pos, self.types[*c as usize].size, &self.allocations);
                self.element_reference(data, *pos)
            }
            Parts::Array(_) => {
                vector::vector_next(data, pos, 4, &self.allocations);
                let r = self.store(data).get_u32_raw(data.rec, data.pos);
                self.db_ref(data, *pos, r)
            }
            Parts::Ordered(_, _) => {
                vector::vector_next(data, pos, 4, &self.allocations);
                if *pos == i32::MAX {
                    return DbRef {
                        store_nr: data.store_nr,
                        rec: 0,
                        pos: 0,
                    };
                }
                let r = self.store(data).get_u32_raw(data.rec, data.pos);
                DbRef {
                    store_nr: data.store_nr,
                    rec: self.store(data).get_u32_raw(r, *pos as u32),
                    pos: 8,
                }
            }
            Parts::Index(_, _) => {
                // The cursor is the RECORD, never a slot: a walk survives removals by key.
                let n = if *pos == i32::MAX {
                    btree::first_record(&self.bt_hints, data, &self.allocations)
                } else {
                    btree::next_record(
                        &self.bt_hints,
                        data,
                        &self.allocations,
                        self.keys(db),
                        *pos as u32,
                    )
                };
                if n == 0 {
                    return DbRef {
                        store_nr: data.store_nr,
                        rec: 0,
                        pos: 0,
                    };
                }
                *pos = n as i32;
                DbRef {
                    store_nr: data.store_nr,
                    rec: n,
                    pos: 8,
                }
            }
            Parts::Base
            | Parts::Struct(_)
            | Parts::Enum(_)
            | Parts::EnumValue(_, _)
            | Parts::Byte(_, _)
            | Parts::Short(_, _)
            | Parts::ShortRaw(_, _)
            | Parts::Int(_, _)
            | Parts::IntRaw(_, _)
            | Parts::DbRef
            | Parts::ChildRec(_)
            | Parts::Hash(_, _)
            | Parts::Radix(_, _)
            | Parts::Trie(_, _) => panic!(
                "Undefined iterate on non-collection type: {} (db={})",
                self.types[db as usize].name, db
            ),
        }
    }

    pub(super) fn db_ref(&self, data: &DbRef, pos: i32, r: u32) -> DbRef {
        DbRef {
            store_nr: data.store_nr,
            rec: if pos == i32::MAX {
                0
            } else {
                self.store(data).get_u32_raw(r, pos as u32)
            },
            pos: 8,
        }
    }

    #[must_use]
    pub fn element_reference(&self, data: &DbRef, pos: i32) -> DbRef {
        DbRef {
            store_nr: data.store_nr,
            rec: if pos == i32::MAX {
                0
            } else {
                self.store(data).get_u32_raw(data.rec, data.pos)
            },
            pos: pos as u32,
        }
    }

    /// Insert-or-replace a value into a keyed collection
    /// (`hash`/`sorted`/`index`), keyed by `value`'s own key field(s).  This
    /// is the runtime of `coll[k] = value`: if a record with `value`'s key
    /// already exists it is removed first (so the key stays unique — dedup),
    /// then `value` is deep-copied into a fresh record and linked in.  Works
    /// uniformly for a LOCAL, struct FIELD, or `&`-param collection because
    /// `coll` is just the resolved collection ref at runtime.  Mirrors the
    /// `OpNewRecord` + `OpCopyRecord` + `OpFinishRecord` append sequence (so it
    /// shares its deep-copy + linking machinery) plus a preceding remove.
    /// `free_source` frees `value`'s store after the copy when it is a caller
    /// temp (the `0x8000` bit, as in `copy_record`).
    ///
    /// loft#1716 (`@FR-Col-Assign`) — `sub` is the SUBSCRIPT's key: the copy is placed under it and
    /// its key fields are written to it, so `c[k] = v` reads back as `c[k]` whatever `v`'s own
    /// key said.  A value that may live inside the collection (`s[5] = s[30]`) is snapshotted
    /// first: the removal and the insert below move and grow that storage.  An empty `sub`
    /// keeps the value's own key.
    ///
    /// @C68 — `c[k] = v` replaces the record under `k`: a keyed collection never holds two.
    pub fn set_keyed(
        &mut self,
        coll: &DbRef,
        value: &DbRef,
        db: u16,
        sub: &[Content],
        free_source: bool,
    ) {
        // A link to a member of an absent record names no collection: there is nothing to file into.
        if coll.is_null() || coll.store_nr == u16::MAX {
            return;
        }
        let full = !sub.is_empty() && sub.len() == self.types[db as usize].keys.len();
        // @FR-Col-Assign, @FR-Col-Remove — an absent value leaves the place reading null, as
        // `c[k] = null` does: the record under the subscript is removed (loft#2470).  Without a
        // full subscript there is no place to name, so nothing is stored.
        if value.is_null() || value.store_nr == u16::MAX {
            if full {
                let existing = self.find(coll, db, sub);
                if existing.rec != 0 {
                    self.remove_owned(coll, &existing, db);
                }
            }
            return;
        }
        let snapshot = if full && value.store_nr == coll.store_nr {
            let content_tp = self.content(db);
            let size = u32::from(self.size(content_tp));
            let tmp = self.database(size);
            self.copy_block(value, &tmp, size);
            self.copy_claims(value, &tmp, content_tp);
            Some(tmp)
        } else {
            None
        };
        let source = snapshot.unwrap_or(*value);
        self.insert_keyed_copy_at(coll, &source, db, coll, db, u16::MAX, full.then_some(sub));
        if let Some(tmp) = snapshot {
            self.free(&tmp);
        }
        if free_source
            && value.store_nr != coll.store_nr
            // Sentinel guard: the `allocations[..]` prechecks below index by store_nr, so a null
            // source must short-circuit here (the eventual `free` is already sentinel-safe).
            && value.store_nr != u16::MAX
            && !self.is_stack_store(value.store_nr)
            && self.allocations[value.store_nr as usize].live
            && !self.allocations[value.store_nr as usize].is_locked()
        {
            self.free(value);
        }
    }

    /// Place a deep COPY of `value` into the keyed collection `coll` (type `db`), keyed by
    /// `value`'s own key fields, replacing any record already under that key.
    ///
    /// `(parent, parent_tp, field)` name the collection the way [`Self::record_finish`] wants
    /// it — the owning struct ref, its type, and the field index — because that is what
    /// decides whether the record reaches the rest of a linked collection group: the sibling
    /// walk is keyed on the FIELD, and `field == u16::MAX` means "the parent IS the
    /// collection", which is a lone collection with no siblings to maintain.
    ///
    /// Shared by both bulk fill and `coll[k] = v` so linked collection groups
    /// maintain every sibling view identically (loft#1159).
    pub(crate) fn insert_keyed_copy(
        &mut self,
        coll: &DbRef,
        value: &DbRef,
        db: u16,
        parent: &DbRef,
        parent_tp: u16,
        field: u16,
    ) {
        self.insert_keyed_copy_at(coll, value, db, parent, parent_tp, field, None);
    }

    /// [`Self::insert_keyed_copy`] under the key `sub` when one is given (loft#1716), written
    /// into the copy's key fields before it is linked.
    #[allow(clippy::too_many_arguments)]
    fn insert_keyed_copy_at(
        &mut self,
        coll: &DbRef,
        value: &DbRef,
        db: u16,
        parent: &DbRef,
        parent_tp: u16,
        field: u16,
        sub: Option<&[Content]>,
    ) {
        let content_tp = match self.types[db as usize].parts {
            Parts::Hash(c, _)
            | Parts::Sorted(c, _)
            | Parts::Index(c, _)
            | Parts::Ordered(c, _)
            | Parts::Radix(c, _)
            | Parts::Trie(c, _) => c,
            _ => return,
        };
        let keys = self.types[db as usize].keys.clone();
        let key = match sub {
            Some(k) => k.to_vec(),
            None => keys::get_key(value, &self.allocations, &keys),
        };
        // `@FR-I-Snapshot` — `Hash` and `Trie` displace any existing record under `key` inside
        // `record_finish` (`insert_record`) and update live snapshot walks via
        // `replace_in_scratches`; removing first would zero the snapshot entry via
        // `forget_in_scratches`.
        if !matches!(
            self.types[db as usize].parts,
            Parts::Hash(..) | Parts::Trie(..)
        ) {
            let existing = self.find(coll, db, &key);
            if existing.rec != 0 {
                // `(Col-Assign)`: a record already under the key is REPLACED, which is a removal
                // (@FR-Col-Remove) — so it takes the one removal home, which unlinks and releases
                // in the order each kind needs.  Its own copy released the record's claims before
                // unlinking it: for a hash with a TEXT key that freed the key the unlink hashes, the
                // bucket search missed, and the old record stayed in the table beside the new one
                // (`len` 2 after two writes under one key, on both backends, depending on the
                // seed).
                self.remove_owned(coll, &existing, db);
            }
        }
        // insert: claim a fresh record, deep-copy `value` into it, link by key.
        let new = self.record_new(parent, parent_tp, field);
        let size = u32::from(self.size(content_tp));
        self.copy_block(value, &new, size);
        self.copy_claims(value, &new, content_tp);
        if let Some(k) = sub {
            keys::set_key(&new, &mut self.allocations, &keys, k);
        }
        self.record_finish(parent, &new, parent_tp, field);
        // LOFT_LOG=copy_check: warn if the keyed deep copy changed any nested
        // collection length (checked ahead of the source-free below).  Read the
        // entry as filed: an inline table freed the staged `new` (`(Col-Inline)`).
        if self.copy_check_enabled() {
            let filed = self.filed(&new);
            self.report_copy_mismatches(value, &filed, content_tp, "set_keyed");
        }
    }

    /// `@FR-R-InPlaceLiteral`'s keyed clause, the first half: what [`Self::set_keyed`] does
    /// before it copies — the record already under `sub` taken out, a fresh record claimed in
    /// `coll`'s store — answering that record for the caller to write a literal's fields into.
    /// [`Self::keyed_place_finish`] writes the key and links it.  `sub` must carry every key
    /// part (the caller's subscript), as `set_keyed`'s `full` case.
    pub fn keyed_place_begin(&mut self, coll: &DbRef, db: u16, sub: &[Content]) -> DbRef {
        if !matches!(
            self.types[db as usize].parts,
            Parts::Hash(..) | Parts::Trie(..)
        ) {
            let existing = self.find(coll, db, sub);
            if existing.rec != 0 {
                self.remove_owned(coll, &existing, db);
            }
        }
        self.record_new(coll, db, u16::MAX)
    }

    /// `@FR-R-KeyedEntry`'s subscript clause: the entry `coll[sub…] = T{…}` writes its fields
    /// into, for a hash whose key is one to four `integer` / `long` parts and whose element
    /// owns no heap — the one already under `sub`, or a fresh one filed under it, with every
    /// key part written.  What [`Self::keyed_place_begin`] … [`Self::keyed_place_finish`] do
    /// in two probes, a removal and a claim, in one probe: on a repeated key the overwrite IS
    /// the replace (`@FR-Col-Insert`), because the element releases nothing.
    ///
    /// The caller writes the literal's fields and then the subscript's key parts, so the key
    /// the entry carries is the subscript's, as `keyed_place_finish`'s `set_key` leaves it.
    /// Where the one-walk form cannot serve (no table yet, a sorted snapshot of `coll` live)
    /// the entry is claimed, keyed and linked through the general path before its fields are
    /// written: a hash places an entry by its key alone.
    ///
    /// # Panics
    /// Under `LOFT_KEYED_VERIFY=1`, when a lookup of `sub` answers another entry than the one
    /// the one-probe walk answered.
    pub fn keyed_entry_ints(&mut self, coll: &DbRef, db: u16, sub: &[i64]) -> DbRef {
        if !self.live_scratches.iter().any(|(source, _)| source == coll)
            && let Some(rec) = crate::hash::entry_ints(
                coll,
                &mut self.allocations,
                &self.types[db as usize].keys,
                sub,
                coll.rec,
            )
        {
            if keys::keyed_verify() {
                let key: Vec<Content> = sub.iter().map(|v| Content::Long(*v)).collect();
                let found = self.find(coll, db, &key);
                assert!(
                    (found.rec, found.pos) == (rec.rec, rec.pos),
                    "LOFT_KEYED_VERIFY: key {sub:?} answers {found:?} where the entry is {rec:?}"
                );
            }
            return rec;
        }
        let key: Vec<Content> = sub.iter().map(|v| Content::Long(*v)).collect();
        let new = self.keyed_place_begin(coll, db, &key);
        self.keyed_place_finish(coll, &new, db, &key);
        self.filed(&new)
    }

    /// The second half of [`Self::keyed_place_begin`]: the subscript's key written into the
    /// record and the record linked by it — the tail of `insert_keyed_copy_at`.
    pub fn keyed_place_finish(&mut self, coll: &DbRef, new: &DbRef, db: u16, sub: &[Content]) {
        let keys = self.types[db as usize].keys.clone();
        keys::set_key(new, &mut self.allocations, &keys, sub);
        self.record_finish(coll, new, db, u16::MAX);
    }

    /// loft#1159 — fill the keyed collection `dest` with a deep COPY of every record the
    /// plain vector `src` holds, keyed by each record's own key fields.
    ///
    /// This is the bulk sibling of [`Self::set_keyed`], and it exists because the two ways of
    /// naming the same records did not mean the same thing.  A vector LITERAL in a keyed
    /// position (`h.a = [E{…}, E{…}]`) is parsed into per-element construction that inserts
    /// each record by key; a vector VALUE (`h.a = rows()`, `h.a += rows()`) is one expression
    /// of type `vector<E>`, and there was no route from it to the same inserts.  `=` reached
    /// `OpReplaceKeyed`, which hands the source to `copy_claims` under the DESTINATION's type
    /// and so walks a vector's storage as if it were a hash / index / trie — `sorted` alone
    /// survived that, because a sorted's own storage IS a sequential vector.  `+=` reached
    /// nothing at all and the statement was discarded.
    ///
    /// `raw_tp`'s `0x8000` bit frees the source store after the copy, exactly as it does for
    /// `OpReplaceKeyed` and `OpSetKeyed`: a fresh-storage right-hand side (`rows()`) is a
    /// temporary nobody else names.  The decode lives here, not in the two op bodies, so the
    /// interpreter and the native generator cannot drift on it.
    ///
    /// The element addressing follows `is_linked` on the element TYPE, which is the same
    /// question `index_group_records` asks and is a property of the type across the whole
    /// program: a record-backed vector holds 4-byte record ids, a plain one holds its records
    /// inline.  Reading the wrong one is how a length that disagrees with its own lookups gets
    /// built, which is the state this replaces.
    pub fn fill_keyed_from_vector(
        &mut self,
        parent: &DbRef,
        src: &DbRef,
        raw_tp: u16,
        parent_tp: u16,
        field: u16,
    ) {
        let free_source = raw_tp & 0x8000 != 0;
        let tp = raw_tp & 0x7FFF;
        let keyed_source = parent_tp & crate::database::FILL_KEYED_SOURCE != 0;
        let parent_tp = parent_tp & !crate::database::FILL_KEYED_SOURCE;
        if (tp as usize) >= self.types.len() || src.is_null() || src.store_nr == u16::MAX {
            return;
        }
        // `field == u16::MAX` means the parent IS the collection — the convention
        // `record_finish` and `record_new` already use for a lone collection.
        let dest = self.field_ref(parent, parent_tp, field);
        let dest = &dest;
        let content_tp = self.content(tp);
        if content_tp == u16::MAX {
            return;
        }
        let linked = self.is_linked(content_tp);
        let width = if linked {
            4
        } else {
            u32::from(self.size(content_tp))
        };
        // Resolve every element BEFORE inserting any of them.  An insert may grow the
        // destination store, and when source and destination share one store a half-walked
        // source is exactly the read that answers with another record's bytes.
        // A keyed source (`FILL_KEYED_SOURCE`) has the destination's own type, and the kinds
        // whose storage is no sequential slot list are listed by the module that owns their
        // layout, in the order a walk of them gives.  A `sorted` holds its elements in a
        // vector and an `ordered` in a slot list, which the loop below reads as it stands.
        let listed = if keyed_source {
            let rec_refs = |recs: Vec<u32>| -> Vec<DbRef> {
                recs.into_iter()
                    .map(|rec| DbRef {
                        store_nr: src.store_nr,
                        rec,
                        pos: RECORD_PAYLOAD,
                    })
                    .collect()
            };
            match self.types[tp as usize].parts {
                Parts::Hash(_, _) => {
                    Some(hash::records_sorted(src, &self.allocations, self.keys(tp)))
                }
                Parts::Index(..) => Some(rec_refs(btree::records(src, &self.allocations))),
                Parts::Radix(_, _) => {
                    Some(rec_refs(crate::radix_db::records(src, &self.allocations)))
                }
                Parts::Trie(_, _) => {
                    Some(rec_refs(crate::trie_db::records(src, &self.allocations)))
                }
                _ => None,
            }
        } else {
            None
        };
        // Only a SLOT LIST has a vector's length: an `index`, `hash`, radix or trie source is
        // listed above, and reading its header as a vector's length read bytes that are no
        // length (valgrind: a conditional on uninitialised memory sizing the list).
        let (mut records, length) = if let Some(recs) = listed {
            (recs, 0)
        } else {
            let length = vector::length_vector(src, &self.allocations);
            (Vec::with_capacity(length as usize), length)
        };
        for i in 0..length {
            let slot = vector::get_vector(src, width, i64::from(i), &self.allocations);
            if slot.rec == 0 {
                continue;
            }
            if linked {
                let rec = keys::store(&slot, &self.allocations).get_u32_raw(slot.rec, slot.pos);
                // A null element has no key to be found under, so it stays in the vector and
                // out of the keyed collection — the same answer the group fill gives it.
                if rec == 0 {
                    continue;
                }
                records.push(DbRef {
                    store_nr: src.store_nr,
                    rec,
                    pos: RECORD_PAYLOAD,
                });
            } else {
                records.push(slot);
            }
        }
        // `@FR-L-Null` — a write to the collection of an absent record goes nowhere.
        if !parent.is_null() {
            for rec in &records {
                self.insert_keyed_copy(dest, rec, tp, parent, parent_tp, field);
            }
        }
        if free_source
            && src.store_nr != dest.store_nr
            // Sentinel guard: the `allocations[..]` prechecks index by store_nr.
            && src.store_nr != u16::MAX
            && !self.is_stack_store(src.store_nr)
            && self.allocations[src.store_nr as usize].live
            && !self.allocations[src.store_nr as usize].is_locked()
        {
            self.free(src);
        }
    }

    /// Replace any EXISTING record stored under `rec`'s key so the key stays
    /// unique (`coll += [entry]` on a keyed collection deduplicates).  For
    /// `hash` / `index` the records are separate store claims, so free the
    /// displaced record's nested heap, unlink it, and reclaim its slot.
    /// (`sorted` / `ordered` collections deduplicate inside `*_finish`, and
    /// `insert_record` releases what an `ordered` slot displaced.)
    ///
    /// `secondary` distinguishes a PRIMARY keyed collection (this index OWNS its
    /// records) from a SECONDARY index auto-maintained for a sibling field via
    /// `Field.other_indexes` (the "two views share records" pattern — a
    /// `vector<T>` + `hash<T[k]>` in one struct).  A secondary index must only
    /// UNLINK the stale key→record mapping; the displaced record is still held
    /// by the primary collection (the vector), so freeing it here would corrupt
    /// that collection.  This is the `other_indexes` analogue of the
    /// `keyed_field_is_linked` update-only path in `OpSetKeyed`.
    ///
    /// @C68 — a keyed `+=` displaces the record already filed under its key.
    pub(crate) fn dedup_keyed(
        &mut self,
        data: &DbRef,
        rec: &DbRef,
        db: u16,
        content_tp: u16,
        secondary: bool,
    ) -> Option<DbRef> {
        let key = keys::get_key(rec, &self.allocations, &self.types[db as usize].keys);
        let existing = self.find(data, db, &key);
        // @PLN135 arc H — two entries of the same hash now share a chunk RECORD, so
        // "is this the same entry" is `(rec, pos)`, not `rec` alone.  Comparing only
        // the record number would read a neighbouring slot in the same chunk as the
        // entry being inserted and skip the dedup.
        if existing.rec != 0 && (existing.rec, existing.pos) != (rec.rec, rec.pos) {
            self.displace_keyed(data, &existing, db, content_tp, secondary);
            return Some(existing);
        }
        None
    }

    /// `@FR-H-Removed` — release a hash entry that has left its table, by a removal or by an
    /// insert that displaced it, the one way for both: an entry the table's arena owns goes
    /// back to the arena; an entry with a record of its own (a table that borrows its records)
    /// goes through the store's own removal, which leaves the mark a stored reference to it
    /// reads as null.  Sending every entry to the arena is wrong: the arena declines a record
    /// it does not own, so a reference would keep reading the displaced entry — its texts
    /// freed, its numbers left — and its position could be claimed again.
    pub(crate) fn release_hash_entry(
        &mut self,
        data: &DbRef,
        entry: &DbRef,
        slot: u32,
        content: u16,
    ) {
        if self.hash_owns_entries(data) {
            self.remove_claims(entry, content);
            self.free_hash_entry(data, entry, slot);
        } else {
            let elem = DbRef {
                store_nr: entry.store_nr,
                rec: entry.rec,
                pos: RECORD_PAYLOAD,
            };
            self.remove_claims(&elem, content);
            self.store_mut(data).delete(entry.rec);
        }
    }

    /// Release a hash entry the unlink just named: through the bucket value it answered
    /// where there is one, and by looking the entry up (`hash::free_entry`) where the table
    /// did not hold it — which keeps an entry that was allocated but never filed from
    /// leaking, as before.
    pub(crate) fn free_hash_entry(&mut self, data: &DbRef, rec: &DbRef, slot: u32) {
        if slot == 0 {
            hash::free_entry(data, rec, &mut self.allocations);
        } else {
            hash::free_slot(data, slot, &mut self.allocations);
        }
    }

    /// Take `existing` out of the collection for the insert that displaces it — the
    /// second half of [`Self::dedup_keyed`], for an insert that found its duplicate on
    /// its own walk (`hash::probe_for_insert`, `btree::add`) and so never looked it up.
    ///
    /// Unlink first, then release: see [`Self::remove_owned`] for why that order is
    /// load-bearing.  A `secondary` index only unlinks — the primary still holds the
    /// record.
    pub(crate) fn displace_keyed(
        &mut self,
        data: &DbRef,
        existing: &DbRef,
        db: u16,
        content_tp: u16,
        secondary: bool,
    ) {
        let slot = self.unlink_inner(data, existing, db, false);
        if !secondary {
            if matches!(self.types[db as usize].parts, Parts::Hash(_, _)) {
                self.release_hash_entry(data, existing, slot, content_tp);
            } else {
                self.remove_claims(existing, content_tp);
                self.store_mut(data).delete(existing.rec);
            }
        }
    }

    /// Remove `rec` from the collection **and release what it owned** — the
    /// form a user-level removal (`c[key] = null`, `e#remove`) needs.
    ///
    /// [`Stores::remove`] deliberately only UNLINKS, because a SECONDARY index
    /// (a sibling field's `other_indexes`) shares its records with the primary
    /// collection and must never free them — the same split
    /// [`Stores::dedup_keyed`] makes when a new insert displaces an existing
    /// key. Nothing paired the unlink with a free on the removal side, so every
    /// removal leaked: with a constant population of 300 records, six
    /// insert-then-remove-all cycles grew claimed bytes 0.10 → 0.56 MB, and
    /// re-inserting after removing everything grew the store instead of reusing
    /// it. A long-lived store therefore grew without bound, and no compaction
    /// could have reclaimed it — the blocks were still marked LIVE.
    ///
    /// Order matters: the claims are read out of the record's own fields, so
    /// they must be released before the record is unlinked (a vector element is
    /// shifted over by its successor) and before its block is freed.
    /// Does the hash at `data` allocate its own entries, or only borrow records a
    /// sibling collection holds?  False for an uninitialised table, which has
    /// nothing to free either way.
    fn hash_owns_entries(&self, data: &DbRef) -> bool {
        let store = self.store(data);
        let claim = store.get_u32_raw(data.rec, data.pos);
        claim != 0 && hash::owns_entries(store, claim)
    }

    /// @FR-Col-Remove's by-RECORD form — "delete one element" AND release what it owned.
    /// [`Stores::remove_vector_at`] is the by-INDEX twin; [`Stores::remove`] below is the
    /// UNLINK half both of them share, and is deliberately not this.
    pub fn remove_owned(&mut self, data: &DbRef, rec: &DbRef, db: u16) {
        let (content, own_block, is_hash) = match &self.types[db as usize].parts {
            Parts::Vector(c) | Parts::Array(c) | Parts::Sorted(c, _) => (*c, false, false),
            Parts::Hash(c, _) => (*c, true, true),
            Parts::Ordered(c, _) | Parts::Radix(c, _) | Parts::Trie(c, _) | Parts::Index(c, _) => {
                (*c, true, false)
            }
            // Not a collection: `remove` panics on these, and it stays the one
            // place that decides so.
            _ => {
                self.remove(data, rec, db);
                return;
            }
        };
        // Whether the element has a store block of its OWN, or lives inline in
        // the container: `Ordered`, `Hash`, `Radix`, `Trie`, and `Index` elements
        // own separate records and are deleted once their claims are released
        // (loft#719).  `Array` is excluded because it removes by index rather than
        // by key.
        let rec_nr = rec.rec;
        if own_block {
            // Unlink BEFORE releasing the claims, which is the order
            // `dedup_keyed` uses and it is load-bearing: the unlink finds the
            // element by its own KEY (a hash re-hashes it, an index descends with
            // it — nothing points back, @C145), and `remove_claims` frees a text
            // key.  Free first and the unlink finds nothing: the collection keeps
            // naming a freed element.
            let slot = self.unlink(data, rec, db);
            // Walk the element's owned children from the RECORD's payload
            // start, not from the position the caller navigated with (loft#718).
            //
            // A field position in `content` is an offset within the element
            // record, so it is only meaningful against that record's payload —
            // byte 8, past the size header.  Most callers already hold such a
            // `DbRef` (a key lookup does), but a reference positioned anywhere
            // else inside the record walks every field from the wrong base: a
            // text field read past the record end and corrupts the free tree.
            //
            // `own_block` is exactly the set whose elements HAVE their own
            // record, so the payload start is the right answer for all of them
            // rather than a per-kind adjustment.
            //
            // A HASH entry is a slot in a chunked arena, not a record of its own:
            // its payload starts at the slot offset the caller already holds, and
            // normalising to byte 8 would walk the CHUNK's first slot instead.  Its
            // storage returns to the arena rather than to `Store::delete` (which
            // would hand the whole chunk to the free tree).
            //
            // A hash in a LINKED GROUP has no arena — its entries are one record
            // each, so its siblings can name them by record id (loft#901) — and
            // `owns_entries` is false, so when removal is spelled through this
            // member it falls through to the per-record `remove_claims` + `delete`
            // path below.
            if is_hash && self.hash_owns_entries(data) {
                self.remove_claims(rec, content);
                self.free_hash_entry(data, rec, slot);
                return;
            }
            let elem = DbRef {
                store_nr: rec.store_nr,
                rec: rec_nr,
                pos: RECORD_PAYLOAD,
            };
            self.remove_claims(&elem, content);
            self.store_mut(data).delete(rec_nr);
        } else {
            // Inline element: its successor is about to be shifted on top of
            // it, so the claims have to be read out while the fields are still
            // its own.
            self.remove_claims(rec, content);
            self.remove(data, rec, db);
        }
    }

    /// Remove the element at `index` from a vector-shaped container **and
    /// release what it owned** — the by-INDEX form, which is how a loop cursor
    /// (`e#remove`) and `v.remove(i)` both reach an element.
    ///
    /// [`Stores::remove_owned`] is the by-RECORD form a key lookup reaches; this
    /// is its twin for the containers that are addressed by position.
    ///
    /// `elem_tp` is the ELEMENT type, and its `linked` flag is the schema's own
    /// answer to which of the two layouts the container has:
    ///
    /// * not linked — a `vector`/`sorted` holds its elements INLINE, so a slot is
    ///   as wide as an element and there is no separate record to free.  What the
    ///   element OWNED is still its own — a `text`, a nested collection, a child
    ///   struct all live in records of their own — and the slot going away does
    ///   not release them, so the claims are walked here before the shift
    ///   overwrites the bytes that name them (loft#1402);
    /// * linked — an `array`/`ordered` (what a `vector`/`sorted` becomes as soon
    ///   as any keyed collection over the element type exists) holds 4-byte
    ///   record ids, so a slot is FOUR bytes and the record each one names is the
    ///   element's own.
    ///
    /// Handing the element's width to [`vector::remove_vector`] for the linked
    /// layout shifted a span several slots long, so removing one element removed
    /// its neighbour with it — and nothing freed the record (loft#903).
    ///
    /// @FR-Col-Remove — one of the two homes for "delete one element": this is the
    /// by-INDEX form (`v.remove(i)`, `e#remove`), [`Stores::remove_owned`] the by-RECORD
    /// one (`c[key] = null`).  Both owe the same two things, and both now do them: the
    /// container is UNLINKED (@FR-Col-RemoveDense renumbers it) and what the element OWNED
    /// is released, at either layout.
    ///
    /// The inline layout could not do the second until loft#1401: a `??`-discharged binding
    /// stayed a live view of the removed element, so releasing its children emptied a value
    /// the program was still reading (`445-generic-tree-walk` is the cell that showed it).
    /// Now such a binding materialises, and the release is safe.
    /// `@FR-R-Compact` — keep the elements at `[lo, hi)`, in place: the others are released
    /// where they stand (their owned heap, and for a linked element type its record), the
    /// kept run is moved to the front as one block, and the length is set to `hi - lo`.
    ///
    /// The range must already be in bounds — `0 <= lo <= hi <= len` — because the rewrite
    /// that emits this guards it and runs the written-out loop for any other range (a
    /// `?`-discharged read past the end pads with defaults, which this never does); a call
    /// outside those bounds does nothing, so a wrong guard leaves the vector as it was rather
    /// than a shape the program never had.
    ///
    /// `@FR-H-Removed` — keeping `[0, 0)` is also the release a clear of a linked vector owes
    /// before its length reset (`Parser::linked_clear_release`): each record reaches
    /// [`Store::delete`], which leaves the mark a stored reference reads as null.
    pub fn keep_vector_range(&mut self, data: &DbRef, elem_tp: u16, lo: i64, hi: i64) {
        if data.is_null() || data.rec == 0 || lo < 0 || hi < lo {
            return;
        }
        // An absent vector (`DbRef::ABSENT_REC` in its slot) holds no elements to keep.
        let vec_rec = self.store(data).collection_rec(data.rec, data.pos);
        if vec_rec == 0 {
            return;
        }
        let len = self.store(data).get_u32_raw(vec_rec, 4);
        let (Ok(lo), Ok(hi)) = (u32::try_from(lo), u32::try_from(hi)) else {
            return;
        };
        if hi > len {
            return;
        }
        let linked = self.is_linked(elem_tp);
        let slot = if linked {
            4
        } else {
            u32::from(self.size(elem_tp))
        };
        // Release what the dropped elements own, front and back, before anything moves.
        let owns = linked || self.owns_heap(elem_tp);
        if owns {
            for i in (0..lo).chain(hi..len) {
                if linked {
                    let rec = self.store(data).get_u32_raw(vec_rec, 8 + i * 4);
                    if rec != 0 {
                        let elem = DbRef {
                            store_nr: data.store_nr,
                            rec,
                            pos: RECORD_PAYLOAD,
                        };
                        self.remove_claims(&elem, elem_tp);
                        self.store_mut(data).delete(rec);
                    }
                } else {
                    let elem = DbRef {
                        store_nr: data.store_nr,
                        rec: vec_rec,
                        pos: 8 + i * slot,
                    };
                    self.remove_claims(&elem, elem_tp);
                }
            }
        }
        let kept = hi - lo;
        let store = self.store_mut(data);
        if lo > 0 && kept > 0 {
            store.copy_block(
                vec_rec,
                (8 + lo * slot) as isize,
                vec_rec,
                8,
                (kept * slot) as isize,
            );
        }
        store.set_u32_raw(vec_rec, 4, kept);
        crate::walks::keep_range(data, i64::from(lo), i64::from(kept), &mut self.allocations);
    }

    /// `@FR-R-Compact`'s prepend form — `g`'s elements put in front of `data`'s, in `data`'s
    /// own record.  They are appended as [`Self::vector_add`] appends them (copied, with what
    /// they own, whichever store `g` lives in, `g` being `data` itself included), then the
    /// record's element bytes are rotated so they stand first.  A rotation moves each
    /// element's bytes whole, its owned records' numbers among them, so nothing is claimed
    /// or released by it.
    ///
    /// `false`, having done nothing, for a null or absent vector or a linked element type
    /// (whose slots are record ids a group shares): the rewrite that emits this keeps the
    /// written-out statements for that case.
    pub fn prepend_vector(&mut self, data: &DbRef, g: &DbRef, elem_tp: u16) -> bool {
        if data.is_null()
            || data.rec == 0
            || data.pos == 0
            || self.is_linked(elem_tp)
            || self.store(data).get_u32_raw(data.rec, data.pos) == DbRef::ABSENT_REC
        {
            return false;
        }
        let before = vector::length_vector(data, &self.allocations);
        self.vector_add(data, g, elem_tp);
        let after = vector::length_vector(data, &self.allocations);
        if before == 0 || after <= before {
            return true;
        }
        let size = usize::from(self.size(elem_tp));
        let vec_rec = self.store(data).collection_rec(data.rec, data.pos);
        let store = self.store_mut(data);
        // SAFETY: the vector's record holds `after` elements of `size` bytes from byte 8 —
        // the layout `vector_add` just wrote.
        let elements = unsafe {
            std::slice::from_raw_parts_mut(
                store.ptr.add(vec_rec as usize * 8 + 8),
                after as usize * size,
            )
        };
        elements.rotate_right((after - before) as usize * size);
        crate::walks::inserted(
            data,
            0,
            i64::from(after - before),
            size as u32,
            &mut self.allocations,
        );
        true
    }

    pub fn remove_vector_at(&mut self, data: &DbRef, elem_tp: u16, index: i64) -> bool {
        // `@FR-H-WriteLocked-Whole`: a locked vector removes nothing, refused WHOLE (a production run
        // logs it and continues), so the answer is `false` and a walk that asked moves on past
        // the element still there instead of revisiting it.
        if data.rec != 0 && self.store(data).is_locked() {
            self.store(data).refuse_locked_write(data.rec, data.pos);
            return false;
        }
        if !self.is_linked(elem_tp) {
            let size = u32::from(self.size(elem_tp));
            // Release before the shift: an inline element IS the slot, so once
            // `remove_vector` has moved its successors down there is nothing left to
            // read the claims out of.  The linked branch below can unlink first only
            // because the record it names survives the unlink.
            //
            // `get_vector` is the same index→element map `remove_vector` walks, and it
            // answers `rec == 0` for exactly the indices that one removes nothing for —
            // a null container, `i64::MIN`, and out of range after the same negative
            // normalisation — so the guard and the removal cannot disagree about which
            // indices name an element.
            let elem = vector::get_vector(data, size, index, &self.allocations);
            if elem.rec != 0 {
                self.remove_claims(&elem, elem_tp);
            }
            return vector::remove_vector(data, size, index, &mut self.allocations);
        }
        // `get_vector` again, for the reason the inline branch above gives: it is the same
        // index -> element map `remove_vector` walks, so the guard and the removal cannot
        // disagree about which indices name an element.  At this layout the slot it answers
        // holds a 4-byte record id rather than the element, so the id is read off it.
        //
        // @FR-H-Index — reading the slot by hand here instead cost exactly that rule
        // (loft#1669): the hand-rolled guard opened `if index < 0 { return false }`, so a
        // NEGATIVE index was refused at this layout while the inline one counted it from the
        // end.  `v.remove(-1)` therefore removed the last element or nothing at all depending
        // on whether any keyed collection over the element type existed — a schema property
        // the author never spells at the call site — silently, on both backends.
        let slot = vector::get_vector(data, 4, index, &self.allocations);
        if slot.rec == 0 {
            return false;
        }
        let rec = self.store(data).get_u32_raw(slot.rec, slot.pos);
        // Unlink first, release the record's claims second, delete it last — the
        // order [`Stores::remove_owned`] uses, and for the same reason: the walk
        // reads the record's own fields, so nothing may have freed them yet.
        let shifted = vector::remove_vector(data, 4, index, &mut self.allocations);
        if rec != 0 {
            let elem = DbRef {
                store_nr: data.store_nr,
                rec,
                pos: RECORD_PAYLOAD,
            };
            self.remove_claims(&elem, elem_tp);
            self.store_mut(data).delete(rec);
        }
        shifted
    }

    /**
    Remove a specific record from a structure.

    UNLINK only — see [`Stores::remove_owned`] for the user-level form that also
    releases the record's heap.

    @FR-Col-RemoveKeyed for the five keyed kinds — removal is BY KEY and renumbers nothing,
    so every other key stays reachable; @FR-Col-RemoveDense for the two by-value ones, where
    the shift below is what keeps the container dense.
    # Panics
    When not in a structure.
    */
    pub fn remove(&mut self, data: &DbRef, rec: &DbRef, db: u16) {
        self.unlink(data, rec, db);
    }

    /// [`Self::remove`], answering what a `hash` unlink learned on its way: the bucket
    /// value that named the entry (0 for every other kind, and for an entry the table did
    /// not hold).  The two callers that go on to RELEASE the entry hand it to
    /// `hash::free_slot`, which otherwise scans the arena's directory to find it again.
    fn unlink(&mut self, data: &DbRef, rec: &DbRef, db: u16) -> u32 {
        self.unlink_inner(data, rec, db, true)
    }

    fn unlink_inner(&mut self, data: &DbRef, rec: &DbRef, db: u16, forget_scratch: bool) -> u32 {
        // The KIND and its content id are all this reads of the type row.  Cloning the
        // row's `Parts` — a `Hash`'s key list with it — and then the key descriptors again
        // for the call below was three allocations per removal, a quarter of a `hash`
        // removal's instructions (`bench/portal/analysis/keyed.md`, L7).  The descriptors
        // are borrowed from `self.types` beside the `&mut self.allocations` the kinds
        // write through: two fields, no copy.
        let kind = RemoveKind::of(&self.types[db as usize].parts);
        // A NULL element is in no keyed view, so it leaves none — the LEAVE half of the
        // test `link_siblings` already applies on the ENTER half, through the same home
        // (`@FR-Col-Group`).  Only the keyed kinds ask: a by-value `vector<E?>` holds its
        // null slots as elements and removes them by position like any other.
        if matches!(
            kind,
            RemoveKind::Hash | RemoveKind::Index | RemoveKind::Trie | RemoveKind::Radix
        ) && self.absent_nullable_record(self.content(db), rec)
        {
            return 0;
        }
        // A loop over a snapshot kind may be walking this collection (loft#1710).  Same-key
        // replacement (`!forget_scratch`) updates the slot via `replace_in_scratches` instead.
        if forget_scratch
            && matches!(
                kind,
                RemoveKind::Hash | RemoveKind::Trie | RemoveKind::Radix
            )
        {
            self.forget_in_scratches(data, rec);
        }
        match kind {
            // BY-VALUE: elements sit inline in the container, so the element's
            // byte position IS its index.
            RemoveKind::Inline(c) => {
                let size = u32::from(self.types[c as usize].size);
                vector::remove_vector(
                    data,
                    size,
                    i64::from((rec.pos - 8) / size),
                    &mut self.allocations,
                );
            }
            // BY-REFERENCE: the container holds 4-byte rec-ids and the element
            // lives in its own record, so `rec` is that record at its payload
            // start — `(rec.pos - 8) / size` is 0 for EVERY element, and `size`
            // is the element's width where the container's slots are 4 bytes.
            // Removing anything therefore shifted the wrong span from the wrong
            // place (loft#719).  The slot has to be looked up by the record it
            // names.
            //
            // `Array` reaches this the same way and needed the same answer
            // (loft#900): it is the promoted form of a `vector<T>` sharing its
            // records with a keyed sibling, so removing one entry of a linked
            // group through the keyed member must unlink the vector's slot too,
            // and by-value arithmetic sent every such removal to slot 0.
            RemoveKind::ByReference => {
                let vec_rec = self.store(data).get_u32_raw(data.rec, data.pos);
                if vec_rec == 0 {
                    return 0;
                }
                let len = self.store(data).get_u32_raw(vec_rec, 4);
                let slot =
                    (0..len).find(|i| self.store(data).get_u32_raw(vec_rec, 8 + i * 4) == rec.rec);
                if let Some(i) = slot {
                    vector::remove_vector(data, 4, i64::from(i), &mut self.allocations);
                }
            }
            RemoveKind::Hash => {
                return hash::remove(
                    data,
                    rec,
                    &mut self.allocations,
                    &self.types[db as usize].keys,
                );
            }
            RemoveKind::Index => {
                debug_assert_eq!(
                    rec.store_nr, data.store_nr,
                    "an index's records live in its store"
                );
                btree::remove(
                    data,
                    rec.rec,
                    &mut self.allocations,
                    &self.types[db as usize].keys,
                );
            }
            RemoveKind::Trie => {
                crate::trie_db::remove(
                    data,
                    rec,
                    &mut self.allocations,
                    &self.types[db as usize].keys,
                );
            }
            RemoveKind::Radix => {
                crate::radix_db::remove(
                    data,
                    rec,
                    &mut self.allocations,
                    &self.types[db as usize].keys,
                );
            }
            RemoveKind::NotACollection => panic!(
                "remove called on non-collection type: {} (db={})",
                self.types[db as usize].name, db
            ),
        }
        0
    }

    // Output the hash content and validate its content.
    #[allow(dead_code)]
    pub(super) fn hash_dump(&mut self, hash_ref: &DbRef, db: u16, keys: &[u16]) {
        let claim = self.store(hash_ref).get_u32_raw(hash_ref.rec, hash_ref.pos);
        let length = self.store(hash_ref).get_u32_raw(claim, 4);
        let room = self.store(hash_ref).get_i32_raw(claim, 0) as u32;
        let elms = (room - 1) * 2;
        println!(
            "dump hash length:{length} elms:{elms} {:.2}%",
            100.0 * f64::from(length) / f64::from(elms)
        );
        let mut record = DbRef {
            store_nr: hash_ref.store_nr,
            rec: 0,
            pos: 0,
        };
        let mut l = 0;
        for i in 0..elms {
            let rec = self.store(hash_ref).get_u32_raw(claim, 8 + i * 4);
            if rec != 0 {
                let mut s = String::new();
                record.rec = rec;
                self.show(&mut s, &record, db, false);
                l += 1;
                println!("{i:4}:[{rec}]{s}");
                let mut k = Vec::new();
                for f in keys {
                    k.push(self.field_content(&record, db, *f));
                }
            }
        }
        assert_eq!(length, l, "Incorrect hash length");
    }

    #[allow(dead_code)]
    pub(super) fn compare_key(
        &self,
        rec: &DbRef,
        db: u16,
        keys: &[(u16, bool)],
        key: &[Content],
    ) -> Ordering {
        for (k_nr, k) in key.iter().enumerate() {
            let mut cmp = compare(k, &self.field_content(rec, db, keys[k_nr].0));
            if !keys[k_nr].1 {
                if cmp == Ordering::Less {
                    cmp = Ordering::Greater;
                } else if cmp == Ordering::Greater {
                    cmp = Ordering::Less;
                }
            }
            if cmp != Ordering::Equal {
                return cmp;
            }
        }
        Ordering::Equal
    }
}

/// `LOFT_KEY_LIST_VERIFY=1` — `@FR-R-KeyList`'s falsifier: every cached key list is re-derived
/// from its type's parts on each read and a disagreement stops the run, naming the type.
fn key_list_verify() -> bool {
    crate::env_once!(std::env::var("LOFT_KEY_LIST_VERIFY").is_ok_and(|v| v != "0"))
}

#[cfg(test)]
mod tests {
    use crate::database::Stores;
    use crate::keys::{Content, DbRef};

    /// `find()` with a non-collection type must panic with a diagnostic message.
    #[test]
    #[should_panic(expected = "find called on non-collection type")]
    fn find_non_collection_panics() {
        let stores = Stores::new();
        let data = DbRef {
            store_nr: 0,
            rec: 0,
            pos: 0,
        };
        let _ = stores.find(&data, 0, &[Content::Long(0)]);
    }

    /// `remove()` with a non-collection type must panic with a diagnostic message.
    #[test]
    #[should_panic(expected = "remove called on non-collection type")]
    fn remove_non_collection_panics() {
        let mut stores = Stores::new();
        let data = DbRef {
            store_nr: 0,
            rec: 0,
            pos: 0,
        };
        let rec = DbRef {
            store_nr: 0,
            rec: 0,
            pos: 0,
        };
        stores.remove(&data, &rec, 0);
    }
}
