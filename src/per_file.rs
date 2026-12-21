// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: the per-file build's settings

//! @PLN249 B10d — the per-file build's settings, as this process reads them.
//!
//! A per-file build (`LOFT_PER_FILE=1`, NATIVE.md § The per-file build) is driven by the
//! program's own process: it builds each changed library file in a process of its own first
//! (`per_file_build` in the binary), then parses the program's file with every library placed
//! from its header and links the units.  The settings that process holds for itself are set
//! here, before the parse, rather than through the environment: the header directory the
//! build writes into and the extern lines of the other units, which the link unit defines.
//! A run builds one program and sets them once; the test runner builds one program per test
//! file and sets them for each.  A library file's own process reads them from its environment,
//! as any build does.

use std::collections::HashMap;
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

/// `LOFT_PER_FILE`: build a native program file by file (set and not `0`).  A shipped build,
/// a performance lane and every emit-only mode stay whole whatever this says: the caller
/// decides which runs it applies to.
#[must_use]
pub fn asked() -> bool {
    crate::env_once!(std::env::var("LOFT_PER_FILE").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// Set once this process knows the program it builds is built per file, before any cache is
/// asked: the stdlib and program bundles are keyed without the headers a per-file parse reads,
/// so such a run loads neither ([`planned`]).
static PLANNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// This process builds its program per file: [`planned`] answers `true` from now on.
pub fn plan() {
    PLANNED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Was [`plan`] called: is the program this process builds built per file?
#[must_use]
pub fn planned() -> bool {
    PLANNED.load(std::sync::atomic::Ordering::Relaxed)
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

/// What a library file's unit is generated from besides its source and this build
/// (`@FR-Art-Key`): the switches that change generated code
/// (`native_key::generation_switches`) and the components the file's package binds, each
/// found or absent with the build stamped beside it (`native_key::component_fingerprint`) and
/// where it was found: the C holds what the search found, a refusal or a call to that place.  A stored unit is named by it, so one
/// generated from other inputs is not found and its file is built again
/// (`per_file_build::unit_file`).
#[must_use]
pub fn unit_inputs(file: &str) -> String {
    let package: Vec<String> = std::path::Path::new(file)
        .ancestors()
        .skip(1)
        .find(|d| crate::file_access::exists(d.join("loft.toml")))
        .map(|d| d.to_string_lossy().into_owned())
        .into_iter()
        .collect();
    // The C calls a component where this build found it, so where it lies is an input too.
    let places: Vec<String> = package
        .iter()
        .filter_map(|dir| crate::native_build::prebuilt_native_lib(dir))
        .collect();
    format!(
        "{:016x}{:016x}{:016x}",
        crate::opt::native_key::generation_switches(),
        crate::opt::native_key::component_fingerprint(&package),
        crate::cache::stable_hash(&places.iter().map(String::as_bytes).collect::<Vec<_>>())
    )
}
