// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! What a used file loads by itself when it stands in a package (`@FR-F-Reach`,
//! `@FR-Disp-Trigger`, @C209).  Each cell is a program `p.loft` that uses the package `pk`, whose
//! file writes no `use`, run on both backends:
//!
//! - a library `pk` does not declare is refused, by its qualifier and by its method, and the
//!   message says to write the `use` and to declare it — also where the program loads that
//!   library itself;
//! - one its manifest declares is loaded, and so is a module of its own beside the file;
//! - the program's own file, and a file of no package, load what they name.
//!
//! The library is `words`, with a method `shouted` its `[triggers]` offer.
use loft::file_access as fa;
use std::path::{Path, PathBuf};

fn write(dir: &Path, file: &str, text: &str) {
    let f = dir.join(file);
    fa::create_dir_all(f.parent().expect("parent")).expect("mkdir");
    fa::write(f, text).expect("write");
}

/// The libraries `words` and `pk` (its one file `pk`, the lines `declares` under its
/// `[dependencies]`) in `libs/`, a program beside them in `prog/`.
fn project(tag: &str, declares: &str, pk: &str, program: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_pkg_reach_{}_{tag}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    write(
        &dir,
        "libs/words/loft.toml",
        "[package]\nname = \"words\"\nversion = \"0.1.0\"\n\n[triggers]\nenabled = true\n",
    );
    write(
        &dir,
        "libs/words/src/words.loft",
        "pub fn shouted(self: text) -> text { \"{self}!\" }\npub fn seven() -> integer { 7 }\n",
    );
    write(
        &dir,
        "libs/pk/loft.toml",
        &format!("[package]\nname = \"pk\"\nversion = \"0.1.0\"\n\n[dependencies]\n{declares}"),
    );
    write(&dir, "libs/pk/src/pk.loft", pk);
    write(
        &dir,
        "libs/pk/src/beside.loft",
        "pub fn five() -> integer { 5 }\n",
    );
    write(&dir, "prog/p.loft", program);
    dir
}

/// Run the program on both backends: each must exit well and print `want`, or be refused with
/// every text of `says`.
fn expect(tag: &str, declares: &str, pk: &str, program: &str, want: Result<&str, &[&str]>) {
    let dir = project(tag, declares, pk, program);
    for backend in ["--interpret", "--native"] {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg(backend)
            .arg("--lib")
            .arg(dir.join("libs"))
            .arg(dir.join("prog/p.loft"))
            .env("LOFT_TIMEOUT", "120")
            .env("LOFT_OFFLINE", "1")
            .env_remove("LOFT_LIB")
            .current_dir(dir.join("prog"))
            .output()
            .expect("spawn loft");
        let stdout = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        let right = match want {
            Ok(text) => out.status.success() && stdout == text,
            Err(says) => !out.status.success() && says.iter().all(|s| stderr.contains(s)),
        };
        assert!(
            right,
            "[{tag} {backend}] expected {want:?}:\n{stdout}\n{stderr}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

const PROGRAM: &str = "use pk;\nfn main() { println(\"{pk::answer()}\"); }\n";
const BY_QUALIFIER: &str = "pub fn answer() -> integer { words::seven() }\n";
const BY_METHOD: &str = "pub fn answer() -> text { \"hey\".shouted() }\n";
const DECLARE: &str = ", and declare `words` under `[dependencies]` in the `loft.toml` of `pk`";

#[test]
fn a_package_names_no_library_it_does_not_declare() {
    expect(
        "qualifier",
        "",
        BY_QUALIFIER,
        PROGRAM,
        Err(&[
            "`words::` names a library this file does not `use`",
            "fix: add `use words;` to this file",
            DECLARE,
        ]),
    );
    expect(
        "method",
        "",
        BY_METHOD,
        PROGRAM,
        Err(&[
            "text has no method `shouted`",
            "write `use words::*;` to use it",
            DECLARE,
        ]),
    );
}

/// What the program loads for itself is no reach of the package, in either order.
#[test]
fn a_library_the_program_loads_is_not_the_packages() {
    for (tag, uses) in [
        ("before", "use words;\nuse pk;"),
        ("after", "use pk;\nuse words;"),
    ] {
        expect(
            tag,
            "",
            BY_QUALIFIER,
            &format!("{uses}\nfn main() {{ println(\"{{pk::answer()}} {{words::seven()}}\"); }}\n"),
            Err(&[
                "`words::` names a library this file does not `use`",
                DECLARE,
            ]),
        );
    }
}

#[test]
fn a_package_loads_what_it_declares_and_its_own_modules() {
    let declared = "words = { path = \"../words\" }\n";
    expect("declared", declared, BY_QUALIFIER, PROGRAM, Ok("7"));
    expect("declared_method", declared, BY_METHOD, PROGRAM, Ok("hey!"));
    expect(
        "own_module",
        "",
        "pub fn answer() -> integer { beside::five() }\n",
        PROGRAM,
        Ok("5"),
    );
}

#[test]
fn a_program_and_a_file_of_no_package_load_what_they_name() {
    expect(
        "program",
        "",
        BY_QUALIFIER,
        "fn main() { println(\"{\"hey\".shouted()} {words::seven()}\"); }\n",
        Ok("hey! 7"),
    );
    let dir = project(
        "no_package",
        "",
        BY_QUALIFIER,
        "use near;\nfn main() { println(\"{near::both()}\"); }\n",
    );
    write(
        &dir,
        "prog/near.loft",
        "pub fn both() -> text { \"{\"hey\".shouted()} {words::seven()}\" }\n",
    );
    for backend in ["--interpret", "--native"] {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg(backend)
            .arg("--lib")
            .arg(dir.join("libs"))
            .arg(dir.join("prog/p.loft"))
            .env("LOFT_OFFLINE", "1")
            .env_remove("LOFT_LIB")
            .current_dir(dir.join("prog"))
            .output()
            .expect("spawn loft");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim_end(),
            "hey! 7",
            "[{backend}] {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = fa::remove_dir_all(&dir);
}
