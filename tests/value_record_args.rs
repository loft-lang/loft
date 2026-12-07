// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-ValueRecord`'s ARGUMENT ORDER CLAUSE — a record argument the C backend passes as its
//! fields is read when the call is made, after the arguments that write it.
//! `tests/scripts/a-record-argument-is-read-after-the-arguments-that-write-it.loft` answers its
//! hand-computed lines on the interpreter, `--native` and `--ship` (the tier that passes the
//! record as fields; the language suite cannot run it).
//!
//! @falsified-at: 2ce0429e2a — the C writer read every tuple argument's fields before the other
//!   arguments: `--ship` answered line 1 `39` there, and on main's 2026-12-01 build, which
//!   carries the same call emitter, `1 39`, `2 39`, `3 39`, `4 5` and `6 1` (the interpreter and
//!   `--native` the lines below).

const PROGRAM: &str =
    "tests/scripts/a-record-argument-is-read-after-the-arguments-that-write-it.loft";

const OUT: &str = "1 1039\n2 1039\n3 1039\n4 105\n5 239\n6 701\n";

#[test]
fn a_record_argument_is_read_after_the_arguments_that_write_it() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.extend(["--native", "--ship"]);
    }
    for mode in modes {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg(mode)
            .arg(root.join(PROGRAM))
            .env("LOFT_TIMEOUT", "300")
            .output()
            .expect("run loft");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(stdout, OUT, "{mode}\n{stderr}");
        assert!(!stderr.contains("not freed"), "{mode} leaks\n{stderr}");
    }
}
