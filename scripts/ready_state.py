#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""How the commit of `integration-ready` stands, and what beside it: green, red, or not tested.

    scripts/ready_state.py            # the newest run of each place, from GitHub, within a minute
    scripts/ready_state.py --all      # …the green and the older runs of main too

Its places: the pass on `integration`, the checks and the round of `integration-ready`, the open
pull requests, and every workflow of `main`.  For each it says the commit it ran on and

  red         a job that failed, with the first lines of its log that say why
  still       a job that runs or waits
  NOT TESTED  a job that was stopped, skipped or never started, one that is a placeholder, what a
              job itself says it left out, and a workflow that has not run on the commit

It decides nothing and holds nothing back.  `scripts/ready_overview.py` prints it first.
"""
import argparse
import concurrent.futures
import datetime
import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REPO = "loft-lang/loft"
RED = {"failure": "", "timed_out": "out of time", "startup_failure": "GitHub could not start it", "action_required": "waits for a person"}
UNTESTED = {"cancelled": "stopped", "skipped": "skipped", "stale": "stopped", "neutral": "no answer"}
# A line of a log that says what is wrong, for the tools whose reds are read here.
WRONG = re.compile(r"^(?:error(?:\[E\d+\])?: |FAIL\b|FAILED\b|DEFECT |\s*FAIL \[|TIMEOUT|.*: error: |.*panicked at |.* \.\.\. FAILED"
                   r"|AssertionError|Traceback|##\[error\](?!Process completed|The operation was canceled))")
SETUP = re.compile(r"^(Set up job|Complete job|Post )")
SHOWN = 3
# A workflow of main that ran longer ago is named in one line.
RECENT_DAYS = 3
LOGS = concurrent.futures.ThreadPoolExecutor(16)
WIDE = 190


def api(path, *more):
    p = subprocess.run(["gh", "api", f"repos/{REPO}/{path}", *more], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120)
    return p.stdout if p.returncode == 0 else None


def ask(path):
    text = api(path)
    return json.loads(text) if text else {}


def why(log, shown=SHOWN):
    """The first lines of a job's log that say why it is red: from the step that ended it."""
    lines = [re.sub(r"\x1b\[[0-9;]*m", "", re.sub(r"^\ufeff?\d{4}-\d\d-\d\dT[\d:.]+Z ?", "", l)).rstrip() for l in log.splitlines()]
    end = next((i for i, l in enumerate(lines) if re.match(r"##\[error\](Process completed|The operation was canceled|The job)", l)), len(lines))
    start = max((i for i in range(end) if lines[i].startswith("##[endgroup]")), default=-1)
    step = [l for l in lines[start + 1:end] if l.strip()]
    found = [l for l in step if WRONG.match(l)]
    seen = list(dict.fromkeys(found))[:shown] or step[-shown:] or ["its log says nothing"]
    return [l.removeprefix("##[error]").strip()[:WIDE] for l in seen]


def plain(name, workflow=""):
    """A job's name without a matrix GitHub never filled in; one that is nothing else is called by
    its key in the workflow file."""
    m = re.fullmatch(r"(?:\$\{\{ *)?(matrix\.\w+)(?: *\}\})?", name)
    if m:
        try:
            with open(os.path.join(ROOT, workflow), encoding="utf-8") as f:
                text = f.read()
        except OSError:
            return name
        keys = re.findall(r"^  ([\w-]+):\n(?:    #.*\n)*    name: \$\{\{ *" + re.escape(m[1]) + r" *\}\}$", text, re.M)
        return " or ".join(keys) or name
    return re.split(r"[ ,(\[]*(?:\$\{\{|matrix\.)", name)[0] or name


def is_placeholder(job):
    """A green job that only prints a line."""
    steps = [s["name"] for s in job.get("steps") or [] if not SETUP.match(s["name"])]
    return job["conclusion"] == "success" and bool(steps) and all(s.startswith("Run echo ") for s in steps)


def sorted_jobs(jobs, workflow=""):
    """(green count, red jobs, names still going, [(name, why not tested)])."""
    ran = [j["name"] for j in jobs if j["conclusion"] not in UNTESTED]
    green, red, going, untested = 0, [], [], []
    for j in jobs:
        how = j["conclusion"]
        if j["status"] != "completed":
            going.append(plain(j["name"], workflow))
        elif how in RED:
            red.append(j)
        elif how in UNTESTED:
            # `Test (os)` skipped beside `Test (os) [part]`, which ran, is one job by two names.
            if not any(r != j["name"] and r.startswith(j["name"] + " ") for r in ran):
                untested.append((plain(j["name"], workflow), UNTESTED[how]))
        elif is_placeholder(j):
            untested.append((plain(j["name"]), "a placeholder"))
        else:
            green += 1
    return green, red, going, untested


def said_untested(run):
    """What the jobs of a run say they left out (annotations titled NOT TESTED)."""
    listed = ask(f"check-suites/{run['check_suite_id']}/check-runs?per_page=100").get("check_runs") or []
    said = []
    for c in listed:
        if c["output"]["annotations_count"]:
            said += [a["message"] for a in ask(f"check-runs/{c['id']}/annotations?per_page=50") or [] if a["title"] == "NOT TESTED"]
    return said


def report(place, run, commit=None):
    """(state, lines) of one run.  `commit` is the one that is asked about."""
    shown = 1 if place.startswith("main ") else SHOWN
    jobs = []
    for page in range(1, 6):
        got = ask(f"actions/runs/{run['id']}/jobs?per_page=100&page={page}").get("jobs") or []
        jobs += got
        if len(got) < 100:
            break
    green, red, going, untested = sorted_jobs(jobs, run["path"])
    state = "RED" if red or run["conclusion"] in RED else "going" if run["status"] != "completed" else \
        "NOT TESTED" if run["conclusion"] in UNTESTED or not green else "green"
    count = ", ".join(f"{n} {what}" for n, what in ((green, "green"), (len(red), "red"), (len(going), "still going"), (len(untested), "not tested")) if n)
    lines = [f"{state:<11}{place}  on {run['head_sha'][:10]} ({run['created_at'][5:16].replace('T', ' ')})  {count or 'no job ran'}  {run['html_url']}"]
    if commit and run["head_sha"] != commit:
        lines.insert(0, f"NOT TESTED {place}: has not run on {commit[:10]}; its last run:")
    alike = {}   # the jobs that say the same, but for a number
    logs = LOGS.map(lambda j: api(f"actions/jobs/{j['id']}/logs"), red)
    for j, log in zip(red, logs):
        kind = RED[j["conclusion"]]
        if run["conclusion"] == "success":
            kind = ", ".join(filter(None, (kind, "only reports")))
        said = why(log, shown) if log else ["its log cannot be read"]
        alike.setdefault((kind, re.sub(r"\d+", "0", "\n".join(said))), (said, []))[1].append(j["name"])
    for (kind, _), (said, names) in alike.items():
        lines.append(f"  red         {'; '.join(names)}" + (f" ({kind})" if kind else ""))
        lines += [f"                {l}" for l in said]
    if going:
        lines.append(f"  still       {'; '.join(going)}")
    by = {}
    for name, how in untested:
        by.setdefault(how, []).append(name)
    lines += [f"  NOT TESTED  {'; '.join(dict.fromkeys(names))} ({how})" for how, names in by.items()]
    lines += [f"  NOT TESTED  {text}" for text in said_untested(run)]
    return state, lines


def places():
    """(the commit integration-ready stands on, [(place, its run or None, the commit asked about)])"""
    asked = ["commits/integration-ready", "actions/workflows/tools-build.yml/runs?branch=integration&per_page=1",
             "actions/workflows/ready-checks.yml/runs?per_page=1", "actions/workflows/ready-round.yml/runs?per_page=1",
             "actions/runs?branch=main&event=push&per_page=60", "actions/runs?branch=main&event=schedule&per_page=100"]
    with concurrent.futures.ThreadPoolExecutor(6) as pool:
        head, tools, checks, round_, *of_main = pool.map(ask, asked)
    ready = head.get("sha")
    newest = lambda got: next(iter(got.get("workflow_runs") or []), None)
    found = [("the pass on integration", newest(tools), None), ("ready-checks", newest(checks), ready), ("ready-round", newest(round_), ready)]
    for pr in ask("pulls?state=open&per_page=20") or []:
        sha = pr["head"]["sha"]
        runs = ask(f"actions/runs?head_sha={sha}&event=pull_request&per_page=100").get("workflow_runs") or []
        first = {}
        for r in runs:
            first.setdefault(r["path"], r)
        found += [(f"#{pr['number']} {r['name']}", r, sha) for r in first.values()] or [(f"#{pr['number']} its checks", None, sha)]
    first = {}
    for r in sorted((r for got in of_main for r in got.get("workflow_runs") or []), key=lambda r: r["created_at"], reverse=True):
        first.setdefault(r["path"], r)
    return ready, found + [(f"main {r['name']}", r, None) for r in first.values()]


def is_old(place, run):
    made = datetime.datetime.fromisoformat(run["created_at"].replace("Z", "+00:00")) if run else None
    return bool(run) and place.startswith("main ") and datetime.datetime.now(datetime.timezone.utc) - made > datetime.timedelta(days=RECENT_DAYS)


def state(everything=False):
    ready, found = places()
    if not ready:
        sys.exit("GitHub does not answer: how integration-ready stands is not known (is `gh` logged in?)")
    print(f"STATE  integration-ready is {ready[:10]}")
    old = [] if everything else [f for f in found if is_old(f[0], f[1])]
    found = [f for f in found if f not in old]
    with concurrent.futures.ThreadPoolExecutor(12) as pool:
        got = list(pool.map(lambda f: report(*f) if f[1] else ("NOT TESTED", [f"NOT TESTED {f[0]}: has not run" + (f" on {f[2][:10]}" if f[2] else "")]), found))
    quiet = []
    for (place, _, _), (how, lines) in zip(found, got):
        if how == "green" and not everything and place.startswith("main "):
            quiet.append(place.removeprefix("main "))
        else:
            print("\n".join(lines))
    if quiet:
        print(f"green      main, {len(quiet)} other workflow(s): {', '.join(quiet)}")
    if old:
        print("older      main: " + ", ".join(f"{place.removeprefix('main ')} {r['created_at'][5:10]} {r['conclusion'] or r['status']}" for place, r, _ in old))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--all", action="store_true", help="every workflow of main, the green and the older ones too")
    state(ap.parse_args().all)


if __name__ == "__main__":
    main()
