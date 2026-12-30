// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Plan-07 phase 4 production-mode tests.
//!
//! Asserts the production-mode log-and-continue contract from
//! [`DESIGN_DECISIONS.md § C66`](../doc/claude/DESIGN_DECISIONS_FAILURE.md#c66--production-loft-programs-never-abort-on-user-attributable-edge-cases-development-may-halt):
//! when the loft binary is invoked with `--production` and a logger
//! is attached, runtime fault sites (panic / assert / div / mod /
//! vec OOB / text OOB / null deref / narrow cast / stack overflow)
//! MUST log the typed event AND let execution continue with the
//! existing silent sentinel — they MUST NOT halt mid-program.
//!
//! Each cell:
//! - writes a loft script to a tempdir
//! - drops a `log.conf` beside it pointing at a known `log.txt` path
//! - invokes `loft --interpret --production <script>`
//! - asserts post-fault stdout reached (program continued past the
//!   fault site)
//! - asserts the log file contains the expected runtime-event entry
//!   shape (`[<kind_label>] <description>`)
//! - asserts the process exits 1 (had_fatal still triggers exit 1
//!   so the host knows something bad happened — the program
//!   completed without halt, then exits at end)
//!
//! Dev-mode behaviour (halt + render) is covered separately by
//! `tests/runtime_errors.rs`.

use loft::file_access as fa;

fn loft_bin() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

fn workspace_root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Set up a tempdir + script + log.conf for a production-mode run.
/// Returns (script_path, log_path).  The log.conf points at the
/// log_path so we can inspect captured entries afterwards.
fn setup_prod_run(name: &str, source: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "loft_prod_{}_{}_{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fa::create_dir_all(&dir).expect("create tempdir");
    let script_path = dir.join(format!("{name}.loft"));
    fa::write(&script_path, source).expect("write script");
    let log_path = dir.join("log.txt");
    let conf = format!("[log]\nfile = {}\nlevel = info\n", log_path.display());
    fa::write(dir.join("log.conf"), conf).expect("write log.conf");
    (script_path, log_path)
}

/// Run a script under `--interpret --production` and return
/// (stdout, stderr, exit-code, captured-log).
fn run_prod(name: &str, source: &str) -> (String, String, Option<i32>, String) {
    let (script_path, log_path) = setup_prod_run(name, source);
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg("--production")
        .arg(&script_path)
        .current_dir(workspace_root())
        .output()
        .expect("invoke loft binary");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let log = fa::read_to_string(&log_path).unwrap_or_default();
    let _ = fa::remove_dir_all(script_path.parent().unwrap());
    (stdout, stderr, out.status.code(), log)
}

/// Production: `panic("msg")` logs Fatal + continues + exits 1
/// (had_fatal).  Pre-panic stdout reaches; post-panic stdout
/// also reaches because the program continues past the panic call.
#[test]
fn prod_user_panic_logs_and_continues() {
    let source = "\
fn main() {
  print(\"before\\n\");
  panic(\"boom\");
  print(\"after\\n\");
}
";
    let (stdout, _stderr, code, log) = run_prod("user_panic", source);
    assert_eq!(code, Some(1), "had_fatal should still exit 1");
    assert!(
        stdout.contains("before"),
        "pre-panic stdout missing; got {stdout:?}"
    );
    assert!(
        stdout.contains("after"),
        "production must continue past panic; post-panic stdout missing; got {stdout:?}"
    );
    assert!(
        log.contains("FATAL") && log.contains("[user_panic]") && log.contains("boom"),
        "log missing user_panic Fatal entry; got {log:?}"
    );
}

/// Production: failed `assert(false, "msg")` logs Error + continues + exits 1.
#[test]
fn prod_assertion_failed_logs_and_continues() {
    let source = "\
fn main() {
  print(\"before\\n\");
  assert(2 + 2 == 5, \"math is broken\");
  print(\"after\\n\");
}
";
    let (stdout, _stderr, code, log) = run_prod("assertion_failed", source);
    assert_eq!(code, Some(1), "had_fatal should still exit 1");
    assert!(stdout.contains("before"));
    assert!(
        stdout.contains("after"),
        "production must continue past failed assert; got {stdout:?}"
    );
    assert!(
        log.contains("ERROR")
            && log.contains("[assertion_failed]")
            && log.contains("math is broken"),
        "log missing assertion_failed Error entry; got {log:?}"
    );
}

/// C80 / E-Uncomp: an UNGUARDED integer `/` by zero is a recoverable
/// calculation fault — it logs a Warn (the "no guard" report) + returns the
/// null sentinel + CONTINUES, mode-independently (exit 0, like OOB below).  A
/// `?? null` / null-check guard would emit the silent `*Nullable` op instead.
#[test]
fn prod_divide_by_zero_logs_and_continues() {
    let source = "\
fn main() {
  print(\"before\\n\");
  a = 10;
  b = 0;
  c = a / b;
  print(\"after\\n\");
}
";
    let (stdout, _stderr, code, log) = run_prod("divide_by_zero", source);
    assert_eq!(code, Some(0), "recoverable div-by-zero should exit 0 (C80)");
    assert!(stdout.contains("before"));
    assert!(
        stdout.contains("after"),
        "must continue past divide-by-zero; got {stdout:?}"
    );
    assert!(
        log.contains("WARN") && log.contains("[divide_by_zero]"),
        "unguarded div-by-zero must report a Warn log; got {log:?}"
    );
}

/// loft#984 — a value outside a DECLARED range reaching the slot at run time takes the
/// slot's default (the lowest value in range, or null where the slot admits it) and reports
/// a Warn, on the same recoverable channel as div-by-zero above: the run continues and
/// exits 0.  The value the program computed is not the value the slot holds, so it is
/// reported; it is not a halt, because one degraded value never stops the rest (C80).
///
/// The one seam such a value reaches at run time is the slot's own arithmetic stepping past
/// its range (`+=`, C85's overflow edge): a plain store of an unranged value — `v = n` —
/// is refused at compile time for a `limit` slot exactly as for `u8` since loft#1593, and
/// a refused program exits 1 before any log line exists.
#[test]
fn prod_range_defaulted_logs_and_continues() {
    let source = "\
fn main() {
  print(\"before\\n\");
  v: integer limit(10, 20) = 12;
  n = 87;
  v += n;
  print(\"v={v}\\n\");
  print(\"after\\n\");
}
";
    let (stdout, _stderr, code, log) = run_prod("range_defaulted", source);
    assert_eq!(
        code,
        Some(0),
        "a defaulted store is recoverable — exit 0 (C80)"
    );
    assert!(stdout.contains("before"));
    assert!(
        stdout.contains("v=10"),
        "the slot takes the LOWEST value in its range, not zero; got {stdout:?}"
    );
    assert!(
        stdout.contains("after"),
        "must continue past the defaulted store; got {stdout:?}"
    );
    assert!(
        log.contains("WARN") && log.contains("[range_defaulted]"),
        "an out-of-range write must report a Warn log; got {log:?}"
    );
}

/// `@FR-E-Report`: "a store with an `else` reports nothing (the arm owns the failure)" — a
/// narrow slot's `range_defaulted` included.  The slot still takes its default and the arm
/// runs; only the log line goes.  Axes moved: the place (a local, a struct field, a vector
/// element), the slot (`u8`, `i8`, a `limit` range whose default is its LOWEST value, not 0),
/// how the value misses (above, below, a null from an overflowing sum), and a control that
/// fits.  The one unarmed store at the end must still report, once, naming its value — so
/// the cell fails both on the defect (six lines: the five armed misfits that are not null,
/// and the control) and on a cure that silenced every store.
/// ⚠ Asserted on the LOG: every value is the same with and without the defect.
/// @falsified-at: 7a8fcc3863 — by hand, the program run on the installed main (2026.11.20261130)
/// and on this tree: `range_defaulted` lines 6 -> 1 on `--interpret` and on `--native`.
#[test]
fn a_narrow_store_with_an_else_reports_nothing() {
    let source = "\
struct S { f: u8, g: integer }
struct T { a: i8, b: i8 }
fn main() {
  t = \"\";
  h: u8 = 250; h += 10 else { t += \"a\" };
  s = S { f: 7, g: 3 }; s.f += 300 else { t += \"b\" };
  v: vector<u8> = [1, 2]; v[0] += 999 else { t += \"c\" };
  w: integer limit(10, 20) = 12; n = 87; w += n else { t += \"d\" };
  big = 9223372036854775807; k: u8 = 9; k += big else { t += \"e\" };
  ok: u8 = 250; ok += 5 else { t += \"X\" };
  r = T { a: 1, b: 1 }; r.a -= 300 else { t += \"f\" };
  r.b -= 300;
  assert(t == \"abcdef\", \"arms: {t}\");
  assert(h == 0 && s.f == 0 && s.g == 3 && v[0] == 0 && v[1] == 2 && w == 10, \"slots: {h} {s.f} {v} {w}\");
  assert(k == 0 && ok == 255 && r.a == 0 && r.b == 0, \"slots: {k} {ok} {r.a} {r.b}\");
}
";
    for leg in LEGS {
        let log = run_logged("narrow_store_else", source, leg);
        assert_eq!(
            log.matches("[range_defaulted]").count(),
            1,
            "({leg}) only the unarmed store reports; got {log:?}"
        );
        assert!(
            log.contains("value -299"),
            "({leg}) the unarmed store names its value; got {log:?}"
        );
    }
}

/// Production: vector positive-index OOB logs Warn + returns null DbRef
/// sentinel + continues.  The post-fault read of `x.something` would
/// see null too, so just verify the post-fault stdout reaches.
#[test]
fn prod_index_out_of_bounds_vector_logs_and_continues() {
    let source = "\
fn main() {
  print(\"before\\n\");
  v = [10, 20, 30];
  _x = v[5];
  print(\"after\\n\");
}
";
    let (stdout, _stderr, code, log) = run_prod("index_out_of_bounds_vector", source);
    // @P356: OOB index is a RECOVERABLE fault — logs a Warn and continues
    // without failing the program (exit 0).  Fail-fast is opt-in via
    // `LOFT_DEV_SOFT_HALT` only.
    assert_eq!(code, Some(0), "recoverable OOB should exit 0");
    assert!(stdout.contains("before"));
    assert!(
        stdout.contains("after"),
        "production must continue past OOB; got {stdout:?}"
    );
    assert!(
        log.contains("WARN")
            && log.contains("[index_out_of_bounds]")
            && log.contains("index 5 out of bounds for length 3"),
        "log missing OOB Warn entry; got {log:?}"
    );
}

/// Production: text positive-index OOB logs Warn + returns char(0) +
/// continues.
#[test]
fn prod_index_out_of_bounds_text_logs_and_continues() {
    let source = "\
fn main() {
  print(\"before\\n\");
  s = \"abc\";
  _c = s[100];
  print(\"after\\n\");
}
";
    let (stdout, _stderr, code, log) = run_prod("index_out_of_bounds_text", source);
    // @P356: recoverable text OOB logs Warn + continues; exit 0.
    assert_eq!(code, Some(0), "recoverable text OOB should exit 0");
    assert!(stdout.contains("before"));
    assert!(
        stdout.contains("after"),
        "production must continue past text OOB; got {stdout:?}"
    );
    assert!(
        log.contains("WARN")
            && log.contains("[index_out_of_bounds]")
            && log.contains("index 100 out of bounds for length 3"),
        "log missing text-OOB Warn entry; got {log:?}"
    );
}

/// Phase 4d.1 — `expr ?? fallback` defense suppresses both the
/// runtime log AND the program-end exit code.  Codegen swaps the
/// outer fault-prone op to its `Nullable` peer (which silently
/// returns the sentinel without calling `s.raise`), then `??`
/// discharges the null with the fallback.  No log noise, exit 0.
/// Mirrors the existing C54.G-hybrid behaviour for `a / b ?? 0`.
#[test]
fn prod_vector_oob_with_nullable_rescue_does_not_log() {
    let source = "\
fn main() {
  v = [10, 20, 30];
  x = v[5] ?? null;
  if x == null { print(\"rescued\\n\"); }
}
";
    let (stdout, _stderr, code, log) = run_prod("vector_oob_nullable_rescue", source);
    assert_eq!(code, Some(0), "?? rescue should exit 0; log={log:?}");
    assert!(
        stdout.contains("rescued"),
        "?? rescue should produce the fallback; got {stdout:?}"
    );
    assert!(
        !log.contains("[index_out_of_bounds]"),
        "?? rescue must NOT emit log entry; got {log:?}"
    );
}

/// Phase 4d.1 — same shape for text indexing.  `s[i] ?? null` on
/// OOB silently produces null.
#[test]
fn prod_text_oob_with_nullable_rescue_does_not_log() {
    let source = "\
fn main() {
  s = \"abc\";
  c = s[100] ?? null;
  if c == null { print(\"rescued\\n\"); }
}
";
    let (stdout, _stderr, code, log) = run_prod("text_oob_nullable_rescue", source);
    assert_eq!(code, Some(0), "?? rescue should exit 0; log={log:?}");
    assert!(stdout.contains("rescued"));
    assert!(
        !log.contains("[index_out_of_bounds]"),
        "?? rescue must NOT emit log entry; got {log:?}"
    );
}

/// Phase 4d.1 — struct-ref vector `vp[i] ?? null` (uses
/// `OpVectorRef`, not `OpGetVector`) — confirms the dispatch covers
/// both index opcodes.
#[test]
fn prod_struct_ref_vector_oob_with_nullable_rescue_does_not_log() {
    let source = "\
struct P { v: integer }
fn main() {
  vp = [P{v:1}, P{v:2}];
  q = vp[5] ?? null;
  if q == null { print(\"rescued\\n\"); }
}
";
    let (stdout, _stderr, code, log) = run_prod("struct_ref_oob_nullable_rescue", source);
    assert_eq!(code, Some(0), "?? rescue should exit 0; log={log:?}");
    assert!(stdout.contains("rescued"));
    assert!(
        !log.contains("[index_out_of_bounds]"),
        "?? rescue must NOT emit log entry; got {log:?}"
    );
}

/// Phase 4d.2 — bare `if x != null { … }` after `x = v[i]`
/// detected as a defensive check; codegen swaps `OpGetVector` to
/// its `Nullable` peer at compile time so neither log nor halt
/// fires.  Mode-independent (works in production AND dev) because
/// the swap happens BEFORE the runtime mode branch.
#[test]
fn prod_vector_oob_with_bare_null_check_does_not_log() {
    let source = "\
fn main() {
  v = [10, 20, 30];
  x = v[5];
  if x != null { print(\"hit\\n\"); }
  else { print(\"rescued\\n\"); }
}
";
    let (stdout, _stderr, code, log) = run_prod("vector_oob_bare_null_check", source);
    assert_eq!(code, Some(0), "bare null-check should exit 0; log={log:?}");
    assert!(
        stdout.contains("rescued"),
        "defensive null-check should fire; got {stdout:?}"
    );
    assert!(
        !log.contains("[index_out_of_bounds]"),
        "defended site must NOT emit log entry; got {log:?}"
    );
}

/// Phase 4d.2 — same shape but using bare truthy `if x { … }`
/// (of a value with a `?` it asks whether the value is there, `@FR-E-Truthy`, so this also
/// counts as a defensive check).
#[test]
fn prod_vector_oob_with_bare_truthy_check_does_not_log() {
    let source = "\
fn main() {
  v = [10, 20, 30];
  x: integer? = v[5];
  if x { print(\"hit\\n\"); }
  else { print(\"rescued\\n\"); }
}
";
    let (stdout, _stderr, code, log) = run_prod("vector_oob_bare_truthy_check", source);
    assert_eq!(
        code,
        Some(0),
        "bare truthy-check should exit 0; log={log:?}"
    );
    assert!(
        stdout.contains("rescued"),
        "defensive truthy-check should fire; got {stdout:?}"
    );
    assert!(
        !log.contains("[index_out_of_bounds]"),
        "defended site must NOT emit log entry; got {log:?}"
    );
}

/// `@FR-F-FaultSafe` × `@FR-E-Report` — a fault inside a format-string hole renders `null`,
/// never halts, and is LOGGED like the same fault anywhere else (owner, 2026-10-21; until then
/// the hole swapped every fault-prone op to its silent peer and logged nothing).
#[test]
fn prod_format_string_div_by_zero_logs() {
    let source = "\
fn main() {
  z = 0;
  print(\"a={1 / z}\\n\");
  print(\"b={2 % z}\\n\");
}
";
    let (stdout, _stderr, code, log) = run_prod("fmt_div_zero", source);
    assert_eq!(code, Some(0), "format-string div should not halt");
    assert!(stdout.contains("a=null"), "got {stdout:?}");
    assert!(stdout.contains("b=null"), "got {stdout:?}");
    assert_eq!(
        log.matches("[divide_by_zero]").count(),
        2,
        "each format-string fault logs once; got {log:?}"
    );
}

/// The same for an index out of range inside a hole.
#[test]
fn prod_format_string_vector_oob_logs() {
    let source = "\
fn main() {
  v = [10, 20, 30];
  print(\"v[999]={v[999]}\\n\");
}
";
    let (stdout, _stderr, code, log) = run_prod("fmt_vec_oob", source);
    assert_eq!(code, Some(0), "format-string OOB should not halt");
    assert!(stdout.contains("v[999]=null"), "got {stdout:?}");
    assert!(
        log.contains("[index_out_of_bounds]"),
        "format-string OOB logs; got {log:?}"
    );
}

/// `@FR-E-Report` (owner, 2026-10-21) — an uncomputable divide, modulo or index logs one Warn
/// line wherever it sits: an assignment, a `%`, a callee's `return` (a leaf the IR inlines), a
/// float division, a vector and a text index, and each of those inside a format hole.  A site
/// the program guards (`?? d`) logs nothing.  Both backends name the statement's line: native
/// named the running function's for all of them, so the per-site rate limit counted every fault
/// of `main` as one site and stopped logging after five.
#[test]
fn every_unguarded_fault_logs_on_both_backends() {
    let source = "\
fn half(n: integer, d: integer) -> integer {
  return n / d;
}

fn main() {
  z = 0;
  v = [1, 2];
  t = \"ab\";
  a = 10 / z;
  r = 7 % z;
  h = half(9, z);
  f = 1.0 / 0.0;
  e = v[5];
  c = t[8];
  println(\"s {20 / z} {v[7]} {t[9]} {3 % z}\");
  g = (30 / z) ?? 4;
  k = v[6] ?? 0;
  println(\"{a ?? -1} {r ?? -1} {h ?? -1} {f} {e ?? -1} {g} {k} {len(c)}\");
}
";
    let mut legs = vec!["--interpret"];
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_ok()
    {
        legs.push("--native");
    }
    legs.push("--native-c");
    for leg in legs {
        let (script_path, log_path) = setup_prod_run(&format!("every_fault{}", &leg[1..]), source);
        let out = loft::platform::process::harness_command(loft_bin())
            .arg(leg)
            .arg(&script_path)
            .env("LOFT_TIMEOUT", "120")
            .current_dir(workspace_root())
            .output()
            .expect("invoke loft binary");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let log = fa::read_to_string(&log_path).unwrap_or_default();
        let _ = fa::remove_dir_all(script_path.parent().unwrap());
        assert_eq!(
            out.status.code(),
            Some(0),
            "[{leg}] a fault never halts; log {log:?}"
        );
        assert!(
            stdout.contains("s null null"),
            "[{leg}] holes render null: {stdout:?}"
        );
        assert!(
            stdout.contains("-1 -1 -1 inf -1 4 0 0"),
            "[{leg}] values: {stdout:?}"
        );
        assert_eq!(
            log.matches("[divide_by_zero]").count(),
            6,
            "[{leg}] divides: {log}"
        );
        assert_eq!(
            log.matches("[index_out_of_bounds]").count(),
            4,
            "[{leg}] indexes: {log}"
        );
        let lines: Vec<String> = log
            .lines()
            .filter_map(|l| {
                let at = l.split_whitespace().find(|w| w.contains(".loft:"))?;
                Some(at.rsplit(':').next()?.to_string())
            })
            .collect();
        assert_eq!(
            lines,
            ["9", "10", "2", "12", "13", "14", "15", "15", "15", "15"],
            "[{leg}] each fault at its own line: {log}"
        );
    }
}

/// `@FR-E-Report` × `@FR-R-Header` — an element read out of range logs its Warn line, at its
/// own statement, when `--native` reads it through a HELD vector header: the function clause
/// holds one for every `const` vector parameter below, and the reads take the fused scalar, field
/// and byte forms.  `x[i] ?? d` is the guarded read and logs nothing (loft#2134).
#[test]
fn an_index_fault_through_a_held_header_logs_on_every_backend() {
    let source = "\
struct Pt { x: float, n: integer, b: boolean, c: character, u: u8 }
fn oob(x: const vector<float>) -> float {
  a = x[7];
  b = x[-9];
  (a ?? 1.0) + (b ?? 2.0)
}
fn oobf(p: const vector<Pt>) -> integer {
  q = p[5].n;
  r = p[-4].n;
  (q ?? 10) + (r ?? 20)
}
fn oobb(p: const vector<Pt>) -> integer {
  t = 0;
  if p[6].b { t += 1; }
  if p[6].c == 'z' { t += 2; }
  w = p[6].u;
  t + (w ?? 100)
}
fn oobl(x: const vector<integer>) -> integer {
  s = 0;
  for i in 0..5 { s += x[i] ?? 1000; }
  s
}
fn quiet(x: const vector<float>) -> float {
  if x[9] == null { 5.0 } else { 6.0 }
}
fn main() {
  v = [1.0, 2.0, 3.0, 4.0];
  println(\"{oob(v)}\");
  ps = [Pt { x: 1.0, n: 3, b: true, c: 'a', u: 7 }, Pt { x: 2.0, n: 4, b: false, c: 'b', u: 8 }];
  println(\"{oobf(ps)}\");
  println(\"{oobb(ps)}\");
  println(\"{oobl([1, 2, 3])}\");
  println(\"{quiet(v)}\");
}
";
    let mut legs = vec!["--interpret"];
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_ok()
    {
        legs.push("--native");
    }
    legs.push("--native-c");
    for leg in legs {
        let (script_path, log_path) = setup_prod_run(&format!("held_oob{}", &leg[1..]), source);
        let out = loft::platform::process::harness_command(loft_bin())
            .arg(leg)
            .arg(&script_path)
            .env("LOFT_TIMEOUT", "300")
            .current_dir(workspace_root())
            .output()
            .expect("invoke loft binary");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let log = fa::read_to_string(&log_path).unwrap_or_default();
        let _ = fa::remove_dir_all(script_path.parent().unwrap());
        assert_eq!(
            stdout.split_whitespace().collect::<Vec<_>>(),
            ["3", "30", "100", "2006", "5"],
            "[{leg}] values; log {log:?}"
        );
        // Each Warn line as `<kind>@<line>`: the kind's `[tag]` and the line of its `.loft:` position.
        let faults: Vec<String> = log
            .lines()
            .filter_map(|l| {
                let kind = l.split('[').nth(1)?.split(']').next()?;
                let at = l.split_whitespace().find(|w| w.contains(".loft:"))?;
                let line = at.rsplit(':').next()?;
                Some(format!("{kind}@{line}"))
            })
            .collect();
        assert_eq!(
            faults,
            [
                "index_out_of_bounds@3",
                "negative_index@4",
                "index_out_of_bounds@8",
                "negative_index@9",
                "index_out_of_bounds@14",
                "index_out_of_bounds@15",
                "index_out_of_bounds@16",
                "index_out_of_bounds@25",
            ],
            "[{leg}] each fault at its own line: {log}"
        );
    }
}

/// Production: a clean run produces no runtime-event log entries.
/// Guards against the production code emitting spurious log entries
/// for normal program execution.
#[test]
fn prod_clean_run_logs_nothing_runtime() {
    let source = "\
fn main() {
  print(\"hello\\n\");
}
";
    let (stdout, _stderr, code, log) = run_prod("clean_run", source);
    assert_eq!(code, Some(0), "clean run should exit 0");
    assert!(stdout.contains("hello"));
    // No runtime-event entries should appear.  (The log file may not
    // even exist if nothing ever logged.)
    assert!(
        !log.contains("[user_panic]")
            && !log.contains("[assertion_failed]")
            && !log.contains("[divide_by_zero]")
            && !log.contains("[index_out_of_bounds]"),
        "clean run produced spurious runtime-event log; got {log:?}"
    );
}

// ---------------------------------------------------------------------------
// Defended fault sites — the E-Report half of the `*Nullable` op split.
//
// These are NOT production-mode tests; they share this file only because the
// machinery (script + log.conf + read the captured log) is already here.
// ---------------------------------------------------------------------------

/// The two backends every logged cell runs on.
const LEGS: [&str; 2] = ["--interpret", "--native"];

/// Run a script under a plain (non-production) backend with a logger attached,
/// and return the captured log.
fn run_logged(name: &str, source: &str, leg: &str) -> String {
    let (script_path, log_path) = setup_prod_run(&format!("{name}{leg}"), source);
    let conf = script_path.parent().unwrap().join("log.conf");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg(leg)
        .arg("--log-conf")
        .arg(&conf)
        .arg(&script_path)
        .current_dir(workspace_root())
        .output()
        .expect("invoke loft binary");
    assert!(
        out.status.success(),
        "{name} ({leg}) did not run cleanly: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let log = fa::read_to_string(&log_path).unwrap_or_default();
    let _ = fa::remove_dir_all(script_path.parent().unwrap());
    log
}

/// A fault site the program DEFENDS must not report — for every element type.
///
/// `rewrite_defended_fault_sites` swaps a defended fault-prone op to its
/// Nullable peer, which never calls `s.raise`, so the site stays silent while
/// an undefended one reports.  The two defence spellings reach that swap by
/// different routes: `v[i] ?? fb` through `silence_guarded`,
/// and `x = v[i]; if x == null {…}` through the defended-fault-site pass.
///
/// Typed-vector indexing emits a type-specific getter WRAPPING the raw
/// `OpGetVector` — `OpGetInt(OpGetVector(…), 0)` and analogues — and it is the
/// inner op that raises, so the swap must descend through the wrapper.  The
/// list of wrappers to descend through existed in two copies; @P356 extended
/// one of them past the integer wrappers and the other kept the four it was
/// born with, so a defended read of a `text` / `float` / `single` / `enum` /
/// `character` / `boolean` vector reported while the identical defence over
/// `vector<integer>` stayed silent.
///
/// ⚠ Asserted on the LOG, not on the value: every cell answers `null` either
/// way, which is why a value-only probe of this exact matrix comes back clean.
/// The element type is the axis — a single-type version of this test passes
/// against the bug whichever type it picks, as long as that type is `integer`.
#[test]
fn a_defended_fault_site_reports_for_no_element_type() {
    let source = "\
fn main() {
  iv: vector<integer> = [7];
  tv: vector<text> = [\"a\"];
  fv: vector<float> = [1.5];
  sv: vector<single> = [1.5f];
  cv: vector<character> = ['x'];
  bv: vector<boolean> = [true];
  a = iv[5] ?? -1;
  print(\"{a}\\n\");
  b = iv[5];
  if b == null { print(\"b\\n\"); }
  c = tv[5];
  if c == null { print(\"c\\n\"); }
  d = fv[5];
  if d == null { print(\"d\\n\"); }
  e = sv[5];
  if e == null { print(\"e\\n\"); }
  f = cv[5];
  if f == null { print(\"f\\n\"); }
  g = bv[5];
  if g == null { print(\"g\\n\"); }
}
";
    for native in LEGS {
        let log = run_logged("defended_sites", source, native);
        assert!(
            !log.contains("[index_out_of_bounds]"),
            "a defended fault site reported ({}); got {log:?}",
            native
        );
    }
}

/// The control cell: the same reads, UNDEFENDED, must still report.
///
/// Without this, the test above passes just as well if the swap is applied
/// everywhere — or if reporting is switched off altogether — which would
/// delete the distinction the split exists to draw rather than fix its drift.
#[test]
fn an_undefended_fault_site_still_reports_for_every_element_type() {
    let source = "\
fn main() {
  tv: vector<text> = [\"a\"];
  fv: vector<float> = [1.5];
  cv: vector<character> = ['x'];
  u = tv[5];
  print(\"{u}\\n\");
  w = fv[5];
  print(\"{w}\\n\");
  y = cv[5];
  print(\"{y}\\n\");
}
";
    for native in LEGS {
        let log = run_logged("undefended_sites", source, native);
        let hits = log.matches("[index_out_of_bounds]").count();
        assert_eq!(
            hits, 3,
            "an undefended fault site must report ({}); got {log:?}",
            native
        );
    }
}

/// `(E-Report)` says "a following null-check", not "the very next statement".
///
/// An ordinary statement between the fault site and its guard must not cost the program its
/// silence — the guard still owns the null, because nothing touched the value in between.
#[test]
fn a_null_check_after_an_unrelated_statement_still_owns_the_null() {
    let source = "\
fn main() {
  tv: vector<text> = [\"a\"];
  f = tv[5];
  g = 1;
  if f == null { print(\"{g}\\n\"); }
}
";
    for native in LEGS {
        let log = run_logged("gap_then_check", source, native);
        assert!(
            !log.contains("[index_out_of_bounds]"),
            "an intervening statement must not defeat the guard ({}); got {log:?}",
            native
        );
    }
}

/// The spelling with no binding at all — `(E-Report)`'s "a following null-check" reaching
/// the form where the fault site sits INSIDE the test (`D-op-5`).
///
/// `rewrite_defended_fault_sites` keys on a `Set` followed by an `if` that tests the
/// variable, and here there is no `Set` to key on, so the site kept reporting a fault the
/// program had already defended. It needs no adjacency window and no dataflow: the guard is
/// the SAME expression, so the null this site produces is consumed by the comparison and no
/// other reader can observe it.
///
/// Both orders of the comparison and both polarities, because the rewrite picks whichever
/// operand is not the null literal.
#[test]
fn a_fault_site_inside_its_own_null_test_is_guarded() {
    for (tag, guard) in [
        ("eq", "if v[5] == null { print(\"a\\n\"); }"),
        (
            "ne",
            "if v[5] != null { print(\"b\\n\"); } else { print(\"c\\n\"); }",
        ),
        ("rev", "if null == v[5] { print(\"d\\n\"); }"),
        ("or", "if v[5] == null || v[0] == 7 { print(\"e\\n\"); }"),
    ] {
        let source = format!("fn main() {{\n  v: vector<integer> = [7];\n  {guard}\n}}\n");
        for native in LEGS {
            let log = run_logged(&format!("inline_null_test_{tag}"), &source, native);
            assert!(
                !log.contains("[index_out_of_bounds]"),
                "`{guard}` guards its own fault site ({}); got {log:?}",
                native
            );
        }
    }
}

/// The control for the cell above, and the one that decides whether it is sound.
///
/// A comparison that is not a NULL test guards nothing — the null flows into it as an
/// ordinary operand and on into the program — so the site still owes its report. This is
/// what stops the rewrite being "any `if` that mentions the site".
#[test]
fn a_fault_site_in_a_non_null_comparison_still_reports() {
    let source = "\
fn main() {
  v: vector<integer> = [7];
  if v[5] > 3 { print(\"big\\n\"); } else { print(\"small\\n\"); }
}
";
    for native in LEGS {
        let log = run_logged("inline_non_null_cmp", source, native);
        assert!(
            log.contains("[index_out_of_bounds]"),
            "a non-null comparison does not own the null and must still report ({}); got {log:?}",
            native
        );
    }
}

/// `match x { null => … }` guards its subject, though it names a COPY of it (`D-op-5`).
///
/// The match has no `Value::Match` in the IR — it lowers to a nested block whose first act is
/// `_match_subj_N = x`, so the arms test the temp and the adjacency scan, looking for an `if`
/// testing the variable itself, saw a `Block` and gave up.
#[test]
fn a_match_on_null_guards_its_subject() {
    let source = "\
fn main() {
  v: vector<integer> = [7];
  x = v[5];
  r = match x { null => \"n\", _ => \"v\" };
  print(\"{r}\\n\");
}
";
    for native in LEGS {
        let log = run_logged("match_null_guard", source, native);
        assert!(
            !log.contains("[index_out_of_bounds]"),
            "a `null` match arm owns the null ({}); got {log:?}",
            native
        );
    }
}

/// The control that makes the cell above sound: a match that is not on `null` guards nothing.
///
/// `match x { 5 => … }` lowers to the same subject copy followed by `OpEqInt(subj, 5)`. The
/// null flows into that comparison as an ordinary operand and on into the program, so the
/// site still owes its report — and a version of the scan that accepted any test after the
/// copy would go quiet here.
#[test]
fn a_match_on_a_value_still_reports() {
    let source = "\
fn main() {
  v: vector<integer> = [7];
  x = v[5];
  r = match x { 5 => \"five\", _ => \"other\" };
  print(\"{r}\\n\");
}
";
    for native in LEGS {
        let log = run_logged("match_value_reports", source, native);
        assert!(
            log.contains("[index_out_of_bounds]"),
            "a non-null match arm does not own the null and must still report ({}); got {log:?}",
            native
        );
    }
}

/// The other direction, and the one that matters more: widening "guarded" SUPPRESSES a
/// diagnostic, so these three shapes must keep reporting.
///
/// Without them the scan above passes just as well if it stops requiring the check to be
/// about the faulting value at all — which would silence real faults rather than fix a
/// false one. Each cell breaks the guard differently: the null ESCAPES before the check,
/// the check is about ANOTHER variable, and the variable is REASSIGNED before the check.
#[test]
fn a_null_that_escapes_before_its_check_still_reports() {
    let source = "\
fn main() {
  tv: vector<text> = [\"a\"];
  u = tv[5];
  print(\"{u}\\n\");
  if u == null { print(\"n1\\n\"); }
  v2 = tv[5];
  g = 1;
  if g == 1 { print(\"n2\\n\"); }
  w = tv[5];
  w = \"x\";
  if w == null { print(\"no\\n\"); } else { print(\"n3\\n\"); }
}
";
    for native in LEGS {
        let log = run_logged("escaped_null", source, native);
        let hits = log.matches("[index_out_of_bounds]").count();
        assert_eq!(
            hits, 3,
            "a guard that does not own the null must not silence it ({}); got {log:?}",
            native
        );
    }
}

/// `@FR-E-Report` over every recoverable fault KIND, one cell a line, with the guarded twins
/// beside them: each backend logs exactly the hand-computed (line, kind) list below — the C
/// (@PLN206 D36) as the interpreter and native do.  The axes the other cells hold fixed are
/// moved here: the operator (integer, float and single division, both shifts, the three
/// casts, a narrow slot's range), the element read's holder (a plain vector, one held for a
/// loop, one held apart on the stack, a split table, text), and a fault inside a one-line
/// lambda, which names the lambda's statement.
#[test]
fn every_fault_kind_reports_once_at_its_line_on_every_backend() {
    let source = "\
fn zero() -> integer { z = 0; for i in 0..3 { z = z * i; } z }
fn main() {
  z = zero();
  f = 0.0 + z as float;
  s = 0.0f + z as single;
  a1 = 10 / z;
  a2 = (10 / z) ?? 5;
  b1 = 2.0 / f;
  b2 = 2.0f % s;
  c1 = 1 << (z + 64);
  c2 = 1 << (z + 63);
  d1 = (1.0e30 + f) as integer;
  d2 = \"-9223372036854775808\" as integer?;
  d3 = (z + 55296) as character;
  u: u8 = 250;
  u += 10 + z;
  w: u8 = 250;
  w = (w + 10 + z) ?? 7;
  v = [1, 2, 3];
  e1 = v[z + 7];
  e2 = v[z - 9];
  e3 = v[z + 8] ?? 0;
  t = \"ab\";
  e4 = t[z + 5];
  fv: vector<float> = [1.5];
  e5 = fv[z + 4];
  parts = \"a/b\".split('/');
  e6: text? = parts[z + 2];
  n = 0;
  for i in 0..4 { n += v[i]; }
  g: u8 = 1;
  h = fn(k: integer) { g += 255 + k; };
  h(z);
  println(\"{a1} {a2} {b1} {b2} {c1} {c2} {d1} {d2} {d3} {u} {w} {e1} {e2} {e3} {e4} {e5} {e6} {n} {g}\");
}
";
    let want: &[(u32, &str)] = &[
        (6, "divide_by_zero"),
        (8, "divide_by_zero"),
        (9, "divide_by_zero"),
        (10, "shift_out_of_range"),
        (11, "shift_out_of_range"),
        (12, "cast_out_of_range"),
        (13, "cast_out_of_range"),
        (14, "cast_out_of_range"),
        (16, "range_defaulted"),
        (20, "index_out_of_bounds"),
        (21, "negative_index"),
        (24, "index_out_of_bounds"),
        (26, "index_out_of_bounds"),
        (28, "index_out_of_bounds"),
        (30, "index_out_of_bounds"),
        (32, "range_defaulted"),
    ];
    for leg in LEGS {
        let log = run_logged("every_kind", source, leg);
        let got: Vec<(u32, String)> = log
            .lines()
            .filter_map(|l| {
                let at = l.split(".loft:").nth(1)?;
                let line = at.split_whitespace().next()?.parse().ok()?;
                let kind = at.split('[').nth(1)?.split(']').next()?.to_string();
                Some((line, kind))
            })
            .collect();
        let want: Vec<(u32, String)> = want.iter().map(|(l, k)| (*l, (*k).to_string())).collect();
        if leg == "--native" {
            // `(E-Report)`: native may name the running function's declaration instead of
            // the statement, so its records are compared by kind, in order.
            let kinds = |v: &[(u32, String)]| v.iter().map(|(_, k)| k.clone()).collect::<Vec<_>>();
            assert_eq!(kinds(&got), kinds(&want), "{leg}: the fault kinds\n{log}");
        } else {
            assert_eq!(got, want, "{leg}: the fault records\n{log}");
        }
    }
}

/// `@FR-E-Report` — one line per unguarded index out of range, none for a guarded one, whatever
/// the list holds: a number, a text, a record in the list or apart from it, an enum with fields,
/// a tuple, a list.  The program numbers its own lines, and its `.log.expected` lists them.
///
/// @falsified-at: 0a1dcdde88 — 146 records where 62 are right, on both backends.
#[test]
fn an_index_out_of_range_is_logged_once_for_every_kind_of_list() {
    let name = "an-index-out-of-range-is-logged-once-and-a-guarded-one-never";
    let read = |ext: &str| {
        fa::read_to_string(workspace_root().join(format!("tests/scripts/{name}.{ext}")))
            .expect("the program and its log stand in tests/scripts")
    };
    let places = |log: &str| -> Vec<String> {
        log.lines()
            .filter_map(|l| l.split_once(".loft:").map(|(_, at)| at.to_string()))
            .collect()
    };
    let source = read("loft");
    let want = places(&read("log.expected"));
    assert!(want.len() > 40, "the expected records are not read");
    for native in LEGS {
        let got = places(&run_logged("every_kind_of_list", &source, native));
        assert_eq!(got, want, "the log's records ({native})");
    }
}

/// `@FR-E-Report` — a null test guards the read above it in a library's function that answers a
/// text, as it does in the program's own (loft#3518).  The unguarded twin still reports.
///
/// @falsified-at: 0a1dcdde88 — `name_of` reports its guarded read, on both backends.
#[test]
fn a_null_check_guards_a_read_in_a_library_function_that_answers_a_text() {
    let dir = std::env::temp_dir().join(format!("loft_report_in_library_{}", std::process::id()));
    let lib = "\
pub struct P { pub name: text }
pub fn name_of(v: vector<P>, i: integer) -> text {
  x = v[i];
  if x == null { \"none\" } else { x.name }
}
pub fn bare_of(v: vector<P>, i: integer) -> text {
  x = v[i];
  x.name
}
";
    let source = "\
use names;
fn main() {
  v = [names::P { name: \"a\" }];
  println(\"{names::name_of(v, 4)}{names::bare_of(v, 4)}\");
}
";
    for native in LEGS {
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(dir.join("lib")).expect("scratch dir");
        fa::write(dir.join("lib/names.loft"), lib).expect("the library");
        fa::write(dir.join("p.loft"), source).expect("the program");
        fa::write(
            dir.join("log.conf"),
            "[log]\nfile = log.txt\nlevel = info\n",
        )
        .expect("log.conf");
        let out = loft::platform::process::harness_command(loft_bin())
            .args([native, "--lib", "lib", "--log-conf", "log.conf", "p.loft"])
            .current_dir(&dir)
            .output()
            .expect("invoke loft binary");
        assert!(
            out.status.success(),
            "({native}) {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let log = fa::read_to_string(dir.join("log.txt")).unwrap_or_default();
        let hits = log.matches("[index_out_of_bounds]").count();
        assert_eq!(hits, 1, "only `bare_of` reports ({native}); got {log:?}");
        assert!(
            log.contains("names.loft:7 "),
            "at its own line ({native}); got {log:?}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}
