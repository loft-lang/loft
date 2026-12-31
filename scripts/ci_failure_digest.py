#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Keep ONE issue that lists every red CI step, with what failed and where to look.

A required check blocks the merge, so it is fixed before anything lands.  An advisory
one does not: it goes red on a PR, the PR merges, and the finding lives on only if
someone read the log.  That reading is what this script does, once per finished run:

  * which jobs FAILED and are advisory — on a PR, every job the PR's own check list
    does not mark required (asked live, never a copied list); on the default branch,
    every job, because nothing there is gated after the fact;
  * what each one says — a panic's location and message, the corpus runner's failing
    `.loft` file and function, nextest's failing tests, a rustc error, the valgrind
    sweep's red rows — cut from the job's log (`digest`, a pure function of the text);
  * where to look — the commit that last changed each named test file or source line;
  * whether it is NEW — the same job's conclusion on the default branch's last run.

All of it goes to one `[ci] Red steps` issue (label `ci-advisory`), grouped by where the
step is red — the default branch, or each open PR — and by workflow.  The issue body
carries its own state as JSON, so each run rewrites exactly its own origin and workflow:
a step that is green again leaves, a merged or closed PR's steps leave with it, and the
issue closes itself when nothing is left and reopens when something is.  One issue per
red step clogged the issue list with findings a merge had already settled.  A job that did
NOT RUN — no machine took it, or it was stopped at its time limit — is a row as well, marked
`not finished`: GitHub calls both `cancelled`, which reads as no failure, and nothing was
tested to its end.  A failure of
the RUNNER, not of loft (a download timeout, a lost runner, a full disk), is a row too,
marked `runner`, and a run whose failures were all of that kind is retried once.

    ci_failure_digest.py dry-run RUN_ID   # print what `file` would do; writes nothing
    ci_failure_digest.py file RUN_ID      # what advisory-failures.yml runs
    ci_failure_digest.py selftest         # the extractor against tests/fixtures/ci_logs

Log text is written by whatever the run executed, a fork's PR included, so it is DATA:
it only ever reaches an issue inside a code fence longer than any backtick run in it,
with `@` mentions defused, and it is never passed to a shell.
"""

from __future__ import annotations  # the `X | None` annotations on Python 3.9

import hashlib
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import night  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "tests" / "fixtures" / "ci_logs"
EXCERPT_LIMIT = 12000
BODY_LIMIT = 60000
LABELS = {
    "ci-advisory": ("5319e7", "Auto-maintained: the one issue that lists every red CI step (advisory-failures.yml)"),
}
# Jobs that REPORT on the others and fail only because they did; filing them repeats
# the failure they report.
META_JOB = re.compile(r"→ tracked issue|Daily status|Nightly health|^notify$", re.I)
# A run of which ONE leg is read: its other legs are workflows that report their own runs, and a
# step is reported once.  The workflow's name → (what the leg's jobs begin with, the workflow the
# rows belong to).
ONE_LEG = {"Release gate": ("switch-ab.yml / ", "switch-ab")}
# The parts of the nightly run whose reds stand elsewhere: the libraries' and packages' own state.
NOT_HERE = {p for p in night.OUTSIDE if p != "consumer-main-health.yml"}

# ── the extractor: a pure function of the log text ─────────────────────────────

STAMP = re.compile(r"^\d{4}-\d\d-\d\dT[\d:.]+Z ?")
ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
INFRA = [
    re.compile(p, re.I)
    for p in (
        r"client error \(SendRequest\)",
        r"error: .*(could not|failed to) download",
        r"The runner has received a shutdown signal",
        r"lost communication with the server",
        r"The hosted runner encountered an error",
        r"No space left on device",
        r"API rate limit exceeded",
        r"Unable to (resolve|download) action",
        r"(ECONNRESET|ETIMEDOUT|EAI_AGAIN).*(github|crates\.io|rustup|npmjs)",
    )
]
PANIC = re.compile(r"thread '([^']+)' \(\d+\) panicked at ([^\s:]+):(\d+):\d+:")
CUSTOM = re.compile(r'Error: Custom \{ kind: \w+, error: "(.*)" \}')
NEXTEST_FAIL = re.compile(r"^\s*FAIL \[\s*[\d.]+s\] (?:\([\d/ ]+\) )?(\S+) (\S+)")
CARGO_FAIL = re.compile(r"^\s*test (\S+) \.\.\. FAILED")
RUSTC = re.compile(r"^error(\[E\d+\])?: (.+)")
RUSTC_AT = re.compile(r"^\s*--> ([^\s:]+):(\d+):\d+")
VG_RED = re.compile(r"RED — the offending runs")
RUNNER_PATH = re.compile(r"/home/runner/work/[^/]+/[^/]+/")
LOFT_FILE = re.compile(r"\b(tests/(?:scripts|docs|comparisons)/[\w.\-]+\.loft)\b")
RS_AT = re.compile(r"\b((?:src|tests)/[\w/\-]+\.rs):(\d+)")


def clean(text: str) -> list[str]:
    return [ANSI.sub("", STAMP.sub("", ln)).rstrip("\r") for ln in text.splitlines()]


def digest(text: str) -> dict:
    """What a job's log says went wrong: `kind`, one-line `headline`, the failing
    `tests`, the `files` and `locations` it names, and an `excerpt` to read."""
    lines = clean(text)
    out = {"kind": "unknown", "headline": "", "tests": [], "files": [], "locations": [], "excerpt": ""}
    for ln in lines:
        if any(p.search(ln) for p in INFRA):
            out["kind"] = "infra"
            out["headline"] = ln.strip()[:200]
            out["excerpt"] = window(lines, lines.index(ln), 6, 20)
            return out
    tests = []
    for ln in lines:
        m = NEXTEST_FAIL.match(ln)
        if m and m.group(2) not in tests:
            tests.append(m.group(2))
        m = CARGO_FAIL.match(ln)
        if m and m.group(1) not in tests:
            tests.append(m.group(1))
    out["tests"] = tests
    at = None
    for i, ln in enumerate(lines):
        m = CUSTOM.search(ln)
        if m:
            out["kind"], out["headline"], at = "corpus", m.group(1), i
            break
    if at is None:
        for i, ln in enumerate(lines):
            m = PANIC.search(ln)
            if m:
                msg = next((x.strip() for x in lines[i + 1:i + 4] if x.strip()), "")
                out["kind"] = "panic"
                out["headline"] = f"panicked at {m.group(2)}:{m.group(3)}: {msg}"
                at = i
                break
    if at is None:
        for i, ln in enumerate(lines):
            m = RUSTC.match(ln.strip())
            if m and "aborting due to" not in ln:
                where = next((RUSTC_AT.match(x) for x in lines[i + 1:i + 4] if RUSTC_AT.match(x)), None)
                loc = f" at {where.group(1)}:{where.group(2)}" if where else ""
                out["kind"], out["headline"], at = "compile", f"error{m.group(1) or ''}: {m.group(2)}{loc}", i
                break
    if at is None:
        for i, ln in enumerate(lines):
            if VG_RED.search(ln):
                rows = [x.split("\t") for x in lines[i + 1:] if x.count("\t") >= 4]
                names = [RUNNER_PATH.sub("", r[1]) for r in rows][:3]
                summary = next((x.strip() for x in lines[max(0, i - 3):i] if "invalid accesses:" in x), "")
                out["kind"] = "sweep"
                out["headline"] = (summary or f"{len(rows)} red run(s)") + \
                    f"; first: {names[0]}" if names else ""
                out["files"] = [n.split("::")[0] for n in names if n.startswith("tests/")]
                at = i
                break
    if at is None and tests:
        out["kind"], out["headline"] = "test", "failed: " + ", ".join(tests[:3])
    if at is None:
        errs = [i for i, ln in enumerate(lines) if "##[error]" in ln]
        at = errs[0] if errs else max(len(lines) - 1, 0)
        if not out["headline"]:
            out["headline"] = (lines[at].replace("##[error]", "").strip() if lines else "") or "the job failed"
    # A panic under a corpus failure is where the fault is; the runner's line names the file.
    panics = [i for i, ln in enumerate(lines) if PANIC.search(ln)]
    # Named files come from the headline and from lines that REPORT a failure — the corpus
    # runner prints every file it runs, and those are not where to look.
    failing = "\n".join([out["headline"]] + [ln for ln in lines if FAILURE_LINE.search(ln)])
    out["files"] += [f for f in dict.fromkeys(LOFT_FILE.findall(failing)) if f not in out["files"]]
    spots = out["headline"] + "\n" + "\n".join(lines[i] for i in panics)
    out["locations"] = [f"{f}:{n}" for f, n in dict.fromkeys(RS_AT.findall(spots))]
    if not out["excerpt"]:
        if panics:
            parts = [panic_block(lines, i) for i in panics[:2]]
            if out["kind"] == "corpus":
                parts.append(lines[at])
            out["excerpt"] = "\n\n".join(parts)[:EXCERPT_LIMIT]
        else:
            out["excerpt"] = stdout_block(lines) or window(lines, at, 20, 60)
    return out


# A line that REPORTS a failure — not one that mentions one: the corpus runner echoes every
# expected error (`expected @EXPECT_ERROR matched: Error: …`) and every file it runs.
FAILURE_LINE = re.compile(r"^\s*FAIL\b|\.\.\. FAILED|panicked at|^Error: Custom|leaked at|stores? not freed|"
                          r"USE AFTER FREE|assertion failed")
FRAME = re.compile(r"^\s+\d+: (.+)")


def panic_block(lines: list[str], at: int) -> str:
    """A panic, its message, and the backtrace frames that are loft's own."""
    out = [lines[at]]
    for x in lines[at + 1:at + 120]:
        m = FRAME.match(x)
        if m:
            if "loft" in m.group(1) or "wrap::" in m.group(1):
                out.append(x)
        elif x.strip().startswith("at ") or x.strip() == "stack backtrace:":
            continue
        elif PANIC.search(x) or x.startswith("----") or x.startswith("Error:"):
            break
        else:
            out.append(x)
        if len(out) > 30:
            break
    return "\n".join(out)


def window(lines: list[str], at: int, before: int, after: int) -> str:
    return "\n".join(lines[max(0, at - before):at + after])[:EXCERPT_LIMIT]


def stdout_block(lines: list[str]) -> str:
    """The first captured `---- test stdout ----` block, backtrace frames dropped."""
    for i, ln in enumerate(lines):
        if re.match(r"^\s*---- \S+ std(out|err) ----", ln):
            body = [x for x in lines[i:i + 400] if not re.match(r"^\s+\d+: ", x) and not x.strip().startswith("at ")]
            return "\n".join(body)[:EXCERPT_LIMIT]
    return ""


def signature(workflow: str, job: str, headline: str) -> str:
    norm = RUNNER_PATH.sub("", headline)
    norm = re.sub(r"\b[0-9a-f]{7,40}\b", "H", norm)
    norm = re.sub(r"\d+", "N", norm)
    return hashlib.sha1(f"{workflow}\n{job}\n{norm}".encode()).hexdigest()[:12]


# ── the GitHub side ─────────────────────────────────────────────────────────────

# A failure GitHub's side answers and a second try usually does not: a 5xx, a reset or
# timed-out connection.  One such answer failed the digest of a whole nightly (run
# 41650138705, a 502 re-reading the previous run's jobs), and the issue kept that night's
# stale rows until the next nightly's digest.
TRANSIENT = re.compile(r"HTTP 5\d\d|Server Error|connection reset|timed out|EOF", re.I)
RETRY_DELAYS = (5, 15, 45)


def is_read(args: tuple[str, ...]) -> bool:
    """A call that changes nothing on GitHub, so repeating it is harmless: `gh api` with no
    method, field or input flag, or a `view` / `list` subcommand.  A write is never retried —
    a comment the 502 hid may already have been posted."""
    if args and args[0] == "api":
        return not any(a in ("-X", "--method", "-f", "-F", "--field", "--raw-field", "--input")
                       for a in args)
    return len(args) > 1 and args[1] in ("view", "list")


def gh(*args: str, input_text: str | None = None, check: bool = True) -> str:
    delays = RETRY_DELAYS if is_read(args) else ()
    for attempt in range(len(delays) + 1):
        r = subprocess.run(["gh", *args], capture_output=True, text=True, input=input_text)
        if r.returncode == 0 or attempt == len(delays) or not TRANSIENT.search(r.stderr):
            break
        time.sleep(delays[attempt])
    if check and r.returncode != 0:
        raise RuntimeError(f"gh {' '.join(args[:3])}…: {r.stderr.strip()[:300]}")
    return r.stdout


def api(path: str, **kw) -> object:
    return json.loads(gh("api", path, **kw) or "null")


def repo() -> str:
    return os.environ.get("GH_REPO") or gh("repo", "view", "--json", "nameWithOwner", "--jq", ".nameWithOwner").strip()


def jobs_of(r: str, run: dict) -> list[dict]:
    out, page = [], 1
    while True:
        chunk = api(f"repos/{r}/actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100&page={page}")
        out += chunk["jobs"]
        if len(chunk["jobs"]) < 100:
            break
        page += 1
    if run["name"] != night.NAME:
        return out
    # A night that did not ask again still speaks for its commit, and for Saturday's checks until the next.
    out = night.whole(api, r, run, out)
    return out + night.saturday(api, r, run, out)


def own_jobs(run: dict, jobs: list[dict]) -> dict[str, list[dict]]:
    """The workflows a run's rows stand under, each with the jobs that are its to report, by the name
    they have in that workflow.  The nightly run speaks for every workflow that is a part of it."""
    if run["name"] == night.NAME:
        return {night.workflow_name(p): js for p, js in night.by_part(jobs).items() if p not in NOT_HERE}
    if run["name"] not in ONE_LEG:
        return {run["name"]: jobs}
    prefix, workflow = ONE_LEG[run["name"]]
    return {workflow: [{**j, "name": j["name"][len(prefix):]} for j in jobs if j["name"].startswith(prefix)]}


def pr_of(r: str, run: dict) -> int | None:
    # Only a `pull_request` run speaks for a PR: a dispatch or push on a branch that HAS
    # an open PR is that branch's own evidence and lists the PR all the same.
    if run["event"] != "pull_request":
        return None
    if run.get("pull_requests"):
        return run["pull_requests"][0]["number"]
    hits = api(f"repos/{r}/commits/{run['head_sha']}/pulls")
    return hits[0]["number"] if hits else None


def required_names(r: str, pr: int, sha: str) -> set[str]:
    owner, name = r.split("/")
    q = ("query($o:String!,$n:String!,$pr:Int!,$sha:GitObjectID!){repository(owner:$o,name:$n){"
         "object(oid:$sha){... on Commit{checkSuites(first:50){nodes{checkRuns(first:100){nodes{"
         "name isRequired(pullRequestNumber:$pr)}}}}}}}}")
    data = json.loads(gh("api", "graphql", "-f", f"query={q}", "-F", f"o={owner}", "-F", f"n={name}",
                         "-F", f"pr={pr}", "-F", f"sha={sha}"))
    suites = data["data"]["repository"]["object"]["checkSuites"]["nodes"]
    return {c["name"] for s in suites for c in s["checkRuns"]["nodes"] if c["isRequired"]}


def main_conclusions(r: str, run: dict, default: str) -> tuple[dict, dict | None]:
    """The same workflows' latest finished run on the default branch before this one:
    workflow → job → conclusion.  A pull request's is held against the last night, where that is newer."""
    found, other = {}, None
    runs = api(f"repos/{r}/actions/workflows/{run['workflow_id']}/runs?branch={default}&status=completed&per_page=20")
    # The last one STARTED BEFORE this run: a later one says nothing about whether this
    # failure was already there.
    for before in runs["workflow_runs"]:
        if before["id"] != run["id"] and before["event"] != "pull_request" and before["created_at"] < run["created_at"]:
            found, other = own_jobs(before, jobs_of(r, before)), before
            break
    if run["event"] == "pull_request":
        try:
            nights = night.runs_of(api, r, os.path.basename(run["path"]), count=5, jobs_of=night.standing)
            last = next((n for n in nights if n["created_at"] < run["created_at"]), None)
        except RuntimeError:
            last = None     # the default branch has had no nightly run
        if last and (other is None or last["created_at"] > other["created_at"]):
            found, other = {run["name"]: last["jobs"]}, last
    return {w: {j["name"]: j["conclusion"] for j in js} for w, js in found.items()}, other


def last_touched(sha: str, target: str) -> str:
    """`abc1234 subject` of the commit that last changed a file, or a source line."""
    if ":" in target:
        path, line = target.rsplit(":", 1)
        args = ["git", "-C", str(ROOT), "blame", "--porcelain", "-L", f"{line},{line}", sha, "--", path]
        r = subprocess.run(args, capture_output=True, text=True)
        if r.returncode != 0 or not r.stdout:
            return ""
        commit = r.stdout.split()[0]
        r = subprocess.run(["git", "-C", str(ROOT), "log", "-1", "--format=%h %s", commit, "--", path],
                           capture_output=True, text=True)
        return r.stdout.strip()
    # A test FILE: the commit that added it is usually the one to ask; the last one to touch
    # it is often a receipt re-derivation.
    def one(*extra: str) -> str:
        r = subprocess.run(["git", "-C", str(ROOT), "log", *extra, "--format=%h %s", sha, "--", target],
                           capture_output=True, text=True)
        return r.stdout.strip().splitlines()[0] if r.stdout.strip() else ""
    added, last = one("--diff-filter=A", "--follow"), one("-1")
    return last if not added or added == last else f"{added} (added); last changed in {last}"


def not_run(job: dict, run_conclusion: str | None, notes: list[str]) -> str:
    """Why a `cancelled` job says nothing about the commit, or `""` when its run was stopped
    as a whole (a newer push): then the newer run answers.  `notes` are GitHub's own words
    on the job."""
    if job["conclusion"] != "cancelled":
        return ""
    if any("not acquired by Runner" in n for n in notes):
        return "no machine took the job: nothing of it ran"
    if any("exceeded the maximum execution time" in n for n in notes):
        return "stopped at the job's time limit, before it was done"
    if run_conclusion == "cancelled":
        return ""
    return "stopped before it was done" if job.get("steps") else "nothing of the job ran"


def notes_of(r: str, job: dict) -> list[str]:
    raw = gh("api", f"repos/{r}/check-runs/{job['id']}/annotations", check=False)
    try:
        return [n.get("message") or "" for n in json.loads(raw)]
    except (ValueError, AttributeError):
        return []


def findings(r: str, run_id: str) -> list[tuple[dict, list[dict]]]:
    """For each workflow the run speaks for: what is known of the run, and its red steps."""
    run = api(f"repos/{r}/actions/runs/{run_id}")
    default = api(f"repos/{r}")["default_branch"]
    pr = pr_of(r, run)
    ctx = {"run": run, "pr": pr, "default": default, "skipped": ""}
    if pr is None and run["head_branch"] != default:
        ctx["skipped"] = f"a {run['event']} run on `{run['head_branch']}` — only PRs and `{default}` file"
        return [(ctx, [])]
    required = required_names(r, pr, run["head_sha"]) if pr else set()
    on_main, main_run = main_conclusions(r, run, default)
    ctx["main_run"] = main_run
    ctx["a_part"] = run["name"] in ONE_LEG or run["name"] == night.NAME
    found = []
    for workflow, jobs in own_jobs(run, jobs_of(r, run)).items():
        named = {**run, "name": workflow}
        found.append(({**ctx, "run": named}, red_steps(r, named, jobs, required, on_main.get(workflow, {}))))
    return found


def red_steps(r: str, run: dict, jobs: list[dict], required: set[str], on_main: dict) -> list[dict]:
    out = []
    for j in jobs:
        if META_JOB.search(j["name"]) or j["name"] in required:
            continue
        failed_steps = [s["name"] for s in j.get("steps") or [] if s.get("conclusion") == "failure"]
        why = not_run(j, run["conclusion"], notes_of(r, j)) if j["conclusion"] == "cancelled" else ""
        if why and not failed_steps:
            stopped = [s["name"] for s in j.get("steps") or [] if s.get("conclusion") == "cancelled"]
            out.append({"kind": "not-run", "headline": why, "tests": [], "excerpt": "", "where": [],
                        "job": j["name"], "url": j["html_url"], "steps": stopped, "workflow": run["name"],
                        "main": on_main.get(j["name"]), "signature": signature(run["name"], j["name"], why)})
            continue
        if j["conclusion"] not in ("failure", "timed_out") and not failed_steps:
            continue
        log = gh("api", f"repos/{r}/actions/jobs/{j['id']}/logs", check=False)
        d = digest(log)
        if j["conclusion"] == "timed_out" and d["kind"] == "unknown":
            d["headline"] = "the job ran past its time limit"
        d.update(job=j["name"], url=j["html_url"], steps=failed_steps, workflow=run["name"],
                 main=on_main.get(j["name"]))
        d["signature"] = signature(run["name"], j["name"], d["headline"])
        d["where"] = [(t, last_touched(run["head_sha"], t)) for t in d["files"][:4] + d["locations"][:3]]
        out.append(d)
    return out


def fence(text: str) -> str:
    ticks = max([len(m) for m in re.findall(r"`+", text)] + [2]) + 1
    return f"{'`' * ticks}text\n{defuse(text)}\n{'`' * ticks}"


def defuse(text: str) -> str:
    return text.replace("@", "@​")


def origin_of(ctx: dict) -> str:
    return f"pr:{ctx['pr']}" if ctx["pr"] else "main"


TITLE = "[ci] Red steps"
STATE_RE = re.compile(r"<!-- ci-state: (.*?) -->", re.S)
ROW_EXCERPT = 2500


def ensure_labels() -> None:
    for name, (color, desc) in LABELS.items():
        gh("label", "create", name, "--color", color, "--description", desc, "--force", check=False)


def row_of(ctx: dict, d: dict) -> dict:
    """One red step, as the combined issue stores it (a JSON object in its body)."""
    run = ctx["run"]
    return {
        "job": d["job"], "workflow": d["workflow"], "kind": d["kind"], "signature": d["signature"],
        "headline": d["headline"], "url": d["url"], "main": d["main"] or "",
        "steps": d["steps"], "tests": d["tests"][:8], "where": d["where"][:5],
        "excerpt": d["excerpt"][-ROW_EXCERPT:], "run": run["id"], "run_url": run["html_url"],
        "sha": run["head_sha"][:9], "since_run": run["id"], "since_url": run["html_url"],
    }


def load_state() -> tuple[dict | None, dict]:
    """The one combined issue (open or closed) and the state its body carries."""
    hits = json.loads(gh("issue", "list", "--label", "ci-advisory", "--state", "all", "--search",
                         "\"ci-state:\" in:body", "--json", "number,state,body", "--limit", "10"))
    hits = [h for h in hits if STATE_RE.search(h["body"])]
    if not hits:
        return None, {"sections": {}}
    issue = next((h for h in hits if h["state"] == "OPEN"), hits[0])
    raw = STATE_RE.search(issue["body"]).group(1).replace("--\\u003e", "-->")
    try:
        return issue, json.loads(raw)
    except ValueError:
        return issue, {"sections": {}}


def update_state(state: dict, ctx: dict, items: list[dict]) -> None:
    """This run's origin and workflow now hold exactly the steps red in it: a green step
    leaves, a new one enters, and one red before keeps the run it was first seen in."""
    run = ctx["run"]
    key = f"{origin_of(ctx)}|{run['name']}"
    before = {(r["job"], r["signature"]): r for r in state["sections"].get(key, {}).get("rows", [])}
    rows = []
    for d in items:
        row = row_of(ctx, d)
        old = before.get((row["job"], row["signature"]))
        if old:
            row["since_run"], row["since_url"] = old["since_run"], old["since_url"]
        rows.append(row)
    if rows:
        state["sections"][key] = {"origin": origin_of(ctx), "workflow": run["name"], "branch": run["head_branch"],
                                  "run": run["id"], "run_url": run["html_url"], "sha": run["head_sha"][:9],
                                  "rows": rows}
    else:
        state["sections"].pop(key, None)


def prune_prs(state: dict, r: str, current: str) -> None:
    """A merged or closed PR's steps are no longer the PR's to report: what it merged, the
    default branch's own runs report from then on."""
    for key in list(state["sections"]):
        origin = key.split("|", 1)[0]
        if origin.startswith("pr:") and origin != current:
            p = api(f"repos/{r}/pulls/{origin[3:]}")
            if p.get("state") != "open":
                del state["sections"][key]


def versus(main: str | None, new: str) -> str:
    """A red job against the same job on the default branch; one that did not finish there
    compares with nothing."""
    return {"success": new, "failure": "pre-existing", "timed_out": "pre-existing"}.get(main or "", "?")


def render(state: dict, default: str) -> tuple[str, str]:
    secs = sorted(state["sections"].values(),
                  key=lambda s: (s["origin"] != "main", int(s["origin"][3:]) if s["origin"] != "main" else 0,
                                 s["workflow"]))
    counts: dict[str, int] = {}
    for s in secs:
        where = f"`{default}`" if s["origin"] == "main" else f"PR #{s['origin'][3:]}"
        counts[where] = counts.get(where, 0) + len(s["rows"])
    title = TITLE + (" — " + ", ".join(f"{n} on {w.strip('`')}" for w, n in counts.items()) if counts else "")
    parts = ["Every CI step that is red right now, every job that did not run, and where. `advisory-failures.yml` rewrites this "
             "after each CI and nightly run: a step leaves when its job is green again, a merged or "
             "closed PR's steps leave with it, and the issue closes itself when nothing is left.", ""]
    last_origin = None
    for s in secs:
        if s["origin"] != last_origin:
            head = f"`{default}`" if s["origin"] == "main" else f"PR #{s['origin'][3:]} (`{s['branch']}`)"
            parts += [f"## {head}", ""]
            last_origin = s["origin"]
        parts += [f"**{s['workflow']}** — [run {s['run']}]({s['run_url']}) @ `{s['sha']}`", "",
                  "| step | what failed | vs main | red since |", "|---|---|---|---|"]
        for r in s["rows"]:
            vs = versus(r["main"], "**new**")
            if r["kind"] in ("infra", "not-run"):
                vs = {"infra": "runner", "not-run": "not finished"}[r["kind"]]
            since = "this run" if r["since_run"] == s["run"] else f"[run {r['since_run']}]({r['since_url']})"
            parts.append(f"| [{defuse(r['job'])}]({r['url']}) | `{defuse(r['headline'][:100])}` | {vs} | {since} |")
        parts.append("")
        for r in s["rows"]:
            detail = []
            if r["steps"]:
                detail.append(("Stopped in: " if r["kind"] == "not-run" else "Failed steps: ") + ", ".join(f"`{defuse(x)}`" for x in r["steps"]))
            if r["tests"]:
                detail.append("Failing tests: " + ", ".join(f"`{defuse(t)}`" for t in r["tests"]))
            for target, commit in r["where"]:
                detail.append(f"- `{target}`" + (f" — {defuse(commit)}" if commit else ""))
            if r.get("excerpt"):
                detail.append(fence(r["excerpt"]))
            if detail:
                parts += [f"<details><summary>{defuse(r['job'])}</summary>", "", *detail, "", "</details>"]
        parts.append("")
    if not secs:
        parts.append("Nothing is red.")
    blob = json.dumps(state, separators=(",", ":")).replace("-->", "--\\u003e")
    body = "\n".join(parts)
    # The state is what the next run reads, so it always fits: excerpts go first.
    while len(body) + len(blob) > BODY_LIMIT and any(r.get("excerpt") for s in secs for r in s["rows"]):
        for s in secs:
            for r in s["rows"]:
                r["excerpt"] = ""
        return render(state, default)
    return title, f"{body}\n<!-- ci-state: {blob} -->"


def publish(issue: dict | None, state: dict, default: str, dry: bool) -> str:
    title, body = render(state, default)
    empty = not state["sections"]
    if dry:
        print(f"\n=== combined issue {('#' + str(issue['number'])) if issue else '(new)'}: {title}\n")
        print(body.split("<!-- ci-state:")[0])
        return "(dry-run)"
    if issue is None:
        if empty:
            return ""
        url = gh("issue", "create", "--title", title, "--label", "ci-advisory", "--body-file", "-",
                 input_text=body).strip()
        return url.rsplit("/", 1)[-1]
    n = str(issue["number"])
    gh("issue", "edit", n, "--title", title, "--body-file", "-", input_text=body)
    if empty and issue["state"] == "OPEN":
        gh("issue", "close", n, "--reason", "completed", "--comment", "Nothing is red — closing.")
    elif not empty and issue["state"] != "OPEN":
        gh("issue", "reopen", n, "--comment", "Red again — see the body.")
    return n


def pr_summary(ctx: dict, items: list[dict], issue_no: str, dry: bool) -> None:
    """One comment per PR, one section per workflow, updated in place."""
    if not ctx["pr"]:
        return
    run, wf = ctx["run"], ctx["run"]["name"]
    start, end = f"<!-- ci-advisory:{wf} -->", f"<!-- /ci-advisory:{wf} -->"
    ref = f"#{issue_no}" if issue_no.isdigit() else issue_no
    if items:
        rows = [f"| {defuse(d['job'])} | `{defuse(d['headline'][:90])}` | "
                f"{'not finished' if d['kind'] == 'not-run' else versus(d['main'], 'new here')} |" for d in items]
        section = (f"{start}\n**{wf}** — [run {run['id']}]({run['html_url']}) @ `{run['head_sha'][:9]}` "
                   f"(details in {ref})\n\n| advisory step | what failed | vs main |\n|---|---|---|\n"
                   + "\n".join(rows) + f"\n{end}")
    else:
        section = f"{start}\n**{wf}** — every advisory step green in [run {run['id']}]({run['html_url']}).\n{end}"
    marker = "<!-- ci-advisory-summary -->"
    if dry:
        print(f"\n=== would update the PR #{ctx['pr']} summary with:\n{section}")
        return
    r = repo()
    comments = api(f"repos/{r}/issues/{ctx['pr']}/comments?per_page=100")
    mine = next((c for c in comments if marker in c["body"]), None)
    if mine is None:
        if not items:
            return
        body = f"{marker}\n### Advisory checks that failed\n\nNot merge gates, and still to be fixed.\n\n{section}"
        gh("api", f"repos/{r}/issues/{ctx['pr']}/comments", "-f", f"body={body}")
        return
    body = mine["body"]
    body = (re.sub(re.escape(start) + r".*?" + re.escape(end), lambda _: section, body, flags=re.S)
            if start in body else body + "\n\n" + section)
    gh("api", "-X", "PATCH", f"repos/{r}/issues/comments/{mine['id']}", "-f", f"body={body}")


def process(run_id: str, dry: bool) -> int:
    r = repo()
    found = findings(r, run_id)
    if not found or found[0][0]["skipped"]:
        print(f"nothing to do: {found[0][0]['skipped'] if found else 'no job of it is read here'}")
        return 0
    ctx, items = found[0][0], [d for _, ds in found for d in ds]
    if not dry:
        ensure_labels()
    issue, state = load_state()
    for one, reds in found:
        update_state(state, one, reds)
    prune_prs(state, r, origin_of(ctx))
    n = publish(issue, state, ctx["default"], dry)
    pr_summary(ctx, items, n, dry)
    # A run whose every failure was the RUNNER's is retried once: nothing of loft's failed.
    run = ctx["run"]
    # Not one of which only a part is read: the failures of its other parts are not known here.
    retry = items and all(d["kind"] == "infra" for d in items) and not ctx["a_part"]
    if retry and run["run_attempt"] == 1 and not dry:
        gh("run", "rerun", str(run["id"]), "--failed", check=False)
    print(f"\n{len(items)} red step(s) in run {run_id}; combined issue {n or '(none — all green)'}")
    return 0


# ── selftest ────────────────────────────────────────────────────────────────────

EXPECT = {
    "debug-asserts-panic.log": {"kind": "corpus", "headline": "test_spatial: Unknown record 39",
                                "files": ["tests/scripts/a-comprehension-over-a-keyed-collection-walks-its-snapshot.loft"],
                                "tests": ["loft_suite_01"], "locations": ["src/store.rs:4081"],
                                "excerpt": "Unknown record 39", "only_files": 1},
    "valgrind-red.log": {"kind": "sweep", "headline": "invalid accesses: 1945 file(s)", "files": ["tests/scripts/1549-a-pooled-buffer-releases-its-previous-occupant.loft"]},
    "rustup-timeout.log": {"kind": "infra", "headline": "could not download"},
    "nextest-fail.log": {"kind": "panic", "headline": "panicked at tests/frontend_counts.rs:201: the front end allocates",
                         "tests": ["front_end_allocations_do_not_grow"], "locations": ["tests/frontend_counts.rs:201"]},
    "rustc-error.log": {"kind": "compile", "headline": "error[E0594]: cannot assign", "locations": ["src/generation/coroutine.rs:3520"]},
}


def selftest() -> int:
    bad = 0
    for name, want in EXPECT.items():
        got = digest((FIXTURES / name).read_text())
        errs = []
        if got["kind"] != want["kind"]:
            errs.append(f"kind {got['kind']!r} != {want['kind']!r}")
        if want["headline"] not in got["headline"]:
            errs.append(f"headline {got['headline']!r} lacks {want['headline']!r}")
        for key in ("files", "tests", "locations"):
            for item in want.get(key, []):
                if item not in got[key]:
                    errs.append(f"{key} {got[key]} lacks {item!r}")
        if not got["excerpt"].strip():
            errs.append("empty excerpt")
        if want.get("excerpt", "") not in got["excerpt"]:
            errs.append(f"excerpt lacks {want['excerpt']!r}")
        if "only_files" in want and len(got["files"]) != want["only_files"]:
            errs.append(f"files {got['files']} — only the failing one belongs there")
        print(f"{'ok  ' if not errs else 'FAIL'} {name}" + "".join(f"\n       {e}" for e in errs))
        bad += bool(errs)
    # The signature must not move with the numbers a rerun changes, and must with the job.
    a = signature("W", "J", "panicked at src/store.rs:4081: Unknown record 39")
    b = signature("W", "J", "panicked at src/store.rs:4082: Unknown record 41")
    c = signature("W", "K", "panicked at src/store.rs:4081: Unknown record 39")
    if a != b or a == c:
        print("FAIL signature: numbers must not split it, the job must")
        bad += 1
    # The combined issue's state: a step red again keeps its first run, a green re-run of
    # the same origin and workflow drops it, and the body round-trips the state.
    def fake(run_id, jobs):
        ctx = {"run": {"id": run_id, "html_url": f"u/{run_id}", "head_sha": "abcdef012345", "name": "CI",
                       "head_branch": "main"}, "pr": None, "default": "main"}
        items = [{"job": j, "workflow": "CI", "kind": "panic", "signature": signature("CI", j, "h"),
                  "headline": "h", "url": "j", "main": "failure", "steps": [], "tests": [], "where": [],
                  "excerpt": "x"} for j in jobs]
        return ctx, items
    st = {"sections": {}}
    update_state(st, *fake(1, ["a", "b"]))
    update_state(st, *fake(2, ["b", "c"]))
    rows = {r["job"]: r for r in st["sections"]["main|CI"]["rows"]}
    if set(rows) != {"b", "c"} or rows["b"]["since_run"] != 1 or rows["c"]["since_run"] != 2:
        print(f"FAIL combined state: {sorted(rows)} {[(r['job'], r['since_run']) for r in rows.values()]}")
        bad += 1
    _, body = render(st, "main")
    back = json.loads(STATE_RE.search(body).group(1).replace("--\\u003e", "-->"))
    if back != st:
        print("FAIL combined state: the body does not round-trip the state")
        bad += 1
    update_state(st, *fake(3, []))
    if st["sections"] or "Nothing is red." not in render(st, "main")[1]:
        print("FAIL combined state: a green run must empty its section")
        bad += 1
    # Of a release gate's run one leg is read, under the name its own workflow gives it; of any
    # other run every job.
    gate = [{"name": "switch-ab.yml / on against off (1/1)"}, {"name": "ci.yml / Clippy"}, {"name": "verdict"}]
    if own_jobs({"name": "Release gate"}, gate) != {"switch-ab": [{"name": "on against off (1/1)"}]} \
            or own_jobs({"name": "CI"}, gate) != {"CI": gate}:
        print("FAIL one leg: a gate run reports its switch-ab leg and nothing else")
        bad += 1
    # The nightly run speaks for each workflow that ran in it, under the name its other runs have.
    nightly = [{"name": "ci.yml / Clippy", "conclusion": "failure"}, {"name": "miri.yml / tsan", "conclusion": "skipped"},
               {"name": "miri.yml / miri", "conclusion": "success"}, {"name": "report", "conclusion": "failure"},
               {"name": "lib-main-health.yml / x", "conclusion": "failure"}]
    if own_jobs({"name": "Nightly"}, nightly) != {
            "CI": [{"name": "Clippy", "conclusion": "failure"}],
            "Nightly checks (UB sanitizers + toolchain matrix)": [{"name": "miri", "conclusion": "success"}]}:
        print("FAIL nightly: each part stands under its own workflow, a skipped job nowhere")
        bad += 1
    # A job without a machine is no green one; a run a newer push stopped is not reported.
    lost = {"conclusion": "cancelled", "steps": []}
    cut = {"conclusion": "cancelled", "steps": [{"name": "Test", "conclusion": "cancelled"}]}
    limit = ["The job has exceeded the maximum execution time of 2h0m0s"]
    for job, run_end, notes, want in [
        (lost, "failure", ["The job was not acquired by Runner of type hosted even after multiple attempts"], "no machine"),
        (lost, "failure", [], "nothing of the job ran"),
        (cut, "failure", limit, "time limit"),
        (cut, "cancelled", ["The operation was canceled."], ""),
        ({"conclusion": "success", "steps": []}, "success", [], ""),
        ({"conclusion": "skipped", "steps": []}, "success", [], ""),
    ]:
        got = not_run(job, run_end, notes)
        if (want not in got) or (not want and got):
            print(f"FAIL not run: {got!r}, wanted {want!r}")
            bad += 1
    if (versus("success", "new"), versus("failure", "new"), versus("cancelled", "new")) != ("new", "pre-existing", "?"):
        print("FAIL versus: a job that did not finish on main compares with nothing")
        bad += 1
    fenced = fence("x ``` y @someone")
    if not fenced.startswith("````") or "@someone" in fenced:
        print("FAIL fence: a fence must outrun the text's backticks and defuse mentions")
        bad += 1
    print("selftest:", "ok" if not bad else f"{bad} failure(s)")
    return 1 if bad else 0


if __name__ == "__main__":
    if len(sys.argv) >= 2 and sys.argv[1] == "selftest":
        sys.exit(selftest())
    if len(sys.argv) == 3 and sys.argv[1] in ("dry-run", "file"):
        sys.exit(process(sys.argv[2], dry=sys.argv[1] == "dry-run"))
    print(__doc__)
    sys.exit(2)
