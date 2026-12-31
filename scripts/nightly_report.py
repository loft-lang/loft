#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The one result of the nightly run: every part with its red jobs, loft's own apart from the rest.

    scripts/nightly_report.py RUN_ID        # the last job of nightly.yml; by hand it only prints

A red job of loft's own makes the result red.  A library, a package or a game that is red is listed
and does not (`night.OUTSIDE`).  Where a job that says `@nightly-class: unsound` in miri.yml is red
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


class Gates:
    """The jobs of miri.yml, each by what its name looks like (a matrix value is any text) and its class."""

    def __init__(self, source):
        self.jobs = []
        for block in re.split(r"(?m)^(?=  [a-z][a-z0-9-]*:\n)", source.split("\njobs:\n", 1)[1]):
            name = re.search(r"(?m)^    name: (.+)$", block)
            if name:
                parts = re.split(r"\$\{\{.*?\}\}", name[1].strip())
                self.jobs.append((sum(map(len, parts)), re.compile("^" + ".*".join(map(re.escape, parts)) + "$"),
                                  "…".join(parts), bool(re.search(r"(?m)^    # @nightly-class: unsound\b", block))))

    def of(self, name):
        """(the job's name with its matrix values left out, is it `unsound`); of two that fit, the closer one."""
        fits = [j for j in self.jobs if j[1].match(name)]
        return max(fits, key=lambda j: j[0])[2:] if fits else ("", False)

    def not_green(self, ran):
        """The unsound gates that are red, and those that did not run: these proved nothing."""
        seen = {self.of(j["name"])[0] for j in ran}
        return ([j["name"] for j in red(ran) if self.of(j["name"])[1]]
                + [f"{name} (did not run)" for _, _, name, bad in self.jobs if bad and name not in seen])


def red(jobs):
    return [j for j in jobs if j["conclusion"] in night.BAD]


def report(run, jobs, asked):
    """(the page, loft's red jobs as (part, job)).  `asked` are the parts this night was to run."""
    parts = night.by_part(jobs)
    lines, bad = [], []
    for part in asked:
        ran = parts.get(part, [])
        mine = part not in night.OUTSIDE
        found = red(ran)
        if mine:
            bad += [(part, j) for j in found]
            if not ran:
                bad.append((part, {"name": "nothing of it ran", "conclusion": "skipped", "html_url": run["html_url"]}))
        said = "; ".join(f"[{digest.defuse(j['name'])}]({j['html_url']}) {j['conclusion']}" for j in found)
        mark = "✅" if ran and not found else "❌" if mine else "⚠️"
        lines.append((mine, f"| `{part}` | {mark} {len(ran) - len(found)} of {len(ran)} | {said} |"))
    head = "| part | green jobs | red |\n|---|---|---|\n"
    page = f"# Nightly: {'red' if bad else 'green'}\n\n{head}" + "\n".join(l for m, l in lines if m)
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


def workflow(name):
    with open(os.path.join(night.ROOT, ".github", "workflows", name), encoding="utf-8") as fh:
        return fh.read()


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("run", help="the id of the nightly run")
    o = ap.parse_args()
    run = ask(f"repos/{REPO}/actions/runs/{o.run}")
    jobs = night.all_jobs(ask, REPO, run)
    weekly = os.environ.get("WEEKLY")
    if weekly is None:
        weekly = str("switch-ab.yml" in night.by_part(jobs)).lower()
    page, bad = report(run, jobs, parts_asked(workflow(night.WORKFLOW), weekly == "true"))
    print(page)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as fh:
            fh.write(page)
    if os.environ.get("ON_MAIN") == "true":
        tell(Gates(workflow("miri.yml")).not_green(night.by_part(jobs).get("miri.yml", [])), run["html_url"])
    for part, j in bad:
        print(f"::error title={part}::{j['name']}: {j['conclusion']} — {j['html_url']}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
