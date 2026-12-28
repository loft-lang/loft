// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I77 — Registry / manifest / lockfile resolution
// @I86 — Startup cache & embedded stdlib

//! The places a program's `use`s looked at, beside the files they led to: a kept program
//! ([`crate::startup_cache`], both backends) answers only while each still holds what it did.
//!
//! A `use` takes the first place that holds the name, so its answer changes when an earlier one
//! starts to: a `lib/<name>.loft`, a package beside the project, a `--lib` directory that
//! fills, a `loft.toml` between a file and its project.  "Nothing" is one of the answers
//! recorded.  Which RELEASE of a registry package is taken is the lock's and the cache's to
//! say, and is held in [`crate::resolution_scope::resolved_by`].
//!
//! Reading a place is one look at the file system, never its content.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::file_access as fa;

/// What stands at `path`, in one word.
fn stands(path: &str) -> &'static str {
    if fa::is_dir(path) {
        "dir"
    } else if fa::exists(path) {
        "file"
    } else {
        "none"
    }
}

/// The length and the time of writing of the file at `path`, for one that is large and
/// replaced as a whole.
fn stamp(path: &str) -> String {
    fa::metadata(path)
        .ok()
        .and_then(|meta| {
            let at = meta.modified().ok()?;
            let at = at.duration_since(std::time::UNIX_EPOCH).ok()?;
            Some(format!("{}-{}", meta.len(), at.as_nanos()))
        })
        .unwrap_or_else(|| "none".to_string())
}

/// The places the resolution of one parse looked at.  Cells, because a `use` is resolved by
/// helpers that see the parser through `&`.
#[derive(Debug, Default)]
pub struct ResolutionInputs {
    places: RefCell<BTreeSet<String>>,
    /// The registry's own files that had a say: its index, its advisory feed.
    stamped: RefCell<BTreeSet<String>>,
}

impl ResolutionInputs {
    /// The resolution looks whether `path` holds something.
    pub fn place(&self, path: &str) {
        if !path.is_empty() && !self.places.borrow().contains(path) {
            self.places.borrow_mut().insert(path.to_string());
        }
    }

    /// The registry's file at `path` has a say in what loads.
    pub fn stamped(&self, path: &Path) {
        self.stamped
            .borrow_mut()
            .insert(path.to_string_lossy().into_owned());
    }

    /// The lines of a kept program's manifest: every place, with what it holds now, and the
    /// `loft.toml` each of `sources` belongs to, with the nearer ones there are not.
    #[must_use]
    pub fn lines(&self, sources: &[String]) -> String {
        let mut places = self.places.borrow().clone();
        // As named and as it really lies: the resolution walks up from either.
        let dirs: BTreeSet<PathBuf> = sources
            .iter()
            .filter_map(|s| Path::new(s).parent())
            .flat_map(|d| {
                let d = if d.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    d
                };
                [d.to_path_buf(), fa::plain_canonical(d)]
            })
            .collect();
        for dir in dirs {
            for above in dir.ancestors() {
                let toml = above.join("loft.toml").to_string_lossy().into_owned();
                let found = fa::exists(&toml);
                places.insert(toml);
                if found {
                    break;
                }
            }
        }
        let mut out = String::new();
        for path in places {
            let _ = writeln!(out, "seen {} {path}", stands(&path));
        }
        for path in self.stamped.borrow().iter() {
            let _ = writeln!(out, "seen {} {path}", stamp(path));
        }
        out
    }
}

/// `None` when the place that `line` names (a line of [`ResolutionInputs::lines`] without its
/// `seen `) holds what it did, else the path that changed.
#[must_use]
pub fn changed(line: &str) -> Option<&str> {
    let Some((was, path)) = line.split_once(' ') else {
        return Some(line);
    };
    // A stamp and a word never read alike, and an absent file reads `none` as either.
    let same = was == stands(path) || (was.contains('-') && was == stamp(path));
    (!same).then_some(path)
}
