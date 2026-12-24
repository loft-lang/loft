// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-H-RefHome` — the stored-reference walk keeps what each holder carries as a SET, so
//! compiling a function costs what its text costs, however often a holder is copied into
//! itself.
//!
//! A holder copied through a call that answers its own field (`s.vars = put(s.vars, k)`)
//! carries its references back into itself.  When those were appended rather than merged,
//! every such statement doubled the list: forty of them in one function asked for 2^40
//! entries, and the self-host's `lil_middle.loft` stopped building past 13 GB.
//!
//! **A value assertion cannot carry this.**  Such a program compiles and answers right on a
//! compiler that merges; on one that appends it never finishes, and an uncapped run takes the
//! machine's memory with it.  So the guard is a BOUND: the program is compiled in a child
//! process under a hard address-space cap and must finish, with its answer.
//!
//! @falsified-at: 9c257c64bc — the control build (release) dies at the cap (SIGABRT, `memory
//!   allocation of … bytes failed`) after about 4 s; the cured build answers `40` in 0.1 s at
//!   60 MB.
//!   CHANNEL: the exit status and the answer.

use loft::file_access as fa;

/// Far above what the program needs (60 MB), far below the runaway.
const ADDRESS_SPACE_KIB: &str = "2000000"; // 2 GiB

/// Copies of a holder into itself, one per statement.  The control needs 2^N holds: at 40 it
/// is past any cap, while a merging walk holds one.
const SELF_COPIES: usize = 40;

fn run_capped(name: &str, source: &str) -> (bool, String, String) {
    let dir = std::env::temp_dir().join(format!("loft-compile-bound-{}", std::process::id()));
    fa::create_dir_all(&dir).expect("scratch dir");
    let file = dir.join(format!("{name}.loft"));
    fa::write(&file, source).expect("write probe");
    // The paths are arguments, not script text: a shell drops the backslashes of a Windows path
    // it reads as text.  `bash_program`, because a bare `bash` on Windows is the WSL launcher.
    let script = format!("ulimit -v {ADDRESS_SPACE_KIB}; exec \"$1\" --interpret \"$2\"");
    let out = loft::platform::process::harness_command(loft::platform::bash_program())
        .arg("-c")
        .arg(&script)
        .arg("bash")
        .arg(env!("CARGO_BIN_EXE_loft"))
        .arg(&file)
        .env("LOFT_TIMEOUT", "60")
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("failed to invoke loft under a memory cap");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A holder whose field is rebound through a call answering that field, many times.
///
/// On Windows Git Bash accepts `ulimit -v` without enforcing it: the test still asks that the
/// compile finishes, under `LOFT_TIMEOUT`, with the answer, so a regressed build fails there too,
/// only without the cap's protection of the machine.
#[test]
fn a_holder_copied_into_itself_compiles_in_bounded_memory() {
    let body: String = (0..SELF_COPIES)
        .map(|i| format!("  s.vars = put(s.vars, {i});\n"))
        .collect();
    let source = format!(
        "struct Log {{ s: text }}\n\
         struct St {{ log: reference<Log>, vars: vector<integer> }}\n\
         fn put(v: vector<integer>, k: integer) -> vector<integer> {{ v += [k]; v }}\n\
         fn grow(l: Log) -> integer {{\n  s = St {{ log: l, vars: [] }};\n{body}  len(s.vars)\n}}\n\
         fn main() {{ l = Log {{ s: \"\" }}; println(\"{{grow(l)}}\"); }}\n"
    );
    let (ok, stdout, stderr) = run_capped("self_copies", &source);
    assert!(
        ok,
        "the stored-reference walk must merge a holder's references, not double them.\n\
         stdout: {stdout}\nstderr: {stderr}"
    );
    assert_eq!(stdout.trim_end(), SELF_COPIES.to_string());
}
