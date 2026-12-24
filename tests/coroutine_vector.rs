// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-GenInline`, the vector clause — a generator that walks a vector it is handed, made
//! and walked by one `for`, runs as the loop over the vector: `for x in map(filter(v as
//! iterator<T>, p), f)` is the loop a programmer would write by hand, also where the cursor
//! was bound to a name first and where the loop's body appends to the vector, removes from
//! it or replaces it (`@FR-I-Position`, `@FR-I-Replace`).  And `@FR-I-Replace` for a cursor made in a loop's header: its source is
//! copied only where a write can replace it while the cursor lives.
//!
//! The cases run on the interpreter and `--native`, with the rule on and off: every run
//! answers the hand-computed staged answers and frees every store; the trace names exactly
//! the sites inlined and kept; and the emitted C holds the copies the cases call for and no
//! other.

use loft::file_access as fa;

const PROGRAM: &str = r#"
fn keep(x: integer) -> boolean { x % 3 == 0 }
fn dbl(x: integer) -> integer { x * 2 }

fn v_chain() -> integer {
  v = [for i in 0..10 { i }];
  total = 0;
  for x in map(filter(v as iterator<integer>, |x| { x % 3 == 0 }), |x| { x * 2 }) { total += x; }
  total
}
fn v_direct() -> integer {
  v = [1, 2, 3, 4];
  total = 0;
  for x in v as iterator<integer> { total = total * 10 + x; }
  total
}
fn v_named_fns() -> integer {
  v = [for i in 0..10 { i }];
  total = 0;
  for x in map(filter(v as iterator<integer>, keep), dbl) { total += x; }
  total
}
fn v_param(v: vector<integer>) -> integer {
  total = 0;
  for x in filter(v as iterator<integer>, |x| { x > 2 }) { total += x; }
  total
}
fn v_empty() -> integer {
  v: vector<integer> = [];
  total = 7;
  for x in map(v as iterator<integer>, |x| { x * 2 }) { total += x; }
  total
}
fn v_leaves_early() -> integer {
  v = [5, 6, 7, 8, 9];
  got = 0;
  for x in filter(v as iterator<integer>, |x| { x % 2 == 0 }) { if x > 6 { got = x; break; } }
  got
}
fn v_skips() -> integer {
  v = [1, 2, 3, 4, 5, 6];
  total = 0;
  for x in map(v as iterator<integer>, |x| { x * x }) { if x % 2 == 0 { continue; } total += x; }
  total
}
fn v_floats() -> float {
  v = [1.5, 2.5, 4.0];
  total = 0.0;
  for x in map(v as iterator<float>, |x| { x * 2.0 }) { total += x; }
  total
}
fn v_rev_walk() -> integer {
  v = [1, 2, 3];
  total = 0;
  for x in map(rev(v) as iterator<integer>, |x| { x + 0 }) { total = total * 10 + x; }
  total
}
fn v_twice() -> integer {
  v = [1, 2, 3];
  total = 0;
  for x in map(v as iterator<integer>, |x| { x * 2 }) { total += x; }
  for x in filter(v as iterator<integer>, |x| { x != 2 }) { total = total * 10 + x; }
  total
}
fn v_nested() -> integer {
  v = [1, 2];
  w = [10, 20, 30];
  total = 0;
  for x in map(v as iterator<integer>, |x| { x * 2 }) {
    for y in filter(w as iterator<integer>, |y| { y > 10 }) { total += x * y; }
  }
  total
}
fn v_into_vector() -> vector<integer> {
  v = [1, 2, 3, 4, 5];
  [for x in map(filter(v as iterator<integer>, |x| { x % 2 == 1 }), |x| { x * 10 }) { x }]
}
// Kept as a cursor: the body names the walked vector.
fn v_body_appends() -> integer {
  v = [1, 2, 3];
  total = 0;
  for x in map(v as iterator<integer>, |x| { x * 2 }) { if len(v) < 5 { v += [x]; } total += x; }
  total
}
fn v_body_reads_len() -> integer {
  v = [1, 2, 3];
  total = 0;
  for x in map(v as iterator<integer>, |x| { x * 2 }) { total += x * len(v); }
  total
}
// Replaced under the walk: the walk keeps the vector it started with (I-Replace).
fn v_body_replaces() -> integer {
  v = [1, 2, 3];
  total = 0;
  for x in map(v as iterator<integer>, |x| { x * 2 }) { v = [100]; total += x; }
  total * 1000 + v[0]
}
// A cursor somebody holds stays a cursor.
fn v_held() -> integer {
  v = [4, 5, 6];
  c = map(v as iterator<integer>, |x| { x * 2 });
  a = c#next;
  total = a!;
  for x in c { total = total * 100 + x; }
  total
}
fn v_keeps_index() -> integer {
  v = [7, 8, 9];
  total = 0;
  for x in v as iterator<integer[#index]> { total = total * 10 + x#index; }
  total
}

// A program's own generator over a vector parameter.
fn twos(v: vector<integer>) -> iterator<integer> { for e in v { yield e * 2; } }
fn v_own_gen() -> integer {
  v = [1, 2, 3];
  total = 0;
  #ends "v is not appended to"
  for x in twos(v) { total += x; }
  total
}
// I-Replace under a cursor made in a loop's header.
fn swap_in(v: &vector<integer>) { v = [7]; }
fn v_r_direct() -> integer {
  v = [1, 2, 3];
  total = 0;
  for x in v as iterator<integer> { v = [100]; total += x; }
  total * 1000 + v[0]
}
fn v_r_outer() -> integer {
  v = [1, 2, 3];
  total = 0;
  for k in 0..2 {
    for x in filter(v as iterator<integer>, |x| { x > 0 }) { total += x; }
    v = [k + 10];
  }
  total * 100 + v[0]
}
fn v_r_comprehension() -> integer {
  v = [1, 2, 3];
  w = [for x in v as iterator<integer> { v = [9]; x }];
  (w[0] * 100 + w[1] * 10 + w[2]) * 100 + len(w) * 10 + v[0]
}
fn v_r_callee() -> integer {
  v = [1, 2, 3];
  total = 0;
  for x in map(v as iterator<integer>, |x| { x + 0 }) { swap_in(v); total += x; }
  total * 10 + v[0]
}
fn v_r_after() -> integer {
  v = [1, 2, 3];
  total = 0;
  for x in filter(v as iterator<integer>, |x| { x != 2 }) { total += x; }
  v = [5];
  total * 10 + v[0]
}

// A field of a record: read where the generator read its parameter.
struct Shelf { items: vector<integer>, n: integer }
struct Room { shelf: Shelf }
fn same(v: vector<integer>) -> vector<integer> { [for x in v { x }] }
fn v_field(d: Shelf) -> integer {
  total = 0;
  for x in map(d.items as iterator<integer>, |x| { x * 2 }) { total += x; }
  total
}
fn v_field_local() -> integer {
  d = Shelf { items: [1, 2, 3, 4], n: 0 };
  total = 0;
  for x in map(filter(d.items as iterator<integer>, |x| { x % 2 == 0 }), |x| { x * 10 }) { total += x; }
  total
}
fn v_field_nested() -> integer {
  r = Room { shelf: Shelf { items: [4, 5, 6], n: 0 } };
  total = 0;
  for x in filter(r.shelf.items as iterator<integer>, |x| { x != 5 }) { total = total * 10 + x; }
  total
}
fn v_field_body_names() -> integer {
  d = Shelf { items: [1, 2, 3], n: 1 };
  total = 0;
  for x in map(d.items as iterator<integer>, |x| { x * 2 }) { total += x + d.n; }
  total
}
// A call's result is a value somebody must hold: its cursor stays a cursor.
fn v_call_result() -> integer {
  v = [1, 2, 3, 4];
  total = 0;
  for x in map(same(v) as iterator<integer>, |x| { x + 1 }) { total += x; }
  total
}

// What a loop's body does to the vector it walks, and a cursor bound to a name before its
// one loop: `total/turns/len(v)`, each computed by hand from `@FR-I-Position`.
fn v_m_append() -> text {
  v = [1, 2, 3, 4, 5];
  total = 0;
  n = 0;
  for x in map(v as iterator<integer>, |x| { x }) { total += x; n += 1; if len(v) < 7 { v += [x + 10]; } }
  "{total}/{n}/{len(v)}"
}
fn v_m_rm_before() -> text {
  v = [1, 2, 3, 4, 5];
  total = 0;
  n = 0;
  for x in map(v as iterator<integer>, |x| { x }) { total += x; n += 1; if x == 3 { v.remove(0); } }
  "{total}/{n}/{len(v)}"
}
fn v_m_rm_after() -> text {
  v = [1, 2, 3, 4, 5];
  total = 0;
  n = 0;
  for x in map(v as iterator<integer>, |x| { x }) { total += x; n += 1; if x == 2 { v.remove(-1); } }
  "{total}/{n}/{len(v)}"
}
fn v_m_rm_current() -> text {
  v = [1, 2, 3, 4, 5];
  total = 0;
  n = 0;
  for x in map(v as iterator<integer>, |x| { x }) { total += x; n += 1; if x == 3 { v.remove(2); } }
  "{total}/{n}/{len(v)}"
}
fn v_m_write_ahead() -> text {
  v = [1, 2, 3, 4, 5];
  total = 0;
  n = 0;
  for x in map(v as iterator<integer>, |x| { x }) { total += x; n += 1; if x == 1 { v[4] = 99; } }
  "{total}/{n}/{len(v)}"
}
fn v_m_replace() -> text {
  v = [1, 2, 3, 4, 5];
  total = 0;
  n = 0;
  for x in map(v as iterator<integer>, |x| { x }) { total += x; n += 1; if x == 2 { v = [7, 8]; } }
  "{total}/{n}/{len(v)}"
}
fn v_m_reads() -> text {
  v = [1, 2, 3, 4, 5];
  total = 0;
  n = 0;
  for x in map(v as iterator<integer>, |x| { x }) { total += x; n += 1; total += v[0] + len(v); }
  "{total}/{n}/{len(v)}"
}
fn v_m_rm_two() -> text {
  v = [1, 2, 3, 4, 5, 6];
  total = 0;
  n = 0;
  for x in map(v as iterator<integer>, |x| { x }) { total += x; n += 1; if x == 4 { v.remove(0); v.remove(0); } }
  "{total}/{n}/{len(v)}"
}
fn v_m_grow_rm() -> text {
  v = [1, 2, 3, 4];
  total = 0;
  n = 0;
  for x in map(v as iterator<integer>, |x| { x }) { total += x; n += 1; if x == 2 { v += [9]; v.remove(0); } }
  "{total}/{n}/{len(v)}"
}
fn v_m_append_many() -> text {
  v = [1];
  total = 0;
  n = 0;
  for x in map(v as iterator<integer>, |x| { x }) { total += x; n += 1; if len(v) < 3000 { v += [1]; } }
  "{total}/{n}/{len(v)}"
}
fn v_n_bound() -> text {
  v = [1, 2, 3, 4, 5];
  total = 0;
  n = 0;
  c = map(filter(v as iterator<integer>, |x| { x % 2 == 1 }), |x| { x * 10 });
  for x in c { total += x; n += 1; }
  "{total}/{n}/{len(v)}"
}
fn v_n_grown_between() -> text {
  v = [1, 2, 3];
  total = 0;
  n = 0;
  c = map(v as iterator<integer>, |x| { x * 10 });
  v += [4];
  for x in c { total += x; n += 1; }
  "{total}/{n}/{len(v)}"
}
fn v_n_replaced_between() -> text {
  v = [1, 2, 3];
  total = 0;
  n = 0;
  c = map(v as iterator<integer>, |x| { x * 10 });
  v = [7, 8];
  for x in c { total += x; n += 1; }
  "{total}/{n}/{len(v)}"
}
fn v_n_stepped_first() -> text {
  v = [1, 2, 3];
  total = 0;
  n = 0;
  c = map(v as iterator<integer>, |x| { x * 10 });
  first = c#next;
  for x in c { total += x; n += 1; }
  "{total}/{n}/{first}"
}
fn v_n_in_loop() -> text {
  v = [1, 2, 3];
  total = 0;
  n = 0;
  for k in 0..3 {
    c = map(v as iterator<integer>, |x| { x + 1 });
    for x in c { total += x * k; n += 1; }
  }
  "{total}/{n}/{len(v)}"
}
fn v_n_left_early() -> text {
  v = [1, 2, 3, 4];
  total = 0;
  n = 0;
  c = map(v as iterator<integer>, |x| { x * 10 });
  for x in c { if x > 20 { break; } total += x; n += 1; }
  "{total}/{n}/{len(v)}"
}

// `@FR-I-Replace` — a write reaches a cursor it follows in the text or shares a loop with: a
// cursor kept across the turns of a loop, a write in a loop that ended before the cursor was
// made, and a write under the walk in a loop around it.
fn v_r_turn_before() -> integer {
  v = [1, 2, 3];
  total = 0;
  c = v as iterator<integer>;
  for k in 0..3 {
    if k == 1 { v = [9, 9]; }
    if k == 0 { c = v as iterator<integer>; }
  }
  for x in c { total += x; }
  total * 10 + len(v)
}
fn v_r_earlier_loop() -> integer {
  v = [1, 2, 3];
  total = 0;
  for k in 0..2 { v = [k + 1, k + 2]; }
  for j in 0..2 { for x in map(v as iterator<integer>, |x| { x * 10 }) { total += x + j; } }
  total
}
fn v_r_same_loop_after() -> integer {
  v = [1, 2, 3];
  total = 0;
  for _k in 0..2 {
    for x in map(v as iterator<integer>, |x| { x * 10 }) { total += x; if x == 20 { v = [5]; } }
  }
  total * 10 + len(v)
}

// A field whose loop body appends to it, removes from it, replaces it or its record, reads
// it, and a field's cursor bound to a name: `total/turns/len(d.items)`, by hand.
fn v_fm_append() -> text {
  d = Shelf { items: [1, 2, 3], n: 0 };
  total = 0;
  n = 0;
  for x in map(d.items as iterator<integer>, |x| { x }) { total += x; n += 1; if len(d.items) < 5 { d.items += [x + 10]; } }
  "{total}/{n}/{len(d.items)}"
}
fn v_fm_append_many() -> text {
  d = Shelf { items: [1], n: 0 };
  total = 0;
  n = 0;
  for x in map(d.items as iterator<integer>, |x| { x }) { total += x; n += 1; if len(d.items) < 3000 { d.items += [1]; } }
  "{total}/{n}/{len(d.items)}"
}
fn v_fm_remove() -> text {
  d = Shelf { items: [1, 2, 3, 4, 5], n: 0 };
  total = 0;
  n = 0;
  for x in map(d.items as iterator<integer>, |x| { x }) { total += x; n += 1; if x == 3 { d.items.remove(0); } }
  "{total}/{n}/{len(d.items)}"
}
fn v_fm_replace() -> text {
  d = Shelf { items: [1, 2, 3], n: 0 };
  total = 0;
  n = 0;
  for x in map(d.items as iterator<integer>, |x| { x }) { total += x; n += 1; if x == 2 { d.items = [7, 8]; } }
  "{total}/{n}/{len(d.items)}"
}
fn v_fm_record_replaced() -> text {
  d = Shelf { items: [1, 2, 3], n: 0 };
  total = 0;
  n = 0;
  for x in map(d.items as iterator<integer>, |x| { x }) { total += x; n += 1; if x == 2 { d = Shelf { items: [7], n: 0 }; } }
  "{total}/{n}/{len(d.items)}"
}
fn v_fm_reads() -> text {
  d = Shelf { items: [1, 2, 3], n: 4 };
  total = 0;
  n = 0;
  for x in map(d.items as iterator<integer>, |x| { x }) { total += x + d.n + d.items[0]; n += 1; }
  "{total}/{n}/{len(d.items)}"
}
fn v_fm_named() -> text {
  d = Shelf { items: [1, 2, 3], n: 4 };
  total = 0;
  n = 0;
  c = map(d.items as iterator<integer>, |x| { x * 2 });
  d.items += [4];
  for x in c { total += x; n += 1; }
  "{total}/{n}/{len(d.items)}"
}

fn main() {
  println("v_chain {v_chain()}");
  println("v_direct {v_direct()}");
  println("v_named_fns {v_named_fns()}");
  println("v_param {v_param([1, 2, 3, 4, 5])}");
  println("v_empty {v_empty()}");
  println("v_leaves_early {v_leaves_early()}");
  println("v_skips {v_skips()}");
  println("v_floats {v_floats()}");
  println("v_rev_walk {v_rev_walk()}");
  println("v_twice {v_twice()}");
  println("v_nested {v_nested()}");
  println("v_into_vector {v_into_vector()}");
  println("v_body_appends {v_body_appends()}");
  println("v_body_reads_len {v_body_reads_len()}");
  println("v_body_replaces {v_body_replaces()}");
  println("v_held {v_held()}");
  println("v_keeps_index {v_keeps_index()}");
  println("v_own_gen {v_own_gen()}");
  println("v_r_direct {v_r_direct()}");
  println("v_r_outer {v_r_outer()}");
  println("v_r_comprehension {v_r_comprehension()}");
  println("v_r_callee {v_r_callee()}");
  println("v_r_after {v_r_after()}");
  println("v_field {v_field(Shelf { items: [1, 2, 3], n: 0 })}");
  println("v_field_local {v_field_local()}");
  println("v_field_nested {v_field_nested()}");
  println("v_field_body_names {v_field_body_names()}");
  println("v_call_result {v_call_result()}");
  println("v_m_append {v_m_append()}");
  println("v_m_rm_before {v_m_rm_before()}");
  println("v_m_rm_after {v_m_rm_after()}");
  println("v_m_rm_current {v_m_rm_current()}");
  println("v_m_write_ahead {v_m_write_ahead()}");
  println("v_m_replace {v_m_replace()}");
  println("v_m_reads {v_m_reads()}");
  println("v_m_rm_two {v_m_rm_two()}");
  println("v_m_grow_rm {v_m_grow_rm()}");
  println("v_m_append_many {v_m_append_many()}");
  println("v_n_bound {v_n_bound()}");
  println("v_n_grown_between {v_n_grown_between()}");
  println("v_n_replaced_between {v_n_replaced_between()}");
  println("v_n_stepped_first {v_n_stepped_first()}");
  println("v_n_in_loop {v_n_in_loop()}");
  println("v_n_left_early {v_n_left_early()}");
  println("v_r_turn_before {v_r_turn_before()}");
  println("v_r_earlier_loop {v_r_earlier_loop()}");
  println("v_r_same_loop_after {v_r_same_loop_after()}");
  println("v_fm_append {v_fm_append()}");
  println("v_fm_append_many {v_fm_append_many()}");
  println("v_fm_remove {v_fm_remove()}");
  println("v_fm_replace {v_fm_replace()}");
  println("v_fm_record_replaced {v_fm_record_replaced()}");
  println("v_fm_reads {v_fm_reads()}");
  println("v_fm_named {v_fm_named()}");
}
"#;

/// Each answer computed by hand from the program text.
const STAGED: &str = "v_chain 36\n\
v_direct 1234\n\
v_named_fns 36\n\
v_param 12\n\
v_empty 7\n\
v_leaves_early 8\n\
v_skips 35\n\
v_floats 16\n\
v_rev_walk 321\n\
v_twice 1213\n\
v_nested 300\n\
v_into_vector [10,30,50]\n\
v_body_appends 24\n\
v_body_reads_len 36\n\
v_body_replaces 12100\n\
v_held 81012\n\
v_keeps_index 12\n\
v_own_gen 12\n\
v_r_direct 6100\n\
v_r_outer 1611\n\
v_r_comprehension 12339\n\
v_r_callee 67\n\
v_r_after 45\n\
v_field 12\n\
v_field_local 60\n\
v_field_nested 46\n\
v_field_body_names 15\n\
v_call_result 14\n\
v_m_append 38/7/7\n\
v_m_rm_before 15/5/4\n\
v_m_rm_after 10/4/4\n\
v_m_rm_current 15/5/4\n\
v_m_write_ahead 109/5/5\n\
v_m_replace 15/5/2\n\
v_m_reads 45/5/5\n\
v_m_rm_two 21/6/4\n\
v_m_grow_rm 19/5/4\n\
v_m_append_many 3000/3000/3000\n\
v_n_bound 90/3/5\n\
v_n_grown_between 100/4/4\n\
v_n_replaced_between 60/3/2\n\
v_n_stepped_first 50/2/10\n\
v_n_in_loop 27/9/3\n\
v_n_left_early 30/2/4\n\
v_r_turn_before 62\n\
v_r_earlier_loop 102\n\
v_r_same_loop_after 1101\n\
v_fm_append 29/5/5\n\
v_fm_append_many 3000/3000/3000\n\
v_fm_remove 15/5/4\n\
v_fm_replace 6/3/2\n\
v_fm_record_replaced 6/3/1\n\
v_fm_reads 21/3/3\n\
v_fm_named 20/4/4\n";

/// The rule's verdict per site, sorted.
const VERDICTS: &[&str] = &[
    "n_v_body_appends i_15integer#integer_t_8iterator_map inlined",
    "n_v_body_reads_len i_15integer#integer_t_8iterator_map inlined",
    "n_v_body_replaces i_15integer#integer_t_8iterator_map inlined",
    "n_v_call_result i_15integer#integer_t_8iterator_map inlined",
    "n_v_chain i_15integer#integer_t_8iterator_map inlined",
    "n_v_direct i_7integer_n___cursor_vector inlined",
    "n_v_empty i_15integer#integer_t_8iterator_map inlined",
    "n_v_field i_15integer#integer_t_8iterator_map inlined",
    "n_v_field_body_names i_15integer#integer_t_8iterator_map inlined",
    "n_v_field_local i_15integer#integer_t_8iterator_map inlined",
    "n_v_field_nested i_7integer_t_8iterator_filter inlined",
    "n_v_floats i_11float#float_t_8iterator_map inlined",
    "n_v_fm_append i_15integer#integer_t_8iterator_map inlined",
    "n_v_fm_append_many i_15integer#integer_t_8iterator_map inlined",
    "n_v_fm_named i_15integer#integer_t_8iterator_map inlined",
    "n_v_fm_reads i_15integer#integer_t_8iterator_map inlined",
    "n_v_fm_record_replaced i_15integer#integer_t_8iterator_map inlined",
    "n_v_fm_remove i_15integer#integer_t_8iterator_map inlined",
    "n_v_fm_replace i_15integer#integer_t_8iterator_map inlined",
    "n_v_held i_15integer#integer_t_8iterator_map kept: the generator is named beyond its one loop",
    "n_v_into_vector i_15integer#integer_t_8iterator_map inlined",
    "n_v_keeps_index i_7integer_n___cursor_vector kept: the generator is named beyond its one loop",
    "n_v_leaves_early i_7integer_t_8iterator_filter inlined",
    "n_v_m_append i_15integer#integer_t_8iterator_map inlined",
    "n_v_m_append_many i_15integer#integer_t_8iterator_map inlined",
    "n_v_m_grow_rm i_15integer#integer_t_8iterator_map inlined",
    "n_v_m_reads i_15integer#integer_t_8iterator_map inlined",
    "n_v_m_replace i_15integer#integer_t_8iterator_map inlined",
    "n_v_m_rm_after i_15integer#integer_t_8iterator_map inlined",
    "n_v_m_rm_before i_15integer#integer_t_8iterator_map inlined",
    "n_v_m_rm_current i_15integer#integer_t_8iterator_map inlined",
    "n_v_m_rm_two i_15integer#integer_t_8iterator_map inlined",
    "n_v_m_write_ahead i_15integer#integer_t_8iterator_map inlined",
    "n_v_n_bound i_15integer#integer_t_8iterator_map inlined",
    "n_v_n_grown_between i_15integer#integer_t_8iterator_map inlined",
    "n_v_n_in_loop i_15integer#integer_t_8iterator_map inlined",
    "n_v_n_left_early i_15integer#integer_t_8iterator_map inlined",
    "n_v_n_replaced_between i_15integer#integer_t_8iterator_map inlined",
    "n_v_n_stepped_first i_15integer#integer_t_8iterator_map kept: the generator is named beyond its one loop",
    "n_v_named_fns i_15integer#integer_t_8iterator_map inlined",
    "n_v_nested i_15integer#integer_t_8iterator_map inlined",
    "n_v_nested i_7integer_t_8iterator_filter inlined",
    "n_v_own_gen n_twos inlined",
    "n_v_param i_7integer_t_8iterator_filter inlined",
    "n_v_r_after i_7integer_t_8iterator_filter inlined",
    "n_v_r_callee i_15integer#integer_t_8iterator_map inlined",
    "n_v_r_comprehension i_7integer_n___cursor_vector inlined",
    "n_v_r_direct i_7integer_n___cursor_vector inlined",
    "n_v_r_earlier_loop i_15integer#integer_t_8iterator_map inlined",
    "n_v_r_outer i_7integer_t_8iterator_filter inlined",
    "n_v_r_same_loop_after i_15integer#integer_t_8iterator_map inlined",
    "n_v_r_turn_before i_7integer_n___cursor_vector kept: the generator is named beyond its one loop",
    "n_v_rev_walk i_15integer#integer_t_8iterator_map inlined",
    "n_v_skips i_15integer#integer_t_8iterator_map inlined",
    "n_v_twice i_15integer#integer_t_8iterator_map inlined",
    "n_v_twice i_7integer_t_8iterator_filter inlined",
];

/// The copies of the cells whose source a write can replace while the cursor lives: a write
/// in the body (`v_body_replaces`, `v_m_replace`, `v_fm_replace`, `v_fm_record_replaced`,
/// `v_r_direct`, `v_r_comprehension`, `v_r_same_loop_after`), through a callee (`v_r_callee`), after the cursor was made
/// (`v_r_after`, `v_n_replaced_between`), and in a loop the cursor shares (`v_r_outer`, and
/// `v_r_turn_before` with four).  Every other cell reads its vector where it lies: a write
/// before the loops around the cursor (`v_nested`, `v_n_in_loop`, `v_r_earlier_loop`) is none.
const COPIES: usize = 15;

fn file(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_gen_vector_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let file = dir.join(format!("gen_vector_{tag}.loft"));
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
                !err.contains("not freed") && !err.contains("leak"),
                "{mode} (rule off: {off}) leaks\n{err}"
            );
        }
    }
}

#[test]
fn the_rule_inlines_exactly_the_walks_it_admits() {
    let (_, err) = run("--interpret", false, true);
    let mut seen: Vec<&str> = err
        .lines()
        .filter_map(|l| l.strip_prefix("gen-inline: "))
        .collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen, VERDICTS.to_vec(), "the trace:\n{err}");
}

/// The copies of a walked vector, and the registered walks, in the C emitted for the program.
fn emitted(tag: &str, reach_off: bool) -> (usize, usize) {
    let src = file(tag);
    let c = fa::with_extension(&src, "c");
    let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    cmd.arg("--native-emit")
        .arg(&c)
        .arg(&src)
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_NO_CACHE", "1");
    if reach_off {
        cmd.env("LOFT_NO_WALK_LOOP_REACH", "1");
    }
    let out = cmd.output().expect("run loft");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = fa::read_to_string(&c).expect("the emitted C");
    let copies = text
        .lines()
        .filter(|l| l.contains("__walk_cp_") && l.contains("= loft_field(cx"))
        .count();
    let registered = text
        .lines()
        .filter(|l| l.contains("loft_walk_begin(cx"))
        .count();
    (copies, registered)
}

#[test]
fn a_vector_is_copied_only_where_a_write_can_replace_it() {
    if !loft::platform::c_runtime_posix_host() {
        return;
    }
    let (copies, registered) = emitted("emit", false);
    assert_eq!(copies, COPIES, "copies of a walked vector in the emitted C");
    // The vector cursor's own walk, in the form that notes and the form that does not
    // (`@FR-R-CursorPlain`), for the cells that keep it, and the five loops whose body
    // appends to the vector they walk.
    assert_eq!(registered, 7, "registered walks in the emitted C");
    // With every write counted against a cursor made in a loop, a loop's header included,
    // the cells whose vector was assigned before that loop copy it too.
    let (copies, _) = emitted("emit_off", true);
    assert!(
        copies > COPIES + 20,
        "the switch brings the copies back: {copies}"
    );
}
