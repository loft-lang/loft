#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`scripts/ready_round.py` and `scripts/ready_overview.py`, with stand-ins for GitHub."""
import contextlib
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ready_overview as over  # noqa: E402
import ready_round as rnd  # noqa: E402


def quiet(fn, *args):
    text = io.StringIO()
    with contextlib.redirect_stdout(text), contextlib.redirect_stderr(text):
        got = fn(*args)
    return got, text.getvalue()


class Start(unittest.TestCase):
    def answer(self, by_status, code=0):
        def run(cmd, **_):
            status = re.search(r"status=(\w+)", cmd[2])[1]
            runs = [{"path": f".github/workflows/{w}.yml", "status": status, "name": w, "head_branch": "b", "html_url": "u"}
                    for w in by_status.get(status, [])]
            return subprocess.CompletedProcess(cmd, code, json.dumps({"workflow_runs": runs}), "HTTP 502")
        with mock.patch.object(rnd.subprocess, "run", run):
            return quiet(rnd.pr_runs, "o/r")

    def test_a_round_makes_way_for_a_pull_request(self):
        self.assertEqual(self.answer({})[0], 0)
        for status in rnd.OPEN:
            got, said = self.answer({status: ["ci"]})
            self.assertEqual(got, 1, status)
            self.assertIn("ci on b", said)

    def test_a_small_workflow_is_no_reason_and_no_answer_is_one(self):
        self.assertEqual(self.answer({"queued": ["close-plans"]})[0], 0)
        self.assertEqual(self.answer({}, code=1)[0], 1)


class Plan(unittest.TestCase):
    def test_each_program_is_one_the_nightly_checks(self):
        with open(rnd.HEALTH, encoding="utf-8") as f:
            text = f.read()
        for name in rnd.PROGRAMS:
            self.assertIn("/", rnd.repo_of(name, text)[0])
        with self.assertRaises(SystemExit):
            rnd.repo_of("no-such-program", text)

    def test_the_libraries_are_those_declared_and_all_they_need(self):
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(os.path.join(d, "lib", "a"))
            with open(os.path.join(d, "lib", "a", "loft.toml"), "w", encoding="utf-8") as f:
                f.write('[package]\nname = "a"\n[dependencies]\nx = ">=1"\nown = { path = "../own" }\nunchecked = ">=1"\n')
            names = rnd.declared(d)
        self.assertEqual(names, {"x", "unchecked"})
        packages = {"x": {"versions": {"1": {"deps": {"old": ""}}, "2": {"deps": {"y": ">=1"}}}},
                    "y": {"versions": {"1": {"deps": {"x": ">=1"}}}}, "z": {"versions": {"1": {}}}}
        legs = [{"name": "x", "version": "2"}, {"name": "y", "version": "1"}, {"name": "z", "version": "1"}]
        got, said = quiet(rnd.closure, names, packages, legs)
        self.assertEqual(got, ["x", "y"])
        self.assertIn("unchecked", said)


class Overview(unittest.TestCase):
    def test_what_an_issue_was_found_through(self):
        for body, want in (("Found-via: #12", {12}), ("**Found-via: #12, #13**", {12, 13}), ("Found-via: loft#12 and #13, whose", {12, 13}),
                           ("Found-via: #12 (as #99 was)", {12}), ("Found-via: loft-lang/loft-libs-world#81", set()),
                           ("found by hand, see #12", set()), (None, set())):
            self.assertEqual(over.via_of(body), want, body)

    def test_issues_are_followed_from_a_fixed_one_through_open_ones(self):
        body = lambda n: {"body": f"Found-via: #{n}"}
        issues = {4: body(3), 3: body(2), 2: body(1), 9: body(8), 5: body(1)}
        self.assertEqual(over.found_through({1, 5}, issues), {2: 1, 3: 2, 4: 3})

    def test_a_sha_that_is_not_mains_states_nothing(self):
        with mock.patch.object(over, "is_ancestor", lambda sha, main: sha == "abcdef1"):
            self.assertEqual(over.measured_on("Measured on main @ abcdef1, both.", "m"), "abcdef1")
            self.assertIsNone(over.measured_on("measured on main @ 1234567", "m"))
            self.assertIsNone(over.measured_on("measured on abcdef1", "m"))

    def test_a_round_on_an_older_commit_is_named_as_that(self):
        run = lambda sha, how: {"head_sha": sha, "conclusion": how, "status": "completed"}
        runs = [run("new", "cancelled"), run("off", "success"), run("old", "failure")]
        with mock.patch.object(over, "out", lambda *a, **k: json.dumps({"workflow_runs": runs})), \
             mock.patch.object(over, "is_ancestor", lambda a, b: a in ("old", "new")):
            mine, ran = over.runs_of("ready-round.yml", "new")
        self.assertIn("not run", over.say(mine))
        self.assertEqual((ran["head_sha"], over.say(ran)), ("old", "RED"))

    def test_only_green_checks_carry_a_pull_request(self):
        run = lambda how, state="completed": {"conclusion": how, "status": state, "html_url": "url"}
        self.assertIn("a pull request can be cut", over.verdict(run("success")))
        self.assertIn("not run", over.verdict(run("cancelled")))
        for other in (None, run("failure"), run("cancelled"), run("timed_out"), run(None, "in_progress")):
            self.assertIn("no pull request", over.verdict(other))

    def test_the_parts_of_a_round_add_up_and_a_missing_one_shows(self):
        got = over.measures("subject\tcount\tof\tpart\nprograms\t9\t10\t0/2\nprograms\t8\t10\t1/2\nprograms\t8\t10\t1/2\n"
                            "text\t5\t6\t1/2\ntime\t7.5\t\t\n")
        self.assertEqual([over.number(got.get(k)) for k in ("programs", "text", "time", "leaks")],
                         ["17 of 20", "5 of 6 (1 of 2 parts)", "7.5", "not measured"])

    def test_a_commits_pass_and_round_stand_together(self):
        names = [("1", "t", "pass-aaa-10-1.tar.gz"), ("2", "t", "pass-bbb-11-1.tar.gz"), ("3", "t", "round-aaa-12-1.tar.gz"),
                 ("4", "t", "pass-bbb-11-2.tar.gz")]
        self.assertEqual(over.by_commit(names), [("bbb", [("t", "pass-bbb-11-2.tar.gz")]),
                                                 ("aaa", [("t", "round-aaa-12-1.tar.gz"), ("t", "pass-aaa-10-1.tar.gz")])])


class Packages(unittest.TestCase):
    def test_every_job_in_the_container_keeps_its_packages_the_same_way(self):
        """These steps run before the checkout, so no action of the repository can hold them once."""
        found = []
        for name in ("ready-round", "ready-checks", "tools-build"):
            with open(os.path.join(HERE, "..", ".github", "workflows", f"{name}.yml"), encoding="utf-8") as fh:
                for job in re.split(r"\n(?=  [a-z][\w-]*:\n)", fh.read()):
                    if "container: ubuntu" in job:
                        packages = re.search(r"^      PACKAGES: .*$", job, re.M)
                        steps = job[job.index("    steps:\n"):job.index("      - uses: actions/checkout")]
                        self.assertIn("actions/cache/save", steps, name)
                        found.append((packages and packages[0], steps))
        self.assertEqual(len(found), 4)
        self.assertEqual(len(set(found)), 1)


if __name__ == "__main__":
    unittest.main()
