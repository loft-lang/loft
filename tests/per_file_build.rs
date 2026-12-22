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

/// One build: its answer, the library files whose front end it ran, the units it compiled, and
/// each file a job or the link step parsed though its header was there to place
/// (`LOFT_TRACE_HEADERS`: the file and why its header was not placed).
struct Step {
    answer: String,
    fronts: Vec<String>,
    /// The members a job built alone, its cycle's other files placed (@PLN249 B18).
    alone: Vec<String>,
    compiled: Vec<String>,
    parsed: Vec<String>,
    /// What the library jobs parsed besides their members (`job: [headers] <id> parsed:`).
    job_parsed: Vec<String>,
}

fn build(loft: &str, dir: &Path) -> Step {
    build_from(loft, dir, "lib")
}

/// [`build`] with the library directory `lib`.
fn build_from(loft: &str, dir: &Path, lib: &str) -> Step {
    build_with(loft, dir, lib, &[])
}

/// [`build_from`] with the switches `env` set.
fn build_with(loft: &str, dir: &Path, lib: &str, env: &[(&str, &str)]) -> Step {
    let mut cmd = loft::platform::process::harness_command(loft);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let run = cmd
        .current_dir(dir)
        .env("LOFT_PER_FILE", "1")
        .env("LOFT_TRACE_PER_FILE", "1")
        .env("LOFT_TRACE_HEADERS", "1")
        .env_remove("LOFT_NO_CACHE")
        // The program's own object cache, not the harness's shared one: an object another run
        // compiled is not compiled again.
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .arg("--native")
        .arg("--lib")
        .arg(lib)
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
        alone: named("per-file: built alone "),
        compiled: named("per-file: compile "),
        // A job's own file is its root's `per_file_unit_<n>`, parsed on purpose.
        parsed: err
            .lines()
            .filter_map(|l| l.strip_prefix("[headers] "))
            .filter(|l| l.contains(" parsed: ") && !l.starts_with("per_file_unit_"))
            .map(|l| l.replace('\\', "/").replace(&base, ""))
            .collect(),
        job_parsed: err
            .lines()
            .filter_map(|l| l.strip_prefix("job: [headers] "))
            .filter(|l| l.contains(" parsed: ") && !l.starts_with("per_file_unit_"))
            .map(|l| l.replace('\\', "/").replace(&base, ""))
            .collect(),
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
    // A job names its files as the whole build does: the unit is the first build's text
    // again, whose object is reused, and the link unit kept its text.
    assert!(
        back.compiled.is_empty(),
        "the first build's unit again: {:?}",
        back.compiled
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
    // `a` reaches `b` by no `use`: built alone it cannot see `bump`, and the two build as
    // one job.
    assert_eq!(moved.alone, ["lib/a.loft"]);
    assert_eq!(
        moved.fronts,
        ["lib/a.loft", "lib/a.loft", "lib/b.loft"],
        "alone, then one job of both"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// The C unit of each file of `out`, by the file's name without its directory: a file reached
/// through another `use` is named by its path as that `use` found it.
fn file_units(out: &Path) -> std::collections::BTreeMap<String, String> {
    let text = fa::read_to_string(out).expect("read the emitted C");
    text.split("/*@LOFT_UNIT ")
        .filter_map(|part| {
            let (head, body) = part.split_once("*/\n")?;
            let file = head.strip_prefix("file ")?.replace('\\', "/");
            let name = file
                .rsplit('/')
                .next()?
                .trim_end_matches(".loft")
                .to_string();
            Some((name, body.to_string()))
        })
        .collect()
}

/// `@FR-F-Order` (@PLN251 rows, @PLN249's gate) — every body is walked after the bodies it
/// calls, in whatever file of a `use` cycle they are, so each file's unit is the same whichever
/// file of the cycle the program reached first.  Here `opx` returns what `basex::ex` returns,
/// which `op` lowers into `ex`'s buffer once `ex` was walked: the walk reads `ex` in `basex`
/// first even while `basex` is stopped at its `use opx`.  Every type of the cycle is declared in
/// `basex`, which the other two reach while it is still being read.  Under the mention walk
/// (`LOFT_WALK_ORDER=mention`) until it is the default.
#[test]
fn the_files_of_a_use_cycle_lower_alike_from_either_entry() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("cycle");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let body = "fn main() {\n  e = basex::ex(5, 6);\n  \
                println(\"s|{cmpx::elem(3)}|{basex::twice(4)}|{cmpx::peek(e)}|\
                {cmpx::keep(e, 1).code}|{cmpx::keep(e, 0).code}\");\n}\n";
    let files = [
        (
            "lib/basex.loft",
            "use opx;\nuse cmpx;\n\npub struct Ex { pub code: integer, pub tp: integer }\n\n\
             pub fn ex(code: integer, tp: integer) -> Ex {\n  Ex { code: code, tp: tp }\n}\n\n\
             pub fn twice(i: integer) -> integer {\n  \
             cmpx::elem(i) * 2 + opx::op(ex(1, 0), ex(0, 0)).code\n}\n"
                .to_string(),
        ),
        (
            "lib/opx.loft",
            "use basex::*;\nuse cmpx;\n\n\
             pub fn op(a: Ex, b: Ex, spelled: text = \"\") -> Ex {\n  \
             ex(a.code * 10 + b.code, len(spelled))\n}\n"
                .to_string(),
        ),
        (
            "lib/cmpx.loft",
            "use basex::*;\nuse opx;\n\n\
             pub fn elem(i: integer) -> integer {\n  opx::op(ex(i, 1), ex(2, 1)).code\n}\n\n\
             pub fn peek(x: Ex) -> integer {\n  x.code + x.tp\n}\n\n\
             pub fn keep(x: Ex, k: integer) -> Ex {\n  if k > 0 { x } else { ex(k, k) }\n}\n"
                .to_string(),
        ),
        ("by_cmpx.loft", format!("use cmpx;\nuse basex;\n\n{body}")),
        (
            "by_opx.loft",
            format!("use opx;\nuse cmpx;\nuse basex;\n\n{body}"),
        ),
    ];
    for (name, text) in &files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let mut emitted = Vec::new();
    for entry in ["by_cmpx", "by_opx"] {
        let run = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_WALK_ORDER", "mention")
            .args(["--lib", "lib", &format!("{entry}.loft")])
            .output()
            .expect("run loft");
        assert_eq!(
            String::from_utf8_lossy(&run.stdout).trim_end(),
            "s|32|94|11|5|0",
            "{entry}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let out = dir.join(format!("{entry}.c"));
        let run = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_WALK_ORDER", "mention")
            .env("LOFT_C_UNITS", "1")
            .env("LOFT_WRITE_HEADERS", dir.join(format!("hdr_{entry}")))
            .args(["--lib", "lib", "--native-emit"])
            .arg(&out)
            .arg(format!("{entry}.loft"))
            .output()
            .expect("run loft --native-emit");
        assert!(
            run.status.success(),
            "{entry}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        emitted.push(file_units(&out));
    }
    for file in ["basex", "opx", "cmpx"] {
        let (a, b) = (&emitted[0][file], &emitted[1][file]);
        let first = a.lines().zip(b.lines()).find(|(x, y)| x != y);
        assert!(
            a == b,
            "{file}'s unit differs between the two entries, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order`, `@FR-F-Reach` — the walk reads `mk` in `a` before `wrap` in `b`, its caller,
/// while `a` is stopped at its `use b`: above its `use c`.  The body is read with `a`'s own
/// qualifiers, which this pass has not bound yet (`c::`), and `b`'s unit is the one the program
/// without the cycle gives (`a` does not `use b` there), from either entry.  Under the mention
/// walk (`LOFT_WALK_ORDER=mention`) until it is the default.
#[test]
fn a_body_read_ahead_in_another_file_reads_with_that_files_uses() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let main = "fn main() { println(\"{b::wrap(3).v}\"); }\n";
    let mk = "pub struct P { pub v: integer }\n\
              pub fn mk(v: integer) -> P { P { v: v * c::SCALE } }\n";
    let mut b_units = Vec::new();
    for (variant, a) in [
        (
            "cycle",
            format!("use b;\nuse c;\n{mk}pub fn back() -> integer {{ b::wrap(1).v }}\n"),
        ),
        ("flat", format!("use c;\n{mk}")),
    ] {
        let dir = scratch(&format!("ahead_uses_{variant}"));
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(dir.join("lib")).expect("lib dir");
        let files = [
            ("lib/a.loft", a.clone()),
            (
                "lib/b.loft",
                "use a::*;\npub fn wrap(v: integer) -> P { mk(v + 1) }\n".to_string(),
            ),
            ("lib/c.loft", "pub const SCALE = 10;\n".to_string()),
            ("via_a.loft", format!("use a;\nuse b;\n{main}")),
            ("via_b.loft", format!("use b;\nuse a;\n{main}")),
        ];
        for (name, text) in &files {
            fa::write(dir.join(name), text).expect("write a source");
        }
        for entry in ["via_a", "via_b"] {
            let run = loft::platform::process::harness_command(loft)
                .current_dir(&dir)
                .env("LOFT_NO_CACHE", "1")
                .env("LOFT_WALK_ORDER", "mention")
                .args(["--lib", "lib", &format!("{entry}.loft")])
                .output()
                .expect("run loft");
            assert_eq!(
                String::from_utf8_lossy(&run.stdout).trim_end(),
                "40",
                "{variant} {entry}: {}",
                String::from_utf8_lossy(&run.stderr)
            );
            let out = dir.join(format!("{entry}.c"));
            let run = loft::platform::process::harness_command(loft)
                .current_dir(&dir)
                .env("LOFT_NO_CACHE", "1")
                .env("LOFT_WALK_ORDER", "mention")
                .env("LOFT_C_UNITS", "1")
                .args(["--lib", "lib", "--native-emit"])
                .arg(&out)
                .arg(format!("{entry}.loft"))
                .output()
                .expect("run loft --native-emit");
            assert!(
                run.status.success(),
                "{variant} {entry}: {}",
                String::from_utf8_lossy(&run.stderr)
            );
            b_units.push((format!("{variant} {entry}"), file_units(&out)["b"].clone()));
        }
        let _ = fa::remove_dir_all(&dir);
    }
    let (flat, want) = &b_units[b_units.len() - 1];
    for (build, got) in &b_units {
        let first = got.lines().zip(want.lines()).find(|(x, y)| x != y);
        assert!(
            got == want,
            "`b`'s unit of {build} differs from {flat}'s, first at {first:?}"
        );
    }
}

/// The unit of library `file` (a name in `lib/`) built alone — every other file placed from the
/// header the whole build of `program` wrote, as @PLN249's gate builds it — and its cut of the
/// whole build: `(cut, alone)`.
fn unit_alone(
    loft: &str,
    dir: &Path,
    program: &str,
    file: &str,
    env: &[(&str, &str)],
) -> (String, String) {
    unit_built_with(loft, dir, program, "lib", &[(file, file)], file, env)
}

/// The unit of `unit` when the files `members` — each its `use` name and its header's name
/// without `.hdr` — are built together from a root that uses them all, every other file placed
/// from the header the whole build of `program` wrote (the driver's job for files that use each
/// other), and its cut of the whole build: `(cut, alone)`.
fn unit_built_with(
    loft: &str,
    dir: &Path,
    program: &str,
    lib: &str,
    members: &[(&str, &str)],
    unit: &str,
    env: &[(&str, &str)],
) -> (String, String) {
    let emit = |root: &str, out: &str, headers: (&str, &Path)| {
        let c = dir.join(out);
        let run = loft::platform::process::harness_command(loft)
            .current_dir(dir)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_C_UNITS", "1")
            .env(headers.0, headers.1)
            .envs(env.iter().copied())
            .args(["--lib", lib, "--native-emit"])
            .arg(&c)
            .arg(root)
            .output()
            .expect("run loft --native-emit");
        assert!(
            run.status.success(),
            "{out}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        file_units(&c).get(unit).cloned().unwrap_or_default()
    };
    let hdr = dir.join("hdr");
    let held = dir.join(format!("held_{unit}"));
    let _ = fa::remove_dir_all(&hdr);
    let _ = fa::remove_dir_all(&held);
    fa::create_dir_all(&hdr).expect("header dir");
    fa::create_dir_all(&held).expect("held header dir");
    let cut = emit(program, "whole.c", ("LOFT_WRITE_HEADERS", &hdr));
    for entry in fa::read_dir(&hdr).expect("read the headers") {
        let name = entry.file_name().unwrap_or_default().to_string();
        if !members
            .iter()
            .any(|(_, header)| name.starts_with(&format!("{header}.hdr")))
        {
            fa::copy(hdr.join(&name), held.join(&name)).expect("copy a header");
        }
    }
    let root = format!("alone_{unit}.loft");
    let uses: String = members.iter().map(|(u, _)| format!("use {u};\n")).collect();
    fa::write(dir.join(&root), format!("{uses}\nfn main() {{\n}}\n")).expect("write the root");
    let alone = emit(&root, "alone.c", ("LOFT_HEADERS", &held));
    (cut, alone)
}

/// `@FR-F-Order`, `@FR-F-Reach` (@PLN249's gate) — a body's mention of a name reaches the
/// functions of its own file and of the files it reaches, never one of a file that only uses
/// it: `kv` mentions `tp`, and `y`, which uses `x`, declares a `tp` of its own that calls
/// `x::sig`.  Reached, that `tp` made `sig` and `kv` one group, walked in source order — `sig`,
/// the caller, first — in the whole program, while `x` built alone walks `kv` first: `x`'s
/// unit built alone differed from its cut.  Under the mention walk (`LOFT_WALK_ORDER=mention`)
/// until it is the default.
#[test]
fn a_name_reaches_no_function_of_a_file_that_only_uses_this_one() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("name_reach");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/x.loft",
            "pub struct P { pub v: integer }\n\
             pub fn sig(v: integer) -> P { kv(v) }\n\
             pub fn kv(v: integer) -> P { P { v: tp(v) } }\n\
             fn tp(v: integer) -> integer { v * 10 }\n",
        ),
        (
            "lib/y.loft",
            "use x;\npub fn tp(v: integer) -> integer { x::sig(v).v + 1 }\n",
        ),
        (
            "whole.loft",
            "use y;\nuse x;\nfn main() { println(\"{y::tp(4)} {x::sig(2).v}\"); }\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let (cut, alone) = unit_alone(
        loft,
        &dir,
        "whole.loft",
        "x",
        &[("LOFT_WALK_ORDER", "mention")],
    );
    assert!(cut.contains("n_sig"), "the whole build has `x`'s unit");
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`x`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (@PLN249's gate) — what the walk reads before a body follows from that body's
/// own file and the files it reaches, never from another file of the program: here nothing in
/// `x` needs a body read ahead, so `x` is read top down in every build.  A walk order over the
/// whole program put `second` before `first` once `y`, which only uses `x`, reached `second`
/// first; the lambdas are made in the order their bodies are read, so `x`'s unit built alone
/// differed from its cut.  Under the mention walk (`LOFT_WALK_ORDER=mention`) until it is the
/// default.
#[test]
fn a_file_that_uses_this_one_does_not_order_its_bodies() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("use_order");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/x.loft",
            "fn each(v: vector<integer>, f: fn(integer)) {\n  for e in v { f(e); }\n}\n\
             pub fn first(v: vector<integer>) -> integer {\n  hit = [0];\n  \
             each(v, fn(e: integer) { hit[0] += e; });\n  hit[0]!\n}\n\
             pub fn second(v: vector<integer>) -> integer {\n  hit = [1];\n  \
             each(v, fn(e: integer) { hit[0] *= e; });\n  hit[0]!\n}\n",
        ),
        (
            "lib/y.loft",
            "use x;\npub fn top() -> integer { x::second([2, 3]) }\n",
        ),
        (
            "whole.loft",
            "use y;\nuse x;\nfn main() { println(\"{y::top()} {x::first([4, 5])}\"); }\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let (cut, alone) = unit_alone(
        loft,
        &dir,
        "whole.loft",
        "x",
        &[("LOFT_WALK_ORDER", "mention")],
    );
    assert!(
        cut.contains("lambda_first"),
        "the whole build has `x`'s unit"
    );
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`x`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (@PLN249's gate) — a unit writes its functions by where each stands in its
/// file, not by their number: a lambda is numbered when its body is read, and a body read ahead
/// from a file walked earlier (`x` and `y` use each other) changes that order between the whole
/// program and `x` built alone.  Under the mention walk (`LOFT_WALK_ORDER=mention`) until it is
/// the default.
#[test]
fn a_unit_writes_its_functions_in_source_order() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("made_order");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/x.loft",
            "use y;\nfn each(v: vector<integer>, f: fn(integer)) {\n  for e in v { f(e); }\n}\n\
             pub fn sum(v: vector<integer>) -> integer {\n  hit = [0];\n  \
             each(v, fn(e: integer) { hit[0] += e; });\n  hit[0]!\n}\n\
             fn product(v: vector<integer>) -> integer {\n  hit = [1];\n  \
             each(v, fn(e: integer) { hit[0] *= e; });\n  hit[0]!\n}\n\
             pub fn after(v: vector<integer>) -> integer { product(v) + y::one() }\n",
        ),
        (
            "lib/y.loft",
            "use x;\npub fn top() -> integer { x::after([2, 3]) }\n\
             pub fn one() -> integer { 1 }\n",
        ),
        (
            "whole.loft",
            "use y;\nuse x;\nfn main() { println(\"{y::top()} {x::sum([4, 5])}\"); }\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let (cut, alone) = unit_alone(
        loft,
        &dir,
        "whole.loft",
        "x",
        &[("LOFT_WALK_ORDER", "mention")],
    );
    assert!(cut.contains("lambda_sum"), "the whole build has `x`'s unit");
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`x`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249 B10b (the gate) — a library file in a package is labelled by its file key, whichever
/// way the program reached it first: the program reaches `b` through a `--lib` directory as `b`,
/// while built with `a`, which uses each other with it, `b` is reached from inside the package
/// as `pk::b`.  The label spells the key of the `sort_by` instance over `b`'s own struct, so
/// `b`'s unit named it apart in the two builds.  Under the mention walk until it is the
/// default.
#[test]
fn a_file_in_a_package_has_one_label_however_it_is_reached() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("package_label");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib/pk/src")).expect("lib dir");
    let files = [
        (
            "lib/pk/loft.toml",
            "[package]\nname = \"pk\"\nversion = \"0.1.0\"\n",
        ),
        ("lib/pk/src/pk.loft", "pub fn hello() -> integer { 1 }\n"),
        (
            "lib/pk/src/a.loft",
            "use b;\npub fn total(v: vector<integer>) -> integer { b::order(v) + 1 }\n\
             pub fn tick() -> integer { 2 }\n",
        ),
        (
            "lib/pk/src/b.loft",
            "use a;\nstruct Placed { key: text, def: integer }\n\
             pub fn order(v: vector<integer>) -> integer {\n  rest: vector<Placed> = [];\n  \
             for x in v { rest += [Placed { key: \"{x:04}\", def: x }]; }\n  \
             rest.sort_by(fn(k: Placed) -> text { k.key });\n  rest[0]!.def + a::tick()\n}\n",
        ),
        (
            "whole.loft",
            "use b;\nuse a;\nfn main() { println(\"{a::total([30, 4, 12])}\"); }\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let (cut, alone) = unit_built_with(
        loft,
        &dir,
        "whole.loft",
        "lib/pk/src",
        &[("a", "pk.a"), ("b", "pk.b")],
        "b",
        &[("LOFT_WALK_ORDER", "mention")],
    );
    assert!(cut.contains("sort_by"), "the whole build has `b`'s unit");
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`b`'s unit built with `a` differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-H-TextReplace` (@PLN249's gate) — in a per-file build a text field assigned through a
/// parameter of a function another file can call releases nothing it replaces, in every build:
/// whether the old text is still borrowed is a fact of the callers, and those are compiled
/// apart from it.  The whole program saw `main`'s call, released, and wrote another unit for `x`
/// than `x` built alone.
#[test]
fn a_function_another_file_calls_decides_a_text_release_alone() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("text_release");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/x.loft",
            "pub struct R { pub a: text, pub n: integer }\n\
             pub fn put(r: R, s: text) {\n  r.a = s;\n  r.n += 1;\n}\n",
        ),
        (
            "whole.loft",
            "use x;\nfn main() {\n  r = x::R { a: \"one\", n: 0 };\n  x::put(r, \"two\");\n  \
             x::put(r, \"three\");\n  println(\"{r.a} {r.n}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "x", &[]);
    assert!(cut.contains("n_put"), "the whole build has `x`'s unit");
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`x`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN251 (`@FR-F-Order`) — a function whose signature the header sweep read before the type it
/// returns was declared takes the hidden return buffer all the same, so a call to it lowers
/// alike whichever file of the cycle was read first.  `g` returns `x::P` and `y` is read inside
/// `x`'s `use y;`, before `P` is declared; the stub's own resolution rewrote the return before
/// the sweep settled it, and `g` kept no buffer — but only where the program entered through
/// `x`.  `f`'s call to `g` then lowered without one in the build of the cycle alone, with one in
/// the program that reached `y` first.  Under the mention walk until it is the default.
#[test]
fn a_return_read_before_its_type_takes_the_buffer_however_the_cycle_is_entered() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("stub_return");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/x.loft",
            "use y;\npub struct P { pub v: integer }\n\
             pub fn h(n: integer) -> integer { f(n).v }\n\
             pub fn f(n: integer) -> P {\n  if n > 0 { y::g(n - 1) } else { P { v: 7 } }\n}\n",
        ),
        (
            "lib/y.loft",
            "use x;\npub fn g(n: integer) -> x::P { x::f(n) }\n",
        ),
        (
            "whole.loft",
            "use y;\nuse x;\nfn main() { println(\"{x::h(3)} {y::g(2).v}\"); }\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    for unit in ["x", "y"] {
        let (cut, alone) = unit_built_with(
            loft,
            &dir,
            "whole.loft",
            "lib",
            &[("x", "x"), ("y", "y")],
            unit,
            &[("LOFT_WALK_ORDER", "mention")],
        );
        assert!(
            cut.contains("n_f_") || cut.contains("n_g_"),
            "the whole build has `{unit}`'s unit"
        );
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{unit}`'s unit built with the cycle differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN251 (`@FR-F-Default`, `@FR-F-Order`) — a parameter default is lowered into a function
/// taking the earlier parameters it names, whichever file of a `use` cycle declared their types
/// first.  `t: b::U` is read inside `b`'s `use a;` before `U` is declared: its slot was left
/// free, so `= []`'s temporary took it and read as `t` (the function took `t` in one build and
/// nothing in the other), and `= t.k * 100` — an operator over a type not declared yet — took
/// every earlier parameter where the other build took `t` alone.
#[test]
fn a_default_takes_the_parameters_it_names_however_the_cycle_is_entered() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("default_params");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "use b;\npub struct T { pub n: integer }\n\
             pub fn lit(t: b::U, borrows: vector<integer> = [], e: vector<integer> = [t.k, 10], \
             m: integer = t.k * 100) -> integer {\n  len(borrows) + e[0]! + m\n}\n",
        ),
        (
            "lib/b.loft",
            "use a;\npub struct U { pub k: integer }\n\
             pub fn go() -> integer { a::lit(U { k: 4 }) + a::lit(U { k: 1 }, [1, 2], [5], 1000) }\n",
        ),
        (
            "whole.loft",
            "use b;\nuse a;\nfn main() { println(\"{b::go()}\"); }\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    for unit in ["a", "b"] {
        let (cut, alone) = unit_built_with(
            loft,
            &dir,
            "whole.loft",
            "lib",
            &[("a", "a"), ("b", "b")],
            unit,
            &[("LOFT_WALK_ORDER", "mention")],
        );
        assert!(
            cut.contains("n_go_") || cut.contains("n_lit_"),
            "the whole build has `{unit}`'s unit"
        );
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{unit}`'s unit built with the cycle differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN251 (`@FR-F-Surface`) — a `pub` function read ahead by the walk is read as `pub`, so the
/// definitions its body makes are published alike however the walk reached it.  `order` is
/// `b`'s first definition: `b`'s `use` region took its `pub`, and a walk resuming at it went past
/// the keyword, so its lambda was private when the program reached `b` through `c` and public in
/// the cycle built alone — and the C writer gave the lambda's frame another storage class.
#[test]
fn a_pub_function_read_ahead_publishes_what_its_body_makes() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("pub_read_ahead");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "use c;\npub fn first(v: vector<integer>) -> integer { c::top(v) + 1 }\n",
        ),
        (
            "lib/b.loft",
            "use a;\npub fn order(v: vector<integer>) -> integer {\n  rest: vector<Placed> = [];\n  \
             for x in v { rest += [Placed { key: \"{x:04}\", def: x }]; }\n  \
             rest.sort_by(fn(k: Placed) -> text { k.key });\n  rest[0]!.def\n}\n\n\
             struct Placed {\n  key: text,\n  def: integer\n}\n",
        ),
        (
            "lib/c.loft",
            "use b;\npub fn top(v: vector<integer>) -> integer { b::order(v) * 10 }\n",
        ),
        (
            "whole.loft",
            "use c;\nuse a;\nfn main() { println(\"{a::first([30, 4, 12])}\"); }\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let (cut, alone) = unit_built_with(
        loft,
        &dir,
        "whole.loft",
        "lib",
        &[("a", "a"), ("b", "b"), ("c", "c")],
        "b",
        &[("LOFT_WALK_ORDER", "mention")],
    );
    assert!(
        cut.contains("lambda_order"),
        "the whole build has `b`'s unit"
    );
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`b`'s unit built with the cycle differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A store's upgrade drain and the sidecar of each type a file loads are facts of the whole
/// program: the link unit defines them (@PLN249 B9).  `l` loads an image of `s::Rec` written
/// before `Rec` had `b`; the load converts it, the drain calling `b`'s fill (`twice(4)`, 8).
/// Once `l` is placed from its header, nothing the link build reads calls the drain or names
/// the sidecar: the build that links it must still define both.  An edit to `t`, a file `l`
/// does not use, places `l` and every other library.
/// Answers by hand: `a` is 3 from the image, `b` is `twice(4)` = 8, `o.y` is `mul(5)` = 15.
/// @falsified-at 29983677d0 (and main 4f8ea80fb8): the converting load's build fails to link,
/// `loft_sidecar__s_3a_3aRec` undefined; with the drain in the link unit but not rooted there,
/// `n___upgrade_drain` is undefined as well.
#[test]
fn a_placed_file_that_loads_a_store_links_its_drain_and_sidecar() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("drain");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/s.loft",
            "pub struct Rec { pub a: integer }\npub fn twice(x: integer) -> integer { x * 2 }\n",
        ),
        (
            "lib/l.loft",
            "use s;\n\npub fn fetch(r: s::Rec, path: text) -> boolean {\n  store_load(r, path)\n}\n",
        ),
        (
            "lib/t.loft",
            "pub struct Other { pub x: integer, pub y: integer = mul(5) }\n\
             pub fn mul(v: integer) -> integer { v * 3 }\n",
        ),
        (
            "main.loft",
            "use s;\nuse l;\nuse t;\n\nfn main() {\n  r = s::Rec { a: 3 };\n  \
             println(\"{store_persist_copy(r, \\\"rec.store\\\")}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "true", "the image is written");
    edit(
        &dir,
        "lib/s.loft",
        "pub struct Rec { pub a: integer }",
        "pub struct Rec { pub a: integer, pub b: integer = twice(4) }",
    );
    edit(
        &dir,
        "main.loft",
        "  r = s::Rec { a: 3 };\n  println(\"{store_persist_copy(r, \\\"rec.store\\\")}\");",
        "  r = s::Rec { a: 0 };\n  o = t::Other { x: 1 };\n  ok = l::fetch(r, \"rec.store\");\n  \
         println(\"{ok} {r.a} {r.b} {o.y}\");",
    );
    assert_eq!(
        build(loft, &dir).answer,
        "true 3 8 15",
        "the converting load"
    );
    edit(&dir, "lib/t.loft", "v * 3", "v * 3 + 0");
    assert_eq!(
        build(loft, &dir).answer,
        "true 3 8 15",
        "every library placed"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (@PLN249's gate) — a function placed from its header is final for every walk:
/// its unit was read in the build that wrote the header.  `w::author_spelling` answers
/// `v::author_spelling`'s text, which the callee builds in buffers of its own; the parse
/// promotes such a return to a caller buffer only where the callee's row is final.  In the
/// whole program `v`'s walk has ended before `w`'s; built alone, `v` was placed, its row read
/// as late, and `w`'s function lost its buffer: `w`'s unit differed from its cut.
/// @falsified-at ee9805fff9: `w`'s unit differs by 39 lines, the first
/// `loft_text n_author_spelling_md443e26f(loft_cx *cx, loft_str a1, loft_text *a2);`.
#[test]
fn a_text_answered_from_a_placed_function_takes_the_callers_buffer_alone() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed_row");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/v.loft",
            "pub fn author_spelling(name: text) -> text {\n  nm = without_binding_number(name);\n  \
             if !nm.starts_with(\"_mv_\") {\n    return nm;\n  }\n  rest = nm[4..];\n  \
             cut = rest.rfind(\"_\");\n  if cut == null { rest } else { rest[0..cut!] }\n}\n\n\
             fn without_binding_number(name: text) -> text {\n  h = name.rfind(\"#\");\n  \
             if h == null || h! == 0 || h! + 1 >= len(name) {\n    return name;\n  }\n  \
             name[0..h!]\n}\n",
        ),
        (
            "lib/w.loft",
            "use v;\n\npub fn author_spelling(name: text) -> text {\n  v::author_spelling(name)\n}\n\n\
             pub fn shown(name: text) -> text {\n  \"`{author_spelling(name)}`\"\n}\n",
        ),
        (
            "whole.loft",
            "use w;\n\nfn main() {\n  println(\"{w::shown(\\\"_mv_abc_2#1\\\")} \
             {w::shown(\\\"x#3\\\")} {w::author_spelling(\\\"plain\\\")}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "w", &[]);
    assert!(
        cut.contains("loft_text *v3____tret_1"),
        "the whole build hands `w::author_spelling` its caller's buffer"
    );
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`w`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-WorkBuffer`'s function-value clause (@PLN249 Q14) — a call through a function value
/// that answers text mints, in the IR, the hidden `&text` buffers the WIDEST function of that
/// signature in the whole program takes, and the C call hands none of them.  Built alone,
/// `apply` sees only `plain` (one buffer) and the whole build also `wide::three` (three), so the
/// C writer must leave every such buffer out of the unit — not declared, held, cleared or parked
/// — and name every later local by its rank among the variables it writes (`Cx::c_rank`), or
/// the unit depends on files it does not use: `keyed`'s `__vdb_1` and `__ref_1` come after the
/// buffers.  Answers by hand: `plain(4)` is `4p`, `three(7)` `7big`, `three(2)` `2mid`;
/// `keyed(plain, 4)` is `len("4p!")` + 0 + 3 + 6 + 9 = 21, `keyed(three, 7)` `len("7big!")` +
/// 3·(0 + … + 6) = 68.
/// @falsified-at: none — the receipt is the switch the test runs itself:
///   `LOFT_NO_FNREF_TEXT_DROP=1` writes the buffers again and `apply`'s unit differs from its
///   cut.  CHANNEL: the emitted C.  HOLDS: the program's answer on both backends.
/// @falsified-at 0b17fa8bae: the buffers dropped but `keyed`'s locals numbered after them,
///   `apply`'s unit differs from its cut by 18 lines, the first `loft_ref v16___vdb_1`.
#[test]
fn a_call_through_a_function_value_writes_no_buffer_the_program_widens() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("fnref_text_buffers");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/apply.loft",
            "pub fn apply(f: fn(integer) -> text, x: integer) -> text {\n  \"[{f(x)}]\"\n}\n\n\
             pub fn plain(x: integer) -> text {\n  \"{x}p\"\n}\n\n\
             pub fn keyed(f: fn(integer) -> text, n: integer) -> integer {\n  \
             first = \"{f(n)}!\";\n  xs: vector<integer> = [];\n  for i in 0..n {\n    \
             xs += [i * 3];\n  }\n  total = len(first);\n  for x in xs {\n    total += x;\n  \
             }\n  total\n}\n",
        ),
        (
            "lib/wide.loft",
            "pub fn three(x: integer) -> text {\n  t = \"{x}\";\n  if x > 5 {\n    \
             return \"{t}big\";\n  }\n  if x > 1 {\n    return \"{t}mid\";\n  }\n  \
             \"{t}low\"\n}\n",
        ),
        (
            "whole.loft",
            "use apply;\nuse wide;\n\nfn main() {\n  println(\"{apply::apply(apply::plain, 4)} \
             {apply::apply(wide::three, 7)} {apply::apply(wide::three, 2)} \
             {apply::keyed(apply::plain, 4)} {apply::keyed(wide::three, 7)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    for native in [false, true] {
        let mut run = loft::platform::process::harness_command(loft);
        run.current_dir(&dir).env("LOFT_NO_CACHE", "1");
        if native {
            run.arg("--native");
        }
        let out = run
            .args(["--lib", "lib", "whole.loft"])
            .output()
            .expect("run the program");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "[4p] [7big] [2mid] 21 68",
            "native {native}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let (cut, alone) = unit_alone(
        loft,
        &dir,
        "whole.loft",
        "apply",
        &[("LOFT_NO_FNREF_TEXT_DROP", "1")],
    );
    assert!(
        cut != alone && cut.contains("loft_wp_n_apply"),
        "with the buffers written, the whole build parks three in `apply` and the build alone one"
    );
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "apply", &[]);
    assert!(
        !cut.contains("loft_wp_n_apply"),
        "the whole build parks no buffer in `apply`"
    );
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`apply`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-HostStore` (@PLN249 B10) — what the rewrite reads of a callee's body is carried in
/// its header (`host_answers`), so a call to a placed callee is rewritten as in the whole build.
/// The literal clause: `ir::NdSpan { inner: ir::cl(…) }` builds `cl`'s answer in the node's
/// store when every answer of `cl` is its buffer.  The write-back clause:
/// `t.left = tr::insert_rec(t.left, k)` adopts the answer when every answer is the argument or
/// the buffer.  Built alone, both callees were placed with no code to read, both sites were
/// declined, and `st`'s unit differed from its cut.  Answers by hand: the 300 keys
/// `(i * 7919) % 2003` are distinct (300 of them, summing 301649); `drop_min` removes the
/// smallest (0) and `renew` sets the right child to 33, so `trim` totals
/// 5000 + 301649 + 33 = 306682.
/// @falsified-at ee9805fff9: `st`'s unit differs from its cut by 55 lines, the first
/// `loft_ref t12;`.
#[test]
fn a_placed_callee_answers_what_the_host_store_rewrite_reads() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("host_answers");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/ir.loft",
            "pub enum Node {\n  NdNull,\n  NdInt { pub n: integer },\n  \
             NdCall { pub op: integer, pub args: vector<Node> },\n  \
             NdSpan { pub pos: integer, pub inner: Node }\n}\n\n\
             pub fn cl(op: integer, args: vector<Node>) -> Node {\n  NdCall { op: op * 2, args: args }\n}\n",
        ),
        (
            "lib/tr.loft",
            "pub struct Tree { pub k: integer, pub left: Tree?, pub right: Tree? }\n\n\
             pub fn size(t: Tree?) -> integer { if t == null { return 0; } 1 + size(t.left) + size(t.right) }\n\
             pub fn total(t: Tree?) -> integer { if t == null { return 0; } t.k + total(t.left) + total(t.right) }\n\n\
             pub fn insert_rec(t: Tree?, k: integer) -> Tree? {\n  \
             if t == null { return Tree { k: k, left: null, right: null }; }\n  \
             if k < t.k { t.left = insert_rec(t.left, k); } else if k > t.k { t.right = insert_rec(t.right, k); }\n  t\n}\n\n\
             pub fn drop_min(t: Tree?) -> Tree? {\n  if t == null { return null; }\n  \
             if t.left == null { return t.right; }\n  t.left = drop_min(t.left);\n  t\n}\n\n\
             pub fn renew(t: Tree?, k: integer) -> Tree? {\n  if t == null { return null; }\n  t.k = k * 3;\n  t\n}\n",
        ),
        (
            "lib/st.loft",
            "use ir;\nuse tr;\n\n\
             pub fn wrap(n: integer) -> ir::Node {\n  \
             ir::NdSpan { pos: n, inner: ir::cl(n + 1, [ir::NdInt { n: n }, ir::NdNull]) }\n}\n\n\
             pub fn grow(t: tr::Tree, n: integer) -> integer {\n  \
             for i in 0..n { t.left = tr::insert_rec(t.left, (i * 7919) % 2003); }\n  \
             tr::size(t.left) * 10000000 + tr::total(t.left)\n}\n\n\
             pub fn trim(t: tr::Tree) -> integer {\n  t.left = tr::drop_min(t.left);\n  \
             t.right = tr::renew(t.right, 11);\n  tr::total(t)\n}\n",
        ),
        (
            "whole.loft",
            "use st;\nuse tr;\n\nfn main() {\n  \
             t = tr::Tree { k: 5000, left: null, right: tr::Tree { k: 6000 } };\n  \
             a = st::grow(t, 300);\n  b = st::trim(t);\n  println(\"{st::wrap(7)} {a} {b}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "st", &[]);
    assert!(
        cut.contains("loft_adopt_child_rec"),
        "the whole build adopts the callees' answers"
    );
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`st`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (@PLN249) — the scope pass walks callees first, so a caller reads each callee
/// outside its own cycle of calls once the callee's rewrites are done, as it reads a callee
/// placed from its header.  `ty` and `dsp` call each other through different functions:
/// `dsp::substitute_all` calls `ty::substitute`, and `ty::twice` calls `dsp::substitute_all`.
/// With `ty` used first, the whole build numbers `substitute_all` before `substitute`; walked in
/// definition order, the caller read `substitute`'s unfinished return (a join of its
/// parameters) and lifted the `??` argument into a temporary, while built alone it read the
/// finished one (its buffer) and did not.  Answers by hand: `TyRef 1` becomes `TyRef 2`, then
/// `TyVec { TyUnknown 9 }` at `h = 2`; the second `substitute_all` of `twice` changes nothing.
/// @falsified-at 62a5016de3 (and under `LOFT_SCOPE_ORDER=def`): `dsp`'s unit differs from its
/// cut by 69 lines, the first `loft_ref v10___lift_1`.
#[test]
fn a_caller_reads_its_callee_after_the_callee_is_scoped() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("scope_order");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/ty.loft",
            "use dsp;\n\npub enum T {\n  TyUnknown { pub n: integer },\n  TyRef { pub n: integer },\n  \
             TyVec { pub inner: T }\n}\n\n\
             pub fn substitute(t: T, h: integer, bound: T) -> T {\n  match t {\n    \
             TyRef { n } => if n == h { bound } else { t },\n    \
             TyVec { inner } => TyVec { inner: substitute(inner, h, bound) },\n    _ => t\n  }\n}\n\n\
             pub fn twice(t: T, b: dsp::Binding) -> T {\n  \
             dsp::substitute_all(dsp::substitute_all(t, b), b)\n}\n",
        ),
        (
            "lib/dsp.loft",
            "use ty;\n\npub struct Binding { pub vars: vector<integer>, pub types: vector<ty::T> }\n\n\
             pub fn substitute_all(t: ty::T, b: Binding) -> ty::T {\n  r = t;\n  for h in b.vars {\n    \
             r = ty::substitute(r, h, b.types[h#index] ?? ty::TyUnknown { n: 0 });\n  }\n  r\n}\n",
        ),
        (
            "whole.loft",
            "use ty;\nuse dsp;\n\nfn main() {\n  \
             b = dsp::Binding { vars: [1, 2], types: [ty::TyRef { n: 2 }, ty::TyVec { inner: ty::TyUnknown { n: 9 } }] };\n  \
             println(\"{dsp::substitute_all(ty::TyVec { inner: ty::TyRef { n: 1 } }, b)} {ty::twice(ty::TyRef { n: 1 }, b)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "TyVec {inner:TyVec {inner:TyUnknown {n:9}}} TyVec {inner:TyUnknown {n:9}}"
    );
    // The two files use each other, so they are built together, as the driver builds them.
    let (cut, alone) = unit_built_with(
        loft,
        &dir,
        "whole.loft",
        "lib",
        &[("dsp", "dsp"), ("ty", "ty")],
        "dsp",
        &[],
    );
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`dsp`'s unit built with `ty` differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-E-Asgn-Compound` (@PLN249 B10) — `place += [f(root, …)]` appends through a copy of the
/// place when `f` may write the vector its root holds, which the rewrite reads of `f`'s body
/// down to a fixed depth (`writes_vector_place`).  A callee placed from its header answers as
/// its body did, per depth (`vector_writes`): built alone, every placed callee read as writing,
/// and `obj`'s appends through `el::peek`, which writes nothing, took a copy the whole build
/// does not.  Answers by hand: `pos_at` is line `at + len(defs)`, column 40; `add_def` answers
/// `100 * len(defs) + line` before it appends; `peek` answers `len(defs) + len(name) + 40`.
/// @falsified-at d8e9225f31: `obj`'s unit differs from its cut by 72 lines, the first
/// `int64_t v13___ret_1`.
#[test]
fn a_placed_callee_answers_which_vectors_it_writes() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("vector_writes");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/el.loft",
            "pub struct Position { pub line: integer, pub col: integer }\n\n\
             pub struct El { pub speculative: vector<integer>, pub defs: vector<text>, pub n: integer }\n\n\
             pub fn pos_at(el: El, at: integer) -> Position {\n  \
             Position { line: at + len(el.defs), col: el.n }\n}\n\n\
             pub fn add_def(el: El, name: text, p: Position) -> integer {\n  \
             rec = len(el.defs) * 100 + p.line;\n  el.defs += [name];\n  rec\n}\n\n\
             pub fn peek(el: El, name: text, p: Position) -> integer {\n  \
             len(el.defs) + len(name) + p.col\n}\n",
        ),
        (
            "lib/obj.loft",
            "use el;\n\npub fn fwd(e: el::El, name: text, at: integer) -> integer {\n  \
             if name != \"\" {\n    e.speculative += [el::add_def(e, name, el::pos_at(e, at))];\n    \
             e.speculative += [el::peek(e, name, el::pos_at(e, at))];\n  }\n  len(e.speculative)\n}\n",
        ),
        (
            "whole.loft",
            "use obj;\nuse el;\n\nfn main() {\n  e = el::El { speculative: [7], defs: [], n: 40 };\n  \
             a = obj::fwd(e, \"ab\", 5);\n  b = obj::fwd(e, \"cde\", 9);\n  \
             println(\"{a} {b} {e.speculative} {e.defs}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "3 5 [7,5,43,110,45] [\"ab\",\"cde\"]"
    );
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "obj", &[]);
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`obj`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-NonSentinelParam` (@PLN249) — a parameter is proven non-null on entry only where every
/// call is visible, so a `pub` function outside the standard library takes no such fact: a file
/// that uses it may be built apart from it.  `bi` hands `rr::hazards` a nullable value, `rr`'s
/// own loop a range index.  The whole build saw `bi`'s call, proved nothing for the parameter
/// and gave the loop's call the `__nn` twin; built alone, `rr` saw only its own call, proved
/// the parameter for every call, and wrote no twin.  Answers by hand: `mine(10)` sums `i / 3`
/// over `0..10`, 12; `by` sums `5 % 7`, the default 100 for null, and `20 % 7`, 111.
/// @falsified-at f85328dbb6: `rr`'s unit differs from its cut by 26 lines, the first the
/// prototype of `n_hazards_…__nn1`.
#[test]
fn a_pub_function_takes_no_parameter_fact_from_its_callers() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("pub_param_fact");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/rr.loft",
            "pub fn hazards(d: integer, keep: boolean) -> integer {\n  \
             if keep { d % 7 } else { d / 3 }\n}\n\n\
             pub fn mine(n: integer) -> integer {\n  t = 0;\n  \
             for i in 0..n { t += hazards(i, false); }\n  t\n}\n",
        ),
        (
            "lib/bi.loft",
            "use rr;\n\npub fn by(v: vector<integer?>) -> integer {\n  t = 0;\n  \
             for x in v { t += rr::hazards(x, true) ?? 100; }\n  t\n}\n",
        ),
        (
            "whole.loft",
            "use bi;\nuse rr;\n\nfn main() {\n  \
             println(\"{rr::mine(10)} {bi::by([5, null, 20])}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "12 111");
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "rr", &[]);
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`rr`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-NonSentinelParam`'s twin clause (@PLN249 B8) — a call takes the callee's `__nn` twin
/// only when the seed buys a plain operator: the callee divides, or a function it calls does.
/// In a split build that second look reads only the callee's own file, as a unit built apart
/// sees no other file's body.  `xs::dead` calls `ys::part`, whose `j % 7` is in `ys`: the
/// whole build read it and gave `scan`'s call the twin; `xs` built against `ys`'s header did
/// not.  Answers by hand: `scan([0, 1, 5, 3])` counts the `e` equal to `e#index % 7` — the
/// first, second and fourth — 3.
/// @falsified-at 268bfafddb with the look reading every body: `xs`'s unit differs from its
/// cut, first at the prototype of `n_dead_…__nn2`.
#[test]
fn a_twin_is_judged_on_the_bodies_of_its_own_file() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("nn_foreign_body");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/ys.loft",
            "pub fn part(j: integer) -> integer { j % 7 }\n",
        ),
        (
            "lib/xs.loft",
            "use ys;\npub fn dead(k: integer, j: integer) -> boolean { ys::part(j) == k }\n\
             pub fn scan(v: vector<integer>) -> integer {\n  n = 0;\n  \
             for e in v {\n    i = e#index;\n    if i >= len(v) { continue; }\n    \
             if dead(e, i) { n += 1; }\n  }\n  n\n}\n",
        ),
        (
            "whole.loft",
            "use xs;\n\nfn main() {\n  println(\"{xs::scan([0, 1, 5, 3])}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "3");
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "xs", &[]);
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`xs`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (@PLN249) — inside one cycle of calls the scope pass walks the members in
/// source order, not definition order: the numbers follow the order the files were used in,
/// and a group of files built on its own uses them in another order than the program.  Here
/// `ty::substitute` and `dsp::substitute_all` call each other, and the program uses `ty`
/// first; walked in definition order, the whole build scoped `substitute_all` before
/// `substitute`, the group built alone the other way round, and `dsp`'s unit differed.
/// Answers by hand as in `a_caller_reads_its_callee_after_the_callee_is_scoped`: no `h`
/// passes 50, so the new arm is never taken.
/// @falsified-at 413e1fee37: `dsp`'s unit differs from its cut by 69 lines, the first
/// `loft_ref v10___lift_1`.
#[test]
fn a_cycle_of_calls_across_files_is_scoped_in_source_order() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("cycle_order");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/ty.loft",
            "use dsp;\n\npub enum T {\n  TyUnknown { pub n: integer },\n  TyRef { pub n: integer },\n  \
             TyVec { pub inner: T }\n}\n\n\
             pub fn substitute(t: T, h: integer, bound: T) -> T {\n  match t {\n    \
             TyRef { n } => if n == h { bound } else { t },\n    \
             TyVec { inner } => TyVec { inner: if h > 50 { \
             dsp::substitute_all(inner, dsp::Binding { vars: [], types: [] }) } \
             else { substitute(inner, h, bound) } },\n    _ => t\n  }\n}\n\n\
             pub fn twice(t: T, b: dsp::Binding) -> T {\n  \
             dsp::substitute_all(dsp::substitute_all(t, b), b)\n}\n",
        ),
        (
            "lib/dsp.loft",
            "use ty;\n\npub struct Binding { pub vars: vector<integer>, pub types: vector<ty::T> }\n\n\
             pub fn substitute_all(t: ty::T, b: Binding) -> ty::T {\n  r = t;\n  for h in b.vars {\n    \
             r = ty::substitute(r, h, b.types[h#index] ?? ty::TyUnknown { n: 0 });\n  }\n  r\n}\n",
        ),
        (
            "whole.loft",
            "use ty;\nuse dsp;\n\nfn main() {\n  \
             b = dsp::Binding { vars: [1, 2], types: [ty::TyRef { n: 2 }, ty::TyVec { inner: ty::TyUnknown { n: 9 } }] };\n  \
             println(\"{dsp::substitute_all(ty::TyVec { inner: ty::TyRef { n: 1 } }, b)} {ty::twice(ty::TyRef { n: 1 }, b)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "TyVec {inner:TyVec {inner:TyUnknown {n:9}}} TyVec {inner:TyUnknown {n:9}}"
    );
    let (cut, alone) = unit_built_with(
        loft,
        &dir,
        "whole.loft",
        "lib",
        &[("dsp", "dsp"), ("ty", "ty")],
        "dsp",
        &[],
    );
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`dsp`'s unit built with `ty` differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-WalkPlain` (@PLN249 B10) — a callee placed from its header answers what it
/// reorders, moves and grows through its parameters, and what it does with a function value
/// handed to it, as its body did: a walk over a vector it moves keeps following the elements.
/// `walker::run` walks `b.d.items`; `grow::add_one` removes the first element when handed
/// index 1, and `grow::apply` calls the function it is handed, here one that does the same.
/// By hand: 3 gives 30 + 3; at 4 the remove leaves `[4,5]` with the walk on 4, so 40 + 2;
/// then 5 at index 1 again, which removes 4: 50 + 1 — 126, and `[5]` left.  `apply` adds 1
/// to each answer: 129.  Built alone, `walker` had no effect for the callee it does not see,
/// stepped by plain index past the shifted 5, and answered 75 (and 77).
/// @falsified-at ce7ea7427c: `walker`'s unit differs from its cut, the first
/// `int64_t v5__walk_5` (the walk's registration) missing.
#[test]
fn a_placed_callee_answers_what_it_moves_under_a_walk() {
    let loft = env!("CARGO_BIN_EXE_loft");
    for (case, grow, call, want) in [
        (
            "moves",
            "pub fn add_one(b: Box, at: integer) -> integer {\n  if at == 1 {\n    \
             b.d.items.remove(0);\n  }\n  len(b.d.items)\n}\n",
            "grow::add_one(b, x#index)",
            "126 [5]",
        ),
        (
            "hands",
            "pub fn apply(b: Box, at: integer, f: fn(Box, integer) -> integer) -> integer {\n  \
             f(b, at) + 1\n}\n",
            "grow::apply(b, x#index, drop_first)",
            "129 [5]",
        ),
    ] {
        let dir = scratch(&format!("walk_effects_{case}"));
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(dir.join("lib")).expect("lib dir");
        let walker = format!(
            "use grow;\n\nfn drop_first(b: grow::Box, at: integer) -> integer {{\n  \
             if at == 1 {{\n    b.d.items.remove(0);\n  }}\n  len(b.d.items)\n}}\n\n\
             pub fn run(b: grow::Box) -> integer {{\n  total = 0;\n  \
             for x in b.d.items {{\n    total += x * 10 + {call};\n  }}\n  total\n}}\n"
        );
        let files = [
            (
                "lib/grow.loft",
                format!(
                    "pub struct Defs {{ pub items: vector<integer> }}\n\
                     pub struct Box {{ pub d: Defs }}\n\n{grow}"
                ),
            ),
            ("lib/walker.loft", walker),
            (
                "whole.loft",
                "use walker;\nuse grow;\n\nfn main() {\n  \
                 b = grow::Box { d: grow::Defs { items: [3, 4, 5] } };\n  \
                 println(\"{walker::run(b)} {b.d.items}\");\n}\n"
                    .to_string(),
            ),
        ];
        for (name, text) in files {
            fa::write(dir.join(name), text).expect("write a source");
        }
        let run = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .args(["--lib", "lib", "whole.loft"])
            .output()
            .expect("run loft");
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), want, "{case}");
        let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "walker", &[]);
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "{case}: `walker`'s unit built alone differs from its cut, first at {first:?}"
        );
        let _ = fa::remove_dir_all(&dir);
    }
}

/// `(R-Place)` (@PLN249 B10) — a callee placed from its header answers whether it may be
/// handed its caller's place as its return buffer, as its body did: `user::refill` fills
/// `h.v` straight from `fill::evens`, in a file built apart as in the whole program.
/// Answers by hand: 0, 2, 4 and 6, the field's old `[9, 9]` cleared, the tag untouched.
/// @falsified-at ce7ea7427c: `user`'s unit differs from its cut by 26 lines, the build
/// alone binding the result to a temporary and copying it in.
#[test]
fn a_placed_callee_answers_whether_it_fills_its_buffer() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("buffer_exits");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/fill.loft",
            "pub fn evens(n: integer) -> vector<integer> {\n  r: vector<integer> = [];\n  \
             for i in 0..n {\n    r += [i * 2];\n  }\n  r\n}\n",
        ),
        (
            "lib/user.loft",
            "use fill;\n\npub struct Holder { pub v: vector<integer>, pub tag: text }\n\n\
             pub fn refill(h: Holder, n: integer) {\n  h.v = fill::evens(n);\n}\n",
        ),
        (
            "whole.loft",
            "use user;\nuse fill;\n\nfn main() {\n  h = user::Holder { v: [9, 9], tag: \"t\" };\n  \
             user::refill(h, 4);\n  println(\"{h.v} {h.tag}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "[0,2,4,6] t");
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "user", &[]);
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`user`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `(R-Place)` (@PLN249) — a file placed from its header brings its package along as a
/// parsed file does: the package's `[c]` shim is linked into the program and its built
/// constants are loaded, though no `use` in a parsed file resolved the package.  `twice` is
/// reached only through `mid`; the second build places both.
/// Answers by hand: 2 * 20 + 1 is 41 from the shim, and the constant reads `[7,11,13]`.
/// @falsified-at 8b65def8a4: the second build fails to link, `twice_c` undefined.
#[test]
fn a_placed_package_links_its_shim_and_loads_its_constants() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed_shim");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib/twice/src")).expect("src dir");
    fa::create_dir_all(dir.join("lib/twice/shim")).expect("shim dir");
    let files = [
        (
            "lib/twice/loft.toml",
            "[package]\nname    = \"twice\"\nversion = \"0.1.0\"\nloft    = \">=0.8\"\n\n\
             [library]\nentry = \"src/twice.loft\"\n\n[c]\nshim = \"shim/twice.c\"\n",
        ),
        (
            "lib/twice/shim/twice.c",
            "#include <stdint.h>\nint64_t twice_c(int64_t x) { return 2 * x + 1; }\n",
        ),
        (
            "lib/twice/src/twice.loft",
            "fn c_twice(x: integer) -> integer;\n#c \"twice_c\" \"int64_t(int64_t)\"\n\n\
             pub fn twice(x: integer) -> integer {\n  c_twice(x)\n}\n\n\
             pub fn marks() -> vector<integer> {\n  [7, 11, 13]\n}\n",
        ),
        (
            "lib/mid.loft",
            "use twice;\n\npub fn both(x: integer) -> text {\n  \
             \"{twice::twice(x)} {twice::marks()}\"\n}\n",
        ),
        (
            "main.loft",
            "use mid;\n\nfn main() {\n  println(mid::both(20));\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "41 [7,11,13]", "the first build");
    assert_eq!(
        build(loft, &dir).answer,
        "41 [7,11,13]",
        "the build that places"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `(@PLN249)` — a build that writes its program out (`--out <dir>`, as the self-host's stage
/// tools are built) is built per file as a run is: the library file is compiled as a unit of its
/// own, and the binary written out answers as the program does.
/// Answers by hand: 6 * 7 is 42.
/// @falsified-at 8b65def8a4: `--out` builds the program as one unit, no file built apart.
#[test]
fn a_program_written_out_is_built_per_file() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("written_out");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::write(
        dir.join("lib/times.loft"),
        "pub fn times(a: integer, b: integer) -> integer {\n  a * b\n}\n",
    )
    .expect("write a source");
    fa::write(
        dir.join("main.loft"),
        "use times;\n\nfn main() {\n  println(\"{times::times(6, 7)}\");\n}\n",
    )
    .expect("write a source");
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_PER_FILE", "1")
        .env("LOFT_TRACE_PER_FILE", "1")
        .env_remove("LOFT_NO_CACHE")
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .args(["--native", "--out", "dist", "--lib", "lib", "main.loft"])
        .output()
        .expect("run loft --native --out");
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "the build failed: {err}");
    assert!(
        err.lines()
            .any(|l| l.starts_with("per-file: compile ") && l.contains("times.loft")),
        "`times` had no unit of its own: {err}"
    );
    let exe = dir.join(format!("dist/main{}", std::env::consts::EXE_SUFFIX));
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the written program");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
    let _ = fa::remove_dir_all(&dir);
}

/// `(@PLN249)` — a test file on the C backend (`loft --tests --native-c`) is built file by file
/// as a program is: its library file gets a unit of its own, and an edit of that library's
/// body runs one front end, for that file, and compiles its unit and the shared one only.  A test file has no `main`
/// to name the program's files from, so its process names them from the roots its library
/// processes are handed; else the edited library's unit names a function apart from the test
/// file's call.  Answers by hand: 6 * 7 + 1 is 43, the same before and after the edit.
/// @falsified-at 8b65def8a4: `--tests` builds the file as one unit, no file built apart.
#[test]
fn a_test_file_is_built_per_file() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("test_file");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::write(
        dir.join("lib/times.loft"),
        "pub fn times(a: integer, b: integer) -> integer {\n  a * b + 1\n}\n",
    )
    .expect("write a source");
    fa::write(
        dir.join("t.loft"),
        "use times;\n\nfn test_times() {\n  assert(times::times(6, 7) == 43, \"times: {times::times(6, 7)}\");\n}\n",
    )
    .expect("write a source");
    let run = || {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env("LOFT_TRACE_PER_FILE", "1")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .args(["--tests", "--native-c", "--lib", "lib", "t.loft"])
            .output()
            .expect("run loft --tests --native-c");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "the test run failed: {text}");
        let named = |prefix: &str| -> Vec<String> {
            text.lines()
                .filter_map(|l| l.strip_prefix(prefix))
                .filter_map(|l| l.rsplit(['/', '\\']).next())
                .map(str::to_string)
                .collect()
        };
        (named("per-file: front end "), named("per-file: compile "))
    };
    let (_, compiled) = run();
    assert!(
        compiled.contains(&"times.loft".to_string()),
        "the cold build compiled no unit of its own for `times`: {compiled:?}"
    );
    edit(
        &dir,
        "lib/times.loft",
        "  a * b + 1\n",
        "  p = a * b;\n  p + 1\n",
    );
    let (fronts, compiled) = run();
    assert_eq!(fronts, ["times.loft"], "the front ends after a body edit");
    assert!(
        compiled.contains(&"times.loft".to_string())
            && compiled.iter().all(|u| u == "times.loft" || u == "shared"),
        "the units compiled after a body edit: {compiled:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A placed generic whose body calls another generic at its own bound type variables is made
/// as the parse makes it: `swap_last`'s `B` and `A` stand in for `pair_up`'s `Printable`
/// bounds through their method stubs, which the placement makes for each placed bound holder
/// (`create_bound_method_stubs`) before it makes the instances a placed body names.  Answers by
/// hand: `swap_last(7, ["y", "z"])` is `pair_up("z", 7)`, `z:7`, and `z:8` after the edit.
/// @falsified-at: 5820edee98 with the placed holders' stubs left out — "'B' does not satisfy
///   interface 'Printable': it has no text rendering".
#[test]
fn a_placed_generic_calls_a_generic_at_its_own_bound_variables() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed_bound_vars");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/gl.loft",
            "pub fn pair_up<K: Printable, V: Printable>(k: K, v: V) -> text { \"{k}:{v}\" }\n\
             pub fn swap_last<A: Printable, B: Printable>(a: A, bs: vector<B>) -> text {\n  \
             pair_up(bs[len(bs) - 1], a)\n}\n",
        ),
        (
            "main.loft",
            "use gl::*;\n\nfn main() {\n  v: vector<text> = [\"y\", \"z\"];\n  \
             println(swap_last(7, v));\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "z:7");
    edit(&dir, "main.loft", "swap_last(7, v)", "swap_last(8, v)");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "z:8");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A test file runs a placed library function that builds a record in the transient arena:
/// the library's unit, written by its job as part of a program with no tests, and the test
/// file's unit agree on `loft_cx`, because every unit of a split build keeps the frames' held
/// texts (`LOFT_HALT_RELEASE`), which a program that runs tests needs.  Answers by hand:
/// `mk().v` is 41, `total()` 42.
/// @falsified-at: bce86b1890 with the define left to the program that runs tests — the second run
///   is "native run killed by signal 11".
#[test]
fn a_test_file_runs_a_placed_function_that_builds_a_record() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("test_file_record");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/fl.loft",
            "pub struct S { pub v: integer }\npub fn mk() -> S { S { v: 41 } }\n\
             pub fn total() -> integer {\n  mk().v + 1\n}\n",
        ),
        (
            "t.loft",
            "use fl;\n\nfn test_total() {\n  assert(fl::total() == 42, \"total {fl::total()}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    for run in 1..=2 {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .args(["--tests", "--native-c", "--lib", "lib", "t.loft"])
            .output()
            .expect("run loft --tests --native-c");
        assert!(
            out.status.success(),
            "run {run} failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// A package's test calls its `#c` bindings, the package placed from its header on every run
/// after the first: each unit that reaches a binding holds its own copy of it, written from its
/// signature (`c::split_file`), and the package's own job writes it bound through the package's
/// `[c]` shim as the test file's unit does (`Parser::register_unit_package`), so the copies are
/// one text.  Answers by hand: the shim's `ns_answer` is 42 and `ns_sentinel` -1.
/// @falsified-at: 6e526cd61c the binding left to its file's unit — the second run's link misses
///   `n_native_answer_m…`; 6e526cd61c the shim not registered for the job — "the per-file build
///   wrote `n_native_answer_m…` differently".
#[test]
fn a_package_test_calls_its_c_bindings_on_every_run() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("c_binding_copy");
    let _ = fa::remove_dir_all(&dir);
    let pkg = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/lib/c_scalar_pkg");
    for sub in ["c", "src", "tests"] {
        fa::create_dir_all(dir.join(sub)).expect("package dir");
    }
    for file in [
        "loft.toml",
        "c/c_scalar.c",
        "src/c_scalar_pkg.loft",
        "tests/answer.loft",
    ] {
        fa::copy(pkg.join(file), dir.join(file)).expect("copy the package");
    }
    for run in 1..=3 {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .args(["--native", "test", "answer"])
            .output()
            .expect("run loft --native test");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.status.success() && text.contains("test result: ok"),
            "run {run} failed: {text}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// A package's test calls its in-binary `#native` forwarder, directly and through a function of
/// the package, the package placed from its header on every run after the first: a native with
/// no loft body is written from its declaration (`c::from_declaration`), and each unit that
/// reaches it holds its own copy.  Answers by hand: no kernel runs, so `client_send` sends
/// nothing and answers false both ways.
/// @falsified-at: a1006b9a9f with only `#c` bindings copied — the second run's link misses
///   `n_client_send_m…`.
#[test]
fn a_package_test_calls_its_in_binary_natives_on_every_run() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("in_binary_copy");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("src")).expect("src dir");
    fa::create_dir_all(dir.join("tests")).expect("tests dir");
    let files = [
        (
            "loft.toml",
            "[package]\nname = \"ib\"\nversion = \"0.1.0\"\nloft = \">=0.8\"\n\n\
             [library]\nentry = \"src/ib.loft\"\n\n[native]\nin_binary = true\n",
        ),
        (
            "src/ib.loft",
            "pub fn client_send(msg: text) -> boolean;\n#native \"n_kernel_client_send\"\n\n\
             pub fn sent(msg: text) -> boolean { client_send(msg) }\n",
        ),
        (
            "tests/send.loft",
            "use ib::*;\n\nfn test_send() {\n  \
             assert(!client_send(\"x\") && !sent(\"y\"), \"no kernel runs, so nothing is sent\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    for run in 1..=3 {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .args(["--native", "test", "send"])
            .output()
            .expect("run loft --native test");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.status.success() && text.contains("test result: ok"),
            "run {run} failed: {text}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// A placed function's local keyed collections — `hash`, `index`, `sorted` and `spatial` of a
/// record — have their database types in the program that places it: the header carries the
/// keyed types its functions' locals hold (`Header::keyed`) and the layout registers them
/// (`typedef::register_keyed`), as it registers a parsed function's, so the link unit defines
/// the type numbers the file's unit names.  Answers by hand: `[3, 1, 3, 2, 1]` holds three
/// distinct keys, `[5, 5, 4]` two, whichever collection counts them.
/// @falsified-at: 1fbf09c975 with the placed keyed types left unregistered — the second build's
///   link misses `loft_tp_hash<gm::Acc>[0]`.
#[test]
fn a_placed_functions_keyed_locals_have_their_types() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed_keyed_locals");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let count = |kind: &str| {
        format!(
            "pub fn {kind}_count(xs: vector<integer>) -> integer {{\n  \
             h: {kind}<Acc[k]> = [];\n  \
             for x in xs {{ if !h[x] {{ h += [Acc {{ k: x, n: 1 }}]; }} }}\n  len(h)\n}}\n"
        )
    };
    let lib = format!(
        "pub struct Acc {{ pub k: integer, pub n: integer }}\n{}{}{}{}",
        count("hash"),
        count("index"),
        count("sorted"),
        count("spatial")
    );
    let files = [
        ("lib/gm.loft", lib.as_str()),
        (
            "main.loft",
            "use gm;\n\nfn main() {\n  xs = [3, 1, 3, 2, 1];\n  \
             println(\"{gm::hash_count(xs)} {gm::index_count(xs)} {gm::sorted_count(xs)} \
             {gm::spatial_count(xs)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "3 3 3 3");
    edit(&dir, "main.loft", "[3, 1, 3, 2, 1]", "[5, 5, 4]");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "2 2 2 2");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A test file built per file links the units its library files stored, however often it is
/// run: `times` calls `pair`'s method and uses `one`, a file with no function body, which
/// `times`'s library job parses and writes a header for.  A job keeps only its members'
/// headers, as a header is placed with its file's stored unit, and `one` gets a job of its own.
/// Answers by hand: `times(6, 7)` is 6 * 7 + 1, 43.
/// @falsified-at: 2477f8ffe5 every header the job wrote kept — run 2 has "no unit of
///   …/lib/one.loft".
#[test]
fn a_test_file_links_its_libraries_units_on_every_run() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("test_file_beside");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::create_dir_all(dir.join("sub")).expect("sub dir");
    let files = [
        (
            "lib/pair.loft",
            "pub struct Pair { pub a: integer, pub b: integer }\n\n\
             pub fn area(self: Pair) -> integer {\n  self.a * self.b\n}\n",
        ),
        ("lib/one.loft", "pub struct One { pub n: integer = 1 }\n"),
        (
            "lib/times.loft",
            "use pair;\nuse one;\n\npub fn times(a: integer, b: integer) -> integer {\n  \
             p = pair::Pair { a: a, b: b };\n  p.area() + one::One { }.n\n}\n",
        ),
        (
            "sub/t.loft",
            "use times;\n\nfn test_times() {\n  \
             assert(times::times(6, 7) == 43, \"times: {times::times(6, 7)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    for run in 1..=4 {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .args(["--tests", "--native-c", "sub/t.loft"])
            .output()
            .expect("run loft --tests --native-c");
        assert!(
            out.status.success(),
            "run {run} failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// The files of package `imp`: its entry passes its inner file on and declares the type the
/// inner file names without importing it (`@FR-F-Surface`, loft#801).
fn write_importer_package(dir: &Path) {
    fa::create_dir_all(dir.join("lib/imp/src")).expect("package dir");
    let files = [
        (
            "lib/imp/src/imp.loft",
            "pub use imp_inner::*;\n\npub struct ImpPub { pub p_n: integer }\n",
        ),
        (
            "lib/imp/src/imp_inner.loft",
            "fn private_user() -> integer { ImpPub { p_n: 31 }.p_n }\n\n\
             pub fn imp_pub() -> integer { private_user() }\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
}

/// `@FR-F-Surface` — a test file's first per-file build is the whole build and writes every
/// used file's header, as a program's does, so the next builds place them.  Without them the
/// next build built each file in a job that parses only what it uses: `imp_inner` alone, which
/// names its importer's `ImpPub`, did not compile.  Answers by hand: `imp_pub()` is 31.
/// @falsified-at: 1200cbf93d with the test runner writing no headers — run 3 failed
///   "unknown type 'ImpPub'".
#[test]
fn a_test_files_first_build_writes_its_libraries_headers() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("test_file_headers");
    let _ = fa::remove_dir_all(&dir);
    write_importer_package(&dir);
    fa::write(
        dir.join("t.loft"),
        "use imp;\n\nfn test_imp() {\n  assert(imp::imp_pub() == 31, \"imp: {imp::imp_pub()}\");\n}\n",
    )
    .expect("write the test file");
    for run in 1..=4 {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .args(["--tests", "--native-c", "--lib", "lib", "t.loft"])
            .output()
            .expect("run loft --tests --native-c");
        assert!(
            out.status.success(),
            "run {run} failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Surface` — a file that names its importer's type is built with that importer: its
/// header's `@reaches` names the importer, so the two use each other and are one job.  Edited
/// alone, the inner file was built in a job of its own, which knows no `ImpPub`.  Answers by
/// hand: `imp_pub()` is 31, and 32 after the edit.
/// @falsified-at: 1200cbf93d with the importer's types left out of `@reaches` — the edited build
///   failed "unknown type 'ImpPub'".
#[test]
fn a_file_naming_its_importers_type_is_built_with_it() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("importer_type");
    let _ = fa::remove_dir_all(&dir);
    write_importer_package(&dir);
    fa::write(
        dir.join("main.loft"),
        "use imp;\n\nfn main() {\n  println(\"{imp::imp_pub()}\");\n}\n",
    )
    .expect("write main");
    assert_eq!(build(loft, &dir).answer, "31");
    assert_eq!(build(loft, &dir).answer, "31");
    edit(&dir, "lib/imp/src/imp_inner.loft", "p_n: 31", "p_n: 32");
    assert_eq!(build(loft, &dir).answer, "32");
    let _ = fa::remove_dir_all(&dir);
}

/// Runs of one program at the same time share its per-file state: each answers, whether the
/// state is cold (each a whole build, writing every header and unit) or each finds a library
/// edited (each running that file's job).  A whole build keeps the state's directories and
/// places nothing, and a job works in a directory of its own process.  Answers by hand:
/// `lc::sum(4)` is 4 + 100, 104, and 4 + 200 after the edit.
/// @falsified-at: 8b540b4929 with the whole build removing the state's directory — a run failed
///   "…/hdr: No such file or directory".
#[test]
fn runs_of_one_program_at_once_share_its_state() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("runs_at_once");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::write(
        dir.join("lib/lc.loft"),
        "pub fn sum(n: integer) -> integer {\n  n + 100\n}\n",
    )
    .expect("write lc");
    fa::write(
        dir.join("main.loft"),
        "use lc;\n\nfn main() {\n  println(\"{lc::sum(4)}\");\n}\n",
    )
    .expect("write main");
    let at_once = |want: &str, round: &str| {
        let children: Vec<_> = (0..6)
            .map(|_| {
                loft::platform::process::harness_command(loft)
                    .current_dir(&dir)
                    .env("LOFT_PER_FILE", "1")
                    .env_remove("LOFT_NO_CACHE")
                    .env_remove("LOFT_NATIVE_CACHE_DIR")
                    .args(["--native", "--lib", "lib", "main.loft"])
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .expect("spawn loft")
            })
            .collect();
        for child in children {
            let out = child.wait_with_output().expect("wait");
            assert!(
                out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == want,
                "{round}: {}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    };
    for round in 0..3 {
        let _ = fa::remove_dir_all(dir.join(".loft"));
        at_once("104", &format!("cold round {round}"));
    }
    edit(&dir, "lib/lc.loft", "n + 100", "n + 200");
    at_once("204", "after the edit");
    at_once("204", "placed");
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (@PLN249's gate) — an edit that sends files which use each other to one library
/// job reads every function of every one of them on pass 2, whatever name the job reached each
/// file by.  The job binds each member to a `use` name of its own; when the walk had already
/// reached a member by its package name, that second name stayed bound into pass 2, which then
/// never read the member: `b_lone`'s default `shape::Void`, a unit variant of an enum with a
/// record variant, kept its pass-1 reading, and the C backend refused the incremental build.
/// Each `*_lone` function is called by no member, so no body read ahead reaches it, whichever
/// member the job takes first.  Answers by hand: `top(4)` is `(4 + 300) * 2 + 1`, 609, and 809
/// once `area` adds 400, 1009 at 500; the `*_lone` calls take the default, `n` times 10, 100 or
/// 1000; `area` of a 3 by 5 box and 1 is 16.  The first edit builds `c` alone, the second, with
/// `LOFT_NO_LONE_MEMBER=1`, the group.
/// @falsified-at: e5fa44f631 — the second build refused `__dflt_b_lone_hint: a reference
/// expected, a Enum found`.
#[test]
fn a_group_job_reads_every_member_again_on_pass_2() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("group_pass_2");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib/pk/src")).expect("lib dir");
    let lone = |name: &str, times: u32| {
        format!(
            "pub fn {name}(n: integer, hint: shape::Shape = shape::Void) -> integer {{\n  \
             match hint {{ Box {{ w, h }} => w * h, _ => n * {times} }}\n}}\n"
        )
    };
    let files = [
        (
            "lib/pk/loft.toml",
            "[package]\nname = \"pk\"\nversion = \"0.1.0\"\n".to_string(),
        ),
        (
            "lib/pk/src/pk.loft",
            "pub fn hello() -> integer { 1 }\n".to_string(),
        ),
        (
            "lib/pk/src/shape.loft",
            "pub enum Shape {\n  Void,\n  Box { pub w: integer, pub h: integer }\n}\n".to_string(),
        ),
        (
            "lib/pk/src/a.loft",
            format!(
                "use b;\nuse shape;\npub fn top(n: integer) -> integer {{ b::mid(n) + 1 }}\n{}",
                lone("a_lone", 10)
            ),
        ),
        (
            "lib/pk/src/b.loft",
            format!(
                "use c;\nuse shape;\npub fn mid(n: integer) -> integer {{ c::area(n) * 2 }}\n{}",
                lone("b_lone", 100)
            ),
        ),
        (
            "lib/pk/src/c.loft",
            format!(
                "use a;\nuse shape;\n\
                 pub fn area(n: integer, hint: shape::Shape = shape::Void) -> integer {{\n  \
                 match hint {{ Box {{ w, h }} => w * h + n, _ => n + 300 }}\n}}\n\
                 pub fn back(n: integer) -> integer {{ if n > 50 {{ n }} else {{ a::top(n + 50) }} }}\n{}",
                lone("c_lone", 1000)
            ),
        ),
        (
            "main.loft",
            "use a;\nuse b;\nuse c;\nuse shape;\nfn main() {\n  println(\"{a::top(4)} \
             {a::a_lone(5)} {b::b_lone(6)} {c::c_lone(7)} \
             {c::area(1, shape::Box { w: 3, h: 5 })}\");\n}\n"
                .to_string(),
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build_from(loft, &dir, "lib/pk/src");
    assert_eq!(step.answer, "609 50 600 7000 16");
    // `area` calls into no other file: `c` is built alone (@PLN249 B18).
    edit(&dir, "lib/pk/src/c.loft", "n + 300", "n + 400");
    let step = build_from(loft, &dir, "lib/pk/src");
    assert_eq!(step.alone, ["lib/pk/src/c.loft"]);
    assert_eq!(step.answer, "809 50 600 7000 16");
    // The group job, which reads every member again on pass 2.
    edit(&dir, "lib/pk/src/c.loft", "n + 400", "n + 500");
    let step = build_with(loft, &dir, "lib/pk/src", &[("LOFT_NO_LONE_MEMBER", "1")]);
    assert!(
        step.fronts.iter().any(|f| f.ends_with("b.loft")),
        "the edit rebuilt the cycle in one job: {:?}",
        step.fronts
    );
    assert_eq!(step.answer, "1009 50 600 7000 16");
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-BufferReturn` (@PLN249's gate) — a function's work twin (`__wr`, the body that fills
/// its caller's buffer) is in the unit of the function's file, so an edit of another file
/// leaves it linked.  A split build takes a twin only for a callee of the caller's own file;
/// written to the shared unit, which the link step writes again from bodies it does not have,
/// the twin `a`'s cached unit calls was gone after an edit of `b`, and the link failed.
/// Answers by hand: `shows([1, 5, k])` is `small1`, `big5` and `small<k>` for `k` below 3;
/// `twice(k)` doubles, then triples once `b` is edited; the edit of `a` spells `BIG`.
/// @falsified-at: 150860162e — the second build failed to link `n_show…__wr`.
#[test]
fn a_work_twin_stays_linked_when_another_file_is_edited() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("work_twin");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "fn show(n: integer) -> text {\n  if n > 2 { \"big{n}\" } else { \"small{n}\" }\n}\n\
             pub fn shows(v: vector<integer>) -> text {\n  acc = \"\";\n  \
             for x in v { acc += show(x); }\n  acc\n}\n",
        ),
        (
            "lib/b.loft",
            "pub fn twice(n: integer) -> integer { n * 2 }\n",
        ),
        (
            "main.loft",
            "use a;\nuse b;\nfn main() {\n  \
             for k in 0..3 { println(\"{a::shows([1, 5, k])} {b::twice(k)}\"); }\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(
        step.answer,
        "small1big5small0 0\nsmall1big5small1 2\nsmall1big5small2 4"
    );
    edit(&dir, "lib/b.loft", "n * 2", "n * 3");
    let step = build(loft, &dir);
    assert!(
        !step.fronts.iter().any(|f| f.ends_with("a.loft")),
        "the edit of `b` ran `a`'s front end again: {:?}",
        step.fronts
    );
    assert_eq!(
        step.answer,
        "small1big5small0 0\nsmall1big5small1 3\nsmall1big5small2 6"
    );
    edit(&dir, "lib/a.loft", "\"big{n}\"", "\"BIG{n}\"");
    let step = build(loft, &dir);
    assert_eq!(
        step.answer,
        "small1BIG5small0 0\nsmall1BIG5small1 3\nsmall1BIG5small2 6"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249's gate — the helpers a function's body has written beside it (its `parallel`
/// arms, its `par` worker, its cold exits, its lazy fetchers) are in that function's unit, so
/// an edit of another file leaves them linked; a second file's helpers, numbered from the same
/// counters in a job of their own, stay apart in theirs.  In the shared unit, which the link
/// step writes again from the bodies it parsed, `a`'s helpers were gone after an edit of `b`.
/// Answers by hand: `sums(6)` is `6 * 2 + 1`; `squares` maps `x * x`, then `x * x + 1` after
/// the edit of `a`; `twice(5)` is 10, then 15; `cubes([2, 3])` is `x * x * x`.
/// @falsified-at: 8c10841320 (its mark_helpers call taken out) — the second build failed to link; on 9cc7774554 `loft_arm0_0` and `loft_parbody1` were missing.
#[test]
fn a_functions_helpers_stay_linked_when_another_file_is_edited() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("helpers");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "fn note(n: integer) { assert(n > 0, \"arm saw {n}\"); }\n\
             pub fn sums(x: integer) -> integer {\n  n = x * 2;\n  \
             parallel { note(n); note(n + 1); }\n  n + 1\n}\n\
             fn sq(x: integer) -> integer { x * x }\n\
             pub fn squares(v: vector<integer>) -> vector<integer> {\n  \
             out: vector<integer> = [];\n  for x in v par(r = sq(x), 2) { out += [r]; }\n  out\n}\n",
        ),
        (
            "lib/b.loft",
            "pub fn twice(n: integer) -> integer { n * 2 }\n",
        ),
        (
            "lib/c.loft",
            "fn cube(x: integer) -> integer { x * x * x }\n\
             fn see(n: integer) { assert(n > 0, \"c arm saw {n}\"); }\n\
             pub fn cubes(v: vector<integer>) -> vector<integer> {\n  \
             out: vector<integer> = [];\n  for x in v par(r = cube(x), 2) { out += [r]; }\n  \
             m = len(v) + 1;\n  parallel { see(m); see(m + 2); }\n  out\n}\n",
        ),
        (
            "main.loft",
            "use a;\nuse b;\nuse c;\nfn main() {\n  \
             println(\"{a::sums(6)} {a::squares([2, 3, 4])} {b::twice(5)} {c::cubes([2, 3])}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "13 [4,9,16] 10 [8,27]");
    edit(&dir, "lib/b.loft", "n * 2", "n * 3");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "13 [4,9,16] 15 [8,27]");
    edit(&dir, "lib/a.loft", "{ x * x }", "{ x * x + 1 }");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "13 [5,10,17] 15 [8,27]");
    let _ = fa::remove_dir_all(&dir);
}

/// A job stores only its own members' units.  The job of `c` places `a` and calls none of its
/// functions, but names `a::W`, whose field defaults are enum values made by functions of their
/// own (`__fill_W__raw`): the job writes a unit for `a` holding those alone, with no placed
/// function in it, and storing it replaced `a`'s own unit, so the link missed `wide`.  Answers
/// by hand: `mk(5)` builds `W { lo: 5 }`, 5 * 10 = 50, then 5 * 11 = 55; `wide` of `lo` 12 and
/// a `Null` `raw` is 12.  `a`'s stored unit is the same text after the edit of `c`.
/// @falsified-at: d668e60a22 (every unit of the job stored) — the edit's link missed `wide`.
#[test]
fn a_job_leaves_a_placed_files_unit_alone() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("job_own_units");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "pub enum Node { Null, Int { pub v: integer } }\n\
             pub struct W { pub lo: integer, pub raw: Node = Null, pub hi: Node = Null }\n\
             pub fn wide(w: W) -> integer { match w.raw { Int { v } => v + w.lo, Null => w.lo } }\n",
        ),
        (
            "lib/c.loft",
            "use a;\npub fn mk(n: integer) -> integer { w: a::W? = null; if n > 3 { w = a::W { lo: n }; } \
             if w { w.lo * 10 } else { n } }\n",
        ),
        (
            "main.loft",
            "use a;\nuse c;\nfn main() {\n  println(\"{c::mk(5)} {a::wide(a::W { lo: 12 })}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "50 12");
    let a_unit = || -> String {
        let units = dir.join(".loft/per-file/main/units");
        let entry = fa::read_dir(&units)
            .expect("units")
            .into_iter()
            .find(|e| fa::file_name(e).is_some_and(|n| n.starts_with("a-")))
            .expect("a's unit");
        fa::read_to_string(units.join(fa::file_name(&entry).unwrap_or_default())).expect("read")
    };
    let before = a_unit();
    edit(&dir, "lib/c.loft", "w.lo * 10", "w.lo * 11");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "55 12");
    assert!(a_unit() == before, "the job of `c` rewrote `a`'s unit");
    let _ = fa::remove_dir_all(&dir);
}

/// A placed file's unit that releases a function value's closure record calls
/// `loft_drop_closure`, which the link unit defines: the seed names it, and the link program
/// keeps it with external linkage though nothing it writes calls it.  The release is written
/// where the program has a closure record with a cascade (a captured value with a drop hook).
/// After an edit of `b`, `a` is placed and the link failed on an undefined symbol.  Answers by
/// hand: `f` keeps 4, 7 and 5 (16), `plain` the odd 1, 7 and 5 (13): 29, with `Res` dropped
/// once; `twice(4)` is 8, then 12.
/// @falsified-at: 88f273530f (the release not kept) — the edit's link named it undefined.
#[test]
fn a_placed_files_closure_release_stays_linked_when_another_file_is_edited() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("closure_release");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "pub struct Res { pub n: integer }\n\
             pub operator drop(self: Res) { println(\"drop {self.n}\"); }\n\
             fn count(f: fn(integer) -> boolean, xs: vector<integer>) -> integer {\n  \
             c = 0;\n  for x in xs { if f(x) { c += x; } }\n  c\n}\n\
             pub fn run(n: integer) -> integer? {\n  base = Res { n: 3 };\n  \
             f = fn(i: integer) -> boolean { i > base.n };\n  \
             plain = fn(i: integer) -> boolean { i % 2 == 1 };\n  xs = [1, 4, 7, n];\n  \
             if count(plain, xs) == 0 {\n    return null;\n  }\n  \
             count(f, xs) + count(plain, xs)\n}\n",
        ),
        (
            "lib/b.loft",
            "pub fn twice(n: integer) -> integer { n * 2 }\n",
        ),
        (
            "main.loft",
            "use a;\nuse b;\nfn main() {\n  r = a::run(5);\n  println(\"{r} {b::twice(4)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "drop 3\n29 8");
    edit(&dir, "lib/b.loft", "n * 2", "n * 3");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "drop 3\n29 12");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A vector a body holds may be of a type the header itself makes, here `Shape?`
/// (`__nullable<Shape>`): its `@vector` line names that type by a mark, and the placing
/// program patches it to the made type before it makes the vector's wrapper.  An unpatched
/// mark panicked in the job that placed the file.  Answers by hand: `total(5)` sums `3 i` for
/// the even `i` below 5 (18), doubled 36, tripled 54.
/// @falsified-at: 6d93f9e352 (its vectors not patched) — the edit's job panicked on a mark.
#[test]
fn a_vector_of_a_made_type_keeps_its_wrapper_when_another_file_is_edited() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("made_type_vectors");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "struct Shape { v: integer, key: text }\n\
             fn shape(i: integer) -> Shape? {\n  \
             if i % 2 == 0 { Shape { v: i * 3, key: \"k{i}\" } } else { null }\n}\n\
             pub fn total(n: integer) -> integer {\n  shapes: vector<Shape?> = [];\n  \
             for i in 0..n { shapes += [shape(i)]; }\n  t = 0;\n  \
             for s in shapes { if s { t += s.v; } }\n  t\n}\n",
        ),
        (
            "lib/b.loft",
            "use a;\npub fn twice(n: integer) -> integer { a::total(n) * 2 }\n",
        ),
        (
            "main.loft",
            "use b;\nfn main() {\n  println(\"{b::twice(5)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "36");
    edit(&dir, "lib/b.loft", "* 2", "* 3");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "54");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A body that travels in its header names the generic instances its parse made: the
/// program that places the file makes each one it lacks from the stub's template and
/// parameter types (`headers::PendingInstance`), as a call would.  An instance's key is its
/// template and bindings, not the file that first made it.  The cases: a standard template at
/// `integer` (`contains`), a library's template (`c::first`) at the file's own struct and at
/// `integer`, one instance named by both members of a `use` cycle (`a`, `d`), and one the main
/// program makes as well.  Answers by hand: `tag(4)` is 3 (the first job) + 2 (the only seen
/// value below 4) + `back(4)`, which is `mark(4)` = 1 * 100 with `m` written, + 1: 106; doubled
/// 212 with `w2`, tripled 318, and with `* 1000` 1006 * 3 = 3018.
/// @falsified-at: 56ee800b80 (a missing instance not marked for the parser) — `a`, `b`, `d` parsed.
#[test]
fn a_travelling_body_keeps_its_instances_placed_when_another_file_is_edited() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("travelling_instances");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/c.loft",
            "pub fn first<T>(v: vector<T>) -> T { v[0] }\n",
        ),
        (
            "lib/a.loft",
            "use c;\nuse d;\npub struct Job { pub n: integer }\n\
             pub fn tag(n: integer, why: &text) -> integer {\n  \
             js: vector<Job> = [Job { n: 3 }, Job { n: 4 }];\n  f = c::first(js);\n  \
             seen: vector<integer> = [2, 5, 7];\n  t = f.n;\n  \
             for i in 0..n { if seen.contains(i) { t += i; } }\n  \
             why += \"{c::first(seen)}\";\n  t + d::back(n)\n}\n",
        ),
        (
            "lib/d.loft",
            "use a;\nuse c;\npub fn mark(n: integer, why: &text) -> integer {\n  \
             seen: vector<integer> = [1, 4];\n  if seen.contains(n) { why += \"m\"; }\n  \
             c::first(seen) * 100\n}\n\
             pub fn back(n: integer) -> integer { w = \"\"; mark(n, w) + len(w) }\n",
        ),
        (
            "lib/b.loft",
            "use a;\npub fn twice(n: integer) -> text { w = \"w\"; r = a::tag(n, w) * 2; \"{r}{w}\" }\n",
        ),
        (
            "main.loft",
            "use b;\nfn main() {\n  v = [9, 8];\n  println(\"{b::twice(4)} {v.contains(8)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "212w2 true");
    edit(&dir, "lib/b.loft", "* 2;", "* 3;");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "318w2 true");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    edit(&dir, "lib/d.loft", "* 100", "* 1000");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "3018w2 true");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A function with a `&text` parameter carries its body in its header (`Data::body_travels`),
/// and that body names the store wrapper (`main_vector<T>`) of each vector it holds.  A job
/// that places the file makes each such wrapper from the header's stub, as it makes a tuple:
/// without that, every job and link step of a file that uses `a` parsed `a` whole, and in a
/// `use` cycle every file that uses those, which made one edited body cost a whole build.
/// Answers by hand: `shapes(4, w)` pops jobs 4, 3, 2, 1, 0 (`t` = 10, five names); `twice`
/// doubles it (20w5), then triples it (30w5); with `t += k.n * 2` it is 60w5.
/// @falsified-at: 9404d48852 (a vector stub not made by the reader) — `a` and `b` were parsed.
#[test]
fn a_travelling_body_keeps_its_vectors_placed_when_another_file_is_edited() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("travelling_vectors");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "pub struct Job { pub kind: integer, pub n: integer }\n\
             pub fn shapes(n: integer, why: &text) -> integer {\n  \
             jobs: vector<Job> = [Job { kind: 1, n: n }];\n  names: vector<text> = [];\n  \
             t = 0;\n  while len(jobs) > 0 {\n    k = jobs[len(jobs) - 1]!;\n    \
             jobs.remove(len(jobs) - 1);\n    names += [\"j{k.n}\"];\n    \
             if k.n > 0 { jobs += [Job { kind: 2, n: k.n - 1 }]; t += k.n; }\n  }\n  \
             why += \"{len(names)}\";\n  t\n}\n",
        ),
        (
            "lib/b.loft",
            "use a;\npub fn twice(n: integer) -> text { w = \"w\"; r = a::shapes(n, w) * 2; \"{r}{w}\" }\n",
        ),
        (
            "main.loft",
            "use b;\nfn main() {\n  println(\"{b::twice(4)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "20w5");
    edit(&dir, "lib/b.loft", "* 2;", "* 3;");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "30w5");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    edit(&dir, "lib/a.loft", "t += k.n;", "t += k.n * 2;");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "60w5");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249's gate — a vector a file's bodies hold keeps its store wrapper (`main_vector<T>`)
/// in a program that places the file: the header lists it (`Header::vectors`) and placing the
/// file makes the wrapper again, so the link unit defines the type number the file's unit
/// names.  No declaration names such a vector, so after an edit of `b` the link unit, written
/// by a program that places `a` and `d`, had no `main_vector<a::P>` and no type table.  The
/// vectors cover a nested one, another file's struct, a tuple with a struct, and a file of a
/// `use` cycle.  Answers by hand: `nested(3)` sums `i + 10 i` for `i` below 3 (33);
/// `others(2)` is 100 + 101; `pairs(3)` sums `k + 7 k` (24); `round(3)` is 14, with
/// `back(n) = 3 + 3 n + round(n - 1)` and `round(n) = back(n - 1) + 1`; `twice(5)` is 10,
/// then 15.  The edit of `b` runs `b`'s front end alone, though `c` has no function.
/// @falsified-at: dc41adcee6 (its wrappers from `vectors` not made) — the second build failed to link.
/// @falsified-at: 19135874cd (its empty unit for `c` not stored) — the edit of `b` ran `c`'s front end.
#[test]
fn a_vector_a_body_holds_keeps_its_wrapper_when_another_file_is_edited() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("body_vectors");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "use c;\nuse d;\npub struct P { pub x: integer }\n\
             pub fn nested(n: integer) -> integer {\n  vv: vector<vector<P>> = [];\n  \
             for i in 0..n { vv += [[P { x: i }, P { x: i * 10 }]]; }\n  t = 0;\n  \
             for row in vv { for p in row { t += p.x; } }\n  t\n}\n\
             pub fn others(n: integer) -> integer {\n  qs: vector<c::Q> = [];\n  \
             for i in 0..n { qs += [c::Q { y: i + 100 }]; }\n  t = 0;\n  \
             for q in qs { t += q.y; }\n  t\n}\n\
             pub fn pairs(n: integer) -> integer {\n  ps: vector<(integer, P)> = [];\n  \
             for i in 0..n { ps += [(i, P { x: i * 7 })]; }\n  t = 0;\n  \
             for (k, p) in ps { t += k + p.x; }\n  t\n}\n\
             pub fn round(n: integer) -> integer { if n <= 0 { 0 } else { d::back(n - 1) + 1 } }\n",
        ),
        (
            "lib/b.loft",
            "pub fn twice(n: integer) -> integer { n * 2 }\n",
        ),
        ("lib/c.loft", "pub struct Q { pub y: integer }\n"),
        (
            "lib/d.loft",
            "use a;\npub struct R { pub z: integer }\n\
             pub fn back(n: integer) -> integer {\n  rs: vector<R> = [];\n  \
             for i in 0..3 { rs += [R { z: i + n }]; }\n  t = 0;\n  \
             for r in rs { t += r.z; }\n  t + a::round(n - 1)\n}\n",
        ),
        (
            "main.loft",
            "use a;\nuse b;\nfn main() {\n  \
             println(\"{a::nested(3)} {a::others(2)} {a::pairs(3)} {a::round(3)} {b::twice(5)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "33 201 24 14 10");
    edit(&dir, "lib/b.loft", "n * 2", "n * 3");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "33 201 24 14 15");
    // `c` declares no function, so the whole build cut it no unit: it is stored empty, and the
    // edit of `b` runs `b`'s front end alone.
    assert!(
        step.fronts.iter().all(|f| f.ends_with("b.loft")),
        "an edit of `b` ran other front ends: {:?}",
        step.fronts
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A generic struct's field default that reads the record travels in its file's header as the
/// template wrote it: each field read deferred to the instance (`Parser::TV_FIELD`), naming the
/// template by its definition number.  The header maps that number to the placing program's,
/// as it maps a call's target, so each instance the program makes binds the read
/// (`bind_instance_code`) in its literals and in its fill function.  `aa`, used first, gives the
/// program other numbers than `tl`'s header has.  Answers by hand: `m` = `n` + 1, so 8 and 10;
/// `bump` = `m` + `n`, 15 and 19; after the edit `n` = 70, `m` = 71, `bump` 141.
/// @falsified-at: 723aa91f49 with the mapping switched off — "__fill_tl__Tally_Mine___m: an
///   integer expected, a Ref found", the read still naming the header's number 0.
#[test]
fn a_placed_generic_structs_default_reads_the_instance_the_program_makes() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed_generic_default");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/aa.loft",
            "pub struct A1 { pub x: integer }\npub struct A2 { pub y: integer }\n\
             pub fn a3(a: A1) -> integer { a.x + 1 }\npub enum A4 { P, Q }\n",
        ),
        (
            "lib/tl.loft",
            "pub struct Tally<T> { pub v: T, pub n: integer, pub m: integer = $.n + 1 }\n",
        ),
        (
            "main.loft",
            "use aa::*;\nuse tl::*;\nstruct Mine { n: integer }\n\
             fn bump<T>(t: Tally<T>) -> integer { t.m + t.n }\nfn main() {\n  \
             b = Tally { v: Mine { n: 2 }, n: 7 };\n  c = Tally { v: 5, n: 9 };\n  \
             println(\"{b.m} {b.v.n} {bump(b)} {c.m} {c.v} {bump(c)} {a3(A1 { x: 1 })}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "8 2 15 10 5 19 2");
    edit(&dir, "main.loft", "n: 7 }", "n: 70 }");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "71 2 141 10 5 19 2");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    let _ = fa::remove_dir_all(&dir);
}

/// An interface's associated type in a placed file keeps its bounds' methods: a generic over
/// the interface calls `ok` and `val` on the `Self.Rows` it gets back.  The header carries the
/// method stubs keyed in the bound holder's spelling; the placed holder is marked as one from
/// its bounds (`place_group`), since the parse that marks it does not run.  `first_val` is a
/// generic of the placed file itself, a type variable bounded the same way.  Answers by hand:
/// base 2 + 3 = 5 → 50; base -9 + 1 = -8 is not ok → -1; `first_val` 2 + 1 = 3 → 30; after the
/// edit 2 + 4 = 6 → 60.
/// @falsified-at: 770d03b174 with the marking switched off — "generic type Src.Rows: field access
///   requires a concrete type".
#[test]
fn a_placed_interfaces_associated_type_keeps_its_bounds_methods() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed_assoc_type");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/ia.loft",
            "pub interface Cur {\n  fn ok(self: Self) -> boolean\n  fn val(self: Self) -> integer\n}\n\
             pub interface Src {\n  type Rows: Cur\n  fn rows(self: Self, n: integer) -> Self.Rows\n}\n\
             pub struct MyCur { pub n: integer }\n\
             pub fn ok(self: MyCur) -> boolean { self.n > 0 }\n\
             pub fn val(self: MyCur) -> integer { self.n * 10 }\n\
             pub struct MySrc { pub base: integer }\n\
             pub fn rows(self: MySrc, n: integer) -> MyCur { MyCur { n: self.base + n } }\n\
             pub fn first_val<S: Src>(s: S) -> integer { s.rows(1).val() }\n",
        ),
        (
            "main.loft",
            "use ia::*;\nfn total<S: Src>(s: S, n: integer) -> integer {\n  r = s.rows(n);\n  \
             if !r.ok() { return -1 }\n  r.val()\n}\nfn main() {\n  \
             println(\"{total(MySrc { base: 2 }, 3)} {total(MySrc { base: -9 }, 1)} \
             {first_val(MySrc { base: 2 })}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "50 -1 30");
    edit(&dir, "main.loft", "base: 2 }, 3)", "base: 2 }, 4)");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "60 -1 30");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A type and a builder a trigger-enabled dependency declares are imported into the file that
/// names them without a `use` (auto-use), when the dependency is placed from its header as when
/// it is parsed.  A parsed dependency makes the file resume from its start and the scan queues
/// the imports on that visit; a placed one resumes nothing, so the imports are queued once it is
/// placed (`Parser::trigger_imports`).  Answers by hand: `bag` keeps each word once, so
/// ["b", "a", "b"] holds 2, and ["c", "b", "a", "c"] after the edit holds 3.
/// @falsified-at: 01371f3dfd with the queue after a placement switched off — "Undefined type Tag —
///   it is in `wl`, which nothing this file imports passes on".
#[test]
fn a_placed_dependencys_auto_used_names_are_imported() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed_auto_use");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("wl/src")).expect("wl dir");
    let files = [
        (
            "loft.toml",
            "[package]\nname = \"au\"\nversion = \"0.1.0\"\n\n[dependencies]\nwl = { path = \"wl\" }\n",
        ),
        (
            "wl/loft.toml",
            "[package]\nname = \"wl\"\nversion = \"0.1.0\"\n\n[triggers]\nenabled = true\nbuilders = [\"bag\"]\n",
        ),
        (
            "wl/src/wl.loft",
            "pub struct Tag { pub key: text }\n\
             pub fn bag(words: vector<text>) -> sorted<Tag[key]> {\n  out: sorted<Tag[key]> = [];\n  \
             for w in words { if !out[w] { out += [Tag { key: w }]; } }\n  out\n}\n",
        ),
        (
            "main.loft",
            "struct Entry { key: text, names: sorted<Tag[key]> }\nfn main() {\n  \
             e = Entry { key: \"k\", names: bag([\"b\", \"a\", \"b\"]) };\n  \
             println(\"{e.key} {len(e.names)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build_from(loft, &dir, "wl");
    assert_eq!(step.answer, "k 2");
    edit(
        &dir,
        "main.loft",
        "[\"b\", \"a\", \"b\"]",
        "[\"c\", \"b\", \"a\", \"c\"]",
    );
    let step = build_from(loft, &dir, "wl");
    assert_eq!(step.answer, "k 3");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A library function whose reach the C refuses — `cooked` calls a native with only a Rust
/// part — is no refusal of a program that does not reach it, parsed or placed: the one-unit
/// build never writes it, and a per-file build leaves it out of the file's unit
/// (`c::emit_per_file`).  A program that reaches it placed is refused in the words of the
/// one-unit build, through the refusal the header carries (`c_refuses`), not by a link that
/// finds no `cooked`.  Answers by hand: twice(21) = 42.
/// @falsified-at: 2d826f8f41 with the unreached roots written — "raw_of: native raw_of" on the
///   first build; 2d826f8f41 with the fact unread — "`cc` rejected the C", the link failing.
#[test]
fn a_placed_function_the_c_refuses_is_refused_only_where_reached() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed_c_refused");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/nl.loft",
            "pub fn twice(x: integer) -> integer { x * 2 }\n\
             fn raw_of(x: integer) -> integer;\n#native \"loft_probe_raw_of\"\n\
             pub fn cooked(x: integer) -> integer { raw_of(x) + 1 }\n",
        ),
        (
            "main.loft",
            "use nl::*;\nfn main() {\n  println(\"t {twice(21)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "t 42");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "t 42");
    assert!(
        step.parsed.is_empty(),
        "files parsed, not placed: {:?}",
        step.parsed
    );
    edit(&dir, "main.loft", "{twice(21)}", "{twice(21)} {cooked(1)}");
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_PER_FILE", "1")
        .env_remove("LOFT_NO_CACHE")
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .arg("--native")
        .arg("--lib")
        .arg("lib")
        .arg("main.loft")
        .output()
        .expect("run loft --native");
    let err = String::from_utf8_lossy(&run.stderr);
    assert_eq!(run.status.code(), Some(2), "refused: {err}");
    assert!(
        err.contains("does not carry this program yet: raw_of: native raw_of")
            && !err.contains("rejected the C"),
        "refused as the one-unit build refuses it: {err}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A lazy driver keeps the buffers its callees take: the runtime calls it on a miss through the
/// one shape every driver has, which hands no buffer (`work_buffer_def_decline`).  A per-file
/// build takes every `pub` function to run again, so `kl::pick` takes a buffer for the vector
/// `keys` answers, and the driver that calls it handed that buffer onward as a hidden parameter
/// of its own.  Answers by hand: key 4 has 4 % 3 + 1 = 2 keys, key 8 has 3: "true 2:4 3:8".
/// @falsified-at: 8448c2e2a5 with the decline switched off — "lazy_fetch: a lazy driver with a
///   hidden parameter".
#[test]
fn a_lazy_driver_keeps_the_buffers_a_placed_callee_takes() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("lazy_driver_buffers");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/kl.loft",
            "pub struct Row { pub n: integer }\n\
             pub fn keys(r: Row) -> vector<text> {\n  out: vector<text> = [];\n  \
             for i in 0..r.n { out += [\"k{i}\"]; }\n  out\n}\n\
             pub struct Pick { pub c: integer, pub k: integer }\n\
             pub fn pick(r: Row, k: integer) -> Pick {\n  q: Pick = Pick { };\n  cs = keys(r);\n  \
             if len(cs) == 0 { q.k = -1; return q }\n  q.c = len(cs);\n  q.k = k;\n  return q;\n}\n",
        ),
        (
            "main.loft",
            "use kl::*;\nstruct LzP { id: integer, nm: text }\n\
             struct LzW { people: hash<LzP[id]> = [] }\n\
             fn lazy_fetch(coll: hash<LzP[id]>, source: text, key_int: integer, key_text: text) -> integer {\n  \
             p = pick(Row { n: key_int % 3 + 1 }, key_int);\n  \
             coll += [LzP { id: key_int, nm: \"{p.c}:{p.k}{key_text}\" }];\n  1\n}\n\
             fn main() {\n  w = LzW { };\n  \
             ok = store_bind_lazy(w.people, \"postgres://localhost/loft\");\n  \
             a = w.people[4];\n  b = w.people[8];\n  \
             println(\"{ok} {a.nm ?? \"-\"} {b.nm ?? \"-\"}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "true 2:4 3:8");
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249's gate — a body-only edit rebuilds its own file and no user: the file's `@api`
/// holds what a caller compiles against, so a fact no caller can read must not move it.  `f`
/// starts handing its `integer` parameter on to `helper`; the walk of what a call writes stops
/// six calls down and answers "may", which the header carried for the integer as
/// `vector_writes 0:6` (`@FR-N-Shape`: a scalar holds no vector).  Answers by hand: `user(3)`
/// is `(3 + 1) * 2` = 8, then `(3 * 10 + 1) * 2` = 62.
/// @falsified-at: 838d443de2 with the scalar test switched off — the front ends after the edit
///   were `["lib/h.loft", "lib/u.loft"]`.
#[test]
fn a_body_handing_a_scalar_on_leaves_its_users_alone() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("scalar_handed_on");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/h.loft",
            "pub fn helper(x: integer) -> integer { x * 10 }\n\
             pub fn f(x: integer) -> integer { x + 1 }\n",
        ),
        (
            "lib/u.loft",
            "use h;\npub fn user(n: integer) -> integer { h::f(n) * 2 }\n",
        ),
        (
            "main.loft",
            "use u;\nfn main() { println(\"{u::user(3)}\"); }\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "8");
    edit(&dir, "lib/h.loft", "{ x + 1 }", "{ helper(x) + 1 }");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "62");
    assert_eq!(
        step.fronts,
        ["lib/h.loft"],
        "the front ends after a body edit"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249's gate — a vector constant's initialiser numbers its temporaries in a frame of its
/// own: in the whole build `o`'s constant is parsed before `k`'s, while `k` built alone (after
/// an edit of one of its bodies) is the first, and both must write the same `@api`.  A use
/// reads the prebuilt value (`@FR-H-ConstRecord`), never those numbers, so the edit must not
/// rebuild `k`'s user `u`.  Answers by hand: `OV[0] + user(1)` is `5 + (1 + 30) * 2` = 67,
/// then `5 + (1 + 40) * 2` = 87.
/// @falsified-at: efc35ad3c3 with the constant's own frame switched off — the front ends after
///   the edit were `["lib/k.loft", "lib/u.loft"]`.
#[test]
fn a_constants_temporaries_leave_its_users_alone() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("constant_temporaries");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        ("lib/o.loft", "pub const OV = [5, 6, 7];\n"),
        (
            "lib/k.loft",
            "pub const KV = [30, 40];\npub fn kf(x: integer) -> integer { x + KV[0] }\n",
        ),
        (
            "lib/u.loft",
            "use k;\npub fn user(n: integer) -> integer { k::kf(n) * 2 }\n",
        ),
        (
            "main.loft",
            "use o;\nuse u;\nfn main() { println(\"{o::OV[0] + u::user(1)}\"); }\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "67");
    edit(&dir, "lib/k.loft", "x + KV[0]", "x + KV[1]");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "87");
    assert_eq!(
        step.fronts,
        ["lib/k.loft"],
        "the front ends after a body edit"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249's gate — a file inside a package is keyed `pk::h` (`manifest::package_key`) and its
/// header file is `pk.h.hdr`: a job keeps the header of each of its own files under that name,
/// so the next build places `h` and does not run its front end again, nor its users'.  Answers
/// by hand: `user(3)` is `(3 + 1) * 2` = 8, then `(3 + 2) * 2` = 10.
/// @falsified-at: 3b8054e0dd with the keep step comparing the key itself — the front ends after the
///   edit were `["lib/pk/src/h.loft", "lib/pk/src/u.loft"]`.
#[test]
fn a_package_files_job_keeps_its_header() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("package_header_kept");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib/pk/src")).expect("lib dir");
    let files = [
        (
            "lib/pk/loft.toml",
            "[package]\nname = \"pk\"\nversion = \"0.1.0\"\n",
        ),
        ("lib/pk/src/pk.loft", "pub fn hello() -> integer { 1 }\n"),
        (
            "lib/pk/src/h.loft",
            "pub fn f(x: integer) -> integer { x + 1 }\n",
        ),
        (
            "lib/pk/src/u.loft",
            "use h;\npub fn user(n: integer) -> integer { h::f(n) * 2 }\n",
        ),
        (
            "main.loft",
            "use u;\nfn main() {\n  println(\"{u::user(3)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build_from(loft, &dir, "lib/pk/src");
    assert_eq!(step.answer, "8");
    edit(&dir, "lib/pk/src/h.loft", "x + 1", "x + 2");
    let step = build_from(loft, &dir, "lib/pk/src");
    assert_eq!(step.answer, "10");
    assert_eq!(
        step.fronts,
        ["lib/pk/src/h.loft"],
        "the front ends after a body edit"
    );
    let step = build_from(loft, &dir, "lib/pk/src");
    assert_eq!(step.answer, "10");
    assert!(
        step.fronts.is_empty(),
        "the front ends of a build after it: {:?}",
        step.fronts
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249 B18 step 1 — a header names what each of its functions calls, by key, in the order
/// its body first calls them: the edges a placed function keeps in the call graph
/// (`work_buffer::static_calls`).  Operators have no body and are left out.  Answers by hand:
/// `user(3)` is `g(3) + f(3)` = `(3 + 1) * 3 + (3 + 1)` = 16.
/// @falsified-at: 026f06039d with the `@calls` lines left unwritten — `u`'s calls read `[]`.
#[test]
fn a_header_names_what_its_functions_call() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("header_calls");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/h.loft",
            "pub fn f(x: integer) -> integer { x + 1 }\npub fn g(x: integer) -> integer { f(x) * 3 }\n",
        ),
        (
            "lib/u.loft",
            "use h;\npub fn user(n: integer) -> integer { h::g(n) + h::f(n) }\n",
        ),
        (
            "main.loft",
            "use u;\nfn main() {\n  println(\"{u::user(3)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "16");
    let keys = |file: &str| {
        fa::read_to_string(dir.join(".loft/per-file/main/hdr").join(file))
            .unwrap_or_else(|e| panic!("read {file}: {e}"))
    };
    let calls = |text: &str| -> Vec<String> {
        text.lines()
            .filter_map(|l| l.strip_prefix("@calls "))
            .map(str::to_string)
            .collect()
    };
    assert_eq!(calls(&keys("u.hdr.keys")), ["0 u::n_user h::n_g h::n_f"]);
    assert_eq!(calls(&keys("h.hdr.keys")), ["1 h::n_g h::n_f"]);
    let _ = fa::remove_dir_all(&dir);
}

/// The units the per-file build of `dir`'s program stores, by file name.
fn stored_units(dir: &Path) -> std::collections::BTreeMap<String, String> {
    let units = dir.join(".loft/per-file/main/units");
    fa::read_dir(&units)
        .expect("the units directory")
        .iter()
        .filter_map(fa::file_name)
        .map(|name| {
            let text = fa::read_to_string(units.join(&name)).expect("read a unit");
            (name, text)
        })
        .collect()
}

/// Edit `file` of the program in `dir`, build it per file, and check the units it stores
/// against a build of the edited sources from nothing: what an edit ran again must be what
/// the program's own files give.  The build's trace, and its answer, are returned.
fn edit_and_compare_cuts(loft: &str, dir: &Path, file: &str, from: &str, to: &str) -> Step {
    edit(dir, file, from, to);
    let step = build(loft, dir);
    let after_edit = stored_units(dir);
    let _ = fa::remove_dir_all(dir.join(".loft"));
    let fresh = build(loft, dir);
    assert_eq!(
        fresh.answer, step.answer,
        "a fresh build answers as the edited one"
    );
    for (name, text) in &stored_units(dir) {
        let kept = after_edit.get(name).map_or("", String::as_str);
        let first = text
            .lines()
            .zip(kept.lines())
            .position(|(a, b)| a != b)
            .map(|i| text.lines().nth(i).unwrap_or_default().to_string());
        assert!(
            kept == text,
            "`{name}` stored after the edit differs from a fresh build's, first at {first:?}"
        );
    }
    step
}

/// @PLN249 B18 — a body edit of one member of a `use` cycle runs that member's front end
/// alone, the cycle's other files placed from their headers, when no cycle of calls joins it
/// to another file.  `a` and `d` use each other; `a::tag` calls `d::back`, and nothing of `d`
/// calls into `a`.  `twice(4)`: `tag(4, "w")` is 3 + 2 (the `seen` index below 4) plus
/// `back(4)` = `mark(4, "")` (1 × 1000, `why` gets "m") + 1 = 1006, tripled 3018, `why` "w2".
/// The edit adds 7 to `back`: 3039.  The unit `d` stores is the one a fresh build cuts.
/// @falsified-at 68ff346dfa with the lone plan off (`LOFT_NO_LONE_MEMBER=1`) — the edit ran
/// `a` and `d` together, not `d` alone.
#[test]
fn a_member_whose_calls_stay_in_its_file_is_built_alone() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("lone_member");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/c.loft",
            "pub fn first<T>(v: vector<T>) -> T { v[0] }\n",
        ),
        (
            "lib/a.loft",
            "use c;\nuse d;\npub fn tag(n: integer, why: &text) -> integer {\n  t = 3;\n  seen: vector<integer> = [2, 5, 7];\n  for i in 0..n { if seen.contains(i) { t += i; } }\n  why += \"{c::first(seen)}\";\n  t + d::back(n)\n}\n",
        ),
        (
            "lib/d.loft",
            "use a;\nuse c;\npub fn mark(n: integer, why: &text) -> integer {\n  seen: vector<integer> = [1, 4];\n  if seen.contains(n) { why += \"m\"; }\n  c::first(seen) * 1000\n}\npub fn back(n: integer) -> integer { w = \"\"; mark(n, w) + len(w) }\n",
        ),
        (
            "lib/b.loft",
            "use a;\npub fn twice(n: integer) -> text { w = \"w\"; r = a::tag(n, w) * 3; \"{r}{w}\" }\n",
        ),
        (
            "main.loft",
            "use b;\nfn main() {\n  println(\"{b::twice(4)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "3018w2");
    let step = edit_and_compare_cuts(
        loft,
        &dir,
        "lib/d.loft",
        "mark(n, w) + len(w) }",
        "mark(n, w) + len(w) + 7 }",
    );
    assert_eq!(step.answer, "3039w2");
    assert_eq!(step.alone, ["lib/d.loft"]);
    assert_eq!(step.fronts, ["lib/d.loft"]);
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249 B18 — a member built alone whose partner it names, and that names it back: the
/// partner is placed at the member's `use` of it, before the member declared what the
/// partner's header names, and each such reference is bound when the member's header sweep
/// ends (`headers::bind_late`).  Three shapes, `d` edited each time, `d`'s unit held against
/// a fresh build's:
/// - the member names the partner's type: `tag(4)` is `back(Job { n: 4 })`, 40, plus 1 — 41;
///   `back` multiplying by 100 makes it 401;
/// - the partner's body travels (a written `&text` parameter) and calls the member: `tag(4,
///   "x")` writes "xt" and adds its length to 40 — 42, then 402;
/// - the partner's signature names the member's type: `show(make(4))` is 40 + 1 — 41, then 401;
/// - the partner takes a vector of the member's type, whose wrapper waits for the binding:
///   `tag(4)` totals `[Job { n: 4 }]` as 40 + 1 — 41; a second job of 1 makes it 51;
/// - the partner's body names the member's function (`a::def`'s local `state`), so the whole
///   program walks `d::state`, `shape` and `def` as one group, `state` first, and mints the
///   buffer `state` hands `shape` on the second pass, after `tail`: the job walks `def` from its
///   header (`@mentions`).  "x expected=ref(q1)?end19"; the line "xy" makes it end20;
/// - the partner's `with_deps` answers through its ret buffer, whose attribute the returned
///   local `w` names: the whole program reads its delivery off the body and hands it `frame`
///   as a work buffer, the job reads it from the header (`@returns`).  `renum` multiplies the
///   positive deps of `[1, 0, 2]` by 10, then by 100;
/// - the member's own bodies need no type descriptor while the partner's do (`a::total` frees
///   the vector of `PlaceStep`s it walks): the job's program has no table rows, and its unit
///   still declares `loft_types` as the array the whole program's shared unit defines.  `total(3)`
///   is 1 + 6 × (0 + 1 + 2) — 19, then 20.
///
/// @falsified-at 6650336cd0 two ways: `bind_late` binding nothing — the third shape's lone job
/// failed and the group ran; the parsed-file rule kept for a lone job — the job parsed `a`
/// ("uses d, which this program parses").  At fa8d81651e with the late vector elements made at
/// placement — `lone_vector`'s job stopped on an index out of bounds and the group ran.  At
/// ae7c220c94 with the placed functions left out of the walk — `lone_walk`'s unit minted
/// `state`'s `__work_c1` before `tail`.  At e097cfd06b with `heap_return_delivery` reading
/// a placed function's attributes — `lone_delivery`'s job kept `frame` a local, its `@api`
/// moved, the group ran, and `a`'s stored unit differed from a fresh build's.
#[test]
fn a_member_and_its_partner_naming_each_other_are_built_alone() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let cases = [
        (
            "lone_type",
            "use d;\npub struct Job { pub n: integer }\npub fn tag(n: integer) -> integer { d::back(Job { n: n }) + 1 }\n",
            "use a;\npub fn back(j: a::Job) -> integer { j.n * 10 }\n",
            "use a;\nfn main() {\n  println(\"{a::tag(4)}\");\n}\n",
            ("41", "j.n * 10", "j.n * 100", "401"),
        ),
        (
            "lone_travel",
            "use d;\npub struct Job { pub n: integer }\npub fn tag(n: integer, why: &text) -> integer { why += \"t\"; d::back(Job { n: n }) + len(why) }\n",
            "use a;\npub fn back(j: a::Job) -> integer { j.n * 10 }\n",
            "use a;\nfn main() {\n  w = \"x\";\n  println(\"{a::tag(4, w)} {w}\");\n}\n",
            ("42 xt", "j.n * 10", "j.n * 100", "402 xt"),
        ),
        (
            "lone_back_type",
            "use d;\npub fn show(t: d::Thing) -> integer { t.v + 1 }\npub fn tag(n: integer) -> integer { show(d::make(n)) }\n",
            "use a;\npub struct Thing { pub v: integer }\npub fn make(n: integer) -> Thing { Thing { v: n * 10 } }\n",
            "use a;\nfn main() {\n  println(\"{a::tag(4)}\");\n}\n",
            ("41", "n * 10", "n * 100", "401"),
        ),
        (
            "lone_vector",
            "use d;\npub fn total(v: vector<d::Job>) -> integer {\n  t = 0;\n  for j in v { t += j.n * 10; }\n  t + 1\n}\n",
            "use a;\npub struct Job { pub n: integer }\npub fn tag(n: integer) -> integer { a::total([Job { n: n }]) }\n",
            "use d;\nfn main() {\n  println(\"{d::tag(4)}\");\n}\n",
            ("41", "[Job { n: n }]", "[Job { n: n }, Job { n: 1 }]", "51"),
        ),
        (
            "lone_walk",
            "use d;\npub struct Env { pub names: vector<text> }\npub fn def(e: Env, n: integer) -> text {\n  state = n + 1;\n  \"{e.names[n]}{state}\"\n}\n",
            "use a;\npub enum Ty { Lit, Opt { pub inner: integer }, Ref { pub n: integer }, Re { pub k: integer } }\npub fn state(e: a::Env, t: Ty, show: boolean) {\n  line = \"x\";\n  if show {\n    line += \" expected={shape(e, t)}\";\n  }\n  tail = \"end{len(line)}\";\n  line += tail;\n  println(line);\n}\nfn shape(e: a::Env, t: Ty) -> text {\n  match t {\n    Lit => \"lit\",\n    Opt { inner } => \"{shape(e, Ty::Ref { n: inner })}?\",\n    Ref { n } => \"ref({a::def(e, n)})\",\n    Re { k } => shape(e, Ty::Ref { n: k }),\n  }\n}\n",
            "use d;\nuse a;\nfn main() {\n  d::state(a::Env { names: [\"q\"] }, d::Ty::Opt { inner: 0 }, true);\n}\n",
            (
                "x expected=ref(q1)?end19",
                "line = \"x\"",
                "line = \"xy\"",
                "xy expected=ref(q1)?end20",
            ),
        ),
        (
            "lone_delivery",
            "use d;\npub enum T { Txt { pub dep: vector<integer> }, Opt { pub inner: T }, Num }\npub fn depend(t: T) -> vector<integer> {\n  match t { Txt { dep } => dep, Opt { inner } => depend(inner), _ => [] }\n}\npub fn optional(t: T) -> T {\n  if t is Opt || t is Num {\n    return t;\n  }\n  T::Opt { inner: t }\n}\nfn peeled(t: T) -> T { match t { Opt { inner } => inner, _ => t } }\npub fn with_deps(t: T, deps: vector<integer>) -> T {\n  if t is Opt {\n    w = with_deps(peeled(t), deps);\n    return optional(w);\n  }\n  d: vector<integer> = [for x in deps { x }];\n  match t {\n    Txt => T::Txt { dep: d },\n    _ => t\n  }\n}\npub fn mark(m: d::Mark) -> integer { m.v }\n",
            "use a;\npub struct Mark { pub v: integer }\npub fn renum(tp: a::T, bufs: vector<integer>) -> a::T? {\n  raw = a::depend(tp);\n  hit = false;\n  frame: vector<integer> = [];\n  for r in raw {\n    if r > 0 && len(bufs) > 0 {\n      hit = true;\n      frame += [r * 10];\n    } else {\n      frame += [r];\n    }\n  }\n  if !hit {\n    return null;\n  }\n  a::with_deps(tp, frame)\n}\n",
            "use d;\nuse a;\nfn main() {\n  r = d::renum(a::T::Opt { inner: a::T::Txt { dep: [1, 0, 2] } }, [5]);\n  println(\"{a::depend(r!)} {a::mark(d::Mark { v: 3 })}\");\n}\n",
            (
                "[10,0,20] 3",
                "frame += [r * 10];",
                "frame += [r * 100];",
                "[100,0,200] 3",
            ),
        ),
        (
            "lone_types",
            "use d;\npub struct PlaceStep { pub kind: integer, pub struct_tp: integer, pub offset: integer }\npub fn total(n: integer) -> integer {\n  t = d::tag();\n  for s in d::steps(n) { t += s.kind + s.struct_tp + s.offset; }\n  t\n}\n",
            "use a;\npub fn steps(n: integer) -> vector<a::PlaceStep> {\n  out: vector<a::PlaceStep> = [];\n  for i in 0..n { out += [a::PlaceStep { kind: i, struct_tp: i * 2, offset: i * 3 }]; }\n  out\n}\npub fn tag() -> integer { 1 }\n",
            "use a;\nuse d;\nfn main() {\n  println(\"{a::total(3)} {len(d::steps(2))}\");\n}\n",
            ("19 2", "integer { 1 }", "integer { 2 }", "20 2"),
        ),
    ];
    for (name, a, d, main, (first, from, to, second)) in cases {
        let dir = scratch(name);
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(dir.join("lib")).expect("lib dir");
        for (file, text) in [("lib/a.loft", a), ("lib/d.loft", d), ("main.loft", main)] {
            fa::write(dir.join(file), text).expect("write a source");
        }
        assert_eq!(build(loft, &dir).answer, first, "{name}");
        let step = edit_and_compare_cuts(loft, &dir, "lib/d.loft", from, to);
        assert_eq!(step.answer, second, "{name}");
        assert_eq!(step.alone, ["lib/d.loft"], "{name}");
        assert_eq!(
            step.fronts,
            ["lib/d.loft"],
            "{name}: built alone, nothing after"
        );
        // The partner is placed, not parsed: the job read only its member.
        assert!(
            step.job_parsed.is_empty(),
            "{name}: the job parsed {:?}",
            step.job_parsed
        );
        let _ = fa::remove_dir_all(&dir);
    }
}

/// @PLN249 B18 — a member built alone sees a partner's function as the whole program does where
/// the whole program reads that function's body later in the same walk.  In each case a
/// function of `d` names one of `a` (a local or a field called after it), so the two are one
/// group of the walk, read in source order, `a` before `d`; `a` is edited, and its unit is
/// held against a fresh build's.
/// - the signature: `d::label` takes a hidden `&text` buffer its body adds, which the whole
///   program's first pass over `caller` has not seen, so it mints the buffer on the second
///   pass, after `b`; the job hands the declared parameters (`@declared`,
///   `Parser::walks_later`).  "__ref_3" is at 0: `[2,0] 2`;
/// - the body: whether `a::backings` may hand its field `out.recs` to `d::confined` as the
///   buffer is asked of `confined`'s body, which the whole program's second pass has not read
///   yet: it declines, and so does the job, whose header says the body fills (`Parser::row_of`
///   answers late for it).  `[30,40]`, and `m` from 6 to 9;
/// - the header's answer: `confined` ends in a call of `settle`, whose in-place local `scratch`
///   becomes a work buffer appended to that call after the second pass.  The whole program asks
///   `confined` before, the header after: the chained call's buffer is the argument in
///   `settle`'s return-buffer slot either way, not the last one.  The same answers.
///
/// @falsified-at 7cd5ec5aec with `walks_later` answering false — `lone_later`'s stored unit
/// minted `__work_c1` as `v9`, where the fresh build has `b`.  At 732d6fa529 two ways, each
/// making `lone_late_body`'s `@api` move and the group run: `row_of` answering final for a
/// placed function read later, and `buffer_exits` asking every body.  At f4461ec2fc with the
/// chained call's buffer taken as its last argument — `lone_chain_buffer`'s stored unit of `a`
/// differed from a fresh build's.
#[test]
fn a_member_built_alone_sees_a_partner_read_later_as_declared() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let cases = [
        (
            "lone_later",
            "use d;\npub fn caller(v: d::Vs, args: vector<integer>) -> vector<integer> {\n  a = [1];\n  buf = -1;\n  for w in args { if starts_with(d::label(v, w), \"__ref_\") { buf = w; } }\n  b = [2];\n  if buf < 0 { return a; }\n  b += [buf];\n  b\n}\n",
            "use a;\npub struct V { pub made: boolean, pub name: text }\npub struct Vs { pub vars: vector<V> }\npub fn label(v: Vs, nr: integer) -> text {\n  caller = v.vars[nr];\n  if caller == null || !caller.made { \"\" } else { caller.name }\n}\npub fn extra() -> integer { 2 }\n",
            "use d;\nuse a;\nfn main() {\n  v = d::Vs { vars: [d::V { made: true, name: \"__ref_3\" }, d::V { made: false, name: \"q\" }] };\n  println(\"{a::caller(v, [0, 1])} {d::extra()}\");\n}\n",
            ("[2,0] 2", "a = [1];", "a = [7];", "[2,0] 2"),
        ),
        (
            "lone_late_body",
            "use d;\npub struct Out { pub n: integer, pub recs: vector<integer>, pub m: integer }\npub fn backings(k: integer) -> Out {\n  out = Out { n: k, recs: [], m: k * 2 };\n  out.recs = d::confined(k);\n  out\n}\n",
            "use a;\npub struct W { pub seen: vector<integer>, pub backings: integer }\npub fn confined(k: integer) -> vector<integer> {\n  if k < 0 {\n    return [];\n  }\n  w = W { seen: [k, k + 1], backings: k };\n  settle(w)\n}\nfn settle(w: W) -> vector<integer> {\n  [for x in w.seen { x * 10 }]\n}\npub fn extra() -> integer { 2 }\n",
            "use d;\nuse a;\nfn main() {\n  o = a::backings(3);\n  println(\"{o.n} {o.recs} {o.m} {d::extra()}\");\n}\n",
            ("3 [30,40] 6 2", "m: k * 2", "m: k * 3", "3 [30,40] 9 2"),
        ),
        (
            "lone_chain_buffer",
            "use d;\npub struct Out { pub n: integer, pub recs: vector<integer>, pub m: integer }\npub fn backings(k: integer) -> Out {\n  out = Out { n: k, recs: [], m: k * 2 };\n  out.recs = d::confined(k);\n  out\n}\n",
            "use a;\npub struct W { pub seen: vector<integer>, pub grow: vector<integer> }\nfn conf(w: W) -> vector<integer> {\n  [for x in w.seen { x * 10 }]\n}\nfn settle(w: W) -> vector<integer> {\n  scratch: vector<integer> = [];\n  for x in w.seen { scratch += [x]; }\n  if len(scratch) > 5 {\n    return [];\n  }\n  loop_out: vector<integer> = [];\n  while true {\n    out = conf(w);\n    grew = false;\n    if len(w.grow) < 2 {\n      w.grow += [len(out)];\n      grew = true;\n    }\n    if !grew {\n      loop_out = out;\n      break;\n    }\n  }\n  loop_out\n}\npub fn confined(k: integer) -> vector<integer> {\n  if k < 0 {\n    return [];\n  }\n  w = W { seen: [k, k + 1], grow: [] };\n  settle(w)\n}\npub fn extra() -> integer { 2 }\n",
            "use d;\nuse a;\nfn main() {\n  o = a::backings(3);\n  println(\"{o.n} {o.recs} {o.m} {d::extra()}\");\n}\n",
            ("3 [30,40] 6 2", "m: k * 2", "m: k * 3", "3 [30,40] 9 2"),
        ),
    ];
    for (name, a, d, main, (first, from, to, second)) in cases {
        let dir = scratch(name);
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(dir.join("lib")).expect("lib dir");
        for (file, text) in [("lib/a.loft", a), ("lib/d.loft", d), ("main.loft", main)] {
            fa::write(dir.join(file), text).expect("write a source");
        }
        assert_eq!(build(loft, &dir).answer, first, "{name}");
        let step = edit_and_compare_cuts(loft, &dir, "lib/a.loft", from, to);
        assert_eq!(step.answer, second, "{name}");
        assert_eq!(step.alone, ["lib/a.loft"], "{name}");
        assert_eq!(
            step.fronts,
            ["lib/a.loft"],
            "{name}: built alone, nothing after"
        );
        let _ = fa::remove_dir_all(&dir);
    }
}

/// @PLN249 B18 — a member a cycle of calls joins to another file's is built with its group:
/// the other file's header facts are one fixpoint with the member's old bodies.  `p` and `q` use
/// each other; `p::ping` calls `q::pong`.  `ping(5)` reaches `pong(4)`, which pushes 4 and
/// returns 1 + `seed()`, 3.  The edit has `pong` call `ping(n - 1)` instead, a cycle the headers
/// do not show: `q` is tried alone, refused, and the group runs — `ping(5)` now pushes 4, 2 and
/// 0 and returns the length, 3.  The next edit, adding 10 to that (13), is in a cycle the
/// headers show, and the group runs at once.  Every unit is the one a fresh build cuts.
/// @falsified-at 0615b06f83 two ways: `refuse_lone_cycles` returning at once — `q` built alone,
/// `p`'s unit kept `ping` LOFT_HOT_INLINE where a fresh build, `ping` now in a cycle, has it
/// `static inline`; `in_call_cycles` answering nothing — the last edit tried `p` alone.
#[test]
fn a_member_in_a_cycle_of_calls_across_files_is_built_with_its_group() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("lone_refused");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/p.loft",
            "use q;\npub fn ping(n: integer, acc: &vector<integer>) -> integer {\n  if n <= 0 { return len(acc); }\n  q::pong(n - 1, acc)\n}\npub fn seed() -> integer { 2 }\n",
        ),
        (
            "lib/q.loft",
            "use p;\npub fn pong(n: integer, acc: &vector<integer>) -> integer {\n  acc += [n];\n  len(acc) + p::seed()\n}\n",
        ),
        (
            "main.loft",
            "use p;\nfn main() {\n  v: vector<integer> = [];\n  println(\"{p::ping(5, v)} {v}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "3 [4]");
    let step = edit_and_compare_cuts(
        loft,
        &dir,
        "lib/q.loft",
        "len(acc) + p::seed()",
        "p::ping(n - 1, acc)",
    );
    assert_eq!(step.answer, "3 [4,2,0]");
    assert_eq!(step.alone, ["lib/q.loft"]);
    assert_eq!(step.fronts, ["lib/q.loft", "lib/p.loft", "lib/q.loft"]);
    let step = edit_and_compare_cuts(
        loft,
        &dir,
        "lib/p.loft",
        "return len(acc);",
        "return len(acc) + 10;",
    );
    assert_eq!(step.answer, "13 [4,2,0]");
    assert!(
        step.alone.is_empty(),
        "the headers show the cycle: {:?}",
        step.alone
    );
    assert_eq!(step.fronts, ["lib/p.loft", "lib/q.loft"]);
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249 — a group job reads each file under one name.  The job binds its members by their
/// absolute paths (`LOFT_UNIT_USE`) and `d`'s `use a` finds `a` from the project as
/// `lib/a.loft`: read under both, `a`'s bodies stood in another file than its declarations, so
/// `depend`'s call of itself waited for pass 2 as a call of another file's function does and
/// numbered its buffer after `_vec_1`, where the whole program numbers it before.  `d` gains a
/// function (its `@api` moves, the group runs); `total` sums `[1, 0, 2]`, 3.
///
/// @falsified-at 7b7f94c966 with `switch_to_dep` reading a file under the name its `use`
/// spelled — `a`'s stored unit numbered `depend`'s `_vec_1` 5 where a fresh build has 6.
#[test]
fn a_group_job_reads_each_file_under_one_name() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("one_name");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "use d;\npub enum T { Txt { pub dep: vector<integer> }, Opt { pub inner: T }, Num }\npub fn depend(t: T) -> vector<integer> {\n  match t { Txt { dep } => dep, Opt { inner } => depend(inner), _ => [] }\n}\npub fn mark(m: d::Mark) -> integer { m.v }\n",
        ),
        (
            "lib/d.loft",
            "use a;\npub struct Mark { pub v: integer }\npub fn total(tp: a::T) -> integer {\n  t = 0;\n  for r in a::depend(tp) { t += r; }\n  t\n}\npub fn extra() -> integer { 2 }\n",
        ),
        (
            "main.loft",
            "use d;\nuse a;\nfn main() {\n  println(\"{d::total(a::T::Opt { inner: a::T::Txt { dep: [1, 0, 2] } })} {a::mark(d::Mark { v: 3 })}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "3 3");
    let step = edit_and_compare_cuts(
        loft,
        &dir,
        "lib/d.loft",
        "pub fn extra() -> integer { 2 }",
        "pub fn extra() -> integer { 2 }\npub fn more() -> integer { 4 }",
    );
    assert_eq!(step.answer, "3 3");
    assert!(
        step.fronts.iter().any(|f| f == "lib/a.loft"),
        "the group ran: {:?}",
        step.fronts
    );
    let _ = fa::remove_dir_all(&dir);
}
