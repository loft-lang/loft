// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! The publish path may not sign a version nobody can install.
//!
//! `registry_maintain.sh` refused `hex_way` 0.1.9 (its `hex_edge` floor sat behind a declared
//! break) and still published `hex_roof` 0.1.12 and `hex_draw` 0.1.12, which need a `hex_way`
//! of at least 0.1.9.  Neither could be installed, every `hex_*` release resolving through
//! `hex_roof` failed with them, and each later library PR's compat check went red until the
//! three were yanked by hand.  The run now checks, once all its publishes are in, that each
//! new version's dependencies resolve to live releases that are installable themselves, and
//! takes back the ones that do not — cascading to their dependents.
//!
//! The check runs out of the script itself, as `registry_publish_categories.rs` runs the fold:
//! its Python body is lifted from `registry_maintain.sh`, so this cannot drift from the rule.

use loft::file_access as fa;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The installability check's Python body, from its argument line to its heredoc terminator.
fn check_source() -> String {
    let script = fa::read_to_string(repo_root().join("scripts/registry_maintain.sh"))
        .expect("registry_maintain.sh readable");
    let start = script.find("index_path, *published = sys.argv[1:]").expect(
        "the installability check's argument line — did registry_maintain.sh change shape?",
    );
    let rest = &script[start..];
    let end = rest
        .find("\nUNSAT\n")
        .expect("the check's heredoc terminator");
    format!("import json, sys\n{}", &rest[..end])
}

const INDEX: &str = r#"{"schema_version": 1, "updated": "2026-12-06T00:00:00Z", "packages": {
  "way":  {"description": "d", "homepage": "h", "categories": ["game"], "yanked": [],
           "versions": {"0.1.8": {"url": "u", "sha256": "s"}}},
  "roof": {"description": "d", "homepage": "h", "categories": ["game"], "yanked": [],
           "versions": {"0.1.11": {"url": "u", "sha256": "s", "deps": {"way": ">=0.1.8"}},
                        "0.1.12": {"url": "u", "sha256": "s", "deps": {"way": ">=0.1.9"}}}},
  "draw": {"description": "d", "homepage": "h", "categories": ["game"], "yanked": [],
           "versions": {"0.1.13": {"url": "u", "sha256": "s", "deps": {"roof": ">=0.1.12"}}}},
  "fine": {"description": "d", "homepage": "h", "categories": ["game"], "yanked": [],
           "versions": {"0.2.0": {"url": "u", "sha256": "s", "deps": {"way": ">=0.1.8"}}}},
  "a":    {"description": "d", "homepage": "h", "categories": ["game"], "yanked": [],
           "versions": {"1.0.0": {"url": "u", "sha256": "s", "deps": {"b": ">=1.0.0"}}}},
  "b":    {"description": "d", "homepage": "h", "categories": ["game"], "yanked": [],
           "versions": {"1.0.0": {"url": "u", "sha256": "s"}}}}}"#;

#[test]
fn a_version_whose_dependency_cannot_be_installed_is_taken_back_with_its_dependents() {
    let dir = std::env::temp_dir().join(format!("loft_reginst_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("temp dir");
    let script = dir.join("check.py");
    fa::write(&script, check_source()).expect("write check");
    let index = dir.join("index.json");
    fa::write(&index, INDEX).expect("write index");
    // This run published roof 0.1.12, draw 0.1.13, fine 0.2.0, and a/b — `a` listed before
    // the `b` it needs, as a run's order may have it.
    let out = loft::platform::process::harness_command("python3")
        .arg(&script)
        .arg(&index)
        .args([
            "roof@0.1.12",
            "draw@0.1.13",
            "fine@0.2.0",
            "a@1.0.0",
            "b@1.0.0",
        ])
        .output()
        .expect("python3");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let taken: Vec<&str> = stdout
        .lines()
        .map(|l| l.split('\t').next().unwrap_or(""))
        .collect();
    assert_eq!(
        taken,
        ["roof@0.1.12", "draw@0.1.13"],
        "roof needs a way the index lacks, and draw can only resolve through it\n{stdout}"
    );
    assert!(
        stdout.contains("way >=0.1.9: no release in the index satisfies it"),
        "{stdout}"
    );
    // What the written index holds, read back the way the signer reads it: as JSON.
    let left = loft::platform::process::harness_command("python3")
        .arg("-c")
        .arg(
            "import json,sys; p=json.load(open(sys.argv[1]))['packages']; \
             print(' '.join(sorted(f'{n}@{v}' for n in p for v in p[n]['versions'])))",
        )
        .arg(&index)
        .output()
        .expect("python3");
    let left = String::from_utf8_lossy(&left.stdout);
    assert_eq!(
        left.trim(),
        "a@1.0.0 b@1.0.0 fine@0.2.0 roof@0.1.11 way@0.1.8",
        "roof 0.1.12 and draw 0.1.13 taken back (draw's package with them); the earlier roof, \
         the installable release and the pair published in one run stay"
    );
    let _ = fa::remove_dir_all(&dir);
}
