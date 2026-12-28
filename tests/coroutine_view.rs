// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-GenInline`, the view clause — a lazy chain over a vector of RECORDS or of TEXTS,
//! made and walked by one `for`, runs as the loop over the vector, and its element variable
//! is the item where the vector holds it: the copy `@FR-G-Own` has a `yield` place is not
//! made where no program can tell (`@FR-B-View`, `@FR-R-CopyView`).  A loop that writes its
//! item, keeps it, hands it on, or whose turn can write a record of its type keeps the copy,
//! and with it the generator.  Copying the item out is a read, and a write into a store of
//! another owner of the frame is no write of the walked vector: a chain COLLECTED into a
//! vector (`k = v.filter(p)`) reads each element in place and copies it once — and so does
//! one that is a function's result (`fn odd(v: vector<P>) -> vector<P> { v.filter(p) }`):
//! the buffer a caller hands for a vector result is never a store an argument reaches
//! (`@FR-O-Buffer`).  A text the chain builds (`v.map(|r| { r.name })`) is bound at the
//! `yield`, as a number is.
//!
//! The cases run on the interpreter and `--native`, with the rule on and off: every run
//! answers the hand-computed answers the copy gives and frees every store, and the trace
//! names exactly the sites read in place and the sites that keep their copy.

use loft::file_access as fa;

const PROGRAM: &str = r#"
struct P { a: integer, b: integer }
struct D { items: vector<P> }
struct Q { name: text, n: integer }
struct W { p: P, k: integer }
struct V { xs: vector<integer> }

fn mk() -> vector<P> { [for i in 1..6 { P { a: i, b: i * 10 } }] }
fn sum_b(ps: vector<P>) -> integer { t = 0; for p in ps { t += p.b; } t }
fn val(p: P) -> integer { p.a * p.b }
fn bump(p: P) { p.b += 1; }
fn odd_mark(p: P) -> boolean { p.b += 1; p.a % 2 == 1 }
fn same(p: P) -> P { p }
fn zero(v: vector<P>) { v[0].b = 0; }
fn tot(self: P) -> integer { self.a + self.b }
fn first_big(ps: vector<P>) -> P { for r in ps as iterator<P> { if r.b > 25 { return r; } } P { a: 0, b: 0 } }
fn const_sum(ps: const vector<P>) -> integer { t = 0; for r in ps as iterator<P> { t += r.b; } t }
fn ab(ps: vector<P>) -> iterator<integer> { for r in ps as iterator<P> { yield r.a; yield r.b; } }

fn r01_read() -> text { ps = mk(); t = 0; for r in ps as iterator<P> { t += r.b; } "{t}" }
fn r02_filter() -> text { ps = mk(); t = 0; for r in filter(ps as iterator<P>, |p| { p.a % 2 == 1 }) { t += r.b; } "{t}" }
fn r03_write_item() -> text { ps = mk(); t = 0; for r in ps as iterator<P> { r.b = 0; t += r.b; } "{t}/{sum_b(ps)}" }
fn r04_write_elem() -> text { ps = mk(); t = 0; i = 0; for r in ps as iterator<P> { ps[i].b = 7; t += r.b; i += 1; } "{t}/{sum_b(ps)}" }
fn r05_append() -> text { ps = mk(); t = 0; for r in ps as iterator<P> { if r.a == 1 { ps += [P { a: 6, b: 60 }]; } t += r.b; } "{t}/{len(ps)}" }
fn r06_keep() -> text { ps = mk(); keep: vector<P> = []; for r in ps as iterator<P> { keep += [r]; } ps[0].b = 99; "{sum_b(keep)}/{sum_b(ps)}" }
fn r07_bind() -> text { ps = mk(); t = 0; for r in ps as iterator<P> { q = r; q.b += 1; t += q.b + r.b; } "{t}/{sum_b(ps)}" }
fn r08_fn_writes() -> text { ps = mk(); t = 0; for r in ps as iterator<P> { bump(r); t += r.b; } "{t}/{sum_b(ps)}" }
fn r09_fn_reads() -> text { ps = mk(); t = 0; for r in ps as iterator<P> { t += val(r); } "{t}" }
fn r10_pred_writes() -> text { ps = mk(); t = 0; g = odd_mark; for r in filter(ps as iterator<P>, g) { t += r.b; } "{t}/{sum_b(ps)}" }
fn r11_break() -> text { ps = mk(); t = 0; for r in filter(ps as iterator<P>, |p| { p.a % 2 == 1 }) { if r.a >= 3 { break; } t += r.b; } "{t}" }
fn r12_empty() -> text { ps: vector<P> = []; t = 0; for r in filter(ps as iterator<P>, |p| { p.a % 2 == 1 }) { t += r.b; } "{t}" }
fn r13_field() -> text { d = D { items: mk() }; t = 0; for r in d.items as iterator<P> { t += r.b; } "{t}" }
fn r14_named() -> text { ps = mk(); t = 0; c = ps as iterator<P>; for r in c { t += r.b; } "{t}" }
fn r15_text_field() -> text { qs = [for i in 1..4 { Q { name: "n{i * 100}", n: i } }]; t = 0; for q in qs as iterator<Q> { t += len(q.name) + q.n; } "{t}" }
fn r16_nested() -> text { ws = [for i in 1..4 { W { p: P { a: i, b: i * 10 }, k: i * 100 } }]; t = 0; for w in ws as iterator<W> { t += w.p.b + w.k; } "{t}" }
fn r17_return() -> text { ps = mk(); r = first_big(ps); ps[2].b = 0; "{r.b}/{sum_b(ps)}" }
fn r19_map_rec() -> text { ps = mk(); t = 0; for r in map(ps as iterator<P>, |p| { P { a: p.a, b: p.b * 2 } }) { t += r.b; } "{t}" }
fn r20_map_num() -> text { ps = mk(); t = 0; for n in map(ps as iterator<P>, |p| { p.b + 1 }) { t += n; } "{t}" }
fn r21_yield_between() -> text { ps = mk(); t = 0; i = 0;
  #ends "the vector's end"
  for x in ab(ps) { ps[i / 2].b = 1000; t += x; i += 1; } "{t}" }
fn r23_format() -> text { ps = mk(); s = ""; for r in ps as iterator<P> { s += "{r.a}:{r.b} "; } s }
fn r24_format_whole() -> text { ps = mk(); s = ""; for r in filter(ps as iterator<P>, |p| { p.a == 2 }) { s += "{r}"; } s }
fn r25_method() -> text { ps = mk(); t = 0; for r in ps as iterator<P> { t += r.tot(); } "{t}" }
fn r26_other_vec() -> text { ps = mk(); other: vector<P> = []; t = 0; for r in ps as iterator<P> { other += [P { a: r.a, b: r.b }]; t += r.b; } "{t}/{sum_b(other)}" }
fn r27_unrelated() -> text { ps = mk(); ns: vector<integer> = []; for r in ps as iterator<P> { ns += [r.b]; } t = 0; for n in ns { t += n; } "{t}" }
fn r28_const() -> text { ps = mk(); "{const_sum(ps)}" }
fn r29_item_vec() -> text { vs = [for i in 1..4 { V { xs: [i, i * 2] } }]; t = 0; for v in vs as iterator<V> { for x in v.xs { t += x; } } "{t}" }
fn r30_nested_walks() -> text { ps = mk(); t = 0; for r in ps as iterator<P> { for q in ps as iterator<P> { t += r.a * q.b; } } "{t}" }
fn r32_rev() -> text { ps = mk(); s = ""; for r in (rev(ps) as iterator<P>) { s += "{r.a} "; } s }
fn r34_field_write() -> text { d = D { items: mk() }; t = 0; for r in d.items as iterator<P> { d.items[0].b = 5; t += r.b; } "{t}/{sum_b(d.items)}" }
fn r35_fn_on_vec() -> text { ps = mk(); t = 0; for r in ps as iterator<P> { zero(ps); t += r.b; } "{t}/{sum_b(ps)}" }
fn r36_fn_returns() -> text { ps = mk(); t = 0; for r in ps as iterator<P> { q = same(r); t += q.b; } "{t}" }
fn r37_two_filters() -> text { ps = mk(); t = 0; for r in filter(filter(ps as iterator<P>, |p| { p.a > 1 }), |p| { p.b < 50 }) { t += r.b; } "{t}" }
fn r38_filter_map() -> text { ps = mk(); t = 0; for n in map(filter(ps as iterator<P>, |p| { p.a > 3 }), |p| { p.a * p.b }) { t += n; } "{t}" }
fn mkq() -> vector<Q> { [for i in 1..4 { Q { name: "q{i}", n: i } }] }
fn qname(q: Q) -> text { q.name }
fn odd_ps(ps: vector<P>) -> vector<P> { ps.filter(|p| { p.a % 2 == 1 }) }
fn r40_collect() -> text { ps = mk(); k = ps.filter(|p| { p.a % 2 == 1 }); ps[0].b = 99; "{len(k)}/{sum_b(k)}/{sum_b(ps)}" }
fn r41_collect_write() -> text { ps = mk(); k = ps.filter(|p| { p.a % 2 == 1 }); k[0].b = 7; "{sum_b(k)}/{sum_b(ps)}" }
fn r42_collect_ret() -> text { ps = mk(); k = odd_ps(ps); ps[0].b = 99; "{sum_b(k)}/{sum_b(ps)}" }
fn r43_collect_self() -> text { ps = mk(); ps += ps.filter(|p| { p.a > 3 }); "{len(ps)}/{sum_b(ps)}" }
fn r44_field_collect() -> text { d = D { items: mk() }; k = d.items.filter(|p| { p.b > 20 }); d.items[4].b = 0; "{sum_b(k)}/{sum_b(d.items)}" }
fn r45_map_text() -> text { qs = mkq(); names = qs.map(|q| { q.name }); qs[0].name = "zz"; "{commas(names)}/{qs[0].name}" }
fn r46_map_named() -> text { qs = mkq(); out = ""; for s in qs.map(qname) { out += s; } out }
fn r47_filter_map_text() -> text { qs = mkq(); names = qs.filter(|q| { q.n != 2 }).map(|q| { q.name + "!" }); commas(names) }
fn r48_turn_writes() -> text { ps = mk(); t = 0; for r in ps.filter(|p| { p.a > 1 }) { ps[0].b += 1; t += r.b; } "{t}/{ps[0].b}" }
fn app(dst: vector<P>, src: vector<P>) { for r in src as iterator<P> { if len(dst) < 8 { dst += [r]; } } }
fn r50_alias_params() -> text { ps = mk(); app(ps, ps); "{len(ps)}/{sum_b(ps)}" }
fn big_ps(ps: vector<P>) -> vector<P> { ps.filter(|p| { p.a > 1 }) }
fn fwd_ps(ps: vector<P>) -> vector<P> { odd_ps(ps) }
fn own_odd() -> vector<P> { ps = mk(); ps.filter(|p| { p.a % 2 == 1 }) }
fn pick_ps(ps: vector<P>, qs: vector<P>) -> vector<P> { if len(qs) > 3 { ps.filter(|p| { p.a % 2 == 1 }) } else { qs } }
fn names_of(qs: vector<Q>) -> vector<text> { qs.map(|q| { q.name }) }
fn long_ws(ws: vector<text>) -> vector<text> { ws.filter(|w| { len(w) > 2 }) }
fn r51_ret_loop() -> text { ps = mk(); for _i in 0..3 { ps = big_ps(ps); } "{len(ps)}/{sum_b(ps)}" }
fn r52_ret_branch() -> text { ps = mk(); for i in 0..3 { ps = if i < 2 { odd_ps(ps) } else { ps }; } "{len(ps)}/{sum_b(ps)}" }
fn r53_ret_append() -> text { ps = mk(); ps += odd_ps(ps); "{len(ps)}/{sum_b(ps)}" }
fn r54_ret_field() -> text { d = D { items: mk() }; d.items = odd_ps(d.items); "{len(d.items)}/{sum_b(d.items)}" }
fn r55_ret_nested() -> text { ps = mk(); k = big_ps(odd_ps(ps)); ps[2].b = 0; "{len(k)}/{sum_b(k)}/{sum_b(ps)}" }
fn r56_ret_two_args() -> text { ps = mk(); k = pick_ps(ps, ps); ps[0].b = 99; "{sum_b(k)}/{sum_b(ps)}" }
fn r57_ret_write() -> text { ps = mk(); k = odd_ps(ps); k[0].b = 7; "{sum_b(k)}/{sum_b(ps)}" }
fn r58_ret_forward() -> text { k = fwd_ps(mk()); "{len(k)}/{sum_b(k)}" }
fn r59_ret_own() -> text { k = own_odd(); "{len(k)}/{sum_b(k)}" }
fn r60_ret_map_text() -> text { qs = mkq(); k = names_of(qs); qs[0].name = "zz"; "{commas(k)}/{qs[0].name}" }
fn t23_ret_filter() -> text { ws = mkt(); for _i in 0..2 { ws = long_ws(ws); } k = long_ws(ws); ws[0] = "x"; "{commas(k)}/{commas(ws)}" }
fn r49_same_store() -> text { d = D { items: mk() }; d.items = d.items.filter(|p| { p.a < 3 }); "{len(d.items)}/{sum_b(d.items)}" }

fn mkt() -> vector<text> { ["a", "bb", "ccc", "dddd", "eeeee"] }
fn lens(ws: vector<text>) -> integer { t = 0; for w in ws { t += len(w); } t }
fn dbl(s: text) -> integer { len(s) * 2 }
fn first_long(ws: vector<text>) -> text { for w in ws as iterator<text> { if len(w) > 2 { return w; } } "" }
fn twice(ws: vector<text>) -> iterator<integer> { for w in ws as iterator<text> { yield len(w); yield len(w); } }
fn commas(ws: vector<text>) -> text { s = ""; for w in ws { if len(s) > 0 { s += ","; } s += w; } s }

fn t01_read() -> text { ws = mkt(); t = 0; for w in ws as iterator<text> { t += len(w); } "{t}" }
fn t02_filter() -> text { ws = mkt(); t = 0; for w in filter(ws as iterator<text>, |w| { len(w) > 2 }) { t += len(w); } "{t}" }
fn t03_write_item() -> text { ws = mkt(); t = 0; for w in ws as iterator<text> { w += "!"; t += len(w); } "{t}/{lens(ws)}" }
fn t04_write_elem() -> text { ws = mkt(); t = 0; i = 0; for w in ws as iterator<text> { ws[i] = "zzzzzzzz"; t += len(w); i += 1; } "{t}/{lens(ws)}" }
fn t05_keep() -> text { ws = mkt(); keep: vector<text> = []; for w in ws as iterator<text> { keep += [w]; } ws[0] = "changed"; commas(keep) }
fn t06_bind() -> text { ws = mkt(); t = 0; for w in ws as iterator<text> { s = w; s += "x"; t += len(s); } "{t}" }
fn t07_concat() -> text { ws = mkt(); out = ""; for w in ws as iterator<text> { out += w; } out }
fn t08_break() -> text { ws = mkt(); t = 0; for w in filter(ws as iterator<text>, |w| { len(w) > 1 }) { if len(w) > 3 { break; } t += len(w); } "{t}" }
fn t09_empty() -> text { ws: vector<text> = []; t = 0; for w in filter(ws as iterator<text>, |w| { len(w) > 1 }) { t += len(w); } "{t}" }
fn t10_fn_reads() -> text { ws = mkt(); t = 0; for w in ws as iterator<text> { t += dbl(w); } "{t}" }
fn t11_append() -> text { ws = mkt(); t = 0; for w in ws as iterator<text> { if w == "a" { ws += ["ffffff"]; } t += len(w); } "{t}/{len(ws)}" }
fn t12_map_num() -> text { ws = mkt(); t = 0; for n in map(ws as iterator<text>, |w| { len(w) }) { t += n; } "{t}" }
fn t13_map_text() -> text { ws = mkt(); out = ""; for u in map(ws as iterator<text>, |w| { w + "!" }) { out += u; } out }
fn t14_yield_between() -> text { ws = mkt(); t = 0; i = 0;
  #ends "the vector's end"
  for x in twice(ws) { ws[i / 2] = "zzzzzzzzzz"; t += x; i += 1; } "{t}" }
fn t15_pred() -> text { ws = mkt(); t = 0; for w in filter(ws as iterator<text>, |w| { w.starts_with("d") || len(w) == 1 }) { t += len(w); } "{t}" }
fn t17_return() -> text { ws = mkt(); r = first_long(ws); ws[2] = "x"; "{r}/{lens(ws)}" }
fn t18_field() -> text { ws = mkt(); s = ""; for w in filter(ws as iterator<text>, |w| { len(w) % 2 == 1 }) { s += "{w}-"; } s }
fn t19_two_filters() -> text { ws = mkt(); t = 0; for w in filter(filter(ws as iterator<text>, |w| { len(w) > 1 }), |w| { len(w) < 5 }) { t += len(w); } "{t}" }
fn t20_chars() -> text { ws = mkt(); t = 0; for w in ws as iterator<text> { for c in w { if c == 'c' { t += 1; } } } "{t}" }
fn t21_filter_collect() -> text { ws = mkt(); k = ws.filter(|w| { len(w) > 2 }); ws[2] = "x"; "{commas(k)}/{lens(ws)}" }
fn t22_map_collect() -> text { ws = mkt(); k = ws.map(|w| { w + "!" }).filter(|w| { len(w) < 5 }); commas(k) }

fn main() {
  println("r01_read {r01_read()}");
  println("r02_filter {r02_filter()}");
  println("r03_write_item {r03_write_item()}");
  println("r04_write_elem {r04_write_elem()}");
  println("r05_append {r05_append()}");
  println("r06_keep {r06_keep()}");
  println("r07_bind {r07_bind()}");
  println("r08_fn_writes {r08_fn_writes()}");
  println("r09_fn_reads {r09_fn_reads()}");
  println("r10_pred_writes {r10_pred_writes()}");
  println("r11_break {r11_break()}");
  println("r12_empty {r12_empty()}");
  println("r13_field {r13_field()}");
  println("r14_named {r14_named()}");
  println("r15_text_field {r15_text_field()}");
  println("r16_nested {r16_nested()}");
  println("r17_return {r17_return()}");
  println("r19_map_rec {r19_map_rec()}");
  println("r20_map_num {r20_map_num()}");
  println("r21_yield_between {r21_yield_between()}");
  println("r23_format {r23_format()}");
  println("r24_format_whole {r24_format_whole()}");
  println("r25_method {r25_method()}");
  println("r26_other_vec {r26_other_vec()}");
  println("r27_unrelated {r27_unrelated()}");
  println("r28_const {r28_const()}");
  println("r29_item_vec {r29_item_vec()}");
  println("r30_nested_walks {r30_nested_walks()}");
  println("r32_rev {r32_rev()}");
  println("r34_field_write {r34_field_write()}");
  println("r35_fn_on_vec {r35_fn_on_vec()}");
  println("r36_fn_returns {r36_fn_returns()}");
  println("r37_two_filters {r37_two_filters()}");
  println("r38_filter_map {r38_filter_map()}");
  println("r40_collect {r40_collect()}");
  println("r41_collect_write {r41_collect_write()}");
  println("r42_collect_ret {r42_collect_ret()}");
  println("r43_collect_self {r43_collect_self()}");
  println("r44_field_collect {r44_field_collect()}");
  println("r45_map_text {r45_map_text()}");
  println("r46_map_named {r46_map_named()}");
  println("r47_filter_map_text {r47_filter_map_text()}");
  println("r48_turn_writes {r48_turn_writes()}");
  println("r49_same_store {r49_same_store()}");
  println("r50_alias_params {r50_alias_params()}");
  println("r51_ret_loop {r51_ret_loop()}");
  println("r52_ret_branch {r52_ret_branch()}");
  println("r53_ret_append {r53_ret_append()}");
  println("r54_ret_field {r54_ret_field()}");
  println("r55_ret_nested {r55_ret_nested()}");
  println("r56_ret_two_args {r56_ret_two_args()}");
  println("r57_ret_write {r57_ret_write()}");
  println("r58_ret_forward {r58_ret_forward()}");
  println("r59_ret_own {r59_ret_own()}");
  println("r60_ret_map_text {r60_ret_map_text()}");
println("t01_read {t01_read()}");
  println("t02_filter {t02_filter()}");
  println("t03_write_item {t03_write_item()}");
  println("t04_write_elem {t04_write_elem()}");
  println("t05_keep {t05_keep()}");
  println("t06_bind {t06_bind()}");
  println("t07_concat {t07_concat()}");
  println("t08_break {t08_break()}");
  println("t09_empty {t09_empty()}");
  println("t10_fn_reads {t10_fn_reads()}");
  println("t11_append {t11_append()}");
  println("t12_map_num {t12_map_num()}");
  println("t13_map_text {t13_map_text()}");
  println("t14_yield_between {t14_yield_between()}");
  println("t15_pred {t15_pred()}");
  println("t17_return {t17_return()}");
  println("t18_field {t18_field()}");
  println("t19_two_filters {t19_two_filters()}");
  println("t20_chars {t20_chars()}");
  println("t21_filter_collect {t21_filter_collect()}");
  println("t22_map_collect {t22_map_collect()}");
  println("t23_ret_filter {t23_ret_filter()}");
}
"#;

/// Each answer computed by hand from the program text, as a copy of every item gives it.
const COPIED: &str = "r01_read 150\n\
r02_filter 90\n\
r03_write_item 0/150\n\
r04_write_elem 150/35\n\
r05_append 210/6\n\
r06_keep 150/239\n\
r07_bind 305/150\n\
r08_fn_writes 155/150\n\
r09_fn_reads 550\n\
r10_pred_writes 93/150\n\
r11_break 10\n\
r12_empty 0\n\
r13_field 150\n\
r14_named 150\n\
r15_text_field 18\n\
r16_nested 660\n\
r17_return 30/120\n\
r19_map_rec 300\n\
r20_map_num 155\n\
r21_yield_between 165\n\
r23_format 1:10 2:20 3:30 4:40 5:50 \n\
r24_format_whole {a:2,b:20}\n\
r25_method 165\n\
r26_other_vec 150/150\n\
r27_unrelated 150\n\
r28_const 150\n\
r29_item_vec 18\n\
r30_nested_walks 2250\n\
r32_rev 5 4 3 2 1 \n\
r34_field_write 150/145\n\
r35_fn_on_vec 150/140\n\
r36_fn_returns 150\n\
r37_two_filters 90\n\
r38_filter_map 410\n\
r40_collect 3/90/239\n\
r41_collect_write 87/150\n\
r42_collect_ret 90/239\n\
r43_collect_self 7/240\n\
r44_field_collect 120/100\n\
r45_map_text q1,q2,q3/zz\n\
r46_map_named q1q2q3\n\
r47_filter_map_text q1!,q3!\n\
r48_turn_writes 140/14\n\
r49_same_store 2/30\n\
r50_alias_params 8/210\n\
r51_ret_loop 4/140\n\
r52_ret_branch 3/90\n\
r53_ret_append 8/240\n\
r54_ret_field 3/90\n\
r55_ret_nested 2/80/120\n\
r56_ret_two_args 90/239\n\
r57_ret_write 87/150\n\
r58_ret_forward 3/90\n\
r59_ret_own 3/90\n\
r60_ret_map_text q1,q2,q3/zz\n\
t01_read 15\n\
t02_filter 12\n\
t03_write_item 20/15\n\
t04_write_elem 15/40\n\
t05_keep a,bb,ccc,dddd,eeeee\n\
t06_bind 20\n\
t07_concat abbcccddddeeeee\n\
t08_break 5\n\
t09_empty 0\n\
t10_fn_reads 30\n\
t11_append 21/6\n\
t12_map_num 15\n\
t13_map_text a!bb!ccc!dddd!eeeee!\n\
t14_yield_between 30\n\
t15_pred 5\n\
t17_return ccc/13\n\
t18_field a-ccc-eeeee-\n\
t19_two_filters 9\n\
t20_chars 3\n\
t21_filter_collect ccc,dddd,eeeee/13\n\
t22_map_collect a!,bb!,ccc!\n\
t23_ret_filter ccc,dddd,eeeee/x,dddd,eeeee\n";

/// `inlined`: the loop reads its items in place.  `copies its item`: why the site keeps the
/// copy, and the generator that makes it.
const VERDICTS: &[&str] = &[
    "n_ab i_1P_n___cursor_vector copies its item: the turn suspends or forks while the item is held",
    "n_app i_1P_n___cursor_vector copies its item: the turn can write a record of the item's type",
    "n_big_ps i_1P_t_8iterator_filter inlined",
    "n_const_sum i_1P_n___cursor_vector inlined",
    "n_first_big i_1P_n___cursor_vector copies its item: the turn can write a record of the item's type",
    "n_first_long i_4text_n___cursor_vector inlined",
    "n_long_ws i_4text_t_8iterator_filter inlined",
    "n_names_of i_6Q#text_t_8iterator_map inlined",
    "n_odd_ps i_1P_t_8iterator_filter inlined",
    "n_own_odd i_1P_t_8iterator_filter inlined",
    "n_pick_ps i_1P_t_8iterator_filter inlined",
    "n_r01_read i_1P_n___cursor_vector inlined",
    "n_r02_filter i_1P_t_8iterator_filter inlined",
    "n_r03_write_item i_1P_n___cursor_vector copies its item: the turn can write a record of the item's type",
    "n_r04_write_elem i_1P_n___cursor_vector copies its item: the turn can write a record of the item's type",
    "n_r05_append i_1P_n___cursor_vector copies its item: the turn can write a record of the item's type",
    "n_r06_keep i_1P_n___cursor_vector inlined",
    "n_r07_bind i_1P_n___cursor_vector copies its item: the turn can write a record of the item's type",
    "n_r08_fn_writes i_1P_n___cursor_vector copies its item: the turn can write a record of the item's type",
    "n_r09_fn_reads i_1P_n___cursor_vector inlined",
    "n_r10_pred_writes i_1P_t_8iterator_filter copies its item: the turn calls a function value while the item is held",
    "n_r11_break i_1P_t_8iterator_filter inlined",
    "n_r12_empty i_1P_t_8iterator_filter inlined",
    "n_r13_field i_1P_n___cursor_vector inlined",
    "n_r14_named i_1P_n___cursor_vector inlined",
    "n_r15_text_field i_1Q_n___cursor_vector inlined",
    "n_r16_nested i_1W_n___cursor_vector inlined",
    "n_r19_map_rec i_3P#P_t_8iterator_map copies its item: the turn can write a record of the item's type",
    "n_r20_map_num i_9P#integer_t_8iterator_map inlined",
    "n_r21_yield_between n_ab kept: the generator releases a value of its own",
    "n_r23_format i_1P_n___cursor_vector inlined",
    "n_r24_format_whole i_1P_t_8iterator_filter copies its item: the turn can write a record of the item's type",
    "n_r25_method i_1P_n___cursor_vector inlined",
    "n_r26_other_vec i_1P_n___cursor_vector inlined",
    "n_r27_unrelated i_1P_n___cursor_vector inlined",
    "n_r29_item_vec i_1V_n___cursor_vector copies its item: the loop writes, keeps or hands on a record item",
    "n_r30_nested_walks i_1P_n___cursor_vector inlined",
    "n_r32_rev i_1P_n___cursor_vector_rev inlined",
    "n_r34_field_write i_1P_n___cursor_vector copies its item: the turn can write a record of the item's type",
    "n_r35_fn_on_vec i_1P_n___cursor_vector copies its item: the turn can write a record of the item's type",
    "n_r36_fn_returns i_1P_n___cursor_vector copies its item: the loop writes, keeps or hands on a record item",
    "n_r37_two_filters i_1P_t_8iterator_filter inlined",
    "n_r38_filter_map i_9P#integer_t_8iterator_map inlined",
    "n_r40_collect i_1P_t_8iterator_filter inlined",
    "n_r41_collect_write i_1P_t_8iterator_filter inlined",
    "n_r43_collect_self i_1P_t_8iterator_filter inlined",
    "n_r44_field_collect i_1P_t_8iterator_filter inlined",
    "n_r45_map_text i_6Q#text_t_8iterator_map inlined",
    "n_r46_map_named i_6Q#text_t_8iterator_map inlined",
    "n_r47_filter_map_text i_6Q#text_t_8iterator_map inlined",
    "n_r48_turn_writes i_1P_t_8iterator_filter copies its item: the turn can write a record of the item's type",
    "n_r49_same_store i_1P_t_8iterator_filter inlined",
    "n_t01_read i_4text_n___cursor_vector inlined",
    "n_t02_filter i_4text_t_8iterator_filter inlined",
    "n_t03_write_item i_4text_n___cursor_vector inlined",
    "n_t04_write_elem i_4text_n___cursor_vector inlined",
    "n_t05_keep i_4text_n___cursor_vector inlined",
    "n_t06_bind i_4text_n___cursor_vector inlined",
    "n_t07_concat i_4text_n___cursor_vector inlined",
    "n_t08_break i_4text_t_8iterator_filter inlined",
    "n_t09_empty i_4text_t_8iterator_filter inlined",
    "n_t10_fn_reads i_4text_n___cursor_vector inlined",
    "n_t11_append i_4text_n___cursor_vector inlined",
    "n_t12_map_num i_12text#integer_t_8iterator_map inlined",
    "n_t13_map_text i_9text#text_t_8iterator_map inlined",
    "n_t14_yield_between n_twice kept: the generator releases a value of its own",
    "n_t15_pred i_4text_t_8iterator_filter inlined",
    "n_t18_field i_4text_t_8iterator_filter inlined",
    "n_t19_two_filters i_4text_t_8iterator_filter inlined",
    "n_t20_chars i_4text_n___cursor_vector inlined",
    "n_t21_filter_collect i_4text_t_8iterator_filter inlined",
    "n_t22_map_collect i_4text_t_8iterator_filter inlined",
    "n_twice i_4text_n___cursor_vector inlined",
];

fn file(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_gen_view_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let file = dir.join(format!("gen_view_{tag}.loft"));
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
fn an_item_read_in_place_answers_what_its_copy_answers() {
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.push("--native");
    }
    for mode in modes {
        for off in [false, true] {
            let (out, err) = run(mode, off, false);
            assert_eq!(out, COPIED, "{mode} (rule off: {off})\n{err}");
            assert!(
                !err.contains("not freed") && !err.contains("leak"),
                "{mode} (rule off: {off}) leaks\n{err}"
            );
        }
    }
}

#[test]
fn an_item_is_read_in_place_exactly_where_no_program_can_tell() {
    let (_, err) = run("--interpret", false, true);
    let mut seen: Vec<&str> = err
        .lines()
        .filter_map(|l| l.strip_prefix("gen-inline: "))
        .collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen, VERDICTS.to_vec(), "the trace:\n{err}");
}
