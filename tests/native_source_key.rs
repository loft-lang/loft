// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @C71 — native libraries compile, scripts interpret.

//! @PLN166 B3 — the source-keyed native fast path: a native run of an unchanged program
//! execs its cached binary without parsing, and NOTHING that would change the binary is
//! ever served from that key.  A wrong key here serves a stale binary in silence, so every
//! cell asserts the program's answer, not only the marker: the value printed is the fact,
//! `LOFT_TIMING`'s `native_source_key=` line says which path answered.
//!
//! Each cell runs `target/debug/loft --native` with the program cache on (`LOFT_NO_CACHE`
//! removed, so an exported kill switch cannot turn it off) in a private cache root.

// The fast path is off on Windows by design (`main.rs`: DLL staging reads the parse), so its
// hit/miss cells run everywhere else, and one cell measures the decline there.  The helpers
// only those cells use are dead on Windows.
#![cfg_attr(windows, allow(dead_code))]

use loft::file_access as fa;
use std::path::{Path, PathBuf};

fn loft_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}
fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// A private root per cell: the script, its `.loft/cache` and the program cache all live
/// under it, so cells never share a sidecar.
fn fresh_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("loft_nsk_{tag}_{}", std::process::id()));
    let _ = fa::remove_dir_all(&root);
    fa::create_dir_all(&root).expect("root");
    root
}

struct Run {
    ok: bool,
    stdout: String,
    stderr: String,
}

impl Run {
    /// Which cache layer answered: `hit` / `miss` / `off` from the fast path's own line.
    fn source_key(&self) -> &str {
        self.marker("native_source_key=")
    }
    /// The binary cache's verdict (absent on a source-key hit, which never reaches it): the C
    /// build's `[loft-timing] binary-c <name> cache=` line, or the rustc build's
    /// `native_binary_cache=` marker.
    fn binary_cache(&self) -> &str {
        if let Some(l) = self.stderr.lines().find(|l| l.contains("binary-c "))
            && let Some(at) = l.find("cache=")
        {
            let rest = &l[at + "cache=".len()..];
            return &rest[..rest.find(' ').unwrap_or(rest.len())];
        }
        self.marker("native_binary_cache=")
    }
    /// Did this run launch the compiler?  A run that executes a cached binary or interprets
    /// must not: the launch costs more than the rest of a warm start.  The C build says so
    /// with its `binary-c … cache=miss` line, the rustc build with its probe (`rustc_probe=`).
    fn probed_rustc(&self) -> bool {
        self.stderr.contains("rustc_probe=")
            || self
                .stderr
                .lines()
                .any(|l| l.contains("binary-c") && l.contains("cache=miss"))
    }
    fn marker(&self, key: &str) -> &str {
        let Some(at) = self.stderr.find(key) else {
            return "(absent)";
        };
        let rest = &self.stderr[at + key.len()..];
        &rest[..rest.find([' ', '\n']).unwrap_or(rest.len())]
    }
}

fn run_with(root: &Path, script: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.args(args).arg(script).current_dir(workspace_root());
    // A switch inherited from the harness's own environment would decline the fast path
    // in every cell and read as a red.  Strip them all, then set the cell's own.
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("LOFT_") {
            cmd.env_remove(&k);
        }
    }
    // The source key is the rustc writer's fast path (`--native` builds through the C by
    // default, @PLN203 C9), so the cells ask for that writer by name.
    // These cells read the binary cache beside the program and expect a first run to
    // compile, so they keep their own cache, not the harness's shared one.
    // The key serves a whole-program build: `--native` builds per file by default, and a
    // per-file build reads headers no source key holds, so it parses every run
    // (SPLIT_BUILD.md § The per-file build).
    cmd.env_remove("LOFT_NO_CACHE")
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .env("LOFT_PER_FILE", "0")
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("LOFT_TIMING", "1")
        .env("LOFT_TIMEOUT", "300");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("failed to invoke the loft binary");
    Run {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn run(root: &Path, script: &Path) -> Run {
    run_with(root, script, &["--native"], &[])
}

/// Two runs: the first compiles and publishes, the second must be the source-key hit.
fn warm_to_a_hit(root: &Path, script: &Path, want: &str) {
    let cold = run(root, script);
    assert!(
        cold.ok && cold.stdout.contains(want),
        "cold run: {}{}",
        cold.stdout,
        cold.stderr
    );
    assert_eq!(
        cold.source_key(),
        "miss",
        "a first run has no sidecar: {}",
        cold.stderr
    );
    // The control for the warm run's assertion below: a run that compiles asks rustc, and
    // says so — so an absent line is the probe not happening, not the instrument missing.
    assert!(
        cold.probed_rustc(),
        "a compiling run must report its rustc probe: {}",
        cold.stderr
    );
    let warm = run(root, script);
    assert!(
        warm.ok && warm.stdout.contains(want),
        "warm run: {}{}",
        warm.stdout,
        warm.stderr
    );
    assert_eq!(
        warm.source_key(),
        "hit",
        "the second run of an unchanged program must be served by its source key: {}",
        warm.stderr
    );
    assert!(
        !warm.probed_rustc(),
        "executing a cached binary must not launch rustc: {}",
        warm.stderr
    );
}

fn sidecar_of(root: &Path) -> PathBuf {
    let dir = root.join("cache").join("loft");
    let mut found: Vec<PathBuf> = fa::read_dir(&dir)
        .expect("program cache dir")
        .into_iter()
        .map(|e| e.os_spelling())
        .filter(|p| fa::has_extension(p, "native"))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "one sidecar under {}: {found:?}",
        dir.display()
    );
    found.remove(0)
}

/// Every compiled program in the script directory's binary cache.
fn cached_binaries_of(root: &Path) -> Vec<PathBuf> {
    let dir = root.join(".loft").join("cache");
    fa::read_dir(&dir)
        .expect("binary cache dir")
        .into_iter()
        .map(|e| e.os_spelling())
        .filter(|p| fa::file_name(p).is_some_and(|n| n.starts_with("native-")))
        .collect()
}

/// The binary the last run published or executed: a reuse touches its entry, so the most
/// recently modified one is the binary that run used.
fn cached_binary_of(root: &Path) -> PathBuf {
    let found = cached_binaries_of(root);
    assert!(
        !found.is_empty(),
        "no cached binary under {}",
        root.display()
    );
    found
        .into_iter()
        .max_by_key(|p| fa::metadata(p).and_then(|m| m.modified()).ok())
        .unwrap()
}

const PROG_30: &str = "fn main() {\n  v = [5, 10, 15];\n  println(\"sum={v[0]+v[1]+v[2]}\");\n}\n";
const PROG_100: &str = "fn main() {\n  v = [5, 10, 85];\n  println(\"sum={v[0]+v[1]+v[2]}\");\n}\n";

/// Cells 1, 3, 9, 10, 11: an unchanged program is served from its source key; a comment-only
/// edit misses the key but still skips rustc; a sidecar whose binary is gone, whose text is
/// garbage, or whose fingerprint was altered is a miss and never a crash — and each of those
/// heals into a hit on the run after.
// approved exemption: the source-keyed fast path is off on Windows by design (main.rs: DLL staging reads the parse); Windows substitute: `the_fast_path_declines_on_windows`
#[cfg(not(windows))]
#[test]
fn an_unchanged_program_is_served_from_its_source_key_and_every_damaged_sidecar_misses() {
    let root = fresh_root("unchanged");
    let script = root.join("prog.loft");
    fa::write(&script, PROG_30).expect("script");
    warm_to_a_hit(&root, &script, "sum=30");

    // Cell 3 — a comment-only edit: the sources moved, so the source key misses and the
    // run re-keys.  (Whether the binary cache then hits is the live tier's question, not
    // this key's: a `--native` build embeds the program's source, so it recompiles.)
    fa::write(&script, format!("{PROG_30}// a comment\n")).expect("edit");
    let r = run(&root, &script);
    assert!(
        r.ok && r.stdout.contains("sum=30"),
        "{}{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(
        r.source_key(),
        "miss",
        "an edited source is a new key: {}",
        r.stderr
    );
    let r = run(&root, &script);
    assert_eq!(
        r.source_key(),
        "hit",
        "re-keyed after the edit: {}",
        r.stderr
    );

    // Cell 9 — the binary the sidecar names is gone.
    fa::remove_file(cached_binary_of(&root)).expect("remove binary");
    let r = run(&root, &script);
    assert!(
        r.ok && r.stdout.contains("sum=30"),
        "{}{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(
        r.source_key(),
        "miss",
        "a missing binary is a miss: {}",
        r.stderr
    );
    assert_eq!(r.binary_cache(), "miss", "…and a recompile: {}", r.stderr);
    let r = run(&root, &script);
    assert_eq!(
        r.source_key(),
        "hit",
        "republished and re-keyed: {}",
        r.stderr
    );

    // Cell 10 — garbage, then a truncated sidecar.
    let sidecar = sidecar_of(&root);
    let good = fa::read_to_string(&sidecar).expect("sidecar");
    assert_eq!(good.lines().count(), 4, "sig / fp / bin / man: {good}");
    fa::write(&sidecar, "not a sidecar\n").expect("garbage");
    let r = run(&root, &script);
    assert!(
        r.ok && r.stdout.contains("sum=30"),
        "{}{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(r.source_key(), "miss", "garbage is a miss: {}", r.stderr);
    let r = run(&root, &script);
    assert_eq!(
        r.source_key(),
        "hit",
        "rewritten after garbage: {}",
        r.stderr
    );
    let two_lines: String = good.lines().take(3).map(|l| format!("{l}\n")).collect();
    fa::write(&sidecar, two_lines).expect("truncate");
    let r = run(&root, &script);
    assert_eq!(
        r.source_key(),
        "miss",
        "a truncated sidecar is a miss: {}",
        r.stderr
    );

    // Cell 11 — the fingerprint line altered by hand: another flag set's binary.
    let r = run(&root, &script);
    assert_eq!(r.source_key(), "hit", "{}", r.stderr);
    let good = fa::read_to_string(&sidecar).expect("sidecar");
    let altered = good.replace("\nfp ", "\nfp 0");
    assert_ne!(altered, good);
    fa::write(&sidecar, altered).expect("alter");
    let r = run(&root, &script);
    assert_eq!(
        r.source_key(),
        "miss",
        "a foreign fingerprint is a miss: {}",
        r.stderr
    );
    assert!(
        r.ok && r.stdout.contains("sum=30"),
        "{}{}",
        r.stdout,
        r.stderr
    );

    let _ = fa::remove_dir_all(&root);
}

/// Cell 2 — THE cell: an edit that changes the program is never answered by the old binary.
// approved exemption: the source-keyed fast path is off on Windows by design (main.rs: DLL staging reads the parse); Windows substitute: `the_fast_path_declines_on_windows`
#[cfg(not(windows))]
#[test]
fn an_edit_that_changes_the_program_is_never_served_stale() {
    let root = fresh_root("edit");
    let script = root.join("prog.loft");
    fa::write(&script, PROG_30).expect("script");
    warm_to_a_hit(&root, &script, "sum=30");
    fa::write(&script, PROG_100).expect("edit");
    let r = run(&root, &script);
    assert!(r.ok, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("sum=100"),
        "the edited program's answer, never the cached binary's: {}{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(r.source_key(), "miss", "{}", r.stderr);
    assert_eq!(
        r.binary_cache(),
        "miss",
        "new Rust, new binary: {}",
        r.stderr
    );
    let r = run(&root, &script);
    assert!(
        r.stdout.contains("sum=100") && r.source_key() == "hit",
        "{}{}",
        r.stdout,
        r.stderr
    );
    let _ = fa::remove_dir_all(&root);
}

/// Cell 2b — the program manifest is SHARED with the interpreter: an `--interpret` run of
/// an edited source re-validates and rewrites it for the new source, so a sidecar that only
/// asked "is the manifest current?" execs the OLD binary on the next native run.  The
/// sidecar names the manifest it was built beside.
// approved exemption: the source-keyed fast path is off on Windows by design (main.rs: DLL staging reads the parse); Windows substitute: `the_fast_path_declines_on_windows`
#[cfg(not(windows))]
#[test]
fn an_interpret_run_between_two_native_runs_never_serves_the_old_binary() {
    let root = fresh_root("interleave");
    let script = root.join("prog.loft");
    fa::write(&script, PROG_30).expect("script");
    warm_to_a_hit(&root, &script, "sum=30");
    fa::write(&script, PROG_100).expect("edit");
    let i = run_with(&root, &script, &["--interpret"], &[]);
    assert!(
        i.ok && i.stdout.contains("sum=100"),
        "{}{}",
        i.stdout,
        i.stderr
    );
    assert!(
        !i.probed_rustc(),
        "an interpreted run links nothing and must not launch rustc: {}",
        i.stderr
    );
    let r = run(&root, &script);
    assert!(
        r.ok && r.stdout.contains("sum=100"),
        "the edited program's answer, never the binary of the source the interpreter replaced: {}{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(r.source_key(), "miss", "{}", r.stderr);
    let r = run(&root, &script);
    assert!(
        r.stdout.contains("sum=100") && r.source_key() == "hit",
        "re-keyed beside the interpreter's manifest: {}{}",
        r.stdout,
        r.stderr
    );
    let _ = fa::remove_dir_all(&root);
}

/// Cell 12 — a source-key hit says what the cold run said: the parse did not run, so its
/// diagnostics are replayed from the manifest, through the same renderer.
// approved exemption: the source-keyed fast path is off on Windows by design (main.rs: DLL staging reads the parse); Windows substitute: `the_fast_path_declines_on_windows`
#[cfg(not(windows))]
#[test]
fn a_source_key_hit_renders_the_cold_runs_diagnostics() {
    let root = fresh_root("diag");
    let script = root.join("prog.loft");
    fa::write(
        &script,
        "struct DfPlayer { name: text, health: integer }\nfn main() {\n  p = DfPlayer { name: \"Bob\" };\n  println(\"{p.name}\");\n}\n",
    )
    .expect("script");
    let cold = run(&root, &script);
    assert!(
        cold.ok && cold.stdout.contains("Bob"),
        "{}{}",
        cold.stdout,
        cold.stderr
    );
    assert!(
        cold.stderr.contains("omitted-field-zero"),
        "the cold run must produce the advice this compares: {}",
        cold.stderr
    );
    let warm = run(&root, &script);
    assert_eq!(warm.source_key(), "hit", "{}", warm.stderr);
    let strip = |s: &str| -> String {
        s.lines()
            // Timing lines, both spellings: a cold run reports its binary compile (a miss)
            // that a warm hit never does.
            .filter(|l| !l.starts_with("LOFT_TIMING") && !l.starts_with("[loft-timing]"))
            .map(|l| format!("{l}\n"))
            .collect()
    };
    assert_eq!(
        strip(&cold.stderr),
        strip(&warm.stderr),
        "a source-key hit must render what the cold run rendered"
    );
    let _ = fa::remove_dir_all(&root);
}

/// Cell 5 — a flag that changes the binary is a different key: `--ship` after
/// `--native` misses (and, since the binary cache keeps one entry per program, so does the
/// `--native` run after it), and each answers correctly.
// approved exemption: the source-keyed fast path is off on Windows by design (main.rs: DLL staging reads the parse); Windows substitute: `the_fast_path_declines_on_windows`
#[cfg(not(windows))]
#[test]
fn a_flag_that_changes_the_binary_is_a_different_key() {
    let root = fresh_root("flag");
    let script = root.join("prog.loft");
    fa::write(&script, PROG_30).expect("script");
    warm_to_a_hit(&root, &script, "sum=30");
    let r = run_with(&root, &script, &["--ship"], &[]);
    assert!(
        r.ok && r.stdout.contains("sum=30"),
        "{}{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(
        r.source_key(),
        "miss",
        "a release build is another binary: {}",
        r.stderr
    );
    assert_eq!(r.binary_cache(), "miss", "{}", r.stderr);
    let r = run_with(&root, &script, &["--ship"], &[]);
    assert_eq!(
        r.source_key(),
        "hit",
        "the release key, re-run: {}",
        r.stderr
    );
    let r = run(&root, &script);
    assert!(
        r.ok && r.stdout.contains("sum=30"),
        "{}{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(
        r.source_key(),
        "miss",
        "back to the semantics build: {}",
        r.stderr
    );
    let _ = fa::remove_dir_all(&root);
}

/// The same program at a second path in the same directory is the same binary: a
/// test/semantics build holds no path in its code (the driver passes it at run time), so
/// the second run compiles nothing (the C, which writes the path into its unit, builds the
/// second path's own binary), and the failure it reports still names ITS OWN file.
/// Both halves matter: sharing the binary while reporting the first file's path would
/// be a wrong answer served from the cache.
// approved exemption: the source-keyed fast path is off on Windows by design (main.rs: DLL staging reads the parse); Windows substitute: `the_fast_path_declines_on_windows`
#[cfg(not(windows))]
#[test]
fn the_same_program_at_two_paths_is_one_binary_naming_its_own_file() {
    let root = fresh_root("twopath");
    let prog = "fn main() {\n  println(\"v=7\");\n  assert(1 == 2, \"boom\");\n}\n";
    let a = root.join("first.loft");
    let b = root.join("second.loft");
    fa::write(&a, prog).expect("script a");
    fa::write(&b, prog).expect("script b");
    let ra = run(&root, &a);
    assert!(
        ra.stdout.contains("v=7") && ra.stderr.contains("first.loft:3"),
        "{}{}",
        ra.stdout,
        ra.stderr
    );
    assert_eq!(ra.binary_cache(), "miss", "{}", ra.stderr);
    let rb = run(&root, &b);
    assert!(
        rb.stdout.contains("v=7") && rb.stderr.contains("second.loft:3"),
        "the second path reports its own file: {}{}",
        rb.stdout,
        rb.stderr
    );
    assert!(
        !rb.stderr.contains("first.loft"),
        "the first path leaked into the second run: {}",
        rb.stderr
    );
    // A build that holds no path is one binary for both paths.  The C writes the source path
    // into the unit (its assert and frame sites), so there the second path is a binary of its
    // own; the half that keeps the answer right — each run names its own file — holds either
    // way.
    let binaries = cached_binaries_of(&root).len();
    assert!(
        (rb.binary_cache() == "hit" && binaries == 1)
            || (rb.binary_cache() == "miss" && binaries == 2),
        "the second path is the first's binary, or a binary of its own ({binaries} cached): {}",
        rb.stderr
    );
    let _ = fa::remove_dir_all(&root);
}

/// Cells 7, 8 — a `LOFT_*` switch outside the inert list declines the path (a codegen
/// switch changes the Rust), and the P254 kill switch turns every native cache off.
// approved exemption: the source-keyed fast path is off on Windows by design (main.rs: DLL staging reads the parse); Windows substitute: `the_fast_path_declines_on_windows`
#[cfg(not(windows))]
#[test]
fn a_switch_in_the_environment_declines_the_fast_path() {
    let root = fresh_root("env");
    let script = root.join("prog.loft");
    fa::write(&script, PROG_30).expect("script");
    warm_to_a_hit(&root, &script, "sum=30");
    let default_binary = cached_binary_of(&root);
    let r = run_with(
        &root,
        &script,
        &["--native"],
        &[("LOFT_NO_VECTOR_HOIST", "1")],
    );
    assert!(
        r.ok && r.stdout.contains("sum=30"),
        "{}{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(
        r.source_key(),
        "off",
        "a codegen switch declines the path: {}",
        r.stderr
    );
    // …and leaves the default program's key alone: the switch run's binary is recorded
    // under its own environment, so the default run after it must not execute it (it did:
    // the two shared one sidecar, and an A/B of a switch compared the switch arm with
    // itself; loft#1697).  Both binaries stay in the cache, so the default run is a hit,
    // and the binary it touched is the default build's, not the switch build's.
    assert_eq!(cached_binaries_of(&root).len(), 2, "one binary per build");
    let switch_binary = cached_binary_of(&root);
    assert_ne!(
        default_binary, switch_binary,
        "the switch changes the binary"
    );
    let r = run(&root, &script);
    assert_eq!(
        cached_binary_of(&root),
        default_binary,
        "a default run is never served the switch run's binary: {}",
        r.stderr
    );
    assert_eq!(
        r.source_key(),
        "hit",
        "the default program's key survives the switch run: {}",
        r.stderr
    );
    let r = run_with(
        &root,
        &script,
        &["--native"],
        &[("LOFT_NATIVE_NO_CACHE", "1")],
    );
    assert!(
        r.ok && r.stdout.contains("sum=30"),
        "{}{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(
        r.source_key(),
        "off",
        "the kill switch declines it: {}",
        r.stderr
    );
    assert_eq!(
        r.binary_cache(),
        "miss",
        "…and the binary cache: {}",
        r.stderr
    );
    // An inert variable does not decline it.
    let r = run(&root, &script);
    assert!(r.ok, "{}{}", r.stdout, r.stderr);
    let r = run_with(
        &root,
        &script,
        &["--native"],
        &[("LOFT_MEMORY_LIMIT", "512M")],
    );
    assert_eq!(
        r.source_key(),
        "hit",
        "a run-time bound is inert: {}",
        r.stderr
    );
    let _ = fa::remove_dir_all(&root);
}

/// Cell 4 — an edited stdlib is never served from the source key.  A scratch copy of
/// `default/` (via `--path`) carries one probe function; the key is warmed, the probe
/// changed, and the next run must answer with the new value.
// approved exemption: the source-keyed fast path is off on Windows by design (main.rs: DLL staging reads the parse); Windows substitute: `the_fast_path_declines_on_windows`
#[cfg(not(windows))]
#[test]
fn an_edited_stdlib_is_never_served_from_the_source_key() {
    let root = fresh_root("stdlib");
    let dflt = root.join("default");
    fa::create_dir_all(&dflt).expect("scratch default/");
    for e in fa::read_dir(workspace_root().join("default")).expect("default/") {
        let p = e.os_spelling();
        if fa::has_extension(&p, "loft") {
            fa::copy(&p, dflt.join(fa::file_name(&p).expect("name"))).expect("copy");
        }
    }
    let probe = dflt.join("99_b3_probe.loft");
    fa::write(&probe, "pub fn b3probe() -> integer { 1 }\n").expect("probe");
    let script = root.join("prog.loft");
    fa::write(&script, "fn main() { println(\"v={b3probe()}\"); }\n").expect("script");
    let path = root.to_string_lossy().into_owned();
    let args = ["--path", path.as_str(), "--native"];
    let cold = run_with(&root, &script, &args, &[]);
    assert!(
        cold.ok && cold.stdout.contains("v=1"),
        "{}{}",
        cold.stdout,
        cold.stderr
    );
    let warm = run_with(&root, &script, &args, &[]);
    assert_eq!(warm.source_key(), "hit", "{}", warm.stderr);
    fa::write(&probe, "pub fn b3probe() -> integer { 2 }\n").expect("edit");
    let r = run_with(&root, &script, &args, &[]);
    assert!(r.ok, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("v=2"),
        "an edited stdlib must be re-read, never the cached binary: {}{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(r.source_key(), "miss", "{}", r.stderr);
    let _ = fa::remove_dir_all(&root);
}

/// Cell 6 — an edited `--lib` dependency is never served from the source key.
// approved exemption: the source-keyed fast path is off on Windows by design (main.rs: DLL staging reads the parse); Windows substitute: `the_fast_path_declines_on_windows`
#[cfg(not(windows))]
#[test]
fn an_edited_library_is_never_served_from_the_source_key() {
    let root = fresh_root("lib");
    let lib = root.join("lib");
    fa::create_dir_all(&lib).expect("lib dir");
    let dep = lib.join("b3dep.loft");
    fa::write(&dep, "pub fn dep_value() -> integer { 28 }\n").expect("dep");
    let script = root.join("prog.loft");
    fa::write(
        &script,
        "use b3dep::*;\nfn main() { println(\"d={dep_value()}\"); }\n",
    )
    .expect("script");
    let libs = lib.to_string_lossy().into_owned();
    let args = ["--lib", libs.as_str(), "--native"];
    let cold = run_with(&root, &script, &args, &[]);
    assert!(
        cold.ok && cold.stdout.contains("d=28"),
        "{}{}",
        cold.stdout,
        cold.stderr
    );
    let warm = run_with(&root, &script, &args, &[]);
    assert_eq!(warm.source_key(), "hit", "{}", warm.stderr);
    fa::write(&dep, "pub fn dep_value() -> integer { 777 }\n").expect("edit");
    let r = run_with(&root, &script, &args, &[]);
    assert!(r.ok, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("d=777"),
        "an edited library must be re-read, never the cached binary: {}{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(r.source_key(), "miss", "{}", r.stderr);
    let _ = fa::remove_dir_all(&root);
}

/// Cell 6b — a library a per-file build placed from its header is a source of the key as a
/// parsed one is: once the program's own file is edited, the next build places the library
/// instead of parsing it, and the binary that build makes must still miss when the library
/// changes.  Answers by hand: `dep_value()` is 28 until it is edited to 777.
/// @falsified-at: 1e9b1d864b with a placed file left out of the sources — the run after the
///   library's edit was served `d=28 b` from the key.
// approved exemption: the source-keyed fast path is off on Windows by design (main.rs: DLL staging reads the parse); Windows substitute: `the_fast_path_declines_on_windows`
#[cfg(not(windows))]
#[test]
fn a_placed_library_edited_is_never_served_from_the_source_key() {
    let root = fresh_root("placed");
    let lib = root.join("lib");
    fa::create_dir_all(&lib).expect("lib dir");
    let dep = lib.join("b3placed.loft");
    fa::write(&dep, "pub fn dep_value() -> integer { 28 }\n").expect("dep");
    let script = root.join("prog.loft");
    let prog = |tag: &str| {
        format!("use b3placed::*;\nfn main() {{ println(\"d={{dep_value()}} {tag}\"); }}\n")
    };
    fa::write(&script, prog("a")).expect("script");
    let libs = lib.to_string_lossy().into_owned();
    let args = ["--lib", libs.as_str(), "--native"];
    let answer = |want: &str, key: &str| {
        let r = run_with(&root, &script, &args, &[]);
        assert!(
            r.ok && r.stdout.contains(want),
            "{want}: {}{}",
            r.stdout,
            r.stderr
        );
        assert_eq!(r.source_key(), key, "{want}: {}", r.stderr);
    };
    answer("d=28 a", "miss");
    // A source edited within the second its header was written in reads as older than it.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fa::write(&script, prog("b")).expect("edit the program");
    answer("d=28 b", "miss");
    answer("d=28 b", "hit");
    fa::write(&dep, "pub fn dep_value() -> integer { 777 }\n").expect("edit the library");
    answer("d=777 b", "miss");
    let _ = fa::remove_dir_all(&root);
}

/// On Windows the fast path declines — it answers `off`, never `hit` — and the program still
/// answers through the slow path, twice in a row.
#[cfg(windows)]
#[test]
fn the_fast_path_declines_on_windows() {
    let root = fresh_root("windows");
    let script = root.join("prog.loft");
    fa::write(&script, PROG_30).expect("script");
    for pass in ["cold", "warm"] {
        let r = run(&root, &script);
        assert!(
            r.ok && r.stdout.contains("sum=30"),
            "{pass}: {}{}",
            r.stdout,
            r.stderr
        );
        assert_eq!(r.source_key(), "off", "{pass}: {}", r.stderr);
    }
    let _ = fa::remove_dir_all(&root);
}
