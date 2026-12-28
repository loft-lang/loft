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

use crate::database::Allocations;
use crate::keys::DbRef;
use crate::store::Store;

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
    /// The element given last was removed since the step (`@FR-I-Position`): the walk stands
    /// in the gap it left, and an insert there is behind it.
    gone: bool,
}

#[derive(Clone, Default)]
struct Table {
    slots: Vec<Slot>,
    free: Vec<u32>,
}

/// A point-in-time snapshot of [`WalkTable`]'s own walk slots (excluding hosted peers),
/// used by the differential reverse-stepping engine (`database::reverse`).
#[derive(Clone, Default)]
pub(crate) struct WalkTableSnapshot {
    live: u32,
    inner: Table,
}

impl WalkTableSnapshot {
    #[must_use]
    pub(crate) fn byte_cost(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.inner.slots.len() * std::mem::size_of::<Slot>()
            + self.inner.free.len() * std::mem::size_of::<u32>()
    }
}

/// The active walks of ONE context ([`Allocations`], `@FR-C-Own`): changed through `&mut`, so
/// no lock and no atomic — a worker's context has its own, and nothing else reaches it.
///
/// A hosted C unit working on this context keeps its own walks in its own table (`loft_cx`,
/// stepped inline); it is a PEER here, told of every move this context makes, and it tells this
/// table of every move it makes (`HostedTable::walk`, loft#2843).  `live` and `npeers` lead, so
/// a unit reads both in place (`LOFT_WALKS_LIVE_AT`) to skip a move nobody else walks.
#[derive(Default)]
#[repr(C)]
pub struct WalkTable {
    live: u32,
    npeers: u32,
    inner: Table,
    peers: Vec<Peer>,
}

/// A hosted unit's walk table: its context, the address of its live count, and its entry that
/// applies a move or answers a reorder (`loft_walk_peer_apply`).  Addresses as numbers, so the
/// table stays `Send` with the context that owns it.
#[derive(Clone, Copy)]
struct Peer {
    unit: usize,
    live: usize,
    apply: PeerApply,
}

/// A unit's `loft_walk_peer_apply`: the move `call` on the unit's own table, or for
/// [`WALK_REORDERED`] whether a walk of the unit's runs over the vector.
pub type PeerApply =
    unsafe extern "C" fn(unit: *mut std::ffi::c_void, call: *const WalkCall) -> i64;

/// One move of a vector, as it crosses between a context and its hosted units (`loft_rt.h`'s
/// `loft_walk_call`, field for field).  The vector is `(store_nr, rec, pos)`, its backing record
/// `target` (0 when it has none yet).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct WalkCall {
    pub op: u32,
    /// The element size of an insert or a removal, or a clear's `reset_rec`.
    pub flag: u32,
    pub store_nr: u32,
    pub rec: u32,
    pub pos: u32,
    pub target: u32,
    pub a: i64,
    pub b: i64,
}

pub const WALK_ALLOCATED: u32 = 0;
pub const WALK_REKEY: u32 = 1;
pub const WALK_INSERTED: u32 = 2;
pub const WALK_REMOVED: u32 = 3;
pub const WALK_CLEARED: u32 = 4;
pub const WALK_KEEP_RANGE: u32 = 5;
pub const WALK_ROTATED: u32 = 6;
pub const WALK_REORDERED: u32 = 7;

impl WalkTable {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            live: 0,
            npeers: 0,
            inner: Table {
                slots: Vec::new(),
                free: Vec::new(),
            },
            peers: Vec::new(),
        }
    }

    /// Whether a move must be worked out: a walk of this context's runs, or a unit's may.
    fn watched(&self) -> bool {
        self.live != 0 || self.npeers != 0
    }

    pub fn clear(&mut self) {
        if self.live == 0 {
            return;
        }
        self.inner.slots.clear();
        self.inner.free.clear();
        self.live = 0;
    }

    #[must_use]
    pub(crate) fn snapshot(&self) -> WalkTableSnapshot {
        WalkTableSnapshot {
            live: self.live,
            inner: self.inner.clone(),
        }
    }

    pub(crate) fn restore(&mut self, snap: &WalkTableSnapshot) {
        self.live = snap.live;
        self.inner.slots.clone_from(&snap.inner.slots);
        self.inner.free.clone_from(&snap.inner.free);
    }
}

/// Where the live count sits in a [`WalkTable`], the peer count right after it: a hosted unit
/// reads both in place (`LOFT_WALKS_LIVE_AT`) to skip telling a move nobody else walks.
pub const LIVE_AT: usize = std::mem::offset_of!(WalkTable, live);
const _: () = assert!(std::mem::offset_of!(WalkTable, npeers) == LIVE_AT + 4);

/// Register hosted unit `unit` as a peer of this context's walks (`HostedTable::walk_peer`), once.
pub fn add_peer(alloc: &mut Allocations, unit: usize, live: usize, apply: PeerApply) {
    let wt = alloc.parts().0;
    if wt.peers.iter().any(|p| p.unit == unit) {
        return;
    }
    wt.peers.push(Peer { unit, live, apply });
    wt.npeers += 1;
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

fn free_slot(t: &mut Table, live: &mut u32, i: usize) {
    if t.slots[i].live {
        t.slots[i].live = false;
        t.free.push(i as u32);
        *live -= 1;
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
pub fn reset(alloc: &mut Allocations) {
    alloc.parts().0.clear();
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
    alloc: &mut Allocations,
) -> i64 {
    let (wt, stores) = alloc.parts();
    let (vec_rec, len) = vec_rec_and_len(db, stores);
    let place = if hi == OPEN_HI {
        if rev { len } else { -1 }
    } else if rev {
        hi
    } else {
        lo - 1
    };
    let t = &mut wt.inner;
    if site != 0 {
        for i in 0..t.slots.len() {
            if t.slots[i].live && t.slots[i].owner == owner && t.slots[i].site == site {
                free_slot(t, &mut wt.live, i);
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
            gone: false,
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
        gone: false,
    };
    wt.live += 1;
    handle(idx as u32, generation)
}

/// Return the walk's tracked holder `DbRef` (`OpWalkVec`), which follows outer-vector
/// reallocations and shifts (`holders[0].items` when `holders` grows).
#[must_use]
pub fn holder_of(h: i64, fallback: DbRef, alloc: &Allocations) -> DbRef {
    let wt = alloc.view().0;
    if wt.live == 0 {
        return fallback;
    }
    let (idx, generation) = split(h);
    let t = &wt.inner;
    t.slots
        .get(idx)
        .filter(|s| s.live && s.generation == generation)
        .map_or(fallback, |s| s.holder)
}

/// Advance the walk by one step (`OpWalkStep`), returning the next element index or [`EXHAUSTED`]
/// (freeing the slot on exhaustion).
#[must_use]
pub fn step(h: i64, db: &DbRef, alloc: &mut Allocations) -> i64 {
    let (wt, stores) = alloc.parts();
    if wt.live == 0 {
        return EXHAUSTED;
    }
    let (idx, generation) = split(h);
    let t = &mut wt.inner;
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
            free_slot(t, &mut wt.live, idx);
            return EXHAUSTED;
        }
        cand
    } else {
        let cand = s.place + 1;
        if cand < start {
            start
        } else if cand >= end {
            free_slot(t, &mut wt.live, idx);
            return EXHAUSTED;
        } else {
            cand
        }
    };
    if next >= end {
        free_slot(t, &mut wt.live, idx);
        return EXHAUSTED;
    }
    t.slots[idx].place = next;
    t.slots[idx].item_at = next;
    t.slots[idx].gone = false;
    next
}

/// Answer whether the element just yielded is the walk's last (`OpWalkIsLast`), without moving
/// the walk.
#[must_use]
pub fn is_last(h: i64, db: &DbRef, alloc: &Allocations) -> bool {
    let (wt, stores) = alloc.view();
    if wt.live == 0 {
        return true;
    }
    let (idx, generation) = split(h);
    let t = &wt.inner;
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
pub fn item_at(h: i64, alloc: &Allocations) -> i64 {
    let wt = alloc.view().0;
    if wt.live == 0 {
        return -1;
    }
    let (idx, generation) = split(h);
    let t = &wt.inner;
    t.slots
        .get(idx)
        .filter(|s| s.live && s.generation == generation)
        .map_or(-1, |s| s.item_at)
}

/// Move a walk onto `db` from the place it stands (`OpWalkOnto`, `@FR-I-Replace`): its source
/// was replaced, and `db` is the copy of the vector it walked, taken just before.  The place,
/// the element given last and the bounds stay; the moves that reach the walk from here on are
/// the copy's, which only the walk holds.
pub fn onto(h: i64, db: &DbRef, alloc: &mut Allocations) {
    let (wt, stores) = alloc.parts();
    if wt.live == 0 {
        return;
    }
    let (idx, generation) = split(h);
    let (vec_rec, _) = vec_rec_and_len(db, stores);
    if let Some(s) = wt
        .inner
        .slots
        .get_mut(idx)
        .filter(|s| s.live && s.generation == generation)
    {
        s.store_nr = db.store_nr;
        s.vec_rec = vec_rec;
        s.holder = *db;
    }
}

/// End a single walk (`OpWalkEnd`).
pub fn end(h: i64, alloc: &mut Allocations) {
    let wt = alloc.parts().0;
    if wt.live == 0 {
        return;
    }
    let (idx, generation) = split(h);
    let t = &mut wt.inner;
    if t.slots
        .get(idx)
        .is_some_and(|s| s.live && s.generation == generation)
    {
        free_slot(t, &mut wt.live, idx);
    }
}

/// End all frame-owned walks at or above `frame` (`State::fn_return` and self-tail jumps),
/// leaving coroutine-owned walks untouched.
pub fn end_frame(frame: u32, alloc: &mut Allocations) {
    let wt = alloc.parts().0;
    if wt.live == 0 {
        return;
    }
    let t = &mut wt.inner;
    for i in 0..t.slots.len() {
        if t.slots[i].live
            && let Owner::Frame(f) = t.slots[i].owner
            && f >= frame
        {
            free_slot(t, &mut wt.live, i);
        }
    }
}

/// End all walks owned by coroutine `coro_uid` (`State::coroutine_return` / `free_coroutine`).
pub fn end_coroutine(coro_uid: u64, alloc: &mut Allocations) {
    let wt = alloc.parts().0;
    if wt.live == 0 {
        return;
    }
    let t = &mut wt.inner;
    for i in 0..t.slots.len() {
        if t.slots[i].live && t.slots[i].owner == Owner::Coroutine(coro_uid) {
            free_slot(t, &mut wt.live, i);
        }
    }
}

/// Register a single-item tracking slot at index `at` in `db` for `OpCursorStageVecRemove`
/// (`@FR-I-Remove`), so intermediate shifts before `it#remove` keep `item_at` and `holder` exact.
pub fn begin_item(db: &DbRef, at: i64, coro_uid: u64, alloc: &mut Allocations) -> i64 {
    let owner = Owner::CursorItem(coro_uid);
    if at < 0 {
        return EXHAUSTED;
    }
    let (wt, stores) = alloc.parts();
    let (vec_rec, _) = vec_rec_and_len(db, stores);
    let t = &mut wt.inner;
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
            gone: false,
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
        owner,
        site: 0,
        generation,
        live: true,
        gone: false,
    };
    wt.live += 1;
    handle(idx as u32, generation)
}

/// End all `CursorItem` tracking slots for `coro_uid` when its last cursor holder is freed.
pub fn end_cursor_items(coro_uid: u64, alloc: &mut Allocations) {
    let wt = alloc.parts().0;
    if wt.live == 0 {
        return;
    }
    let t = &mut wt.inner;
    for i in 0..t.slots.len() {
        if t.slots[i].live && t.slots[i].owner == Owner::CursorItem(coro_uid) {
            free_slot(t, &mut wt.live, i);
        }
    }
}

fn call_of(op: u32, db: &DbRef, target: u32) -> WalkCall {
    WalkCall {
        op,
        store_nr: u32::from(db.store_nr),
        rec: db.rec,
        pos: db.pos,
        target,
        ..WalkCall::default()
    }
}

/// Work `c` out on this context's walks and on every peer but `except` (the unit that made the
/// move, which has applied it to its own): the one place a move reaches every walk of the
/// context, wherever it runs (`@FR-C-Own`, loft#2843).  For [`WALK_REORDERED`], whether any of
/// them walks the vector.
pub fn moved(alloc: &mut Allocations, c: &WalkCall, except: usize) -> bool {
    let wt = alloc.parts().0;
    let mut walked = wt.live != 0 && apply_own(wt, c);
    for p in &wt.peers {
        // SAFETY: the unit's live count and entry, registered by the unit for this context,
        // which it outlives (`HostedContexts` ends a unit's context when the `Stores` drops).
        if p.unit != except && unsafe { *(p.live as *const u32) } != 0 {
            walked |= unsafe { (p.apply)(p.unit as *mut std::ffi::c_void, c) } != 0;
        }
    }
    walked
}

/// The move `c` on this context's own walks.
fn apply_own(wt: &mut WalkTable, c: &WalkCall) -> bool {
    let store_nr = c.store_nr as u16;
    let target = c.target;
    let t = &mut wt.inner;
    match c.op {
        WALK_ALLOCATED => {
            let new_rec = c.a as u32;
            for s in &mut t.slots {
                if s.live
                    && s.vec_rec == 0
                    && s.store_nr == store_nr
                    && s.holder.rec == c.rec
                    && s.holder.pos == c.pos
                {
                    s.vec_rec = new_rec;
                }
            }
        }
        WALK_REKEY => {
            let (old_rec, new_rec) = (c.a as u32, c.b as u32);
            for s in t
                .slots
                .iter_mut()
                .filter(|s| s.live && s.store_nr == store_nr)
            {
                if s.vec_rec == old_rec {
                    s.vec_rec = new_rec;
                }
                if s.holder.store_nr == store_nr && s.holder.rec == old_rec {
                    s.holder.rec = new_rec;
                }
            }
        }
        WALK_INSERTED => inserted_on(t, c),
        WALK_REMOVED => removed_on(t, c),
        WALK_CLEARED => {
            for s in &mut t.slots {
                if !s.live || s.store_nr != store_nr {
                    continue;
                }
                let matches_vec = (target != 0 && s.vec_rec == target)
                    || (s.holder.rec == c.rec && s.holder.pos == c.pos);
                if matches_vec {
                    clear_slot(s, c.flag != 0);
                }
            }
        }
        WALK_KEEP_RANGE => {
            let lo = c.a.max(0);
            let kept = c.b.max(0);
            for s in &mut t.slots {
                if s.live && s.store_nr == store_nr && s.vec_rec == target && s.place != EXHAUSTED {
                    keep_range_slot(s, lo, kept);
                }
            }
        }
        WALK_ROTATED => {
            let k = c.a;
            for s in &mut t.slots {
                if s.live && s.store_nr == store_nr && s.vec_rec == target {
                    // A rotation moves the walk's element, it does not remove it.
                    let gone = s.gone;
                    apply_removed_slot(s, 0);
                    apply_inserted_slot(s, k - 1, 1);
                    s.gone = gone;
                }
            }
        }
        WALK_REORDERED => return walks_vector(t, c),
        _ => {}
    }
    false
}

/// An insert of `c.b` elements at `c.a` on the walks over the vector, and on walks whose
/// holder sits in it behind the insert.
fn inserted_on(t: &mut Table, c: &WalkCall) {
    let (store_nr, target) = (c.store_nr as u16, c.target);
    let (at, count, elem_size) = (c.a, c.b, c.flag);
    for s in &mut t.slots {
        if !s.live || s.store_nr != store_nr {
            continue;
        }
        let matches_vec = (target != 0 && s.vec_rec == target)
            || (s.vec_rec == 0 && s.holder.rec == c.rec && s.holder.pos == c.pos);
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

/// A removal at `c.a` on the walks over the vector, and on walks whose holder sits in it
/// behind the removed element.
fn removed_on(t: &mut Table, c: &WalkCall) {
    let (store_nr, target) = (c.store_nr as u16, c.target);
    let (at, elem_size) = (c.a, c.flag);
    for s in &mut t.slots {
        if !s.live || s.store_nr != store_nr {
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

/// Whether a walk runs over the vector `c` names, a reorder of which it would not survive.
fn walks_vector(t: &Table, c: &WalkCall) -> bool {
    let (store_nr, target) = (c.store_nr as u16, c.target);
    t.slots.iter().any(|s| {
        s.live
            && s.store_nr == store_nr
            && ((target != 0 && s.vec_rec == target)
                || (target == 0
                    && s.vec_rec == 0
                    && s.holder.rec == c.rec
                    && s.holder.pos == c.pos))
    })
}

/// A walk over a vector that was cleared: it ends, and with `reset_rec` the vector's record went.
fn clear_slot(s: &mut Slot, reset_rec: bool) {
    s.place = -1;
    s.item_at = -1;
    s.gone = false;
    s.lo = 0;
    if s.hi != OPEN_HI {
        s.hi = 0;
    }
    if reset_rec {
        s.vec_rec = 0;
    }
}

/// A walk over a vector cut down to its elements `lo..lo + kept`, which now start at 0.
fn keep_range_slot(s: &mut Slot, lo: i64, kept: i64) {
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

/// The backing record of the vector at `db`, worked out only when some walk may care.
fn target_of(db: &DbRef, alloc: &Allocations) -> u32 {
    vec_rec_and_len(db, alloc.view().1).0
}

/// Record that an initially empty vector slot `db` (`vec_rec == 0`) claimed its backing record
/// `new_rec`.
#[inline]
pub fn allocated(db: &DbRef, new_rec: u32, alloc: &mut Allocations) {
    if new_rec == 0 || db.is_null() || !alloc.view().0.watched() {
        return;
    }
    let mut c = call_of(WALK_ALLOCATED, db, 0);
    c.a = i64::from(new_rec);
    moved(alloc, &c, 0);
}

/// Re-key walks when a vector's backing record `old_rec` in `store_nr` resizes to `new_rec`,
/// updating both direct walks on `old_rec` and inner walks whose holder element lived inside
/// `old_rec`.
#[inline]
pub fn rekey(store_nr: u16, old_rec: u32, new_rec: u32, alloc: &mut Allocations) {
    if old_rec == 0 || new_rec == 0 || old_rec == new_rec || !alloc.view().0.watched() {
        return;
    }
    let c = WalkCall {
        op: WALK_REKEY,
        store_nr: u32::from(store_nr),
        a: i64::from(old_rec),
        b: i64::from(new_rec),
        ..WalkCall::default()
    };
    moved(alloc, &c, 0);
}

fn apply_inserted_slot(s: &mut Slot, at: i64, count: i64) {
    if count <= 0 || s.place == EXHAUSTED {
        return;
    }
    // An insert behind the walk moves its place.  Where the walk's element was removed since
    // the step, the walk stands in the gap it left, and an insert into that gap is behind it:
    // as if inserted before the element (`@FR-I-Position`).
    let behind = if s.rev {
        at < s.place || (at == s.place && !s.gone)
    } else {
        at <= s.place || (s.gone && at == s.place + 1)
    };
    if behind {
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
            s.gone = true;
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
pub fn inserted(db: &DbRef, at: i64, count: i64, elem_size: u32, alloc: &mut Allocations) {
    if count <= 0 || db.is_null() || !alloc.view().0.watched() {
        return;
    }
    let mut c = call_of(WALK_INSERTED, db, target_of(db, alloc));
    c.a = at;
    c.b = count;
    c.flag = elem_size;
    moved(alloc, &c, 0);
}

/// Called after the element at index `at` in `db` is removed: the walks over `db` step back.
pub fn removed(db: &DbRef, at: i64, elem_size: u32, alloc: &mut Allocations) {
    if at < 0 || db.is_null() || !alloc.view().0.watched() {
        return;
    }
    let target = target_of(db, alloc);
    if target == 0 {
        return;
    }
    let mut c = call_of(WALK_REMOVED, db, target);
    c.a = at;
    c.flag = elem_size;
    moved(alloc, &c, 0);
}

/// Called after every element of `db` is removed (`clear`).  When `reset_rec` is true (`clear_vector_release`'s
/// 1-field root store reset), `vec_rec` is also zeroed so the subsequent `pre_alloc_vector` or
/// first push re-binds it via [`allocated`].
pub fn cleared_mode(db: &DbRef, alloc: &mut Allocations, reset_rec: bool) {
    if db.is_null() || !alloc.view().0.watched() {
        return;
    }
    let mut c = call_of(WALK_CLEARED, db, target_of(db, alloc));
    c.flag = u32::from(reset_rec);
    moved(alloc, &c, 0);
}

#[inline]
pub fn cleared(db: &DbRef, alloc: &mut Allocations) {
    cleared_mode(db, alloc, false);
}

/// Only elements `[lo, lo + kept)` of `db` were kept in place (`keep_vector_range` /
/// `vector_keep_range`).
pub fn keep_range(db: &DbRef, lo: i64, kept: i64, alloc: &mut Allocations) {
    if db.is_null() || !alloc.view().0.watched() {
        return;
    }
    let target = target_of(db, alloc);
    if target == 0 {
        return;
    }
    let mut c = call_of(WALK_KEEP_RANGE, db, target);
    c.a = lo;
    c.b = kept;
    moved(alloc, &c, 0);
}

/// `@FR-R-Rotate` (`rotate_into` / `rotate_from_parts`): called after element 0 is removed and a
/// replacement appended at `k - 1`.
pub fn rotated_left_one(db: &DbRef, k: i64, alloc: &mut Allocations) {
    if k < 1 || db.is_null() || !alloc.view().0.watched() {
        return;
    }
    let target = target_of(db, alloc);
    if target == 0 {
        return;
    }
    let mut c = call_of(WALK_ROTATED, db, target);
    c.a = k;
    moved(alloc, &c, 0);
}

/// Halt when `db` is reordered (`sort`, `sort_by`, `reverse`) while a walk over it is live,
/// this context's or a hosted unit's.
///
/// # Panics
/// Panics if any live walk is registered on `db`.
pub fn reordered(db: &DbRef, alloc: &mut Allocations) {
    assert!(
        !is_walked(db, alloc, 0),
        "cannot reorder a vector (sort, sort_by or reverse) while a walk over it was running \
         — reorder it after the walk"
    );
}

/// Whether a live walk runs over `db`: this context's, or a hosted unit's other than `except`.
/// A unit asks it of a reorder it makes, and halts in its own way (a panic must not cross into
/// its frames).
pub fn is_walked(db: &DbRef, alloc: &mut Allocations, except: usize) -> bool {
    if db.is_null() || db.rec == 0 || db.pos == 0 || !alloc.view().0.watched() {
        return false;
    }
    let c = call_of(WALK_REORDERED, db, target_of(db, alloc));
    moved(alloc, &c, except)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector;

    fn make_int_vec(vals: &[i64]) -> (crate::database::Allocations, DbRef) {
        let mut store = Store::new(32);
        store.live = true;
        let root = store.claim(4);
        store.set_u32_raw(root, 8, 0);
        let mut stores = crate::database::Allocations::from(vec![store]);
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
        let w = begin(&db, 0, OPEN_HI, false, Owner::Frame(1), 1, &mut stores);
        assert_eq!(step(w, &db, &mut stores), 0);
        assert_eq!(step(w, &db, &mut stores), 1);
        assert_eq!(item_at(w, &stores), 1);
        assert!(vector::remove_vector(&db, 8, 0, &mut stores));
        assert_eq!(item_at(w, &stores), 0);
        assert_eq!(step(w, &db, &mut stores), 1); // element 30 at new index 1
        let ins = vector::insert_vector(&db, 8, 0, &mut stores);
        stores[0].set_long(ins.rec, ins.pos, 99);
        assert_eq!(step(w, &db, &mut stores), 3); // element 40 shifted to index 3
        assert!(is_last(w, &db, &stores));
        assert_eq!(step(w, &db, &mut stores), EXHAUSTED);
        reset(&mut stores);
    }

    #[test]
    fn coroutine_walk_survives_end_frame() {
        let (mut stores, db) = make_int_vec(&[1, 2, 3]);
        let wc = begin(&db, 0, OPEN_HI, false, Owner::Coroutine(77), 1, &mut stores);
        let wf = begin(&db, 0, OPEN_HI, false, Owner::Frame(2), 2, &mut stores);
        assert_eq!(step(wc, &db, &mut stores), 0);
        assert_eq!(step(wf, &db, &mut stores), 0);
        end_frame(2, &mut stores);
        assert_eq!(step(wf, &db, &mut stores), EXHAUSTED);
        assert_eq!(step(wc, &db, &mut stores), 1);
        end_coroutine(77, &mut stores);
        assert_eq!(step(wc, &db, &mut stores), EXHAUSTED);
        reset(&mut stores);
    }
}
