// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-N-Guard` — a guarded `&τ?` parameter reads present until it is written.
//!
//! A test of one name proves it, and a `&τ?` parameter is a name: past
//! `if v == null { return … }` it reads as `&τ`, and storing it into an `integer` parameter
//! owes no discharge.  Handed on to another `&` parameter it is written, and the proof ends:
//! the read after that is warned (`@FR-N-Store`).
//!
//! **This is the gate; no suite cell can be.**  The defect is a warning that must NOT fire,
//! and the suite's `@EXPECT_WARNING` and `make falsify` see only a warning that is missing,
//! never one too many.  So the notices are counted here, on both backends.
//!
//! @falsified-at: d460a94fd9 — the installed main prints 2 notices (the guarded read at
//!   `bump` warned as well), this tree 1.

use loft::file_access as fa;
use std::io::Write;
use std::path::PathBuf;

const PROGRAM: &str = r#"
fn get(b: boolean) -> integer? { if b { 5 } else { null } }
fn f(x: integer) -> integer { x + 1 }
fn clear(x: &integer?) { x = null; }
fn bump(v: &integer?) -> integer { if v == null { return -1; } r = f(v); v = r; r }
fn bump_cleared(v: &integer?) -> integer { if v == null { return -1; } clear(v); f(v) }

fn main() {
  x = get(true);
  y = get(false);
  z = get(true);
  a = bump(x);
  b = bump(y);
  c = bump_cleared(z);
  println("{a} {x} {b} {c}");
}
"#;

fn assert_backend(backend: &str) {
    let dir = std::env::temp_dir().join(format!(
        "loft_narrowing_reference_param_{}",
        backend.trim_matches('-')
    ));
    fa::create_dir_all(&dir).expect("scratch dir");
    let path: PathBuf = dir.join("guarded_reference_param.loft");
    fa::create(&path)
        .expect("write program")
        .write_all(PROGRAM.as_bytes())
        .expect("write program");
    let out = loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")))
        .arg(backend)
        .arg(&path)
        .env("LOFT_TIMEOUT", "180")
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("failed to invoke loft binary");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let diag = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(0),
        "[{backend}] the program must run\n{stdout}\n---\n{diag}"
    );
    // Hand-computed: bump(x) = f(5) = 6 and writes x = 6; bump(y) = -1 (absent);
    // bump_cleared(z) = f(null) = null.
    assert!(
        stdout.contains("6 6 -1 null"),
        "[{backend}] the values\n{stdout}"
    );
    // The one read the proof does not reach: `f(v)` after `clear(v)`.
    let n = diag.matches("is stored into parameter 1 of `f`").count();
    assert_eq!(
        n, 1,
        "[{backend}] want exactly 1 notice (after `clear`), got {n}\n{diag}"
    );
}

#[test]
fn a_guarded_reference_parameter_reads_present_interpret() {
    assert_backend("--interpret");
}

#[test]
fn a_guarded_reference_parameter_reads_present_native() {
    assert_backend("--native");
}
