// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-CursorPlain` — a fresh cursor over a vector or a text, received where the type keeps
//! neither `#index` nor `#remove`, notes neither: it gives the same items in the same order
//! (`@FR-I-Cursor`), and a receiver whose type keeps one still reads its position and removes
//! its item (`@FR-I-Keep`, `@FR-I-Remove`).
//!
//! The cases run on the interpreter and `--native`, with the rule on and off: every run
//! answers the hand-computed answers and frees every store, and the trace names exactly the
//! cursors that note nothing and the ones a receiver keeps noting.

use loft::file_access as fa;

const PROGRAM: &str = r#"
struct P { a: integer, b: integer }
fn mk() -> vector<P> { [for i in 1..6 { P { a: i, b: i * 10 } }] }
fn nums() -> vector<integer> { [for i in 1..6 { i }] }
fn sum_all(it: iterator<integer>) -> integer { s = 0; for x in it { s += x; } s }
fn sum_b(it: iterator<P>) -> integer { s = 0; for r in it { s += r.b; } s }
fn digits(it: iterator<integer>) -> text { s = ""; for x in it { s += "{x}"; } s }
fn letters(it: iterator<character>) -> text { s = ""; for c in it { s += "{c}-"; } s }
fn first(it: iterator<integer>) -> integer { for x in it { return x; } 0 }
fn rm(c: iterator<P[#remove]>) { for x in c { if x.a == 2 { x#remove; } } }
fn ix(c: iterator<P[#index]>) -> integer { t = 0; for x in c { t += x#index * x.a; } t }
fn tix(c: iterator<character[#index]>) -> integer { t = 0; for x in c { t += x#index; } t }
fn counted(c: iterator<integer[#count]>) -> integer { t = 0; for x in c { t += x; } t * 10 + c#count }
fn lasts(c: iterator<integer[#last]>) -> integer { t = 0; for x in c { if c#last { t += x; } } t }
fn const_sum(v: const vector<P>) -> integer { c = v as iterator<P>; t = 0; for r in c { t += r.b; } t }

fn n01_handed() -> text { v = nums(); "{sum_all(v as iterator<integer>)}" }
fn n02_chain() -> text { v = nums(); "{sum_all(map(filter(v as iterator<integer>, |x| { x % 2 == 1 }), |x| { x * 10 }))}" }
fn n03_rev() -> text { v = nums(); digits((rev(v) as iterator<integer>)) }
fn n04_text() -> text { t = "aé!"; letters(t as iterator<character>) }
fn n05_records() -> text { ps = mk(); "{sum_b(ps as iterator<P>)}" }
fn n06_remove_param() -> text { ps = mk(); rm(ps as iterator<P>); "{len(ps)}/{sum_b(ps as iterator<P>)}" }
fn n07_index_param() -> text { ps = mk(); "{ix(ps as iterator<P[#index]>)}" }
fn n08_text_index() -> text { t = "abcd"; "{tix(t as iterator<character[#index]>)}" }
fn n09_remove_named() -> text { ps = mk(); c = ps as iterator<P>; for x in c { if x.a == 4 { x#remove; } } "{len(ps)}/{sum_b(ps as iterator<P>)}" }
fn n10_remove_header() -> text { ps = mk(); for x in ps as iterator<P> { if x.a == 1 { x#remove; } } "{len(ps)}/{sum_b(ps as iterator<P>)}" }
fn n11_declared() -> text { v = nums(); c: iterator<integer> = v as iterator<integer>; a = c#next; t = 0; for x in c { t += x; } "{a}/{t}" }
fn n12_const() -> text { ps = mk(); "{const_sum(ps)}" }
fn n13_count() -> text { v = nums(); "{counted(v as iterator<integer>)}" }
fn n14_last() -> text { v = nums(); "{lasts(v as iterator<integer>)}" }
fn n15_append_between() -> text { v = nums(); c: iterator<integer> = v as iterator<integer>; a = c#next; v += [100]; t = a; for x in c { t += x; } "{t}/{len(v)}" }
fn n16_slice() -> text { v = nums(); "{sum_all(v[1..4] as iterator<integer>)}" }
fn n17_fn_value() -> text { v = nums(); f = sum_all; "{f(v as iterator<integer>)}" }
fn n18_empty() -> text { v: vector<integer> = []; "{sum_all(v as iterator<integer>)}" }
fn n19_early_return() -> text { v = nums(); "{first(v as iterator<integer>)}/{first(v as iterator<integer>)}" }
fn n20_two_cursors() -> text { ps = mk(); a = sum_b(ps as iterator<P>); rm(ps as iterator<P>); "{a}/{sum_b(ps as iterator<P>)}" }
fn n21_field() -> text { ps = mk(); t = 0; for p in ps { v = [p.a, p.b]; t += sum_all(v as iterator<integer>); } "{t}" }
fn n22_text_chain() -> text { t = "a1b2c3"; letters(filter(t as iterator<character>, |c| { c >= 'a' })) }

fn main() {
  println("n01_handed {n01_handed()}");
  println("n02_chain {n02_chain()}");
  println("n03_rev {n03_rev()}");
  println("n04_text {n04_text()}");
  println("n05_records {n05_records()}");
  println("n06_remove_param {n06_remove_param()}");
  println("n07_index_param {n07_index_param()}");
  println("n08_text_index {n08_text_index()}");
  println("n09_remove_named {n09_remove_named()}");
  println("n10_remove_header {n10_remove_header()}");
  println("n11_declared {n11_declared()}");
  println("n12_const {n12_const()}");
  println("n13_count {n13_count()}");
  println("n14_last {n14_last()}");
  println("n15_append_between {n15_append_between()}");
  println("n16_slice {n16_slice()}");
  println("n17_fn_value {n17_fn_value()}");
  println("n18_empty {n18_empty()}");
  println("n19_early_return {n19_early_return()}");
  println("n20_two_cursors {n20_two_cursors()}");
  println("n21_field {n21_field()}");
  println("n22_text_chain {n22_text_chain()}");
}
"#;

/// Each answer computed by hand from the program text.
const STAGED: &str = "n01_handed 15\n\
n02_chain 90\n\
n03_rev 54321\n\
n04_text a-é-!-\n\
n05_records 150\n\
n06_remove_param 4/130\n\
n07_index_param 40\n\
n08_text_index 6\n\
n09_remove_named 4/110\n\
n10_remove_header 4/140\n\
n11_declared 1/14\n\
n12_const 150\n\
n13_count 155\n\
n14_last 5\n\
n15_append_between 115/6\n\
n16_slice 9\n\
n17_fn_value 15\n\
n18_empty 0\n\
n19_early_return 1/1\n\
n20_two_cursors 150/130\n\
n21_field 165\n\
n22_text_chain a-b-c-\n";

/// One line per fresh cursor a receiver takes: `notes nothing`, or what its receiver keeps.
const VERDICTS: &[&str] = &[
    "n_n01_handed i_7integer_n___cursor_vector notes nothing",
    "n_n02_chain i_7integer_n___cursor_vector notes nothing",
    "n_n03_rev i_7integer_n___cursor_vector_rev notes nothing",
    "n_n04_text n___cursor_text notes nothing",
    "n_n05_records i_1P_n___cursor_vector notes nothing",
    "n_n06_remove_param i_1P_n___cursor_vector notes nothing",
    "n_n06_remove_param i_1P_n___cursor_vector notes: its receiver keeps [#remove]",
    "n_n07_index_param i_1P_n___cursor_vector notes: its receiver keeps [#index]",
    "n_n08_text_index n___cursor_text notes: its receiver keeps [#index]",
    "n_n09_remove_named i_1P_n___cursor_vector notes nothing",
    "n_n09_remove_named i_1P_n___cursor_vector notes: its receiver keeps [#remove]",
    "n_n10_remove_header i_1P_n___cursor_vector notes nothing",
    "n_n11_declared i_7integer_n___cursor_vector notes nothing",
    "n_n14_last i_7integer_n___cursor_vector notes nothing",
    "n_n15_append_between i_7integer_n___cursor_vector notes nothing",
    "n_n18_empty i_7integer_n___cursor_vector notes nothing",
    "n_n19_early_return i_7integer_n___cursor_vector notes nothing",
    "n_n19_early_return i_7integer_n___cursor_vector notes nothing",
    "n_n20_two_cursors i_1P_n___cursor_vector notes nothing",
    "n_n20_two_cursors i_1P_n___cursor_vector notes nothing",
    "n_n20_two_cursors i_1P_n___cursor_vector notes: its receiver keeps [#remove]",
    "n_n21_field i_7integer_n___cursor_vector notes nothing",
    "n_n22_text_chain n___cursor_text notes nothing",
];

fn file(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_cursor_plain_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let file = dir.join(format!("cursor_plain_{tag}.loft"));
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
        cmd.env("LOFT_NO_CURSOR_PLAIN", "1");
    }
    if trace {
        cmd.env("LOFT_TRACE_CURSOR_PLAIN", "1");
    }
    let out = cmd.output().expect("run loft");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_cursor_that_notes_nothing_gives_the_same_items() {
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.push("--native");
    }
    for mode in modes {
        for off in [false, true] {
            let (out, err) = run(mode, off, false);
            assert_eq!(out, STAGED, "{mode} (rule off: {off})\n{err}");
            assert!(
                !err.contains("not freed") && !err.contains("leak"),
                "{mode} (rule off: {off}) leaks\n{err}"
            );
        }
    }
}

#[test]
fn a_cursor_notes_exactly_where_its_receiver_keeps_a_note() {
    let (_, err) = run("--interpret", false, true);
    let mut seen: Vec<&str> = err
        .lines()
        .filter_map(|l| l.strip_prefix("cursor-plain: "))
        .collect();
    seen.sort_unstable();
    assert_eq!(seen, VERDICTS.to_vec(), "the trace:\n{err}");
}
