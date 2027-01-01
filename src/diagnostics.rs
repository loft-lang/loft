// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I75 — Diagnostics collector

use std::fmt::{Arguments, Debug, Display, Formatter, Write as _};

#[derive(PartialOrd, Ord, PartialEq, Eq, Debug, Clone, Copy)]
pub enum Level {
    Debug,
    /// Advice — the code is CORRECT as written; this reports a deprecation, a cost,
    /// or a preferred spelling.  Deliberately below `Warning` in the ordering, and
    /// deliberately WITHOUT a deny switch.
    ///
    /// The split exists because one tier made the compatibility doctrine
    /// self-contradictory.  `revalidate-libs.yml` states that a new deprecation must
    /// not fail an already-shipped library, yet a library's own CI runs
    /// `LOFT_DENY_WARNINGS=1`, which fails on any warning — so `not null`, a
    /// deliberate no-op kept parseable so unrepublished libraries keep loading, made
    /// those libraries unable to pass their own CI without editing untouched code.
    ///
    /// The rule for choosing: **a diagnostic gates CI if and only if ignoring it can
    /// produce a wrong result.** Lost writes, byte/char index confusion and
    /// null-into-non-null gate; deprecations and perf notes advise.  Never add a
    /// `LOFT_DENY_ADVICE` — the moment advice can gate, cosmetics block a release and
    /// the split has bought nothing.
    Advice,
    Warning,
    Error,
    Fatal,
}

/// Whether applying a [`Fix`] needs a human to affirm something the compiler cannot know.
///
/// Tiers gate **who may affirm the condition**, not whether a fix is
/// clickable. A conditional fix is still one click for a veteran: *"`src` is used again at
/// line 12 — if you do not need that, this becomes a move"* is something they judge
/// instantly about their own code, and clicking asserts it. What is forbidden is applying
/// one with nobody reading the condition.
///
/// |  | interactive (one click) | unattended (batch, CI) |
/// |---|---|---|
/// | `Mechanical` | yes | yes |
/// | `Conditional` | yes — the click IS the affirmation | **never** |
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixKind {
    /// The rewrite's meaning is determined by the code alone. Safe unattended.
    Mechanical,
    /// Correct only if `condition` holds, which only the author can decide.
    Conditional,
}

/// A rewrite the compiler can PLACE: replace `len` bytes at `line`:`col` with `text`.
///
/// An edit without a span is not applicable, only readable. The
/// diagnostic's own position cannot stand in for one: by detection time the lexer has often
/// drifted past the statement terminator (the same drift `diagnostic_at!` exists for), so a
/// cast reported at column 33 ends at column 31. A site that cannot state where its rewrite
/// goes must leave `edit` as `None` — a fix may only spell an edit it can also place, and
/// "drop the `#superseded` attribute" is the standing example of one that knows the rewrite
/// and not the span.
///
/// `len == 0` is an INSERTION at `col` (how `as τ` becomes `as τ?`); the columns are
/// 1-based, matching [`DiagEntry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub line: u32,
    pub col: u32,
    pub len: u32,
    pub text: String,
}

/// What to write instead — the deliverable half of a diagnostic.
///
/// A diagnostic says what is wrong; this says what to write instead; the linked feature
/// says why. Three homes, no repetition — a fix that re-explains the problem is duplication
/// the reader pays for every time, and one that explains the concept inline has taken the
/// documentation's job.
///
/// `concept` is a **handle, not an explanation**: `move` is the searchable noun that opens
/// the door. `concept_ref` names the catalogue entry behind it, so the door leads somewhere
/// real — a door onto nothing is worse than no door.
// `PartialEq` so a round trip through the startup cache can be checked as a whole rather
// than field by field — a fix that stops being carried then fails the comparison instead of
// going quietly missing (loft#1129).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    pub kind: FixKind,
    /// The imperative, standing alone: "build it in place", "drop the later use of `src`".
    pub title: String,
    /// What the author affirms by applying it. Required for `Conditional` (a conditional
    /// fix with no condition is malformed); `None` for `Mechanical`.
    pub condition: Option<String>,
    /// The concrete rewrite, when the compiler can spell AND place one. `None` when the fix
    /// is a deletion the author must place, when the shape admits no mechanical rewrite (the
    /// append shape has no "build it in place"), or when the span is unknown — see [`Edit`].
    /// Assuming every diagnostic offers one is how a suggestions feature ships a fix that
    /// does not exist.
    pub edit: Option<Edit>,
    /// The capability this uses — the searchable noun.
    pub concept: &'static str,
    /// The catalogue entry `concept` opens onto, e.g. `@F106`.
    pub concept_ref: &'static str,
}

/// One diagnostic message with optional source location.
#[derive(Debug, Clone)]
pub struct DiagEntry {
    pub level: Level,
    pub message: String,
    pub file: String,
    pub line: u32,
    pub col: u32,
    /// Stable identity of the diagnostic — a kebab-case kind slug, e.g.
    /// `text-parse-may-fail`.  The diagnostic's `code`
    /// (not its `message` prose) is the contractual, frozen-at-1.0 handle —
    /// prose stays freely improvable; a tool keys on the code.  `None` for
    /// sites without an assigned code (assignment is additive, never a breaking change).
    pub code: Option<&'static str>,
    /// A machine-readable REPLACEMENT for the offending token when the
    /// diagnostic already knows one (a "did you mean 'X'?" — the same `X` a tool
    /// applies as a quick-fix).  The prose still carries it for humans; this is
    /// its structured form, so `codeAction` doesn't parse the message.  Set via
    /// [`Diagnostics::suggest_last`] right after the diagnostic is emitted.
    pub suggestion: Option<String>,
    /// Suggested rewrites ("what to write instead"), ranked most-teaching first: between "build the
    /// value in place" and "drop the later use", the first introduces an idiom reusable
    /// everywhere and the second is a local deletion, so rank on what a fix opens up rather
    /// than on how short it is. Empty when the compiler knows of no sound rewrite — which
    /// is the honest answer, and better than one whose condition the author can see is
    /// false. Shown by `--explain`; the LSP renders the same rows as code actions.
    pub fixes: Vec<Fix>,
}
/// Intern a decoded string as `&'static str`, allocating once per distinct value.
///
/// `code`, `concept` and `concept_ref` are `&'static str` because every producing site is a
/// literal; a value read back from `startup_cache` is interned here so entries that share a
/// code share one allocation, and the pointer remains reachable in `POOL` for LeakSanitizer.
fn intern(s: String) -> &'static str {
    static POOL: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<&'static str>>> =
        std::sync::OnceLock::new();
    let pool = POOL.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    let mut g = pool
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(found) = g.get(s.as_str()) {
        return found;
    }
    let leaked: &'static str = Box::leak(s.into_boxed_str());
    g.insert(leaked);
    leaked
}

impl DiagEntry {
    /// Encode the DISPLAY fields as one escaped line, for the whole-program cache manifest.
    ///
    /// A warm bundle load skips the parser, and diagnostics are a parser product — so
    /// without carrying them a cached run is SILENT where the cold run warned, and the same
    /// program run twice reports differently.  That is not a caching detail: a `warning`
    /// gates a library's CI (`LOFT_DENY_WARNINGS`), so the verdict would depend on whether
    /// anyone had run the build before.
    ///
    /// The STRUCTURED fields travel, not the rendered text, so a warm run re-renders through
    /// the same path a cold one does — `LOFT_ERRORS=pretty|compact`, colour and the
    /// warnings-off filter are all read at replay time and keep working.
    ///
    /// **`fixes` travels too, and the reason is measured rather than assumed.**  It was
    /// first left out on the reasoning that it only feeds `loft fix` and `--explain`, both
    /// of which re-parse.  Neither half held: `--explain` reads the cache like every other
    /// run, so a warm one printed NO fix lines where a cold one printed two; and the
    /// once-per-run *"N diagnostics above suggest what to write instead"* note counts
    /// entries whose `fixes` are non-empty, so a warm run dropped that line as well.  Both
    /// are things a normal run PRINTS, which is the bar this encoding has to clear.
    ///
    /// An `Edit` is a position into the source, and the bundle is invalidated whenever a
    /// source it was built from changes — so a replayed edit points where it pointed.
    #[must_use]
    pub fn encode_for_cache(&self) -> String {
        fn esc(s: &str) -> String {
            s.replace('\\', "\\\\")
                .replace('\n', "\\n")
                .replace('\t', "\\t")
        }
        let lvl = match self.level {
            Level::Debug => "D",
            Level::Advice => "A",
            Level::Warning => "W",
            Level::Error => "E",
            Level::Fatal => "F",
        };
        // A fix is six fields after the count, and the EDIT is one of them — `line,col,len,text`
        // split at most four ways so a rewrite containing a comma survives.  `-` is "no edit",
        // which a fix that knows the rewrite but not the span must use.
        let mut out = format!(
            "{lvl}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.line,
            self.col,
            esc(self.code.unwrap_or("")),
            esc(&self.file),
            esc(self.suggestion.as_deref().unwrap_or("")),
            esc(&self.message),
            self.fixes.len(),
        );
        for f in &self.fixes {
            let edit = f.edit.as_ref().map_or_else(
                || "-".to_string(),
                |e| format!("{},{},{},{}", e.line, e.col, e.len, esc(&e.text)),
            );
            let _ = write!(
                out,
                "\t{}\t{}\t{}\t{}\t{}\t{}",
                match f.kind {
                    FixKind::Mechanical => "M",
                    FixKind::Conditional => "C",
                },
                esc(&f.title),
                esc(f.condition.as_deref().unwrap_or("")),
                edit,
                esc(f.concept),
                esc(f.concept_ref),
            );
        }
        out
    }

    /// Rebuild an entry from [`encode_for_cache`].  `None` on any malformed line, which the
    /// caller treats as a cache MISS rather than as an absent diagnostic — a bundle that
    /// cannot reproduce what the parse said must not be served.
    ///
    /// `#[inline(never)]` is load-bearing: this frame is the anchor for the
    /// `leak:decode_from_cache` line in `.github/lsan_suppressions.txt`, which covers the
    /// bounded `intern` Box::leak below.  Inlined, the frame the leak reports would be a
    /// caller's, and suppressing THAT name would blind the leak gate to everything else
    /// allocated there.  Keep the two in step.
    #[must_use]
    #[inline(never)]
    pub fn decode_from_cache(line: &str) -> Option<Self> {
        fn unesc(s: &str) -> String {
            let mut out = String::with_capacity(s.len());
            let mut it = s.chars();
            while let Some(c) = it.next() {
                if c != '\\' {
                    out.push(c);
                    continue;
                }
                match it.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(other) => out.push(other),
                    None => {}
                }
            }
            out
        }
        let mut f = line.split('\t');
        let level = match f.next()? {
            "D" => Level::Debug,
            "A" => Level::Advice,
            "W" => Level::Warning,
            "E" => Level::Error,
            "F" => Level::Fatal,
            _ => return None,
        };
        let line_no = f.next()?.parse::<u32>().ok()?;
        let col = f.next()?.parse::<u32>().ok()?;
        let code_s = unesc(f.next()?);
        let file = unesc(f.next()?);
        let sugg = unesc(f.next()?);
        let message = unesc(f.next()?);
        // A line written before fixes travelled has no count field; treat it as "no fixes"
        // rather than as a malformed line, so an older bundle is a hit and not a hard miss.
        let n_fixes = f.next().map_or(0, |t| t.parse::<usize>().unwrap_or(0));
        let mut fixes = Vec::with_capacity(n_fixes);
        for _ in 0..n_fixes {
            let kind = match f.next()? {
                "M" => FixKind::Mechanical,
                "C" => FixKind::Conditional,
                _ => return None,
            };
            let title = unesc(f.next()?);
            let cond = unesc(f.next()?);
            let edit_s = f.next()?;
            let edit = if edit_s == "-" {
                None
            } else {
                let mut e = edit_s.splitn(4, ',');
                Some(Edit {
                    line: e.next()?.parse().ok()?,
                    col: e.next()?.parse().ok()?,
                    len: e.next()?.parse().ok()?,
                    text: unesc(e.next()?),
                })
            };
            let concept = intern(unesc(f.next()?));
            let concept_ref = intern(unesc(f.next()?));
            fixes.push(Fix {
                kind,
                title,
                condition: (!cond.is_empty()).then_some(cond),
                edit,
                concept,
                concept_ref,
            });
        }
        Some(Self {
            level,
            message,
            file,
            line: line_no,
            col,
            code: (!code_s.is_empty()).then(|| intern(code_s)),
            suggestion: (!sugg.is_empty()).then_some(sugg),
            fixes,
        })
    }

    /// Format as a single-line string: `Level: message at file:line:col`
    #[must_use]
    pub fn to_string_compact(&self) -> String {
        // `[code]` after the level names the frozen-identity diagnostic
        // (rustc's `error[E0308]` shape); absent when the site has no code.
        let tag = self.code.map_or(String::new(), |c| format!("[{c}]"));
        format!("{:?}{tag}: {}", self.level, self.message_at())
    }

    /// The message and where it was raised, without the level: `message at file:line:col`.
    #[must_use]
    pub fn message_at(&self) -> String {
        if self.file.is_empty() {
            self.message.clone()
        } else {
            format!(
                "{} at {}:{}:{}",
                self.message, self.file, self.line, self.col
            )
        }
    }
}

/// The level a [`to_string_compact`](DiagEntry::to_string_compact) line reports — tolerating
/// the `[code]` tag, which is the whole reason this exists.
///
/// Classifying compact lines with bare `starts_with("Advice:")` misses coded headers like
/// `Advice[superseded-call]:` and misclassifies non-error diagnostics as rejections in the
/// test runner, wrap harness, and fuzz oracles. Keeping the parser beside
/// `to_string_compact` prevents format drift.
#[must_use]
pub fn compact_level(line: &str) -> Option<Level> {
    for (name, level) in [
        ("Fatal", Level::Fatal),
        ("Error", Level::Error),
        ("Warning", Level::Warning),
        ("Advice", Level::Advice),
        ("Debug", Level::Debug),
    ] {
        if let Some(rest) = line.strip_prefix(name)
            && (rest.starts_with(':') || (rest.starts_with('[') && rest.contains("]:")))
        {
            return Some(level);
        }
    }
    None
}

/// The same line with its `[code]` tag removed, for comparing against prose written before
/// the code existed (`@EXPECT_WARNING` text, goldens). Returns `line` unchanged when there
/// is no tag.
#[must_use]
pub fn strip_compact_code(line: &str) -> String {
    for name in ["Fatal", "Error", "Warning", "Advice", "Debug"] {
        if let Some(rest) = line.strip_prefix(name)
            && rest.starts_with('[')
            && let Some(close) = rest.find("]:")
        {
            return format!("{name}{}", &rest[close + 1..]);
        }
    }
    line.to_string()
}

/// loft#1260 — the files a LINT's cure may live in for it to be worth printing.
///
/// See [`Diagnostics::reaches_author`], the one home for the question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LintScope {
    /// The entry sits in a package: its directory TREE is the author's own, which is what
    /// keeps a `loft test` loud — its entry is `tests/` and the code under review is
    /// `src/`.  Except a package NESTED in that tree: a directory below with a `loft.toml` of
    /// its own is another project, the consumer's path dependency (loft#2364).
    Project(std::path::PathBuf),
    /// No `loft.toml` above the entry: the files BESIDE it are the author's own, and its
    /// subdirectories are not. A bare program is `main.loft` plus the modules next to it,
    /// so scoping to the entry file alone would drop the lints of every module but one;
    /// a vendored dependency goes in a `lib/` below, which is not beside anything.
    Directory(std::path::PathBuf),
    /// An entry with no directory at all — a REPL snippet, a probe, `<live-reload>`. Only
    /// itself: there is nowhere else it could own.
    Virtual(String),
}

/// The comparable form of a source path: canonical when the file exists, and the path as
/// written otherwise — a virtual source (`<probe>`, a REPL snippet, `<live-reload>`) is not
/// openable on any platform and must still compare equal to itself.
#[must_use]
pub fn canonical_source_path(file: &str) -> String {
    crate::file_access::plain_canonical_str(file)
}

pub struct Diagnostics {
    entries: Vec<DiagEntry>,
    level: Level,
    /// Who this compilation's lints are addressed to; `None` = everything is printed.
    /// Set from the entry file at the start of a program parse.
    lint_scope: Option<LintScope>,
    /// The last add was dropped for its reach.  The fixes and the suggestion that follow it
    /// are its own and go with it: attached to the entry before, they read as the cure of a
    /// diagnostic they were never about (loft#2364 — a library's `avoidable-copy` fix lines
    /// under a consumer's `omitted-field-zero`).
    last_dropped: bool,
    /// `@FR-F-Order` (@PLN251 O4) — beside each entry, the walk it came from and the item
    /// that walk was reading (`order_by_walk`); and the key the next entry takes.
    walk_keys: Vec<(u32, u32)>,
    walk_key: (u32, u32),
    /// The errors the SCANNER reported, by file, line, column and message: a token read a second
    /// time is replayed, not scanned, so nothing reports them again ([`Self::rewind_to_reread`]).
    scanned: Vec<(String, u32, u32, String)>,
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self::new()
    }
}

impl Debug for Diagnostics {
    fn fmt(&self, fmt: &mut Formatter<'_>) -> Result<(), std::fmt::Error> {
        let lines: Vec<String> = self
            .entries
            .iter()
            .map(DiagEntry::to_string_compact)
            .collect();
        fmt.write_str(&format!("{lines:?}"))
    }
}

impl Display for Diagnostics {
    fn fmt(&self, fmt: &mut Formatter<'_>) -> Result<(), std::fmt::Error> {
        for (i, entry) in self.entries.iter().enumerate() {
            if i > 0 {
                fmt.write_str("\n")?;
            }
            fmt.write_str(&entry.to_string_compact())?;
        }
        Ok(())
    }
}

/// A message with every name as the program wrote it: a second binding of one name is a variable
/// of its own, which the compiler numbers (`q#b1`, `q#600022`), and no written name holds a `#`
/// before a digit.  Said here, where every message passes, and not at each place that prints a
/// name.  What stands between double quotes is a text of the program, and is left alone.
fn as_written(message: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(at) = rest.find('#') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let number = after.strip_prefix('b').unwrap_or(after);
        let end = number.trim_start_matches(|c: char| c.is_ascii_digit());
        if end.len() < number.len()
            && !end.starts_with(word)
            && out.ends_with(word)
            && out.matches('"').count().is_multiple_of(2)
        {
            rest = end;
        } else {
            out.push('#');
            rest = after;
        }
    }
    out + rest
}

impl Diagnostics {
    /// T0.2 — rewrite line numbers for `file` through a desugar line map, so a
    /// beginner script's diagnostics are reported in the USER's coordinates
    /// rather than the generated source's.
    ///
    /// `map[i]` is the original line that generated line `i + 1` came from (see
    /// `script::script_desugar_mapped`).  A line past the map is left alone —
    /// a wrong-but-unchanged number beats an out-of-range one, and the snippet
    /// lookup then simply finds nothing rather than the wrong text.
    pub fn remap_lines(&mut self, file: &str, map: &[u32]) {
        for e in &mut self.entries {
            if e.file != file {
                continue;
            }
            if let Some(&orig) = map.get(e.line.saturating_sub(1) as usize) {
                e.line = orig;
            }
        }
    }

    #[must_use]
    pub fn new() -> Diagnostics {
        Diagnostics {
            entries: Vec::new(),
            level: Level::Debug,
            lint_scope: None,
            last_dropped: false,
            walk_keys: Vec::new(),
            walk_key: (0, 0),
            scanned: Vec::new(),
        }
    }

    /// loft#1260 — say who this compilation's lints are addressed to, from its entry file.
    ///
    /// The scope is the PROJECT (the nearest `loft.toml` above the entry), not the entry
    /// file, and that distinction is the whole correctness of the gate: under `loft test` a
    /// package's entry is `tests/*.loft` while the code under review is `src/*.loft`, so an
    /// entry-file rule would silence a library's lints in exactly the run that exists to
    /// catch them.
    /// The directory this compilation's author owns ([`Self::set_lint_scope_for`]): the
    /// project's, or the bare entry's own; `None` for a virtual entry or before it is set.
    #[must_use]
    pub fn lint_project(&self) -> Option<&std::path::Path> {
        match self.lint_scope.as_ref()? {
            LintScope::Project(d) | LintScope::Directory(d) => Some(d),
            LintScope::Virtual(_) => None,
        }
    }

    pub fn set_lint_scope_for(&mut self, entry: &str) {
        self.lint_scope = Some(
            crate::resolution_scope::project_root(entry)
                .map(LintScope::Project)
                .or_else(|| {
                    std::path::Path::new(&canonical_source_path(entry))
                        .parent()
                        .filter(|d| !d.as_os_str().is_empty())
                        .map(|d| LintScope::Directory(d.to_path_buf()))
                })
                .unwrap_or_else(|| LintScope::Virtual(entry.to_string())),
        );
    }

    /// **A diagnostic reaches only whoever can act on its cure.**
    ///
    /// Every `warning` and `advice` loft emits names a cure that is an edit to the code it
    /// points at — rename the field, declare the default, split the function. Pointing one
    /// at a reader who cannot make that edit is noise by construction, and noise that reads
    /// as *their* defect: the Parser chapter of the reference, whose whole content is four
    /// `parser::parse` calls, printed eleven notes about the internals of two libraries the
    /// reader did not write.
    ///
    /// This axis is orthogonal to the [`Level`] split. That one asks whether ignoring the
    /// diagnostic can produce a WRONG RESULT, and so decides whether it gates CI; this one
    /// asks WHO IS ADDRESSED. A `warning` gets the same answer as an `advice` here — a
    /// consumer who cannot edit a dependency is not helped by learning it has a lint, only
    /// told that something they cannot fix is wrong. Its own author still sees it, and
    /// `LOFT_DENY_WARNINGS=1` still gates on it there, because when the author builds the
    /// library the library IS the project.
    ///
    /// An unset scope answers TRUE: a lint whose audience is not established is printed
    /// rather than dropped, because a missing diagnostic is the harder failure to notice.
    #[must_use]
    pub fn reaches_author(&self, file: &str) -> bool {
        let at = || crate::file_access::plain_canonical(std::path::Path::new(file));
        match &self.lint_scope {
            None => true,
            Some(LintScope::Virtual(entry)) => {
                file == entry || canonical_source_path(file) == *entry
            }
            Some(LintScope::Directory(dir)) => at().parent() == Some(dir.as_path()),
            // A file is the project's when ITS nearest manifest is the project's: a package
            // nested below the root is a dependency of it, owned by its own `loft.toml`.
            Some(LintScope::Project(root)) => {
                let at = at();
                at.starts_with(root)
                    && at
                        .parent()
                        .and_then(crate::resolution_scope::project_root_from)
                        .is_some_and(|own| own == *root)
            }
        }
    }

    pub fn add(&mut self, level: Level, message: &str) {
        self.last_dropped = false;
        self.walk_keys.push(self.walk_key);
        self.entries.push(DiagEntry {
            level,
            message: as_written(message),
            file: String::new(),
            line: 0,
            col: 0,
            code: None,
            suggestion: None,
            fixes: Vec::new(),
        });
        if level > self.level {
            self.level = level;
        }
    }

    pub fn add_at(&mut self, level: Level, message: &str, file: &str, line: u32, col: u32) {
        self.add_at_coded(level, None, message, file, line, col);
    }

    /// Like [`add_at`], but carries a stable `code` (kebab-case kind slug).
    /// The code is the frozen identity; prose is freely improvable.
    pub fn add_at_coded(
        &mut self,
        level: Level,
        code: Option<&'static str>,
        message: &str,
        file: &str,
        line: u32,
        col: u32,
    ) {
        // loft#1260 — the reach axis.  A lint is dropped when its cure lies outside the
        // project being built; errors are never dropped, because a program that will not
        // run has to say so whoever is reading.
        self.last_dropped =
            matches!(level, Level::Advice | Level::Warning) && !self.reaches_author(file);
        if self.last_dropped {
            return;
        }
        self.walk_keys.push(self.walk_key);
        self.entries.push(DiagEntry {
            level,
            message: as_written(message),
            file: file.to_string(),
            line,
            col,
            code,
            suggestion: None,
            fixes: Vec::new(),
        });
        if level > self.level {
            self.level = level;
        }
    }

    /// Re-add an entry decoded from the whole-program cache, preserving the level
    /// bookkeeping `add_at_coded` does — so a warm run's exit code and errors-only
    /// filtering behave exactly as the cold run's did.
    ///
    /// Separate from `add_at_coded` because this is a REPLAY, not a new finding: the
    /// entry is already complete (suggestion included) and must not be re-derived.
    pub fn restore_from_cache(&mut self, entry: DiagEntry) {
        self.last_dropped = false;
        if entry.level > self.level {
            self.level = entry.level;
        }
        self.walk_keys.push(self.walk_key);
        self.entries.push(entry);
    }

    /// Attach a machine-readable `suggestion` (a replacement token) to the
    /// most-recently-added diagnostic — call right after emitting a "did you
    /// mean 'X'?" so `codeAction` can offer the fix without parsing prose.
    pub fn suggest_last(&mut self, suggestion: &str) {
        if self.last_dropped {
            return;
        }
        if let Some(last) = self.entries.last_mut() {
            last.suggestion = Some(suggestion.to_string());
        }
    }

    /// Attach "what to write instead" to the most-recently-added diagnostic.
    ///
    /// A `Conditional` fix carrying no condition is dropped rather than shown: the
    /// condition is the thing a clicking author affirms, so one that cannot state it is
    /// malformed, and showing it would let a click affirm nothing.
    pub fn fix_last(&mut self, mut fix: Fix) {
        if fix.kind == FixKind::Conditional && fix.condition.is_none() {
            debug_assert!(false, "a conditional fix must state its condition");
            return;
        }
        if self.last_dropped {
            return;
        }
        if let Some(last) = self.entries.last_mut() {
            fix.title = as_written(&fix.title);
            fix.condition = fix.condition.map(|c| as_written(&c));
            last.fixes.push(fix);
        }
    }

    /// The index of the entry [`Self::fix_last`] would attach to, for a fix whose EDIT is
    /// only spellable later (loft#1003).
    ///
    /// `redundant-coalesce` is the shape: the notice fires when the `??` is recognised,
    /// but the span to delete runs to the end of a default that has not been parsed yet.
    /// Holding the index lets the edit be attached once the end is known, without
    /// reordering the diagnostic — `fix_last` cannot, because whatever the default's own
    /// parse reported would be the last entry by then.
    #[must_use]
    /// How many ERRORS have been reported so far.
    ///
    /// The question a recovery diagnostic has to ask before it speaks: *did the thing I am
    /// about to complain about already report for itself?*  A fallback that cannot ask it
    /// describes the PARSER's state to someone reading about their program — loft#1453, where
    /// `for e in v` over a nullable collection printed the right sentence and then two more
    /// (*"Need an iterable expression in a for statement"*, *"Expect token ;"*).
    ///
    /// Errors only, deliberately: a WARNING raised while parsing the same expression is not a
    /// reason to stay silent about a genuinely missing iterable.
    pub fn error_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.level == Level::Error)
            .count()
    }

    /// Where the entries stand, for [`Self::rewind`].  A construct read once to learn its
    /// types and then parsed again reports on the second read; the
    /// first read's entries are rewound so nothing is said twice.
    #[must_use]
    pub fn mark(&self) -> (usize, Level) {
        (self.entries.len(), self.level)
    }

    /// Drop every entry added since `mark`, and the level they raised.
    pub fn rewind(&mut self, mark: (usize, Level)) {
        self.entries.truncate(mark.0);
        self.walk_keys.truncate(mark.0);
        self.level = mark.1;
        self.last_dropped = false;
    }

    /// The entry just added is the scanner's own.
    pub fn note_scanned(&mut self) {
        if let Some(e) = self.last_index().map(|i| &self.entries[i]) {
            self.scanned
                .push((e.file.clone(), e.line, e.col, e.message.clone()));
        }
    }

    /// As [`Self::rewind`], for text that is read again from its tokens: that reading reports
    /// anew what the parser found, and what the scanner found stays.
    pub fn rewind_to_reread(&mut self, mark: (usize, Level)) {
        let at = mark.0.min(self.entries.len());
        let later = self.entries.split_off(at);
        let later_keys = self.walk_keys.split_off(at);
        self.rewind(mark);
        for (e, key) in later.into_iter().zip(later_keys) {
            let scanned = self.scanned.iter().any(|(file, line, col, message)| {
                *line == e.line && *col == e.col && *file == e.file && *message == e.message
            });
            if scanned {
                self.level = self.level.max(e.level);
                self.walk_keys.push(key);
                self.entries.push(e);
            }
        }
    }

    /// `@FR-F-Order` — drop each entry added since `mark` that repeats one before it: the same
    /// level, message and place.  The body sweep reads again the text the header sweep read
    /// (a function's header, an item whose reading it does not step over), and what both
    /// walks find there is one finding.  The level stays: the first report raised it.
    pub fn drop_repeats_since(&mut self, mark: (usize, Level)) {
        let at = mark.0.min(self.entries.len());
        let later = self.entries.split_off(at);
        let later_keys = self.walk_keys.split_off(at);
        for (e, key) in later.into_iter().zip(later_keys) {
            let repeat = self.entries.iter().any(|b| {
                b.level == e.level
                    && b.line == e.line
                    && b.col == e.col
                    && b.file == e.file
                    && b.message == e.message
            });
            if !repeat {
                self.walk_keys.push(key);
                self.entries.push(e);
            }
        }
    }

    pub fn last_index(&self) -> Option<usize> {
        if self.last_dropped {
            return None;
        }
        self.entries.len().checked_sub(1)
    }

    /// Give the fix at `(entry, fix_at)` the edit its emit site could not yet spell.
    ///
    /// A no-op when the index does not name a live fix — a diagnostic dropped between the
    /// notice and the edit costs the edit, never a wrong one written at a stale span.
    pub fn set_fix_edit(&mut self, entry: usize, fix_at: usize, edit: Edit) {
        if let Some(f) = self
            .entries
            .get_mut(entry)
            .and_then(|e| e.fixes.get_mut(fix_at))
        {
            f.edit = Some(edit);
        }
    }

    pub fn fill(&mut self, other: &Diagnostics) {
        self.last_dropped = false;
        for (e, key) in other.entries.iter().zip(&other.walk_keys) {
            self.walk_keys.push(*key);
            self.entries.push(e.clone());
        }
        if other.level > self.level {
            self.level = other.level;
        }
    }

    /// `@FR-F-Order` (@PLN251 O4) — the walk and the item the entries added from now on come
    /// from: a walk's number, then the item's place in the order the header sweep read them.
    pub fn set_walk_key(&mut self, key: (u32, u32)) {
        self.walk_key = key;
    }

    /// Put the entries in walk-key order: each walk's after the walk before it, an item's in
    /// the order the items stand in the source, and one item's in the order they were found —
    /// what the walk would have said reading the items in source order.  A stable sort, so a
    /// walk in source order is left as it is.
    pub fn order_by_walk(&mut self) {
        let mut both: Vec<((u32, u32), DiagEntry)> = self
            .walk_keys
            .drain(..)
            .zip(self.entries.drain(..))
            .collect();
        both.sort_by_key(|(key, _)| *key);
        for (key, e) in both {
            self.walk_keys.push(key);
            self.entries.push(e);
        }
    }

    /// Backward-compatible: return each entry as a formatted string.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(DiagEntry::to_string_compact)
            .collect()
    }

    #[must_use]
    pub fn entries(&self) -> &[DiagEntry] {
        &self.entries
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn level(&self) -> Level {
        self.level
    }
}

#[must_use]
pub fn diagnostic_format(_level: Level, message: Arguments<'_>) -> String {
    format!("{message}")
}

/// Whether the parser is on its FIRST pass, mirrored out of `Parser::first_pass` so a
/// diagnostic can know which pass emitted it without threading the parser through.
pub static IN_FIRST_PASS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keep [`IN_FIRST_PASS`] in step with `Parser::first_pass`.  Called beside every write to
/// that field; a missed one under-reports, which is the safe direction for an audit.
pub fn set_first_pass(v: bool) {
    IN_FIRST_PASS.store(v, std::sync::atomic::Ordering::Relaxed);
}

/// `LOFT_AUDIT_PASS1=1` — report which diagnostic SITES can fire while the parser is still
/// on pass 1.
///
/// Not a user diagnostic: the audience is this repo. It answers one question, about the
/// compiler rather than the program — *which refusals are reachable before types are
/// resolved?* A refusal phrased as a type REQUIREMENT that fires on pass 1 may be refusing
/// an UNRESOLVED type as a WRONG one, which makes declaration order decide whether a
/// program compiles. Five sites of that class have been found and fixed (`call_op`,
/// `parse_match`'s `!valid_enum` exit, both text-index bounds, and a spatial slice's
/// limit); the fourth pair retro-broke a published library, and the fifth was found by
/// enumerating refusals rather than by writing probes.
///
/// **Reading the output.** A site that PRINTS is reachable on pass 1 — that is a fact, and
/// it is what this instrument is for. Silence is NOT the converse: it means only that no
/// program in the run reached that site on pass 1, which is indistinguishable from "never
/// reached at all". Pair a silent site with a probe that reaches its diagnostic on pass 2
/// before recording it as gated.
///
/// Firing on pass 1 is not by itself a defect — a name collision is correctly reported
/// there, and a genuinely wrong type (`s[true]`) is refused there too, since the deferrals
/// cover only `unknown`. Measured over the 811-script corpus, 34 sites fire and none was a
/// new defect: it is a candidate list to read, not a verdict.
///
/// The reporting asymmetry is deliberate. [`set_first_pass`] is called beside every write
/// to `Parser::first_pass`, so a write this misses can only make it report FEWER sites,
/// never a phantom — which is what makes a printed site safe to act on and silence merely
/// inferred.
#[must_use]
pub fn audit_pass1_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_AUDIT_PASS1").is_some())
}

/// Record a diagnostic emission site when the pass-1 audit is armed.  Cheap and inert
/// otherwise: one cached bool, then one relaxed atomic load.
pub fn audit_site(loc: &'static std::panic::Location<'static>) {
    if !audit_pass1_enabled() || !IN_FIRST_PASS.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    eprintln!("[pass1-site] {}:{}", loc.file(), loc.line());
}

#[macro_export]
macro_rules! diagnostic {
    // Coded form: `diagnostic!(lexer, Level::Error, code =
    // "kebab-slug", "prose {x}")`.  The code is the frozen identity; prose is
    // freely improvable.  This arm must precede the uncoded one (tried in order).
    ($lexer:expr, $level:expr, code = $code:expr, $($arg:tt)+) => (
        $lexer.diagnostic_coded($level.clone(), $code, &diagnostic_format($level, format_args!($($arg)+)))
    );
    ($lexer:expr, $level:expr, $($arg:tt)+) => (
        $lexer.diagnostic($level.clone(), &diagnostic_format($level, format_args!($($arg)+)))
    )
}

#[macro_export]
macro_rules! specific {
    ($lexer:expr, $result:expr, $level:expr, $($arg:tt)+) => (
        $lexer.specific($result, $level.clone(), &diagnostic_format($level, format_args!($($arg)+)))
    )
}

/// Emit a diagnostic at an explicit `Position` instead of the lexer's
/// current cursor.  Expressions, call arguments, and type names are fully
/// parsed before they are type-checked, so by detection time the cursor has
/// drifted to the statement terminator — capture the offending node's start
/// position at parse time and point the caret there.
#[macro_export]
macro_rules! diagnostic_at {
    // Coded form, mirroring `diagnostic!`.  This arm must precede the uncoded one.
    ($lexer:expr, $pos:expr, $level:expr, code = $code:expr, $($arg:tt)+) => (
        $lexer.pos_diagnostic_coded($level.clone(), $pos, $code, &diagnostic_format($level, format_args!($($arg)+)))
    );
    ($lexer:expr, $pos:expr, $level:expr, $($arg:tt)+) => (
        $lexer.pos_diagnostic($level.clone(), $pos, &diagnostic_format($level, format_args!($($arg)+)))
    )
}

/// Levenshtein edit distance between two strings.
#[must_use]
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(curr[j] + 1);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

/// Find the closest match to `name` among `candidates` (Levenshtein
/// distance ≤ 2).
#[must_use]
pub fn suggest_similar<'a>(name: &str, candidates: &[&'a str]) -> Option<&'a str> {
    candidates
        .iter()
        .copied()
        .filter(|c| {
            let d = levenshtein(name, c);
            d > 0 && d <= 2
        })
        .min_by_key(|c| levenshtein(name, c))
}

/// Suggestion lookup with a short-name guard.
/// Names of 1–3 chars never suggest — too short to typo-match without
/// noise (generic placeholders `T` / `K` / `V`, coin-flip pairs like
/// `id` / `ok`).  4+ chars get the full Levenshtein-2 ceiling so common
/// single-char typos AND transpositions (`naem`→`name`, `Bleu`→`Blue`,
/// `reuslt`→`result`) are caught — matching the uncapped
/// variable-suggestion path (`suggest_similar`).  Empty `name` never suggests.
///
/// Distance bounds by name length:
/// - 1–3 chars → 0 (no suggestion).
/// - 4+ chars → 2 (single-char typo or transposition).
#[must_use]
pub fn suggest_similar_capped<'a>(name: &str, candidates: &[&'a str]) -> Option<&'a str> {
    if name.chars().count() <= 3 {
        return None;
    }
    let max_dist = 2;
    candidates
        .iter()
        .copied()
        .filter(|c| {
            let d = levenshtein(name, c);
            d > 0 && d <= max_dist
        })
        .min_by_key(|c| levenshtein(name, c))
}

#[cfg(test)]
mod cache_roundtrip_tests {
    use super::{DiagEntry, Edit, Fix, FixKind, Level};

    /// Field-by-field, because `DiagEntry` is a public type and deriving `PartialEq` on it
    /// for a test would widen its surface.  Every field the encoder writes is compared, so a
    /// new one that is not carried fails here rather than silently going missing.
    fn assert_same(back: &DiagEntry, original: &DiagEntry) {
        assert_eq!(back.level, original.level, "level");
        assert_eq!(back.message, original.message, "message");
        assert_eq!(back.file, original.file, "file");
        assert_eq!(back.line, original.line, "line");
        assert_eq!(back.col, original.col, "col");
        assert_eq!(back.code, original.code, "code");
        assert_eq!(back.suggestion, original.suggestion, "suggestion");
        assert_eq!(back.fixes, original.fixes, "fixes");
    }

    fn entry_with(fixes: Vec<Fix>) -> DiagEntry {
        DiagEntry {
            level: Level::Warning,
            message: "Variable i is never read".to_string(),
            file: "/tmp/x/consumer.loft".to_string(),
            line: 8,
            col: 22,
            code: Some("never-read"),
            suggestion: Some("_".to_string()),
            fixes,
        }
    }

    /// The round trip has to carry the FIXES, not only the entry: `fixable` is what puts the
    /// once-per-run `--explain` pointer under the report, so an entry that comes back without
    /// them makes a cached run say less than an uncached one on identical input (loft#1129).
    #[test]
    fn a_cached_entry_comes_back_with_its_fixes() {
        let original = entry_with(vec![
            Fix {
                kind: FixKind::Mechanical,
                title: "rename to `_`".to_string(),
                condition: None,
                edit: Some(Edit {
                    line: 8,
                    col: 22,
                    len: 1,
                    text: "_".to_string(),
                }),
                concept: "discard-binding",
                concept_ref: "@F1",
            },
            Fix {
                kind: FixKind::Conditional,
                title: "drop the loop".to_string(),
                condition: Some("the body has no effect".to_string()),
                edit: None,
                concept: "dead-loop",
                concept_ref: "@F2",
            },
        ]);
        let back = DiagEntry::decode_from_cache(&original.encode_for_cache())
            .expect("a line this encoder wrote must decode");
        assert_same(&back, &original);
    }
    /// Decoding the same code twice hands back the SAME allocation, keeping cached diagnostic
    /// codes deduplicated and reachable in `POOL` under LeakSanitizer.
    ///
    /// Asserts POINTER identity, not string equality: string equality would pass even if each
    /// decode allocated a fresh copy.
    #[test]
    fn a_repeated_code_is_interned_not_reallocated() {
        let encoded = |c: &'static str| {
            let mut e = entry_with(Vec::new());
            e.code = Some(c);
            e.encode_for_cache()
        };
        let same = encoded("avoidable-copy");
        let other = encoded("lost-write");
        let a = DiagEntry::decode_from_cache(&same).expect("decode a");
        let b = DiagEntry::decode_from_cache(&same).expect("decode b");
        let c = DiagEntry::decode_from_cache(&other).expect("decode c");
        let (pa, pb, pc) = (a.code.expect("a"), b.code.expect("b"), c.code.expect("c"));
        assert_eq!(pa, "avoidable-copy");
        assert!(
            std::ptr::eq(pa, pb),
            "the same code decoded twice must reuse one allocation"
        );
        assert!(!std::ptr::eq(pa, pc), "distinct codes stay distinct");
    }

    /// An entry with NO fixes still round-trips, and must not gain one — the pointer counts
    /// entries that carry a fix, so a phantom would over-report just as a lost one
    /// under-reports.
    #[test]
    fn an_entry_without_fixes_gains_none() {
        let original = entry_with(Vec::new());
        let back = DiagEntry::decode_from_cache(&original.encode_for_cache()).expect("decode");
        assert!(back.fixes.is_empty(), "no fixes in, no fixes out");
        assert_same(&back, &original);
    }

    /// A fix's text is author prose and can hold the field and record separators the encoder
    /// uses.  Escaping is what keeps a title with a tab or a newline in it from being read as
    /// three more fields — which would silently truncate the tail of the group.
    #[test]
    fn a_fix_whose_prose_holds_the_separators_survives() {
        let original = entry_with(vec![Fix {
            kind: FixKind::Conditional,
            title: "write\tit\nin place".to_string(),
            condition: Some("a\\b\tc".to_string()),
            edit: Some(Edit {
                line: 3,
                col: 1,
                len: 0,
                text: "x = [\n  1,\n]".to_string(),
            }),
            concept: "build-in-place",
            concept_ref: "@F3",
        }]);
        let back = DiagEntry::decode_from_cache(&original.encode_for_cache()).expect("decode");
        assert_same(&back, &original);
    }

    /// A manifest written by an OLDER binary has no fix groups.  It must decode to an entry
    /// with none rather than to a miss: the build signature already invalidates across a
    /// rebuild, and a decoder that faulted here would turn a format addition into a hard
    /// failure.
    #[test]
    fn a_line_with_no_fix_groups_still_decodes() {
        let line = "W\t8\t22\tnever-read\t/tmp/x.loft\t_\tVariable i is never read";
        let back = DiagEntry::decode_from_cache(line).expect("an entry with no fix groups");
        assert!(back.fixes.is_empty(), "{:?}", back.fixes);
        assert_eq!(back.line, 8);
        assert_eq!(back.message, "Variable i is never read");
    }
}
