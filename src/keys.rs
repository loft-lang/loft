// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I71 — DbRef pointers & collection keys

//! Runtime value types for store pointers, string views, and collection keys.
//!
//! - [`DbRef`] — universal pointer into a [`Store`](crate::store::Store):
//!   `(store_nr, rec, pos)`.  12 bytes on the stack.
//! - [`Str`] — 16-byte borrowed string view `(ptr, len)`.  Used for text
//!   arguments on the stack; the backing data lives in a `String` or in
//!   the static `text_code` buffer.
//! - [`Key`] / [`Content`] — typed keys and values for hash/sorted/index
//!   collections, used by the collection lookup operators.

#![allow(dead_code)]

use crate::siphash::SipHasher13;
use crate::store::Store;
use std::cmp::Ordering;
use std::collections::hash_map::RandomState;
use std::fmt::Formatter;
use std::hash::{BuildHasher, Hasher};
use std::sync::OnceLock;

/// Build a deterministic hasher whose bucket distribution depends only on
/// `seed`.  [`SipHasher13::new`] fixes the keys (k0=k1=0), so the SAME `seed`
/// maps a key to the SAME bucket in EVERY process.  That is what makes a
/// persisted hash portable: a reader restores the seed stored in the hash's
/// own bucket record (`hash.rs`) and re-derives identical buckets, so a
/// cross-process / remote lookup lands in the right bucket.
///
/// loft#827 — this used to be `std::hash::DefaultHasher`, whose algorithm std
/// does NOT guarantee across releases.  Since the seed travels with the store,
/// that made bucket placement a property of whichever rustc built the binary:
/// a toolchain upgrade could move it with no loft change, so no layout identity
/// and no `crate::placement` token could refuse the older store.  [`SipHasher13`]
/// is a byte-identical copy of what `DefaultHasher` computes today — the format
/// does not move — so the only thing that changed is who owns the definition.
///
/// The per-hash random `seed` (drawn by [`fresh_seed`] when a hash is first
/// populated) preserves the P253 hash-DoS defense (2026-05-11): without a
/// seed, every loft process shared the fixed-key hasher, so an attacker who
/// supplied keys could pre-compute N strings that all collide to a single
/// bucket → O(N²) insertion / lookup (the 2011/2012 Python / Ruby / PHP /
/// Java / Node hash-DoS, CVE-2011-4815 et al.).  An attacker cannot
/// pre-compute collisions without knowing the hash's seed.
#[inline]
#[must_use]
fn seeded_hasher(seed: u64) -> SipHasher13 {
    let mut hasher = SipHasher13::new();
    hasher.write_u64(seed);
    hasher
}

// ─── The one place a `LOFT_*` switch is read ────────────────────────────────────
//
// loft#950 — every diagnostic in this file used to call `std::env::var` directly, and
// `std::env` on `wasm32-unknown-unknown` is a stub that always answers nothing.  So a
// browser page could not arm ANY of the 47 switches below, and the store guard's own
// advice — *"run with LOFT_STRICT_STORES=1 to name the free"* — named a thing that target
// cannot do.  Three separate instruments were built for one browser bug because the page
// could not be told anything.
//
// One accessor, so a switch works everywhere or nowhere by construction: hosted targets
// read the process environment; a browser page reads a table its host installs before the
// program starts (see `install_page_env`).  Nothing else in this file spells `std::env`.

/// Switch settings handed in by the host of a browser page, as `NAME=VALUE` pairs.
/// Empty on every other target, where the process environment answers instead.
static PAGE_ENV: OnceLock<Vec<(String, String)>> = OnceLock::new();

/// Install a page's switch settings, as a `NAME=VALUE` line per switch.
///
/// Called once, from the generated program's entry point, BEFORE anything reads a switch —
/// the readers below memoize in `OnceLock`s, so a later install would be ignored by
/// whichever switch had already been asked.  A second call is a no-op for the same reason.
///
/// Blank lines and lines without `=` are skipped rather than refused: the blob comes from a
/// URL query string, and one malformed pair should not cost the reader the others.
pub fn install_page_env(blob: &str) {
    let _ = PAGE_ENV.set(
        blob.lines()
            .filter_map(|line| {
                let line = line.trim();
                let (k, v) = line.split_once('=')?;
                let k = k.trim();
                (!k.is_empty()).then(|| (k.to_string(), v.trim().to_string()))
            })
            .collect(),
    );
}

/// The VALUE of a `LOFT_*` switch, or `None` when it is not set.
#[must_use]
pub fn env_value(name: &str) -> Option<String> {
    // An installed table wins, then the process environment.  One path rather than a
    // `cfg!`-split pair: a page has no environment to fall through to, a hosted target
    // never installs a table, and a single path is the only one this file's own tests
    // can reach — a browser-only branch is a branch nothing here could ever run.
    if let Some(kv) = PAGE_ENV.get()
        && let Some((_, v)) = kv.iter().find(|(k, _)| k == name)
    {
        return Some(v.clone());
    }
    std::env::var(name).ok()
}

/// Whether a `LOFT_*` switch is SET AT ALL — the `var_os(..).is_some()` question, so a
/// switch spelled `LOFT_X=` (empty value) still counts as armed.
#[must_use]
pub fn env_set(name: &str) -> bool {
    if PAGE_ENV
        .get()
        .is_some_and(|kv| kv.iter().any(|(k, _)| k == name))
    {
        return true;
    }
    std::env::var_os(name).is_some()
}

/// `LOFT_HASH_SEED`, read once: the fixed seed every hash uses instead of an
/// unpredictable one.  Accepts decimal or the `0x` hex spelling; `None` (unset
/// or empty) keeps the random default.
///
/// loft#710 — a random seed is stored in the hash's bucket record and decides
/// the bucket ORDER, so a persisted store built twice from identical data came
/// out byte-different every run.  For a pipeline that publishes stores with a
/// per-block checksum that is fatal: "the data changed" and "it was rebuilt"
/// become indistinguishable, and so does a freshness gate built on either.
///
/// It stays OPT-IN because the randomness is the P253 hash-DoS defense and a
/// program taking attacker-supplied keys still wants it.  A build that needs
/// reproducible artifacts sets this; a server does not.
///
/// loft#856 — the hex spelling is accepted because it is the one a 64-bit seed
/// is actually written in, and it used to fall through to the random default in
/// silence.  loft's own suite is what proved the cost: `paged_browser.rs` set
/// `LOFT_HASH_SEED=0x0123456789abcdef` with a comment explaining that pinning
/// the seed is what stops the test measuring a coin flip, and the pin never took
/// effect — the test kept flaking for the reason its comment said it had fixed.
/// A silently-ignored setting is worse than a rejected one: the caller has
/// written down that they need reproducibility, so a value that cannot be read
/// SAYS so rather than quietly handing back the behaviour they opted out of.
fn fixed_seed() -> Option<u64> {
    static FIXED: OnceLock<Option<u64>> = OnceLock::new();
    *FIXED.get_or_init(|| {
        let raw = env_value("LOFT_HASH_SEED")?;
        let v = raw.trim();
        if v.is_empty() {
            return None;
        }
        let parsed = v
            .strip_prefix("0x")
            .or_else(|| v.strip_prefix("0X"))
            .map_or_else(
                || v.parse::<u64>().ok(),
                |hex| u64::from_str_radix(hex, 16).ok(),
            );
        if parsed.is_none() {
            crate::loft_eprintln!(
                "warning: LOFT_HASH_SEED={raw:?} is not a 64-bit number — hashing stays \
                 random, so a persisted store will NOT be byte-reproducible"
            );
        }
        parsed
    })
}

/// Draw a fresh, unpredictable 64-bit seed for a newly-populated hash table.
/// Each hash gets its own random seed (the P253 DoS defense); the seed is
/// then stored IN the hash's bucket record so any reader re-derives the same
/// buckets (see [`seeded_hasher`]).  Never returns 0 — a stored seed of 0
/// marks an un-seeded (empty / legacy) bucket record.
///
/// `LOFT_HASH_SEED` replaces the draw with one fixed value for every hash, so a
/// run is byte-reproducible — see [`fixed_seed`].
#[must_use]
pub fn fresh_seed() -> u64 {
    let s = fixed_seed().unwrap_or_else(|| RandomState::new().build_hasher().finish());
    if s == 0 { 0x9E37_79B9_7F4A_7C15 } else { s }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Str {
    pub ptr: *const u8,
    pub len: u32,
}

impl Str {
    /// The null text as a view: a null pointer, as the C runtime's `loft_null_text` spells it
    /// (`crate::text_null`).
    #[inline]
    #[must_use]
    pub fn null() -> Str {
        Str {
            ptr: std::ptr::null(),
            len: 0,
        }
    }

    /// Is this view the null text?
    #[inline]
    #[must_use]
    pub fn is_null(&self) -> bool {
        self.ptr.is_null()
    }

    /// A view of `v`; the null text ([`crate::text_null::null_str`]) becomes [`Str::null`].
    #[must_use]
    pub fn new(v: &str) -> Str {
        if crate::text_null::is_null(v) {
            return Str::null();
        }
        Str {
            ptr: v.as_ptr(),
            len: v.len() as u32,
        }
    }

    #[must_use]
    pub fn str<'a>(&self) -> &'a str {
        // @P355: the cheap pointer guards stay (a null or low/dangling ptr —
        // e.g. an empty Rust `String`'s `NonNull::dangling()` ≈ 0x1 — reads
        // back as ""), but there is deliberately NO `len` cap here.  A prior
        // `self.len > 10_000_000` clause (added in #140 for the stack_trace
        // introspection path) silently truncated any text over 10 MB to "" on
        // the UNIVERSAL correctness accessor — so `file(big).content()` and any
        // >10 MB string read back empty (silent data loss; bit the training
        // port on a 38 MB JSON export).  The garbage-tolerance that motivated
        // the cap belongs to `try_str()` (the fallible variant the introspection
        // / trace dump in `src/state/debug.rs` actually uses), not here: `str()`
        // is on the value-read hot path and must return the real bytes.  If a
        // genuinely corrupt `Str` ever reaches here, a loud fault surfaces the
        // producing bug — strictly better than silent corruption of valid data.
        if self.ptr.is_null() {
            return crate::text_null::null_str();
        }
        if (self.ptr as usize) < (1 << 16) {
            return "";
        }
        unsafe {
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(self.ptr, self.len as usize))
        }
    }

    /// Safe conversion for trace/debug display.  Returns `None` when the pointer
    /// or length look like uninitialised stack garbage, avoiding SIGSEGV.
    #[must_use]
    pub fn try_str<'a>(&self) -> Option<&'a str> {
        // An empty Rust `String` has its `ptr` set to `NonNull::dangling()` —
        // typically a small alignment-sized value like 0x1.  Treat `len == 0`
        // as a valid empty string regardless of the ptr, so trace output
        // shows `""` instead of `<raw:0x1>` (parser_debug dump).
        if self.len == 0 {
            return Some("");
        }
        if self.ptr.is_null()
            || (self.ptr as usize) < (1 << 16)
            || self.len > 10_000_000
            || (self.ptr as usize).checked_add(self.len as usize).is_none()
        {
            return None;
        }
        let slice = unsafe { std::slice::from_raw_parts(self.ptr, self.len as usize) };
        std::str::from_utf8(slice).ok()
    }
}

impl Str {
    /// The text as an owned `String`: one allocation and one copy.
    ///
    /// Inherent on purpose.  Emitted code writes `x.to_string()` wherever a text view
    /// becomes an owned text, and without this that call is the blanket `ToString` over
    /// [`Display`](std::fmt::Display): a `Formatter`, `fmt::write`, and a `String` that grows
    /// as it is written.  The result is the same bytes either way — and the same CAPACITY:
    /// that path reserved at least eight bytes for a text that is not empty, and a text
    /// built from a short one and then appended to (a character, then the rest) reallocated
    /// at its first append when this allocated the exact size.
    #[must_use]
    #[inline]
    #[expect(
        clippy::inherent_to_string_shadow_display,
        reason = "the same text as Display writes, without the formatting machinery"
    )]
    pub fn to_string(&self) -> String {
        let text = self.str();
        if text.is_empty() {
            return String::new();
        }
        let mut owned = String::with_capacity(text.len().max(8));
        owned.push_str(text);
        owned
    }
}

impl std::ops::Deref for Str {
    type Target = str;
    fn deref(&self) -> &str {
        self.str()
    }
}

impl std::fmt::Display for Str {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.str())
    }
}

impl PartialEq<str> for Str {
    fn eq(&self, other: &str) -> bool {
        self.str() == other
    }
}

impl PartialEq<&str> for Str {
    fn eq(&self, other: &&str) -> bool {
        self.str() == *other
    }
}

impl PartialEq<Str> for &str {
    fn eq(&self, other: &Str) -> bool {
        *self == other.str()
    }
}

impl PartialEq<String> for Str {
    fn eq(&self, other: &String) -> bool {
        self.str() == other.as_str()
    }
}

impl PartialEq<Str> for String {
    fn eq(&self, other: &Str) -> bool {
        self.as_str() == other.str()
    }
}

impl PartialOrd<str> for Str {
    fn partial_cmp(&self, other: &str) -> Option<std::cmp::Ordering> {
        self.str().partial_cmp(other)
    }
}

impl PartialOrd<&str> for Str {
    fn partial_cmp(&self, other: &&str) -> Option<std::cmp::Ordering> {
        self.str().partial_cmp(*other)
    }
}

impl PartialOrd<Str> for &str {
    fn partial_cmp(&self, other: &Str) -> Option<std::cmp::Ordering> {
        (*self).partial_cmp(other.str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub type_nr: i8,
    pub position: u16,
    /// The field's storage START: the `min` a `Parts::Byte` / `Parts::Short` subtracts
    /// when it stores a value and adds back when it reads one.
    ///
    /// It travels WITH the key because the comparison happens in `compare_key` /
    /// `hash_ref` / `get_key`, none of which can see the type table — so without it a
    /// narrow key cannot be decoded from the key alone.
    ///
    /// `0` for every width that stores raw (`integer`, `long`, `text`, `float`, `single`,
    /// `Parts::Int`, `Parts::ShortRaw`) — inert there, and also the correct value for a
    /// `u8` / `u16` whose range starts at zero.
    ///
    /// ⚠ A wrong `start` breaks EQUALITY only. Ordering survives it, because subtracting
    /// a constant is monotonic — so the symptom is "the record is missing" from a lookup
    /// whose insert and count both worked, not a decode error. (loft#812)
    pub start: i32,
}

#[derive(Clone)]
pub enum Content {
    Long(i64),
    Float(f64),
    Single(f32),
    Str(Str),
}

impl std::fmt::Display for Content {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Content::Long(l) => write!(f, "{l}"),
            Content::Float(l) => write!(f, "{l}"),
            Content::Single(l) => write!(f, "{l}"),
            Content::Str(l) => write!(f, "{}", l.str()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, PartialOrd, Eq, Ord)]
pub enum Simple {
    Number(i64),
    Text(String),
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct DbRef {
    pub store_nr: u16,
    pub rec: u32,
    pub pos: u32,
}

/// The `pos` bit that marks a null as already reported ([`DbRef::NULL_REPORTED`]).
pub const REPORTED_BIT: u32 = 0x8000_0000;

impl DbRef {
    /// The canonical null-reference sentinel (`store_nr == u16::MAX`).  Store
    /// allocation asserts `slot != u16::MAX`, so this is distinct from every
    /// real store — and from a valid-but-empty vector (a real store with
    /// `rec == 0`).  It is the one representation of an *absent* heap value:
    /// struct reference, struct-enum, and — plan-25 (@PLN25) — vector.
    pub const NULL: DbRef = DbRef {
        store_nr: u16::MAX,
        rec: 0,
        pos: 0,
    };

    /// A null whose absence is already ACCOUNTED for: the access that found the place absent
    /// reported it (an out-of-range index, `@FR-H-Index`), a guard owns the null (the silent
    /// read), or a store's `else` arm does (`@FR-H-Write-Else`).  A write that lands nowhere through it says nothing more; a write
    /// through any other null reports `write_dropped` (`@FR-E-Report`).  The mark is the top
    /// bit of `pos`, a word a null never reads — every null test asks `rec` or `store_nr` —
    /// and `pos + field` keeps the bit, so a field written under a reported element is
    /// accounted for too.  No real record's position reaches it: a store is far below 2^31
    /// words.
    pub const NULL_REPORTED: DbRef = DbRef {
        store_nr: u16::MAX,
        rec: 0,
        pos: REPORTED_BIT,
    };

    /// True for a write target that names no record and whose absence nothing has reported
    /// yet — the one question a dropped write asks before it reports (`@FR-E-Report`).
    #[must_use]
    pub const fn absence_unreported(&self) -> bool {
        self.rec == 0 && self.pos & REPORTED_BIT == 0
    }

    /// True for a place that is absent and whose absence is accounted for already: an access
    /// further along it says nothing more (`@FR-E-Report`).
    #[must_use]
    pub const fn absence_reported(&self) -> bool {
        self.rec == 0 && self.pos & REPORTED_BIT != 0
    }

    /// True when this reference is the null sentinel (absent value).  The
    /// single home for the null test: every store accessor consults it before
    /// dereferencing, so an absent value never indexes `stores[u16::MAX]`.
    #[must_use]
    pub const fn is_null(&self) -> bool {
        self.store_nr == u16::MAX
    }

    /// The VALUE spelling of this reference: [`DbRef::NULL`] when it names no record,
    /// itself otherwise.
    ///
    /// Enforces @FR-L-Null for a reference that leaves its slot as a value — a local, a
    /// parameter, a return, the subject of `??` or `?`: absence there is `nullref` and
    /// nothing else.  A slot spells absence its own way (a zero record pointer, a
    /// discriminant of 0, [`DbRef::ABSENT_REC`]) and a read that names no record — an index
    /// past the end, a keyed miss, a zero child pointer — would otherwise hand that slot
    /// spelling up as a `DbRef` with the container's live `store_nr` and `rec == 0`.  A
    /// handle test reads the `store_nr` alone (`OpRefIsNull`), a bind copies from the
    /// record it names, and the two disagreed about one value: `x = v[i]` past the end was
    /// present to `x == null`, and the bind's copy was a record of garbage (loft#1374).  So
    /// every read that can name no record answers through this at the point the value is
    /// minted, and no consumer has to know a second spelling.
    #[must_use]
    pub const fn or_null(self) -> DbRef {
        if self.rec == 0 { DbRef::NULL } else { self }
    }

    /// The record id a COLLECTION FIELD stores to mean *absent* (loft#917).
    ///
    /// [`DbRef::NULL`] says absent in the `store_nr`, which a field cannot use: a field
    /// keeps only the 4-byte record id and [`Stores::get_ref`] rebuilds the rest from the
    /// HOLDER's store, so `store_nr` is always a real store there. Record id `0` was the
    /// only other candidate and it already means the EMPTY collection — which is why
    /// `xs: null` and `xs: []` used to lower to the identical `OpSetInt4(h, 8, 0)` and
    /// `xs == null` could never answer true.
    ///
    /// So absence gets its own reserved id, the same way a store reserves `u16::MAX`
    /// (`database_named` asserts `slot != u16::MAX`). A record id indexes WORDS within a
    /// store, so this is one word past the largest addressable store — unreachable for the
    /// same reason, and now reserved rather than merely improbable.
    pub const ABSENT_REC: u32 = u32::MAX;

    #[must_use]
    pub fn plus(&self, pos: u32) -> DbRef {
        DbRef {
            store_nr: self.store_nr,
            rec: self.rec,
            pos: self.pos + pos,
        }
    }

    #[must_use]
    pub fn min(&self, size: u32) -> DbRef {
        DbRef {
            store_nr: self.store_nr,
            rec: self.rec,
            pos: self.pos - size,
        }
    }

    pub fn push<T: 'static + Copy>(&mut self, stores: &mut [Store], value: T) {
        stores[self.store_nr as usize].write::<T>(self.rec, self.pos, value);
        self.pos += size_of::<T>() as u32;
    }
}

/// `@FR-E-Eq-Key`, @C91 — a float key's order: `total_cmp`, with the sign of zero dropped
/// first, so two keys are one entry exactly when `==` answers true, and `0.0 == -0.0` does.
/// `total_cmp` alone orders `-0.0` before `0.0`, which kept them as two entries of one `hash` /
/// `sorted` / `index`.  And `@FR-E-NullArg`: the null (the reserved NaN) orders BELOW every
/// value, as `<` places it — `total_cmp` put it above (a collection that stores this order
/// says so in its layout, `placement::KEY_ORDER`).
#[inline]
fn single_cmp(v1: f32, v2: f32) -> Ordering {
    let zero = |v: f32| if v == 0.0 { 0.0 } else { v };
    match (v1.is_nan(), v2.is_nan()) {
        (false, false) => zero(v1).total_cmp(&zero(v2)),
        (n1, n2) => n2.cmp(&n1),
    }
}

/// See [`single_cmp`] (`@FR-E-Eq-Key`, `@FR-E-NullArg`).
#[inline]
fn float_cmp(v1: f64, v2: f64) -> Ordering {
    let zero = |v: f64| if v == 0.0 { 0.0 } else { v };
    match (v1.is_nan(), v2.is_nan()) {
        (false, false) => zero(v1).total_cmp(&zero(v2)),
        (n1, n2) => n2.cmp(&n1),
    }
}

/// `@FR-E-NullArg` — a text key's order: the order `<` answers on text
/// (`ops::op_lt_text`), a null text (the sentinel `"\0"`) before every text, `""` included;
/// a byte compare put it after `""`.
#[inline]
fn text_key_cmp(a: &str, b: &str) -> Ordering {
    let (an, bn) = (crate::text_null::is_null(a), crate::text_null::is_null(b));
    if an || bn {
        return bn.cmp(&an);
    }
    a.cmp(b)
}

/// Use-after-free detector (`LOFT_UAF=1`).  When on, `free_named` records each
/// freed store slot; after the op completes, the dispatch loop scans every
/// active frame for a variable that (a) still holds a `DbRef` into a
/// just-freed slot and (b) has a FUTURE READ in its function's bytecode (a
/// `OpVarRef`/`OpVarVector` load of its slot not consumed by an `OpFreeRef`-
/// family op).  Under the single-owner store model (Plan-57: no refcount) that
/// combination means the store was freed while still in use — the premature
/// free behind the store-lifetime Heisenbug family (#248/#290/#303) — and the
/// panic lands AT the offending free.  One cached env read; off by default.
pub fn uaf_check_enabled() -> bool {
    static UAF: OnceLock<bool> = OnceLock::new();
    *UAF.get_or_init(|| env_set("LOFT_UAF"))
}

/// `LOFT_RETURN_DRIFT` — report each function whose return dependencies differ between pass 1
/// and pass 2 (`Parser::report_return_drift`), the census `scripts/return_drift.py` reads for the
/// stale-borrow class of loft#2660 (@PLN233).  A measurement, off by default: one cached env read.
pub fn return_drift_enabled() -> bool {
    static DRIFT: OnceLock<bool> = OnceLock::new();
    *DRIFT.get_or_init(|| env_set("LOFT_RETURN_DRIFT"))
}

/// `LOFT_NO_LATE_BORROWS=1` — a return's borrows are the ones pass 1 read, without those that come
/// through a call to a function not read yet (`Parser::close_late_borrows`).
pub fn late_borrows() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_LATE_BORROWS").is_some())
}

/// `LOFT_NO_NAMED_COPY_FLOW=1` — a local the program names is read as a view of what a call
/// answered it (`Parser::note_answer_flow`).
pub fn named_copy_flow_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_NAMED_COPY_FLOW").is_some())
}

/// `LOFT_NO_FRAME_BUFFER_FOR_CALL=1` — a returned call whose answer is copied keeps the buffer this
/// frame got from its own caller, unless the copy fills that same one
/// (`Parser::hand_call_a_frame_buffer`).
pub fn frame_buffer_for_call() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_FRAME_BUFFER_FOR_CALL").is_some())
}

/// `LOFT_UAF_SRC` — the cheap companion to `LOFT_UAF`: record each free's pc and
/// report when `do_copy_record` reads a still-freed SOURCE, but SKIP the expensive
/// per-op frame scan (which floods + slows a real-scale run past its timeout before
/// the faulting copy is reached).  Enables the same `uaf_freed_this_op` recording.
pub fn uaf_src_enabled() -> bool {
    static UAF_SRC: OnceLock<bool> = OnceLock::new();
    *UAF_SRC.get_or_init(|| env_set("LOFT_UAF_SRC"))
}

/// Either UAF instrument is on (gates the `uaf_freed_this_op` recording in `free_named`).
#[must_use]
pub fn uaf_any_enabled() -> bool {
    uaf_check_enabled() || uaf_src_enabled() || uaf_gen_enabled()
}

/// `LOFT_POISON=1` (@PLN54 S3) — the arena poison-on-free keystone. When on, `free_named`
/// overwrites a freed store's payload (past the 8-byte size header) with `0xDEADBEEF`, so a
/// dangling-`DbRef` read after free hits loud, deterministic garbage — an out-of-range
/// `store_nr` that trips the read guards — instead of silent stale data. This is the
/// store-internal use-after-free blind spot Miri/ASan/Valgrind all share, because loft's
/// arena "free" is not a libc `free()`. Works on BOTH backends (native-generated code calls
/// the same `free_named`), on any rustc, no nightly. One cached env read; off by default.
/// (The buried `LOFT_LOG=poison_free` path still flips the same poison; this is its dedicated,
/// documented front door, and the one the fuzz-proof harness drives.)
#[must_use]
pub fn poison_enabled() -> bool {
    static POISON: OnceLock<bool> = OnceLock::new();
    *POISON.get_or_init(|| env_set("LOFT_POISON"))
}

/// `LOFT_POISON_HOST=windows` — a loft PROGRAM runs as if on Windows, on
/// Linux and macOS: its paths are read under Windows' rules and the file system answers by
/// them (`file_access`'s emulated host).  Same family as `LOFT_POISON`: a run-mode switch that
/// makes a defect invisible on a normal run show, real code in every build.  `None` when
/// unset; an unknown value says so once and is off.  On Windows it changes nothing.
#[must_use]
pub fn poison_host() -> Option<crate::file_access::Flavor> {
    static HOST: OnceLock<Option<crate::file_access::Flavor>> = OnceLock::new();
    *HOST.get_or_init(|| match env_value("LOFT_POISON_HOST").as_deref() {
        None | Some("" | "0") => None,
        Some(v) if v.eq_ignore_ascii_case("windows") => Some(crate::file_access::Flavor::Windows),
        Some(v) => {
            crate::loft_eprintln!(
                "loft: LOFT_POISON_HOST={v} is not a host loft emulates (windows); ignored"
            );
            None
        }
    })
}

/// `LOFT_COPY_DUMP=1` (@PLN90 phase 1) — print one line per executed deep STRUCTURE copy
/// (a record copy `OpCopyRecord`, or a vector append that deep-copies its source elements
/// `vector_add`). The instrument that makes copies VISIBLE: it is the runtime ground truth
/// for every copy + its size, so the compile-time copy-vs-borrow decision can be checked to
/// cover them all (COPY_DIAGNOSTICS.md). One cached env read; off by default, no hot-path cost.
#[must_use]
pub fn copy_dump_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_COPY_DUMP"))
}

/// `LOFT_REPORT_COPIES=1` (or the `--report-copies` CLI flag) — @PLN90 Step 5. The USER-FACING
/// copy report: the *unbound* structure copies (Avoidable + Forced) with a source location, the
/// copied type, and a fix hint, plus a rollup + the ranked Avoidable worklist. Enables the
/// bound-vs-unbound survival classification (like `LOFT_COPY_SURVIVAL`) so the buckets are real.
/// Off by default, one cached env read. See `use_analysis::report_copies`, COPY_DIAGNOSTICS.md.
#[must_use]
pub fn report_copies_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_REPORT_COPIES"))
}

/// `LOFT_EXPLAIN=1` (or `--explain`) — @PLN131: print the FIX line(s) under each diagnostic
/// that carries them.
///
/// A diagnostic says what is WRONG; a fix says what to write INSTEAD, and that second half is
/// where most of the learning is. Opt-in, and showing only — nothing rewrites source. The
/// concept named on each line (`move`) is a handle onto the feature catalogue rather than an
/// explanation inline, because the explaining belongs in the docs.
///
/// Off by default: the fix lines are worth reading when you are acting on a diagnostic and
/// noise when you are not, and loft is meant to be quiet.
#[must_use]
pub fn explain_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_EXPLAIN"))
}

/// `LOFT_DROP_COPY_CENSUS=1` — @PLN163 P0: list every place the program deep-copies a record
/// that has a release to run, one line per site on stderr, followed by the site count.
///
/// Not a user diagnostic.  It measures how far the copy-lease rules reach — which copies a type
/// without `OpCopy` will refuse, and which copies of a leasing type will run the hook — so its
/// audience is this repo.  Compile-time only, and the count line is printed even when it is zero,
/// so a run that found nothing can be told apart from a run that never looked.
#[must_use]
pub fn drop_copy_census_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_DROP_COPY_CENSUS"))
}

/// @PLN163 P3: a written copy of a droppable is a compile-time ERROR, and so is a read of a name
/// whose value moved — default ON; `LOFT_NO_LEASE_REFUSE=1` switches both off.
///
/// `(H-Copy-Refuse)` makes a copy of a type that owns a droppable without `OpCopy` an error on
/// the line that writes it, because two structures on one resource release it twice; `(H-Spent)`
/// makes a moved name spent, so a later read reads a value another structure now releases.  The
/// census (`LOFT_DROP_COPY_CENSUS`) reports the first verdict; `crate::spent` finds the second.
///
/// The switch-off is the drop gate's (`tests/ownership_drop_gate.rs`): its cells measure how
/// many times each refused shape releases, which is what @PLN163 P5 removes the old release
/// machinery against, and a cell that does not compile measures nothing.  It is also the first
/// bisect step for a program that stopped compiling with `copy-of-droppable` or
/// `read-after-move` — and only that: with the machinery that moved a release across a copy
/// removed, a refused copy compiled under it is two structures that each release the resource.
/// The switch shows WHICH line the rules refuse; the program it compiles is not a working one.
#[must_use]
pub fn lease_refuse_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LEASE_REFUSE"))
}

/// `LOFT_COPY_MANIFEST=1` — @PLN130: the emission-manifest GUARD. Each generator records every
/// deep copy it WRITES; this reports the ones the copy diagnostic produced no verdict for.
///
/// Not a user diagnostic — it reports a hole in the COMPILER (a copy no analysis accounts for),
/// so its audience is CI and this repo, not a loft author. Compile-time only: nothing it measures
/// reaches a compiled program. Opt-in while the uncovered set is non-empty; the intent is a CI
/// gate once it reaches zero, not a message on a user's build.
#[must_use]
pub fn copy_manifest_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_COPY_MANIFEST"))
}

/// `LOFT_WARN_COPIES=1` — @PLN90 W5: the ENFORCED copy lint. Routes the user-facing copy report's
/// **Avoidable** rows (a still-live structure duplicated where a borrow/move would do) through the
/// normal `Level::Warning` diagnostics channel, so they surface as warnings during a normal compile
/// (not only under `--report-copies`). Opt-IN + default OFF: the Avoidable set is not yet drained
/// (A2/field-return still copies), so default-on would over-warn on copies the compiler is about to
/// stop making — promote to default once that set is empty. One cached env read. See
/// `use_analysis::warn_copies`, COPY_DIAGNOSTICS.md.
#[must_use]
pub fn warn_copies_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_WARN_COPIES"))
}

/// @PLN107: the dead-store lint. Warns when a non-escaping local OWNS a copy that is mutated via
/// an `OpSet*` but whose value is never read (the copy-mutate footgun, e.g. `d = self.data;
/// d[i] = x` where the bind COPIES so the write is lost). **Default ON** (S5) after the S4
/// suite-wide sweep proved the whole corpus clean (stdlib + all `tests/scripts` + fixture libs +
/// `tests/lib` + examples); `LOFT_NO_DEAD_STORES` opts out. One cached env read. See
/// `use_analysis::warn_dead_stores`, `doc/claude/plans/107-dead-code-lint/`.
/// `LOFT_TAIL_CALL_IN_NAMED_BUFFER=1` — a tail self-call is written into a text buffer that is
/// the author's own local directly again, where the jump cannot find it
/// (`scopes::insert_free::text_return_buffer_for`, `(R-TailSelf)`).
#[must_use]
pub fn tail_call_in_named_buffer() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TAIL_CALL_IN_NAMED_BUFFER"))
}

/// `tail-call-not-jumped` (`(R-TailSelf)`, @C155): a self-call in tail position that stays an
/// ordinary call.  **Default ON**; `LOFT_NO_TAIL_WARN` silences the warning for one run and
/// leaves the jump itself alone — `LOFT_NO_TAIL_SELF` is the switch that turns the jump off.
/// For a recursion over a tree known shallow (an AST walk), where every site would need its
/// `r = f(…); r`.  One cached env read.
#[must_use]
pub fn tail_warn_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_TAIL_WARN"))
}

#[must_use]
pub fn dead_stores_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_DEAD_STORES"))
}

/// @PLN139 stage G: the double-move lint. Warns when one droppable value is handed to TWO
/// owners — `c = mk(); s1 = S { h: c }; s2 = S { h: c }` — because @PLN139 made a copy into a
/// container a MOVE, so each container's death releases what it took and the one resource is
/// released twice. Before the cascade this shape merely leaked; the cascade is what turns it
/// into a double close, which is why the diagnostic ships with it.
///
/// `warning` tier, per the two-tier rule: ignoring it produces a wrong result. It fires only
/// where BOTH hand-offs are certain to run, so mutually-exclusive branches stay silent.
/// **Default ON**; `LOFT_NO_DOUBLE_MOVE` opts out. One cached env read. See
/// `use_analysis::warn_double_move`, `doc/claude/plans/139-drop-cascade.md`.
#[must_use]
pub fn double_move_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_DOUBLE_MOVE"))
}

/// loft#980: the unchecked struct-enum variant field. Warns where `c.field` names a field
/// only SOME variants declare — the access resolves at compile time to the first variant
/// that has it, the layout gives a shared name+type one slot, and the tag is never
/// consulted, so on any other variant the read answers that variant's bytes and a write
/// lands in them with the tag left alone.
///
/// Direct payload access STAYS: C89 decided permanently that enum payloads are named
/// fields you read straight, with matching for dispatch rather than extraction, and the
/// common-prefix case (every variant declares the field) is correct today. The silence on
/// the PARTIAL case was the defect.
///
/// `warning` tier, per the two-tier rule: ignoring it produces a wrong result. Quiet for a
/// synthetic `__nullable<S>`, whose payload access is @PLN25's null model rather than a
/// user-visible variant question. **Default ON**; `LOFT_NO_VARIANT_FIELD` opts out. One
/// cached env read. See `parser::fields::warn_unchecked_variant_field`.
#[must_use]
pub fn no_variant_field_warning() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_VARIANT_FIELD"))
}

/// loft#894: the lost-temporary-write lint. Warns when a call writes through a by-value
/// struct parameter whose argument is a value RETURNED by another call — `hurt(first(s),
/// 10.0)`, where the returned struct is a copy that lives in a `__lift_N` temporary and is
/// freed at the end of the statement, so the write reaches nothing. The same write through
/// the element itself (`hurt(s.es[0] ?? E {}, …)`) lands, and nothing at the call site
/// distinguishes the two — which is what makes it worth a diagnostic.
///
/// `warning` tier, per the two-tier rule: ignoring it produces a wrong result (dryopea lost
/// six tests to one such accessor, each reading as a bug in the thing being mutated). It is
/// therefore an UNDER-approximation — it reports only writes it can prove unobservable from
/// the lift temporary, and stays silent when the result is bound to a real local, which is a
/// copy the program can still read (`warn_copies`' domain).
/// **Default ON**; `LOFT_NO_LOST_TEMP_WRITE` opts out. One cached env read. See
/// `use_analysis::warn_lost_temp_writes`.
#[must_use]
pub fn lost_temp_writes_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LOST_TEMP_WRITE"))
}

/// loft#914: the omitted-constructor-field nudge. A struct literal that names SOME fields and
/// leaves another out gives the omitted one its type's zero — and nothing distinguishes that
/// from an author who wrote the zero deliberately. It is dangerous exactly where zero is a
/// meaningful value of the field's domain: dryopea's palette index wanted `-1` for "nothing
/// selected", got `0`, and `0` is the palette entry that erases.
///
/// `advice` tier, per the two-tier rule: the zero is the DOCUMENTED behaviour of an omitted
/// field (LOFT.md § constructors, locked by `tests/scripts/06-structs.loft`), so the code is
/// correct as written and ignoring this cannot produce a result the language did not promise.
/// It reports a better spelling, and the spelling already exists — a declared field default
/// (`palette_pick: integer = -1`) — which is the discoverability gap actually being closed.
///
/// Deliberately quiet on the two shapes that say something: a field WITH a declared default is
/// the author stating that omitting it is fine, and a NULLABLE field's absence is a value it
/// can hold. A bare `S {}` is also exempt — it asks for the whole default record, and a reader
/// meeting it knows every field is defaulted; the ambiguity is only in the PARTIAL literal,
/// where the author singled some fields out and a reader cannot tell whether the rest were
/// considered.
///
/// **Default ON**; `LOFT_NO_OMITTED_FIELD` opts out. One cached env read.
#[must_use]
pub fn omitted_field_lint_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_OMITTED_FIELD"))
}

/// `match-scalar-hole`: a `match` over a plain struct whose arms leave a value out — the match
/// answers null for it (`(M-Total)`) or, as a statement, does nothing.  ADVICE: the null is the
/// rule's answer and the type carries it.
///
/// **Default ON**; `LOFT_NO_SCALAR_HOLE` opts out. One cached env read.
#[must_use]
pub fn scalar_hole_lint_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SCALAR_HOLE"))
}

/// @C127 — a compound step whose result does not fit a DECLARED narrow range takes that
/// type's DEFAULT, and nothing at the site says so.
///
/// `x: u8 = 250; x += 10` answers `0`; `h: integer limit(1000, 1100) = 1050; h += 5000`
/// answers `1000`.  The WRITTEN-OUT form (`x = x + 10`) is refused at compile time, because
/// there the value is a plain `integer` flowing into a narrow slot — so this is the one
/// arithmetic shape where the language cannot ask the author what an unfitting result should
/// become, and C127's answer is the type's default.  The silence was the defect: a fallback
/// the author did not write is exactly what a silent language would hide.
///
/// The cure is the pair `@FR-E-Uncomp-Seen` already fuses — an `if !place { … }` as the very
/// next statement reads the fit failure — or the author choosing the value with
/// `place = (place + n) ?? d`, which `range_guard_inside_discharge` owns and this is quiet on.
///
/// `advice` rather than `warning` by the two-tier rule: the default IS what the language
/// promises for an unfitting value (C127, `@FR-E-Uncomp-NN`), so ignoring this cannot produce
/// a result the language did not promise.  It reports a check worth writing, and the check
/// already exists.
///
/// Quiet where the target keeps a code for its own failure — a `τ?`, an `i32`, a plain
/// `integer` — because there the failure is readable from the value anywhere, with no help
/// from the site (`IntegerSpec::non_null_reads_null` is the one home for that split, and it
/// is the same predicate the stored default is chosen by).
///
/// **Default ON**; `LOFT_NO_NARROW_FALLBACK` opts out. One cached env read.
#[must_use]
pub fn narrow_fallback_lint_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_NARROW_FALLBACK"))
}

/// loft#926 — one struct literal filling TWO members of a linked collection group.
///
/// Two collection fields over one element type, at least one of them keyed, are auto-linked:
/// two routes to a SINGLE record set, where filling either fills both (DATABASE.md § Clearing
/// one member of a linked group). That is documented and deliberate, so the DECLARATION says
/// nothing — a program that means it fills one member and reads through both.
///
/// The literal filling a second member is where the author's model is demonstrably the other
/// one: giving each member its own records only makes sense for independent collections, and
/// these are not. Three of loft's own fixtures had written exactly that and were relying on a
/// defect to hide it (loft#924) — with that defect fixed they behave as the group they are,
/// and two of the three had meant the collections to be independent.
///
/// `advice` rather than `warning` by the tier rule: the result IS what the language promises,
/// so ignoring it cannot produce a result the language did not document. What is wrong is the
/// author's model, which is what an advice line is for.
///
/// **Default ON**; `LOFT_NO_LINKED_GROUP` opts out. One cached env read.
#[must_use]
pub fn linked_group_lint_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LINKED_GROUP"))
}

/// A linked collection group whose members are declared APART — with an unrelated field
/// between them.
///
/// The group itself is deliberate and common (`{ tiles: vector<Tile>, by_key: hash<Tile[k]> }`
/// is the idiom), so naming every one of them would be noise on correct code — which is why
/// the double-fill advice above speaks at the LITERAL instead. Non-adjacency is the signal
/// that separates the two: the idiom is written TOGETHER, because the author is thinking of
/// one thing with two views, while a group nobody intended is two fields added at different
/// times for different reasons — and that is exactly when unrelated fields end up between
/// them.
///
/// Adjacency does not change what the program does, so this is a claim about INTENT and
/// therefore only ever `advice`. It is also the one lint here whose false positive is still
/// worth printing: a reader who meant the pairing learns nothing they did not know, and a
/// reader who did not learns the one fact that makes their `len(view) == 0` explicable.
///
/// Owned source only — a consumer cannot rearrange a library's struct, so advising about one
/// is noise they cannot act on.
///
/// **Default ON**; `LOFT_NO_GROUP_APART` opts out. One cached env read.
#[must_use]
pub fn group_apart_lint_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_GROUP_APART"))
}

/// loft#2216 — `advice[linked-group-same-key]`: two members of one linked collection group
/// (@FR-Col-Group) of the same kind over the same key.  They hold the same records the same
/// way, so the pair is almost always two tables meant to be separate that share an element
/// type.  Advice, because an intended group is never wrong.
///
/// **Default ON**; `LOFT_NO_GROUP_SAME_KEY` opts out. One cached env read.
#[must_use]
pub fn group_same_key_lint_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_GROUP_SAME_KEY"))
}

/// loft#940 — a library's free function that no bare call can reach.
///
/// A call `f(x, …)` resolves the METHOD spelling `t_<type-of-x>_f` before the free `n_f`
/// (`Data::find_fn`), and a method lives in its receiver type's shared, global attribute
/// table. So a library's `fn f(x: τ, …)` is unreachable by its bare name whenever the stdlib
/// declares `f(both: τ, …)` / `f(self: τ, …)` — from a consumer that imported it, from the
/// library's own other modules, and from the declaring file itself.
///
/// The DEFINITION stays legal, which is @PLN102 @C97: a library's names are module-scoped, so
/// `mylib::f` still reaches it and the stdlib can grow without breaking a shipped library.
/// What @C97 left silent is that the bare name then belongs to the stdlib — the author writes
/// a function, every unqualified call goes somewhere else, and nothing says so.
///
/// `warning` rather than `advice` by the tier rule: ignoring it produces a WRONG RESULT, not
/// merely a worse spelling. The reporter's `clamp` differed from the stdlib's only where
/// `lo > hi`, so the port ran the wrong function everywhere and agreed with the right one
/// almost everywhere; the published `regex::find(pattern, input)` has the stdlib's exact
/// arity and argument types, so a bare `find(p, i)` type-checks and answers the wrong thing.
///
/// The same-named free function on a DIFFERENT receiver type stays quiet — arg-type dispatch
/// keeps it reachable, which is the case `tests/scripts/06-function.loft` exercises.
///
/// **Default ON**; `LOFT_NO_SHADOWED_BY_METHOD` opts out. One cached env read.
#[must_use]
pub fn shadowed_by_method_lint_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SHADOWED_BY_METHOD"))
}

/// A NULLABLE return gets the same hidden `__retbuf` its non-nullable twin gets — a collection
/// (loft#938) and a record or record enum (`@FR-N-Road`) — **DEFAULT ON**. Opt OUT
/// with `LOFT_NO_NULLABLE_RETBUF`, which restores the buffer-less `τ?` for all three.
///
/// # What it is for
///
/// The buffer is what makes ownership INVARIANT at the call site. With one, the callee
/// normalises every arm into the caller's buffer and the caller always owns the result;
/// without one, `-> vector<T>?` has nothing to deliver into, so the caller inherits
/// whatever store the callee happened to allocate — a fresh one per loop turn against a
/// single scope-exit free, which leaks. The ABI removes the variance rather than deciding
/// it. The non-nullable twin has always been clean for exactly this reason:
///
/// ```text
/// if n == 1 { OpClearVector(__retbuf); OpAppendVector(__retbuf, v, 0);       __retbuf }
/// else      { …build…; OpClearVector(__retbuf); OpAppendVector(__retbuf, _vec_1, 0);
///             OpFreeRef(__vdb_1);                                            __retbuf }
/// ```
///
/// # The shape question, and where it must be asked
///
/// `Optional(Vector)` and `Vector` share one runtime layout, so **a bare `matches!` on
/// `Type::Vector` silently excludes the nullable form**. Every gate on the delivery path has
/// to peel first — [`Type::ret_promo_base`] / [`Type::ret_promo_peels`] do it, and are the
/// identity when this is off, which is what makes the opt-out exact.
///
/// ⚠ Peeling is not enough on its own: a gate must also ask about the **return TYPE**, not
/// the returned VALUE. `v = src(i); return v;` types the local `v` as `Optional(Vector)`, so
/// a gate reading the local's own type (as `fresh_owned_vector_deps` does) sees a shape the
/// return type never had. When that gate misses, `block_result`'s tail intercept does not
/// fire and `ref_return` is never called for the function at all — the arm hands back its own
/// store while the caller's buffer stays untouched and is freed empty. Nothing reports it.
///
/// It needed [`optional_dep_peel`] with it, and neither alone is an improvement — see there.
///
/// # For whoever changes this
///
/// The peel covers every shape that takes the buffer, through one predicate
/// (`Type::ret_promo_base`).  A `null` answer is a value the caller reads, so a delivery that
/// copies a tail into the buffer copies PER ARM and leaves a `null` arm null, and copies a
/// nullable local only where it is present — `materialize_vector_arms_into` for a collection,
/// `materialize_return_into` for a record.  Copying a whole nullable tail into the buffer is the
/// mistake every site on this path has to avoid: the clear-and-append copy reads an absent
/// source as EMPTY.  A collection's `null` arm answers the buffer marked absent instead
/// (`null_exit::rewrite`, `@FR-N-Road`), which reads `null` and keeps one owner on every arm.
///
/// The bind that receives a nullable record is the dense arm's
/// (`use_analysis::first_bind_shape`), so the loft#1200 `__lbo_` flag stands down while this
/// is on.
///
/// Reach for [`trace_ret_promotion`] first — it prints an ENTER line per `ref_return` call and
/// a verdict line per candidate, and the difference between "no verdict" and "no ENTER" tells
/// you which of the two gates above you are looking at. Then `LOFT_STRICT_STORES=1`: every
/// VALUE this path produces is correct whether or not delivery worked, so a green run without
/// it is not evidence — only the store census distinguishes the two.
#[must_use]
pub fn nullable_ret_buffer() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_NULLABLE_RETBUF"))
}

/// `LOFT_NO_DEMOTE=1` — `@FR-R-Demote`: a record literal rebound into its own local with that
/// local as an out-of-line field (`h = Node { v: i, next: h }`) copies the old record into the
/// field again, where the default moves it there in the local's own store (`Parser::parse_object`).
/// The bisect step for a wrong answer or a leak in a list or tree built by rebinding.
#[must_use]
pub fn demote_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_DEMOTE"))
}

/// `LOFT_NO_CAPREBIND_KEEP=1` — `@FR-L-CapRebind`: a store a CAPTURED local was ever bound to
/// may be freed at its last read again (`scopes::last_use`), where the default keeps its
/// scope-exit free because a closure record built over the local still reads it.  The bisect
/// step for a closure reading a store the next allocation reused.
#[must_use]
pub fn caprebind_keep() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPREBIND_KEEP"))
}

/// `LOFT_NO_CAPREBIND_MINT=1` — `@FR-L-CapRebind`: a whole-value rebind of a captured VECTOR
/// local that reads the local itself (`a = a + [3]`, `a = a[0..1]`) works in the local's store
/// again, where the default first moves the local to a fresh store while a closure record
/// holds the old one (`Parser::concat_into_a_held_store`); and a record literal whose plain field
/// has a lambda that captures the local it is assigned to refills the store that lambda holds
/// (`Parser::arm_capture_watch`).  The bisect step for a closure that
/// sees its local's later rebind.
#[must_use]
pub fn caprebind_mint() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPREBIND_MINT"))
}

/// `LOFT_NO_VARIANT_INPLACE=1` — `@FR-R-InPlaceLiteral`'s variant clause: a variant literal
/// rebound into a whole local of its struct-enum (`l = Cons { v: 1, next: Nil }`) is built on
/// a work reference and copied over again, where the default builds it in the local as a
/// struct literal is (`Parser::parse_object`) — which is also what lets `@FR-R-Demote`'s
/// variant clause move `l = Cons { …, next: l }`.  The bisect step for a wrong answer or a
/// leak in an enum local rebound by a variant literal.
#[must_use]
pub fn variant_literal_in_place() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_VARIANT_INPLACE"))
}

/// `LOFT_NO_NULLABLE_INPLACE=1` — `@FR-N-Road`: a struct literal bound to a NULLABLE local
/// (`x: S? = S { … }`) is built on a work reference again, where the default builds it in
/// the local as its dense twin does (`Parser::parse_object`).  The bisect step for a
/// nullable-only wrong answer or leak that involves a literal bind.
#[must_use]
pub fn nullable_literal_in_place() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_NULLABLE_INPLACE"))
}

/// `LOFT_OPTIONAL_DEP_PEEL=1` — loft#938, HALF ONE of the `LOFT_NULLABLE_RETBUF` blocker.
/// **OPT-IN, DEFAULT OFF**, and the reason is that it is half.
///
/// `call_dependencies` translates a callee's return deps — ATTRIBUTE indices in callee space —
/// onto the caller's variables. Every arm of it matches a BARE shape, so an `Optional` return
/// matched none and fell through `else { tp }`, which hands the declared type back verbatim
/// with those indices still in it. Read in the caller they are frame variable NUMBERS, so the
/// result was typed as borrowing whichever local happened to hold that number. When set, the
/// `Optional` is peeled before the shape question and restored on the answer, so each call site
/// names its own buffer (`__ref_3` / `__ref_4`, not both naming `gd`).
///
/// That is unambiguously the right translation, and on its own it makes things no better: the
/// OTHER half is that an enum-dispatched arm which binds the inner call to a local and returns
/// it never writes the `__retbuf` it was handed — it allocates its own store and returns that
/// (`LOFT_TRACE_RETPROMO=1` prints no line for it at all, so the gate is upstream of
/// `classify_ret_promotion`). Caller dep and callee delivery therefore disagree, and believing
/// either leaves the other wrong: with the stale dep the store is freed on an unrelated local's
/// schedule (`USE AFTER FREE`), with the correct dep the caller frees an empty buffer and the
/// real store is never freed (`NEVER FREED`). Turning this on alone converts the first into the
/// second — a trade, not a fix, which is why it does not ship on.
///
/// Both halves land together or neither does. See
/// `known_dispatch_arm_returning_a_local_does_not_deliver` in `tests/nullable_ret_buffer.rs`,
/// which asserts the absence of BOTH (a UAF-only assertion went green on this change while the
/// store had simply stopped being freed at all).
#[must_use]
pub fn optional_dep_peel() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_OPTIONAL_DEP_PEEL"))
}

/// `LOFT_TRACE_RETPROMO=1` — name every candidate the return-buffer promotion classifies,
/// with the function, the variable and the declared return type.
///
/// Return promotion decides whether a heap return is delivered into the caller's hidden
/// `__retbuf` or left as the callee's own store, and it is invisible from the outside: the
/// only symptoms are a leak, or a store freed twice. Reconstructing it from IR has now cost
/// two sessions.
///
/// The line that mattered for loft#938 was the ABSENCE of one. A nullable collection return
/// printed nothing at all, which says the pass never ran for it — a different bug from the
/// pass running and deciding wrong, and not a distinction the IR shows. Reach for it before
/// reading a callee's body: no output means a gate upstream of the classifier.
///
/// Off by default; one cached env read.
#[must_use]
pub fn trace_ret_promotion() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_RETPROMO"))
}

/// `LOFT_LINK_WIDEN=1` — @PLN102 transparent-link widening. **OPT-IN, DEFAULT OFF** — built +
/// validated (steps 1–4) but NOT defaulted on: step 5's copy-count measurement found the win is ~0
/// in practice (the read-only-both field-bind pattern it targets is essentially absent in real loft
/// code — even the ~2000-line viewer eliminates 0 copies), while defaulting on adds per-bind analysis
/// cost (an O(n) alias scan). @C86's revisit trigger ("a profiler shows bind-copies dominating a real
/// consumer") is NOT met, so the mechanism stays opt-in, ready for when a consumer demonstrates the
/// win. When set, `analyze_fn` → `ElidePlan` links a copy-fill bind `a = s.v` where it is provably
/// SAFE (`link_is_safe`) AND UNOBSERVABLE (`link_is_unobservable`, alias-aware) — the observable
/// result is unchanged (link ≡ copy there). Cached once. See alias-where-correct{,-build}.md.
#[must_use]
pub fn link_widen_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_LINK_WIDEN"))
}

/// `LOFT_DUMP_LINK_OBS=1` — @PLN102 transparent-link widening, build step 3 (the observability
/// oracle). REPORT-ONLY: emits one `link-obs-dbg: fn=… var=… base=… unobs=0|1` line per copy-fill
/// bind — the "would a shared-store link be UNOBSERVABLE (copy ≡ link)?" verdict: neither the local
/// nor the source's store is mutated after the bind, ALIAS-AWARE (a write through a sibling `&`-alias
/// of the source counts). Drives NO codegen — byte-identical. Pinned by `tests/link_obs_oracle.rs`.
#[must_use]
pub fn dump_link_obs() -> bool {
    env_set("LOFT_DUMP_LINK_OBS")
}

/// `LOFT_DUMP_LINK_SAFE=1` — @PLN102 transparent-link widening, build step 2 (the safety oracle).
/// REPORT-ONLY: when set, the parser emits one `link-safe-dbg: fn=… var=… base=… safe=0|1` line per
/// copy-fill bind, the conservative "would a shared-store link be UAF-safe here?" verdict (source
/// outlives the local + the local does not escape). Drives NO codegen — it only prints, so it is
/// byte-identical to today. Pinned against the safety matrix by `tests/link_safe_oracle.rs`.
#[must_use]
pub fn dump_link_safe() -> bool {
    env_set("LOFT_DUMP_LINK_SAFE")
}

/// @PLN90 W1: the temporary-subject borrow-return materialise (the coordinated promotion-verdict
/// fix) — **DEFAULT ON**. When a `-> vector` fn's tail is a buffer-ABI call returning a borrow of a
/// TEMPORARY subject the fn constructs (`fn h() -> vector<E> { g(Filled{..}) }`), the borrowed view
/// dangles once the temp is freed at scope exit — a use-after-free (`cell-escape-temp`, loud on both
/// backends under `LOFT_POISON`). This SKIPS promoting the subject work-ref (keeps it a distinct
/// local, freed after the copy) and MATERIALISES the buffer work-ref into `__retbuf` (an owned copy)
/// instead of renaming it — so the subject, the scratch buffer, and `__retbuf` stay three distinct
/// stores (no collapse). Opt OUT with `LOFT_NO_A1B` (restores the old collapse — the UAF). One
/// cached env read. See `classify_ret_promotion`, borrow-return/DESIGN.md § A1b.
#[must_use]
pub fn a1b_materialise_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_A1B"))
}

/// loft#872: a work-ref mint may not RE-TYPE an argument — **DEFAULT ON**. `ref_return` promotes a
/// body work-ref to the function's hidden return-buffer argument on pass 1, and the variable tables
/// persist by NAME, so on pass 2 the same `__ref_N` name is minted again. When the site asking is the
/// return delivery, re-finding it is exactly right; when it is a DIFFERENT role — a call's out-param
/// buffer — the caller's buffer is handed to a callee that builds something else into it. The type
/// asked for is the signal, so a mint whose type differs from the argument's steps to the next name.
/// Opt OUT with `LOFT_NO_WORKREF_STEPOVER` (restores the collision: an empty vector out of the call
/// and an out-of-bounds write after it). One cached env read. See `Function::retypes_argument`.
#[must_use]
pub fn work_ref_stepover_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_WORKREF_STEPOVER"))
}

/// loft#1078: a pass-2-only object literal draws from the pass-2 work-ref sequence —
/// **DEFAULT ON**.  `parser/objects.rs`'s value-position `Object` arm is guarded by
/// `!self.first_pass`, so it mints on pass 2 only; on the shared `__ref_N` counter its
/// position therefore shifts relative to pass 1, and it was handed the name pass 1 had left
/// on the promoted return buffer.  `return_buffer()` resolves that buffer BY NAME, so the
/// literal's record and the return destination became one slot and the return re-minted it
/// with `OpDatabase` before copying — the fresh arm of `r = if c { S{a:9} } else { w }; r`
/// answered `0` on both backends.  This is loft#848's cure applied to the sibling arm of the
/// same function.  Opt OUT with `LOFT_NO_P2_OBJECT_WORKREF` (restores the shared counter, and
/// with it the collision): the A/B on one binary, and the first bisect step for a wrong value
/// out of a struct literal in value position.  It is the THIRD independent guard on the
/// collapse `LOFT_NO_A1B` and `LOFT_NO_WORKREF_STEPOVER` also guard, which is why
/// `oracle_flags_the_a1b_wrong_plan` has to disable all three to have a defect to catch.
/// One cached env read.  See `Vars::work_ref_p2`.
#[must_use]
pub fn p2_object_workref_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_P2_OBJECT_WORKREF"))
}

/// loft#953: a copy may not claim a buffer the CALLER owns — **DEFAULT ON**. `OpCopyRecord`'s
/// `0x8000` free-source bit releases the store its source came from, which is right for a callee
/// that allocated one of its own and wrong for a callee handed the caller's hidden `__ref_N`
/// destination: the value returned IS that buffer, and the caller's scope-exit `OpFreeRef` already
/// claims it. Freeing it at the call site releases it while the caller still holds it, so every
/// later turn of a loop clears and refills a freed store — silent on both backends until something
/// recycles the store number (the callee's own second vector local suffices), after which rows
/// written earlier read back empty (`--interpret`) or zeroed (`--native`). Opt OUT with
/// `LOFT_NO_RETBUF_CLAIM_GUARD` to restore the claim: the A/B on one binary, and the first bisect
/// step for a leak that appears in a heap-returning call chain. One cached env read. See
/// `Parser::answers_caller_buffer`.
#[must_use]
pub fn retbuf_claim_guard_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RETBUF_CLAIM_GUARD"))
}

/// @PLN157 § V (Route R): a return-position struct LITERAL builds into the caller's
/// `__retbuf` — **DEFAULT ON**.  Opt OUT with `LOFT_NO_VALUE_RETURN`.
///
/// A `fn f(…) -> S { … S { … } }` carries a hidden `__retbuf` argument like every heap
/// return does, and the literal ignored it: the tail minted a work-ref store of its own,
/// so the caller allocated a buffer nothing wrote and then freed the record it got back
/// instead — one store allocated and freed per call.  In a per-pixel loop that is the
/// dominant cost (`brush_sample` in the drawing pass: with [`retbuf_reuse_enabled`],
/// `lock` 25.6M → 17.9M ns/op, −30 %; alone it is a wash, since the buffer is still null).
///
/// The tail's work-ref is substituted BY the buffer variable, so the same `OpDatabase`
/// runs against the caller's slot.  That op is the reuse-or-allocate primitive — it
/// clears an existing store in place and allocates a fresh one from a null slot — so a
/// call site that supplied no buffer (a fn-ref dispatch, the host entry, a `parallel`
/// worker) keeps exactly today's behaviour, which is what makes the substitution safe
/// without a per-site proof.  The return TYPE is deliberately unchanged: an empty return
/// dep is what `return_adopts_fresh_store` reads, and that is the ABI leg whose paired
/// `OpFreeRefIfDistinct(__ref_N, v)` already answers *did the callee fill my buffer or
/// mint its own?* at run time — the case this makes common rather than rare.
///
/// One cached env read.  See `Parser::classify_reference_delivery`'s `BuildIntoBuffer`
/// cell, `doc/claude/plans/157-native-4x-drawing/DESIGN.md` § V.
#[must_use]
pub fn value_return_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_VALUE_RETURN"))
}

/// @PLN165 B2/B3 — a generic is a member of its name's overload set, beside concrete
/// definitions and other generics.  **DEFAULT ON.**  `LOFT_NO_GENERIC_MEMBER=1` restores the
/// `Function`-only admission (a generic beside a same-named definition is "Cannot redefine") —
/// the rollback, and the first bisect step for a call that reaches the wrong definition where
/// a generic shares the name.
pub fn generic_member_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_GENERIC_MEMBER"))
}

/// @PLN165 B4 — a free generic beside a same-named `self`/`both` METHOD is one overload set:
/// both join the name's bare dispatcher, so a call is decided by rank over arity and every
/// parameter rather than by the receiver's key alone.  **DEFAULT ON.**
/// `LOFT_NO_METHOD_IN_SET=1` leaves the pair apart, the method found by its receiver key — the
/// rollback, and the first bisect step for a call that reaches the wrong one of a method and a
/// generic of one name.
pub fn method_in_set_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_METHOD_IN_SET"))
}

/// @PLN165 D2 — a `struct` may declare type variables (`struct Box<T> { v: T }`), which makes
/// it a TEMPLATE: never laid out, instantiated per argument list.  **DEFAULT ON.**
/// `LOFT_NO_GENERIC_TYPES=1` refuses a struct header again — the rollback, and the first
/// bisect step for anything a generic struct changed.
pub fn generic_types_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_GENERIC_TYPES"))
}

/// @PLN165 C2 — a generic's header declares a LIST of type variables (`<K, V>`), each with its
/// own bounds.  **DEFAULT ON.**  `LOFT_NO_SEVERAL_VARS=1` refuses a header with more than one
/// again and keeps a variable's bounds on its function alone — the rollback, and the first
/// bisect step for a generic with several variables that binds or checks the wrong one.
pub fn several_vars_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SEVERAL_VARS"))
}

/// @PLN165 B3b — a call written inside a generic, whose argument is typed by the generic's own
/// variable, is lowered again in each instance with the instance's argument types, so it
/// reaches the member of its name's overload set the instance's concrete twin reaches.
/// **DEFAULT ON.**  `LOFT_NO_SET_RESELECT=1` refuses such a call again, as naming no member
/// of the set — the rollback, and the first bisect step for a set call inside a generic that
/// reaches the wrong definition.
pub fn set_reselect_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SET_RESELECT"))
}

/// @PLN165 B1 — a definition key and an overload's rank read a type's FULL identity: a
/// collection's element, an integer's width, a `τ?`'s nullability, a function type's
/// signature.  **DEFAULT ON.**  `LOFT_NO_ELEMENT_KEY=1` restores the spelling that erased them
/// (`vector` for every vector, `integer` for every width, `i32` for a function) — the rollback,
/// and the first bisect step for a call that reaches the wrong member of an overload set.
pub fn element_key_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ELEMENT_KEY"))
}

/// @PLN165 A5 (`D-Key`) — an instance of a generic is keyed `i_<LEN><bound types>_<template
/// key>`: its own key kind, naming its template and every bound type.  **DEFAULT ON.**
/// `LOFT_NO_INSTANCE_KEY=1` mints the method-shaped `t_<LEN><type>_<name>` key again — the
/// rollback, and the first bisect step for a generic call that reaches the wrong definition.
pub fn instance_key_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_INSTANCE_KEY"))
}

/// `LOFT_NO_LITERAL_EXIT_BUFFER=1` keeps a mid-body `return S { … }` building its record in
/// a store of its own (@PLN164 B2, `@FR-R-Place`'s callee clause: a callee that on some exit
/// answers a store other than the buffer it was handed cannot be placed) — the bisect step
/// for a wrong record out of a callee with more than one literal exit.
pub fn literal_exit_buffer_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LITERAL_EXIT_BUFFER"))
}

/// The two flag bits `OpCopyRecord` carries in its `tp` operand beside the type id, so
/// a type id is at most `0x3FFF` (16 383 types — `debug_assert`ed where the parser sets a
/// bit).  Every decoder masks with [`COPY_TP_MASK`]; a decoder that masks only one bit
/// indexes the type table with the other still set.
///
/// [`COPY_FREE_SOURCE`] (#120): free the SOURCE store after the copy — the source is a
/// callee's fresh temporary nobody else frees.
///
/// [`COPY_FRESH_DEST`] (@PLN157 § V-j): the DESTINATION was created by the `OpNewRecord`
/// just before — its handles are zero, so the `remove_claims` a copy performs on its
/// destination has nothing to release and is skipped.  Not an optimisation of the walk:
/// the walk allocated a child list per record and per owned field to find nothing, a
/// quarter of `fronds`' append cost (DESIGN.md § V-j).  Set only where the destination is
/// provably fresh — the vector-literal element arms of `new_record` — never on a
/// reassignment, whose old value is exactly what the clear releases.
pub const COPY_FREE_SOURCE: u16 = 0x8000;
pub const COPY_FRESH_DEST: u16 = 0x4000;
pub const COPY_TP_MASK: u16 = 0x3FFF;
/// `OpCopyRefOrNull` at an exchange site (`ReBind::exchange`, STORE_MODEL D43) whose answer is
/// never the callee's own (`use_analysis::never_mints`, @PLN239 P4 S6a): the local keeps its
/// store and the answer is copied into it, its source left alone.  Both flag bits, a pair no
/// other copy sets — an exchange's destination is never fresh.  Decoded only by
/// `State::copy_ref_or_null`.
pub const COPY_EXCHANGE_KEEPS_SOURCE: u16 = COPY_FREE_SOURCE | COPY_FRESH_DEST;

/// `@FR-B-Ref-Write`, `@FR-F-ParamRef` (@PLN219) — the `pos` bit that marks a SLOT CELL holding
/// the address of an out-of-line FIELD rather than a view of a record.  A `&S` parameter whose
/// `S` is held out of line ([`crate::data::Data::held_out_of_line`]) points at a cell, and the
/// cell holds either what a variable holds (a view) or, for a field argument or after a
/// re-point `slot = &slot.f`, the field's address with this bit set.  A read through the
/// parameter answers the child the field holds; a whole write is the field write.  A field
/// position never reaches bit 30, and a null keeps its own `REPORTED_BIT` (bit 31).
pub const SLOT_FIELD_BIT: u32 = 0x4000_0000;

/// `@FR-R-HostStore` (@PLN219) — the `pos` bit of a return buffer that names a STORE and no
/// record (`rec == 0`): `OpDatabase` on it claims the callee's result as a record of that store,
/// where the caller's field adopts it by its number, instead of making a store of its own.
pub const STORE_BUF_BIT: u32 = 0x2000_0000;

/// `OpStoreBuf` — the buffer naming `host`'s store; null for a null host.
#[inline]
#[must_use]
pub fn store_buf(host: &DbRef) -> DbRef {
    if host.store_nr == u16::MAX {
        return DbRef::NULL;
    }
    DbRef {
        store_nr: host.store_nr,
        rec: 0,
        pos: STORE_BUF_BIT,
    }
}

/// Is `r` a buffer naming a store and no record ([`STORE_BUF_BIT`])?
#[inline]
#[must_use]
pub fn is_store_buf(r: &DbRef) -> bool {
    r.store_nr != u16::MAX && r.rec == 0 && r.pos & STORE_BUF_BIT != 0
}

/// Does the cell content `r` name an out-of-line field ([`SLOT_FIELD_BIT`])?
/// `@FR-B-RefType-Return`, `@FR-B-OutOfLine` — includes absent-host field tags (`store_nr ==
/// u16::MAX`), so a `-> &T?` slot return distinguishes an absent field / `null` exit from a
/// depth-0 caller variable holding `null`.
#[inline]
#[must_use]
pub fn slot_is_field(r: &DbRef) -> bool {
    r.pos & SLOT_FIELD_BIT != 0
}

/// The field address a tagged cell content names.
#[inline]
#[must_use]
pub fn slot_field(r: &DbRef) -> DbRef {
    DbRef {
        store_nr: r.store_nr,
        rec: r.rec,
        pos: r.pos & !SLOT_FIELD_BIT,
    }
}

/// `OpSlotTag` — the cell content naming the out-of-line field at `field`.  An absent field (a
/// null host or explicit `null` exit in a `-> &T?` slot return, `@FR-B-RefType-Return`) carries
/// [`SLOT_FIELD_BIT`] with `store_nr = u16::MAX, rec = u32::MAX`: `slot_read` still answers null
/// and `set_child_rec` drops writes (freeing any owned RHS store), while `OpEqRef(r, OpSlotTag(r))`
/// distinguishes it from `DbRef::NULL` (`rec == 0`).
#[inline]
#[must_use]
pub fn slot_tag(field: &DbRef) -> DbRef {
    if field.store_nr == u16::MAX || field.rec == 0 {
        return DbRef {
            store_nr: u16::MAX,
            rec: u32::MAX,
            pos: REPORTED_BIT | SLOT_FIELD_BIT,
        };
    }
    DbRef {
        store_nr: field.store_nr,
        rec: field.rec,
        pos: field.pos | SLOT_FIELD_BIT,
    }
}

/// `@FR-R-Reuse`'s reset clause — set on the type of a POOL's release (`OpClear(b, tp |
/// POOL_RESET)`, `scopes::reuse_record_buffers`): the buffer's store holds nothing but the
/// previous result's tree, so the release resets the store to a fresh root
/// ([`crate::database::Stores::reset_pool_root`]) instead of walking the tree to free it block
/// by block.  Every pass that reads the `OpClear` reads a release either way; only the
/// runtime acts on the bit.  [`POOL_TP_MASK`] strips it.
pub const POOL_RESET: u16 = 0x8000;
pub const POOL_TP_MASK: u16 = 0x7FFF;

/// `LOFT_NO_POOL_RESET=1` — a pool's release walks its tree again (`@FR-R-Reuse`'s reset
/// clause off): the first bisect step for a value lost or a store reading stale after a
/// reused call buffer's release.
pub fn pool_reset_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_POOL_RESET"))
}

/// @PLN157 § V (Route R, caller half): a call's hidden RECORD buffer is allocated once —
/// **DEFAULT ON**.  Opt OUT with `LOFT_NO_RETBUF_REUSE`.
///
/// `__ref_N` is declared null and never allocated, so even after [`value_return_enabled`]
/// points the literal at it the callee's `OpDatabase` still mints a store from a null slot
/// on EVERY call.  Allocating it once at its null-init — what the VECTOR twin
/// (`gen_set_first_vector_null`) has always done — turns that per-call mint into a record
/// the callee writes in place: `lock` 25.6M → 17.9M ns/op (−30 %), hashes exact.
///
/// The buffer's store then outlives the call, so it may only be allocated where the
/// RESULT's free is guarded against it — `scopes`'s `witness_buffer`, whose
/// `OpFreeRefIfDistinct(v, __ref_N)` declines exactly when the two alias.  A site with a
/// plain free (`keep += [mk(i)]`, whose result lands in a `__lift_N` temp) releases the
/// buffer's store and the next turn of the loop writes a freed one, so those buffers are
/// left null and keep today's mint-per-call.  This switch is the A/B on one binary and the
/// first bisect step for a wrong value out of a struct-returning call in a loop.
#[must_use]
pub fn retbuf_reuse_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RETBUF_REUSE"))
}

/// `LOFT_NO_LAZY_BUFFER=1` — mint every hidden return buffer at function entry again.
///
/// **Default ON** (`@FR-O-LazyBuffer`, @PLN164 A0): a buffer's store is minted in front of
/// the first statement that hands it to a callee on the path that runs, behind a null test,
/// so a path that never makes the call never mints it — a scanner tried on every line and
/// matching one paid two store mints and frees on each of the others.  Both backends read
/// the same IR.  This switch is the A/B on one binary and the first bisect step for a leak,
/// a double free or a wrong value at a call that takes a hidden buffer.
#[must_use]
pub fn lazy_buffer_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LAZY_BUFFER"))
}

/// `LOFT_NO_RETBUF_WITNESS_GATE=1` — the POSITIVE CONTROL for
/// [`retbuf_reuse_enabled`]'s gate. **OPT-IN, DEFAULT OFF; never set in production.**
///
/// Allocates the buffer at EVERY call site instead of only the witness-guarded ones, which
/// is the unsound half the gate exists to refuse: a result freed with a plain `OpFreeRef`
/// releases the buffer's store, and the next call clears one that is back in the pool.
/// Without it the § V guard passes on a build with no gate at all and proves nothing.
#[must_use]
pub fn retbuf_witness_gate_disabled() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_RETBUF_WITNESS_GATE"))
}

/// @PLN157 § V-c: a callee whose only store writes are scalars into its own retbuf, and a
/// RECORD variable's free, do not decline a vector-header hoist — **DEFAULT ON**.  Opt OUT
/// with `LOFT_NO_RETBUF_HOIST` (read at GENERATION time: the before-half of the A/B on one
/// binary — `lock` 18.6M → 15.7M ns/op — and the first bisect step for a native-only wrong
/// answer in a loop that calls a struct-returning fn).  See
/// `opt::writes::retbuf_only_writer` and `opt::writes::frees_a_record` for the arguments;
/// `LOFT_HOIST_VERIFY=1` is the falsifier for both.
#[must_use]
pub fn retbuf_hoist_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RETBUF_HOIST"))
}

/// `(R-InPlace)`'s exit clause — the releases a `return` runs on its way out do not decline
/// a loop's hoist — **DEFAULT ON** (`writes::exit_tail_frees`).  Opt OUT with
/// `LOFT_NO_EXIT_RELEASE` (read at generation time, both compiled backends): such a release
/// blocks every holder of the loop again, the first bisect step for a wrong value out of a
/// loop that returns from inside; `LOFT_HOIST_VERIFY=1` / `LOFT_VERIFY` are the falsifiers.
#[must_use]
pub fn exit_release_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_EXIT_RELEASE"))
}

/// A counted loop's variable shares its range index's slot on the interpreter, so the copy
/// from the index at the top of every round is not emitted — **DEFAULT ON**
/// (`slot_alias::range_slot_aliases`).  Opt OUT with `LOFT_NO_LOOP_VAR_ALIAS` (read at slot
/// assignment): every loop variable gets its own slot and its copy again, the before-half of
/// the A/B and the first bisect step for a wrong loop variable on the interpreter.
#[must_use]
pub fn loop_var_alias_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LOOP_VAR_ALIAS"))
}

/// A loop whose first statement carries its exit test — a counted range's iterator, or the
/// `if !c { break }` of a `while` — tests at the BOTTOM on the interpreter: entered by one jump
/// to the test, the test jumps back to the body while the loop goes on, so a round takes one
/// jump where a test at the top and a jump back took two — **DEFAULT ON**.  Opt OUT with
/// `LOFT_NO_LOOP_ROTATE` (read at bytecode generation): the before-half of the A/B and the
/// first bisect step for a loop that runs a round too many or too few on the interpreter.
#[must_use]
pub fn loop_rotate_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LOOP_ROTATE"))
}

/// A struct rebind from a fresh call result exchanges stores WITHOUT resetting the
/// destination first on `--native` (`@FR-H-SwapRebind`, the C's `loft_swap_rebind`):
/// the old value leaves with the released store — **DEFAULT ON**.  Opt OUT with
/// `LOFT_NO_SWAP_REBIND` (read at run time): every such rebind resets the destination and
/// copies or exchanges as before, the before-half of the A/B and the first bisect step for a
/// wrong record after such a rebind on `--native`.
#[must_use]
pub fn swap_rebind_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SWAP_REBIND"))
}

/// A call of an effect-free function made twice in one body on arguments nothing writes in
/// between is computed once, on both backends (`@FR-R-PureReuse`, `pure_reuse`) — **DEFAULT
/// ON**.  Opt OUT with `LOFT_NO_PURE_REUSE` (read at the scope pass): every call is made, the
/// before-half of the A/B and the first bisect step for a wrong value read from such a call.
#[must_use]
pub fn pure_reuse_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PURE_REUSE"))
}

/// `o.s += t` writes only `t`, behind the text the field holds (`@FR-H-TextAppend`,
/// `scopes::text_append`) — **DEFAULT ON**.  Opt OUT with `LOFT_NO_TEXT_APPEND` (read at the
/// scope pass): the whole text is read, appended to and written back, the before-half of the
/// A/B and the first bisect step for a wrong text after such an append.
#[must_use]
pub fn text_append_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_TEXT_APPEND"))
}

/// `LOFT_NO_BOUND_APPEND=1` — `k = f(…); …; dst += k` keeps the bind and the copy
/// (`@FR-R-BoundAppend` off): the first bisect step for a wrong length or content of a vector
/// built by appending call results bound first.
#[must_use]
pub fn bound_append_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BOUND_APPEND"))
}

/// `LOFT_NO_TEXT_LEN=1` — `@FR-R-TextLen` off: a loop counts a text's length at every use.
#[must_use]
pub fn text_len_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_TEXT_LEN"))
}

/// `LOFT_TRACE_TEXT_LEN=1` — name each text whose length `text_len` counts once per write.
#[must_use]
pub fn trace_text_len() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_TEXT_LEN"))
}

/// `LOFT_TRACE_BOUND_APPEND=1` — name each append `bound_append` moves to its call.
#[must_use]
pub fn trace_bound_append() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_BOUND_APPEND"))
}

/// `LOFT_TRACE_PURE_REUSE=1` — name each call `pure_reuse` computes once.
#[must_use]
pub fn trace_pure_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_PURE_REUSE"))
}

/// A counted range whose start is not a literal steps ONE counter on the interpreter: the
/// index is seeded from the start and the rotated loop enters past its step, so the copy
/// from the second counter is not emitted — **DEFAULT ON** (`@FR-R-StartStep`).  Opt OUT
/// with `LOFT_NO_START_STEP` (read at bytecode generation): the before-half of the A/B and
/// the first bisect step for a wrong value out of such a loop on the interpreter.
#[must_use]
pub fn start_step_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_START_STEP"))
}

/// `LOFT_TRACE_START_STEP=1` — name each counted loop with a computed start that steps one
/// counter on the interpreter, and each one declined.
#[must_use]
pub fn trace_start_step() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_START_STEP"))
}

/// `LOFT_TRACE_LOOP_VAR_ALIAS=1` — name each counted loop whose variable shares its range
/// index's slot, and each one declined with the reason.
#[must_use]
pub fn trace_loop_var_alias() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_LOOP_VAR_ALIAS"))
}

/// The interpreter emits no `OpPreAllocVector` that only repeats the append after it —
/// **DEFAULT ON**.  The op claims a record for an ABSENT vector, `max(count, 11)` elements wide,
/// and does nothing to a vector that has one; `vector_append` claims the same 11 elements on
/// an absent vector.  So for a literal of at most 11 elements the op is the append's own first
/// claim run early, and in a loop it ran once per iteration for nothing.  The IR keeps it:
/// `--native`'s append-group recognisers read the group's head and stride from it.  Opt OUT
/// with `LOFT_NO_PREALLOC_ELIDE` (read at bytecode generation): the before-half of the A/B
/// and the first bisect step for a wrong first claim on the interpreter.
#[must_use]
pub fn prealloc_elide_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PREALLOC_ELIDE"))
}

/// @PLN157 § V-m: `v += [x]` on a plain vector of a scalar kind is ONE fused
/// `OpAppend<Kind>` — **DEFAULT ON**.  Opt OUT with `LOFT_NO_FUSED_APPEND` (read at PARSE
/// time: the before-half of the A/B on one binary — the four-op form, five runtime calls
/// per element — and the first bisect step for a wrong element or length out of a scalar
/// append on either backend).  `Parser::new_record` fuses the shape; the ops live beside
/// `OpAppendVector` in `default/01_code.loft`.
#[must_use]
pub fn fused_append_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FUSED_APPEND"))
}

/// @PLN157 § V-l: a loop that calls an IN-PLACE-ONLY writer keeps its hoisted vector
/// headers — **DEFAULT ON**.  Opt OUT with `LOFT_NO_INPLACE_CALLEE_HOIST` (read at
/// GENERATION time: the before-half of the A/B on one binary, and the first bisect step
/// for a native-only wrong element in a loop that calls a setter).  A callee whose store
/// writes are all `IN_PLACE_SET_OPS` moves no record and changes no length, so no header
/// the caller derived can go stale across the call (`opt::writes::in_place_only_writer`
/// carries the argument; `LOFT_HOIST_VERIFY=1` is the falsifier).
#[must_use]
pub fn inplace_callee_hoist_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_INPLACE_CALLEE_HOIST"))
}

/// @PLN157 § V-ae: `for i in lo..hi { v[base + i] = c }` over a held header, `base` and `c`
/// invariant, is ONE range test and a slice fill, the per-element loop kept as the
/// fallback — **DEFAULT ON**.  Opt OUT with `LOFT_NO_FILL_HOIST` (read at GENERATION
/// time): the before-half of the A/B on one binary, and the first bisect step for a wrong
/// element or a missed write out of a filling loop.  `LOFT_HOIST_VERIFY=1` is the falsifier.
/// @PLN157 § V-af: a value BRANCH of buffer-delivering calls (`v = if c { mk(i) } else {
/// mk2(i) }`) witnesses every arm's hidden buffer, so the buffers are allocated once and the
/// local's per-iteration free declines against each — **DEFAULT ON**, both backends (an IR
/// fact).  Opt OUT with `LOFT_NO_JOIN_BUFFER_WITNESS` (read at PARSE time): the
/// before-half of the A/B on one binary — a store minted and freed per iteration — and the
/// first bisect step for a leak, a double free or a stale record out of a loop that binds
/// a record from a branch of calls.  `LOFT_STRICT_STORES=1` and `LOFT_POISON=1` are the
/// falsifiers.
pub fn join_buffer_witness_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_JOIN_BUFFER_WITNESS"))
}

/// @PLN164 B1 (`@FR-O-Move`): a plain local first-bound from a call whose return names only
/// the callee's OWN hidden return buffer (`fn mk() -> P { o = P { … }; …; o }`) ADOPTS the
/// store the callee minted instead of minting a second one and deep-copying it — **DEFAULT
/// ON**, both backends (an IR fact: the local is paired with the call's buffer exactly as a
/// literal-returning callee's result already is).  Opt OUT with `LOFT_NO_ADOPT_FIRST_BIND`
/// (read at PARSE time): the before-half of the A/B on one binary — two stores and a deep
/// copy per such bind — and the first bisect step for a leak, a double free or a wrong
/// field out of a local bound from a build-into-a-local callee.  `LOFT_STRICT_STORES=1`,
/// `LOFT_POISON=1` and `LOFT_NATIVE_LEAK_CHECK=1` are the falsifiers.
pub fn adopt_first_bind_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ADOPT_FIRST_BIND"))
}

/// `@FR-O-Move` — a local bound from a call through a function value takes over the record the
/// callee minted, as it does from the direct call ([`adopt_first_bind_enabled`]).  Opt OUT with
/// `LOFT_NO_FN_VALUE_ADOPTS=1`: the bind copies the answer and releases it, and a reference the
/// answer holds into itself then names a released record.
pub fn fn_value_adopts() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FN_VALUE_ADOPTS"))
}

/// `@FR-H-RefHome` — an assignment keeps the record a variable had only where the callee builds
/// its answer in the buffer it is offered, and an answer copied into a field or an element ends
/// at its own statement.  `LOFT_NO_ANSWER_HOME=1` takes every call for the first and the holder
/// for the second: no refusal, and the reference names a released record.
pub fn answer_home() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ANSWER_HOME"))
}

/// `@FR-H-RefHome` — a copy does not release the answer it was made from where a stored reference
/// names a record in it (`o.b = lit(1)`).  `LOFT_NO_KEPT_ANSWER=1` lets it: the reference in the
/// copy names a released record.
pub fn kept_answer() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_KEPT_ANSWER"))
}

/// `@FR-O-Detach` on a moved call (`variants`): a rebind whose call moves the local in
/// (`t = f@mv(t)`) and copies the answer (the copy arm, `LOFT_NO_ADOPT_FIRST_BIND=1` or a
/// callee that does not mint) resets the local after the call and copies into a fresh store,
/// whose source-free releases a moved store answered back — **DEFAULT ON**, bytecode (the C
/// writer makes its store after the call already).  `LOFT_NO_MOVED_FRESH=1` resets before the
/// call: the callee is handed null, and the store the local held leaks.  Read at codegen time;
/// the falsifier of the store records' `reset-read` finding.
pub fn moved_fresh_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_MOVED_FRESH"))
}

/// `LOFT_NO_LATE_OWNER_RESCAN=1` — an early `return` scanned before the bind that strips a
/// local's view deps skips that local again, which the frame's exit frees: the store leaks on
/// the early path (`Scopes::late_owners`, `scopes::phase::run_scan_phase`).
#[must_use]
pub fn late_owner_rescan_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_LATE_OWNER_RESCAN"))
}

/// `@FR-H-FreeTwice` — a bind the scan writes out per arm is scanned again with the late owners
/// found in the written-out form alone.  **DEFAULT ON**, the scope pass, so every backend.
/// `LOFT_NO_LATE_OWNER_REFRESH=1` carries those the value form gave: a view of another
/// local's element is freed at every exit beside that local.
pub fn late_owner_refresh() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LATE_OWNER_REFRESH"))
}

/// `@FR-H-FreeTwice` — a local bound from a branch whose arm reads a projection out of a
/// lifted call result (`d = if c { mk().x } else { fresh() }`) names, on that path, the store
/// the lift releases; its own free and a rebind's displaced free decline there
/// (`Scopes::lift_viewers`).  **DEFAULT ON**, the scope pass, so every backend.
/// `LOFT_NO_LIFT_VIEW_GUARD=1` frees the local unguarded again: the first bisect step for a
/// store freed twice by a `__lift_N` and the local beside it.
pub fn lift_view_guard() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LIFT_VIEW_GUARD"))
}

/// `@FR-B-Copy`: a `??` chain the AUTHOR parenthesised — `(x ?? y) ?? d`, whose
/// subject the parser must hoist into a `__ncc_N` temp — is right-associated in the scopes pass,
/// so every operand is an arm again and the destination copies rather than viewing the temp.
/// **DEFAULT ON**, both backends.  `LOFT_NO_COALESCE_REASSOC=1` keeps loft#1591's gate (only a
/// chain that names its destination): the first bisect step for a wrong value, a leak or a double
/// release out of a parenthesised chain.  The FLAT spelling never reaches this pass — `??` is
/// right-associative in the parser (`coalesce_left_assoc`).
pub fn no_coalesce_reassoc() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_COALESCE_REASSOC"))
}

/// `@FR-B-Copy`, `@FR-H-Move`: a `??` chain BLOCK is a sinkable ARM — written out,
/// the arm binds the join as a statement of its own would — **DEFAULT ON**, both backends, read
/// in the scopes pass.  Only where every arm of that chain is OWNED (`ncc_arms_are_all_owned`):
/// an arm that VIEWS a place the program can still reach must be copied into the destination,
/// and a written-out `Set` binds what it is given.  `LOFT_NO_CHAIN_ARM_SINK=1` declines the whole
/// branch again, as before: the first bisect step for a double release, a leak or an aliased
/// record out of a branch with a `??` chain in one of its arms.
pub fn no_chain_arm_sink() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_CHAIN_ARM_SINK"))
}

/// `@FR-F-Ret`: a returned branch written out arm by arm takes an arm that is a struct literal's
/// construction or a `??` chain as a unit — **DEFAULT ON**, both backends, read in the scopes
/// pass at the return site.  `LOFT_NO_RETURN_UNIT_ARMS=1` declines the whole branch again where
/// one arm is either: the first bisect step for a double release out of a returned branch whose
/// other arm hands back a store of the frame.
pub fn no_return_unit_arms() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_RETURN_UNIT_ARMS"))
}

/// `@FR-G-Assoc`, `@FR-B-Copy`: `??` is RIGHT-associative, so every operand of a
/// chain is an ARM whose bind copies — **DEFAULT ON**, both backends, read at PARSE time.
/// `LOFT_COALESCE_LEFT_ASSOC=1` parses `x ?? y ?? d` as `(x ?? y) ?? d` again, whose subject is
/// hoisted into a `__ncc_N` temp that VIEWS the operand it chose: the first bisect step for a
/// wrong value, a leak or a double release out of a `??` chain of three or more operands.
pub fn coalesce_left_assoc() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_COALESCE_LEFT_ASSOC"))
}

/// `@FR-M-Once`: a guarded `match` arm folds its guard into its own condition, so the rest of
/// the match is lowered once (`parser::match_arms::guarded_arm`).  `LOFT_NO_GUARD_ARM=1` places
/// the rest twice instead — once in the guard's else-branch, once in the pattern test's — the
/// lowering that grows the match exponentially in its guards; values are the same either way,
/// so it is the first bisect step for a guarded arm that answers differently.
pub fn guard_arm_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_GUARD_ARM"))
}

/// `@FR-H-Drop`'s scope-end clause with `@FR-B-Scope`, **DEFAULT ON**, both
/// backends: a heap local every mention of which lies in ONE arm of an `if` is declared in that
/// arm and released at its end, rather than pre-initialised at the `if`'s scope and released at
/// that scope's end.  `(B-Scope)` makes the arm the local's scope (a read after it is refused),
/// so the arm's end is where its owner dies.  `LOFT_NO_ARM_SCOPE=1` keeps the pre-init and the
/// late release: the first bisect step for a wrong release order, a leak or a double release out
/// of a local bound inside an `if` arm.
pub fn arm_scope_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ARM_SCOPE"))
}

/// `@FR-H-Drop`'s scope-end clause, **DEFAULT ON**, both backends: a local confined to one arm of
/// an `if` is that arm's own though the arm may also `return` it — the `return` moves it out on
/// its own path, and every other path releases it at the arm's end.
/// `LOFT_NO_RETURNED_ARM_LOCAL=1` releases it at the end of the scope around the `if` (loft#2979).
pub fn returned_arm_local() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RETURNED_ARM_LOCAL"))
}

/// `@FR-H-Drop`'s scope-end clause with `@FR-O-Buffer`, **DEFAULT ON**, both backends: a local of
/// an inner block that can end without returning it is not renamed onto the return buffer when its
/// type runs a hook.  `LOFT_NO_BLOCK_LOCAL_UNRENAME=1` keeps the rename: its hook runs at the
/// function's end (loft#2979).
pub fn block_local_unrename() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BLOCK_LOCAL_UNRENAME"))
}

/// `@FR-B-Ref-Write` with `@FR-H-Drop`'s reassignment clause, **DEFAULT ON**, both backends: a
/// whole value written through a `&` variable releases the one it displaces, and the new value's
/// lease moves with it.  `LOFT_NO_LINK_DISPLACE=1` lets the old value go with no hook, and the new
/// one runs its hook in the callee too (loft#3004).
#[must_use]
pub fn link_displace() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LINK_DISPLACE"))
}

/// `@FR-B-Scope` with `@FR-H-Drop`'s reassignment clause, **DEFAULT ON**, both backends: a
/// statement binding a name whose earlier binding has ended displaces nothing, so the name is
/// split before the scope pass asks what the bind displaces.  `LOFT_NO_SPLIT_BEFORE_REBIND=1`
/// asks the ended binding: a second loop's local loses its hooks and frees a store twice
/// (loft#2977).
pub fn split_before_rebind() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SPLIT_BEFORE_REBIND"))
}

/// `@FR-H-Drop`, **DEFAULT ON**, both backends: a `return` that copies its answer into the buffer a
/// local is still in releases that local's elements first.  `LOFT_NO_DELIVERY_RELEASE=1` empties
/// the buffer over them: their hooks never run (loft#2978).
pub fn delivery_release() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_DELIVERY_RELEASE"))
}

/// `@FR-F-Ret`, `@FR-H-DropOnce`, **DEFAULT ON**, both backends: an early `return` that builds its
/// vector builds it before the return buffer is emptied.  `LOFT_NO_BUILT_RETURN_FIRST=1` empties
/// the buffer first: a literal reading a local that is the buffer reads nothing, and its elements'
/// hooks run twice (loft#2978).
pub fn built_return_first() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BUILT_RETURN_FIRST"))
}

/// `@FR-O-Buffer`, **off by default**, both backends: a rebind of a vector local empties the call
/// buffers it leaves and keeps their stores.  `LOFT_REBIND_FREES_BUFFERS=1` frees them to the null
/// sentinel instead, and a callee that fills its buffer in place answers an empty vector on the
/// next pass of a loop.
pub fn rebind_frees_buffers() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_REBIND_FREES_BUFFERS"))
}

/// `@FR-H-Drop`, `@FR-O-Owner`, **DEFAULT ON**, both backends: a droppable vector in a tuple has a
/// local of its own, released as any other local is.  `LOFT_NO_TUPLE_BINDS=1` leaves the member
/// to the producer it was made in, and its hooks run late, twice or never (loft#2992).
pub fn tuple_binds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_TUPLE_BINDS"))
}

/// `@FR-H-Drop`, **DEFAULT ON**, both backends: a store a declared local holds is released in that
/// local's turn, also where a literal in an arm of its rebind is built in a temporary.
/// `LOFT_NO_NAMED_TURN=1` gives the store the temporary's turn, ahead of locals declared later.
pub fn no_named_turn() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_NAMED_TURN"))
}

/// `@FR-H-Move`, **DEFAULT ON**, both backends: a rebind of a vector local whose elements moved
/// to another owner (`u = q; q = f(2)`) empties the call buffer they were copied out of and runs
/// no hook for them.  `LOFT_NO_MOVED_BUFFER=1` releases them as the local's own, and each hook
/// runs twice.
pub fn no_moved_buffer() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_MOVED_BUFFER"))
}

/// `@FR-O-Owner`, `@FR-H-DropOnce`, **DEFAULT ON**, both backends: a vector of droppables bound to
/// a branch of fresh values is bound in the arms, each naming the producer it filled, and what a
/// call through a function value answers has an owner of its own.  `LOFT_NO_BINDS_IN_ARMS=1` binds
/// the branch as one value, and the hooks run once per producer or never (loft#2982); a function
/// value's droppables run none, and an operand's store stays to the end (loft#2984).  An append of
/// a branch, `k += r ?? []`, is one append there, and `r` keeps the hooks `k` took (loft#3097).
pub fn binds_in_arms() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BINDS_IN_ARMS"))
}

/// `@FR-H-Drop`'s reassignment clause, **DEFAULT ON**, both backends: a vector literal that reads
/// the vector it replaces releases the old elements at the statement's end, from the snapshot it
/// took of them (loft#2993).  `LOFT_NO_SNAPSHOT_RELEASE=1` runs their hooks at the scope's end.
pub fn snapshot_release() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SNAPSHOT_RELEASE"))
}

/// `@FR-B-Ref-Write`, **DEFAULT ON**, both backends: a choice written through a `&` variable is
/// copied into the place it names, by its arms where the place may be empty (loft#3013).
/// `LOFT_NO_LINK_CHOICE_INTO=1` makes the arm's record the place's own: its store is freed twice.
pub fn link_choice_into() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LINK_CHOICE_INTO"))
}

/// `@FR-H-Copy`, **DEFAULT ON**, both backends: only the arm of a choice whose value lies inside
/// the place it is written to is copied out first (loft#3014).  `LOFT_NO_ARM_STAGE=1` copies the
/// whole choice out where any part of it reads the place, its condition too.
pub fn arm_stage() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ARM_STAGE"))
}

/// `@FR-H-Drop`'s scope-end clause, **DEFAULT ON**, both backends: where the paths that reach a
/// vector's scope end bound it through different backings, each backing released there is emptied by its
/// own name (loft#2982).  `LOFT_NO_EMPTIED_BY_NAME=1` empties the one the local names: the elements of
/// another path's literal run no hook.
pub fn emptied_by_name() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_EMPTIED_BY_NAME"))
}

/// `@FR-L-CapOwn`, **DEFAULT ON**, both backends: in a loop, a captured local of an inner block is
/// declared where the local that holds the closure is, so both end with the pass (loft#3137).
/// `LOFT_NO_CAPTURE_SPAN=1` leaves it in its block: the closure reads a released store, and a drop
/// hook runs ahead of its last reader.
pub fn capture_span() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPTURE_SPAN"))
}

/// `(L-CapOwn)` — which local a closure record's slot holds is what its build took,
/// never the first local of that name.  `LOFT_NO_CAPTURE_BY_BUILD=1` asks the name: two blocks that
/// each declare it then share one answer, and the second one's value is released twice or never.
pub fn capture_by_build() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPTURE_BY_BUILD"))
}

/// `@FR-O-Owner`, `@FR-L-CapOwn`, **DEFAULT ON**, both backends: what a droppable vector is bound to
/// ahead of the closure that captures it is a local of its own, moved in where the closure is built,
/// so one producer stands behind the store the closure takes (loft#2983).
/// `LOFT_NO_CAPTURE_BINDS=1` binds the captured local itself: a displaced value's hooks never run,
/// and a branch's run once per arm.
pub fn capture_binds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPTURE_BINDS"))
}

/// `@FR-H-Drop`'s scope-end clause for a vector a CALL delivered, **DEFAULT ON**, both backends:
/// the release at the local's scope end names the call buffer its latest bind filled.
/// `LOFT_NO_CALL_BIND_BACKING=1` reads the one the local's type names, which for a name bound in
/// two scopes is the other binding's (loft#2977).
pub fn call_bind_backing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CALL_BIND_BACKING"))
}

/// `@FR-H-Drop`'s scope-end clause, **DEFAULT ON**, both backends: a local is
/// declared in an `if` arm ([`arm_scope_enabled`]) only when that arm opens a scope of its own
/// — a block, or an `else if` whose own `if` gives it one.  `LOFT_NO_ARM_SCOPE_NEEDS_A_SCOPE=1`
/// confines it to a scopeless arm as before: an `else if` whose arms both bind the local pre-inits
/// it inside the `else`, at the function's scope, and the exit frees the unwritten slot when an
/// earlier arm ran (the interpreter refuses the stack store; a stale ref there is freed).
#[must_use]
pub fn arm_scope_needs_a_scope() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ARM_SCOPE_NEEDS_A_SCOPE"))
}

/// `@FR-H-Free`, **DEFAULT ON**, both backends: a value block's hoisted
/// temp (a `!` discharge's `_ncr_N`) whose null-init stands where only some paths through its
/// scope run — the right side of `&&` / `||`, an `if` arm that opens no block — also gets that
/// init at the head of its scope's block.  `LOFT_NO_COND_HOIST_ENTRY_INIT=1` keeps the in-place
/// init alone: `c && f()!.v == 1` with `c` false reaches the temp's release at the scope's end
/// with its slot unwritten and frees the frame's leftover (a re-free of another call's store).
#[must_use]
pub fn cond_hoist_entry_init() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_COND_HOIST_ENTRY_INIT"))
}

/// `@FR-O-Buffer` in the C writer's joined rebind: a promoted return buffer — an
/// argument — frees the store it displaces only with its entry witness and never the store the
/// caller handed, as the bytecode writer's `re_bind` and the C writer's `displacing_rebind` do —
/// **DEFAULT ON**, `--native`.  Opt OUT with `LOFT_NO_C_JOIN_ENTRY_GUARD`: the joined rebind
/// frees it bare again and a buffer rebound from a call that may answer its argument releases
/// the caller's store, which the caller frees a second time (`LOFT_STRICT_STORES=1`).
pub fn c_join_entry_guard() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_C_JOIN_ENTRY_GUARD"))
}

/// `@FR-O-Buffer` at an exit that answers the promoted local: a local the
/// returned ARGUMENT — the local renamed onto the caller's return buffer — names in its deps
/// is released by store identity, `OpFreeRefIfDistinct(local, buffer)`, where the deps alone
/// withheld its free — **DEFAULT ON**, both backends (scope pass).  Opt OUT with
/// `LOFT_NO_PROMOTED_RETURN_IDENTITY_FREE`: such a local is never released at that exit again,
/// and a copy the exit made of it leaks — the first bisect step for a double free at an exit
/// of a function that renames its return buffer onto a local.
pub fn promoted_return_identity_free() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PROMOTED_RETURN_IDENTITY_FREE"))
}

/// `@FR-R-LoopRecord`'s return paths: a `return` inside the loop nest of a kept
/// loop record frees the record first unless its own block already does — **DEFAULT ON**,
/// both backends (an IR rewrite in `opt::loop_record`).  Opt OUT with
/// `LOFT_NO_LOOP_RECORD_RETURN_FREE`: a `return` the source wrote ahead of the record's
/// declaration leaves the store an earlier pass kept live again — the first bisect step for a
/// double free at such a `return`, and the switch the suite cell's `@catches:` names.
/// `LOFT_NATIVE_LEAK_CHECK=1` and `LOFT_OWN_ORACLE=check-records` are the falsifiers.
pub fn loop_record_return_free_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LOOP_RECORD_RETURN_FREE"))
}

/// @PLN164 B1b (`@FR-O-Buffer`, `@FR-R-Reuse`): the buffer of a call whose result a local
/// adopts at its first bind is POOLED — minted once per activation and handed to every call,
/// so a callee that promotes a local onto its buffer fills the caller's store instead of
/// minting one per call — **DEFAULT ON**, both backends (an IR fact).  Opt OUT with
/// `LOFT_NO_ADOPT_BUFFER_REUSE` (read at PARSE time): such a buffer stays null and the
/// callee mints per call again — the before-half of the A/B on one binary and the first
/// bisect step for a use-after-free or a wrong field out of a callee that rebinds a local
/// it promoted onto its buffer.  `LOFT_STRICT_STORES=1`, `LOFT_POISON=1` and
/// `LOFT_NATIVE_LEAK_CHECK=1` are the falsifiers.
pub fn adopt_buffer_reuse_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ADOPT_BUFFER_REUSE"))
}

/// @PLN164 B2 (`@FR-R-Place`, `@FR-R-MoveLast`): a call result whose ONE owning destination
/// on every path that keeps it is a record-literal field inside an element appended to a
/// PARAMETER's collection gets its return buffer CLAIMED IN that parameter's store, and the
/// field takes it by RELOCATION at its last use — **DEFAULT ON**, both backends (an IR
/// rewrite in `place_result`, decided after the scope pass).  Opt OUT with
/// `LOFT_NO_PLACE_RESULT` (read at PARSE time): the before-half of the A/B on one binary —
/// a store minted per call and a deep copy into the field — and the first bisect step for a
/// wrong field, a leak or a double free out of a record built by a call and stored in an
/// appended element.  `LOFT_STRICT_STORES=1`, `LOFT_POISON=1`, `LOFT_HOIST_VERIFY=1` and
/// `LOFT_NATIVE_LEAK_CHECK=1` are the falsifiers; `LOFT_TRACE_PLACE=1` names each admission
/// and each decline.
pub fn place_result_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PLACE_RESULT"))
}

/// `LOFT_NO_REBIND_PLACE=1` (read at PARSE time and in the scope pass): `x = f(x, …)` keeps
/// minting the callee's exit record in a store of its own and copying it over `x` — the
/// before-half of the A/B on one binary (`@FR-R-Rebind`: the callee is handed x's OWN
/// record as its return buffer, its exit literal writes the fields in place and a field
/// that views the same field costs nothing), and the first bisect step for a wrong field,
/// a leak or a double free out of a local rebound from a call that takes it.  With it set,
/// a body whose last statement is an explicit `return` keeps every `return S { … }` in a
/// store of its own too.  `LOFT_STRICT_STORES=1`, `LOFT_POISON=1` and
/// `LOFT_NATIVE_LEAK_CHECK=1` are the falsifiers; `LOFT_TRACE_REBIND=1` names each admission
/// and each decline.
pub fn rebind_place_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_REBIND_PLACE"))
}

/// `LOFT_NO_PARAM_COPY_BUFFER=1` (parse time) — a returned local whose one bind is the whole
/// copy of a by-value record parameter (`r = self; r.pts += [p]; r`) keeps a store of its own,
/// copied into the return buffer at the exit, instead of being built in that buffer
/// (`@FR-R-Rebind`, `@FR-B-Copy`).  The copy is made either way; built in the buffer it is made
/// once per call, and at `x = f(x)` it is the buffer copied onto itself, so the writes land in
/// place.  The before-half of the A/B on one binary.
pub fn param_copy_buffer_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_PARAM_COPY_BUFFER"))
}

/// `LOFT_NO_CONST_OPERANDS=1` — `@FR-Op-Const` (@PLN236 P5-R3) off: an operator's heap operand
/// is a parameter like any other again, so a body that writes it writes the caller's operand.
/// The before-half of the A/B on one binary.
pub fn const_operands_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_CONST_OPERANDS"))
}

/// `LOFT_NO_COMPOSE_VIEW_DECLINE=1` (parse time) — `(R-Rebind)`'s composition admits an outer
/// callee that answers a view of a parameter again, so the inner result, filled in the
/// caller's buffer, is freed against the caller's copy of the answer: the defect the decline
/// cures, re-created for the static checker's sweep (`scripts/own_sweep.py --switch`).
pub fn compose_view_decline_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_COMPOSE_VIEW_DECLINE"))
}

/// `LOFT_TRACE_REBIND=1` — name each `(R-Rebind)` site admitted and each declined, with the
/// reason.
pub fn trace_rebind() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_REBIND"))
}

/// `@FR-R-Const` — a literal-bodied function is a constant: a call whose result is only
/// READ answers a view of the one pre-built vector instead of building it again.
/// `LOFT_NO_CONST_VIEW=1` keeps every call (the switch, read by the parser and the scope
/// pass); the interpreter and native share the rewrite, so the switch A/B is its falsifier.
pub fn const_view_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CONST_VIEW"))
}

/// `@FR-R-CopyView`'s walk clause; `LOFT_NO_COPY_VIEW_WALK=1` keeps a walk cursor's copy.
#[must_use]
pub fn copy_view_walk_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_COPY_VIEW_WALK"))
}

/// `@FR-R-CopyView` — a read-only copy of a record nothing can disturb is a view of it.
/// `LOFT_NO_COPY_VIEW=1` keeps every copy (the first bisect step for a record local that reads
/// a value its source took later, or a store freed under it).
pub fn copy_view_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_COPY_VIEW"))
}

/// `LOFT_NO_LENT_ANSWER=1` — a call answers its own copy also where the caller only reads it
/// (`@FR-R-LentAnswer`, `src/lent_answer.rs`).
pub fn lent_answer_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LENT_ANSWER"))
}

/// `LOFT_NO_LENT_PARTS=1` — a function that builds a list of parts of its argument answers copies
/// of them also where the caller only reads it (`@FR-R-LentAnswer`, `src/lent_parts.rs`).
pub fn lent_parts_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LENT_PARTS"))
}

/// `LOFT_TRACE_LENT_ANSWER=1` — name each call whose answer is lent, and each one that keeps
/// its copy with the reason.
pub fn trace_lent_answer() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_LENT_ANSWER"))
}

/// `LOFT_TRACE_COPY_VIEW=1` — name each record local made a view, and each candidate declined
/// with the reason.
pub fn trace_copy_view() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_COPY_VIEW"))
}

/// `LOFT_TRACE_CONST=1` — name each literal-bodied function made a constant, and each call
/// of one admitted or declined with the reason.
pub fn trace_const() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_CONST"))
}

/// `@FR-R-Compact` — a vector rebuilt from a contiguous run of its own elements
/// (`t = []; for i in a..b { t += [v[i]?] }; v = t`) is compacted IN PLACE behind an
/// in-range guard, the written-out loop kept as the fallback arm.  `LOFT_NO_COMPACT=1` keeps
/// every rebuild; the interpreter and native share the rewrite, so the switch A/B is its
/// falsifier.
pub fn compact_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_COMPACT"))
}

/// `LOFT_TRACE_COMPACT=1` — name each rebuild compacted and each declined with the reason.
pub fn trace_compact() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_COMPACT"))
}

/// `LOFT_NO_BYTE_COPY=1` — a text copied into a byte vector one byte at a time keeps its
/// loop (`@FR-R-ByteCopy` off): the first bisect step for a wrong, missing or extra byte out
/// of such a copy.
pub fn byte_copy_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BYTE_COPY"))
}

/// `LOFT_TRACE_BYTE_COPY=1` — name each byte-wise copy made one append and each kept.
pub fn trace_byte_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_BYTE_COPY"))
}

/// `LOFT_NO_REBIND_OWN_BUFFER=1` — `(R-Rebind)` keeps to plain locals: the frame's own
/// promoted return buffer (`d = step(d, …)` inside `fn build() -> Doc`) is copied into
/// again, as before.  The first bisect step for a wrong or stale record out of such a loop.
pub fn rebind_own_buffer_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_REBIND_OWN_BUFFER"))
}

/// `LOFT_NO_APPEND_TWIN=1` — `X += f(args)` builds f's result in a buffer of its own and
/// copies it into X again (`@FR-R-AppendTwin` off): the first bisect step for a wrong or
/// doubled vector after an append of a call result.
pub fn append_twin_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_APPEND_TWIN"))
}

/// `LOFT_NO_HAND_OVER=1` — an append to a full vector beside the drop of its oldest element
/// runs as written, a claim and a free per vector (`@FR-R-HandOver`'s rotate clause off): the
/// first bisect step for a wrong element, order or length after such an append.
pub fn hand_over_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_HAND_OVER"))
}

/// `LOFT_TRACE_HAND_OVER=1` — name each append the hand-over admits or declines, and why.
pub fn trace_hand_over() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_HAND_OVER"))
}

/// `LOFT_NO_VEC_COPY=1` — a vector copied into another one element at a time keeps its loop
/// (`@FR-R-VecCopy` off): the first bisect step for a wrong, missing or extra element out of
/// such a copy.
pub fn vec_copy_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_VEC_COPY"))
}

/// `@FR-R-RepeatRun` — four or more equal constant pushes into one target are one repeat fill
/// — **DEFAULT ON**.  `LOFT_NO_REPEAT_RUN` keeps every push: the first bisect step for a wrong
/// element out of a literal that spells one constant many times.
#[must_use]
pub fn repeat_run_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_REPEAT_RUN"))
}

/// `LOFT_TRACE_REPEAT_RUN=1` — name each run `@FR-R-RepeatRun` turns into one fill.
#[must_use]
pub fn trace_repeat_run() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_REPEAT_RUN"))
}

/// `@FR-H-SwapIn` — the rebind copy of a callee's minted result into a just-reset root is an
/// exchange of the two stores' contents — **DEFAULT ON**.  `LOFT_NO_STORE_SWAP` keeps the deep
/// copy: the first bisect step for a wrong record after `x = f(…, x, …)` on either backend.
#[must_use]
pub fn store_swap_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_STORE_SWAP"))
}

/// `LOFT_TRACE_STORE_SWAP=1` — name each store exchange `@FR-H-SwapIn` makes.
#[must_use]
pub fn trace_store_swap() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_STORE_SWAP"))
}

/// `LOFT_TRACE_VEC_COPY=1` — name each element-wise vector copy made one append and each kept.
pub fn trace_vec_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_VEC_COPY"))
}

/// `LOFT_NO_WORK_BUFFER_POOL=1` — each call site supplies a work buffer of its own, as before
/// loft#1697, instead of taking its frame's pooled one (`Parser::work_buffer_pool`).  The bisect
/// step between `@FR-R-WorkBuffer` itself and the pool: a wrong value that goes away here and
/// not under `LOFT_NO_WORK_BUFFER` is two buffers of one frame sharing a store they must not.
pub fn work_buffer_pool_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_WORK_BUFFER_POOL"))
}

/// `LOFT_NO_RENUMBER_VARS=1` — the C names and orders a function's variables by their numbers
/// again, which follow what the first pass had declared, so a file built alone differs from its
/// part of the whole build (`@FR-F-Order`, @PLN253 B7).  By default they go by the function's
/// code (`Cx::c_rank`): the arguments, then each local where the body first names it.
pub fn renumber_vars_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RENUMBER_VARS"))
}

/// `LOFT_NO_PIN_RETURN_CLASS=1` — the return class of a function on a circle of calls through
/// more than one file is read off its body as it stands again, so it follows which functions the
/// scope pass has reached (`@FR-O-Oracle`, @PLN253 B12).  By default it is the one the body had
/// as parsed while the pass runs (`use_analysis::pin_return_classes`), and a function that calls
/// itself keeps the one the pass left (`unpin_return_classes`).
pub fn pin_return_class_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PIN_RETURN_CLASS"))
}

/// `LOFT_NO_WORK_BUFFER_POOL_CYCLE=1` — a callee on its caller's cycle of calls takes its work
/// buffers from the caller's one pool again, instead of a pool of its own
/// (`Parser::pooled_work_buffer`, `@FR-R-WorkBuffer`).  The bisect step for a frame whose
/// buffers moved with the split.
pub fn work_buffer_pool_by_cycle_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_WORK_BUFFER_POOL_CYCLE"))
}

/// `LOFT_NO_CIRCLE_COPY=1` — a function on a circle of calls that answers a parameter's record lends
/// it, and its caller decides whose it is (loft#3710).
pub fn circle_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CIRCLE_COPY"))
}

/// `LOFT_NO_WORK_BUFFER=1` — a vector local that never leaves its frame keeps its store
/// (`@FR-R-WorkBuffer` off): minted at the declaration and freed at the callee's exit, as
/// before.  The first bisect step for a wrong, stale or leaked vector inside a function that
/// declares one, or for a frame-shape fault at an entry the runtime builds by hand.
pub fn work_buffer_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_WORK_BUFFER"))
}

/// `LOFT_NO_APART_HEADERS=1` — a loop the header gate declines holds no header at all
/// (`@FR-R-Header`'s apart clause off): the first bisect step for a stale element or length
/// read from a vector the loop only reads, in a loop that also calls a writer or grows
/// another vector.
pub fn apart_headers_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_APART_HEADERS"))
}

/// `LOFT_NO_APART_MINT=1` — a loop the header gate declines holds no record-push header for
/// the vector it mints into (`@FR-R-PushRec`'s apart-call clause off): the first bisect step
/// for a wrong element or length in a vector built in a loop that also calls a writer —
/// a recursive decoder's `items += [sub.value]`.
pub fn apart_mint_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_APART_MINT"))
}

/// `LOFT_NO_APART_PARAM=1` — a PARAMETER's vector in a loop the header gate declines takes no
/// header again (`@FR-R-Header`'s apart clause, its parameter half, off): the first bisect step
/// for a stale element or length read from a parameter's vector in a loop that also grows the
/// return buffer or calls a writer.
pub fn apart_param_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_APART_PARAM"))
}

/// `LOFT_NO_TEXT_SET_HEADER=1` — a text set in a loop body declines the loop's header hold
/// again (`@FR-R-Header`'s text clause off): the first bisect step for a stale length or
/// element read in a loop that writes a text field or element.
pub fn text_set_header_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_TEXT_SET_HEADER"))
}

/// `LOFT_NO_FILE_HOLD=1` — every scalar read of a file goes through its `File` record
/// (`@FR-R-FileHold` off): the first bisect step for a wrong `f#next` or `f#index` after a
/// loop that reads `f`, or a value read from the wrong offset inside one.
pub fn file_hold_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FILE_HOLD"))
}

/// `LOFT_NO_RESULT_BUFFER=1` — a call's vector result that is only read where it stands
/// keeps the buffer its frame mints (`@FR-R-WorkBuffer`'s result clause off).  The bisect
/// step between `LOFT_NO_WORK_BUFFER` and the rest of the rule: a stale or leaked element of
/// a vector a call answered, in a function that only reads it.
pub fn result_buffer_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RESULT_BUFFER"))
}

/// `LOFT_TRACE_WORK_BUFFER=1` — name each local promoted to a caller buffer and each declined
/// with the reason.
pub fn trace_work_buffer() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_WORK_BUFFER"))
}

/// `LOFT_WORK_BUFFER_NULL=1` — the POSITIVE CONTROL for `(R-WorkBuffer)`'s null road: every
/// caller-side work buffer is left at the null sentinel instead of being minted, so each
/// promoted callee takes the rebound-parameter arm (its own store, released at exit against
/// the entry witness) on both backends.  Test-only: it costs a mint per call, which is the
/// cost the rule exists to remove.
pub fn work_buffer_null_control() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_WORK_BUFFER_NULL"))
}

/// `LOFT_NO_FORMAT_APPEND=1` — a format string appended to a text keeps its work buffer
/// (`@FR-R-FormatAppend` off): the first bisect step for a wrong, missing or doubled part of
/// a text built by `out += "…{e}…"`.
pub fn format_append_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FORMAT_APPEND"))
}

/// `LOFT_NO_FLAT_COPY=1` — copy a record that owns no heap through the full release-and-walk
/// path again (`@FR-R-FlatCopy` off): the first bisect step for a wrong value or a leak after
/// a record copy on `--native`.
/// `@FR-L-OutOfLine` — a struct or enum field whose type contains its host is laid out
/// OUT OF LINE, as a child record in the host's store, instead of being refused as a type of
/// infinite size.  `LOFT_NO_OUT_OF_LINE=1` refuses such a type again, as a cycle — the first
/// bisect step for a wrong value or a leak in a recursive type (BOTH_BACKEND_SWITCHES.md).
pub fn out_of_line_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_OUT_OF_LINE"))
}

pub fn flat_copy_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FLAT_COPY"))
}

/// `LOFT_TRACE_FORMAT_APPEND=1` — name each format append written into its destination and
/// each that keeps its buffer, with the reason.
pub fn trace_format_append() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_FORMAT_APPEND"))
}

/// The two API-design advices (`api-copies-collection`, `api-redoes-per-field`): a `pub`
/// function whose CONTRACT forces per-call work no rewrite can share across the calls a
/// consumer makes — a copy of a parameter's collection answered per call, or a heap-owning
/// intermediate built from the parameter and discarded after one value.  `advice`, never a
/// gate; `LOFT_NO_API_ADVICE=1` opts out of both.
pub fn api_advice_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_API_ADVICE"))
}

/// `LOFT_TRACE_PLACE=1` — one line per bind `place_result` examined: the admission with
/// its host and destination count, or the decline with the reason.
/// `LOFT_NO_EXIT_VECTOR=1` (scope pass, BOTH backends): a local vector returned inside the
/// exit literal keeps its wrapper store and the literal keeps deep-copying it — the
/// before-half of `(R-ExitVector)`'s A/B, and the first bisect step for a wrong or empty
/// vector field out of a callee that built it in a local.
/// `LOFT_NO_LITERAL_APPEND=1` — `(R-LiteralAppend)` off: a bound record literal is minted in
/// its own store and copied into the element it is appended as.
pub fn literal_append_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LITERAL_APPEND"))
}

/// `LOFT_NO_FORWARD_RESULT=1` — `(R-ForwardResult)` off: a returned local bound from a call
/// keeps its own buffer and the copy into the return buffer.
pub fn forward_result_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FORWARD_RESULT"))
}

pub fn exit_vector_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_EXIT_VECTOR"))
}

/// `LOFT_NO_LITERAL_HOST=1` (scope pass, BOTH backends): a record literal whose vector field
/// takes an owned local at its last use keeps its own store and the deep copy, instead of
/// being claimed in the vector's store and taking it by a handle move — `@FR-R-MoveLast`'s
/// host clause, the first bisect step for an emptied or freed vector field of a local literal.
pub fn literal_host_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LITERAL_HOST"))
}

/// `LOFT_NO_ENUM_DECLARED_ORDER=1` — `@FR-Op-EnumNum` (P5-R2): a plain enum is not `Ordered`,
/// has no `<=>`, and admits an `operator compare` of its own beside the order of its declaration.
pub fn enum_declared_order_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ENUM_DECLARED_ORDER"))
}

/// `LOFT_NO_OPERAND_HEAP_COPY=1` — `@FR-E-Left`, C24-R1: a struct or vector operand of an
/// operator is read where it stands even when a later operand writes it (`v == step(v)`
/// compares the vector as `step` left it), and a struct argument a later argument rebinds is
/// handed over as the new record (`seep(p, { p = P { … }; 1 })`).
pub fn operand_heap_copy_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_OPERAND_HEAP_COPY"))
}

/// `LOFT_NO_CAPTURED_LIST_NULL=1` — `@FR-L-CapWrite`, loft#3328: a `null` a closure writes to a
/// captured `vector<T>?` is marked in the closure's own record, over its pointer to the list.
pub fn captured_list_null_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPTURED_LIST_NULL"))
}

/// `LOFT_NO_EXIT_LIFT_RELEASE=1` — `@FR-O-Complete`, loft#3324: a `return`, `break` or `continue`
/// inside an operand releases no temp that was made for an earlier operand of the same call
/// (`v == (if stop { return 7 } else { push(v) })` leaves the copy of `v`).
pub fn exit_lift_release_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_EXIT_LIFT_RELEASE"))
}

/// `LOFT_NO_OPERAND_LINK_WRITE=1` — `@FR-E-Left`: an operand read through a `&` link (`r = &x`)
/// is read where it stands even when a later operand writes the place by its own name, so the
/// operand answers the new value (`r + wi(x)` on the C backend, `see(r, wt(s))` on the
/// interpreter).
pub fn operand_link_write_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_OPERAND_LINK_WRITE"))
}

/// `LOFT_NO_COMPOUND_OLD_VALUE=1` — `@FR-E-Asgn-Compound`: a text `+=` whose right side
/// writes the variable through a function value reads the variable after it, keeping that write
/// and losing the old value (`s += f(s)` with `f` a held `fn(&text)`).
pub fn compound_old_value_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_COMPOUND_OLD_VALUE"))
}

/// `LOFT_NO_AMP_BLOCK_VALUE=1` — `@FR-B-Ref-Write`: a `&vector` written from a block that writes
/// it in a statement and answers a vector of its own is taken as built into it, and becomes a
/// plain `Set` that points the link into the block's store (`v = { v = [9]; [4] }`).
pub fn amp_block_value_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_AMP_BLOCK_VALUE"))
}

/// `LOFT_NO_REBOUND_PLACE_LIFT=1` — `@FR-E-Asgn`: a write whose right side binds its place's
/// root variable keeps the place where it stands, so the write lands in the store the root
/// held before and is lost (`v[0] = { v = [9, 9]; 5 }` answers `[9,9]`).
pub fn rebound_place_lift_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_REBOUND_PLACE_LIFT"))
}

/// `LOFT_NO_MOVED_PLACE_LIFT=1` — `@FR-E-Place`: the address of a path through a list's element
/// is taken where the path stands, so a later operand that moves the list leaves it naming the
/// old record (`e.defs[1].list[grow(e)]` reads null, and a write through it is lost).
pub fn moved_place_lift_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_MOVED_PLACE_LIFT"))
}

/// `LOFT_NO_LITERAL_HOST_BINDS=1` — `@FR-H-DropOnce`: the host clause admits a vector local
/// bound after the literal's mint or off the function's own list, so the record is claimed in
/// a store its owner's free does not release, and that store is freed twice.
pub fn literal_host_binds_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LITERAL_HOST_BINDS"))
}

/// `LOFT_NO_ZERO_COUNT=1` (closed program, BOTH backends): `len(t) > 0` and the other
/// comparisons of a text's character count against the zero boundary keep counting
/// characters, instead of reading the byte count — `@FR-R-ZeroCount`'s A/B, and the first
/// bisect step for a wrong emptiness answer.
/// `LOFT_NO_EXP_POW=1` (closed program, every backend): `pow(E, x)` stays the general power
/// instead of folding into `exp(x)` (`@FR-R-ExpPow`).
pub fn exp_pow_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_EXP_POW"))
}

pub fn zero_count_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ZERO_COUNT"))
}

/// `LOFT_NO_RETURN_FIELD=1` (scope pass, BOTH backends): the returned field of an owned local
/// keeps the parser's copy into a minted return buffer instead of handing the local's store
/// over at the field's position — the before-half of `(R-ReturnField)`'s A/B, and the first
/// bisect step for a wrong or freed record out of a callee that returns a field of a local.
pub fn return_field_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RETURN_FIELD"))
}

/// `LOFT_HOIST_VERIFY=1` read at RUNTIME, for the store operations whose same-store
/// dispatch has no emitter-chosen verify flag (`Stores::move_vector`).
pub fn hoist_verify() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_HOIST_VERIFY"))
}

pub fn trace_place() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_PLACE"))
}

/// @PLN157 § V-ag: clearing a store-ROOT vector RESETS its store in one step instead of
/// walking every element and returning each owned block to the free tree — **DEFAULT ON**,
/// both backends (a runtime fact).  Opt OUT with `LOFT_NO_STORE_RESET_CLEAR`: the
/// before-half of the A/B on one binary, and the first bisect step for a wrong value, a
/// leak or a use-after-free at a recycled vector-returning call.  `LOFT_STRICT_STORES=1`
/// and `LOFT_POISON=1` are the falsifiers.
pub fn store_reset_clear_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_STORE_RESET_CLEAR"))
}

/// STORE_MODEL D19f: clearing a vector that holds nothing — no block, or a block of length
/// zero — is nothing, a store-root vector's included: the store is not reset, as the C
/// runtime's `loft_vec_clear_release` does not reset it (STORE_MODEL's rule: the C model is
/// the standard).  **DEFAULT ON**, both backends (a runtime fact).  Opt OUT with
/// `LOFT_NO_EMPTY_CLEAR_SKIP`: the before-half of the A/B on one binary; `LOFT_TRACE_CLEAR=1`
/// prints a reset when one is made.
pub fn empty_clear_skip_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_EMPTY_CLEAR_SKIP"))
}

/// @PLN157 § V-ai: the store reset of § V-ag re-establishes the root vector at the
/// CAPACITY the previous fill reached, not at the fresh-vector minimum — **DEFAULT ON**,
/// both backends (a runtime fact).  The buffer is reused across calls (`@FR-R-Reuse`) and
/// the store already holds the extent (`@FR-H-RootExtent`), so the growth ladder runs
/// once per buffer instead of once per call; each rung of that ladder frees a block into
/// the store, and one freed block is enough to take every later claim off `bump_tail`
/// and into the free tree.  Opt OUT with `LOFT_NO_RESET_CAPACITY`: the before-half of
/// the A/B on one binary, and the first bisect step for a wrong element or length out
/// of a reused vector-returning call.  `LOFT_TRACE_CLEAR=1` prints the capacity each
/// reset re-establishes.
pub fn reset_capacity_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RESET_CAPACITY"))
}

pub fn fill_hoist_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FILL_HOIST"))
}

/// @PLN157 § V-ad: a null-discharge DEFAULT BUFFER's allocation (`e = tbl[i]?` on a
/// vector of all-scalar records mints the absent element into a hidden `__ref_p2_N`)
/// does not decline a header hoist — **DEFAULT ON**.  Opt OUT with
/// `LOFT_NO_NULL_BUFFER_HOIST` (read at GENERATION time): the before-half of the A/B on
/// one binary, and the first bisect step for a wrong element read in a loop that
/// discharges a record element with `?`.  `LOFT_HOIST_VERIFY=1` is the falsifier.
pub fn null_buffer_hoist_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_NULL_BUFFER_HOIST"))
}

/// @PLN157 § V-ak (`@FR-R-Base`): a loop that GROWS no store binds, beside each hoisted
/// vector header, the address of the vector's element 0, and every fused element read
/// and write in the loop is a bounds test and one load or store through it — no store
/// lookup, no record offset, no claim-header test per element — **DEFAULT ON**.  Opt OUT
/// with `LOFT_NO_VECTOR_BASE` (read at GENERATION time): the header-only form again, the
/// first bisect step for a wrong element read or write in a growth-free loop.
/// `LOFT_HOIST_VERIFY=1` is the falsifier: every read re-derives the base and panics when a
/// store moved under it.
pub fn vector_base_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_VECTOR_BASE"))
}

/// `@FR-O-Owner` — a literal buffer whose store a local OWNER takes over is detached from it
/// (`scopes::buffer_detach`) — **DEFAULT ON**, both backends.  Opt OUT with
/// `LOFT_NO_BUFFER_DETACH`: the buffer keeps naming the store, the bisect step for a store
/// released twice, or cleared under another owner, out of a value branch's literal arm.
pub fn buffer_detach_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BUFFER_DETACH"))
}

/// @PLN157 § V-al (`@FR-R-LoopBuffer`): a per-site vector buffer minted INSIDE a loop keeps
/// its store and its vector across iterations — every mint after the first is a length
/// reset that keeps the capacity — **DEFAULT ON**.  Opt OUT with
/// `LOFT_NO_LOOP_BUFFER_REUSE` (read at GENERATION time): the clear-and-claim per
/// iteration again, the first bisect step for a stale or wrong element read out of a
/// vector declared inside a loop on native.
pub fn loop_buffer_reuse_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LOOP_BUFFER_REUSE"))
}

/// @PLN157 § V-am (`@FR-R-PushFill`): a counted loop whose body pushes k scalars to one
/// vector RESERVES k times its trip count before it runs, and a counted loop whose body is
/// one push of an invariant scalar is ONE fill of the vector's tail — **DEFAULT ON**.  Opt
/// OUT with `LOFT_NO_PUSH_FILL` (read at GENERATION time): the per-push growth ladder and
/// the per-element loop again, the first bisect step for a wrong element or length out of
/// a counted push loop on native.  `LOFT_HOIST_VERIFY=1` re-derives the push header at
/// the fill.
pub fn push_fill_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PUSH_FILL"))
}

/// `@FR-R-PushFill`'s window clause: a reserved counted push loop whose body reaches its
/// vector through the pushes alone, and grows no other store, pushes through a held
/// element base and a local length, and writes the record's length once when it ends —
/// **DEFAULT ON**.  Opt OUT with `LOFT_NO_PUSH_WINDOW` (read at GENERATION time): every
/// push goes through its push header again, the length written back per push — the first
/// bisect step for a wrong element or length out of a counted push loop or a
/// comprehension on native.  `LOFT_HOIST_VERIFY=1` checks the frozen header and the base
/// at every push and the closed header after the loop.
pub fn push_window_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PUSH_WINDOW"))
}

/// `@FR-R-Base`'s join clause: a scalar field of a `?`-discharged element, `v[i]?.f`, in a
/// loop that holds the vector's header and element base is one range test and one load
/// through the base, the join it lowers to run only for an index that test refuses —
/// **DEFAULT ON**.  Opt OUT with `LOFT_NO_JOIN_READ` (read at GENERATION time): the join
/// runs on every pass and its result is read through the store again — the first bisect
/// step for a wrong field out of `v[i]?.f` inside a loop on native.
/// `LOFT_HOIST_VERIFY=1` re-derives the header and the base at every such read.
pub fn join_read_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_JOIN_READ"))
}

/// `(R-BoundedNest)`'s reduction clause: a counted loop that is one integer accumulate of a
/// scalar vector's elements (`acc = acc + v[i]`, the stdlib `sum`), over a held header and
/// base, runs its plain block sum first — each block of 1024 admitted by a bound taken from
/// the data in the same pass — and the checked loop resumes where the first block declines —
/// **DEFAULT ON**.  Opt OUT with `LOFT_NO_BOUNDED_SUM` (read at GENERATION time): the checked
/// add on every element again — the first bisect step for a wrong sum out of such a loop on
/// native.  `LOFT_HOIST_VERIFY=1` re-runs every admitted block through the checked add.
pub fn bounded_sum_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BOUNDED_SUM"))
}

/// @PLN157 § V-d: a vector-literal element that is a buffer-returning call is built IN the
/// element's record, and a promoted return buffer honours an offered record — **DEFAULT
/// ON**.  Opt OUT with `LOFT_NO_APPEND_IN_PLACE`: the before-half of the A/B on one binary
/// (`smooth(20000)` 15.2M → 3.2M ns/op, the consumer's `smooth` row −48 %), and the first bisect step for a wrong
/// element out of `v += [f(…)]` or a vector that lost its elements after such an append.
#[must_use]
pub fn append_in_place_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_APPEND_IN_PLACE"))
}

/// `LOFT_TRACE_COPY=1` — print every native `OpCopyRecord` with its source, destination,
/// type and whether the source is released.  Off by default; ONE cached read, because the
/// op runs per element copy and an uncached `getenv` there is measurable (@PLN157 § V-e).
#[must_use]
pub fn trace_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TRACE_COPY"))
}

/// The @PLN90 phase B last-use MOVE-elision REWRITE — **DEFAULT ON** (B1.5 flip). Build a
/// dead-after owned source directly into its destination field/element instead of copy-then-free,
/// for every proven-safe shape (Record `v[i]=e`/`o.f=src`; Construct field-append, fresh
/// construction, and `a.field=base` replacement; flat + nested). Opt OUT with `LOFT_NO_MOVE_ELIDE`
/// (restores the copy — the always-correct fallback). One cached env read.
/// See `scopes::move_elide` / `use_analysis::move_plans`, phase-b-design.md.
#[must_use]
pub fn move_elide_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_MOVE_ELIDE"))
}

/// `LOFT_NO_MOVE_ONE_BUILD=1` — `@FR-H-DropOnce`: a vector local bound more than once is
/// moved into its destination as if its last buffer were its only build, so a second bind
/// appends to the field the first filled, or the field keeps the first build.
#[must_use]
pub fn move_one_build_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_MOVE_ONE_BUILD"))
}

/// `LOFT_MOVE_ELIDE=1` — the MOVE-PLAN detection DUMP (a diagnostic). Opt-IN and independent of the
/// now-default-on rewrite, so the elision does not spew `MOVE-PLAN …` lines on every run.
#[must_use]
pub fn move_elide_dump_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_MOVE_ELIDE"))
}

/// `LOFT_PLN25_OPT=1` (@PLN25 slice a, IN PROGRESS) — make the scalar/field postfix `?`
/// construct the real `Type::Optional` former instead of the Phase-0 no-op. Opt-IN while the
/// slice-(b) peel audit (the ~280 `match Type` consuming sites that must peel `Optional`) is
/// incomplete: OFF (default) keeps the suite byte-identical; ON exercises the new marker so
/// the remaining mis-routes surface. Flip to default-on (or retire the gate) once green on
/// both backends. See plans/25-nullable-sequences/RESUME.md § Step 3.
#[must_use]
pub fn pln25_optional_enabled() -> bool {
    // @PLN25 step f — DEFAULT-ON: the dense/non-null scalar model is the default,
    // so the `Optional` marker is always constructed. Implied by `pln25_dn1_enabled`
    // (`LOFT_PLN25_OFF` opts the whole model out during the transition).
    pln25_dn1_enabled()
}

/// `LOFT_PLN25_DN3=1` (@PLN25 slice c, IN PROGRESS) — the `(N-Store)` teeth: reject an
/// un-discharged `τ?` (Optional) flowing into a NON-null target (a plain `τ`). The nullable
/// value must first be discharged with `??` or `match` (which yield the non-null base). Opt-IN
/// while the enforcement + the DN1 default flip are being built; implies `LOFT_PLN25_OPT` (the
/// check is meaningless without the real `Optional` marker). OFF keeps the slice-(b)
/// behaviour-preserving implicit unwrap. See plans/25-nullable-sequences/RESUME.md § Step 3.
#[must_use]
pub fn pln25_dn3_enabled() -> bool {
    // @PLN25 step f — DEFAULT-ON: the `(N-Store)` teeth are the default. Implied by
    // `pln25_dn1_enabled` (`LOFT_PLN25_OFF` opts the whole model out).
    pln25_dn1_enabled()
}

/// @PLN102 null-flow — the general null-flow laws (`doc/claude/formal/types.md` § Null-flow):
/// `(N-Store)` warn-unless-narrow (a nullable into a full-width non-null slot WARNS + still runs,
/// the slot holds null; a NARROW `u8`…`u32` target keeps the hard ERROR — its width has no bit
/// pattern for null), `(N-Prop)` null propagates through arithmetic, `(N-Domain)` float `/`/`sqrt`/
/// `ln`/… type `τ?`, `(N-Cast)` a `text as τ` parse is an assertion (bare → error; use `as τ?`).
/// **FLIPPED DEFAULT-ON (2026-07-11, @PLN102 the null-flow cutover):** this is now the DEFAULT.
/// `LOFT_NO_NULLFLOW` opts out (the escape hatch while any last consumer settles); the old opt-in
/// `LOFT_NULLFLOW` is now a redundant no-op. One cached env read. Mirrors `join_own_enabled`. See
/// `doc/claude/plans/102-stability-contract/nullflow-flip-plan.md`.
#[must_use]
pub fn nullflow_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_NULLFLOW"))
}

/// The per-RULE faces of [`nullflow_enabled`] (@PLN153 phase 2).  Ten sites read the flag,
/// and they decide four different rules; a site that reads the bare flag says nothing about
/// which, so the sites drifted apart — three of them re-spelled the N-Store narrow test by
/// hand.  Each face below is the flag under the rule's name and nothing more, so
/// `@FR-N-Prop`'s sites are a grep and the flip stays one switch.
///
/// @FR-N-Prop — null PROPAGATES through a value-preserving op (`n + 5`, `abs(n)`, the
/// null-transparent math fns): the result is `τ?` when an operand is.
pub fn nprop_enabled() -> bool {
    nullflow_enabled()
}

/// @FR-N-Domain — a domain-PARTIAL op types `τ?` (float `/` and `%`, `sqrt`, `ln`, `pow`…);
/// the stdlib declares them so, and a provably in-domain constant argument peels it.
pub fn ndomain_enabled() -> bool {
    nullflow_enabled()
}

/// @FR-N-Cast — a bare `text as τ` is an ASSERTION a parse cannot make, so it is refused and
/// the checked `as τ?` is the spelling; `(N-Parse)` folds into it.
pub fn ncast_asserts() -> bool {
    nullflow_enabled()
}

/// @FR-N-Store — the warn/error SPLIT: a nullable into a FULL-WIDTH non-null slot warns (the
/// slot reserves its null distinctly, the store proceeds), a NARROW one errors (no bit
/// pattern for null).  `narrow` is the caller's width test; this is the one place the flag
/// decides which side of the split a site is on.
pub fn nstore_softens(narrow: bool) -> bool {
    nullflow_enabled() && !narrow
}

/// `LOFT_NO_STEER=1` (@PLN102 arc C — the recommended-idiom steer channel) — DEFAULT ON, opt OUT.
/// When on, a call FROM OWNED source (the entry project) to a `#superseded "Y"` symbol emits a
/// `Level::Warning` steering the author toward `Y` (the old form keeps working — a never-break
/// signpost, never a removal). Inert regardless until a symbol is actually marked `#superseded`,
/// so default-on is safe from day one. One cached env read; mirrors `nullflow_enabled`. See
/// `doc/claude/plans/102-stability-contract/recommended-idiom-channel.md`.
#[must_use]
pub fn steer_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_STEER"))
}

/// `LOFT_NO_CALLARG_NSTORE=1` (@PLN102 gate-2 residual — the call-arg N-Store hole) — DEFAULT ON,
/// opt OUT. The `(N-Store)` teeth previously sat only on the LOCAL-slot / field / return / index
/// store sites, so a nullable `τ?` (or bare `null`) passed into a non-null PARAMETER slipped
/// through `convert` (which leniently peels the `Optional`) — `takes(x)` with `x: integer?`
/// silently bound `null` into `n: integer`. This applies the same `n_store_violation` check at the
/// param-binding chokepoint (`process_call_args`), with the identical Phase-1 warn/error split (a
/// non-narrow scalar/heap param WARNS and the null binds; a narrow width hard-errors). The escape
/// hatch exists because it is a compile-time tightening of a previously-accepted (unsound) program;
/// it must land before the 1.0 freeze (rejecting later would break compat).
/// `LOFT_NO_HEAP_NSTORE=1` (`(N-Store)` for the HEAP half) — DEFAULT ON, opt OUT.
///
/// `formal/types.md` states the rule for every type: *"Storage is non-null by default: a
/// binding, field, or `vector` element of type `τ` never holds `null` — `τ?` is the only way a
/// slot admits it."*  DN1 landed that for the SCALARS and `n_store_violation` gated the whole
/// branch on `is_non_null_scalar`, so a bare `null` into a non-null REFERENCE, collection or
/// struct-enum passed in silence at four positions — a field, a return, a vector element and a
/// call argument.  The scalar twin warns at all four.
///
/// Heap locals were never part of the gap: `change_var` already refuses `x: Item = null` with
/// its own message.  What was missing is the four positions that go through this check.
///
/// It only ever WARNS, never escalates.  There is no narrow heap width to run out of room the
/// way a `u8` does, and loft#1232 settled the compatibility half: reporting where there was
/// silence is a strict gain, while refusing what a shipped package already compiles is the
/// break the freeze forbids.  Raising a tier later is COMPATIBILITY.md's process.
#[must_use]
pub fn heap_nstore_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_HEAP_NSTORE"))
}

#[must_use]
pub fn callarg_nstore_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CALLARG_NSTORE"))
}

/// `LOFT_NO_QQ_NULL=1` (@PLN102 gate-2 residual — the `?? null` typing soundness fix) — DEFAULT
/// ON, opt OUT. `a ?? b` discharges null only as far as the FALLBACK `b` can: when `b` is itself
/// nullable (a bare `null` literal, or a `τ?`-typed expression) the coalesce can still yield null,
/// so its RESULT type stays `τ?` instead of peeling to the non-null base. Without this,
/// `y: integer = x ?? null` (and `?? <nullableVar>`) was accepted and a non-null slot held the null
/// sentinel — the exact "null in a non-null slot" incoherence the null-model gate exists to remove.
/// The escape hatch exists because the tightening is a compile-time reject of a previously-accepted
/// (unsound) program; it must land before the 1.0 freeze (rejecting later would break compat).
#[must_use]
pub fn qq_null_typing_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_QQ_NULL"))
}

/// `LOFT_NO_MATH_DOMAIN=1` (@PLN102 case B — soften-nullflow-discharge.md) — DEFAULT ON, opt
/// OUT. Extends the Phase-3.5 constant-in-domain elision from constant args to provably
/// in-domain EXPRESSIONS via a sign lattice (`sqrt(a*a + b*b)`, `sqrt(max(x, 0.01))`,
/// `pow(abs(x), y)` type non-null instead of `τ?`), so no `??` is forced on a provably-safe
/// fault op. Flipped default-on (B5) after the whole-corpus measure confirmed zero runtime-null
/// leaks and the redundant-lint grandfather (`call_declares_nullable`) prevents a now-non-null
/// `sqrt(sum) ?? d` from newly warning under `LOFT_DENY_WARNINGS`.
pub fn math_domain_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_MATH_DOMAIN"))
}

/// The cognitive-complexity score at which a function earns a split nudge.
///
/// Just under p98 of real loft (47), so it speaks for roughly the top 3%. Deliberately a
/// round number rather than a fitted one: the exact cut is a judgement, and a suspiciously
/// precise threshold invites tuning it until the corpus goes quiet, which is how a lint stops
/// meaning anything.
pub const COMPLEXITY_ADVICE_AT: u32 = 40;

/// Trailing boolean parameters with no default, at which a function earns a
/// use-defaults nudge.
///
/// Two, not one: a single trailing flag is idiomatic and common (1.0% of real loft), while
/// two or more is a steering CLUSTER — the shape defaults exist for.  The pattern is
/// naturally rare, which is what keeps this quiet: 96.9% of functions have none at all, and
/// `>=2` covers 2.1%.  A nudge that fires on a common shape gets suppressed, and then the
/// thing it was advertising never gets adopted.
pub const BOOL_FLAG_ADVICE_AT: u32 = 2;

/// `LOFT_NO_DEFAULT_HINT=1` opts OUT of the default-parameter ADVICE — default ON.
///
/// Advertises a genuinely under-used feature rather than reporting a fault: `fn f(a: T, loud:
/// boolean = false)` lets callers say what they mean and omit the rest.  Trailing booleans
/// are where it pays most, because a call site reading `f(x, true, false, true)` carries no
/// information at the point a reader needs it.
///
/// Worth advertising because adopting it is FREE under the compatibility promise: giving an
/// existing parameter a default is purely additive — every existing call passes it explicitly
/// and keeps working, while new calls may leave it out.  Nothing to migrate, so the only
/// thing standing between the feature and its users is knowing it is there.
pub fn default_params_lint_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_DEFAULT_HINT"))
}

/// The count of REQUIRED parameters at which a function earns a bundle-them nudge.
///
/// Separate from [`COMPLEXITY_ADVICE_AT`] on purpose, because the two measure different
/// burdens with different fixes: parameters are what a CALLER carries and the fix is a
/// struct; nesting is what a READER carries and the fix is an extracted function.
///
/// Folding parameters into the complexity score was measured and rejected — it misses the
/// case that motivates the check.  `th_subdiv` takes 12 required parameters with a
/// complexity of 2: trivial to read, hard to call.  At +1 per parameter it scores 14 and
/// stays silent, so the one function most needing the nudge would never get it.  It would
/// also make the complexity message untrue, since most of such a score would not be control
/// flow.
///
/// 8 is read off real loft: 86% of functions take 4 or fewer, `>=6` is 8.5%, `>=8` is 2.1%
/// — about the share the complexity nudge speaks for.
pub const PARAM_ADVICE_AT: u32 = 8;

/// `LOFT_NO_PARAM_COUNT=1` opts OUT of the required-parameter ADVICE — default ON.
///
/// Counts only what a caller must supply: parameters with a DEFAULT are excluded (they cost
/// the caller nothing), as are compiler-injected hidden ones (`__retbuf`, work buffers) which
/// no author wrote.  The default exemption currently exempts nothing — no function in 5,915
/// of real loft uses a default value — but it is the rule that makes the count mean "what a
/// caller must know", so it is applied rather than assumed away.
pub fn param_count_lint_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PARAM_COUNT"))
}

/// `LOFT_NO_COMPLEXITY=1` opts OUT of the function-complexity ADVICE — default ON.
///
/// Advice, never a warning: a complex function is correct, so ignoring this cannot produce a
/// wrong result.  It exists because a whole algorithm wired into one function is the thing
/// nobody chooses and everybody inherits.
///
/// Cognitive, not cyclomatic — a construct costs `1 + nesting`, so DEPTH is what is
/// expensive.  Eight sequential `if`s cost 8; three nested cost 6; a flat `match` costs 1
/// however many arms it has.  "Many branches" and "hard to follow" are different properties,
/// and only the second is worth a nudge.
///
/// The boundary is calibrated, not picked: over 5,972 functions of real loft the distribution
/// runs p50 1, p90 15, p95 27, p98 47.  [`COMPLEXITY_ADVICE_AT`] sits just under p98 so it
/// speaks for ~3% — few enough that each one is worth reading.
pub fn complexity_lint_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_COMPLEXITY"))
}

/// `LOFT_LINT_STRICT_INDEX=1` (@PLN102 case D audit) — opt-in, DEFAULT OFF. The index-trust
/// model types `v[i]` non-null for a for-loop iter var (like a constant index), trusting the
/// loop bounds the vector. That trust is unchecked, so `for i in 0..len(v) { w[i] }` (or a
/// mid-loop resize) types non-null yet reads @C80-null on overrun. When set, this warns where a
/// loop-var index is bounded by `len(<one vector>)` but indexes a DIFFERENT vector — the
/// mismatched-vector index that is the silent-null hazard. Advisory only: the type is unchanged
/// (tightening the trust to a proof would break the ubiquitous `for i in 0..n { v[i] }` idiom).
pub fn strict_index_lint_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_LINT_STRICT_INDEX"))
}

/// `LOFT_NO_STRICT_INDEX_TEXT` (@PLN110 3a) — the TEXT strict-index units lint, DEFAULT ON
/// (opt-out). After the @PLN110 flip `len(text)` is a CHARACTER count while `text[i]` is
/// byte-indexed, so `for i in 0..len(s) { s[i] }` under-runs / misreads multi-byte text (it walks
/// char-count byte positions). Warns on exactly that shape — a loop var bounded by `len(s)` used to
/// index that same text `s`. Advisory only (the type is unchanged): iterate with `for c in s`, or
/// use `0..size(s)` for a genuine byte walk. Unlike the vector lint this is default-on, because for
/// text the units are ALWAYS mismatched (char count vs byte offset), not just on a mismatched
/// collection.
pub fn text_index_units_lint_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_STRICT_INDEX_TEXT"))
}

/// `LOFT_NO_CONST_EFFECT` — the re-evaluated-constant lint, DEFAULT ON (opt-out).
///
/// A file-scope `NAME = expr;` is an INLINED expression, not a once-computed value: the
/// expression is substituted at every reference, so an initialiser that costs something
/// pays that cost per use.  For a literal (`PI = 3.14;`) this is invisible and free;
/// for `FNT = load_bundled();` it is not.  A consumer wrote exactly that, referenced it
/// once per word per frame, and the browser ran out of memory — the font was re-parsed
/// hundreds of times per reflow.  Nothing said the word "constant" did not mean
/// "computed once".
///
/// Warns when such an initialiser CALLS something that can cost: a user-defined
/// function (any source but the stdlib), or a stdlib function annotated
/// `#impure(category)`.  A pure stdlib call or plain arithmetic stays silent, so
/// `MAX = 10 * 3;` and `PI = 3.14;` never warn.  Advisory — the semantics are
/// unchanged; the fix is a function plus an explicit cache.
#[must_use]
pub fn const_effect_lint_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CONST_EFFECT"))
}

/// `LOFT_PLN25_DN1=1` (@PLN25 Phase-2 CONTRACT, IN PROGRESS) — the DEFAULT FLIP: a plain scalar
/// (`integer`, `text`, `bool`, …) is NON-NULL by default; `τ?` is the only nullable form. Turns
/// `IntegerSpec.not_null` default `false → true` (and the analog for other scalars rides
/// `Type::Optional`), so a bare `null` returned/stored into a plain scalar is rejected (beyond the
/// Optional `(N-Store)` teeth, which only catch `Optional → non-null`). Opt-IN while the `.loft`
/// sweep migrates the misses to `?`; OFF keeps the nullable-by-default behaviour. Implies
/// `LOFT_PLN25_DN3` (the `(N-Store)` teeth) and `LOFT_PLN25_OPT` (the `Optional` marker). See
/// plans/25-nullable-sequences/dn1-flip-blast-radius.md and RESUME.md § Step 3.
/// @PLN85 D-own-1 — THE FLIP (2026-07-02): the `deps`-driven ownership fixes
/// (`local_source` displaced-owned, `elem_accumulate` source-free,
/// `match_return` owned-copy synthesis, the `OpBindOrCopy` join delivery) are
/// now the DEFAULT.  The old opt-in `LOFT_JOIN_OWN` is a redundant no-op;
/// `LOFT_NO_JOIN_OWN` opts out (the escape hatch while consumers settle).
/// Evidence at the flip: the 54-cell over-free map 6/54 opt-out -> 0/54
/// default; full suite green both ways (tests/use_analysis.rs pins both legs).
/// A closure's COLLECTION `??` return is LIFTED when its `Own::Join` base is nameable, and the
/// lifted temp's frees are decided by store IDENTITY against that base — @FR-O-Oracle's own
/// sentence for a `Join` (*"adopt iff the value's store ≠ base's store"*) applied to a free
/// (`doc/claude/formal/closures-history.md` D-clo-14).
///
/// **DEFAULT ON.**  The decline it replaces was correct but cost the mint arm one store per
/// call — 389 live stores at N=400, a store-table abort at scale.  The base the dep NAMES is
/// the witness, so no witness slot, no IR temp and no deps strip are needed; this is
/// `ownership.md` D-own-16's route, one shape over.
///
/// `LOFT_NO_LIFT_JOIN_WITNESS` emits the pre-lift form.  It is kept for the same reason
/// `LOFT_NO_JOIN_OWN` is: it is the before-half of an A/B on ONE binary, and the first bisect
/// step for a wrong answer or a leak in a loop that calls a collection-returning closure.
/// One cached env read; mirrors `join_own_enabled`.
#[must_use]
pub fn lift_join_witness_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LIFT_JOIN_WITNESS"))
}

/// @PLN157 § V-g — a read-only record local bound from a call whose return borrows a
/// value-const argument keeps the VIEW instead of taking the copy `(O-Move)` asks for,
/// because no program can observe the difference there; the callee's per-execution
/// minted store is released by identity at scope exit.  `LOFT_NO_VIEW_ELISION=1`
/// restores the copy — the control for the elision's own guard.
#[must_use]
pub fn view_elision_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_VIEW_ELISION"))
}

/// `@FR-O-Move` (V-g) — the elision's witness is the store the borrowed record lives in: an
/// argument read through a `reference<T>` field names a record in another store, and the bind
/// keeps its copy (`use_analysis::in_store_of`).  `LOFT_NO_VIEW_WITNESS_STORE=1` lets such a
/// bind elide, which frees the borrowed record at the local's end: the switch the store
/// records' checker is held to.
#[must_use]
pub fn view_witness_store_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_VIEW_WITNESS_STORE"))
}

/// `@FR-B-RefType-Return` — an index into a part of a `-> &T` answer (`def(e, n).list[i]!`) holds
/// the place that call names.  `LOFT_NO_LINK_IN_PLACE=1` holds a copy of the whole record.
#[must_use]
pub fn link_in_place_enabled() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| !env_set("LOFT_NO_LINK_IN_PLACE"))
}

/// `@FR-R-Const` — a heap value handed to a native that does not declare the parameter `const`
/// is written (`use_analysis::callee_written_params`), so a literal-bodied function's constant
/// is not given to it.  `LOFT_NO_NATIVE_HAND_OFF_WRITE=1` reads such a hand-off as a read: the
/// constant is admitted and the native fills the one shared copy.
#[must_use]
pub fn native_hand_off_read_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_NATIVE_HAND_OFF_WRITE"))
}

/// @PLN164 C2 (`@FR-R-Place`'s "the buffer IS the place") — a call whose vector result goes
/// into a destination place that already EXISTS, and which no argument of the call reaches, is
/// handed that place as its return buffer, so the result is built where it will live and
/// nothing is copied — **DEFAULT ON**.  Opt OUT with `LOFT_NO_BUFFER_IS_PLACE` (read at PARSE
/// time, BOTH backends): the buffer store, the element-by-element `OpAppendVector` and the free
/// again, and the first bisect step for a wrong, empty or stale vector field after an
/// assignment from a call.
///
/// The buffer stays the VARIABLE the call site mints — only what it holds changes — so the
/// result's deps, B1's adopt and the scope pass's free sweep are untouched.  `(O-Buffer)` says
/// what such a buffer is: not a store of the caller's, never freed, and needing no identity
/// guard, because the result names the destination.
#[must_use]
pub fn buffer_is_the_place_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BUFFER_IS_PLACE"))
}

/// `@FR-R-Place`'s foreign-exit clause — a callee one of whose exits answers a store the caller
/// never owns (a global constant, a parameter, a field of either) is still handed the place, and
/// the call site copies that answer in when it is not the place — **DEFAULT ON**.  Opt OUT with
/// `LOFT_NO_PLACE_FOREIGN_EXIT` (read at PARSE time, BOTH backends): such a callee gets its own
/// buffer store again, filled and copied into the field.
#[must_use]
pub fn place_foreign_exit_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PLACE_FOREIGN_EXIT"))
}

/// @PLN164 C1 step 2 (`@FR-R-InPlaceLiteral`) — a record literal assigned to a vector ELEMENT
/// is written INTO the slot, as the same literal assigned to a FIELD already is, instead of
/// being built in a temporary store and deep-copied there — **DEFAULT ON**.  Opt OUT with
/// `LOFT_NO_ELEMENT_IN_PLACE` (read at PARSE time, BOTH backends): the temp-and-copy again, and
/// the first bisect step for a wrong element, a leak or a double free at `v[i] = S { … }`.
///
/// Admitted only where the place can be re-derived for each field write with no effect the
/// program can see: a repeatable base and an index that is a literal or a bare variable.  A
/// computed index (`v[bump()]`, `v[len(v) - 2]`) keeps the copy, because the receiver is
/// emitted once per field and re-running the index would run its effects once per field too.
#[must_use]
pub fn element_in_place_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ELEMENT_IN_PLACE"))
}

/// `(E-Asgn-Compound)` — an appended record literal whose field expression reads
/// its own container has its field values evaluated BEFORE the element is minted —
/// **DEFAULT ON**.  Opt OUT with `LOFT_NO_APPEND_STAGING` (read at PARSE time, BOTH
/// backends): the values are evaluated between the mint and the finish again, and the first
/// bisect step for a wrong or missing element out of `c += [S { f: g(c) }]`.  The same switch
/// covers the literal's PARTS (loft#1657): a part that hands the destination to a call that
/// may write it is evaluated into a temp against the destination itself, where without it the
/// call is handed the read snapshot and its element is lost (`v += [f(v)]`).
/// And it covers a literal whose calls add to its list by another name: without it each
/// element is written as its own value is known.
#[must_use]
pub fn append_staging_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_APPEND_STAGING"))
}

/// @PLN164 C6 (`@FR-R-InPlaceLiteral`) — a record literal that initialises an EMBEDDED record
/// field of another literal (`Op { paint: Paint { … } }`) is written into that field instead
/// of being built in a store of its own and deep-copied there — **DEFAULT ON**.  Opt OUT with
/// `LOFT_NO_NESTED_IN_PLACE` (read at PARSE time, BOTH backends): the temp-and-copy again, and
/// the first bisect step for a wrong field, a leak or a double free in a record built from a
/// nested literal.  Admitted only where the outer record is FRESH — an appended element or a
/// temporary — so nothing can read the place while the literal is written.
#[must_use]
pub fn nested_in_place_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_NESTED_IN_PLACE"))
}

/// @PLN164 C3 (`@FR-B-Disturb`, `@FR-B-View`) — a container GROWN or REMOVED FROM by a
/// CALLEE, through a parameter the caller handed it, disturbs the caller's place exactly as
/// the same statement written inline does, so a view live across the call materialises and the
/// author is told — **DEFAULT ON**.  Opt OUT with `LOFT_NO_CALLEE_DISTURB` (read at PARSE time,
/// BOTH backends): the per-frame answer again, and the first bisect step for a wrong value read
/// through a view whose container a callee changes.  What it restores is the defect — measured,
/// `e = sc.els[0]?; grow(sc); e.a + e.b` answered `4294967401` where the inline append answers
/// `3`, and a callee's `remove` read the element that shifted in.
#[must_use]
pub fn callee_disturb_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CALLEE_DISTURB"))
}

/// `@FR-H-RefHome` — `LOFT_NO_REF_HOME=1` withholds the analysis of a stored reference whose
/// holder outlives the record it names (`scopes::stored_reference_homes`): no refusal, no move
/// of the home's store, no placement in the holder's store, no copy-out.  The bisect step when a program
/// that compiled before is refused now, or reads a stored reference differently.
#[must_use]
pub fn ref_home_disabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_REF_HOME"))
}

/// `@FR-H-RefSet` — `LOFT_NO_STAGED_REFERENCE=1` stages a `reference<T>` field of a literal as any
/// record field is, a copy of the record the value names (`Parser::stage_reference`): the holder
/// then names a record that ends with the frame.
#[must_use]
pub fn staged_reference_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_STAGED_REFERENCE"))
}

/// @PLN155 phase 2b — which readers DECLINE on `Own::Unknown` instead of keeping the answer
/// they gave when the fail-open still spelled itself `Owned`?
///
/// `LOFT_OWN_DECLINE=<name>[,<name>…]`, opt-in and empty by default, so the shipped path is
/// phase 2a's: every reader disposes of `Unknown` explicitly and disposes of it as `Owned`.
/// Each name flips ONE reader, because each trades something different and the trades are not
/// comparable — a decline is never free, it withholds a decision, and what that costs is the
/// per-reader question phase 2b exists to answer:
///
///   `witness`     — `scopes`' `__ret` witness: `Unknown` is exactly the shape the arm's own
///                   comment hand-compensates for by asking the callee, so declining lets the
///                   inference go rather than adding one.
///   `owned-slot`  — `scopes`' owned-slot set: membership licenses a free downstream, so a
///                   decline WITHHOLDS a free.  The conservative direction, trading a leak.
///   `collection`  — `callref_collection_join_base`: `Unknown` is the sharper trigger for
///                   consulting the DECLARED dep, so declining here means asking the dep only
///                   where the summary genuinely had no answer.
///   `join`        — `Own::join` makes `Unknown` ABSORBING: a `Join` is a witness, and an arm
///                   with no answer can neither supply nor refute one.
///
/// **All four are REFUTED as of 2026-09-08, for three different reasons, and the switch stays
/// because it is what says so.**  Measured as an A/B on ONE binary over the 1412-file corpus:
///
/// | candidate | emit | verdict |
/// |---|---|---|
/// | `witness` | 4 files | **wrong VALUE** on both backends (guard 1335 reads 99 for 81) — the permissive answer is load-bearing for correctness, and the arm's hand-compensation is the mechanism that makes it right |
/// | `owned-slot` | 3 files | every channel unchanged — value, exit and leak, both backends, under `LOFT_STRICT_STORES`.  An emit change with no demonstrated benefit and none demonstrated harm, which is UNVERIFIED rather than safe |
/// | `collection` | none | inert on this corpus |
/// | `join` | none | inert on this corpus |
///
/// ⚠ The A/B has to be run with a WRAPPER per candidate, not with
/// `introspect_diff.sh --env`: that flag applies the environment to BOTH binaries, by design
/// (it exists for "same env, two builds"), so using it for "one build, two envs" makes both
/// sides decline and reports IDENTICAL for every candidate.  Measured — all four read
/// IDENTICAL that way, and two of them move four and three files respectively.
#[must_use]
pub fn own_declines(name: &str) -> bool {
    static SET: OnceLock<Vec<String>> = OnceLock::new();
    SET.get_or_init(|| {
        std::env::var("LOFT_OWN_DECLINE")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    })
    .iter()
    .any(|s| s == name)
}

/// @PLN155 phase 3 — the ladder at the free: `LOFT_OWN_FREE=off|deny` (default `off`).
///
/// The plan's rung: *a free whose licence is proxy-only, with no oracle agreement, is refused
/// and names the binding.*  `deny` adds that requirement to `Scopes::owns_freeable_store` —
/// the proxy and its veto are no longer enough, the oracle must also have DERIVED an owner
/// fact — so the frees phase 0 counted as `proxy-alone` and `no-answer` stop being emitted.
///
/// ⚠ **Slow by construction and gated for that reason.**  It asks the oracle per binding,
/// which recomputes `function_defs` (loft#854's quadratic shape), so it is a measurement
/// switch and not a shipping mode.
#[must_use]
pub fn own_free_deny() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LOFT_OWN_FREE").as_deref() == Ok("deny"))
}

#[must_use]
pub fn join_own_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_JOIN_OWN"))
}

/// @FR-O-Witness — a heap-record local whose assignments MIX ownership (one
/// hands it a store of its own, another a view) releases its stores through an OWNER
/// WITNESS `__own_<name>` that `scopes` maintains per RUN in the IR, by store identity, so
/// both backends translate one fact.  **DEFAULT ON.**  Without it the store such a local
/// minted was released by nobody once a view displaced it (a walker `cur: Node? = a; while
/// … { cur = cur.next }` leaked its copy), and a later copy-bind was written INTO the
/// viewed record on `--native`.
///
/// `LOFT_NO_OWNER_WITNESS` emits the pre-witness form.  Kept for the reason
/// `LOFT_NO_JOIN_OWN` is: the before-half of an A/B on ONE binary, the first bisect step
/// for a wrong answer or a leak in a local that is both copy-bound and view-bound, and what
/// keeps the fuzz gate's leak-channel positive control non-vacuous — the witness closes the
/// `local_source` shape that control leaks on purpose.  One cached env read.
#[must_use]
pub fn owner_witness_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_OWNER_WITNESS"))
}

/// loft#1523 — the pre-`Set` displaced-store free asks the CONTAINER whether the store it is
/// about to release is the container's own.  For a projection right-hand side it can be: `v` was
/// already a view of that container and the statement above re-minted it IN PLACE, which is what
/// every vector literal does (`OpDatabase(__vdb_N)` then `_vec_N = OpGetField(__vdb_N, 0)`).
/// `LOFT_NO_DISPLACED_WITNESS=1` restores the unconditional free and is the first bisect step for
/// a leak or a use-after-free at a projection-bound local.
#[must_use]
pub fn displaced_witness_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_DISPLACED_WITNESS"))
}

/// loft#1522 — the @P378(a) adoption pairing carried to the DISPLACEMENT free: a local that
/// adopted a construction work-ref's store does not release it at a rebind, because the buffer
/// still names it and frees it once at function exit.  `LOFT_NO_BUFFER_VETO=1` emits the
/// unpaired form — the rebind frees the buffer's store — and is the first bisect step for a
/// leak or a wrong value at a nullable literal local reassigned inside a loop.
#[must_use]
pub fn buffer_veto_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BUFFER_VETO"))
}

/// #497 — the reassignment-path adopt-vs-copy fix: a Reference local
/// REASSIGNED from a `!return_adopts_fresh_store()` call deep-copies
/// (parity with the first-Set path) instead of adopting a possibly
/// borrowed store the owned pre-Set free then whole-store-frees.
/// `LOFT_NO_REASSIGN_COPY` preserves the raw path so the fuzz gate's
/// crash-channel positive control stays non-vacuous — the same
/// preservation pattern as `LOFT_NO_JOIN_OWN` above.
#[must_use]
pub fn reassign_copy_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_REASSIGN_COPY"))
}

#[must_use]
pub fn pln25_dn1_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // @PLN25 step f — THE FLIP: the dense/non-null scalar model is now the DEFAULT.
    // A plain scalar is non-null; `τ?` is the only nullable form. The old opt-in envs
    // (`LOFT_PLN25_OPT`/`_DN3`/`_DN1`) are now redundant no-ops. `LOFT_PLN25_OFF` still
    // toggles the model off, but F1b(b)'s stdlib `τ?` overloads collide when `Optional`
    // is a no-op, so the stdlib no longer LOADS gate-OFF — the escape hatch is retired.
    *ON.get_or_init(|| !env_set("LOFT_PLN25_OFF"))
}

/// @PLN25 F2 — the RANGE RECONCILIATION, FLIPPED DEFAULT-ON (2026-07-02): a plain
/// (non-`Optional`) narrow integer is NON-null under DN1, so its usable range is the FULL width
/// (no reserved null sentinel); only an `Optional`-wrapped narrow (`u8?`) reserves the top value
/// as the sentinel. This completes DN1 for the *range* dimension (the `IntegerSpec.not_null`
/// default DN1 had left at `false` for narrow scalars), making `not null` redundant — the
/// prerequisite for retiring it. Rides `pln25_dn1_enabled` like the other @PLN25 gates
/// (`LOFT_PLN25_OFF` opts the whole model out; the interim opt-in `LOFT_PLN25_F2` is now a no-op).
/// Flip prerequisites all landed: the struct-format read-width fix (`ac432914`), the
/// cross-statement `expr_not_null` leak (`edee7ec8`), and the `not null` hint retirement (below).
#[must_use]
pub fn pln25_f2_enabled() -> bool {
    pln25_dn1_enabled()
}

/// `LOFT_UAF_REUSE` (detector b) — at `copy_record`, when the source slot is LIVE
/// (`free=false`) but structurally invalid for the copy's `tp` (a `validate_claims`
/// failure), the slot was freed-then-reused as a different record since the source ref
/// was minted: the stale-REUSED read behind the post-reuse SIGSEGV (#462 @ 3546),
/// caught before the fault. (A same-type reuse slips through, but that wouldn't fault.)
pub fn uaf_reuse_enabled() -> bool {
    static UAF_REUSE: OnceLock<bool> = OnceLock::new();
    *UAF_REUSE.get_or_init(|| env_set("LOFT_UAF_REUSE"))
}

/// `LOFT_UAF_GEN` (detector c) — the SOUND reused detector: a per-slot generation
/// (bumped on free) plus a shadow stack stamping each operand-stack DbRef's gen at push;
/// at consume a shadow-vs-current mismatch is a slot freed-then-reused since the ref was
/// pushed. Catches the reused read that `store_nr` alone cannot — no `DbRef` widening.
pub fn uaf_gen_enabled() -> bool {
    static UAF_GEN: OnceLock<bool> = OnceLock::new();
    *UAF_GEN.get_or_init(|| env_set("LOFT_UAF_GEN"))
}

/// `LOFT_NO_SLOT_REUSE=1` — @PLN118 arc D: never reclaim a freed store slot (always
/// grow). Diagnostic stopgap to test whether a corruption is slot-reuse-while-referenced.
///
/// Implied by [`strict_stores`], which needs the no-reuse guarantee to make its
/// dead-store check exact.
#[must_use]
pub fn no_slot_reuse() -> bool {
    static NR: OnceLock<bool> = OnceLock::new();
    *NR.get_or_init(|| env_set("LOFT_NO_SLOT_REUSE") || strict_stores())
}

/// `LOFT_STORE_LIMIT=<n>` — LOWER the store table's ceiling from 65535 to `n` live stores
/// (`crate::limits` § the store ceiling): a guard proves a leak by crossing the ceiling, and at
/// `n` it crosses after `n` evaluations instead of 65535.  It can only lower it.
#[must_use]
pub fn store_limit() -> u16 {
    static SL: OnceLock<u16> = OnceLock::new();
    *SL.get_or_init(|| {
        std::env::var("LOFT_STORE_LIMIT")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .map_or(u16::MAX, |n| u16::try_from(n).unwrap_or(u16::MAX))
    })
}

/// `LOFT_TRACE_DB=1` — print every record allocation (`OpDatabase`) with the type it
/// allocates and the `DbRef` the target slot held on entry.  Reach for it when a store
/// slot looks like it has two owners: the entry `DbRef` is what says whether an
/// allocation ADOPTED a slot some other variable still names.
///
/// Read once because both backends call it on every struct-typed local's
/// initialisation.  Answered in ONE place so the two backends cannot disagree about
/// what the switch means — the interpreter had it and the native runtime did not,
/// which made the trace silent for exactly the calls that go through a package's
/// shared library (loft#810).
#[must_use]
/// `LOFT_ALLOC_INIT_REF=1` (loft#1085) — restore the pre-fix `OpInitRef`, which
/// ALLOCATED an empty store for a ref local's null-init instead of writing the NULL
/// sentinel `--native` writes.
///
/// The allocating form is what gave a call-site return buffer (`__ref_N`) a real
/// store: the caller then kept and freed it, and so did the callee, whose
/// conditional free cannot tell a caller-supplied buffer from one the runtime
/// handed it (`CallRef`, the cdylib bridge).  The second free released a slot
/// recycled to a live local since — loft#1085's silent overwrite.
///
/// The before-half of a one-binary A/B, and the first bisect step for a wrong
/// answer or a leak around a call-site return buffer.  It also restores the
/// in-place REUSE of that buffer's store across a loop, which was masking the
/// tuple-element leak `tuple_owned_elem_frees` now closes.
pub fn alloc_init_ref() -> bool {
    static AIR: OnceLock<bool> = OnceLock::new();
    *AIR.get_or_init(|| env_set("LOFT_ALLOC_INIT_REF"))
}

/// `LOFT_STORES=warn|error|…` — the store-lifetime report mode, read ONCE.  It is
/// consulted on every allocation and every free (`Stores::database_named`,
/// `Stores::free_named`), and an uncached `getenv` there was ~13 % of an
/// allocation-heavy row's time (@PLN157 § V-e, measured with perf on `smooth`).
#[must_use]
pub fn stores_mode() -> Option<&'static str> {
    static MODE: OnceLock<Option<String>> = OnceLock::new();
    MODE.get_or_init(|| std::env::var("LOFT_STORES").ok())
        .as_deref()
}

pub fn trace_db() -> bool {
    static TD: OnceLock<bool> = OnceLock::new();
    *TD.get_or_init(|| env_set("LOFT_TRACE_DB"))
}

/// `LOFT_STRICT_STORES=1` (@PLN130 F8) — strict store lifetime, for PROBES.
///
/// Turns the two store-lifetime faults from silent-or-advisory into hard errors:
///
/// * **Use after free** — a freed store stays dead for the rest of the run, and any
///   access through a `DbRef` naming it is reported at the access.
/// * **Never freed** — a store still live at exit is reported, by type.
///
/// The exactness comes from implying [`no_slot_reuse`]: a slot that is never recycled
/// cannot be legitimately re-occupied, so `free == true` at an access is unambiguous —
/// no generation stamp, no `DbRef` widening, and no false positives to explain away.
///
/// **Opt-in, and deliberately not for the normal suite.** Never reusing a slot means a
/// long run walks off the end of the `u16` store space, so this is written for small
/// probe programs that exercise one lifetime question each. Under it a probe that would
/// otherwise print a plausible wrong number fails loudly instead.
#[must_use]
#[inline]
pub fn strict_stores() -> bool {
    // A runtime built for production (no `strict-stores` feature) answers a constant, so
    // no store access carries the test: [`strict_store_notice`] says so at exit.
    if !cfg!(feature = "strict-stores") {
        return false;
    }
    // Read on every store access (`Stores::store`), so the cached answer is one
    // relaxed load: 0 = not read yet, 1 = off, 2 = on.
    static SS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    let v = SS.load(std::sync::atomic::Ordering::Relaxed);
    if v == 0 {
        strict_stores_init(&SS)
    } else {
        v == 2
    }
}

#[cold]
fn strict_stores_init(ss: &std::sync::atomic::AtomicU8) -> bool {
    let on = env_set("LOFT_STRICT_STORES");
    ss.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
    on
}

/// Violations recorded by [`strict_stores`] mode, so one run surfaces every site rather
/// than stopping at the first — the same reasoning as `LOFT_DEV_SOFT_HALT`.
static STRICT_VIOLATIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Record where store `slot` was freed. Call only when [`strict_stores`] is on.
pub fn strict_note_free(c: &mut StoreChecks, slot: u16, pc: u32, name: &str) {
    c.strict_free_site.insert(slot, (pc, name.to_string()));
}

/// The recorded free site for `slot`, if any.
#[must_use]
pub fn strict_free_site(c: &StoreChecks, slot: u16) -> Option<(u32, String)> {
    c.strict_free_site.get(&slot).cloned()
}

/// Report an access to a store that was freed. Call only when [`strict_stores`] is on.
///
/// Deliberately COMPILER-DEVELOPER detail, not a user diagnostic: it names the store slot
/// and the three pcs that bound the store's life, because the question this answers is
/// "which emitter produced a reference that outlived its store", and that cannot be
/// answered from the loft source alone. Resolve a pc to a line with `LOFT_LOG=static`.
#[expect(
    clippy::too_many_arguments,
    reason = "one report line, one argument each"
)]
pub fn strict_store_violation(
    checks: &StoreChecks,
    cx: &crate::crash_report::CrashCx,
    store_nr: u16,
    rec: u32,
    pos: u32,
    what: &str,
    type_name: &str,
    created_at: u32,
    last_op_at: u32,
    now_pc: u32,
) {
    let n = STRICT_VIOLATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if n < 200 && crate::fault_log::armed() {
        let (freed_pc, var) = strict_free_site(checks, store_nr).unwrap_or((0, String::new()));
        let var = if var.is_empty() {
            crate::store_trace::freed_variable(cx, freed_pc).unwrap_or_default()
        } else {
            var
        };
        let mut fields = vec![
            ("store", store_nr.to_string()),
            ("access", what.to_string()),
            ("type", type_name.to_string()),
        ];
        if !var.is_empty() {
            fields.push(("var", var.trim_matches('`').to_string()));
        }
        // Generated Rust has no bytecode positions: leave the sites out rather than `pc=0`.
        for (key, pc) in [("created", created_at), ("freed", freed_pc), ("at", now_pc)] {
            if pc != 0 {
                fields.push((key, crate::store_trace::site(cx, pc)));
            }
        }
        crate::fault_log::record("use-after-free", &fields);
    }
    // Cap the output: a stale ref inside a loop reports every iteration, and the first
    // few already name the site.
    if n < 20 {
        let site = strict_free_site(checks, store_nr);
        let freed_pc = site.as_ref().map_or(0, |(pc, _)| *pc);
        // The interpreter's free carries no name: the variable is the one its operand read.
        let who = site.as_ref().map_or_else(
            || "<not recorded>".to_string(),
            |(_, nm)| {
                if nm.is_empty() {
                    crate::store_trace::freed_variable(cx, freed_pc)
                        .unwrap_or_else(|| "<anon>".to_string())
                } else {
                    format!("`{nm}`")
                }
            },
        );
        // The pcs are BYTECODE positions, so they exist on `--interpret` and are all zero
        // under `--native` (generated Rust has no pc). Print them only when they say
        // something — a line of `pc=0, pc=0, pc=0` reads as data and is not.  Each is
        // resolved to its function and source position (`store_trace::site`).
        let spans = created_at | last_op_at | now_pc | freed_pc;
        let where_ = if spans == 0 {
            "  (no bytecode positions — native run; re-run with --interpret for pcs)".to_string()
        } else {
            let at = |pc| crate::store_trace::site(cx, pc);
            let mut w = format!(
                "  created {}\n  freed   {}\n  {what:<7} {}",
                at(created_at),
                at(freed_pc),
                at(now_pc)
            );
            if let Some(x) = crate::store_trace::excerpt(cx, now_pc) {
                w.push('\n');
                w.push_str(&x);
            }
            if last_op_at != 0 {
                use std::fmt::Write as _;
                let _ = write!(w, "\n  last legitimate op at pc={last_op_at}");
            }
            w
        };
        crate::loft_eprintln!(
            "[strict-store] USE AFTER FREE ({what}) store #{store_nr} type={type_name} \
             rec={rec} pos={pos}\n  killed by the free of {who}\n{where_}"
        );
    } else if n == 20 {
        crate::loft_eprintln!("[strict-store] ... further use-after-free reports suppressed");
    }
}

/// loft#2227 — a native grew a record that predates its call, in the argument store it was
/// pinned to: a write into an argument, which no `#native` signature licenses (a loft parameter
/// is read-only).  The answer's copy-out deletes only what the call claimed, so this is the one
/// shape where a record it deletes could still be an argument's: counted as a violation, so a
/// `LOFT_STRICT_STORES` run fails on it rather than freeing silently.
pub fn strict_store_argument_write(store_nr: u16, rec: u32) {
    STRICT_VIOLATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    crate::loft_eprintln!(
        "[strict-store] A NATIVE WROTE INTO ITS ARGUMENT: store #{store_nr} rec={rec}, claimed \
         before the call, was resized by it"
    );
}

/// `LOFT_STRICT_STORES` given to a runtime built without the `strict-stores` feature (an
/// installed one): its never-freed report still runs, its use-after-free test was compiled
/// out — said once, at exit, rather than letting a clean report read as a clean run.
pub fn strict_store_notice() {
    if !cfg!(feature = "strict-stores") && env_set("LOFT_STRICT_STORES") {
        crate::loft_eprintln!(
            "[strict-store] this runtime was built without the per-access check (the \
             `strict-stores` feature): a use after free is not detected — run it from a \
             development build"
        );
    }
}

/// Count `n` never-freed stores as violations, so the exit status covers both halves.
pub fn strict_store_leaks(n: usize) {
    STRICT_VIOLATIONS.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
}

/// How many strict-mode violations were recorded this run.
#[must_use]
pub fn strict_store_violations() -> usize {
    STRICT_VIOLATIONS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Every `BUG (#306)` refusal this process has made — a whole-store free aimed at the
/// eval-stack store, which the allocator refuses so the runtime survives to report it.
///
/// Counted UNCONDITIONALLY, unlike [`strict_store_violations`], because the refusal is
/// not an opt-in instrument: it is the runtime saying a store-ownership invariant was
/// broken, and the guard is the only thing standing between that and the eval stack.
/// It printed to stderr and nothing read it, so a suite could go green through nine of
/// them while the nightly poison gate died of the consequences (loft#920) — the counter
/// is what lets a test harness FAIL on one instead of scrolling past it.
///
/// One relaxed add on a path that must never execute; free when it does not.
static STACK_FREE_REFUSALS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `LOFT_DOUBLE_FREE` — the double-free audit, with the discriminator that makes it mean
/// something.
///
/// `free_named`'s already-free branch is NOT a rare backstop: measured over the corpus it is
/// taken **824 588 times in 264 of 1366 files**, almost all of it the join/conditional-ownership
/// model working as designed — each arm of a value branch emits its free, and the arm that did
/// not mint this pass lands here.  In a loop that is hundreds of hits on a handful of slots.  So
/// a bare count of this branch measures the ownership model, not a defect.
///
/// The discriminator is the free SITE.  `strict_note_free` already records `(pc, name)` per slot;
/// a second free from the SAME pc is that loop, and one from a DIFFERENT pc is two sites both
/// believing they own the store — the shape worth reading.
///
/// ⚠ **What this does NOT catch, and it is the dangerous one.**  A stale free only reaches this
/// branch while the slot is still free.  Once the slot has been REUSED the store is live again,
/// so the second free takes the ORDINARY path and silently releases its new owner's store.
/// `LOFT_STRICT_STORES` is what converts that case into this one, by never recycling a slot.
///
/// ⚠ **The interpreter and the C backend, not rustc-native.**  `Stores::alloc_pc` is zero outside
/// interpretation, so every free on `--native` carries the same pc and the audit would call all
/// of it benign; the report says so rather than printing a clean bill.  The C runtime keeps the
/// census by the loft frame and line of each free instead (`-DLOFT_DOUBLE_FREE`, loft_rt.h), and
/// adds the freed slots a stale reference made again.
#[must_use]
pub fn double_free_audit() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_DOUBLE_FREE"))
}

/// `LOFT_TEMP_NULL_RESET_FREES=1` — a compiler temporary's null reset frees the store it
/// displaces, as it did before (`bind_lowering::re_bind`): the re-free the store records
/// must then report.
#[must_use]
pub fn temp_null_reset_frees() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TEMP_NULL_RESET_FREES"))
}

/// `LOFT_HOST_LETGO_FREES=1` — `(R-HostStore)`'s result let-go after an adoption is a plain
/// `= null` again (`host_result::adopt_and_release`), which frees the host store: the use
/// after end the store records must then report.
#[must_use]
pub fn host_letgo_frees() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_HOST_LETGO_FREES"))
}

/// `LOFT_NO_HOST_NODE_STORE=1` — `(R-HostStore)`'s result clause hands a call inside an answered
/// literal the caller's buffer again, not the literal's own store (`host_result::place`): with
/// no result bound before the literal each child claims a store of its own, the field copies it
/// and the let-go leaves it with no owner — the leak the store records must then report
/// (@PLN236 P2-D1).
#[must_use]
pub fn host_node_store_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_HOST_NODE_STORE"))
}

/// `LOFT_NO_FKEEP_REBUILD_DETACH=1` — a rebuild that releases the record it overwrites leaves the
/// rebound fn-ref's `__fkeep_N` snapshot naming that record (`scan_set`): its post-build check
/// releases the record a second time.
#[must_use]
pub fn fkeep_rebuild_detach() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FKEEP_REBUILD_DETACH"))
}

/// `LOFT_NO_VIEW_TEMP_TRANSITION_GUARD=1` — a local's displaced free at a rebind also releases a
/// store a frame temporary owns (the literal backing or call buffer another assignment viewed),
/// as it did before (`scan_set`): the temporary then frees it again.
#[must_use]
pub fn view_temp_transition_guard() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_VIEW_TEMP_TRANSITION_GUARD"))
}

/// `LOFT_NO_GUARDED_FREE_RESET=1` — the interpreter leaves a variable a guarded free released
/// naming its freed slot (`OpFreeRefIfDistinct` in `state/codegen.rs`), where C resets it.
#[must_use]
pub fn guarded_free_reset_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_GUARDED_FREE_RESET"))
}

/// `LOFT_NO_ELEMENT_VIEW_ABSENT=1` — a return copy of a record local that views a collection's
/// element reads it present, as it did before (`record_local_may_be_absent`): a constant index
/// past the end answered a default record from a `-> S?`.
#[must_use]
pub fn element_view_present() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_ELEMENT_VIEW_ABSENT"))
}

/// `LOFT_ARM_FREES_PARAM_DEPS=1` — a vector arm delivered into the return buffer frees a
/// PARAMETER its local depends on, as it did before (`materialize_vector_arms_collect`): the
/// caller's store, freed again by the caller.
#[must_use]
pub fn arm_frees_param_deps() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_ARM_FREES_PARAM_DEPS"))
}

/// `LOFT_NO_MOVE_PER_BINDING=1` — loft#2594's move counts every bind of a NAME, as before
/// loft#2688: a loop body's literal whose name is bound again after the loop (another binding)
/// was moved into the loop's binding, which the later bind typed as a view, and each pass's
/// record leaked.
/// P3-D17 — a once-bound local a `&` links takes its literal's store by move
/// (`literal_moves_in`); `LOFT_NO_LINKED_LITERAL_MOVE=1` pairs it with the buffer again, whose
/// guarded free then releases the store a write through the link already released.
#[must_use]
pub fn linked_literal_move() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LINKED_LITERAL_MOVE"))
}

#[must_use]
pub fn move_per_binding() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_MOVE_PER_BINDING"))
}

/// `LOFT_NO_WITNESS_DELIVERED_MOVE=1` — a witnessed local that adopts the store a call delivers
/// (`x = id(P { … })`, the callee handing its literal argument back) leaves the literal's buffer
/// its exit free, as before loft#2689: the witness took the store too, and both released it.
#[must_use]
pub fn witness_delivered_move() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_WITNESS_DELIVERED_MOVE"))
}

/// `LOFT_NO_SPLIT_JOIN_STATEMENT_SCOPE=1` — a join written out per arm that starts a NEW binding
/// of a name whose earlier binding has ended is recorded for the rescan's rewrite and declared by
/// its arms again, as before loft#2687: the rescan split the name inside each arm, and the read
/// after the statement found a released store (null on the interpreter, a crash natively).
#[must_use]
pub fn split_join_statement_scope() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SPLIT_JOIN_STATEMENT_SCOPE"))
}

/// `LOFT_NO_RESERVED_FIRST_LIFT=1` — a record local's first bind from a value branch, made after
/// a dependent's bind reserved its slot (a `??` on one of its fields), is written out per arm as
/// a reassignment again: each projection arm then binds a VIEW the program writes through, where
/// `@FR-B-Copy` gives the binding a copy.
#[must_use]
pub fn reserved_first_lift() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RESERVED_FIRST_LIFT"))
}

/// `LOFT_NO_DELIVERED_EVERY_RETURN=1` — a callee whose TAIL hands its parameter back counts as
/// delivering the construction it was handed even where an earlier `return` answers a record of
/// its own, as before loft#2674.
#[must_use]
pub fn delivered_every_return() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_DELIVERED_EVERY_RETURN"))
}

/// `LOFT_NO_DELIVERED_FIRST_ADOPT=1` — a first bind of a call that delivers its construction
/// hoists the construction out and copies the answer, as before loft#2674, while the
/// construction's buffer is still paired with the binding as its adopter: the buffer leaks.
#[must_use]
pub fn delivered_first_adopt() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_DELIVERED_FIRST_ADOPT"))
}

/// `LOFT_NO_SELF_COPY_GUARD=1` — a return copied into a buffer that pass 1 renamed onto a local
/// the body assigns copies even where the source IS that buffer, as before loft#2673: the
/// re-mint clears the record and the copy reads the cleared record back.
#[must_use]
pub fn self_copy_guard() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SELF_COPY_GUARD"))
}

/// `LOFT_NO_NCC_ENTRY_GUARD=1` — a `??` hoist promoted onto the return buffer takes the plain
/// transition free at its rebind again, as before loft#2673: it releases the store the caller
/// handed in, which the caller frees a second time.
#[must_use]
pub fn ncc_entry_guard() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_NCC_ENTRY_GUARD"))
}

/// `LOFT_NO_JOIN_RETURN_BACKINGS=1` — a join return keeps, as before loft#2671, the stores a
/// source that owns nothing views (`node = if c { f(n) } else { n }`, answered on one arm of
/// `if r != null { r! } else { node }`), and keys a buffer's free on that source rather than
/// on the value returned: the run answering the other arm leaks them, or frees the answer.
#[must_use]
pub fn join_return_backings() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_JOIN_RETURN_BACKINGS"))
}

/// `LOFT_NO_VIEW_TEMP_SCOPE_END_GUARD=1` — a joined local's scope-end free
/// (`OpFreeRefIfDistinct(v, witness)`) runs while `v` still names the backing an earlier bind
/// viewed, which the backing frees too.
#[must_use]
pub fn view_temp_scope_end_guard() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_VIEW_TEMP_SCOPE_END_GUARD"))
}

/// `LOFT_NO_LOOP_BUFFER_CAPTURE_BORROWS=1` — a staying record keeps owning a capture the loop
/// reassigns from a call buffer the frame releases (`capture_adoption`): its cascade and the
/// frame's buffer release free the same store.
#[must_use]
pub fn loop_buffer_capture_borrows() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LOOP_BUFFER_CAPTURE_BORROWS"))
}

/// `LOFT_NO_CAPTURED_VIEW_BORROWS=1` — a closure over a view the loop binds again (a loop
/// variable, a field projection) adopts the viewed store, and where the build is conditional
/// the frame releases a view it does not own: the store is freed twice (loft#2835).
#[must_use]
pub fn captured_view_borrows() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPTURED_VIEW_BORROWS"))
}

/// `LOFT_NO_PASS_CAPTURE_RECORD=1` — a closure record slot that guards a capture the loop binds
/// to a store of its own each pass is not cleared where the pass ends, so a record built in an
/// earlier pass keeps every later pass's copy from its release: each leaks (loft#2835).
#[must_use]
pub fn pass_capture_record() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PASS_CAPTURE_RECORD"))
}

/// `LOFT_NO_FDISP_KEEP_TEMP=1` — a rebind's displaced fn-ref snapshot (`__fdisp_N = f`) counts as
/// reading `f` as a value when confinement is asked after the scope pass (`closure_keep`), so
/// the two readings disagree and a capture is released by the frame and by the record.
#[must_use]
pub fn fdisp_keep_temp() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FDISP_KEEP_TEMP"))
}

/// `LOFT_NO_RECORD_RELEASE_DETACH=1` — a closure record's release leaves a frame local that
/// still names an owned capture's store in place (`capture_adoption`): the local's own release
/// then frees what the record's cascade just freed.
#[must_use]
pub fn record_release_detach() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RECORD_RELEASE_DETACH"))
}

/// `LOFT_NO_STAYING_RECORD_TAKES_BACKING=1` — a frame backing whose store a staying closure
/// record's capture slot still holds after the loop that rebuilt it keeps that store
/// (`rebound_captures`): the frame frees it and the record's cascade frees it again.
#[must_use]
pub fn staying_record_takes_backing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_STAYING_RECORD_TAKES_BACKING"))
}

/// `LOFT_NO_CONFINED_RECORD_STAND_DOWN=1` — in a frame whose fn-refs are released by store
/// identity (`closure_keep`), a pass-scoped fn-ref releases its pass-confined record at the pass
/// end without asking whether that record's own local, which the frame frees at its end, still
/// names it: the record is freed twice.
#[must_use]
pub fn confined_record_stand_down() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CONFINED_RECORD_STAND_DOWN"))
}

/// `LOFT_NO_ROTATED_CAPTURE_LEFT_TO_BUFFERS=1` — a capture the frame rotates through its call
/// buffers (`OpPutRef(__ref_N, c)`) is still released by the rebound-capture let-go points as if
/// its record owned it, though the record borrows it: a rebuild frees a store a buffer still
/// holds, and the next call reads it (the C backend reports it; `rebound_captures`).
#[must_use]
pub fn rotated_capture_left_to_buffers() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ROTATED_CAPTURE_LEFT_TO_BUFFERS"))
}

/// `LOFT_NO_CALL_BUFFER_REBIND_DETACH=1` — a vector local rebound in a loop from a call
/// (`a = f(…)`, delivered into the hidden buffer `__ref_N`) refills that buffer in place while a
/// closure record built earlier holds its store (`rebound_captures`, `capture_adoption`): the
/// record answers the new value instead of its build-time one.
#[must_use]
pub fn call_buffer_rebind_detach() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CALL_BUFFER_REBIND_DETACH"))
}

/// `LOFT_NO_PLAIN_REBIND_KEEP=1` — a fn-ref bound to one closure record and re-bound to a lambda
/// that captures nothing is not decided by store identity (`closure_keep`): the frame takes the
/// record as leaving with the fn-ref whatever it holds, and a re-bound run leaks the record and
/// its captures.
#[must_use]
pub fn plain_rebind_keep() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PLAIN_REBIND_KEEP"))
}

/// `LOFT_NO_SNAPSHOT_KEEPS_REFILL=1` — a closure record rebuilt through a snapshot (a capture
/// type with a drop hook) keeps an old slot naming the store its new fill names: the snapshot's
/// cascade then releases the capture the rebuilt record holds again (`vectors.rs`).
#[must_use]
pub fn snapshot_keeps_refill() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SNAPSHOT_KEEPS_REFILL"))
}

/// `LOFT_NO_DISPLACED_OWNER_RELEASE=1` — a closure that the frame displaces from a struct's field
/// leaves behind the store its owner slot holds (`scopes::displaced_owner`).
#[must_use]
pub fn displaced_owner_release_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_DISPLACED_OWNER_RELEASE"))
}

/// `LOFT_NO_SHARED_OWNER_SLOTS=1` — the record that the closures of one function field share has no
/// owner slots (`Parser::add_capture_owner_slots`), and the scope pass takes any record for one that
/// has them (`scopes::displaced_owner`).
#[must_use]
pub fn shared_owner_slots_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_SHARED_OWNER_SLOTS"))
}

/// `LOFT_NO_STAYER_WITNESS=1` — a build in a struct that stays in the frame takes the captured
/// store from the local's witness, though its record only borrows it (`scopes::scan`).
#[must_use]
pub fn stayer_witness_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_STAYER_WITNESS"))
}

/// `LOFT_NO_BLOCK_END_RELEASE=1` — a write of a field leaves behind what the displaced closure took
/// over where the captured local's block ended (`scopes::displaced_owner`).
#[must_use]
pub fn block_end_release_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_BLOCK_END_RELEASE"))
}

/// `LOFT_NO_RECORD_SNAPSHOT_RELEASES=1` — a closure build releases a displaced capture slot
/// itself unless that CAPTURE's type owns a droppable (`vectors.rs`), though the displaced
/// record's snapshot releases every slot once the record owns one: a second free.
#[must_use]
pub fn record_snapshot_releases() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RECORD_SNAPSHOT_RELEASES"))
}

/// `LOFT_NO_ARM_WRITTEN_JOIN=1` — a value branch written out per arm is not read as a join of
/// its arms' stores (`capture_builds`): a record built after it keeps the last arm's backing
/// only, and the frame also frees the other arm's store the record may hold.
#[must_use]
pub fn arm_written_join() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ARM_WRITTEN_JOIN"))
}

/// `LOFT_NO_PASS_END_BACKING_DETACH=1` — a loop pass's record released at the pass end leaves
/// the frame backing that names its captured store in place (`closure_keep_pass_end`): the
/// backing's own release then frees that store again.
#[must_use]
pub fn pass_end_backing_detach() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PASS_END_BACKING_DETACH"))
}

/// `LOFT_NO_PASS_END_CAPTURE_LET_GO=1` — a loop pass's record released at the pass end takes
/// along what it captured from outside the loop, which the frame or a later pass's record still
/// holds (`closure_keep_pass_end`, `@FR-L-CapOwn`).
#[must_use]
pub fn pass_end_capture_let_go() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PASS_END_CAPTURE_LET_GO"))
}

/// `LOFT_NO_CAPTURED_FN_CONDITIONAL_RELEASE=1` — a closure captured by one that is built on some
/// paths only is released by no one on the others (`@FR-L-CapOwn`).
#[must_use]
pub fn captured_fn_conditional_release() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPTURED_FN_CONDITIONAL_RELEASE"))
}

/// `LOFT_NO_HELD_ANSWER_IN_PLACE=1` — of two closures sharing a store, a function that holds its
/// answer in a local first (`r = if d { g } else { h }; r`) has no owner to name (`@FR-L-CapOne`).
#[must_use]
pub fn held_answer_in_place() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_HELD_ANSWER_IN_PLACE"))
}

/// `LOFT_NO_GIVEN_ANSWER_REFUSAL=1` accepts a function that answers a given closure at one exit and
/// its own at another, and one that hands a given closure back as a function value; a call through a
/// function value is then not read as answering a closure of the caller's own (`@FR-L-CapOwn`).
pub fn given_answer_refusal_off() -> bool {
    crate::env_once!(env_set("LOFT_NO_GIVEN_ANSWER_REFUSAL"))
}

/// `LOFT_NO_MOVED_ARM_STORE=1` — a local that takes a `??` leaves the literal in the arm beside it to
/// that literal's own buffer, and still borrows from the temps it took (`@FR-H-Move`).
pub fn moved_arm_store_off() -> bool {
    crate::env_once!(env_set("LOFT_NO_MOVED_ARM_STORE"))
}

/// `LOFT_NO_HAND_BACK_NAME=1` — a call at an exit that may hand back a closure the frame names keeps
/// no name for its answer, and the frame's release of that closure frees it (`@FR-L-CapOwn`).
#[must_use]
pub fn hand_back_name_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_HAND_BACK_NAME"))
}

/// `LOFT_NO_LOOP_BUILD_SNAPSHOT=1` — a vector built in a buffer of its own inside a loop reads the
/// local it replaces after the buffer is emptied (`@FR-O-Detach`).
#[must_use]
pub fn loop_build_snapshot() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LOOP_BUILD_SNAPSHOT"))
}

/// `LOFT_NO_REPEAT_COUNT_STAGING=1` — the count of `[x; n]`, evaluated ahead of a list that is
/// written from what it held, is taken for a `return` (`@FR-E-Asgn-Compound`).
#[must_use]
pub fn repeat_count_is_a_statement() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_REPEAT_COUNT_STAGING"))
}

/// `LOFT_NO_GUARDED_HOLDER_PLACE=1` — a list in a variant's record or a tuple member's record is no
/// place of its own, so one written from what it held reads it after the clear
/// (`@FR-E-Asgn-Compound`).
#[must_use]
pub fn guarded_holder_unnamed() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_GUARDED_HOLDER_PLACE"))
}

/// `LOFT_NO_RECORD_TESTS_DECIDED=1` — a release that asks whether a closure record was built asks it
/// on every run, also where the text gives the answer (`@FR-L-CapOwn`).
#[must_use]
pub fn record_tests_decided() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_RECORD_TESTS_DECIDED"))
}

/// `@FR-B-Scope` (loft#2961) — a fn local bound in one loop and again after it is a variable
/// apart for each.  `LOFT_NO_LOOP_FN_NAMES=1` keeps the name one variable.
#[must_use]
pub fn loop_fn_names() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_LOOP_FN_NAMES").is_some())
}

/// `@FR-B-Scope` (loft#3017) — a name a closure captured, or that held a closure, is a variable
/// apart where it is bound again after its block.  `LOFT_NO_REBOUND_NAMES=1` lets the later bind
/// take over the ended binding's variable, as where no closure is near.
#[must_use]
pub fn rebound_names() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_REBOUND_NAMES").is_some())
}

/// `@FR-B-Scope` with `@FR-H-Drop`'s scope-end clause — a local whose type runs a hook, bound in one
/// block and again after it, is a variable apart for each, released at its own block's end.
/// `LOFT_NO_BLOCK_HOOK_NAMES=1` keeps the name one variable.
#[must_use]
pub fn block_hook_names() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_BLOCK_HOOK_NAMES").is_some())
}

/// `@FR-O-Complete` (loft#3040) — a local split off by [`block_hook_names`] views what its own binds
/// view, also a bind that is not the name's last, and one that reads a view of the owner.
/// `LOFT_NO_BLOCK_HOOK_VIEWS=1` asks only the last bind's type.
#[must_use]
pub fn block_hook_views() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_BLOCK_HOOK_VIEWS").is_some())
}

/// `LOFT_NO_CAPTURED_CLOSURE_COPY=1` — a closure built in a loop shares the record of a closure it
/// captures instead of taking a copy (`capture_copy`, `@FR-L-CapOwn`).
#[must_use]
pub fn captured_closure_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPTURED_CLOSURE_COPY"))
}

/// `LOFT_NO_BUILT_RECORD_LEAVES=1` — an exit's sweep asks the frame's fn-refs who keeps the record
/// of the closure the returned value builds (`free_vars::built_records`, `@FR-L-CapKeep`).
#[must_use]
pub fn built_record_leaves_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_BUILT_RECORD_LEAVES"))
}

/// `LOFT_NO_CAPTURED_LOCAL_COPY=1` — a captured local rebound from a whole local names that local's
/// record instead of copying it (`bind_lowering::captured_whole_copy`, `@FR-B-Copy`, loft#3010).
/// `LOFT_NO_OWNER_WITNESS=1` says so too: it shows the pointer form the witness releases.
#[must_use]
pub fn captured_local_copy_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_CAPTURED_LOCAL_COPY") || !owner_witness_enabled())
}

/// `LOFT_NO_LOOP_CAPTURE_COPY=1` — a closure built in a loop and kept past its pass shares the
/// outer values it captures instead of owning a copy (`loop_captures`, `@FR-L-CapOwn`, loft#3010).
/// The two switches of the witness say so too: they show the shared store it releases.
#[must_use]
pub fn loop_capture_copy_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| {
        env_set("LOFT_NO_LOOP_CAPTURE_COPY") || !kept_capture_witness() || !owner_witness_enabled()
    })
}

/// `LOFT_NO_PASS_HANDOVER=1` — the frame keeps its names for the vector and the record a pass of
/// a loop gave to a struct's closure (`pass_handover`, `@FR-L-CapOwn`).
#[must_use]
pub fn pass_handover_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_PASS_HANDOVER"))
}

/// `LOFT_NO_ONE_CAPTURED_BACKING=1` — a vector local captured in a loop keeps a backing per
/// literal it is bound to (`capture_home`, `@FR-L-CapOwn`).
#[must_use]
pub fn captured_vector_one_backing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ONE_CAPTURED_BACKING"))
}

/// `LOFT_NO_CAPTURE_OUTLIVES_BLOCK=1` — a value the closures of two structs share ends with the
/// block that made it, whatever the structs outlive (`capture_home`, `@FR-L-CapOwn`).
#[must_use]
pub fn shared_capture_outlives_block() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPTURE_OUTLIVES_BLOCK"))
}

/// `LOFT_NO_CAPTURED_COPY_BACKING=1` — a captured vector copied out of a container the body then
/// changes is copied into a buffer the local does not name, not into a backing of its own
/// (`capture_views`, `@FR-L-CapOwn`).
#[must_use]
pub fn captured_copy_backing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPTURED_COPY_BACKING"))
}

/// `LOFT_NO_LOOP_RETURN_KEEPS_CAPTURES=1` — a `return` inside a loop releases the stores the
/// closure it answers captured (`leaving_exit`, `@FR-L-CapOwn`).
#[must_use]
pub fn loop_return_keeps_captures() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LOOP_RETURN_KEEPS_CAPTURES"))
}

/// `LOFT_NO_NULL_ARM_RELEASE=1` — an arm that is `null`, written into a compiler temporary in a
/// loop, leaves the store an earlier pass put there to nobody
/// (`scopes::arm_lift::release_ahead_of_null_arms`, `@FR-O-Complete`).
#[must_use]
pub fn null_arm_leaves_temp() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_NULL_ARM_RELEASE"))
}

/// `LOFT_NO_PASS_END_VIEW_RESET=1` — a fn-ref that holds nothing after a loop pass leaves its views
/// `__kept_N` on the record it held (`closure_keep_pass_end`): the next hand-over reads a record
/// the pass released (`@FR-L-CapKeep`).
#[must_use]
pub fn pass_end_view_reset() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PASS_END_VIEW_RESET"))
}

/// `LOFT_NO_PASS_END_OWNER_GIVE_BACK=1` — a loop pass's record released at the pass end keeps
/// the store its OWNER slot adopted even where the capture's local still names it
/// (`closure_keep_pass_end`): the record's cascade frees the store the local goes on reading,
/// and the next pass reads freed memory (`@FR-L-CapKeep`).
#[must_use]
pub fn pass_end_owner_give_back() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_PASS_END_OWNER_GIVE_BACK"))
}

/// `LOFT_NO_KEPT_RECORD_HANDOVER=1` — a record a fn-ref keeps from an earlier pass keeps the
/// store its OWNER slot adopted when that fn-ref is rebound to the newer record viewing the same
/// store (`closure_keep_rebind`): the displaced record's cascade frees what the new one goes on
/// reading (`@FR-L-CapKeep`, a closure stashed on two passes with no rebind between).
#[must_use]
pub fn kept_record_handover() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_KEPT_RECORD_HANDOVER"))
}

/// `LOFT_NO_KEPT_CAPTURE_WITNESS=1` — a local captured by a closure record that a fn-ref can
/// keep from one loop pass to the next, and never rebound, keeps the capture slot as its owner:
/// two records kept at once then both own one store and each frees it (`@FR-L-CapKeep`).
#[must_use]
pub fn kept_capture_witness() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_KEPT_CAPTURE_WITNESS"))
}

/// `LOFT_NO_CAPTURED_BIND_COPY=1` — a captured local bound to a call's answer after an early null
/// keeps the plain bind (`bind_lowering::captured_call_arm`): `k = part(x)` leaves `k` in `x`'s
/// store, and the closure record and `x`'s owner both free it (`@FR-B-Copy`, `@FR-L-CapHeap`).
#[must_use]
pub fn captured_bind_copy_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_CAPTURED_BIND_COPY"))
}

/// `LOFT_NO_UNWRAPPED_MEMBER_COPY=1` — a record read through `!`, `?` or `??` and put into a tuple
/// (`t.0 = v[0]!`) is taken for a value the expression built and not copied: the tuple and the
/// source both release it (`Parser::an_arm_answers`, `@FR-T-Cons`).
#[must_use]
pub fn unwrapped_member_aliased() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_UNWRAPPED_MEMBER_COPY"))
}

/// `LOFT_NO_TUPLE_NAME_PLACE=1` — a name destructured from a tuple, or bound by a tuple pattern,
/// does not count as a view of the tuple it came from: a write of the tuple's member releases the
/// record under it (`scopes::view_walk`, `@FR-B-Copy`).
#[must_use]
pub fn tuple_name_unread() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_TUPLE_NAME_PLACE"))
}

/// `LOFT_NO_PLACE_REBIND_ENDS=1` — a view into a record local survives the local's rebind to a
/// place (`x = mk(); k = x.sub[0]!; x = o.sub[0]; k.n`), and reads the record the rebind released
/// (`scopes::view_walk::released_by_place`, `@FR-B-Disturb`).
#[must_use]
pub fn place_rebind_ends_nothing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_PLACE_REBIND_ENDS"))
}

/// `LOFT_NO_INNER_STORE_COPY=1` — a plain bind of a variable declared outside a block stays a
/// view of a store that ends with the block, and reads whatever lies there next
/// (`scopes::view_walk::end_inner_stores`, `@FR-B-Copy`).
#[must_use]
pub fn inner_store_view_kept() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_INNER_STORE_COPY"))
}

/// `LOFT_NO_CAPTOR_LEAVER=1` — a capture two closures of one fn-ref share keeps the last one built
/// as its only owner where the fn-ref leaves inside a closure that captured it, or a name given
/// either closure is what leaves (`capture_adoption::group_leaver_is_per_run`): on the run that
/// kept the other closure the frame frees the capture the returned one goes on reading
/// (`@FR-L-CapOne`).
#[must_use]
pub fn captor_leaver_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_CAPTOR_LEAVER"))
}

/// `LOFT_NO_TUPLE_HELD_ONCE=1` — a tuple read off a record that a call answers (`made(4).t`) reads each
/// member out of a call of its own (`Parser::tuple_value_held_once`, `@FR-E-Once`).
#[must_use]
pub fn tuple_base_repeats() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_TUPLE_HELD_ONCE"))
}

/// `LOFT_NO_WRITTEN_TUPLE_MEMBER=1` — a tuple a call answers keeps its record type as a member of a
/// tuple literal and as an element of a list no type is declared for (loft#3379).
#[must_use]
pub fn boxed_member_kept() -> bool {
    crate::env_once!(env_set("LOFT_NO_WRITTEN_TUPLE_MEMBER"))
}

/// `LOFT_NO_TUPLE_CHOICE_COPY=1` — a plain bind takes the tuple a branch, a block, a `!` or a `??`
/// answers as it is, its members shared with the place that answered (loft#3341).
#[must_use]
pub fn tuple_choice_shared() -> bool {
    crate::env_once!(env_set("LOFT_NO_TUPLE_CHOICE_COPY"))
}

/// `LOFT_NO_MIXED_NAME_RELEASE=1` — a fn local that holds a closure of its frame on one run and a
/// call's on another is not released where a return released the frame's closure
/// (`scopes::free_vars`, `@FR-L-CapKeep`), and arms that answer such a name share one exit
/// (`scopes::held_answer`): the call's closure leaks on its run.
#[must_use]
pub fn mixed_name_release_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_MIXED_NAME_RELEASE"))
}

/// `LOFT_NO_STAYING_JOIN_CAPTURE_BORROWS=1` — a record that stays in its frame keeps owning a
/// join-bound capture reassigned after the build (`capture_adoption`): its cascade and the
/// frame's arm release free the same store.
#[must_use]
pub fn staying_join_capture_borrows() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_STAYING_JOIN_CAPTURE_BORROWS"))
}

/// `LOFT_NO_EVERY_BUILD_BACKING=1` — only the backing a capture named at its LAST build is
/// handed to a record (`capture_builds`): the frame also frees the backing an earlier build's
/// record adopted.
#[must_use]
pub fn every_build_backing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_EVERY_BUILD_BACKING"))
}

/// `LOFT_NO_NULL_SLOT_GENERATION=1` — every build's null-slot step counts as an assignment of
/// the captured local (`capture_builds`), so two builds over one null local never group and
/// both records own the one store.
#[must_use]
pub fn null_slot_generation() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_NULL_SLOT_GENERATION"))
}

/// `LOFT_NO_BORROWED_DISPLACED_STRIP=1` — a closure record that borrows a capture keeps the
/// displaced release its build was given at parse time (`capture_adoption`): its rebuild frees
/// the store the frame already freed.
#[must_use]
pub fn borrowed_displaced_strip() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BORROWED_DISPLACED_STRIP"))
}

/// `LOFT_NO_FIELD_WRITE_RELEASE=1` — a capturing lambda written into a fn field binds no
/// `___oldrec` for the record it replaces, so nothing releases what that record owned
/// (`parser::closures`, loft#2884).
#[must_use]
pub fn field_write_release() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FIELD_WRITE_RELEASE"))
}

/// `@FR-L-CapOwn` — a fn field's reset compares the record it displaces with the
/// frame's own builds of its type, by identity, and leaves an own build's captures to the
/// frame.  A build in a field of a struct the frame hands to a call is left out of that
/// comparison: the callee may have freed the record and minted another at its place.
/// `LOFT_NO_HANDED_BUILD_IDENTITY=1` compares them all, and the callee's captures leak.
#[must_use]
pub fn handed_build_identity() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_HANDED_BUILD_IDENTITY").is_some())
}

/// `@FR-L-CapOwn` — does a frame that hands a struct it returns (or was handed) to a
/// call keep the stores its fn-field closure captured, and at their release hand each to the
/// `<capture>#exit` slot of the record the field holds then?  `LOFT_NO_EXIT_CAPTURE_HANDOVER=1`
/// lets the record built in the field adopt them: a callee that writes the field again frees a
/// store the frame still reads.
#[must_use]
pub fn exit_capture_handover() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_EXIT_CAPTURE_HANDOVER").is_some())
}

/// `@FR-L-CapOwn` — does a fn field's union closure record give each frame that
/// writes a lambda into the field slots of its own?  `LOFT_NO_FRAME_CAPTURE_SLOTS=1` shares a
/// slot by name across frames: one frame's borrow verdict then holds for every frame, and a
/// local the other frame owns leaks or is read after its release.
#[must_use]
pub fn frame_capture_slots() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_FRAME_CAPTURE_SLOTS").is_some())
}

/// `@FR-L-CapOwn` — does a closure record built in a fn field of a struct the frame
/// hands to a call BORROW its captures?  `LOFT_NO_HANDED_HOST_BORROW=1` lets it adopt them: the
/// callee that writes the field again then frees a store the frame still reads.
#[must_use]
pub fn handed_host_borrows() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_HANDED_HOST_BORROW").is_some())
}

/// `@FR-H-Drop` — `LOFT_NO_ANSWER_HOLDER=1` holds no list a call answers as an owner while a part of
/// it is read (`f()[0]!.l`): its records run no hook, and one a choice answers is released as the part.
#[must_use]
pub fn answer_holder_enabled() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_ANSWER_HOLDER").is_some())
}

/// `@FR-H-Drop` — `LOFT_NO_COMP_SOURCE_SCOPE=1` leaves the walk of a comprehension over a value no
/// name holds in the block around it, whose end then runs the value's hooks (loft#3301).
#[must_use]
pub fn comp_source_scope_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_COMP_SOURCE_SCOPE").is_some())
}

/// `@FR-L-CapOwn` — `LOFT_NO_BUILT_RECORDS_ONLY=1` lets a closure-record local nothing builds count
/// as a closure of its type that is in no staying struct: the type then keeps the release of its
/// captures, and the frame releases them again.
#[must_use]
pub fn built_records_only_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_BUILT_RECORDS_ONLY").is_some())
}

/// `LOFT_NO_FRAME_HOST_BORROW=1` — a closure record built in a field of a struct that stays in
/// the frame adopts what it captured, unless the frame hands the struct to a call
/// (`scopes::capture_adoption::handed_host_records`, loft#2961): the struct's end and the frame
/// each release the capture.
#[must_use]
pub fn frame_host_borrows() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_FRAME_HOST_BORROW").is_some())
}

/// `LOFT_NO_STAYING_BORROWS_BESIDE_OWN=1` — a closure record in a struct that stays in the frame
/// borrows what outlives it only where all it captured does
/// (`scopes::capture_adoption::borrowed_beside_its_own`, loft#3365): beside a value of the pass, each
/// pass's record releases it as well.
#[must_use]
pub fn staying_borrows_beside_own() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_STAYING_BORROWS_BESIDE_OWN").is_some())
}

/// `LOFT_NO_CALL_ENDS_ARGUMENT=1` — a closure written as an argument in a loop that gives one of
/// its captures a new value adopts what it captured, though the call was the last to use it
/// (`scopes::closure_keep::records_ended_by_call`, loft#3079): a store is left behind per pass.
#[must_use]
pub fn call_ends_argument() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_CALL_ENDS_ARGUMENT").is_some())
}

/// `LOFT_NO_BACKING_PER_RECORD=1` — which of a captured local's buffers a closure record takes over
/// is read per local, not per record (`scopes::capture_builds::backs_an_adopted_capture`,
/// loft#3079): a buffer only borrowed is released by nobody, and one a closure from before a loop
/// holds is released by the frame as well.
#[must_use]
pub fn backing_per_record() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_BACKING_PER_RECORD").is_some())
}

/// `LOFT_NO_DELIVERED_RECORD_BY_VALUE=1` — a function that returns a closure keeps the last closure
/// record it built as if that one left, whichever its `return` names (`scopes::get_free_vars`):
/// one passed to a call after the returned one was built is released by nobody.
#[must_use]
pub fn delivered_record_by_value() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_DELIVERED_RECORD_BY_VALUE").is_some())
}

/// `LOFT_NO_LAMBDA_INSTANCE_COPY=1` — a generic lambda's instance answers a view of a capture
/// or a parameter as it is, which its signature reads as a store the call made: the caller
/// adopts the captured store, and it is freed twice (`parser::generics`, loft#2883, loft#2947).
/// An instance with a return buffer answers its own store instead of the buffer.
#[must_use]
pub fn lambda_instance_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LAMBDA_INSTANCE_COPY"))
}

/// `LOFT_NO_HELD_FN_SKIP_FREE=1` — a closure record's cascade releases a captured fn-ref's record
/// through `__held_fn` and again at that local's scope end, as it did before (`definitions.rs`).
#[must_use]
pub fn held_fn_skip_free() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_HELD_FN_SKIP_FREE"))
}

/// `LOFT_NO_SHARED_SLOT_FRAME_RELEASE=1` — two closure records of ONE record type that adopted
/// one store by the same capture slot (a fn field's union record, loft#2764) demote the second
/// to a borrow as any pair does; the borrow marker is the type's, so the first stops releasing
/// too, the frame had given its release away, and the store leaks.
#[must_use]
pub fn shared_slot_frame_release() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SHARED_SLOT_FRAME_RELEASE"))
}

/// `LOFT_NO_LOOP_CAPTURE_GROUP=1` — two closure records built over a capture the loop
/// re-assigns are never grouped by the store they adopt (`capture_adoption`), so each owns it
/// and both cascades free it.
#[must_use]
pub fn loop_capture_group() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LOOP_CAPTURE_GROUP"))
}

/// `LOFT_NO_CAPTURE_ROOT_GROUP=1` — two captures over one root local (a view `p = s.inner`, a
/// fn alias `pick = fwd`) are grouped by their own names, not by the root's store
/// (`capture_adoption`, `@FR-L-CapOne`), so each record owns that store and both cascades free it.
#[must_use]
pub fn capture_root_group() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPTURE_ROOT_GROUP"))
}

/// `LOFT_NO_BRANCH_SHARED_BORROW=1` — a closure a branch chose is grouped by its own name, not by
/// the closures its arms name (`borrow_branch_shared`, `@FR-L-CapOne`), so the record that
/// captures it and one that captures an arm's closure directly both free that closure.
#[must_use]
pub fn branch_shared_borrow() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BRANCH_SHARED_BORROW"))
}

/// `LOFT_NO_CHOSEN_CLOSURE_CAPTURE=1` — a lambda that captures a fn local a branch chose captures
/// only that name (`Parser::capture_chosen_closures`, `@FR-L-CapOne`): of two such lambdas a
/// function may answer, neither owns the closure on every run, and it is freed twice or leaks.
#[must_use]
pub fn chosen_closure_capture() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CHOSEN_CLOSURE_CAPTURE"))
}

/// `LOFT_NO_VIEWED_VALUE_CAPTURE=1` — a lambda that captures a place in a value (`q = &o.i`)
/// captures only that name (`Function::viewed_values`, `@FR-L-CapOne`): no slot of its record has
/// the value's type, so the drop hooks outside the place never run, and two places free it twice.
#[must_use]
pub fn viewed_value_capture() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_VIEWED_VALUE_CAPTURE"))
}

/// `LOFT_NO_SLICE_SOURCE=1` — the vector a slice reads out of a call (`for x in made()[0..2]`)
/// is held by a borrowing work ref in place of a local (`Parser::name_slice_source`,
/// `@FR-H-Drop`): the drop hooks of its elements never run.
#[must_use]
pub fn slice_source() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SLICE_SOURCE"))
}

/// `LOFT_NO_JOINED_VIEW_CAPTURE=1` — a captured local bound by a branch that views a container on one
/// path (`c = w[i] ?? d`) keeps the view (`scopes::joined_captures`), and a temp such a
/// local is read from is released against its buffer alone: the store is freed twice.
#[must_use]
pub fn joined_view_capture_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| env_set("LOFT_NO_JOINED_VIEW_CAPTURE"))
}

/// `LOFT_NO_LOOP_BUILDS_COEXIST=1` — two closures built in opposite arms inside a loop count as
/// never built on one run (`@FR-L-CapOne`), though two passes run two arms: both own the value
/// and it is freed twice, and a written scalar both share is not refused.
#[must_use]
pub fn loop_builds_coexist() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LOOP_BUILDS_COEXIST"))
}

/// `LOFT_NO_ARM_CAPTURE_RELEASE=1` — a closure record a return's arm leaves behind lets go of
/// every capture where it shares one (`ArmLetsGo`, `@FR-L-CapOwn`): a store only that record
/// adopted is then released by nobody.
#[must_use]
pub fn arm_capture_release() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ARM_CAPTURE_RELEASE"))
}

/// `LOFT_NO_BACKED_CAPTURE_STAND_DOWN=1` — a captured local that only names its backings'
/// stores keeps its own frame-end release beside theirs (`rebound_captures`): the last pass's
/// store is then freed twice where the leaving record holds an earlier one.
#[must_use]
pub fn backed_capture_stand_down() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_BACKED_CAPTURE_STAND_DOWN"))
}

/// `LOFT_NO_BUFFER_FRESH_COPY=1` — a local renamed onto the return buffer, rebound from a call
/// that reads it, binds the call's answer plainly even where the copy would land in a fresh
/// store (`bind_lowering::re_arm`): it then aliases a view the call answered.
#[must_use]
pub fn buffer_fresh_copy_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_BUFFER_FRESH_COPY"))
}

/// `LOFT_AMP_FIELD_ONLY=1` — a `&` write-through copies a right-hand FIELD read and a bare
/// variable only, not an element read or a `!`-unwrapped projection (`Parser::amp_rhs_is_place`,
/// loft#2528): such a place is installed as it is and the caller's local aliases it.
#[must_use]
pub fn amp_field_only() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_AMP_FIELD_ONLY"))
}

/// `LOFT_NO_BUNDLE_IDENTITY=1` — a warm load takes a program-cache image beside any manifest
/// that validates, as before loft#2532, instead of only the image that manifest was written
/// with (`@FR-S-Pair`): two runs writing one slot at once can leave one's image beside the
/// other's manifest.  The bisect step for a warm run that answers like another build's.
#[must_use]
pub fn bundle_identity_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_BUNDLE_IDENTITY"))
}

/// `LOFT_STRUCT_ELEMENT_SELF_READ_VIEW=1` — a literal written into an element of its root whose
/// out-of-line field reads that element stages the read as a VIEW again, not a copy taken first
/// (`Parser::parse_object`'s place staging, loft#2527): the literal's writes overwrite it first.
#[must_use]
pub fn struct_element_self_read_view() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_STRUCT_ELEMENT_SELF_READ_VIEW"))
}

/// `LOFT_NO_TEXT_TAIL_THROUGH_IF=1` — a text value block's tail local is homed at the function
/// scope only where the block's last operator is that local (through value blocks), not where
/// it is a leaf of an `if` (`scopes::scan`, loft#2526): its exit free then runs after the value.
#[must_use]
pub fn text_tail_through_if_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_TEXT_TAIL_THROUGH_IF"))
}

/// `LOFT_TAIL_READS_WHOLE_STATEMENT=1` — a return-buffer delivery is declined when the function's
/// whole last STATEMENT reads the buffer local, not only the value it delivers
/// (`Parser::delivered_leaf_reads`, loft#2525): a tail after an early `return` of that local
/// is then answered as a raw view.
#[must_use]
pub fn tail_reads_whole_statement() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TAIL_READS_WHOLE_STATEMENT"))
}

/// `LOFT_LOOP_LOCAL_CAPTURE_UNCONFINES=1` — a scalar capture, or a loop body's own local, that
/// a loop assigns keeps a closure built as that loop's argument from being pass-confined
/// (`closure_keep::capture_set_in`): the record then adopts the function-scope stores it
/// captures beside it.
#[must_use]
pub fn loop_local_capture_unconfines() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_LOOP_LOCAL_CAPTURE_UNCONFINES"))
}

/// `LOFT_NO_ENDED_CAPTURE_SCOPE=1` — a lambda's capture context offers a local whose binding
/// ended in a block that closed before the lambda (`@FR-B-Scope`): the closure
/// then shares the block's dead local.  The first bisect step for a capture of a block local.
#[must_use]
pub fn ended_capture_scope_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_ENDED_CAPTURE_SCOPE"))
}

/// `LOFT_NO_WRITE_BACK_FOREIGN_ARG=1` — `h.f = g(a)` takes the borrowed write-back
/// (`Parser::write_back_call`) whatever store the argument `g` may answer is in; its release then
/// frees an argument a caller variable owns (`@FR-B-OutOfLine`).
#[must_use]
pub fn write_back_foreign_arg_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_WRITE_BACK_FOREIGN_ARG"))
}

/// `LOFT_NO_OTHER_BIND_DEP=1` — a view the walk orders copied is declined where the variable
/// carries a dep its bind's value does not read (another bind's, `scopes::scan_set`): the
/// first of two loops binding one name then keeps a view of a container it empties.
#[must_use]
pub fn other_bind_dep_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_OTHER_BIND_DEP"))
}

/// `@FR-O-Owner` (loft#3006) — `LOFT_NO_FN_VALUE_TAIL_LIFT=1` leaves the answer of a call
/// through a function value without an owner where it ends a block used inline, an arm whose
/// function value nothing resolves, or a branch whose value is dropped.
#[must_use]
pub fn opaque_call_tail_lift() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FN_VALUE_TAIL_LIFT"))
}

/// `@FR-H-Spent` — `LOFT_NO_REFILL_PER_PATH=1` lets a move stop a local's release on
/// every path although the local gets a new value deeper than where it is bound: that value is
/// then never dropped.
#[must_use]
pub fn refill_per_path_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_REFILL_PER_PATH"))
}

/// `@FR-L-CapOne` — `LOFT_NO_ONE_CAPTURE_SLOT=1` lets every slot of one closure record release
/// the store it names, so a struct captured beside a view into it is freed twice.
#[must_use]
pub fn one_capture_slot() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ONE_CAPTURE_SLOT"))
}

/// `@PLN239` P4 S4 — `LOFT_NO_MOVED_VARIANT=1` keeps every `t = f(t)` on the shared body: the
/// caller frees the displaced store unless the answer names it, where the moved variant
/// (`variants::rewrite_program`) hands the store to the callee, which frees it on every exit
/// that does not answer it.
#[must_use]
pub fn moved_variant_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_MOVED_VARIANT"))
}

/// `@FR-O-Witness` — `LOFT_NO_WITNESS_MOVE_DECLINE=1` lets the moved variant take a local whose
/// binds mix ownership (`variants::SiteCx::mixes_ownership`): the callee frees a view's record,
/// or a store the local's witness releases again.  A bisect switch that re-creates the defect.
#[must_use]
pub fn witness_move_decline_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_WITNESS_MOVE_DECLINE"))
}

/// `LOFT_NO_BOUND_MOVE=1` — `u = f(t)` keeps the shared callee and its run-time join
/// (`OpBindOrCopy`) where `t` is not read after the call; by default the call names `f`'s moved
/// variant and the caller lets `t` go (`variants::decide_bound`, @PLN239 P4 S5).
#[must_use]
pub fn bound_move_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_BOUND_MOVE"))
}

/// `LOFT_NO_COPY_VARIANT=1` — a bound call whose callee may answer an argument keeps the shared
/// callee and the run-time join (`OpBindOrCopy`); by default it names the copy variant
/// `f@cp<mask>`, whose exits answering that parameter copy it into the return buffer
/// (`variants::decide_copy`, @PLN239 P4 S5).
#[must_use]
pub fn copy_variant_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_COPY_VARIANT"))
}

/// `LOFT_NO_COPY_BRACKET=1` — a bind whose copied call answer keeps the protect bracket stays
/// shared; by default it takes the callee's copy variant (`f@cp<mask>`, @PLN239 P4 S6b): several
/// answered parameters, and an exit answering a projection or a view of one, copied into the
/// buffer through the literal's guarded mint, so the caller binds the buffer it made live.
#[must_use]
pub fn copy_bracket_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_COPY_BRACKET"))
}

/// `LOFT_NO_STATIC_SOURCE_FREE=1` — a copied call answer keeps the run-time protect bracket
/// (M8) around every protectable argument; by default the copy frees its source only where the
/// callee may mint, and brackets the arguments only where it may also answer one of them
/// (`use_analysis::bracketed_ref_args`, @PLN239 P4 S6a).
#[must_use]
pub fn static_source_free_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_STATIC_SOURCE_FREE"))
}

/// `LOFT_NO_FRESH_COPY_OF_VIEW=1` — a reassignment from a call that reads the local and may
/// answer a borrowed view keeps the plain pass-through even where the copy would land in a
/// fresh store (`bind_lowering::re_arm`): the local then aliases what the call answered.
#[must_use]
pub fn fresh_copy_of_view_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_FRESH_COPY_OF_VIEW"))
}

/// `LOFT_NO_READING_VIEW_COPY=1` — an owning record local rebound from a value that reads it
/// and answers a view binds that view plainly (`bind_lowering::re_arm`): it then names another
/// store, which both release.
#[must_use]
pub fn reading_view_copy_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_READING_VIEW_COPY"))
}

/// `LOFT_NO_UNBOX_YIELD_HANDOVER=1` — a yielded tuple unboxed through a work-ref hands its
/// members over as they are (`Parser::yield_owned_value`, `coroutine_layout::yield_handed_temps`).
#[must_use]
pub fn unbox_yield_handover_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_NO_UNBOX_YIELD_HANDOVER").is_some_and(|v| v != "0"))
}

/// `LOFT_C_OWN_TUPLE_MEMBER_BIND=1` — the C writer binds a tuple member's first bind plainly
/// again instead of taking `bind_lowering`'s `TupleElementCopy`.
#[must_use]
pub fn c_own_tuple_member_bind() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_C_OWN_TUPLE_MEMBER_BIND"))
}

/// `LOFT_NO_STASHED_JOIN=1` — a reassignment whose displaced free is stashed (a nullable local,
/// or a value that reads it) deep-copies a join call's answer again instead of joining it at run
/// time (`bind_lowering`'s R1 arm).
#[must_use]
pub fn stashed_join_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_STASHED_JOIN"))
}

/// `LOFT_DISCHARGE_BLOCK_JOIN=1` — a reassignment from a block that hands over a local it bound
/// itself joins at run time again (`bind_lowering::block_hands_over_its_own`).
#[must_use]
pub fn discharge_block_join() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_DISCHARGE_BLOCK_JOIN"))
}

/// `LOFT_TAIL_JUMP_FREES_BUFFER=1` — a self tail call's jump runs the return buffer's
/// return-time release again (`opt::tail_self::releases`, `@FR-O-Buffer`).
#[must_use]
pub fn tail_jump_frees_buffer() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TAIL_JUMP_FREES_BUFFER"))
}

/// `LOFT_TAIL_JUMP_SKIPS_BLOCK=1` — a self tail call's jump out of a block that writes the
/// result skips what that block releases after the write again (`opt::tail_self::deliver_in`).
#[must_use]
pub fn tail_jump_skips_block() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_TAIL_JUMP_SKIPS_BLOCK"))
}

/// `LOFT_NO_ENUM_CAPTURE_SHARE=1` — `@FR-L-CapHeap`: a struct-enum capture is copied into the
/// closure record at its creation again, instead of shared as a struct capture is
/// (`Parser::closure_attr_type`).  The bisect step for a closure over an enum with fields that
/// misses a write, or a rebind of its variable that frees a store twice or leaks.
#[must_use]
pub fn enum_capture_share_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_ENUM_CAPTURE_SHARE"))
}

/// `LOFT_NO_VALUE_CAPTURE_COPY=1` — a value-struct capture the closure does not write is shared
/// with the variable again, as every heap capture is, instead of copied into the closure record
/// at its creation (`Parser::capture_storage`, `@FR-L-CapScalar`).
#[must_use]
pub fn value_capture_copy_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_VALUE_CAPTURE_COPY"))
}

/// `LOFT_NO_RELEASE_AFTER_CASCADE=1` — the frame end's releases of a pass-confined record go
/// between its cascade and its free again (`rebound_captures::release_confined_at_end`), so the
/// cascade placed before the free runs a second time.  The `@FR-L-CapOwn` defect's switch.
#[must_use]
pub fn release_after_cascade_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_RELEASE_AFTER_CASCADE"))
}

/// `LOFT_NO_CHECKED_I32_CAST=1` — `as i32?` and `as i32 ?? v` of a 64-bit integer check the
/// range alone, which `integer` shares with `i32`, so they never answer null
/// (`Parser::handle_operator`'s `as`, `@FR-I-Narrow-Opt`).
#[must_use]
pub fn checked_i32_cast_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_CHECKED_I32_CAST"))
}

/// `LOFT_NO_CONVERSION_NARROW=1` — `x as σ` of a user type into a narrowed integer finds no
/// conversion, as before C26 (`Parser::handle_operator`'s `as`, `@FR-Op-Conv`).
#[must_use]
pub fn conversion_narrow_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_CONVERSION_NARROW"))
}

/// `LOFT_NO_CAPTURED_RETURN_COPY=1` — a returned record local a closure captures is still
/// renamed onto the return buffer (`Parser::classify_ret_promotion`,
/// `@FR-O-Buffer`).
#[must_use]
pub fn captured_return_copy_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_CAPTURED_RETURN_COPY"))
}

/// `LOFT_NO_VALUE_CAPTURE_SHARE=1` — every value-struct capture no closure writes keeps the
/// copy the build takes, even where nothing can change the variable after it
/// (`Parser::share_unchanged_value_captures`).
#[must_use]
pub fn value_capture_share_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_VALUE_CAPTURE_SHARE"))
}

/// `LOFT_NO_LIFT_TEMP_VIEW=1` — a bind of a value a freeing `__lift_N` temporary holds is read as
/// a mint by the owner-witness census again (`scopes::witness::held_by_compiler_temp`).
#[must_use]
pub fn lift_temp_view_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_LIFT_TEMP_VIEW"))
}

/// `LOFT_NO_LIFT_DELIVERED_MOVE=1` — a renamed return buffer bound from a call that hands a lifted
/// argument back whole (`x = id(mk(n))`) leaves the lift its exit free, as before loft#2697: the
/// buffer's rebind and the lift both release the lifted store.
#[must_use]
pub fn lift_delivered_move() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LIFT_DELIVERED_MOVE"))
}

/// `LOFT_NO_TEMP_HELD_VIEW=1` — a local bound from a value whose every store a compiler temp
/// holds (`alt(x) ?? P { … }`: the `??` subject and the default's work-ref) is recorded as
/// owning it again, as before loft#2698: a later bind of a view frees it as the displaced store
/// and the temp frees it at exit.
#[must_use]
pub fn temp_held_view() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_TEMP_HELD_VIEW"))
}

/// `LOFT_NO_NULLABLE_JOIN_SOURCE=1` — a join-return source or a promoted return buffer declared
/// `T?` is asked about its type bare again, as before loft#2727: it is no record, so the run that
/// returns another store leaves the one it minted owned by nobody.
#[must_use]
pub fn nullable_join_source() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_NULLABLE_JOIN_SOURCE"))
}

/// `LOFT_NO_JOIN_BACKING_DISARM=1` — a local bound from a value JOIN whose arms are
/// constructions keeps no record of the arms' work-refs, as before loft#2726: a later rebind to a
/// view frees the record bare, and the arm's work-ref frees the same store number at exit.
#[must_use]
pub fn join_backing_disarm() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_JOIN_BACKING_DISARM"))
}

/// `LOFT_NO_ARM_TAIL_STORES=1` — the stores a captured local's join may hold stop at a branch
/// arm whose tail is a block or a temp, as before loft#2877: the default arm's owner of a `??`
/// inside the arm (`if p { f() ?? g() } else { h() }`) is not among them, so it is released
/// plainly beside the closure record that adopted the same store
/// (`scopes::capture_builds::branch_arm_stores`).
#[must_use]
pub fn arm_tail_stores() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ARM_TAIL_STORES"))
}

/// `LOFT_NO_LIFT_VIEW_CAPTURE=1` — a temp a captured local VIEWS on one path (a `?? return`
/// chain's `_ncr_N`, the arm of the branch the local is bound from) releases its store and runs
/// its hook at the frame's end even where the closure record adopted that store, as before
/// loft#2756: the record's cascade and the temp both release it
/// (`scopes::capture_builds::lift_viewed_capture`).
#[must_use]
pub fn lift_view_capture() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LIFT_VIEW_CAPTURE"))
}

/// `LOFT_NO_VIEWED_LIFT_HANDOFF=1` — a captured local bound a second time to a place read through
/// `!` or `??` (`k = b.o!`) leaves the store with the compiler temp that holds it, where the
/// closure record has an owner slot for it: the temp frees it at the frame's end, under a
/// closure that leaves (`scopes::capture_adoption::viewed_temp_holders`, `@FR-L-CapOwn`).
#[must_use]
pub fn viewed_lift_handoff() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_VIEWED_LIFT_HANDOFF"))
}

/// `LOFT_NO_CAPTURED_ADOPTER_PAIR=1` — a literal's work-ref whose store a captured local adopted
/// outside a join (`r = { …; S { … } }`, `r = id(S { … })`) keeps its plain free, as before
/// loft#2766: the closure record's cascade and the work-ref both release the store
/// (`scopes::capture_builds::captured_adopter_released`).
#[must_use]
pub fn captured_adopter_pair() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CAPTURED_ADOPTER_PAIR"))
}

/// `LOFT_NO_LITERAL_MEMBER_COPY=1` — a member that owns no droppable, bound out of a
/// struct-literal temp (`r = Q { g: G { … } }.g`), aliases the literal's record again, as before
/// loft#2765: the binding takes the alias for its own and frees the store the literal's work-ref
/// frees too (`Parser::projects_a_literal_temp`).
#[must_use]
pub fn literal_member_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LITERAL_MEMBER_COPY"))
}

/// `LOFT_NO_LITERAL_MEMBER_VIEW=1` — a droppable member of a struct-literal temp handed as an
/// argument or read through (`take(O { h: H { … } }.h)`) is copied out again, as before loft#2751:
/// the copy and the literal's cascade both release the member (`Parser::call_member_view`).
#[must_use]
pub fn literal_member_view() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LITERAL_MEMBER_VIEW"))
}

/// `LOFT_NO_CHILD_WRITE_MOVES=1` — a value written into a field that holds the number of its record
/// (`OpSetChildRec`), or into an item of a `vector<T?>`, is no move to the scope pass and no copy to
/// the lease check: its hook runs for the source as well (`@FR-H-Move`, `scopes::handoff::record_copy`).
#[must_use]
pub fn child_write_moves() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CHILD_WRITE_MOVES"))
}

/// `LOFT_NO_LEFT_LOCAL_HANDED_UP=1` — a local that an exit answers and that no free of the exit
/// releases is copied into the answer again, and the store it had has no owner
/// (`Scopes::free_vars`).
#[must_use]
pub fn left_local_handed_up() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LEFT_LOCAL_HANDED_UP"))
}

/// `LOFT_NO_SUNK_REBIND_RELEASE=1` — a list replaced by the copy at the end of a block or an arm
/// (`v = { w }`) keeps its old elements until the function ends, and their drop hooks run there
/// (`@FR-H-Drop`, `Scopes::with_sunk_rebinds`).
#[must_use]
pub fn sunk_rebind_release() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SUNK_REBIND_RELEASE"))
}

/// `LOFT_NO_CHECKED_MEMBER_COPY=1` — a droppable member read behind a `!` (`[b[0]!.r]`), or an
/// element of a call's vector or a vector literal (`[two()[1]!]`), is copied without the refusal
/// again, and its hook runs twice or never (loft#3008, `lease::block_member_root`).
#[must_use]
pub fn checked_member_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CHECKED_MEMBER_COPY"))
}

/// `LOFT_NO_LENT_ANSWER_COPY=1` — a droppable record a call lends (`-> const &R`) is copied into a
/// member or an element without the refusal again, and its hook runs twice (loft#3185,
/// `lease::lent_root`).
#[must_use]
pub fn lent_answer_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_LENT_ANSWER_COPY"))
}

/// `LOFT_NO_CHECKED_PRODUCER=1` — a vector local bound through a `!` or a `?? return` is not read as
/// named by the call's buffer again, and its elements' hooks never run (loft#3134,
/// `backings::producer_of`).
#[must_use]
pub fn no_checked_producer() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_CHECKED_PRODUCER"))
}

/// `LOFT_NO_UNNAMED_VECTOR=1` — a droppable vector a call answers and nothing names is read without a
/// name again, and its elements' hooks never run (loft#3134, `scopes::unnamed_vectors`).
#[must_use]
pub fn no_unnamed_vector() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_UNNAMED_VECTOR"))
}

/// `LOFT_NO_NCC_WITNESS_HANDOVER=1` — a witnessed local rebound in a loop from a `??` keeps viewing
/// the subject temp's store, as before loft#2699: the temp releases it at its re-entry, before the
/// next pass's value reads the local (`for … { x = alt(x) ?? x }`).
#[must_use]
pub fn ncc_witness_handover() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_NCC_WITNESS_HANDOVER"))
}

/// `LOFT_NO_WITNESS_BLOCK_VIEW_BASE=1` — a witnessed local bound from a value block that hands out a
/// view (`x = match f() { V { c } => c, … }`, `x = if k { b.f } else { … }`) does not keep what
/// the view reads alive, as before: the `match` subject temp holding the call's answer is
/// released at the block's end, before the local is read (`scopes::witness::view_bind_bases`).
#[must_use]
pub fn witness_block_view_base() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_WITNESS_BLOCK_VIEW_BASE"))
}

/// `LOFT_NO_REBIND_VIEW_BASE=1` — a local bound to a view more than once keeps only the dep list
/// of its last-parsed bind, so a source an earlier bind viewed is released at its own block's
/// end while the local still reads it (`scopes::phase`, `@FR-O-Borrow`).
#[must_use]
pub fn rebind_view_base() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_REBIND_VIEW_BASE"))
}

/// `LOFT_NO_RETURNED_ADOPTER_DISARM=1` — a literal buffer whose adopter is a RETURN SOURCE of the
/// exit, an owner assigned more than once, keeps its exit free guarded against that adopter
/// (`Scopes::pair_literal_buffers`): the adopter's rebind and the buffer both release the store.
#[must_use]
pub fn returned_adopter_disarm_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_RETURNED_ADOPTER_DISARM"))
}

/// `LOFT_C_NULL_FREES_ENTRY=1` — the C writer's call copy into a promoted return buffer frees the
/// store the caller handed in when the call answers null (`loft_bind_copy`'s null arm), as it did
/// before `@FR-O-Buffer` was asked there.
/// `LOFT_NO_LATE_OWNER_DISARM=1` — a literal buffer whose adopter is a late owner keeps its
/// guarded exit free (`Scopes::pair_literal_buffers`).
#[must_use]
pub fn late_owner_disarm_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_LATE_OWNER_DISARM"))
}

/// `LOFT_NO_NCC_CHOICE_JOIN=1` — a choice whose arm is a `??` (its temp `__ncc_N` handed over
/// whole) binds plainly again (`bind_lowering::choice_var_arm`).
#[must_use]
pub fn ncc_choice_join_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_NCC_CHOICE_JOIN"))
}

/// `LOFT_NO_S1_JOIN=1` — a rebind from a call handed the variable itself as its buffer, whose
/// answer may be an argument's store, binds plainly again (`bind_lowering::re_arm`'s S1 join).
#[must_use]
pub fn s1_join_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_S1_JOIN"))
}

/// `LOFT_NO_CHOICE_VAR_JOIN=1` — a rebind from a choice that hands another heap variable over
/// whole on one arm (`class = bound ?? Owned`) binds plainly again, naming that variable's store
/// beside it (`bind_lowering::choice_var_arm`).
#[must_use]
pub fn choice_var_join_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_CHOICE_VAR_JOIN"))
}

#[must_use]
pub fn c_null_frees_entry() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_C_NULL_FREES_ENTRY"))
}

/// `LOFT_NO_TRANSITIVE_VIEW_READ=1` — a reassignment whose value reads a view of a view of the
/// local (`bl` out of a match capture of `b`) frees the displaced store BEFORE the value again
/// (`bind_lowering::rhs_reads_a_view_of` asks the direct deps alone), so the value copies out of
/// a released store.
#[must_use]
pub fn transitive_view_read_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_TRANSITIVE_VIEW_READ"))
}

/// `LOFT_NO_NCR_TEMP_VIEW=1` — a bind of a discharged projection (`def(e, n).attrs[i]!.t`, its
/// `_ncr_N` viewing a compiler temporary) is read as a mint by the owner-witness census again
/// (`scopes::witness::held_by_compiler_temp`): the local is never mixed, takes no witness, and
/// is freed as an owner of the store the temporary frees.
#[must_use]
pub fn ncr_temp_view_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_NCR_TEMP_VIEW"))
}

/// `LOFT_NO_CHOICE_VIEW=1` — an `if` or `match` whose arms view storage is read as no view by
/// the owner-witness census again (`scopes::witness::is_view_of_storage`, `@FR-O-Witness`).
#[must_use]
pub fn choice_view_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_CHOICE_VIEW"))
}

/// `LOFT_MID_RETURN_PRUNE=1` — a mid-body `return` prunes the return's stale parameter deps on
/// the spot again, publishing a signature that may omit a parameter a later `return` borrows
/// while the rest of the body is parsed (`ref_return`'s D-own-2 prune; `@FR-F-Ret`).
#[must_use]
pub fn mid_return_prune_now() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_MID_RETURN_PRUNE"))
}

/// `LOFT_NO_ENUM_JOIN=1` — a heap-enum local bound from a call that answers a fresh record on
/// one path and a view of an argument on another is deep-copied at every bind again, instead of
/// joined at run time (`bind_lowering`'s F9a / R1 arms).
#[must_use]
pub fn enum_join_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_ENUM_JOIN"))
}

/// `LOFT_NO_REBIND_ADOPTS_MINTED=1` — a reassignment from a call whose answer is the store it
/// minted in its buffer is copied into the local's own store again, as only a deferred first
/// bind adopted it before (`bind_lowering::re_bind`, arm R2b).
#[must_use]
pub fn rebind_adopts_minted_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_REBIND_ADOPTS_MINTED"))
}

/// `LOFT_NULL_LETGO_FREES=1` — a bare `null` written to a local displaces the store it held
/// again (`Function::owns_displaced_store`), so a let-go after an adoption, and a compiler
/// temporary's null reset after its store was handed on, free that store a second time: the
/// defect `(R-HostStore)`'s let-go rule cured, restored for the checker's control.
#[must_use]
pub fn null_letgo_frees() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NULL_LETGO_FREES"))
}

/// `LOFT_C_OWN_CALL_COPY=1` — the C writer copies a rebind's call answer into the variable's own
/// store wherever its own `call_copy` says, instead of only where `bind_lowering::re_bind`
/// answers `ReArm::CallCopy`.
#[must_use]
pub fn c_own_call_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_C_OWN_CALL_COPY"))
}

/// `LOFT_ARG_DISPLACED_FREE=1` — a rebound argument without an entry witness frees the store it
/// displaces again in `bind_lowering::re_bind` (a free on the sentinel the scope pass's detach
/// left).
#[must_use]
pub fn arg_displaced_free() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_ARG_DISPLACED_FREE"))
}

/// `LOFT_C_OWN_VAR_COPY=1` — the C writer copies a rebind from another variable's record
/// wherever its own `whole_value_bind` says, instead of only where `bind_lowering::re_bind`
/// answers `ReArm::VarCopy`.
#[must_use]
pub fn c_own_var_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_C_OWN_VAR_COPY"))
}

/// `LOFT_NO_BUFFER_OPAQUE_CALL=1` — a renamed return buffer rebound from a closure call with an
/// unresolved target binds the answer plain again instead of copying-or-adopting it at run time
/// (`bind_lowering::re_bind`, arm R2a).
#[must_use]
pub fn buffer_opaque_call_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_BUFFER_OPAQUE_CALL"))
}

/// `LOFT_C_OWN_JOIN=1` — the C writer joins a rebind at run time only where the variable owns
/// what it displaces, instead of also where `bind_lowering::re_bind` answers `ReArm::Join` for a
/// kept local.
#[must_use]
pub fn c_own_join() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_C_OWN_JOIN"))
}

/// `LOFT_KEYED_VIEW_DISPLACED_FREE=1` — `bind_lowering::re_bind` frees what a keyed local whose
/// null init minted nothing displaces again (a free of the sentinel).
#[must_use]
pub fn keyed_view_displaced_free() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_KEYED_VIEW_DISPLACED_FREE"))
}

/// `LOFT_C_PLACE_CALL_FREES=1` — the C writer releases what a rebind through a function value
/// displaces again where `bind_lowering::re_bind` answers no displaced free (a temporary that
/// holds the PLACE a `-> &T` function answered).
#[must_use]
pub fn c_place_call_frees() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_C_PLACE_CALL_FREES"))
}

/// `LOFT_C_OWN_DISPLACED_FREE=1` — the C writer frees a reassignment's displaced store by its
/// own test again where `bind_lowering::re_bind` answers no displaced free.
#[must_use]
pub fn c_own_displaced_free() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_C_OWN_DISPLACED_FREE"))
}

/// `LOFT_C_OWN_VECTOR_NULL=1` — the C writer decides a vector local's first null-init mint by
/// its own test again instead of `bind_lowering::vector_null_mints`.
#[must_use]
pub fn c_own_vector_null() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_C_OWN_VECTOR_NULL"))
}

/// `LOFT_NO_FRESH_PROTECTS_OLD=1` — a reassignment copied into a fresh store leaves the local's
/// old store out of the protection bracket even where the value reads the local, as it did
/// before (`Codegen::generate_set_inner`, arm R2b): the copy's source-free then releases it and
/// the stashed free releases it again.
#[must_use]
pub fn fresh_protects_old_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_FRESH_PROTECTS_OLD"))
}

/// `LOFT_NO_HELPER_LINKS=1` — the stored-reference summaries see a link a callee makes as they did
/// before loft#2859 (`scopes::stored_refs`): a parameter's VARIABLE number read as its argument
/// position, and a `&` parameter's link not followed, so a record linked into a holder through a
/// helper ends at its own block while the holder still uses it.
#[must_use]
pub fn helper_links() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_HELPER_LINKS"))
}

/// `LOFT_NO_STASH_FRESH=1` — the interpreter's reassignment copy with a stashed displaced free
/// writes into the old store when the value cannot alias the local, as it did before
/// (`Codegen::generate_set_inner`, arm R2b): a null answer then frees that store twice.
#[must_use]
pub fn stash_fresh() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_STASH_FRESH"))
}

/// `LOFT_NO_CALLREF_LIFT=1` — a collection a fn-ref call delivers into a local that another
/// assignment binds to a view takes the local as its owner, as it did before (`scan_set`):
/// the local's displaced free then releases the store the view's temporary owns.
#[must_use]
pub fn callref_lift() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_CALLREF_LIFT"))
}

/// `LOFT_NO_FREE_RESET=1` — the interpreter resets a variable after its free only where it
/// took a pre-build free or is a lift temp, not after every free (`Codegen::generate_call`).
#[must_use]
pub fn free_reset_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_FREE_RESET"))
}

/// A free of an already-freed store fails the run, naming both frees (`Stores::refuse_refree`,
/// `@FR-H-FreeTwice`): a re-free is a compiler defect.  On by default; `LOFT_ALLOW_REFREE=1`
/// turns it off, and `LOFT_DOUBLE_FREE` counts instead.  STORE_RECORDS.md § The checks.
#[must_use]
pub fn refree_fails() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_ALLOW_REFREE"))
}

/// `LOFT_REFREE_FAILS=1` — a re-free's report names the function, line and variable of each
/// free (`store_trace`); without it the report gives each free's source position only, so
/// no compile pays for the name table.
#[must_use]
pub fn refree_names() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_REFREE_FAILS"))
}

static DF_SAME_SITE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DF_OTHER_SITE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Record a re-free of an already-free slot, classified by whether the freeing SITE differs
/// from the one that freed it first.
pub fn note_double_free(same_site: bool) {
    if same_site {
        DF_SAME_SITE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    } else {
        DF_OTHER_SITE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Print the double-free audit's census when `LOFT_DOUBLE_FREE` is armed: at a program's
/// exit and at the end of a test run.  A re-free is a free the compiler emitted twice on one
/// path; reaching this count it found the slot not yet reused, and the store records name the
/// emitting site (STORE_RECORDS.md § The checks).
pub fn double_free_report() {
    if !double_free_audit() {
        return;
    }
    let (same, other) = double_free_counts();
    if same + other > 0 {
        crate::fault_log::record(
            "re-free",
            &[
                ("count", (same + other).to_string()),
                ("other_site", other.to_string()),
                ("same_site", same.to_string()),
            ],
        );
    }
    eprintln!(
        "[double-free] {n} re-free(s) of an already-free slot: {other} from a DIFFERENT site \
         (a free emitted on each of two paths that meet) and {same} from the SAME site (a \
         runtime-guarded free whose guard let it through twice).  Each is a free the compiler \
         emitted twice; it was harmless here only because nothing took the slot in between.  \
         `LOFT_STRICT_STORES` never recycles a slot, so a stale free that would have released \
         another store is counted here too.  Interpreter only: `alloc_pc` is zero on \
         `--native`, which collapses the split.",
        n = same + other
    );
}

/// `(same-site, other-site)` re-free counts — the second is the one to read.
#[must_use]
pub fn double_free_counts() -> (usize, usize) {
    (
        DF_SAME_SITE.load(std::sync::atomic::Ordering::Relaxed),
        DF_OTHER_SITE.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Record a refused whole-store free of the eval-stack store. See [`stack_free_refusals`].
pub fn note_stack_free_refusal() {
    STACK_FREE_REFUSALS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// How many stack-store free refusals this process has made.
#[must_use]
pub fn stack_free_refusals() -> usize {
    STACK_FREE_REFUSALS.load(std::sync::atomic::Ordering::Relaxed)
}

/// `LOFT_WATCH_STORE=<n>` — the write-watch for cluster-462's root: after each
/// `copy_record` whose DESTINATION is store `<n>`, scan the just-written record's text
/// fields for an out-of-bounds pointer and report the op that produced it (pc/line +
/// source). This catches the BUILD copy that first writes a garbage text-pointer into the
/// watched store, distinguishing "uninitialised fresh slot" from "propagated over-free".
/// Returns the watched store number, or None when unset.
#[must_use]
pub fn watch_store() -> Option<u16> {
    static WATCH: OnceLock<Option<u16>> = OnceLock::new();
    *WATCH.get_or_init(|| env_value("LOFT_WATCH_STORE").and_then(|s| s.trim().parse::<u16>().ok()))
}

/// `@PLN226` — the store-lifetime detectors' records of ONE run, kept in its `Stores`
/// (`Stores::checks`) rather than in thread-locals: a `par` worker's `Stores` is its own, so
/// are its records, as each thread's were.
#[derive(Default)]
pub struct StoreChecks {
    /// `LOFT_UAF_GEN` (c): generation per store slot — bumped on each free. A DbRef
    /// minted while a slot is at gen G is stale if the slot reaches gen >G (freed +
    /// reused) before the ref is read. The gen distinguishes the OLD occupant from a
    /// re-claimed NEW one — so it does NOT false-positive on free-then-reclaim (the
    /// flaw that sank the store_nr-only scan).
    slot_gen: Vec<u32>,
    /// Shadow of the operand stack: keyed by eval-stack byte offset, holding the STORE a
    /// DbRef named at PUSH together with that slot's gen. At POP, a mismatch against the
    /// slot's current gen = reused-since-push.
    ///
    /// The store number is carried, not just the gen, because an offset alone cannot say
    /// WHICH store a stamp is about. `put_stack` is the only writer that keeps the shadow
    /// in step, and it is not the only writer of the eval stack — a raw `copy_block` slide
    /// can replace the value under a stamp. A gen-only stamp was then read as a claim about
    /// whatever DbRef happened to land there, and reported a store freed since some
    /// UNRELATED value occupied the offset. Matching the store makes such a leftover stamp
    /// inert instead of a false positive, for every bypassing writer rather than the ones
    /// that had been found.
    stack_shadow: std::collections::HashMap<u32, (u16, u32)>,
    /// @PLN118 arc B refinement — depth of record deep-copies (`copy_record`/`finish_record`)
    /// on the stack. A `LOFT_UAF_GEN` stale read while > 0 is a record COPY reading a stale
    /// sub-reference (the copy is incomplete; the correctly-placed source free is NOT the bug)
    /// — a distinct root from a plain deref of a genuinely prematurely-freed store.
    copy_depth: u32,
    /// `LOFT_UAF` companion (cluster-462 tool-gap #1): store slot -> the
    /// execution `code_pos` of its most-recent free.  The frame-var scan in
    /// `uaf_scan_freed` misses a stale DbRef that lives on the OPERAND STACK
    /// (the source `OpCopyRecord` pops) — so this records every free's pc and
    /// `do_copy_record` reports it when it reads a still-freed source, pinning
    /// the premature-free op without a full operand-stack scan.
    freed_at: std::collections::HashMap<u16, (u32, u32, u16)>,
    /// @PLN118 arc B — the free site keyed by `(slot, post-free generation)`. For a slot
    /// freed-and-reused many times, `freed_at` (last free only) names the LAST occupant's
    /// free, not the free that made a specific stale ref stale. Keyed by generation, the
    /// gen-detector can name the CAUSAL free (the one at the ref's stamped gen + 1).
    freed_at_gen: std::collections::HashMap<(u16, u32), (u32, u32, u16)>,
    /// Where each store was FREED under [`strict_stores`]: slot -> (pc, the variable name
    /// `free_named` was given).  A side table rather than two more `Store` fields, so the
    /// bookkeeping costs nothing when strict mode is off.
    strict_free_site: std::collections::HashMap<u16, (u32, String)>,
}

/// Enter a record deep-copy (bump the depth). Gate at the call site on `uaf_gen_enabled`.
pub fn uaf_copy_enter(c: &mut StoreChecks) {
    c.copy_depth += 1;
}

/// Leave a record deep-copy (drop the depth). Saturating so a mismatched pair can't underflow.
pub fn uaf_copy_exit(c: &mut StoreChecks) {
    c.copy_depth = c.copy_depth.saturating_sub(1);
}

/// True when a record deep-copy is currently executing (a stale read here is a copy-incomplete,
/// not a premature-free).
#[must_use]
pub fn uaf_in_copy(c: &StoreChecks) -> bool {
    c.copy_depth > 0
}

/// Bump store `slot`'s generation (called from `free_named` under `LOFT_UAF_GEN`).
pub fn uaf_bump_gen(c: &mut StoreChecks, slot: u16) {
    let i = slot as usize;
    if i >= c.slot_gen.len() {
        c.slot_gen.resize(i + 1, 0);
    }
    c.slot_gen[i] = c.slot_gen[i].wrapping_add(1);
}

/// Store `slot`'s current generation (0 if never freed).
#[must_use]
pub fn uaf_slot_gen(c: &StoreChecks, slot: u16) -> u32 {
    c.slot_gen.get(slot as usize).copied().unwrap_or(0)
}

/// Stamp eval-stack offset `off` with the store a pushed DbRef names and that slot's
/// generation.
pub fn uaf_stamp_shadow(c: &mut StoreChecks, off: u32, store_nr: u16, generation: u32) {
    c.stack_shadow.insert(off, (store_nr, generation));
}

/// The gen stamped at `off` — but only when the stamp is ABOUT `store_nr`. A stamp naming
/// a different store is a leftover from a value that has since been overwritten by a
/// writer that bypasses `put_stack`; it says nothing about the ref being popped now, so it
/// reads as absent rather than as evidence.
#[must_use]
pub fn uaf_shadow_gen(c: &StoreChecks, off: u32, store_nr: u16) -> Option<u32> {
    c.stack_shadow
        .get(&off)
        .and_then(|&(st, stamped)| (st == store_nr).then_some(stamped))
}

/// Move a stamp from one eval-stack offset to another, for a writer that relocates a DbRef
/// without going through `put_stack` (the `copy_result` return slide). Clears `to` when
/// `from` holds no stamp, so the destination never keeps its previous occupant's.
pub fn uaf_move_shadow(c: &mut StoreChecks, from: u32, to: u32) {
    match c.stack_shadow.remove(&from) {
        Some(v) => {
            c.stack_shadow.insert(to, v);
        }
        None => {
            c.stack_shadow.remove(&to);
        }
    }
}

/// `LOFT_UAF_GEN_INJECT=1` — the positive control for detector (c). Bumps a store's
/// generation immediately after each DbRef push stamps it, so every ref on the eval stack
/// is stale while live exactly as a premature free would leave it, and any checked pop
/// must report.
///
/// Without this, a silent `LOFT_UAF_GEN` run is not evidence: a detector that can no
/// longer fire at all is indistinguishable from a clean corpus. Aging a single ref would
/// not do — whether that one is ever popped through the checked path depends on the
/// program, so a silent run would stay ambiguous. Never set in production.
#[must_use]
pub fn uaf_gen_inject_enabled() -> bool {
    static INJ: OnceLock<bool> = OnceLock::new();
    *INJ.get_or_init(|| env_set("LOFT_UAF_GEN_INJECT"))
}

/// Consume the shadow stamp at `off` (called on a DbRef POP). The stack is LIFO, so a
/// stamp is valid only for its matching pop; clearing it stops a stale stamp from
/// surviving to an unrelated later read once a non-DbRef push reuses the offset.
pub fn uaf_clear_shadow(c: &mut StoreChecks, off: u32) {
    c.stack_shadow.remove(&off);
}

/// Record (under `LOFT_UAF`/`LOFT_UAF_GEN`) that store `slot` was freed while executing
/// `pc` in function `d_nr`, by the op whose opcode is `op` (names the freeing op category:
/// a scope-exit `OpFreeRef`, an `OpFreeRefIfDistinct`, or a `copy_record` free-bit). Also
/// stamps it against the slot's now-current (post-free) generation for causal attribution.
pub fn uaf_record_free(c: &mut StoreChecks, slot: u16, pc: u32, d_nr: u32, op: u16) {
    c.freed_at.insert(slot, (pc, d_nr, op));
    if uaf_gen_enabled() {
        let slot_gen = uaf_slot_gen(c, slot);
        c.freed_at_gen.insert((slot, slot_gen), (pc, d_nr, op));
    }
}

/// The `(code_pos, d_nr, op_code)` of `slot`'s most-recent recorded free, if any.
#[must_use]
pub fn uaf_freed_pc(c: &StoreChecks, slot: u16) -> Option<(u32, u32, u16)> {
    c.freed_at.get(&slot).copied()
}

/// The free that took `slot` to generation `gen` (the CAUSAL free for a DbRef stamped at
/// `gen - 1`), if recorded. Falls back to `uaf_freed_pc` at the call site when absent.
#[must_use]
pub fn uaf_freed_pc_at_gen(c: &StoreChecks, slot: u16, want_gen: u32) -> Option<(u32, u32, u16)> {
    c.freed_at_gen.get(&(slot, want_gen)).copied()
}

/// `#[inline]` because a generated `--native` program links this across a crate
/// boundary with no LTO, and it sits on the per-element indexed-read path —
/// see `vector::get_vector`.
#[must_use]
#[inline]
pub fn store<'a>(r: &DbRef, stores: &'a [Store]) -> &'a Store {
    match stores.get(r.store_nr as usize) {
        Some(s) => s,
        None => bad_store_nr(r, stores.len()),
    }
}

#[must_use]
pub fn mut_store<'a>(r: &DbRef, stores: &'a mut [Store]) -> &'a mut Store {
    let len = stores.len();
    match stores.get_mut(r.store_nr as usize) {
        Some(s) => s,
        None => bad_store_nr(r, len),
    }
}

/// Reports a `DbRef` a store accessor cannot resolve, and never returns.
///
/// Reaching it is always a COMPILER bug, never a user one, so the message says so and
/// names which of the two shapes it is.  A null `store_nr` is the interesting one:
/// `DbRef::NULL` means an ABSENT value, and [`DbRef::is_null`] is the single home for
/// testing it — "every store accessor consults it before dereferencing, so an absent
/// value never indexes `stores[u16::MAX]`".  So a null arriving HERE places the fault
/// upstream, on whatever published an absent value where a real store was required, and
/// the message points the reader there.
///
/// Split out and `#[cold]` so the accessors keep exactly the bounds branch they already
/// had.  It carries the numbers in every build: a `debug_assert!` would say nothing in
/// the only build a user runs (loft#1082).
#[cold]
#[inline(never)]
fn bad_store_nr(r: &DbRef, len: usize) -> ! {
    assert!(
        !r.is_null(),
        "compiler bug: a NULL DbRef reached a store accessor (rec={}, pos={}; {len} \
         stores).  `DbRef::NULL` means an ABSENT value and every accessor is contracted \
         to test `is_null()` first — so the producer of this reference published an \
         absent value where a real store was required.",
        r.rec,
        r.pos
    );
    panic!(
        "compiler bug: DbRef store_nr {} is out of range ({len} stores; rec={}, pos={})",
        r.store_nr, r.rec, r.pos
    );
}

#[must_use]
pub fn compare(rec1: &DbRef, rec2: &DbRef, stores: &[Store], keys: &[Key]) -> Ordering {
    for key in keys {
        let pos1 = rec1.pos + u32::from(key.position);
        let pos2 = rec2.pos + u32::from(key.position);
        let c = compare_ref(rec1, rec2, stores, key, pos1, pos2);
        if c != Ordering::Equal {
            return c;
        }
    }
    Ordering::Equal
}

#[must_use]
pub fn key_compare(key: &[Content], rec: &DbRef, stores: &[Store], keys: &[Key]) -> Ordering {
    for (k_nr, val) in key.iter().enumerate() {
        let k = &keys[k_nr];
        let pos_r = u32::from(k.position);
        let c = compare_key(val, rec, stores, k, pos_r);
        if c != Ordering::Equal {
            return c;
        }
    }
    Ordering::Equal
}

fn compare_key(k: &Content, record: &DbRef, stores: &[Store], key: &Key, pos: u32) -> Ordering {
    let s = store(record, stores);
    let c = match (k, key.type_nr.abs()) {
        (Content::Long(v), 1) => v.cmp(&s.get_int(record.rec, record.pos + pos)),
        (Content::Long(v), 2) => v.cmp(&s.get_long(record.rec, record.pos + pos)),
        (Content::Single(v), 3) => single_cmp(*v, s.get_single(record.rec, record.pos + pos)),
        (Content::Float(v), 4) => float_cmp(*v, s.get_float(record.rec, record.pos + pos)),
        (Content::Str(v), 6) => text_key_cmp(
            v.str(),
            s.get_str(s.get_u32_raw(record.rec, record.pos + pos)),
        ),
        // Narrow integer keys — match hash_ref / get_key.
        (Content::Long(v), 8) => v.cmp(&i64::from(s.get_i32_raw(record.rec, record.pos + pos))),
        (Content::Long(v), 12) => v.cmp(&i64::from(s.get_u32_raw(record.rec, record.pos + pos))),
        (Content::Long(v), 9) => v.cmp(&i64::from(s.get_short(
            record.rec,
            record.pos + pos,
            key.start,
        ))),
        (Content::Long(v), 10) => v.cmp(&i64::from(s.get_byte(
            record.rec,
            record.pos + pos,
            key.start,
        ))),
        (Content::Long(v), 11) => v.cmp(&i64::from(s.get_short_full(
            record.rec,
            record.pos + pos,
            key.start,
        ))),
        (Content::Long(v), _) => v.cmp(&i64::from(s.get_byte(
            record.rec,
            record.pos + pos,
            key.start,
        ))),
        _ => panic!("Undefined compare {k:?} vs {}", key.type_nr),
    };
    if key.type_nr < 0 { c.reverse() } else { c }
}

/// A one-field key whose EQUALITY test is a single direct read, resolved once so a
/// probe loop does not re-derive it. Carries the field's byte offset within the record
/// and the value to match.
///
/// [`compare_key`] answers a full `Ordering` and re-runs its `(Content, type_nr)` match
/// for every record probed. A hash probe only ever asks *equal or not*, and it asks it
/// about the same key each time, so the match belongs outside the loop: measured on 1M
/// `integer`-keyed lookups it is ~10 ns of a ~33 ns cache-resident lookup (@PLN135
/// arc B).
///
/// Only widths whose test is exactly the arm above are listed — the shifted ones
/// (`Short`, `Byte`, and the catch-all) are deliberately absent, so [`fast_key`]
/// answers `None` for them and the probe falls back to `compare_key` unchanged.
pub enum FastKey<'a> {
    /// `integer` (type_nr 1), the 8-byte read with the in-band null sentinel.
    Int(u32, i64),
    /// `long` (2), the raw 8-byte read.
    Long(u32, i64),
    /// A `size(4)` integer (8), sign-extended from the raw 4 bytes.
    I32(u32, i64),
    /// A `Parts::IntRaw` 4-byte integer (12), ZERO-extended from the raw 4 bytes —
    /// the unsigned twin of `I32`, for a range that runs past `i32::MAX`.
    U32(u32, i64),
    /// A `Parts::ShortRaw` 2-byte integer (11), decoded `read + start`.
    ShortRaw(u32, i32, i64),
    /// `text` (6): the offset holds a 4-byte string handle.
    Str(u32, &'a str),
}

/// Resolve a one-field key to its [`FastKey`], or `None` when the probe must keep
/// using [`key_compare`] — a compound key, a width not listed there, or a `Content`
/// that does not match the descriptor.
#[must_use]
pub fn fast_key<'a>(keys: &[Key], key: &'a [Content]) -> Option<FastKey<'a>> {
    let ([k], [c]) = (keys, key) else { return None };
    let pos = u32::from(k.position);
    match (c, k.type_nr.abs()) {
        (Content::Long(v), 1) => Some(FastKey::Int(pos, *v)),
        (Content::Long(v), 2) => Some(FastKey::Long(pos, *v)),
        (Content::Long(v), 8) => Some(FastKey::I32(pos, *v)),
        (Content::Long(v), 12) => Some(FastKey::U32(pos, *v)),
        (Content::Long(v), 11) => Some(FastKey::ShortRaw(pos, k.start, *v)),
        (Content::Str(v), 6) => Some(FastKey::Str(pos, v.str())),
        _ => None,
    }
}

impl FastKey<'_> {
    /// Does the value at `(rec, base)` carry this key?
    ///
    /// `base` is where the value's fields start: byte 8 of its own record when an
    /// entry IS a record, or its slot offset when it lives in a chunked arena
    /// (@PLN135 arc H).  It used to be the constant 8, which is the same fact as a
    /// `DbRef`'s `pos` — passing it makes the caller's `pos` the single home for
    /// where a value begins, rather than a second copy that only agrees by luck.
    ///
    /// Each arm is the equality half of the identically-numbered arm of
    /// [`compare_key`]; keep them together when either changes.
    ///
    /// `#[inline(always)]` so `hash::find_fast` — which builds the variant as a constant per
    /// arm — folds this to the one read and compare its arm is.  As a hint it was declined
    /// (the text arm makes the body look large), and the out-of-line copy re-dispatched on
    /// the kind per bucket at three times the cost of the read.
    // Measured: as a hint this was declined, and the out-of-line copy re-dispatched on the
    // key's kind per bucket or per comparison (`bench/portal/analysis/keyed.md`, L5).
    #[allow(clippy::inline_always)]
    #[inline(always)]
    #[must_use]
    pub fn matches(&self, s: &Store, rec: u32, base: u32) -> bool {
        match self {
            FastKey::Int(pos, v) => s.get_int(rec, base + pos) == *v,
            FastKey::Long(pos, v) => s.get_long(rec, base + pos) == *v,
            FastKey::I32(pos, v) => i64::from(s.get_i32_raw(rec, base + pos)) == *v,
            FastKey::U32(pos, v) => i64::from(s.get_u32_raw(rec, base + pos)) == *v,
            FastKey::ShortRaw(pos, start, v) => {
                i64::from(s.get_short_full(rec, base + pos, *start)) == *v
            }
            FastKey::Str(pos, v) => s.get_str(s.get_u32_raw(rec, base + pos)) == *v,
        }
    }
}

impl FastKey<'_> {
    /// How this key ORDERS against the value at `(rec, base)`, in ascending sense — the
    /// direction is [`FastOrder`]'s to apply.
    ///
    /// Each arm is the identically-numbered arm of [`compare_key`] with its match taken
    /// outside the search that repeats it; keep the two together when either changes.
    ///
    /// `#[inline(always)]`, like [`Self::matches`] and for its reason: as a hint it was
    /// declined, and a search then paid two calls per comparison (`order_key` → `order`,
    /// ~50 instructions) for a read and a compare.
    // Measured: as a hint this was declined, and the out-of-line copy re-dispatched on the
    // key's kind per bucket or per comparison (`bench/portal/analysis/keyed.md`, L5).
    #[allow(clippy::inline_always)]
    #[inline(always)]
    #[must_use]
    pub fn order(&self, s: &Store, rec: u32, base: u32) -> Ordering {
        match self {
            FastKey::Int(pos, v) => v.cmp(&s.get_int(rec, base + pos)),
            FastKey::Long(pos, v) => v.cmp(&s.get_long(rec, base + pos)),
            FastKey::I32(pos, v) => v.cmp(&i64::from(s.get_i32_raw(rec, base + pos))),
            FastKey::U32(pos, v) => v.cmp(&i64::from(s.get_u32_raw(rec, base + pos))),
            FastKey::ShortRaw(pos, start, v) => {
                v.cmp(&i64::from(s.get_short_full(rec, base + pos, *start)))
            }
            FastKey::Str(pos, v) => text_key_cmp(v, s.get_str(s.get_u32_raw(rec, base + pos))),
        }
    }
}

/// A one-field key whose ORDER test is pre-resolved: [`FastKey`] plus the key's declared
/// direction (@FR-Col-Order-Sign — direction lives in the comparator and is applied once).
///
/// What [`fast_key`] did for a hash probe's equality (@PLN135 arc B), for the searches
/// that ORDER: a tree descent, a binary search.  [`key_compare`] re-runs its
/// `(Content, type_nr)` match, a bounds-checked store lookup and a call per comparison —
/// 90–100 instructions where the comparison itself is a load and a compare, and a third
/// of an `index` insert-and-find (`bench/portal/analysis/keyed.md`).  Resolved once per
/// search and inlined into it, the loop body is the read.
///
/// `LOFT_NO_FAST_ORDER=1` makes both constructors answer `None`, so every search takes
/// [`key_compare`] / [`compare`] again; `LOFT_KEYED_VERIFY=1` checks every answer against
/// them ([`FastOrder::compare`]).
pub struct FastOrder<'a> {
    key: FastKey<'a>,
    descending: bool,
    /// `LOFT_KEYED_VERIFY`, read once where the comparator is resolved so the search's
    /// loop tests a field and not a `OnceLock`.
    verify: bool,
}

/// `LOFT_NO_FAST_ORDER=1` — the first bisect step for a wrong element, order or lookup
/// out of a `sorted`, `ordered` or `index` collection: every search uses the general
/// comparator, an exact `index` lookup takes the boundary descent, and an `index` insert
/// looks its duplicate up before it descends.
#[must_use]
pub fn fast_order_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_FAST_ORDER"))
}

/// `LOFT_NO_ONE_PROBE_INSERT=1` — the first bisect step for a lost, duplicated or
/// unfindable entry out of a `hash` insert: the insert looks its duplicate up and then
/// files the entry as two separate hash-and-probe walks again (`Stores::insert_record`).
#[must_use]
pub fn one_probe_insert_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_ONE_PROBE_INSERT"))
}

/// `LOFT_NO_KEYED_REPLACE=1` — the first bisect step for a lost or doubled entry, or a
/// leak, after a `hash` insert of a key already present: the insert unlinks the displaced
/// entry and files the new one with a second walk again, instead of overwriting the
/// displaced entry's bucket (`hash::replace_at`).
#[must_use]
pub fn keyed_replace_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_KEYED_REPLACE"))
}

/// `LOFT_NO_SLICE_WRITE=1` — the first bisect step for wrong bytes in a file written from
/// a vector: every element is written through `Stores::read_data` one by one again,
/// instead of the payload going out as one copy when its stored bytes are its file bytes.
#[must_use]
pub fn slice_write_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_SLICE_WRITE"))
}

/// `LOFT_NO_KEEP_RANGE=1` — the first bisect step for a wrong element or length after
/// `v = v[lo..hi]`: the vector keeps the range by the copy form again (span copied out,
/// vector cleared, span appended) instead of moving it to the front of its own record.
#[must_use]
pub fn keep_range_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_KEEP_RANGE"))
}

/// `LOFT_NO_KEEP_RANGE_REFRESH=1` — `(R-Refresh)`'s keep-range clause off: `OpKeepRange`
/// on a held path blocks the loop's hoist as every other length change does, instead of
/// refreshing the held header at its own site.  The A/B of the clause; the first bisect
/// step for a wrong read after a self-slice pop inside a hoisted loop.
#[must_use]
pub fn keep_range_refresh_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_KEEP_RANGE_REFRESH"))
}

/// `LOFT_KEYED_VERIFY=1` — the falsifier for the keyed fast paths: every pre-resolved
/// comparison is checked against the general comparator, every exact `index` lookup
/// against the boundary descent, and every one-probe `hash` insert against the slot and
/// the duplicate the two-walk form finds.  A disagreement panics, naming both answers.
#[must_use]
pub fn keyed_verify() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_KEYED_VERIFY"))
}

/// Resolve a lookup key to its [`FastOrder`], or `None` when the search must keep using
/// [`key_compare`] — a compound or partial key, a width [`fast_key`] does not list.
#[must_use]
pub fn fast_order<'a>(keys: &[Key], key: &'a [Content]) -> Option<FastOrder<'a>> {
    if !fast_order_enabled() {
        return None;
    }
    Some(FastOrder {
        key: fast_key(keys, key)?,
        descending: keys[0].type_nr < 0,
        verify: keyed_verify(),
    })
}

/// The [`FastKey`] a RECORD's own key resolves to — what [`get_key`] followed by
/// [`fast_key`] answers, without the `Vec<Content>` in between (and, for a text key,
/// without the copy `get_key` makes of it).
#[must_use]
pub fn fast_key_of<'a>(rec: &DbRef, stores: &'a [Store], keys: &[Key]) -> Option<FastKey<'a>> {
    let [k] = keys else { return None };
    let s = store(rec, stores);
    let pos = u32::from(k.position);
    let at = rec.pos + pos;
    Some(match k.type_nr.abs() {
        1 => FastKey::Int(pos, s.get_int(rec.rec, at)),
        2 => FastKey::Long(pos, s.get_long(rec.rec, at)),
        8 => FastKey::I32(pos, i64::from(s.get_i32_raw(rec.rec, at))),
        12 => FastKey::U32(pos, i64::from(s.get_u32_raw(rec.rec, at))),
        11 => FastKey::ShortRaw(
            pos,
            k.start,
            i64::from(s.get_short_full(rec.rec, at, k.start)),
        ),
        6 => FastKey::Str(pos, s.get_str(s.get_u32_raw(rec.rec, at))),
        _ => return None,
    })
}

/// [`fast_order`] for a record's own key: the comparator an INSERT searches with.
#[must_use]
pub fn fast_order_of<'a>(rec: &DbRef, stores: &'a [Store], keys: &[Key]) -> Option<FastOrder<'a>> {
    if !fast_order_enabled() {
        return None;
    }
    Some(FastOrder {
        key: fast_key_of(rec, stores, keys)?,
        descending: keys[0].type_nr < 0,
        verify: keyed_verify(),
    })
}

impl FastOrder<'_> {
    /// How the key orders against the record at `(rec, base)` of `s` — the answer
    /// [`key_compare`] gives for the same pair.
    // Measured: as a hint this was declined, and the out-of-line copy re-dispatched on the
    // key's kind per bucket or per comparison (`bench/portal/analysis/keyed.md`, L5).
    #[allow(clippy::inline_always)]
    #[inline(always)]
    #[must_use]
    pub fn compare(&self, s: &Store, rec: u32, base: u32) -> Ordering {
        let c = self.key.order(s, rec, base);
        if self.descending { c.reverse() } else { c }
    }
}

/// Order `recs` as `sort_by(`[`compare`]`)` would — DECORATED: with one key of a width
/// [`fast_key_of`] reads, each record's key is read ONCE into a `(key, index)` pair and the
/// pairs are sorted, where the comparator form resolved both records' stores and dispatched
/// on the key's kind per comparison — 54 % of a `for e in hash` walk, whose order is built
/// per pass (`bench/portal/analysis/keyed.md` L8).  The index is the tie-break, so equal keys
/// keep their input order exactly as the stable sort kept it (a hash has none: its keys are
/// unique).  A COMPOUND key of two to four integer parts is decorated the same way, its parts
/// read into one array per record ([`compound_order`]).  A float or text part, a single 1-byte
/// key and a longer key take the comparator.
///
/// `LOFT_NO_FAST_ORDER=1` takes the comparator for every key; `LOFT_KEYED_VERIFY=1` checks
/// the decorated order against [`compare`] pair by pair.
///
/// # Panics
/// Under `LOFT_KEYED_VERIFY=1`, when the decorated order disagrees with [`compare`] — the
/// falsifier, naming both records.
pub fn sort_records(recs: &mut Vec<DbRef>, stores: &[Store], keys: &[Key]) {
    let order = if fast_order_enabled() {
        match keys {
            [k] => decorated_order(recs, stores, k),
            [_, _] => compound_order::<2>(recs, stores, keys),
            [_, _, _] => compound_order::<3>(recs, stores, keys),
            [_, _, _, _] => compound_order::<4>(recs, stores, keys),
            _ => None,
        }
    } else {
        None
    };
    if let Some(order) = order {
        let sorted: Vec<DbRef> = order.iter().map(|&i| recs[i as usize]).collect();
        if keyed_verify() {
            for w in sorted.windows(2) {
                assert_ne!(
                    compare(&w[0], &w[1], stores, keys),
                    Ordering::Greater,
                    "LOFT_KEYED_VERIFY: the decorated sort put {:?} before {:?}, which keys::compare orders after it",
                    w[0],
                    w[1]
                );
            }
        }
        *recs = sorted;
        return;
    }
    recs.sort_by(|a, b| compare(a, b, stores, keys));
}

/// The order of `recs` under the one key `k`, as indices into `recs`, or `None` for a key
/// width [`fast_key_of`] does not read.
/// One part of a compound key as an `i64` that orders the way [`compare_ref`] orders the
/// part — the same read, widened — with a descending part as `!v`, which reverses the order
/// of every `i64` without overflow (the null sentinel `i64::MIN` lands last, where the
/// reversed comparison puts it).  `None` for a kind not read as an integer.
pub fn int_key_part(s: &Store, rec: &DbRef, k: &Key) -> Option<i64> {
    let at = rec.pos + u32::from(k.position);
    let v = match k.type_nr.abs() {
        1 => s.get_int(rec.rec, at),
        2 => s.get_long(rec.rec, at),
        8 => i64::from(s.get_i32_raw(rec.rec, at)),
        12 => i64::from(s.get_u32_raw(rec.rec, at)),
        9 => i64::from(s.get_short(rec.rec, at, k.start)),
        10 => i64::from(s.get_byte(rec.rec, at, k.start)),
        11 => i64::from(s.get_short_full(rec.rec, at, k.start)),
        _ => return None,
    };
    Some(if k.type_nr < 0 { !v } else { v })
}

/// [`decorated_order`] for a compound key of `N` integer parts: each record's parts read once
/// into `([i64; N], index)`, the arrays sorted lexicographically — [`compare`]'s order, part by
/// part, each in its own direction — with the index as the tie-break.  `None` when a part is
/// not an integer kind, decided before any record is read.
fn compound_order<const N: usize>(
    recs: &[DbRef],
    stores: &[Store],
    keys: &[Key],
) -> Option<Vec<u32>> {
    if !keys
        .iter()
        .all(|k| matches!(k.type_nr.abs(), 1 | 2 | 8 | 9 | 10 | 11 | 12))
    {
        return None;
    }
    let mut pairs: Vec<([i64; N], u32)> = Vec::with_capacity(recs.len());
    for (i, r) in recs.iter().enumerate() {
        let s = store(r, stores);
        let mut key = [0_i64; N];
        for (part, k) in key.iter_mut().zip(keys) {
            *part = int_key_part(s, r, k)?;
        }
        pairs.push((key, i as u32));
    }
    pairs.sort_unstable();
    Some(pairs.into_iter().map(|(_, i)| i).collect())
}

fn decorated_order(recs: &[DbRef], stores: &[Store], k: &Key) -> Option<Vec<u32>> {
    let keys = std::slice::from_ref(k);
    let descending = k.type_nr < 0;
    if k.type_nr.abs() == 6 {
        let mut pairs: Vec<(&str, u32)> = Vec::with_capacity(recs.len());
        for (i, r) in recs.iter().enumerate() {
            let Some(FastKey::Str(_, v)) = fast_key_of(r, stores, keys) else {
                return None;
            };
            pairs.push((v, i as u32));
        }
        // `text_key_cmp`, the order `compare_ref` answers: a null text first (`@FR-E-NullArg`)
        // — a plain `&str` sort put the `"\0"` sentinel after `""`.
        if descending {
            pairs.sort_unstable_by(|a, b| text_key_cmp(b.0, a.0).then(a.1.cmp(&b.1)));
        } else {
            pairs.sort_unstable_by(|a, b| text_key_cmp(a.0, b.0).then(a.1.cmp(&b.1)));
        }
        return Some(pairs.into_iter().map(|(_, i)| i).collect());
    }
    let mut pairs: Vec<(i64, u32)> = Vec::with_capacity(recs.len());
    for (i, r) in recs.iter().enumerate() {
        let v = match fast_key_of(r, stores, keys)? {
            FastKey::Int(_, v)
            | FastKey::Long(_, v)
            | FastKey::I32(_, v)
            | FastKey::U32(_, v)
            | FastKey::ShortRaw(_, _, v) => v,
            FastKey::Str(..) => return None,
        };
        pairs.push((v, i as u32));
    }
    if descending {
        pairs.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    } else {
        pairs.sort_unstable();
    }
    Some(pairs.into_iter().map(|(_, i)| i).collect())
}

/// How lookup `key` orders against `record`: through `fast` where the search resolved one,
/// through [`key_compare`] otherwise — the ONE comparison a keyed search makes, so the
/// pre-resolved form and its verification cannot be spelled differently per search.
// Measured: as a hint this was declined, and a search then paid a call per comparison
// (`bench/portal/analysis/keyed.md`, L5).
#[allow(clippy::inline_always)]
#[inline(always)]
#[must_use]
pub fn order_key(
    fast: Option<&FastOrder>,
    key: &[Content],
    record: &DbRef,
    stores: &[Store],
    keys: &[Key],
) -> Ordering {
    let Some(f) = fast else {
        return key_compare(key, record, stores, keys);
    };
    let c = f.compare(store(record, stores), record.rec, record.pos);
    if f.verify {
        verify_order(c, key_compare(key, record, stores, keys), record);
    }
    c
}

/// [`order_key`] for an INSERT, whose key is the new record's own: how `rec` orders
/// against `other`, through `fast` (resolved from `rec` by [`fast_order_of`]) or through
/// [`compare`].
// Measured: as a hint this was declined, and a search then paid a call per comparison
// (`bench/portal/analysis/keyed.md`, L5).
#[allow(clippy::inline_always)]
#[inline(always)]
#[must_use]
pub fn order_record(
    fast: Option<&FastOrder>,
    rec: &DbRef,
    other: &DbRef,
    stores: &[Store],
    keys: &[Key],
) -> Ordering {
    let Some(f) = fast else {
        return compare(rec, other, stores, keys);
    };
    let c = f.compare(store(other, stores), other.rec, other.pos);
    if f.verify {
        verify_order(c, compare(rec, other, stores, keys), other);
    }
    c
}

/// `LOFT_KEYED_VERIFY`'s check of one pre-resolved comparison: `fast` is what
/// [`FastOrder::compare`] answered for `record`, `general` what the general comparator
/// answers for the same pair.
///
/// # Panics
/// When the two disagree — the fast path would have ordered a collection differently.
pub fn verify_order(fast: Ordering, general: Ordering, record: &DbRef) {
    assert!(
        fast == general,
        "LOFT_KEYED_VERIFY: the pre-resolved comparator answered {fast:?} where the general \
         one answers {general:?} (record {}:{}+{})",
        record.store_nr,
        record.rec,
        record.pos,
    );
}

fn compare_ref(r1: &DbRef, r2: &DbRef, stores: &[Store], key: &Key, p1: u32, p2: u32) -> Ordering {
    let s = store(r1, stores);
    let c = match key.type_nr.abs() {
        1 => s.get_int(r1.rec, p1).cmp(&s.get_int(r2.rec, p2)),
        2 => s.get_long(r1.rec, p1).cmp(&s.get_long(r2.rec, p2)),
        3 => single_cmp(s.get_single(r1.rec, p1), s.get_single(r2.rec, p2)),
        4 => float_cmp(s.get_float(r1.rec, p1), s.get_float(r2.rec, p2)),
        6 => text_key_cmp(
            s.get_str(s.get_u32_raw(r1.rec, p1)),
            s.get_str(s.get_u32_raw(r2.rec, p2)),
        ),
        8 => s.get_i32_raw(r1.rec, p1).cmp(&s.get_i32_raw(r2.rec, p2)),
        // The unsigned 4-byte encoding must ORDER unsigned too: compared as `i32`,
        // every key at or above 2147483648 sorts below every key below it.
        12 => s.get_u32_raw(r1.rec, p1).cmp(&s.get_u32_raw(r2.rec, p2)),
        9 => s
            .get_short(r1.rec, p1, key.start)
            .cmp(&s.get_short(r2.rec, p2, key.start)),
        10 => s
            .get_byte(r1.rec, p1, key.start)
            .cmp(&s.get_byte(r2.rec, p2, key.start)),
        11 => s
            .get_short_full(r1.rec, p1, key.start)
            .cmp(&s.get_short_full(r2.rec, p2, key.start)),
        _ => s
            .get_byte(r1.rec, p1, key.start)
            .cmp(&s.get_byte(r2.rec, p2, key.start)),
    };
    if key.type_nr < 0 { c.reverse() } else { c }
}

#[must_use]
pub fn get_key(record: &DbRef, stores: &[Store], keys: &[Key]) -> Vec<Content> {
    let mut result = Vec::new();
    for k in keys {
        let p = record.pos + u32::from(k.position);
        match k.type_nr.abs() {
            1 => {
                let v = store(record, stores).get_int(record.rec, p);
                result.push(Content::Long(v));
            }
            2 => {
                let v = store(record, stores).get_long(record.rec, p);
                result.push(Content::Long(v));
            }
            // A `single` / `float` key.  Without these two arms the width fell to the
            // catch-all below, which reads ONE BYTE and calls it a `Content::Long` — so
            // every key whose low byte is zero (0.5, 1.5, 2.0, … — almost every float a
            // program writes) became the SAME key.  `compare_key` then had no
            // `(Content::Long, 3|4)` arm either and compared that byte, answering Equal
            // for every pair: a `sorted<T[k]>` collapsed to its LAST insert, and a
            // `hash<T[k]>` lookup hashed a byte where `hash_ref` hashes nothing, so it
            // probed the wrong bucket and missed records that were present.  The
            // comparator arms for both widths already existed; only the reader was short.
            3 => {
                let v = store(record, stores).get_single(record.rec, p);
                result.push(Content::Single(v));
            }
            4 => {
                let v = store(record, stores).get_float(record.rec, p);
                result.push(Content::Float(v));
            }
            6 => {
                let v =
                    store(record, stores).get_str(store(record, stores).get_u32_raw(record.rec, p));
                result.push(Content::Str(Str::new(v)));
            }
            8 => {
                let v = store(record, stores).get_i32_raw(record.rec, p);
                result.push(Content::Long(i64::from(v)));
            }
            12 => {
                let v = store(record, stores).get_u32_raw(record.rec, p);
                result.push(Content::Long(i64::from(v)));
            }
            9 => {
                let v = store(record, stores).get_short(record.rec, p, k.start);
                result.push(Content::Long(i64::from(v)));
            }
            10 => {
                let v = store(record, stores).get_byte(record.rec, p, k.start);
                result.push(Content::Long(i64::from(v)));
            }
            11 => {
                let v = store(record, stores).get_short_full(record.rec, p, k.start);
                result.push(Content::Long(i64::from(v)));
            }
            _ => {
                let v = store(record, stores).get_byte(record.rec, p, k.start);
                result.push(Content::Long(i64::from(v)));
            }
        }
    }
    result
}

/// Write `values` into `record`'s key fields — the inverse of [`get_key`], one width per arm
/// it reads.  `Col-Assign`: a keyed assignment places its copy under the
/// SUBSCRIPT, so the copy's key fields must say what the subscript said before the record is
/// linked.  A text key's previous string is released first: the copy owns it alone.
pub fn set_key(record: &DbRef, stores: &mut [Store], keys: &[Key], values: &[Content]) {
    let st = &mut stores[record.store_nr as usize];
    for (k, v) in keys.iter().zip(values) {
        let p = record.pos + u32::from(k.position);
        let rec = record.rec;
        match (k.type_nr.abs(), v) {
            (1, Content::Long(l)) => {
                st.set_int(rec, p, *l);
            }
            (2, Content::Long(l)) => {
                st.set_long(rec, p, *l);
            }
            (3, Content::Single(f)) => {
                st.set_single(rec, p, *f);
            }
            (4, Content::Float(f)) => {
                st.set_float(rec, p, *f);
            }
            (6, Content::Str(s)) => {
                let old = st.get_u32_raw(rec, p);
                if old != 0 {
                    st.delete(old);
                }
                let s_pos = st.set_str(s.str());
                st.set_u32_raw(rec, p, s_pos);
            }
            (8, Content::Long(l)) => {
                st.set_i32_raw(rec, p, *l as i32);
            }
            (12, Content::Long(l)) => {
                st.set_u32_raw(rec, p, *l as u32);
            }
            (9, Content::Long(l)) => {
                st.set_short(rec, p, k.start, *l as i32);
            }
            (11, Content::Long(l)) => {
                st.write(rec, p, (*l as i32 - k.start) as u16);
            }
            (_, Content::Long(l)) => {
                st.set_byte(rec, p, k.start, *l as i32);
            }
            _ => {}
        }
    }
}

#[must_use]
pub fn get_simple(record: &DbRef, stores: &[Store], keys: &[Key]) -> Vec<Simple> {
    let mut result = Vec::new();
    let k = get_key(record, stores, keys);
    for f in k {
        match f {
            Content::Long(l) => result.push(Simple::Number(l)),
            Content::Str(s) => result.push(Simple::Text(crate::text_null::own(s.str()))),
            _ => {}
        }
    }
    result
}

#[inline]
#[must_use]
pub fn hash(rec: &DbRef, stores: &[Store], keys: &[Key], seed: u64) -> u64 {
    let mut hasher = seeded_hasher(seed);
    for key in keys {
        let pos = rec.pos + u32::from(key.position);
        hash_ref(rec, stores, key, pos, &mut hasher);
    }
    hasher.finish()
}

/// [`key_hash`] of a key that is ONE integer value — the same digest, for a caller that
/// holds the value and not a `Content` of it (`hash::find_long`).
#[inline]
#[must_use]
pub fn long_hash(value: i64, seed: u64) -> u64 {
    let mut hasher = seeded_hasher(seed);
    hasher.write_i64(value);
    hasher.finish()
}

/// [`key_hash`] of a key that is ONE text value — the same digest, for a caller that holds
/// the text and not a `Content` of it (`hash::find_str`).
#[inline]
#[must_use]
pub fn str_hash(value: &str, seed: u64) -> u64 {
    let mut hasher = seeded_hasher(seed);
    hasher.write_str(crate::text_null::digest_text(value));
    hasher.finish()
}

/// [`key_hash`] of a key whose every part is an integer value — the same digest, for a
/// caller that holds the parts and not `Content`s of them (`hash::entry_ints`).
#[inline]
#[must_use]
pub fn ints_hash(values: &[i64], seed: u64) -> u64 {
    let mut hasher = seeded_hasher(seed);
    for v in values {
        hasher.write_i64(*v);
    }
    hasher.finish()
}

/// The digest `@FR-S-Digest` defines: SipHash-1-3 over the seed and the decoded key fields.
#[inline]
#[must_use]
pub fn key_hash(key: &[Content], seed: u64) -> u64 {
    let mut hasher = seeded_hasher(seed);
    for k in key {
        match k {
            Content::Long(l) => hasher.write_i64(*l),
            Content::Str(s) => hasher.write_str(crate::text_null::digest_text(s.str())),
            _ => (),
        }
    }
    hasher.finish()
}

#[inline]
fn hash_ref(r: &DbRef, stores: &[Store], key: &Key, p: u32, hasher: &mut SipHasher13) {
    let s = store(r, stores);
    match key.type_nr.abs() {
        1 => hasher.write_i64(s.get_int(r.rec, p)),
        2 => hasher.write_i64(s.get_long(r.rec, p)),
        3 | 4 => (),
        6 => hasher.write_str(crate::text_null::digest_text(
            s.get_str(s.get_u32_raw(r.rec, p)),
        )),
        // Narrow-integer key storage (Parts::Int / IntRaw / Short / ShortRaw / Byte).
        // Each yields an i64 view so the hash matches `get_key`'s
        // Content::Long(i64) reconstruction at the lookup site.
        8 => hasher.write_i64(i64::from(s.get_i32_raw(r.rec, p))),
        // Sign-extending this one hashes the probe value 3000000000 as -1294967296,
        // which lands in a different bucket than the stored record: the lookup then
        // answers `null` for a record the collection's own iteration yields.
        12 => hasher.write_i64(i64::from(s.get_u32_raw(r.rec, p))),
        9 => hasher.write_i64(i64::from(s.get_short(r.rec, p, key.start))),
        10 => hasher.write_i64(i64::from(s.get_byte(r.rec, p, key.start))),
        // `Parts::ShortRaw` stores `(val - min) as u16` with no null sentinel, so it
        // decodes as `read + min` — the `get_short_full` its own writer is paired with
        // (loft#812).
        11 => hasher.write_i64(i64::from(s.get_short_full(r.rec, p, key.start))),
        _ => hasher.write_i64(i64::from(s.get_byte(r.rec, p, key.start))),
    }
}

/// The development hang guard's ceiling, in executed operations (loft#919).
///
/// The interpreter counts operations under debug assertions and panics with the last
/// sixteen — the instrument that names the loop a hang is spinning in. A count cannot
/// tell a long run from a hung one, so the ceiling sits far above anything the project's
/// own suite executes and is worth roughly a minute of debug-assertion interpretation:
/// long enough that reaching it means something is wrong, short enough to beat the
/// 300-second test watchdog and report which ops rather than just "timed out".
pub const DEFAULT_MAX_OPS: u64 = 4_000_000_000;

/// `LOFT_MAX_OPS=<count|0>` — raise, lower, or switch off that ceiling.
///
/// `0` removes it (a genuinely long run then relies on `LOFT_TIMEOUT`). An unparseable
/// value is reported and the default is kept: a typo in a limit must not silently remove
/// the limit, the same rule `LOFT_MEMORY_LIMIT` follows.
#[must_use]
pub fn max_ops() -> u64 {
    static MAX: OnceLock<u64> = OnceLock::new();
    *MAX.get_or_init(|| {
        let Some(v) = env_value("LOFT_MAX_OPS") else {
            return DEFAULT_MAX_OPS;
        };
        if let Ok(n) = v.trim().parse::<u64>() {
            n
        } else {
            crate::loft_eprintln!(
                "loft: LOFT_MAX_OPS='{v}' is not a count (try 4000000000 or 0) — \
                 keeping the default {DEFAULT_MAX_OPS}"
            );
            DEFAULT_MAX_OPS
        }
    })
}

#[cfg(test)]
mod text_view_owned {
    /// `Str::to_string` is one copy of what `Display` writes — the same bytes for plain,
    /// multi-byte, empty and null texts, and for a view that points nowhere.
    #[test]
    fn a_text_view_owned_is_what_display_writes() {
        // Owned copies: the null text is an ADDRESS (`text_null::is_null`), and a `"\0"`
        // literal in this crate may be merged with that very static.
        for text in ["plain", "héllo wörld ✓", "", "\0", "a\0b"].map(String::from) {
            let text = text.as_str();
            let view = super::Str::new(text);
            assert_eq!(view.to_string(), format!("{view}"), "{text:?}");
            assert_eq!(view.to_string(), text, "{text:?}");
        }
        let nowhere = super::Str {
            ptr: std::ptr::null(),
            len: 7,
        };
        assert_eq!(nowhere.to_string(), format!("{nowhere}"));
        assert_eq!(nowhere.to_string(), "");
    }
}

#[cfg(test)]
mod p355_large_str {

    use super::Str;

    /// @P355: `Str::str()` must NOT silently truncate a legitimately-large
    /// text.  A prior `self.len > 10_000_000` guard returned "" for any text
    /// over 10 MB on the universal correctness accessor — so `file(big)
    /// .content()` (and any >10 MB string) read back empty.  Verify a 12 MB
    /// backing buffer round-trips its full length.
    #[test]
    fn str_does_not_cap_large_text() {
        let big = "x".repeat(12_000_000);
        let s = Str::new(&big);
        assert_eq!(
            s.str().len(),
            12_000_000,
            "str() must return the full length, not cap at 10M"
        );
        assert_eq!(s.len, 12_000_000);
        // Just below and just above the old 10 MB cap both read fully.
        let at_cap = "y".repeat(10_485_760);
        assert_eq!(Str::new(&at_cap).str().len(), 10_485_760);
    }

    /// The cheap pointer guards are preserved: a null/dangling ptr (e.g. an
    /// empty Rust String's NonNull::dangling()) still reads back as "".
    #[test]
    fn str_empty_and_null_guard_preserved() {
        let empty = String::new(); // ptr = dangling (small, < 1<<16)
        let s = Str::new(&empty);
        assert_eq!(s.str(), "");
        let nullish = Str {
            ptr: std::ptr::null(),
            len: 5,
        };
        assert_eq!(nullish.str(), "");
    }
}

/// @PLN204 — `LOFT_WIDTH=32` puts every source, the stdlib too (@PLN217), under the 32-bit regime, as
/// if each file began with `#width 32` (a file's own `#width 64` still opts it out).  It is
/// how a program and the libraries it uses are tried under the regime on an ordinary CPU,
/// and how the C backend builds them for a 32-bit machine.
#[must_use]
pub fn width32_all() -> bool {
    std::env::var("LOFT_WIDTH").is_ok_and(|v| v.trim() == "32")
}

/// @PLN217 — the flag that put this build under the 32-bit regime when no width was asked for
/// (`--native-esp`: its processor is 32-bit), so a program that does not compile there is told
/// how to build as it was written.  `None` when the width was chosen.
#[must_use]
pub fn width32_implied_by() -> Option<String> {
    std::env::var("LOFT_WIDTH_IMPLIED_BY")
        .ok()
        .filter(|by| !by.is_empty() && width32_all())
}

/// `@FR-B-Copy` — a projection rebound into a KEPT local (loft#1522's veto) is copied as into an
/// owner, and the kept local's rebind releases a copy it displaces (`scopes`'s
/// `kept_displaced_free`).  **DEFAULT ON**; `LOFT_NO_KEPT_ELEMENT_COPY=1` binds the projection
/// plainly and drops nothing extra.
#[must_use]
pub fn kept_element_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_KEPT_ELEMENT_COPY"))
}

/// `@FR-B-Copy` — does a plain bind copy (the copy rule's two events, `WrittenThrough` and
/// `Written`, in the scope pass's view walk)?  **DEFAULT ON**; `LOFT_NO_COPY_RULE=1` leaves a
/// plain bind of a projection the view it was before the rule, on both backends: the falsifier of
/// every guard the rule owns, and the A/B a corpus runs to find the programs whose answer the
/// rule changes.
#[must_use]
pub fn copy_rule() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !env_set("LOFT_NO_COPY_RULE"))
}

/// Is `LOFT_POISON_CLAIM` set: is a hosted unit built to fill its claims as the interpreter does
/// (what `LOFT_HOSTED_VERIFY` compares by)?
#[must_use]
pub fn poison_claim() -> bool {
    std::env::var_os("LOFT_POISON_CLAIM").is_some()
}

/// Is `LOFT_C_TRACE_SITES` set: does an emitted C unit record every statement's line as its
/// frame's site, so `LOFT_ALLOC_TRACE` names each store by the line that made it, as the
/// interpreter does (`scripts/store_diff.py`, `scripts/c_alloc_diff.py` pair stores by it)?
/// Without it a line is recorded only before a statement that calls a frame.
#[must_use]
pub fn c_trace_sites() -> bool {
    std::env::var_os("LOFT_C_TRACE_SITES").is_some()
}

/// Is `LOFT_HOSTED_VERIFY` set: is each call into a compiled library artifact run compiled and
/// interpreted and compared (`state::hosted_verify`)?
#[must_use]
pub fn hosted_verify() -> bool {
    std::env::var_os("LOFT_HOSTED_VERIFY").is_some()
}

/// Is `LOFT_HOSTED_PLANT` set: is a hosted unit built with the verify's planted write?
#[must_use]
pub fn hosted_planted() -> bool {
    std::env::var_os("LOFT_HOSTED_PLANT").is_some()
}

/// Is `LOFT_NO_HANDOVER` set: is a hosted unit built without its loop-head safepoints
/// (`@PLN206 P7`), so a pause waits for the routine to return?  A bisect step, and the
/// measure of what the safepoints cost.
#[must_use]
pub fn no_handover() -> bool {
    std::env::var("LOFT_NO_HANDOVER").is_ok_and(|v| v != "0")
}

/// `LOFT_NO_CASCADE_IN_PLACE=1` — the value-struct copy pass rewrites a drop or copy cascade's
/// element binds as it does any other: a `vector<D>` of a value struct `D` with hooks then copies
/// each element before its release, and the copy is released again at its scope end.  The cure's
/// switch, so the store checker can be shown to report the defect (`@FR-H-DropOnce`).
#[must_use]
pub fn cascade_in_place_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_CASCADE_IN_PLACE"))
}

/// `LOFT_NO_UNWRAP_MEMBER_VIEW=1` — a read through a member of a `!`-unwrapped call result
/// (`mk(b)!.h.n`) copies the member out instead of reading it where it lives: the copy and the
/// call's record then each release the member's droppable.  The cure's switch, so the store
/// checker can be shown to report the defect the view prevents (`@FR-H-Elide`).
#[must_use]
pub fn unwrap_member_view_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_UNWRAP_MEMBER_VIEW"))
}

/// `LOFT_NO_BUFFER_MEMBER_VIEW=1` — a read through a member of a call result delivered in the
/// callee's return buffer (`mk().h.n` with `fn mk() -> S { a = S { … }; a }`) copies the member
/// out instead of reading it where it lives: the copy and the call's record then each release
/// the member's droppable.  The cure's switch, so the store checker can be shown to report the
/// defect the view prevents (`@FR-H-Elide`).
#[must_use]
pub fn buffer_member_view_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_BUFFER_MEMBER_VIEW"))
}

/// `LOFT_NO_YIELD_FN_REFUSE=1` — a `yield` of a fn value holding a closure this generator keeps
/// (`f = fn…; yield f`), or of a lambda capturing one, compiles as it did before loft#2909: the
/// consumer and the generator then both release the closure record.  The cure's switch, so the
/// store checker can be shown to report the defect the refusal prevents.
#[must_use]
pub fn yield_fn_refuse_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_YIELD_FN_REFUSE"))
}

/// `LOFT_NO_DISPLACED_CLOSURE_RELEASE=1` — an assignment of a fn local that is captured or
/// returned later leaks the call's closure it displaces (`f = made(1); f = made(2); f`).  The
/// cure's switch, so the store checker can be shown to report the leak (`@FR-L-CapOwn`).
#[must_use]
pub fn displaced_closure_release_off() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_set("LOFT_NO_DISPLACED_CLOSURE_RELEASE"))
}
