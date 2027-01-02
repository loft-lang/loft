// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! Which file a `use` means (`@FR-F-Lookup`, @C173), each cell on both backends, with the
//! libraries in `libs/` given by `--lib` and the others outside it:
//!
//! - what one package's manifest names by a path is found for the files of that package, and for
//!   no other file: not for the program, and not for a package that uses that package;
//! - the answer is the same for every order of the `use` lines;
//! - two packages that name one library by two paths are refused, by the directory and not by the
//!   version; two spellings of one directory are one path, and a `--lib` copy settles it.
use loft::file_access as fa;
use std::path::{Path, PathBuf};

struct Project(PathBuf);

impl Project {
    fn new(tag: &str) -> Project {
        let dir = std::env::temp_dir().join(format!("loft_lookup_{}_{tag}", std::process::id()));
        let _ = fa::remove_dir_all(&dir);
        Project(dir)
    }

    fn write(&self, file: &str, text: &str) {
        let f = self.0.join(file);
        fa::create_dir_all(f.parent().expect("parent")).expect("mkdir");
        fa::write(f, text).expect("write");
    }

    /// The package in `dir`, with the lines `declares` under its `[dependencies]`.
    fn package(&self, dir: &str, declares: &str, source: &str) {
        let name = fa::file_name(Path::new(dir)).expect("name");
        self.write(
            &format!("{dir}/loft.toml"),
            &format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n{declares}"
            ),
        );
        self.write(&format!("{dir}/src/{name}.loft"), source);
    }

    /// The program with the lines `uses` prints `want`, or is refused with every text of `says`.
    fn expect(&self, libs: &[&str], uses: &str, shows: &str, want: Result<&str, &[&str]>) {
        self.write(
            "prog/p.loft",
            &format!("{uses}\nfn main() {{ println(\"{shows}\"); }}\n"),
        );
        for backend in ["--interpret", "--native"] {
            let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
            cmd.arg(backend);
            for l in libs {
                cmd.arg("--lib").arg(self.0.join(l));
            }
            let out = cmd
                .arg(self.0.join("prog/p.loft"))
                .env("LOFT_TIMEOUT", "120")
                .env("LOFT_OFFLINE", "1")
                .env("LOFT_LIB", self.0.join("shared"))
                .current_dir(self.0.join("prog"))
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
                "[{uses} {backend}] expected {want:?}:\n{stdout}\n{stderr}"
            );
        }
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fa::remove_dir_all(&self.0);
    }
}

const BOTH_ORDERS: [&str; 2] = ["use one;\nuse two;", "use two;\nuse one;"];

/// loft#3751: `aa` names `bb` by a path, and another `cc` lies beside that `bb`.  The program's
/// `use cc` means the copy in `LOFT_LIB`, as it does without `aa`.
#[test]
fn a_packages_directory_serves_no_other_file() {
    let p = Project::new("other_file");
    p.package("far/bb", "", "pub fn g() -> integer { 1 }\n");
    p.package("far/cc", "", "pub fn h() -> integer { 2 }\n");
    p.package("shared/cc", "", "pub fn h() -> integer { 99 }\n");
    p.package(
        "libs/aa",
        "bb = { path = \"../../far/bb\" }\n",
        "use bb;\npub fn f() -> integer { bb::g() }\n",
    );
    for uses in ["use aa;\nuse cc;", "use cc;\nuse aa;"] {
        p.expect(&["libs"], uses, "{aa::f()} {cc::h()}", Ok("1 99"));
    }
}

/// A package two steps down declares `bb`: the package in between must declare it itself.
#[test]
fn a_dependency_of_a_dependency_is_declared_where_it_is_used() {
    let p = Project::new("two_down");
    p.package("far/bb", "", "pub fn g() -> integer { 1 }\n");
    p.package(
        "libs/low",
        "bb = { path = \"../../far/bb\" }\n",
        "use bb;\npub fn d() -> integer { bb::g() }\n",
    );
    p.package(
        "libs/mid",
        "low = { path = \"../low\" }\n",
        "use bb;\nuse low;\npub fn m() -> integer { low::d() + bb::g() }\n",
    );
    p.expect(
        &["libs"],
        "use mid;",
        "{mid::m()}",
        Err(&[
            "Library 'bb' not found",
            "declare `bb` under `[dependencies]` in the `loft.toml` of `mid`",
        ]),
    );
    // A directory of the command line serves every file.
    p.expect(&["libs", "far"], "use mid;", "{mid::m()}", Ok("2"));
}

/// loft#3754.  The two copies hold one version: the directory is what a path names.
#[test]
fn two_paths_for_one_library_are_refused() {
    let p = Project::new("two_paths");
    p.package("p1/nn", "", "pub fn n() -> integer { 10 }\n");
    p.package("p2/nn", "", "pub fn n() -> integer { 20 }\n");
    let uses_nn = |f: &str| format!("use nn;\npub fn {f}() -> integer {{ nn::n() }}\n");
    p.package(
        "libs/one",
        "nn = { path = \"../../p1/nn\" }\n",
        &uses_nn("o"),
    );
    p.package(
        "libs/two",
        "nn = { path = \"../../p2/nn\" }\n",
        &uses_nn("t"),
    );
    let shows = "{one::o()} {two::t()}";
    for (uses, here, other) in [
        (BOTH_ORDERS[0], "`two` declares `nn` at", "`one` declares"),
        (BOTH_ORDERS[1], "`one` declares `nn` at", "`two` declares"),
    ] {
        p.expect(
            &["libs"],
            uses,
            shows,
            Err(&[here, other, "one copy of a library", "--lib"]),
        );
        // Both ways out the message names: the copy of this run, and one path for both.
        p.expect(&["libs", "p1/nn"], uses, shows, Ok("10 10"));
        p.expect(&["libs", "p2"], uses, shows, Ok("20 20"));
    }
    // Another spelling of one directory is one path.
    p.package(
        "libs/two",
        "nn = { path = \"../one/../../p1/nn\" }\n",
        &uses_nn("t"),
    );
    for uses in BOTH_ORDERS {
        p.expect(&["libs"], uses, shows, Ok("10 10"));
    }
}

/// Two packages that stand on one component of loft each own the functions they declare, also
/// where one is loaded only because the other's manifest names it.
#[test]
fn packages_that_share_a_component_each_own_their_functions() {
    let p = Project::new("component");
    let component =
        |declares: &str| format!("\n[native]\ncomponent = \"net\"\n\n[dependencies]\n{declares}");
    for (name, declares, source) in [
        (
            "upper",
            "under = { path = \"../under\" }\n",
            "fn up() -> integer;\n#native \"n_up\"\n",
        ),
        ("under", "", "fn below() -> integer;\n#native \"n_below\"\n"),
    ] {
        p.write(
            &format!("libs/{name}/loft.toml"),
            &format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n{}",
                component(declares)
            ),
        );
        p.write(&format!("libs/{name}/src/{name}.loft"), source);
    }
    p.write("prog/p.loft", "use upper;\nfn main() { }\n");
    let mut parser = loft::parser::Parser::new();
    parser
        .parse_dir("default", true, false)
        .expect("the standard library");
    parser.lib_dirs = vec![p.0.join("libs").to_string_lossy().into_owned()];
    parser.parse(&p.0.join("prog/p.loft").to_string_lossy(), false);
    let owners = &parser.data.native_packages;
    for package in ["upper", "under"] {
        assert!(
            owners.iter().any(|(_, dir)| dir.ends_with(package)),
            "`{package}` is no owner: {owners:?}"
        );
    }
    for function in ["n_up", "n_below"] {
        assert!(
            parser.data.native_symbol_crates.contains_key(function),
            "`{function}` has no owner: {:?}",
            parser.data.native_packages
        );
    }
}
