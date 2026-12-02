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
//! The entries are a slot array per thread, grown when every slot is taken and never shrunk; a
//! handle is the slot number with the slot's generation, so a slot handed out again is never
//! mistaken for the walk that held it.  It holds the walks under way at one time — about their
//! nesting depth — so a move scans a short list, and a program with no registered walk pays one
//! counter test per move.

use crate::keys::DbRef;
use crate::store::Store;
use std::cell::{Cell, RefCell};

/// The handle word's direction bit: a walk `rev` steps down.
const REV: i64 = 1 << 62;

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

struct Table {
    slots: Vec<Slot>,
    free: Vec<u32>,
}

thread_local! {
    static TABLE: RefCell<Table> = const { RefCell::new(Table { slots: Vec::new(), free: Vec::new() }) };
    static LIVE: Cell<u32> = const { Cell::new(0) };
}

fn vector_rec(key: &DbRef, stores: &[Store]) -> u32 {
    if key.store_nr == u16::MAX || key.rec == 0 {
        return 0;
    }
    stores[key.store_nr as usize].collection_rec(key.rec, key.pos)
}

fn handle(idx: u32, generation: u32) -> i64 {
    (i64::from(generation & 0x3FFF_FFFF) << 32) | i64::from(idx)
}

fn split(h: i64) -> (usize, u32) {
    ((h & 0xFFFF_FFFF) as usize, ((h & !REV) >> 32) as u32)
}

fn free_slot(t: &mut Table, i: usize) {
    t.slots[i].live = false;
    t.free.push(i as u32);
    LIVE.with(|l| l.set(l.get() - 1));
}

/// Take a slot for a walk over the vector `key` names; a walk the same site of the same frame
/// registered before is ended first, so a loop entered again never leaves its old entry.
fn register(key: &DbRef, link: Link, frame: u32, site: u16) -> i64 {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        for i in 0..t.slots.len() {
            let s = t.slots[i];
            if s.live && s.frame == frame && s.site == site {
                free_slot(&mut t, i);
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
        let generation = t.slots[idx].generation.wrapping_add(1) & 0x3FFF_FFFF;
        t.slots[idx] = Slot {
            key: *key,
            link,
            frame,
            site,
            generation,
            live: true,
        };
        LIVE.with(|l| l.set(l.get() + 1));
        handle(idx as u32, generation)
    })
}

/// Register a walk inside a generator, starting before the vector's first element (`rev`:
/// after its last, `len`); it steps through [`step`].
pub fn begin(db: &DbRef, rev: bool, len: i64, frame: u32, site: u16) -> i64 {
    let place = if rev { len } else { -1 };
    register(db, Link::Table { place, rev }, frame, site)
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
    );
    let word = if rev { h | REV } else { h };
    stores[token_at.store_nr as usize].write::<i64>(token_at.rec, token_at.pos, word);
}

/// A table-held walk's next position: one past its place, or one before it walking `rev`
/// (`i32::MIN` once below the start, so the element read answers null as the plain step does).
pub fn step(h: i64) -> i64 {
    let (idx, generation) = split(h);
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        let Some(s) = t
            .slots
            .get_mut(idx)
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
    })
}

/// The walk ended: its slot is free again.
pub fn end(h: i64) {
    let (idx, generation) = split(h);
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        if t.slots
            .get(idx)
            .is_some_and(|s| s.live && s.generation == generation)
        {
            free_slot(&mut t, idx);
        }
    });
}

/// Every walk a frame registered ends when the frame returns.
pub fn end_frame(frame: u32) {
    if LIVE.with(Cell::get) == 0 {
        return;
    }
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        for i in 0..t.slots.len() {
            if t.slots[i].live && t.slots[i].frame >= frame {
                free_slot(&mut t, i);
            }
        }
    });
}

/// Apply `f` to the position of every live walk over the vector `db` names, following its link.
fn adjust(db: &DbRef, stores: &mut [Store], f: &mut dyn FnMut(&mut i64, bool)) {
    if LIVE.with(Cell::get) == 0 || db.store_nr == u16::MAX {
        return;
    }
    let target = vector_rec(db, stores);
    if target == 0 {
        return;
    }
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        for i in 0..t.slots.len() {
            let s = t.slots[i];
            if !s.live || s.key.store_nr != db.store_nr || vector_rec(&s.key, stores) != target {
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
                    if word & !REV != handle(i as u32, s.generation) {
                        free_slot(&mut t, i);
                        continue;
                    }
                    let st = &mut stores[at.store_nr as usize];
                    let mut place = st.read::<i64>(at.rec, at.pos);
                    f(&mut place, word & REV != 0);
                    st.write::<i64>(at.rec, at.pos, place);
                }
            }
        }
    });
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
