// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @PLN86 — the sandbox, end-to-end through the `loft` binary: a program's
//! `[sandbox]` policy loads from `loft.toml`, a violating sandboxed program is
//! rejected at load with an actionable error, a clean one is admitted and runs, and
//! a clean sandboxed program also runs on `--native` (admission is backend-agnostic —
//! the forced interpret-only was dropped, an admitted script is fault-free on both).

use loft::file_access as fa;

fn loft_bin() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}
fn workspace_root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Write `prog.loft` + `loft.toml` into a fresh temp dir, run the binary (the
/// stdlib is found relative to the workspace root), return `(success, stderr)`.
fn run(name: &str, prog: &str, toml: &str, native: bool) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!("loft_sbcli_{}_{name}", std::process::id()));
    let _ = fa::create_dir_all(&dir);
    fa::write(dir.join("prog.loft"), prog).unwrap();
    fa::write(dir.join("loft.toml"), toml).unwrap();
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    if native {
        cmd.arg("--native");
    }
    cmd.arg("--timeout")
        .arg("60")
        .arg(dir.join("prog.loft"))
        .current_dir(workspace_root());
    let out = cmd.output().expect("failed to invoke loft binary");
    let _ = fa::remove_dir_all(&dir);
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const POLICY: &str = "[sandbox]\nmod = [\"fn:scripted\"]\n[profile.mod]\nallow_libs = [\"code\"]\n";

/// A sandboxed def reaching `mtime` (fs#read) under a policy that grants only
/// `code` is rejected, with the actionable error naming the symbol + group + fix.
#[test]
fn sandboxed_capability_violation_is_rejected() {
    let prog = "fn scripted() -> integer { mtime(\"x\") }\nfn main() -> integer { scripted() }\n";
    let (ok, err) = run("viol", prog, POLICY, false);
    assert!(!ok, "a violating sandboxed program must be rejected");
    assert!(
        err.contains("admission violation")
            && err.contains("mtime")
            && err.contains("fs#read")
            && err.contains("fix:"),
        "stderr: {err}"
    );
}

/// Sandboxed recursion is rejected at admission — and the fix-it hands the
/// user the supported path (Goal F): the stdlib's recursion-free traversal
/// (`Walkable` + `tree_walk`), since a tree walk is what most rejected
/// recursion is doing.
#[test]
fn sandboxed_recursion_rejection_names_tree_walk() {
    let prog = "struct Tn { t_v: integer, t_kids: vector<Tn> }\n\
                fn scripted(sn: Tn) -> integer {\n\
                  st = sn.t_v;\n\
                  for sk in sn.t_kids { st += scripted(sk); }\n\
                  return st;\n\
                }\n\
                fn main() -> integer { scripted(Tn { t_v: 5, t_kids: [] }) }\n";
    let (ok, err) = run("recur", prog, POLICY, false);
    assert!(!ok, "sandboxed recursion must be rejected");
    assert!(
        err.contains("recursion is not permitted")
            && err.contains("fix:")
            && err.contains("tree_walk")
            && err.contains("Walkable"),
        "the rejection must name the recursion-free traversal; stderr: {err}"
    );
}

/// A clean sandboxed program (only `code`-library arithmetic) is admitted and
/// runs (force-interpreted).
#[test]
fn sandboxed_clean_program_is_admitted() {
    let prog = "fn scripted() -> integer { 21 + 21 }\nfn main() -> integer { scripted() }\n";
    let (ok, err) = run("clean", prog, POLICY, false);
    assert!(
        ok,
        "a clean sandboxed program must be admitted + run; stderr: {err}"
    );
}

/// A clean sandboxed program runs on `--native` too: admission is backend-agnostic
/// (an admitted script is total + fault-free on both backends), so the forced
/// interpret-only was dropped and `--native` is no longer refused.
#[test]
fn sandboxed_clean_program_runs_on_native() {
    let prog = "fn scripted() -> integer { 21 + 21 }\nfn main() -> integer { scripted() }\n";
    let (ok, err) = run("native", prog, POLICY, true);
    assert!(
        ok,
        "a clean sandboxed program must be admitted + run on --native; stderr: {err}"
    );
    assert!(
        !err.contains("interpret-only"),
        "--native must no longer be refused for sandboxed code: {err}"
    );
}

/// @PLN86 — the program warm-cache must NOT bypass admission.  A whole-program
/// warm load restores the IR without re-parsing, so `def_sandbox` would never form
/// and admission would be skipped; and the cache is keyed by program CONTENT, not
/// policy.  So a program admitted under a permissive policy,
/// then run UNCHANGED under a tightened policy, must still be re-admitted — and
/// rejected.  Runs with the program cache on (`LOFT_NO_CACHE` removed) and an
/// isolated `LOFT_HOME`, so run 1 writes a warm cache that run 2 must ignore.
#[test]
fn warm_program_cache_does_not_bypass_admission() {
    let dir = std::env::temp_dir().join(format!("loft_sbcache_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    let home = dir.join("home");
    fa::create_dir_all(&home).unwrap();
    let prog = dir.join("prog.loft");
    fa::write(
        &prog,
        "fn scripted() -> integer { mtime(\"Cargo.toml\") }\n\
         fn main() -> integer { scripted() }\n",
    )
    .unwrap();

    let run = |toml: &str| -> (bool, String) {
        fa::write(dir.join("loft.toml"), toml).unwrap();
        let out = loft::platform::process::harness_command(loft_bin())
            .env_remove("LOFT_NO_CACHE")
            .env("LOFT_HOME", &home)
            .arg("--timeout")
            .arg("60")
            .arg(&prog)
            .current_dir(workspace_root())
            .output()
            .expect("failed to invoke loft binary");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    // permissive: fs#read granted → admitted, runs, and WARMS the program cache.
    let permissive = "[sandbox]\nmod = [\"fn:scripted\"]\n\
                      [profile.mod]\nallow_libs = [\"code\"]\nallow = [\"fs#read\"]\n";
    let (ok1, err1) = run(permissive);
    assert!(ok1, "permissive run must be admitted and run: {err1}");

    // tightened (fs#read withdrawn): the SAME program must be rejected even though
    // a warm cache now exists — no bypass.
    let restrictive = "[sandbox]\nmod = [\"fn:scripted\"]\n\
                       [profile.mod]\nallow_libs = [\"code\"]\n";
    let (ok2, err2) = run(restrictive);
    let _ = fa::remove_dir_all(&dir);
    assert!(
        !ok2,
        "the tightened policy must reject on the warm run (admission not bypassed): {err2}"
    );
    assert!(
        err2.contains("admission violation") && err2.contains("fs#read"),
        "warm-run rejection must name the capability: {err2}"
    );
}

/// `@FR-Cap-Deny` — a sandboxed function in a library file is judged on every native build, not
/// only on the first.  A per-file build places a library whose header is stored, and a placed
/// library has no body to judge, so a sandboxed program is built whole.  Three histories, each
/// for `loft prog.loft` and for `loft --tests --native`: the file replaced under one policy, a
/// policy added, a policy tightened.
#[test]
fn a_sandboxed_library_file_is_judged_on_every_native_build() {
    const ADMITTED: &str = "pub fn scripted() -> integer { 21 + 21 }\n";
    const REACHES_FS: &str = "pub fn scripted() -> integer { mtime(\"loft.toml\") }\n";
    const NONE: &str = "";
    const STRICT: &str =
        "[sandbox]\nplug = [\"lib/plug.loft\"]\n[profile.plug]\nallow_libs = [\"code\"]\n";
    const OPEN: &str = "[sandbox]\nplug = [\"lib/plug.loft\"]\n[profile.plug]\n\
                        allow_libs = [\"code\"]\nallow = [\"fs#read\"]\n";
    let histories = [
        ("replaced", ADMITTED, STRICT),
        ("added", REACHES_FS, NONE),
        ("tightened", REACHES_FS, OPEN),
    ];
    let root = std::env::temp_dir().join(format!("loft_sblib_{}", std::process::id()));
    let _ = fa::remove_dir_all(&root);
    std::thread::scope(|s| {
        for (name, first_lib, first_policy) in histories {
            for tests in [false, true] {
                let dir = root.join(format!("{name}_{tests}"));
                s.spawn(move || {
                    fa::create_dir_all(dir.join("lib")).unwrap();
                    fa::create_dir_all(dir.join("home")).unwrap();
                    fa::write(
                        dir.join("prog.loft"),
                        "use plug;\nfn main() { assert(plug::scripted() != 0, \"ran\"); }\n\
                         #test\nfn test_it() { assert(plug::scripted() != 0, \"ran\"); }\n",
                    )
                    .unwrap();
                    let run = |lib: &str, policy: &str| -> (bool, String) {
                        fa::write(dir.join("lib/plug.loft"), lib).unwrap();
                        fa::write(dir.join("loft.toml"), policy).unwrap();
                        let mut cmd = loft::platform::process::harness_command(loft_bin());
                        cmd.env_remove("LOFT_NO_CACHE")
                            .env_remove("LOFT_PER_FILE")
                            .env("LOFT_HOME", dir.join("home"));
                        if tests {
                            cmd.arg("--tests");
                        }
                        let out = cmd
                            .arg("--native")
                            .arg(dir.join("prog.loft"))
                            .current_dir(workspace_root())
                            .output()
                            .expect("failed to invoke loft binary");
                        let mut said = String::from_utf8_lossy(&out.stdout).into_owned();
                        said.push_str(&String::from_utf8_lossy(&out.stderr));
                        (out.status.success(), said)
                    };
                    let (ok, said) = run(first_lib, first_policy);
                    assert!(ok, "{name}, tests={tests}: the first build runs: {said}");
                    // Twice: a refused build must not leave a state the next one accepts.
                    for round in 1..=2 {
                        let (ok, said) = run(REACHES_FS, STRICT);
                        assert!(
                            !ok && said.contains("fs#read"),
                            "{name}, tests={tests}, build {round} under the policy: {said}"
                        );
                    }
                });
            }
        }
    });
    let _ = fa::remove_dir_all(&root);
}

/// A raw field write to heap data in a sandboxed def is rejected (2.4) — mutation
/// must go through a `*.write` op; construction stays fine.
#[test]
fn sandboxed_raw_write_is_rejected() {
    let prog = "struct Ent { health: integer }\n\
                fn scripted(e: Ent) -> integer { e.health = 0; e.health }\n\
                fn main() -> integer { scripted(Ent { health: 5 }) }\n";
    let (ok, err) = run("rawwrite", prog, POLICY, false);
    assert!(!ok, "a raw write to host data must be rejected");
    assert!(
        err.contains("raw write") && err.contains("fix:"),
        "stderr: {err}"
    );
}

/// @PLN86 F12 — `loft sandbox-check <file>` reports the admission verdict and NEVER
/// executes: a clean program prints `Admitted` (exit 0) without running its
/// side-effecting `main`; a violating one prints `Rejected` + diagnostics (exit 1).
#[test]
fn sandbox_check_reports_verdict_without_executing() {
    // Run `sandbox-check <file>` in a temp dir with a loft.toml; capture BOTH streams
    // (Admitted → stdout, Rejected → stderr) and the exit status.
    fn check(name: &str, prog: &str, toml: &str) -> (bool, String) {
        let dir = std::env::temp_dir().join(format!("loft_sccli_{}_{name}", std::process::id()));
        let _ = fa::create_dir_all(&dir);
        fa::write(dir.join("prog.loft"), prog).unwrap();
        fa::write(dir.join("loft.toml"), toml).unwrap();
        let out = loft::platform::process::harness_command(loft_bin())
            .arg("sandbox-check")
            .arg("--timeout")
            .arg("60")
            .arg(dir.join("prog.loft"))
            .current_dir(workspace_root())
            .output()
            .expect("failed to invoke loft binary");
        let _ = fa::remove_dir_all(&dir);
        let mut both = String::from_utf8_lossy(&out.stdout).into_owned();
        both.push_str(&String::from_utf8_lossy(&out.stderr));
        (out.status.success(), both)
    }

    // The side-effecting main must NOT run in either verdict.
    let sentinel = "EXECUTED-SHOULD-NOT-PRINT";

    // clean program → Admitted (exit 0), complexity reported, main NOT run.
    let clean = format!(
        "fn scripted() -> integer {{ s = 0; for i in 0..10 {{ s += i }} s }}\n\
         fn main() {{ print(\"{sentinel}\") }}\n"
    );
    let (ok, out) = check("clean", &clean, POLICY);
    assert!(ok, "a clean program must be Admitted (exit 0): {out}");
    assert!(out.contains("Admitted"), "must print Admitted: {out}");
    assert!(
        !out.contains(sentinel),
        "sandbox-check must NOT execute the program: {out}"
    );

    // violating program → Rejected (exit 1), diagnostics, main NOT run.
    let bad = format!(
        "fn scripted() -> integer {{ mtime(\"x\") }}\n\
         fn main() {{ print(\"{sentinel}\") }}\n"
    );
    let (ok2, out2) = check("bad", &bad, POLICY);
    assert!(
        !ok2,
        "a violating program must be Rejected (exit 1): {out2}"
    );
    assert!(
        out2.contains("Rejected") && out2.contains("fs#read") && out2.contains("fix:"),
        "must print Rejected + diagnostics: {out2}"
    );
    assert!(
        !out2.contains(sentinel),
        "a rejected sandbox-check must NOT execute the program: {out2}"
    );
}

/// @PLN24 — a `#c` binding is gated by `native_ffi`, never by a `#cap` grant.
///
/// The plan left this as an open design question ("does a `#c` symbol need an
/// effect declaration to be admissible?") and the answer came from measuring the
/// tree rather than reading it: a sandboxed script reaching a `#c` binding
/// tagged `db#read`, under a profile that granted `db#read` and left `native_ffi`
/// at its default false, was **admitted and ran the C**.
///
/// The reason is worth keeping beside the test.  Both the FFI gate and
/// `reachable_ffi_bridges` key on `def.native()`, which arc A leaves EMPTY on a
/// `#c` definition on purpose — so the Rust dispatch path cannot claim one — and
/// a `#c` binding therefore fell through to the capability check.  A capability
/// grant says what DATA a script may touch; it cannot say "and arbitrary machine
/// code may run in this process".  That is the line `native_ffi` already draws
/// for a Rust cdylib bridge, and a `#c` call is the stronger case: there is no
/// marshalling layer between the script and the library at all.
///
/// Three cells, because the fix has to reject exactly one of them.
#[test]
fn a_c_binding_is_gated_by_native_ffi_not_by_a_capability_grant() {
    let dir = std::env::temp_dir().join(format!("loft_sbcli_cbind_{}", std::process::id()));
    let pkg = dir.join("lib").join("cbind").join("src");
    fa::create_dir_all(&pkg).unwrap();
    fa::write(
        dir.join("lib").join("cbind").join("loft.toml"),
        "[package]\nname = \"cbind\"\nversion = \"0.0.1\"\n",
    )
    .unwrap();
    // libc, so the binding needs no `[c] libs` entry and no library on disk:
    // admission runs at LOAD, and what is under test is the verdict.
    fa::write(
        pkg.join("cbind.loft"),
        "pub fn c_len(s: text) -> integer db#read;   #c \"strlen\" \"size_t(const char*)\"\n",
    )
    .unwrap();
    fa::write(
        dir.join("prog.loft"),
        "use cbind;\nfn scripted() -> integer { cbind::c_len(\"hello\") }\n\
         fn main() { println(\"len {scripted()}\") }\n",
    )
    .unwrap();

    let verdict = |toml: &str| -> (bool, String) {
        fa::write(dir.join("loft.toml"), toml).unwrap();
        let out = loft::platform::process::harness_command(loft_bin())
            .arg("--interpret")
            .arg("--timeout")
            .arg("60")
            .arg("--lib")
            .arg(dir.join("lib"))
            .arg(dir.join("prog.loft"))
            .current_dir(workspace_root())
            .output()
            .expect("failed to invoke loft binary");
        let mut both = String::from_utf8_lossy(&out.stdout).into_owned();
        both.push_str(&String::from_utf8_lossy(&out.stderr));
        (out.status.success(), both)
    };

    const HEAD: &str = "[sandbox]\nmod = [\"fn:scripted\"]\n[profile.mod]\n";

    // 1. The cap is granted and `native_ffi` is unset: REJECTED, and the message
    //    says why the grant cannot admit it.
    let (ok, out) = verdict(&format!(
        "{HEAD}allow_libs = [\"code\"]\nallow = [\"db#read\"]\n"
    ));
    assert!(!ok, "a granted #cap must not admit a `#c` binding: {out}");
    assert!(
        out.contains("`#c` binding")
            && out.contains("strlen")
            && out.contains("native_ffi")
            && out.contains("fix:"),
        "the rejection names the C symbol and the gate that governs it: {out}"
    );
    assert!(
        !out.contains("len 5"),
        "a rejected program must not have run: {out}"
    );

    // 2. The host says yes explicitly: admitted, and it really calls the C.
    let (ok2, out2) = verdict(&format!(
        "{HEAD}allow_libs = [\"code\"]\nallow = [\"db#read\"]\nnative_ffi = true\n"
    ));
    assert!(ok2, "`native_ffi = true` must admit it: {out2}");
    assert!(out2.contains("len 5"), "and the call must work: {out2}");

    // 3. The library is allow-listed wholesale: admitted, UNCHANGED.  That is the
    //    host vetting the library as a unit — the same answer a `#native` bridge
    //    in an allow-listed library already gets, and narrowing it here would be
    //    a different policy change wearing this fix's clothes.
    let (ok3, out3) = verdict(&format!("{HEAD}allow_libs = [\"code\", \"cbind\"]\n"));
    assert!(ok3, "a wholesale-allowed library still admits it: {out3}");
    assert!(out3.contains("len 5"), "and the call must work: {out3}");

    let _ = fa::remove_dir_all(&dir);
}

/// loft#1042 — a designation naming a profile that has no `[profile.<name>]`
/// section is reported as UNDEFINED, not as a profile whose grants happen to be
/// empty.
///
/// The two ask for opposite next moves: an empty grant list says *add grants*,
/// and adding them where the docs implied (`[sandbox]`) produces the identical
/// message a second time, because `allow_libs` is only read under a profile
/// section. That second round is what this diagnostic exists to prevent.
#[test]
fn an_undefined_profile_is_named_as_undefined() {
    // `ui` is designated and never defined — the shape SANDBOX.md's example
    // invited before it carried its `[profile.…]` half.
    let policy = "[sandbox]\nui = [\"fn:scripted\"]\n";
    let prog = "fn scripted() -> integer { mtime(\"x\") }\nfn main() -> integer { scripted() }\n";
    let (ok, err) = run("undef_profile", prog, policy, false);
    assert!(!ok, "a violating sandboxed program must still be rejected");
    assert!(
        err.contains("never DEFINED") && err.contains("[profile.ui]"),
        "the refusal must name the profile as undefined and say where to define it: {err}"
    );
    assert!(
        err.contains("ignored"),
        "…and that grants under `[sandbox]` are ignored, which is the second-round trap: {err}"
    );
}

/// THE CONTROL for the test above: a profile that IS defined and grants nothing
/// is a deliberate deny-all, and still reports its (empty) grant lists. If this
/// ever reported "never DEFINED" the diagnostic would have stopped distinguishing
/// the two cases — which is the whole point of it.
#[test]
fn a_defined_but_empty_profile_still_reports_its_grants() {
    let policy = "[sandbox]\nui = [\"fn:scripted\"]\n[profile.ui]\n";
    let prog = "fn scripted() -> integer { mtime(\"x\") }\nfn main() -> integer { scripted() }\n";
    let (ok, err) = run("empty_profile", prog, policy, false);
    assert!(!ok, "a violating sandboxed program must still be rejected");
    assert!(
        !err.contains("never DEFINED"),
        "a section that EXISTS is a deny-all, not a typo: {err}"
    );
    assert!(
        err.contains("allowed capabilities: []"),
        "and it reports the empty grant list it really has: {err}"
    );
}

/// loft#2158 — two designated functions that make the same TOTAL call (`names(j)`, a
/// forwarder of JSON's `#pure` `keys()`, the shape of the issue's `base64_to_bytes`) make
/// `@FR-R-PureReuse`'s shared-call clause hand the value to a VARIANT of `check`
/// (`check__given_n_names`), built after parsing.  `(Cap-Trusted)` reads `restricted` as
/// "inside a sandbox-designated def", and the variant is such a def's code, so it is judged
/// under `check`'s designation.  On main b36d0449f each of these was refused: *"sandboxed
/// `dispatch` reaches `check__given_n_names`, a helper in its OWN library `prog`, which is
/// not designated sandboxed"*, on both backends.  A unit test that parsed a standalone file
/// did not reach this path and passed with the fix reverted.  `main` answers the value rather than
/// asserting it: the path selector designates `main` too, and a sandboxed `assert` is refused.
const SHARED_CALL_PROG: &str = "fn names(j: JsonValue) -> vector<text> { j.keys() }\n\
     fn check(j: JsonValue) -> boolean { len(names(j)) == 2 }\n\
     fn dispatch(j: JsonValue) -> integer {\n  if !check(j) { return -1; }\n  len(names(j))\n}\n\
     fn main() -> integer { j = json_parse(\"{{\\\"b\\\": 1, \\\"a\\\": 2}}\"); dispatch(j) }\n";

fn shared_call_policy(selectors: &str) -> String {
    format!("[sandbox]\nmod = [{selectors}]\n[profile.mod]\nallow_libs = [\"code\"]\n")
}

#[test]
fn a_shared_call_variant_takes_its_path_designation() {
    let (ok, err) = run(
        "sharedpath",
        SHARED_CALL_PROG,
        &shared_call_policy("\"prog.loft\""),
        false,
    );
    assert!(
        ok,
        "the variant is the designated file's code; stderr: {err}"
    );
}

#[test]
fn a_shared_call_variant_takes_its_fn_designation() {
    let policy = shared_call_policy("\"fn:names\", \"fn:check\", \"fn:dispatch\"");
    let (ok, err) = run("sharedfn", SHARED_CALL_PROG, &policy, false);
    assert!(ok, "the variant takes `check`'s designation; stderr: {err}");
}

#[test]
fn a_shared_call_variant_takes_its_designation_on_native() {
    let policy = shared_call_policy("\"fn:names\", \"fn:check\", \"fn:dispatch\"");
    let (ok, err) = run("sharedfnnat", SHARED_CALL_PROG, &policy, true);
    assert!(ok, "admission is backend-agnostic; stderr: {err}");
}

/// `@FR-Cap-Safe`, `@FR-G-Mono` — an instance of an ungated standard-library generic is
/// standard library: `map` and `filter` over a vector and over its cursor, and a fold, need
/// no library allowed beyond `code`.
#[test]
fn a_sandboxed_def_reaches_an_ungated_stdlib_generic() {
    let prog = "fn scripted() -> integer {\n\
                  v = [1, 2, 3].filter(|y| { y != 2 }).map(|y| { y + 100 });\n\
                  t = 0;\n\
                  for x in map(v as iterator<integer>, |y| { y * 2 }) { t += x; }\n\
                  t + v.reduce(0, |a, y| { a + y })\n\
                }\n\
                fn main() -> integer { scripted() }\n";
    let (ok, err) = run("stdgeneric", prog, POLICY, false);
    assert!(ok, "an ungated stdlib generic is safe; stderr: {err}");
}

/// `@FR-Cap-Call`, `@FR-G-Mono` — an instance of a gated generic is behind its template's
/// gate: the refusal names the capability, as for a plain function with that gate.
#[test]
fn a_gated_generic_instance_is_held_to_its_gate() {
    let prog = "fn peek<T>(v: vector<T>) -> integer fs#read { len(v) }\n\
                fn scripted() -> integer { peek([1, 2]) }\n\
                fn main() -> integer { scripted() }\n";
    let (ok, err) = run("gatedgeneric", prog, POLICY, false);
    assert!(!ok, "a gated instance without its grant must be rejected");
    assert!(
        err.contains("needs capability `fs#read`") && err.contains("fix: add `fs#read`"),
        "stderr: {err}"
    );
}

/// `@FR-Cap-Deny`, `@FR-H-Drop` — the release of a value runs the program's `operator drop`, so a
/// sandboxed function that releases one is judged by it: the value itself, a field, and an element
/// of a list, which the function the compiler writes for the list releases.
#[test]
fn a_release_is_judged_by_the_hook_it_runs() {
    let types = "struct Held { x: integer }\n\
                 operator drop(self: Held) { _ = self.x + 1; }\n\
                 struct Holds { one: Held }\nstruct Many { held: vector<Held> }\n";
    for (name, body) in [
        ("itself", "h = Held { x: 1 }; h.x"),
        ("field", "h = Holds { one: Held { x: 1 } }; h.one.x"),
        ("list", "h = Many { held: [Held { x: 1 }] }; len(h.held)"),
    ] {
        let prog = format!(
            "{types}fn scripted() -> integer {{ {body} }}\nfn main() -> integer {{ scripted() }}\n"
        );
        let (ok, err) = run(&format!("hook_{name}"), &prog, POLICY, false);
        assert!(!ok, "{name}: the hook is not designated, so it is refused");
        assert!(err.contains("reaches `#drop`"), "{name}: {err}");
    }
}

/// `@FR-Cap-Deny` (loft#3175) — a line of the policy that is not read whole guards nothing, so it
/// refuses the program, and a list over several lines or in single quotes guards what it names.  Interpreted, `--native` and `sandbox-check` say the same.
///
/// @falsified-at: f143d11656 — all but the last two of the policies ran the program and
/// `sandbox-check` admitted it, on both backends; those two passed over the line and judged without it.
#[test]
fn a_policy_line_guards_or_refuses_the_program() {
    let on = "[sandbox]\nmod = [\"prog.loft\"]\n[profile.mod]\n";
    let policies = [
        "[sandbox]\nmod = [\"prog.loft\"\n".to_string(),
        "[sandbox]\nmod = [[\"prog.loft\"]]\n".to_string(),
        "[sandbox]\nmod [\"prog.loft\"]\n".to_string(),
        "[sandbox\nmod = [\"prog.loft\"]\n".to_string(),
        "[sandbox]\nmod = \"prog.loft\" and more\n".to_string(),
        format!("{on}allow = [\"fs#read\"]\ndata_budget = \"lots\"\n"),
        format!("{on}allow = [\"fs#read\"]\nnative_ffi = yes\n"),
    ];
    // Read, though not on one line or not in double quotes: the program is held to the profile.
    let read = [
        "[sandbox]\nmod = [\n  \"prog.loft\"\n]\n[profile.mod]\n",
        "[sandbox]\nmod = [\n  \"a.loft\", # one\n  \"prog.loft\",\n]\n[profile.mod]\n",
        "[sandbox]\nmod = [\"a.loft\",\n  \"prog.loft\"]\n[profile.mod]\n",
        "[sandbox]\r\nmod = [\r\n  \"prog.loft\"\r\n]\r\n[profile.mod]\r\n",
        "[sandbox]\nmod = ['prog.loft']\n[profile.mod]\n",
        "[sandbox]\nmod = ['a.loft', 'prog.loft']\n[profile.mod]\n",
    ];
    let dir = std::env::temp_dir().join(format!("loft_sbwhole_{}", std::process::id()));
    fa::create_dir_all(&dir).unwrap();
    let prog = "fn main() { t = mtime(\"x\") ?? 0; assert(t < 0, \"it ran\"); }\n";
    fa::write(dir.join("prog.loft"), prog).unwrap();
    let mut wrong = Vec::new();
    let unread = policies
        .iter()
        .map(|p| (p.as_str(), "this line of the sandbox policy"));
    for (toml, want) in unread.chain(read.iter().map(|p| (*p, "`mtime`"))) {
        fa::write(dir.join("loft.toml"), toml).unwrap();
        for way in ["--interpret", "--native", "sandbox-check"] {
            let out = loft::platform::process::harness_command(loft_bin())
                .args([way, "prog.loft"])
                .env("LOFT_TIMEOUT", "60")
                .current_dir(&dir)
                .output()
                .expect("failed to invoke loft binary");
            let said = String::from_utf8_lossy(&out.stderr);
            if out.status.success() || !said.contains(want) {
                wrong.push(format!("{way} of\n{toml}\nsaid {said}"));
            }
        }
    }
    let _ = fa::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `@FR-Cap-Deny` — the policy that judges a program is that of the package it lies in, the
/// nearest `loft.toml` at or above its directory, whichever way the program is run, built, tested
/// or checked and wherever the command stands.  That one alone: a package of its own inside, with
/// no policy, is judged by none.
///
/// @falsified-at: c58bc468e9 — a program in `src/` or two levels down ran unjudged on both
/// backends, was built and was admitted by `sandbox-check`, and `debug` ran every one of them.
#[test]
fn a_program_is_judged_by_the_policy_of_its_package() {
    let dir = std::env::temp_dir().join(format!("loft_sbroot_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    let policy = "[package]\nname = \"game\"\nversion = \"0.1.0\"\n[sandbox]\nmods = [\"mod.loft\"]\n[profile.mods]\n";
    for d in ["src", "a/b", "own/src", "elsewhere"] {
        fa::create_dir_all(dir.join(d)).unwrap();
    }
    fa::write(dir.join("loft.toml"), policy).unwrap();
    fa::write(
        dir.join("own/loft.toml"),
        "[package]\nname = \"own\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let prog = "fn main() {\n  t = mtime(\"x\") ?? 0;\n  println(\"RAN {t < 0}\");\n}\n\
                fn test_it() { assert((mtime(\"x\") ?? 0) >= 0, \"t\"); }\n";
    let out_c = dir.join("elsewhere/out.c");
    let out_html = dir.join("elsewhere/out.html");
    let ways: [&[&str]; 8] = [
        &["--interpret"],
        &["--native"],
        &["--native-emit", out_c.to_str().unwrap()],
        &["--html", out_html.to_str().unwrap()],
        &["--check"],
        &["sandbox-check"],
        &["debug"],
        &["test"],
    ];
    let mut wrong = Vec::new();
    for (place, judged) in [("", true), ("src", true), ("a/b", true), ("own/src", false)] {
        let file = dir.join(place).join("mod.loft");
        fa::write(&file, prog).unwrap();
        let whole = file.to_string_lossy().into_owned();
        let from_root = if place.is_empty() {
            "mod.loft".to_string()
        } else {
            format!("{place}/mod.loft")
        };
        let calls = [
            (dir.join("elsewhere"), whole),
            (dir.clone(), from_root),
            (dir.join(place), "mod.loft".to_string()),
        ];
        for way in ways {
            // One call shows a build, which does not depend on where the command stands, and
            // a test, whose bare name means a file in `tests/`.
            let calls = if way.len() > 1 || way == ["test"] {
                &calls[..1]
            } else {
                &calls[..]
            };
            for (cwd, named) in calls {
                let target = if way[0] == "debug" {
                    format!("{named}:2")
                } else {
                    named.clone()
                };
                let mut cmd = loft::platform::process::harness_command(loft_bin());
                cmd.args(way)
                    .arg(target)
                    .env("LOFT_TIMEOUT", "60")
                    .current_dir(cwd)
                    .stdin(std::process::Stdio::null());
                let out = cmd.output().expect("failed to invoke loft binary");
                let said = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                let refused = said.contains("`mtime`") && !said.contains("RAN");
                if refused != judged {
                    wrong.push(format!("{way:?} {named} in {}: {said}", cwd.display()));
                }
                if way[0] == "sandbox-check" && !judged {
                    let read = dir.join("own").join("loft.toml");
                    let read = fa::plain_canonical(&read);
                    if !said.contains(&format!("{} has no [sandbox] policy", read.display())) {
                        wrong.push(format!("{way:?} names no loft.toml: {said}"));
                    }
                }
            }
        }
    }
    let _ = fa::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "{}", wrong.join("\n---\n"));
}

/// The library `hl` of a game, whose marked function `act` holds `body`, called by a sandboxed
/// function under a profile that grants `grants`; `at` is where the library stands.
fn through_a_library(name: &str, at: &str, lib: &str, grants: &str) -> (bool, String) {
    const TYPES: &str = "capability game\npub struct Ent { pub n: integer, pub l: vector<integer>, \
                         pub hp: integer game#update, pub act: fn(integer) -> integer }\n";
    const PROG: &str = "use hl;\nfn scripted(e: hl::Ent) { hl::act(e); }\n\
                        fn inc(n: integer) -> integer { n + 1 }\n\
                        fn main() { e = hl::Ent { n: 1, l: [1], hp: 1, act: inc }; scripted(e); \
                        println(\"ran {e.n} {len(e.l)} {e.hp}\"); }\n";
    let root = std::env::temp_dir().join(format!("loft_sbmark_{}_{name}", std::process::id()));
    let _ = fa::remove_dir_all(&root);
    let game = root.join("game");
    fa::create_dir_all(&game).unwrap();
    fa::create_dir_all(root.join(at)).unwrap();
    fa::create_dir_all(root.join("home")).unwrap();
    fa::write(game.join("prog.loft"), PROG).unwrap();
    fa::write(root.join(at).join("hl.loft"), format!("{TYPES}{lib}")).unwrap();
    fa::write(
        game.join("loft.toml"),
        format!("[package]\nname = \"game\"\nversion = \"0.1.0\"\n[sandbox]\nmod = [\"fn:scripted\"]\n[profile.mod]\n{grants}\n"),
    )
    .unwrap();
    let out = loft::platform::process::harness_command(loft_bin())
        .env("LOFT_HOME", root.join("home"))
        .arg("--interpret")
        .arg("--lib")
        .arg(root.join(at))
        .arg(game.join("prog.loft"))
        .current_dir(workspace_root())
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_dir_all(&root);
    let mut said = String::from_utf8_lossy(&out.stdout).into_owned();
    said.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), said)
}

/// `@FR-Cap-Call` — a granted function of a library beside the program runs when what it does is
/// within its mark and the profile.
#[test]
fn a_marked_library_function_within_the_profile_runs() {
    let rows = [
        (
            "update",
            "pub fn act(e: Ent) game#update { e.n = 5; e.l += [2]; e.hp = 7; }",
            "ran 5 2 7",
        ),
        (
            "append",
            "pub fn act(e: Ent) game#append { e.l += [2]; }",
            "ran 1 2 1",
        ),
        (
            "own",
            "pub fn act(e: Ent) game#read { c = [e.n]; c += [3]; _ = c[0]; }",
            "ran 1 1 1",
        ),
        (
            "says",
            "fn say(n: integer) { println(\"n {n}\"); }\npub fn act(e: Ent) game#read { say(e.n); }",
            "n 1",
        ),
    ];
    for (name, lib, want) in rows {
        let grants = "allow = [\"io#append\", \"game#read\", \"game#append\", \"game#update\"]";
        let (ok, said) = through_a_library(name, "libs", lib, grants);
        assert!(ok && said.contains(want), "{name}: {said}");
    }
}

/// `@FR-Cap-Call` — a function of a library that carries no mark is judged by what it does: one that
/// computes is called as it is, and a refusal names the function and what the profile does not allow.
#[test]
fn an_unmarked_library_function_is_judged_by_what_it_does() {
    let half = "fn half(n: integer) -> integer { n / 2 }\n";
    let rows = [
        ("plain", "pub fn act(e: Ent) { _ = e.n + 1; }", None),
        ("second", "pub fn act(e: Ent) { _ = half(e.n); }", None),
        (
            "loop",
            "pub fn act(e: Ent) { for i in 0..3 { _ = i + e.n; } }",
            None,
        ),
        (
            "file",
            "pub fn act(e: Ent) { _ = e.n; _ = delete(\"no such file\"); }",
            Some("`delete`"),
        ),
        (
            "endless",
            "pub fn act(e: Ent) { k = e.n; while k != 0 { k = half(k) + 1; } }",
            Some("loop"),
        ),
    ];
    for (name, lib, refusal) in rows {
        let at = format!("un{name}");
        let (ok, said) = through_a_library(&at, "libs", &format!("{half}{lib}"), "allow = []");
        match refusal {
            None => assert!(ok && said.contains("ran 1 1 1"), "{name}: {said}"),
            Some(what) => assert!(
                !ok && said.contains("calls `act` of the library `hl`, which carries no mark")
                    && said.contains(what),
                "{name}: {said}"
            ),
        }
    }
}

/// `@FR-Cap-Read` — a field that holds a function asks for a mark and its grant; a function that is
/// handed over as an argument is the script's to call.
#[test]
fn a_field_that_holds_a_function_is_read_under_its_mark() {
    let prog = |mark: &str, body: &str| {
        format!(
            "capability game\nstruct Host {{ n: integer, act: fn(integer) -> integer {mark} }}\n\
             fn scripted(h: Host, f: fn(integer) -> integer) -> integer {{ {body} }}\n\
             fn inc(n: integer) -> integer {{ n + 1 }}\n\
             fn main() {{ assert(scripted(Host {{ n: 4, act: inc }}, inc) == 5, \"the answer\"); }}\n"
        )
    };
    let policy = format!("{POLICY}allow = [\"game#read\"]\n");
    let (ok, err) = run("fnfield", &prog("", "h.act(h.n)"), &policy, false);
    assert!(
        !ok && err.contains("reads `Host.act`, a host field that holds a function")
            && err.contains("fix: mark the field where it is declared"),
        "{err}"
    );
    for (name, mark, body) in [
        ("fnmarked", "game#read", "h.act(h.n)"),
        ("fnparam", "", "f(h.n)"),
    ] {
        let (ok, err) = run(name, &prog(mark, body), &policy, false);
        assert!(ok, "{name}: {err}");
    }
}
