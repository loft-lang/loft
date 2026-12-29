// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-WalkPlain` x `@FR-I-Position` x `@FR-F-ParamHeap` (@PLN241 P1a, claim C3) — a `pub`
//! function of a package is called from outside the unit the package is built in.
//!
//! A package with a `loft.toml` is compiled alone, and that one artifact serves every program
//! that uses it.  Here the package calls its own `pub walk` once, with two locals that are
//! apart, and the program calls it with one vector twice.  The package's unit sees only the
//! first call, so it must not show `walk`'s two parameters apart: the walk stays followed in
//! the program's call, standing on 2 when 1 is removed and going on with 3.  A build that took
//! `walk`'s calls as all in view answers `1 2 4 ` there, under `loft --interpret`, which runs
//! the package from its own unit.
//!
//! This is a Rust test because the language suite cannot reach the case: `loft --tests` builds
//! no unit of a package of its own.  The rule's other cells are suite cells under
//! `rules/rewrites/R-WalkPlain/` (@PLN241 P1, P1a).
//!
//! Falsified: on a build whose `Parser::callable_from_outside` answers false, the interpreter
//! answers `1 2 4  | [2,3,4] / 2 3 4  | [3,4]`; the C backend answers right there too.
use loft::file_access as fa;
use std::path::PathBuf;

const LIBRARY: &str = r#"pub struct Bag { pub items: vector<integer> }
pub fn drop_first(c: Bag) { c.items.remove(0); }
pub fn walk(walked: vector<integer>, c: Bag) -> text {
  out = "";
  for n in walked { if n == 2 { drop_first(c); } out += "{n} "; }
  out
}
fn hidden(walked: vector<integer>, c: Bag) -> text {
  out = "";
  for n in walked { if n == 2 { drop_first(c); } out += "{n} "; }
  out
}
pub fn through(c: Bag) -> text { hidden(c.items, c) }
pub fn own_use() -> text {
  b = Bag { items: [7, 8, 9] };
  v = [1, 2, 3, 4];
  walk(v, b)
}
"#;

const PROGRAM: &str = r#"use walklib;
fn main() {
  b = walklib::Bag { items: [1, 2, 3, 4] };
  r1 = walklib::walk(b.items, b);
  s1 = "{b.items}";
  r2 = walklib::through(b);
  println("{r1}| {s1} / {r2}| {b.items} / {walklib::own_use()}");
}
"#;

/// A directory holding the package `walklib` and the program beside it.
fn fixture() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_walk_apart_lib_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("walklib/src")).expect("mkdir");
    fa::write(
        dir.join("walklib/loft.toml"),
        "[package]\nname = \"walklib\"\nversion = \"0.1.0\"\n",
    )
    .expect("manifest");
    fa::write(dir.join("walklib/src/walklib.loft"), LIBRARY).expect("library");
    fa::write(dir.join("p.loft"), PROGRAM).expect("program");
    dir
}

#[test]
fn a_pub_function_the_package_calls_apart_keeps_its_walk_followed() {
    let dir = fixture();
    let want = "1 2 3 4 | [2,3,4] / 2 3 4 | [3,4] / 1 2 3 4 ";
    for backend in ["--interpret", "--native"] {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg(backend)
            .arg(dir.join("p.loft"))
            .arg("--lib")
            .arg(&dir)
            .env("LOFT_TIMEOUT", "120")
            .current_dir(&dir)
            .output()
            .expect("spawn loft");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.trim_end() == want.trim_end(),
            "[{backend}] expected `{want}`:\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-WalkPlain` — a number is not a function.  `x!` hands its line to `n_panic`'s
/// `integer` parameter, and the call-site pass read every integer as a possible function
/// number: a `!` on the line equal to `walk`'s definition number marked `walk` taken as a
/// value, so its walk moved onto the run-time table although every call shows its two
/// parameters apart.  The program puts the `!` on exactly that line; the walk must stay plain.
/// The control takes `walk` as a value for real, which must still move it.
///
/// @falsified-at: 0b055d6793 — the `!` line counted as a function value.
///   CHANNEL: the `LOFT_WALK_LOUD=1` report of `--native-emit` (the walk's placement).
///   WITNESS: `walk on the table: move_param_type_unknown … n_walk` for the hit program.
///   HOLDS: both programs answer `1 2 3 4 [8,9] 5` on both trees and both backends; the
///   control is on the table on both trees.
#[test]
fn a_line_number_equal_to_a_function_number_is_not_a_function_value() {
    let dir = std::env::temp_dir().join(format!("loft_walk_line_number_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("mkdir");
    let head = "struct Bag { items: vector<integer> }\n\
                fn drop_first(c: Bag) { c.items.remove(0); }\n\
                fn walk(walked: vector<integer>, c: Bag) -> text {\n  out = \"\";\n  \
                for n in walked { if n == 2 { drop_first(c); } out += \"{n} \"; }\n  out\n}\n";
    let program = |pad: usize, call: &str| {
        format!(
            "{head}{}fn pick(a: integer?) -> integer {{\n  a!\n}}\n\
             fn main() {{\n  b = Bag {{ items: [7, 8, 9] }};\n  v = [1, 2, 3, 4];\n  \
             {call}\n}}\n",
            "// padding\n".repeat(pad)
        )
    };
    let direct = "println(\"{walk(v, b)}{b.items} {pick(5)}\");";
    let as_value = "f = walk;\n  println(\"{f(v, b)}{b.items} {pick(5)}\");";
    let loft = |args: &[&std::ffi::OsStr], loud: bool| {
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.args(args)
            .env("LOFT_TIMEOUT", "120")
            .env("LOFT_NO_CACHE", "1");
        if loud {
            cmd.env("LOFT_WALK_LOUD", "1");
        }
        cmd.output().expect("spawn loft")
    };
    let os = std::ffi::OsStr::new;
    // `walk`'s definition number, read off the call in the listing.
    let probe = dir.join("probe.loft");
    fa::write(&probe, program(0, direct)).expect("probe");
    let listing =
        String::from_utf8_lossy(&loft(&[os("introspect"), probe.as_os_str()], false).stdout)
            .into_owned();
    let d_nr: usize = listing
        .split("fn=n_walk")
        .next()
        .and_then(|before| before.rsplit("d_nr=").next())
        .and_then(|n| n.split(',').next())
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or_else(|| panic!("no call of n_walk with its d_nr in the listing:\n{listing}"));
    // The head is 7 lines and `fn pick` one more: the `!` lands on line 9 + pad.
    let pad = d_nr.checked_sub(9).expect("walk's number is past the head");
    for (name, call, on_table) in [("hit", direct, false), ("taken", as_value, true)] {
        let prog = dir.join(format!("{name}.loft"));
        let src = program(pad, call);
        assert_eq!(
            src.lines().nth(d_nr - 1).map(str::trim),
            Some("a!"),
            "the `!` must sit on line {d_nr}"
        );
        fa::write(&prog, &src).expect("program");
        let emit = loft(
            &[os("--native-emit"), os("/dev/null"), prog.as_os_str()],
            true,
        );
        let report = String::from_utf8_lossy(&emit.stderr);
        let walked = report
            .lines()
            .any(|l| l.contains("walk on the table") && l.contains("n_walk"));
        assert_eq!(
            walked, on_table,
            "[{name}] `walk`'s loop on the run-time table must be {on_table}:\n{report}"
        );
        for backend in ["--interpret", "--native"] {
            let out = loft(&[os(backend), prog.as_os_str()], false);
            assert_eq!(
                String::from_utf8_lossy(&out.stdout).trim_end(),
                "1 2 3 4 [8,9] 5",
                "[{name} {backend}] {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-WalkPlain` — a number is not a function, wherever it stands in a slot of type
/// `integer`: bound to a variable, in an arm, answered by a `return` or as a body's value, or in
/// an arm handed to an `integer` parameter.  `cap = 4096` in one function took the walk of an
/// unrelated `walk` off its plain step, as soon as `walk` was definition 4096.  The control
/// chooses `walk` in an arm of a function value, which must still move it.
///
/// @falsified-at: d4bafa0dce — each number counted as a function value.
///   CHANNEL: the `LOFT_WALK_LOUD=1` report of `--native-emit` (the walk's placement).
///   WITNESS: `walk on the table: move_param_type_unknown … n_walk` for every form.
///   HOLDS: each program answers `1 2 3 4  [8,9] true`; the control is on the table.
#[test]
fn a_number_in_an_integer_slot_is_not_a_function_value() {
    const HEAD: &str = r#"struct Bag { items: vector<integer> }
fn drop_first(c: Bag) { c.items.remove(0); }
fn walk(walked: vector<integer>, c: Bag) -> text {
  out = "";
  for n in walked { if n == 2 { drop_first(c); } out += "{n} "; }
  out
}
fn still(walked: vector<integer>, c: Bag) -> text { "{len(walked)}{len(c.items)}" }
"#;
    let dir = std::env::temp_dir().join(format!("loft_walk_number_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("mkdir");
    let program = |size: &str, call: &str, number: &str| {
        format!(
            "{HEAD}fn size(on: boolean) -> integer {{ {} }}\n\
             fn main() {{\n  b = Bag {{ items: [7, 8, 9] }};\n  v = [1, 2, 3, 4];\n  \
             on = len(v) == 4;\n  {call}\n  println(\" {{b.items}} {{size(on) > 0}}\");\n}}\n",
            size.replace("NR", number)
        )
    };
    let loft = |args: &[&std::ffi::OsStr], loud: bool| {
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.args(args)
            .env("LOFT_TIMEOUT", "120")
            .env("LOFT_NO_CACHE", "1");
        if loud {
            cmd.env("LOFT_WALK_LOUD", "1");
        }
        cmd.output().expect("spawn loft")
    };
    let os = std::ffi::OsStr::new;
    let direct = "print(walk(v, b));";
    let chosen = "f = if on { walk } else { still };\n  print(f(v, b));";
    let forms = [
        ("bind", "cap = NR; if on { cap += 1; } cap", direct, false),
        (
            "arm",
            "cap = if on { NR } else { 3 }; cap += 1; cap",
            direct,
            false,
        ),
        ("return", "if on { return NR; } 3", direct, false),
        ("tail", "if on { NR } else { 3 }", direct, false),
        ("argument", "max(if on { NR } else { 3 }, 2)", direct, false),
        ("function", "if on { 1 } else { 3 }", chosen, true),
    ];
    for (name, size, call, on_table) in forms {
        // `walk`'s definition number, read off its call in the listing of the same program.
        let probe = dir.join(format!("{name}_probe.loft"));
        fa::write(&probe, program(size, direct, "5")).expect("probe");
        let listing =
            String::from_utf8_lossy(&loft(&[os("introspect"), probe.as_os_str()], false).stdout)
                .into_owned();
        let d_nr: usize = listing
            .split("fn=n_walk")
            .next()
            .and_then(|before| before.rsplit("d_nr=").next())
            .and_then(|n| n.split(',').next())
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or_else(|| {
                panic!("no call of n_walk with its d_nr in the listing:\n{listing}")
            });
        let prog = dir.join(format!("{name}.loft"));
        fa::write(&prog, program(size, call, &d_nr.to_string())).expect("program");
        let emit = loft(
            &[os("--native-emit"), os("/dev/null"), prog.as_os_str()],
            true,
        );
        let report = String::from_utf8_lossy(&emit.stderr);
        let walked = report
            .lines()
            .any(|l| l.contains("walk on the table") && l.contains("n_walk"));
        assert_eq!(
            walked, on_table,
            "[{name}] `walk`'s loop on the run-time table must be {on_table}:\n{report}"
        );
        // The compiled program is one answer for every form; two of them are enough to compile.
        let compiled = matches!(name, "bind" | "function");
        for backend in ["--interpret", "--native"]
            .into_iter()
            .filter(|b| compiled || *b == "--interpret")
        {
            let out = loft(&[os(backend), prog.as_os_str()], false);
            assert_eq!(
                String::from_utf8_lossy(&out.stdout).trim_end(),
                "1 2 3 4  [8,9] true",
                "[{name} {backend}] {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    let _ = fa::remove_dir_all(&dir);
}
