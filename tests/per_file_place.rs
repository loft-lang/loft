// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! loft#3395 — a program runs wherever it lies: in a directory its user cannot write in, a build
//! keeps its headers, its units and its lock in the user's loft cache, or in their private
//! temporary directory when that cannot be written either (`native_utils::build_dirs`).
//!
//! `LOFT_PLACE_EXE` names the `loft` to score: the suite's own by default, a port of it by hand.
//!
//! @falsified-at: f8df4c89c4 — both tests exit 1 on their first run.
//!   CHANNEL: the program's output and exit code; the files found below each directory.
//!   ARMED: the program's directory has mode 0555.
//!   WITNESS: `<dir>/.loft/per-file/p/hdr: Permission denied (os error 13)`.
//!   HOLDS: the same program in a directory its user can write in.

use loft::file_access as fa;
use loft::platform::set_permission_bits;
use std::path::{Path, PathBuf};

/// A directory of this test's own, its read-only parts opened again and removed at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("loft-place-{name}-{}", std::process::id()));
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(&dir).expect("scratch");
        Scratch(dir)
    }

    /// The program `p.loft` in `dir`, which answers `answer` through its library file `q`.
    fn program(&self, dir: &str, answer: u32) -> PathBuf {
        let at = self.0.join(dir);
        let _ = set_permission_bits(&at, 0o755);
        let _ = set_permission_bits(&at.join("lib"), 0o755);
        fa::create_dir_all(at.join("lib")).expect("program dir");
        fa::write(
            at.join("lib/q.loft"),
            format!("pub fn answer() -> integer {{ {answer} }}\n"),
        )
        .expect("q");
        fa::write(
            at.join("p.loft"),
            "use q;\n\nfn main() { println(\"{q::answer()}\"); }\n",
        )
        .expect("p");
        set_permission_bits(&at.join("lib"), 0o555).expect("mode");
        set_permission_bits(&at, 0o555).expect("mode");
        at
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for d in fa::read_dir(&self.0).unwrap_or_default() {
            let d = d.os_spelling();
            let _ = set_permission_bits(&d, 0o755);
            let _ = set_permission_bits(&d.join("lib"), 0o755);
        }
        let _ = fa::remove_dir_all(&self.0);
    }
}

/// Does a file mode bind this user?  Root writes in every directory.
fn modes_bind(at: &Path) -> bool {
    let probe = at.join("probe");
    let refused = fa::write(&probe, b"").is_err();
    let _ = fa::remove_file(&probe);
    refused
}

/// The program's answer, with the user's cache at `cache` and their temporary directory at `temp`;
/// what the per-file build traced must hold no refusal.
fn run(at: &Path, cache: &Path, temp: &Path, env: &[(&str, &Path)]) -> String {
    let exe = std::env::var("LOFT_PLACE_EXE").unwrap_or(env!("CARGO_BIN_EXE_loft").to_string());
    let mut cmd = loft::platform::process::harness_command(exe);
    for v in ["LOFT_NO_CACHE", "LOFT_NATIVE_CACHE_DIR", "LOFT_TMPDIR"] {
        cmd.env_remove(v);
    }
    cmd.current_dir(temp)
        .env("XDG_CACHE_HOME", cache)
        .env("TMPDIR", temp)
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_PER_FILE", "1")
        .arg("--native")
        .arg(at.join("p.loft"));
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("loft runs");
    assert!(
        out.status.success() && !fa::exists(at.join(".loft")),
        "{}: {}",
        at.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The per-file states below `root`: the directories that hold a program's `hdr`.
fn states(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for d in fa::read_dir(root.join("programs")).unwrap_or_default() {
        let state = d.os_spelling().join("per-file/p");
        if fa::is_dir(state.join("hdr")) && fa::is_dir(state.join("units")) {
            // A port named by `LOFT_PLACE_EXE` may build without a lock.
            assert!(
                std::env::var_os("LOFT_PLACE_EXE").is_some()
                    || fa::exists(fa::with_extension(&state, "lock")),
                "its lock lies beside it: {}",
                state.display()
            );
            found.push(state);
        }
    }
    found
}

/// Two programs of one name in two directories keep a state each, and an edit is seen.
#[test]
fn a_program_in_a_directory_its_user_cannot_write_in_runs() {
    let s = Scratch::new("cache");
    let (one, two) = (s.program("one", 41), s.program("two", 52));
    if !modes_bind(&one) {
        return;
    }
    let (cache, temp) = (s.0.join("cache"), s.0.join("temp"));
    fa::create_dir_all(&temp).expect("temp");
    assert_eq!(run(&one, &cache, &temp, &[]), "41");
    assert_eq!(run(&two, &cache, &temp, &[]), "52");
    assert_eq!(run(&one, &cache, &temp, &[]), "41", "its own state");
    assert_eq!(states(&cache.join("loft")).len(), 2);
    s.program("one", 63);
    assert_eq!(run(&one, &cache, &temp, &[]), "63", "an edited library");
}

/// The user has no cache directory they can write in either; a shared cache of compiled
/// programs is no place for the state.
#[test]
fn a_program_runs_where_the_cache_cannot_be_written_either() {
    let s = Scratch::new("temp");
    let at = s.program("one", 74);
    if !modes_bind(&at) {
        return;
    }
    let (temp, shared) = (s.0.join("temp"), s.0.join("shared"));
    fa::create_dir_all(&temp).expect("temp");
    let nowhere = at.join("no-cache");
    assert_eq!(run(&at, &nowhere, &temp, &[]), "74");
    let own = fa::read_dir(&temp)
        .expect("temp")
        .into_iter()
        .map(|d| states(&d.os_spelling()).len());
    assert_eq!(own.sum::<usize>(), 1, "one state, in the private directory");
    let given = [("LOFT_NATIVE_CACHE_DIR", shared.as_path())];
    assert_eq!(run(&at, &nowhere, &temp, &given), "74");
    // A cache directory named relative to where the run starts.
    assert_eq!(run(&at, Path::new("c"), &temp, &[]), "74");
}
