// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @PLN251 O5 (`@FR-F-Order`) — every driver's final walk starts with no body read.
//!
//! Under the mention walk a body is read ahead of the item that mentions it, and the walk
//! steps over it when it gets there.  Pass 2 is a walk of its own: it starts from nothing
//! read, or it steps over every body pass 1 read and leaves them unwritten.  `parse_main`
//! starts it in `reparse_main`; the other drivers — `parse_str` (the `code!` harness, the
//! REPL, `loft debug`) and `parse_source` — flip to pass 2 themselves, and each calls
//! `begin_walk` there.  This program mentions two functions below the one that calls them;
//! each driver must run it and answer the hand-computed value.
//!
//! Its own test binary: the walk order is read once per process, so the switch is set before
//! the first parse.
//!
//! @falsified-at: d1c35f6d76 — `parse_str` under the switch: `Incorrect var … versus … on
//!   n_caller` at code generation (`tests/dispatch_reentry.rs` hit the same).

use loft::compile::byte_code;
use loft::parser::Parser;
use loft::scopes;
use loft::state::State;

/// caller(4): a = 5, v = [5, 10], total(v) = 15, below(5) = 14 → 29.
const SRC: &str = r#"
fn caller(n: integer) -> integer {
  a = n + 1;
  v = [a, a * 2];
  total(v) + below(a)
}

fn total(v: vector<integer>) -> integer {
  s = 0;
  for x in v {
    s += x;
  }
  s
}

fn below(x: integer) -> integer {
  y = x * 3;
  y - 1
}

pub fn test() {
  got = caller(4);
  assert(got == 29, "caller(4) answers {got}");
}
"#;

fn run(parse: impl FnOnce(&mut Parser)) {
    let mut p = Parser::new();
    p.parse_dir("default", true, false).expect("stdlib");
    parse(&mut p);
    assert!(
        p.diagnostics.level() < loft::diagnostics::Level::Warning,
        "the program parses clean: {:?}",
        p.diagnostics.lines()
    );
    scopes::check(&mut p.data, &mut p.database);
    let mut state = State::new(p.database.clone());
    byte_code(&mut state, &mut p.data);
    state.execute("test", &p.data);
    if let Some(err) = state.database.runtime_error.take() {
        panic!("{}", err.message);
    }
}

#[test]
fn every_driver_walks_the_final_pass_from_nothing_read() {
    // SAFETY: set before any parse or thread of this process reads the environment.
    unsafe { std::env::set_var("LOFT_WALK_ORDER", "mention") };
    run(|p| p.parse_str(SRC, "<walk-drivers>", false));
    run(|p| {
        p.parse_source(SRC, "<walk-drivers>", false);
    });
}
