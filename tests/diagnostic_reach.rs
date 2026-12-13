// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! loft#1260 — **a diagnostic reaches only whoever can act on its cure.**
//!
//! The reach axis is orthogonal to the tier one: `Level` decides whether ignoring a
//! diagnostic can produce a wrong result, and so whether it gates CI; reach decides who is
//! addressed at all.  Every `warning` and `advice` loft emits names a cure that is an edit
//! at the site it points at, so one pointing into a dependency is noise that reads as the
//! reader's own defect — the Parser chapter of the reference, four `parser::parse` calls
//! long, printed eleven notes about the internals of two libraries the reader did not write.
//!
//! What makes this delicate is not the silencing, it is **the scope**.  The obvious rule —
//! "the entry file is mine" — is wrong, and was already shipped wrong: under `loft test` a
//! package's entry is `tests/*.loft` while the code under review is `src/*.loft`, so an
//! entry-file rule silences a library's lints in the one run that exists to catch them.
//! `same_lint_reaches_the_library_author_who_can_fix_it` is the cell that pins that, and it
//! is the one that failed before this landed: `linked-group-apart` gated itself on
//! `Data::source_is_owned` (`source == MAIN_SOURCE`) and was silent in its own package's
//! test run while firing for the same struct in an owned program.
//!
//! The negative cells are worth as little as their positive twins are worth: a build that
//! prints nothing at all passes every "is quiet" assertion.  So each quiet cell is paired
//! with a loud one over the SAME source, differing only in who is compiling it.
//!
//! Measured before the fix, on `7b7a8774`: `tests/docs/16-parser.loft` printed 12
//! diagnostics, all of them about `lib/parser.loft` and `lib/code.loft` and none about the
//! chapter — so `a_dependencys_lints_do_not_reach_its_consumer` failed there. And
//! `linked-group-apart` fired for a struct in an owned program while staying silent for the
//! same struct in its own package's test run, which is
//! `same_lint_reaches_the_library_author_who_can_fix_it` failing in the other direction.
//! Both are 0 and loud respectively now.

use loft::file_access as fa;
use std::path::{Path, PathBuf};

fn loft_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

/// A package whose `src/` carries one `advice` (`omitted-field-zero`) and one
/// `linked-group-apart`, plus a test that exercises it.
fn write_package(root: &Path) {
    let src = root.join("mylib/src");
    let tests = root.join("mylib/tests");
    fa::create_dir_all(&src).expect("src");
    fa::create_dir_all(&tests).expect("tests");
    fa::write(
        root.join("mylib/loft.toml"),
        "[package]\nname = \"mylib\"\nversion = \"0.1.0\"\ncategories = [\"testing\"]\n",
    )
    .expect("manifest");
    fa::write(
        src.join("mylib.loft"),
        // `Thing { a: 1 }` omits two fields; `World` declares two collections over `E`
        // with an unrelated field between them.
        "pub struct E {\n  id: integer,\n  name: text\n}\n\
         pub struct World {\n  entities: vector<E>,\n  tick: integer,\n  \
         spawn_index: hash<E[id]>\n}\n\
         pub struct Thing {\n  pub a: integer,\n  b: integer,\n  c: integer\n}\n\
         pub fn make() -> Thing {\n  Thing { a: 1 }\n}\n",
    )
    .expect("lib source");
    fa::write(
        tests.join("t.loft"),
        "use mylib;\nfn test_make() {\n  t = mylib::make();\n  assert(t.a == 1, \"a\");\n}\n",
    )
    .expect("lib test");
}

/// Every diagnostic line in a run's combined output, whatever the renderer's casing.
fn diagnostics(out: &std::process::Output) -> Vec<String> {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    text.lines()
        .filter(|l| {
            let t = l.trim_start();
            t.starts_with("advice")
                || t.starts_with("Advice")
                || t.starts_with("warning")
                || t.starts_with("Warning")
        })
        .map(str::to_string)
        .collect()
}

/// A library author running the package's own tests sees the lints in its `src/`.
///
/// This is the cell the entry-file rule fails: the entry here is `tests/t.loft`, and the
/// code both lints point at is `src/mylib.loft`.
#[test]
fn same_lint_reaches_the_library_author_who_can_fix_it() {
    let tmp = tempdir("reach-author");
    write_package(&tmp);
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("test")
        .current_dir(tmp.join("mylib"))
        .output()
        .expect("loft test");
    let got = diagnostics(&out);
    let joined = got.join("\n");
    assert!(
        joined.contains("omitted-field-zero"),
        "the package's own test run must show its own advice, got:\n{joined}"
    );
    assert!(
        joined.contains("linked-group-apart"),
        "the package's own test run must show a lint about its own struct — an entry-file \
         scope silences exactly this, because the entry is tests/ and the struct is src/. \
         Got:\n{joined}"
    );
    fa::remove_dir_all(&tmp).ok();
}

/// A library with a routine over the length bar, under the declared loft `floor`, run through
/// its own tests: the length warnings' answer to "can this author write `#long`?".
fn long_routine_run(tag: &str, floor: &str) -> String {
    let tmp = tempdir(tag);
    let pkg = tmp.join("longlib");
    fa::create_dir_all(pkg.join("src")).expect("src");
    fa::create_dir_all(pkg.join("tests")).expect("tests");
    fa::write(
        pkg.join("loft.toml"),
        format!("[package]\nname = \"longlib\"\nversion = \"0.1.0\"\nloft = \"{floor}\"\n"),
    )
    .expect("manifest");
    let steps: String = (0..99).map(|_| "  n += 1;\n").collect();
    fa::write(
        pkg.join("src/longlib.loft"),
        format!(
            "fn bump(n: integer) -> integer {{ n + 1 }}\n\
             fn spin(n: integer, s: integer) -> integer {{\n  k = 0;\n  while k < n {{ k += s; }}\n  k\n}}\n\
             pub fn total() -> integer {{\n  n = spin(1, 1);\n  bump(n);\n{steps}  n\n}}\n"
        ),
    )
    .expect("lib source");
    fa::write(
        pkg.join("tests/t.loft"),
        "use longlib;\nfn test_total() {\n  assert(longlib::total() == 100, \"total\");\n}\n",
    )
    .expect("lib test");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("test")
        .current_dir(&pkg)
        .output()
        .expect("loft test");
    fa::remove_dir_all(&tmp).ok();
    diagnostics(&out).join("\n")
}

/// `@FR-F-Long`, `@FR-F-Unread` (@C201), `@FR-F-Ends`: a library whose declared floor predates
/// the coding standard cannot write `#long` without breaking every user of that floor, and a
/// new gate does not fail it over code it did not touch, so its own test run is not warned of a
/// long routine, a dropped result or a loop that does not say what ends it; the same source
/// under a floor that states the standard is warned of all three.  The pair keeps "quiet" from passing on a build that prints nothing.
#[test]
fn a_length_warning_reaches_a_library_only_once_its_floor_reads_the_marker() {
    let old = long_routine_run("long-floor-old", ">=2026.10.0");
    assert!(
        !old.contains("long-routine"),
        "a floor before the markers must not be warned, got:\n{old}"
    );
    assert!(
        !old.contains("dropped-result"),
        "a floor before the coding standard must not be warned of a dropped result, got:\n{old}"
    );
    let reads = long_routine_run(
        "long-floor-reads",
        &format!(">={}", loft::cs_census::MARKERS_SINCE),
    );
    assert!(
        reads.contains("long-routine"),
        "a floor that reads `#long` must be warned about a routine over the bar, got:\n{reads}"
    );
    assert!(
        reads.contains("dropped-result"),
        "a floor that states the standard must be warned of a dropped result, got:\n{reads}"
    );
    assert!(
        !old.contains("loop-without-end"),
        "a floor before the coding standard must not be warned of an unmarked loop, got:\n{old}"
    );
    assert!(
        reads.contains("loop-without-end"),
        "a floor that states the standard must be warned of an unmarked loop, got:\n{reads}"
    );
}

/// A consumer of that package sees none of it: they cannot edit `src/mylib.loft`.
///
/// Paired with the cell above over the SAME source, so "quiet" cannot be a build that
/// prints nothing.
#[test]
fn a_dependencys_lints_do_not_reach_its_consumer() {
    let tmp = tempdir("reach-consumer");
    write_package(&tmp);
    let app = tmp.join("app");
    fa::create_dir_all(&app).expect("app dir");
    fa::write(
        app.join("app.loft"),
        "use mylib;\nfn main() {\n  t = mylib::make();\n  println(\"{t.a}\");\n}\n",
    )
    .expect("app source");
    let out = loft::platform::process::harness_command(loft_bin())
        .args([
            "--interpret",
            "app.loft",
            "--lib",
            tmp.join("mylib/src").to_string_lossy().as_ref(),
        ])
        .current_dir(&app)
        .output()
        .expect("loft run");
    let got = diagnostics(&out);
    assert!(
        got.is_empty(),
        "a consumer cannot edit the dependency these point at:\n{}",
        got.join("\n")
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains('1'),
        "the program must still have RUN — a silenced diagnostic is not a silenced program"
    );
    fa::remove_dir_all(&tmp).ok();
}

/// loft#2364 — a path dependency NESTED in its consumer's directory is still a dependency.
///
/// The project scope was "anything under the consumer's root", so a package below it with a
/// `loft.toml` of its own printed its lints into every consumer build (`selfhost/crt` into
/// each `selfhost` build), while the same package placed BESIDE the consumer was silent.
/// Paired over the same layout: the nested package's own test run stays loud.
#[test]
fn a_dependency_nested_below_its_consumer_does_not_reach_it() {
    let tmp = tempdir("reach-nested");
    let app = tmp.join("app");
    write_package(&app);
    fa::write(
        app.join("loft.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
         [dependencies]\nmylib = { path = \"mylib\" }\n",
    )
    .expect("app manifest");
    fa::write(
        app.join("app.loft"),
        "use mylib;\nfn main() {\n  t = mylib::make();\n  println(\"{t.a}\");\n}\n",
    )
    .expect("app source");
    let out = loft::platform::process::harness_command(loft_bin())
        .args(["--interpret", "app.loft"])
        .current_dir(&app)
        .output()
        .expect("loft run");
    let got = diagnostics(&out);
    assert!(
        got.is_empty(),
        "a nested path dependency is not the consumer's code:\n{}",
        got.join("\n")
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains('1'),
        "the program must still have RUN, got:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let own = loft::platform::process::harness_command(loft_bin())
        .arg("test")
        .current_dir(app.join("mylib"))
        .output()
        .expect("loft test");
    let joined = diagnostics(&own).join("\n");
    assert!(
        joined.contains("omitted-field-zero"),
        "the nested package's own test run must still show its advice, got:\n{joined}"
    );
    fa::remove_dir_all(&tmp).ok();
}

/// loft#2364 — a dropped lint takes its fix lines with it.
///
/// `fix_last` attaches to the last entry, and a lint the reach gate dropped left that entry
/// to be the one BEFORE it: the library's `avoidable-copy` fixes ("drop the later use of
/// `s`") were printed under the consumer's own `omitted-field-zero`, naming a variable the
/// consumer's program does not have.
#[test]
fn a_dropped_lint_takes_its_fix_lines_with_it() {
    let tmp = tempdir("reach-fixes");
    let lib = tmp.join("dep/src");
    fa::create_dir_all(&lib).expect("lib dir");
    fa::write(
        tmp.join("dep/loft.toml"),
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\n\n[library]\nentry = \"src/dep.loft\"\n",
    )
    .expect("lib manifest");
    // `s` is read again after the literal moved it: `avoidable-copy`, with two fix lines.
    fa::write(
        lib.join("dep.loft"),
        "pub struct H { v: vector<integer> }\nfn u(h: H) -> integer { len(h.v) }\n\
         pub fn run() -> integer {\n  s = [1, 2, 3];\n  h = H { v: s };\n  n = len(s);\n  u(h) + n\n}\n",
    )
    .expect("lib source");
    let app = tmp.join("app");
    fa::create_dir_all(&app).expect("app dir");
    fa::write(
        app.join("loft.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
    )
    .expect("app manifest");
    fa::write(
        app.join("app.loft"),
        "use dep;\nstruct Own { a: integer, b: integer }\nfn main() {\n  o = Own { a: 1 };\n  \
         println(\"{o.a} {dep::run()}\");\n}\n",
    )
    .expect("app source");
    let explain = |dir: &Path, file: &str| {
        let out = loft::platform::process::harness_command(loft_bin())
            .args(["--interpret", "--explain", file])
            .current_dir(dir)
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("loft run");
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };
    let consumer = explain(&app, "app.loft");
    assert!(
        consumer.contains("omitted-field-zero")
            && consumer.contains("write the field at this literal"),
        "the consumer's own advice and its fix must stand, got:\n{consumer}"
    );
    assert_eq!(
        consumer.matches("  fix  ").count(),
        2,
        "the consumer's advice has two fix lines of its own; the library's dropped \
         `avoidable-copy` must not lend it more, got:\n{consumer}"
    );
    let own = explain(&tmp.join("dep"), "src/dep.loft");
    assert!(
        own.contains("avoidable-copy") && own.contains("  fix  "),
        "the library's own run must show the lint with its fixes, got:\n{own}"
    );
    fa::remove_dir_all(&tmp).ok();
}

/// The consumer's OWN code still lints. The gate is about whose file the caret lands in,
/// not about being a consumer.
#[test]
fn a_consumers_own_code_still_lints() {
    let tmp = tempdir("reach-own");
    write_package(&tmp);
    let app = tmp.join("app");
    fa::create_dir_all(&app).expect("app dir");
    fa::write(
        app.join("app.loft"),
        "struct Own {\n  a: integer,\n  b: integer\n}\n\
         fn main() {\n  o = Own { a: 1 };\n  println(\"{o.a}\");\n}\n",
    )
    .expect("app source");
    let out = loft::platform::process::harness_command(loft_bin())
        .args(["--interpret", "app.loft"])
        .current_dir(&app)
        .output()
        .expect("loft run");
    let joined = diagnostics(&out).join("\n");
    assert!(
        joined.contains("omitted-field-zero"),
        "the author's own partial literal must still be advised, got:\n{joined}"
    );
    fa::remove_dir_all(&tmp).ok();
}

/// A bare multi-file program: the module BESIDE the entry is the author's own.
///
/// The scope for a program with no `loft.toml` is the entry's DIRECTORY, not the entry
/// file. `main.loft` plus the modules next to it is an ordinary shape, and scoping to the
/// one file would drop the lints of every module but that one — the same class of mistake
/// as scoping a package to its entry.
#[test]
fn a_sibling_module_of_a_bare_script_still_lints() {
    let tmp = tempdir("reach-sibling");
    fa::write(
        tmp.join("helper1260.loft"),
        "pub struct Side {\n  a: integer,\n  b: integer\n}\n         pub fn side() -> Side {\n  Side { a: 1 }\n}\n",
    )
    .expect("sibling module");
    fa::write(
        tmp.join("main.loft"),
        "use helper1260;\nfn main() {\n  println(\"{helper1260::side().a}\");\n}\n",
    )
    .expect("entry");
    let out = loft::platform::process::harness_command(loft_bin())
        .args(["--interpret", "main.loft"])
        .current_dir(&tmp)
        .output()
        .expect("loft run");
    let joined = diagnostics(&out).join("\n");
    assert!(
        joined.contains("omitted-field-zero"),
        "a module beside the entry is the author's own; got:\n{joined}"
    );
    fa::remove_dir_all(&tmp).ok();
}

/// An ERROR in a dependency still reaches the consumer: a program that will not run has to
/// say so whoever is reading. Only lints are addressed.
#[test]
fn an_error_is_never_dropped_by_reach() {
    let tmp = tempdir("reach-error");
    write_package(&tmp);
    let app = tmp.join("app");
    fa::create_dir_all(&app).expect("app dir");
    fa::write(
        app.join("app.loft"),
        "use mylib;\nfn main() {\n  println(\"{mylib::make(1, 2, 3).a}\");\n}\n",
    )
    .expect("app source");
    let out = loft::platform::process::harness_command(loft_bin())
        .args([
            "--interpret",
            "app.loft",
            "--lib",
            tmp.join("mylib/src").to_string_lossy().as_ref(),
        ])
        .current_dir(&app)
        .output()
        .expect("loft run");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.to_lowercase().contains("error"),
        "a call the library cannot satisfy must still be refused, got:\n{text}"
    );
    fa::remove_dir_all(&tmp).ok();
}

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "loft-1260-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fa::create_dir_all(&dir).expect("tempdir");
    dir
}
