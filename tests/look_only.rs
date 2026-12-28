// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! A command that only looks at a program changes nothing in its project (loft#3228): every one of
//! them runs over a project without a `loft.lock`, and the folder is compared before and after.

#![cfg(feature = "registry")]

use loft::file_access as fa;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[path = "common/mod.rs"]
mod common;

/// The files and folders under `dir`, relative to it.
fn listing(dir: &Path) -> BTreeSet<String> {
    fn walk(root: &Path, at: &Path, out: &mut BTreeSet<String>) {
        for entry in fa::read_dir(at).expect("read the project") {
            let path = entry.os_spelling();
            let name = path.strip_prefix(root).unwrap().to_string_lossy();
            out.insert(name.replace('\\', "/"));
            if fa::is_dir(&path) {
                walk(root, &path, out);
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(dir, dir, &mut out);
    out
}

/// A project that uses a published library and has no lock.
fn project(root: &Path) -> PathBuf {
    let dir = root.join("shop");
    fa::create_dir_all(dir.join("src")).unwrap();
    fa::write(
        dir.join("loft.toml"),
        "[package]\nname = \"shop\"\nversion = \"0.1.0\"\n\n[library]\nentry = \"src/shop.loft\"\n\n\
         [dependencies]\ncrypto = \">=0.5.1\"\n",
    )
    .unwrap();
    fa::write(
        dir.join("src/shop.loft"),
        "use crypto;\nfn main() { println(\"{len(crypto::sha256(\"a\"))}\"); }\n",
    )
    .unwrap();
    dir
}

/// `loft <args>` in the project; what it added there, and what it said.
fn added(home: &Path, dir: &Path, args: &[&str]) -> (BTreeSet<String>, String) {
    let before = listing(dir);
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .args(args)
        .env("LOFT_HOME", home)
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_TIMEOUT", "120")
        .env_remove("LOFT_OFFLINE")
        .env_remove("LOFT_NO_AUTO_INSTALL")
        .current_dir(dir)
        .output()
        .expect("spawn loft");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (listing(dir).difference(&before).cloned().collect(), said)
}

/// The registry is the published one, since only a signed index of this week is accepted.  Where
/// it cannot be reached no command writes a lock, so that half says it was skipped; that a look
/// records nothing is then held by `look_only_tests` in `src/parser/packages.rs`.
///
/// @falsified-at: c5b1423df0 — each command below leaves `loft.lock`, and `introspect`, `--dump`
/// and `--emit-c` also `src/.loft/log.txt`.
#[test]
fn a_command_that_only_looks_changes_nothing_in_the_project() {
    let root = std::env::temp_dir().join(format!("loft_look_only_{}", std::process::id()));
    let _ = fa::remove_dir_all(&root);
    let home = root.join("home");
    fa::create_dir_all(&home).unwrap();
    let outs: Vec<String> = (0..5)
        .map(|nr| root.join(format!("out{nr}")).to_string_lossy().into_owned())
        .collect();
    let src = "src/shop.loft";

    // The control: a run does record what it resolved.
    let (ran, said) = added(&home, &project(&root.join("run")), &["--interpret", src]);
    let reached = ran.contains("loft.lock");
    if !reached {
        eprintln!("SKIPPED: the registry was not reached, so no lock could be written:\n{said}");
        assert!(said.contains("auto-install failed"), "{said}");
    }

    let looks: [&[&str]; 11] = [
        &["--check", src],
        &["check", src],
        &["layout", "check", src],
        &["introspect", src],
        &["--dump", src],
        &["sandbox-check", src],
        &["--native-emit", &outs[0], src],
        &["--emit-c", &outs[1], src],
        &["--emit-c-bodies", &outs[2], src],
        &["--emit-image", &outs[3], src],
        &["--emit-run-image", &outs[4], src],
    ];
    let mut wrong = Vec::new();
    std::thread::scope(|all| {
        let runs: Vec<_> = looks
            .iter()
            .enumerate()
            .map(|(nr, args)| {
                let dir = project(&root.join(format!("look{nr}")));
                let home = &home;
                all.spawn(move || (args.join(" "), added(home, &dir, args)))
            })
            .collect();
        for run in runs {
            let (command, (new, said)) = run.join().expect("a look");
            if !new.is_empty() {
                wrong.push(format!("loft {command} added {new:?}"));
            }
            if reached && said.contains("error") {
                wrong.push(format!("loft {command} failed: {said}"));
            }
        }
    });
    // The gate of a project builds and tests it, so it leaves its outputs, but no lock.
    let (new, _) = added(&home, &project(&root.join("gate")), &["check"]);
    if new.contains("loft.lock") {
        wrong.push("loft check of a project wrote loft.lock".to_string());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let _ = fa::remove_dir_all(&root);
}
