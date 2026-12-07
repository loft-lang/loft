// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// Guards the finding written up in doc/security/2026-11-library-vetting-beside-a-signing-key.md.
// exemption (asked of the owner): `scripts/vet-lib.sh` is the maintainers' bash tool, and the
// registry CI that vets a submission runs it on Linux; the test puts a stub `git` on a Unix
// PATH.  Windows substitute: none.
#![cfg(unix)]

//! `scripts/vet-lib.sh` runs a submitted library's tests, its code and a C part's, as whoever
//! runs it.  A submission from outside the project is vetted in the registry's CI instead
//! (REGISTRY_SUBMIT.md, `vet-submission.yml`), and on a machine that holds a registry signing
//! key the script refuses it before anything is fetched: someone else's code never runs next
//! to the key every install trusts.
//!
//! The script runs with a HOME of the test's own and a `git` stub that records its call and
//! fails, so no cell reaches the network or builds anything: a refused run exits 4 and never
//! calls `git`; every run the gate lets through reaches the clone (the stub's exit 1).

use loft::file_access as fa;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Runs `vet-lib.sh <args>` with HOME at `home` (holding a signing key file when `key`), and
/// answers its exit code, its stderr and whether it called `git`.
fn vet(tmp: &Path, name: &str, key: bool, args: &[&str]) -> (i32, String, bool) {
    let home = tmp.join(name);
    if key {
        fa::create_dir_all(home.join(".loft/trust-root")).unwrap();
        fa::write(
            home.join(".loft/trust-root/registry-signing-key.bin"),
            [7u8; 32],
        )
        .unwrap();
    } else {
        fa::create_dir_all(&home).unwrap();
    }
    let bin = tmp.join(format!("{name}-bin"));
    fa::create_dir_all(&bin).unwrap();
    let called = tmp.join(format!("{name}-git-called"));
    let stub = bin.join("git");
    fa::write(
        &stub,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", called.display()),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = loft::platform::process::harness_command("bash")
        .arg(repo_root().join("scripts/vet-lib.sh"))
        .args(args)
        .env("HOME", &home)
        .env("PATH", path)
        .output()
        .expect("run vet-lib.sh");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        fa::exists(&called),
    )
}

/// A submission from outside the project, on a machine with a signing key, is refused before
/// it is fetched; `--isolated` (the registry's CI), the project's own repository, and a
/// machine without a key all reach the clone.  Fails on a build of the script without the
/// refusal: the first cell then reaches the clone too.
///
/// @falsified-at: f198931500 — with the refusal's `exit 4` removed the first cell reaches the
/// clone, and the test fails.
#[test]
fn an_outside_library_is_not_vetted_beside_a_signing_key() {
    let tmp = std::env::temp_dir().join(format!("loft_vet_lib_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    let refused = vet(&tmp, "keyed", true, &["someone/cool-lib", "v0.1.0"]);
    let isolated = vet(
        &tmp,
        "isolated",
        true,
        &["someone/cool-lib", "v0.1.0", "--isolated"],
    );
    let own = vet(&tmp, "own", true, &["loft-lang/loft-libs-core", "v0.1.0"]);
    let keyless = vet(&tmp, "keyless", false, &["someone/cool-lib", "v0.1.0"]);
    let _ = fa::remove_dir_all(&tmp);

    assert_eq!(refused.0, 4, "refused with exit 4: {}", refused.1);
    assert!(
        refused.1.contains("holds a registry signing key"),
        "saying why: {}",
        refused.1
    );
    assert!(!refused.2, "and nothing is fetched");
    for (what, (code, err, cloned)) in [
        ("--isolated", isolated),
        ("the project's own", own),
        ("no key here", keyless),
    ] {
        assert!(
            cloned && code == 1,
            "{what} reaches the clone: exit {code}, {err}"
        );
    }
}
