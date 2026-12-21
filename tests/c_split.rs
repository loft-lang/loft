// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-R-CSplit` (@PLN212): each `tests/c_split/*.loft` cell, built by the C backend with a
//! budget small enough that every function it holds is split, answers its hand-computed
//! values (the cell asserts them), exits 0 and frees every store — and the trace shows each
//! function the cell names really was split, so no cell passes by staying whole.  The same
//! cell runs on the interpreter as the control.
//!
//! @falsified-at: 26197a482 — scored by hand against two defects planted in `src/c/split.rs`.
//!   CHANNEL: value (each cell's own assertion), on `--native-c`.
//!   ARMED: LOFT_C_SPLIT=4 (set by the test; without it nothing splits).
//!   WITNESS: (a) every part works on a COPY of the frame, so its writes never reach the
//!   function: all five cells fail — `members` answers `integer 0`, `liveness` `the view
//!   writes its slot: null null`, `stores` `items 0`.  (b) a part's `return` answers 0, so the
//!   function runs on past it: `boundary` fails with `tail ` (empty where `7-7-7-!` is due).
//!   HOLDS: the interpreter run passes on both trees, and no run reports a leak.

fn loft_bin() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

fn cell(name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/c_split/{name}.loft"))
}

fn have_cc() -> bool {
    loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Run `name` on the interpreter and split on the C backend; `split` names the functions the
/// trace must report as split into parts.
fn check(name: &str, split: &[&str]) {
    let want = format!("{name} ok\n");
    let i = loft::platform::process::harness_command(loft_bin())
        .args(["--interpret", "--no-warnings"])
        .arg(cell(name))
        .output()
        .expect("loft runs");
    assert_eq!(
        String::from_utf8_lossy(&i.stdout),
        want,
        "{name} on the interpreter"
    );
    assert!(i.status.success(), "{name} on the interpreter: {i:?}");
    if !have_cc() {
        return;
    }
    let c = loft::platform::process::harness_command(loft_bin())
        .args(["--native-c", "--no-warnings"])
        .arg(cell(name))
        .env("LOFT_C_SPLIT", "4")
        .env("LOFT_TRACE_C_SPLIT", "1")
        .env("LOFT_NATIVE_LEAK_CHECK", "1")
        .env_remove("LOFT_NO_C_SPLIT")
        .output()
        .expect("loft runs");
    let err = String::from_utf8_lossy(&c.stderr);
    assert_eq!(
        String::from_utf8_lossy(&c.stdout),
        want,
        "{name} split: {err}"
    );
    assert!(c.status.success(), "{name} split: {err}");
    assert!(
        !err.contains("stores not freed"),
        "{name} split leaks: {err}"
    );
    for f in split {
        assert!(
            err.lines().any(|l| l
                .strip_prefix("[c-split] ")
                .and_then(|rest| strip_fn(rest, f))
                .is_some_and(|rest| rest.starts_with("__fr: ") && rest.contains(" parts ("))),
            "{name}: `{f}` was not split: {err}"
        );
    }
}

/// `rest` past C function `f`'s name: the name as written, or with the file mark a per-file
/// build gives every function of a program file (`_m` and eight hex digits, `opt::names`).
fn strip_fn<'a>(rest: &'a str, f: &str) -> Option<&'a str> {
    let rest = rest.strip_prefix(f)?;
    match rest.strip_prefix("_m") {
        Some(m) if m.len() >= 8 && m.as_bytes()[..8].iter().all(u8::is_ascii_hexdigit) => {
            Some(&m[8..])
        }
        _ => Some(rest),
    }
}

/// The C `args` write for `prog`, the split switches cleared and `env` set.
fn emitted(prog: &std::path::Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let out =
        loft::file_access::with_extension(prog, &format!("{}.c", args.len() * 10 + env.len()));
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.args(["--native-c", "--no-warnings"])
        .args(args)
        .arg("--native-emit")
        .arg(&out)
        .arg(prog)
        .env_remove("LOFT_C_SPLIT")
        .env_remove("LOFT_NO_C_SPLIT");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let r = cmd.output().expect("loft runs");
    assert!(r.status.success(), "{args:?} {env:?}: {r:?}");
    loft::file_access::read_to_string(&out).expect("the unit is written")
}

/// @PLN212 P2: a semantics build splits an over-budget function by default (the MSVC sweep's
/// `cl` time stays bounded without a switch), under the C compiler's own size
/// (`LOFT_C_SPLIT_ABOVE`), and a shipped build (`--ship`) does only under `LOFT_C_SPLIT_SHIP=1`
/// — no budget switch splits it — so a shipped artefact's C is by default the C it was before
/// the split.
///
/// @falsified-at: 4bce889d7 — by hand.  The default-on assertion fails on the tree before it
/// (no `__part` without `LOFT_C_SPLIT`); with `functions_whole` planted to answer false, the
/// `--ship` assertion fails ("a shipped unit keeps its functions whole").
#[test]
fn a_semantics_build_splits_by_default_and_a_shipped_one_never() {
    let dir = std::env::temp_dir().join(format!("loft-c-split-tier-{}", std::process::id()));
    loft::file_access::create_dir_all(&dir).unwrap();
    // A `main` far over the default budget of runtime-call sites: each line appends to a text
    // and checks its length.
    let mut src = String::from("fn main() {\n    s = \"\";\n");
    for i in 0..400 {
        src += &format!("    s += \"{i}\";\n    assert(len(s) > {i}, \"grew\");\n");
    }
    src += "    println(\"{len(s)}\");\n}\n";
    let prog = dir.join("large.loft");
    loft::file_access::write(&prog, src).unwrap();
    assert!(
        emitted(&prog, &[], &[]).contains("n_main__fr__part"),
        "the default build splits"
    );
    assert!(
        !emitted(&prog, &["--ship"], &[]).contains("__part"),
        "a shipped unit keeps its functions whole"
    );
    assert!(
        !emitted(&prog, &["--ship"], &[("LOFT_C_SPLIT", "4")]).contains("__part"),
        "no switch splits a shipped unit"
    );
    assert!(
        !emitted(&prog, &[], &[("LOFT_NO_C_SPLIT", "1")]).contains("__part"),
        "LOFT_NO_C_SPLIT keeps the semantics build whole"
    );
    // Both forms by default, and the C compiler's own size picks one; a shipped unit carries
    // them only on request.
    let both = emitted(&prog, &[], &[]);
    assert!(
        both.contains("#if LOFT_C_SPLIT_ABOVE > 0 && ")
            && both.contains("#define LOFT_C_SPLIT_ABOVE 2000"),
        "the parts are under the per-compiler size"
    );
    let shipped = emitted(&prog, &["--ship"], &[("LOFT_C_SPLIT_SHIP", "1")]);
    assert!(
        shipped.contains("n_main__fr__part") && shipped.contains("#if LOFT_C_SPLIT_ABOVE > 0 && "),
        "LOFT_C_SPLIT_SHIP writes a shipped unit's parts too"
    );
    assert!(
        emitted(&prog, &[], &[("LOFT_C_SPLIT_ABOVE", "77")])
            .contains("#define LOFT_C_SPLIT_ABOVE 77\n"),
        "LOFT_C_SPLIT_ABOVE sets the unit's size"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

#[test]
fn every_member_shape_crosses_from_part_to_part() {
    check("members", &["n_main"]);
}

#[test]
fn a_view_written_through_in_a_later_part_writes_its_slot() {
    check("liveness", &["n_main"]);
}

#[test]
fn stores_made_in_one_part_are_freed_in_another() {
    check("stores", &["n_main", "n_grow", "n_build"]);
}

#[test]
fn a_loop_match_block_value_return_and_generator_answer_as_whole() {
    check("control", &["n_main", "n_looped", "n_chosen"]);
}

#[test]
fn a_split_before_the_tail_value_and_around_an_early_return() {
    check("boundary", &["n_main", "n_tail", "n_early"]);
}

/// A body holding `#ifdef LOFT_VERIFY` (an invariant memo's check inside a statement, and a
/// top-level region declaring that check's temporaries) splits, and its parts compile and
/// answer with the conditionals both off and on: no part boundary falls inside one, and a
/// local declared under one is declared under it wherever the split writes it.
///
/// @falsified-at: 246158f1e9 — the split left every body with a directive whole, so the trace
///   names no part of `n_main` and `check` fails "`n_main` was not split".
///   CHANNEL: the split trace, on `--native-c`; the value under `-DLOFT_VERIFY` (the cell's
///   assertions).
///   ARMED: LOFT_C_SPLIT=4 (set by the test).
#[test]
fn a_body_with_conditionals_splits_and_answers_with_them_off_and_on() {
    check("verify", &["n_main"]);
    if !have_cc() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("loft-c-split-verify-{}", std::process::id()));
    loft::file_access::create_dir_all(&dir).unwrap();
    let prog = dir.join("verify.loft");
    loft::file_access::write(
        &prog,
        loft::file_access::read_to_string(cell("verify")).unwrap(),
    )
    .unwrap();
    let unit = emitted(&prog, &[], &[("LOFT_C_SPLIT", "4")]);
    assert!(
        unit.contains("n_main__fr__part")
            && unit.lines().any(|l| l == "#ifdef LOFT_VERIFY")
            && unit
                .lines()
                .any(|l| l.starts_with(' ') && l.trim() == "#ifdef LOFT_VERIFY"),
        "the cell no longer writes both a top-level and a nested conditional"
    );
    let exe = dir.join("verify-exe");
    let mut cc = loft::platform::process::harness_command("cc");
    cc.args([
        "-std=c11",
        "-O1",
        "-DLOFT_CALL_CHAIN",
        "-DLOFT_VERIFY",
        "-w",
    ])
    .arg(loft::file_access::with_extension(&prog, "1.c"))
    .arg("-o")
    .arg(&exe)
    .arg("-lm");
    // The loader and threads the runtime links, as the platform names them.
    cc.args(loft::platform::c_thread_link_args());
    let built = cc.output().expect("cc runs");
    assert!(built.status.success(), "-DLOFT_VERIFY: {built:?}");
    let run = loft::platform::process::harness_command(&exe)
        .output()
        .expect("the program runs");
    let _ = loft::file_access::remove_dir_all(&dir);
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "verify ok\n",
        "-DLOFT_VERIFY: {run:?}"
    );
}

/// A shipped unit is the C build that carries value records (a semantics build ships the live
/// tier and takes no whole-program rewrite), so the site-gate case of
/// `tests/c_split/ship_value_before_frees.loft` is seen only there; the interpreter is the control.
#[test]
fn a_call_before_its_blocks_frees_is_the_blocks_value_in_a_shipped_unit() {
    let name = "ship_value_before_frees";
    let want = format!("{name} ok\n");
    for backend in [&["--interpret"][..], &["--native-c", "--ship"][..]] {
        if backend[0] != "--interpret" && !have_cc() {
            continue;
        }
        let r = loft::platform::process::harness_command(loft_bin())
            .args(backend)
            .arg("--no-warnings")
            .arg(cell(name))
            .env("LOFT_TIMEOUT", "300")
            .env("LOFT_NATIVE_NO_CACHE", "1")
            .output()
            .expect("loft runs");
        let err = String::from_utf8_lossy(&r.stderr);
        assert_eq!(
            String::from_utf8_lossy(&r.stdout),
            want,
            "{name} on {backend:?}: {err}"
        );
        assert!(r.status.success(), "{name} on {backend:?}: {err}");
    }
}

/// `@C169`: a C unit carries its whole runtime and compiles alone — it includes no file of
/// loft's (only the system's `<...>` headers) and defines the runtime it calls, a cold helper
/// such as the leak report included.  A build that compiled the runtime apart would write an
/// include or a bare declaration here instead.
///
/// @falsified-at: none — the decision keeps the shape every build already has, so no earlier
/// build fails it; it goes red on the first build that moves the runtime out of the unit.
#[test]
fn a_unit_carries_its_runtime_and_compiles_alone() {
    let dir = std::env::temp_dir().join(format!("loft-c-unit-whole-{}", std::process::id()));
    loft::file_access::create_dir_all(&dir).unwrap();
    let prog = dir.join("small.loft");
    loft::file_access::write(&prog, "fn main() {\n    println(\"{1 + 2}\");\n}\n").unwrap();
    for args in [&[][..], &["--ship"][..]] {
        let unit = emitted(&prog, args, &[]);
        assert!(
            !unit
                .lines()
                .any(|l| l.trim_start().starts_with("#include \"")),
            "{args:?}: the unit includes a file of loft's"
        );
        assert!(
            unit.contains("static void loft_leak_report(loft_cx *cx) {"),
            "{args:?}: the unit defines the runtime it calls"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}
