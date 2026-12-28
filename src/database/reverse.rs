// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F51, @PLN254 Part 13.11a — 256-byte differential reverse-stepping over `Stores`.

//! Differential reverse-stepping for [`Stores`]: mirrors `selfhost/crt/shim/loft_diff256.h`
//! and `selfhost/crt/shim/crt_reverse.h`.
//!
//! Beside each live non-const store stands one shadow copy of its bytes as of the last stop.
//! At the next stop the two are compared in blocks of [`DIFF_BLOCK`] (256) bytes: only blocks
//! that differ are recorded in the step's delta (store, offset, old bytes), and the shadow copy
//! takes the new bytes.  Stores created during a step are released back to the allocator on
//! `step_back`; stores released during a step move their shadow buffer into the delta with zero
//! extra copies and come back whole on `step_back`; stores that grew or shrank get their exact
//! word size and metadata back.

use crate::database::Stores;
use crate::keys::DbRef;
use crate::store::{Store, StoreRevMeta};
use crate::walks::WalkTableSnapshot;

/// Block granularity in bytes, matching `LOFT_DIFF_BLOCK` in `selfhost/crt/shim/loft_diff256.h`.
pub const DIFF_BLOCK: usize = 256;

/// Packed 256-byte block differences between a shadow buffer and a live buffer.
#[derive(Clone, Debug, Default)]
pub(crate) struct Diff256 {
    /// `(byte_offset, byte_len, old_bytes_start)` for each differing or truncated block.
    chunks: Vec<(u32, u16, u32)>,
    old_bytes: Vec<u8>,
}

impl Diff256 {
    /// Compare `shadow` (old bytes) against `cur` (new bytes) in [`DIFF_BLOCK`]-byte blocks,
    /// recording the old bytes of every changed or truncated block and updating `shadow` to
    /// match `cur` in place.
    #[must_use]
    pub(crate) fn compare_and_sync(shadow: &mut Vec<u8>, cur: &[u8]) -> Self {
        let old_len = shadow.len();
        let new_len = cur.len();
        let common = old_len.min(new_len);
        let mut out = Self::default();

        let mut off = 0usize;
        while off < common {
            let n = DIFF_BLOCK.min(common - off);
            if shadow[off..off + n] != cur[off..off + n] {
                let start = out.old_bytes.len() as u32;
                out.old_bytes.extend_from_slice(&shadow[off..off + n]);
                out.chunks.push((off as u32, n as u16, start));
                shadow[off..off + n].copy_from_slice(&cur[off..off + n]);
            }
            off += n;
        }

        if old_len > new_len {
            let mut toff = new_len;
            while toff < old_len {
                let n = DIFF_BLOCK.min(old_len - toff);
                let start = out.old_bytes.len() as u32;
                out.old_bytes.extend_from_slice(&shadow[toff..toff + n]);
                out.chunks.push((toff as u32, n as u16, start));
                toff += n;
            }
            shadow.truncate(new_len);
        } else if new_len > old_len {
            shadow.extend_from_slice(&cur[old_len..new_len]);
        }

        out
    }

    /// Revert all recorded chunks in LIFO order onto both `live` and `shadow` (both already
    /// resized to `old_len`).
    pub(crate) fn revert_both(&self, live: &mut [u8], shadow: &mut [u8]) {
        for &(off, len, start) in self.chunks.iter().rev() {
            let off = off as usize;
            let len = len as usize;
            let start = start as usize;
            let src = &self.old_bytes[start..start + len];
            live[off..off + len].copy_from_slice(src);
            shadow[off..off + len].copy_from_slice(src);
        }
    }

    /// Revert all recorded chunks in LIFO order onto a single buffer (already resized to `old_len`).
    pub(crate) fn revert_single(&self, buf: &mut [u8]) {
        for &(off, len, start) in self.chunks.iter().rev() {
            let off = off as usize;
            let len = len as usize;
            let start = start as usize;
            let src = &self.old_bytes[start..start + len];
            buf[off..off + len].copy_from_slice(src);
        }
    }

    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    #[must_use]
    pub(crate) fn byte_cost(&self) -> usize {
        self.chunks.len() * std::mem::size_of::<(u32, u16, u32)>() + self.old_bytes.len()
    }
}

/// Per-store-slot delta within a single step.
pub(crate) enum StoreDelta {
    /// Pooled free slot `nr < old_allocs_len` became live during the step.
    BecameLive {
        nr: u16,
        old_meta: Box<StoreRevMeta>,
    },
    /// Live store `nr` was freed during the step; carries its pre-step metadata and whole bytes.
    Released {
        nr: u16,
        old_meta: Box<StoreRevMeta>,
        old_bytes: Vec<u8>,
    },
    /// Live store `nr` stayed live and had byte and/or metadata changes.
    Modified {
        nr: u16,
        /// Present only when allocator metadata or `size` changed during the step.
        old_meta: Option<Box<StoreRevMeta>>,
        diff: Diff256,
    },
}

impl StoreDelta {
    #[must_use]
    pub(crate) fn byte_cost(&self) -> usize {
        match self {
            Self::BecameLive { old_meta, .. } => {
                std::mem::size_of::<Self>() + old_meta.byte_cost()
            }
            Self::Released {
                old_meta,
                old_bytes,
                ..
            } => std::mem::size_of::<Self>() + old_meta.byte_cost() + old_bytes.len(),
            Self::Modified { old_meta, diff, .. } => {
                std::mem::size_of::<Self>()
                    + old_meta.as_ref().map_or(0, |m| m.byte_cost())
                    + diff.byte_cost()
            }
        }
    }
}

/// Store-table-level registers that execution mutates outside individual `Store` buffers.
#[derive(Clone)]
pub(crate) struct StoresTableSnap {
    pub old_allocs_len: usize,
    pub stack_store_at_zero: bool,
    pub max: u16,
    pub stores_allocated: u64,
    pub alloc_pc: u32,
    pub free_bits: Vec<u64>,
    pub live_scratches: Vec<(DbRef, DbRef)>,
    pub last_filed: Option<(DbRef, DbRef)>,
    pub evacuated: Vec<((DbRef, u16), DbRef)>,
    pub last_json_errors: Vec<String>,
    pub walks: WalkTableSnapshot,
}

impl StoresTableSnap {
    #[must_use]
    pub(crate) fn capture(stores: &Stores) -> Self {
        Self {
            old_allocs_len: stores.allocations.len(),
            stack_store_at_zero: stores.stack_store_at_zero,
            max: stores.max,
            stores_allocated: stores.stores_allocated,
            alloc_pc: stores.alloc_pc,
            free_bits: stores.free_bits.clone(),
            live_scratches: stores.live_scratches.clone(),
            last_filed: stores.last_filed,
            evacuated: stores.evacuated.clone(),
            last_json_errors: stores.last_json_errors.clone(),
            walks: stores.allocations.snapshot_walks(),
        }
    }

    pub(crate) fn apply(&self, stores: &mut Stores) {
        stores.stack_store_at_zero = self.stack_store_at_zero;
        stores.max = self.max;
        stores.stores_allocated = self.stores_allocated;
        stores.alloc_pc = self.alloc_pc;
        stores.free_bits.clone_from(&self.free_bits);
        stores.live_scratches.clone_from(&self.live_scratches);
        stores.last_filed = self.last_filed;
        stores.evacuated.clone_from(&self.evacuated);
        stores.last_json_errors.clone_from(&self.last_json_errors);
        stores.allocations.restore_walks(&self.walks);
        stores.bt_hints = crate::btree::WalkHints::default();
    }

    #[must_use]
    pub(crate) fn byte_cost(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.free_bits.len() * 8
            + self.live_scratches.len() * std::mem::size_of::<(DbRef, DbRef)>()
            + self.evacuated.len() * std::mem::size_of::<((DbRef, u16), DbRef)>()
            + self.last_json_errors.iter().map(String::len).sum::<usize>()
            + self.walks.byte_cost()
    }
}

struct StoreShadow {
    immutable: bool,
    meta: StoreRevMeta,
    /// Empty when `!meta.live` or `immutable`.
    bytes: Vec<u8>,
}

/// Shadow-copy table for all slots in [`Stores::allocations`].
#[derive(Default)]
pub(crate) struct StoresShadow {
    initialized: bool,
    slots: Vec<StoreShadow>,
}

impl std::fmt::Debug for StoresShadow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "StoresShadow(init={}, slots={})",
            self.initialized,
            self.slots.len()
        )
    }
}

impl StoresShadow {
    #[must_use]
    pub(crate) fn is_initialized(&self) -> bool {
        self.initialized
    }

    pub(crate) fn clear(&mut self) {
        self.initialized = false;
        self.slots.clear();
        self.slots.shrink_to_fit();
    }

    #[must_use]
    pub(crate) fn shadow_bytes(&self) -> usize {
        self.slots
            .iter()
            .map(|s| {
                std::mem::size_of::<StoreShadow>()
                    + s.bytes.capacity()
                    + if s.immutable { 0 } else { s.meta.byte_cost() }
            })
            .sum()
    }

    /// Ensure shadow copies exist for `stores`, returning `false` when a file-backed or
    /// foreign store refuses reverse-stepping.
    pub(crate) fn ensure_initialized(&mut self, stores: &Stores) -> bool {
        if stores.allocations.iter().any(Store::is_reverse_unsupported) {
            self.clear();
            return false;
        }
        if self.initialized {
            return true;
        }
        self.slots.clear();
        self.slots.reserve(stores.allocations.len());
        for s in &stores.allocations {
            self.slots.push(Self::build_slot(s));
        }
        self.initialized = true;
        true
    }

    fn build_slot(s: &Store) -> StoreShadow {
        let immutable = s.is_reverse_immutable();
        let meta = s.rev_meta();
        let bytes = if s.live && !immutable {
            s.rev_raw_slice().to_vec()
        } else {
            Vec::new()
        };
        StoreShadow {
            immutable,
            meta,
            bytes,
        }
    }

    /// Compare `stores` against the shadow table, advancing the shadow table to match `stores`
    /// and returning `(old_allocs_len, deltas)`, or `None` if a store became file-backed/foreign.
    pub(crate) fn diff_and_advance(&mut self, stores: &Stores) -> Option<(usize, Vec<StoreDelta>)> {
        if !self.initialized || stores.allocations.iter().any(Store::is_reverse_unsupported) {
            self.clear();
            return None;
        }
        let old_len = self.slots.len();
        let cur_len = stores.allocations.len();
        let common = old_len.min(cur_len);
        let mut deltas = Vec::new();

        for nr in 0..common {
            let s = &stores.allocations[nr];
            let sh = &mut self.slots[nr];
            if sh.immutable && s.is_reverse_immutable() {
                continue;
            }
            let was_live = sh.meta.live;
            let now_live = s.live;
            match (was_live, now_live) {
                (false, false) => {
                    if !s.rev_meta_eq(&sh.meta) {
                        let old_meta = std::mem::replace(&mut sh.meta, s.rev_meta());
                        deltas.push(StoreDelta::Modified {
                            nr: nr as u16,
                            old_meta: Some(Box::new(old_meta)),
                            diff: Diff256::default(),
                        });
                    }
                }
                (false, true) => {
                    sh.immutable = s.is_reverse_immutable();
                    let old_meta = std::mem::replace(&mut sh.meta, s.rev_meta());
                    sh.bytes = if sh.immutable {
                        Vec::new()
                    } else {
                        s.rev_raw_slice().to_vec()
                    };
                    deltas.push(StoreDelta::BecameLive {
                        nr: nr as u16,
                        old_meta: Box::new(old_meta),
                    });
                }
                (true, false) => {
                    let old_meta = std::mem::replace(&mut sh.meta, s.rev_meta());
                    let old_bytes = std::mem::take(&mut sh.bytes);
                    sh.immutable = false;
                    deltas.push(StoreDelta::Released {
                        nr: nr as u16,
                        old_meta: Box::new(old_meta),
                        old_bytes,
                    });
                }
                (true, true) => {
                    let diff = Diff256::compare_and_sync(&mut sh.bytes, s.rev_raw_slice());
                    let old_meta = (!s.rev_meta_eq(&sh.meta))
                        .then(|| Box::new(std::mem::replace(&mut sh.meta, s.rev_meta())));
                    if !diff.is_empty() || old_meta.is_some() {
                        deltas.push(StoreDelta::Modified {
                            nr: nr as u16,
                            old_meta,
                            diff,
                        });
                    }
                }
            }
        }

        if cur_len > old_len {
            for nr in old_len..cur_len {
                self.slots.push(Self::build_slot(&stores.allocations[nr]));
            }
        } else if cur_len < old_len {
            self.slots.truncate(cur_len);
        }

        Some((old_len, deltas))
    }

    /// Revert `(old_allocs_len, deltas)` onto both `stores` and `self`.
    pub(crate) fn revert_deltas(
        &mut self,
        stores: &mut Stores,
        old_allocs_len: usize,
        deltas: &[StoreDelta],
    ) {
        if stores.allocations.len() > old_allocs_len {
            stores.allocations.truncate(old_allocs_len);
        }
        if self.slots.len() > old_allocs_len {
            self.slots.truncate(old_allocs_len);
        }

        for delta in deltas.iter().rev() {
            match delta {
                StoreDelta::BecameLive { nr, old_meta } => {
                    let idx = *nr as usize;
                    let mut sentinel = Store::new(old_meta.size.max(2));
                    sentinel.rev_apply_meta(old_meta);
                    stores.allocations[idx] = sentinel;
                    let sh = &mut self.slots[idx];
                    sh.immutable = false;
                    sh.meta = (**old_meta).clone();
                    sh.bytes = Vec::new();
                }
                StoreDelta::Released {
                    nr,
                    old_meta,
                    old_bytes,
                } => {
                    let idx = *nr as usize;
                    let s = &mut stores.allocations[idx];
                    s.rev_apply_meta(old_meta);
                    s.rev_raw_slice_mut().copy_from_slice(old_bytes);
                    let sh = &mut self.slots[idx];
                    sh.immutable = s.is_reverse_immutable();
                    sh.meta = (**old_meta).clone();
                    sh.bytes.clone_from(old_bytes);
                }
                StoreDelta::Modified { nr, old_meta, diff } => {
                    let idx = *nr as usize;
                    let s = &mut stores.allocations[idx];
                    let sh = &mut self.slots[idx];
                    if let Some(m) = old_meta {
                        s.rev_apply_meta(m);
                        sh.meta = (**m).clone();
                        sh.immutable = s.is_reverse_immutable();
                        if sh.meta.live && !sh.immutable {
                            sh.bytes.resize(m.size as usize * 8, 0);
                        } else {
                            sh.bytes.clear();
                        }
                    }
                    if !diff.is_empty() && s.live && !sh.immutable {
                        diff.revert_both(s.rev_raw_slice_mut(), &mut sh.bytes);
                    }
                }
            }
        }
    }

    /// Update a byte span inside store `nr`'s shadow copy directly (used after patching
    /// reconstructed `String` headers / rebased `Str` views onto `stack_cur`).
    pub(crate) fn write_shadow_bytes(&mut self, nr: u16, byte_offset: usize, src: &[u8]) {
        if let Some(sh) = self.slots.get_mut(nr as usize)
            && byte_offset + src.len() <= sh.bytes.len()
        {
            sh.bytes[byte_offset..byte_offset + src.len()].copy_from_slice(src);
        }
    }
}
