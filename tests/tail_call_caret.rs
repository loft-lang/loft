// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-TailSelf` — `warning[tail-call-not-jumped]` names the ARGUMENT that keeps the call an
//! ordinary call, so it stands on that argument.  It stood on the call's IR position, the token
//! after the `(`, which falls inside the first argument only: an offending second argument was
//! reported on the first (`deepest(depth + 1, k[0])` pointed at the `+`).

use loft::file_access as fa;

const PROGRAM: &str = "struct N { kids: vector<N>, v: integer }
fn deepest(depth: integer, n: N) -> integer {
  if len(n.kids) == 0 {
    return depth;
  }
  k = n.kids;
  deepest(depth + 1, k[0])
}
fn main() { t = N { kids: [N { kids: [], v: 2 }], v: 1 }; println(\"{deepest(0, t)}\"); }
";

#[test]
fn the_warning_stands_on_the_argument_it_names() {
    let dir = std::env::temp_dir().join(format!("loft-tail-caret-{}", std::process::id()));
    fa::create_dir_all(&dir).expect("scratch dir");
    let file = dir.join("tail.loft");
    fa::write(&file, PROGRAM).expect("write probe");
    let out = loft::platform::process::harness_command(std::path::PathBuf::from(env!(
        "CARGO_BIN_EXE_loft"
    )))
    .arg("--interpret")
    .arg(&file)
    .env("LOFT_TIMEOUT", "60")
    .env("LOFT_NO_CACHE", "1")
    .output()
    .expect("failed to invoke loft");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "the probe must run:\n{err}");
    assert!(
        err.contains("argument for parameter `n`"),
        "the warning names the argument for `n`:\n{err}"
    );
    // Matched by the file's NAME: on Windows the temp directory may print in its long form
    // while `temp_dir()` answered the 8.3 short one (`RUNNER~1`).
    let name = "tail.loft:";
    let at = err
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("--> "))
        .find_map(|a| a.rfind(name).map(|i| a[i + name.len()..].to_string()))
        .unwrap_or_else(|| panic!("no position printed:\n{err}"));
    let (line, col) = at.split_once(':').expect("line:col");
    let line: usize = line.parse().expect("line");
    let col: usize = col.parse().expect("col");
    let text = PROGRAM.lines().nth(line - 1).expect("the line");
    let start = text.find("k[0]").expect("the argument") + 1;
    assert!(
        line == 7 && (start..start + 4).contains(&col),
        "the caret is at {line}:{col}; it belongs inside `k[0]` (line 7, columns {start}..{}):\n{err}",
        start + 3
    );
}

/// `LOFT_NO_TAIL_WARN=1` silences `tail-call-not-jumped` for one run — on a plain function and
/// on a generic instance alike — and leaves `(R-TailSelf)` itself on: a tail call that jumps
/// still jumps, so a recursion 20 000 deep, past the 10 000-frame limit an ordinary call stops
/// at, still runs (loft#2732).
///
/// @falsified-at: 9b4bfd893d (installed main) — with `LOFT_NO_TAIL_WARN=1` the program still
///   printed three `tail-call-not-jumped` warnings, so the last assertion fails there.
#[test]
fn the_opt_out_silences_the_warning_and_keeps_the_jump() {
    const OPT_OUT: &str = "struct N { kids: vector<N>, v: integer }
fn deepest(depth: integer, n: N) -> integer {
  if len(n.kids) == 0 {
    return depth;
  }
  k = n.kids;
  deepest(depth + 1, k[0])
}
fn walk<X>(t: N, acc: text, x: X) -> integer { if len(t.kids) == 0 { return len(acc); } walk(t.kids[0], \"{acc}x\", x) }
fn count(n: integer, k: integer) -> integer { if n == 0 { return k; } count(n - 1, k + 1) }
fn main() { t = N { kids: [N { kids: [], v: 2 }], v: 1 }; println(\"{deepest(0, t)} {walk(t, \"\", 3)} {count(20000, 0)}\"); }
";
    let dir = std::env::temp_dir().join(format!("loft-tail-optout-{}", std::process::id()));
    fa::create_dir_all(&dir).expect("scratch dir");
    let file = dir.join("optout.loft");
    fa::write(&file, OPT_OUT).expect("write probe");
    let run = |opt_out: bool| {
        let mut cmd = loft::platform::process::harness_command(std::path::PathBuf::from(env!(
            "CARGO_BIN_EXE_loft"
        )));
        cmd.arg("--interpret")
            .arg(&file)
            .env("LOFT_TIMEOUT", "60")
            .env("LOFT_NO_CACHE", "1");
        if opt_out {
            cmd.env("LOFT_NO_TAIL_WARN", "1");
        }
        let out = cmd.output().expect("failed to invoke loft");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, out, err) = run(false);
    assert!(ok, "the probe must run:\n{err}");
    assert_eq!(out.trim(), "1 1 20000", "{err}");
    assert_eq!(
        err.matches("tail-call-not-jumped").count(),
        3,
        "without the switch: `deepest`, `walk` and its instance warn:\n{err}"
    );
    let (ok, out, err) = run(true);
    assert!(ok, "the probe must run with the switch:\n{err}");
    assert_eq!(out.trim(), "1 1 20000", "the jump stays on:\n{err}");
    assert!(
        !err.contains("tail-call-not-jumped"),
        "LOFT_NO_TAIL_WARN must silence it:\n{err}"
    );
}
