// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I86 — Startup cache & embedded stdlib

//! Startup cache — skip re-parsing the `default/` standard library on
//! every run.
//!
//! Measured (native `--release`, see
//! `doc/claude/plans/82-const-store/STARTUP_CACHE_PLAN.md`):
//! parsing `default/` is ~90 % of cold-start (~15 ms) while bytecode
//! generation is ~0.5 ms.  So the win is to cache the parser's output
//! (`Data`) keyed on the stdlib content, restore it, and re-run the
//! cheap codegen fresh — rather than serialise bytecode/stores.
//!
//! This module provides the **cache key** and eviction policies: the key folds
//! in the stdlib content, the loft version, the build id, and the active
//! feature set so a stdlib or compiler change invalidates stale bundles.
//!
//! ## No serde
//!
//! The `Data`/bytecode snapshot is serialised by hand (length-prefixed
//! little-endian), **not** via `serde`.  serde-derive cannot express
//! the IR cleanly — `&'static str` fields (`Block.name`,
//! `Definition.synthetic`) make the derive inject a `'de: 'static`
//! bound that poisons the whole recursive `Value`/`Type`/`Data` graph,
//! and the `OnceLock` index field is non-derivable.  Hand-rolled
//! encoding sidesteps all of it and lets us skip the rebuildable
//! `HashMap` indices entirely.  See [CODE.md](../doc/claude/CODE.md)
//! § Dependencies — serde is a forbidden dependency project-wide
//! (native builds).

use sha2::{Digest, Sha256};

/// Format-version byte.  Bump whenever the on-disk snapshot layout
/// changes so old caches are rejected rather than misread.
///
/// 2 — `DbField` gained a `nullable` byte (stride 28 → 29). The
/// stdlib key does NOT fold in the binary's mtime the way a program bundle does
/// (`BUILD_ID` is the git HEAD hash, unchanged across uncommitted edits), so a
/// layout change requires bumping this byte to avoid reading an old stride.
///
/// 3 — `NdBlock` / `NdLoop` hold their sub-record BY REFERENCE (a
/// box-of-one vector) instead of inlining it, which moved every offset in a
/// `Node` and shrank its stride from 48 to 28.
///
/// 4 — the `Data` root carries the two import tables (`imports`, `use_names`)
/// a warm load replays into `def_names`, which grew the root from 16 to
/// 20 bytes (loft#1359).
///
/// 6 — `Variable` carries `view_elided`, the eleventh codegen-read field
/// (stride 37 → 38).
///
/// 7 — `Variable` carries `lazy_buffer` (stride 38 → 39).
///
/// 8 — `Variable` carries `deferred_first_bind` (stride 39 → 40).
///
/// 9 — `DefType::TypeTemplate` (code 11), a generic struct or enum: an older
/// reader panics on the code, so an image carrying one must not be read by it.
///
/// 10 — `Definition` carries `type_params`, `instance_of` and `instance_args` (stride
/// 167 → 183): an older image lays the record out differently.
///
/// 11 — `Definition` carries `builtin` (stride 183 → 184).
///
/// 12 — `Variable` carries `linked_narrow` and `store_text_link`: a warm load
/// without `linked_narrow` read a linked narrow local's field encoding as its value.
///
/// 13 — `Attribute` carries `work_buffer` (`@FR-R-WorkBuffer`): a warm load without it
/// reads a promoted local's hidden parameter as the function's return buffer.
///
/// 14 — `Data` carries `type_var_bounds`: a parse continuing a loaded stdlib
/// without them mints a second placeholder for a `<T>` the stdlib already has.
///
/// 15 — `Variable` carries `user_named` (stride 42 → 43, loft#1834): a warm load without it
/// reads a user's `_`-prefixed parameter as a compiler temporary.
///
/// 16 — `Variable` carries `user_appended` and `copy_bound` (stride 43 → 45, loft#1840): a
/// warm load without them reads a copy the program appended to as unwritten, and loses its
/// `lost-write`.
///
/// 17 — `Definition` carries `operator` (stride 184 → 185): a warm stdlib without it
/// reads an `operator` definition as a plain method, which no operator form reaches.
///
/// 18 — `Variable` carries `buffer_witnessed`, `rebind_orig` and `scope` (stride 45 → 62), and
/// the image is the CLOSED program (loft#1858): a warm load without `rebind_orig` freed the
/// store a caller handed a rebound parameter.
///
/// 19 — `Variable` carries `value_const` (byte 62, stride unchanged, loft#2034): a warm load
/// without it read a `const` parameter as writable, and the literal hoist's alias gate
/// declined what a cold parse of the same program admitted.
///
/// 20 — a program manifest names the identity of the image it was written with (`bfid`,
/// loft#2532), and a warm load takes no other: a manifest without the line is a miss.
///
/// 21 — `TyIterator` carries `keeps` (byte 8, `inner` moved 8 → 16): a warm load read an
/// iterator's inner type from where its attributes now are, and dropped `#break` from a
/// signature its callers are compiled against.
///
/// 22 — `NameNr`, `Attribute` and `Variable` carry whether the compiler made the name (C23-R7:
/// `made` at byte 12, `name_made` at byte 54, `made` at byte 82, strides unchanged): a warm load
/// without them read every compiler variable back as the program's, and its label empty.
///
/// 23 — `Definition` carries whether the compiler made it (C23-R7, `made` at byte 221):
/// a warm load without it filed a lambda under the name a program writes.
///
/// 24 — a program manifest names what decided its releases (`rlsd`, loft#3173): one without the
/// line would answer after the lock has changed.
/// 25 — `DbField` carries the declared range of a number (`range` at byte 36, `nullable` moved
/// 36 → 40, stride 40 → 48).
/// 26 — `DbType` carries the tag an enum defaults to (`default_tag` at byte 34).
///
/// 27 — `DbField` carries which elements of a collection are nullable (`elem_null` at byte 41).
///
/// 28 — a program manifest names the places its `use`s looked at (`seen`).
///
/// 29 — a field's row says whether the program computes its default (`computed` at byte 42).
///
/// 30 — `Variable` carries `nullable_buffer` (loft#3310): a warm load without it wrote a format's
/// parts into an absent text, which made a text of the value alone.
///
/// 31 — `DbType` carries the functions a text can name in a slot of a function value
/// (`function_names` at byte 32, `function_nrs` at byte 36, `complex` moved 32 → 40, stride
/// 40 → 48).
///
/// 32 — a definition's `code` and `variables` are in a `Body` beside it (`Data::bodies` at byte 12):
/// `Definition` is what a header maps, stride 232 → 208.
const CACHE_FORMAT_VERSION: u8 = 32;

/// Loft crate version — a release bump invalidates every cache.
const LOFT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Build id from `build.rs` (git short HEAD, or epoch-seconds fallback).
/// Invalidates the cache when the interpreter is rebuilt without a
/// version bump — e.g. a parser fix that changes `Data` output.
const BUILD_ID: &str = env!("LOFT_BUILD_ID");

/// The set of compile-time features that change parsed `Data`, the
/// bytecode, or the native registry — and therefore must be part of the
/// cache key.  A cache produced by a `threading` build must not be read
/// by a non-`threading` build.
///
/// Encoded as a stable, comma-joined string of the features that are
/// *enabled* in this build.  Order is fixed (not dependent on cfg
/// evaluation order) so the key is deterministic.
#[must_use]
pub fn feature_signature() -> String {
    let mut feats: Vec<&str> = Vec::new();
    if cfg!(feature = "threading") {
        feats.push("threading");
    }
    if cfg!(feature = "wasm") {
        feats.push("wasm");
    }
    if cfg!(feature = "mmap") {
        feats.push("mmap");
    }
    if cfg!(feature = "png") {
        feats.push("png");
    }
    if cfg!(feature = "native-extensions") {
        feats.push("native-extensions");
    }
    if cfg!(feature = "random") {
        feats.push("random");
    }
    feats.join(",")
}

/// A stable string identifying THIS binary build, for the
/// whole-program cache **manifest**.  Mirrors the version inputs of
/// [`stdlib_cache_key`] (format / version / rebuild-id / target / features) so a
/// binary upgrade invalidates a stale program bundle: a bundle written by one
/// build must never be loaded by another (its baked store layout / codegen may
/// differ, which `Store::is_store_file`'s fixed magic does NOT catch).
///
/// Also folds in the build's source content ([`build_identity_tag`]) so an **uncommitted**
/// compiler rebuild invalidates bundles too — [`BUILD_ID`] is the git HEAD hash, which does
/// not change across uncommitted edits.
#[must_use]
pub fn build_signature() -> String {
    format!(
        "v{CACHE_FORMAT_VERSION}|{LOFT_VERSION}|{BUILD_ID}|{}|{}|{}",
        target_triple(),
        feature_signature(),
        build_identity_tag(),
    )
}

/// [`build_signature`] for a library file's header and its stored unit (`headers`,
/// `per_file_build`), without the commit the loft was built at: the content hash of its sources
/// ([`build_identity_tag`]) says which compiler wrote them, so two lofts built from equal sources
/// at different commits read each other's.
#[must_use]
pub fn header_signature() -> String {
    format!(
        "v{CACHE_FORMAT_VERSION}|{LOFT_VERSION}|{}|{}|{}",
        target_triple(),
        feature_signature(),
        build_identity_tag(),
    )
}

/// Which compiler BUILD this is, for the two startup caches (loft#1859): the content hash of
/// the sources it was built from (`build.rs` `source_stamp`), the flags it was built with,
/// and whether debug assertions are compiled in — the facts that decide what a parse
/// produces.  Every binary of one build answers the same, so the loft binary and each test
/// binary share one stdlib image; keyed on each executable's own modification time, every
/// test binary of every rebuild wrote its own.  A rebuild from edited sources still moves
/// it, which is what the executable's mtime was there for.
#[must_use]
pub(crate) fn build_identity_tag() -> String {
    format!(
        "{}/{}/{}",
        env!("LOFT_BUILD_STAMP"),
        env!("LOFT_BUILD_RUSTFLAGS"),
        cfg!(debug_assertions)
    )
}

/// A tag for the *running executable*, folded into [`loft_exe_identity`].
///
/// The executable's modification time changes on every rebuild (cargo rewrites the
/// binary), and it differs between two executables of ONE build — which is why the startup
/// caches key on [`build_identity_tag`] instead, and why an auto-native artifact, which must
/// never cross executables, keys on this.  Best-effort: returns `""` when the exe path or its
/// mtime is unavailable.
#[must_use]
fn binary_signature_tag() -> String {
    let Ok(exe) = std::env::current_exe() else {
        return String::new();
    };
    let Ok(meta) = crate::file_access::metadata(&exe) else {
        return String::new();
    };
    let Ok(mtime) = meta.modified() else {
        return String::new();
    };
    match mtime.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => format!("{}.{}", d.as_secs(), d.subsec_nanos()),
        Err(_) => String::new(),
    }
}

/// Whether this binary is a release bundle's (`scripts/repro-flags.sh` sets
/// `LOFT_RELEASE_BUNDLE`, `build.rs` bakes it in).
#[must_use]
pub fn release_bundle() -> bool {
    !env!("LOFT_RELEASE_BUNDLE").is_empty()
}

/// Which `loft` EXECUTABLE this is: its build id and the binary's own modification time
/// ([`binary_signature_tag`]).  An auto-native library artifact holds code THIS binary's
/// generator emitted and is called through THIS binary's store layout, so it must never be
/// reused by another one — not even by a binary that finds the same `libloft.rlib`.  Keyed
/// on the rlib alone, an installed `loft` upgraded without its rlib reused the previous
/// binary's artifact and corrupted the store on the first call (loft#1776).
///
/// A release bundle's binary is named by what it was built from instead — the version, the
/// target, the features and [`build_identity_tag`], all baked in — because its file's time is
/// the unpacking machine's: the release builds library artifacts with this binary, and the
/// copy a user unpacks must answer the same.
#[must_use]
pub fn loft_exe_identity() -> u64 {
    use std::sync::OnceLock;
    static ID: OnceLock<u64> = OnceLock::new();
    *ID.get_or_init(|| exe_identity_of(release_bundle(), &|| binary_signature_tag()))
}

/// Pure core of [`loft_exe_identity`]: `mtime` is asked only of a binary that is not a release
/// bundle's.
fn exe_identity_of(release: bool, mtime: &dyn Fn() -> String) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    BUILD_ID.hash(&mut h);
    if release {
        LOFT_VERSION.hash(&mut h);
        host_triple().hash(&mut h);
        feature_signature().hash(&mut h);
        build_identity_tag().hash(&mut h);
    } else {
        mtime().hash(&mut h);
    }
    h.finish()
}

/// Whether the whole-program startup cache is active for
/// this run: **on**, for an installed `loft` and a development build alike, unless
/// `LOFT_NO_CACHE` is set — see [`cache_decision`] for the policy.
///
/// The value-or-place census (`LOFT_VP_CENSUS`, the compiler's `vp_census`) turns it off as
/// well: it reports from the parse, and a warm load replaced by a bundle a census run wrote
/// would be silent, a count of zero no one could tell from a program with no site.  Read here
/// by name: a runtime module names no compiler module.
///
/// A run that reads or writes file headers (`LOFT_HEADERS`, `LOFT_WRITE_HEADERS`,
/// `LOFT_CHECK_HEADERS`, a per-file build: `per_file::wanted`, @PLN249) turns it off too:
/// the headers are inputs of the parse the key does not hold, and writing or checking them is
/// the parse's own work.
#[must_use]
pub fn program_cache_enabled() -> bool {
    source_key_enabled()
        && !crate::per_file::wanted()
        && !["LOFT_HEADERS", "LOFT_WRITE_HEADERS", "LOFT_CHECK_HEADERS"]
            .iter()
            .any(|v| std::env::var_os(v).is_some())
}

/// Whether a native run may be served from its sources' key, and a native build writes the
/// key for the next run (@PLN166 B3): [`program_cache_enabled`] without its per-file half.  A
/// per-file build keeps no whole-program bundle, but its binary is as much a function of the
/// sources as a whole build's, so its manifest is written without the bundle
/// (`startup_cache::save_source_manifest`).
#[must_use]
pub fn source_key_enabled() -> bool {
    cache_decision(
        std::env::var_os("LOFT_NO_CACHE").is_some_and(|v| !v.is_empty())
            || std::env::var_os("LOFT_VP_CENSUS").is_some(),
    )
}

/// Whether the user has armed a compiler diagnostic for this run.
///
/// When they have, a layer that can serve a STALE answer must say so: an instrument
/// pointed at the parser reads nothing at all if the parse was replaced by a cached
/// bundle, and the silence is indistinguishable from "the code path never ran".
#[must_use]
pub fn diagnostics_armed() -> bool {
    ["LOFT_LOG", "LOFT_IR"]
        .iter()
        .any(|v| std::env::var_os(v).is_some_and(|s| !s.is_empty()))
}

/// The cache-enable policy (@C133): on, unless `LOFT_NO_CACHE` turns it off.
///
/// A development build (`cargo run`, `cargo test`, a binary under `target/`) is cached like
/// an installed one, which is safe on the facts: both cache keys fold in
/// [`binary_signature_tag`], so a rebuilt compiler never reads a bundle an earlier build
/// wrote, and a warm load reproduces the cold run's behaviour — the placed-library workers
/// ride the manifest's `plib` list, and each diagnostic's fixes ride its line
/// (loft#1129).  What stays is the case no key can see: a compiler instrumented WITHOUT a
/// rebuild (an armed `LOFT_LOG` / `LOFT_IR`), where a warm run says so and names
/// `LOFT_NO_CACHE=1` (`main.rs`), and a test that runs the binary to measure a cold compile,
/// which sets it.
#[must_use]
fn cache_decision(no_cache: bool) -> bool {
    !no_cache
}

/// Compute the stdlib cache key: a SHA-256 over every input that can
/// change the compiled standard library.
///
/// Inputs, each length-prefixed so no concatenation ambiguity exists:
/// - [`CACHE_FORMAT_VERSION`] — on-disk layout
/// - [`LOFT_VERSION`] — release version
/// - [`BUILD_ID`] — same-version rebuild discriminator
/// - the target triple — no cross-arch cache reuse
/// - the active [`feature_signature`]
/// - `default_dir` as the parse was given it — the spelling every position names
/// - the concatenated `default/*.loft` source bytes (the
///   retirement-bug fix: a stdlib edit changes the key)
///
/// `stdlib_sources` is a slice of `(name, content)` pairs.  The caller
/// passes them in a stable order (the loader collects them sorted);
/// names are included so a rename also invalidates.
#[must_use]
pub fn stdlib_cache_key(default_dir: &str, stdlib_sources: &[(String, String)]) -> [u8; 32] {
    let mut h = Sha256::new();
    // Each field is fed as (u64 little-endian length, bytes) so two
    // different field boundaries can never hash identically.
    let mut put = |bytes: &[u8]| {
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    };
    put(&[CACHE_FORMAT_VERSION]);
    put(LOFT_VERSION.as_bytes());
    put(BUILD_ID.as_bytes());
    // The running binary's own build, exactly as [`build_signature`] folds it into a PROGRAM
    // bundle.  `BUILD_ID` is the git HEAD hash and does not move across uncommitted edits, so
    // without this a stdlib snapshot written by one compiler is warm-loaded by the next — which
    // is not hypothetical: `CACHE_FORMAT_VERSION`'s own history records a `DbField` stride
    // change (28 → 29) read back at the wrong stride and panicking in `ir_read`, caught only
    // because someone remembered to bump the format byte by hand.  The two caches answer ONE
    // question — *may a bundle written by another build be read by this one?* — so they fold in
    // the same facts; the format byte goes back to being a second line of defence.
    put(build_identity_tag().as_bytes());
    put(target_triple().as_bytes());
    put(feature_signature().as_bytes());
    put(semantic_env_signature().as_bytes());
    // The directory as the parse was GIVEN it: every position in the image names its file
    // under this spelling, and a diagnostic or a go-to-definition renders it.  The loft binary
    // reads `default/` by its absolute path and a test binary by a relative one, so once one
    // build's binaries share an image (loft#1859) the spelling has to key it apart.
    put(default_dir.as_bytes());
    // Number of stdlib files, then each (name, content).
    h.update((stdlib_sources.len() as u64).to_le_bytes());
    for (name, content) in stdlib_sources {
        let mut field = |bytes: &[u8]| {
            h.update((bytes.len() as u64).to_le_bytes());
            h.update(bytes);
        };
        field(name.as_bytes());
        field(content.as_bytes());
    }
    h.finalize().into()
}

/// Which cached artefact an environment key is for.  Every cache keyed on the environment asks
/// the one table [`INERT_ENV`] through [`env_counts_for`], so the two keys cannot drift.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EnvKey {
    /// A cached parse — the program cache, the stdlib image — and the native fast path that
    /// stands in for one: a switch counts when it can change what a run parses or emits, or
    /// when the run must parse because it reports on the parse.
    Parse,
    /// A library's compiled unit (`native-auto/`, `@FR-Art-Key`): a switch counts when it can
    /// change the code the unit is generated with.
    Unit,
}

/// The `LOFT_*` variables left out of a key, each with the key it is inert for (`@FR-Art-Inert`).
/// `EnvKey::Parse`: verified to change neither the parsed `Data` nor the emitted code — watchdog
/// and memory bounds, timing, the cache's own knobs, the diagnostic renderer, the scratch dir and
/// the source anchor a native binary reads at run time — so inert for a unit as well.
/// `EnvKey::Unit`: inert for a unit only.  An ALLOW-list, because the `LOFT_*` surface is large
/// and scattered — every lowering and every `--native` rewrite has a `LOFT_NO_*` switch, read
/// where it acts — so a list of the variables that DO matter drifts the moment someone adds one
/// (`LOFT_NO_WORK_BUFFER` was missing from the one kept here, and a bundle written under it was
/// warm-loaded by the next default run, which then emitted the unpromoted program; loft#1697).
/// Anything not named here counts, which costs a warm start or a rebuild and never a wrong
/// answer.  Exact names only — no prefix, since a family such as `LOFT_TRACE_*` holds both kinds.
pub const INERT_ENV: &[(&str, EnvKey)] = &[
    // The backend `--native` drives: the native fast path's fingerprint carries it.
    ("LOFT_NATIVE_BACKEND", EnvKey::Parse),
    // Whether `--native` builds per file: a run that does loads no bundle and takes no fast
    // path (`per_file::wanted`), so every cached parse and binary is a whole build's.
    ("LOFT_PER_FILE", EnvKey::Parse),
    ("LOFT_TIMING", EnvKey::Parse),
    ("LOFT_TIMING_LEDGER", EnvKey::Parse),
    ("LOFT_TIMING_TEST", EnvKey::Parse),
    ("LOFT_TIMEOUT", EnvKey::Parse),
    ("LOFT_TIMEOUT_GRACE", EnvKey::Parse),
    ("LOFT_MEMORY_LIMIT", EnvKey::Parse),
    ("LOFT_PROGRAM_CACHE", EnvKey::Parse),
    ("LOFT_STDLIB_CACHE", EnvKey::Parse),
    // Where the standard library's C unit lives, not what it is: the unit's own key names
    // everything it was built from (`compiled_stdlib::units_dir`).
    ("LOFT_STDLIB_UNIT_DIR", EnvKey::Parse),
    // Where C builds are cached and how that cache is bounded, not what a build is: a
    // binary's key names everything it was built from (`c_driver::shared_cache`).
    ("LOFT_NATIVE_CACHE_DIR", EnvKey::Parse),
    ("LOFT_CACHE_MAX_MB", EnvKey::Parse),
    ("LOFT_CACHE_TTL_HOURS", EnvKey::Parse),
    ("LOFT_ERRORS", EnvKey::Parse),
    ("LOFT_TMPDIR", EnvKey::Parse),
    ("LOFT_TMPFS_MIN_FREE_MB", EnvKey::Parse),
    ("LOFT_SOURCE_DIR", EnvKey::Parse),
    // loft#1859 — the build script's own stamps.  `cargo test` and `cargo run` export them
    // into the process they start, while an installed binary sees none, so counting them
    // keyed every test binary apart from the `loft` binary of the same build.  Nothing reads
    // them at run time: the build's values are compiled in (`env!`) and already in the key.
    ("LOFT_BUILD_ID", EnvKey::Parse),
    ("LOFT_BUILD_RUSTC", EnvKey::Parse),
    ("LOFT_BUILD_REMAPPED", EnvKey::Parse),
    ("LOFT_BUILD_RUSTFLAGS", EnvKey::Parse),
    ("LOFT_BUILD_STAMP", EnvKey::Parse),
    ("LOFT_BUILD_TARGET", EnvKey::Parse),
    ("LOFT_FFI_FINGERPRINT", EnvKey::Parse),
    // loft#2532 — the cache's own trace.  Counting it keyed a traced run apart from the run it
    // was meant to watch, so the trace could only ever report on a slot nobody else reads.
    ("LOFT_TRACE_WARM", EnvKey::Parse),
    // The switch of the image-identity check (`keys::bundle_identity_off`): it decides which
    // cached image a warm load may take, never what a parse produces, so it shares the slot.
    ("LOFT_NO_BUNDLE_IDENTITY", EnvKey::Parse),
    // ── Inert for a library unit only.  A run under these must still parse — it looks for its
    // libraries, components or registry somewhere else, or it reports on the parse — but the
    // code a unit is generated with is the same: which libraries and components it carries is
    // the unit's contributing and component keys', and the rest is read when the program RUNS.
    ("LOFT_HOME", EnvKey::Unit), // where the caches and the registry live
    ("LOFT_LIB", EnvKey::Unit),  // where libraries are found
    ("LOFT_LIB_PATH", EnvKey::Unit), // the same
    ("LOFT_COMPONENTS", EnvKey::Unit), // where components are found
    ("LOFT_SUITE_DIR", EnvKey::Unit), // where the language suite is checked out
    ("LOFT_REGISTRY_URL", EnvKey::Unit), // which registry is asked
    ("LOFT_REGISTRY_SEED", EnvKey::Unit), // the seed of that registry's cache
    ("LOFT_OFFLINE", EnvKey::Unit), // whether the registry may be asked
    ("LOFT_LOG", EnvKey::Unit),  // what is logged, and where
    ("LOFT_LOG_CONF", EnvKey::Unit), // the same
    ("LOFT_TRACE_NATIVE_GATE", EnvKey::Unit), // how each library splits; `=only` builds nothing
    ("LOFT_CC", EnvKey::Unit),   // which compiler builds the unit's C, not what it is
    ("LOFT_REQUIRE_NATIVE", EnvKey::Unit), // whether a run may interpret instead
    ("LOFT_NO_NATIVE_LIBS", EnvKey::Unit), // whether units are used at all
    ("LOFT_NATIVE_NO_CACHE", EnvKey::Unit), // whether the native caches are read
    ("LOFT_KEEP_NATIVE_C", EnvKey::Unit), // whether the generated C is kept beside the unit
    ("LOFT_NO_CACHE", EnvKey::Unit), // whether caches are read; the release sets it
    ("LOFT_VERSION", EnvKey::Unit), // read by no loft code; the release's jobs set it
    ("LOFT_FAKE_NOW_MS", EnvKey::Unit), // the clock the runtime reads
    ("LOFT_FAKE_TICKS_US", EnvKey::Unit), // the same
    ("LOFT_FAULT_LOG", EnvKey::Unit), // where the runtime writes its faults
    // The probe test hook (`native_adopt::relocate_for_probe`): whether an artifact can be moved
    // aside to be asked its layout, never what it was built from.  Counted, a run under it was
    // keyed apart from the unit it is meant to probe, so the probe it forces never ran.
    ("LOFT_FORCE_PROBE_RELOCATE_FAIL", EnvKey::Unit),
    // Reports on what the scope pass decided and changes none of it: a unit's C is the same under
    // it.  It counts for a cached parse, which would skip the checks it adds.
    ("LOFT_STORE_GUARD", EnvKey::Unit),
    ("LOFT_DEBUG_TOKEN", EnvKey::Unit), // the debug channel's token
    ("LOFT_DEBUG_CONTROL", EnvKey::Unit), // the debug control channel
    // How a build is run and what it reports, never what it writes: another job count threw
    // away every stored unit of a per-file build.
    ("LOFT_C_UNITS_JOBS", EnvKey::Unit), // how many processes run at once
    ("LOFT_BUILD_TIMES", EnvKey::Unit),  // the report of what a build cost
    ("LOFT_TRACE_PER_FILE", EnvKey::Unit), // which front ends and compiles run
    ("LOFT_TRACE_HEADERS", EnvKey::Unit), // which headers are placed
    ("LOFT_TRACE_SCOPE_SLOW", EnvKey::Unit), // which functions the scope pass is slow on
    // Read by the scripts that build and run the check tools (`selfhost/bench/`), by no
    // compiler.
    ("LOFT_LIL_BUILD_JOBS", EnvKey::Unit),
    ("LOFT_LIL_CGEN", EnvKey::Unit),
    ("LOFT_LIL_ELAB", EnvKey::Unit),
    ("LOFT_LIL_KEEP_STAGES", EnvKey::Unit),
    ("LOFT_LIL_MIDDLE", EnvKey::Unit),
    ("LOFT_LIL_RUNNER", EnvKey::Unit),
    ("LOFT_LIL_STAGES", EnvKey::Unit),
    ("LOFT_LIL_STAGE_TOOL_BUILD", EnvKey::Unit),
    ("LOFT_LIL_STD_STORE", EnvKey::Unit),
    ("LOFT_LIL_TOOLS", EnvKey::Unit),
    ("LOFT_LIL_VM", EnvKey::Unit),
    ("LOFT_HOST_BIN", EnvKey::Unit),
    ("LOFT_TOOL_CACHE", EnvKey::Unit),
    ("LOFT_TOOL_CACHE_MB", EnvKey::Unit),
    ("LOFT_NO_TOOL_CACHE", EnvKey::Unit),
    ("LOFT_NO_VERDICT_CACHE", EnvKey::Unit),
];

/// Whether `name` is an environment variable that is part of `key`: any `LOFT_*` not on
/// [`INERT_ENV`] for that key.  An entry inert for a parse is inert for a unit too: what
/// changes neither the parse nor the emitted code changes no generated unit.
#[must_use]
pub fn env_counts_for(name: &str, key: EnvKey) -> bool {
    name.starts_with("LOFT_")
        && !INERT_ENV
            .iter()
            .any(|&(n, k)| n == name && (k == key || k == EnvKey::Parse))
}

/// Whether `name` is an environment variable that may change what a run parses or emits
/// ([`env_counts_for`] with [`EnvKey::Parse`]).
#[must_use]
pub fn env_counts(name: &str) -> bool {
    env_counts_for(name, EnvKey::Parse)
}

/// Every `LOFT_*` variable counting for `key`, with its value, sorted by name: two runs that
/// differ in any of them must never share what `key` caches, or a switch-ON sweep would
/// poison a later switch-OFF run of the same file.
#[must_use]
pub fn env_signature(key: EnvKey) -> String {
    let mut vars: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let k = k.to_string_lossy().into_owned();
            env_counts_for(&k, key).then(|| (k, v.to_string_lossy().into_owned()))
        })
        .collect();
    vars.sort_unstable();
    let mut sig = String::new();
    for (k, v) in vars {
        sig.push_str(&k);
        sig.push('=');
        sig.push_str(&v);
        sig.push(';');
    }
    sig.push_str(&crate::const_off::signature());
    sig
}

/// The environment part of a cached parse's key ([`env_signature`] for [`EnvKey::Parse`]).
#[must_use]
fn semantic_env_signature() -> String {
    env_signature(EnvKey::Parse)
}

/// The target triple this binary was built for, e.g.
/// `x86_64-unknown-linux-gnu`.  A cache must never be shared across
/// architectures.  Assembled from the standard `cfg` values rather than
/// a build-script env var so it works in every build configuration.
#[must_use]
fn target_triple() -> String {
    format!(
        "{}-{}-{}",
        std::env::consts::ARCH,
        std::env::consts::OS,
        std::env::consts::FAMILY,
    )
}

/// The FULL target triple this loft binary was built for
/// (e.g. `x86_64-unknown-linux-gnu`), stamped by `build.rs` from cargo's
/// `TARGET`.  Authoritative for selecting a `prebuilt/<triple>/` cdylib: unlike
/// [`target_triple`] (the `env::consts` `<arch>-<os>-<family>` form) it captures
/// the libc/abi a prebuilt's portability depends on (gnu vs musl).  Falls back
/// to the `env::consts` form only if the stamp is somehow empty.
#[must_use]
pub fn host_triple() -> String {
    option_env!("LOFT_BUILD_TARGET")
        .filter(|t| !t.is_empty())
        .map_or_else(target_triple, str::to_string)
}

/// Collect the `default/` stdlib sources as `(filename, content)` pairs,
/// sorted by filename for a deterministic cache key.  Reads every `*.loft`
/// file directly under `default_dir` (non-recursive — the stdlib is flat).
///
/// Returns an empty vec on any read error; the caller treats that as
/// A hash that is the same on every toolchain: these values are written into a COMMITTED
/// file (the stdlib stamp, a unit's key), and `DefaultHasher` promises
/// stability only within one Rust release.
#[must_use]
pub fn stable_hash(parts: &[&[u8]]) -> u64 {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p);
    }
    let d = h.finalize();
    u64::from_le_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]])
}

/// The hash of the standard-library source a program loads: every `default/*.loft` file's
/// name and content ([`collect_stdlib_sources`], the input the program cache keys on too).
/// Here and not in `compiled_stdlib`, whose reader it also is: the cache is a core module and
/// the compiled stdlib a runtime one, and a lower layer may not name a higher
/// (`scripts/crate_layers.py`).
pub(crate) fn source_hash(sources: &[(String, String)]) -> u64 {
    let mut parts: Vec<&[u8]> = Vec::with_capacity(sources.len() * 2);
    for (name, content) in sources {
        parts.push(name.as_bytes());
        parts.push(content.as_bytes());
    }
    stable_hash(&parts)
}

/// "cannot cache" and falls back to a cold parse.
#[must_use]
pub fn collect_stdlib_sources(default_dir: &str) -> Vec<(String, String)> {
    let Ok(entries) = crate::file_access::read_dir(default_dir) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for path in &entries {
        if path.extension() != Some("loft") {
            continue;
        }
        let name = path.file_name().unwrap_or_default().to_string();
        let Ok(content) = crate::file_access::read_to_string(path) else {
            return Vec::new();
        };
        out.push((name, content));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The standard library's two fingerprints — the stdlib cache key ([`stdlib_cache_key`])
/// and the standard library's source hash (the key of its C unit, `compiled_stdlib`) — WITHOUT reading
/// its sources when nothing has moved.
///
/// Without this sidecar a warm start would read and hash every `default/*.loft` twice — once
/// for the program bundle's key and once for the compiled stdlib's dispatch check (~240 kB
/// through SHA-256 plus a second hash).  The answer cannot change
/// while the files have not, so it is kept in a STAMP beside the cache: the size and the
/// nanosecond mtime of each file, the directory as the parse was given it, and the build
/// inputs the key folds in.  A run whose stamp matches takes the two hashes from it (eight
/// `stat`s); any difference reads the sources, recomputes both, and rewrites the stamp.
/// Derived data, rebuilt on any doubt: a stamp that does not parse is a miss, a stamp that
/// cannot be written costs the fast path and nothing else.  Size plus nanosecond mtime is
/// the same test the registry's trigger sidecar makes of its index.
///
/// `None` when `default_dir` holds no `.loft` file or one of them cannot be read.
#[must_use]
pub fn stdlib_fingerprint(default_dir: &str) -> Option<([u8; 32], u64)> {
    stdlib_fingerprint_in(default_dir, &cache_base_dir())
}

/// [`stdlib_fingerprint`] with its stamp under `dir` (tests keep theirs apart).  One stamp
/// per configuration — the file is named by a hash of the stamp's header (the build inputs
/// and the directory) — so two builds or two `LOFT_*` environments taking turns on one box
/// each keep their own answer rather than rewriting the other's on every run.
#[must_use]
pub fn stdlib_fingerprint_in(default_dir: &str, dir: &std::path::Path) -> Option<([u8; 32], u64)> {
    let now = stdlib_stamp(default_dir)?;
    let header_end = now.find("\nfile ").unwrap_or(now.len());
    let tag = hex32(&Sha256::digest(&now.as_bytes()[..header_end]).into());
    let stamp = dir.join(format!("stdlib-fingerprint-{}.stamp", &tag[..16]));
    stdlib_fingerprint_at(default_dir, &now, &stamp)
}

/// The fingerprint for the stamp text `now` of `default_dir`, read from or written to `stamp`.
fn stdlib_fingerprint_at(
    default_dir: &str,
    now: &str,
    stamp: &std::path::Path,
) -> Option<([u8; 32], u64)> {
    // The stamp text must match WHOLE, up to the `key` line: a prefix match would take a
    // stamp whose file list is longer — one more file, last in name order — for current.
    if let Ok(text) = crate::file_access::read_to_string(stamp)
        && let Some((stamped, rest)) = text.split_once("key ")
        && stamped == now
    {
        let rest = format!("key {rest}");
        let mut key: Option<[u8; 32]> = None;
        let mut src: Option<u64> = None;
        for line in rest.lines() {
            if let Some(hex) = line.strip_prefix("key ") {
                key = unhex32(hex);
            } else if let Some(h) = line.strip_prefix("src ") {
                src = h.parse().ok();
            }
        }
        if let (Some(key), Some(src)) = (key, src) {
            return Some((key, src));
        }
    }
    let sources = collect_stdlib_sources(default_dir);
    if sources.is_empty() {
        return None;
    }
    let key = stdlib_cache_key(default_dir, &sources);
    let src = source_hash(&sources);
    let content = format!("{now}key {}\nsrc {src}\n", hex32(&key));
    if let Some(parent) = stamp.parent() {
        let _ = crate::file_access::create_dir_all(parent);
    }
    let tmp = crate::file_access::with_extension(
        stamp,
        &format!("tmp{}", crate::file_access::scratch_tag()),
    );
    if crate::file_access::write(&tmp, content).is_ok()
        && crate::file_access::rename(&tmp, stamp).is_err()
    {
        let _ = crate::file_access::remove_file(&tmp);
    }
    Some((key, src))
}

/// What a stdlib fingerprint is valid for: the build inputs [`stdlib_cache_key`] folds in,
/// the directory as given, and each `.loft` file's name, size and nanosecond mtime, in name
/// order.  `None` when the directory holds no `.loft` file or one cannot be stat'ed.
fn stdlib_stamp(default_dir: &str) -> Option<String> {
    let entries = crate::file_access::read_dir(default_dir).ok()?;
    let mut files: Vec<(String, u64, u128)> = Vec::new();
    for path in &entries {
        if !crate::file_access::has_extension(path, "loft") {
            continue;
        }
        let meta = crate::file_access::metadata(path).ok()?;
        let mtime = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        files.push((
            crate::file_access::file_name(path).unwrap_or_default(),
            meta.len(),
            mtime,
        ));
    }
    if files.is_empty() {
        return None;
    }
    files.sort();
    let mut out = format!(
        "stdlib-fingerprint v1\n{} {LOFT_VERSION} {BUILD_ID} {} {} {} {}\ndir {default_dir}\n",
        CACHE_FORMAT_VERSION,
        build_identity_tag(),
        target_triple(),
        feature_signature(),
        semantic_env_signature()
    );
    for (name, len, mtime) in &files {
        use std::fmt::Write as _;
        let _ = writeln!(out, "file {name} {len} {mtime}");
    }
    Some(out)
}

/// The 32 bytes a 64-hex string spells, or `None` for anything else.
fn unhex32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// The on-disk path for the stdlib bundle keyed by `key` (the
/// store-format `.store` bundle written by `ir_store::save_bundle`).
///
/// Uses `$XDG_CACHE_HOME/loft/` (or `$HOME/.cache/loft/`), falling back to
/// this user's private temp directory if neither is set.  The filename embeds the full
/// 64-hex key so distinct builds / feature-sets / stdlib-content never
/// collide.
#[must_use]
pub fn stdlib_cache_path(key: &[u8; 32]) -> std::path::PathBuf {
    cache_base_dir().join(format!("stdlib-{}.store", hex32(key)))
}

/// The loft cache directory: `$XDG_CACHE_HOME/loft/` (or `$HOME/.cache/loft/`),
/// falling back to this user's private directory under the system temp dir
/// ([`crate::platform::private_temp_dir`]): a cache in the shared temp dir is one another
/// local user can fill first, and loft loads images and runs binaries from it.
///
/// Also the value the stdlib `cache_dir()` returns (`Stores::os_cache_dir_native`).
#[must_use]
pub fn cache_base_dir() -> std::path::PathBuf {
    // A directory whose name is not UTF-8 is one no loft path reaches (`@FR-Path-Utf8`).
    let named = |var: &str| std::env::var(var).ok().map(std::path::PathBuf::from);
    named("XDG_CACHE_HOME")
        .or_else(|| named("HOME").map(|h| h.join(".cache")))
        .unwrap_or_else(crate::platform::private_temp_dir)
        .join("loft")
}

/// The identity of the file at `path` as one string: its length, its BIRTH time in nanoseconds
/// and, on Unix, its device and inode.  Each is fixed for the file's life: a rename keeps all three, and
/// so does the cache's touch-on-use ([`touch_now`] moves the modification time, which is the
/// eviction clock and therefore no identity), while a later file that reuses a freed inode is
/// born at another time.  So the identity a writer reads off its temp file is the published
/// file's until another writer's rename replaces it — which is what pairs a program-cache
/// manifest with the image it was written with (`@FR-S-Pair`, loft#2532).  A filesystem that
/// keeps no birth time leaves the length and the inode.  `None` when the file cannot be read.
#[must_use]
pub fn file_identity(path: &std::path::Path) -> Option<String> {
    let meta = crate::file_access::metadata(path).ok()?;
    let born = meta
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or_else(|| "-".to_string(), |d| d.as_nanos().to_string());
    // `(device, inode)` where the platform has one (`platform::file_identity`).
    let (dev, ino) = crate::platform::file_identity(&meta).unwrap_or((0, 0));
    Some(format!("{}:{born}:{dev}:{ino}", meta.len()))
}

/// Lower-case 64-hex of a 32-byte key.
#[must_use]
fn hex32(key: &[u8; 32]) -> String {
    let mut hex = String::with_capacity(64);
    for b in key {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

/// SHA-256 of a file's bytes, or `None` if unreadable; hashes every parsed source
/// for the whole-program bundle's drift manifest.
#[must_use]
pub fn file_hash(path: &str) -> Option<[u8; 32]> {
    let bytes = crate::file_access::read(path).ok()?;
    let mut h = Sha256::new();
    h.update(&bytes);
    Some(h.finalize().into())
}

/// The canonical fingerprint of THIS loft build, for compiled-artifact validity (@C71 "build
/// fingerprint"): the loft executable's **content** hash (sha256 → `u64`), memoised per process.
/// A library's hosted C unit and the standard library's unit are built against the C runtime this
/// binary carries, so they are valid only for the build that made them; a runtime change, a
/// compiler change or a cross-target build all rewrite the binary.  Never mtime or a git
/// `BUILD_ID`: both miss an uncommitted dev rebuild, which is exactly when a stale unit bites.
/// `0` only when the executable cannot be read, and then said once.
#[must_use]
pub fn loft_build_fingerprint() -> u64 {
    use std::sync::OnceLock;
    static FP: OnceLock<u64> = OnceLock::new();
    *FP.get_or_init(|| {
        let fp = std::env::current_exe()
            .ok()
            .map_or(0, |p| stamped_content_fp(&p));
        if fp == 0 {
            // The `fp == 0` path makes `native_artifact_fingerprint_matches`
            // "match anything" — i.e. silently reuse whatever artifact is on
            // disk regardless of the loft build that produced it.  That is the
            // stale-link footgun; never let it pass unannounced.
            eprintln!(
                "loft: warning — cannot fingerprint this loft build (its executable cannot be \
                 read); compiled libraries cannot be staleness-checked and are reused as-is. \
                 If results look stale, run `loft cache prune --all`."
            );
        }
        fp
    })
}

/// The first eight bytes of `path`'s SHA-256 (`0` when it cannot be read), answered from a
/// stamp in the cache directory that records the file's length and modification time beside
/// the hash — the signal [`binary_signature_tag`] already trusts for the executable.  A file
/// unchanged since it was hashed costs one `stat` instead of a read of the whole file: the
/// rlib this fingerprints is tens of megabytes, and every run that uses a library asks
/// (loft#2098).  One stamp per path, overwritten when the file changes.
fn stamped_content_fp(path: &std::path::Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let digest = || {
        file_hash(&path.to_string_lossy()).map_or(0, |h| {
            u64::from_le_bytes(h[..8].try_into().unwrap_or([0; 8]))
        })
    };
    let Some(seen) = file_stat_tag(path) else {
        return digest();
    };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.to_string_lossy().hash(&mut h);
    let name = format!("{:016x}", h.finish());
    let dir = cache_base_dir().join("content-fp");
    let stamp = dir.join(&name);
    if let Ok(text) = crate::file_access::read_to_string(&stamp)
        && let Some((tag, fp)) = text.trim().rsplit_once(' ')
        && tag == seen
        && let Ok(fp) = u64::from_str_radix(fp, 16)
        && fp != 0
    {
        return fp;
    }
    let fp = digest();
    if fp != 0 && crate::file_access::create_dir_all(&dir).is_ok() {
        // Written aside and renamed, so a concurrent run reads a whole stamp or none.
        let tmp = dir.join(format!("{name}.{}.tmp", crate::file_access::scratch_tag()));
        if crate::file_access::write(&tmp, format!("{seen} {fp:016x}")).is_ok() {
            let _ = crate::file_access::rename(&tmp, &stamp);
        }
    }
    fp
}

/// A file's length and modification time as `<len>:<secs>.<nanos>`, or `None` when the
/// metadata cannot be read.
fn file_stat_tag(path: &std::path::Path) -> Option<String> {
    let meta = crate::file_access::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(format!(
        "{}:{}.{}",
        meta.len(),
        mtime.as_secs(),
        mtime.subsec_nanos()
    ))
}

/// Fingerprint for REGISTRY-cdylib cache validity (`extensions::auto_build_native`).
///
/// Distinct from [`loft_build_fingerprint`] (the `libloft.rlib` content hash):
/// a registry cdylib links **loft-ffi** (the C-ABI), never `libloft.rlib` —
/// verified by inspection (the cdylib has zero loft undefined symbols; its only
/// NEEDED libs are system ones).  So its staleness depends on loft-ffi, not the
/// interpreter.  This returns the build-time hash of loft-ffi's **source**
/// (stamped by `build.rs` into `LOFT_FFI_FINGERPRINT`): identical across
/// debug/release/test profiles, so the shared `~/.loft/build-cache` is reused
/// across every loft build in a CI job instead of cross-invalidating on the
/// per-profile rlib hash — yet it still flips on any real loft-ffi change (ABI
/// or impl, even an un-version-bumped dev edit).  Falls back to
/// [`loft_build_fingerprint`] (the old rlib-hash gate) when the stamp is absent
/// or 0, so it is never *less* safe than before.
#[must_use]
pub fn loft_ffi_fingerprint() -> u64 {
    option_env!("LOFT_FFI_FINGERPRINT")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&h| h != 0)
        .unwrap_or_else(loft_build_fingerprint)
}

/// #274 — fingerprint of the RUSTFLAGS this loft build used (`LOFT_BUILD_RUSTFLAGS`,
/// stamped by `build.rs`).  A package's native rlib bundles shared transitive deps
/// (e.g. `libloading`) whose SVH must match loft's own copy at the consumer link, and
/// that SVH depends on RUSTFLAGS — which `loft_ffi_fingerprint` does NOT capture.  So
/// a graphics rlib built by a `-g` loft, reused by a no-`-g` loft (loft-ffi source
/// unchanged), links a `-g` `libloading` against loft's no-`-g` copy: same
/// `StableCrateId`, different SVH, "colliding StableCrateId" at link.  Folding this
/// into the native-artifact cache key invalidates on a flag change while preserving
/// the cross-profile sharing the loft-ffi key was chosen for (same flags → shared).
/// Whether loft's build remapped its paths (`LOFT_BUILD_REMAPPED`) is folded in too: the
/// package build follows it, and the remap enters every crate's SVH the same way.
/// `DefaultHasher` is seeded with fixed keys, so the value is stable across runs.
#[must_use]
pub fn rustflags_fingerprint() -> u64 {
    rustflags_fp_of(concat!(
        env!("LOFT_BUILD_RUSTFLAGS"),
        "/remap=",
        env!("LOFT_BUILD_REMAPPED")
    ))
}

/// Pure core of [`rustflags_fingerprint`] (takes the flag string so it is testable).
fn rustflags_fp_of(flags: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    flags.hash(&mut h);
    h.finish()
}

/// #274 — the native-artifact cache key: `loft_ffi_fingerprint` (the published C-ABI
/// the cdylib links) combined with [`rustflags_fingerprint`] (the flags that fix the
/// rlib's shared-dep SVH), folded with `LOFT_VERSION`.  `.max(1)` keeps it out of the
/// `fp == 0` match-anything sentinel in [`native_artifact_fingerprint_matches`].
///
/// What is deliberately NOT in it: the loft build itself — neither `BUILD_ID` nor a
/// content hash.  This key stamps a package's HAND-WRITTEN `native/` crate, whose inputs
/// are its own sources (`native_crate_newer_than`, loft#965), loft-ffi and RUSTFLAGS: no
/// crate in the tree or in the registry depends on the `loft` crate, and loft's codegen
/// writes nothing into them (every `native/Cargo.toml` names loft-ffi, loft-ffi-macros
/// and loft-ffi-build only).  The artifact a codegen change DOES
/// invalidate is the generated `loft_auto_*` cdylib, and that one carries
/// [`loft_build_fingerprint`] — the rlib's content hash — in its file NAME
/// (`cached_or_build_shared_cdylib`, loft#715), so it moves on every rebuild, committed
/// or not.  Leaving `BUILD_ID` out avoids rebuilding every package cdylib on every commit
/// and prevents stamp ping-pong across checkouts sharing `~/.loft/build-cache`.
#[must_use]
pub fn native_artifact_cache_key() -> u64 {
    // An empty recipe leaves the key as it was, so a platform with nothing extra is not
    // made to rebuild every package for a change that is not its own.
    let rustflags_and_recipe = if NATIVE_LINK_RECIPE.is_empty() {
        rustflags_fingerprint()
    } else {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        rustflags_fingerprint().hash(&mut h);
        NATIVE_LINK_RECIPE.hash(&mut h);
        h.finish()
    };
    native_artifact_cache_key_of(
        combine_native_cache_key(loft_ffi_fingerprint(), rustflags_and_recipe),
        LOFT_VERSION,
    )
}

/// The platform part of how a package cdylib is linked, folded into
/// [`native_artifact_cache_key`]: [`crate::platform::NATIVE_LINK_RECIPE`].
pub use crate::platform::NATIVE_LINK_RECIPE;

/// Pure core of [`native_artifact_cache_key`] (testable without the build-time env):
/// fold `LOFT_VERSION` into the ABI/RUSTFLAGS key — a release is the one floor under
/// which every package cdylib is rebuilt once.
fn native_artifact_cache_key_of(abi_rustflags_key: u64, version: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    abi_rustflags_key.hash(&mut h);
    version.hash(&mut h);
    h.finish().max(1)
}

/// Pure core of [`native_artifact_cache_key`] (testable without the build-time env).
fn combine_native_cache_key(ffi_fp: u64, rustflags_fp: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ffi_fp.hash(&mut h);
    rustflags_fp.hash(&mut h);
    h.finish().max(1)
}

/// Path of a native artifact's build-fingerprint sidecar.
fn fp_sidecar(profile_dir: &std::path::Path) -> std::path::PathBuf {
    profile_dir.join(".loft-build-fp")
}

/// True iff `profile_dir` carries a build-fingerprint sidecar
/// equal to `fp`.  A missing / stale / unreadable sidecar returns `false`, so the
/// caller rebuilds — this is what makes a loft change (new fingerprint) invalidate
/// an already-built package rlib / cdylib instead of silently linking the stale
/// one (the `make rebuild-native-cdylibs` hazard).  `fp == 0` (no rlib to
/// fingerprint) matches anything → existence-only fallback, no spurious churn.
#[must_use]
pub fn native_artifact_fingerprint_matches(profile_dir: &std::path::Path, fp: u64) -> bool {
    if fp == 0 {
        return true;
    }
    crate::file_access::read_to_string(fp_sidecar(profile_dir))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .is_some_and(|stored| stored == fp)
}

/// Stamp `profile_dir` with `fp` after building an artifact
/// there (best-effort; no-op when `fp == 0`).
pub fn write_native_artifact_fingerprint(profile_dir: &std::path::Path, fp: u64) {
    if fp != 0 {
        let _ = crate::file_access::write(fp_sidecar(profile_dir), fp.to_string());
    }
}

/// How many loft builds one wasm runtime rlib stays stamped for.
const RUNTIME_FPS_KEPT: usize = 4;

/// Is the wasm runtime rlib in `profile_dir` current for the loft build `fp`?
///
/// The runtime rlib is compiled from loft's SOURCES and links nothing of the running
/// binary, so every loft build of one source tree can use it — a release and a debug
/// binary alike.  Its sidecar therefore holds a SET of fingerprints, not one: stamped
/// with one, the release and the debug binary each read the other's stamp as stale, and
/// every alternation took the global build lock for a cargo no-op — behind other tests'
/// native builds, minutes per call on a CI runner.  A package cdylib links the host rlib
/// and keeps the single stamp ([`native_artifact_fingerprint_matches`]).
#[must_use]
pub fn runtime_fingerprint_matches(profile_dir: &std::path::Path, fp: u64) -> bool {
    fp == 0
        || crate::file_access::read_to_string(fp_sidecar(profile_dir))
            .is_ok_and(|s| s.split_whitespace().any(|t| t.parse::<u64>() == Ok(fp)))
}

/// Stamp the wasm runtime rlib in `profile_dir` as current for `fp` after cargo ran.
///
/// `rebuilt` says whether cargo actually changed the rlib.  A rebuild describes a new
/// source tree, so the set restarts at `fp` alone; a no-op confirms the rlib already
/// matches the tree, so `fp` joins the builds it serves (the most recent
/// [`RUNTIME_FPS_KEPT`]).
pub fn stamp_runtime_fingerprint(profile_dir: &std::path::Path, fp: u64, rebuilt: bool) {
    if fp == 0 {
        return;
    }
    let mut fps: Vec<u64> = if rebuilt {
        Vec::new()
    } else {
        crate::file_access::read_to_string(fp_sidecar(profile_dir))
            .map(|s| {
                s.split_whitespace()
                    .filter_map(|t| t.parse().ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    fps.retain(|&f| f != fp);
    fps.push(fp);
    let keep = fps.len().saturating_sub(RUNTIME_FPS_KEPT);
    let text: Vec<String> = fps[keep..].iter().map(u64::to_string).collect();
    let _ = crate::file_access::write(fp_sidecar(profile_dir), text.join(" "));
}

/// The fingerprint a native artifact dir was stamped with, if any — the
/// visibility companion to [`native_artifact_fingerprint_matches`] (which only
/// returns a bool).  Extends the loud-fallback theme: when a cached cdylib is
/// rejected and rebuilt, the caller can SHOW the stamped-vs-current fp so the
/// cause is legible (a flipped `libloft.rlib` hash vs an absent sidecar) — the
/// data we need before deciding whether to re-key the cdylib gate on the stable
/// published `loft-ffi` version instead of the rlib hash.
#[must_use]
pub fn native_artifact_stamped_fp(profile_dir: &std::path::Path) -> Option<u64> {
    crate::file_access::read_to_string(fp_sidecar(profile_dir))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
}

/// Clear a native build target whose existing artifact
/// was produced by ANOTHER loft build (fingerprint mismatch), so the
/// follow-up `cargo build` cannot no-op over it.  cargo is structurally
/// blind to a loft upgrade here: the package crate's sources and the
/// captured RUSTFLAGS can be byte-identical across loft builds while the
/// generated ABI changed — and the post-build stamp would then launder the
/// stale artifact with the NEW fingerprint.  Returns whether it cleared.
/// Clears ONLY on a present-and-mismatched sidecar (proof of another loft
/// build); an absent sidecar is unknown provenance — commonly a legitimate
/// hand-built artifact — and keeps the build-and-stamp path.  `fp == 0`
/// (nothing to fingerprint) never clears, matching
/// [`native_artifact_fingerprint_matches`]' existence-only fallback.
pub fn clear_stale_native_target(
    target_root: &std::path::Path,
    lib_name: &str,
    rlib_name: &str,
    fp: u64,
) -> bool {
    if fp == 0 {
        return false;
    }
    let release_dir = target_root.join("release");
    let artifact_present = crate::file_access::exists(release_dir.join(lib_name))
        || crate::file_access::exists(release_dir.join(rlib_name));
    // Clear only on a PRESENT-and-mismatched sidecar — proof the artifact
    // was stamped by another loft build.  An ABSENT sidecar is unknown
    // provenance and commonly a legitimate HAND-BUILT artifact (`cargo
    // build` in the library's `native/` dir — the documented workflow; the
    // `tests/lib` fixture cdylibs are exactly this) — deleting those breaks
    // the dev loop, so they keep the pre-existing build-and-stamp path.
    let stamped = crate::file_access::read_to_string(release_dir.join(".loft-build-fp"))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok());
    if artifact_present && stamped.is_some_and(|s| s != fp) {
        let _ = crate::file_access::remove_dir_all(target_root);
        return true;
    }
    false
}

/// The `(bundle, manifest)` paths for the whole-program cache of
/// the script at `script_abspath`, resolved against the `--lib` search path
/// `lib_dirs`.  The manifest (every parsed source + its content hash) detects drift
/// in any input — stdlib, lazily-loaded libs, or the script.
///
/// **The search path is part of the key, not just of what it resolved to** (loft#930).
/// One script run against two library trees is two programs, and keying on the script
/// alone would reuse the first tree's build because the manifest only re-validates the
/// files that the cached build resolved.  The environment is part of the key for the
/// same reason: a lowering switch parses another program (`env_counts`, loft#1697).
///
/// @C70 — one cached image per program, never one per library.
#[must_use]
pub fn program_cache_paths(
    script_abspath: &str,
    lib_dirs: &[String],
) -> (std::path::PathBuf, std::path::PathBuf) {
    let mut h = Sha256::new();
    h.update(script_abspath.as_bytes());
    // Length-prefixed so `["ab", "c"]` and `["a", "bc"]` cannot hash alike, and in
    // ORDER, because the search path is ordered: the same dirs listed differently can
    // resolve a name to a different file.
    for dir in lib_dirs {
        h.update(u32::try_from(dir.len()).unwrap_or(u32::MAX).to_le_bytes());
        h.update(dir.as_bytes());
    }
    // A slot per environment: a run under a lowering switch parses a different program, and
    // sharing one slot would make every run after a switch run cold (the stdlib key, which
    // the manifest pins, folds in the same signature — so a shared slot would miss, not lie).
    // The home directory, where installed packages lie, is no `LOFT_*` variable.
    let home = ["HOME", "USERPROFILE"]
        .map(|name| std::env::var(name).unwrap_or_default())
        .join("\n");
    for part in [semantic_env_signature(), home] {
        h.update(u32::try_from(part.len()).unwrap_or(u32::MAX).to_le_bytes());
        h.update(part.as_bytes());
    }
    let key: [u8; 32] = h.finalize().into();
    let base = cache_base_dir();
    let stem = format!("program-{}", hex32(&key));
    (
        base.join(format!("{stem}.store")),
        base.join(format!("{stem}.manifest")),
    )
}

/// The sidecar beside a program's manifest that names the NATIVE binary
/// built from the program the manifest validates (`program-<key>.native`).  It lives
/// with the manifest because its validity is the manifest's: a native run that finds
/// both current execs the binary without parsing, and one evicts with the other.
#[must_use]
pub fn native_sidecar_path(manifest: &std::path::Path) -> std::path::PathBuf {
    crate::file_access::with_extension(manifest, "native")
}

/// Default budget (MiB) for the program-cache directory
/// before eviction kicks in.  ~512 MiB ≈ 70 bundles at the measured ~7 MiB each;
/// overridable via `LOFT_CACHE_MAX_MB`.
const DEFAULT_CACHE_MAX_MB: u64 = 512;

/// The program-cache size budget in bytes (`LOFT_CACHE_MAX_MB` × 1 MiB, default
/// [`DEFAULT_CACHE_MAX_MB`]).  A malformed value falls back to the default.
#[must_use]
pub(crate) fn program_cache_budget_bytes() -> u64 {
    std::env::var("LOFT_CACHE_MAX_MB")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CACHE_MAX_MB)
        .saturating_mul(1024 * 1024)
}

/// The idle-TTL after which an *unused* cached artifact is
/// evicted (`LOFT_CACHE_TTL_HOURS`, default 24 h).  A re-use ([`touch_now`]) or a
/// re-save refreshes the entry's mtime, so an actively-used "library set" persists
/// indefinitely while a one-off ages out — "store common sets longer, clear when
/// idle 24 h" (@C71).  A malformed value falls back to the default.
#[must_use]
pub(crate) fn cache_ttl() -> std::time::Duration {
    let hours = std::env::var("LOFT_CACHE_TTL_HOURS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(24);
    std::time::Duration::from_secs(hours.saturating_mul(3600))
}

/// Mark a cached file as used *now* (touch-on-use): bumps its
/// modification time so the idle-TTL GC keeps it.  Best-effort (no-op if the file
/// is missing / unopenable).
/// The per-platform handle rule is `file_access::set_modified`'s.
pub fn touch_now(path: &std::path::Path) {
    let _ = crate::file_access::set_modified(
        crate::file_access::PathText::from_os(path),
        std::time::SystemTime::now(),
    );
}

/// Bound program-cache growth.  With the cache
/// default-on each distinct script gets its own `program-<hash>.store` bundle
/// (~7 MiB) and nothing removes them.  Eviction is **idle-TTL primary**
/// ([`cache_ttl`]) — drop any bundle not used within the TTL — with the size-cap
/// ([`program_cache_budget_bytes`]) as a runaway backstop.  Whole (`.store` +
/// `.store.dschema` + `.manifest` + `.native`) sets go together.  Best-effort.
pub fn prune_program_cache() {
    prune_dir(&cache_base_dir(), program_cache_budget_bytes(), cache_ttl());
}

/// The eviction core, factored out of [`prune_program_cache`] so it is testable
/// against a temp dir with an explicit budget + TTL (no env, no global cache dir).
/// Only `program-*.store` files (and their sibling `.manifest` / `.native`) are considered;
/// any other cache file (e.g. the stdlib bundle) is left untouched.  Pass 1 drops
/// every bundle idle longer than `ttl` (the primary policy); pass 2 is the
/// oldest-first size-cap backstop on what remains.
fn prune_dir(base: &std::path::Path, budget_bytes: u64, ttl: std::time::Duration) {
    let Ok(entries) = crate::file_access::read_dir(base) else {
        return;
    };
    prune_orphan_sidecars(&entries, |stem| stem.starts_with("program-"));
    struct Bundle {
        store: std::path::PathBuf,
        mtime: std::time::SystemTime,
        size: u64,
    }
    let mut bundles: Vec<Bundle> = Vec::new();
    for entry in &entries {
        let is_program_store = !entry.last_is_unspellable()
            && entry.extension() == Some("store")
            && entry.file_name().is_some_and(|n| n.starts_with("program-"));
        if !is_program_store {
            continue;
        }
        // `DirEntry::metadata` did not follow a link: neither does this.
        let Ok(meta) = crate::file_access::symlink_metadata(entry) else {
            continue;
        };
        bundles.push(Bundle {
            store: entry.os_spelling(),
            mtime: meta.modified().unwrap_or(std::time::UNIX_EPOCH),
            size: meta.len(),
        });
    }
    let now = std::time::SystemTime::now();
    let remove_pair = |store: &std::path::Path| {
        let _ = crate::file_access::remove_file(store);
        let _ = crate::file_access::remove_file(crate::schema_sidecar::dschema_path(store));
        let manifest = crate::file_access::with_extension(store, "manifest");
        let _ = crate::file_access::remove_file(native_sidecar_path(&manifest));
        let _ = crate::file_access::remove_file(manifest);
    };
    // Pass 1 — idle-TTL: drop any bundle not used within `ttl`.
    bundles.retain(|b| {
        if now.duration_since(b.mtime).unwrap_or_default() > ttl {
            remove_pair(&b.store);
            false
        } else {
            true
        }
    });
    // Pass 2 — size-cap backstop on the survivors.
    let mut total: u64 = bundles.iter().map(|b| b.size).sum();
    if total <= budget_bytes {
        return;
    }
    bundles.sort_by_key(|b| b.mtime); // oldest first
    for b in &bundles {
        if total <= budget_bytes {
            break;
        }
        remove_pair(&b.store);
        total = total.saturating_sub(b.size);
    }
}

/// How many stdlib images the cache keeps (loft#1859).  One image serves every binary of one
/// compiler build ([`build_identity_tag`]), so the images in use at once are one per build
/// that is still running — a checkout's debug and release builds, a sibling checkout's, a
/// falsify control — which this covers with room to spare.  An image dropped while wanted is
/// a cold parse of `default/`, then written again.
pub const KEEP_STDLIB_IMAGES: usize = 16;

/// How many stdlib fingerprint stamps ([`stdlib_fingerprint`]) the cache keeps.  A stamp is
/// one per configuration — a build, the directory it parses, the counting `LOFT_*`
/// environment — so a test that hands its program a fresh `LOFT_*` value per run writes one
/// per run.  A stamp dropped while wanted costs one hash of `default/`, then is written again.
pub const KEEP_STDLIB_STAMPS: usize = 64;

/// After writing a stdlib image: keep the [`KEEP_STDLIB_IMAGES`] most recently USED (a warm
/// load bumps an image's mtime) and remove the rest; the same for the fingerprint stamps,
/// newest [`KEEP_STDLIB_STAMPS`] by when each was written.  Each build writes one image and
/// none reads another's, so without this the directory only grows.  A process that still maps
/// a removed image keeps reading it; one that has yet to open it parses cold.
pub fn prune_stdlib_images() {
    prune_stdlib_dir(&cache_base_dir(), KEEP_STDLIB_IMAGES);
}

/// `@FR-S-Pair` — remove each `<stem>.store.dschema` among `entries` whose `<stem>.store` is
/// gone, for the stems `is_ours` accepts.  A sidecar alone is one an eviction without this
/// clause left behind when it removed the image, and nothing reads it.  The writer renames
/// the image into place BEFORE its sidecar, so a live pair is never a lone sidecar.
fn prune_orphan_sidecars(entries: &[crate::file_access::PathText], is_ours: impl Fn(&str) -> bool) {
    for entry in entries {
        let Some(name) = entry.parts().last() else {
            continue;
        };
        let Some(store_name) = name.strip_suffix(".dschema") else {
            continue;
        };
        if !store_name.strip_suffix(".store").is_some_and(&is_ours) {
            continue;
        }
        let sidecar = entry.os_spelling();
        // `<stem>.store.dschema` without its last extension is `<stem>.store`.
        if !crate::file_access::exists(crate::file_access::with_extension(&sidecar, "")) {
            let _ = crate::file_access::remove_file(&sidecar);
        }
    }
}

/// [`prune_stdlib_images`] against an explicit directory, for the tests.  Only a
/// `stdlib-<64 hex>.store` name is considered.
fn prune_stdlib_dir(base: &std::path::Path, keep: usize) {
    use crate::file_access as fa;
    let Ok(entries) = fa::read_dir(fa::PathText::from_os(base)) else {
        return;
    };
    prune_orphan_sidecars(&entries, |stem| {
        stem.strip_prefix("stdlib-")
            .is_some_and(|k| k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()))
    });
    let images: Vec<fa::PathText> = entries
        .iter()
        .filter(|p| {
            p.parts().last().is_some_and(|n| {
                n.strip_prefix("stdlib-")
                    .and_then(|r| r.strip_suffix(".store"))
                    .is_some_and(|k| k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()))
            })
        })
        .cloned()
        .collect();
    let stamps = newest_first(
        entries
            .iter()
            .filter(|p| {
                p.parts().last().is_some_and(|n| {
                    n.strip_prefix("stdlib-fingerprint-")
                        .and_then(|r| r.strip_suffix(".stamp"))
                        .is_some_and(|k| k.len() == 16 && k.bytes().all(|b| b.is_ascii_hexdigit()))
                })
            })
            .cloned()
            .collect(),
    );
    for path in stamps.iter().skip(KEEP_STDLIB_STAMPS) {
        let _ = fa::remove_file(path);
    }
    for path in newest_first(images).iter().skip(keep) {
        let _ = fa::remove_file(path);
        // The image's layout sidecar goes with it (`save_bundle` writes one beside it).
        let _ = fa::remove_file(crate::schema_sidecar::dschema_path(&path.os_spelling()));
    }
}

/// `paths` by modification time, newest first; an unreadable time sorts last.
fn newest_first(paths: Vec<crate::file_access::PathText>) -> Vec<crate::file_access::PathText> {
    let mut dated: Vec<(std::time::SystemTime, crate::file_access::PathText)> = paths
        .into_iter()
        .map(|p| {
            let at = crate::file_access::metadata(&p)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (at, p)
        })
        .collect();
    dated.sort_by_key(|d| std::cmp::Reverse(d.0));
    dated.into_iter().map(|d| d.1).collect()
}

#[cfg(test)]
mod tests {
    /// A release bundle's binary is named by what it was built from, so the copy
    /// a user unpacks, with that machine's file times, is the binary the release built library
    /// artifacts with; any other binary keeps its file's time in its name (loft#1776).
    #[test]
    fn a_release_binary_is_named_by_its_build_not_its_file_time() {
        let at = |t: &'static str| move || t.to_string();
        assert_eq!(
            super::exe_identity_of(true, &at("1.5")),
            super::exe_identity_of(true, &at("2.7")),
            "a release binary unpacked at another time is another loft"
        );
        assert_ne!(
            super::exe_identity_of(false, &at("1.5")),
            super::exe_identity_of(false, &at("2.7")),
            "CONTROL: a development binary rebuilt from the same commit keeps one identity"
        );
        assert_ne!(
            super::exe_identity_of(true, &at("1.5")),
            super::exe_identity_of(false, &at("1.5")),
        );
    }

    /// loft#930 — the `--lib` search path is part of the program-cache key.  Keying on
    /// the script path alone made one script run against two library trees reuse the
    /// FIRST tree's build, and the drift manifest could not catch it: it re-validates the
    /// files that run resolved, which are still unchanged.  A consumer's A/B harness
    /// compared an arm against itself and read the identical output as a pass.
    #[test]
    fn the_lib_search_path_is_part_of_the_program_cache_key() {
        let script = "/abs/path/prog.loft";
        let (bundle1, manifest1) = super::program_cache_paths(script, &["/abs/lib1".to_string()]);
        let (bundle2, manifest2) = super::program_cache_paths(script, &["/abs/lib2".to_string()]);
        assert_ne!(
            bundle1, bundle2,
            "a different --lib must key a different bundle"
        );
        assert_ne!(manifest1, manifest2);

        // Same script, same path → the same slot, or nothing would ever hit warm.
        let (again, _) = super::program_cache_paths(script, &["/abs/lib1".to_string()]);
        assert_eq!(bundle1, again, "an unchanged --lib must reuse its bundle");

        // ORDER matters: the search path is ordered, so the same dirs listed differently
        // can resolve a name to a different file.
        let ab = super::program_cache_paths(script, &["/a".to_string(), "/b".to_string()]);
        let ba = super::program_cache_paths(script, &["/b".to_string(), "/a".to_string()]);
        assert_ne!(ab.0, ba.0, "search-path order must key distinctly");

        // Length-prefixed, so a split cannot be forged by concatenation.
        let split = super::program_cache_paths(script, &["/ab".to_string(), "/c".to_string()]);
        let joined = super::program_cache_paths(script, &["/ab/c".to_string()]);
        assert_ne!(
            split.0, joined.0,
            "concatenation must not collide with a split"
        );

        // And no lib dirs at all is its own key, not any of the above.
        let none = super::program_cache_paths(script, &[]);
        assert_ne!(none.0, bundle1);
    }

    use super::*;

    fn sample() -> Vec<(String, String)> {
        vec![
            ("01_code.loft".to_string(), "fn a() {}".to_string()),
            ("02_files.loft".to_string(), "fn b() {}".to_string()),
        ]
    }

    #[test]
    fn key_is_deterministic() {
        // Identical inputs → identical key, across repeated calls.
        let a = stdlib_cache_key("default", &sample());
        let b = stdlib_cache_key("default", &sample());
        assert_eq!(a, b, "same inputs must yield the same key");
    }

    #[test]
    fn key_changes_on_stdlib_content() {
        // The retirement bug: a stdlib edit MUST change the key.
        let base = stdlib_cache_key("default", &sample());
        let mut edited = sample();
        edited[0].1.push_str(" // tweak");
        assert_ne!(
            base,
            stdlib_cache_key("default", &edited),
            "editing default/*.loft content must invalidate the cache"
        );
    }

    #[test]
    fn key_changes_on_stdlib_name() {
        let base = stdlib_cache_key("default", &sample());
        let mut renamed = sample();
        renamed[0].0 = "01_core.loft".to_string();
        assert_ne!(
            base,
            stdlib_cache_key("default", &renamed),
            "renaming a stdlib file must invalidate the cache"
        );
    }

    #[test]
    fn key_changes_on_file_count() {
        let base = stdlib_cache_key("default", &sample());
        let mut more = sample();
        more.push(("03_text.loft".to_string(), "fn c() {}".to_string()));
        assert_ne!(
            base,
            stdlib_cache_key("default", &more),
            "adding a stdlib file must invalidate the cache"
        );
    }

    #[test]
    fn key_is_order_sensitive() {
        // Reordering files is a different stdlib (load order matters for
        // parse); the key must reflect it.
        let base = stdlib_cache_key("default", &sample());
        let mut swapped = sample();
        swapped.swap(0, 1);
        assert_ne!(
            base,
            stdlib_cache_key("default", &swapped),
            "stdlib file order is part of the key"
        );
    }

    #[test]
    fn boundary_shift_changes_key() {
        // Moving a byte across the name/content boundary must not
        // collide (length-prefixing guarantees this).
        let a = stdlib_cache_key("default", &[("ab".to_string(), "c".to_string())]);
        let b = stdlib_cache_key("default", &[("a".to_string(), "bc".to_string())]);
        assert_ne!(a, b, "field boundaries must not be ambiguous");
    }

    #[test]
    fn feature_signature_is_stable() {
        // Two calls in the same build must agree (deterministic order).
        assert_eq!(feature_signature(), feature_signature());
        // The default native build enables threading; sanity-check the
        // signature is non-empty there so the key actually varies by
        // build config.
        #[cfg(feature = "threading")]
        assert!(feature_signature().contains("threading"));
    }

    #[test]
    fn collect_stdlib_sources_reads_default_dir_sorted() {
        // The real default/ dir relative to the crate root.
        let srcs = collect_stdlib_sources("default");
        assert!(
            srcs.len() >= 3,
            "expected the stdlib .loft files, got {}",
            srcs.len()
        );
        assert!(
            srcs.iter()
                .all(|(n, _)| crate::file_access::extension(n).as_deref() == Some("loft"))
        );
        // Sorted by filename → deterministic key.
        let mut sorted = srcs.clone();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(srcs, sorted, "sources must be returned sorted by filename");
        // 01_code.loft is always present and non-empty.
        assert!(
            srcs.iter()
                .any(|(n, c)| n == "01_code.loft" && !c.is_empty())
        );
    }

    // #274 — the native-artifact cache key MUST change when the RUSTFLAGS that fix a
    // shared transitive dep's SVH change; otherwise a package rlib built by a `-g`
    // loft is reused by a no-`-g` loft and its bundled `libloading` collides with
    // loft's copy at the consumer link ("colliding StableCrateId").  Guards the pure
    // cores so a regression is caught without an end-to-end native build.
    #[test]
    fn native_cache_key_is_rustflags_sensitive() {
        // Different flags → different rustflags fingerprint.
        assert_ne!(
            rustflags_fp_of("-g"),
            rustflags_fp_of(""),
            "a flag change must change the rustflags fingerprint"
        );
        assert_eq!(
            rustflags_fp_of("-g"),
            rustflags_fp_of("-g"),
            "the fingerprint must be deterministic"
        );
        // …and that propagates through the combined cache key.
        let ffi = 0xABCD_1234_5678_9ABC;
        assert_ne!(
            combine_native_cache_key(ffi, rustflags_fp_of("-g")),
            combine_native_cache_key(ffi, rustflags_fp_of("")),
            "the cache key must change when RUSTFLAGS change (same loft-ffi)"
        );
        // A loft-ffi change still changes the key (the original dimension is kept).
        assert_ne!(
            combine_native_cache_key(ffi, rustflags_fp_of("-g")),
            combine_native_cache_key(ffi ^ 1, rustflags_fp_of("-g")),
            "the cache key must still track the loft-ffi fingerprint"
        );
        // Never 0 — that is the `native_artifact_fingerprint_matches` match-anything
        // sentinel; the key tripping it would silently reuse any stale rlib.
        assert_ne!(
            combine_native_cache_key(0, 0),
            0,
            "key must avoid the 0 sentinel"
        );
        assert_ne!(native_artifact_cache_key(), 0);
    }

    #[test]
    fn native_cache_key_is_independent_of_the_loft_build() {
        // The key stamps hand-written package crates, which do not
        // depend on the loft crate; the generated `loft_auto_*` cdylib is content-
        // addressed by its NAME (loft#715).  So the loft build — committed or not — must
        // NOT move this key.  `stale_fingerprint_forces_rebuild_and_restamp` proves the
        // sidecar mechanism; this pins the key's inputs.
        let abi = combine_native_cache_key(0xABCD_1234, 0x5678_9ABC);
        let base = native_artifact_cache_key_of(abi, "1.0.0");
        assert_eq!(
            base,
            native_artifact_cache_key_of(abi, "1.0.0"),
            "the key is a pure function of ABI, RUSTFLAGS and version"
        );
        assert_ne!(
            base,
            native_artifact_cache_key_of(abi, "1.1.0"),
            "a LOFT_VERSION bump must move the key"
        );
        // The ABI/RUSTFLAGS dimension still matters after folding the version in.
        assert_ne!(
            base,
            native_artifact_cache_key_of(abi ^ 1, "1.0.0"),
            "an FFI-ABI / RUSTFLAGS change must still move the key"
        );
        // The key proper is never the 0 match-anything sentinel.
        assert_ne!(native_artifact_cache_key_of(0, ""), 0);
    }

    /// The stamped fingerprint answers from its stamp while nothing moved, recomputes when a
    /// file's content changes under the same size (the mtime moves), and gives the same key
    /// again when only an mtime moved.
    #[test]
    fn stdlib_fingerprint_follows_the_sources_through_its_stamp() {
        let dir = std::env::temp_dir().join(format!("loft_stdlib_fp_{}", std::process::id()));
        let _ = crate::file_access::remove_dir_all(&dir);
        let lib = dir.join("default");
        crate::file_access::create_dir_all(&lib).unwrap();
        crate::file_access::write(lib.join("01_a.loft"), "fn a() -> integer { 1 }\n").unwrap();
        crate::file_access::write(lib.join("02_b.loft"), "fn b() -> integer { 2 }\n").unwrap();
        let lib_s = lib.to_string_lossy().into_owned();
        let first = stdlib_fingerprint_in(&lib_s, &dir).expect("two sources");
        let stamps = || {
            crate::file_access::read_dir(&dir)
                .unwrap()
                .iter()
                .filter(|p| crate::file_access::has_extension(*p, "stamp"))
                .count()
        };
        assert_eq!(stamps(), 1, "the first call wrote its stamp");
        // A second call answers from the stamp: the same fingerprint, no new file.
        assert_eq!(stdlib_fingerprint_in(&lib_s, &dir), Some(first));
        assert_eq!(stamps(), 1);
        // The same size, other bytes: the mtime moves, the sources are read, the key differs.
        std::thread::sleep(std::time::Duration::from_millis(2));
        crate::file_access::write(lib.join("02_b.loft"), "fn b() -> integer { 3 }\n").unwrap();
        let changed = stdlib_fingerprint_in(&lib_s, &dir).expect("still two sources");
        assert_ne!(
            changed.0, first.0,
            "an edit under the same size must move the key"
        );
        assert_ne!(changed.1, first.1);
        // Only the mtime moves: the sources are read again and the key is the same.
        crate::file_access::set_modified(
            crate::file_access::PathText::from_os(&lib.join("01_a.loft")),
            std::time::SystemTime::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            stdlib_fingerprint_in(&lib_s, &dir),
            Some(changed),
            "a touch keeps the key"
        );
        // The fingerprint of the sources read directly agrees with the stamped one.
        let srcs = collect_stdlib_sources(&lib_s);
        assert_eq!(changed.0, stdlib_cache_key(&lib_s, &srcs));
        assert_eq!(changed.1, source_hash(&srcs));
        // Without the file last in name order, the new stamp is a prefix of the old one and
        // must miss all the same.
        crate::file_access::remove_file(lib.join("02_b.loft")).unwrap();
        let one = stdlib_fingerprint_in(&lib_s, &dir).expect("one source");
        assert_ne!(one.0, changed.0, "a removed last file must move the key");
        assert_eq!(
            one.0,
            stdlib_cache_key(&lib_s, &collect_stdlib_sources(&lib_s))
        );
        let _ = crate::file_access::remove_dir_all(&dir);
    }

    #[test]
    fn collect_stdlib_sources_missing_dir_is_empty() {
        let unexpected = collect_stdlib_sources("nonexistent-dir-xyz");
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    #[test]
    fn native_artifact_fingerprint_sidecar_gate() {
        let dir = std::env::temp_dir().join(format!("loft_fpgate_{}", std::process::id()));
        let _ = crate::file_access::remove_dir_all(&dir);
        crate::file_access::create_dir_all(&dir).unwrap();
        // No sidecar yet → a non-zero fp must NOT match (forces a rebuild).
        assert!(!native_artifact_fingerprint_matches(&dir, 0xABCD));
        // Stamp it: the same fp matches, a different (stale) one does not.
        write_native_artifact_fingerprint(&dir, 0xABCD);
        assert!(native_artifact_fingerprint_matches(&dir, 0xABCD));
        assert!(
            !native_artifact_fingerprint_matches(&dir, 0x1234),
            "a stale loft fingerprint must not match → forces a rebuild"
        );
        // fp == 0 (can't fingerprint) is the existence-only fallback → matches.
        assert!(native_artifact_fingerprint_matches(&dir, 0));
        // Writing fp == 0 is a no-op — it must not clobber the real stamp.
        write_native_artifact_fingerprint(&dir, 0);
        assert!(
            native_artifact_fingerprint_matches(&dir, 0xABCD),
            "a 0-fp write must not overwrite the existing stamp"
        );
        let _ = crate::file_access::remove_dir_all(&dir);
    }

    /// The wasm runtime rlib serves every loft build of one source tree: a release and a
    /// debug binary alternating keep both stamps (no lock, no cargo per call), a real
    /// rebuild forgets every build that does not match it, and the set stays bounded.
    #[test]
    fn a_runtime_rlib_is_stamped_for_every_build_it_serves() {
        let dir = std::env::temp_dir().join(format!("loft_runtime_fp_{}", std::process::id()));
        let _ = crate::file_access::remove_dir_all(&dir);
        crate::file_access::create_dir_all(&dir).unwrap();
        // The single-number sidecar every older loft wrote still reads.
        write_native_artifact_fingerprint(&dir, 11);
        assert!(runtime_fingerprint_matches(&dir, 11));
        assert!(!runtime_fingerprint_matches(&dir, 22));
        // A cargo no-op for build 22: both builds are current.
        stamp_runtime_fingerprint(&dir, 22, false);
        assert!(runtime_fingerprint_matches(&dir, 11) && runtime_fingerprint_matches(&dir, 22));
        // A real rebuild for build 33: only 33.
        stamp_runtime_fingerprint(&dir, 33, true);
        assert!(runtime_fingerprint_matches(&dir, 33));
        assert!(!runtime_fingerprint_matches(&dir, 11) && !runtime_fingerprint_matches(&dir, 22));
        // Bounded: the oldest falls out after RUNTIME_FPS_KEPT.
        for fp in 40..40 + RUNTIME_FPS_KEPT as u64 {
            stamp_runtime_fingerprint(&dir, fp, false);
        }
        assert!(!runtime_fingerprint_matches(&dir, 33));
        assert!(runtime_fingerprint_matches(
            &dir,
            40 + RUNTIME_FPS_KEPT as u64 - 1
        ));
        let _ = crate::file_access::remove_dir_all(&dir);
    }

    #[test]
    fn loft_build_fingerprint_is_deterministic() {
        // Memoised + content-hashed → stable within a process (the value depends
        // on whether the rlib is present in this test layout; assert determinism).
        assert_eq!(loft_build_fingerprint(), loft_build_fingerprint());
    }

    #[test]
    fn loft_build_fingerprint_is_never_spuriously_zero() {
        // M1c: a real fingerprint (never `0`) is what keeps the staleness gate
        // *enabled* — `fp == 0` makes `native_artifact_fingerprint_matches` match
        // anything, silently reusing a stale cdylib (the viewer `native function not
        // loaded` stub).  With no rlib beside the exe it falls back to the binary's
        // hash, so any runnable loft (exe always exists) yields a usable fingerprint.
        assert_ne!(
            loft_build_fingerprint(),
            0,
            "fingerprint must fall back to the loft binary, never degrade to 0"
        );
    }

    #[test]
    fn cache_decision_precedence() {
        // The kill switch is the one setting: on without it, off with it — a development
        // build included, which the policy treats like any other.
        assert!(cache_decision(false));
        assert!(!cache_decision(true));
    }

    #[test]
    fn clear_stale_native_target_clears_only_mismatched_artifacts() {
        let root = std::env::temp_dir().join(format!("loft_stale_clear_{}", std::process::id()));
        let release = root.join("release");
        let setup = |sidecar: Option<&str>| {
            let _ = crate::file_access::remove_dir_all(&root);
            crate::file_access::create_dir_all(&release).unwrap();
            crate::file_access::write(release.join("libprobe.so"), b"so").unwrap();
            if let Some(s) = sidecar {
                crate::file_access::write(release.join(".loft-build-fp"), s).unwrap();
            }
        };
        // 1. Mismatched sidecar → cleared (the laundering hazard: cargo can
        //    no-op over a stale artifact, then the stamp would bless it).
        setup(Some("999"));
        assert!(clear_stale_native_target(
            &root,
            "libprobe.so",
            "libprobe.rlib",
            7
        ));
        assert!(
            !crate::file_access::exists(&release),
            "stale target must be removed"
        );
        // 2. Matching sidecar → kept.
        setup(Some("7"));
        assert!(!clear_stale_native_target(
            &root,
            "libprobe.so",
            "libprobe.rlib",
            7
        ));
        assert!(
            crate::file_access::exists(release.join("libprobe.so")),
            "fresh artifact kept"
        );
        // 3. Missing sidecar = unknown provenance, commonly a legitimate
        //    HAND-BUILT artifact (the documented `cargo build` workflow;
        //    the tests/lib fixture cdylibs) → NOT cleared, keeps the
        //    pre-existing build-and-stamp path.
        setup(None);
        assert!(!clear_stale_native_target(
            &root,
            "libprobe.so",
            "libprobe.rlib",
            7
        ));
        assert!(
            crate::file_access::exists(release.join("libprobe.so")),
            "hand-built artifact kept"
        );
        // 4. No artifact at all → nothing to clear (first build).
        let _ = crate::file_access::remove_dir_all(&root);
        crate::file_access::create_dir_all(&release).unwrap();
        assert!(!clear_stale_native_target(
            &root,
            "libprobe.so",
            "libprobe.rlib",
            7
        ));
        // 5. fp == 0 (nothing to fingerprint) → existence-only fallback, never clears.
        setup(Some("999"));
        assert!(!clear_stale_native_target(
            &root,
            "libprobe.so",
            "libprobe.rlib",
            0
        ));
        let _ = crate::file_access::remove_dir_all(&root);
    }

    /// `@FR-Art-Key` — a header is held against the sources of the loft that wrote it, not the
    /// commit it was built at: two lofts of equal sources read each other's, and one source
    /// changed refuses it.
    /// @falsified-at f5beacaad9 — a header carried `build_signature`, which holds the commit
    #[test]
    fn a_header_is_held_against_the_sources_not_the_commit() {
        let sig = header_signature();
        assert!(sig.contains(env!("LOFT_BUILD_STAMP")), "{sig}");
        if BUILD_ID.len() >= 7 {
            assert!(!sig.contains(BUILD_ID), "{sig}");
        }
    }

    #[test]
    fn build_signature_is_deterministic_and_carries_version() {
        let a = build_signature();
        assert_eq!(a, build_signature(), "same build → same signature");
        assert!(a.contains(LOFT_VERSION), "signature pins the crate version");
        // Five '|'-separated fields (format|version|build-id|target|features|binary).
        assert_eq!(a.matches('|').count(), 5, "signature shape: {a}");
    }

    #[test]
    fn prune_dir_evicts_oldest_over_budget() {
        use std::time::Duration;
        let dir = std::env::temp_dir().join(format!("loft_prune_{}", std::process::id()));
        let _ = crate::file_access::remove_dir_all(&dir);
        crate::file_access::create_dir_all(&dir).unwrap();
        // Three 10-byte bundles (+ manifests); set distinct mtimes oldest→newest.
        let mk = |name: &str, age_secs: u64| {
            let store = dir.join(format!("{name}.store"));
            crate::file_access::write(&store, b"0123456789").unwrap();
            crate::file_access::write(dir.join(format!("{name}.store.dschema")), b"d").unwrap();
            crate::file_access::write(dir.join(format!("{name}.manifest")), b"m").unwrap();
            let when = std::time::SystemTime::now() - Duration::from_secs(age_secs);
            // Open for WRITE before set_modified: Windows `SetFileTime` needs write
            // access (Unix `futimens` works on a read-only fd), matching `touch_now`.
            crate::file_access::open_with(&store, std::fs::OpenOptions::new().write(true))
                .unwrap()
                .set_modified(when)
                .unwrap();
        };
        mk("program-aaa", 300); // oldest
        mk("program-bbb", 200);
        mk("program-ccc", 100); // newest
        // A non-program file must be left alone.
        crate::file_access::write(dir.join("stdlib-zzz.store"), b"keepme").unwrap();

        // Budget 25 bytes: 3×10 = 30 > 25 → evict the single oldest (→ 20 ≤ 25).
        // TTL of a year so the (recent-mtime) bundles never trip the idle pass —
        // this exercises the size-cap backstop in isolation.
        prune_dir(&dir, 25, Duration::from_hours(24 * 365));
        assert!(
            !crate::file_access::exists(dir.join("program-aaa.store")),
            "oldest store evicted"
        );
        assert!(
            !crate::file_access::exists(dir.join("program-aaa.manifest")),
            "oldest manifest evicted with it"
        );
        assert!(
            !crate::file_access::exists(dir.join("program-aaa.store.dschema")),
            "oldest layout sidecar evicted with it"
        );
        assert!(
            crate::file_access::exists(dir.join("program-bbb.store.dschema")),
            "a kept bundle keeps its sidecar"
        );
        assert!(
            crate::file_access::exists(dir.join("program-bbb.store")),
            "newer bundle kept"
        );
        assert!(
            crate::file_access::exists(dir.join("program-ccc.store")),
            "newest bundle kept"
        );
        assert!(
            crate::file_access::exists(dir.join("stdlib-zzz.store")),
            "non-program cache file untouched"
        );
        let _ = crate::file_access::remove_dir_all(&dir);
    }

    #[test]
    fn prune_dir_idle_ttl_evicts_unused() {
        use std::time::Duration;
        let dir = std::env::temp_dir().join(format!("loft_idle_{}", std::process::id()));
        let _ = crate::file_access::remove_dir_all(&dir);
        crate::file_access::create_dir_all(&dir).unwrap();
        let mk = |name: &str, age_secs: u64| {
            let store = dir.join(format!("{name}.store"));
            crate::file_access::write(&store, b"x").unwrap();
            crate::file_access::write(dir.join(format!("{name}.manifest")), b"m").unwrap();
            let when = std::time::SystemTime::now() - Duration::from_secs(age_secs);
            // Open for WRITE before set_modified: Windows `SetFileTime` needs write
            // access (Unix `futimens` works on a read-only fd), matching `touch_now`.
            crate::file_access::open_with(&store, std::fs::OpenOptions::new().write(true))
                .unwrap()
                .set_modified(when)
                .unwrap();
        };
        mk("program-fresh", 60); // used a minute ago
        mk("program-stale", 2 * 86400); // idle two days
        // Huge budget so the size-cap never fires → only the idle-TTL pass acts.
        // TTL = 1 day: the 2-day-idle bundle is evicted, the fresh one kept.
        prune_dir(&dir, u64::MAX, Duration::from_hours(24));
        assert!(
            crate::file_access::exists(dir.join("program-fresh.store")),
            "a recently-used bundle is kept regardless of age"
        );
        assert!(
            !crate::file_access::exists(dir.join("program-stale.store")),
            "a bundle idle longer than the TTL is evicted"
        );
        assert!(
            !crate::file_access::exists(dir.join("program-stale.manifest")),
            "the idle bundle's manifest is evicted with it"
        );
        let _ = crate::file_access::remove_dir_all(&dir);
    }

    /// loft#1859 — the stdlib images are bounded: the newest `keep` stay, the rest go, and
    /// nothing but a `stdlib-<64 hex>.store` is touched.
    #[test]
    fn stdlib_images_keep_the_newest_and_nothing_else() {
        use crate::file_access as fa;
        use std::time::{Duration, SystemTime};
        let dir = std::env::temp_dir().join(format!("loft_stdlib_prune_{}", std::process::id()));
        let root = fa::PathText::from_os(&dir);
        let _ = fa::remove_dir_all(&root);
        fa::create_dir_all(&root).unwrap();
        let name = |i: u8| format!("stdlib-{}.store", format!("{i:02x}").repeat(32));
        for i in 0..5u8 {
            let p = root.join(&name(i));
            fa::write(&p, b"img").unwrap();
            fa::write(root.join(&format!("{}.dschema", name(i))), b"d").unwrap();
            let when = SystemTime::now() - Duration::from_secs(1000 - u64::from(i) * 100);
            fa::open_read_write(&p).unwrap().set_modified(when).unwrap();
        }
        fa::write(root.join("stdlib-zzz.store"), b"keepme").unwrap();
        fa::write(root.join("program-aaa.store"), b"keepme").unwrap();
        prune_stdlib_dir(&dir, 2);
        for i in 0..3u8 {
            assert!(!fa::exists(root.join(&name(i))), "older image {i} removed");
            assert!(
                !fa::exists(root.join(&format!("{}.dschema", name(i)))),
                "older image {i}'s sidecar removed with it"
            );
        }
        for i in 3..5u8 {
            assert!(fa::exists(root.join(&name(i))), "newest image {i} kept");
            assert!(
                fa::exists(root.join(&format!("{}.dschema", name(i)))),
                "newest image {i} keeps its sidecar"
            );
        }
        assert!(
            fa::exists(root.join("stdlib-zzz.store")),
            "a foreign name is left alone"
        );
        assert!(
            fa::exists(root.join("program-aaa.store")),
            "a program bundle is left alone"
        );
        let _ = fa::remove_dir_all(&root);
    }

    /// The fingerprint stamps are bounded like the images: the newest [`KEEP_STDLIB_STAMPS`]
    /// stay, the older go, and a name that is not a stamp is left alone.
    /// @falsified-at: hand-measured (089c5a96c + this change) — with the stamp removal taken
    /// out, `older stamp 0 removed` fails.
    #[test]
    fn stdlib_stamps_keep_the_newest_and_nothing_else() {
        use crate::file_access as fa;
        use std::time::{Duration, SystemTime};
        let dir = std::env::temp_dir().join(format!("loft_stamp_prune_{}", std::process::id()));
        let root = fa::PathText::from_os(&dir);
        let _ = fa::remove_dir_all(&root);
        fa::create_dir_all(&root).unwrap();
        let name = |i: usize| format!("stdlib-fingerprint-{i:016x}.stamp");
        let count = KEEP_STDLIB_STAMPS + 3;
        for i in 0..count {
            let p = root.join(&name(i));
            fa::write(&p, b"stamp").unwrap();
            // Stamp i is older than stamp i + 1.
            let when = SystemTime::now() - Duration::from_secs(10_000 - i as u64 * 10);
            fa::open_read_write(&p).unwrap().set_modified(when).unwrap();
        }
        for other in [
            "stdlib-fingerprint-zz.stamp",
            "stdlib-fingerprint-0000000000000000.tmp1",
        ] {
            fa::write(root.join(other), b"keepme").unwrap();
        }
        prune_stdlib_dir(&dir, KEEP_STDLIB_IMAGES);
        for i in 0..3 {
            assert!(!fa::exists(root.join(&name(i))), "older stamp {i} removed");
        }
        for i in 3..count {
            assert!(fa::exists(root.join(&name(i))), "newer stamp {i} kept");
        }
        assert!(
            fa::exists(root.join("stdlib-fingerprint-zz.stamp")),
            "a foreign name stays"
        );
        assert!(
            fa::exists(root.join("stdlib-fingerprint-0000000000000000.tmp1")),
            "a stamp being written stays"
        );
        let _ = fa::remove_dir_all(&root);
    }

    /// `@FR-S-Pair` (S0.1b) — a sidecar whose image an older eviction removed is evicted by
    /// both prunes; a sidecar beside its image, and a lone sidecar of a name the prune does not
    /// own, stay.
    #[test]
    fn an_orphaned_sidecar_is_evicted() {
        use crate::file_access as fa;
        let dir = std::env::temp_dir().join(format!("loft_orphan_side_{}", std::process::id()));
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(&dir).unwrap();
        let hex = |i: u8| format!("{i:02x}").repeat(32);
        let files = [
            "program-kept.store".to_string(),
            "program-kept.store.dschema".to_string(),
            "program-gone.store.dschema".to_string(),
            format!("stdlib-{}.store", hex(1)),
            format!("stdlib-{}.store.dschema", hex(1)),
            format!("stdlib-{}.store.dschema", hex(2)),
            "mine.store.dschema".to_string(),
            "stdlib-zzz.store.dschema".to_string(),
        ];
        for f in &files {
            fa::write(dir.join(f), b"x").unwrap();
        }
        prune_dir(&dir, u64::MAX, std::time::Duration::from_hours(24 * 365));
        prune_stdlib_dir(&dir, 8);
        let here = |f: &str| fa::exists(dir.join(f));
        assert!(
            !here("program-gone.store.dschema"),
            "a program image's orphan goes"
        );
        assert!(
            !here(&format!("stdlib-{}.store.dschema", hex(2))),
            "a stdlib image's orphan goes"
        );
        assert!(
            here("program-kept.store.dschema"),
            "a sidecar beside its image stays"
        );
        assert!(
            here(&format!("stdlib-{}.store.dschema", hex(1))),
            "and the stdlib one"
        );
        assert!(
            here("mine.store.dschema"),
            "a sidecar of a name the prune does not own stays"
        );
        assert!(
            here("stdlib-zzz.store.dschema"),
            "a foreign stdlib-like name stays"
        );
        let _ = fa::remove_dir_all(&dir);
    }

    #[test]
    fn cache_path_is_deterministic_and_key_specific() {
        let k1 = stdlib_cache_key("default", &[("x.loft".into(), "a".into())]);
        let k2 = stdlib_cache_key("default", &[("x.loft".into(), "b".into())]);
        let p1 = stdlib_cache_path(&k1);
        assert_eq!(p1, stdlib_cache_path(&k1), "same key → same path");
        assert_ne!(p1, stdlib_cache_path(&k2), "different key → different path");
        assert_ne!(
            k1,
            stdlib_cache_key("/abs/default", &[("x.loft".into(), "a".into())]),
            "a different spelling of the stdlib directory → a different key (loft#1859)"
        );
        let name = crate::file_access::file_name(&p1).unwrap();
        assert!(name.starts_with("stdlib-") && crate::file_access::has_extension(&p1, "store"));
        assert!(
            name.len() == "stdlib-".len() + 64 + ".store".len(),
            "filename embeds 64-hex key"
        );
    }
}
