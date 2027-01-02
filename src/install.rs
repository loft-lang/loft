// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I77 — Registry / manifest / lockfile resolution

//! `loft install` orchestration — drives the full install flow
//! described in [PKG_REGISTRY.md § `loft install` flow](../doc/claude/PKG_REGISTRY.md#loft-install-flow).
//!
//! Covers PKG.REG R4 (single-package install), R5 (project-wide
//! install), R6 (`loft update`), R7 (transitive resolution).  The
//! actual CLI plumbing (`loft install` subcommand arg parsing) lives
//! in `main.rs::install_v2`; this module is the engine.
//!
//! Flow:
//!
//! 1. Resolve registry URL (env override or compiled-in default).
//! 2. Fetch `index.json` + `index.json.sig`; verify signature.
//! 3. Parse the index.
//! 4. Resolve the requested package + version (handling
//!    constraints and transitive deps).
//! 5. For each resolved package: download tarball → verify sha256 →
//!    extract to `~/.loft/registry/<pkg>-<version>/`.
//! 6. Write `loft.lock` reflecting the install graph.

#![cfg(feature = "registry")]

use std::path::{Path, PathBuf};

use crate::lockfile::{self, LockFile, LockedPackage, SCHEMA_VERSION};
use crate::registry_index::{self, RegistryIndex, Version};
use crate::registry_signing::{self, VerifyResult};

/// Knobs the CLI surface passes through.  Mirrors the flags in
/// PKG_REGISTRY.md § CLI surface.
#[allow(clippy::struct_excessive_bools)] // CLI flag bag; bool fields map directly to `--flag` switches
#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    /// Bypass signature verification.  Required when
    /// `TRUSTED_PUBLIC_KEYS` is empty (pre-bootstrap state) AND the
    /// user explicitly opts out; refuses to proceed silently
    /// otherwise.
    pub allow_unsigned: bool,
    /// Force re-fetch of the registry index even if the cache TTL
    /// hasn't expired.  Mirrors `--refresh`.
    pub refresh: bool,
    /// Use cache only; fail if a requested package isn't already
    /// cached or the index is stale.
    pub offline: bool,
    /// Accept prerelease versions when resolving constraints.
    pub allow_prerelease: bool,
    /// Override the lockfile path written by `install_one`.
    /// `None` → default cwd/`loft.lock` (existing behaviour).
    /// `Some(path)` → write/merge into that path instead.
    /// Used by `loft pin <script>` (writes `<script>.loft.lock`
    /// next to the script) and by future project-mode walk-up
    /// resolution (writes to the project root's `loft.lock`).
    pub lock_path: Option<PathBuf>,
    /// Install with an index or advisory feed that was last read from the registry more than
    /// [`REFUSE_AGE_SECS`](crate::registry_cache::REFUSE_AGE_SECS) ago, when the registry
    /// cannot be reached to read it again.  Mirrors `--allow-stale`; `offline` waives it too.
    pub allow_stale: bool,
    /// Install the package(s) but write NO lockfile.  Set when a resolution
    /// originates INSIDE the registry cache — a transitive dep auto-installed
    /// while parsing an already-cached package (`~/.loft/registry/<pkg>/src`).
    /// There is no consumer project to record against, and the only "project
    /// root" the walk-up finds is the cached dependency's own dir, so the
    /// default would write `loft.lock` INTO the immutable cache — harmless on
    /// Unix (the dir is writable) but an ENOENT that aborts the whole resolution
    /// on Windows.  Skipping the write is correct on every platform: the install
    /// still lands, so `use <dep>` resolves.
    pub skip_lockfile: bool,
    /// Versions the resolution keeps besides the ones the governing lock holds, which win: what
    /// a published library tested as its own project resolves its declared ranges to
    /// ([`declared_set`]).  It has no lock, and its tests may `use` a package it does not
    /// declare, which has to fit the ones it does.
    pub beside: std::collections::BTreeMap<String, String>,
}

/// High-level outcome printed back to the user.
#[derive(Debug)]
pub struct InstallReport {
    pub installed: Vec<(String, String)>,
    pub skipped_cached: Vec<(String, String)>,
    /// Per-package native surfacing lines (a refused native library, the declared runtime
    /// libs, the C shim's build), rendered by `format_report` so a user sees at install what
    /// `use <pkg>` will need.
    pub surface: Vec<String>,
}

/// Fetch the release artifacts built by the running loft's release for the packages of `graph`
/// into each package's `native-auto/`, where a run adopts them without invoking `rustc`.
/// Runs for every package of `graph`, including already-installed ones whose existing artifacts
/// may belong to a different loft release.  `Version::artifacts` names this release's row;
/// artifacts built by any other loft release are ignored.
fn fetch_release_artifacts(
    index: &RegistryIndex,
    graph: &[ResolvedPackage],
    opts: &InstallOptions,
) {
    if opts.offline {
        return;
    }
    let triple = crate::cache::host_triple();
    for r in graph {
        let Some(bin) = index.release_artifact(&r.name, &r.version.semver, &triple) else {
            continue;
        };
        let (Some(exe), Some(stem)) = (bin.loft_exe_id, &bin.stem) else {
            continue;
        };
        // A filename, off the network: the stem's own alphabet and nothing else.
        if exe != crate::cache::loft_exe_identity()
            || !stem.starts_with("loft_auto_")
            || !stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            continue;
        }
        let dir = registry_index::extract_dir(&r.name, &r.version.semver).join("native-auto");
        if !crate::file_access::exists(dir.join(crate::platform::cdylib_file_name(stem))) {
            fetch_auto_artifact(&dir, stem, bin);
        }
    }
}

/// Download an auto-compiled library artifact to `dir/<stem>`'s platform name, checked
/// against the signed index's hash.
fn fetch_auto_artifact(
    dir: &std::path::Path,
    stem: &str,
    bin: &registry_index::BinaryEntry,
) -> bool {
    if crate::file_access::create_dir_all(dir).is_err() {
        return false;
    }
    let dest = dir.join(crate::platform::cdylib_file_name(stem));
    registry_index::download_verified(&bin.url, &bin.sha256, &dest).is_ok()
}

/// The graph `loft install <package_name>[@constraint]` installs.  A package named WITHOUT a
/// version installs what the project declares for it: the manifest is authoritative, so
/// `loft install graphics` under `graphics = "=0.9.3"` is 0.9.3.  It resolved the newest
/// instead and wrote that to the lock, beside a declaration it left standing — and the load,
/// which lets a declaration overrule the lock, then used the other version (loft#1751).
/// `loft install x@v` is how a declared pin moves.
///
/// `keep_locked`: the packages `package_name` pulls in keep what the governing lock pins
/// for them ([`resolve_declared`]) — the `use`-driven install, which fetches one package and
/// moves no other.
fn resolve_named(
    index: &RegistryIndex,
    package_name: &str,
    constraint: Option<&str>,
    opts: &InstallOptions,
    keep_locked: bool,
    root_line: Option<&str>,
) -> Result<Vec<ResolvedPackage>, String> {
    let declared = declared_requirements(opts);
    let constraint = constraint.or_else(|| declared.get(package_name).map(String::as_str));
    let mut graph: Vec<ResolvedPackage> = Vec::new();
    resolve_declared(
        index,
        package_name,
        constraint,
        opts,
        &held_versions(opts),
        keep_locked,
        &declared,
        root_line,
        &mut graph,
    )?;
    Ok(graph)
}

/// Install a single named package (with optional version
/// constraint).  Drives steps 1-6 of the flow above.
///
/// `constraint`:
/// - `None` → highest non-yanked non-prerelease version.
/// - `Some("0.1.0")` → exact pin.
/// - `Some("^0.1")` etc. → semver constraint.
///
/// # Errors
///
/// Returns a `String` error on any failure point.  Errors are
/// composed end-user-readable; the caller writes them to stderr.
pub fn install_one(
    package_name: &str,
    constraint: Option<&str>,
    opts: &InstallOptions,
) -> Result<InstallReport, String> {
    install_resolved(package_name, constraint, opts, false, None)
}

/// What installing a package says about its `[c] shim`, built now so a missing C compiler is
/// heard of while installing: that it built, why it did not, or — for a shim that includes a
/// dependency's header (@C165) — that it builds on first use, because which copy of that
/// dependency a program loads is the program's resolution to make.  `None` without a shim.
fn shim_note(dir: &std::path::Path, m: &crate::manifest::Manifest, name: &str) -> Option<String> {
    if m.c_shim.is_empty() {
        return None;
    }
    let deps: Vec<String> = m.dependencies.iter().map(|(d, _)| d.clone()).collect();
    let wanted = crate::c_shim::wanted_deps(&dir.to_string_lossy(), &m.c_shim, &deps);
    if !wanted.is_empty() {
        return Some(format!(
            "  C shim builds on first use: it includes a header of `{}`",
            wanted.join("`, `")
        ));
    }
    Some(
        match crate::c_shim::build(&dir.to_string_lossy(), &m.c_shim) {
            Ok(so) => format!(
                "  C shim built: {}",
                crate::file_access::file_name(&so)
                    .unwrap_or_else(|| so.to_string_lossy().into_owned())
            ),
            Err(why) => format!("  C shim NOT built — {why}; `use {name}` will report it again"),
        },
    )
}

/// @C167 — the advisories, before anything is fetched or written: the feed refreshed when its
/// cache is stale (so the load, which only reads the cache, sees it), and each package of
/// `graph` assessed by the same verdict the load reads.
///
/// Nothing is installed without the advisories.  A feed that cannot be had from a registry
/// that publishes one stops the install: installing as if there were no advisories is exactly
/// what keeping the feed from arriving would buy.  A copy that could not be read again is
/// used, and its age decides ([`registry_cache::age_verdict`](crate::registry_cache::age_verdict)).
/// Only a registry that publishes no feed and is not known to (one's own) installs with none.
///
/// # Errors
/// The refusals, when an advisory forbids a package release of `graph`, no feed could be had,
/// or the feed in use is too old.
fn refuse_by_advisories(graph: &[ResolvedPackage], opts: &InstallOptions) -> Result<(), String> {
    let loaded =
        crate::registry_advisories::load_or_fetch(&crate::registry_advisories::LoadOptions {
            allow_unsigned: opts.allow_unsigned,
            offline: opts.offline,
            refresh: false,
        })
        .map_err(|e| format!("{e}; nothing is installed without the advisories"))?;
    let Some(feed) = loaded else {
        return Ok(());
    };
    let (feed_path, _) = crate::registry_advisories::advisories_paths();
    report_age(
        "advisory feed",
        &feed_path,
        crate::registry_signing::Purpose::Advisories,
        opts,
    )?;
    let mut refused = Vec::new();
    for r in graph {
        let verdict = crate::registry_advisories::assess(&r.name, &r.version.semver, &feed);
        for line in &verdict.lines {
            eprintln!("{line}");
        }
        refused.extend(verdict.refusal);
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused.join("\n"))
    }
}

/// The age of the cached `what` at `path` an install relies on: silent when recent, a line past
/// a week, and past a month a refusal unless `--offline` or `--allow-stale` waives it
/// ([`registry_cache::age_verdict`](crate::registry_cache::age_verdict)).  It is measured from
/// the document's signed `updated` ([`registry_cache::current_age`](crate::registry_cache::current_age)),
/// so a copy read in this run is as old as the registry's signature on it: an old signed copy
/// served again does not pass for current.  A copy no key of ours signed is as old as when it
/// was last read.
fn report_age(
    what: &str,
    path: &Path,
    purpose: crate::registry_signing::Purpose,
    opts: &InstallOptions,
) -> Result<(), String> {
    use crate::registry_cache::{Age, Since, age_verdict, current_age};
    let (age, since) = current_age(path, purpose).unwrap_or((0, Since::Read));
    match age_verdict(what, age, since, opts.offline || opts.allow_stale) {
        Age::Fresh => Ok(()),
        Age::Old(line) => {
            eprintln!("{line}");
            Ok(())
        }
        Age::TooOld(why) => Err(why),
    }
}

/// An installed copy without its archive gets it when the user installs the package.
fn complete_copy(index: &registry_index::RegistryIndex, r: &ResolvedPackage, may_fetch: bool) {
    if may_fetch
        && let Err(why) =
            crate::library_origin::fetch_missing_archive(index, &r.name, &r.version.semver)
    {
        eprintln!("[registry] {why}");
    }
}

/// [`install_one`], saying whether the packages `package_name` pulls in keep their lock pins
/// ([`resolve_named`]'s `keep_locked`).
fn install_resolved(
    package_name: &str,
    constraint: Option<&str>,
    opts: &InstallOptions,
    keep_locked: bool,
    root_line: Option<&str>,
) -> Result<InstallReport, String> {
    let index = load_index(opts)?;
    report_age(
        "registry index",
        &registry_index::index_paths().0,
        crate::registry_signing::Purpose::Index,
        opts,
    )?;
    let graph = resolve_named(
        &index,
        package_name,
        constraint,
        opts,
        keep_locked,
        root_line,
    )?;
    check_against_lockfile(&graph, opts)?;
    refuse_by_advisories(&graph, opts)?;

    let mut report = InstallReport {
        installed: Vec::new(),
        skipped_cached: Vec::new(),
        surface: Vec::new(),
    };

    for r in &graph {
        let dir = registry_index::extract_dir(&r.name, &r.version.semver);
        if crate::file_access::exists(dir.join("loft.toml")) {
            complete_copy(&index, r, !keep_locked && !opts.offline);
            report
                .skipped_cached
                .push((r.name.clone(), r.version.semver.clone()));
            continue;
        }
        let bytes = if opts.offline {
            return Err(format!(
                "package `{}-{}` not cached; offline mode refuses to fetch",
                r.name, r.version.semver
            ));
        } else {
            // Print only when bytes are actually fetched; warm-cache hits stay silent so
            // `use` resolution produces no output when packages are already extracted
            // (GOALS.md: loft is noticed in its absence).
            eprintln!("[registry] downloading {} {}", r.name, r.version.semver);
            registry_index::fetch_bytes(&r.version.url)?
        };
        crate::integrity::verify_sha256(&bytes, &r.version.sha256)?;
        // The extracted dir is the canonical install, and it appears in one step: another
        // process installing the same package may have placed it first, and then the
        // package is cached for this one too (`place_package`).
        if !registry_index::place_package(&bytes, &r.name, &r.version.semver)? {
            report
                .skipped_cached
                .push((r.name.clone(), r.version.semver.clone()));
            continue;
        }
        let manifest = crate::manifest::read_manifest(&dir.join("loft.toml").to_string_lossy());
        // A package with a native library of its own is refused where it is used; say so now,
        // while the user is installing (@PLN225).
        if let Some(e) = manifest.as_ref().and_then(|m| {
            m.errors
                .iter()
                .find(|e| e.message == crate::manifest::RUST_NATIVE_REFUSED)
        }) {
            report.surface.push(format!(
                "{} {}: not usable — {}",
                r.name, r.version.semver, e.message
            ));
        }
        if let Some(m) = manifest {
            if !m.runtime_libs.is_empty() {
                report.surface.push(format!(
                    "  runtime libraries: {}",
                    m.runtime_libs.join(", ")
                ));
            }
            // Build the package's ANSI-C shim at install time.
            //
            // It would build on first use anyway (the parser compiles it when it
            // registers the package's C libraries), so this is not about making
            // it work — it is about WHEN the answer arrives. A package needing a
            // C compiler should say so while the user is installing packages and
            // expecting to hear about dependencies, not later inside the first
            // run of their program. Same reasoning as the refused-library line
            // above.
            //
            // Best-effort, and deliberately so: a failure here is surfaced and
            // the install still succeeds, because the parser will report it
            // again — with the source position of the `use` — if the package is
            // actually used. Refusing the install would make a missing `cc`
            // block packages the user may never call into.
            if let Some(note) = shim_note(&dir, &m, &r.name) {
                report.surface.push(note);
            }
        }
        report
            .installed
            .push((r.name.clone(), r.version.semver.clone()));
    }

    fetch_release_artifacts(&index, &graph, opts);
    // A cache-internal resolution installs but records nothing — there is no
    // consumer project here, only the cached dependency whose source triggered
    // this (see `InstallOptions::skip_lockfile`).
    if opts.skip_lockfile {
        return Ok(report);
    }

    // Write lockfile.  When a lockfile already exists (e.g. from a
    // previous `loft install <other>`), MERGE this install's graph
    // into it: new entries overwrite same-named entries, others
    // survive.  This lets `loft install crypto` followed by
    // `loft install random` produce a combined lockfile listing both
    // packages — matches expectations from cargo / npm.
    //
    // Path: `opts.lock_path` if set (used by `loft pin <script>`
    // for the sidecar `<script>.loft.lock`); otherwise cwd's
    // `loft.lock` (default for `loft install`).
    let lock_path = match &opts.lock_path {
        Some(p) => p.clone(),
        None => std::env::current_dir()
            .map_err(|e| format!("cwd: {e}"))?
            .join("loft.lock"),
    };
    let mut lock = match lockfile::read_lockfile(&lock_path) {
        Ok(Some(existing)) => existing,
        _ => lockfile::LockFile {
            schema_version: 1,
            packages: Vec::new(),
        },
    };
    let new_lock = build_lockfile(&graph);
    for new_pkg in new_lock.packages {
        if let Some(existing) = lock.packages.iter_mut().find(|p| p.name == new_pkg.name) {
            *existing = new_pkg;
        } else {
            lock.packages.push(new_pkg);
        }
    }
    lockfile::write_lockfile(&lock_path, &lock).map_err(|e| format!("write lockfile: {e}"))?;

    Ok(report)
}

#[derive(Debug, Clone)]
struct ResolvedPackage {
    name: String,
    version: Version,
}

/// The version this resolution keeps for `dep`, where it keeps one: the one already in
/// `graph`, else the drop-in its held version reaches.  `None` for a dependency neither
/// chosen nor held, which a fresh resolution takes at its newest and so constrains nothing
/// (loft#2836).
fn kept_version(
    index: &RegistryIndex,
    graph: &[ResolvedPackage],
    held: &std::collections::BTreeMap<String, String>,
    dep: &str,
    allow_prerelease: bool,
) -> Option<String> {
    if let Some(r) = graph.iter().find(|r| r.name == dep) {
        return Some(r.version.semver.clone());
    }
    let pkg = index.packages.get(dep)?;
    registry_index::find_compatible_version(pkg, "*", allow_prerelease, Some(held.get(dep)?))
        .best
        .map(|v| v.semver.clone())
}

/// The parsed index plus the one signal a read-only discovery command needs:
/// whether a network fetch was attempted and FAILED, so the index was served
/// from a possibly-stale cache as a fallback.  Distinct from a fresh cache hit
/// or explicit `--offline` (neither means "unreachable").
pub struct LoadedIndex {
    pub index: RegistryIndex,
    pub stale_fallback: bool,
}

/// Fetch, verify, and parse the registry index — the single loader every
/// registry-reading command shares (`install`, `search`, `info`, `update`,
/// `pin`).  Honours `LOFT_REGISTRY_URL`; serves the cached
/// `~/.loft/registry/index.json` when it is fresh (1-hour TTL) or when
/// `opts.offline`, otherwise re-fetches and re-caches.  Signature outcomes are
/// surfaced per `opts.allow_unsigned` (see `verify_or_explain`).
///
/// A failed network fetch is a hard error here (the install path wants fresh
/// data); read-only commands that prefer a stale cache over failing use
/// [`load_index_reporting`].
///
/// # Errors
/// Returns `Err` when the index cannot be fetched or read, fails signature
/// verification (subject to `opts.allow_unsigned`), or is not valid JSON.
pub fn load_index(opts: &InstallOptions) -> Result<RegistryIndex, String> {
    load_index_inner(opts, false).map(|l| l.index)
}

/// Like [`load_index`], but reports cache-vs-fresh AND, when the network fetch
/// fails, falls back to a usable cached index instead of erroring (with
/// `stale_fallback = true`).  Used by `loft search` / `loft info` so discovery
/// still works when the registry is unreachable.
///
/// # Errors
/// Returns `Err` when a network fetch fails and there is no cached index to
/// fall back to, or the index fails signature verification or parsing.
pub fn load_index_reporting(opts: &InstallOptions) -> Result<LoadedIndex, String> {
    load_index_inner(opts, true)
}

/// The cached index a process has already verified and parsed, and the identity of the
/// two files it came from (loft#1684).  A program's every `use` of a registry package
/// asks for the index twice (`auto_install_if_in_catalog`, then `install_one`), so a
/// program importing graphics — which brings mesh3d and glb — verified the 1.8 MB index's
/// signature and parsed it six times per RUN, cache hit or not: about half a second of
/// every launch.  The bytes answer the same on every call while neither file changes, so
/// the first verified parse serves the rest.
///
/// The key is what the answer depends on: both paths, each file's length and nanosecond
/// mtime (a refresh — this process's own fetch or another's — rewrites them, so it misses),
/// and `allow_unsigned`, so an index accepted without a signature never serves a caller
/// that requires one.  Only the CACHED-read branches consult it; a fetch goes to the
/// network exactly as before.
#[derive(Clone, PartialEq, Eq)]
struct IndexMemoKey {
    idx: PathBuf,
    sig: PathBuf,
    idx_stamp: (u64, u128),
    /// `.sig`, which is absent for an unsigned mirror / fixture index (`--allow-unsigned`).
    sig_stamp: Option<(u64, u128)>,
    /// The purpose-prefixed `.sig2`, which may be absent.
    sig2_stamp: Option<(u64, u128)>,
    allow_unsigned: bool,
}

static INDEX_MEMO: std::sync::Mutex<Option<(IndexMemoKey, std::sync::Arc<RegistryIndex>)>> =
    std::sync::Mutex::new(None);

fn index_memo_matches(have: &IndexMemoKey, want: &IndexMemoKey) -> bool {
    have.idx == want.idx
        && have.sig == want.sig
        && have.idx_stamp == want.idx_stamp
        && have.sig_stamp == want.sig_stamp
        && have.sig2_stamp == want.sig2_stamp
        && (!have.allow_unsigned || want.allow_unsigned)
}

fn file_stamp(p: &Path) -> Option<(u64, u128)> {
    let meta = crate::file_access::metadata(p).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((meta.len(), mtime))
}

fn index_memo_key(idx: &Path, sig: &Path, opts: &InstallOptions) -> Option<IndexMemoKey> {
    Some(IndexMemoKey {
        idx: idx.to_path_buf(),
        sig: sig.to_path_buf(),
        idx_stamp: file_stamp(idx)?,
        sig_stamp: file_stamp(sig),
        sig2_stamp: file_stamp(&registry_index::sig2_path(sig)),
        allow_unsigned: opts.allow_unsigned,
    })
}

fn load_index_arc(opts: &InstallOptions) -> Result<std::sync::Arc<RegistryIndex>, String> {
    let url = registry_index::registry_url();
    if let Some(why) = registry_index::flat_list_refusal(&url) {
        return Err(why);
    }
    let (idx_path, sig_path, _) = registry_index::index_paths();
    let fetch = !opts.offline && (opts.refresh || index_stale(&idx_path));
    if !fetch
        && let Some(key) = index_memo_key(&idx_path, &sig_path, opts)
        && let Ok(memo) = INDEX_MEMO.lock()
        && let Some((k, index)) = memo.as_ref()
        && index_memo_matches(k, &key)
    {
        return Ok(index.clone());
    }
    let loaded = load_index_inner(opts, false)?;
    if let Ok(memo) = INDEX_MEMO.lock()
        && let Some((_, index)) = memo.as_ref()
    {
        return Ok(index.clone());
    }
    Ok(std::sync::Arc::new(loaded.index))
}

fn check_index_not_rolled_back(
    pre_key: Option<&IndexMemoKey>,
    idx_path: &Path,
    sig_path: &Path,
    opts: &InstallOptions,
    fetched_content: &[u8],
) -> Result<(), String> {
    let memo_updated = pre_key.and_then(|key| {
        INDEX_MEMO.lock().ok().and_then(|memo| {
            memo.as_ref()
                .filter(|(k, _)| index_memo_matches(k, key))
                .map(|(_, idx)| idx.updated.clone())
        })
    });
    if let Some(old_updated) = memo_updated {
        if let Some(why) =
            registry_index::rollback_refusal_stamp("index", fetched_content, &old_updated)
        {
            return Err(why);
        }
    } else if let Ok(cached) = read_cached_index_verified(idx_path, sig_path, opts)
        && let Some(why) = registry_index::rollback_refusal("index", fetched_content, &cached)
    {
        return Err(why);
    }
    Ok(())
}

fn load_index_inner(
    opts: &InstallOptions,
    fallback_on_fetch_failure: bool,
) -> Result<LoadedIndex, String> {
    let url = registry_index::registry_url();
    if let Some(why) = registry_index::flat_list_refusal(&url) {
        return Err(why);
    }
    let (idx_path, sig_path, _) = registry_index::index_paths();
    // A machine with no copy, or a stale one, first takes the one its loft bundle carries,
    // which only ever moves the cache forward (`registry_cache::seed_into`).
    if index_stale(&idx_path) {
        crate::registry_cache::seed_into("index.json", &idx_path, &sig_path, &mut |c, s| {
            verify_or_explain(c, s, opts).is_ok()
        });
    }
    let fetch = !opts.offline && (opts.refresh || index_stale(&idx_path));
    // Taken BEFORE the read: if a file changes between the stat and the read, the entry is
    // stored under the pre-read stamps so the next call misses rather than serving stale data.
    let pre_key = index_memo_key(&idx_path, &sig_path, opts);
    if !fetch
        && let Some(key) = &pre_key
        && let Ok(memo) = INDEX_MEMO.lock()
        && let Some((k, index)) = memo.as_ref()
        && index_memo_matches(k, key)
    {
        return Ok(LoadedIndex {
            index: (**index).clone(),
            stale_fallback: false,
        });
    }
    let (content_bytes, stale_fallback): (Vec<u8>, bool) = if opts.offline {
        // Verify the cached index signature here too, including under `LOFT_OFFLINE=1`:
        // cached files on disk cannot be trusted without signature verification.
        let content = read_cached_index_verified(&idx_path, &sig_path, opts).map_err(|e| {
            e.message(&format!(
                "offline mode: no cached index ({})",
                idx_path.display()
            ))
        })?;
        (content, false)
    } else if fetch {
        match registry_index::fetch_index(&url) {
            Ok(fetched) => {
                // Verify BEFORE caching.  Writing first and checking after left a
                // rejected index in the cache, where it outlived the run that fetched
                // it: the next command read those bytes against the previous, still
                // valid `.sig`, failed the same way, and kept failing — a fetch that
                // was correctly refused turned into a persistent outage that no
                // retry could clear.  Found by pointing `LOFT_REGISTRY_URL` at a
                // local mirror: one rejected fetch, and every registry-touching test
                // failed until the cache was deleted by hand.
                //
                // A signature that is ABSENT falls back to the cached one — that is
                // the offline / bundle-import path (`fetch_index` leaves it empty
                // when there is no `.sig` beside the index) — but the verdict is
                // still reached before anything is written.
                let sig_bytes = if fetched.signature.is_empty() {
                    crate::file_access::read(&sig_path).unwrap_or_default()
                } else {
                    fetched.signature.clone()
                };
                verify_or_explain(&fetched.content, &sig_bytes, opts)
                    .map_err(|verdict| fetched_pair_verdict(verdict, &fetched, &sig_bytes, &url))?;
                // Signed is not fresh: an index older than the verified one cached is refused.
                // Reuse the already-verified stamp in `INDEX_MEMO` when it matches the files on
                // disk so a refresh after a cache lookup does not read `index.json` twice (loft#3321).
                check_index_not_rolled_back(
                    pre_key.as_ref(),
                    &idx_path,
                    &sig_path,
                    opts,
                    &fetched.content,
                )?;
                // Verified: now it is safe to keep.  Both files land atomically,
                // because a plain write truncates first and another process
                // reading this cache mid-refresh would get a half index or the
                // new index beside the old signature (loft#1045).
                registry_index::write_signed_pair(
                    &idx_path,
                    &sig_path,
                    &fetched.content,
                    &fetched.signature,
                )
                .map_err(|e| format!("cache index: {e}"))?;
                crate::registry_cache::stamp(&idx_path, crate::registry_cache::now_secs());
                (fetched.content, false)
            }
            Err(fetch_err) => {
                // The fetch failed.  Discovery commands fall back to a cached
                // index if one exists; the install path surfaces the error.
                match fallback_on_fetch_failure
                    .then(|| read_cached_index_verified(&idx_path, &sig_path, opts))
                {
                    Some(Ok(content)) => (content, true),
                    // A cache that cannot be READ leaves the fetch failure as the
                    // truer story; one that fails to VERIFY is its own finding and
                    // must not be reported as a network problem.
                    Some(Err(CachedPairError::Verify(msg))) => return Err(msg),
                    Some(Err(CachedPairError::Io(_))) | None => return Err(fetch_err),
                }
            }
        }
    } else {
        let content = read_cached_index_verified(&idx_path, &sig_path, opts)
            .map_err(|e| e.message("read cached index"))?;
        (content, false)
    };
    let text = std::str::from_utf8(&content_bytes)
        .map_err(|e| format!("index is not valid UTF-8: {e}"))?;
    let index = registry_index::parse_index(text)?;
    // The compiler asks for the trigger map mid-parse and must not pay an index
    // parse for it; a command that already holds the parsed index is the cheapest
    // place to keep its sidecar current.
    registry_index::refresh_trigger_sidecar(&index, content_bytes.len() as u64);
    let store_key = if fetch {
        index_memo_key(&idx_path, &sig_path, opts)
    } else {
        pre_key
    };
    let arc = std::sync::Arc::new(index.clone());
    registry_index::seed_cached_index(&idx_path, arc.clone());
    if let Some(key) = store_key
        && let Ok(mut memo) = INDEX_MEMO.lock()
    {
        *memo = Some((key, arc));
    }
    Ok(LoadedIndex {
        index,
        stale_fallback,
    })
}

/// The verdict on a pair that was just FETCHED, said with what is known about where the
/// two files came from — which decides what the reader should do next.
///
/// Read from one commit, a pair that does not verify is wrongly signed at that commit,
/// and the commit is the thing to report.  Read as two downloads through a branch
/// address, it may only be a new index beside the previous signature: the host caches
/// each file apart, so for a few minutes after a registry update the two can be from
/// different moments (loft#1991), and the cure is to run the command again.  Every other
/// verdict, and a signature that came from the cache, keeps its own words.
fn fetched_pair_verdict(
    verdict: String,
    fetched: &registry_index::FetchedIndex,
    sig: &[u8],
    url: &str,
) -> String {
    if !matches!(
        registry_signing::verify_document(registry_signing::Purpose::Index, &fetched.content, sig),
        VerifyResult::Invalid
    ) {
        return verdict;
    }
    if fetched.signature.is_empty() {
        return verdict;
    }
    match &fetched.commit {
        Some(commit) => format!(
            "{verdict}; the index and its signature were both read from registry commit {commit}"
        ),
        None => format!(
            "registry index signature INVALID — the index and the signature read from {url} \
             do not belong together.  They are two separate downloads, and for a few minutes \
             after the registry is updated one can be newer than the other: run the command \
             again shortly.  If it keeps failing, the registry is wrongly signed; this is a \
             hard failure even with --allow-unsigned"
        ),
    }
}

/// The verdict on an index and its signature, as every command that reads an index gives it:
/// `Ok` for a valid signature, and for a missing one only with `allow_unsigned`.
///
/// # Errors
/// What is wrong with the pair, in words the user can act on.
pub fn verify_or_explain(content: &[u8], sig: &[u8], opts: &InstallOptions) -> Result<(), String> {
    let result = registry_signing::verify_document(registry_signing::Purpose::Index, content, sig);
    match result {
        VerifyResult::Valid => Ok(()),
        VerifyResult::NoTrustRoot => {
            if opts.allow_unsigned {
                Ok(())
            } else {
                Err(
                    "registry index unsigned and this loft binary has no embedded trust root; \
                     pass --allow-unsigned to proceed at your own risk, or install a loft \
                     release with the registry trust root embedded"
                        .to_string(),
                )
            }
        }
        VerifyResult::Invalid => Err("registry index signature INVALID — refusing to install; \
             this is a hard failure even with --allow-unsigned (the signature \
             exists but doesn't verify against any known key)"
            .to_string()),
        // `--allow-unsigned` is for an index that carries NO signature (a mirror, a
        // fixture).  One that carries bytes which are not a signature is not unsigned: it
        // is what a tampered index looks like when its author cannot sign, and waiving it
        // would let any wrong-length `.sig` through the whole check.
        VerifyResult::MalformedSignature if !sig.is_empty() => Err(
            "registry index signature is malformed — refusing to install; \
                 this is a hard failure even with --allow-unsigned (a signature \
                 exists and is not one)"
                .to_string(),
        ),
        VerifyResult::MalformedSignature => {
            if opts.allow_unsigned {
                Ok(())
            } else {
                Err("registry index is unsigned; \
                     pass --allow-unsigned to proceed at your own risk"
                    .to_string())
            }
        }
    }
}

/// Why reading the cached index+signature pair did not produce a usable index:
/// the files could not be READ, or they read fine and the signature did not
/// verify.  The two want different words from the caller — a missing cache is
/// "offline mode: no cached index" on one path and the network's own error on
/// another, while a verification verdict is already a finished sentence.
enum CachedPairError {
    Io(std::io::Error),
    Verify(String),
}

impl CachedPairError {
    /// The message for this failure, with `io_prefix` naming what the caller was
    /// trying to read when the failure was an I/O one.
    fn message(self, io_prefix: &str) -> String {
        match self {
            Self::Io(e) => format!("{io_prefix}: {e}"),
            Self::Verify(msg) => msg,
        }
    }
}

/// The registry index already on this machine, verified against its signature — never
/// fetched.  The REPL's `:libs` and `:api` read it (@PLN183): a documentation lookup answers
/// offline, and an index that does not verify is not shown, as `loft install` would not use it.
///
/// # Errors
/// A sentence for the reader: no index has been fetched yet, or the one here does not verify.
pub fn cached_index() -> Result<registry_index::RegistryIndex, String> {
    let (idx_path, sig_path, _) = registry_index::index_paths();
    if !crate::file_access::is_file(crate::file_access::PathText::from_os(&idx_path)) {
        return Err(
            "no registry index on this machine yet — `loft search <word>` or \
                    `loft install <library>` fetches it"
                .to_string(),
        );
    }
    let content = read_cached_index_verified(&idx_path, &sig_path, &InstallOptions::default())
        .map_err(|e| match e {
            CachedPairError::Io(e) => format!("the registry index could not be read: {e}"),
            CachedPairError::Verify(msg) => msg,
        })?;
    registry_index::parse_index(&String::from_utf8_lossy(&content))
}

/// Read the cached index against the cached signature, treating a refresh landing
/// underneath as what it is rather than as a bad signature.
///
/// The pair is written as two files and cannot be swapped in one step, so a reader
/// crossing a refresh can pick up the new index beside the old `.sig`.  That
/// combination fails verification, and the message it produces — *the signature
/// exists but doesn't verify against any known key* — is the one a TAMPERED index
/// produces, deliberately un-bypassable even with `--allow-unsigned`.  A consumer
/// hit exactly this: a suite failed hard, the identical command passed minutes
/// later, and the diagnosis pointed at trust roots rather than at the toolchain
/// install three minutes earlier (loft#1045).
///
/// So a rejection is re-read before it is believed.  The signature is an exact
/// oracle for the question being asked: one that verifies over the content it was
/// read with proves both came from the same generation, so a pair accepted here is
/// matched rather than merely plausible.  A signature that genuinely does not
/// verify never comes to agree, and is reported with its own words unchanged —
/// the settle costs it a bounded wait, on a path that ends in an aborted command.
fn read_cached_index_verified(
    idx_path: &Path,
    sig_path: &Path,
    opts: &InstallOptions,
) -> Result<Vec<u8>, CachedPairError> {
    let settled = registry_index::read_signed_pair_settling(idx_path, sig_path, &mut |c, s| {
        verify_or_explain(c, s, opts).is_ok()
    })
    .map_err(CachedPairError::Io)?;
    if !settled.accepted {
        // Not accepted means the last attempt returned Err; re-run it for the text.
        if let Err(msg) = verify_or_explain(&settled.content, &settled.signature, opts) {
            return Err(CachedPairError::Verify(msg));
        }
    }
    Ok(settled.content)
}

/// Whether the cached index is past its 1-hour TTL (PKG_REGISTRY.md), counted from when that
/// copy was last known current, never from when the file was written
/// ([`registry_cache`](crate::registry_cache)); an absent one is.
fn index_stale(idx_path: &Path) -> bool {
    crate::registry_cache::older_than(idx_path, 60 * 60)
}

/// The lockfile whose entries this resolution is bound by — @PLN143.
///
/// `lock_path` names the lock that GOVERNS, and `skip_lockfile` says whether this
/// resolution may write it; the two are separate questions, and reading them as one is
/// what let a pinned script's sidecar decide which file loaded while deciding nothing
/// about which version got installed.
///
/// - **Named** → that file, whether or not it may be written. A pinned script's sidecar
///   governs and must not be amended by a run.
/// - **Unnamed, may write** → the cwd's `loft.lock`, which is where `loft install`
///   writes by default and therefore what it is already bound by.
/// - **Unnamed, may not write** → nothing. There is no declaration in force: a bare
///   script, or a dep resolved inside the registry cache with no consumer project.
fn governing_lock_path(opts: &InstallOptions) -> Option<PathBuf> {
    match (&opts.lock_path, opts.skip_lockfile) {
        (Some(p), _) => Some(p.clone()),
        (None, false) => std::env::current_dir().ok().map(|c| c.join("loft.lock")),
        (None, true) => None,
    }
}

/// The options a `use`-driven auto-install runs with, for a program in `scope`.
///
/// One function so the whole posture of that path is stated in one place and testable
/// without a registry:
///
/// - **The index signature is not waived.** `loft install` keeps its own CLI
///   default, and the asymmetry is the point: waiving is defensible for a verb a person
///   typed, not for the path a bare `use` takes on its own.
/// - **The governing lock is READ, and written only where a declaration may be
///   recorded.** Keeping lock read and lock write distinct ensures a pinned script's
///   sidecar governs both which file loads and which version is installed without writing
///   when no declaration may be recorded.
/// - **A resolution inside the registry cache is bound by neither**: the only
///   declaration above it is the cached dependency's own, and the consumer's constraint
///   reaches it through the root manifest instead.
/// - No `refresh` (the index TTL decides that) and no prereleases — a `use` takes
///   releases.
#[must_use]
pub fn options_for_use(
    scope: &crate::resolution_scope::ResolutionScope,
    in_registry_cache: bool,
    offline: bool,
) -> InstallOptions {
    let write_target = scope.lock_write_target(in_registry_cache);
    InstallOptions {
        allow_unsigned: false,
        refresh: false,
        skip_lockfile: write_target.is_none(),
        lock_path: if in_registry_cache {
            None
        } else {
            scope.governing_lock()
        },
        // `LOFT_OFFLINE=1` makes resolution HERMETIC: a missing package fails fast and
        // deterministically instead of fetching — what a test-spawned fixture (or an
        // air-gapped box) wants.  Mirrors the CLI paths that already honour it.
        offline,
        allow_prerelease: false,
        allow_stale: false,
        beside: std::collections::BTreeMap::new(),
    }
}

/// The constraint a resolution runs under, given what the governing lock pins and what
/// the manifest declares — @PLN143.
///
/// A lock entry is an EXACT version, so it outranks a range: that is what a lockfile IS,
/// the resolved form of the declaration above it. The one case where it does not is a
/// pin the manifest has since excluded — someone edited `^0.1` to `^0.2` and has not
/// re-installed — and answering the stale pin there would honour a declaration that has
/// been overruled by the one it derives from.
///
/// `None` means unconstrained: nothing is declared, so the newest release, which is what
/// a bare script means by `use`.
#[must_use]
pub fn constraint_for(pinned: Option<&str>, declared: Option<&str>) -> Option<String> {
    match (pinned, declared) {
        (Some(v), Some(c)) if !registry_index::satisfies(v, c) => Some(c.to_string()),
        (Some(v), _) => Some(v.to_string()),
        (None, c) => c.map(ToString::to_string),
    }
}

/// The constraint a source-level `use` resolves under: [`constraint_for`]'s governing
/// constraint AND the range the package whose file says `use` names for the dependency.
///
/// PACKAGES.md: the declarations asked are "the project's `[dependencies]` and those of the
/// package whose file says `use glb`".  Without the second, a `use` inside a dependency was
/// bound by the root alone — and a root that declares the package as a PATH declares no
/// range, so the dependency's own `>=0.9.6` was answered with whatever the catalogue
/// offered, silently (loft#1849).  Both halves are joined into one comma-list, which
/// [`registry_index::satisfies`] reads as every part at once; an exact lock pin that
/// already satisfies the declaring range stands alone, being the resolved form of both.
#[must_use]
pub fn use_constraint(
    pinned: Option<&str>,
    root: Option<&str>,
    declaring: Option<&str>,
) -> Option<String> {
    let base = constraint_for(pinned, root);
    match (base, declaring) {
        (Some(b), Some(d))
            if b != d && !(pinned == Some(b.as_str()) && registry_index::satisfies(&b, d)) =>
        {
            Some(format!("{b}, {d}"))
        }
        (Some(b), _) => Some(b),
        (None, d) => d.map(ToString::to_string),
    }
}

/// What this project already holds, read from the lock that governs it — the input step 6
/// needs to tell a first install from an upgrade.
///
/// Only [`InstallOptions::beside`] where no declaration is in force (see
/// [`governing_lock_path`]), or where the lockfile cannot be read.  Empty means unconstrained.
fn held_versions(opts: &InstallOptions) -> std::collections::BTreeMap<String, String> {
    let mut held = opts.beside.clone();
    if let Some(lock_path) = governing_lock_path(opts)
        && let Ok(Some(l)) = lockfile::read_lockfile(&lock_path)
    {
        held.extend(l.packages.into_iter().map(|p| (p.name, p.version)));
    }
    held
}

/// What the project's `loft.toml` declares for each registry dependency — the manifest
/// beside the governing lock, read the way [`held_versions`] reads the lock.
///
/// Path dependencies carry no requirement and are left out.  Empty where no declaration is
/// in force.
fn declared_requirements(opts: &InstallOptions) -> std::collections::BTreeMap<String, String> {
    let Some(manifest) = governing_lock_path(opts)
        .and_then(|lock| lock.parent().map(|dir| dir.join("loft.toml")))
        .and_then(|path| crate::manifest::read_manifest(&path.to_string_lossy()))
    else {
        return std::collections::BTreeMap::new();
    };
    manifest
        .dependencies
        .iter()
        .filter(|(_, value)| crate::manifest::extract_path_dep(value).is_none())
        .filter_map(|(name, value)| {
            crate::manifest::extract_version_req(value).map(|req| (name.clone(), req.to_string()))
        })
        .collect()
}

/// Refuse to install when the index now serves DIFFERENT bytes for a version this
/// project already locked.
///
/// A lockfile records `name`, `version` and `sha256`.  The version pin was always
/// honoured; the sha256 was written and never read again, which made it a record of
/// something nobody checked — so a version could be re-published under the same number
/// and every locked consumer would silently take the new bytes.  A lockfile that pins a
/// version but not its contents is not a lock.
///
/// Checked before downloading rather than at the hash-verify site: the two hashes are
/// both already in hand, so there is no reason to fetch a tarball first, and refusing
/// early keeps the failure about the disagreement instead of about a download.
///
/// Only the SAME version is compared.  A different version is an upgrade — the point of
/// resolution — and its hash is expected to differ.
fn check_against_lockfile(graph: &[ResolvedPackage], opts: &InstallOptions) -> Result<(), String> {
    let locked = locked_hashes(opts);
    for r in graph {
        let Some((ver, sha)) = locked.get(&r.name) else {
            continue;
        };
        if ver != &r.version.semver || sha.is_empty() {
            continue;
        }
        if !sha.eq_ignore_ascii_case(&r.version.sha256) {
            return Err(format!(
                "`{}` {} does not match your lockfile: it records sha256 {}, the registry \
                 now serves {}.  The same version must always be the same bytes, so this \
                 is a re-publish or a tampered index — not an upgrade.  Delete the \
                 lockfile entry to accept the new bytes deliberately.",
                r.name, r.version.semver, sha, r.version.sha256
            ));
        }
    }
    Ok(())
}

/// Every `name -> (version, sha256)` a lockfile pins, for [`check_against_lockfile`].
fn locked_hashes(opts: &InstallOptions) -> std::collections::BTreeMap<String, (String, String)> {
    use std::collections::BTreeMap;
    // @PLN143 — the same lock `held_versions` reads, from the same rule: a lockfile
    // records the bytes it pinned, so whatever governs the versions governs the hashes.
    // A pinned script's sidecar therefore gets the re-publish check too, and a resolution
    // with no declaration in force is checked against nothing rather than against a stray
    // `loft.lock` in whatever directory the run happened to start in.
    let Some(lock_path) = governing_lock_path(opts) else {
        return BTreeMap::new();
    };
    match lockfile::read_lockfile(&lock_path) {
        Ok(Some(l)) => l
            .packages
            .into_iter()
            .map(|p| (p.name, (p.version, p.sha256)))
            .collect(),
        _ => BTreeMap::new(),
    }
}

/// Recursive resolver: pull `name` (and its transitive deps) into
/// `graph`.  Diamond resolution: when a package appears twice via
/// different dep paths, pick the **highest** version satisfying both
/// constraints; conflict otherwise.
#[cfg(test)]
fn resolve_recursive(
    index: &RegistryIndex,
    name: &str,
    constraint: Option<&str>,
    opts: &InstallOptions,
    held: &std::collections::BTreeMap<String, String>,
    graph: &mut Vec<ResolvedPackage>,
) -> Result<(), String> {
    let declared = std::collections::BTreeMap::new();
    resolve_declared(
        index, name, constraint, opts, held, false, &declared, None, graph,
    )
}

/// [`resolve_recursive`] under the project's own declarations: what `loft.toml` declares
/// for a package binds it wherever in the tree it is pulled (PACKAGES.md: *the root
/// project's declared constraints pin the whole tree*), on top of what the package pulling
/// it requires.
///
/// The source-level load already honoured the root's pin for a transitive package, and the
/// install did not: `zp = "=0.1.0"` beside a `zq` that requires `zp ^0.1` loaded 0.1.0 but
/// locked whichever `zp` the LAST resolution picked — 0.1.2 when `zq` came later in the
/// manifest — and a root pin no dependency could accept installed without a word and failed
/// at the first run.  The package NAMED at the top is not bound this way, because
/// `loft install zp@0.2.0` is how a declaration is changed.
#[allow(
    clippy::too_many_arguments,
    reason = "the recursion carries the project's lock and declarations unchanged to every level"
)]
#[allow(
    clippy::too_many_lines,
    reason = "one resolution step: pick the version, explain a refusal, recurse into its deps"
)]
fn resolve_declared(
    index: &RegistryIndex,
    name: &str,
    constraint: Option<&str>,
    opts: &InstallOptions,
    held: &std::collections::BTreeMap<String, String>,
    keep_locked: bool,
    declared: &std::collections::BTreeMap<String, String>,
    root_line: Option<&str>,
    graph: &mut Vec<ResolvedPackage>,
) -> Result<(), String> {
    if graph.iter().any(|r| r.name == name) {
        // Already resolved — TODO when conflict detection grows, re-
        // check that the existing pin satisfies the new constraint.
        return Ok(());
    }
    // @PLN78 — the toolchain is in the registry so it can be found and updated, not so
    // it can be installed as a dependency.  Both differ from a library in the same way:
    // `install` unpacks a source tree into the package cache for `use` to resolve
    // against, while the toolchain is the program doing the resolving, and replacing it
    // is `self-update`'s job (atomic rename, a running binary, `verify-self` afterwards).
    //
    // The guard sits here rather than in `install_one` because this is the one point
    // every route passes: the direct ask, a `deps` entry, and the parser's auto-install
    // fallback for `use loft;`.  Without it each arrives at the same confusing end —
    // downloading a source zip and failing to untar it as a library.
    if name == crate::self_update::TOOLCHAIN_PKG {
        return Err(if graph.is_empty() {
            "`loft` is the toolchain, not a library.  To update it: loft self-update".to_string()
        } else {
            format!(
                "`{}` depends on `loft`, which is the toolchain rather than a library.  \
                 A package states the loft it needs with `loft = \"...\"` under `[package]`.",
                graph.last().map_or("a package", |r| r.name.as_str())
            )
        });
    }
    let pkg = index
        .packages
        .get(name)
        .ok_or_else(|| format!("package `{name}` not found in registry"))?;
    let kept_pin = (keep_locked && !graph.is_empty())
        .then(|| kept_lock_pin(pkg, held.get(name), constraint))
        .flatten();
    let constraint_str = kept_pin.as_deref().or(constraint).unwrap_or("*");
    // Step 6: if this project already holds a version, re-resolving is an
    // UPGRADE, and an upgrade must not hand it a release that declared it
    // breaks them.  Nothing held → nothing to be a drop-in for, so the fresh
    // install resolves exactly as before.
    // @C166 — a range a PUBLISHED library declares (a dependency of a package from the
    // registry, or the project's own ranges when the project is a published release, as a
    // library's own test run is) stays in the API line of its floor: `graphics >=0.9.0`
    // takes the newest graphics that is still a drop-in for 0.9, never one that declared a
    // break past it.  The project's own declarations, and one it makes for a transitive
    // package, are the author's choice and resolve to the newest as before.
    // The package named at the top carries the line its caller found (`root_line`: the
    // parser, for a `use` inside a published library that the project neither pins nor
    // declares); a dependency of a registry package carries its own range's floor.
    let line = if held.contains_key(name) {
        None
    } else if graph.is_empty() {
        root_line.map(str::to_string)
    } else if declared.contains_key(name) {
        None
    } else {
        registry_index::api_line_floor(constraint_str)
    };
    // A `use` of a package the project does not hold: it joins the versions the project keeps,
    // or a second copy of one is installed beside the copy the program loads (loft#3022).
    // `loft install` of a package is a choice, and moves what it needs.
    let joining = keep_locked && graph.is_empty() && !held.contains_key(name);
    // What such a package has to fit: the pins the lock holds, as they stand.  A pin the
    // project's own declaration excludes is stale (`kept_lock_pin`), and binds nothing.
    let joins = |dep: &str| {
        let pin = held.get(dep)?;
        declared
            .get(dep)
            .is_none_or(|range| registry_index::satisfies(pin, range))
            .then(|| pin.clone())
    };
    let resolved = match &line {
        Some(l) => registry_index::find_in_api_line(
            pkg,
            constraint_str,
            opts.allow_prerelease,
            Some(l),
            &|dep| kept_version(index, graph, held, dep, opts.allow_prerelease),
        ),
        None if joining => {
            registry_index::find_beside_kept(pkg, constraint_str, opts.allow_prerelease, &joins)
        }
        None => registry_index::find_compatible_version_kept(
            pkg,
            constraint_str,
            opts.allow_prerelease,
            held.get(name).map(String::as_str),
            &|dep| kept_version(index, graph, held, dep, opts.allow_prerelease),
        ),
    };
    for held_back in &resolved.withheld {
        eprintln!(
            "note: `{name}` {} is available but declares a break past the {} you hold \
             (api_compatible_with = {}); staying compatible.  Ask for it by version to take it.",
            held_back.semver,
            held.get(name).map_or("?", String::as_str),
            held_back.api_compatible_with.as_deref().unwrap_or("?"),
        );
    }
    for (held_back, dep, range) in &resolved.dragging {
        if resolved.best.is_some_and(|b| b.semver == held_back.semver) {
            eprintln!(
                "note: every release of `{name}` in range needs a `{dep}` other than the {} this \
                 project's lock holds; taking {}, which needs `{dep} {range}`.  If the program \
                 does not build with both, `loft install {name}` moves `{dep}` in the lock.",
                held.get(dep).map_or("?", String::as_str),
                held_back.semver,
            );
            continue;
        }
        eprintln!(
            "note: `{name}` {} is available but needs `{dep} {range}`, past the `{dep}` this \
             project keeps; staying compatible.  Ask for both by version to take them.",
            held_back.semver,
        );
    }
    let version = resolved
        .best
        .ok_or_else(|| {
            // The refusal offers the newest release only: an older one is HELD — an exact pin
            // or a lock still resolves it — but not offered (the soft freeze's registry rule,
            // scripts/registry_matrix_versions.py § contract).  A yanked version stays in
            // `versions` too (PKG_REGISTRY.md § Yanking), and when the yank IS the cause the
            // refusal says so outright, because that reader's next move is to raise their
            // floor rather than to re-read the constraint.
            let yanked: std::collections::HashSet<&str> =
                pkg.yanked.iter().map(String::as_str).collect();
            let newest = registry_index::find_best_version(pkg, "*", false);
            let held = pkg
                .versions
                .keys()
                .filter(|v| newest.is_none_or(|n| n.semver != **v))
                .count();
            let listed = match newest {
                Some(n) if held > 0 => format!(
                    "the newest is {}; older releases are held — ask for one by exact version",
                    n.semver
                ),
                Some(n) => format!("the newest is {}", n.semver),
                None => "no stable release".to_string(),
            };
            let blocked: Vec<&str> = pkg
                .versions
                .keys()
                .filter(|v| yanked.contains(v.as_str()))
                .filter(|v| registry_index::satisfies(v, constraint_str))
                .map(String::as_str)
                .collect();
            let deprecated: Vec<&registry_index::Version> = pkg
                .versions
                .values()
                .filter(|v| v.deprecated.is_some())
                .filter(|v| registry_index::satisfies(&v.semver, constraint_str))
                .collect();
            // A release in range that is neither: only its `loft` floor kept it out, so the cure
            // is a newer loft, whatever else in the range is held.
            let too_new =
                registry_index::find_newest_release(pkg, constraint_str, opts.allow_prerelease)
                    .filter(|v| !registry_index::floor_admits(v));
            let because = if let Some(ver) = too_new {
                format!(
                    " — {} needs loft {}; this is loft {}; update loft, or widen the constraint",
                    ver.semver,
                    ver.loft,
                    crate::manifest::LOFT_RUNNING_VERSION
                )
            } else if !blocked.is_empty() {
                format!(
                    " — every version that matches is yanked ({}); \
                     raise the constraint, or ask for one by exact version to take it anyway",
                    blocked.join(", ")
                )
            } else if let Some(first) = deprecated.first() {
                format!(
                    " — every version that matches is deprecated ({}): {}; raise the constraint",
                    deprecated
                        .iter()
                        .map(|v| v.semver.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    first.deprecated.as_deref().unwrap_or_default()
                )
            } else {
                String::new()
            };
            format!(
                "no version of `{name}` satisfies constraint `{constraint_str}` \
                 ({listed}){because}"
            )
        })?
        .clone();
    // A deprecated release reaches the graph only by an exact pin or a lock: it is held for
    // the project that names it, and the note says why it will not build and what to take.
    if let Some(why) = &version.deprecated {
        let newest = registry_index::find_best_version(pkg, "*", false)
            .map_or_else(String::new, |n| format!("; the newest is {}", n.semver));
        eprintln!(
            "note: `{name}` {} is deprecated: {why}{newest}",
            version.semver
        );
    }

    let dep_pairs: Vec<(String, String)> = version
        .deps
        .iter()
        .map(|(n, c)| (n.clone(), c.clone()))
        .collect();
    graph.push(ResolvedPackage {
        name: name.to_string(),
        version,
    });
    for (dep_name, dep_constraint) in dep_pairs {
        let both = match declared.get(&dep_name) {
            Some(root) if *root != dep_constraint => format!("{dep_constraint}, {root}"),
            _ => dep_constraint.clone(),
        };
        resolve_declared(
            index,
            &dep_name,
            Some(&both),
            opts,
            held,
            keep_locked,
            declared,
            None,
            graph,
        )
        .map_err(|e| match declared.get(&dep_name) {
            Some(root) if *root != dep_constraint => format!(
                "{e} — `{name}` requires `{dep_name} {dep_constraint}` and this project \
                     declares `{dep_name} = \"{root}\"`; change the declaration to a version \
                     `{name}` accepts"
            ),
            _ => e,
        })?;
    }
    Ok(())
}

/// The exact constraint that keeps a TRANSITIVE package of a `use`-driven install at the
/// version the governing lock pins for it (`held`), while that pin satisfies every
/// declaration in force (`constraint`): the lock is the resolved form of the declarations
/// (PACKAGES.md § Lock file), so fetching one package moves no other pin.  A pin a
/// declaration has excluded is stale and resolves afresh (`None`), as at load
/// (`lock_pin_in_force`).
fn kept_lock_pin(
    pkg: &registry_index::Package,
    held: Option<&String>,
    constraint: Option<&str>,
) -> Option<String> {
    held.filter(|v| {
        pkg.versions.contains_key(v.as_str())
            && constraint.is_none_or(|c| registry_index::satisfies(v, c))
    })
    .map(|v| format!("={v}"))
}

fn build_lockfile(graph: &[ResolvedPackage]) -> LockFile {
    let mut lock = LockFile {
        schema_version: SCHEMA_VERSION,
        packages: Vec::with_capacity(graph.len()),
    };
    for r in graph {
        lock.packages.push(LockedPackage {
            name: r.name.clone(),
            version: r.version.semver.clone(),
            url: r.version.url.clone(),
            sha256: r.version.sha256.clone(),
            source: "registry".to_string(),
            deps: r.version.deps.keys().cloned().collect(),
        });
    }
    lock
}

/// Why [`auto_install_if_in_catalog`] could not supply a package.
#[derive(Debug, Clone)]
pub struct AutoInstallFailure {
    pub message: String,
    /// The index the refusal was decided on was fetched in that call: the registry was
    /// reached and holds nothing that fits, as opposed to being unreachable.
    pub registry_answered: bool,
}

/// Per-run registry index state shared across every `use` probe of one compilation
/// (loft#3321): a miss refreshes the index at most once per run, and a cold-cache or
/// verification failure is remembered so later unresolved `use`s do not re-read or
/// re-fetch the index.
#[derive(Debug, Default, Clone)]
pub struct AutoInstallRun {
    /// The verified index already read for this run: every later `use` answers from it.
    pub index: Option<std::sync::Arc<RegistryIndex>>,
    /// A registry refresh was already attempted in this run.
    pub asked: bool,
    /// The cached index was freshly answered by the registry in this run.
    pub answered: bool,
    /// Initial `load_index` failure in this run, replayed for subsequent probes.
    pub load_failure: Option<AutoInstallFailure>,
}

/// The versions a published library's declared ranges resolve to TOGETHER (@C166): the
/// library at exactly `version`, then each of its dependencies as `loft install` resolves them
/// for it, a release in a held API line passed over where it needs past what the set keeps.
///
/// The library's own declarations alone decide it — no project lock and no project ranges —
/// because a `use` inside the library has to land where its sibling `use`s did: resolved one by
/// one, `use gpu` was held on gpu 0.5 while `use gpu_gl` took the newest gpu_gl, which needs
/// gpu 0.6 (loft#2866).
///
/// # Errors
/// When the index cannot be read or the ranges do not resolve; the caller then resolves the
/// `use` on its own, as before.
pub fn declared_set(
    package: &str,
    version: &str,
    opts: &InstallOptions,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let alone = InstallOptions {
        lock_path: None,
        skip_lockfile: true,
        beside: std::collections::BTreeMap::new(),
        ..opts.clone()
    };
    let index = load_index(&alone)?;
    let graph = resolve_named(&index, package, Some(version), &alone, false, None)?;
    Ok(graph
        .into_iter()
        .map(|r| (r.name, r.version.semver))
        .collect())
}

/// Auto-install fallback fired by the parser's `use X;` resolution
/// chain.
///
/// Behaviour:
/// - Loads the registry index (uses cached, refreshes if TTL stale).
/// - If `name` is in the catalog, installs the latest active version
///   (same machinery as `loft install <name>`).
/// - Returns `Ok(Some(report))` on a successful install, `Ok(None)`
///   when `name` is NOT in the catalog (so the parser can fall
///   through to remaining resolution strategies), or `Err` on a real
///   failure (network down on a cold cache, signature mismatch,
///   etc.).
///
/// The caller (parser's `probe_auto_install`) decides whether to
/// announce or stay silent based on the return value.
///
/// # Errors
///
/// Surfaces any error from `install_one` — network failure, sig
/// mismatch, tarball corruption, lockfile write failure — with whether the
/// registry was asked in this call ([`AutoInstallFailure`]).
/// `constraint` is the root project's declared version requirement for `name`
/// (e.g. `Some("=0.1.0")`), threaded through so a source-level `use` honours the
/// consumer's pin instead of always resolving the latest release.  `None` resolves
/// the newest release satisfying `*`.
///
/// `line`: the API line `constraint` must stay in when it is a published library's range
/// (@C166, [`registry_index::find_in_api_line`]) — the parser's call, which knows who
/// declared it; `None` for a project's own declaration.
pub fn auto_install_if_in_catalog(
    name: &str,
    constraint: Option<&str>,
    opts: &InstallOptions,
    line: Option<&str>,
) -> Result<Option<InstallReport>, AutoInstallFailure> {
    auto_install_for_run(name, constraint, opts, line, &mut AutoInstallRun::default())
}

/// [`auto_install_if_in_catalog`] sharing `run` across every `use` probe of one compilation
/// so an unresolved `use` refreshes the index at most once per run (loft#3321).
///
/// # Errors
/// Returns [`AutoInstallFailure`] on index load/verification error or package resolution/install
/// failure.
pub fn auto_install_for_run(
    name: &str,
    constraint: Option<&str>,
    opts: &InstallOptions,
    line: Option<&str>,
    run: &mut AutoInstallRun,
) -> Result<Option<InstallReport>, AutoInstallFailure> {
    if let Some(err) = &run.load_failure {
        return Err(err.clone());
    }
    // Load the index ONCE per run so every later `use` answers from what was read without
    // re-reading, re-verifying, or re-parsing `index.json` (loft#3321).  `load_index`
    // honours `opts.offline` — if true, only uses cached index.
    let (from_cache, mut index) = if let Some(existing) = &run.index {
        (
            !opts.offline && !opts.refresh && !run.answered,
            existing.clone(),
        )
    } else {
        let (idx_path, _, _) = registry_index::index_paths();
        let from_cache = !opts.offline && !opts.refresh && !index_stale(&idx_path);
        match load_index_arc(opts) {
            Ok(idx) => {
                if !opts.offline && !from_cache {
                    run.asked = true;
                    run.answered = true;
                }
                run.index = Some(idx.clone());
                (from_cache, idx)
            }
            Err(message) => {
                let err = AutoInstallFailure {
                    message,
                    registry_answered: false,
                };
                run.asked = true;
                run.load_failure = Some(err.clone());
                return Err(err);
            }
        }
    };
    // Was this index fetched in this run?  Then a refusal below is the registry's own.
    let mut registry_answered = (!opts.offline && !from_cache) || run.answered;
    // The toolchain is in the index but is not a library, so it is not something a bare
    // `use` should ever pull in.  Falling through (rather than erroring) is what keeps
    // publishing the entry from changing the meaning of an existing program: before the
    // entry existed `use loft;` was a miss here and went on to the parser's remaining
    // resolution strategies, and it still does.
    if name == crate::self_update::TOOLCHAIN_PKG {
        return Ok(None);
    }
    // A cached index is up to its TTL old, so a release published since is not in it: a
    // `use` it cannot satisfy — a package it does not list, or no version in range — asks
    // the registry once per run before it fails, rather than failing for up to an hour on a
    // release that is out or re-fetching on every unresolved `use` (loft#3321).
    if from_cache
        && !run.asked
        && (!index.packages.contains_key(name)
            || resolve_named(&index, name, constraint, opts, true, line).is_err())
    {
        run.asked = true;
        if let Ok(fresh) = load_index_arc(&InstallOptions {
            refresh: true,
            ..opts.clone()
        }) {
            run.index = Some(fresh.clone());
            index = fresh;
            run.answered = true;
            registry_answered = true;
        }
    }
    if !index.packages.contains_key(name) {
        return Ok(None);
    }
    let report = install_resolved(name, constraint, opts, true, line).map_err(|message| {
        AutoInstallFailure {
            message,
            registry_answered,
        }
    })?;
    for (n, v) in &report.installed {
        eprintln!("[registry] installed {n} {v}");
    }
    Ok(Some(report))
}

/// The newest release of every package the CACHED index knows.
///
/// The input to the "your pin has fallen behind" notice, and every property of it follows
/// from what that notice is allowed to cost:
///
/// - **Cache only, never a fetch.** The index already refreshes on a 1-hour TTL with a
///   conditional GET; an advisory line may not add a network round trip to a program run.
///   No cached index means an empty map, which means silence.
/// - **`allow_unsigned`**, the posture every read-only registry command takes
///   (`loft search`, `loft info`, `loft api --registry`): a MISSING signature is
///   tolerated, an INVALID one still hard-fails — and here that failure degrades to an
///   empty map, so tampered bytes produce silence rather than a message. Nothing is
///   installed from this, and the cure it prints goes through the verifying path.
/// - The version is picked by [`registry_index::find_best_version`], so "newest" means
///   exactly what it means everywhere else — yanked skipped, prerelease skipped — rather
///   than a second rule that could drift from the resolver's.
#[must_use]
pub fn newest_cached_releases() -> std::collections::BTreeMap<String, String> {
    let opts = InstallOptions {
        allow_unsigned: true,
        offline: true,
        ..Default::default()
    };
    let Ok(index) = load_index(&opts) else {
        return std::collections::BTreeMap::new();
    };
    index
        .packages
        .iter()
        .filter_map(|(name, pkg)| {
            registry_index::find_best_version(pkg, "*", false)
                .map(|v| (name.clone(), v.semver.clone()))
        })
        .collect()
}

/// Render a human-readable summary of an install.
#[must_use]
pub fn format_report(report: &InstallReport) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    if report.installed.is_empty() && report.skipped_cached.is_empty() {
        return "Nothing to do.\n".to_string();
    }
    if !report.installed.is_empty() {
        let _ = writeln!(out, "Installed:");
        for (n, v) in &report.installed {
            let _ = writeln!(out, "  {n} {v}");
        }
    }
    if !report.skipped_cached.is_empty() {
        let _ = writeln!(out, "Already cached (skipped):");
        for (n, v) in &report.skipped_cached {
            let _ = writeln!(out, "  {n} {v}");
        }
    }
    // Per-package native surfacing, so a user sees what `use <pkg>` will need.
    if !report.surface.is_empty() {
        let _ = writeln!(out, "Native:");
        for line in &report.surface {
            let _ = writeln!(out, "  {line}");
        }
    }
    let total = report.installed.len() + report.skipped_cached.len();
    let _ = writeln!(out, "{total} package(s) total");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry_index::{Package, RegistryIndex};
    use std::collections::BTreeMap;

    /// Build a minimal `Version` with placeholder URL/sha/size — the
    /// resolver doesn't touch the network-side fields.
    fn ver(semver: &str, deps: &[(&str, &str)]) -> Version {
        let mut d = BTreeMap::new();
        for (n, c) in deps {
            d.insert((*n).to_string(), (*c).to_string());
        }
        Version {
            semver: semver.to_string(),
            url: format!("https://example.com/{semver}.tar.gz"),
            sha256: "0".repeat(64),
            size: 1,
            loft: ">=0.8".to_string(),
            api_compatible_with: None,
            data_compatible_with: None,
            deprecated: None,
            deps: d,
            conflicts: vec![],
            replaces: vec![],
            provides: vec![],
            triggers: vec![],
            binaries: BTreeMap::new(),
            artifacts: BTreeMap::new(),
            api: vec![],
            prerelease: false,
            published: "p".to_string(),
        }
    }

    fn pkg(name: &str, versions: Vec<Version>) -> Package {
        let mut vmap = BTreeMap::new();
        for v in versions {
            vmap.insert(v.semver.clone(), v);
        }
        Package {
            name: name.to_string(),
            description: None,
            homepage: None,
            categories: vec![],
            yanked: vec![],
            versions: vmap,
        }
    }

    fn index(pkgs: Vec<Package>) -> RegistryIndex {
        let mut pmap = BTreeMap::new();
        for p in pkgs {
            pmap.insert(p.name.clone(), p);
        }
        RegistryIndex {
            schema_version: 1,
            updated: "now".to_string(),
            packages: pmap,
            skipped: Vec::new(),
        }
    }

    // ── resolve_declared — the project's declaration binds a transitive package ──

    #[test]
    fn a_declaration_binds_a_transitive_package_but_not_the_one_named() {
        let idx = index(vec![
            pkg("a", vec![ver("0.1.0", &[("b", "^0.1")])]),
            pkg(
                "b",
                vec![ver("0.1.0", &[]), ver("0.1.2", &[]), ver("0.2.0", &[])],
            ),
        ]);
        let declared: BTreeMap<String, String> = [("b".to_string(), "=0.1.0".to_string())]
            .into_iter()
            .collect();
        let held = BTreeMap::default();
        let mut graph = Vec::new();
        resolve_declared(
            &idx,
            "a",
            None,
            &opts(),
            &held,
            false,
            &declared,
            None,
            &mut graph,
        )
        .unwrap();
        let b = graph.iter().find(|r| r.name == "b").expect("b");
        assert_eq!(
            b.version.semver, "0.1.0",
            "the project's `=0.1.0` binds `a`'s `^0.1`"
        );

        // Named at the top, the package is what the user asked for: `loft install b@0.1.2`
        // is how the declaration is changed.
        let mut graph = Vec::new();
        resolve_declared(
            &idx,
            "b",
            Some("=0.1.2"),
            &opts(),
            &held,
            false,
            &declared,
            None,
            &mut graph,
        )
        .unwrap();
        assert_eq!(graph[0].version.semver, "0.1.2");

        let declared: BTreeMap<String, String> = [("b".to_string(), "=0.2.0".to_string())]
            .into_iter()
            .collect();
        let mut graph = Vec::new();
        let err = resolve_declared(
            &idx,
            "a",
            None,
            &opts(),
            &held,
            false,
            &declared,
            None,
            &mut graph,
        )
        .unwrap_err();
        assert!(
            err.contains("`a` requires `b ^0.1` and this project declares `b = \"=0.2.0\"`"),
            "{err}"
        );
    }

    // ── resolve_declared — a `use`-driven install keeps a transitive package's lock pin ──

    /// The multiplayer tests' lock pinned `server 0.7.5` and `web 0.4.5`; fetching the pinned
    /// server re-resolved its `web >=0.4` to the newest, 0.5.0, loaded that and rewrote the
    /// lock.  Cells: a pin that still satisfies every range stands; one a range excludes
    /// resolves afresh; the package NAMED is never bound by its own old pin; and `loft
    /// install` / `loft update` (`keep_locked` false) still take the newest.
    #[test]
    fn a_use_driven_install_keeps_a_transitive_lock_pin() {
        let idx = index(vec![
            pkg("srv", vec![ver("0.7.5", &[("w", ">=0.4")])]),
            pkg(
                "w",
                vec![ver("0.4.5", &[]), ver("0.4.7", &[]), ver("0.5.0", &[])],
            ),
        ]);
        let none = BTreeMap::default();
        let held = |w: &str| -> BTreeMap<String, String> {
            [("w".to_string(), w.to_string())].into_iter().collect()
        };
        let w_of =
            |held: &BTreeMap<String, String>, keep: bool, declared: &BTreeMap<String, String>| {
                let mut graph = Vec::new();
                resolve_declared(
                    &idx,
                    "srv",
                    Some("=0.7.5"),
                    &opts(),
                    held,
                    keep,
                    declared,
                    None,
                    &mut graph,
                )
                .unwrap();
                graph
                    .iter()
                    .find(|r| r.name == "w")
                    .expect("w")
                    .version
                    .semver
                    .clone()
            };
        assert_eq!(w_of(&held("0.4.5"), true, &none), "0.4.5", "the pin stands");
        assert_eq!(
            w_of(&held("0.4.5"), false, &none),
            "0.5.0",
            "an install re-resolves"
        );
        assert_eq!(
            w_of(&none, true, &none),
            "0.5.0",
            "nothing pinned: the newest"
        );
        let floor: BTreeMap<String, String> = [("w".to_string(), ">=0.4.7".to_string())]
            .into_iter()
            .collect();
        assert_eq!(
            w_of(&held("0.4.5"), true, &floor),
            "0.5.0",
            "a pin the project's floor excludes is stale"
        );
        // The package named is what the `use` asked for, under the constraint it passed.
        let mut graph = Vec::new();
        resolve_declared(
            &idx,
            "w",
            None,
            &opts(),
            &held("0.4.5"),
            true,
            &none,
            None,
            &mut graph,
        )
        .unwrap();
        assert_eq!(graph[0].version.semver, "0.5.0");
    }

    /// loft#3022 — a package the project does not hold joins the versions it does: a
    /// `use`-driven install takes the newest release that accepts the held pins.
    #[test]
    fn a_use_driven_install_joins_the_versions_the_project_holds() {
        let none = BTreeMap::default();
        let gpus = |use_driven: bool, held: &str, declared: &BTreeMap<String, String>| {
            let mut g06 = ver("0.6.1", &[]);
            g06.api_compatible_with = Some("0.6.0".to_string());
            let idx = index(vec![
                pkg("g", vec![ver("0.4.0", &[]), ver("0.5.0", &[]), g06]),
                pkg(
                    "gl",
                    vec![
                        ver("0.3.7", &[("g", ">=0.5.0")]),
                        ver("0.3.10", &[("g", ">=0.6.0")]),
                    ],
                ),
            ]);
            let held = [("g".to_string(), held.to_string())].into_iter().collect();
            let mut graph = Vec::new();
            resolve_declared(
                &idx,
                "gl",
                None,
                &opts(),
                &held,
                use_driven,
                declared,
                None,
                &mut graph,
            )
            .map(|()| {
                graph
                    .iter()
                    .map(|r| format!("{} {}", r.name, r.version.semver))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
        };
        assert_eq!(gpus(true, "0.5.0", &none).unwrap(), "gl 0.3.7, g 0.5.0");
        assert_eq!(gpus(true, "0.6.1", &none).unwrap(), "gl 0.3.10, g 0.6.1");
        assert_eq!(
            gpus(false, "0.5.0", &none).unwrap(),
            "gl 0.3.10, g 0.6.1",
            "`loft install gl` is a choice, and moves what it needs"
        );
        assert_eq!(
            gpus(true, "0.4.0", &none).unwrap(),
            "gl 0.3.10, g 0.6.1",
            "nothing accepts the pin: the newest, and the dependency moves"
        );
        let floor: BTreeMap<String, String> = [("g".to_string(), ">=0.6.0".to_string())]
            .into_iter()
            .collect();
        assert_eq!(
            gpus(true, "0.5.0", &floor).unwrap(),
            "gl 0.3.10, g 0.6.1",
            "a pin the declaration excludes binds nothing"
        );
    }

    fn opts() -> InstallOptions {
        InstallOptions {
            allow_unsigned: true,
            refresh: false,
            offline: false,
            allow_prerelease: false,
            allow_stale: false,
            skip_lockfile: false,
            lock_path: None,
            ..Default::default()
        }
    }

    // ── resolve_recursive — linear / diamond / cycle / missing ──

    #[test]
    fn resolves_linear_deps_in_order() {
        let idx = index(vec![
            pkg("a", vec![ver("0.1.0", &[("b", "^0.1")])]),
            pkg("b", vec![ver("0.1.0", &[("c", "^0.1")])]),
            pkg("c", vec![ver("0.1.0", &[])]),
        ]);
        let mut graph = Vec::new();
        resolve_recursive(&idx, "a", None, &opts(), &BTreeMap::default(), &mut graph).unwrap();
        let names: Vec<&str> = graph.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["a", "b", "c"]);
    }

    #[test]
    fn resolves_diamond_dedups_shared_node() {
        let idx = index(vec![
            pkg("a", vec![ver("0.1.0", &[("b", "^0.1"), ("c", "^0.1")])]),
            pkg("b", vec![ver("0.1.0", &[("d", "^0.1")])]),
            pkg("c", vec![ver("0.1.0", &[("d", "^0.1")])]),
            pkg("d", vec![ver("0.1.0", &[])]),
        ]);
        let mut graph = Vec::new();
        resolve_recursive(&idx, "a", None, &opts(), &BTreeMap::default(), &mut graph).unwrap();
        let names: Vec<&str> = graph.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["a", "b", "d", "c"]);
        // Each package appears exactly once.
        let unique: std::collections::HashSet<&&str> = names.iter().collect();
        assert_eq!(unique.len(), 4);
    }

    #[test]
    fn handles_cycle_without_infinite_loop() {
        // a → b → a — pathological but mustn't hang.
        let idx = index(vec![
            pkg("a", vec![ver("0.1.0", &[("b", "^0.1")])]),
            pkg("b", vec![ver("0.1.0", &[("a", "^0.1")])]),
        ]);
        let mut graph = Vec::new();
        resolve_recursive(&idx, "a", None, &opts(), &BTreeMap::default(), &mut graph).unwrap();
        let names: Vec<&str> = graph.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["a", "b"]);
    }

    #[test]
    fn rejects_missing_transitive_dep() {
        let idx = index(vec![pkg("a", vec![ver("0.1.0", &[("b", "^0.1")])])]);
        let mut graph = Vec::new();
        let err = resolve_recursive(&idx, "a", None, &opts(), &BTreeMap::default(), &mut graph)
            .expect_err("should fail on missing transitive");
        assert!(err.contains("`b` not found"), "msg: {err}");
    }

    // ── @C166: a published library's range stays in its floor's API line ──

    /// `b` 0.1.0 and 0.1.5 share one API; 0.2.0 declares a break (`api_compatible_with`).
    fn b_with_a_break() -> Package {
        let mut v015 = ver("0.1.5", &[]);
        v015.api_compatible_with = Some("0.1.0".to_string());
        let mut v020 = ver("0.2.0", &[]);
        v020.api_compatible_with = Some("0.2.0".to_string());
        pkg("b", vec![ver("0.1.0", &[]), v015, v020])
    }

    fn resolved_b(graph: &[ResolvedPackage]) -> &str {
        graph
            .iter()
            .find(|r| r.name == "b")
            .map_or("none", |r| r.version.semver.as_str())
    }

    /// A library that declares `b >=0.1.0` was built against b 0.1, so it gets the newest b
    /// still compatible with 0.1, not the release that declared a break past it.
    #[test]
    fn a_library_dependency_stays_in_its_floors_api_line() {
        let idx = index(vec![
            pkg("a", vec![ver("1.0.0", &[("b", ">=0.1.0")])]),
            b_with_a_break(),
        ]);
        let mut graph = Vec::new();
        resolve_recursive(&idx, "a", None, &opts(), &BTreeMap::default(), &mut graph)
            .expect("resolves");
        assert_eq!(resolved_b(&graph), "0.1.5");
    }

    /// The project's own range is the author's choice: the newest that satisfies it.
    #[test]
    fn a_projects_own_range_takes_the_newest() {
        let idx = index(vec![b_with_a_break()]);
        let mut graph = Vec::new();
        resolve_recursive(
            &idx,
            "b",
            Some(">=0.1.0"),
            &opts(),
            &BTreeMap::default(),
            &mut graph,
        )
        .expect("resolves");
        assert_eq!(resolved_b(&graph), "0.2.0");
    }

    /// A project that declares the transitive package itself has chosen for the whole tree.
    #[test]
    fn a_project_declaring_the_dependency_chooses_for_the_tree() {
        let idx = index(vec![
            pkg("a", vec![ver("1.0.0", &[("b", ">=0.1.0")])]),
            b_with_a_break(),
        ]);
        let declared: BTreeMap<String, String> = [("b".to_string(), ">=0.1.0".to_string())].into();
        let mut graph = Vec::new();
        resolve_declared(
            &idx,
            "a",
            None,
            &opts(),
            &BTreeMap::default(),
            false,
            &declared,
            None,
            &mut graph,
        )
        .expect("resolves");
        assert_eq!(resolved_b(&graph), "0.2.0");
    }

    /// With no release left in the floor's line the range resolves as before the rule: the
    /// rule moves a range, it never refuses one that resolved.
    #[test]
    fn a_floor_with_no_release_in_its_line_takes_the_newest() {
        let mut v020 = ver("0.2.0", &[]);
        v020.api_compatible_with = Some("0.2.0".to_string());
        let idx = index(vec![
            pkg("a", vec![ver("1.0.0", &[("b", ">=0.1.0")])]),
            pkg("b", vec![v020]),
        ]);
        let mut graph = Vec::new();
        resolve_recursive(&idx, "a", None, &opts(), &BTreeMap::default(), &mut graph)
            .expect("resolves");
        assert_eq!(resolved_b(&graph), "0.2.0");
    }

    /// The package named at the top keeps the line its caller found for it — the parser's
    /// `use` inside a published library, or that library tested as its own project.
    #[test]
    fn the_top_package_keeps_the_line_its_caller_found() {
        let idx = index(vec![b_with_a_break()]);
        let mut graph = Vec::new();
        resolve_declared(
            &idx,
            "b",
            Some(">=0.1.0"),
            &opts(),
            &BTreeMap::default(),
            false,
            &BTreeMap::default(),
            Some("0.1.0"),
            &mut graph,
        )
        .expect("resolves");
        assert_eq!(resolved_b(&graph), "0.1.5");
    }

    /// A range that only deprecated releases satisfy is refused, naming the deprecation and
    /// its reason, so the reader raises the constraint rather than re-reading it.
    #[test]
    fn a_range_only_deprecated_releases_satisfy_names_the_deprecation() {
        let mut v09 = ver("0.9.12", &[]);
        v09.deprecated = Some("its native part is Rust only".to_string());
        let idx = index(vec![pkg("g", vec![v09, ver("0.12.1", &[])])]);
        let mut graph = Vec::new();
        let err = resolve_recursive(
            &idx,
            "g",
            Some("^0.9"),
            &opts(),
            &BTreeMap::default(),
            &mut graph,
        )
        .expect_err("nothing buildable in range");
        assert!(
            err.contains("every version that matches is deprecated (0.9.12)")
                && err.contains("its native part is Rust only")
                && err.contains("the newest is 0.12.1"),
            "msg: {err}"
        );
    }

    /// A range whose only live release needs a newer loft is refused naming that floor, also
    /// where an older release of the range is deprecated: a newer loft is the cure.
    #[test]
    fn a_range_whose_release_needs_a_newer_loft_names_the_floor() {
        let mut old = ver("0.1.10", &[]);
        old.deprecated = Some("its native part is Rust only".to_string());
        let mut newer = ver("0.1.14", &[]);
        newer.loft = ">=9999.1.0".to_string();
        let idx = index(vec![pkg("g", vec![old, newer, ver("0.0.9", &[])])]);
        let mut graph = Vec::new();
        let err = resolve_recursive(
            &idx,
            "g",
            Some("^0.1.10"),
            &opts(),
            &BTreeMap::default(),
            &mut graph,
        )
        .expect_err("no release in range loads here");
        assert!(
            err.contains("0.1.14 needs loft >=9999.1.0; this is loft ")
                && !err.contains("deprecated")
                && err.contains("the newest is 0.0.9"),
            "msg: {err}"
        );
    }

    #[test]
    fn rejects_unsatisfiable_constraint() {
        let idx = index(vec![pkg("a", vec![ver("0.1.0", &[])])]);
        let mut graph = Vec::new();
        let err = resolve_recursive(
            &idx,
            "a",
            Some("^0.2"),
            &opts(),
            &BTreeMap::default(),
            &mut graph,
        )
        .expect_err("should fail on unsatisfiable constraint");
        assert!(
            err.contains("satisfies constraint") && err.contains("^0.2"),
            "msg: {err}"
        );
        assert!(err.contains("0.1.0"), "msg: {err}");
        // Negative control for the yank clause below: nothing here is yanked, so the
        // message must NOT claim a yank is why resolution failed.
        assert!(!err.contains("yanked"), "msg: {err}");
    }

    // ── A fetched pair that does not verify says where it came from (loft#1991) ──

    const PLAIN_VERDICT: &str = "registry index signature INVALID — refusing to install";

    fn fetched(signature: &[u8], commit: Option<&str>) -> registry_index::FetchedIndex {
        registry_index::FetchedIndex {
            content: b"{\"packages\":{}}".to_vec(),
            signature: signature.to_vec(),
            commit: commit.map(str::to_string),
        }
    }

    /// 64 bytes no trusted key signed: well-formed, and wrong.
    const WRONG_SIGNATURE: [u8; 64] = [7; 64];

    #[test]
    fn two_reads_through_a_branch_address_are_told_to_try_again() {
        let pair = fetched(&WRONG_SIGNATURE, None);
        assert_eq!(
            registry_signing::verify_index(&pair.content, &pair.signature),
            VerifyResult::Invalid,
            "the fixture must be a pair that does not verify"
        );
        let msg = fetched_pair_verdict(
            PLAIN_VERDICT.to_string(),
            &pair,
            &pair.signature,
            "https://host/main/index.json",
        );
        assert!(msg.starts_with("registry index signature INVALID"), "{msg}");
        assert!(msg.contains("https://host/main/index.json"), "{msg}");
        assert!(msg.contains("run the command again shortly"), "{msg}");
        assert!(
            msg.contains("hard failure even with --allow-unsigned"),
            "{msg}"
        );
    }

    #[test]
    fn a_pair_read_from_one_commit_names_the_commit_and_offers_no_retry() {
        let pair = fetched(
            &WRONG_SIGNATURE,
            Some("244a89024ed9dc929c7905aa0d422d5bfb0d29b6"),
        );
        let msg = fetched_pair_verdict(PLAIN_VERDICT.to_string(), &pair, &pair.signature, "u");
        assert!(msg.starts_with(PLAIN_VERDICT), "{msg}");
        assert!(
            msg.contains("registry commit 244a89024ed9dc929c7905aa0d422d5bfb0d29b6"),
            "{msg}"
        );
        assert!(!msg.contains("again"), "{msg}");
    }

    #[test]
    fn a_verdict_the_split_read_cannot_explain_keeps_its_own_words() {
        // The signature came from the cache, not from this fetch: nothing was read twice,
        // and nothing but the index was read from the commit.
        for commit in [None, Some("244a89024ed9dc929c7905aa0d422d5bfb0d29b6")] {
            let from_cache = fetched(&[], commit);
            assert_eq!(
                fetched_pair_verdict(
                    PLAIN_VERDICT.to_string(),
                    &from_cache,
                    &WRONG_SIGNATURE,
                    "u"
                ),
                PLAIN_VERDICT
            );
        }
        // Not an INVALID verdict at all: a signature of the wrong length is malformed.
        let malformed = fetched(&[1, 2, 3], None);
        assert_eq!(
            registry_signing::verify_index(&malformed.content, &malformed.signature),
            VerifyResult::MalformedSignature
        );
        assert_eq!(
            fetched_pair_verdict(
                "its own words".to_string(),
                &malformed,
                &malformed.signature,
                "u"
            ),
            "its own words"
        );
    }

    /// A yanked version stays LISTED, so the failure message has to say which entries
    /// the resolver refused — otherwise it names `0.1.0` as available in the same breath
    /// as refusing a constraint `0.1.0` satisfies, and reads as a resolver bug.
    /// (Met live: yanking `imaging` 0.1.0 for loft#1448 made `^0.1.0` fail with a list
    /// that included the version it had just skipped.)
    #[test]
    fn an_unsatisfiable_constraint_names_the_yank_that_caused_it() {
        let mut p = pkg("a", vec![ver("0.1.0", &[]), ver("0.3.0", &[])]);
        p.yanked = vec!["0.1.0".to_string()];
        let idx = index(vec![p]);
        let mut graph = Vec::new();
        let err = resolve_recursive(
            &idx,
            "a",
            Some("^0.1.0"),
            &opts(),
            &BTreeMap::default(),
            &mut graph,
        )
        .expect_err("the only matching version is yanked");
        assert!(
            err.contains("every version that matches is yanked (0.1.0)"),
            "msg: {err}"
        );
        // The newest release is the one offered, and it is not the yanked one.
        assert!(err.contains("the newest is 0.3.0"), "msg: {err}");
    }

    /// The clause is about the CAUSE, so a failure the yank did not cause must not carry
    /// it — a yanked version that could never have matched is listed, and nothing more.
    #[test]
    fn a_yank_that_did_not_cause_the_failure_is_not_blamed_for_it() {
        let mut p = pkg("a", vec![ver("0.1.0", &[]), ver("0.3.0", &[])]);
        p.yanked = vec!["0.1.0".to_string()];
        let idx = index(vec![p]);
        let mut graph = Vec::new();
        let err = resolve_recursive(
            &idx,
            "a",
            Some("^0.9"),
            &opts(),
            &BTreeMap::default(),
            &mut graph,
        )
        .expect_err("no version reaches 0.9");
        // An older release is held, not offered: the refusal names the newest only.
        assert!(
            err.contains("the newest is 0.3.0; older releases are held") && !err.contains("0.1.0"),
            "msg: {err}"
        );
        assert!(
            !err.contains("every version that matches is yanked"),
            "msg: {err}"
        );
    }

    #[test]
    fn rejects_missing_root_package() {
        let idx = index(vec![]);
        let mut graph = Vec::new();
        let err = resolve_recursive(
            &idx,
            "nope",
            None,
            &opts(),
            &BTreeMap::default(),
            &mut graph,
        )
        .expect_err("should fail on unknown package");
        assert!(err.contains("`nope` not found"), "msg: {err}");
    }

    #[test]
    fn resolves_highest_version_by_default() {
        let idx = index(vec![pkg(
            "a",
            vec![ver("0.1.0", &[]), ver("0.1.5", &[]), ver("0.1.2", &[])],
        )]);
        let mut graph = Vec::new();
        resolve_recursive(&idx, "a", None, &opts(), &BTreeMap::default(), &mut graph).unwrap();
        assert_eq!(graph[0].version.semver, "0.1.5");
    }

    #[test]
    fn exact_pin_overrides_highest() {
        // An exact (`=`) constraint pins the OLDER version even when a newer one
        // exists — the feature behind `glb = "=0.1.0"`: pinning is an option, not
        // "always resolve latest".  `auto_install_if_in_catalog` threads this same
        // constraint through from the root project's manifest.
        let idx = index(vec![pkg(
            "a",
            vec![ver("0.1.0", &[]), ver("0.1.1", &[]), ver("0.2.0", &[])],
        )]);
        let mut graph = Vec::new();
        resolve_recursive(
            &idx,
            "a",
            Some("=0.1.0"),
            &opts(),
            &BTreeMap::default(),
            &mut graph,
        )
        .unwrap();
        assert_eq!(graph[0].version.semver, "0.1.0");
        // Sanity: without the pin the newest wins.
        let mut g2 = Vec::new();
        resolve_recursive(&idx, "a", None, &opts(), &BTreeMap::default(), &mut g2).unwrap();
        assert_eq!(g2[0].version.semver, "0.2.0");
    }

    #[test]
    fn resolves_specific_pinned_version() {
        let idx = index(vec![pkg("a", vec![ver("0.1.0", &[]), ver("0.1.5", &[])])]);
        let mut graph = Vec::new();
        resolve_recursive(
            &idx,
            "a",
            Some("0.1.0"),
            &opts(),
            &BTreeMap::default(),
            &mut graph,
        )
        .unwrap();
        assert_eq!(graph[0].version.semver, "0.1.0");
    }

    #[test]
    fn build_lockfile_preserves_order() {
        let v0_1_0 = Version {
            semver: "0.1.0".to_string(),
            url: "u".to_string(),
            sha256: "s".to_string(),
            size: 1,
            loft: ">=0.8".to_string(),
            api_compatible_with: None,
            data_compatible_with: None,
            deprecated: None,
            deps: BTreeMap::new(),
            conflicts: vec![],
            replaces: vec![],
            provides: vec![],
            triggers: vec![],
            binaries: BTreeMap::new(),
            artifacts: BTreeMap::new(),
            api: vec![],
            prerelease: false,
            published: "p".to_string(),
        };
        let graph = vec![
            ResolvedPackage {
                name: "crypto".to_string(),
                version: v0_1_0.clone(),
            },
            ResolvedPackage {
                name: "web".to_string(),
                version: v0_1_0,
            },
        ];
        let lock = build_lockfile(&graph);
        assert_eq!(lock.packages.len(), 2);
        assert_eq!(lock.packages[0].name, "crypto");
        assert_eq!(lock.packages[1].name, "web");
        assert_eq!(lock.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn format_report_empty() {
        let report = InstallReport {
            installed: vec![],
            skipped_cached: vec![],
            surface: vec![],
        };
        let s = format_report(&report);
        assert!(s.starts_with("Nothing to do"));
    }

    #[test]
    fn format_report_mixed() {
        let report = InstallReport {
            installed: vec![("crypto".to_string(), "0.1.0".to_string())],
            skipped_cached: vec![("web".to_string(), "0.1.0".to_string())],
            surface: vec![],
        };
        let s = format_report(&report);
        assert!(s.contains("Installed:"));
        assert!(s.contains("crypto 0.1.0"));
        assert!(s.contains("Already cached"));
        assert!(s.contains("web 0.1.0"));
        assert!(s.contains("2 package(s) total"));
    }

    /// @PLN78 — the toolchain lives in the registry so it can be found and updated,
    /// which makes `install` a route it must not travel.  Checked at the resolver
    /// rather than the CLI because a `deps` entry and the parser's `use` fallback
    /// reach it without going through the CLI at all.
    #[test]
    fn the_toolchain_is_not_installable_as_a_package() {
        let index = crate::registry_index::parse_index(
            r#"{"schema_version": 1, "updated": "2026-07-31T00:00:00Z", "packages": {
                 "loft": {"description": "toolchain", "categories": [], "yanked": [],
                   "versions": {"2026.7.2": {"url": "u", "sha256": "s", "size": 1,
                     "loft": ">=0", "published": "2026-07-31T00:00:00Z"}}},
                 "widget": {"description": "a library", "categories": [], "yanked": [],
                   "versions": {"0.1.0": {"url": "u", "sha256": "s", "size": 1,
                     "loft": ">=0", "published": "2026-07-31T00:00:00Z",
                     "deps": {"loft": "*"}}}}}}"#,
        )
        .expect("fixture index parses");
        let opts = InstallOptions::default();
        let held = std::collections::BTreeMap::new();

        // Asked for directly: name the command that DOES update loft.
        let mut graph = Vec::new();
        let err = resolve_recursive(&index, "loft", None, &opts, &held, &mut graph)
            .expect_err("`loft install loft` must not resolve");
        assert!(err.contains("self-update"), "must route the user: {err}");

        // Reached as a dependency: name the package that declared it, since the user
        // did not ask for `loft` and cannot otherwise tell where it came from.
        let mut graph = Vec::new();
        let err = resolve_recursive(&index, "widget", None, &opts, &held, &mut graph)
            .expect_err("a dependency on the toolchain must not resolve");
        assert!(
            err.contains("widget"),
            "must name the depending package: {err}"
        );

        // Non-vacuity: an ordinary library still resolves through the same call.
        let mut graph = Vec::new();
        let index_no_dep = crate::registry_index::parse_index(
            r#"{"schema_version": 1, "updated": "2026-07-31T00:00:00Z", "packages": {
                 "widget": {"description": "a library", "categories": [], "yanked": [],
                   "versions": {"0.1.0": {"url": "u", "sha256": "s", "size": 1,
                     "loft": ">=0", "published": "2026-07-31T00:00:00Z"}}}}}"#,
        )
        .unwrap();
        resolve_recursive(&index_no_dep, "widget", None, &opts, &held, &mut graph)
            .expect("an ordinary package must still resolve");
        assert_eq!(graph.len(), 1);
    }

    /// @PLN78 — a lockfile pins bytes, not just a version number.
    ///
    /// The hash was recorded from the first release and never compared again, so a
    /// re-published version reached every locked consumer silently.  These cases are
    /// the whole contract: same version + same hash passes, same version + different
    /// hash refuses, and a DIFFERENT version is an upgrade whose hash is meant to
    /// differ -- get that last one wrong and the check blocks every upgrade instead.
    #[test]
    fn a_lockfile_pins_the_bytes_not_only_the_version() {
        fn version_with(semver: &str, sha: &str) -> Version {
            Version {
                semver: semver.to_string(),
                url: "u".to_string(),
                sha256: sha.to_string(),
                size: 1,
                loft: ">=0".to_string(),
                api_compatible_with: None,
                data_compatible_with: None,
                deprecated: None,
                deps: std::collections::BTreeMap::new(),
                conflicts: Vec::new(),
                replaces: Vec::new(),
                provides: Vec::new(),
                triggers: Vec::new(),
                binaries: std::collections::BTreeMap::new(),
                artifacts: std::collections::BTreeMap::new(),
                api: Vec::new(),
                prerelease: false,
                published: "2026-07-31T00:00:00Z".to_string(),
            }
        }
        let dir = std::env::temp_dir().join("loft-lockfile-pin-test");
        let _ = crate::file_access::remove_dir_all(&dir);
        crate::file_access::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("loft.lock");
        let opts = InstallOptions {
            lock_path: Some(lock_path.clone()),
            ..InstallOptions::default()
        };
        lockfile::write_lockfile(
            &lock_path,
            &LockFile {
                schema_version: SCHEMA_VERSION,
                packages: vec![LockedPackage {
                    name: "widget".to_string(),
                    version: "0.1.0".to_string(),
                    url: "u".to_string(),
                    sha256: "aaaa".to_string(),
                    source: "registry".to_string(),
                    deps: Vec::new(),
                }],
            },
        )
        .unwrap();

        let same = |sha: &str, semver: &str| {
            vec![ResolvedPackage {
                name: "widget".to_string(),
                version: version_with(semver, sha),
            }]
        };
        // Control first: unchanged bytes must pass, or the two rejections below prove
        // nothing but that the check refuses everything.
        assert!(check_against_lockfile(&same("aaaa", "0.1.0"), &opts).is_ok());
        // Same version, different bytes -- a re-publish or a tampered index.
        let err = check_against_lockfile(&same("bbbb", "0.1.0"), &opts)
            .expect_err("a re-published version must be refused");
        assert!(
            err.contains("same version must always be the same bytes"),
            "{err}"
        );
        // A genuine upgrade is expected to hash differently.
        assert!(
            check_against_lockfile(&same("bbbb", "0.2.0"), &opts).is_ok(),
            "an upgrade must not be mistaken for tampering"
        );
        let _ = crate::file_access::remove_dir_all(&dir);
    }

    /// @PLN143 — which lockfile a resolution is BOUND by, which is not always the one it
    /// may write. Reading those as one question is what let a pinned script's sidecar
    /// decide which file loaded while deciding nothing about which version was installed.
    #[test]
    fn the_lock_that_governs_is_not_the_lock_that_is_written() {
        let named = InstallOptions {
            lock_path: Some(PathBuf::from("/s.loft.lock")),
            skip_lockfile: true,
            ..Default::default()
        };
        assert_eq!(
            governing_lock_path(&named),
            Some(PathBuf::from("/s.loft.lock")),
            "a sidecar governs even though a run may not amend it"
        );
        let project = InstallOptions {
            lock_path: Some(PathBuf::from("/proj/loft.lock")),
            ..Default::default()
        };
        assert_eq!(
            governing_lock_path(&project),
            Some(PathBuf::from("/proj/loft.lock"))
        );
        let nothing_declared = InstallOptions {
            lock_path: None,
            skip_lockfile: true,
            ..Default::default()
        };
        assert_eq!(
            governing_lock_path(&nothing_declared),
            None,
            "a bare script (or a dep resolved inside the cache) is bound by nothing"
        );
        // The `loft install` default: unnamed, and it writes the cwd's lock — so that is
        // the file it is already bound by.
        let cli = InstallOptions::default();
        assert_eq!(
            governing_lock_path(&cli),
            std::env::current_dir().ok().map(|c| c.join("loft.lock"))
        );
    }

    /// @PLN143 — a lock entry is the resolved form of the declaration above it, so it
    /// outranks a range; a pin the manifest has SINCE excluded does not, because it has
    /// been overruled by the thing it derives from.
    #[test]
    fn a_pin_outranks_a_range_unless_the_manifest_excluded_it() {
        assert_eq!(
            constraint_for(Some("0.1.0"), Some("^0.1")).as_deref(),
            Some("0.1.0"),
            "the exact pin, not the range around it"
        );
        assert_eq!(
            constraint_for(Some("0.1.0"), None).as_deref(),
            Some("0.1.0"),
            "a pinned script has no manifest, and its sidecar still governs"
        );
        assert_eq!(
            constraint_for(Some("0.1.0"), Some("^0.2")).as_deref(),
            Some("^0.2"),
            "a stale lock loses to the declaration it derives from"
        );
        assert_eq!(
            constraint_for(None, Some("^0.2")).as_deref(),
            Some("^0.2"),
            "nothing pinned yet — the manifest decides"
        );
        assert_eq!(
            constraint_for(None, None),
            None,
            "nothing declared at all is the bare script: the newest release"
        );
    }

    /// loft#1849 — a `use` inside a dependency is bound by the range that dependency names
    /// as well as by the root's declaration and the lock.  Each cell answers a constraint
    /// `registry_index::satisfies` reads; the checks after the table read it the way the
    /// resolver does.
    #[test]
    fn a_nested_use_is_bound_by_the_declaring_packages_range_too() {
        let cell = |p: Option<&str>, r: Option<&str>, d: Option<&str>| use_constraint(p, r, d);
        assert_eq!(
            cell(None, None, Some(">=0.9.6")).as_deref(),
            Some(">=0.9.6"),
            "root says nothing (a path dep): the dependency's range binds"
        );
        assert_eq!(
            cell(None, Some(">=0.9.0"), Some(">=0.9.6")).as_deref(),
            Some(">=0.9.0, >=0.9.6"),
            "both ranges at once"
        );
        assert_eq!(
            cell(None, Some(">=0.9.6"), Some(">=0.9.6")).as_deref(),
            Some(">=0.9.6"),
            "one range named twice is one range"
        );
        assert_eq!(
            cell(Some("0.9.7"), None, Some(">=0.9.6")).as_deref(),
            Some("0.9.7"),
            "a pin that satisfies the range stands alone"
        );
        assert_eq!(
            cell(None, None, None),
            None,
            "nothing declared anywhere: the newest release"
        );
        assert_eq!(
            cell(Some("0.9.4"), None, None).as_deref(),
            Some("0.9.4"),
            "a pin with nothing to answer to"
        );
        // The joined form excludes exactly what each half excludes.
        let both = cell(None, Some(">=0.9.0"), Some("<0.9.5")).unwrap();
        assert!(
            crate::registry_index::satisfies("0.9.4", &both),
            "inside both"
        );
        assert!(
            !crate::registry_index::satisfies("0.9.5", &both),
            "outside the dependency's half"
        );
        assert!(
            !crate::registry_index::satisfies("0.8.0", &both),
            "outside the root's half"
        );
        let unmet = cell(None, None, Some(">=9.9.9")).unwrap();
        assert!(
            !crate::registry_index::satisfies("0.9.4", &unmet),
            "an unsatisfiable floor admits no release"
        );
    }

    /// @PLN143 — the posture of the `use` path, per scope: what it reads, what it may
    /// write, and the signature it never waives.
    #[test]
    fn the_options_a_use_driven_install_runs_with() {
        use crate::resolution_scope::ResolutionScope;
        let sidecar = PathBuf::from("/scripts/s.loft.lock");
        let pinned = options_for_use(
            &ResolutionScope::PinnedScript(sidecar.clone()),
            false,
            false,
        );
        assert_eq!(
            (pinned.lock_path.as_ref(), pinned.skip_lockfile),
            (Some(&sidecar), true),
            "a sidecar governs the install and is not amended by it"
        );

        let root = PathBuf::from("/proj");
        let package = options_for_use(&ResolutionScope::Package(root.clone()), false, false);
        assert_eq!(
            (package.lock_path.as_ref(), package.skip_lockfile),
            (Some(&root.join("loft.lock")), false),
            "a package reads and records the lock beside its manifest"
        );

        let bare = options_for_use(&ResolutionScope::Bare, false, false);
        assert_eq!(
            (bare.lock_path.as_ref(), bare.skip_lockfile),
            (None, true),
            "nothing declared: bound by nothing, and it declares nothing in return"
        );

        let cached = options_for_use(&ResolutionScope::Package(root), true, false);
        assert_eq!(
            (cached.lock_path.as_ref(), cached.skip_lockfile),
            (None, true),
            "a dep resolved inside the cache has no consumer project on either side"
        );

        for o in [&pinned, &package, &bare, &cached] {
            assert!(
                !o.allow_unsigned,
                "the `use` path never waives the index signature (@PLN143 arc A)"
            );
            assert!(!o.allow_prerelease, "a `use` takes releases");
        }
        assert!(options_for_use(&ResolutionScope::Bare, false, true).offline);
    }
}
