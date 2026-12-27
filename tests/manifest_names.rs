// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@C214` — a package is refused, to its own author, for a name its `loft.toml` may not hold.
//!
//! What is said of each line is `selfhost/tests/manifest_judge_test.loft`'s, which the unit
//! tests of `src/manifest_names.rs` answer too.  Here: that a run stops on it, whose manifest
//! is judged, and what a dependency is held against.  Each run has a private `LOFT_HOME` and a
//! registry address nothing answers, so a fetch would fail instead of deciding.

#![cfg(feature = "registry")]

use loft::file_access as fa;
use std::path::{Path, PathBuf};

const INDEX: &str = r#"{"schema_version":1,"packages":{"probepkg":{"versions":{}}}}"#;

/// A home with a program package `app` in it, removed when the test ends.
struct Home(PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fa::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, body: &str) {
    fa::create_dir_all(path.parent().unwrap()).expect("mkdir");
    fa::write(path, body).expect("write");
}

impl Home {
    fn new(tag: &str, manifest: &str, program: &str) -> Home {
        let home =
            Home(std::env::temp_dir().join(format!("loft_c214_{tag}_{}", std::process::id())));
        let _ = fa::remove_dir_all(&home.0);
        home.put("app/loft.toml", manifest);
        home.put("app/app.loft", program);
        home
    }

    fn put(&self, at: &str, body: &str) {
        write(&self.0.join(at), body);
    }

    /// The program's run, or its tests' with `--tests`: did it succeed, and what it said.
    fn run(&self, args: &[&str]) -> (bool, String) {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .args(args)
            .env("LOFT_HOME", &self.0)
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("LOFT_REGISTRY_URL", "http://127.0.0.1:1/index.json")
            .env("LOFT_ERRORS", "compact")
            .env("LOFT_TIMEOUT", "90")
            .current_dir(self.0.join("app"))
            .output()
            .expect("spawn loft");
        (
            out.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    }
}

const RAN: &str = "fn main() { println(\"ran\"); }\n";

fn refused(home: &Home, args: &[&str], code: &str) {
    let (ok, said) = home.run(args);
    assert!(
        !ok && said.contains(code),
        "{args:?} is to stop on {code}:\n{said}"
    );
    assert!(
        !said.contains("ran\n"),
        "{args:?} ran the program all the same:\n{said}"
    );
}

fn runs(home: &Home) {
    let (ok, said) = home.run(&["--interpret", "app.loft"]);
    assert!(ok && said.contains("ran\n"), "is to run:\n{said}");
    assert!(
        !said.contains("loft.toml"),
        "and to say nothing of a manifest:\n{said}"
    );
}

#[test]
fn a_mistyped_name_stops_a_run_and_a_test_run() {
    let home = Home::new(
        "typo",
        "[package]\nname = \"app\"\n[c]\nshims = \"c/a.c\"\n",
        "#test\nfn test_a() { assert(true, \"a\"); }\nfn main() { println(\"ran\"); }\n",
    );
    refused(&home, &["--interpret", "app.loft"], "unknown-manifest-name");
    refused(&home, &["--tests", "app.loft"], "unknown-manifest-name");
}

/// An edit of the manifest alone is seen: the program's text, and with it its start-up cache,
/// stays the same.
#[test]
fn a_manifest_that_changes_is_judged_again() {
    let home = Home::new("edit", "[package]\nname = \"app\"\n", RAN);
    runs(&home);
    runs(&home);
    home.put("app/loft.toml", "[package]\nnaem = \"app\"\n");
    refused(&home, &["--interpret", "app.loft"], "unknown-manifest-name");
}

/// A library's manifest is its author's: a program that uses it runs, and hears nothing.
#[test]
fn a_library_with_an_unknown_name_still_works() {
    let home = Home::new(
        "used",
        "[package]\nname = \"app\"\n[dependencies]\nhelper = { path = \"../helper\" }\n",
        "use helper;\nfn main() { println(helper::said()); }\n",
    );
    home.put(
        "helper/loft.toml",
        "[package]\nname = \"helper\"\nversion = \"0.1.0\"\ncolour = \"red\"\n[extras]\na = 1\n",
    );
    home.put(
        "helper/src/helper.loft",
        "pub fn said() -> text { \"ran\" }\n",
    );
    runs(&home);
}

#[test]
fn a_floor_below_a_name_that_matters_is_refused() {
    let home = Home::new(
        "floor",
        "[package]\nname = \"app\"\nloft = \">=2026.10.0\"\n[triggers]\nbuilders = [\"set\"]\n",
        RAN,
    );
    refused(
        &home,
        &["--interpret", "app.loft"],
        "manifest-name-above-floor",
    );
}

/// A dependency is held against what lies on the machine, then the index as it lies there:
/// unknown to both it is refused, and without an index nothing is said.  A program that ran is
/// served from its start-up cache, so an index that comes later is asked at the next edit.
#[test]
fn a_dependency_nobody_knows_is_refused() {
    let home = Home::new(
        "dep",
        "[package]\nname = \"app\"\n[dependencies]\nprobepgk = \">=0.1\"\n",
        RAN,
    );
    runs(&home);
    home.put(".loft/registry/index.json", INDEX);
    home.put("app/app.loft", &format!("// edited\n{RAN}"));
    refused(&home, &["--interpret", "app.loft"], "unknown-dependency");
    let (_, said) = home.run(&["--interpret", "app.loft"]);
    assert!(said.contains("did you mean `probepkg`?"), "{said}");
    // A folder of that name beside the project answers it, whatever the index says.
    home.put(
        "probepgk/src/probepgk.loft",
        "pub fn a() -> integer { 1 }\n",
    );
    runs(&home);
}

#[test]
fn a_dependency_of_the_index_is_known() {
    let home = Home::new(
        "known",
        "[package]\nname = \"app\"\n[dependencies]\nprobepkg = \">=0.1\"\n",
        RAN,
    );
    home.put(".loft/registry/index.json", INDEX);
    runs(&home);
}
