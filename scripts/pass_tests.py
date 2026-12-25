#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Which Rust tests a pass on `integration` runs, and on how many machines.

    scripts/pass_tests.py plan                    # what the change since integration-ready needs
    scripts/pass_tests.py plan --since REF        # …since another commit
    scripts/pass_tests.py plan --github           # …as the outputs of a job, with a summary
    scripts/pass_tests.py guards --loft PATH      # run the changed programs of tests/scripts

`scripts/after.py fix --pr` decides, as it does before a push to a pull request: the tests of the
subjects the change touches, or the whole curated set (every test binary but the heavy ones of
`scripts/test_subjects.sh`) where the change reaches what every binary depends on.  The change is
measured from the commit `integration-ready` stands on.  Where that branch does not exist, or is
no ancestor of HEAD, the whole curated set runs.

The binaries are dealt over as many machines as their measured time fills (`scripts/ci_shards.tsv`),
none for an empty choice and at most five.  A step of `after.py` that no job of
`.github/workflows/tools-build.yml` runs makes `plan` fail, so a check added there is not left out
of a pass unseen.
"""
import argparse
import json
import os
import re
import subprocess
import sys

import after
import ci_shards

MOST = 5
# Test seconds one machine takes: five of them held the whole curated set, about 9000.
PER_MACHINE = 1800

# The steps of `after.py`, and the job of tools-build.yml that answers each.
ANSWERED = {
    "build": "loft", "fmt": "quick", "rule tags": "quick", "o_proxy": "quick",
    "receipts review": "quick", "feature coverage": "quick", "doc gate": "quick",
    "quality-rows": "quick", "doc drift": "documents", "cargo check": "clippy", "clippy": "clippy",
    "clippy tests": "clippy", "optional-ratchet": "census", "rewrite-census": "census",
    "allocation pins": "pins", "platform census": "tests", "ownership-drop-gate": "tests",
    "tests": "tests", "guards interpret": "registers", "guards native": "registers",
}
# Test binaries with a job of their own in the pass.
OWN_JOB = {"doc_hygiene", "index_hygiene"}


def git(*args):
    return subprocess.run(["git", *args], cwd=after.ROOT, capture_output=True, text=True)


def base_of(since):
    """(the commit the change is measured from, why the whole set runs or None)."""
    ready = since or "origin/integration-ready"
    sha = git("rev-parse", "--verify", "-q", f"{ready}^{{commit}}").stdout.strip()
    if sha and git("merge-base", "--is-ancestor", sha, "HEAD").returncode == 0:
        return sha, None
    return (git("merge-base", "origin/main", "HEAD").stdout.strip(),
            f"{ready} is no ancestor of this commit" if sha else f"{ready} does not exist")


def steps_of(base):
    paths = after.changed_paths(base)
    return after.plan("fix", paths, base, True, pr=True, fresh=True)[0] if paths else []


def choose(since):
    """The binaries to run, why these, whether the allocation pins are due, and the base."""
    base, whole = base_of(since)
    steps = {s.name: s for s in steps_of(base)}
    unknown = [n for n in steps if n not in ANSWERED]
    if unknown:
        sys.exit(f"pass_tests: after.py has a step no job of tools-build.yml runs: {', '.join(unknown)} "
                 "(give it a job, and name that in ANSWERED)")
    if not steps and not whole:
        return [], "nothing changed", False, base
    expr, why = (None, whole) if whole else after.tests_pick(base)
    if expr is None:
        ci_shards.curated = True
        names = ci_shards.all_binaries()
        skip = ci_shards.excluded_binaries()
        ci_shards.curated = False
        why = f"the whole curated set: {why}"
    else:
        names = re.findall(r"binary\((\w+)\)", expr)
        if "platform_census" in steps["tests"].cmd:
            names.append("lib")
        if "ownership-drop-gate" in steps:
            names.append("ownership_drop_gate")
        skip = ci_shards.excluded_binaries()
    chosen = sorted(set(names) - skip - OWN_JOB)
    return chosen, why, bool(whole) or "allocation pins" in steps, base


def deal(names):
    """The binaries over the machines: [(leg, cargo target flags, test seconds)]."""
    total = sum(ci_shards.weigh(names).values())
    count = min(MOST, len(names), max(1, round(total / PER_MACHINE + 0.3)))
    legs = ci_shards.deal(names, count) if names else []
    return [(f"{i}/{count}", " ".join(ci_shards.target_flag(b) for b in sorted(leg)), round(secs))
            for i, (secs, leg) in enumerate(legs, 1)]


def cmd_plan(a):
    names, why, pins, base = choose(a.since)
    legs = deal(names)
    text = [f"Rust tests of what changed since {base[:12]} — {why}",
            f"{len(names)} test binaries on {len(legs)} machine(s); "
            f"the allocation pins are {'due' if pins else 'not due'}"]
    text += [f"  {leg}  about {secs} test seconds: {flags}" for leg, flags, secs in legs]
    print("\n".join(text))
    if a.github:
        short = why.removeprefix("the ").split(":")[0] if why.startswith("the whole") else why
        rows = [{"leg": leg, "args": flags, "what": short if len(short) <= 60 else short[:59] + "…"}
                for leg, flags, _ in legs]
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as f:
            f.write(f"legs={json.dumps(rows)}\npins={'yes' if pins else 'no'}\n")
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write("### Rust tests of this pass\n\n```\n" + "\n".join(text) + "\n```\n")
    return 0


def cmd_guards(a):
    base, _ = base_of(a.since)
    red = []
    for s in steps_of(base):
        if s.name.startswith("guards "):
            print(f"{s.name}: {s.why}", flush=True)
            if subprocess.run(s.cmd.replace(str(after.BIN), a.loft), shell=True, cwd=after.ROOT).returncode:
                red.append(s.name)
    print("red: " + ", ".join(red) if red else "the changed programs of tests/scripts: none red")
    return 1 if red else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name, about in (("plan", "which tests, on how many machines"), ("guards", "the changed programs of tests/scripts")):
        p = sub.add_parser(name, help=about)
        p.add_argument("--since", metavar="REF", help="default: origin/integration-ready")
        if name == "plan":
            p.add_argument("--github", action="store_true", help="write the job's outputs and summary")
        else:
            p.add_argument("--loft", required=True, help="the loft that runs them")
    a = ap.parse_args()
    return cmd_plan(a) if a.cmd == "plan" else cmd_guards(a)


if __name__ == "__main__":
    sys.exit(main())
