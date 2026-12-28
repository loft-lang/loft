#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The checks made before a push and on it, each command defined here and nowhere else.

    scripts/pr_checks.py                        # every check that reads only the tree's text
    scripts/pr_checks.py --base origin/main     # the same, held against another commit
    scripts/pr_checks.py format o_proxy         # these checks
    scripts/pr_checks.py --report loft-format   # say what is red, and exit 0
    scripts/pr_checks.py --list                 # the names, and the command behind each

`ci.yml` runs them on a pull request, `ready-checks.yml` on `integration-ready`, and
`after.py` before a push, so what one of them finds the others find too.  Every check runs, also
after a red one, and the last lines name the red ones.  Exit 1 when one is red, 2 when a name
does not exist.  With `--report` a red check makes nothing red: on GitHub it is a warning on the
run's page, and what it found stands in the run's summary.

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
    # Each test inside `src/` has a row that says what guards it without the Rust (@PLN254 G10).
    "src-ledger": "python3 doc/claude/plans/254-rust-out/probes/src_tests.py --check",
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
    "manifest-names": "python3 scripts/manifest_names.py check",
}

# Compile, need a loft or the index, or report what is red by design: run by name only.
BY_NAME = {
    "cargo-check": "cargo check -q --all-targets",
    "clippy": "cargo clippy -- -D warnings",
    "clippy-all": "cargo clippy --all-targets --all-features -- -D warnings",
    "clippy-no-default": "cargo clippy --no-default-features --all-targets -- -D warnings",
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
    # The same program gives the same C and the same executable wherever it is built.
    "repro-output": "bash scripts/repro-output.sh",
    # Read other repositories: the fixture libraries against their pinned tags, and the libraries
    # the registry lacks or has an older release of.
    "fixtures-pinned": "scripts/sync-fixtures.sh --check",
    "registry-coverage": "scripts/check_registry_coverage.sh",
    "contract-goldens": "BASE_REF={base} make check-contract-goldens",
    # What no loft program sees of `src/c`, asked in C (@PLN254 R17): needs a C compiler alone.
    "c-runtime": "python3 src/c/tests/run.py",
    # The command of loft in loft, which no check tool contains: its files are read together here alone.
    "port-command": "LOFT_NO_WARNINGS=1 target/release/loft --check $(python3 selfhost/bench/scratch.py libs) "
                    "selfhost/front/loft.loft",
    "loft-format": "target/release/loft fmt --check selfhost lib",
}

CHECKS = {**TEXT, **BY_NAME}


def command(name, base='"$(git merge-base origin/main HEAD)"'):
    """The shell command of check `name`, held against `base`."""
    return CHECKS[name].replace("{base}", base)


def summarise(name, said):
    """What the red check `name` found, on the page of the GitHub run."""
    page = os.environ.get("GITHUB_STEP_SUMMARY")
    if page:
        shown = said.strip().splitlines() or ["it printed nothing"]
        more = f"… and {len(shown) - 60} lines before these\n" if len(shown) > 60 else ""
        with open(page, "a", encoding="utf-8") as fh:
            fh.write(f"### `{name}` found something (it holds nothing back)\n\n"
                     f"`scripts/pr_checks.py {name}`\n\n````text\n{more}" + "\n".join(shown[-60:]) + "\n````\n\n")


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("names", nargs="*", metavar="CHECK", help="default: every check that reads text alone")
    ap.add_argument("--base", metavar="REF", help="default: where HEAD left origin/main")
    ap.add_argument("--report", action="store_true", help="a red check is told and makes nothing red")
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
        kept = {"stdout": subprocess.PIPE, "stderr": subprocess.STDOUT} if a.report else {}
        run = subprocess.run(["bash", "-c", cmd], cwd=ROOT, **kept)
        ok = run.returncode == 0
        if a.report:
            said = run.stdout.decode("utf-8", "replace")
            print(said, end="", flush=True)
            if not ok:
                summarise(name, said)
        if in_ci:
            print("::endgroup::")
        print(f"{'ok ' if ok else 'RED'} {name} ({time.monotonic() - start:.0f} s)", flush=True)
        if not ok:
            red.append(name)
    for name in red:
        mark = ("::warning::" if a.report else "::error::") if in_ci else ""
        print(f"{mark}red: {name} — scripts/pr_checks.py {name}", flush=True)
    return 1 if red and not a.report else 0


if __name__ == "__main__":
    sys.exit(main())
