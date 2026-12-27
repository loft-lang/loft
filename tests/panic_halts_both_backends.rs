// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `panic("msg")` must halt, report, and exit non-zero — on BOTH backends.
//!
//! It did not.  The native generator emits a real body only for the builtins it
//! special-cases; everything else with no `#rust` template falls through to
//! `fn n_x(..) {}` — an empty stub.  `n_panic` fell through, so on `--native`, which is
//! loft's DEFAULT backend, `panic()` printed nothing, halted nothing, and exited 0, while
//! `--interpret` printed the error and exited 1.  A four-line program was enough to show
//! it, and it silently defeated `loft-libs-net`'s `server::listen`, whose fatal-on-failed-
//! bind is the whole point of the call.
//!
//! Setting `had_fatal` the way the interpreter's `native.rs::n_panic` does is NOT enough
//! here: the generated `main` inspects that flag only after `n_main` returns, by which
//! point the program has run to completion past the panic.  Native has to report and exit
//! at the call site, which is what `RuntimeError::report_and_exit` does.
//!
//! Three separate properties, because each can regress alone and each hid part of the
//! original bug: the process STOPS, it exits NON-ZERO, and it SAYS why.
//!
//! The same stub-class also swallowed the whole `log_*` family — an audit of every
//! empty-bodied generated builtin turned up exactly two live cases, `panic` and the four
//! `log_*`, so both are guarded here.  (The other empty bodies are dead stubs whose calls
//! the generator lowers inline, and `yield_frame`, a documented native no-op.)

use loft::file_access as fa;
use std::path::PathBuf;

fn run(backend: &str, src: &str, tag: &str) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("loft_panic_{}_{tag}", std::process::id()));
    fa::create_dir_all(&dir).expect("mkdir");
    let path = dir.join("p.loft");
    fa::write(&path, src).expect("write");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .args([backend, path.to_str().unwrap()])
        .env("LOFT_TIMEOUT", "120")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("spawn loft");
    let _ = fa::remove_dir_all(&dir);
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// `src` built through the C backend with `-DLOFT_VERIFY`, the build that keeps the checks a
/// release build drops (@C179: a write into an exposed value is tested only there); answers
/// (exit code, stdout, stderr).
fn run_verify(src: &str, tag: &str) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("loft_panic_{}_{tag}", std::process::id()));
    fa::create_dir_all(&dir).expect("mkdir");
    let path = dir.join("p.loft");
    fa::write(&path, src).expect("write");
    let c = dir.join("p.c");
    let emit = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(&path)
        .output()
        .expect("spawn loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let exe = dir.join("p");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-w", "-DLOFT_VERIFY"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the verify build");
    let _ = fa::remove_dir_all(&dir);
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const SRC: &str = "fn main() {\n  println(\"before\");\n  panic(\"halt-marker\");\n  \
                   println(\"AFTER-PANIC\");\n}\n";

/// `rustc` is needed for the `--native` leg; skip cleanly where it is absent, like the
/// other native suites.
fn have_rustc() -> bool {
    loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
        && fa::exists(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/release"))
}

#[test]
fn panic_halts_reports_and_exits_nonzero_on_both_backends() {
    let mut legs = vec![("--interpret", run("--interpret", SRC, "i"))];
    if have_rustc() {
        legs.push(("--native", run("--native", SRC, "n")));
    } else {
        println!("panic_halts...: --native leg skipped (no rustc)");
    }

    for (backend, (code, stdout, stderr)) in &legs {
        // 1. It STOPS.  This is the property that actually matters and the one that was
        //    broken: native ran the whole program, printing the line after the panic.
        assert!(
            !stdout.contains("AFTER-PANIC"),
            "[{backend}] execution continued past panic() — it is not halting.\n\
             stdout: {stdout:?}"
        );
        assert!(
            stdout.contains("before"),
            "[{backend}] the program did not run at all; this test is not measuring what \
             it thinks.\nstdout: {stdout:?}"
        );
        // 2. It exits NON-ZERO.  Native exited 0, so a script or CI step would have read
        //    a fatal panic as success.
        assert_ne!(
            *code, 0,
            "[{backend}] panic() exited 0 — a caller cannot tell it failed.\n\
             stderr: {stderr}"
        );
        // 3. It SAYS why.  An exit code with no message leaves nothing to act on.
        assert!(
            stderr.contains("halt-marker"),
            "[{backend}] the panic message never reached stderr.\nstderr: {stderr}"
        );
    }

    // Parity: the two backends must agree, not merely each be non-vacuous.  The renderer
    // is shared (`RuntimeError::to_diag_entry` + `render_entry_pretty`), so the reported
    // line is identical; comparing it is what pins the sharing in place.
    if legs.len() == 2 {
        let line_of = |s: &str| {
            s.lines()
                .find(|l| l.contains("panic:"))
                .unwrap_or("<no panic line>")
                .to_string()
        };
        let (i_code, _, i_err) = &legs[0].1;
        let (n_code, _, n_err) = &legs[1].1;
        assert_eq!(
            line_of(i_err),
            line_of(n_err),
            "backends render panic() differently"
        );
        assert_eq!(i_code, n_code, "backends disagree on panic()'s exit code");
    }
}

/// `assert` was NOT part of the same defect — it is special-cased in the generator and
/// always halted on native.  Pinned here so a future consolidation of the two builtins
/// cannot quietly regress the one that worked while fixing the one that did not.
/// loft#1405 — a write to a value the program exposed reaches its author as a loft fault, not
/// as an internal assert, wherever it is tested: on the interpreter and in the C verify build.
/// A release C build does not test it (@C179: not writing an exposed value is the program's
/// contract — `tests/locked_writes.rs` pins that the release build writes).
///
/// `Store::read_only` is one flag for three different things — the const store, a worker
/// borrow, and a store the program pinned (`expose`) — and only the last is a mistake an author
/// can make and fix.  All three used to abort through the same `assert!` in
/// `Store::addr_mut`, so a two-line loft program exited 101 with `panicked at
/// src/store.rs:2893`, the store's internal `rec`/`fld` numbers, and an invitation to set
/// `RUST_BACKTRACE` — an internal invariant reaching a user through a user-visible
/// feature, the shape loft#760 and loft#1262 also were.
///
/// `(H-WriteLocked)` was never violated: it says a locked write is "never a silent
/// successful write", and a panic is not silent.  What was missing is the fault CHANNEL,
/// which is why this is a diagnostic guard and not a rule one.
///
/// The same three properties as the tests above, plus a fourth this fault owns: both
/// backends must say it the SAME way.  The message deliberately carries no lock origin —
/// that spells an internal store number which differs per backend (`store_nr=2`
/// interpreted, `store_nr=0` native), and putting it in the text would make one event
/// render two ways.
#[test]
fn a_write_to_a_user_locked_store_is_a_loft_fault_on_both_backends() {
    let src = "struct C { val: integer }\n\
               fn main() {\n  println(\"before\");\n  d = C { val: 5 };\n  \
               expose(1, d);\n  d.val = 99;\n  println(\"AFTER-WRITE\");\n}\n";
    let mut legs = vec![("--interpret", run("--interpret", src, "li"))];
    if have_rustc() {
        legs.push(("verify", run_verify(src, "lv")));
    } else {
        println!("a_write_to_a_user_locked_store...: verify leg skipped (no cc)");
    }

    let mut rendered: Vec<String> = Vec::new();
    for (backend, (code, stdout, stderr)) in &legs {
        // 1. It STOPS, and the program actually ran — without the second half a build
        //    that failed to start would pass every assertion below.
        assert!(
            !stdout.contains("AFTER-WRITE"),
            "[{backend}] execution continued past a write to a locked store.\n\
             stdout: {stdout:?}"
        );
        assert!(
            stdout.contains("before"),
            "[{backend}] the program did not run at all; this test is not measuring what \
             it thinks.\nstdout: {stdout:?}"
        );
        // 2. It exits NON-ZERO — and specifically NOT 101, which is what a Rust panic
        //    exits with.  101 here means the assert is back.
        assert_ne!(
            *code, 0,
            "[{backend}] a refused write exited 0.\nstderr: {stderr:?}"
        );
        assert_ne!(
            *code, 101,
            "[{backend}] exit 101 is a Rust panic, not a loft fault — the internal assert \
             in `Store::addr_mut` is reaching the author again.\nstderr: {stderr:?}"
        );
        // 3. It SAYS why, in loft's own voice and never in Rust's.
        assert!(
            stderr.contains("exposed to the host") && stderr.contains("release(tag, value)"),
            "[{backend}] the fault does not name the exposed value and its cure.\nstderr: {stderr:?}"
        );
        assert!(
            !stderr.contains("src/store.rs") && !stderr.contains("RUST_BACKTRACE"),
            "[{backend}] the author is being shown loft's internals.\nstderr: {stderr:?}"
        );
        // The fault's own report: a build's warnings (`exposed-write` names this very write
        // when the program is built) are not the event, and only the interpreter's run
        // carries its build's output on the same stream.
        rendered.push(
            stderr
                .lines()
                .skip_while(|l| !l.starts_with("error:"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    // 4. Both backends say it the same way (loft#1058's property, and the reason the lock
    //    origin is not in the message).
    if rendered.len() == 2 {
        assert_eq!(
            rendered[0], rendered[1],
            "the two backends render one event differently"
        );
    }
}

/// An `assert` that fails halts — and so does a loop past its `#bound`, which fails as one
/// does (`@FR-F-Bound`): the suite's cell for it runs its halts on the interpreter only.
#[test]
fn assert_still_halts_on_both_backends() {
    let src = "fn main() {\n  println(\"before\");\n  assert(1 == 2, \"assert-marker\");\n  \
               println(\"AFTER-ASSERT\");\n}\n";
    let bound = "fn main() {\n  n = 0;\n  #bound 3\n  while n < 4 { n += 1; }\n  \
                 println(\"AFTER-ASSERT\");\n}\n";
    let mut legs = vec![
        (
            "--interpret",
            "assert-marker",
            run("--interpret", src, "ai"),
        ),
        (
            "--interpret",
            "ran past its `#bound`",
            run("--interpret", bound, "bi"),
        ),
    ];
    if have_rustc() {
        legs.push(("--native", "assert-marker", run("--native", src, "an")));
        legs.push((
            "--native",
            "ran past its `#bound`",
            run("--native", bound, "bn"),
        ));
    }
    for (backend, marker, (code, stdout, stderr)) in &legs {
        assert!(
            !stdout.contains("AFTER-ASSERT"),
            "[{backend}] execution continued past a failed assert\nstdout: {stdout:?}"
        );
        assert_ne!(*code, 0, "[{backend}] failed assert exited 0");
        assert!(
            stderr.contains(marker),
            "[{backend}] the assert message never reached stderr.\nstderr: {stderr}"
        );
    }
}

/// `@FR-F-Bound` — a shipped build carries no `#bound` check: the C a `--ship` unit gets for a
/// marked loop is byte for byte the unmarked loop's (the marker's line left blank, so no line
/// number moves).  The development tier is the control: there the check is emitted, so the two
/// differ — without it, an emitter that ignored the marker everywhere would pass.
#[test]
fn a_bound_leaves_a_shipped_build_as_the_unmarked_loop() {
    let marked =
        "fn main() {\n  n = 0;\n  #bound 3\n  while n < 4 { n += 1; }\n  println(\"{n}\");\n}\n";
    let plain = marked.replace("#bound 3", "");
    let dir = std::env::temp_dir().join(format!("loft_bound_ship_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("mkdir");
    let emit = |src: &str, tag: &str, ship: bool| -> String {
        // One file name for both, so the unit's names agree.
        let sub = dir.join(tag);
        fa::create_dir_all(&sub).expect("mkdir");
        let prog = sub.join("p.loft");
        fa::write(&prog, src).expect("write prog");
        let out_c = sub.join("p.c");
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.args([
            "--native-emit",
            out_c.to_str().unwrap(),
            prog.to_str().unwrap(),
        ])
        .env("LOFT_NO_CACHE", "1")
        .env_remove("LOFT_RELEASE_PASS_PROBE");
        if ship {
            cmd.env("LOFT_RELEASE_PASS_PROBE", "1");
        }
        let out = cmd.output().expect("spawn loft");
        assert!(
            out.status.success(),
            "[{tag}] --native-emit failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        fa::read_to_string(&out_c).expect("read the emitted C")
    };
    assert_eq!(
        emit(marked, "ship-marked", true),
        emit(&plain, "ship-plain", true),
        "a shipped build carries a `#bound` check"
    );
    assert_ne!(
        emit(marked, "dev-marked", false),
        emit(&plain, "dev-plain", false),
        "the control: a development build emitted no `#bound` check"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// The C `--native-emit` writes for `src`, in the shipped tier or the development one.  One
/// file name for every program, so the unit's names agree.
fn emitted_c(dir: &std::path::Path, src: &str, tag: &str, ship: bool) -> String {
    let sub = dir.join(tag);
    fa::create_dir_all(&sub).expect("mkdir");
    let prog = sub.join("p.loft");
    fa::write(&prog, src).expect("write prog");
    let out_c = sub.join("p.c");
    let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    cmd.args([
        "--native-emit",
        out_c.to_str().unwrap(),
        prog.to_str().unwrap(),
    ])
    .env("LOFT_NO_CACHE", "1")
    .env_remove("LOFT_RELEASE_PASS_PROBE");
    if ship {
        cmd.env("LOFT_RELEASE_PASS_PROBE", "1");
    }
    let out = cmd.output().expect("spawn loft");
    assert!(
        out.status.success(),
        "[{tag}] --native-emit failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    fa::read_to_string(&out_c).expect("read the emitted C")
}

/// The C with every local's number taken out: `v7___work_3` and `v4___work_1` are one local
/// numbered apart, because a stripped condition minted variables the program without it
/// never had.  The numbers are no code.
fn without_local_numbers(c: &str) -> String {
    let mut out = String::with_capacity(c.len());
    let b = c.as_bytes();
    let mut i = 0;
    while i < b.len() {
        // `v<digits>_` at a word start, `__work_<digits>` / `__ref_<digits>` / `__vdb_<digits>`,
        // and a park slot's trailing `_<digits>`: each number becomes `N`.
        let word_start = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
        if word_start && b[i] == b'v' && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let mut j = i + 1;
            while b.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
            }
            if b.get(j) == Some(&b'_') {
                out.push_str("vN");
                i = j;
                continue;
            }
        }
        if b[i] == b'_' && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let mut j = i + 1;
            while b.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
            }
            out.push_str("_N");
            i = j;
            continue;
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

/// `@FR-E-Assert` (@C202) — a shipped build carries no assertion: the C a `--ship` unit gets
/// for a program with every form of one — a plain `assert`, one with a built message, one
/// calling a function, one formatting a text, a field's check, `assert_eq`, `assert_ne` and a
/// helper made of assertions — is the C of the program with those lines blank, up to the
/// numbers of its locals.  The development tier is the control: there every assertion is
/// emitted, so the two differ.
#[test]
fn a_shipped_build_carries_no_assertion() {
    let with = "struct P { x: integer }
struct Q { n: integer assert(n > 0, \"n must be positive\") }
fn mk(n: integer) -> P { P { x: n } }
fn check_all(v: vector<integer>) {
  for e in v {
    assert(e > 0, \"element {e}\");
  }
  assert_eq(len(v), 2, \"len\");
}
fn main() {
  a = 3;
  v = [1, 2];
  q = Q { n: 3 };
  q.n = 5;
  assert(a == 3, \"plain\");
  assert(a == 3, \"message {a}\");
  assert(mk(a).x == 3, \"call\");
  assert(\"{a}-{len(v)}\" == \"3-2\", \"text\");
  assert_eq(a + 1, 4, \"eq\");
  assert_ne(a, 4, \"ne\");
  check_all(v);
  println(\"{a} {q.n} {len(v)}\");
}
";
    let without: String = with
        .lines()
        .map(|l| {
            let t = l.trim_start();
            if t.starts_with("assert") || t == "check_all(v);" {
                String::new()
            } else {
                l.replace(" assert(n > 0, \"n must be positive\")", "")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let dir = std::env::temp_dir().join(format!("loft_assert_ship_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("mkdir");
    assert_eq!(
        without_local_numbers(&emitted_c(&dir, with, "ship-with", true)),
        without_local_numbers(&emitted_c(&dir, &without, "ship-without", true)),
        "a shipped build carries an assertion"
    );
    assert_ne!(
        without_local_numbers(&emitted_c(&dir, with, "dev-with", false)),
        without_local_numbers(&emitted_c(&dir, &without, "dev-without", false)),
        "the control: a development build emitted no assertion"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-E-Assert` (@C202) — what a shipped build may drop of an assertion is only what has no
/// effect: a condition that calls a function that prints keeps the call (the run prints in
/// every build) and loses only the halt; a helper call whose argument changes a collection
/// keeps the call.  A pure condition beside them is gone.
#[test]
fn a_shipped_build_keeps_the_effect_of_an_assertion() {
    let src = "fn costly(n: integer) -> boolean { println(\"costly ran\"); n >= 0 }
fn pop(v: &vector<integer>) -> integer { r = v[len(v) - 1] ?? 0; v.remove(len(v) - 1); r }
fn main() {
  n = 5;
  assert(costly(n), \"effect\");
  assert(n == 5, \"pure\");
  v = [7, 8];
  assert_eq(pop(v), 9, \"popped\");
  println(\"{len(v)}\");
}
";
    let dir = std::env::temp_dir().join(format!("loft_assert_effect_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("mkdir");
    let c = emitted_c(&dir, src, "ship", true);
    assert!(
        c.contains("n_costly(cx, "),
        "the effectful condition's call is gone"
    );
    assert!(
        c.contains("n_pop(cx, "),
        "the helper call's effectful argument is gone"
    );
    assert!(
        !c.contains("loft_assert(cx, "),
        "a shipped build still halts on an assertion"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Mark` (@C202, @C203) — a shipped build pays nothing for a loop marker: with `#bound`,
/// `#decreases` and `#ends` its C is the unmarked loops' (the marker lines blanked, so every
/// line keeps its number), each expression a call that would show if it ran.  A development
/// build is the control.  A measure with an effect keeps its call, as an assertion's condition
/// does.
#[test]
fn a_shipped_build_pays_nothing_for_a_loop_marker() {
    let with = "fn rounds(v: vector<integer>) -> integer { len(v) + 1 }
fn left(v: vector<integer>, i: integer) -> integer { len(v) - i }
fn loud(n: integer) -> integer { println(\"measured\"); n }
fn main() {
  v = [4, 5, 6];
  i = 0;
  s = 0;
  #bound rounds(v)
  while i < len(v) { s += v[i]; i += 1; }
  j = 0;
  #decreases left(v, j)
  while j < len(v) { s += v[j]; j += 1; }
  k = 0;
  #ends \"k reaches the vector's end\"
  while k < len(v) { s += v[k]; k += 1; }
  println(\"{s}\");
}
";
    let without: String = with
        .lines()
        .map(|l| {
            if l.trim_start().starts_with('#') {
                ""
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let dir = std::env::temp_dir().join(format!("loft_mark_ship_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("mkdir");
    assert_eq!(
        without_local_numbers(&emitted_c(&dir, with, "ship-with", true)),
        without_local_numbers(&emitted_c(&dir, &without, "ship-without", true)),
        "a shipped build pays for a loop marker"
    );
    assert_ne!(
        without_local_numbers(&emitted_c(&dir, with, "dev-with", false)),
        without_local_numbers(&emitted_c(&dir, &without, "dev-without", false)),
        "the control: a development build checked no marker"
    );
    let effect = with.replace("#decreases left(v, j)", "#decreases loud(left(v, j))");
    assert!(
        emitted_c(&dir, &effect, "ship-effect", true).contains("n_loud(cx, "),
        "a measure's effect is gone from a shipped build"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// `log_info` / `log_warn` / `log_error` / `log_fatal` must reach the log file on BOTH
/// backends.  They did not: a generated binary booted no logger at all, so every
/// structured log call was silently dropped on `--native` — measured at 2 records on
/// `--interpret` against 0 on `--native` with the same config.
///
/// Silent loss of diagnostics on the backend you actually deploy is the failure mode this
/// guards: nothing crashes, nothing is wrong in the output, the evidence just is not there.
///
/// Uses the DEFAULT config discovery (`log.conf` beside the program) rather than
/// `--log-conf`, deliberately — that flag goes to the loft driver, which a compiled binary
/// never sees, so a test built on it would pass on the interpreter and prove nothing about
/// native.  `LOFT_LOG_CONF` is the compiled-binary equivalent.
#[test]
fn log_family_writes_on_both_backends() {
    if !have_rustc() {
        println!("log_family_writes_on_both_backends: skipped (no rustc)");
        return;
    }
    let prog = "fn main() {\n  log_error(\"LOG-MARKER-E\");\n  log_warn(\"LOG-MARKER-W\");\n}\n";
    let conf = "[log]\nfile = log.txt\nlevel = warn\nproduction = false\n";

    let mut rendered = Vec::new();
    for (tag, backend) in [("li", "--interpret"), ("ln", "--native")] {
        let dir = std::env::temp_dir().join(format!("loft_logfam_{}_{tag}", std::process::id()));
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(&dir).expect("mkdir");
        fa::write(dir.join("p.loft"), prog).expect("write prog");
        fa::write(dir.join("log.conf"), conf).expect("write conf");
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .args([backend, dir.join("p.loft").to_str().unwrap()])
            .env("LOFT_TIMEOUT", "180")
            .current_dir(&dir)
            .output()
            .expect("spawn loft");
        let log = fa::read_to_string(dir.join("log.txt")).unwrap_or_default();
        assert!(
            log.contains("LOG-MARKER-E") && log.contains("LOG-MARKER-W"),
            "[{backend}] structured log records never reached log.txt — the log family is \
             a no-op on this backend.\nlog.txt: {log:?}\nstderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        // Strip the timestamp, and reduce every path token to its BASENAME. The two
        // legs run in separate directories (so the native build artifacts can't
        // collide), and what must agree is severity, source basename + line, and
        // message. Reducing to the basename — rather than string-replacing the
        // constructed dir — is deliberate: on Windows the record renders the path in
        // a form that need not be byte-identical to `dir.to_string_lossy()` (8.3 short
        // names, separator/casing differences), so the old replace silently failed to
        // strip and the two legs never compared equal.
        let stripped: Vec<String> = log
            .lines()
            .map(|l| {
                l.split_whitespace()
                    .skip(1) // the leading timestamp token
                    .map(|tok| match tok.rsplit(['/', '\\']).next() {
                        // A path token (`<dir>/p.loft:2`) collapses to `p.loft:2`;
                        // a token with no separator (severity, message) is unchanged.
                        Some(base) if tok.contains(['/', '\\']) => base.to_string(),
                        _ => tok.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        rendered.push(stripped);
        let _ = fa::remove_dir_all(&dir);
    }
    assert_eq!(
        rendered[0], rendered[1],
        "the backends write DIFFERENT log records for the same program"
    );
}

/// @C66 — production mode logs the fault and CONTINUES — on both backends (loft#1263).
///
/// Falsified by hand (2026-09-29): with `runtime_error::logged_in_production` answering
/// `false` (production treated as development), the `--interpret/panic` cell stops after
/// `BEFORE` and this test fails.
///
/// `production = true` is documented to turn `panic()` into a fatal log entry and a failing
/// `assert()` into an error entry, with execution carrying on, "useful for long-running
/// services where a single error should not bring everything down"
/// (`DESIGN_DECISIONS.md § C66`).  It was implemented for the interpreter only: on
/// `--native` the panic aborted, the log stayed empty, and the statements after it never
/// ran — the exact outcome the feature exists to prevent, on the backend a user reaches by
/// typing `loft`.
///
/// The coverage that existed could not see it, and how is worth keeping: `runtime_logging.rs`
/// exercises production mode on `--interpret` only, and the rows above exercise both backends
/// with `production = false`.  Each axis was covered and the PAIR was not.
///
/// The halting rows above are this one's control.  Without them a `panic` that had become a
/// no-op again — which is what shipped once already, and is what the module header is about
/// — would satisfy every assertion here.
#[test]
fn production_mode_logs_and_continues_on_both_backends() {
    if !have_rustc() {
        println!("production_mode_logs_and_continues_on_both_backends: skipped (no rustc)");
        return;
    }
    let conf = "[log]\nfile = log.txt\nlevel = info\nproduction = true\n";
    // Both halting builtins, because they reach the same decision by different routes and
    // the native generator emits a separate body for each — and the two type facts that rest
    // on them (`@FR-N-Guard`'s assert, `@FR-N-Present`'s `x!`): in production what they proved
    // may be absent after the report, and the program goes on with it (@C66, owner 2026-11-30).
    // The fourth field is a stdout fragment the run must print ("" when the first three say it).
    for (what, prog, want_label, want_out) in [
        (
            "panic",
            "fn main() {\n  println(\"BEFORE\");\n  panic(\"boom\");\n  println(\"AFTER\");\n}\n",
            "[user_panic]",
            "",
        ),
        (
            "assert",
            "fn main() {\n  println(\"BEFORE\");\n  assert(1 == 2, \"bad\");\n  \
             println(\"AFTER\");\n}\n",
            "[assertion_failed]",
            "",
        ),
        (
            "assert-narrowed",
            "fn shout(s: text) -> text { if s == null { \"absent\" } else { \"{s}!\" } }\n\
             fn greet(name: text?) -> text {\n  assert(name != null, \"a name\");\n  shout(name)\n}\n\
             fn main() {\n  println(greet(null));\n  println(\"AFTER\");\n}\n",
            "[assertion_failed]",
            "absent\nAFTER",
        ),
        (
            "bound",
            "fn main() {\n  n = 0;\n  #bound 2\n  while n < 4 { n += 1; }\n  \
             println(\"AFTER {n}\");\n}\n",
            "[assertion_failed]",
            "AFTER 4",
        ),
        (
            // `@FR-F-Decreases` (@C203): the measure stays at 2 in the third round; production
            // logs that and the loop goes on to its own end.
            "decreases",
            "fn main() {\n  v = [1, 2, 3];\n  i = 0;\n  #decreases len(v) - i\n  \
             while i < len(v) {\n    if v[i] == 2 { v[i] = 0; } else { i += 1; }\n  }\n  \
             println(\"AFTER {i}\");\n}\n",
            "[assertion_failed]",
            "AFTER 3",
        ),
        (
            "present",
            "fn pick(n: integer) -> integer? { if n == 1 { 5 } else { null } }\n\
             fn main() {\n  d = pick(0)!;\n  println(\"AFTER {d}\");\n}\n",
            "[user_panic]",
            "AFTER null",
        ),
    ] {
        let mut rendered = Vec::new();
        for (tag, backend) in [("pi", "--interpret"), ("pn", "--native")] {
            let dir =
                std::env::temp_dir().join(format!("loft_prod_{}_{what}_{tag}", std::process::id()));
            let _ = fa::remove_dir_all(&dir);
            fa::create_dir_all(&dir).expect("mkdir");
            fa::write(dir.join("p.loft"), prog).expect("write prog");
            fa::write(dir.join("log.conf"), conf).expect("write conf");
            let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
                .args([backend, dir.join("p.loft").to_str().unwrap()])
                .env("LOFT_TIMEOUT", "180")
                .current_dir(&dir)
                .output()
                .expect("spawn loft");
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let log = fa::read_to_string(dir.join("log.txt")).unwrap_or_default();

            // 1. It CONTINUED.  This is the property the feature exists for, and the one
            //    `--native` did not have.
            assert!(
                stdout.contains("AFTER"),
                "[{backend}/{what}] production must continue past the fault; \
                 stdout: {stdout:?}\nstderr: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                stdout.contains(want_out),
                "[{backend}/{what}] production goes on with the guarded value absent, which \
                 the program must see as absent: want {want_out:?} in stdout {stdout:?}"
            );
            // 2. It SAID so.  An empty log file looks like a program with nothing to say.
            assert!(
                log.contains(want_label),
                "[{backend}/{what}] no {want_label} record reached the log — production \
                 mode was read and not honoured.\nlog: {log:?}"
            );
            // 3. The fault still COUNTED.  Production changes when the program stops, not
            //    whether the run failed.
            assert_eq!(
                out.status.code().unwrap_or(-1),
                1,
                "[{backend}/{what}] a logged fault must still exit non-zero"
            );

            // Same normalisation as `log_family_writes_on_both_backends`: drop the
            // timestamp and reduce every path token to its basename, since the two legs
            // run in separate directories.
            rendered.push(
                log.lines()
                    .map(|l| {
                        l.split_whitespace()
                            .skip(1)
                            .map(|tok| match tok.rsplit(['/', '\\']).next() {
                                Some(base) if tok.contains(['/', '\\']) => base.to_string(),
                                _ => tok.to_string(),
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect::<Vec<_>>(),
            );
            let _ = fa::remove_dir_all(&dir);
        }
        assert_eq!(
            rendered[0], rendered[1],
            "[{what}] the backends write DIFFERENT production records for the same program"
        );
    }
}

/// `@FR-F-Rec`, @C80 (loft#3146) — a call past the depth cap stops a production run too, and is
/// logged, on both backends.  The call was never made, so its caller has no answer to go on with.
///
/// @falsified-at: 7a55ad76c6 — on `--interpret` the integer program printed `AFTER 19998` and the
///   text one panicked in `allocation.rs`; on `--native` no `[stack_overflow]` record was written.
/// CHANNEL: standard output, the log and the exit code.  Axes: what the function answers (an
///   integer, a text, a record through a function value) and the call in a `par` worker.
#[test]
fn a_call_past_the_depth_cap_stops_a_production_run_on_both_backends() {
    if !have_rustc() {
        println!("a_call_past_the_depth_cap_stops_a_production_run: skipped (no rustc)");
        return;
    }
    let conf = "[log]\nfile = log.txt\nlevel = info\nproduction = true\n";
    for (what, prog) in [
        (
            "integer",
            "fn deep(n: integer) -> integer { deep(n + 1) + 1 }\n\
             fn main() { println(\"BEFORE\"); println(\"AFTER {deep(0)}\"); }\n",
        ),
        (
            "text",
            "fn deep(n: integer) -> text { \"x\" + deep(n + 1) }\n\
             fn main() { println(\"BEFORE\"); println(\"AFTER {len(deep(0))}\"); }\n",
        ),
        (
            "record",
            "fn deep(n: integer) -> R { g = deep; r = g(n + 1); r.n += 1; r }\n\
             struct R { t: text, n: integer }\n\
             fn main() { println(\"BEFORE\"); r = deep(0); println(\"AFTER {r.n}\"); }\n",
        ),
        (
            "worker",
            "fn deep(n: integer) -> integer { deep(n + 1) + 1 }\n\
             fn main() {\n  println(\"BEFORE\");\n  t = 0;\n  v = [1, 2, 3];\n  \
             for x in v par(r = deep(x), 2) { t += r; }\n  println(\"AFTER {t}\");\n}\n",
        ),
    ] {
        for (tag, backend) in [("oi", "--interpret"), ("on", "--native")] {
            let dir =
                std::env::temp_dir().join(format!("loft_deep_{}_{what}_{tag}", std::process::id()));
            let _ = fa::remove_dir_all(&dir);
            fa::create_dir_all(&dir).expect("mkdir");
            fa::write(dir.join("p.loft"), prog).expect("write prog");
            fa::write(dir.join("log.conf"), conf).expect("write conf");
            let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
                .args([backend, dir.join("p.loft").to_str().unwrap()])
                .env("LOFT_TIMEOUT", "180")
                .current_dir(&dir)
                .output()
                .expect("spawn loft");
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            let log = fa::read_to_string(dir.join("log.txt")).unwrap_or_default();
            assert!(
                stdout.contains("BEFORE") && !stdout.contains("AFTER"),
                "[{backend}/{what}] the run stops at the call; stdout: {stdout:?}\nstderr: {stderr}"
            );
            assert!(
                stderr.contains("error: call stack overflow — exceeded 10000 stack frames"),
                "[{backend}/{what}] the run says why it stopped; stderr: {stderr}"
            );
            assert_eq!(out.status.code(), Some(1), "[{backend}/{what}] {stderr}");
            assert!(
                log.lines().any(|l| l.contains(" FATAL ")
                    && l.contains("p.loft:1 ")
                    && l.ends_with(
                        "[stack_overflow] call stack overflow — exceeded 10000 stack frames"
                    )),
                "[{backend}/{what}] the overflow is logged at the function it ran in; log: {log:?}"
            );
            let _ = fa::remove_dir_all(&dir);
        }
    }
}

/// @C66, @C80, `@FR-H-FreeTwice` — an INTERNAL error never stops a production run either: a
/// store freed twice (a defect in the compiler) halts a development run and a test, and in
/// production is logged (`[store_freed_twice]`), refused, and the program goes on — on both
/// backends.  The C runtime's `loft_refree_fail` exited in production too, while the
/// interpreter's `raise_runtime` logged and continued.
///
/// No program reaches a re-free on its own, so the run forces one: `LOFT_NO_FNREF_STAND_DOWN=1`
/// restores a defect that releases a closure record twice (@PLN239 P1c, probe `confine/c1`).
/// The development leg is the control that the switch still forces it: should the switch stop
/// doing so, that leg fails rather than this test passing with nothing to refuse.
///
/// @falsified-at: 2026-12-05 — the build before the fix (`loft_refree_fail` without its
///   production branch) stops the native production leg before `after`: "error: a store was
///   freed twice: store #2", exit 1, nothing printed.
#[test]
fn a_store_freed_twice_stops_development_and_is_logged_in_production_on_both_backends() {
    if !have_rustc() {
        println!("a_store_freed_twice_…: skipped (no rustc)");
        return;
    }
    let prog = "fn run() -> integer {\n  count = 0;\n  v = [1, 2];\n  \
                f = fn() -> integer { count += 1; v += [count]; len(v) };\n  \
                a = f();\n  b = f();\n  a + b\n}\n\
                fn main() {\n  println(\"got {run()}\");\n  println(\"after\");\n}\n";
    for (tag, backend) in [("pi", "--interpret"), ("pn", "--native")] {
        for production in [false, true] {
            let dir = std::env::temp_dir().join(format!(
                "loft_refree_{}_{tag}_{production}",
                std::process::id()
            ));
            let _ = fa::remove_dir_all(&dir);
            fa::create_dir_all(&dir).expect("mkdir");
            fa::write(dir.join("p.loft"), prog).expect("write prog");
            fa::write(
                dir.join("log.conf"),
                format!("[log]\nfile = log.txt\nlevel = info\nproduction = {production}\n"),
            )
            .expect("write conf");
            let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
                .args([backend, dir.join("p.loft").to_str().unwrap()])
                .env("LOFT_TIMEOUT", "180")
                .env("LOFT_NO_FNREF_STAND_DOWN", "1")
                .current_dir(&dir)
                .output()
                .expect("spawn loft");
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            let log = fa::read_to_string(dir.join("log.txt")).unwrap_or_default();
            let _ = fa::remove_dir_all(&dir);
            // A fault, in either mode: the run fails.
            assert_eq!(
                out.status.code().unwrap_or(-1),
                1,
                "[{backend} production={production}]"
            );
            if production {
                // a + b = 3 + 4, hand-computed: the run went past the re-free and on.
                assert_eq!(
                    stdout, "got 7\nafter\n",
                    "[{backend}] production must continue past the re-free; stderr: {stderr:?}"
                );
                assert!(
                    log.contains("[store_freed_twice]"),
                    "[{backend}] production must log the re-free; log: {log:?}"
                );
            } else {
                assert!(
                    stderr.contains("a store was freed twice") && !stdout.contains("after"),
                    "[{backend}] development must stop at the re-free (if it does not, the \
                     forcing switch no longer forces one); stdout: {stdout:?} stderr: {stderr:?}"
                );
            }
        }
    }
}

/// The programs of the two tests below: a check that fails for one row, in every form a worker
/// is started in.  Each is (name, source, what a production run prints).
const FAILS_IN_A_WORKER: [(&str, &str, &str); 7] = [
    (
        "integer",
        "fn chk(n: integer) -> integer { assert(n != 3, \"three\"); n }\n\
         fn main() { v = [1, 2, 3, 4]; t = 0; for x in v par(r = chk(x), 4) { t += r; } println(\"sum {t}\"); }\n",
        "sum 10\n",
    ),
    (
        "text",
        "fn chk(n: integer) -> text { assert(n != 3, \"three\"); \"{n}\" }\n\
         fn main() { v = [1, 2, 3, 4]; t = \"\"; for x in v par(r = chk(x), 4) { t += r; } println(t); }\n",
        "1234\n",
    ),
    (
        "record",
        "struct R { n: integer }\n\
         fn chk(n: integer) -> R { assert(n != 3, \"three\"); R { n: n } }\n\
         fn main() { v = [1, 2, 3, 4]; t = 0; for x in v par(r = chk(x), 4) { t += r.n; } println(\"sum {t}\"); }\n",
        "sum 10\n",
    ),
    (
        "discard",
        "fn chk(n: integer) -> integer { assert(n != 3, \"three\"); n }\n\
         fn main() { v = [1, 2, 3, 4]; for x in v par(r = chk(x), 4) { } println(\"after\"); }\n",
        "after\n",
    ),
    (
        "arm",
        "fn chk(n: integer) { assert(n != 3, \"three\"); }\n\
         fn main() { parallel { chk(3); chk(4); } println(\"after\"); }\n",
        "after\n",
    ),
    (
        "nested",
        "fn chk(n: integer) -> integer { assert(n != 3, \"three\"); n }\n\
         fn row(n: integer) -> integer { v = [n, n + 1]; t = 0; for x in v par(r = chk(x), 2) { t += r; } t }\n\
         fn main() { v = [1, 3, 5]; t = 0; for x in v par(r = row(x), 3) { t += r; } println(\"sum {t}\"); }\n",
        "sum 21\n",
    ),
    (
        "starter",
        "fn chk(n: integer) -> integer { n }\n\
         fn main() { v = [1, 2, 3, 4]; t = 0; for x in v par(r = chk(x), 4) { t += r; } assert(t != 10, \"three\"); println(\"sum {t}\"); }\n",
        "sum 10\n",
    ),
];

/// A program none of whose checks fails, with a `par` and arms: it must exit 0.
const HOLDS_IN_A_WORKER: &str = "fn chk(n: integer) -> integer { assert(n != 9, \"nine\"); n }\n\
     fn main() { v = [1, 2, 3, 4]; t = 0; for x in v par(r = chk(x), 4) { t += r; } parallel { chk(1); chk(2); } println(\"sum {t}\"); }\n";

/// loft#3046 — a production run goes on past
/// a check that fails and exits 1, wherever the check ran: in the starter, a `par` worker, an
/// arm, or a worker's own `par`.  The program prints all it computes, and a run without a
/// failed check exits 0.
///
/// @falsified-at: 3443e66227 — on `--interpret` every form but `starter` exited 0.
#[test]
fn a_check_that_fails_in_a_worker_makes_a_production_run_exit_1_on_both_backends() {
    for backend in ["--interpret", "--native"] {
        let production = |src: &str, tag: &str| {
            let dir = std::env::temp_dir().join(format!("loft_wprod_{}_{tag}", std::process::id()));
            fa::create_dir_all(&dir).expect("mkdir");
            let path = dir.join("p.loft");
            fa::write(&path, src).expect("write");
            let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
                .args([backend, "--production", path.to_str().unwrap()])
                .env("LOFT_TIMEOUT", "120")
                .output()
                .expect("spawn loft");
            let _ = fa::remove_dir_all(&dir);
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
            )
        };
        for (name, src, prints) in FAILS_IN_A_WORKER {
            assert_eq!(
                production(src, name),
                (Some(1), prints.to_string()),
                "{backend} {name}"
            );
        }
        assert_eq!(
            production(HOLDS_IN_A_WORKER, "holds"),
            (Some(0), "sum 10\n".to_string()),
            "{backend}: no check failed"
        );
    }
}

/// loft#1053, loft#3047 — outside production the same checks stop the whole program with the
/// check's message and exit 1, whatever the worker was to return: a call that halted has no
/// result to read.
///
/// @falsified-at: 3443e66227 — `text` ended in a SIGSEGV on `--interpret`.
#[test]
fn a_check_that_fails_in_a_worker_stops_the_program_on_both_backends() {
    for backend in ["--interpret", "--native"] {
        for (name, src, _) in FAILS_IN_A_WORKER {
            let (code, out, err) = run(backend, src, &format!("wdev_{name}"));
            assert!(
                code == 1 && out.is_empty() && err.contains("assertion failed: three"),
                "{backend} {name}: ({code})\n{out}\n{err}"
            );
        }
    }
}

/// `exit(code)` is the program's own verdict (@PLN179 finding 009): it ends the program with
/// `code` as the status, says nothing, and keeps what was printed — on BOTH backends, and
/// from inside a method called in a loop, where the interpreter's halt is a dispatch-loop
/// stop and the native's is a `process::exit` at the call site.  Three properties apart, as
/// above: it STOPS (nothing after it runs), the status is the CODE (and one byte of it, as a
/// shell sees `exit 300`), and it is SILENT (no diagnostic for a verdict that is not a fault).
/// `exit(0)` is the fourth cell: a halt that is also a success.
#[test]
fn exit_ends_the_program_with_its_code_silently_on_both_backends() {
    const SRC: &str = "struct Acc { n: integer }\n\
                       fn step(self: Acc, i: integer) {\n  self.n += i;\n  \
                       if self.n > 5 { print(\"stopping at {i}\"); exit(arguments()[0] as integer ?? 1); }\n}\n\
                       fn main() {\n  a = Acc { n: 0 };\n  for i in 1..100 { a.step(i); }\n  \
                       println(\"AFTER-EXIT\");\n}\n";
    let run_with = |backend: &str, code: &str, tag: &str| {
        let dir = std::env::temp_dir().join(format!("loft_exit_{}_{tag}", std::process::id()));
        fa::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("p.loft");
        fa::write(&path, SRC).expect("write");
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .args([backend, path.to_str().unwrap(), code])
            .env("LOFT_TIMEOUT", "120")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("spawn loft");
        let _ = fa::remove_dir_all(&dir);
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let mut backends = vec!["--interpret"];
    if have_rustc() {
        backends.push("--native");
    } else {
        println!("exit_ends...: --native leg skipped (no rustc)");
    }
    // (asked, the status a shell sees) — 300 is 44 and -1 is 255 after the one byte a status
    // holds, on Windows too, whose statuses are 32 bits wide.
    for (asked, status) in [("3", 3), ("0", 0), ("300", 44), ("-1", 255)] {
        for backend in &backends {
            let (code, stdout, stderr) =
                run_with(backend, asked, &format!("{asked}{}", &backend[2..3]));
            assert!(
                !stdout.contains("AFTER-EXIT"),
                "[{backend} exit({asked})] execution continued past exit().\nstdout: {stdout:?}"
            );
            assert_eq!(
                stdout, "stopping at 3",
                "[{backend} exit({asked})] what was printed before exit() must reach stdout, flushed, and nothing after it"
            );
            assert_eq!(
                code, status,
                "[{backend} exit({asked})] the process status is not the code asked for.\nstderr: {stderr}"
            );
            assert_eq!(
                stderr, "",
                "[{backend} exit({asked})] exit() is a verdict, not a fault: nothing goes to stderr"
            );
        }
    }
}

/// @PLN179 finding 019 — `x ?? exit(5)` and `x ?? panic("…")` halt when the subject is null,
/// on both backends, and the value is the subject's when it is not: a call that never
/// returns is a `??` default, as `?? return` is.  The present arms print first, so a run
/// that halts without them would be a different defect.
#[test]
fn a_halting_call_is_a_coalesce_default() {
    const SRC: &str = "fn version(s: text) -> integer? { if s == \"\" { return null; } 7 }\n\
                       fn main() {\n  a = version(\"x\") ?? exit(3);\n  print(\"a={a} \");\n  \
                       t: text? = null;\n  if len(arguments()) > 0 { t = \"set\"; }\n  \
                       u = t ?? panic(\"no t\");\n  print(\"u={u} \");\n  \
                       b = version(\"\") ?? exit(5);\n  println(\"AFTER {b}\");\n}\n";
    let run_with = |backend: &str, arg: &[&str], tag: &str| {
        let dir = std::env::temp_dir().join(format!("loft_ncc_{}_{tag}", std::process::id()));
        fa::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("p.loft");
        fa::write(&path, SRC).expect("write");
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .args([backend, path.to_str().unwrap()])
            .args(arg)
            .env("LOFT_TIMEOUT", "120")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("spawn loft");
        let _ = fa::remove_dir_all(&dir);
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let mut backends = vec!["--interpret"];
    if have_rustc() {
        backends.push("--native");
    }
    for backend in &backends {
        // Present, present, absent: the third `??` exits with 5 after the two prints.
        let (code, stdout, stderr) = run_with(backend, &["x"], &backend[2..3]);
        assert_eq!(
            (code, stdout.as_str()),
            (5, "a=7 u=set "),
            "[{backend}] `?? exit(5)` on a null subject must halt with 5 after the present arms.\nstderr: {stderr}"
        );
        assert!(
            !stdout.contains("AFTER"),
            "[{backend}] execution continued past `?? exit`"
        );
        // Present, absent: `?? panic` halts with the panic's own report and status 1.
        let (code, stdout, stderr) = run_with(backend, &[], &format!("p{}", &backend[2..3]));
        assert_eq!(
            code, 1,
            "[{backend}] `?? panic` must halt with 1.\nstderr: {stderr}"
        );
        assert_eq!(
            stdout, "a=7 ",
            "[{backend}] the present arm before the panic prints, nothing after"
        );
        assert!(
            stderr.contains("no t"),
            "[{backend}] the panic's message reaches stderr: {stderr}"
        );
    }
}

/// `src` run as `loft <args…> p.loft` with the exit leak report armed on both backends
/// (`LOFT_NATIVE_LEAK_CHECK` asks the C binary; the interpreter always reports); answers
/// (exit code, stdout, stderr).
fn run_leak_checked(args: &[&str], src: &str, tag: &str) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("loft_teardown_{}_{tag}", std::process::id()));
    fa::create_dir_all(&dir).expect("mkdir");
    let path = dir.join("p.loft");
    fa::write(&path, src).expect("write");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .args(args)
        .arg(&path)
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_NATIVE_LEAK_CHECK", "1")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("spawn loft");
    let _ = fa::remove_dir_all(&dir);
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A lazy driver whose frames hold a store and a text when it faults, two hundred times: each
/// fault ends the driver call, the program goes on, and the next fetch inserts.
const DRIVER_FAULTS: &str = r#"
struct Row { id: integer, nm: text }
struct Big { v: vector<integer> }
struct World { rows: hash<Row[id]> = [] }
fn lazy_fetch(coll: hash<Row[id]>, source: text, key_int: integer, key_text: text) -> integer {
  mine = "driver {key_int} {source}";
  b = Big { v: [for i in 0..100 { i }] };
  assert(key_int != 1, "driver faults holding {mine} {len(b.v)}");
  coll += [Row { id: key_int, nm: "ok-{key_int}" }];
  1
}
fn main() {
  w = World { };
  _ = store_bind_lazy(w.rows, "duckdb:teardown");
  misses = 0;
  for _i in 0..200 { if w.rows[1] == null { misses += 1; } }
  two = w.rows[2];
  println("{misses} {two.nm}");
}
"#;

/// `@C196` — a fault that abandons a lazy driver call releases, at that call's end, every store
/// the call made and did not free: teardown, as a process exit is, and no run-time decision
/// about an owner.  On a build without the release the abandoned frames' stores outlive them:
/// two hundred `Big` stores at the program's exit, a leak the exit report names.  The test
/// runner's half is `tests/c_emit.rs`
/// (`a_halted_c_test_releases_the_stores_its_frames_made`).
///
/// @falsified-at fb0a76340e + this change and the C driver sweep (`loft_lazy.h`, the store loop
/// after the `setjmp`) disabled: `200 stores not freed at program exit: kt=103 Big×200` on
/// `--native`; with `lazy_watch_end`'s free loop disabled, the same on `--interpret`.
#[test]
fn a_fault_releases_what_the_abandoned_call_made_on_both_backends() {
    let mut backends = vec!["--interpret"];
    if have_rustc() {
        backends.push("--native");
    }
    for backend in &backends {
        let (code, stdout, stderr) = run_leak_checked(&[*backend], DRIVER_FAULTS, "drv");
        assert!(
            code == 0 && stdout.contains("200 ok-2"),
            "[{backend}] driver program: exit {code}\nstdout: {stdout}\nstderr: {stderr}"
        );
        assert!(
            !stderr.contains("not freed"),
            "[{backend}] a contained driver fault left its stores behind\nstderr: {stderr}"
        );
    }
}
