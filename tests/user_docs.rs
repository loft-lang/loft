// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! Every program a user reads runs clean (`scripts/user_docs_check.py`): the shipped examples
//! exit 0, print something and say nothing on stderr; the guide pages (`tests/docs`), the
//! programs the reference fences are windows of (`tests/reference`) and the comparison pages
//! print no diagnostic they do not declare.  A diagnostic still listed in
//! `scripts/user_docs_check.baseline` is allowed; the baseline only shrinks, and a row the run
//! no longer needs fails too.  The release's bundle smoke (`release.yml`) runs the same script
//! on the examples, so a change that makes an example warn fails here, on its PR, and not first
//! at the tag.  Seconds: a hundred-odd small programs under `--interpret`.

use std::path::Path;

#[test]
fn every_program_a_user_reads_runs_clean() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = loft::platform::process::harness_command("python3")
        .arg(root.join("scripts/user_docs_check.py"))
        .arg("--loft")
        .arg(env!("CARGO_BIN_EXE_loft"))
        .arg("--root")
        .arg(root)
        .arg("--strict-baseline")
        .output()
        .expect("run scripts/user_docs_check.py");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
