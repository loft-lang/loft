// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @PLN253 — a written place, or a walk, whose list a function of another file moves: its file asks
//! the file that owns the function for the form that follows the place (`@FR-E-Place`,
//! `loft::program_asks`).  Each program answers the same when it is built whole, when a first build cuts
//! its files apart, and when every library file is built by a job of its own, and the last two write
//! the same C.  A state that saw edits holds what a fresh one does (`@FR-F-Order`).
//!
//! @falsified-at: 1e20e39a14 — the cut of the matrix and the edits are refused.
//!   CHANNEL: the per-file trace; the program's output; the stored units and asks.
//!   WITNESS: `per-file: refused (a written place whose list a function of another file moves …)`.
//!   HOLDS: the whole build, which comes first and answers right there.

use loft::file_access as fa;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const LOW: &str = "pub struct Row { pub n: integer }
pub struct Hall { pub rows: vector<Row>, pub halls: vector<Hall> }
pub fn hall(k: integer) -> Hall { Hall { rows: [Row { n: k }, Row { n: k + 1 }], halls: [] } }
pub fn push(h: Hall) -> integer { h.rows.insert(0, Row { n: 500 }); 7 }
pub fn drop_at(h: Hall, k: integer) -> integer { h.rows.remove(k); 7 }
pub fn swap(h: Hall) -> integer { h.halls.insert(0, hall(70)); 7 }
pub fn calm(h: Hall) -> integer { h.rows[0]!.n }
";

const MID: &str = "use low;
pub fn via(h: low::Hall) -> integer { low::push(h) + 1 }
pub fn via_child(h: low::Hall) -> integer { low::push(h.halls[0]!) + 1 }
";

/// `down` and `up` call each other, each in a file of its own.
const RING: &str = "use low;
use ringb;
pub fn down(h: low::Hall, depth: integer) -> integer {
  if depth == 0 { h.rows.insert(0, low::Row { n: 600 }); return 7; }
  ringb::up(h.halls[0]!, depth - 1)
}
pub fn again(h: low::Hall, depth: integer) -> integer {
  if depth == 0 { return low::push(h); }
  for r in h.rows { if r.n == 11 { _ = again(h, depth - 1); r.n = 50 + depth; } }
  8
}
pub fn round(h: low::Hall, depth: integer) -> integer {
  if depth == 0 { return low::push(h); }
  for r in h.rows { if r.n == 11 { _ = ringb::back(h, depth); r.n = 60 + depth; } }
  8
}
";

const RINGB: &str = "use low;
use ring;
pub fn up(h: low::Hall, depth: integer) -> integer { ring::down(h, depth) }
pub fn back(h: low::Hall, depth: integer) -> integer { ring::round(h, depth - 1) }
";

/// `main.loft`: `body` stands between a hall of halls, whose lists hold `10,11`, `20,21` and `30,31`,
/// and the end of `main`.
fn program(body: &str) -> String {
    format!(
        "use low;
use mid;
use ring;
fn show(l: vector<low::Row>) -> text {{ \"{{[for r in l {{ r.n }}]}}\" }}
fn deep() -> low::Hall {{
  h = low::hall(10);
  h.halls += [low::hall(20)];
  h.halls[0]!.halls += [low::hall(30)];
  h
}}
fn main() {{
  x = deep();
  _ = mid::via(x) + ring::down(x, 0);
  h = deep();
{body}
  println(\"end {{show(h.rows)}}\");
}}
"
    )
}

/// Each place and its answer by hand: the write lands on the element the program named, wherever the
/// call left it, and nowhere where the call removed it.
const PLACES: &[(&str, &str)] = &[
    (
        "h.rows[0]!.n = low::push(h) + 50; println(\"a {show(h.rows)}\");",
        "a [500,57,11]",
    ),
    (
        "h = deep(); h.rows[1]!.n = low::drop_at(h, 0) + 50; println(\"b {show(h.rows)}\");",
        "b [57]",
    ),
    (
        "h = deep(); h.rows[1]!.n = low::calm(h) + 50; println(\"c {show(h.rows)}\");",
        "c [10,60]",
    ),
    (
        "h = deep(); h.rows[0]!.n = mid::via(h) + 50; println(\"d {show(h.rows)}\");",
        "d [500,58,11]",
    ),
    (
        "h = deep(); h.halls[0]!.rows[0]!.n = mid::via_child(h) + 50; \
         println(\"e {show(h.halls[0]!.rows)}\");",
        "e [500,58,21]",
    ),
    (
        "h = deep(); h.halls[0]!.rows[0]!.n = low::swap(h) + 50; \
         println(\"f {show(h.halls[1]!.rows)} {show(h.halls[0]!.rows)}\");",
        "f [57,21] [70,71]",
    ),
    (
        "h = deep(); h.rows[0]!.n = ring::down(h, 0) + 50; println(\"g {show(h.rows)}\");",
        "g [600,57,11]",
    ),
    (
        "h = deep(); h.halls[0]!.rows[1]!.n = ring::down(h, 1) + 50; \
         println(\"h {show(h.halls[0]!.rows)}\");",
        "h [600,20,57]",
    ),
    // A function that calls itself inside its own walk, and two that do so through each other: the
    // forms of their forms come to an end.
    (
        "h = deep(); _ = ring::again(h, 1); println(\"y {show(h.rows)}\");",
        "y [500,10,51]",
    ),
    (
        "h = deep(); _ = ring::round(h, 1); println(\"z {show(h.rows)}\");",
        "z [500,10,61]",
    ),
    (
        "h = deep(); for r in h.rows { if r.n == 11 { _ = low::push(h); r.n = 70; } } \
         println(\"w {show(h.rows)}\");",
        "w [500,10,70]",
    ),
    (
        "h = deep(); h.halls[0]!.halls[0]!.rows[0]!.n = ring::down(h, 2) + 50; \
         println(\"i {show(h.halls[0]!.halls[0]!.rows)}\");",
        "i [600,57,31]",
    ),
    (
        "h = deep(); met = 0; for r in h.rows { met += r.n; if r.n == 10 { _ = low::drop_at(h, 0); } } \
         println(\"j {met} {show(h.rows)}\");",
        "j 21 [11]",
    ),
];

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loft-asks-{name}-{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("scratch");
    for (file, text) in [("low", LOW), ("mid", MID), ("ring", RING), ("ringb", RINGB)] {
        fa::write(dir.join(format!("lib/{file}.loft")), text).expect("a source");
    }
    dir
}

/// Runs `main.loft` of `dir` under `env`: whether it succeeded, what it printed and what it reported.
fn build(dir: &Path, env: (&str, &str)) -> (bool, Vec<String>, String) {
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .current_dir(dir)
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_STRICT_STORES", "1")
        .env("LOFT_TRACE_PER_FILE", "1")
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_PER_FILE", "1")
        .env(env.0, env.1)
        .args(["--native", "--lib", "lib", "main.loft"])
        .output()
        .expect("loft runs");
    let said = String::from_utf8_lossy(&out.stdout);
    (
        out.status.success(),
        said.lines().map(str::to_string).collect(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

/// [`build`] of a program that is right and never refused.
fn run(dir: &Path, env: (&str, &str)) -> Vec<String> {
    let (ok, said, err) = build(dir, env);
    assert!(
        ok && !err.contains("per-file: refused"),
        "{env:?}: {said:?}\n{err}"
    );
    said
}

fn state(dir: &Path) -> PathBuf {
    dir.join(".loft/per-file/main")
}

/// The stored C units by the file they are of, and what the files ask and answer.
fn stored(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (part, end) in [("units", ".c"), ("hdr", "asks")] {
        for path in fa::read_dir(state(dir).join(part)).expect("the state") {
            let name = fa::file_name(&path).expect("a name");
            if name.ends_with(end) {
                // A unit's name ends in what it was generated from besides its source.
                let key = name.split('-').next().unwrap_or(&name).to_string();
                out.insert(key, fa::read_to_string(&path).expect("a stored text"));
            }
        }
    }
    out
}

/// Every place of [`PLACES`], in the three builds.
#[test]
fn a_form_is_asked_of_the_file_that_owns_the_function() {
    let dir = scratch("places");
    let body: Vec<&str> = PLACES.iter().map(|p| p.0).collect();
    fa::write(dir.join("main.loft"), program(&body.join("\n"))).expect("the program");
    let mut want: Vec<String> = PLACES.iter().map(|p| p.1.to_string()).collect();
    want.push("end [11]".to_string());
    assert_eq!(run(&dir, ("LOFT_PER_FILE", "0")), want, "built whole");
    assert_eq!(run(&dir, ("LOFT_C_REFUSE", "none")), want, "cut apart");
    let cut = stored(&dir);
    assert!(
        cut["program.asks"].contains("ask low\tn_push\t"),
        "{}",
        cut["program.asks"]
    );
    // The walk of the program's own file is asked for as a walk.
    assert!(
        cut["program.asks"]
            .lines()
            .any(|l| l.starts_with("ask low\tn_push\t") && l.contains("\twalk\t")),
        "{}",
        cut["program.asks"]
    );
    assert_eq!(run(&dir, ("LOFT_C_REFUSE", "nobody")), want, "each alone");
    let alone = stored(&dir);
    for (file, text) in &cut {
        let first = text.lines().zip(alone[file].lines()).find(|(a, b)| a != b);
        assert!(text == &alone[file], "{file}: first at {first:?}");
    }
    assert_eq!(cut.len(), alone.len());
    let _ = fa::remove_dir_all(&dir);
}

/// One state that sees the program and the file below it change: no ask, two, one through a file in
/// between, another answer of the file at the end, which its caller's text says nothing of, and none
/// again.  After each edit it holds the units, asks and answers a fresh state does.
#[test]
fn a_state_that_saw_edits_holds_what_a_fresh_one_does() {
    let dir = scratch("edits");
    let chain = PLACES[3].0;
    let twice = LOW.replace(
        "h.rows.insert(0, Row { n: 500 }); 7",
        "h.rows.insert(0, Row { n: 500 }); h.rows.insert(0, Row { n: 501 }); 7",
    );
    let still = LOW.replace(
        "h.rows.insert(0, Row { n: 500 }); 7",
        "h.rows[0]!.n * 0 + 7",
    );
    let steps = [
        ("none", LOW, "".to_string(), vec!["end [10,11]"]),
        (
            "two",
            LOW,
            format!("{}\n{}", PLACES[0].0, PLACES[1].0),
            vec!["a [500,57,11]", "b [57]", "end [57]"],
        ),
        (
            "chain",
            LOW,
            chain.to_string(),
            vec!["d [500,58,11]", "end [500,58,11]"],
        ),
        (
            "other answer",
            &twice,
            chain.to_string(),
            vec!["d [501,500,58,11]", "end [501,500,58,11]"],
        ),
        (
            "moves nothing",
            &still,
            chain.to_string(),
            vec!["d [58,11]", "end [58,11]"],
        ),
        ("none again", LOW, String::new(), vec!["end [10,11]"]),
    ];
    for (step, low, body, want) in steps {
        let fresh = scratch("edits-fresh");
        for d in [&dir, &fresh] {
            fa::write(d.join("lib/low.loft"), low).expect("the file below");
            fa::write(d.join("main.loft"), program(&body)).expect("the program");
        }
        assert_eq!(run(&dir, ("LOFT_C_REFUSE", "none")), want, "{step}: edited");
        assert_eq!(
            run(&fresh, ("LOFT_C_REFUSE", "none")),
            want,
            "{step}: fresh"
        );
        let (had, new) = (stored(&dir), stored(&fresh));
        for (file, text) in &new {
            // What a file answers without a form may stay from an edit before.
            let kept = |t: &str| -> Vec<String> {
                let forms = |l: &&str| !(l.starts_with("give") && l.contains("\t-"));
                t.lines().filter(forms).map(str::to_string).collect()
            };
            assert_eq!(kept(&had[file]), kept(text), "{step}: {file}");
        }
        let _ = fa::remove_dir_all(&fresh);
    }
    let _ = fa::remove_dir_all(&dir);
}
