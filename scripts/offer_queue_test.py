#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`scripts/offer_queue.py` against stand-in repositories: no GitHub, no loft, no build.

    python3 scripts/offer_queue_test.py

The jobs of the workflow are played one after the other.  A program of the stand-in tree is a file
under `tests/`; it fails when it, or a file it names, holds the word `fault`."""
import glob
import json
import os
import re
import subprocess
import sys
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import integration_test  # noqa: E402
import offer_queue as q  # noqa: E402

# Says of each program what `lil_check.py` says.
CHECK = """import os, sys
def text(f):
    with open(f, encoding="utf-8") as fh:
        return fh.read()
red = 0
for n in sys.argv[1:]:
    read = [n] + text(n).split()
    if any(os.path.isfile(f) and "fault" in text(f) for f in read):
        red = 1
        print(f"FAIL\\t{n}\\tinterpreter: differs\\tcompiler: pass")
sys.exit(red)
"""

# Says of each stand-in test (`units/<name>`) what a test program of cargo says.
UNITS = """import os, sys
want = sys.argv[sys.argv.index("--exact") + 1:] if "--exact" in sys.argv else sorted(os.listdir("units"))
red = []
for n in want:
    if os.path.isfile(f"units/{n}"):
        with open(f"units/{n}", encoding="utf-8") as fh:
            bad = "fault" in fh.read()
        print(f"test {n} ... {'FAILED' if bad else 'ok'}")
        red += [n] if bad else []
if red:
    print("\\nfailures:\\n")
    for n in red:
        print(f"---- {n} stdout ----\\nthread '{n}' (7) panicked at tests/x.rs:1:2:\\n{n} answers 1\\nnote: run with\\n")
    print("\\nfailures:\\n    " + "\\n    ".join(red))
sys.exit(101 if red else 0)
"""


class Queue(unittest.TestCase):
    """`mine` is the checkout of the queue; the offers are made in `joins`."""

    commit, git, head, suite = (getattr(integration_test.Integration, n) for n in ("commit", "git", "head", "suite"))
    ready, cell = integration_test.Integration.ready, integration_test.Integration.cell

    def setUp(self):
        integration_test.Integration.setUp(self)
        files = {n: integration_test.read(os.path.join(HERE, n)) for n in ("offer_queue.py", "integration.py")}
        self.base = self.commit(self.joins, {**{f"scripts/{n}": t for n, t in files.items()}, "check.py": CHECK,
                                             "units.py": UNITS, "units/a_unit": "fine",
                                             "tests/old.loft": "a.txt", "selfhost/bench/lil_check.py": 'SLOW_PROGRAMS = {\n}\n'})
        self.ready()
        self.git(self.mine, "fetch", "-q")
        self.git(self.mine, "checkout", "-q", "-B", "agent", "origin/integration")
        self.dir, self.when = os.path.join(self.tmp, "batch"), 1700000000
        self.parts = lambda: glob.glob(os.path.join(self.dir, "first", "*"))

    def offer(self, name, files, pin=None, cells=(), base=None):
        """An offer of `files` on `base`, a minute after the last one."""
        self.when += 60
        with mock.patch.dict(self.env, {"GIT_COMMITTER_DATE": f"{self.when} +0000"}):
            self.git(self.joins, "checkout", "-q", "--detach", base or self.base)
            loft = self.commit(self.joins, {**files, **({"tests/loft-suite.pin": pin + "\n"} if pin else {})}, name)
            body = "\n".join([f"Offer {name} at {loft[:10]}", "", f"Loft: {loft}", *(f"Cell: {c}" for c in cells)])
            made = self.git(self.joins, "commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", body)
            self.git(self.joins, "push", "-q", "origin", f"+{made}:refs/offers/{name}")
        return made

    def q(self, *args, cwd=None):
        p = subprocess.run([sys.executable, os.path.join(self.mine, "scripts", "offer_queue.py"), *args],
                           env=self.env, cwd=cwd or self.mine, capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
        return p.stdout

    def told(self, said, key):
        return next(line.split("=", 1)[1] for line in said.splitlines() if line.startswith(key + "="))

    def machine(self, d, name):
        """A checkout of integration that has taken the batch in `d`."""
        at = os.path.join(self.tmp, name)
        self.git(self.tmp, "clone", "-q", f"{self.tmp}/loft.git", at)
        self.q("take", d, cwd=at)
        return at

    def programs(self, d, to, name):
        """One machine runs the programs, for all parts."""
        at = self.machine(d, name)
        there = sorted(os.path.relpath(f, at) for f in glob.glob(os.path.join(at, "tests", "*.loft")))
        for k in range(q.PARTS):
            self.q("run", "--out", os.path.join(to, f"programs-{k}.json"), "--", sys.executable, "check.py", *there[k::q.PARTS], cwd=at)
        if self.told(self.q("due", d, "--out", os.path.join(to, "due.json"), cwd=at), "due") == "yes":
            self.q("run", "--tests", "--out", os.path.join(to, "tests.json"), "--", sys.executable, "units.py", cwd=at)

    def play(self):
        """The whole queue; the answers as `offers` reads them."""
        suite = self.suite("mine")
        self.git(suite, "fetch", "-q")
        out = self.q("batch", "--out", self.dir, "--suite", suite)
        if self.told(out, "go") == "yes":
            self.programs(self.dir, os.path.join(self.dir, "first"), "first")
            said = self.q("sort", self.dir)
            if self.told(said, "red") == "yes":
                for a in json.loads(self.told(said, "alone")):
                    d = os.path.join(self.tmp, f"d{a['nr']}")
                    self.q("batch", "--out", d, "--suite", suite, "--only", a["name"])
                    at, out = self.machine(d, f"m{a['nr']}"), os.path.join(self.dir, "alone", f"{a['nr']}.json")
                    self.q("run", "--out", out, "--programs", os.path.join(self.dir, "programs.txt"), "--", sys.executable, "check.py", cwd=at)
                    if integration_test.read(os.path.join(self.dir, "tests.txt")):
                        self.q("run", "--out", out, "--tests", os.path.join(self.dir, "tests.txt"), "--", sys.executable, "units.py", cwd=at)
                said = self.q("blame", self.dir)
                if self.told(said, "again") == "yes":
                    again = os.path.join(self.dir, "again")
                    self.q("batch", "--out", again, "--suite", suite, "--only", *json.loads(self.told(said, "rest")))
                    self.programs(again, os.path.join(self.dir, "rest"), "again")
        self.q("answer", self.dir)
        p = subprocess.run([sys.executable, os.path.join(self.mine, "scripts", "integration.py"), "offers", "--json"],
                           env=self.env, capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, p.stderr)
        return {x["name"]: x for x in json.loads(p.stdout)}

    def states(self, got):
        return {n: x["state"] for n, x in got.items()}

    def test_one_of_three_with_a_fault_is_refused_by_name_and_program(self):
        self.offer("good", {"tests/good.loft": "b.txt", "b.txt": "b"})
        self.offer("bad", {"a.txt": "fault"})
        self.offer("fine", {"tests/fine.loft": "c.txt", "c.txt": "c"})
        got = self.play()
        self.assertEqual(self.states(got), {"good": "checked", "bad": "refused", "fine": "checked"})
        self.assertEqual(got["bad"]["why"], ["tests/old.loft: interpreter: differs; compiler: pass"])
        self.assertEqual(got["good"]["on"], f"{self.base} with good, fine")

    def test_a_green_batch_is_checked_at_once(self):
        self.offer("one", {"b.txt": "b"})
        self.offer("two", {"c.txt": "c"})
        self.assertEqual(self.states(self.play()), {"one": "checked", "two": "checked"})
        self.assertFalse(os.path.isdir(os.path.join(self.dir, "alone")))

    def test_what_is_answered_is_not_checked_again_until_it_is_offered_again(self):
        self.offer("one", {"b.txt": "b"})
        self.play()
        batch = lambda: q.read(self.dir, "batch.json")["offers"]
        self.q("batch", "--out", self.dir, "--suite", self.suite("mine"))
        self.assertEqual(batch(), [])
        self.offer("one", {"b.txt": "better"})
        self.q("batch", "--out", self.dir, "--suite", self.suite("mine"))
        self.assertEqual([x["name"] for x in batch()], ["one"])

    def test_a_conflict_with_an_older_offer_waits(self):
        self.offer("second", {"b.txt": "mine"})
        self.offer("third", {"b.txt": "other"})
        got = self.play()
        self.assertEqual(self.states(got), {"second": "checked", "third": "waiting"})
        self.assertEqual(got["third"]["why"], ["conflicts with what goes before it in b.txt"])

    def test_each_passes_alone_and_they_fail_together(self):
        self.offer("one", {"tests/new.loft": "x.txt"})
        self.offer("two", {"x.txt": "fault"})
        got = self.play()
        self.assertEqual(self.states(got), {"one": "checked", "two": "waiting"})
        self.assertIn("passes alone, fails with one: tests/new.loft", got["two"]["why"][0])

    def test_a_red_test_of_loft_names_its_offer_beside_a_red_program(self):
        self.offer("good", {"b.txt": "b"})
        self.offer("unit", {"units/a_unit": "fault"})
        self.offer("program", {"a.txt": "fault"})
        got = self.play()
        self.assertEqual(self.states(got), {"good": "checked", "unit": "refused", "program": "refused"})
        self.assertEqual(got["unit"]["why"], [f"{q.TESTS} a_unit: a_unit answers 1"])
        self.assertEqual(got["program"]["why"], ["tests/old.loft: interpreter: differs; compiler: pass"])

    def test_the_tests_of_loft_run_only_where_the_batch_reaches_them(self):
        self.offer("text", {"doc/a.md": "a", "selfhost/a.loft": "a", "tests/a_test.rs": "a"})
        self.assertEqual(self.states(self.play()), {"text": "checked"})
        self.assertIsNone(q.read(os.path.join(self.dir, "first"), "due.json"))

    def test_tests_that_did_not_end_leave_the_offer_waiting(self):
        d = os.path.join(self.tmp, "parts")
        for k in range(q.PARTS):
            q.keep(d, f"programs-{k}.json", {"failed": {}, "missed": [], "broke": ""})
        self.assertEqual(q.together(d)["missed"], [])
        q.keep(d, "due.json", {"failed": {}, "missed": [], "broke": ""})
        self.assertEqual(q.together(d)["missed"], [q.TESTS])

    def test_what_integration_fails_itself_is_held_against_nobody(self):
        self.base = self.commit(self.joins, {"a.txt": "fault"})
        self.ready("integration")
        self.offer("one", {"b.txt": "b"})
        self.offer("two", {"tests/new.loft": "x.txt", "x.txt": "fault"})
        got = self.play()
        self.assertEqual(self.states(got), {"one": "checked", "two": "refused"})
        self.assertEqual(len(got["two"]["why"]), 1)

    def test_the_suites_of_the_batch_are_joined(self):
        pins = []
        for n in ("a", "b"):
            self.git(self.suite("joins"), "checkout", "-q", "-B", n, "origin/main")
            pins.append(self.commit(self.suite("joins"), {f"rules/heap/B-{n}/{n}.loft": n}))
            self.git(self.suite("joins"), "push", "-q", "origin", n)
            self.offer(n, {f"{n}.txt": n}, pin=pins[-1])
        self.play()
        at = os.path.join(self.tmp, "first", "loft-suite")
        self.assertTrue(all(os.path.isfile(os.path.join(at, "rules", "heap", f"B-{n}", f"{n}.loft")) for n in "ab"))

    def test_an_offer_that_adds_a_holdout_is_refused(self):
        self.offer("slow", {"selfhost/bench/lil_check.py": 'SLOW_PROGRAMS = {\n    "tests/old.loft":\n        "slow",\n}\n'})
        got = self.play()
        self.assertEqual((got["slow"]["state"], got["slow"]["why"]), ("refused", ["the check would leave out tests/old.loft"]))

    def test_cells_of_a_cloud_session_are_named(self):
        self.offer("cloud", {"b.txt": "b"}, cells=["suite-cells/rules/heap/B-New/x.loft"])
        got = self.play()["cloud"]
        self.assertEqual(got["state"], "checked")
        self.assertIn("not in loft-suite, so not checked: suite-cells/rules/heap/B-New/x.loft", got["why"][0])


class Parts(unittest.TestCase):
    def test_what_a_check_says(self):
        got = q.found_in(["FAIL\ta.loft\tinterpreter: x\tcompiler: y\n", "NOT REACHED\tb.loft\tover\n"], 1)
        self.assertEqual(got, {"failed": {"a.loft": "interpreter: x; compiler: y"}, "missed": ["b.loft"], "broke": ""})
        self.assertEqual(q.found_in(["fine\n", "\n", "lil_elab: does not build\n"], 1)["broke"], "fine | lil_elab: does not build")
        self.assertEqual(q.found_in(["3 of 3 pass\n"], 0), {"failed": {}, "missed": [], "broke": ""})


    def test_what_a_test_program_says(self):
        got = q.tests_in(["test one ... FAILED\n", "test two ... ok\n", "---- one stdout ----\n",
                          "thread 'one' (3) panicked at tests/x.rs:1:2:\n", "left: 1\n", "failures:\n", "    one\n"], 101)
        self.assertEqual(got["failed"], {f"{q.TESTS} one": "left: 1"})
        self.assertEqual(q.tests_in(["  Compiling loft\n", "error[E0425]: no `x`\n", "done\n"], 101)["failed"], {q.TESTS: "error[E0425]: no `x`"})
        self.assertEqual(q.tests_in(["test two ... ok\n"], 0)["failed"], {})


class Gate(unittest.TestCase):
    def gate(self, runs, jobs=(), pulls=False):
        def gh(args, **_):
            path = args[-1]
            status = path.split("status=")[1].split("&")[0] if "status=" in path else ""
            mine = [r for r in runs if r["status"] == status and ("event=pull_request" in path) == (r["event"] == "pull_request")]
            return mock.Mock(returncode=0, stderr="", stdout=json.dumps({"jobs": list(jobs)} if "/jobs" in path else {"workflow_runs": mine}))
        with mock.patch.object(q.subprocess, "run", gh), mock.patch("builtins.print"):
            return q.gate(mock.Mock(pulls=pulls))

    def run_(self, event, status="in_progress", path=".github/workflows/ci.yml"):
        return {"id": 1, "name": "x", "event": event, "status": status, "path": path, "head_branch": "b", "html_url": "u"}

    def test_it_waits_for_a_pull_request_and_for_integration(self):
        self.assertEqual(self.gate([]), 0)
        self.assertEqual(self.gate([self.run_("pull_request", "queued")]), 1)
        self.assertEqual(self.gate([self.run_("pull_request", path=".github/workflows/close-plans.yml")]), 0)
        self.assertEqual(self.gate([self.run_("push")]), 1)
        self.assertEqual(self.gate([self.run_("push")], pulls=True), 0)
        self.assertEqual(self.gate([self.run_("pull_request")], pulls=True), 1)

    def test_the_job_that_wakes_the_queue_is_not_waited_for(self):
        jobs = [{"name": "loft", "status": "completed"}, {"name": q.WAKES, "status": "in_progress"}]
        self.assertEqual(self.gate([self.run_("push")], jobs), 0)
        self.assertEqual(self.gate([self.run_("push")], [{"name": "loft", "status": "queued"}, jobs[1]]), 1)


class Workflow(unittest.TestCase):
    def test_no_stage_takes_more_than_six_machines(self):
        read = lambda n: integration_test.read(os.path.join(HERE, "..", ".github", "workflows", n))
        most = [int(n) for f in ("offer-queue.yml", "offer-batch.yml") for n in re.findall(r"max-parallel: .*?(\d+)(?: }})?$", read(f), re.M)]
        self.assertTrue(most and max(most) <= 6)
        # The tests of loft are a seventh job beside the programs only where these keep to five.
        self.assertIn("tools == '[]' && needs.loft.outputs.tests == 'yes' && 5 || 6 }}", read("offer-batch.yml"))
        self.assertEqual(len(most), sum(read(f).count("matrix:") for f in ("offer-queue.yml", "offer-batch.yml")))
        self.assertIn(f"part: {list(range(q.PARTS))}", read("offer-batch.yml"))
        self.assertIn(f"name: {q.WAKES}", read("tools-build.yml"))


if __name__ == "__main__":
    unittest.main()
