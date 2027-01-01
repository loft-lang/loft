#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""What the nightly run has to do for this commit, before it starts anything.

    scripts/nightly_plan.py SHA [--weekly] [--repeat]     # the first job of nightly.yml; by hand it only prints

A job that asks about the commit alone gives the same answer every night, so it is left out where this
commit has its answer: from the push run of `ci.yml`, once that has ended green or red, and from the
nights of the same commit.  Cancelled, out of time and never started are no answers.  The jobs go in the
groups of `night.GROUPS`: a group with one job that has no answer runs whole, but for the test legs and the
sweep's shards of `ci.yml`, which run one by one (a macOS leg often gets no machine).  What the world can
change is in no group and runs every night.  `--weekly` asks for Saturday's checks as well, and `--repeat`
leaves nothing out.

It prints `kept`, `legs`, `shards` and `said` as `name=value`, and writes them to GITHUB_OUTPUT where that
is set.  Where GitHub cannot be read nothing is left out.
"""
import argparse
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import night  # noqa: E402
import nightly_report  # noqa: E402

LEG = re.compile(r"^Test \((\S+)\) \[(\S+)\]$")
SHARD = re.compile(r"^C backend sweep \((\d+)/\d+\)$")


def sources(ask, repo, sha):
    """The runs of this commit that can hold answers, newest first."""
    push = ask(f"repos/{repo}/actions/workflows/ci.yml/runs?head_sha={sha}&event=push&status=completed")["workflow_runs"]
    try:
        nights = [r for r in night.nights(ask, repo) if r["head_sha"] == sha]
    except RuntimeError:
        nights = []     # there has been no nightly run yet
    ended = [r for r in push if r["conclusion"] in ("success", "failure")]
    return sorted(ended + nights, key=lambda r: r["created_at"], reverse=True)


def plan(ask, repo, sha, weekly):
    """(the groups to leave out, the runs that hold their answers, the test legs and the shards to run)."""
    kinds = {part: night.Jobs(night.workflow(part)) for part in set(night.GROUPS.values())}
    known, unanswered = {}, set()
    for run in sources(ask, repo, sha):
        for j in night.under(run, night.all_jobs(ask, repo, run)):
            if j["conclusion"] in ("success", "failure"):
                known.setdefault(j["name"], run["id"])
            elif j["conclusion"] != "skipped":
                unanswered.add(j["name"])
    kept, runs, legs, shards = [], set(), [], []
    for group, part in night.GROUPS.items():
        mine = lambda names: {n.partition(" / ")[2]: n for n in names if n.startswith(part + " / ")
                              and night.group_of(kinds, {"name": n})[0] == group}
        answered, silent = mine(known), mine(unanswered - set(known))
        wanted = {name for _, _, name, _, g in kinds[part].jobs if g == group}
        if wanted - {kinds[part].of(n)[0] for n in answered}:
            continue
        if weekly and any(g == group and not any(n.startswith(leg) for n in answered) for leg, g in night.SATURDAY.items()):
            continue
        if any(group != "ci" or not (LEG.match(n) or SHARD.match(n)) for n in silent):
            continue
        legs += [{"os": m[1], "shard": m[2]} for m in map(LEG.match, sorted(silent)) if m]
        shards += [int(m[1]) for m in map(SHARD.match, sorted(silent)) if m]
        kept.append(group)
        runs |= {known[n] for n in answered.values()}
    return kept, sorted(runs, reverse=True), legs, shards


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("sha")
    ap.add_argument("--weekly", action="store_true", help="Saturday's checks are asked too")
    ap.add_argument("--repeat", action="store_true", help="leave nothing out")
    o = ap.parse_args()
    kept, runs, legs, shards = [], [], [], []
    if not o.repeat:
        try:
            kept, runs, legs, shards = plan(nightly_report.ask, nightly_report.REPO, o.sha, o.weekly)
        except (RuntimeError, OSError, ValueError, KeyError, TypeError) as e:
            print(f"::warning::the runs of this commit cannot be read, so nothing is left out: {e}", file=sys.stderr)
    said = f"{' '.join(kept)}, from {' '.join(map(str, runs))}" if kept else ""
    out = {"kept": " ".join(kept), "legs": json.dumps(legs) if legs else "", "shards": json.dumps(shards) if shards else "",
           "said": said}
    text = "".join(f"{k}={v}\n" for k, v in out.items())
    print(text, end="")
    if os.environ.get("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as fh:
            fh.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
