// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! loft#3041, `@FR-L-Total` — a type has one layout in a program, and a per-file build's units
//! agree on it.  What lays a type out may be written in any file: a keyed collection or a stored
//! reference over it, and a hook on it.  Each cell adds one such declaration to the program's
//! file after a first build, edits the library file that reads the type, and removes the
//! declaration again: every answer is the hand-computed one, and an edit of the library file
//! runs that file's front end alone.

use loft::file_access as fa;
use std::path::{Path, PathBuf};
use std::process::Output;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fa::remove_dir_all(&self.0);
    }
}

/// `Row` in one library file, its readers in another.  By hand over the rows 7 and 8: `sum`
/// reads them as two digits each, `708`; `opt` reads the default 0 for the absent middle one, `70008`.
fn program(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("loft-layouts-{name}-{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::write(
        dir.join("lib/r.loft"),
        "pub struct Row { pub key: text, pub n: integer }\n",
    )
    .expect("r");
    write_reader(&dir, "0");
    Scratch(dir)
}

fn write_reader(dir: &Path, zero: &str) {
    fa::write(
        dir.join("lib/q.loft"),
        format!(
            "use r;\n\n\
             pub fn sum(v: vector<r::Row>) -> integer {{\n  s = {zero};\n  \
             for e in v {{ s = s * 100 + e.n; }}\n  s\n}}\n\n\
             pub fn opt(v: vector<r::Row?>) -> integer {{\n  s = {zero};\n  \
             for e in v {{ s = s * 100 + e?.n; }}\n  s\n}}\n"
        ),
    )
    .expect("q");
}

fn write_main(dir: &Path, declaration: &str) {
    fa::write(
        dir.join("main.loft"),
        format!(
            "use r;\nuse q;\n\n{declaration}\n\nfn main() {{\n  \
             v = [r::Row {{ key: \"a\", n: 7 }}, r::Row {{ key: \"b\", n: 8 }}];\n  \
             o: vector<r::Row?> = [r::Row {{ key: \"a\", n: 7 }}, null, \
             r::Row {{ key: \"b\", n: 8 }}];\n  \
             println(\"{{q::sum(v)}} {{q::opt(o)}}\");\n}}\n"
        ),
    )
    .expect("main");
}

fn run(loft: &Path, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = loft::platform::process::harness_command(loft);
    // The suite's own switches would decline the finished program's lookup.
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("LOFT_") {
            cmd.env_remove(&k);
        }
    }
    cmd.current_dir(dir)
        .env_remove("LOFT_NO_CACHE")
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .env("LOFT_TIMEOUT", "300")
        .args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().expect("run loft")
}

fn answer(out: &Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

/// A per-file run's answer, and the library files whose front end it ran.
fn build(dir: &Path) -> (String, Vec<String>) {
    build_with(dir, &[])
}

fn build_with(dir: &Path, env: &[(&str, &str)]) -> (String, Vec<String>) {
    let env = [&[("LOFT_TRACE_PER_FILE", "1")], env].concat();
    let out = run(
        Path::new(env!("CARGO_BIN_EXE_loft")),
        dir,
        &["--native", "--lib", "lib", "main.loft"],
        &env,
    );
    let fronts = String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter_map(|l| l.strip_prefix("per-file: front end "))
        .filter_map(|l| fa::file_name(Path::new(l)))
        .collect();
    (answer(&out), fronts)
}

fn added_edited_removed(name: &str, declaration: &str) {
    let dir = program(name);
    let dir = &dir.0;
    let want = "708 70008";
    write_main(dir, "");
    assert_eq!(build(dir).0, want, "{name}: before");
    write_main(dir, declaration);
    assert_eq!(build(dir).0, want, "{name}: added after a first build");
    write_reader(dir, "1 - 1");
    let (said, fronts) = build(dir);
    assert_eq!(said, want, "{name}: the library file edited");
    assert_eq!(fronts, ["q.loft"], "{name}: the edited file alone");
    write_main(dir, "");
    assert_eq!(build(dir).0, want, "{name}: removed again");
}

/// @falsified-at 6d412263e4 — the added step answers `4294967296507 …`, rows read inline from a
/// vector of record ids
#[test]
fn a_keyed_collection_added_over_a_librarys_type_moves_its_units() {
    added_edited_removed("keyed", "struct Bag { rows: hash<r::Row[key]> }");
}

/// Every process parses the standard library itself, none loads the cached image of it.
/// @falsified-at 6d412263e4 — the added step answers `4294967296507 …`
#[test]
fn a_keyed_collection_added_without_a_cached_library_moves_its_units() {
    let dir = program("cold");
    let dir = &dir.0;
    let cold = [("LOFT_NO_CACHE", "1")];
    write_main(dir, "");
    assert_eq!(build_with(dir, &cold).0, "708 70008", "before");
    write_main(dir, "struct Bag { rows: hash<r::Row[key]> }");
    assert_eq!(build_with(dir, &cold).0, "708 70008", "added");
}

/// A stored reference also puts the payload of a `Row?` in a record of its own.
/// @falsified-at 6d412263e4 — as the keyed collection's
#[test]
fn a_stored_reference_added_over_a_librarys_type_moves_its_units() {
    added_edited_removed("reference", "struct Bag { at: reference<r::Row> }");
}

/// `@FR-Op-Hook` — the program's own file may hook a library's type.  Each of the two copies
/// `twice` makes says so.
/// @falsified-at 6d412263e4 — with the hook added it still answers `14` alone
#[test]
fn a_copy_hook_added_to_a_librarys_type_moves_its_units() {
    let dir = program("hook");
    let dir = &dir.0;
    let write = |hook: &str| {
        fa::write(
            dir.join("lib/q.loft"),
            "use r;\n\npub struct Pair { pub a: r::Row, pub b: r::Row }\n\n\
             pub fn twice(e: r::Row) -> Pair {\n  Pair { a: e, b: e }\n}\n",
        )
        .expect("q");
        fa::write(
            dir.join("main.loft"),
            format!(
                "use r;\nuse q;\n\n{hook}\n\nfn main() {{\n  e = r::Row {{ key: \"a\", n: 7 }};\n  \
                 p = q::twice(e);\n  println(\"{{p.a.n + p.b.n}}\");\n}}\n"
            ),
        )
        .expect("main");
    };
    write("");
    assert_eq!(build(dir).0, "14", "without the hook");
    write("operator copy(self: r::Row) { println(\"copied {self.n}\"); }");
    assert_eq!(build(dir).0, "copied 7\ncopied 7\n14", "with it");
    write("");
    assert_eq!(build(dir).0, "14", "and without it again");
}

/// `loft test` drives the per-file build itself: the same edit, in a test file.
/// @falsified-at 6d412263e4 — the second run fails its assertion
#[test]
fn a_test_file_that_adds_a_keyed_collection_still_passes() {
    let dir = program("runner");
    let dir = &dir.0;
    fa::create_dir_all(dir.join("tests")).expect("tests dir");
    let loft = Path::new(env!("CARGO_BIN_EXE_loft"));
    for declaration in ["", "struct Bag { rows: hash<r::Row[key]> }"] {
        fa::write(
            dir.join("tests/t.loft"),
            format!(
                "use r;\nuse q;\n\n{declaration}\n\nfn test_sum() {{\n  \
                 assert(q::sum([r::Row {{ key: \"a\", n: 7 }}, r::Row {{ key: \"b\", n: 8 }}]) \
                 == 708, \"sum\");\n}}\n"
            ),
        )
        .expect("t");
        let out = run(
            loft,
            dir,
            &["test", "--native", "--lib", "lib", "tests/t.loft"],
            &[],
        );
        let said = answer(&out);
        assert!(said.contains("1 passed"), "`{declaration}`: {said}");
    }
}

/// `@FR-Art-Key` — a finished program is served to the loft and the kind of build that made it:
/// not to `LOFT_PER_FILE=0`, and not to another loft, whose own defects it may hold.
/// @falsified-at 6d412263e4 — `LOFT_PER_FILE=0` reads `hit`
#[test]
fn a_finished_program_is_not_served_to_another_loft_or_kind_of_build() {
    let dir = program("cache");
    let dir = &dir.0;
    write_main(dir, "struct Bag { rows: hash<r::Row[key]> }");
    let loft = Path::new(env!("CARGO_BIN_EXE_loft"));
    // Beside the binary under test, where it finds the same standard library.
    let other = fa::parent(loft).expect("a directory").join(format!(
        "loft-other-{}{}",
        std::process::id(),
        std::env::consts::EXE_SUFFIX
    ));
    fa::copy(loft, &other).expect("another loft");
    // A loft is told from another by its file's time, which a copy keeps on macOS.
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    fa::set_modified(&other, old).expect("a time of its own");
    let served = |loft: &Path, env: &[(&str, &str)]| {
        let mut env = env.to_vec();
        env.push(("LOFT_TIMING", "1"));
        let out = run(loft, dir, &["--native", "--lib", "lib", "main.loft"], &env);
        assert_eq!(answer(&out), "708 70008");
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(err.contains("native_source_key="), "{err}");
        err.contains("native_source_key=hit")
    };
    let read = [
        served(&other, &[]),
        served(&other, &[]),
        served(loft, &[]),
        served(loft, &[]),
        served(loft, &[("LOFT_PER_FILE", "0")]),
        served(loft, &[]),
    ];
    let _ = fa::remove_file(&other);
    // Where the libraries a program loads are staged beside it, every run stages them, so no
    // finished program is served at all.
    let again = !loft::platform::stages_dlls_beside_binary();
    assert_eq!(read, [false, again, false, again, false, false]);
}
