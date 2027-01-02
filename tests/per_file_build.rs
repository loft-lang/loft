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

/// `@FR-F-Order` (@PLN249) — a header is placed with its file's stored unit, also the header of a
/// file a job parsed from source because the build held none.  A build that stops on `q`'s
/// parse error leaves no header for `p` or `q`; the next build finds only `p` (the program's
/// `use`) and runs its job, which parses `q` from source and leaves `q`'s header.  That job's
/// unit of `q` is stored with it: kept apart, the link placed `q` from the new header and took
/// the unit the first build stored, so the program answered as before the edit.  By hand:
/// `acc` holds 4 items, `ys` is `[3, 2]`, so `g(3)` is 9 and `f(3)` 10; the edit adds 100.
/// Only a use cycle loses both headers: its files build as one job, and a stopped job leaves
/// none of its members' headers.
/// @falsified-at 1db1260bce with the parsed file's header moved without its unit: the second
/// build answers 10.
#[test]
fn a_header_a_job_leaves_for_a_file_it_parsed_comes_with_that_files_unit() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("used-unit");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/p.loft",
            "use q;\npub struct R {\n  pub n: integer,\n  pub s: text\n}\n\
             pub fn mk(n: integer) -> R {\n  R { n: n, s: \"p{n}\" }\n}\n\
             pub fn f(n: integer) -> integer {\n  q::g(n) + 1\n}\n",
        ),
        (
            "lib/q.loft",
            "use p;\npub fn g(n: integer) -> integer {\n  acc = [for i in 0..n { i }];\n  \
             x = p::mk(n);\n  ys = [x.n, len(x.s)];\n  z = p::mk(n + 1);\n  acc += [z.n];\n  \
             len(acc) + ys[0]! + ys[1]!\n}\n",
        ),
        (
            "main.loft",
            "use p;\n\nfn main() {\n  println(\"{p::f(3)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "10");
    edit(&dir, "lib/q.loft", "ys[1]!\n", "ys[1]! +\n");
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_PER_FILE", "1")
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .args(["--native", "--lib", "lib", "main.loft"])
        .output()
        .expect("run loft --native");
    assert!(!run.status.success(), "the broken edit is refused");
    edit(&dir, "lib/q.loft", "ys[1]! +\n", "ys[1]! + 100\n");
    assert_eq!(build(loft, &dir).answer, "110");
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-ValueRecord`'s pointer clause across files: a tuple of three or more scalars that a
/// function only reads goes to it by pointer, and a caller in another file, which holds the
/// function's header and no body, writes its argument and the prototype as the function's own
/// unit declares it (the header's `tuple_reads` fact).  `quad` reads both tuples, `bump` writes
/// its own (by value: the caller's `t.0` stays 1.5), `pair` has two members and `named` a text
/// member (both by value).  By hand: `[0.5, 1.5+10, 2+20, 3+3+7]`; `1.5+4+5` is 10.5; `bump`
/// answers `101.5+4+5`; `3*1.5` is 4.5; `n:3.5`.  The edit makes `span` write its tuple: it
/// then takes it by value, and the program's file is compiled again with it.
/// @falsified-at 2e36e67a7 the placed prototype taking every tuple by value: the second build's
/// C is rejected (`incompatible type for argument 3 of n_quad`).
#[test]
fn a_tuple_a_placed_function_reads_goes_by_pointer() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("tuple-reads");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/geo.loft",
            "pub fn quad(acc: vector<float>, a: (float, float, float), b: (float, float, float), n: integer) {\n  \
             acc += [a.0 + b.0, a.1 + b.1, a.2 + b.2 + n as float];\n}\n\n\
             pub fn span(a: (float, float, float)) -> float {\n  a.0 + a.1 + a.2\n}\n\n\
             pub fn bump(a: (float, float, float), k: float) -> float {\n  a.0 = a.0 + k;\n  a.0 + a.1 + a.2\n}\n\n\
             pub fn pair(a: (float, float)) -> float {\n  a.0 * a.1\n}\n\n\
             pub fn named(a: (float, text, float)) -> text {\n  \"{a.1}:{a.0 + a.2}\"\n}\n",
        ),
        (
            "main.loft",
            "use geo;\n\nfn main() {\n  acc = [0.5];\n  x = 1.5;\n  \
             geo::quad(acc, (x, 2.0, 3.0), (10.0, 20.0, x * 2.0), 7);\n  t = (x, 4.0, 5.0);\n  \
             println(\"{acc} {geo::span(t)} {geo::bump(t, 100.0)} {t.0} {geo::pair((3.0, x))} \
             {geo::named((x, \"n\", 2.0))}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let answer = "[0.5,11.5,22,13] 10.5 110.5 1.5 4.5 n:3.5";
    assert_eq!(build(loft, &dir).answer, answer, "the whole build");
    assert_eq!(
        build(loft, &dir).answer,
        answer,
        "geo placed from its header"
    );
    edit(
        &dir,
        "lib/geo.loft",
        "-> float {\n  a.0 + a.1 + a.2\n}",
        "-> float {\n  a.0 = a.0 + 0.0;\n  a.0 + a.1 + a.2\n}",
    );
    let moved = build(loft, &dir);
    assert_eq!(moved.answer, answer, "span takes its tuple by value");
    assert_eq!(moved.fronts, ["lib/geo.loft"]);
    assert!(
        moved.compiled.iter().any(|f| f == "main.loft"),
        "the caller is written again for the parameter's new form: {:?}",
        moved.compiled
    );
    let _ = fa::remove_dir_all(&dir);
}

/// What a file's bodies use and no declaration names, linked from units built apart.
/// `sc::pairs` and `sc::nest` hold a vector of tuples only in their bodies: the link unit makes
/// the tuple's record from the recipe its unit carries, its members one group.  `Scene` holds a
/// `gp::Buf?`: the cascade of the `__nullable<Buf>` it is stored as is no one file's, so each
/// unit that ends one writes its own copy under one name, whichever file named `Buf?` first.
/// `Scene`'s own cascade ends a `Scene` in `main`, which no function of `sc` does: `sc`'s unit
/// writes it all the same.  By hand: `0*2 + 1*2 + 2*2 + 3*2` is 12; `(0+0) + (1+1) + (2+2) +
/// (3+3)` is 12; `show` ends its scene (the back buffer 9 after the scene's own 7, as the
/// interpreter orders them), then `main`'s scene of 4 ends.  The edit of `sc` builds it alone.
/// @falsified-at b6dacbaa0 three ways, each the second build's link: no type row for
/// `main_vector<vector<__tuple…>>`; `t_15__nullable_Buf__OpDropAll` named by the program's
/// file; and after the edit `t_5Scene_OpDropAll` written by no unit.
#[test]
fn what_only_a_files_bodies_use_links_from_units_built_apart() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("body-types");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/gp.loft",
            "pub struct Buf { pub handle: integer, pub size: integer }\n\n\
             operator drop(self: Buf) {\n  if self.handle != 0 {\n    println(\"drop {self.handle}\");\n  }\n}\n\n\
             pub fn buf(h: integer) -> Buf {\n  Buf { handle: h, size: 3 }\n}\n",
        ),
        (
            "lib/sc.loft",
            "use gp;\n\n\
             pub struct Scene { pub main: gp::Buf, pub back: gp::Buf?, pub n: integer }\n\n\
             pub fn scene(n: integer) -> Scene {\n  Scene { main: gp::buf(n), back: null, n: n }\n}\n\n\
             pub fn with_back(self: Scene, h: integer) {\n  self.back = gp::buf(h);\n}\n\n\
             pub fn pairs(n: integer) -> float {\n  v: vector<(float, float)> = [];\n  \
             for i in 0..n {\n    v += [(i as float, 2.0)];\n  }\n  s = 0.0;\n  \
             for p in v {\n    s += p.0 * p.1;\n  }\n  s\n}\n\n\
             pub fn nest(n: integer) -> integer {\n  \
             v: vector<((integer, integer), (integer, integer))> = [];\n  \
             for i in 0..n {\n    v += [((i, 1), (2, i))];\n  }\n  s = 0;\n  \
             for p in v {\n    s += p.0.0 + p.1.1;\n  }\n  s\n}\n",
        ),
        (
            "main.loft",
            "use sc;\n\nfn show() {\n  s = sc::scene(7);\n  s.with_back(9);\n  \
             println(\"{s.n} {sc::pairs(4)} {sc::nest(4)}\");\n}\n\n\
             fn main() {\n  show();\n  t = sc::scene(4);\n  println(\"{t.n} end\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let answer = "7 12 12\ndrop 9\ndrop 7\n4 end\ndrop 4";
    assert_eq!(build(loft, &dir).answer, answer, "the whole build");
    assert_eq!(build(loft, &dir).answer, answer, "both libraries placed");
    edit(
        &dir,
        "lib/sc.loft",
        "s += p.0 * p.1;",
        "s += p.0 * p.1 + 0.0;",
    );
    let moved = build(loft, &dir);
    assert_eq!(moved.answer, answer, "sc built alone");
    assert_eq!(moved.fronts, ["lib/sc.loft"]);
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-ParamRef`, `@FR-F-Order` — a parameter written whole "here or by a callee it is handed
/// on to" is written whole when the hand-off reaches the write through a cycle of calls, and the
/// header's parameter facts say so whichever function of the cycle is declared first.  `d`
/// hands `p` to `b`, which hands it back as `d`'s `q`, which `d` writes whole: `d`'s facts name
/// both `p` and `q`.  A walk that read the function it was still walking as writing nothing
/// named `q` alone for the function the question entered the cycle at.
#[test]
fn a_parameter_written_through_a_cycle_of_calls_is_in_its_header_whichever_comes_first() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("param_cycle");
    let _ = fa::remove_dir_all(&dir);
    let s = "pub struct S {\n  pub x: integer\n}\n\n";
    let d = "pub fn d(p: &S, q: &S, n: integer) {\n  if n > 0 {\n    b(p, n - 1);\n  }\n  \
             q = S { x: 5 + n };\n}\n\n";
    let b = "pub fn b(y: &S, n: integer) {\n  other = S { x: 0 };\n  d(other, y, n);\n}\n\n";
    // Per order: the file's text, and the `@params <def> 2 <params>` lines its header must
    // carry (kind 2, written whole; `d` and `b` are the file's definitions 1 and 2 in order).
    let orders = [
        (
            "d_first",
            format!("{s}{d}{b}"),
            ["@params 1 2 0 1", "@params 2 2 0"],
        ),
        (
            "b_first",
            format!("{s}{b}{d}"),
            ["@params 1 2 0", "@params 2 2 0 1"],
        ),
    ];
    for (name, text, want) in orders {
        let at = dir.join(name);
        fa::create_dir_all(at.join("lib")).expect("lib dir");
        fa::write(at.join("lib/cyc.loft"), text).expect("write cyc");
        fa::write(
            at.join("main.loft"),
            "use cyc;\n\nfn main() {\n  a = cyc::S { x: 1 };\n  c = cyc::S { x: 2 };\n  \
             cyc::d(a, c, 1);\n  println(\"{a.x} {c.x}\");\n}\n",
        )
        .expect("write main");
        let hdr = at.join("hdr");
        fa::create_dir_all(&hdr).expect("header dir");
        let run = loft::platform::process::harness_command(loft)
            .current_dir(&at)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_WRITE_HEADERS", &hdr)
            .args(["--lib", "lib", "main.loft"])
            .output()
            .expect("run loft");
        assert_eq!(
            String::from_utf8_lossy(&run.stdout).trim_end(),
            "5 6",
            "{name}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let keys = fa::read_dir(&hdr)
            .expect("the header directory")
            .into_iter()
            .map(|e| e.os_spelling())
            .find(|p| p.to_string_lossy().ends_with(".hdr.keys"))
            .expect("cyc's header keys");
        let text = fa::read_to_string(&keys).expect("read the keys");
        let params: Vec<&str> = text.lines().filter(|l| l.starts_with("@params ")).collect();
        assert_eq!(params, want, "{name}: the header's parameter facts");
    }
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

/// `@FR-F-Order` (@PLN253 5d) — a library file with a parse error answers from its own job as
/// the whole build answers: the same diagnostics, at the same place, and the same exit code (3),
/// for a file on its own and for a member of a `use` cycle, after an earlier good build and from a fresh state.
/// @falsified-at 7c012dcf8f: after a good build the job's failure ended the program with 1.
#[test]
fn a_library_that_does_not_parse_answers_alone_as_in_a_whole_build() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("parse_error");
    let run = |per_file: &str| {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", per_file)
            .args(["--native", "--lib", "lib", "main.loft"])
            .output()
            .expect("run loft");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            // A whole build names a library file by the path its first `use` found it at,
            // absolute or from the working directory; a job always has the canonical one, in
            // which macOS resolves `/var` to `/private/var`.  The canonical directory is cut
            // first: the other one is a part of it there.
            [
                fa::plain_canonical_str(&dir.display().to_string()),
                dir.display().to_string(),
            ]
            .iter()
            .fold(
                String::from_utf8_lossy(&out.stderr)
                    .trim_end()
                    .replace('\\', "/"),
                |shown, d| shown.replace(&format!("{}/", d.replace('\\', "/")), ""),
            ),
        )
    };
    for (file, warm) in [
        ("lib/b.loft", true),
        ("lib/c.loft", true),
        ("lib/b.loft", false),
    ] {
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(dir.join("lib")).expect("lib dir");
        for (name, text) in [
            (
                "lib/a.loft",
                "use b;\nuse c;\npub fn f(n: integer) -> integer {\n  if n <= 0 {\n    return \
                 c::zero();\n  }\n  b::g(n - 1)\n}\n",
            ),
            (
                "lib/b.loft",
                "use a;\npub fn g(n: integer) -> integer {\n  a::f(n) + 1\n}\n",
            ),
            ("lib/c.loft", "pub fn zero() -> integer {\n  0\n}\n"),
            (
                "main.loft",
                "use a;\nfn main() {\n  println(\"{a::f(3)}\");\n}\n",
            ),
        ] {
            fa::write(dir.join(name), text).expect("write a source");
        }
        if warm {
            assert_eq!(run("1").1.trim(), "3", "the good build answers");
        }
        edit(&dir, file, "pub fn ", "fn oops( {\npub fn ");
        let whole = run("0");
        assert_eq!(whole.0, Some(3), "{file}: {}", whole.2);
        assert!(whole.2.contains("error"), "{file}: {}", whole.2);
        assert_eq!(run("1"), whole, "{file}, after a good build: {warm}");
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (@PLN253 B4) — a unit names a vector's wrapper by its element's identity.  Two
/// files declare a `Named` each, and the wrapper of the first the build meets is the plain
/// `main_vector<Named>`: `ld`'s is the second in the whole build and the first in its own job,
/// so the recipe before its type's extern line differed.  Answers by hand: `lc` 0+1+2 and 3
/// elements, 6; `ld` 10+11+12 and 3, 36.
/// @falsified-at 7c012dcf8f: `ld`'s cut says `struct main_vector<Named>#ld::Named`, its unit
/// built alone `struct main_vector<Named>`.
#[test]
fn a_unit_names_a_vectors_wrapper_alike_whichever_type_of_a_name_comes_first() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("wrapper_name");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let library = |from: &str| {
        format!(
            "struct Named {{ n: integer, t: text }}\n\
             fn fill(out: &vector<Named>, k: integer) {{\n  for i in 0..k {{\n    \
             out += [Named {{ n: i + {from}, t: \"c{{i}}\" }}];\n  }}\n}}\n\
             fn made(k: integer) -> vector<Named> {{\n  v: vector<Named> = [];\n  \
             fill(v, k);\n  v\n}}\n\
             pub fn total(k: integer) -> integer {{\n  s = 0;\n  for x in made(k) {{\n    \
             s += x.n;\n  }}\n  s + len(made(k))\n}}\n"
        )
    };
    fa::write(dir.join("lib/lc.loft"), library("0")).expect("write a source");
    fa::write(dir.join("lib/ld.loft"), library("10")).expect("write a source");
    fa::write(
        dir.join("whole.loft"),
        "use lc;\nuse ld;\nfn main() {\n  println(\"{lc::total(3)} {ld::total(3)}\");\n}\n",
    )
    .expect("write a source");
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "6 36");
    for file in ["lc", "ld"] {
        let (cut, alone) = unit_alone(loft, &dir, "whole.loft", file, &[]);
        assert!(
            cut.contains("struct main__vector_3c"),
            "{file}'s unit gives no wrapper's recipe"
        );
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{file}`'s unit built alone differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// Each file of the `use` cycle `cycle`, built as a lone job from its partners' headers, is its
/// cut of the whole build byte for byte; the program first answers `answer`.
fn each_member_alone_is_its_cut(name: &str, files: &[(&str, &str)], cycle: &[&str], answer: &str) {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch(name);
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        answer,
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for file in cycle {
        let bind = format!(
            "{file}={file}={}",
            fa::plain_canonical_str(&dir.join(format!("lib/{file}.loft")).to_string_lossy())
        );
        let (cut, alone) = unit_alone(
            loft,
            &dir,
            "whole.loft",
            file,
            &[
                ("LOFT_PLACE_OVER_PARSED", "1"),
                ("LOFT_LONE_MEMBER", "1"),
                ("LOFT_UNIT_USE", &bind),
            ],
        );
        assert!(!cut.is_empty(), "the whole build cut no unit for {file}");
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{file}`'s unit built as a lone job differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-RangedCall` — a file's variants for small numbers are chosen from the bodies its own
/// unit holds, so the file built alone chooses what its cut of the whole build has.  In the first
/// program `q::mk` gains one plain operator, and more only through `p::use_it`, which stands in
/// another file.  In the second `p::heavy`, left checked in the guarded copy of `many`'s loop,
/// would decline that copy where its body is read.  Answers by hand: `mk` triples, so 0+3+6+9 and
/// 0+3+6; `own` is 7n and `heavy` n+1, so `many(4)` goes 1, 10, 35, 92.
/// @falsified-at 2a51a834bd: `n_mk`'s `__rg` variant stands in the cut and not in the lone unit;
/// the guard of `n_many` in the lone unit and not in the cut.
#[test]
fn a_lone_member_chooses_its_ranged_variants_from_its_own_bodies() {
    let whole = "use p;\nuse q;\nfn main() { println(\"{p::use_it(4)} {q::many(3)}\"); }\n";
    each_member_alone_is_its_cut(
        "ranged_gain",
        &[
            (
                "lib/p.loft",
                "use q;\npub fn use_it(n: integer) -> integer { if n > 90 { return 0; } q::many(n) }\n",
            ),
            (
                "lib/q.loft",
                "use p;\npub fn mk(n: integer) -> integer { if n > 990 { p::use_it(n) } else { n * 3 } }\n\
                 pub fn many(n: integer) -> integer { s = 0; for i in 0..n % 5 { s += mk(i); } s }\n",
            ),
            ("whole.loft", whole),
        ],
        &["p", "q"],
        "18 9",
    );
    each_member_alone_is_its_cut(
        "ranged_guard",
        &[
            (
                "lib/p.loft",
                "use q;\npub fn use_it(n: integer) -> integer { if n > 90 { return 0; } q::many(n) }\n\
                 pub fn heavy(n: integer) -> integer { n * 3 - n * 2 + 1 }\n",
            ),
            (
                "lib/q.loft",
                "use p;\nfn own(n: integer) -> integer { n * 3 + n * 5 - n }\n\
                 pub fn many(n: integer) -> integer { s = 0; for i in 0..n { s += own(i) + p::heavy(s); } s }\n",
            ),
            ("whole.loft", whole),
        ],
        &["p", "q"],
        "92 35",
    );
}

/// `@FR-O-Borrow-Final`, `@FR-F-Order` (@PLN253 3a) — on the body sweep a lone job types a call of
/// a partner the whole walk reads later by the partner's DECLARED return: the borrows its header
/// holds are what its body gave it, which the whole build has not read there.  `p::f` answers
/// `bt`, bound from `q::later(d, n)`, which hands back `d`.  Answers by hand: `later` gives null
/// for an even `n`, so `f` answers `Lf { 1 + n }`; `d` itself for 5; and `f(d, 2)`, 3, for 7.
/// @falsified-at 057eed7e8c: the lone job takes `__retbuf` where its cut takes `bt`.
#[test]
fn a_lone_member_types_a_call_of_an_unread_partner_by_its_declaration() {
    each_member_alone_is_its_cut(
        "late_borrow",
        &[
            (
                "lib/r.loft",
                r#"pub enum Nd { Lf { pub n: integer }, Tx { pub t: text }, Nil }
pub struct Vs { pub items: vector<Nd> }
"#,
            ),
            (
                "lib/p.loft",
                r#"use r;
use q;
pub fn f(d: r::Nd, n: integer) -> r::Nd {
  if n > 3 {
    bt = q::later(d, n);
    if bt != null { return bt!; }
  }
  match d {
    Lf { n: k } => { return r::Lf { n: k + n }; },
    _ => {}
  }
  d
}
"#,
            ),
            (
                "lib/q.loft",
                r#"use r;
use p;
pub fn later(d: r::Nd, n: integer) -> r::Nd? {
  if n % 2 == 0 { return null; }
  if n > 6 { return p::f(d, n - 5); }
  d
}
"#,
            ),
            (
                "whole.loft",
                r#"use r;
use p;
fn main() {
  l = r::Lf { n: 1 };
  for i in 2..9 { print("{p::f(l, i)} "); }
  println("");
}
"#,
            ),
        ],
        &["p", "q"],
        "Lf {n:3} Lf {n:4} Lf {n:5} Lf {n:1} Lf {n:7} Lf {n:3} Lf {n:9}",
    );
}

/// `@FR-O-Borrow-Final` (@PLN253 3b) — pass 2 clears a local's borrows at its first bind from a
/// call whose callee has a body, and there every callee has one: pass 1 wrote it, whichever the
/// walk reads first.  `slot` borrows `raw` in the first block and is bound from `q::later`, read
/// after `f`, in the second.  Taken as a callee without a body, the lone job kept the borrow,
/// `raw` moved to the function's scope, and its call's buffer was not pooled.  Answer by hand:
/// `later(5)` is `Lf { 5 }`, so 5 + 5 * 10.
/// @falsified-at 80e8eee6c6: `p`'s unit built alone differs from its cut.
#[test]
fn a_lone_member_clears_a_borrow_at_a_call_of_a_partner_read_later() {
    each_member_alone_is_its_cut(
        "late_body",
        &[
            (
                "lib/r.loft",
                r#"pub enum Nd { Lf { pub n: integer }, Tx { pub t: text }, Box { pub inner: Nd }, Nil }
pub struct Vs { pub items: vector<Nd> }
pub struct Kd { pub d: vector<Nd> }
pub struct Ws { pub kinds: vector<Kd> }
"#,
            ),
            (
                "lib/p.loft",
                r#"use r;
use q;
pub fn f(vs: r::Ws, n: integer) -> integer {
  out = 0;
  if n > 2 {
    raw = q::later(vs, n);
    slot = if n > 3 { match raw { Box { inner } => inner, _ => raw } } else { raw };
    out += weigh(slot);
  }
  if n > 1 {
    slot = q::later(vs, n);
    out += weigh(slot) * 10;
  }
  out
}
fn weigh(d: r::Nd) -> integer {
  match d { Lf { n: k } => k, Tx { t } => len(t), Box { inner } => weigh(inner) + 100, Nil => 0 }
}
"#,
            ),
            (
                "lib/q.loft",
                r#"use r;
use p;
pub fn later(vs: r::Ws, at: integer) -> r::Nd {
  if at > 50 && p::f(vs, 1) > 0 { println("deep"); }
  r::Lf { n: at }
}
"#,
            ),
            (
                "whole.loft",
                r#"use r;
use p;
fn main() {
  vs = r::Ws { kinds: [r::Kd { d: [r::Lf { n: 1 }] }, r::Kd { d: [r::Tx { t: "abc" }] }, r::Kd { d: [r::Lf { n: 5 }] }] };
  println("{p::f(vs, 5)}");
}
"#,
            ),
        ],
        &["p", "q"],
        "55",
    );
}

/// `@FR-R-HostStore`, `@FR-R-Inline` (@PLN253) — `p::g` answers the result of its own call, so its
/// body moves to the store body `g@hs`.  Alone, `r::weight`, which only reads that result, is a
/// function placed from its header and no less a loft function; and `p`'s header still says that
/// `g` calls `q::h`, though the moved body makes the call, so `q` alone sees `h` on the cycle
/// `h`, `g`, `h`.  Answer by hand: `g(3)` answers `g(1)`'s result, `g(-1)`, which is `Lf { 0 }`.
/// @falsified-at 908c6ab8f4: both units built alone differ from their cuts.
#[test]
fn a_lone_member_sees_through_a_body_moved_into_its_store_twin() {
    each_member_alone_is_its_cut(
        "moved_body",
        &[
            (
                "lib/r.loft",
                r#"pub enum Nd { Lf { pub n: integer }, Tx { pub t: text }, Nil }
pub fn weight(d: Nd) -> integer {
  match d { Lf { n: k } => k, Tx { t } => len(t), Nil => 0 }
}
"#,
            ),
            (
                "lib/p.loft",
                r#"use r;
use q;
pub fn g(d: r::Nd, n: integer) -> r::Nd {
  if n <= 0 { return r::Lf { n: n + 1 }; }
  acc = q::h(d, n - 1);
  res = g(d, n - 2);
  acc += r::weight(res);
  if acc < 0 { return r::Lf { n: n + 3 }; }
  res
}
"#,
            ),
            (
                "lib/q.loft",
                r#"use r;
use p;
pub fn h(d: r::Nd, n: integer) -> integer {
  if n <= 0 { return 1; }
  r::weight(p::g(d, n - 1)) + 1
}
"#,
            ),
            (
                "whole.loft",
                r#"use r;
use p;
fn main() {
  d = r::Lf { n: 2 };
  println("{p::g(d, 3)}");
}
"#,
            ),
        ],
        &["p", "q"],
        "Lf {n:0}",
    );
}

/// `@FR-R-Transient` (@PLN253) — a frame-result twin is written from its function's body, which a
/// unit has for its own file's functions alone: `q::both` calls `p::down`, and neither unit may
/// hold a call of a twin the other would have to write.  Answers by hand: `down(4, 3)` is x 6 and
/// `down(2, 1)` is x 3, so `both` answers 9, and `down(9, 1)` is x 10.
/// @falsified-at 908c6ab8f4: the cuts call `n_down…__tr5r` across the files, the lone units do not.
#[test]
fn no_unit_calls_a_frame_result_twin_of_another_files_function() {
    each_member_alone_is_its_cut(
        "frame_result",
        &[
            (
                "lib/r.loft",
                r#"pub struct Pt { pub x: integer, pub y: integer }
"#,
            ),
            (
                "lib/p.loft",
                r#"use r;
use q;
pub fn down(a: r::Pt, n: integer) -> r::Pt {
  if n <= 0 { return r::Pt { x: a.x, y: 1 }; }
  down(r::Pt { x: a.x + 1, y: n }, n - 2)
}
"#,
            ),
            (
                "lib/q.loft",
                r#"use r;
use p;
pub fn both(a: r::Pt, n: integer) -> r::Pt {
  if n <= 0 { return r::Pt { x: a.x, y: 2 }; }
  w = p::down(r::Pt { x: n, y: 2 }, n - 1);
  both(r::Pt { x: a.x + w.x, y: n }, n - 2)
}
"#,
            ),
            (
                "whole.loft",
                r#"use r;
use p;
use q;
fn main() {
  w = q::both(r::Pt { x: 0, y: 0 }, 4);
  println("{w.x} {w.y} {p::down(w, 1).x}");
}
"#,
            ),
        ],
        &["p", "q"],
        "9 2 10",
    );
}

/// `@FR-R-LentAnswer` (loft#3171) — the body that answers a list where it lies is written from its
/// function's own, so a unit asks for one of its own file's functions alone: `q::sum` walks
/// `p::parts` and keeps the copy, while `p::count` walks `p::below` and reads it in place.  By
/// hand: `b` holds 1 and 2 and one below it that holds 3, so `count` is 3 and `sum` 3; `grown`
/// reads the 1 and 2 it started with while the list gets two more, 304.
#[test]
fn a_lent_answer_is_asked_for_in_its_functions_own_unit_alone() {
    each_member_alone_is_its_cut(
        "lent_answer",
        &[
            (
                "lib/r.loft",
                r#"pub struct P { pub x: integer }
pub struct Bx { pub ps: vector<P>, pub more: vector<Bx> }
"#,
            ),
            (
                "lib/p.loft",
                r#"use r;
use q;
pub fn parts(b: r::Bx) -> vector<r::P> { b.ps }
fn below(b: r::Bx) -> vector<r::Bx> { b.more }
pub fn count(b: r::Bx) -> integer {
  n = len(parts(b));
  for m in below(b) { n += count(m); }
  n
}
pub fn first(b: r::Bx) -> integer { if q::sum(b) > 0 { 1 } else { 0 } }
"#,
            ),
            (
                "lib/q.loft",
                r#"use r;
use p;
pub fn sum(b: r::Bx) -> integer {
  n = 0;
  for x in p::parts(b) { n += x.x; }
  n
}
pub fn grown(b: r::Bx) -> integer {
  n = 0;
  for x in p::parts(b) { b.ps += [r::P { x: 9 }]; n += x.x; }
  n * 100 + len(b.ps)
}
"#,
            ),
            (
                "whole.loft",
                r#"use r;
use p;
use q;
fn main() {
  b = r::Bx { ps: [r::P { x: 1 }, r::P { x: 2 }], more: [r::Bx { ps: [r::P { x: 3 }], more: [] }] };
  println("{p::count(b)} {q::sum(b)} {p::first(b)} {q::grown(b)}");
}
"#,
            ),
        ],
        &["p", "q"],
        "3 3 1 304",
    );
}

/// `@FR-O-Borrow-Final`, `@FR-F-Ret` (@PLN253, loft#3582) — a list handed on through a circle of
/// calls over two files: `q::pick` answers `p::hand`, which answers `t.kids` or `q::pick` again.
/// The late borrow of `t` is added to both between the passes and dropped again, since a list is
/// answered in its caller's buffer; the header holds what stands after that (`@swept`), whichever
/// file the program names first.  By hand: `pick(n)` is the two kids up to 3 and one new record
/// above it, `hand(n)` and `outer(n)` are `pick(n - 1)`; so `sum` is 202 up to 3, then 201 and 101
/// twice, and `sum2` is 202 up to 4, then 101 twice.
/// @falsified-at 2a51a834bd: the lone job builds `res` of `p::outer` outside its return buffer.
#[test]
fn a_lone_member_reads_a_list_handed_on_through_a_circle_as_its_cut_does() {
    for (case, order) in [
        ("p_first", "use p;\nuse q;\n"),
        ("q_first", "use q;\nuse p;\n"),
    ] {
        let whole = format!("use r;\n{order}{CIRCLE_MAIN}");
        each_member_alone_is_its_cut(
            &format!("list_circle_{case}"),
            &[
                (
                    "lib/r.loft",
                    "pub struct Tr { pub n: integer, pub kids: vector<Tr> }\n",
                ),
                ("lib/p.loft", CIRCLE_P),
                ("lib/q.loft", CIRCLE_Q),
                ("whole.loft", &whole),
            ],
            &["p", "q"],
            "202 202 202 202 202 202 201 202 101 101 101 101 10",
        );
    }
}

const CIRCLE_P: &str = r#"use r;
use q;
pub fn outer(t: r::Tr, n: integer) -> vector<r::Tr> {
  res = q::pick(t, n - 1);
  res
}
pub fn hand(t: r::Tr, n: integer) -> vector<r::Tr> {
  if n <= 0 { return t.kids; }
  q::pick(t, n - 1)
}
pub fn sum(t: r::Tr, n: integer) -> integer {
  a = q::pick(t, n);
  b = outer(t, n);
  len(a) + len(b) * 100
}
"#;

const CIRCLE_Q: &str = r#"use r;
use p;
pub fn pick(t: r::Tr, n: integer) -> vector<r::Tr> {
  if n > 3 { return [r::Tr { n: t.n + n, kids: [] }]; }
  p::hand(t, n - 1)
}
pub fn sum2(t: r::Tr, n: integer) -> integer {
  a = p::hand(t, n);
  b = p::outer(t, n);
  len(a) + len(b) * 100
}
"#;

const CIRCLE_MAIN: &str = r#"fn main() {
  t = r::Tr { n: 10, kids: [r::Tr { n: 1, kids: [] }, r::Tr { n: 2, kids: [] }] };
  for n in 1..7 {
    print("{p::sum(t, n)} {q::sum2(t, n)} ");
  }
  println("{t.n}");
}
"#;

/// `@FR-O-Borrow-Final`, `@FR-F-Order` (@PLN253) — on the body sweep a caller reads the borrows the
/// sweep gave its callee's return, which the final walk may drop: `q::kids` answers `t.kids` or
/// a new vector, so `outer`'s `res` views `t` on the sweep and is kept off the return buffer.
/// The header says so beside the final return (`@swept`).  Answers by hand: `t.kids` for `kids(0)`,
/// otherwise the one record `10 + n - 3`.
/// @falsified-at 908c6ab8f4: the lone job builds `res` in `outer`'s return buffer.
#[test]
fn a_lone_member_reads_the_borrows_the_sweep_gave_its_partners_return() {
    each_member_alone_is_its_cut(
        "swept_borrows",
        &[
            (
                "lib/r.loft",
                r#"pub struct Tr { pub n: integer, pub kids: vector<Tr> }
"#,
            ),
            (
                "lib/p.loft",
                r#"use r;
use q;
pub fn outer(t: r::Tr, n: integer) -> vector<r::Tr> {
  res = q::kids(t, n - 1);
  res
}
"#,
            ),
            (
                "lib/q.loft",
                r#"use r;
use p;
pub fn kids(t: r::Tr, n: integer) -> vector<r::Tr> {
  if n <= 0 { return t.kids; }
  made(t, n - 2)
}
pub fn made(t: r::Tr, n: integer) -> vector<r::Tr> {
  out: vector<r::Tr> = [];
  out += [r::Tr { n: t.n + n, kids: [] }];
  out
}
"#,
            ),
            (
                "whole.loft",
                r#"use r;
use p;
fn main() {
  t = r::Tr { n: 10, kids: [r::Tr { n: 1, kids: [] }, r::Tr { n: 2, kids: [] }] };
  for n in 1..6 {
    print("{[for k in p::outer(t, n) { k.n }]} ");
  }
  println("{len(t.kids)}");
}
"#,
            ),
        ],
        &["p", "q"],
        "[1,2] [9] [10] [11] [12] 2",
    );
}

/// `@FR-O-Oracle`, `@FR-R-TailSelf` (@PLN253) — a caller reads the class of its callee's answer as the
/// scope pass left it, which is what a header carries, and not off the body a later rewrite
/// reshaped: `q::down` answers its parameter or a call of itself, a loop once the self-call is a
/// jump.  The whole build then read a plain borrow and copied into `w`; `p` alone read the
/// header's join and bound.  Answers by hand: `down` hands back the record it was given, so
/// `7 + n` for each `n`, and `a` is still 7 afterwards.
/// @falsified-at 8ef2f546ed: `p`'s unit binds `w` by a join where its cut copies.
#[test]
fn a_lone_member_reads_the_class_of_a_partners_answer_its_tail_jump_reshaped() {
    each_member_alone_is_its_cut(
        "tail_self_class",
        &[
            (
                "lib/r.loft",
                r#"pub struct Row { pub key: text, pub n: integer }
"#,
            ),
            (
                "lib/p.loft",
                r#"use r;
use q;
pub fn total(a: r::Row, n: integer) -> integer {
  w = q::down(a, n) ?? r::Row { key: "d", n: 0 };
  w.n + n
}
pub fn least() -> integer { 0 }
"#,
            ),
            (
                "lib/q.loft",
                r#"use r;
use p;
pub fn down(b: r::Row, n: integer) -> r::Row? {
  if n <= p::least() { return b; }
  down(b, n - 1)
}
"#,
            ),
            (
                "whole.loft",
                r#"use r;
use p;
fn main() {
  a = r::Row { key: "a", n: 7 };
  for n in 0..3 {
    print("{p::total(a, n)} ");
  }
  println("{a.n}");
}
"#,
            ),
        ],
        &["p", "q"],
        "7 8 9 7",
    );
}

/// `@FR-O-Oracle` (@PLN253) — a function on a circle of calls through more than one file keeps the
/// class it had as parsed, during the scope pass and after it.  `p::first` and `q::second` answer each
/// other; read again after the pass, the class of `p::first` hangs on the body of `q::second` in the
/// whole build and on its header where `p` is built alone, and `w` is bound by an exchange in one
/// and by a join in the other.  Answers by hand: `first(v, 3)` ends at `pick(v, 0)`, `first(v, 2)`
/// at the record made below 1.
/// @falsified-at 03747ade59: `p` alone binds `w` by a join where its cut exchanges.
#[test]
fn a_lone_member_reads_its_own_class_on_a_circle_as_the_whole_build_does() {
    each_member_alone_is_its_cut(
        "circle_class",
        &[
            (
                "lib/r.loft",
                r#"pub struct Row { pub key: text, pub n: integer }
pub fn pick<T>(v: vector<T>, i: integer) -> T { v[i % len(v)]! }
"#,
            ),
            (
                "lib/p.loft",
                r#"use r;
use q;
pub fn first(v: vector<r::Row>, n: integer) -> r::Row {
  if n <= 0 { return r::Row { key: "e", n: n }; }
  if n > 1 {
    w = first([r::Row { key: "g", n: 0 }, r::Row { key: "h{n}", n: n }], n - 3);
  }
  res = q::second(v, n - 1);
  res
}
"#,
            ),
            (
                "lib/q.loft",
                r#"use r;
use p;
pub fn second(v: vector<r::Row>, n: integer) -> r::Row {
  if n <= 0 { return r::pick(v, 0); }
  res = p::first(v, n - 1);
  res
}
"#,
            ),
            (
                "whole.loft",
                r#"use r;
use p;
use q;
fn main() {
  v = [r::Row { key: "g", n: 1 }, r::Row { key: "h", n: 3 }];
  a = p::first(v, 3);
  b = p::first(v, 2);
  println("{a.key}{a.n} {b.key}{b.n} {v[0]!.key}{v[0]!.n}");
}
"#,
            ),
        ],
        &["p", "q"],
        "g1 e0 g1",
    );
}

/// `@FR-R-ElemFirst` (@PLN253) — a vector a placed function fills is built in the field of the
/// element it is appended with, as the whole build builds it: whether the function mints into the
/// buffer it is handed is read from its header (`fills_buffer`), its body being elsewhere.
/// Answers by hand: `run(n)` holds `0..n`, so the two records hold 1 and 2 values, the last 1.
/// @falsified-at 5230b4315e: `p` alone calls `q::run` into a buffer of its own and copies it.
#[test]
fn a_lone_member_builds_a_placed_functions_vector_in_the_element_it_goes_to() {
    each_member_alone_is_its_cut(
        "fills_buffer",
        &[
            (
                "lib/r.loft",
                r#"pub struct Run { pub at: integer, pub vals: vector<integer> }
"#,
            ),
            (
                "lib/p.loft",
                r#"use r;
use q;
pub fn runs(n: integer) -> vector<r::Run> {
  out: vector<r::Run> = [];
  for i in 1..n {
    vals = q::run(i);
    out += [r::Run { at: i, vals: vals }];
  }
  out
}
pub fn first() -> integer { 0 }
"#,
            ),
            (
                "lib/q.loft",
                r#"use p;
pub fn run(n: integer) -> vector<integer> {
  b: vector<integer> = [];
  for i in p::first()..n { b += [i]; }
  b
}
"#,
            ),
            (
                "whole.loft",
                r#"use r;
use p;
fn main() {
  got = p::runs(3);
  println("{len(got)} {len(got[0]!.vals)} {len(got[1]!.vals)} {got[1]!.vals[1]!}");
}
"#,
            ),
        ],
        &["p", "q"],
        "2 1 2 1",
    );
}

/// `@FR-H-LongRef`, `@FR-F-Order` (loft#2964) — a closure record's capture fields link nothing,
/// whatever name the type table gives the record, and a file's lambdas are numbered by the file
/// alone.  `a` and `c` each declare `count` with a lambda; `c`'s captures `d`, a `b::Def`.  The
/// whole build numbered `c`'s lambda after `a`'s (`__closure_count_1`); `c` built alone, `a`
/// placed, numbered it 0, the type table qualified the clashing record `c::__closure_count_0`,
/// and the `__closure_` test read the qualified name: `Def` was linked and every `vector<Def>`
/// of `c`'s unit read as an `array<Def>` — the layout of no other unit.
/// @falsified-at 3586ec5551 two ways: the link rule reading the raw `__closure_` name (`Def`
/// linked, the `vector<Def>` read as an array) and the lambda counter keyed by function alone
/// (the unit built alone names `__lambda_count_0` where its cut names `_1`).
#[test]
fn a_closure_named_like_another_files_links_nothing_and_is_numbered_by_its_file() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("closure_clash");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/b.loft",
            "pub struct Def {\n  pub name: text,\n  pub n: integer\n}\n",
        ),
        (
            "lib/a.loft",
            "use b;\npub fn count(defs: vector<b::Def>, k: integer) -> integer {\n  \
             big = fn(x: b::Def) -> boolean { x.n > k };\n  c = 0;\n  \
             for x in defs {\n    if big(x) {\n      c += 1;\n    }\n  }\n  c\n}\n",
        ),
        (
            "lib/c.loft",
            "use a;\nuse b;\npub fn count(defs: vector<b::Def>, d: b::Def) -> integer {\n  \
             same = fn(x: b::Def) -> boolean { x.name == d.name };\n  c = 0;\n  \
             for x in defs {\n    if same(x) {\n      c += x.n;\n    }\n  }\n  c\n}\n\
             pub fn twice(defs: vector<b::Def>) -> integer {\n  \
             count(defs, defs[1]!) * 2 + a::count(defs, 10)\n}\n",
        ),
        (
            "whole.loft",
            "use a;\nuse b;\nuse c;\nfn main() {\n  \
             defs: vector<b::Def> = [b::Def { name: \"p\", n: 1 }, b::Def { name: \"q\", n: 20 }, \
             b::Def { name: \"p\", n: 300 }];\n  defs += [b::Def { name: \"q\", n: 4000 }];\n  \
             println(\"{c::count(defs, defs[0]!)} {c::twice(defs)} {len(defs)} {defs[3]!.n}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "301 8043 4 4000",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "c", &[]);
    assert!(cut.contains("n_twice"), "the whole build has `c`'s unit");
    assert!(
        cut.contains("loft_vec_get(cx, v0_defs") && !cut.contains("loft_array_get(cx, v0_defs"),
        "`c`'s unit reads `vector<Def>` as a vector: a capture field linked `Def`"
    );
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`c`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-B-Ref-Reshape`, `@FR-F-Order` — a call handing `e` and an element of it to a callee that
/// grows a field which cannot hold the element is no hazard, whether the callee's body is read or
/// its header.  `b` hands `a::arity` the record `e` and `df`, an element of `e.defs`; `arity`
/// grows `e.diags` (through `c::note`), a `vector<text>`.  The header's `dead_at` fact names the
/// places that can hold the element only, so `b` built alone, `a` placed, read the missing pair
/// as a live element and refused the call its whole build accepts.
/// @falsified-at e6f4aa33b6 with `place_holds` left out of `param_dead_at_disturbance`: `b`
/// built alone is refused, "cannot pass both `e` and a reference into it to `arity`".
#[test]
fn a_placed_callee_growing_a_field_that_cannot_hold_the_element_is_no_hazard() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("dead_at_unheld");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "use c;\npub struct Def {\n  pub name: text\n}\n\
             pub struct E {\n  pub defs: vector<Def>,\n  pub diags: vector<text>\n}\n\
             pub fn def(e: E, d: integer) -> Def {\n  e.defs[d]\n}\n\
             pub fn arity(e: &E, df: Def, msg: text) -> integer {\n  c::note(e, msg);\n  \
             len(e.diags) * 10 + len(e.defs)\n}\n",
        ),
        (
            "lib/b.loft",
            "use a;\npub fn call(e: &a::E, d: integer) -> integer {\n  df = a::def(e, d);\n  \
             a::arity(e, df, \"m{len(df.name)}\")\n}\n",
        ),
        (
            "lib/c.loft",
            "use a;\npub fn note(e: &a::E, msg: text) {\n  e.diags += [msg];\n}\n",
        ),
        (
            "whole.loft",
            "use b;\nuse a;\nfn main() {\n  \
             e = a::E { defs: [a::Def { name: \"fff\" }], diags: [] };\n  \
             println(\"{b::call(e, 0)} {e.diags[0]}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    // One diag and one definition after the growth: 1 * 10 + 1.
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "11 m3",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "b", &[]);
    assert!(!cut.is_empty(), "the whole build cut a unit for b");
    assert_eq!(cut, alone, "b built alone, a and c placed, is its cut");
}

/// `@PLN253` — a file of a `use` cycle built ALONE, its peer placed from its header
/// (`LOFT_PLACE_OVER_PARSED`), compiles to the unit the whole build cut for it.  `p::start`
/// calls `q::twice`, which calls `p::start` again: a cycle of calls through the placed file.
/// The work-buffer pass and the C linkage find a cycle through the call graph, and a placed
/// function has no body to read, so its header carries its calls (`@calls`, read by
/// `headers::placed_calls`); without them `p`'s `start` took a work parameter it does not take in the
/// whole build, and both files' recursive bodies were forced inline.  Built alone, `p` also
/// meets `q`'s header naming `p`'s own functions before `p` declares them: each is a stub its
/// declaration adopts.  Answers by hand: `start(5)` = `twice(4)` = `sum_sq(4) * 2 + start(3)`
/// = 14 * 2 + 2 = 30.
/// @falsified-at fd4f1415ed with the placed calls dropped (`read_values_again`): `p`'s unit
///   built alone declared `n_start(loft_cx *cx, int64_t a1, loft_ref a2)`, a work parameter
///   more than its cut; and with function stubs not adopted (`Data::add_fn`): `p` built alone
///   was refused, "Cannot redefine 'sum_sq'".
#[test]
fn a_cycle_member_built_alone_finds_the_cycle_of_calls_through_its_placed_peer() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("cycle_calls");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/p.loft",
            "use q;\npub fn sum_sq(n: integer) -> integer {\n  v: vector<integer> = [];\n  \
             for i in 0..n {\n    v += [i * i];\n  }\n  s = 0;\n  for x in v {\n    s += x;\n  \
             }\n  s\n}\npub fn start(n: integer) -> integer {\n  if n <= 0 {\n    return 0;\n  \
             }\n  q::twice(n - 1)\n}\n",
        ),
        (
            "lib/q.loft",
            "use p;\npub fn twice(n: integer) -> integer {\n  p::sum_sq(n) * 2 + p::start(n - 1)\n}\n",
        ),
        (
            "whole.loft",
            "use p;\nfn main() {\n  println(\"{p::start(5)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "30",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for file in ["p", "q"] {
        let (cut, alone) = unit_alone(
            loft,
            &dir,
            "whole.loft",
            file,
            &[("LOFT_PLACE_OVER_PARSED", "1")],
        );
        assert!(!cut.is_empty(), "the whole build cut no unit for {file}");
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{file}`'s unit built alone differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-WorkBuffer`, `@PLN253` — a callee on its caller's cycle of calls takes its work
/// buffers from a pool of its own, so what the caller hands on does not depend on the order
/// of Phase B's rounds.  `p::c` calls `o`, off its cycle, and `q::x`, on it; both take a
/// `vector<integer>` work buffer, and `x` gains its own a round after `o`'s reached `c`.  One
/// shared pool left `c`'s buffer for `o` promoted in the whole build (`x` came later) and
/// local built alone (`x` came placed with its buffer, and the shared buffer met the cycle):
/// `c` took 3 parameters against 2.  Answers by hand: `c(5)` = `o(5)` + `x(4)` = 10 + (40 +
/// `c(3)`), `c(3)` = 3 + (20 + `c(1)`), `c(1)` = 0 + (0 + 1): 74.
#[test]
fn a_callee_on_the_cycle_pools_its_work_buffers_apart_so_a_member_alone_equals_its_cut() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("cycle_pool");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/p.loft",
            "use q;\npub fn o(n: integer) -> integer {\n  v: vector<integer> = [];\n  \
             for i in 0..n {\n    v += [i];\n  }\n  s = 0;\n  for x in v {\n    s += x;\n  \
             }\n  s\n}\npub fn c(n: integer) -> integer {\n  if n <= 0 {\n    return 1;\n  \
             }\n  o(n) + q::x(n - 1)\n}\n",
        ),
        (
            "lib/q.loft",
            "use p;\npub fn w(n: integer) -> integer {\n  v: vector<integer> = [];\n  \
             for i in 0..n {\n    v += [i * 2];\n  }\n  len(v)\n}\n\
             pub fn x(n: integer) -> integer {\n  w(n) * 10 + p::c(n - 1)\n}\n",
        ),
        (
            "whole.loft",
            "use p;\nfn main() {\n  println(\"{p::c(5)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "74",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for file in ["p", "q"] {
        let (cut, alone) = unit_alone(
            loft,
            &dir,
            "whole.loft",
            file,
            &[("LOFT_PLACE_OVER_PARSED", "1")],
        );
        assert!(!cut.is_empty(), "the whole build cut no unit for {file}");
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{file}`'s unit built alone differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (@PLN253 B8) — a member of a call cycle across files built as a lone job
/// walks its bodies as the whole build does.  `p::pu` tail-calls `pin`, declared below it,
/// and `pin` calls `q::qu`, which calls `p::pu`: the whole build reads `pu` and `pin` in one
/// group of the cycle, in source order, so `pin`'s row is late when `pu` is read and `pu`'s
/// text return takes no buffer.  The lone job takes `q`'s mentions into its walk from `q`'s
/// header (@PLN249 B18) and is not refused (`LOFT_PLACE_OVER_PARSED`), so it reads them in
/// the same order.  Built alone without the partners' mentions, `pin` is walked first and
/// `pu` gains a `loft_text *` buffer its cut does not have.
/// @falsified-at 017363710b with `refuse_lone_cycles` deaf to `LOFT_PLACE_OVER_PARSED`: the
/// job is refused, "a member built alone needs its group: n_pu and n_qu of another file call
/// each other".
#[test]
fn a_lone_member_of_a_call_cycle_walks_its_bodies_as_the_whole_build_does() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("cycle_walk");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/p.loft",
            "use q;\npub fn pu(n: integer) -> text {\n  seen: vector<integer> = [];\n  \
             pin(n, seen)\n}\nfn pin(n: integer, seen: &vector<integer>) -> text {\n  \
             if n <= 0 {\n    return \"\";\n  }\n  if seen.contains(n) {\n    return \"\";\n  \
             }\n  seen += [n];\n  why = pin(n - 1, seen);\n  if why != \"\" {\n    return \
             why;\n  }\n  if n == 2 {\n    return \"p{n}{q::qu(n - 1)}\";\n  }\n  \"\"\n}\n",
        ),
        (
            "lib/q.loft",
            "use p;\nfn qpin(n: integer, seen: &vector<integer>) -> text {\n  seen += [n];\n  \
             \"q{n}\"\n}\npub fn qu(n: integer) -> text {\n  s: vector<integer> = [];\n  \
             t = qpin(n, s);\n  if n > 3 {\n    return p::pu(n - 1);\n  }\n  t\n}\n",
        ),
        (
            "whole.loft",
            "use p;\nfn main() {\n  println(\"{p::pu(4)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    // pu(4) reaches pin(2), which answers "p2" and q::qu(1)'s "q1".
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "p2q1",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for file in ["p", "q"] {
        let bind = format!(
            "{file}={file}={}",
            fa::plain_canonical_str(&dir.join(format!("lib/{file}.loft")).to_string_lossy())
        );
        let (cut, alone) = unit_alone(
            loft,
            &dir,
            "whole.loft",
            file,
            &[
                ("LOFT_PLACE_OVER_PARSED", "1"),
                ("LOFT_LONE_MEMBER", "1"),
                ("LOFT_UNIT_USE", &bind),
            ],
        );
        assert!(!cut.is_empty(), "the whole build cut no unit for {file}");
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{file}`'s unit built as a lone job differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (loft#3144) — a call takes the text buffer its callee got after the second pass
/// at the same place in a file built alone as in the whole build.  `a::pu` and `pin` call each
/// other, so `pu` gets its buffer once both passes are done, and its callers get theirs at the
/// end of their variables; the header says so (`@fact … late_text`), and `b`, built alone, reads
/// `pu` without the buffer until then.  Answers by hand: `three(3)` = "a3" in `r.t`; `w` =
/// `two(1)` "a1", "-", `three(2)` = "p2" and `pu(1)`'s "a1"; `qu(5)` = `three(2)` "p2a1", `w`,
/// `r.t` and `pu(4)`'s "a4".
/// @falsified-at: 351a6b769f — `b`'s unit built alone differs from its cut: the callers' buffers
/// are numbered before the records the parse makes.
#[test]
fn a_call_takes_a_late_text_buffer_where_the_whole_build_gives_it() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("late_text");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            r#"pub fn pu(n: integer) -> text {
  seen: vector<integer> = [];
  pin(n, seen)
}
fn pin(n: integer, seen: &vector<integer>) -> text {
  if n <= 0 { return ""; }
  seen += [n];
  if n == 2 { return "p{n}{pu(n - 1)}"; }
  "a{n}"
}
pub fn two(n: integer) -> text { pu(n) }
pub fn three(n: integer) -> text { two(n) }
pub struct R { pub v: vector<integer>, pub t: text }
pub fn rec(n: integer) -> R { R { v: [n], t: three(n) } }
"#,
        ),
        (
            "lib/b.loft",
            r#"use a;
pub fn qu(n: integer) -> text {
  s: vector<integer> = [n];
  r = a::rec(3);
  w = "{a::two(1)}-{a::three(n - 3)}";
  if n > 3 { return "{a::three(len(s) + 1)}{w}{r.t}{a::pu(4)}"; }
  a::three(n)
}
"#,
        ),
        (
            "whole.loft",
            "use b;\nfn main() {\n  println(b::qu(5));\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "p2a1a1-p2a1a3a4",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for file in ["a", "b"] {
        let (cut, alone) = unit_alone(
            loft,
            &dir,
            "whole.loft",
            file,
            &[("LOFT_PLACE_OVER_PARSED", "1")],
        );
        assert!(!cut.is_empty(), "the whole build cut no unit for {file}");
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{file}`'s unit built alone differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-BufferReturn` — a generic's instance is written into the unit that calls it, which
/// holds no body of the generic's own file: a call in it takes no twin made from such a body, in
/// the whole build as in a file built alone.  `b`'s unit holds `a::gen` at `float`, which calls
/// `a::pu`.  Answer by hand: `gen(1.5, 2)` is "2" and `pu(2)`'s "a2".
/// @falsified-at: 9c08543787 — `b`'s unit built alone differs from its cut, which calls `pu`'s
/// `__wr` twin.
#[test]
fn an_instance_calls_a_function_of_its_generics_file_as_a_file_built_alone_does() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("instance_seen");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            r#"pub fn pu(n: integer) -> text {
  seen: vector<integer> = [];
  pin(n, seen)
}
fn pin(n: integer, seen: &vector<integer>) -> text {
  if n <= 0 { return ""; }
  seen += [n];
  "a{n}"
}
pub fn gen<T>(x: T, n: integer) -> text { s = "{n}"; "{s}{pu(n)}" }
"#,
        ),
        (
            "lib/b.loft",
            r#"use a;
pub fn qu(n: integer) -> text {
  s: vector<integer> = [n];
  "{a::gen(1.5, len(s) + 1)}"
}
"#,
        ),
        (
            "whole.loft",
            "use b;\nfn main() {\n  println(b::qu(5));\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "2a2",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for file in ["a", "b"] {
        let (cut, alone) = unit_alone(
            loft,
            &dir,
            "whole.loft",
            file,
            &[("LOFT_PLACE_OVER_PARSED", "1")],
        );
        assert!(!cut.is_empty(), "the whole build cut no unit for {file}");
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{file}`'s unit built alone differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-O-Borrow-Final`, `@FR-F-Order` (@PLN253 B8) — a lone job reads a placed partner the
/// whole build's walk reads later as unread, as the whole build does.  `p::f`'s early
/// `return q::g(n)` calls a function on its call cycle that the whole build reads after `f`,
/// so pass 1 does not rename the call's buffer onto `f`'s return buffer (`unresolved_bind`).
/// Taking `g` as read, the lone job renamed it, the buffer became a late argument, and the
/// local vector `syn`, numbered before it, kept its store instead of becoming a caller
/// buffer: `f` took a parameter fewer than its cut.
/// @falsified-at 93cca15cc8 with `body_unread` deaf to `walks_later`: the lone job's `n_f`
/// takes `(cx, a1, a2)` against its cut's `(cx, a1, a2, a3)`.
#[test]
fn a_lone_member_reads_a_partner_the_whole_walk_reads_later_as_unread() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("cycle_unread");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/p.loft",
            "use q;\npub struct R {\n  pub n: integer\n}\npub fn f(n: integer) -> R? {\n  \
             syn = [for i in 0..n { i * 2 }];\n  if n > 5 {\n    return q::g(n);\n  }\n  \
             R { n: len(syn) + (syn[n - 1] ?? 0) }\n}\n",
        ),
        (
            "lib/q.loft",
            "use p;\npub fn g(n: integer) -> p::R? {\n  if n > 9 {\n    return p::f(n - 7);\n  \
             }\n  p::R { n: n * 100 }\n}\n",
        ),
        (
            "whole.loft",
            "use p;\nfn main() {\n  a = p::f(3);\n  b = p::f(7);\n  c = p::f(12);\n  \
             println(\"{a!.n} {b!.n} {c!.n}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    // f(3) = 3 + 4; f(7) = g(7) = 700; f(12) = g(12) = f(5) = 5 + 8.
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "7 700 13",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for file in ["p", "q"] {
        let bind = format!(
            "{file}={file}={}",
            fa::plain_canonical_str(&dir.join(format!("lib/{file}.loft")).to_string_lossy())
        );
        let (cut, alone) = unit_alone(
            loft,
            &dir,
            "whole.loft",
            file,
            &[
                ("LOFT_PLACE_OVER_PARSED", "1"),
                ("LOFT_LONE_MEMBER", "1"),
                ("LOFT_UNIT_USE", &bind),
            ],
        );
        assert!(!cut.is_empty(), "the whole build cut no unit for {file}");
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{file}`'s unit built as a lone job differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-Place`, `@FR-F-Order` (@PLN253 P3c) — a call's record is placed in the host vector of a
/// comprehension whether its callee's body is read here or placed from its header.  `q::g`
/// builds `acc` from `p::mk(i)`; the whole build claims each result buffer in `acc`'s store.
/// Built alone, `mk` placed, the callee clause asked for a body read here, declined, and the
/// buffer took a store of its own: the unit differed from its cut.  By hand: `acc` holds 4
/// records, `t` is `5 + 2`, `ys` 4 items, `zs` is `[7, 10]`: `g(3)` is 32 and `f(3)` 33.
/// @falsified-at 8c1308d4b2 with `placeable_bind` asking `is_loft_defined` — `q`'s unit built
/// alone differs from its cut, first at `loft_ref t5;` against `int64_t t5;`.
#[test]
fn a_member_built_alone_places_a_calls_record_in_its_host_vector() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("place_placed");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/p.loft",
            "use q;\npub struct R {\n  pub n: integer,\n  pub s: text\n}\n\
             pub fn mk(n: integer) -> R {\n  R { n: n, s: \"p{n}\" }\n}\n\
             pub fn f(n: integer) -> integer {\n  q::g(n) + 1\n}\n",
        ),
        (
            "lib/q.loft",
            "use p;\nfn h(r: p::R) -> integer {\n  r.n + len(r.s)\n}\n\
             pub fn g(n: integer) -> integer {\n  acc = [for i in 0..n { p::mk(i) }];\n  \
             acc += [p::mk(n)];\n  t = h(p::mk(n + 2));\n  ys = [for x in acc { x.n }];\n  \
             zs = [p::mk(7).n, h(p::mk(8))];\n  len(acc) + t + len(ys) + zs[0]! + zs[1]!\n}\n",
        ),
        (
            "whole.loft",
            "use p;\nfn main() {\n  println(\"{p::f(3)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "whole.loft"])
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "33",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let bind = format!(
        "q=q={}",
        fa::plain_canonical_str(&dir.join("lib/q.loft").to_string_lossy())
    );
    let (cut, alone) = unit_alone(
        loft,
        &dir,
        "whole.loft",
        "q",
        &[
            ("LOFT_PLACE_OVER_PARSED", "1"),
            ("LOFT_LONE_MEMBER", "1"),
            ("LOFT_UNIT_USE", &bind),
        ],
    );
    assert!(!cut.is_empty(), "the whole build cut no unit for q");
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`q`'s unit built as a lone job differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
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
        cut.contains("loft_text *v1____tret"),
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

/// `@FR-E-Left` (@PLN249 B10) — `v[f(v)]` reads a copy of `v` when `f` may write the vector it
/// is handed, which the rewrite reads of `f`'s body down to a fixed depth (`writes_vector`).  A
/// callee placed from its header answers as its body did, per depth (`vector_writes`): built
/// alone, every placed callee read as writing, and `obj`'s read through `el::last`, which writes
/// nothing, took a copy the whole build does not.  An append through a callee that writes the
/// list, or another field of its record, is the same C in both builds.  Answers by hand: `pick`
/// takes the last item times 100 and then the first, `grow` having appended 9: 807, then 907; `pos_at` is line `at + len(defs)`, column 40; `add_def` answers
/// `100 * len(defs) + line` before it appends; `peek` answers `len(defs) + len(name) + 40`.
/// @falsified-at ec321e44c5 with the header's `vector_writes` answered yes for every callee:
/// `obj`'s unit differs from its cut, first at `loft_ref v4___lift_2`, the copy `pick` takes.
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
             len(el.defs) + len(name) + p.col\n}\n\n\
             pub fn last(v: vector<integer>) -> integer { len(v) - 1 }\n\n\
             pub fn grow(v: vector<integer>) -> integer { v += [9]; 0 }\n",
        ),
        (
            "lib/obj.loft",
            "use el;\n\npub fn pick(v: vector<integer>) -> integer {\n  \
             (v[el::last(v)] ?? 0) * 100 + (v[el::grow(v)] ?? 0)\n}\n\npub fn fwd(e: el::El, name: text, at: integer) -> integer {\n  \
             if name != \"\" {\n    nr = el::add_def(e, name, el::pos_at(e, at));\n    e.speculative += [nr];\n    \
             e.speculative += [el::peek(e, name, el::pos_at(e, at))];\n  }\n  len(e.speculative)\n}\n",
        ),
        (
            "whole.loft",
            "use obj;\nuse el;\n\nfn main() {\n  e = el::El { speculative: [7], defs: [], n: 40 };\n  \
             a = obj::fwd(e, \"ab\", 5);\n  b = obj::fwd(e, \"cde\", 9);\n  \
             v = [7, 8];\n  c = obj::pick(v);\n  d = obj::pick(v);\n  \
             println(\"{a} {b} {e.speculative} {e.defs} {c} {d} {v}\");\n}\n",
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
        "3 5 [7,5,43,110,45] [\"ab\",\"cde\"] 807 907 [7,8,9,9]"
    );
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "obj", &[]);
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`obj`'s unit built alone differs from its cut, first at {first:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-C-Arms` — an arm of a `parallel` block that runs a closure writing an enclosing local is
/// refused, whether the function the closure hands the local to is in this file or placed from
/// its header: the header's `par_write` line says which parameter it writes.  A closure that
/// only reads through a placed function runs.  The answer by hand: the arm prints `x`, and the
/// record still holds 1.
/// @falsified-at 03588b98a0: the writing program runs and prints `x` and `4`.
#[test]
fn an_arm_running_a_closure_that_writes_through_a_placed_function_is_refused() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("arm_placed_writer");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch dir");
    fa::write(
        dir.join("q.loft"),
        "pub struct Bag { pub n: integer }\n\n\
         pub fn bump(b: Bag, k: integer) -> integer { b.n += k; k }\n\n\
         pub fn peek(b: Bag, k: integer) -> integer { b.n + k }\n",
    )
    .expect("write the library");
    let run = |called: &str| {
        let text = format!(
            "use q;\n\nfn main() {{\n  bag = q::Bag {{ n: 1 }};\n  \
             f = fn(k: integer) -> integer {{ q::{called}(bag, k) }};\n  \
             parallel {{\n    f(3);\n    println(\"x\");\n  }}\n  println(\"{{bag.n}}\");\n}}\n"
        );
        fa::write(dir.join("main.loft"), text).expect("write the program");
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .args(["--native", "main.loft"])
            .output()
            .expect("run loft");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let (ok, answer, said) = run("peek");
    assert!(ok, "a closure that reads: {said}");
    assert_eq!(answer, "x\n1");
    assert!(
        fa::exists(dir.join(".loft/per-file/main/hdr/q.hdr")),
        "the library's header is there to place it from"
    );
    let (ok, answer, said) = run("bump");
    assert!(!ok, "a closure that writes ran: {answer}");
    assert!(
        said.contains("cannot write or mutate enclosing-scope variable 'bag'"),
        "{said}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-B-Copy`, `@FR-B-View` (loft#3021) — `c = o.a` stays a view of `o.a` only while nothing
/// writes that place, and a callee that hands its parameter to a function value may write it.
/// Which parameters a placed callee hands on is no fact its declaration shows, so its header
/// says it (`hands_on`), through a callee of its own as well: `us`, built alone, takes the
/// copies the whole build takes.  A function that hands nothing on carries no such line.
/// Answers by hand: `keeps` and `deep` answer the 1 that `o.a.n` held at the bind, `o` then
/// holds 9, and `reads` answers 9 + 1 with `o` unchanged.
/// @falsified-at the `hands_on` fact left out of the headers: `us`'s unit differs from its cut.
#[test]
fn a_placed_callee_answers_what_it_hands_to_a_function_value() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("hands_on");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/ap.loft",
            "pub struct In { pub n: integer }\n\npub struct Out { pub a: In, pub k: integer }\n\n\
             pub fn apply(k: integer, o: Out, f: fn(Out)) {\n  if k > 0 { f(o); }\n}\n\n\
             pub fn onward(o: Out, f: fn(Out)) {\n  apply(o.k, o, f);\n}\n\n\
             pub fn peek(o: Out) -> integer {\n  o.a.n + o.k\n}\n",
        ),
        (
            "lib/us.loft",
            "use ap;\n\nfn set(o: ap::Out) {\n  o.a.n = 9;\n}\n\n\
             pub fn keeps(o: ap::Out) -> integer {\n  c = o.a;\n  ap::apply(1, o, set);\n  c.n\n}\n\n\
             pub fn deep(o: ap::Out) -> integer {\n  c = o.a;\n  ap::onward(o, set);\n  c.n\n}\n\n\
             pub fn reads(o: ap::Out) -> integer {\n  c = o.a;\n  k = ap::peek(o);\n  k - o.k + c.n - c.n + 1\n}\n",
        ),
        (
            "whole.loft",
            "use us;\nuse ap;\n\nfn mk() -> ap::Out {\n  ap::Out { a: ap::In { n: 1 }, k: 1 }\n}\n\n\
             fn main() {\n  o = mk();\n  a = us::keeps(o);\n  p = mk();\n  b = us::deep(p);\n  \
             println(\"{a} {o.a.n} {b} {p.a.n} {us::reads(p)}\");\n}\n",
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
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "1 9 1 9 10");
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "us", &[]);
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`us`'s unit built alone differs from its cut, first at {first:?}"
    );
    let keys: String = fa::read_dir(dir.join("hdr"))
        .expect("read the headers")
        .into_iter()
        .map(|e| e.file_name().unwrap_or_default().to_string())
        .filter(|n| n.starts_with("ap.hdr") && n.ends_with(".keys"))
        .map(|n| fa::read_to_string(dir.join("hdr").join(n)).expect("read the keys"))
        .collect();
    let hands: Vec<&str> = keys.lines().filter(|l| l.contains(" hands_on ")).collect();
    assert_eq!(
        hands.len(),
        2,
        "`apply` and `onward` alone hand on: {hands:?}"
    );
    assert!(
        hands[0].ends_with(" hands_on 1") && hands[1].ends_with(" hands_on 0"),
        "each names the parameter it hands on: {hands:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-B-Copy`, `@FR-B-View` — whether a call may run a function value it reached is no fact of
/// the declaration, so the header of a placed function says it (`runs_unseen`), through a callee
/// of its own as well: `us`, built alone, takes the copies the whole build takes.  A function
/// that is handed one and runs none carries no such line.
/// Answers by hand: `ran` and `deep` answer the 1 that the item held at the bind, and `kept`
/// answers 1 + 9.
/// @falsified-at the `runs_unseen` fact left out of the headers: `us`'s unit differs from its
/// cut.
#[test]
fn a_placed_callee_answers_whether_it_runs_a_function_value() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("runs_unseen");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/ap.loft",
            "pub struct Item { pub n: integer }\n\npub struct Shelf { pub one: Item }\n\n\
             pub fn run(f: fn(integer), n: integer) {\n  f(n);\n}\n\n\
             pub fn below(f: fn(integer), n: integer) {\n  run(f, n);\n}\n\n\
             pub fn held(f: fn(integer), n: integer) -> integer {\n  n\n}\n",
        ),
        (
            "lib/us.loft",
            "use ap;\n\n\
             pub fn ran(s: ap::Shelf, f: fn(integer)) -> integer {\n  x = s.one;\n  ap::run(f, 9);\n  x.n\n}\n\n\
             pub fn deep(s: ap::Shelf, f: fn(integer)) -> integer {\n  x = s.one;\n  ap::below(f, 9);\n  x.n\n}\n\n\
             pub fn kept(s: ap::Shelf, f: fn(integer)) -> integer {\n  x = s.one;\n  a = ap::held(f, 9);\n  x.n + a\n}\n",
        ),
        (
            "whole.loft",
            "use us;\nuse ap;\n\nfn mk() -> ap::Shelf {\n  ap::Shelf { one: ap::Item { n: 1 } }\n}\n\n\
             fn main() {\n  s = mk();\n  h = us::kept(s, fn(n: integer) { s.one.n = n; });\n  \
             a = us::ran(s, fn(n: integer) { s.one.n = n; });\n  t = mk();\n  \
             b = us::deep(t, fn(n: integer) { t.one.n = n; });\n  \
             println(\"{h} {a} {s.one.n} {b} {t.one.n}\");\n}\n",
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
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "10 1 9 1 9");
    let (cut, alone) = unit_alone(loft, &dir, "whole.loft", "us", &[]);
    let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
    assert!(
        cut == alone,
        "`us`'s unit built alone differs from its cut, first at {first:?}"
    );
    let keys: String = fa::read_dir(dir.join("hdr"))
        .expect("read the headers")
        .into_iter()
        .map(|e| e.file_name().unwrap_or_default().to_string())
        .filter(|n| n.starts_with("ap.hdr") && n.ends_with(".keys"))
        .map(|n| fa::read_to_string(dir.join("hdr").join(n)).expect("read the keys"))
        .collect();
    let runs: Vec<&str> = keys
        .lines()
        .filter(|l| l.contains(" runs_unseen"))
        .collect();
    assert_eq!(runs.len(), 2, "`run` and `below` alone run one: {runs:?}");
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

/// `@FR-E-Place`, `@FR-F-Order` — a written place whose list a function of another file moves is
/// followed by a form that the caller's file asks for and the function's own file makes.
/// `user::run` writes four places beside such a call, and walks a list one removes from.
/// By hand, from `1,2,3`: `front` puts 9 in front and answers 5, for the element that held 1:
/// `9,5,2,3`; `cut` removes that front and answers 6, for the element that held 2: `5,6,3`; `turn`
/// reverses and answers 7, for the element that held 5, now last: `3,6,7`; the one the program
/// names, removed by `cut`, is gone, and its write lands nowhere: `6,7`.  `pick` moves nothing
/// for `0`, and 8 lands: `8,7`.  The walk meets 8, which `drop_at` removes, and then 7: 15.
/// @falsified-at 2484118f85: `user` built alone is refused, "a written place whose list a
/// function of another file moves".
#[test]
fn a_written_place_is_followed_through_a_function_of_another_file() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("list_forms");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/lists.loft",
            "pub struct Item { pub n: integer }\n\
             pub struct In { pub pad: integer, pub items: vector<Item> }\n\
             pub struct Box { pub tag: integer, pub d: In }\n\n\
             pub fn front(b: Box) -> integer { b.d.items.insert(0, Item { n: 9 }); 5 }\n\
             pub fn cut(b: Box, at: integer, v: integer) -> integer { b.d.items.remove(at); v }\n\
             pub fn turn(b: Box) -> integer { l = &b.d.items; l.reverse(); 7 }\n\
             pub fn pick(b: Box, k: integer) -> Item {\n  \
             if k > 0 { b.d.items.remove(0); }\n  Item { n: 8 }\n}\n",
        ),
        (
            "lib/user.loft",
            "use lists;\n\nfn shown(b: lists::Box) -> text { \"{[for x in b.d.items { x.n }]}\" }\n\n\
             pub fn run(b: lists::Box) -> text {\n  \
             b.d.items[0].n = lists::front(b);\n  out = shown(b);\n  \
             b.d.items[2].n = lists::cut(b, 0, 6);\n  out += shown(b);\n  \
             b.d.items[0].n = lists::turn(b);\n  out += shown(b);\n  \
             b.d.items[0].n = lists::cut(b, 0, 1);\n  out += shown(b);\n  \
             b.d.items[0] = lists::pick(b, 0);\n  out += shown(b);\n  \
             met = 0;\n  for x in b.d.items {\n    met += x.n;\n    \
             if x.n == 8 { _ = lists::cut(b, 0, 0); }\n  }\n  \"{out} {met}\"\n}\n",
        ),
        (
            "whole.loft",
            "use user;\nuse lists;\n\nfn main() {\n  b = lists::Box { tag: 4, d: lists::In { pad: 1, \
             items: [lists::Item { n: 1 }, lists::Item { n: 2 }, lists::Item { n: 3 }] } };\n  \
             println(\"{user::run(b)} {b.tag}\");\n}\n",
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
        "[9,5,2,3][5,6,3][3,6,7][6,7][8,7] 15 4",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for file in ["user", "lists"] {
        let (cut, alone) = unit_alone(loft, &dir, "whole.loft", file, &[]);
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{file}`'s unit built alone differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-E-Place` — a place behind a key whose value is known only when the program runs follows
/// its element through a function of a file built apart, and so does one moved by a function that
/// is handed on.  By hand: 5 lands in the element `add` pushed to position 1, `[9,5,2]`; the
/// insert under key 5 leaves the list of key 4 alone, and 5 lands at 0; the text and the enum
/// key likewise; `first` pushes again and 6 lands at 1; `still` moves nothing and 7 lands at 1.
/// @falsified-at e70a9cb6b2: the program prints `[5,1,2] [6,7,1,2][9,1,2][9,5,2][9,5,2]`, each
/// write behind a number key in the element that stands at the old position.
#[test]
fn a_place_behind_a_running_key_is_followed_through_a_function_of_another_file() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("open_keys");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/grid.loft",
            "pub enum Co { Red, Blue }\n\
             pub struct Row { pub n: integer }\n\
             pub struct Line { pub id: integer, pub items: vector<Row> }\n\
             pub struct Bag { pub name: text, pub items: vector<Row> }\n\
             pub struct Col { pub id: Co, pub items: vector<Row> }\n\
             pub struct Grid { pub s: sorted<Line[id]>, pub t: hash<Bag[name]>, pub c: hash<Col[id]> }\n\n\
             pub fn rows() -> vector<Row> { [Row { n: 1 }, Row { n: 2 }] }\n\
             pub fn add(g: Grid, i: integer) -> integer { g.s[i]!.items.insert(0, Row { n: 9 }); 5 }\n\
             pub fn add_t(g: Grid, k: text) -> integer { g.t[k]!.items.insert(0, Row { n: 9 }); 5 }\n\
             pub fn add_c(g: Grid, k: Co) -> integer { g.c[k]!.items.insert(0, Row { n: 9 }); 5 }\n\
             pub fn first(g: Grid) -> integer { add(g, 4) + 1 }\n\
             pub fn still(g: Grid) -> integer { len(g.s[4]!.items) + 3 }\n\
             pub fn hand(g: Grid, f: fn(Grid) -> integer) -> integer { f(g) }\n",
        ),
        (
            "lib/user.loft",
            "use grid;\n\nfn shown(l: vector<grid::Row>) -> text { \"{[for x in l { x.n }]}\" }\n\n\
             pub fn run(g: grid::Grid, k: integer, u: text, c: grid::Co) -> text {\n  \
             g.s[k]!.items[0]!.n = grid::add(g, k);\n  out = shown(g.s[4]!.items);\n  \
             g.s[k]!.items[0]!.n = grid::add(g, k + 1);\n  \
             g.t[u]!.items[1]!.n = grid::add_t(g, \"{u}\");\n  \
             g.c[c]!.items[1]!.n = grid::add_c(g, c);\n  \
             g.s[k]!.items[0]!.n = grid::hand(g, grid::first);\n  \
             g.s[k]!.items[1]!.n = grid::hand(g, grid::still);\n  \
             \"{out} {shown(g.s[4]!.items)}{shown(g.s[5]!.items)}{shown(g.t[u]!.items)}{shown(g.c[c]!.items)}\"\n}\n",
        ),
        (
            "whole.loft",
            "use user;\nuse grid;\n\nfn main() {\n  g = grid::Grid {\n    \
             s: [grid::Line { id: 4, items: grid::rows() }, grid::Line { id: 5, items: grid::rows() }],\n    \
             t: [grid::Bag { name: \"k\", items: grid::rows() }],\n    \
             c: [grid::Col { id: grid::Co::Blue, items: grid::rows() }]\n  };\n  \
             println(user::run(g, 4, \"k\", grid::Co::Blue));\n}\n",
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
        "[9,5,2] [9,7,5,2][9,1,2][9,1,5][9,1,5]",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for file in ["user", "grid"] {
        let (cut, alone) = unit_alone(loft, &dir, "whole.loft", file, &[]);
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{file}`'s unit built alone differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Visible` — the type of a slot that may be absent is the compiler's own, so it has no
/// visibility: a program builds into a `vector<Rec?>` of a library on its second run, when the
/// library comes from its header, as on its first.  A type the library keeps to itself stays
/// refused there, and one its functions made may be put in.
#[test]
fn a_slot_that_may_be_absent_takes_a_librarys_record_on_every_run() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("absent_slots");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/low.loft",
            r#"pub struct Rec { pub n: integer }
struct Hid { n: integer }
pub struct Parts { pub news: vector<Rec?>, pub hids: vector<Hid?> }
pub fn made(k: integer) -> Hid { Hid { n: k } }
pub fn show(p: Parts) -> text {
  "{[for r in p.news { r?.n ?? 0 }]} {[for h in p.hids { h?.n ?? 0 }]}"
}
"#,
        ),
        (
            "right.loft",
            r#"use low;
fn main() {
  p = low::Parts { news: [low::Rec { n: 7 }, null], hids: [low::made(3), null] };
  p.news += [low::Rec { n: 8 }];
  p.news[1] = low::Rec { n: 9 };
  p.hids += [low::made(4)];
  v: vector<low::Rec?> = [low::Rec { n: 5 }];
  println("{low::show(p)} {v[0]!.n}");
}
"#,
        ),
        (
            "wrong.loft",
            r#"use low;
fn main() {
  p = low::Parts { news: [], hids: [low::Hid { n: 3 }] };
  println("{low::show(p)}");
}
"#,
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = |program: &str| {
        loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .args(["--native", "--lib", "lib", program])
            .output()
            .expect("run loft")
    };
    for round in ["first", "second", "third"] {
        let out = run("right.loft");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "[7,9,8] [3,0,4] 5",
            "the {round} run: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let refused = run("wrong.loft");
        let said = String::from_utf8_lossy(&refused.stderr).into_owned()
            + &String::from_utf8_lossy(&refused.stdout);
        assert!(
            said.contains("`Hid` is not `pub` in `low`") && !said.contains("__nullable"),
            "the {round} run: {said}"
        );
    }
}

/// `@FR-F-Package` — the program's own file is no library of it where a library `use`s it: a program
/// and a library that `use` each other answer alike on every run, and the library is built again
/// when the program's file changed (loft#3757).  By hand: `inner` is 3 + 7, `twice(3)` is
/// (2 + 3) + 8 + 7 * 1000; with the constant at 8 they are 11 and 8013.
/// @falsified-at 816557a227: the second run wrote no code for the functions `q.loft` declares.
#[test]
fn a_library_that_uses_the_programs_own_file_is_built_once() {
    let loft = env!("CARGO_BIN_EXE_loft");
    for (flags, entry) in [
        (&["--native"][..], "fn main()"),
        (&["--tests", "--native"][..], "fn test_both()"),
    ] {
        let dir = scratch(&format!("own_file_used_{}", flags.len()));
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(&dir).expect("program dir");
        let q = |limit: u32| {
            format!(
                "use p;\npub const LIMIT = {limit};\n\
                 pub fn grow(a: text, b: integer) -> integer {{ len(a) + b }}\n\
                 pub fn inner() -> integer {{ grow(\"abc\", LIMIT) }}\n\
                 pub struct Fire {{ pub n: integer }}\n\
                 pub fn hit(f: Fire) -> integer {{ f.n }}\n\
                 {entry} {{ println(\"{{inner()}} {{p::twice(3)}}\"); }}\n"
            )
        };
        fa::write(dir.join("q.loft"), q(7)).expect("write q");
        fa::write(
            dir.join("p.loft"),
            "use q::*;\npub fn twice(n: integer) -> integer {\n  \
             grow(\"ab\", n) + hit(Fire { n: 8 }) + LIMIT * 1000\n}\n",
        )
        .expect("write p");
        let answers = |want: &str, run: &str| {
            let out = loft::platform::process::harness_command(loft)
                .current_dir(&dir)
                .args(flags)
                .arg("q.loft")
                .output()
                .expect("run loft");
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(
                said.lines().any(|l| l.trim() == want),
                "{flags:?}, the {run} run: {said}{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        for run in ["first", "second", "third"] {
            answers("10 7013", run);
        }
        fa::write(dir.join("q.loft"), q(8)).expect("edit q");
        for run in ["edited", "second edited"] {
            answers("11 8013", run);
        }
        let _ = fa::remove_dir_all(&dir);
    }
}

/// `@FR-E-Place` — a function of another file that calls itself in a write to one list, called
/// beside a write to another: both writes go to the element their index named, in a file built
/// alone too.  By hand: `three` inserts twice in `xs` and `ys` and once in `ds`, and 5 lands in the
/// element that held 1; `even` and `odd` insert 51 in `ds` and 40 in `xs`, and 7 lands where 4 stood.
/// @falsified-at 9d300ee36d: the program prints `[5,1,2,3]` first.
#[test]
fn a_function_that_calls_itself_is_followed_from_another_file() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("calls_itself");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/rec.loft",
            r#"pub struct D { pub n: integer }
pub struct E { pub ds: vector<D>, pub xs: vector<D>, pub ys: vector<D> }
pub fn three(e: E, k: integer) -> integer {
  e.xs.insert(0, D { n: 70 + k });
  e.ys.insert(0, D { n: 60 + k });
  if k <= 0 { e.ds.insert(0, D { n: 90 }); return 5; }
  e.ds[k - 1]!.n = three(e, k - 1);
  k * 10
}
pub fn even(e: E, k: integer) -> integer {
  e.ds.insert(0, D { n: 50 + k });
  if k <= 0 { return 8; }
  e.xs[0]!.n = odd(e, k - 1);
  9
}
pub fn odd(e: E, k: integer) -> integer {
  e.xs.insert(0, D { n: 40 + k });
  if k <= 0 { return 7; }
  e.ds[0]!.n = even(e, k - 1);
  6
}
pub fn lists() -> E {
  E { ds: [D { n: 1 }, D { n: 2 }, D { n: 3 }], xs: [D { n: 4 }, D { n: 5 }], ys: [D { n: 6 }, D { n: 7 }] }
}
"#,
        ),
        (
            "lib/user.loft",
            r#"use rec;

fn shown(v: vector<rec::D>) -> text { "{[for x in v { x.n }]}" }

fn all(e: rec::E) -> text { "{shown(e.ds)}{shown(e.xs)}{shown(e.ys)}" }

pub fn run() -> text {
  e = rec::lists();
  e.xs[1]!.n = rec::three(e, 1);
  g = rec::lists();
  g.ys[0]!.n = rec::even(g, 1);
  h = rec::lists();
  h.ds[1]!.n = rec::even(h, 1);
  "{all(e)} {all(g)} {all(h)}"
}
"#,
        ),
        (
            "whole.loft",
            "use user;\n\nfn main() { println(user::run()); }\n",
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
        "[90,5,2,3][70,71,4,10][60,61,6,7] [51,1,2,3][40,7,5][9,7] [51,1,9,3][40,7,5][6,7]",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for file in ["user", "rec"] {
        let (cut, alone) = unit_alone(loft, &dir, "whole.loft", file, &[]);
        let first = cut.lines().zip(alone.lines()).find(|(a, b)| a != b);
        assert!(
            cut == alone,
            "`{file}`'s unit built alone differs from its cut, first at {first:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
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
            "[package]\nname    = \"twice\"\nversion = \"0.1.0\"\nloft    = \">=2026.8.20260803\"\n\n\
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

/// `@FR-G-Companion` (@PLN249) — a method called on an interface's companion type in a
/// generic body resolves against the companion's bound when the interface's file is placed
/// from its header, as when it is parsed: the companion stays a bound holder, so the call
/// finds the stub its bound made.  The second build places `ifc` and `imp`.
/// Answers by hand: `pick` doubles `k`, and `ok` asks for more than 3: `k` 1 gives 2 (false),
/// `k` 7 gives 14 (true).
/// @falsified-at 83dd1c6a17: the second build refuses `r.ok()`, "generic type Db.Rows: field
/// access requires a concrete type".
#[test]
fn a_companion_type_keeps_its_bound_when_its_interface_is_placed() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("companion");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/ifc.loft",
            "pub interface Cur {\n  fn ok(self: Self) -> boolean\n}\n\n\
             pub interface Db {\n  type Rows: Cur\n  fn pick(self: Self) -> Self.Rows\n}\n",
        ),
        (
            "lib/imp.loft",
            "use ifc::*;\n\npub struct MyCur { pub n: integer }\n\
             pub fn ok(self: MyCur) -> boolean { self.n > 3 }\n\n\
             pub struct MyDb { pub k: integer }\n\
             pub fn pick(self: MyDb) -> MyCur { MyCur { n: self.k * 2 } }\n",
        ),
        (
            "main.loft",
            "use ifc::*;\nuse imp::*;\n\nfn check <D: Db> (d: D) -> boolean {\n  r = d.pick();\n  \
             r.ok()\n}\n\nfn main() {\n  println(\"a={check(MyDb { k: 1 })} b={check(MyDb { k: 7 })}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let first = build(loft, &dir);
    assert_eq!(first.answer, "a=false b=true");
    let second = build(loft, &dir);
    assert!(
        second.fronts.is_empty(),
        "the second build places every library: {:?}",
        second.fronts
    );
    assert_eq!(second.answer, "a=false b=true");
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

/// @C102 — a default run the C backend refuses runs interpreted however it was built: a
/// per-file build that placed a library from its header has no bodies for it, so the
/// command runs again as a whole build, which falls back and says so once.  Its library is
/// probed for its bridge symbols by the names a whole build gave them, so nothing more is
/// said.  The first build stores the state; the second places `lb`.
/// Answers by hand: `lb::twice(21)` is 42.
/// @falsified-at ae2d6a4153 with the fallback's condition put back to any headers directory:
/// the second run exits 2, "main: refused on request (LOFT_C_REFUSE)", and runs nothing.
#[test]
fn a_refused_per_file_build_runs_interpreted_with_its_libraries_whole() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("refused");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::write(
        dir.join("lib/lb.loft"),
        "pub fn twice(n: integer) -> integer { n * 2 }\n",
    )
    .expect("write a source");
    fa::write(
        dir.join("main.loft"),
        "use lb;\n\nfn main() {\n  println(\"answer {lb::twice(21)}\");\n}\n",
    )
    .expect("write a source");
    assert_eq!(build(loft, &dir).answer, "answer 42");
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_PER_FILE", "1")
        .env("LOFT_C_REFUSE", "main")
        .env("LOFT_NO_CACHE", "1")
        .args(["--lib", "lib", "main.loft"])
        .output()
        .expect("run loft");
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "the refused run interprets: {err}");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim_end(), "answer 42");
    assert_eq!(
        err.lines().collect::<Vec<_>>(),
        [
            "loft: the C backend does not carry this program yet: main: refused on request \
          (LOFT_C_REFUSE); running interpreted instead."
        ],
        "one line says why, and nothing else is said"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249 — a per-file build answers as the whole build does when a library file's own build
/// refuses a function the program never reaches: a library's unit roots every function another
/// file may call, so its build meets a refusal the program's whole build never makes.  The
/// whole build answers; with `--native` it runs the program natively.  The first build stores
/// the state, so the second runs the library's own build.
/// Answers by hand: `lb::twice(21)` is 42.
/// @falsified-at de6c01281b with the driver's arm for a refused library job exiting 1: exit 1,
/// nothing run.
#[test]
fn a_library_function_refused_but_never_reached_leaves_the_program_native() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("unreached");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::write(
        dir.join("lib/lb.loft"),
        "pub fn twice(n: integer) -> integer { n * 2 }\n\
         pub fn unused(n: integer) -> integer { n + 1 }\n",
    )
    .expect("write a source");
    fa::write(
        dir.join("main.loft"),
        "use lb;\n\nfn main() {\n  println(\"answer {lb::twice(21)}\");\n}\n",
    )
    .expect("write a source");
    // The first build stores the state; the switch re-keys the library's unit, whose own
    // build then refuses `unused`.
    assert_eq!(build(loft, &dir).answer, "answer 42");
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_PER_FILE", "1")
        .env("LOFT_C_REFUSE", "unused")
        .env("LOFT_NO_CACHE", "1")
        .args(["--native", "--lib", "lib", "main.loft"])
        .output()
        .expect("run loft");
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "the program runs: {err}");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim_end(), "answer 42");
    assert_eq!(err.trim(), "", "nothing is said");
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249, `@C170` (a build answers every program as the whole build does) — a header says
/// what its file's unit holds: a function its file's unit leaves out, because the C
/// refuses its reach and nothing the program runs reached it where the unit was built, is
/// carried by the header as refused (`c_refuses`).  A file built later that calls it is then
/// refused where the program reaches it, and the build answers as the whole build does,
/// instead of linking a unit that names a function no unit defines.  Every step runs under
/// `LOFT_C_REFUSE=unused`, so the units' inputs stay the same and only the edits move files:
/// the first build is whole and stores `lb`'s unit without `unused`; the edit of `lc` builds
/// it alone, with `lb` placed; the edit of `lb` builds it alone again, and its header carries
/// the refusal as before; the last edit of `lc` calls `unused` no more, and the program runs
/// natively.
/// Answers by hand: `lb::twice(21)` is 42; `lc::go(5)` is 5 + 100 = 105, then
/// `lb::unused(5) + 100` = 106 once `lc` calls `unused`.
/// @falsified-at 3d1f3023b6 with no refusal added to the header: the build of `lc` alone links
/// a unit that misses `n_unused_m…`, and `cc` rejects the program (exit 1).
#[test]
fn a_function_a_unit_leaves_out_is_refused_where_a_file_built_later_calls_it() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("left-out");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::write(
        dir.join("lib/lb.loft"),
        "pub fn twice(n: integer) -> integer { n * 2 }\n\
         pub fn unused(n: integer) -> integer { n + 1 }\n",
    )
    .expect("write a source");
    fa::write(
        dir.join("lib/lc.loft"),
        "use lb;\n\npub fn go(n: integer) -> integer { n + 100 }\n",
    )
    .expect("write a source");
    fa::write(
        dir.join("main.loft"),
        "use lb;\nuse lc;\n\nfn main() {\n  println(\"answer {lb::twice(21)} {lc::go(5)}\");\n}\n",
    )
    .expect("write a source");
    let run = |per_file: &str| {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", per_file)
            .env("LOFT_C_REFUSE", "unused")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .args(["--lib", "lib", "main.loft"])
            .output()
            .expect("run loft");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).trim_end().to_string(),
            String::from_utf8_lossy(&out.stderr).trim_end().to_string(),
        )
    };
    let native = (Some(0), "answer 42 105".to_string(), String::new());
    let refused = (
        Some(0),
        "answer 42 106".to_string(),
        "loft: the C backend does not carry this program yet: unused: refused on request \
         (LOFT_C_REFUSE); running interpreted instead."
            .to_string(),
    );
    assert_eq!(run("1"), native, "the first build, whole");
    edit(&dir, "lib/lc.loft", "n + 100", "lb::unused(n) + 100");
    assert_eq!(run("0"), refused, "the whole build");
    assert_eq!(run("1"), refused, "lc built alone, lb placed");
    edit(&dir, "lib/lb.loft", "n * 2", "n + n");
    assert_eq!(run("1"), refused, "lb built alone");
    edit(&dir, "lib/lc.loft", "lb::unused(n) + 100", "n + 100");
    assert_eq!(run("1"), native, "lc calls unused no more");
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249, `@C170` — a `#c_twin` placed from its file's header is still a twin where another
/// file's own build calls it: the C backend calls its C routine, which may take a float, a
/// binding's cannot (`Data::with_c_twins_bound`).  Read as a binding there, the call
/// `lw::scaled` makes is refused and `lw`'s unit leaves `scaled` out.  The first build is
/// whole; the edit of `lw` builds it alone with `lcshim` placed, and the program still builds
/// file by file: `lw`'s unit is compiled again.
/// Answers by hand: `twin_scale(1.25, 6)` is 7.5, plus 1.0 is 8.5, then plus 2.0 is 9.5.
/// @falsified-at 3d1f3023b6 with a placed twin read as a binding: `lw`'s build alone refuses
/// `twin_scale`, and the program is built whole (no unit compiled).
#[test]
fn a_placed_c_twin_takes_a_float_where_a_file_built_alone_calls_it() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed-twin");
    let _ = fa::remove_dir_all(&dir);
    let pkg = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/c_abi/pkg/lcshim");
    fa::create_dir_all(dir.join("lib/lcshim/src")).expect("package dir");
    for file in [
        "loft.toml",
        "src/lcshim.loft",
        "src/lc_shim.c",
        "src/lc_shim_two.c",
    ] {
        fa::copy(pkg.join(file), dir.join("lib/lcshim").join(file)).expect("copy the package");
    }
    fa::write(
        dir.join("lib/lw.loft"),
        "use lcshim;\n\npub fn scaled(x: float, k: integer) -> float { \
         lcshim::twin_scale(x, k) + 1.0 }\n",
    )
    .expect("write a source");
    // The factor comes from the run, so no call is folded at compile time.
    fa::write(
        dir.join("main.loft"),
        "use lw;\n\nfn main() {\n  k = if ticks() >= 0 { 6 } else { 3 };\n  \
         println(\"answer {lw::scaled(1.25, k)}\");\n}\n",
    )
    .expect("write a source");
    assert_eq!(build(loft, &dir).answer, "answer 8.5");
    edit(&dir, "lib/lw.loft", "+ 1.0", "+ 2.0");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "answer 9.5");
    assert_eq!(step.fronts, ["lib/lw.loft"]);
    assert!(
        step.compiled.iter().any(|f| f == "lib/lw.loft"),
        "built file by file: {:?}",
        step.compiled
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249 — a library file built apart and placed links everything its unit needs from the
/// program's link unit, as the whole build does: a type only its bodies make (a `hash<S[k]>`
/// local) is made by the link build from the recipe the unit carries; a type's `operator drop`,
/// never `pub`, is the file's to define, since every file holding the type ends it (`@FR-Op-Hook`,
/// `@FR-Op-Name`); and a
/// declared binding to a native the binary carries, or to a C function (`#c`), is wrapped in
/// the file's unit.  The first
/// build parses every file, so the units it stores hold what `main` reached; an edit of the
/// library's body then builds its unit in a process of its own, which no `main` reaches.
/// Answers by hand: with no peer `send` reports false; `[3, 1, 3, 2, 1]` holds 3 distinct
/// values; `r` holds 7 and is dropped when `main` ends; `labs(-5)` is 5.
/// @falsified-at e1b3690359 three ways at once, each named by the link: the link build making no
/// type from a recipe (`loft_tp_hash<nb::Seen>[0]` undefined), an operator not callable elsewhere
/// (`t_3Res__drop_m7d76a2c2` undefined), a native binding rooted only with a body
/// (`n_send_m7d76a2c2` undefined).  @falsified-at e8d82d03a2 with a `#c` binding not rooted:
/// `n_magnitude_m7d76a2c2` undefined.
#[test]
fn a_placed_library_links_its_body_types_operators_and_native_bindings() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("links");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib/nb/src")).expect("lib dir");
    fa::write(
        dir.join("lib/nb/loft.toml"),
        "[package]\nname = \"nb\"\nversion = \"0.0.1\"\n\n[library]\nentry = \"src/nb.loft\"\n\n\
         [native]\nin_binary = true\n",
    )
    .expect("write a manifest");
    fa::write(
        dir.join("lib/nb/src/nb.loft"),
        "pub fn send(msg: text) -> boolean;\n#native \"n_kernel_client_send\"\n\n\
         pub fn magnitude(n: integer) -> integer;\n#c \"labs\" \"long(long)\"\n\n\
         struct Seen { ix: integer }\n\n\
         pub fn distinct(v: vector<integer>) -> integer {\n  seen: hash<Seen[ix]> = [];\n  \
         n = 0;\n  for x in v {\n    if !seen[x] {\n      seen += [Seen{ix: x}];\n      \
         n += 1;\n    }\n  }\n  n\n}\n\n\
         pub struct Res { pub n: integer }\n\n\
         operator drop(self: Res) { println(\"drop {self.n}\"); }\n\n\
         pub fn res(n: integer) -> Res { Res{n: n} }\n",
    )
    .expect("write a source");
    fa::write(
        dir.join("main.loft"),
        "use nb;\n\nfn main() {\n  println(\"sent {nb::send(\"1:x\")}\");\n  \
         println(\"distinct {nb::distinct([3, 1, 3, 2, 1])}\");\n  r = nb::res(7);\n  \
         println(\"res {r.n}\");\n  println(\"magnitude {nb::magnitude(-5)}\");\n}\n",
    )
    .expect("write a source");
    let want = "sent false\ndistinct 3\nres 7\nmagnitude 5\ndrop 7";
    assert_eq!(build(loft, &dir).answer, want, "the first build");
    edit(&dir, "lib/nb/src/nb.loft", "n += 1;", "n = n + 1;");
    let apart = build(loft, &dir);
    assert_eq!(
        apart.fronts,
        ["lib/nb/src/nb.loft"],
        "the edit builds the library apart"
    );
    assert_eq!(apart.answer, want, "the build that places the library");
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249 — a library file's own build reads its package's manifest, as any lookup of the file
/// does: a `#c` binding of a package with `[c] optional-libs` is resolved when first called,
/// so a symbol of an optional library this host lacks, in a function the program never calls,
/// leaves the program to link and run.  An edit of the library after the first build builds
/// its unit in a process of its own.
/// Answers by hand: `ob::twice(21)` is 42.
/// @falsified-at e1b3690359 with the library process not reading the manifest of the file it
/// binds by path: `loft_absent_guard_sym` undefined at the link.
#[test]
fn a_library_built_apart_binds_its_optional_c_library_lazily() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("optional");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib/ob/src")).expect("lib dir");
    fa::write(
        dir.join("lib/ob/loft.toml"),
        "[package]\nname = \"ob\"\nversion = \"0.0.1\"\n\n[library]\nentry = \"src/ob.loft\"\n\n\
         [c]\noptional-libs = \"libloft_absent_guard.so.1\"\n",
    )
    .expect("write a manifest");
    fa::write(
        dir.join("lib/ob/src/ob.loft"),
        "fn absent(n: integer) -> integer;  #c \"loft_absent_guard_sym\" \"int(int)\"\n\n\
         pub fn probe(n: integer) -> integer { absent(n) }\n\n\
         pub fn twice(n: integer) -> integer { n * 2 }\n",
    )
    .expect("write a source");
    fa::write(
        dir.join("main.loft"),
        "use ob;\n\nfn main() {\n  println(\"answer {ob::twice(21)}\");\n}\n",
    )
    .expect("write a source");
    assert_eq!(build(loft, &dir).answer, "answer 42", "the first build");
    edit(&dir, "lib/ob/src/ob.loft", "{ n * 2 }", "{ 2 * n }");
    let apart = build(loft, &dir);
    assert_eq!(
        apart.fronts,
        ["lib/ob/src/ob.loft"],
        "the edit builds the library apart"
    );
    assert_eq!(
        apart.answer, "answer 42",
        "the build that places the library"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `(@PLN249)` — a library file has one name by whatever path the program reached it: a
/// dependency its manifest declares beside the package (`../lib/proc`), or through a link, is
/// built alone after an edit.  A header that kept the path's own spelling never matched the name
/// the next build gives the file, so every build began anew.
/// Answers by hand: 2 * 2 is 4, and 3 * 2 is 6.
/// @falsified-at e055b490ed: the edit builds no library file apart, by either path.
#[test]
fn a_dependency_reached_by_another_path_is_built_apart_after_an_edit() {
    let loft = env!("CARGO_BIN_EXE_loft");
    for way in ["../lib/proc", "deps/proc"] {
        let dir = scratch("other_path");
        let _ = fa::remove_dir_all(&dir);
        for d in ["pk/src", "pk/deps", "lib/proc/src"] {
            fa::create_dir_all(dir.join(d)).expect("a source dir");
        }
        let manifest = |name: &str| {
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n\
                 [library]\nentry = \"src/{name}.loft\"\n"
            )
        };
        for (file, text) in [
            (
                "pk/loft.toml",
                format!(
                    "{}\n[dependencies]\nproc = {{ path = \"{way}\" }}\n",
                    manifest("pk")
                ),
            ),
            ("lib/proc/loft.toml", manifest("proc")),
            (
                "lib/proc/src/proc.loft",
                "pub fn two() -> integer { 2 }\n".to_string(),
            ),
            (
                "pk/src/pk.loft",
                "use proc;\n\npub fn four() -> integer { proc::two() * 2 }\n".to_string(),
            ),
            (
                "pk/main.loft",
                "use pk;\n\nfn main() {\n  println(\"answer {pk::four()}\");\n}\n".to_string(),
            ),
        ] {
            fa::write(dir.join(file), text).expect("write a source");
        }
        if way == "deps/proc"
            && !fa::symlink_if_allowed(dir.join("lib/proc"), dir.join("pk/deps/proc"))
                .expect("a link")
        {
            continue;
        }
        let program = dir.join("pk");
        assert_eq!(build(loft, &program).answer, "answer 4", "{way}: the first");
        edit(&dir, "lib/proc/src/proc.loft", "{ 2 }", "{ 3 }");
        let apart = build(loft, &program);
        assert_eq!(apart.fronts.len(), 1, "{way}: {:?}", apart.fronts);
        assert!(
            apart.fronts[0].ends_with("lib/proc/src/proc.loft"),
            "{way}: {:?}",
            apart.fronts
        );
        assert_eq!(apart.answer, "answer 6", "{way}: the edited");
        let _ = fa::remove_dir_all(&dir);
    }
}

/// @PLN249 — the units of one link agree on the context's layout: no field of `loft_cx` hangs
/// on a switch the C writer sets in a unit's own text (`#define LOFT_…`), since a per-file link
/// joins units written by different builds — a test program's text sets `LOFT_HALT_RELEASE`, a
/// unit that binds a component sets `LOFT_FFI`, and a library unit written by a program build
/// sets neither.  Every field after such a field moves, and the units read each other's
/// context at the wrong offsets (a crash in gridmesh's transient arena under `loft test`).  A
/// switch every unit of a link writes alike is no hazard: the call-depth cap
/// (`LOFT_MAX_CALL_DEPTH`, by tier) and a hosted artifact's, which is one unit (`LOFT_HOSTED`).
/// @falsified-at e1b3690359 with the held frames back under `#if defined(LOFT_HALT_RELEASE)`:
/// the scan names that line.
#[test]
fn no_field_of_the_context_hangs_on_a_switch_a_unit_sets_in_its_text() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut in_text: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for e in fa::read_dir(root.join("src/c")).expect("src/c") {
        let name = fa::file_name(&e).unwrap_or_default();
        if !name.ends_with(".rs") {
            continue;
        }
        let text = fa::read_to_string(root.join("src/c").join(&name)).expect("read a writer");
        for part in text.split("#define ").skip(1) {
            let word: String = part
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if word.starts_with("LOFT_") {
                in_text.insert(word);
            }
        }
    }
    assert!(
        in_text.contains("LOFT_FFI"),
        "the scan finds the writer's switches"
    );
    let header = fa::read_to_string(root.join("src/c/loft_cx.h")).expect("read loft_cx.h");
    let body = header
        .split_once("\nstruct loft_cx {\n")
        .and_then(|(_, b)| b.split_once("\n};\n"))
        .map(|(b, _)| b)
        .expect("struct loft_cx");
    let whole_link = ["LOFT_MAX_CALL_DEPTH", "LOFT_HOSTED"];
    let mut found = Vec::new();
    for line in body
        .lines()
        .filter(|l| l.starts_with("#if") || l.starts_with("#elif"))
    {
        for word in line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if in_text.contains(word) && !whole_link.contains(&word) {
                found.push(format!("{word}: {line}"));
            }
        }
    }
    assert!(
        found.is_empty(),
        "context fields under a unit's own switch: {found:?}"
    );
}

/// @PLN249 — builds of one program in one directory at once each link a whole program: the
/// per-file state (headers, units, job directories) is the program's, a cold build clears it,
/// and a build that ran while another cleared it read a header directory that was gone.  The
/// builds take turns on it; each answers.  Every round starts cold, with no state.
/// Answers by hand: `twice(21)` is 42.
/// @falsified-at a551a6abf9 with no lock taken: three runs of three failed, each in a round where
/// a build read `.loft/per-file/main/hdr` after another removed it.
#[test]
fn builds_of_one_program_at_once_each_answer() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("race");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).unwrap();
    fa::write(
        dir.join("lib/rl.loft"),
        "pub fn twice(n: integer) -> integer { n * 2 }\n",
    )
    .unwrap();
    fa::write(
        dir.join("main.loft"),
        "use rl;\n\nfn main() {\n    println(\"answer {rl::twice(21)}\");\n}\n",
    )
    .unwrap();
    let mut bad = Vec::new();
    for round in 0..3 {
        let _ = fa::remove_dir_all(dir.join(".loft"));
        let runs: Vec<_> = (0..8)
            .map(|_| {
                loft::platform::process::harness_command(loft)
                    .current_dir(&dir)
                    .env("LOFT_PER_FILE", "1")
                    .env_remove("LOFT_NATIVE_CACHE_DIR")
                    .arg("--native")
                    .arg("--lib")
                    .arg("lib")
                    .arg("main.loft")
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .expect("start loft --native")
            })
            .collect();
        for child in runs {
            let out = child.wait_with_output().expect("wait for loft");
            let stdout = String::from_utf8_lossy(&out.stdout);
            if !out.status.success() || stdout.trim() != "answer 42" {
                bad.push(format!(
                    "round {round}: [{}] {} {}",
                    out.status,
                    stdout.trim(),
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
        }
    }
    let _ = fa::remove_dir_all(&dir);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// @PLN249, `@FR-L-Narrow` — a narrow vector only a placed library's body makes links: its
/// unit carries the recipe of the element's raw narrow type (`vector<u16>` holds `ShortRaw`
/// elements), and the link build makes it from that.  The edit after the first build builds the
/// library apart, which no `main` reaches.  Answers by hand: `0 + 3 + 6 + 9` is 18.
/// @falsified-at c414435b13 with no `ShortRaw` arm in the recipe writer: `loft_tp_main__vector_…ShortRaw…`
/// undefined at the link.
#[test]
fn a_placed_library_links_a_narrow_vector_its_body_makes() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("raw");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).unwrap();
    fa::write(
        dir.join("lib/rw.loft"),
        "pub fn spread(n: integer) -> integer {
    v: vector<u16> = [];
    for i in 0..n { v += [((i * 3) & 65535) as u16]; }
    t = 0;
    for x in v { t += x; }
    t
}
",
    )
    .unwrap();
    fa::write(
        dir.join("main.loft"),
        "use rw;\n\nfn main() {\n    println(\"spread {rw::spread(4)}\");\n}\n",
    )
    .unwrap();
    assert_eq!(build(loft, &dir).answer, "spread 18", "the first build");
    edit(&dir, "lib/rw.loft", "t += x;", "t = t + x;");
    let apart = build(loft, &dir);
    assert_eq!(
        apart.fronts,
        ["lib/rw.loft"],
        "the edit builds the library apart"
    );
    assert_eq!(
        apart.answer, "spread 18",
        "the build that places the library"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Recv` (loft#2970) — a library's generic method on a type of another file is a member of
/// that type in a program that places the library from its header, as in the one that parses it.
/// The first build writes the header; the edit of the program makes the second one place it.
/// Beside the generator's method: one bounded, one name on two receivers, and a plain method,
/// which was placed all along (the control).
/// Answers by hand: the first 2 of 1, 2, 3, … joined are `12`; the largest of 3, 9, 4 is 9; one
/// element and three items; 4 doubled is 8.
/// @falsified-at 4f8ea80fb8: the second build answered `Unknown field iterator<integer>.take`.
#[test]
fn a_placed_librarys_generic_methods_are_members_of_their_receivers() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("generic-member");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::write(
        dir.join("lib/it.loft"),
        "pub fn count_from(start: integer) -> iterator<integer> {
  i = start;
  #ends \"the reader stops\"
  while true { yield i; i += 1; }
}
pub fn take<T>(self: iterator<T>, n: integer) -> iterator<T> {
  i = 0;
  #ends \"after n\"
  while i < n { x = self#next ?? break; yield x; i += 1; }
}
pub fn largest<T: Ordered>(self: vector<T>) -> T? {
  m: T? = null;
  for x in self { if m == null || x > m! { m = x; } }
  m
}
pub fn count_of<T>(self: vector<T>) -> integer { len(self) }
pub fn count_of<T>(self: iterator<T>) -> integer {
  n = 0;
  #ends \"self ends\"
  for _ in self { n += 1; }
  n
}
pub fn twice(self: integer) -> integer { self * 2 }
",
    )
    .expect("write a source");
    fa::write(
        dir.join("main.loft"),
        "use it::*;

fn main() {
  s = \"\";
  #ends \"take ends\"
  for x in count_from(1).take(2) { s += \"{x}\"; }
  println(\"{s} {[3, 9, 4].largest() ?? 0} {[7].count_of()} {count_from(1).take(3).count_of()} {4.twice()}\");
}
",
    )
    .expect("write a source");
    assert_eq!(build(loft, &dir).answer, "12 9 1 3 8", "the first build");
    edit(&dir, "main.loft", "println(\"{s}", "println(\"again {s}");
    let placed = build(loft, &dir);
    assert_eq!(
        placed.answer, "again 12 9 1 3 8",
        "the build that places the library"
    );
    assert!(
        placed.parsed.is_empty(),
        "the library was parsed, not placed: {:?}",
        placed.parsed
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249 — a plain `--check` builds nothing native (it ends at its "ok" before any C is
/// written), so it prepares no per-file build: no library file is built apart and no per-file
/// state is written.  A check that asks for the native build (`--check --native`) builds per
/// file, as a run does, and writes that state: the control, so the directory this reads
/// cannot be absent for both.
/// Answers by hand: `lk::twice(21)` is 42, both checks print "ok".
/// @falsified-at bcf5460757 with a plain check per file: "a plain --check wrote per-file
/// state".
#[test]
fn a_plain_check_prepares_no_per_file_build() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("plain-check");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::write(
        dir.join("lib/lk.loft"),
        "pub fn twice(n: integer) -> integer { n * 2 }\n",
    )
    .expect("write a source");
    fa::write(
        dir.join("main.loft"),
        "use lk;\n\nfn main() {\n  println(\"{lk::twice(21)}\");\n}\n",
    )
    .expect("write a source");
    let check = |native: bool| {
        let mut cmd = loft::platform::process::harness_command(loft);
        cmd.current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env("LOFT_TRACE_PER_FILE", "1")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .arg("--check");
        if native {
            cmd.arg("--native");
        }
        let run = cmd
            .args(["--lib", "lib", "main.loft"])
            .output()
            .expect("run loft --check");
        let err = String::from_utf8_lossy(&run.stderr).to_string();
        assert!(run.status.success(), "the check failed: {err}");
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "ok");
        fa::exists(dir.join(".loft/per-file"))
    };
    assert!(!check(false), "a plain --check wrote per-file state");
    assert!(
        check(true),
        "--check --native builds per file (the control)"
    );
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

/// `@FR-G-Mono` (@PLN249) — a body other files' units copy, a generic's or that of a function
/// with a `&text` parameter handed a field, names the same functions, constants and types in
/// every program that places its file: each is a number of the program that wrote the header.
/// `b` declares functions of the shapes `q` names, so a number left as written lands on one.
/// Built, `b` used before `q`, `q` edited, and `b` left out again; the library is placed, never
/// parsed again.  Answers by hand, at `n` = 4: `num` triples (12), so `lib(…)` lines read
/// value 12, `if` 12, field 12, element 12, par 12 + 3, constant 6 + 4, record constant 3 + 4,
/// captures 4 + 2, overload 4 + 1, keyed 4, type 7 (`integer`), format 2; `put` appends 12
/// and 6 + 1.  `drop 7` is the hook of the record `hook` lets go.
/// @falsified-at 6d412263e4: the build with `b` used fails (`shown`: *Cannot format type
/// unknown*); a library of `pick` alone built, and answered 104, the function before `num`.
#[test]
fn a_travelling_body_names_what_it_named_in_every_program() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("travelling_numbers");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let main = "use q;\nstruct Mine { a: text }\nfn main() {\n  \
         println(\"{q::value(true, 4)} {q::pick(true, 4)} {q::field(true, 4)} {q::element(true, 4)} {q::workers(true, 4)}\");\n  \
         println(\"{q::table(true, 4)} {q::record(true, 4)} {q::captures(true, 4)} {q::overload(4)} {q::keyed(true, 4)}\");\n  \
         println(\"{q::typed(4)} {q::shown(4)} {q::hook(true, 4)}\");\n  \
         m = Mine { a: \"s\" };\n  q::put(m.a, 4);\n  println(m.a);\n}\n";
    let files = [
        (
            "lib/b.loft",
            "pub struct Other { z: text }\npub fn b0(n: integer) -> integer { n }\n\
             fn show(x: integer) -> integer { x + 5000 }\nfn show(x: text) -> integer { 6000 + len(x) }\n",
        ),
        (
            "lib/q.loft",
            "struct Pk { a: integer, b: text }\nstruct Held { f: fn(integer) -> integer }\n\
             struct Gone { z: integer }\noperator drop(self: Gone) { println(\"drop {self.z}\"); }\n\
             const TAB = [5, 6, 7];\nconst ONE = Pk { a: 3, b: \"q\" };\n\
             fn a1(n: integer) -> integer { n + 100 }\nfn num(n: integer) -> integer { n * 3 }\n\
             fn a2(n: integer) -> integer { n + 700 }\n\
             fn show(x: integer) -> integer { x + 1 }\nfn show(x: text) -> integer { len(x) }\n\
             fn show<T: Printable>(x: T) -> integer { 40 + len(\"{x}\") }\n\
             pub fn value<T>(x: T, n: integer) -> integer { f = num; f(n) }\n\
             pub fn pick<T>(x: T, n: integer) -> integer { f = if n > 100 { a1 } else { num }; f(n) }\n\
             pub fn field<T>(x: T, n: integer) -> integer { h = Held { f: num }; h.f(n) }\n\
             pub fn element<T>(x: T, n: integer) -> integer { v = [num, a2]; v[0](n) }\n\
             pub fn workers<T>(x: T, n: integer) -> integer { s = 0; for i in [n, 1] par(r = num(i), 2) { s += r; } s }\n\
             pub fn table<T>(x: T, n: integer) -> integer { TAB[1] + n }\n\
             pub fn record<T>(x: T, n: integer) -> integer { ONE.a + n }\n\
             pub fn captures<T>(x: T, n: integer) -> integer { v = [n, n]; f = fn(k: integer) -> integer { len(v) + k }; f(n) }\n\
             pub fn overload<T: Printable>(x: T) -> integer { show(x) }\n\
             pub fn keyed<T>(x: T, n: integer) -> integer { h: hash<Pk[b]> = [Pk { a: n, b: \"k\" }]; h[\"k\"]!.a }\n\
             pub fn typed<T>(x: T) -> integer { len(type_name(x)) }\n\
             pub fn shown<T: Printable>(x: T) -> integer { len(\"{x}{x}\") }\n\
             pub fn hook<T>(x: T, n: integer) -> integer { { d = Gone { z: n }; d.z = 7; } n }\n\
             pub fn put(o: &text, n: integer) { f = num; v = [Pk { a: n, b: \"\" }]; o += \"{f(n)}{TAB[1] + len(v)}\"; }\n",
        ),
        ("main.loft", main),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let want = "12 12 12 12 15\n10 7 6 5 4\ndrop 7\n7 2 4\ns127";
    let step = build(loft, &dir);
    assert_eq!(step.answer, want, "first built");
    for (at, file, from, to) in [
        ("another file used", "main.loft", "use q;", "use b;\nuse q;"),
        ("the library edited", "lib/q.loft", "n + 700", "n + 701"),
        ("that file left out", "main.loft", "use b;\n", ""),
    ] {
        edit(&dir, file, from, to);
        let step = build(loft, &dir);
        assert_eq!(step.answer, want, "{at}");
        assert!(
            !step.parsed.iter().any(|f| f.starts_with("q ")),
            "{at}: files parsed, not placed: {:?}",
            step.parsed
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-G-Mono`, `@FR-F-Read` (@PLN249) — what a placed library reads of a type is the
/// program's, whichever program built its unit: the parse table and the search by name are the
/// link unit's, and a lambda of a generic's instance is compiled by each program that calls it.
/// `p` and `r` both make `q::held`'s lambda for `integer`; `b` declares types and functions, so
/// every number moves with it.  Built, `b` used first, `q` edited, `b` left out again; `q` is
/// placed each time.  Answers by hand: `plain` parses 4; `held(1, n)` is `num(n)` = 3n, plus
/// one element, plus `d.z` = n, so 17 at 4 and 21 at 5, each `d` let go once; `read` is
/// 4 + 1; `rows` sums 2 + 3 and counts 2; `named` adds the lengths of `a` and `bc` to 1; `Bt`
/// has two fields once `b` is there and is no type without it.
/// @falsified-at 6c79227c55: with `b` used, `held` does not link; without `p` and `r`, `plain`
/// and `read` answer null and `known` 0.
#[test]
fn a_placed_library_reads_the_programs_types_whoever_calls_it() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("travelling_types");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/b.loft",
            "pub struct Bs { z: text }\npub struct Bt { y: vector<Bs>, x: integer }\n\
             pub fn b0(n: integer) -> integer { n }\n",
        ),
        (
            "lib/q.loft",
            "struct Pq { v: integer }\nstruct Dr { z: integer }\n\
             operator drop(self: Dr) { println(\"drop {self.z}\"); }\n\
             fn a1(n: integer) -> integer { n + 700 }\n\
             fn num(n: integer) -> integer { n * 3 }\n\
             fn both(n: integer) -> iterator<integer> { yield n; yield n + 1; }\n\
             pub fn plain() -> integer { p = Pq.parse(\"{{v:4}}\"); p.v }\n\
             pub fn known(n: const text) -> integer { t = type_named(n); if t == null { 0 } else { len(t!.fields) } }\n\
             pub fn held<T>(x: T, n: integer) -> integer { v = [n]; d = Dr { z: n }; f = fn(k: integer) -> integer { num(k) + len(v) + d.z }; f(n) }\n\
             pub fn read<T>(x: T, n: integer) -> integer { p = Pq.parse(\"{{v:4}}\"); p.v + n }\n\
             pub fn rows<T>(v: vector<T>, n: integer) -> integer { s = 0; for e in v { s += 1; } for i in both(n) { s += i; } s }\n\
             pub fn named<T>(x: T, n: integer) -> integer { for f in x#fields { n += len(f.name); } n }\n",
        ),
        (
            "lib/p.loft",
            "use q;\nstruct Mp { a: integer, bc: integer }\n\
             pub fn go() -> text { \"{q::held(3, 4)} {q::read(1, 1)} {q::rows([true, false], 2)} {q::named(Mp { a: 1, bc: 2 }, 1)}\" }\n",
        ),
        (
            "lib/r.loft",
            "use q;\npub fn go() -> text { \"{q::held(3, 5)} {q::read(\"t\", 1)}\" }\n",
        ),
        (
            "main.loft",
            "use p;\nuse r;\nuse q;\nfn main() {\n  println(p::go());\n  println(r::go());\n  \
             println(\"{q::plain()} {q::known(\"Bt\")}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let want = |fields: u8| format!("drop 4\n17 5 7 4\ndrop 5\n21 5\n4 {fields}");
    let step = build(loft, &dir);
    assert_eq!(step.answer, want(0), "first built");
    for (at, file, from, to, fields) in [
        (
            "another file used",
            "main.loft",
            "use p;",
            "use b;\nuse p;",
            2,
        ),
        ("the library edited", "lib/q.loft", "n + 700", "n + 701", 2),
        ("that file left out", "main.loft", "use b;\n", "", 0),
    ] {
        edit(&dir, file, from, to);
        let step = build(loft, &dir);
        assert_eq!(step.answer, want(fields), "{at}");
        assert!(
            !step.parsed.iter().any(|f| f.starts_with("q ")),
            "{at}: files parsed, not placed: {:?}",
            step.parsed
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-Art-Key` — an operand of a body that travels may hold a flag in the type number's top bit
/// (a source given away, a linked group's view): the header names the type under it, and the
/// program that places the file writes the flag back beside its own number.  `b` before `q` moves
/// every type.  By hand: `x.next` is `mk(5)`, 5 then 6; the hash is emptied and filled with one.
/// @falsified-at cb070dee8c: "no type ?32870 (in n_two)", the number with its flag.
#[test]
fn a_travelling_body_keeps_the_flag_beside_a_type_number() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("flagged");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    for (name, text) in [
        (
            "lib/b.loft",
            "pub struct Bs { z: text }\npub struct Bt { z: vector<Bs>, w: hash<Bs[z]> }\n\
             pub fn b1(n: integer) -> integer { t = Bt { z: [Bs { z: \"a\" }] }; n + len(t.z) }\n",
        ),
        (
            "lib/q.loft",
            r#"pub struct N { v: integer, next: N? }
struct Pk { a: integer, b: text }
struct Two { m: hash<Pk[b]>, s: sorted<Pk[a]> }
fn mk(n: integer) -> N { N { v: n, next: N { v: n + 1 } } }
pub fn two(o: &text, n: integer) {
  x = N { v: 1, next: mk(n) };
  x.next = mk(n + 1);
  t = Two { m: [Pk { a: n, b: "k" }] };
  t.m = [];
  t.m += [Pk { a: 7, b: "z" }];
  o += "{x.next!.v} {x.next!.next!.v} {len(t.m)} {t.m["z"]!.a}";
}
"#,
        ),
    ] {
        fa::write(dir.join(name), text).expect("write a source");
    }
    for (used, more, want) in [
        ("", "", "s5 6 1 7"),
        ("use b;\n", " println(\"{b::b1(1)}\");", "s5 6 1 7\n2"),
    ] {
        let main = format!(
            "{used}use q;\nstruct M {{ a: text }}\nfn main() {{ m = M {{ a: \"s\" }}; \
             q::two(m.a, 4); println(m.a);{more} }}\n"
        );
        fa::write(dir.join("main.loft"), &main).expect("write the program");
        assert_eq!(build(loft, &dir).answer, want, "with `{used}`");
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (@PLN249) — a library's unit holds no number of the program it was built
/// for: written fresh by a program that uses `q` alone and by one that uses `b` before it, which
/// moves every function and type, the unit is the same text.  A number left in it is read by
/// another program as whatever that program gave the number to, mostly without a word.
/// One body per way a body reads a function, a constant, a type or its rows.  Two things may
/// differ: a generator's frame carries its function's number in names only this unit uses
/// (`unnumbered`), and `type_of` reads rows the unit holds beside the numbers it asks them by,
/// so it has no body here.
/// @falsified-at 6c79227c55: `loft_drop_enter`'s type and the parse table differ.  6d412263e4: a
/// unit with `f_castv` alone differs in the parse table (loft#3233: a text cast to a vector
/// answered an empty one once another file declared a type).
#[test]
fn a_librarys_unit_holds_no_number_of_the_program_it_was_built_for() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let unit = |used: &str| -> String {
        let dir = scratch(&format!("numbers{}", used.len()));
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(dir.join("lib")).expect("lib dir");
        for (name, text) in [
            (
                "lib/b.loft",
                "pub struct Bs { z: text }\npub struct Bt { z: vector<Bs> }\n\
                 pub fn b1(n: integer) -> integer { n }\n\
                 pub fn b2(x: const Bt) -> text { \"{x}\" }\n",
            ),
            ("lib/q.loft", EVERY_READ),
            (
                "main.loft",
                &format!("{used}use q;\nfn main() {{ println(\"{{q::f_lam(4)}}\"); }}\n"),
            ),
        ] {
            fa::write(dir.join(name), text).expect("write a source");
        }
        assert_eq!(build(loft, &dir).answer, "12", "with `{used}`");
        let units = dir.join(".loft/per-file/main/units");
        let of_q = fa::read_dir(&units)
            .expect("the stored units")
            .into_iter()
            .find(|p| fa::file_name(p).is_some_and(|n| n.starts_with("q-")))
            .expect("the unit of `q`");
        let text = fa::read_to_string(units.join(fa::file_name(&of_q).unwrap_or_default()))
            .expect("read the unit");
        let _ = fa::remove_dir_all(&dir);
        unnumbered(&text)
    };
    let (alone, moved) = (unit(""), unit("use b;\n"));
    let differ: Vec<(&str, &str)> = alone
        .lines()
        .zip(moved.lines())
        .filter(|(a, b)| a != b)
        .take(5)
        .collect();
    assert!(differ.is_empty(), "lines that hold a number: {differ:#?}");
    assert_eq!(alone.lines().count(), moved.lines().count());
}

/// A unit's text with the number a generator's frame is named by taken out.
fn unnumbered(text: &str) -> String {
    const FRAMES: [&str; 4] = ["loft_genfree", "loft_gen", "loft_resume", "LOFT_SAVE"];
    let mut out = text.to_string();
    for name in FRAMES {
        let mut parts = out.split(name);
        let mut next = parts.next().unwrap_or_default().to_string();
        for p in parts {
            next.push_str(name);
            next.push_str(p.trim_start_matches(|c: char| c.is_ascii_digit()));
        }
        out = next;
    }
    out
}

/// A library with a body for each way of reading a number a build gives.
const EVERY_READ: &str = r#"struct P { v: integer }
pub struct G<T> { g: T }
fn a1(n: integer) -> integer { n + 100 }
fn num(n: integer) -> integer { n * 3 }
fn a2(n: integer) -> integer { n + 700 }
fn ap(f: fn(integer) -> integer, n: integer) -> integer { f(n) }
fn pick(b: boolean) -> fn(integer) -> integer { if b { a1 } else { num } }
const TAB = [5, 6, 7];
struct Pk { a: integer, b: text }
enum Sh { Ci { r: integer }, Sq { w: integer } }
struct Dr { z: integer }
operator drop(self: Dr) { println("drop {self.z}"); }
struct Hk { m: hash<Pk[b]> }
fn gens(n: integer) -> iterator<integer> { for i in 0..n { yield i; } }
fn mayb(n: integer) -> Pk? { if n > 2 { Pk { a: 3, b: "z" } } else { null } }
struct H { f: fn(integer) -> integer }
fn show(x: integer) -> integer { x + 1 }
fn show(x: text) -> integer { len(x) }
fn show<T: Printable>(x: T) -> integer { 40 + len("{x}") }
pub enum Co { Red, Blue }
struct Pv { v: vector<integer> }
struct Sh2 { l: vector<Pk>, s: Sh }
struct Df { a: integer, b: integer = 7, c: text = "zz" }
struct Hop { o: Pk? }
fn w1(p: const Pk) -> integer { p.a }
fn gp(n: integer) -> iterator<Pk> { for i in 0..n { yield Pk { a: i, b: "" }; } }
pub fn f_ctab(n: integer) -> integer { TAB[1] + n }
pub fn f_hook(n: integer) -> integer { { d = Dr { z: n }; d.z = 7; } n }
pub fn f_vv(n: integer) -> integer { v = [[P { v: n }]]; v[0][0].v }
pub fn f_vtup(n: integer) -> integer { v = [(P { v: n }, "a")]; v[0].0.v }
pub fn f_vopt(n: integer) -> integer { v: vector<P?> = [null, P { v: n }]; if v[1] == null { 0 } else { len(v) + 2 } }
pub fn f_sorted(n: integer) -> integer { s: sorted<Pk[b]> = [Pk { a: n, b: "k" }]; t = 0; for e in s { t += e.a; } t }
pub fn f_index(n: integer) -> integer { s: index<Pk[b]> = [Pk { a: n, b: "k" }]; t = 0; for e in s { t += e.a; } t }
pub fn f_vkey(n: integer) -> integer { s: vector<Hk> = [Hk { m: [Pk { a: n, b: "k" }] }]; s[0].m["k"]!.a }
pub fn f_ven(n: integer) -> integer { v: vector<Sh> = [Sq { w: n }]; len(v) + 3 }
pub fn f_vsm(n: integer) -> integer { v: vector<u8> = [7]; w: vector<Co> = [Red, Blue]; len(v) + len(w) + 1 }
pub fn f_capv(n: integer) -> integer { v = [n]; f = fn(k: integer) -> integer { len(v) + k }; f(3) }
pub fn f_sortv(n: integer) -> integer { v = [9, n]; sort(v); v[0] }
pub fn f_comp(n: integer) -> integer { v = [for i in 0..n { P { v: i } }]; v[3].v + 1 }
pub fn f_json(n: integer) -> integer { j = json_parse("{{a:1}}"); if j == null { 0 } else { n } }
pub fn f_parse(n: integer) -> integer { p = P.parse("{{v:4}}"); p.v }
pub fn f_coro(n: integer) -> integer { s = 0; for i in gp(n) { s += i.a; } s }
pub fn f_optr(n: integer) -> integer { w = mayb(n); if w == null { 0 } else { w!.a + 1 } }
pub fn f_gdrop(n: integer) -> integer { { g = G { g: Dr { z: 7 } }; g.g.z = 7; } n }
pub fn f_gnest(n: integer) -> integer { g = G { g: G { g: n } }; g.g.g }
pub fn f_capg(n: integer) -> integer { g = G { g: [n] }; f = fn(k: integer) -> integer { len(g.g) + k }; f(3) }
pub fn f_vdrop(n: integer) -> integer { { v = [Dr { z: 7 }]; v[0].z = 7; } n }
pub fn f_tdrop(n: integer) -> integer { { v = (Dr { z: 7 }, 1); v.1 = 2; } n }
pub fn f_data(n: integer) -> integer { c = Sq { w: n }; match c { Ci { r } => r, Sq { w } => w * 2 } }
pub fn f_keyed(n: integer) -> integer { h: hash<Pk[b]> = [Pk { a: n, b: "k" }]; h["k"]!.a }
pub fn f_text(n: integer) -> integer { len("abc{n}") }
pub fn f_lamcap(n: integer) -> integer { c = n + 1; f = fn(k: integer) -> integer { num(k) + c }; f(n) }
pub fn f_local(n: integer) -> integer { f = num; f(n) }
pub fn f_arg(n: integer) -> integer { ap(num, n) }
pub fn f_field(n: integer) -> integer { h = H { f: num }; h.f(n) }
pub fn f_vec(n: integer) -> integer { v = [num, a2]; v[0](n) }
pub fn f_if(n: integer) -> integer { f = if n > 100 { a1 } else { num }; f(n) }
pub fn f_tuple(n: integer) -> integer { t = (num, 1); t.0(n) }
pub fn f_map(n: integer) -> integer { s = 0; for k in map([n], num) { s += k; } s }
pub fn f_ret(n: integer) -> integer { pick(false)(n) }
pub fn f_rec(n: integer) -> integer { p = Sh2 { l: [Pk { a: n, b: "" }], s: Ci { r: 3 } }; o = p; o.l += [Pk { a: 1, b: "" }]; len(o.l) }
pub fn f_recs(n: integer) -> integer { p = [P { v: n }, P { v: 9 }]; p[1].v + len(p) }
pub fn f_enum(n: integer) -> integer { c = Blue; if c == Blue { n } else { 0 } }
pub fn f_lit(n: integer) -> integer { f = num; v = 938; w = 939; f(n) + v - w }
pub fn f_lam(n: integer) -> integer { f = fn(k: integer) -> integer { num(k) }; f(n) }
pub fn f_reduce(n: integer) -> integer { reduce([1, n], 0, fn(a: integer, b: integer) -> integer { a + num(b) }) }
pub fn f_par(n: integer) -> integer { s = 0; for i in [Pk { a: n, b: "" }] par(r = w1(i), 2) { s += r; } s }
pub fn f_coal(n: integer) -> integer { f: fn(integer) -> integer = a1; f = num; f(n) }
pub fn f_match(n: integer) -> integer { f = match n { 1 => a1, _ => num }; f(n) }
pub fn f_parse2(n: integer) -> integer { p = Pk.parse("{{a:4}}"); p.a }
pub fn f_parsev(n: integer) -> integer { p = Pv.parse("{{v:[1,2]}}"); len(p.v) }
pub fn f_castv(n: integer) -> integer { len("[{{a:1}},{{a:2}}]" as vector<Pk>) + n }
pub fn f_fmts(n: integer) -> integer { p = Pk { a: n, b: "z" }; len("{p}") }
pub fn f_fmtj(n: integer) -> integer { p = Pv { v: [n] }; len("{p:j}") }
pub fn f_fmte(n: integer) -> integer { c = Blue; len("{c}") }
pub fn f_hashl(n: integer) -> integer { h: hash<Pk[b]> = [Pk { a: n, b: "z" }]; len("{h}") }
pub fn f_idx(n: integer) -> integer { h: index<Pk[b]> = [Pk { a: n, b: "z" }]; h["z"] = null; len(h) }
pub fn f_sortd(n: integer) -> integer { h: sorted<Pk[a]> = [Pk { a: n, b: "z" }]; h[n]!.a }
pub fn f_cp(n: integer) -> integer { v = [Pk { a: n, b: "z" }]; w = v; w += [Pk { a: 1, b: "y" }]; len(w) }
pub fn f_sz(n: integer) -> integer { sizeof(Pk) }
pub fn f_dflt(n: integer) -> integer { d = Df { a: 1 }; len("{d}") }
pub fn f_pdflt(n: integer) -> integer { d = Df.parse("{{a:1}}"); len("{d}") }
pub fn f_cast(n: integer) -> integer { p = "{{a:4}}" as Pk; p.a }
pub fn f_penum(n: integer) -> integer { c = Sh.parse("Ci {{r:3}}"); len("{c}") }
pub fn f_opt(n: integer) -> integer { p = Hop { o: Pk { a: n, b: "" } }; len("{p}") }
"#;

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
            "[package]\nname = \"ib\"\nversion = \"0.1.0\"\nloft = \">=2026.6.0\"\n\n\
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

/// @PLN249's gate — a placed package file is used as a parsed one is: a library the package
/// binds by `use math::*;` keeps its `math::` qualifier (the header's aliases), and an
/// `operator to_integer` it declares still answers `as integer` (`@FR-Op-Conv`: the flag a cast
/// asks before it looks).  The second build parses only the program's file and places every
/// package file.  Answers by hand: `41 + 1` = 42, then `41 + 2` = 43.
#[test]
fn a_placed_package_file_keeps_its_qualifier_and_its_conversion() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed_package_surface");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib/pk/src")).expect("lib dir");
    let files = [
        (
            "lib/pk/loft.toml",
            "[package]\nname = \"pk\"\nversion = \"0.1.0\"\n",
        ),
        ("lib/pk/src/pk.loft", "pub use math::*;\n"),
        (
            "lib/pk/src/math.loft",
            "pub struct Stamp { ms: integer }\n\
             pub fn stamp(n: integer) -> Stamp { Stamp { ms: n } }\n\
             pub operator to_integer(self: Stamp) -> integer { self.ms }\n",
        ),
        (
            "main.loft",
            "use pk::*;\nfn main() {\n  println(\"{(math::stamp(41) as integer) + 1}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "42");
    edit(&dir, "main.loft", "+ 1}", "+ 2}");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "43");
    assert!(
        step.fronts.is_empty(),
        "the package's front ends after an edit of the program: {:?}",
        step.fronts
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249's gate — the link unit defines `loft_net.h`'s functions when a placed library's
/// stored unit calls them: the second build places `ld`, so nothing it walks reaches the URL
/// load, and only the stored unit's `LOFT_NET` line (the link seed) says the link needs it.
/// The load is never taken (`fetch("y")` answers the record's own `1`): what fails without the
/// cure is the link.
#[test]
fn a_placed_library_that_loads_over_a_url_links() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed_url_load");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/ld.loft",
            "pub struct Box { n: integer }\n\
             pub fn fetch(u: text) -> integer {\n  b = Box { n: 1 };\n  \
             if u == \"x\" && store_load_url_trusted(b, u) { return 2; }\n  b.n\n}\n",
        ),
        (
            "main.loft",
            "use ld;\nfn main() {\n  u = \"y\";\n  println(\"{ld::fetch(u)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let step = build(loft, &dir);
    assert_eq!(step.answer, "1");
    edit(&dir, "main.loft", "\"y\"", "\"z\"");
    let step = build(loft, &dir);
    assert_eq!(step.answer, "1");
    assert!(
        step.fronts.is_empty(),
        "the library's front end after an edit of the program: {:?}",
        step.fronts
    );
    let _ = fa::remove_dir_all(&dir);
}

/// Build `files` in `dir`, then edit `lib/pk.loft` from `from` to `to` and build again: the
/// second build runs the library's front end in a process of its own, which writes its unit
/// with only the library's own files parsed.  The two answers.
fn answers_around_a_library_edit(
    name: &str,
    files: &[(&str, &str)],
    from: &str,
    to: &str,
) -> (String, String, Vec<String>) {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch(name);
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    for (file, text) in files {
        fa::write(dir.join(file), text).expect("write a source");
    }
    let first = build(loft, &dir).answer;
    edit(&dir, "lib/pk.loft", from, to);
    let step = build(loft, &dir);
    let _ = fa::remove_dir_all(&dir);
    (first, step.answer, step.fronts)
}

/// `@FR-F-Package` (@PLN249 B10) — every function of a `#package` file can be called from the
/// files beside and above it, `pub` or not, so the file's unit built alone exports them all.
/// The library uses no other file, so its source has no import the parser records a file for.
/// The answers by hand: `inner()` is 41, then 51 after the edit.
/// @falsified-at 8315554e6e: the second build fails to link, `n_inner_m…` undefined.
#[test]
fn a_package_files_unpublished_function_links_from_its_unit_built_alone() {
    let (first, second, fronts) = answers_around_a_library_edit(
        "package_alone",
        &[
            ("lib/pk.loft", "#package\nfn inner() -> integer { 41 }\n"),
            (
                "main.loft",
                "use pk;\n\nfn main() {\n  println(\"{pk::inner()}\");\n}\n",
            ),
        ],
        "{ 41 }",
        "{ 51 }",
    );
    assert_eq!(first, "41");
    assert_eq!(second, "51");
    assert_eq!(
        fronts,
        ["lib/pk.loft"],
        "the edited library's front end ran"
    );
}

/// `@FR-L-Escape` — a fn field a capturing lambda is assigned to holds the lambda's closure
/// record beside it, so its type's layout follows from the file that writes the lambda, here the
/// program's own, built last.  The library is laid out for it and is built again alone at an edit,
/// with no build of the whole program.  The answers by hand: `run` gives `f(1.0) + n`,
/// `1 + 5 + 41` = 47, then `1 + 5 + 51` = 57.
/// @falsified-at 8315554e6e: the second build fails to link, `t_3Ctx_OpDropAll_m…` undefined;
/// with that cascade linked, the lambda's capture reads null.
/// @falsified-at 1e20e39a14: refused, and the whole build answers.
#[test]
fn a_closure_another_file_puts_in_a_types_fn_field_is_built_per_file() {
    let (first, second, fronts) = answers_around_a_library_edit(
        "cascade_alone",
        &[
            (
                "lib/pk.loft",
                "pub struct Ctx { pub n: integer, pub f: fn(float) -> float }\n\n\
                 pub fn base() -> integer { 41 }\n\n\
                 pub fn run(c: const Ctx, x: float) -> float { c.f(x) + c.n as float }\n",
            ),
            (
                "main.loft",
                "use pk;\n\nfn main() {\n  v = [1, 2, 5];\n  \
                 c = pk::Ctx { n: pk::base(), f: fn(x: float) -> float { x + v[2]! as float } };\n  \
                 println(\"{pk::run(c, 1.0)}\");\n}\n",
            ),
        ],
        "{ 41 }",
        "{ 51 }",
    );
    assert_eq!(first, "47");
    assert_eq!(second, "57");
    assert_eq!(fronts, ["lib/pk.loft"], "the edited library alone");
}

/// `@FR-F-Package` (@PLN249) — a library file's warnings are said by every build of the program
/// that uses it, not only by the one that parsed it: a build that places the file's header
/// parses no line of it and says what the file's own job recorded beside the header
/// (`headers::write_diagnostics`).  An edit has the file built by a job whose root lies among the
/// build's own files, and what it says still speaks to the program's author
/// (`per_file::addressed_entry`), here a program without a `loft.toml`.  The library is `tests/lib/issue940lib.loft`, whose two
/// shadowed definitions warn once each (`shadowed-by-method`), and `LOFT_NO_CACHE=1` keeps the
/// whole-program cache from replaying them in place of the placed headers.
/// @falsified-at e5cf36de05: the first build warns twice, the second not at all.
/// @falsified-at 912fe28d63: the first two builds warn, the two after the edit do not.
#[test]
fn a_placed_library_files_warnings_are_said_by_every_build() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed_warnings");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("lib");
    for f in ["issue940lib.loft", "issue940_main.loft"] {
        let text = fa::read_to_string(src.join(f)).expect("read the issue940 sources");
        fa::write(dir.join("lib").join(f), text).expect("write a source");
    }
    let warned = || {
        let run = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_ERRORS", "compact")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .arg("--native")
            .arg("--lib")
            .arg("lib")
            .arg("lib/issue940_main.loft")
            .output()
            .expect("run loft --native");
        let err = String::from_utf8_lossy(&run.stderr).to_string();
        assert!(run.status.success(), "the build failed: {err}");
        err.matches("shadowed-by-method").count()
    };
    let first = warned();
    let second = warned();
    let library = dir.join("lib").join("issue940lib.loft");
    let text = fa::read_to_string(&library).expect("read the library");
    fa::write(&library, format!("{text}\n// edited\n")).expect("edit the library");
    let edited = warned();
    let after = warned();
    let _ = fa::remove_dir_all(&dir);
    assert_eq!(
        (first, second, edited, after),
        (2, 2, 2, 2),
        "the warnings of the first and second build, and of the two after an edit"
    );
}

/// A per-file `--native` run of `main` in `dir`, with the libraries of `lib`: its exit code and
/// what it said.
fn said_per_file(dir: &Path, lib: &Path, main: &str) -> (Option<i32>, String) {
    let run = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .current_dir(dir)
        .env("LOFT_PER_FILE", "1")
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_ERRORS", "compact")
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .arg("--native")
        .arg("--lib")
        .arg(lib)
        .arg(main)
        .output()
        .expect("run loft --native");
    let err = String::from_utf8_lossy(&run.stderr).to_string();
    (run.status.code(), err)
}

/// A module may name a type of the file that loads it (`pub use inner::*;`), which the module's
/// own job does not know: the build after an edit of the module runs the program all the same,
/// and a program that is wrong is still refused (`@FR-F-Package`).
///
/// @falsified-at a8de89f707: the build after the edit is refused, `Undefined type F797Roofs`.
#[test]
fn an_edited_module_that_names_a_type_of_its_loader_still_builds() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = scratch("loader_type");
    let _ = fa::remove_dir_all(&dir);
    let lib = dir.join("lib").join("fwd797");
    fa::create_dir_all(lib.join("src")).expect("make the library");
    let from = root.join("tests/fixtures/libs/fwd797");
    let copy = |from: &Path, to: &Path| {
        let text = fa::read_to_string(from).expect("read a source");
        fa::write(to, text).expect("write a source");
    };
    for f in ["loft.toml", "src/fwd797.loft", "src/fwd797_inner.loft"] {
        copy(&from.join(f), &lib.join(f));
    }
    copy(
        &root.join("tests/multilib/fwd797_layout.loft"),
        &dir.join("main.loft"),
    );
    let run = || {
        let (code, err) = said_per_file(&dir, &dir.join("lib"), "main.loft");
        (code, err.contains("Undefined type"))
    };
    let module = lib.join("src").join("fwd797_inner.loft");
    let text = fa::read_to_string(&module).expect("read the module");
    let first = run();
    fa::write(&module, format!("{text}\n// edited\n")).expect("edit the module");
    let edited = run();
    let after = run();
    fa::write(&module, text.replace("F797Roofs?", "F797Doors?")).expect("break the module");
    let wrong = run();
    let _ = fa::remove_dir_all(&dir);
    let runs = (Some(0), false);
    assert_eq!((first, edited, after), (runs, runs, runs));
    assert_eq!(wrong, (Some(3), true), "a type no file declares");
}

/// A build that places its library and is then handed to a whole build, since the C backend
/// refuses a function there, says the program's warnings once (`@FR-F-Package`).
///
/// @falsified-at a8de89f707: six warnings in the first build, twelve in the second.
#[test]
fn a_build_handed_to_a_whole_build_says_its_warnings_once() {
    let lib = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("lib");
    let dir = scratch("handed_over");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("make the directory");
    let text = fa::read_to_string(lib.join("gatefull_main.loft")).expect("read the program");
    fa::write(dir.join("main.loft"), text).expect("write the program");
    let build = || {
        let (code, err) = said_per_file(&dir, &lib, "main.loft");
        (code, err.matches("loop-without-end").count())
    };
    let first = build();
    let second = build();
    let _ = fa::remove_dir_all(&dir);
    assert_eq!((first, second), ((Some(0), 6), (Some(0), 6)));
}

/// A package that needs a newer loft is refused once, for that reason alone: it was found, so no
/// second line says that it was not (`@FR-F-Package`).
///
/// @falsified-at a8de89f707: the refusal four times, then `Library 'testpkg_future' not found`.
#[test]
fn a_package_that_needs_a_newer_loft_is_refused_once() {
    let lib = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("lib");
    let dir = scratch("newer_loft");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("make the directory");
    fa::write(
        dir.join("main.loft"),
        "use testpkg_future;\nfn main() {\n}\n",
    )
    .expect("write main");
    let (code, err) = said_per_file(&dir, &lib, "main.loft");
    let _ = fa::remove_dir_all(&dir);
    let said = (
        err.matches("requires loft").count(),
        err.matches("not found").count(),
    );
    assert_eq!((code, said), (Some(3), (1, 0)), "{err}");
}

/// `@FR-F-Order` (@PLN249's gate) — a job that parses a file from source, because the build
/// holds no header for it, leaves that file's header for the jobs after it.  A build stopped
/// in a level has removed the headers of the level's files and written none: the next build
/// knows them only from `main.uses`, builds each alone, and each job parses what it uses.
/// `g` is used by `a` and by `b`; with one job at a time, `a`'s job parses `g` and `b`'s job
/// places it.  Answers by hand: `a::twice(5)` is `g::base() * 2 + 5` = 19, `b::more(1)` is
/// `g::base() + 1` = 8, so `19 8`; and `19 9` once `b` adds 2.
/// @falsified-at: 57ca12ef16 + this change — `LOFT_NO_USED_HEADERS=1`, the driver keeping a
/// member's header alone: `g` is parsed by both jobs and the count reads 2.
#[test]
fn a_header_a_job_wrote_for_a_file_it_parsed_is_placed_by_the_jobs_after_it() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("used-headers");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        ("lib/g.loft", "pub fn base() -> integer {\n  7\n}\n"),
        (
            "lib/a.loft",
            "use g;\n\npub fn twice(n: integer) -> integer {\n  g::base() * 2 + n\n}\n",
        ),
        (
            "lib/b.loft",
            "use g;\n\npub fn more(n: integer) -> integer {\n  g::base() + n\n}\n",
        ),
        (
            "main.loft",
            "use a;\nuse b;\n\nfn main() {\n  println(\"{a::twice(5)} {b::more(1)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "19 8", "the whole build");
    // What a build stopped in the level of `g`, `a` and `b` leaves: none of their headers.
    let hdr = dir.join(".loft").join("per-file").join("main").join("hdr");
    let mut removed = 0;
    for entry in fa::read_dir(&hdr).expect("the build's headers") {
        let name = fa::file_name(&entry).unwrap_or_default();
        if ["g.", "a.", "b."].iter().any(|s| name.contains(s)) && name.contains(".hdr") {
            fa::remove_file(hdr.join(&name)).expect("remove a header");
            removed += 1;
        }
    }
    assert!(
        removed >= 3,
        "the three files' headers were there: {removed}"
    );
    edit(&dir, "lib/b.loft", "g::base() + n", "g::base() + n + 1");
    let run = loft::platform::process::harness_command(loft)
        .current_dir(&dir)
        .env("LOFT_PER_FILE", "1")
        .env("LOFT_C_UNITS_JOBS", "1")
        .env("LOFT_TRACE_PER_FILE", "1")
        .env("LOFT_TRACE_HEADERS", "1")
        .env_remove("LOFT_NO_CACHE")
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .arg("--native")
        .arg("--lib")
        .arg("lib")
        .arg("main.loft")
        .output()
        .expect("run loft --native");
    let err = String::from_utf8_lossy(&run.stderr).to_string();
    assert!(run.status.success(), "the build failed: {err}");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim_end(), "19 9");
    let g_parsed = err
        .lines()
        .filter(|l| l.contains("[headers] g parsed: "))
        .count();
    assert_eq!(g_parsed, 1, "one job parses g, the next places it:\n{err}");
    let again = build(loft, &dir);
    assert_eq!(again.answer, "19 9");
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (@PLN249's gate) — a build stopped in a level leaves a state the next build
/// answers from as from none.  It removed the headers of the level's files, so the next build
/// starts them side by side: `a`'s job parses `g` and leaves its header and unit, and `g`'s own
/// job then places `g` (a package's file is looked up by its own name).  That job's C holds of
/// `g` only the fill of `Slot.at`, whose default another file declares, and names no function
/// of it: it is not the file's unit.  By hand: `g::base()` is 7 and `a::twice(5)` is `7 * 2 + 5`
/// = 19, so `19 7`; `20 7` once `a` adds 1.
/// @falsified-at: d72822e171 — `g`'s job stores the fill alone over the unit `a`'s job stored,
/// and the link names `n_base` undefined.
#[test]
fn a_file_its_own_job_places_keeps_the_unit_the_job_beside_it_stored() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("placed-member");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("kit/src")).expect("package dir");
    let files = [
        (
            "kit/loft.toml",
            "[package]\nname = \"kit\"\nversion = \"0.1.0\"\n",
        ),
        (
            "kit/src/sh.loft",
            "pub enum Shape {\n  Dot,\n  Square { side: integer }\n}\n",
        ),
        (
            "kit/src/g.loft",
            "use sh;\n\npub struct Slot {\n  pub n: integer,\n  pub at: sh::Shape = sh::Dot\n}\n\n\
             pub fn base() -> integer {\n  s = Slot { n: 7 };\n  s.n\n}\n",
        ),
        (
            "kit/src/a.loft",
            "use g;\n\npub fn twice(n: integer) -> integer {\n  g::base() * 2 + n\n}\n",
        ),
        (
            "main.loft",
            "use a;\nuse g;\n\nfn main() {\n  println(\"{a::twice(5)} {g::base()}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let one = [("LOFT_C_UNITS_JOBS", "1")];
    assert_eq!(
        build_with(loft, &dir, "kit/src", &one).answer,
        "19 7",
        "the whole build"
    );
    let hdr = dir.join(".loft").join("per-file").join("main").join("hdr");
    let mut removed = 0;
    for entry in fa::read_dir(&hdr).expect("the build's headers") {
        let name = fa::file_name(&entry).unwrap_or_default();
        if name.contains(".hdr") {
            fa::remove_file(hdr.join(&name)).expect("remove a header");
            removed += 1;
        }
    }
    assert!(removed >= 3, "the headers were there: {removed}");
    edit(&dir, "kit/src/a.loft", "* 2 + n", "* 2 + n + 1");
    let next = build_with(loft, &dir, "kit/src", &one);
    assert_eq!(next.answer, "20 7", "the build after the stopped one");
    assert!(
        next.fronts.iter().any(|f| f.ends_with("g.loft")),
        "g has a job of its own: {:?}",
        next.fronts
    );
    let _ = fa::remove_dir_all(&dir);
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

/// `@FR-Art-Inert` — a switch that changes no generated code keeps every stored unit of a
/// per-file build: which job count a script picks, what a build reports, where the check
/// tools lie.  Each is set on a program built without it, and no unit is written again; the
/// control is a lowering switch, under which every unit is.
///
/// @falsified-at f5beacaad9 — LOFT_C_UNITS_JOBS wrote both library units again
#[test]
fn a_switch_that_changes_no_code_keeps_the_stored_units() {
    let dir = scratch("inert");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("scratch");
    fa::write(
        dir.join("lib/b.loft"),
        "pub fn sum(n: integer) -> integer {\n  v: vector<integer> = [];\n  \
         for i in 0..n { v += [i * i]; }\n  t = 0;\n  for x in v { t += x; }\n  t\n}\n",
    )
    .expect("write");
    fa::write(
        dir.join("lib/c.loft"),
        "use b;\npub fn more(n: integer) -> integer { b::sum(n) + n }\n",
    )
    .expect("write");
    fa::write(
        dir.join("main.loft"),
        "use b;\nuse c;\nfn main() { println(\"{b::sum(4)} {c::more(3)}\"); }\n",
    )
    .expect("write");
    // What is stored, by name and when it was written, after a run with `switch` set.  By hand:
    // 0+1+4+9 = 14 and 0+1+4+3 = 8.
    let stored = |switch: Option<(&str, &str)>| {
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        for (name, _) in std::env::vars().filter(|(n, _)| n.starts_with("LOFT_")) {
            cmd.env_remove(name);
        }
        if let Some((name, value)) = switch {
            cmd.env(name, value);
        }
        let run = cmd
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env("LOFT_TIMEOUT", "300")
            .args(["--native", "--lib", "lib", "main.loft"])
            .output()
            .expect("run loft --native");
        assert!(run.status.success(), "{switch:?}: {run:?}");
        assert_eq!(
            String::from_utf8_lossy(&run.stdout).trim_end(),
            "14 8",
            "{switch:?}"
        );
        let units = dir.join(".loft/per-file/main/units");
        let mut names: Vec<(String, std::time::SystemTime)> = fa::read_dir(&units)
            .expect("the stored units")
            .iter()
            .filter_map(|e| {
                let name = fa::file_name(e)?;
                let at = fa::modified(units.join(&name)).ok()?;
                Some((name, at))
            })
            .collect();
        names.sort();
        names
    };
    let first = stored(None);
    assert_eq!(first.len(), 2, "one unit a library: {first:?}");
    for (switch, value) in [
        ("LOFT_C_UNITS_JOBS", "7"),
        ("LOFT_BUILD_TIMES", "1"),
        ("LOFT_TRACE_PER_FILE", "1"),
        ("LOFT_TRACE_HEADERS", "1"),
        ("LOFT_TRACE_SCOPE_SLOW", "100000"),
        ("LOFT_LIL_BUILD_JOBS", "3"),
        ("LOFT_LIL_TOOLS", "somewhere"),
        ("LOFT_LIL_RUNNER", "somewhere"),
        ("LOFT_HOST_BIN", "somewhere"),
        ("LOFT_NO_TOOL_CACHE", "1"),
        ("LOFT_NO_VERDICT_CACHE", "1"),
    ] {
        assert_eq!(stored(Some((switch, value))), first, "{switch} built again");
    }
    for (switch, value) in [("LOFT_NO_WORK_BUFFER", "1"), ("LOFT_NOT_A_SWITCH", "1")] {
        let other = stored(Some((switch, value)));
        assert!(
            other.iter().all(|u| !first.contains(u)),
            "{switch} counts, and a unit was kept: {other:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// One `loft --native <args>` in `cwd`, traced, with no `LOFT_*` switch of this process.
fn run_at(cwd: &Path, args: &[&str]) -> (String, Vec<String>) {
    let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    for (name, _) in std::env::vars().filter(|(n, _)| n.starts_with("LOFT_")) {
        cmd.env_remove(name);
    }
    let run = cmd
        .current_dir(cwd)
        .env("LOFT_PER_FILE", "1")
        .env("LOFT_TRACE_PER_FILE", "1")
        .env("LOFT_TIMEOUT", "300")
        .arg("--native")
        .args(args)
        .output()
        .expect("run loft --native");
    let err = String::from_utf8_lossy(&run.stderr).to_string();
    assert!(run.status.success(), "{args:?} in {}: {err}", cwd.display());
    let fronts = err
        .lines()
        .filter_map(|l| l.strip_prefix("per-file: front end "))
        .flat_map(|l| l.split(' '))
        .map(|f| fa::file_name(Path::new(f)).unwrap_or_default())
        .collect();
    (
        String::from_utf8_lossy(&run.stdout).trim_end().to_string(),
        fronts,
    )
}

/// Every file below `dir`, in order.
fn files_below(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut entries: Vec<PathBuf> = fa::read_dir(dir)
        .unwrap_or_default()
        .iter()
        .map(|e| PathBuf::from(e.native()))
        .collect();
    entries.sort();
    for e in entries {
        if fa::is_dir(&e) {
            out.extend(files_below(&e));
        } else {
            out.push(e);
        }
    }
    out
}

/// The stored units of the program state `state`: each one's name and text.
fn units_of(state: &Path) -> Vec<(String, String)> {
    files_below(&state.join("units"))
        .iter()
        .map(|p| {
            (
                fa::file_name(p).unwrap_or_default(),
                fa::read_to_string(p).expect("a unit"),
            )
        })
        .collect()
}

/// `@FR-Art-Key` (loft#3009) — one program is one program from wherever it is run and however
/// it is named: a library file found through the working directory is named in its header as
/// the file it is, so a second run from another directory places it, and builds nothing.
///
/// @falsified-at f5beacaad9 — the second run fails in the C compiler: the header named
/// `b.loft` from the first run's directory
#[test]
fn a_program_run_from_another_directory_keeps_its_state() {
    let dir = scratch("cwd");
    let _ = fa::remove_dir_all(&dir);
    let prog = dir.join("prog");
    fa::create_dir_all(&prog).expect("scratch");
    for (file, text) in [
        ("b.loft", "pub fn twice(n: integer) -> integer { n * 2 }\n"),
        (
            "c.loft",
            "use b;\npub fn more(n: integer) -> integer { b::twice(n) + 1 }\n",
        ),
        (
            "a.loft",
            "use b;\nuse c;\nfn main() { println(\"{b::twice(21)} {c::more(7)}\"); }\n",
        ),
    ] {
        fa::write(prog.join(file), text).expect("write");
    }
    let whole = prog.join("a.loft").to_string_lossy().to_string();
    let below = dir.join("other");
    fa::create_dir_all(&below).expect("scratch");
    let (answer, _) = run_at(&prog, &["a.loft"]);
    assert_eq!(answer, "42 15");
    for (cwd, named) in [
        (&below, whole.as_str()),
        (&dir, "prog/a.loft"),
        (&below, "../prog/a.loft"),
        (&prog, whole.as_str()),
    ] {
        let (answer, fronts) = run_at(cwd, &[named]);
        assert_eq!(answer, "42 15", "{named} in {}", cwd.display());
        assert_eq!(fronts, Vec::<String>::new(), "{named} in {}", cwd.display());
    }
    let _ = fa::remove_dir_all(&dir);
}

/// The sources of a program whose libraries lie outside its folder, in package `kit` (with a
/// `loft.toml` above them): `k/bench/main.loft` uses `k/src/tiny.loft` and `k/src/more.loft`,
/// which uses `tiny`.  By hand: `tiny::answer(21)` is 42, `more::plus(3)` is 6 + 1.
fn write_checkout(root: &Path, factor: &str) {
    for d in ["k/bench", "k/src"] {
        fa::create_dir_all(root.join(d)).expect("scratch");
    }
    for (file, text) in [
        (
            "k/loft.toml",
            "[package]\nname = \"kit\"\nversion = \"0.1.0\"\n".to_string(),
        ),
        (
            "k/src/tiny.loft",
            format!("pub fn answer(n: integer) -> integer {{ n * {factor} }}\n"),
        ),
        (
            "k/src/more.loft",
            "use tiny;\npub fn plus(n: integer) -> integer { tiny::answer(n) + 1 }\n".to_string(),
        ),
        (
            "k/bench/main.loft",
            "use tiny;\nuse more;\nfn main() { println(\"{tiny::answer(21)} {more::plus(3)}\"); }\n"
                .to_string(),
        ),
    ] {
        fa::write(root.join(file), text).expect("write");
    }
}

/// `@FR-Art-Key` (loft#3009) — the state of a build holds in any checkout: the headers name
/// files from where they lie, and a file is unchanged when its text is.  The state of one
/// checkout is copied into a second, deeper one after its sources and the first is removed: the
/// same functions under the same C names, nothing built.  A file edited to a text of the same
/// length, older than the copied header, is built again, and only it.
///
/// @falsified-at f5beacaad9 — the headers hold the path of the first checkout
#[test]
fn the_state_of_a_build_holds_in_another_checkout() {
    let dir = scratch("checkout");
    let _ = fa::remove_dir_all(&dir);
    let (one, two) = (dir.join("one"), dir.join("further/down/two"));
    let state = "k/bench/.loft/per-file/main";
    let args = ["--lib", "k/src", "k/bench/main.loft"];
    write_checkout(&one, "2");
    let (answer, _) = run_at(&one, &args);
    assert_eq!(answer, "42 7");
    let first = units_of(&one.join(state));
    assert_eq!(first.len(), 2, "one unit a library");
    // No file of the state names the checkout it was built in.
    let named = fa::plain_canonical_str(&dir.to_string_lossy());
    for f in files_below(&one.join(state)) {
        let bytes = fa::read(&f).expect("a state file");
        assert!(
            !bytes.windows(named.len()).any(|w| w == named.as_bytes()),
            "{} holds the path of its checkout",
            f.display()
        );
    }
    // The same sources built on their own elsewhere give the same C, byte for byte.
    write_checkout(&two, "2");
    assert_eq!(run_at(&two, &args).0, "42 7");
    assert_eq!(units_of(&two.join(state)), first);

    let place = |factor: &str| {
        let _ = fa::remove_dir_all(&two);
        write_checkout(&two, factor);
        for f in files_below(&one.join(state)) {
            let to = two
                .join(state)
                .join(f.strip_prefix(one.join(state)).expect("below"));
            fa::create_dir_all(to.parent().expect("a directory")).expect("state");
            fa::write(&to, fa::read(&f).expect("read")).expect("copy");
        }
    };
    place("2");
    let gone = dir.join("gone");
    fa::rename(&one, &gone).expect("the first checkout goes");
    let (answer, fronts) = run_at(&two, &args);
    assert_eq!(answer, "42 7");
    assert_eq!(fronts, Vec::<String>::new(), "nothing changed");
    assert_eq!(units_of(&two.join(state)), first);
    // Placed again, with one file's text changed: 21 * 3 = 63 and 3 * 3 + 1 = 10.
    fa::rename(&gone, &one).expect("back");
    place("3");
    fa::rename(&one, &gone).expect("the first checkout goes");
    let (answer, fronts) = run_at(&two, &args);
    assert_eq!(answer, "63 10");
    assert_eq!(fronts, ["tiny.loft"]);
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-Art-Key` — a file's functions carry its name from its root in their C names, so a
/// state whose files are named otherwise by now is not linked with new code.  A `loft.toml`
/// comes above plain library files and goes again: their label stays, their names do not.
///
/// @falsified-at f5beacaad9 — the link has no `n_answer_mca23bdf6`: the stored unit defines
/// the function under the name it had before
#[test]
fn a_file_named_otherwise_since_is_built_again() {
    let dir = scratch("renamed");
    let _ = fa::remove_dir_all(&dir);
    write_checkout(&dir, "2");
    let toml = dir.join("k/src/loft.toml");
    fa::remove_file(dir.join("k/loft.toml")).expect("remove");
    let args = ["--lib", "k/src", "k/bench/main.loft"];
    assert_eq!(run_at(&dir, &args).0, "42 7");
    fa::write(&toml, "[package]\nname = \"kit\"\nversion = \"0.1.0\"\n").expect("write");
    assert_eq!(run_at(&dir, &args).0, "42 7", "a loft.toml came");
    fa::remove_file(&toml).expect("remove");
    assert_eq!(run_at(&dir, &args).0, "42 7", "a loft.toml went");
    assert_eq!(run_at(&dir, &args), ("42 7".to_string(), Vec::new()));
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-Art-Key` — a library file is unchanged when its text is: an edit of equal length that
/// carries an old modification time (a file unpacked, or copied with its times) is built, and
/// a new time on the same text builds nothing.  By hand: 21 * 3 = 63 and 3 * 3 + 1 = 10.
///
/// @falsified-at f5beacaad9 — the edit answered `42 7`, the text before it
#[test]
fn an_edit_of_equal_length_is_built_whatever_its_time() {
    let dir = scratch("equal");
    let _ = fa::remove_dir_all(&dir);
    write_checkout(&dir, "2");
    let args = ["--lib", "k/src", "k/bench/main.loft"];
    assert_eq!(run_at(&dir, &args).0, "42 7");
    let tiny = dir.join("k/src/tiny.loft");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
    fa::set_modified(&tiny, old).expect("an old time");
    // Twice: the second run answers from what the first noted of the file.
    for _ in 0..2 {
        assert_eq!(run_at(&dir, &args), ("42 7".to_string(), Vec::new()));
    }
    write_checkout(&dir, "3");
    let older = old - std::time::Duration::from_secs(60);
    fa::set_modified(&tiny, older).expect("an older time");
    let (answer, fronts) = run_at(&dir, &args);
    assert_eq!(answer, "63 10");
    assert_eq!(
        fronts,
        ["tiny.loft"],
        "the files whose text is the same are kept"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-Art-Key` — which file a `use` finds is an input of the file that holds it: the same
/// program run with another `--lib` answers from the library that directory holds.
///
/// @falsified-at f5beacaad9 — the second run answered 111, the first directory's
#[test]
fn another_library_directory_is_another_build() {
    let dir = scratch("libdir");
    let _ = fa::remove_dir_all(&dir);
    for d in ["one", "two", "p"] {
        fa::create_dir_all(dir.join(d)).expect("scratch");
    }
    for (file, text) in [
        ("one/x.loft", "pub fn v() -> integer { 111 }\n"),
        ("two/x.loft", "pub fn v() -> integer { 22 }\n"),
        ("p/m.loft", "use x;\npub fn m() -> integer { x::v() }\n"),
        ("p/a.loft", "use m;\nfn main() { println(\"{m::m()}\"); }\n"),
    ] {
        fa::write(dir.join(file), text).expect("write");
    }
    for (lib, want) in [("one", "111"), ("two", "22"), ("one", "111")] {
        assert_eq!(run_at(&dir, &["--lib", lib, "p/a.loft"]).0, want, "{lib}");
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `loft --measure` starts a program from a process that holds next to nothing, so its peak is
/// its own.  Started straight from this process, which holds 300 MiB here, Linux reports those as
/// the child's: `Ran::peak_kib` then answers nothing rather than a figure of another process.
///
/// @falsified-at 77a338f6fb — `true` read as 300 MiB
#[test]
fn a_child_of_a_large_process_reports_its_own_peak() {
    use loft::platform::process::{MEASURE, Program, Spawn, measured_peak};
    let held = std::hint::black_box(vec![1u8; 300 << 20]);
    let own = |kib: u64| (1..100_000).contains(&kib);
    let straight = Spawn::new(Program::bash())
        .args(["-c", "true"])
        .run(b"")
        .expect("bash")
        .peak_kib;
    assert!(
        straight.is_none_or(own),
        "{straight:?} KiB, where this process holds {}",
        held.len()
    );
    let report = scratch("peak");
    let run = |script: &str| {
        Spawn::new(Program::os(env!("CARGO_BIN_EXE_loft")))
            .arg(MEASURE)
            .arg(&report)
            .arg(loft::platform::bash_program())
            .args(["-c", script])
            .run(b"")
            .expect("run loft --measure")
    };
    let ran = run("echo out; echo err >&2; exit 7");
    assert_eq!(ran.status.code(), Some(7));
    assert_eq!(
        (ran.stdout.as_slice(), ran.stderr.as_slice()),
        (&b"out\n"[..], &b"err\n"[..])
    );
    let kib = measured_peak(&report).expect("a peak");
    assert!(
        (100..100_000).contains(&kib),
        "a small shell's peak: {kib} KiB"
    );
    assert_eq!(measured_peak(&report), None, "the report is read once");
    drop(held);
}

/// `LOFT_BUILD_TIMES`: the table of a split build says for each unit it compiled what its C
/// compile needed, and for the files the front end worked on longest how long that was.
#[test]
fn a_timed_build_keeps_the_cost_of_each_file() {
    let dir = scratch("cost");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    let mut lib = String::new();
    for i in 0..1500 {
        lib.push_str(&format!(
            "pub fn f{i}(v: vector<integer>) -> integer {{ s = {i}; for x in v {{ if x > {i} {{ s += x; }} }} s }}\n"
        ));
    }
    fa::write(dir.join("many.loft"), lib).expect("write");
    fa::write(
        dir.join("main.loft"),
        "use many;\nfn main() { println(\"{many::f3([1, 9])}\"); }\n",
    )
    .expect("write");
    let run = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .current_dir(&dir)
        .env("LOFT_C_UNITS", "1")
        .env("LOFT_BUILD_TIMES", "1")
        .env("LOFT_NATIVE_CACHE_DIR", dir.join("cache"))
        .env("LOFT_TIMEOUT", "300")
        .args(["--native", "main.loft"])
        .output()
        .expect("run loft --native");
    let err = String::from_utf8_lossy(&run.stderr);
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim_end(),
        "12",
        "{err}"
    );
    // every part of the front end has its own line, so no time stands in none (loft#3597)
    for part in [
        "parse",
        "scope pass",
        "lints",
        "program closed",
        "C written",
    ] {
        assert!(
            err.lines()
                .any(|l| l.starts_with(&format!("  {part} ")) && l.ends_with("this process")),
            "{part}: {err}"
        );
    }
    let table = files_below(&dir)
        .into_iter()
        .find(|f| fa::file_name(f).is_some_and(|n| n == "times.tsv"))
        .expect("a table");
    let table = fa::read_to_string(&table).expect("the table");
    let row: Vec<&str> = table
        .lines()
        .find(|l| l.starts_with("many.loft\t"))
        .unwrap_or_else(|| panic!("many.loft: {table}"))
        .split('\t')
        .collect();
    for (at, what) in [
        (1, "front end time"),
        (3, "C compile time"),
        (4, "C compile peak"),
    ] {
        assert!(
            row[at].parse::<u64>().is_ok_and(|n| n > 0),
            "{what}: {table}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// A library file's front end and its C compile are one row of one table, beside the headers,
/// under the name its unit has; the row names the program it was built for.
/// @falsified-at dec2a75f9b (two tables, the front end's under the file's whole path).
#[test]
fn a_per_file_build_keeps_one_row_for_each_file() {
    let dir = scratch("one_row");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("scratch");
    fa::write(
        dir.join("main.loft"),
        "use two;\nfn main() { println(\"{two::twice(4)}\"); }\n",
    )
    .expect("write");
    for body in ["n * 2", "n + n"] {
        fa::write(
            dir.join("lib/two.loft"),
            format!("pub fn twice(n: integer) -> integer {{ {body} }}\n"),
        )
        .expect("write");
        let run = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .current_dir(&dir)
            .env("LOFT_NATIVE_CACHE_DIR", dir.join("cache"))
            .env("LOFT_TIMEOUT", "300")
            .args(["--native", "--lib", "lib", "main.loft"])
            .output()
            .expect("run loft --native");
        let err = String::from_utf8_lossy(&run.stderr);
        assert_eq!(
            String::from_utf8_lossy(&run.stdout).trim_end(),
            "8",
            "{err}"
        );
    }
    let tables: Vec<PathBuf> = files_below(&dir)
        .into_iter()
        .filter(|f| fa::file_name(f).is_some_and(|n| n == "times.tsv"))
        .collect();
    assert_eq!(tables.len(), 1, "{tables:?}");
    let table = fa::read_to_string(&tables[0]).expect("the table");
    let rows: Vec<Vec<&str>> = table
        .lines()
        .filter(|l| l.contains("two.loft\t"))
        .map(|l| l.split('\t').collect())
        .collect();
    assert_eq!(rows.len(), 1, "{table}");
    assert_eq!(rows[0][0], "lib/two.loft", "{table}");
    assert!(
        [1, 3, 5].iter().all(|&at| !rows[0][at].is_empty()),
        "front end, C compile and size: {table}"
    );
    assert!(rows[0][6].ends_with("main.loft"), "{table}");
    let _ = fa::remove_dir_all(&dir);
}

/// loft#3110, `@FR-F-Reach` — a library's re-exported module is reached by its name in every build of a
/// program: the build that places the library writes its header again, and the next one places
/// it from that.  The answers are by hand: `wide` doubles.
/// @falsified-at 7a55ad76c6 (the third build answers "Unknown library 'shape'").
#[test]
fn a_librarys_module_keeps_its_name_in_every_build() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("module_name");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib/geo/src")).expect("lib dir");
    let files = [
        (
            "lib/geo/loft.toml",
            "[package]\nname = \"geo\"\nversion = \"0.1.0\"\n",
        ),
        (
            "lib/geo/src/geo.loft",
            "pub use shape::*;\nuse shape as s;\n",
        ),
        (
            "lib/geo/src/shape.loft",
            "pub struct Box { pub w: integer }\n\
             pub fn box_of(w: integer) -> Box { Box { w: w } }\n\
             pub fn wide(b: const Box) -> integer { b.w * 2 }\n",
        ),
        (
            "main.loft",
            "use geo::*;\nfn main() { println(\"{wide(shape::box_of(20))} {wide(s::box_of(1))}\"); }\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let mut was = 20;
    for next in [21, 22, 23, 24] {
        let step = build(loft, &dir);
        assert_eq!(step.answer, format!("{} 2", was * 2), "with {was}");
        edit(
            &dir,
            "main.loft",
            &format!("box_of({was})"),
            &format!("box_of({next})"),
        );
        was = next;
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Lookup`, `@FR-F-Order` (loft#3326) — a module of a package the file's own package depends
/// on is no library of that file, whichever file the program read before it.  The answer is one
/// refusal: in either order of `top`'s two `use` lines, from nothing and after an edit of the
/// module, built whole and per file.  It names the way out, and that one runs: 2 - 1 and 2 + 2.
/// @falsified-at e7f78b3ecb: with `use base;` first the build runs, and after the edit it stops.
#[test]
fn a_file_that_names_a_module_of_a_package_it_depends_on_is_refused_in_any_order() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("name_from_program");
    let _ = fa::remove_dir_all(&dir);
    for d in ["base/src", "top/src"] {
        fa::create_dir_all(dir.join(d)).expect("package dir");
    }
    for (name, text) in [
        (
            "base/loft.toml",
            "[package]\nname = \"base\"\nversion = \"0.1.0\"\n",
        ),
        (
            "base/src/base.loft",
            "use part;\npub fn one() -> integer { part::two() - 1 }\n",
        ),
        ("base/src/part.loft", "pub fn two() -> integer { 2 }\n"),
        (
            "top/loft.toml",
            "[package]\nname = \"top\"\nversion = \"0.1.0\"\n\n[dependencies]\nbase = { path = \"../base\" }\n",
        ),
        (
            "top/src/top.loft",
            "use base;\npub use inner::*;\npub fn one() -> integer { base::one() }\n",
        ),
        (
            "top/src/inner.loft",
            "use part;\npub fn four() -> integer { part::two() + 2 }\n",
        ),
        (
            "top/main.loft",
            "use top;\nfn main() { println(\"{top::one()} {top::four()}\"); }\n",
        ),
    ] {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let run = |per_file: &str| {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(dir.join("top"))
            .env("LOFT_PER_FILE", per_file)
            .args(["--native", "main.loft"])
            .output()
            .expect("run loft");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let refused = |why: &str| {
        for per_file in ["1", "1", "0"] {
            let got = run(per_file);
            assert!(
                got.0 != Some(0)
                    && got.2.contains("Library 'part' not found")
                    && got.2.contains("`part.loft` is a file of `base`")
                    && got.2.contains("`pub use part::*;`"),
                "{why}, per file {per_file}: {}",
                got.2
            );
        }
    };
    refused("built from nothing");
    edit(
        &dir,
        "base/src/part.loft",
        "{ 2 }\n",
        "{ 2 }\npub fn three() -> integer { 3 }\n",
    );
    refused("the module declares one more");
    let (first, second) = ("use base;\n", "pub use inner::*;\n");
    edit(
        &dir,
        "top/src/top.loft",
        &format!("{first}{second}"),
        &format!("{second}{first}"),
    );
    refused("the two `use` lines exchanged");
    edit(&dir, "base/src/base.loft", "use part;", "pub use part::*;");
    edit(&dir, "top/src/inner.loft", "use part;", "use base;");
    edit(&dir, "top/src/inner.loft", "part::two", "base::two");
    for per_file in ["1", "0"] {
        let got = run(per_file);
        assert_eq!(
            (got.0, got.1.as_str()),
            (Some(0), "1 4"),
            "the way out, per file {per_file}: {}",
            got.2
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// A placed file's declarations name the files it reaches without a `use`: `S` of `a` lists the
/// method `extra` that `b` declares, and `twice` calls it.  A job for `u`, which uses only `a`,
/// places `b` beside it (`@reaches`, `Parser::reachable_headers`), so an edit of `u` is built from
/// the headers as they stand (loft#3411).  By hand: `twice` is `(4 + 1) * 2` = 10, `extra` 5,
/// and `three` 10 + 3; the edit makes it 10 + 5.
/// @falsified-at ba163d5d27: the second build is refused, `Unknown field S.extra` in `a`.
#[test]
fn a_file_is_placed_with_the_files_its_types_methods_come_from() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("reached");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/a.loft",
            "pub struct S { pub n: integer }\n\npub fn twice(self: S) -> integer {\n  self.extra() * 2\n}\n",
        ),
        (
            "lib/b.loft",
            "use a;\n\npub fn extra(self: a::S) -> integer {\n  self.n + 1\n}\n",
        ),
        (
            "lib/u.loft",
            "use a;\n\npub fn three(s: a::S) -> integer {\n  s.twice() + 3\n}\n",
        ),
        (
            "main.loft",
            "use a;\nuse b;\nuse u;\n\nfn main() {\n  s = a::S { n: 4 };\n  println(\"{s.twice()} {s.extra()} {u::three(s)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "10 5 13");
    edit(&dir, "lib/u.loft", "+ 3", "+ 5");
    let moved = build(loft, &dir);
    assert_eq!(moved.answer, "10 5 15");
    assert_eq!(moved.fronts, ["lib/u.loft"]);
    assert_eq!(
        moved.job_parsed,
        Vec::<String>::new(),
        "`a` and `b` are placed"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// Two files whose generic functions ask the same of a `D` share one type variable, which the
/// first file holds; what the bound asks of it are stubs, in the second file too where the
/// interface stands below the first file's function.  Placed, those stubs are
/// no members of the variable (`@FR-G-Gen-Scope`): with members it was a record like any other,
/// and no call bound it (loft#3515).
/// By hand: `twice` is `go(3) * 2` = (3 + 10) * 2 = 26, `thrice` 13 * 3 = 39; the edit of the
/// program asks for 4: 28 and 42; the edit of the library makes `thrice` a `* 4`: 56.
/// @falsified-at 8653e6f52e: the second build is refused, `Unknown function twice`.
#[test]
fn a_type_variable_two_placed_files_share_binds() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("shared-variable");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/base.loft",
            "pub fn twice<D: Runs>(d: D, n: integer) -> integer {\n  d.go(n) * 2\n}\n\n\
             pub interface Runs {\n  fn go(self: Self, n: integer) -> integer\n}\n",
        ),
        (
            "lib/more.loft",
            "pub use base::*;\n\n\
             pub fn thrice<D: Runs>(d: D, n: integer) -> integer {\n  d.go(n) * 3\n}\n",
        ),
        (
            "main.loft",
            "use more::*;\n\nstruct Ten { by: integer }\n\n\
             fn go(self: Ten, n: integer) -> integer {\n  self.by + n\n}\n\n\
             fn main() {\n  t = Ten { by: 10 };\n  println(\"{twice(t, 3)} {thrice(t, 3)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "26 39");
    edit(
        &dir,
        "main.loft",
        "{twice(t, 3)} {thrice(t, 3)}",
        "{twice(t, 4)} {thrice(t, 4)}",
    );
    let moved = build(loft, &dir);
    assert_eq!(moved.answer, "28 42", "both files placed");
    assert_eq!(moved.fronts, Vec::<String>::new());
    edit(&dir, "lib/more.loft", "* 3", "* 4");
    assert_eq!(build(loft, &dir).answer, "28 56", "`more` built apart");
    let _ = fa::remove_dir_all(&dir);
}

/// An instance writes its elements by the row of the variable it binds, so a header names each
/// type variable's row by the variable (`TypeNames::with_labels`).  Named alike, the placed body
/// held the first variable's row of the program, and `twice<integer>` was written as the record
/// that one stands for (`@FR-G-Mono`, loft#3506).
/// By hand: `twice(3)` is `[3,3]`, `pair(1, "a")` `[1,1]` and `["a","a"]`.
/// @falsified-at 8653e6f52e: the second build stops the compiler (`Incorrect var _vec_1`).
#[test]
fn a_placed_generic_that_builds_a_list_is_instanced_by_its_own_variable() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("variable-row");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/pairs.loft",
            "pub fn twice<T>(a: T) -> vector<T> { [a, a] }\n\n\
             pub fn grown<T>(a: T) -> integer {\n  v: vector<T> = [];\n  v += [a];\n  v += [a];\n  len(v)\n}\n\n\
             pub fn pair<A, B>(a: A, b: B) -> text {\n  x = [a, a];\n  y = [b, b];\n  \"{len(x)}{len(y)}\"\n}\n",
        ),
        (
            "main.loft",
            "use pairs::*;\n\nfn main() {\n  println(\"{twice(3)} {twice(2.5)} {twice(\\\"x\\\")} {grown(true)} {pair(1, \\\"a\\\")}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(
        build(loft, &dir).answer,
        "[3,3] [2.5,2.5] [\"x\",\"x\"] 2 22"
    );
    edit(&dir, "main.loft", "twice(3)", "twice(4)");
    let moved = build(loft, &dir);
    assert_eq!(moved.answer, "[4,4] [2.5,2.5] [\"x\",\"x\"] 2 22");
    assert_eq!(moved.fronts, Vec::<String>::new(), "`pairs` is placed");
    let _ = fa::remove_dir_all(&dir);
}

/// A call on an enum value reaches the dispatcher the compiler wrote for its variants' methods
/// (`@FR-F-Recv`), so the unit of the file that has them holds it, also where that file is built
/// alone and calls it nowhere (`Data::callable_elsewhere`, loft#3493).
/// By hand: `area` of `Box { v: 1 }` with 5 is 1 + 5 + 100 = 106, of `Dot { d: 2 }`
/// 2 + 5 + 150 = 157; the edit adds 200 instead of 100: 206.
/// @falsified-at 8653e6f52e: the link of the second build misses `t_5Shape_area`.
#[test]
fn a_library_built_alone_holds_the_dispatcher_of_its_variants_methods() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("dispatcher");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/one.loft",
            "pub enum Shape { Dot { d: integer }, Box { v: integer } }\n\n\
             pub fn mk(v: integer) -> Shape {\n  if v < 2 { Box { v: v } } else { Dot { d: v } }\n}\n\n\
             pub fn area(self: Box, k: integer) -> integer { self.v + k + 100 }\n\n\
             pub fn area(self: Dot, k: integer) -> integer { self.d + k + 150 }\n",
        ),
        (
            "main.loft",
            "use one::*;\n\nfn main() {\n  println(\"{area(mk(1), 5)} {mk(2).area(5)}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "106 157");
    edit(&dir, "lib/one.loft", "k + 100", "k + 200");
    let moved = build(loft, &dir);
    assert_eq!(moved.answer, "206 157");
    assert_eq!(moved.fronts, ["lib/one.loft"]);
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Order` (@PLN249) — a program's own unit is the same text whether its library was read
/// or placed.  A parameter's default that makes a list or a record is a function of its own,
/// which takes its return buffer between the two passes: a caller of the placed file saw the
/// buffer on its first pass already and numbered its variable elsewhere, so an edit of the
/// library compiled the program's file again.  By hand: 1 + 3, 1 + 2 and 1 + 1; the edit adds 10
/// to the first.
/// @falsified-at e24c8a4820: the second build compiles `main.loft`.
#[test]
fn a_default_that_makes_a_list_leaves_the_callers_unit_as_it_was() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("default-buffer");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let files = [
        (
            "lib/one.loft",
            "pub struct P { pub n: integer, pub s: text }\n\n\
             pub fn mk(k: integer) -> P { P { n: k, s: \"m\" } }\n\n\
             pub fn rec(k: integer, p: P = P { n: 3, s: \"d\" }) -> integer { k + p.n }\n\n\
             pub fn list(k: integer, p: vector<P> = [mk(k), mk(2)]) -> integer { k + len(p) }\n\n\
             pub fn block(k: integer, p: vector<P> = { v = [mk(k)]; v }) -> integer { k + len(p) }\n",
        ),
        (
            "main.loft",
            "use one;\n\nfn main() {\n  n = len(arguments()) + 1;\n  \
             println(\"{one::rec(n)} {one::list(n)} {one::block(n)} {[\\\"z\\\"]}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    assert_eq!(build(loft, &dir).answer, "4 3 2 [\"z\"]");
    edit(&dir, "lib/one.loft", "{ k + p.n }", "{ k + p.n + 10 }");
    let moved = build(loft, &dir);
    assert_eq!(moved.answer, "14 3 2 [\"z\"]");
    assert_eq!(moved.fronts, ["lib/one.loft"]);
    assert!(
        !moved.compiled.iter().any(|u| u == "main.loft"),
        "the program's file did not move: {:?}",
        moved.compiled
    );
    let _ = fa::remove_dir_all(&dir);
}

/// loft#3733 (`@FR-F-Return`, `@FR-O-Opaque`): a function value of a library's function answers a
/// copy whether the library is compiled with the program or placed from its header, which is what
/// every build after an edit of the program does.
#[test]
fn a_function_value_of_a_placed_file_answers_a_copy() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("values");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::write(
        dir.join("lib/k.loft"),
        r#"pub struct P { pub n: integer, pub l: vector<integer> }
pub struct H { pub p: P, pub q: P? }
pub fn mk(n: integer) -> P { P { n: n, l: [n] } }
pub fn elem(v: vector<P>) -> P { v[0]! }
pub fn mixed(v: vector<P>) -> P { if v[0]!.n > 50 { return mk(1); } v[0]! }
pub fn link(v: &vector<P>) -> P { v[0]!.n += 1; v[0]! }
pub fn maybe(h: H) -> P? { h.q }
pub fn whole(p: P) -> P { p }
pub fn own(v: vector<P>) -> P { f = elem; f(v) }
"#,
    )
    .expect("write the library");
    fa::write(
        dir.join("main.loft"),
        r#"use k;
fn by(v: vector<k::P>, f: fn(vector<k::P>) -> k::P) -> integer { a = f(v); a.n += 9; a.l += [1]; a.n + len(a.l) }
fn linked(v: &vector<k::P>, f: fn(&vector<k::P>) -> k::P) -> integer { a = f(v); a.n += 9; a.n }
fn opt(h: k::H, f: fn(k::H) -> k::P?) -> integer { a = f(h) ?? return -1; a.n += 9; a.n }
fn main() {
  v = [k::mk(50)];
  t = "";
  for i in 0..2 { t += "{by(v, k::elem)} {by(v, k::mixed)} {by(v, k::own)} "; }
  w = [k::mk(60)];
  t += "{by(w, k::mixed)} {linked(w, k::link)} ";
  h = k::H { p: k::mk(3), q: null };
  t += "{opt(h, k::maybe)} ";
  h.q = k::mk(4);
  t += "{opt(h, k::maybe)} ";
  m = map(v, k::whole);
  m[0]!.n = 7;
  println("{t}{m[0]!.n} {v[0]!.n} {len(v[0]!.l)} {w[0]!.n} {h.q!.n}");
}
"#,
    )
    .expect("write the program");
    let want = "61 61 61 61 61 61 12 70 -1 13 7 50 1 61 4";
    assert_eq!(build(loft, &dir).answer, want, "the whole build");
    edit(&dir, "main.loft", "t = \"\";", "t = \"e \";");
    let after = build(loft, &dir);
    assert_eq!(after.answer, format!("e {want}"), "the library placed");
    assert!(
        !after.compiled.iter().any(|u| u == "lib/k.loft"),
        "the library's unit is the one from before: {:?}",
        after.compiled
    );
}

/// @PLN249, `@FR-B-Ref-Uniform` (a `&` parameter takes a variable, a field and an element alike) —
/// a function with `&` parameters of plain values, called from another file with a field: the
/// form that takes store places is its own file's to write, so a caller built apart, which does
/// not see the function's body, links it.  A variable handed over beside the field is written,
/// read back and answered as the variable it is, in a direct call and through a function value.
/// Answers by hand, `n` starting at 1 and `f` at 1.5: `up(k, 2, n)` makes `k` 7 and `n` 2 and
/// answers 7; `pick(k, f)` makes `f` 2 and `k` 17, which its link then makes 117; `up(n, 3, k)`
/// makes `n` 5 and `k` 118 and answers 5.  With `k` starting at 6 it is 8, 5 and 119; with
/// `pick` adding 20, `k` ends as 129.
/// @falsified-at e0b85fcb53: the build after each edit says `per-file: refused (…)` and is whole.
#[test]
fn a_field_handed_to_a_link_parameter_of_another_file_builds_after_an_edit() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("place-form");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    for (file, text) in [
        (
            "lib/low.loft",
            "pub fn up(x: &integer, n: integer, p: &integer) -> integer { x += n; p += 1; x }\n\
             pub fn pick(x: &integer, y: &float) -> &integer { y += 0.5; x += 10; x }\n",
        ),
        (
            "lib/mid.loft",
            "use low;\n\npub struct El { pub n: integer, pub f: float }\n\n\
             pub fn go(el: El) -> text {\n  k = 5;\n  a = low::up(k, 2, el.n);\n  \
             l = &low::pick(k, el.f);\n  l += 100;\n  f = low::up;\n  b = f(el.n, 3, k);\n  \
             \"{a} {b} {k}\"\n}\n",
        ),
        (
            "main.loft",
            "use mid;\n\nfn main() {\n  e = mid::El { n: 1, f: 1.5 };\n  r = mid::go(e);\n  \
             println(\"{r} {e.n} {e.f}\");\n}\n",
        ),
    ] {
        fa::write(dir.join(file), text).expect("write a source");
    }
    let run = || {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env("LOFT_TRACE_PER_FILE", "1")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .args(["--native", "--lib", "lib", "main.loft"])
            .output()
            .expect("run loft");
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!said.contains("refused ("), "{said}");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).trim_end().to_string(),
        )
    };
    let says = |t: &str| (Some(0), t.to_string());
    assert_eq!(run(), says("7 5 118 5 2"), "the first build");
    edit(&dir, "lib/mid.loft", "k = 5", "k = 6");
    assert_eq!(run(), says("8 5 119 5 2"), "the calling file alone");
    edit(&dir, "lib/low.loft", "x += 10", "x += 20");
    assert_eq!(run(), says("8 5 129 5 2"), "the called file again");
    assert_eq!(run(), says("8 5 129 5 2"), "nothing moved");
}

/// @C102, @PLN253 — a build file by file that the C backend refuses builds nothing else in its
/// place.  Asked for native code it stops with exit 2 and says the file, the function, the reason,
/// and the two ways to run the program all the same; the whole build, where asked for, says the
/// refusal alone.  A plain run is interpreted, from its source, and says why in a checkout.  The
/// refused function stands in the program's own file first, and then in a library file whose
/// caller is built after an edit, while the library is placed from its header.
/// Answers by hand: `lb::twice(21)` is 42, and `lc::go(5)` is 105, or 106 once it calls `odd`.
/// @falsified-at e0b85fcb53: each `--native` build says the refusal without the file or a way on.
#[test]
fn a_refused_build_says_where_and_why_and_builds_nothing_else() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("refused-native");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    for (file, text) in [
        (
            "lib/lb.loft",
            "pub fn twice(n: integer) -> integer { n * 2 }\n\
             pub fn odd(n: integer) -> integer { n + 1 }\n",
        ),
        (
            "lib/lc.loft",
            "use lb;\n\npub fn go(n: integer) -> integer { n + 100 }\n",
        ),
        (
            "main.loft",
            "use lb;\nuse lc;\n\nfn main() {\n  println(\"answer {lb::twice(21)} {lc::go(5)}\");\n}\n",
        ),
    ] {
        fa::write(dir.join(file), text).expect("write a source");
    }
    let run = |per_file: &str, refuse: &str, native: bool| {
        let mut args = vec!["--lib", "lib", "main.loft"];
        if native {
            args.insert(0, "--native");
        }
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", per_file)
            .env("LOFT_C_REFUSE", refuse)
            .env("LOFT_TRACE_PER_FILE", "1")
            .env("LOFT_NO_CACHE", "1")
            .args(args)
            .output()
            .expect("run loft");
        let said = String::from_utf8_lossy(&out.stderr).replace('\\', "/");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).trim_end().to_string(),
            said,
        )
    };
    let refused = |got: (Option<i32>, String, String), file: &str, function: &str| {
        let (code, out, said) = got;
        assert_eq!((code, out.as_str()), (Some(2), ""), "{said}");
        let at = said
            .find("loft: ")
            .map_or("", |i| &said[i..])
            .trim_end()
            .to_string();
        let (first, second) = at.split_once('\n').unwrap_or((&at, ""));
        assert!(
            first.ends_with(&format!(
                "{file}: the C backend does not carry this program yet: {function}: refused on \
                 request (LOFT_C_REFUSE)"
            )),
            "{said}"
        );
        assert_eq!(
            second,
            "  LOFT_PER_FILE=0 builds all files of the program together; --interpret runs it \
             without a build.",
            "{said}"
        );
    };
    let plain = |got: (Option<i32>, String, String), answer: &str| {
        assert_eq!((got.0, got.1.as_str()), (Some(0), answer), "{}", got.2);
        assert!(
            got.2.contains("; running interpreted instead."),
            "{}",
            got.2
        );
    };
    refused(run("1", "main", true), "main.loft", "main");
    plain(run("1", "main", false), "answer 42 105");
    let whole = run("0", "main", true);
    assert_eq!((whole.0, whole.1.as_str()), (Some(2), ""), "{}", whole.2);
    assert!(!whole.2.contains("LOFT_PER_FILE=0"), "{}", whole.2);
    assert_eq!(run("1", "odd", true).1, "answer 42 105", "nothing calls it");
    edit(&dir, "lib/lc.loft", "n + 100", "lb::odd(n) + 100");
    refused(run("1", "odd", true), "lb.loft", "odd");
    plain(run("1", "odd", false), "answer 42 106");
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249, `@FR-B-Ref-Repoint` (a link binds again to any place) — functions whose link names
/// their `&` parameter and then a variable, called from another file with a variable and with a
/// field: by name, handed on (`pass`, `onward`), through a function value (`by_value`), and handed
/// the record of the field too (`held`), so that the body sees the field change.
/// Answers by hand, `k`, `e.n` and `e.m` starting at 1: `swing`, `pass` and `by_value` leave 4 each
/// time; `held(e, k, e.n)` makes `e.n` 5, `k` 4 and `e.m` 2; `held(e, e.n, k)` makes `k` 5, `e.n` 4
/// and `e.m` 3; `onward` leaves `e.n` 4 and makes `e.m` 4; `by_value` with `plus`, which has no such
/// link, makes `e.n` 15.  With the second bind taken out of `held`, what it adds goes to `a` and
/// `e.m` stays 1: `k` is 5 and then 6, and `e.n` is 5, then 16.
/// @falsified-at a9b3f4bbf9: `a field or an element handed to swing of another file, which names
///   it and a variable by one link`.
///   CHANNEL: the exit code and the output.
///   WITNESS: exit 2 at the first build.
///   HOLDS: a file whose functions have no such link (the test above this one).
#[test]
fn a_link_that_names_a_handed_place_and_a_variable_is_built_from_another_file() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("mixed-link");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    for (file, text) in [
        (
            "lib/low.loft",
            "pub struct El { pub n: integer, pub m: integer }\n\n\
             pub fn swing(a: &integer) { b = 2; p = &a; p = 4; p = &b; p += 1; }\n\
             pub fn plus(a: &integer) { a += 10; }\n\
             pub fn held(e: El, a: &integer, b: &integer) { x = e.m; b += 1; p = &a; p = 4; p = &x; p += 1; e.m = x; }\n",
        ),
        (
            "lib/mid.loft",
            "use low;\n\npub fn pass(a: &integer) { a += 1; low::swing(a); }\n\
             pub fn by_value(a: &integer, f: fn(&integer)) { a += 1; f(a); }\n\
             pub fn onward(e: low::El, a: &integer) { y = 1; low::held(e, a, y); }\n",
        ),
        (
            "main.loft",
            "use low;\nuse mid;\n\nfn main() {\n  k = 1;\n  e = low::El { n: 1, m: 1 };\n  \
             low::swing(k);\n  low::swing(e.n);\n  mid::pass(k);\n  mid::pass(e.n);\n  \
             mid::by_value(k, low::swing);\n  mid::by_value(e.n, low::swing);\n  low::held(e, k, e.n);\n  \
             low::held(e, e.n, k);\n  mid::onward(e, e.n);\n  mid::by_value(e.n, low::plus);\n  println(\"{k} {e.n} {e.m}\");\n}\n",
        ),
    ] {
        fa::write(dir.join(file), text).expect("write a source");
    }
    let answers = |t: &str, when: &str| {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .args(["--native", "--lib", "lib", "main.loft"])
            .output()
            .expect("run loft");
        let said = String::from_utf8_lossy(&out.stdout);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            (out.status.code(), said.trim_end()),
            (Some(0), t),
            "{when}: {err}"
        );
    };
    answers("5 15 4", "the first build");
    edit(&dir, "lib/low.loft", " p = &x;", "");
    answers("6 16 1", "no second bind in `held`");
}
