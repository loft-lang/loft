#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The queue that checks offers before they are joined: what `.github/workflows/offer-queue.yml` runs.

    scripts/offer_queue.py gate [--pulls]       exit 1 while a run of a pull request, or of
                                                `integration` (not with --pulls), is waiting or going
    scripts/offer_queue.py batch --out DIR [--only NAME ...]
                                                merge the offers that wait on `integration`, oldest first
    scripts/offer_queue.py take DIR             put that merge and its suite in the current directory
    scripts/offer_queue.py run --out FILE [--programs FILE] -- COMMAND
                                                run a part of the check and keep what it found
    scripts/offer_queue.py run --out FILE --tests [FILE] -- COMMAND
                                                the same for a test program of cargo; with a file, its
                                                tests alone, added to what the other part kept
    scripts/offer_queue.py due DIR --out FILE   whether the batch changes what `tests/per_file_build.rs` reads
    scripts/offer_queue.py sort DIR             after the batch: who is asked alone, and about what
    scripts/offer_queue.py blame DIR            after that: who is refused, and who is left to pass together
    scripts/offer_queue.py answer DIR [--dry-run]   write the answers, which `integration.py offers` reads
    scripts/offer_queue.py wake                 start the queue again where it gave way

One batch at a time.  An offer that conflicts is left out and stays waiting.  After a red the
programs that failed run again for each offer alone, and once on `integration` itself: what is red
there already is held against nobody.  An offer that is red alone is refused, with the program and
the message; the others are checked once they pass together without it.  Where each passes alone and
they fail together, the newest waits.  What the batch did not reach leaves its offers waiting, by name.

DIR passes between the jobs as an artifact: `batch.json`, `loft.bundle` and `suite.bundle`, and the
result files under `first/`, `alone/` and `rest/`.  An answer is a commit without files under
`refs/offer-answers/<name>`, so the token of the workflow may write it whatever the offer changes.

Exit 0 when done (a red batch is an answer, no failure), 1 when stopped.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
import integration  # noqa: E402
from integration import ANSWERS, INTEGRATION, PIN, REPO, commit_of, git, holds  # noqa: E402

WORKFLOW = "offer-queue.yml"
WAKES = "start the queue of the offers"      # the last job of tools-build.yml
OPEN = ("queued", "in_progress", "waiting", "pending", "requested")
PARTS = 6                                     # the machines that run programs, and the most at once
BASE = "integration"                          # stands beside the offers that are asked alone
TESTS = "tests/per_file_build.rs"             # the tests of loft itself that a batch runs
# A change of these alone cannot turn them red; of anything else it may.
APART = ("doc/", "index/", "scripts/", "selfhost/", "tests/", ".github/", ".claude/")
HOLDOUTS = ("selfhost/bench/loft_in_loft.fails.tsv", "selfhost/bench/loft_in_loft.attic.fails.tsv")
SAID = 300                                    # characters of a program's message that an answer keeps


# ── When it may start ──

def runs(query):
    p = subprocess.run(["gh", "api", f"repos/{REPO}/actions/runs?{query}&per_page=100"],
                       capture_output=True, text=True, timeout=120)
    if p.returncode:
        sys.exit(f"GitHub does not say which runs there are: {p.stderr.strip()}")
    return json.loads(p.stdout)["workflow_runs"]


def ended(run):
    """Is this pass on `integration` done, but for the job that wakes the queue?"""
    p = subprocess.run(["gh", "api", f"repos/{REPO}/actions/runs/{run['id']}/jobs?per_page=100"],
                       capture_output=True, text=True, timeout=120)
    jobs = json.loads(p.stdout)["jobs"] if p.returncode == 0 else []
    return any(j["name"] == WAKES for j in jobs) and all(j["status"] == "completed" or j["name"] == WAKES for j in jobs)


def gate(o):
    """Exit 1 where another run goes first."""
    import ready_round
    going = []
    for status in OPEN:
        going += [r for r in runs(f"event=pull_request&status={status}")
                  if os.path.splitext(os.path.basename(r["path"]))[0] not in ready_round.SMALL]
        if not getattr(o, "pulls", False):
            going += [r for r in runs(f"branch=integration&event=push&status={status}") if not ended(r)]
    for r in going[:5]:
        print(f"first: {r['name']} on {r['head_branch']} is {r['status']} ({r['html_url']})")
    return 1 if going else 0


def wake(_o):
    """The queue that gave way ended as `cancelled`; it is run again.  Any newer one makes that needless."""
    mine = [r for s in (*OPEN, "completed") for r in runs(f"status={s}")
            if os.path.basename(r["path"].split("@")[0]) == WORKFLOW and r["conclusion"] != "skipped"]
    newest = max(mine, key=lambda r: r["run_started_at"], default=None)
    if newest is None or newest["conclusion"] != "cancelled":
        print("no queue gave way" if newest is None else f"the queue is {newest['conclusion'] or newest['status']}")
        return 0
    integration.gh("-X", "POST", f"repos/{REPO}/actions/runs/{newest['id']}/rerun")
    print(f"started again: {newest['html_url']}")
    return 0


# ── The batch ──

def slow_programs(ref):
    text = git("show", f"{ref}:selfhost/bench/lil_check.py", ok=True) or ""
    m = re.search(r"^SLOW_PROGRAMS = \{\n(.*?)^\}", text, re.M | re.S)
    return set(re.findall(r'^    "([^"]+)":', m[1], re.M)) if m else set()


def left_out(ref):
    """The programs that the check of `ref` leaves out or knows to fail."""
    names = slow_programs(ref)
    for f in HOLDOUTS:
        lines = (git("show", f"{ref}:{f}", ok=True) or "").splitlines()
        names |= {line.split("\t")[0] for line in lines if line and not line.startswith("#")}
    return names


def join_suite(d, ours, theirs):
    """(the suite commit that holds both, why there is none)."""
    if commit_of(theirs, d) is None:
        return None, f"its suite commit {theirs[:10]} is not in loft-suite"
    if holds(theirs, ours, d):
        return ours, ""
    if holds(ours, theirs, d):
        return theirs, ""
    git("checkout", "-q", "--detach", ours, cwd=d)
    if git("merge", "-q", "--no-ff", "--no-edit", theirs, cwd=d, ok=True) is None:
        names = integration.unmerged(d)
        git("merge", "--abort", cwd=d, ok=True)
        return None, "its suite cells conflict in " + ", ".join(names[:5])
    return commit_of("HEAD", d), ""


def join(tree, suite, pin, x):
    """Merge the offer `x` in `tree`: (the suite commit then pinned, why it was left out)."""
    base = git("merge-base", x["loft"], "HEAD", cwd=tree)
    new = left_out(x["loft"]) - left_out(base)
    if new:
        return pin, "refused: the check would leave out " + ", ".join(sorted(new)[:5])
    into, why = join_suite(suite, pin, x["suite"])
    if why:
        return pin, "waiting: " + why
    subprocess.run(["git", "merge", "-q", "--no-ff", "--no-commit", x["loft"]], cwd=tree, capture_output=True)
    names = [n for n in integration.unmerged(tree) if n != PIN]
    if names:
        git("merge", "--abort", cwd=tree)
        return pin, "waiting: conflicts with what goes before it in " + ", ".join(names[:5])
    with open(os.path.join(tree, PIN), "w", encoding="utf-8") as fh:
        fh.write(into + "\n")
    git("add", PIN, cwd=tree)
    git("commit", "-q", "--allow-empty", "-m", f"Batch: {x['name']}", cwd=tree)
    return into, ""


def batch(o):
    integration.fetch_offers()
    tip = commit_of(INTEGRATION) or sys.exit("there is no integration")
    waiting = [x for x in integration.offered() if not holds(x["loft"], INTEGRATION)
               and integration.answer_of(x).get("State", "waiting") == "waiting"]
    if o.only is not None:
        waiting = [x for x in waiting if x["name"] in o.only]
    os.makedirs(o.out, exist_ok=True)
    out = {"base": tip, "offers": [], "answers": []}
    suite = os.path.abspath(o.suite)
    pin = integration.pin_of(tip)
    tree = tempfile.mkdtemp(prefix="offer-batch-")
    shutil.rmtree(tree)
    git("worktree", "add", "-q", "--detach", tree, tip)
    try:
        for x in waiting:
            pin, why = join(tree, suite, pin, x)
            row = {k: x[k] for k in ("name", "commit", "loft", "cells")}
            if why:
                state, why = why.split(": ", 1)
                out["answers"].append({**row, "state": state, "why": [why]})
                print(f"{x['name']}: {state}, {why}")
            else:
                out["offers"].append(row)
                print(f"{x['name']}: in the batch at {x['loft'][:10]}")
        head = commit_of("HEAD", tree)
    finally:
        git("worktree", "remove", "--force", tree)
    out.update(head=head, suite=pin)
    if head != tip:
        git("update-ref", "refs/batch/head", head)
        git("bundle", "create", "-q", os.path.abspath(os.path.join(o.out, "loft.bundle")), "refs/batch/head", f"^{tip}")
    git("update-ref", "refs/batch/suite", pin, cwd=suite)
    git("bundle", "create", "-q", os.path.abspath(os.path.join(o.out, "suite.bundle")), "refs/batch/suite", cwd=suite)
    keep(o.out, "batch.json", out)
    tell(go="yes" if out["offers"] else "no", base=tip)
    return 0


def take(o):
    here, b = os.getcwd(), read(o.dir, "batch.json")
    if b["head"] != b["base"]:
        git("fetch", "-q", os.path.abspath(os.path.join(o.dir, "loft.bundle")), "refs/batch/head", cwd=here)
    git("checkout", "-q", "--force", "--detach", b["head"], cwd=here)
    suite = os.path.join(here, "loft-suite")
    git("init", "-q", suite, cwd=here)
    git("fetch", "-q", os.path.abspath(os.path.join(o.dir, "suite.bundle")), "refs/batch/suite", cwd=suite)
    git("checkout", "-q", "--force", "--detach", b["suite"], cwd=suite)
    # What the job brought is no file of the tree.
    with open(os.path.join(git("rev-parse", "--absolute-git-dir", cwd=here), "info", "exclude"), "a", encoding="utf-8") as fh:
        fh.write("/queue\n/batch\n/found\n/loft-suite\n")
    print(f"at {b['head'][:10]}: integration {b['base'][:10]}" + "".join(f" + {x['name']}" for x in b["offers"]))
    return 0


# ── What the parts found ──

def found_in(lines, code):
    """What a run of `lil_check.py` said: the programs that failed, those it did not reach, and why it
    stopped where it named neither."""
    failed, missed = {}, []
    for line in lines:
        cols = line.rstrip("\n").split("\t")
        if cols[0] == "FAIL" and len(cols) > 2:
            failed[cols[1]] = "; ".join(cols[2:])[:SAID]
        elif cols[0] == "NOT REACHED" and len(cols) > 1:
            missed.append(cols[1])
    said = [line.strip() for line in lines if line.strip()]
    broke = " | ".join(said[-3:])[-SAID:] if code and not failed and not missed else ""
    return {"failed": failed, "missed": missed, "broke": broke}


def tests_in(lines, code):
    """What a test program of cargo said: each test that failed, with the first lines of its message.
    One that failed without naming a test (it does not build, it was stopped) fails as a whole."""
    failed, said, at = {}, {}, None
    for line in (x.rstrip("\n") for x in lines):
        if m := re.match(r"test (\S+) \.\.\. FAILED", line):
            failed[m[1]] = ""
        elif m := re.match(r"---- (\S+) stdout ----", line):
            at = said.setdefault(m[1], [])
        elif line in ("failures:", "successes:"):
            at = None
        elif at is not None and line.strip() and not line.startswith(("thread '", "note: ")):
            at.append(line.strip())
    out = {f"{TESTS} {n}": (" | ".join(said.get(n, [])[:3]) or "failed")[:SAID] for n in failed}
    if code and not out:
        text = [line.strip() for line in lines if line.strip()]
        out[TESTS] = " | ".join([x for x in text if x.startswith("error")][:3] or text[-3:] or ["said nothing"])[:SAID]
    return {"failed": out, "missed": [], "broke": ""}


def due(o):
    b = read(o.dir, "batch.json")
    changed = git("diff", "--name-only", b["base"], b["head"], cwd=os.getcwd()).splitlines()
    yes = any(n == TESTS or n.startswith("tests/common/") or not n.startswith(APART) for n in changed)
    if yes:
        write(o.out, {"failed": {}, "missed": [], "broke": "", "due": True})
    tell(due="yes" if yes else "no")
    return 0


def run(o):
    cmd = o.command[1:] if o.command[:1] == ["--"] else o.command
    kept = {"failed": {}, "missed": [], "broke": ""}
    if o.tests:
        with open(o.tests, encoding="utf-8") as fh:
            names = [n for n in fh.read().split("\n") if n]
        kept = read(".", o.out) or kept
        if TESTS not in names:
            cmd = cmd + ["--", "--exact"] + [n.split(" ", 1)[1] for n in names]
    if o.programs:
        with open(o.programs, encoding="utf-8") as fh:
            there = [n for n in fh.read().split("\n") if n and os.path.isfile(n)]
        if not there:
            print("none of the programs is in this tree")
            return write(o.out, {"failed": {}, "missed": [], "broke": ""})
        cmd = cmd + there
    lines = []
    with subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace") as p:
        for line in p.stdout:
            print(line, end="", flush=True)
            lines.append(line)
    if o.tests is None:
        return write(o.out, found_in(lines, p.returncode))
    got = tests_in(lines, p.returncode)
    return write(o.out, {**kept, "failed": {**kept["failed"], **got["failed"]}})


def write(path, what):
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    with open(path, "w", encoding="utf-8") as fh:
        json.dump(what, fh, indent=1)
    return 0


def keep(d, name, what):
    return write(os.path.join(d, name), what)


def read(d, name):
    try:
        with open(os.path.join(d, name), encoding="utf-8") as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return None


def tell(**what):
    """Outputs of the workflow's step."""
    for k, v in what.items():
        print(f"{k}={v}")
        if os.environ.get("GITHUB_OUTPUT"):
            with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as fh:
                fh.write(f"{k}={v}\n")


def together(d):
    """The parts of one batch as one: a part without a file did not end in its time."""
    all_ = {"failed": {}, "missed": [], "broke": ""}
    for name in sorted(os.listdir(d) if os.path.isdir(d) else []):
        part = read(d, name) if name.endswith(".json") else None
        if part is None:
            continue
        all_["failed"].update(part["failed"])
        all_["missed"] += part["missed"]
        if part["broke"]:
            all_["broke"] = all_["broke"] or f"{name[:-5]}: {part['broke']}"
    if not all_["broke"]:
        all_["missed"] += [f"part {k} of {PARTS}" for k in range(PARTS) if read(d, f"programs-{k}.json") is None]
        all_["missed"] += [TESTS] if read(d, "due.json") and not read(d, "tests.json") else []
    return all_


def note(answers, x, state, why, on=""):
    answers.append({**{k: x[k] for k in ("name", "commit", "loft", "cells")}, "state": state, "why": why, "on": on})


def on_what(b, but=()):
    names = [x["name"] for x in b["offers"] if x["name"] not in but]
    return b["base"] + (f" with {', '.join(names)}" if len(names) > 1 else "")


def missed(names):
    return "not reached: " + ", ".join(names[:5]) + (f" and {len(names) - 5} more" if len(names) > 5 else "")


def sort(o):
    b, got, answers = read(o.dir, "batch.json"), together(os.path.join(o.dir, "first")), []
    red = bool(got["failed"] or got["broke"])
    if not red:
        for x in b["offers"]:
            if got["missed"]:
                note(answers, x, "waiting", [missed(got["missed"])])
            else:
                note(answers, x, "checked", [], on_what(b))
    keep(o.dir, "first.json", {**got, "answers": answers})
    for name, tests in (("programs.txt", False), ("tests.txt", True)):
        with open(os.path.join(o.dir, name), "w", encoding="utf-8") as fh:
            fh.write("".join(f"{n}\n" for n in sorted(got["failed"]) if n.startswith(TESTS) == tests))
    asked = [BASE] + [x["name"] for x in b["offers"]] if red else []
    tell(red="yes" if red else "no", alone=json.dumps([{"nr": i, "name": n} for i, n in enumerate(asked)]))
    return 0


def blame(o):
    """Read what each offer gave alone, and choose who is left to pass together."""
    b, first, answers = read(o.dir, "batch.json"), read(o.dir, "first.json"), []
    alone = {n: read(os.path.join(o.dir, "alone"), f"{i}.json") for i, n in enumerate([BASE] + [x["name"] for x in b["offers"]])}
    before = (alone[BASE] or {"failed": {}})["failed"]
    ours = {n: why for n, why in first["failed"].items() if n not in before}
    already = [f"red on integration itself: {', '.join(sorted(before))}"] if before else []
    stay = []
    for x in b["offers"]:
        got = alone[x["name"]]
        if got is None:
            note(answers, x, "waiting", ["not reached: its run alone did not end"])
            continue
        why = [f"{n}: {said}" for n, said in sorted(got["failed"].items()) if n not in before]
        why += [got["broke"]] if got["broke"] and not (alone[BASE] or {}).get("broke") else []
        if why:
            note(answers, x, "refused", why, b["base"])
        elif got["missed"]:
            note(answers, x, "waiting", [missed(got["missed"])])
        else:
            stay.append(x)
    if len(stay) == len(b["offers"]):
        if ours and len(stay) > 1:
            last = stay.pop()
            note(answers, last, "waiting", [f"passes alone, fails with {', '.join(x['name'] for x in stay)}: "
                                           + "; ".join(f"{n}: {w}" for n, w in sorted(ours.items()))[:SAID]])
        elif not first["broke"] and not first["missed"]:
            again = [f"failed once and passed alone: {', '.join(sorted(ours))}"] if ours else []
            for x in stay:
                note(answers, x, "checked", again + already, on_what(b))
            stay = []
    keep(o.dir, "blame.json", {"answers": answers, "rest": [x["name"] for x in stay], "before": before})
    tell(rest=json.dumps([x["name"] for x in stay]), again="yes" if stay else "no")
    return 0


def answers_of(d):
    b = read(d, "batch.json")
    out = list(b["answers"]) + (read(d, "first.json") or {"answers": []})["answers"]
    told = read(d, "blame.json")
    if told:
        out += told["answers"]
    again = read(os.path.join(d, "again"), "batch.json")
    if again:
        got = together(os.path.join(d, "rest"))
        red = {n: w for n, w in got["failed"].items() if n not in told["before"]}
        for x in again["offers"]:
            if red or got["broke"]:
                why = "still red together: " + (got["broke"] or "; ".join(f"{n}: {w}" for n, w in sorted(red.items())))
                note(out, x, "waiting", [why[:SAID]])
            elif got["missed"]:
                note(out, x, "waiting", [missed(got["missed"])])
            else:
                note(out, x, "checked", [], on_what(again))
        out += again["answers"]
    known = {a["name"] for a in out}
    for x in b["offers"]:
        if x["name"] not in known:
            note(out, x, "waiting", ["the queue stopped before its answer"])
    return out


def answer(o):
    git("fetch", "-q", "origin", "+refs/offer-answers/*:refs/offer-answers/*")
    tree = subprocess.run(["git", "mktree"], cwd=ROOT, input="", capture_output=True, text=True, check=True).stdout.strip()
    for a in answers_of(o.dir):
        why = list(a["why"]) + [f"suite cells not in loft-suite, so not checked: {', '.join(a['cells'][:5])}"] * bool(a["cells"])
        body = [f"Answer {a['name']}: {a['state']}", "", f"Offer: {a['commit']}", f"Loft: {a['loft']}", f"State: {a['state']}",
                *([f"On: {a['on']}"] if a.get("on") else []), *(f"Why: {' '.join(w.split())}" for w in why),
                *([f"Run: {o.run_url}"] if o.run_url else [])]
        print("\n".join(line for line in body if line) + "\n")
        if not o.dry_run:
            c = git("commit-tree", tree, "-m", "\n".join(body))
            git("push", "-q", "origin", f"+{c}:{ANSWERS}/{a['name']}")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="what", required=True)
    p = sub.add_parser("gate")
    p.add_argument("--pulls", action="store_true", help="ask for pull requests alone")
    p.set_defaults(run=gate)
    sub.add_parser("wake").set_defaults(run=wake)
    p = sub.add_parser("batch")
    p.add_argument("--out", required=True)
    p.add_argument("--suite", default="loft-suite", help="a whole clone of loft-suite")
    p.add_argument("--only", nargs="*", help="of the offers that wait, these; none for `integration` as it is")
    p.set_defaults(run=batch)
    p = sub.add_parser("run")
    p.add_argument("--out", required=True)
    p.add_argument("--programs", help="a file with programs to add to the command, those this tree has")
    p.add_argument("--tests", nargs="?", const="", help="the command runs a test program of cargo; a file with the tests to run")
    p.add_argument("command", nargs=argparse.REMAINDER)
    p.set_defaults(run=run)
    p = sub.add_parser("due")
    p.add_argument("dir")
    p.add_argument("--out", required=True)
    p.set_defaults(run=due)
    for name, f in (("take", take), ("sort", sort), ("blame", blame), ("answer", answer)):
        p = sub.add_parser(name)
        p.add_argument("dir")
        p.set_defaults(run=f)
    p.add_argument("--dry-run", action="store_true", help="print the answers and write none")
    p.add_argument("--run-url", default="")
    o = ap.parse_args()
    return o.run(o)


if __name__ == "__main__":
    sys.exit(main())
