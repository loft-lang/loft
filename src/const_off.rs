// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — The parser
//! `LOFT_NO_CONST=<list>` — the source files whose `const` counts as not written.
//!
//! The list names one file on a line, from the list's own directory; an empty line and one that
//! starts with `#` name none.  In such a file the parser reads the word where it stands and takes
//! it as absent: on a parameter, a local, a field, a type inside `fn(const T)` and a return type.
//! A constant at the top of a file is the same definition with and without it, and stays.
//!
//! It measures what the word is needed for.  It changes what a program may write, so no build
//! that is given to anyone is made with it.

use crate::file_access as fa;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::OnceLock;

const SWITCH: &str = "LOFT_NO_CONST";

fn listed() -> &'static Result<BTreeSet<String>, String> {
    static LIST: OnceLock<Result<BTreeSet<String>, String>> = OnceLock::new();
    LIST.get_or_init(|| match std::env::var_os(SWITCH) {
        Some(list) if !list.is_empty() => read(Path::new(&list)),
        _ => Ok(BTreeSet::new()),
    })
}

/// The one spelling of `file`, where it exists.
fn canonical(file: impl fa::HostPath) -> Option<String> {
    fa::canonical(file).map(|f| f.portable())
}

fn read(list: &Path) -> Result<BTreeSet<String>, String> {
    let told = |what: String| format!("{SWITCH}={}: {what}", list.display());
    let text = fa::read_to_string(list).map_err(|e| told(e.to_string()))?;
    let home = list.parent().unwrap_or(Path::new(""));
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| canonical(home.join(l)).ok_or_else(|| told(format!("there is no file `{l}`"))))
        .collect()
}

/// What is wrong with the list, where a run cannot use it.
#[must_use]
pub fn problem() -> Option<&'static str> {
    listed().as_ref().err().map(String::as_str)
}

/// Does `const` count as not written in `file`?
#[must_use]
pub fn skipped(file: &str) -> bool {
    listed()
        .as_ref()
        .is_ok_and(|files| !files.is_empty() && canonical(file).is_some_and(|f| files.contains(&f)))
}

/// The files the list names, for the key of what a run stores: the switch's own value is the
/// list's path, which stays while its lines change.
#[must_use]
pub fn signature() -> String {
    let files = listed().as_ref().into_iter().flatten();
    files.fold(String::new(), |all, f| all + f + ";")
}
