// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! The 64 KiB stack frame (`loft::limits::frame_too_large`): a function whose parameters,
//! variables and pending values fit in 64 KiB runs, and one past it is refused with one
//! `error:` naming the function — on both backends, never an internal compiler error and
//! never a wrong answer.  The refusal is met after the parser (the slot layout, the code
//! generator), so it is pinned here through the binary rather than as an `@EXPECT_ERROR`
//! script, which the in-process runners compile without the CLI's panic hook.
//!
//! A 300-element integer tuple takes 2400 bytes: 26 of them fit in a frame, 27 (64 800
//! bytes, plus the return slot and the running total) do not.
use loft::file_access as fa;
use std::path::PathBuf;
use std::process::Output;

const REFUSAL: &str = "`main` needs more than 64 KiB of stack";

fn tuple_type() -> String {
    format!("({})", vec!["integer"; 300].join(", "))
}

fn tuple_literal() -> String {
    let items: Vec<String> = (1..=300).map(|i| i.to_string()).collect();
    format!("({})", items.join(", "))
}

/// `n` locals, each a 300-element tuple `(1, 2, …, 300)`; prints `Σ v_k.(k)` = `Σ (k + 1)`.
fn locals(n: usize) -> String {
    let t = tuple_literal();
    let mut s = String::from("fn main() {\n");
    for k in 0..n {
        s += &format!("  v{k} = {t};\n");
    }
    s += "  t = 0;\n";
    for k in 0..n {
        s += &format!("  t += v{k}.{k};\n");
    }
    s + "  println(\"{t}\");\n}\n"
}

/// `f(t, f(t, … f(t, 0)))` nested `n` deep, each call adding `t.1` = 2: prints `2 n`.  Every
/// outer call holds its tuple argument on the stack while the inner one runs.
fn nested_calls(n: usize) -> String {
    let mut e = String::from("0");
    for _ in 0..n {
        e = format!("f(t, {e})");
    }
    format!(
        "fn f(a: {}, b: integer) -> integer {{ a.1 + b }}\nfn main() {{\n  t = {};\n  println(\"{{{e}}}\");\n}}\n",
        tuple_type(),
        tuple_literal()
    )
}

fn run(tag: &str, src: &str, backend: &str) -> Output {
    run_with(tag, src, backend, &[])
}

fn run_with(tag: &str, src: &str, backend: &str, env: &[(&str, &str)]) -> Output {
    let path = std::env::temp_dir().join(format!("loft_limits_{}_{tag}.loft", std::process::id()));
    fa::write(&path, src).expect("write probe");
    let out = loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")))
        .args([backend, path.to_str().unwrap()])
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_ERRORS", "compact")
        .envs(env.iter().copied())
        .output()
        .expect("spawn loft");
    let _ = fa::remove_file(&path);
    out
}

fn assert_prints(tag: &str, src: &str, backend: &str, expected: &str) {
    let out = run(tag, src, backend);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.trim() == expected,
        "{tag} {backend}: expected `{expected}`, exit {:?}\nstdout: {stdout}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn assert_refused(tag: &str, src: &str, backend: &str) {
    let out = run(tag, src, backend);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(loft::exit_code::REFUSED),
        "{tag} {backend}: exit\nstderr: {stderr}"
    );
    assert_eq!(
        stderr.matches(REFUSAL).count(),
        1,
        "{tag} {backend}: one refusal\n{stderr}"
    );
    assert!(
        !stderr.contains("internal compiler error"),
        "{tag} {backend}: {stderr}"
    );
    assert!(out.stdout.is_empty(), "{tag} {backend}: ran anyway");
}

#[test]
fn variables_up_to_64_kib_run_and_past_it_are_refused() {
    // Σ_{k<26} (k + 1) = 351.
    assert_prints("locals26", &locals(26), "--interpret", "351");
    for backend in ["--interpret", "--native"] {
        assert_refused("locals27", &locals(27), backend);
    }
}

#[test]
fn values_pending_in_nested_calls_up_to_64_kib_run_and_past_it_are_refused() {
    for backend in ["--interpret", "--native"] {
        assert_prints("calls26", &nested_calls(26), backend, "52");
        assert_refused("calls27", &nested_calls(27), backend);
        // 40 deep is where the position wrapped and the interpreter printed 54.
        assert_refused("calls40", &nested_calls(40), backend);
    }
}

/// `width` integers a tuple, `n - 1` such locals beside the running total — the `wide` function
/// of `tests/scripts/the-variable-limit-arrives-before-the-frame-cap.loft` at count `n`.
fn wide(n: usize, width: usize) -> String {
    let mut s = String::from("fn main() {\n");
    for i in 0..n - 1 {
        let items: Vec<String> = (0..width).map(|j| (i + j).to_string()).collect();
        s += &format!("  v{i} = ({});\n", items.join(", "));
    }
    s += "  t = 0;\n";
    for i in 0..n - 1 {
        s += &format!("  t += v{i}.{};\n", width - 1);
    }
    s + "  println(\"{t}\");\n}\n"
}

/// Lowered limits (`LOFT_LIMIT`, `LOFT_FRAME_LIMIT` — `loft::limits::Limits`) keep the relation
/// the real ones have: at a count of 30 and 30 × 218 bytes, 29 tuples of 27 integers fit and 28
/// integers a tuple are the frame refusal, naming the lowered cap.  Σ_{i<29} (i + 26) = 1160.
#[test]
fn lowered_limits_refuse_one_integer_more() {
    let env = [("LOFT_LIMIT", "30"), ("LOFT_FRAME_LIMIT", "6540")];
    for backend in ["--interpret", "--native"] {
        let out = run_with("wide27", &wide(30, 27), backend, &env);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.trim() == "1160",
            "wide27 {backend}: exit {:?}\nstdout: {stdout}\nstderr: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let out = run_with("wide28", &wide(30, 28), backend, &env);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(loft::exit_code::REFUSED),
            "wide28 {backend}: exit\nstderr: {stderr}"
        );
        assert_eq!(
            stderr
                .matches("`main` needs more than 6540 bytes of stack")
                .count(),
            1,
            "wide28 {backend}: one refusal naming the lowered cap\n{stderr}"
        );
        assert!(out.stdout.is_empty(), "wide28 {backend}: ran anyway");
    }
}

/// A chain of `else if` nests one tree level per arm and no level of depth, so what bounds it is
/// the tree the passes after the parser hold (`loft::limits::TREE_DEPTH`): the whole range the
/// parser lets through runs on both backends.
#[test]
fn a_chain_of_else_if_the_parser_takes_runs_on_both_backends() {
    let arms: Vec<String> = (0..1150)
        .map(|i| format!("if x == {} {{ {i} }}", i + 10))
        .collect();
    let src = format!(
        "fn main() {{\n  x = 1159;\n  y = {} else {{ 7 }};\n  println(\"{{y}}\");\n}}\n",
        arms.join(" else ")
    );
    for backend in ["--interpret", "--native"] {
        assert_prints("else_if1150", &src, backend, "1149");
    }
}
