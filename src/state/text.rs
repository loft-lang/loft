// Copyright (c) 2024-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I66 — Bytecode VM / executor

use super::State;
use super::size_ptr;
use crate::keys::{DbRef, Str};
use crate::ops;

// @PLN104 — `LOFT_TEXT_TIMELINE`: the stack-frame-`String` analogue of `LOFT_STORES=timeline`.
// A loft text value is a Rust `String` living in the stack-frame store as raw bytes, so its
// OWN heap allocation is invisible to the store timeline / `check_store_leaks` (they track
// loft STORES, not the String's buffer).  This tracks each text buffer's heap capacity by
// pointer so an owned-text return orphaned at frame exit (loft#568) is caught RELIABLY — where
// the ASan `ir_read` suppression is not (its stack-substring match false-pos/negs by depth).
//
// Env `LOFT_TEXT_TIMELINE`: any value → exit SUMMARY; `=timeline` → per-op lifeline too;
// `=fail` → the summary, and exit 1 when a buffer is orphaned.
// Realloc-safe: a grow snapshots the buffer's `(ptr, capacity)` BEFORE and AFTER the mutation,
// so a moved buffer drops its old ptr (freed by the realloc) and records the new; the capacity
// delta is exact.  `free_text` drops the buffer; any ptr still live at program exit LEAKED.
#[derive(Default)]
struct TextTimeline {
    seq: u64,
    live: std::collections::HashMap<usize, TtBuf>,
    live_bytes: usize,
    peak_bytes: usize,
    allocs: u64,
    frees: u64,
}
struct TtBuf {
    seq: u64,
    fn_nr: Option<u32>,
    content: String,
    cap: usize,
}

/// One ledger for the PROCESS, not per thread: a `par` worker mints and frees its buffers on
/// its own thread (`run_to_return`), and a per-thread ledger summarised on the main thread
/// reported "NO text leak" for a script whose worker had orphaned two (loft#1357).  Locked
/// only when the timeline is armed; off, no hook reaches it.
static TEXT_TL: std::sync::LazyLock<std::sync::Mutex<TextTimeline>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(TextTimeline::default()));
#[inline]
fn text_tl_on() -> bool {
    crate::env_once!(std::env::var_os("LOFT_TEXT_TIMELINE").is_some())
}

/// `LOFT_TEXT_TIMELINE=timeline`: every event, not only the summary.
fn text_tl_verbose() -> bool {
    crate::env_once!(std::env::var("LOFT_TEXT_TIMELINE").as_deref() == Ok("timeline"))
}

/// Record a text-buffer GROWTH (an append / format that may have (re)allocated).
/// `before`/`after` are `(ptr, capacity)` snapshots around the mutation.
fn text_tl_grow(fn_nr: Option<u32>, before: (usize, usize), after: (usize, usize), content: &str) {
    if !text_tl_on() {
        return;
    }
    let (bp, bc) = before;
    let (ap, ac) = after;
    {
        let mut t = TEXT_TL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A realloc MOVED the buffer → its old allocation is gone.
        if bc > 0
            && bp != ap
            && let Some(b) = t.live.remove(&bp)
        {
            t.live_bytes -= b.cap;
        }
        if ac > 0 {
            if let Some(old) = t.live.get(&ap).map(|b| b.cap) {
                t.live_bytes = t.live_bytes + ac - old;
                if let Some(b) = t.live.get_mut(&ap) {
                    b.cap = ac;
                    b.content = content.to_string();
                }
            } else {
                let s = t.seq;
                t.seq += 1;
                t.allocs += 1;
                t.live_bytes += ac;
                t.live.insert(
                    ap,
                    TtBuf {
                        seq: s,
                        fn_nr,
                        content: content.to_string(),
                        cap: ac,
                    },
                );
            }
            t.peak_bytes = t.peak_bytes.max(t.live_bytes);
        }
    }
    if ac > 0 && text_tl_verbose() {
        eprintln!("[text-tl] grow fn={fn_nr:?} cap={ac} ptr={ap:#x} {content:?}");
    }
}

/// Record a text-buffer FREE (`free_text`). `ptr`/`cap` snapshot the buffer before its clear.
fn text_tl_free(fn_nr: Option<u32>, ptr: usize, cap: usize, content: &str) {
    if !text_tl_on() || cap == 0 {
        return;
    }
    {
        let mut t = TEXT_TL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(b) = t.live.remove(&ptr) {
            t.frees += 1;
            t.live_bytes -= b.cap;
        }
    }
    if text_tl_verbose() {
        eprintln!("[text-tl] free fn={fn_nr:?} cap={cap} ptr={ptr:#x} {content:?}");
    }
}

/// Run a formatting op `f` on buffer `s`, recording its growth (a format may (re)allocate,
/// e.g. a wide number into an empty buffer).  `tl_fn` is `Some(fn_nr)` when the timeline is on
/// (captured before the caller's `&mut String` borrow), `None` off — off is a straight call, no
/// overhead.  Lets every `format_*` op hook the timeline with one line.
// The nested Option encodes three real states: `None` = timeline off (no work), `Some(None)`
// = on but no owning fn, `Some(Some(fn))` = on with the fn number — so it is not collapsible.
#[allow(clippy::option_option)]
fn text_tl_fmt(tl_fn: Option<Option<u32>>, s: &mut String, f: impl FnOnce(&mut String)) {
    match tl_fn {
        Some(fn_nr) => {
            let before = (s.as_ptr() as usize, s.capacity());
            f(s);
            text_tl_grow(
                fn_nr,
                before,
                (s.as_ptr() as usize, s.capacity()),
                s.as_str(),
            );
        }
        None => f(s),
    }
}

/// The orphaned text buffers the exit summary counted under `LOFT_TEXT_TIMELINE=fail`.
static TEXT_LEAKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many text buffers the exit summary found orphaned, under `LOFT_TEXT_TIMELINE=fail`
/// (0 otherwise): `main` exits 1 when it is not zero.
#[must_use]
pub fn text_leak_violations() -> usize {
    TEXT_LEAKS.load(std::sync::atomic::Ordering::Relaxed)
}

/// @PLN104 — the exit summary (no-op unless `LOFT_TEXT_TIMELINE`).  Mirrors the store
/// `timeline_summary`: allocs / frees / peak live bytes, then — the load-bearing line — every
/// text buffer still live at exit (an orphaned `String`, the loft#568 leak class).  Called from
/// `State`'s exit path next to the store timeline summary.
pub fn text_timeline_summary() {
    if !text_tl_on() {
        return;
    }
    {
        let t = TEXT_TL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let leaked = t.live.len();
        // `LOFT_TEXT_TIMELINE=fail` — the leak verdict is the exit status too (`main` reads
        // [`text_leak_violations`]), so a guard's receipt can score an orphaned buffer on the
        // exit channel instead of a line someone has to read.
        if std::env::var("LOFT_TEXT_TIMELINE").as_deref() == Ok("fail") {
            TEXT_LEAKS.store(leaked, std::sync::atomic::Ordering::Relaxed);
        }
        let verdict = if leaked == 0 {
            "NO text leak (every buffer freed)".to_string()
        } else {
            format!(
                "{leaked} text buffer(s) LEAKED ({} bytes) — orphaned Strings (loft#568 class)",
                t.live_bytes
            )
        };
        eprintln!(
            "[text-timeline] SUMMARY: {} allocs, {} frees, peak {} bytes live — {verdict}",
            t.allocs, t.frees, t.peak_bytes
        );
        let mut leaks: Vec<&TtBuf> = t.live.values().collect();
        leaks.sort_by_key(|b| b.seq);
        for b in leaks {
            eprintln!(
                "[text-timeline]   LEAKED #{} fn={:?} {} bytes {:?}",
                b.seq, b.fn_nr, b.cap, b.content
            );
        }
    }
}

impl State {
    pub fn conv_text_from_null(&mut self) {
        self.put_stack(Str::null());
    }

    pub fn string_from_code(&mut self) {
        let size = self.code::<u8>();
        unsafe {
            self.set_string(i32::from(size), self.code_base.add(self.code_pos as usize));
        }
        self.code_pos += u32::from(size);
    }

    /// Push a text constant — a `Str` over bytes that live in the bytecode — as
    /// [`State::put_stack`] pushes every other value.  It used to write the slot in place,
    /// and so skipped `put_stack`'s `ensure_stack`: a frame reserved up to the stack store's
    /// capacity then wrote its first text constant past the end (`Store access out of
    /// bounds … type=65535`, loft#1706 — reached by dryopea's reduce under per-site work
    /// buffers, whose frames are larger).  The store census and the UAF shadow stamps
    /// `put_stack` keeps in step were skipped the same way.
    pub(super) unsafe fn set_string(&mut self, size: i32, off: *const u8) {
        self.put_stack(Str {
            ptr: off,
            len: size as u32,
        });
    }

    /// # Panics
    /// Always — `OpConstLongText` is obsolete; long strings now use `OpConstStoreText`.
    #[allow(clippy::unused_self)]
    pub fn string_from_texts(&mut self, _start: i64, _size: i64) {
        panic!("OpConstLongText is obsolete — use OpConstStoreText");
    }

    /// Push a Str pointing into the constant store's string data.
    /// The string was written by `Store::set_str()` during compilation:
    /// length at `get_int(rec, 4)`, bytes at `ptr + rec*8 + 8`.
    pub fn string_from_const_store(&mut self, rec: u32, _pos: u32) {
        let store = &self.database.allocations[crate::database::CONST_STORE as usize];
        let len = store.get_u32_raw(rec, 4) as i32;
        let ptr = unsafe { store.ptr.offset(rec as isize * 8 + 8) };
        unsafe {
            self.set_string(len, ptr);
        }
    }

    #[must_use]
    pub fn string(&mut self) -> Str {
        self.stack_pos -= size_ptr();
        #[cfg(feature = "stack_align_guard")]
        self.check_stack_align::<Str>(self.stack_cur.pos + self.stack_pos);
        self.database
            .store(&self.stack_cur)
            .read::<Str>(self.stack_cur.rec, self.stack_cur.pos + self.stack_pos)
    }

    #[inline]
    pub fn length_character(&mut self) {
        let v_v1 = self.get_stack::<char>();
        let new_value: i64 = if v_v1 == char::from(0) {
            0
        } else {
            v_v1.to_string().len() as i64
        };
        self.put_stack(new_value);
    }

    /// Materialise the append SOURCE when it lies inside the destination's allocation, and
    /// answer `None` when it does not (loft#1062, loft#1216).
    ///
    /// `s = s + s` and `s += s` reach the interpreter as `OpAppendText(s, s)`: the source
    /// [`Str`](crate::keys::Str) and the destination slot name ONE buffer, and growing the
    /// destination frees the bytes the source still points at.  Because `Str` carries a raw
    /// pointer, the borrow checker cannot reject the overlap, and taking `&mut String` to
    /// the destination while a `&str` aliases its bytes is immediate UB in release builds.
    ///
    /// Callers pass the destination's raw address and capacity from a short borrow that has
    /// already ended, then re-borrow `&mut String` only after any overlapping source has
    /// been copied out.  Sized on CAPACITY rather than length because the source slice can
    /// point into the destination's spare tail.
    fn aliased_source(dst_at: usize, dst_cap: usize, src: &str) -> Option<String> {
        let src_at = src.as_ptr() as usize;
        (src_at >= dst_at && src_at < dst_at + dst_cap).then(|| src.to_owned())
    }

    #[inline]
    pub fn append_text(&mut self) {
        let text = self.string();
        let pos = self.code::<u16>();
        if cfg!(debug_assertions) {
            self.text_positions
                .insert(self.stack_cur.pos + self.stack_pos + size_ptr() - u32::from(pos));
        }
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let off = pos - size_ptr() as u16;
        // The destination's address and capacity, taken through a borrow that ENDS here — see
        // `aliased_source` for why the copy must not be taken through a live `&mut`.
        // A null `text?` accumulator ignores the append, so `s += x` on a null `s` stays
        // null (`@FR-E-NullArg`); gated on `pln25_dn1_enabled` so gate-off keeps its
        // plain-text append behaviour.
        let (dst_at, dst_cap, is_null) = {
            let d = self.string_mut(off);
            (
                d.as_ptr() as usize,
                d.capacity(),
                crate::keys::pln25_dn1_enabled() && crate::text_null::is_null(d),
            )
        };
        if is_null {
            return;
        }
        let v1 = self.string_mut(off);
        let owned = Self::aliased_source(dst_at, dst_cap, text.str());
        let before = (v1.as_ptr() as usize, v1.capacity());
        // `@FR-E-NullArg` — a null SOURCE makes the concatenation null (loft#1924).
        ops::append_text(v1, owned.as_deref().unwrap_or(text.str()));
        if let Some(fn_nr) = tl_fn {
            text_tl_grow(
                fn_nr,
                before,
                (v1.as_ptr() as usize, v1.capacity()),
                v1.as_str(),
            );
        }
    }

    /// `OpCreateStack`: push a `DbRef` pointing into the current stack frame.
    /// Used as null-state for borrowed references; must be overwritten by `OpPutRef`
    /// before any field access.
    #[inline]
    pub fn create_stack(&mut self) {
        let pos = self.code::<u16>();
        let db = DbRef {
            store_nr: self.stack_cur.store_nr,
            rec: self.stack_cur.rec,
            pos: self.stack_cur.pos + self.stack_pos - u32::from(pos),
        };
        self.put_stack(db);
    }

    #[inline]
    pub fn get_stack_text(&mut self) {
        let r = self.get_stack::<DbRef>();
        let t: &str = self.database.store(&r).addr::<String>(r.rec, r.pos);
        self.put_stack(Str::new(t));
    }

    /// Read a fn-ref through a `&fn(…)` link (`@FR-B-Ref-Intro` — `&τ` for every τ).
    ///
    /// The read twin of [`Self::set_stack_fn_ref`], and the same shape as
    /// [`Self::get_stack_text`] one width over: the pushed reference names the link's slot and
    /// the 20-byte STACK blob (8 B `d_nr` + 12 B closure `DbRef`) lives where it points.
    #[inline]
    pub fn get_stack_fn_ref(&mut self) {
        let r = self.get_stack::<DbRef>();
        let v = self
            .database
            .store(&r)
            .read::<[std::mem::MaybeUninit<u8>; 20]>(r.rec, r.pos);
        self.put_stack(v);
    }

    #[inline]
    pub fn get_stack_ref(&mut self) {
        let fld = self.code::<u16>();
        let r = self.get_stack::<DbRef>();
        let t = self
            .database
            .store(&r)
            .read::<DbRef>(r.rec, r.pos + u32::from(fld));
        self.put_stack(t);
    }

    /// `OpGetSlotRef` — read through a slot cell (@PLN219, [`Stores::slot_read`]).
    #[inline]
    pub fn get_slot_ref(&mut self) {
        let fld = self.code::<u16>();
        let pp = self.code::<u16>();
        let r = self.get_stack::<DbRef>();
        let t = self
            .database
            .store(&r)
            .read::<DbRef>(r.rec, r.pos + u32::from(fld));
        let v = self.database.slot_read(&t, pp);
        self.put_stack(v);
    }

    /// `OpMoveSlotRef` — `slot = slot.f` through a slot cell ([`Stores::slot_move`]).
    #[inline]
    pub fn move_slot_ref(&mut self) {
        let tp = self.code::<u16>();
        let wkt = self.code::<u16>();
        let pp = self.code::<u16>();
        let src = self.get_stack::<DbRef>();
        let r = self.get_stack::<DbRef>();
        let mut cell = self.database.store(&r).read::<DbRef>(r.rec, r.pos);
        self.database.slot_move(&mut cell, &src, tp, wkt, pp);
        *self.database.store_mut(&r).addr_mut::<DbRef>(r.rec, r.pos) = cell;
    }

    /// `OpSetSlotRef` — a whole write through a slot cell (@PLN219, [`Stores::slot_write`]).
    #[inline]
    pub fn set_slot_ref(&mut self) {
        let tp = self.code::<u16>();
        let wkt = self.code::<u16>();
        let pp = self.code::<u16>();
        let v1 = self.get_stack::<DbRef>();
        let r = self.get_stack::<DbRef>();
        let mut cell = self.database.store(&r).read::<DbRef>(r.rec, r.pos);
        self.database.slot_write(&mut cell, &v1, tp, wkt, pp);
        *self.database.store_mut(&r).addr_mut::<DbRef>(r.rec, r.pos) = cell;
    }

    #[inline]
    pub fn set_stack_ref(&mut self) {
        let v1 = self.get_stack::<DbRef>();
        let r = self.get_stack::<DbRef>();
        let t = self.database.store_mut(&r).addr_mut::<DbRef>(r.rec, r.pos);
        *t = v1;
    }

    /// Write a fn-ref through a `&fn(…)` link (`@FR-B-Ref-Intro` — `&τ` for every τ).
    ///
    /// The `&` parameter's own frame slot holds a `DbRef` to the caller's fn-ref slot, so the
    /// write dereferences before storing, exactly as [`Self::string_ref_mut`] does for `&text`.
    /// `put_var`'s direct write is the wrong one here: it would overwrite the LINK with the
    /// value and the caller would never see the closure.
    ///
    /// The blob is the 20-byte STACK representation of a fn-ref (8 B `d_nr` + 12 B closure
    /// `DbRef`) — the same one `OpVarFnRef` / `OpPutFnRef` move, and NOT the packed form a
    /// struct field holds.  `pos` is compensated by the popped span the way every other
    /// pos-taking op that pops first does.
    #[inline]
    pub fn set_stack_fn_ref(&mut self) {
        let pos = self.code::<u16>();
        let v = self.get_stack::<[std::mem::MaybeUninit<u8>; 20]>();
        let n = self.stack_step(20) as u16;
        let link = self.database.store(&self.stack_cur).read::<DbRef>(
            self.stack_cur.rec,
            self.stack_cur.pos + self.stack_pos - u32::from(pos - n),
        );
        *self
            .database
            .store_mut(&link)
            .addr_mut::<[std::mem::MaybeUninit<u8>; 20]>(link.rec, link.pos) = v;
    }

    pub fn append_stack_text(&mut self) {
        let text = self.string();
        let pos = self.code::<u16>();
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let off = pos - size_ptr() as u16;
        // Same order as `append_text`: decide and copy before the `&mut` exists.  And the same
        // null rule: a `&text?` whose text is null ignores the append and stays null.
        let (dst_at, dst_cap, is_null) = {
            let d = self.string_ref_mut(off);
            (
                d.as_ptr() as usize,
                d.capacity(),
                crate::keys::pln25_dn1_enabled() && crate::text_null::is_null(d),
            )
        };
        if is_null {
            return;
        }
        let owned = Self::aliased_source(dst_at, dst_cap, text.str());
        let v1 = self.string_ref_mut(off);
        let before = (v1.as_ptr() as usize, v1.capacity());
        // `@FR-E-NullArg` — a null SOURCE makes the concatenation null (loft#1924).
        ops::append_text(v1, owned.as_deref().unwrap_or(text.str()));
        if let Some(fn_nr) = tl_fn {
            text_tl_grow(
                fn_nr,
                before,
                (v1.as_ptr() as usize, v1.capacity()),
                v1.as_str(),
            );
        }
    }

    pub fn append_stack_character(&mut self) {
        let pos = self.code::<u16>();
        let c = self.get_stack::<char>();
        if c as u32 != 0 {
            // The char pop occupies a stepped span (4 unaligned, 8 aligned).
            let off = pos - self.stack_step(4) as u16;
            self.string_ref_mut(off).push(c);
        }
    }

    pub fn clear_stack_text(&mut self) {
        let pos = self.code::<u16>();
        let v1 = self.string_ref_mut(pos);
        crate::text_null::clear(v1);
    }

    #[inline]
    pub fn append_character(&mut self) {
        let pos = self.code::<u16>();
        let c = self.get_stack::<char>();
        // Stepped char-pop span (4 unaligned, 8 aligned).
        let n = self.stack_step(4) as u16;
        // A null character renders as NOTHING — `@FR-F-Render` states that exception for
        // every position, and states why: iterating text past its end must append no
        // garbage.
        if c as u32 == 0 {
            return;
        }
        self.string_mut(pos - n).push(c);
    }

    #[must_use]
    pub fn lines_text<'b>(val: &'b str, at: &mut i32) -> &'b str {
        if let Some(to) = val[*at as usize..].find('\n') {
            let r = &val[*at as usize..to];
            *at = to as i32 + 1;
            r
        } else {
            *at = i32::MIN;
            ""
        }
    }

    #[must_use]
    pub fn split_text<'b>(val: &'b str, on: &str, at: &mut i32) -> &'b str {
        if on.is_empty() {
            *at = i32::MIN;
            return "";
        }
        if let Some(to) = val[*at as usize..].find(on) {
            let r = &val[*at as usize..to];
            *at = (to + on.len()) as i32;
            r
        } else {
            *at = i32::MIN;
            ""
        }
    }

    #[inline]
    pub fn get_text_sub(&mut self) {
        let till = text_offset(self.get_stack::<i64>());
        let from = text_offset(self.get_stack::<i64>());
        let v1 = self.string();
        if v1.is_null() {
            self.put_stack(Str {
                ptr: v1.ptr,
                len: 0,
            });
            return;
        }
        let (start, end) = text_sub_range(v1.str().as_bytes(), from, till);
        let len = end - start;
        if len == 0 {
            self.put_stack(Str {
                ptr: v1.ptr,
                len: 0,
            });
            return;
        }
        unsafe {
            self.put_stack(Str {
                ptr: v1.ptr.add(start),
                len: len as u32,
            });
        }
    }

    #[must_use]
    pub fn text_slice_start(&self, v1: &str, from: i64, till: i64) -> i64 {
        let _ = self;
        if crate::text_null::is_null(v1) {
            return 0;
        }
        text_sub_range(v1.as_bytes(), text_offset(from), text_offset(till)).0 as i64
    }

    #[must_use]
    pub fn text_slice_end(&self, v1: &str, from: i64, till: i64) -> i64 {
        let _ = self;
        if crate::text_null::is_null(v1) {
            return 0;
        }
        text_sub_range(v1.as_bytes(), text_offset(from), text_offset(till)).1 as i64
    }

    pub fn clear_text(&mut self) {
        let pos = self.code::<u16>();
        crate::text_null::clear(self.string_mut(pos));
    }

    /// #629 follow-up — free the entry fn's hidden TEXT return buffer, addressed by
    /// its ABSOLUTE stack offset.
    ///
    /// [`free_text`](Self::free_text) takes a bytecode operand measured BACKWARDS
    /// from the current `stack_pos`; the entry's buffers are reserved before the
    /// frame exists and are therefore held as absolute offsets, so they cannot go
    /// through it (passing one walks off the stack store and segfaults on teardown).
    /// Same deallocation, and it reports the free to the text timeline so
    /// `LOFT_TEXT_TIMELINE`'s ledger does not read this as an orphan.
    pub(super) fn free_text_at(&mut self, slot: u32) {
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let rec = self.stack_cur.rec;
        let at = self.stack_cur.pos + slot;
        let s = self
            .database
            .store_mut(&self.stack_cur)
            .addr_mut::<String>(rec, at);
        if let Some(fn_nr) = tl_fn {
            text_tl_free(fn_nr, s.as_ptr() as usize, s.capacity(), s.as_str());
        }
        s.clear();
        s.shrink_to(0);
    }

    /**
    Free the content of a text variable.
    # Panics
    When the same variable is freed twice.
    */
    pub fn free_text(&mut self) {
        let pos = self.code::<u16>();
        // Deallocate the `String`'s heap buffer.  `clear()` sets `len = 0` so the
        // following `shrink_to(0)` drops capacity to 0 and frees the allocation
        // (`shrink_to` never shrinks below `len`, and the store holds the `String` as raw
        // bytes without running `Drop`, making `free_text` the sole deallocation point).
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let s = self.string_mut(pos);
        if let Some(fn_nr) = tl_fn {
            text_tl_free(fn_nr, s.as_ptr() as usize, s.capacity(), s.as_str());
        }
        s.clear();
        s.shrink_to(0);
        if cfg!(debug_assertions) {
            let var_pos = self.stack_cur.pos + self.stack_pos - u32::from(pos);
            let remove = self.text_positions.remove(&var_pos);
            assert!(remove, "double free");
        }
    }

    /** Get a string reference from a variety of internal string formats.
    # Panics
    When an unknown internal string format is found.
    */
    pub fn string_mut(&mut self, pos: u16) -> &mut String {
        #[cfg(feature = "stack_align_guard")]
        self.check_stack_align::<String>(self.stack_cur.pos + self.stack_pos - u32::from(pos));
        self.database.store_mut(&self.stack_cur).addr_mut::<String>(
            self.stack_cur.rec,
            self.stack_cur.pos + self.stack_pos - u32::from(pos),
        )
    }

    pub(super) fn string_ref_mut(&mut self, pos: u16) -> &mut String {
        #[cfg(feature = "stack_align_guard")]
        self.check_stack_align::<DbRef>(self.stack_cur.pos + self.stack_pos - u32::from(pos));
        let r = self.database.store(&self.stack_cur).read::<DbRef>(
            self.stack_cur.rec,
            self.stack_cur.pos + self.stack_pos - u32::from(pos),
        );
        self.database
            .store_mut(&self.stack_cur)
            .addr_mut::<String>(r.rec, r.pos)
    }

    /// Write a fresh empty `String` at the frame slot reached by `self.stack_pos - pos`
    /// (matching the addressing convention of `clear_text`, `append_text`, and the other
    /// `_text` ops).  Does NOT advance `stack_pos` — the frame is already reserved.
    ///
    /// `pos` is read from the bytecode stream as a `const u16`.
    pub fn init_text(&mut self) {
        let pos = self.code::<u16>();
        if cfg!(debug_assertions) {
            self.text_positions
                .insert(self.stack_cur.pos + self.stack_pos - u32::from(pos));
        }
        let v = self.string_mut(pos);
        let s = String::new();
        unsafe {
            core::ptr::write(v, s);
        }
    }

    /// `OpTextWalkStep` — one step of a `for c in T` walk: the parser's `for text next` block
    /// (the shape `opt::char_walk::char_walks` matches for `--native`'s `(R-CharWalk)`) in one op.
    /// `index = next`; the character at `next`; `next`
    /// advanced by the character's UTF-8 width; `next = index + 1` when that did not move it;
    /// `c` bound to the character.  The same functions as the unfused ops, in the same order.
    /// Every operand is a frame position taken at the op's stack height, as `OpVarInt`'s is.
    pub fn text_walk_step(&mut self) {
        let c = self.code::<u16>();
        let index = self.code::<u16>();
        let next = self.code::<u16>();
        let src = self.code::<u16>();
        let arg = self.code::<u8>();
        let at = self.get_var::<i64>(next);
        let ch = {
            let text = self.local_text(src, arg);
            ops::text_character(text.str(), at)
        };
        let width = if ch == char::from(0) {
            0
        } else {
            ch.len_utf8() as i64
        };
        let mut moved = ops::op_add_int(at, width);
        if moved <= at {
            moved = ops::op_add_int(at, 1);
        }
        // `put_var` addresses `stack_pos + step - pos`; these positions are read-style
        // (`stack_pos - pos`), so each write adds the value's step back.
        let step = self.stack_step(8) as u16;
        self.put_var::<i64>(index + step, at);
        self.put_var::<i64>(next + step, moved);
        self.put_var::<char>(c + step, ch);
    }

    /// The text local at frame position `src`, borrowed as `OpVarText` (`arg == 0`: the slot
    /// owns a `String`) or `OpArgText` (`arg != 0`: the slot holds a `Str`) would push it.
    fn local_text(&mut self, src: u16, arg: u8) -> Str {
        if arg == 0 {
            Str::new(self.get_var_ref::<String>(src))
        } else {
            self.get_var::<Str>(src)
        }
    }

    /// `OpTextNullJump` — `if !T { … }`: jump past the arm when T is not the null text, the
    /// answer `OpConvBoolFromText`, `OpNot` and `OpGotoFalseWord` give together.
    pub fn text_null_jump(&mut self) {
        let src = self.code::<u16>();
        let arg = self.code::<u8>();
        let step = self.code::<i32>();
        if !self.local_text(src, arg).is_null() {
            self.code_pos = (i64::from(self.code_pos) + i64::from(step)) as u32;
        }
    }

    /// `OpTextEndJump` — `if size(T) <= index { … }`: jump past the arm when the size is
    /// greater, the answer `OpSizeText`, `OpLeInt` and `OpGotoFalseWord` give together.
    pub fn text_end_jump(&mut self) {
        let src = self.code::<u16>();
        let arg = self.code::<u8>();
        let idx = self.code::<u16>();
        let step = self.code::<i32>();
        let size = self.local_text(src, arg).str().len() as i64;
        if size > self.get_var::<i64>(idx) {
            self.code_pos = (i64::from(self.code_pos) + i64::from(step)) as u32;
        }
    }

    pub fn var_text(&mut self) {
        let pos = self.code::<u16>();
        let new_value = Str::new(self.get_var_ref::<String>(pos));
        self.put_stack(new_value);
    }

    pub fn arg_text(&mut self) {
        let pos = self.code::<u16>();
        let new_value = self.get_var::<Str>(pos);
        self.put_stack(new_value);
    }

    pub fn put_text(&mut self) {
        let pos = self.code::<u16>();
        let str_val = self.string(); // pops 16B Str; stack_pos -= 16
        self.put_var(pos, str_val); // writes Str at (stack_pos + 16 - pos) = elem_abs
    }

    pub fn format_int(&mut self) {
        let pos = self.code::<u16>();
        let radix = self.code::<u8>();
        let token = self.code::<u8>();
        let plus = self.code::<bool>();
        let note = self.code::<bool>();
        let dir = self.code::<i8>();
        let width = self.get_stack::<i64>();
        let val = self.get_stack::<i64>();
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let s = self.string_mut(pos - 16);
        text_tl_fmt(tl_fn, s, |s| {
            ops::format_long(s, val, radix, width, token, plus, note, dir)
        });
    }

    pub fn format_stack_int(&mut self) {
        let pos = self.code::<u16>();
        let radix = self.code::<u8>();
        let token = self.code::<u8>();
        let plus = self.code::<bool>();
        let note = self.code::<bool>();
        let dir = self.code::<i8>();
        let width = self.get_stack::<i64>();
        let val = self.get_stack::<i64>();
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let s = self.string_ref_mut(pos - 16);
        text_tl_fmt(tl_fn, s, |s| {
            ops::format_long(s, val, radix, width, token, plus, note, dir)
        });
    }

    pub fn format_float(&mut self) {
        let pos = self.code::<u16>();
        let token = self.code::<u8>();
        let plus = self.code::<bool>();
        let dir = self.code::<i8>();
        let precision = self.get_stack::<i64>();
        let width = self.get_stack::<i64>();
        let val = self.get_stack::<f64>();
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let s = self.string_mut(pos - 24);
        text_tl_fmt(tl_fn, s, |s| {
            ops::format_float(s, val, width, precision, token, plus, dir)
        });
    }

    pub fn format_stack_float(&mut self) {
        let pos = self.code::<u16>();
        let token = self.code::<u8>();
        let plus = self.code::<bool>();
        let dir = self.code::<i8>();
        let precision = self.get_stack::<i64>();
        let width = self.get_stack::<i64>();
        let val = self.get_stack::<f64>();
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let s = self.string_ref_mut(pos - 24); // f64(8)+i64(8)+i64(8) = 24 bytes popped
        text_tl_fmt(tl_fn, s, |s| {
            ops::format_float(s, val, width, precision, token, plus, dir)
        });
    }

    pub fn format_single(&mut self) {
        let pos = self.code::<u16>();
        let token = self.code::<u8>();
        let plus = self.code::<bool>();
        let dir = self.code::<i8>();
        let precision = self.get_stack::<i64>();
        let width = self.get_stack::<i64>();
        let val = self.get_stack::<f32>();
        // Stepped span of the popped `i64 + i64 + f32` (20 unaligned; 24 aligned, where
        // `f32` rounds up from 4 to 8).
        let n = (self.stack_step(8) + self.stack_step(8) + self.stack_step(4)) as u16;
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let s = self.string_mut(pos - n);
        text_tl_fmt(tl_fn, s, |s| {
            ops::format_single(s, val, width, precision, token, plus, dir)
        });
    }

    pub fn format_stack_single(&mut self) {
        let pos = self.code::<u16>();
        let token = self.code::<u8>();
        let plus = self.code::<bool>();
        let dir = self.code::<i8>();
        let precision = self.get_stack::<i64>();
        let width = self.get_stack::<i64>();
        let val = self.get_stack::<f32>();
        // Stepped span of the popped `i64 + i64 + f32` (20 unaligned, 24 aligned).
        let n = (self.stack_step(8) + self.stack_step(8) + self.stack_step(4)) as u16;
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let s = self.string_ref_mut(pos - n);
        text_tl_fmt(tl_fn, s, |s| {
            ops::format_single(s, val, width, precision, token, plus, dir)
        });
    }

    pub fn format_text(&mut self) {
        let pos = self.code::<u16>();
        let dir = self.code::<i8>();
        let token = self.code::<u8>();
        let width = self.get_stack::<i64>();
        let val = self.string();
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let s = self.string_mut(pos - 8 - size_ptr() as u16);
        text_tl_fmt(tl_fn, s, |s| {
            ops::format_text(s, val.str(), width, dir, token)
        });
    }

    pub fn format_stack_text(&mut self) {
        let pos = self.code::<u16>();
        let dir = self.code::<i8>();
        let token = self.code::<u8>();
        let width = self.get_stack::<i64>();
        let val = self.string();
        let tl_fn = text_tl_on().then(|| self.call_stack.last().map(|f| f.d_nr));
        let s = self.string_ref_mut(pos - 8 - size_ptr() as u16);
        text_tl_fmt(tl_fn, s, |s| {
            ops::format_text(s, val.str(), width, dir, token)
        });
    }
}

/// `@FR-Slice-Value`, `@FR-I-Text` — compute the normalised `[start, end)` byte range in `bytes`
/// for `s[from..till]` (shared by `OpGetTextSub`, `OpTextSliceStart`, and `OpTextSliceEnd`):
/// negative bounds count from `bytes.len()`, `from` snaps back to a UTF-8 leading byte, and `till`
/// snaps forward past continuation bytes (`till == i32::MIN` selects the single codepoint at
/// `from`).
#[must_use]
/// A slice offset narrowed for [`text_sub_range`].  A text holds fewer than 2^31 bytes, so an
/// offset past either end means that end: it is clamped before it narrows, where a plain `as i32`
/// wrapped 2^32 + 2 onto 2.  `i32::MIN` (the one-character slice's `till`) and the null offset
/// narrow as they always did.
pub(crate) fn text_offset(v: i64) -> i32 {
    if v == i64::from(i32::MIN) {
        return i32::MIN;
    }
    if v == i64::MIN {
        return 0;
    }
    v.clamp(i64::from(i32::MIN) + 1, i64::from(i32::MAX)) as i32
}

pub(crate) fn text_sub_range(bytes: &[u8], mut from: i32, mut till: i32) -> (usize, usize) {
    let n = bytes.len() as i32;
    if from < 0 {
        from = (from + n).max(0);
    }
    if from >= n {
        return (0, 0);
    }
    while from > 0 && (bytes[from as usize] & 0xC0) == 0x80 {
        from -= 1;
    }
    if till == i32::MIN {
        let b = bytes[from as usize];
        let w = if b & 0xE0 == 0xC0 {
            2
        } else if b & 0xF0 == 0xE0 {
            3
        } else if b & 0xF0 == 0xF0 {
            4
        } else {
            1
        };
        let end = (from + w).min(n);
        return (from as usize, end as usize);
    }
    if till < 0 {
        till += n;
    }
    let mut len = till - from;
    if len <= 0 {
        return (from as usize, from as usize);
    }
    if len + from > n {
        len = n - from;
    } else if till < n {
        let mut t = till as usize;
        while t < bytes.len() && (bytes[t] & 0xC0) == 0x80 {
            t += 1;
            len += 1;
        }
    }
    (from as usize, (from + len) as usize)
}
