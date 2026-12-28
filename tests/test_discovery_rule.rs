// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Which functions `--tests` runs, and how many it says it ran (`@FR-F-Test`).
//!
//! The cases, one rule in `Data::narrow_to_tests`, which `src/test_runner.rs`, the
//! interpreter's run of a program without `main` and the C backend's all ask:
//!
//! * a file that marks a function `#test` has said which functions are tests, so the
//!   marked ones are the whole set and every helper beside them is a helper, whatever
//!   its name (C23-R10);
//! * a name means nothing: a file that marks none keeps arity — every zero-parameter
//!   function runs, `test_*` or not and `main` included, and a parameter is the only way to
//!   say "not an entry point" (loft#1010).
//!
//! The counted total is the half a loft file cannot check about itself:
//! `tests/scripts/1010-test-runner-discovery.loft` says so in its own header, and
//! predicted that a move to a name-based rule would leave it passing — which is what
//! happened, and why the count is asserted from out here instead. The `(N fns: …)` line
//! is the cheapest reading of the rule there is.

use loft::file_access as fa;
use std::path::{Path, PathBuf};

fn loft_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

/// Write one source into a directory of its own and run `--tests` over it.
fn run_tests(case: &str, source: &str, extra: &[&str]) -> String {
    run_tests_env(case, source, extra, &[])
}

/// [`run_tests`] with environment variables set for the child.
fn run_tests_env(case: &str, source: &str, extra: &[&str], env: &[(&str, &str)]) -> String {
    let dir = std::env::temp_dir().join(format!("loft_discovery_{case}_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("case dir");
    let file = dir.join("subject.loft");
    fa::write(&file, source).expect("source");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--tests")
        .args(extra)
        .arg("subject.loft")
        .current_dir(&dir)
        .env("LOFT_TIMEOUT", "300")
        .envs(env.iter().copied())
        .output()
        .expect("loft --tests");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fa::remove_dir_all(&dir);
    combined
}

/// The `(N fns: a, b)` fragment of the per-file line, which names the set that ran.
fn ran_set(report: &str) -> String {
    report
        .lines()
        .find_map(|l| {
            let open = l.find(" (")?;
            let close = l.rfind(')')?;
            l.get(open + 2..close).map(str::to_string)
        })
        .unwrap_or_else(|| panic!("no per-file line in:\n{report}"))
}

const NAMED: &str = "\
fn helper_that_is_not_a_test() { println(\"HELPER RAN\"); }
fn testify() { println(\"NO_UNDERSCORE RAN\"); }
fn test() { println(\"BARE_TEST RAN\"); }
fn test_the_only_one() { assert(1 + 1 == 2, \"the named test runs\"); }
";

/// What `NAMED` runs: all four of its functions, none of them for its name.
const NAMED_SET: &str = "4 fns: helper_that_is_not_a_test, testify, test, test_the_only_one";

const MARKED: &str = "\
fn test_data() -> integer { println(\"HELPER RAN\"); 7 }
fn setup() { println(\"SETUP RAN\"); }
#test
fn reads_the_helper() { assert(test_data() == 7, \"the helper answers\"); }
";

const UNNAMED: &str = "\
fn first_entry() { assert(1 + 1 == 2, \"runs\"); }
fn second_entry() { println(\"SECOND RAN\"); }
fn opted_out(unused: integer) { println(\"PARAM RAN\"); assert(unused < 0, \"must not run\"); }
";

/// C23-R10 — the name gives nothing: an unmarked `test_*` beside a helper, `testify` and a
/// function called exactly `test` all run, as every zero-parameter function of a file that
/// marks none does, and nothing is said about the name.
#[test]
fn a_name_makes_no_test() {
    let report = run_tests("named", NAMED, &[]);
    assert_eq!(
        ran_set(&report),
        NAMED_SET,
        "a file that marks none runs every zero-parameter function:\n{report}"
    );
    for ran in ["HELPER RAN", "NO_UNDERSCORE RAN", "BARE_TEST RAN"] {
        assert!(
            report.contains(ran),
            "`{ran}`: the name decides nothing:\n{report}"
        );
    }
}

#[test]
fn a_mark_makes_the_rest_helpers_whatever_their_name() {
    let report = run_tests("marked", MARKED, &[]);
    assert_eq!(
        ran_set(&report),
        "1 fn: reads_the_helper",
        "a file that marks a test runs only the marked ones:\n{report}"
    );
    assert!(
        !report.contains("SETUP RAN"),
        "a helper beside a marked test must not run:\n{report}"
    );
}

#[test]
fn a_file_with_no_test_underscore_keeps_arity() {
    let report = run_tests("unnamed", UNNAMED, &[]);
    assert_eq!(
        ran_set(&report),
        "2 fns: first_entry, second_entry",
        "with no `test_*` every zero-parameter function is an entry point:\n{report}"
    );
    assert!(
        report.contains("SECOND RAN"),
        "including one that only prints:\n{report}"
    );
    assert!(
        !report.contains("PARAM RAN"),
        "a parameter is what opts out (loft#1010):\n{report}"
    );
}

/// `src/main.rs`'s generated entry point applies the same filter on purpose — a native
/// run that executes a different SET than the interpreter is a backend divergence the
/// suite would read as a wrong answer.
#[test]
fn the_native_entry_point_runs_the_same_set() {
    if !cc_available() {
        eprintln!("SKIP the_native_entry_point_runs_the_same_set: no rustc");
        return;
    }
    for (case, source, want) in [
        ("named_native", NAMED, NAMED_SET),
        ("marked_native", MARKED, "1 fn: reads_the_helper"),
        (
            "unnamed_native",
            UNNAMED,
            "2 fns: first_entry, second_entry",
        ),
    ] {
        let report = run_tests(case, source, &["--native"]);
        assert_eq!(
            ran_set(&report),
            want,
            "native ran a different set than the interpreter:\n{report}"
        );
    }
}

fn cc_available() -> bool {
    loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// The worked example for @F89 lives in the corpus and cannot count its own run, so the
/// count it predicts is checked here against the file itself.
#[test]
fn the_corpus_witness_reports_the_name_based_count() {
    let witness = Path::new("tests/scripts/1010-test-runner-discovery.loft");
    let source = fa::read_to_string(witness).expect("the discovery witness");
    let report = run_tests("witness", &source, &[]);
    assert_eq!(
        ran_set(&report),
        "1 fn: test_the_ordinary_shape",
        "the witness names a `test_*`, so that is the whole set:\n{report}"
    );
}

const ONE_FAILS: &str = "\
fn test_ok() { assert(1 + 1 == 2, \"ok\"); }
fn test_bad() { assert(1 + 1 == 3, \"the bad one\"); }
fn test_also_ok() { assert(2 * 2 == 4, \"also ok\"); }
";

/// A native run attributes a failure to the test that failed (loft#1649).  The file is
/// ONE binary, and its exit status used to be read once: one failing test marked every
/// test in the file failed, each with the same message and none named.  Each test is now
/// its own run of that binary, so the report matches the interpreter's.
#[test]
fn a_native_failure_names_the_test_that_failed() {
    for (case, extra) in [("attr_interp", &[][..]), ("attr_native", &["--native"][..])] {
        let report = run_tests(case, ONE_FAILS, extra);
        assert!(
            report.contains("1 failed, 2 passed"),
            "{case}: one of three tests fails:\n{report}"
        );
        assert!(
            report.contains("::test_bad  —  assertion failed: the bad one"),
            "{case}: the failing test is named with its assertion:\n{report}"
        );
        assert!(
            !report.contains("::test_ok  —") && !report.contains("::test_also_ok  —"),
            "{case}: the passing tests are not reported as failed:\n{report}"
        );
    }
}

/// loft#1865 — a file is compiled ONCE however many tests it has, and each test still runs on
/// a heap of its own.  The runner cloned the checked program and recompiled every function per
/// test function, so a file's test time grew with tests × size (300 small tests: 4.5 s, against
/// 0.18 s compiled once).  `LOFT_TIMING` reports one `byte_code_from` line per compile, which
/// makes the count observable; `LOFT_TEST_RECOMPILE=1` keeps the per-test path, and is the
/// control that the count can move.
#[test]
fn a_file_is_compiled_once_however_many_tests_it_has() {
    let src = "\
fn test_a() { v: vector<integer> = [1, 2]; v += [3]; assert(len(v) == 3, \"a\"); }
fn test_b() { v: vector<integer> = [7]; assert(len(v) == 1, \"b sees its own heap\"); }
fn test_c() { panic(\"c fails alone\"); }
";
    let compiles = |report: &str| {
        report
            .lines()
            .filter(|l| l.contains("byte_code_from"))
            .count()
    };
    let once = run_tests("compile_once", src, &[]);
    let per_test = run_tests_env(
        "compile_each",
        src,
        &[],
        &[("LOFT_TIMING", "1"), ("LOFT_TEST_RECOMPILE", "1")],
    );
    let timed = run_tests_env("compile_once_t", src, &[], &[("LOFT_TIMING", "1")]);
    assert_eq!(
        compiles(&per_test),
        3,
        "the control compiles per test:\n{per_test}"
    );
    assert_eq!(compiles(&timed), 1, "one compile for three tests:\n{timed}");
    // The verdicts are the per-test ones: two pass, the panic fails only its own test.
    for report in [&once, &timed, &per_test] {
        assert!(report.contains("FAIL  subject.loft::test_c"), "{report}");
        assert!(report.contains("(1 failed, 2 passed)"), "{report}");
    }
}

/// @PLN193 P2 — `LOFT_LEAK_CHECK=1` asks every function that returned cleanly whether it
/// left a store behind, on both backends, and does not ask one that faulted (the halt skips
/// scope-exit cleanup, so its residue is the halt's — the exemption `src/main.rs` applies at
/// a program's exit).  A test that does leave one is the subject of the test below.
#[test]
fn the_leak_gate_asks_a_clean_return_and_not_a_fault() {
    let src = "\
struct Node { value: integer, next: reference<Node>? }
fn test_a_walk_frees_what_it_built() {
  c = Node { value: 4, next: null };
  b = Node { value: 2, next: c };
  a = Node { value: 1, next: b };
  cur: Node? = a;
  total = 0;
  while cur != null { total = total + cur.value; cur = cur.next; }
  assert(total == 7, \"walked 1+2+4\");
}
// @EXPECT_FAIL: held on purpose
fn test_a_fault_is_not_asked() {
  held = [1, 2, 3];
  assert(len(held) == 0, \"held on purpose\");
}
";
    // Both backends run both: `@EXPECT_FAIL` means the same on each (LOFT_TEST.md), so the
    // declared fault passes as expected and the clean walk is what the armed gate must pass.
    for (case, extra, passed) in [
        ("leak_interp", &[][..], "2 passed"),
        ("leak_native", &["--native"][..], "2 passed"),
    ] {
        let armed = run_tests_env(case, src, extra, &[("LOFT_LEAK_CHECK", "1")]);
        assert!(
            armed.contains("test result: ok.")
                && armed.contains(passed)
                && !armed.contains("not freed"),
            "{case}: a clean return passes the armed gate and a declared fault is not asked:\n{armed}"
        );
    }
    // Unarmed, the runner says nothing about stores where none is left.
    let plain = run_tests("leak_unarmed", src, &[]);
    assert!(
        plain.contains("2 passed")
            && !plain.contains("not freed")
            && !plain.contains("did not free"),
        "{plain}"
    );
}

/// `@FR-H-FreeAll` — a store a test leaves behind is a defect in loft that its author cannot
/// cure, so `loft test` tells it in ONE line for the file, on both backends, and the run still
/// passes, `--deny-warnings` included; `LOFT_LEAK_CHECK=1` fails each such test by name.
///
/// The subject leaks because `LOFT_NO_OWNER_WITNESS=1` leaves out the release of a local that
/// holds now a record of its own and now an element.
/// `@falsified-at: 7a55ad76c6` — the runner says nothing without `LOFT_LEAK_CHECK=1`, and
/// with it counts types where it says stores and, on the interpreter, passes `test_number`.
#[test]
fn a_test_that_leaves_a_store_is_told_once_and_still_passes() {
    let src = "\
struct V { x: integer }
fn mk(i: integer) -> V { V { x: i } }
fn mixed(from: integer) -> integer {
  vs = [V { x: 1 }, V { x: 2 }];
  c = vs[0]!;
  n = 0;
  for i in from..4 { if i % 2 == 0 { c = mk(i); } else { c = vs[1]!; } n += c.x; }
  n
}
fn test_first() { assert(mixed(0) == 6, \"first\"); }
fn test_clean() { assert(1 == 1, \"clean\"); }
fn test_number() -> integer { mixed(0) }
fn test_last() { assert(mixed(0) == 6, \"last\"); }
// @EXPECT_FAIL: on purpose
fn test_a_fault_is_not_asked() { assert(mixed(0) == 7, \"on purpose\"); }
";
    let leaks = ("LOFT_NO_OWNER_WITNESS", "1");
    for (case, extra) in [
        ("left_interp", &["--deny-warnings"][..]),
        ("left_native", &["--native", "--deny-warnings"][..]),
    ] {
        let told = run_tests_env(case, src, extra, &[leaks]);
        let lines: Vec<&str> = told
            .lines()
            .filter(|l| l.contains("did not free"))
            .collect();
        assert_eq!(lines.len(), 1, "{case}: one line for the file:\n{told}");
        assert!(
            lines[0].contains(
                "subject.loft: loft did not free 6 stores made by test_first and 2 more tests (V×2). "
            ) && !lines[0].contains("kt="),
            "{case}: {}",
            lines[0]
        );
        assert!(
            told.contains("test result: ok. 5 passed") && !told.contains("not freed at"),
            "{case}: the tests pass, and nothing else is said:\n{told}"
        );
        let quiet = run_tests_env(case, src, &[extra, &["--no-warnings"]].concat(), &[leaks]);
        assert!(!quiet.contains("did not free"), "{case}:\n{quiet}");

        let armed = run_tests_env(case, src, extra, &[leaks, ("LOFT_LEAK_CHECK", "1")]);
        for name in ["test_first", "test_number", "test_last"] {
            assert!(
                armed.contains(&format!("FAIL  subject.loft::{name}  —")),
                "{case}: {name} fails under the gate:\n{armed}"
            );
        }
        assert!(
            armed.contains("(3 failed, 2 passed)")
                && armed.contains("2 store")
                && !armed.contains("did not free"),
            "{case}: only the tests that are asked fail, each with the stores it left:\n{armed}"
        );
    }
}
