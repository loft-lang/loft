# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The nightly run read by its parts (`.github/workflows/nightly.yml`).

Every check that runs at night is a part of one run, a workflow of its own that is called under its file's
name, so its jobs read `<file>.yml / <job>`.  Whoever wants to know how one of those workflows does on a
clock asks here instead of asking GitHub for the workflow's scheduled runs: a part comes back in the form
GitHub gives a run, with the jobs under the names they have in their own workflow.

A night does not repeat what its commit already had an answer of (`answers`, scripts/nightly_plan.py): the
name of its last job, `report (not repeated: …)`, says which groups of jobs it left out and which runs hold
their answers, and `whole` puts those jobs beside the ones that ran, each with the run it is `from`.

`ask` is the caller's own way to read GitHub: `ask("repos/…")` answers the parsed JSON.
"""
import datetime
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
# The jobs that ask about the commit alone, in the groups a night leaves out whole.  A job says itself which
# one it is in, by its `if:` (`Jobs`).  What can change while the commit stays has no group and runs every
# night: advisories, toolchains, the registry, the libraries, the games.
GROUPS = {"ci": "ci.yml", "link": "ci.yml", "sanitizers": "miri.yml", "sweeps": "miri.yml", "rest": "miri.yml"}
# What an ordinary night leaves to Saturday's (`ordinary` in miri.yml), by the group it is in.
SATURDAY = {"Miri hard-UB gate (macos-latest)": "sanitizers", "ASan UAF/OOB sweep (macos-latest)": "sanitizers",
            "ASan interpreter leak gate (macos-latest)": "sanitizers", "C backend poison sweep (": "sweeps"}
KEPT = re.compile(r"^report \(not repeated: ([a-z ]+), from ([\d ]+)\)$")


class Jobs:
    """The jobs of a workflow, each as (how closely a name fits it, what its name looks like, that name with
    its matrix values left out, is it `@nightly-class: unsound`, its group)."""

    def __init__(self, source):
        self.jobs = []
        for block in re.split(r"(?m)^(?=  [a-z][a-z0-9-]*:\n)", source.split("\njobs:\n", 1)[1]):
            name = re.search(r"(?m)^    name: (.+)$", block)
            if not name:
                continue
            parts = re.split(r"\$\{\{.*?\}\}", name[1].strip())
            when = re.search(r"(?m)^    if: (.+)$", block)
            when = when[1] if when else ""
            group = re.search(r"contains\(inputs\.kept, '(\w+)'\)", when)
            turn = re.search(r"inputs\.part \|\| '(\w+)'", when)
            self.jobs.append((sum(map(len, parts)), re.compile("^" + ".*".join(map(re.escape, parts)) + "$"),
                              "…".join(parts), bool(re.search(r"(?m)^    # @nightly-class: unsound\b", block)),
                              group[1] if group else turn[1] if turn and turn[1] != "rest" else ""))

    def of(self, name):
        """(the job's name with its matrix values left out, is it `unsound`, its group); of two that fit, the closer one."""
        fits = [j for j in self.jobs if j[1].match(name)]
        return max(fits, key=lambda j: j[0])[2:] if fits else ("", False, "")

    def not_green(self, ran):
        """The unsound gates that are red, and those that nobody ran: these proved nothing."""
        seen = {self.of(j["name"])[0] for j in ran}
        return ([j["name"] + (f" ({night_of(j['from'])})" if "from" in j else "") for j in red(ran) if self.of(j["name"])[1]]
                + [f"{name} (did not run)" for _, _, name, bad, _ in self.jobs if bad and name not in seen])


def red(jobs):
    return [j for j in jobs if j["conclusion"] in BAD]


def workflow(name):
    with open(os.path.join(ROOT, ".github", "workflows", name), encoding="utf-8") as fh:
        return fh.read()


def night_of(run):
    """The day a run speaks for.  GitHub starts a scheduled run up to half a day late: it is the evening before's."""
    when = datetime.datetime.fromisoformat(run["created_at"].replace("Z", "+00:00"))
    return f"{when - datetime.timedelta(hours=12 if run.get('event') == 'schedule' else 0):%Y-%m-%d}"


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
    return re.search(r"(?m)^name:\s*(.+?)\s*$", workflow(part))[1].strip("\"'")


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


def under(run, jobs):
    """The jobs of a run under the names a night gives them: a push run of `ci.yml` is that part alone."""
    return [{**j, "name": f"ci.yml / {j['name']}"} for j in jobs] if run["event"] == "push" else jobs


def group_of(kinds, job):
    """(the group of a job of a night, its own name)."""
    part, _, name = job["name"].partition(" / ")
    return (kinds[part].of(name)[2] if part in kinds else ""), name


def whole(ask, repo, run, jobs):
    """The jobs of a night with those of the runs it took answers from: the newest answer of each job that did
    not run again, as {…, "from": the run, "group": its group}."""
    said = next((m for m in (KEPT.match(j["name"]) for j in jobs) if m), None)
    if not said:
        return jobs
    kinds = {part: Jobs(workflow(part)) for part in set(GROUPS.values())}
    kept, seen, out = said[1].split(), {j["name"] for j in jobs if j["conclusion"] != "skipped"}, list(jobs)
    for number in said[2].split():
        other = ask(f"repos/{repo}/actions/runs/{number}")
        for j in under(other, all_jobs(ask, repo, other)):
            group = group_of(kinds, j)[0]
            if group in kept and j["name"] not in seen and j["conclusion"] in ("success", "failure"):
                seen.add(j["name"])
                out.append({**j, "from": other, "group": group})
    return out


def saturday(ask, repo, run, jobs):
    """The jobs that only Saturday's night runs, as the last one before this run answered them, or none where
    this night ran them itself.  Each has the run it is `from`."""
    mine = lambda js: [j for j in js if j["name"].startswith(tuple(f"miri.yml / {n}" for n in SATURDAY))
                       and j["conclusion"] != "skipped"]
    if mine(jobs):
        return []
    for other in nights(ask, repo):
        if other["created_at"] < run["created_at"]:
            found = mine(all_jobs(ask, repo, other))
            if found:
                return [{**j, "from": other, "group": "saturday"} for j in found]
    return []


def standing(ask, repo, run):
    """What a night leaves standing: its jobs, the answers it took over, and what Saturday's checks last said."""
    jobs = whole(ask, repo, run, all_jobs(ask, repo, run))
    return [*jobs, *saturday(ask, repo, run, jobs)]


def runs_of(ask, repo, *parts, pick=lambda job: True, count=20, jobs_of=None):
    """The finished nights in which these parts ran, newest first, each as a run of its own: `conclusion`,
    `jobs` (those `pick` takes), `created_at`, `event` and `html_url`.  The answers a night took over are its
    own here; `jobs_of=standing` adds Saturday's.  Read lazily: a night costs some requests."""
    jobs_of = jobs_of or (lambda ask, repo, run: whole(ask, repo, run, all_jobs(ask, repo, run)))
    for run in nights(ask, repo, count):
        found = by_part([j for j in jobs_of(ask, repo, run) if pick(j)])
        if all(p in found for p in parts):
            jobs = [j for p in parts for j in found[p]]
            yield {**run, "conclusion": conclusion(jobs), "jobs": jobs}
