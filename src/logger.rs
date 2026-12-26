// Copyright (c) 2024-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I76 — Logger runtime

//! Runtime logging framework for loft / loft programs.
//!
//! Distinct from `log_config.rs` (the compile/test trace framework):
//! this module handles structured, file-based output from running loft code.

#![allow(dead_code)]

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasherDefault, DefaultHasher};
#[cfg(not(feature = "wasm"))]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
#[cfg(not(feature = "wasm"))]
use std::sync::atomic::Ordering::Acquire;
use std::sync::atomic::Ordering::{AcqRel, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};
use std::time::{Duration, Instant, SystemTime};

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// Log severity level.  Levels are ordered: Info < Warn < Error < Fatal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warn,
    Error,
    Fatal,
}

impl Severity {
    /// The severity a compiled program or library names by number.
    #[must_use]
    pub fn from_nr(nr: i64) -> Severity {
        match nr {
            0 => Severity::Info,
            1 => Severity::Warn,
            2 => Severity::Error,
            _ => Severity::Fatal,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "INFO ",
            Severity::Warn => "WARN ",
            Severity::Error => "ERROR",
            Severity::Fatal => "FATAL",
        }
    }

    fn from_str(s: &str) -> Option<Severity> {
        match s.to_ascii_lowercase().as_str() {
            "info" => Some(Severity::Info),
            "warn" | "warning" => Some(Severity::Warn),
            "error" => Some(Severity::Error),
            "fatal" => Some(Severity::Fatal),
            _ => None,
        }
    }
}

/// Runtime logging configuration (parsed from a `.conf` file or built with defaults).
pub struct RuntimeLogConfig {
    pub log_path: PathBuf,
    pub default_level: Severity,
    pub production: bool,
    pub max_size_bytes: u64,
    pub daily_rotation: bool,
    pub max_files: u32,
    pub rate_per_minute: u32,
    pub file_levels: HashMap<String, Severity>,
}

impl Default for RuntimeLogConfig {
    fn default() -> Self {
        RuntimeLogConfig {
            log_path: PathBuf::from("log.txt"),
            default_level: Severity::Warn,
            production: false,
            max_size_bytes: 500 * 1024 * 1024,
            daily_rotation: true,
            max_files: 10,
            rate_per_minute: 5,
            file_levels: HashMap::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Rate limiting
// ---------------------------------------------------------------------------

/// How long a site's count holds (LOGGER.md § Rate Limiting).
const WINDOW: Duration = Duration::from_mins(1);

/// What one site — a source file and line — logged in its window.
#[derive(Clone)]
struct RateEntry {
    window_start: Instant,
    /// Records written, those of the context this one was started from among them.
    count: u32,
    /// How many of `count` were there when this context started: they are its starter's.
    before: u32,
    suppressed: u32,
    /// The severity of the last record, for a notice no record of the site gives rise to.
    sev: Severity,
}

/// The sites a context counted.  The hasher's keys are fixed: the default ones come from a
/// thread-local of the standard library, asked at every worker's start.
type Sites = HashMap<(String, u32), RateEntry, BuildHasherDefault<DefaultHasher>>;

/// One context's half of the logger: what each site logged from it, and its own handle on the
/// log file.  A field of the context's `Stores`, so no two threads reach one.
///
/// A worker starts with a copy of its starter's counts ([`LogContext::for_worker`]) and hands
/// its own back at the join ([`LogContext::join`]): the limit is per site and per thread while
/// threads run side by side, and per site after the join.
#[derive(Default)]
pub struct LogContext {
    rates: Sites,
    /// The open log, with the generation of the file it was opened in ([`Logger`]).
    file: Option<(u64, File)>,
}

impl LogContext {
    /// The context a worker of this one starts with: its counts that still hold.
    #[must_use]
    pub fn for_worker(&self) -> LogContext {
        let mut rates = Sites::default();
        if !self.rates.is_empty() {
            let now = Instant::now();
            for (site, e) in &self.rates {
                if now.duration_since(e.window_start) <= WINDOW {
                    let copy = RateEntry {
                        before: e.count,
                        suppressed: 0,
                        ..e.clone()
                    };
                    rates.insert(site.clone(), copy);
                }
            }
        }
        LogContext { rates, file: None }
    }

    /// Take what a worker of this context logged, after the join.
    pub fn join(&mut self, worker: LogContext, logger: Option<&Logger>) {
        for (site, w) in worker.rates {
            let Some(e) = self.rates.get_mut(&site) else {
                self.rates.insert(site, w);
                continue;
            };
            let added = w.count - w.before;
            if w.window_start > e.window_start + WINDOW {
                // The window counted here is over, and the worker opened the next.
                let over = std::mem::replace(e, w);
                if over.suppressed > 0
                    && let Some(lg) = logger
                {
                    lg.notice(self, &site, over.sev, over.suppressed);
                }
                continue;
            }
            if e.window_start <= w.window_start + WINDOW {
                e.count = e.count.saturating_add(added);
                e.window_start = e.window_start.max(w.window_start);
            }
            e.suppressed = e.suppressed.saturating_add(w.suppressed);
        }
    }
}

// ---------------------------------------------------------------------------
// Logger
// ---------------------------------------------------------------------------

/// The settings of one reading of the config: complete before any thread sees them, and never
/// changed.  A changed config is a new value after this one, found through `next`; the earlier
/// ones stay as long as the logger, one per edit of the file.
struct Settings {
    config: RuntimeLogConfig,
    config_mtime: Option<SystemTime>,
    next: OnceLock<Box<Settings>>,
}

/// The run's logger, shared by every thread through an `Arc`, without a lock: its settings are
/// values that never change, the rest are atomics.  What a thread counts and the handle it
/// writes through are its own ([`LogContext`]).
///
/// The log is opened for appending by each context that writes, and a record is one write, so
/// records of two threads never mix.  A rotation renames the file and raises `generation`; a
/// context opens the log again when it sees a generation its handle is not of.
pub struct Logger {
    first: Settings,
    config_path: Option<PathBuf>,
    /// `--production`, which holds whatever the config says, a changed one too.
    force_production: bool,
    /// Writes no file ([`Logger::production`]).
    no_file: bool,
    /// When the config was last looked at ([`crate::platform::coarse_seconds`]).
    checked_s: AtomicU64,
    /// Bytes in the log file.
    size: AtomicU64,
    /// The UTC day the log file is of, as `year * 10000 + month * 100 + day`; 0 for none yet.
    day: AtomicU32,
    /// One thread rotates; the others go on writing through the handle they have.
    turning: AtomicBool,
    generation: AtomicU64,
    /// The last write stopped in the middle of a record.
    torn: AtomicBool,
    /// What a record's source path is shown RELATIVE to: the project root when the program
    /// is in one, else the main file's own directory.  `None` leaves paths as they arrive.
    ///
    /// A log record is not a diagnostic.  A diagnostic is read by the author on the machine
    /// that produced it, where an absolute path is the useful thing; a log is shipped off
    /// that machine and read by someone else, for whom `/home/<user>/…` on every line is
    /// noise, is long enough to bury the message, and discloses the build account
    /// (loft#1264).  So the relativising happens HERE and diagnostics are left alone.
    source_base: Option<PathBuf>,
}

impl Logger {
    /// Create a logger from an already-built `RuntimeLogConfig`.
    #[must_use]
    pub fn new(config: RuntimeLogConfig, config_path: Option<PathBuf>) -> Self {
        let config_mtime = config_path.as_deref().and_then(modified);
        let logger = Self::build(config, config_path, config_mtime, false);
        // The log is there from the start, also of a run that never logs.
        let _ = logger.open(logger.config());
        logger.note_file(logger.config());
        logger
    }

    /// Build a production-mode logger that suppresses panics (assert/panic set `had_fatal`
    /// instead of aborting).  Does not write to any log file.
    #[must_use]
    pub fn production() -> Self {
        let config = RuntimeLogConfig {
            production: true,
            ..RuntimeLogConfig::default()
        };
        Self::build(config, None, None, true)
    }

    fn build(
        config: RuntimeLogConfig,
        config_path: Option<PathBuf>,
        config_mtime: Option<SystemTime>,
        no_file: bool,
    ) -> Self {
        Logger {
            first: Settings {
                config,
                config_mtime,
                next: OnceLock::new(),
            },
            config_path,
            force_production: false,
            no_file,
            checked_s: AtomicU64::new(crate::platform::coarse_seconds()),
            size: AtomicU64::new(0),
            day: AtomicU32::new(0),
            turning: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            torn: AtomicBool::new(false),
            source_base: None,
        }
    }

    /// The logger of a `--production` run.
    #[must_use]
    pub fn forced_production(mut self) -> Self {
        self.force_production = true;
        self
    }

    fn settings(&self) -> &Settings {
        let mut s = &self.first;
        while let Some(next) = s.next.get() {
            s = next;
        }
        s
    }

    /// The settings in force.
    #[must_use]
    pub fn config(&self) -> &RuntimeLogConfig {
        &self.settings().config
    }

    /// Whether a failed check or a panic is logged and the program goes on (@C66).
    #[must_use]
    pub fn is_production(&self) -> bool {
        self.force_production || self.config().production
    }

    /// Where to look for the log config — the ONE answer both backends use.
    ///
    /// `explicit` is `--log-conf` under the interpreter and `LOFT_LOG_CONF` inside a
    /// compiled binary: a `--native` program is a separate process that never sees the
    /// driver's flags, so an env var is the only way to redirect a shipped binary's
    /// logging. Otherwise the search is the same on both: `.loft/log.conf` beside the
    /// program, else `log.conf` beside it.
    ///
    /// Shared deliberately. The two backends resolving this differently is precisely how
    /// `--native` came to log nothing at all: it had no logger, so every `log_info` /
    /// `log_warn` / `log_error` / `log_fatal` was silently dropped on the DEFAULT backend
    /// while `--interpret` wrote them.
    #[must_use]
    pub fn resolve_config_path(explicit: Option<&str>, main_loft_file: &str) -> PathBuf {
        if let Some(p) = explicit {
            return PathBuf::from(p);
        }
        let dir = Path::new(main_loft_file)
            .parent()
            .unwrap_or_else(|| Path::new("."));
        let loft_conf = dir.join(".loft").join("log.conf");
        if crate::file_access::exists(&loft_conf) {
            loft_conf
        } else {
            dir.join("log.conf")
        }
    }

    /// Build a `Logger` from a config file path (or defaults if the file doesn't exist).
    ///
    /// `main_loft_file` determines the default log directory.
    #[must_use]
    pub fn from_config_file(path: &Path, main_loft_file: &str) -> Self {
        let default_log_dir = Path::new(main_loft_file)
            .parent()
            .unwrap_or(Path::new("."))
            .to_path_buf();
        let default_log_path = default_log_dir.join(".loft").join("log.txt");

        let config = if crate::file_access::exists(path) {
            if let Ok(content) = crate::file_access::read_to_string(path) {
                let conf_dir = path.parent().unwrap_or(Path::new("."));
                parse_config_str(&content, conf_dir)
            } else {
                RuntimeLogConfig {
                    log_path: default_log_path,
                    ..Default::default()
                }
            }
        } else {
            RuntimeLogConfig {
                log_path: default_log_path,
                ..Default::default()
            }
        };

        let config_path = if crate::file_access::exists(path) {
            Some(path.to_path_buf())
        } else {
            None
        };
        let mut logger = Logger::new(config, config_path);
        logger.source_base = source_base_for(main_loft_file);
        logger
    }

    /// Render a loft source path the way a log record shows it: relative to the project
    /// root, or to the main file's directory when there is no manifest.
    ///
    /// Unchanged when nothing to strip applies — a stdlib file, a library from elsewhere,
    /// or a path already relative. An absolute path is still better than a wrong one.
    ///
    /// The separator is always `/`, on every platform, via [`crate::file_access`]. A record
    /// is shipped OFF the machine that wrote it, so the host's separator is not part of what
    /// the file is called; and the `[levels]` keys this value is matched against are written
    /// `sub/` in a config file that is checked in and shared, so a host-specific spelling
    /// matched nothing there and the record named a file no reader could search for.
    fn display_path(&self, loft_file: &str) -> String {
        let relative = match self.source_base.as_ref().and_then(|base| base.to_str()) {
            Some(base) => loft_file
                .strip_prefix(base)
                .map_or(loft_file, |rest| rest.trim_start_matches(['/', '\\'])),
            None => loft_file,
        };
        crate::file_access::portable_str(relative)
    }

    /// `@FR-R-QuietLog` — would [`Self::log`] write a record of `sev` from `loft_file`?  The
    /// level filter alone: a record it passes is written, or counted by the rate limit.
    #[must_use]
    pub fn enabled(&self, sev: Severity, loft_file: &str) -> bool {
        // The reload the call itself makes (`@FR-R-QuietLog`): below the level the call is not
        // made, and a config that lowers the level would never be read.
        self.check_reload();
        let config = self.config();
        if config.file_levels.is_empty() {
            return sev >= config.default_level;
        }
        sev >= effective_level(config, &self.display_path(loft_file))
    }

    /// Write a log record.  Applies rate limiting and level filtering.
    pub fn log(&self, at: &mut LogContext, sev: Severity, loft_file: &str, line: u32, msg: &str) {
        let now = Instant::now();
        self.check_reload();
        let config = self.config();
        // With no per-file level the level is the default one, so a record below it is
        // dropped before the displayed path — which only the per-file match and the record
        // read — is built (`effective_level` answers the same).
        if config.file_levels.is_empty() && sev < config.default_level {
            return;
        }
        // Relativised ONCE, here, because three things downstream have to agree about what
        // this file is called: the `[levels]` override match, the rate-limit key, and the
        // record itself.  While the record carried an absolute path, a `[levels]` prefix
        // key such as `src/` could not match ANY file and the feature the generated config
        // documents had no working spelling (loft#1264).
        let site = (self.display_path(loft_file), line);
        if sev < effective_level(config, &site.0) {
            return;
        }
        if config.rate_per_minute > 0 && !self.admit(at, now, config.rate_per_minute, sev, &site) {
            return;
        }
        self.record(at, config, sev, &site, msg);
    }

    /// Write a record that carries a limit of its own: the level filter holds, the rate limit
    /// does not, and nothing is counted.  For a report raised where no context is at hand.
    pub fn log_unlimited(&self, sev: Severity, msg: &str) {
        let config = self.config();
        if sev >= effective_level(config, "") {
            let mut at = LogContext::default();
            self.record(&mut at, config, sev, &(String::new(), 0), msg);
        }
    }

    /// Count a record of `site`; whether it may be written.
    fn admit(
        &self,
        at: &mut LogContext,
        now: Instant,
        rate: u32,
        sev: Severity,
        site: &(String, u32),
    ) -> bool {
        if let Some(e) = at.rates.get_mut(site) {
            e.sev = sev;
            if now.duration_since(e.window_start) <= WINDOW {
                if e.count >= rate {
                    e.suppressed = e.suppressed.saturating_add(1);
                    return false;
                }
                e.count += 1;
                return true;
            }
            let suppressed = std::mem::take(&mut e.suppressed);
            e.window_start = now;
            e.count = 1;
            e.before = 0;
            if suppressed > 0 {
                self.notice(at, site, sev, suppressed);
            }
            return true;
        }
        if at.rates.len() == at.rates.capacity() {
            self.sweep(at, now);
        }
        let first = RateEntry {
            window_start: now,
            count: 1,
            before: 0,
            suppressed: 0,
            sev,
        };
        at.rates.insert(site.clone(), first);
        true
    }

    /// Drop the sites whose window is over, so that a run which logs from ever new places keeps
    /// no more of them than one window saw.
    fn sweep(&self, at: &mut LogContext, now: Instant) {
        let mut owed = Vec::new();
        at.rates.retain(|site, e| {
            let holds = now.duration_since(e.window_start) <= WINDOW;
            if !holds && e.suppressed > 0 {
                owed.push((site.clone(), e.sev, e.suppressed));
            }
            holds
        });
        for (site, sev, suppressed) in owed {
            self.notice(at, &site, sev, suppressed);
        }
    }

    /// The line that stands for the records a site's limit held back.
    fn notice(&self, at: &mut LogContext, site: &(String, u32), sev: Severity, suppressed: u32) {
        let ts = utc_timestamp();
        let (file, line) = site;
        let text = format!(
            "{ts} {}  {file}:{line}  [suppressed {suppressed} identical messages in the last 60s]\n",
            sev.as_str()
        );
        self.write(at, self.config(), text);
    }

    fn record(
        &self,
        at: &mut LogContext,
        config: &RuntimeLogConfig,
        sev: Severity,
        site: &(String, u32),
        msg: &str,
    ) {
        let today = today_number();
        if self.rotation_due(config, today) {
            self.rotate(config, today);
        }
        if !config.daily_rotation {
            self.day.store(today, Relaxed);
        }
        let ts = utc_timestamp();
        let (file, line) = site;
        let text = format!("{ts} {}  {file}:{line}  {msg}\n", sev.as_str());
        self.write(at, config, text);
    }

    /// Log a typed runtime event (`RuntimeError`) at the severity prescribed by
    /// the kind table (see DESIGN_DECISIONS § @C66).  Single-line message shape:
    /// `[<kind_label>] <kind.describe()>` — the label is a stable
    /// machine-readable identifier for grepping log files; `describe()` gives
    /// the human-readable detail with any structured-field values (idx, len,
    /// message, etc.) inline.  Routes through `Logger::log` so rate-limiting +
    /// level filtering + rotation all apply uniformly.
    ///
    /// Used by `State::raise` in production mode (when
    /// `config.production == true`) to surface the runtime event to
    /// operators without halting the program.  In development mode the
    /// caller (`State::raise` else-branch) uses `render_entry_pretty`
    /// instead for the multi-line halt + caret display.
    pub fn log_runtime_kind(
        &self,
        at: &mut LogContext,
        kind: &crate::runtime_error::RuntimeErrorKind,
        position: Option<&crate::lexer::Position>,
    ) {
        use crate::runtime_error::RuntimeErrorKind as Rk;
        let severity = match kind {
            // A relayed fault halted the library it fired in, whatever kind it
            // started as — only halting faults cross a placement boundary.
            k if k.is_fatal() => Severity::Fatal,
            // `is_fatal` names these; listed again only because a guarded arm does not count
            // towards the match being exhaustive.
            Rk::UserPanic { .. }
            | Rk::StackOverflow
            | Rk::Relayed { .. }
            | Rk::StoreFreedTwice { .. }
            | Rk::ValueReleasedTwice { .. } => Severity::Fatal,
            // An `exit(code)` is the program's own verdict, never a fault; it reaches a log
            // only through a host that logs every halt, and then as information.
            Rk::Exit { .. } => Severity::Info,
            // A write to a locked store reaches the log only in production, where it is
            // discarded and the run continues (@FR-H-WriteLocked, @C80).
            Rk::AssertionFailed { .. } | Rk::WriteToLockedStore { .. } => Severity::Error,
            Rk::DivideByZero
            | Rk::IndexOutOfBounds { .. }
            | Rk::NegativeIndex { .. }
            | Rk::ShiftOutOfRange
            | Rk::CastOutOfRange
            | Rk::RangeDefaulted { .. }
            | Rk::WriteDropped => Severity::Warn,
        };
        let label = kind.label();
        let detail = kind.describe();
        let msg = format!("[{label}] {detail}");
        let (file, line) =
            position.map_or_else(|| (String::new(), 0), |p| (p.file.to_string(), p.line));
        self.log(at, severity, &file, line, &msg);
    }

    /// Look, at most every five seconds, whether the config file changed, and read it again if
    /// it did.  One thread looks; the others go on with the settings they have.
    #[inline]
    pub fn check_reload(&self) {
        if self.config_path.is_none() {
            return;
        }
        let now = crate::platform::coarse_seconds();
        let last = self.checked_s.load(Relaxed);
        if now.saturating_sub(last) >= 5 {
            self.look_at_config(last, now);
        }
    }

    #[cold]
    fn look_at_config(&self, last: u64, now: u64) {
        let first = self
            .checked_s
            .compare_exchange(last, now, AcqRel, Relaxed)
            .is_ok();
        if first && let Some(path) = &self.config_path {
            self.reload(path);
        }
    }

    fn reload(&self, path: &Path) {
        let current = self.settings();
        let config_mtime = modified(path);
        if config_mtime == current.config_mtime {
            return;
        }
        let Ok(content) = crate::file_access::read_to_string(path) else {
            return;
        };
        let config = parse_config_str(&content, path.parent().unwrap_or(Path::new(".")));
        let moved = config.log_path != current.config.log_path;
        let next = Settings {
            config,
            config_mtime,
            next: OnceLock::new(),
        };
        if current.next.set(Box::new(next)).is_ok() && moved {
            self.note_file(self.config());
            self.generation.fetch_add(1, Release);
        }
    }

    // -----------------------------------------------------------------------
    // Private helpers
    // -----------------------------------------------------------------------

    #[cfg(feature = "wasm")]
    #[allow(clippy::unused_self, clippy::needless_pass_by_value)]
    fn write(&self, _at: &mut LogContext, _config: &RuntimeLogConfig, text: String) {
        crate::wasm::host_log_write(&text);
    }

    /// Write one record in one write, through this context's own handle.
    #[cfg(not(feature = "wasm"))]
    fn write(&self, at: &mut LogContext, config: &RuntimeLogConfig, mut text: String) {
        // Read before the file is opened: a rotation in between leaves an old generation
        // beside a new file, and the next record opens it once more.
        let generation = self.generation.load(Acquire);
        if at.file.as_ref().is_none_or(|(g, _)| *g != generation) {
            at.file = self.open(config).map(|f| (generation, f));
        }
        let Some((_, file)) = &mut at.file else {
            return;
        };
        // A record cut short must not have the next one for its tail.
        if self.torn.load(Relaxed) && self.torn.swap(false, Relaxed) {
            text.insert(0, '\n');
        }
        let written = loop {
            match file.write(text.as_bytes()) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                other => break other.unwrap_or(0),
            }
        };
        if written > 0 && written < text.len() {
            self.torn.store(true, Relaxed);
        }
        self.size.fetch_add(written as u64, Relaxed);
    }

    fn open(&self, config: &RuntimeLogConfig) -> Option<File> {
        if self.no_file {
            return None;
        }
        if let Some(parent) = config.log_path.parent() {
            let _ = crate::file_access::create_dir_all(parent);
        }
        crate::file_access::open_with(
            &config.log_path,
            OpenOptions::new().create(true).append(true),
        )
        .ok()
    }

    /// Take the size of the log as it now is, and today as its day.
    fn note_file(&self, config: &RuntimeLogConfig) {
        let size = crate::file_access::metadata(&config.log_path).map_or(0, |m| m.len());
        self.size.store(size, Relaxed);
        self.day.store(today_number(), Relaxed);
    }

    fn rotation_due(&self, config: &RuntimeLogConfig, today: u32) -> bool {
        let day = self.day.load(Relaxed);
        (config.daily_rotation && day != 0 && day != today)
            || (config.max_size_bytes > 0 && self.size.load(Relaxed) >= config.max_size_bytes)
    }

    fn rotate(&self, config: &RuntimeLogConfig, today: u32) {
        if self.no_file || self.turning.swap(true, AcqRel) {
            return;
        }
        // Asked again: another thread may have rotated since this one saw it was due.
        if self.rotation_due(config, today) {
            archive(config);
            self.note_file(config);
            self.generation.fetch_add(1, Release);
        }
        self.turning.store(false, Release);
    }
}

fn effective_level(config: &RuntimeLogConfig, loft_file: &str) -> Severity {
    // Check per-file overrides: exact basename match or path prefix
    let name = crate::file_access::file_name(loft_file);
    let basename = name.as_deref().unwrap_or(loft_file);

    if let Some(&sev) = config.file_levels.get(basename) {
        return sev;
    }
    // Path prefix check (keys ending in "/")
    for (pattern, &sev) in &config.file_levels {
        if pattern.ends_with('/') && loft_file.starts_with(pattern.as_str()) {
            return sev;
        }
    }
    config.default_level
}

/// Move the log and its archives up one: the oldest goes, `log.1` becomes `log.2`, the log
/// itself `log.1`.
fn archive(config: &RuntimeLogConfig) {
    let path = &config.log_path;
    let stem = crate::file_access::file_stem(path).unwrap_or_else(|| "log".to_string());
    let ext = crate::file_access::extension(path)
        .map(|s| format!(".{s}"))
        .unwrap_or_default();
    let dir = path.parent().unwrap_or(Path::new("."));
    let max = config.max_files;
    if max > 0 {
        let oldest = dir.join(format!(
            "{stem}.{}.{}",
            max - 1,
            ext.trim_start_matches('.')
        ));
        let _ = crate::file_access::remove_file(&oldest);
    }
    if max > 1 {
        for i in (1..max - 1).rev() {
            let src = dir.join(format!("{stem}.{i}{ext}"));
            let dst = dir.join(format!("{stem}.{}{ext}", i + 1));
            let _ = crate::file_access::rename(&src, &dst);
        }
    }
    let _ = crate::file_access::rename(path, dir.join(format!("{stem}.1{ext}")));
}

fn modified(path: &Path) -> Option<SystemTime> {
    crate::file_access::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
}

/// Today's UTC date as `year * 10000 + month * 100 + day`.
fn today_number() -> u32 {
    let (y, m, d) = today_ymd();
    y * 10000 + m * 100 + d
}

// ---------------------------------------------------------------------------
// Config parsing
// ---------------------------------------------------------------------------

/// What log records show a source path relative to, for a program whose entry is
/// `main_loft_file`.
///
/// The project root when there is a manifest above the entry — which is what
/// LOGGER.md's "relative to project root" has always claimed — and otherwise the entry's
/// own directory, which is the only meaningful answer for a bare script.  `None` when
/// neither can be determined, and then paths are left exactly as they arrive.
fn source_base_for(main_loft_file: &str) -> Option<PathBuf> {
    if main_loft_file.is_empty() {
        return None;
    }
    if let Some(root) = crate::resolution_scope::project_root(main_loft_file) {
        return Some(root);
    }
    let dir = Path::new(main_loft_file).parent()?;
    if dir.as_os_str().is_empty() {
        return None;
    }
    // Canonicalised, in the plain spelling a record's absolute path carries, so the strip
    // matches; a path that cannot be canonicalised is used as-is rather than dropped.
    Some(crate::file_access::plain_canonical(dir))
}

fn parse_config_str(content: &str, conf_dir: &Path) -> RuntimeLogConfig {
    let mut config = RuntimeLogConfig::default();
    let mut section = String::new();
    let mut log_path_set = false;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        if let Some(eq) = line.find('=') {
            // Strip surrounding quotes on both key and value: `[levels]` keys can
            // be quoted filenames (`"app.loft" = info`), which must match the bare
            // basename at lookup time.
            let key = line[..eq].trim().trim_matches('"');
            let value = line[eq + 1..].trim().trim_matches('"');
            match (section.as_str(), key) {
                ("log", "file") => {
                    let p = Path::new(value);
                    config.log_path = if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        conf_dir.join(p)
                    };
                    log_path_set = true;
                }
                ("log", "level") => {
                    if let Some(sev) = Severity::from_str(value) {
                        config.default_level = sev;
                    }
                }
                ("log", "production") => {
                    config.production = value.eq_ignore_ascii_case("true") || value == "1";
                }
                ("rotation", "max_size_mb") => {
                    if let Ok(mb) = value.parse::<u64>() {
                        config.max_size_bytes = mb * 1024 * 1024;
                    }
                }
                ("rotation", "daily") => {
                    config.daily_rotation = value.eq_ignore_ascii_case("true") || value == "1";
                }
                ("rotation", "max_files") => {
                    if let Ok(n) = value.parse::<u32>() {
                        config.max_files = n;
                    }
                }
                ("rate_limit", "per_site") => {
                    if let Ok(n) = value.parse::<u32>() {
                        config.rate_per_minute = n;
                    }
                }
                ("levels", _) => {
                    if let Some(sev) = Severity::from_str(value) {
                        config.file_levels.insert(key.to_string(), sev);
                    }
                }
                _ => {}
            }
        }
    }

    if !log_path_set {
        // Keep default relative path unchanged (will be set by caller if needed)
    }
    config
}

// ---------------------------------------------------------------------------
// Config template
// ---------------------------------------------------------------------------

/// Returns the documented default config template as a static string.
#[must_use]
pub fn generate_config() -> &'static str {
    r#"# Lavition runtime log configuration
# Generated by: loft --generate-log-config
#
# Hot-reload: changes are picked up within ~5 seconds without restart.
# All paths are relative to the directory containing this config file
# unless they start with / or ~ (absolute/home).

[log]

# Path to the log file.
# Relative to the directory of the main .loft file.
# Default: log.txt
file = log.txt

# Minimum severity to write.
# Choices: info | warn | error | fatal
# Records below this level are silently discarded.
# Default: warn
level = warn

# Production mode: when true, panic() becomes a fatal log entry and
# assert() becomes an error log entry.  The program continues running
# instead of aborting.
# Default: false
production = false

[rotation]

# Maximum size of a single log file in megabytes before rotation.
# Set to 0 to disable size-based rotation.
# Default: 500
max_size_mb = 500

# Rotate at midnight UTC even if the size limit has not been reached.
# Default: true
daily = true

# Maximum total number of log files to keep (current + archived).
# Oldest files beyond this count are deleted during rotation.
# Default: 10
max_files = 10

[rate_limit]

# Maximum messages allowed from the same source location (file + line)
# within a 60-second sliding window.  Further messages from that site
# are suppressed; a suppression notice is emitted when the window resets.
# Set to 0 to disable rate limiting.
# Default: 5
per_site = 5

[levels]

# Per-file severity overrides.  The key is the loft source file name
# (basename only, e.g. "score.loft") or a path prefix ending in "/".
# Both are matched against the path as the log record shows it: relative
# to the project root, or to the main file's directory if there is no
# loft.toml.  A prefix therefore only addresses files inside a project.
# The value overrides the global [log] level for that file.
#
# Examples:
#   "debug_tool.loft" = info
#   "src/"            = error
"#
}

// ---------------------------------------------------------------------------
// Timestamp helpers (no external crates)
// ---------------------------------------------------------------------------

/// Format `SystemTime::now()` as an ISO 8601 UTC timestamp with millisecond precision
/// (`"YYYY-MM-DDTHH:MM:SS.mmmZ"`).
fn utc_timestamp() -> String {
    let now = SystemTime::now();
    let since_epoch = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO);
    let total_secs = since_epoch.as_secs();
    let millis = since_epoch.subsec_millis();

    let (y, m, d) = days_to_ymd(total_secs / 86400);
    let rem = total_secs % 86400;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Return today's UTC date as `(year, month, day)`.
fn today_ymd() -> (u32, u32, u32) {
    let since_epoch = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO);
    days_to_ymd(since_epoch.as_secs() / 86400)
}

/// Convert a count of days since the Unix epoch (1 Jan 1970) to `(year, month, day)`.
/// Exposed `pub(crate)` so `src/native.rs::n_ymd_days_ago` can reuse it without
/// duplicating the Howard Hinnant algorithm.
///
/// Algorithm from Howard Hinnant: <https://howardhinnant.github.io/date_algorithms.html>
#[allow(clippy::many_single_char_names)] // Standard mathematical variable names from the algorithm
pub(crate) fn days_to_ymd(z: u64) -> (u32, u32, u32) {
    // Shift epoch from 1 Jan 1970 to 1 Mar 0000.
    let z = z as i64 + 719_468;
    let era: i64 = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // day of era [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // year of era [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // day of year [0, 365]
    let mp = (5 * doy + 2) / 153; // month of year [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // day [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // month [1, 12]
    let y = if m <= 2 { y + 1 } else { y };
    (y as u32, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Position;
    use crate::runtime_error::RuntimeErrorKind;

    fn tmp_logger() -> Logger {
        let tmp = std::env::temp_dir().join(format!(
            "loft_logger_{}_{}.log",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config = RuntimeLogConfig {
            log_path: tmp,
            default_level: Severity::Info,
            rate_per_minute: 0, // disable rate limit for these tests
            ..Default::default()
        };
        Logger::new(config, None)
    }

    fn pos(file: &str, line: u32) -> Position {
        Position {
            file: crate::lexer::intern_file(file),
            line,
            pos: 1,
        }
    }

    fn read_log(logger: &Logger) -> String {
        crate::file_access::read_to_string(&logger.config().log_path).unwrap_or_default()
    }

    fn drop_log(logger: Logger) {
        let path = logger.config().log_path.clone();
        drop(logger);
        let _ = crate::file_access::remove_file(&path);
    }

    #[test]
    fn runtime_kind_user_panic_logs_at_fatal() {
        let lg = tmp_logger();
        let kind = RuntimeErrorKind::UserPanic {
            message: "boom".into(),
        };
        lg.log_runtime_kind(
            &mut LogContext::default(),
            &kind,
            Some(&pos("game.loft", 7)),
        );
        let out = read_log(&lg);
        assert!(out.contains("FATAL"), "expected FATAL severity in {out:?}");
        assert!(
            out.contains("[user_panic]"),
            "expected kind label tag; got {out:?}"
        );
        assert!(
            out.contains("panic: boom"),
            "expected describe()d detail; got {out:?}"
        );
        assert!(
            out.contains("game.loft:7"),
            "expected source location; got {out:?}"
        );
        drop_log(lg);
    }

    #[test]
    fn runtime_kind_assertion_failed_logs_at_error() {
        let lg = tmp_logger();
        let kind = RuntimeErrorKind::AssertionFailed {
            message: "x == 5".into(),
        };
        lg.log_runtime_kind(
            &mut LogContext::default(),
            &kind,
            Some(&pos("test.loft", 12)),
        );
        let out = read_log(&lg);
        assert!(
            out.contains("ERROR"),
            "expected ERROR severity; got {out:?}"
        );
        assert!(out.contains("[assertion_failed]"));
        drop_log(lg);
    }

    #[test]
    fn runtime_kind_div_by_zero_logs_at_warn() {
        let lg = tmp_logger();
        lg.log_runtime_kind(
            &mut LogContext::default(),
            &RuntimeErrorKind::DivideByZero,
            Some(&pos("math.loft", 3)),
        );
        let out = read_log(&lg);
        assert!(out.contains("WARN"), "expected WARN severity; got {out:?}");
        assert!(out.contains("[divide_by_zero]"));
        assert!(out.contains("divide by zero"));
        drop_log(lg);
    }

    #[test]
    fn runtime_kind_oob_carries_structured_fields() {
        let lg = tmp_logger();
        lg.log_runtime_kind(
            &mut LogContext::default(),
            &RuntimeErrorKind::IndexOutOfBounds { idx: 5, len: 3 },
            Some(&pos("v.loft", 8)),
        );
        let out = read_log(&lg);
        assert!(out.contains("[index_out_of_bounds]"));
        assert!(
            out.contains("index 5 out of bounds for length 3"),
            "expected idx + len in message; got {out:?}"
        );
        drop_log(lg);
    }

    #[test]
    fn runtime_kind_stack_overflow_is_fatal() {
        let lg = tmp_logger();
        lg.log_runtime_kind(
            &mut LogContext::default(),
            &RuntimeErrorKind::StackOverflow,
            None,
        );
        let out = read_log(&lg);
        assert!(
            out.contains("FATAL"),
            "expected FATAL severity; got {out:?}"
        );
        assert!(out.contains("[stack_overflow]"));
        drop_log(lg);
    }

    #[test]
    fn runtime_kind_without_position_logs_with_empty_file() {
        let lg = tmp_logger();
        lg.log_runtime_kind(
            &mut LogContext::default(),
            &RuntimeErrorKind::DivideByZero,
            None, // no position resolved
        );
        let out = read_log(&lg);
        assert!(out.contains("[divide_by_zero]"));
        // No source file → empty file field renders as `:0`
        assert!(
            out.contains(":0"),
            "expected line:0 when no position; got {out:?}"
        );
        drop_log(lg);
    }

    #[test]
    fn runtime_kind_rate_limit_suppresses_repeats() {
        let mut lg = tmp_logger();
        let mut at = LogContext::default();
        // Override rate limit so the suppression path fires within the test.
        lg.first.config.rate_per_minute = 2;
        for _ in 0..5 {
            lg.log_runtime_kind(
                &mut at,
                &RuntimeErrorKind::DivideByZero,
                Some(&pos("loop.loft", 4)),
            );
        }
        let out = read_log(&lg);
        // Should see only 2 emissions of the divide-by-zero line (the rate cap);
        // the remaining 3 are suppressed.
        let div_lines = out
            .lines()
            .filter(|l| l.contains("[divide_by_zero]"))
            .count();
        assert_eq!(div_lines, 2, "expected rate cap to fire; got {out:?}");
        drop_log(lg);
    }

    /// A logger whose sites may write twice, and a time a window and more ago.
    fn limited() -> (Logger, Instant) {
        let mut lg = tmp_logger();
        lg.first.config.rate_per_minute = 2;
        lg.first.config.daily_rotation = false;
        let past = Instant::now().checked_sub(WINDOW + Duration::from_secs(1));
        (lg, past.expect("the machine runs longer than a window"))
    }

    #[test]
    fn a_table_drops_the_sites_whose_window_is_over() {
        let (lg, past) = limited();
        let mut at = LogContext::default();
        let mut most = 0;
        for line in 0..20_000 {
            lg.log(&mut at, Severity::Warn, "a.loft", line, "m");
            at.rates.values_mut().for_each(|e| e.window_start = past);
            most = most.max(at.rates.capacity());
        }
        assert!(most < 100, "the table grew to {most}");
        drop_log(lg);
    }

    #[test]
    fn a_dropped_site_says_what_it_held_back() {
        let (lg, past) = limited();
        let mut at = LogContext::default();
        for _ in 0..5 {
            lg.log(&mut at, Severity::Error, "a.loft", 1, "m");
        }
        at.rates.values_mut().for_each(|e| e.window_start = past);
        for line in 2..100 {
            lg.log(&mut at, Severity::Warn, "a.loft", line, "m");
        }
        let out = read_log(&lg);
        let notice = "ERROR  a.loft:1  [suppressed 3 identical messages";
        assert_eq!(out.matches(notice).count(), 1, "{out}");
        drop_log(lg);
    }

    #[test]
    fn a_join_adds_only_what_the_worker_logged() {
        let (mut lg, past) = limited();
        lg.first.config.rate_per_minute = 5;
        let mut at = LogContext::default();
        let site = ("a.loft".to_string(), 1);
        for _ in 0..3 {
            lg.log(&mut at, Severity::Warn, "a.loft", 1, "m");
        }
        let mut workers = [at.for_worker(), at.for_worker()];
        for w in &mut workers {
            for _ in 0..4 {
                lg.log(w, Severity::Warn, "a.loft", 1, "m");
            }
        }
        for w in workers {
            at.join(w, Some(&lg));
        }
        // 3 of its own, 2 of each worker, 2 held back in each.
        assert_eq!((at.rates[&site].count, at.rates[&site].suppressed), (7, 4));
        // A site whose window is over is not handed to a worker.
        at.rates.values_mut().for_each(|e| e.window_start = past);
        let mut w = at.for_worker();
        assert!(w.rates.is_empty());
        // The worker opens the next window: the notice of the one before is written at the join.
        lg.log(&mut w, Severity::Warn, "a.loft", 1, "next");
        at.join(w, Some(&lg));
        assert_eq!((at.rates[&site].count, at.rates[&site].suppressed), (1, 0));
        assert!(read_log(&lg).contains("[suppressed 4 identical messages"));
        drop_log(lg);
    }
}
