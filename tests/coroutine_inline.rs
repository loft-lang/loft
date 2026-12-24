// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-GenInline` — a generator that one `for` makes and walks, and that nothing else
//! names, runs as that loop.  The cases below run on the interpreter and `--native`, with the
//! rule on and off: every run answers the hand-computed staged answers (the rule never changes
//! a value or an order of output) and frees every store, and the rule's trace names exactly
//! the generators it inlined and the ones it kept, with the reason.

use loft::file_access as fa;

const PROGRAM: &str = r#"
struct Tally { n: integer }
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn even(t: Tally, x: integer) -> boolean { t.n += 1; x % 2 == 0 }
fn mark(t: Tally, v: integer) -> integer { t.n = t.n * 10 + v; v }
fn until(n: integer, stop: integer) -> iterator<integer> { for i in 0..n { if i == stop { break; } yield i; } }
fn twice(i: iterator<integer>) -> iterator<integer> { #ends "i ends" for x in i { total = x * 2; yield total; } }
fn doubled(n: integer) -> iterator<integer> { #ends "up ends" for x in up(0, n) { yield x * 2; } }
fn halves(n: integer) -> iterator<float> { for i in 0..n { yield i as float / 2.0; } }
fn two() -> iterator<integer> { yield 1; yield 2; }
fn words() -> iterator<text> { yield "alpha"; yield "be"; yield "gamma"; }

fn f_chain() -> text { total = 0; for x in up(0, 10).filter(|x| { x % 3 == 0 }).map(|x| { x * 2 }) { total += x; } "{total}" }
fn f_break() -> text { total = 0; for x in up(0, 100).map(|x| { x + 1 }) { if x > 3 { break; } total += x; } "{total}" }
fn f_continue() -> text { total = 0; #ends "up ends" for x in up(0, 6) { if x % 2 == 0 { continue; } total += x; } "{total}" }
fn f_outer_break() -> text { total = 0; n = 0; for a in 0..3 { for x in up(0, 5).map(|x| { x * 1 }) { if x == 2 { a#break; } total += x; n += 1; } } "{total} {n}" }
fn first_big(n: integer) -> integer { for x in up(0, n).map(|x| { x * 3 }) { if x > 10 { return x; } } -1 }
fn f_return() -> text { "{first_big(9)} {first_big(2)}" }
fn f_generator_breaks() -> text { total = 0; for x in until(10, 4).map(|x| { x + 0 }) { if x == 1 { continue; } total += x; } "{total}" }
fn f_capture() -> text { t = Tally { n: 0 }; got = 0; for x in filter(up(1, 9), |x| { even(t, x) }) { got = x; break; } u = Tally { n: 0 }; s = 0; for x in up(1, 9).filter(|x| { even(u, x) }) { s += x; } "{got} {t.n} {s} {u.n}" }
fn f_arg_order() -> text { t = Tally { n: 0 }; total = 0; for x in up(mark(t, 1), mark(t, 4)).map(|x| { x * 2 }) { total += x; } "{t.n} {total}" }
fn f_same_names() -> text { total = 100; i = 7; #ends "twice ends" for x in twice(up(1, 4)) { total += x + i; } "{total}" }
fn f_inside_generator() -> text { total = 0; #ends "doubled ends" for y in doubled(4) { total += y; } g = doubled(3); a = g#next ?? -1; b = g#next ?? -1; "{total} {a} {b}" }
fn f_empty() -> text { total = 0; n = 0; for x in up(3, 3).map(|x| { x + 1 }) { total += x; n += 1; } "{total} {n}" }
fn f_collect() -> text { r = [for x in up(1, 6).map(|x| { x * x }) { x }]; "{r} {len(r)}" }
fn f_floats() -> text { t = 0.0; #ends "halves ends" for h in halves(5) { t += h; } "{t}" }
fn f_over_a_cursor() -> text { v = [5, 6, 7, 8]; total = 0; for x in (v as iterator<integer>).map(|x| { x + 1 }) { total += x; } "{total}" }
fn f_over_two_yields() -> text { total = 0; for x in two().map(|x| { x * 10 }) { total += x; } "{total}" }
fn from_opt(a: integer?, b: integer) -> iterator<integer> { s = a ?? 2; for i in s..b { yield i; } }
fn pick(flag: boolean) -> integer? { if flag { 3 } else { null } }
fn f_nullable() -> text { t = 0; #ends "from_opt ends" for x in from_opt(pick(false), 5) { t += x; } u = 0; #ends "from_opt ends" for x in from_opt(pick(true), 5) { u += x; } "{t} {u}" }
fn f_left_over_a_cursor() -> text { v = [5, 6, 7, 8]; first = 0; for x in (v as iterator<integer>).map(|x| { x + 1 }) { first = x; break; } "{first}" }
fn k_left_over_two_yields() -> text { first = 0; for x in two().map(|x| { x * 10 }) { first = x; break; } "{first}" }
fn k_resumed() -> text { total = 0; g = up(0, 5); #ends "break" for x in g { if x == 1 { break; } } #ends "g ends" for x in g { total += x; } "{total}" }
fn k_stepped_by_hand() -> text { total = 0; g = up(0, 5); a = g#next ?? -1; #ends "g ends" for x in g { total += x; } "{a} {total}" }
fn k_text_items() -> text { r = ""; for w in words().filter(|w| { len(w) > 2 }).map(|w| { "<{w}>" }) { r += w; } r }

fn main() {
  println("f_chain {f_chain()}");
  println("f_break {f_break()}");
  println("f_continue {f_continue()}");
  println("f_outer_break {f_outer_break()}");
  println("f_return {f_return()}");
  println("f_generator_breaks {f_generator_breaks()}");
  println("f_capture {f_capture()}");
  println("f_arg_order {f_arg_order()}");
  println("f_same_names {f_same_names()}");
  println("f_inside_generator {f_inside_generator()}");
  println("f_empty {f_empty()}");
  println("f_collect {f_collect()}");
  println("f_floats {f_floats()}");
  println("f_over_a_cursor {f_over_a_cursor()}");
  println("f_over_two_yields {f_over_two_yields()}");
  println("f_nullable {f_nullable()}");
  println("f_left_over_a_cursor {f_left_over_a_cursor()}");
  println("k_left_over_two_yields {k_left_over_two_yields()}");
  println("k_resumed {k_resumed()}");
  println("k_stepped_by_hand {k_stepped_by_hand()}");
  println("k_text_items {k_text_items()}");
}
"#;

/// Each answer computed by hand from the program text.
const STAGED: &str = "f_chain 36\n\
f_break 6\n\
f_continue 9\n\
f_outer_break 1 2\n\
f_return 12 -1\n\
f_generator_breaks 5\n\
f_capture 2 2 20 8\n\
f_arg_order 14 12\n\
f_same_names 133\n\
f_inside_generator 12 0 2\n\
f_empty 0 0\n\
f_collect [1,4,9,16,25] 5\n\
f_floats 5\n\
f_over_a_cursor 30\n\
f_over_two_yields 30\n\
f_nullable 9 7\n\
f_left_over_a_cursor 6\n\
k_left_over_two_yields 10\n\
k_resumed 9\n\
k_stepped_by_hand 0 10\n\
k_text_items <alpha><gamma>\n";

fn run(mode: &str, rule_off: bool, trace: bool) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("loft_gen_inline_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let file = dir.join(format!(
        "gen_inline_{}_{rule_off}_{trace}.loft",
        mode.trim_start_matches('-')
    ));
    fa::write(&file, PROGRAM).expect("write the program");
    let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    // A cached image skips the passes: the rule's switch and its trace would read nothing.
    cmd.arg(mode)
        .arg(&file)
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_STORES", "warn");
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
fn every_case_answers_the_staged_answer_on_every_backend() {
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.push("--native");
    }
    for mode in modes {
        for off in [false, true] {
            let (out, err) = run(mode, off, false);
            assert_eq!(out, STAGED, "{mode} (rule off: {off})\n{err}");
            assert!(
                !err.contains("not freed"),
                "{mode} (rule off: {off}) leaks\n{err}"
            );
        }
    }
}

#[test]
fn the_rule_inlines_exactly_the_generators_it_admits() {
    let (_, err) = run("--interpret", false, true);
    let mut seen: Vec<&str> = err
        .lines()
        .filter_map(|l| l.strip_prefix("gen-inline: "))
        .collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen, VERDICTS.to_vec(), "the trace:\n{err}");
}

/// The rule's verdict per site, sorted.  A site whose generator is bound to a variable the
/// program names again (`k_resumed`, `k_stepped_by_hand`) is no site, and has no line.
const VERDICTS: &[&str] = &[
    "n_doubled n_up inlined",
    "n_f_arg_order i_15integer#integer_t_8iterator_map inlined",
    "n_f_break i_15integer#integer_t_8iterator_map inlined",
    "n_f_capture i_7integer_t_8iterator_filter inlined",
    "n_f_chain i_15integer#integer_t_8iterator_map inlined",
    "n_f_collect i_15integer#integer_t_8iterator_map inlined",
    "n_f_continue n_up inlined",
    "n_f_empty i_15integer#integer_t_8iterator_map inlined",
    "n_f_floats n_halves inlined",
    "n_f_generator_breaks i_15integer#integer_t_8iterator_map inlined",
    "n_f_inside_generator n_doubled inlined",
    "n_f_left_over_a_cursor i_15integer#integer_t_8iterator_map inlined",
    "n_f_nullable n_from_opt inlined",
    "n_f_outer_break i_15integer#integer_t_8iterator_map inlined",
    "n_f_over_a_cursor i_15integer#integer_t_8iterator_map inlined",
    "n_f_over_two_yields i_15integer#integer_t_8iterator_map inlined",
    "n_f_same_names n_twice inlined",
    "n_first_big i_15integer#integer_t_8iterator_map inlined",
    "n_k_left_over_two_yields i_15integer#integer_t_8iterator_map kept: a cursor argument stays a cursor, and the loop can be left early or the cursor is shared",
    "n_k_resumed n_up kept: the generator is named beyond its one loop",
    "n_k_stepped_by_hand n_up kept: the generator is named beyond its one loop",
];
