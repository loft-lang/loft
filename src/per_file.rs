// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: the per-file build's settings

//! @PLN249 B10d — the per-file build's settings, as this process reads them.
//!
//! A per-file build (the default of a native C build, SPLIT_BUILD.md § The per-file build) is driven by the
//! program's own process: it builds each changed library file in a process of its own first
//! (`per_file_build` in the binary), then parses the program's file with every library placed
//! from its header and links the units.  The settings that process holds for itself are set
//! here, before the parse, rather than through the environment: the header directory the
//! build writes into and the extern lines of the other units, which the link unit defines.
//! A run builds one program and sets them once; the test runner builds one program per test
//! file and sets them for each.  A library file's own process reads them from its environment,
//! as any build does.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{PoisonError, RwLock};

/// What the program's process of a per-file build set for the program it builds.
struct Config {
    /// The directory the program's headers are read from and written to.
    headers: String,
    /// The `extern const` lines of the units the program's build does not write
    /// (`c::link`, @PLN249 B9).
    seed: String,
}

static CONFIG: RwLock<Option<Config>> = RwLock::new(None);

/// Set the per-file settings of the program this process builds next.
pub fn set(headers: String, seed: String) {
    *CONFIG.write().unwrap_or_else(PoisonError::into_inner) = Some(Config { headers, seed });
}

/// Leave the per-file build: the next program this process builds is built whole.
pub fn clear() {
    *CONFIG.write().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Does this process drive a per-file build of the program it builds now?
#[must_use]
pub fn active() -> bool {
    CONFIG
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some()
}

/// The extern lines this process's per-file build was handed ([`set`]).
#[must_use]
pub fn seed() -> Option<String> {
    CONFIG
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|c| c.seed.clone())
}

/// Is a native program to be built file by file?  Yes, unless `LOFT_PER_FILE=0` (or empty),
/// which builds it as one front end, for bisecting.  Which builds take it is the caller's:
/// `main` and the test runner, each of which [`want`]s it once it has decided.
#[must_use]
pub fn asked() -> bool {
    crate::env_once!(std::env::var("LOFT_PER_FILE").map_or(true, |v| !v.is_empty() && v != "0"))
}

/// Set when this process has decided to build per file, before its first parse.
static WANTED: AtomicBool = AtomicBool::new(false);

/// This process builds per file: its program's parse reads the headers the build placed, so
/// no cached parse stands in for it (`cache::program_cache_enabled`).
pub fn want() {
    WANTED.store(true, Ordering::Relaxed);
}

/// Has this process decided to build per file ([`want`])?  An interpreted run never has.
#[must_use]
pub fn wanted() -> bool {
    WANTED.load(Ordering::Relaxed)
}

/// The directory this build writes the headers of the files it parsed into: the per-file
/// build's, else `LOFT_WRITE_HEADERS`.
#[must_use]
pub fn write_dir() -> Option<String> {
    CONFIG
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|c| c.headers.clone())
        .or_else(|| std::env::var("LOFT_WRITE_HEADERS").ok())
}

/// `LOFT_UNIT_USE=<id>=<label>=<file>[;…]`, set by the per-file build for the process that
/// builds one library file: the root it parses says `use <id>;`, and the name is bound to that
/// file whatever a search for it would find, and labelled as the program labels it, so its
/// header and its types are named as every other build names them.
fn unit_uses() -> &'static HashMap<String, (String, String)> {
    crate::env_once!(@value HashMap<String, (String, String)>, {
        std::env::var("LOFT_UNIT_USE")
            .unwrap_or_default()
            .split(';')
            .filter_map(|b| {
                let (id, rest) = b.split_once('=')?;
                let (label, file) = rest.split_once('=')?;
                Some((id.to_string(), (label.to_string(), file.to_string())))
            })
            .collect()
    })
}

/// The start of the refusal that tells the per-file driver a member built alone must be built
/// with its group (@PLN249 B18).
pub const LONE_REFUSED: &str = "a member built alone needs its group:";

/// What the refusal of a `use` that finds no file says after the library's name.
pub const LIBRARY_NOT_FOUND: &str = "not found —";

/// Whether a job's process stopped at a `use` that found no file.  A file may name a module of
/// another package that is loaded by the time the program reads the file, and the job reads the
/// file by itself: only a whole build can say whether the module is there.
#[must_use]
pub fn misses_library(why: &str) -> bool {
    why.lines()
        .any(|l| l.starts_with("error: Library '") && l.contains(LIBRARY_NOT_FOUND))
}

/// `LOFT_LONE_MEMBER=1`, set by the per-file build for the process that builds ONE member of a
/// `use` cycle while the other members keep their headers (@PLN249 B18): a partner whose
/// header names the member's definitions holds them by a late mark, bound once the member's
/// header sweep has declared them (`headers::bind_late`).
#[must_use]
pub fn lone_member() -> bool {
    crate::env_once!(std::env::var_os("LOFT_LONE_MEMBER").is_some())
}

/// The names `LOFT_UNIT_USE` binds ([`unit_uses`]): the files this job builds.
#[must_use]
pub fn unit_ids() -> Vec<String> {
    let mut ids: Vec<String> = unit_uses().keys().cloned().collect();
    ids.sort();
    ids
}

/// The file `use <id>;` is bound to ([`unit_uses`]).
#[must_use]
pub fn unit_use(id: &str) -> Option<String> {
    unit_uses().get(id).map(|(_, f)| f.clone())
}

/// The label of the file `use <id>;` is bound to ([`unit_uses`]).
#[must_use]
pub fn unit_label(id: &str) -> Option<String> {
    unit_uses().get(id).map(|(l, _)| l.clone())
}
