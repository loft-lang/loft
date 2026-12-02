// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F28 — `for`-in loops: a walk over a vector keeps its position when the vector moves

//! `@FR-I-Position` — active vector and slice walks, so element-moving operations (`insert`,
//! `remove`, `clear`, compact `keep_range`, `prepend`, `rotate`, and linked-group array unlinks)
//! keep every running walk on the element it gave last, and any reorder (`sort`, `sort_by`,
//! `reverse`) halts naming the walk it would break.
//!
//! Per-context state (`@FR-C-Own`): the walk table lives on the context's base [`Store`]
//! (`stores[0].walks`), never in global or per-thread static storage, so parallel workers and
//! independent [`crate::database::Stores`] instances stay isolated without contention.
//!
//! Each live entry tracks `(store_nr, vec_rec)` directly (re-keyed when the vector's backing
//! record grows or allocates from empty) alongside its holder `DbRef` (updated if an outer vector
//! of holders grows or shifts), plus `(place, item_at, lo, hi, rev)`:
//! - `place`: the index of the element yielded last (`-1` before a forward walk's first step,
//!   `len` / `hi` before a `rev` walk's first step);
//! - `item_at`: the current index in the vector of the element yielded on the latest step (`-1`
//!   before the first step, or once that element itself is removed), used by `x#remove` and
//!   `it#remove` (`@FR-I-Remove`);
//! - `lo` and `hi`: `[0, i64::MAX)` for an open-ended whole-vector walk (`hi == i64::MAX` reads
//!   the vector's current length at each step) or the clamped `[lo, hi)` bounds of a slice walk,
//!   shifted when elements ahead of them are inserted or removed.
//!
//! Ownership is split between function frames (`Owner::Frame`, ended by `OpWalkEnd` and unwound
//! by `State::fn_return` or a self-tail jump) and coroutine frames (`Owner::Coroutine`, ended by
//! `OpWalkEnd`, coroutine exhaustion, or `State::free_coroutine`), so stepping a cursor inside a
//! helper function survives the helper's return while an unexhausted dropped cursor leaves no
//! dangling entry.

use crate::keys::DbRef;
use crate::store::Store;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

/// Exhaustion sentinel returned by [`step`] when no element remains: strictly greater than
/// `i32::MIN` (so it is never the 32-bit `null` sentinel under `#width 32`) while negative enough
/// that `OpLtInt(iter_var, 0)` breaks the loop and `OpGetVectorNullable` answers `DbRef::NULL`.
pub const EXHAUSTED: i64 = (i32::MIN + 1) as i64;

/// Open-ended upper bound marker for whole-vector walks (`hi` tracks `length_vector` per step).
pub const OPEN_HI: i64 = i64::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Frame(u32),
    Coroutine(u64),
    /// `@FR-I-Remove` — single-item tracking slot for a yielded vector cursor item, kept alive
    /// across peek-driven coroutine exhaustion until `OpCursorRemove` or cursor drop.
    CursorItem(u64),
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    store_nr: u16,
    vec_rec: u32,
    holder: DbRef,
    place: i64,
    item_at: i64,
    lo: i64,
    hi: i64,
    rev: bool,
    owner: Owner,
    site: u16,
    generation: u32,
    live: bool,
}

#[derive(Default)]
struct Table {
    slots: Vec<Slot>,
    free: Vec<u32>,
}

/// Active-walk registry held on `stores[0].walks` (`@FR-C-Own`).
pub struct WalkTable {
    live: AtomicU32,
    inner: Mutex<Table>,
}

impl Default for WalkTable {
    fn default() -> Self {
        Self::new()
    }
}

impl WalkTable {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            live: AtomicU32::new(0),
            inner: Mutex::new(Table {
                slots: Vec::new(),
                free: Vec::new(),
            }),
        }
    }

    pub fn clear(&self) {
        if self.live.load(Ordering::Relaxed) == 0 {
            return;
        }
        let mut t = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        t.slots.clear();
        t.free.clear();
        self.live.store(0, Ordering::Relaxed);
    }
}

#[inline]
fn table_of(stores: &[Store]) -> Option<&WalkTable> {
    stores.first().map(|s| &s.walks)
}

#[inline]
fn live_table_of(stores: &[Store]) -> Option<&WalkTable> {
    let wt = stores.first().map(|s| &s.walks)?;
    (wt.live.load(Ordering::Relaxed) != 0).then_some(wt)
}

#[inline]
fn handle(idx: u32, generation: u32) -> i64 {
    (i64::from(generation & 0x3FFF) << 16) | i64::from(idx & 0xFFFF)
}

#[inline]
fn split(h: i64) -> (usize, u32) {
    if h <= 0 || h > 0x3FFF_FFFF {
        return (usize::MAX, 0);
    }
    ((h & 0xFFFF) as usize, ((h >> 16) as u32) & 0x3FFF)
}

fn free_slot(t: &mut Table, live: &AtomicU32, i: usize) {
    if t.slots[i].live {
        t.slots[i].live = false;
        t.free.push(i as u32);
        live.fetch_sub(1, Ordering::Relaxed);
    }
}

fn vec_rec_and_len(db: &DbRef, stores: &[Store]) -> (u32, i64) {
    if db.is_null() || db.rec == 0 || db.pos == 0 || (db.store_nr as usize) >= stores.len() {
        return (0, 0);
    }
    let store = &stores[db.store_nr as usize];
    if !store.live {
        return (0, 0);
    }
    let v_rec = store.collection_rec(db.rec, db.pos);
    if v_rec == 0 {
        (0, 0)
    } else {
        (v_rec, i64::from(store.get_u32_raw(v_rec, 4)))
    }
}

/// Clear all active walks in `stores` (called on fresh interpreter startup and panic unwind so an
/// `@EXPECT_FAIL` test halting mid-walk leaves nothing behind).
pub fn reset(stores: &[Store]) {
    if let Some(wt) = table_of(stores) {
        wt.clear();
    }
}

/// Register a vector or slice walk (`OpWalkBegin`).
/// `hi == OPEN_HI` (`i64::MAX`) marks an open-ended whole-vector walk; any other `hi` is a
/// clamped slice end `[lo, hi)`.
pub fn begin(
    db: &DbRef,
    lo: i64,
    hi: i64,
    rev: bool,
    owner: Owner,
    site: u16,
    stores: &[Store],
) -> i64 {
    let Some(wt) = table_of(stores) else {
        return EXHAUSTED;
    };
    let (vec_rec, len) = vec_rec_and_len(db, stores);
    let place = if hi == OPEN_HI {
        if rev { len } else { -1 }
    } else if rev {
        hi
    } else {
        lo - 1
    };
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if site != 0 {
        for i in 0..t.slots.len() {
            if t.slots[i].live && t.slots[i].owner == owner && t.slots[i].site == site {
                free_slot(&mut t, &wt.live, i);
            }
        }
    }
    let idx = if let Some(i) = t.free.pop() {
        i as usize
    } else {
        t.slots.push(Slot {
            store_nr: u16::MAX,
            vec_rec: 0,
            holder: DbRef::NULL,
            place: -1,
            item_at: -1,
            lo: 0,
            hi: OPEN_HI,
            rev: false,
            owner,
            site: 0,
            generation: 0,
            live: false,
        });
        t.slots.len() - 1
    };
    let generation = t.slots[idx].generation.wrapping_add(1) & 0x3FFF;
    let generation = if generation == 0 { 1 } else { generation };
    t.slots[idx] = Slot {
        store_nr: db.store_nr,
        vec_rec,
        holder: *db,
        place,
        item_at: -1,
        lo,
        hi,
        rev,
        owner,
        site,
        generation,
        live: true,
    };
    wt.live.fetch_add(1, Ordering::Relaxed);
    handle(idx as u32, generation)
}

/// Return the walk's tracked holder `DbRef` (`OpWalkVec`), which follows outer-vector
/// reallocations and shifts (`holders[0].items` when `holders` grows).
#[must_use]
pub fn holder_of(h: i64, fallback: DbRef, stores: &[Store]) -> DbRef {
    let Some(wt) = live_table_of(stores) else {
        return fallback;
    };
    let (idx, generation) = split(h);
    let t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    t.slots
        .get(idx)
        .filter(|s| s.live && s.generation == generation)
        .map_or(fallback, |s| s.holder)
}

/// Advance the walk by one step (`OpWalkStep`), returning the next element index or [`EXHAUSTED`]
/// (freeing the slot on exhaustion).
#[must_use]
pub fn step(h: i64, db: &DbRef, stores: &[Store]) -> i64 {
    let Some(wt) = live_table_of(stores) else {
        return EXHAUSTED;
    };
    let (idx, generation) = split(h);
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(s) = t
        .slots
        .get_mut(idx)
        .filter(|s| s.live && s.generation == generation)
    else {
        return EXHAUSTED;
    };
    let holder = if s.holder.is_null() { *db } else { s.holder };
    let (v_rec, len) = vec_rec_and_len(&holder, stores);
    if s.vec_rec == 0 && v_rec != 0 {
        s.vec_rec = v_rec;
    }
    let start = s.lo.max(0);
    let end = if s.hi == OPEN_HI { len } else { s.hi.min(len) };
    let next = if s.rev {
        let capped = s.place.min(end);
        let cand = capped - 1;
        if cand < start {
            free_slot(&mut t, &wt.live, idx);
            return EXHAUSTED;
        }
        cand
    } else {
        let cand = s.place + 1;
        if cand < start {
            start
        } else if cand >= end {
            free_slot(&mut t, &wt.live, idx);
            return EXHAUSTED;
        } else {
            cand
        }
    };
    if next >= end {
        free_slot(&mut t, &wt.live, idx);
        return EXHAUSTED;
    }
    t.slots[idx].place = next;
    t.slots[idx].item_at = next;
    next
}

/// Answer whether the element just yielded is the walk's last (`OpWalkIsLast`), without moving
/// the walk.
#[must_use]
pub fn is_last(h: i64, db: &DbRef, stores: &[Store]) -> bool {
    let Some(wt) = live_table_of(stores) else {
        return true;
    };
    let (idx, generation) = split(h);
    let t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(s) = t
        .slots
        .get(idx)
        .filter(|s| s.live && s.generation == generation)
    else {
        return true;
    };
    let holder = if s.holder.is_null() { *db } else { s.holder };
    let (_, len) = vec_rec_and_len(&holder, stores);
    let start = s.lo.max(0);
    let end = if s.hi == OPEN_HI { len } else { s.hi.min(len) };
    if s.rev {
        let capped = s.place.min(end);
        capped - 1 < start
    } else {
        let cand = (s.place + 1).max(start);
        cand >= end
    }
}

/// Current index of the latest yielded item (`OpWalkItemAt`), or `-1` if none or already removed.
#[must_use]
pub fn item_at(h: i64, stores: &[Store]) -> i64 {
    let Some(wt) = live_table_of(stores) else {
        return -1;
    };
    let (idx, generation) = split(h);
    let t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    t.slots
        .get(idx)
        .filter(|s| s.live && s.generation == generation)
        .map_or(-1, |s| s.item_at)
}

/// End a single walk (`OpWalkEnd`).
pub fn end(h: i64, stores: &[Store]) {
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let (idx, generation) = split(h);
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if t.slots
        .get(idx)
        .is_some_and(|s| s.live && s.generation == generation)
    {
        free_slot(&mut t, &wt.live, idx);
    }
}

/// End all frame-owned walks at or above `frame` (`State::fn_return` and self-tail jumps),
/// leaving coroutine-owned walks untouched.
pub fn end_frame(frame: u32, stores: &[Store]) {
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for i in 0..t.slots.len() {
        if t.slots[i].live
            && let Owner::Frame(f) = t.slots[i].owner
            && f >= frame
        {
            free_slot(&mut t, &wt.live, i);
        }
    }
}

/// End all walks owned by coroutine `coro_uid` (`State::coroutine_return` / `free_coroutine`).
pub fn end_coroutine(coro_uid: u64, stores: &[Store]) {
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for i in 0..t.slots.len() {
        if t.slots[i].live && t.slots[i].owner == Owner::Coroutine(coro_uid) {
            free_slot(&mut t, &wt.live, i);
        }
    }
}

/// Register a single-item tracking slot at index `at` in `db` for `OpCursorStageVecRemove`
/// (`@FR-I-Remove`), so intermediate shifts before `it#remove` keep `item_at` and `holder` exact.
pub fn begin_item(db: &DbRef, at: i64, coro_uid: u64, stores: &[Store]) -> i64 {
    if at < 0 {
        return EXHAUSTED;
    }
    let Some(wt) = table_of(stores) else {
        return EXHAUSTED;
    };
    let (vec_rec, _) = vec_rec_and_len(db, stores);
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let idx = if let Some(i) = t.free.pop() {
        i as usize
    } else {
        t.slots.push(Slot {
            store_nr: u16::MAX,
            vec_rec: 0,
            holder: DbRef::NULL,
            place: -1,
            item_at: -1,
            lo: 0,
            hi: OPEN_HI,
            rev: false,
            owner: Owner::CursorItem(coro_uid),
            site: 0,
            generation: 0,
            live: false,
        });
        t.slots.len() - 1
    };
    let generation = t.slots[idx].generation.wrapping_add(1) & 0x3FFF;
    let generation = if generation == 0 { 1 } else { generation };
    t.slots[idx] = Slot {
        store_nr: db.store_nr,
        vec_rec,
        holder: *db,
        place: at,
        item_at: at,
        lo: 0,
        hi: OPEN_HI,
        rev: false,
        owner: Owner::CursorItem(coro_uid),
        site: 0,
        generation,
        live: true,
    };
    wt.live.fetch_add(1, Ordering::Relaxed);
    handle(idx as u32, generation)
}

/// End all `CursorItem` tracking slots for `coro_uid` when its last cursor holder is freed.
pub fn end_cursor_items(coro_uid: u64, stores: &[Store]) {
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for i in 0..t.slots.len() {
        if t.slots[i].live && t.slots[i].owner == Owner::CursorItem(coro_uid) {
            free_slot(&mut t, &wt.live, i);
        }
    }
}

/// Record that an initially empty vector slot `db` (`vec_rec == 0`) claimed its backing record
/// `new_rec`.
#[inline]
pub fn allocated(db: &DbRef, new_rec: u32, stores: &[Store]) {
    if new_rec == 0 || db.is_null() {
        return;
    }
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for s in &mut t.slots {
        if s.live
            && s.vec_rec == 0
            && s.store_nr == db.store_nr
            && s.holder.rec == db.rec
            && s.holder.pos == db.pos
        {
            s.vec_rec = new_rec;
        }
    }
}

/// Re-key walks when a vector's backing record `old_rec` in `store_nr` resizes to `new_rec`,
/// updating both direct walks on `old_rec` and inner walks whose holder element lived inside
/// `old_rec`.
#[inline]
pub fn rekey(store_nr: u16, old_rec: u32, new_rec: u32, stores: &[Store]) {
    if old_rec == 0 || new_rec == 0 || old_rec == new_rec {
        return;
    }
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for s in &mut t.slots {
        if !s.live || s.store_nr != store_nr {
            continue;
        }
        if s.vec_rec == old_rec {
            s.vec_rec = new_rec;
        }
        if s.holder.store_nr == store_nr && s.holder.rec == old_rec {
            s.holder.rec = new_rec;
        }
    }
}

fn apply_inserted_slot(s: &mut Slot, at: i64, count: i64) {
    if count <= 0 || s.place == EXHAUSTED {
        return;
    }
    if at <= s.place {
        s.place += count;
    }
    if s.item_at >= 0 && at <= s.item_at {
        s.item_at += count;
    }
    if at < s.lo {
        s.lo += count;
    }
    if s.hi != OPEN_HI && at < s.hi {
        s.hi += count;
    }
}

fn apply_removed_slot(s: &mut Slot, at: i64) {
    if s.place == EXHAUSTED {
        return;
    }
    if s.item_at >= 0 {
        if at == s.item_at {
            s.item_at = -1;
        } else if at < s.item_at {
            s.item_at -= 1;
        }
    }
    if s.rev {
        if at < s.place {
            s.place -= 1;
        }
    } else if at <= s.place {
        s.place -= 1;
    }
    if at < s.lo {
        s.lo -= 1;
    }
    if s.hi != OPEN_HI && at < s.hi {
        s.hi = (s.hi - 1).max(s.lo);
    }
}

/// `count` elements were inserted before index `at` in `db`.
pub fn inserted(db: &DbRef, at: i64, count: i64, elem_size: u32, stores: &[Store]) {
    if count <= 0 || db.is_null() {
        return;
    }
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let (target, _) = vec_rec_and_len(db, stores);
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for s in &mut t.slots {
        if !s.live || s.store_nr != db.store_nr {
            continue;
        }
        let matches_vec = (target != 0 && s.vec_rec == target)
            || (s.vec_rec == 0 && s.holder.rec == db.rec && s.holder.pos == db.pos);
        if matches_vec {
            apply_inserted_slot(s, at, count);
        } else if target != 0
            && elem_size > 0
            && s.holder.rec == target
            && i64::from(s.holder.pos) >= 8 + at * i64::from(elem_size)
        {
            let delta = u32::try_from(count * i64::from(elem_size)).unwrap_or(0);
            s.holder.pos = s.holder.pos.saturating_add(delta);
        }
    }
}

/// The element at index `at` in `db` was removed.
pub fn removed(db: &DbRef, at: i64, elem_size: u32, stores: &[Store]) {
    if at < 0 || db.is_null() {
        return;
    }
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let (target, _) = vec_rec_and_len(db, stores);
    if target == 0 {
        return;
    }
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for s in &mut t.slots {
        if !s.live || s.store_nr != db.store_nr {
            continue;
        }
        if s.vec_rec == target {
            apply_removed_slot(s, at);
        } else if elem_size > 0
            && s.holder.rec == target
            && i64::from(s.holder.pos) > 8 + at * i64::from(elem_size)
        {
            s.holder.pos = s.holder.pos.saturating_sub(elem_size);
        }
    }
}

/// Every element of `db` was removed (`clear`).  When `reset_rec` is true (`clear_vector_release`'s
/// 1-field root store reset), `vec_rec` is also zeroed so the subsequent `pre_alloc_vector` or
/// first push re-binds it via [`allocated`].
pub fn cleared_mode(db: &DbRef, stores: &[Store], reset_rec: bool) {
    if db.is_null() {
        return;
    }
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let (target, _) = vec_rec_and_len(db, stores);
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for s in &mut t.slots {
        if !s.live || s.store_nr != db.store_nr {
            continue;
        }
        let matches_vec = (target != 0 && s.vec_rec == target)
            || (s.holder.rec == db.rec && s.holder.pos == db.pos);
        if matches_vec {
            s.place = -1;
            s.item_at = -1;
            s.lo = 0;
            if s.hi != OPEN_HI {
                s.hi = 0;
            }
            if reset_rec {
                s.vec_rec = 0;
            }
        }
    }
}

#[inline]
pub fn cleared(db: &DbRef, stores: &[Store]) {
    cleared_mode(db, stores, false);
}

/// Only elements `[lo, lo + kept)` of `db` were kept in place (`keep_vector_range` /
/// `vector_keep_range`).
pub fn keep_range(db: &DbRef, lo: i64, kept: i64, stores: &[Store]) {
    if db.is_null() {
        return;
    }
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let (target, _) = vec_rec_and_len(db, stores);
    if target == 0 {
        return;
    }
    let lo = lo.max(0);
    let kept = kept.max(0);
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for s in &mut t.slots {
        if !s.live || s.store_nr != db.store_nr || s.vec_rec != target || s.place == EXHAUSTED {
            continue;
        }
        if s.item_at >= 0 {
            if s.item_at < lo || s.item_at >= lo + kept {
                s.item_at = -1;
            } else {
                s.item_at -= lo;
            }
        }
        if s.rev {
            s.place = (s.place - lo).clamp(0, kept);
        } else {
            s.place = (s.place - lo).clamp(-1, kept - 1);
        }
        s.lo = (s.lo - lo).clamp(0, kept);
        if s.hi != OPEN_HI {
            s.hi = (s.hi - lo).clamp(s.lo, kept);
        }
    }
}

/// `@FR-R-Rotate` (`rotate_into` / `rotate_from_parts`): element 0 was removed and a replacement
/// appended at `k - 1`.
pub fn rotated_left_one(db: &DbRef, k: i64, stores: &[Store]) {
    if k < 1 || db.is_null() {
        return;
    }
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let (target, _) = vec_rec_and_len(db, stores);
    if target == 0 {
        return;
    }
    let mut t = wt
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for s in &mut t.slots {
        if s.live && s.store_nr == db.store_nr && s.vec_rec == target {
            apply_removed_slot(s, 0);
            apply_inserted_slot(s, k - 1, 1);
        }
    }
}

/// Halt when `db` is reordered (`sort`, `sort_by`, `reverse`) while a walk over it is live.
///
/// # Panics
/// Panics if any live walk is registered on `db`.
pub fn reordered(db: &DbRef, stores: &[Store]) {
    if db.is_null() || db.rec == 0 || db.pos == 0 {
        return;
    }
    let Some(wt) = live_table_of(stores) else {
        return;
    };
    let (target, _) = vec_rec_and_len(db, stores);
    let walked = {
        let t = wt
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        t.slots.iter().any(|s| {
            s.live
                && s.store_nr == db.store_nr
                && ((target != 0 && s.vec_rec == target)
                    || (target == 0
                        && s.vec_rec == 0
                        && s.holder.rec == db.rec
                        && s.holder.pos == db.pos))
        })
    };
    assert!(
        !walked,
        "cannot reorder a vector (sort, sort_by or reverse) while a walk over it was running \
         — reorder it after the walk"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector;

    fn make_int_vec(vals: &[i64]) -> (Vec<Store>, DbRef) {
        let mut store = Store::new(32);
        store.live = true;
        let root = store.claim(4);
        store.set_u32_raw(root, 8, 0);
        let mut stores = vec![store];
        let db = DbRef {
            store_nr: 0,
            rec: root,
            pos: 8,
        };
        for &v in vals {
            let slot = vector::vector_append(&db, 8, &mut stores);
            stores[0].set_long(slot.rec, slot.pos, v);
            vector::vector_finish(&db, &mut stores);
        }
        (stores, db)
    }

    #[test]
    fn forward_and_rev_shifts_and_clear() {
        let (mut stores, db) = make_int_vec(&[10, 20, 30, 40]);
        let w = begin(&db, 0, OPEN_HI, false, Owner::Frame(1), 1, &stores);
        assert_eq!(step(w, &db, &stores), 0);
        assert_eq!(step(w, &db, &stores), 1);
        assert_eq!(item_at(w, &stores), 1);
        assert!(vector::remove_vector(&db, 8, 0, &mut stores));
        assert_eq!(item_at(w, &stores), 0);
        assert_eq!(step(w, &db, &stores), 1); // element 30 at new index 1
        let ins = vector::insert_vector(&db, 8, 0, &mut stores);
        stores[0].set_long(ins.rec, ins.pos, 99);
        assert_eq!(step(w, &db, &stores), 3); // element 40 shifted to index 3
        assert!(is_last(w, &db, &stores));
        assert_eq!(step(w, &db, &stores), EXHAUSTED);
        reset(&stores);
    }

    #[test]
    fn coroutine_walk_survives_end_frame() {
        let (stores, db) = make_int_vec(&[1, 2, 3]);
        let wc = begin(&db, 0, OPEN_HI, false, Owner::Coroutine(77), 1, &stores);
        let wf = begin(&db, 0, OPEN_HI, false, Owner::Frame(2), 2, &stores);
        assert_eq!(step(wc, &db, &stores), 0);
        assert_eq!(step(wf, &db, &stores), 0);
        end_frame(2, &stores);
        assert_eq!(step(wf, &db, &stores), EXHAUSTED);
        assert_eq!(step(wc, &db, &stores), 1);
        end_coroutine(77, &stores);
        assert_eq!(step(wc, &db, &stores), EXHAUSTED);
        reset(&stores);
    }
}
