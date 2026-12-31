# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The nightly run read by its parts (`.github/workflows/nightly.yml`).

Every check that runs at night is a part of one run, a workflow of its own that is called under its file's
name, so its jobs read `<file>.yml / <job>`.  Whoever wants to know how one of those workflows does on a
clock asks here instead of asking GitHub for the workflow's scheduled runs: a part comes back in the form
GitHub gives a run, with the jobs under the names they have in their own workflow.

`ask` is the caller's own way to read GitHub: `ask("repos/…")` answers the parsed JSON.
"""
import os
import re

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WORKFLOW, NAME = "nightly.yml", "Nightly"
# The libraries' and the games' own state: a red there is told, and is not loft's.
OUTSIDE = ("registry-validation.yml", "revalidate-libs.yml", "consumer-main-health.yml", "lib-main-health.yml",
           "lib-branch-report.yml")
# What the release gate runs, as far as the weekly night runs it.
GATE = ("ci.yml", "miri.yml", "revalidate-libs.yml", "browser-threads.yml", "repro-build.yml", "switch-ab.yml",
        "consumer-main-health.yml")
BAD = ("failure", "timed_out", "cancelled", "startup_failure")


def by_part(jobs):
    """{workflow file: its jobs that ran, by their own names}.  A workflow that is called in several turns
    shows the jobs of the other turns as skipped, so a skipped job says nothing here."""
    parts = {}
    for j in jobs:
        part, sep, name = j["name"].partition(" / ")
        if sep and part.endswith(".yml") and j["conclusion"] != "skipped":
            parts.setdefault(part, []).append({**j, "name": name})
    return parts


def workflow_name(part):
    """What the workflow of a part calls itself, as its other runs are named."""
    with open(os.path.join(ROOT, ".github", "workflows", part), encoding="utf-8") as fh:
        return re.search(r"(?m)^name:\s*(.+?)\s*$", fh.read())[1].strip("\"'")


def conclusion(jobs):
    """One word for these jobs.  A job a run was told to go on after still says itself that it failed."""
    said = {j["conclusion"] for j in jobs}
    if None in said:
        return None
    return "success" if not said & set(BAD) else "cancelled" if said & set(BAD) == {"cancelled"} else "failure"


def all_jobs(ask, repo, run):
    jobs, page = [], 1
    while True:
        got = ask(f"repos/{repo}/actions/runs/{run['id']}/jobs?per_page=100&page={page}")["jobs"]
        jobs += got
        if len(got) < 100:
            return jobs
        page += 1


def nights(ask, repo, count=20):
    """The finished nightly runs on `main`, newest first."""
    got = ask(f"repos/{repo}/actions/workflows/{WORKFLOW}/runs?branch=main&status=completed&per_page={count}")
    return got["workflow_runs"]


def runs_of(ask, repo, *parts, pick=lambda job: True, count=20):
    """The finished nights in which these parts ran, newest first, each as a run of its own: `conclusion`,
    `jobs` (those `pick` takes), `created_at`, `event` and `html_url`.  Read lazily: a night costs some requests."""
    for run in nights(ask, repo, count):
        found = by_part([j for j in all_jobs(ask, repo, run) if pick(j)])
        if all(p in found for p in parts):
            jobs = [j for p in parts for j in found[p]]
            yield {**run, "conclusion": conclusion(jobs), "jobs": jobs}
