// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-TextBorrow`'s store clause and `@FR-O-Borrow-Final` — a function whose result
//! borrows its parameter (`-> text` typed `text["self"]`) returns `self.defs[d].name ?? ""`
//! as a view of the parameter's store, whatever collection keys the vector the element is
//! read from.  An element of a vector an index keys (`hash<T[k]>`, `index<…>`, `sorted<…>`
//! beside it) is read through `OpVectorRef[Nullable]`, which the clause's place test and the
//! read-only op list knew only as `OpGetVector[Nullable]`: the `??` temp was then copied into
//! a frame `String` the borrowing return never freed, one buffer per call (loft#2718, the
//! nightly valgrind sweep's leak in the parser library).  The leak half reads the
//! interpreter's text ledger (`LOFT_TEXT_TIMELINE=1`); the value half runs both backends.
use std::path::PathBuf;

const PROGRAM: &str = r#"
struct Def { name: text, nr: integer }
struct Plain { defs: vector<Def> }
struct Hashed { defs: vector<Def>, idx: hash<Def[name]> }
struct Indexed { defs: vector<Def>, idx: index<Def[nr]> }
struct Sorted { defs: vector<Def>, idx: sorted<Def[nr]> }

fn plain_name(self: Plain, d: integer) -> text {
  if d >= 0 && d < len(self.defs) { return self.defs[d].name ?? ""; }
  ""
}
fn hashed_name(self: Hashed, d: integer) -> text {
  if d >= 0 && d < len(self.defs) { return self.defs[d].name ?? ""; }
  ""
}
fn indexed_name(self: Indexed, d: integer) -> text {
  if d >= 0 && d < len(self.defs) { return self.defs[d].name ?? ""; }
  ""
}
fn sorted_name(self: Sorted, d: integer) -> text {
  if d >= 0 && d < len(self.defs) { return self.defs[d].name ?? ""; }
  ""
}

fn main() {
  p = Plain { defs: [Def { name: "ab", nr: 1 }, Def { name: "cde", nr: 2 }] };
  h = Hashed { defs: [Def { name: "ab", nr: 1 }, Def { name: "cde", nr: 2 }] };
  x = Indexed { defs: [Def { name: "ab", nr: 1 }, Def { name: "cde", nr: 2 }] };
  s = Sorted { defs: [Def { name: "ab", nr: 1 }, Def { name: "cde", nr: 2 }] };
  // Five calls each, the indexes 0, 1, 0, 1, 2: "ab" + "cde" + "ab" + "cde" + "" — 10.
  t = 0;
  for i in 0..5 {
    d = if i == 4 { 2 } else { i % 2 };
    t += len(plain_name(p, d)) + len(hashed_name(h, d)) * 10;
    t += len(indexed_name(x, d)) * 100 + len(sorted_name(s, d)) * 1000;
  }
  assert_eq(t, 11110, "every collection answers 10 characters over five calls");
  assert_eq(hashed_name(h, 1), "cde", "a keyed element's name");
  assert_eq(sorted_name(s, 5), "", "past the end");
  println("keyed text returns ok");
}
"#;

fn run(args: &[&str], env: &[(&str, &str)]) -> (bool, String, String) {
    let dir = std::env::temp_dir().join(format!("loft_keyed_text_borrow_{}", std::process::id()));
    loft::file_access::create_dir_all(&dir).expect("temp dir");
    let prog = dir.join("keyed.loft");
    loft::file_access::write(&prog, PROGRAM).expect("write program");
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.args(args)
        .arg(&prog)
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_NO_CACHE", "1")
        .env_remove("LOFT_NO_TEXT_BORROW");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_keyed_element_text_returned_through_a_borrow_leaves_no_buffer_text_borrow() {
    let (ok, stdout, stderr) = run(&["--interpret"], &[("LOFT_TEXT_TIMELINE", "1")]);
    assert!(
        ok && stdout.contains("keyed text returns ok"),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stderr.contains("NO text leak"),
        "a `??` temp over a keyed vector's element text must borrow, not orphan a copy\n{stderr}"
    );
}

#[test]
fn a_keyed_element_text_answers_the_same_on_both_backends_text_borrow() {
    for backend in ["--interpret", "--native"] {
        let (ok, stdout, stderr) = run(&[backend], &[]);
        assert!(
            ok && stdout.contains("keyed text returns ok"),
            "{backend}\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }
}
