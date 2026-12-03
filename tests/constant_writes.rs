// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-H-WriteLocked-Static` — a constant is never written: a write whose place is inside a
//! constant is refused when the program is BUILT, on both backends, on every route that names
//! the constant — an element write, an append, the same inside a closure body.  A bind copies
//! (`v = NAMES`) and so does a parameter that writes (a plain function, a generic one), so
//! those routes write a copy and the constant reads as declared.  Each cell prints `RAN` first:
//! a refusal at run time would print it, one at build time does not.
//!
//! @falsified-at: 0526fcd0e2 — main before the refusal: the three write cells printed
//!   `RAN` and then halted on the run-time report ("write to a constant"), on both backends.

use loft::file_access as fa;
use std::path::PathBuf;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "loft_constant_writes_{name}_{}",
        std::process::id()
    ));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// Run `body` (the statements of `main` after `println("RAN")`) on `backend`; answers
/// (stdout, stderr).
fn run(name: &str, extra: &str, body: &str, backend: &str) -> (String, String) {
    let dir = scratch(&format!("{name}_{}", backend.trim_start_matches('-')));
    let file = dir.join("p.loft");
    fa::write(
        &file,
        format!("PRIMES = [2, 3, 5, 7];\n{extra}fn main() {{\n  println(\"RAN\");\n  {body}\n}}\n"),
    )
    .expect("write program");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg(backend)
        .arg(&file)
        .current_dir(&dir)
        .env("LOFT_TIMEOUT", "240")
        .output()
        .expect("invoke loft");
    let _ = fa::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const REFUSED: [(&str, &str); 3] = [
    ("element", "PRIMES[0] = 9;"),
    ("append", "PRIMES += [11];"),
    ("closure", "f = fn() { PRIMES[0] = 9; }; f();"),
];

/// The writes that reach a copy: the constant reads as declared after each.
const COPIED: [(&str, &str, &str); 3] = [
    (
        "bind",
        "",
        "p = PRIMES; p[0] = 9; println(\"{p} {PRIMES}\");",
    ),
    (
        "parameter",
        "fn fill(v: vector<integer>) { for i in 0..len(v) { v[i] = 9; } }\n",
        "fill(PRIMES); println(\"{PRIMES}\");",
    ),
    (
        "generic",
        "fn put<T>(v: vector<T>, x: T) { v[0] = x; }\n",
        "put(PRIMES, 9); println(\"{PRIMES}\");",
    ),
];

fn check(backend: &str) {
    for (name, body) in REFUSED {
        let (stdout, stderr) = run(name, "", body, backend);
        assert_eq!(
            stdout, "",
            "{backend} {name}: the program ran; the write is refused when it is built\n{stderr}"
        );
        assert!(
            stderr.contains("Cannot modify constant 'PRIMES': a constant is read-only"),
            "{backend} {name}: the refusal names the constant\n{stderr}"
        );
    }
    let want = [
        "RAN\n[9,3,5,7] [2,3,5,7]\n",
        "RAN\n[2,3,5,7]\n",
        "RAN\n[2,3,5,7]\n",
    ];
    for ((name, extra, body), want) in COPIED.iter().zip(want) {
        let (stdout, stderr) = run(name, extra, body, backend);
        assert_eq!(
            stdout, want,
            "{backend} {name}: a copy is written\n{stderr}"
        );
    }
}

#[test]
fn a_write_into_a_constant_is_refused_when_built_interpreted() {
    check("--interpret");
}

#[test]
fn a_write_into_a_constant_is_refused_when_built_native() {
    check("--native");
}
