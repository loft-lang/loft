// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! loft#952 — what the execution watchdog says when it stops a run.
//!
//! The watchdog is the guaranteed-termination layer and it always worked; what it could
//! not do was say WHERE. An interpreted run checkpointed once, with the literal
//! `"<entry>"`, so every report read `phase=run-interpret fn=<entry> file=?:0` — three
//! placeholders and no location. A slow test therefore became an undebuggable `SIGABRT`,
//! and the reporter recovered the culprit by grepping raw output for a repeating error
//! line. `--native` had named its function per call all along; this is the interpreter
//! catching up.
//!
//! Asserted here is the part a person acts on: that the report names the loft FUNCTION
//! the run was in, the FILE it lives in, and — under `--tests`, where discovery sweeps in
//! every sibling it can reach — the TEST it was reached from. The timings are not
//! asserted; they move with the machine and pinning them would make this a
//! change-detector.

use loft::file_access as fa;
use std::path::PathBuf;

fn loft_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

/// Write `body` to a temp `.loft` file, run it with a short deadline, return stdout+stderr.
///
/// `extra` carries `--tests` where a cell needs it. The deadline is short on purpose: the
/// hard kill lands at `3 + 2` seconds, so a cell that fails to fire ends the test rather
/// than the run.
fn run_until_deadline(name: &str, body: &str, extra: &[&str]) -> String {
    let path = std::env::temp_dir().join(format!("loft_timeout_{name}.loft"));
    fa::write(&path, body).expect("write probe");
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.arg("--interpret");
    for a in extra {
        cmd.arg(a);
    }
    cmd.arg(&path).env("LOFT_TIMEOUT", "3");
    let out = cmd.output().expect("spawn loft");
    let _ = fa::remove_file(&path);
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A hang with NO further loft call in it.  It stops GRACEFULLY: at the deadline the
/// watchdog sets the dispatch loop's stop flag, which every op tests (`@FR-R-DispatchStop`),
/// so a loop needs no call to reach a checkpoint.
const SPINS_INSIDE_ONE_FN: &str = r#"
fn spin952(n: integer) -> integer {
  t = 0;
  for i in 0..n { t += i; }
  t
}
fn main() {
  x = spin952(100000000000);
  println("never {x}");
}
"#;

/// The same hang reached from a test function, which is what `--tests` runs.
const STUCK_TEST: &str = r#"
fn helper952(n: integer) -> integer {
  t = 0;
  for i in 0..n { t += i; }
  t
}
fn test_the_stuck_one() {
  assert(helper952(100000000000) > 0, "never");
}
"#;

/// A hang that keeps CALLING.  `work952` is a scalar leaf, inlined into `main`
/// (`@FR-R-InlineLeaf`), so the frame that runs — and the one the report names — is
/// `main`'s, as it is under `--native`, where LLVM inlines it.
const CALLS_IN_A_LOOP: &str = r#"
fn work952(i: integer) -> integer { i * 2 }
fn main() {
  t = 0;
  for i in 0..100000000000 { t += work952(i); }
  println("never {t}");
}
"#;

/// A loop that calls nothing stops gracefully and names the function it was in, not a
/// placeholder.
#[test]
fn a_loop_without_calls_stops_gracefully_and_names_its_function() {
    let out = run_until_deadline("hardkill", SPINS_INSIDE_ONE_FN, &[]);
    assert!(
        out.contains("(graceful)") && !out.contains("hard-kill"),
        "a loop reaches the stop flag after every op, so it stops gracefully\n{out}"
    );
    assert!(
        out.contains("fn=spin952"),
        "the report must name the loft function the run was in\n{out}"
    );
    assert!(
        out.contains("loft_timeout_hardkill.loft"),
        "and the file that function lives in\n{out}"
    );
    // The control: the placeholders this issue was filed about must be gone. Without
    // this the two assertions above could pass on a report that still said nothing,
    // because `fn=<entry>` also contains no contradiction.
    assert!(
        !out.contains("fn=<entry>") && !out.contains("file=?:0"),
        "the pre-952 placeholders must not survive\n{out}"
    );
}

/// Under `--tests` the report also names the test the stuck function was reached from —
/// the field that replaces grepping raw output for which swept-in file was responsible.
#[test]
fn hard_kill_names_the_test_it_came_from() {
    let out = run_until_deadline("stucktest", STUCK_TEST, &["--tests"]);
    assert!(
        out.contains("fn=helper952"),
        "the innermost loft function\n{out}"
    );
    assert!(
        out.contains("entry=test_the_stuck_one"),
        "and the test it was reached from\n{out}"
    );
}

/// A run that keeps calling exits cooperatively at the deadline — cleanly, with the same
/// attribution, rather than being aborted `grace` seconds later.
#[test]
fn a_calling_loop_exits_gracefully_and_is_attributed() {
    let out = run_until_deadline("graceful", CALLS_IN_A_LOOP, &[]);
    assert!(
        out.contains("(graceful)"),
        "a loop that keeps calling must reach a cooperative checkpoint\n{out}"
    );
    assert!(
        out.contains("fn=main"),
        "and name the frame it was in — `main`, which runs the inlined `work952`\n{out}"
    );
}

/// The harness can fail: a program that finishes well inside the deadline says nothing
/// about timeouts at all. Without this cell, a build where every run printed a report
/// would still pass the three above.
///
/// The distinctive marker is checked at the START of a line, not merely present: a parse
/// error echoes the offending source line back, so a probe that never RAN still contains
/// everything it was going to print. That is not a hypothetical — it is how the first
/// version of this cell passed against three probes loft had refused outright.
#[test]
fn a_fast_program_reports_nothing() {
    let out = run_until_deadline("fast", "fn main() { println(\"m952_ran\"); }\n", &[]);
    assert!(
        out.lines().any(|l| l.trim() == "m952_ran"),
        "the program must actually run, not merely be quoted back by an error\n{out}"
    );
    assert!(
        !out.contains("[timeout]"),
        "a run inside its deadline must print no timeout report\n{out}"
    );
}

/// The hard kill remains for code that never returns to the dispatch loop: here a native
/// waiting on a stdin that never closes.  The report still names the function.
#[test]
fn a_hang_inside_a_native_is_hard_killed_and_named() {
    let path = std::env::temp_dir().join("loft_timeout_native952.loft");
    fa::write(
        &path,
        "fn wait952() -> text {\n  host_input()\n}\nfn main() {\n  t = wait952();\n  println(\"never {t}\");\n}\n",
    )
    .expect("write probe");
    let mut child = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&path)
        .env("LOFT_TIMEOUT", "3")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn loft");
    // Holding the child's stdin open keeps `host_input` waiting: `wait_with_output` would
    // close it first.
    let _stdin = child.stdin.take();
    let out = child.wait_with_output().expect("wait for loft");
    let _ = fa::remove_file(&path);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("hard-kill"),
        "the watchdog ends a native hang\n{text}"
    );
    assert!(
        text.contains("fn=wait952"),
        "and names the function\n{text}"
    );
}

/// A compiled program that runs past the deadline stops as an interpreted one does: the
/// driver hands it what is left of the bound, so the program's own watchdog stops it
/// gracefully.  Without that, the program's clock started after the compile, the driver's
/// deadline came first, and the driver — waiting on the program, at no checkpoint — ended
/// the run with its hard kill: a SIGABRT and a crash report naming `phase=parse`.  A grace of
/// one second makes the old order certain (a C compile takes longer than that) and leaves the
/// new one a second of margin; thirty seconds leaves the compile room on a loaded runner.  The program text is unique to the run so it is compiled
/// afresh, never served from the cache.
#[test]
fn a_compiled_program_past_its_deadline_stops_gracefully() {
    let has_cc = loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_cc {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let tag = format!(
        "{}{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() % 1_000_000)
    );
    let path = std::env::temp_dir().join(format!("loft_timeout_compiled_{tag}.loft"));
    fa::write(
        &path,
        format!(
            "fn main() {{\n  n = {tag};\n  for i in 0..2000000000000 {{ n += i % 7; }}\n  println(\"never {{n}}\");\n}}\n"
        ),
    )
    .expect("write probe");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--native-c")
        .arg(&path)
        .env("LOFT_TIMEOUT", "30")
        .env("LOFT_TIMEOUT_GRACE", "1")
        .output()
        .expect("spawn loft");
    let _ = fa::remove_file(&path);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("deadline reached") && !text.contains("hard-kill") && !text.contains("crash"),
        "a compiled program past its deadline stops gracefully, not by the driver's hard kill\n{text}"
    );
    assert_eq!(
        out.status.code(),
        Some(124),
        "the graceful stop's exit code\n{text}"
    );
}

/// The guard bounds ONE test file, not a suite: under `loft test` every file starts with the
/// whole budget (`timeout::restart`).  Three files of ~2 s each under a 3 s bound take ~6 s
/// together and all pass; before, the one deadline armed at start killed the healthy suite
/// in its second file (dryopea's 152 files under a 600 s bound, red on every consumer run).
#[test]
fn each_test_file_gets_the_whole_budget() {
    let dir = std::env::temp_dir().join(format!("loft_timeout_suite_{}", std::process::id()));
    fa::create_dir_all(dir.join("tests")).expect("scratch package");
    fa::write(
        dir.join("loft.toml"),
        "[package]\nname = \"suite\"\nversion = \"0.1.0\"\n",
    )
    .expect("write manifest");
    for n in 1..=3 {
        fa::write(
            dir.join("tests").join(format!("t{n}.loft")),
            "fn spin(ms: integer) -> integer { t0 = ticks(); n = 0; \
             for _i in 0..2000000000 { n += 1; if ticks() - t0 > ms * 1000 { break; } } n }\n\
             fn test_waits() { assert(spin(2000) > 0, \"spun\"); }\n",
        )
        .expect("write test file");
    }
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("test")
        .arg("--interpret")
        .current_dir(&dir)
        .env("LOFT_TIMEOUT", "3")
        .env("LOFT_TIMEOUT_GRACE", "1")
        .output()
        .expect("spawn loft");
    let _ = fa::remove_dir_all(&dir);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !text.contains("[timeout]") && text.contains("3 passed"),
        "three files, each inside the bound, all run to their verdict\n{text}"
    );
}

/// A compile phase running past the deadline names that phase (`scopes/*`, `lints/*`,
/// `codegen-*`, `parse/*`), never a stale `phase=parse fn=<last pass-2 function>` left over
/// from parsing the file's definitions.
#[test]
fn a_compile_phase_past_its_deadline_names_the_phase_not_stale_parse() {
    let path = std::env::temp_dir().join(format!("loft_timeout_phase_{}.loft", std::process::id()));
    fa::write(
        &path,
        "fn parsed_earlier() -> integer { 42 }\nfn main() { println(\"{parsed_earlier()}\"); }\n",
    )
    .expect("write probe");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--check")
        .arg(&path)
        .env("LOFT_TIMING", "1")
        .env("LOFT_TIMING_INJECT_MS", "5000")
        .env("LOFT_TIMEOUT", "1")
        .env("LOFT_TIMEOUT_GRACE", "1")
        .env("LOFT_TIMEOUT_CLEAN_EXIT", "1")
        .output()
        .expect("spawn loft");
    let _ = fa::remove_file(&path);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.status.code(),
        Some(124),
        "compile-phase timeout exits with 124\n{text}"
    );
    assert!(
        text.contains("phase=scopes/"),
        "the timeout breadcrumb must name the active post-parse compiler phase\n{text}"
    );
    assert!(
        !text.contains("phase=parse ") && !text.contains("(pass 2)"),
        "stale pass-2 parse breadcrumbs must not survive into post-parse phases\n{text}"
    );
}
