// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-M-Absent` (@C210) — an absent subject matches a `null` arm, else `_`, and no value
//! arm, for every kind of subject; arms for every value of `τ` leave the absent one, so over a
//! `τ?` with no `null` arm and no `_` the match answers null.  One program on both backends,
//! every answer computed by hand, and an EMPTY warning stream: a `boolean?` match with `true`,
//! `false` and `null` arms is complete, so it is typed `text` and warns nothing.  The language
//! suite's cells for the rule are `rules/matching/M-Absent/`.
use std::path::PathBuf;

fn loft() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

const PROGRAM: &str = r#"
struct R { n: integer }
enum E { A, B { k: integer } }

fn vec_null_last(v: vector<integer>?) -> text {
  match v { [] => "empty", [x, ..rest] => "has {x}+{len(rest)}", null => "absent" }
}
fn vec_wild(v: vector<integer>?) -> text { match v { [] => "empty", [x] => "one {x}", _ => "other" } }
fn bool_null_first(b: boolean?) -> text { match b { null => "absent", false => "n", true => "y" } }
fn bool_null_between(b: boolean?) -> text { match b { false => "n", null => "absent", true => "y" } }
fn bool_wild(b: boolean?) -> text { match b { true => "y", _ => "other" } }
fn rec_null_last(r: R?) -> text { match r { R { n } => "r {n}", null => "absent" } }
fn enum_null_last(e: E?) -> text { match e { A => "a", B { k } => "b {k}", null => "absent" } }
fn by_enum(e: E?) -> integer? { match e { A => 1, B { k } => k } }
fn by_vector(v: vector<integer>?) -> text? { match v { [] => "empty", [x, .._] => "has {x}" } }
fn by_boolean(b: boolean?) -> text? { match b { true => "y", false => "n" } }

fn main() {
  println("{vec_null_last(null)} {vec_null_last([])} {vec_null_last([7, 1])}");
  println("{vec_wild(null)} {vec_wild([])} {vec_wild([4])}");
  println("{bool_null_first(null)} {bool_null_first(false)} {bool_null_first(true)}");
  println("{bool_null_between(null)} {bool_null_between(false)} {bool_null_between(true)}");
  println("{bool_wild(null)} {bool_wild(false)} {bool_wild(true)}");
  println("{rec_null_last(null)} {rec_null_last(R { n: 3 })}");
  println("{enum_null_last(null)} {enum_null_last(A)} {enum_null_last(B { k: 2 })}");
  println("{by_enum(null) == null} {by_enum(B { k: 5 })}");
  println("{by_vector(null) == null} {by_vector([])} {by_vector([3, 4])}");
  println("{by_boolean(null) == null} {by_boolean(false)} {by_boolean(true)}");
}
"#;

/// Each line by hand: a `null` arm takes the absent subject wherever it stands, `_` takes it
/// where no `null` arm is written, and no value arm (`[]`, `false`, `R { n }`, a variant)
/// takes it; with neither, the match answers null.
const EXPECTED: &str = "absent empty has 7+1
other empty one 4
absent n y
absent n y
other other y
absent r 3
absent a b 2
true 5
true empty has 3
true n y
";

/// @falsified-at: eb6c43efab — the control refuses the program: a `null` arm after `[]` and
///   `[x, ..rest]` (*"match on vector is not exhaustive"*), and one after a struct pattern over
///   an `R?` (*"this pattern matches every R"*).  CHANNEL: stdout and the warning lines of
///   stderr.  HOLDS: the present values on every line.
#[test]
fn an_absent_subject_matches_only_a_null_arm_or_the_wildcard() {
    let dir = std::env::temp_dir().join(format!("loft_match_absent_{}", std::process::id()));
    let _ = loft::file_access::remove_dir_all(&dir);
    loft::file_access::create_dir_all(&dir).expect("scratch");
    let file = dir.join("absent.loft");
    loft::file_access::write(&file, PROGRAM).expect("program");
    for backend in ["--interpret", "--native"] {
        let out = loft::platform::process::harness_command(loft())
            .arg(backend)
            .arg(&file)
            .env("LOFT_TIMEOUT", "300")
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("failed to invoke loft binary");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout == EXPECTED,
            "{backend}: the answers\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        let warnings: Vec<&str> = stderr
            .lines()
            .filter(|l| l.starts_with("warning"))
            .collect();
        assert!(
            warnings.is_empty(),
            "{backend}: a complete match warns nothing: {warnings:#?}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}
