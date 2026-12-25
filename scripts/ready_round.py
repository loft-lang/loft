#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""What `.github/workflows/ready-round.yml` runs, and whether it may start.

    scripts/ready_round.py plan --index index.json    the programs of the round, and the libraries
                                                      they use, as lines for $GITHUB_OUTPUT
    scripts/ready_round.py pr-runs                    exit 1 while a pull request's run is waiting
                                                      or going, or when GitHub does not say

The libraries are not listed here: they are what the programs' manifests declare and what those
libraries declare in turn, each at the version `scripts/revalidate_matrix.py` checks.
"""
import argparse
import glob
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
import revalidate_matrix  # noqa: E402

# The programs, by their name in consumer-main-health.yml, each for what no other one here shows.
# One more costs a machine about as long as its own tests take, at every move of integration-ready.
PROGRAMS = {
    "moros": "five packages of its own on each other, a map in a store, a renderer",
    "crawler": "the largest program, on the exact-geometry libraries and generated meshes",
    "routing": "number kernels over large vectors, with no library at all",
}
HEALTH = os.path.join(ROOT, ".github", "workflows", "consumer-main-health.yml")
# Pull-request workflows that hold no machine for long; the round does not make way for them.
SMALL = {"close-plans"}
OPEN = ("queued", "in_progress", "waiting", "pending", "requested")


def repo_of(name, text):
    """The repository and branch consumer-main-health.yml checks `name` from."""
    m = re.search(rf"^ *- name: {re.escape(name)}\n *repo: (\S+)\n *ref: (\S+)\n", text, re.M)
    if not m:
        sys.exit(f"{os.path.relpath(HEALTH, ROOT)} has no program `{name}`")
    return m[1], m[2]


def declared(top):
    """The registry's libraries the manifests below `top` name: a dependency by `path` is the
    program's own."""
    names = set()
    for path in glob.glob(os.path.join(top, "**", "loft.toml"), recursive=True):
        with open(path, "rb") as f:
            deps = tomllib.load(f).get("dependencies", {})
        names |= {n for n, want in deps.items() if not (isinstance(want, dict) and "path" in want)}
    return names


def closure(names, packages, legs):
    """`names` and all they need.  One without a leg is no library of the revalidation (its policy
    says why); it is named, since it is not checked."""
    version = {leg["name"]: leg["version"] for leg in legs}
    todo, seen = sorted(names), set()
    while todo:
        n = todo.pop()
        if n in seen:
            continue
        seen.add(n)
        if n in version:
            todo += packages[n]["versions"][version[n]].get("deps") or {}
        else:
            print(f"::notice::{n} is used by a program of the round and not checked by it", file=sys.stderr)
    return sorted(seen & set(version))


def plan(index):
    with open(HEALTH, encoding="utf-8") as f:
        health = f.read()
    names = set()
    with tempfile.TemporaryDirectory() as tmp:
        for name in PROGRAMS:
            repo, ref = repo_of(name, health)
            to = os.path.join(tmp, name)
            subprocess.run(["git", "clone", "-q", "--depth", "1", "-b", ref, f"https://github.com/{repo}", to], check=True)
            names |= declared(to)
    with open(index, encoding="utf-8") as f:
        packages = json.load(f)["packages"]
    legs = revalidate_matrix.legs(index, lambda m: None)
    print("consumers=" + " ".join(PROGRAMS))
    print("libraries=" + " ".join(closure(names, packages, legs)))


def pr_runs(repo):
    found = []
    for status in OPEN:
        p = subprocess.run(["gh", "api", f"repos/{repo}/actions/runs?event=pull_request&status={status}&per_page=100"],
                           capture_output=True, text=True, timeout=120)
        if p.returncode:
            print(f"GitHub does not say which runs are {status}: {p.stderr.strip()}")
            return 1
        found += [r for r in json.loads(p.stdout)["workflow_runs"]
                  if os.path.splitext(os.path.basename(r["path"]))[0] not in SMALL]
    for r in found[:5]:
        print(f"a pull request's run is {r['status']}: {r['name']} on {r['head_branch']} ({r['html_url']})")
    return 1 if found else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("what", choices=("plan", "pr-runs"))
    ap.add_argument("--index", help="the registry's index.json")
    ap.add_argument("--repo", default="loft-lang/loft")
    o = ap.parse_args()
    if o.what == "pr-runs":
        return pr_runs(o.repo)
    if not o.index:
        ap.error("plan needs --index FILE")
    return plan(o.index)


if __name__ == "__main__":
    sys.exit(main())
