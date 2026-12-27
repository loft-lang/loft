// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! The language suite beside this repository (@PLN193), for the sweeps that walk "every
//! program": the IR codec round-trip, the ownership oracle's leak scan, the whole-corpus
//! interpreter run.  The corpus RUNNERS (`wrap`'s chunks, `native`'s chunks) do not use this —
//! the suite's own runner and the required `Language suite` check carry those programs — but
//! a sweep that asked a question of every program before the move still asks it of every
//! program.  `scripts/corpus.py` and `scripts/corpus_files.sh` are the same list for the
//! scripts; the three must agree.

use loft::file_access as fa;
use std::path::{Path, PathBuf};

/// `$LOFT_SUITE_DIR`, else `../loft-suite` beside the repository root (the working directory
/// of a test binary); a relative value is taken from that root.
pub fn suite_dir() -> PathBuf {
    let d = std::env::var("LOFT_SUITE_DIR").unwrap_or_else(|_| "../loft-suite".to_string());
    PathBuf::from(d)
}

/// Every program of the suite, sorted: the rule cells (`rules/<chapter>/<rule>/*.loft`), then
/// the attic (`attic/scripts/*.loft`).  A file a sibling cell imports (`use <name>;`) is that
/// cell's library, not a program, and is left out: it may declare no entry point at all.  Empty without the checkout, and SAID on stderr, so a
/// sweep over 431 programs never reads as the sweep over 2300.
pub fn suite_programs() -> Vec<PathBuf> {
    let dir = suite_dir();
    if !fa::is_dir(dir.join("rules")) {
        eprintln!(
            "no language suite at {} — its programs are NOT in this sweep (LOFT_SUITE_DIR)",
            dir.display()
        );
        return Vec::new();
    }
    let mut out = Vec::new();
    for chapter in loft_files_or_dirs(&dir.join("rules")) {
        for rule in loft_files_or_dirs(&chapter) {
            let cells: Vec<PathBuf> = loft_files_or_dirs(&rule)
                .into_iter()
                .filter(|p| is_loft(p))
                .collect();
            let libraries = imported_names(&cells);
            out.extend(
                cells
                    .into_iter()
                    .filter(|p| fa::file_stem(p).is_none_or(|s| !libraries.contains(&s))),
            );
        }
    }
    out.sort();
    let mut attic: Vec<PathBuf> = loft_files_or_dirs(&dir.join("attic").join("scripts"))
        .into_iter()
        .filter(|p| is_loft(p))
        .collect();
    attic.sort();
    out.extend(attic);
    out
}

/// Every program a sweep of the corpus reads: `tests/scripts`, sorted, then [`suite_programs`].
#[allow(dead_code)]
pub fn programs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fa::read_dir("tests/scripts")
        .expect("tests/scripts")
        .into_iter()
        .map(|e| e.os_spelling())
        .filter(|p| fa::has_extension(p, "loft"))
        .collect();
    out.sort();
    out.extend(suite_programs());
    out
}

/// One part of a sweep that parses every program in this process: it hands the programs of its
/// part one by one, and [`Sweep::finish`] fails on each it could not read.  A program is left
/// out only where it declares an `@EXPECT_ERROR`; any other that stops parsing would go
/// unchecked while the sweep stays green.
#[allow(dead_code)]
pub struct Sweep {
    data: loft::data::Data,
    db: loft::database::Stores,
    programs: std::vec::IntoIter<PathBuf>,
    pub checked: usize,
    pub refused: usize,
    unread: Vec<String>,
}

#[allow(dead_code)]
impl Sweep {
    /// Every `parts`-th program from `part` on, each parsed on a copy of `stdlib`.
    pub fn new(
        part: usize,
        parts: usize,
        (data, db): (loft::data::Data, loft::database::Stores),
    ) -> Self {
        let mine: Vec<PathBuf> = programs().into_iter().skip(part).step_by(parts).collect();
        Sweep {
            data,
            db,
            programs: mine.into_iter(),
            checked: 0,
            refused: 0,
            unread: Vec::new(),
        }
    }

    /// The next program that parses, with its parser.  A warning leaves the program whole
    /// (`Parser::parse` answers false for one); only an error leaves nothing to check.
    pub fn next_program(&mut self) -> Option<(PathBuf, loft::parser::Parser)> {
        loop {
            let script = self.programs.next()?;
            let source = fa::read_to_string(&script).unwrap_or_default();
            let mut p = loft::parser::Parser::new();
            p.data = self.data.clone();
            p.database = self.db.clone();
            // Without them a program that uses a fixture library fails to parse, after a search
            // that costs it most of a second.
            p.lib_dirs = args_lib_dirs(&source, &script);
            p.parse(&script.to_string_lossy(), false);
            let error = loft::diagnostics::Level::Error;
            if p.diagnostics.level() < error {
                self.checked += 1;
                return Some((script, p));
            }
            if super::declares_expect_error(&source) {
                self.refused += 1;
                continue;
            }
            let entries = p.diagnostics.entries();
            let first = entries.iter().find(|e| e.level >= error);
            self.unread.push(format!(
                "{}: {}",
                script.display(),
                first.map_or("", |e| e.message.as_str())
            ));
        }
    }

    /// Fails on a program that does not parse and does not say so, and on a part that read
    /// next to nothing.
    pub fn finish(&self) {
        assert!(
            self.unread.is_empty(),
            "{} programs do not parse and declare no @EXPECT_ERROR, so they are not checked:\n{}",
            self.unread.len(),
            self.unread.join("\n")
        );
        assert!(
            self.checked > 20,
            "expected many programs to parse, got {}",
            self.checked
        );
    }
}

/// One test per part of a corpus sweep: `$body(part, parts)` runs on the CLI's stack, and `$parts`
/// names their number.  Each part takes every `parts`-th program, so a new program lands in one
/// by itself and the parts take about as long as one another.  A part more is a line more at the
/// call.
#[allow(unused_macros)]
macro_rules! corpus_parts {
    ($parts:ident, $body:path: $($name:ident = $k:expr),* $(,)?) => {
        // The parts are 0, 1, 2, …: one left out or named twice would skip its programs.
        const $parts: usize = {
            let parts = [$($k),*];
            let mut i = 0;
            while i < parts.len() {
                assert!(parts[i] == i);
                i += 1;
            }
            parts.len()
        };
        $(
            #[test]
            fn $name() {
                common::on_cli_stack(|| $body($k, $parts));
            }
        )*
    };
}
#[allow(unused_imports)]
pub(crate) use corpus_parts;

/// The `--lib <dir>` directories a program's `// @ARGS:` lines name (its first 20 lines).  A
/// relative directory is relative to where the program's own runner runs it: the language
/// suite's root for a suite cell (its runner's working directory), the repository root for
/// everything else.
pub fn args_lib_dirs(source: &str, file: &Path) -> Vec<String> {
    let suite = suite_dir();
    let in_suite = file.starts_with(&suite);
    let mut out = Vec::new();
    for line in source.lines().take(20) {
        if let Some(args) = line.trim().strip_prefix("// @ARGS:") {
            let mut tokens = args.split_whitespace();
            while let Some(tok) = tokens.next() {
                if tok == "--lib"
                    && let Some(dir) = tokens.next()
                {
                    if in_suite && !fa::is_absolute(dir) {
                        out.push(suite.join(dir).to_string_lossy().to_string());
                    } else {
                        out.push(dir.to_string());
                    }
                }
            }
        }
    }
    out
}

/// The names the files import with a top-level `use`, whatever follows the name.
fn imported_names(files: &[PathBuf]) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for f in files {
        let Ok(text) = fa::read_to_string(f) else {
            continue;
        };
        for line in text.lines() {
            // `use lib;`, `use lib as l;`, `use lib::*;`, `use lib::(a, b);`.
            if let Some(rest) = line.trim_start().strip_prefix("use ") {
                let rest = rest.trim_start();
                let end = rest
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(rest.len());
                out.insert(rest[..end].to_string());
            }
        }
    }
    out
}

fn loft_files_or_dirs(dir: &Path) -> Vec<PathBuf> {
    fa::read_dir(dir)
        .map(|entries| entries.into_iter().map(|e| e.os_spelling()).collect())
        .unwrap_or_default()
}

fn is_loft(p: &Path) -> bool {
    fa::is_file(p) && fa::has_extension(p, "loft")
}

/// A program a `[sandbox]` policy governs: an ACTIVE policy in the nearest `loft.toml` within
/// four directories above it — the walk `loft --tests` makes (`test_runner::sandbox_policy_for`).
/// Its admission refusals are the program's expectations, so a sweep that parses in-process
/// without applying the policy would read every one as unmatched; the suite's own runner, which
/// runs the CLI, is where such a cell is judged.
#[allow(dead_code)]
pub fn under_sandbox_policy(p: &Path) -> bool {
    let mut dir = p.parent();
    for _ in 0..4 {
        let Some(d) = dir else { return false };
        if let Ok(content) = fa::read_to_string(d.join("loft.toml"))
            && loft::sandbox::parse_sandbox_config(&content).is_active()
        {
            return true;
        }
        dir = d.parent();
    }
    false
}
