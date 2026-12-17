// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @PLN249 B10d — the per-file build (`LOFT_PER_FILE=1`): a native program built file by
//! file, each library file in a process of its own, linked from the units each wrote.  The
//! guard edits one program step by step and checks, at each step, the answer against the one
//! the program must give, and what the build ran again: which library front ends, which
//! units it compiled (`LOFT_TRACE_PER_FILE`).

use loft::file_access as fa;
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("loft-per-file-{name}-{}", std::process::id()))
}

/// One build: its answer, the library files whose front end it ran, the units it compiled.
struct Step {
    answer: String,
    fronts: Vec<String>,
    compiled: Vec<String>,
}

fn build(loft: &str, dir: &Path) -> Step {
    let run = loft::platform::process::harness_command(loft)
        .current_dir(dir)
        .env("LOFT_PER_FILE", "1")
        .env("LOFT_TRACE_PER_FILE", "1")
        .env_remove("LOFT_NO_CACHE")
        // The program's own object cache, not the harness's shared one: an object another run
        // compiled is not compiled again.
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .arg("--native")
        .arg("--lib")
        .arg("lib")
        .arg("main.loft")
        .output()
        .expect("run loft --native");
    let err = String::from_utf8_lossy(&run.stderr).to_string();
    assert!(run.status.success(), "the build failed: {err}");
    // The trace names a file by its host path (`\` between parts on Windows): both sides are
    // read with `/` so a name compares as the same text on every host.
    let base = format!(
        "{}/",
        fa::plain_canonical_str(&dir.to_string_lossy()).replace('\\', "/")
    );
    let named = |prefix: &str| -> Vec<String> {
        err.lines()
            .filter_map(|l| l.strip_prefix(prefix))
            .flat_map(|l| {
                l.split(' ')
                    .map(|f| f.replace('\\', "/").replace(&base, ""))
            })
            .collect()
    };
    Step {
        answer: String::from_utf8_lossy(&run.stdout).trim_end().to_string(),
        fronts: named("per-file: front end "),
        compiled: named("per-file: compile "),
    }
}

fn edit(dir: &Path, file: &str, from: &str, to: &str) {
    let path = dir.join(file);
    let text = fa::read_to_string(&path).expect("read a source");
    assert!(text.contains(from), "{file} holds `{from}`");
    // A source edited within the second its header was written in reads as older than it.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fa::write(&path, text.replace(from, to)).expect("write a source");
}

/// The answers are computed by hand: `x` is `ld::mk(3)` with `[7, 8]` added, formatted whole by
/// `ld::show`; `ld::dup` copies it and adds `1`; `ld::weight` doubles `g::sum` of `[1, 2, 3]`
/// (12); `ld::cut("héllo")` takes characters 1 to 3 (`él`).
/// Each step names what it must run again: a library body edit its file's front end and unit,
/// a body edit of the program's file its unit only, an `@api` change the file and its users.
/// The library's unit, once built alone, holds every `pub` function of it: `g::walk` calls
/// through a function value no other file calls through, and `ld::show` and `ld::dup` read
/// `Box`'s row of the type table, which the program's own file never does — both are the link
/// unit's to define.
/// @falsified-at fc261818b8 four ways: no type-table row for a seeded type (the second build
/// answers `{n:0,ks:[1],name:null}` for `ld::dup`'s copy); no dispatcher for a seeded call (the
/// link misses `loft_call_0l_z`); the library process naming files from its own roots (the
/// link misses `n_cut_mbcfc0426`); the library labelled by its root's use-name (a header under
/// that name, and the program's left stale).
#[test]
fn a_per_file_build_runs_again_only_what_an_edit_moved() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("steps");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/g.loft",
            "pub struct Def { pub name: text, pub code: vector<integer> }\n\n\
             pub fn walk(xs: vector<integer>, f: fn(integer)) {\n  for x in xs {\n    f(x);\n  }\n}\n\n\
             pub fn sum(d: Def) -> integer {\n  s = 0;\n  for x in d.code {\n    s += x;\n  }\n  s\n}\n",
        ),
        (
            "lib/ld.loft",
            "use g;\n\n\
             pub struct Box {\n  pub n: integer,\n  pub ks: vector<integer> = [],\n  \
             pub name: text = \"box{$.n}\"\n}\n\n\
             pub fn mk(n: integer) -> Box {\n  Box { n: n }\n}\n\n\
             pub fn dup(b: Box) -> Box {\n  c = b;\n  c.ks += [1];\n  c\n}\n\n\
             pub fn show(b: Box) -> text {\n  \"{b}\"\n}\n\n\
             pub fn weight(d: g::Def) -> integer {\n  g::sum(d) * 2\n}\n\n\
             pub fn cut(t: text) -> text {\n  t.char_slice(1, 3)\n}\n",
        ),
        (
            "main.loft",
            "use g;\nuse ld;\n\n\
             fn main() {\n  x = ld::mk(3);\n  x.ks += [7, 8];\n  z = ld::dup(x);\n  \
             d = g::Def { name: \"d\", code: [1, 2, 3] };\n  \
             println(\"{ld::show(x)} {ld::show(z)} {ld::weight(d)} {ld::cut(\\\"héllo\\\")}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let first = "{n:3,ks:[7,8],name:\"box3\"} {n:3,ks:[7,8,1],name:\"box3\"} 12";
    let fresh = build(loft, &dir);
    assert_eq!(fresh.answer, format!("{first} él"), "the whole build");
    assert!(fresh.fronts.is_empty(), "a fresh state is one whole build");
    let again = build(loft, &dir);
    assert_eq!(again.answer, format!("{first} él"));
    assert!(again.fronts.is_empty(), "nothing moved: {:?}", again.fronts);

    edit(
        &dir,
        "lib/ld.loft",
        "t.char_slice(1, 3)",
        "t.char_slice(1, 4)",
    );
    let body = build(loft, &dir);
    assert_eq!(body.answer, format!("{first} éll"), "a library body edit");
    assert_eq!(body.fronts, ["lib/ld.loft"], "its file's front end alone");
    assert!(
        body.compiled
            .iter()
            .all(|u| u == "lib/ld.loft" || u == "shared"),
        "its unit, and no other file's: {:?}",
        body.compiled
    );

    edit(
        &dir,
        "lib/g.loft",
        "pub fn sum(",
        "pub fn extra() -> integer {\n  5\n}\n\npub fn sum(",
    );
    let api = build(loft, &dir);
    assert_eq!(api.answer, format!("{first} éll"), "an api edit");
    assert_eq!(
        api.fronts,
        ["lib/g.loft", "lib/ld.loft"],
        "the file, then the file that uses it"
    );
    let still = build(loft, &dir);
    assert!(
        still.fronts.is_empty() && still.compiled.is_empty(),
        "the headers it wrote are current: {:?} {:?}",
        still.fronts,
        still.compiled
    );

    edit(&dir, "main.loft", "println(\"{ld", "println(\"={ld");
    let own = build(loft, &dir);
    assert_eq!(
        own.answer,
        format!("={first} éll"),
        "a body edit of the program"
    );
    assert!(
        own.fronts.is_empty(),
        "no library front end: {:?}",
        own.fronts
    );
    assert_eq!(own.compiled, ["main.loft"], "its unit alone");

    edit(
        &dir,
        "lib/ld.loft",
        "t.char_slice(1, 4)",
        "t.char_slice(1, 3)",
    );
    let back = build(loft, &dir);
    assert_eq!(back.answer, format!("={first} él"));
    assert_eq!(back.fronts, ["lib/ld.loft"]);
    assert_eq!(
        back.compiled,
        ["lib/ld.loft"],
        "the link unit kept its text"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A file may call a method another file declares on its type without using that file
/// (`(Disp-Trigger)`): `a` calls `b`'s `bump`.  Built alone, `a` would refuse the call, so its
/// header names `b` as a file its bodies reach (`@reaches`), and the two build as one job.  A
/// program that does not load `b` is refused, on every build: a header the refused build left
/// behind is not placed in the next.  Answers by hand: `3 * 10 + 4 + 1` is 35; the edit makes
/// it `+ 2`, 36.
/// @falsified-at c6a9b3555f two ways: the driver not reading `@reaches` (`a` built alone refuses
/// `S.bump`); a failed build's header kept (the next build asks for `a`'s unit, which no build
/// wrote).
#[test]
fn a_file_built_with_the_files_its_methods_come_from() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("reaches");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "pub struct S { pub n: integer }\n\npub fn run(s: S) -> integer {\n  s.bump(4) + 1\n}\n",
        ),
        (
            "lib/b.loft",
            "use a;\n\npub fn bump(self: a::S, k: integer) -> integer {\n  self.n * 10 + k\n}\n",
        ),
        (
            "main.loft",
            "use a;\n\nfn main() {\n  println(\"{a::run(a::S { n: 3 })}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let refused = |what: &str| {
        let run = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .args(["--native", "--lib", "lib", "main.loft"])
            .output()
            .expect("run loft --native");
        let err = String::from_utf8_lossy(&run.stderr).to_string();
        assert!(
            !run.status.success() && err.contains("Unknown field S.bump"),
            "{what}: the program is refused as the language refuses it: {err}"
        );
    };
    refused("the whole build");
    refused("the next build");
    edit(&dir, "main.loft", "use a;\n", "use a;\nuse b;\n");
    assert_eq!(build(loft, &dir).answer, "35");
    assert_eq!(build(loft, &dir).answer, "35");
    edit(&dir, "lib/a.loft", "+ 1", "+ 2");
    let moved = build(loft, &dir);
    assert_eq!(moved.answer, "36");
    assert_eq!(
        moved.fronts,
        ["lib/a.loft", "lib/b.loft"],
        "one job of both"
    );
    let _ = fa::remove_dir_all(&dir);
}
