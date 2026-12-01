// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @C71 — native libraries compile, scripts interpret.

//! @PLN11 Arc N / N3 Phase A — `use <lib>` auto-compiles a normal loft library
//! to a native cdylib and dispatches to it, on the **real binary**.
//!
//! The fixture `tests/lib/mathnative/` is a NORMAL loft library (no `#native`, no
//! Rust crate) whose `loft.toml` opts in with `[library] compile = "native"`.  A
//! script that does `use mathnative;` and calls its functions must run them
//! natively (the library compiles) while the script interprets — output identical
//! to the all-interpreted run.  This is the headline of Arc N realised end-to-end.

use loft::file_access as fa;

/// Copy `pkgs` out of `tests/lib` into a `lib/` of this test's own, and answer the
/// path to pass as `--lib`.
///
/// A test that WIPES and COUNTS `native-auto/` must own the directory it counts.
/// Two tests here did neither: `use_compile_native_library_dispatches_on_real_binary`
/// and `a_foreign_context_artifact_is_rejected_not_adopted` both wiped and then
/// counted `tests/lib/mathnative/native-auto`, so whichever ran second saw the
/// other's artifact — or had its own wiped mid-run — and the count assert failed
/// in 5 runs out of 8.
///
/// An in-process `Mutex` would not fix it: the suite runs under **nextest**, which
/// gives every test its own PROCESS. Only isolation works, and it is cheap —
/// `tests/lib` is 18 MB without the build directories and 9.4 GB with them, so
/// copying is fast precisely because `native-auto/` is what gets skipped.
///
/// Skipping `native-auto/` is also what makes the copy CORRECT rather than merely
/// small: an inherited artifact is exactly the thing these tests are counting.
fn private_lib(dir: &std::path::Path, pkgs: &[&str]) -> std::path::PathBuf {
    let lib = dir.join("lib");
    for pkg in pkgs {
        copy_pkg(&std::path::Path::new("tests/lib").join(pkg), &lib.join(pkg));
    }
    lib
}

/// Recursive copy that skips build output (`native-auto/`, `target/`).
fn copy_pkg(from: &std::path::Path, to: &std::path::Path) {
    fa::create_dir_all(to).expect("create the private package dir");
    let Ok(entries) = fa::read_dir(from) else {
        return;
    };
    for e in entries {
        let name = e.os_name().unwrap_or_default();
        if name == "native-auto" || name == "target" {
            continue;
        }
        let src = e.os_spelling();
        let dst = to.join(&name);
        if fa::symlink_metadata(&src).is_ok_and(|m| m.file_type().is_dir()) {
            copy_pkg(&src, &dst);
        } else {
            fa::copy(&src, &dst).expect("copy a fixture file");
        }
    }
}

/// Is an auto-built cdylib for `mathnative` present in `dir`?
///
/// loft#715 — the artifact name carries the caller's type-layout fingerprint
/// (`libloft_auto_mathnative_<fp>.so`), so two contexts can never name the same
/// file and a process cannot open a library built for someone else's type
/// indices. The test therefore matches the prefix + extension rather than a
/// fixed name; the fingerprint is not knowable from here.
fn cdylib_present(dir: &std::path::Path) -> bool {
    cdylib_present_for(dir, "mathnative")
}

/// [`cdylib_present`] for the package named `pkg`.
fn cdylib_present_for(dir: &std::path::Path, pkg: &str) -> bool {
    let named = loft::opt::native_key::platform_cdylib_name(&format!("loft_auto_{pkg}"));
    let (prefix, ext) = named
        .rsplit_once('.')
        .expect("a cdylib name has an extension");
    fa::read_dir(dir).is_ok_and(|rd| {
        rd.iter().any(|e| {
            let n = e.file_name().unwrap_or_default();
            n.starts_with(prefix) && n.ends_with(ext)
        })
    })
}

// @speed 1.1
#[test]
fn use_compile_native_library_dispatches_on_real_binary() {
    // The binary builds the library's C unit with cc; skip where it isn't available.
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }

    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_n3_use_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let prog = tmp.join("main.loft");
    // A plain script: `use` the library and call its functions — NO `#native`, no
    // execution-mode declaration.  double/add/factorial are normal loft functions.
    fa::write(
        &prog,
        "use mathnative::*;\n\
         fn main() {\n\
         \x20   println(\"{double(21)}\");\n\
         \x20   println(\"{add(3, 4)}\");\n\
         \x20   println(\"{factorial(5)}\");\n\
         }\n",
    )
    .unwrap();

    // The library's auto-built cdylib lands in its package's `native-auto/` dir;
    // its presence afterwards proves the build ran.  A PRIVATE copy of the package,
    // because that directory is asserted on and a sibling test wipes the shared one
    // (see `private_lib`).
    let lib = private_lib(&tmp, &["mathnative"]);
    let native_auto = lib.join("mathnative/native-auto");
    let native_auto = native_auto.as_path();

    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--lib")
        .arg(&lib)
        .arg(&prog)
        .env("LOFT_NO_CACHE", "1") // auto-native programs bypass the program cache anyway
        .output()
        .expect("run the loft binary");

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "loft exited non-zero.\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    // 21*2=42, 3+4=7, 5!=120 — identical to the all-interpreted result.  Because
    // `def.native` is set, the calls compile to `OpStaticCall`; a correct answer
    // means the bridge was wired (an unwired stub would have panicked instead),
    // i.e. the calls dispatched into the auto-built native cdylib.
    assert_eq!(
        stdout, "42\n7\n120\n",
        "auto-native dispatch produced the wrong output"
    );

    // The cdylib was actually built (the native path was taken, not interpreted).
    assert!(
        cdylib_present(native_auto),
        "expected an auto-built cdylib in {}",
        native_auto.display()
    );

    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(native_auto);
}

/// A compiled library's `-> text?` answer reaches the interpreted caller: a text element of a
/// vector field, a text field, the parameter, a null, the empty text and an absent element
/// each read as the library's own body answers them.  `is_cdylib_text_call` routed only a
/// plain `-> text` through the destination; a `text?` was called with none and every answer
/// read as the empty text — `arguments::get` answered "" for a value it had parsed, and a
/// missing option read as present.
#[test]
fn a_compiled_librarys_nullable_text_answer_reaches_the_script() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_n3_textopt_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let prog = tmp.join("main.loft");
    fa::write(
        &prog,
        "use textopt;\n\
         fn main() {\n\
         \x20 o = textopt::Opts { keys: [\"a\", \"output\"], vals: [\"x1\", \"app.bin\"] };\n\
         \x20 n = textopt::Named { label: \"lbl\", n: 3 };\n\
         \x20 miss = textopt::lookup(o, \"nothere\");\n\
         \x20 none = textopt::none_unless_big(n);\n\
         \x20 empty = textopt::empty_when_positive(n);\n\
         \x20 absent = textopt::element(o, 5);\n\
         \x20 println(\"[{textopt::lookup(o, \"output\")}] [{textopt::element(o, 0)}] [{textopt::label_of(n)}] [{textopt::same(\"tp\")}]\");\n\
         \x20 println(\"{miss == null} {none == null} {empty == null} {len(empty ?? \"xx\")} {absent == null}\");\n\
         }\n",
    )
    .unwrap();
    let lib = private_lib(&tmp, &["textopt"]);
    // `--interpret`: the script interprets and calls into the compiled library.
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--lib")
        .arg(&lib)
        .arg("--interpret")
        .arg(&prog)
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("run the loft binary");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "loft exited non-zero.\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    // The values each body answers: the element "app.bin", the element "x1", the field "lbl",
    // the parameter "tp"; then a missing key, a null exit and an absent element are null, and
    // the empty text is present with length 0.
    assert_eq!(
        stdout, "[app.bin] [x1] [lbl] [tp]\ntrue true false 0 true\n",
        "a compiled library's text? answer did not reach the script"
    );
    assert!(
        cdylib_present_for(&lib.join("textopt/native-auto"), "textopt"),
        "the library was not compiled, so the test exercised nothing"
    );
    let _ = fa::remove_dir_all(&tmp);
}

/// `source_dir()` asked inside a compiled library answers the PROGRAM's directory, as the
/// program's own call does.  The compiled body read it from the process (`LOFT_SOURCE_DIR`,
/// else where the executable is) while the interpreter reads the `Stores` it runs on, so a
/// library loading a file beside the program (`graphics::load_font("ui.ttf")`) looked beside
/// the `loft` binary and found nothing — on the interpreter only, and only once the library's
/// artifact existed.
#[test]
fn source_dir_inside_a_compiled_library_is_the_programs() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_n3_where_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let prog = tmp.join("main.loft");
    fa::write(
        &prog,
        "use wherelib;\n\
         fn main() {\n\
         \x20 here = source_dir();\n\
         \x20 println(\"{len(here) > 0} {wherelib::where_am_i() == here} {wherelib::tagged(\"t\") == \"t:{here}\"}\");\n\
         }\n",
    )
    .unwrap();
    let lib = private_lib(&tmp, &["wherelib"]);
    // Twice: the second run finds the artifact the first one built.  A `LOFT_SOURCE_DIR` set
    // by whoever runs the suite must not be what makes the answer right, so it names a
    // directory that is neither.
    for run in 0..2 {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg("--lib")
            .arg(&lib)
            .arg("--interpret")
            .arg(&prog)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_SOURCE_DIR", tmp.join("elsewhere"))
            .output()
            .expect("run the loft binary");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "run {run}: loft exited non-zero.\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert_eq!(
            stdout, "true true true\n",
            "run {run}: a compiled library's source_dir() is not the program's"
        );
    }
    assert!(
        cdylib_present_for(&lib.join("wherelib/native-auto"), "wherelib"),
        "the library was not compiled, so the test exercised nothing"
    );
    let _ = fa::remove_dir_all(&tmp);
}

/// @PLN11 Arc N / N3 (B3) — silent per-function fallback: a library where two
/// public functions compile (`triple`, and `apply_inc`, which calls through a function
/// value, @PLN199 C2) and one does not (`label`, whose function value returns a `single` the
/// compiled library cannot be called back with).  The gate splits the library silently —
/// `label` stays interpreted — with no user-facing error and the script calling all alike.
///
/// Also verifies the synthetic-exclusion invariant: `apply_inc`'s nested lambda
/// (`__lambda_apply_inc_0`, made `pub_visible` by the enclosing `pub fn`) is NOT a dispatch
/// target — it is a fn-ref target, not script-callable public API — so no
/// `loft_shared_n___lambda` symbol appears in the cdylib.
// @speed 1.2
#[test]
fn mixed_library_dispatches_native_and_interprets_rest() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }

    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_n3_mixed_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let prog = tmp.join("main.loft");
    fa::write(
        &prog,
        "use mathmixed::*;\n\
         fn main() {\n\
         \x20   println(\"{triple(7)}\");\n\
         \x20   println(\"{apply_inc(10)}\");\n\
         \x20   println(\"{label(4)}\");\n\
         }\n",
    )
    .unwrap();

    let native_auto = std::path::Path::new("tests/lib/mathmixed/native-auto");
    let _ = fa::remove_dir_all(native_auto);

    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--lib")
        .arg("tests/lib")
        .arg(&prog)
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("run the loft binary");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "loft exited non-zero.\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    // triple(7)=21, apply_inc(10)=11, label(4)=40 — identical to all-interp.
    assert_eq!(stdout, "21\n11\n40\n", "mixed-library output");

    // The library's unit exports its public functions, and NOT the synthetic lambdas.
    // loft#715 — the generated source is named for its key, like the library beside it,
    // so find it by prefix.
    let rs_path = fa::read_dir(native_auto)
        .expect("native-auto dir should exist")
        .into_iter()
        .map(|e| e.os_spelling())
        .find(|p| {
            fa::file_name(p)
                .is_some_and(|n| n.starts_with("loft_auto_mathmixed") && n.ends_with(".c"))
        })
        .expect("generated unit source should exist");
    let lib_rs = fa::read_to_string(&rs_path).expect("read generated unit source");
    assert!(
        lib_rs.contains("loft_shared_mathmixed__n_triple"),
        "triple should have a native bridge"
    );
    assert!(
        lib_rs.contains("loft_shared_mathmixed__n_apply_inc"),
        "apply_inc calls a function value the cdylib carries — it compiles (@PLN199 C2)"
    );
    assert!(
        !lib_rs.contains("loft_shared_mathmixed__n_label"),
        "label (a `single`-returning function value) must NOT be dispatched native — it stays interpreted"
    );
    assert!(
        !lib_rs.contains("loft_shared_mathmixed__n___lambda"),
        "a synthetic lambda must NOT be a native dispatch target"
    );

    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(native_auto);
}

/// @PLN199 G0-0 — a library's lambdas are named by the library alone.  A lambda is
/// `__lambda_<enclosing fn>_<k>`, so a second `use` parsed before `mathmixed` — one whose
/// own function carries a lambda — leaves `mathmixed`'s lambda names as they were.  A table
/// that maps a library's functions by name (what a prebuilt artifact needs) depends on it.
#[test]
fn a_librarys_lambda_names_do_not_depend_on_what_was_parsed_before_it() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_n3_lambda_names_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let lib = private_lib(&tmp, &["mathmixed"]);
    fa::create_dir_all(lib.join("lead/src")).unwrap();
    fa::write(
        lib.join("lead/loft.toml"),
        "[package]\nname = \"lead\"\nversion = \"0.1.0\"\n\n[library]\nentry = \"src/lead.loft\"\n",
    )
    .unwrap();
    fa::write(
        lib.join("lead/src/lead.loft"),
        "pub fn lead_step(x: integer) -> integer {\n\
         \x20   f = fn(a: integer) -> integer { a * 2 };\n\
         \x20   f(x)\n\
         }\n",
    )
    .unwrap();
    let alone = tmp.join("alone.loft");
    fa::write(
        &alone,
        "use mathmixed::*;\nfn main() { println(\"{apply_inc(10)} {label(4)}\"); }\n",
    )
    .unwrap();
    let after = tmp.join("after.loft");
    fa::write(
        &after,
        "use lead::*;\nuse mathmixed::*;\n\
         fn main() { println(\"{apply_inc(10)} {label(4)} {lead_step(5)}\"); }\n",
    )
    .unwrap();
    let lambdas = |prog: &std::path::Path, expect: &str| -> Vec<String> {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg("--interpret")
            .arg("--lib")
            .arg(&lib)
            .arg(prog)
            .env("LOFT_LOG", "static")
            .output()
            .expect("run the loft binary");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let all = format!("{stdout}{}", String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "loft exited non-zero:\n{all}");
        assert_eq!(stdout.lines().last(), Some(expect), "program output");
        let mut names: Vec<String> = all
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|w| w.starts_with("n___lambda_"))
            .map(str::to_string)
            .collect();
        names.sort();
        names.dedup();
        names
    };
    let mathmixed = ["n___lambda_apply_inc_0", "n___lambda_label_0"];
    // apply_inc(10) = 11, label(4) = 40, lead_step(5) = 10.
    let a = lambdas(&alone, "11 40");
    let b = lambdas(&after, "11 40 10");
    assert_eq!(a, mathmixed, "mathmixed's lambdas, used alone");
    assert_eq!(
        b,
        [
            "n___lambda_apply_inc_0",
            "n___lambda_label_0",
            "n___lambda_lead_step_0"
        ],
        "mathmixed's lambdas keep their names behind a library with a lambda of its own"
    );
    let _ = fa::remove_dir_all(&tmp);
}

/// @PLN199 G1 — an artifact is a function of the library alone: the same library at two
/// places, used by two different programs, generates the same stem and the same source —
/// no machine path (`<package>/src/…` in its frames and line comments) and nothing of the
/// program's type table.
#[test]
fn the_same_library_at_two_places_generates_the_same_artifact() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("loft_n3_g1_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let one = private_lib(&tmp.join("one"), &["mathmixed", "typeshift"]);
    let two = private_lib(&tmp.join("elsewhere/two"), &["mathmixed"]);
    let alone = tmp.join("alone.loft");
    fa::write(
        &alone,
        "use mathmixed::*;\nfn main() { println(\"{apply_inc(10)}\"); }\n",
    )
    .unwrap();
    let shifted = tmp.join("shifted.loft");
    fa::write(
        &shifted,
        "use typeshift::*;\nuse mathmixed::*;\n\
         fn main() { _ = ts_touch(); println(\"{apply_inc(10)}\"); }\n",
    )
    .unwrap();
    let source = |lib: &std::path::Path, prog: &std::path::Path| -> (String, String) {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg("--interpret")
            .arg("--lib")
            .arg(lib)
            .arg(prog)
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("run the loft binary");
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "11",
            "apply_inc(10) = 11:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let rs = fa::read_dir(lib.join("mathmixed/native-auto"))
            .expect("the run built mathmixed")
            .into_iter()
            .find(|e| fa::has_extension(e, "c"))
            .expect("a generated source");
        let name = fa::file_name(rs.os_spelling()).unwrap_or_default();
        (name, fa::read_to_string(&rs).unwrap_or_default())
    };
    let (stem_one, src_one) = source(&one, &shifted);
    let (stem_two, src_two) = source(&two, &alone);
    assert_eq!(
        stem_one, stem_two,
        "the same library at two places takes one name"
    );
    assert!(
        src_one == src_two,
        "the same library generates the same source wherever it lies and whoever uses it"
    );
    let _ = fa::remove_dir_all(&tmp);
}

/// `LOFT_TRACE_NATIVE_GATE=1` names, per `use`d library, how many of the functions a script
/// can call run compiled and, for each that stays interpreted, the rule that kept it there —
/// before it, a function left out of the compiled library ran slower and nothing said so.
///
/// @PLN199 — `gatefull` holds one function per shape the gate judges, and
/// [`GATEFULL_INTERPRETED`] is what still runs interpreted, with the reason.  The list is
/// exact: a step of the plan that compiles one more shape deletes its line here, and a
/// function that silently drops back to the interpreter adds one and fails.
const GATEFULL_INTERPRETED: &[(&str, &str)] = &[];

/// The callable functions the trace counts for `gatefull`: its forty-six non-generic `pub fn`s.
/// The generic's instantiation and the operator stubs its `Numeric` bound declares are not
/// functions a script calls (`native_key::library_candidates`: `is_instance`,
/// `Data::is_interface_or_bound_stub`, `@FR-G-Iface`).
const GATEFULL_CALLABLE: usize = 46;

#[test]
fn the_native_gate_trace_names_what_stays_interpreted_and_why() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("loft_n3_gate_trace_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let lib = private_lib(&tmp, &["gatefull"]);
    let prog = tmp.join("main.loft");
    fa::copy(std::path::Path::new("tests/lib/gatefull_main.loft"), &prog).unwrap();
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--interpret")
        .arg("--lib")
        .arg(&lib)
        .arg(&prog)
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_TRACE_NATIVE_GATE", "1")
        .output()
        .expect("run the loft binary");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let _ = fa::remove_dir_all(&tmp);
    // The answers computed by hand beside each call in the program.
    let expected = fa::read_to_string("tests/lib/gatefull_main.out").unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{stderr}");
    let gate: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("[native-gate]"))
        .collect();
    let compiled = GATEFULL_CALLABLE - GATEFULL_INTERPRETED.len();
    let summary =
        format!("gatefull: {compiled} of {GATEFULL_CALLABLE} callable functions compiled");
    assert!(
        gate.iter().any(|l| l.contains(&summary)),
        "the summary line `{summary}`:\n{stderr}"
    );
    let listed: Vec<&str> = gate
        .iter()
        .copied()
        .filter(|l| l.contains(" interpreted"))
        .collect();
    for (name, why) in GATEFULL_INTERPRETED {
        assert!(
            listed
                .iter()
                .any(|l| l.contains(&format!("`{name}` interpreted")) && l.contains(why)),
            "`{name}` named with its reason ({why}):\n{stderr}"
        );
    }
    assert_eq!(
        listed.len(),
        GATEFULL_INTERPRETED.len(),
        "exactly the listed functions run interpreted:\n{stderr}"
    );
}

/// A native build failure with a `rustc` toolchain present is a HARD ERROR — loft
/// refuses to silently degrade to the interpreter — and `LOFT_REQUIRE_NATIVE` names
/// itself as the reason.  This guards the **library** chokepoint:
/// `LOFT_FORCE_NATIVE_BUILD_FAIL` deterministically drives the auto-native build to
/// `Err` (a `rustc` toolchain IS present on the host), so both arms hard-fail from
/// the SAME forced failure, with DIFFERENT reasons on stderr:
///  * default (no env)  → exit ≠ 0, no output, "a real build failure" (rustc present);
///  * `LOFT_REQUIRE_NATIVE=1` → exit ≠ 0, no output, the env var named as the reason.
///
/// The graceful no-toolchain fallback (the only remaining silent-interpret path) is
/// covered by `require_native_errors_when_rustc_is_absent` below.
#[test]
fn native_build_failure_hard_fails_default_and_under_require() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_n3_require_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let prog = tmp.join("main.loft");
    fa::write(
        &prog,
        "use mathnative::*;\n\
         fn main() {\n\
         \x20   println(\"{double(21)}\");\n\
         }\n",
    )
    .unwrap();

    let run = |require: bool| {
        let mut c = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        c.arg("--lib")
            .arg("tests/lib")
            .arg(&prog)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_FORCE_NATIVE_BUILD_FAIL", "1");
        if require {
            c.env("LOFT_REQUIRE_NATIVE", "1");
        }
        c.output().expect("run the loft binary")
    };

    // Default (no env): with rustc present, the forced build failure is a REAL
    // failure — loft refuses to silently interpret it, exits non-zero, and runs no
    // program output.  The reason names the present toolchain, NOT LOFT_REQUIRE_NATIVE.
    let def = run(false);
    let def_stdout = String::from_utf8_lossy(&def.stdout);
    let def_stderr = String::from_utf8_lossy(&def.stderr);
    assert!(
        !def.status.success(),
        "a native build failure with rustc present must hard-fail by default.\nstdout:\n{def_stdout}\nstderr:\n{def_stderr}"
    );
    assert!(
        !def_stdout.contains("42"),
        "a hard-failed build must not run the interpreted fallback (saw program output)"
    );
    assert!(
        def_stderr.contains("real build failure") && !def_stderr.contains("LOFT_REQUIRE_NATIVE"),
        "the default hard-fail names the present toolchain, not LOFT_REQUIRE_NATIVE.\nstderr:\n{def_stderr}"
    );

    // Strict: the same forced failure is now a hard error — no program output, a
    // non-zero exit, and the reason (the env var + the failing library) on stderr.
    let strict = run(true);
    let strict_stdout = String::from_utf8_lossy(&strict.stdout);
    let strict_stderr = String::from_utf8_lossy(&strict.stderr);
    assert!(
        !strict.status.success(),
        "LOFT_REQUIRE_NATIVE must turn the fallback into a non-zero exit.\nstdout:\n{strict_stdout}\nstderr:\n{strict_stderr}"
    );
    assert!(
        !strict_stdout.contains("42"),
        "strict mode must refuse to run the interpreted fallback (saw program output)"
    );
    assert!(
        strict_stderr.contains("LOFT_REQUIRE_NATIVE")
            && strict_stderr.contains("failed to build native"),
        "strict error must name the env var and the reason.\nstderr:\n{strict_stderr}"
    );

    let _ = fa::remove_dir_all(&tmp);
}

/// Guards the **main-program** chokepoint of `LOFT_REQUIRE_NATIVE`.  Forces a native
/// fallback by hiding the toolchain on a cache-bypassed `--native` run; under the env var
/// that must be a hard error naming the missing toolchain, not a silent degrade to the
/// interpreter.  The toolchain is `rustc` for the Rust writer and the C compiler for the C
/// backend, so both are hidden: an empty `PATH` hides `rustc` (on Windows too: a bare name is
/// searched in the parent's `PATH`, the application directory and the system directories,
/// and the toolchain proxy lives in none of the last two), and `LOFT_CC` names a compiler
/// that does not exist — an empty `PATH` alone leaves Windows' MSVC `cl`, which the C driver
/// finds by its install path as rustc finds `link.exe`.
#[test]
fn require_native_errors_when_rustc_is_absent() {
    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_n3_norustc_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let prog = tmp.join("main.loft");
    fa::write(&prog, "fn main() {\n    print(\"ran\")\n}\n").unwrap();

    // Empty PATH ⇒ `rustc` (invoked by bare name) is NotFound; loft itself runs
    // because it is launched by absolute path.  Cache bypass forces a compile attempt.
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--native")
        .arg(&prog)
        .env("PATH", "")
        .env("LOFT_CC", "loft-no-such-c-compiler")
        .env("LOFT_NATIVE_NO_CACHE", "1")
        .env("LOFT_REQUIRE_NATIVE", "1")
        .output()
        .expect("run the loft binary");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "LOFT_REQUIRE_NATIVE must error when rustc is absent.\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        !stdout.contains("ran"),
        "strict mode must not fall through to the interpreter (saw program output)"
    );
    assert!(
        stderr.contains("LOFT_REQUIRE_NATIVE"),
        "strict error must name the env var.\nstderr:\n{stderr}"
    );

    let _ = fa::remove_dir_all(&tmp);
}

/// #460 — the package that OWNS the entry file is the *script*, not a `use`d
/// library: it must never be auto-native-compiled, even though it carries a
/// `loft.toml`.  Its export set is entry-point dependent — running `entry_a.loft`
/// parses only `mod_a` (`val_a`), running `entry_b.loft` parses only `mod_b`
/// (`val_b`) — so a cdylib built for one entry exports the wrong symbol set for
/// the other.  Before the fix, the second run found the first run's cdylib
/// "fresh", skipped the rebuild, then marked its own export set against it →
/// `OpStaticCall` to a bridge symbol the `.so` never built → the `compile.rs`
/// panic stub (crawler's `make test` gate, exit 101).
///
/// The invariant: the entry package produces NO `native-auto/` cdylib at all
/// (the "libraries compile, scripts interpret" model), so running two different
/// entry points from the same package in sequence both succeed cleanly.
#[test]
fn entry_package_is_never_auto_native_compiled() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }

    // The fixture `tests/lib/selfpkg/` is a normal package (loft.toml, no
    // [native]) run DIRECTLY via two entries that `use` disjoint local modules.
    let pkg = std::path::Path::new("tests/lib/selfpkg");
    let native_auto = pkg.join("native-auto");
    let _ = fa::remove_dir_all(&native_auto);

    let run = |entry: &str| {
        loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg("--lib")
            .arg("tests/lib")
            .arg(pkg.join(entry))
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("run the loft binary")
    };

    // entry_a built the (wrong) cdylib before the fix; entry_b is where the
    // stale-export-set adoption used to panic.
    let a = run("entry_a.loft");
    let b = run("entry_b.loft");

    for (name, out) in [("entry_a", &a), ("entry_b", &b)] {
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "{name} must run clean (no cdylib-dispatch panic).\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(
            !stderr.contains("could not be wired"),
            "{name}: an entry-package function was marked for cdylib dispatch (the #460 \
             marking bug).\nstderr:\n{stderr}"
        );
    }
    assert_eq!(
        String::from_utf8_lossy(&a.stdout),
        "111\n",
        "entry_a output"
    );
    assert_eq!(
        String::from_utf8_lossy(&b.stdout),
        "222\n",
        "entry_b output"
    );

    // The decisive invariant: the entry package is the script, so it never
    // builds a cdylib — the structural cause of the stale-export-set mismatch.
    assert!(
        !fa::exists(&native_auto),
        "the entry package must NOT be auto-native-compiled, but {} exists",
        native_auto.display()
    );
}

/// #461 — an auto-native cdylib hardcodes type-table INDICES (e.g. `OpWriteFile`'s
/// `db_tp`), but those indices shift with which libraries are loaded, and the
/// cdylib resolves them against the caller's SHARED `Stores` at runtime.  A cdylib
/// is cached per-library, so one consumer's build can be reused by another whose
/// type table differs — making the baked indices resolve to the WRONG type and
/// silently corrupt (the moros GLB header wrote 8-byte fields for `as i32`).
///
/// The fixture `binwriter` writes a 2-field i32 header via `f += X as i32`; the
/// fixture `typeshift` adds struct types that shift `binwriter`'s `i32` index
/// (verified: `db_tp` 64 → 67).  Build `binwriter`'s cdylib in the bare context,
/// then call it from a context where `typeshift` is also loaded: the freshness key
/// must notice the layout changed and rebuild, so the write stays 4 bytes wide.
#[test]
fn cdylib_type_indices_stay_valid_across_consumer_contexts() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }

    let native_auto = std::path::Path::new("tests/lib/binwriter/native-auto");
    let _ = fa::remove_dir_all(native_auto);

    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_n3_461_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    // Bare context: only binwriter loaded — its cdylib bakes binwriter's `i32` index.
    fa::write(
        tmp.join("bare.loft"),
        "use binwriter::*;\nfn main() { write_magic(arguments()[0], 2); }\n",
    )
    .unwrap();
    // Shifted context: typeshift's struct types move `i32` to a different index.
    fa::write(
        tmp.join("shifted.loft"),
        "use typeshift::*;\nuse binwriter::*;\n\
         fn main() { _ = ts_touch(); write_magic(arguments()[0], 2); }\n",
    )
    .unwrap();

    let run = |entry: &str, out: &std::path::Path| {
        loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg("--interpret")
            .arg("--lib")
            .arg("tests/lib")
            .arg(tmp.join(entry))
            .arg(out)
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("run the loft binary")
    };

    // Build + cache binwriter's cdylib in the bare context first…
    let bare_out = tmp.join("bare.bin");
    let a = run("bare.loft", &bare_out);
    assert!(
        a.status.success(),
        "bare run failed.\nstderr:\n{}",
        String::from_utf8_lossy(&a.stderr)
    );
    // …then reuse it from the shifted context, where the baked index is wrong
    // unless the cdylib is rebuilt for this layout.
    let shifted_out = tmp.join("shifted.bin");
    let b = run("shifted.loft", &shifted_out);
    assert!(
        b.status.success(),
        "shifted run failed.\nstderr:\n{}",
        String::from_utf8_lossy(&b.stderr)
    );

    // Each header field is a 4-byte i32: magic 'glTF' (LE) + version 2 → 8 bytes.
    // A stale-index cdylib would write 8-byte i64 fields (16 bytes, version split).
    let want: &[u8] = &[0x67, 0x6c, 0x54, 0x46, 0x02, 0x00, 0x00, 0x00];
    for (name, path) in [("bare", &bare_out), ("shifted", &shifted_out)] {
        let bytes = fa::read(path).expect("read output");
        assert_eq!(
            bytes, want,
            "{name} context wrote the wrong header — `as i32` did not narrow to 4 bytes \
             (stale cdylib type index resolved against the host table)"
        );
    }
    // @PLN199 G0c — and it is ONE artifact: the code names its types by key, so the shifted
    // context adopts what the bare one built instead of building its own.
    let artifacts = fa::read_dir(native_auto)
        .map(|rd| {
            rd.into_iter()
                .filter(|e| {
                    let n = e.file_name().unwrap_or_default();
                    n.contains("loft_auto_binwriter")
                        && (n.ends_with(".so") || n.ends_with(".dylib") || n.ends_with(".dll"))
                })
                .count()
        })
        .unwrap_or(0);
    assert_eq!(
        artifacts, 1,
        "two programs using binwriter share one artifact"
    );

    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(native_auto);
}

/// loft#1706 — a shared bridge mints its result record by the type's REGISTERED name.
///
/// Two definitions can share a name: the first to register keeps it, the second is qualified
/// (`sharedname::Holder` beside a program's own `Holder`).  The generated bridge looked the
/// result type up by the bare DEFINITION name, so the caller's store answered the program's
/// `Holder`, and the library filled a record of that type's size with its own fields — in
/// dryopea a 6-boolean record for a 56-byte `input::InputState`, whose writes ran into the
/// recycled store's leftover bytes and crashed only when the layout put a stale handle
/// there.  The damage is layout-dependent, so this checks the cause directly — the name the
/// generated bridge asks for — beside the answer the program must give on both backends.
#[test]
fn a_shared_bridge_mints_the_type_its_library_registered() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_1706_bridge_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let lib = private_lib(&tmp, &["sharedname"]);
    // The program's own `Holder`, in a module `use`d first so it registers first and keeps
    // the bare name.
    fa::write(
        lib.join("mine.loft"),
        "pub struct Holder { pub flag: boolean }\npub fn mine_new() -> Holder { Holder { flag: true } }\n",
    )
    .unwrap();
    fa::write(
        tmp.join("clash.loft"),
        "use mine::*;\nuse sharedname::*;\nfn main() {\n  m = mine_new();\n  \
         h = holder_new(3, holder_pair(4));\n  \
         println(\"{m.flag} {h.tag} {h.pair.p} {h.pair.v} {h.items}\");\n}\n",
    )
    .unwrap();
    for mode in ["--interpret", "--native"] {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg(mode)
            .arg("--lib")
            .arg(&lib)
            .arg(tmp.join("clash.loft"))
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_TIMEOUT", "300")
            .output()
            .expect("run the loft binary");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.trim() == "true 3 4 [4,5] [0,10,20]",
            "{mode}: {stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    // The interpreted run built the library's unit; it must ask for the library's row by key
    // (`sharedname::Holder` in its id table), never by the bare name the program's own
    // `Holder` can hold.
    let generated: Vec<String> = fa::read_dir(lib.join("sharedname/native-auto"))
        .expect("the interpreted run built the library's unit")
        .into_iter()
        .filter(|e| fa::has_extension(e, "c"))
        .map(|e| fa::read_to_string(&e).unwrap_or_default())
        .collect();
    assert!(!generated.is_empty(), "no generated bridge source");
    for src in &generated {
        assert!(
            src.contains("\"sharedname::Holder\"") && !src.contains(".name(\"Holder\")"),
            "the bridge must mint the library's `sharedname::Holder`, not the program's `Holder`"
        );
    }
    let _ = fa::remove_dir_all(&tmp);
}

/// loft#717 — an auto-built cdylib must be VERIFIED against the type layout it
/// was generated for, not merely trusted because its filename matches.
///
/// #715 content-addressed the artifact so two contexts can never name the same
/// file, and closed the class "by construction". That is an argument, and it
/// holds exactly as long as two things stay true: the fingerprint keeps covering
/// every layout difference, and nothing else can put a file at that name. Neither
/// is checkable at runtime, and when either fails the artifact is not slightly
/// wrong — the generated cdylib hardcodes type-table INDICES, so it resolves them
/// against a foreign table and reads at the wrong offsets. That is silent memory
/// corruption, whose crash lands arbitrarily far from its cause.
///
/// So the artifact now names the key it was built for (`loft_type_layout_fp_v1`) and the
/// adopter asks. This plants one key's artifact at the other's exact filename — the
/// aliasing #715 argues is unreachable — and requires that it be rejected.  A hosted C unit
/// names its ids by key and serves every program, so the foreign one is a unit built under
/// another key: with `LOFT_POISON_CLAIM`, which changes what the unit does.
///
/// The test carries its own control, because "it rebuilt" has a boring competing
/// explanation: copying a file changes its mtime, and a rebuild triggered by mtime
/// would pass this test while verifying nothing. So the SAME copy is done with a
/// MATCHING artifact first, and that one must be adopted. Both arms churn the
/// mtime identically; only the declared layout differs.
// @speed 3.3
#[test]
fn a_foreign_context_artifact_is_rejected_not_adopted() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_717_layout_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    // A PRIVATE copy: this test COUNTS the artifacts in `native-auto/`, and a
    // sibling test builds into the shared one (see `private_lib`).
    let lib = private_lib(&tmp, &["mathnative", "typeshift"]);
    let native_auto = lib.join("mathnative/native-auto");
    let native_auto = native_auto.as_path();

    // Two programs over the SAME library whose type tables differ: the second
    // loads another library first, which shifts every later type index.
    let bare = tmp.join("bare.loft");
    fa::write(
        &bare,
        "use mathnative::*;\nfn main() { println(\"{double(21)}\"); }\n",
    )
    .unwrap();
    let shifted = tmp.join("shifted.loft");
    fa::write(
        &shifted,
        "use typeshift::*;\nuse mathnative::*;\n\
         fn main() { _ = ts_touch(); println(\"{double(21)}\"); }\n",
    )
    .unwrap();

    let run_with = |prog: &std::path::Path, literal: bool| {
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.arg("--lib")
            .arg(&lib)
            .arg(prog)
            .env("LOFT_NO_CACHE", "1");
        if literal {
            cmd.env("LOFT_POISON_CLAIM", "1");
        }
        cmd.output().expect("run the loft binary")
    };
    let run = |prog: &std::path::Path| run_with(prog, false);
    let sos = || -> Vec<std::path::PathBuf> {
        let mut v: Vec<_> = fa::read_dir(native_auto)
            .map(|rd| {
                rd.into_iter()
                    .map(|e| e.os_spelling())
                    // `.dll` too — Windows names an auto-built cdylib `<stem>.dll`
                    // (`native_lib.rs::cdylib_file_name`), so a filter of just
                    // `so`/`dylib` counts ZERO there and the artifact assertions below
                    // read as "nothing was built".  `cdylib_present` above already
                    // spells all three out, and `n3_parity.rs` filters on all three;
                    // only this closure was short.  The import-library sidecar
                    // (`<stem>.dll.lib`) has extension `lib`, so it is not counted twice.
                    .filter(|p| {
                        fa::extension(p).is_some_and(|e| e == "so" || e == "dylib" || e == "dll")
                    })
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    };

    let _ = fa::remove_dir_all(native_auto);
    assert!(run(&bare).status.success(), "bare context runs");
    let after_bare = sos();
    assert_eq!(after_bare.len(), 1, "the bare context built one artifact");
    let bare_so = after_bare[0].clone();

    // A unit serves every program, so the foreign one is built under another key.
    assert!(
        run_with(&shifted, true).status.success(),
        "shifted context runs"
    );
    let two = sos();
    assert_eq!(
        two.len(),
        2,
        "the unit built under another key is another artifact: {two:?}"
    );
    let other_so = two.iter().find(|p| **p != bare_so).unwrap().clone();

    let mtime = |p: &std::path::Path| fa::metadata(p).unwrap().modified().unwrap();

    // CONTROL: the bare context's OWN artifact, re-copied over itself. Same mtime
    // churn, matching layout — it must be adopted, or the test below proves nothing.
    let own = fa::read(&bare_so).unwrap();
    fa::write(&bare_so, &own).unwrap();
    let before = mtime(&bare_so);
    assert!(run(&bare).status.success(), "control run succeeds");
    assert_eq!(
        mtime(&bare_so),
        before,
        "CONTROL FAILED: a matching artifact was rebuilt anyway, so this test cannot \
         tell verification from mtime churn"
    );

    // TEST: the other context's artifact at this context's exact filename.
    let foreign = fa::read(&other_so).unwrap();
    fa::write(&bare_so, &foreign).unwrap();
    let before = mtime(&bare_so);
    let out = run(&bare);
    assert!(
        out.status.success(),
        "the run must recover, not fail.\nstderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_ne!(
        mtime(&bare_so),
        before,
        "a cdylib built for a DIFFERENT type layout was adopted instead of rebuilt — \
         its hardcoded type indices would resolve against this context's table"
    );
    // Compared by digest: a rebuild is not byte-identical to the original (rustc
    // embeds paths and is not reproducible here), so the claim that holds is that
    // what sits there is no longer the FOREIGN artifact.
    let digest = |b: &[u8]| -> (usize, u64) {
        let mut h: u64 = 1469598103934665603;
        for &x in b {
            h = (h ^ u64::from(x)).wrapping_mul(1099511628211);
        }
        (b.len(), h)
    };
    assert_ne!(
        digest(&fa::read(&bare_so).unwrap()),
        digest(&foreign),
        "the foreign artifact is still in place after the rebuild"
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("42"),
        "and it still computes the right answer"
    );

    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(native_auto);
}

/// loft#1776 — an auto-native library artifact belongs to the `loft` EXECUTABLE that
/// built it, not just to the `libloft.rlib` it linked.  The artifact is that binary's
/// generated code, called through that binary's store layout; keyed on the rlib alone, an
/// installed `loft` upgraded without its rlib adopted the previous binary's artifact and
/// corrupted the store on the first call.
///
/// Two copies of ONE build — same bytes, same rlib, same stdlib, differing only in the
/// executable's own identity (its mtime) — run one program over one private library.  The
/// second must build an artifact of its own rather than adopt the first one's.  The copy is
/// laid out as a `target/<profile>/` tree so it finds the very same `deps/libloft.rlib` and
/// `default/`: exactly the "same rlib, different executable" shape of the report.
#[test]
fn an_artifact_built_by_another_loft_executable_is_not_adopted() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_1776_exe_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let lib = private_lib(&tmp, &["mathnative"]);
    let native_auto = lib.join("mathnative/native-auto");

    // The second executable: a byte copy in its own `target/release/`, beside links to the
    // real runtime (the rlib both find) and a project root that links `default/`.
    let real = std::path::PathBuf::from(env!("CARGO_BIN_EXE_loft"));
    let real_dir = real.parent().unwrap();
    let other_root = tmp.join("other");
    let other_dir = other_root.join("target").join("release");
    fa::create_dir_all(&other_dir).unwrap();
    let other = other_dir.join(fa::file_name(&real).unwrap());
    // A later mtime than the original's, even on a coarse-grained filesystem.  Set on the
    // copy explicitly: macOS `fs::copy` clones the file (`clonefile`) and keeps the
    // original's timestamps, so there the copy carried the SAME mtime, the same identity,
    // and adopted the artifact — the test's premise, not the product, failed.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fa::copy(&real, &other).unwrap();
    fa::open_with(&other, std::fs::OpenOptions::new().write(true))
        .and_then(|f| f.set_modified(std::time::SystemTime::now()))
        .expect("give the copy its own modification time");
    // approved exemption: the second executable's `deps/` and `default/` are directory symlinks, which need the symlink privilege on Windows; Windows substitute: none
    #[cfg(unix)]
    {
        // The runtime the second executable links, under either cargo layout: the classic
        // `deps/`, or the per-unit layout's uplifted `libloft.rlib` and the `build/` tree its
        // dependencies live in (`cargo_layout::dependency_dirs`).
        for name in ["deps", "build", "libloft.rlib"] {
            if fa::exists(real_dir.join(name)) {
                fa::symlink(real_dir.join(name), other_dir.join(name)).unwrap();
            }
        }
        fa::symlink(
            fa::try_plain_canonical("default").expect("default/ resolves"),
            other_root.join("default"),
        )
        .unwrap();
    }
    // approved exemption: the second executable's `deps/` and `default/` are directory symlinks, which need the symlink privilege on Windows; Windows substitute: none
    #[cfg(not(unix))]
    {
        eprintln!("skip: the second-executable layout needs symlinks");
        let _ = fa::remove_dir_all(&tmp);
        return;
    }

    let prog = tmp.join("p.loft");
    fa::write(
        &prog,
        "use mathnative::*;\nfn main() { println(\"{double(21)}\"); }\n",
    )
    .unwrap();
    let run = |exe: &std::path::Path| {
        loft::platform::process::harness_command(exe)
            .arg("--lib")
            .arg(&lib)
            .arg(&prog)
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("run a loft binary")
    };
    let sos = || -> Vec<std::path::PathBuf> {
        let mut v: Vec<_> = fa::read_dir(&native_auto)
            .map(|rd| {
                rd.into_iter()
                    .map(|e| e.os_spelling())
                    .filter(|p| {
                        fa::extension(p).is_some_and(|e| e == "so" || e == "dylib" || e == "dll")
                    })
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    };

    let first = run(&real);
    assert!(
        first.status.success() && String::from_utf8_lossy(&first.stdout).contains("42"),
        "the first executable runs the library: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let after_first = sos();
    assert_eq!(
        after_first.len(),
        1,
        "the first executable built one artifact"
    );

    // CONTROL: the same executable again adopts its own artifact.
    assert!(run(&real).status.success(), "control run succeeds");
    assert_eq!(
        sos(),
        after_first,
        "CONTROL FAILED: the same executable rebuilt its own artifact, so this test cannot \
         tell an identity miss from churn"
    );

    let second = run(&other);
    assert!(
        second.status.success() && String::from_utf8_lossy(&second.stdout).contains("42"),
        "the second executable runs the library: {}",
        String::from_utf8_lossy(&second.stderr)
    );
    let after_second = sos();
    assert_eq!(
        after_second.len(),
        2,
        "a different loft executable adopted the first one's artifact instead of building \
         its own — the code in it is another binary's (loft#1776)"
    );

    let _ = fa::remove_dir_all(&tmp);
}

/// loft#739 — a `hash<T[key]>` over a LIBRARY-IMPORTED struct shifted the
/// native program's type-id table, so every id baked into the emitted ops from
/// that point on named a different type than the compiler meant.
///
/// The generated `init()` REPLAYS the parse-time registration order; the type
/// ids it operates on are plain integers baked in at compile time. A keyed
/// collection that a struct field references is normally created inline right
/// after its container, so the emitter deliberately keeps it out of the
/// standalone stream. That assumption breaks when the library's own API takes
/// the keyed collection as a parameter: `fill_all` then pre-registers
/// `hash<KTile[tkey]>` while the LIBRARY is being filled — before the importing
/// program's struct exists — so its id PRECEDES its container's. Emitting it
/// inline dropped one position from the sequence and every later id came out
/// one low.
///
/// The visible damage was silent: `f#read as u16` returned null because its
/// `db_tp` const now resolved to a struct, while `as u8`, `as i16` and `as i32`
/// out of the same handle stayed correct. Which width breaks depends on where
/// the shift lands, so the test asserts all four widths and pins each value —
/// a fix that merely stops the null while reading the wrong width still fails.
///
/// `tile_count`'s parameter in `tests/lib/keyedlib.loft` is the trigger and must
/// stay; a library that only exports `KTile` does not reproduce this.
#[test]
fn keyed_collection_over_imported_struct_keeps_type_ids_aligned() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: rustc unavailable (--native needs it)");
        return;
    }

    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_i739_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let prog = tmp.join("main.loft");
    let bin = tmp.join("probe.bin");
    let bin_path = bin.to_string_lossy().replace('\\', "/");

    // `Blk` is never constructed and no store is ever bound — declaring the
    // field is the whole trigger. The four reads then prove the baked `db_tp`
    // consts still name the types the compiler chose.
    fa::write(
        &prog,
        format!(
            "use keyedlib::(KTile);\n\
             \n\
             struct Blk {{ tiles: hash<KTile[tkey]> }}\n\
             \n\
             fn main() {{\n\
             \x20   p = \"{bin_path}\";\n\
             \x20   _ = delete(p);\n\
             \x20   {{ w = file(p); w#format = LittleEndian;\n\
             \x20     w += (65 as u8);\n\
             \x20     w += (258 as i16? ?? (0 as i16));\n\
             \x20     w += (66051 as i32? ?? (0 as i32));\n\
             \x20     w += (515 as u16? ?? (0 as u16)); }}\n\
             \x20   f = file(p); f#format = LittleEndian;\n\
             \x20   a = f#read as u8;\n\
             \x20   b = f#read as i16;\n\
             \x20   c = f#read as i32;\n\
             \x20   d = f#read as u16;\n\
             \x20   println(\"{{a}} {{b}} {{c}} {{d}}\");\n\
             }}\n"
        ),
    )
    .unwrap();

    let mut outputs = Vec::new();
    for mode in ["--interpret", "--native"] {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg(mode)
            .arg("--lib")
            .arg("tests/lib")
            .arg(&prog)
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("run the loft binary");
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "{mode} exited non-zero.\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        // A drift is reported by `Stores::verify_schema_ids`, which names the
        // first id where the generated schema and the compiler's disagree.
        assert!(
            !stderr.contains("diverges from the compiler"),
            "{mode}: the generated schema drifted from the compiler's.\n{stderr}"
        );
        assert!(
            stdout.trim() == "65 258 66051 515",
            "{mode}: a sized read resolved its `db_tp` to the wrong type — \
             expected `65 258 66051 515`, got `{}`",
            stdout.trim()
        );
        outputs.push(stdout);
    }
    // The interpreter was correct throughout, so equality is the standing
    // guarantee this regression broke — assert it rather than only the values.
    assert_eq!(
        outputs[0], outputs[1],
        "the two backends disagree on the sized reads"
    );

    let _ = fa::remove_dir_all(&tmp);
}

/// loft#746 — with the same second declaration in play, INSERTING into a
/// separate keyed collection over that library struct aborted.
///
/// Same fixture and same trigger as the test above: `use keyedlib::(KTile)`
/// pre-registers `hash<KTile[tkey]>` while the LIBRARY is filled, then `Blk`'s
/// field registers it again from the importing program.  There the damage was a
/// sized read answering null; here it is `record_new` resolving the insert's
/// element type to `Blk` — a struct, not a collection — and raising "Cannot add
/// to none-structure 'Blk'" from `src/database/structures.rs`.  Deleting the
/// `Blk` line makes the identical program run, which is what made the report
/// read as "an unused declaration breaks an unrelated insert".
///
/// This needs its own guard: `LOFT_STRICT_SCHEMA_IDS` stays SILENT on this
/// shape, so the schema-drift assertion in the test above does not cover it.
/// Both the loop count and `tile_count` are asserted — the count alone passes on
/// a build that inserts nothing, and passing the collection back through the
/// library's own API is what proves the element type survived the round trip.
#[test]
fn inserting_into_a_keyed_collection_over_an_imported_struct_works() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: rustc unavailable (--native needs it)");
        return;
    }

    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_i746_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let prog = tmp.join("main.loft");

    // `Blk` is never constructed — declaring the field is the whole trigger, so
    // it must stay. The keys are large and scattered because the report's were;
    // they are not load-bearing (0.. behaves the same), but keeping them costs
    // nothing and matches the shape that was filed.
    fa::write(
        &prog,
        "use keyedlib::(KTile, tile_count);\n\
         \n\
         struct Blk { tiles: hash<KTile[tkey]> }\n\
         \n\
         fn main() {\n\
         \x20   idx: hash<KTile[tkey]> = [];\n\
         \x20   for i in 0..100 { idx += KTile { tkey: 128000000 + i, name: \"t{i}\" }; }\n\
         \x20   n = 0;\n\
         \x20   for t in idx { n += 1; }\n\
         \x20   println(\"{n} {tile_count(idx)}\");\n\
         }\n",
    )
    .unwrap();

    let mut outputs = Vec::new();
    for mode in ["--interpret", "--native"] {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg(mode)
            .arg("--lib")
            .arg("tests/lib")
            .arg(&prog)
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("run the loft binary");
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "{mode} exited non-zero — the insert resolved its element type to a \
             non-collection.\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(
            stdout.trim() == "100 100",
            "{mode}: expected `100 100`, got `{}`",
            stdout.trim()
        );
        outputs.push(stdout);
    }
    assert_eq!(
        outputs[0], outputs[1],
        "the two backends disagree on the keyed inserts"
    );

    let _ = fa::remove_dir_all(&tmp);
}

/// loft#715's tail — a package's `native-auto/` stays BOUNDED.
///
/// A new artifact appears per distinct KEY, and nothing else collects the old ones.
/// Measured before this guard existed: `tests/lib/typeshift/native-auto` held 532
/// artifacts and 9.1 GB, growing ~28 MB per suite run, and the tree carried 25 GB
/// of it.  Disk, not correctness — which is exactly why nobody looked.
///
/// A hosted C unit (`@PLN206`) runs in any program, so its key is the loft that built it,
/// its build switches and the versions of the packages it carries — no longer the
/// consumer's type layout.  What accumulates now is one artifact per loft build, which one
/// test process cannot mint, so the directory is SEEDED with more stale artifacts of the
/// family than the keep window, each older than the next, and one real run builds its own
/// artifact on top.  The count is what carries this: a fix that pruned nothing would still
/// leave every program RUNNING, so no behavioural assertion can see it.
// @speed 1.1
#[test]
fn a_packages_artifact_directory_stays_bounded() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_prune_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    // A private copy, for the same reason the two tests above take one: this
    // COUNTS `native-auto/`, so it must own it.
    let lib = private_lib(&tmp, &["mathnative"]);
    let native_auto = lib.join("mathnative/native-auto");
    fa::create_dir_all(&native_auto).unwrap();
    let family = loft::opt::native_key::auto_cdylib_stem(&lib.join("mathnative").to_string_lossy());
    let day = std::time::Duration::from_secs(86_400);
    let long_ago = std::time::SystemTime::now() - 100 * day;

    // loft#831, residual half — a stand-in for the `[c] shim` cdylib a package builds
    // into this same directory. It is seeded OLDEST because the sweep orders by mtime and
    // a shim is content-keyed and built exactly ONCE: it is permanently the oldest file,
    // and therefore the first thing an age-ordered sweep takes. Deleting an auto-native
    // artifact costs a rebuild; deleting the shim deletes the only definition of the
    // package's `#c` symbols, and the next run dies with "symbol not found — or check the
    // spelling", naming neither the library nor the sweep. Reproduced against
    // `tests/fixtures/sqldb/sqlite` before the fix: saturate, run once, shim gone, exit 101.
    let shim = native_auto.join(loft::opt::native_key::platform_cdylib_name(
        "mathnative_shim_00000000deadbeef",
    ));
    assert!(
        write_decoy_cdylib(&shim, &[], &tmp),
        "cc could not build the stand-in shim"
    );
    fa::set_modified(&shim, long_ago).unwrap();

    // Twelve stale artifacts of the family, as twelve earlier loft builds leave them: each
    // its own key, each a day newer than the one before, all older than the run below.
    let seeded = 12;
    let stale: Vec<std::path::PathBuf> = (1..=seeded)
        .map(|i| {
            let so = native_auto.join(loft::opt::native_key::platform_cdylib_name(&format!(
                "{family}_{i:016x}"
            )));
            assert!(
                write_decoy_cdylib(&so, &[], &tmp),
                "cc could not build stale artifact {i}"
            );
            fa::set_modified(&so, long_ago + u32::try_from(i).unwrap() * day).unwrap();
            // The unit's C, which a build writes beside its library.
            fa::write(
                native_auto.join(format!("{family}_{i:016x}.c")),
                "/* unit */\n",
            )
            .unwrap();
            so
        })
        .collect();

    let prog = tmp.join("main.loft");
    fa::write(
        &prog,
        "use mathnative::*;\nfn main() { println(\"{double(21)}\"); }\n",
    )
    .unwrap();
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--lib")
        .arg(&lib)
        .arg(&prog)
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("run the loft binary");
    assert!(
        out.status.success(),
        "the program must still RUN — pruning is a disk policy, never a failure.\nstderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "42\n",
        "the program produced the wrong answer"
    );

    // The sweep bounds only the family it BUILT, so the shim is not counted here; the
    // LIBRARIES only, not the generated source each artifact leaves beside it.
    let survivors: Vec<String> = fa::read_dir(&native_auto)
        .map(|rd| {
            rd.iter()
                .filter(|e| fa::has_extension(*e, std::env::consts::DLL_EXTENSION))
                .filter_map(|e| e.file_name())
                .filter(|n| n.contains(&family))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    // The CONTROL: the run built an artifact of its own, so the directory held
    // `seeded + 1` of the family and the sweep had to take some.
    let built = survivors.iter().any(|n| {
        !stale
            .iter()
            .any(|s| fa::file_name(s).is_some_and(|f| f == *n))
    });
    assert!(
        built,
        "the run built no artifact of its own, so no sweep ran and this test proves \
         nothing about pruning — survivors: {survivors:#?}"
    );
    assert!(
        survivors.len() <= 8,
        "`native-auto/` holds {} auto-native artifacts after {seeded} stale ones and a \
         build; it must keep at most the 8 most recent (`KEEP_ARTIFACTS`):\n{survivors:#?}",
        survivors.len()
    );
    // The most recent are what stays: the oldest stale artifact goes, the newest stays.
    assert!(
        !fa::exists(&stale[0]) && fa::exists(&stale[seeded - 1]),
        "the sweep must take the OLDEST artifacts:\n{survivors:#?}"
    );
    // A pruned artifact's C goes with it: kept, one ~1.6 MB unit per earlier build stays forever.
    assert!(
        !fa::exists(native_auto.join(format!("{family}_{:016x}.c", 1)))
            && fa::exists(native_auto.join(format!("{family}_{seeded:016x}.c"))),
        "the sweep must take a pruned artifact's C with it, and keep a kept one's"
    );
    // And the sweep took nothing that was not its own: a `[c]` shim living in the same
    // directory would take the package's whole `#c` surface with it (loft#831).
    assert!(
        fa::exists(&shim),
        "the sweep deleted a foreign library from native-auto/"
    );

    let _ = fa::remove_dir_all(&tmp);
}

// ── loft#831 — a cdylib that cannot be dispatched through must INTERPRET ─────
//
// The auto-native model has always promised a fallback: "a library that can't
// compile native silently interprets, no `exit`, no `OpStaticCall` to an unbuilt
// symbol."  It was enforced against the wrong fact.  Marking happened because the
// BUILD succeeded, and a build succeeding does not mean this process can dispatch
// through the result — the artifact can be linked against a different
// `libloft.rlib`, be missing a system library, or be replaced by a concurrent
// build between the freshness check and the load.  `byte_code` had by then emitted
// `OpStaticCall` to a symbol nothing would wire, and the first call hit the
// `compile.rs` panic stub (exit 101) with the loft body it was compiled from
// sitting in the same process, ready to run.
//
// crawler measured the consequence: their 88-test gate is green serially and loses
// a DIFFERENT test on each parallel run, which cost them a 15x speedup because a
// suite that fails somewhere new each time is worse than a slow one.
//
// The fix asks the question whose answer matters — load the artifact and `dlsym`
// each bridge — before deciding to dispatch, so an unresolvable symbol simply
// leaves its function interpreting.  Loading also PINS the image for the process,
// so a concurrent prune or rebuild cannot invalidate the decision afterwards.
//
// The fixture is a real artifact replaced by a valid cdylib that exports no
// `loft_shared_*` symbol.  That shape is adopted by every freshness check there
// is: the file exists, it is newer than the sources, it opens, and it declares no
// type layout — which `artifact_matches_layout` reads as "a hand-written cdylib,
// fine to adopt".  Verified against this exact fixture: with the probe removed,
// `--interpret` dies at `compile.rs:365` with exit 101.

/// Compile a stand-in cdylib at `at`, exporting exactly `exports` (bare
/// `uint64_t f(void)` stubs), with the C compiler that builds the real units
/// (`platform::c_unit_compiler`).  With none, it is the artifact that loads and
/// resolves nothing; with one, it forces the PARTIAL case — some functions
/// dispatch native and the rest interpret, in the same run.
fn write_decoy_cdylib(at: &std::path::Path, exports: &[&str], scratch: &std::path::Path) -> bool {
    let src = scratch.join("decoy.c");
    let mut body = String::from("#include <stdint.h>\n");
    for sym in exports {
        body.push_str(&format!("uint64_t {sym}(void) {{ return 0; }}\n"));
    }
    // A cdylib with no exports at all still links; the marker keeps it non-empty.
    body.push_str("uint64_t loft_decoy_marker(void) { return 0; }\n");
    fa::write(&src, body).expect("write the decoy source");
    loft::platform::process::harness_command(loft::platform::c_unit_compiler())
        .args(["-shared", "-fPIC", "-o"])
        .arg(at)
        .arg(&src)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// The one auto-built artifact under `dir`.
fn sole_artifact(dir: &std::path::Path) -> std::path::PathBuf {
    let ext = std::env::consts::DLL_EXTENSION;
    let mut found: Vec<std::path::PathBuf> = fa::read_dir(dir)
        .expect("read native-auto")
        .into_iter()
        .map(|e| e.os_spelling())
        .filter(|p| fa::has_extension(p, ext))
        .collect();
    assert_eq!(found.len(), 1, "expected exactly one artifact in {dir:?}");
    found.pop().expect("the artifact")
}

#[test]
fn an_unwirable_cdylib_interprets_instead_of_panicking() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_831_unwirable_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let prog = tmp.join("main.loft");
    fa::write(
        &prog,
        "use mathnative::*;\n\
         fn main() {\n\
         \x20   println(\"{double(21)}\");\n\
         \x20   println(\"{add(3, 4)}\");\n\
         \x20   println(\"{factorial(5)}\");\n\
         }\n",
    )
    .unwrap();
    let lib = private_lib(&tmp, &["mathnative"]);
    let native_auto = lib.join("mathnative/native-auto");

    let run = |extra: &[(&str, &str)]| {
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        // `--interpret`: under `--native` the library's functions compile into the
        // whole-program binary and the cdylib is never dispatched to, so the
        // interpreter is the backend that can reach the stub at all.
        cmd.arg("--interpret")
            .arg("--lib")
            .arg(&lib)
            .arg(&prog)
            .env("LOFT_NO_CACHE", "1");
        for (k, v) in extra {
            cmd.env(k, v);
        }
        cmd.output().expect("run the loft binary")
    };

    // 1. A real run first — this builds the artifact whose place the decoy takes.
    let first = run(&[]);
    assert!(
        first.status.success(),
        "the baseline native-dispatch run must pass.\nstderr:\n{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&first.stdout), "42\n7\n120\n");

    // 2. Replace it with a cdylib that loads and exports no bridge at all.
    let artifact = sole_artifact(&native_auto);
    assert!(
        write_decoy_cdylib(&artifact, &[], &tmp),
        "cc could not build the decoy cdylib"
    );

    let out = run(&[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    // The whole point: same answers, from the interpreted bodies.
    assert!(
        out.status.success(),
        "an unwirable cdylib must not take the program down (loft#831).\n\
         stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert_eq!(
        stdout, "42\n7\n120\n",
        "the interpreted fallback must produce identical results"
    );
    assert!(
        !stderr.contains("could not be wired"),
        "nothing may be marked for cdylib dispatch once the probe fails.\nstderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("native function not loaded"),
        "the compile.rs panic stub must be unreachable.\nstderr:\n{stderr}"
    );
    // One line for the library, naming what fell back — not one per function.
    assert!(
        stderr.contains("runs 3 function(s) interpreted this run"),
        "the fallback must be reported once, with a count.\nstderr:\n{stderr}"
    );

    // 3. `LOFT_REQUIRE_NATIVE` exists so a performance run can never silently
    //    interpret.  This is a native→interpreter degrade, so it must hard-fail
    //    and name itself — the same contract the build-failure arm already has.
    let strict = run(&[("LOFT_REQUIRE_NATIVE", "1")]);
    let strict_err = String::from_utf8_lossy(&strict.stderr);
    assert!(
        !strict.status.success(),
        "LOFT_REQUIRE_NATIVE must refuse a run that would interpret.\nstderr:\n{strict_err}"
    );
    assert!(
        strict_err.contains("LOFT_REQUIRE_NATIVE is set"),
        "the refusal must name the env var.\nstderr:\n{strict_err}"
    );

    let _ = fa::remove_dir_all(&tmp);
}

/// The PARTIAL cell: an artifact exporting SOME of the export set's bridges.
/// Marking has to split — the resolvable function dispatches native, the rest
/// interpret — rather than being all-or-nothing in either direction.  The
/// exported bridge is deliberately one the script never calls, so nothing
/// dispatches into the stand-in's (deliberately wrong-ABI) body.
#[test]
fn a_partially_exporting_cdylib_marks_only_what_resolves() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("loft_831_partial_{pid}"));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).unwrap();
    let prog = tmp.join("main.loft");
    fa::write(
        &prog,
        "use mathnative::*;\n\
         fn main() {\n\
         \x20   println(\"{double(21)}\");\n\
         \x20   println(\"{add(3, 4)}\");\n\
         }\n",
    )
    .unwrap();
    let lib = private_lib(&tmp, &["mathnative"]);
    let native_auto = lib.join("mathnative/native-auto");

    let run = || {
        loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg("--interpret")
            .arg("--lib")
            .arg(&lib)
            .arg(&prog)
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("run the loft binary")
    };

    assert!(run().status.success(), "baseline run");
    let artifact = sole_artifact(&native_auto);
    assert!(
        write_decoy_cdylib(&artifact, &["loft_shared_mathnative__n_factorial"], &tmp),
        "cc could not build the decoy cdylib"
    );

    let out = run();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "partial resolution must still run.\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert_eq!(stdout, "42\n7\n");
    assert!(
        stderr.contains("runs 2 function(s) interpreted this run"),
        "exactly the two unresolvable functions fall back — factorial's bridge \
         resolved, so it stays marked.\nstderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("could not be wired"),
        "a marked function must be one that wires.\nstderr:\n{stderr}"
    );

    let _ = fa::remove_dir_all(&tmp);
}

/// loft#1663 — a library function served by its auto-built cdylib and called THROUGH A
/// FN-REF answers the record it built, whatever its body's shape.
///
/// A fn-ref call hands the callee a return buffer that is a real store with no record in
/// it (`stores.null()`, `pos` 8).  The shared bridge treated only `rec == 0 && pos == 0`
/// as "no destination", so that buffer passed as a destination: the bridge wrote the
/// result into record 0 and the caller read `null`.  It showed only where the callee
/// WROTE into the handed buffer — `return <call>;` forwarding a scalar record (the
/// value-record tuple is written into the buffer) — and not where the callee minted its
/// own store, which is why the expression body and a record holding text were right.
///
/// The cells cross the destination kinds the bridge tests (record, struct-enum, vector
/// — the last keeps the pair, since a store with `rec == 0` there is a valid empty
/// vector) with the two ways a fn-ref reaches the call (a local, a parameter), and a
/// loop that forwards per iteration.  Every expected value is written out by hand.
// @speed 1.2
#[test]
fn a_fn_ref_call_into_a_native_library_answers_the_record_it_built() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("loft_n3_1663_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let pkg = tmp.join("lib/fwd1663");
    fa::create_dir_all(pkg.join("src")).unwrap();
    fa::write(
        pkg.join("loft.toml"),
        "[package]\nname = \"fwd1663\"\nversion = \"0.1.0\"\nloft = \">=0.8\"\n\n\
         [library]\nentry = \"src/fwd1663.loft\"\ncompile = \"native\"\n",
    )
    .unwrap();
    fa::write(
        pkg.join("src/fwd1663.loft"),
        "pub struct St { pub size: float }\n\
         pub fn default_st() -> St { return St { size: 1.0 }; }\n\
         pub fn unit(_id: integer) -> St { return default_st(); }\n\
         pub fn mk(k: integer) -> St { return St { size: k as float }; }\n\
         pub fn fwd(k: integer) -> St { return mk(k); }\n\
         pub enum Sh { Circle { pub r: float }, Box { pub w: float } }\n\
         pub fn mk_sh() -> Sh { return Box { w: 2.5 }; }\n\
         pub fn sh(_id: integer) -> Sh { return mk_sh(); }\n\
         pub fn mkv() -> vector<integer> { return [7, 8, 9]; }\n\
         pub fn vs(_id: integer) -> vector<integer> { return mkv(); }\n",
    )
    .unwrap();
    let prog = tmp.join("main.loft");
    fa::write(
        &prog,
        "use fwd1663::*;\n\
         fn call_it(f: fn(integer) -> fwd1663::St) -> float { b = f(0); b.size }\n\
         fn main() {\n\
         \x20 a = unit(0);\n\
         \x20 r = unit;\n\
         \x20 b = r(0);\n\
         \x20 println(\"direct={a.size} via_ref={b.size} via_param={call_it(unit)}\");\n\
         \x20 f = fwd;\n\
         \x20 s = 0.0;\n\
         \x20 for i in 0..6 { c = f(i); s += c.size; }\n\
         \x20 println(\"sum={s}\");\n\
         \x20 g = sh;\n\
         \x20 match g(0) { fwd1663::Box { w } => println(\"box={w}\"), fwd1663::Circle { r } => println(\"circle={r}\") }\n\
         \x20 h = vs;\n\
         \x20 v = h(0);\n\
         \x20 println(\"len={len(v)} last={v[2]}\");\n\
         }\n",
    )
    .unwrap();
    let run = || {
        loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .args(["--interpret", "--lib"])
            .arg(tmp.join("lib"))
            .arg(&prog)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_STORES", "warn")
            .output()
            .expect("run the loft binary")
    };
    // The first run interprets the library while it builds the cdylib; the SECOND is the
    // one that dispatches into it, and the one the defect lived in.
    let _ = run();
    let out = run();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "loft exited non-zero.\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let built = fa::read_dir(pkg.join("native-auto")).is_ok_and(|rd| {
        rd.iter().any(|e| {
            let n = e.file_name().unwrap_or_default();
            n.contains("loft_auto_fwd1663")
                && (n.ends_with(".so") || n.ends_with(".dll") || n.ends_with(".dylib"))
        })
    });
    assert!(
        built,
        "the library's cdylib was not built — the native path was not taken"
    );
    // 0+1+2+3+4+5 = 15; `Box { w: 2.5 }`; `[7, 8, 9]`.
    assert_eq!(
        stdout, "direct=1 via_ref=1 via_param=1\nsum=15\nbox=2.5\nlen=3 last=9\n",
        "a fn-ref call into the native library answered the wrong value\nstderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("leak"),
        "the fn-ref calls leaked a store:\n{stderr}"
    );
    let _ = fa::remove_dir_all(&tmp);
}

/// A registry library's auto-native artifact is named by the PACKAGES compiled into it, not
/// only by the type layout: a dependency's version is part of what the artifact is.
///
/// `chainver` calls into `depver`, so its cdylib carries `depver`'s code.  Two consumers
/// that resolve `depver` differently — one locks 0.1.0, the other takes the newest `^0.1`,
/// 0.1.2 — have identical type layouts, and the artifact name (#461, loft#715) was the
/// layout alone.  So whichever consumer built first decided the answer for the other, in
/// either order, without a word; `chainver`'s `native-auto/` is shared by every consumer on
/// the box.  Measured before the fix: the second run printed the first run's version.
#[test]
fn a_dependency_version_is_part_of_its_users_native_artifact() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("loft_n3_depver_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let reg = tmp.join("home/.loft/registry");
    let put = |path: std::path::PathBuf, body: &str| {
        fa::create_dir_all(path.parent().unwrap()).unwrap();
        fa::write(path, body).unwrap();
    };
    for v in ["0.1.0", "0.1.2"] {
        let dir = reg.join(format!("depver-{v}"));
        put(
            dir.join("loft.toml"),
            &format!(
                "[package]\nname = \"depver\"\nversion = \"{v}\"\nloft = \">=0.8\"\n\n\
                 [library]\nentry = \"src/depver.loft\"\n"
            ),
        );
        put(
            dir.join("src/depver.loft"),
            &format!("pub fn dep_id() -> text {{ return \"depver-{v}\"; }}\n"),
        );
    }
    let chain = reg.join("chainver-0.1.0");
    put(
        chain.join("loft.toml"),
        "[package]\nname = \"chainver\"\nversion = \"0.1.0\"\nloft = \">=0.8\"\n\n\
         [library]\nentry = \"src/chainver.loft\"\n\n[dependencies]\ndepver = \"^0.1\"\n",
    );
    put(
        chain.join("src/chainver.loft"),
        "use depver;\npub fn chain_id() -> text { return \"via {depver::dep_id()}\"; }\n",
    );
    let lock = |pins: &[(&str, &str)]| {
        let mut out = String::from("schema_version = 1\n");
        for (name, v) in pins {
            out.push_str(&format!(
                "\n[[package]]\nname = \"{name}\"\nversion = \"{v}\"\nurl = \"http://127.0.0.1:1/x\"\n\
                 sha256 = \"00\"\nsource = \"registry\"\n"
            ));
        }
        out
    };
    let project = |tag: &str, pins: &[(&str, &str)]| {
        let dir = tmp.join(tag);
        put(
            dir.join("loft.toml"),
            "[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n[dependencies]\nchainver = \"=0.1.0\"\n",
        );
        put(dir.join("loft.lock"), &lock(pins));
        put(
            dir.join("src/s.loft"),
            "use chainver;\nfn main() { println(chainver::chain_id()); }\n",
        );
        dir
    };
    let locked = project("locked", &[("chainver", "0.1.0"), ("depver", "0.1.0")]);
    let newest = project("newest", &[("chainver", "0.1.0")]);
    let run = |dir: &std::path::Path| {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg("--interpret")
            .arg("src/s.loft")
            .current_dir(dir)
            .env("LOFT_HOME", tmp.join("home"))
            .env("LOFT_OFFLINE", "1")
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_REGISTRY_URL", "http://127.0.0.1:1/index.json")
            .output()
            .expect("run the loft binary");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    // Both orders: the defect let whichever ran FIRST decide for the other.
    let first = [run(&locked), run(&newest)];
    let _ = fa::remove_dir_all(chain.join("native-auto"));
    let second = [run(&newest), run(&locked)];
    let artifacts = fa::read_dir(chain.join("native-auto"))
        .map(|d| {
            d.iter()
                .filter(|e| {
                    let name = e.file_name().unwrap_or_default();
                    [".so", ".dylib", ".dll"].iter().any(|x| name.ends_with(x))
                })
                .count()
        })
        .unwrap_or(0);
    let _ = fa::remove_dir_all(&tmp);
    assert_eq!(
        first,
        ["via depver-0.1.0", "via depver-0.1.2"],
        "locked, then newest"
    );
    assert_eq!(
        second,
        ["via depver-0.1.2", "via depver-0.1.0"],
        "newest, then locked"
    );
    assert_eq!(
        artifacts, 2,
        "each resolution names its own artifact, so the second order built two as well"
    );
}

/// Two compiled libraries that each export a function of one name answer with their own
/// (loft#2507; @C97: a library's public symbols live under its module).  The host finds a library's
/// bridge by name across every library it loaded, so the name carries the library's own:
/// with the bare name, all three calls below ran the first library's `total`.  By hand, for
/// n = 4 (0 + 1 + 2 + 3 = 6): 6 + 11, 6 + 22, 6 + 33.
///
/// @falsified-at fb83c7c2e + this change: `library_bridge_ident` without the library's name
/// answers `17 17 17`.
#[test]
fn two_compiled_libraries_exporting_one_name_each_answer_their_own() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc on PATH");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("loft_n3_samename_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    for (pkg, base) in [("samea", 11), ("sameb", 22), ("samec", 33)] {
        let dir = tmp.join("lib").join(pkg);
        fa::create_dir_all(dir.join("src")).unwrap();
        fa::write(
            dir.join("loft.toml"),
            format!(
                "[package]\nname = \"{pkg}\"\nversion = \"0.1.0\"\n\n\
                 [library]\nentry = \"src/{pkg}.loft\"\ncompile = \"native\"\n"
            ),
        )
        .unwrap();
        fa::write(
            dir.join("src").join(format!("{pkg}.loft")),
            format!(
                "pub fn total(n: integer) -> integer {{\n  t = {base};\n  \
                 for i in 0..n {{ t += i; }}\n  t\n}}\n"
            ),
        )
        .unwrap();
    }
    let prog = tmp.join("main.loft");
    fa::write(
        &prog,
        "use samea;\nuse sameb;\nuse samec;\n\
         fn main() {\n  for n in [4] {\n    \
         println(\"{samea::total(n)} {sameb::total(n)} {samec::total(n)}\");\n  }\n}\n",
    )
    .unwrap();
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .env("LOFT_REQUIRE_NATIVE", "1")
        .arg("--interpret")
        .arg("--lib")
        .arg(tmp.join("lib"))
        .arg(&prog)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "17 28 39\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fa::remove_dir_all(&tmp);
}
