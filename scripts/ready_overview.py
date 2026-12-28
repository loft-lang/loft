#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""How `integration-ready` stands, and can this commit of it carry a pull request.

    scripts/ready_overview.py [COMMIT]       COMMIT is origin/integration-ready unless given
    scripts/ready_overview.py --issues       also the issues it fixes and those found by way of them
    scripts/ready_overview.py --without-rust also how ready loft in loft is

It asks GitHub and git, and changes nothing.  First the STATE of `scripts/ready_state.py`: green, red
with its first errors, and NOT TESTED by name.  Then, each where it is asked for:

  fixed         the issues whose fix (`Fixes #N`) the commit has and `main` has not.
  found         the open issues found by way of those (`Found-via: #N`, and so on from there)
                whose fix it does not have.  One whose text says `measured on main @ <sha>`, with a
                commit of main, is a defect main has already.  Any other is to be looked at first:
                nobody has said yet that the fixes did not cause it.
  the round     what `ready-round.yml` said of this commit, or of which older one.  It only reports.
  without Rust  what the last round measured of the loft-written compiler against the Rust one, a
                line per subject beside the round before.  A line nobody measured says so.

The last line says whether a pull request can be cut from the commit: when its checks
(`ready-checks.yml`) are green.  The line before it names what to look at first.  Whether a pull
request is opened is not decided here.
"""
import argparse
import csv
import io
import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile

import ready_state

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REPO = "loft-lang/loft"
FIXES = re.compile(r"^\s*(?:Fixes|Closes|Resolves):?\s+(?:loft)?#(\d+)\b", re.I | re.M)
# `loft-libs-world#81` is an issue of another repository.
FOUND_VIA = re.compile(r"(?<![\w/-])#(\d+)")
ON_MAIN = re.compile(r"measured on main @ `?([0-9a-f]{7,40})", re.I)
# A run's state as it is said here, by its conclusion.
ROUND = {"success": "green", "failure": "RED", "cancelled": "not run (stopped, or it made way for a pull request or a newer commit)",
         "timed_out": "RED (out of time)", "startup_failure": "not run (GitHub could not start it)"}
# What the page of readiness holds: a job of the checks or of the round writes the number, in `ready.tsv` among its tables
# (`subject`, `count`, `of`, `part`).  A `~` counts what is still to go, any other what is there.
SUBJECTS = [
    ("programs", "programs that pass both halves", "selfhost/bench/lil_check.py"),
    ("text", "programs that print the same", "selfhost/bench/lil_check.py --outputs FILE"),
    ("leaks", "compiled programs that leave no store", "selfhost/bench/lil_check.py --outputs FILE"),
    ("diagnostics", "programs with the same errors and warnings", ""),
    ("functions", "functions with the same C", "scripts/emit_compare.py"),
    ("same-c", "programs with the same C", "scripts/emit_compare.py"),
    ("ship-functions", "functions with the same C, as shipped", "scripts/emit_compare.py --form ship"),
    ("ship-same-c", "programs with the same C, as shipped", "scripts/emit_compare.py --form ship"),
    ("layer-elab", "elaborator: programs of one tree", "selfhost/front/elab_gate.py"),
    ("layer-scope", "scope pass: programs that agree", "selfhost/bench/scope_survey.py"),
    ("layer-passes", "later passes: programs that agree", "selfhost/bench/passes_survey.py"),
    ("layer-bytecode", "bytecode writer: functions of the same bytes", "selfhost/bench/bgen_survey.py"),
    ("layer-c", "C writer: units of the same bytes", "selfhost/bench/cgen_survey.py --cgen"),
    ("layer-run", "bytecode runner: programs that agree", "selfhost/bench/run_image_survey.py"),
    ("switches", "test switches that work", ""),
    ("deciders~", "run-time deciders against the rule", ""),
    ("grouped~", "files still built as a group", ""),
    ("rust-tests", "Rust tests with a loft counterpart", ""),
    ("time", "processor time, as a multiple of Rust's", "selfhost/bench/lil_check.py --timings-tsv FILE"),
    ("memory", "peak memory, as a multiple of Rust's", "selfhost/bench/lil_check.py --timings-tsv FILE"),
]


def out(*cmd, ok=(0,)):
    p = subprocess.run(cmd, capture_output=True, text=True, cwd=ROOT, timeout=300)
    if p.returncode not in ok:
        sys.exit(f"{' '.join(cmd[:4])}: {p.stderr.strip()}")
    return p.stdout


def is_ancestor(a, b):
    return subprocess.run(["git", "merge-base", "--is-ancestor", a, b], cwd=ROOT, capture_output=True).returncode == 0


def via_of(body):
    """The issues a `Found-via:` line names, up to the first word that is no reference."""
    m = re.search(r"^\W*Found-via:\W*((?:(?:loft)?#\d+(?:,\s*|\s+and\s+)?)+)", body or "", re.I | re.M)
    return {int(n) for n in re.findall(r"#(\d+)", m[1])} if m else set()


def found_through(fixed, issues):
    """`{number: the issue it was found through}` for the open issues without a fix here, however
    many steps from a fixed one."""
    found, grew = {}, True
    while grew:
        grew = False
        for n, i in issues.items():
            through = via_of(i["body"]) & (fixed | set(found))
            if n not in fixed and n not in found and through:
                found[n] = min(through)
                grew = True
    return found


def measured_on(body, main):
    """The commit of main the issue says it was measured on, or nothing."""
    return next((sha for sha in ON_MAIN.findall(body or "") if is_ancestor(sha, main)), None)


def runs_of(workflow, commit):
    """The run of `workflow` on `commit`, and the newest one that ran on it or a commit before it."""
    runs = json.loads(out("gh", "api", f"repos/{REPO}/actions/workflows/{workflow}/runs?event=workflow_dispatch&per_page=50",
                          ok=(0, 1)) or "{}").get("workflow_runs") or []
    mine = [r for r in runs if r["head_sha"] == commit]
    ran = [r for r in runs if r["conclusion"] in ("success", "failure") and is_ancestor(r["head_sha"], commit)]
    return mine[0] if mine else None, ran[0] if ran else None


def say(run):
    return ROUND.get(run["conclusion"], run["conclusion"]) if run["status"] == "completed" else f"still {run['status']}"


def verdict(run):
    """The one line: can a pull request be cut from the commit whose checks are `run`."""
    if run and run["conclusion"] == "success":
        return f"a pull request can be cut from this commit: its checks are green  {run['html_url']}"
    return ("no pull request from this commit: its checks " + (f"are {say(run)}  {run['html_url']}" if run else "were not started"))


def measures(text):
    """`{subject: (count, of, parts seen, parts)}` of the `ready.tsv` rows of one round."""
    sums = {}
    for row in csv.DictReader(io.StringIO(text), delimiter="\t"):
        nr, parts = (int(x) for x in (row["part"] or "0/1").split("/", 1))
        got = sums.setdefault(row["subject"], [0.0, 0.0, set(), parts])
        if nr not in got[2]:
            got[0], got[1] = got[0] + float(row["count"]), got[1] + float(row["of"] or 0)
            got[2].add(nr)
    return {k: (a, b, len(seen), parts) for k, (a, b, seen, parts) in sums.items()}


def by_commit(names):
    """The archives of a commit's pass, checks and round together, the newest commit first.
    `names` are `(made, release, archive)`; a run made again counts once, by its last archive."""
    groups = {}
    for _, tag, name in sorted(names, reverse=True):
        kind, commit = name.split("-")[:2]
        groups.setdefault(commit, {}).setdefault(kind, (tag, name))
    return [(commit, list(kinds.values())) for commit, kinds in groups.items()]


def kept_measures():
    """The measures of the last two commits that have any, the newest first."""
    names = []
    listed = json.loads(out("gh", "release", "list", "-R", REPO, "-L", "200", "--json", "tagName"))
    for tag in sorted((r["tagName"] for r in listed if r["tagName"].startswith("timings-")), reverse=True)[:2]:
        assets = json.loads(out("gh", "release", "view", tag, "-R", REPO, "--json", "assets"))["assets"]
        names += [(a["createdAt"], tag, a["name"]) for a in assets if a["name"].startswith(("pass-", "checks-", "round-"))]
    kept = []
    with tempfile.TemporaryDirectory() as tmp:
        for commit, archives in by_commit(names)[:12]:
            tables = []
            for tag, name in archives:
                out("gh", "release", "download", tag, "-R", REPO, "-p", name, "-D", tmp)
                with tarfile.open(os.path.join(tmp, name)) as tar:
                    tables += [tar.extractfile(m).read().decode() for m in tar.getmembers() if os.path.basename(m.name) == "ready.tsv"]
            if tables:
                head = tables[0].split("\n", 1)[0]
                kept.append((commit, measures("\n".join([head] + [t.split("\n", 1)[1].rstrip("\n") for t in tables if "\n" in t]))))
            if len(kept) == 2:
                break
    return kept


def number(m):
    if not m:
        return "not measured"
    count, of, seen, parts = m
    text = f"{count:.0f} of {of:.0f}" if of else f"{count:g}"
    return text if seen == parts else f"{text} ({seen} of {parts} parts)"


def readiness(kept):
    now, before = (kept + [(None, {}), (None, {})])[:2]
    print(f"\nwithout Rust (measured on {now[0] or 'no commit yet'}, before it on {before[0] or 'none'})")
    rows = [(what, number(now[1].get(key.rstrip("~"))), number(before[1].get(key.rstrip("~"))) if before[0] else "", cmd)
            for key, what, cmd in SUBJECTS]
    wide = [max(len(r[i]) for r in rows) for i in range(3)]
    for r in rows:
        print("  " + "  ".join(c.ljust(w) for c, w in zip(r, wide + [0])).rstrip())


def issues_of(commit, main_):
    """Prints the issues fixed and found; returns those nobody has placed yet."""
    way = []
    fixed = {int(n) for n in FIXES.findall(out("git", "log", "--format=%B", f"{main_}..{commit}"))}
    listed = out("gh", "api", "--paginate", "-q", ".[]", f"repos/{REPO}/issues?state=open&per_page=100")
    issues = {i["number"]: i for i in map(json.loads, listed.splitlines()) if "pull_request" not in i}
    print(f"\nfixed: {len(fixed)} issue(s), {len(fixed & set(issues))} of them still open"
          + "".join(f"\n  #{n} {issues[n]['title']}" for n in sorted(fixed & set(issues))))

    found = found_through(fixed, issues)
    print(f"\nfound by way of those, open and not fixed here: {len(found)}")
    for n, through in sorted(found.items()):
        sha = measured_on(issues[n]["body"], main_)
        print(f"  #{n} (through #{through}) " + (f"main has it too (measured on {sha[:10]})" if sha else "NOT STATED whether main has it")
              + f": {issues[n]['title']}")
        if not sha:
            way.append(f"#{n}")
    return way


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("commit", nargs="?", default="origin/integration-ready")
    ap.add_argument("--issues", action="store_true", help="the issues the commit fixes, and those found by way of them")
    ap.add_argument("--without-rust", action="store_true", help="what the last round measured of the loft-written compiler")
    ap.add_argument("--no-fetch", action="store_true", help="take origin as this checkout last saw it")
    o = ap.parse_args()
    if not o.no_fetch:
        out("git", "fetch", "-q", "origin")
    there = subprocess.run(["git", "rev-parse", "--verify", "-q", f"{o.commit}^{{commit}}"], cwd=ROOT, capture_output=True, text=True)
    if there.returncode:
        sys.exit(f"{o.commit}: no such commit; integration-ready exists once a pass has moved it")
    commit, main_ = there.stdout.strip(), "origin/main"
    ready_state.state()
    print(f"\n{commit[:10]}  {out('git', 'log', '-1', '--format=%s', commit).strip()}")
    way = []

    lacks = out("git", "log", "--format=%h %s", f"{commit}..{main_}").splitlines()
    if lacks:
        way.append(f"it lacks {len(lacks)} commit(s) of main")
        print(f"\nmain has {len(lacks)} commit(s) it does not have, the newest {lacks[0]}")

    if o.issues:
        way += issues_of(commit, main_)

    mine, ran = runs_of("ready-round.yml", commit)
    print("\nthe round: " + (f"{say(mine)}  {mine['html_url']}" if mine else "not started for this commit"))
    if not mine or mine["conclusion"] != "success":
        if ran and ran != mine:
            print(f"  the last one ran on the older {ran['head_sha'][:10]}: {say(ran)}  {ran['html_url']}")
    if o.without_rust:
        readiness(kept_measures())
    print()
    if way:
        print(f"to look at first: {', '.join(way)}")
    print(verdict(runs_of("ready-checks.yml", commit)[0]))


if __name__ == "__main__":
    main()
