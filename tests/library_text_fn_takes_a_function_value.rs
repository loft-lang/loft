// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-L-Apply` (loft#2842) — a library function that returns `text` and takes a `fn(…)`
//! parameter gets the whole function value, however the caller spells it.
//!
//! From the interpreter, a library's text function is called through its compiled artifact
//! with the destination passed along.  A function value is a pair, the definition number and
//! the closure, and a literal that captures nothing or a function name pushes only the number.
//! The call must still hand the pair: a literal, a name and a variable, each bound, inside a
//! format string and appended with `+=`, with a local read after the call.
//!
//! This is a Rust test because the language suite cannot reach the case: `loft --tests` builds
//! no unit of a package of its own.
//!
//! Falsified: on a build whose `gen_dest_call_args` pushes a `fn` argument with a plain
//! `generate` (main @ dc17c73ce8), `--interpret` stops with an internal compiler error,
//! `var_pos underflow … variable 'first'` (exit 101): each short push leaves the frame without
//! the closure half.  The C backend answers right there too.
use loft::file_access as fa;
use std::path::PathBuf;

const LIBRARY: &str = r#"pub fn tag(v: vector<integer>, f: fn(integer) -> integer) -> text {
  "n {f(len(v))}"
}
pub fn ten(x: integer) -> integer { x * 10 }
"#;

const PROGRAM: &str = r#"use fnlib;
fn main() {
  c = [1, 2, 3, 4];
  a = fnlib::tag(c, fn(x: integer) -> integer { x + 1 });
  b = fnlib::tag(c, fnlib::ten);
  g = fn(x: integer) -> integer { x * 2 };
  d = fnlib::tag(c, g);
  e = "[{fnlib::tag(c, fn(x: integer) -> integer { x + 2 })}]";
  f = "";
  f += fnlib::tag(c, fnlib::ten);
  first = c[0];
  println("{a} / {b} / {d} / {e} / {f} / {first} {len(c)}");
}
"#;

/// A directory holding the package `fnlib` and the program beside it.
fn fixture() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_lib_text_fn_value_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("fnlib/src")).expect("mkdir");
    fa::write(
        dir.join("fnlib/loft.toml"),
        "[package]\nname = \"fnlib\"\nversion = \"0.1.0\"\n",
    )
    .expect("manifest");
    fa::write(dir.join("fnlib/src/fnlib.loft"), LIBRARY).expect("library");
    fa::write(dir.join("p.loft"), PROGRAM).expect("program");
    dir
}

#[test]
fn a_library_text_function_gets_the_whole_function_value() {
    let dir = fixture();
    let want = "n 5 / n 40 / n 8 / [n 6] / n 40 / 1 4";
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
            out.status.success() && stdout.trim_end() == want,
            "[{backend}] expected `{want}`:\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = fa::remove_dir_all(&dir);
}
