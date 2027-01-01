#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Keep a branch up to date with `integration-ready`, check it, and offer it to the joins.

    scripts/integration.py update              merge integration-ready, the suite commit it pins
                                               included, and fetch its loft and check tools
    scripts/integration.py check [--loft F]    check what this branch changed since it left
                                               integration-ready; a green run is kept for `offer`.
                                               `--all` runs here what the queue would run
    scripts/integration.py offer [--note T]    offer the checked, pushed commit to the joins
                                               (`--as NAME` from a worktree without a branch)
    scripts/integration.py offers              what is offered, what the queue says of it, and what
                                               integration has already; `--json` for a script
    scripts/integration.py push [--urgent WHY] move `integration` to this commit (the joins alone)

`update` merges and never rebases: the receipts of the tests name commits (`@falsified-at`), and a
rebase gives those other names.  Both sides move `tests/loft-suite.pin`, so that conflict is solved
here: the pin becomes the newer suite commit, and where both sides have cells of their own, the
merge of the two in this branch's suite checkout (`LOFT_SUITE_DIR`, else `../loft-suite`).  At any
other conflict it stops with the list; solve those, `git add` them and run `update` again, which
finishes the merge.  A tool's per-file state is fetched by the first build of that tool.

`check` runs `scripts/after.py join` against the merge base with integration-ready.  With `--all`
also the suite's rules whose cells changed, the walk census against the compiler of the merge base,
which has nothing to do where the compiler did not change, and `selfhost/bench/lil_check.py --changed`:
the queue runs the last of these for every offer.

An offer is a commit under `refs/offers/<branch>` on GitHub, outside the branches: its message
names the loft commit, the suite commit, the issues and what was run, and its parent is the loft
commit.  A new offer of a branch replaces its last.  A session that may push its own branch alone, in
the cloud, gets that commit as the tip of the branch instead, and `offers` lists both alike.  Its
suite cells lie under `suite-cells/` until somebody pushes them to loft-suite; the offer names them.

An offer sets the queue going (`.github/workflows/offer-queue.yml`, `scripts/offer_queue.py`), which
checks every waiting offer in one batch.  `offers` then says of each `waiting`, `checked` with the
commit it was checked on, or `refused` with why.  The joins take the checked ones.

`push` only moves the branch forward, and only to a commit that holds `daily-pr`, while that
exists, and `main`: it names the commits that are missing and the merge that adds them.  With `--urgent`, for an important fix, it first stops the
checks and the round on integration-ready (STOPPED), so their machines are free for the pass, and
waits until they have ended.  It stops nothing else, and without `--urgent` nothing at all.  A
commit whose checks were stopped is not checked: the next move of integration-ready covers it.

Exit 0 when done, 1 when stopped or red, 3 when integration-ready does not exist yet.
"""
import argparse
import json
import os
import re
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
READY, INTEGRATION = "origin/integration-ready", "origin/integration"
CARRIED = ("daily-pr", "main")   # what every pass has to hold, where it exists
PIN = "tests/loft-suite.pin"
OFFERS, ANSWERS, KEEP = "refs/offers", "refs/offer-answers", "refs/keep"
# A push to this branch starts the queue: GitHub starts no workflow for a push to `refs/offers/`.
QUEUE = "offer-queue"
QUEUE_WORKFLOW = ".github/workflows/offer-queue.yml"
CELLS = "suite-cells"
REPO = "loft-lang/loft"
# What `push --urgent` stops, and only on integration-ready.
STOPPED = ("ready-checks.yml", "ready-round.yml")
FORCE_AFTER, GIVE_UP_AFTER = 180, 600   # seconds
sys.path.insert(0, os.path.join(ROOT, "scripts"))
import suite_pin  # noqa: E402

# How `lil_check.py` says that another loft than this tree's built the check tools.
OTHER_LOFT = re.compile(r"built by the loft of (\w+), your loft has not compiled them")


def git(*args, cwd=ROOT, ok=False):
    """What git answers; `None` where it fails and `ok` allows that."""
    p = subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True)
    if p.returncode and not ok:
        sys.exit(f"git {' '.join(args[:3])}: {(p.stderr or p.stdout).strip()}")
    return None if p.returncode else p.stdout.strip()


def commit_of(ref, cwd=ROOT):
    return git("rev-parse", "-q", "--verify", f"{ref}^{{commit}}", cwd=cwd, ok=True)


def holds(inner, outer, cwd=ROOT):
    """Is the commit `inner` part of `outer`?"""
    return git("merge-base", "--is-ancestor", inner, outer, cwd=cwd, ok=True) is not None


def changed(cwd):
    """The tracked files with uncommitted changes."""
    return [line.split(maxsplit=1)[1] for line in
            git("status", "--porcelain", "--untracked-files=no", cwd=cwd).splitlines()]


def unmerged(cwd):
    return git("diff", "--name-only", "--diff-filter=U", cwd=cwd).splitlines()


def listed(names):
    return "\n".join(f"  {n}" for n in names)


def clean_or_stop(cwd=ROOT):
    names = changed(cwd)
    if names:
        sys.exit(f"uncommitted changes in {cwd}, commit them first:\n{listed(names)}")


def branch(cwd=ROOT):
    return git("symbolic-ref", "--short", "-q", "HEAD", cwd=cwd, ok=True)


def pin_of(ref):
    return git("show", f"{ref}:{PIN}")


def suite():
    """This branch's checkout of the suite, or `None`."""
    d = os.path.normpath(os.path.join(ROOT, os.environ.get("LOFT_SUITE_DIR") or os.path.join("..", "loft-suite")))
    return d if os.path.exists(os.path.join(d, ".git")) else None


def own_suite(d, pin):
    """Does this branch work on its cells in `d`: on a branch, not `main`, that holds the pin?"""
    return branch(d) not in (None, "main") and holds(pin, "HEAD", d)


def fetch():
    git("fetch", "-q", "--prune", "origin", "+refs/heads/integration*:refs/remotes/origin/integration*")
    if commit_of(READY) is None:
        print("integration-ready does not exist yet: no commit of integration has passed all its checks"
              " with its tools offered.  Stay on your own tip until it does.")
        sys.exit(3)


def merge_suites(ours, theirs, base):
    """The suite commit to pin for a merge of trees that pin `ours` and `theirs`, whose merge base
    pins `base`.  This branch's suite checkout takes `theirs` in."""
    d = suite()
    if ours == theirs:
        return ours
    if d is None:
        if base in (ours, theirs):
            return theirs if base == ours else ours
        sys.exit("both sides moved the suite, and there is no suite checkout beside this tree"
                 " (../loft-suite, or LOFT_SUITE_DIR)")
    if commit_of("MERGE_HEAD", d):
        sys.exit(f"a merge is under way in the suite {d}: commit it there, then run update again")
    git("fetch", "-q", "origin", cwd=d)
    for c in (ours, theirs):
        if commit_of(c, d) is None:
            sys.exit(f"the suite commit {c[:10]} is not pushed: whoever pinned it has to")
    newer = theirs if holds(ours, theirs, d) else ours if holds(theirs, ours, d) else None
    mine = own_suite(d, ours)
    if newer is None and not mine:
        sys.exit(f"both sides have suite cells of their own, and {d} is not on a branch of yours that holds"
                 f" your pin.  Make one: git -C {d} switch -c <branch> {ours[:10]}")
    if mine and not holds(theirs, "HEAD", d):
        names = changed(d)
        if names and newer is None:
            sys.exit(f"uncommitted changes in {d}, commit them first:\n{listed(names)}")
        if names:
            print(f"suite: {branch(d)} has uncommitted changes and stays where it is")
        elif git("merge", "-q", "--no-edit", theirs, cwd=d, ok=True) is None:
            sys.exit(f"the suites conflict; solve these in {d}, commit there, then run update again:\n"
                     + listed(unmerged(d)))
        else:
            print(f"suite: {branch(d)} holds {theirs[:10]} now")
    return newer or commit_of("HEAD", d)


def update(_o):
    going = commit_of("MERGE_HEAD")
    if going is None:
        clean_or_stop()
        fetch()
        ready = commit_of(READY)
    elif commit_of(READY) is None or not holds(going, READY):
        sys.exit("another merge than one of integration-ready is under way: finish it first")
    else:
        ready = going
    if going is None and holds(ready, "HEAD"):
        print(f"the branch holds integration-ready {ready[:10]} already")
    else:
        merge(ready, going is not None)
    return builds()


def merge(ready, going):
    base = git("merge-base", "HEAD", ready)
    theirs = pin_of(ready)
    pin = merge_suites(pin_of("HEAD"), theirs, pin_of(base))
    if not going:
        if base == commit_of("HEAD") and pin == theirs:
            git("merge", "-q", "--ff-only", ready)
            print(f"moved to integration-ready {ready[:10]}")
            return
        p = subprocess.run(["git", "merge", "-q", "--no-ff", "--no-commit", ready], cwd=ROOT,
                           capture_output=True, text=True)
        if commit_of("MERGE_HEAD") is None:
            sys.exit(f"git did not start the merge: {(p.stderr or p.stdout).strip()}")
    # The pin alone is solved here; whatever else git could not merge is the author's to read.
    left = [n for n in unmerged(ROOT) if n != PIN]
    if left:
        sys.exit("these conflict; solve them, `git add` them and run update again:\n" + listed(left))
    with open(os.path.join(ROOT, PIN), "w", encoding="utf-8") as fh:
        fh.write(pin + "\n")
    git("add", PIN)
    git("commit", "-q", "-m", f"Merge integration-ready {ready[:10]}")
    print(f"merged integration-ready {ready[:10]}; the suite is pinned at {pin[:10]}")


def fetch_tools(*what):
    return subprocess.run([sys.executable, os.path.join(ROOT, "scripts", "lil_tools_fetch.py"), *what],
                          cwd=ROOT).returncode


def builds():
    """Fetch what is offered.  What is not is built by the first check that needs it."""
    if fetch_tools("loft") == 0:
        fetch_tools()
    return 0


def record():
    return os.path.join(git("rev-parse", "--absolute-git-dir"), "loft-integration.json")


def ran(name, cmd, env):
    """Run one step in sight of the user: what `offer` tells of it, and what it printed."""
    print(f"== {name}", flush=True)
    begin, said = time.monotonic(), []
    with subprocess.Popen(cmd, cwd=ROOT, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                          errors="replace") as p:
        for line in p.stdout:
            print(line, end="", flush=True)
            said.append(line)
    return {"name": name, "ok": p.returncode == 0, "seconds": round(time.monotonic() - begin)}, "".join(said)


def rules_changed(d, old, new):
    """The rules whose cells differ between two suite commits, as `loft-suite run` selects them."""
    names = git("diff", "--name-only", "--diff-filter=AMR", old, new, "--", "rules", cwd=d).splitlines()
    return sorted({"@FR-" + n.rsplit("/", 2)[-2] for n in names if n.endswith(".loft") and n.count("/") >= 3})


def at_head():
    """What a check stands for: the commit, and the suite it pins."""
    return {"loft": commit_of("HEAD"), "suite": pin_of("HEAD")}


def compiled_by(said):
    """Which loft built the check tools of a `lil_check.py` run, by what it printed."""
    if re.search(r"^0 corpus programs changed", said, re.M):
        return "not used, no program changed"
    other = OTHER_LOFT.search(said)
    return f"built by the loft of {other[1]}, NOT by the loft of this commit" if other else "built by the loft of this commit"


def check(o):
    clean_or_stop()
    fetch()
    at, base = at_head(), git("merge-base", "HEAD", READY)
    if not holds(READY, "HEAD"):
        print("note: integration-ready has moved on since; `update` brings it in")
    if not o.loft and fetch_tools("loft"):
        sys.exit("the check needs the loft of this tree")
    loft = os.path.abspath(o.loft or os.path.join(ROOT, "target", "release", "loft"))
    d = suite_pin.ensure()
    env = {**os.environ, "LOFT_SUITE_DIR": d}
    script = lambda *path: [sys.executable, os.path.join(ROOT, *path)]
    steps = [ran("the changed files", script("scripts", "after.py") + ["join", "--since", base], env)]
    tools = "not used, the queue runs the programs"
    if o.all:
        rules = rules_changed(d, pin_of(base), at["suite"])
        if rules:
            steps.append(ran("the changed suite rules", [sys.executable, os.path.join(d, "loft-suite"), "run", "--loft",
                                                         loft, "--mode", "both-c", "--exact", *rules], env))
        steps.append(ran("the walks the compiler proves", script("scripts", "walk_census.py") + ["--base", base],
                         {**env, "LOFT_BIN": loft}))
        steps.append(ran("loft in loft", script("selfhost", "bench", "lil_check.py") + ["--loft", loft, "--changed", base], env))
        tools = compiled_by(steps[-1][1])
    if at_head() != at or changed(ROOT):
        sys.exit("the tree was changed during the check: nothing is kept of it")
    got = {**at, "base": base, "tools": tools, "steps": [s for s, _ in steps]}
    with open(record(), "w", encoding="utf-8") as fh:
        json.dump(got, fh, indent=1)
    red = [s["name"] for s in got["steps"] if not s["ok"]]
    print("red: " + ", ".join(red) if red else f"green on {at['loft'][:10]}; check tools: {got['tools']}")
    return 1 if red else 0


def checked(at):
    """The green check of `at`, or stop."""
    try:
        with open(record(), encoding="utf-8") as fh:
            got = json.load(fh)
    except (OSError, ValueError):
        sys.exit("nothing was checked here: run `scripts/integration.py check` first")
    if any(got[k] != at[k] for k in at):
        sys.exit(f"the last check was of {got['loft'][:10]}, not of {at['loft'][:10]}: run check again")
    red = [s["name"] for s in got["steps"] if not s["ok"]]
    if red:
        sys.exit("the check of this commit was red: " + ", ".join(red))
    return got


def pushed_suite_or_stop(pin):
    d = suite()
    if d is None:
        sys.exit("no suite checkout beside this tree (../loft-suite, or LOFT_SUITE_DIR)")
    git("fetch", "-q", "--prune", "origin", cwd=d)
    if commit_of(pin, d) is None or not git("branch", "-r", "--contains", pin, cwd=d):
        sys.exit(f"the pinned suite commit {pin[:10]} is not pushed")
    if own_suite(d, pin):
        clean_or_stop(d)
        more = git("rev-list", "--count", f"{pin}..HEAD", cwd=d)
        if more != "0":
            sys.exit(f"the suite branch {branch(d)} is {more} commits past the pin: pin its tip first")


def cells_of(ref, base):
    """The suite cells that `ref` carries itself since `base`: nobody has pushed them to loft-suite yet."""
    names = git("diff", "--name-only", "--diff-filter=AMR", base, ref, "--", CELLS).splitlines()
    return [n for n in names if n.endswith(".loft")]


def pushed(*spec):
    """Push, and say whether GitHub took it."""
    p = subprocess.run(["git", "push", "-q", "origin", *spec], cwd=ROOT, capture_output=True, text=True)
    if p.returncode and not re.search(r"\b403\b|denied|rejected|declined", p.stderr):
        sys.exit(f"git push: {p.stderr.strip()}")
    return p.returncode == 0


def start_queue(name):
    """Move the branch that starts the queue: to integration's tree, or to this one while integration
    has no queue yet."""
    fetch()
    tip = INTEGRATION if git("cat-file", "-e", f"{INTEGRATION}:{QUEUE_WORKFLOW}", ok=True) is not None else "HEAD"
    commit = git("commit-tree", f"{tip}^{{tree}}", "-p", tip, "-m", f"Queue: {name} is offered")
    print("the queue is started" if pushed(f"+{commit}:refs/heads/{QUEUE}") else
          "the queue was not started: GitHub refused the push that starts it; the next offer starts it")


def offer(o):
    clean_or_stop()
    at, own = at_head(), branch()
    name = o.name or own or sys.exit("not on a branch: name the offer with --as NAME")
    if o.name and o.name != own:
        if not pushed(f"+HEAD:{KEEP}/{name}"):
            sys.exit(f"GitHub refused {KEEP}/{name}: offer from the branch of this session")
    else:
        theirs = git("ls-remote", "origin", f"refs/heads/{name}").split("\t")[0]
        if theirs != at["loft"]:
            sys.exit(f"{name} is not pushed: origin has {theirs[:10] or 'no such branch'}, this is {at['loft'][:10]}")
    pushed_suite_or_stop(at["suite"])
    got = checked(at)
    log = git("log", "--format=%B", f"{got['base']}..HEAD")
    issues = {int(n) for line in re.findall(r"^(?:Fixes|Refs)\b.*$", log, re.M) for n in re.findall(r"#(\d+)", line)}
    lines = [f"Offer {name} at {at['loft'][:10]}", "", *([o.note, ""] if o.note else []),
             f"Loft: {at['loft']}", f"Suite: {at['suite']}", f"Base: {got['base']}",
             f"Issues: {' '.join(f'#{n}' for n in sorted(issues)) or 'none named'}", f"Tools: {got['tools']}",
             *(f"Ran: {s['name']}, green in {s['seconds']} s" for s in got["steps"]),
             *(f"Cell: {n}" for n in cells_of("HEAD", got["base"]))]
    commit = git("commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "\n".join(lines))
    print("\n".join(lines))
    if pushed(f"+{commit}:{OFFERS}/{name}"):
        start_queue(name)
    elif name != own:
        sys.exit(f"GitHub refused {OFFERS}/{name}: offer from the branch of this session")
    else:
        # The branch moves with it: the offer is its tip, and the next commit goes on from there.
        git("merge", "-q", "--ff-only", commit)
        git("push", "-q", "origin", f"HEAD:refs/heads/{name}")
        print(f"GitHub refused {OFFERS}/{name}, so the offer is the tip of the branch {name}; its push starts the queue")
    return 0


def field(body, key):
    m = re.search(rf"^{key}: (.+)$", body, re.M)
    return m[1].strip() if m else ""


def fetch_offers():
    git("fetch", "-q", "--prune", "origin", f"+{OFFERS}/*:{OFFERS}/*", f"+{ANSWERS}/*:{ANSWERS}/*",
        "+refs/heads/*:refs/remotes/origin/*")


def offered():
    """Every offer, the oldest first: those under `refs/offers/`, and those that are the tip of a branch."""
    rows = git("for-each-ref", "--format=%(refname)%09%(objectname)%09%(committerdate:unix)%09%(contents:subject)",
               OFFERS, "refs/remotes/origin").splitlines()
    found = {}
    for ref, commit, when, subject in (r.split("\t", 3) for r in rows):
        head = "refs/remotes/origin/"
        name = ref[len(OFFERS) + 1:] if ref.startswith(OFFERS) else ref[len(head):]
        if ref.startswith(head) and not subject.startswith(f"Offer {name} at "):
            continue
        body = git("log", "-1", "--format=%B", commit)
        loft = field(body, "Loft")
        good = bool(re.fullmatch(r"[0-9a-f]{40}", loft)) and commit_of(loft) and commit_of(f"{commit}^") == loft
        x = {"name": name, "commit": commit, "when": int(when), "body": body, "loft": loft if good else None,
             "suite": pin_of(loft) if good else None, "cells": re.findall(r"^Cell: (.+)$", body, re.M)}
        if name not in found or found[name]["when"] < x["when"]:
            found[name] = x
    return sorted((x for x in found.values() if x["loft"]), key=lambda x: (x["when"], x["name"]))


def answer_of(x):
    """What the queue said of this offer, and nothing where it spoke of an earlier one of that name."""
    body = git("log", "-1", "--format=%B", f"{ANSWERS}/{x['name']}", ok=True) or ""
    if field(body, "Offer") != x["commit"]:
        return {}
    return {"State": field(body, "State"), "On": field(body, "On"), "Why": re.findall(r"^Why: (.+)$", body, re.M)}


def offers(o):
    fetch_offers()
    out = []
    for x in offered():
        has = [b.split("/", 1)[1] for b in (READY, INTEGRATION) if commit_of(b) and holds(x["loft"], b)]
        said = answer_of(x)
        out.append({"name": x["name"], "loft": x["loft"], "offer": x["commit"], "in": has[0] if has else "",
                    "state": said.get("State") or "waiting", "on": said.get("On", ""), "why": said.get("Why", []),
                    "cells": x["cells"]})
        if o.json:
            continue
        name, last = x["name"], out[-1]
        if has:
            print(f"{name}: {x['loft'][:10]}, {has[0]} has it")
            continue
        more = git("rev-list", "--count", "--no-merges", x["loft"], *([f"^{INTEGRATION}"] if commit_of(INTEGRATION) else []))
        on = f" (on integration {last['on'][:10]}{last['on'][40:]})" if last["on"] else ""
        print(f"{name}: {last['state']}{on}, {more} commits to join, offered {git('log', '-1', '--format=%cr', x['commit'])}")
        if last["why"]:
            print(listed(last["why"]))
        print(listed(line for line in x["body"].splitlines()[2:] if line))
    if o.json:
        print(json.dumps(out, indent=1))
    elif not out:
        print("nothing is offered")
    return 0


def gh(*args):
    p = subprocess.run(["gh", "api", *args], capture_output=True, text=True)
    if p.returncode:
        sys.exit(f"gh api {args[-1]}: {(p.stderr or p.stdout).strip()}\nintegration was not pushed")
    return p.stdout


def unfinished():
    """The runs of STOPPED on integration-ready that wait or go: `[(run id, workflow, its page)]`."""
    found = []
    for w in STOPPED:
        runs = json.loads(gh(f"repos/{REPO}/actions/workflows/{w}/runs?branch=integration-ready&per_page=50"))
        found += [(r["id"], w, r["html_url"]) for r in runs["workflow_runs"]
                  if r["status"] != "completed" and r["head_branch"] == "integration-ready"]
    return found


def stop_checks(why):
    """Stop them and wait until they have ended.  One that starts meanwhile is stopped too."""
    begin, asked, forced = time.monotonic(), set(), set()
    print(f"urgent: {why}")
    while going := unfinished():
        waited = time.monotonic() - begin
        if waited > GIVE_UP_AFTER:
            sys.exit("these do not end; integration was not pushed:\n" + listed(page for _, _, page in going))
        new = [r for r in going if r[0] not in asked]
        for run, w, page in new:
            gh("-X", "POST", f"repos/{REPO}/actions/runs/{run}/cancel")
            asked.add(run)
            print(f"stopped {w}  {page}", flush=True)
        for run, _, _ in going:
            if waited > FORCE_AFTER and run not in forced:
                gh("-X", "POST", f"repos/{REPO}/actions/runs/{run}/force-cancel")
                forced.add(run)
        if not new:
            time.sleep(10)
    if not asked:
        print("no checks and no round were waiting or going on integration-ready")


def carried_or_stop():
    """A fix pushed to `daily-pr` alone, or the commit it became on main, is lost to every later
    pass that does not hold it."""
    lost = [b for b in CARRIED if commit_of(f"origin/{b}") and not holds(f"origin/{b}", "HEAD")]
    for b in lost:
        names = git("log", "--format=%h %s", "--no-merges", f"HEAD..origin/{b}").splitlines()
        print(f"this commit lacks {len(names)} of the commits on {b}:")
        print(listed(names[:20] + ([f"and {len(names) - 20} more"] if len(names) > 20 else [])))
        print(f"  they come in with: git merge origin/{b}")
    if lost:
        sys.stdout.flush()
        sys.exit("integration was not pushed")


def push(o):
    if o.urgent is not None and not o.urgent.strip():
        sys.exit("say why it is urgent: push --urgent 'the reason'")
    clean_or_stop()
    # By pattern: `daily-pr` is gone once its pull request has merged, and a name that is not there
    # fails the fetch, where a pattern removes the local copy of it.
    git("fetch", "-q", "--prune", "origin",
        *(f"+refs/heads/{b}*:refs/remotes/origin/{b}*" for b in ("integration", *CARRIED)))
    head = commit_of("HEAD")
    if commit_of(INTEGRATION) == head:
        sys.exit("integration is at this commit already")
    if commit_of(INTEGRATION) and not holds(INTEGRATION, "HEAD"):
        sys.exit("integration has commits this one lacks: it only moves forward, so merge it first")
    carried_or_stop()
    if o.urgent is not None:
        stop_checks(" ".join(o.urgent.split()))
    git("push", "-q", "origin", f"{head}:refs/heads/integration")
    print(f"integration is at {head[:10]}")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="what", required=True)
    sub.add_parser("update").set_defaults(run=update)
    p = sub.add_parser("check")
    p.add_argument("--loft", help="this tree's loft (target/release/loft, fetched where it is offered)")
    p.add_argument("--all", action="store_true", help="run here what the queue runs too: the changed cells, programs and walks")
    p.set_defaults(run=check)
    p = sub.add_parser("offer")
    p.add_argument("--note", default="", help="what the joins should know")
    p.add_argument("--as", dest="name", metavar="NAME", help="offer HEAD under this name, kept as refs/keep/NAME")
    p.set_defaults(run=offer)
    p = sub.add_parser("offers")
    p.add_argument("--json", action="store_true", help="for a script")
    p.set_defaults(run=offers)
    p = sub.add_parser("push")
    p.add_argument("--urgent", metavar="WHY", help="stop the checks and the round on integration-ready first")
    p.set_defaults(run=push)
    o = ap.parse_args()
    return o.run(o)


if __name__ == "__main__":
    sys.exit(main())
