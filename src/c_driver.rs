// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: a second compiled target, C

//! `--native` through the C backend: the unit `loft::c::emit_program` writes,
//! built by the host's C compiler into a binary cached by content beside the program
//! (`.loft/cache/`, with the same safety checks and atomic publish as the rustc path).

use loft::file_access as fa;
use loft::platform::process::{Program, Spawn};

/// How a C build is compiled: the tiers `--native`, `--native --production`, `--ship` and
/// `--native-debug` name (NATIVE.md § Optimisation tiers).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tier {
    /// A semantics run: a quick compile, every check kept.
    Check,
    /// A shipped binary: fully optimised.
    Release,
    /// A production run (`--production`): fully optimised, and a fault still names the frames
    /// it fired under, since it is logged and the run goes on.
    Production,
    /// Debug info and no optimisation, for a debugger.
    Debug,
}

/// Is the C backend the one `--native` drives?  It is the default; only
/// `LOFT_NATIVE_BACKEND=rust` (or `--native-rust`, which the caller folds in) selects the
/// rustc writer.
pub(crate) fn c_backend_selected() -> bool {
    !rust_backend_selected()
}

/// `LOFT_NATIVE_BACKEND=c`: the C backend asked for by name, not only taken as the default.
pub(crate) fn c_backend_named() -> bool {
    std::env::var("LOFT_NATIVE_BACKEND").is_ok_and(|v| v.eq_ignore_ascii_case("c"))
}

/// `LOFT_NATIVE_BACKEND=rust`: the rustc writer is asked for instead of the C backend, as
/// `--native-rust` asks for it.
pub(crate) fn rust_backend_selected() -> bool {
    std::env::var("LOFT_NATIVE_BACKEND").is_ok_and(|v| v.eq_ignore_ascii_case("rust"))
}

/// The C compiler: `LOFT_CC`, else `CC`, else the host's own (`platform::host_c_compiler`:
/// `cc`, or on Windows without one the MSVC `cl` rustc's own target links with).
pub(crate) fn cc_program() -> String {
    loft::platform::c_unit_compiler()
}

/// A compiler's command line: gcc's (`cc`, `gcc`, `clang`) or MSVC's (`cl`, `clang-cl`), told
/// apart by the compiler's name.  The flags are written once, in gcc's spelling, and
/// [`msvc_args`] renders them for the other.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dialect {
    Gnu,
    Msvc,
}

fn dialect(cc: &str) -> Dialect {
    if loft::platform::c_compiler_is_msvc(cc) {
        Dialect::Msvc
    } else {
        Dialect::Gnu
    }
}

/// gcc-spelled flags as `cl` takes them: the unit's C11 is `/std:c11`; the warning switches
/// become `cl`'s levels; the libraries a gcc link names (`-lm`, `-pthread`, `-ldl`) are the CRT's
/// own there, and a run path has no meaning to a PE binary.
fn msvc_args(gnu: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for f in gnu {
        let mapped = match f.as_str() {
            "-std=c11" => "/std:c11",
            "-w" => "/W0",
            "-Wall" => "/W3",
            "-Werror" => "/WX",
            "-O0" => "/Od",
            "-O1" => "/O1",
            "-O2" | "-O3" => "/O2",
            "-g" => "/Z7",
            "-pthread" | "-ldl" | "-lm" | "-pedantic" => continue,
            other if other.starts_with("-W") => continue,
            other if let Some(def) = other.strip_prefix("-D") => {
                out.push(format!("/D{def}"));
                continue;
            }
            other if let Some(lib) = other.strip_prefix("-l") => {
                out.push(format!("{lib}.lib"));
                continue;
            }
            other => other,
        };
        out.push(mapped.to_string());
    }
    out
}

/// The compiler as a process, with the environment an MSVC `cl` needs outside a developer
/// prompt (`platform::msvc_env`: empty for gcc's dialect, or where the prompt set it).
fn cc_spawn(cc: &str) -> Spawn {
    with_cc_env(cc, Spawn::new(Program::os(cc)))
}

fn with_cc_env(cc: &str, mut s: Spawn) -> Spawn {
    if dialect(cc) == Dialect::Msvc {
        for (k, v) in loft::platform::msvc_env() {
            s.push_env(k, v);
        }
    }
    s
}

/// The compiler flags of one build: the tier's optimisation and call chain, and the store's
/// poison modes when the environment asks for them as the interpreter's switches do.  Every flag is part of
/// the cache key, since each one changes the binary.
fn cc_flags(tier: Tier) -> Vec<String> {
    let mut flags: Vec<String> = vec!["-std=c11".into()];
    match lint() {
        Lint::Off => flags.push("-w".into()),
        Lint::All => flags.extend([
            "-Wall".to_string(),
            "-Wextra".to_string(),
            "-DLOFT_LINT_RUNTIME_UNUSED".to_string(),
        ]),
        on => {
            flags.extend(LINT_WARNINGS.iter().map(|w| (*w).to_string()));
            if on == Lint::Strict {
                flags.push("-Werror".into());
            }
        }
    }
    flags.extend(
        loft::platform::c_thread_link_args()
            .iter()
            .map(|a| (*a).to_string()),
    );
    // A fault in a semantics or a debug build names the frames it fired under, and a runaway
    // recursion stops at the call-depth cap; a shipped binary compiles the frame names away and
    // has no cap (`c::unit_defines` writes none for `--ship`): it recurses as deep as the
    // hardware allows.
    match tier {
        Tier::Check => flags.extend(["-O1".into(), "-DLOFT_CALL_CHAIN".into()]),
        Tier::Release => flags.push("-O3".into()),
        Tier::Production => flags.extend(["-O3".into(), "-DLOFT_CALL_CHAIN".into()]),
        Tier::Debug => flags.extend(["-O0".into(), "-g".into(), "-DLOFT_CALL_CHAIN".into()]),
    }
    if env_on("LOFT_POISON") {
        flags.push("-DLOFT_POISON".into());
    }
    if env_on("LOFT_POISON_CLAIM") {
        flags.push("-DLOFT_POISON_CLAIM".into());
    }
    // `LOFT_STRICT_STORES`: a freed store's slot is never made again and an access through it
    // is reported, and a store live at exit too; either exits 1 (loft_rt.h).
    if env_on("LOFT_STRICT_STORES") {
        flags.push("-DLOFT_STRICT_STORES".into());
    }
    // `LOFT_STORES`, `LOFT_TRACE_DB`, `LOFT_NO_SLOT_REUSE`: the program tells of its stores, or
    // gives no number out twice, and asks its environment which (loft_rt.h `loft_told_ask`).
    // `LOFT_REFREE_FAILS`: one that frees a store twice names both places (`loft_refree_fail`).
    if [
        "LOFT_STORES",
        "LOFT_TRACE_DB",
        "LOFT_NO_SLOT_REUSE",
        "LOFT_REFREE_FAILS",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
    {
        flags.push("-DLOFT_STORE_REPORT".into());
    }
    // `LOFT_TRACE_ASSERTS=<path>`: the program adds the place of each assert it runs to that
    // file (loft_rt.h `loft_assert_ran`), as the interpreter does.
    if std::env::var_os("LOFT_TRACE_ASSERTS").is_some() {
        flags.push("-DLOFT_ASSERT_TRACE".into());
    }
    // `LOFT_DOUBLE_FREE` (any value, as `keys::double_free_audit` reads it): the census of
    // re-frees and of freed slots made again, each naming the sites (loft_rt.h).
    if std::env::var_os("LOFT_DOUBLE_FREE").is_some() {
        flags.push("-DLOFT_DOUBLE_FREE".into());
    }
    // `LOFT_KEYED_VERIFY`: every keyed fast path the C has checked against its general form —
    // the hash one-probe insert, the index's exact descent (loft_hash.h, loft_btree.h).
    if env_on("LOFT_KEYED_VERIFY") {
        flags.push("-DLOFT_KEYED_VERIFY".into());
    }
    // `LOFT_COPY_CHECK`: after every deep copy, each nested collection's length compared with
    // its source's (loft_rt.h `loft_report_copy_mismatches`).
    if env_on("LOFT_COPY_CHECK") {
        flags.push("-DLOFT_COPY_CHECK".into());
    }
    // `LOFT_LEAK_SITES` (any value, as the interpreter reads it): a store left at exit is named
    // by where it was made (loft_rt.h `loft_note_site`, loft_log.h's report).
    if std::env::var_os("LOFT_LEAK_SITES").is_some() {
        flags.push("-DLOFT_LEAK_SITES".into());
    }
    // The allocator's bisect switches (store.rs; loft_store.h), read as `Store` reads them: set
    // and not `0`.  Each turns a policy off in the C as it does in the interpreter.
    for switch in [
        "LOFT_NO_PARK",
        "LOFT_NO_LAZY_FREE",
        "LOFT_NO_TOMBSTONE",
        "LOFT_NO_FREE_FOOTER",
        "LOFT_NO_WILD_BUMP",
        "LOFT_NO_CARVE_IN_PLACE",
        "LOFT_NO_WILDERNESS",
    ] {
        if std::env::var(switch).is_ok_and(|v| v != "0") {
            flags.push(format!("-D{switch}"));
        }
    }
    flags
}

/// `LOFT_C_LINT`: the C a program is written as compiled with the warnings below instead of
/// `-w`, on request — `1` reports them, `strict` makes each one an error, `all` adds the
/// `unused` family.  Never on by default: a user does not read warnings about C they did not
/// write, and a lint of every build is time spent for no reader.  The count over the corpus is
/// held at zero by `scripts/c_lint_census.py` (`make c-lint-census`), because a warning can mean
/// a wrong program.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lint {
    Off,
    Report,
    Strict,
    /// `-Wall -Wextra` whole, the `unused` family included (`scripts/c_lint_census.py --unused`).
    All,
}

fn lint() -> Lint {
    match std::env::var("LOFT_C_LINT").as_deref() {
        Ok("strict") => Lint::Strict,
        Ok("all") => Lint::All,
        Ok("1" | "true" | "report") => Lint::Report,
        _ => Lint::Off,
    }
}

/// The lint's warnings: everything `-Wall -Wextra` reports, the `unused` family included — a
/// local nothing reads can be a lost value.  The written code names nothing it does not use
/// (`src/c/tidy.rs`); the one exception is the runtime's helpers a unit does not call, which a
/// pragma around the runtime keeps out (`LOFT_C_LINT=all` lifts it).
const LINT_WARNINGS: &[&str] = &["-Wall", "-Wextra"];

fn env_on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// A unit this large is compiled by gcc as a link-time-optimised whole whose back end runs on
/// every core (`-flto=auto`): one `cc1` over one unit is otherwise a single thread, which for
/// the loft-written elaborator (63 MB of C) is minutes of one core on a many-core box.
/// Measured on that unit at `-O1`: 382 s → 260 s wall, peak memory 5.1 → 3.4 GB.
const PARALLEL_UNIT_BYTES: usize = 16 << 20;

/// Does `cc` identify as gcc?  clang takes `-flto` too, but its LTO of a single unit runs on
/// one thread, so the parallel build is gcc's only.  Asked once per run.
fn compiler_is_gcc(cc: &str) -> bool {
    static GCC: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *GCC.get_or_init(|| {
        cc_spawn(cc)
            .push_arg("--version")
            .run(b"")
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("Free Software Foundation"))
    })
}

/// Whether the unit `c` is built with gcc's parallel link-time back end (see
/// [`PARALLEL_UNIT_BYTES`]).  The result is the same program; `LOFT_NO_PARALLEL_UNIT=1` keeps
/// the single-threaded compile.
fn parallel_unit(c: &str, cc: &str) -> bool {
    c.len() >= PARALLEL_UNIT_BYTES
        && dialect(cc) == Dialect::Gnu
        && !env_on("LOFT_NO_PARALLEL_UNIT")
        && compiler_is_gcc(cc)
}

/// The files the unit names in its `/* link: <path> */` lines — a `[c] shim` archive, or a
/// shim's sources where this host has no archiver.  The same lines `scripts/c_sweep.py` and
/// `tests/c_emit.rs` read.
pub(crate) fn link_inputs(c: &str) -> Vec<String> {
    c.lines()
        .filter_map(|l| l.strip_prefix("/* link: ")?.strip_suffix(" */"))
        .map(str::to_string)
        .collect()
}

/// The link inputs the unit marks `/* <kind>: <input> */` — `bound` for a library its package
/// ships, `shim-archive` for a `[c] shim`'s archive — each also named on its own link line.
/// The release tier compiles a `[c] shim`'s sources with the unit under link-time
/// optimisation, so a shim's small functions inline into their callers (random `rand`: -45 %
/// against the linked archive): the unit's link inputs and shims with each archive replaced by
/// its sources, `-flto` and the shim's include directory added to `flags`.  A dynamic shipped
/// program opens its shim's library beside it, and `cl` takes no `-flto`: both keep the
/// archive.  `LOFT_NO_SHIM_LTO=1` links the archive in every tier.
fn release_shim_lto(
    c: &str,
    tier: Tier,
    dynamic: bool,
    cc: &str,
    links: Vec<String>,
    shims: std::collections::HashSet<String>,
    flags: &mut Vec<String>,
) -> (Vec<String>, std::collections::HashSet<String>) {
    if tier != Tier::Release
        || dynamic
        || dialect(cc) != Dialect::Gnu
        || shims.is_empty()
        || env_on("LOFT_NO_SHIM_LTO")
    {
        return (links, shims);
    }
    let (links, sources) = shims_as_sources(c, &links, &shims);
    if !sources.is_empty() {
        flags.push("-flto".to_string());
        let inc =
            loft::platform::scratch_dir().join(format!("loft_shim_inc_{}", std::process::id()));
        let paths: Vec<std::path::PathBuf> = sources.iter().map(std::path::PathBuf::from).collect();
        if fa::create_dir_all(&inc).is_ok() && loft::c_shim::put_shim_includes(&inc, &paths).is_ok()
        {
            flags.push("-I".to_string());
            flags.push(inc.to_string_lossy().into_owned());
        }
    }
    (links, sources)
}

/// Is `path` a C source (`.c`, any case)?
fn is_c_source(path: &str) -> bool {
    path.len() > 2
        && path.is_char_boundary(path.len() - 2)
        && path[path.len() - 2..].eq_ignore_ascii_case(".c")
}

/// The unit's link inputs with each `[c] shim` archive in `shims` replaced by the sources the
/// unit names for it (`/* shim-source: */`, the lines after its `/* shim-archive: */`), and
/// those sources: what the release tier compiles with the unit.  An archive whose sources the
/// unit does not name stays linked.
fn shims_as_sources(
    c: &str,
    links: &[String],
    shims: &std::collections::HashSet<String>,
) -> (Vec<String>, std::collections::HashSet<String>) {
    let mut of: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    let mut current: Option<String> = None;
    for l in c.lines() {
        if let Some(a) = l
            .strip_prefix("/* shim-archive: ")
            .and_then(|r| r.strip_suffix(" */"))
        {
            current = Some(a.to_string());
        } else if let Some(src) = l
            .strip_prefix("/* shim-source: ")
            .and_then(|r| r.strip_suffix(" */"))
        {
            if let Some(a) = &current {
                of.entry(a.clone()).or_default().push(src.to_string());
            }
        } else if !l.starts_with("/* link: ") {
            current = None;
        }
    }
    let mut out = Vec::new();
    let mut sources = std::collections::HashSet::new();
    for l in links {
        match of.get(l) {
            Some(srcs) if shims.contains(l) && srcs.iter().all(|s| is_c_source(s)) => {
                for s in srcs {
                    out.push(s.clone());
                    sources.insert(s.clone());
                }
            }
            _ => out.push(l.clone()),
        }
    }
    (out, sources)
}

/// What to tell the author when `cc` refused the unit because a `#c` binding declares a
/// function a system header the unit includes already declares with other types
/// (loft#2603): `int(const char*, …)` where `<string.h>` says `int(const void*, …)`.  The
/// two are one function to the machine, but C refuses two declarations that differ, so the
/// cure is the binding's, not the C backend's: spell the signature as the header does.
///
/// Read from what both gcc and clang print: `<file>:<line>:<col>: error: conflicting types
/// for '<name>'`, where `<line>` of the unit is the binding's `extern` in its wrapper
/// (`n_<loft name>`), then a note whose next quoted source line is the header's declaration.
/// Any other refusal answers `None` and keeps the general report: this one names a cure, so
/// it is given only where the unit's own line shows it is a binding's declaration.
fn binding_clash(c: &str, stderr: &str) -> Option<String> {
    let lines: Vec<&str> = stderr.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.contains("error: conflicting types for "))?;
    let err = lines[at];
    let rest = &err[err.find("conflicting types for ")? + "conflicting types for ".len()..];
    let symbol: String = rest
        .trim_start_matches(['\'', '‘', '"'])
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
        .collect();
    // `<path>:<line>:<col>: error: …`, the path itself possibly holding `:`.
    let head = &err[..err.find(": error: ")?];
    let mut parts = head.rsplitn(3, ':');
    let _col = parts.next()?;
    let line_no: usize = parts.next()?.trim().parse().ok()?;
    if symbol.is_empty() {
        return None;
    }
    // The line is one of the file `cc` compiled: the whole program, or in a split build one
    // unit as `split_build` writes it (the text after its marker line).
    let decl_at = |unit: &[&str]| {
        line_no
            .checked_sub(1)
            .and_then(|i| unit.get(i))
            .is_some_and(|l| {
                let d = l.trim();
                d.starts_with("extern ") && d.contains(&format!("({symbol})("))
            })
    };
    let unit: Vec<&str> = if c.contains(loft::c::SPLIT_UNIT) {
        c.split(loft::c::SPLIT_UNIT)
            .filter_map(|u| {
                u.split_once("*/\n")
                    .map(|(_, body)| body.lines().collect::<Vec<_>>())
            })
            .find(|u| decl_at(u))?
    } else {
        c.lines().collect()
    };
    if !decl_at(&unit) {
        return None;
    }
    let decl = unit[line_no - 1].trim();
    // The wrapper the declaration sits in: `… n_<loft name>(…) {`.
    let binding = unit[..line_no - 1].iter().rev().find_map(|l| {
        let l = l.trim_end();
        if !l.ends_with('{') || l.starts_with(' ') {
            return None;
        }
        let name = l[l.find(" n_")? + 3..].split('(').next()?;
        let name = loft::opt::names::without_file_suffix(name);
        (!name.is_empty()).then(|| name.to_string())
    })?;
    // The header's own line: the first quoted source line after the note.
    let header = lines[at..]
        .iter()
        .skip_while(|l| !l.contains("note: previous declaration"))
        .skip(1)
        .find_map(|l| {
            let (num, text) = l.split_once('|')?;
            num.trim()
                .parse::<usize>()
                .ok()
                .map(|_| text.trim().to_string())
        });
    let declared = decl.trim_start_matches("extern ").trim_end_matches(';');
    let mut msg = format!(
        "the `#c` binding `{binding}` declares `{symbol}` as `{declared}`, but a system \
         header already declares `{symbol}` with other types"
    );
    if let Some(header) = header {
        msg.push_str(&format!(":\n    {header}\n"));
    } else {
        msg.push_str(".\n");
    }
    msg.push_str(
        "C refuses two declarations of one function that differ, even where only a pointer \
         type does.  Spell the binding's `#c` signature with the header's types.",
    );
    Some(msg)
}

/// The text of a unit the compiler reads: the unit without the driver's directive lines
/// (`/* link: */`, `/* shim-archive: */`, `/* shim-source: */`, `/* bound: */` and a shim's
/// heading), which name where this checkout keeps a program's inputs and are never compiled.
/// A unit is keyed by it, so its object, and the C file name the object records, are the same
/// wherever the program is built (REPRODUCIBLE_OUTPUT.md).
fn compiled_text(c: &str) -> String {
    const DIRECTIVES: [&str; 5] = [
        "/* link: ",
        "/* shim-archive: ",
        "/* shim-source: ",
        "/* bound: ",
        "/* `[c] shim` of package ",
    ];
    let mut out = String::with_capacity(c.len());
    for l in c.split_inclusive('\n') {
        if !DIRECTIVES.iter().any(|d| l.starts_with(d)) {
            out.push_str(l);
        }
    }
    out
}

fn marked(c: &str, kind: &str) -> std::collections::HashSet<String> {
    let open = format!("/* {kind}: ");
    c.lines()
        .filter_map(|l| l.strip_prefix(open.as_str())?.strip_suffix(" */"))
        .map(str::to_string)
        .collect()
}

/// Where a built program runs.  `Local`: from the cache, here, linking each library a package
/// ships where it was built.  `Shipped` (`--out`): anywhere it is copied, opening those
/// libraries at start through loft's search order — a `[c] shim` inside the binary,
/// or beside it under `--dynamic`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    Local,
    Shipped { dynamic: bool },
}

/// Where the C source of one build is written: ONE name in a directory of the process's own.
/// The compiler writes the file's name into the executable (its symbol table), so embedding
/// the process id in the filename would make two builds of one program produce different
/// executables.
fn source_place(
    scratch: &std::path::Path,
    pid: u32,
) -> Result<(std::path::PathBuf, std::path::PathBuf), BuildError> {
    let dir = scratch.join(format!("loft_native_c_{pid}"));
    fa::create_dir_all(&dir)
        .map_err(|e| BuildError::Rejected(format!("cannot create {}: {e}", dir.display())))?;
    let src = dir.join("loft_native_c.c");
    Ok((dir, src))
}

/// The content key of one build: the C text, the compiler — the program named and its
/// identity — the flags, and each linked input's size and modification time (an archive is
/// content-addressed by its name already; a raw shim source is not).  The name is keyed beside
/// the identity because a wrapper (`LOFT_CC=verify-cc`, adding `-DLOFT_VERIFY`) reports the
/// banner of the compiler it wraps: keyed by the banner alone, it is served the binary the
/// plain compiler built.
fn build_key(c: &str, cc: &str, flags: &[String], links: &[String]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(c.as_bytes());
    h.update(cc.as_bytes());
    h.update([0]);
    h.update(cc_identity(cc).as_bytes());
    for f in flags {
        h.update(f.as_bytes());
        h.update([0]);
    }
    for l in links {
        h.update(l.as_bytes());
        if let Ok(m) = fa::metadata(l) {
            h.update(m.len().to_le_bytes());
            if let Ok(t) = m.modified()
                && let Ok(d) = t.duration_since(std::time::UNIX_EPOCH)
            {
                h.update(d.as_nanos().to_le_bytes());
            }
        }
    }
    let digest = h.finalize();
    digest[..8].iter().fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// `@C102` — the toolchain a native build would use, for the places a developer looks
/// (`loft --version`, the `loft test` summary): the C compiler's first `--version` line, or why
/// native builds are unavailable when no compiler runs.
pub(crate) fn native_toolchain() -> Result<String, String> {
    let cc = cc_program();
    let msvc = dialect(&cc) == Dialect::Msvc;
    let mut probe = cc_spawn(&cc);
    if !msvc {
        probe.push_arg("--version");
    }
    match probe.run(b"") {
        Ok(o) if msvc || o.status.success() => Ok(cc_identity(&cc)),
        _ => Err(format!(
            "no C compiler (`{cc}` could not be run), so native builds are unavailable; {}",
            loft::platform::c_host_toolchain_cure()
        )),
    }
}

/// The compiler's first `--version` line, or its name when it reports none.  Asked once per
/// process.
pub(crate) fn cc_identity(cc: &str) -> String {
    static IDENTITY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    IDENTITY
        .get_or_init(|| {
            // `cl` takes no `--version`: run bare, it prints its banner on stderr.
            let msvc = dialect(cc) == Dialect::Msvc;
            let mut probe = cc_spawn(cc);
            if !msvc {
                probe.push_arg("--version");
            }
            probe
                .run(b"")
                .ok()
                .filter(|o| msvc || o.status.success())
                .map_or_else(
                    || cc.to_string(),
                    |o| {
                        String::from_utf8_lossy(if msvc { &o.stderr } else { &o.stdout })
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_string()
                    },
                )
        })
        .clone()
}

/// The toolchain a wasm32 build of the C uses, found once per run: the clang, the WASI sysroot,
/// the `wasm-ld` beside a clang whose own directory has none, and the target triple the
/// sysroot's headers answer to.
struct WasmToolchain {
    cc: String,
    sysroot: Option<String>,
    ld: Option<String>,
    triple: &'static str,
    /// Whether a small program linked under `triple`: a clang with no wasm target (Apple's)
    /// or no WASI libc links under neither, and is a toolchain to install, said before the
    /// program's own C is compiled.
    links: bool,
    /// Whether this clang accepts `-mllvm -wasm-use-legacy-eh=false` (LLVM 19 and later).
    /// Older clang releases emit only the pre-standard wasm exception encoding, which
    /// WASI hosts that require the standard encoding reject at run time.
    standard_eh: bool,
    /// Whether this clang's driver takes `--no-wasm-opt` (an older one is refused by it).
    no_wasm_opt: bool,
}

/// The wasm32 C toolchain, from [`loft::platform::wasm_c_toolchain`] (which clang, sysroot and
/// triple a WASI program links under), plus the optional flags this clang takes.
fn wasm_toolchain() -> &'static WasmToolchain {
    static TC: std::sync::OnceLock<WasmToolchain> = std::sync::OnceLock::new();
    TC.get_or_init(|| {
        let found = loft::platform::wasm_c_toolchain();
        let (cc, ld, sysroot) = (found.cc.clone(), found.ld.clone(), found.sysroot.clone());
        let (triple, links) = match found.triple {
            Some(t) => (t, true),
            None => ("wasm32-wasi", false),
        };
        let probe_out = loft::platform::scratch_dir()
            .join(format!("loft_wasm_probe_{}.wasm", std::process::id()));
        // An optional flag is passed only where this clang knows it: a compile of an empty
        // unit with the flag, which an older clang refuses as an unknown argument.
        let takes = |flags: &[&str]| {
            let mut probe = Spawn::new(Program::os(&cc));
            probe.push_arg(format!("--target={triple}"));
            probe.push_args(flags.iter().copied());
            probe
                .push_args(["-c", "-x", "c", "-", "-o"])
                .push_arg(&probe_out);
            let ok = probe
                .run(b"int loft_probe(void) { return 0; }\n")
                .is_ok_and(|r| r.status.success());
            let _ = fa::remove_file(&probe_out);
            ok
        };
        let standard_eh = takes(&["-mllvm", "-wasm-use-legacy-eh=false"]);
        let no_wasm_opt = takes(&["--no-wasm-opt"]);
        WasmToolchain {
            cc,
            sysroot,
            ld,
            triple,
            links,
            standard_eh,
            no_wasm_opt,
        }
    })
}

/// What a shim may include that is not beside it: the build's width header (`loft_width.h`,
/// as the host and the Android builds of a shim are given it) and the dependency headers
/// `shim_sources` include (@C165), under each dependency's name — in a directory of this
/// process under `scratch`.  `None` when the program has no shim, or the directory cannot be
/// written (the compile then names the header it misses).
fn staged_dep_headers(
    scratch: &std::path::Path,
    shim_sources: &[String],
) -> Option<std::path::PathBuf> {
    if shim_sources.is_empty() {
        return None;
    }
    let dir = scratch.join(format!("loft_wasm_inc_{}", std::process::id()));
    let paths: Vec<std::path::PathBuf> =
        shim_sources.iter().map(std::path::PathBuf::from).collect();
    fa::create_dir_all(&dir).ok()?;
    loft::c_shim::put_width_header(&dir).ok()?;
    if !loft::c_shim::all_dep_headers().is_empty() {
        loft::c_shim::put_dep_headers_of(&dir, &paths).ok()?;
    }
    Some(dir)
}

/// Who runs a wasm32 module the C is built into.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WasmHost {
    /// A WASI host (`--native-wasm`).
    Wasi,
    /// A browser page (`--html`).
    Page,
    /// A browser page that runs `par` on Web Workers (@C3, plans/227): built for
    /// `wasm32-wasip1-threads` on imported shared memory, with the page pool (`LOFT_PAGE_POOL`).
    ThreadedPage,
}

/// `--native-wasm` through the C backend: the unit built for WASI by clang into
/// `out`, as `scripts/c_sweep.py --wasm` builds and validates it.  setjmp is wasm's
/// exception-handling proposal in its standard encoding (a host runs it with exceptions on —
/// `wasmtime -W exceptions=y`); `clock` and `signal` are WASI's emulation libraries; the stack
/// is a native program's 8 MiB, where wasm-ld's default is 64 KiB.  A `[c] shim` of several
/// sources is compiled from its sources here — its archive is the host's.
///
/// # Errors
/// No clang, or a build that fails, with the compiler's output.
pub(crate) fn build_wasm(
    c: &str,
    out: &std::path::Path,
    shim_sources: &[String],
    ship: bool,
    host: WasmHost,
    names: bool,
) -> Result<(), String> {
    let browser = host != WasmHost::Wasi;
    let threads = host == WasmHost::ThreadedPage;
    let tc = wasm_toolchain();
    let cc = tc.cc.clone();
    if !tc.links {
        return Err(format!(
            "--native-wasm: the wasm32 toolchain is incomplete — `{cc}` links a small WASI \
             program under neither wasm32-wasip1 nor wasm32-wasi; {}",
            loft::platform::c_wasm_toolchain_cure()
        ));
    }
    let scratch = loft::platform::scratch_dir();
    let src = scratch.join(format!("loft_wasm_c_{}.c", std::process::id()));
    fa::write(&src, c).map_err(|e| format!("cannot write {}: {e}", src.display()))?;
    // A unit that jumps nowhere (`LOFT_NO_JUMPS`, a page's module) is built without setjmp,
    // so without wasm's exception handling: asyncify, which a page's frame yield needs, cannot
    // carry it.
    let jumps = !c.contains("#define LOFT_NO_JUMPS");
    let mut cmd = Spawn::new(Program::os(&cc));
    push_wasm_target(&mut cmd, tc, threads)?;
    cmd.push_args([
        "-std=c11",
        if ship { "-O3" } else { "-O2" },
        "-w",
        "-D_WASI_EMULATED_PROCESS_CLOCKS",
        "-D_WASI_EMULATED_SIGNAL",
    ]);
    // setjmp in wasm's exception-handling proposal: its standard encoding for a WASI host
    // (wasmtime refuses the pre-standard encoding), and the pre-standard encoding for a
    // browser page.
    if jumps {
        cmd.push_args(["-mllvm", "-wasm-enable-sjlj"]);
        if !browser && tc.standard_eh {
            cmd.push_args(["-mllvm", "-wasm-use-legacy-eh=false"]);
        }
    }
    if !ship {
        cmd.push_arg("-DLOFT_CALL_CHAIN");
    }
    // `--names` (loft#954): wasm-ld writes the function names, but clang's driver then runs
    // `wasm-opt` itself when one is on PATH, without `-g`, which drops them.  The page runs its
    // own `wasm-opt` (`--strip-dwarf -g` under `--names`), so clang's pass is skipped here.
    // And each loft function stays a frame of its own, so a trap's backtrace names the function
    // the author wrote, not the caller it was inlined into.
    // A clang whose driver does not take `--no-wasm-opt` runs `wasm-opt` only for an
    // optimised link, so a `--names` build there is unoptimised (the last `-O` wins).
    if names {
        cmd.push_arg(if tc.no_wasm_opt {
            "--no-wasm-opt"
        } else {
            "-O0"
        });
        cmd.push_arg("-fno-inline");
    }
    // A shim built for a page sees `LOFT_BROWSER`, as `c_shim::wasm_objects` defines it for
    // the Rust writer's page: there it can call the page's `loft_gl` imports.
    if browser {
        cmd.push_arg("-DLOFT_BROWSER");
    }
    if let Some(ld) = &tc.ld {
        cmd.push_arg(format!("--ld-path={ld}"));
    }
    // @C165 — the dependency headers the shims include, under each dependency's name.
    let dep_inc = staged_dep_headers(&scratch, shim_sources);
    if let Some(dir) = &dep_inc {
        cmd.push_arg("-I").push_arg(dir);
    }
    cmd.push_arg(&src);
    cmd.push_args(shim_sources);
    cmd.push_arg("-o").push_arg(out);
    // The stack FIRST, at the bottom of memory (wasm-ld's `--stack-first`, the Rust writer's
    // layout): an overflow then traps below address 0 instead of running down into the data —
    // a page's asyncify save region among it (loft#950).
    cmd.push_args(["-Wl,-z,stack-size=8388608", "-Wl,--stack-first", "-lm"]);
    // A threaded page's memory is the page's, shared with each worker's instance of the module;
    // its bound is the one a page reserves for it (1 GiB).
    if threads {
        cmd.push_arg("-Wl,--import-memory,--shared-memory,--max-memory=1073741824");
    }
    if jumps {
        cmd.push_arg("-lsetjmp");
    }
    cmd.push_args(["-lwasi-emulated-process-clocks", "-lwasi-emulated-signal"]);
    let ran = cmd.run(b"");
    if std::env::var_os("LOFT_KEEP_NATIVE_C").is_none() {
        let _ = fa::remove_file(&src);
    }
    if let Some(dir) = &dep_inc {
        let _ = fa::remove_dir_all(dir);
    }
    let ran = ran.map_err(|e| {
        format!(
            "--native-wasm needs clang and `{cc}` could not be run ({e}); {}",
            loft::platform::c_wasm_toolchain_cure()
        )
    })?;
    if ran.status.success() {
        return Ok(());
    }
    Err(wasm_build_failure(
        &cc,
        &String::from_utf8_lossy(&ran.stderr),
    ))
}

/// The target and sysroot a module is built for: `wasm32-wasip1-threads` with the threads
/// sysroot and the page pool (`LOFT_PAGE_POOL`, @C3) for a threaded page, else the toolchain's.
fn push_wasm_target(cmd: &mut Spawn, tc: &WasmToolchain, threads: bool) -> Result<(), String> {
    let root = if threads {
        cmd.push_args([
            "--target=wasm32-wasip1-threads",
            "-pthread",
            "-DLOFT_PAGE_POOL",
        ]);
        Some(loft::platform::wasm_threads_sysroot().ok_or_else(|| {
            "--html: no WASI sysroot for wasm32-wasip1-threads — run `make wasi-threads-sysroot`, \
             or name one in LOFT_WASI_THREADS_SYSROOT"
                .to_string()
        })?)
    } else {
        cmd.push_arg(format!("--target={}", tc.triple));
        tc.sysroot.as_deref()
    };
    if let Some(root) = root {
        cmd.push_arg(format!("--sysroot={root}"));
    }
    Ok(())
}

/// What a failed wasm32 build of the C says: a missing sysroot, linker or builtins library is a
/// toolchain to install, anything else a defect of the C backend.
fn wasm_build_failure(cc: &str, said: &str) -> String {
    // A missing sysroot, linker or builtins library is a toolchain to install, not a defect.
    let missing = [
        "wasm-ld",
        "sysroot",
        "libclang_rt",
        "stdio.h",
        "cannot find",
        "unable to find",
        // A header found on the HOST's path: no WASI sysroot was found at all.
        "/usr/include/",
    ];
    // (Debian keeps the WASI libc itself under `/usr/include/wasm32-wasi`, so an error of the C
    // that names one of its headers is no missing toolchain.)
    let said_elsewhere = said.replace("/usr/include/wasm32", "");
    let missing = missing.iter().any(|m| said_elsewhere.contains(m));
    if missing {
        return format!(
            "--native-wasm: the wasm32 toolchain is incomplete; {}.\n{}",
            loft::platform::c_wasm_toolchain_cure(),
            said.trim_end()
        );
    }
    format!(
        "`{cc}` rejected the C this program was written as for wasm32 — a defect of the C \
         backend (LOFT_KEEP_NATIVE_C=1 keeps the source).\n{}",
        said.trim_end()
    )
}

/// The Android entry the unit is linked with (`android_main`, stdout into logcat, the glue's
/// app thread at the desktop's 8 MiB stack): `src/c/android/loft_android_main.c`.
const ANDROID_MAIN_C: &str = include_str!("c/android/loft_android_main.c");

/// `--native-android` through the C (doc/claude/plans/106-android-build-target/c-backend.md,
/// A0): the unit built by the NDK's clang into the activity library `out`.  Four objects, one
/// link:
/// - the unit, its `main` renamed `loft_program_main`, at the host build's own flags for the
///   tier, plus `-fPIC -DLOFT_ANDROID`;
/// - [`ANDROID_MAIN_C`], the entry that calls it;
/// - the NDK's `android_native_app_glue.c` from `glue_dir`, whose `pthread_create` is the
///   entry's `loft_android_glue_thread` (`-D`, that one object only), which gives its app
///   thread the desktop's 8 MiB stack;
/// - each `[c] shim` the unit links, compiled from its sources for the target, as the wasm
///   build compiles them, and the TLS client's sources in place of its host archive.
///
/// Linked `-shared` against the platform's `android`, `log`, `m` and `dl`, with
/// `ANativeActivity_onCreate` (the glue's) kept as the library's entry.  Each component the unit
/// binds (`libloft_net`: the web, server and ssh libraries' natives) is a library of its own on
/// the device too, built beside `out` as `lib<stem>.so` from its sources and the TLS client's,
/// as the host ships it beside loft; the answer is their paths, for the APK's `lib/<abi>/`.
///
/// # Errors
/// A link input that is a host archive and not a shim's sources (A0 builds none for Android),
/// or a compile or link that fails, with the compiler's output.
pub(crate) fn build_android(
    c: &str,
    out: &std::path::Path,
    cc: &std::path::Path,
    glue_dir: &std::path::Path,
    ship: bool,
) -> Result<Vec<std::path::PathBuf>, String> {
    let links = link_inputs(c);
    let (links, sources) = shims_as_sources(c, &links, &marked(c, "shim-archive"));
    // The TLS client's host archive is its sources here, compiled for the device like a shim's.
    let mut device_links = Vec::new();
    for l in links {
        match loft::c::tls_sources_for(&l) {
            Some(tls) => device_links.extend(tls?.iter().map(|p| p.to_string_lossy().into_owned())),
            None => device_links.push(l),
        }
    }
    let links = device_links;
    if let Some(host) = links.iter().find(|l| !is_c_source(l)) {
        return Err(format!(
            "--native-android: this program links `{host}`, a library built for this machine; \
             the Android build compiles only a `[c] shim`'s sources for the device so far"
        ));
    }
    let dir = loft::platform::scratch_dir().join(format!("loft_android_c_{}", std::process::id()));
    fa::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let unit = dir.join("unit.c");
    let entry = dir.join("loft_android_main.c");
    fa::write(&unit, c).map_err(|e| format!("cannot write {}: {e}", unit.display()))?;
    fa::write(&entry, ANDROID_MAIN_C)
        .map_err(|e| format!("cannot write {}: {e}", entry.display()))?;
    let glue = glue_dir.join("android_native_app_glue.c");
    if !fa::exists(&glue) {
        return Err(format!(
            "--native-android: the NDK has no `{}`; an NDK {} or later carries it",
            glue.display(),
            crate::android::NDK_MIN
        ));
    }
    let tier = if ship { Tier::Release } else { Tier::Check };
    let mut flags = cc_flags(tier);
    flags.extend(["-fPIC".to_string(), "-DLOFT_ANDROID".to_string()]);
    // A shim's sources search what the host's link-time build of them does (`release_shim_lto`):
    // the width header, the compiled bodies and its dependencies' headers.
    if !sources.is_empty() {
        let inc = dir.join("inc");
        let paths: Vec<std::path::PathBuf> = links.iter().map(std::path::PathBuf::from).collect();
        fa::create_dir_all(&inc).map_err(|e| format!("cannot create {}: {e}", inc.display()))?;
        loft::c_shim::put_shim_includes(&inc, &paths)?;
        flags.push("-I".to_string());
        flags.push(inc.to_string_lossy().into_owned());
    }
    let run = |args: Vec<String>, what: &str| android_cc(cc, &dir, &args, what);
    let obj = |name: &str| dir.join(name).to_string_lossy().into_owned();
    android_fixed_objects(
        &run,
        &glue,
        glue_dir,
        &entry,
        (&obj("glue.o"), &obj("entry.o")),
        !ship,
    )?;
    let mut unit_args = flags.clone();
    unit_args.extend([
        "-Dmain=loft_program_main".to_string(),
        "-c".to_string(),
        unit.to_string_lossy().into_owned(),
        "-o".to_string(),
        obj("unit.o"),
    ]);
    run(unit_args, "compiling the program's C")?;
    let mut objects = vec![obj("unit.o"), obj("entry.o"), obj("glue.o")];
    for (k, src) in links.iter().enumerate() {
        // A shim that draws reaches the activity through the glue's `struct android_app`.
        let mut args = flags.clone();
        args.extend(["-I".to_string(), glue_dir.to_string_lossy().into_owned()]);
        let o = obj(&format!("shim_{k}.o"));
        args.extend(["-c".to_string(), src.clone(), "-o".to_string(), o.clone()]);
        run(args, &format!("compiling the shim `{src}`"))?;
        objects.push(o);
    }
    let mut link = vec![
        "-shared".to_string(),
        "-o".to_string(),
        out.to_string_lossy().into_owned(),
    ];
    link.extend(objects);
    link.extend(
        [
            "-u",
            "ANativeActivity_onCreate",
            "-landroid",
            "-llog",
            "-lm",
            "-ldl",
        ]
        .iter()
        .map(|s| (*s).to_string()),
    );
    link.extend(
        loft::platform::c_thread_link_args()
            .iter()
            .map(|a| (*a).to_string()),
    );
    run(link, "linking the activity library")?;
    let components = android_components(c, out, &dir, &run)?;
    if std::env::var_os("LOFT_KEEP_NATIVE_C").is_none() {
        let _ = fa::remove_dir_all(&dir);
    }
    Ok(components)
}

/// The components the unit `c` binds (it names each by its library file, `loft_ffi_sym`), each
/// built for the device beside `out` as `lib<stem>.so` — the name an APK's `lib/<abi>/` takes and
/// the unit's Android lookup asks for (`loft_ffi_sym`).  Every symbol is hidden but the ones the
/// component's C marks for export, as the host build hides them.
fn android_components(
    c: &str,
    out: &std::path::Path,
    dir: &std::path::Path,
    run: &dyn Fn(Vec<String>, &str) -> Result<(), String>,
) -> Result<Vec<std::path::PathBuf>, String> {
    let beside = out.parent().unwrap_or_else(|| std::path::Path::new("."));
    let mut libs = Vec::new();
    for name in loft::c::component::NAMES {
        if !c.contains(&format!("\"{}\"", loft::components::file_name(name))) {
            continue;
        }
        let src = dir.join(format!("component_{name}"));
        fa::create_dir_all(&src).map_err(|e| format!("cannot create {}: {e}", src.display()))?;
        let sources = loft::c::component::sources_for_device(name, &src)?;
        let lib = beside.join(format!("lib{}.so", loft::components::stem(name)));
        let mut args: Vec<String> = [
            "-shared",
            "-fPIC",
            "-O2",
            "-w",
            "-fvisibility=hidden",
            "-DLOFT_ANDROID",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
        args.extend(["-I".to_string(), src.to_string_lossy().into_owned()]);
        args.extend(["-o".to_string(), lib.to_string_lossy().into_owned()]);
        args.extend(sources.iter().map(|p| p.to_string_lossy().into_owned()));
        args.extend(["-lm", "-llog", "-ldl"].iter().map(|s| (*s).to_string()));
        args.extend(
            loft::platform::c_thread_link_args()
                .iter()
                .map(|a| (*a).to_string()),
        );
        run(
            args,
            &format!("building the `{name}` component for the device"),
        )?;
        libs.push(lib);
    }
    Ok(libs)
}

/// Run the NDK clang `cc` with `args`; a failure names `what` and keeps nothing hidden: the
/// compiler's output, and `LOFT_KEEP_NATIVE_C=1` to keep the build directory `dir`.
fn android_cc(
    cc: &std::path::Path,
    dir: &std::path::Path,
    args: &[String],
    what: &str,
) -> Result<(), String> {
    let mut cmd = Spawn::new(Program::os(cc));
    cmd.push_args(args.iter().map(String::as_str));
    let ran = cmd
        .run(b"")
        .map_err(|e| format!("--native-android: cannot run `{}`: {e}", cc.display()))?;
    if ran.status.success() {
        return Ok(());
    }
    Err(format!(
        "--native-android: {what} failed (LOFT_KEEP_NATIVE_C=1 keeps {}).\n{}",
        dir.display(),
        String::from_utf8_lossy(&ran.stderr).trim_end()
    ))
}

/// The two objects every Android build links whatever the program: the NDK's app glue, whose
/// `pthread_create` is the entry's `loft_android_glue_thread`, and the entry itself.  They are
/// the NDK's and ours, not the program's, so they take a fixed optimisation with warnings off,
/// outside the tier's flags.  `copy_stdout` (a build that is not `--ship`) has the entry keep
/// a copy of the program's stdout and its exit code in the app's files directory, which
/// `scripts/c_sweep.py --android` reads: logcat drops lines of a fast writer.
fn android_fixed_objects(
    run: &dyn Fn(Vec<String>, &str) -> Result<(), String>,
    glue: &std::path::Path,
    glue_dir: &std::path::Path,
    entry: &std::path::Path,
    (glue_o, entry_o): (&str, &str),
    copy_stdout: bool,
) -> Result<(), String> {
    let glue_inc = glue_dir.to_string_lossy().into_owned();
    run(
        vec![
            "-c".into(),
            glue.to_string_lossy().into_owned(),
            "-I".into(),
            glue_inc.clone(),
            "-fPIC".into(),
            "-O2".into(),
            "-w".into(),
            "-Dpthread_create=loft_android_glue_thread".into(),
            "-o".into(),
            glue_o.into(),
        ],
        "compiling the NDK's app glue",
    )?;
    run(
        vec![
            "-c".into(),
            entry.to_string_lossy().into_owned(),
            "-I".into(),
            glue_inc,
            "-std=c11".into(),
            "-fPIC".into(),
            "-O2".into(),
            "-w".into(),
            if copy_stdout {
                "-DLOFT_ANDROID_STDOUT_COPY".into()
            } else {
                "-DLOFT_ANDROID_NO_STDOUT_COPY".into()
            },
            "-o".into(),
            entry_o.into(),
        ],
        "compiling the Android entry",
    )
}

/// Why [`build`] made no binary: no C compiler to run at all — which a run that did not ask for
/// native answers by interpreting, as the rustc path does without rustc — or a compiler that
/// rejected the unit, a defect of the backend.
pub(crate) enum BuildError {
    NoCompiler(String),
    Rejected(String),
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildError::NoCompiler(m) | BuildError::Rejected(m) => f.write_str(m),
        }
    }
}

/// `cc` run to completion.  A deadline that falls in the compile names it (`blocked=`), as the
/// rustc path does, rather than reading as `phase=parse`.
fn run_cc(cmd: &mut Spawn) -> std::io::Result<loft::platform::process::Ran> {
    loft::timeout::checkpoint_phase("compile-c");
    loft::timeout::blocked_on("cc compiling the program");
    let out = cmd.run(b"");
    loft::timeout::unblocked();
    out
}

/// The object cache at `dir` exists, made private to this user, or cannot be made.
fn cache_dir_ready(dir: &std::path::Path) -> bool {
    let made = fa::create_dir_all(dir).is_ok();
    if made {
        crate::native_utils::tighten_cache_dir(dir);
    }
    made
}

/// At most 4 unit compiles at once unless `LOFT_C_UNITS_JOBS` says otherwise: every unit's
/// compile parses its head (~150 MB of gcc for a small program), and a runner building many
/// programs at once (the suite runs 8) multiplies it.  A single large build — the gate's tools —
/// sets it to the cores it has.
pub(crate) fn units_jobs() -> usize {
    std::env::var("LOFT_C_UNITS_JOBS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(4)
}

/// @PLN249 B10d — each unit's size, front end time and C compile cost, by the file it holds,
/// in the table beside the headers (`unit_times`).
fn record_unit_times(
    cache: Option<&std::path::Path>,
    sizes: Vec<(String, u64)>,
    program: &str,
    jobs: &[SplitJob],
    front: &[(String, u64)],
) {
    let Some(dir) = crate::unit_times::table_dir(cache) else {
        return;
    };
    // A unit's marker names its file by the path it was read by; the table names it as the
    // headers do, so it holds in another checkout.
    let roots = loft::source_name::program_roots();
    let named = |file: &str| {
        roots
            .as_ref()
            .map_or_else(|| file.to_string(), |r| loft::source_name::name(file, r))
    };
    let mut rows: Vec<(String, crate::unit_times::Row)> = sizes
        .into_iter()
        .map(|(file, bytes)| {
            let row = crate::unit_times::Row {
                unit_bytes: Some(bytes),
                program: named(program),
                ..crate::unit_times::Row::default()
            };
            (named(&file), row)
        })
        .collect();
    for job in jobs {
        let name = named(&job.file);
        if let (Some((ms, kib, _)), Some((_, row))) =
            (job.cost, rows.iter_mut().find(|(f, _)| *f == name))
        {
            row.cc_ms = Some(ms);
            row.cc_kib = kib;
        }
    }
    // Where the program's own front end spent its time, by the file it was at work on
    // (`timeout::file_samples`, taken under `LOFT_BUILD_TIMES`).
    for (file, ms) in front {
        let name = named(file);
        if let Some((_, row)) = rows.iter_mut().find(|(f, _)| *f == name) {
            row.front_ms = Some(row.front_ms.unwrap_or(0) + ms);
        }
    }
    crate::unit_times::record(&dir, &rows);
}

/// Where a split build keeps the object of the unit holding `file`.  The runtime unit's C is the
/// same for every program a loft compiles with one compiler and flags, so without a shared cache
/// (`LOFT_NATIVE_CACHE_DIR`) its object is kept once per user (`cache::cache_base_dir`) rather
/// than once per program directory: a program in a fresh directory then compiles only its own
/// units (@PLN249 A8).  Every other unit is kept in the build's own cache.  The object's key
/// is its text, compiler and flags, wherever it is kept.
fn unit_cache(file: &str, cache: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    if file == "runtime" && cache.is_some() && shared_cache().is_none() {
        let dir = loft::cache::cache_base_dir().join("c-units");
        if cache_dir_ready(&dir) {
            return Some(dir);
        }
    }
    cache.map(std::path::Path::to_path_buf)
}

/// What this build `used` of the objects where [`unit_cache`] keeps them noted (a shared cache)
/// or the rest swept (the program's own, the per-user runtime's).
fn keep_objects(used: &std::collections::HashSet<std::path::PathBuf>, dir: &std::path::Path) {
    if let Some(shared) = shared_cache() {
        for u in used {
            note_used(&shared, u);
        }
        return;
    }
    let runtime_dir = loft::cache::cache_base_dir().join("c-units");
    if used.iter().any(|u| u.starts_with(&runtime_dir)) {
        sweep_unit_objects(&runtime_dir, used, RUNTIME_UNIT_KEEP);
    }
    sweep_unit_objects(dir, used, UNIT_CACHE_KEEP);
}

/// The front end's samples per file, taken as it ends, its phases printed under `LOFT_TIMING`:
/// what follows is the C compiler's time.
fn front_end_samples() -> Vec<(String, u64)> {
    if std::env::var_os("LOFT_TIMING").is_some() {
        eprint!("{}", loft::timeout::phase_samples_report());
    }
    let front = loft::timeout::file_samples();
    loft::timeout::checkpoint_phase("compile-c/keys");
    front
}

/// A split build (`LOFT_C_UNITS=1`): each unit of `text` (`loft::c::SPLIT_UNIT`
/// lines) compiled to an object on its own — the shared one owning the runtime's state
/// (`LOFT_SPLIT_OWN`), every other using it (`LOFT_SPLIT_USE`) — then the objects linked into
/// `binary`.  No whole-program optimisation (`-flto`): it would undo what compiling apart saves.
///
/// With `cache` (a directory; none with `LOFT_NO_CACHE`, or under a lint, which compiles afresh
/// so its warnings are seen), each object is kept there under its unit's [`build_key`] — its
/// text, the compiler and its identity, every flag and its role — so a unit whose C did not
/// change is linked from the cache, not compiled.  The key is the C a unit IS, never the sources
/// it came from: a unit carries the types and prototypes of other files, so a change to one
/// `.loft` file changes the C of every unit that names what it changed.  A unit's source is
/// written as `u-<key>.c`, so the object (which records that name) is a function of its key
/// alone and a binary links the same bytes whatever the cache held.
///
/// The units to compile run `LOFT_C_UNITS_JOBS` at a time (4 by default), largest first; one
/// that another build is compiling into the same cache is taken from it ([`compile_units`]).
/// Answers the first failing unit's compile (in unit order), else the link's.  gcc and clang
/// only (`Dialect::Gnu`).
fn split_build(
    cc: &str,
    flags: &[String],
    src_dir: &std::path::Path,
    text: &str,
    binary: &std::path::Path,
    link_args: &[String],
    cache: Option<&std::path::Path>,
) -> std::io::Result<(loft::platform::process::Ran, Option<String>)> {
    let flags: Vec<String> = flags
        .iter()
        .filter(|f| !f.starts_with("-flto"))
        .cloned()
        .collect();
    let cache = cache.filter(|dir| cache_dir_ready(dir));
    crate::build_times::since_mark("C written", "this process");
    let front = front_end_samples();
    let units: Vec<&str> = text
        .split(loft::c::SPLIT_UNIT)
        .filter(|u| !u.is_empty())
        .collect();
    // In unit order: the object each unit links from (in `src_dir`), and the units to compile.
    let mut objects: Vec<std::path::PathBuf> = Vec::with_capacity(units.len());
    let mut scratch: Vec<std::path::PathBuf> = Vec::new();
    let mut used: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();
    let mut jobs: Vec<SplitJob> = Vec::new();
    // @PLN249 B10d — each unit's file (its marker's `file <path>`, the shared unit `shared`)
    // and its size, for the per-file table; the program is the file whose unit holds `main`.
    let mut sizes: Vec<(String, u64)> = Vec::with_capacity(units.len());
    let mut program = String::new();
    for (i, unit) in units.iter().enumerate() {
        let (head, body) = unit.split_once("*/\n").unwrap_or(("", unit));
        let file = head.strip_prefix("file ").unwrap_or(head).to_string();
        if body.contains("n_main(loft_cx *cx) {") || body.contains("n_main__fr(loft_cx *cx) {") {
            program.clone_from(&file);
        }
        sizes.push((file.clone(), body.len() as u64));
        let role = if i == 0 {
            "-DLOFT_SPLIT_OWN"
        } else {
            "-DLOFT_SPLIT_USE"
        };
        let mut unit_flags = flags.clone();
        unit_flags.push(role.to_string());
        let key = build_key(&compiled_text(body), cc, &unit_flags, &[]);
        let o = src_dir.join(format!("u-{key}.o"));
        if objects.contains(&o) {
            // the same C in the same role twice: one object holds it
            continue;
        }
        objects.push(o.clone());
        scratch.push(o.clone());
        let cached = unit_cache(&file, cache).map(|dir| dir.join(format!("unit-{key}.o")));
        if let Some(cached) = &cached {
            used.insert(cached.clone());
            if take_object(cached, &o) {
                continue;
            }
        }
        let c = src_dir.join(format!("u-{key}.c"));
        fa::write(&c, body)?;
        scratch.push(c.clone());
        jobs.push(SplitJob {
            order: i,
            size: body.len(),
            file,
            c,
            o,
            flags: unit_flags,
            cached,
            compiled: true,
            cost: None,
        });
    }
    let begin = std::time::Instant::now();
    let failed = compile_units(cc, &mut jobs, units_jobs())?;
    let compiled = jobs.iter().filter(|j| j.compiled);
    crate::build_times::compiles(
        begin,
        units_jobs(),
        compiled.clone().map(|j| (j.file.as_str(), j.cost)),
        objects.len() - compiled.count().min(objects.len()),
    );
    trace_compiles(&jobs);
    record_unit_times(cache, sizes, &program, &jobs, &front);
    if let Some((failed, order)) = failed {
        // The unit `cc` refused, whose lines its errors name (`binding_clash`).
        let unit = jobs
            .iter()
            .find(|j| j.order == order)
            .and_then(|j| fa::read_to_string(&j.c).ok());
        remove_scratch(&scratch);
        return Ok((failed, unit));
    }
    if let Some(dir) = cache {
        keep_objects(&used, dir);
    }
    let mut cmd = cc_spawn(cc);
    cmd.push_args(&flags);
    for o in &objects {
        cmd.push_arg(o);
    }
    cmd.push_arg("-o").push_arg(binary);
    cmd.push_args(link_args);
    cmd.push_arg("-lm");
    cmd.push_args(loft::platform::c_system_link_libs());
    cmd.push_args(loft::platform::c_main_stack_args(false));
    let begin = std::time::Instant::now();
    let out = run_cc(&mut cmd);
    crate::build_times::link(begin, out.as_ref().ok());
    remove_scratch(&scratch);
    out.map(|ran| (ran, None))
}

/// One unit of a split build to compile: its place in the unit order (which failure is
/// answered), its size (the largest start first), its source and object in the scratch
/// directory, its flags (with its role) and the cache entry it is published to.
struct SplitJob {
    order: usize,
    size: usize,
    /// The unit's file, as its marker names it (`shared` for the shared unit).
    file: String,
    c: std::path::PathBuf,
    o: std::path::PathBuf,
    flags: Vec<String>,
    cached: Option<std::path::PathBuf>,
    /// Compiled by this build: false once another build, compiling the same C at the same time,
    /// gave the object.
    compiled: bool,
    /// What the compile cost: milliseconds, and the peak resident KiB and processor
    /// milliseconds the reap reported.
    cost: Option<(u64, Option<u64>, Option<u64>)>,
}

/// `LOFT_TRACE_PER_FILE`: the units this build compiled, in unit order, and those another build
/// compiled for it.
fn trace_compiles(jobs: &[SplitJob]) {
    if !crate::per_file_build::trace() {
        return;
    }
    let mut jobs: Vec<&SplitJob> = jobs.iter().collect();
    jobs.sort_by_key(|j| j.order);
    for job in jobs {
        let how = if job.compiled {
            "compile"
        } else {
            "compiled by another build"
        };
        eprintln!("per-file: {how} {}", job.file);
    }
}

/// Copy the kept object `cached` to `o`, where there is one.  Copied, not linked in place:
/// another build's sweep cannot take it from under the link.
fn take_object(cached: &std::path::Path, o: &std::path::Path) -> bool {
    let taken = fa::exists(cached)
        && crate::native_utils::cache_safe_to_execute(cached)
        && fa::copy(cached, o).is_ok();
    if taken {
        crate::native_utils::touch_cached_binary(cached);
    }
    taken
}

/// One build's claim on an object it compiles, so another build that needs it waits for it
/// (`<object>.claim`, locked).  The system lets the lock go when the process ends, however it
/// ends: the file a killed build leaves claims nothing.
struct Claim {
    file: std::path::PathBuf,
    lock: Option<loft::timeout::LockFile>,
}

impl Drop for Claim {
    /// The file goes while the lock is held.  A build that opened it before holds a claim on a
    /// file nobody else opens; it looks for the object first, so at worst, after a compile that
    /// failed, two builds compile one unit.
    fn drop(&mut self) {
        if self.lock.is_some() {
            let _ = fa::remove_file(&self.file);
        }
    }
}

/// What a build finds when it is about to compile the object `cached`.
enum Turn {
    /// It compiles it, holding the claim until the object is kept.
    Mine(Claim),
    /// Another build is compiling it.
    Elsewhere,
    /// Another build has compiled it since: the object is in place.
    Made,
}

fn claim(cached: &std::path::Path, o: &std::path::Path) -> Turn {
    let file = std::path::PathBuf::from(format!("{}.claim", cached.display()));
    let lock = match fa::open_lock_file(&file) {
        Ok(f) => match fa::try_lock_file(&f) {
            Ok(true) => Some(f),
            Ok(false) => return Turn::Elsewhere,
            // A file system without locks: compile, as with no other build.
            Err(_) => None,
        },
        Err(_) => None,
    };
    let claim = Claim { file, lock };
    if take_object(cached, o) {
        return Turn::Made;
    }
    Turn::Mine(claim)
}

/// How one job ended: its place in the unit order, and its milliseconds and compile, or `None`
/// where another build gave the object.
type Done = (
    usize,
    Option<(u64, std::io::Result<loft::platform::process::Ran>)>,
);

/// Compile `job`, keep its object, and let its claim go; `None` while another build compiles it.
fn compile_unit(cc: &str, job: &SplitJob) -> Option<Done> {
    let claim = match job.cached.as_deref().map(|cached| claim(cached, &job.o)) {
        Some(Turn::Elsewhere) => return None,
        Some(Turn::Made) => return Some((job.order, None)),
        Some(Turn::Mine(claim)) => Some(claim),
        None => None,
    };
    let peak_file = fa::with_extension(&job.o, "peak");
    let mut cmd = if crate::build_times::asked() {
        with_cc_env(
            cc,
            loft::platform::process::measured(Program::os(cc), &peak_file),
        )
    } else {
        cc_spawn(cc)
    };
    cmd.push_args(&job.flags).push_arg("-c").push_arg(&job.c);
    cmd.push_arg("-o").push_arg(&job.o);
    let start = std::time::Instant::now();
    let mut r = run_cc(&mut cmd);
    let ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    if let Ok(ran) = &mut r {
        ran.peak_kib = loft::platform::process::measured_peak(&peak_file).or(ran.peak_kib);
    }
    if r.as_ref().is_ok_and(|r| r.status.success())
        && let Some((cached, at)) = job.cached.as_ref().and_then(|c| Some((c, c.parent()?)))
    {
        publish_object(&job.o, cached, at);
    }
    drop(claim);
    Some((job.order, Some((ms, r))))
}

/// Compile `jobs`, `width` at a time: a pool of workers each taking the next unit, the largest
/// first, so a long unit does not hold back a batch.  A unit another build is compiling is put
/// off until every other one is taken, then waited for: builds started together share the work
/// instead of each compiling the same C.  Answers the failed compile of the unit first in unit
/// order, `None` when every one compiled; each job's `cost` says what its compile took.
fn compile_units(
    cc: &str,
    jobs: &mut [SplitJob],
    width: usize,
) -> std::io::Result<Option<(loft::platform::process::Ran, usize)>> {
    jobs.sort_by(|a, b| b.size.cmp(&a.size).then(a.order.cmp(&b.order)));
    // The jobs to take, and whether each was put off before.
    let queue: std::sync::Mutex<std::collections::VecDeque<(usize, bool)>> =
        std::sync::Mutex::new((0..jobs.len()).map(|k| (k, false)).collect());
    let results: std::sync::Mutex<Vec<Done>> =
        std::sync::Mutex::new(Vec::with_capacity(jobs.len()));
    let shared = &*jobs;
    std::thread::scope(|s| {
        for _ in 0..width.min(jobs.len()) {
            s.spawn(|| {
                while let Some((k, put_off)) = queue.lock().ok().and_then(|mut q| q.pop_front()) {
                    if put_off {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    match compile_unit(cc, &shared[k]) {
                        Some(done) => {
                            if let Ok(mut all) = results.lock() {
                                all.push(done);
                            }
                        }
                        None => {
                            if let Ok(mut q) = queue.lock() {
                                q.push_back((k, true));
                            }
                        }
                    }
                }
            });
        }
    });
    let mut all = results
        .into_inner()
        .map_err(|_| std::io::Error::other("a compile thread panicked"))?;
    if all.len() != jobs.len() {
        return Err(std::io::Error::other("a compile thread panicked"));
    }
    all.sort_by_key(|(order, _)| *order);
    let mut failed = None;
    for (order, ran) in all {
        let job = jobs.iter_mut().find(|j| j.order == order);
        let Some((ms, r)) = ran else {
            if let Some(job) = job {
                job.compiled = false;
            }
            continue;
        };
        let r = r?;
        if let Some(job) = job {
            job.cost = Some((ms, r.peak_kib, r.cpu_ms));
        }
        if failed.is_none() && !r.status.success() {
            failed = Some((r, order));
        }
    }
    Ok(failed)
}

/// How many unit objects one cache directory keeps: the most recently USED, as the binary
/// cache keeps its binaries (`NATIVE_CACHE_KEEP`).  A big program has ~100 units, so this holds
/// the units of a few dozen of its versions.
const UNIT_CACHE_KEEP: usize = 4096;

/// How many runtime unit objects the per-user cache keeps ([`unit_cache`]): one per loft build,
/// compiler and tier in recent use.
const RUNTIME_UNIT_KEEP: usize = 16;

/// Publish the object `built` as `cached`, atomically: staged under a private name in the
/// cache directory, owner-only, then renamed, so a concurrent build sees either no object or
/// the whole one.  Best-effort: a failure costs a compile later, never a wrong link.
fn publish_object(built: &std::path::Path, cached: &std::path::Path, dir: &std::path::Path) {
    let leaf = fa::file_name(cached).unwrap_or_default();
    let staged = dir.join(format!(".{leaf}.{}.tmp", crate::file_access::scratch_tag()));
    if fa::copy(built, &staged).is_ok() {
        let _ = loft::platform::set_permission_bits(&staged, 0o600);
        if fa::rename(&staged, cached).is_err() {
            let _ = fa::remove_file(&staged);
        }
    } else {
        let _ = fa::remove_file(&staged);
    }
}

/// Keep the `keep` most recently used `unit-<key>.o` objects of `dir`, never one of `used`
/// (this build's).
fn sweep_unit_objects(
    dir: &std::path::Path,
    used: &std::collections::HashSet<std::path::PathBuf>,
    keep: usize,
) {
    let Ok(entries) = fa::read_dir(fa::PathText::from_os(dir)) else {
        return;
    };
    let used: Vec<fa::PathText> = used.iter().map(|u| fa::PathText::from_os(u)).collect();
    let mut others: Vec<(Option<std::time::SystemTime>, fa::PathText)> = entries
        .into_iter()
        .filter(|p| {
            p.parts().last().is_some_and(|n| n.starts_with("unit-"))
                && fa::has_extension(p, "o")
                && !used.contains(p)
        })
        .map(|p| (fa::metadata(&p).and_then(|m| m.modified()).ok(), p))
        .collect();
    let keep_others = keep.saturating_sub(used.len());
    if others.len() > keep_others {
        others.sort_by_key(|e| e.0);
        let drop = others.len() - keep_others;
        for (_, p) in others.drain(..drop) {
            let _ = fa::remove_file(&p);
        }
    }
}

/// Remove a split build's scratch files, unless `LOFT_KEEP_NATIVE_C` keeps them.
fn remove_scratch(files: &[std::path::PathBuf]) {
    if std::env::var_os("LOFT_KEEP_NATIVE_C").is_none() {
        for f in files {
            let _ = fa::remove_file(f);
        }
    }
}

/// The compiler's command building `src` into `binary`, in its own dialect: gcc's links the
/// libraries after the objects, where it resolves them; `cl` is told where its object goes,
/// which it writes into the working directory otherwise.
fn compile_command(
    cc: &str,
    flags: &[String],
    src: &std::path::Path,
    binary: &std::path::Path,
    obj: &std::path::Path,
    link_args: &[String],
) -> Spawn {
    let mut cmd = cc_spawn(cc);
    match dialect(cc) {
        Dialect::Gnu => {
            cmd.push_args(flags);
            cmd.push_arg(src).push_arg("-o").push_arg(binary);
            cmd.push_args(link_args);
            cmd.push_arg("-lm");
            cmd.push_args(loft::platform::c_system_link_libs());
            // A program's main thread gets the stack a Linux one has (8 MiB): Windows defaults
            // to 1 MiB, and the same recursion must not overflow on one platform only.
            cmd.push_args(loft::platform::c_main_stack_args(false));
        }
        Dialect::Msvc => {
            cmd.push_arg("/nologo").push_args(msvc_args(flags));
            cmd.push_args(loft::platform::c_main_stack_args(true));
            cmd.push_arg(src);
            cmd.push_arg(format!("/Fe:{}", binary.display()));
            cmd.push_arg(format!("/Fo:{}", obj.display()));
            cmd.push_args(msvc_args(link_args));
        }
    }
    cmd
}

/// How the unit's `link:` inputs reach the linker, placed as [`Placement`] says: the run paths
/// to add to the flags, and the link arguments.  `binds`: the program opens the libraries its
/// packages ship at start, so a `bound` library is not linked and a shim is linked whole into a
/// static program (and exported) or opened beside a dynamic one.
fn link_plan(
    links: &[String],
    bound: &std::collections::HashSet<String>,
    shims: &std::collections::HashSet<String>,
    placement: Placement,
    binds: bool,
) -> (Vec<String>, Vec<String>) {
    let relocatable = placement != Placement::Local;
    let dynamic = placement == (Placement::Shipped { dynamic: true });
    let mut export = false;
    // Where a linked shared library is found at run time: its own directory, or the binary's
    // when the program is written out with its libraries beside it (`--out`).
    let ext = format!(".{}", loft::platform::dll_extension());
    let mut rpaths: Vec<String> = Vec::new();
    let mut link_args: Vec<String> = Vec::new();
    for l in links {
        if binds && bound.contains(l) {
            continue;
        }
        // A shim stays inside a static shipped program, linked whole and exported, so a symbol
        // found by name (`loft_c_bound_sym`) is there; a dynamic one opens its library instead.
        // A shim's source compiled with the unit (the release tier) is in it whole already.
        if binds && shims.contains(l) && is_c_source(l) {
            link_args.push(l.clone());
            export = true;
            continue;
        }
        if binds && shims.contains(l) {
            if !dynamic {
                link_args.extend(loft::platform::c_whole_archive_args(l));
                export = true;
            }
            continue;
        }
        // A system library arrives as the linker's own argument (`-l:libpq.so.5`,
        // `c_link_arg_for_soname`), not as a file: passed through as it is.  Read as a path it
        // became `-L` and `-l:-l:libpq.so.5`, and the library was never linked.
        if l.starts_with('-') {
            link_args.push(l.clone());
            continue;
        }
        let p = std::path::Path::new(l);
        let shared = l.ends_with(&ext) || l.contains(".so.");
        if !shared {
            link_args.push(l.clone());
            continue;
        }
        link_args.extend(loft::platform::c_link_shared_args(p));
        let dir = if relocatable { None } else { p.parent() };
        if let Some(arg) = loft::platform::c_rpath_arg(dir)
            && !rpaths.contains(&arg)
        {
            rpaths.push(arg);
        }
    }
    if export && let Some(arg) = loft::platform::c_export_dynamic_arg() {
        link_args.push(arg.to_string());
    }
    (rpaths, link_args)
}

/// The outcome of [`build`]: the binary to run and whether the cache supplied it.
pub(crate) struct Built {
    pub binary: std::path::PathBuf,
    pub cached: bool,
}

/// P254 — may the cached binary at `cached` run?  It must pass the cache's safety check
/// (owner, mode, no symlink, no SUID); one that fails is reported and rebuilt over.
fn reuse_cached(cached: &std::path::Path) -> bool {
    if crate::native_utils::cache_safe_to_execute(cached) {
        crate::native_utils::touch_cached_binary(cached);
        return true;
    }
    eprintln!(
        "loft: rejecting suspicious cached binary at {} (P254 — wrong owner, world-writable, symlink, or SUID); recompiling",
        cached.display()
    );
    false
}

/// Write the unit `c` to `src`, the file the compiler reads, and answer the text written.  A unit
/// written with source lines (the debug tier) hands the code between its loft functions back to
/// this file, under the name it is written as here.
fn write_source<'a>(
    c: &'a str,
    tier: Tier,
    src: &std::path::Path,
) -> Result<std::borrow::Cow<'a, str>, BuildError> {
    let text = if tier == Tier::Debug {
        std::borrow::Cow::Owned(loft::c::resolve_line_resets(c, &src.to_string_lossy()))
    } else {
        std::borrow::Cow::Borrowed(c)
    };
    fa::write(src, &*text)
        .map_err(|e| BuildError::Rejected(format!("cannot write {}: {e}", src.display())))?;
    Ok(text)
}

/// Build the unit `c` into `cache_dir/native-c-<key>` (or reuse it), returning its path,
/// placed as [`Placement`] says.
/// The binary is compiled under the scratch directory and published by an atomic rename, so
/// a concurrent run of the same program reads either no binary or a complete one.  With
/// `no_cache` the binary stays a per-process scratch file the caller deletes after the run.
///
/// # Errors
/// No C compiler, or a compile that fails — the message carries the compiler's own output,
/// since a C the backend wrote that does not compile is a defect of the backend.
pub(crate) fn build(
    c: &str,
    tier: Tier,
    cache_dir: &std::path::Path,
    no_cache: bool,
    placement: Placement,
) -> Result<Built, BuildError> {
    let cc = cc_program();
    let mut flags = cc_flags(tier);
    let links = link_inputs(c);
    let relocatable = placement != Placement::Local;
    // A shipped program opens the libraries its packages ship at start, where the host can
    // (`loft_c_bind_libraries`); elsewhere it links them, found beside it.
    let binds = relocatable && loft::platform::c_binds_libraries_at_start();
    let dynamic = placement == (Placement::Shipped { dynamic: true });
    let (bound, shims) = (marked(c, "bound"), marked(c, "shim-archive"));
    let (links, shims) = release_shim_lto(c, tier, dynamic, &cc, links, shims, &mut flags);
    if parallel_unit(c, &cc) {
        flags.push("-flto=auto".to_string());
    }
    if binds {
        flags.push("-DLOFT_BIND_LIBS".to_string());
        if dynamic {
            flags.push("-DLOFT_BIND_SHIMS".to_string());
        }
    }
    let (rpaths, link_args) = link_plan(&links, &bound, &shims, placement, binds);
    flags.extend(rpaths);
    let key = build_key(c, &cc, &flags, &links);
    let exe = std::env::consts::EXE_SUFFIX;
    let shared = (placement == Placement::Local).then(shared_cache).flatten();
    let cache_dir = shared.as_deref().unwrap_or(cache_dir);
    let cached = cache_dir.join(format!("native-c-{key}{exe}"));
    // A lint compiles afresh, so its warnings are seen every time it is asked for.
    let linting = lint() != Lint::Off;
    if !no_cache && !linting && fa::exists(&cached) && reuse_cached(&cached) {
        note_cache_use(&cached);
        return Ok(Built {
            binary: cached,
            cached: true,
        });
    }
    let scratch = loft::platform::scratch_dir();
    let pid = std::process::id();
    let (src_dir, src) = source_place(&scratch, pid)?;
    let binary = scratch.join(format!("loft_native_bin_{pid}{exe}"));
    let text = write_source(c, tier, &src)?;
    let obj = scratch.join(format!("loft_native_obj_{pid}.obj"));
    // A split build's refusal names the lines of the unit `cc` refused, not of `text`.
    let mut refused_unit: Option<String> = None;
    let out = if text.contains(loft::c::SPLIT_UNIT) && dialect(&cc) == Dialect::Gnu {
        let units = (!no_cache && !linting).then(|| cache_dir.join("units"));
        split_build(
            &cc,
            &flags,
            &src_dir,
            &text,
            &binary,
            &link_args,
            units.as_deref(),
        )
        .map(|(ran, unit)| {
            refused_unit = unit;
            ran
        })
    } else {
        let mut cmd = compile_command(&cc, &flags, &src, &binary, &obj, &link_args);
        run_cc(&mut cmd)
    };
    let _ = fa::remove_file(&obj);
    let keep = std::env::var_os("LOFT_KEEP_NATIVE_C").is_some();
    if !keep {
        let _ = fa::remove_file(&src);
        let _ = fa::remove_dir(&src_dir);
    }
    let out = out.map_err(|e| {
        BuildError::NoCompiler(format!(
            "the C backend needs a C compiler and `{cc}` could not be run ({e}); {}",
            loft::platform::c_host_toolchain_cure()
        ))
    })?;
    if !out.status.success() {
        let _ = fa::remove_file(&binary);
        // `cl` and its linker say what is wrong on standard output, the others on standard error.
        let said = [&out.stdout[..], &out.stderr[..]].concat();
        let said = String::from_utf8_lossy(&said);
        if let Some(clash) = binding_clash(refused_unit.as_deref().unwrap_or(&text), &said) {
            return Err(BuildError::Rejected(clash));
        }
        return Err(BuildError::Rejected(format!(
            "`{cc}` rejected the C this program was written as — a defect of the C backend \
             (LOFT_KEEP_NATIVE_C=1 keeps the source).\n{}",
            said.trim_end()
        )));
    }
    if linting && !out.stderr.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&out.stderr));
    }
    if keep {
        eprintln!("loft: C source preserved at {}", src.display());
    }
    if no_cache {
        return Ok(Built {
            binary,
            cached: false,
        });
    }
    let built = publish(binary, cached, cache_dir, shared.is_none());
    note_cache_use(&built.binary);
    Ok(built)
}

/// `LOFT_NATIVE_CACHE_DIR=<dir>`: the cache every local C build uses in place of the
/// program's own `.loft/cache/`, for a harness that builds many programs and runs them again
/// (the test harness sets it: `harness_command`).  Such a directory is bounded by USE, not by
/// count: each build appends the name of the binary or unit object it took or made to
/// `<dir>/used-keys`, nothing here removes an entry, and whoever owns the directory removes
/// what a complete run did not name (`scripts/native_cache_prune.py`).  A count bound would
/// keep the most recent entries of a run larger than the bound, which the next run's first
/// programs then miss — a sweep larger than the cache is never served.
pub(crate) fn shared_cache() -> Option<std::path::PathBuf> {
    std::env::var_os("LOFT_NATIVE_CACHE_DIR")
        .filter(|d| !d.is_empty())
        .map(std::path::PathBuf::from)
}

/// Record `path`, an entry of the shared cache, as used by this run (`used-keys`).  A path
/// outside the shared cache is a program's own cache, bounded by count: nothing to record.
/// Best-effort: an unrecorded entry is removed by the next prune and costs one compile.
pub(crate) fn note_cache_use(path: &std::path::Path) {
    if let Some(dir) = shared_cache()
        && let Ok(rel) = path.strip_prefix(&dir)
    {
        note_used(&dir, rel);
    }
}

/// Append `rel`, a path relative to the shared cache `dir`, to its `used-keys`: one line in one
/// append, which parallel builds do not interleave.
fn note_used(dir: &std::path::Path, rel: &std::path::Path) {
    let rel = rel.strip_prefix(dir).unwrap_or(rel);
    let line = format!("{}\n", fa::portable(rel));
    if let Ok(mut f) = fa::open_append(dir.join("used-keys")) {
        use std::io::Write as _;
        let _ = f.write_all(line.as_bytes());
    }
}

/// The freshly built `binary` published to the cache as `cached`, and the one to run: the
/// cached copy, or the scratch binary where publishing failed.
fn publish(
    binary: std::path::PathBuf,
    cached: std::path::PathBuf,
    cache_dir: &std::path::Path,
    bounded: bool,
) -> Built {
    if fa::create_dir_all(cache_dir).is_ok() {
        crate::native_utils::tighten_cache_dir(cache_dir);
        let keep = bounded.then_some(crate::native_utils::NATIVE_CACHE_KEEP);
        crate::native_utils::publish_cached_binary(&binary, &cached, cache_dir, "native", keep);
    }
    if fa::exists(&cached) {
        let _ = fa::remove_file(&binary);
        Built {
            binary: cached,
            cached: false,
        }
    } else {
        Built {
            binary,
            cached: false,
        }
    }
}

/// `LOFT_CGEN=<generator>`: the unit the LOFT-written C generator
/// (`selfhost/front/cgen.loft`, built) writes from this program's image, in place of the Rust
/// generator's.  `None` when the variable is not set.  A generator that refuses the program,
/// fails or writes nothing is an `Err` naming why — never a fallback to the Rust unit, which
/// would let a refusal pass as a run.  The generator reads the runtime headers from
/// `LOFT_CGEN_RUNTIME`, else the `src/c` of the tree the generator lies in, found from its path
/// at run time: the binary names no directory of the machine that built it, so a build from a
/// checkout and one from an export are the same bytes.  `LOFT_CGEN_IMAGE=<path>` keeps the image.
#[cfg(feature = "mmap")]
pub(crate) fn loft_written_unit(
    data: &loft::data::Data,
    stores: &loft::database::Stores,
) -> Option<Result<String, String>> {
    let generator = std::env::var("LOFT_CGEN").ok().filter(|g| !g.is_empty())?;
    let runtime = match std::env::var("LOFT_CGEN_RUNTIME")
        .ok()
        .filter(|r| !r.is_empty())
        .or_else(|| {
            std::path::Path::new(&generator)
                .ancestors()
                .map(|a| a.join("src").join("c"))
                .find(|c| fa::exists(c.join("loft_rt.h")))
                .map(|c| c.to_string_lossy().into_owned())
        }) {
        Some(r) => r,
        None => {
            return Some(Err(format!(
                "LOFT_CGEN: no `src/c` above `{generator}`; set LOFT_CGEN_RUNTIME to the runtime headers"
            )));
        }
    };
    let stem = loft::platform::scratch_dir().join(format!("loft_cgen_{}", std::process::id()));
    let image = format!("{}.store", stem.display());
    let unit = format!("{}.c", stem.display());
    let written = (|| {
        loft::ir_store::save_bundle_with(
            data,
            stores,
            &image,
            &loft::ir_store::bundle_facts(
                data,
                stores,
                loft::c::c_library_facts(data),
                loft::c::host_facts(data, stores),
            ),
        )
        .map_err(|e| format!("the program image could not be written: {e}"))?;
        // `@FR-R-CSplit` runs in a semantics build, and in a shipped one only on request
        // (`LOFT_C_SPLIT_SHIP`): a unit that keeps its functions whole tells the generator so.
        let mut spawn = Spawn::new(Program::os(&generator)).args([&image, &unit, &runtime]);
        if loft::c::functions_whole() && !loft::c::split_shipped() {
            spawn = spawn.env("LOFT_NO_C_SPLIT", "1");
        }
        let out = spawn
            .run(&[])
            .map_err(|e| format!("the C generator {generator} did not start: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let last = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("no message");
            return Err(format!("the loft C generator wrote no unit: {last}"));
        }
        fa::read_to_string(&unit).map_err(|e| format!("the loft C generator's unit: {e}"))
    })();
    // `LOFT_CGEN_IMAGE=<path>`: keep the image the generator read, to run it again by hand
    // (`<generator> <path> <out> --layer bodies`).
    if let Some(keep) = std::env::var_os("LOFT_CGEN_IMAGE") {
        let keep = keep.to_string_lossy().to_string();
        let _ = fa::copy(&image, &keep);
        let _ = fa::copy(format!("{image}.dschema"), format!("{keep}.dschema"));
    }
    for p in [&image, &format!("{image}.dschema"), &unit] {
        let _ = fa::remove_file(p);
    }
    Some(written)
}

/// A build without file-backed stores writes no image, so it has no loft generator to run.
#[cfg(not(feature = "mmap"))]
pub(crate) fn loft_written_unit(
    _data: &loft::data::Data,
    _stores: &loft::database::Stores,
) -> Option<Result<String, String>> {
    std::env::var("LOFT_CGEN")
        .ok()
        .filter(|g| !g.is_empty())
        .map(|_| Err("LOFT_CGEN needs file-backed stores, which this build leaves out".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The unit around a `#c` binding's declaration, as the C writer emits it, with the
    /// `extern` both compilers point at (line 4).
    const CLASH_UNIT: &str = "static inline void n_other(void) {\n}\n\
        LOFT_HOT_INLINE int64_t n_c_memcmp(loft_str a0, loft_str a1, int64_t a2) {\n\
            extern int (memcmp)(const char*, const char*, size_t);\n}\n";

    /// loft#2603 — a binding whose declaration clashes with a system header's is named, with
    /// the header's line, from gcc's report and from clang's alike; any other refusal keeps
    /// the general report.
    #[test]
    fn a_binding_that_clashes_with_a_header_is_named_with_the_headers_line() {
        let gcc = "/t/u.c: In function ‘n_c_memcmp’:\n\
            /t/u.c:4:17: error: conflicting types for ‘memcmp’; have ‘int(const char *, const char *, size_t)’\n\
            \x20   4 |     extern int (memcmp)(const char*, const char*, size_t);\n\
            In file included from /t/u.c:1:\n\
            /usr/include/string.h:75:12: note: previous declaration of ‘memcmp’ with type ‘int(const void *, const void *, long unsigned int)’\n\
            \x20  75 | extern int memcmp (const void *__s1, const void *__s2, size_t __n)\n";
        let clang = "/t/u.c:4:17: error: conflicting types for 'memcmp'\n\
            \x20   4 |     extern int (memcmp)(const char*, const char*, size_t);\n\
            /usr/include/string.h:75:12: note: previous declaration is here\n\
            \x20  75 | extern int memcmp (const void *__s1, const void *__s2, size_t __n)\n";
        for (cc, stderr) in [("gcc", gcc), ("clang", clang)] {
            let msg = binding_clash(CLASH_UNIT, stderr).unwrap_or_else(|| panic!("{cc}: not read"));
            assert!(msg.contains("`#c` binding `c_memcmp`"), "{cc}: {msg}");
            assert!(
                msg.contains(
                    "declares `memcmp` as `int (memcmp)(const char*, const char*, size_t)`"
                ),
                "{cc}: {msg}"
            );
            assert!(
                msg.contains("extern int memcmp (const void *__s1"),
                "{cc}: {msg}"
            );
            assert!(!msg.contains("defect"), "{cc}: {msg}");
        }
        // The same error at a line that is no binding's declaration, and another error.
        let elsewhere = gcc.replace("u.c:4:17", "u.c:2:1");
        assert_eq!(binding_clash(CLASH_UNIT, &elsewhere), None);
        assert_eq!(
            binding_clash(CLASH_UNIT, "/t/u.c:4:5: error: expected ';'\n"),
            None
        );
        // A split build (a per-file build is one): `cc` names a unit's own file and line, and
        // the binding's C name carries its file (`opt::names`); the message gives its name.
        let split = format!(
            "{m}shared*/\nint shared_x;\n\n\n\n{m}file clash.loft*/\n{}",
            CLASH_UNIT.replace("n_c_memcmp(", "n_c_memcmp_medd0037f("),
            m = loft::c::SPLIT_UNIT
        );
        let msg = binding_clash(&split, gcc).expect("the split unit's line is read");
        assert!(msg.contains("`#c` binding `c_memcmp` declares"), "{msg}");
    }

    /// The release tier compiles each `[c] shim` the unit links from the sources it names after
    /// that archive; an archive with no sources named, or a lazy one (not marked
    /// `shim-archive`), stays linked, and every other input passes through in order.
    /// Falsified at c3defa8ff: with the source list not closed at a line that is no link,
    /// the lazy archive's source attached to `libq.a` and replaced it.
    #[test]
    fn a_release_unit_compiles_its_shims_from_their_sources() {
        let c = "/* `[c] shim` of package p, 2 sources */\n/* shim-archive: /s/libp.a */\n\
                 /* link: /s/libp.a */\n/* shim-source: /p/c/a.c */\n/* shim-source: /p/c/b.c */\n\
                 int x;\n/* shim-archive: /s/libq.a */\n/* link: /s/libq.a */\nint y;\n\
                 /* link: /s/liblazy.a */\n/* shim-source: /z/c/z.c */\n";
        let links: Vec<String> = ["-lpq", "/s/libp.a", "/s/libq.a", "/s/liblazy.a"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let shims = marked(c, "shim-archive");
        let (out, sources) = shims_as_sources(c, &links, &shims);
        assert_eq!(
            out,
            ["-lpq", "/p/c/a.c", "/p/c/b.c", "/s/libq.a", "/s/liblazy.a"]
        );
        assert_eq!(sources.len(), 2);
        assert!(sources.contains("/p/c/a.c") && sources.contains("/p/c/b.c"));
    }

    /// A wrapper compiler reports the banner of the one it wraps; the key must still tell
    /// them apart, or a `-DLOFT_VERIFY` wrapper runs the plain compiler's binary.
    #[test]
    fn build_key_tells_a_wrapper_from_the_compiler_it_wraps() {
        let cc = cc_program();
        let wrapper = format!("{cc}-verify-wrapper");
        assert_ne!(
            build_key("int main(void){return 0;}", &cc, &[], &[]),
            build_key("int main(void){return 0;}", &wrapper, &[], &[])
        );
    }

    #[test]
    fn a_cl_compiler_takes_the_flags_in_its_own_spelling() {
        assert_eq!(dialect("cc"), Dialect::Gnu);
        assert_eq!(dialect("/usr/bin/clang"), Dialect::Gnu);
        assert_eq!(dialect("cl"), Dialect::Msvc);
        assert_eq!(dialect("C:/VS/bin/Hostx64/x64/CL.EXE"), Dialect::Msvc);
        assert_eq!(dialect("clang-cl.exe"), Dialect::Msvc);
        let gnu: Vec<String> = [
            "-std=c11",
            "-w",
            "-O1",
            "-DLOFT_CALL_CHAIN",
            "-pthread",
            "-ldl",
            "-lm",
            "-Wall",
            "-Wno-unused-label",
            "-Werror",
            "-O3",
            "-g",
            "shim.lib",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
        assert_eq!(
            msvc_args(&gnu),
            [
                "/std:c11",
                "/W0",
                "/O1",
                "/DLOFT_CALL_CHAIN",
                "/W3",
                "/WX",
                "/O2",
                "/Z7",
                "shim.lib"
            ]
        );
    }

    #[test]
    fn a_system_library_reaches_the_linker_as_its_own_argument() {
        // `c_link_arg_for_soname` writes a versioned system library as `-l:libpq.so.5`; read
        // as a path it carried `.so.` and became `-L` + `-l:-l:libpq.so.5`, linking nothing.
        let none = std::collections::HashSet::new();
        for flag in ["-l:libmariadb.so.3", "-lpq"] {
            let (rpaths, args) =
                link_plan(&[flag.to_string()], &none, &none, Placement::Local, false);
            assert_eq!(args, vec![flag.to_string()], "{flag}");
            assert!(rpaths.is_empty(), "{flag}: {rpaths:?}");
        }
    }

    #[test]
    fn link_lines_are_read_exactly() {
        let c = "/* `[c] shim` of package p, 2 sources */\n/* link: /a/b.a */\nint x;\n\
                 /* link: /c d.c */\n/* not a link: x */\n";
        assert_eq!(
            link_inputs(c),
            vec!["/a/b.a".to_string(), "/c d.c".to_string()]
        );
    }

    #[test]
    fn every_flag_and_the_text_move_the_key() {
        let flags = cc_flags(Tier::Check);
        let base = build_key("int x;", "cc", &flags, &[]);
        assert_eq!(base, build_key("int x;", "cc", &flags, &[]));
        assert_ne!(base, build_key("int y;", "cc", &flags, &[]));
        assert_ne!(
            base,
            build_key("int x;", "cc", &cc_flags(Tier::Release), &[])
        );
        assert_ne!(
            base,
            build_key("int x;", "cc", &flags, &["/nowhere".to_string()])
        );
    }
}

#[cfg(test)]
mod claim_tests {
    use super::{Claim, Turn, claim, fa, publish_object};

    /// @PLN255 E7 — an object one build compiles is no other's to compile, and is there for the
    /// other when the first has kept it.  What a killed build leaves, its file without the lock,
    /// claims nothing; a compile that failed leaves the object to the next build.
    /// @falsified-at 62af339a4d — there was no claim: both builds compile
    #[test]
    fn an_object_is_compiled_by_the_build_that_claims_it() {
        let dir = std::env::temp_dir().join(format!("loft-claim-{}", std::process::id()));
        fa::create_dir_all(&dir).expect("scratch");
        let (cached, o) = (dir.join("unit-1.o"), dir.join("u-1.o"));
        let mine = |t: Turn| match t {
            Turn::Mine(c) => c,
            Turn::Elsewhere => panic!("claimed elsewhere"),
            Turn::Made => panic!("made"),
        };
        let first = mine(claim(&cached, &o));
        assert!(matches!(claim(&cached, &o), Turn::Elsewhere));
        // It failed: nothing is kept, and the next build compiles.
        drop(first);
        let killed: Claim = mine(claim(&cached, &o));
        // It is killed: the lock goes, the file stays.
        let file = killed.file.clone();
        let mut killed = killed;
        killed.lock = None;
        drop(killed);
        assert!(fa::exists(&file), "a killed build leaves its file");
        let next = mine(claim(&cached, &o));
        let built = dir.join("built.o");
        fa::write(&built, "object").expect("compiled");
        publish_object(&built, &cached, &dir);
        drop(next);
        assert!(!fa::exists(&file));
        assert!(matches!(claim(&cached, &o), Turn::Made));
        assert_eq!(fa::read_to_string(&o).expect("taken"), "object");
        let _ = fa::remove_dir_all(&dir);
    }
}
