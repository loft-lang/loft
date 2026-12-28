#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`pass_tests.py plan`: the whole set where it must be, no machine for nothing, and no step of
`after.py` left out.  Run: python3 scripts/pass_tests_test.py"""
import contextlib
import io
import json
import os
import re
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import after
import ci_shards
import pass_tests


def step(name, cmd=""):
    return after.Step(name, cmd, "", "B")


class Plan(unittest.TestCase):
    def plan(self, steps, pick=("( binary(btree) ) and not test(x)", "subjects store"), base=("b" * 40, None)):
        """The outputs `plan --github` writes for these steps."""
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(
                os.environ, GITHUB_OUTPUT=f"{d}/out", GITHUB_STEP_SUMMARY=f"{d}/sum"), \
                mock.patch.object(pass_tests, "base_of", lambda since: base), \
                mock.patch.object(pass_tests, "steps_of", lambda b: steps), \
                mock.patch.object(after, "tests_pick", lambda b: pick), \
                mock.patch("sys.argv", ["pass_tests.py", "plan", "--github"]), \
                contextlib.redirect_stdout(io.StringIO()):
            pass_tests.main()
            out = dict(l.split("=", 1) for l in Path(d, "out").read_text(encoding="utf-8").splitlines())
        return json.loads(out["legs"]), out["pins"]

    def test_nothing_changed_takes_no_machine(self):
        self.assertEqual(self.plan([]), ([], "no"))

    def test_a_small_choice_takes_one(self):
        legs, pins = self.plan([step("tests")])
        self.assertEqual([(l["leg"], l["args"], l["what"]) for l in legs], [("1/1", "--test btree", "subjects store")])
        self.assertEqual(pins, "no")

    def test_the_drop_gate_the_census_and_the_pins_come_with_their_steps(self):
        legs, pins = self.plan([step("tests", "test(/^platform_census::/)"), step("ownership-drop-gate"),
                                step("allocation pins")])
        self.assertEqual(legs[0]["args"], "--test btree --lib --test ownership_drop_gate")
        self.assertEqual(pins, "yes")

    def test_without_a_green_commit_every_binary_runs_once(self):
        legs, pins = self.plan([], base=("b" * 40, "no commit before it was green"))
        self.assertEqual((len(legs), pins), (pass_tests.MOST, "yes"))
        flags = " ".join(l["args"] for l in legs)
        for b in set(ci_shards.all_binaries()) - ci_shards.excluded_binaries() - pass_tests.OWN_JOB:
            self.assertEqual(f" {flags} ".count(f" {ci_shards.target_flag(b)} "), 1, b)

    def test_a_change_of_code_runs_the_heavy_binaries_and_the_corpus(self):
        flags = " ".join(l["args"] for l in self.plan([step("tests"), step("cargo check")])[0])
        for b in {"btree", "native"} | ci_shards.heavy_of_a_push():
            self.assertEqual(f" {flags} ".count(f" --test {b} "), 1, b)

    def test_a_step_no_job_answers_is_red(self):
        with self.assertRaisesRegex(SystemExit, "a new check"):
            self.plan([step("tests"), step("a new check")])

    def test_every_answer_names_a_job(self):
        jobs = self.jobs("tools-build.yml") | self.jobs("ready-checks.yml")
        self.assertLessEqual(set(pass_tests.ANSWERED.values()), jobs)

    def jobs(self, name):
        text = (after.ROOT / ".github/workflows" / name).read_text(encoding="utf-8")
        return set(re.findall(r"^  ([a-z][a-z-]*):$", text.split("\njobs:\n")[1], re.M))

    def test_no_check_runs_on_integration_and_on_ready(self):
        self.assertEqual(self.jobs("tools-build.yml") & self.jobs("ready-checks.yml"), {"timings"})


class Windows(unittest.TestCase):
    """The one Windows machine: what the change names first, and in turn every other binary."""

    def names(self):
        return sorted(set(ci_shards.all_binaries()) - ci_shards.excluded_binaries())

    def test_the_binaries_the_change_names_go_first(self):
        named = ["btree", "c_emit"]
        for turn in range(4):
            flags = pass_tests.windows_leg(self.names(), named, turn)[0]
            self.assertTrue({"btree", "c_emit"} <= set(flags.replace("--test ", "").split()), turn)

    def test_what_does_not_fit_is_named_and_comes_up_later(self):
        names, seen = self.names(), set()
        for turn in range(3 * pass_tests.MOST):
            flags, secs, left = pass_tests.windows_leg(names, [], turn)
            self.assertLessEqual(secs, pass_tests.WINDOWS_SECONDS)
            self.assertEqual(len(flags.replace("--test ", "").replace("--bin ", "").split()), len(names) - len(left))
            seen |= set(names) - set(left)
        self.assertEqual(seen, set(names))
        self.assertIn(f"{len(left)} of the {len(names)}", pass_tests.windows_left(names, left))

    def test_a_small_choice_leaves_nothing_out(self):
        self.assertEqual(pass_tests.windows_leg(["btree"], ["btree"], 7)[2], [])
        self.assertEqual(pass_tests.windows_left(["btree"], []), "")


class Base(unittest.TestCase):
    """From which commit the change is measured: HEAD~1 and HEAD~2 stand for ready commits."""

    def base(self, green):
        with mock.patch.object(pass_tests, "green_commits", lambda: green):
            return pass_tests.base_of(None)

    def setUp(self):
        self.one, self.two = (pass_tests.git("rev-parse", r).stdout.strip() for r in ("HEAD~1", "HEAD~2"))

    def test_the_newest_green_ancestor(self):
        self.assertEqual(self.base(["0" * 40, self.one, self.two]), (self.one, None))
        # The checks of HEAD~1 were red, so it is not among the green ones: its change is tested again.
        self.assertEqual(self.base([self.two]), (self.two, None))

    def test_none_and_no_answer_take_the_whole_set(self):
        self.assertIn("no commit", self.base([])[1])
        self.assertIn("does not say", self.base(None)[1])


if __name__ == "__main__":
    unittest.main()
