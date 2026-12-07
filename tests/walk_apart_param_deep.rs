// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-I-Position` x `@FR-F-ParamHeap` (loft#2779) — a walk over one parameter is followed
//! when a callee changes the same vector through ANOTHER parameter, however deep under that
//! parameter the vector sits.  A callee's summary keeps a place only as deep as the deepest
//! walked place of the program, so each cell is a program of its own whose only walk is of a
//! parameter (depth 0) while the change is one field down: the summary must still say that
//! something under the parameter changes.  A plain step answers `1 2 4` in the removals and
//! never ends in the insert.  Both backends, exact output.

mod common;
extern crate loft;

use common::cross_mode::run_cross_mode_expect;

/// The cell around one callee: `walked` and `c.items` are one vector; at 2 the callee runs.
fn cell(callees: &str, call: &str) -> String {
    format!(
        r#"
        struct Ctx {{ items: vector<integer>, tag: integer }}
        {callees}
        fn f(walked: vector<integer>, c: Ctx) -> text {{
          out = "";
          for n in walked {{ if n == 2 {{ {call} }} out += "{{n}} "; }}
          out
        }}
        fn test() {{
          c = Ctx {{ items: [1, 2, 3, 4], tag: 0 }};
          v = &c.items;
          r = f(v, c);
          println("{{r}}| {{c.items}}");
        }}
        "#
    )
}

/// The walk stands on 2 when 1 is removed and goes on with 3.
#[test]
fn a_callee_removes_through_the_other_parameter() {
    run_cross_mode_expect(
        "walk_apart_param_deep_remove",
        &cell("fn drop_one(c: Ctx) { c.items.remove(0); }", "drop_one(c);"),
        "1 2 3 4 | [2,3,4]",
    );
}

/// The removal is two calls down: the summary passes through `mid`.
#[test]
fn a_callee_of_a_callee_removes_through_the_other_parameter() {
    run_cross_mode_expect(
        "walk_apart_param_deep_remove_twice_down",
        &cell(
            "fn drop_one(c: Ctx) { c.items.remove(0); }\n        fn mid(c: Ctx) { drop_one(c); }",
            "mid(c);",
        ),
        "1 2 3 4 | [2,3,4]",
    );
}

/// An insert ahead of the walk's element: the walk goes on with 3, and ends.
#[test]
fn a_callee_inserts_through_the_other_parameter() {
    run_cross_mode_expect(
        "walk_apart_param_deep_insert",
        &cell("fn ins(c: Ctx) { c.items.insert(0, 7); }", "ins(c);"),
        "1 2 3 4 | [7,1,2,3,4]",
    );
}
