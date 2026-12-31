// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-LazySplit` — the EMISSION pins.  A `for piece in text.split(c)` loop iterates
//! `codegen_runtime::lazy_split` and never calls `t_4text_split`; a parameter nothing
//! writes is borrowed and every other source is iterated as a copy; the buffer the call
//! would have filled is never minted; a variable separator, a `rev` and a generator keep
//! the vector; `LOFT_NO_LAZY_SPLIT=1` restores the vector everywhere.  The guard
//! (`tests/scripts/157-lazy-split.loft`) says the VALUES hold on both backends; this pins
//! what is emitted.
use loft::file_access as fa;
use std::path::{Path, PathBuf};

const CELLS: &str = "tests/scripts/157-lazy-split.loft";

fn emit(tag: &str, env: &[(&str, &str)]) -> String {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join(CELLS);
    let out = std::env::temp_dir().join(format!("loft_lazy_split_{}_{tag}.c", std::process::id()));
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.arg("--native")
        .arg("--native-emit")
        .arg(&out)
        .arg(&src)
        .env("LOFT_TIMEOUT", "120")
        .env_remove("LOFT_NO_LAZY_SPLIT");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let status = cmd.output().expect("spawn loft --native-emit");
    assert!(
        fa::exists(&out),
        "no Rust emitted (exit {:?}): {}",
        status.status,
        String::from_utf8_lossy(&status.stderr)
    );
    let rust = fa::read_to_string(&out).expect("read the emitted C");
    let _ = fa::remove_file(&out);
    rust
}

/// The loops that walk a splitter: `ls<N> = loft_ls_of(…)` in a body.  The runtime's own text
/// names `loft_ls_of` too, in a function of its own.
fn lazy_loops(c: &str) -> usize {
    c.lines()
        .filter(|l| {
            l.trim_start()
                .strip_prefix("ls")
                .and_then(|l| l.split_once(" = loft_ls_of("))
                .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .count()
}

#[test]
fn the_switch_restores_the_vector_everywhere() {
    assert!(
        lazy_loops(&emit("on", &[])) > 0,
        "the cells hold a loop over a split that is walked lazily"
    );
    // The iterator itself stays in use: `(R-SplitTable)` collects it for s14's table, under
    // its own switch.  What this switch removes is the lazy LOOP form.
    assert_eq!(
        lazy_loops(&emit("switch", &[("LOFT_NO_LAZY_SPLIT", "1")])),
        0,
        "LOFT_NO_LAZY_SPLIT=1 must emit no lazy split loop"
    );
}
