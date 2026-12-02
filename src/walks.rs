// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F28 — `for`-in loops: a walk over a vector keeps its position when the vector moves

//! `@FR-I-Position` — the walks active on a vector, so a move of its elements keeps every walk
//! on the element it gave last.
//!
//! A walk over a vector is a position.  A removal, an insert or a `clear` made while it runs —
//! by the body, a call, a cursor's other holder or a linked member — would make it skip an
//! element or give one twice.  So a walk that can meet a move registers here, and every move
//! function in `vector.rs` corrects the walks registered on the vector it changed.  A reorder
//! cannot be followed and halts.
//!
//! The table is only a LOOKUP: each entry is the walked vector's key and a link to the
//! iterator's own state.  A loop in a function keeps its state in its locals — its position,
//! stepped by its own unchanged step, and a handle word with its direction — and the link is
//! a stack reference to them, so a walk whose vector never moves pays nothing per step.  A move
//! reads the handle word back before it trusts the link: a walk that left its loop by a path
//! that did not end it has a reused slot there.  A walk inside a generator, whose frame moves
//! between resumes, keeps its position in its entry and steps through the table.
//!
//! The entries are a slot array in the [`Store`] that holds the walked vector (`Store::walks`):
//! a move of a vector's elements can only concern the walks over that store, and a store is
//! the running context's own — a `par` worker's borrow of a common store starts empty — so no
//! table is shared between threads (`@FR-C-Own`).  The array is grown when every slot is taken
//! and never shrunk; a handle is the store, the slot number and the slot's generation, so a
//! slot handed out again is never mistaken for the walk that held it.  It holds the walks under
//! way at one time — about their nesting depth — so a move scans a short list, and a store with
//! no registered walk pays one counter test per move.

use crate::keys::DbRef;
use crate::store::Store;

/// The handle word's direction bit: a walk `rev` steps down.
const REV: i64 = 1 << 62;
/// A handle's fields: the slot (bits 0-23), the store (24-39), the generation (40-61).
const SLOT_BITS: u32 = 24;
const STORE_SHIFT: u32 = 24;
const GEN_SHIFT: u32 = 40;
const GEN_MASK: u32 = (1 << 22) - 1;

#[derive(Clone, Copy)]
enum Link {
    /// The position is the local `at`; `token_at` holds this walk's handle and direction.
    Frame { at: DbRef, token_at: DbRef },
    /// The position is kept here (a walk inside a generator).
    Table { place: i64, rev: bool },
}

#[derive(Clone, Copy)]
struct Slot {
    /// The slot that holds the walked vector — the walk's own source — so a vector moved to a
    /// new record by its growth is still found: its record is read through this.
    key: DbRef,
    link: Link,
    /// The frame and the walk site that registered it: one walk per site per frame.
    frame: u32,
    site: u16,
    generation: u32,
    live: bool,
}

/// The walks running over one store's vectors.
#[derive(Default)]
pub struct Walks {
    slots: Vec<Slot>,
    free: Vec<u32>,
    live: u32,
}

impl Walks {
    /// Does any walk run over this store's vectors?
    #[must_use]
    pub fn any(&self) -> bool {
        self.live > 0
    }

    fn free_slot(&mut self, i: usize) {
        self.slots[i].live = false;
        self.free.push(i as u32);
        self.live -= 1;
    }
}

fn vector_rec(key: &DbRef, stores: &[Store]) -> u32 {
    if key.store_nr == u16::MAX || key.rec == 0 {
        return 0;
    }
    stores[key.store_nr as usize].collection_rec(key.rec, key.pos)
}

fn handle(store: u16, idx: u32, generation: u32) -> i64 {
    (i64::from(generation & GEN_MASK) << GEN_SHIFT)
        | (i64::from(store) << STORE_SHIFT)
        | i64::from(idx)
}

/// A handle's store, slot and generation.
fn split(h: i64) -> (usize, usize, u32) {
    let h = h & !REV;
    (
        ((h >> STORE_SHIFT) & 0xFFFF) as usize,
        (h & ((1 << SLOT_BITS) - 1)) as usize,
        ((h >> GEN_SHIFT) as u32) & GEN_MASK,
    )
}

/// Take a slot for a walk over the vector `key` names; a walk the same site of the same frame
/// registered before is ended first, so a loop entered again never leaves its old entry.
fn register(key: &DbRef, link: Link, frame: u32, site: u16, stores: &mut [Store]) -> i64 {
    let t = &mut stores[key.store_nr as usize].walks;
    for i in 0..t.slots.len() {
        let s = t.slots[i];
        if s.live && s.frame == frame && s.site == site {
            t.free_slot(i);
        }
    }
    let idx = if let Some(i) = t.free.pop() {
        i as usize
    } else {
        t.slots.push(Slot {
            key: DbRef::NULL,
            link: Link::Table {
                place: 0,
                rev: false,
            },
            frame: 0,
            site: 0,
            generation: 0,
            live: false,
        });
        t.slots.len() - 1
    };
    debug_assert!(
        idx < 1 << SLOT_BITS,
        "more walks at once than a handle can name"
    );
    let generation = t.slots[idx].generation.wrapping_add(1) & GEN_MASK;
    t.slots[idx] = Slot {
        key: *key,
        link,
        frame,
        site,
        generation,
        live: true,
    };
    t.live += 1;
    handle(key.store_nr, idx as u32, generation)
}

/// Register a walk inside a generator, starting before the vector's first element (`rev`:
/// after its last, `len`); it steps through [`step`].
pub fn begin(db: &DbRef, rev: bool, len: i64, frame: u32, site: u16, stores: &mut [Store]) -> i64 {
    let place = if rev { len } else { -1 };
    register(db, Link::Table { place, rev }, frame, site, stores)
}

/// Register a walk in a function's frame whose position is the local `at`: the table writes the
/// walk's handle and direction into the local `token_at`, and corrects `at` when the vector
/// moves under it.  The walk's own step is untouched.
pub fn begin_linked(
    db: &DbRef,
    at: &DbRef,
    token_at: &DbRef,
    rev: bool,
    frame: u32,
    site: u16,
    stores: &mut [Store],
) {
    let h = register(
        db,
        Link::Frame {
            at: *at,
            token_at: *token_at,
        },
        frame,
        site,
        stores,
    );
    let word = if rev { h | REV } else { h };
    stores[token_at.store_nr as usize].write::<i64>(token_at.rec, token_at.pos, word);
}

/// A table-held walk's next position: one past its place, or one before it walking `rev`
/// (`i32::MIN` once below the start, so the element read answers null as the plain step does).
pub fn step(h: i64, stores: &mut [Store]) -> i64 {
    let (store, idx, generation) = split(h);
    let Some(s) = stores
        .get_mut(store)
        .and_then(|st| st.walks.slots.get_mut(idx))
        .filter(|s| s.live && s.generation == generation)
    else {
        return i64::from(i32::MIN);
    };
    let Link::Table { place, rev } = &mut s.link else {
        return i64::from(i32::MIN);
    };
    if *rev {
        *place -= 1;
        if *place < 0 {
            return i64::from(i32::MIN);
        }
    } else {
        *place += 1;
    }
    *place
}

/// The walk ended: its slot is free again.
pub fn end(h: i64, stores: &mut [Store]) {
    let (store, idx, generation) = split(h);
    if let Some(t) = stores.get_mut(store).map(|st| &mut st.walks)
        && t.slots
            .get(idx)
            .is_some_and(|s| s.live && s.generation == generation)
    {
        t.free_slot(idx);
    }
}

/// Every walk a frame registered ends when the frame returns.  `walked` names the stores a
/// walk was ever registered in (`State::walk_stores`), so a run with none tests one length.
pub fn end_frame(frame: u32, walked: &[u16], stores: &mut [Store]) {
    for &nr in walked {
        let Some(t) = stores.get_mut(nr as usize).map(|st| &mut st.walks) else {
            continue;
        };
        if !t.any() {
            continue;
        }
        for i in 0..t.slots.len() {
            if t.slots[i].live && t.slots[i].frame >= frame {
                t.free_slot(i);
            }
        }
    }
}

/// Apply `f` to the position of every live walk over the vector `db` names, following its link.
fn adjust(db: &DbRef, stores: &mut [Store], f: &mut dyn FnMut(&mut i64, bool)) {
    let nr = db.store_nr as usize;
    if db.store_nr == u16::MAX || !stores.get(nr).is_some_and(|st| st.walks.any()) {
        return;
    }
    let target = vector_rec(db, stores);
    if target == 0 {
        return;
    }
    // Out of the store while the walks' links are followed: a link's local may sit in it.
    let mut t = std::mem::take(&mut stores[nr].walks);
    for i in 0..t.slots.len() {
        let s = t.slots[i];
        if !s.live || vector_rec(&s.key, stores) != target {
            continue;
        }
        match s.link {
            Link::Table { .. } => {
                if let Link::Table { place, rev } = &mut t.slots[i].link {
                    f(place, *rev);
                }
            }
            Link::Frame { at, token_at } => {
                let word =
                    stores[token_at.store_nr as usize].read::<i64>(token_at.rec, token_at.pos);
                if word & !REV != handle(db.store_nr, i as u32, s.generation) {
                    t.free_slot(i);
                    continue;
                }
                let st = &mut stores[at.store_nr as usize];
                let mut place = st.read::<i64>(at.rec, at.pos);
                f(&mut place, word & REV != 0);
                st.write::<i64>(at.rec, at.pos, place);
            }
        }
    }
    stores[nr].walks = t;
}

/// The element at `i` was removed: a walk at or past it moves back one, so its next step gives
/// the element that followed (walking `rev`, a removal below the place moves it down one).
pub fn removed(db: &DbRef, i: i64, stores: &mut [Store]) {
    adjust(db, stores, &mut |place, rev| {
        if *place == i64::from(i32::MIN) {
            return;
        }
        if rev {
            if i < *place {
                *place -= 1;
            }
        } else if i <= *place {
            *place -= 1;
        }
    });
}

/// An element was inserted at `i`: a walk at or past it moves up one, so the element it gave
/// last is not given again and the inserted one — behind the place — is not given.
pub fn inserted(db: &DbRef, i: i64, stores: &mut [Store]) {
    adjust(db, stores, &mut |place, _| {
        if *place != i64::from(i32::MIN) && i <= *place {
            *place += 1;
        }
    });
}

/// Every element was removed: nothing is ahead of a forward walk any more, so an element
/// appended later is given; a `rev` walk has nothing below its place.
pub fn cleared(db: &DbRef, stores: &mut [Store]) {
    adjust(db, stores, &mut |place, rev| {
        *place = if rev { 0 } else { -1 };
    });
}

/// A reorder moves elements across every place, which no walk can follow.
///
/// # Panics
///
/// When a walk is registered on the vector: it halts rather than give an element twice or
/// skip one (`@FR-I-Position`).
pub fn reordered(db: &DbRef, stores: &mut [Store]) {
    let mut walked = false;
    adjust(db, stores, &mut |_, _| walked = true);
    assert!(
        !walked,
        "a vector was reordered (sort, sort_by or reverse) while a walk over it was \
         running — the walk cannot follow its elements; reorder it after the walk"
    );
}
