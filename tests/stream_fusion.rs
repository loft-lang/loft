// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-Stream` — a vector that a comprehension builds and one forward walk then reads, and
//! that nothing else names, is not built; with the WALKER clause, a walk inside a called
//! function reaches the rule through the call (`sum`, a program's own reduction).  The cases in
//! `tests/scripts/a-vector-built-only-to-be-walked-once-is-not-built.loft` run on the
//! interpreter, `--native` and `--ship`, with the rule on and off: every run answers the
//! hand-computed staged answers (the rule never changes a value or an order of output), and the
//! rule's trace names exactly the walks it fused and the ones it kept, with the reason.
//!
//! @falsified-at: 143c36cffa with `producer_not_local` answering `None` — the walk that breaks
//!   over a printing producer was fused: it printed `q3 q1 q4 q1 q5` where the staged program
//!   prints all ten (both tests failed), and the trace showed it fused.
//! @falsified-at: 143c36cffa, whose producer check read a write's target by its first
//!   argument's shape — the walk that breaks over a producer writing `w[i]` answered
//!   `1 [10,11,12,0,0,0]` (staged `1 [10,11,12,13,14,15]`), one over a producer counting in an
//!   outer variable `1 3` (staged `1 6`); both fused in the trace.
//! @falsified-at: c2ce42c4cf — the build before the walker clause: `sum`, `total_sq` and `scaled`
//!   kept their calls, so the trace held none of the three `walker … fused` verdicts.
//!   And a SABOTAGE (2026-12-03): with the walker clause's two order checks struck — the
//!   walker's statements before its walk, and the arguments after the comprehension — `loud`
//!   printed `L` and `noisy` printed `N` before the producer's ten prints, where the staged
//!   program prints them after.
//! @falsified-at: ed11cfa6f4 — the walker's moved parts were judged by the variables the producer
//!   sets only: a field the producer bumps, read before the walk or by a later argument, answered
//!   `39` (staged `1039`); and a record argument was bound to a fresh local, a copy nothing freed
//!   (`1 stores not freed … Ctr×1` with the rule on).
//! @falsified-at: ae2a4c7b74, two sabotages of the RECORD clause.  With the record append never
//!   recognised, the trace held none of the five `f_record…` verdicts and none of the three
//!   `k_record…` declines.  With the element bound to the built record by a plain `p = B` (a
//!   value copy into a store nothing frees) instead of the view `OpGetField(B, 0, tp)`, every
//!   answer held and the run reported `50 stores not freed … P×30, N×10, W×10`.

use loft::file_access as fa;

const PROGRAM: &str = "tests/scripts/a-vector-built-only-to-be-walked-once-is-not-built.loft";

const STAGED: &str = "f_for_filter 42\n\
f_chain 270\n\
f_map_map [12,6,15,6,18,30,9,21,18,12]\n\
f_float 19.5\n\
f_bool 4\n\
f_scalar_read 147\n\
f_continue 183\n\
f_break_pure 27\n\
f_sum 42\n\
p3 p1 p4 p1 p5 p9 p2 p6 p5 p3 \n\
f_producer_prints 39\n\
w6 w2 w8 w2 w10 w18 w4 w12 w10 w6 \n\
k_walk_prints 78\n\
q3 q1 q4 q1 q5 q9 q2 q6 q5 q3 \n\
k_break_producer_prints 9\n\
k_walk_calls 18\n\
k_index 198\n\
k_walk_writes_read 3911\n\
k_producer_writes 390\n\
k_walk_reads_producer_set 390\n\
r3 r1 r4 r1 r5 r9 r2 r6 r5 r3 \n\
f_inner_break 18\n\
k_break_producer_writes_element 1 [10,11,12,13,14,15]\n\
k_break_producer_writes_field 1 15\n\
k_break_producer_appends_text 1 012345\n\
k_break_producer_counts 1 6\n\
k_walk_may_fault 274\n\
f_record 39\n\
f_record_lifted 3910\n\
f_record_text_field 39\n\
f_record_vector_field 39\n\
k_record_kept 3\n\
k_record_break 14\n\
f_record_helper 78\n\
k_record_value_helper 49\n\
k_text 20\n\
f_user_reduce 138\n\
f_walker_args 103\n\
k_walker_index 117\n\
k_walker_twice 78\n\
k_walker_hands_on 49\n\
k_walker_not_const 39\n\
p3 p1 p4 p1 p5 p9 p2 p6 p5 p3 L\n\
k_walker_prologue_prints 39\n\
q3 q1 q4 q1 q5 q9 q2 q6 q5 q3 N\n\
k_walker_arg_after_calls 103\n\
w4 w2 w5 w2 w6 w10 w3 w7 w6 w4 \n\
k_walker_walk_prints 49\n\
k_walker_prologue_reads_field 1039\n\
k_walker_arg_after_reads_field 1039\n\
k_walker_arg_after_reads_counter 1039\n\
f_walker_prologue_reads_untouched 578\n\
k_walker_record_not_a_variable 578\n";

/// The rule's verdict on every walk over a fresh comprehension, as its trace prints it.
const VERDICTS: [&str; 51] = [
    "n_f_bool loop8 fused",
    "n_f_break_pure loop8 fused",
    "n_f_chain loop11 fused",
    "n_f_chain loop8 fused",
    "n_f_continue loop8 fused",
    "n_f_float loop8 fused",
    "n_f_for_filter loop8 fused",
    "n_f_inner_break loop9 fused",
    "n_f_map_map loop7 fused",
    "n_f_producer_prints loop9 fused",
    "n_f_record loop9 fused",
    "n_f_record_helper loop7 fused",
    "n_f_record_lifted loop13 fused",
    "n_f_record_text_field loop10 fused",
    "n_f_record_vector_field loop12 fused",
    "n_f_scalar_read loop8 fused",
    "n_f_sum loop1 fused",
    "n_f_sum walker i_7integer_n_sum fused",
    "n_f_user_reduce loop1 fused",
    "n_f_user_reduce walker n_total_sq fused",
    "n_f_walker_args loop1 fused",
    "n_f_walker_args walker n_scaled fused",
    "n_f_walker_prologue_reads_untouched loop1 fused",
    "n_f_walker_prologue_reads_untouched walker n_pre_reads fused",
    "n_k_break_producer_appends_text loop7 declined: the walk breaks and the producer writes a store or may fault",
    "n_k_break_producer_counts loop7 declined: the walk breaks and the producer sets a variable named outside it",
    "n_k_break_producer_prints loop9 declined: the walk breaks and the producer calls a function",
    "n_k_break_producer_writes_element loop7 declined: the walk breaks and the producer writes a store or may fault",
    "n_k_break_producer_writes_field loop7 declined: the walk breaks and the producer writes a store or may fault",
    "n_k_index loop8 declined: the walk names the vector, its result or its index",
    "n_k_producer_writes loop8 declined: the walk names a variable that is not a scalar",
    "n_k_record_break loop9 declined: the walk breaks and the producer writes a store or may fault",
    "n_k_record_kept loop9 declined: the walk names a variable that is not a scalar",
    "n_k_record_value_helper loop7 declined: the producer does not push once, last, in its outer loop",
    "n_k_walk_calls loop8 declined: the walk calls a function",
    "n_k_walk_may_fault loop7 declined: the walk may write a store or fault",
    "n_k_walk_prints loop8 declined: the walk calls a function",
    "n_k_walk_reads_producer_set loop8 declined: the walk reads a variable the producer sets",
    "n_k_walk_writes_read loop8 declined: the walk sets a variable the producer names",
    "n_k_walker_arg_after_calls walker n_scaled declined: an argument after the comprehension could see it move",
    "n_k_walker_arg_after_reads_counter walker n_after declined: an argument after the comprehension could see it move",
    "n_k_walker_arg_after_reads_field walker n_after declined: an argument after the comprehension could see it move",
    "n_k_walker_hands_on walker n_hand declined: the vector parameter is not a walk's source",
    "n_k_walker_index walker n_idx_sum declined: the vector parameter is named more than once",
    "n_k_walker_not_const walker n_plain declined: the vector parameter is not `const`",
    "n_k_walker_prologue_prints walker n_loud declined: the walker does work before its walk",
    "n_k_walker_prologue_reads_field walker n_pre_reads declined: the walker reads stored data before its walk, which the producer writes",
    "n_k_walker_record_not_a_variable walker n_pre_reads declined: a record or text argument is not a plain variable the producer leaves alone",
    "n_k_walker_twice walker n_twice declined: the vector parameter is named more than once",
    "n_k_walker_walk_prints loop1 declined: the walk calls a function",
    "n_k_walker_walk_prints walker n_loud_walk declined: the walker's walk does not fuse",
];

fn run(mode: &str, stream_off: bool, trace: bool) -> (String, String) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    cmd.arg(mode)
        .arg(root.join(PROGRAM))
        .env("LOFT_TIMEOUT", "300");
    if stream_off {
        cmd.env("LOFT_NO_STREAM", "1");
    }
    if trace {
        // A cached image skips the passes, and with them the trace.
        cmd.env("LOFT_TRACE_STREAM", "1").env("LOFT_NO_CACHE", "1");
    }
    let out = cmd.output().expect("run loft");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn every_case_answers_the_staged_answer_on_every_backend() {
    assert!(fa::exists(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(PROGRAM)
    ));
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.extend(["--native", "--ship"]);
    }
    for mode in modes {
        for off in [false, true] {
            let (out, err) = run(mode, off, false);
            assert_eq!(out, STAGED, "{mode} (stream off: {off})\n{err}");
            // A fused walker reads its record arguments in place: a copy would be a store
            // nothing frees.
            assert!(
                !err.contains("not freed"),
                "{mode} (stream off: {off}) leaks\n{err}"
            );
        }
    }
}

#[test]
fn the_rule_fuses_exactly_the_local_walks() {
    let (_, err) = run("--interpret", false, true);
    let mut seen: Vec<&str> = err
        .lines()
        .filter_map(|l| l.strip_prefix("stream: "))
        .collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen, VERDICTS.to_vec(), "the trace:\n{err}");
}
