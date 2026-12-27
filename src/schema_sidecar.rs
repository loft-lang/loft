// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database subsystem (alloc / persistence / journal / snapshot / schema)
//
//! @PLN97 Phase D — the schema-description sidecar: a store's self-describing
//! layout identity.
//!
//! loft's store is ONE format — the durable file is bit-for-bit identical to the
//! in-memory store. This module does NOT touch that payload. It produces a
//! separate, self-describing descriptor (the `.dschema` sidecar) written BESIDE
//! the store, so a later build can read what layout the store was written under
//! and decide the reload/persistence **handoff**: hand over the raw store when
//! the layout is unchanged, or serialize-before-handoff / migrate when it moved.
//!
//! The version/identity is the RUNNING program's live type table (the in-memory
//! source of truth); the sidecar merely records it.

use crate::database::Stores;
use std::path::{Path, PathBuf};

/// The self-describing layout identity of a store: the compact
/// [`layout_algo_hash`](Stores::layout_algo_hash) (the quick identical-check) +
/// the per-type storage-layout dump (the basis for the change diff). This is the
/// content of the `.dschema` sidecar — the store payload is never touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutIdentity {
    /// Stable hash of the storage layout — changes iff the byte layout changes.
    pub layout_hash: u64,
    /// The per-type storage-layout dump (`Stores::layout_dump`) — one line per
    /// type, keyed by name; the basis for the added/dropped/changed diff.
    pub dump: String,
    /// @PLN102 arc-E F9 — the DEF-level facts the byte layout drops but that still
    /// change reinterpretation-safety: chiefly FULL-WIDTH nullability (`integer`
    /// vs `integer?` have a byte-identical `dump`, but a value equal to the null
    /// sentinel means "present" under one and "absent" under the other, so a raw
    /// handoff between them is unsafe). Computed from `Data` (`data_to_json` DOES
    /// serialize `Optional`, the storage table doesn't) via `layout_schema::of_scoped`.
    /// EMPTY when built without `Data` (the deep persistence sites) — an empty
    /// schema on EITHER side is grandfathered (the pre-F9 hash+dump verdict), so
    /// existing stores are never newly refused.
    pub schema: String,
    /// @PLN196 — the name of the store's root type, when the identity has one root; empty
    /// otherwise (a project baseline, or a version-1 sidecar).
    pub root: String,
    /// @PLN196 — the layout facts the dump does not render
    /// (`LayoutDesc::render_facts`): linkedness, nullability, reference targets, index
    /// groups.  Never part of the identity — `classify` does not read it — only of what an
    /// upgrade knows about the old layout.  Empty in a version-1 sidecar.
    pub facts: String,
    /// loft#2099 — the slot the store had in the program that wrote it.  A stored
    /// `reference<T>` names its target's store by slot number, so a loader that puts the
    /// store in another slot rewrites the references naming this one, and can tell them from
    /// references into other stores.  `None` in a version-1 sidecar and in a baseline.
    pub slot: Option<u16>,
    /// @PLN196 step 9 — the release of the program that wrote the store (its `loft.toml`
    /// `version`), which says which conversion steps the store still needs.  Empty when that
    /// program recorded none, in a version-1 sidecar and in a baseline.  Never part of the
    /// identity: two releases with one layout read each other's stores raw.
    pub version: String,
    /// @PLN196 step 9 (`@FR-L-Upgrade-Source`) — in a project BASELINE only: per computed
    /// field, the stored fields its default reads and the release that first recorded it,
    /// one line each (`Item.count <- inner.label since 2.0`).  `loft layout check` refuses a
    /// later release that drops one of them while older stores still need the value.  Empty
    /// in a store's sidecar.
    pub sources: String,
}

/// Where the default sources start, after the facts (a baseline only).
const SOURCES_FENCE: &str = "--sources--\n";

const SIDECAR_MAGIC: &str = "LOFT-DSCHEMA";
/// Version 2 adds the `root=` header and the facts section after the dump; a version-1
/// sidecar (neither) is still read.  Version 3 says the image stores a null text only as the
/// unset handle (`@FR-L-Null-Text`): in an older one a record holding one NUL byte is the null
/// text, and a load says so to the store ([`nul_is_null`]).  An older build reads a newer
/// sidecar as unreadable and refuses the store, which is the safe direction: it never reads
/// one raw.
const SIDECAR_VERSION: u32 = 3;

/// Does the sidecar `text` describe an image written before version 3, in which a record
/// holding one NUL byte is the null text?  A text that is no sidecar answers false.
#[must_use]
pub fn nul_is_null(text: &str) -> bool {
    text.strip_prefix(SIDECAR_MAGIC)
        .and_then(|t| t.strip_prefix(" v"))
        .and_then(|t| t.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|v| v.parse::<u32>().ok())
        .is_some_and(|v| v < 3)
}

/// [`nul_is_null`] for the sidecar beside the store image at `image` (`<image>.dschema`);
/// false when there is none.
#[must_use]
pub fn nul_is_null_beside(image: &Path) -> bool {
    crate::file_access::read_to_string(dschema_path(image)).is_ok_and(|t| nul_is_null(&t))
}

/// The text of the sidecar beside the store image at `image`; empty when none can be read.
#[must_use]
pub fn text_beside(image: &Path) -> String {
    crate::file_access::read_to_string(dschema_path(image)).unwrap_or_default()
}

/// Where the facts start, after the dump.
const FACTS_FENCE: &str = "--facts--\n";

impl LayoutIdentity {
    /// Build the identity from the live type table (the in-memory source of
    /// truth) for `roots` and every type they reference. The `schema` (F9) is
    /// EMPTY — use `layout_schema::of_scoped` where `Data` is available to also pin
    /// full-width nullability. An empty schema is grandfathered in [`classify`].
    #[must_use]
    pub fn of(stores: &Stores, roots: &[u16]) -> LayoutIdentity {
        let (root, facts) = Self::root_and_facts(stores, roots);
        LayoutIdentity {
            layout_hash: stores.layout_algo_hash(roots),
            dump: stores.layout_dump(roots),
            schema: String::new(),
            root,
            facts,
            slot: None,
            version: String::new(),
            sources: String::new(),
        }
    }

    /// The identity a store in `slot` writes beside itself: [`LayoutIdentity::of`] its type,
    /// plus the slot its references name it by.
    #[must_use]
    pub fn of_store(stores: &Stores, slot: u16, tp: u16) -> LayoutIdentity {
        let mut id = Self::of(stores, &[tp]);
        id.slot = Some(slot);
        id.version.clone_from(&stores.release().version);
        id
    }

    /// The root's name (one root only) and the facts of `roots`' closure.
    pub(crate) fn root_and_facts(stores: &Stores, roots: &[u16]) -> (String, String) {
        let root = match roots {
            [r] => stores.types[*r as usize].name.clone(),
            _ => String::new(),
        };
        (root, stores.layout_descriptor(roots).render_facts())
    }

    /// Serialize to the `.dschema` sidecar text — a SEPARATE file beside the
    /// store (the only on-disk addition; the payload stays byte-identical). A
    /// `schema=` line is emitted only when non-empty, so an all-non-null program
    /// round-trips byte-identically with the pre-F9 format.
    /// The text is `@FR-S-Sidecar`'s grammar.
    #[must_use]
    pub fn to_sidecar(&self) -> String {
        let schema_line = if self.schema.is_empty() {
            String::new()
        } else {
            format!("schema={}\n", self.schema)
        };
        if self.root.is_empty()
            && self.facts.is_empty()
            && self.slot.is_none()
            && self.version.is_empty()
            && self.sources.is_empty()
        {
            // Nothing version 2 adds: the version-1 text, byte for byte.
            return format!(
                "{SIDECAR_MAGIC} v1\nhash={}\n{schema_line}--\n{}",
                self.layout_hash, self.dump
            );
        }
        let mut root_line = if self.root.is_empty() {
            String::new()
        } else {
            format!("root={}\n", self.root)
        };
        if let Some(slot) = self.slot {
            use std::fmt::Write as _;
            let _ = writeln!(root_line, "slot={slot}");
        }
        if !self.version.is_empty() {
            use std::fmt::Write as _;
            let _ = writeln!(root_line, "version={}", self.version);
        }
        let sources = if self.sources.is_empty() {
            String::new()
        } else {
            format!("{SOURCES_FENCE}{}", self.sources)
        };
        format!(
            "{SIDECAR_MAGIC} v{SIDECAR_VERSION}\nhash={}\n{schema_line}{root_line}--\n{}{FACTS_FENCE}{}{sources}",
            self.layout_hash, self.dump, self.facts
        )
    }

    /// Parse a `.dschema` sidecar. `None` on a bad magic / unknown version /
    /// malformed content — the caller treats that as an incompatible store
    /// (reject-and-rebuild), never a silent misread. An ABSENT `schema=` line
    /// (a pre-F9 sidecar) parses to an empty schema — grandfathered, not rejected.
    #[must_use]
    pub fn from_sidecar(text: &str) -> Option<LayoutIdentity> {
        // `<MAGIC vN>\n<hash= / schema= header lines>\n--\n<DUMP>` — split on the
        // `\n--\n` fence, then parse the header lines (`schema=` optional).
        let (head, rest) = text.split_once("\n--\n")?;
        let mut lines = head.lines();
        let (magic, ver) = lines.next()?.split_once(" v")?;
        let ver = ver.parse::<u32>().ok()?;
        if magic != SIDECAR_MAGIC || !(1..=SIDECAR_VERSION).contains(&ver) {
            return None;
        }
        let mut layout_hash: Option<u64> = None;
        let mut schema = String::new();
        let mut root = String::new();
        let mut slot = None;
        let mut version = String::new();
        for line in lines {
            match line.split_once('=') {
                Some(("hash", v)) => layout_hash = Some(v.parse::<u64>().ok()?),
                Some(("schema", v)) => schema = v.to_string(),
                Some(("root", v)) if ver >= 2 => root = v.to_string(),
                Some(("slot", v)) if ver >= 2 => slot = Some(v.parse::<u16>().ok()?),
                Some(("version", v)) if ver >= 2 => version = v.to_string(),
                _ => return None, // an unknown header line — malformed
            }
        }
        let (dump, facts) = if ver >= 2 {
            let (d, f) = rest.split_once(FACTS_FENCE)?;
            (d.to_string(), f.to_string())
        } else {
            (rest.to_string(), String::new())
        };
        let (facts, sources) = match facts.split_once(SOURCES_FENCE) {
            Some((f, s)) => (f.to_string(), s.to_string()),
            None => (facts, String::new()),
        };
        Some(LayoutIdentity {
            layout_hash: layout_hash?,
            dump,
            schema,
            root,
            facts,
            slot,
            version,
            sources,
        })
    }
}

/// The per-type layout diff between a stored identity (OLD) and the running
/// program's identity (NEW), keyed by type name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LayoutDiff {
    /// Type names present in NEW only.
    pub added: Vec<String>,
    /// Type names present in OLD only.
    pub dropped: Vec<String>,
    /// Type names in both whose storage layout differs (a reshape).
    pub changed: Vec<String>,
    /// loft#2241 — the layouts agree once each `trie` written under a placement this build
    /// reads ([`crate::placement::TRIE_READS`]) is read as this build's.  A whole-image load
    /// still converts such a store; a paged reader reads it as written, under the old key
    /// reading.
    pub trie_v1: bool,
}

/// The reload/persistence handoff decision, comparing a stored identity (OLD,
/// from the sidecar) with the running program's identity (NEW).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handoff {
    /// Byte layout unchanged — hand over the RAW store (zero-copy, no migration).
    Identical,
    /// Layout changed — never a raw handoff.  The diff names the types for the load
    /// refusal; what an upgrade does is the upgrade map's (@PLN196).
    Changed(LayoutDiff),
}

/// Compare OLD (from the sidecar) with NEW (the running program). Equal hash +
/// dump → [`Handoff::Identical`] (the raw-handoff fast path); otherwise a
/// structured per-type diff. This is the handoff decision variable @PLN97 exists
/// to make sound — never a silent raw handoff across a changed layout.
/// The comparison `@FR-S-Gate` runs before a byte of an image is read under it.
#[must_use]
pub fn classify(old: &LayoutIdentity, new: &LayoutIdentity) -> Handoff {
    // @C152 — a store whose hashes were written under a placement this build reads
    // (`placement::HASH_READS`) is the same layout once those tokens are read as this build's:
    // its tables say their own layout, so it is handed over raw, never converted.
    let read = crate::placement::read_as_own(&old.dump);
    let same = (old.layout_hash == new.layout_hash && old.dump == new.dump)
        || (matches!(read, std::borrow::Cow::Owned(_)) && *read == new.dump);
    if same {
        // @PLN102 arc-E F9 — the byte layout matches, but a full-width `τ` vs `τ?`
        // reshape is byte-identical yet reinterpretation-UNSAFE. The `schema`
        // (nullability signature, from `Data`) catches it. Grandfather: if EITHER
        // side has no schema (a pre-F9 sidecar, or an identity built without
        // `Data`), fall back to the pre-F9 raw-safe verdict — never newly refuse an
        // existing store.
        if !old.schema.is_empty() && !new.schema.is_empty() && old.schema != new.schema {
            return Handoff::Changed(LayoutDiff {
                changed: vec!["@schema".to_string()],
                ..LayoutDiff::default()
            });
        }
        return Handoff::Identical;
    }
    let index = |d: &str| -> std::collections::BTreeMap<String, String> {
        d.lines()
            .filter_map(|l| {
                l.split_once('\t')
                    .map(|(n, r)| (n.to_string(), r.to_string()))
            })
            .collect()
    };
    let (o, n) = (index(&old.dump), index(&new.dump));
    let mut diff = LayoutDiff {
        trie_v1: crate::placement::trie_read_as_own(&read) == new.dump
            && (old.schema.is_empty() || new.schema.is_empty() || old.schema == new.schema),
        ..LayoutDiff::default()
    };
    for (name, row) in &n {
        match o.get(name) {
            None => diff.added.push(name.clone()),
            Some(orow) if orow != row => diff.changed.push(name.clone()),
            _ => {}
        }
    }
    for name in o.keys() {
        if !n.contains_key(name) {
            diff.dropped.push(name.clone());
        }
    }
    Handoff::Changed(diff)
}

// ── The `.dschema` sidecar file lifecycle (durable-store wiring) ─────────────

/// The `.dschema` sidecar path for a store at `store_path` — a SEPARATE file
/// beside the store (mirrors the `.dmeta` integrity sidecar; `x` → `x.dschema`).
/// The store payload is never touched.
#[must_use]
pub fn dschema_path(store_path: &Path) -> PathBuf {
    let mut p = store_path.as_os_str().to_owned();
    p.push(".dschema");
    PathBuf::from(p)
}

impl LayoutIdentity {
    /// Atomically write this identity to the `.dschema` sidecar beside the store
    /// (temp + rename — a torn write never yields a half-file). Call when a
    /// durable store is persisted; the store payload stays byte-identical.
    ///
    /// # Errors
    /// Propagates any `io::Error` creating, writing, syncing, or renaming the
    /// sidecar file.
    pub fn write_beside(&self, store_path: &Path) -> std::io::Result<()> {
        self.write_to(&dschema_path(store_path))
    }

    /// Atomically write this identity's sidecar text to `path` (temp + rename;
    /// creates the parent dir if needed). Shared by `write_beside` (the store
    /// sidecar) and `write_baseline` (the project layout lockfile).
    fn write_to(&self, path: &Path) -> std::io::Result<()> {
        let tmp = self.stage_to(path)?;
        crate::file_access::rename(&tmp, path)
    }

    /// The first half of [`Self::write_beside`]: the sidecar text written and synced to
    /// `<store>.dschema.tmp`, whose path is answered for the caller to rename into place.
    /// A store writer stages its image the same way and commits the two together, so a
    /// failure before the commit leaves the previous image and sidecar as they were
    /// (`@FR-S-Pair`).
    ///
    /// # Errors
    /// Propagates any `io::Error` creating, writing or syncing the temp file.
    pub fn stage_beside(&self, store_path: &Path) -> std::io::Result<PathBuf> {
        self.stage_to(&dschema_path(store_path))
    }

    fn stage_to(&self, path: &Path) -> std::io::Result<PathBuf> {
        use std::io::Write as _;
        if let Some(parent) = path.parent() {
            crate::file_access::create_dir_all(parent)?;
        }
        // `<path>.tmp` beside it, as `dschema_path` spells a sidecar.
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let mut f = crate::file_access::create(&tmp)?;
        f.write_all(self.to_sidecar().as_bytes())?;
        f.sync_all()?;
        Ok(tmp)
    }
}

/// The verdict of checking a store's `.dschema` against the running program's
/// layout identity — Phase D's load-time gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaVerdict {
    /// No recorded identity yet where none is owed: a project's first layout baseline.
    /// Never the answer for a store image — see [`SchemaVerdict::Bare`].
    Fresh,
    /// No `.dschema` beside a store image (a host's 403, 404 or 410 for a remote one): the image
    /// records no layout, so it is never read raw (`@FR-S-Gate`, `@FR-L-Sound`).
    Bare,
    /// The stored layout matches the running program's — safe RAW handoff.
    Match,
    /// The stored layout differs — never read raw; an upgrade (@PLN196) or a rebuild
    /// carries it across. Carries the per-type diff.
    Changed(LayoutDiff),
    /// The `.dschema` is present but unreadable (bad magic / version / format) —
    /// the store's layout is UNKNOWN, so it must not be read raw. Reject.
    Unreadable,
    /// @PLN196 step 9 — the store was written by a release older than the oldest this
    /// program reads (`Release::admits`), or a remote sidecar could not be fetched; carries
    /// the sentence the refusal prints.
    Refused(String),
}

impl SchemaVerdict {
    /// True iff the store can be read RAW without migration (`Fresh` / `Match`).
    #[must_use]
    pub fn is_raw_safe(&self) -> bool {
        matches!(self, SchemaVerdict::Fresh | SchemaVerdict::Match)
    }
}

/// Classify an already-read sidecar TEXT against the running program's identity
/// `current`. Used for a store's REMOTE `.dschema` fetched over HTTP (#522),
/// where there is no local path to hand [`check_file`]. `Unreadable` when `text`
/// is not a valid sidecar; the ABSENT case (no sidecar at all) is the caller's
/// to map to [`SchemaVerdict::Bare`].
///
/// `release` is the reading program's: a store written by a release older than the oldest
/// it reads is [`SchemaVerdict::Refused`] whatever its layout (@PLN196 step 9).
#[must_use]
pub fn verdict_for_sidecar_text(
    text: &str,
    current: &LayoutIdentity,
    release: &crate::database::Release,
) -> SchemaVerdict {
    let Some(stored) = LayoutIdentity::from_sidecar(text) else {
        return SchemaVerdict::Unreadable;
    };
    if let Err(why) = release.admits(&stored.version) {
        return SchemaVerdict::Refused(why);
    }
    match classify(&stored, current) {
        Handoff::Identical => SchemaVerdict::Match,
        Handoff::Changed(diff) => SchemaVerdict::Changed(diff),
    }
}

/// Read a recorded identity from `path` and compare it with the running
/// program's identity `current`. Shared by [`check_beside`] (a store's
/// `.dschema`) and [`check_against_baseline`] (the project layout lockfile).
///
/// # Errors
/// Propagates an `io::Error` reading the file (other than not-found → `Fresh`).
pub fn check_file(
    path: &Path,
    current: &LayoutIdentity,
    release: &crate::database::Release,
) -> std::io::Result<SchemaVerdict> {
    let text = match crate::file_access::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(SchemaVerdict::Fresh),
        // On a browser target `std::fs` is the TARGET declining, not the file being
        // unreadable — every path fails here.  Without the host arm this gate could
        // not run in a page at all: the caller turns an error into `Fresh` and
        // proceeds, so a store written with a different layout would be read at the
        // wrong stride by exactly the build least able to notice.
        Err(e) => match host_sidecar_text(path) {
            Some(t) => t,
            None => return Err(e),
        },
    };
    Ok(verdict_for_sidecar_text(&text, current, release))
}

/// The sidecar's text from the page's own filesystem, where this build has one.
///
/// Two arms so `check_file` above reads as one path — the shape
/// `store::host_image_bytes` and `paged_reader::host_bytes_at` already use.
#[cfg(host_fs)]
fn host_sidecar_text(path: &Path) -> Option<String> {
    crate::wasm::host_fs_read_text(path.to_str()?)
}
#[cfg(not(host_fs))]
fn host_sidecar_text(_path: &Path) -> Option<String> {
    None
}

/// The sidecar's text from either filesystem: the program's, else the page's own.  The
/// converter reads through this, so a page that `check_file` judged convertible can also
/// open what it is converting.
pub(crate) fn sidecar_text(path: &Path) -> Option<String> {
    crate::file_access::read_to_string(path)
        .ok()
        .or_else(|| host_sidecar_text(path))
}

/// Read the `.dschema` sidecar beside `store_path` and compare it with the
/// running program's identity `current`. A changed layout is DETECTED here —
/// never a silent raw handoff across a layout change (the @PLN97 gap). Also the
/// safety gate for a REMOTE store read (#522): a working-set loader must reject
/// a remote store whose layout identity differs, never range-read it raw.
///
/// An image with no sidecar is [`SchemaVerdict::Bare`]: it records no layout, so
/// nothing may read it raw (`@FR-S-Gate`).
///
/// # Errors
/// Propagates an `io::Error` reading the sidecar (other than not-found, which
/// yields [`SchemaVerdict::Bare`]).
pub fn check_beside(
    store_path: &Path,
    current: &LayoutIdentity,
    release: &crate::database::Release,
) -> std::io::Result<SchemaVerdict> {
    check_file(&dschema_path(store_path), current, release).map(|v| match v {
        SchemaVerdict::Fresh => SchemaVerdict::Bare,
        v => v,
    })
}

// ── Phase F — the committed layout baseline (developer surface) ─────────────
//
// The programmer edits their structs; `loft layout check` diffs the current layout
// against a committed BASELINE and reports what an upgrade of a store written under it
// would do, from the upgrade map (@PLN196, `crate::database::UpgradeMap`).

/// The project's committed layout baseline — `layout.lock` beside `loft.toml`, as
/// `loft.lock` is.  The compiler diffs the current type table against it to detect a schema
/// change; `accept` rewrites it.  It was `.loft/layout.lock`, inside the directory every loft
/// command fills with caches and every project ignores, so a baseline could never be
/// committed; [`read_baseline`] still reads one there when the new file is absent.
#[must_use]
pub fn baseline_path(project_dir: &Path) -> PathBuf {
    project_dir.join("layout.lock")
}

/// The baseline's text: [`baseline_path`], else the earlier `.loft/layout.lock`.
#[must_use]
pub fn read_baseline(project_dir: &Path) -> Option<String> {
    crate::file_access::read_to_string(baseline_path(project_dir))
        .or_else(|_| {
            crate::file_access::read_to_string(project_dir.join(".loft").join("layout.lock"))
        })
        .ok()
}

impl LayoutIdentity {
    /// Write this identity as the project layout baseline (the "accept" flow —
    /// call after the programmer has run/confirmed the migration).
    ///
    /// # Errors
    /// Propagates any `io::Error` writing the lockfile.
    pub fn write_baseline(&self, project_dir: &Path) -> std::io::Result<()> {
        self.write_to(&baseline_path(project_dir))
    }
}

/// Diff the running program's layout `current` against the committed baseline.
///
/// # Errors
/// Propagates an `io::Error` reading the lockfile (other than not-found → the
/// first build, `Fresh`).
pub fn check_against_baseline(
    project_dir: &Path,
    current: &LayoutIdentity,
) -> std::io::Result<SchemaVerdict> {
    let path = baseline_path(project_dir);
    let legacy = project_dir.join(".loft").join("layout.lock");
    let read = if !crate::file_access::exists(&path) && crate::file_access::exists(&legacy) {
        legacy
    } else {
        path
    };
    check_file(&read, current, &crate::database::Release::default())
}

/// Leads every computed `layout_schema::nullability_schema` so "computed, no nullable
/// fields" (this marker alone) is distinct from an ABSENT schema (`""`). Semicolon-joined so
/// the signature is a single sidecar line.
pub(crate) const SCHEMA_MARKER: &str = "nn/1";

// The facts about a persisted type the C backend and the run image both read: where its
// records hold stored references or a trie, and whether a load re-keys it.

/// the C backend\'s `holds_stored_refs` over the program's stores, for a reader without the C backend's context (the run
/// image's sidecars, @PLN91).
pub(crate) fn holds_stored_refs_in(stores: &crate::database::Stores, tp: u16) -> bool {
    use crate::database::Parts;
    fn walk(s: &crate::database::Stores, tp: u16, seen: &mut Vec<u16>) -> bool {
        if seen.contains(&tp) || usize::from(tp) >= s.types.len() {
            return false;
        }
        seen.push(tp);
        match &s.types[tp as usize].parts {
            Parts::DbRef => true,
            Parts::Struct(f) | Parts::EnumValue(_, f) => f.iter().any(|f| walk(s, f.content, seen)),
            Parts::Enum(v) => v.iter().any(|(t, _)| *t != u16::MAX && walk(s, *t, seen)),
            Parts::Vector(c)
            | Parts::Sorted(c, _)
            | Parts::Hash(c, _)
            | Parts::Index(c, _)
            | Parts::Ordered(c, _)
            | Parts::Array(c)
            | Parts::ChildRec(c)
            | Parts::Radix(c, _)
            | Parts::Trie(c, _) => walk(s, *c, seen),
            _ => false,
        }
    }
    walk(stores, tp, &mut Vec::new())
}

/// the C backend\'s `holds_trie` over the program's stores.
pub(crate) fn holds_trie_in(stores: &crate::database::Stores, tp: u16) -> bool {
    use crate::database::Parts;
    fn walk(s: &crate::database::Stores, tp: u16, seen: &mut Vec<u16>) -> bool {
        if seen.contains(&tp) || usize::from(tp) >= s.types.len() {
            return false;
        }
        seen.push(tp);
        match &s.types[tp as usize].parts {
            Parts::Trie(..) => true,
            Parts::Struct(f) | Parts::EnumValue(_, f) => f.iter().any(|f| walk(s, f.content, seen)),
            Parts::Enum(v) => v.iter().any(|(t, _)| *t != u16::MAX && walk(s, *t, seen)),
            Parts::Vector(c)
            | Parts::Sorted(c, _)
            | Parts::Hash(c, _)
            | Parts::Index(c, _)
            | Parts::Ordered(c, _)
            | Parts::Array(c)
            | Parts::ChildRec(c)
            | Parts::Radix(c, _) => walk(s, *c, seen),
            _ => false,
        }
    }
    walk(stores, tp, &mut Vec::new())
}

/// Does `tp`'s layout hold a collection whose key order moved (the C backend's `needs_rekey`)?
pub(crate) fn needs_rekey_in(stores: &crate::database::Stores, tp: u16) -> bool {
    crate::schema_sidecar::LayoutIdentity::of_store(stores, u16::MAX, tp)
        .dump
        .contains(crate::placement::KEY_ORDER)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(hash: u64, dump: &str) -> LayoutIdentity {
        LayoutIdentity {
            layout_hash: hash,
            dump: dump.to_string(),
            schema: String::new(),
            root: String::new(),
            facts: String::new(),
            slot: None,
            version: String::new(),
            sources: String::new(),
        }
    }

    /// Like `id`, but WITH an F9 nullability schema (`Data`-derived signature).
    fn id_schema(hash: u64, dump: &str, schema: &str) -> LayoutIdentity {
        LayoutIdentity {
            layout_hash: hash,
            dump: dump.to_string(),
            schema: schema.to_string(),
            root: String::new(),
            facts: String::new(),
            slot: None,
            version: String::new(),
            sources: String::new(),
        }
    }

    #[test]
    fn identical_when_hash_and_dump_match() {
        let a = id(42, "A\tsize=4\tstruct{}\nB\tsize=8\tstruct{}\n");
        assert_eq!(classify(&a, &a.clone()), Handoff::Identical);
    }

    #[test]
    fn detects_added_dropped_changed() {
        let old = id(1, "A\tsize=4\tstruct{x@0:integer}\nB\tsize=8\tstruct{}\n");
        // A reshaped (a field grew), B dropped, C added.
        let new = id(2, "A\tsize=8\tstruct{x@0:long}\nC\tsize=4\tstruct{}\n");
        let Handoff::Changed(d) = classify(&old, &new) else {
            panic!("expected Changed");
        };
        assert_eq!(d.added, vec!["C".to_string()]);
        assert_eq!(d.dropped, vec!["B".to_string()]);
        assert_eq!(d.changed, vec!["A".to_string()]);
    }

    #[test]
    fn add_only_and_drop_only_are_told_apart() {
        let base = "A\tsize=4\tstruct{}\n";
        let add_only = classify(
            &id(1, base),
            &id(2, "A\tsize=4\tstruct{}\nB\tsize=4\tstruct{}\n"),
        );
        let drop_only = classify(
            &id(2, "A\tsize=4\tstruct{}\nB\tsize=4\tstruct{}\n"),
            &id(1, base),
        );
        match (add_only, drop_only) {
            (Handoff::Changed(a), Handoff::Changed(d)) => {
                assert!(!a.added.is_empty() && a.dropped.is_empty());
                assert!(!d.dropped.is_empty() && d.added.is_empty());
            }
            _ => panic!("expected Changed"),
        }
    }

    /// @PLN97 F9 — the layout identity pins host endianness: two stores with an
    /// identical byte layout but written on opposite-endian hosts must NEVER hand
    /// over raw. Proven without a big-endian machine — the `@endian` line is the
    /// only difference, and even under a (hypothetical) hash COLLISION the dump
    /// compare still refuses the raw handoff and names `@endian` as the change.
    #[test]
    fn endian_flip_is_never_a_raw_handoff() {
        let types = "A\tsize=4\tstruct{x@0:integer}\n";
        let little = id(7, &format!("@endian\tlittle\n{types}"));
        let big = id(7, &format!("@endian\tbig\n{types}")); // same hash ON PURPOSE
        let Handoff::Changed(d) = classify(&little, &big) else {
            panic!("a cross-endian store must never classify Identical");
        };
        assert_eq!(
            d.changed,
            vec!["@endian".to_string()],
            "the endian flip must be visible in the diff"
        );
        assert!(d.added.is_empty() && d.dropped.is_empty());
    }

    /// @PLN102 arc-E F9 — a full-width `integer` vs `integer?` reshape is BYTE-IDENTICAL
    /// (same hash, same dump), so only the `schema` (nullability signature) can catch it.
    /// A value equal to the null sentinel means "present" under `integer` and "absent"
    /// under `integer?`, so the raw handoff must be refused.
    #[test]
    fn not_null_flip_is_never_a_raw_handoff() {
        let dump = "A\tsize=8\tstruct{i@0:integer}\n"; // identical bytes either way
        // `A { i: integer }` — COMPUTED, no nullable fields (marker only).
        let non_null = id_schema(7, dump, SCHEMA_MARKER);
        // `A { i: integer? }` — same byte layout, nullable field recorded.
        let nullable = id_schema(7, dump, &format!("{SCHEMA_MARKER};A:i"));
        let Handoff::Changed(d) = classify(&non_null, &nullable) else {
            panic!("a τ vs τ? reshape must never classify Identical");
        };
        assert_eq!(d.changed, vec!["@schema".to_string()]);
        // and the reverse direction is equally refused
        assert!(matches!(
            classify(&nullable, &non_null),
            Handoff::Changed(_)
        ));
    }

    /// @PLN102 arc-E F9 grandfather — an identity with NO schema (a pre-F9 sidecar, or
    /// one built without `Data` at the deep persistence sites) falls back to the pre-F9
    /// hash+dump verdict, so an EXISTING store is never newly refused.
    #[test]
    fn absent_schema_is_grandfathered() {
        let dump = "A\tsize=8\tstruct{i@0:integer}\n";
        // OLD sidecar has no schema; NEW program computed one — still Identical (raw-safe).
        assert_eq!(
            classify(
                &id(7, dump),
                &id_schema(7, dump, &format!("{SCHEMA_MARKER};A:i"))
            ),
            Handoff::Identical
        );
        // both absent → Identical (the pre-F9 world)
        assert_eq!(classify(&id(7, dump), &id(7, dump)), Handoff::Identical);
        // both COMPUTED-empty (no nullable fields either side) → Identical
        assert_eq!(
            classify(
                &id_schema(7, dump, SCHEMA_MARKER),
                &id_schema(7, dump, SCHEMA_MARKER)
            ),
            Handoff::Identical
        );
    }

    #[test]
    fn sidecar_round_trips() {
        let a = id(0xdead_beef, "A\tsize=4\tstruct{x@0:integer}\n");
        assert_eq!(LayoutIdentity::from_sidecar(&a.to_sidecar()), Some(a));
        // and a WITH-schema identity round-trips too (the new `schema=` line)
        let b = id_schema(0xfeed, "A\tsize=8\tstruct{i@0:integer}\n", "A:i");
        assert_eq!(LayoutIdentity::from_sidecar(&b.to_sidecar()), Some(b));
        // and a current one, with its root and facts
        let mut c = id_schema(0xbeef, "A\tsize=8\tstruct{i@0:integer}\n", "nn/1;A:i");
        c.root = "A".to_string();
        c.facts = "A.i\tnullable\n".to_string();
        c.slot = Some(7);
        let text = c.to_sidecar();
        assert!(text.starts_with("LOFT-DSCHEMA v3\n"), "{text}");
        assert_eq!(LayoutIdentity::from_sidecar(&text), Some(c));
        // a current sidecar's image stores a null text as the unset handle
        assert!(!nul_is_null(&text));
    }

    /// `@FR-L-Null-Text` — an image whose sidecar predates version 3 may hold a null text as
    /// a record of one NUL byte; a current one never does, and a text that is no sidecar
    /// says nothing about it.
    #[test]
    fn a_sidecar_before_version_3_reads_a_nul_record_as_null() {
        assert!(nul_is_null("LOFT-DSCHEMA v1\nhash=1\n--\n"));
        assert!(nul_is_null("LOFT-DSCHEMA v2\nhash=1\n--\n"));
        assert!(!nul_is_null("LOFT-DSCHEMA v3\nhash=1\n--\n"));
        assert!(!nul_is_null("LOFT-DSCHEMA v12\nhash=1\n--\n"));
        assert!(!nul_is_null("garbage"));
    }

    #[test]
    fn bad_sidecar_rejects() {
        assert!(LayoutIdentity::from_sidecar("garbage").is_none());
        assert!(LayoutIdentity::from_sidecar("LOFT-DSCHEMA v999\nhash=1\n--\n").is_none());
        // a root line belongs to version 2, and version 2 has a facts fence
        assert!(LayoutIdentity::from_sidecar("LOFT-DSCHEMA v1\nhash=1\nroot=A\n--\n").is_none());
        assert!(LayoutIdentity::from_sidecar("LOFT-DSCHEMA v2\nhash=1\n--\nA\n").is_none());
        assert!(LayoutIdentity::from_sidecar("OTHER v1\nhash=1\n--\n").is_none());
    }

    /// The full `.dschema` lifecycle: write beside a store path, then re-check —
    /// matching identity → raw-safe; a changed layout → detected (not a silent
    /// raw handoff).
    #[test]
    fn dschema_lifecycle_beside_a_store() {
        let dir = std::env::temp_dir();
        let store = dir.join(format!("loft_dschema_test_{}.store", std::process::id()));
        let side = dschema_path(&store);
        let _ = crate::file_access::remove_file(&side);

        let a = id(111, "W\tsize=4\tstruct{x@0:integer}\n");
        // No sidecar → Bare: an image that records no layout is never read raw.
        let v = check_beside(&store, &a, &crate::database::Release::default()).unwrap();
        assert_eq!(v, SchemaVerdict::Bare);
        assert!(!v.is_raw_safe());

        // Persist the identity beside the store.
        a.write_beside(&store).unwrap();
        assert!(
            crate::file_access::exists(&side),
            "the .dschema sidecar was written beside the store"
        );

        // Same identity → raw-safe handoff.
        let v = check_beside(&store, &a, &crate::database::Release::default()).unwrap();
        assert_eq!(v, SchemaVerdict::Match);
        assert!(v.is_raw_safe());

        // A changed layout (a field grew) → detected, NOT read raw.
        let b = id(222, "W\tsize=8\tstruct{x@0:long}\n");
        let v = check_beside(&store, &b, &crate::database::Release::default()).unwrap();
        assert!(matches!(v, SchemaVerdict::Changed(_)) && !v.is_raw_safe());

        // A garbage sidecar → Unreadable → reject (layout unknown).
        crate::file_access::write(&side, "corrupt").unwrap();
        let v = check_beside(&store, &a, &crate::database::Release::default()).unwrap();
        assert_eq!(v, SchemaVerdict::Unreadable);

        let _ = crate::file_access::remove_file(&side);
    }

    #[test]
    fn baseline_accept_and_recheck() {
        let dir = std::env::temp_dir().join(format!("loft_baseline_test_{}", std::process::id()));
        let _ = crate::file_access::remove_dir_all(&dir);
        let a = id(7, "W\tsize=4\tstruct{x@0:integer}\n");

        // First build — no baseline yet.
        assert_eq!(
            check_against_baseline(&dir, &a).unwrap(),
            SchemaVerdict::Fresh
        );
        // Accept: record the baseline.
        a.write_baseline(&dir).unwrap();
        assert!(crate::file_access::exists(baseline_path(&dir)));
        // Unchanged → Match; a reshape → Changed (the compiler would aid).
        assert_eq!(
            check_against_baseline(&dir, &a).unwrap(),
            SchemaVerdict::Match
        );
        let b = id(8, "W\tsize=8\tstruct{x@0:long}\n");
        assert!(matches!(
            check_against_baseline(&dir, &b).unwrap(),
            SchemaVerdict::Changed(_)
        ));

        let _ = crate::file_access::remove_dir_all(&dir);
    }
}
