// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-QuietLog` — a log call whose message has no effect formats it only when the record
//! would be written.  `tests/scripts/a-log-message-without-effect-is-formatted-only-when-written.loft`
//! runs under a `log.conf` at level `warn` on the interpreter, `--native` and `--ship`, with the
//! rule on and off: the program prints the same (a message that prints runs at every level),
//! and the log file holds the same records (a message that may fault keeps its report, also
//! through a `#pure` callee).  The IR shows exactly the four quiet calls tested first: two of
//! operators, two calling a quiet helper and the text's `len` and `size`.
//!
//! @falsified-at: a4ebe97e6f with `quiet` answering true for every message — the message that
//!   prints was skipped below the level (the output lost `tag0 tag1 tag2`), and five calls
//!   tested the level first where two may; and 1117a72565 with a `#pure` callee trusted as
//!   quiet — `fmod`'s division-by-zero report was lost below the level, and five calls tested the
//!   level first where four may.

use loft::file_access as fa;

const PROGRAM: &str =
    "tests/scripts/a-log-message-without-effect-is-formatted-only-when-written.loft";

const OUT: &str = "tag0 tag10 tag1 tag11 tag2 tag12 \ndone\n";

const RECORDS: [&str; 9] = [
    "WARN   p.loft:27  quiet warn 0 7",
    "WARN   p.loft:30  loud warn 10",
    "WARN   p.loft:27  quiet warn 1 8",
    "WARN   p.loft:30  loud warn 11",
    "WARN   p.loft:27  quiet warn 2 9",
    "WARN   p.loft:30  loud warn 12",
    "WARN   p.loft:33  [divide_by_zero] divide by zero",
    "WARN   p.loft:36  helper warn orc:7 3",
    "WARN   p.loft:55  [divide_by_zero] divide by zero",
];

/// Run the program from a fresh directory holding it and a `warn`-level `log.conf`; answers
/// (stdout, stderr, the log's records with their timestamps cut).
fn run(
    name: &str,
    mode: &str,
    quiet_off: bool,
    env: &[(&str, &str)],
) -> (String, String, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("loft_quiet_log_{name}_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch dir");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    fa::copy(root.join(PROGRAM), dir.join("p.loft")).expect("copy the program");
    fa::write(
        dir.join("log.conf"),
        "[log]\nfile = log.txt\nlevel = warn\n",
    )
    .expect("log.conf");
    let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    cmd.arg(mode)
        .arg("p.loft")
        .current_dir(&dir)
        .env("LOFT_TIMEOUT", "300");
    if quiet_off {
        cmd.env("LOFT_NO_QUIET_LOG", "1");
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run loft");
    let log = fa::read_to_string(dir.join("log.txt")).unwrap_or_default();
    let records = log
        .lines()
        .map(|l| l.split_once(' ').map_or(l, |(_, rest)| rest).to_string())
        .collect();
    let _ = fa::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        records,
    )
}

#[test]
fn a_quiet_message_skip_is_unobservable_on_every_backend() {
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.extend(["--native", "--ship"]);
    }
    for mode in modes {
        for off in [false, true] {
            let tag = format!("{}_{off}", mode.trim_start_matches('-'));
            let (out, err, records) = run(&tag, mode, off, &[]);
            assert_eq!(out, OUT, "{mode} (rule off: {off})\n{err}");
            assert_eq!(records, RECORDS.to_vec(), "{mode} (rule off: {off})\n{err}");
        }
    }
}

#[test]
fn only_the_quiet_calls_test_the_level_first() {
    // A cached image skips the passes, and with them the dump.
    let (_, err, _) = run(
        "ir",
        "--interpret",
        false,
        &[("LOFT_LOG", "fn:n_main"), ("LOFT_NO_CACHE", "1")],
    );
    assert_eq!(err.matches("n___log_on(").count(), 4, "the IR:\n{err}");
}
