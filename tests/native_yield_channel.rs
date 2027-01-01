// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! loft#1132 — `--native` carries the values a generator yields.  Every channel is held by
//! `tests/scripts/1132-a-generator-yield-rides-a-channel-that-carries-it.loft` and
//! `tests/scripts/a-generator-yields-a-tuple-with-a-text-member-on-both-backends.loft`.

use loft::file_access as fa;
use std::path::PathBuf;

fn loft_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

/// The CONTROL for the cell above: a by-value tuple from the same loop shape is carried, not
/// refused, and still answers correctly on `--native`.
///
/// This is the half that says the fix did not close the hole by refusing more.  The branch it
/// touches is reached only when the eager stride is ZERO, and a scalar tuple has a stride — so
/// if this cell ever starts refusing, the guard above is passing for the wrong reason.
///
/// `a_by_value_tuple_from_a_loop_body_is_not_refused` asks the same shape one level shallower —
/// that the EMIT carries no `compile_error!` and packs through the collector.  This one runs
/// rustc and checks the VALUE, which is the half an emit-level read cannot reach: the defect
/// this file gained a cell for was a type error in source that emitted perfectly well.
#[test]
fn a_by_value_tuple_from_a_loop_body_still_runs_on_native() {
    let dir = std::env::temp_dir();
    let lf = dir.join(format!("loft_1467_ok_{}.loft", std::process::id()));
    fa::write(
        &lf,
        "fn g(n: integer) -> iterator<(integer, integer)> {\n\
         \x20 for i in 0..n { yield (i, i * 11); }\n\
         }\n\
         fn main() { s = 0; for t in g(3) { s += t.0 + t.1; } print(\"{s}\\n\"); }\n",
    )
    .expect("write probe");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--native")
        .arg(&lf)
        .env("LOFT_TIMEOUT", "300")
        .output()
        .expect("spawn loft");
    let _ = fa::remove_file(&lf);
    assert!(
        out.status.success(),
        "a by-value tuple yield from a loop body must still COMPILE on --native:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "36",
        "…and answer what the interpreter answers"
    );
}
