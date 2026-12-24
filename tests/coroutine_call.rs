// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-GenInline`, the vector clause over a call — a cursor over the vector a call answers
//! (`f(x) as iterator<T>`), made and walked by one `for`, runs as the loop over that vector:
//! the answer is bound once, where the cursor was made, to a local that views the buffer the
//! call delivers into, as `t = f(x)` binds it (`@FR-O-Borrow-Final`), and nothing is freed
//! twice or left unfreed for it.
//!
//! The cases run on the interpreter and `--native`, with the rule on and off: every run
//! answers the hand-computed answers and frees every store, and the trace names exactly the
//! sites inlined and kept.

use loft::file_access as fa;

const PROGRAM: &str = r#"
struct P { a: integer, b: integer }
struct D { items: vector<integer> }
struct C { n: integer }
fn mk() -> vector<P> { [for i in 1..6 { P { a: i, b: i * 10 } }] }
fn nums(n: integer) -> vector<integer> { [for i in 1..n + 1 { i }] }
fn words() -> vector<text> { ["a", "bb", "ccc"] }
fn same(v: vector<integer>) -> vector<integer> { [for x in v { x }] }
fn items(d: D) -> vector<integer> { d.items }
fn bump(c: C) -> vector<integer> { c.n += 1; [1, 2, 3] }
fn sum_all(it: iterator<integer>) -> integer { s = 0; for x in it { s += x; } s }
fn find() -> integer { for x in nums(5) as iterator<integer> { if x == 4 { return x * 10; } } 0 }

fn c01_direct() -> text { t = 0; for x in nums(5) as iterator<integer> { t += x; } "{t}" }
fn c02_chain() -> text { t = 0; for x in map(filter(nums(5) as iterator<integer>, |x| { x % 2 == 1 }), |x| { x * 10 }) { t += x; } "{t}" }
fn c03_records() -> text { t = 0; for r in filter(mk() as iterator<P>, |r| { r.a > 2 }) { t += r.b; } "{t}" }
fn c04_texts() -> text { s = ""; for w in filter(words() as iterator<text>, |w| { len(w) > 1 }) { s += w; } s }
fn c05_borrowed() -> text { d = D { items: [1, 2, 3, 4, 5] }; t = 0; for x in items(d) as iterator<integer> { t += x; } "{t}" }
fn c07_source_written() -> text { v = nums(3); t = 0; for x in filter(same(v) as iterator<integer>, |x| { x > 0 }) { v += [x]; t += x; } "{t}/{len(v)}" }
fn c08_once() -> text { c = C { n: 0 }; t = 0; for x in bump(c) as iterator<integer> { t += x; } "{t}/{c.n}" }
fn c09_break() -> text { t = 0; for x in nums(5) as iterator<integer> { if x == 3 { break; } t += x; } "{t}" }
fn c10_return() -> text { "{find()}" }
fn c11_nested() -> text { t = 0; for x in nums(3) as iterator<integer> { for y in nums(x) as iterator<integer> { t += y; } } "{t}" }
fn c12_in_loop() -> text { t = 0; for i in 0..3 { for x in nums(i + 1) as iterator<integer> { t += x; } } "{t}" }
fn c13_rev() -> text { s = ""; for x in (rev(nums(4)) as iterator<integer>) { s += "{x}"; } s }
fn c14_literal() -> text { t = 0; for x in [for i in 1..4 { i * i }] as iterator<integer> { t += x; } "{t}" }
fn c15_named() -> text { t = 0; c = filter(nums(5) as iterator<integer>, |x| { x % 2 == 1 }); for x in c { t += x; } "{t}" }
fn c16_handed() -> text { "{sum_all(nums(5) as iterator<integer>)}" }
fn c17_item_written() -> text { t = 0; for r in filter(mk() as iterator<P>, |r| { r.a > 2 }) { r.b = 1; t += r.b; } "{t}" }
fn c18_empty() -> text { t = 0; for x in nums(0) as iterator<integer> { t += x; } "{t}" }
fn c19_two_calls() -> text { t = 0; for x in nums(2) as iterator<integer> { t += x; } for x in nums(3) as iterator<integer> { t += x * 10; } "{t}" }

fn twice(v: vector<integer>) -> vector<integer> { [for x in v { x * 2 }] }
fn c20_body_calls() -> text { t = 0; for x in nums(3) as iterator<integer> { t += len(nums(x + 1)); } "{t}" }
fn c21_body_walks_call() -> text { t = 0; for x in nums(3) as iterator<integer> { for y in nums(2) { t += x * y; } } "{t}" }
fn c22_call_of_call() -> text { t = 0; for x in twice(twice(nums(2))) as iterator<integer> { t += x; } "{t}" }
fn c23_library() -> text { s = ""; for w in filter("a,bb,ccc".split(',') as iterator<text>, |w| { len(w) > 1 }) { s += w; } s }
fn c25_kept() -> text { out: vector<P> = []; for r in filter(mk() as iterator<P>, |r| { r.a > 3 }) { out += [r]; } "{len(out)}/{out[1].b}" }

fn pick(v: vector<integer>) -> vector<integer> { v }
fn c26_answers_its_parameter() -> text { v = nums(3); t = 0; for x in pick(v) as iterator<integer> { t += x; } "{t}/{len(v)}" }

fn main() {
  println("c01_direct {c01_direct()}");
  println("c02_chain {c02_chain()}");
  println("c03_records {c03_records()}");
  println("c04_texts {c04_texts()}");
  println("c05_borrowed {c05_borrowed()}");
  println("c07_source_written {c07_source_written()}");
  println("c08_once {c08_once()}");
  println("c09_break {c09_break()}");
  println("c10_return {c10_return()}");
  println("c11_nested {c11_nested()}");
  println("c12_in_loop {c12_in_loop()}");
  println("c13_rev {c13_rev()}");
  println("c14_literal {c14_literal()}");
  println("c15_named {c15_named()}");
  println("c16_handed {c16_handed()}");
  println("c17_item_written {c17_item_written()}");
  println("c18_empty {c18_empty()}");
  println("c19_two_calls {c19_two_calls()}");
  println("c20_body_calls {c20_body_calls()}");
  println("c21_body_walks_call {c21_body_walks_call()}");
  println("c22_call_of_call {c22_call_of_call()}");
  println("c23_library {c23_library()}");
  println("c25_kept {c25_kept()}");
  println("c26_answers_its_parameter {c26_answers_its_parameter()}");
}
"#;

/// Each answer computed by hand from the program text.
const STAGED: &str = "c01_direct 15\n\
c02_chain 90\n\
c03_records 120\n\
c04_texts bbccc\n\
c05_borrowed 15\n\
c07_source_written 6/6\n\
c08_once 6/1\n\
c09_break 3\n\
c10_return 40\n\
c11_nested 10\n\
c12_in_loop 10\n\
c13_rev 4321\n\
c14_literal 14\n\
c15_named 9\n\
c16_handed 15\n\
c17_item_written 3\n\
c18_empty 0\n\
c19_two_calls 63\n\
c20_body_calls 9\n\
c21_body_walks_call 18\n\
c22_call_of_call 12\n\
c23_library bbccc\n\
c25_kept 2/50\n\
c26_answers_its_parameter 6/3\n";

const VERDICTS: &[&str] = &[
    "n_c01_direct i_7integer_n___cursor_vector inlined",
    "n_c02_chain i_15integer#integer_t_8iterator_map inlined",
    "n_c03_records i_1P_t_8iterator_filter inlined",
    "n_c04_texts i_4text_t_8iterator_filter inlined",
    "n_c05_borrowed i_7integer_n___cursor_vector inlined",
    "n_c07_source_written i_7integer_t_8iterator_filter inlined",
    "n_c08_once i_7integer_n___cursor_vector inlined",
    "n_c09_break i_7integer_n___cursor_vector inlined",
    "n_c11_nested i_7integer_n___cursor_vector inlined",
    "n_c12_in_loop i_7integer_n___cursor_vector inlined",
    "n_c13_rev i_7integer_n___cursor_vector_rev inlined",
    "n_c14_literal i_7integer_n___cursor_vector kept: the generator sets its cursor position or delegates",
    "n_c15_named i_7integer_t_8iterator_filter inlined",
    "n_c17_item_written i_1P_t_8iterator_filter copies its item: the turn can write a record of the item's type",
    "n_c18_empty i_7integer_n___cursor_vector inlined",
    "n_c19_two_calls i_7integer_n___cursor_vector inlined",
    "n_c20_body_calls i_7integer_n___cursor_vector inlined",
    "n_c21_body_walks_call i_7integer_n___cursor_vector inlined",
    "n_c22_call_of_call i_7integer_n___cursor_vector inlined",
    "n_c23_library i_4text_t_8iterator_filter inlined",
    "n_c25_kept i_1P_t_8iterator_filter copies its item: the turn can write a record of the item's type",
    "n_c26_answers_its_parameter i_7integer_n___cursor_vector inlined",
    "n_find i_7integer_n___cursor_vector inlined",
];

fn file(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_gen_call_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let file = dir.join(format!("gen_call_{tag}.loft"));
    fa::write(&file, PROGRAM).expect("write the program");
    file
}

fn run(mode: &str, rule_off: bool, trace: bool) -> (String, String) {
    let file = file(&format!(
        "{}_{rule_off}_{trace}",
        mode.trim_start_matches('-')
    ));
    let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    // A cached image skips the passes: the rule's switch and its trace would read nothing.
    cmd.arg(mode)
        .arg(&file)
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_STORES", "warn")
        .env("LOFT_NATIVE_LEAK_CHECK", "1");
    if rule_off {
        cmd.env("LOFT_NO_GEN_INLINE", "1");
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

#[test]
fn a_cursor_over_a_call_answers_what_its_generator_answers() {
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.push("--native");
    }
    for mode in modes {
        for off in [false, true] {
            let (out, err) = run(mode, off, false);
            assert_eq!(out, STAGED, "{mode} (rule off: {off})\n{err}");
            assert!(
                !err.contains("not freed") && !err.contains("leak") && !err.contains("freed"),
                "{mode} (rule off: {off}) frees wrongly\n{err}"
            );
        }
    }
}

#[test]
fn a_cursor_over_a_call_is_the_loop_over_its_answer() {
    let (_, err) = run("--interpret", false, true);
    let mut seen: Vec<&str> = err
        .lines()
        .filter_map(|l| l.strip_prefix("gen-inline: "))
        .collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen, VERDICTS.to_vec(), "the trace:\n{err}");
}
