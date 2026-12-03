// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-Const-Foreign` and `@C179` — read-only data is protected when the program is BUILT.
//! Bytes the program does not own (`file_map`) are value-const, so a write to them is refused
//! before the program runs, on both backends.  The run-time lock an author could set,
//! `x#lock = …`, is removed (@C179): writing it, or reading it, is an error that says to
//! declare the value `const` instead — and a `const` value's every write is refused when the
//! program is built.
//!
//! @falsified-at: c8ccf70527 — the build before the removal: `d#lock = true` and `v#lock`
//!   compiled, so both removal cells ran.

use loft::file_access as fa;

fn loft_bin() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

/// Run `source` from a fresh directory; answers (stdout, stderr, exit code).
fn run(name: &str, source: &str, backend: &str) -> (String, String, i32) {
    let dir = std::env::temp_dir().join(format!(
        "loft_locked_{name}_{}_{}",
        backend.trim_start_matches('-'),
        std::process::id()
    ));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("create tempdir");
    let script = dir.join(format!("{name}.loft"));
    fa::write(&script, source).expect("write script");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg(backend)
        .arg(&script)
        .current_dir(&dir)
        .env("LOFT_TIMEOUT", "240")
        .output()
        .expect("invoke loft");
    let _ = fa::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// Bytes the program does not own: the write is refused before the program runs.
const FOREIGN: &str = r#"fn main() {
  src: vector<u8> = [1, 2, 3];
  assert(write_bytes("locked_fm.tmp", src), "write");
  m = file_map("locked_fm.tmp") ?? [];
  m += [4 as u8];
  println("reached {m}");
}
"#;

/// `x#lock`, set or read: an error naming the cure, before anything runs.
const REMOVED: [(&str, &str); 2] = [
    (
        "set",
        "struct D { n: integer }\nfn main() {\n  println(\"RAN\");\n  d = D { n: 1 };\n  \
         d#lock = true;\n  println(\"{d.n}\");\n}\n",
    ),
    (
        "read",
        "fn main() {\n  println(\"RAN\");\n  v = [1, 2];\n  if v#lock { println(\"locked\"); }\n}\n",
    ),
];

fn refused_when_built(backend: &str) {
    let (stdout, stderr, code) = run("foreign", FOREIGN, backend);
    assert_ne!(
        code, 0,
        "{backend} foreign: the write is refused; stdout {stdout:?}"
    );
    assert!(
        stdout.is_empty(),
        "{backend} foreign: the program ran: {stdout:?}"
    );
    assert!(
        stderr.contains("Cannot modify 'm': it holds read-only data the program does not own"),
        "{backend} foreign: the build-time refusal; stderr:\n{stderr}"
    );
    for (name, src) in REMOVED {
        let (stdout, stderr, code) = run(name, src, backend);
        assert_ne!(code, 0, "{backend} {name}: `#lock` must not build");
        assert!(
            stdout.is_empty(),
            "{backend} {name}: the program ran: {stdout:?}"
        );
        assert!(
            stderr.contains("#lock` is removed — declare the value `const`"),
            "{backend} {name}: the error names the cure; stderr:\n{stderr}"
        );
        assert!(!stderr.contains("panicked"), "{backend} {name}: {stderr}");
    }
}

#[test]
fn read_only_data_is_refused_when_built_interpreted() {
    refused_when_built("--interpret");
}

#[test]
fn read_only_data_is_refused_when_built_native() {
    refused_when_built("--native");
}
