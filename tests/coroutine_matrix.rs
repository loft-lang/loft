// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @PLAN16 coroutine-validation matrix.
//!
//! Each test exercises one cell of the (yielded-value-type × drive-
//! context) matrix described in
//! `doc/claude/plans/16-coroutine-validation/00-matrix.md`.  Every cell
//! runs under both the interpreter and `--native`; the harness in
//! `tests/common/cross_mode.rs` (shared with `tuple_matrix`,
//! `closure_matrix`, `template_matrix`) asserts byte-identical stdout.
//!
//! **These cells RUN by default** (@PLN114).  They were `#[ignore]`d as too heavy;
//! measured, the whole 201-cell matrix takes ~10 seconds.  The cost was never the
//! issue — the silence was: two SIGSEGVs, a silent `+1` corruption of every narrow
//! tuple element, a 3.4x memory overhead and a cross-backend par-worker corruption
//! all sat behind that attribute until the set was run by hand.
//!
//! ```bash
//! cargo test --release --test coroutine_matrix -- --ignored
//! ```
//!
//! or a single cell:
//!
//! ```bash
//! cargo test --release --test coroutine_matrix -- --ignored y1_x1_int_for_loop
//! ```
//!
//! ## The frozen matrix (phase 00, locked 2026-05-23)
//!
//! Cell legend: `PASS:test_name` / `FIX:phase` / `CLOSED:reason`.
//!
//! | | X1 — for-loop | X2 — manual `next()` | X3 — higher-order | X4 — comprehension | X5 — yield from |
//! |---|---|---|---|---|---|
//! | **Y1** scalar    | FIX:01 | FIX:01 | FIX:01 | FIX:01 | PASS:y1_x5 |
//! | **Y2** text      | FIX:02 | FIX:02 | FIX:02 | FIX:02 | PASS:y2_x5 |
//! | **Y3** Reference | FIX:03 | FIX:03 | FIX:03 | FIX:03 | PASS:y3_x5 |
//! | **Y4** tuple     | FIX:04 | FIX:04 (gated on T1.8a) | FIX:04 | FIX:04 | PASS:y4_x5 |
//! | **Y5** closure   | FIX:05 (depends on @PLAN15) | FIX:05 | FIX:05 | FIX:05 | CLOSED:measured-loft#1676 |
//! | **Y6** vector    | CLOSED:non-goal | CLOSED:non-goal | CLOSED:non-goal | CLOSED:non-goal | CLOSED:non-goal |
//! | **Y7** float     | PASS:y7_x1 | PASS:y7_x2 | ok¹ | ok¹ | PASS:y7_x5 |
//! | **Y8** single    | PASS:y8_x1 | PASS:y8_x2 | ok¹ | ok¹ | PASS:y8_x5 |
//! | **Y9** enum      | PASS:y9_x1 | PASS:y9_x2 | ok¹ | ok¹ | PASS:y9_x5 |
//!
//! ⚠ **The whole X5 column read `CLOSED:CO1.4-deferred` until 2026-09-25**, on the strength of
//! a COROUTINE.md status line that said `yield from` was deferred to 1.1+ — long after it
//! shipped and was guarded (loft#1277).  Nine cells closed by a stale sentence, over a
//! construct carrying three live defects: on `--native` the statements before a `yield from`
//! re-ran on every advance the delegation served (silent — the produced sequence is
//! unchanged), and a `yield from` beside a loop in either lowering did not compile at all.
//! A closed cell is a claim about the LANGUAGE, so it has to be re-read whenever the thing it
//! names moves; nothing here pointed back at the sentence it depended on.
//! Y6×X5 stays closed for Y6's own reason (a yielded vector is a non-goal), which is the only
//! one of the nine that was ever about the row.  Y5×X5 is closed on a MEASUREMENT rather than a
//! deferral: a delegated fn-ref raises `BUG (#306)` twice on the interpreter (and still answers
//! 36) and is refused on native with two rustc errors leaking past the refusal — loft#1676, a
//! different site with its own matrix owed.  Opening this column is what found it; the other
//! seven cells pass on both backends.
//!
//! ¹ float/single/enum × X3 (higher-order) and X4 (comprehension) verified on
//!   both backends via the full type×context grid (2026-06-18, #401); no
//!   dedicated `cross_mode` cell yet.
//!
//! Each `body` must declare `fn test() { … }` (the entry point) and
//! any helper fns at file scope; the harness appends
//! `fn main() { test(); }`.  loft does not allow nested fn
//! definitions, so helpers must live alongside `fn test`.

use loft::file_access as fa;

mod common;

// ── Phase 00 — harness smoke ────────────────────────────────────────────────
//
// One smoke cell that exercises the cross-mode harness with the
// simplest yielded-scalar / for-loop combination — the cheapest path
// through the coroutine state machine.  If this cell ever breaks,
// every other coroutine cell below should be treated as
// "infrastructure regression, not coroutine regression" until the
// smoke is green again.

cross_mode!(
    y1_x1_int_for_loop_smoke,
    r#"
    fn count_up() -> iterator<integer> {
        i = 0;
        while i < 3 {
            yield i;
            i = i + 1;
        }
    }
    fn test() {
        sum = 0;
        for v in count_up() {
            sum = sum + v;
        }
        print("{sum}\n");
        assert(sum == 3, "y1_x1 for-loop sum");
    }
    "#
);

// ── Phase 01 — Y1 (basic scalars) × X1–X4 ──────────────────────────────────

// Y1×X1 — for-loop driving an integer generator that uses `for v in [...]`
// internally.  Covers the P219 path (for-yield inside a generator) end-to-end.
cross_mode!(
    y1_x1_int_for_yield_in_generator,
    r#"
    fn nums() -> iterator<integer> {
        for n in [10, 20, 30] {
            yield n;
        }
    }
    fn test() {
        sum = 0;
        for v in nums() {
            sum = sum + v;
        }
        print("{sum}\n");
        assert(sum == 60, "y1_x1 for-yield sum");
    }
    "#
);

// Y1×X1 — a generator that CONSUMES another generator with a `for`, between two yields of
// its own.  Two frames are live at once and the outer one's resume point sits inside the
// inner loop.
//
// ⚠ Until 2026-09-25 this cell was called `..._generator_with_helper_yield` and its comment
// read *"generator whose body calls a HELPER that yields.  Stackful semantics: the suspended
// frame must capture the helper's local state"* — which is not what it does: `inner` is a
// generator consumed by a `for`, no yield happens at any depth, and no helper is called.  A
// `yield` in a helper that is not itself a generator is REFUSED (`@FR-G-Yield`), so the shape
// the name promised cannot be written at all — and a green cell with that name is exactly why
// `formal/coroutines.md`'s conformance line could claim stackful yield verified on both
// backends for months.  The cell is good; only its name claimed more than it measures.
cross_mode!(
    y1_x1_int_consumes_another_generator,
    r#"
    fn inner() -> iterator<integer> {
        yield 10;
        yield 20;
    }
    fn outer() -> iterator<integer> {
        yield 1;
        for n in inner() {
            yield n;
        }
        yield 2;
    }
    fn test() {
        sum = 0;
        for v in outer() {
            sum = sum + v;
        }
        print("{sum}\n");
        assert(sum == 33, "y1_x1 helper-yield sum");
    }
    "#
);

// Y1×X2 — manual `next()` calls.  Each next() returns one value; after
// all yields plus one EXTRA call (to advance past the last yield),
// exhausted() returns true.  Matches the contract used in
// `tests/scripts/51-coroutines.loft::one_val + 2× next`: a 3-yield
// generator needs 4 next() calls before exhausted() flips.
cross_mode!(
    y1_x2_int_manual_next,
    r#"
    fn count() -> iterator<integer> {
        yield 10;
        yield 20;
        yield 30;
    }
    fn test() {
        it = count();
        a = it#next;
        b = it#next;
        c = it#next;
        it#next;
        done = exhausted(it);
        print("{a},{b},{c},{done}\n");
        assert(a == 10 && b == 20 && c == 30, "y1_x2 values");
        assert(done, "y1_x2 exhausted after extra next");
    }
    "#
);

// Y1×X3 — higher-order: pump generator output through a closure.  The
// idiomatic equivalent of `map(gen, fn)` is a for-loop that calls the
// closure on each yielded value and accumulates the result.
//
// **@P324 FIXED 2026-05-23** — the CO1.9/S28 over-broad guard was
// demoted to a debug-only warning so the for-loop+accumulate idiom no
// longer panics on interp.  Native was always fine.
cross_mode!(
    y1_x3_int_closure_map,
    r#"
    fn count() -> iterator<integer> {
        yield 1;
        yield 2;
        yield 3;
    }
    fn test() {
        f = fn(x: integer) -> integer { x * 10 };
        out: vector<integer> = [];
        for v in count() {
            out += [f(v)];
        }
        print("{out[0]},{out[1]},{out[2]}\n");
        assert(out[0] == 10 && out[1] == 20 && out[2] == 30, "y1_x3 closure mapped");
    }
    "#
);

// Y1×X3 — reduce shape: closure accumulates iterator output.
cross_mode!(
    y1_x3_int_closure_reduce,
    r#"
    fn count() -> iterator<integer> {
        yield 1;
        yield 2;
        yield 3;
        yield 4;
    }
    fn test() {
        add = fn(a: integer, b: integer) -> integer { a + b };
        acc = 0;
        for v in count() {
            acc = add(acc, v);
        }
        print("{acc}\n");
        assert(acc == 10, "y1_x3 reduce sum");
    }
    "#
);

// ── Phase 03 — Y3 (References) × X1–X4 ─────────────────────────────────────
//
// Y3 yields DbRef-bearing struct records.  The driving lifetime risk:
// each yielded struct lives in a STORE that the generator allocated; the
// consumer reads its fields between yields.  S28 guard interplay
// (@P324) is the active hazard.

// Y3×X1 — for-loop over `iterator<CY3Pt>`.  Each yield emits a fresh
// struct record; the consumer reads `pt.x + pt.y` between yields.
//
// **@P326 FIXED 2026-05-23** — native state machine now has a DbRef
// channel: `LoftCoroutine::next_dbref` + `coroutine_next_dbref` runtime
// helper + size=12 dispatch arm + struct-construction work-var
// pre-declaration (`__ref_*` joins `__vdb_*` / `__work_*`).
cross_mode!(
    y3_x1_ref_for_loop,
    r#"
    struct CY3Pt { x: integer not null, y: integer not null }
    fn points() -> iterator<CY3Pt> {
        yield CY3Pt { x: 1, y: 2 };
        yield CY3Pt { x: 3, y: 4 };
        yield CY3Pt { x: 5, y: 6 };
    }
    fn test() {
        sum = 0;
        for pt in points() {
            sum = sum + pt.x + pt.y;
        }
        print("{sum}\n");
        assert(sum == 21, "y3_x1 ref-yield field-sum");
    }
    "#
);

// ── Phase 04 — Y4 (tuples) × X1–X4 ─────────────────────────────────────────
//
// Tuple yields stress the state machine's value-marshalling: each yielded
// tuple is multi-component and must be reconstructed on the consumer side.

// Y4×X1 — for-loop over `iterator<(integer, integer)>`.
//
// **@P327 FIXED 2026-05-23 (both backends).**  Interp side: for-loop
// uses `OpCoroutineExhausted` (via `iter_for` tuple-coroutine branch).
// Native side: unified `next_into(stores, &mut [i64])` channel from
// plan-16 phase 01 — `value_size`'s high byte distinguishes tuple
// yields from text (both 16 bytes); the consumer allocates a stack
// `[i64; N]` buffer and rebuilds the tuple from buffer slots.
cross_mode!(
    y4_x1_tuple_for_loop,
    r#"
    fn pairs() -> iterator<(integer, integer)> {
        yield (1, 10);
        yield (2, 20);
        yield (3, 30);
    }
    fn test() {
        sum = 0;
        for p in pairs() {
            sum = sum + p.0 + p.1;
        }
        print("{sum}\n");
        assert(sum == 66, "y4_x1 tuple for-loop sum");
    }
    "#
);

// Y4×X2 — manual next() on a tuple-yielding generator.
cross_mode!(
    y4_x2_tuple_manual_next,
    r#"
    fn pairs() -> iterator<(integer, integer)> {
        yield (10, 20);
        yield (30, 40);
    }
    fn test() {
        it = pairs();
        a = it#next;
        b = it#next;
        print("{a.0},{a.1},{b.0},{b.1}\n");
        assert(a.0 == 10 && a.1 == 20, "y4_x2 first");
        assert(b.0 == 30 && b.1 == 40, "y4_x2 second");
    }
    "#
);

// Y3×X2 — manual next() on a struct-yielding generator.  @P326 FIXED.
cross_mode!(
    y3_x2_ref_manual_next,
    r#"
    struct CY3Pt { x: integer not null, y: integer not null }
    fn points() -> iterator<CY3Pt> {
        yield CY3Pt { x: 10, y: 20 };
        yield CY3Pt { x: 30, y: 40 };
    }
    fn test() {
        it = points();
        a = it#next;
        b = it#next;
        print("{a.x},{a.y},{b.x},{b.y}\n");
        assert(a.x == 10 && a.y == 20, "y3_x2 first");
        assert(b.x == 30 && b.y == 40, "y3_x2 second");
    }
    "#
);

// ── Phase 02 — Y2 (text) × X1–X4 ───────────────────────────────────────────
//
// Active risk per @PLAN16 README: yielded text's backing String lives on
// the suspended frame, not on the consumer's stack.  Each cell here pins
// the lifetime contract on one drive context.

// Y2×X1 — for-loop over a text generator.  The simplest text-yield shape:
// each `yield "literal"` produces a static-text element; the for-loop
// consumes them in order.  Closed @P211 pinned this in `tests/issues.rs`;
// this cell is the matrix-shaped regression carrier.
cross_mode!(
    y2_x1_text_for_loop,
    r#"
    fn names() -> iterator<text> {
        yield "alice";
        yield "bob";
        yield "carol";
    }
    fn test() {
        joined = "";
        for s in names() {
            joined = joined + s + ",";
        }
        print("{joined}\n");
        assert(joined == "alice,bob,carol,", "y2_x1 text concat");
    }
    "#
);

// Y2×X1 — text yielded by a `while` loop with a captured parameter.
// Format-string interpolation reads the parameter on each yield.  Closed
// @P218 pinned the work-buffer scoping; this cell is the matrix carrier.
cross_mode!(
    y2_x1_text_format_with_param,
    r#"
    fn make_labels(label: text, n: integer) -> iterator<text> {
        i = 0;
        while i < n {
            yield "{label}={i}";
            i = i + 1;
        }
    }
    fn test() {
        total = 0;
        for s in make_labels("x", 3) {
            total = total + s.len();
        }
        print("{total}\n");
        assert(total == "x=0".len() + "x=1".len() + "x=2".len(), "y2_x1 format-with-param len");
    }
    "#
);

// Y2×X2 — manual `next()` on a text generator.
cross_mode!(
    y2_x2_text_manual_next,
    r#"
    fn names() -> iterator<text> {
        yield "alice";
        yield "bob";
    }
    fn test() {
        it = names();
        a = it#next;
        b = it#next;
        it#next;
        done = exhausted(it);
        print("{a},{b},{done}\n");
        assert(a == "alice", "y2_x2 first");
        assert(b == "bob", "y2_x2 second");
        assert(done, "y2_x2 exhausted");
    }
    "#
);

// Y2×X3 — text yielded into a closure-driven map.  Builds a single text
// accumulator (no store mutation between yields once the closure is
// applied — the `+ s` concat returns a new String each iteration).
// NOTE: this cell may trip @P324 too if the text concat backing store
// is mutated between yields — file the divergence if it surfaces.
cross_mode!(
    y2_x3_text_closure_chain,
    r#"
    fn names() -> iterator<text> {
        yield "a";
        yield "b";
        yield "c";
    }
    fn test() {
        wrap = fn(s: text) -> text { "[" + s + "]" };
        acc = "";
        for s in names() {
            acc = acc + wrap(s);
        }
        print("{acc}\n");
        assert(acc == "[a][b][c]", "y2_x3 closure-chain");
    }
    "#
);

// Y2×X4 — text comprehension `[for s in gen() { transform(s) }]`.
// **@P325 FIXED 2026-05-23** (same shape as Y1×X4 above).
cross_mode!(
    y2_x4_text_comprehension,
    r#"
    fn names() -> iterator<text> {
        yield "alice";
        yield "bob";
    }
    fn test() {
        out = [for s in names() { "<" + s + ">" }];
        print("{out[0]},{out[1]}\n");
        assert(out[0] == "<alice>" && out[1] == "<bob>", "y2_x4 text comprehension");
    }
    "#
);

// Y1×X4 — comprehension `[for v in gen() { expr }]` over a generator.
// Builds a vector from the iterator's elements via loft's comprehension
// syntax (LOFT.md § Comprehensions).
//
// **@P325 FIXED 2026-05-23** — comprehensions over coroutines now emit
// an `OpCoroutineExhausted(__gen_N)` break check (mirror of the @P327
// fix for the for-loop driver).  Without this, the loop ran forever
// appending until the store overflowed its 2 GiB word limit
// (interp panic via `store.rs:643`; native = same path).
cross_mode!(
    y1_x4_int_comprehension,
    r#"
    fn count() -> iterator<integer> {
        yield 1;
        yield 2;
        yield 3;
    }
    fn test() {
        out = [for v in count() { v * 100 }];
        print("{out[0]},{out[1]},{out[2]}\n");
        assert(out[0] == 100 && out[1] == 200 && out[2] == 300, "y1_x4 comprehension");
    }
    "#
);

// ── Phase 05 — Y5 (closures) × X1–X2 ───────────────────────────────────────
//
// @P328 — closure-yielding generators: native via the unified `next_into`
// channel (tag 2 = `(u32, DbRef)` rebuild); interp via the fn-ref-yield
// rewrite at parse time (bare `Value::Int(d_nr)` → `Value::FnRef(d, MAX, _)`
// + null-DbRef sentinel emit when `clos_var == u16::MAX`).

cross_mode!(
    y5_x1_closure_for_loop_noncapturing,
    r#"
    fn fns() -> iterator<fn(integer) -> integer> {
        yield fn(x: integer) -> integer { x * 10 };
        yield fn(x: integer) -> integer { x + 100 };
    }
    fn test() {
        total = 0;
        for f in fns() {
            total = total + f(7);
        }
        print("{total}\n");
        assert(total == 177, "y5_x1 closure for-loop (non-cap)");
    }
    "#
);

cross_mode!(
    y5_x2_closure_manual_next_capturing,
    r#"
    fn fns(base: integer) -> iterator<fn(integer) -> integer> {
        yield fn(x: integer) -> integer { x + base };
    }
    fn test() {
        it = fns(100);
        f = it#next;
        result = f(5);
        print("{result}\n");
        assert(result == 105, "y5_x2 closure manual next (capturing)");
    }
    "#
);

// ── #401 — Y7/Y8/Y9 (float / single / enum) × X1 ──────────────────────────
//
// These element types were absent from the frozen matrix above.  Their null
// sentinel (NaN for float/single, the enum sentinel) differs from the i64
// transport's exhaustion sentinel, so the value-sentinel termination path
// (`convert(value, Boolean)` → `OpNot`) never fired: the interp codegen of the
// doomed check spun forever (12+ min hang), and native mis-typed the i64
// channel as f64 (E0308).  Fixed by routing EVERY coroutine loop through the
// state-based `OpCoroutineExhausted`, plus tagged native value channels
// (3 = f64::from_bits, 4 = f32::from_bits, 5 = enum-as-uN) with matching
// producer `to_bits` writes.  See gh #401.

cross_mode!(
    y7_x1_float_for_loop,
    r#"
    fn vals() -> iterator<float> { yield 1.5; yield 2.5; yield 3.0; }
    fn test() {
        sum = 0.0;
        for v in vals() { sum = sum + v; }
        print("{sum}\n");
        assert(sum == 7.0, "y7_x1 float for-loop sum");
    }
    "#
);

cross_mode!(
    y8_x1_single_for_loop,
    r#"
    fn vals() -> iterator<single> { yield 1.5 as single; yield 2.5 as single; }
    fn test() {
        sum = 0.0 as single;
        for v in vals() { sum = sum + v; }
        print("{sum}\n");
        assert(sum == (4.0 as single), "y8_x1 single for-loop sum");
    }
    "#
);

cross_mode!(
    y9_x1_enum_for_loop,
    r#"
    enum Color { Red, Green, Blue }
    fn vals() -> iterator<Color> { yield Color.Red; yield Color.Blue; }
    fn test() {
        count = 0;
        last = Color.Red;
        for v in vals() { count = count + 1; last = v; }
        print("{count}\n");
        assert(count == 2, "y9_x1 enum for-loop count");
        assert(last == Color.Blue, "y9_x1 enum for-loop last value");
    }
    "#
);

// ── X5 — `yield from` (delegation) ──────────────────────────────────────────
//
// `@FR-G-Delegate`.  One column per yielded type, all of them consuming a delegating
// generator to exhaustion, because the channel a delegated value rides is the SAME one a
// direct yield rides (`coroutine_layout::channel_tag`) and a column that only ever passed
// integers would say nothing about the tagged float / single / enum channels #401 added.
//
// Each cell puts a STATEMENT before the `yield from` and checks its effect is counted once.
// That is the part `--native` got wrong: the delegation took a single state and had to stay
// in it to keep pulling, so re-entering it re-ran everything above it in the segment.  The
// value cells and the compile cells live in `tests/scripts/a-delegation*.loft`; these are the
// per-TYPE crossing those two files deliberately hold fixed.

cross_mode!(
    y1_x5_int_yield_from,
    r#"
    fn inner() -> iterator<integer> { yield 10; yield 20; }
    fn outer(lg: reference<Lg>) -> iterator<integer> {
        lg.n = lg.n + 1;
        yield from inner();
        yield 30;
    }
    struct Lg { n: integer }
    fn test() {
        lg = Lg { n: 0 };
        sum = 0;
        for v in outer(lg) { sum = sum + v; }
        print("{sum}\n");
        assert(sum == 60, "y1_x5 delegated integer sum: {sum}");
        assert(lg.n == 1, "y1_x5 the prefix runs once per activation: {lg.n}");
    }
    "#
);

cross_mode!(
    y2_x5_text_yield_from,
    r#"
    fn inner() -> iterator<text> { yield "a"; yield "b"; }
    fn outer() -> iterator<text> {
        s = "c";
        yield from inner();
        yield s;
    }
    fn test() {
        out = "";
        for v in outer() { out += v; }
        print("{out}\n");
        assert(out == "abc", "y2_x5 delegated text: {out}");
    }
    "#
);

cross_mode!(
    y3_x5_ref_yield_from,
    r#"
    struct Pt { x: integer }
    fn inner() -> iterator<Pt> { yield Pt { x: 1 }; yield Pt { x: 2 }; }
    fn outer() -> iterator<Pt> {
        yield from inner();
        yield Pt { x: 3 };
    }
    fn test() {
        sum = 0;
        for p in outer() { sum = sum + p.x; }
        print("{sum}\n");
        assert(sum == 6, "y3_x5 delegated record sum: {sum}");
    }
    "#
);

cross_mode!(
    y4_x5_tuple_yield_from,
    r#"
    fn inner() -> iterator<(integer, integer)> { yield (1, 2); yield (3, 4); }
    fn outer() -> iterator<(integer, integer)> {
        yield from inner();
        yield (5, 6);
    }
    fn test() {
        sum = 0;
        for t in outer() { sum = sum + t.0 * 10 + t.1; }
        print("{sum}\n");
        assert(sum == 102, "y4_x5 delegated tuple sum: {sum}");
    }
    "#
);

cross_mode!(
    y7_x5_float_yield_from,
    r#"
    fn inner() -> iterator<float> { yield 1.5; yield 2.5; }
    fn outer() -> iterator<float> {
        yield from inner();
        yield 3.0;
    }
    fn test() {
        sum = 0.0;
        for v in outer() { sum = sum + v; }
        print("{sum}\n");
        assert(sum == 7.0, "y7_x5 delegated float sum: {sum}");
    }
    "#
);

cross_mode!(
    y8_x5_single_yield_from,
    r#"
    fn inner() -> iterator<single> { yield 1.5 as single; yield 2.5 as single; }
    fn outer() -> iterator<single> {
        yield from inner();
        yield 4.0 as single;
    }
    fn test() {
        sum = 0.0 as single;
        for v in outer() { sum = sum + v; }
        print("{sum}\n");
        assert(sum == (8.0 as single), "y8_x5 delegated single sum");
    }
    "#
);

cross_mode!(
    y9_x5_enum_yield_from,
    r#"
    enum Shade { Dark, Mid, Light }
    fn inner() -> iterator<Shade> { yield Shade.Dark; yield Shade.Mid; }
    fn outer() -> iterator<Shade> {
        yield from inner();
        yield Shade.Light;
    }
    fn test() {
        count = 0;
        last = Shade.Dark;
        for v in outer() { count = count + 1; last = v; }
        print("{count}\n");
        assert(count == 3, "y9_x5 delegated enum count: {count}");
        assert(last == Shade.Light, "y9_x5 delegated enum last value");
    }
    "#
);

// X2 — manual `next()`.  #401 follow-up: the manual-next codegen path
// (control.rs) duplicated the channel decision and dropped float/single/enum,
// so `let a: f64 = next(g)` was native E0308.  Now both paths share
// `coroutine_layout::channel_tag`.

cross_mode!(
    y7_x2_float_manual_next,
    r#"
    fn vals() -> iterator<float> { yield 1.5; yield 2.5; }
    fn test() {
        g = vals();
        a = g#next;
        b = g#next;
        print("{a} {b}\n");
        assert(a == 1.5 && b == 2.5, "y7_x2 float manual next");
    }
    "#
);

cross_mode!(
    y8_x2_single_manual_next,
    r#"
    fn vals() -> iterator<single> { yield 1.5 as single; yield 2.5 as single; }
    fn test() {
        g = vals();
        a = g#next;
        b = g#next;
        print("{a} {b}\n");
        assert(a == (1.5 as single) && b == (2.5 as single), "y8_x2 single manual next");
    }
    "#
);

cross_mode!(
    y9_x2_enum_manual_next,
    r#"
    enum Color { Red, Green, Blue }
    fn vals() -> iterator<Color> { yield Color.Red; yield Color.Blue; }
    fn test() {
        g = vals();
        a = g#next;
        b = g#next;
        print("{a == Color.Red} {b == Color.Blue}\n");
        assert(a == Color.Red && b == Color.Blue, "y9_x2 enum manual next");
    }
    "#
);

/// The Coroutines chapter promises that "the abandoned generator frame is freed
/// automatically", and until this test nothing could witness it. Coroutine frames live in a
/// side-table on `State` (`coroutines: Vec<Option<Box<CoroutineFrame>>>`), deliberately
/// outside the store system — so `check_store_leaks` is structurally blind to a leaked frame
/// and its silence proves nothing about this claim.
///
/// The witness is indirect and exact: give the generator a store-backed local, then abandon
/// the generator N times and read `LOFT_ALLOC_REPORT`. A frame that is not reclaimed keeps
/// that local's store alive, so the property is not a threshold but an INVARIANCE — `peak`
/// (maximum concurrently-live stores) must not move with N, while `allocs` (alloc/free cycles)
/// must scale with it. Those two together are what separate "every frame gave its store back"
/// from "the program happened to allocate a lot": a threshold on `peak` alone would pass on a
/// leak whose stores were pooled, and an exit-time leak count cannot see growth at all.
///
/// Measured: `peak=3` at 50, 200 and 800 rounds, with `allocs` at 52, 202 and 802.
///
/// And the channel is known to move, which is what keeps the invariance from being vacuous:
/// the same generator nested three deep, so three frames are live at once, reads `peak=5`
/// against the `peak=3` of the create-and-abandon loop. Each concurrently-live frame is worth
/// one live store here, so a frame retained per round would track the round count exactly.
#[test]
fn an_abandoned_generator_frame_does_not_accumulate() {
    // One store-backed local (`buf`) inside the generator, abandoned after three values.
    let source = |rounds: usize| {
        format!(
            "\
fn gen_with_vec(limit: integer) -> iterator<integer> {{
  buf = [1, 2, 3];
  for i in 1..=limit {{ yield i + len(buf); }}
}}
fn main() {{
  total = 0;
  for round in 0..{rounds} {{
    seen = 0;
    for n in gen_with_vec(1000) {{ seen += 1; total += n; if seen >= 3 {{ break; }} }}
  }}
  print(\"{{total}}\\n\");
}}
"
        )
    };

    // (peak, allocs) for one round count.
    let measure = |rounds: usize| -> (usize, usize) {
        let script = std::env::temp_dir().join(format!("loft_coro_frame_reclaim_{rounds}.loft"));
        fa::write(&script, source(rounds)).expect("write temp script");
        let out = loft::platform::process::harness_command(std::path::PathBuf::from(env!(
            "CARGO_BIN_EXE_loft"
        )))
        .arg("--interpret")
        .arg(&script)
        .env("LOFT_ALLOC_REPORT", "1")
        .output()
        .expect("failed to invoke loft binary");
        let _ = fa::remove_file(&script);
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();

        // Each round takes the same three values (4 + 5 + 6 = 15). Checking the total keeps a
        // run that produced nothing from making every assertion below vacuous.
        assert_eq!(
            stdout.trim(),
            (rounds * 15).to_string(),
            "each of the {rounds} rounds must take three values; stderr={stderr:?}"
        );

        let line = stderr
            .lines()
            .find(|l| l.starts_with("loft-alloc:"))
            .unwrap_or_else(|| panic!("LOFT_ALLOC_REPORT produced no report; stderr={stderr:?}"));
        let field = |name: &str| -> usize {
            line.split_whitespace()
                .find_map(|t| t.strip_prefix(name)?.parse().ok())
                .unwrap_or_else(|| panic!("no `{name}` in {line:?}"))
        };
        (field("peak="), field("allocs="))
    };

    let (peak_small, allocs_small) = measure(50);
    let (peak_large, allocs_large) = measure(800);

    // The generator really is built and torn down once per round — otherwise the invariance
    // below would be about a loop that never allocated.
    assert!(
        allocs_large >= allocs_small + 700,
        "each round must allocate: allocs went {allocs_small} -> {allocs_large} for 50 -> 800          rounds"
    );
    // The claim itself. Sixteen times the abandoned generators must not raise the live-store
    // watermark by even one: a frame retained per round would put `peak_large` in the hundreds.
    assert_eq!(
        peak_small, peak_large,
        "an abandoned frame must give its store back, so the live-store peak cannot move with          the number of abandoned generators: peak {peak_small} at 50 rounds, {peak_large} at 800"
    );
}

// @FR-G-Arg-Share — an argument AFTER a reference (a cursor, a vector, a record: 12 bytes,
// stepped to 16 on the stack) is found at its stepped offset.  The frame copies its text
// arguments and holds the stores of its reference arguments; reading either at the unstepped
// offset copies or holds garbage.  Each text here is built at run time, and its variable is
// changed before the generator first runs, so a frame that kept the caller's view answers
// with the changed text.
cross_mode!(
    a1_text_after_a_cursor,
    r#"
    fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
    fn tagged(g: iterator<integer>, tag: text) -> iterator<text> {
        #ends "g ends"
        for x in g { yield "{tag}{x}"; }
    }
    fn test() {
        tag = "n{7}";
        g = tagged(up(1, 4), tag);
        tag = "changed-after-the-call";
        s = "";
        #ends "tagged ends"
        for t in g { s += "{t} "; }
        print("{s}{tag}\n");
        assert(s == "n71 n72 n73 ", "a1 text after a cursor: {s}");
    }
    "#
);

cross_mode!(
    a2_text_after_a_vector_then_an_integer,
    r#"
    fn tagged(v: vector<integer>, tag: text, add: integer) -> iterator<text> {
        for x in v { yield "{tag}{x + add}"; }
    }
    fn test() {
        tag = "v{2}";
        g = tagged([1, 2, 3], tag, 10);
        tag = "changed-after-the-call";
        s = "";
        #ends "tagged ends"
        for t in g { s += "{t} "; }
        print("{s}{tag}\n");
        assert(s == "v211 v212 v213 ", "a2 text after a vector: {s}");
    }
    "#
);

cross_mode!(
    a3_two_texts_after_two_cursors,
    r#"
    fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
    fn joined(a: iterator<integer>, b: iterator<integer>, left: text, right: text) -> iterator<text> {
        #ends "a ends"
        for x in a { y = b#next ?? -1; yield "{left}{x}{right}{y}"; }
    }
    fn test() {
        left = "l{1}";
        right = "r{2}";
        g = joined(up(1, 4), up(7, 9), left, right);
        left = "changed";
        right = "changed";
        s = "";
        #ends "joined ends"
        for t in g { s += "{t} "; }
        print("{s}{left}{right}\n");
        assert(s == "l11r27 l12r28 l13r2-1 ", "a3 two texts after two cursors: {s}");
    }
    "#
);

// The reference half: the frame holds the vector it was handed after a cursor.  `boxed`
// returns with the generator still unrun and its own vector gone; a frame that held nothing
// reads the store the next vector took and answers `w3` where the three-item vector has none.
cross_mode!(
    a4_a_vector_after_a_cursor_outlives_its_variable,
    r#"
    struct Box { g: iterator<text> }
    fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
    fn picked(g: iterator<integer>, names: vector<text>) -> iterator<text> {
        #ends "g ends"
        for x in g { yield names[x] ?? "?"; }
    }
    fn words(n: integer) -> vector<text> { [for i in 0..n { "w{i}" }] }
    fn boxed() -> Box { w = words(3); Box { g: picked(up(0, 4), w) } }
    fn test() {
        b = boxed();
        later = words(50);
        s = "";
        #ends "picked ends"
        for t in b.g { s += "{t} "; }
        print("{s}{len(later)}\n");
        assert(s == "w0 w1 w2 ? ", "a4 a vector after a cursor: {s}");
    }
    "#
);

// `@FR-I-Map`, `@FR-I-Filter` (@C212) — the receiver's kind decides: over a cursor `map` and
// `filter` answer a cursor, and run `f` only for an item that is taken; over a vector they
// answer the whole vector at once.  Each cell counts the runs of `f`.
cross_mode!(
    c212_filter_over_a_cursor_runs_its_test_per_item_taken,
    r#"
    struct Tally { n: integer }
    fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
    fn even(t: Tally, x: integer) -> boolean { t.n += 1; x % 2 == 0 }
    fn test() {
        t = Tally { n: 0 };
        g = up(1, 9).filter(|x| { even(t, x) });
        assert_eq(t.n, 0, "runs before the first step");
        a = g#next;
        assert_eq(a, 2, "the first item kept");
        assert_eq(t.n, 2, "runs for the first item");
        u = Tally { n: 0 };
        got = 0;
        for x in filter(up(1, 9), |x| { even(u, x) }) { got = x; break; }
        assert_eq(got, 2, "the call spelling, left at the first item");
        assert_eq(u.n, 2, "runs when the loop is left at the first item");
        print("{a} {t.n} {got} {u.n}\n");
    }
"#
);

cross_mode!(
    c212_map_over_a_cursor_is_a_cursor,
    r#"
    struct Tally { n: integer }
    fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
    fn test() {
        t = Tally { n: 0 };
        v = [5, 6, 7, 8];
        c = map(v as iterator<integer>, |x| { t.n += 1; x + 1 });
        assert_eq(t.n, 0, "runs before the first step");
        a = c#next;
        assert_eq(a, 6, "the first item");
        assert_eq(t.n, 1, "runs for one item");
        total = 0;
        for x in up(0, 10).filter(|x| { x % 3 == 0 }).map(|x| { x * 2 }) { total += x; }
        assert_eq(total, 36, "a chain walked whole: 0 + 6 + 12 + 18");
        words = "";
        for s in up(3, 6).map(|x| { "n{x}" }) { words += s; }
        assert_eq(words, "n3n4n5", "an item type the function changes");
        print("{a} {t.n} {total} {words}\n");
    }
"#
);

cross_mode!(
    c212_a_vector_keeps_its_vector,
    r#"
    struct Tally { n: integer }
    fn even(t: Tally, x: integer) -> boolean { t.n += 1; x % 2 == 0 }
    fn test() {
        t = Tally { n: 0 };
        v = [1, 2, 3, 4, 5, 6, 7, 8];
        r = v.filter(|x| { even(t, x) });
        assert_eq(t.n, 8, "every item is tested at once");
        assert_eq(len(r), 4, "the answer is a vector");
        assert_eq(r[3], 8, "indexed as one");
        m = map(v, |x| { x * 10 });
        assert_eq(len(m), 8, "map answers a vector");
        assert_eq(m[7], 80, "indexed as one");
        s = filter(v[1..3], |x| { x > 2 });
        assert_eq(len(s), 1, "a slice is a vector here");
        assert_eq(s[0], 3, "its one item");
        print("{t.n} {r} {m} {s}\n");
    }
"#
);

// `@FR-I-Map`, `@FR-I-Filter`, `@FR-I-Reduce` (@C212) — a chain over a vector is ONE walk:
// each item passes every stage before the next is read, whatever takes the chain (a `for`,
// a bind, a fold), and a `for` that is left stops the stages too.  A stage stored in a
// variable completes there.  Each cell reads the order its callbacks ran in.
cross_mode!(
    c212_a_chain_over_a_vector_is_one_walk,
    r#"
    struct Log { s: text }
    fn p(l: Log, x: integer) -> boolean { l.s += "p{x} "; x % 2 == 0 }
    fn f(l: Log, x: integer) -> integer { l.s += "f{x} "; x * 10 }
    fn test() {
        v = [1, 2, 3, 4, 5, 6];
        a = Log { s: "" };
        got = 0;
        for x in v.filter(|x| { p(a, x) }).map(|x| { f(a, x) }) { got = x; if x == 40 { break; } }
        assert_eq(a.s, "p1 p2 f2 p3 p4 f4 ", "a for over a chain, left at 40");
        b = Log { s: "" };
        w = map(filter(v, |x| { p(b, x) }), |x| { f(b, x) });
        assert_eq(b.s, "p1 p2 f2 p3 p4 f4 p5 p6 f6 ", "a bound chain runs to the end");
        assert_eq("{w}", "[20,40,60]", "the vector it answers");
        c = Log { s: "" };
        s = v.filter(|x| { p(c, x) });
        assert_eq(c.s, "p1 p2 p3 p4 p5 p6 ", "a stored stage completes where it is stored");
        r = s.map(|x| { f(c, x) }).reduce(0, |acc, x| { c.s += "r{x} "; acc + x });
        assert_eq(c.s, "p1 p2 p3 p4 p5 p6 f2 r20 f4 r40 f6 r60 ", "a fold over a chain");
        assert_eq(r, 120, "the fold");
        d = Log { s: "" };
        back = "";
        for x in rev(v.filter(|x| { p(d, x) })) { back += "{x} "; }
        assert_eq(d.s, "p1 p2 p3 p4 p5 p6 ", "a reverse walk needs the whole vector first");
        assert_eq(back, "6 4 2 ", "walked from its end");
        print("{got} {w} {r} {back}\n");
    }
"#
);

// `@FR-I-Map`, `@FR-I-Filter` (@C212) — a combinator never changes its source: the callback
// is handed what a cursor yields.  A changed record is built from a copy, and a callback
// handed on as a value (which names no function at the call) writes its own copy.
cross_mode!(
    c212_a_combinator_never_changes_its_source,
    r#"
    struct R { name: text, n: integer }
    fn bump(r: R) -> integer { r.n += 10; r.n }
    fn through(v: vector<R>, f: fn(R) -> integer) -> vector<integer> { v.map(f) }
    fn test() {
        rows = [R { name: "a", n: 1 }, R { name: "b", n: 2 }];
        b = rows.map(|r| { c = r; c.n = 99; c });
        assert_eq(rows[0].n + rows[1].n, 3, "the source after a map that builds from a copy");
        assert_eq(b[0].n + b[1].n, 198, "the changed records");
        h = through(rows, bump);
        assert_eq("{h}", "[11,12]", "what a callback handed on as a value answers");
        assert_eq(rows[0].n + rows[1].n, 3, "the source after it");
        k = rows.filter(|r| { r.n > 1 });
        k[0].n = 50;
        assert_eq(rows[1].n, 2, "a kept record is the result's own");
        print("{rows[0].n} {rows[1].n} {b[0].n} {h} {k[0].n}\n");
    }
"#
);

// `@FR-I-Replace` — a walk keeps the collection it started with, also when the write that
// replaces it stands in a callback the walk is handed: a `map` over the collection, a `map`
// over its cursor, a chain that is folded, a `for` over the chain.  The collection is the
// new one afterwards.
cross_mode!(
    i_replace_a_callback_that_replaces_the_source_leaves_the_walk_its_own,
    r#"
    struct P { k: integer, v: text }
    fn mh1() -> hash<P[k]> { [P { k: 2, v: "a" }, P { k: 6, v: "c" }] }
    fn mh2() -> hash<P[k]> { [P { k: 99, v: "z" }] }
    fn test() {
        hm = mh1();
        m = hm.map(|p| { if p.k == 2 { hm = mh2(); } "{p.k}{p.v}" });
        assert_eq("{m} {len(hm)}", "[\"2a\",\"6c\"] 1", "a map over a hash");

        hc = mh1();
        o = "";
        for s in map(hc as iterator<P>, |p| { if p.k == 2 { hc = mh2(); } "{p.k}{p.v}" }) {
            o += "{s} ";
        }
        assert_eq("{o}{len(hc)}", "2a 6c 1", "a map over a hash's cursor");

        v = [1, 2, 3];
        w = v.map(|x| { if x == 2 { v = [7, 8, 9, 10]; } x * 10 });
        assert_eq("{w} {v}", "[10,20,30] [7,8,9,10]", "a map over a vector");

        c = [1, 2, 3];
        oc = "";
        for s in map(c as iterator<integer>, |x| { if x == 2 { c = [7, 8, 9, 10]; } x * 10 }) {
            oc += "{s} ";
        }
        assert_eq("{oc}{c}", "10 20 30 [7,8,9,10]", "a map over a vector's cursor");

        f = [1, 2, 3];
        r = f.map(|x| { if x == 2 { f = [7, 8, 9, 10]; } x * 10 }).reduce(0, |a, x| { a + x });
        assert_eq("{r} {f}", "60 [7,8,9,10]", "a folded chain");

        g = [1, 2, 3];
        og = "";
        for s in g.map(|x| { if x == 2 { g = [7, 8, 9, 10]; } x * 10 }) { og += "{s} "; }
        assert_eq("{og}{g}", "10 20 30 [7,8,9,10]", "a for over a chain");
        print("{m} {o}{w} {oc}{r} {og}\n");
    }
"#
);

// `@FR-G-Mono` — a body over `vector<T>` at a function type reads the function, not the slot
// that holds it: the cursor over a vector of functions, and `map` over one.
cross_mode!(
    g_mono_a_template_reads_a_function_element,
    r#"
    fn dbl(x: integer) -> integer { x * 2 }
    fn inc(x: integer) -> integer { x + 1 }
    fn test() {
        fs: vector<fn(integer) -> integer> = [dbl, inc];
        t = 0;
        for f in fs as iterator<fn(integer) -> integer> { t += f(3); }
        assert_eq(t, 10, "a cursor over functions");
        fm = fs.map(|f| { f(3) });
        assert_eq("{fm}", "[6,4]", "a map over functions");
        print("{t} {fm}\n");
    }
"#
);

// `@FR-R-GenFrame`, `@FR-G-Next` — an operand read after the operand that suspends keeps its
// value across the `yield`: the left side of a compound assign, an argument before the one
// that yields, a tuple's earlier member.  0+5 and 5+5; 0*100+7 and 1*100+7; 0+9 and 1+9.
cross_mode!(
    g_next_an_operand_before_a_suspending_operand_is_kept,
    r#"
    struct Tr { s: text }
    fn pair(a: integer, b: integer) -> integer { a * 100 + b }
    fn operand(t: reference<Tr>) -> iterator<integer> {
        x = 0;
        for i in 0..2 { x += { yield i; 5 }; t.s += "x{x} "; }
    }
    fn argument(t: reference<Tr>) -> iterator<integer> {
        for i in 0..2 { y = pair(i, { yield i; 7 }); t.s += "y{y} "; }
    }
    fn member(t: reference<Tr>) -> iterator<integer> {
        for i in 0..2 { p = (i, { yield i; 9 }); t.s += "p{p.0 + p.1} "; }
    }
    fn traced(g: iterator<integer>, t: reference<Tr>) { for v in g { t.s += "g{v} "; } }
    fn test() {
        o = Tr { s: "" };
        traced(operand(o), o);
        assert_eq(o.s, "g0 x5 g1 x10 ", "a compound assign");
        a = Tr { s: "" };
        traced(argument(a), a);
        assert_eq(a.s, "g0 y7 g1 y107 ", "a call argument");
        m = Tr { s: "" };
        traced(member(m), m);
        assert_eq(m.s, "g0 p9 g1 p10 ", "a tuple member");
        print("{o.s}{a.s}{m.s}\n");
    }
"#
);
