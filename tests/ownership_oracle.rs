// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
//! The store records' standing gates, on the one lifetime report (`LOFT_LIFETIME_CHECK`,
//! `@PLN228`, STORE_RECORDS.md § The checks).  Each is compile-only (`--emit-image`), so it
//! runs no program:
//!
//! - **no crying wolf** — the report is clean on the verified-correct corpus and on every
//!   generated fuzz cell;
//! - **true positives** — each injected defect (a dropped free of an owned store, of an adopted
//!   return buffer, a free of a borrowed view, of a never-free binding) is reported, and the same
//!   program without the injection is clean;
//! - **observer** — the report does not change the shipped IR or bytecode;
//! - **the ratchet** — the problem count over `tests/scripts` and the language suite does not
//!   rise (`records_lifetime_ratchet`, ci.yml's required `leak-scan` job).
//!
//! The ownership oracle's dump modes (`LOFT_OWN_ORACLE=own`) keep two gates here: its fact reads
//! the same on both backends (`oracle_fact_is_backend_identical_si2`), and it agrees with the
//! shipped fact on a slot-tagged projection
//! (`the_oracle_reads_a_slot_tagged_projection_as_a_borrow`).

use loft::file_access as fa;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

mod common;

fn loft_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The lifetime report of `file`, compiled only with the `--lib` directories given and any
/// extra env: its problem lines (the function, the rule, the kind and the reason,
/// tab-separated), or `None` when it printed no report (a program that does not compile).
fn lifetime_report_of(
    file: &Path,
    libs: &[String],
    extra_env: &[(&str, &str)],
) -> Option<BTreeSet<String>> {
    static RUN: AtomicUsize = AtomicUsize::new(0);
    let image = std::env::temp_dir().join(format!(
        "loft_lifetime_{}_{}.store",
        std::process::id(),
        RUN.fetch_add(1, Ordering::Relaxed)
    ));
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.current_dir(root());
    for lib in libs {
        cmd.arg("--lib").arg(lib);
    }
    cmd.arg("--emit-image")
        .arg(&image)
        .arg(file)
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_TIMEOUT", "120")
        .env("LOFT_LIFETIME_CHECK", "-");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("the loft binary must be runnable");
    let _ = fa::remove_file(&image);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !stderr.lines().any(|l| l.starts_with("# ")) {
        return None;
    }
    Some(
        stderr
            .lines()
            .filter(|l| !l.starts_with('#') && l.matches('\t').count() >= 5)
            .map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                format!("{}\t{}\t{}\t{}", f[1], f[2], f[3], f[5])
            })
            .collect(),
    )
}

/// The lifetime report of a program that must compile.  Panics when it printed none — a gate
/// that reads silence as clean proves nothing.
fn lifetime_report(file: &Path, extra_env: &[(&str, &str)]) -> BTreeSet<String> {
    lifetime_report_of(file, &[], extra_env).unwrap_or_else(|| {
        panic!(
            "no lifetime report for {} (did it compile?)",
            file.display()
        )
    })
}

/// The verified-correct corpus the records must stay silent on (no crying wolf): the @PLN94
/// probes, the collection-capture stress, and the shapes two ownership derivations once
/// disagreed on.
const CLEAN_CORPUS: &[&str] = &[
    "doc/claude/plans/94-cfg-ownership-dataflow/probes/00-a1b-silent-blindspot.loft",
    "doc/claude/plans/94-cfg-ownership-dataflow/probes/01-cfg-corpus.loft",
    "doc/claude/plans/94-cfg-ownership-dataflow/probes/02-loops-rd.loft",
    "doc/claude/plans/94-cfg-ownership-dataflow/probes/03-ownership.loft",
    "doc/claude/plans/94-cfg-ownership-dataflow/probes/04-precision.loft",
    "doc/claude/plans/94-cfg-ownership-dataflow/probes/05-interproc.loft",
    "doc/claude/plans/94-cfg-ownership-dataflow/probes/06-capture.loft",
    "tests/scripts/505-collection-capture.loft",
    "tests/scripts/85-struct-copy-return-owned.loft",
    "tests/scripts/1017b-a-conditional-borrow-into-its-own-binding.loft",
    "tests/scripts/1326-a-captured-keyed-collection-rebind-replaces.loft",
    "tests/scripts/1331-a-repointed-literal-accumulator-is-detached.loft",
    // Every assignment of a witnessed local mixes ownership; the witness alone releases it.
    "tests/scripts/1200-a-nullable-record-local-frees-what-it-displaces.loft",
    A1B_UAF,
];

const A1B_UAF: &str = "tests/scripts/85-temp-subject-borrow-return-uaf.loft";

/// No crying wolf: the records report nothing across the verified-correct corpus.
#[test]
fn records_clean_on_correct_corpus() {
    for &f in CLEAN_CORPUS {
        let problems = lifetime_report(&root().join(f), &[]);
        assert!(
            problems.is_empty(),
            "the store records flagged correct code in {f}:\n{}",
            problems.into_iter().collect::<Vec<_>>().join("\n")
        );
    }
}

/// The known-wrong A1b plan (the promotion collapse: a temp subject built INTO the return
/// buffer, then a borrowed view of it returned) fails its own fixture at run time, and the
/// correct default does not — the run-time channel this class is caught on.
///
/// It takes all three opt-outs to reach that plan: `LOFT_NO_A1B` restores the collapse,
/// loft#872's work-ref/argument step-over keeps the roles apart anyway, and loft#1078's
/// pass-2-only mint site cannot be handed the promoted buffer.  Any one of the three makes the
/// fixture right — independent guards on the same collapse.
#[test]
fn the_a1b_wrong_plan_fails_at_run_time() {
    let wrong_env: &[(&str, &str)] = &[
        ("LOFT_NO_A1B", "1"),
        ("LOFT_NO_WORKREF_STEPOVER", "1"),
        ("LOFT_NO_P2_OBJECT_WORKREF", "1"),
    ];
    let run = |env: &[(&str, &str)]| -> (bool, String) {
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.arg("--interpret")
            .arg(root().join(A1B_UAF))
            .env("LOFT_NO_CACHE", "1");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("run loft");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (wrong_ok, wrong_err) = run(wrong_env);
    assert!(
        !wrong_ok && wrong_err.contains("assertion failed"),
        "the known-wrong A1b plan must fail its fixture at run time; got ok={wrong_ok}:\n{wrong_err}"
    );
    let (right_ok, right_err) = run(&[]);
    assert!(
        right_ok,
        "the correct default plan must pass its fixture:\n{right_err}"
    );
}

/// Observer: the report changes nothing shipped — `introspect` (the IR and bytecode) is
/// byte-identical with the lifetime check on and off.
#[test]
fn the_lifetime_check_is_a_pure_observer() {
    let introspect = |on: bool| {
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.arg("introspect").arg(root().join(A1B_UAF));
        if on {
            cmd.env("LOFT_LIFETIME_CHECK", "-");
        }
        let out = cmd.output().expect("run loft introspect");
        out.stdout // the report goes to stderr; stdout is the shipped artefact
    };
    assert_eq!(
        introspect(false),
        introspect(true),
        "the lifetime check changed shipped `introspect` output"
    );
}

/// The ownership fact (`LOFT_OWN_ORACLE=own`) is computed at compile time, so it reads
/// identically under `--interpret` and `--native` (`@FR-O-NoDiverge`).  Release-gated.
#[test]
#[ignore = "native backend needs a C compile per run — runs nightly in miri.yml's `release-gate-sweeps` job; by hand: `cargo test --release --test ownership_oracle oracle_fact_is_backend_identical_si2 -- --ignored`"]
fn oracle_fact_is_backend_identical_si2() {
    let own_facts = |native: bool| -> Vec<String> {
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.arg(if native { "--native" } else { "--interpret" })
            .arg(root().join("doc/claude/plans/94-cfg-ownership-dataflow/probes/03-ownership.loft"))
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_OWN_ORACLE", "own")
            .env("LOFT_TIMEOUT", "120");
        let out = cmd.output().expect("the loft binary must be runnable");
        let mut v: Vec<String> = String::from_utf8_lossy(&out.stderr)
            .lines()
            .filter(|l| l.starts_with("OWN "))
            .map(str::to_string)
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        own_facts(false),
        own_facts(true),
        "the ownership fact differs between --interpret and --native — @FR-O-NoDiverge violated"
    );
}

/// Worker count for parallel `loft --emit-image` sweeps (`common::lanes` under nextest, overridable
/// via `LOFT_LIFETIME_THREADS`).
fn lifetime_worker_lanes() -> usize {
    if let Some(n) = std::env::var("LOFT_LIFETIME_THREADS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
    {
        return n.max(1);
    }
    common::lanes::lanes(common::lanes::UNDER_NEXTEST)
}

/// No crying wolf at generative scale: every `program_ownership` case the @PLN85 fuzz grammar
/// generates (9 shapes × 2 values × 3 churn = 54) reads clean.
// @speed 3.6
#[test]
fn records_clean_on_generated_fuzz_corpus() {
    let fuzz_dir = root().join("doc/claude/plans/85-store-lifetime-retirement/fuzz");
    let cells = std::env::temp_dir().join(format!("loft_oracle_fuzz_{}", std::process::id()));
    let _ = fa::remove_dir_all(&cells);
    fa::create_dir_all(&cells).expect("create cell dir");
    let generated = loft::platform::process::harness_command("python3")
        .arg(fuzz_dir.join("grammar_gen.py"))
        .arg("--out")
        .arg(&cells)
        .output()
        .expect("python3 must run the grammar generator");
    assert!(
        generated.status.success(),
        "grammar_gen failed: {}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let mut cell_paths: Vec<PathBuf> = fa::read_dir(&cells)
        .expect("read cells")
        .into_iter()
        .map(|e| e.os_spelling())
        .filter(|p| fa::has_extension(p, "loft"))
        .collect();
    cell_paths.sort();
    let count = cell_paths.len();
    let workers = lifetime_worker_lanes().min(count.max(1));
    let next_idx = AtomicUsize::new(0);
    let mut per_worker: Vec<Vec<(usize, String)>> = (0..workers).map(|_| Vec::new()).collect();
    std::thread::scope(|s| {
        for slot in &mut per_worker {
            let paths_ref = &cell_paths;
            let cursor = &next_idx;
            s.spawn(move || {
                loop {
                    let i = cursor.fetch_add(1, Ordering::Relaxed);
                    if i >= paths_ref.len() {
                        break;
                    }
                    let path = &paths_ref[i];
                    let problems = lifetime_report(path, &[]);
                    if !problems.is_empty() {
                        slot.push((
                            i,
                            format!(
                                "{}:\n{}",
                                fa::file_name(path).unwrap(),
                                problems.into_iter().collect::<Vec<_>>().join("\n")
                            ),
                        ));
                    }
                }
            });
        }
    });
    let mut indexed: Vec<(usize, String)> = per_worker.into_iter().flatten().collect();
    indexed.sort_by_key(|(i, _)| *i);
    let offenders: Vec<String> = indexed.into_iter().map(|(_, msg)| msg).collect();
    let _ = fa::remove_dir_all(&cells);
    assert!(count >= 54, "expected ≥54 generated cells, got {count}");
    assert!(
        offenders.is_empty(),
        "the store records cried wolf on {} generated fuzz cell(s):\n{}",
        offenders.len(),
        offenders.join("\n---\n")
    );
}

/// The programs the ratchet must read a report of, at least: every compiling program of
/// `tests/scripts` and the suite reports, so a sweep that read far fewer read silence.
const LIFETIME_REPORTS_FLOOR: usize = 3000;

#[test]
#[ignore = "sweeps tests/scripts, selfhost/front/cells and the suite — runs on every PR in ci.yml's `leak-scan` job; by hand: `cargo test --release --test ownership_oracle records_lifetime_ratchet -- --ignored`"]
fn records_lifetime_ratchet() {
    let dir = root().join("tests/scripts");
    let mut paths: Vec<PathBuf> = fa::read_dir(&dir)
        .expect("read tests/scripts")
        .into_iter()
        .map(|e| e.os_spelling())
        .filter(|p| fa::has_extension(p, "loft"))
        .collect();
    paths.sort();
    // The self-hosted front end's cells: the tester's try gate checks them per program, and
    // three compiler defects showed there first (loft#2644, #2645, #2646).
    let cells = root().join("selfhost/front/cells");
    let mut cell_paths: Vec<PathBuf> = fa::read_dir(&cells)
        .expect("read selfhost/front/cells")
        .into_iter()
        .map(|e| e.os_spelling())
        .filter(|p| fa::has_extension(p, "loft"))
        .collect();
    cell_paths.sort();
    paths.extend(cell_paths);
    paths.extend(common::corpus::suite_programs());
    let tests_lib = root().join("tests/lib").to_string_lossy().to_string();
    let workers = lifetime_worker_lanes().min(paths.len().max(1));
    let next_idx = AtomicUsize::new(0);
    let total_reports = AtomicUsize::new(0);
    let mut per_worker: Vec<Vec<(usize, String)>> = (0..workers).map(|_| Vec::new()).collect();
    std::thread::scope(|s| {
        for slot in &mut per_worker {
            let paths_ref = &paths;
            let dir_ref = &dir;
            let lib_ref = &tests_lib;
            let cursor = &next_idx;
            let reports_ref = &total_reports;
            s.spawn(move || {
                let mut local_reports = 0usize;
                loop {
                    let i = cursor.fetch_add(1, Ordering::Relaxed);
                    if i >= paths_ref.len() {
                        break;
                    }
                    let path = &paths_ref[i];
                    let source = fa::read_to_string(path).unwrap_or_default();
                    let mut libs = common::corpus::args_lib_dirs(&source, path);
                    if path.starts_with(dir_ref) {
                        libs.push(lib_ref.clone());
                    }
                    let Some(problems) = lifetime_report_of(path, &libs, &[]) else {
                        continue;
                    };
                    local_reports += 1;
                    for p in problems {
                        slot.push((i, format!("{}: {p}", path.display())));
                    }
                }
                reports_ref.fetch_add(local_reports, Ordering::Relaxed);
            });
        }
    });
    let reports = total_reports.load(Ordering::Relaxed);
    let mut indexed: Vec<(usize, String)> = per_worker.into_iter().flatten().collect();
    indexed.sort_by_key(|(i, _)| *i);
    let found: Vec<String> = indexed.into_iter().map(|(_, line)| line).collect();
    assert!(
        reports >= LIFETIME_REPORTS_FLOOR,
        "the ratchet read only {reports} lifetime reports (floor {LIFETIME_REPORTS_FLOOR}): \
         most programs did not compile"
    );
    // Every program over `tests/scripts`, `selfhost/front/cells` and the suite reads clean: a line is a records gap or a
    // compiler defect, fixed in the three places (STORE_RECORDS.md § Every new defect).
    assert!(
        found.is_empty(),
        "lifetime problems ({}), each a records gap or a compiler defect:\n{}",
        found.len(),
        found.join("\n")
    );
    eprintln!(
        "lifetime ratchet: {} problem(s) over {reports} report(s) ({workers} lane(s))",
        found.len()
    );
}

/// An injected defect is reported, and the program without it is clean: `inject` is the env
/// that makes the compiler emit the defect, `function` the function the report must name, and
/// `name` the variable its reason must name.
fn injected_is_reported(file: &str, inject: (&str, &str), function: &str, name: &str) {
    let mine = |env: &[(&str, &str)]| -> Vec<String> {
        lifetime_report(&root().join(file), env)
            .into_iter()
            .filter(|p| p.starts_with(&format!("{function}\t")))
            .collect()
    };
    let clean = mine(&[]);
    assert!(
        clean.is_empty(),
        "the records cried wolf on the un-injected {file}: {clean:?}"
    );
    let injected = mine(&[inject]);
    assert!(
        injected.iter().any(|p| p.contains(&format!("`{name}`"))),
        "the records FAILED to report the injected defect ({}={}) in {function} (vacuous?): {injected:?}",
        inject.0,
        inject.1
    );
}

/// A dropped free of a vector local's `OpDatabase` store (`__vdb_1`) is a leak.
#[test]
fn records_flag_an_injected_leak() {
    injected_is_reported(
        "doc/claude/plans/94-cfg-ownership-dataflow/probes/07-leak-positive-control.loft",
        ("LOFT_OWN_INJECT_DROP_FREE", "__vdb_1"),
        "n_make_local",
        "buf",
    );
}

/// A dropped free of the hidden return buffer a caller allocates and adopts (`__ref_1`, not
/// `OpDatabase`-minted in the caller) is a leak.
#[test]
fn records_flag_an_injected_adopted_leak() {
    injected_is_reported(
        "doc/claude/plans/94-cfg-ownership-dataflow/probes/09-adopt-leak-positive-control.loft",
        ("LOFT_OWN_INJECT_DROP_FREE", "__ref_1"),
        "n_use_adopted",
        "adopted",
    );
}

/// A free of a dep-carrying view (`bview`) of a store its copy owns frees that store twice.
#[test]
fn records_flag_an_injected_free_of_a_view() {
    injected_is_reported(
        "doc/claude/plans/94-cfg-ownership-dataflow/probes/08-overfree-positive-control.loft",
        ("LOFT_OWN_INJECT_FREE_BORROWED", "bview"),
        "n_peek",
        "bview",
    );
}

/// @PLN153 phase 4 — the same view declared `vector<integer>?` (`@FR-L-Null`: the same
/// storage) is the same defect.
#[test]
fn records_flag_an_injected_free_of_a_nullable_view() {
    injected_is_reported(
        "doc/claude/plans/94-cfg-ownership-dataflow/probes/08b-overfree-positive-control-nullable.loft",
        ("LOFT_OWN_INJECT_FREE_BORROWED", "bview"),
        "n_peek",
        "bview",
    );
}

/// `@FR-O-Override`: a free of a never-free binding (`d`, a nullable local that only views a
/// projection) in a spelling neither backend intercepts releases what it views.
#[test]
fn records_flag_an_injected_free_of_a_never_free_binding() {
    injected_is_reported(
        "tests/scripts/a-nullable-view-local-does-not-free-what-it-displaces.loft",
        ("LOFT_OWN_INJECT_FREE_SKIPFREE", "d"),
        "n_view_arg_field_then_mint",
        "d",
    );
}

/// A closure kept across loop passes, for the stores' facts (`store_facts_tell_each_store_in_the_sources_terms`).
const FACTS_PROG: &str = "struct In { v: vector<integer> }
fn mk(n: integer) -> In { In { v: [1, 2, n] } }
fn every() -> integer {
  w = mk(3);
  first = fn() -> integer { 0 };
  for _ in 0..2 {
    f = fn() -> integer { len(w.v) };
    first = f;
  }
  first()
}
fn main() {
  println(\"{every()}\");
}
";

/// The `STATE` lines the checker prints for `FACTS_PROG` with `LOFT_STORE_FACTS` set as given.
fn store_facts_lines(facts: Option<&str>) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("loft-store-facts-{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let prog = dir.join("p.loft");
    fa::write(&prog, FACTS_PROG).expect("write the program");
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.arg("--interpret")
        .arg(&prog)
        .env("LOFT_OWN_ORACLE", "check-records")
        .env("LOFT_NO_CACHE", "1");
    if let Some(f) = facts {
        cmd.env("LOFT_STORE_FACTS", f);
    }
    let out = cmd.output().expect("run loft");
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter(|l| l.starts_with("STATE "))
        .map(str::to_string)
        .collect()
}

/// The stores' facts (`store_records::store_facts`, STORE_RECORDS.md § The stores' facts)
/// tell what each store does in the source's terms.  For a closure kept across loop passes,
/// `@FR-L-CapKeep` says the record each pass builds is released ONCE, by the last name to let
/// go of it — the rebind of `first` on the next pass, or `first`'s end — and the store it
/// captures once, by `w`'s end or the record's cascade.  The lowering's temps (`__own_w`,
/// `__fkeep_N`, `___clos_1`) never appear; without `LOFT_STORE_FACTS` nothing is printed.
///
/// @falsified-at: hand-measured by the run that wrote this test.
///   CHANNEL: the checker's `STATE` lines on stderr.
///   ARMED: LOFT_STORE_FACTS=n_every (set by the test).
///   WITNESS: with `Run::end_cause` answering `released` for every end, the facts read
///   `ends=10:released,10:with(record@7)` / `ends=8:released,10:released` and the test failed.
#[test]
fn store_facts_tell_each_store_in_the_sources_terms() {
    assert_eq!(
        store_facts_lines(Some("n_every")),
        [
            "STATE n_every: store=mk@4 owners=w in=record@7 ends=10:end(w),10:with(record@7)",
            "STATE n_every: store=record@7 owners=f,first holds=mk@4 ends=8:rebind(first),10:end(first)",
        ],
        "n_every's store facts"
    );
    assert_eq!(
        store_facts_lines(Some("n_mk")),
        ["STATE n_mk: store=new@2 returned"],
        "n_mk's store facts"
    );
    assert!(
        store_facts_lines(None).is_empty(),
        "facts printed without LOFT_STORE_FACTS"
    );
}

/// A generator's `next` with a call fallback read as a temporary, for the findings' terms.
const TERMS_PROG: &str = "struct P { k: text, v: integer }
fn gen() -> iterator<P> { yield P { k: \"b\", v: 2 }; }
fn mkp() -> P { P { k: \"m\", v: 9 } }
fn main() {
  it = gen();
  a = \"{(it#next ?? mkp()).k}\";
  s = \"{(it#next ?? mkp()).k}\";
  println(\"{a}{s}\");
}
";

/// The lines the checker prints for `TERMS_PROG` with the lift's witness switched off (a
/// double free of the fallback's store), and any extra env.  Since loft#2738 an advance is an
/// owned `??` subject and is not lifted, so the advance-subject cure is switched off too.
fn terms_findings(extra: &[(&str, &str)]) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("loft-store-terms-{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let prog = dir.join("p.loft");
    fa::write(&prog, TERMS_PROG).expect("write the program");
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.arg("--interpret")
        .arg(&prog)
        .env("LOFT_OWN_ORACLE", "check-records")
        .env("LOFT_NO_NCC_LITERAL_WITNESS", "1")
        // An advance under `??` is an owned subject (loft#2738): the literal witness alone
        // reopens nothing, so the subject's ownership is switched off too.
        .env("LOFT_NO_NCC_ADVANCE_SUBJECT", "1")
        .env("LOFT_NO_CACHE", "1");
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run loft");
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter(|l| l.starts_with("RED ") || l.starts_with("SHAPE "))
        .map(str::to_string)
        .collect()
}

/// A finding names the program's locals, calls, literals and lines, never the lowering's
/// temps or ops (@PLN237 H5, `store_records::terms`): the double free of a `??` fallback's
/// store reads as "the `P` built at line 6", not `__ref_1` and `OpFreeRef`.
/// `LOFT_STORE_EXPLAIN_ALL` keeps the lowering's text.
///
/// @falsified-at: hand-measured by the run that wrote this test.
///   CHANNEL: the checker's `RED` / `SHAPE` lines on stderr.
///   ARMED: LOFT_NO_NCC_LITERAL_WITNESS=1 + LOFT_NO_NCC_ADVANCE_SUBJECT=1 (set by the test: the
///   defect the findings report).
///   WITNESS: with `terms::raw` answering true, the lines name `__ref_1` and the test fails.
///   HOLDS: the interpreter (the checker is the same on every backend).
#[test]
fn findings_name_the_programs_terms() {
    let lines = terms_findings(&[]);
    assert!(
        !lines.is_empty(),
        "no findings: the program no longer shows the defect"
    );
    for l in &lines {
        let reason = l.split_once(": ").map_or(l.as_str(), |(_, r)| r);
        assert!(
            !reason.contains("`_") && !reason.contains("Op") && !reason.contains("store #"),
            "a finding in the lowering's terms: {l}"
        );
    }
    assert!(
        lines.iter().any(|l| l.contains("the `P` built at line 6")),
        "no finding names the fallback's call: {lines:?}"
    );
    let raw = terms_findings(&[("LOFT_STORE_EXPLAIN_ALL", "1")]);
    assert!(
        raw.iter().any(|l| l.contains("__ref_")),
        "LOFT_STORE_EXPLAIN_ALL lost the lowering's text: {raw:?}"
    );
}

/// A link walked through a `&` parameter (`s = &s.e`) re-points a slot local at a
/// slot-tagged projection: `_slot_s_1 = OpSlotTag(OpGetField(s, …))`.
const SLOT_WALK_PROG: &str = "enum Expr { Num { v: integer }, Neg { e: Expr } }
struct Hd { f: Expr? }
fn depth(x: Expr) -> integer { match x { Num { v } => v, Neg { e } => 1 + depth(e) } }
fn zero_inner(s: &Expr?) {
  #ends \"inherited\"
  while s is Neg { s = &s.e; }
  s = Num { v: 0 };
}
fn main() {
  h = Hd { f: Neg { e: Neg { e: Num { v: 5 } } } };
  zero_inner(h.f);
  println(\"{depth(h.f!)}\");
}
";

/// `@FR-O-Oracle` — the flow-sensitive oracle reads a slot-tagged projection as the borrow it
/// is, as the shipped `ownership_of` does: `OpSlotTag` is one of the structural calls
/// (`use_analysis::classifies_structurally`), never a callee summary, which answers `Owned`
/// for an op with no loft body — the over-free direction the shadow-diff exists to catch.
///
/// @falsified-at: hand-measured by the run that wrote this test, on the build without
///   `OpSlotTag` in `classifies_structurally`.
///   CHANNEL: the `LOFT_OWN_ORACLE=own` shadow-diff on stderr.
///   WITNESS: `DISAGREE v1: mine=Owned B=Borrowed(v0)` under `OWN n_zero_inner`; over the
///   corpus the same shape gave all 30 `mine=Owned B=Borrowed(vN)` lines.
#[test]
fn the_oracle_reads_a_slot_tagged_projection_as_a_borrow() {
    let dir = std::env::temp_dir().join(format!("loft-slot-walk-{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let prog = dir.join("p.loft");
    fa::write(&prog, SLOT_WALK_PROG).expect("write the program");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("--check")
        .arg(&prog)
        .env("LOFT_OWN_ORACLE", "own")
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("run loft");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let mut in_fn = false;
    let mut summary = String::new();
    let mut disagree = Vec::new();
    for l in stderr.lines() {
        if let Some(rest) = l.strip_prefix("OWN ") {
            in_fn = rest.starts_with("n_zero_inner ");
            if in_fn {
                summary = l.to_string();
            }
        } else if in_fn && l.trim_start().starts_with("DISAGREE") {
            disagree.push(l.to_string());
        }
    }
    assert!(
        !summary.is_empty(),
        "the oracle printed no summary for n_zero_inner:\n{stderr}"
    );
    assert!(
        disagree.is_empty(),
        "the oracle disagrees with the shipped fact on a slot-tagged projection: {disagree:?}"
    );
}
