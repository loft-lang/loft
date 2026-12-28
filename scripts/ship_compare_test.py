#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""What `scripts/ship_compare.py` calls the same answer, and what its table says."""
import json
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ship_compare as s  # noqa: E402

RUN = ("run", "bench/x/bench.loft")


def row(step, count, ms, kib, key=RUN):
    return dict(zip(s.COLS, (*key, step, count, ms, kib)))


class Answers(unittest.TestCase):
    def test_a_time_a_program_measured_is_no_part_of_its_answer(self):
        one = "routine\titers\tus\tns_op\tpx\tns_px\thash\nfib\t20\t436\t21\t1\t21.0\tcb228\ntime: 4360ms sink=7\n"
        two = "routine\titers\tus\tns_op\tpx\tns_px\thash\nfib\t20\t999\t49\t1\t49.0\tcb228\ntime: 12ms sink=7\n"
        self.assertEqual(s.answer("run", 0, one), s.answer("run", 0, two))

    def test_another_value_or_exit_is_another_answer(self):
        self.assertNotEqual(s.answer("run", 0, "time: 1ms sink=7"), s.answer("run", 0, "time: 1ms sink=8"))
        self.assertNotEqual(s.answer("run", 0, "a"), s.answer("run", 1, "a"))

    def test_of_a_test_run_the_verdicts_count_and_not_the_notes(self):
        rust = "  Advice[x]: a note\n  ok    tests/a.loft  (2 fns: f, g)\n\ntest result: ok. 2 passed; 1 file  [rust]\n"
        loft = "  ok    /elsewhere/tests/a.loft  (2 fns: f, g)\n\ntest result: ok. 2 passed; 1 file  [other]\n"
        self.assertEqual(s.answer("tests", 0, rust), s.answer("tests", 0, loft))
        red = "  FAIL  tests/a.loft::g  —  assertion failed\n\ntest result: FAILED. 1 failed; 1 passed; 1 file\n"
        self.assertNotEqual(s.answer("tests", 0, rust), s.answer("tests", 1, red))


class Table(unittest.TestCase):
    ROWS = [row("rust", 100, 50, 10), row("lil_elab", 50, 40, 30), row("lil_middle", 50, 40, 20), row("lil_vm", 100, 20, 5)]

    def line(self, rows, wrong=None, missing=None, base=()):
        text = s.report(rows, wrong or {}, missing or {}, {}, base)
        return next(x for x in text.splitlines() if x.startswith("| run |"))

    def test_the_ratio_is_of_the_chain_by_instructions(self):
        self.assertIn("| 2.00 |", self.line(self.ROWS))

    def test_without_a_count_the_ratio_is_of_the_processor_time(self):
        text = self.line([{**r, "instructions": ""} for r in self.ROWS])
        self.assertIn("| – |", text)
        self.assertTrue(text.endswith("| 2.00 |"), text)

    def test_the_peak_is_the_highest_step_and_not_their_sum(self):
        self.assertEqual(s.cost(self.ROWS, lambda x: x != "rust")[2], 30)

    def test_a_chain_that_stopped_has_no_ratio(self):
        self.assertIn("not finished", self.line(self.ROWS[:3], {RUN: "lil_middle failed: x"}))

    def test_a_tool_that_was_not_built_is_told(self):
        text = s.report(self.ROWS[:1], {}, {"lil_elab": "out of memory"}, {}, [])
        self.assertIn("not compared", text)
        self.assertIn("`lil_elab`, out of memory", text)

    def test_the_change_against_an_earlier_table(self):
        before = [self.ROWS[0], row("lil_vm", 400, 1, 1)]
        self.assertTrue(self.line(self.ROWS, base=before).endswith("| 2.00 | 4.00 |"))

    def test_a_program_the_earlier_table_lacks_has_no_change(self):
        other = [row("rust", 1, 1, 1, ("c", "y"))]
        self.assertTrue(self.line(self.ROWS, base=other).endswith("| 2.00 | – |"))


class Handed(unittest.TestCase):
    def test_a_tool_without_a_build_is_missing_with_its_reason(self):
        with tempfile.TemporaryDirectory() as top:
            for t, about in (("lil_vm", {"commit": "a1", "cost": "9 s"}), ("cgen", {"commit": "a1", "cost": "5 s", "not built": "out of memory"})):
                os.mkdir(os.path.join(top, t))
                with open(os.path.join(top, t, "about.json"), "w", encoding="utf-8") as f:
                    json.dump({"tool": t, **about}, f)
                if "not built" not in about:
                    open(os.path.join(top, t, t), "w", encoding="utf-8").close()
            tools, missing, builds = s.handed(top)
        self.assertEqual((list(tools), builds), (["lil_vm"], {"lil_vm": "9 s (a1)"}))
        self.assertEqual(missing["cgen"], "out of memory; 5 s")
        self.assertEqual(missing["lil_elab"], "its build did not finish")


class Programs(unittest.TestCase):
    def test_every_program_is_there_and_its_work_is_known(self):
        self.assertTrue(s.programs())
        for work, prog in s.programs():
            self.assertIn(work, s.LAST)
            self.assertTrue(os.path.isfile(os.path.join(s.ROOT, prog)), prog)


if __name__ == "__main__":
    unittest.main()
