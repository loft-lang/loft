// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! The builder half of the auto-`use` trigger surface (`triggers.rs` § Builder triggers): a
//! library lists the free `pub fn`s a program may call BARE under `[triggers] builders`, and
//! a bare `bag(words)` then loads the package and imports that one name — the one trigger
//! that puts a name into the program's own namespace, so it is declared rather than derived.
//! The cells, each on both backends, against the fixture `tests/lib/builder_pkg`:
//!
//! - a bare call with nothing else naming the package loads it, and the built value's
//!   methods resolve;
//! - the program's own `fn bag` wins, while `builder_pkg::bag(…)` still reaches the library;
//! - a free `pub fn` the manifest does not list (`tally`) is reached only qualified;
//! - a declared name the source has only as a method (`has`) or not at all (`missing`) is
//!   dropped by the derivation and never fires.
use loft::file_access as fa;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// A throwaway project that declares the fixture by path, with one script in it.
fn project(tag: &str, script: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_builder_{}_{tag}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("mkdir");
    fa::write(
        dir.join("loft.toml"),
        format!(
            "[package]\nname = \"usesbag\"\nversion = \"0.1.0\"\n\n[dependencies]\nbuilder_pkg = {{ path = \"{}\" }}\n",
            // A TOML string: a Windows path's backslashes are doubled, as its author writes them.
            root()
                .join("tests/lib/builder_pkg")
                .display()
                .to_string()
                .replace('\\', "\\\\")
        ),
    )
    .expect("manifest");
    fa::write(dir.join("p.loft"), script).expect("script");
    dir
}

/// A working directory outside any project and holding nothing: the shared temp directory can
/// hold another test's package, which a bare call's resolution would read.
fn empty_cwd() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_builder_cwd_{}", std::process::id()));
    let _ = fa::create_dir_all(&dir);
    dir
}

fn run(dir: &std::path::Path, backend: &str) -> (bool, String, String) {
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg(backend)
        .arg(dir.join("p.loft"))
        .env("LOFT_TIMEOUT", "120")
        .current_dir(empty_cwd())
        .output()
        .expect("spawn loft");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).trim_end().to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn expect(tag: &str, script: &str, want: &str) {
    let dir = project(tag, script);
    for backend in ["--interpret", "--native"] {
        let (ok, stdout, stderr) = run(&dir, backend);
        assert!(
            ok && stdout == want,
            "[{tag} {backend}] expected `{want}`:\n{stdout}\n{stderr}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

#[test]
fn a_bare_call_of_a_declared_builder_loads_the_library() {
    expect(
        "bare",
        "fn main() {\n  b = bag([\"pear\", \"apple\", \"pear\"]);\n  a = b.has(\"apple\");\n  p = b.has(\"plum\");\n  println(\"{a} {p} {b.size()}\");\n}\n",
        "true false 2",
    );
}

/// `@FR-Disp-Trigger`: the builder ALONE loads the library, on both passes.  The cell above
/// also calls `b.has(…)`, whose method trigger loads the package by itself, so it hid that the
/// builder half did not: on pass 2 it found the builder already defined (by pass 1) and skipped
/// the load, so `bag` ran with its pass-1 body — "Incorrect var … on n_bag" (@PLN236 D7).  The
/// three forms name nothing of the library but the builder: a stdlib call on the result, a
/// loop over it, and the call with no local at all.
/// @falsified-at: installed main 2026.11.20261130 — all three forms, both backends: "Incorrect
///   var w#index[65535] versus 88 on n_bag" -> `2`.
#[test]
fn a_bare_builder_alone_loads_the_library() {
    expect(
        "builder-only-len",
        "fn main() {\n  b = bag([\"pear\", \"apple\", \"pear\"]);\n  println(\"{len(b)}\");\n}\n",
        "2",
    );
    expect(
        "builder-only-loop",
        "fn main() {\n  n = 0;\n  for e in bag([\"pear\", \"apple\", \"pear\"]) {\n    n += 1;\n  }\n  println(\"{n}\");\n}\n",
        "2",
    );
    expect(
        "builder-only-inline",
        "fn main() {\n  println(\"{len(bag([\\\"pear\\\", \\\"apple\\\", \\\"pear\\\"]))}\");\n}\n",
        "2",
    );
}

#[test]
fn the_programs_own_definition_wins_and_the_qualified_name_reaches_the_library() {
    expect(
        "own",
        "fn bag(words: vector<text>) -> integer {\n  7\n}\n\nfn main() {\n  mine = bag([\"x\"]);\n  theirs = builder_pkg::bag([\"x\", \"y\"]).size();\n  println(\"{mine} {theirs}\");\n}\n",
        "7 2",
    );
}

#[test]
fn a_free_function_that_is_not_declared_is_reached_only_qualified() {
    expect(
        "qualified",
        "fn main() {\n  println(\"{builder_pkg::tally([\"a\", \"b\", \"c\"])}\");\n}\n",
        "3",
    );
    // Bare, it is an unknown function: nothing in the scan maps `tally` to a package.
    let dir = project(
        "undeclared",
        "fn main() {\n  println(\"{tally([\"a\"])}\");\n}\n",
    );
    let (ok, stdout, stderr) = run(&dir, "--interpret");
    assert!(
        !ok && stderr.contains("tally"),
        "a bare `tally` must not auto-load the package:\n{stdout}\n{stderr}"
    );
    let _ = fa::remove_dir_all(&dir);
}

#[test]
fn a_declared_name_the_source_does_not_carry_as_a_free_fn_never_fires() {
    // `has` is a method in the fixture and `missing` is nowhere: neither is a builder, so
    // a bare call of either is the ordinary unknown-function refusal.
    for (tag, script) in [
        ("method", "fn main() {\n  println(\"{has(\"a\")}\");\n}\n"),
        ("missing", "fn main() {\n  println(\"{missing(1)}\");\n}\n"),
    ] {
        let dir = project(tag, script);
        let (ok, stdout, stderr) = run(&dir, "--interpret");
        assert!(
            !ok && stderr.contains(tag.replace("method", "has").as_str()),
            "[{tag}] a bare call must be refused as unknown:\n{stdout}\n{stderr}"
        );
        let _ = fa::remove_dir_all(&dir);
    }
}

/// A REGISTRY dependency fires its type and builder triggers like a `path =` one: the
/// extracted copy under the cache (`LOFT_HOME/.loft/registry/<pkg>-<version>`, the lock's pin)
/// is read in place.  Before, only the catalogue answered for a registry dependency, and
/// it carries no types: `x: sorted<Bag[key]>` was "Undefined type Bag" without a `use`.
#[test]
fn a_registry_dependency_fires_its_type_and_builder_triggers() {
    let home = std::env::temp_dir().join(format!("loft_builder_home_{}", std::process::id()));
    let _ = fa::remove_dir_all(&home);
    let pkg = home
        .join(".loft")
        .join("registry")
        .join("builder_pkg-0.1.0");
    fa::create_dir_all(pkg.join("src")).expect("mkdir");
    for f in ["loft.toml", "src/builder_pkg.loft"] {
        fa::copy(root().join("tests/lib/builder_pkg").join(f), pkg.join(f)).expect("copy");
    }
    let dir = std::env::temp_dir().join(format!("loft_builder_{}_registry", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("mkdir");
    fa::write(
        dir.join("loft.toml"),
        "[package]\nname = \"usesbag\"\nversion = \"0.1.0\"\n\n[dependencies]\nbuilder_pkg = \">=0.1\"\n",
    )
    .expect("manifest");
    fa::write(
        dir.join("loft.lock"),
        "schema_version = 1\n\n[[package]]\nname = \"builder_pkg\"\nversion = \"0.1.0\"\nurl = \"\"\nsha256 = \"\"\nsource = \"registry\"\n",
    )
    .expect("lock");
    fa::write(
        dir.join("p.loft"),
        "fn main() {\n  b = bag([\"pear\", \"apple\", \"pear\"]);\n  x: sorted<Bag[key]> = b;\n  println(\"{x.size()} {b.has(\\\"apple\\\")}\");\n}\n",
    )
    .expect("script");
    for backend in ["--interpret", "--native"] {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg(backend)
            .arg(dir.join("p.loft"))
            .env("LOFT_TIMEOUT", "120")
            .env("LOFT_HOME", &home)
            .current_dir(empty_cwd())
            .output()
            .expect("spawn loft");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.trim_end() == "2 true",
            "[{backend}] the registry dependency's type or builder trigger did not fire:\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = fa::remove_dir_all(&dir);
    let _ = fa::remove_dir_all(&home);
}

/// The triggers come from the copy a `use` would load (`@FR-Disp-Trigger`).  `use` takes a `--lib` directory's
/// copy before an installed one (the testbed's "a dependency you are changing gets an explicit
/// `--lib <its worktree>`"), so the method triggers must too: a method only that copy has,
/// `shout`, fires with a declared registry dependency pinned to an older copy, and with no
/// declaration at all.  The control runs the declaring project without the flag, where the
/// pinned copy has no `shout` and the call must fail — so a pass is the override's doing.
#[test]
fn a_lib_flag_copy_fires_its_own_method_triggers() {
    let tmp = std::env::temp_dir().join(format!("loft_builder_libflag_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let fixture = root().join("tests/lib/builder_pkg");
    // The pinned registry copy: the fixture as it is, version 0.1.0.
    let home = tmp.join("home");
    let pinned = home.join(".loft/registry/builder_pkg-0.1.0");
    // The `--lib` override: the same package one version on, with one method more.
    let override_dir = tmp.join("override");
    let newer = override_dir.join("builder_pkg");
    for (dst, version) in [(&pinned, "0.1.0"), (&newer, "0.2.0")] {
        fa::create_dir_all(dst.join("src")).expect("mkdir");
        let manifest = fa::read_to_string(fixture.join("loft.toml")).expect("manifest");
        fa::write(
            dst.join("loft.toml"),
            manifest.replace("version = \"0.1.0\"", &format!("version = \"{version}\"")),
        )
        .expect("manifest");
        let mut src = fa::read_to_string(fixture.join("src/builder_pkg.loft")).expect("source");
        if version == "0.2.0" {
            src.push_str("\npub fn shout(self: text) -> text { \"{self}!\" }\n");
        }
        fa::write(dst.join("src/builder_pkg.loft"), src).expect("source");
    }
    let script = "fn main() { println(\"hi\".shout()); }\n";
    let declaring = tmp.join("declaring");
    fa::create_dir_all(&declaring).expect("mkdir");
    fa::write(
        declaring.join("loft.toml"),
        "[package]\nname = \"usesbag\"\nversion = \"0.1.0\"\n\n[dependencies]\nbuilder_pkg = \">=0.1\"\n",
    )
    .expect("manifest");
    fa::write(
        declaring.join("loft.lock"),
        "schema_version = 1\n\n[[package]]\nname = \"builder_pkg\"\nversion = \"0.1.0\"\nurl = \"\"\nsha256 = \"\"\nsource = \"registry\"\n",
    )
    .expect("lock");
    fa::write(declaring.join("p.loft"), script).expect("script");
    let bare = tmp.join("bare");
    fa::create_dir_all(&bare).expect("mkdir");
    fa::write(
        bare.join("loft.toml"),
        "[package]\nname = \"bare\"\nversion = \"0.1.0\"\n",
    )
    .expect("manifest");
    fa::write(bare.join("p.loft"), script).expect("script");
    let run_with = |dir: &std::path::Path, backend: &str, lib: bool| {
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.arg(backend);
        if lib {
            cmd.arg("--lib").arg(&override_dir);
        }
        let out = cmd
            .arg(dir.join("p.loft"))
            .env("LOFT_TIMEOUT", "120")
            .env("LOFT_HOME", &home)
            .env("LOFT_NO_CACHE", "1")
            .current_dir(empty_cwd())
            .output()
            .expect("spawn loft");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).trim_end().to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    for backend in ["--interpret", "--native"] {
        for (dir, what) in [
            (&declaring, "a declared dependency"),
            (&bare, "no declaration"),
        ] {
            let (ok, stdout, stderr) = run_with(dir, backend, true);
            assert!(
                ok && stdout == "hi!",
                "[{backend}, {what}] the --lib copy's method did not fire:\n{stdout}\n{stderr}"
            );
        }
        let (ok, stdout, stderr) = run_with(&declaring, backend, false);
        assert!(
            !ok && stderr.contains("shout"),
            "[{backend}] without the flag the pinned copy has no `shout`, so the call must fail:\n{stdout}\n{stderr}"
        );
    }
    let _ = fa::remove_dir_all(&tmp);
}

/// Write a trigger-enabled package `name` under `dir` whose one method is `method`.
fn trigger_pkg(dir: &std::path::Path, name: &str, method: &str) {
    let pkg = dir.join(name);
    fa::create_dir_all(pkg.join("src")).expect("mkdir");
    fa::write(
        pkg.join("loft.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[triggers]\nenabled = true\n"
        ),
    )
    .expect("manifest");
    fa::write(
        pkg.join(format!("src/{name}.loft")),
        format!("pub fn {method}(self: text) -> text {{ \"{name} {{self}}\" }}\n"),
    )
    .expect("source");
}

/// Run `prog` with the given `--lib` and `LOFT_LIB` directories, in an empty home so no
/// installed copy or catalogue answers: (success, stdout, stderr).
fn run_trigger(
    prog: &std::path::Path,
    backend: &str,
    lib: Option<&std::path::Path>,
    loft_lib: Option<&std::path::Path>,
    home: &std::path::Path,
) -> (bool, String, String) {
    let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    cmd.arg(backend);
    if let Some(l) = lib {
        cmd.arg("--lib").arg(l);
    }
    if let Some(l) = loft_lib {
        cmd.env("LOFT_LIB", l);
    } else {
        cmd.env_remove("LOFT_LIB");
    }
    let out = cmd
        .arg(prog)
        .env("LOFT_TIMEOUT", "120")
        .env("LOFT_HOME", home)
        .env("LOFT_NO_CACHE", "1")
        .current_dir(empty_cwd())
        .output()
        .expect("spawn loft");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).trim_end().to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

/// `@FR-Disp-Trigger` (loft#2095, D-disp-6): `use` searches the `LOFT_LIB` directories just
/// after `--lib`, so a bare method call reaches a trigger-enabled package found there, as it
/// reaches one under `--lib` — both when nothing declares the package and when the project's
/// manifest declares it with no other copy to load.  The control runs without `LOFT_LIB`,
/// where nothing provides the method and the call must fail.
#[test]
fn a_loft_lib_package_fires_its_method_triggers() {
    let tmp = std::env::temp_dir().join(format!("loft_trigger_loftlib_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let home = tmp.join("home");
    fa::create_dir_all(&home).expect("mkdir");
    let solo = tmp.join("solo");
    trigger_pkg(&solo, "twc", "only_twc");
    let script = "fn main() { println(\"x\".only_twc()); }\n";
    let bare = tmp.join("bare");
    fa::create_dir_all(&bare).expect("mkdir");
    fa::write(bare.join("p.loft"), script).expect("script");
    let declaring = tmp.join("declaring");
    fa::create_dir_all(&declaring).expect("mkdir");
    fa::write(
        declaring.join("loft.toml"),
        "[package]\nname = \"usestwc\"\nversion = \"0.1.0\"\n\n[dependencies]\ntwc = \">=0.1\"\n",
    )
    .expect("manifest");
    fa::write(declaring.join("p.loft"), script).expect("script");
    for backend in ["--interpret", "--native"] {
        for (dir, what) in [
            (&bare, "no declaration"),
            (&declaring, "a declared dependency"),
        ] {
            let (ok, stdout, stderr) =
                run_trigger(&dir.join("p.loft"), backend, None, Some(&solo), &home);
            assert!(
                ok && stdout == "twc x",
                "[{backend}, {what}] the LOFT_LIB package's method did not fire:\n{stdout}\n{stderr}"
            );
        }
        let (ok, stdout, stderr) = run_trigger(&bare.join("p.loft"), backend, None, None, &home);
        assert!(
            !ok && stderr.contains("only_twc"),
            "[{backend}] without LOFT_LIB nothing provides `only_twc`, so the call must fail:\n{stdout}\n{stderr}"
        );
    }
    let _ = fa::remove_dir_all(&tmp);
}

/// `@FR-Disp-Trigger`: a name the program declares is in reach, so it is no trigger — and an
/// enum's VARIANT is declared as surely as a struct is.  A struct-enum variant is written
/// `Run { speed: 9 }`, the shape the type half of the trigger scan reads as a type, so a
/// program with its own `Run` variant loaded a `LOFT_LIB` package's `struct Run` over it
/// ("Unknown field Run.speed"), wherever the enum was declared.  The control names `Run` with
/// no declaration of its own, where the package must still fire.
/// @falsified-at: 0526fcd0e — "[--interpret, below] want 9: error: Unknown field Run.speed"
///   (the exemption scanning type names only, as main had it).
#[test]
fn a_programs_own_enum_variant_is_no_type_trigger() {
    let tmp = std::env::temp_dir().join(format!("loft_trigger_variant_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let home = tmp.join("home");
    fa::create_dir_all(&home).expect("mkdir");
    let libs = tmp.join("libs");
    let pkg = libs.join("runpkg");
    fa::create_dir_all(pkg.join("src")).expect("mkdir");
    fa::write(
        pkg.join("loft.toml"),
        "[package]\nname = \"runpkg\"\nversion = \"0.1.0\"\n\n[triggers]\nenabled = true\n",
    )
    .expect("manifest");
    fa::write(
        pkg.join("src/runpkg.loft"),
        "pub struct Run { pub ok: boolean, pub code: integer }\n",
    )
    .expect("source");
    let body = "fn main() {\n  m = Run { speed: 9 };\n  println(\"{match m { Run { speed } => speed, _ => 0 }}\");\n}\n";
    let cases = [
        ("below", format!("{body}enum Mode {{ Idle, Run {{ speed: integer }} }}\n")),
        ("above", format!("enum Mode {{ Idle, Run {{ speed: integer }} }}\n{body}")),
        (
            "generic",
            "fn main() {\n  m: G<integer> = Run { speed: 9 };\n  println(\"{match m { Run { speed } => speed, _ => 0 }}\");\n}\nenum G<T> { Stop, Run { speed: T } }\n".to_string(),
        ),
        (
            "control",
            "fn main() {\n  r = Run { ok: true, code: 9 };\n  println(\"{r.code}\");\n}\n".to_string(),
        ),
    ];
    let progs = tmp.join("progs");
    fa::create_dir_all(&progs).expect("mkdir");
    for (what, src) in &cases {
        fa::write(progs.join(format!("{what}.loft")), src).expect("script");
    }
    for backend in ["--interpret", "--native"] {
        for (what, _) in &cases {
            let (ok, stdout, stderr) = run_trigger(
                &progs.join(format!("{what}.loft")),
                backend,
                None,
                Some(&libs),
                &home,
            );
            assert!(
                ok && stdout == "9",
                "[{backend}, {what}] want 9:\n{stdout}\n{stderr}"
            );
        }
    }
    let _ = fa::remove_dir_all(&tmp);
}

/// `@FR-Disp-Trigger` (loft#2094, D-disp-5): a method two trigger-enabled packages of one
/// search step both provide is refused by name — both packages and the `use` that settles
/// it — instead of reading as an unknown method, and no directory order picks one.  The
/// control adds the `use`, which must run.
#[test]
fn a_method_two_packages_provide_is_refused_naming_both() {
    let tmp = std::env::temp_dir().join(format!("loft_trigger_twice_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let home = tmp.join("home");
    fa::create_dir_all(&home).expect("mkdir");
    let libs = tmp.join("libs");
    trigger_pkg(&libs, "twa", "hum");
    trigger_pkg(&libs, "twb", "hum");
    let prog = tmp.join("both.loft");
    fa::write(&prog, "fn main() { println(\"x\".hum()); }\n").expect("script");
    let settled = tmp.join("settled.loft");
    fa::write(
        &settled,
        "use twb::*;\nfn main() { println(\"x\".hum()); }\n",
    )
    .expect("script");
    for backend in ["--interpret", "--native"] {
        let (ok, stdout, stderr) = run_trigger(&prog, backend, Some(&libs), None, &home);
        assert!(
            !ok && stderr.contains("`hum` is provided by both `twa` and `twb`")
                && stderr.contains("`use twa::*;` or `use twb::*;`"),
            "[{backend}] the ambiguous trigger was not refused by name:\n{stdout}\n{stderr}"
        );
        let (ok, stdout, stderr) = run_trigger(&settled, backend, Some(&libs), None, &home);
        assert!(
            ok && stdout == "twb x",
            "[{backend}] `use twb::*;` must settle it:\n{stdout}\n{stderr}"
        );
    }
    let _ = fa::remove_dir_all(&tmp);
}

/// `@FR-Disp-Trigger` (loft#2094, D-disp-5), the catalogue half: a method two PUBLISHED
/// packages provide is left out of the catalogue's trigger map (no package is guessed), and
/// the call is refused naming both instead of reading as an unknown method.  The index is a
/// fake one in an otherwise empty home, so nothing installed answers.
#[test]
fn a_method_two_catalogue_packages_provide_is_refused_naming_both() {
    let tmp = std::env::temp_dir().join(format!("loft_trigger_catalog_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let home = tmp.join("home");
    fa::create_dir_all(home.join(".loft/registry")).expect("mkdir");
    let version = |trigger: &str| {
        format!(
            r#"{{ "categories": [], "yanked": [], "versions": {{ "0.1.0": {{
                "url": "https://example.invalid/p.tar.gz", "sha256": "s", "size": 1,
                "loft": ">=0.8", "triggers": ["{trigger}"],
                "published": "2026-10-20T00:00:00Z" }} }} }}"#
        )
    };
    fa::write(
        home.join(".loft/registry/index.json"),
        format!(
            r#"{{ "schema_version": 1, "updated": "2026-10-20T00:00:00Z", "packages": {{
                "cata": {}, "catb": {} }} }}"#,
            version("hum:text"),
            version("hum:integer")
        ),
    )
    .expect("index");
    let prog = tmp.join("p.loft");
    fa::write(&prog, "fn main() { println(\"x\".hum()); }\n").expect("script");
    for backend in ["--interpret", "--native"] {
        let (ok, stdout, stderr) = run_trigger(&prog, backend, None, None, &home);
        assert!(
            !ok && stderr.contains("`hum` is provided by both `cata` and `catb`"),
            "[{backend}] the catalogue's ambiguous trigger was not refused by name:\n{stdout}\n{stderr}"
        );
    }
    let _ = fa::remove_dir_all(&tmp);
}

/// `@FR-Disp-Trigger` (loft#2393): a method the program DECLARES is in reach, so calling it
/// loads no library that exports a method of the same name.  The package here cannot
/// compile, so loading it is visible as a failure: the program calling its own `poke` must
/// run; the control — a bare `"x".poke()` and no `poke` of the program's own — must load it
/// and fail; and a `poke` on a receiver the program's own method does not take is refused
/// naming the library and the `use` that brings it in.
#[test]
fn a_method_the_program_declares_loads_no_library() {
    let tmp = std::env::temp_dir().join(format!("loft_trigger_own_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let home = tmp.join("home");
    fa::create_dir_all(&home).expect("mkdir");
    let lib = tmp.join("lib");
    let pkg = lib.join("twd");
    fa::create_dir_all(pkg.join("src")).expect("mkdir");
    fa::write(
        pkg.join("loft.toml"),
        "[package]\nname = \"twd\"\nversion = \"0.1.0\"\n\n[triggers]\nenabled = true\n",
    )
    .expect("manifest");
    fa::write(
        pkg.join("src/twd.loft"),
        "pub fn poke(self: text) -> text { not_defined_anywhere(self) }\n",
    )
    .expect("source");
    let own = "struct Cv { n: integer }\nfn poke(self: Cv) -> integer { self.n + 1 }\n\
               fn main() { c = Cv { n: 41 }; println(\"{c.poke()}\"); }\n";
    let bare = "fn main() { println(\"x\".poke()); }\n";
    let other = "struct Cv { n: integer }\nfn poke(self: Cv) -> integer { self.n }\n\
                 fn main() { println(\"x\".poke()); }\n";
    // A GENERIC method names its type variables between the name and `(`.
    let generic = "fn poke < T > (self: vector<T>) -> integer { len(self) + 40 }\n\
                   fn main() { v: vector<integer> = [1, 2]; println(\"{v.poke()}\"); }\n";
    for (tag, src) in [
        ("own", own),
        ("bare", bare),
        ("other", other),
        ("generic", generic),
    ] {
        fa::write(tmp.join(format!("{tag}.loft")), src).expect("script");
    }
    for backend in ["--interpret", "--native-c"] {
        for own in ["own", "generic"] {
            let (ok, stdout, stderr) = run_trigger(
                &tmp.join(format!("{own}.loft")),
                backend,
                Some(&lib),
                None,
                &home,
            );
            assert!(
                ok && stdout == "42",
                "[{backend}] the program's own `poke` ({own}) loaded the library:\n{stdout}\n{stderr}"
            );
        }
        let (ok, stdout, stderr) =
            run_trigger(&tmp.join("bare.loft"), backend, Some(&lib), None, &home);
        assert!(
            !ok && stderr.contains("not_defined_anywhere"),
            "[{backend}] the control must load the library and fail on its body:\n{stdout}\n{stderr}"
        );
        let (ok, stdout, stderr) =
            run_trigger(&tmp.join("other.loft"), backend, Some(&lib), None, &home);
        assert!(
            !ok && stderr.contains("the library `twd` provides a `poke` method")
                && stderr.contains("use twd::*;"),
            "[{backend}] a `poke` on another receiver must name the library and its `use`:\n{stdout}\n{stderr}"
        );
    }
    let _ = fa::remove_dir_all(&tmp);
}

/// A package beside the program is read only for the triggers it declares, so its manifest's
/// errors are not the program's: a sibling whose manifest is refused (here, a Rust native part)
/// does not stop a program that never uses it, while a package a trigger loads is still read,
/// and refused, where it is used.
#[test]
fn a_refused_package_beside_the_program_does_not_stop_it() {
    let sibling =
        std::env::temp_dir().join(format!("loft_builder_{}_refusedsib", std::process::id()));
    let _ = fa::remove_dir_all(&sibling);
    fa::create_dir_all(&sibling).expect("mkdir");
    fa::write(
        sibling.join("loft.toml"),
        "[package]\nname = \"refusedsib\"\nversion = \"0.1.0\"\n\n[native]\ncrate = \"x\"\n",
    )
    .expect("manifest");
    expect(
        "besiderefused",
        "fn main() {\n  b = bag([\"pear\", \"apple\", \"pear\"]);\n  a = b.has(\"apple\");\n  p = b.has(\"plum\");\n  println(\"{a} {p} {b.size()}\");\n}\n",
        "true false 2",
    );
    let _ = fa::remove_dir_all(&sibling);
}

/// `@FR-Disp-Trigger`: a builder trigger imports its library's types a field names bare
/// (`sorted<Bag[key]>`) in a per-file build too, where the library is placed from its header
/// at once instead of parsed while the program's file waits.  The first build stores the
/// state; the second places `builder_pkg`.  By hand: `bag` keeps "apple" and "pear" once, so
/// `2 true`.
/// @falsified-at: 6781e78d4b — the second `--native` per-file build: "Undefined type Bag — it
///   is in `builder_pkg`, which nothing this file imports passes on".
#[test]
fn a_builders_types_are_imported_when_its_library_is_placed() {
    let dir = project(
        "placed",
        "struct Basket { names: sorted<Bag[key]>, tag: text }\n\
         fn main() {\n  k = Basket { names: bag([\"pear\", \"apple\", \"pear\"]), tag: \"t\" };\n  \
         println(\"{k.names.size()} {k.names.has(\\\"apple\\\")}\");\n}\n",
    );
    for build in ["first", "second"] {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg("--native")
            .arg(dir.join("p.loft"))
            .env("LOFT_TIMEOUT", "120")
            .env("LOFT_PER_FILE", "1")
            .current_dir(empty_cwd())
            .output()
            .expect("spawn loft");
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).trim_end() == "2 true",
            "[{build} build]\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = fa::remove_dir_all(&dir);
}
