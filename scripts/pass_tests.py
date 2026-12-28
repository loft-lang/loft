#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Which Rust tests the checks on `integration-ready` run, and on how many machines.

    scripts/pass_tests.py plan                    # what the change since the last green commit needs
    scripts/pass_tests.py plan --since REF        # …since another commit
    scripts/pass_tests.py plan --github           # …as the outputs of a job, with a summary
    scripts/pass_tests.py guards --loft PATH      # run the changed programs of tests/scripts

`scripts/after.py fix --pr` decides, as it does before a push to a pull request: the tests of the
subjects the change touches, or the whole curated set where the change reaches what every binary
depends on.  A change of code also runs the heavy binaries of `scripts/test_subjects.sh` and the
script corpus (`native`): a pull request cannot merge while one of them is red.  The change is
measured from the last commit on which `.github/workflows/ready-checks.yml` was green, not from the
last one it ran on: what a red run found is tested again until it is repaired.  Where no such commit
is an ancestor of HEAD, or GitHub does not say, the whole curated set runs.

The binaries are dealt over as many machines as their measured time fills (`scripts/ci_shards.tsv`),
none for an empty choice and at most six.  A step of `after.py` that no job of
that workflow or `tools-build.yml` runs makes `plan` fail, so a check added there is not left out
unseen.
"""
import argparse
import json
import os
import re
import subprocess
import sys

import after
import ci_shards

REPO = "loft-lang/loft"
MOST = 6
# Test seconds one machine takes: six of them hold every binary, about 10400.
PER_MACHINE = 1800
# …and the one Windows machine: its build takes 6 to 17 minutes and its tests about 0.6 of these seconds.
WINDOWS_SECONDS = 1800

# The steps of `after.py`, and the job that answers each: `loft` of tools-build.yml, any other of
# ready-checks.yml.
ANSWERED = {
    "build": "loft", "fmt": "quick", "rule tags": "quick", "o_proxy": "quick",
    "receipts review": "quick", "feature coverage": "quick", "doc gate": "quick",
    "c runtime": "quick",
    "quality-rows": "quick", "doc drift": "documents", "cargo check": "clippy", "clippy": "clippy",
    "clippy tests": "clippy", "optional-ratchet": "census", "rewrite-census": "census",
    "allocation pins": "pins", "platform census": "tests", "ownership-drop-gate": "tests",
    "tests": "tests", "guards interpret": "registers", "guards native": "registers",
}
# Test binaries with a job of their own there.
OWN_JOB = {"doc_hygiene", "index_hygiene"}


def git(*args):
    return subprocess.run(["git", *args], cwd=after.ROOT, capture_output=True, text=True)


def is_ancestor(sha):
    return git("merge-base", "--is-ancestor", sha, "HEAD").returncode == 0


def green_commits():
    """The commits whose checks were green, the newest first, or None where GitHub does not say."""
    p = subprocess.run(["gh", "api", f"repos/{REPO}/actions/workflows/ready-checks.yml/runs"
                                     "?event=workflow_dispatch&status=success&per_page=100",
                        "-q", ".workflow_runs[].head_sha"], capture_output=True, text=True)
    return None if p.returncode else p.stdout.split()


def base_of(since):
    """(the commit the change is measured from, why the whole set runs or None)."""
    if since:
        sha = git("rev-parse", "--verify", "-q", f"{since}^{{commit}}").stdout.strip()
        if sha and is_ancestor(sha):
            return sha, None
        why = f"{since} is no ancestor of this commit" if sha else f"{since} does not exist"
    else:
        green = green_commits()
        sha = next((c for c in green or [] if is_ancestor(c)), None)
        if sha:
            return sha, None
        why = "GitHub does not say which commit was green" if green is None else "no commit before it was green"
    return git("merge-base", "origin/main", "HEAD").stdout.strip(), why


def steps_of(base):
    paths = after.changed_paths(base)
    return after.plan("fix", paths, base, True, pr=True, fresh=True)[0] if paths else []


def choose(since):
    """The binaries to run, why these, whether the allocation pins are due, the base, and which of
    the binaries the change itself names."""
    base, whole = base_of(since)
    steps = {s.name: s for s in steps_of(base)}
    unknown = [n for n in steps if n not in ANSWERED]
    if unknown:
        sys.exit(f"pass_tests: after.py has a step no job of ready-checks.yml runs: {', '.join(unknown)} "
                 "(give it a job, and name that in ANSWERED)")
    if not steps and not whole:
        return [], "nothing changed", False, base, []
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
    named = [] if expr is None else sorted(set(names) - skip - OWN_JOB)
    if whole or "cargo check" in steps:
        names = [*names, ci_shards.CORPUS_BINARY, *ci_shards.heavy_of_a_push()]
        skip = skip - ci_shards.heavy_of_a_push()
    chosen = sorted(set(names) - skip - OWN_JOB)
    return chosen, why, bool(whole) or "allocation pins" in steps, base, named


def deal(names):
    """The binaries over the machines: [(leg, cargo target flags, test seconds)]."""
    total = sum(ci_shards.weigh(names).values())
    count = min(MOST, len(names), max(1, round(total / PER_MACHINE + 0.3)))
    legs = ci_shards.deal(names, count) if names else []
    return [(f"{i}/{count}", " ".join(ci_shards.target_flag(b) for b in sorted(leg)), round(secs))
            for i, (secs, leg) in enumerate(legs, 1)]


def windows_leg(names, named, turn):
    """What one Windows machine runs of `names`: those the change itself names, then as many of the
    others as its time holds, from another place in their order each `turn`.  Returns the flags, the
    test seconds, and the binaries left out."""
    weight = ci_shards.weigh(names)
    others = [b for b in names if b not in named]
    # A step of a third of what fits a machine: every binary comes up within a few turns.  One that
    # fills most of a machine fits only in front, which it is every fourth turn.
    at = turn * max(1, len(others) // (3 * MOST)) % len(others) if others else 0
    big = [b for b in others if weight[b] > WINDOWS_SECONDS / 3]
    front = [big[turn // 4 % len(big)]] if big and turn % 4 == 3 else []
    take, secs = [], 0.0
    for b in sorted(named, key=lambda b: weight[b]) + front + [b for b in others[at:] + others[:at] if b not in front]:
        if not take or secs + weight[b] <= WINDOWS_SECONDS:
            take.append(b)
            secs += weight[b]
    return " ".join(ci_shards.target_flag(b) for b in sorted(take)), round(secs), sorted(set(names) - set(take))


def windows_left(names, left):
    """One line for the state of the commit, or nothing."""
    if not left:
        return ""
    first = ", ".join(sorted(left, key=lambda b: -ci_shards.weigh(left)[b])[:6])
    return f"{len(left)} of the {len(names)} test binaries of this change on Windows, {first} among them"


def cmd_plan(a):
    names, why, pins, base, named = choose(a.since)
    legs = deal(names)
    text = [f"Rust tests of what changed since {base[:12]} — {why}",
            f"{len(names)} test binaries on {len(legs)} machine(s); "
            f"the allocation pins are {'due' if pins else 'not due'}"]
    text += [f"  {leg}  about {secs} test seconds: {flags}" for leg, flags, secs in legs]
    turn = int(os.environ.get("GITHUB_RUN_NUMBER") or 0)
    win, win_secs, left = windows_leg(names, named, turn) if names else ("", 0, [])
    text.append(f"on Windows {len(names) - len(left)} of them, about {win_secs} test seconds: {win}")
    print("\n".join(text))
    if a.github:
        short = why.removeprefix("the ").split(":")[0] if why.startswith("the whole") else why
        rows = [{"leg": leg, "args": flags, "what": short if len(short) <= 60 else short[:59] + "…"}
                for leg, flags, _ in legs]
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as f:
            f.write(f"legs={json.dumps(rows)}\npins={'yes' if pins else 'no'}\nwindows={win}\n"
                    f"windows_left={windows_left(names, left)}\n")
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write("### Rust tests of this commit\n\n```\n" + "\n".join(text) + "\n```\n")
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
        p.add_argument("--since", metavar="REF", help="default: the last commit whose checks were green")
        if name == "plan":
            p.add_argument("--github", action="store_true", help="write the job's outputs and summary")
        else:
            p.add_argument("--loft", required=True, help="the loft that runs them")
    a = ap.parse_args()
    return cmd_plan(a) if a.cmd == "plan" else cmd_guards(a)


if __name__ == "__main__":
    sys.exit(main())
