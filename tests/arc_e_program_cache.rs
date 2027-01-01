// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @PLN11 arc E — the whole-program startup cache, end-to-end.
//!
//! With the cache on (the default; `LOFT_NO_CACHE=1` is the cold reference) a cold run caches the ENTIRE parsed program (stdlib +
//! the script's lazily-loaded libs + user file) keyed on the script path, and a
//! warm run mmaps it and skips ALL parsing.  A drift manifest of every parsed
//! source's content hash invalidates the bundle whenever any input changes.

use loft::file_access as fa;

fn loft_bin() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}
fn workspace_root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Run the binary on `script`, optionally with the whole-program cache enabled
/// at `cache_dir` (`XDG_CACHE_HOME`).  Returns `(success, stdout)`.
fn run(script: &std::path::Path, cache_dir: Option<&std::path::Path>) -> (bool, String) {
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.arg("--interpret")
        .arg(script)
        .current_dir(workspace_root())
        .env_remove("LOFT_STDLIB_CACHE");
    if let Some(dir) = cache_dir {
        cmd.env_remove("LOFT_NO_CACHE").env("XDG_CACHE_HOME", dir);
    } else {
        cmd.env("LOFT_NO_CACHE", "1");
    }
    let out = cmd.output().expect("failed to invoke loft binary");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn program_cache_cold_warm_then_drift() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_arce_{pid}.loft"));
    let write = |body: &str| fa::write(&script, body).expect("write script");
    write("fn main() {\n  v = [5, 10, 15];\n  print(\"sum={v[0]+v[1]+v[2]}\\n\");\n}\n");
    let cache_dir = tmp.join(format!("loft_arce_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache_dir);

    // 1. Cache off.
    let (ok_off, out_off) = run(&script, None);
    assert!(ok_off, "cache-off run failed: {out_off}");
    assert!(out_off.contains("sum=30"), "off output: {out_off}");

    // 2. Cold — parses then writes a whole-program bundle + manifest.
    let (ok_cold, out_cold) = run(&script, Some(&cache_dir));
    assert!(ok_cold, "cold run failed: {out_cold}");
    let dir = cache_dir.join("loft");
    let has = |ext: &str| {
        fa::read_dir(&dir)
            .ok()
            .into_iter()
            .flatten()
            .any(|e| fa::has_extension(&e, ext))
    };
    assert!(
        has("store") && has("manifest"),
        "cold run must write bundle + manifest"
    );

    // 3. Warm — mmaps the whole program, skips all parsing.
    let (ok_warm, out_warm) = run(&script, Some(&cache_dir));
    assert!(ok_warm, "warm run failed: {out_warm}");
    assert_eq!(out_off, out_cold, "cold differs from off");
    assert_eq!(out_off, out_warm, "warm differs from off");

    // 4. Drift — edit the script; the manifest hash mismatches → reparse, new output.
    write("fn main() {\n  v = [5, 10, 100];\n  print(\"sum={v[0]+v[1]+v[2]}\\n\");\n}\n");
    let (ok_drift, out_drift) = run(&script, Some(&cache_dir));
    assert!(ok_drift, "drift run failed: {out_drift}");
    assert!(
        out_drift.contains("sum=115"),
        "drift must reparse → 115, got: {out_drift}"
    );

    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache_dir);
}

/// @C133 — a development build is cached like an installed one, and `LOFT_NO_CACHE=1` is the
/// one switch that turns the cache off.  The binary under test lives in a Cargo `target/`
/// tree, which is exactly the build the cache used to skip; with nothing set it writes a
/// bundle, and with the switch it reads and writes none.
#[test]
fn a_development_build_caches_unless_told_not_to() {
    let bin = loft_bin();
    assert!(
        bin.components()
            .any(|c| c.as_os_str() == "debug" || c.as_os_str() == "release"),
        "the premise: the binary under test is a development build: {bin:?}"
    );
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_c133_{pid}.loft"));
    fa::write(&script, "fn main() {\n  print(\"c133={6 * 7}\\n\");\n}\n").expect("script");
    let bundles = |root: &std::path::Path| {
        fa::read_dir(root.join("loft"))
            .ok()
            .into_iter()
            .flatten()
            .filter(|e| fa::has_extension(e, "store"))
            .count()
    };
    let run_in = |root: &std::path::Path, off: bool| {
        let _ = fa::remove_dir_all(root);
        let mut cmd = loft::platform::process::harness_command(&bin);
        cmd.arg("--interpret")
            .arg(&script)
            .env("XDG_CACHE_HOME", root)
            .env_remove("LOFT_STDLIB_CACHE")
            .env_remove("CARGO_MANIFEST_DIR");
        if off {
            cmd.env("LOFT_NO_CACHE", "1");
        } else {
            cmd.env_remove("LOFT_NO_CACHE");
        }
        let out = cmd.output().expect("invoke loft");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("c133=42"),
            "the program's answer, off={off}"
        );
        bundles(root)
    };
    let on = tmp.join(format!("loft_c133_on_{pid}"));
    let off = tmp.join(format!("loft_c133_off_{pid}"));
    assert!(run_in(&on, false) > 0, "the default must write a bundle");
    assert_eq!(run_in(&off, true), 0, "LOFT_NO_CACHE=1 must write none");
    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&on);
    let _ = fa::remove_dir_all(&off);
}

/// #358 — a no-`main` script (the zero-param test-fn fallback) must execute on
/// WARM cache loads too.  The fallback iterates `start_def..definitions()`, and
/// a warm load restores stdlib + user defs in one table before `start_def` is
/// taken — pre-fix the range was empty, so the first run worked and every later
/// run was a silent no-op (exit 0, no output).  The fix persists the boundary
/// as a `udef` manifest line and replays it on warm loads.
#[test]
fn no_main_script_executes_on_warm_load() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_358_{pid}.loft"));
    fa::write(
        &script,
        "fn check_me() {\n    println(\"hello from check_me\");\n}\n",
    )
    .expect("write script");
    let cache_dir = tmp.join(format!("loft_358_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache_dir);

    // Cold run parses, executes the fallback, and writes the bundle.
    let (ok_cold, out_cold) = run(&script, Some(&cache_dir));
    assert!(ok_cold, "cold run failed: {out_cold}");
    assert!(
        out_cold.contains("hello from check_me"),
        "cold output: {out_cold}"
    );

    // Warm runs must produce the same output — pre-fix they were silent no-ops.
    for nth in ["first", "second"] {
        let (ok_warm, out_warm) = run(&script, Some(&cache_dir));
        assert!(ok_warm, "{nth} warm run failed: {out_warm}");
        assert_eq!(
            out_cold, out_warm,
            "{nth} warm run of a no-main script must execute the test-fn fallback (#358)"
        );
    }

    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache_dir);
}

/// @PLN11 G2/M6 — the manifest's build-signature line invalidates a stale
/// bundle on a (simulated) binary upgrade.  Without it, a bundle written by an
/// older build would be warm-loaded by a newer one whose store layout/codegen
/// differs — a silent stale-load.  We simulate the upgrade by rewriting the
/// manifest's `sig ` line; the next run must reparse (cache miss), not load the
/// stale bundle, and still produce correct output.
#[test]
fn manifest_build_signature_invalidates_stale_bundle() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_sig_{pid}.loft"));
    fa::write(&script, "fn main() { print(\"answer={6*7}\\n\"); }\n").expect("write script");
    let cache_dir = tmp.join(format!("loft_sig_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache_dir);

    // Cold run primes the bundle + a manifest whose first line is `sig <build>`.
    let (ok_cold, _) = run(&script, Some(&cache_dir));
    assert!(ok_cold, "cold run failed");
    let dir = cache_dir.join("loft");
    let manifest = fa::read_dir(&dir)
        .expect("cache dir")
        .into_iter()
        .map(|e| e.os_spelling())
        .find(|p| fa::has_extension(p, "manifest"))
        .expect("manifest written");
    let text = fa::read_to_string(&manifest).expect("read manifest");
    assert!(
        text.starts_with("sig "),
        "manifest must start with the sig line: {text:?}"
    );

    // Simulate a binary upgrade: clobber the sig line with a different build.
    let body: String = text.lines().skip(1).map(|l| format!("{l}\n")).collect();
    fa::write(&manifest, format!("sig STALE-OTHER-BUILD\n{body}")).expect("tamper manifest");

    // Next run must treat it as a cache miss (reparse) and still be correct —
    // NOT warm-load the now-"foreign" bundle.
    let (ok, out) = run(&script, Some(&cache_dir));
    assert!(ok, "run after sig mismatch failed: {out}");
    assert!(
        out.contains("answer=42"),
        "must reparse to correct output: {out}"
    );

    // And it should have re-saved a manifest with THIS build's real signature.
    let restored = fa::read_to_string(&manifest).expect("read manifest");
    assert!(
        !restored.contains("STALE-OTHER-BUILD"),
        "a cold reparse should overwrite the stale-sig manifest"
    );

    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache_dir);
}

/// @PLN11 — regression: a `#cwd` program's parse-time path-resolution mode must
/// survive a warm load.  `#cwd` flips `program_relative` to false (cwd-relative)
/// at parse time; a warm load skips parsing, so without the manifest's `prel`
/// line the mode reverted to the program-relative default and `file()` resolved
/// against the program's own dir — the bug that made the indexer scan nothing on
/// a cached run.  The program checks `Cargo.toml` relative to cwd (= workspace
/// root, set by `run`): cwd-relative finds it (`found=true`), program-relative
/// looks in the script's /tmp dir (`found=false`).
#[test]
fn cwd_directive_survives_warm_load() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_cwd_{pid}.loft"));
    fa::write(
        &script,
        "#cwd\nfn main() {\n  found = file(\"Cargo.toml\").format != Format.NotExists;\n  print(\"found={found}\\n\");\n}\n",
    )
    .expect("write script");
    let cache_dir = tmp.join(format!("loft_cwd_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache_dir);

    // Cache-off baseline: `#cwd` resolves cwd-relative → finds the repo Cargo.toml.
    let (ok_off, out_off) = run(&script, None);
    assert!(ok_off, "cache-off failed: {out_off}");
    assert!(
        out_off.contains("found=true"),
        "#cwd must resolve cwd-relative (found Cargo.toml): {out_off}"
    );

    // Cold parses the `#cwd` directive; warm skips parsing and must restore the mode.
    let (ok_cold, out_cold) = run(&script, Some(&cache_dir));
    assert!(ok_cold, "cold failed: {out_cold}");
    let (ok_warm, out_warm) = run(&script, Some(&cache_dir));
    assert!(ok_warm, "warm failed: {out_warm}");
    assert_eq!(out_off, out_cold, "cold differs from cache-off");
    // The bug: warm reverted to program-relative → looked in /tmp → `found=false`.
    assert_eq!(
        out_off, out_warm,
        "warm lost the #cwd mode (program-relative regression): {out_warm}"
    );

    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache_dir);
}

/// The `ffi_c_library` fixture as a scratch library tree whose native part is a component
/// (`[native] component`), its C built into a components directory the run names with
/// `LOFT_COMPONENTS`: the directory for `--lib` and the components directory.  `None` where no
/// `cc` builds it.
fn ffi_c_component(tag: &str) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let root = workspace_root();
    let libs = std::env::temp_dir().join(format!("loft_arce_{tag}_{}", std::process::id()));
    let _ = fa::remove_dir_all(&libs);
    let pkg = libs.join("ffi_c_library");
    let fixture = root.join("tests/fixtures/ffi_c_library");
    fa::create_dir_all(pkg.join("src")).expect("the package directory");
    fa::copy(fixture.join("loft.toml"), pkg.join("loft.toml")).expect("copy the manifest");
    fa::copy(
        fixture.join("src/ffi_c_library.loft"),
        pkg.join("src/ffi_c_library.loft"),
    )
    .expect("copy the source");
    let components = libs.join("components");
    fa::create_dir_all(&components).expect("the components directory");
    let built = loft::platform::process::harness_command("cc")
        .args(["-shared", "-fPIC", "-O2", "-I"])
        .arg(root.join("loft-ffi/include"))
        .arg(fixture.join("native/ffi_c_library.c"))
        .arg("-o")
        .arg(components.join(loft::native_build::platform_lib_name("loft_ffi_c_library")))
        .output()
        .is_ok_and(|o| o.status.success());
    if !built {
        eprintln!("skip: no cc builds the fixture's C");
        let _ = fa::remove_dir_all(&libs);
        return None;
    }
    loft::cache::write_native_artifact_fingerprint(
        &components,
        loft::cache::loft_ffi_fingerprint(),
    );
    Some((libs, components))
}

/// #310 — a program whose library has a native library (a component, `[native] component`)
/// must dlopen it on WARM runs too.  The registration (`pending_native_libs`) is parse-time
/// state, and the warm load skips parsing — pre-fix it received an empty list, left the panic
/// stubs wired, and every cached run died at the first `#native` call ("native function not
/// loaded").  The fix persists `nlib <stem> <pkg_dir>` manifest lines and re-resolves them at
/// warm load (cold-equal resolution).
#[test]
fn program_cache_warm_keeps_native_libs() {
    let Some((libs, components)) = ffi_c_component("nlib") else {
        return;
    };
    let script = libs.join("prog.loft");
    fa::write(
        &script,
        "use ffi_c_library;\n\nfn main() {\n    r = ffi_c_library::add(40, 2);\n    print(\"r={r}\\n\");\n}\n",
    )
    .expect("write script");
    let cache_dir = libs.join("cache");

    let run_lib = |cache: Option<&std::path::Path>| {
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.arg("--interpret")
            .arg("--lib")
            .arg(&libs)
            .arg(&script)
            .current_dir(&libs)
            .env("LOFT_COMPONENTS", &components)
            .env_remove("LOFT_STDLIB_CACHE");
        if let Some(dir) = cache {
            cmd.env_remove("LOFT_NO_CACHE").env("XDG_CACHE_HOME", dir);
        } else {
            cmd.env("LOFT_NO_CACHE", "1");
        }
        let out = cmd.output().expect("failed to invoke loft binary");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    // Cache-off baseline.
    let (ok_off, out_off, err_off) = run_lib(None);
    assert!(ok_off, "cache-off failed: {out_off}\n{err_off}");
    assert!(out_off.contains("r=42"), "off output: {out_off}");

    // Cold writes the bundle + manifest (with the nlib registration).
    let (ok_cold, out_cold, err_cold) = run_lib(Some(&cache_dir));
    assert!(ok_cold, "cold failed: {out_cold}\n{err_cold}");
    assert!(out_cold.contains("r=42"), "cold output: {out_cold}");

    // Warm must dlopen the library again — pre-#310 this panicked with
    // "native function not loaded".
    let (ok_warm, out_warm, err_warm) = run_lib(Some(&cache_dir));
    assert!(
        ok_warm,
        "warm run lost the native-lib registration (#310): {out_warm}\n{err_warm}"
    );
    assert!(out_warm.contains("r=42"), "warm output: {out_warm}");

    let _ = fa::remove_dir_all(&libs);
}

/// #322 — a `--lib`-resolved dependency edit must invalidate the program
/// bundle.  Library files are parsed via an inline lexer switch (never a
/// `parse()` entry), so before the fix `parsed_sources` — and therefore the
/// drift manifest — missed them: the edited library's old bytecode kept
/// executing until the cache was deleted by hand.
#[test]
fn lib_dependency_edit_invalidates_program_cache() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let lib_dir = tmp.join(format!("loft_p322_lib_{pid}"));
    let _ = fa::remove_dir_all(&lib_dir);
    fa::create_dir_all(&lib_dir).expect("mkdir lib");
    let lib_file = lib_dir.join("rstream.loft");
    let write_lib = |body: &str| fa::write(&lib_file, body).expect("write lib");
    write_lib("pub fn stream_value() -> integer { 28 }\n");
    let script = tmp.join(format!("loft_p322_main_{pid}.loft"));
    fa::write(
        &script,
        "use rstream::*;\nfn main() { print(\"v={stream_value()}\\n\"); }\n",
    )
    .expect("write script");
    let cache_dir = tmp.join(format!("loft_p322_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache_dir);

    let run_lib = |label: &str| -> String {
        let out = loft::platform::process::harness_command(loft_bin())
            .arg("--interpret")
            .arg("--lib")
            .arg(&lib_dir)
            .arg(&script)
            .current_dir(workspace_root())
            .env_remove("LOFT_STDLIB_CACHE")
            .env_remove("LOFT_NO_CACHE")
            .env("XDG_CACHE_HOME", &cache_dir)
            .output()
            .expect("failed to invoke loft binary");
        assert!(out.status.success(), "{label} run failed");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    // Cold run caches; the manifest must cover the lib file.
    let out_cold = run_lib("cold");
    assert!(out_cold.contains("v=28"), "cold output: {out_cold}");
    let manifest = fa::read_dir(cache_dir.join("loft"))
        .expect("cache dir")
        .into_iter()
        .find(|e| e.file_name().is_some_and(|n| n.ends_with(".manifest")))
        .expect("manifest written");
    let manifest_text = fa::read_to_string(&manifest).expect("read manifest");
    assert!(
        manifest_text.contains("rstream.loft"),
        "manifest must list the --lib dependency:\n{manifest_text}"
    );

    // Edit the LIBRARY only — the warm run must see the new behaviour.
    write_lib("pub fn stream_value() -> integer { 777 }\n");
    let out_edited = run_lib("post-edit");
    assert!(
        out_edited.contains("v=777"),
        "stale cache served after lib edit: {out_edited}"
    );

    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&lib_dir);
    let _ = fa::remove_dir_all(&cache_dir);
}

/// A warm run renders the SAME diagnostics a cold one does — including the parts computed
/// from a diagnostic's `fixes`.
///
/// Diagnostics are a parser product, so a bundle that skips the parser has to carry them.
/// Carrying only the message is not enough, and the two things it misses are both things a
/// normal run prints:
///
///   * the once-per-run *"N diagnostics above suggest what to write instead"* note, which
///     counts entries whose `fixes` are non-empty — a warm run dropped the line entirely;
///   * every `fix` line under `--explain`, which reads the cache like any other run rather
///     than forcing a cold parse as its design assumed — two lines cold, none warm.
///
/// Asserted as EQUALITY between the two runs plus a positive check that the cold run
/// actually produced the thing being compared: two empty stderrs are equal too.
#[test]
fn a_warm_run_renders_the_same_diagnostics_including_their_fixes() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_diagfix_{pid}.loft"));
    let cache = tmp.join(format!("loft_diagfix_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache);
    fa::create_dir_all(&cache).expect("create cache dir");
    // `omitted-field-zero` is an ADVICE that carries two fixes, one of them with an edit.
    fa::write(
        &script,
        "struct DfPlayer { name: text, health: integer }\nfn main() {\n  p = DfPlayer { name: \"Bob\" };\n  print(\"{p.name}\");\n}\n",
    )
    .expect("write script");

    let stderr_of = |explain: bool| -> String {
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.arg("--interpret")
            .arg(&script)
            .current_dir(workspace_root())
            .env_remove("LOFT_STDLIB_CACHE")
            .env_remove("LOFT_NO_CACHE")
            .env("XDG_CACHE_HOME", &cache);
        if explain {
            cmd.env("LOFT_EXPLAIN", "1");
        }
        let out = cmd.output().expect("failed to invoke loft binary");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };

    let cold = stderr_of(false);
    let warm = stderr_of(false);
    assert!(
        cold.contains("omitted-field-zero"),
        "the cold run must produce the advice this compares; got: {cold}"
    );
    assert!(
        cold.contains("suggests what to write instead"),
        "the cold run must produce the fixes-derived note; got: {cold}"
    );
    assert_eq!(
        cold, warm,
        "a warm run must render what the cold run rendered"
    );

    // `--explain` prints the fix lines themselves.  Fresh cache dir so the first of the two
    // is genuinely cold for this mode as well.
    let cache_x = tmp.join(format!("loft_diagfix_cache_x_{pid}"));
    let _ = fa::remove_dir_all(&cache_x);
    fa::create_dir_all(&cache_x).expect("create cache dir");
    let stderr_x = |dir: &std::path::Path| -> String {
        let out = loft::platform::process::harness_command(loft_bin())
            .arg("--interpret")
            .arg(&script)
            .current_dir(workspace_root())
            .env_remove("LOFT_STDLIB_CACHE")
            .env_remove("LOFT_NO_CACHE")
            .env("XDG_CACHE_HOME", dir)
            .env("LOFT_EXPLAIN", "1")
            .output()
            .expect("failed to invoke loft binary");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let cold_x = stderr_x(&cache_x);
    let warm_x = stderr_x(&cache_x);
    assert_eq!(
        cold_x.matches("  fix ").count(),
        2,
        "the cold --explain run must print both fixes; got: {cold_x}"
    );
    assert_eq!(
        cold_x, warm_x,
        "a warm --explain run must print the fix lines a cold one printed"
    );

    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache);
    let _ = fa::remove_dir_all(&cache_x);
}
/// The `advice[view-copied]` lines naming a view copied out of its container come from the
/// scope pass, which a warm load does not run: a program said on its first run what it never
/// said again (`scripts/warm_diff.sh`, 46 corpus files).  They are diagnostics, so the
/// manifest's `diag` lines replay them.  Under the copy rule a bind is a copy of its own and no
/// view is copied out (`@C181`), so the replay is pinned on the view model the switch keeps
/// (`LOFT_NO_COPY_RULE=1`), the one place the scope pass still says it.
#[test]
fn a_warm_run_says_which_views_were_copied_out() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_mview_{pid}.loft"));
    let cache = tmp.join(format!("loft_mview_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache);
    fa::create_dir_all(&cache).expect("create cache dir");
    // `w` views a field of `h`; reassigning `h` copies `w` out, and a write through `w` no
    // longer reaches `h`, so the author is told.
    fa::write(
        &script,
        "struct MvBox { n: integer }\nstruct MvHolder { b: MvBox, tag: integer }\nfn main() {\n  h = MvHolder { b: MvBox { n: 30 }, tag: 1 };\n  w = h.b;\n  h = MvHolder { b: MvBox { n: 40 }, tag: 2 };\n  w.n = 31;\n  print(\"{w.n} {h.b.n}\\n\");\n}\n",
    )
    .expect("write script");
    let run = || -> (String, String) {
        let out = loft::platform::process::harness_command(loft_bin())
            .arg("--interpret")
            .arg(&script)
            .current_dir(workspace_root())
            .env_remove("LOFT_STDLIB_CACHE")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_CODEGEN_STORE")
            .env("XDG_CACHE_HOME", &cache)
            .env("LOFT_NO_COPY_RULE", "1")
            .output()
            .expect("failed to invoke loft binary");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (out_cold, err_cold) = run();
    assert_eq!(out_cold.trim(), "31 40", "the cold run: {err_cold}");
    assert!(
        err_cold.contains("`w` was copied out of `h`"),
        "the cold run must print the advice this compares; got: {err_cold}"
    );
    let (out_warm, err_warm) = run();
    assert_eq!(out_cold, out_warm, "a warm run must answer as the cold one");
    assert_eq!(
        err_cold, err_warm,
        "a warm run must say which views were copied out, as the cold run did"
    );
    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache);
}
/// `introspect` always PARSES: a warm bundle carries no variable table, so under a cache hit
/// the dump rendered every variable as `name(65535)` and the slot table's number and span
/// columns as `-` — two runs of one binary read as two different compilers, which is the
/// exact question `scripts/introspect_diff.sh` asks.  Measured on the released 2026.8.0.
#[test]
fn introspect_parses_fresh_under_a_warm_program_cache() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_arce_introspect_{pid}.loft"));
    fa::write(
        &script,
        "fn main() {\n  total = 0;\n  for n in 1..4 { total = total + n; }\n  print(\"{total}\\n\");\n}\n",
    )
    .expect("write script");
    let cache_dir = tmp.join(format!("loft_arce_introspect_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache_dir);
    let introspect = || {
        let out = loft::platform::process::harness_command(loft_bin())
            .arg("introspect")
            .arg(&script)
            .current_dir(workspace_root())
            .env_remove("LOFT_STDLIB_CACHE")
            .env_remove("LOFT_NO_CACHE")
            .env("XDG_CACHE_HOME", &cache_dir)
            .output()
            .expect("failed to invoke loft binary");
        assert!(
            out.status.success(),
            "introspect failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // Warm the cache the way an ordinary run does, so a bundle EXISTS for the script.
    let (ok, _) = run(&script, Some(&cache_dir));
    assert!(ok, "the warming run failed");
    let first = introspect();
    let second = introspect();
    assert!(
        first.contains("total(") && !first.contains("(65535)"),
        "the dump must carry real variable numbers:\n{first}"
    );
    assert_eq!(
        first, second,
        "two introspect runs of one binary must emit identically"
    );
    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache_dir);
}

/// `@FR-O-Witness` — a heap-record local whose assignments MIX ownership releases its
/// stores through an owner witness both emitters READ (`Function::owner_witness`) to copy
/// into a FRESH store rather than in place.  The witness was maintained in the IR and
/// restored by no snapshot field, so a WARM run — the parse replaced by the cached bundle —
/// emitted the pre-witness copy arm and wrote the copy INTO the record the local was
/// viewing: the sharp cell of loft#1336 answered `b == 7` on its second run and `b == 2`
/// on its first, on both backends.  A fact the emitters read must survive the snapshot
/// exactly as `skip_free` does; this pins that for the witness, cold against warm.
#[test]
fn a_warm_run_keeps_the_owner_witness() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_arce_witness_{pid}.loft"));
    fa::write(
        &script,
        "struct Node { value: integer, next: reference<Node>? }\n\
         fn run() -> integer {\n\
         \x20 c = Node { value: 4, next: null };\n\
         \x20 b = Node { value: 2, next: c };\n\
         \x20 a = Node { value: 1, next: b };\n\
         \x20 s: Node? = a;\n\
         \x20 s = a.next;\n\
         \x20 s = a;\n\
         \x20 s.value = 7;\n\
         \x20 b.value * 100 + a.value * 10 + s.value\n\
         }\n\
         fn main() { println(\"witness {run()}\"); }\n",
    )
    .expect("write script");
    let cache_dir = tmp.join(format!("loft_arce_witness_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache_dir);
    for backend in ["--interpret", "--native"] {
        let run = |warm_label: &str| -> String {
            let out = loft::platform::process::harness_command(loft_bin())
                .arg(backend)
                .arg(&script)
                .current_dir(workspace_root())
                .env_remove("LOFT_STDLIB_CACHE")
                .env_remove("LOFT_NO_CACHE")
                .env("LOFT_STRICT_STORES", "1")
                .env("XDG_CACHE_HOME", &cache_dir)
                .output()
                .expect("failed to invoke loft binary");
            assert!(
                out.status.success(),
                "{backend} {warm_label} run failed: {}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let cold = run("cold");
        assert!(
            cold.contains("witness 217"),
            "{backend} cold output: {cold}"
        );
        let warm = run("warm");
        assert!(
            warm.contains("witness 217"),
            "{backend} warm run copied into the viewed record (b overwritten): {warm}"
        );
    }
    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache_dir);
}

/// `@FR-L-CapOwn`, `@FR-H-FreeTwice` — the scope pass places a displaced closure record's
/// cascade right after its `___oldrec_N` bind (`capture_adoption::cascade_before_record_frees`).
/// A warm load restores the code that pass already patched and runs the pass over it again,
/// and the bind side placed a second copy.  For a record the frame built, the first copy
/// empties the frame's record local; the second then cascaded the record and released the
/// capture the frame released too.  So every fn-field reset and closure-holding field
/// overwrite re-freed a store on its SECOND run, clean on the first.  Three shapes: a record
/// this frame built, one a call built, and a struct-valued field overwritten.  Values
/// hand-computed: 17 + 18 + 23.
#[test]
fn a_warm_run_places_a_displaced_closure_records_cascade_once() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_arce_oldrec_{pid}.loft"));
    fa::write(
        &script,
        "struct V { a: integer }\n\
         struct R2 { f: fn(integer) -> integer, t: integer }\n\
         struct Bx { r: R2, k: integer }\n\
         fn id(x: integer) -> integer { x }\n\
         fn mkr(n: integer) -> R2 { v = V { a: n }; R2 { f: fn(x: integer) -> integer { v.a + x }, t: n } }\n\
         fn own_build() -> integer { v = V { a: 5 }; h = R2 { f: fn(x: integer) -> integer { v.a + x }, t: 10 }; h.f = id; h.f(7) + h.t }\n\
         fn call_build() -> integer { h = mkr(5); a = h.f(1); h.f = id; a + h.f(7) + h.t }\n\
         fn field_overwrite() -> integer { b = Bx { r: mkr(5), k: 1 }; a = b.r.f(1); b.r = mkr(8); a + b.r.f(1) + b.r.t }\n\
         fn main() { println(\"oldrec {own_build()} {call_build()} {field_overwrite()}\"); }\n",
    )
    .expect("write script");
    let cache_dir = tmp.join(format!("loft_arce_oldrec_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache_dir);
    let run = |label: &str| -> String {
        let out = loft::platform::process::harness_command(loft_bin())
            .arg("--interpret")
            .arg(&script)
            .current_dir(workspace_root())
            .env_remove("LOFT_STDLIB_CACHE")
            .env_remove("LOFT_NO_CACHE")
            .env("LOFT_STRICT_STORES", "1")
            .env("XDG_CACHE_HOME", &cache_dir)
            .output()
            .expect("failed to invoke loft binary");
        assert!(
            out.status.success(),
            "{label} run failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    for label in ["cold", "warm", "second warm"] {
        let out = run(label);
        assert!(out.contains("oldrec 17 18 23"), "{label} output: {out}");
    }
    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache_dir);
}

/// A per-variable fact the emitters read must survive the warm load, which is a second
/// decoder of the parsed program.  A narrow local a `&` names holds its type's FIELD
/// encoding (@PLN167 decision 1); the snapshot did not carry that fact, so a warm run read
/// the encoded slot as the value — `-135` for the `-7` the cold run printed — with no
/// diagnostic.  `i8` and a `limit` range both carry a non-zero bias, which is what makes
/// the encoding differ from the value (`u8`'s is zero and reads the same either way).
#[test]
fn a_linked_narrow_local_reads_the_same_warm() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_linked_narrow_{pid}.loft"));
    fa::write(
        &script,
        "fn main() {\n  x: i8 = -1;\n  p = &x;\n  p = -7;\n  h: integer limit(1000, 1100) = 1050;\n  q = &h;\n  q = 1020;\n  println(\"{x} {p} {h} {q}\");\n}\n",
    )
    .expect("write script");
    let cache_dir = tmp.join(format!("loft_linked_narrow_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache_dir);
    let (ok_cold, out_cold) = run(&script, Some(&cache_dir));
    assert!(ok_cold, "cold run failed: {out_cold}");
    assert_eq!(out_cold.trim(), "-7 -7 1020 1020", "cold output");
    for nth in ["first", "second"] {
        let (ok_warm, out_warm) = run(&script, Some(&cache_dir));
        assert!(ok_warm, "{nth} warm run failed: {out_warm}");
        assert_eq!(
            out_warm, out_cold,
            "{nth} warm run of a linked narrow local"
        );
    }
    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache_dir);
}

/// @PLN167 C3 — a `&text` parameter handed a text field is served by the function's STORE
/// instance: a definition minted after pass 2 whose parameter carries `store_text_link`.  Both
/// the minted definition and that per-variable fact must survive the warm load, or a warm run
/// calls the stack instance with a slot reference and reads garbage.  Forwarding (`fwd` calls
/// `app`) makes the instances close transitively, so two minted definitions ride the bundle,
/// and a call through a function value (loft#1656) dispatches to one by the call's mask.  A
/// lambda's instance is a definition the compiler made, and is found under that name again: the
/// index a warm load rebuilds held it under another key than the parse did, so the second run
/// of an unchanged program stopped at the call.
#[test]
fn a_store_text_instance_reads_the_same_warm() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_store_text_{pid}.loft"));
    fa::write(
        &script,
        "struct O { a: text, b: text }\nfn app(t: &text, k: integer) { t += \"!{k}\"; }\nfn fwd(t: &text) { app(t, 7); t += \".\"; }\nfn main() {\n  o = O { a: \"alpha\", b: \"beta\" };\n  fwd(o.b);\n  v: vector<text> = [\"aa\", \"bb\"];\n  app(v[1], 2);\n  s = \"x\";\n  fwd(s);\n  g = app;\n  g(o.a, 9);\n  l = fn(t: &text) { t += \"?\"; };\n  l(o.a);\n  println(\"{o.a} {o.b} {v} {s}\");\n}\n",
    )
    .expect("write script");
    let cache_dir = tmp.join(format!("loft_store_text_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache_dir);
    let (ok_cold, out_cold) = run(&script, Some(&cache_dir));
    assert!(ok_cold, "cold run failed: {out_cold}");
    assert_eq!(
        out_cold.trim(),
        "alpha!9? beta!7. [\"aa\",\"bb!2\"] x!7.",
        "cold output"
    );
    for nth in ["first", "second"] {
        let (ok_warm, out_warm) = run(&script, Some(&cache_dir));
        assert!(ok_warm, "{nth} warm run failed: {out_warm}");
        assert_eq!(
            out_warm, out_cold,
            "{nth} warm run of a store text instance"
        );
    }
    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache_dir);
}

/// A stdlib that changed under a cached program is never served stale (@PLN166 B1).
///
/// The program bundle holds the parsed stdlib, and on a program-cache miss the stdlib
/// itself may come from its own cache.  Either one read after `default/` changed would
/// answer with the OLD library, and nothing would say so.  Each cell works on a scratch
/// copy of `default/` (passed with `--path`), warms both caches, changes the library, and
/// requires the next run to see the change: an EDITED function returns its new value, an
/// ADDED file's function resolves, a REMOVED file's function is refused.
fn run_with_stdlib(
    script: &std::path::Path,
    root: &std::path::Path,
    cache_dir: &std::path::Path,
) -> (bool, String) {
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--path")
        .arg(root)
        .arg("--interpret")
        .arg(script)
        .current_dir(workspace_root())
        .env_remove("LOFT_STDLIB_CACHE")
        .env_remove("LOFT_NO_CACHE")
        .env_remove("LOFT_NO_CACHE")
        .env("XDG_CACHE_HOME", cache_dir)
        .output()
        .expect("failed to invoke loft binary");
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

/// Warm both caches the way the edit loop does.  The first run parses the stdlib and writes
/// its cache; the program is then EDITED, so the second run misses the program cache and
/// takes the stdlib from its own cache — the bundle it writes is the one that carries no
/// stdlib sources of its own; the third run is served from that bundle.  Without the edit
/// the bundle comes from a run that parsed the stdlib, and a cell never reaches the case.
fn warm_through_an_edit(script: &std::path::Path, root: &std::path::Path, cache: &std::path::Path) {
    let (ok, out) = run_with_stdlib(script, root, cache);
    assert!(ok && out.contains("v=1"), "first run: {out}");
    let src = fa::read_to_string(script).expect("script");
    fa::write(script, format!("{src}// edited\n")).expect("edit");
    for _ in 0..2 {
        let (ok, out) = run_with_stdlib(script, root, cache);
        assert!(ok && out.contains("v=1"), "warming run: {out}");
    }
}

/// A scratch `<root>/default/` holding the real stdlib plus one probe file.
fn scratch_stdlib(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("loft_b1_{tag}_{}", std::process::id()));
    let _ = fa::remove_dir_all(&root);
    let dflt = root.join("default");
    fa::create_dir_all(&dflt).expect("scratch default/");
    for p in fa::read_dir(workspace_root().join("default")).expect("default/") {
        if fa::has_extension(&p, "loft") {
            fa::copy(&p, dflt.join(p.os_name().expect("name"))).expect("copy");
        }
    }
    fa::write(
        dflt.join("99_b1_probe.loft"),
        "pub fn b1probe() -> integer { 1 }\n",
    )
    .expect("probe");
    (root, dflt)
}

#[test]
fn an_edited_stdlib_function_is_never_served_from_a_cache() {
    let (root, dflt) = scratch_stdlib("edit");
    let cache = root.join("cache");
    let script = root.join("prog.loft");
    fa::write(&script, "fn main() { print(\"v={b1probe()}\\n\"); }\n").expect("script");
    warm_through_an_edit(&script, &root, &cache);
    fa::write(
        dflt.join("99_b1_probe.loft"),
        "pub fn b1probe() -> integer { 2 }\n",
    )
    .expect("edit");
    let (ok, out) = run_with_stdlib(&script, &root, &cache);
    assert!(
        ok && out.contains("v=2"),
        "an edited stdlib must be re-read, got: {out}"
    );
    let _ = fa::remove_dir_all(&root);
}

/// A program's manifest names the program's own sources, never the stdlib's: those are pinned
/// by its `stdk` line, and listing them again made every warm start re-hash all of
/// `default/` — 240 kB, most of the manifest check (@PLN179 finding 001).  The cells above are
/// what keeps that sound: an edited, added or removed stdlib file is still never served.
#[test]
fn a_program_manifest_lists_no_stdlib_source() {
    let (root, _dflt) = scratch_stdlib("manifest");
    let cache = root.join("cache");
    let script = root.join("prog.loft");
    fa::write(&script, "fn main() { print(\"v={b1probe()}\\n\"); }\n").expect("script");
    warm_through_an_edit(&script, &root, &cache);
    let manifests: Vec<String> = fa::read_dir(cache.join("loft"))
        .expect("cache dir")
        .into_iter()
        .filter(|p| fa::has_extension(p, "manifest"))
        .map(|p| fa::read_to_string(&p).expect("manifest"))
        .collect();
    let _ = fa::remove_dir_all(&root);
    assert!(
        !manifests.is_empty(),
        "the warm runs wrote no program manifest"
    );
    for m in &manifests {
        let sources: Vec<&str> = m
            .lines()
            .filter_map(|l| l.split_once(' '))
            .filter(|(h, _)| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(|(_, path)| path)
            .collect();
        assert!(
            sources.iter().any(|s| s.ends_with("prog.loft")),
            "the program's own source must be listed: {sources:?}"
        );
        assert!(
            !sources.iter().any(|s| s.contains("/default/")),
            "the stdlib is pinned by `stdk`, not listed: {sources:?}"
        );
    }
}

#[test]
fn an_added_stdlib_file_is_seen_after_an_edit_loop() {
    let (root, dflt) = scratch_stdlib("add");
    let cache = root.join("cache");
    let script = root.join("prog.loft");
    fa::write(&script, "fn main() { print(\"v={b1probe()}\\n\"); }\n").expect("script");
    warm_through_an_edit(&script, &root, &cache);
    fa::write(
        dflt.join("98_b1_extra.loft"),
        "pub fn b1extra() -> integer { 7 }\n",
    )
    .expect("add");
    // An edit: the program cache misses, so the stdlib must come from a parse or a cache
    // that knows about the new file.
    fa::write(&script, "fn main() { print(\"v={b1extra()}\\n\"); }\n").expect("script");
    let (ok, out) = run_with_stdlib(&script, &root, &cache);
    assert!(
        ok && out.contains("v=7"),
        "an added stdlib file must be seen, got: {out}"
    );
    let _ = fa::remove_dir_all(&root);
}

#[test]
fn a_removed_stdlib_file_is_never_served_from_a_cache() {
    let (root, dflt) = scratch_stdlib("remove");
    let cache = root.join("cache");
    let script = root.join("prog.loft");
    fa::write(&script, "fn main() { print(\"v={b1probe()}\\n\"); }\n").expect("script");
    warm_through_an_edit(&script, &root, &cache);
    fa::remove_file(dflt.join("99_b1_probe.loft")).expect("remove");
    let (ok, out) = run_with_stdlib(&script, &root, &cache);
    assert!(
        !ok && !out.contains("v=1"),
        "a removed stdlib function must be refused, not served from a cache: {out}"
    );
    let _ = fa::remove_dir_all(&root);
}

/// Every `LOFT_*` variable outside `cache::INERT_ENV` is part of the cache key, so a bundle
/// parsed under a lowering switch is never served to a run without it (loft#1697: a bundle
/// written under `LOFT_NO_WORK_BUFFER=1` was warm-loaded by the next default run, whose
/// generated Rust then lacked every work-buffer promotion — and so missed the native binary
/// cache the default program had filled).  The inert cell is the control that the key did not
/// widen past the list: a timeout differing between two runs still reuses the parse.
#[test]
fn a_lowering_switch_is_part_of_the_program_cache_key() {
    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("loft_envkey_{pid}"));
    let _ = fa::remove_dir_all(&root);
    fa::create_dir_all(&root).expect("create scratch");
    let script = root.join("prog.loft");
    fa::write(
        &script,
        "fn envkey_sum(n: integer) -> integer {\n  v: vector<integer> = [];\n  \
         for i in 0..n { v += [i * i]; }\n  t = 0;\n  for x in v { t += x; }\n  t\n}\n\
         fn main() { println(\"{envkey_sum(10)}\"); }\n",
    )
    .expect("write script");
    // `(emitted C, whether the parse came from the cache)`.
    let emit = |cache: &std::path::Path, tag: &str, env: &[(&str, &str)]| -> (String, bool) {
        let out_rs = root.join(format!("{tag}.c"));
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.arg("--native")
            .arg("--native-emit")
            .arg(&out_rs)
            .arg(&script)
            .current_dir(workspace_root())
            .env_remove("LOFT_STDLIB_CACHE")
            .env_remove("LOFT_NO_WORK_BUFFER")
            .env_remove("LOFT_NO_CACHE")
            .env("LOFT_TRACE_WARM", "1")
            .env("XDG_CACHE_HOME", cache);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("failed to invoke loft binary");
        assert!(out.status.success(), "{tag}: {out:?}");
        let rs = fa::read_to_string(&out_rs).expect("emitted C");
        (
            rs,
            String::from_utf8_lossy(&out.stderr).contains("[warm] hit"),
        )
    };
    // The promoted local is a parameter of the callee: its C signature carries `v`'s
    // reference (`loft_ref v1_v`).
    let promoted = |c: &str| {
        c.lines()
            .any(|l| l.starts_with("static int64_t n_envkey_sum(") && l.contains("loft_ref v1_v"))
    };
    let clean = root.join("clean");
    let (reference, _) = emit(&clean, "reference", &[]);
    assert!(
        promoted(&reference),
        "the control: a default cold run promotes `v`"
    );

    let cache = root.join("cache");
    let (off, _) = emit(&cache, "off", &[("LOFT_NO_WORK_BUFFER", "1")]);
    assert!(!promoted(&off), "the switch keeps `v` a local");
    let (after, after_hit) = emit(&cache, "after", &[]);
    assert!(
        !after_hit,
        "a run without the switch must not reuse its parse"
    );
    assert_eq!(
        after, reference,
        "a default run after a switch run emits the default program"
    );
    let (inert, inert_hit) = emit(&cache, "inert", &[("LOFT_TIMEOUT", "31")]);
    assert!(inert_hit, "an inert variable keeps the warm start");
    assert_eq!(inert, reference);
    // Each environment keeps its own slot, so alternating does not make every run cold.
    let (off_again, off_hit) = emit(&cache, "off_again", &[("LOFT_NO_WORK_BUFFER", "1")]);
    assert!(off_hit, "the switch run reuses its own parse");
    assert_eq!(off_again, off);
    let (_, back_hit) = emit(&cache, "back", &[]);
    assert!(
        back_hit,
        "…and the default run still reuses the default one"
    );
    let _ = fa::remove_dir_all(&root);
}

/// loft#1859 — every executable of ONE build shares one stdlib image.  The key folded in the
/// running executable's modification time, and every test binary is its own executable: one
/// rebuild wrote one ~7 MB image per test binary, which nothing read again and nothing removed
/// (31 548 of them, 227 GB, on one box).  A copy of the binary has a new mtime and path, the
/// same shape as a second test binary; and the `LOFT_BUILD_*` stamps `cargo test` exports
/// into a process it starts must not count as a semantic switch either.
#[test]
fn every_binary_of_one_build_shares_one_stdlib_image() {
    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("loft_stdlib_share_{pid}"));
    let _ = fa::remove_dir_all(&root);
    let cache = root.join("xdg");
    fa::create_dir_all(&cache).expect("create scratch");
    let script = root.join("prog.loft");
    fa::write(&script, "fn main() { println(\"ok\"); }\n").expect("write script");
    let copy = root.join(format!("loft-copy{}", std::env::consts::EXE_SUFFIX));
    fa::copy(loft_bin(), &copy).expect("copy the binary");
    let run_with = |bin: &std::path::Path, env: &[(&str, &str)]| {
        let mut cmd = loft::platform::process::harness_command(bin);
        cmd.arg("--path")
            .arg(workspace_root())
            .arg("--interpret")
            .arg(&script)
            .current_dir(workspace_root())
            .env_remove("LOFT_NO_CACHE")
            .env("XDG_CACHE_HOME", &cache);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("failed to invoke loft");
        assert!(out.status.success(), "{}: {out:?}", bin.display());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
    };
    let images = || -> Vec<String> {
        fa::read_dir(cache.join("loft"))
            .map(|d| {
                d.into_iter()
                    .map(|e| e.file_name().unwrap_or_default().to_string())
                    .filter(|n| n.starts_with("stdlib-") && n.ends_with(".store"))
                    .collect()
            })
            .unwrap_or_default()
    };
    run_with(&loft_bin(), &[]);
    let first = images();
    assert_eq!(first.len(), 1, "the first run writes one image: {first:?}");
    run_with(&copy, &[]);
    run_with(
        &loft_bin(),
        &[
            ("LOFT_BUILD_STAMP", "elsewhere"),
            ("LOFT_BUILD_ID", "elsewhere"),
        ],
    );
    assert_eq!(
        images(),
        first,
        "a second executable of the same build, and a run under cargo's exported stamps, \
         read the first image instead of writing their own"
    );
    let _ = fa::remove_dir_all(&root);
}

/// Make `dir` and everything under it read-only (`writable == false`) or writable again.  On
/// Unix that removes (adds) the write bits; a Windows directory ignores the flag, which
/// `permissions_bind` reports, and the cells are skipped there as they are under root.
fn set_writable(dir: &std::path::Path, writable: bool) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(p) = stack.pop() {
        if fa::is_dir(&p) {
            stack.extend(
                fa::read_dir(&p)
                    .unwrap_or_default()
                    .iter()
                    .map(fa::PathText::os_spelling),
            );
        }
        let mut perms = fa::metadata(&p).unwrap().permissions();
        perms.set_readonly(!writable);
        fa::set_permissions(&p, perms).unwrap();
    }
}

/// Does a read-only directory still accept a write?  Under root it does, and the
/// permission cells below then measure nothing.
fn permissions_bind(dir: &std::path::Path) -> bool {
    let probe = dir.join("probe");
    let bound = fa::write(&probe, b"x").is_err();
    let _ = fa::remove_file(&probe);
    bound
}

/// The startup cache is an optimisation: a cache directory the process cannot write, or
/// one it can read but not open for writing, is a MISS, and the program runs from a fresh
/// parse.  Before, each of these cells ended in an internal compiler error (exit 101).
#[test]
fn a_read_only_cache_is_a_miss_never_a_crash() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_rocache_{pid}.loft"));
    fa::write(&script, "fn main() {\n  print(\"ro={6 * 7}\\n\");\n}\n").unwrap();

    // C1: the cache directory exists, read-only.
    let c1 = tmp.join(format!("loft_rocache_c1_{pid}"));
    let _ = fa::remove_dir_all(&c1);
    fa::create_dir_all(c1.join("loft")).unwrap();
    set_writable(&c1, false);
    if !permissions_bind(&c1.join("loft")) {
        set_writable(&c1, true);
        let _ = fa::remove_dir_all(&c1);
        eprintln!("skipped: permissions do not bind for this user (root?)");
        return;
    }
    let (ok, out) = run(&script, Some(&c1));
    set_writable(&c1, true);
    let _ = fa::remove_dir_all(&c1);
    assert!(ok && out.contains("ro=42"), "C1 read-only cache dir: {out}");

    // C2: the cache base is read-only and holds no `loft` directory yet.
    let c2 = tmp.join(format!("loft_rocache_c2_{pid}"));
    let _ = fa::remove_dir_all(&c2);
    fa::create_dir_all(&c2).unwrap();
    set_writable(&c2, false);
    let (ok, out) = run(&script, Some(&c2));
    set_writable(&c2, true);
    let _ = fa::remove_dir_all(&c2);
    assert!(
        ok && out.contains("ro=42"),
        "C2 read-only cache base: {out}"
    );

    // C4: a warm cache made read-only after the cold run wrote it.
    let c4 = tmp.join(format!("loft_rocache_c4_{pid}"));
    let _ = fa::remove_dir_all(&c4);
    let (ok, out) = run(&script, Some(&c4));
    assert!(ok && out.contains("ro=42"), "C4 cold run: {out}");
    set_writable(&c4, false);
    let (ok, out) = run(&script, Some(&c4));
    set_writable(&c4, true);
    let _ = fa::remove_dir_all(&c4);
    let _ = fa::remove_file(&script);
    assert!(
        ok && out.contains("ro=42"),
        "C4 read-only warm cache: {out}"
    );
}

/// Run `loft --emit-image <out> <script>` with the program cache at `cache_dir`;
/// answers (exit code, stdout, stderr).
fn emit_image(
    out: &std::path::Path,
    script: &std::path::Path,
    cache_dir: &std::path::Path,
) -> (Option<i32>, String, String) {
    let o = loft::platform::process::harness_command(loft_bin())
        .arg("--emit-image")
        .arg(out)
        .arg(script)
        .current_dir(workspace_root())
        .env_remove("LOFT_STDLIB_CACHE")
        .env_remove("LOFT_NO_CACHE")
        .env("XDG_CACHE_HOME", cache_dir)
        .output()
        .expect("failed to invoke loft binary");
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// @PLN91 S0.2 — `--emit-image` writes the image the program cache saves for the same
/// program, byte for byte, with its layout sidecar; it runs nothing and leaves the cache
/// as it was.
#[test]
fn emit_image_writes_the_cache_image_and_runs_nothing() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_emitimg_{pid}.loft"));
    fa::write(
        &script,
        "fn twice(n: integer) -> integer { n * 2 }\nfn main() {\n  print(\"ran={twice(21)}\\n\");\n}\n",
    )
    .unwrap();
    let out = tmp.join(format!("loft_emitimg_{pid}.store"));
    let side = std::path::PathBuf::from(format!("{}.dschema", out.display()));
    let emit_cache = tmp.join(format!("loft_emitimg_cache_{pid}"));
    let run_cache = tmp.join(format!("loft_emitimg_runcache_{pid}"));
    for d in [&emit_cache, &run_cache] {
        let _ = fa::remove_dir_all(d);
    }

    let (code, stdout, stderr) = emit_image(&out, &script, &emit_cache);
    assert_eq!(code, Some(0), "emit-image failed: {stderr}");
    assert!(stdout.is_empty(), "emit-image ran the program: {stdout}");
    assert!(
        fa::exists(&out) && fa::exists(&side),
        "image and sidecar written"
    );
    // The program cache stays untouched; the standard library's image (one per build,
    // shared by every program) may be used, as the cached run below uses it.
    let program_files = fa::read_dir(emit_cache.join("loft"))
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.parts().last().is_some_and(|n| n.starts_with("program-")))
        .count();
    assert_eq!(program_files, 0, "emit-image wrote into the program cache");

    // The cache's own image of the same program, from an `--interpret` run.
    let (ok, ran) = run(&script, Some(&run_cache));
    assert!(ok && ran.contains("ran=42"), "cache run: {ran}");
    let cached = fa::read_dir(run_cache.join("loft"))
        .unwrap()
        .into_iter()
        .find(|e| {
            fa::has_extension(e, "store")
                && e.parts().last().is_some_and(|n| n.starts_with("program-"))
        })
        .expect("the run cached its program image");
    assert!(
        fa::read(&out).unwrap() == fa::read(&cached).unwrap(),
        "the emitted image differs from the cache's image of the same program"
    );

    for d in [&emit_cache, &run_cache] {
        let _ = fa::remove_dir_all(d);
    }
    let _ = fa::remove_file(&out);
    let _ = fa::remove_file(&side);
    let _ = fa::remove_file(&script);
}

/// @PLN91 S0.2 — an image that cannot be made leaves nothing behind: a program with an
/// error, and a path that cannot be written.
#[test]
fn emit_image_refuses_without_leaving_a_file() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let cache = tmp.join(format!("loft_emitimg_refuse_cache_{pid}"));
    let script = tmp.join(format!("loft_emitimg_bad_{pid}.loft"));
    fa::write(&script, "fn main() {\n  x = undefined_name + 1;\n}\n").unwrap();
    let out = tmp.join(format!("loft_emitimg_bad_{pid}.store"));
    let (code, _, stderr) = emit_image(&out, &script, &cache);
    assert_ne!(code, Some(0), "a program with an error emitted an image");
    assert!(
        !fa::exists(&out),
        "a program with an error left an image: {stderr}"
    );

    let good = tmp.join(format!("loft_emitimg_good_{pid}.loft"));
    fa::write(&good, "fn main() {\n  print(\"x\\n\");\n}\n").unwrap();
    let nowhere = tmp
        .join(format!("loft_emitimg_missing_dir_{pid}"))
        .join("out.store");
    let (code, _, stderr) = emit_image(&nowhere, &good, &cache);
    assert_eq!(code, Some(1), "an unwritable path: {stderr}");
    assert!(
        stderr.contains("out.store"),
        "the refusal names the path: {stderr}"
    );
    let _ = fa::remove_dir_all(&cache);
    let _ = fa::remove_file(&script);
    let _ = fa::remove_file(&good);
}

/// A warm load writes the code the cold run wrote.  The scope pass runs on every load, and
/// its rewrites must act only on the functions that load checks: a function decoded from
/// the image already holds them, and running one again is not a no-op.  The empty vector of
/// `r ?? []` has a literal buffer an owner takes over (`@FR-O-Owner`); a warm run detached
/// it a second time, one statement more in both writers, so the same program was a different
/// source from run to run (the rewrite census reads it as an emitter that is not
/// deterministic, and every native cache keyed on the source misses).
///
/// A closure record's release is the same (`@FR-L-CapOwn`): the cascade ahead of each release is
/// placed once, and one a later pass decided away, where the text says no record was built,
/// stays away.
#[test]
fn a_warm_load_emits_the_code_of_the_cold_run() {
    warm_emits_as_cold(
        "buffer",
        "fn dec(s: text) -> vector<integer>? {\n\
         \x20 if len(s) == 0 { return null; }\n\
         \x20 v: vector<integer> = [];\n\
         \x20 for c in 0..len(s) { v += [c * 7]; }\n\
         \x20 v\n\
         }\n\
         fn to_v(s: text) -> vector<integer> {\n\
         \x20 r = dec(s);\n\
         \x20 r ?? []\n\
         }\n\
         fn main() { a = to_v(\"abc\"); b = to_v(\"\"); println(\"{len(a)} {a[2]?} {len(b)}\"); }\n",
        "3 14 0",
    );
    warm_emits_as_cold(
        "closure",
        "fn vec(k: integer, i: integer) -> vector<integer> { [k, i] }\n\
         fn made(k: integer) -> fn(integer) -> integer { fn(q: integer) -> integer { q + k } }\n\
         fn pick(k: integer) -> fn(integer) -> integer {\n\
         \x20 for i in 0..3 {\n\
         \x20   x = vec(k, i);\n\
         \x20   g = fn(q: integer) -> integer { q + x[0]! + x[1]! };\n\
         \x20   if i == k { return g; }\n\
         \x20 }\n\
         \x20 made(0)\n\
         }\n\
         fn main() { println(\"{pick(2)(1)} {pick(5)(1)}\"); }\n",
        "5 1",
    );
}

/// Emit `source` without the cache, cold and warm: one C, and a warm run that prints `expected`.
fn warm_emits_as_cold(name: &str, source: &str, expected: &str) {
    let pid = format!("{name}_{}", std::process::id());
    let tmp = std::env::temp_dir();
    let script = tmp.join(format!("loft_arce_emit_{pid}.loft"));
    fa::write(&script, source).expect("write script");
    let cache_dir = tmp.join(format!("loft_arce_emit_cache_{pid}"));
    let _ = fa::remove_dir_all(&cache_dir);
    let emit = |label: &str, cache: bool| -> String {
        let out_file = tmp.join(format!("loft_arce_emit_{pid}_{label}.c"));
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.arg("--emit-c")
            .arg(&out_file)
            .arg(&script)
            .current_dir(workspace_root())
            .env_remove("LOFT_STDLIB_CACHE");
        if cache {
            cmd.env_remove("LOFT_NO_CACHE")
                .env("XDG_CACHE_HOME", &cache_dir);
        } else {
            cmd.env("LOFT_NO_CACHE", "1");
        }
        let out = cmd.output().expect("failed to invoke loft binary");
        assert!(
            out.status.success(),
            "{label} emission failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let c = fa::read_to_string(&out_file).expect("read the emitted C");
        let _ = fa::remove_file(&out_file);
        c
    };
    let parsed = emit("parsed", false);
    let cold = emit("cold", true);
    let warm = emit("warm", true);
    assert!(
        parsed == cold,
        "the cold run's C differs from a run without the cache"
    );
    if let Some((at, (c, w))) = cold
        .lines()
        .zip(warm.lines())
        .enumerate()
        .find(|(_, (c, w))| c != w)
    {
        panic!(
            "the warm load's C differs from line {}: cold `{c}`, warm `{w}`",
            at + 1
        );
    }
    assert_eq!(
        cold.lines().count(),
        warm.lines().count(),
        "the warm load's C has other lines"
    );
    let (ok, out) = run(&script, Some(&cache_dir));
    assert!(ok, "warm run failed: {out}");
    assert_eq!(out.trim(), expected, "warm output");
    let _ = fa::remove_file(&script);
    let _ = fa::remove_dir_all(&cache_dir);
}

/// `@FR-S-Pair` (loft#2532) — a program-cache manifest validates only the image it was written
/// with.  A plain and a `--ship` emit of one file share one cache slot (the tier is not in the
/// key), and each writer renames its image and then its manifest: two of them at once can leave
/// one's image beside the other's manifest, which validates (same sources, same build) while
/// the image holds the other tier's program.  The test builds that pair without a race — the
/// plain manifest put back over the `--ship` write — and asks the plain warm run for the plain
/// cold run's emission.  The control: with the check switched off the same pair is taken, and
/// the emission DIFFERS, so the pair is one a run would misread (`tests/push_window.rs`'s
/// `n_w10` read one windowed push more).
#[test]
fn a_manifest_takes_only_the_image_it_was_written_with() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir();
    let cells = workspace_root().join("tests/scripts/158-push-window.loft");
    let emit = |cache: &std::path::Path, tier: &[&str], tag: &str, env: &[(&str, &str)]| {
        let out = tmp.join(format!("loft_pair_{pid}_{tag}.rs"));
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.args(tier)
            .args(["--native", "--native-emit"])
            .arg(&out)
            .arg(&cells)
            .current_dir(workspace_root())
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_STDLIB_CACHE")
            .env("XDG_CACHE_HOME", cache)
            .env("LOFT_TRACE_WARM", "1");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let run = cmd.output().expect("spawn loft");
        assert!(
            run.status.success(),
            "{tag}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let rust = fa::read_to_string(&out).expect("the emission");
        let _ = fa::remove_file(&out);
        (rust, String::from_utf8_lossy(&run.stderr).into_owned())
    };
    // The mixed pair: the plain run's manifest beside the `--ship` run's image.
    let mixed = |cache: &std::path::Path| {
        let _ = fa::remove_dir_all(cache);
        let (plain, _) = emit(cache, &[], "cold", &[]);
        let dir = cache.join("loft");
        let manifest = fa::read_dir(&dir)
            .expect("the cache dir")
            .into_iter()
            .find(|e| fa::has_extension(e, "manifest"))
            .expect("the plain run cached the program");
        let plain_manifest = fa::read(&manifest).expect("read the manifest");
        emit(cache, &["--ship"], "ship", &[]);
        fa::write(&manifest, &plain_manifest).expect("put the plain manifest back");
        plain
    };

    let cache = tmp.join(format!("loft_pair_cache_{pid}"));
    let plain = mixed(&cache);
    let (warm, trace) = emit(&cache, &[], "warm", &[]);
    assert!(
        trace.contains("another writer's"),
        "the warm run did not refuse the other writer's image:\n{trace}"
    );
    assert_eq!(
        warm, plain,
        "the warm run emitted another program than the cold one"
    );

    // The control: the same pair, taken.
    let control = tmp.join(format!("loft_pair_control_{pid}"));
    let plain = mixed(&control);
    let (taken, _) = emit(&control, &[], "taken", &[("LOFT_NO_BUNDLE_IDENTITY", "1")]);
    assert_ne!(
        taken, plain,
        "the control read the mixed pair and emitted the plain program — the pair proves nothing"
    );
    let _ = fa::remove_dir_all(&cache);
    let _ = fa::remove_dir_all(&control);
}

/// A `[c] shim` whose source changed since the cold run is another shim: the bundle names the
/// library its cold parse built, so a warm load that kept it bound the program to the shim of
/// the old source — the new code built into an archive no program named.  The shim's sources
/// and the headers they include are in the drift manifest (`c_shim::compiled_files`), so the
/// edit is a miss and the program is written as an uncached run writes it.
#[test]
fn a_warm_load_whose_shim_source_changed_names_the_new_shim() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        return; // no C compiler: no shim is built
    }
    let pid = std::process::id();
    let tree = std::env::temp_dir().join(format!("loft_arce_shimsrc_{pid}"));
    let _ = fa::remove_dir_all(&tree);
    let pkg = tree.join("libs").join("thrice");
    fa::create_dir_all(pkg.join("c")).expect("shim dir");
    fa::create_dir_all(pkg.join("src")).expect("src dir");
    fa::write(
        pkg.join("loft.toml"),
        "[package]\nname = \"thrice\"\nversion = \"0.1.0\"\nloft = \">=2026.10.0\"\n\n\
         [library]\nentry = \"src/thrice.loft\"\n\n[c]\nshim = \"c/thrice.c\"\n",
    )
    .expect("manifest");
    let shim = |k: u32| {
        fa::write(
            pkg.join("c").join("thrice.c"),
            format!("#include \"thrice.h\"\nint64_t th_mul(int64_t v) {{ return v * {k}; }}\n"),
        )
        .expect("shim");
    };
    fa::write(
        pkg.join("c").join("thrice.h"),
        "#include <stdint.h>\nint64_t th_mul(int64_t v);\n",
    )
    .expect("header");
    shim(3);
    fa::write(
        pkg.join("src").join("thrice.loft"),
        "fn th_mul(v: integer) -> integer;\n#c \"th_mul\" \"int64_t(int64_t)\"\n\
         pub fn mul(v: integer) -> integer { th_mul(v) }\n",
    )
    .expect("library");
    let script = tree.join("main.loft");
    fa::write(
        &script,
        "use thrice;\nfn main() {\n  println(\"{thrice::mul(7)}\");\n}\n",
    )
    .expect("script");
    let cache_dir = tree.join("cache");
    let emit = |out: &str, cached: bool| {
        let c = tree.join(out);
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.arg("--lib")
            .arg(tree.join("libs"))
            .arg("--native-c")
            .arg("--native-emit")
            .arg(&c)
            .arg(&script)
            .current_dir(&tree)
            .env_remove("LOFT_STDLIB_CACHE")
            .env("XDG_CACHE_HOME", &cache_dir);
        if cached {
            cmd.env_remove("LOFT_NO_CACHE");
        } else {
            cmd.env("LOFT_NO_CACHE", "1");
        }
        let ran = cmd.output().expect("run loft");
        assert!(
            ran.status.success(),
            "{out}: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        fa::read_to_string(&c).expect("read the C")
    };
    let cold = emit("cold.c", true);
    // `assert!` over the comparison, not `assert_eq!`: a failure would print two programs of
    // C, megabytes each.
    assert!(
        emit("warm.c", true) == cold,
        "a warm load writes the cold run's C"
    );
    shim(5);
    let changed = emit("changed.c", true);
    assert!(
        changed != cold,
        "the shim's source changed, and the warm load still named the shim of the old one"
    );
    assert!(
        changed == emit("fresh.c", false),
        "after the shim's source changed, the program is written as an uncached run writes it"
    );
    // The header the shim includes is compiled into it as well.
    fa::write(
        pkg.join("c").join("thrice.h"),
        "#include <stdint.h>\n/* another header */\nint64_t th_mul(int64_t v);\n",
    )
    .expect("header");
    assert!(
        emit("header.c", true) != changed,
        "the shim's header changed, and the warm load still named the shim built before"
    );
    let _ = fa::remove_dir_all(&tree);
}

/// A `[c] shim` the C writer finds beside its package is opened at start and called through
/// its handle; one it does not find is linked by name — so the C depends on the shim's file
/// being there.  A warm load whose shim was removed since the cold run (a cleaned
/// `native-auto/`) is a miss: the cold path rebuilds the shim, and the program is written as
/// the same C (`startup_cache::c_library_files`, the manifest's `cfnd` line).
#[test]
fn a_warm_load_whose_shim_is_gone_writes_the_same_c() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        return; // no C compiler: no shim is built
    }
    let pid = std::process::id();
    let tree = std::env::temp_dir().join(format!("loft_arce_shim_{pid}"));
    let _ = fa::remove_dir_all(&tree);
    let pkg = tree.join("libs").join("twice");
    fa::create_dir_all(pkg.join("c")).expect("shim dir");
    fa::create_dir_all(pkg.join("src")).expect("src dir");
    fa::write(
        pkg.join("loft.toml"),
        "[package]\nname = \"twice\"\nversion = \"0.1.0\"\nloft = \">=2026.10.0\"\n\n\
         [library]\nentry = \"src/twice.loft\"\n\n[c]\nshim = \"c/twice.c\"\n",
    )
    .expect("manifest");
    fa::write(
        pkg.join("c").join("twice.c"),
        "#include <stdint.h>\nint64_t tw_twice(int64_t v);\nint64_t tw_twice(int64_t v) { return v * 2; }\n",
    )
    .expect("shim");
    fa::write(
        pkg.join("src").join("twice.loft"),
        "fn tw_twice(v: integer) -> integer;\n#c \"tw_twice\" \"int64_t(int64_t)\"\n\
         pub fn twice(v: integer) -> integer { tw_twice(v) }\n",
    )
    .expect("library");
    let script = tree.join("main.loft");
    fa::write(
        &script,
        "use twice;\nfn main() {\n  println(\"{twice::twice(21)}\");\n}\n",
    )
    .expect("script");
    let cache_dir = tree.join("cache");
    let emit = |out: &str| {
        let c = tree.join(out);
        let ran = loft::platform::process::harness_command(loft_bin())
            .arg("--lib")
            .arg(tree.join("libs"))
            .arg("--native-c")
            .arg("--native-emit")
            .arg(&c)
            .arg(&script)
            .current_dir(&tree)
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_STDLIB_CACHE")
            .env("XDG_CACHE_HOME", &cache_dir)
            .output()
            .expect("run loft");
        assert!(
            ran.status.success(),
            "{out}: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        fa::read_to_string(&c).expect("read the C")
    };
    let cold = emit("cold.c");
    assert!(
        fa::exists(pkg.join("native-auto")),
        "the cold run builds the shim beside its package"
    );
    assert_eq!(emit("warm.c"), cold, "a warm load writes the cold run's C");
    fa::remove_dir_all(pkg.join("native-auto")).expect("remove native-auto");
    assert_eq!(
        emit("gone.c"),
        cold,
        "with the shim removed since the cold run, the program is written as the same C"
    );
    let _ = fa::remove_dir_all(&tree);
}

/// The C `loft <flags> <out> script` writes, with the caches at `cache`, or without any.
fn emitted_c(flags: &[&str], script: &std::path::Path, cache: Option<&std::path::Path>) -> String {
    let c = fa::with_extension(script, "out.c");
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.args(flags)
        .arg(&c)
        .arg(script)
        .current_dir(workspace_root())
        .env_remove("LOFT_STDLIB_CACHE");
    if let Some(dir) = cache {
        cmd.env_remove("LOFT_NO_CACHE").env("XDG_CACHE_HOME", dir);
    } else {
        cmd.env("LOFT_NO_CACHE", "1");
    }
    let ran = cmd.output().expect("run loft");
    assert!(
        ran.status.success(),
        "{flags:?}: {}",
        String::from_utf8_lossy(&ran.stderr)
    );
    fa::read_to_string(&c).expect("read the C")
}

/// `@FR-R-InlineLeaf` (loft#3045) — the image of the standard library another program left
/// says what was parsed, never how this run compiles: the lambdas of a chain are inlined over
/// it as they are over a parsed library.
// @falsified-at: a89f155f60 — the chain's lambdas are called through a function in the C.
#[test]
fn a_program_over_a_cached_standard_library_writes_the_same_c() {
    let tree = std::env::temp_dir().join(format!("loft_arce_modes_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tree);
    fa::create_dir_all(&tree).expect("tree");
    let other = tree.join("other.loft");
    fa::write(&other, "fn main() { println(\"x\"); }\n").expect("script");
    let script = tree.join("chain.loft");
    fa::write(
        &script,
        "fn main() {\n  v = [1, 2, 3];\n  println(\"{v.filter(|n| { n > 1 }).map(|n| { n * 10 })}\");\n}\n",
    )
    .expect("script");
    let cache = tree.join("cache");
    let (ran, said) = run(&other, Some(&cache));
    assert!(ran, "{said}");
    assert!(
        emitted_c(&["--native-emit"], &script, Some(&cache))
            == emitted_c(&["--native-emit"], &script, None),
        "the C over a cached standard library differs from the C over a parsed one"
    );
    let _ = fa::remove_dir_all(&tree);
}

/// `@FR-E-Assert` (loft#3044) — a shipped build leaves out the assertions, so what it caches
/// is no image of the checked program.
// @falsified-at: c4e0f317d2 — `--emit-c` after `--ship` writes C without the assertion.
#[test]
fn a_checked_build_after_a_shipped_one_keeps_its_assertions() {
    let tree = std::env::temp_dir().join(format!("loft_arce_shipped_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tree);
    fa::create_dir_all(&tree).expect("tree");
    let script = tree.join("checked.loft");
    fa::write(
        &script,
        "fn main() {\n  v = [1, 2, 3];\n  assert(len(v) == 3, \"the assertion is here\");\n}\n",
    )
    .expect("script");
    let cache = tree.join("cache");
    let has = |c: &str| c.contains("the assertion is here");
    let ship = ["--native", "--ship", "--native-emit"];
    assert!(
        !has(&emitted_c(&ship, &script, Some(&cache))),
        "a shipped build carries no assertion"
    );
    for checked in [&["--emit-c"][..], &["--native", "--lean", "--native-emit"]] {
        // Each checked build meets the image a shipped one left.
        let _ = emitted_c(&ship, &script, Some(&cache));
        assert!(
            has(&emitted_c(checked, &script, Some(&cache))),
            "{checked:?} after --ship lost the program's assertion"
        );
    }
    let _ = fa::remove_dir_all(&tree);
}

/// `LOFT_NO_CONST=<list>` (`@FR-Const-Value`): in a file the list names, `const` counts as not
/// written, and only there.  The list's lines are part of the cache key, so an edited list is not
/// answered from what the list before it stored, and a list that cannot be used stops the run.
#[test]
fn a_list_of_files_without_const_is_read_by_its_lines() {
    let tmp = std::env::temp_dir().join(format!("loft_no_const_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).expect("make the directory");
    let (script, list) = (tmp.join("main.loft"), tmp.join("list.txt"));
    fa::write(
        tmp.join("other.loft"),
        "pub struct P { pub n: integer }\npub fn grow(p: const P) -> integer { p.n + 10 }\n",
    )
    .expect("write other.loft");
    fa::write(
        &script,
        "use other;\nfn set(p: const other::P) { p.n = 5; }\n\
         fn main() { p = other::P { n: 1 }; set(p); print(\"{p.n} {other::grow(p)}\"); }\n",
    )
    .expect("write main.loft");
    let run = |lines: &str| {
        fa::write(&list, lines).expect("write the list");
        let out = loft::platform::process::harness_command(loft_bin())
            .arg("--interpret")
            .arg(&script)
            .current_dir(workspace_root())
            .env_remove("LOFT_STDLIB_CACHE")
            .env_remove("LOFT_NO_CACHE")
            .env("XDG_CACHE_HOME", tmp.join("cache"))
            .env("LOFT_NO_CONST", &list)
            .output()
            .expect("run loft");
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (out.status.success(), text(&out.stdout) + &text(&out.stderr))
    };
    for _ in 0..2 {
        let (ok, told) = run("# nothing\n\nother.loft\n");
        assert!(
            !ok && told.contains("const"),
            "the file is not listed: {told}"
        );
        let (ok, told) = run("main.loft\n");
        assert!(ok && told.contains("5 15"), "the file is listed: {told}");
    }
    let (ok, told) = run("main.loft\nmian.loft\n");
    assert!(
        !ok && told.contains("there is no file `mian.loft`"),
        "{told}"
    );
    let _ = fa::remove_dir_all(&tmp);
}
