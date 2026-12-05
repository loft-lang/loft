// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-Transient` over a tuple answered by a choice — the pins.  A function answering a tuple
//! with a heap member from an `if` or a `match` builds the record in each arm, and the choice
//! answers it; a site that only reads the result calls the transient twin, as a struct's site
//! does.  The suite cell `rewrites/R-Transient/a-tuple-answered-by-a-choice-reads-as-built.loft`
//! checks the values on both backends; this checks the FORM, by function, so a twin that stops
//! being taken (or is taken where the result escapes) is named.
use loft::file_access as fa;
use std::path::PathBuf;

const PROGRAM: &str = r#"
fn pick(i: integer) -> (text, integer) { if i % 2 == 0 { ("ab", i) } else { ("abc", i) } }
fn three(i: integer) -> (text, integer) {
  match i % 3 { 0 => ("a", i), 1 => ("bb", i), _ => ("ccc", i) }
}
fn destructured() -> integer {
  t = 0;
  for i in 0..10 { (s, n) = pick(i); t += len(s) + n; }
  t
}
fn projected() -> integer {
  t = 0;
  for i in 0..10 { x = pick(i); t += len(x.0) + x.1; }
  t
}
fn matched() -> integer {
  t = 0;
  for i in 0..9 { x = three(i); t += len(x.0) + x.1; }
  t
}
fn handed(i: integer) -> (text, integer) { pick(i) }
fn main() {
  (s, n) = handed(3);
  println("{destructured()} {projected()} {matched()} {s} {n}");
}
"#;

fn emit() -> String {
    let dir = std::env::temp_dir().join(format!("loft_transient_tuple_{}", std::process::id()));
    let _ = fa::create_dir_all(&dir);
    let src = dir.join("p.loft");
    fa::write(&src, PROGRAM).expect("write the program");
    let out = dir.join("p.c");
    let run = loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")))
        .arg("--ship")
        .arg("--native")
        .arg("--native-emit")
        .arg(&out)
        .arg(&src)
        .env("LOFT_TIMEOUT", "120")
        .output()
        .expect("spawn loft --native-emit");
    assert!(
        fa::exists(&out),
        "no C emitted (exit {:?}): {}",
        run.status,
        String::from_utf8_lossy(&run.stderr)
    );
    let c = fa::read_to_string(&out).expect("read the emitted C");
    let _ = fa::remove_dir_all(&dir);
    c
}

/// The body of the C function that holds loft function `name`'s code: its `__fr` body where the
/// function is framed, else the function itself.
fn body<'a>(c: &'a str, name: &str) -> &'a str {
    for head in [
        format!(" n_{name}__fr(loft_cx *cx"),
        format!(" n_{name}(loft_cx *cx"),
    ] {
        let mut from = 0;
        while let Some(at) = c[from..].find(&head) {
            let start = from + at;
            let line_end = c[start..].find('\n').map_or(c.len(), |e| start + e);
            if c[start..line_end].trim_end().ends_with('{') {
                let end = c[line_end..]
                    .find("\n}\n")
                    .map_or(c.len(), |e| line_end + e);
                return &c[start..end];
            }
            from = line_end;
        }
    }
    panic!("no definition of n_{name} in the emitted C");
}

#[test]
fn a_tuple_answered_by_a_choice_has_a_transient_twin_its_readers_call() {
    let c = emit();
    for twin in ["n_pick__tr0r", "n_three__tr0r"] {
        assert!(
            c.contains(&format!("{twin}__in(loft_cx *cx"))
                || c.contains(&format!("{twin}(loft_cx *cx")),
            "`{twin}` is not emitted: the choice in its function declined"
        );
    }
    for (reader, twin) in [
        ("destructured", "n_pick__tr0r("),
        ("projected", "n_pick__tr0r("),
        ("matched", "n_three__tr0r("),
    ] {
        assert!(
            body(&c, reader).contains(twin),
            "`{reader}` only reads the tuple but does not call `{twin}…)`:\n{}",
            body(&c, reader)
        );
    }
    // A result handed up by a function whose own caller only reads it stays transient through
    // the chain: that function's twin answers the callee's twin (`n_pick__tr2r`, the buffer
    // parameter transient too), never the store-building `n_pick`.  A site that KEEPS a result
    // calls the twin and materialises the value where it keeps it, which the suite cell checks.
    let handed = body(&c, "handed__tr0r__in");
    assert!(
        handed.contains("n_pick__tr2r(") && !handed.contains("n_pick(cx"),
        "`handed`'s twin must answer `pick`'s twin:\n{handed}"
    );
}
