// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F51, @PLN254 Part 13.11a — `State`-level 256-byte differential reverse-stepping.

//! Pairs [`crate::database::reverse::StoresShadow`] with VM register snapshots, 256-byte
//! differential tracking of stack-resident `String` locals, deep-owned suspended coroutine
//! frames, and cumulative `Str` argument-view rebasing, bounded in both steps
//! (`LOFT_REVERSE_DEPTH`, default 200) and bytes (`LOFT_REVERSE_BYTES`, default 64 MiB).

use super::{
    CallFrame, CoroutineFrame, CoroutineStatus, CursorPosSlot, CursorRemoveSlot, LocalState, State,
    reverse_depth_from_env, stack_base_of,
};
use crate::data::{Context, Data, Type};
use crate::database::reverse::{Diff256, StoreDelta, StoresShadow, StoresTableSnap};
use crate::keys::{DbRef, Str};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

const DEFAULT_REVERSE_BYTES: usize = 64 << 20;

#[must_use]
pub(super) fn reverse_bytes_from_env() -> usize {
    std::env::var("LOFT_REVERSE_BYTES")
        .ok()
        .and_then(|raw| parse_byte_bound(&raw))
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_REVERSE_BYTES)
}

fn parse_byte_bound(raw: &str) -> Option<usize> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (num, shift) = match s.as_bytes().last().copied() {
        Some(b'k' | b'K') => (&s[..s.len() - 1], 10u32),
        Some(b'm' | b'M') => (&s[..s.len() - 1], 20u32),
        Some(b'g' | b'G') => (&s[..s.len() - 1], 30u32),
        _ => (s, 0u32),
    };
    num.trim()
        .parse::<usize>()
        .ok()
        .and_then(|v| v.checked_shl(shift))
}

#[derive(Clone)]
struct ShadowText {
    is_null: bool,
    ptr: usize,
    cap: usize,
    bytes: Vec<u8>,
}

enum TextSlotDelta {
    /// Slot `at` did not hold a `String` before the step and was initialized during it.
    Created { at: u32 },
    /// Slot `at` held a `String` before the step and was freed during it.
    Removed {
        at: u32,
        old_is_null: bool,
        old_ptr: usize,
        old_bytes: Vec<u8>,
    },
    /// Slot `at` held a `String` before and after the step, and its buffer/content changed.
    Changed {
        at: u32,
        old_is_null: bool,
        old_ptr: usize,
        old_len: usize,
        diff: Diff256,
    },
}

impl TextSlotDelta {
    fn byte_cost(&self) -> usize {
        match self {
            Self::Created { .. } => std::mem::size_of::<Self>(),
            Self::Removed { old_bytes, .. } => std::mem::size_of::<Self>() + old_bytes.len(),
            Self::Changed { diff, .. } => std::mem::size_of::<Self>() + diff.byte_cost(),
        }
    }
}

/// Deep-owned snapshot of `State.coroutines` whose `Drop` frees any `String`s embedded in
/// `Suspended` coroutine frames' `stack_bytes` when an entry is evicted or cleared.
struct OwnedCoroSnapshot {
    frames: Vec<Option<Box<CoroutineFrame>>>,
    /// Per-slot text-local offsets from `gen_facts::text_local_slots(def)`.
    text_slots: Vec<Vec<u16>>,
}

impl OwnedCoroSnapshot {
    fn capture(state: &State) -> Self {
        let data = state.data_ptr.get();
        let mut frames = Vec::with_capacity(state.coroutines.len());
        let mut text_slots = Vec::with_capacity(state.coroutines.len());
        for entry in &state.coroutines {
            let Some(frame) = entry else {
                frames.push(None);
                text_slots.push(Vec::new());
                continue;
            };
            let slots: Vec<u16> = data
                .and_then(|d| d.definitions.get(frame.d_nr as usize))
                .map(crate::gen_facts::text_local_slots)
                .unwrap_or_default();
            let mut cloned = frame.clone();
            match cloned.status {
                CoroutineStatus::Suspended => {
                    for &slot in &slots {
                        let off = slot as usize;
                        if off + std::mem::size_of::<String>() > cloned.stack_bytes.len() {
                            continue;
                        }
                        let ptr_val: usize = unsafe {
                            std::ptr::read_unaligned(
                                cloned.stack_bytes.as_ptr().add(off).cast::<usize>(),
                            )
                        };
                        if ptr_val == 0 {
                            continue;
                        }
                        // Clone the String into an independent heap buffer without dropping
                        // the live coroutine's String.
                        let fresh = unsafe {
                            let orig = std::mem::ManuallyDrop::new(std::ptr::read_unaligned(
                                cloned.stack_bytes.as_ptr().add(off).cast::<String>(),
                            ));
                            if crate::text_null::is_null(orig.as_str()) {
                                crate::text_null::null_string()
                            } else {
                                String::from(orig.as_str())
                            }
                        };
                        unsafe {
                            std::ptr::write_unaligned(
                                cloned.stack_bytes.as_mut_ptr().add(off).cast::<String>(),
                                fresh,
                            );
                        }
                    }
                }
                CoroutineStatus::Running => {
                    // Live text locals of a running coroutine sit on `stack_cur` (tracked by
                    // `stack_text_shadow`); zero stale copies in `stack_bytes`.
                    for &slot in &slots {
                        let off = slot as usize;
                        if off + std::mem::size_of::<String>() <= cloned.stack_bytes.len() {
                            unsafe {
                                std::ptr::write_bytes(
                                    cloned.stack_bytes.as_mut_ptr().add(off),
                                    0,
                                    std::mem::size_of::<String>(),
                                );
                            }
                        }
                    }
                }
                CoroutineStatus::Created | CoroutineStatus::Exhausted => {}
            }
            frames.push(Some(cloned));
            text_slots.push(slots);
        }
        Self { frames, text_slots }
    }

    fn take_frames(&mut self) -> Vec<Option<Box<CoroutineFrame>>> {
        self.text_slots.clear();
        std::mem::take(&mut self.frames)
    }

    fn byte_cost(&self) -> usize {
        self.frames
            .iter()
            .filter_map(|e| e.as_deref())
            .map(|f| {
                std::mem::size_of::<CoroutineFrame>()
                    + f.stack_bytes.len()
                    + f.text_owned
                        .iter()
                        .map(|(_, s)| s.len() + 32)
                        .sum::<usize>()
                    + f.call_frames.len() * std::mem::size_of::<CallFrame>()
                    + f.held.len() * std::mem::size_of::<DbRef>()
            })
            .sum()
    }
}

impl Drop for OwnedCoroSnapshot {
    fn drop(&mut self) {
        for (idx, entry) in self.frames.iter_mut().enumerate() {
            let Some(frame) = entry else {
                continue;
            };
            if frame.status != CoroutineStatus::Suspended {
                continue;
            }
            let Some(slots) = self.text_slots.get(idx) else {
                continue;
            };
            for &slot in slots {
                let off = slot as usize;
                if off + std::mem::size_of::<String>() > frame.stack_bytes.len() {
                    continue;
                }
                let ptr_val: usize = unsafe {
                    std::ptr::read_unaligned(frame.stack_bytes.as_ptr().add(off).cast::<usize>())
                };
                if ptr_val == 0 {
                    continue;
                }
                unsafe {
                    let s = std::ptr::read_unaligned(
                        frame.stack_bytes.as_ptr().add(off).cast::<String>(),
                    );
                    drop(s);
                    std::ptr::write_bytes(
                        frame.stack_bytes.as_mut_ptr().add(off),
                        0,
                        std::mem::size_of::<String>(),
                    );
                }
            }
        }
    }
}

/// Execution-mutable VM registers captured at the start of a step.
struct StateRegs {
    stores_table: StoresTableSnap,
    code_pos: u32,
    call_stack: Vec<CallFrame>,
    stack_cur: DbRef,
    stack_high: u32,
    stack_pos: u32,
    stack_cap_bytes: u32,
    arguments: u16,
    text_positions: BTreeSet<u32>,
    coroutines: OwnedCoroSnapshot,
    active_coroutines: Vec<usize>,
    coroutine_generation: u32,
    cursor_counts: HashMap<(u16, u32, u32), (i64, u32)>,
    gen_closures: HashMap<(u16, u32, u32), Vec<(u32, DbRef)>>,
    cursor_stash: HashMap<(u16, u32, u32), Option<(Vec<u8>, u32)>>,
    cursor_removes: HashMap<(u16, u32, u32), CursorRemoveSlot>,
    cursor_positions: HashMap<(u16, u32, u32), CursorPosSlot>,
    peek_pending: HashSet<(u16, u32, u32)>,
    fnref_work: Vec<(u32, DbRef)>,
    halt_floor: usize,
    reentry_floor: usize,
}

impl StateRegs {
    fn capture(state: &State) -> Self {
        Self {
            stores_table: StoresTableSnap::capture(&state.database),
            code_pos: state.code_pos,
            call_stack: state.call_stack.clone(),
            stack_cur: state.stack_cur,
            stack_high: state.stack_high,
            stack_pos: state.stack_pos,
            stack_cap_bytes: state.stack_cap_bytes,
            arguments: state.arguments,
            text_positions: state.text_positions.clone(),
            coroutines: OwnedCoroSnapshot::capture(state),
            active_coroutines: state.active_coroutines.clone(),
            coroutine_generation: state.coroutine_generation,
            cursor_counts: state.cursor_counts.clone(),
            gen_closures: state.gen_closures.clone(),
            cursor_stash: state.cursor_stash.clone(),
            cursor_removes: state.cursor_removes.clone(),
            cursor_positions: state.cursor_positions.clone(),
            peek_pending: state.peek_pending.clone(),
            fnref_work: state.fnref_work.clone(),
            halt_floor: state.halt_floor,
            reentry_floor: state.reentry_floor,
        }
    }

    fn byte_cost(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.stores_table.byte_cost()
            + self.call_stack.len() * std::mem::size_of::<CallFrame>()
            + self.text_positions.len() * 16
            + self.coroutines.byte_cost()
            + self.active_coroutines.len() * std::mem::size_of::<usize>()
    }
}

struct PauseFold {
    old_allocs_len: usize,
    store_deltas: Vec<StoreDelta>,
    text_deltas: Vec<TextSlotDelta>,
}

impl PauseFold {
    fn byte_cost(&self) -> usize {
        self.store_deltas
            .iter()
            .map(StoreDelta::byte_cost)
            .sum::<usize>()
            + self
                .text_deltas
                .iter()
                .map(TextSlotDelta::byte_cost)
                .sum::<usize>()
    }
}

struct ReverseStep {
    regs: StateRegs,
    old_allocs_len: usize,
    store_deltas: Vec<StoreDelta>,
    text_deltas: Vec<TextSlotDelta>,
    pause_folds: Vec<PauseFold>,
    byte_cost: usize,
}

#[derive(Clone, Copy)]
struct StrReloc {
    old_ptr: usize,
    old_len: usize,
    new_ptr: usize,
    new_len: usize,
}

/// Differential reverse-stepping state owned by [`crate::debugger::Debugger`].
#[derive(Default)]
pub(crate) struct ReverseState {
    shadow: StoresShadow,
    text_shadow: BTreeMap<u32, ShadowText>,
    ring: VecDeque<ReverseStep>,
    ring_bytes: usize,
    max_steps: usize,
    max_bytes: usize,
    pending_regs: Option<StateRegs>,
    dirty_pause: bool,
    relocs: Vec<StrReloc>,
}

impl std::fmt::Debug for ReverseState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ReverseState(steps={}, ring_bytes={}, max_steps={}, max_bytes={})",
            self.ring.len(),
            self.ring_bytes,
            self.max_steps,
            self.max_bytes
        )
    }
}

impl ReverseState {
    pub(crate) fn clear(&mut self) {
        self.shadow.clear();
        self.text_shadow.clear();
        self.ring.clear();
        self.ring.shrink_to_fit();
        self.ring_bytes = 0;
        self.pending_regs = None;
        self.dirty_pause = false;
        self.relocs.clear();
    }

    pub(crate) fn ensure_limits(&mut self, cap_hint: usize) {
        if self.max_steps == 0 {
            self.max_steps = if cap_hint > 0 {
                cap_hint
            } else {
                reverse_depth_from_env()
            };
        }
        if self.max_bytes == 0 {
            self.max_bytes = reverse_bytes_from_env();
        }
    }

    pub(crate) fn set_max_steps(&mut self, depth: usize) {
        self.max_steps = depth.max(1);
        self.trim_to_limits();
    }

    pub(crate) fn set_max_bytes(&mut self, bytes: usize) {
        self.max_bytes = bytes.max(1);
        self.trim_to_limits();
    }

    fn trim_to_limits(&mut self) {
        while self.max_steps > 0 && self.ring.len() > self.max_steps {
            if let Some(old) = self.ring.pop_front() {
                self.ring_bytes = self.ring_bytes.saturating_sub(old.byte_cost);
            }
        }
        while self.max_bytes > 0 && self.ring_bytes > self.max_bytes && !self.ring.is_empty() {
            if let Some(old) = self.ring.pop_front() {
                self.ring_bytes = self.ring_bytes.saturating_sub(old.byte_cost);
            }
        }
    }

    #[must_use]
    pub(crate) fn ring_len(&self) -> usize {
        self.ring.len()
    }

    #[must_use]
    pub(crate) fn ring_bytes(&self) -> usize {
        self.ring_bytes
    }

    #[must_use]
    pub(crate) fn total_bytes(&self) -> usize {
        self.shadow.shadow_bytes()
            + self
                .text_shadow
                .values()
                .map(|t| std::mem::size_of::<ShadowText>() + t.bytes.capacity())
                .sum::<usize>()
            + self.ring_bytes
    }

    pub(crate) fn mark_dirty_pause(&mut self) {
        if self.shadow.is_initialized() {
            self.dirty_pause = true;
        }
    }

    fn prune_reloc_overlap(&mut self, ptr: usize, cap: usize) {
        if cap == 0 || self.relocs.is_empty() {
            return;
        }
        let end = ptr.saturating_add(cap);
        self.relocs.retain(|r| {
            let r_end = r.old_ptr.saturating_add(r.old_len.max(1));
            !(ptr < r_end && r.old_ptr < end)
        });
    }

    fn add_reloc(&mut self, old_ptr: usize, old_len: usize, new_ptr: usize, new_len: usize) {
        if old_ptr == 0 || new_ptr == 0 || old_ptr == new_ptr {
            return;
        }
        for r in &mut self.relocs {
            if r.new_ptr == old_ptr {
                r.new_ptr = new_ptr;
                r.new_len = new_len;
            }
        }
        if let Some(existing) = self.relocs.iter_mut().find(|r| r.old_ptr == old_ptr) {
            existing.old_len = old_len;
            existing.new_ptr = new_ptr;
            existing.new_len = new_len;
        } else {
            self.relocs.push(StrReloc {
                old_ptr,
                old_len,
                new_ptr,
                new_len,
            });
        }
    }

    fn read_stack_text(state: &State, at: u32) -> ShadowText {
        let s = state
            .database
            .store(&state.stack_cur)
            .addr::<String>(state.stack_cur.rec, at);
        let is_null = crate::text_null::is_null(s.as_str());
        ShadowText {
            is_null,
            ptr: s.as_ptr() as usize,
            cap: s.capacity(),
            bytes: if is_null {
                Vec::new()
            } else {
                s.as_bytes().to_vec()
            },
        }
    }

    fn sync_text_shadow_fresh(&mut self, state: &State) {
        self.text_shadow.clear();
        for &at in &state.text_positions {
            let st = Self::read_stack_text(state, at);
            self.prune_reloc_overlap(st.ptr, st.cap);
            self.text_shadow.insert(at, st);
        }
    }

    fn diff_and_advance_texts(&mut self, state: &State) -> Vec<TextSlotDelta> {
        let mut deltas = Vec::new();
        let old_keys: Vec<u32> = self.text_shadow.keys().copied().collect();
        for at in old_keys {
            if !state.text_positions.contains(&at)
                && let Some(old) = self.text_shadow.remove(&at)
            {
                deltas.push(TextSlotDelta::Removed {
                    at,
                    old_is_null: old.is_null,
                    old_ptr: old.ptr,
                    old_bytes: old.bytes,
                });
            }
        }

        for &at in &state.text_positions {
            let cur = state
                .database
                .store(&state.stack_cur)
                .addr::<String>(state.stack_cur.rec, at);
            let new_is_null = crate::text_null::is_null(cur.as_str());
            let new_ptr = cur.as_ptr() as usize;
            let new_cap = cur.capacity();
            let cur_bytes: &[u8] = if new_is_null { &[] } else { cur.as_bytes() };
            self.prune_reloc_overlap(new_ptr, new_cap);

            if let Some(sh) = self.text_shadow.get_mut(&at) {
                let old_is_null = sh.is_null;
                let old_ptr = sh.ptr;
                let old_cap = sh.cap;
                let old_len = sh.bytes.len();
                let diff = Diff256::compare_and_sync(&mut sh.bytes, cur_bytes);
                if old_is_null != new_is_null
                    || old_ptr != new_ptr
                    || old_cap != new_cap
                    || old_len != cur_bytes.len()
                    || !diff.is_empty()
                {
                    sh.is_null = new_is_null;
                    sh.ptr = new_ptr;
                    sh.cap = new_cap;
                    deltas.push(TextSlotDelta::Changed {
                        at,
                        old_is_null,
                        old_ptr,
                        old_len,
                        diff,
                    });
                }
            } else {
                self.text_shadow.insert(
                    at,
                    ShadowText {
                        is_null: new_is_null,
                        ptr: new_ptr,
                        cap: new_cap,
                        bytes: cur_bytes.to_vec(),
                    },
                );
                deltas.push(TextSlotDelta::Created { at });
            }
        }
        deltas
    }

    fn drop_pre_revert_texts(&mut self, state: &mut State, text_deltas: &[TextSlotDelta]) {
        let rec = state.stack_cur.rec;
        for td in text_deltas.iter().rev() {
            match td {
                TextSlotDelta::Created { at } => {
                    let s = state
                        .database
                        .store_mut(&state.stack_cur)
                        .addr_mut::<String>(rec, *at);
                    if !crate::text_null::is_null(s.as_str()) && s.capacity() > 0 {
                        s.clear();
                        s.shrink_to(0);
                    }
                    self.text_shadow.remove(at);
                }
                TextSlotDelta::Changed { at, .. } => {
                    let s = state
                        .database
                        .store_mut(&state.stack_cur)
                        .addr_mut::<String>(rec, *at);
                    if !crate::text_null::is_null(s.as_str()) && s.capacity() > 0 {
                        s.clear();
                        s.shrink_to(0);
                    }
                }
                TextSlotDelta::Removed { .. } => {}
            }
        }
    }

    fn rebuild_post_revert_texts(&mut self, state: &mut State, text_deltas: &[TextSlotDelta]) {
        let stk_nr = state.stack_cur.store_nr;
        let rec = state.stack_cur.rec;
        for td in text_deltas.iter().rev() {
            match td {
                TextSlotDelta::Created { .. } => {}
                TextSlotDelta::Removed {
                    at,
                    old_is_null,
                    old_ptr,
                    old_bytes,
                } => {
                    let s = if *old_is_null {
                        crate::text_null::null_string()
                    } else {
                        String::from_utf8(old_bytes.clone()).unwrap_or_default()
                    };
                    let new_ptr = s.as_ptr() as usize;
                    let new_cap = s.capacity();
                    let new_len = s.len();
                    if !*old_is_null {
                        self.add_reloc(*old_ptr, old_bytes.len(), new_ptr, new_len);
                    }
                    let dst = std::ptr::from_mut(
                        state
                            .database
                            .store_mut(&state.stack_cur)
                            .addr_mut::<String>(rec, *at),
                    );
                    unsafe {
                        std::ptr::write(dst, s);
                        let raw = std::slice::from_raw_parts(
                            dst.cast::<u8>(),
                            std::mem::size_of::<String>(),
                        );
                        self.shadow
                            .write_shadow_bytes(stk_nr, (rec * 8 + *at) as usize, raw);
                    }
                    self.text_shadow.insert(
                        *at,
                        ShadowText {
                            is_null: *old_is_null,
                            ptr: new_ptr,
                            cap: new_cap,
                            bytes: old_bytes.clone(),
                        },
                    );
                }
                TextSlotDelta::Changed {
                    at,
                    old_is_null,
                    old_ptr,
                    old_len,
                    diff,
                } => {
                    let bytes = if let Some(sh) = self.text_shadow.get_mut(at) {
                        sh.bytes.resize(*old_len, 0);
                        diff.revert_single(&mut sh.bytes);
                        sh.is_null = *old_is_null;
                        sh.bytes.clone()
                    } else {
                        Vec::new()
                    };
                    let s = if *old_is_null {
                        crate::text_null::null_string()
                    } else {
                        String::from_utf8(bytes).unwrap_or_default()
                    };
                    let new_ptr = s.as_ptr() as usize;
                    let new_cap = s.capacity();
                    let new_len = s.len();
                    if !*old_is_null {
                        self.add_reloc(*old_ptr, *old_len, new_ptr, new_len);
                    }
                    if let Some(sh) = self.text_shadow.get_mut(at) {
                        sh.ptr = new_ptr;
                        sh.cap = new_cap;
                    }
                    let dst = std::ptr::from_mut(
                        state
                            .database
                            .store_mut(&state.stack_cur)
                            .addr_mut::<String>(rec, *at),
                    );
                    unsafe {
                        std::ptr::write(dst, s);
                        let raw = std::slice::from_raw_parts(
                            dst.cast::<u8>(),
                            std::mem::size_of::<String>(),
                        );
                        self.shadow
                            .write_shadow_bytes(stk_nr, (rec * 8 + *at) as usize, raw);
                    }
                }
            }
        }
    }

    fn write_stack_str_slot(&mut self, state: &mut State, fld: u32, sv: Str) {
        let stk_nr = state.stack_cur.store_nr;
        let rec = state.stack_cur.rec;
        let dst = std::ptr::from_mut(
            state
                .database
                .store_mut(&state.stack_cur)
                .addr_mut::<Str>(rec, fld),
        );
        unsafe {
            std::ptr::write(dst, sv);
            let raw = std::slice::from_raw_parts(dst.cast::<u8>(), std::mem::size_of::<Str>());
            self.shadow
                .write_shadow_bytes(stk_nr, (rec * 8 + fld) as usize, raw);
        }
    }

    fn rebase_active_str_slots(&mut self, state: &mut State, data: &Data) {
        let rec = state.stack_cur.rec;
        let stk_pos = state.stack_cur.pos;

        // 1. Re-point any active (`Running`) coroutine's text argument `Str` slots to its
        //    restored `CoroutineFrame.text_owned` buffers.
        let active: Vec<usize> = state.active_coroutines.clone();
        for idx in active {
            let Some(Some(co)) = state.coroutines.get(idx) else {
                continue;
            };
            let base = co.stack_base;
            let pairs: Vec<(u32, Str)> = co
                .text_owned
                .iter()
                .map(|(off, owned)| (*off, Str::new(owned.as_str())))
                .collect();
            for (off, sv) in pairs {
                self.write_stack_str_slot(state, stk_pos + base + off, sv);
            }
        }

        // 2. Rebase any `Str` argument / borrow slot in active `call_stack` frames or running
        //    coroutine frames that pointed into a relocated caller `String`.
        if self.relocs.is_empty() {
            return;
        }
        let mut frame_bases: Vec<(u32, u32)> = state
            .call_stack
            .iter()
            .map(|f| (f.d_nr, f.args_base))
            .collect();
        for &idx in &state.active_coroutines {
            if let Some(Some(co)) = state.coroutines.get(idx) {
                frame_bases.push((co.d_nr, co.stack_base));
            }
        }
        for (d_nr, args_base) in frame_bases {
            if d_nr >= data.definitions() {
                continue;
            }
            let vars = &data.body(d_nr).variables;
            for v in 0..vars.count() {
                if !vars.holds_str(v) || vars.stack(v) == u16::MAX {
                    continue;
                }
                let fld = stk_pos + args_base + u32::from(vars.stack(v));
                if (rec * 8 + fld + std::mem::size_of::<Str>() as u32) as usize
                    > state.database.store(&state.stack_cur).rev_raw_slice().len()
                {
                    continue;
                }
                let cur_str = state.database.store(&state.stack_cur).read::<Str>(rec, fld);
                let p = cur_str.ptr as usize;
                let slen = cur_str.len as usize;
                if p == 0 {
                    continue;
                }
                if let Some(patched) = self.relocs.iter().find_map(|rl| {
                    let old_end = rl.old_ptr.saturating_add(rl.old_len.max(1));
                    (p >= rl.old_ptr && p < old_end && (p - rl.old_ptr) + slen <= rl.new_len).then(
                        || Str {
                            ptr: (rl.new_ptr + (p - rl.old_ptr)) as *const u8,
                            len: cur_str.len,
                        },
                    )
                }) {
                    self.write_stack_str_slot(state, fld, patched);
                }
            }
        }
    }

    fn fold_dirty_pause_into_ring(&mut self, state: &State) -> bool {
        if !self.dirty_pause {
            return true;
        }
        self.dirty_pause = false;
        if self.ring.is_empty() {
            self.shadow.clear();
            if !self.shadow.ensure_initialized(&state.database) {
                self.clear();
                return false;
            }
            self.sync_text_shadow_fresh(state);
            return true;
        }
        let Some((old_allocs_len, store_deltas)) = self.shadow.diff_and_advance(&state.database)
        else {
            self.clear();
            return false;
        };
        let text_deltas = self.diff_and_advance_texts(state);
        if !store_deltas.is_empty() || !text_deltas.is_empty() {
            let fold = PauseFold {
                old_allocs_len,
                store_deltas,
                text_deltas,
            };
            let extra = fold.byte_cost();
            if let Some(top) = self.ring.back_mut() {
                top.byte_cost += extra;
                top.pause_folds.push(fold);
                self.ring_bytes += extra;
            }
            self.trim_to_limits();
        }
        true
    }

    fn revert_dirty_pause_in_place(&mut self, state: &mut State) {
        if !self.dirty_pause || !self.shadow.is_initialized() {
            self.dirty_pause = false;
            return;
        }
        self.dirty_pause = false;
        let Some((old_allocs_len, store_deltas)) = self.shadow.diff_and_advance(&state.database)
        else {
            self.clear();
            return;
        };
        let text_deltas = self.diff_and_advance_texts(state);
        if !store_deltas.is_empty() || !text_deltas.is_empty() {
            self.revert_step_stores_and_texts(state, old_allocs_len, &store_deltas, &text_deltas);
        }
    }

    /// Revert one layer of `(store_deltas, text_deltas)` while preserving the live 24-byte
    /// `String` headers of any active `text_shadow` slots that did not change in `text_deltas`
    /// (so a 256-byte `stack_cur` block reverted for a neighboring scalar never overwrites a
    /// relocated `String` header with a stale pre-relocation pointer).
    fn revert_step_stores_and_texts(
        &mut self,
        state: &mut State,
        old_allocs_len: usize,
        store_deltas: &[StoreDelta],
        text_deltas: &[TextSlotDelta],
    ) {
        let stk_nr = state.stack_cur.store_nr;
        let rec = state.stack_cur.rec;
        let touched: HashSet<u32> = text_deltas
            .iter()
            .map(|td| match td {
                TextSlotDelta::Created { at }
                | TextSlotDelta::Removed { at, .. }
                | TextSlotDelta::Changed { at, .. } => *at,
            })
            .collect();
        let mut preserved: Vec<(u32, [u8; std::mem::size_of::<String>()])> = Vec::new();
        for &at in self.text_shadow.keys() {
            if touched.contains(&at) {
                continue;
            }
            let byte_off = (rec * 8 + at) as usize;
            let raw = state.database.store(&state.stack_cur).rev_raw_slice();
            if byte_off + std::mem::size_of::<String>() <= raw.len() {
                let mut hdr = [0u8; std::mem::size_of::<String>()];
                hdr.copy_from_slice(&raw[byte_off..byte_off + std::mem::size_of::<String>()]);
                preserved.push((at, hdr));
            }
        }

        self.drop_pre_revert_texts(state, text_deltas);
        self.shadow
            .revert_deltas(&mut state.database, old_allocs_len, store_deltas);

        for (at, hdr) in preserved {
            let byte_off = (rec * 8 + at) as usize;
            let raw = state
                .database
                .store_mut(&state.stack_cur)
                .rev_raw_slice_mut();
            if byte_off + hdr.len() <= raw.len() {
                raw[byte_off..byte_off + hdr.len()].copy_from_slice(&hdr);
                self.shadow.write_shadow_bytes(stk_nr, byte_off, &hdr);
            }
        }

        self.rebuild_post_revert_texts(state, text_deltas);
    }
}

impl State {
    /// Whether `self.text_positions` and `CoroutineFrame::saved_text_positions` are actively
    /// maintained.  Zero cost on normal release runs (`debug.is_none()`).
    #[inline]
    pub(super) fn track_text_positions(&self) -> bool {
        cfg!(debug_assertions) || self.debug.is_some()
    }

    /// Seed `self.text_positions` from currently held text locals on `call_stack` when a
    /// debugger attaches mid-run in a release build where `text_positions` was not tracked yet.
    pub(super) fn seed_text_positions_for_debug(&mut self) {
        if cfg!(debug_assertions) {
            return;
        }
        let Some(data) = self.data_ptr.get() else {
            return;
        };
        let n = self.call_stack.len();
        let stk_pos = self.stack_cur.pos;
        let mut positions = Vec::new();
        if let Some(first) = self.call_stack.first()
            && first.d_nr < data.definitions()
        {
            let mut slot = crate::variables::aligned_stack_step(4);
            for a in data.def(first.d_nr).attributes() {
                if a.hidden
                    && matches!(&a.typedef, Type::RefVar(t) if matches!(t.base(), Type::Text(_)))
                    && slot + 24 <= first.args_base
                {
                    positions.push(stk_pos + slot);
                    slot += self.stack_step(std::mem::size_of::<String>() as u32);
                }
            }
        }
        for i in 0..n {
            let frame = &self.call_stack[i];
            if frame.d_nr == u32::MAX || frame.d_nr >= data.definitions() {
                continue;
            }
            let pc = if i + 1 == n {
                self.code_pos
            } else {
                self.call_stack[i + 1].call_pos
            };
            for off in self.halted_text_slots(frame.d_nr, pc, data) {
                positions.push(stk_pos + frame.args_base + u32::from(off));
            }
        }
        self.text_positions.extend(positions);
    }

    pub(super) fn mark_reverse_dirty(&mut self) {
        if let Some(d) = self.debug.as_deref_mut() {
            d.reverse_state.mark_dirty_pause();
        }
    }

    /// Prepare a differential reverse-step capture right before `debug_step` executes.
    pub(super) fn begin_reverse_step(&mut self) {
        if self.debug.as_deref().is_none_or(|d| !d.reverse) {
            return;
        }
        let Some(mut d) = self.debug.take() else {
            return;
        };
        let cap = d.reverse_cap;
        d.reverse_state.ensure_limits(cap);
        if d.reverse_state.fold_dirty_pause_into_ring(self) {
            let fresh = !d.reverse_state.shadow.is_initialized();
            if d.reverse_state.shadow.ensure_initialized(&self.database) {
                if fresh {
                    d.reverse_state.sync_text_shadow_fresh(self);
                }
                d.reverse_state.pending_regs = Some(StateRegs::capture(self));
            } else {
                d.reverse_state.clear();
            }
        }
        self.debug = Some(d);
    }

    /// Commit the 256-byte block diff produced by the forward step that just finished.
    pub(super) fn commit_reverse_step(&mut self) {
        if self
            .debug
            .as_deref()
            .is_none_or(|d| d.reverse_state.pending_regs.is_none())
        {
            return;
        }
        let Some(mut d) = self.debug.take() else {
            return;
        };
        if let Some(regs) = d.reverse_state.pending_regs.take() {
            if let Some((old_allocs_len, store_deltas)) =
                d.reverse_state.shadow.diff_and_advance(&self.database)
            {
                let text_deltas = d.reverse_state.diff_and_advance_texts(self);
                let byte_cost = std::mem::size_of::<ReverseStep>()
                    + regs.byte_cost()
                    + store_deltas
                        .iter()
                        .map(StoreDelta::byte_cost)
                        .sum::<usize>()
                    + text_deltas
                        .iter()
                        .map(TextSlotDelta::byte_cost)
                        .sum::<usize>();
                let max_bytes = d.reverse_state.max_bytes;
                let max_steps = d.reverse_state.max_steps;
                while max_steps > 0 && d.reverse_state.ring.len() >= max_steps {
                    if let Some(old) = d.reverse_state.ring.pop_front() {
                        d.reverse_state.ring_bytes =
                            d.reverse_state.ring_bytes.saturating_sub(old.byte_cost);
                    }
                }
                if max_bytes > 0 && byte_cost > max_bytes {
                    d.reverse_state.ring.clear();
                    d.reverse_state.ring_bytes = 0;
                } else {
                    while max_bytes > 0
                        && !d.reverse_state.ring.is_empty()
                        && d.reverse_state.ring_bytes + byte_cost > max_bytes
                    {
                        if let Some(old) = d.reverse_state.ring.pop_front() {
                            d.reverse_state.ring_bytes =
                                d.reverse_state.ring_bytes.saturating_sub(old.byte_cost);
                        }
                    }
                    d.reverse_state.ring_bytes += byte_cost;
                    d.reverse_state.ring.push_back(ReverseStep {
                        regs,
                        old_allocs_len,
                        store_deltas,
                        text_deltas,
                        pause_folds: Vec::new(),
                        byte_cost,
                    });
                }
            } else {
                d.reverse_state.clear();
            }
        }
        self.debug = Some(d);
    }

    pub(super) fn step_back_differential(&mut self, data: &Data) -> bool {
        if self
            .debug
            .as_deref()
            .is_none_or(|d| d.reverse_state.ring.is_empty())
        {
            return false;
        }
        let Some(mut d) = self.debug.take() else {
            return false;
        };
        d.reverse_state.pending_regs = None;
        d.reverse_state.revert_dirty_pause_in_place(self);
        let Some(mut step) = d.reverse_state.ring.pop_back() else {
            self.debug = Some(d);
            return false;
        };
        d.reverse_state.ring_bytes = d.reverse_state.ring_bytes.saturating_sub(step.byte_cost);

        // 1. Undo any pause-time edits folded onto this step in LIFO order.
        for fold in step.pause_folds.iter().rev() {
            d.reverse_state.revert_step_stores_and_texts(
                self,
                fold.old_allocs_len,
                &fold.store_deltas,
                &fold.text_deltas,
            );
        }

        // 2. Drop any currently Suspended coroutine frame String buffers before replacing
        //    coroutines, then revert all store 256-byte block deltas and stack Strings.
        let data_ptr = self.data_ptr.clone();
        for entry in &mut self.coroutines {
            if let Some(frame) = entry
                && frame.status == CoroutineStatus::Suspended
            {
                Self::drop_text_locals_in_bytes(frame.d_nr, &mut frame.stack_bytes, &data_ptr);
            }
        }
        d.reverse_state.revert_step_stores_and_texts(
            self,
            step.old_allocs_len,
            &step.store_deltas,
            &step.text_deltas,
        );

        // 3. Restore VM registers and store-table bookkeeping.
        step.regs.stores_table.apply(&mut self.database);
        self.code_pos = step.regs.code_pos;
        self.call_stack = step.regs.call_stack;
        self.stack_cur = step.regs.stack_cur;
        self.stack_high = step.regs.stack_high;
        self.stack_pos = step.regs.stack_pos;
        self.stack_cap_bytes =
            self.database.allocations[self.stack_cur.store_nr as usize].byte_capacity() as u32;
        debug_assert_eq!(self.stack_cap_bytes, step.regs.stack_cap_bytes);
        self.stack_base = stack_base_of(&self.database, &self.stack_cur);
        self.arguments = step.regs.arguments;
        self.text_positions = step.regs.text_positions;
        self.coroutines = step.regs.coroutines.take_frames();
        self.active_coroutines = step.regs.active_coroutines;
        self.coroutine_generation = step.regs.coroutine_generation;
        self.cursor_counts = step.regs.cursor_counts;
        self.gen_closures = step.regs.gen_closures;
        self.cursor_stash = step.regs.cursor_stash;
        self.cursor_removes = step.regs.cursor_removes;
        self.cursor_positions = step.regs.cursor_positions;
        self.peek_pending = step.regs.peek_pending;
        self.fnref_work = step.regs.fnref_work;
        self.halt_floor = step.regs.halt_floor;
        self.reentry_floor = step.regs.reentry_floor;

        // 4. Rebase active Str views in call_stack and active_coroutines.
        d.reverse_state.rebase_active_str_slots(self, data);

        self.debug = Some(d);
        self.refresh_paused_frame(data);
        true
    }

    /// Set the byte bound on the differential reverse-stepping ring (≥ 1 byte), evicting
    /// the oldest retained steps first when the bound shrinks below current ring usage.
    pub fn set_reverse_bytes(&mut self, bytes: usize) {
        self.enable_debug();
        if let Some(d) = self.debug.as_mut() {
            d.reverse_state.set_max_bytes(bytes);
        }
    }

    /// Number of retained steps in the differential reverse ring.
    #[must_use]
    pub fn reverse_ring_len(&self) -> usize {
        self.debug
            .as_deref()
            .map_or(0, |d| d.reverse_state.ring_len())
    }

    /// Total bytes held in the differential reverse step ring (excluding the 1× store shadow).
    #[must_use]
    pub fn reverse_ring_bytes(&self) -> usize {
        self.debug
            .as_deref()
            .map_or(0, |d| d.reverse_state.ring_bytes())
    }

    /// Total bytes held by reverse-stepping (1× store shadow + step ring); 0 when disarmed.
    #[must_use]
    pub fn reverse_total_bytes(&self) -> usize {
        self.debug
            .as_deref()
            .map_or(0, |d| d.reverse_state.total_bytes())
    }

    /// Serialize a whole-memory image of all live program stores and active frame state at a
    /// debugger stop, normalizing raw `String` / `Str` heap addresses on `stack_cur` to their
    /// logical byte contents while preserving every scalar, `DbRef`, and raw heap-store byte
    /// verbatim — the proof-test comparator matching `lil_debug::subject_snapshot`.
    #[must_use]
    pub fn debug_memory_snapshot(&self, data: &Data) -> Vec<u8> {
        let mut out = Vec::new();
        let stk_nr = self.stack_cur.store_nr;
        for (nr, s) in self.database.allocations.iter().enumerate() {
            if !s.live || s.is_reverse_immutable() {
                continue;
            }
            if nr as u16 == stk_nr {
                out.extend_from_slice(&(0x5354_4B00u32 | (nr as u32 & 0xFF)).to_le_bytes());
                let base_off = (self.stack_cur.rec * 8 + self.stack_cur.pos) as usize;
                let active_end = base_off + self.stack_pos as usize;
                let raw = s.rev_raw_slice();
                let end = active_end.min(raw.len());
                // Collect active Str slot offsets so raw pointer bytes normalize to content.
                let mut str_slots: BTreeSet<usize> = BTreeSet::new();
                for (fi, frame) in self.call_stack.iter().enumerate() {
                    if frame.d_nr >= data.definitions() {
                        continue;
                    }
                    let pc = if fi + 1 == self.call_stack.len() {
                        self.code_pos
                    } else {
                        self.call_stack[fi + 1].call_pos
                    };
                    let vars = &data.body(frame.d_nr).variables;
                    for entry in self.frame_view(frame.d_nr, pc, data) {
                        if entry.state == LocalState::Held && vars.holds_str(entry.var_nr) {
                            let ctx = if entry.is_argument {
                                Context::Argument
                            } else {
                                Context::Variable
                            };
                            if crate::variables::size(vars.tp(entry.var_nr), &ctx)
                                == std::mem::size_of::<Str>() as u16
                            {
                                str_slots.insert(
                                    base_off + frame.args_base as usize + usize::from(entry.slot),
                                );
                            }
                        }
                    }
                }
                for &idx in &self.active_coroutines {
                    if let Some(Some(co)) = self.coroutines.get(idx) {
                        for (off, _) in &co.text_owned {
                            str_slots.insert(base_off + co.stack_base as usize + *off as usize);
                        }
                    }
                }
                let text_bytes: BTreeSet<usize> = self
                    .text_positions
                    .iter()
                    .map(|&at| (self.stack_cur.rec * 8 + at) as usize)
                    .collect();
                out.extend_from_slice(&((end.saturating_sub(base_off)) as u32).to_le_bytes());
                let mut pos = base_off;
                while pos < end {
                    if text_bytes.contains(&pos) && pos + std::mem::size_of::<String>() <= end {
                        let fld = (pos - self.stack_cur.rec as usize * 8) as u32;
                        let st = s.addr::<String>(self.stack_cur.rec, fld);
                        if crate::text_null::is_null(st.as_str()) {
                            out.extend_from_slice(&0x544E_554C_4C00_0000u64.to_le_bytes());
                        } else {
                            out.extend_from_slice(&0x5453_5452_534C_4F54u64.to_le_bytes());
                            out.extend_from_slice(&(st.len() as u32).to_le_bytes());
                            out.extend_from_slice(st.as_bytes());
                        }
                        pos += std::mem::size_of::<String>();
                        continue;
                    }
                    if str_slots.contains(&pos) && pos + std::mem::size_of::<Str>() <= end {
                        let fld = (pos - self.stack_cur.rec as usize * 8) as u32;
                        let sv = s.read::<Str>(self.stack_cur.rec, fld);
                        if sv.is_null() {
                            out.extend_from_slice(&0x564E_554C_4C00_0000u64.to_le_bytes());
                        } else {
                            out.extend_from_slice(&0x5653_5452_534C_4F54u64.to_le_bytes());
                            out.extend_from_slice(&sv.len.to_le_bytes());
                            out.extend_from_slice(sv.str().as_bytes());
                        }
                        pos += std::mem::size_of::<Str>();
                        continue;
                    }
                    out.push(raw[pos]);
                    pos += 1;
                }
                continue;
            }
            let meta = s.rev_meta();
            out.extend_from_slice(&(nr as u32).to_le_bytes());
            out.extend_from_slice(&meta.size.to_le_bytes());
            out.extend_from_slice(&meta.known_type.to_le_bytes());
            out.push(meta.read_only);
            out.push(u8::from(meta.released_root));
            out.extend_from_slice(&meta.frame_holds.to_le_bytes());
            out.extend_from_slice(s.rev_raw_slice());
        }
        out
    }
}
