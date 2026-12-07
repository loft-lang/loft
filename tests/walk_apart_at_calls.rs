// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-WalkPlain` x `@FR-I-Position` x `@FR-F-ParamHeap` (@PLN241 P1a, claim C3) — a `pub`
//! function of a package is called from outside the unit the package is built in.
//!
//! A package with a `loft.toml` is compiled alone, and that one artifact serves every program
//! that uses it.  Here the package calls its own `pub walk` once, with two locals that are
//! apart, and the program calls it with one vector twice.  The package's unit sees only the
//! first call, so it must not show `walk`'s two parameters apart: the walk stays followed in
//! the program's call, standing on 2 when 1 is removed and going on with 3.  A build that took
//! `walk`'s calls as all in view answers `1 2 4 ` there, under `loft --interpret`, which runs
//! the package from its own unit.
//!
//! This is a Rust test because the language suite cannot reach the case: `loft --tests` builds
//! no unit of a package of its own.  The rule's other cells are suite cells under
//! `rules/rewrites/R-WalkPlain/` (@PLN241 P1, P1a).
//!
//! Falsified: on a build whose `Parser::callable_from_outside` answers false, the interpreter
//! answers `1 2 4  | [2,3,4] / 2 3 4  | [3,4]`; the C backend answers right there too.
use loft::file_access as fa;
use std::path::PathBuf;

const LIBRARY: &str = r#"pub struct Bag { pub items: vector<integer> }
pub fn drop_first(c: Bag) { c.items.remove(0); }
pub fn walk(walked: vector<integer>, c: Bag) -> text {
  out = "";
  for n in walked { if n == 2 { drop_first(c); } out += "{n} "; }
  out
}
fn hidden(walked: vector<integer>, c: Bag) -> text {
  out = "";
  for n in walked { if n == 2 { drop_first(c); } out += "{n} "; }
  out
}
pub fn through(c: Bag) -> text { hidden(c.items, c) }
pub fn own_use() -> text {
  b = Bag { items: [7, 8, 9] };
  v = [1, 2, 3, 4];
  walk(v, b)
}
"#;

const PROGRAM: &str = r#"use walklib;
fn main() {
  b = walklib::Bag { items: [1, 2, 3, 4] };
  r1 = walklib::walk(b.items, b);
  s1 = "{b.items}";
  r2 = walklib::through(b);
  println("{r1}| {s1} / {r2}| {b.items} / {walklib::own_use()}");
}
"#;

/// A directory holding the package `walklib` and the program beside it.
fn fixture() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_walk_apart_lib_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("walklib/src")).expect("mkdir");
    fa::write(
        dir.join("walklib/loft.toml"),
        "[package]\nname = \"walklib\"\nversion = \"0.1.0\"\n",
    )
    .expect("manifest");
    fa::write(dir.join("walklib/src/walklib.loft"), LIBRARY).expect("library");
    fa::write(dir.join("p.loft"), PROGRAM).expect("program");
    dir
}

#[test]
fn a_pub_function_the_package_calls_apart_keeps_its_walk_followed() {
    let dir = fixture();
    let want = "1 2 3 4 | [2,3,4] / 2 3 4 | [3,4] / 1 2 3 4 ";
    for backend in ["--interpret", "--native"] {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg(backend)
            .arg(dir.join("p.loft"))
            .arg("--lib")
            .arg(&dir)
            .env("LOFT_TIMEOUT", "120")
            .current_dir(&dir)
            .output()
            .expect("spawn loft");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.trim_end() == want.trim_end(),
            "[{backend}] expected `{want}`:\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = fa::remove_dir_all(&dir);
}
