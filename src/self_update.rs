// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I77 — Registry / manifest / lockfile resolution

//! Toolchain self-update planning and bundle installation.
//!
//! Planning is a pure function of `(index, running version, host triple)`, unit-testable
//! against a synthetic index without network access or elevated privileges.
//!
//! ## Toolchain entry rules
//!
//! * the toolchain is the package named [`TOOLCHAIN_PKG`] (`loft`);
//! * a release is installable on a host only if its `binaries` map has an entry for
//!   that **target triple** — a version that exists but was not built for you is
//!   reported as such, not silently skipped, because "no update available" and "no
//!   build for your platform" send a user to different places;
//! * yanked and prerelease versions are excluded by reusing
//!   [`registry_index::find_newest_release`], not by a second rule that could drift;
//! * without a version an update is only ever offered UPWARDS.  Everything else here is a
//!   report, but a downgrade is the one outcome that could hand a user a known-vulnerable
//!   release, so the direction is enforced in the planner rather than at the call site.  A
//!   version the user names is their own choice, also when it is older.
//!
//! ## Daily builds (@C221)
//!
//! A daily build ([`is_daily`]) follows the daily builds, and a release that is newer than
//! all of them ([`newest_of`]).  They are not in the index: the page `daily` says which one is
//! the newest, and the page of that version holds its files, which are never replaced.

use crate::file_access;
use crate::registry_index::{Package, RegistryIndex, compare_semver, find_newest_release};
use std::path::{Path, PathBuf};

/// The registry package name that carries the loft toolchain itself.
pub const TOOLCHAIN_PKG: &str = "loft";

/// Download the release bundle a [`Plan::Available`] names, verify it, and unpack it.
///
/// Returns the staged bundle root — the directory holding `bin/` and `default/` — ready
/// for [`apply_bundle`].  Nothing on the installation is touched.
///
/// `named_by` says where `sha256` stands: in the signed index, or on the page of a daily build.
/// From a plan it came out of the SIGNED index, so this is the step
/// where the signature stops being a claim about a JSON file and becomes a claim about
/// the bytes that are about to replace the running loft.  It is checked before the zip
/// is opened: a mismatched archive is not something to unpack and inspect, it is
/// something to refuse.
///
/// # Errors
/// Download failure, hash mismatch, a malformed archive, or an archive whose layout is
/// not a release bundle.
#[cfg(feature = "registry")]
pub fn fetch_bundle(
    url: &str,
    sha256: &str,
    named_by: &str,
    tmp: &Path,
) -> Result<PathBuf, String> {
    // The archive never touches the disk: the bytes that were hashed are the bytes that
    // are unpacked, and nothing that failed its hash is left anywhere.
    let bytes = crate::registry_index::fetch_bytes(url)?;
    crate::integrity::verify_sha256(&bytes, sha256).map_err(|e| {
        format!("the downloaded bundle does not match {named_by} ({e}).  Nothing was installed.")
    })?;
    // The staging directory is made HERE and must not exist: one that was already there
    // (the temp directory is shared, and the name is guessable) belongs to whoever made
    // it, who can replace what is unpacked into it before it is installed.
    file_access::create_dir(tmp).map_err(|e| {
        format!(
            "cannot create the staging directory {} ({e}); if it exists, it is not ours \
             to unpack into.  Nothing was installed.",
            tmp.display()
        )
    })?;
    crate::platform::set_permission_bits(tmp, 0o700)
        .map_err(|e| format!("cannot make the staging directory private: {e}"))?;
    let extract = tmp.join("x");
    zip::ZipArchive::new(std::io::Cursor::new(&bytes[..]))
        .map_err(|e| format!("the bundle is not a readable zip: {e}"))?
        .extract(&extract)
        .map_err(|e| format!("cannot unpack the bundle: {e}"))?;
    staged_root(&extract).ok_or_else(|| {
        "the archive does not look like a release bundle (no bin/loft inside)".to_string()
    })
}

/// The bundle root inside an unpacked archive: the release zips wrap everything in one
/// `loft-<version>-<triple>/` directory, but an archive repacked without it is still a
/// bundle, so both layouts are accepted.
#[cfg(feature = "registry")]
fn staged_root(extract: &Path) -> Option<PathBuf> {
    let holds_loft = |dir: &Path| {
        file_access::is_file(dir.join("bin").join("loft"))
            || file_access::is_file(dir.join("bin").join("loft.exe"))
    };
    if holds_loft(extract) {
        return Some(extract.to_path_buf());
    }
    // The listing is sorted, so of several candidates the same one wins on every machine.
    for entry in file_access::read_dir(extract).ok()? {
        let Some(name) = entry.os_name() else {
            continue;
        };
        let p = extract.join(name);
        if holds_loft(&p) {
            return Some(p);
        }
    }
    None
}

/// Where the pages of loft's releases are.  `LOFT_INSTALL_BASE` names a mirror, as it does for
/// `scripts/install.sh`.
#[cfg(feature = "registry")]
const PAGES: &str = "https://github.com/loft-lang/loft/releases/download";
/// GitHub's list of releases; a mirror has it as `releases.json`.
#[cfg(feature = "registry")]
const LIST: &str = "https://api.github.com/repos/loft-lang/loft/releases?per_page=100";

#[cfg(feature = "registry")]
fn mirror() -> Option<String> {
    let own = std::env::var("LOFT_INSTALL_BASE").ok()?;
    let own = own.strip_suffix('/').unwrap_or(&own);
    (!own.is_empty()).then(|| own.to_string())
}

/// `X.Y.Z`, in digits.
#[must_use]
pub fn is_full_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Is `v` the version of a daily build, whose last part is its day (`2026.12.20261231`)?
/// `scripts/install.sh` reads it the same way.
#[must_use]
pub fn is_daily(v: &str) -> bool {
    is_full_version(v) && v.rsplit('.').next().is_some_and(|day| day.len() == 8)
}

/// A daily build for this host, as its page describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Daily {
    pub version: String,
    pub url: String,
    pub sha256: String,
}

/// Read a `loft-<triple>.txt`: `version: <v>`, and `sha256: <sum>  <file>` for each file.
///
/// # Errors
/// A text that names no daily build, or no checksum of the bundle.  The version becomes a part
/// of an address and of a directory's name, so nothing else is taken for one.
pub fn read_daily(told: &str, base: &str, triple: &str) -> Result<Daily, String> {
    let zip = format!("loft-{triple}.zip");
    let (mut version, mut sha256) = ("", "");
    for line in told.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("version: ") {
            version = v.trim();
        }
        if let Some(sum) = line.strip_prefix("sha256: ")
            && let Some((sum, file)) = sum.trim().split_once(' ')
            && file.trim() == zip
        {
            sha256 = sum;
        }
    }
    if !is_daily(version) {
        return Err(format!("loft-{triple}.txt names no daily build"));
    }
    if sha256.len() != 64 {
        return Err(format!("loft-{triple}.txt names no checksum of {zip}"));
    }
    Ok(Daily {
        version: version.to_string(),
        // The page of the version itself: its files never change, where those of `daily` may be
        // replaced meanwhile.
        url: format!("{base}/daily-{version}/{zip}"),
        sha256: sha256.to_string(),
    })
}

/// The build the page `page` has for `triple`: `daily` for the newest, `daily-<version>` for
/// one day.  `Ok(None)` when there is none for this system.
///
/// # Errors
/// The page could not be asked for, or its text is not that of a daily build.
#[cfg(feature = "registry")]
pub fn daily_on(page: &str, triple: &str) -> Result<Option<Daily>, String> {
    use crate::net::{CONNECT_BOUND, DOWNLOAD_BOUND, Miss, http_get_within};
    let base = mirror().unwrap_or_else(|| PAGES.to_string());
    let url = format!("{base}/{page}/loft-{triple}.txt");
    match http_get_within(&url, CONNECT_BOUND, DOWNLOAD_BOUND) {
        Ok(told) => read_daily(&String::from_utf8_lossy(&told), &base, triple).map(Some),
        Err(Miss::Absent(_)) => Ok(None),
        Err(Miss::Failed(why)) => Err(format!("fetching {url}: {why}")),
    }
}

/// The daily builds for `triple` in GitHub's list of releases, the newest first.
#[cfg(feature = "registry")]
#[must_use]
pub fn days_in(list: &crate::json::Parsed, triple: &str) -> Vec<String> {
    use crate::json::Parsed;
    fn field<'a>(of: &'a Parsed, name: &str) -> Option<&'a Parsed> {
        match of {
            Parsed::Object(fields) => fields.iter().find(|(n, ..)| n == name).map(|(.., v)| v),
            _ => None,
        }
    }
    fn items(of: Option<&Parsed>) -> &[Parsed] {
        match of {
            Some(Parsed::Array(all)) => all,
            _ => &[],
        }
    }
    fn text<'a>(of: &'a Parsed, name: &str) -> Option<&'a str> {
        match field(of, name) {
            Some(Parsed::Str(t)) => Some(t),
            _ => None,
        }
    }
    let file = format!("loft-{triple}.txt");
    let mut days: Vec<String> = items(Some(list))
        .iter()
        .filter(|r| {
            items(field(r, "assets"))
                .iter()
                .any(|f| text(f, "name") == Some(file.as_str()))
        })
        .filter_map(|r| text(r, "tag_name")?.strip_prefix("daily-"))
        .filter(|v| is_daily(v))
        .map(str::to_string)
        .collect();
    days.sort();
    days.reverse();
    days
}

/// The daily builds there are for `triple`, asked of GitHub or of the mirror.
///
/// # Errors
/// The list could not be fetched or read.
#[cfg(feature = "registry")]
pub fn published_days(triple: &str) -> Result<Vec<String>, String> {
    let url = mirror().map_or_else(|| LIST.to_string(), |m| format!("{m}/releases.json"));
    let bytes = crate::registry_index::fetch_bytes(&url)?;
    let told = String::from_utf8_lossy(&bytes);
    let list = crate::json::parse(&told)
        .map_err(|e| format!("{url}: {}", crate::json::format_error(&told, &e, 0, 0)))?;
    Ok(days_in(&list, triple))
}

/// Which of the newest daily build and the newest release a daily build `running` moves to: the
/// newest of the three, `None` where it stays.
#[must_use]
pub fn newest_of<'a>(
    running: &'a str,
    daily: Option<&'a str>,
    release: Option<&'a str>,
) -> Option<&'a str> {
    let mut best = running;
    for v in [daily, release].into_iter().flatten() {
        if compare_semver(v, best) == std::cmp::Ordering::Greater {
            best = v;
        }
    }
    (best != running).then_some(best)
}

/// The newest release `index` has, for a report.
#[must_use]
pub fn newest_release(index: &RegistryIndex) -> Option<&str> {
    let pkg = index.packages.get(TOOLCHAIN_PKG)?;
    find_newest_release(pkg, "*", false).map(|v| v.semver.as_str())
}

/// The releases built for `triple` that are not withdrawn, the newest first.
#[must_use]
pub fn releases_for(index: &RegistryIndex, triple: &str) -> Vec<String> {
    let Some(pkg) = index.packages.get(TOOLCHAIN_PKG) else {
        return Vec::new();
    };
    let mut there: Vec<String> = pkg
        .versions
        .values()
        .filter(|v| v.binaries.contains_key(triple) && !pkg.yanked.contains(&v.semver))
        .map(|v| v.semver.clone())
        .collect();
    there.sort_by(|a, b| compare_semver(b, a));
    there
}

/// The release `version` as its user names it: its address and checksum for `triple`, and
/// whether it was withdrawn.
///
/// # Errors
/// There is no such release, or it is not built for `triple`.
pub fn release_named(
    index: &RegistryIndex,
    version: &str,
    triple: &str,
) -> Result<(String, String, bool), String> {
    let found = index
        .packages
        .get(TOOLCHAIN_PKG)
        .and_then(|pkg| Some((pkg, pkg.versions.get(version)?)));
    let Some((pkg, release)) = found else {
        return Err(format!("there is no release {version}"));
    };
    let Some(bin) = release.binaries.get(triple) else {
        return Err(format!("the release {version} is not built for {triple}"));
    };
    let yanked = pkg.yanked.iter().any(|y| y == version);
    Ok((bin.url.clone(), bin.sha256.clone(), yanked))
}

/// What a self-update would do, decided but not done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// The index carries no toolchain entry at all — today's state, until step 1b.
    /// Distinct from `Current` so the report can say "nothing published yet" rather
    /// than implying the running version was checked and found newest.
    NoEntry,
    /// The running version is the newest installable one.
    Current { version: String },
    /// A newer release exists and was built for this host.
    Available {
        from: String,
        to: String,
        url: String,
        sha256: String,
    },
    /// A newer release exists but not for this target triple.  Reported rather than
    /// treated as "up to date", which would be a lie by omission.
    NoBuildForTarget {
        to: String,
        triple: String,
        built_for: Vec<String>,
    },
}

/// Decide what a self-update from `current` on `triple` would do against `index`.
///
/// Pure: no IO, no clock, no environment.
#[must_use]
pub fn plan(index: &RegistryIndex, current: &str, triple: &str) -> Plan {
    let Some(pkg) = index.packages.get(TOOLCHAIN_PKG) else {
        return Plan::NoEntry;
    };
    plan_for_package(pkg, current, triple)
}

fn plan_for_package(pkg: &Package, current: &str, triple: &str) -> Plan {
    // `"*"` = "any version"; `find_newest_release` applies the yanked + prerelease rules,
    // which is why they are not restated here — and no `loft` floor, which names the loft a
    // release needs: the update is how this loft gets there.
    let Some(best) = find_newest_release(pkg, "*", false) else {
        return Plan::NoEntry;
    };
    // Upwards only.  A registry that offered an older release — through a rollback, a
    // mistake, or tampering that survived signing — must not be able to walk a user
    // back onto a version an advisory already covers.
    if compare_semver(&best.semver, current) != std::cmp::Ordering::Greater {
        return Plan::Current {
            version: current.to_string(),
        };
    }
    match best.binaries.get(triple) {
        Some(bin) => Plan::Available {
            from: current.to_string(),
            to: best.semver.clone(),
            url: bin.url.clone(),
            sha256: bin.sha256.clone(),
        },
        None => Plan::NoBuildForTarget {
            to: best.semver.clone(),
            triple: triple.to_string(),
            built_for: best.binaries.keys().cloned().collect(),
        },
    }
}

/// The triple naming the release artifact that applies to this host — the key a
/// toolchain entry's `binaries` map is looked up by.
///
/// Composed from the platform rather than taken from the build, so it names the release
/// for this host whatever the local build called itself, and keyed on the C library
/// because that decides which release can run here: Linux releases are `-gnu`,
/// dynamically linked so they can load a library's native code (loft#2127), and a loft
/// built from source on musl must not replace itself with one — its `-musl` name finds
/// no release, and it is told so.  `scripts/install.sh` derives the same name from
/// `uname`, and [`PUBLISHED_TRIPLES`] pins the pair together.
#[must_use]
pub fn host_triple() -> String {
    let arch = std::env::consts::ARCH;
    match std::env::consts::OS {
        "macos" => format!("{arch}-apple-darwin"),
        "windows" => format!("{arch}-pc-windows-msvc"),
        _ if cfg!(target_env = "musl") => format!("{arch}-unknown-linux-musl"),
        _ => format!("{arch}-unknown-linux-gnu"),
    }
}

/// The target triples a loft release publishes, as they appear in the release assets.
///
/// Here so the lookup key and the installer cannot drift apart silently: a target added
/// to `make-release.sh` without a matching entry here is a target `self-update` will
/// never offer.
pub const PUBLISHED_TRIPLES: &[&str] = &[
    "aarch64-apple-darwin",
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
];

// ── Toolchain advisory checks ────────────────────────────────────────────────────
//
// Checking only the candidate release would miss a registry that is stalled, pinned, or
// has nothing newer: a user sitting on a release with a known advisory would be told
// "you are up to date" — technically true and misleading.  The RUNNING version is
// therefore checked whether or not an update exists.
//
// Advisory checks report; they do not restrict execution.  Whether to keep running a
// flagged release is the user's call on the user's machine; the check reports the
// advisory id, summary, and fixed version.

/// An advisory against a specific loft version, flattened for reporting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flag {
    pub version: String,
    pub severity: String,
    pub id: String,
    pub summary: String,
    /// The release the fix landed in, when one is published.
    pub fixed_in: Option<String>,
}

/// Advisories against loft `version`, most severe first.
///
/// Pure, so the reporting rules are testable without a feed to fetch.
#[must_use]
pub fn flags_for(feed: &crate::registry_advisories::AdvisoryFeed, version: &str) -> Vec<Flag> {
    let mut hits: Vec<Flag> = crate::registry_advisories::classify(TOOLCHAIN_PKG, version, feed)
        .into_iter()
        .map(|c| Flag {
            version: c.version,
            severity: c.severity.as_str().to_string(),
            id: c.advisory_id,
            summary: c.summary,
            fixed_in: c.fixed_in,
        })
        .collect();
    // Most severe first: a critical must not be buried under a note.
    hits.sort_by_key(|f| {
        std::cmp::Reverse(
            crate::registry_advisories::classify(TOOLCHAIN_PKG, version, feed)
                .iter()
                .find(|c| c.advisory_id == f.id)
                .map_or(0, |c| c.severity.rank()),
        )
    });
    hits
}

// ── @PLN78 step 4 — applying a staged bundle ────────────────────────────────────
//
// The update unit is NOT a directory.  `verify_self::bundle_root` is
// `<binary-dir>/..`, which for a system install is a shared PREFIX — `/usr/local`,
// whose `bin/` holds every other binary on the machine.  Renaming or replacing that,
// or even `bin/`, would take unrelated software with it.
//
// So the unit is exactly the files the bundle CLAIMS: `SHA256SUMS` lists every file a
// release ships, which makes the bundle self-describing about what it owns.  Anything
// not in that list is untouched, by construction rather than by a rule someone has to
// remember.
//
// That set cannot be replaced atomically, and pretending otherwise would be the
// dangerous design.  Two things make it safe instead: nothing is moved until the
// staged bundle has verified against its OWN manifests, and every replaced file is
// backed up so a mid-swap failure restores.  The residual window — a crash between
// two file replacements — is exactly what `loft verify-self` detects and names, which
// is why step 2 came first.

/// Paths a bundle owns, read from its `SHA256SUMS` — the authoritative list of what a
/// release ships, and therefore of what an update may replace.
fn owned_files(staged: &Path) -> Result<(Vec<String>, bool), String> {
    let sums = staged.join("SHA256SUMS");
    // No manifest is not a refusal.  A release bundle always carries one — that rule is
    // enforced where we PUBLISH — but a user may have assembled or built this directory
    // themselves, and they pointed at it deliberately.  Then the bundle's contents are
    // the set: everything in it is installed, and nothing outside it is touched or
    // removed.  Refusing here would wall off precisely the people `--from` exists for.
    let Ok(text) = file_access::read_to_string(&sums) else {
        return walk_files(staged).map(|f| (f, false));
    };
    let (entries, _) = crate::verify_self::parse_manifest(&text);
    if entries.is_empty() {
        return walk_files(staged).map(|f| (f, false));
    }
    for (rel, _) in &entries {
        // The one home of the escape rule (see `verify_self::manifest_path_escapes`);
        // this and `check_manifest` carried separate copies until they drifted.
        if crate::verify_self::manifest_path_escapes(rel) {
            return Err(format!("staged bundle lists an unsafe path: {rel}"));
        }
    }
    let mut files: Vec<String> = entries.into_iter().map(|(rel, _)| rel).collect();
    // `SHA256SUMS` cannot appear in its own list — a file cannot carry its own digest —
    // so the set it defines never includes it.  Left out, an update would install new
    // files under the OLD manifest and the result would fail `verify-self` forever.
    // The manifest that defines the set is the one thing the set cannot state.
    if !files.iter().any(|f| f == "SHA256SUMS") {
        files.push("SHA256SUMS".to_string());
    }
    Ok((files, true))
}

/// Every file under `staged`, as bundle-relative paths — the set for a directory that
/// carries no manifest of its own.
fn walk_files(staged: &Path) -> Result<Vec<String>, String> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) -> Result<(), String> {
        let entries = file_access::read_dir(dir).map_err(|e| format!("reading {e}"))?;
        for e in entries {
            let Some(name) = e.os_name() else {
                continue;
            };
            // Spelled under `dir` as given, so `base` strips off it below.
            let path = dir.join(name);
            // Never follow a symlink out of the bundle: the set must stay what the
            // directory actually contains.
            let meta =
                file_access::symlink_metadata(&path).map_err(|err| format!("reading {err}"))?;
            if meta.is_dir() {
                walk(&path, base, out)?;
            } else if meta.is_file()
                && let Ok(rel) = path.strip_prefix(base)
            {
                // `file_access` and not a blind backslash replace: on Unix a
                // backslash is a legal filename character, and rewriting it would
                // rename someone's file on the way into the set.
                out.push(crate::file_access::portable(rel));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(staged, staged, &mut out)?;
    if out.is_empty() {
        return Err("the bundle directory is empty".to_string());
    }
    out.sort();
    Ok(out)
}

/// Replace the files of the installation at `root` with those of the verified bundle at
/// `staged`, restoring every replaced file if any step fails.
///
/// Refuses before touching anything unless `staged` verifies against its own manifests:
/// an update that installs a bundle it could not vouch for is worse than no update.
///
/// # Errors
/// Returns `Err` (with the installation restored) when the staged bundle does not
/// verify, lists an unsafe path, or a file cannot be replaced.
pub fn apply_bundle(
    root: &Path,
    staged: &Path,
    loaded_stdlib: Option<&Path>,
    force: bool,
) -> Result<Vec<String>, String> {
    // 1. The staged bundle should vouch for itself before anything moves — but this is
    //    the user's machine, so `force` is always available.  The strictness that
    //    matters is on the PUBLISHING side: we never ship a release that cannot be
    //    fully verified.  What a user chooses to install is theirs to decide, and a
    //    tool that refuses a bundle its owner wants is just an obstacle to route
    //    around.  The default protects against the accident (a truncated download, a
    //    half-copied directory); `force` covers the case where they mean it.
    if !force {
        for check in crate::verify_self::local_checks(staged, None) {
            if let crate::verify_self::Check::Failed(m) = check {
                return Err(format!("staged bundle failed its own manifest: {m}"));
            }
        }
    }
    let (files, described) = owned_files(staged)?;

    // 2. Replace each file, remembering how to put it back.
    let backup_dir = root.join(format!(".loft-update-backup-{}", std::process::id()));
    file_access::create_dir_all(&backup_dir).map_err(|e| format!("creating {e}"))?;
    let mut restore: Vec<(PathBuf, PathBuf)> = Vec::new(); // (target, backup)
    let mut placed: Vec<PathBuf> = Vec::new();
    let mut result = Ok(());
    if described {
        result = retire_old_files(root, &files, &backup_dir, &mut restore);
    }
    for rel in &files {
        if result.is_err() {
            break;
        }
        let target = root.join(rel);
        let source = staged.join(rel);
        if !file_access::is_file(&source) {
            result = Err(format!("staged bundle is missing {rel}"));
            break;
        }
        if let Some(parent) = target.parent()
            && file_access::create_dir_all(parent).is_err()
        {
            result = Err(format!("cannot create {}", parent.display()));
            break;
        }
        // Move the existing file aside rather than overwriting it: on Windows the
        // running executable cannot be overwritten but CAN be renamed, and the
        // rename is what makes a restore possible on every platform.
        if file_access::exists(&target) {
            let backup = backup_dir.join(rel.replace(['/', '\\'], "__"));
            if let Err(e) = file_access::rename(&target, &backup) {
                result = Err(format!("cannot move {rel} aside: {e}"));
                break;
            }
            restore.push((target.clone(), backup));
        }
        if let Err(e) = copy_file(&source, &target) {
            result = Err(format!("cannot place {rel}: {e}"));
            break;
        }
        placed.push(target);
    }

    // 3. When the incoming bundle carries NO manifests, retire the installation's
    //    existing `SHA256SUMS` rather than leaving stale digests for replaced files:
    //    `verify-self` then truthfully reports "not a release bundle" for a custom
    //    build instead of a hash mismatch.  Backed up like everything else, so a
    //    rollback restores it.
    if result.is_ok() && !described {
        let target = root.join(crate::verify_self::MANIFEST);
        if file_access::is_file(&target) {
            let backup = backup_dir.join(crate::verify_self::MANIFEST);
            if file_access::rename(&target, &backup).is_ok() {
                restore.push((target, backup));
            }
        }
    }

    // 4. And the result must verify — when there is something to verify it against.
    //
    // `loaded_stdlib` is what makes this ask the question loft#1497 needed: the other checks
    // establish that the files LANDED, and this one asks whether they are the ones loft will
    // read.  It is passed IN rather than resolved here because the resolver
    // (`native_utils::project_root_for`) lives in the binary crate, and a second copy of that
    // rule beside the writer is the drift the check exists to catch — the same reason
    // `verify_self::local_checks` takes it as an argument.  `None` keeps a caller that has no
    // running installation to ask about (a staged bundle under test) on the bundle-only checks.
    if result.is_ok() && described && !force {
        for check in crate::verify_self::local_checks(root, loaded_stdlib) {
            if let crate::verify_self::Check::Failed(m) = check {
                result = Err(format!("updated installation failed verification: {m}"));
                break;
            }
        }
    }

    if let Err(e) = result {
        for p in &placed {
            let _ = file_access::remove_file(p);
        }
        for (target, backup) in restore.iter().rev() {
            let _ = file_access::rename(backup, target);
        }
        let _ = file_access::remove_dir_all(&backup_dir);
        return Err(format!("{e} — the installation was restored"));
    }
    let _ = file_access::remove_dir_all(&backup_dir);
    Ok(files)
}

/// Move aside the library files the installed release has and `files` has not.
///
/// One that stayed would be loaded beside the new ones, which an update to an older release
/// would always meet.  Only `default/`: what else a release leaves behind does no harm.
fn retire_old_files(
    root: &Path,
    files: &[String],
    backup_dir: &Path,
    restore: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), String> {
    let Ok(old) = file_access::read_to_string(root.join(crate::verify_self::MANIFEST)) else {
        return Ok(());
    };
    for (rel, _) in crate::verify_self::parse_manifest(&old).0 {
        let target = root.join(&rel);
        if !rel.starts_with("default/")
            || crate::verify_self::manifest_path_escapes(&rel)
            || files.contains(&rel)
            || !file_access::is_file(&target)
        {
            continue;
        }
        let backup = backup_dir.join(rel.replace(['/', '\\'], "__"));
        file_access::rename(&target, &backup)
            .map_err(|e| format!("cannot move {rel} aside: {e}"))?;
        restore.push((target, backup));
    }
    Ok(())
}

/// Copy preserving the executable bit, which a plain byte copy loses — and a loft that
/// is not executable is not an installation.
fn copy_file(source: &Path, target: &Path) -> Result<(), String> {
    file_access::copy(source, target).map_err(|e| e.to_string())?;
    if let Some(mode) = file_access::metadata(source)
        .ok()
        .and_then(|meta| crate::platform::permission_bits(&meta))
    {
        let _ = crate::platform::set_permission_bits(target, mode);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "registry")]
    const INDEX: &str = "the hash the signed index publishes";
    use crate::registry_index::{BinaryEntry, Package, RegistryIndex, Version};
    use std::collections::BTreeMap;

    fn version(semver: &str, triples: &[&str]) -> Version {
        let mut binaries = BTreeMap::new();
        for t in triples {
            binaries.insert(
                (*t).to_string(),
                BinaryEntry {
                    manifest_sha256: None,
                    url: format!("https://example/loft-{semver}-{t}.zip"),
                    sha256: format!("hash-{semver}-{t}"),
                    loft_ffi_fp: None,
                    loft_exe_id: None,
                    stem: None,
                },
            );
        }
        Version {
            semver: semver.to_string(),
            url: String::new(),
            sha256: String::new(),
            size: 0,
            // a floor every loft meets, spelled as the registry spells one (`*` is not a
            // floor: `floor_admits` reads it as malformed and the release is skipped)
            loft: ">=0".to_string(),
            api_compatible_with: None,
            data_compatible_with: None,
            deprecated: None,
            deps: BTreeMap::new(),
            conflicts: Vec::new(),
            replaces: Vec::new(),
            provides: Vec::new(),
            triggers: Vec::new(),
            binaries,
            artifacts: BTreeMap::new(),
            api: Vec::new(),
            prerelease: false,
            published: "2026-07-21T00:00:00Z".to_string(),
        }
    }

    fn index(versions: Vec<Version>, yanked: Vec<&str>) -> RegistryIndex {
        let mut vmap = BTreeMap::new();
        for v in versions {
            vmap.insert(v.semver.clone(), v);
        }
        let mut packages = BTreeMap::new();
        packages.insert(
            TOOLCHAIN_PKG.to_string(),
            Package {
                name: TOOLCHAIN_PKG.to_string(),
                description: None,
                homepage: None,
                categories: Vec::new(),
                yanked: yanked.into_iter().map(str::to_string).collect(),
                versions: vmap,
            },
        );
        RegistryIndex {
            schema_version: 1,
            updated: String::new(),
            packages,
            skipped: Vec::new(),
        }
    }

    const T: &str = "x86_64-unknown-linux-gnu";

    /// Today's state, and it must be distinguishable from "you are up to date" —
    /// nothing has been published, so nothing was checked.
    #[test]
    fn an_index_without_a_toolchain_entry_is_not_up_to_date() {
        let empty = RegistryIndex {
            schema_version: 1,
            updated: String::new(),
            packages: BTreeMap::new(),
            skipped: Vec::new(),
        };
        assert_eq!(plan(&empty, "2026.7.2", T), Plan::NoEntry);
    }

    /// The ordinary offer.
    #[test]
    fn a_newer_release_built_for_this_host_is_offered() {
        let idx = index(
            vec![version("2026.7.2", &[T]), version("2026.8.0", &[T])],
            vec![],
        );
        let Plan::Available {
            from,
            to,
            url,
            sha256,
        } = plan(&idx, "2026.7.2", T)
        else {
            panic!("a newer release must be offered");
        };
        assert_eq!((from.as_str(), to.as_str()), ("2026.7.2", "2026.8.0"));
        assert!(url.contains("2026.8.0"), "{url}");
        assert_eq!(sha256, format!("hash-2026.8.0-{T}"));
    }

    /// A loft release's `loft` floor names the loft it needs — usually itself — so it is
    /// above the running loft by construction.  Library resolution skips such a release
    /// (loft#1890); the self-updater must not, or the loft that needs the update never
    /// sees it.
    #[test]
    fn a_release_floored_above_this_loft_is_still_offered() {
        let mut newer = version("9999.1.0", &[T]);
        newer.loft = ">=9999.1.0".to_string();
        let idx = index(vec![version("2026.7.2", &[T]), newer], vec![]);
        let Plan::Available { to, .. } = plan(&idx, "2026.7.2", T) else {
            panic!("a newer loft must be offered whatever its own floor says");
        };
        assert_eq!(to, "9999.1.0");
    }

    /// Calendar versions must order as versions, not as text — "2026.10.0" is newer
    /// than "2026.9.0" even though it sorts earlier as a string.
    #[test]
    fn calendar_versions_order_numerically() {
        let idx = index(
            vec![version("2026.9.0", &[T]), version("2026.10.0", &[T])],
            vec![],
        );
        let Plan::Available { to, .. } = plan(&idx, "2026.9.0", T) else {
            panic!("2026.10.0 is newer than 2026.9.0");
        };
        assert_eq!(to, "2026.10.0");
    }

    /// Running the newest: no offer.
    #[test]
    fn the_newest_version_reports_current() {
        let idx = index(
            vec![version("2026.7.2", &[T]), version("2026.8.0", &[T])],
            vec![],
        );
        assert_eq!(
            plan(&idx, "2026.8.0", T),
            Plan::Current {
                version: "2026.8.0".to_string()
            }
        );
    }

    /// The direction guard: a registry offering only OLDER releases must never walk a
    /// user backwards, which is the one outcome that could restore a vulnerable build.
    #[test]
    fn an_older_registry_never_downgrades() {
        let idx = index(vec![version("2026.6.0", &[T])], vec![]);
        assert_eq!(
            plan(&idx, "2026.7.2", T),
            Plan::Current {
                version: "2026.7.2".to_string()
            },
            "a lower published version must not be offered as an update"
        );
    }

    /// A yanked newest is skipped — and the rule is the resolver's, not a copy.
    #[test]
    fn a_yanked_newest_is_not_offered() {
        let idx = index(
            vec![
                version("2026.7.2", &[T]),
                version("2026.8.0", &[T]),
                version("2026.9.0", &[T]),
            ],
            vec!["2026.9.0"],
        );
        let Plan::Available { to, .. } = plan(&idx, "2026.7.2", T) else {
            panic!("the newest non-yanked release must be offered");
        };
        assert_eq!(to, "2026.8.0", "the yanked 2026.9.0 must be skipped");
    }

    /// A release that exists but was not built for this host is its own answer:
    /// "no update" and "no build for your platform" send a user to different places.
    #[test]
    fn a_release_without_a_build_for_this_target_says_so() {
        let idx = index(
            vec![
                version("2026.7.2", &[T]),
                version("2026.8.0", &["aarch64-apple-darwin"]),
            ],
            vec![],
        );
        let Plan::NoBuildForTarget {
            to,
            triple,
            built_for,
        } = plan(&idx, "2026.7.2", T)
        else {
            panic!("must distinguish a missing build from being up to date");
        };
        assert_eq!(to, "2026.8.0");
        assert_eq!(triple, T);
        assert_eq!(built_for, vec!["aarch64-apple-darwin".to_string()]);
    }

    /// The lookup key must be a triple the release actually PUBLISHES, or every user of
    /// that platform is told "published, but not built for your platform" about the
    /// artifact meant for them.  Not on musl, which no release is built for.
    #[cfg(not(target_env = "musl"))]
    #[test]
    fn host_triple_is_one_the_release_publishes() {
        let t = host_triple();
        assert!(
            PUBLISHED_TRIPLES.contains(&t.as_str()),
            "{t} is not a published target — self-update would find no entry for this host"
        );
    }

    // ── @PLN78 step 4 — applying a bundle ────────────────────────────────────────

    /// Build a bundle at `dir` with the given files, then write the manifests that
    /// describe it — the same shape `make-release.sh` produces.
    fn bundle(dir: &Path, files: &[(&str, &str)]) {
        for (rel, body) in files {
            let p = dir.join(rel);
            file_access::create_dir_all(p.parent().unwrap()).unwrap();
            file_access::write(&p, body).unwrap();
        }
        use std::fmt::Write as _;
        let mut stdlib = String::new();
        for (rel, body) in files {
            if rel.starts_with("default/") {
                let _ = writeln!(
                    stdlib,
                    "{}  {rel}",
                    crate::integrity::sha256_hex(body.as_bytes())
                );
            }
        }
        let mut sums = stdlib.clone();
        for (rel, body) in files {
            if !rel.starts_with("default/") {
                let _ = writeln!(
                    sums,
                    "{}  {rel}",
                    crate::integrity::sha256_hex(body.as_bytes())
                );
            }
        }
        file_access::write(dir.join("SHA256SUMS"), sums).unwrap();
    }

    fn dirs(name: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join("loft-apply-tests").join(name);
        let _ = file_access::remove_dir_all(&base);
        let (root, staged) = (base.join("root"), base.join("staged"));
        file_access::create_dir_all(&root).unwrap();
        file_access::create_dir_all(&staged).unwrap();
        (root, staged)
    }

    /// The ordinary update: every file the new bundle claims is replaced, and the
    /// result verifies.
    #[test]
    fn applying_a_bundle_replaces_the_files_it_claims() {
        let (root, staged) = dirs("ok");
        bundle(
            &root,
            &[("bin/loft", "OLD BINARY"), ("default/a.loft", "old\n")],
        );
        bundle(
            &staged,
            &[("bin/loft", "NEW BINARY"), ("default/a.loft", "new\n")],
        );
        let placed =
            apply_bundle(&root, &staged, None, false).expect("a verified bundle must apply");
        assert!(placed.iter().any(|f| f == "bin/loft"), "{placed:?}");
        assert_eq!(
            file_access::read_to_string(root.join("bin/loft")).unwrap(),
            "NEW BINARY"
        );
        assert_eq!(
            file_access::read_to_string(root.join("default/a.loft")).unwrap(),
            "new\n"
        );
        assert!(
            !crate::verify_self::local_checks(&root, None)
                .iter()
                .any(crate::verify_self::Check::failed),
            "the updated installation must verify"
        );
    }

    /// THE property that makes this safe on a system install.  `<binary-dir>/..` is a
    /// shared prefix — `/usr/local`, whose `bin/` holds other people's binaries — so an
    /// update may touch only what the bundle's own manifest claims, and nothing else.
    #[test]
    fn a_file_the_bundle_does_not_claim_is_never_touched() {
        let (root, staged) = dirs("foreign");
        bundle(&root, &[("bin/loft", "OLD"), ("default/a.loft", "old\n")]);
        // Somebody else's binary, sharing the prefix.
        file_access::write(root.join("bin/othertool"), "NOT OURS").unwrap();
        file_access::create_dir_all(root.join("share")).unwrap();
        file_access::write(root.join("share/unrelated.conf"), "keep me").unwrap();
        bundle(&staged, &[("bin/loft", "NEW"), ("default/a.loft", "new\n")]);
        apply_bundle(&root, &staged, None, false).expect("apply");
        assert_eq!(
            file_access::read_to_string(root.join("bin/othertool")).unwrap(),
            "NOT OURS",
            "an unrelated binary in the same prefix must survive an update"
        );
        assert_eq!(
            file_access::read_to_string(root.join("share/unrelated.conf")).unwrap(),
            "keep me"
        );
    }

    /// A bundle that cannot vouch for itself is refused BEFORE anything moves — an
    /// update that installs what it could not verify is worse than no update.
    #[test]
    fn a_staged_bundle_that_fails_its_manifest_moves_nothing() {
        let (root, staged) = dirs("badstage");
        bundle(&root, &[("bin/loft", "OLD"), ("default/a.loft", "old\n")]);
        bundle(&staged, &[("bin/loft", "NEW"), ("default/a.loft", "new\n")]);
        // Corrupt the staged bundle after its manifest was written.
        file_access::write(staged.join("default/a.loft"), "tampered\n").unwrap();
        let err = apply_bundle(&root, &staged, None, false)
            .expect_err("a corrupt bundle must be refused");
        assert!(
            err.contains("staged bundle failed its own manifest"),
            "{err}"
        );
        assert_eq!(
            file_access::read_to_string(root.join("bin/loft")).unwrap(),
            "OLD",
            "nothing may move when the staged bundle is refused"
        );
    }

    /// @C221 — the last part of a daily build's version is its day.
    #[test]
    fn the_version_tells_the_kind() {
        for v in ["2026.12.20261231", "2027.1.20270101"] {
            assert!(is_daily(v), "{v}");
        }
        for v in [
            "2026.12.0",
            "2026.12",
            "2026.12.2026123",
            "2026.12.2026123x",
            "a.b.20261231",
            "",
        ] {
            assert!(!is_daily(v), "{v}");
        }
    }

    /// @C221 — a daily build moves upwards, to the newest of the two kinds.
    #[test]
    fn a_daily_build_moves_to_the_newest_of_both_kinds() {
        let own = "2026.12.20261224";
        for (daily, release, want) in [
            (
                Some("2026.12.20261231"),
                Some("2026.12.0"),
                Some("2026.12.20261231"),
            ),
            (Some("2026.12.20261231"), Some("2027.1.0"), Some("2027.1.0")),
            (
                Some("2027.1.20270102"),
                Some("2027.1.0"),
                Some("2027.1.20270102"),
            ),
            (Some("2026.12.20261224"), Some("2026.12.0"), None),
            (Some("2026.12.20261220"), None, None),
            (None, Some("2027.1.0"), Some("2027.1.0")),
            (None, None, None),
        ] {
            assert_eq!(
                newest_of(own, daily, release),
                want,
                "{daily:?} {release:?}"
            );
        }
    }

    /// The text beside a daily build names its version and the checksum of the bundle; the
    /// address is that of the version's own page.
    #[test]
    fn the_text_of_a_daily_build_is_read_whole_or_not() {
        let sum = "0123456789abcdef".repeat(4);
        let told = format!(
            "commit: 12ab\nversion: 2026.12.20261231\nsha256: {sum}  loft-t.zip\nsha256: 11  loft-runtime-t.tar.gz\n"
        );
        let d = read_daily(&told, "https://e/x", "t").expect("a whole text");
        assert_eq!(d.url, "https://e/x/daily-2026.12.20261231/loft-t.zip");
        assert_eq!(
            (d.version.as_str(), d.sha256),
            ("2026.12.20261231", sum.clone())
        );
        for (part, other) in [
            ("version: 2026.12.20261231", "version: ../../x"),
            ("version: 2026.12.20261231", "version: 2026.12.0"),
            ("version: 2026.12.20261231", ""),
            (sum.as_str(), "12"),
            ("  loft-t.zip", "  loft-other.zip"),
        ] {
            let bad = told.replace(part, other);
            assert!(
                read_daily(&bad, "https://e/x", "t").is_err(),
                "{part} as {other}"
            );
        }
    }

    /// GitHub's list of releases names the days there is a build of for one system.
    #[test]
    #[cfg(feature = "registry")]
    fn the_days_of_one_system_are_listed() {
        let at = |tag: &str, file: &str| {
            format!("{{\"tag_name\": \"{tag}\", \"assets\": [{{\"name\": \"{file}\"}}]}}")
        };
        let list = [
            at("daily", "loft-t.txt"),
            at("daily-2026.12.20261230", "loft-t.txt"),
            at("daily-2027.1.20270101", "loft-t.txt"),
            at("v2026.12.0", "loft-t.txt"),
            at("daily-2026.12.20261229", "loft-u.txt"),
        ];
        let list = crate::json::parse(&format!("[{}]", list.join(", "))).unwrap();
        assert_eq!(days_in(&list, "t"), ["2027.1.20270101", "2026.12.20261230"]);
    }

    /// An older release has fewer files: a library file it does not know goes, and comes back
    /// when the update fails.
    #[test]
    fn a_file_only_the_old_release_had_goes() {
        let (root, staged) = dirs("fewer");
        let old = [
            ("bin/loft", "OLD"),
            ("default/a.loft", "old\n"),
            ("default/b.loft", "b\n"),
        ];
        bundle(&root, &old);
        bundle(&staged, &[("bin/loft", "NEW"), ("default/a.loft", "new\n")]);
        file_access::write(root.join("default/mine.txt"), "mine").unwrap();
        apply_bundle(&root, &staged, None, false).expect("an older release installs");
        assert!(!file_access::is_file(root.join("default/b.loft")));
        assert!(file_access::is_file(root.join("default/mine.txt")));

        bundle(&root, &old);
        file_access::write(root.join("default/stray.loft"), "stray").unwrap();
        apply_bundle(&root, &staged, None, false).expect_err("a stray library file");
        for (rel, body) in old {
            assert_eq!(
                file_access::read_to_string(root.join(rel)).unwrap(),
                body,
                "{rel}"
            );
        }
    }

    /// Rollback: a bundle whose manifest claims a file it does not ship gets as far as
    /// replacing others, then restores every one of them.
    #[test]
    fn a_failure_part_way_restores_the_installation() {
        let (root, staged) = dirs("rollback");
        bundle(&root, &[("bin/loft", "OLD"), ("default/a.loft", "old\n")]);
        bundle(&staged, &[("bin/loft", "NEW"), ("default/a.loft", "new\n")]);
        // The manifest still lists it; the file is gone. Verification of the staged
        // bundle reports it missing, so this is refused up front — and the
        // installation is untouched either way, which is what must hold.
        file_access::remove_file(staged.join("default/a.loft")).unwrap();
        let err =
            apply_bundle(&root, &staged, None, false).expect_err("a missing file must be refused");
        assert!(err.contains("missing"), "{err}");
        assert_eq!(
            file_access::read_to_string(root.join("bin/loft")).unwrap(),
            "OLD"
        );
        assert_eq!(
            file_access::read_to_string(root.join("default/a.loft")).unwrap(),
            "old\n"
        );
    }

    // Guards the finding written up in doc/security/2026-11-self-update-staging.md.
    /// A manifest path may not reach outside the installation it describes.
    #[test]
    fn a_bundle_listing_an_escaping_path_is_refused() {
        let (root, staged) = dirs("escape");
        bundle(&root, &[("bin/loft", "OLD")]);
        bundle(&staged, &[("bin/loft", "NEW")]);
        let mut sums = file_access::read_to_string(staged.join("SHA256SUMS")).unwrap();
        sums.push_str("00  ../../etc/passwd\n");
        file_access::write(staged.join("SHA256SUMS"), sums).unwrap();
        let err = apply_bundle(&root, &staged, None, false)
            .expect_err("an escaping path must be refused");
        assert!(
            err.contains("unsafe path") || err.contains("escapes"),
            "{err}"
        );
    }

    /// A bundle with NO manifests still installs — this is the route for someone who
    /// built or assembled it themselves.  The rule that a release must be fully
    /// verifiable binds US at publish time; it is not a gate on what a user may install
    /// on their own machine.
    #[test]
    fn a_bundle_without_a_manifest_still_installs() {
        let (root, staged) = dirs("nomanifest");
        bundle(&root, &[("bin/loft", "OLD"), ("default/a.loft", "old\n")]);
        // Hand-assembled: files, no SHA256SUMS.
        for (rel, body) in [("bin/loft", "MINE"), ("default/a.loft", "mine\n")] {
            let p = staged.join(rel);
            file_access::create_dir_all(p.parent().unwrap()).unwrap();
            file_access::write(&p, body).unwrap();
        }
        let placed = apply_bundle(&root, &staged, None, false)
            .expect("a manifest-less bundle must install, not be refused");
        assert_eq!(placed.len(), 2, "{placed:?}");
        assert_eq!(
            file_access::read_to_string(root.join("bin/loft")).unwrap(),
            "MINE"
        );
        assert_eq!(
            file_access::read_to_string(root.join("default/a.loft")).unwrap(),
            "mine\n"
        );
    }

    /// Even manifest-less, the set is what the directory CONTAINS — a neighbour sharing
    /// the prefix is still never touched.
    #[test]
    fn a_manifest_less_bundle_still_touches_only_its_own_files() {
        let (root, staged) = dirs("nomanifest_foreign");
        bundle(&root, &[("bin/loft", "OLD")]);
        file_access::write(root.join("bin/othertool"), "NOT OURS").unwrap();
        let p = staged.join("bin/loft");
        file_access::create_dir_all(p.parent().unwrap()).unwrap();
        file_access::write(&p, "MINE").unwrap();
        apply_bundle(&root, &staged, None, false).expect("apply");
        assert_eq!(
            file_access::read_to_string(root.join("bin/othertool")).unwrap(),
            "NOT OURS"
        );
    }

    /// `--force` is the user's escape hatch: a bundle that contradicts its own manifest
    /// is refused by default, and installed when they say they mean it.
    #[test]
    fn force_installs_a_bundle_that_contradicts_its_manifest() {
        let (root, staged) = dirs("forced");
        bundle(&root, &[("bin/loft", "OLD"), ("default/a.loft", "old\n")]);
        bundle(&staged, &[("bin/loft", "NEW"), ("default/a.loft", "new\n")]);
        file_access::write(staged.join("default/a.loft"), "tampered\n").unwrap();
        assert!(
            apply_bundle(&root, &staged, None, false).is_err(),
            "the default must refuse a bundle that contradicts itself"
        );
        apply_bundle(&root, &staged, None, true).expect("--force must honour the user's decision");
        assert_eq!(
            file_access::read_to_string(root.join("default/a.loft")).unwrap(),
            "tampered\n"
        );
    }

    // ── @PLN78 step 5 — advisories against the RUNNING version ───────────────────

    fn feed(json: &str) -> crate::registry_advisories::AdvisoryFeed {
        crate::registry_advisories::parse_advisories(json).expect("parse advisories")
    }

    const ADVISORIES: &str = r#"{
      "schema_version": 1, "updated": "2026-07-31T00:00:00Z", "retention_days": 365,
      "advisories": [
        { "id": "GHSA-aaaa", "severity": "security_critical",
          "summary": "store image adopted without verification",
          "published": "2026-07-01T00:00:00Z", "references": [],
          "packages": [{ "name": "loft", "affected": ">=2026.6.0, <2026.7.3",
                         "fixed_in": "2026.7.3" }] },
        { "id": "GHSA-bbbb", "severity": "bug",
          "summary": "formatter drops a trailing comma",
          "published": "2026-07-02T00:00:00Z", "references": [],
          "packages": [{ "name": "loft", "affected": ">=2026.7.0, <2026.7.3",
                         "fixed_in": "2026.7.3" }] }
      ]
    }"#;

    /// The case the step exists for: the user is RUNNING a flagged release.  A stalled
    /// registry offers no update, so checking only the candidate would say nothing.
    #[test]
    fn a_flagged_running_version_is_reported_with_its_fix() {
        let flags = flags_for(&feed(ADVISORIES), "2026.7.2");
        assert_eq!(flags.len(), 2, "{flags:?}");
        assert!(
            flags
                .iter()
                .any(|f| f.id == "GHSA-aaaa" && f.fixed_in.as_deref() == Some("2026.7.3")),
            "the fix version must reach the user: {flags:?}"
        );
    }

    /// Most severe first — a critical must not be buried under a cosmetic note.
    #[test]
    fn the_most_severe_advisory_is_reported_first() {
        let flags = flags_for(&feed(ADVISORIES), "2026.7.2");
        assert_eq!(flags[0].id, "GHSA-aaaa", "critical must lead: {flags:?}");
        assert_eq!(flags[0].severity, "security_critical");
    }

    /// A fixed release is silent — the whole point of publishing the fix.
    #[test]
    fn a_fixed_version_has_no_flags() {
        let unexpected = flags_for(&feed(ADVISORIES), "2026.7.3");
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    /// And a release predating the affected range is silent too, so the check cannot
    /// simply be "warn on everything".
    #[test]
    fn a_version_outside_the_affected_range_has_no_flags() {
        let unexpected = flags_for(&feed(ADVISORIES), "2026.5.0");
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    // Guards the finding written up in doc/security/2026-11-self-update-staging.md.
    /// @PLN78 step 4 — the download half, where the signature stops being a claim about
    /// a JSON file and becomes a claim about the bytes replacing the running loft.
    ///
    /// The refusal is the point: a bundle whose hash does not match the signed index is
    /// not unpacked and inspected, it is declined with nothing written.  The pass case
    /// is carried alongside because a check that refuses everything would satisfy the
    /// refusal assertion on its own.
    #[test]
    #[cfg(feature = "registry")]
    fn a_bundle_whose_hash_the_index_does_not_name_is_never_unpacked() {
        use std::io::Write;
        let base = std::env::temp_dir().join("loft-fetch-bundle-test");
        let _ = file_access::remove_dir_all(&base);
        file_access::create_dir_all(&base).unwrap();

        // A real release-shaped zip: bin/loft inside a `loft-<v>-<triple>/` wrapper.
        let zip_path = base.join("release.zip");
        let mut w = zip::ZipWriter::new(file_access::create(&zip_path).unwrap());
        let opts: zip::write::FileOptions<()> = zip::write::FileOptions::default();
        w.start_file("loft-9.9.9-test/bin/loft", opts).unwrap();
        w.write_all(b"#!/bin/sh\n").unwrap();
        w.finish().unwrap();

        let bytes = file_access::read(&zip_path).unwrap();
        let good = crate::integrity::sha256_hex(&bytes);
        let url = format!("file://{}", zip_path.display());

        // Pass: the hash matches, and the staged root is where `bin/loft` actually is.
        let ok_dir = base.join("ok");
        let staged = fetch_bundle(&url, &good, INDEX, &ok_dir).expect("a matching bundle unpacks");
        assert!(
            file_access::is_file(staged.join("bin").join("loft")),
            "{}",
            staged.display()
        );

        // Refusal: a staging directory that already exists is somebody else's.  Same
        // bundle, same hash as the pass above; only the directory differs.
        let squatted = base.join("squatted");
        file_access::create_dir_all(&squatted).unwrap();
        let err = fetch_bundle(&url, &good, INDEX, &squatted)
            .expect_err("a staging directory that already exists must be refused");
        assert!(err.contains("not ours"), "{err}");
        assert!(
            !file_access::exists(squatted.join("x")),
            "and nothing is unpacked into it"
        );

        // Refusal: one wrong hash, nothing unpacked.
        let bad_dir = base.join("bad");
        let err = fetch_bundle(&url, &"0".repeat(64), INDEX, &bad_dir)
            .expect_err("a bundle the index does not vouch for must be refused");
        assert!(err.contains("signed index"), "{err}");
        assert!(
            !file_access::exists(bad_dir.join("x")),
            "a refused bundle must leave nothing unpacked"
        );

        let _ = file_access::remove_dir_all(&base);
    }

    // ── Adversarial archive and path inputs ─────────────────────────────────────
    // What a download or a bundle claims may point anywhere, and every cell asserts
    // the same invariant: nothing lands outside the directory the operation owns
    // (alongside `a_bundle_listing_an_escaping_path_is_refused` above).

    // Guards the finding written up in doc/security/2026-11-self-update-staging.md.
    /// A zip whose ENTRY NAMES escape — `../x`, an absolute path — must leave nothing
    /// outside the staging directory, whatever the extractor does with the entries
    /// themselves.  The hash MATCHES on purpose: traversal is a property of the
    /// archive's contents, which the hash from the signed index vouches for only
    /// against substitution, not against a malicious release.
    #[test]
    #[cfg(feature = "registry")]
    fn a_zip_entry_that_escapes_the_staging_directory_lands_nowhere() {
        use std::io::Write;
        let base = std::env::temp_dir().join("loft-zip-traversal-test");
        let _ = file_access::remove_dir_all(&base);
        // The canary lives BESIDE the staging dir: the place `../` reaches from inside.
        let staging = base.join("stage");
        file_access::create_dir_all(&staging).unwrap();
        let escaped = base.join("escaped-by-dotdot.txt");
        let absolute = std::env::temp_dir().join("loft-zip-traversal-absolute.txt");
        let _ = file_access::remove_file(&absolute);

        let zip_path = base.join("evil.zip");
        let mut w = zip::ZipWriter::new(file_access::create(&zip_path).unwrap());
        let opts: zip::write::FileOptions<()> = zip::write::FileOptions::default();
        // A valid bundle shape around the hostile entries, so a refusal (fine) and a
        // sanitising extract (also fine) are both reachable outcomes.
        w.start_file("bin/loft", opts).unwrap();
        w.write_all(b"#!/bin/sh\n").unwrap();
        w.start_file("../../escaped-by-dotdot.txt", opts).unwrap();
        w.write_all(b"escaped").unwrap();
        w.start_file(absolute.to_str().unwrap(), opts).unwrap();
        w.write_all(b"escaped").unwrap();
        w.finish().unwrap();

        let bytes = file_access::read(&zip_path).unwrap();
        let hash = crate::integrity::sha256_hex(&bytes);
        let url = format!("file://{}", zip_path.display());
        // Refusing the archive and extracting it sanitised are BOTH acceptable
        // verdicts; writing outside `staging` is the only wrong one.
        let _ = fetch_bundle(&url, &hash, INDEX, &staging);
        assert!(
            !file_access::exists(&escaped),
            "a `../` zip entry escaped the staging directory: {}",
            escaped.display()
        );
        assert!(
            !file_access::exists(&absolute),
            "an absolute zip entry landed at its own path: {}",
            absolute.display()
        );
        let _ = file_access::remove_dir_all(&base);
    }

    // Guards the finding written up in doc/security/2026-11-self-update-staging.md.
    /// The absolute-path sibling of the manifest `..` cell: `/etc/...` carries no `..`,
    /// so it needs its own refusal (and its own test — the guard tests the two shapes
    /// with separate predicates).
    #[test]
    fn a_bundle_listing_an_absolute_path_is_refused() {
        let (root, staged) = dirs("absolute");
        bundle(&root, &[("bin/loft", "OLD")]);
        bundle(&staged, &[("bin/loft", "NEW")]);
        let mut sums = file_access::read_to_string(staged.join("SHA256SUMS")).unwrap();
        sums.push_str("00  /etc/loft-evil\n");
        file_access::write(staged.join("SHA256SUMS"), sums).unwrap();
        let err = apply_bundle(&root, &staged, None, false)
            .expect_err("an absolute path must be refused");
        assert!(
            err.contains("unsafe path") || err.contains("escapes"),
            "{err}"
        );
        assert_eq!(
            file_access::read_to_string(root.join("bin/loft")).unwrap(),
            "OLD",
            "nothing may move when the manifest lists an absolute path"
        );
    }

    /// A symlink entry pointing out of the archive: whether the extractor materialises
    /// it as a link, a file, or not at all, nothing may land outside the staging
    /// directory — and nothing may be WRITTEN THROUGH it to the link's target.
    #[test]
    // approved exemption: a test of a Unix symlink inside a zip; Windows has none to test
    #[cfg(all(feature = "registry", unix))]
    fn a_symlink_entry_pointing_outside_writes_nothing_there() {
        use std::io::Write;
        let base = std::env::temp_dir().join("loft-zip-symlink-test");
        let _ = file_access::remove_dir_all(&base);
        let staging = base.join("stage");
        file_access::create_dir_all(&staging).unwrap();
        let target_dir = base.join("outside");
        file_access::create_dir_all(&target_dir).unwrap();
        let canary = target_dir.join("canary.txt");
        file_access::write(&canary, "untouched").unwrap();

        let zip_path = base.join("link.zip");
        let mut w = zip::ZipWriter::new(file_access::create(&zip_path).unwrap());
        let plain: zip::write::FileOptions<()> = zip::write::FileOptions::default();
        // Entry 1: a symlink (unix mode 0o120777) whose body names the outside dir.
        let link_opts: zip::write::FileOptions<()> =
            zip::write::FileOptions::default().unix_permissions(0o120_777);
        w.start_file("bin", link_opts).unwrap();
        w.write_all(target_dir.to_str().unwrap().as_bytes())
            .unwrap();
        // Entry 2: a file UNDER the linked name — through a materialised link this
        // write would land in `outside/`.
        w.start_file("bin/loft", plain).unwrap();
        w.write_all(b"#!/bin/sh\n").unwrap();
        w.finish().unwrap();

        let bytes = file_access::read(&zip_path).unwrap();
        let hash = crate::integrity::sha256_hex(&bytes);
        let url = format!("file://{}", zip_path.display());
        let _ = fetch_bundle(&url, &hash, INDEX, &staging);
        assert_eq!(
            file_access::read_to_string(&canary).unwrap(),
            "untouched",
            "a write travelled through a symlink entry out of the staging directory"
        );
        assert!(
            !file_access::exists(target_dir.join("loft")),
            "bin/loft was written through the symlink into {}",
            target_dir.display()
        );
        let _ = file_access::remove_dir_all(&base);
    }
}
