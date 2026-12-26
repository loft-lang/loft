// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @PLN239 P5 S5, `@FR-L-CapKeep` — a bind `f = g` of closures after which nothing reads `g` is a
//! move, and so is a build `g = fn() {…}` whose captures nothing reads after it: the frame's record
//! local gives the record to `g`.  Each closure then has one name and no release compares stores at run time.
//!
//! The programs answer the same with and without the move, so the suite cell
//! (`L-CapKeep/239-a-closure-kept-by-a-bind-nothing-reads-after-has-one-name.loft`) cannot see it.
//! This pins the IR of `tests/fixtures/closure_bind_move.loft`, read off `loft introspect`: which
//! functions hold no store test, which still do, and that `LOFT_NO_KEEP_MOVE=1` puts them back.
use std::path::{Path, PathBuf};

const TESTS: &[&str] = &["OpDistinctStore", "OpStoreLive", "OpFnRefDetachShared"];
/// Nothing reads the first name after the bind.
const MOVED: &[&str] = &[
    "n_every_pass",
    "n_one_pass",
    "n_called_before",
    "n_per_arm",
    "n_built_scalar",
    "n_built_vector",
    "n_built_on_some",
    "n_built_per_arm",
    // A closure that waits for a generator's handle (`scopes/called_closures.rs`) is moved too.
    "n_built_generator",
    "n_waits_twice",
    "n_waits_on_one_path",
    "n_waits_in_a_pass",
    "n_lent_to_a_call",
];
/// Something may, or may read what the closure captured: the frame still compares stores.
const KEPT: &[&str] = &[
    "n_called_after",
    "n_two_names",
    "n_handed_on",
    "n_built_capture_read",
    "n_built_view_read",
    "n_built_outer",
    // With no pass, the name still holds the closure that waits.
    "n_waits_past_no_pass",
];

/// The run-time store tests in the IR of each function of the fixture.
fn store_tests(env: &[(&str, &str)]) -> impl Fn(&str) -> usize {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/closure_bind_move.loft");
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.arg("introspect").arg(&src).env("LOFT_TIMEOUT", "120");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft introspect");
    let ir = String::from_utf8_lossy(&out.stdout).into_owned();
    move |name| {
        let head = format!("fn {name}(");
        let from = ir
            .find(&head)
            .unwrap_or_else(|| panic!("{name} not in the IR dump"));
        let body = &ir[from..];
        let body = &body[..body.find("\n}").unwrap_or(body.len())];
        TESTS.iter().map(|t| body.matches(t).count()).sum()
    }
}

#[test]
fn a_bind_nothing_reads_after_leaves_no_store_test() {
    let tests = store_tests(&[]);
    for name in MOVED {
        assert_eq!(tests(name), 0, "{name}: every release is a plain one");
    }
    for name in KEPT {
        assert!(tests(name) > 0, "{name}: two names may hold one closure");
    }
}

#[test]
fn the_switch_puts_the_store_tests_back() {
    let tests = store_tests(&[("LOFT_NO_KEEP_MOVE", "1")]);
    for name in MOVED.iter().chain(KEPT) {
        assert!(tests(name) > 0, "{name}: LOFT_NO_KEEP_MOVE=1 moves nothing");
    }
}

/// `@FR-L-CapOwn`, `@FR-L-CapHeap` — a closure a call hands back is shared, not copied, where a
/// copy could be told from it: the answers of `tests/fixtures/2929x_closure_never_copied.loft`.
/// With `tests/falsified/2929x-a-closure-a-copy-would-be-told-from-is-never-copied.patch` three of
/// its four tests fail on either backend.
#[test]
fn a_closure_a_copy_would_be_told_from_is_never_copied() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/2929x_closure_never_copied.loft");
    for backend in [&[][..], &["--native"][..]] {
        let out =
            loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")))
                .arg("test")
                .args(backend)
                .arg(&src)
                .current_dir(env!("CARGO_TARGET_TMPDIR"))
                .env("LOFT_TIMEOUT", "300")
                .output()
                .expect("spawn loft test");
        let said = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && said.contains("4 passed"),
            "{backend:?}: {said}"
        );
    }
}
