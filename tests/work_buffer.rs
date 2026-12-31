// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! `@FR-R-WorkBuffer` — the admission of a non-escaping vector local, PINNED on the IR of the
//! cells (`tests/scripts/a-non-escaping-vector-local-is-a-caller-buffer.loft`): a promoted
//! local is an ARGUMENT of its function (the IR header names it beside the parameters), a
//! declined one stays a local.  The cells' values pass on either form, so only this pin sees
//! an admission drift; the null road is run here too, since no source can spell it.
use loft::file_access as fa;
use std::path::{Path, PathBuf};
use std::process::Command;

const CELLS: &str = "tests/scripts/a-non-escaping-vector-local-is-a-caller-buffer.loft";

/// Per function: the locals promoted to a caller buffer (the rewrite ON; OFF: always none).
const EXPECTED: &[(&str, &[&str])] = &[
    ("n_c1", &["v"]),        // the probe
    ("n_c2", &["v"]),        // recursion
    ("n_c3", &["xs", "ks"]), // two buffers
    ("n_c4", &[]),           // declared inside a loop: @FR-R-LoopBuffer / @FR-R-LitHoist keep it
    ("n_c5", &["v"]),        // every in-place use, the walk's alias included
    ("n_c6", &["t"]),        // beside the return buffer `out`, numbered after it
    ("n_c7", &["v"]),        // handed by value to a callee answering a scalar
    ("n_c7b", &["v"]),       // the callee answers its parameter — as a copy through its buffer
    ("n_c7c", &[]),          // handed to a `&` parameter
    ("n_c8", &[]),           // a text element
    ("n_c9", &[]),           // assigned a second time
    ("n_c10", &[]), // v copied whole into the return buffer (@FR-R-RetAdopt), w a copy-bind
    ("t_3Acc_bump", &["v"]), // a method
    ("n_c12w", &[]), // a par worker
    ("n_c12", &["out"]), // the par caller's own collector
    ("n_c13", &["v"]), // an early return
    ("n_c15", &["acc"]), // a buffer-holding caller
    ("n_c16", &["v"]), // beside a parse-time return buffer of its own
    ("n_c17leaf", &["v"]),
    ("n_c20c", &["v"]),
    ("n_c21", &["w"]),
];

/// Per function: how many of its work-refs the transitive clause promotes onward, and how
/// many it keeps (a callee on a cycle with the function).
const EXPECTED_REFS: &[(&str, usize, usize)] = &[
    ("n_c2", 0, 1),   // the self-call's buffer: one per activation
    ("n_c15", 1, 0),  // c1's buffer, handed down from main
    ("n_c17", 1, 0),  // the wrapper
    ("n_c17o", 1, 0), // the wrapper's caller: the buffer climbs to main
    // The leaf's buffer onward, and the self-call takes that same forwarded buffer from the
    // frame's pool (loft#1697): a forwarded buffer holds nothing across a call, so the inner
    // activation may use it.  Per site, the self-call minted a buffer of its own every call.
    ("n_c18", 1, 0),
    // Three calls, two callees, each taking one `vector<integer>`: calls in a frame never
    // overlap, so the pool gives them ONE buffer (loft#1697) — per site it was three.
    ("n_c19", 1, 0),
    ("n_c20w", 0, 1), // its callee calls back into it with the buffer live
    ("n_c21", 1, 0),  // c17leaf's buffer, forwarded beside its own
    ("n_c21o", 2, 0), // both of c21's: they climb to main
];

fn loft() -> Command {
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.env("LOFT_TIMEOUT", "120")
        .env_remove("LOFT_NO_WORK_BUFFER")
        .env_remove("LOFT_WORK_BUFFER_NULL");
    cmd
}

fn cells() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(CELLS)
}

/// The IR and the trace of the cells, with `env` on top of the pin's own.
fn introspect(env: &[(&str, &str)]) -> (String, String) {
    let mut cmd = loft();
    cmd.arg("introspect")
        .arg(cells())
        .env("LOFT_TRACE_WORK_BUFFER", "1");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft introspect");
    let ir = String::from_utf8_lossy(&out.stdout).into_owned();
    let trace = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        ir.contains("fn n_c1("),
        "no IR printed (exit {:?}): {trace}",
        out.status
    );
    (ir, trace)
}

/// The locals the trace names as promoted in `name`, in trace order.
fn promoted_in(trace: &str, name: &str) -> Vec<String> {
    let head = format!("[work-buffer] fn={name} local=");
    trace
        .lines()
        .filter_map(|l| l.strip_prefix(&head))
        .filter_map(|rest| {
            rest.strip_suffix(" PROMOTED to a caller buffer")
                .map(str::to_string)
        })
        .collect()
}

/// The work-refs of `name` the trace reports promoted onward and kept, each named once
/// (every round of the fixpoint judges a kept ref again).
fn refs_in(trace: &str, name: &str) -> (Vec<String>, Vec<String>) {
    let head = format!("[work-buffer] fn={name} ref=");
    let (mut promoted, mut kept) = (Vec::new(), Vec::new());
    for rest in trace.lines().filter_map(|l| l.strip_prefix(&head)) {
        let (r, verdict) = rest.split_once(' ').unwrap_or((rest, ""));
        let list = if verdict == "PROMOTED onward" {
            &mut promoted
        } else {
            &mut kept
        };
        if !list.iter().any(|x| x == r) {
            list.push(r.to_string());
        }
    }
    (promoted, kept)
}

/// The IR header of `fn <name>(…)`: its parameter list as printed, up to the `)` that closes
/// it — a tuple parameter's type (`var_self: (i64,)`) holds parentheses of its own.
fn header_of<'a>(ir: &'a str, name: &str) -> &'a str {
    let head = format!("\nfn {name}(");
    let start = ir
        .find(&head)
        .unwrap_or_else(|| panic!("{name} was not printed"));
    let rest = &ir[start + head.len()..];
    let mut depth = 0usize;
    let end = rest
        .char_indices()
        .find(|&(_, c)| match c {
            '(' => {
                depth += 1;
                false
            }
            ')' if depth == 0 => true,
            ')' => {
                depth -= 1;
                false
            }
            _ => false,
        })
        .map_or(rest.len(), |(i, _)| i);
    &rest[..end]
}

/// The header names `local` as a parameter, in the bytecode spelling (`v:vector<…>`).
fn names_parameter(header: &str, local: &str) -> bool {
    header
        .split(", ")
        .any(|p| p.starts_with(&format!("{local}:")))
}

#[test]
fn a_non_escaping_local_is_promoted_and_anything_else_keeps_its_store() {
    let (ir, trace) = introspect(&[]);
    for (name, expected) in EXPECTED {
        assert_eq!(
            promoted_in(&trace, name),
            expected.to_vec(),
            "{name}: the promoted locals — the cell's admission moved"
        );
        // And the promotion is real: a promoted local is a PARAMETER of its function.
        for local in *expected {
            assert!(
                names_parameter(header_of(&ir, name), local),
                "{name}: `{local}` was reported promoted but is no parameter"
            );
        }
    }
}

/// The transitive clause: a promoted work-ref is a parameter of its function, and every
/// function the cells hold that is not pinned here has no work-ref promoted.
#[test]
fn a_handed_down_buffer_climbs_to_the_frame_that_loops() {
    let (ir, trace) = introspect(&[]);
    for (name, promoted, kept) in EXPECTED_REFS {
        let (p, k) = refs_in(&trace, name);
        assert_eq!(
            (p.len(), k.len()),
            (*promoted, *kept),
            "{name}: work-refs promoted onward / kept — promoted {p:?}, kept {k:?}"
        );
        for r in &p {
            assert!(
                names_parameter(header_of(&ir, name), r),
                "{name}: `{r}` was reported promoted onward but is no parameter"
            );
        }
    }
    for line in trace.lines().filter(|l| l.ends_with(" PROMOTED onward")) {
        let name = line
            .strip_prefix("[work-buffer] fn=")
            .and_then(|r| r.split_once(' '))
            .map_or("", |(n, _)| n);
        assert!(
            EXPECTED_REFS.iter().any(|(n, _, _)| *n == name),
            "an unpinned function promoted a work-ref onward: {line}"
        );
    }
}

/// A caller takes a callee's buffers in ONE patch, once the callee is final: `c21` declares a
/// buffer and forwards `c17leaf`'s, and `c21o` takes the two together, as it would with `c21`
/// placed from a header.  Taken in instalments — the declared buffer first, the forwarded one a
/// round later — the caller's refs are numbered by the round each was minted in, so a
/// whole-program build and a per-file one number them differently (`@PLN249`,
/// `work_buffer::callee_first_groups`).
///
/// @falsified-at: da7d4fdbda — the transitive clause in definition order: `c21o` takes `c21`'s
/// buffers as `1 → 2 of 2`, then `2 → 3 of 3`.
#[test]
fn a_caller_takes_a_callees_buffers_once_it_is_final() {
    let (_, trace) = introspect(&[]);
    let takes: Vec<&str> = trace
        .lines()
        .filter(|l| l.starts_with("[work-buffer] fn=n_c21o call of n_c21 takes its buffers:"))
        .collect();
    assert_eq!(
        takes,
        ["[work-buffer] fn=n_c21o call of n_c21 takes its buffers: 1 → 3 of 3"],
        "c21o takes c21's buffers in one patch"
    );
}

#[test]
fn the_switch_keeps_every_local() {
    let (ir, trace) = introspect(&[("LOFT_NO_WORK_BUFFER", "1")]);
    assert!(
        !trace.contains("PROMOTED"),
        "LOFT_NO_WORK_BUFFER=1 must promote nothing:\n{trace}"
    );
    for (name, expected) in EXPECTED {
        for local in *expected {
            assert!(
                !names_parameter(header_of(&ir, name), local),
                "{name}: LOFT_NO_WORK_BUFFER=1 must leave `{local}` a local"
            );
        }
    }
}

/// The null road: every caller-side buffer left at the sentinel, so each promoted callee
/// mints a store of its own and releases it at exit — the same values, no leak.
#[test]
fn the_null_road_answers_the_same_and_leaks_nothing() {
    let out = loft()
        .arg("--interpret")
        .arg(cells())
        .env("LOFT_WORK_BUFFER_NULL", "1")
        .env("LOFT_STORES", "warn")
        .output()
        .expect("spawn loft");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("done"),
        "the cells failed on the null road (exit {:?}):\n{stdout}\n{stderr}",
        out.status
    );
    assert!(
        !stderr.contains("not freed") && !stderr.contains("leak"),
        "a store leaked on the null road:\n{stderr}"
    );
}

// ── the result clause ──────────────────────────────────────────────────────────────────

const RESULT_CELLS: &str = "tests/scripts/a-result-read-in-place-is-a-caller-buffer.loft";

/// Per function: the result refs the result clause promotes (the rewrite ON; OFF: none).
const EXPECTED_RESULTS: &[(&str, &[&str])] = &[
    ("n_weigh", &["__ref_1"]),            // the probe: an index walk
    ("n_weigh_q", &["__ref_1"]),          // the `?` read
    ("n_sizes", &["__ref_1"]),            // a `for` over the result
    ("n_heavy", &["__ref_1"]),            // text elements
    ("n_sum_evens", &["__ref_1"]),        // scalar elements
    ("n_cross", &["__ref_1", "__ref_2"]), // two results alive together
    ("n_styles", &["__ref_1"]),
    ("n_first_word", &["__ref_1"]), // answers a text through a buffer of its own
    ("n_note", &["__ref_1"]),       // an element's text stored in the caller's record
    ("n_deep", &["__ref_1"]),       // calls itself: that is what runs it again
    ("n_pass", &[]),                // the result is the answer: the call fills the return buffer
    ("n_grown", &[]),               // appended to
    ("n_bag", &[]),                 // stored whole in a record
    ("n_via", &[]),                 // handed to a callee
    ("n_bump", &[]),                // an element written
    ("n_guarded", &["__ref_1"]),    // an exit before the call
    ("n_once", &[]),                // no call of it stands in a loop
    ("n_c14w", &[]),                // a par worker has no result of its own
    ("n_mix", &["__ref_1"]),
];

fn result_introspect(env: &[(&str, &str)]) -> (String, String) {
    let mut cmd = loft();
    cmd.arg("introspect")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join(RESULT_CELLS))
        .env_remove("LOFT_NO_RESULT_BUFFER")
        .env("LOFT_TRACE_WORK_BUFFER", "1");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft introspect");
    let ir = String::from_utf8_lossy(&out.stdout).into_owned();
    let trace = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        ir.contains("fn n_weigh("),
        "no IR printed (exit {:?}): {trace}",
        out.status
    );
    (ir, trace)
}

/// The IR header line of `fn <name>(…)`, whole: a record element type prints a `)` of its
/// own (`vector<ref(Run)>`), which is where `header_of` stops.
fn header_line_of<'a>(ir: &'a str, name: &str) -> &'a str {
    let head = format!("\nfn {name}(");
    let start = ir
        .find(&head)
        .unwrap_or_else(|| panic!("{name} was not printed"));
    let rest = &ir[start + head.len()..];
    &rest[..rest.find('\n').unwrap_or(rest.len())]
}

/// The result refs the trace names as promoted in `name`, in trace order.
fn results_in(trace: &str, name: &str) -> Vec<String> {
    let head = format!("[work-buffer] fn={name} result=");
    trace
        .lines()
        .filter_map(|l| l.strip_prefix(&head))
        .filter_map(|rest| {
            rest.strip_suffix(" PROMOTED to a caller buffer")
                .map(str::to_string)
        })
        .collect()
}

#[test]
fn a_result_only_read_is_promoted_and_any_other_use_keeps_its_mint() {
    let (ir, trace) = result_introspect(&[]);
    for (name, expected) in EXPECTED_RESULTS {
        assert_eq!(
            results_in(&trace, name),
            expected.to_vec(),
            "{name}: the promoted result refs — the cell's admission moved"
        );
        for r in *expected {
            assert!(
                names_parameter(header_line_of(&ir, name), r),
                "{name}: `{r}` was reported promoted but is no parameter"
            );
        }
    }
    // Every other function of the cells keeps its refs: an admission nobody pinned is a move.
    for line in trace
        .lines()
        .filter(|l| l.contains(" result=") && l.ends_with(" PROMOTED to a caller buffer"))
    {
        let name = line
            .strip_prefix("[work-buffer] fn=")
            .and_then(|r| r.split_once(' '))
            .map_or("", |(n, _)| n);
        assert!(
            EXPECTED_RESULTS.iter().any(|(n, _)| *n == name),
            "an unpinned function had a result ref promoted: {line}"
        );
    }
}

#[test]
fn the_result_switch_keeps_every_mint() {
    let (ir, trace) = result_introspect(&[("LOFT_NO_RESULT_BUFFER", "1")]);
    assert!(
        !trace.contains(" result="),
        "LOFT_NO_RESULT_BUFFER=1 must judge no result ref:\n{trace}"
    );
    for (name, expected) in EXPECTED_RESULTS {
        for r in *expected {
            assert!(
                !names_parameter(header_line_of(&ir, name), r),
                "{name}: LOFT_NO_RESULT_BUFFER=1 must leave `{r}` a local"
            );
        }
    }
}

/// The null road of a promoted reader: handed no buffer it mints its own and releases it
/// at its exit — the same values, nothing left alive.
#[test]
fn a_reader_handed_no_buffer_answers_the_same_and_leaks_nothing() {
    let out = loft()
        .arg("--interpret")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join(RESULT_CELLS))
        .env_remove("LOFT_NO_RESULT_BUFFER")
        .env("LOFT_WORK_BUFFER_NULL", "1")
        .env("LOFT_STORES", "warn")
        .output()
        .expect("spawn loft");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("done"),
        "the cells failed on the null road (exit {:?}):\n{stdout}\n{stderr}",
        out.status
    );
    assert!(
        !stderr.contains("not freed") && !stderr.contains("leak"),
        "a store leaked on the null road:\n{stderr}"
    );
}

// ── the function-value clause ──────────────────────────────────────────────────────────

/// `@FR-R-WorkBuffer` — a call's result that is only read is the caller's buffer whatever number
/// the first pass gave it: `names` reads `listed`'s vector and answers its own, and the first
/// pass numbers the buffer of the call before the answer's.  A number follows what a build had
/// declared by then, so an admission that asks it makes a function's parameters depend on the
/// build.  `both`, with two such calls, takes them in the order its body does.
/// @falsified-at: 06e99b29a3 — under `LOFT_NO_RENUMBER_VARS=1` `names` has no parameter for it.
///   CHANNEL: the IR header of each function.
///   WITNESS: "keeps its mint: numbered before an argument".
///   HOLDS: `listed`, which takes its answer's buffer alone.
#[test]
fn a_results_buffer_is_the_callers_whatever_the_first_pass_numbered_it() {
    let dir = std::env::temp_dir().join(format!("loft-work-buffer-{}", std::process::id()));
    fa::create_dir_all(&dir).expect("scratch");
    let src = dir.join("names.loft");
    fa::write(
        &src,
        r#"struct R { a: integer, t: text }
fn listed(n: integer) -> vector<R> { [for i in 0..n { R { a: i, t: "r{i}" } }] }
fn names(n: integer) -> vector<text> { [for r in listed(n) { r.t }] }
fn both(n: integer) -> text {
  one = listed(n)[0];
  two = listed(n + 1)[1];
  if one == null || two == null { return "none"; }
  "{one!.t}+{two!.t}"
}
fn main() { for n in 1..4 { println("{names(n)} {both(n)}"); } }
"#,
    )
    .expect("write the program");
    let out = loft()
        .arg("introspect")
        .arg(&src)
        .output()
        .expect("spawn loft introspect");
    let ir = String::from_utf8_lossy(&out.stdout).into_owned();
    let refs = |name: &str| {
        header_line_of(&ir, name)
            .split(", ")
            .filter_map(|p| p.split_once(':').map(|(n, _)| n.to_string()))
            .filter(|p| p.starts_with("__ref_"))
            .collect::<Vec<_>>()
    };
    assert_eq!(refs("n_listed"), Vec::<String>::new());
    assert_eq!(refs("n_names"), ["__ref_1"]);
    assert_eq!(refs("n_both"), ["__ref_1", "__ref_2"]);
    let _ = fa::remove_dir_all(&dir);
}
