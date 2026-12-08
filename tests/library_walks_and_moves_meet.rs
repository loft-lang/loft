// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-I-Position` x `@FR-C-Own` (loft#2843) — a walk and a vector move on opposite sides of a
//! compiled library meet: one walk table per context, so a move either side makes reaches a
//! walk either side runs.
//!
//! Under `loft --interpret` a library runs as its compiled unit, on the interpreter's stores.
//! Routes, each removing index 0 while the walk stands on 2 (index 1), so the walk goes on with
//! 3: a walk in the program whose library callee removes; a walk in the library whose function
//! value, run by the interpreter, removes; the same with the library's own function handed as
//! the value; a library walk that returns early, then walks again; a recursion in the library
//! over one vector; a library generator stepped by the program, which removes between steps; a
//! library slice walk whose bounds move.  And a reorder the program makes, in a function value,
//! under a walk the library runs, halts as in one unit.
//!
//! This is a Rust test because the language suite cannot reach the case: `loft --tests` builds
//! no unit of a package of its own.
//!
//! Falsified: on main @ dc17c73ce8 (each runtime its own table) `--interpret` answers
//! `1 2 4 / 7 / 7 / 409 / 124 / 1 2 4 / 10`, every route wrong, and the reorder runs unseen;
//! the C backend answers right there too.
use loft::file_access as fa;
use std::path::PathBuf;

const LIBRARY: &str = r#"pub fn rm0(w: vector<integer>) { w.remove(0); }
pub fn i2(v: vector<integer>, f: fn(vector<integer>)) -> integer {
  s = 0;
  for e in v { s += e; if e == 2 { f(v); } }
  s
}
pub fn first_over(v: vector<integer>, t: integer, f: fn(vector<integer>)) -> integer {
  for e in v { if e == 2 { f(v); } if e > t { return e; } }
  -1
}
pub fn twice(v: vector<integer>, f: fn(vector<integer>)) -> integer {
  a = first_over(v, 2, f);
  s = 0;
  for e in v { s += e; }
  a * 100 + s
}
pub fn deeper(v: vector<integer>, depth: integer, f: fn(vector<integer>)) -> integer {
  out = 0;
  for e in v {
    out = out * 10 + e;
    if depth == 0 && e == 2 { f(v); }
    if depth < 1 && e == 3 { out = out * 1000 + deeper(v, depth + 1, f); }
  }
  out
}
pub fn each(v: vector<integer>) -> iterator<integer> { for n in v { yield n; } }
pub fn slice_sum(v: vector<integer>, f: fn(vector<integer>)) -> integer {
  s = 0;
  for e in v[1..4] { s += e; if e == 3 { f(v); } }
  s
}
"#;

const PROGRAM: &str = r#"use walklib2;
fn main() {
  a = [1, 2, 3, 4];
  o = "";
  for e in a { o += "{e} "; if e == 2 { walklib2::rm0(a); } }
  b = [1, 2, 3, 4];
  r2 = walklib2::i2(b, fn(w: vector<integer>) { w.remove(0); });
  c = [1, 2, 3, 4];
  r3 = walklib2::i2(c, walklib2::rm0);
  d = [1, 2, 3, 4];
  r4 = walklib2::twice(d, fn(w: vector<integer>) { w.remove(0); });
  e = [1, 2, 3, 4];
  r5 = walklib2::deeper(e, 0, fn(w: vector<integer>) { w.remove(0); });
  f = [1, 2, 3, 4];
  g = "";
  for x in walklib2::each(f) { g += "{x} "; if x == 2 { f.remove(0); } }
  h = [1, 2, 3, 4, 5];
  r7 = walklib2::slice_sum(h, fn(w: vector<integer>) { w.remove(0); });
  println("{o}/ {r2} / {r3} / {r4} / {r5} / {g}/ {r7}");
}
"#;

const REORDER: &str = r#"use walklib2;
fn main() {
  v = [3, 1, 2];
  s = walklib2::i2(v, fn(w: vector<integer>) { w.sort(); });
  println("not halted {s}");
}
"#;

/// A directory holding the package `walklib2` and the programs beside it.
fn fixture() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_lib_walks_meet_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("walklib2/src")).expect("mkdir");
    fa::write(
        dir.join("walklib2/loft.toml"),
        "[package]\nname = \"walklib2\"\nversion = \"0.1.0\"\n",
    )
    .expect("manifest");
    fa::write(dir.join("walklib2/src/walklib2.loft"), LIBRARY).expect("library");
    fa::write(dir.join("p.loft"), PROGRAM).expect("program");
    fa::write(dir.join("r.loft"), REORDER).expect("reorder program");
    dir
}

fn run(dir: &std::path::Path, backend: &str, file: &str) -> std::process::Output {
    loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg(backend)
        .arg(dir.join(file))
        .arg("--lib")
        .arg(dir)
        .env("LOFT_TIMEOUT", "120")
        .current_dir(dir)
        .output()
        .expect("spawn loft")
}

#[test]
fn a_walk_and_a_move_across_a_compiled_library_meet() {
    let dir = fixture();
    // Hand-computed: each removal of index 0 at 2 leaves the walk going on with 3.  `twice`:
    // `first_over` returns 3, then 2+3+4.  `deeper`: 1, 2, 3 then the inner walk over
    // [2,3,4]: 123 * 1000 + 234, then 4.  The slice [1..4) of [1,2,3,4,5] gives 2, 3 then 4.
    let want = "1 2 3 4 / 10 / 10 / 309 / 1232344 / 1 2 3 4 / 9";
    for backend in ["--interpret", "--native"] {
        let out = run(&dir, backend, "p.loft");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.trim_end() == want,
            "[{backend}] expected `{want}`:\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let out = run(&dir, backend, "r.loft");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success()
                && !stdout.contains("not halted")
                && stderr.contains("cannot reorder a vector"),
            "[{backend}] a reorder under the library's walk must halt:\n{stdout}\n{stderr}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}
