#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`pass_tests.py plan`: the whole set where it must be, no machine for nothing, and no step of
`after.py` left out.  Run: python3 scripts/pass_tests_test.py"""
import contextlib
import io
import json
import os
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

    def test_without_a_ready_commit_every_curated_binary_runs_once(self):
        legs, pins = self.plan([], base=("b" * 40, "origin/integration-ready does not exist"))
        self.assertEqual((len(legs), pins), (pass_tests.MOST, "yes"))
        flags = " ".join(l["args"] for l in legs)
        for b in set(ci_shards.all_binaries()) - ci_shards.heavy_of_a_push() - ci_shards.excluded_binaries() - pass_tests.OWN_JOB:
            self.assertEqual(f" {flags} ".count(f" {ci_shards.target_flag(b)} "), 1, b)
        for b in ci_shards.heavy_of_a_push():
            self.assertNotIn(f" --test {b} ", f" {flags} ")

    def test_a_step_no_job_answers_is_red(self):
        with self.assertRaisesRegex(SystemExit, "a new check"):
            self.plan([step("tests"), step("a new check")])

    def test_every_answer_names_a_job(self):
        text = (after.ROOT / ".github/workflows/tools-build.yml").read_text(encoding="utf-8")
        for job in set(pass_tests.ANSWERED.values()):
            self.assertIn(f"\n  {job}:\n", text)


if __name__ == "__main__":
    unittest.main()
