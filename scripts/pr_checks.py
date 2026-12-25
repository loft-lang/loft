#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The checks made before a push and on it, each command defined here and nowhere else.

    scripts/pr_checks.py                        # every check that reads only the tree's text
    scripts/pr_checks.py --base origin/main     # the same, held against another commit
    scripts/pr_checks.py format o_proxy         # these checks
    scripts/pr_checks.py --list                 # the names, and the command behind each

`ci.yml` runs them on a pull request, `ready-checks.yml` on `integration-ready`, and
`after.py` before a push, so what one of them finds the others find too.  Every check runs, also
after a red one, and the last lines name the red ones.  Exit 1 when one is red, 2 when a name
does not exist.

`--base` is the commit whose findings a change may add nothing to; the default is the commit
where HEAD left `origin/main`.
"""
import argparse
import os
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Read the tree's text alone: seconds each, no build and no loft.  {base} is --base.
TEXT = {
    "format": "cargo fmt -- --check",
    "feature-coverage": "scripts/feature_coverage.sh --check",
    "feature-tags": "scripts/feature_hygiene.sh --check",
    "o_proxy": "python3 scripts/o_proxy_check.py",
    # What Rust tests hold about the source's text: `source_rules.py --list` names them.
    "source-rules": "python3 scripts/source_rules_test.py -q && python3 scripts/source_rules.py",
    "rule-tags": "python3 scripts/rule_tags.py check",
    "receipts-review": "python3 scripts/falsify-review.py --check",
    "quality-rows": "python3 scripts/join.py quality-rows --check",
    "comments": "scripts/lint_comments.sh --check",
    "doc-lint": "python3 scripts/doc_lint.py --gate --since {base} --changed",
    "doc-timeline": "python3 scripts/doc_lint.py --since {base} --changed --fail-on timeline",
    "browser-bundle": "scripts/check_bundle_fresh.sh {base}",
    "fixtures-unreleased": "scripts/sync-fixtures.sh --check-unreleased",
    "label-guard": "node tools/label_guard_selftest.mjs",
    "contract-trailer": "python3 scripts/contract_labels.py --self-test",
}

# Compile, need a loft or the index, or report what is red by design: run by name only.
BY_NAME = {
    "cargo-check": "cargo check -q --all-targets",
    "clippy": "cargo clippy -- -D warnings",
    "clippy-all": "cargo clippy --all-targets --all-features -- -D warnings",
    # The code `cfg(windows)` hides from the Linux run, linted for that target without a Windows
    # machine.  Without default features: `ring` (registry, remote-store) needs a Windows C
    # toolchain to build.
    "clippy-windows": "rustup target add x86_64-pc-windows-msvc && cargo clippy --lib --bins "
                      "--no-default-features --features mmap,native-extensions,threading,random "
                      "--target x86_64-pc-windows-msvc -- -D warnings",
    # The front end's allocation counts against their pins, a row per build profile.
    "allocation-pins": "cargo test -q --test frontend_counts -- --ignored",
    "allocation-pins-release": "cargo test --release -q --test frontend_counts -- --ignored",
    "doc-drift": "scripts/check_doc_drift.sh",
    # What a runner regenerates (`scripts/derive-ci.sh`), and is there a check for: the browser
    # bundle's source stamp, and the sprite pack of the gallery's game.
    "bundle-stamp": "[ \"$(scripts/wasm_bundle_stamp.sh)\" = \"$(cat doc/pkg-src.stamp)\" ]",
    "sprite-pack": "cd tools/brick-buster && LOFT_NO_NATIVE_LIBS=1 ../../target/release/loft --interpret check_pack.loft",
    "loft-format": "target/release/loft fmt --check selfhost lib",
}

CHECKS = {**TEXT, **BY_NAME}


def command(name, base='"$(git merge-base origin/main HEAD)"'):
    """The shell command of check `name`, held against `base`."""
    return CHECKS[name].replace("{base}", base)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("names", nargs="*", metavar="CHECK", help="default: every check that reads text alone")
    ap.add_argument("--base", metavar="REF", help="default: where HEAD left origin/main")
    ap.add_argument("--list", action="store_true", help="name the checks and stop")
    a = ap.parse_args(argv)
    if a.list:
        for name in CHECKS:
            print(f"{name:<20} {command(name, a.base or '<base>')}")
        return 0
    unknown = [n for n in a.names if n not in CHECKS]
    if unknown:
        print(f"pr_checks: no check {', '.join(unknown)}; --list names them", file=sys.stderr)
        return 2
    red = []
    in_ci = os.environ.get("GITHUB_ACTIONS") == "true"
    for name in a.names or TEXT:
        cmd = command(name, a.base) if a.base else command(name)
        print(f"{'::group::' if in_ci else '── '}{name}: {cmd}", flush=True)
        start = time.monotonic()
        ok = subprocess.run(["bash", "-c", cmd], cwd=ROOT).returncode == 0
        if in_ci:
            print("::endgroup::")
        print(f"{'ok ' if ok else 'RED'} {name} ({time.monotonic() - start:.0f} s)", flush=True)
        if not ok:
            red.append(name)
    for name in red:
        print(f"{'::error::' if in_ci else ''}red: {name} — scripts/pr_checks.py {name}", flush=True)
    return 1 if red else 0


if __name__ == "__main__":
    sys.exit(main())
