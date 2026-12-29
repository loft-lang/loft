// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, the name index

//! [`DefIndex`]: a name to every definition bound under it, one per source, with the memo that
//! answers the literal names the passes ask for again and again without hashing.

use super::STD_SOURCE;

/// [`Data`]'s definition index: a NAME → every definition bound under it, one per source.
///
/// Keyed by the name alone, so a lookup hashes once and reads the bound sources off a
/// short inline list.  `def_nr` asks for the current source and falls back to the stdlib,
/// and under a `(name, source)` key that fallback was a second hash and probe for every
/// stdlib name a program uses — 1.7 M lookups per compile of the large front-end corpus,
/// 8 % of its instructions (@PLN166 B6).  Most names are bound in exactly one source;
/// `rest` allocates only for a name an import aliases into a second one.
pub(crate) struct DefIndex {
    by_name: crate::fxhash::FxHashMap<String, DefSources>,
    /// Bumped by every mutation; a remembered answer is valid only under the generation
    /// it was read in, which invalidates the whole memo in O(1).
    generation: u32,
    /// The answers `get_or_std` gave last, direct-mapped by the asked name's ADDRESS.
    /// The passes after the parse ask for the same literal names once per node they
    /// visit (`data.def_nr("OpCopyRecord")` — 163 distinct literals over 795 sites, 1.2 M
    /// of the 1.7 M lookups per compile), and by then the index does not change again, so an
    /// address-keyed memo answers without hashing or probing.  A slot keeps the name's
    /// bytes and compares them on a hit, so a heap buffer freed and reused at the same
    /// address with other contents cannot be mistaken for the name it held.
    remembered: Box<[Slot]>,
}

impl Clone for DefIndex {
    /// A clone starts with a cold memo: the slots are per-index scratch, never state.
    fn clone(&self) -> Self {
        DefIndex {
            by_name: self.by_name.clone(),
            generation: self.generation,
            remembered: Self::empty_memo(),
        }
    }
}

/// One remembered answer of [`DefIndex::get_or_std`]; `nr` is `u32::MAX` for "unbound".
#[derive(Clone, Copy, PartialEq, Eq)]
struct Remembered {
    generation: u32,
    nr: u32,
    source: u16,
    len: u8,
    name: [u64; REMEMBERED_WORDS],
}

/// A memo slot any thread may read or write without a lock — a `Data` is shared read-only
/// across threads (`fuzz_oracle`'s parsed stdlib), so the memo cannot be a `Cell`.  Word 0 is
/// a sequence, odd while a write is in progress; words 1–6 are the payload.  A reader that
/// sees the sequence odd, or moved between its two reads, has read a torn slot and treats
/// it as a miss; a writer that finds another write in progress skips its own.
struct Slot([std::sync::atomic::AtomicU64; 1 + 2 + REMEMBERED_WORDS]);

/// The longest name a slot remembers, in `u64` words; a longer one is looked up every time.
const REMEMBERED_WORDS: usize = 4;
const REMEMBERED_NAME: usize = REMEMBERED_WORDS * 8;
/// Slots in the memo — a power of two, so the slot of an address is a mask.
const REMEMBERED_SLOTS: usize = 1024;

impl Slot {
    fn empty() -> Self {
        // Generation `u32::MAX` is never current (`mutated` skips it), so an empty slot
        // cannot hit.
        Slot(std::array::from_fn(|i| {
            std::sync::atomic::AtomicU64::new(if i == 1 { u64::from(u32::MAX) << 32 } else { 0 })
        }))
    }

    fn read(&self) -> Option<Remembered> {
        use std::sync::atomic::Ordering::{Acquire, Relaxed};
        let sequence = self.0[0].load(Acquire);
        if sequence & 1 == 1 {
            return None;
        }
        let w1 = self.0[1].load(Relaxed);
        let w2 = self.0[2].load(Relaxed);
        let name = std::array::from_fn(|i| self.0[3 + i].load(Relaxed));
        std::sync::atomic::fence(Acquire);
        if self.0[0].load(Relaxed) != sequence {
            return None;
        }
        Some(Remembered {
            generation: (w1 >> 32) as u32,
            nr: w1 as u32,
            source: (w2 >> 32) as u16,
            len: w2 as u8,
            name,
        })
    }

    fn write(&self, r: Remembered) {
        use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
        let sequence = self.0[0].load(Relaxed);
        if sequence & 1 == 1
            || self.0[0]
                .compare_exchange(sequence, sequence + 1, Acquire, Relaxed)
                .is_err()
        {
            return;
        }
        self.0[1].store((u64::from(r.generation) << 32) | u64::from(r.nr), Relaxed);
        self.0[2].store((u64::from(r.source) << 32) | u64::from(r.len), Relaxed);
        for (i, w) in r.name.iter().enumerate() {
            self.0[3 + i].store(*w, Relaxed);
        }
        self.0[0].store(sequence + 2, Release);
    }
}

/// The sources one name is bound in, each with its definition number.
#[derive(Clone)]
struct DefSources {
    first: (u16, u32),
    rest: Vec<(u16, u32)>,
}

impl DefSources {
    fn get(&self, source: u16) -> Option<u32> {
        if self.first.0 == source {
            return Some(self.first.1);
        }
        self.rest
            .iter()
            .find(|(s, _)| *s == source)
            .map(|&(_, nr)| nr)
    }

    fn slot(&mut self, source: u16) -> Option<&mut u32> {
        if self.first.0 == source {
            return Some(&mut self.first.1);
        }
        self.rest
            .iter_mut()
            .find(|(s, _)| *s == source)
            .map(|(_, nr)| nr)
    }

    fn iter(&self) -> impl Iterator<Item = (u16, u32)> + '_ {
        std::iter::once(self.first).chain(self.rest.iter().copied())
    }
}

impl Default for DefIndex {
    fn default() -> Self {
        DefIndex {
            by_name: crate::fxhash::FxHashMap::default(),
            generation: 0,
            remembered: Self::empty_memo(),
        }
    }
}

impl DefIndex {
    fn empty_memo() -> Box<[Slot]> {
        (0..REMEMBERED_SLOTS).map(|_| Slot::empty()).collect()
    }

    /// Every remembered answer is stale from here on.
    fn mutated(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == u32::MAX {
            // The wrap-around would let a slot written 4 billion mutations ago read as
            // current again; a fresh memo costs nothing at that rate.
            self.remembered = Self::empty_memo();
            self.generation = 0;
        }
    }

    /// The definition `name` is bound to in `source`, exactly that source.
    pub(crate) fn get(&self, name: &str, source: u16) -> Option<u32> {
        self.by_name.get(name)?.get(source)
    }

    /// `source` first, then the stdlib — one hash of the name for both, and none at all
    /// for a name asked again from the same address since the index last changed.
    pub(crate) fn get_or_std(&self, name: &str, source: u16) -> Option<u32> {
        let bytes = name.as_bytes();
        if bytes.len() > REMEMBERED_NAME {
            return self.lookup_or_std(name, source);
        }
        let slot = &self.remembered[Self::slot_of(bytes.as_ptr(), source)];
        let mut copy = [0u8; REMEMBERED_NAME];
        copy[..bytes.len()].copy_from_slice(bytes);
        let asked = std::array::from_fn(|i| {
            u64::from_ne_bytes(copy[i * 8..i * 8 + 8].try_into().expect("eight bytes"))
        });
        if let Some(seen) = slot.read()
            && seen.generation == self.generation
            && seen.source == source
            && seen.len as usize == bytes.len()
            && seen.name == asked
        {
            return (seen.nr != u32::MAX).then_some(seen.nr);
        }
        let nr = self.lookup_or_std(name, source);
        slot.write(Remembered {
            generation: self.generation,
            nr: nr.unwrap_or(u32::MAX),
            source,
            len: bytes.len() as u8,
            name: asked,
        });
        nr
    }

    fn slot_of(at: *const u8, source: u16) -> usize {
        // A literal's address is 8- or 16-byte aligned more often than not, so the low
        // bits carry nothing; the multiply spreads the rest over the slots.
        let mixed = ((at as usize) >> 3).wrapping_mul(0x9E37_79B9) ^ (source as usize);
        mixed & (REMEMBERED_SLOTS - 1)
    }

    fn lookup_or_std(&self, name: &str, source: u16) -> Option<u32> {
        let bound = self.by_name.get(name)?;
        bound.get(source).or_else(|| {
            if source == STD_SOURCE {
                None
            } else {
                bound.get(STD_SOURCE)
            }
        })
    }

    pub(crate) fn contains(&self, name: &str, source: u16) -> bool {
        self.get(name, source).is_some()
    }

    /// The definition `name` was FIRST bound to, in whichever source.
    pub(crate) fn first_bound(&self, name: &str) -> Option<u32> {
        self.by_name.get(name).map(|b| b.first.1)
    }

    /// Every definition `name` is bound to, whichever source binds it.
    pub(crate) fn every(&self, name: &str) -> impl Iterator<Item = u32> + '_ {
        self.by_name
            .get(name)
            .into_iter()
            .flat_map(|b| b.iter().map(|(_, nr)| nr))
    }

    /// Bound in ANY source.
    pub(crate) fn contains_name(&self, name: &str) -> bool {
        self.by_name.contains_key(name)
    }

    /// Bind `name` in `source`, replacing an existing binding; answers what it replaced.
    pub(crate) fn insert(&mut self, name: &str, source: u16, nr: u32) -> Option<u32> {
        self.mutated();
        if let Some(bound) = self.by_name.get_mut(name) {
            if let Some(slot) = bound.slot(source) {
                return Some(std::mem::replace(slot, nr));
            }
            bound.rest.push((source, nr));
        } else {
            self.by_name.insert(
                name.to_string(),
                DefSources {
                    first: (source, nr),
                    rest: Vec::new(),
                },
            );
        }
        None
    }

    /// Bind `name` in `source` unless it already is: an existing binding stays.
    pub(crate) fn insert_if_absent(&mut self, name: &str, source: u16, nr: u32) {
        if !self.contains(name, source) {
            self.insert(name, source, nr);
        }
    }

    pub(crate) fn remove(&mut self, name: &str, source: u16) -> Option<u32> {
        self.mutated();
        let bound = self.by_name.get_mut(name)?;
        let removed = if bound.first.0 == source {
            let nr = bound.first.1;
            if bound.rest.is_empty() {
                self.by_name.remove(name);
                return Some(nr);
            }
            bound.first = bound.rest.remove(0);
            nr
        } else {
            let at = bound.rest.iter().position(|(s, _)| *s == source)?;
            bound.rest.remove(at).1
        };
        Some(removed)
    }

    pub(crate) fn clear(&mut self) {
        self.mutated();
        self.by_name.clear();
    }

    /// Every binding as `(name, source, def_nr)`, in no particular order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, u16, u32)> + '_ {
        self.by_name
            .iter()
            .flat_map(|(name, bound)| bound.iter().map(move |(s, nr)| (name.as_str(), s, nr)))
    }
}

#[cfg(test)]
mod def_index_tests {
    use super::{DefIndex, STD_SOURCE};

    /// The current source wins over the stdlib, the stdlib answers a name the source does
    /// not bind, a stdlib-source ask never falls back, and an unbound name is `None`.
    #[test]
    fn a_lookup_prefers_the_source_and_falls_back_to_the_stdlib() {
        let mut index = DefIndex::default();
        index.insert("only_std", STD_SOURCE, 1);
        index.insert("both", STD_SOURCE, 2);
        index.insert("both", 3, 4);
        index.insert("only_own", 3, 5);
        assert_eq!(index.get_or_std("both", 3), Some(4));
        assert_eq!(index.get_or_std("both", STD_SOURCE), Some(2));
        assert_eq!(index.get_or_std("only_std", 3), Some(1));
        assert_eq!(index.get_or_std("only_own", 3), Some(5));
        assert_eq!(index.get_or_std("only_own", STD_SOURCE), None);
        assert_eq!(index.get_or_std("only_own", 7), None);
        assert_eq!(index.get_or_std("unbound", 3), None);
        assert_eq!(index.get("both", 3), Some(4));
        assert_eq!(index.get("only_std", 3), None);
        assert!(index.contains_name("only_std"));
        assert!(!index.contains_name("unbound"));
    }

    /// `insert` replaces and answers what it replaced; `insert_if_absent` keeps the sitting
    /// binding; `remove` takes one source's binding and the name itself goes with the last.
    #[test]
    fn insert_replace_and_remove_follow_the_map_they_replaced() {
        let mut index = DefIndex::default();
        assert_eq!(index.insert("n", 1, 10), None);
        assert_eq!(index.insert("n", 2, 20), None);
        assert_eq!(index.insert("n", 1, 11), Some(10));
        index.insert_if_absent("n", 2, 99);
        assert_eq!(index.get("n", 2), Some(20));
        let mut all: Vec<(String, u16, u32)> = index
            .iter()
            .map(|(n, s, d)| (n.to_string(), s, d))
            .collect();
        all.sort();
        assert_eq!(
            all,
            vec![("n".to_string(), 1, 11), ("n".to_string(), 2, 20)]
        );
        assert_eq!(index.remove("n", 1), Some(11));
        assert_eq!(
            index.get("n", 2),
            Some(20),
            "the other source's binding stays"
        );
        assert_eq!(index.remove("n", 1), None);
        assert_eq!(index.remove("n", 2), Some(20));
        assert!(
            !index.contains_name("n"),
            "the name leaves with its last binding"
        );
        assert_eq!(index.remove("n", 2), None);
    }

    /// The memo is keyed by the asked name's address, so the two ways it could answer
    /// stale are: the index changed under it, and the memory at that address now holds
    /// another name.  Both must miss.
    #[test]
    fn a_remembered_answer_never_outlives_the_index_or_the_bytes_it_was_read_from() {
        let mut index = DefIndex::default();
        index.insert("alpha", STD_SOURCE, 1);
        let name: &'static str = "alpha";
        assert_eq!(index.get_or_std(name, 5), Some(1));
        assert_eq!(
            index.get_or_std(name, 5),
            Some(1),
            "the memo answers the repeat"
        );
        index.insert("alpha", 5, 2);
        assert_eq!(
            index.get_or_std(name, 5),
            Some(2),
            "an insert invalidates the memo"
        );
        index.remove("alpha", 5);
        assert_eq!(index.get_or_std(name, 5), Some(1));
        index.clear();
        assert_eq!(
            index.get_or_std(name, 5),
            None,
            "a clear invalidates the memo"
        );

        // The same heap buffer, rewritten in place: the address and length repeat, the
        // name does not.
        index.insert("aaaa", STD_SOURCE, 7);
        index.insert("bbbb", STD_SOURCE, 8);
        let mut buffer = String::from("aaaa");
        assert_eq!(index.get_or_std(&buffer, 5), Some(7));
        buffer.clear();
        buffer.push_str("bbbb");
        assert_eq!(index.get_or_std(&buffer, 5), Some(8));
        // A longer name than a slot holds is looked up every time and still answers.
        let long = "x".repeat(super::REMEMBERED_NAME + 1);
        index.insert(&long, STD_SOURCE, 9);
        assert_eq!(index.get_or_std(&long, 5), Some(9));
        assert_eq!(index.get_or_std(&long, 5), Some(9));
    }
}
