// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! loft#1684 — a program whose library has dependencies, or builds native, warms like any
//! other.
//!
//! Resolving a cached registry package appends the registry root to `p.lib_dirs`, and the
//! program cache was keyed on `p.lib_dirs` AFTER the parse, while the warm load looks it up
//! BEFORE: every such program saved its bundle under a name its next run never computed,
//! and cold-parsed on every launch.  Independently, a program whose libraries compiled to an
//! auto-native cdylib — every registry library does by default — never saved a bundle at
//! all.  Together: `use graphics;` alone cost ~1.1 s and 80 MB per run.
//!
//! Every cell asserts the program's ANSWER beside the cache verdict, which it reads off
//! `LOFT_TRACE_WARM=1` (a named hit or a named miss), never off timing.
//!
//! @falsified-at: hand-measured (2026-09-26), two sabotages, one per half of the fix:
//!   - `save_program` keyed on `p.lib_dirs` again (the post-parse search path): c1's second
//!     run names `[warm] manifest: no manifest at …` where this file says `[warm] hit`;
//!   - the save gated on `!has_auto_native` again: no bundle is written, and c1 fails the
//!     same way.
//!
//!   The answer stays `probepkg-0.1.0 45` under both.  CHANNEL: the cache verdict (the trace
//!   line), not the value.

use loft::file_access as fa;
use std::path::{Path, PathBuf};

fn write(path: &Path, body: &str) {
    fa::create_dir_all(path.parent().unwrap()).expect("mkdir");
    fa::write(path, body).expect("write");
}

/// A private tree with a library `probepkg` under `libs/` (the search path the run is given)
/// that DEPENDS on `probedep` by a path OUTSIDE it (`ext/`).  The dependency is what makes the
/// case: registering a package's `[dependencies]` appends the dependency's parent to the
/// search path mid-parse — for a registry package that is the registry root, which is how
/// `use graphics;` (→ mesh3d, glb) reached it.  A path dependency takes the same step without
/// a registry, so the cell needs no index and no network.  `probe_id()` answers the
/// library's name and version, and `probe_sum` crosses into the dependency.
fn home_with_package(tag: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("loft_1684_{tag}_{}", std::process::id()));
    let _ = fa::remove_dir_all(&home);
    write(
        &home.join("ext/probedep/loft.toml"),
        "[package]\nname = \"probedep\"\nversion = \"0.1.0\"\nloft = \">=0.8\"\n\n\
         [library]\nentry = \"src/probedep.loft\"\n",
    );
    write(
        &home.join("ext/probedep/src/probedep.loft"),
        "pub fn dep_sum(n: integer) -> integer { s = 0; for i in 0..n { s += i; } s }\n",
    );
    write(
        &home.join("libs/probepkg/loft.toml"),
        "[package]\nname = \"probepkg\"\nversion = \"0.1.0\"\nloft = \">=0.8\"\n\n\
         [library]\nentry = \"src/probepkg.loft\"\n\n\
         [dependencies]\nprobedep = { path = \"../../ext/probedep\" }\n",
    );
    write(
        &home.join("libs/probepkg/src/probepkg.loft"),
        "pub use probedep::*;\n\
         pub fn probe_id() -> text { return \"probepkg-0.1.0\"; }\n\
         pub fn probe_sum(n: integer) -> integer { dep_sum(n) }\n",
    );
    write(
        &home.join("proj/s.loft"),
        "use probepkg::*;\nfn main() { println(\"{probe_id()} {probe_sum(10)}\"); }\n",
    );
    home
}

/// One `--interpret` run of the project's script with the program cache forced on (a
/// `target/` build disables it by default) in a private cache dir, offline, traced.
fn run(home: &Path, env: &[(&str, &str)]) -> String {
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.args(["--interpret", "--lib"])
        .arg(home.join("libs"))
        .arg("s.loft")
        .env("LOFT_HOME", home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env_remove("LOFT_NO_CACHE")
        .env("LOFT_TRACE_WARM", "1")
        .env("LOFT_OFFLINE", "1")
        .env_remove("LOFT_NO_CACHE")
        .env_remove("LOFT_NO_NATIVE_LIBS")
        .env("LOFT_TIMEOUT", "240")
        .current_dir(home.join("proj"));
    // The cell's own switches last, so the defaults above cannot remove them.
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

const ANSWER: &str = "probepkg-0.1.0 45";

/// The IR images the cache holds (`*.store`), by file name.  @C70: the standard library and
/// the whole program are imaged, and a library never is on its own — it is recorded by its
/// artifacts in the program's manifest.
fn ir_images(home: &Path) -> Vec<String> {
    let mut out: Vec<String> = fa::read_dir(home.join("cache/loft"))
        .into_iter()
        .flatten()
        .filter_map(|e| fa::file_name(e.os_spelling()))
        .filter(|n| n.ends_with(".store"))
        .collect();
    out.sort();
    out
}

/// The auto-native cdylibs the saved manifest records (`alib` lines).
fn recorded_artifacts(home: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in fa::read_dir(home.join("cache/loft")).into_iter().flatten() {
        let p = e.os_spelling();
        if fa::has_extension(&p, "manifest")
            && let Ok(text) = fa::read_to_string(&p)
        {
            out.extend(
                text.lines()
                    .filter_map(|l| l.strip_prefix("alib "))
                    .map(String::from),
            );
        }
    }
    out
}

/// c0 — a run over a library with no unit interprets it and warms; once the unit is built, the
/// saved image is a named miss and the run adopts the unit (loft#2903).
/// c1 — the second run of an unchanged program that uses a registry package is a warm HIT,
/// and answers the same; the manifest records the library's auto-native cdylib.
/// c2 — that cdylib removed: a named miss, the same answer, and the run after warms again.
/// c3 — `LOFT_NO_NATIVE_LIBS=1` over a bundle marked native: a miss and the
/// same answer, never a replay of the native marks.
///
/// @C70 — no per-library IR snapshot: one image for the program, a library recorded as its
/// artifacts.
#[test]
fn a_program_whose_library_has_dependencies_or_builds_native_warms() {
    let home = home_with_package("warm");

    // The build keeps no program image of its own, so the ones counted below are plain runs'.
    const BUILD: &[(&str, &str)] = &[("LOFT_REQUIRE_NATIVE", "1"), ("LOFT_NO_CACHE", "1")];
    let unbuilt = run(&home, &[]);
    assert!(unbuilt.contains(ANSWER), "c0 answer:\n{unbuilt}");
    let rewarmed = run(&home, &[]);
    assert!(
        rewarmed.contains(ANSWER) && rewarmed.contains("[warm] hit"),
        "c0: a program whose library is interpreted warms too:\n{rewarmed}"
    );
    let built = run(&home, BUILD);
    assert!(built.contains(ANSWER), "c0 build answer:\n{built}");

    let cold = run(&home, &[]);
    assert!(
        cold.contains(ANSWER) && cold.contains("[warm] miss: a unit was built since"),
        "c0: the image of an interpreted library must not outlive its missing unit:\n{cold}"
    );
    let warm = run(&home, &[]);
    assert!(warm.contains(ANSWER), "c1 warm answer:\n{warm}");
    assert!(
        warm.contains("[warm] hit"),
        "c1: the second run of an unchanged program must be a warm hit (loft#1684):\n{warm}"
    );
    // @C70 — one image for the program and none per library: `probepkg` and the `probedep`
    // it depends on are inside the program's bundle, not imaged beside it.
    let images = ir_images(&home);
    assert!(
        images
            .iter()
            .all(|n| n.starts_with("stdlib-") || n.starts_with("program-"))
            && images.iter().filter(|n| n.starts_with("program-")).count() == 1,
        "c1: the cache holds the stdlib image and ONE program image, never one per library \
         (@C70); found {images:?}"
    );
    // The manifest also records the compiled standard library the run adopted, from the
    // `stdlib-units/` every test of the binary shares: removing it here would pull it from
    // under a concurrent test (on Windows the delete is refused while one has it loaded).
    // c2 asks about the library's own cdylib.
    let arts: Vec<String> = recorded_artifacts(&home)
        .into_iter()
        .filter(|a| !fa::file_name(a).is_some_and(|n| n.starts_with("loft_stdlib_")))
        .collect();
    assert!(
        !arts.is_empty(),
        "c1: the manifest must record the library's auto-native cdylib (alib)"
    );

    for a in &arts {
        fa::remove_file(a).expect("remove the recorded cdylib");
    }
    let gone = run(&home, &[]);
    assert!(
        gone.contains(ANSWER),
        "c2 answer with the cdylib gone:\n{gone}"
    );
    assert!(
        gone.contains("[warm] miss: auto-native artifact"),
        "c2: a missing recorded cdylib must be a named miss:\n{gone}"
    );
    let again = run(&home, &[]);
    assert!(
        again.contains(ANSWER) && again.contains("[warm] hit"),
        "c2 re-warm:\n{again}"
    );

    let nolibs = run(&home, &[("LOFT_NO_NATIVE_LIBS", "1")]);
    assert!(nolibs.contains(ANSWER), "c3 answer:\n{nolibs}");
    // Either miss is the promise: the environment keys a slot of its own (loft#1697), and
    // `native_lib_context` still guards a context that reaches the slot some other way.
    assert!(
        nolibs.contains("[warm] miss") && !nolibs.contains("[warm] hit"),
        "c3: a bundle marked native must not serve a LOFT_NO_NATIVE_LIBS run:\n{nolibs}"
    );

    let _ = fa::remove_dir_all(&home);
}

/// A manifest decides which sources a program is made of, so editing one is a miss even when
/// every source is unchanged.  The bundle hashed only the parsed sources: dropping
/// `probepkg`'s `[dependencies]` line left `probedep`'s source in place, and the warm load
/// still answered `probepkg-0.1.0 45` for a program that no longer compiles.  Each source's
/// nearest `loft.toml` is hashed beside it now.
///
/// @falsified-at: hand-measured (2026-10-09) — `save_program` without the manifests: the
///   third run names `[warm] hit` and answers `probepkg-0.1.0 45`.  CHANNEL: the cache verdict
///   and the value together.
#[test]
fn an_edited_manifest_is_a_miss_even_when_no_source_changed() {
    let home = home_with_package("manifest_edit");
    let lib_manifest = home.join("libs/probepkg/loft.toml");
    let declared = fa::read_to_string(&lib_manifest).expect("read the manifest");

    let cold = run(&home, &[]);
    assert!(cold.contains(ANSWER), "cold answer:\n{cold}");
    let warm = run(&home, &[]);
    assert!(
        warm.contains(ANSWER) && warm.contains("[warm] hit"),
        "warm:\n{warm}"
    );

    let undeclared = declared
        .split("[dependencies]")
        .next()
        .expect("the manifest's head")
        .to_string();
    write(&lib_manifest, &undeclared);
    let edited = run(&home, &[]);
    assert!(
        !edited.contains("[warm] hit") && edited.contains("loft.toml changed"),
        "an edited manifest must be a named miss:\n{edited}"
    );
    assert!(
        !edited.contains(ANSWER),
        "without its dependency the program must not answer as before:\n{edited}"
    );

    write(&lib_manifest, &declared);
    let restored = run(&home, &[]);
    assert!(restored.contains(ANSWER), "restored answer:\n{restored}");

    let _ = fa::remove_dir_all(&home);
}

/// A `use` takes the first place that holds the name, so a kept program answers only while the
/// places before the one it took are still empty (loft#3173).  Each cell runs a program whose
/// `probe` came from the last place, fills an earlier one, and expects that copy at once:
/// taken from the cache, the answer stayed `last`.
///
/// @falsified-at: hand-measured (2026-12-27) — without the `seen` lines every cell answers
///   `last` with `[warm] hit`.  CHANNEL: the value, and the cache verdict beside it.
#[test]
fn a_place_that_comes_to_hold_the_name_is_a_miss() {
    let root = std::env::temp_dir().join(format!("loft_3173_{}", std::process::id()));
    let _ = fa::remove_dir_all(&root);
    let source = |answer: &str| format!("pub fn from() -> text {{ \"{answer}\" }}\n");
    // The cell's name, whether its script lies in a project, and the place that fills.
    let cells: [(&str, bool, &str); 6] = [
        ("flag", true, "flags/probe.loft"),
        ("project_lib", false, "app/lib/probe.loft"),
        ("beside", false, "app/probe.loft"),
        ("sibling", true, "probe/src/probe.loft"),
        ("loft_lib", true, "env/probe.loft"),
        ("user_lib", true, "home/.loft/lib/probe/src/probe.loft"),
    ];
    for (name, project, fills) in cells {
        let at = root.join(name);
        let release = at.join("home/.loft/registry/probe-0.1.0");
        write(
            &release.join("loft.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.1.0\"\n\n\
             [library]\nentry = \"src/probe.loft\"\n",
        );
        write(&release.join("src/probe.loft"), &source("last"));
        if project {
            write(
                &at.join("app/loft.toml"),
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
                 [dependencies]\nprobe = \">=0.1\"\n",
            );
        }
        write(
            &at.join("app/s.loft"),
            "use probe;\nfn main() { println(\"from {probe::from()}\"); }\n",
        );
        let run = || {
            let out =
                loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")))
                    .args(["--interpret", "--lib"])
                    .arg(at.join("flags"))
                    .arg("s.loft")
                    .env("LOFT_HOME", at.join("home"))
                    .env("HOME", at.join("home"))
                    .env("USERPROFILE", at.join("home"))
                    .env("LOFT_LIB", at.join("env"))
                    // One cache for all cells: the standard library is made ready once.
                    .env("XDG_CACHE_HOME", root.join("cache"))
                    .env("LOFT_TRACE_WARM", "1")
                    .env("LOFT_OFFLINE", "1")
                    .env("LOFT_NO_NATIVE_LIBS", "1")
                    .env_remove("LOFT_NO_CACHE")
                    .env("LOFT_TIMEOUT", "240")
                    .current_dir(at.join("app"))
                    .output()
                    .expect("spawn loft");
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        };
        let cold = run();
        assert!(cold.contains("from last"), "{name}, cold:\n{cold}");
        let warm = run();
        assert!(
            warm.contains("from last") && warm.contains("[warm] hit"),
            "{name}, warm:\n{warm}"
        );
        write(&at.join(fills), &source("first"));
        let filled = run();
        assert!(
            filled.contains("from first") && !filled.contains("[warm] hit"),
            "{name}, after {fills} came:\n{filled}"
        );
        let again = run();
        assert!(
            again.contains("from first") && again.contains("[warm] hit"),
            "{name}, warm again:\n{again}"
        );
    }
    let _ = fa::remove_dir_all(&root);
}

/// A page carries the fonts and files its libraries declare, whichever build of it this is: the
/// second one loads the kept program, whose `use` lines are not read again (loft#3662).  The
/// file's name holds a space, which the manifest's line has to carry too.
///
/// @falsified-at 7929b9945b: hand-measured with these files on a loft of that commit, before the
///   declarations were kept: the first page carries both, the second is a hit and carries neither.
///   CHANNEL: the page's text.
///
/// Skipped where clang, `wasm-ld` or its WASI sysroot is missing.
#[test]
fn a_page_built_again_carries_what_its_libraries_declare() {
    let have = |tool: &str| {
        loft::platform::process::harness_command(tool)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !have("clang") || !have("wasm-ld") {
        eprintln!("skipped: needs clang and wasm-ld");
        return;
    }
    let root = std::env::temp_dir().join(format!("loft_3662_{}", std::process::id()));
    let _ = fa::remove_dir_all(&root);
    write(
        &root.join("app/loft.toml"),
        "[package]\nname = \"app\"\n\n[dependencies]\nlib1 = { path = \"../lib1\" }\n",
    );
    write(
        &root.join("lib1/loft.toml"),
        "[package]\nname = \"lib1\"\n\n[[embed]]\npath = \"assets/two words.txt\"\n\n\
         [[font]]\nfamily = \"LibFace\"\nurl = \"fonts/LibFace.woff2\"\n",
    );
    write(&root.join("lib1/assets/two words.txt"), "hello");
    write(
        &root.join("lib1/src/lib1.loft"),
        "pub fn w() -> text { file(\"assets/two words.txt\").content() ?? \"gone\" }\n",
    );
    write(
        &root.join("app/src/app.loft"),
        "use lib1;\nfn main() { println(\"got {lib1::w()}\"); }\n",
    );
    let build = |name: &str| {
        let html = root.join(name);
        let out =
            loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")))
                .arg("--html")
                .arg(&html)
                .arg("src/app.loft")
                .env("LOFT_HOME", root.join("home"))
                .env("HOME", root.join("home"))
                .env("USERPROFILE", root.join("home"))
                .env("XDG_CACHE_HOME", root.join("cache"))
                .env("LOFT_TRACE_WARM", "1")
                .env("LOFT_OFFLINE", "1")
                .env_remove("LOFT_NO_CACHE")
                .env("LOFT_TIMEOUT", "240")
                .current_dir(root.join("app"))
                .output()
                .expect("spawn loft");
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        if said.contains("toolchain is incomplete") {
            return None;
        }
        assert!(out.status.success(), "{name}:\n{said}");
        let page = fa::read_to_string(&html).expect("read the page");
        let carries = [
            page.contains("two words.txt"),
            page.contains("LibFace.woff2"),
        ];
        Some((said.contains("[warm] hit"), carries))
    };
    let Some(first) = build("one.html") else {
        eprintln!("skipped: no WASI sysroot for clang");
        return;
    };
    assert_eq!(first, (false, [true, true]), "the first page");
    assert_eq!(build("two.html"), Some((true, [true, true])), "the second");
    let _ = fa::remove_dir_all(&root);
}

/// What the manifest of a used package puts into `Data` has to come back with a kept program,
/// whose `use` lines are not read again: every table the registration fills is named by the
/// kept program's reader, or stands here with the reason it need not be.
#[test]
fn every_table_a_used_package_fills_comes_back_with_a_kept_program() {
    /// Read by nothing: the symbols it names are on the definitions, which the image holds.
    const NOT_KEPT: [&str; 1] = ["native_symbols"];
    let source: String = fa::read_to_string("src/parser/packages.rs")
        .expect("read packages.rs")
        .split_whitespace()
        .collect();
    let kept = fa::read_to_string("src/startup_cache.rs").expect("read startup_cache.rs");
    let mut filled: Vec<&str> = source
        .split("self.data.")
        .skip(1)
        .filter_map(|after| {
            let end = after.find(|c: char| !c.is_ascii_alphanumeric() && c != '_')?;
            let (table, how) = after.split_at(end);
            let fills = [".push(", ".insert(", ".extend("];
            fills.iter().any(|f| how.starts_with(f)).then_some(table)
        })
        .collect();
    filled.sort_unstable();
    filled.dedup();
    assert!(
        filled.contains(&"declared_fonts") && filled.contains(&"wasm_bridge_routes"),
        "the registration is not read any more: {filled:?}"
    );
    filled.retain(|t| !kept.contains(t) && !NOT_KEPT.contains(t));
    assert!(
        filled.is_empty(),
        "a second run of a program has no {filled:?}: write and read them in src/startup_cache.rs"
    );
}
