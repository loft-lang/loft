// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @PLN203 rust-writer: the guard flips a Rust-writer switch to restore the defect it catches — its `--native` runs as `--native-rust` until then.
//! @PLN164 C3 (`@FR-B-Disturb`, `@FR-B-View`) — A DISTURBANCE ONE FRAME DOWN IS A DISTURBANCE:
//! a container a CALLEE grows or removes from ends the place a caller's view names, so the view
//! materialises exactly as it does when the same statement is written inline.
//!
//! `tests/scripts/164-callee-disturb.loft` carries the fifteen pairs and says the VALUES agree
//! on both backends; the corpus runner runs it.  What is pinned here is what a value comparison
//! cannot see: that the switch really does restore the defect (so the guard's `@falsified-at:`
//! is a measurement and not a claim), that the advice NAMES the callee — `(B-View)` promises
//! the author is told, and a reader told "`sc` grows" with no append anywhere in the function
//! is not told — and that the summary admits exactly the callees that disturb a parameter and
//! no others, which is the direction that would go wrong quietly: a widened summary
//! materialises views whose writes land today, and every one of those is a program losing its
//! meaning rather than a compiler losing an optimisation.
use std::path::{Path, PathBuf};
use std::process::Command;

const GUARD: &str = "tests/scripts/164-callee-disturb.loft";

fn guard() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(GUARD)
}

fn loft() -> Command {
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    // Every test here reads what the COMPILE says (the trace, the advice), and a cache hit
    // skips the compile: a cache another build wrote answered with that build's analysis.
    cmd.env("LOFT_TIMEOUT", "240")
        .env("LOFT_NO_CACHE", "1")
        .env_remove("LOFT_NO_CALLEE_DISTURB");
    cmd
}

/// Run the guard in `mode` with `env`; the exit status, stdout and stderr.
fn run(mode: &str, env: &[(&str, &str)]) -> (bool, String, String) {
    let mut cmd = loft();
    cmd.arg(mode).arg(guard());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const STRICT: &[(&str, &str)] = &[
    ("LOFT_POISON", "1"),
    ("LOFT_POISON_CLAIM", "1"),
    ("LOFT_STRICT_STORES", "1"),
];
const STRICT_NATIVE: &[(&str, &str)] = &[
    ("LOFT_POISON", "1"),
    ("LOFT_POISON_CLAIM", "1"),
    ("LOFT_STRICT_STORES", "1"),
    ("LOFT_NATIVE_LEAK_CHECK", "1"),
];
const OFF: &[(&str, &str)] = &[("LOFT_NO_CALLEE_DISTURB", "1")];
/// The receipt's witness is a stale read through a block the realloc freed and the next claim
/// reused at once; `(H-LazyFree)` defers that reuse (the old bytes stay readable), so the exact
/// receipt is taken on the exact allocator and the default one is held to failing at all.
const OFF_EXACT: &[(&str, &str)] = &[("LOFT_NO_CALLEE_DISTURB", "1"), ("LOFT_NO_LAZY_FREE", "1")];

#[test]
fn the_pairs_agree_on_both_backends_under_every_falsifier() {
    let (ok, out, err) = run("--interpret", STRICT);
    assert!(ok, "the guard failed on --interpret:\n{err}");
    assert!(
        out.contains("24 pairs, inline and callee agree"),
        "the guard did not reach its last pair:\n{out}"
    );
    let (native_ok, native, native_err) = run("--native", STRICT_NATIVE);
    assert!(native_ok, "the guard failed on --native:\n{native_err}");
    assert_eq!(out, native, "the two backends must print the same");
}

/// The switch restores the per-frame answer, and the guard then FAILS — which is what makes its
/// `@falsified-at:` receipt a measurement.  A guard that passed either way would be pinning
/// nothing.
#[test]
fn the_switch_restores_the_defect_the_guard_catches() {
    for mode in ["--interpret", "--native"] {
        let (ok, _, err) = run(mode, OFF);
        assert!(
            !ok,
            "{mode} with LOFT_NO_CALLEE_DISTURB=1 must fail the guard — without that the guard \
             measures nothing:\n{err}"
        );
        // The stale read answers whatever the reused memory held — a value of the store's
        // reuse, not of the program, and no promise of the claim (a poisoned claim reads
        // another) — so the cell is pinned by WHERE it fails and that the answer is not 3.
        let (exact_ok, _, exact_err) = run(mode, OFF_EXACT);
        assert!(
            !exact_ok
                && exact_err.contains("k2 grow, realloc: callee ")
                && !exact_err.contains("k2 grow, realloc: callee 3, want 3"),
            "{mode} must fail on k2 with the stale read the unit removes:\n{exact_err}"
        );
    }
}

/// `(B-View)` promises the author is TOLD.  For a disturbance one frame down that promise needs
/// the callee's NAME: nothing in `k_grow_callee` appends to `sc`, so a reader given only
/// *"`sc` grows"* goes looking for a statement that is not there — the same failure the `Grown`
/// sentence was split off to avoid.  The notice is for a CAPTURE (the k cells): a plain bind is
/// a copy (`@FR-B-Copy`), so its copy is what the program says and there is nothing to tell.
#[test]
fn the_advice_names_the_callee_the_disturbance_came_through() {
    let (_, _, err) = run("--interpret", &[]);
    assert!(
        err.contains(
            "in `k_write_callee`, `e` was copied out of `sc` because `sc` grows inside the call \
             to `grow_field` while `e` is in use"
        ),
        "a growth one frame down must name its callee:\n{err}"
    );
    assert!(
        err.contains(
            "in `k_rm_write_callee`, `e` was copied out of `sc` because `sc` is modified inside \
             the call to `remove_first` while `e` is in use"
        ),
        "a removal one frame down must name its callee:\n{err}"
    );
    // The INLINE twin keeps the sentence it always had: no call, no clause.
    assert!(
        err.contains(
            "in `k_write_inline`, `e` was copied out of `sc` because `sc` grows while `e` is in use"
        ),
        "an inline growth must not gain a callee clause:\n{err}"
    );
    // A view only READ after its copy reads the same bytes as the place would have: the copy
    // changes nothing the program computes, so it draws no advice.
    for read_only in ["k_grow_callee", "k_rm_moves_callee", "k_grow_inline"] {
        assert!(
            !err.contains(&format!("in `{read_only}`")),
            "`{read_only}` only reads its copied view, so it must draw no copy notice:\n{err}"
        );
    }
    // A plain bind written after the disturbance copies because the bind means a copy: no
    // notice, inline or one frame down.
    for plain in [
        "c_write_inline",
        "c_write_callee",
        "c_rm_write_inline",
        "c_rm_write_callee",
    ] {
        assert!(
            !err.contains(&format!("in `{plain}`")),
            "`{plain}` is a plain bind, which copies by the rule, so it must draw no notice:\n{err}"
        );
    }
    // Every control must be silent: an advice line there would be asserting that writes stop
    // reaching the container, over a binding the cells prove still aliases.
    for quiet in [
        "c_alias_callee",
        "c_other_callee",
        "c_sibling_callee",
        "c_unrelated_callee",
    ] {
        assert!(
            !err.contains(&format!("in `{quiet}`")),
            "`{quiet}` still aliases, so it must draw no copy notice:\n{err}"
        );
    }
}

/// The advice names a `match` payload binding as the author WROTE it.  The binding is lowered
/// to `xs#1` (a second binding of one name), and the sentence used to print that — a name the
/// author cannot find in the source or type back.
#[test]
fn the_advice_names_a_payload_binding_as_written() {
    let dir = std::env::temp_dir().join(format!("loft-disturb-name-{}", std::process::id()));
    loft::file_access::create_dir_all(&dir).expect("scratch dir");
    let file = dir.join("payload.loft");
    loft::file_access::write(
        &file,
        "struct N { xs: vector<integer> }\n\
         struct S { nodes: vector<N> }\n\
         fn add(s: S, n: N) -> integer { s.nodes += [n]; len(s.nodes) - 1 }\n\
         fn live_after(s: S) -> integer {\n\
           match s.nodes[0] { N { xs } => { k = add(s, N { xs: [] }); xs += [7]; k + len(xs) } }\n\
         }\n\
         fn main() { s = S { nodes: [N { xs: [1, 2] }] }; assert(live_after(s) == 4, \"k + len\"); }\n",
    )
    .expect("write probe");
    let out = loft()
        .arg("--interpret")
        .arg(&file)
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("failed to invoke loft");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "the probe must run:\n{err}");
    assert!(
        err.contains(
            "in `live_after`, `xs` was copied out of `s` because `s` grows inside the call to `add`"
        ),
        "the advice must name the binding `xs`:\n{err}"
    );
    assert!(
        !err.contains("xs#"),
        "no internal binding name may reach the author:\n{err}"
    );
}

/// `@FR-P-Cap-View`, `@FR-B-View` — a capture is copied in front of the statement that disturbs its
/// place, so a write AHEAD of that reaches the subject and only a write after it goes to the copy.
/// The author is told of the second alone, and not of an arm that disturbs nothing.  A `text`
/// capture's write back that is dropped after the disturbance is told the same way.
#[test]
fn the_advice_is_given_where_a_write_follows_the_disturbance() {
    let dir = std::env::temp_dir().join(format!("loft-disturb-order-{}", std::process::id()));
    loft::file_access::create_dir_all(&dir).expect("scratch dir");
    let file = dir.join("order.loft");
    loft::file_access::write(
        &file,
        "struct N { xs: vector<integer> }\n\
         struct S { nodes: vector<N> }\n\
         fn add(s: S, n: N) -> integer { s.nodes += [n]; len(s.nodes) - 1 }\n\
         fn after(s: S) -> integer {\n\
           match s.nodes[0] { N { xs } => { k = add(s, N { xs: [] }); xs += [7]; k + len(xs) } }\n\
         }\n\
         fn ahead(s: S) -> integer {\n\
           match s.nodes[0] { N { xs } => { xs += [7]; k = add(s, N { xs: [] }); k + len(xs) } }\n\
         }\n\
         fn alone(s: S) -> integer {\n\
           match s.nodes[0] { N { xs } => { xs += [7]; len(xs) } }\n\
         }\n\
         fn main() {\n\
           a = S { nodes: [N { xs: [1, 2] }] }; print(\"{after(a)} {a.nodes[0].xs} \");\n\
           b = S { nodes: [N { xs: [1, 2] }] }; print(\"{ahead(b)} {b.nodes[0].xs} \");\n\
           c = S { nodes: [N { xs: [1, 2] }] }; print(\"{alone(c)} {c.nodes[0].xs}\\n\");\n\
         }\n",
    )
    .expect("write probe");
    let out = loft()
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("failed to invoke loft");
    let (stdout, err) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(
        stdout.contains("4 [1,2] 4 [1,2,7] 3 [1,2,7]"),
        "a write ahead of the growth reaches `s`, one after it does not:\n{stdout}\n{err}"
    );
    assert!(
        err.contains(
            "in `after`, `xs` was copied out of `s` because `s` grows inside the call to `add`"
        ),
        "the write after the growth misses `s`, and the author is told:\n{err}"
    );
    for quiet in ["ahead", "alone"] {
        assert!(
            !err.contains(&format!("in `{quiet}`,")),
            "the write in `{quiet}` reaches `s`, so there is nothing to tell:\n{err}"
        );
    }
}

/// The summary admits exactly the callees that disturb a caller's container through a parameter.
/// `mk` is the control that matters most: it GROWS `__retbuf.els` building its own result, and
/// counting a hidden return buffer as a caller's container would report a disturbance at every
/// call to every record-returning function in the program.
#[test]
fn the_summary_admits_the_disturbing_callees_and_no_others() {
    let mut cmd = loft();
    cmd.arg("--interpret")
        .arg(guard())
        .env("LOFT_TRACE_DISTURB", "1");
    let out = cmd.output().expect("spawn loft");
    let err = String::from_utf8_lossy(&out.stderr);
    let mut named: Vec<&str> = err
        .lines()
        .filter_map(|l| l.strip_prefix("[disturb] "))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    named.sort_unstable();
    named.dedup();
    assert_eq!(
        named,
        [
            // Reached through the call graph: each one forwards its own parameter downward.
            "n_c_param_callee",
            // Disturbs its own parameter inline, which is the same fact about its body.
            "n_c_param_inline",
            "n_grow_deep",
            "n_grow_field",
            "n_grow_sibling",
            "n_grow_vec",
            // The capture twins of `c_param_*`, the same facts about their bodies.
            "n_k_param_callee",
            "n_k_param_inline",
            // `sc.els = [x]` REBUILDS the field: the views inside it end, as on a growth
            // (`(B-Disturb)`), so the rebuild is a disturbance of the caller's container.
            "n_rebuild_field",
            "n_remove_first",
            "n_remove_last",
            // A METHOD is a callee like any other (loft#2267): `vector.clear` removes every
            // element of its `self`.  `sort` and `sort_by` write each element whole
            // (`self[at] = e`), which releases what the old element owned: a view OF an element
            // survives, a view deeper than one ends (`(B-Disturb)`, loft#2391).  A promoted
            // result buffer (`File.files`' `result`) is hidden, so it is not here.
            "t_6vector_clear",
            "t_6vector_sort",
            "t_6vector_sort_by",
        ],
        "the summary must name every definition that disturbs a caller's container through a \
         parameter, and nothing else.  The absences are the load-bearing half: `n_mk` GROWS \
         `__retbuf.els` building its own result, and counting a hidden return buffer would \
         report a disturbance at every call to every record-returning function; \
         `n_touch_nothing` and `n_write_other_field` do nothing to a container at all:\n{err}"
    );
}

/// loft#2349 (`@FR-B-View`: a view materialises only where it is LIVE ACROSS the event) — a
/// call's arguments are evaluated before its callee runs, so a view read only into an argument
/// that cannot carry it into the callee — a record literal built from it, a scalar parameter —
/// is dead when the callee grows, removes from or reassigns the container: no copy, no advice.
/// Read as disturb-then-use, `add(s, N { xs: xs })` deep-copied `xs` and told the author it was
/// "in use" across the growth.  The other arguments keep both — the view itself, a text built
/// from it, a read after the call (the next statement or the same one), a second disturbing
/// call, a loop — and those notices must survive.  Values (every callee reads what it was
/// handed after its disturbance) are asserted under the strict falsifiers on both backends;
/// the suite cell `rules/binding/B-Disturb/2349-…` carries the wider value matrix.
const ARGUMENT_READS: &str = r#"
struct N { xs: vector<integer> }
struct S { nodes: vector<N> }
fn mk() -> S { S { nodes: [N { xs: [1, 2] }, N { xs: [3, 4] }] } }
fn grow(s: S) { for k in 0..20 { s.nodes += [N { xs: [100 + k] }]; } }
fn add(s: S, n: N) -> integer { grow(s); len(s.nodes) * 100 + n.xs[0] * 10 + n.xs[1] }
fn add_vec(s: S, v: vector<integer>) -> integer { grow(s); len(s.nodes) * 100 + v[0] * 10 + v[1] }
fn add_int(s: S, k: integer) -> integer { grow(s); len(s.nodes) * 100 + k }
fn add_text(s: S, t: text) -> integer { grow(s); len(s.nodes) * 100 + len(t) }
fn rm(s: S, n: N) -> integer { s.nodes.remove(0); len(s.nodes) * 100 + n.xs[0] * 10 + n.xs[1] }
fn reset(s: &S, n: N) -> integer { s = S { nodes: [N { xs: [9] }] }; len(s.nodes) * 100 + n.xs[0] * 10 + n.xs[1] }
fn g_lit(s: S) -> integer { match s.nodes[0] { N { xs } => add(s, N { xs: xs }) } }
fn g_elem(s: S) -> integer { match s.nodes[0] { N { xs } => add_int(s, xs[1]) } }
fn g_len(s: S) -> integer { match s.nodes[0] { N { xs } => add_int(s, len(xs)) } }
fn g_plain(s: S) -> integer { nd = s.nodes[0]; add(s, N { xs: nd.xs }) }
fn r_lit(s: S) -> integer { match s.nodes[0] { N { xs } => rm(s, N { xs: xs }) } }
fn a_lit(s: &S) -> integer { match s.nodes[0] { N { xs } => reset(s, N { xs: xs }) } }
fn k_view(s: S) -> integer { match s.nodes[0] { N { xs } => add_vec(s, xs) } }
fn k_text(s: S) -> integer { match s.nodes[0] { N { xs } => add_text(s, "{xs}") } }
fn k_next(s: S) -> integer { match s.nodes[0] { N { xs } => { r = add(s, N { xs: xs }); r + xs[1] } } }
fn k_same(s: S) -> integer { match s.nodes[0] { N { xs } => add(s, N { xs: xs }) + xs[1] } }
fn k_two(s: S) -> integer { match s.nodes[0] { N { xs } => add(s, N { xs: xs }) + add(s, N { xs: xs }) } }
fn k_loop(s: S) -> integer { t = 0; match s.nodes[0] { N { xs } => { for _ in 0..2 { t += add(s, N { xs: xs }); } } } t }
fn k_rm_next(s: S) -> integer { match s.nodes[0] { N { xs } => { r = rm(s, N { xs: xs }); r * 10 + xs[1] } } }
fn main() {
  s1 = mk(); s2 = mk(); s3 = mk(); s4 = mk(); s5 = mk(); s6 = mk(); s7 = mk();
  s8 = mk(); s9 = mk(); s10 = mk(); s11 = mk(); s12 = mk(); s13 = mk();
  print("{g_lit(s1)} {g_elem(s2)} {g_len(s3)} {g_plain(s4)} {r_lit(s5)} {a_lit(s6)} {s6.nodes[0].xs} ");
  print("{k_view(s7)} {k_text(s8)} {k_next(s9)} {k_same(s10)} {k_two(s11)} {k_loop(s12)} {k_rm_next(s13)}\n");
}
"#;

fn assert_argument_reads(mode: &str, env: &[(&str, &str)]) {
    let dir = std::env::temp_dir().join(format!(
        "loft_2349_argument_reads_{}",
        mode.trim_matches('-')
    ));
    loft::file_access::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("argument_reads.loft");
    loft::file_access::write(&path, ARGUMENT_READS).expect("write program");
    let mut cmd = loft();
    // The trace names every view copied out of its container; the advice names only one
    // something writes through, and these views are only read.
    cmd.arg(mode).arg(&path).env("LOFT_TRACE_DISTURB", "1");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "[{mode}] the program must run clean\n{stdout}\n---\n{err}"
    );
    // grow: 2 + 20 nodes (a second grow 42); rm leaves 1; reset leaves 1.  A dead argument
    // read answers the record it was built from; `k_text` counts "[1,2]".
    assert!(
        stdout.contains("2212 2202 2202 2212 112 112 [9] 2212 2205 2214 2214 6424 6424 1122"),
        "[{mode}] the program must answer its hand-computed values\n{stdout}"
    );
    for dead in ["g_lit", "g_elem", "g_len", "g_plain", "r_lit", "a_lit"] {
        assert!(
            !err.contains(&format!("[materialise] {dead} ")),
            "[{mode}] `{dead}` reads its view only into an argument the callee cannot keep — \
             no copy\n{err}"
        );
    }
    for live in [
        "k_view",
        "k_text",
        "k_next",
        "k_same",
        "k_two",
        "k_loop",
        "k_rm_next",
    ] {
        assert!(
            err.contains(&format!("[materialise] {live} `xs`")),
            "[{mode}] `{live}` holds its view across the callee's disturbance — the copy \
             stays\n{err}"
        );
        // Only read after the copy: the author is not told.
        assert!(
            !err.contains(&format!("in `{live}`,")),
            "[{mode}] `{live}` only reads its copied view — no copy notice\n{err}"
        );
    }
}

#[test]
fn a_view_read_only_into_an_argument_is_not_live_across_the_callee_interpret() {
    assert_argument_reads("--interpret", STRICT);
}

#[test]
fn a_view_read_only_into_an_argument_is_not_live_across_the_callee_native_c() {
    assert_argument_reads("--native-c", STRICT_NATIVE);
}

/// loft#2358 (`@FR-B-Disturb`, `@FR-C-Ref`) — a `&` PARAMETER is a container its views point
/// into, as a local is: reassigning it, in a callee it is passed on to or inline, ends the
/// places inside it, so a view live across that is copied at its bind and the author is told.
/// The walk asked `.base()` whether the reassigned variable held a record, which keeps the
/// `&`, so the parameter spelling alone kept its alias and read the released record.  The
/// control reads its view before the reassignment and must stay silent.
const REF_PARAM_REASSIGN: &str = r#"
struct N { xs: vector<integer> }
struct S { nodes: vector<N> }
fn mk() -> S { S { nodes: [N { xs: [1, 2] }, N { xs: [3, 4] }] } }
fn fresh() -> S { S { nodes: [N { xs: [9] }] } }
fn reset(s: &S) -> integer { s = fresh(); len(s.nodes) * 100 }
fn p_callee(s: &S) -> integer { xs = s.nodes[0].xs; r = reset(s); r + xs[0] * 10 + xs[1] }
fn p_inline(s: &S) -> integer { xs = s.nodes[0].xs; s = fresh(); len(s.nodes) * 100 + xs[0] * 10 + xs[1] }
fn p_loop(s: &S) -> integer { xs = s.nodes[0].xs; t = 0; for _ in 0..2 { t += reset(s) + xs[0]; } t }
fn c_dead(s: &S) -> integer { xs = s.nodes[0].xs; a = xs[0] * 10 + xs[1]; r = reset(s); r + a }
fn p_write(s: &S) -> integer { xs = s.nodes[0].xs; r = reset(s); xs += [5]; r + len(xs) }
fn k_write(s: &S) -> integer { match s.nodes[0] { N { xs } => { r = reset(s); xs += [5]; r + len(xs) } } }
fn main() {
  s1 = mk(); s2 = mk(); s3 = mk(); s4 = mk(); s5 = mk(); s6 = mk();
  print("{p_callee(s1)} {p_inline(s2)} {p_loop(s3)} {c_dead(s4)} {s1.nodes[0].xs} {p_write(s5)} {k_write(s6)}\n");
}
"#;

fn assert_ref_param_reassign(mode: &str, env: &[(&str, &str)]) {
    let dir = std::env::temp_dir().join(format!(
        "loft_2358_ref_param_reassign_{}",
        mode.trim_matches('-')
    ));
    loft::file_access::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("ref_param_reassign.loft");
    loft::file_access::write(&path, REF_PARAM_REASSIGN).expect("write program");
    let mut cmd = loft();
    cmd.arg(mode).arg(&path);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "[{mode}] the program must run clean\n{stdout}\n---\n{err}"
    );
    // reset leaves one node (100); each view holds the record as it was at its bind, and
    // `p_write`'s and `k_write`'s appends land in their copies: [1, 2, 5].
    assert!(
        stdout.contains("112 112 202 112 [9] 103 103"),
        "[{mode}] the program must answer its hand-computed values\n{stdout}"
    );
    // The notice is for a capture, which only the reassignment copies (`@FR-P-Cap-View`); the
    // plain bind `p_write` copies because a bind means a copy (`@FR-B-Copy`), and is not told.
    // `reset(s)` writes its new value INTO the place `s` names (@C185), so the reason names the
    // part of `s` the call gives a whole new value.
    assert!(
        err.contains(
            "in `k_write`, `xs` was copied out of `s` because the part of `s` that holds it is \
             given a whole new value inside the call to `reset` while `xs` is in use"
        ),
        "[{mode}] `k_write` writes through its capture after `s` is reassigned — the copy is owed \
         and the author is told\n{err}"
    );
    assert!(
        !err.contains("in `p_write`,"),
        "[{mode}] `p_write` is a plain bind, which copies by the rule — no notice\n{err}"
    );
    // The copy is owed in these too (the values above prove it), but nothing writes through
    // the view, so the copy changes nothing the program computes and draws no advice.
    for read_only in ["p_callee", "p_inline", "p_loop"] {
        assert!(
            !err.contains(&format!("in `{read_only}`,")),
            "[{mode}] `{read_only}` only reads its copied view — no copy notice\n{err}"
        );
    }
    assert!(
        !err.contains("in `c_dead`,"),
        "[{mode}] `c_dead` reads its view before the reassignment — no copy\n{err}"
    );
}

#[test]
fn a_view_of_a_ref_parameter_materialises_when_it_is_reassigned_interpret() {
    assert_ref_param_reassign("--interpret", STRICT);
}

#[test]
fn a_view_of_a_ref_parameter_materialises_when_it_is_reassigned_native_c() {
    assert_ref_param_reassign("--native-c", STRICT_NATIVE);
}

/// `@FR-B-Copy` — a plain bind copies only where the copy can be told from a view: where
/// something writes through the binding or its place, and the binding is read after the write.
/// Two parts of that answer are pinned here, each by the functions that must keep their copy
/// and the ones that must not, and by its switch bringing the spared copy back (so the
/// guard measures).
///
/// WRITE ROOTS: a write into `stack[base + op.a]` writes `stack`; `base` and `op` only choose
/// the element.  Counted as written, the interpreter bench's `op = ops[pc]` was copied once per
/// instruction.  `m3` writes through its binding's own place, and keeps its copy.
///
/// CALL ORDER (loft#2349's order): a call's arguments are read before its callee writes, so a
/// binding read only into a scalar argument of the call that writes its container is not read
/// after the write.  `cb` reads `e.a` only into `bump`'s argument; the others read it after the
/// write — the next statement (`ca`), a second call in the same statement (`cc`), the record
/// handed to the callee (`cd`), the next turn of a loop (`ce`) — and keep the copy.  `cf`
/// links (`&`), so the write reaches it.
const SPARED: &str = r#"
struct Op { code: integer, a: integer }
struct It { n: integer }
struct In { items: vector<It>, k: integer }
struct O { inner: In }
struct K { key: integer, n: integer }
struct Ed { a: integer, b: integer }
struct W { bd: vector<Ed> }
fn m1(ops: vector<Op>) -> integer {
  stack: vector<integer> = [0, 0, 0, 0];
  base = 1;
  for pc in 0..len(ops) { op = ops[pc]!; stack[base + op.a] = op.code; }
  stack[1] * 1000 + stack[2] * 100 + stack[3] * 10 + ops[0]!.a
}
fn m2(w: vector<In>) -> integer {
  v = [It { n: 1 }, It { n: 2 }, It { n: 3 }];
  e = w[0]!;
  v[e.k].n = 5;
  v[0].n * 100 + v[1].n * 10 + v[2].n + w[0]!.k * 1000
}
fn m3(o: O) -> integer {
  e = o.inner;
  e.items[1].n = 3;
  e.items[1].n * 10 + o.inner.items[1].n
}
fn m4(src: vector<K>) -> integer {
  h: hash<K[key]> = [K { key: 1, n: 10 }, K { key: 2, n: 20 }];
  e = src[0]!;
  h[e.key].n = 2;
  h[1].n * 100 + h[2].n + e.n * 1000
}
fn mk() -> W { W { bd: [Ed { a: 1, b: 2 }] } }
fn bump(w: W, a: integer) { w.bd[0].a = 99 + a; }
fn bump2(w: W, a: integer) -> integer { w.bd[0].a += 10; a }
fn bumpr(w: W, x: Ed) -> integer { w.bd[0].a = 50; x.a }
fn ca(w: W) -> integer { e = w.bd[0]!; bump(w, e.a); e.a }
fn cb(w: W) -> integer { e = w.bd[0]!; bump(w, e.a); w.bd[0]!.a }
fn cc(w: W) -> integer { e = w.bd[0]!; t = bump2(w, e.a) + bump2(w, e.a); t }
fn cd(w: W) -> integer { e = w.bd[0]!; bumpr(w, e) }
fn ce(w: W) -> integer { e = w.bd[0]!; s = 0; for _k in 0..2 { s += bump2(w, e.a); } s }
fn cf(w: W) -> integer { e = &w.bd[0]; bump(w, e.a); e.a }
fn main() {
  ops = [Op { code: 7, a: 0 }, Op { code: 8, a: 1 }];
  w = [In { items: [], k: 2 }];
  o = O { inner: In { items: [It { n: 0 }, It { n: 9 }], k: 0 } };
  src = [K { key: 2, n: 4 }];
  print("{m1(ops)} {m2(w)} {m3(o)} {m4(src)}");
  a = mk(); b = mk(); c = mk(); d = mk(); x = mk(); f = mk();
  print(" {ca(a)} {a.bd[0]!.a} {cb(b)} {cc(c)} {c.bd[0]!.a} {cd(d)} {d.bd[0]!.a}");
  print(" {ce(x)} {x.bd[0]!.a} {cf(f)}\n");
}
"#;

/// Run [`SPARED`] in `mode` with `env` under the copy-bind trace: stdout and stderr, the run
/// asserted clean.
fn run_spared(mode: &str, env: &[(&str, &str)]) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("loft_copy_spared_{}", mode.trim_matches('-')));
    loft::file_access::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("copy_spared.loft");
    loft::file_access::write(&path, SPARED).expect("write program");
    let mut cmd = loft();
    cmd.arg(mode)
        .arg(&path)
        .env("LOFT_TRACE_DISTURB", "1")
        .env_remove("LOFT_NO_COPY_RULE")
        .env_remove("LOFT_NO_WRITE_ROOT_INDEX")
        .env_remove("LOFT_NO_WRITE_CALL_ORDER");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "[{mode}] the program must run clean\n{stdout}\n---\n{err}"
    );
    (stdout, err)
}

/// The values by hand — m1: stack[1] = 7, stack[2] = 8 → 7800; m2: v[2].n = 5 → 2125; m3: the
/// copy's item is 3, `o`'s stays 9 → 39; m4: h[2].n = 2, e.n 4 → 5002.  `bump` writes 99 + a
/// (100), `bump2` adds 10 and answers the a it was handed (1 + 1 = 2, the place 21), `bumpr`
/// writes 50 and reads the copy it was handed (1); the link reads the write (100).
fn assert_spared(mode: &str, env: &[(&str, &str)]) {
    let (out, err) = run_spared(mode, env);
    assert!(
        out.contains("7800 2125 39 5002 1 100 100 2 21 1 50 2 21 100"),
        "[{mode}] the program must answer its hand-computed values\n{out}"
    );
    for spared in ["m1", "m2", "m4", "cb"] {
        assert!(
            !err.contains(&format!("[materialise] {spared} ")),
            "[{mode}] nothing reads `{spared}`'s binding after a write through it — no copy\n{err}"
        );
    }
    for kept in ["m3", "ca", "cc", "cd", "ce"] {
        assert!(
            err.contains(&format!("[materialise] {kept} ")),
            "[{mode}] `{kept}` reads its binding after a write through its place — the copy \
             stays\n{err}"
        );
    }
}

#[test]
fn a_bind_copies_only_where_a_write_reaches_a_later_read_interpret() {
    assert_spared("--interpret", STRICT);
}

#[test]
fn a_bind_copies_only_where_a_write_reaches_a_later_read_native_c() {
    assert_spared("--native-c", STRICT_NATIVE);
}

/// Each switch brings back exactly the copies its part spares, so the guard above measures.
#[test]
fn each_switch_restores_the_copies_its_part_spares() {
    let (_, roots) = run_spared("--interpret", &[("LOFT_NO_WRITE_ROOT_INDEX", "1")]);
    for f in ["m1", "m2", "m4"] {
        assert!(
            roots.contains(&format!("[materialise] {f} ")),
            "LOFT_NO_WRITE_ROOT_INDEX=1 counts an index's locals as written — `{f}` copies\n{roots}"
        );
    }
    let (_, order) = run_spared("--interpret", &[("LOFT_NO_WRITE_CALL_ORDER", "1")]);
    assert!(
        order.contains("[materialise] cb "),
        "LOFT_NO_WRITE_CALL_ORDER=1 reads `cb`'s argument after the write — `cb` copies\n{order}"
    );
}

/// `(R-WriteBack)` (`@FR-B-Copy`) — a plain bind written through and then written back whole
/// into its own place keeps the view where no read can tell it from the copy: the copy, change,
/// write-back spelling the copy rule's migration takes where `&` cannot be written costs no
/// copy.  `w01` is bench/16's `entity_tick`: other elements' unwritten fields are read between.
/// The kept ones each have what tells: another route reads a written field (`w02`), an exit
/// skips the write-back (`w04`), two binds of one element (`w12`).  The suite cell
/// `rules/binding/B-Copy/a-bind-written-back-into-its-place-answers-as-its-copy` holds the
/// values over the wider matrix; this pins which copies are made.
const WRITE_BACK: &str = r#"
struct Ent { id: integer, q: integer, en: integer }
struct In { a: integer }
struct O { inner: In, b: integer }
fn mk() -> vector<Ent> { [Ent { id: 1, q: 10, en: 100 }, Ent { id: 2, q: 20, en: 200 }, Ent { id: 3, q: 30, en: 300 }] }
fn cs(v: vector<Ent>) -> integer { s = 0; for x in v { s += x.q * 1000 + x.en; } s }
fn bump(x: Ent) { x.en += 7; }
fn w01(v: vector<Ent>) -> integer {
  for i in 0..len(v) {
    e = v[i]?; e.en += 10; t = 0;
    for o in v { if o.id != e.id && o.q == e.q { t += 1; } }
    e.q += t + 1; v[i] = e;
  }
  cs(v)
}
fn w02(v: vector<Ent>) -> integer {
  s = 0;
  for i in 0..len(v) { e = v[i]?; e.en += 10; for o in v { s += o.en; } v[i] = e; }
  s * 1000000 + cs(v)
}
fn w04(v: vector<Ent>) -> integer {
  for i in 0..len(v) { e = v[i]?; e.en += 10; if e.id == 2 { continue; } v[i] = e; }
  cs(v)
}
fn w08(v: vector<Ent>) -> integer { for i in 0..len(v) { e = v[i]?; bump(e); v[i] = e; } cs(v) }
fn w10(o: O) -> integer { for _k in 0..3 { c = o.inner; c.a += 1; o.inner = c; } o.inner.a }
fn w12(v: vector<Ent>) -> integer { a = v[0]?; b = v[0]?; a.en += 1; b.q += 1; v[0] = a; v[0] = b; cs(v) }
fn w16(v: vector<Ent>) -> integer {
  s = 0;
  for i in 0..len(v) { e = v[i]?; e.en += 1; s += v[i]!.q; v[i] = e; }
  s * 1000000 + cs(v)
}
fn main() {
  print("{w01(mk())} {w02(mk())} {w04(mk())} {w08(mk())} {w10(O { inner: In { a: 5 }, b: 1 })}");
  print(" {w12(mk())} {w16(mk())}\n");
}
"#;

fn run_write_back(mode: &str, env: &[(&str, &str)]) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("loft_write_back_{}", mode.trim_matches('-')));
    loft::file_access::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("write_back.loft");
    loft::file_access::write(&path, WRITE_BACK).expect("write program");
    let mut cmd = loft();
    cmd.arg(mode)
        .arg(&path)
        .env("LOFT_TRACE_DISTURB", "1")
        .env_remove("LOFT_NO_COPY_RULE")
        .env_remove("LOFT_NO_WRITE_BACK_VIEW");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "[{mode}] the program must run clean\n{stdout}\n---\n{err}"
    );
    (stdout, err)
}

/// Values by hand (`cs` sums q * 1000 + en over {1,10,100} {2,20,200} {3,30,300}): w01 q+1,
/// en+10 → 63630; w02 the other route reads the OLD en, 600 + 610 + 620 → 1830, cs 60630; w04
/// id 2 not written back → 60620; w08 en+7 → 60621; w10 5 + 3 → 8; w12 the second write-back
/// wins → {1,11,100}, 61600; w16 q read 60, en+1 → 60060603.
fn assert_write_back(mode: &str, env: &[(&str, &str)]) {
    let (out, err) = run_write_back(mode, env);
    assert!(
        out.contains("63630 1830060630 60620 60621 8 61600 60060603"),
        "[{mode}] the program must answer its hand-computed values\n{out}"
    );
    for spared in ["w01", "w08", "w10", "w16"] {
        assert!(
            !err.contains(&format!("[materialise] {spared} ")),
            "[{mode}] `{spared}`'s write-back leaves nothing to tell the view from the copy\n{err}"
        );
    }
    for kept in ["w02", "w04", "w12"] {
        assert!(
            err.contains(&format!("[materialise] {kept} ")),
            "[{mode}] `{kept}` can tell its copy from a view — the copy stays\n{err}"
        );
    }
}

#[test]
fn a_bind_written_back_into_its_place_keeps_the_view_interpret() {
    assert_write_back("--interpret", STRICT);
}

#[test]
fn a_bind_written_back_into_its_place_keeps_the_view_native_c() {
    assert_write_back("--native-c", STRICT_NATIVE);
}

/// `LOFT_NO_WRITE_BACK_VIEW=1` brings back every spared copy, so the guard above measures.
#[test]
fn the_write_back_switch_restores_the_copies() {
    let (out, err) = run_write_back("--interpret", &[("LOFT_NO_WRITE_BACK_VIEW", "1")]);
    assert!(
        out.contains("63630 1830060630 60620 60621 8 61600 60060603"),
        "the copies answer the same values\n{out}"
    );
    for f in ["w01", "w08", "w10", "w16"] {
        assert!(
            err.contains(&format!("[materialise] {f} ")),
            "LOFT_NO_WRITE_BACK_VIEW=1 keeps `{f}`'s copy\n{err}"
        );
    }
}

/// `@FR-B-Ref-Reshape`, @C187 — a NUMBER a function answers is no function: a program whose
/// constant equals the definition number of `walk` keeps what the calls of `walk` hand its
/// parameter, so the call beside an element is not refused.  The numbers move with the standard
/// library, so the program's own IR says which one `count` has and the constants beside it are
/// tried, `walk`'s among them.
#[test]
fn a_constant_that_equals_a_functions_number_takes_no_function() {
    let source = |k: u32| {
        format!(
            "struct El {{ v: integer }}\nstruct Hold {{ els: vector<El> }}\n\
             fn lit() -> integer {{ {k} }}\n\
             fn count(h: Hold) -> integer {{ len(h.els) }}\n\
             fn walk(h: Hold, visit: fn(Hold) -> integer) -> integer {{ visit(h) }}\n\
             fn named(e: El, h: Hold) -> integer {{ r = walk(h, count); e.v += 100; r }}\n\
             fn main() {{ h = Hold {{ els: [El {{ v: 1 }}] }}; r = named(h.els[0], h); \
             println(\"{{r}} {{lit()}} {{h.els[0].v}}\"); }}\n"
        )
    };
    let dir = std::env::temp_dir().join(format!("loft_number_taken_{}", std::process::id()));
    loft::file_access::create_dir_all(&dir).expect("a scratch directory");
    let program = dir.join("number.loft");
    let run = |mode: &str, k: u32| {
        loft::file_access::write(&program, source(k)).expect("write the program");
        let out = loft().arg(mode).arg(&program).output().expect("spawn loft");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ir, _) = run("introspect", 0);
    let count: u32 = ir
        .lines()
        .find_map(|l| l.split_once("= n_walk(")?.1.split_once("i32)"))
        .and_then(|(args, _)| args.rsplit(' ').next()?.parse().ok())
        .expect("the call hands `count` by its number");
    for k in count - 1..count + 5 {
        let (out, err) = run("--interpret", k);
        assert!(
            out.contains(&format!("1 {k} 101")),
            "a constant {k} beside `count` = {count}: {out}{err}"
        );
    }
    loft::file_access::remove_dir_all(&dir).ok();
}

/// `@FR-B-Copy`, `@FR-B-View` — a call that is handed a function value ends a plain bind's view
/// only where some body below it RUNS one (`runs_unseen_code`): `count` reads the record that
/// holds it, `run` calls it.  A copy more or less changes no answer here, so the trace is read.
/// @falsified-at the answer left out of `copy_events::runs_foreign_code`: `reads_count` and
/// `reads_below` copy as well.
const HELD_FUNCTION: &str = r#"
struct Item { n: integer }
struct Shelf { items: vector<Item> }
struct Later { f: fn(integer), n: integer }
fn run(l: Later) { l.f(l.n); }
fn count(l: Later) -> integer { l.n }
fn below(l: Later) -> integer { count(l) }
fn reads_count(s: Shelf, l: Later) -> integer { x = s.items[0]!; a = count(l); x.n + a }
fn reads_below(s: Shelf, l: Later) -> integer { x = s.items[0]!; a = below(l); x.n + a }
fn reads_run(s: Shelf, l: Later) -> integer { x = s.items[0]!; run(l); x.n }
fn main() {
  s = Shelf { items: [Item { n: 1 }] };
  l = Later { f: fn(n: integer) { s.items[0].n = n; }, n: 77 };
  println("{reads_count(s, l)} {reads_below(s, l)} {reads_run(s, l)} {s.items[0]!.n}");
}
"#;

#[test]
fn a_callee_that_only_holds_a_function_value_costs_no_copy() {
    let dir = std::env::temp_dir().join("loft_held_function_value");
    loft::file_access::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("held_function.loft");
    loft::file_access::write(&path, HELD_FUNCTION).expect("write program");
    let out = loft()
        .arg("--interpret")
        .arg(&path)
        .env("LOFT_TRACE_DISTURB", "1")
        .output()
        .expect("spawn loft");
    let err = String::from_utf8_lossy(&out.stderr);
    // 1 + 77 twice; `run` writes 77 after the bind of `reads_run`, which keeps its 1.
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "78 78 1 77",
        "{err}"
    );
    let copied: Vec<&str> = err
        .lines()
        .filter_map(|l| l.strip_prefix("[materialise] "))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    assert_eq!(copied, ["reads_run"], "{err}");
}
