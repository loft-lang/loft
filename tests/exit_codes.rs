// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Binary-level exit-code tests for L7.
//!
//! These tests invoke the compiled `loft` binary via `std::process::Command` so
//! they can verify the OS exit code — something the library-level test harness
//! cannot do.  The binary must be rebuilt (`cargo test` does this automatically
//! for integration tests).

use loft::file_access as fa;
use std::process::Stdio;

fn loft_bin() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

fn workspace_root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// A program with no diagnostics must run and exit 0.
/// 46-caveats.loft is a clean caveat regression suite that should print "caveats: all ok".
#[test]
fn warning_only_program_exits_zero() {
    let script = workspace_root().join("tests/scripts/46-caveats.loft");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&script)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "expected exit 0 for warnings-only program, got {:?}; stdout={stdout:?}; stderr={stderr:?}",
        out.status.code()
    );
    assert!(
        stdout.contains("caveats: all ok"),
        "expected 'caveats: all ok' in output; got {stdout:?}"
    );
}

/// A program with a genuine parse error must exit non-zero.
#[test]
fn parse_error_exits_nonzero() {
    // Write a minimal syntax-error script to a temp file.
    let dir = std::env::temp_dir();
    let path = dir.join("loft_l7_test_parse_error.loft");
    fa::write(&path, "fn main() { x = 1\n").expect("write temp file");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&path)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&path);
    assert!(
        !out.status.success(),
        "expected non-zero exit for parse-error program, got exit 0"
    );
}

/// `loft test` on a file with a compile ERROR reports that error, as a plain run does.  The runner
/// used to run the scope pass regardless, and a test holding `break` outside a loop panicked
/// inside it (`index out of bounds`), so the file read *"scope check panic"* and the author never
/// saw *"Cannot break outside a loop"*.  The program path has always stopped at an error.
#[test]
fn loft_test_reports_a_compile_error_instead_of_a_scope_panic() {
    let dir = std::env::temp_dir().join(format!("loft_test_break_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("break_outside.loft");
    fa::write(&path, "fn test_wrong_break() {\n  break;\n}\n").expect("write temp file");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("test")
        .arg(&path)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_dir_all(&dir);
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !out.status.success(),
        "a refused file must fail the run: {all}"
    );
    assert!(
        all.contains("Cannot break outside a loop"),
        "the error must reach the reader: {all}"
    );
    assert!(
        !all.contains("panic"),
        "no internal panic may stand in for it: {all}"
    );
}

/// `exit(n)` under `loft test` ends the TEST as a failure that names the code, and the run
/// goes on (STDLIB_RUNTIME.md § exit) — on BOTH backends.  The C runtime recorded the failure
/// but wrote no `error:` line, which is where the runner reads a native test's reason from,
/// so `--native` reported `native run failed (exit 1)`.  Axes: the code (positive, zero,
/// negative), where the exit fires (the test itself, a function it calls), and a passing
/// test beside them that must still pass.  Rule: `formal/calls.md` `(F-Exit)`, its test-runner
/// clause (`@FR-F-Exit`).
/// @falsified-at: 7a8fcc3863 — by hand on that build: `--native` named every exit
/// `native run failed (exit 1)`; the interpreter named them as below.
#[test]
fn an_exit_in_a_test_names_its_code_on_both_backends() {
    let dir = std::env::temp_dir().join(format!("loft_test_exit_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("exits.loft");
    fa::write(
        &path,
        "fn deep(n: integer) { if n > 0 { exit(n) } }\n\
         fn test_two() { exit(2); }\n\
         fn test_zero() { exit(0); }\n\
         fn test_neg() { exit(-1); }\n\
         fn test_nested() { deep(7); }\n\
         fn test_ok() { assert(true, \"fine\"); }\n",
    )
    .expect("write temp file");
    for leg in [None, Some("--native")] {
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.arg("--tests");
        if let Some(l) = leg {
            cmd.arg(l);
        }
        let out = cmd
            .arg(&path)
            .env("LOFT_TIMEOUT", "120")
            .current_dir(workspace_root())
            .output()
            .expect("failed to invoke loft binary");
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        for (test, code) in [
            ("test_two", "exit(2)"),
            ("test_zero", "exit(0)"),
            ("test_neg", "exit(-1)"),
            ("test_nested", "exit(7)"),
        ] {
            assert!(
                all.contains(&format!("::{test}  —  {code}")),
                "({leg:?}) `{test}` must fail naming `{code}`: {all}"
            );
        }
        assert!(
            all.contains("(4 failed, 1 passed)"),
            "({leg:?}) the run goes on past each exit: {all}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `formal/calls.md` `(F-Exit)` (`@FR-F-Exit`, @C208): `exit(n)` ends the program at the call, on
/// both backends — what was written is out in order (a partial line, 20,000 file writes), the
/// status is `n` modulo 256, and no program code runs after it: no statement and no
/// `operator drop`, from any depth (a callee in a loop, a closure, a generator's body, a `par`
/// worker, a release hook itself) and under `--production`, which demotes `assert` but not
/// `exit`.  The last cell is the control: the same hooks run on a normal end, so a cell that
/// finds no `drop` line is measuring something.  Every expected value is counted by hand.
/// @falsified-at: b02ff7fc43 — by hand with `tests/falsified/an-exit-ends-the-test-where-it-is-called.patch`
/// (exit returns): the interpreter's `flush` cell answered status 0 and `line-a\npartial-bnever\n`.
#[test]
fn an_exit_ends_the_program_where_it_is_called_on_both_backends() {
    const HOOK: &str = "struct R { tag: text }\n\
                        operator drop(self: R) { println(\"drop {self.tag}\"); }\n";
    let dir = std::env::temp_dir().join(format!("loft_exit_ends_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let file = dir.join("written.txt");
    let file_src = format!(
        "fn main() {{ f = file(\"{}\"); for i in 0..20000 {{ _ = f.write(\"line {{i}}\\n\"); }} exit(3); }}\n",
        // A backslash in a loft text starts an escape: the path goes in with forward slashes.
        file.display().to_string().replace('\\', "/")
    );
    let hooked = |body: &str| format!("{HOOK}{body}");
    // (name, extra flag, program, status, stdout)
    let cells: Vec<(&str, Option<&str>, String, i32, &str)> = vec![
        ("flush", None,
         "fn main() { println(\"line-a\"); print(\"partial-b\"); exit(3); println(\"never\"); }\n".into(),
         3, "line-a\npartial-b"),
        ("hooks at every depth", None,
         hooked("fn inner(n: integer) { q = R { tag: \"inner\" }; if n > 2 { exit(5); } println(\"q {q.tag}\"); }\n\
                 fn main() { r = R { tag: \"outer\" }; for i in 0..5 { inner(i); } println(\"after {r.tag}\"); }\n"),
         5, "q inner\ndrop inner\nq inner\ndrop inner\nq inner\ndrop inner\n"),
        ("a wide status", None, "fn main() { println(\"w\"); exit(300); }\n".into(), 44, "w\n"),
        ("a negative status", None, "fn main() { exit(-1); }\n".into(), 255, ""),
        ("narrowing", None,
         "fn find(v: vector<integer>, x: integer) -> integer? { for e in v { if e == x { return e; } } null }\n\
          fn main() { v = [10, 20, 30]; a = find(v, 20) ?? exit(2); println(\"a+1={a + 1}\"); \
          b = find(v, 99) ?? exit(7); println(\"never {b}\"); }\n".into(),
         7, "a+1=21\n"),
        ("a par worker", None,
         "fn work(x: integer) -> integer { if x == 3 { exit(8); } x * 10 }\n\
          fn main() { v = [1, 2, 3, 4, 5, 6]; t = 0; for a in v par(b = work(a), 2) { t += b; } println(\"t {t}\"); }\n".into(),
         8, ""),
        ("a generator", None,
         "fn gen(n: integer) -> iterator<integer> { for i in 0..n { if i == 2 { exit(9); } yield i; } }\n\
          fn main() { for x in gen(5) { println(\"got {x}\"); } println(\"never\"); }\n".into(),
         9, "got 0\ngot 1\n"),
        ("a closure", None,
         "fn main() { k = 11; f = fn(x: integer) -> integer { if x > 1 { exit(k); } x }; \
          println(\"f0 {f(0)}\"); println(\"f5 {f(5)}\"); }\n".into(),
         11, "f0 0\n"),
        ("inside a hook", None,
         "struct R { tag: text }\n\
          operator drop(self: R) { println(\"drop {self.tag}\"); if self.tag == \"a\" { exit(19); } }\n\
          fn main() { a = R { tag: \"a\" }; b = R { tag: \"b\" }; println(\"end {a.tag}{b.tag}\"); }\n".into(),
         19, "end ab\ndrop b\ndrop a\n"),
        ("files", None, file_src, 3, ""),
        ("production", Some("--production"),
         hooked("fn main() { r = R { tag: \"r1\" }; println(\"before {r.tag}\"); exit(4); }\n"),
         4, "before r1\n"),
        ("control: a normal end runs the hooks", None,
         hooked("fn inner() { q = R { tag: \"inner\" }; println(\"q {q.tag}\"); }\n\
                 fn main() { r = R { tag: \"outer\" }; inner(); println(\"end {r.tag}\"); }\n"),
         0, "q inner\ndrop inner\nend outer\ndrop outer\n"),
    ];
    let path = dir.join("p.loft");
    for backend in ["--interpret", "--native"] {
        for (name, flag, src, status, stdout) in &cells {
            fa::write(&path, src).expect("write program");
            let _ = fa::remove_file(&file);
            let mut cmd = loft::platform::process::harness_command(loft_bin());
            if let Some(f) = flag {
                cmd.arg(f);
            }
            let out = cmd
                .arg(backend)
                .arg(&path)
                .env("LOFT_TIMEOUT", "120")
                .env("LOFT_NO_CACHE", "1")
                .current_dir(workspace_root())
                .output()
                .expect("failed to invoke loft binary");
            let got = String::from_utf8_lossy(&out.stdout);
            assert_eq!(
                (out.status.code(), got.as_ref()),
                (Some(*status), *stdout),
                "[{backend}] `{name}`: status and output\nstderr: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            if *name == "files" {
                let text = fa::read_to_string(&file).expect("the file written before exit");
                assert_eq!(
                    text.lines().count(),
                    20000,
                    "[{backend}] every write is on disk"
                );
                assert_eq!(
                    text.lines().last(),
                    Some("line 19999"),
                    "[{backend}] in order"
                );
            }
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `formal/matching.md` `(P-IterBound)`: a `match` over an iterator is bounded by
/// `max_lookahead`, and exceeding it is a DEFINED runtime error, never a hang (loft#1678).  The
/// subject is materialised before the patterns run, and the pull had no ceiling: an endless source
/// filled memory on both backends (2 GB in 18 s on `--native`) until something outside the
/// program killed it.
///
/// Asserted on the PROCESS because the claim is about it: the run stops, exits non-zero, and the
/// message names the bound.  `LOFT_MAX_LOOKAHEAD=10` keeps each cell to milliseconds; the default
/// bound is one million.  The endless source yields INTEGERS: a generator that yields a RECORD
/// from an endless loop runs eagerly on `--native` (COROUTINE.md § CL-9) and never reaches the
/// `match` at all, which is the generator's laziness, not this bound.  `LOFT_TIMEOUT` stops a
/// build without the bound, so a missing ceiling fails the cell rather than hanging the suite.
#[test]
fn a_match_over_an_iterator_stops_at_max_lookahead() {
    let dir = std::env::temp_dir().join(format!("loft_iterbound_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let src = |name: &str, body: &str| {
        let p = dir.join(name);
        fa::write(&p, body).expect("write");
        p
    };
    let endless = src(
        "endless.loft",
        "fn nums() -> iterator<integer> { i = 0; while true { yield i; i = i + 1; } }\n\
         fn main() { r = match nums() { [a, b, ..] => a + b, _ => -1 }; print(\"matched {r}\\n\"); }\n",
    );
    let upto = |k: u32| {
        src(
            &format!("upto{k}.loft"),
            &format!(
                "enum Tok {{ V {{ n: integer }}, W {{ m: integer }} }}\n\
                 fn upto(k: integer) -> iterator<Tok> {{ for i in 0..k {{ yield V {{ n: i }}; }} }}\n\
                 fn main() {{ r = match upto({k}) {{ [(xs: V)*] => len(xs), _ => -1 }}; print(\"matched {{r}}\\n\"); }}\n"
            ),
        )
    };
    let at_bound = upto(10);
    let over_bound = upto(11);
    let run = |mode: &str, file: &std::path::Path, bound: &str| {
        let out = loft::platform::process::harness_command(loft_bin())
            .arg(mode)
            .arg(file)
            .env("LOFT_MAX_LOOKAHEAD", bound)
            .env("LOFT_TIMEOUT", "60")
            .current_dir(workspace_root())
            .output()
            .expect("failed to invoke loft binary");
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), all)
    };
    for mode in ["--interpret", "--native"] {
        let (code, all) = run(mode, &endless, "10");
        assert_eq!(
            code,
            Some(1),
            "{mode} endless: a defined stop, not a hang or a kill: {all}"
        );
        assert!(
            all.contains("read more than 10 elements (max_lookahead)"),
            "{mode} endless: {all}"
        );
        assert!(
            all.contains("endless.loft"),
            "{mode} endless: the message names the match: {all}"
        );

        let (code, all) = run(mode, &at_bound, "10");
        assert!(
            code == Some(0) && all.contains("matched 10"),
            "{mode} at the bound matches: {all}"
        );

        let (code, all) = run(mode, &over_bound, "10");
        assert_eq!(code, Some(1), "{mode} one past the bound stops: {all}");
        assert!(
            all.contains("max_lookahead"),
            "{mode} one past the bound: {all}"
        );

        let (code, all) = run(mode, &over_bound, "0");
        assert!(
            code == Some(0) && all.contains("matched 11"),
            "{mode} `0` is unbounded: {all}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// An unresolvable `#native` symbol (no cdylib provides it) must surface a LOUD
/// diagnostic at LOAD time — naming the symbol and how to rebuild — not stay
/// silent until a generic panic at first call.  The warning is non-fatal: a
/// declared-but-never-called native still lets the program run (exit 0), so the
/// operator learns which library to rebuild without the program being aborted.
#[test]
fn unresolved_native_warns_at_load_not_at_call() {
    let dir = std::env::temp_dir();
    let path = dir.join(format!(
        "loft_unresolved_native_{}.loft",
        std::process::id()
    ));
    // The #native is declared but never called: the load-time warning must fire
    // anyway, and the program must still reach exit 0.
    fa::write(
        &path,
        "pub fn ghost_fn(x: integer) -> integer;\n\
         #native \"loft_ghost_nonexistent_symbol\"\n\n\
         fn main() { print(\"ran fine\"); }\n",
    )
    .expect("write temp file");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&path)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&path);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "uncalled unresolved native must not abort the program; got exit {:?}\nstderr: {stderr}",
        out.status.code()
    );
    assert!(
        stdout.contains("ran fine"),
        "program body must still run; stdout: {stdout}"
    );
    assert!(
        stderr.contains("no native library provides")
            && stderr.contains("loft_ghost_nonexistent_symbol"),
        "expected a load-time diagnostic naming the unresolved symbol; stderr: {stderr}"
    );
}

// ── P131: Loft CLI forwards script-level arguments (FIXED) ─────────────────
//
// `src/main.rs` now treats every token after the script path — including
// `--*` ones — as a script argument that is appended to `user_args` and
// forwarded to the script's `arguments()`. An explicit `--` separator is
// also accepted and skipped. The script must run cleanly when invoked
// with extra script-level arguments.
#[test]
fn p131_cli_forwards_script_dashdash_arg() {
    let dir = std::env::temp_dir();
    let path = dir.join("loft_p131_args_test.loft");
    fa::write(&path, "fn main() { println(\"ran\"); }\n").expect("write temp file");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&path)
        .arg("--mode")
        .arg("glb")
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&path);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "expected exit 0 with --mode forwarded; stdout={stdout:?}; stderr={stderr:?}"
    );
    assert!(
        stdout.contains("ran"),
        "expected script body to run; got stdout={stdout:?} stderr={stderr:?}"
    );
}

/// Explicit `--` separator must also be accepted (and consumed) before
/// script arguments.
#[test]
fn p131_cli_explicit_dashdash_separator() {
    let dir = std::env::temp_dir();
    let path = dir.join("loft_p131_sep_test.loft");
    fa::write(&path, "fn main() { println(\"ran\"); }\n").expect("write temp file");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&path)
        .arg("--")
        .arg("--mode")
        .arg("glb")
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&path);
    assert!(
        out.status.success(),
        "expected exit 0 with `--` separator; stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// P131: `arguments()` must return only the script-level arguments,
/// not the loft binary name or loft CLI flags like `--interpret`.
#[test]
fn p131_arguments_returns_only_script_args() {
    let dir = std::env::temp_dir();
    let path = dir.join("loft_p131_arguments_content.loft");
    // Print each argument on its own line so we can inspect them.
    fa::write(&path, "fn main() { for a in arguments() { println(a) } }\n")
        .expect("write temp file");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&path)
        .arg("--mode")
        .arg("glb")
        .arg("extra")
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&path);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "expected exit 0; stderr={stderr:?}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        vec!["--mode", "glb", "extra"],
        "arguments() should return only script-level args, not loft flags; got: {lines:?}"
    );
}

// ── loft#684: a program argument that spells a subcommand reaches the program ──

/// loft#684: a positional argument after the script path belongs to the program,
/// even when it spells a loft subcommand (`layout`, `test`, `build`, …).  Before
/// the fix the CLI claimed the word and printed the usage line for an unrelated
/// subcommand, so the program never ran — and `--` did not stop it either.
///
/// The `--` cell also pins the end-of-options marker: after it, even a token the
/// CLI would otherwise recognise as its own flag is forwarded verbatim.
#[test]
fn issue684_subcommand_word_is_a_program_argument() {
    let dir = std::env::temp_dir();
    let path = dir.join("loft_issue684_subcommand_arg.loft");
    fa::write(&path, "fn main() { for a in arguments() { println(a) } }\n")
        .expect("write temp file");

    // Each cell: the args after the script path, and what `arguments()` must yield.
    let cells: [(&[&str], &[&str]); 4] = [
        // A plain word is unaffected — the control that proves the harness reads args.
        (&["hello", "world"], &["hello", "world"]),
        // The reported shape: a subcommand word as a later positional.
        (&["hello", "layout"], &["hello", "layout"]),
        // Several at once, one of them the very first program argument.
        (
            &["test", "build", "install", "fmt"],
            &["test", "build", "install", "fmt"],
        ),
        // `--` forwards everything after it, including a recognised loft flag.
        (&["--", "--lib", "layout"], &["--lib", "layout"]),
    ];

    for (args, expected) in cells {
        let out = loft::platform::process::harness_command(loft_bin())
            .arg("--interpret")
            .arg(&path)
            .args(args)
            .current_dir(workspace_root())
            .output()
            .expect("failed to invoke loft binary");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "expected exit 0 for args {args:?}; stdout={stdout:?}; stderr={stderr:?}"
        );
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(
            lines, expected,
            "args {args:?} should reach the program verbatim; got {lines:?}"
        );
    }
    let _ = fa::remove_file(&path);
}

/// loft#684 guard: the fix must not stop a subcommand from working as the FIRST
/// positional — that is the only place a subcommand can appear.  Without this the
/// test above would pass on a CLI that had simply lost `loft layout` entirely.
#[test]
fn issue684_subcommand_still_works_as_first_positional() {
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("layout")
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        combined.contains("loft layout:"),
        "`loft layout` must still dispatch to the layout subcommand; got {combined:?}"
    );
}

// ── W1.1: --html produces a self-contained HTML file ──────────────────────

/// W1.1: `--html` must produce a valid HTML file with embedded WASM.
/// Requires the C's wasm toolchain (a clang that links a WASI program) — skipped where
/// there is none.
#[test]
fn w1_1_html_export_produces_file() {
    // `--html` builds through the C and clang for wasm32 (@C170): a host without that
    // toolchain has no page to make.
    if loft::platform::wasm_c_toolchain().triple.is_none() {
        eprintln!("SKIP: no wasm32 C toolchain (clang with a WASI sysroot)");
        return;
    }
    let dir = std::env::temp_dir();
    let src = dir.join("loft_w1_1_test.loft");
    let out = dir.join("loft_w1_1_test.html");
    fa::write(&src, "fn main() { println(\"html-ok\"); }\n").unwrap();
    let result = loft::platform::process::harness_command(loft_bin())
        .arg("--native")
        .arg("--html")
        .arg(&out)
        .arg(&src)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&src);
    let stderr = String::from_utf8_lossy(&result.stderr);
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(
        result.status.success(),
        "expected --html to succeed; stdout={stdout:?}; stderr={stderr:?}"
    );
    let html = fa::read_to_string(&out).unwrap_or_default();
    let _ = fa::remove_file(&out);
    assert!(
        html.contains("<!DOCTYPE html>"),
        "HTML should start with doctype"
    );
    assert!(
        html.contains("loft_start"),
        "HTML should reference loft_start entry point"
    );
    // A compute program (no graphics) now gets the minimal engine-less page, so
    // the GL bridge (`buildLoftImports`) is absent by design.  The `loft_io`
    // output host import is present in BOTH the minimal and the full GL page —
    // assert that instead, to confirm the I/O bridge is wired.
    assert!(
        html.contains("loft_host_print"),
        "HTML should wire the loft_io host import"
    );
    // WASM binary is embedded as base64 — file should be substantial
    assert!(
        html.len() > 5000,
        "HTML too small ({} bytes) — WASM likely missing",
        html.len()
    );
}

// ── P171: --native mode OpCopyRecord panicked on 0x8000-tagged tp ─────────
//
// Root cause: `src/codegen_runtime.rs::OpCopyRecord` was missing the 0x8000
// "free source after copy" tag-bit masking that the bytecode equivalent
// (`src/state/io.rs::copy_record`, line 1021) applies.  Any caller setting
// the tag — e.g. `copy_ref` on a struct-returning call's result — caused
// an out-of-bounds panic at `Types::size()` (index 0x805B = 32859 into a
// 124-entry array).  Surfaced by running moros_render's `map_export_glb`
// path under `--native`.  Fix: port the mask + `remove_claims` call +
// free-source branch from the bytecode version.

/// P171: compiling and running `isolated_stair.loft` under `--native` must
/// complete without panic and produce the same output as the interpreter.
/// Guards a native-mode run through `map_export_glb` → `map_build_scene`
/// → OpCopyRecord with the 0x8000 tag set.
#[test]
fn p171_native_copy_record_high_bit_does_not_panic() {
    let script =
        workspace_root().join("tests/fixtures/libs/moros_render/examples/isolated_stair.loft");
    // The script writes `isolated_stair.glb` CWD-relative (portable — Windows
    // has no /tmp), so run it in a temp working dir and read the GLB from
    // there.  Mirrors the moros_glb_cli_end_to_end pattern below.
    let glb_path = std::env::temp_dir().join("isolated_stair.glb");
    let _ = fa::remove_file(&glb_path);
    let path_arg = format!("{}/", workspace_root().display());
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--native")
        .arg("--path")
        .arg(&path_arg)
        .arg(&script)
        .current_dir(std::env::temp_dir())
        .output()
        .expect("invoke loft");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    // Skip if rustc isn't available, the graphics native rlib isn't
    // compiled against the current rustc, or the rlib hasn't been
    // built at all — all three are environment issues, not
    // regressions.  E0514 = rustc version mismatch; E0463 = can't
    // find crate (rlib missing / `auto_build_native` couldn't run on
    // this runner, e.g. missing X11 headers for glutin).
    // E0308 with a `*const i32` vs `*const i64` pointer mismatch is
    // also environmental: the loft binary and `loft_graphics_native`
    // cdylib were built against different integer-width layouts
    // (typically a stale `target/release/loft` from before the i64
    // migration against a fresh cdylib, or vice versa).  A clean
    // rebuild of both crates resolves it; it is never a regression
    // in the code under test.
    // @P229 G2 (Windows LNK1181 windows-targets link-search) was fixed
    // 2026-05-30 in src/native_utils.rs, so the previous LNK1181 skip branch
    // is removed — this test now exercises the native multi-lib link on
    // Windows too.  The remaining skips are genuine toolchain-availability
    // cases (E0514 rustc-version mismatch, E0463 missing rlib, the i32/i64
    // layout-mismatch from a stale cdylib) — never code-under-test bugs.
    if stderr.contains("rustc not found")
        || stderr.contains("E0514")
        || stderr.contains("E0463")
        || (stderr.contains("E0308")
            && stderr.contains("*const i32")
            && stderr.contains("*const i64"))
    {
        eprintln!("SKIP: native toolchain not ready — {stderr}");
        return;
    }
    assert!(
        out.status.success(),
        "native run must exit 0; stdout={stdout:?}; stderr={stderr:?}"
    );
    assert!(
        !stderr.contains("panicked at"),
        "native run must not panic; stderr={stderr:?}"
    );
    assert!(
        stdout.contains("mesh '1': 96 verts, 48 tris"),
        "output must match interpreter (96-vert default-rise stair); \
         stdout={stdout:?}"
    );
    // Verify the GLB the script wrote has the glTF magic.
    let glb = fa::read(&glb_path).expect("GLB written");
    assert_eq!(&glb[0..4], b"glTF", "GLB magic must be 'glTF'");
    let _ = fa::remove_file(&glb_path);
}

// ── tail-call ref-return capture with a store-lifetime "lifted" arg ────────
//
// Native-codegen regression (the zero-trust ztserve blocker; fix in
// `src/generation/emit.rs`, the `is_tail_capture_call` branch).  A ref-returning
// tail call captured into `__native_tail_ret` whose argument is an inline
// call-result that the store-lifetime pass LIFTS emitted the lift as a leading
// `{ … };` statement; its own `;` terminated the capture `let` early — binding the
// var to the lift's `()` and detaching the call (rustc E0308 "expected DbRef, found
// ()").  The fix wraps the capture value in a block (lift = statement, call = tail).

/// Native-codegen regression: a captured ref-return tail call with a store-lifetime
/// "lifted" inline-call argument must compile + run under `--native`.  Mirrors the
/// zero-trust `opsurface::handle_write_s` shape `resp_frame(rid, tag, empty_body())`.
#[test]
fn tail_capture_lifted_arg_compiles_native() {
    let script = workspace_root().join("tests/scripts/tail-capture-lifted-arg.loft");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--native")
        .arg(&script)
        .output()
        .expect("invoke loft");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    // Skip on toolchain-availability issues (not code-under-test regressions),
    // mirroring p171 above.
    if stderr.contains("rustc not found") || stderr.contains("E0514") || stderr.contains("E0463") {
        eprintln!("SKIP: native toolchain not ready — {stderr}");
        return;
    }
    assert!(
        out.status.success(),
        "native run must exit 0 (the lifted-arg tail capture must not E0308); \
         stdout={stdout:?}; stderr={stderr:?}"
    );
    assert!(
        stdout.contains("ok"),
        "expected the script's 'ok' (its assert passed); stdout={stdout:?}"
    );
}

// ── (I-Join): an inferred integer local widens to the join of its writes ───
//
// The #433-residual (formal/types.md was D4).  `arg = b[0]` (vector<u8>) infers
// `arg : u8`; `arg = arg*256 + b[1]` assigns an `integer` that doesn't fit u8.
// Pre-fix `arg` stayed u8 and the wider write errored on both backends (E0308 on
// native for the cbor shape).  An inferred local now takes the join (`integer`);
// an annotated `arg: u8` would still be constrained.

/// (I-Join) regression: an inferred multiply-assigned integer local compiles + runs
/// natively, widened to the join of its writes (not the narrowest first one).
#[test]
fn ijoin_multiply_assigned_widens_native() {
    let script = workspace_root().join("tests/scripts/433-ijoin-multiply-assigned.loft");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--native")
        .arg(&script)
        .output()
        .expect("invoke loft");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stderr.contains("rustc not found") || stderr.contains("E0514") || stderr.contains("E0463") {
        eprintln!("SKIP: native toolchain not ready — {stderr}");
        return;
    }
    assert!(
        out.status.success(),
        "native run must exit 0 (the inferred local must widen to the join, not narrow); \
         stdout={stdout:?}; stderr={stderr:?}"
    );
    assert!(
        stdout.contains("ok"),
        "expected the script's 'ok' (second(v) == 258); stdout={stdout:?}"
    );
}

// ── P166 / loft#829: .content() on a binary file — warn, and answer null ──
//
// Root-cause data-loss bug: prior to the 2026-04-17 fix,
// `file("x.glb").content()` silently returned "" on any file whose bytes
// failed UTF-8 decode — `src/state/io.rs::get_file_text`'s `read_to_string`
// failure path called `buf.clear()` with no log.  P166 added the stderr
// warning; loft#829 finished the job, because a warning is not an answer:
// the call still returned "", which a caller cannot tell from an empty file.
// It now returns null, and the warning — which lived in the interpreter's
// read alone — is emitted by the one read both backends share.

/// P166: reading a non-UTF-8 file via .content() must emit a stderr warning
/// containing the phrase "non-UTF-8 bytes" along with the file size and a
/// pointer at the binary-read idiom — on BOTH backends (loft#829: the warning
/// was interpreter-only, so `--native` read binary in silence).
#[test]
fn p166_content_on_binary_file_warns() {
    for backend in ["--interpret", "--native"] {
        let dir = std::env::temp_dir();
        let tag = backend.trim_start_matches('-');
        let bin_path = dir.join(format!("loft_p166_binary_{tag}.bin"));
        // Non-UTF-8 bytes: 0xFF and 0xFE are invalid UTF-8 start bytes.
        fa::write(&bin_path, [0xFFu8, 0xFE, 0xFD, 0xFC, 0xFB]).expect("write temp binary file");

        let script_path = dir.join(format!("loft_p166_script_{tag}.loft"));
        // Use forward slashes in the embedded path so the loft lexer doesn't
        // treat Windows backslashes as escape sequences (`\U`, `\R`, …).
        let path_in_script = bin_path.display().to_string().replace('\\', "/");
        let script = format!(
            "fn main() {{\n  \
                f = file(\"{path_in_script}\");\n  \
                c = f.content();\n  \
                println(\"null={{c == null}}\");\n  \
                assert(c == null, \"binary content() answers null, not empty text\");\n\
             }}\n"
        );
        fa::write(&script_path, &script).expect("write temp script");

        let out = loft::platform::process::harness_command(loft_bin())
            .arg(backend)
            .arg(&script_path)
            .current_dir(workspace_root())
            .output()
            .expect("failed to invoke loft binary");
        let _ = fa::remove_file(&bin_path);
        let _ = fa::remove_file(&script_path);

        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{backend}: program should exit 0 (null is a valid answer); \
             stdout={stdout:?} stderr={stderr:?}"
        );
        assert!(
            stderr.contains("non-UTF-8 bytes"),
            "{backend}: expected 'non-UTF-8 bytes' warning in stderr; got stderr={stderr:?}"
        );
        assert!(
            stderr.contains("5 bytes in file"),
            "{backend}: warning should include the actual file size; got stderr={stderr:?}"
        );
        assert!(
            stderr.contains("#format = LittleEndian"),
            "{backend}: warning should name the binary-read idiom; got stderr={stderr:?}"
        );
        assert!(
            stderr.contains("read_bytes(path)"),
            "{backend}: warning should name the exact byte reader; got stderr={stderr:?}"
        );
    }
}

// ── P168: arguments() leaked argv when zero script-level args ────────────
//
// Prior to 2026-04-17, `src/database/format.rs::os_arguments` fell back
// to `std::env::args_os()` when `user_args` was empty, returning the
// binary path + loft CLI flags + script path.  P131's filter only ran
// through the `user_args` path.  Fix: always return `user_args`
// (an empty vector is a correct result).

/// P168: running a loft script with no script-level args must produce
/// `arguments()` == [] — no binary path, no `--interpret`, no script path.
#[test]
fn p168_arguments_empty_when_no_script_args() {
    let dir = std::env::temp_dir();
    let path = dir.join("loft_p168_args_empty.loft");
    // Script prints each argument; empty vector → no lines, just "count=0".
    fa::write(
        &path,
        "fn main() {\n  \
             a = arguments();\n  \
             println(\"count={len(a)}\");\n  \
             for s in a { println(\"  [{s#index}] {s}\"); }\n\
         }\n",
    )
    .expect("write temp script");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&path)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&path);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "expected exit 0; stderr={stderr:?}");
    assert!(
        stdout.contains("count=0"),
        "arguments() should be empty when no script args given; got stdout={stdout:?}"
    );
    // Belt-and-suspenders: make sure the binary path isn't smuggled in.
    assert!(
        !stdout.contains("target/release/loft"),
        "arguments() must not leak the loft binary path; got stdout={stdout:?}"
    );
    assert!(
        !stdout.contains("--interpret"),
        "arguments() must not leak loft CLI flags; got stdout={stdout:?}"
    );
}

// ── P169: lambda-suggestion error message accuracy ───────────────────────
//
// The `|x: T| { ... }` form is rejected ("Type annotations are not
// allowed in |x| lambdas").  The suggested alternative used to include
// `-> <ret>` in the template, misleading users to try `-> void` which
// fails with "Undefined type void" — loft omits the `->` clause for
// void returns.  Fix: updated the suggestion in
// `src/parser/vectors.rs` to make `<ret>` optional and explicitly
// call out `-> void` as invalid.

/// P169: the "Type annotations not allowed in |x|" diagnostic must
/// suggest `fn(x: <type>) { ... }` (no mandatory `-> <ret>`) and warn
/// that `-> void` is not a valid type.
#[test]
fn p169_lambda_suggestion_mentions_omitting_return_type() {
    let dir = std::env::temp_dir();
    let path = dir.join("loft_p169_lambda_types.loft");
    fa::write(&path, "fn main() {\n  _ = |x: integer| { x * 2 };\n}\n").expect("write temp script");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&path)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&path);
    assert!(!out.status.success(), "expected parse error");
    // @P282: loft emits parse diagnostics to STDERR (rustc / clang convention).
    let stdout = String::from_utf8_lossy(&out.stderr);
    // The new suggestion shows `fn(x: <type>) { ... }` without mandatory
    // `-> <ret>`, and calls out `-> void` as invalid.
    assert!(
        stdout.contains("fn(x: <type>) { ... }"),
        "suggestion should be `fn(x: <type>) {{ ... }}`; got stderr={stdout:?}"
    );
    assert!(
        stdout.contains("`-> void` is not a valid type"),
        "suggestion should warn about `-> void`; got stderr={stdout:?}"
    );
}

// ── 6a.18: moros_glb CLI tool end-to-end ──────────────────────────────────

/// Phase 6a.18 — the `moros_glb` CLI example reads a map JSON and writes
/// a GLB.  This verifies the full loft-level pipeline: JSON parse → Map →
/// build_hex_meshes → save_scene_glb, driven from a standalone script via
/// `arguments()`.
///
/// Exercises the MIXED path (interpreted entry package calling auto-native
/// library functions like `save_scene_glb`), which is the default for a
/// `--interpret` run after #460.  This is the exact path that surfaced #461:
/// an auto-native cdylib cached in one consumer's context baked type-table
/// indices that were wrong in another's, so `OpWriteFile` wrote 8-byte fields
/// for `as i32` (GLB version 0, +28 bytes).  A correct version-2 header proves
/// the #461 fix (context-keyed cdylib freshness) holds end to end.
#[test]
fn moros_glb_cli_end_to_end() {
    let dir = std::env::temp_dir();
    let json_path = dir.join("loft_moros_glb_input.json");
    let glb_path = dir.join("loft_moros_glb_output.glb");
    // Minimal map with one material in the palette.
    let map_json = r#"{
        "m_name": "cli_test",
        "m_chunks": [],
        "m_material_palette": [
            {"md_name": "stone", "md_category": "terrain", "md_stair_kind": "",
             "md_texture": 0, "md_tint_r": 120, "md_tint_g": 120, "md_tint_b": 120,
             "md_walkable": 1, "md_swimmable": 0, "md_climbable": 0,
             "md_slippery": 0, "md_loud": 0}
        ],
        "m_wall_palette": [],
        "m_item_palette": [],
        "m_spawns": [],
        "m_routines": []
    }"#;
    fa::write(&json_path, map_json).expect("write map JSON");
    let _ = fa::remove_file(&glb_path);

    let script = workspace_root().join("tests/fixtures/libs/moros_render/examples/moros_glb.loft");
    let path_flag = format!("{}/", workspace_root().display());
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg("--path")
        .arg(&path_flag)
        .arg(&script)
        .arg(&json_path)
        .arg(&glb_path)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "CLI should exit 0; stdout={stdout:?}; stderr={stderr:?}"
    );
    assert!(
        stdout.contains("wrote"),
        "CLI should print 'wrote <path>'; got stdout={stdout:?}"
    );
    assert!(
        fa::exists(&glb_path),
        "GLB file should be written at {}",
        glb_path.display()
    );
    // Read the first 4 bytes and verify 'glTF' magic (LE bytes).
    let bytes = fa::read(&glb_path).expect("read GLB");
    let _ = fa::remove_file(&json_path);
    let _ = fa::remove_file(&glb_path);
    assert!(
        bytes.len() >= 12,
        "GLB should have at least the 12-byte header; got {} bytes",
        bytes.len()
    );
    assert_eq!(&bytes[0..4], b"glTF", "GLB should start with 'glTF' magic");
    // Version is bytes 4..8, little-endian u32; must be 2.
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    assert_eq!(version, 2, "GLB version should be 2");
}

/// P166: reading a valid UTF-8 text file via .content() must NOT emit the
/// warning — the signal is strictly on decode failure, not on all binary
/// opens.
#[test]
fn p166_content_on_text_file_no_warning() {
    let dir = std::env::temp_dir();
    let text_path = dir.join("loft_p166_text.txt");
    fa::write(&text_path, "hello world\n").expect("write temp text file");

    let script_path = dir.join("loft_p166_text_script.loft");
    // Forward slashes so Windows backslashes don't become lexer escapes.
    let path_in_script = text_path.display().to_string().replace('\\', "/");
    let script = format!(
        "fn main() {{\n  \
            f = file(\"{path_in_script}\");\n  \
            c = f.content();\n  \
            assert(len(c) > 0, \"content should be non-empty\");\n\
         }}\n"
    );
    fa::write(&script_path, &script).expect("write temp script");

    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&script_path)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&text_path);
    let _ = fa::remove_file(&script_path);

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "text-file read should succeed");
    assert!(
        !stderr.contains("non-UTF-8 bytes"),
        "text file should not trigger the P166 warning; got stderr={stderr:?}"
    );
}

/// DX-diff — `--introspect --diff <baseline>` exits 0 when the
/// baseline matches and 1 when it differs (mirroring `diff -u`'s
/// exit code).  Lets devs answer "did my parser tweak change
/// anything?" with a single command.
#[test]
fn introspect_diff_against_baseline() {
    let dir = std::env::temp_dir();
    let script_path = dir.join("loft_diff_demo.loft");
    let baseline_path = dir.join("loft_diff_baseline.txt");
    let script = "fn main() { println(\"hello\") }\n";
    fa::write(&script_path, script).expect("write temp script");

    // Capture baseline.
    let baseline_out = loft::platform::process::harness_command(loft_bin())
        .arg("--introspect")
        .arg("--show-types")
        .arg(&script_path)
        .current_dir(workspace_root())
        .output()
        .expect("baseline capture failed");
    fa::write(&baseline_path, &baseline_out.stdout).expect("write baseline");

    // Identical inputs → exit 0.
    let same = loft::platform::process::harness_command(loft_bin())
        .arg("--introspect")
        .arg("--show-types")
        .arg("--diff")
        .arg(&baseline_path)
        .arg(&script_path)
        .current_dir(workspace_root())
        .output()
        .expect("diff (identical) failed");
    assert_eq!(
        same.status.code(),
        Some(0),
        "identical inputs should exit 0; stderr={:?}",
        String::from_utf8_lossy(&same.stderr)
    );

    // Mutate the script with a STRUCTURAL change so the types table
    // differs (string-literal changes alone don't show up in
    // `--show-types`).
    fa::write(
        &script_path,
        "fn add(a: integer) -> integer { a + 1 }\nfn main() { println(\"hello\") }\n",
    )
    .expect("rewrite temp script");

    let differs = loft::platform::process::harness_command(loft_bin())
        .arg("--introspect")
        .arg("--show-types")
        .arg("--diff")
        .arg(&baseline_path)
        .arg(&script_path)
        .current_dir(workspace_root())
        .output()
        .expect("diff (differs) failed");
    assert_eq!(
        differs.status.code(),
        Some(1),
        "differing inputs should exit 1; stdout={:?}",
        String::from_utf8_lossy(&differs.stdout)
    );

    let _ = fa::remove_file(&script_path);
    let _ = fa::remove_file(&baseline_path);
}

/// `--show-types --trace` emits a per-expression type tape that
/// makes dep-propagation flow visible at every chaining step
/// (`.field`, `.tuple_idx`, `[idx]`, `(args)`).  Designed so a
/// future P197-class bug shows up as a missing `[host]` suffix
/// on an intermediate type, not just the eventual return.
#[test]
fn introspect_show_types_trace_renders_per_expression() {
    let dir = std::env::temp_dir();
    let script_path = dir.join("loft_trace_demo.loft");
    let script = "struct A { v: (text, text) }\n\
                  fn first() -> text {\n  \
                      a = A { v: (\"hello\", \"world\") };\n  \
                      a.v.0\n\
                  }\n\
                  fn main() { println(\"{first()}\") }\n";
    fa::write(&script_path, script).expect("write temp script");

    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--introspect")
        .arg("--show-types")
        .arg("--trace")
        .arg(&script_path)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&script_path);

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "introspect should succeed");
    assert!(
        stdout.contains("trace (per-expression types):"),
        "expected trace section header; got {stdout}"
    );
    // The per-step tape shows the tuple's element types each carry
    // the host's dep AFTER the `.v` step — this is the line that
    // would have read `(text, text)` (no `[a]`) before the P197 fix.
    assert!(
        stdout.contains("(text[\"a\"], text[\"a\"])"),
        "expected `a.v` step to render `(text[\"a\"], text[\"a\"])` \
         (each tuple element carries dep on host `a`); got {stdout}"
    );
    // And the final `.0` extraction preserves the dep.
    assert!(
        stdout.contains("text[\"a\"]"),
        "expected final `.0` step to render `text[\"a\"]`; got {stdout}"
    );
}

/// Plan-08 phase 01 — `--introspect --show-types` emits a per-fn
/// type table where `Type::show()` includes dependency suffixes
/// (e.g. `text["a"]`).  Designed to surface dep-tracking bugs at a
/// glance; the post-P197 fix means a tuple-element text returned
/// from a struct field carries the host as a dep.  This test pins
/// the visible `text["a"]` annotation so any regression in dep
/// propagation through `Type::Tuple` shows up here too.
#[test]
fn introspect_show_types_renders_deps() {
    let dir = std::env::temp_dir();
    let script_path = dir.join("loft_introspect_types_demo.loft");
    let script = "struct A { v: (text, text) }\n\
                  fn first() -> text {\n  \
                      a = A { v: (\"hello\", \"world\") };\n  \
                      a.v.0\n\
                  }\n\
                  fn main() { println(\"{first()}\") }\n";
    fa::write(&script_path, script).expect("write temp script");

    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--introspect")
        .arg("--show-types")
        .arg(&script_path)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&script_path);

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "introspect should succeed");
    assert!(
        stdout.contains("=== types ==="),
        "expected types section header; got {stdout}"
    );
    // The fix for P197 propagates the host (`a`) as a dep through
    // tuple-element text reads to the function's return type.
    // If this assertion fails, the dep propagation in
    // `Type::depending` / `parse_part` regressed.
    assert!(
        stdout.contains("n_first -> text[\"a\"]"),
        "expected `n_first -> text[\"a\"]` (P197 dep propagation); got {stdout}"
    );
}

/// @P367 regression: `loft --tests` must report a test FAILED (and exit
/// non-zero) when an `assert(false)` / `panic` / divide-by-zero fired inside it
/// — these set a typed runtime fault and halt WITHOUT a Rust panic (the C66
/// path), so the runner previously scored them PASSED.
#[test]
fn tests_runner_fails_on_assert_and_fault() {
    let dir = std::env::temp_dir();
    let path = dir.join("loft_p367_fault.loft");
    fa::write(
        &path,
        "fn test_bad_assert() { assert(false, \"boom\"); }\n\
         fn test_panic() { panic(\"kapow\"); }\n\
         fn test_ok() { assert(1 == 1, \"fine\"); }\n",
    )
    .expect("write temp file");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--tests")
        .arg(&path)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !out.status.success(),
        "expected non-zero exit when a test asserts/panics; stdout={stdout}"
    );
    assert!(
        stdout.contains("FAILED") && stdout.contains("2 failed") && stdout.contains("1 passed"),
        "expected 2 failed / 1 passed; got {stdout}"
    );
    assert!(
        stdout.contains("assertion failed: boom") && stdout.contains("panic: kapow"),
        "expected the fault messages in the FAIL lines; got {stdout}"
    );
}

/// @P367 companion: a `@EXPECT_FAIL` test whose intentional fault fires must
/// still PASS (and the file exit 0) — the fix must not break expected-fail.
#[test]
fn tests_runner_expect_fail_still_passes() {
    let dir = std::env::temp_dir();
    let path = dir.join("loft_p367_expectfail.loft");
    fa::write(
        &path,
        "// @EXPECT_FAIL: boom\nfn test_intentional() { assert(false, \"boom\"); }\n",
    )
    .expect("write temp file");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--tests")
        .arg(&path)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "expected exit 0 for an @EXPECT_FAIL intentional fault; stdout={stdout}"
    );
    assert!(
        stdout.contains("1 passed"),
        "expected the @EXPECT_FAIL test to pass; got {stdout}"
    );
}

/// @P368 regression: the divide-by-zero warning must NOT fire when the divisor
/// is a non-zero literal constant (int OR float), but MUST still fire for a
/// variable divisor.  Also: the message must not say "integer division".
///
/// @P368 follow-up (dryopea-surfaced): the warning must ALSO not fire when
/// the dividend is float / single and the divisor is an integer literal
/// (`x / 3` with `x: float`).  The parser wraps the literal in an
/// `OpConvFloatFromInt` cast for type matching; without seeing through that
/// cast, `lit_nonzero` returns None and the warning fires spuriously.  The
/// `e = x / 3` case in this test exercises that arm.
#[test]
fn div_by_literal_constant_no_warning() {
    let dir = std::env::temp_dir();
    let safe = dir.join("loft_p368_safe.loft");
    fa::write(
        &safe,
        "fn calc(x: float, c: integer) -> float {\n  \
           a = x / 2.0;\n  b = x / 0.75;\n  d = c / 2;\n  \
           e = x / 3;\n  \
           x + a + b + (d as float) + e\n}\n\
         fn main() { println(\"{calc(10.0, 10)}\"); }\n",
    )
    .expect("write temp file");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&safe)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("may produce null on divide-by-zero"),
        "literal-constant divisors must not warn; got stderr={stderr}"
    );

    // @PLN25 DN3 — a variable divisor no longer WARNS: `c / y` now TYPES `integer?`,
    // so the null lives in the type and `(N-Store)` is the enforcement (the runtime-null
    // warning is retired for Div/Rem under DN1). An inferred local absorbs the nullability,
    // so an undefended division compiles and runs with no warning. (Storing it into a
    // non-null slot is a hard `(N-Store)` error, covered by 102-expected-errors.)
    let unsafe_ = dir.join("loft_p368_unsafe.loft");
    fa::write(
        &unsafe_,
        "fn main() { c = 10; y = 2; d = c / y; println(\"{d}\"); }\n",
    )
    .expect("write temp file");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&unsafe_)
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("division may produce null"),
        "the div warning is retired under DN1 (the type carries the null); got stderr={stderr}"
    );
}

// ── #333 / C80: undefended div-by-zero is null-and-continue on BOTH backends ──
// E-Uncomp (formal/operational.md): a calculation fault never halts.  `5 / z`
// with `z == 0` yields the null sentinel and execution CONTINUES (exit 0) — the
// interpreter and the compiled native binary must agree.  (Was: both exited 1
// via the raise/NATIVE_FAIL_FAST halt; reversed by C80.)
#[test]
fn issue_333_div_zero_null_continues() {
    let pid = std::process::id();
    let script = std::env::temp_dir().join(format!("loft_i333_{pid}.loft"));
    fa::write(
        &script,
        "fn main() {\n  z = 0;\n  a = 5 / z;\n  print(\"reached a={a}\");\n}\n",
    )
    .expect("write script");
    for mode in ["--interpret", "--native"] {
        let out = loft::platform::process::harness_command(loft_bin())
            .arg(mode)
            .arg(&script)
            .current_dir(workspace_root())
            .output()
            .expect("invoke loft");
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{mode}: expected exit 0 (null-and-continue), got {:?}\nstdout: {stdout}\nstderr: {stderr}",
            out.status.code()
        );
        assert!(
            stdout.contains("reached a=null"),
            "{mode}: execution must continue past the fault with null: {stdout}"
        );
    }
    let _ = fa::remove_file(&script);
}

/// loft#1012 — `verify-self` must NOT exit 0 when it verified nothing.
///
/// The message was always honest ("not a release bundle — nothing to check against"); the
/// exit code is what gets read, and `loft verify-self && deploy` was green on an install the
/// command could not examine. *Verified intact* and *could not verify anything* are the two
/// answers a caller most needs to tell apart, and they were the same answer.
///
/// A test-run binary lives in `target/release/`, whose bundle root has no `SHA256SUMS` — so
/// this is exactly the unverifiable case, and it is the one the CLI can reach without
/// building a release bundle. The verified (0) and mismatched (1) paths need a real bundle
/// and are covered where one exists (`verify_self`'s own tests over `local_checks`).
#[test]
fn verify_self_exits_two_when_it_verified_nothing() {
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("verify-self")
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let stdout = String::from_utf8_lossy(&out.stdout);
    // The precondition: this really is the "nothing to check" case, not a passing verify.
    assert!(
        stdout.contains("not a release bundle"),
        "expected the unverifiable case for a dev-tree binary; got {stdout:?}"
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "`verify-self` that checked nothing must not report success (loft#1012); got {:?}, \
         stdout={stdout:?}",
        out.status.code()
    );
    assert!(
        !out.status.success(),
        "`loft verify-self && deploy` must not proceed on an install it could not examine"
    );
}

// loft#1289 — a reader that stops reading ends a pipeline; it does not fault the writer.
//
// `print!` panics on any write error, so `prog | head` ended in a Rust panic naming a `std`
// source line, and when stderr shared the closed pipe the panic PRINTER failed too and the
// process ABORTED — leaving `.loft/loft-crash-<pid>.txt` blaming a line of
// `default/01_code.loft` that has nothing wrong with it.  Both symptoms are one cause.
//
// These run the BINARY through a real pipe, because that is the only place the fault exists:
// the write only fails once an OS pipe has a closed read end, and no library-level harness
// has one.

/// A `.loft` file in a scratch directory of its own, so the `.loft/` cache a run may create
/// cannot collide with another test's.
fn epipe_fixture(name: &str, body: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("loft-epipe-{name}-{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch dir");
    let script = dir.join(format!("{name}.loft"));
    fa::write(&script, body).expect("write fixture");
    (dir, script)
}

/// More output than a pipe buffer holds (~64 KiB), so a write really does meet the closed
/// read end instead of landing in the buffer while the child runs to completion.
const EPIPE_MANY: &str = "fn main() { for i in 0..20000 { println(\"line {i} padded to make the pipe buffer overflow\"); } }\n";

/// Enough output to outlive the reader, and the reader takes three lines.
///
/// The child's stdout handle is dropped after the third line, which closes the read end —
/// the same thing `| head -3` does, without needing a shell.
fn run_until_reader_leaves(script: &std::path::Path, dir: &std::path::Path, mode: &str) -> String {
    use std::io::{BufRead, BufReader};
    let mut child = loft::platform::process::harness_command(loft_bin())
        .arg(mode)
        .arg(script)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to invoke loft binary");
    {
        let out = child.stdout.take().expect("piped stdout");
        let mut reader = BufReader::new(out);
        let mut line = String::new();
        for _ in 0..3 {
            line.clear();
            let _ = reader.read_line(&mut line);
        }
        // Dropping the reader closes this end of the pipe — from here the child's next
        // write gets EPIPE.
    }
    let out = child.wait_with_output().expect("wait");
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        out.status.success(),
        "a closed stdout is the ordinary end of `prog | head`, not a fault: got {:?} \
         on {mode}; stderr={stderr:?}",
        out.status.code()
    );
    assert!(
        !stderr.contains("panicked"),
        "the writer must not panic when its reader leaves ({mode}); stderr={stderr:?}"
    );
    stderr
}

#[test]
fn a_reader_that_stops_reading_does_not_fault_the_interpreter() {
    let (dir, script) = epipe_fixture("many-interp", EPIPE_MANY);
    run_until_reader_leaves(&script, &dir, "--interpret");
    let _ = fa::remove_dir_all(&dir);
}

#[test]
fn a_reader_that_stops_reading_does_not_fault_the_native_backend() {
    let (dir, script) = epipe_fixture("many-native", EPIPE_MANY);
    run_until_reader_leaves(&script, &dir, "--native");
    let _ = fa::remove_dir_all(&dir);
}

/// Run `script` with stdout AND stderr on ONE pipe, read `keep` lines, then close the read
/// end — `prog 2>&1 | head -N` without a shell.
///
/// Built from `std::io::pipe` rather than `sh -c … PIPESTATUS`: `PIPESTATUS` is a bash
/// array and `/bin/sh` here is dash, where it expands to nothing — the first version of this
/// test compared that empty string against "134" and passed while measuring nothing.
///
/// Both ends must stay out of the child: `Command` DUPS the write end onto its 1/2, and an
/// inherited original READ end means the pipe never reports a closed reader, so once the
/// buffer fills the child blocks forever.  Measured: an early version of this helper hung
/// for twenty minutes in `anon_pipe_write` with `fd 3 -> pipe` in its own `/proc/<pid>/fd`.
/// `std::io::pipe` creates both ends close-on-exec (non-inheritable on Windows).
fn run_with_merged_pipe(
    script: &std::path::Path,
    dir: &std::path::Path,
    keep: usize,
) -> std::process::ExitStatus {
    use std::io::{BufRead, BufReader};
    let (read_end, write_end) = std::io::pipe().expect("pipe");
    let write_dup = write_end.try_clone().expect("dup the write end");
    let mut child = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(script)
        .current_dir(dir)
        .stdout(Stdio::from(write_end))
        .stderr(Stdio::from(write_dup))
        .spawn()
        .expect("failed to invoke loft binary");
    {
        let mut reader = BufReader::new(read_end);
        let mut line = String::new();
        for _ in 0..keep {
            line.clear();
            let _ = reader.read_line(&mut line);
        }
        // Dropping the reader closes the last read end; the child's next write meets EPIPE.
    }
    child.wait().expect("wait")
}

/// The worse half: stderr sharing the closed pipe turned the panic into a SIGABRT, and the
/// crash reporter then wrote a report naming a stdlib line.
///
/// Verified to FIRE by injection (the `BrokenPipe` arm disabled): `status=ExitStatus(
/// unix_wait_status(134))`, signal 6, which is the filed symptom exactly.
#[test]
fn stderr_sharing_a_closed_pipe_does_not_abort_or_write_a_crash_report() {
    // A `never-read` warning goes to stderr BEFORE the program runs, so one line is
    // satisfied by the diagnostic and every later write — diagnostic or program output —
    // meets the closed pipe.
    let (dir, script) = epipe_fixture(
        "warn",
        // Far more than a pipe buffer holds (~64 KiB): with too little output the child
        // writes everything into the buffer and EXITS before the reader closes, so no write
        // ever meets a closed pipe and the test measures nothing.  Verified by injection —
        // at 500 lines this cell passed with the cure removed.
        "fn main() { unused = 1; for i in 0..20000 { println(\"line {i} padded to make the pipe buffer overflow\"); } }\n",
    );
    // `.loft/` must EXIST or the reporter has nowhere to write and the test would pass
    // for the wrong reason.
    fa::create_dir_all(dir.join(".loft")).expect("cache dir");
    let status = run_with_merged_pipe(&script, &dir, 1);
    // No exit code is how a death by signal reads (SIGABRT was 6); on Windows an abort is
    // an exit code, which the `success` check below refuses.
    assert!(
        status.code().is_some(),
        "`prog 2>&1 | head` must not die by signal (SIGABRT was 6); status={status:?}"
    );
    assert!(
        status.success(),
        "a closed pipe is the ordinary end of the run; got {:?}",
        status.code()
    );
    let reports: Vec<_> = fa::read_dir(dir.join(".loft"))
        .expect("read cache dir")
        .into_iter()
        .map(|e| e.file_name().unwrap_or_default().to_string())
        .filter(|n| n.starts_with("loft-crash-"))
        .collect();
    assert!(
        reports.is_empty(),
        "a broken pipe is not a crash and must leave no report; found {reports:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// The CONTROL that keeps the cure honest: a write error that is NOT a broken pipe is a real
/// fault and stays loud.  Exiting 0 on every failed write would pass every test above.
#[test]
// approved exemption: `/dev/full` has no Windows equivalent; Windows substitute: none
#[cfg(unix)]
fn a_full_disk_is_still_a_failure() {
    if !fa::exists(std::path::Path::new("/dev/full")) {
        return;
    }
    let (dir, script) = epipe_fixture("full", EPIPE_MANY);
    let full = fa::create("/dev/full").expect("open /dev/full");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&script)
        .current_dir(&dir)
        .stdout(Stdio::from(full))
        .stderr(Stdio::piped())
        .output()
        .expect("failed to invoke loft binary");
    assert!(
        !out.status.success(),
        "ENOSPC on stdout is a genuine failure and must not be reported as success"
    );
    // The CLI's own output keeps the same promise (loft#2395): `--version` onto a full disk
    // is a real fault and stays loud, while a closed reader ends the run quietly.
    let full = fa::create("/dev/full").expect("open /dev/full");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--version")
        .stdout(Stdio::from(full))
        .stderr(Stdio::piped())
        .output()
        .expect("failed to invoke loft binary");
    assert!(
        !out.status.success(),
        "ENOSPC on the CLI's stdout is a genuine failure and must not be reported as success"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// The second CONTROL: a program that FAILS still reports its failure through a pipe the
/// reader left early.  The broken-pipe exit must not mask a compile error.
#[test]
fn a_compile_error_still_exits_nonzero_through_a_closed_pipe() {
    let (dir, script) = epipe_fixture("bad", "fn main() { qqq(); }\n");
    let status = run_with_merged_pipe(&script, &dir, 1);
    assert_eq!(
        status.code(),
        Some(loft::exit_code::REFUSED),
        "a program that does not compile still fails, whatever the reader did; got {status:?}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// Run `loft <args>` with stdout on a pipe whose read end is ALREADY closed, so the first
/// write fails every time — no race with a reader, unlike `| head -1`.
fn run_into_closed_pipe(args: &[&str], dir: &std::path::Path) -> std::process::Output {
    let (reader, writer) = std::io::pipe().expect("os pipe");
    drop(reader);
    loft::platform::process::harness_command(loft_bin())
        .args(args)
        .current_dir(dir)
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .expect("failed to invoke loft binary")
}

/// loft#2395 — the CLI's OWN output meets a closed reader the way a program's `print` does: the run
/// ends with exit 0 and says nothing.  `loft --version | head -1` panicked with exit 101,
/// which under `set -o pipefail` failed the release workflow's smoke step.  `--version` and
/// `--help` write through `println!` (the panic hook's case); `introspect` gets the error
/// back as a value (the `end_on_closed_stdout` case).
#[test]
fn the_cli_own_output_ends_quietly_when_its_reader_has_left() {
    let (dir, script) = epipe_fixture("cli", EPIPE_MANY);
    let script = script.to_string_lossy().to_string();
    for args in [
        vec!["--version"],
        vec!["--help"],
        vec!["introspect", script.as_str()],
    ] {
        let out = run_into_closed_pipe(&args, &dir);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(0),
            "`loft {}` into a closed pipe is the ordinary end of a pipeline; stderr={stderr:?}",
            args.join(" ")
        );
        assert!(
            stderr.is_empty(),
            "`loft {}` must say nothing when its reader left; stderr={stderr:?}",
            args.join(" ")
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// loft#1729, `(R-Const)` — a top-level vector constant handed to a parameter the callee
/// WRITES travels as B-Copy's copy for that call, as a bind of it does (loft#1686).  Before,
/// the parameter aliased the write-locked constant store and the write halted the run
/// (`(H-WriteLocked)`'s backstop).  Now the program runs on both backends, the callee grows
/// its own copy, the constant keeps its two elements, and neither the lock nor an internal
/// assert is the face of it.
#[test]
fn a_constant_handed_to_a_writing_parameter_is_copied_for_the_call() {
    let dir = std::env::temp_dir().join(format!("loft_constparam_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let p = dir.join("constparam.loft");
    fa::write(
        &p,
        "NUMS: vector<integer> = [1, 2];\n\
         fn grow(v: vector<integer>) -> integer { v += [3]; len(v) }\n\
         fn main() { n = grow(NUMS); print(\"grew {n} kept {len(NUMS)}\\n\"); }\n",
    )
    .expect("write");
    for mode in ["--interpret", "--native"] {
        let out = loft::platform::process::harness_command(loft_bin())
            .arg(mode)
            .arg(&p)
            .env("LOFT_TIMEOUT", "60")
            .current_dir(workspace_root())
            .output()
            .expect("failed to invoke loft binary");
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            out.status.code(),
            Some(0),
            "{mode}: exit code — output:\n{all}"
        );
        assert!(
            all.contains("grew 3 kept 2"),
            "{mode}: the callee grows its own copy and the constant is untouched — output:\n{all}"
        );
        assert!(
            !all.contains("panicked") && !all.contains("read-only") && !all.contains("constant is"),
            "{mode}: neither the lock nor an internal assert may surface — output:\n{all}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// @C102 — no C compiler never stops a run: `--native` interprets instead and says why (native
/// was asked for), with the program's own answer; `LOFT_REQUIRE_NATIVE=1` turns the fallback into
/// a refusal.  `PATH` is an empty directory and `CC`/`LOFT_CC` are unset.
#[test]
fn a_missing_c_compiler_falls_back_to_the_interpreter_unless_native_is_required() {
    let tmp = std::env::temp_dir().join(format!("loft_c102_fb_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let empty = tmp.join("empty");
    fa::create_dir_all(&empty).expect("empty PATH dir");
    let prog = tmp.join("p.loft");
    fa::write(&prog, "fn main() { println(\"answer {6 * 7}\"); }\n").expect("program");
    let run = |require: bool| {
        let mut c = loft::platform::process::harness_command(loft_bin());
        c.arg("--native")
            .arg(&prog)
            .current_dir(&tmp)
            .env("PATH", empty.as_os_str())
            .env_remove("CC")
            // A compiler that does not exist, named: an unset LOFT_CC makes Windows look for MSVC's
            // `cl` past PATH, and find it.
            .env("LOFT_CC", "loft-no-such-c-compiler")
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_TIMEOUT", "120");
        if require {
            c.env("LOFT_REQUIRE_NATIVE", "1");
        }
        c.output().expect("run loft")
    };
    let out = run(false);
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(
        out.status.success() && stdout.contains("answer 42"),
        "--native without a C compiler still answers\n{stdout}{stderr}"
    );
    assert!(
        stderr.contains("running interpreted instead"),
        "--native asked for native, so the fallback says why\n{stderr}"
    );
    let required = run(true);
    assert!(
        !required.status.success(),
        "LOFT_REQUIRE_NATIVE=1 refuses the fallback\n{}",
        String::from_utf8_lossy(&required.stderr)
    );
    let _ = fa::remove_dir_all(&tmp);
}

/// A program the C backend refuses (`LOFT_C_REFUSE=main`, NATIVE.md § Native→interpreter
/// fallback) is no build where one was asked for: `--native` and `--ship` stop with the reason
/// and exit 2, and `--ship --out` writes no artefact — the program never runs, interpreted or
/// otherwise.
///
/// @falsified-at: 50634ab74d — without `ship_build` in the stop's condition, `--ship` exits 0
/// and runs the program on the interpreter.
#[test]
fn a_refused_program_stops_where_native_was_asked_for() {
    let tmp = std::env::temp_dir().join(format!("loft_refused_ship_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).expect("temp dir");
    let prog = tmp.join("p.loft");
    fa::write(&prog, "fn main() { println(\"answer {6 * 7}\"); }\n").expect("program");
    for flags in [&["--native"][..], &["--ship"], &["--ship", "--out", "dist"]] {
        let out = loft::platform::process::harness_command(loft_bin())
            .args(flags)
            .arg(&prog)
            .current_dir(&tmp)
            .env("LOFT_C_REFUSE", "main")
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_TIMEOUT", "120")
            .output()
            .expect("run loft");
        let (stdout, stderr) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert_eq!(
            out.status.code(),
            Some(2),
            "{flags:?}: exit code\n{stdout}{stderr}"
        );
        assert!(
            stderr.contains("refused on request (LOFT_C_REFUSE)"),
            "{flags:?}: the stop names the refusal\n{stderr}"
        );
        assert!(
            !stdout.contains("answer 42"),
            "{flags:?}: the program did not run\n{stdout}"
        );
        assert!(
            !fa::exists(tmp.join("dist")),
            "{flags:?}: no artefact was written"
        );
    }
    let _ = fa::remove_dir_all(&tmp);
}

/// A default run of a program the C backend refuses (`LOFT_C_REFUSE=main`) interprets it, and
/// in a source checkout — this binary's — says why, as the no-compiler fallback does (NATIVE.md
/// § Native→interpreter fallback): the program's own answer on stdout, the reason on stderr.
///
/// @falsified-at: 855e9ee242 — without the checkout report, the run interprets in silence.
#[test]
fn a_refused_program_run_in_a_checkout_says_why_it_interprets() {
    let tmp = std::env::temp_dir().join(format!("loft_refused_default_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).expect("temp dir");
    let prog = tmp.join("p.loft");
    fa::write(&prog, "fn main() { println(\"answer {6 * 7}\"); }\n").expect("program");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg(&prog)
        .current_dir(&tmp)
        .env("LOFT_C_REFUSE", "main")
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_TIMEOUT", "120")
        .output()
        .expect("run loft");
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(
        out.status.success() && stdout.contains("answer 42"),
        "the program still answers\n{stdout}{stderr}"
    );
    assert!(
        stderr.contains("refused on request (LOFT_C_REFUSE)")
            && stderr.contains("running interpreted instead"),
        "a checkout run names the refusal it fell back from\n{stderr}"
    );
    let _ = fa::remove_dir_all(&tmp);
}

/// @C102 — the moments that belong to a developer name a missing C compiler, while a program
/// run stays silent (the test above): `loft --version` says which toolchain native would use,
/// and the `loft test` summary names what would let it exercise native (not `loft test
/// --native`, which cannot help there); `loft new --native` scaffolds a C part and adds no
/// toolchain line.  `PATH` is an empty directory and `CC`/`LOFT_CC` are unset, so no C compiler
/// runs.  The control cells run where this machine has one on its real `PATH` — each must then
/// NOT name the missing tool, or a message that always prints would pass.
#[test]
fn a_missing_c_compiler_is_named_where_the_developer_looks() {
    let tmp = std::env::temp_dir().join(format!("loft_c102_dev_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let empty = tmp.join("empty");
    fa::create_dir_all(&empty).expect("empty PATH dir");
    let suite = tmp.join("suite");
    fa::create_dir_all(&suite).expect("suite dir");
    fa::write(
        suite.join("t.loft"),
        "fn main() { assert(40 + 2 == 42, \"sum\"); }\n",
    )
    .expect("test file");
    let real_path = std::env::var_os("PATH").unwrap_or_default();
    let have_cc = loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    let run = |args: &[&str], cwd: &std::path::Path, no_cc: bool| {
        let mut c = loft::platform::process::harness_command(loft_bin());
        c.args(args)
            .current_dir(cwd)
            .env(
                "PATH",
                if no_cc {
                    empty.as_os_str()
                } else {
                    real_path.as_os_str()
                },
            )
            .env_remove("CC")
            .env_remove("LOFT_CC")
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_TIMEOUT", "120");
        if no_cc {
            // A compiler that does not exist, named: an unset LOFT_CC makes Windows look for
            // MSVC's `cl` past PATH, and find it.
            c.env("LOFT_CC", "loft-no-such-c-compiler");
        }
        let out = c.output().expect("run loft");
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };
    let hint = "no C compiler";

    let version = run(&["--version"], &tmp, true);
    let mut lines = version.lines();
    assert!(
        lines.next().is_some_and(|l| l.starts_with("loft ")),
        "--version: the first line is still the version alone\n{version}"
    );
    assert!(
        lines
            .next()
            .is_some_and(|l| l.starts_with("native: ") && l.contains(hint)),
        "--version: the second line names the missing C compiler\n{version}"
    );

    let suite_s = suite.to_str().expect("utf-8 temp path");
    let tested = run(&["--tests", suite_s], &tmp, true);
    assert!(
        tested.contains(&format!("native not exercised: {hint}"))
            && !tested.contains("loft test --native"),
        "loft test: the summary names the missing C compiler, not a command that cannot help\n{tested}"
    );

    // `loft new --native` scaffolds a C part; its next steps add no toolchain line.
    let created = run(&["new", "--native", "c102lib"], &tmp, true);
    assert!(
        created.contains("c/c102lib.c") && !created.contains(hint),
        "loft new --native: a C part, and no toolchain line\n{created}"
    );

    if have_cc {
        let version = run(&["--version"], &tmp, false);
        assert!(
            version
                .lines()
                .nth(1)
                .is_some_and(|l| l.starts_with("native: ") && !l.contains(hint)),
            "control: with a C compiler, --version names it\n{version}"
        );
        let tested = run(&["--tests", suite_s], &tmp, false);
        assert!(
            tested.contains("native not exercised: loft test --native") && !tested.contains(hint),
            "control: with a C compiler, the summary points at loft test --native\n{tested}"
        );
    }
    let _ = fa::remove_dir_all(&tmp);
}

/// @C67 — a `#native` function the program CALLS and nothing implements stops the program at
/// startup, not partway through.  `--native` has refused it at build time since P269; the
/// interpreter printed a load warning and then panicked (exit 101) when the call was reached,
/// after the program had already run up to it.  A merely IMPORTED unimplemented native keeps
/// the warning and runs.  The warning names the library that declared the function — a
/// package with no native part at all used to be reported as `'<unknown library>'`.
#[test]
fn a_called_native_with_no_implementation_stops_the_program_at_startup() {
    let tmp = std::env::temp_dir().join(format!("loft_c67_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let lib = tmp.join("noimpl");
    fa::create_dir_all(lib.join("src")).expect("fixture dir");
    fa::write(
        lib.join("loft.toml"),
        "[package]\nname = \"noimpl\"\nversion = \"0.1.0\"\n\n\
         [library]\nentry = \"src/noimpl.loft\"\n",
    )
    .expect("manifest");
    fa::write(
        lib.join("src/noimpl.loft"),
        "pub fn hash_b64(data: text) -> text;\n#native\n",
    )
    .expect("library source");
    let run = |name: &str, body: &str| {
        let src = tmp.join(format!("{name}.loft"));
        fa::write(&src, format!("use noimpl::*;\nfn main() {{\n{body}\n}}\n")).expect("program");
        let out = loft::platform::process::harness_command(loft_bin())
            .arg("--interpret")
            .arg(&src)
            .arg("--lib")
            .arg(&lib)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_TIMEOUT", "120")
            .output()
            .expect("run loft");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (code, out, err) = run(
        "called",
        "  println(\"started\");\n  println(hash_b64(\"ab\"));",
    );
    assert_eq!(code, Some(1), "refused, not a panic (101):\n{err}");
    assert!(out.is_empty(), "the program must not start: {out:?}");
    assert!(
        err.contains("this program calls `hash_b64` with no implementation"),
        "names the function:\n{err}"
    );
    assert!(
        err.contains("#native function(s) of 'noimpl'"),
        "names the library:\n{err}"
    );
    let (code, out, err) = run("uncalled", "  println(\"fine\");");
    assert_eq!(code, Some(0), "an imported, uncalled native runs:\n{err}");
    assert_eq!(out, "fine\n");
    let _ = fa::remove_dir_all(&tmp);
}

/// `--help` on a subcommand is a request, not a mistake: it prints that subcommand's
/// usage on stdout and exits 0, while an unknown option still fails.
#[test]
fn a_subcommand_answers_help_with_its_usage() {
    for sub in ["fmt", "fix"] {
        let out = loft::platform::process::harness_command(loft_bin())
            .args([sub, "--help"])
            .current_dir(workspace_root())
            .output()
            .expect("run loft");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "loft {sub} --help exited {:?}",
            out.status.code()
        );
        assert!(
            stdout.starts_with(&format!("usage: loft {sub} ")),
            "loft {sub} --help printed {stdout:?}"
        );
        let bogus = loft::platform::process::harness_command(loft_bin())
            .args([sub, "--no-such-option"])
            .current_dir(workspace_root())
            .output()
            .expect("run loft");
        assert!(
            !bogus.status.success(),
            "loft {sub} accepted an unknown option"
        );
    }
}

/// `loft fmt --check <dir>` checks every `.loft` file under the directory and names the ones
/// that are not in the canonical format; build output and caches (`native-auto`, a dot
/// directory) are not source and are not read.  A tree that is all canonical says nothing and
/// exits 0: this is the command a CI step runs over a source tree.
///
/// @falsified-at: a3dc35cb2 — by hand on that build: a directory argument answered `cannot read
/// <dir>: Is a directory` and named no file.
#[test]
fn fmt_check_walks_a_directory_and_skips_build_output() {
    let tmp = std::env::temp_dir().join(format!("loft_fmt_dir_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let tidy = "fn main() {\n  x = 1;\n}\n";
    let untidy = "fn main() {\n      x=1;\n}\n";
    for (file, text) in [
        ("src/tidy.loft", tidy),
        ("src/deep/untidy.loft", untidy),
        ("native-auto/generated.loft", untidy),
        (".loft/cached.loft", untidy),
        ("src/notes.txt", untidy),
    ] {
        let path = tmp.join(file);
        fa::create_dir_all(path.parent().expect("a parent")).expect("dir");
        fa::write(&path, text).expect("write");
    }
    let run = |dir: &std::path::Path| {
        loft::platform::process::harness_command(loft_bin())
            .args(["fmt", "--check"])
            .arg(dir)
            .current_dir(workspace_root())
            .output()
            .expect("run loft")
    };
    let out = run(&tmp);
    let stderr = String::from_utf8_lossy(&out.stderr).replace('\\', "/");
    assert_eq!(
        out.status.code(),
        Some(1),
        "an untidy file is exit 1: {stderr}"
    );
    assert!(
        stderr.contains("1 file(s) need formatting") && stderr.contains("src/deep/untidy.loft"),
        "only the untidy source file is named: {stderr}"
    );
    assert!(
        !stderr.contains("generated.loft") && !stderr.contains("cached.loft"),
        "build output is not source: {stderr}"
    );
    fa::remove_file(tmp.join("src/deep/untidy.loft")).expect("remove");
    let out = run(&tmp);
    assert_eq!(out.status.code(), Some(0), "a canonical tree is exit 0");
    assert!(
        out.stderr.is_empty() && out.stdout.is_empty(),
        "and says nothing: {:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fa::remove_dir_all(&tmp);
}

/// loft#1801 — a binary with no `default/` beside it runs on the stdlib it embeds.
///
/// Copied onto the PATH, or installed by `cargo install`, the binary used to stop with
/// "cannot load standard library from `…/default`" although it carries that library: the
/// same `include_str!` sources the browser build and `loft search` read.  A program that
/// uses the text, vector and JSON parts of the stdlib runs from a bare copy, `symbols`
/// answers there too, and an explicit `--path` to a directory that is not there is still
/// the reader's mistake to hear about.
#[test]
fn a_copied_binary_runs_on_its_embedded_stdlib() {
    let tmp = std::env::temp_dir().join(format!("loft_1801_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let bin_dir = tmp.join("bin");
    fa::create_dir_all(&bin_dir).expect("bin dir");
    let bin = bin_dir.join("loft");
    fa::copy(loft_bin(), &bin).expect("copy the binary");
    assert!(
        !fa::exists(bin_dir.join("default")),
        "the copy has no stdlib beside it"
    );
    let prog = tmp.join("p.loft");
    fa::write(
        &prog,
        "struct P { x: integer }\nfn main() {\n  v = [P { x: 3 }, P { x: 4 }];\n  s = 0;\n  \
         for p in v { s += p.x; }\n  j = json_parse(\"[1, 2]\");\n  \
         println(\"{s} {\"abc\".to_uppercase()} {j}\");\n}\n",
    )
    .expect("program");
    let run = |args: &[&str]| {
        let out = loft::platform::process::harness_command(&bin)
            .args(args)
            .current_dir(&tmp)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_TIMEOUT", "120")
            .output()
            .expect("run the copied loft");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, out, err) = run(&["--interpret", "p.loft"]);
    assert!(
        ok && out.starts_with("7 ABC JArray"),
        "a bare copy runs the program on its embedded stdlib: {out:?}\n{err}"
    );
    let (ok, out, err) = run(&["symbols", "p.loft"]);
    assert!(
        ok && out.contains("main"),
        "symbols answers from a bare copy: {out:?}\n{err}"
    );
    // The test runner has its own stdlib load, and needs the same answer.
    fa::create_dir_all(tmp.join("t")).expect("test dir");
    fa::write(
        tmp.join("t").join("a.loft"),
        "fn test_sum() { assert(\"ab\".len() + 1 == 3, \"sum\"); }\n",
    )
    .expect("test file");
    let (ok, out, err) = run(&["--tests", "t"]);
    assert!(
        ok && out.contains("1 passed"),
        "--tests runs from a bare copy: {out:?}\n{err}"
    );
    let (ok, _, err) = run(&["--path", "nowhere", "--interpret", "p.loft"]);
    assert!(
        !ok && err.contains("cannot load standard library"),
        "an explicit --path that is not there is still reported: {err}"
    );
    let _ = fa::remove_dir_all(&tmp);
}

/// `--ship` builds the program as it ships, on whichever compiled target the run names, and
/// is refused where nothing is built — each refusal names why and exits 2, so a script that
/// asked for a shipped artefact never gets a run (or nothing) in its place.  The shipped
/// host binary answers what the interpreter answers.  `--native-release`, the name it
/// replaced, is an unknown option.
#[test]
fn ship_builds_the_program_and_is_refused_where_nothing_is_built() {
    let dir = std::env::temp_dir().join(format!("loft_ship_cli_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("scratch dir");
    let prog = dir.join("p.loft");
    fa::write(
        &prog,
        "fn main() {\n  t = 0;\n  for x in 0..1000 { t = (t * 31 + x) % 1000003; }\n  println(\"{t}\");\n}\n",
    )
    .expect("write program");
    let run = |args: &[&str]| {
        loft::platform::process::harness_command(loft_bin())
            .args(args)
            .arg(&prog)
            .current_dir(workspace_root())
            .env("LOFT_TIMEOUT", "600")
            .output()
            .expect("invoke loft")
    };
    let shipped = run(&["--ship"]);
    assert!(
        shipped.status.success(),
        "--ship failed: {}",
        String::from_utf8_lossy(&shipped.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&shipped.stdout),
        "729977\n",
        "--ship"
    );
    let c_out = dir.join("p.c");
    let c_out = c_out.to_string_lossy();
    for (args, why) in [
        (
            vec!["--ship", "--interpret"],
            "--interpret runs the program without building it",
        ),
        (
            vec!["--interpret", "--ship"],
            "--interpret runs the program without building it",
        ),
        (
            vec!["--ship", "--emit-c", c_out.as_ref()],
            "--emit-c writes C source only",
        ),
        (vec!["--ship", "--tests"], "tests run on the checked build"),
        (
            vec!["--ship", "--debug"],
            "a shipped page has no debug channel",
        ),
    ] {
        let out = run(&args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains(why), "{args:?} names why: {stderr}");
    }
    let old = run(&["--native-release"]);
    assert_eq!(
        old.status.code(),
        Some(loft::exit_code::USAGE),
        "--native-release is unknown"
    );
    assert!(
        String::from_utf8_lossy(&old.stdout).contains("unknown option: --native-release"),
        "{}",
        String::from_utf8_lossy(&old.stdout)
    );
    let _ = fa::remove_dir_all(&dir);
}

#[test]
fn batch_flags_without_source_file_exit_two_instead_of_repl() {
    let dir = std::env::temp_dir().join(format!("loft_batch_no_file_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let img = dir.join("out.store");
    let run_img = dir.join("out.run");
    let c_out = dir.join("out.c");
    let src = dir.join("p.loft");
    fa::write(&src, "fn main() {}\n").expect("write p.loft");
    let img_s = img.to_string_lossy();
    let run_s = run_img.to_string_lossy();
    let c_s = c_out.to_string_lossy();
    let src_s = src.to_string_lossy();

    for (args, expected) in [
        (
            vec!["--emit-image", img_s.as_ref()],
            "`--emit-image` needs a `.loft` source file",
        ),
        (
            vec!["--emit-run-image", run_s.as_ref()],
            "`--emit-run-image` needs a `.loft` source file",
        ),
        (
            vec!["--emit-c", c_s.as_ref()],
            "`--emit-c` needs a `.loft` source file",
        ),
        (vec!["--emit-c"], "--emit-c needs the path"),
        (vec!["--check"], "`--check` needs a `.loft` source file"),
        (vec!["--dump"], "`--dump` needs a `.loft` source file"),
        (
            vec!["--introspect"],
            "`--introspect` needs a `.loft` source file",
        ),
        (vec!["--native"], "`--native` needs a `.loft` source file"),
        (
            vec!["--native-c"],
            "`--native-c` needs a `.loft` source file",
        ),
        (vec!["--ship"], "`--ship` needs a `.loft` source file"),
        (
            vec!["--emit-image", src_s.as_ref()],
            "--emit-image needs an output image path before",
        ),
        (
            vec![
                "--emit-image",
                img_s.as_ref(),
                "--emit-run-image",
                run_s.as_ref(),
                src_s.as_ref(),
            ],
            "write different compiler stages",
        ),
    ] {
        let out = loft::platform::process::harness_command(loft_bin())
            .args(&args)
            .stdin(Stdio::null())
            .current_dir(workspace_root())
            .output()
            .expect("invoke loft");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(
            stderr.contains(expected),
            "{args:?} missing {expected:?} in {stderr:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// @C200 — the exit code says which phase stopped the run: 0 ran and held, 1 ran and failed, 2 a
/// command line that names nothing to run, 3 refused before anything ran, 4 refused only by
/// denied warnings.  A run with several outcomes exits with the highest-ranked one (a refused
/// file over a failed one), as `loft::exit_code::worst` ranks them.  Axes: the phase (parse
/// error, type error, assertion, clean), the backend (interpreter, C), the command (`run`,
/// `--check`, `--tests`), one outcome or two in one run, and warnings denied or not.
/// @falsified-at: b39c597468 — by hand on that build: a parse error, a type error and a refused
/// test file exited 1, an unknown option 1, a missing program file 1.
#[test]
fn the_exit_code_names_the_phase_that_stopped_the_run() {
    let dir = std::env::temp_dir().join(format!("loft_exit_phase_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("temp dir");
    let src = |rel: &str, body: &str| {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            fa::create_dir_all(parent).expect("dir");
        }
        fa::write(&p, body).expect("write");
        p
    };
    let parse = src("parse.loft", "fn main() { x = ; }\n");
    let typed = src("typed.loft", "fn main() { a: integer = \"t\"; }\n");
    let assert = src("assert.loft", "fn main() { assert(false, \"boom\"); }\n");
    let clean = src("clean.loft", "fn main() { println(\"hi\"); }\n");
    let warn = src(
        "warn.loft",
        "fn f(x: integer) -> integer { y = 3; x }\nfn main() { println(\"{f(1)}\"); }\n",
    );
    src(
        "mixed/fail.loft",
        "#test\nfn test_a() { assert(false, \"x\"); }\n",
    );
    src("mixed/refused.loft", "#test\nfn test_b() { x = ; }\n");
    src(
        "failing/fail.loft",
        "#test\nfn test_a() { assert(false, \"x\"); }\n",
    );
    src(
        "warned/w.loft",
        "#test\nfn test_ok() { y = 3; assert(true, \"x\"); }\n",
    );
    let code = |args: &[&std::ffi::OsStr], deny: bool| -> Option<i32> {
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.args(args)
            .env("LOFT_TIMEOUT", "120")
            .env_remove("LOFT_DENY_WARNINGS")
            .current_dir(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if deny {
            cmd.env("LOFT_DENY_WARNINGS", "1");
        }
        cmd.status().expect("failed to invoke loft binary").code()
    };
    let os = |s: &str| std::ffi::OsString::from(s);
    for backend in ["--interpret", "--native"] {
        for (file, want) in [(&parse, 3), (&typed, 3), (&assert, 1), (&clean, 0)] {
            assert_eq!(
                code(&[os(backend).as_os_str(), file.as_os_str()], false),
                Some(want),
                "{backend} {}",
                file.display()
            );
        }
    }
    let check = os("--check");
    assert_eq!(
        code(&[&check, warn.as_os_str()], true),
        Some(4),
        "--check, warnings denied"
    );
    assert_eq!(
        code(&[&check, warn.as_os_str()], false),
        Some(0),
        "--check, warnings allowed"
    );
    assert_eq!(
        code(&[&check, parse.as_os_str()], false),
        Some(3),
        "--check, refused"
    );
    let tests = os("--tests");
    let run_dir = |d: &str, deny: bool| code(&[&tests, dir.join(d).as_os_str()], deny);
    assert_eq!(
        run_dir("mixed", false),
        Some(3),
        "a refused file outranks a failed one"
    );
    assert_eq!(run_dir("failing", false), Some(1), "a failed test");
    assert_eq!(
        run_dir("warned", true),
        Some(4),
        "a test file refused by denied warnings"
    );
    assert_eq!(
        run_dir("warned", false),
        Some(0),
        "the same file, warnings allowed"
    );
    assert_eq!(
        run_dir("no_such_dir", false),
        Some(2),
        "a tests path that is not there"
    );
    assert_eq!(
        code(&[os("--no-such-option").as_os_str()], false),
        Some(2),
        "unknown option"
    );
    assert_eq!(
        code(&[os("no_such_program.loft").as_os_str()], false),
        Some(2),
        "missing program"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-E-Report` — a site whose null nothing reads compiles to the plain operator and a
/// guarded one (the operand of `??`, a value a null test follows) to its `Nullable` twin.  The
/// listing (`tools/analyze/listing.loft`, @PLN248) reads that from the compiled program: it
/// names each unguarded divide, remainder, index read and add or multiply, and no guarded one.
/// What it names is held against the run: every position `--dev-soft-halt` reports for the
/// program is a line of the listing, so a site that faults is never one the listing left out.
///
/// @falsified-at: 3ec3271fa with the twin test turned round (a site is a call of the
/// `Nullable` operator): the listing names lines 6, 7 and 10 and none of the five.
#[test]
fn the_listing_names_every_unguarded_site_and_no_guarded_one() {
    let tmp = std::env::temp_dir().join(format!("loft_listing_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).expect("dir");
    let prog = tmp.join("sites.loft");
    let image = tmp.join("sites.store");
    fa::write(
        &prog,
        "fn main(args: vector<text>) {\n  a = len(args) + 7;\n  b = len(args);\n  \
         v = [1, 2, 3];\n  q1 = a / b;\n  q2 = a / b ?? 0;\n  q3 = a / b;\n  \
         if q3 == null { q3 = 0; }\n  r1 = v[a];\n  r2 = v[a] ?? 0;\n  m = a % b;\n  \
         p = a * 3;\n  println(\"{q1} {q2} {q3} {r1} {r2} {m} {p}\");\n}\n",
    )
    .expect("write");
    // No startup cache: writing the tool's entry costs minutes on a debug build, a run seconds.
    // The listing's library runs interpreted: its native build is minutes of C compilation on a
    // cold checkout (232 s of this test on CI), the listing itself seconds.
    let loft = |args: &[&std::ffi::OsStr]| {
        loft::platform::process::harness_command(loft_bin())
            .args(args)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_NO_NATIVE_LIBS", "1")
            .current_dir(workspace_root())
            .output()
            .expect("run loft")
    };
    let os = std::ffi::OsStr::new;
    let emit = loft(&[os("--emit-image"), image.as_os_str(), prog.as_os_str()]);
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let listed = loft(&[
        os("--lib"),
        os("lib/loft_ir/src"),
        os("tools/analyze/listing.loft"),
        image.as_os_str(),
    ]);
    let listing = String::from_utf8_lossy(&listed.stdout).into_owned();
    // `file:line:column kind` → (line, kind)
    let sites: Vec<(String, String)> = listing
        .lines()
        .filter_map(|l| {
            let (at, kind) = l.rsplit_once(' ')?;
            let mut back = at.rsplitn(3, ':');
            let _column = back.next()?;
            Some((back.next()?.to_string(), kind.to_string()))
        })
        .collect();
    let want = [
        ("2", "overflow"),
        ("5", "divide"),
        ("9", "index"),
        ("11", "remainder"),
        ("12", "overflow"),
    ];
    assert_eq!(
        sites
            .iter()
            .map(|(l, k)| (l.as_str(), k.as_str()))
            .collect::<Vec<_>>(),
        want,
        "{listing}\n{}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let run = loft(&[os("--dev-soft-halt"), os("--interpret"), prog.as_os_str()]);
    let faults: Vec<String> = String::from_utf8_lossy(&run.stderr)
        .lines()
        .filter(|l| l.starts_with("soft-halt:"))
        .filter_map(|l| {
            let at = l.rsplit_once(" at ")?.1;
            let mut back = at.rsplitn(3, ':');
            let column = back.next()?;
            Some(format!(":{}:{column} ", back.next()?))
        })
        .collect();
    assert_eq!(faults.len(), 3, "the divide, the index and the remainder");
    for at in &faults {
        assert!(
            listing.contains(at.as_str()),
            "the run faults at {at}, which the listing does not name:\n{listing}"
        );
    }
    let _ = fa::remove_dir_all(&tmp);
}

/// `loft build` that finds no entry names the keys a package states it with, and they do: a
/// manifest that says `[library] entry` builds.
/// @falsified-at 71644e6b36 — it named `[package] entry`, which nothing reads
#[test]
fn a_build_without_an_entry_names_the_key_that_states_one() {
    let dir = std::env::temp_dir().join(format!("loft_build_entry_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("temp dir");
    let package = "[package]\nname = \"x\"\nversion = \"0.1.0\"\n";
    fa::write(dir.join("loft.toml"), package).expect("manifest");
    fa::write(dir.join("prog.loft"), "fn main() { println(\"hi\"); }\n").expect("program");
    let build = |args: &[&str]| {
        let out = loft::platform::process::harness_command(loft_bin())
            .args(args)
            .current_dir(&dir)
            .output()
            .expect("failed to invoke loft binary");
        (
            out.status.success(),
            String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned(),
        )
    };
    let (ok, said) = build(&["build"]);
    assert!(
        !ok && said.contains("entry `src/x.loft` not found")
            && said.contains("declaring [library] entry or [package] name"),
        "{said}"
    );
    let stated = format!("{package}\n[library]\nentry = \"prog.loft\"\n");
    fa::write(dir.join("loft.toml"), stated).expect("manifest");
    let (ok, said) = build(&["build"]);
    let _ = fa::remove_dir_all(&dir);
    assert!(ok && said.contains("loft build: prog.loft "), "{said}");
}
