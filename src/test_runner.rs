// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F89 — Test runner (`#test`, loft --tests)

//! Test runner: discover and run callable functions in `.loft` files.

#![allow(unused_imports)] // Module used from main(), not from test builds.

use crate::data::{Data, DefType, Type};
use crate::log_config::LogConfig;
use crate::logger;
use crate::native_utils;
use crate::parser::Parser;
use crate::scopes;
use loft::file_access as fa;
use loft::interp::compile;
use loft::interp::state::State;
use loft::platform::process::{Program, Spawn};
use std::collections::HashSet;
use std::io::Write;
use std::sync::{Arc, Mutex};

/// RAII process-cwd guard for the duration of one program's execution.
///
/// loft's `file()` resolves a relative path against `source_dir`
/// (`Stores::resolve_path`), but a native crate's raw `std::fs` resolves against
/// the process cwd — so the two diverge when cwd ≠ source_dir (e.g. `loft test`
/// runs from the package root while a test file lives in `tests/`, breaking
/// imaging's `load_png`/`save_png`).  `enter_source_dir` chdir's to `source_dir`
/// for the run so native I/O anchors where loft's does; the guard restores the
/// original cwd on drop, so the NEXT serially-run test file's parse/compile is
/// unaffected.  Gated on `program_relative` so a `#cwd` program (which anchors
/// loft I/O at the cwd) keeps native I/O at the cwd too.
struct CwdGuard(Option<std::path::PathBuf>);
impl Drop for CwdGuard {
    fn drop(&mut self) {
        if let Some(prev) = self.0.take() {
            let _ = fa::set_current_dir(prev);
        }
    }
}
/// @PLN86 / #631 — the `[sandbox]` policy governing `file`, or `None` when no
/// package above it declares one.
///
/// The run path reads `loft.toml` from the directory beside the file it loads, but
/// a test file lives in `tests/` while the code it exercises lives in `src/`, so the
/// policy is at the package ROOT.  Walking up finds it from either place; without
/// that walk `loft test` would keep silently skipping admission for every package
/// laid out normally, which is the whole defect.
fn sandbox_policy_for(file: &str) -> Option<loft::sandbox::SandboxConfig> {
    let mut dir = std::path::Path::new(file).parent()?;
    for _ in 0..4 {
        if let Ok(content) = fa::read_to_string(dir.join("loft.toml")) {
            let cfg = loft::sandbox::parse_sandbox_config(&content);
            if cfg.is_active() {
                return Some(cfg);
            }
        }
        dir = dir.parent()?;
    }
    None
}

/// The root of the package a test file belongs to — the nearest ancestor holding a
/// `loft.toml`.  A test lives in `tests/` while the code it drives lives in `src/`, so
/// the walk starts beside the file and climbs.  `None` for a loose script with no
/// package around it.
fn package_root_for(file: &str) -> Option<std::path::PathBuf> {
    let mut dir = std::path::Path::new(file).parent()?;
    for _ in 0..4 {
        if fa::is_file(dir.join("loft.toml")) {
            return Some(dir.to_path_buf());
        }
        dir = dir.parent()?;
    }
    None
}

/// The path to report a definition under for coverage, or `None` when the package
/// under test is not answerable for it.
///
/// Answerable means: inside this package's own directory.  That excludes the stdlib,
/// dependencies (whether resolved from the registry cache, a lib dir, or a sibling
/// directory in the same checkout), and the test file itself — its tests are the
/// drivers, which the runner already reports on. Charging a package for a dependency
/// would make its number depend on how much of that dependency it happens to touch,
/// which says nothing about the package's own tests.
///
/// Returns the path relative to the package root, so the report reads
/// `src/regex.loft:30` rather than an absolute path nobody can scan.
fn coverage_path(src: &str, test_file: &str, root: Option<&std::path::Path>) -> Option<String> {
    if src.is_empty() || crate::file_access::is_stdlib_source(src) {
        return None;
    }
    let abs = crate::file_access::try_plain_canonical(std::path::Path::new(src))?;
    if let Some(t) = crate::file_access::try_plain_canonical(std::path::Path::new(test_file))
        && abs == t
    {
        return None;
    }
    let root = root?;
    let root = crate::file_access::try_plain_canonical(root)?;
    let rel = abs.strip_prefix(&root).ok()?;
    // This string is a REPORT — something a reader copies into an editor, and something
    // a test asserts on — not a path anything opens, so it must read the same on every
    // platform.  `to_string_lossy()` alone hands back the native separator, which made
    // the Windows leg print `src\pos.loft` against a contract (and a `loft.toml`
    // `entry = "src/<name>.loft"`) that says `src/pos.loft`.
    Some(crate::file_access::portable(rel))
}

/// loft#925 — what is known about one group of test files: those that open with
/// exactly the same `use` region and search the same library path.
enum BaseSlot {
    /// Exactly one file has asked so far, and it parsed for itself.  A base is
    /// only worth building once a second file wants the same libraries.
    Once,
    /// The group's shared parse, or `None` when it could not be built.
    ///
    /// Boxed because a `TestBase` owns a whole `Parser`, and this enum sits in a
    /// map with one entry per group — most of them `Once`.
    Shared(Option<Box<TestBase>>),
}

/// loft#925 — a completed parse of the stdlib plus one group's libraries,
/// shared by every test file that opens with exactly that `use` region.
struct TestBase {
    parser: Parser,
    /// Definition count after the stdlib and before the libraries — the boundary
    /// a per-file parse would have captured for itself, recorded here because a
    /// seeded file never loads the stdlib on its own.
    stdlib_defs: u32,
    /// Diagnostics from the shared library parse, carried forward and reported
    /// against every file in the group.
    diagnostics: Vec<String>,
}

/// loft#925 — the leading `use` region of a test file, verbatim, or `None` when
/// this file has to be parsed the ordinary way.
///
/// Verbatim rather than interpreted: the text collected here becomes the base's
/// whole source, so the parser is the one deciding what those lines mean, and a
/// group key of the same text is a group whose libraries are the same set by
/// construction.  Re-deriving the meaning here would be a second answer to a
/// question the parser already answers.
///
/// A leading file directive (`#cwd`) is part of the region rather than a reason
/// to give up.  It has to be — every one of the 81 test files in the consumer
/// that reported this opens with one, so refusing it would have made the whole
/// change do nothing for the case that motivated it.  Carrying it VERBATIM is
/// also what keeps the "let the parser decide" rule: whatever a directive means,
/// the base means the same, where deciding here that `#cwd` cannot matter would
/// be a judgement to re-check every time a directive is added.  A directive the
/// parser rejects makes the base error out, and an erroring base is refused.
///
/// `None` for everything not plainly an optional directive followed by complete
/// `use` statements — a `use` sharing its line with code, an unterminated
/// statement, a directive after a `use`, or no `use` at all.  A file with no
/// `use` may still load libraries through the auto-`use` pre-scan, which fires
/// only when a file writes none, so that is not an empty group: it is a file
/// that must parse for itself.
fn leading_use_region(source: &str) -> Option<String> {
    let mut region = String::new();
    let mut pending = String::new();
    let mut saw_use = false;
    for raw in source.lines() {
        let line = raw.trim();
        if !pending.is_empty() {
            // Continuation of a `use` that has not reached its `;` yet.
        } else if line.is_empty() || line.starts_with("//") {
            continue;
        } else if line.starts_with('#') {
            // The parser reads the directive at the very top of the file, before
            // anything else, so anywhere else it is not one.
            if saw_use || !region.is_empty() {
                return None;
            }
            region.push_str(line);
            region.push('\n');
            continue;
        } else if !(line == "use" || line.starts_with("use ") || line.starts_with("use\t")) {
            break; // first definition — the use region ends here
        }
        if !pending.is_empty() {
            pending.push(' ');
        }
        pending.push_str(line);
        let Some(end) = pending.find(';') else {
            continue; // keep reading: `use lib::(a,\n b);`
        };
        // Nothing but a comment may follow the `;` — otherwise the line holds
        // code the base must not contain.
        let tail = pending[end + 1..].trim();
        if !tail.is_empty() && !tail.starts_with("//") {
            return None;
        }
        region.push_str(&pending[..=end]);
        region.push('\n');
        pending.clear();
        saw_use = true;
    }
    if !pending.is_empty() {
        return None; // ran out of file mid-statement
    }
    saw_use.then_some(region)
}

/// loft#925 — parse `use_region` on its own, so the libraries it names are
/// parsed once for the whole group instead of once per test file.
///
/// `base_file` is a path in the test files' own directory that is never read:
/// it is what decides the source directory and the owning package, and both
/// must be the ones a test file beside it would get.
///
/// `None` — parse the group's files the ordinary way — whenever the base cannot
/// stand in for that: no stdlib, a panic, or any error-level diagnostic.  An
/// error belongs to the file the reader is being shown, so it is left to be
/// re-emitted by that file's own parse rather than replayed out of a base.
fn build_test_base(
    default_dir: &str,
    lib_dirs: &[String],
    flag_lib_dirs: &[String],
    base_file: &str,
    use_region: &str,
) -> Option<Box<TestBase>> {
    let built = build_test_base_inner(default_dir, lib_dirs, flag_lib_dirs, base_file, use_region);
    // `LOFT_TEST_BASE_REPORT=1` — say whether the sharing engaged, and for which
    // libraries.  Off by default and on stderr: a run has nothing to report here,
    // and a suite that got slower is the only reason to ask.  It is also what
    // keeps the equivalence guard honest — a sharing that quietly stopped
    // happening would leave that guard passing against itself.
    if std::env::var("LOFT_TEST_BASE_REPORT").is_ok_and(|v| v == "1" || v == "true") {
        let libs = use_region.replace('\n', " ");
        let libs = libs.trim();
        if built.is_some() {
            eprintln!("loft: test base shared — {libs}");
        } else {
            eprintln!("loft: test base refused — {libs}");
        }
    }
    built
}

/// The `default/` directory holding the stdlib, below the directory `--path` names.
///
/// Joined with a single path separator rather than concatenated (loft#1112, loft#1860):
/// `project_dir()` carries a trailing separator while `--path <dir>` arrives verbatim
/// from the command line, and `PathText::host` normalises mixed or trailing separators
/// (`--path D:\\loft/`) so the result is recognised as the stdlib (`main.rs` joins the
/// same way for an ordinary run).
fn stdlib_dir_of(default_dir: &str) -> String {
    loft::file_access::PathText::host(default_dir)
        .join("default")
        .native()
}

fn build_test_base_inner(
    default_dir: &str,
    lib_dirs: &[String],
    flag_lib_dirs: &[String],
    base_file: &str,
    use_region: &str,
) -> Option<Box<TestBase>> {
    let mut p = Parser::new();
    p.lib_dirs = lib_dirs.to_vec();
    p.flag_lib_dirs = flag_lib_dirs.to_vec();
    let stdlib_dir = stdlib_dir_of(default_dir);
    if !loft::startup_cache::warm_load_stdlib(&mut p, &stdlib_dir)
        && p.parse_stdlib(&stdlib_dir).is_err()
    {
        return None;
    }
    let stdlib_defs = p.data.definitions();
    let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        p.parse_as(base_file, use_region, false);
    }));
    if parsed.is_err() {
        return None;
    }
    if p.diagnostics.level() >= loft::diagnostics::Level::Error {
        return None;
    }
    // Only what the LIBRARY SOURCES said travels.  A diagnostic positioned at the
    // base file is one about the use region itself — a module-name clash, say —
    // and every file in the group writes that same region and re-emits it at its
    // own line.  Carrying it too would print it twice, the second time against a
    // file name that exists nowhere.
    let diagnostics = p
        .diagnostics
        .entries()
        .iter()
        .filter(|e| e.file != base_file)
        .map(loft::diagnostics::DiagEntry::to_string_compact)
        .collect();
    Some(Box::new(TestBase {
        parser: p,
        stdlib_defs,
        diagnostics,
    }))
}

/// Change to `dir` until the guard drops; `None`, or a directory that cannot be entered,
/// leaves the cwd where it is.
fn enter_dir(dir: Option<&std::path::Path>) -> CwdGuard {
    if let Some(dir) = dir
        && let Ok(prev) = std::env::current_dir()
        && fa::set_current_dir(dir).is_ok()
    {
        return CwdGuard(Some(prev));
    }
    CwdGuard(None)
}

fn enter_source_dir(source_dir: &str, program_relative: bool) -> CwdGuard {
    if program_relative
        && !source_dir.is_empty()
        && let Ok(prev) = std::env::current_dir()
        && fa::set_current_dir(source_dir).is_ok()
    {
        return CwdGuard(Some(prev));
    }
    CwdGuard(None)
}

// ── Annotations parsed from `// @` header comments ──────────────
#[derive(Default)]
pub(crate) struct Annotations {
    /// File-level `@IGNORE` — skip the entire file.
    ignore_file: bool,
    /// Per-function `@IGNORE`: `fn_name` → true.
    ignore_fn: std::collections::HashSet<String>,
    /// File-level `@EXPECT_ERROR` substrings — every one must match an error.
    expect_errors: Vec<String>,
    /// Per-function `@EXPECT_ERROR`: `fn_name` → required substrings.
    ///
    /// Ordered, like the two maps below it, because the run REPORTS the
    /// function names it satisfied — and a hash map's iteration order is
    /// randomised per process, so the same green run printed its list in a
    /// different order every time.  A report a reader diffs across runs has
    /// to be stable.
    expect_errors_fn: std::collections::BTreeMap<String, Vec<String>>,
    /// File-level `@EXPECT_WARNING` substrings — all must appear in warnings.
    expect_warnings: Vec<String>,
    /// Per-function `@EXPECT_WARNING`: `fn_name` → required substrings.
    expect_warnings_fn: std::collections::BTreeMap<String, Vec<String>>,
    /// File-level `@EXPECT_FAIL` substrings — every function is expected to
    /// panic with a message containing one of these.
    expect_fail_file: Vec<String>,
    /// Per-function `@EXPECT_FAIL`: `fn_name` → required substrings.
    expect_fail_fn: std::collections::BTreeMap<String, Vec<String>>,
    /// Each top-level function's source lines, 1-based and inclusive — up to the next
    /// `fn`/`struct`/`enum` — so a claim prefers a diagnostic its own function produced.
    fn_spans: std::collections::BTreeMap<String, (usize, usize)>,
    /// Extra --lib dirs from @ARGS.
    extra_lib_dirs: Vec<String>,
    /// --project from @ARGS.
    project: Option<String>,
    /// --production from @ARGS.
    production: bool,
    /// --log-conf from @ARGS.
    log_conf: Option<String>,
    /// Positional arguments from @ARGS (passed as argv).
    user_args: Vec<String>,
}

/// Scan the raw source for `// @` annotations.  Only comments before the
/// first non-comment, non-blank line (or before a `fn`/`struct`/`enum`
/// definition) are considered file-level.  A `// @EXPECT_FAIL` on the
/// line directly before a `fn <name>` binds to that function.
impl Annotations {
    /// The messages function `fn_name` is expected to fail with — one of them must appear in
    /// its failure — or none when it is expected to pass: its own `@EXPECT_FAIL` lines, else
    /// the file's.
    pub(crate) fn expected_failure(&self, fn_name: &str) -> Vec<String> {
        self.expect_fail_fn
            .get(fn_name)
            .cloned()
            .unwrap_or_else(|| self.expect_fail_file.clone())
    }
}

pub(crate) fn parse_annotations(src: &str) -> Annotations {
    let mut ann = Annotations::default();
    // Pending annotations not yet bound to a function.
    let mut pending = Pending::default();
    // True until we see the first fn/struct/enum definition.
    let mut in_header = true;
    // The function whose span is open, with its first line.
    let mut open_fn: Option<(String, usize)> = None;

    for (idx, line) in src.lines().enumerate() {
        let trimmed = line.trim();
        let line_nr = idx + 1;
        if trimmed.starts_with("fn ")
            || trimmed.starts_with("struct ")
            || trimmed.starts_with("enum ")
        {
            if let Some((name, start)) = open_fn.take() {
                ann.fn_spans.insert(name, (start, line_nr - 1));
            }
        }

        // Check for fn definition — bind pending annotations.
        if trimmed.starts_with("fn ") {
            in_header = false;
            if let Some(name) = trimmed
                .strip_prefix("fn ")
                .and_then(|s| s.split(&['(', ' ', '{'][..]).next())
            {
                let name = name.trim();
                if !name.is_empty() {
                    open_fn = Some((name.to_string(), line_nr));
                    pending.bind(&mut ann, name);
                }
            }
            pending = Pending::default();
            continue;
        }

        // Struct/enum definitions end the header.  A `struct` or `enum` cannot BE a
        // test, so an annotation in front of one has no function to bind to — it
        // describes a diagnostic the file must produce and becomes file-level
        // (e.g. `@EXPECT_ERROR` on invalid `struct` / `enum` declarations).
        if trimmed.starts_with("struct ") || trimmed.starts_with("enum ") {
            in_header = false;
            pending.ignore = false;
            pending.promote(&mut ann);
            continue;
        }

        // A `#test` mark (@FR-F-Test) belongs to the function below it, as the annotations
        // above it do: it neither ends their block nor binds them.
        if trimmed == "#test" {
            continue;
        }

        // Only process // comments.  Blank lines are preserved —
        // they must NOT clear pending annotations so that:
        //   // @EXPECT_ERROR: msg
        //
        //   fn test_foo() { ... }
        // still binds the annotation to test_foo.
        let Some(comment) = trimmed.strip_prefix("//") else {
            if !trimmed.is_empty() {
                // Non-comment, non-blank line — no function follows, so promote rather
                // than drop, for the reason given at the struct/enum arm above.  This is
                // the arm that reaches an annotation written INSIDE a body:
                // `persist-bind-field-store-757.loft` carries one there, and it was inert
                // — replacing its text with a warning that exists nowhere left the file
                // passing exactly as before.
                pending.promote(&mut ann);
                pending.ignore = false;
            }
            continue;
        };
        annotation_comment(comment.trim(), in_header, &mut ann, &mut pending);
    }
    if let Some((name, start)) = open_fn.take() {
        ann.fn_spans.insert(name, (start, src.lines().count()));
    }
    // Any pending annotations not followed by a fn → file-level.
    pending.promote(&mut ann);
    if pending.ignore {
        ann.ignore_file = true;
    }
    ann
}

/// One `// @…` comment: a header comment describes the file, a later one the next function.
fn annotation_comment(
    comment: &str,
    in_header: bool,
    ann: &mut Annotations,
    pending: &mut Pending,
) {
    if let Some(rest) = comment.strip_prefix("@EXPECT_ERROR:") {
        let sub = rest.trim();
        if !sub.is_empty() {
            if in_header {
                ann.expect_errors.push(sub.to_string());
            } else {
                pending.error.push(sub.to_string());
            }
        }
    } else if let Some(rest) = comment.strip_prefix("@EXPECT_WARNING:") {
        let sub = rest.trim();
        if !sub.is_empty() {
            if in_header {
                ann.expect_warnings.push(sub.to_string());
            } else {
                pending.warning.push(sub.to_string());
            }
        }
    } else if let Some(rest) = comment.strip_prefix("@EXPECT_FAIL:") {
        let sub = rest.trim();
        if !sub.is_empty() {
            if in_header {
                ann.expect_fail_file.push(sub.to_string());
            } else {
                pending.fail.push(sub.to_string());
            }
        }
    } else if comment.starts_with("@IGNORE") {
        if in_header {
            ann.ignore_file = true;
        } else {
            pending.ignore = true;
        }
    } else if let Some(rest) = comment.strip_prefix("@ARGS:") {
        parse_args_annotation(rest.trim(), ann);
    }
}

/// Annotations read since the last definition, waiting for the function they describe.
#[derive(Default)]
struct Pending {
    fail: Vec<String>,
    error: Vec<String>,
    warning: Vec<String>,
    ignore: bool,
}

impl Pending {
    /// The next definition is function `name`: the annotations are its own.
    fn bind(&mut self, ann: &mut Annotations, name: &str) {
        if !self.fail.is_empty() {
            ann.expect_fail_fn
                .entry(name.to_string())
                .or_default()
                .append(&mut self.fail);
        }
        if !self.error.is_empty() {
            ann.expect_errors_fn
                .entry(name.to_string())
                .or_default()
                .append(&mut self.error);
        }
        if !self.warning.is_empty() {
            ann.expect_warnings_fn
                .entry(name.to_string())
                .or_default()
                .append(&mut self.warning);
        }
        if self.ignore {
            ann.ignore_fn.insert(name.to_string());
        }
    }

    /// No function follows: the annotations describe the file.
    fn promote(&mut self, ann: &mut Annotations) {
        ann.expect_fail_file.append(&mut self.fail);
        ann.expect_errors.append(&mut self.error);
        ann.expect_warnings.append(&mut self.warning);
    }
}

/// Parse the token list after `@ARGS:` using the same flag convention as
/// the main CLI.  Unknown flags are silently ignored so that future flags
/// don't break old test files.
fn parse_args_annotation(s: &str, ann: &mut Annotations) {
    let tokens: Vec<&str> = s.split_whitespace().collect();
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        i += 1;
        if t == "--lib" {
            if let Some(&dir) = tokens.get(i) {
                ann.extra_lib_dirs.push(dir.to_string());
                i += 1;
            }
        } else if t == "--project" {
            if let Some(&dir) = tokens.get(i) {
                ann.project = Some(dir.to_string());
                i += 1;
            }
        } else if t == "--production" {
            ann.production = true;
        } else if t == "--log-conf" {
            if let Some(&path) = tokens.get(i) {
                ann.log_conf = Some(path.to_string());
                i += 1;
            }
        } else if t.starts_with('-') {
            // Unknown flag — skip (and consume a value arg if present).
            if tokens.get(i).is_some_and(|s| !s.starts_with('-')) {
                i += 1;
            }
        } else {
            // Positional argument — this and all remaining tokens are user args.
            ann.user_args.push(t.to_string());
            for &rest in &tokens[i..] {
                ann.user_args.push(rest.to_string());
            }
            break;
        }
    }
}

/// Maximum number of error-peeling rounds per file (loft#1242).
const MAX_PEEL: u32 = 8;

/// The 1-based line number a diagnostic points at when its path ends with `file_name`.
fn diag_line_in_file(d: &str, file_name: &str) -> Option<usize> {
    let (_, at) = d.rsplit_once(" at ")?;
    let mut parts = at.trim().rsplitn(3, ':');
    let _col = parts.next()?;
    let line = parts.next()?.parse().ok()?;
    parts
        .next()
        .filter(|p| p.ends_with(file_name))
        .map(|_| line)
}

/// Top-level `fn NAME(…) { … }` spans as `(name, first_line, last_line, runnable_assert)`,
/// 1-based inclusive, or `None` if brace matching is ambiguous (loft#1242).  A `#test` mark on
/// the line above is part of its function (`@FR-F-Test`): a span that blanks the function
/// blanks its mark, which would otherwise stand before the next definition, refused there.
fn top_level_fn_spans_full(src: &str) -> Option<Vec<(String, usize, usize, bool)>> {
    let lines: Vec<&str> = src.lines().collect();
    let mut spans = Vec::new();
    let mut start_idx = 0usize;
    while start_idx < lines.len() {
        let trimmed = lines[start_idx].trim_start();
        let is_fn = trimmed.starts_with("fn ") || trimmed.starts_with("pub fn ");
        if !is_fn {
            start_idx += 1;
            continue;
        }
        let name: String = trimmed
            .trim_start_matches("pub ")
            .trim_start_matches("fn ")
            .chars()
            .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
            .collect();
        let mut depth = 0i32;
        let mut opened = false;
        let mut end_idx = start_idx;
        while end_idx < lines.len() {
            let mut in_str = false;
            let mut prev_backslash = false;
            let chars: Vec<char> = lines[end_idx].chars().collect();
            let mut col_idx = 0usize;
            while col_idx < chars.len() {
                let ch = chars[col_idx];
                if in_str {
                    if ch == '\\' && !prev_backslash {
                        prev_backslash = true;
                        col_idx += 1;
                        continue;
                    }
                    if ch == '"' && !prev_backslash {
                        in_str = false;
                    }
                    prev_backslash = false;
                } else if ch == '"' {
                    in_str = true;
                } else if ch == '/' && col_idx + 1 < chars.len() && chars[col_idx + 1] == '/' {
                    break;
                } else if ch == '{' {
                    depth += 1;
                    opened = true;
                } else if ch == '}' {
                    depth -= 1;
                    if depth < 0 {
                        return None;
                    }
                }
                col_idx += 1;
            }
            if opened && depth == 0 {
                let zero_param = lines[start_idx].contains(&format!("{name}()"));
                let asserts = lines[start_idx..=end_idx]
                    .iter()
                    .any(|line| line.contains("assert("));
                let marked = start_idx > 0 && lines[start_idx - 1].trim() == "#test";
                let first = if marked { start_idx } else { start_idx + 1 };
                spans.push((name, first, end_idx + 1, zero_param && asserts));
                break;
            }
            end_idx += 1;
        }
        if !(opened && depth == 0) {
            return None;
        }
        start_idx = end_idx + 1;
    }
    Some(spans)
}

/// Blank out every top-level function in `src` that `round_errors` points into so a subsequent
/// parse round can unmask pass-2 diagnostics and run surviving cells (loft#1242).
fn peel_failing_fns(
    src: &str,
    round_errors: &[String],
    file_name: &str,
    ann: &Annotations,
) -> Option<(String, Vec<String>)> {
    if round_errors.is_empty() || (ann.expect_errors.is_empty() && ann.expect_errors_fn.is_empty())
    {
        return None;
    }
    let full = top_level_fn_spans_full(src)?;
    if full.iter().any(|(n, _, _, _)| n == "main") {
        return None;
    }
    let mut failing: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    for d in round_errors {
        let l = diag_line_in_file(d, file_name)?;
        let idx = full.iter().position(|(_, a, b, _)| l >= *a && l <= *b)?;
        failing.insert(idx);
    }
    if failing.len() == full.len() {
        return None;
    }
    let has_worthwhile_survivor = full.iter().enumerate().any(|(i, (name, _, _, runnable))| {
        !failing.contains(&i)
            && (*runnable
                || ann.expect_errors_fn.contains_key(name)
                || ann.expect_warnings_fn.contains_key(name)
                || !ann.expect_errors.is_empty()
                || !ann.expect_warnings.is_empty())
    });
    if !has_worthwhile_survivor {
        return None;
    }
    let survivor_text: String = src
        .lines()
        .enumerate()
        .filter(|(i, _)| {
            let line = i + 1;
            !failing
                .iter()
                .any(|idx| line >= full[*idx].1 && line <= full[*idx].2)
        })
        .map(|(_, l)| l)
        .collect::<Vec<_>>()
        .join("\n");
    for idx in &failing {
        let called = format!("{}(", full[*idx].0);
        if survivor_text.contains(&called) {
            return None;
        }
    }
    let mut out: Vec<String> = src.lines().map(str::to_string).collect();
    let mut names = Vec::new();
    for idx in &failing {
        let (name, a, b, _) = &full[*idx];
        names.push(name.clone());
        for l in *a..=*b {
            if l >= 1 && l <= out.len() {
                out[l - 1] = String::new();
            }
        }
    }
    Some((out.join("\n"), names))
}

/// Run all zero-parameter functions in `.loft` files under `root_dir` as tests.
/// Supports `@ARGS`, `@EXPECT_ERROR`, and `@EXPECT_FAIL` file annotations.
/// Returns 0 if all pass, 1 if any fail.
/// Which backend a test run compiles its tests for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TestBackend {
    Interpreter,
    /// `--native`: the C backend and the host's C compiler.
    NativeC,
}

#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines, reason = "inherited")]
pub(crate) fn run_tests(
    default_dir: &str,
    root_dir: &str,
    no_warnings: bool,
    deny_warnings: bool,
    lib_dirs: &[String],
    flag_lib_dirs: &[String],
    project: Option<&str>,
    backend: TestBackend,
    extra_native_libs: &[String],
) -> i32 {
    let native_mode = backend != TestBackend::Interpreter;
    let native_c = backend == TestBackend::NativeC;
    // A `LOFT_CGEN` run is built as one unit: the loft-written generator writes no per-file unit.
    let per_file_build =
        native_c && loft::per_file::asked() && std::env::var_os("LOFT_CGEN").is_none();
    if per_file_build {
        loft::per_file::want();
    }
    use crate::data::DefType;
    use std::collections::BTreeMap;

    // A ceiling on the store heap, for test runs only.  A test that wants tens of
    // gigabytes is a bug either way, and a corrupted length does not always end in a
    // bad dereference — often it ends in an allocation, which no time bound catches
    // and which the kernel's OOM killer answers by killing something, not necessarily
    // the culprit.  Crossing the ceiling stops the run at the growth that crossed it
    // and says which type was growing and how the rest of the heap was distributed.
    // `LOFT_MEMORY_LIMIT=0` removes it; ordinary `loft prog.loft` runs are never
    // capped, because loft is unbounded by default and a real program may want the
    // whole machine.
    loft::store_budget::apply_env_limit(loft::store_budget::DEFAULT_TEST_LIMIT);

    // Every function that returns CLEANLY is asked whether it left a store behind
    // (`@FR-H-FreeAll`: every store is freed exactly once by exit).  A residue is a WARNING
    // by default, the one a plain run prints, so a leak is noticed in a test as it is in a
    // program (#3204).  `LOFT_LEAK_CHECK=1` makes it a FAILURE: the corpus runner in
    // `tests/wrap.rs` gates the language corpus on this, and the suite that
    // runs the corpus through this runner instead must not be weaker than the
    // harness it replaces.  Armed, not default: every library testbed runs `loft test`, and
    // a gate that turns a published library's CI red overnight is a breaking change
    // (COMPATIBILITY.md), so the default warns and the suite arms the gate.  A
    // function that faulted is not asked — the halt skips scope-exit cleanup, so its residue
    // is an abort artefact (the same exemption `src/main.rs` applies at a program's exit).
    // Under `--native` the child is asked the same question through
    // `LOFT_NATIVE_LEAK_CHECK`, whose report the generated `main` prints on stderr.
    let leak_check = std::env::var_os("LOFT_LEAK_CHECK").is_some();

    struct FileResult {
        tests: Vec<(String, bool, Option<String>)>, // (fn_name, passed, fail_msg)
        warnings: Vec<String>,
        /// `Level::Advice` lines, kept SEPARATE from `warnings` so `--deny-warnings`
        /// cannot fail on them: advice reports correct code, and a library must not be
        /// unable to pass its own CI because loft gained a deprecation.  They still
        /// satisfy `@EXPECT_WARNING`, because a test asserting a diagnostic fires is
        /// asking whether it FIRED, not which tier it landed in.
        advice: Vec<String>,
        errors: Vec<String>,
    }

    // Recursively collect .loft files grouped by directory.
    fn collect_loft_files(
        dir: &std::path::Path,
        out: &mut BTreeMap<String, Vec<std::path::PathBuf>>,
    ) {
        let Ok(entries) = fa::read_dir(dir) else {
            return;
        };
        let mut files = Vec::new();
        let mut subdirs = Vec::new();
        for entry in entries {
            let path = entry.os_spelling();
            if fa::is_dir(&path) {
                // Skip hidden directories and .loft artifact dirs
                let name = fa::file_name(&path).unwrap_or_default();
                if !name.starts_with('.') {
                    subdirs.push(path);
                }
            } else if fa::extension(&path).is_some_and(|e| e.eq_ignore_ascii_case("loft")) {
                files.push(path);
            }
        }
        files.sort();
        if !files.is_empty() {
            let dir_key = dir.to_string_lossy().to_string();
            out.insert(dir_key, files);
        }
        subdirs.sort();
        for sub in subdirs {
            collect_loft_files(&sub, out);
        }
    }

    fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
        if let Some(s) = payload.downcast_ref::<String>() {
            s.clone()
        } else if let Some(s) = payload.downcast_ref::<&str>() {
            (*s).to_string()
        } else {
            "unknown panic".to_string()
        }
    }

    /// Why one native test run failed: the first `error:` line the program wrote (an
    /// assertion names itself there, as it does on the interpreter), else how it ended.
    fn native_failure(status: std::process::ExitStatus, stderr: &str) -> String {
        if let Some(line) = stderr.lines().find_map(|l| l.strip_prefix("error: ")) {
            return line.trim().to_string();
        }
        if let Some(code) = status.code() {
            return format!("native run failed (exit {code})");
        }
        if let Some(sig) = crate::platform::exit_signal(status) {
            return format!("native run killed by signal {sig}");
        }
        "native run failed".to_string()
    }

    /// What a test reads when the C backend refuses its file, before the reason.
    const C_REFUSED: &str = "the C backend does not carry this test yet";

    /// @PLN203 C5 — a file's tests on the C backend: the functions written as ONE unit
    /// (`c::emit_tests_of`), built once, and run once per test with that test's name, so each
    /// starts from fresh stores as on the interpreter.  A `main` among them runs as the program
    /// it is, in a unit of its own: it may take the file's `@ARGS` and has an exit status.  No
    /// function takes another's verdict (`@FR-F-Test`).  The verdicts, in `fns` order.
    fn c_file_tests(
        data: &Data,
        db: &loft::database::Stores,
        fns: &[(u32, String)],
        abs_file: &str,
        leak_check: bool,
        expected: &dyn Fn(&str) -> Vec<String>,
        per_file: Option<&crate::per_file_build::Prepared>,
        user_args: &[String],
    ) -> Vec<(String, Result<(), String>)> {
        let (mains, others): (Vec<_>, Vec<_>) = fns.iter().cloned().partition(|(_, n)| n == "main");
        let mut verdicts = std::collections::HashMap::new();
        for group in [mains, others] {
            if !group.is_empty() {
                verdicts.extend(c_unit_tests(
                    data, db, &group, abs_file, leak_check, expected, per_file, user_args,
                ));
            }
        }
        fns.iter()
            .map(|(_, n)| {
                let missing = || Err("the native run gave no verdict".to_string());
                (n.clone(), verdicts.get(n).cloned().unwrap_or_else(missing))
            })
            .collect()
    }

    /// One unit of [`c_file_tests`]: the file's `main` as its program, or functions as tests.
    fn c_unit_tests(
        data: &Data,
        db: &loft::database::Stores,
        fns: &[(u32, String)],
        abs_file: &str,
        leak_check: bool,
        expected: &dyn Fn(&str) -> Vec<String>,
        per_file: Option<&crate::per_file_build::Prepared>,
        user_args: &[String],
    ) -> Vec<(String, Result<(), String>)> {
        let all = |msg: String| -> Vec<(String, Result<(), String>)> {
            fns.iter()
                .map(|(_, n)| (n.clone(), Err(msg.clone())))
                .collect()
        };
        let has_main = fns.iter().any(|(_, n)| n == "main");
        let ids: Vec<u32> = fns.iter().map(|(d, _)| *d).collect();
        let unit = if has_main {
            loft::c::emit_program(data, db, expected)
        } else {
            loft::c::emit_tests_of(data, db, &ids, expected)
        };
        let c = match unit {
            Ok(c) => c,
            Err(r) => return all(format!("{C_REFUSED}: {r}")),
        };
        // A file built file by file links its unit beside its library files' stored units.
        let c = match per_file.map(|pf| crate::per_file_build::splice(&c, data, pf, abs_file)) {
            None => c,
            Some(Ok(c)) => c,
            Some(Err(why)) => return all(why),
        };
        let dir = std::path::Path::new(abs_file)
            .parent()
            .unwrap_or(std::path::Path::new("."));
        let cache = dir.join(".loft").join("cache");
        let built = match crate::c_driver::build(
            &c,
            crate::c_driver::Tier::Check,
            &cache,
            false,
            crate::c_driver::Placement::Local,
        ) {
            Ok(b) => b,
            Err(e) => return all(e.to_string()),
        };
        // Windows has no RPATH: a C library that ships beside its package (a built `[c]
        // shim`, a `[c] libs` file) is found only beside the binary, so it is staged there
        // as a plain `--native-c` run stages it (`exec_native_binary`).  Without it the
        // test binary died before main with STATUS_DLL_NOT_FOUND.  No-op off Windows.
        if let Some(exe_dir) = built.binary.parent() {
            crate::native_utils::stage_native_dlls(exe_dir, data);
        }
        let run_one = |d: u32, only: Option<&str>| -> Result<(), String> {
            let mut cmd = Spawn::new(Program::os(&built.binary));
            if let Some(name) = only {
                cmd.push_arg(name);
            }
            // The file's `@ARGS` go to a function that takes them, as on the interpreter.
            if !data.def(d).attributes().is_empty() {
                for a in user_args {
                    cmd.push_arg(a);
                }
            }
            if std::env::var("LOFT_SOURCE_DIR").is_err() {
                cmd.push_env("LOFT_SOURCE_DIR", dir);
            }
            cmd = cmd.stdout(std::process::Stdio::inherit());
            // The child is always asked (#3204): its report is the warning a plain run prints,
            // and under `LOFT_LEAK_CHECK` it is the verdict below.
            cmd.push_env("LOFT_NATIVE_LEAK_CHECK", "1");
            // The test run's store-memory ceiling reaches the compiled child too: the runner
            // set it in this process only, and a runaway allocation in a native test is the
            // one this ceiling exists for (RUN_BOUNDS.md).
            if std::env::var_os("LOFT_MEMORY_LIMIT").is_none() {
                cmd.push_env("LOFT_MEMORY_LIMIT", loft::store_budget::limit().to_string());
            }
            let out = cmd
                .run(b"")
                .map_err(|e| format!("native run failed: {e}"))?;
            let stderr = String::from_utf8_lossy(&out.stderr);
            eprint!("{stderr}");
            if out.status.success() {
                // A residue is a warning with exit 0, already printed above; under the gate
                // it is the verdict.
                match stderr
                    .lines()
                    .find(|l| l.contains("stores not freed at program exit"))
                {
                    Some(line) if leak_check => Err(line.trim().to_string()),
                    _ => Ok(()),
                }
            } else {
                Err(native_failure(out.status, &stderr))
            }
        };
        if has_main {
            fns.iter()
                .map(|(d, n)| (n.clone(), run_one(*d, None)))
                .collect()
        } else {
            fns.iter()
                .map(|(d, n)| (n.clone(), run_one(*d, Some(n))))
                .collect()
        }
    }

    /// Which declared expectations no diagnostic of their OWN answers.
    ///
    /// This is the whole of TESTING.md's **"Every expectation must match"**, and one diagnostic
    /// answers ONE expectation — the rule the corpus harness (`tests/wrap.rs`
    /// `check_diagnostics`) has always kept.  Answering each expectation from every diagnostic
    /// of the file let two cells expecting one message both pass on a single report, so a
    /// guard whose cells share a rule's one message only ever checked that SOME cell fired;
    /// before that the per-function check settled for "does the file have some
    /// error?".  Claims are `(owner, substring)` with `owner` `None` for a
    /// file-level one; the longest substring is assigned first, so a short expectation cannot
    /// take the one diagnostic a more specific one needs (`u_eq` beside `u_eq_right`).
    ///
    /// A per-function claim first takes a matching diagnostic located inside its OWN function
    /// (`spans`, against the `at <file>:<line>:<col>` a diagnostic ends in), so the report
    /// names the cell that went quiet rather than whichever came first; only then does any
    /// matching diagnostic answer it.
    fn unanswered_claims<'a>(
        claims: &[(Option<&'a str>, &'a str)],
        diagnostics: &[String],
        spans: &std::collections::BTreeMap<String, (usize, usize)>,
        file_name: &str,
    ) -> Vec<(Option<&'a str>, &'a str)> {
        let lines: Vec<Option<usize>> = diagnostics
            .iter()
            .map(|d| diag_line_in_file(d, file_name))
            .collect();
        let mut order: Vec<usize> = (0..claims.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(claims[i].1.len()));
        let mut taken = vec![false; diagnostics.len()];
        let mut open: Vec<usize> = Vec::new();
        for &i in &order {
            let (owner, sub) = claims[i];
            let span = owner.and_then(|f| spans.get(f));
            let own = span.and_then(|&(lo, hi)| {
                (0..diagnostics.len()).find(|&d| {
                    !taken[d]
                        && diagnostics[d].contains(sub)
                        && lines[d].is_some_and(|l| l >= lo && l <= hi)
                })
            });
            match own {
                Some(d) => taken[d] = true,
                None => open.push(i),
            }
        }
        let mut missing: Vec<usize> = Vec::new();
        for i in open {
            let sub = claims[i].1;
            match (0..diagnostics.len()).find(|&d| !taken[d] && diagnostics[d].contains(sub)) {
                Some(d) => taken[d] = true,
                None => missing.push(i),
            }
        }
        missing.sort_unstable();
        missing.into_iter().map(|i| claims[i]).collect()
    }

    /// The last path component of `path`, which is how a diagnostic's location names the file
    /// whatever directory the run started in.
    fn file_name_of(path: &str) -> String {
        fa::file_name(path).unwrap_or_else(|| path.to_string())
    }

    /// Every `@EXPECT_…` claim of a file as `(owner, substring)`: the per-function ones under
    /// their function's name, then the file-level ones under `None`.
    fn claims_of<'a>(
        per_fn: &'a std::collections::BTreeMap<String, Vec<String>>,
        file: &'a [String],
    ) -> Vec<(Option<&'a str>, &'a str)> {
        per_fn
            .iter()
            .flat_map(|(f, subs)| subs.iter().map(move |s| (Some(f.as_str()), s.as_str())))
            .chain(file.iter().map(|s| (None, s.as_str())))
            .collect()
    }

    /// Check whether `msg` satisfies the expected-fail substrings for `fn_name`.
    /// Returns true when the panic message contains at least one required
    /// substring (file-level or per-function).
    fn matches_expect_fail(ann: &Annotations, fn_name: &str, msg: &str) -> bool {
        // Per-function annotations take priority.
        if let Some(subs) = ann.expect_fail_fn.get(fn_name) {
            return subs.iter().any(|s| msg.contains(s.as_str()));
        }
        // Fall back to file-level.
        if !ann.expect_fail_file.is_empty() {
            return ann
                .expect_fail_file
                .iter()
                .any(|s| msg.contains(s.as_str()));
        }
        false
    }

    // Suppress the default panic hook output ("thread 'main' panicked at ...").
    // All panics inside the runner are caught by catch_unwind; we extract the
    // message from the payload and report it ourselves in the test summary.
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));

    // Parse optional function filter: "file.loft::name" or "file.loft::{a,b}".
    let (path_part, fn_filter): (&str, Option<Vec<String>>) = if let Some(pos) = root_dir.find("::")
    {
        let raw = &root_dir[pos + 2..];
        let names: Vec<String> = if raw.starts_with('{') && raw.ends_with('}') {
            raw[1..raw.len() - 1]
                .split(',')
                .map(|s| s.trim().to_string())
                .collect()
        } else {
            vec![raw.to_string()]
        };
        (&root_dir[..pos], Some(names))
    } else {
        (root_dir, None)
    };

    let root = std::path::Path::new(path_part);
    let mut dirs: BTreeMap<String, Vec<std::path::PathBuf>> = BTreeMap::new();
    if fa::is_file(root) {
        // Single file mode: run tests in just this file.
        let dir_key = root
            .parent()
            .map_or(".".to_string(), |p| p.to_string_lossy().to_string());
        dirs.insert(dir_key, vec![root.to_path_buf()]);
    } else if fa::is_dir(root) {
        collect_loft_files(root, &mut dirs);
    } else {
        std::panic::set_hook(prev_hook);
        println!("loft: --tests path '{path_part}' does not exist");
        return loft::exit_code::USAGE;
    }

    if dirs.is_empty() {
        std::panic::set_hook(prev_hook);
        println!("loft: no .loft files found in '{path_part}'");
        return 1;
    }

    // Build the project lib path once, if --project was supplied on the CLI.
    let project_lib: Option<String> = project.map(|proj| {
        std::path::Path::new(proj)
            .join("lib")
            .to_str()
            .unwrap_or("")
            .to_string()
    });

    // loft#860 — `--native` compiles each test to Rust, so there is no dispatch loop
    // to sample and no loft call stack to sample it over.  Said once, up front, because
    // the alternative is a run that accepts the variable and ends without a report —
    // which reads as "the profiler found nothing", the one thing an instrument must
    // never say when it did not run.
    if native_mode
        && (std::env::var_os("LOFT_PROFILE").is_some()
            || std::env::var_os("LOFT_ALLOC_PATHS").is_some())
    {
        eprintln!(
            "loft: the loft-level profiler is interpreter-only — these tests run --native, \
             so nothing\n  will be sampled. Drop --native to profile them, or use \
             `make profile PROFILE_FLAGS=--engine`\n  to profile the generated binary with perf."
        );
    }

    let mut total_pass = 0u32;
    let mut total_fail = 0u32;
    // @C200 — the highest-ranked outcome a file reached: a refusal or denied warnings; a
    // failed run is the floor every other failure takes.
    let mut worst = loft::exit_code::OK;
    let mut total_files = 0u32;
    // Tests counted as PASSED on the reported backend that never actually ran on
    // it (`@EXPECT_FAIL` / `@IGNORE` under `--native`, or a file with no
    // native-runnable fn).  Reported so a green count cannot stand in for
    // coverage it does not have.
    let mut total_skipped = 0u32;
    // Files whose package declares a `[sandbox]` policy AND that designate sandboxed
    // code — the ones admission actually covered.  Reported so a green run cannot be
    // read as admission coverage it never had (#631).
    let mut sandbox_checked_files = 0u32;
    // A `[sandbox]` policy was found for at least one file, whether or not it
    // designated anything.  Kept apart from `sandbox_checked_files` so a policy
    // that matches NOTHING reports as its own state — that is the silent case, and
    // calling it "no policy" would hide exactly what needs saying.
    let mut sandbox_policy_seen = false;
    // Function coverage, accumulated across every test file by a STABLE identity
    // (file, line, name) rather than by `d_nr`: each test file gets its own parser, so
    // the same function has a different index in each one.  A function entered by ANY
    // test in the run counts as reached.  Reported, never gated — a library is written
    // before its consumers exist, so a coverage bar would punish exactly the case the
    // package system is meant to support.
    let mut coverage: BTreeMap<(String, u32, String), bool> = BTreeMap::new();
    let mut dir_summaries: Vec<(String, u32, u32)> = Vec::new(); // (dir, pass, fail)
    // loft#860 — the loft-level profile, merged across every test in the run.
    //
    // Each test gets a fresh `State` *and* a fresh `Data`, so samples are resolved
    // to `(function, file:line)` per test and merged on those — see `Totals`.  Held
    // in a `RefCell` because both arming and folding happen inside the per-test
    // `catch_unwind` closure.
    let profile = std::cell::RefCell::new(loft::interp::profiler::Totals::default());

    // loft#925 — the library parse, shared across the test files that ask for
    // exactly the same libraries.
    //
    // A suite builds one parser per test file, and the `use`d library was loaded
    // into each of them from source — twice over, since both parse passes re-run
    // the use region.  That cost is proportional to the library and paid once per
    // file, so a suite pays the PRODUCT of its size and its library's: dryopea's
    // 67 files spent ~31 s of a ~145 s run re-compiling one unchanged library.
    //
    // Keyed on (directory, lib search path, use region) — every input the library
    // parse reads — so a file only ever starts from a base holding the libraries
    // it actually named.  A base carrying MORE than that would resolve names the
    // file cannot see, which is a silently wrong compile, not a slow one.
    //
    // `Shared(None)` records a group whose base could not be built; those files parse
    // the ordinary way, so a refusal costs speed and nothing else.  `LOFT_NO_TEST_BASE=1`
    // refuses every group — the opt-out half of an A/B on one binary.
    let no_base = std::env::var("LOFT_NO_TEST_BASE").is_ok_and(|v| v == "1" || v == "true");

    for (dir_path, files) in &dirs {
        let mut dir_pass = 0u32;
        let mut dir_fail = 0u32;
        // Per DIRECTORY, and dropped with it.  A base holds a whole parsed program,
        // and it could never have been reused across directories anyway: the base
        // file has to sit beside the test files, because that is what decides the
        // source directory and the owning package a `use` resolves against.
        let mut bases: BTreeMap<(Vec<String>, String), BaseSlot> = BTreeMap::new();

        // A file the C backend refuses built file by file goes back to the front, marked to be
        // built whole, which answers for it as a run's refused per-file build is answered
        // (`run_whole`, NATIVE.md § Native→interpreter fallback).
        let mut queue: std::collections::VecDeque<_> = files.iter().map(|f| (f, false)).collect();
        'files: while let Some((file_path, whole)) = queue.pop_front() {
            // The hang guard bounds ONE file's compile and run (RUN_BOUNDS.md § Execution
            // timeout), so each file starts with the whole budget.
            loft::timeout::restart();
            let abs_file = crate::file_access::plain_canonical(file_path)
                .to_str()
                .unwrap_or("")
                .to_string();
            // `/` on every platform.  This name is what every `ok` / `FAIL` line below
            // prints, so it is read by someone who did not necessarily run it — in a CI log,
            // in a bug report, or in the reference pages, whose transcripts `tests/doc_commands.rs`
            // checks literally.  On Windows the host separator made the runner print
            // `greeter\tests\greet.loft` where the page shows `greeter/tests/greet.loft`, and the
            // documented output did not match the real one.
            let display_name = crate::file_access::portable(file_path);

            // Read the raw source to extract annotations before parsing.
            let source = match fa::read_to_string(file_path) {
                Ok(s) => s,
                Err(e) => {
                    println!("  FAIL  {display_name}  (cannot read: {e})");
                    dir_fail += 1;
                    total_files += 1;
                    continue;
                }
            };
            let ann = parse_annotations(&source);
            if ann.ignore_file {
                continue; // silently skip ignored files
            }
            let has_expect_error = !ann.expect_errors.is_empty();

            // Collect diagnostics across up to `MAX_PEEL + 1` rounds (loft#1242): when every
            // error in a round sits inside isolatable top-level functions, blank those functions
            // out and re-parse so pass-1 errors cannot mask pass-2 expectations and surviving
            // cells still compile and run.
            let mut file_result = FileResult {
                tests: Vec::new(),
                warnings: Vec::new(),
                advice: Vec::new(),
                errors: Vec::new(),
            };
            let mut all_blanked_fns: HashSet<String> = HashSet::new();
            let mut current_src: Option<String> = None;
            let mut sandbox_counted_for_file = false;
            let file_short_name = file_name_of(&abs_file);
            let mut final_round: Option<(Parser, u32, bool)> = None;
            // The directories this file's libraries are found in: the run's, the project's and
            // the ones its annotations add.
            let mut file_lib_dirs = lib_dirs.to_vec();
            if let Some(ref pl) = project_lib {
                file_lib_dirs.insert(0, pl.clone());
            }
            for extra in &ann.extra_lib_dirs {
                file_lib_dirs.push(extra.clone());
            }
            if let Some(ref proj) = ann.project {
                file_lib_dirs.insert(
                    0,
                    std::path::Path::new(proj)
                        .join("lib")
                        .to_str()
                        .unwrap_or("")
                        .to_string(),
                );
            }
            // @PLN249 — on the C backend a test file is built file by file as a program is
            // (`LOFT_PER_FILE`): its library files' headers and units are brought up to date
            // first, then the file is parsed with them placed and its unit linked beside theirs.
            // @PLN86 / #631 — the package's `[sandbox]` policy.  A file it governs is built whole:
            // admission judges bodies, and a placed library has none (`@FR-Cap-Deny`).
            let sandbox_policy = sandbox_policy_for(&abs_file);
            let per_file = if per_file_build && !whole && sandbox_policy.is_none() {
                match crate::per_file_build::prepare(
                    &abs_file,
                    &file_lib_dirs,
                    &stdlib_dir_of(default_dir),
                ) {
                    Ok(prepared) => Some(prepared),
                    // A library file the C backend refuses: the test file is built whole,
                    // which answers for it as a whole build does.
                    Err(crate::per_file_build::Stop::Refused(_)) => None,
                    Err(
                        crate::per_file_build::Stop::Diagnosed(why, _)
                        | crate::per_file_build::Stop::Failed(why),
                    ) => {
                        println!("  FAIL  {display_name}  ({why})");
                        dir_fail += 1;
                        total_files += 1;
                        continue;
                    }
                }
            } else {
                None
            };
            match &per_file {
                // A test file has no `main` to name the program's files from: they are named
                // from the roots its library processes are handed, so a function's C name is
                // the same in its own unit and in this file's.
                Some(prepared) => {
                    loft::per_file::set(
                        prepared.hdr.to_string_lossy().to_string(),
                        crate::per_file_build::link_seed(prepared),
                    );
                    loft::source_name::set_program_roots(prepared.roots());
                }
                None => loft::per_file::clear(),
            }

            for depth in 0..=MAX_PEEL {
                let mut p = Parser::new();
                // Set before the parse: a rewrite the parser runs (`@FR-R-GenInline`'s vector
                // clause) keeps the calls coverage counts as well.
                p.data.observes_entries = !native_mode;
                p.lib_dirs.clone_from(&file_lib_dirs);
                // `@C173` — a `--lib` given to `loft test` outranks a pin, as in a run.
                p.flag_lib_dirs = flag_lib_dirs.to_vec();
                if let Some(prepared) = &per_file {
                    p.headers_dir = Some(prepared.hdr.to_string_lossy().to_string());
                    p.data.per_file = true;
                }
                let sandboxed = if let Some(policy) = &sandbox_policy {
                    sandbox_policy_seen = true;
                    p.set_sandbox_config(policy.clone());
                    true
                } else {
                    false
                };
                // loft#925 — start from the group's shared parse of stdlib + libraries
                // when there is one.  Skipped under a `[sandbox]` policy.
                let mut base_diagnostics: Vec<String> = Vec::new();
                let mut seeded: Option<u32> = None;
                let active_text = current_src.as_deref().unwrap_or(&source);
                if !no_base
                    && !sandboxed
                    && per_file.is_none()
                    && let Some(region) = leading_use_region(active_text)
                {
                    let key = (p.lib_dirs.clone(), region);
                    match bases.entry(key) {
                        std::collections::btree_map::Entry::Vacant(slot) => {
                            slot.insert(BaseSlot::Once);
                        }
                        std::collections::btree_map::Entry::Occupied(mut slot) => {
                            if matches!(slot.get(), BaseSlot::Once) {
                                let base_file = fa::parent(std::path::Path::new(&abs_file))
                                    .unwrap_or_default()
                                    .join("__loft_test_base.loft")
                                    .to_string_lossy()
                                    .into_owned();
                                let (libs, region) = slot.key();
                                let built = build_test_base(
                                    default_dir,
                                    libs,
                                    flag_lib_dirs,
                                    &base_file,
                                    region,
                                );
                                slot.insert(BaseSlot::Shared(built));
                            }
                            if let BaseSlot::Shared(Some(base)) = slot.get() {
                                p.seed_from(&base.parser);
                                if depth == 0 {
                                    base_diagnostics.clone_from(&base.diagnostics);
                                }
                                seeded = Some(base.stdlib_defs);
                            }
                        }
                    }
                }
                let start_def = if let Some(stdlib_defs) = seeded {
                    stdlib_defs
                } else {
                    let stdlib_dir = stdlib_dir_of(default_dir);
                    if !loft::startup_cache::warm_load_stdlib(&mut p, &stdlib_dir) {
                        if p.parse_stdlib(&stdlib_dir).is_err() {
                            println!("  FAIL  {display_name}  (cannot load default library)");
                            dir_fail += 1;
                            total_files += 1;
                            break;
                        }
                        if fa::is_dir(std::path::Path::new(&stdlib_dir)) {
                            loft::startup_cache::save_stdlib_cache(&p, &stdlib_dir);
                        }
                    }
                    p.data.definitions()
                };
                let phase_clock = std::env::var_os("LOFT_TIMING")
                    .is_some()
                    .then(std::time::Instant::now);
                let parse_ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if let Some(ref text) = current_src {
                        p.parse_as(&abs_file, text, false);
                    } else {
                        p.parse(&abs_file, false);
                    }
                }));
                let parse_ms = phase_clock.map(|t| t.elapsed().as_secs_f64() * 1000.0);
                if let Err(payload) = parse_ok {
                    let msg = panic_message(&*payload);
                    if has_expect_error
                        && ann.expect_errors.iter().any(|s| msg.contains(s.as_str()))
                    {
                        println!("  ok    {display_name}  (expected parse error)");
                        total_files += 1;
                        dir_pass += 1;
                    } else {
                        println!("  FAIL  {display_name}  (parse panic: {msg})");
                        dir_fail += 1;
                        total_files += 1;
                    }
                    break;
                }

                // @C106 — the `#c` arity gate runs between the parse and the scope pass, as on
                // the program path (`main`): an over-ceiling binding is refused where it is
                // declared whichever command loads the file.
                loft::use_analysis::c_binding_call_unsupported(
                    &p.data,
                    &mut p.diagnostics,
                    &abs_file,
                );
                // Scope analysis — wrap in catch_unwind so a panic here doesn't
                // kill the entire runner (loft#985, loft#883).
                let has_errors = p.diagnostics.level() >= loft::diagnostics::Level::Error;
                p.data.observes_entries = !native_mode;
                let scopes_ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if !has_errors {
                        // @PLN249 B10 — the facts a header carries that its readers take before
                        // the scope pass, as the program path (`main`) takes them.
                        if loft::per_file::write_dir().is_some() {
                            loft::scopes::snapshot_parse_facts(
                                &mut p.data,
                                &p.database,
                                crate::fact_hooks(),
                            );
                        }
                        scopes::check(&mut p.data, &mut p.database);
                    }
                }));
                if let Err(payload) = scopes_ok {
                    let msg = panic_message(&*payload);
                    println!("  FAIL  {display_name}  (scope check panic: {msg})");
                    dir_fail += 1;
                    total_files += 1;
                    break;
                }
                let scopes_ms = phase_clock.map(|t| t.elapsed().as_secs_f64() * 1000.0);
                if has_errors {
                    loft::copy_manifest::clear_materialised_views(&p.data);
                } else {
                    loft::copy_manifest::drain_written_back_views(&p.data, &mut p.diagnostics);
                    loft::use_analysis::post_scope_lints(&p.data, &mut p.diagnostics, &abs_file);
                }
                if let (Some(t), Some(parse_ms), Some(scopes_ms)) =
                    (phase_clock, parse_ms, scopes_ms)
                {
                    eprintln!(
                        "LOFT_TIMING test_file={display_name} seeded={} parse={parse_ms:.2}ms scopes={:.2}ms lints={:.2}ms defs={}",
                        seeded.is_some(),
                        scopes_ms - parse_ms,
                        t.elapsed().as_secs_f64() * 1000.0 - scopes_ms,
                        p.data.definitions()
                    );
                }

                let mut round_errors: Vec<String> = Vec::new();
                for line in base_diagnostics.into_iter().chain(p.diagnostics.lines()) {
                    match loft::diagnostics::compact_level(&line) {
                        Some(loft::diagnostics::Level::Warning) => {
                            file_result.warnings.push(line);
                        }
                        Some(loft::diagnostics::Level::Advice) => {
                            file_result.advice.push(line);
                        }
                        _ => round_errors.push(line),
                    }
                }
                if p.has_sandboxed_defs() {
                    if !sandbox_counted_for_file {
                        sandbox_checked_files += 1;
                        sandbox_counted_for_file = true;
                    }
                    for e in p.sandbox_admission_errors() {
                        round_errors.push(format!("Sandbox admission: {e}"));
                    }
                }
                file_result.errors.extend(round_errors.iter().cloned());

                if round_errors.is_empty() {
                    // @PLN249 B2 — each used file's header written, as the program path
                    // (`main`) writes them: a test file's first per-file build is the whole
                    // build, and the next one places the files from what it wrote.
                    #[cfg(feature = "mmap")]
                    if loft::per_file::write_dir().is_some() {
                        p.note_read_files();
                        for line in
                            loft::headers::check_all(&p.data, &p.database, crate::fact_hooks())
                        {
                            eprintln!("{line}");
                        }
                    }
                    // A unit built for another layout of a type is removed, and this file is
                    // built whole; its next run builds that unit again (loft#3041).
                    if let Some(prepared) = &per_file
                        && crate::per_file_build::layouts_moved(prepared, &p.data, &p.database)
                            != crate::per_file_build::Layouts::Agree
                    {
                        queue.push_front((file_path, true));
                        continue 'files;
                    }
                    final_round = Some((p, start_def, true));
                    break;
                }
                if depth < MAX_PEEL
                    && let Some((next_src, blanked)) =
                        peel_failing_fns(active_text, &round_errors, &file_short_name, &ann)
                {
                    all_blanked_fns.extend(blanked);
                    current_src = Some(next_src);
                    continue;
                }
                final_round = Some((p, start_def, false));
                break;
            }

            let Some((p, start_def, final_round_clean)) = final_round else {
                continue;
            };
            {
                let mut seen = HashSet::new();
                file_result.errors.retain(|l| seen.insert(l.clone()));
            }

            // The two parser passes emit each diagnostic twice, so every warning and advice
            // reached the reader doubled.  A line carries its own position, so two identical
            // lines are the same finding said twice — never two findings (loft#948).
            {
                let mut seen = HashSet::new();
                file_result.warnings.retain(|l| seen.insert(l.clone()));
                let mut seen = HashSet::new();
                file_result.advice.retain(|l| seen.insert(l.clone()));
            }
            let has_fn_errors = !ann.expect_errors_fn.is_empty();
            let has_fn_warnings = !ann.expect_warnings_fn.is_empty();

            // Per-function @EXPECT_ERROR: consume errors matching each function's
            // expected substrings.  Track which functions had their errors satisfied.
            let mut fn_error_pass: Vec<String> = Vec::new();
            let mut fn_error_fail: Vec<String> = Vec::new();
            // Substrings a function declared that nothing matched, as `fn: substring`.
            let mut fn_error_unmatched: Vec<String> = Vec::new();
            // One diagnostic answers one claim, file-level and per-function alike
            // (`unanswered_claims`).  `unexpected_errors` below walks the other direction — it
            // rejects an error no annotation claims.  It cannot see an annotation that claims
            // no error, which is why that filter is not the validation this needs.
            let unanswered_errors = unanswered_claims(
                &claims_of(&ann.expect_errors_fn, &ann.expect_errors),
                &file_result.errors,
                &ann.fn_spans,
                &file_name_of(&abs_file),
            );
            if has_fn_errors {
                for fn_name in ann.expect_errors_fn.keys() {
                    if file_result.errors.is_empty() {
                        fn_error_fail.push(fn_name.clone());
                        continue;
                    }
                    let mut answered = true;
                    for (_, sub) in unanswered_errors
                        .iter()
                        .filter(|(owner, _)| *owner == Some(fn_name.as_str()))
                    {
                        answered = false;
                        fn_error_unmatched.push(format!("{fn_name}: {sub}"));
                    }
                    if answered {
                        fn_error_pass.push(fn_name.clone());
                    }
                }
            }

            // Per-function @EXPECT_WARNING: same logic.
            let mut fn_warning_pass: Vec<String> = Vec::new();
            let mut fn_warning_fail: Vec<String> = Vec::new();
            let warning_lines: Vec<String> = file_result
                .warnings
                .iter()
                .chain(file_result.advice.iter())
                .cloned()
                .collect();
            let unanswered_warnings = unanswered_claims(
                &claims_of(&ann.expect_warnings_fn, &ann.expect_warnings),
                &warning_lines,
                &ann.fn_spans,
                &file_name_of(&abs_file),
            );
            if has_fn_warnings {
                for fn_name in ann.expect_warnings_fn.keys() {
                    if unanswered_warnings
                        .iter()
                        .any(|(owner, _)| *owner == Some(fn_name.as_str()))
                    {
                        fn_warning_fail.push(fn_name.clone());
                    } else {
                        fn_warning_pass.push(fn_name.clone());
                    }
                }
            }

            // Determine which errors are "unexpected" — not matched by any per-function
            // or file-level annotation.
            let unexpected_errors: Vec<&String> = if has_fn_errors || has_expect_error {
                file_result
                    .errors
                    .iter()
                    .filter(|e| {
                        // Consumed by a per-function annotation?
                        let fn_consumed = ann
                            .expect_errors_fn
                            .values()
                            .any(|subs| subs.iter().any(|s| e.contains(s.as_str())));
                        // Consumed by file-level annotation?
                        let file_consumed =
                            ann.expect_errors.iter().any(|s| e.contains(s.as_str()));
                        !fn_consumed && !file_consumed
                    })
                    .collect()
            } else {
                file_result.errors.iter().collect()
            };

            if !unexpected_errors.is_empty() {
                for e in &unexpected_errors {
                    println!("  {e}");
                }
                if !no_warnings {
                    // ADVICE prints here too, chained exactly as the success path below
                    // chains it.  Dropping it on the failure path silenced it in the one
                    // case where it is worth most: a diagnostic that explains a build break
                    // is only useful in the run that breaks (loft#948).
                    //
                    // `module-name-shadowed` is the case that was filed.  Two packages
                    // sharing a module file name resolve to one file, so the loser's
                    // functions are simply absent — reported as `Unknown function part_list`
                    // at a line inside a DEPENDENCY the consumer never edited.  The advice
                    // naming both files was produced all along and thrown away here, so the
                    // output that reached the author named neither the collision nor the fix
                    // (rename your own new file).  It printed only when the shadow happened
                    // to resolve and the build survived — the case a reader can already work
                    // out (loft#912's original diagnosis-by-elimination).
                    for w in file_result.warnings.iter().chain(file_result.advice.iter()) {
                        println!("  {w}");
                    }
                }
                println!("  FAIL  {display_name}  (parse errors)");
                worst = loft::exit_code::worst(worst, loft::exit_code::REFUSED);
                dir_fail += 1;
                total_files += 1;
                continue;
            }
            // File-level @EXPECT_ERROR: if set but no errors matched, fail.
            if has_expect_error && file_result.errors.is_empty() {
                println!("  FAIL  {display_name}  (expected parse error but file parsed cleanly)");
                dir_fail += 1;
                total_files += 1;
                continue;
            }
            // …and EVERY substring must match one, the same bar `@EXPECT_WARNING` below
            // already holds itself to.  While one matching error satisfied all of them, a
            // file with three annotations and one live diagnostic passed, so an
            // expectation could be reworded out of existence and nothing would say so.
            let mut never_emitted: Vec<String> = unanswered_errors
                .iter()
                .filter(|(owner, _)| owner.is_none())
                .map(|(_, sub)| (*sub).to_string())
                .collect();
            never_emitted.extend(fn_error_unmatched);
            if !never_emitted.is_empty() {
                for e in &file_result.errors {
                    println!("  {e}");
                }
                println!(
                    "  FAIL  {display_name}  (expected error never emitted: {})",
                    never_emitted.join("; ")
                );
                dir_fail += 1;
                total_files += 1;
                continue;
            }
            // Per-function @EXPECT_ERROR that expected errors but none appeared.
            if !fn_error_fail.is_empty() && file_result.errors.is_empty() {
                println!(
                    "  FAIL  {display_name}  (expected errors for: {})",
                    fn_error_fail.join(", ")
                );
                dir_fail += 1;
                total_files += 1;
                continue;
            }

            // Check @EXPECT_WARNING (file-level): all substrings must match.
            let has_expect_warning = !ann.expect_warnings.is_empty();
            if has_expect_warning {
                let missing: Vec<&str> = unanswered_warnings
                    .iter()
                    .filter(|(owner, _)| owner.is_none())
                    .map(|(_, sub)| *sub)
                    .collect();
                if !missing.is_empty() {
                    for w in &file_result.warnings {
                        println!("  {w}");
                    }
                    println!(
                        "  FAIL  {display_name}  (expected warning not found: {})",
                        missing.join(", ")
                    );
                    dir_fail += 1;
                    total_files += 1;
                    continue;
                }
            }
            // Per-function @EXPECT_WARNING failures.
            if !fn_warning_fail.is_empty() {
                println!(
                    "  FAIL  {display_name}  (expected warnings not found for: {})",
                    fn_warning_fail.join(", ")
                );
                dir_fail += 1;
                total_files += 1;
                continue;
            }
            // A warning an `@EXPECT_WARNING` claims — file-level or per-function — is
            // intentional and stays quiet; every OTHER warning in the file is printed and
            // gated exactly as in a file that declares no expectation, the rule
            // `unexpected_errors` above already holds errors to.  Exempting the whole file
            // instead let an unrelated warning through a library's `--deny-warnings` CI
            // unseen: `regex`'s test pinned two `shadowed-by-method` warnings, and the
            // `both-receiver-deprecated` warning on its own source printed nothing and failed
            // nothing.
            let claimed = |w: &String| {
                ann.expect_warnings.iter().any(|s| w.contains(s.as_str()))
                    || ann
                        .expect_warnings_fn
                        .values()
                        .any(|subs| subs.iter().any(|s| w.contains(s.as_str())))
            };
            let unexpected_warnings: Vec<&String> = file_result
                .warnings
                .iter()
                .filter(|w| !claimed(w))
                .collect();
            if !no_warnings {
                // Advice prints alongside warnings — it is reported, just never gated.
                for w in unexpected_warnings
                    .iter()
                    .copied()
                    .chain(file_result.advice.iter().filter(|a| !claimed(a)))
                {
                    println!("  {w}");
                }
            }
            // --deny-warnings (lib-CI gate): any warning no expectation claims fails the file.
            if deny_warnings && !unexpected_warnings.is_empty() {
                println!(
                    "  FAIL  {display_name}  (--deny-warnings: {} unexpected warning(s))",
                    unexpected_warnings.len()
                );
                worst = loft::exit_code::worst(worst, loft::exit_code::WARNINGS_DENIED);
                dir_fail += 1;
                total_files += 1;
                continue;
            }

            // If the file has errors that were all expected (file-level or
            // per-function), skip execution only when the final peel round still
            // carried errors (`!final_round_clean`).  When peeling isolated the
            // refusing functions and the surviving program compiled cleanly,
            // record the satisfied refusal cells and continue on to run the
            // surviving test functions (loft#1242).
            if !file_result.errors.is_empty() && !final_round_clean {
                // All errors consumed → success.
                total_files += 1;
                for name in &fn_error_pass {
                    file_result.tests.push((name.clone(), true, None));
                    dir_pass += 1;
                }
                for name in &fn_warning_pass {
                    if !fn_error_pass.contains(name) {
                        file_result.tests.push((name.clone(), true, None));
                        dir_pass += 1;
                    }
                }
                let fn_names: Vec<&str> = file_result
                    .tests
                    .iter()
                    .map(|(n, _, _)| n.as_str())
                    .collect();
                let fn_list = fn_names.join(", ");
                let count = file_result.tests.len();
                println!(
                    "  ok    {display_name}  ({count} expected error{}: {fn_list})",
                    if count == 1 { "" } else { "s" }
                );
                continue;
            }
            if !file_result.errors.is_empty() {
                for name in &fn_error_pass {
                    if fn_filter
                        .as_ref()
                        .is_none_or(|f| f.iter().any(|x| x == name))
                    {
                        file_result.tests.push((name.clone(), true, None));
                        dir_pass += 1;
                    }
                }
                for name in &fn_warning_pass {
                    if !fn_error_pass.contains(name)
                        && all_blanked_fns.contains(name)
                        && fn_filter
                            .as_ref()
                            .is_none_or(|f| f.iter().any(|x| x == name))
                    {
                        file_result.tests.push((name.clone(), true, None));
                        dir_pass += 1;
                    }
                }
            }
            // File-level @EXPECT_ERROR set but no errors at all → fail.
            if has_expect_error && file_result.errors.is_empty() {
                println!("  FAIL  {display_name}  (expected parse error but file parsed cleanly)");
                dir_fail += 1;
                total_files += 1;
                continue;
            }
            // Per-function @EXPECT_ERROR but no errors at all → fail.
            if file_result.errors.is_empty()
                && has_fn_errors
                && fn_error_fail.is_empty()
                && fn_error_pass.is_empty()
            {
                println!("  FAIL  {display_name}  (expected errors but file parsed cleanly)");
                dir_fail += 1;
                total_files += 1;
                continue;
            }

            // Coverage for THIS file's parse, indexed by `d_nr`; folded into the
            // run-wide map under stable identities once the file's tests have run.
            let mut file_entered: Vec<bool> = vec![false; p.data.definitions() as usize];

            // Find callable entry points: zero-parameter user functions, plus
            // single-vector-parameter functions when @ARGS provides argv.
            let has_user_args = !ann.user_args.is_empty();
            let mut test_fns: Vec<(u32, String)> = Vec::new();
            for d_nr in start_def..p.data.definitions() {
                let def = p.data.def(d_nr);
                if !matches!(def.def_type, DefType::Function) {
                    continue;
                }
                // Only user functions (n_<name>); skip what the compiler wrote.
                if !def.name.starts_with("n_") || def.is_compiler_written_fn() {
                    continue;
                }
                // Skip standard library / operators.
                if crate::file_access::is_stdlib_source(def.position.file.as_str()) {
                    continue;
                }
                // skip library functions loaded via `use`. Only run
                // functions defined in the test file itself.
                if *def.position.file != *abs_file {
                    continue;
                }
                // Zero parameters — always a test entry point.
                // Single vector<…> parameter — entry point when @ARGS provides argv.
                let attrs = &def.attributes;
                // Skip generator functions (return iterator<T>) — they're not tests.
                if matches!(def.returned, crate::data::Type::Iterator(..)) {
                    continue;
                }
                let callable = attrs.is_empty()
                    || (has_user_args
                        && attrs.len() == 1
                        && matches!(attrs[0].typedef, crate::data::Type::Vector(_, _)));
                if !callable {
                    continue;
                }
                let user_name = def.name.strip_prefix("n_").unwrap_or(&def.name);
                test_fns.push((d_nr, user_name.to_string()));
            }

            // @FR-F-Test (C23-R10) — when a file marks a function `#test`, the marked ones
            // are the whole test set, leaving zero-parameter helpers (`setup`, `main`)
            // unexecuted (`Data::narrow_to_tests`).  A file that marks none keeps zero-parameter
            // discovery so `--tests` can still exercise a plain demonstration or script
            // file.
            //
            // Deliberately NOT the wrap harness's rule ("if `main` exists, only `main`
            // runs") — see TESTING.md § `tests/wrap.rs` — shared runner for docs and scripts tests.  That one answers a different
            // question: the harness drives whole SCRIPTS, where `main` is the program.
            //
            // A filter (`file.loft::name`, `file.loft::{a,b}`) names exactly what runs, so it
            // replaces that narrowing rather than applying after it: `file.loft::main` runs
            // `main` even beside tests, and a harness can ask for the set it chose.
            if let Some(ref filter) = fn_filter {
                test_fns.retain(|(_, name)| filter.iter().any(|f| name == f));
            } else {
                // @FR-F-Test (C23-R10): the tests are the functions marked `#test`.
                let mut nrs: Vec<u32> = test_fns.iter().map(|(d, _)| *d).collect();
                p.data.narrow_to_tests(&mut nrs);
                test_fns.retain(|(d, _)| nrs.contains(d));
            }

            if test_fns.is_empty() {
                if !file_result.errors.is_empty() {
                    total_files += 1;
                    let fn_names: Vec<&str> = file_result
                        .tests
                        .iter()
                        .map(|(n, _, _)| n.as_str())
                        .collect();
                    let fn_list = fn_names.join(", ");
                    let count = file_result.tests.len();
                    println!(
                        "  ok    {display_name}  ({count} expected error{}: {fn_list})",
                        if count == 1 { "" } else { "s" }
                    );
                }
                // No callable functions found; skip this file silently.
                continue;
            }

            // Save the checked Data and raw Stores so each test function gets a
            // fresh State.  Stores::clone() preserves the type schema but resets
            // runtime allocations — State::new + compile::byte_code reinitialise
            // everything, giving each function a clean heap.
            let mut pending_native = p.pending_native_libs;
            // Merge extra native libs from loft.toml (the package's own native crate).
            for lib in extra_native_libs {
                if !pending_native.contains(lib) {
                    pending_native.push(lib.clone());
                }
            }
            let clean_data = p.data;
            // #255: `Parser::parse` populates `source_dir` on `p.database` with the
            // test file's directory.
            let clean_db = p.database;

            total_files += 1;

            if native_mode {
                // ── Native mode: generate Rust, compile, run ──────────────
                // Native codegen requires byte_code compilation first.
                let mut native_data = clean_data.clone();
                // A file built file by file has library files placed from their headers, whose
                // bodies no rewrite here can see: the program is open, as a `--native` run's is.
                if per_file.is_some() {
                    native_data.open_world = true;
                }
                let mut native_state = State::new(clean_db.clone());
                compile::byte_code(&mut native_state, &mut native_data);
                // loft#907 — a `#native` symbol its library implements under
                // another Rust name has to be LINKED under that name, and only
                // the loaded cdylib's own registration says which.  The
                // interpreted branch below loads them for dispatch; the native
                // branch needs them for the same reason one step earlier, or a
                // remapped symbol compiles into a call to the wrong function.
                loft::interp::extensions::load_all(&mut native_state, pending_native.clone());
                loft::interp::extensions::resolve_native_impl_symbols(&mut native_data);
                let mut native_db = native_state.database;
                // A test file built file by file links beside its library files' units, which
                // name types only their files' bodies made (`c::adopt_seed_types`).
                if per_file.is_some() {
                    loft::c::adopt_seed_types(&native_data, &mut native_db);
                }
                // Filter to functions that can run natively: skip @IGNORE and @EXPECT_ERROR.
                // An @EXPECT_FAIL test runs on the C backend, whose test main passes it only
                // when it fails with one of its expected messages (`c::emit_tests_of`).
                let mut native_fns: Vec<(u32, String)> = Vec::new();
                for (d_nr, fn_name) in &test_fns {
                    if ann.ignore_fn.contains(fn_name.as_str()) {
                        file_result.tests.push((
                            fn_name.clone(),
                            true,
                            Some("ignored".to_string()),
                        ));
                        continue;
                    }
                    if ann.expect_errors_fn.contains_key(fn_name.as_str()) {
                        continue;
                    }
                    let should_fail = ann.expect_fail_fn.contains_key(fn_name.as_str())
                        || !ann.expect_fail_file.is_empty();
                    if should_fail && !native_c {
                        file_result.tests.push((
                            fn_name.clone(),
                            true,
                            Some("skip-native".to_string()),
                        ));
                        continue;
                    }
                    native_fns.push((*d_nr, fn_name.clone()));
                }
                if native_fns.is_empty() {
                    // Nothing to run natively — record as pass with note.
                    if file_result.tests.is_empty() {
                        file_result.tests.push((
                            "(no native tests)".to_string(),
                            true,
                            Some("skip-native".to_string()),
                        ));
                    }
                } else if native_c {
                    let expected = |name: &str| ann.expected_failure(name);
                    let outcomes = c_file_tests(
                        &native_data,
                        &native_db,
                        &native_fns,
                        &abs_file,
                        leak_check,
                        &expected,
                        per_file.as_ref(),
                        &ann.user_args,
                    );
                    if per_file.is_some()
                        && !outcomes.is_empty()
                        && outcomes
                            .iter()
                            .all(|(_, o)| o.as_ref().is_err_and(|m| m.starts_with(C_REFUSED)))
                    {
                        total_files -= 1;
                        queue.push_front((file_path, true));
                        continue;
                    }
                    for (fn_name, outcome) in outcomes {
                        // A test expected to fail also passes when the C backend refuses to
                        // build it with one of its expected messages: the refusal is its failure.
                        let passed = match &outcome {
                            Ok(()) => true,
                            Err(msg) => {
                                !expected(&fn_name).is_empty()
                                    && matches_expect_fail(&ann, &fn_name, msg)
                            }
                        };
                        file_result.tests.push((fn_name, passed, outcome.err()));
                        if passed {
                            dir_pass += 1;
                        } else {
                            dir_fail += 1;
                        }
                    }
                }
            } else {
                // ── Interpreter mode ──────────────────────────────────────────
                // The program is compiled, and its `#c` and native libraries opened, in
                // the directory loft was started in — the paths the parse recorded are
                // relative to it — and only its RUN is anchored at source_dir, the order
                // a plain run keeps (`main.rs`, before user execution).  Compiling inside
                // source_dir looked a `--lib` library's shim up under the test file's own
                // directory (loft#2234).
                let invocation_dir = std::env::current_dir().ok();
                // loft#1865 — compile the file ONCE and fork a fresh runtime per test
                // (`State::fork_program`).  Cloning the checked `Data` and recompiling every
                // function per test made a file's test time quadratic in its size (≈12 ms a
                // test on a 3 600-line file whose cells ran in 0.13 s through `main`).  The
                // per-test path stays for a `LOFT_LOG` dump, which needs the table mutable,
                // for `LOFT_TEST_RECOMPILE=1` (the A/B against this), and when compiling
                // panics — each test then reports it, as before.
                let loft_log_active = std::env::var("LOFT_LOG").is_ok();
                let compiled: Option<(State, std::sync::Arc<crate::data::Data>)> =
                    if loft_log_active || std::env::var_os("LOFT_TEST_RECOMPILE").is_some() {
                        None
                    } else {
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let mut data = clean_data.clone();
                            let mut state = State::new(clean_db.clone());
                            data.observes_entries = true;
                            compile::byte_code(&mut state, &mut data);
                            loft::interp::extensions::load_all(&mut state, pending_native.clone());
                            loft::interp::extensions::wire_native_fns(&mut state, &data);
                            (state, std::sync::Arc::new(data))
                        }))
                        .ok()
                    };
                // Anchor native file I/O at the program's source_dir for the
                // duration of this file's tests; the guard restores the cwd
                // afterwards so the next file's parse/compile is unaffected.
                let _cwd = enter_source_dir(&clean_db.source_dir, clean_db.program_relative);
                for (d_nr, fn_name) in &test_fns {
                    // The leak question is asked only of a function that returns NOTHING:
                    // a value-returning one hands its result to its caller, and this runner
                    // is no caller — it discards the value, so a residue there is the
                    // runner's, not the program's.  The corpus entry-point rule
                    // (`Definition::is_corpus_entry_point`) runs void functions only for the
                    // same reason; `--tests` keeps arity (loft#1010), so it is narrowed here.
                    // Peeled, as every shape test is (@FR-N-Shape): a `void` cannot be
                    // optional, and the test still says so through the one spelling.
                    let returns_void = matches!(
                        clean_data.def(*d_nr).returned.base(),
                        crate::data::Type::Void
                    );
                    // Per-function @IGNORE: skip without running.
                    if ann.ignore_fn.contains(fn_name.as_str()) {
                        file_result.tests.push((
                            fn_name.clone(),
                            true,
                            Some("ignored".to_string()),
                        ));
                        continue;
                    }
                    // Per-function @EXPECT_ERROR: already counted, don't execute.
                    if ann.expect_errors_fn.contains_key(fn_name.as_str()) {
                        continue;
                    }
                    let fn_name_owned = fn_name.clone();
                    let user_args = ann.user_args.clone();
                    let production = ann.production;
                    let log_conf = ann.log_conf.clone();

                    // A fresh runtime for every function, so tests within a file cannot
                    // leak heap/store state into each other.
                    // `LOFT_STRICT_STORES` counts its violations for the whole process; a test
                    // that added one FAILS, as the direct run's exit does (`main.rs`).
                    let strict_before = loft::keys::strict_store_violations();
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let (mut state, mut data_copy) = if let Some((program, data)) = &compiled {
                            // SAFETY: `compiled` outlives this test's `state`, which is
                            // dropped inside this closure.
                            (
                                unsafe { program.fork_program() },
                                std::sync::Arc::clone(data),
                            )
                        } else {
                            // Compiled where loft was started, as the shared program is.
                            let _compile_dir = enter_dir(invocation_dir.as_deref());
                            let mut data_copy = clean_data.clone();
                            let mut state = State::new(clean_db.clone());
                            // Coverage is armed below and counts a function entered by a
                            // CALL, so the calls stay calls (`@FR-R-InlineLeaf`).
                            data_copy.observes_entries = true;
                            compile::byte_code(&mut state, &mut data_copy);
                            // Load native extensions for packages with #native functions.
                            loft::interp::extensions::load_all(&mut state, pending_native.clone());
                            // PKG.5: wire auto-marshalled native functions.
                            loft::interp::extensions::wire_native_fns(&mut state, &data_copy);
                            (state, std::sync::Arc::new(data_copy))
                        };

                        // Set up logger if @ARGS requested --production or --log-conf.
                        if production || log_conf.is_some() {
                            let lg = if let Some(ref conf) = log_conf {
                                let cp = std::path::PathBuf::from(conf);
                                crate::logger::Logger::from_config_file(&cp, &abs_file)
                            } else {
                                crate::logger::Logger::production()
                            };
                            let mut lg = lg;
                            if production {
                                lg = lg.forced_production();
                            }
                            state.database.logger = Some(std::sync::Arc::new(lg));
                        }

                        // Arm coverage for this run.  Sized to the definition table so
                        // the hook is a bounds-checked index, never a resize.
                        state.entered_fns = Some(vec![false; data_copy.definitions() as usize]);
                        // loft#860 — and the profiler, if the environment asked for it.
                        // A no-op otherwise: `Profiler::from_env` returns `None`, so an
                        // ordinary test run pays a single `var_os` per test.
                        state.arm_profiler();
                        if loft_log_active {
                            // When LOFT_LOG is set, emit IR+bytecode+trace to stderr
                            // (same format as cargo-test dump files, but to stderr so
                            // it is visible immediately for ad-hoc --tests invocations).
                            let config = LogConfig::from_env();
                            let mut log = std::io::stderr();
                            writeln!(log, "=== {fn_name_owned} ===").ok();
                            compile::show_code(
                                &mut log,
                                &mut state,
                                std::sync::Arc::get_mut(&mut data_copy)
                                    .expect("the table is not shared before the run"),
                                &config,
                            )
                            .ok();
                            if let Err(e) =
                                state.execute_log(&mut log, &fn_name_owned, &config, &data_copy)
                            {
                                panic!("{e}");
                            }
                        } else {
                            state.execute_argv(&fn_name_owned, &data_copy, &user_args);
                        }
                        // A frame-driven program (`yield_frame`, `gl_swap_buffers`) hands
                        // control back after each frame and is RESUMED until it finishes —
                        // the CLI's loop.  Without it the runner scored the first frame as
                        // the whole test and abandoned `main` mid-loop: its scope-exit frees
                        // never ran, and the release valgrind sweep (which runs every script
                        // under `--tests`) reported the frame's formatted texts as definitely
                        // lost (loft#1357, `85-yield-resume`).
                        while state.database.frame_yield {
                            state.resume();
                        }
                        // loft#860 — resolve this test's samples against ITS `Data` and
                        // merge them.  Before the fault check below, because a test
                        // that FAULTED still burnt the time it burnt; only a Rust panic
                        // (caught outside) loses its samples, and that is an aborted run
                        // rather than a measured one.
                        state.fold_profile(&data_copy, &mut profile.borrow_mut());
                        // Fold this test's entries into the file's tally.  A function
                        // reached by any one test in the file counts as reached.
                        if let Some(seen) = state.entered_fns.take() {
                            for (i, hit) in seen.iter().enumerate() {
                                if *hit && i < file_entered.len() {
                                    file_entered[i] = true;
                                }
                            }
                        }
                        // `assert(false)` / `panic` / divide-by-zero / OOB /
                        // null-deref set a *typed* runtime fault and halt WITHOUT
                        // a Rust panic (the @C66 path), so `catch_unwind` sees `Ok`
                        // and the test would otherwise be scored PASSED.  Surface the
                        // fault so the runner can FAIL the test — and so an
                        // intentional fault still satisfies `@EXPECT_FAIL`.
                        // `had_fatal` is set in both dev and production modes;
                        // `runtime_error` carries the message (dev mode).
                        let fault = state.database.had_fatal;
                        let fault_msg = state
                            .database
                            .runtime_error
                            .as_ref()
                            .map(|e| e.message.clone())
                            .unwrap_or_else(|| "runtime error".to_string());
                        // The leak question, asked only of a function that returned
                        // cleanly (see `leak_check` above).  Collected inside the closure
                        // because the state is dropped with it.
                        let leaks = if !fault && returns_void {
                            state.collect_store_leaks()
                        } else {
                            Vec::new()
                        };
                        (fault, fault_msg, leaks)
                    }));

                    // Evaluate pass/fail, respecting @EXPECT_FAIL annotations.
                    // A function "should fail" when it has a per-function
                    // @EXPECT_FAIL, or when a file-level @EXPECT_FAIL applies
                    // (and no per-function annotation overrides it).
                    let should_fail = ann.expect_fail_fn.contains_key(fn_name.as_str())
                        || (!ann.expect_fail_file.is_empty()
                            && !ann.expect_fail_fn.contains_key(fn_name.as_str()));
                    let strict_new = loft::keys::strict_store_violations() - strict_before;
                    // Unarmed, a residue is a warning on stderr and the test still passes
                    // (below); the armed gate makes it the verdict.
                    if let Ok((_, _, leaks)) = &result {
                        if !leak_check && !leaks.is_empty() {
                            loft::fault_log::record(
                                "leak",
                                &[
                                    ("count", leaks.len().to_string()),
                                    ("stores", leaks.join(", ")),
                                    ("test", fn_name.clone()),
                                ],
                            );
                            eprintln!(
                                "Warning: {fn_name}: {} stores not freed at program exit: {}",
                                leaks.len(),
                                leaks.join(", ")
                            );
                        }
                    }
                    let (passed, fail_msg) = match result {
                        Ok(_) if strict_new > 0 && loft::keys::strict_stores() => (
                            false,
                            Some(format!(
                                "{strict_new} store-lifetime violation(s) under LOFT_STRICT_STORES \
                                 (each reported above with its sites)"
                            )),
                        ),
                        Ok((_, _, leaks)) if leak_check && !leaks.is_empty() => (
                            false,
                            Some({
                                loft::fault_log::record(
                                    "leak",
                                    &[
                                        ("count", leaks.len().to_string()),
                                        ("stores", leaks.join(", ")),
                                        ("test", fn_name.clone()),
                                    ],
                                );
                                format!(
                                    "{} store(s) not freed at exit: {}",
                                    leaks.len(),
                                    leaks.join(", ")
                                )
                            }),
                        ),
                        Ok((fault, fault_msg, _)) => {
                            if fault {
                                // A typed runtime fault fired (without a Rust panic).
                                if should_fail && matches_expect_fail(&ann, fn_name, &fault_msg) {
                                    (true, None) // expected fault — pass
                                } else if should_fail {
                                    (
                                        false,
                                        Some(format!(
                                            "failed, but the error did not match @EXPECT_FAIL: {fault_msg}"
                                        )),
                                    )
                                } else {
                                    (false, Some(fault_msg)) // fault now FAILS the test
                                }
                            } else if should_fail {
                                (
                                    false,
                                    Some(
                                        "expected failure but function returned cleanly"
                                            .to_string(),
                                    ),
                                )
                            } else {
                                (true, None)
                            }
                        }
                        Err(payload) => {
                            let msg = panic_message(&*payload);
                            if should_fail && matches_expect_fail(&ann, fn_name, &msg) {
                                (true, None) // expected failure — pass
                            } else {
                                (false, Some(msg))
                            }
                        }
                    };

                    file_result.tests.push((fn_name.clone(), passed, fail_msg));
                    if passed {
                        dir_pass += 1;
                    } else {
                        dir_fail += 1;
                    }
                }
            } // end interpreter mode

            // Per-file summary line.
            let ignored_count = file_result
                .tests
                .iter()
                .filter(|(_, _, m)| m.as_deref() == Some("ignored"))
                .count();
            total_skipped += u32::try_from(
                file_result
                    .tests
                    .iter()
                    .filter(|(_, _, m)| m.as_deref() == Some("skip-native"))
                    .count(),
            )
            .unwrap_or(0);
            let pass_count = file_result
                .tests
                .iter()
                .filter(|(_, p, m)| *p && m.as_deref() != Some("ignored"))
                .count();
            let fail_count = file_result.tests.len() - pass_count - ignored_count;
            let fn_names: Vec<&str> = file_result
                .tests
                .iter()
                .filter(|(_, _, m)| m.as_deref() != Some("ignored"))
                .map(|(n, _, _)| n.as_str())
                .collect();
            let fn_list = fn_names.join(", ");
            if fail_count == 0 {
                let ignore_note = if ignored_count > 0 {
                    format!(", {ignored_count} ignored")
                } else {
                    String::new()
                };
                println!(
                    "  ok    {display_name}  ({pass_count} fn{}{ignore_note}: {fn_list})",
                    if pass_count == 1 { "" } else { "s" }
                );
            } else {
                for (name, passed, msg) in &file_result.tests {
                    if !passed {
                        if let Some(m) = msg {
                            println!("  FAIL  {display_name}::{name}  —  {m}");
                        } else {
                            println!("  FAIL  {display_name}::{name}");
                        }
                    }
                }
                println!("  FAIL  {display_name}  ({fail_count} failed, {pass_count} passed)");
            }

            let pkg_root = package_root_for(&abs_file);
            // Fold this file's tally into the run-wide map.  What counts is the code
            // UNDER TEST: definitions from this parse (so, past the stdlib boundary at
            // `start_def`), excluding the test file's own driver functions and anything
            // pulled in from a dependency — a package is not answerable for its deps'
            // coverage.
            for d_nr in start_def..clean_data.definitions() {
                let def = clean_data.def(d_nr);
                if !matches!(def.def_type, DefType::Function) {
                    continue;
                }
                // Decode via the canonical mapper: a library's API is mostly METHODS,
                // stored as `t_<LEN><Type>_<method>`, so a bare `n_` prefix check would
                // silently count only the free functions — `arguments` reported 4 of
                // its 21 that way.  Lambdas are generated, not written, so they are not
                // the author's to cover.
                if def.label().starts_with("n___lambda_") {
                    continue;
                }
                let Some((_kind, shown)) = loft::api_surface::classify(&clean_data, d_nr) else {
                    continue;
                };
                // A `#native` declaration has no loft body to enter — it dispatches
                // straight to Rust — so it can never be recorded and would otherwise
                // report as permanently uncovered.  A native-backed package would then
                // read 100% uncovered however well it is tested, which is exactly the
                // kind of lying number that gets a coverage report ignored.
                if !def.native.is_empty() {
                    continue;
                }
                let Some(src) =
                    coverage_path(def.position.file.as_str(), &abs_file, pkg_root.as_deref())
                else {
                    continue;
                };
                let key = (src, def.position.line, shown);
                let hit = file_entered.get(d_nr as usize).copied().unwrap_or(false);
                let slot = coverage.entry(key).or_insert(false);
                *slot = *slot || hit;
            }
        }

        // Per-directory summary.
        if dir_pass + dir_fail > 0 {
            dir_summaries.push((dir_path.clone(), dir_pass, dir_fail));
            total_pass += dir_pass;
            total_fail += dir_fail;
        }
    }

    // Restore the default panic hook.
    std::panic::set_hook(prev_hook);

    // Final summary.
    println!();
    if dir_summaries.len() > 1 {
        for (dir_path, pass, fail) in &dir_summaries {
            if *fail == 0 {
                println!("  {dir_path}: {pass} passed");
            } else {
                println!("  {dir_path}: {fail} failed, {pass} passed");
            }
        }
        println!();
    }

    // The summary states WHICH backend produced it: `loft test` and
    // `loft test --native` each exercise only one backend, so naming the untested
    // backend unconditionally on the default output makes coverage scope explicit
    // rather than letting a green interpreter run read as native coverage.
    // @C102 — on a machine with no C compiler, `loft test --native` cannot help: name what would.
    let no_cc;
    let (ran, missing, missing_cmd) = if native_mode {
        ("native", "the interpreter", "loft test")
    } else if let Err(why) = crate::c_driver::native_toolchain() {
        no_cc = why;
        ("the interpreter", "native", no_cc.as_str())
    } else {
        ("the interpreter", "native", "loft test --native")
    };
    // Tests that were counted but never executed on `ran` (see `total_skipped`).
    let skipped = if total_skipped > 0 {
        format!(", {total_skipped} skipped")
    } else {
        String::new()
    };
    // Same rule for admission: state whether it covered anything.  A suite that ran
    // with no policy in sight is silent about admission, and a consumer read that
    // silence as coverage — they injected a deliberate capability violation and the
    // suite stayed green.
    let admission = if sandbox_checked_files > 0 {
        format!(
            "; admission checked on {sandbox_checked_files} file{}",
            if sandbox_checked_files == 1 { "" } else { "s" }
        )
    } else if sandbox_policy_seen {
        "; a [sandbox] policy is present but designated nothing here — admission \
         covered NO code (check the selectors)"
            .to_string()
    } else {
        "; no [sandbox] policy — admission not exercised".to_string()
    };
    let scope =
        format!("[ran on {ran} only{skipped} — {missing} not exercised: {missing_cmd}{admission}]");

    // Function coverage: name the functions the suite never entered.  A LIST, not a
    // percentage — a percentage becomes a target, and a coverage target is what makes
    // people write tests that reach a line instead of tests that check a behaviour.
    // Every entry here is an individual, checkable fact: this code did not run.
    //
    // Native mode compiles each function to Rust, so there is no `fn_call` to observe
    // and nothing to report; the interpreter leg carries this.
    let unreached: Vec<&(String, u32, String)> = coverage
        .iter()
        .filter(|(_, hit)| !**hit)
        .map(|(k, _)| k)
        .collect();
    // An empty map means there was nothing to measure (a loose script, or a package
    // whose code is all `#native`) — say nothing rather than imply a clean result.
    // A full map with nothing unreached is a real result and gets said out loud, so
    // "no coverage line" can never be mistaken for "everything is covered".
    if !native_mode && !coverage.is_empty() && unreached.is_empty() {
        println!(
            "coverage: all {} functions were entered by these tests",
            coverage.len()
        );
    }
    if !native_mode && !coverage.is_empty() && !unreached.is_empty() {
        println!(
            "coverage: {} of {} functions were never entered by these tests",
            unreached.len(),
            coverage.len()
        );
        // Show enough to act on without burying the test result; the rest on request.
        // `LOFT_COVERAGE=list` prints every entry — for piping into a worklist rather
        // than reading at the end of a run.
        let full = std::env::var("LOFT_COVERAGE").is_ok_and(|v| v == "list");
        const SHOWN: usize = 10;
        let shown = if full { unreached.len() } else { SHOWN };
        for (file, line, name) in unreached.iter().take(shown) {
            println!("  {file}:{line}  {name}");
        }
        if unreached.len() > shown {
            println!(
                "  … and {} more (LOFT_COVERAGE=list for the full list)",
                unreached.len() - shown
            );
        }
    }

    // loft#860 — one merged profile for the whole suite, after the per-file output so
    // it is the last thing on the screen.  `report` is silent when nothing was armed.
    profile.borrow().report();
    // ...and say so for the one profiling instrument a suite CANNOT answer, rather
    // than accepting the variable and printing nothing.  `LOFT_ALLOC_SITES` ranks a
    // process-global peak by the `pc` that allocated, and a suite's peak may have been
    // reached in any of its runs — every one of which compiled its own bytecode.  So
    // there is no `Data` those positions can be resolved against, and resolving them
    // against whichever run happened to finish last would name real lines in the wrong
    // file: the table would look exactly like an answer.
    if loft::store_budget::sites_armed() {
        eprintln!(
            "loft: LOFT_ALLOC_SITES is not available under a test run.\n  \
             The ledger ranks a process-wide peak by bytecode position, and each test \
             compiles its own\n  bytecode, so those positions cannot be resolved to \
             lines. LOFT_PROFILE and LOFT_ALLOC_PATHS\n  do work here; for the heap \
             ledger, run the code as a program (loft --interpret prog.loft)."
        );
    }

    let total = total_pass + total_fail;
    // A `::selector` that matched NO test function must not report success. The
    // per-file filter leaves such a file with nothing to run and skips it silently,
    // so a mistyped or renamed test name came out as `ok. 0 passed; 0 files` — a
    // green that means nothing, and the shape a CI job reads as "the tests I asked
    // for passed". Only an explicit selector is checked: a directory with no tests
    // in it is a different, legitimate zero.
    if total_files == 0
        && total_fail == 0
        && let Some(ref filter) = fn_filter
    {
        println!(
            "loft: no test function named {} in '{path_part}'",
            filter
                .iter()
                .map(|f| format!("'{f}'"))
                .collect::<Vec<_>>()
                .join(" or ")
        );
        return 1;
    }
    // Emit the text-buffer ledger (`LOFT_TEXT_TIMELINE`) at suite exit just as at a
    // program's exit so leaks in `main`-less test guards are reported too (loft#1357).
    // No-op when unarmed.
    loft::interp::state::text_timeline_summary();
    // The re-free census (`LOFT_DOUBLE_FREE`), as a program's exit prints it.
    loft::keys::double_free_report();
    // The test ledger's last program is written here, not left to the C `atexit` handler: on
    // Windows `std::process::exit` ends the process without running that table, so a run of
    // N files recorded the first N-1.  A no-op when nothing is armed; the handler then finds
    // nothing to write.
    loft::ledger::flush();
    if total_fail == 0 {
        println!(
            "test result: ok. {total_pass} passed; {total_files} file{}  {scope}",
            if total_files == 1 { "" } else { "s" }
        );
        0
    } else {
        println!(
            "test result: FAILED. {total_fail} failed; {total_pass} passed; {total} total; {total_files} file{}  {scope}",
            if total_files == 1 { "" } else { "s" }
        );
        // @C200 — a refused file outranks one that ran and failed: the code names the
        // highest-ranked outcome of the run.
        loft::exit_code::worst(worst, loft::exit_code::RAN_AND_FAILED)
    }
}
