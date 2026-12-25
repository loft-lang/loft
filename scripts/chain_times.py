#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Keep what a run of the integration workflows cost, per commit, longer than an artifact lives.

    scripts/chain_times.py keep --run ID [--kind round|checks] [--attempt N] [--tables DIR] [--dry-run --out DIR]

`keep` is the last job of `.github/workflows/tools-build.yml`, as `checks` of `ready-checks.yml`
and as `round` of `ready-round.yml`.  It uploads one archive, `pass-<commit>-<run>-<attempt>.tar.gz`, to the pre-release `timings-<year>-<month>` of the loft
repository, which holds nothing but these tables and which it makes when the month is new.  A
release holds at most 1000 files, so each month has its own.  In the archive:

    run.json       the run, its commit and the commit's subject
    jobs.tsv       a line per job and per step of it: seconds waited for a machine, seconds run
    tables/        the tables the jobs measured themselves, as they wrote them: each program's steps
                   (`lil_check.py --timings-tsv`), each suite cell (junit), each file of a tool's
                   build (`scripts/unit_times.py` reads it), each program of `emit_compare.py`, and
                   `machine.txt`, the processor each was measured on

Nothing is measured here and nothing is run again.  A job that wrote no table is absent from
`tables/`; what `jobs.tsv` says of it still stands.
"""
import argparse
import datetime
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

REPO = "loft-lang/loft"
JOB_COLS = ["job", "nr", "step", "result", "waited_s", "wall_s", "started", "machine"]
# What is a table; the rest of an artifact (a program's difference in C, a report) is not kept.
TABLES = re.compile(r"\.(tsv|xml)$|^machine\.txt$")


def gh(*args):
    p = subprocess.run(["gh", *args], capture_output=True, text=True, timeout=300)
    if p.returncode:
        sys.exit(f"gh {' '.join(args[:3])}: {p.stderr.strip()}")
    return p.stdout


def when(stamp):
    return datetime.datetime.fromisoformat(stamp.replace("Z", "+00:00")) if stamp else None


def seconds(a, b):
    """From `a` to `b`, or nothing where one of them did not come."""
    a, b = when(a), when(b)
    return "" if a is None or b is None else max(0, round((b - a).total_seconds()))


def job_rows(jobs):
    """A line per job (step 0) and per step.  A job that did not end is left out: the one that
    asks, and any that is skipped has no times."""
    for j in sorted(jobs, key=lambda j: (j["started_at"] or "", j["name"])):
        if j["status"] != "completed" or j["conclusion"] == "skipped":
            continue
        yield [j["name"], 0, "", j["conclusion"], seconds(j["created_at"], j["started_at"]),
               seconds(j["started_at"], j["completed_at"]), j["started_at"], " ".join(j.get("labels") or [])]
        for s in j.get("steps") or []:
            if s["conclusion"] != "skipped":
                yield [j["name"], s["number"], s["name"], s["conclusion"], "",
                       seconds(s["started_at"], s["completed_at"]), s["started_at"], ""]


def gather(run_id, attempt, tables, top):
    """Write the archive's files below `top`: the run."""
    run = json.loads(gh("api", f"repos/{REPO}/actions/runs/{run_id}"))
    attempt = attempt or run["run_attempt"]
    jobs = [json.loads(line) for line in gh("api", "--paginate", "-q", ".jobs[]", f"repos/{REPO}/actions/runs/{run_id}"
                                            f"/attempts/{attempt}/jobs?per_page=100").splitlines()]
    about = {"run": run["id"], "attempt": attempt, "workflow": run["path"], "branch": run["head_branch"],
             "commit": run["head_sha"], "subject": (run.get("head_commit") or {}).get("message", "").split("\n")[0],
             "created": run["created_at"]}
    with open(os.path.join(top, "run.json"), "w", encoding="utf-8") as f:
        json.dump(about, f, indent=1)
    with open(os.path.join(top, "jobs.tsv"), "w", encoding="utf-8") as f:
        f.write("\t".join(JOB_COLS) + "\n")
        for row in job_rows(jobs):
            f.write("\t".join(re.sub(r"\s+", " ", str(c)) for c in row) + "\n")
    for d, _, names in os.walk(tables or ""):
        for n in names:
            if TABLES.search(n):
                to = os.path.join(top, "tables", os.path.relpath(d, tables), n)
                os.makedirs(os.path.dirname(to), exist_ok=True)
                shutil.copyfile(os.path.join(d, n), to)
    return about


def month_of(about):
    return f"timings-{about['created'][:7]}"


def upload(about, packed):
    tag = month_of(about)
    there = subprocess.run(["gh", "release", "view", tag, "-R", REPO, "--json", "tagName"], capture_output=True, text=True)
    if there.returncode:
        if "not found" not in there.stderr:
            sys.exit(f"gh release view {tag}: {there.stderr.strip()}")
        gh("release", "create", tag, "-R", REPO, "--prerelease", "--latest=false", "--title", f"Times of {tag[8:]}",
           "--notes", "What the integration workflows cost, a file per run (scripts/chain_times.py). No release of loft.")
    gh("release", "upload", tag, packed, "-R", REPO, "--clobber")


def keep(o):
    with tempfile.TemporaryDirectory() as tmp:
        top = os.path.join(tmp, "kept")
        os.makedirs(top)
        about = gather(o.run, o.attempt, o.tables, top)
        name = f"{o.kind}-{about['commit'][:10]}-{about['run']}-{about['attempt']}.tar.gz"
        packed = os.path.join(o.out or tmp, name)
        with tarfile.open(packed, "w:gz", compresslevel=9) as tar:
            for n in sorted(os.listdir(top)):
                tar.add(os.path.join(top, n), n)
        held = 0
        for d, _, names in sorted(os.walk(os.path.join(top, "tables"))):
            if names:
                held += len(names)
                print(f"  {os.path.relpath(d, top)}: {', '.join(sorted(names))}")
        if not o.dry_run:
            upload(about, packed)
        print(f"{name}: {held} tables, {os.path.getsize(packed) >> 10} KB, "
              + (f"not uploaded ({packed})" if o.dry_run else f"kept in {month_of(about)}"))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("what", choices=("keep",))
    ap.add_argument("--run", type=int, required=True)
    ap.add_argument("--attempt", type=int)
    ap.add_argument("--kind", choices=("pass", "checks", "round"), default="pass")
    ap.add_argument("--tables", metavar="DIR", help="the artifacts with the jobs' own tables")
    ap.add_argument("--dry-run", action="store_true", help="write the archive to --out and upload nothing")
    ap.add_argument("--out", metavar="DIR")
    o = ap.parse_args()
    if o.dry_run and not o.out:
        ap.error("--dry-run needs --out DIR")
    keep(o)


if __name__ == "__main__":
    main()
