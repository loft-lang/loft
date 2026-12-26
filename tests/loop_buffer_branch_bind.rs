// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-O-Buffer`, the caller's half — the buffer a call is handed for its vector result is
//! never a store one of the call's arguments reaches.  A function that builds its result in
//! that buffer clears it on entry, before it reads its arguments, so a caller that handed the
//! store its own argument lives in gets an empty answer and no diagnostic (loft#2988).
//!
//! A loop is where one call site is handed its buffer again.  The plain bind `v = f(v)` takes
//! a second buffer and rotates the two; these cases are the binds whose VALUE is a branch or
//! a block with that call where its value is — an `if`, a `match`, a block, an arm that
//! answers a literal, a call inside the call's own argument, the same bind inside a callee,
//! elements with a `drop`, and (`b19` on) the same bind in a function that ANSWERS the local,
//! which may then not be renamed onto the function's own result buffer.  Every answer is computed by hand from the program text, on the
//! interpreter and `--native`, and every store is freed.  `b13` to `b16` are the controls:
//! shapes where each pass's argument is in another buffer already.

use loft::file_access as fa;

const PROGRAM: &str = r#"
struct Row { n: integer, name: text }
struct H { id: integer }
operator drop(self: H) { print("d{self.id} "); }

fn mk(k: integer) -> vector<Row> { v: vector<Row> = []; for i in 0..k { v += [Row { n: i, name: "r{i}" }]; } v }
fn tail(v: vector<Row>) -> vector<Row> { k: vector<Row> = []; for r in v { if r.n > 0 { k += [Row { n: r.n - 1, name: r.name }]; } } k }
fn halve(v: vector<integer>) -> vector<integer> { [for x in v { if x > 0 { x - 1 } else { 0 } }] }
fn dbl(v: vector<integer>) -> vector<integer> { [for x in v { x * 2 }] }
fn dec(v: vector<H>) -> vector<H> { [for h in v { H { id: h.id - 1 } }] }
fn shrink(v: vector<Row>, k: integer) -> vector<Row> { r = v; for _i in 0..k { r = if len(r) > 1 { tail(r) } else { r }; } r }

fn b01_if() -> text { v = [5, 6, 7]; for _i in 0..3 { v = if len(v) > 0 { halve(v) } else { v }; } "{v}" }
fn b02_match() -> text { v = [5, 6, 7]; for i in 0..4 { v = match i % 2 { 0 => halve(v), _ => v }; } "{v}" }
fn b03_block() -> text { v = [5, 6, 7]; for _i in 0..3 { v = { n = len(v); if n > 0 { halve(v) } else { v } }; } "{v}" }
fn b04_while() -> text { v = [5, 6, 7]; i = 0; while i < 3 { v = if i < 5 { halve(v) } else { v }; i += 1; } "{v}" }
fn b05_records() -> text { rows = mk(40); for _i in 0..3 { rows = if len(rows) > 2 { tail(rows) } else { rows }; } "{len(rows)} {rows[0].name} {rows[0].n}" }
fn b06_nested_loops() -> text { v = [5, 6, 7]; for _a in 0..2 { for _b in 0..2 { v = if len(v) > 0 { halve(v) } else { v }; } } "{v}" }
fn b07_continue() -> text { v = [5, 6, 7]; for i in 0..4 { if i == 1 { continue; } v = if len(v) > 0 { halve(v) } else { v }; } "{v}" }
fn b08_copy_stays() -> text { v = [5, 6, 7]; keep = v; for _i in 0..3 { v = if len(v) > 0 { halve(v) } else { v }; } "{v} {keep}" }
fn b09_literal_arm() -> text { v = [5, 6, 7]; for i in 0..2 { v = if i < 5 { halve(v) } else { [] }; } "{v}" }
fn b10_built_arm() -> text { v = [5, 6, 7]; for i in 0..3 { v = if i < 2 { halve(v) } else { [for x in v { x }] }; } "{v}" }
fn b11_feed_in_argument() -> text { v = [5, 6, 7]; for i in 0..3 { v = if i < 5 { halve(if i == 1 { halve(v) } else { v }) } else { v }; } "{v}" }
fn b12_statement_first() -> text { v = [5, 6, 7]; n = 0; for i in 0..3 { v = if i < 5 { n += 1; halve(v) } else { v }; } "{v} {n}" }
fn b13_both_arms() -> text { v = [5, 6, 7]; for i in 0..4 { v = if i % 2 == 0 { halve(v) } else { dbl(v) }; } "{v}" }
fn b14_else_if() -> text { v = [5, 6, 7]; for i in 0..4 { v = if i == 0 { halve(v) } else if i == 1 { dbl(v) } else { v }; } "{v}" }
fn b15_one_pass() -> text { v = [5, 6, 7]; for i in 0..3 { v = if i == 1 { halve(v) } else { v }; } "{v}" }
fn b16_other_local() -> text { v = [5, 6, 7]; z = [1]; for i in 0..3 { v = if i < 2 { halve(v) } else { z }; } "{v} {z}" }
fn b17_in_callee() -> text { k = shrink(mk(10), 3); "{len(k)} {k[0].name} {k[0].n}" }
fn b18_drops() -> text { hs = [H { id: 5 }, H { id: 9 }]; for i in 0..2 { hs = if i < 5 { dec(hs) } else { hs }; } "{hs[0].id} {hs[1].id}" }

fn b25_match_drops() -> text { hs = [H { id: 5 }, H { id: 9 }]; for i in 0..4 { hs = match i % 2 { 0 => dec(hs), _ => hs }; } "{hs[0].id} {hs[1].id}" }
fn b26_braced_drops() -> text { hs = [H { id: 5 }, H { id: 9 }]; for i in 0..4 { hs = match i % 2 { 0 => { dec(hs) }, _ => { hs } }; } "{hs[0].id} {hs[1].id}" }
fn b27_kept_drops() -> text { hs = [H { id: 5 }]; z = [H { id: 1 }]; hs = match len(z) { 0 => z, _ => hs }; "{hs[0].id}" }

fn r_call(k: integer) -> vector<integer> { x = dbl([16, 17]); for _i in 0..3 { x = if k == 0 { halve(x) } else { x }; } x }
fn r_lit(k: integer) -> vector<integer> { x = [32, 34]; for _i in 0..3 { x = if k == 0 { halve(x) } else { x }; } x }
fn r_join(p: vector<integer>, k: integer) -> vector<integer> { x = dbl([16, 17]); for _i in 0..3 { x = if k == 0 { halve(x) } else { x }; } if k == 0 { x } else { p } }
fn r_tail_call(k: integer) -> vector<integer> { x = dbl([16, 17]); for _i in 0..3 { x = if k == 0 { halve(x) } else { x }; } halve(x) }
fn r_match(k: integer) -> vector<integer> { x = dbl([16, 17]); for _i in 0..3 { x = match k { 0 => halve(x), _ => x }; } x }
fn r_under_if(k: integer) -> vector<integer> { x = dbl([16, 17]); if k < 5 { x = if k == 0 { halve(x) } else { x }; } x }

fn main() {
  println("b01_if {b01_if()}");
  println("b02_match {b02_match()}");
  println("b03_block {b03_block()}");
  println("b04_while {b04_while()}");
  println("b05_records {b05_records()}");
  println("b06_nested_loops {b06_nested_loops()}");
  println("b07_continue {b07_continue()}");
  println("b08_copy_stays {b08_copy_stays()}");
  println("b09_literal_arm {b09_literal_arm()}");
  println("b10_built_arm {b10_built_arm()}");
  println("b11_feed_in_argument {b11_feed_in_argument()}");
  println("b12_statement_first {b12_statement_first()}");
  println("b13_both_arms {b13_both_arms()}");
  println("b14_else_if {b14_else_if()}");
  println("b15_one_pass {b15_one_pass()}");
  println("b16_other_local {b16_other_local()}");
  println("b17_in_callee {b17_in_callee()}");
  println("b18_drops {b18_drops()}");
  println("b19_ret_call {r_call(0)} {r_call(1)}");
  println("b20_ret_lit {r_lit(0)} {r_lit(1)}");
  println("b21_ret_join {r_join([4, 6], 0)} {r_join([4, 6], 1)}");
  println("b22_ret_tail_call {r_tail_call(0)} {r_tail_call(1)}");
  println("b23_ret_match {r_match(0)} {r_match(1)}");
  println("b24_ret_under_if {r_under_if(0)} {r_under_if(1)}");
  println("b25_match_drops {b25_match_drops()}");
  println("b26_braced_drops {b26_braced_drops()}");
  println("b27_kept_drops {b27_kept_drops()}");
}
"#;

/// Each answer computed by hand from the program text.  `b18` prints each element as it is
/// dropped: the two the first pass replaces, the two the second replaces, and the last two
/// when `hs` goes out of scope, before the caller prints the line.  `b25` and `b26` are the
/// same through a `match` whose other arm keeps `hs`; `b27` keeps it, so `z` and then `hs` go
/// at the end of the function.
const ANSWERS: &str = "b01_if [2,3,4]\n\
b02_match [3,4,5]\n\
b03_block [2,3,4]\n\
b04_while [2,3,4]\n\
b05_records 37 r3 0\n\
b06_nested_loops [1,2,3]\n\
b07_continue [2,3,4]\n\
b08_copy_stays [2,3,4] [5,6,7]\n\
b09_literal_arm [3,4,5]\n\
b10_built_arm [3,4,5]\n\
b11_feed_in_argument [1,2,3]\n\
b12_statement_first [2,3,4] 3\n\
b13_both_arms [14,18,22]\n\
b14_else_if [8,10,12]\n\
b15_one_pass [4,5,6]\n\
b16_other_local [1] [1]\n\
b17_in_callee 7 r3 0\n\
d5 d9 d4 d8 d3 d7 b18_drops 3 7\n\
b19_ret_call [29,31] [32,34]\n\
b20_ret_lit [29,31] [32,34]\n\
b21_ret_join [29,31] [4,6]\n\
b22_ret_tail_call [28,30] [31,33]\n\
b23_ret_match [29,31] [32,34]\n\
b24_ret_under_if [31,33] [32,34]\n\
d5 d9 d4 d8 d3 d7 b25_match_drops 3 7\n\
d5 d9 d4 d8 d3 d7 b26_braced_drops 3 7\n\
d1 d5 b27_kept_drops 5\n";

fn run(mode: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("loft_branch_bind_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let file = dir.join(format!("branch_bind_{}.loft", mode.trim_start_matches('-')));
    fa::write(&file, PROGRAM).expect("write the program");
    let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    cmd.arg(mode)
        .arg(&file)
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_STORES", "warn")
        .env("LOFT_NATIVE_LEAK_CHECK", "1");
    let out = cmd.output().expect("run loft");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_bind_from_a_branch_in_a_loop_never_hands_a_callee_the_store_it_reads() {
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.push("--native");
    }
    for mode in modes {
        let (out, err) = run(mode);
        assert_eq!(out, ANSWERS, "{mode}\n{err}");
        assert!(
            !err.contains("not freed") && !err.contains("leak"),
            "{mode} leaks\n{err}"
        );
    }
}
