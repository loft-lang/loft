// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @PLN164 C5 (`@FR-O-ViewField`, `@FR-R-ValueRecord`) — a returned record's heap field as a
//! VIEW LEAF: the vector is delivered as a REFERENCE to the place it already lives in, so the
//! record's store and the deep copy into it are gone.
//!
//! `tests/scripts/164-view-field.loft` carries the cells and says the VALUES do not move; the
//! corpus runner runs it with the unit off, which is the record form the values are hand-
//! computed from.  This file carries the structural half, because the values cannot falsify an
//! admission: the copy the record form makes is correct, so every cell passes either way.  What
//! changes is the emitted signature and what the site reads, and that is what is pinned here —
//! together with every DECLINE, so one that quietly stops declining shows up as a failure here
//! rather than as a wrong answer in a consumer.
use std::path::{Path, PathBuf};
use std::process::Command;

const GUARD: &str = "tests/scripts/164-view-field.loft";
/// @PLN164 E-1 — the forward: a function that keeps its record returning an admitted
/// callee's answer writes the tuple into its own buffer.
const FORWARD: &str = "tests/scripts/164-forward-tuple.loft";

fn loft() -> Command {
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.env("LOFT_TIMEOUT", "300")
        .env_remove("LOFT_NO_VIEW_FIELD")
        .env_remove("LOFT_NO_FORWARD_TUPLE");
    cmd
}

/// The cells' values, on both backends and under the store falsifiers: a view leaf is never
/// freed and never read after its place moved.
#[test]
fn the_cells_hold_on_both_backends_under_every_falsifier() {
    let strict: &[(&str, &str)] = &[
        ("LOFT_POISON", "1"),
        ("LOFT_POISON_CLAIM", "1"),
        ("LOFT_STRICT_STORES", "1"),
        ("LOFT_NATIVE_LEAK_CHECK", "1"),
    ];
    for (file, done) in [
        (GUARD, "164-view-field: every cell holds"),
        (FORWARD, "164-forward-tuple: every cell holds"),
    ] {
        // The interpreter and the two `--lean` runs are CLOSED programs, where the IR's tuple
        // carries the view; a plain `--native` is open and runs the writers' own form.
        for backend in [
            &["--interpret"][..],
            &["--native"],
            &["--native", "--lean"],
            &["--native-c", "--lean"],
        ] {
            let mut cmd = loft();
            cmd.args(backend)
                .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join(file));
            for (k, v) in strict {
                cmd.env(k, v);
            }
            let out = cmd.output().expect("spawn loft");
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                out.status.success() && text.contains(done),
                "{file} on {backend:?} did not hold under the falsifiers:\n{text}"
            );
            assert!(
                !text.contains("stores not freed"),
                "{file} on {backend:?} leaked:\n{text}"
            );
        }
    }
}

/// `@FR-R-ValueRecord`, `@FR-H-FreeTwice`, `@FR-F-Ret` — a call's small record carried as a tuple
/// holds no store, so the free that asks "unless it is what the return hands up" leaves with it:
/// where the tuple is a lifted call's, where it is lent to a parameter, and where it is the
/// function's own answer.
// @falsified-at: 224817e754 — `--native --lean` refuses `made_of_a_call` ("a reference expected, a
// Tup(0) found") and `--interpret` stops on `test_a_call_handed_on`, whose answer reads -1 -1 0 1
//   CHANNEL: the program's asserts and the compiler's refusal.
//   ARMED: `--lean` (a closed program) and the interpreter; the plain `--native` keeps the record.
//   WITNESS: the guard reads the tuple's words as a store and frees what they name.
//   HOLDS: `test_the_answer_is_the_tuple`.
#[test]
fn a_tuple_leaves_the_free_that_asks_what_the_return_hands_up() {
    use loft::file_access as fa;
    let dir = std::env::temp_dir().join(format!("loft_tuple_free_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("mkdir");
    let file = dir.join("tuple_free.loft");
    fa::write(&file, TUPLE_FREE).expect("write");
    for backend in [
        &["--interpret"][..],
        &["--native"],
        &["--native", "--lean"],
        &["--native", "--ship"],
    ] {
        let out = loft()
            .args(backend)
            .arg(&file)
            .env("LOFT_POISON", "1")
            .env("LOFT_LEAK_CHECK", "1")
            .env("LOFT_NATIVE_LEAK_CHECK", "1")
            .output()
            .expect("spawn loft");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.status.success() && text.contains("right") && !text.contains("not freed"),
            "{backend:?}:\n{text}"
        );
        assert!(
            !text.contains("does not carry"),
            "{backend:?} fell back to the interpreter:\n{text}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

const TUPLE_FREE: &str = r#"
struct Root { a: integer, b: integer }
struct Leaf { kind: integer, elem: integer, root: Root }
struct C { ok: boolean, root: Root }
struct Named { name: text, b: integer }
struct Flat { kind: integer, b: integer }

fn no_root() -> Root { Root { a: 0, b: 1 } }
fn no_leaf() -> Leaf { Leaf { kind: -1, elem: -1, root: no_root() } }

fn made_of_a_call(n: integer) -> Leaf {
  if n == 9 { return no_leaf(); }
  c = C { ok: true, root: no_root() };
  c.root.b += n;
  if n == 3 { return Leaf { kind: 1, elem: 4, root: c.root }; }
  Leaf { kind: 2, elem: 5, root: c.root }
}

fn ident(v: Named) -> Named { v }
fn no_flat() -> Flat { Flat { kind: -1, b: -1 } }

fn answers_a_tuple(n: integer) -> Flat {
  if n == 9 { return no_flat(); }
  k = ident(Named { name: "a{n}", b: n }).b;
  if n == 3 { return Flat { kind: ident(Named { name: "b{n}", b: n + k }).b, b: 4 }; }
  Flat { kind: k, b: len(ident(Named { name: "cc{n}", b: n }).name) }
}

fn total(r: Root) -> integer { r.a * 10 + r.b }

fn handed_on(n: integer) -> Leaf {
  if n == 9 { return no_leaf(); }
  k = total(no_root()) + n;
  if n == 3 { return Leaf { kind: total(no_root()), elem: k, root: Root { a: k, b: 2 } }; }
  Leaf { kind: k, elem: 5, root: no_root() }
}

fn test_a_part_made_of_a_call() {
  a = made_of_a_call(2); b = made_of_a_call(3); c = made_of_a_call(9);
  assert("{a.kind} {a.elem} {a.root.a} {a.root.b}" == "2 5 0 3", "the tail");
  assert("{b.kind} {b.elem} {b.root.a} {b.root.b}" == "1 4 0 4", "the early return");
  assert("{c.kind} {c.elem} {c.root.a} {c.root.b}" == "-1 -1 0 1", "the call returned");
}

fn test_the_answer_is_the_tuple() {
  a = answers_a_tuple(2); b = answers_a_tuple(3); c = answers_a_tuple(9);
  assert("{a.kind} {a.b} {b.kind} {b.b} {c.kind} {c.b}" == "2 3 6 4 -1 -1", "{a} {b} {c}");
}

fn test_a_call_handed_on() {
  a = handed_on(2); b = handed_on(3); c = handed_on(9);
  assert("{a.kind} {a.elem} {a.root.b}" == "3 5 1", "{a}");
  assert("{b.kind} {b.elem} {b.root.a} {b.root.b}" == "1 4 4 2", "{b}");
  assert("{c.kind}" == "-1", "{c}");
}

fn main() { test_a_part_made_of_a_call(); test_the_answer_is_the_tuple(); test_a_call_handed_on(); println("right"); }
"#;
