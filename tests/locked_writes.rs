// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-Const-Foreign` and `@C179` — read-only data is protected when the program is BUILT.
//! Bytes the program does not own (`file_map`) are value-const, so a write to them is refused
//! before the program runs, on both backends.  The run-time lock an author could set,
//! `x#lock = …`, is removed (@C179): writing it, or reading it, is an error that says to
//! declare the value `const` instead — and a `const` value's every write is refused when the
//! program is built.
//!
//! A value `expose` hands a host is pinned until `release`, and not writing it meanwhile is the
//! PROGRAM's contract (@C179): a release build does not test it, so a write lands (and one that
//! grows or clears a vector or a text may move bytes the host reads); the interpreter and the C
//! verify build (`-DLOFT_VERIFY`) refuse it with the cure.  One cell per kind of write: a field,
//! a push, an insert, a clear and a text append.  When the program is built, the `exposed-write`
//! warning names each such write a function makes itself, so a library that misuses `expose`
//! hears it from its own build.
//!
//! @falsified-at: c8ccf70527 — the build before the removal: `d#lock = true` and `v#lock`
//!   compiled, so both removal cells ran.
//! @falsified-at: 94e5b5d561 — the build before the release write test was retired: `--native`
//!   stopped at each write into the exposed value, so the release cell read no answer line.  The
//!   verify cell's unit built WITHOUT `-DLOFT_VERIFY` wrote all five (the release cell's lines),
//!   so its refusal comes from the verify build alone.
//! @falsified-at: ded989348c — the build before the `exposed-write` lint: the warned cell read
//!   no warning line where it asks for six.

use loft::file_access as fa;

fn loft_bin() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

/// Run `source` from a fresh directory; answers (stdout, stderr, exit code).
fn run(name: &str, source: &str, backend: &str) -> (String, String, i32) {
    let dir = std::env::temp_dir().join(format!(
        "loft_locked_{name}_{}_{}",
        backend.trim_start_matches('-'),
        std::process::id()
    ));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("create tempdir");
    let script = dir.join(format!("{name}.loft"));
    fa::write(&script, source).expect("write script");
    let out = loft::platform::process::harness_command(loft_bin())
        .arg(backend)
        .arg(&script)
        .current_dir(&dir)
        .env("LOFT_TIMEOUT", "240")
        .output()
        .expect("invoke loft");
    let _ = fa::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// Bytes the program does not own: the write is refused before the program runs.
const FOREIGN: &str = r#"fn main() {
  src: vector<u8> = [1, 2, 3];
  assert(write_bytes("locked_fm.tmp", src), "write");
  m = file_map("locked_fm.tmp") ?? [];
  m += [4 as u8];
  println("reached {m}");
}
"#;

/// `x#lock`, set or read: an error naming the cure, before anything runs.
const REMOVED: [(&str, &str); 2] = [
    (
        "set",
        "struct D { n: integer }\nfn main() {\n  println(\"RAN\");\n  d = D { n: 1 };\n  \
         d#lock = true;\n  println(\"{d.n}\");\n}\n",
    ),
    (
        "read",
        "fn main() {\n  println(\"RAN\");\n  v = [1, 2];\n  if v#lock { println(\"locked\"); }\n}\n",
    ),
];

fn refused_when_built(backend: &str) {
    let (stdout, stderr, code) = run("foreign", FOREIGN, backend);
    assert_ne!(
        code, 0,
        "{backend} foreign: the write is refused; stdout {stdout:?}"
    );
    assert!(
        stdout.is_empty(),
        "{backend} foreign: the program ran: {stdout:?}"
    );
    assert!(
        stderr.contains("Cannot modify 'm': it holds read-only data the program does not own"),
        "{backend} foreign: the build-time refusal; stderr:\n{stderr}"
    );
    for (name, src) in REMOVED {
        let (stdout, stderr, code) = run(name, src, backend);
        assert_ne!(code, 0, "{backend} {name}: `#lock` must not build");
        assert!(
            stdout.is_empty(),
            "{backend} {name}: the program ran: {stdout:?}"
        );
        assert!(
            stderr.contains("#lock` is removed — declare the value `const`"),
            "{backend} {name}: the error names the cure; stderr:\n{stderr}"
        );
        assert!(!stderr.contains("panicked"), "{backend} {name}: {stderr}");
    }
}

#[test]
fn read_only_data_is_refused_when_built_interpreted() {
    refused_when_built("--interpret");
}

#[test]
fn read_only_data_is_refused_when_built_native() {
    refused_when_built("--native");
}

/// The five writes into an exposed value, each with the line a release build prints after it
/// (hand-computed from `D { n: 1, t: "ab", v: [1, 2] }`).
const EXPOSED: [(&str, &str, &str); 5] = [
    ("field", "d.n = 5", "5 ab [1,2]"),
    ("push", "d.v += [3]", "1 ab [1,2,3]"),
    ("insert", "d.v.insert(0, 9)", "1 ab [9,1,2]"),
    ("clear", "d.v.clear()", "1 ab []"),
    ("text", "d.t += \"cd\"", "1 abcd [1,2]"),
];

fn exposed_program(write: &str) -> String {
    format!(
        "struct D {{ n: integer, t: text, v: vector<integer> }}\nfn main() {{\n  \
         d = D {{ n: 1, t: \"ab\", v: [1, 2] }};\n  expose(7, d);\n  println(\"RAN\");\n  \
         {write};\n  println(\"{{d.n}} {{d.t}} {{d.v}}\");\n  release(7, d);\n}}\n"
    )
}

const CURE: &str = "exposed to the host — it is read-only until `release(tag, value)`";

fn refused(what: &str, (stdout, stderr, code): (String, String, i32)) {
    assert_ne!(code, 0, "{what}: the write is refused; stdout {stdout:?}");
    assert_eq!(stdout, "RAN\n", "{what}: it ran, and stopped at the write");
    assert!(stderr.contains(CURE), "{what}: the cure; stderr:\n{stderr}");
}

#[test]
fn a_write_into_an_exposed_value_is_refused_interpreted() {
    for (name, write, _) in EXPOSED {
        refused(
            &format!("interpret {name}"),
            run(&format!("x_{name}"), &exposed_program(write), "--interpret"),
        );
    }
}

#[test]
fn a_write_into_an_exposed_value_lands_in_a_release_build() {
    if !loft::platform::c_runtime_posix_host() {
        return;
    }
    for (name, write, after) in EXPOSED {
        let (stdout, stderr, code) = run(&format!("x_{name}"), &exposed_program(write), "--native");
        assert_eq!(code, 0, "native {name}: {stderr}");
        assert_eq!(stdout, format!("RAN\n{after}\n"), "native {name}: {stderr}");
    }
}

/// The verify build keeps the test: emitted C, built with `-DLOFT_VERIFY`.
#[test]
fn a_write_into_an_exposed_value_is_refused_in_the_verify_build() {
    if !loft::platform::c_runtime_posix_host() {
        return;
    }
    for (name, write, _) in EXPOSED {
        let dir = std::env::temp_dir().join(format!("loft_locked_v_{name}_{}", std::process::id()));
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(&dir).expect("create tempdir");
        let src = dir.join("p.loft");
        fa::write(&src, exposed_program(write)).expect("write script");
        let c = dir.join("p.c");
        let emit = loft::platform::process::harness_command(loft_bin())
            .arg("--emit-c")
            .arg(&c)
            .arg(&src)
            .output()
            .expect("invoke loft --emit-c");
        assert!(
            emit.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&emit.stderr)
        );
        let exe = dir.join("p");
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1", "-w", "-DLOFT_VERIFY"])
            .arg(&c)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .current_dir(&dir)
            .output()
            .expect("run the verify build");
        let _ = fa::remove_dir_all(&dir);
        refused(
            &format!("verify {name}"),
            (
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
                out.status.code().unwrap_or(-1),
            ),
        );
    }
}

/// `exposed-write`, the build-time half of the contract: every write the function itself makes
/// between `expose` and `release` is warned at its line — the five kinds above and a call whose
/// callee writes the parameter — and the statements that write nothing exposed are not: a read
/// through a `const` parameter, a write before `expose`, into a copy, after `release`, and after
/// a rebind to a new value.
#[test]
fn a_write_into_an_exposed_value_is_warned_when_built() {
    let flagged = "struct D { n: integer, t: text, v: vector<integer> }\n\
                   fn touch(x: D) { x.n = 3; }\n\
                   fn look(x: const D) -> integer { x.n }\n\
                   fn main() {\n  d = D { n: 1, t: \"ab\", v: [1, 2] };\n  expose(7, d);\n  \
                   d.n = 5;\n  d.v += [3];\n  d.v.insert(0, 9);\n  d.v.clear();\n  d.t += \"cd\";\n  \
                   touch(d);\n  k = look(d);\n  release(7, d);\n  println(\"{d.n} {k}\");\n}\n";
    let (_, stderr, _) = run("warned", flagged, "--interpret");
    let lines: Vec<u32> = stderr
        .lines()
        .filter(|l| l.trim_start().starts_with("--> "))
        .filter_map(|l| {
            l.rsplit("warned.loft:")
                .next()?
                .split(':')
                .next()?
                .parse()
                .ok()
        })
        .collect();
    assert_eq!(
        lines,
        vec![7, 8, 9, 10, 11, 12],
        "the warned lines; stderr:\n{stderr}"
    );
    assert_eq!(
        stderr.matches("warning[exposed-write]").count(),
        6,
        "one warning per write; stderr:\n{stderr}"
    );
    let silent = "struct D { n: integer, v: vector<integer> }\n\
                  fn look(x: const D) -> integer { x.n }\n\
                  fn fresh(x: const D) -> D { D { n: x.n + 1, v: [] } }\n\
                  fn main() {\n  d = D { n: 1, v: [1] };\n  d.n = 2;\n  expose(1, d);\n  \
                  k = look(d);\n  w = d;\n  w.n = 9;\n  release(1, d);\n  d.n = 3;\n  \
                  e = D { n: 1, v: [] };\n  expose(2, e);\n  e = fresh(e);\n  e.n = 7;\n  \
                  println(\"{d.n} {k} {w.n} {e.n}\");\n}\n";
    let (stdout, stderr, code) = run("silent", silent, "--interpret");
    assert!(
        !stderr.contains("exposed-write"),
        "no warning; stderr:\n{stderr}"
    );
    assert_eq!((stdout.as_str(), code), ("3 2 9 7\n", 0), "{stderr}");
}
