// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I77 — Registry / manifest / lockfile resolution

// Included by BOTH the library crate (where install.rs + the search/info
// CLI subcommands use the full API) AND the binary crate (where
// parser/mod.rs::probe_registry_installed routes through lockfile only).
// `allow(dead_code)` silences the binary's view; the lib uses every
// symbol so the attribute is a no-op there.
#![allow(dead_code)]

//! Parsed `registry.json` (the JSON-format file-based registry index
//! described in [PKG_REGISTRY.md](../doc/claude/PKG_REGISTRY.md)).
//!
//! PKG.REG R4 scaffolding.  This module owns:
//!
//! - Schema typestate (`RegistryIndex`, `Package`, `Version`).
//! - Index parsing from JSON via `crate::json::parse`.
//! - Version-constraint resolution (`find_best_version`).
//! - Local cache paths (`cache_dir`, `index_paths`, `extract_dir`).
//! - HTTPS fetcher for the index + the per-tarball download (uses
//!   `ureq`, gated on the `registry` feature).
//!
//! What it does NOT own (R5+):
//!
//! - Driving the install flow (`loft install <name>` → calls into
//!   this module then writes `loft.lock`).
//! - Transitive resolution.
//! - The `loft.lock` reader/writer (lives in `crate::lockfile`).
//! - Signature verification of the index (lives in
//!   `crate::registry_signing`).

#![cfg(feature = "registry")]

// The HTTP GET primitive lives in `net`, the runtime's fetch layer; these are the paths
// the registry names.
pub(crate) use crate::net::http_get_bytes;
#[cfg(test)]
use crate::net::read_capped;
use crate::net::{CONNECT_BOUND, DOWNLOAD_BOUND, Miss, http_get_within};
pub use crate::net::{DEFAULT_MAX_DOWNLOAD, max_download_bytes};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::file_access;
use crate::json::{Parsed, parse as parse_json};

// ── Schema ────────────────────────────────────────────────────────

/// Parsed `registry.json`.
#[derive(Debug, Clone)]
pub struct RegistryIndex {
    pub schema_version: u32,
    pub updated: String,
    pub packages: BTreeMap<String, Package>,
    /// Packages this index carries that could not be parsed, one message each.
    /// They are SKIPPED rather than fatal (see [`parse_index`]); a caller that
    /// must be strict — a publishing check, which should refuse to sign a
    /// malformed index — reads this and fails on a non-empty list.
    pub skipped: Vec<String>,
}

impl RegistryIndex {
    /// The artifact the running loft's release built for `package` at `version`
    /// on `triple`, from that release's row of the `loft` package.
    #[must_use]
    pub fn release_artifact(
        &self,
        package: &str,
        version: &str,
        triple: &str,
    ) -> Option<&BinaryEntry> {
        self.packages
            .get("loft")?
            .versions
            .get(crate::manifest::LOFT_RUNNING_VERSION)?
            .artifacts
            .get(&format!("{package}@{version}"))?
            .get(triple)
    }
}

#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    pub description: Option<String>,
    pub homepage: Option<String>,
    pub categories: Vec<String>,
    pub yanked: Vec<String>,
    pub versions: BTreeMap<String, Version>,
}

#[derive(Debug, Clone)]
pub struct Version {
    pub semver: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub loft: String,
    /// The oldest release of this package that THIS version is still a drop-in
    /// for — mirrored from its `loft.toml` at publish time so a resolver can
    /// read a release's promise without downloading and unpacking its tarball.
    ///
    /// `None` for versions published before the compatibility contract existed,
    /// and that absence is load-bearing: a version that declares nothing has
    /// promised nothing, so resolution must treat it exactly as it did before.
    /// Design: `doc/claude/plans/library-compat-contract/README.md`.
    pub api_compatible_with: Option<String>,
    /// The oldest release whose stored / wire data this version still reads.
    /// Recorded for a consumer to read; resolution does not act on it, because
    /// a data break is not fixed by choosing a different version — the old data
    /// still needs migrating either way.
    pub data_compatible_with: Option<String>,
    /// Why this release is DEPRECATED — `None` when it is not.  A deprecated release is held
    /// (an exact pin or a lock still resolves it, and it stays downloadable) but no range
    /// lands on it, as a yanked one: this loft cannot build it, a native part in Rust being
    /// the first reason (`scripts/registry_deprecate.py` writes it; PKG_REGISTRY.md §
    /// Deprecation).
    pub deprecated: Option<String>,
    pub deps: BTreeMap<String, String>,
    /// Schema slot — resolver-side support deferred.
    pub conflicts: Vec<String>,
    /// Schema slot — resolver-side support deferred.
    pub replaces: Vec<String>,
    /// Schema slot — resolver-side support deferred.
    pub provides: Vec<String>,
    /// Tier-1 lazy-load triggers — text-method names as `"name:receiver"`
    /// (e.g. `"matches:text"`), derived from the package source at publish time
    /// so a CONSUMER's resolver can map `obj.method()` to this package without
    /// having the source, and the declared builders as `"name:fn"` (`"set:fn"`),
    /// so a bare `set(…)` can.  Produced by `crate::triggers::derive_triggers`.
    pub triggers: Vec<String>,
    /// On the `loft` toolchain's row: its release builds by triple (`self_update`).  A library's
    /// row carries none — a package's own prebuilt native library is not fetched.
    pub binaries: BTreeMap<String, BinaryEntry>,
    /// On a `loft` release's row only: the library artifacts that release built, by
    /// `<package>@<version>` and then by triple.  An auto-compiled artifact is a function
    /// of the loft that built it, so it lives with that loft's release, and every release
    /// carries its own.
    pub artifacts: BTreeMap<String, BTreeMap<String, BinaryEntry>>,
    /// Function-level API surface — one `ApiItem` (signature + one-line doc) per
    /// `pub` item, derived from THIS version's source at publish time (the same
    /// `parse_pkg_api` extractor `loft api` uses) so `loft search` can answer a
    /// consumer's *"is there a function that does X, and how do I call it?"*
    /// against the callable surface WITHOUT the source.  Optional + per-`Version`
    /// (an old pin still describes the functions it actually shipped); the
    /// registry CI re-derives it from source so it cannot drift.  Empty when omitted.
    pub api: Vec<ApiItem>,
    pub prerelease: bool,
    pub published: String,
}

#[derive(Debug, Clone)]
pub struct BinaryEntry {
    pub url: String,
    pub sha256: String,
    /// The `loft-ffi` fingerprint (`cache::loft_ffi_fingerprint`) this prebuilt cdylib
    /// was built against.  `loft install` downloads the binary only when it equals the
    /// host loft's fp (a cdylib built against a different loft-ffi ABI is incompatible) —
    /// pre-validation BEFORE the download.  Stored as a string in the index to avoid u64
    /// JSON precision loss.  `None` (absent) → skip the prebuilt, fall to source build.
    pub loft_ffi_fp: Option<u64>,
    /// Sha256 of the bundle's `SHA256SUMS`, so an INSTALLED tree can be checked against
    /// the signed index.
    ///
    /// `sha256` above covers the zip, which is verifiable exactly once: at download.
    /// What a user then runs is an unpacked directory, and its manifest ships inside
    /// the bundle it describes — so on its own it proves the installation is undamaged
    /// and cannot prove it is ours.  Naming the manifest's digest here anchors the
    /// whole installation (the binary, and the `default/*.loft` that actually get
    /// loaded) to the one signature we publish, through the one manifest.
    ///
    /// `None` when omitted, and that absence is load-bearing: it means "not anchored",
    /// which `verify-self` reports rather than treating as a pass.
    pub manifest_sha256: Option<String>,
    /// For a library's AUTO-compiled artifact (a release's `artifacts`): the
    /// `cache::loft_exe_identity` of the loft that built it (a string in the index, as
    /// `loft_ffi_fp`), and its full stem (`native_artifact::cached_or_build_shared_cdylib`'s name
    /// for it).  Such an artifact runs only in that same loft, which then adopts it under that
    /// name with no `rustc`.  `None` for a hand-written native crate's binary, which
    /// `loft_ffi_fp` gates.
    pub loft_exe_id: Option<u64>,
    pub stem: Option<String>,
}

/// One function-level API entry: a `pub` item's signature plus a one-line doc
/// summary.  The full multi-line doc stays available via `loft api <pkg>`; only
/// this summary lives in the index, keeping it lean.
#[derive(Debug, Clone)]
pub struct ApiItem {
    pub sig: String,
    pub doc: String,
}

// ── Parsing ───────────────────────────────────────────────────────

/// Parse a `registry.json` document into the strongly-typed schema.
///
/// # Errors
///
/// Returns a `String` error on malformed JSON, unsupported
/// schema_version, or missing required fields.  Schema-violation
/// errors are explicit ("missing `<field>` for package X version Y")
/// rather than generic parse errors, because publishers debugging a
/// rejected PR need to know exactly which line to fix.
pub fn parse_index(content: &str) -> Result<RegistryIndex, String> {
    let parsed = parse_json(content).map_err(|e| format!("JSON parse error: {e:?}"))?;
    let Parsed::Object(root) = parsed else {
        return Err("registry.json: top-level must be an object".to_string());
    };
    let mut schema_version: Option<u32> = None;
    let mut updated: Option<String> = None;
    let mut packages: BTreeMap<String, Package> = BTreeMap::new();
    let mut skipped: Vec<String> = Vec::new();
    for (k, _, v) in &root {
        match k.as_str() {
            "schema_version" => {
                if let Some(n) = v.as_i64() {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    {
                        schema_version = Some(n as u32);
                    }
                }
            }
            "updated" => {
                if let Parsed::Str(s) = v {
                    updated = Some(s.clone());
                }
            }
            "packages" => {
                if let Parsed::Object(pkgs) = v {
                    for (pname, _, pval) in pkgs {
                        // SKIP a package that does not parse; do not reject the index.
                        // One index serves every client, so a publish mistake in one
                        // entry must cost only that entry rather than preventing healthy
                        // packages beside it from resolving.
                        //
                        // Sound because `install::verify_or_explain` verifies the
                        // signature over the raw document ahead of parsing: skipping acts
                        // on already-authenticated data and admits nothing an attacker
                        // controls.
                        match parse_package(pname, pval) {
                            Ok(pkg) => {
                                packages.insert(pname.clone(), pkg);
                            }
                            Err(e) => skipped.push(e),
                        }
                    }
                }
            }
            _ => {
                // Forward-compat: silently ignore unknown top-level keys.
            }
        }
    }
    let schema_version =
        schema_version.ok_or_else(|| "registry.json: missing `schema_version`".to_string())?;
    if schema_version != 1 {
        return Err(format!(
            "registry.json: schema_version {schema_version} unsupported — upgrade loft"
        ));
    }
    // Loud, not silent: a skipped package is a publishing bug, and the reader who
    // can act on it is whoever notices their package missing.  Summarised in one
    // line so a broken index cannot spam every command.
    if !skipped.is_empty() {
        eprintln!(
            "loft: registry index — {} package(s) skipped as unreadable: {}",
            skipped.len(),
            skipped.join("; ")
        );
    }
    Ok(RegistryIndex {
        schema_version,
        updated: updated.unwrap_or_default(),
        packages,
        skipped,
    })
}

fn parse_package(name: &str, val: &Parsed) -> Result<Package, String> {
    let Parsed::Object(fields) = val else {
        return Err(format!("package `{name}`: expected object"));
    };
    let mut pkg = Package {
        name: name.to_string(),
        description: None,
        homepage: None,
        categories: Vec::new(),
        yanked: Vec::new(),
        versions: BTreeMap::new(),
    };
    for (k, _, v) in fields {
        match k.as_str() {
            "description" => {
                if let Parsed::Str(s) = v {
                    pkg.description = Some(s.clone());
                }
            }
            "homepage" => {
                if let Parsed::Str(s) = v {
                    pkg.homepage = Some(s.clone());
                }
            }
            "categories" => {
                if let Parsed::Array(arr) = v {
                    pkg.categories = arr
                        .iter()
                        .filter_map(|p| match p {
                            Parsed::Str(s) => Some(s.clone()),
                            _ => None,
                        })
                        .collect();
                }
            }
            "yanked" => {
                if let Parsed::Array(arr) = v {
                    pkg.yanked = arr
                        .iter()
                        .filter_map(|p| match p {
                            Parsed::Str(s) => Some(s.clone()),
                            _ => None,
                        })
                        .collect();
                }
            }
            "versions" => {
                if let Parsed::Object(vmap) = v {
                    for (semver, _, vval) in vmap {
                        let ver = parse_version(name, semver, vval)?;
                        pkg.versions.insert(semver.clone(), ver);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(pkg)
}

#[expect(clippy::too_many_lines, reason = "inherited")]
fn parse_version(pkg_name: &str, semver: &str, val: &Parsed) -> Result<Version, String> {
    let Parsed::Object(fields) = val else {
        return Err(format!(
            "package `{pkg_name}` version `{semver}`: expected object"
        ));
    };
    let mut url: Option<String> = None;
    let mut sha256: Option<String> = None;
    let mut size: Option<u64> = None;
    let mut loft: Option<String> = None;
    let mut api_compatible_with: Option<String> = None;
    let mut data_compatible_with: Option<String> = None;
    let mut deprecated: Option<String> = None;
    let mut deps: BTreeMap<String, String> = BTreeMap::new();
    let mut conflicts: Vec<String> = Vec::new();
    let mut replaces: Vec<String> = Vec::new();
    let mut provides: Vec<String> = Vec::new();
    let mut triggers: Vec<String> = Vec::new();
    let mut binaries: BTreeMap<String, BinaryEntry> = BTreeMap::new();
    let mut artifacts: BTreeMap<String, BTreeMap<String, BinaryEntry>> = BTreeMap::new();
    let mut api: Vec<ApiItem> = Vec::new();
    let mut prerelease = false;
    let mut published: Option<String> = None;
    for (k, _, v) in fields {
        match (k.as_str(), v) {
            ("url", Parsed::Str(s)) => url = Some(s.clone()),
            ("sha256", Parsed::Str(s)) => sha256 = Some(s.clone()),
            ("size", num) => {
                // Accept an integer-shaped size (`Parsed::Int` or integral `Parsed::Number`).
                if let Some(n) = num.as_i64() {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    {
                        size = Some(n as u64);
                    }
                }
            }
            ("loft", Parsed::Str(s)) => loft = Some(s.clone()),
            ("api_compatible_with", Parsed::Str(s)) => api_compatible_with = Some(s.clone()),
            ("data_compatible_with", Parsed::Str(s)) => data_compatible_with = Some(s.clone()),
            ("deprecated", Parsed::Str(s)) => deprecated = Some(s.clone()),
            ("deps", Parsed::Object(dmap)) => {
                for (dname, _, dval) in dmap {
                    if let Parsed::Str(s) = dval {
                        deps.insert(dname.clone(), s.clone());
                    }
                }
            }
            ("conflicts", Parsed::Array(a)) => {
                conflicts = a
                    .iter()
                    .filter_map(|p| match p {
                        Parsed::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
            }
            ("replaces", Parsed::Array(a)) => {
                replaces = a
                    .iter()
                    .filter_map(|p| match p {
                        Parsed::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
            }
            ("provides", Parsed::Array(a)) => {
                provides = a
                    .iter()
                    .filter_map(|p| match p {
                        Parsed::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
            }
            ("triggers", Parsed::Array(a)) => {
                triggers = a
                    .iter()
                    .filter_map(|p| match p {
                        Parsed::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
            }
            ("binaries", Parsed::Object(bmap)) => binaries = parse_binaries(bmap),
            ("artifacts", Parsed::Object(amap)) => {
                for (key, _, aval) in amap {
                    if let Parsed::Object(bmap) = aval {
                        artifacts.insert(key.clone(), parse_binaries(bmap));
                    }
                }
            }
            ("api", Parsed::Array(a)) => {
                for item in a {
                    if let Parsed::Object(ifields) = item {
                        let mut sig: Option<String> = None;
                        let mut doc = String::new();
                        for (ik, _, iv) in ifields {
                            match (ik.as_str(), iv) {
                                ("sig", Parsed::Str(s)) => sig = Some(s.clone()),
                                ("doc", Parsed::Str(s)) => doc.clone_from(s),
                                _ => {}
                            }
                        }
                        if let Some(sig) = sig {
                            api.push(ApiItem { sig, doc });
                        }
                    }
                }
            }
            ("prerelease", Parsed::Bool(b)) => prerelease = *b,
            ("published", Parsed::Str(s)) => published = Some(s.clone()),
            _ => {}
        }
    }
    let url =
        url.ok_or_else(|| format!("package `{pkg_name}` version `{semver}`: missing `url`"))?;
    let sha256 = sha256
        .ok_or_else(|| format!("package `{pkg_name}` version `{semver}`: missing `sha256`"))?;
    let size =
        size.ok_or_else(|| format!("package `{pkg_name}` version `{semver}`: missing `size`"))?;
    let loft =
        loft.ok_or_else(|| format!("package `{pkg_name}` version `{semver}`: missing `loft`"))?;
    let published = published
        .ok_or_else(|| format!("package `{pkg_name}` version `{semver}`: missing `published`"))?;
    Ok(Version {
        semver: semver.to_string(),
        url,
        sha256,
        size,
        loft,
        api_compatible_with,
        data_compatible_with,
        deprecated,
        deps,
        conflicts,
        replaces,
        provides,
        triggers,
        binaries,
        artifacts,
        api,
        prerelease,
        published,
    })
}

/// A `binaries` object: one entry per triple, each with a `url` and a `sha256`.
fn parse_binaries(bmap: &[(String, usize, Parsed)]) -> BTreeMap<String, BinaryEntry> {
    let mut binaries = BTreeMap::new();
    for (triple, _, bval) in bmap {
        if let Parsed::Object(bfields) = bval {
            let mut burl: Option<String> = None;
            let mut bsha: Option<String> = None;
            let mut bfp: Option<u64> = None;
            let mut bmanifest: Option<String> = None;
            let mut bexe: Option<u64> = None;
            let mut bstem: Option<String> = None;
            for (bk, _, bv) in bfields {
                match (bk.as_str(), bv) {
                    ("url", Parsed::Str(s)) => burl = Some(s.clone()),
                    ("sha256", Parsed::Str(s)) => bsha = Some(s.clone()),
                    // Fingerprint stored as a string to preserve u64 precision.
                    ("loft_ffi_fp", Parsed::Str(s)) => bfp = s.parse().ok(),
                    ("manifest_sha256", Parsed::Str(s)) => bmanifest = Some(s.clone()),
                    ("loft_exe_id", Parsed::Str(s)) => bexe = s.parse().ok(),
                    ("stem", Parsed::Str(s)) => bstem = Some(s.clone()),
                    _ => {}
                }
            }
            if let (Some(u), Some(s)) = (burl, bsha) {
                binaries.insert(
                    triple.clone(),
                    BinaryEntry {
                        url: u,
                        sha256: s,
                        loft_ffi_fp: bfp,
                        manifest_sha256: bmanifest,
                        loft_exe_id: bexe,
                        stem: bstem,
                    },
                );
            }
        }
    }
    binaries
}

// ── Version resolution ────────────────────────────────────────────

/// Does `constraint` name ONE release?  Both spellings [`satisfies`] reads that way: the bare
/// `0.9.3` a lockfile and `pkg@0.9.3` write, and the `=0.9.3` a manifest writes.  The two
/// sites that ask were reading only the bare one, so a manifest's exact pin was filtered by
/// what the lock held — "no version satisfies `=0.9.3`" beside a list naming 0.9.3 — and a
/// yanked version it named was skipped.
#[must_use]
pub fn is_exact_pin(constraint: &str) -> bool {
    let c = constraint.trim();
    c.strip_prefix('=')
        .unwrap_or(c)
        .trim_start()
        .starts_with(|c: char| c.is_ascii_digit())
}

/// Find the best version of `pkg` matching `constraint`.  Skips
/// yanked versions and (unless `allow_prerelease`) prereleases.
///
/// Constraint shorthand:
/// - exact:  `"0.1.0"`        — only `0.1.0`, **and a yanked version still resolves**.
/// - caret:  `"^0.1.0"`       — `>=0.1.0, <0.2.0` (cargo / npm shape).
/// - tilde:  `"~0.1.0"`       — `>=0.1.0, <0.2.0` (loosened to match
///   cargo's tilde for 0.x).
/// - range:  `">=0.1, <0.3"`  — comma-separated bounds.
/// - any:    `"*"` or empty   — any non-yanked, non-prerelease.
///
/// Picks the **highest** satisfying version.
///
/// **Yanking discourages a version; it does not withdraw one.** `PKG_REGISTRY.md` keeps a
/// yanked version listed precisely so a `loft.lock` pinned to it still resolves, and skipping
/// it on an EXACT pin broke that promise — `loft install glb@0.1.1` refused a version the
/// index plainly carries, which is the same retention failure `web 0.2.2` suffered one layer
/// down. A range or `*` still skips yanked, so nothing new ever picks one up by accident.
/// Does `ver`'s `loft` floor admit the running loft?  The same test the loader makes
/// (`manifest::check_version`, as `loft_floor_holds` and [`newest_cached_loadable_satisfying`]
/// do), so resolution never picks a release the load would then refuse (loft#1890).  A
/// version with no floor, or one whose floor cannot be read, is judged by the loader as it
/// always was: an unreadable floor is not satisfied, so it is skipped here too.
#[must_use]
pub fn floor_admits(ver: &Version) -> bool {
    ver.loft.is_empty()
        || crate::manifest::check_version(&ver.loft, crate::manifest::LOFT_RUNNING_VERSION)
            == crate::manifest::VersionCheck::Satisfied
}

#[must_use]
pub fn find_best_version<'a>(
    pkg: &'a Package,
    constraint: &str,
    allow_prerelease: bool,
) -> Option<&'a Version> {
    best_version(pkg, constraint, allow_prerelease, true, &|_| true)
}

/// [`find_best_version`] for a package that joins a set already chosen: the newest release
/// whose dependencies accept the versions the set keeps (`kept(dep)` names one).  A newer
/// release passed over for that is in [`Resolution::dragging`].  Where none fits, `best` is the
/// newest release and stands in `dragging` itself, with the dependency it moves.  An exact pin
/// names its release and is not filtered.
#[must_use]
pub fn find_beside_kept<'a>(
    pkg: &'a Package,
    constraint: &str,
    allow_prerelease: bool,
    kept: &dyn Fn(&str) -> Option<String>,
) -> Resolution<'a> {
    let newest = find_best_version(pkg, constraint, allow_prerelease);
    let mut dragging = Vec::new();
    let mut best = newest;
    if !is_exact_pin(constraint)
        && let Some(n) = newest
        && let Some((dep, range)) = dragged(n, kept)
    {
        dragging.push((n, dep, range));
        best = best_version(pkg, constraint, allow_prerelease, true, &|v| {
            dragged(v, kept).is_none()
        })
        .or(newest);
    }
    Resolution {
        best,
        withheld: Vec::new(),
        dragging,
    }
}

/// The first dependency of `ver` whose range excludes the version kept for it, with the range.
fn dragged(ver: &Version, kept: &dyn Fn(&str) -> Option<String>) -> Option<(String, String)> {
    ver.deps
        .iter()
        .find(|(dep, range)| kept(dep).is_some_and(|k| !satisfies(&k, range)))
        .map(|(dep, range)| (dep.clone(), range.clone()))
}

/// The newest release of the TOOLCHAIN package, by the same yanked and prerelease rules as
/// [`find_best_version`] but with no `loft` floor: a loft release's floor names the loft IT
/// needs, and the self-updater exists to fetch exactly a release the running loft is older
/// than — a floor filter there would hide every update from the loft that needs it.  A refused
/// range asks it too, for the release only its floor held back.
#[must_use]
pub fn find_newest_release<'a>(
    pkg: &'a Package,
    constraint: &str,
    allow_prerelease: bool,
) -> Option<&'a Version> {
    best_version(pkg, constraint, allow_prerelease, false, &|_| true)
}

fn best_version<'a>(
    pkg: &'a Package,
    constraint: &str,
    allow_prerelease: bool,
    floors: bool,
    fits: &dyn Fn(&Version) -> bool,
) -> Option<&'a Version> {
    let yanked: std::collections::HashSet<&str> = pkg.yanked.iter().map(String::as_str).collect();
    // An exact pin names one release and is what a lockfile records; anything else is the
    // resolver choosing on the consumer's behalf, where a yanked version must stay excluded.
    let exact_pin = is_exact_pin(constraint);
    let mut best: Option<&Version> = None;
    for ver in pkg.versions.values() {
        // A deprecated release is held like a yanked one: an exact pin still names it.
        if (yanked.contains(ver.semver.as_str()) || ver.deprecated.is_some()) && !exact_pin {
            continue;
        }
        if ver.prerelease && !allow_prerelease {
            continue;
        }
        if !satisfies(&ver.semver, constraint) {
            continue;
        }
        // A release this loft cannot load is not a candidate — the newest one it CAN load is
        // (PACKAGES.md § The `loft` floor).  An exact pin still names its release: the load then
        // says why it refuses, as it does for a yanked pin's retention.
        if (floors && !exact_pin && !floor_admits(ver)) || !fits(ver) {
            continue;
        }
        if best
            .is_none_or(|b| compare_semver(&ver.semver, &b.semver) == std::cmp::Ordering::Greater)
        {
            best = Some(ver);
        }
    }
    best
}

/// What resolution chose for a consumer that already holds a version, and what
/// it deliberately did not choose.
///
/// `withheld` is the reason this is a struct rather than an `Option<&Version>`:
/// a resolver that silently stops at an older release teaches the consumer that
/// no upgrade exists. The whole point of a DECLARED break is that someone gets
/// told about it.
#[derive(Debug)]
pub struct Resolution<'a> {
    /// Highest satisfying version that is safe for what the consumer holds.
    pub best: Option<&'a Version>,
    /// Higher satisfying versions passed over because they declare a break past
    /// the held version, newest first.
    pub withheld: Vec<&'a Version>,
    /// Higher drop-ins passed over because a dependency of theirs needs a release past the
    /// one the resolution keeps for it — `(version, dependency, its range)`, newest first.
    /// Such a release declares no break of its own, but it would drag the consumer across
    /// its dependency's (loft#2836).
    pub dragging: Vec<(&'a Version, String, String)>,
}

/// Resolve for a consumer that already holds `held`: the highest satisfying
/// version that still declares itself a drop-in for what they have.
///
/// A candidate `R` saying `api_compatible_with = F` promises it replaces
/// anything from `F` onward, so it is safe for a consumer on `held` exactly
/// when `F <= held`. Above that, `R` has declared it will break them, and the
/// registry keeps `held`'s neighbours installable precisely so they can stay.
///
/// Three cases mean "unconstrained", and all three are deliberate:
///
/// - **`held` is `None`** (a fresh install) — there is nothing to be a drop-in
///   *for*. Constraining here would resolve a first-time user to an ancient
///   release because the library broke compatibility three versions ago, which
///   is backwards: they have no old call sites to protect.
/// - **the candidate declares no floor** — it has promised nothing, so nothing
///   is enforced. This is what keeps the change inert for every version
///   published before the contract existed.
/// - **`constraint` is an exact pin** — it names ONE release, so the caller has
///   already chosen. Filtering it would report "no version satisfies the
///   constraint" for a version that plainly exists, which reads as a broken
///   registry rather than the deliberate step across a break that it is.
/// - **`constraint` excludes `held`** — a floor raised past what the lock holds
///   (`>=0.1.3` over a held 0.1.0) says the same thing as a pin: the consumer
///   has already moved. Withholding would leave the lock on a release the
///   manifest itself refuses, with no way through but editing the lock by hand.
#[must_use]
pub fn find_compatible_version<'a>(
    pkg: &'a Package,
    constraint: &str,
    allow_prerelease: bool,
    held: Option<&str>,
) -> Resolution<'a> {
    find_compatible_version_kept(pkg, constraint, allow_prerelease, held, &|_| None)
}

/// [`find_compatible_version`] where the resolution keeps a version for some of the
/// candidate's dependencies: `kept(dep)` names it.  A drop-in is safe only when each of its
/// dependencies accepts the version kept for it: one whose range excludes it would drag that
/// dependency across a break the resolution withheld, and the set would not load (loft#2836:
/// `gpu_host` 0.1.2 needs `gpu >=0.5.0` while a lock keeps `gpu` 0.4.3).  It is passed over
/// into [`Resolution::dragging`].
#[must_use]
pub fn find_compatible_version_kept<'a>(
    pkg: &'a Package,
    constraint: &str,
    allow_prerelease: bool,
    held: Option<&str>,
    kept: &dyn Fn(&str) -> Option<String>,
) -> Resolution<'a> {
    drop_in(pkg, constraint, allow_prerelease, held, held, kept)
}

/// [`find_compatible_version_kept`] with the two things `held` says kept apart: `held` is the
/// version a release must be a drop-in for, and `locked` the one a lock names.  A deprecated
/// release is kept for the lock alone: a range's lower bound is a version to be a drop-in for
/// and no holder, even where a release carries that very number (loft#3023).
fn drop_in<'a>(
    pkg: &'a Package,
    constraint: &str,
    allow_prerelease: bool,
    held: Option<&str>,
    locked: Option<&str>,
    kept: &dyn Fn(&str) -> Option<String>,
) -> Resolution<'a> {
    let exact_pin = is_exact_pin(constraint);
    let Some(held) = held.filter(|h| !exact_pin && satisfies(h, constraint)) else {
        return Resolution {
            best: find_best_version(pkg, constraint, allow_prerelease),
            withheld: Vec::new(),
            dragging: Vec::new(),
        };
    };
    let yanked: std::collections::HashSet<&str> = pkg.yanked.iter().map(String::as_str).collect();
    let mut safe: Option<&Version> = None;
    let mut withheld: Vec<&Version> = Vec::new();
    let mut dragging: Vec<(&Version, String, String)> = Vec::new();
    for ver in pkg.versions.values() {
        // A deprecated release is held for the lock that names it (PKG_REGISTRY.md §
        // Deprecation): the consumer keeps it, and the install's note names the reason and
        // the newest release.  No other holder's range lands on it.
        if yanked.contains(ver.semver.as_str())
            || (ver.deprecated.is_some() && locked != Some(ver.semver.as_str()))
            || (ver.prerelease && !allow_prerelease)
            || !satisfies(&ver.semver, constraint)
            || !floor_admits(ver)
        {
            continue;
        }
        // A floor above what the consumer holds is a declared break.  Only
        // count it as withheld when it is a version they would otherwise move
        // UP to — a lower release they were never going to take is not news.
        let breaks = ver
            .api_compatible_with
            .as_deref()
            .is_some_and(|floor| compare_semver(floor, held) == std::cmp::Ordering::Greater);
        if breaks {
            if compare_semver(&ver.semver, held) == std::cmp::Ordering::Greater {
                withheld.push(ver);
            }
            continue;
        }
        if let Some((dep, range)) = dragged(ver, kept) {
            if compare_semver(&ver.semver, held) == std::cmp::Ordering::Greater {
                dragging.push((ver, dep, range));
            }
            continue;
        }
        if safe
            .is_none_or(|b| compare_semver(&ver.semver, &b.semver) == std::cmp::Ordering::Greater)
        {
            safe = Some(ver);
        }
    }
    withheld.sort_by(|a, b| compare_semver(&b.semver, &a.semver));
    dragging.sort_by(|a, b| compare_semver(&b.0.semver, &a.0.semver));
    Resolution {
        best: safe,
        withheld,
        dragging,
    }
}

/// The release a library's dependency range was built against: the lower bound of
/// `constraint` (`>=0.9.0` → `0.9.0`, `^0.9` → `0.9.0`, the same for `~`), `None` for an
/// exact pin, `*` or a range with no lower bound.  A published library's floor is the API it
/// compiled against, so [`find_in_api_line`] keeps it there (the soft freeze's registry rule:
/// a dependant never receives a release that declared a break past its floor).
#[must_use]
pub fn api_line_floor(constraint: &str) -> Option<String> {
    if is_exact_pin(constraint) {
        return None;
    }
    constraint.split(',').map(str::trim).find_map(|part| {
        let rest = part
            .strip_prefix(">=")
            .or_else(|| part.strip_prefix('^'))
            .or_else(|| part.strip_prefix('~'))?
            .trim();
        let parts: Vec<&str> = rest.split('.').collect();
        (!parts.is_empty() && parts.iter().all(|p| p.parse::<u32>().is_ok())).then(|| {
            let n = |i: usize| parts.get(i).copied().unwrap_or("0");
            format!("{}.{}.{}", n(0), n(1), n(2))
        })
    })
}

/// The release a published library's dependency resolves to: the newest that satisfies
/// `constraint` and stays in the API line of `line` — no release whose `api_compatible_with`
/// is past it ([`find_compatible_version`] with `line` as the held version).  Where nothing in
/// the line remains (every such release yanked or deprecated, or none published), it is the newest
/// that satisfies `constraint`, as before the rule: the rule moves which release a range lands on,
/// and never refuses a range that resolved.  A release in the line whose own dependency needs
/// a release past the one the resolution keeps for it (`kept`) is passed over into
/// [`Resolution::dragging`], as [`find_compatible_version_kept`] passes it over (@C166: the
/// line keeps a library that still asks for an older base WORKING — `graphics` 0.15.0 keeps
/// `gpu` 0.5.0, so it takes the `gpu_gl` that builds against 0.5.0, not the 0.3.9 that needs
/// 0.6.0).
#[must_use]
pub fn find_in_api_line<'a>(
    pkg: &'a Package,
    constraint: &str,
    allow_prerelease: bool,
    line: Option<&str>,
    kept: &dyn Fn(&str) -> Option<String>,
) -> Resolution<'a> {
    let in_line = line.map(|l| drop_in(pkg, constraint, allow_prerelease, Some(l), None, kept));
    match in_line {
        Some(r) if r.best.is_some() => Resolution {
            best: r.best,
            withheld: Vec::new(),
            dragging: r.dragging,
        },
        _ => Resolution {
            best: find_best_version(pkg, constraint, allow_prerelease),
            withheld: Vec::new(),
            dragging: Vec::new(),
        },
    }
}

/// Is `dir` a published release — a package extracted in the registry cache — rather than a
/// project?  Its declared ranges are a library's floors, which [`find_in_api_line`] keeps in
/// their API line; a project's own declarations are the author's choice and are not.
#[must_use]
pub fn is_published_release_dir(dir: &std::path::Path) -> bool {
    let cache = cache_dir();
    let canon = |p: &std::path::Path| {
        crate::file_access::canonical(p).map_or_else(|| p.to_path_buf(), |t| t.os_spelling())
    };
    // Raw and canonical both: a cache reached through a symlink, or a directory not yet
    // created, still compares as the path it is written as.
    dir.starts_with(&cache) || canon(dir).starts_with(canon(&cache))
}

/// Check whether `version` satisfies `constraint`.
#[must_use]
pub fn satisfies(version: &str, constraint: &str) -> bool {
    let c = constraint.trim();
    if c.is_empty() || c == "*" {
        return true;
    }
    // A comma list is every part at once, and it is split FIRST: read after the `^` and `~`
    // tests, `^0.1, <0.1.5` was taken for a caret whose minor part was `1, <0`.
    if c.contains(',') {
        return c.split(',').all(|p| satisfies(version, p.trim()));
    }
    if let Some(rest) = c.strip_prefix('^') {
        let parts: Vec<u32> = rest.split('.').filter_map(|p| p.parse().ok()).collect();
        if parts.len() < 2 {
            return false;
        }
        let lo = format!(
            "{}.{}.{}",
            parts[0],
            parts[1],
            parts.get(2).copied().unwrap_or(0)
        );
        let hi = format!("{}.{}.0", parts[0], parts[1].saturating_add(1));
        return compare_semver(version, &lo) != std::cmp::Ordering::Less
            && compare_semver(version, &hi) == std::cmp::Ordering::Less;
    }
    if let Some(rest) = c.strip_prefix('~') {
        let parts: Vec<u32> = rest.split('.').filter_map(|p| p.parse().ok()).collect();
        if parts.len() < 2 {
            return false;
        }
        let lo = format!(
            "{}.{}.{}",
            parts[0],
            parts[1],
            parts.get(2).copied().unwrap_or(0)
        );
        let hi = format!("{}.{}.0", parts[0], parts[1].saturating_add(1));
        return compare_semver(version, &lo) != std::cmp::Ordering::Less
            && compare_semver(version, &hi) == std::cmp::Ordering::Less;
    }
    if let Some(rest) = c.strip_prefix(">=") {
        return compare_semver(version, rest.trim()) != std::cmp::Ordering::Less;
    }
    if let Some(rest) = c.strip_prefix('>') {
        return compare_semver(version, rest.trim()) == std::cmp::Ordering::Greater;
    }
    if let Some(rest) = c.strip_prefix("<=") {
        return compare_semver(version, rest.trim()) != std::cmp::Ordering::Greater;
    }
    if let Some(rest) = c.strip_prefix('<') {
        return compare_semver(version, rest.trim()) == std::cmp::Ordering::Less;
    }
    if let Some(rest) = c.strip_prefix('=') {
        return version == rest.trim();
    }
    // Bare version → exact match.
    version == c
}

/// Compare two semver strings.  Treats unparseable parts as `0`.
#[must_use]
pub fn compare_semver(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| -> (u32, u32, u32) {
        let mut parts = s.splitn(3, '.');
        let major = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        let minor = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        let patch = parts
            .next()
            .map(|x| x.split('-').next().unwrap_or(x))
            .and_then(|x| x.parse().ok())
            .unwrap_or(0);
        (major, minor, patch)
    };
    parse(a).cmp(&parse(b))
}

// ── Cache + URL helpers ───────────────────────────────────────────

/// Default registry URL.  Overridden by `LOFT_REGISTRY_URL` env var.
pub const DEFAULT_REGISTRY_URL: &str =
    "https://raw.githubusercontent.com/loft-lang/registry/main/index.json";

/// Resolve the registry URL from env or default.
#[must_use]
pub fn registry_url() -> String {
    std::env::var("LOFT_REGISTRY_URL").unwrap_or_else(|_| DEFAULT_REGISTRY_URL.to_string())
}

/// Why no index is read from `url`, or `None`: it names a text list of packages, a format
/// without hashes or signatures that loft does not read.
#[must_use]
pub fn flat_list_refusal(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.to_ascii_lowercase().ends_with(".txt").then(|| {
        format!(
            "LOFT_REGISTRY_URL names a text list, {url}, which loft does not read: it has to \
             name the registry's index.json, with its signature index.json.sig beside it"
        )
    })
}

/// Published packages exporting a FREE function named `name` — the data behind
/// the "you probably meant `pkg::name`" diagnostic.
///
/// Reads the CACHED index only (`~/.loft/registry/index.json`) and never the
/// network: this runs while the compiler is already reporting an error, so it
/// must not stall, and a machine with no cache simply gets no hint.  The index
/// is signature-verified when it is FETCHED; here it is only a source of names
/// for a message, so an unverifiable or malformed cache degrades to silence
/// rather than an error.  Package names are still filtered to the registry's own
/// identifier shape, so nothing from that file can inject text into a
/// diagnostic.
///
/// Methods are deliberately excluded — a `pub fn f(self: T)` is not callable
/// bare, and a published method already resolves without a `use` via the
/// lazy-load triggers (`derive_triggers`).  Only the free-function shape the
/// bare call could actually have meant is offered.
#[must_use]
pub fn packages_exporting_fn(name: &str) -> Vec<String> {
    packages_exporting(name, exports_free_fn)
}

/// The published packages whose newest version declares a TYPE called `name` — a
/// `struct`, `enum`, `type`/`typedef` or `interface` — sorted, deduplicated.  The type
/// half of [`packages_exporting_fn`]: an un-imported `Rect` or `Canvas` said "did you
/// mean 'text'?" or a bare "Undefined type" while the same file's un-imported `canvas(…)`
/// call named its package.
#[must_use]
pub fn packages_exporting_type(name: &str) -> Vec<String> {
    packages_exporting(name, exports_type)
}

/// The names of every package in the index as it lies on this machine; `None` without one.
/// Nothing is fetched.
#[must_use]
pub fn package_names() -> Option<Vec<String>> {
    let index = cached_index(&index_paths().0)?;
    Some(index.packages.keys().cloned().collect())
}

fn packages_exporting(name: &str, declares: fn(&str, &str) -> bool) -> Vec<String> {
    if name.is_empty() {
        return Vec::new();
    }
    let (index_path, _, _) = index_paths();
    let Some(index) = cached_index(&index_path) else {
        return Vec::new();
    };
    let mut hits: Vec<String> = index
        .packages
        .iter()
        .filter(|(pkg, _)| {
            !pkg.is_empty()
                && pkg
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        })
        .filter(|(_, p)| {
            // Newest version wins: an old pin may still list a name the package has
            // since dropped, and suggesting that would send the reader to an API they
            // cannot install today.  Newest by version, not by the map's string order,
            // which puts `0.10.0` before `0.9.4`.
            find_best_version(p, "*", false)
                .is_some_and(|v| v.api.iter().any(|item| declares(&item.sig, name)))
        })
        .map(|(pkg, _)| pkg.clone())
        .collect();
    hits.sort();
    hits.dedup();
    hits
}

type CachedIndexEntry = (
    std::path::PathBuf,
    (u64, u64),
    std::sync::Arc<RegistryIndex>,
);

static INDEX_CACHE: std::sync::Mutex<Option<CachedIndexEntry>> = std::sync::Mutex::new(None);
static INDEX_DISK_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Total number of times `index.json` has been read from disk in this process (loft#3321).
#[must_use]
pub fn index_disk_reads() -> usize {
    INDEX_DISK_READS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Share an already-parsed `RegistryIndex` for `path` so hint and manifest lookups in the
/// same run do not read or parse `index.json` a second time (loft#3321).
pub(crate) fn seed_cached_index(path: &std::path::Path, index: std::sync::Arc<RegistryIndex>) {
    let Some(stamp) = index_stamp(path) else {
        return;
    };
    let mut cache = INDEX_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *cache = Some((path.to_path_buf(), stamp, index));
}

/// The parsed registry index at `path`, read once per process per version of the file.
///
/// Every unresolved function or type name asks [`packages_exporting`] which published package
/// declares it, so the hint can name one — and reading and parsing the whole index for each
/// cost about 38 ms a name: a file with 130 calls to undefined functions took five seconds to
/// parse, where the same file with the functions defined took five milliseconds.  The parsed
/// index is kept against the file's [`index_stamp`] (length and modification time), so an index
/// replaced while the process runs (`loft install`, a refresh) is read again.
fn cached_index(path: &std::path::Path) -> Option<std::sync::Arc<RegistryIndex>> {
    let stamp = index_stamp(path)?;
    let mut cache = INDEX_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((p, s, index)) = cache.as_ref()
        && p == path
        && *s == stamp
    {
        return Some(index.clone());
    }
    let content = file_access::read_to_string(path).ok()?;
    INDEX_DISK_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let index = std::sync::Arc::new(parse_index(&content).ok()?);
    *cache = Some((path.to_path_buf(), stamp, index.clone()));
    Some(index)
}

/// Does the API signature `sig` declare a type called `name`?  The name must end there:
/// `Rect` is not `RectSet`.
fn exports_type(sig: &str, name: &str) -> bool {
    let sig = sig.trim_start();
    [
        "pub struct ",
        "pub value struct ",
        "pub enum ",
        "pub type ",
        "pub typedef ",
        "pub interface ",
    ]
    .iter()
    .filter_map(|kw| sig.strip_prefix(kw))
    .any(|rest| {
        rest.strip_prefix(name)
            .is_some_and(|after| !after.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    })
}

/// Does the API signature `sig` declare a free function called `name`?
///
/// Matches `pub fn <name>(` and then rejects a `self` / `both` receiver, which
/// makes it a method rather than something a bare call could resolve to.
fn exports_free_fn(sig: &str, name: &str) -> bool {
    let Some(rest) = sig.trim_start().strip_prefix("pub fn ") else {
        return false;
    };
    let Some(args) = rest.strip_prefix(name) else {
        return false;
    };
    // A generic function names its type variables first: `pub fn first<T>(v: …)`.
    let args = match args.strip_prefix('<') {
        Some(generic) => generic.split_once('>').map_or("", |(_, rest)| rest),
        None => args,
    };
    let Some(args) = args.strip_prefix('(') else {
        return false;
    };
    let first = args.split(',').next().unwrap_or("").trim();
    let receiver = first.split(':').next().unwrap_or("").trim();
    receiver != "self" && receiver != "both"
}

/// Local cache root (`~/.loft/registry/`).
#[must_use]
pub fn cache_dir() -> PathBuf {
    // Resolve the home base from `LOFT_HOME` FIRST, falling back to `dirs::home_dir()`.
    // `dirs::home_dir()` reads `$HOME` on Unix but `USERPROFILE` / FOLDERID_Profile on
    // Windows — it ignores `$HOME` there — so tests that isolate the registry must have
    // a cross-platform override rather than leaking into the real user profile.
    // Production leaves `LOFT_HOME` unset.
    let home = std::env::var_os("LOFT_HOME")
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".loft").join("registry")
}

/// Paths for the cached index + signature + fetched-at timestamp.
#[must_use]
pub fn index_paths() -> (PathBuf, PathBuf, PathBuf) {
    let dir = cache_dir();
    (
        dir.join("index.json"),
        dir.join("index.json.sig"),
        dir.join("index.json.fetched_at"),
    )
}

/// Replace `path` with `bytes` in one step, so a concurrent reader sees either
/// the whole old file or the whole new one.
///
/// `std::fs::write` truncates and then fills, which leaves the file SHORT for as
/// long as the write takes — on the 692 KB registry index that window is wide
/// enough for another process to read a half-file and report it as a parse
/// error.  Writing beside the target and renaming closes it: a rename is atomic
/// on both Unix and Windows, and replaces an existing destination on both.
///
/// The temporary carries the pid and a counter, so two writers — or two threads
/// of one — never collide on the same scratch name.
///
/// # Errors
/// Returns the underlying I/O error if the temporary cannot be written or the
/// rename fails.  A failed rename removes the temporary rather than leaving it
/// beside the real file.
pub fn replace_atomically(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(format!(".tmp{}", crate::file_access::scratch_tag()));
    let tmp = std::path::PathBuf::from(tmp);
    file_access::write(&tmp, bytes)?;
    if let Err(e) = file_access::rename(&tmp, path) {
        let _ = file_access::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Cache an artifact and its detached signature together.
///
/// Each file lands atomically, so neither can be read half-written.  The pair is
/// still two renames, so a reader can in principle catch the new content against
/// the old signature; [`read_signed_pair_settling`] is the other half of that
/// story and closes it.  An empty `signature` leaves the cached one alone — that
/// is the unsigned/bundle path, where the caller has already decided the absent
/// signature is acceptable.
///
/// # Errors
/// Returns the underlying I/O error if the parent directory cannot be created or
/// either file cannot be replaced.
pub fn write_signed_pair(
    content_path: &std::path::Path,
    sig_path: &std::path::Path,
    content: &[u8],
    signature: &[u8],
) -> std::io::Result<()> {
    // A bare file name has the empty parent, which names no directory to create.
    if let Some(parent) = content_path.parent()
        && !parent.as_os_str().is_empty()
    {
        file_access::create_dir_all(parent)?;
    }
    replace_atomically(content_path, content)?;
    let (raw, prefixed) = crate::registry_signing::split_signatures(signature);
    if !raw.is_empty() {
        replace_atomically(sig_path, raw)?;
    }
    let sig2 = sig2_path(sig_path);
    if !prefixed.is_empty() {
        replace_atomically(&sig2, prefixed)?;
    } else if !raw.is_empty() {
        // A new raw-only signature must not stand beside the previous document's `.sig2`.
        let _ = file_access::remove_file(&sig2);
    }
    Ok(())
}

/// Where the purpose-prefixed signature beside `sig_path` (`<doc>.sig`) is kept: `<doc>.sig2`.
#[must_use]
pub fn sig2_path(sig_path: &std::path::Path) -> std::path::PathBuf {
    let mut p = sig_path.as_os_str().to_owned();
    p.push("2");
    std::path::PathBuf::from(p)
}

/// The signatures cached beside a document, as one value: the raw `.sig` and the
/// purpose-prefixed `.sig2` ([`crate::registry_signing::join_signatures`]); missing files read
/// as empty.
#[must_use]
pub fn read_signatures(sig_path: &std::path::Path) -> Vec<u8> {
    let raw = file_access::read(sig_path).unwrap_or_default();
    let prefixed = file_access::read(sig2_path(sig_path)).unwrap_or_default();
    crate::registry_signing::join_signatures(&raw, &prefixed)
}

/// How many times [`read_signed_pair_settling`] reads the pair before believing
/// a rejection, and how long it waits between attempts.
const SETTLE_ATTEMPTS: u32 = 5;
const SETTLE_PAUSE: std::time::Duration = std::time::Duration::from_millis(10);

/// Read an artifact and its detached signature as a MATCHED pair, waiting out a
/// writer that is part-way through replacing them.
///
/// Two files cannot be swapped in one step on any platform we target, so a
/// reader crossing a refresh can pick up the new content beside the old
/// signature.  Verification then fails, and for the registry index that failure
/// is deliberately un-bypassable — it is the sentence a TAMPERED index produces,
/// which sends the reader looking at trust roots instead of at concurrency
/// (loft#1045).
///
/// `accept` is the oracle, and it is an exact one: a signature that verifies over
/// the content it was read with proves the two came from the same generation.  So
/// a pair this function accepts is genuinely matched, never merely plausible.
///
/// A rejection is only believed after the whole settle budget, and deliberately
/// NOT the moment the bytes stop changing: a writer sitting between its two
/// renames has published the new content and not yet the new signature, so the
/// pair is torn while both files are perfectly still.  An early-out on stillness
/// returns the torn verdict at the first re-read, which is the bug rather than a
/// saving.  The cost is paid only where the pair is rejected — a path that ends
/// in an aborted command — and it is bounded by `SETTLE_ATTEMPTS`.
///
/// Returns the last pair read whether or not it was accepted, leaving the caller
/// to phrase the failure; `accepted` says which happened.
///
/// # Errors
/// Returns the underlying I/O error if the content file cannot be read.  A missing
/// or unreadable SIGNATURE is not an error here — it reads as empty and becomes the
/// caller's verdict to pass or refuse, which is where that policy already lives.
pub fn read_signed_pair_settling(
    content_path: &std::path::Path,
    sig_path: &std::path::Path,
    accept: &mut dyn FnMut(&[u8], &[u8]) -> bool,
) -> std::io::Result<SettledPair> {
    for attempt in 0..SETTLE_ATTEMPTS {
        let content = file_access::read(content_path)?;
        if file_access::file_name(content_path).as_deref() == Some("index.json") {
            INDEX_DISK_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let signature = read_signatures(sig_path);
        if accept(&content, &signature) {
            return Ok(SettledPair {
                content,
                signature,
                accepted: true,
            });
        }
        if attempt + 1 == SETTLE_ATTEMPTS {
            return Ok(SettledPair {
                content,
                signature,
                accepted: false,
            });
        }
        std::thread::sleep(SETTLE_PAUSE);
    }
    unreachable!("the loop returns on its last attempt")
}

/// What [`read_signed_pair_settling`] saw: the pair it read last, and whether the
/// caller's oracle accepted it.
pub struct SettledPair {
    pub content: Vec<u8>,
    pub signature: Vec<u8>,
    pub accepted: bool,
}

/// Directory where a given `<pkg>-<version>` tarball extracts to.
#[must_use]
pub fn extract_dir(pkg: &str, version: &str) -> PathBuf {
    cache_dir().join(format!("{pkg}-{version}"))
}

/// Every installed package in the cache: `(name, version, dir)`, sorted by
/// name then version.  Inverts the `extract_dir` naming: a dir splits at the
/// last `-<digit>` boundary, so package names may contain dashes but a
/// version always starts with a digit.
#[must_use]
pub fn installed_packages() -> Vec<(String, String, PathBuf)> {
    let mut entries = Vec::new();
    let cache = cache_dir();
    let Ok(read) = file_access::read_dir(&cache) else {
        return entries;
    };
    for ent in read {
        if ent.last_is_unspellable() {
            continue;
        }
        let Some(dirname) = ent.file_name() else {
            continue;
        };
        let path = cache.join(dirname);
        if !file_access::is_dir(&path) {
            continue;
        }
        let bytes = dirname.as_bytes();
        let split = (1..bytes.len()).find(|&i| bytes[i - 1] == b'-' && bytes[i].is_ascii_digit());
        let Some(at) = split else { continue };
        let (name, rest) = dirname.split_at(at - 1);
        let version = rest.trim_start_matches('-').to_string();
        if !name.is_empty() && !version.is_empty() {
            entries.push((name.to_string(), version, path));
        }
    }
    entries.sort();
    entries
}

/// The newest version of `pkg` already extracted in the cache that THIS loft can load.
///
/// The fallback for a bare script when the registry cannot be reached: a directory
/// holding five extracted copies of a package answering "not found" is the least true
/// message available. Nothing here writes, fetches, or decides anything durable — the
/// cache is written by RUNNING, and it may only make a resolution faster, never
/// different, so reading it cannot pin a later run.
///
/// Filters, so the answer is a version that will actually load:
///
/// - **A prerelease is skipped.** `find_best_version` skips it too unless asked for it,
///   and a fallback is not the place to opt someone in.
/// - **A package whose `loft` requirement this build does not satisfy is skipped**, and
///   so is one demanding a newer contract — checked with `manifest::check_version` /
///   `check_contract`, the same functions the loader uses, so the filter cannot drift
///   from what the loader accepts. Without this the newest cached copy is picked and the
///   load then fails FATALLY, hiding the older copy that would have worked.
/// - A directory with no readable `loft.toml` is skipped: a half-extracted tarball is
///   not an installed package.
///
/// Returns `(version, entry_dir)`.
#[must_use]
pub fn newest_cached_loadable(pkg: &str) -> Option<(String, PathBuf)> {
    newest_cached_loadable_satisfying(pkg, &[])
}

/// [`newest_cached_loadable`] under declared constraints (loft#1687): the newest cached copy
/// this loft can load whose version [`satisfies`] every one of `constraints` — the range a
/// manifest declares, or a lock's exact pin.  A declared scope falls back to the cache only
/// through this, so the fallback can never answer past the declaration that governs it.
#[must_use]
pub fn newest_cached_loadable_satisfying(
    pkg: &str,
    constraints: &[String],
) -> Option<(String, PathBuf)> {
    newest_cached_loadable_in_line(pkg, constraints, None)
}

/// [`newest_cached_loadable_satisfying`] for a published library's dependency: a cached copy
/// in the API line of `line` ([`find_in_api_line`]) when one is cached, else the newest that
/// satisfies, as before the rule.
#[must_use]
pub fn newest_cached_loadable_in_line(
    pkg: &str,
    constraints: &[String],
    line: Option<&str>,
) -> Option<(String, PathBuf)> {
    line.and_then(|l| cached_loadable_scan(pkg, constraints, Some(l)))
        .or_else(|| cached_loadable_scan(pkg, constraints, None))
}

/// The newest cached, loadable copy of `pkg` that satisfies `constraints`, and with `line`
/// given, whose `api_compatible_with` is not past it.
fn cached_loadable_scan(
    pkg: &str,
    constraints: &[String],
    line: Option<&str>,
) -> Option<(String, PathBuf)> {
    let current = crate::manifest::LOFT_RUNNING_VERSION;
    let mut best: Option<(String, PathBuf)> = None;
    for (name, version, dir) in installed_packages() {
        if name != pkg
            || version.contains('-')
            || !constraints.iter().all(|c| satisfies(&version, c))
        {
            continue;
        }
        let Some(m) = crate::manifest::read_manifest(&dir.join("loft.toml").to_string_lossy())
        else {
            continue;
        };
        if m.loft_version.as_ref().is_some_and(|req| {
            crate::manifest::check_version(req, current) != crate::manifest::VersionCheck::Satisfied
        }) {
            continue;
        }
        if let Some(l) = line
            && m.api_compatible_with
                .as_deref()
                .is_some_and(|floor| compare_semver(floor, l) == std::cmp::Ordering::Greater)
        {
            continue;
        }
        if let Some(ref creq) = m.contract {
            match crate::manifest::check_contract(creq, crate::manifest::CONTRACT_VERSION) {
                crate::manifest::ContractCheck::Ok
                | crate::manifest::ContractCheck::Drifted { .. } => {}
                _ => continue,
            }
        }
        if best
            .as_ref()
            .is_none_or(|(b, _)| compare_semver(&version, b) == std::cmp::Ordering::Greater)
        {
            best = Some((version, dir));
        }
    }
    best
}

/// Every release of `pkg` extracted in the cache, oldest first — what a declared scope's
/// "nothing cached satisfies it" message names (loft#1687).
#[must_use]
pub fn cached_versions(pkg: &str) -> Vec<String> {
    let mut out: Vec<String> = installed_packages()
        .into_iter()
        .filter(|(name, _, _)| name == pkg)
        .map(|(_, version, _)| version)
        .collect();
    out.sort_by(|a, b| compare_semver(a, b));
    out.dedup();
    out
}

/// Build the Tier-1 lazy-load `method -> package` map from a parsed catalog.
///
/// Each version's `triggers` are `"name:receiver"` strings; the map keys on the
/// method `name` (the receiver is irrelevant to *which package* to load).  This
/// is the catalog-wide fallback consulted when a consumer calls `obj.method()`
/// against a package it has NOT declared as a dependency — the resolver looks
/// the method up here, gets the package name, and hands it to the normal
/// `lib_path` resolution (lockfile → installed → auto-install).
///
/// **Which release speaks for a package:** the one `loft install` would choose for a
/// consumer that declared nothing — the newest that is not yanked, not a prerelease and
/// whose `loft` floor this loft meets ([`find_best_version`] on `"*"`).  Its triggers are
/// the package's; an older release's are not, so a spelling a release dropped (regex 0.5.0
/// retired `regex_find`) stops loading the package only to fail on an unknown method, and
/// a package with no loadable release answers nothing.
///
/// **Ambiguity policy:** a method provided by exactly one package maps to it; a
/// method provided by two or more *distinct* packages is OMITTED — auto-loading
/// would have to guess, so the consumer must disambiguate with an explicit
/// `use`.  This omit is a safety net:
/// the registry CI rejects a submission whose full `method:receiver` trigger
/// collides with another package (`validate.py` gate 4, mirrored locally by the
/// [`trigger_owners`] publish pre-check), so a true `text.matches` vs
/// `text.matches` clash never reaches the catalog.  The net still fires for the
/// rarer name-only collision (`matches:text` vs `matches:Foo`), which the
/// receiver-blind pre-scan cannot tell apart.
#[must_use]
pub fn trigger_providers(index: &RegistryIndex) -> BTreeMap<String, String> {
    providers_of(index, false).0
}

/// The methods [`trigger_providers`] omits, each with the packages that provide it, joined
/// by `,` in name order: what the unknown-method refusal names instead of saying nothing
/// (`@FR-Disp-Trigger`, loft#2094).
#[must_use]
pub fn ambiguous_trigger_providers(index: &RegistryIndex) -> BTreeMap<String, String> {
    providers_of(index, false).1
}

/// The builder half of [`trigger_providers`]: `function name -> package` over the
/// `"name:fn"` entries, with the same ambiguity policy.  What a bare `set(…)` in a
/// consumer looks up when no declared dependency carries the name.
#[must_use]
pub fn builder_providers(index: &RegistryIndex) -> BTreeMap<String, String> {
    providers_of(index, true).0
}

/// A trigger entry's receiver is `fn` for a builder; everything else is a method.
fn is_builder_trigger(trig: &str) -> bool {
    trig.split_once(':').is_some_and(|(_, r)| r == "fn")
}

/// `(unique, ambiguous)`: a name one package provides, mapped to it; a name two or more
/// provide, mapped to those packages joined by `,`.
fn providers_of(
    index: &RegistryIndex,
    builders: bool,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let mut providers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (pname, pkg) in &index.packages {
        let Some(ver) = find_best_version(pkg, "*", false) else {
            continue;
        };
        for trig in &ver.triggers {
            if is_builder_trigger(trig) != builders {
                continue;
            }
            let method = trig.split(':').next().unwrap_or(trig);
            if method.is_empty() {
                continue;
            }
            providers
                .entry(method.to_string())
                .or_default()
                .insert(pname.clone());
        }
    }
    // Unique provider → map it; ambiguous → omit (require explicit `use`) and keep the
    // providers for the refusal.
    let mut unique = BTreeMap::new();
    let mut ambiguous = BTreeMap::new();
    for (method, pkgs) in providers {
        if pkgs.len() == 1 {
            unique.extend(pkgs.into_iter().map(|p| (method.clone(), p)));
        } else {
            ambiguous.insert(method, pkgs.into_iter().collect::<Vec<_>>().join(","));
        }
    }
    (unique, ambiguous)
}

// ── Derived trigger sidecar ───────────────────────────────────────

/// Path of the derived trigger sidecar, beside the cached index.
#[must_use]
pub fn triggers_sidecar_path() -> PathBuf {
    cache_dir().join("triggers.json")
}

/// `(byte length, mtime seconds)` of the cached index — the stamp a sidecar
/// carries so a stale one is recognised from the index's METADATA, without
/// reading the index itself.  Both halves are kept because either alone can
/// miss: two writes inside one second share an mtime, and a replacement of the
/// same byte count shares a length.
fn index_stamp(index: &std::path::Path) -> Option<(u64, u64)> {
    let meta = file_access::metadata(index).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some((meta.len(), mtime))
}

/// The maps a sidecar carries: the method triggers, the builders, and the methods two
/// packages provide ([`ambiguous_trigger_providers`]).
type SidecarMaps = (
    BTreeMap<String, String>,
    BTreeMap<String, String>,
    BTreeMap<String, String>,
);

/// How the maps are derived from the index, written into the sidecar beside the index
/// stamp: a loft whose derivation differs rebuilds a sidecar the index stamp alone would
/// call current.  1 was the union over every published version; 2 is the newest loadable
/// release only ([`trigger_providers`]); 3 adds the `ambiguous` map.
const SIDECAR_DERIVATION: i64 = 3;

/// The sidecar's maps, or `None` when it is absent, unreadable, stamped for a
/// different index, derived another way ([`SIDECAR_DERIVATION`]), or written before it
/// carried `builders` (a loft that did not know them left the key out, and that sidecar
/// would answer no bare call until the index moved).  Derived data is rebuilt on any
/// doubt, never trusted.
fn read_trigger_sidecar_at(
    sidecar: &std::path::Path,
    index: &std::path::Path,
) -> Option<SidecarMaps> {
    let (len, mtime) = index_stamp(index)?;
    let text = file_access::read_to_string(sidecar).ok()?;
    let Parsed::Object(root) = parse_json(&text).ok()? else {
        return None;
    };
    let mut stamped_len: Option<i64> = None;
    let mut stamped_mtime: Option<i64> = None;
    let mut derivation: Option<i64> = None;
    let mut map = BTreeMap::new();
    let mut builders: Option<BTreeMap<String, String>> = None;
    let mut ambiguous: Option<BTreeMap<String, String>> = None;
    let read_map = |v: &Parsed| {
        let mut m = BTreeMap::new();
        if let Parsed::Object(entries) = v {
            for (name, _, pkg) in entries {
                if let Parsed::Str(p) = pkg {
                    m.insert(name.clone(), p.clone());
                }
            }
        }
        m
    };
    for (k, _, v) in &root {
        match k.as_str() {
            "index_len" => stamped_len = v.as_i64(),
            "index_mtime" => stamped_mtime = v.as_i64(),
            "derivation" => derivation = v.as_i64(),
            "triggers" => map = read_map(v),
            "builders" => builders = Some(read_map(v)),
            "ambiguous" => ambiguous = Some(read_map(v)),
            _ => {}
        }
    }
    (stamped_len? == i64::try_from(len).ok()?
        && stamped_mtime? == i64::try_from(mtime).ok()?
        && derivation? == SIDECAR_DERIVATION)
        .then_some((map, builders?, ambiguous?))
}

/// Write the sidecar for a map derived from the index that carried `stamp`.
///
/// The stamp is the CALLER's, taken before the map's source was read, never
/// re-measured here: a stamp younger than the map it describes would mark stale
/// triggers as current, while one older than the map only costs a rebuild.  Of
/// the two ways to be wrong, only one is recoverable.
///
/// Best-effort: this runs while the COMPILER is asking a question, so a
/// read-only cache directory costs the fast path and nothing else.  Written to a
/// temporary name and renamed, because parallel compiles reach here at once and
/// a half-written sidecar reads as a parse failure.
fn write_trigger_sidecar_at(sidecar: &std::path::Path, stamp: (u64, u64), maps: &SidecarMaps) {
    let (Ok(len), Ok(mtime)) = (i64::try_from(stamp.0), i64::try_from(stamp.1)) else {
        return;
    };
    let entries = |map: &BTreeMap<String, String>| {
        map.iter()
            .map(|(name, pkg)| (name.clone(), 0, Parsed::Str(pkg.clone())))
            .collect()
    };
    let doc = Parsed::Object(vec![
        ("index_len".to_string(), 0, Parsed::Int(len)),
        ("index_mtime".to_string(), 0, Parsed::Int(mtime)),
        ("derivation".to_string(), 0, Parsed::Int(SIDECAR_DERIVATION)),
        ("triggers".to_string(), 0, Parsed::Object(entries(&maps.0))),
        ("builders".to_string(), 0, Parsed::Object(entries(&maps.1))),
        ("ambiguous".to_string(), 0, Parsed::Object(entries(&maps.2))),
    ]);
    if let Some(parent) = sidecar.parent() {
        let _ = file_access::create_dir_all(parent);
    }
    let tmp = file_access::with_extension(
        sidecar,
        &format!("tmp{}", crate::file_access::scratch_tag()),
    );
    if file_access::write(&tmp, crate::json::to_json_string(&doc)).is_ok()
        && file_access::rename(&tmp, sidecar).is_err()
    {
        let _ = file_access::remove_file(&tmp);
    }
}

/// Every map a sidecar carries, derived from `index`.
fn sidecar_maps(index: &RegistryIndex) -> SidecarMaps {
    let (triggers, ambiguous) = providers_of(index, false);
    (triggers, builder_providers(index), ambiguous)
}

/// [`catalog_trigger_map`] and [`catalog_builder_map`] against explicit paths.
fn catalog_maps_at(sidecar: &std::path::Path, index: &std::path::Path) -> SidecarMaps {
    if let Some(maps) = read_trigger_sidecar_at(sidecar, index) {
        return maps;
    }
    let (Some(stamp), Some(parsed)) = (index_stamp(index), cached_index(index)) else {
        return SidecarMaps::default();
    };
    let maps = sidecar_maps(&parsed);
    write_trigger_sidecar_at(sidecar, stamp, &maps);
    maps
}

/// The catalog trigger map (`method -> package`) for the cached index — what the
/// parser consults when a bare `line.matches(p)` names no declared dependency.
///
/// The answer is a few hundred bytes of a 700 kB index, and the compiler asks for
/// it mid-parse, so it must not cost a full index parse: it is kept in a derived
/// sidecar (`~/.loft/registry/triggers.json`) stamped with the index's length +
/// mtime, and only a missing or stale stamp pays the parse — which writes the
/// sidecar back, so that cost lands once per index rather than once per compile.
/// Measured on a four-line program against a catalog 100× today's size:
/// `loft --check` 1.05 s → 0.03 s, peak RSS 345 MB → 12 MB.
#[must_use]
pub fn catalog_trigger_map() -> BTreeMap<String, String> {
    let (index, _, _) = index_paths();
    catalog_maps_at(&triggers_sidecar_path(), &index).0
}

/// The catalog builder map (`function -> package`) from the same sidecar — what the
/// parser consults when a bare `set(words)` names no declared dependency.
#[must_use]
pub fn catalog_builder_map() -> BTreeMap<String, String> {
    let (index, _, _) = index_paths();
    catalog_maps_at(&triggers_sidecar_path(), &index).1
}

/// The methods the catalogue leaves out because two packages provide them, each with
/// those packages (`a,b`), from the same sidecar — what the unknown-method refusal names.
#[must_use]
pub fn catalog_ambiguous_map() -> BTreeMap<String, String> {
    let (index, _, _) = index_paths();
    catalog_maps_at(&triggers_sidecar_path(), &index).2
}

/// Bring the derived trigger sidecar in line with an index that has just been
/// loaded.  Costs one `stat` plus a short read when it is already current, and
/// reuses the caller's parsed index when it is not — so the registry commands
/// that fetch the index are the ones that pay to rebuild it, not the next
/// compile.
///
/// `source_len` is the byte length `index` was parsed from.  A file on disk of
/// some other length is a different index — another process refreshed it between
/// that parse and this call — and stamping those bytes for THIS map would claim
/// more than the caller knows, so the sidecar is left for the next reader to
/// rebuild.
pub fn refresh_trigger_sidecar(index: &RegistryIndex, source_len: u64) {
    let (idx_path, _, _) = index_paths();
    let sidecar = triggers_sidecar_path();
    if read_trigger_sidecar_at(&sidecar, &idx_path).is_some() {
        return;
    }
    let Some(stamp) = index_stamp(&idx_path) else {
        return;
    };
    if stamp.0 != source_len {
        return;
    }
    write_trigger_sidecar_at(&sidecar, stamp, &sidecar_maps(index));
}

/// Map every `method:receiver` trigger in the catalog to its owning package.
///
/// A `text.matches` trigger may be owned by exactly one package across the whole
/// registry — a consumer auto-loads on the bare `.matches()` call and the
/// language can hold only one `text.matches` method.  That uniqueness is a hard
/// gate at submission (`validate.py` gate 4); this map is the *author-side*
/// pre-check: `loft publish` looks each trigger it is about to claim up here and
/// warns when another package already owns it, so the author learns before the
/// PR is opened rather than after CI rejects it.  The registry guarantees one
/// owner per trigger; should a corrupt catalog ever carry two, the
/// alphabetically-first package wins (deterministic `BTreeMap` order).
#[must_use]
pub fn trigger_owners(index: &RegistryIndex) -> BTreeMap<String, String> {
    let mut owner: BTreeMap<String, String> = BTreeMap::new();
    for (pname, pkg) in &index.packages {
        for ver in pkg.versions.values() {
            for trig in &ver.triggers {
                if !trig.is_empty() {
                    owner.entry(trig.clone()).or_insert_with(|| pname.clone());
                }
            }
        }
    }
    owner
}

// ── HTTPS fetcher ─────────────────────────────────────────────────

/// Result of fetching the registry index.
pub struct FetchedIndex {
    pub content: Vec<u8>,
    pub signature: Vec<u8>,
    /// The commit BOTH files were read from, when the URL names a branch that could be
    /// resolved to one.  `None` means they were two reads through a moving address, which
    /// a host may serve from different moments — a pair that fails to verify may then be a
    /// new index beside the previous signature, or the reverse.
    pub commit: Option<String>,
}

/// Fetch `index.json` + `index.json.sig` (+ `index.json.sig2`) from the given URL prefix.
///
/// The URL passed in points at the `index.json` itself; the signatures are fetched from the
/// same URL with `.sig` (raw) and `.sig2` (purpose-prefixed) appended, and answered as one
/// value ([`crate::registry_signing::join_signatures`]).
///
/// The two files are one signed PAIR, so they are read from one commit wherever the
/// URL allows it ([`pin_to_commit`]).  A branch address is cached per file by the host,
/// and after each push to the registry it served a new index beside the old signature
/// for minutes: every refreshing command then stopped on a signature that was valid at
/// the commit (loft#1991).
///
/// A signature the host says it does not have is answered EMPTY, and the caller decides
/// what an unsigned index is worth.  A signature whose download FAILED is an error: read
/// as absent it would be checked against the cached signature — the previous index's —
/// and a new, validly signed index would then be refused as INVALID.
///
/// # Errors
///
/// Returns a `String` error when the index cannot be fetched, and when the signature
/// request got no usable answer ([`Miss::Failed`]).
pub fn fetch_index(url: &str) -> Result<FetchedIndex, String> {
    fetch_document(url).map_err(FetchMiss::message)
}

/// Why [`fetch_document`] answered no document.  Only one of the two speaks for the file: a
/// host that says it does not serve it (403, 404, 410, an unreadable `file://` path), against
/// a request that got no usable answer — the one a host that cannot be reached, or someone
/// between it and the reader, produces.
#[derive(Debug)]
pub enum FetchMiss {
    /// The host answered that it does not serve the document.
    Absent(String),
    /// No usable answer, for the document or for its signature.
    Failed(String),
}

impl FetchMiss {
    /// The reason, in words.
    #[must_use]
    pub fn message(self) -> String {
        match self {
            FetchMiss::Absent(why) | FetchMiss::Failed(why) => why,
        }
    }
}

/// [`fetch_index`] for any signed registry document, telling a document the host does not
/// serve from a request that failed ([`FetchMiss`]).
///
/// # Errors
///
/// [`FetchMiss::Absent`] when the host does not serve the document; [`FetchMiss::Failed`] when
/// the request for it or for its signature got no usable answer.
pub fn fetch_document(url: &str) -> Result<FetchedIndex, FetchMiss> {
    fetch_index_through(url, &mut |u| {
        if u.ends_with(REF_ADVERTISEMENT) {
            // Asked only to learn which commit to read.  When the host is unreachable
            // the fetch below still works through the branch address, so this must not
            // hold a command for the full download bounds.
            http_get_within(
                u,
                std::time::Duration::from_secs(5),
                std::time::Duration::from_secs(15),
            )
        } else {
            http_get_within(u, CONNECT_BOUND, DOWNLOAD_BOUND)
        }
    })
}

/// [`fetch_index`] over any transport, so the pair's consistency can be tested against a
/// host that answers each address from a different moment.
fn fetch_index_through(
    url: &str,
    get: &mut dyn FnMut(&str) -> Result<Vec<u8>, Miss>,
) -> Result<FetchedIndex, FetchMiss> {
    let (from, commit) = match pin_to_commit(url, get) {
        Some((pinned, commit)) => (pinned, Some(commit)),
        None => (url.to_string(), None),
    };
    // The error names the address the caller asked for: the pinned one is this
    // function's own business, and a file missing at the commit is missing at the branch.
    let content = get(&from).map_err(|miss| match miss {
        Miss::Absent(why) => FetchMiss::Absent(format!("fetching {url}: {why}")),
        Miss::Failed(why) => FetchMiss::Failed(format!("fetching {url}: {why}")),
    })?;
    let mut signatures = Vec::with_capacity(2);
    for ext in ["sig", "sig2"] {
        signatures.push(match get(&format!("{from}.{ext}")) {
            Ok(signature) => signature,
            Err(Miss::Absent(_)) => Vec::new(),
            Err(Miss::Failed(why)) => {
                return Err(FetchMiss::Failed(format!("fetching {url}.{ext}: {why}")));
            }
        });
    }
    // The raw signature and the purpose-prefixed one (`registry_signing`), carried as one.
    let signature = crate::registry_signing::join_signatures(&signatures[0], &signatures[1]);
    Ok(FetchedIndex {
        content,
        signature,
        commit,
    })
}

/// The host that serves a repository's files by address, and the query that asks the
/// repository itself which commit each branch is at.
const RAW_HOST: &str = "https://raw.githubusercontent.com/";
const REF_ADVERTISEMENT: &str = "/info/refs?service=git-upload-pack";

/// Rewrite a branch address into the address of the same file at the commit the branch
/// is at NOW, returning it with that commit.
///
/// `https://raw.githubusercontent.com/<owner>/<repo>/<branch>/<path>` is the only shape
/// rewritten: its host caches each file apart, while the same file under a commit id never
/// changes, so two reads under one commit are one consistent pair.  The commit comes from
/// the repository's own ref advertisement, which is not cached.
///
/// An address that already names a commit is answered as it is, with no request made.
/// `None` — the caller then reads through the address as given — for any other URL
/// (`file://`, a mirror), and when the advertisement cannot be fetched or does not list
/// the branch.  Nothing here is trusted: the signature check that follows is the same
/// whichever address the bytes came from.
fn pin_to_commit(
    url: &str,
    get: &mut dyn FnMut(&str) -> Result<Vec<u8>, Miss>,
) -> Option<(String, String)> {
    let mut parts = url.strip_prefix(RAW_HOST)?.splitn(3, '/');
    let (owner, repo, tail) = (parts.next()?, parts.next()?, parts.next()?);
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    if let Some(commit) = tail.split('/').next().filter(|first| is_commit_id(first)) {
        return Some((url.to_string(), commit.to_string()));
    }
    let tail = tail.strip_prefix("refs/heads/").unwrap_or(tail);
    let advertisement = get(&format!(
        "https://github.com/{owner}/{repo}.git{REF_ADVERTISEMENT}"
    ))
    .ok()?;
    let (commit, path) = branch_commit(&advertisement, tail)?;
    Some((format!("{RAW_HOST}{owner}/{repo}/{commit}/{path}"), commit))
}

/// A full commit id: 40 hex digits, or 64 in a SHA-256 repository.
fn is_commit_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Split `tail` (`<branch>/<path>`) at the branch a ref advertisement lists, answering
/// that branch's commit and the path below it.
///
/// A branch name may itself hold `/`, so the split is not at the first one: the LONGEST
/// listed branch that `tail` starts with wins.  The advertisement is git's pkt-line
/// format — four hex digits of length, then `<commit> <refname>`, the first ref followed
/// by a NUL and the capability list.  `None` when no listed branch fits, and for any
/// line that is not what the format says, because a half-read advertisement must not
/// pick a commit.
fn branch_commit(advertisement: &[u8], tail: &str) -> Option<(String, String)> {
    let mut best: Option<(&str, &str)> = None;
    let mut at = 0;
    while at < advertisement.len() {
        let len = advertisement
            .get(at..at + 4)
            .and_then(|d| std::str::from_utf8(d).ok())
            .and_then(|d| usize::from_str_radix(d, 16).ok())?;
        if len == 0 {
            at += 4; // a flush packet: the end of a section
            continue;
        }
        let line = advertisement.get(at + 4..at + len)?;
        at += len;
        let line = line.split(|b| *b == 0).next()?;
        let line = std::str::from_utf8(line).ok()?.trim_end_matches('\n');
        if line.starts_with('#') {
            continue;
        }
        let (commit, name) = line.split_once(' ')?;
        let Some(branch) = name.strip_prefix("refs/heads/") else {
            continue;
        };
        let fits = tail
            .strip_prefix(branch)
            .is_some_and(|rest| rest.len() > 1 && rest.starts_with('/'));
        if fits && is_commit_id(commit) && best.is_none_or(|(_, b)| branch.len() > b.len()) {
            best = Some((commit, branch));
        }
    }
    let (commit, branch) = best?;
    Some((commit.to_string(), tail[branch.len() + 1..].to_string()))
}

/// The `updated` stamp of an index or advisory feed, read without parsing the rest; empty when
/// it has none.  Both are written as RFC 3339 UTC (`YYYY-MM-DDThh:mm:ssZ`), which orders as
/// text.
#[must_use]
pub fn updated_stamp(content: &[u8]) -> String {
    let Ok(text) = std::str::from_utf8(content) else {
        return String::new();
    };
    let Some(at) = text.find("\"updated\"") else {
        return String::new();
    };
    let rest = text[at + 9..].trim_start();
    let Some(rest) = rest.strip_prefix(':') else {
        return String::new();
    };
    let rest = rest.trim_start();
    let Some(rest) = rest.strip_prefix('"') else {
        return String::new();
    };
    rest.split('"').next().unwrap_or("").to_string()
}

#[must_use]
pub fn rollback_refusal_stamp(what: &str, fetched: &[u8], old: &str) -> Option<String> {
    let new = updated_stamp(fetched);
    (!new.is_empty() && !old.is_empty() && new.as_str() < old).then(|| {
        format!(
            "the registry served a {what} older than the one already verified here \
             (served {new}, cached {old}); it is refused and the cache is unchanged"
        )
    })
}

/// Why a freshly fetched, validly signed `what` (an index or a feed) is refused: it is older
/// than the verified copy already cached.  A signature proves who wrote the bytes, not when,
/// so an old signed copy served again would otherwise roll the cache back to a state with
/// fewer yanks, fewer advisories and older hashes.  `None` when either has no stamp.
#[must_use]
pub fn rollback_refusal(what: &str, fetched: &[u8], cached: &[u8]) -> Option<String> {
    rollback_refusal_stamp(what, fetched, &updated_stamp(cached))
}

/// Download `url`, check it against `sha256` (the hash the signed index publishes) while it
/// is still in memory, and only then place it at `dest`, atomically.  A file that does not
/// match never exists on disk, not even for the moment between a write and a check: a
/// prebuilt library lands where the next run loads it from, and a kill in that moment left
/// the unchecked file there.
///
/// # Errors
///
/// Returns a `String` error on HTTP / IO failure, or when the bytes do not match.
pub fn download_verified(
    url: &str,
    sha256: &str,
    dest: &std::path::Path,
) -> Result<Vec<u8>, String> {
    let bytes = fetch_bytes(url)?;
    crate::integrity::verify_sha256(&bytes, sha256).map_err(|e| format!("{url}: {e}"))?;
    // A bare file name has the empty parent, which names no directory to create.
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        file_access::create_dir_all(parent).map_err(|e| format!("creating {e}"))?;
    }
    // Atomically: a prebuilt cdylib lands here, and another process may load it the moment
    // the name exists — a plain write would hand that process a short file.
    replace_atomically(dest, &bytes).map_err(|e| format!("writing {}: {e}", dest.display()))?;
    Ok(bytes)
}

/// Fetch `url` in full, with the download's error spelling.
///
/// # Errors
/// The transport's error, prefixed with the URL.
pub fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    http_get_bytes(url).map_err(|e| format!("downloading {url}: {e}"))
}

// ── Tarball extraction ────────────────────────────────────────────

/// Extract a gzipped tarball from `tarball_path` into `dest_parent`.
/// The tarball's top-level directory (e.g. `<pkg>-<version>/`) becomes
/// a subdirectory of `dest_parent`.
///
/// # Errors
///
/// IO errors propagate as `String`.  Missing parent dir is created
/// implicitly.
pub fn extract_tarball(
    tarball_path: &std::path::Path,
    dest_parent: &std::path::Path,
) -> Result<(), String> {
    file_access::create_dir_all(dest_parent).map_err(|e| format!("create {e}"))?;
    let f = file_access::open(tarball_path).map_err(|e| format!("open {e}"))?;
    let dec = flate2::read::GzDecoder::new(f);
    let mut ar = tar::Archive::new(dec);
    ar.unpack(dest_parent)
        .map_err(|e| format!("extract {}: {e}", tarball_path.display()))?;
    Ok(())
}

/// Unpack a gzipped tarball held in memory into `dest_parent`, as [`extract_tarball`] does
/// for one on disk.
///
/// # Errors
/// IO errors propagate as `String`.
pub fn unpack_tarball_bytes(bytes: &[u8], dest_parent: &std::path::Path) -> Result<(), String> {
    file_access::create_dir_all(dest_parent).map_err(|e| format!("create {e}"))?;
    let dec = flate2::read::GzDecoder::new(bytes);
    tar::Archive::new(dec)
        .unpack(dest_parent)
        .map_err(|e| format!("extract into {}: {e}", dest_parent.display()))
}

/// Place a verified package tarball at [`extract_dir`]`(pkg, version)` in ONE step, so the
/// directory other processes test for (`loft.toml` inside it) never exists half-filled.
///
/// Several processes may install the same package at once — a server and its clients each
/// resolving `use web`, or one test process per test.  Each install unpacks into a staging
/// directory of its own rather than a shared scratch path, then renames the package
/// directory into place.  The first rename wins; a later one finds the directory complete
/// and answers `false`, counting the package as already cached.
///
/// The archive stays beside the directory ([`crate::library_origin::keep_archive`]): it is what a
/// later run holds the files against.
///
/// A tarball whose top-level directory is not `<pkg>-<version>/` with a `loft.toml` in it is
/// refused: unpacked anywhere else it would land beside the other packages, the index and the
/// advisory feed, and could replace any of them.  A directory an interrupted older install
/// left without its `loft.toml` is removed and the rename tried once more.
///
/// # Errors
/// IO errors propagate as `String`, and a tarball of another shape is refused.
pub fn place_package(bytes: &[u8], pkg: &str, version: &str) -> Result<bool, String> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let cache = cache_dir();
    let dest = extract_dir(pkg, version);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let staging = cache.join(format!(
        ".staging-{pkg}-{version}-{}-{n}",
        std::process::id()
    ));
    let placed = unpack_tarball_bytes(bytes, &staging).and_then(|()| {
        let top = staging.join(format!("{pkg}-{version}"));
        if !file_access::exists(top.join("loft.toml")) {
            return Err(format!(
                "the package {pkg} {version} is not packed as {pkg}-{version}/loft.toml; \
                 nothing was installed"
            ));
        }
        match file_access::rename(&top, &dest) {
            Ok(()) => Ok(true),
            Err(_) if file_access::exists(dest.join("loft.toml")) => Ok(false),
            Err(_) => {
                // A directory without its manifest: an older install that was interrupted.
                let _ = file_access::remove_dir_all(&dest);
                match file_access::rename(&top, &dest) {
                    Ok(()) => Ok(true),
                    Err(_) if file_access::exists(dest.join("loft.toml")) => Ok(false),
                    Err(e) => Err(format!("place {pkg} {version}: {e}")),
                }
            }
        }
    });
    let _ = file_access::remove_dir_all(&staging);
    // A package is installed without its archive too: the copy is then judged where a sandbox asks.
    if placed.is_ok()
        && let Err(why) = crate::library_origin::keep_archive(pkg, version, bytes)
    {
        eprintln!("[registry] {why}");
    }
    placed
}

/// Render the registry catalog: one line per package — name, latest STABLE
/// version (yanked + prereleases skipped, via `find_best_version`), and the
/// one-line description.  Packages come out alphabetical (`packages` is a
/// `BTreeMap`).  Backs `loft api --registry` (printed) and the
/// `.loft/api/_available.api` discovery file, so an agent sees what it can
/// `loft install`, not just what's already installed.
#[must_use]
pub fn render_catalog(index: &RegistryIndex) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# loft registry — {} available packages",
        index.packages.len()
    );
    let _ = writeln!(
        out,
        "# install: `loft install <name>`   ·   surface: `loft api <name>`"
    );
    let _ = writeln!(out);
    for (name, pkg) in &index.packages {
        let latest = find_best_version(pkg, "*", false).map_or("?", |v| v.semver.as_str());
        match pkg.description.as_deref() {
            Some(d) if !d.is_empty() => {
                let _ = writeln!(out, "{name} {latest} — {d}");
            }
            _ => {
                let _ = writeln!(out, "{name} {latest}");
            }
        }
    }
    out
}

/// Rank the packages matching `query` for `loft search`.  `query` is matched
/// case-insensitively (lowercase it before calling) against the package name,
/// description, and categories; results are ordered **exact-name → name-prefix
/// → name/description/category substring**, alphabetical within each tier.  An
/// empty query returns every package alphabetically (the full listing).
#[must_use]
pub fn rank_hits<'a>(index: &'a RegistryIndex, query: &str) -> Vec<&'a Package> {
    let mut scored: Vec<(u8, &Package)> = Vec::new();
    for pkg in index.packages.values() {
        let name = pkg.name.to_ascii_lowercase();
        let tier = if query.is_empty() {
            3
        } else if name == query {
            0
        } else if name.starts_with(query) {
            1
        } else if name.contains(query)
            || pkg
                .description
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains(query)
            || pkg
                .categories
                .iter()
                .any(|c| c.to_ascii_lowercase().contains(query))
        {
            2
        } else {
            continue;
        };
        scored.push((tier, pkg));
    }
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    scored.into_iter().map(|(_, pkg)| pkg).collect()
}

/// One function-aware `loft search` result: a package (or the stdlib) plus the
/// functions of it whose signature or one-line doc matched the query.  `fns` is
/// empty for a metadata-only hit (the package name / description / category
/// matched, but no individual function did) or for an empty query (the full
/// package listing).  `tier` is the ranking bucket (lower = better).
#[derive(Debug, Clone)]
pub struct SearchResult {
    pub name: String,
    pub version: String,
    pub is_stdlib: bool,
    pub description: Option<String>,
    pub categories: Vec<String>,
    pub auto_use: bool,
    /// The matching items, best match first (see [`item_score`]).
    pub fns: Vec<ApiItem>,
    pub tier: u8,
    /// How well the package answers the query, within its tier (see [`search_results`]).
    pub score: u32,
}

/// Does `term` (lowercase) begin a WORD of `text`?  A word starts at the beginning, after
/// any non-alphanumeric character (so `_` splits `rects_overlap`), at a lower→upper case
/// change (`WsMessage`) and between letters and digits (`sha256`).  Substring matching
/// made `date` hit `update` and `candidate`, which buried the date library under every
/// package that mentions an update.
fn word_start_hit(text: &str, term: &str) -> bool {
    if term.is_empty() {
        return false;
    }
    // ASCII lowercasing keeps every byte offset, so a boundary found on `text` indexes
    // `lower` directly.
    let lower = text.to_ascii_lowercase();
    let mut prev: Option<char> = None;
    for (i, c) in text.char_indices() {
        let start = match prev {
            None => true,
            Some(p) => {
                !p.is_alphanumeric()
                    || (p.is_lowercase() && c.is_uppercase())
                    || (p.is_alphabetic() && c.is_ascii_digit())
                    || (p.is_ascii_digit() && c.is_alphabetic())
            }
        };
        if start && c.is_alphanumeric() && lower[i..].starts_with(term) {
            return true;
        }
        prev = Some(c);
    }
    false
}

/// A query word as it is matched: a plural `s` dropped (`arguments` → `argument`), since a
/// word is matched by its START and the singular is a prefix of both spellings.  Short
/// words and `ss` endings (`css`, `class`) are left alone.
fn stem(term: &str) -> &str {
    if term.len() > 3 && term.ends_with('s') && !term.ends_with("ss") {
        &term[..term.len() - 1]
    } else {
        term
    }
}

/// The name an item declares: `area` for `pub fn area(self: Shape) -> float`, `Rect` for
/// `pub struct Rect { … }`.
fn item_name(sig: &str) -> &str {
    let rest = sig.strip_prefix("pub ").unwrap_or(sig);
    let rest = rest.split_once(' ').map_or(rest, |(_, r)| r);
    let end = rest
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    &rest[..end]
}

/// How well one item answers every term of the (lowercase) query, or `None` when a term
/// is missing from it (AND semantics, as before).  Per term: the item's NAME counts most
/// (8 exact, 6 a word of it), then its signature (3), then its doc (1).
fn item_score(item: &ApiItem, q: &str) -> Option<u32> {
    let (score, matched, terms) = item_terms(item, q);
    (terms > 0 && matched == terms).then_some(score)
}

/// Per-term scoring of one item: `(score over the words it has, how many it has, how
/// many the query has)`.
fn item_terms(item: &ApiItem, q: &str) -> (u32, usize, usize) {
    let name = item_name(&item.sig);
    let (mut score, mut matched, mut terms) = (0, 0, 0);
    for term in q.split_whitespace() {
        terms += 1;
        let t = stem(term);
        let s = if name.eq_ignore_ascii_case(term) || name.eq_ignore_ascii_case(t) {
            8
        } else if word_start_hit(name, t) {
            6
        } else if word_start_hit(&item.sig, t) {
            3
        } else {
            u32::from(word_start_hit(&item.doc, t))
        };
        if s > 0 {
            matched += 1;
            score += s;
        }
    }
    (score, matched, terms)
}

/// The items of `api` that answer the query, best first, and the best item's score.
/// `need` is how many query words an item must have: all of them, or — for the closest
/// matches when nothing has all — fewer.
fn matching_items(api: &[ApiItem], q: &str, need: usize) -> (Vec<ApiItem>, u32) {
    let mut scored: Vec<(u32, &ApiItem)> = api
        .iter()
        .filter_map(|a| {
            let (s, matched, terms) = item_terms(a, q);
            (terms > 0 && matched >= need).then_some((s, a))
        })
        .collect();
    // Stable: equal scores keep source order.
    scored.sort_by_key(|s| std::cmp::Reverse(s.0));
    let best = scored.first().map_or(0, |s| s.0);
    (scored.into_iter().map(|(_, a)| a.clone()).collect(), best)
}

/// Function-aware search (S6–S9): rank packages by metadata AND surface the
/// individual functions matching `query`, across the registry `index` and the
/// embedded `stdlib` API.  `query` must be lowercased by the caller.
///
/// An exact package name ranks first, then a name prefix; every other hit — a matching
/// function or a matching description — is ordered by relevance: each query word found
/// in the package's name, description or categories is worth 10, then the best matching
/// item's [`item_score`], then one point per matching item up to five, so a package that
/// DESCRIBES itself with the query words (`imaging` for "load png", `time` for "format
/// date") outranks one whose docs merely mention them.  The stdlib competes on its items
/// alone; ties go alphabetical.  An empty query lists every package (no functions).
#[must_use]
pub fn search_results(index: &RegistryIndex, stdlib: &[ApiItem], query: &str) -> Vec<SearchResult> {
    let words = query.split_whitespace().count();
    ranked_results(index, stdlib, query, words)
}

/// The closest matches when [`search_results`] finds nothing: the hits that have the
/// most query words, fewer than all, ranked the same way.  `loft search command line
/// arguments` has no item with all three words; a reader is better served by the
/// argument parser than by an empty answer.  Empty for a one-word query.
#[must_use]
pub fn closest_results(
    index: &RegistryIndex,
    stdlib: &[ApiItem],
    query: &str,
) -> Vec<SearchResult> {
    let words = query.split_whitespace().count();
    for need in (1..words).rev() {
        let r = ranked_results(index, stdlib, query, need);
        if !r.is_empty() {
            return r;
        }
    }
    Vec::new()
}

fn ranked_results(
    index: &RegistryIndex,
    stdlib: &[ApiItem],
    query: &str,
    need: usize,
) -> Vec<SearchResult> {
    let mut out: Vec<SearchResult> = Vec::new();
    let terms: Vec<&str> = query.split_whitespace().collect();
    // The stdlib is surfaced ONLY by a function match: it has no package name or
    // description to query, and an empty query lists registry packages.
    if !query.is_empty() {
        let (fns, best) = matching_items(stdlib, query, need);
        if !fns.is_empty() {
            let breadth = fns.len().min(5) as u32;
            out.push(SearchResult {
                name: "stdlib".to_string(),
                version: String::new(),
                is_stdlib: true,
                description: None,
                categories: Vec::new(),
                auto_use: false,
                fns,
                tier: 2,
                score: best + breadth,
            });
        }
    }
    for pkg in index.packages.values() {
        let name = pkg.name.to_ascii_lowercase();
        let latest = find_best_version(pkg, "*", false);
        let (fns, best) = if query.is_empty() {
            (Vec::new(), 0)
        } else {
            latest.map_or_else(|| (Vec::new(), 0), |v| matching_items(&v.api, query, need))
        };
        let description = pkg.description.as_deref().unwrap_or("");
        let meta_hit = |term: &str| {
            let term = stem(term);
            word_start_hit(&pkg.name, term)
                || word_start_hit(description, term)
                || pkg.categories.iter().any(|c| word_start_hit(c, term))
        };
        let meta_terms = terms.iter().filter(|t| meta_hit(t)).count() as u32;
        let meta = !terms.is_empty() && meta_terms as usize >= need;
        let tier = if query.is_empty() {
            3
        } else if name == query {
            0
        } else if name.starts_with(query) {
            1
        } else if !fns.is_empty() {
            2
        } else if meta {
            3
        } else {
            continue;
        };
        let breadth = fns.len().min(5) as u32;
        out.push(SearchResult {
            name: pkg.name.clone(),
            version: latest.map_or_else(|| "(no stable version)".to_string(), |v| v.semver.clone()),
            is_stdlib: false,
            description: pkg.description.clone(),
            categories: pkg.categories.clone(),
            auto_use: latest.is_some_and(|v| !v.triggers.is_empty()),
            fns,
            tier,
            score: meta_terms * 10 + best + breadth,
        });
    }
    // A function hit (tier 2) and a description-only hit (tier 3) compete on score.
    out.sort_by(|a, b| {
        a.tier
            .min(2)
            .cmp(&b.tier.min(2))
            .then_with(|| b.score.cmp(&a.score))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

// ── Tests ─────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// @C166 — the floor a library's range names: the lower bound of `>=`, `^` and `~`
    /// alike, padded to three parts; nothing for a pin, `*`, or a range with no lower bound.
    #[test]
    fn a_ranges_api_line_floor_is_its_lower_bound() {
        assert_eq!(api_line_floor(">=0.9.0").as_deref(), Some("0.9.0"));
        assert_eq!(api_line_floor(">=0.9").as_deref(), Some("0.9.0"));
        assert_eq!(api_line_floor("^0.4").as_deref(), Some("0.4.0"));
        assert_eq!(api_line_floor("~1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(api_line_floor(">=0.1, <0.3").as_deref(), Some("0.1.0"));
        assert_eq!(api_line_floor("<0.3, >=0.2.1").as_deref(), Some("0.2.1"));
        assert_eq!(
            api_line_floor("0.9.12"),
            None,
            "an exact pin has chosen already"
        );
        assert_eq!(api_line_floor("=0.9.12"), None);
        assert_eq!(api_line_floor("*"), None);
        assert_eq!(api_line_floor("<0.3"), None);
    }

    /// A DEPRECATED release is held for a pin and skipped by a range, as a yanked one is: `g`
    /// 0.9.12 (Rust only) is what `0.9.12` names, never what `>=0.9.0` or `*` lands on, and the
    /// API-line choice falls back past it to the newest that is not deprecated.
    #[test]
    fn a_deprecated_release_is_held_for_a_pin_and_skipped_by_a_range() {
        let parsed = parse_index(
            r#"{"schema_version": 1, "updated": "x", "packages": {"g": {"yanked": [], "versions": {
              "0.9.12": {"url": "u", "sha256": "s", "size": 1, "loft": ">=0.8", "published": "p",
                         "api_compatible_with": "0.4.2", "deprecated": "Rust only"},
              "0.12.1": {"url": "u", "sha256": "s", "size": 1, "loft": ">=0.8", "published": "p",
                         "api_compatible_with": "0.12.0"}}}}}"#,
        )
        .expect("parses");
        let g = &parsed.packages["g"];
        assert_eq!(
            g.versions["0.9.12"].deprecated.as_deref(),
            Some("Rust only")
        );
        let pick = |c: &str| find_best_version(g, c, false).map(|v| v.semver.clone());
        assert_eq!(
            pick("0.9.12").as_deref(),
            Some("0.9.12"),
            "an exact pin still resolves it"
        );
        assert_eq!(pick(">=0.9.0").as_deref(), Some("0.12.1"));
        assert_eq!(pick("*").as_deref(), Some("0.12.1"));
        assert_eq!(
            pick("^0.9"),
            None,
            "a range only it satisfies resolves nothing"
        );
        assert_eq!(
            find_in_api_line(g, ">=0.9.0", false, Some("0.9.0"), &|_| None)
                .best
                .map(|v| v.semver.as_str()),
            Some("0.12.1"),
            "nothing buildable is left in the line, so the newest"
        );
        // loft#3023 — the lower bound names the deprecated release itself.  It is no lock.
        for bound in ["0.9.12", "0.9.0"] {
            assert_eq!(
                find_in_api_line(g, &format!(">={bound}"), false, Some(bound), &|_| None)
                    .best
                    .map(|v| v.semver.as_str()),
                Some("0.12.1"),
                "a range from {bound} on"
            );
        }
    }

    // ── One bad entry must not take the registry down ─────────────────────────────
    //
    // The index is ONE document serving every client, so the blast radius of a
    // publishing mistake is the whole ecosystem unless parsing is per-package.
    // These pin both halves: the healthy packages survive, and the damage is
    // reported rather than swallowed.

    /// A well-formed package beside one whose version omits a mandatory field:
    /// the healthy package resolves while the malformed entry is recorded in `skipped`.
    #[test]
    fn a_malformed_package_is_skipped_not_fatal() {
        let doc = r#"{
          "schema_version": 1, "updated": "2026-07-31T00:00:00Z",
          "packages": {
            "regex": { "versions": { "0.1.0": {
                "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                "published": "2026-05-31T00:00:00Z" } } },
            "broken": { "versions": { "2026.7.2": {
                "published": "2026-07-21T00:00:00Z" } } }
          }
        }"#;
        let idx = parse_index(doc).expect("a malformed entry must not reject the index");
        assert!(
            idx.packages.contains_key("regex"),
            "the healthy package must still resolve"
        );
        assert!(
            !idx.packages.contains_key("broken"),
            "the malformed package must not be offered"
        );
        assert_eq!(
            idx.skipped.len(),
            1,
            "the damage must be reported, not swallowed"
        );
        assert!(
            idx.skipped[0].contains("broken") && idx.skipped[0].contains("url"),
            "the report must name the package and the missing field: {:?}",
            idx.skipped[0]
        );
    }

    /// A `loft` release's row names the library artifacts it built, by
    /// `<package>@<version>` and triple, each with the loft that built it and its stem; the
    /// running loft finds its own release's, and an entry without these fields reads them as
    /// absent.
    #[test]
    fn a_release_row_names_the_library_artifacts_it_built() {
        let running = crate::manifest::LOFT_RUNNING_VERSION;
        let doc = format!(
            r#"{{
          "schema_version": 1, "updated": "2026-10-22T00:00:00Z",
          "packages": {{
            "loft": {{ "versions": {{ "{running}": {{
                "url": "u", "sha256": "s", "size": 1, "loft": ">=0",
                "published": "2026-10-22T00:00:00Z",
                "artifacts": {{ "calc@0.2.0": {{
                  "x86_64-unknown-linux-gnu": {{ "url": "b", "sha256": "h",
                    "loft_exe_id": "12345678901234567890",
                    "stem": "loft_auto_calc_0_2_0_00ff00ff00ff00ff" }} }} }} }} }} }},
            "calc": {{ "versions": {{ "0.2.0": {{
                "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                "published": "2026-10-22T00:00:00Z",
                "binaries": {{
                  "aarch64-apple-darwin": {{ "url": "c", "sha256": "i", "loft_ffi_fp": "7" }}
                }} }} }} }}
          }}
        }}"#
        );
        let idx = parse_index(&doc).expect("index parses");
        let auto = idx
            .release_artifact("calc", "0.2.0", "x86_64-unknown-linux-gnu")
            .expect("the running loft's release names calc's artifact");
        assert_eq!(auto.loft_exe_id, Some(12_345_678_901_234_567_890));
        assert_eq!(
            auto.stem.as_deref(),
            Some("loft_auto_calc_0_2_0_00ff00ff00ff00ff")
        );
        assert!(
            idx.release_artifact("calc", "0.2.1", "x86_64-unknown-linux-gnu")
                .is_none()
        );
        assert!(
            idx.release_artifact("calc", "0.2.0", "aarch64-apple-darwin")
                .is_none()
        );
        let old = &idx.packages["calc"].versions["0.2.0"].binaries["aarch64-apple-darwin"];
        assert_eq!((old.loft_exe_id, old.stem.as_deref()), (None, None));
        assert_eq!(old.loft_ffi_fp, Some(7));
    }

    /// The control: a clean index reports nothing skipped.  Without it, a parser
    /// that skipped EVERYTHING would also satisfy the test above.
    #[test]
    fn a_clean_index_skips_nothing() {
        let doc = r#"{
          "schema_version": 1, "updated": "2026-07-31T00:00:00Z",
          "packages": { "regex": { "versions": { "0.1.0": {
              "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
              "published": "2026-05-31T00:00:00Z" } } } }
        }"#;
        let idx = parse_index(doc).expect("parse");
        assert!(idx.skipped.is_empty(), "clean index: {:?}", idx.skipped);
        assert_eq!(idx.packages.len(), 1);
    }

    /// Tolerance is per-PACKAGE, not per-document: a structurally broken index
    /// (bad JSON, wrong schema_version) is still fatal, because then nothing in it
    /// can be trusted to mean what it says.
    #[test]
    fn a_structurally_broken_index_is_still_fatal() {
        assert!(parse_index("not json at all").is_err());
        assert!(
            parse_index(r#"{"schema_version": 99, "packages": {}}"#).is_err(),
            "an unsupported schema_version must not be parsed leniently"
        );
        assert!(
            parse_index(r#"{"packages": {}}"#).is_err(),
            "a missing schema_version must stay fatal"
        );
    }

    #[test]
    fn rank_hits_orders_exact_prefix_then_description() {
        use std::collections::BTreeMap;
        let mk = |name: &str, desc: &str| Package {
            name: name.to_string(),
            description: Some(desc.to_string()),
            homepage: None,
            categories: Vec::new(),
            yanked: Vec::new(),
            versions: BTreeMap::new(),
        };
        let mut packages = BTreeMap::new();
        packages.insert("stringy".to_string(), mk("stringy", "text manipulation")); // desc hit
        packages.insert("text".to_string(), mk("text", "string ops")); // exact
        packages.insert("text_utils".to_string(), mk("text_utils", "helpers")); // prefix
        let index = RegistryIndex {
            schema_version: 1,
            updated: String::new(),
            packages,
            skipped: Vec::new(),
        };
        let ranked: Vec<&str> = rank_hits(&index, "text")
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(ranked, ["text", "text_utils", "stringy"]);
    }

    const SAMPLE: &str = r#"{
        "schema_version": 1,
        "updated": "2026-05-24T08:00:00Z",
        "packages": {
            "crypto": {
                "description": "SHA-256 etc.",
                "categories": ["crypto"],
                "yanked": ["0.1.0"],
                "versions": {
                    "0.1.0": {
                        "url": "https://example.com/crypto-0.1.0.tar.gz",
                        "sha256": "abc",
                        "size": 100,
                        "loft": ">=0.8",
                        "published": "2026-05-01T00:00:00Z"
                    },
                    "0.1.1": {
                        "url": "https://example.com/crypto-0.1.1.tar.gz",
                        "sha256": "def",
                        "size": 110,
                        "loft": ">=0.8",
                        "deps": {"hash": ">=0.1"},
                        "published": "2026-05-15T00:00:00Z"
                    },
                    "0.2.0-beta": {
                        "url": "https://example.com/crypto-0.2.0-beta.tar.gz",
                        "sha256": "ghi",
                        "size": 120,
                        "loft": ">=0.8",
                        "prerelease": true,
                        "published": "2026-05-20T00:00:00Z"
                    }
                }
            }
        }
    }"#;

    /// `render_catalog` lists each package with its latest STABLE version
    /// (yanked + prereleases skipped) + description — the agent discovery view.
    #[test]
    fn render_catalog_shows_latest_stable() {
        let index = parse_index(SAMPLE).expect("parse SAMPLE");
        let cat = render_catalog(&index);
        assert!(
            cat.contains("# loft registry — 1 available packages"),
            "header/count: {cat}"
        );
        // 0.1.0 is yanked, 0.2.0-beta is prerelease → latest stable is 0.1.1.
        assert!(
            cat.contains("crypto 0.1.1 — SHA-256 etc."),
            "latest-stable + description line: {cat}"
        );
    }

    #[test]
    fn parses_triggers_field() {
        let doc = r#"{
            "schema_version": 1,
            "updated": "2026-05-31T00:00:00Z",
            "packages": {
                "regex": {
                    "description": "regex",
                    "categories": [],
                    "yanked": [],
                    "versions": {
                        "0.1.0": {
                            "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                            "triggers": ["matches:text", "regex_find:text"],
                            "published": "2026-05-31T00:00:00Z"
                        }
                    }
                }
            }
        }"#;
        let idx = parse_index(doc).expect("parse");
        let v = &idx.packages["regex"].versions["0.1.0"];
        assert_eq!(
            v.triggers,
            vec!["matches:text".to_string(), "regex_find:text".to_string()]
        );
    }

    #[test]
    fn trigger_providers_unique_maps_ambiguous_omits() {
        // `matches` is on text in two DISTINCT packages → receiver-blind
        // pre-scan can't choose → omitted.  `regex_find` is unique → mapped.
        // `slugify` lives in two VERSIONS of one package → collapses, mapped.
        let doc = r#"{
            "schema_version": 1,
            "updated": "2026-05-31T00:00:00Z",
            "packages": {
                "regex": {
                    "categories": [], "yanked": [],
                    "versions": {
                        "0.1.0": {
                            "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                            "triggers": ["matches:text", "regex_find:text"],
                            "published": "2026-05-31T00:00:00Z"
                        }
                    }
                },
                "glob": {
                    "categories": [], "yanked": [],
                    "versions": {
                        "0.2.0": {
                            "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                            "triggers": ["matches:text"],
                            "published": "2026-05-31T00:00:00Z"
                        }
                    }
                },
                "slug": {
                    "categories": [], "yanked": [],
                    "versions": {
                        "0.1.0": {
                            "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                            "triggers": ["slugify:text"],
                            "published": "2026-05-31T00:00:00Z"
                        },
                        "0.2.0": {
                            "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                            "triggers": ["slugify:text"],
                            "published": "2026-05-31T00:00:00Z"
                        }
                    }
                }
            }
        }"#;
        let idx = parse_index(doc).expect("parse");
        let map = trigger_providers(&idx);
        assert_eq!(map.get("regex_find"), Some(&"regex".to_string()));
        assert_eq!(map.get("slugify"), Some(&"slug".to_string()));
        assert_eq!(map.get("matches"), None, "ambiguous method must be omitted");
        // …and kept with its providers, for the refusal that names them (loft#2094).
        let ambiguous = ambiguous_trigger_providers(&idx);
        assert_eq!(
            ambiguous.get("matches").map(String::as_str),
            Some("glob,regex")
        );
        assert_eq!(ambiguous.len(), 1, "only the shared name: {ambiguous:?}");
    }

    /// The newest loadable release speaks for a package: a spelling an older release carried
    /// and the current one dropped is no trigger, nor is one only a yanked, a prerelease or a
    /// floor-refused release carries.
    #[test]
    fn the_catalog_maps_follow_the_newest_loadable_release() {
        let idx = parse_index(
            r#"{ "schema_version": 1, "updated": "x", "packages": {
                "regex": { "categories": [], "yanked": ["0.3.0"], "versions": {
                    "0.1.0": { "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                        "triggers": ["matches:text", "regex_find:text", "mk:fn"], "published": "x" },
                    "0.2.0": { "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                        "triggers": ["matches:text", "search:text", "build:fn"], "published": "x" },
                    "0.3.0": { "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                        "triggers": ["capture:text"], "published": "x" },
                    "0.4.0-beta": { "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                        "prerelease": true, "triggers": ["named:text"], "published": "x" },
                    "9.0.0": { "url": "u", "sha256": "s", "size": 1, "loft": ">=9999.1.0",
                        "triggers": ["future:text"], "published": "x" } } },
                "gone": { "categories": [], "yanked": ["0.1.0"], "versions": {
                    "0.1.0": { "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                        "triggers": ["slugify:text"], "published": "x" } } } } }"#,
        )
        .expect("parse");
        let methods = trigger_providers(&idx);
        assert_eq!(methods.get("search").map(String::as_str), Some("regex"));
        assert_eq!(methods.get("matches").map(String::as_str), Some("regex"));
        for retired in ["regex_find", "capture", "named", "future", "slugify"] {
            assert!(
                !methods.contains_key(retired),
                "{retired} is not the newest release's"
            );
        }
        let builders = builder_providers(&idx);
        assert_eq!(builders.get("build").map(String::as_str), Some("regex"));
        assert!(
            !builders.contains_key("mk"),
            "a dropped builder is no trigger"
        );
    }

    /// A `"set:fn"` entry is a builder: it answers a bare `set(…)`, never a `.set(` method,
    /// and the two maps keep apart.
    #[test]
    fn a_builder_entry_feeds_the_builder_map_and_not_the_method_map() {
        let idx = parse_index(
            r#"{ "schema_version": 1, "updated": "x", "packages": {
                "script": { "categories": [], "yanked": [], "versions": { "0.2.0": {
                        "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                        "triggers": ["set:fn", "has:sorted<Word[key]>"], "published": "x" } } },
                "other": { "categories": [], "yanked": [], "versions": { "0.1.0": {
                        "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                        "triggers": ["set:text"], "published": "x" } } } } }"#,
        )
        .expect("parse");
        let builders = builder_providers(&idx);
        assert_eq!(builders.get("set").map(String::as_str), Some("script"));
        assert!(!builders.contains_key("has"), "a method is not a builder");
        let methods = trigger_providers(&idx);
        assert_eq!(
            methods.get("set").map(String::as_str),
            Some("other"),
            "the builder does not make `.set(` ambiguous"
        );
        assert_eq!(methods.get("has").map(String::as_str), Some("script"));
    }

    #[test]
    fn trigger_owners_maps_each_trigger_to_its_package() {
        // Full `method:receiver` -> package map, used by the publish pre-check.
        // The same package across two versions collapses to one owner.
        let doc = r#"{
            "schema_version": 1, "updated": "x",
            "packages": {
                "regex": { "categories": [], "yanked": [], "versions": {
                    "0.1.0": { "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                        "triggers": ["matches:text"], "published": "x" },
                    "0.2.0": { "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                        "triggers": ["matches:text", "regex_find:text"], "published": "x" } } },
                "slug": { "categories": [], "yanked": [], "versions": {
                    "0.1.0": { "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                        "triggers": ["slugify:text"], "published": "x" } } }
            }
        }"#;
        let idx = parse_index(doc).expect("parse");
        let owners = trigger_owners(&idx);
        assert_eq!(owners.get("matches:text"), Some(&"regex".to_string()));
        assert_eq!(owners.get("regex_find:text"), Some(&"regex".to_string()));
        assert_eq!(owners.get("slugify:text"), Some(&"slug".to_string()));
        assert_eq!(owners.get("nope:text"), None);
    }

    #[test]
    fn parses_sample_index() {
        let idx = parse_index(SAMPLE).expect("parse");
        assert_eq!(idx.schema_version, 1);
        let crypto = idx.packages.get("crypto").expect("crypto");
        assert_eq!(crypto.categories, vec!["crypto"]);
        assert_eq!(crypto.yanked, vec!["0.1.0"]);
        assert_eq!(crypto.versions.len(), 3);
        let v_011 = crypto.versions.get("0.1.1").expect("0.1.1");
        assert_eq!(v_011.url, "https://example.com/crypto-0.1.1.tar.gz");
        assert_eq!(v_011.size, 110);
        assert_eq!(v_011.deps.get("hash"), Some(&">=0.1".to_string()));
    }

    #[test]
    fn rejects_wrong_schema_version() {
        let bad = r#"{"schema_version": 999, "updated": "x", "packages": {}}"#;
        assert!(parse_index(bad).is_err());
    }

    /// Four releases across one declared break, plus a package that declares
    /// nothing — the two halves compatibility filtering must satisfy at once.
    ///
    /// `lib` 0.3.0 raises `api_compatible_with` to itself, so 0.3.0 and 0.4.0
    /// are drop-ins only for consumers already on 0.3.0 or later.  `legacy`
    /// omits `api_compatible_with`, exercising the unconstrained case.
    const FLOORS: &str = r#"{
        "schema_version": 1,
        "updated": "2026-07-28T08:00:00Z",
        "packages": {
            "lib": {
                "categories": [], "yanked": [],
                "versions": {
                    "0.1.0": {"url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p"},
                    "0.2.0": {"url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p",
                              "api_compatible_with":"0.1.0"},
                    "0.3.0": {"url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p",
                              "api_compatible_with":"0.3.0"},
                    "0.4.0": {"url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p",
                              "api_compatible_with":"0.3.0"}
                }
            },
            "legacy": {
                "categories": [], "yanked": [],
                "versions": {
                    "0.1.0": {"url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p"},
                    "0.4.0": {"url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p"}
                }
            }
        }
    }"#;

    /// loft#2836 — a drop-in whose dependency needs a release past the one kept for it is
    /// passed over: `host` 0.1.2 declares itself a drop-in for 0.1.1, but needs `core`
    /// >=0.5.0 while the resolution keeps `core` 0.4.3.
    #[test]
    fn a_drop_in_that_needs_a_withheld_dependency_is_passed_over() {
        let idx = parse_index(
            r#"{"schema_version": 1, "updated": "2026-12-07T00:00:00Z", "packages": {
              "host": {"categories": [], "yanked": [], "versions": {
                "0.1.1": {"url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p",
                          "api_compatible_with":"0.1.1","deps":{"core":">=0.4.1"}},
                "0.1.2": {"url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p",
                          "api_compatible_with":"0.1.1","deps":{"core":">=0.5.0"}}}}}}"#,
        )
        .expect("parse");
        let host = idx.packages.get("host").expect("host");
        let pick = |kept: Option<&str>| {
            let k = kept.map(str::to_string);
            let r = find_compatible_version_kept(host, "*", false, Some("0.1.1"), &|d| {
                (d == "core").then(|| k.clone()).flatten()
            });
            (
                r.best.map(|v| v.semver.clone()).unwrap_or_default(),
                r.dragging
                    .iter()
                    .map(|(v, d, c)| format!("{} {d} {c}", v.semver))
                    .collect::<Vec<_>>(),
            )
        };
        // `core` kept at 0.4.3: 0.1.2 would drag it to 0.5, so 0.1.1 stays, and the note
        // names why.
        assert_eq!(
            pick(Some("0.4.3")),
            ("0.1.1".to_string(), vec!["0.1.2 core >=0.5.0".to_string()])
        );
        // `core` kept at 0.5.0, or not kept at all: 0.1.2 is a drop-in.
        assert_eq!(pick(Some("0.5.0")), ("0.1.2".to_string(), vec![]));
        assert_eq!(pick(None), ("0.1.2".to_string(), vec![]));
    }

    /// @C166 — a published library's range stays in its floor's API line, and in that line a
    /// release whose own dependency needs a base past the one the resolution keeps is passed
    /// over: `graphics` 0.15.0 keeps `gpu` 0.5.0 (its floor's line; 0.6.0 declared a break), so
    /// its `gpu_gl >=0.3.7` lands on 0.3.8, never on the 0.3.9 that needs `gpu >=0.6.0` and does
    /// not compile against 0.5.0 (registry-validation on `input` 0.3.4).
    #[test]
    fn a_library_held_on_an_older_base_takes_the_dependents_that_build_against_it() {
        let idx = parse_index(
            r#"{"schema_version": 1, "updated": "2026-12-09T00:00:00Z", "packages": {
              "gpu_gl": {"categories": [], "yanked": [], "versions": {
                "0.3.7": {"url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p",
                          "api_compatible_with":"0.1.0","deps":{"gpu":">=0.5.0"}},
                "0.3.8": {"url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p",
                          "api_compatible_with":"0.1.0","deps":{"gpu":">=0.5.0"}},
                "0.3.9": {"url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p",
                          "api_compatible_with":"0.1.0","deps":{"gpu":">=0.6.0"}}}}}}"#,
        )
        .expect("parse");
        let gl = idx.packages.get("gpu_gl").expect("gpu_gl");
        let pick = |kept_gpu: Option<&str>| {
            let k = kept_gpu.map(str::to_string);
            let r = find_in_api_line(gl, ">=0.3.7", false, Some("0.3.7"), &|d| {
                (d == "gpu").then(|| k.clone()).flatten()
            });
            (
                r.best.map(|v| v.semver.clone()).unwrap_or_default(),
                r.dragging
                    .iter()
                    .map(|(v, d, c)| format!("{} {d} {c}", v.semver))
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            pick(Some("0.5.0")),
            ("0.3.8".to_string(), vec!["0.3.9 gpu >=0.6.0".to_string()]),
            "gpu kept at 0.5.0: the newest gpu_gl that builds against it"
        );
        assert_eq!(pick(Some("0.6.0")), ("0.3.9".to_string(), vec![]));
        assert_eq!(
            pick(None),
            ("0.3.9".to_string(), vec![]),
            "nothing kept constrains nothing"
        );
    }

    /// Step 6: an upgrade stops below a declared break, and says which releases
    /// it stopped below.
    #[test]
    fn resolution_honours_declared_floors() {
        let idx = parse_index(FLOORS).expect("parse");
        let lib = idx.packages.get("lib").expect("lib");
        let resolve = |held: Option<&str>| {
            let r = find_compatible_version(lib, "*", false, held);
            (
                r.best.map(|v| v.semver.clone()).unwrap_or_default(),
                r.withheld
                    .iter()
                    .map(|v| v.semver.clone())
                    .collect::<Vec<_>>(),
            )
        };

        // A FRESH install has no old call sites to protect, so it takes the
        // newest.  Constraining here would hand a first-time user an ancient
        // release because the library broke compatibility three versions ago.
        assert_eq!(resolve(None), ("0.4.0".to_string(), vec![]));

        // Held below the break: stop at the last drop-in, and name BOTH
        // releases that were passed over, newest first.
        assert_eq!(
            resolve(Some("0.1.0")),
            (
                "0.2.0".to_string(),
                vec!["0.4.0".to_string(), "0.3.0".to_string()]
            )
        );
        assert_eq!(
            resolve(Some("0.2.0")),
            (
                "0.2.0".to_string(),
                vec!["0.4.0".to_string(), "0.3.0".to_string()]
            )
        );

        // Held AT or past the break: the newest is a declared drop-in again,
        // and nothing is withheld.
        assert_eq!(resolve(Some("0.3.0")), ("0.4.0".to_string(), vec![]));
        assert_eq!(resolve(Some("0.4.0")), ("0.4.0".to_string(), vec![]));
    }

    /// A version that declares no floor has promised nothing, so nothing is
    /// enforced.  This is what keeps step 6 inert for every version published
    /// before the contract existed — without it, landing the resolver change
    /// would silently alter what every consumer in the registry resolves to.
    #[test]
    fn resolution_is_inert_without_declared_floors() {
        let idx = parse_index(FLOORS).expect("parse");
        let legacy = idx.packages.get("legacy").expect("legacy");
        let r = find_compatible_version(legacy, "*", false, Some("0.1.0"));
        assert_eq!(r.best.map(|v| v.semver.as_str()), Some("0.4.0"));
        assert!(r.withheld.is_empty());
        // Identical to the pre-step-6 answer, which is the actual claim.
        assert_eq!(
            r.best.map(|v| &v.semver),
            find_best_version(legacy, "*", false).map(|v| &v.semver)
        );
    }

    /// An exact pin names ONE release, so the caller has already chosen.
    #[test]
    fn an_exact_pin_crosses_a_declared_break() {
        let idx = parse_index(FLOORS).expect("parse");
        let lib = idx.packages.get("lib").expect("lib");
        // Both spellings of one release: the bare pin a lockfile writes and the `=` pin a
        // manifest writes.  The `=` spelling was filtered by the held version and answered
        // no version at all.
        for pin in ["0.4.0", "=0.4.0", " = 0.4.0"] {
            let r = find_compatible_version(lib, pin, false, Some("0.1.0"));
            assert_eq!(r.best.map(|v| v.semver.as_str()), Some("0.4.0"), "`{pin}`");
            assert!(r.withheld.is_empty(), "`{pin}`");
        }
        // A range is not a pin: the held version still keeps the declared break back.
        let r = find_compatible_version(lib, ">=0.1.0", false, Some("0.1.0"));
        assert_ne!(r.best.map(|v| v.semver.as_str()), Some("0.4.0"));
    }

    /// A lock that holds a DEPRECATED release still resolves it: the release past the break
    /// is withheld as for any holder, and the deprecated one is kept rather than leaving
    /// nothing, so the install goes on and its note says why it will not build.  A drop-in
    /// that is not deprecated still wins over it.
    #[test]
    fn a_lock_holding_a_deprecated_release_keeps_it() {
        let parsed = parse_index(
            r#"{"schema_version": 1, "updated": "x", "packages": {"g": {"yanked": [], "versions": {
              "0.9.4": {"url": "u", "sha256": "s", "size": 1, "loft": ">=0.8", "published": "p",
                        "api_compatible_with": "0.9.0", "deprecated": "Rust only"},
              "0.9.12": {"url": "u", "sha256": "s", "size": 1, "loft": ">=0.8", "published": "p",
                         "api_compatible_with": "0.9.0", "deprecated": "Rust only"},
              "0.12.1": {"url": "u", "sha256": "s", "size": 1, "loft": ">=0.8", "published": "p",
                         "api_compatible_with": "0.12.0"}}}}}"#,
        )
        .expect("parses");
        let g = &parsed.packages["g"];
        let r = find_compatible_version(g, ">=0.5", false, Some("0.9.4"));
        assert_eq!(
            r.best.map(|v| v.semver.as_str()),
            Some("0.9.4"),
            "the lock's own release"
        );
        assert_eq!(
            r.withheld
                .iter()
                .map(|v| v.semver.as_str())
                .collect::<Vec<_>>(),
            vec!["0.12.1"]
        );
        // Another deprecated release in the line is not taken in its place.
        assert_eq!(
            find_compatible_version(g, ">=0.5", false, Some("0.9.0"))
                .best
                .map(|v| v.semver.as_str()),
            None
        );
        // A buildable drop-in in the line wins over the deprecated release the lock holds.
        let parsed = parse_index(
            r#"{"schema_version": 1, "updated": "x", "packages": {"g": {"yanked": [], "versions": {
              "0.9.4": {"url": "u", "sha256": "s", "size": 1, "loft": ">=0.8", "published": "p",
                        "api_compatible_with": "0.9.0", "deprecated": "Rust only"},
              "0.9.13": {"url": "u", "sha256": "s", "size": 1, "loft": ">=0.8", "published": "p",
                         "api_compatible_with": "0.9.0"}}}}}"#,
        )
        .expect("parses");
        let r = find_compatible_version(&parsed.packages["g"], ">=0.5", false, Some("0.9.4"));
        assert_eq!(r.best.map(|v| v.semver.as_str()), Some("0.9.13"));
    }

    /// A floor raised past the held release is the same deliberate step as a pin:
    /// the manifest already refuses what the lock holds.
    #[test]
    fn a_floor_past_the_held_release_crosses_a_declared_break() {
        let idx = parse_index(FLOORS).expect("parse");
        let lib = idx.packages.get("lib").expect("lib");
        let r = find_compatible_version(lib, ">=0.3.0", false, Some("0.1.0"));
        assert_eq!(r.best.map(|v| v.semver.as_str()), Some("0.4.0"));
        assert!(r.withheld.is_empty());
        // A floor the held release still satisfies asks for nothing new, so the
        // break is still honoured there.
        let r = find_compatible_version(lib, ">=0.1.0", false, Some("0.1.0"));
        assert_eq!(r.best.map(|v| v.semver.as_str()), Some("0.2.0"));
        assert_eq!(r.withheld.len(), 2);
    }

    /// The floors travel in the index, so a resolver reads a release's promise
    /// without downloading and unpacking its tarball.
    #[test]
    fn index_parses_both_compatibility_floors() {
        let idx = parse_index(FLOORS).expect("parse");
        let v = &idx.packages["lib"].versions["0.3.0"];
        assert_eq!(v.api_compatible_with.as_deref(), Some("0.3.0"));
        assert_eq!(
            idx.packages["lib"].versions["0.1.0"].api_compatible_with,
            None
        );
    }

    #[test]
    fn find_best_version_skips_yanked() {
        let idx = parse_index(SAMPLE).expect("parse");
        let crypto = idx.packages.get("crypto").expect("crypto");
        // 0.1.0 is yanked; 0.1.1 is non-prerelease; 0.2.0-beta is prerelease.
        let best = find_best_version(crypto, "^0.1", false).expect("Some");
        assert_eq!(best.semver, "0.1.1");
    }

    /// loft#1890 — a release whose `loft` floor the running loft does not meet is not a
    /// candidate: resolution answers the newest release this loft CAN load, as PACKAGES.md
    /// promises, instead of one the load then refuses.  The floor here (`>=9999.1`) is above
    /// every loft, the other (`>=0.8`) below every loft; an exact pin still names its release
    /// (the load says why it refuses), and a version with no floor stays a candidate.
    #[test]
    fn resolution_skips_a_release_this_loft_cannot_load() {
        let idx = parse_index(
            r#"{ "schema_version": 1, "updated": "2026-10-06T00:00:00Z", "packages": {
                "assets": { "description": "packs", "categories": ["io"], "yanked": [],
                  "versions": {
                    "0.3.1": { "url": "u", "sha256": "a", "size": 1, "loft": ">=0.8", "published": "2026-09-01T00:00:00Z" },
                    "0.4.1": { "url": "u", "sha256": "b", "size": 1, "loft": ">=9999.1", "published": "2026-10-06T00:00:00Z" }
                  } },
                "plain": { "description": "no floor", "categories": ["io"], "yanked": [],
                  "versions": {
                    "1.0.0": { "url": "u", "sha256": "c", "size": 1, "loft": "", "published": "2026-10-06T00:00:00Z" }
                  } }
            } }"#,
        )
        .expect("parse");
        let assets = idx.packages.get("assets").expect("assets");
        for c in ["*", ">=0.3", "^0.3"] {
            assert_eq!(
                find_best_version(assets, c, false).map(|v| v.semver.as_str()),
                Some("0.3.1"),
                "constraint `{c}` must pass over the release this loft cannot load"
            );
        }
        assert_eq!(
            find_best_version(assets, "^0.4", false).map(|v| v.semver.as_str()),
            None,
            "no loadable release in the range answers none, not the unloadable one"
        );
        assert_eq!(
            find_best_version(assets, "0.4.1", false).map(|v| v.semver.as_str()),
            Some("0.4.1"),
            "an exact pin still names its release; the load explains the refusal"
        );
        let held = find_compatible_version(assets, ">=0.3", false, Some("0.3.1"));
        assert_eq!(
            held.best.map(|v| v.semver.as_str()),
            Some("0.3.1"),
            "the held-version path agrees"
        );
        let plain = idx.packages.get("plain").expect("plain");
        assert_eq!(
            find_best_version(plain, "*", false).map(|v| v.semver.as_str()),
            Some("1.0.0"),
            "a version with no floor stays a candidate"
        );
    }

    /// A yanked version stays INSTALLABLE by exact pin — that is the whole reason
    /// `PKG_REGISTRY.md` keeps it listed. Skipping it here refused a version the index
    /// plainly carries (`loft install glb@0.1.1`), breaking every `loft.lock` pinned across a
    /// yank: the same retention promise `web 0.2.2` broke one layer down.
    #[test]
    fn an_exact_pin_still_resolves_a_yanked_version() {
        let idx = parse_index(SAMPLE).expect("parse");
        let crypto = idx.packages.get("crypto").expect("crypto");
        assert_eq!(
            find_best_version(crypto, "0.1.0", false).map(|v| v.semver.as_str()),
            Some("0.1.0"),
            "a lockfile pin to a yanked version must still resolve"
        );
        assert_eq!(
            find_best_version(crypto, "=0.1.0", false).map(|v| v.semver.as_str()),
            Some("0.1.0"),
            "a manifest's `=` pin to a yanked version must resolve too"
        );
        // ...while nothing that lets the RESOLVER choose ever picks one up.
        for c in ["*", "^0.1", ">=0.1"] {
            assert_ne!(
                find_best_version(crypto, c, false).map(|v| v.semver.as_str()),
                Some("0.1.0"),
                "constraint `{c}` must not select a yanked version"
            );
        }
    }

    #[test]
    fn find_best_version_allows_prerelease() {
        let idx = parse_index(SAMPLE).expect("parse");
        let crypto = idx.packages.get("crypto").expect("crypto");
        let best = find_best_version(crypto, "*", true).expect("Some");
        assert_eq!(best.semver, "0.2.0-beta");
    }

    #[test]
    fn find_best_version_skips_prerelease_by_default() {
        let idx = parse_index(SAMPLE).expect("parse");
        let crypto = idx.packages.get("crypto").expect("crypto");
        let best = find_best_version(crypto, "*", false).expect("Some");
        assert_eq!(best.semver, "0.1.1");
    }

    #[test]
    fn satisfies_caret() {
        assert!(satisfies("0.1.5", "^0.1.0"));
        assert!(satisfies("0.1.0", "^0.1.0"));
        assert!(!satisfies("0.2.0", "^0.1.0"));
        assert!(!satisfies("0.0.9", "^0.1.0"));
    }

    #[test]
    fn satisfies_range() {
        assert!(satisfies("0.2.5", ">=0.2, <0.3"));
        assert!(!satisfies("0.3.0", ">=0.2, <0.3"));
        assert!(!satisfies("0.1.9", ">=0.2, <0.3"));
    }

    #[test]
    fn satisfies_a_comma_list_whose_first_part_is_a_caret_or_tilde() {
        assert!(satisfies("0.1.3", "^0.1, <0.1.5"));
        assert!(!satisfies("0.1.6", "^0.1, <0.1.5"));
        assert!(satisfies("0.1.0", "^0.1, =0.1.0"));
        assert!(!satisfies("0.2.0", "^0.1, =0.2.0"));
        assert!(satisfies("0.1.4", "~0.1.2, >=0.1.4"));
        assert!(!satisfies("0.1.3", "~0.1.2, >=0.1.4"));
    }

    #[test]
    fn satisfies_star_or_empty() {
        assert!(satisfies("99.99.99", "*"));
        assert!(satisfies("99.99.99", ""));
    }

    #[test]
    fn compare_semver_basics() {
        use std::cmp::Ordering::*;
        assert_eq!(compare_semver("1.2.3", "1.2.3"), Equal);
        assert_eq!(compare_semver("1.2.3", "1.2.4"), Less);
        assert_eq!(compare_semver("1.3.0", "1.2.99"), Greater);
        assert_eq!(compare_semver("2.0.0", "1.99.99"), Greater);
    }

    #[test]
    fn cache_dir_uses_dot_loft() {
        let dir = cache_dir();
        assert!(dir.ends_with(".loft/registry"));
    }

    #[test]
    fn extract_dir_format() {
        let p = extract_dir("crypto", "0.1.0");
        assert!(p.ends_with("crypto-0.1.0"));
    }

    // ── The signed pair is read from one commit (loft#1991) ─────────────────

    const COMMIT_A: &str = "244a89024ed9dc929c7905aa0d422d5bfb0d29b6";
    const COMMIT_B: &str = "a5607a6d12c81137e109f19348a7a0e0fc87a73b";
    const COMMIT_C: &str = "d8c6f40ad84e9b52f544d8e1f88ab2f28b9e4802";

    /// One pkt-line: four hex digits counting themselves, then the payload.
    fn pkt(payload: &str) -> Vec<u8> {
        format!("{:04x}{payload}", payload.len() + 4).into_bytes()
    }

    /// A ref advertisement in the shape the host sends: the service line, a flush, the
    /// first ref carrying the capability list after a NUL, the rest, a flush.
    fn advertisement(refs: &[(&str, &str)]) -> Vec<u8> {
        let mut out = pkt("# service=git-upload-pack\n");
        out.extend_from_slice(b"0000");
        for (i, (commit, name)) in refs.iter().enumerate() {
            let caps = if i == 0 {
                "\0multi_ack thin-pack side-band"
            } else {
                ""
            };
            out.extend(pkt(&format!("{commit} {name}{caps}\n")));
        }
        out.extend_from_slice(b"0000");
        out
    }

    fn found(commit: &str, path: &str) -> (String, String) {
        (commit.to_string(), path.to_string())
    }

    #[test]
    fn a_branch_address_splits_at_the_branch_the_advertisement_lists() {
        let ad = advertisement(&[
            (COMMIT_A, "HEAD"),
            (COMMIT_A, "refs/heads/main"),
            (COMMIT_B, "refs/heads/submit-script-0.1.0"),
            (COMMIT_C, "refs/pull/1/head"),
        ]);
        assert_eq!(
            branch_commit(&ad, "main/index.json"),
            Some(found(COMMIT_A, "index.json"))
        );
        assert_eq!(
            branch_commit(&ad, "submit-script-0.1.0/submissions/s.json"),
            Some(found(COMMIT_B, "submissions/s.json"))
        );
        // Not a branch: a pull ref, a name nothing lists, and a branch with no file below.
        assert_eq!(branch_commit(&ad, "pull/1/head/index.json"), None);
        assert_eq!(branch_commit(&ad, "release/index.json"), None);
        assert_eq!(branch_commit(&ad, "main"), None);
        assert_eq!(branch_commit(&ad, "main/"), None);
    }

    #[test]
    fn a_branch_named_with_a_slash_wins_over_its_own_prefix() {
        let ad = advertisement(&[
            (COMMIT_A, "refs/heads/feature"),
            (COMMIT_B, "refs/heads/feature/x"),
            (COMMIT_C, "refs/heads/ma"),
        ]);
        assert_eq!(
            branch_commit(&ad, "feature/x/index.json"),
            Some(found(COMMIT_B, "index.json"))
        );
        assert_eq!(
            branch_commit(&ad, "feature/y/index.json"),
            Some(found(COMMIT_A, "y/index.json"))
        );
        // `ma` is the start of `main/…` and not a path component of it.
        assert_eq!(branch_commit(&ad, "main/index.json"), None);
    }

    #[test]
    fn a_tag_or_a_malformed_commit_is_never_the_branch() {
        let sha256 = "a".repeat(64);
        let ad = advertisement(&[
            (COMMIT_A, "refs/tags/main"),
            ("not-a-commit-id", "refs/heads/main"),
            (&sha256, "refs/heads/wide"),
        ]);
        assert_eq!(branch_commit(&ad, "main/index.json"), None);
        assert_eq!(
            branch_commit(&ad, "wide/index.json"),
            Some(found(&sha256, "index.json"))
        );
    }

    #[test]
    fn a_half_read_advertisement_picks_no_commit() {
        let whole = advertisement(&[(COMMIT_A, "refs/heads/main"), (COMMIT_B, "refs/heads/next")]);
        assert_eq!(
            branch_commit(&whole, "main/index.json"),
            Some(found(COMMIT_A, "index.json"))
        );
        // Cut inside the second ref: its length says more bytes than there are.  The
        // first ref is intact and still must not be believed.
        let cut = &whole[..whole.len() - 12];
        assert_eq!(branch_commit(cut, "main/index.json"), None);
        // A length that is not hex, and one too short to hold its own digits.
        let mut bad = pkt(&format!("{COMMIT_A} refs/heads/main\n"));
        bad.extend_from_slice(b"zzzz");
        assert_eq!(branch_commit(&bad, "main/index.json"), None);
        let mut short = pkt(&format!("{COMMIT_A} refs/heads/main\n"));
        short.extend_from_slice(b"0002");
        assert_eq!(branch_commit(&short, "main/index.json"), None);
        assert_eq!(branch_commit(b"", "main/index.json"), None);
    }

    const BRANCH_URL: &str = "https://raw.githubusercontent.com/loft-lang/registry/main/index.json";
    const ADVERT_URL: &str =
        "https://github.com/loft-lang/registry.git/info/refs?service=git-upload-pack";

    /// A host that answers each address from its own table and records what was asked.
    /// An address it does not have is ABSENT; one listed in `down` gets no answer.
    struct Host {
        files: Vec<(String, Vec<u8>)>,
        down: Vec<String>,
        asked: Vec<String>,
    }

    impl Host {
        fn new(files: &[(&str, &[u8])]) -> Host {
            Host {
                files: files
                    .iter()
                    .map(|(u, b)| ((*u).to_string(), b.to_vec()))
                    .collect(),
                down: Vec::new(),
                asked: Vec::new(),
            }
        }

        fn fetch(&mut self, url: &str) -> Result<FetchedIndex, String> {
            let Host { files, down, asked } = self;
            fetch_index_through(url, &mut |u| {
                asked.push(u.to_string());
                if down.iter().any(|d| d == u) {
                    return Err(Miss::Failed(format!("timed out reading {u}")));
                }
                files
                    .iter()
                    .find(|(have, _)| have == u)
                    .map(|(_, bytes)| bytes.clone())
                    .ok_or_else(|| Miss::Absent(format!("HTTP 404 for {u}")))
            })
            .map_err(FetchMiss::message)
        }
    }

    /// The host mid-update: the branch address serves the OLD index beside the NEW
    /// signature, while the commit the branch is at holds the new pair.
    fn host_mid_update(with_advertisement: bool) -> Host {
        let at_commit =
            format!("https://raw.githubusercontent.com/loft-lang/registry/{COMMIT_A}/index.json");
        let ad = advertisement(&[(COMMIT_A, "HEAD"), (COMMIT_A, "refs/heads/main")]);
        let mut host = Host::new(&[
            (BRANCH_URL, b"old index"),
            (&format!("{BRANCH_URL}.sig"), b"new signature"),
            (&at_commit, b"new index"),
            (&format!("{at_commit}.sig"), b"new signature"),
        ]);
        if with_advertisement {
            host.files.push((ADVERT_URL.to_string(), ad));
        }
        host
    }

    #[test]
    fn the_pair_is_read_from_the_commit_the_branch_is_at() {
        let mut host = host_mid_update(true);
        let fetched = host.fetch(BRANCH_URL).expect("fetch");
        assert_eq!(fetched.content, b"new index");
        assert_eq!(fetched.signature, b"new signature");
        assert_eq!(fetched.commit.as_deref(), Some(COMMIT_A));
        // Four requests (the advertisement, the index and its two signatures), and none
        // of the reads through the branch address.
        assert_eq!(host.asked.len(), 4, "asked: {:?}", host.asked);
        assert_eq!(host.asked[0], ADVERT_URL);
        assert!(
            host.asked[1..].iter().all(|u| u.contains(COMMIT_A)),
            "asked: {:?}",
            host.asked
        );
    }

    /// The control for the test above: with no commit to name, the same host hands out
    /// the two files from different moments, and the result says it could not pin them.
    #[test]
    fn without_the_advertisement_the_pair_is_two_reads_and_says_so() {
        let mut host = host_mid_update(false);
        let fetched = host.fetch(BRANCH_URL).expect("fetch");
        assert_eq!(fetched.content, b"old index");
        assert_eq!(fetched.signature, b"new signature");
        assert_eq!(fetched.commit, None);
    }

    #[test]
    fn a_branch_the_advertisement_does_not_list_is_read_as_given() {
        let mut host = host_mid_update(true);
        host.files.retain(|(u, _)| u != ADVERT_URL);
        host.files.push((
            ADVERT_URL.to_string(),
            advertisement(&[(COMMIT_B, "refs/heads/other")]),
        ));
        let fetched = host.fetch(BRANCH_URL).expect("fetch");
        assert_eq!(fetched.content, b"old index");
        assert_eq!(fetched.commit, None);
    }

    #[test]
    fn the_long_branch_spelling_pins_the_same_commit() {
        let mut host = host_mid_update(true);
        let fetched = host
            .fetch(
                "https://raw.githubusercontent.com/loft-lang/registry/refs/heads/main/index.json",
            )
            .expect("fetch");
        assert_eq!(fetched.content, b"new index");
        assert_eq!(fetched.commit.as_deref(), Some(COMMIT_A));
    }

    #[test]
    fn an_address_that_names_a_commit_asks_for_no_advertisement() {
        let mut host = host_mid_update(true);
        let at_commit =
            format!("https://raw.githubusercontent.com/loft-lang/registry/{COMMIT_A}/index.json");
        let fetched = host.fetch(&at_commit).expect("fetch");
        assert_eq!(fetched.content, b"new index");
        assert_eq!(fetched.commit.as_deref(), Some(COMMIT_A));
        assert_eq!(
            host.asked,
            vec![
                at_commit.clone(),
                format!("{at_commit}.sig"),
                format!("{at_commit}.sig2")
            ]
        );
    }

    // Guards the finding written up in doc/security/2026-11-registry-signature-domains.md.
    /// The purpose-prefixed `.sig2` is fetched beside `.sig` and carried with it as one
    /// value; a host without it answers the raw signature alone, and one whose `.sig2`
    /// request fails is an error, as a failed `.sig` is.
    #[test]
    fn the_prefixed_signature_travels_beside_the_raw_one() {
        use crate::registry_signing::split_signatures;
        let url = "https://mirror.example.org/registry/index.json";
        let raw = [7u8; 64];
        let prefixed = [9u8; 64];
        let mut host = Host::new(&[
            (url, b"index"),
            (&format!("{url}.sig"), &raw),
            (&format!("{url}.sig2"), &prefixed),
        ]);
        let fetched = host.fetch(url).expect("fetch");
        assert_eq!(
            split_signatures(&fetched.signature),
            (&raw[..], &prefixed[..])
        );
        let mut old = Host::new(&[(url, b"index"), (&format!("{url}.sig"), &raw)]);
        let fetched = old.fetch(url).expect("fetch");
        assert_eq!(
            fetched.signature,
            raw.to_vec(),
            "no .sig2: the raw signature alone"
        );
        let mut down = Host::new(&[(url, b"index"), (&format!("{url}.sig"), &raw)]);
        down.down.push(format!("{url}.sig2"));
        assert!(
            down.fetch(url).is_err(),
            "a .sig2 that cannot be read is an error"
        );
    }

    // Guards the finding written up in doc/security/2026-11-registry-signature-domains.md.
    /// The cache keeps the two signatures as two files — `.sig` for every loft that reads
    /// only the raw one — and reads them back as the value they were written from.  A new
    /// raw-only signature removes the previous document's `.sig2`.
    #[test]
    fn the_cache_writes_and_reads_both_signatures() {
        use crate::registry_signing::join_signatures;
        let dir = std::env::temp_dir().join(format!("loft_sig2_cache_{}", std::process::id()));
        let _ = file_access::remove_dir_all(&dir);
        let (idx, sig) = (dir.join("index.json"), dir.join("index.json.sig"));
        let both = join_signatures(&[1u8; 64], &[2u8; 64]);
        write_signed_pair(&idx, &sig, b"index", &both).expect("write");
        assert_eq!(file_access::read(&sig).expect("raw"), vec![1u8; 64]);
        assert_eq!(
            file_access::read(sig2_path(&sig)).expect("prefixed"),
            vec![2u8; 64]
        );
        assert_eq!(read_signatures(&sig), both);
        write_signed_pair(&idx, &sig, b"index 2", &[3u8; 64]).expect("write");
        assert!(
            !file_access::exists(sig2_path(&sig)),
            "the stale .sig2 is gone"
        );
        assert_eq!(read_signatures(&sig), vec![3u8; 64]);
        let _ = file_access::remove_dir_all(&dir);
    }

    #[test]
    fn a_mirror_or_a_local_file_is_read_as_given() {
        for url in [
            "https://mirror.example.org/registry/main/index.json",
            "file:///srv/registry/index.json",
            "https://raw.githubusercontent.com/loft-lang",
        ] {
            let mut host = Host::new(&[(url, b"index"), (&format!("{url}.sig"), b"signature")]);
            let fetched = host.fetch(url).expect("fetch");
            assert_eq!(fetched.content, b"index", "{url}");
            assert_eq!(fetched.commit, None, "{url}");
            assert_eq!(
                host.asked,
                vec![url.to_string(), format!("{url}.sig"), format!("{url}.sig2")],
                "{url}"
            );
        }
    }

    #[test]
    fn a_file_missing_at_the_commit_is_an_error_about_the_address_asked_for() {
        let mut host = host_mid_update(true);
        let index_at_commit =
            format!("https://raw.githubusercontent.com/loft-lang/registry/{COMMIT_A}/index.json");
        host.files.retain(|(u, _)| *u != index_at_commit);
        let err = host
            .fetch(BRANCH_URL)
            .err()
            .expect("the index is not at the commit");
        assert!(
            err.starts_with(&format!("fetching {BRANCH_URL}: ")),
            "{err}"
        );
        // Missing at the commit is missing at the branch: the stale branch copy is not
        // read in its place.
        assert!(
            !host.asked.iter().any(|u| u == BRANCH_URL),
            "asked: {:?}",
            host.asked
        );
    }

    #[test]
    fn a_signature_absent_at_the_commit_is_an_empty_one() {
        let mut host = host_mid_update(true);
        let signature_at_commit = format!(
            "https://raw.githubusercontent.com/loft-lang/registry/{COMMIT_A}/index.json.sig"
        );
        host.files.retain(|(u, _)| *u != signature_at_commit);
        let fetched = host.fetch(BRANCH_URL).expect("fetch");
        assert_eq!(fetched.content, b"new index");
        assert_eq!(fetched.signature, b"");
        assert_eq!(fetched.commit.as_deref(), Some(COMMIT_A));
    }

    /// A signature whose download failed is not an absent one: answered empty, the
    /// caller would check the new index against the signature it has cached.
    #[test]
    fn a_signature_that_could_not_be_fetched_fails_the_fetch() {
        let at_commit =
            format!("https://raw.githubusercontent.com/loft-lang/registry/{COMMIT_A}/index.json");
        for (with_advertisement, signature_url) in [
            (true, format!("{at_commit}.sig")),
            (false, format!("{BRANCH_URL}.sig")),
        ] {
            let mut host = host_mid_update(with_advertisement);
            host.down.push(signature_url.clone());
            let err = host
                .fetch(BRANCH_URL)
                .err()
                .expect("no signature came back");
            assert_eq!(
                err,
                format!("fetching {BRANCH_URL}.sig: timed out reading {signature_url}")
            );
        }
    }

    /// An advertisement that got no answer leaves the address as given, as an absent
    /// one does: it only ever chooses where to read from.
    #[test]
    fn an_advertisement_that_could_not_be_fetched_reads_the_address_as_given() {
        let mut host = host_mid_update(true);
        host.down.push(ADVERT_URL.to_string());
        let fetched = host.fetch(BRANCH_URL).expect("fetch");
        assert_eq!(fetched.content, b"old index");
        assert_eq!(fetched.commit, None);
        assert_eq!(
            host.asked,
            vec![
                ADVERT_URL.to_string(),
                BRANCH_URL.to_string(),
                format!("{BRANCH_URL}.sig"),
                format!("{BRANCH_URL}.sig2")
            ]
        );
    }

    #[test]
    fn registry_url_respects_env_override() {
        // Don't actually set the env var (cross-test isolation), just
        // confirm the default fallback shape.
        assert_eq!(
            std::env::var("LOFT_REGISTRY_URL")
                .ok()
                .unwrap_or_else(|| DEFAULT_REGISTRY_URL.to_string()),
            registry_url()
        );
    }

    fn ver_api(semver: &str, api: Vec<ApiItem>) -> Version {
        use std::collections::BTreeMap;
        Version {
            semver: semver.to_string(),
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
            api,
            prerelease: false,
            published: "p".to_string(),
        }
    }

    #[test]
    fn search_results_surfaces_functions_stdlib_and_metadata() {
        use std::collections::BTreeMap;
        let item = |sig: &str, doc: &str| ApiItem {
            sig: sig.to_string(),
            doc: doc.to_string(),
        };
        let mut versions = BTreeMap::new();
        versions.insert(
            "0.1.0".to_string(),
            ver_api(
                "0.1.0",
                vec![item(
                    "pub fn sha256(d: vector<u8>) -> text",
                    "SHA-256 digest",
                )],
            ),
        );
        let mut packages = BTreeMap::new();
        packages.insert(
            "crypto".to_string(),
            Package {
                name: "crypto".to_string(),
                description: Some("hashing".to_string()),
                homepage: None,
                categories: vec![],
                yanked: vec![],
                versions,
            },
        );
        let index = RegistryIndex {
            schema_version: 1,
            updated: String::new(),
            packages,
            skipped: Vec::new(),
        };
        let stdlib = vec![item(
            "pub fn starts_with(self: text, p: text) -> boolean",
            "prefix test",
        )];

        // A function INSIDE a registry package is surfaced, grouped under it (tier 2).
        let r = search_results(&index, &stdlib, "sha256");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, "crypto");
        assert!(!r[0].is_stdlib);
        assert_eq!(r[0].fns.len(), 1);
        assert_eq!(r[0].tier, 2);

        // A stdlib function is surfaced and tagged stdlib.
        let r = search_results(&index, &stdlib, "starts_with");
        assert_eq!(r.len(), 1);
        assert!(r[0].is_stdlib);
        assert_eq!(r[0].fns.len(), 1);

        // An exact package-name match outranks a function match (tier 0).
        let r = search_results(&index, &stdlib, "crypto");
        assert_eq!(r[0].name, "crypto");
        assert_eq!(r[0].tier, 0);

        // Empty query is the full package listing — no stdlib, no functions.
        let r = search_results(&index, &stdlib, "");
        assert_eq!(r.len(), 1);
        assert!(r[0].fns.is_empty());
        assert!(!r.iter().any(|x| x.is_stdlib));

        // A miss returns nothing.
        assert!(search_results(&index, &stdlib, "nonexistent_xyz").is_empty());
    }

    /// Search ranks by how well a package answers, not by its name: a package that
    /// DESCRIBES itself with the query words outranks one whose docs merely mention them,
    /// a word must START a word (`date` is not in `update`), a plural finds the singular,
    /// and a query no item fully answers falls back to the closest matches.
    #[test]
    fn search_ranks_by_relevance_not_alphabet() {
        use std::collections::BTreeMap;
        let item = |sig: &str, doc: &str| ApiItem {
            sig: sig.to_string(),
            doc: doc.to_string(),
        };
        let pkg = |name: &str, desc: &str, api: Vec<ApiItem>| {
            let mut versions = BTreeMap::new();
            versions.insert("0.1.0".to_string(), ver_api("0.1.0", api));
            Package {
                name: name.to_string(),
                description: Some(desc.to_string()),
                homepage: None,
                categories: vec![],
                yanked: vec![],
                versions,
            }
        };
        let mut packages = BTreeMap::new();
        // Alphabetically first, and its doc says "update" and "format" in passing.
        packages.insert(
            "assets".to_string(),
            pkg(
                "assets",
                "content packs",
                vec![item(
                    "pub fn refresh(p: text)",
                    "Formats the pack; updates it.",
                )],
            ),
        );
        packages.insert(
            "time".to_string(),
            pkg(
                "time",
                "Date/time arithmetic",
                vec![
                    item("pub fn day(t: integer) -> integer", "The day of the month."),
                    item(
                        "pub fn format_date(t: integer) -> text",
                        "The date as YYYY-MM-DD.",
                    ),
                ],
            ),
        );
        packages.insert(
            "arguments".to_string(),
            pkg(
                "arguments",
                "CLI argument parsing",
                vec![item("pub fn flag(a: Args, name: text)", "A boolean flag.")],
            ),
        );
        let index = RegistryIndex {
            schema_version: 1,
            updated: String::new(),
            packages,
            skipped: Vec::new(),
        };
        let names = |r: &[SearchResult]| r.iter().map(|x| x.name.clone()).collect::<Vec<_>>();

        // `date` starts no word of "updates", so only `time` answers.
        assert_eq!(names(&search_results(&index, &[], "date")), ["time"]);
        // Both words in one item's NAME, and the package describes itself with one.
        let r = search_results(&index, &[], "format date");
        assert_eq!(names(&r), ["time"]);
        // The best item is listed first within its package.
        assert_eq!(r[0].fns[0].sig, "pub fn format_date(t: integer) -> text");
        // A plural query word finds the singular (`arguments` → "argument").
        assert_eq!(
            names(&search_results(&index, &[], "arguments parsing"))[0],
            "arguments"
        );
        // No item has all three words: strict search is empty, the closest matches are not.
        assert!(search_results(&index, &[], "command line arguments").is_empty());
        assert_eq!(
            names(&closest_results(&index, &[], "command line arguments"))[0],
            "arguments"
        );
    }

    #[test]
    fn a_word_starts_after_punctuation_a_case_change_or_a_digit_run() {
        assert!(word_start_hit("rects_overlap", "overlap"));
        assert!(word_start_hit("WsMessage", "message"));
        assert!(word_start_hit("sha256", "256"));
        assert!(word_start_hit("PNG load/save", "load"));
        assert!(!word_start_hit("updates", "date"));
        assert!(!word_start_hit("candidate", "date"));
        assert_eq!(stem("arguments"), "argument");
        assert_eq!(stem("class"), "class");
        assert_eq!(stem("gls"), "gls");
    }

    /// The parsed index is read once per version of the file: a second lookup shares the first
    /// one's parse (an unresolved name asks it, and parsing per name made a file of 130
    /// undefined calls take five seconds), and a replaced file is read again.
    #[test]
    fn the_parsed_index_is_shared_until_the_file_changes() {
        let dir = std::env::temp_dir().join(format!("loft_cached_index_{}", std::process::id()));
        let _ = file_access::create_dir_all(&dir);
        let path = dir.join("index.json");
        let doc = |api: &str| {
            format!(
                r#"{{"schema_version":1,"updated":"","packages":{{"geo":{{"versions":{{"0.1.0":{{
                "url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p",
                "api":[{{"sig":"pub fn {api}(d: integer) -> integer","doc":""}}]}}}}}}}}}}"#
            )
        };
        file_access::write(&path, doc("area")).expect("write the index");
        let first = cached_index(&path).expect("the index parses");
        let second = cached_index(&path).expect("the index parses");
        assert!(
            std::sync::Arc::ptr_eq(&first, &second),
            "a second lookup must share the first parse"
        );
        // A replacement of another length is a new version: read again.
        file_access::write(&path, doc("perimeter")).expect("rewrite the index");
        let third = cached_index(&path).expect("the index parses");
        assert!(
            !std::sync::Arc::ptr_eq(&first, &third),
            "a replaced index must be read again"
        );
        let declares = |idx: &RegistryIndex, name: &str| {
            idx.packages.values().any(|p| {
                p.versions
                    .values()
                    .any(|v| v.api.iter().any(|i| exports_free_fn(&i.sig, name)))
            })
        };
        assert!(declares(&third, "perimeter") && !declares(&third, "area"));
        let _ = file_access::remove_dir_all(&dir);
    }

    #[test]
    fn parse_index_reads_api_field_and_defaults_empty() {
        let with_api = r#"{"schema_version":1,"updated":"","packages":{"crypto":{"versions":{"0.1.0":{
            "url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p",
            "api":[{"sig":"pub fn sha256(d: vector<u8>) -> text","doc":"digest"}]}}}}}"#;
        let idx = parse_index(with_api).expect("parse with api");
        let v = &idx.packages["crypto"].versions["0.1.0"];
        assert_eq!(v.api.len(), 1);
        assert_eq!(v.api[0].sig, "pub fn sha256(d: vector<u8>) -> text");
        assert_eq!(v.api[0].doc, "digest");

        // An index WITHOUT `api` (older schema) defaults to empty, never errors.
        let no_api = r#"{"schema_version":1,"updated":"","packages":{"crypto":{"versions":{"0.1.0":{
            "url":"u","sha256":"s","size":1,"loft":">=0.8","published":"p"}}}}}"#;
        let idx2 = parse_index(no_api).expect("parse without api");
        assert!(idx2.packages["crypto"].versions["0.1.0"].api.is_empty());
    }

    #[test]
    fn search_matches_all_query_terms_google_like() {
        use std::collections::BTreeMap;
        let stdlib = vec![ApiItem {
            sig: "pub fn sha256(data: text) -> text".to_string(),
            doc: "SHA-256 hash of a string.\nReturns a 64-char hex string.".to_string(),
        }];
        let index = RegistryIndex {
            schema_version: 1,
            updated: String::new(),
            packages: BTreeMap::new(),
            skipped: Vec::new(),
        };
        // Both terms present (one per doc line) → hit.
        assert_eq!(search_results(&index, &stdlib, "hash hex").len(), 1);
        // One term in the SIG, one in the doc → hit (the haystack is sig + doc).
        assert_eq!(search_results(&index, &stdlib, "sha256 returns").len(), 1);
        // Any term absent → no hit (AND-semantics, not OR).
        assert!(search_results(&index, &stdlib, "hash xml").is_empty());
    }

    // ── The download ceiling refuses, it does not truncate ───────────────────────
    //
    // Over-limit payloads must error outright rather than silently returning a
    // truncated prefix that would surface later as a confusing JSON parse error.
    // What is asserted is therefore the REFUSAL, not the size.

    #[test]
    fn a_body_at_the_ceiling_is_kept_whole() {
        let body = vec![b'x'; 1000];
        let got = read_capped(&body[..], 1000).expect("at the ceiling");
        assert_eq!(got.len(), 1000);
    }

    #[test]
    fn a_body_over_the_ceiling_is_refused_rather_than_truncated() {
        let body = vec![b'x'; 1000];
        let err =
            read_capped(&body[..], 999).expect_err("one byte over the ceiling must not succeed");
        assert!(
            err.contains("larger than the 999 B download ceiling"),
            "the message must name the ceiling it hit: {err}"
        );
        assert!(
            err.contains("LOFT_MAX_DOWNLOAD"),
            "the message must name the way past the ceiling: {err}"
        );
    }

    #[test]
    fn a_zero_ceiling_reads_without_limit() {
        let body = vec![b'x'; 4096];
        let got = read_capped(&body[..], 0).expect("0 = no ceiling");
        assert_eq!(got.len(), 4096);
    }

    // ── The derived trigger sidecar ──────────────────────────────────────────────

    fn scratch_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("loft-{name}-{}", std::process::id()));
        let _ = file_access::remove_dir_all(&dir);
        file_access::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn index_with_trigger(pkg: &str, trigger: &str, pad: &str) -> String {
        format!(
            r#"{{
            "schema_version": 1,
            "updated": "2026-08-20T00:00:00Z{pad}",
            "packages": {{
                "{pkg}": {{
                    "categories": [], "yanked": [],
                    "versions": {{
                        "0.1.0": {{
                            "url": "u", "sha256": "s", "size": 1, "loft": ">=0.8",
                            "triggers": ["{trigger}:text"],
                            "published": "2026-08-20T00:00:00Z"
                        }}
                    }}
                }}
            }}
        }}"#
        )
    }

    #[test]
    fn the_sidecar_is_built_from_the_index_and_then_answers_on_its_own() {
        let dir = scratch_dir("sidecar-build");
        let index = dir.join("index.json");
        let sidecar = dir.join("triggers.json");
        file_access::write(&index, index_with_trigger("regex", "matches", "")).unwrap();

        // First ask: no sidecar yet, so the index is parsed and the sidecar written.
        let first = catalog_maps_at(&sidecar, &index).0;
        assert_eq!(first.get("matches").map(String::as_str), Some("regex"));
        assert!(
            file_access::exists(&sidecar),
            "the first ask must leave a sidecar behind"
        );

        // Prove the second ask reads the SIDECAR and not the index: rewrite the
        // sidecar's answer, keeping its stamp, and watch that answer come back.
        // A reader that re-parsed the index would still say `regex`.
        let text = file_access::read_to_string(&sidecar).unwrap();
        file_access::write(&sidecar, text.replace("\"regex\"", "\"impostor\"")).unwrap();
        let second = catalog_maps_at(&sidecar, &index).0;
        assert_eq!(
            second.get("matches").map(String::as_str),
            Some("impostor"),
            "the sidecar is the fast path; this ask must not have touched the index"
        );

        let _ = file_access::remove_dir_all(&dir);
    }

    #[test]
    fn a_sidecar_stamped_for_a_different_index_is_rebuilt() {
        let dir = scratch_dir("sidecar-stale");
        let index = dir.join("index.json");
        let sidecar = dir.join("triggers.json");
        file_access::write(&index, index_with_trigger("regex", "matches", "")).unwrap();
        catalog_maps_at(&sidecar, &index);

        // The index moves on — a different package, and a different length, so the
        // stamp mismatches even for two writes inside one second.
        file_access::write(&index, index_with_trigger("globbing", "matches", "   ")).unwrap();
        let rebuilt = catalog_maps_at(&sidecar, &index).0;
        assert_eq!(
            rebuilt.get("matches").map(String::as_str),
            Some("globbing"),
            "a stale stamp must send the reader back to the index"
        );
        // And the rebuild is persisted, not recomputed on every ask.
        let text = file_access::read_to_string(&sidecar).unwrap();
        assert!(text.contains("globbing"), "sidecar not rewritten: {text}");

        let _ = file_access::remove_dir_all(&dir);
    }

    /// A sidecar an older loft derived the other way carries no derivation stamp, so the
    /// index stamp alone must not pass it off as current.
    #[test]
    fn a_sidecar_from_another_derivation_is_rebuilt() {
        let dir = scratch_dir("sidecar-derivation");
        let index = dir.join("index.json");
        let sidecar = dir.join("triggers.json");
        file_access::write(&index, index_with_trigger("regex", "matches", "")).unwrap();
        let (len, mtime) = index_stamp(&index).expect("stamp");
        file_access::write(
            &sidecar,
            format!(
                r#"{{"index_len": {len}, "index_mtime": {mtime}, "triggers": {{"matches": "stale"}}, "builders": {{}}}}"#
            ),
        )
        .unwrap();
        assert_eq!(
            catalog_maps_at(&sidecar, &index)
                .0
                .get("matches")
                .map(String::as_str),
            Some("regex"),
            "a sidecar without the derivation stamp must be rebuilt from the index"
        );
        let text = file_access::read_to_string(&sidecar).unwrap();
        assert!(
            text.contains("\"derivation\""),
            "the rebuilt sidecar carries its derivation: {text}"
        );
        let _ = file_access::remove_dir_all(&dir);
    }

    #[test]
    fn an_absent_index_yields_an_empty_map_and_writes_nothing() {
        let dir = scratch_dir("sidecar-absent");
        let index = dir.join("index.json");
        let sidecar = dir.join("triggers.json");
        assert!(catalog_maps_at(&sidecar, &index).0.is_empty());
        assert!(
            !file_access::exists(&sidecar),
            "nothing was derived, so there is nothing to cache"
        );
        let _ = file_access::remove_dir_all(&dir);
    }

    // ── loft#1045 — the cached index and its signature must swap as one ───────────
    //
    // A consumer's suite failed with "registry index signature INVALID — refusing
    // to install", a hard failure that `--allow-unsigned` cannot bypass, and the
    // identical command passed minutes later.  Nothing was wrong with the
    // signature: `~/.loft/registry/index.json` and its `.sig` were being replaced
    // while the run read them.

    /// The truncation half.  `std::fs::write` empties the file and then fills it,
    /// which on a 692 KB index leaves a window wide enough for another process to
    /// read a short file — so a replacement lands under a temporary name and is
    /// renamed into place instead.
    ///
    /// Every generation is one byte repeated, so a torn read shows up as a wrong
    /// length or as two different bytes in one copy.  The run asserts that it
    /// actually CROSSED a replacement in both directions; without that a clean
    /// result would only mean the reader never raced the writer.
    #[test]
    fn a_replaced_file_is_never_read_half_written() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        const SIZE: usize = 512 * 1024;
        let dir = scratch_dir("1045-atomic-write");
        let path = dir.join("index.json");
        file_access::write(&path, vec![b'A'; SIZE]).expect("seed");

        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let path = path.clone();
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                let mut flip = false;
                while !stop.load(Ordering::Relaxed) {
                    let byte = if flip { b'B' } else { b'A' };
                    replace_atomically(&path, &vec![byte; SIZE]).expect("replace");
                    flip = !flip;
                }
            })
        };

        let (mut seen_a, mut seen_b, mut torn, mut reads) = (false, false, 0usize, 0usize);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline && !(seen_a && seen_b && reads >= 200) {
            let got = file_access::read(&path).expect("read");
            reads += 1;
            if got.len() != SIZE || got.iter().any(|&b| b != got[0]) {
                torn += 1;
                continue;
            }
            match got[0] {
                b'A' => seen_a = true,
                b'B' => seen_b = true,
                other => panic!("byte {other} belongs to no generation"),
            }
        }
        stop.store(true, Ordering::Relaxed);
        writer.join().expect("writer");

        assert_eq!(
            torn, 0,
            "a reader saw a partially written file in {reads} reads"
        );
        assert!(
            seen_a && seen_b,
            "the reader never crossed a replacement in both directions \
             ({reads} reads) — a clean result here would prove nothing"
        );
    }

    /// A matched pair is taken on the first look, so the settle costs nothing on
    /// the path where nothing is wrong.
    #[test]
    fn a_matched_pair_is_accepted_on_the_first_look() {
        let dir = scratch_dir("1045-matched");
        let (content, sig) = (dir.join("index.json"), dir.join("index.json.sig"));
        file_access::write(&content, b"gen2").expect("content");
        file_access::write(&sig, b"gen2").expect("sig");

        let started = std::time::Instant::now();
        let settled =
            read_signed_pair_settling(&content, &sig, &mut |c, s| c == s).expect("read pair");

        assert!(settled.accepted);
        assert_eq!(settled.content, b"gen2");
        assert!(
            started.elapsed() < SETTLE_PAUSE,
            "an untorn pair waited on the settle"
        );
    }

    /// The shape from the field: the content is already the new generation while
    /// the signature is still the old one.  The writer finishes mid-settle, and
    /// the reader must come back with the matched pair rather than with the torn
    /// verdict that reads as tampering.
    ///
    /// The refresh is finished from inside the `accept` closure rather than by a
    /// thread racing a sleep.  `accept` runs once per attempt, AFTER both files
    /// are read, so completing the refresh on the first call places the second
    /// rename in exactly the window the field report describes — and places it
    /// there on every machine.  The thread it replaces slept for
    /// `SETTLE_PAUSE * 1.5` against a budget of `(SETTLE_ATTEMPTS - 1) *
    /// SETTLE_PAUSE`, i.e. 15 ms inside 40 ms; `sleep` guarantees a MINIMUM, so
    /// under a full `make ci` (24 parallel rustc compiles) the wakeup overshot
    /// and the gate went red on a machine, not on a defect.
    ///
    /// Nothing is lost by dropping the thread: what a concurrent writer buys is
    /// the atomicity of `replace_atomically`, and that is
    /// `a_replaced_file_is_never_read_half_written`'s job next door — which is
    /// robust because it exits on a CONDITION under a deadline instead of racing
    /// a fixed sleep.  What is under test here is the settle's re-read, and that
    /// is single-reader sequencing.
    #[test]
    fn a_pair_torn_by_a_refresh_settles_into_the_new_generation() {
        let dir = scratch_dir("1045-torn");
        let (content, sig) = (dir.join("index.json"), dir.join("index.json.sig"));
        file_access::write(&content, b"gen2").expect("content");
        file_access::write(&sig, b"gen1").expect("stale sig");

        let mut attempts = 0;
        let mut finish_the_refresh_after_the_first_read = |c: &[u8], s: &[u8]| {
            attempts += 1;
            if attempts == 1 {
                replace_atomically(&sig, b"gen2").expect("finish the refresh");
            }
            c == s
        };
        let settled =
            read_signed_pair_settling(&content, &sig, &mut finish_the_refresh_after_the_first_read)
                .expect("read pair");

        assert!(
            settled.accepted,
            "the settle gave up on a pair that was mid-refresh — the exact \
             false alarm loft#1045 reports"
        );
        assert_eq!(settled.content, b"gen2");
        assert_eq!(settled.signature, b"gen2");
        // Without this the test could pass by never having settled at all: one
        // attempt reads the torn pair, the second reads the finished one, and a
        // reader that skipped the re-read would answer on attempt 1.
        assert_eq!(
            attempts, 2,
            "the pair must be accepted on the SECOND attempt — the first reads it torn"
        );
    }

    /// A signature that genuinely does not match is still refused: the settle
    /// waits, the bytes never come to agree, and the verdict is unchanged.  This
    /// is the control for the test above — the fix must not turn a real rejection
    /// into a retry that eventually passes.
    #[test]
    fn a_signature_that_never_matches_is_still_refused() {
        let dir = scratch_dir("1045-refused");
        let (content, sig) = (dir.join("index.json"), dir.join("index.json.sig"));
        file_access::write(&content, b"gen2").expect("content");
        file_access::write(&sig, b"forged").expect("sig");

        let settled =
            read_signed_pair_settling(&content, &sig, &mut |c, s| c == s).expect("read pair");

        assert!(!settled.accepted);
        assert_eq!(settled.signature, b"forged");
    }

    /// Both files of a pair are replaced, neither left behind — and an empty
    /// signature leaves the cached one standing, which is the unsigned/bundle
    /// path where the caller has already accepted its absence.
    #[test]
    fn writing_a_pair_replaces_both_and_an_empty_signature_replaces_neither() {
        let dir = scratch_dir("1045-pair-write");
        let (content, sig) = (dir.join("index.json"), dir.join("index.json.sig"));

        write_signed_pair(&content, &sig, b"gen1", b"sig1").expect("first");
        assert_eq!(file_access::read(&content).expect("content"), b"gen1");
        assert_eq!(file_access::read(&sig).expect("sig"), b"sig1");

        write_signed_pair(&content, &sig, b"gen2", b"").expect("second");
        assert_eq!(file_access::read(&content).expect("content"), b"gen2");
        assert_eq!(
            file_access::read(&sig).expect("sig"),
            b"sig1",
            "an empty signature must not erase the cached one"
        );

        let strays: Vec<_> = file_access::read_dir(&dir)
            .expect("dir")
            .iter()
            .filter_map(|e| e.file_name().map(str::to_string))
            .filter(|n| n.contains(".tmp"))
            .collect();
        assert!(
            strays.is_empty(),
            "temporaries left beside the cache: {strays:?}"
        );
    }
}
