#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`scripts/integration.py` against stand-in repositories: no GitHub, no loft, no build.

    python3 scripts/integration_test.py

Two bare repositories stand for loft and its suite on GitHub.  `joins` is the checkout of the agent
that moves `integration-ready`, `mine` an agent's own.  The scripts that check and fetch are
stand-ins that write their arguments to a log."""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
STUB = """import os, sys
with open(os.environ["LOG"], "a", encoding="utf-8") as fh:
    fh.write(" ".join([os.path.basename(sys.argv[0]), *sys.argv[1:]]) + "\\n")
name = os.path.basename(sys.argv[0]).split(".")[0].replace("-", "_").upper()
print(os.environ.get("SAY_" + name, ""))
if os.environ.get("TOUCH_" + name):
    open(os.environ["TOUCH_" + name], "a", encoding="utf-8").write("edited")
sys.exit(int(os.environ.get("EXIT_" + name, "0")))
"""

# A `gh api` over the runs in $RUNS; a run it is asked to cancel has ended.
GH = """import json, os, re, sys
if os.environ.get("GH_FAILS"):
    sys.exit("HTTP 502")
runs, path = json.load(open(os.environ["RUNS"], encoding="utf-8")), sys.argv[-1]
log = open(os.environ["LOG"], "a", encoding="utf-8")
if "POST" in sys.argv:
    run, how = re.search(r"runs/(\\d+)/([\\w-]+)$", path).groups()
    log.write(f"{run} {how}\\n")
    next(r for r in runs if r["id"] == int(run))["status"] = "completed"
    json.dump(runs, open(os.environ["RUNS"], "w", encoding="utf-8"))
else:
    w = re.search(r"workflows/([\\w.-]+)/runs", path)[1]
    log.write(f"list {w}\\n")
    # Every branch's: the script has to choose by itself too.
    print(json.dumps({"workflow_runs": [r for r in runs if r["workflow"] == w]}))
"""


def read(path):
    with open(path, encoding="utf-8") as fh:
        return fh.read()


class Integration(unittest.TestCase):
    def setUp(self):
        self.tmp = os.path.realpath(tempfile.mkdtemp(prefix="integration-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.log = os.path.join(self.tmp, "log")
        who = {"NAME": "t", "EMAIL": "t@example.com"}
        self.env = {**{k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "LOFT_"))}, "LOG": self.log,
                    **{f"GIT_{r}_{k}": v for r in ("AUTHOR", "COMMITTER") for k, v in who.items()},
                    "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
        self.mine, self.joins = (os.path.join(self.tmp, d, "loft") for d in ("mine", "joins"))
        for name in ("loft", "loft-suite"):
            self.git(self.tmp, "init", "-q", "--bare", "-b", "main", f"{name}.git")
            for who in ("mine", "joins"):
                self.git(self.tmp, "clone", "-q", f"{self.tmp}/{name}.git", f"{who}/{name}")
        self.commit(self.suite("joins"), {"loft-suite": STUB, "rules/heap/B-Copy/one.loft": "1"})
        self.git(self.suite("joins"), "push", "-q", "origin", "HEAD:main")
        files = {f"scripts/{n}": read(os.path.join(HERE, n)) for n in ("integration.py", "suite_pin.py")}
        files.update({n: STUB for n in ("scripts/after.py", "scripts/lil_tools_fetch.py", "scripts/walk_census.py", "selfhost/bench/lil_check.py")})
        self.commit(self.joins, {**files, ".gitignore": "__pycache__\n", "a.txt": "a\n",
                                 "tests/loft-suite.pin": self.head(self.suite("joins")) + "\n"})
        self.ready()
        for d in (self.mine, self.suite("mine")):
            self.git(d, "fetch", "-q")
        self.git(self.suite("mine"), "checkout", "-q", "-b", "agent", "origin/main")
        self.git(self.mine, "checkout", "-q", "-b", "agent", "origin/integration")

    def suite(self, who):
        return os.path.join(self.tmp, who, "loft-suite")

    def git(self, d, *args):
        p = subprocess.run(["git", *args], cwd=d, env=self.env, capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, f"{args}: {p.stdout}{p.stderr}")
        return p.stdout.strip()

    def head(self, d):
        return self.git(d, "rev-parse", "HEAD")

    def commit(self, d, files, message="work"):
        for name, text in files.items():
            os.makedirs(os.path.dirname(os.path.join(d, name)), exist_ok=True)
            with open(os.path.join(d, name), "w", encoding="utf-8") as fh:
                fh.write(text)
        self.git(d, "add", "-A")
        self.git(d, "commit", "-q", "-m", message)
        return self.head(d)

    def ready(self, *branches):
        for b in branches or ("integration", "integration-ready"):
            self.git(self.joins, "push", "-q", "origin", f"HEAD:refs/heads/{b}")

    def cell(self, who, name, push=True):
        """A new cell in the suite of `who`, pinned by its loft."""
        sha = self.commit(self.suite(who), {f"rules/{name}.loft": name})
        self.commit(os.path.join(self.tmp, who, "loft"), {"tests/loft-suite.pin": sha + "\n"})
        if push:
            self.git(self.suite(who), "push", "-q", "origin", f"HEAD:refs/heads/{who}")
        return sha

    def pin(self):
        return read(os.path.join(self.mine, "tests", "loft-suite.pin")).strip()

    def run_(self, *args, code=0, say="", **env):
        p = subprocess.run([sys.executable, os.path.join(self.mine, "scripts", "integration.py"), *args],
                           env={**self.env, **env}, capture_output=True, text=True)
        said = p.stdout + p.stderr
        self.assertEqual(p.returncode, code, said)
        self.assertIn(say, said)
        return said

    def logged(self):
        return read(self.log).splitlines() if os.path.exists(self.log) else []

    # ── update ──

    def test_without_integration_ready_nothing_moves(self):
        self.git(self.joins, "push", "-q", "origin", ":refs/heads/integration-ready")
        before = self.head(self.mine)
        self.run_("update", code=3, say="does not exist yet")
        self.assertEqual((self.head(self.mine), self.logged()), (before, []))

    def test_uncommitted_changes_stop_it(self):
        self.commit(self.joins, {"b.txt": "b\n"})
        self.ready()
        before = self.head(self.mine)
        with open(os.path.join(self.mine, "a.txt"), "a", encoding="utf-8") as fh:
            fh.write("mine\n")
        self.run_("update", code=1, say="  a.txt")
        self.assertEqual(self.head(self.mine), before)

    def test_a_branch_without_work_moves_forward(self):
        sha = self.commit(self.joins, {"b.txt": "b\n"})
        self.ready()
        self.run_("update")
        self.assertEqual(self.head(self.mine), sha)
        self.assertEqual(self.logged(), ["lil_tools_fetch.py loft", "lil_tools_fetch.py"])
        self.run_("update", say="already")

    def test_only_ready_is_merged_not_integration(self):
        sha = self.commit(self.joins, {"b.txt": "b\n"})
        self.ready("integration")
        self.run_("update", say="already")
        self.assertNotEqual(self.head(self.mine), sha)

    def test_work_is_merged_and_keeps_its_commits(self):
        mine = self.commit(self.mine, {"c.txt": "c\n"})
        theirs = self.commit(self.joins, {"b.txt": "b\n"})
        self.ready()
        self.run_("update")
        self.assertEqual(self.git(self.mine, "log", "-1", "--format=%P").split(), [mine, theirs])

    def test_no_tools_are_asked_for_without_their_loft(self):
        self.run_("update", EXIT_LIL_TOOLS_FETCH="3")
        self.assertEqual(self.logged(), ["lil_tools_fetch.py loft"])

    def test_the_newer_pin_wins(self):
        self.commit(self.mine, {"c.txt": "c\n"})
        theirs = self.cell("joins", "heap/B-Move/two")
        self.ready()
        self.run_("update")
        self.assertEqual((self.pin(), self.head(self.suite("mine"))), (theirs, theirs))

    def test_two_pins_become_the_merge_of_the_suites(self):
        mine, theirs = self.cell("mine", "heap/B-Mine/a"), self.cell("joins", "heap/B-Theirs/b")
        self.ready()
        self.run_("update")
        suite = self.suite("mine")
        self.assertEqual(self.pin(), self.head(suite))
        self.assertEqual(self.git(suite, "log", "-1", "--format=%P").split(), [mine, theirs])
        self.assertEqual(self.git(self.mine, "status", "--porcelain"), "")

    def test_cells_of_ones_own_on_no_branch_stop_it(self):
        self.cell("mine", "heap/B-Mine/a")
        self.git(self.suite("mine"), "checkout", "-q", "--detach")
        self.cell("joins", "heap/B-Theirs/b")
        self.ready()
        before = self.head(self.mine)
        self.run_("update", code=1, say="switch -c")
        self.assertEqual((self.head(self.mine), self.git(self.mine, "status", "--porcelain")), (before, ""))

    def test_a_suite_checkout_of_another_is_left_alone(self):
        self.git(self.suite("mine"), "checkout", "-q", "main")
        before = self.head(self.suite("mine"))
        theirs = self.cell("joins", "heap/B-Theirs/b")
        self.ready()
        self.run_("update")
        self.assertEqual((self.pin(), self.head(self.suite("mine"))), (theirs, before))

    def test_any_other_conflict_stops_with_the_list_and_goes_on_after(self):
        self.cell("mine", "heap/B-Mine/a")
        self.commit(self.mine, {"a.txt": "mine\n"})
        self.cell("joins", "heap/B-Theirs/b")
        self.commit(self.joins, {"a.txt": "theirs\n"})
        self.ready()
        said = self.run_("update", code=1, say="  a.txt")
        self.assertNotIn("loft-suite.pin", said)
        self.run_("update", code=1, say="  a.txt")
        with open(os.path.join(self.mine, "a.txt"), "w", encoding="utf-8") as fh:
            fh.write("both\n")
        self.git(self.mine, "add", "a.txt")
        self.run_("update", say="merged integration-ready")
        self.assertEqual(self.pin(), self.head(self.suite("mine")))
        self.assertEqual(self.git(self.mine, "show", "HEAD:a.txt"), "both")
        self.assertEqual(len(self.git(self.mine, "log", "-1", "--format=%P").split()), 2)

    def test_a_conflict_between_the_suites_leaves_loft_alone(self):
        self.cell("mine", "heap/B-Same/a")
        self.commit(self.suite("joins"), {"rules/heap/B-Same/a.loft": "theirs"})
        self.cell("joins", "heap/B-Theirs/b")
        self.ready()
        before = self.head(self.mine)
        self.run_("update", code=1, say="  rules/heap/B-Same/a.loft")
        self.assertEqual((self.head(self.mine), self.git(self.mine, "status", "--porcelain")), (before, ""))
        self.run_("update", code=1, say="commit it there")
        self.commit(self.suite("mine"), {"rules/heap/B-Same/a.loft": "both"})
        self.run_("update", say="merged integration-ready")
        self.assertEqual(self.pin(), self.head(self.suite("mine")))

    # ── check and offer ──

    def work(self):
        """Two commits and a cell, pushed."""
        self.cell("mine", "heap/B-Mine/a")
        self.commit(self.mine, {"c.txt": "c\n"}, "Repair it\n\nFixes #12\nRefs #7, #9\n\nsee #99")
        self.git(self.mine, "push", "-q", "origin", "agent")

    def ref(self):
        return self.git(self.tmp + "/loft.git", "for-each-ref", "--format=%(refname)", "refs/offers")

    def test_a_check_runs_what_changed_since_integration_ready(self):
        base = self.head(self.mine)
        self.work()
        self.run_("check", say="green on")
        self.assertEqual(self.logged(), ["lil_tools_fetch.py loft", f"after.py join --since {base}"])
        os.remove(self.log)
        self.run_("check", "--all", say="green on")
        loft = os.path.join(self.mine, "target", "release", "loft")
        self.assertEqual(self.logged(), [
            "lil_tools_fetch.py loft", f"after.py join --since {base}",
            f"loft-suite run --loft {loft} --mode both-c --exact @FR-B-Mine", f"walk_census.py --changed {base}",
            f"lil_check.py --loft {loft} --changed {base}"])

    def test_an_offer_holds_both_commits_the_issues_and_the_runs(self):
        self.work()
        self.run_("check", "--all")
        self.run_("offer", "--note", "join it before the next")
        self.assertEqual(self.ref(), "refs/offers/agent")
        body = self.git(self.tmp + "/loft.git", "log", "-1", "--format=%B", "refs/offers/agent").splitlines()
        for line in (f"Loft: {self.head(self.mine)}", f"Suite: {self.pin()}", "Issues: #7 #9 #12",
                     "Tools: built by the loft of this commit", "join it before the next"):
            self.assertIn(line, body)
        self.assertEqual(sum(line.startswith("Ran: ") for line in body), 4)
        self.assertEqual(self.git(self.tmp + "/loft.git", "rev-parse", "refs/offers/agent^"), self.head(self.mine))

    def test_an_offer_says_that_its_loft_has_not_compiled_the_tools(self):
        self.work()
        self.run_("check", "--all", SAY_LIL_CHECK="check tools: built by the loft of abc123, your loft has not compiled them")
        self.run_("offer", say="Tools: built by the loft of abc123, NOT by the loft of this commit")
        self.run_("check", "--all", SAY_LIL_CHECK="0 corpus programs changed since x")
        self.run_("offer", say="Tools: not used, no program changed")

    def refused(self, say):
        self.run_("offer", code=1, say=say)
        self.assertEqual(self.ref(), "")

    def test_what_is_not_checked_is_not_offered(self):
        self.work()
        self.refused("nothing was checked")
        self.run_("check", "--all", code=1, say="red: loft in loft", EXIT_LIL_CHECK="1")
        self.refused("was red: loft in loft")
        self.run_("check")
        self.commit(self.mine, {"d.txt": "d\n"})
        self.git(self.mine, "push", "-q", "origin", "agent")
        self.refused("run check again")

    def test_each_red_step_is_red(self):
        self.work()
        for step in ("AFTER", "LOFT_SUITE", "WALK_CENSUS", "LIL_CHECK"):
            self.run_("check", "--all", code=1, say="red: ", **{"EXIT_" + step: "1"})

    def test_an_edit_during_the_check_voids_it(self):
        self.work()
        self.run_("check", code=1, say="changed during", TOUCH_AFTER=os.path.join(self.mine, "a.txt"))
        self.git(self.mine, "commit", "-qam", "edit")
        self.git(self.mine, "push", "-q", "origin", "agent")
        self.refused("nothing was checked")

    def test_what_is_not_pushed_is_not_offered(self):
        self.work()
        self.commit(self.mine, {"d.txt": "d\n"})
        self.run_("check")
        self.refused("agent is not pushed")

    def test_a_pin_that_is_not_pushed_is_not_offered(self):
        self.cell("mine", "heap/B-Mine/a", push=False)
        self.git(self.mine, "push", "-q", "origin", "agent")
        self.run_("check")
        self.refused("suite commit")

    def test_suite_work_past_the_pin_stops_the_offer(self):
        self.work()
        self.run_("check")
        with open(os.path.join(self.suite("mine"), "loft-suite"), "a", encoding="utf-8") as fh:
            fh.write("# edit\n")
        self.refused("uncommitted changes")
        self.commit(self.suite("mine"), {})
        self.refused("1 commits past the pin")

    def test_offers_tell_what_integration_has(self):
        self.run_("offers", say="nothing is offered")
        self.work()
        self.run_("check")
        self.run_("offer")
        self.run_("offers", say="agent: waiting, 2 commits to join")
        self.git(self.joins, "fetch", "-q")
        self.git(self.joins, "merge", "-q", "origin/agent")
        self.ready("integration")
        self.run_("offers", say="integration has it")
        self.ready()
        self.run_("offers", say="integration-ready has it")

    def test_a_second_offer_replaces_the_first(self):
        self.work()
        self.run_("check")
        self.run_("offer")
        sha = self.commit(self.mine, {"d.txt": "d\n"})
        self.git(self.mine, "push", "-q", "origin", "agent")
        self.run_("check")
        self.run_("offer")
        self.assertIn(f"  Loft: {sha}", self.run_("offers", say="agent: waiting, 3 commits").splitlines())

    def test_an_offer_starts_the_queue(self):
        self.work()
        self.run_("check")
        self.run_("offer", say="the queue is started")
        queue = lambda f: self.git(self.tmp + "/loft.git", "log", "-1", f"--format={f}", "offer-queue")
        self.assertEqual((queue("%s"), queue("%P")), ("Queue: agent is offered", self.head(self.mine)))
        # Once integration has the workflow, its tree is the one that starts it.
        self.commit(self.joins, {".github/workflows/offer-queue.yml": "on: push\n"})
        self.ready("integration")
        self.run_("offer")
        self.assertEqual(queue("%P"), self.head(self.joins))

    def test_a_worktree_without_a_branch_offers_under_a_name(self):
        self.work()
        self.git(self.mine, "checkout", "-q", "--detach")
        self.run_("check")
        self.refused("--as NAME")
        self.run_("offer", "--as", "a-cure")
        self.assertEqual(self.ref(), "refs/offers/a-cure")
        self.assertEqual(self.git(self.tmp + "/loft.git", "rev-parse", "refs/keep/a-cure"), self.head(self.mine))

    def own_branch_only(self):
        """GitHub takes nothing from this session but a push of its branch."""
        hook = os.path.join(self.tmp, "loft.git", "hooks", "update")
        with open(hook, "w", encoding="utf-8") as fh:
            fh.write('#!/bin/sh\n[ "$1" = refs/heads/agent ]\n')
        os.chmod(hook, 0o755)

    def test_a_session_that_pushes_its_branch_alone_offers_there(self):
        self.work()
        loft = self.commit(self.mine, {"suite-cells/rules/heap/B-New/x.loft": "x"})
        self.git(self.mine, "push", "-q", "origin", "agent")
        self.own_branch_only()
        self.run_("check")
        self.run_("offer", say="the offer is the tip of the branch agent")
        self.assertEqual((self.ref(), self.git(self.mine, "rev-parse", "HEAD^")), ("", loft))
        self.assertEqual(self.git(self.tmp + "/loft.git", "rev-parse", "agent"), self.head(self.mine))
        got = json.loads(self.run_("offers", "--json"))
        self.assertEqual([(x["name"], x["loft"], x["state"], x["cells"]) for x in got],
                         [("agent", loft, "waiting", ["suite-cells/rules/heap/B-New/x.loft"])])
        # A commit on top takes the offer back.
        self.commit(self.mine, {"d.txt": "d\n"})
        self.git(self.mine, "push", "-q", "origin", "agent")
        self.run_("offers", say="nothing is offered")

    def test_such_a_session_cannot_offer_under_another_name(self):
        self.work()
        self.own_branch_only()
        self.run_("check")
        self.run_("offer", "--as", "a-cure", code=1, say="offer from the branch of this session")


    # ── push ──

    RUNS = [(1, "ready-checks.yml", "integration-ready", "in_progress"), (2, "ready-checks.yml", "integration-ready", "completed"),
            (3, "ready-round.yml", "integration-ready", "queued"), (4, "ready-round.yml", "integration", "in_progress"),
            (5, "ci.yml", "daily-pr", "in_progress"), (6, "switch-ab.yml", "main", "in_progress"),
            (7, "tools-build.yml", "integration", "in_progress")]

    def push(self, *args, runs=RUNS, code=0, say="", **env):
        """`push` beside a GitHub with `runs`: what it asked to stop, and what it said."""
        d = os.path.join(self.tmp, "bin")
        os.makedirs(d, exist_ok=True)
        self.state = os.path.join(d, "runs.json")
        with open(self.state, "w", encoding="utf-8") as fh:
            json.dump([dict(zip(("id", "workflow", "head_branch", "status"), r), html_url=f"page-{r[0]}") for r in runs], fh)
        with open(os.path.join(d, "gh"), "w", encoding="utf-8") as fh:
            fh.write(f"#!{sys.executable}\n" + GH)
        os.chmod(os.path.join(d, "gh"), 0o755)
        self.commit(self.mine, {"c.txt": self.head(self.mine)})
        said = self.run_("push", *args, code=code, say=say, PATH=d + os.pathsep + os.environ["PATH"], RUNS=self.state, **env)
        return [l for l in self.logged() if "cancel" in l], said

    def integration(self):
        return self.git(self.mine, "ls-remote", "origin", "refs/heads/integration").split("\t")[0]

    def test_an_ordinary_push_stops_nothing(self):
        self.assertEqual(self.push()[0], [])
        self.assertEqual(self.integration(), self.head(self.mine))

    def test_an_urgent_push_stops_the_checks_and_the_round_and_nothing_else(self):
        stopped, said = self.push("--urgent", "loft does not start")
        self.assertEqual(stopped, ["1 cancel", "3 cancel"])
        self.assertIn("urgent: loft does not start\nstopped ready-checks.yml  page-1\nstopped ready-round.yml  page-3\n", said)
        self.assertEqual(self.integration(), self.head(self.mine))
        # When the branch moved, the stopped runs had ended.
        self.assertEqual(self.logged()[-1], "list ready-round.yml")

    def test_urgent_with_nothing_to_stop(self):
        self.push("--urgent", "a fix", runs=self.RUNS[3:], say="no checks and no round")
        self.assertEqual(self.integration(), self.head(self.mine))

    def test_without_a_reason_or_an_answer_nothing_is_stopped_or_pushed(self):
        before = self.integration()
        self.assertEqual(self.push("--urgent", " ", code=1, say="say why")[0], [])
        self.assertEqual(self.push("--urgent", code=2)[0], [])
        self.assertEqual(self.push("--urgent", "a fix", code=1, say="was not pushed", GH_FAILS="1")[0], [])
        self.assertEqual(self.integration(), before)

    def test_a_push_that_could_not_go_stops_nothing(self):
        self.commit(self.joins, {"b.txt": "b\n"})
        self.ready("integration")
        before = self.integration()
        self.assertEqual(self.push("--urgent", "a fix", code=1, say="only moves forward")[0], [])
        self.assertEqual(self.integration(), before)

    def lacks(self, branch):
        """`branch` gets a fix that no pass has: neither push goes, and nothing is stopped.  Merged
        as the refusal says, it goes."""
        before = self.integration()
        self.commit(self.joins, {"fix.txt": branch}, message=f"a fix on {branch}")
        self.ready(branch)
        said = self.push(code=1, say=f"this commit lacks 1 of the commits on {branch}:")[1]
        self.assertRegex(said, rf"  \w+ a fix on {branch}\n  they come in with: git merge origin/{branch}\n")
        self.assertEqual(self.push("--urgent", "a fix", code=1, say="integration was not pushed")[0], [])
        self.assertEqual(self.integration(), before)
        self.git(self.mine, "merge", "-q", f"origin/{branch}")
        self.push()
        self.assertEqual(self.integration(), self.head(self.mine))

    def test_a_push_without_the_fixes_of_the_daily_pr_is_refused(self):
        self.lacks("daily-pr")

    def test_a_push_without_main_is_refused(self):
        self.lacks("main")

    def test_a_daily_pr_that_merged_and_is_gone_refuses_nothing(self):
        self.commit(self.joins, {"fix.txt": "1"})
        self.ready("daily-pr")
        self.push(code=1, say="on daily-pr")
        self.git(self.joins, "push", "-q", "origin", ":refs/heads/daily-pr")
        self.push()
        self.assertEqual(self.integration(), self.head(self.mine))


if __name__ == "__main__":
    unittest.main()
