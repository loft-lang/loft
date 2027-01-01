// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! The tree of the files of a program (`src/parser/use_tree.rs`, `@FR-F-Lookup`), each cell on
//! both backends:
//!
//! - files that `use` each other get one advice for each group, with the shortest circle and the
//!   line of each `use`, and the program runs as without it;
//! - a library's circle is told to the library's author and not to who uses it;
//! - a `use` that finds nothing for its own file is refused in every order of the files, also
//!   where another file loaded a library of that name.
use loft::file_access as fa;
use std::path::PathBuf;

struct Project(PathBuf);

impl Project {
    fn new(tag: &str, files: &[(&str, &str)]) -> Project {
        let dir = std::env::temp_dir().join(format!("loft_use_tree_{}_{tag}", std::process::id()));
        let _ = fa::remove_dir_all(&dir);
        let p = Project(dir);
        for (file, text) in files {
            let f = p.0.join(file);
            fa::create_dir_all(f.parent().expect("parent")).expect("mkdir");
            fa::write(f, text).expect("write");
        }
        p
    }

    /// Exit state, standard output and what was said of `main`, run with the libraries in `lib`.
    fn run(&self, backend: &str, main: &str) -> (bool, String, String) {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg(backend)
            .arg("--lib")
            .arg(self.0.join("lib"))
            .arg(self.0.join(main))
            .env("LOFT_TIMEOUT", "120")
            .env("LOFT_OFFLINE", "1")
            .env("LOFT_NO_CACHE", "1")
            .current_dir(&self.0)
            .output()
            .expect("spawn loft");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).trim_end().to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    }

    /// `main` prints `want`, and the advices on circles are these, each found in the output.
    fn advises(&self, main: &str, want: &str, advices: &[&str]) {
        for backend in ["--interpret", "--native"] {
            let (ok, stdout, said) = self.run(backend, main);
            assert!(ok && stdout == want, "[{main} {backend}] {stdout}\n{said}");
            let told = said.matches("files use each other").count();
            assert_eq!(told, advices.len(), "[{main} {backend}]\n{said}");
            for a in advices {
                assert!(said.contains(a), "[{main} {backend}] wanted {a}:\n{said}");
            }
        }
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fa::remove_dir_all(&self.0);
    }
}

#[test]
fn files_that_use_each_other_are_advised_once() {
    let p = Project::new(
        "circle",
        &[
            (
                "main.loft",
                "use b::*;\nfn main() { println(\"{fa(2)}\"); }\n",
            ),
            (
                "b.loft",
                "use c::*;\npub fn fa(n: integer) -> integer { if n == 0 { 0 } else { fc(n - 1) + 1 } }\n",
            ),
            (
                "c.loft",
                "// two lines\n\nuse d::*;\nuse b::*;\npub fn fc(n: integer) -> integer { fa(n) + fd() }\n",
            ),
            ("d.loft", "pub fn fd() -> integer { 10 }\n"),
            // Two files that use one file are no circle.
            (
                "flat.loft",
                "use d::*;\nuse e::*;\nfn main() { println(\"{fd() + fe()}\"); }\n",
            ),
            ("e.loft", "use d::*;\npub fn fe() -> integer { fd() }\n"),
        ],
    );
    p.advises(
        "main.loft",
        "22",
        &["2 files use each other, so none of them stands on its own: `b.loft` uses `c.loft` (line 1), `c.loft` uses `b.loft` (line 4)."],
    );
    p.advises("flat.loft", "20", &[]);
}

/// What is wrong with a manifest that the tree is the first to read is still said: here
/// `web`'s, read to see that `server` does not declare `trig`, which answers `pulled`.
#[test]
fn each_manifest_says_what_is_wrong_with_it() {
    const SERVER: &str = "[package]\nname = \"server\"\nversion = \"0.1.0\"\n[library]\nentry = \"src/server.loft\"\nnative = \"own\"\n[dependencies]\nweb = \">=0.1.0\"\n";
    const WEB: &str = "[package]\nname = \"web\"\nversion = \"0.1.0\"\n[library]\nentry = \"src/web.loft\"\nnative = \"own\"\n";
    let p = Project::new(
        "manifests",
        &[
            ("lib/server/loft.toml", SERVER),
            (
                "lib/server/src/server.loft",
                "fn main() { println(\"{\"a\".pulled()}\"); }\n",
            ),
            ("lib/web/loft.toml", WEB),
            (
                "lib/trig/loft.toml",
                "[package]\nname = \"trig\"\nversion = \"0.1.0\"\n[triggers]\nenabled = true\n",
            ),
            (
                "lib/trig/src/trig.loft",
                "pub fn pulled(self: text) -> integer { len(self) }\n",
            ),
            ("lib/web/src/web.loft", "pub fn get() -> integer { 7 }\n"),
        ],
    );
    for backend in ["--interpret", "--native"] {
        let (ok, stdout, said) = p.run(backend, "lib/server/src/server.loft");
        assert!(!ok, "[{backend}] {stdout}\n{said}");
        for at in ["server/loft.toml:6", "web/loft.toml:6"] {
            assert!(said.contains(at), "[{backend}] {at}:\n{said}");
        }
    }
}

/// The shortest circle of a larger group, which is not the one the files are read in.
#[test]
fn the_shortest_circle_is_written_out() {
    let mut files = vec![(
        "main.loft".to_string(),
        "use e1::*;\nfn main() { println(\"{f1(3)}\"); }\n".to_string(),
    )];
    for i in 1..=9 {
        let n = i % 9 + 1;
        // `e5` also uses `e4`, which uses `e5`.
        let back = if i == 5 { "use e4::*;\n" } else { "" };
        files.push((
            format!("e{i}.loft"),
            format!(
                "use e{n}::*;\n{back}pub fn f{i}(n: integer) -> integer {{ if n == 0 {{ {i} }} else {{ f{n}(n - 1) }} }}\n"
            ),
        ));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
    let p = Project::new("shortest", &files);
    p.advises(
        "main.loft",
        "4",
        &["9 files use each other, so none of them stands on its own: `e4.loft` uses `e5.loft` (line 1), `e5.loft` uses `e4.loft` (line 2); that is the shortest circle among them."],
    );
}

#[test]
fn a_librarys_circle_is_not_told_to_its_user() {
    let p = Project::new(
        "library",
        &[
            (
                "lib/ring/loft.toml",
                "[package]\nname = \"ring\"\nversion = \"0.1.0\"\n",
            ),
            (
                "lib/ring/src/ring.loft",
                "use two::*;\npub fn r(n: integer) -> integer { if n == 0 { 7 } else { t(n - 1) } }\n",
            ),
            (
                "lib/ring/src/two.loft",
                "use ring::*;\npub fn t(n: integer) -> integer { r(n) }\n",
            ),
            (
                "lib/ring/tests/ring.loft",
                "use ring;\nfn main() { println(\"{ring::r(3)}\"); }\n",
            ),
            (
                "prog/by_use.loft",
                "use ring;\nfn main() { println(\"{ring::r(3)}\"); }\n",
            ),
            (
                "prog/by_name.loft",
                "fn main() { println(\"{ring::r(3)}\"); }\n",
            ),
        ],
    );
    p.advises("prog/by_use.loft", "7", &[]);
    p.advises("prog/by_name.loft", "7", &[]);
    p.advises(
        "lib/ring/tests/ring.loft",
        "7",
        &["`ring.loft` uses `two.loft` (line 1), `two.loft` uses `ring.loft` (line 1)."],
    );
}

/// loft#3751.  `mid` does not declare `far`, and `low`, which does, loads it: `mid` may not have
/// it, whichever of the two lines comes first.
#[test]
fn a_library_another_package_loads_is_not_found_in_either_order() {
    for (tag, uses) in [
        ("after", "use low;\nuse far;\n"),
        ("before", "use far;\nuse low;\n"),
    ] {
        let mid = format!("{uses}pub fn m() -> integer {{ low::l() + far::f() }}\n");
        let p = Project::new(
            tag,
            &[
                (
                    "else/far/loft.toml",
                    "[package]\nname = \"far\"\nversion = \"0.1.0\"\n",
                ),
                ("else/far/src/far.loft", "pub fn f() -> integer { 1 }\n"),
                (
                    "lib/low/loft.toml",
                    "[package]\nname = \"low\"\nversion = \"0.1.0\"\n\n[dependencies]\nfar = { path = \"../../else/far\" }\n",
                ),
                (
                    "lib/low/src/low.loft",
                    "use far;\npub fn l() -> integer { far::f() }\n",
                ),
                (
                    "lib/mid/loft.toml",
                    "[package]\nname = \"mid\"\nversion = \"0.1.0\"\n\n[dependencies]\nlow = { path = \"../low\" }\n",
                ),
                ("lib/mid/src/mid.loft", &mid),
                (
                    "main.loft",
                    "use mid;\nfn main() { println(\"{mid::m()}\"); }\n",
                ),
            ],
        );
        for backend in ["--interpret", "--native"] {
            let (ok, stdout, said) = p.run(backend, "main.loft");
            assert!(
                !ok && said.contains("Library 'far' not found")
                    && said.contains(
                        "declare `far` under `[dependencies]` in the `loft.toml` of `mid`"
                    ),
                "[{tag} {backend}] {stdout}\n{said}"
            );
        }
    }
}
