// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-WalkPlain` x `@FR-I-Position` x `@FR-F-ParamHeap` (@PLN241 P1a) — a walk over one
//! parameter keeps its plain step when every call shows the other parameter, which a callee
//! moves, apart from it; one call that does not show it keeps the walk followed.  In each
//! cell `walk` loops over `walked` and at 2 a callee removes the first of `c.items`.  Where
//! the two are one vector a plain step answers `1 2 4`: the walk must stand on 2 and go on
//! with 3.  Both backends, exact output.

mod common;
extern crate loft;

use common::cross_mode::run_cross_mode_expect;

/// `walk` and its callee, then the cell's own callers and `test`.
fn cell(rest: &str) -> String {
    format!(
        r#"
        struct Bag {{ items: vector<integer> }}
        fn drop_first(c: Bag) {{ c.items.remove(0); }}
        fn walk(walked: vector<integer>, c: Bag) -> text {{
          out = "";
          for n in walked {{ if n == 2 {{ drop_first(c); }} out += "{{n}} "; }}
          out
        }}
        {rest}
        "#
    )
}

/// Two locals of the caller at each of two calls: nothing moves under the walk.
#[test]
fn every_call_hands_two_stores_that_are_apart() {
    run_cross_mode_expect(
        "walk_apart_at_calls_every_call",
        &cell(
            r#"fn test() {
              b = Bag { items: [7, 8, 9] };
              v = [1, 2, 3, 4];
              r1 = walk(v, b);
              s1 = "{b.items}";
              w = [5, 6, 2, 7];
              println("{r1}| {s1} / {walk(w, b)}| {b.items}");
            }"#,
        ),
        "1 2 3 4 | [8,9] / 5 6 2 7 | [9]",
    );
}

/// The caller hands its own parameters on, and its caller hands it two locals.
#[test]
fn the_callers_own_parameters_are_apart_a_call_up() {
    run_cross_mode_expect(
        "walk_apart_at_calls_two_down",
        &cell(
            r#"fn outer(walked: vector<integer>, c: Bag) -> text { walk(walked, c) }
            fn test() {
              b = Bag { items: [7, 8, 9] };
              v = [1, 2, 3, 4];
              println("{outer(v, b)}| {b.items}");
            }"#,
        ),
        "1 2 3 4 | [8,9]",
    );
}

/// The first call is apart, the second hands one vector twice: the walk is followed in both.
#[test]
fn one_call_that_shares_keeps_the_walk_followed() {
    run_cross_mode_expect(
        "walk_apart_at_calls_one_shares",
        &cell(
            r#"fn test() {
              b = Bag { items: [7, 8, 9] };
              v = [1, 2, 3, 4];
              r1 = walk(v, b);
              s1 = "{b.items}";
              x = Bag { items: [1, 2, 3, 4] };
              println("{r1}| {s1} / {walk(x.items, x)}| {x.items}");
            }"#,
        ),
        "1 2 3 4 | [8,9] / 1 2 3 4 | [2,3,4]",
    );
}

/// The caller's parameters are one vector a call up: no call of `walk` itself shows it.
#[test]
fn a_caller_handed_one_vector_twice_keeps_the_walk_followed() {
    run_cross_mode_expect(
        "walk_apart_at_calls_shared_a_call_up",
        &cell(
            r#"fn outer(walked: vector<integer>, c: Bag) -> text { walk(walked, c) }
            fn test() {
              x = Bag { items: [1, 2, 3, 4] };
              println("{outer(x.items, x)}| {x.items}");
            }"#,
        ),
        "1 2 3 4 | [2,3,4]",
    );
}

/// The only direct call is apart, and the function also runs as a value handed one vector
/// twice: a function taken as a value is never shown apart.
#[test]
fn a_function_taken_as_a_value_keeps_the_walk_followed() {
    run_cross_mode_expect(
        "walk_apart_at_calls_fn_value",
        &cell(
            r#"fn test() {
              b = Bag { items: [7, 8, 9] };
              v = [1, 2, 3, 4];
              r1 = walk(v, b);
              g = walk;
              x = Bag { items: [1, 2, 3, 4] };
              println("{r1}| {b.items} / {g(x.items, x)}| {x.items}");
            }"#,
        ),
        "1 2 3 4 | [8,9] / 1 2 3 4 | [2,3,4]",
    );
}
