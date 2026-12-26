// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-GenInline`, the capture clause — a callback written in place that captures VALUES
//! alone (numbers, texts) is called by number with the record of what it captured, so a
//! chain over it runs as the loop over the vector, as a chain whose callback captures nothing
//! does.  A callback that captures a record, a vector or a variable it changes holds a
//! reference: it stays a function value, and the chain still answers the same.
//!
//! The cases run on the interpreter and `--native`, with the clause on and off and with the
//! whole rule off: every run answers the hand-computed answers and frees every store, and the
//! trace names exactly the callbacks called with their record.
//!
//! The second program guards the rule's read-only question against a turn that reaches its
//! own function through a helper: what a turn can write is asked of every function it
//! reaches, the one being rewritten too.

use loft::file_access as fa;

const PROGRAM: &str = r##"
struct P { a: integer, b: integer }
enum E { A, B }

fn mk() -> vector<integer> { [for i in 1..7 { i }] }
fn mkp() -> vector<P> { [for i in 1..6 { P { a: i, b: i * 10 } }] }
fn commas(ws: vector<text>) -> text { s = ""; for w in ws { if len(s) > 0 { s += ","; } s += w; } s }
fn scaled(v: vector<integer>, k: integer) -> vector<integer> { v.map(|x| { x * k }) }
fn first_over(v: vector<integer>, k: integer) -> integer { for y in v.map(|x| { x * k }) { if y > 6 { return y; } } 0 }

fn c01_int() -> text { v = mk(); k = 10; t = 0; for y in v.map(|x| { x * 2 + k }) { t += y; } "{t}" }
fn c02_filter() -> text { v = mk(); k = 1; t = 0; for y in v.filter(|x| { x % 3 == k }) { t += y; } "{t}" }
fn c03_float() -> text { v = mk(); f = 0.5; t = 0.0; for y in v.map(|x| { x as float * f }) { t += y; } "{t}" }
fn c04_bool() -> text { v = mk(); inv = true; t = 0; for y in v.filter(|x| { (x % 2 == 0) != inv }) { t += y; } "{t}" }
fn c05_text() -> text { v = mk(); pre = "ab"; out = ""; for s in v.map(|x| { "{pre}{x}" }) { out += s; } out }
fn c06_two() -> text { v = mk(); a = 2; b = 100; t = 0; for y in v.filter(|x| { x > a }).map(|x| { x + b }) { t += y; } "{t}" }
fn c07_collect() -> text { v = mk(); k = 3; w = v.map(|x| { x * k }); v[0] = 100; t = 0; for y in w { t += y; } "{t}/{len(w)}" }
fn c08_break() -> text { v = mk(); k = 10; t = 0; for y in v.map(|x| { x + k }) { if y > 13 { break; } t += y; } "{t}" }
fn c09_continue() -> text { v = mk(); k = 1; t = 0; for y in v.map(|x| { x + k }) { if y % 2 == 0 { continue; } t += y; } "{t}" }
fn c10_in_loop() -> text { v = mk(); t = 0; for r in 0..3 { for y in v.map(|x| { x * r }) { t += y; } } "{t}" }
fn c11_changed() -> text { v = mk(); k = 1; t = 0; for y in v.map(|x| { x + k }) { k = 100; t += y; } "{t}/{k}" }
fn c12_rec_filter() -> text { ps = mkp(); lim = 25; t = 0; for r in ps.filter(|p| { p.b > lim }) { t += r.b; } "{t}" }
fn c13_rec_map() -> text { ps = mkp(); m = 3; t = 0; for n in ps.map(|p| { p.b * m }) { t += n; } "{t}" }
fn c14_rec_capture() -> text { v = mk(); acc = P { a: 0, b: 0 }; t = 0; for y in v.map(|x| { acc.b += x; x }) { t += y; } "{t}/{acc.b}" }
fn c15_counter() -> text { v = mk(); n = 0; t = 0; for y in v.map(|x| { n += 1; x * n }) { t += y; } "{t}/{n}" }
fn c16_vec_capture() -> text { v = mk(); ws = [10, 20]; t = 0; for y in v.map(|x| { x + ws[0] }) { t += y; } "{t}" }
fn c17_walked_capture() -> text { v = mk(); t = 0; for y in v.map(|x| { x + len(v) }) { t += y; } "{t}" }
fn c18_text_collect() -> text { ws = ["a", "bb", "ccc", "dddd"]; n = 2; k = ws.filter(|w| { len(w) > n }); ws[2] = "x"; commas(k) }
fn c19_fn_result() -> text { v = mk(); w = scaled(v, 2); t = 0; for y in w { t += y; } "{t}/{len(w)}" }
fn c21_enum() -> text { v = mk(); e = B; t = 0; for y in v.filter(|x| { (x % 2 == 0) == (e == B) }) { t += y; } "{t}" }
fn c22_two_caps() -> text { v = mk(); a = 1; b = 2; t = 0; for y in v.map(|x| { x * a + b }) { t += y; } "{t}" }
fn c23_text_chain() -> text { v = mk(); pre = "p"; k = 1; out = ""; for s in v.map(|x| { "{pre}{x + k}" }).filter(|s| { len(s) > k }) { out += s; } out }
fn c27_return() -> text { v = mk(); "{first_over(v, 2)}/{first_over(v, 1)}" }
fn c28_rec_text() -> text { ps = mkp(); tag = "#"; out = ""; for s in ps.map(|p| { "{tag}{p.a}" }) { out += s; } out }
fn c29_rec_collect() -> text { ps = mkp(); lim = 15; k = ps.filter(|p| { p.b > lim }); ps[4].b = 0; t = 0; for r in k { t += r.b; } "{t}/{len(k)}" }

fn nums(n: integer) -> iterator<integer> { for i in 1..n { yield i; } }
fn c30_gen_map() -> text { k = 10; t = 0; for y in nums(7).map(|x| { x * 2 + k }) { t += y; } "{t}" }
fn c31_gen_loop() -> text { k = 1; t = 0; for r in 0..3 { for y in nums(7).filter(|x| { x % 3 == k }) { t += y + r; } } "{t}" }
fn c32_gen_text() -> text { pre = "n"; out = ""; for s in nums(4).map(|x| { "{pre}{x}" }) { out += s; } out }

fn main() {
  println("c01 {c01_int()}");
  println("c02 {c02_filter()}");
  println("c03 {c03_float()}");
  println("c04 {c04_bool()}");
  println("c05 {c05_text()}");
  println("c06 {c06_two()}");
  println("c07 {c07_collect()}");
  println("c08 {c08_break()}");
  println("c09 {c09_continue()}");
  println("c10 {c10_in_loop()}");
  println("c11 {c11_changed()}");
  println("c12 {c12_rec_filter()}");
  println("c13 {c13_rec_map()}");
  println("c14 {c14_rec_capture()}");
  println("c15 {c15_counter()}");
  println("c16 {c16_vec_capture()}");
  println("c17 {c17_walked_capture()}");
  println("c18 {c18_text_collect()}");
  println("c19 {c19_fn_result()}");
  println("c21 {c21_enum()}");
  println("c22 {c22_two_caps()}");
  println("c23 {c23_text_chain()}");
  println("c27 {c27_return()}");
  println("c28 {c28_rec_text()}");
  println("c29 {c29_rec_collect()}");
  println("c30 {c30_gen_map()}");
  println("c31 {c31_gen_loop()}");
  println("c32 {c32_gen_text()}");
}
"##;

/// Hand-computed.  `v` is `[1..6]`, `ps` is `P { a: i, b: i * 10 }` for `i` in `1..5`.
const ANSWERS: &str = "c01 102\n\
c02 5\n\
c03 10.5\n\
c04 9\n\
c05 ab1ab2ab3ab4ab5ab6\n\
c06 418\n\
c07 63/6\n\
c08 36\n\
c09 15\n\
c10 63\n\
c11 27/100\n\
c12 120\n\
c13 450\n\
c14 21/21\n\
c15 91/6\n\
c16 81\n\
c17 57\n\
c18 ccc,dddd\n\
c19 42/6\n\
c21 12\n\
c22 33\n\
c23 p2p3p4p5p6p7\n\
c27 8/0\n\
c28 #1#2#3#4#5\n\
c29 140/4\n\
c30 102\n\
c31 21\n\
c32 n1n2n3\n\
";

/// The callbacks called with their record: every case but the four whose callback captures a
/// reference (c14 a record it writes, c15 a counter it changes, c16 a vector, c17 the vector
/// the chain walks), and c32, whose generator yields a text and so stays a generator.  c30
/// and c31 walk a generator the program wrote: the pass after the scope pass takes those.
const WITH_RECORD: &[&str] = &[
    "n_c01_int n___lambda_c01_int_0",
    "n_c02_filter n___lambda_c02_filter_0",
    "n_c03_float n___lambda_c03_float_0",
    "n_c04_bool n___lambda_c04_bool_0",
    "n_c05_text n___lambda_c05_text_0",
    "n_c06_two n___lambda_c06_two_0",
    "n_c06_two n___lambda_c06_two_1",
    "n_c07_collect n___lambda_c07_collect_0",
    "n_c08_break n___lambda_c08_break_0",
    "n_c09_continue n___lambda_c09_continue_0",
    "n_c10_in_loop n___lambda_c10_in_loop_0",
    "n_c11_changed n___lambda_c11_changed_0",
    "n_c12_rec_filter n___lambda_c12_rec_filter_0",
    "n_c13_rec_map n___lambda_c13_rec_map_0",
    "n_c18_text_collect n___lambda_c18_text_collect_0",
    "n_c21_enum n___lambda_c21_enum_0",
    "n_c22_two_caps n___lambda_c22_two_caps_0",
    "n_c23_text_chain n___lambda_c23_text_chain_0",
    "n_c23_text_chain n___lambda_c23_text_chain_1",
    "n_c28_rec_text n___lambda_c28_rec_text_0",
    "n_c29_rec_collect n___lambda_c29_rec_collect_0",
    "n_c30_gen_map n___lambda_c30_gen_map_0",
    "n_c31_gen_loop n___lambda_c31_gen_loop_0",
    "n_first_over n___lambda_first_over_0",
    "n_scaled n___lambda_scaled_0",
];

/// A turn that reaches its own function through a helper, and writes the item there.
const SELF_REACHING: &str = r##"
struct R { n: integer }

fn touch(r: R, v: vector<R>, depth: integer) {
  if depth == 0 {
    r.n += 100;
    return;
  }
  for x in v.filter(fn(q: R) -> boolean { q.n > 0 }) {
    bump(x, v);
  }
}

fn bump(r: R, v: vector<R>) {
  touch(r, v, 0);
}

fn main() {
  v = [R { n: 1 }, R { n: 2 }, R { n: 3 }];
  touch(v[0], v, 1);
  println("{v[0].n} {v[1].n} {v[2].n}");
}
"##;

fn file(tag: &str, program: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_gen_capture_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let file = dir.join(format!("gen_capture_{tag}.loft"));
    fa::write(&file, program).expect("write the program");
    file
}

fn run(program: &str, mode: &str, switch: Option<&str>, trace: bool) -> (String, String) {
    let file = file(
        &format!(
            "{}_{}_{}_{trace}",
            program.len(),
            mode.trim_start_matches('-'),
            switch.unwrap_or("on")
        ),
        program,
    );
    let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    // A cached image skips the passes: the rule's switch and its trace would read nothing.
    cmd.arg(mode)
        .arg(&file)
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_STORES", "warn")
        .env("LOFT_NATIVE_LEAK_CHECK", "1");
    if let Some(s) = switch {
        cmd.env(s, "1");
    }
    if trace {
        cmd.env("LOFT_TRACE_GEN_INLINE", "1");
    }
    let out = cmd.output().expect("run loft");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn modes() -> Vec<&'static str> {
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.push("--native");
    }
    modes
}

const SWITCHES: [Option<&str>; 3] = [
    None,
    Some("LOFT_NO_GEN_CAPTURE"),
    Some("LOFT_NO_GEN_INLINE"),
];

#[test]
fn a_callback_called_with_its_record_answers_what_the_function_value_answers() {
    for mode in modes() {
        for switch in SWITCHES {
            let (out, err) = run(PROGRAM, mode, switch, false);
            assert_eq!(out, ANSWERS, "{mode} ({switch:?})\n{err}");
            assert!(
                !err.contains("not freed") && !err.contains("leak") && !err.contains("freed twice"),
                "{mode} ({switch:?}) leaks or frees twice\n{err}"
            );
        }
    }
}

fn with_record(err: &str) -> Vec<&str> {
    let mut seen: Vec<&str> = err
        .lines()
        .filter_map(|l| l.strip_prefix("gen-inline: "))
        .filter_map(|l| l.strip_suffix(" called with its record"))
        .collect();
    seen.sort_unstable();
    seen.dedup();
    seen
}

#[test]
fn a_callback_is_called_with_its_record_exactly_where_it_captured_values_alone() {
    let (_, err) = run(PROGRAM, "--interpret", None, true);
    assert_eq!(with_record(&err), WITH_RECORD.to_vec(), "the trace:\n{err}");
    let (_, off) = run(PROGRAM, "--interpret", Some("LOFT_NO_GEN_CAPTURE"), true);
    assert!(with_record(&off).is_empty(), "the clause is off:\n{off}");
}

#[test]
fn a_turn_that_reaches_its_own_function_keeps_the_copy_of_the_item_it_writes() {
    for mode in modes() {
        for switch in [None, Some("LOFT_NO_GEN_INLINE")] {
            let (out, err) = run(SELF_REACHING, mode, switch, false);
            assert_eq!(out, "1 2 3\n", "{mode} ({switch:?})\n{err}");
        }
    }
    let (_, err) = run(SELF_REACHING, "--interpret", None, true);
    assert!(
        err.contains(
            "gen-inline: n_touch i_1R_t_8iterator_filter copies its item: \
             the turn can write a record of the item's type"
        ),
        "the trace:\n{err}"
    );
}
