// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-SliceBorrow` / `@FR-R-TextBorrow` — a text local bound to literals alone borrows its
//! bytes even beside a callee that writes a store: a constant is a parameter's equal there, as
//! no store write of the frame can move it (`store_text_borrow::slice_roots`).  The program also
//! runs under `LOFT_POISON=1`, where every growth moves its store, on both C tiers.
use std::path::PathBuf;
use std::process::Output;

const PROGRAM: &str = r#"
struct Doc { parts: vector<text> }
fn fill(d: Doc, k: integer) { for i in 0..k { d.parts += ["p{i}"]; } }
fn op(name: text, d: Doc) -> integer { fill(d, 3); len(name) + len(d.parts) }
fn run() -> integer {
  p0 = "first/path.hxf";
  p1 = "second.hxf";
  d = Doc { parts: [] };
  t = 0;
  for r in 0..4 { if (r & 1) == 0 { t += op(p0, d); } else { t += op(p1, d); } }
  t
}
fn main() {
  // Each call adds three parts first: 14 + 3, 10 + 6, 14 + 9, 10 + 12.
  assert_eq(run(), 78, "the names and the parts");
  println("ok");
}
"#;

fn loft(args: &[&str], env: &[(&str, &str)]) -> Output {
    let dir = std::env::temp_dir().join(format!("loft_literal_text_borrow_{}", std::process::id()));
    loft::file_access::create_dir_all(&dir).expect("temp dir");
    let prog = dir.join("literal.loft");
    loft::file_access::write(&prog, PROGRAM).expect("write program");
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.args(args)
        .arg(&prog)
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_NO_CACHE", "1")
        .env_remove("LOFT_NO_SLICE_BORROW")
        .env_remove("LOFT_NO_TEXT_BORROW")
        .env_remove("LOFT_TRACE_TEXT_BORROW");
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().expect("spawn loft")
}

#[test]
fn a_literal_local_beside_a_store_writing_callee_text_borrows() {
    let out = loft(
        &[
            "--ship",
            "--native",
            "--native-emit",
            loft::platform::null_sink(),
        ],
        &[("LOFT_TRACE_TEXT_BORROW", "1")],
    );
    let trace = String::from_utf8_lossy(&out.stderr);
    for v in ["p0", "p1"] {
        assert!(
            trace.contains(&format!("n_run: `{v}` borrows a parameter's text")),
            "{v} borrows:\n{trace}"
        );
    }
    for mode in ["--native", "--ship"] {
        let out = loft(&[mode], &[("LOFT_POISON", "1")]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.trim_end().ends_with("ok"),
            "{mode}: exit {:?}\nstdout: {stdout}\nstderr: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
