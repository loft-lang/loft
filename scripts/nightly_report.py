#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The one result of the nightly run: every part with its red jobs, loft's own apart from the rest.

    scripts/nightly_report.py RUN_ID        # the last job of nightly.yml; by hand it only prints

A red job of loft's own makes the result red.  A library, a package or a game that is red is listed
and does not (`night.OUTSIDE`).  What the night did not repeat, because its commit had an answer already,
stands apart with that answer and its day; a red one there is the commit's still, and makes the result red.
On an ordinary night Saturday's checks stand there with what they last said, which is no part of the
result: it is another commit's.  Where a job that says `@nightly-class: unsound` in miri.yml is red
on `main`, the issue `nightly-failure` says so; it closes when all of them are green.

In the run itself (ON_MAIN=true) it writes that issue, and the page of the run where GITHUB_STEP_SUMMARY
names it.  Exit: 0 green · 1 red.
"""
import argparse
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ci_failure_digest as digest  # noqa: E402 — `gh` with its retries
import night  # noqa: E402

REPO = os.environ.get("GH_REPO", "loft-lang/loft")
LABEL = "nightly-failure"


def ask(path):
    return json.loads(digest.gh("api", path))


def named(found):
    return "; ".join(f"[{digest.defuse(j['name'])}]({j['html_url']}) {j['conclusion']}" for j in found)


def report(run, jobs, asked, last_saturday=()):
    """(the page, loft's red jobs as (part, job)).  `asked` are the parts this night was to run."""
    parts = night.by_part(jobs)
    lines, bad, kept = [], [], []
    for part in asked:
        mine = part not in night.OUTSIDE
        here = parts.get(part, [])
        ran = [j for j in here if "from" not in j]
        if mine:
            bad += [(part, j) for j in night.red(here)]
            if not here:
                bad.append((part, {"name": "nothing of it ran", "conclusion": "skipped", "html_url": run["html_url"]}))
        for group, day in sorted({(j["group"], night.night_of(j["from"])) for j in here if "from" in j}):
            old = [j for j in here if "from" in j and (j["group"], night.night_of(j["from"])) == (group, day)]
            what = f"`{part}`" + ("" if group == "ci" else f", {group}")
            red = night.red(old)
            kept.append(f"| {what} | not repeated, same commit as {day} | {len(red)} of {len(old)} | {named(red)} |")
        if ran or not here:
            red = night.red(ran)
            mark = "✅" if ran and not red else "❌" if mine else "⚠️"
            lines.append((mine, f"| `{part}` | {mark} {len(ran) - len(red)} of {len(ran)} | {named(red)} |"))
    head = "| part | green jobs | red |\n|---|---|---|\n"
    page = f"# Nightly: {'red' if bad else 'green'}\n\n{head}" + "\n".join(l for m, l in lines if m)
    if last_saturday:
        old = [{**j, "name": j["name"].partition(" / ")[2]} for j in last_saturday]
        red, of = night.red(old), old[0]["from"]
        kept.append(f"| `miri.yml`, Saturday's | last asked on {night.night_of(of)}, of `{of['head_sha'][:10]}` "
                    f"| {len(red)} of {len(old)} | {named(red)} |")
    if kept:
        page += "\n\n## Not run tonight\n\n| part | why | red then | which |\n|---|---|---|---|\n" + "\n".join(kept)
    page += f"\n\n## Libraries, packages and games\n\nTold here, and no part of the result.\n\n{head}"
    page += "\n".join(l for m, l in lines if not m)
    return page + "\n", bad


def tell(bad, url):
    """Open, extend or close the one issue on an unsound language."""
    digest.gh("label", "create", LABEL, "--color", "b60205", "--description",
              "Auto-filed nightly UB/sanitizer gate failure", "--force", check=False)
    known = json.loads(digest.gh("issue", "list", "--state", "open", "--label", LABEL, "--json", "number"))
    if not bad:
        for i in known[:1]:
            digest.gh("issue", "close", str(i["number"]), "--reason", "completed", "--comment",
                      f"The gates are green again: {url}")
        return
    body = ("These gates of the nightly run are not green: **" + ", ".join(bad) + f"**\n\nRun: {url}\n\n"
            "A gate that did not run counts too: it proved nothing.  This issue is extended while they stay red "
            "and closes when all are green.")
    if known:
        digest.gh("issue", "comment", str(known[0]["number"]), "--body", body)
    else:
        digest.gh("issue", "create", "--title", "Nightly UB/sanitizer gate failure", "--label", LABEL, "--body", body)


def parts_asked(source, weekly):
    """The parts nightly.yml names, those of the weekly night only where it is one."""
    found = []
    for block in re.split(r"(?m)^(?=  [a-z][a-z0-9-]*:\n)", source.split("\njobs:\n", 1)[1]):
        name = re.search(r"(?m)^    uses: \./\.github/workflows/(\S+)$", block)
        if name and name[1] not in found and (weekly or "outputs.weekly == 'true'" not in block):
            found.append(name[1])
    return found


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("run", help="the id of the nightly run")
    o = ap.parse_args()
    run = ask(f"repos/{REPO}/actions/runs/{o.run}")
    jobs = night.whole(ask, REPO, run, night.all_jobs(ask, REPO, run))
    weekly = os.environ.get("WEEKLY")
    if weekly is None:
        weekly = str("switch-ab.yml" in night.by_part(jobs)).lower()
    before = night.saturday(ask, REPO, run, jobs)
    page, bad = report(run, jobs, parts_asked(night.workflow(night.WORKFLOW), weekly == "true"), before)
    print(page)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as fh:
            fh.write(page)
    if os.environ.get("ON_MAIN") == "true":
        gates = night.by_part([*jobs, *before]).get("miri.yml", [])
        tell(night.Jobs(night.workflow("miri.yml")).not_green(gates), run["html_url"])
    for part, j in bad:
        print(f"::error title={part}::{j['name']}: {j['conclusion']} — {j['html_url']}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
