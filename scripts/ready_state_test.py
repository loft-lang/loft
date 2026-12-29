#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`ready_state.py`: what never ran is named, and a red job says why.  Run: python3 scripts/ready_state_test.py"""
import unittest
from unittest import mock

import ready_state as st


def job(name, how, steps=("Set up job", "Build", "Complete job"), status="completed"):
    return {"id": abs(hash(name)) % 1000, "name": name, "conclusion": how, "status": status, "steps": [{"name": s} for s in steps]}


def run(how="success", sha="a" * 40, status="completed"):
    return {"id": 1, "path": ".github/workflows/ready-round.yml", "conclusion": how, "status": status, "head_sha": sha,
            "created_at": "2026-12-28T10:00:00Z", "html_url": "url", "check_suite_id": 2}


class Jobs(unittest.TestCase):
    def test_what_did_not_run_is_never_counted_green(self):
        green, red, going, untested = st.sorted_jobs([
            job("a", "success"), job("b", "failure"), job("c", None, status="queued"), job("d", "cancelled"), job("e", "skipped"),
            job("Test (windows-latest)", "success", ("Set up job", "Run echo \"daily\"", "Complete job"))])
        self.assertEqual((green, [j["name"] for j in red], going), (1, ["b"], ["c"]))
        self.assertEqual(untested, [("d", "stopped"), ("e", "skipped"), ("Test (windows-latest)", "a placeholder")])

    def test_a_job_skipped_beside_its_own_parts_is_not_named(self):
        jobs = [job("Test (linux)", "skipped"), job("Test (linux) [a]", "success"), job("Test (mac)", "skipped"), job("Test (mac) [a]", "cancelled")]
        self.assertEqual([n for n, _ in st.sorted_jobs(jobs)[3]], ["Test (mac)", "Test (mac) [a]"])

    def test_a_matrix_that_was_never_filled_in(self):
        self.assertEqual(st.plain("corpus (${{ matrix.shard }}/4)"), "corpus")
        self.assertEqual(st.plain("census (walks)"), "census (walks)")
        self.assertEqual(st.plain("matrix.name", ".github/workflows/ready-round.yml"), "sweeps")
        self.assertEqual(st.plain("matrix.name", "no/such.yml"), "matrix.name")


class Why(unittest.TestCase):
    def test_the_error_lines_of_the_step_that_ended_the_job(self):
        log = "\n".join(f"2026-12-28T10:00:00.0000000Z {l}" for l in (
            "##[endgroup]", "error: of a step that went on", "##[endgroup]", "Compiling", "\x1b[31merror: wrong\x1b[0m", "error: wrong", "x.c:1:2: error: too",
            "##[error]Process completed with exit code 1.", "error: after it"))
        self.assertEqual(st.why(log), ["error: wrong", "x.c:1:2: error: too"])
        self.assertEqual(st.why(log, 1), ["error: wrong"])

    def test_a_log_without_a_known_line_gives_its_last_ones(self):
        self.assertEqual(st.why("##[endgroup]\na\nb\nc\nd\n##[error]Process completed with exit code 1."), ["b", "c", "d"])
        self.assertEqual(st.why(""), ["its log says nothing"])


class Report(unittest.TestCase):
    def report(self, the_run, jobs, commit=None, notes=()):
        def ask(path):
            if "/jobs?" in path:
                return {"jobs": jobs}
            if "check-suites" in path:
                return {"check_runs": [{"id": 5, "output": {"annotations_count": len(notes)}}]}
            return [{"title": t, "message": m} for t, m in notes]
        with mock.patch.object(st, "ask", ask), mock.patch.object(st, "api", lambda p: "##[endgroup]\nerror: no 7\n##[error]Process completed"):
            return st.report("ready-round", the_run, commit)

    def test_a_run_on_an_older_commit_leaves_the_asked_one_untested(self):
        state, lines = self.report(run(), [job("a", "success")], commit="b" * 40)
        self.assertIn("NOT TESTED ready-round: has not run on bbbbbbbbbb", lines[0])
        self.assertIn("green", lines[1])
        self.assertNotIn("NOT TESTED", "".join(self.report(run(), [job("a", "success")], commit="a" * 40)[1]))

    def test_a_stopped_run_is_not_green(self):
        self.assertEqual(self.report(run("cancelled"), [job("a", "success"), job("b", "cancelled")])[0], "NOT TESTED")
        self.assertEqual(self.report(run("success"), [job("a", "skipped")])[0], "NOT TESTED")

    def test_a_red_job_that_only_reports_shows_as_that(self):
        state, lines = self.report(run("success"), [job("a", "failure"), job("b", "success")])
        self.assertEqual(state, "RED")
        self.assertIn("  red         a (only reports)", lines)
        self.assertIn("error: no 7", lines[-1])

    def test_jobs_that_say_the_same_stand_together(self):
        lines = self.report(run("failure"), [job("a 1/2", "failure"), job("a 2/2", "failure")])[1]
        self.assertIn("  red         a 1/2; a 2/2", lines)

    def test_what_a_job_says_it_left_out_is_said(self):
        lines = self.report(run(), [job("a", "success")], notes=[("NOT TESTED", "3 cells"), ("other", "x")])[1]
        self.assertEqual([l for l in lines if "NOT TESTED" in l], ["  NOT TESTED  3 cells"])


if __name__ == "__main__":
    unittest.main()
