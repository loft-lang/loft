#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""What `scripts/ship_compare.py` calls the same answer, and what its table says; what
`scripts/lil_tools_fetch.py --ship` installs."""
import json
import os
import re
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import lil_tools_fetch as fetch  # noqa: E402
import ship_compare as s  # noqa: E402

RUN = ("run", "bench/x/bench.loft")


def row(step, count, ms, kib, key=RUN, way="whole"):
    return dict(zip(s.COLS, (*key, "rust" if step == "rust" else way, step, count, ms, kib)))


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

    def text(self, rows, wrong=None, missing=None, builds=None, base=(), ways=("whole",)):
        each = lambda given: {w: (given or {}).get(w, {}) for w in ways}
        return s.report(rows, wrong or {}, each(missing), each(builds), base)

    def line(self, rows, wrong=None, **more):
        return next(x for x in self.text(rows, wrong, **more).splitlines() if x.startswith("| run |"))

    def test_the_ratio_is_of_the_chain_by_instructions(self):
        self.assertIn("| 2.00 |", self.line(self.ROWS))

    def test_without_a_count_the_ratio_is_of_the_processor_time(self):
        text = self.line([{**r, "instructions": ""} for r in self.ROWS])
        self.assertIn("| – |", text)
        self.assertTrue(text.endswith("| 2.00 |"), text)

    def test_the_peak_is_the_highest_step_and_not_their_sum(self):
        self.assertEqual(s.cost(self.ROWS, "whole")[2], 30)

    def test_each_way_has_its_own_ratio(self):
        both = self.ROWS + [row("lil_elab", 100, 9, 9, way="files"), row("lil_vm", 200, 9, 9, way="files")]
        line = self.line(both, ways=("files", "whole"))
        self.assertIn("| 3.00 |", line)
        self.assertTrue(line.endswith("| 2.00 |"), line)
        self.assertIn("1 of 1 file by file, 1 of 1 whole", self.text(both, ways=("files", "whole")))

    def test_a_table_that_compares_nothing_says_so_first(self):
        first = lambda *a: self.text(*a).splitlines()[0]
        self.assertEqual(first(self.ROWS), "**Programs compared: 1 of 1 whole (`--ship`).**")
        self.assertIn(" 0 of 1 whole (`--ship`).**  The others", first(self.ROWS[:1]))
        self.assertIn(" 0 of 1 ", first(self.ROWS, {(*RUN, "whole"): "another answer"}))
        self.assertEqual([s.compared(x, {}, ["whole"])[1] for x in (self.ROWS, self.ROWS[:1], [])], [False, True, True])

    def test_a_chain_that_stopped_has_no_ratio(self):
        self.assertIn("not finished", self.line(self.ROWS[:3], {(*RUN, "whole"): "lil_middle failed: x"}))

    def test_a_program_that_answers_otherwise_has_no_ratio(self):
        line = self.line(self.ROWS, {(*RUN, "whole"): "another answer than the Rust loft"})
        self.assertTrue(line.endswith("| another answer |"), line)

    def test_the_first_error_says_why_it_answers_otherwise(self):
        out = "  FAIL  /x/a.loft  (parse errors)\n  Error: no such\n name at 1:2\n  Error: more\n"
        self.assertEqual(s.first_error(out, ""), "Error: no such")
        self.assertEqual(s.first_error("  FAIL  a.loft::g  —  assertion failed\n", ""), "FAIL a.loft::g — assertion failed")
        self.assertEqual(s.first_error("  ok  a.loft\n", "Advice: x\n"), "")

    def test_a_tool_that_was_not_built_is_told(self):
        text = self.text(self.ROWS[:1], missing={"whole": {"lil_elab": "out of memory"}})
        self.assertIn("not compared", text)
        self.assertIn("| `lil_elab` | `--ship`, in 16 units | **not built**, so not compared: out of memory |", text)
        self.assertIn("| `cgen` | whole (`--ship`) | 5 s |", self.text(self.ROWS[:1], builds={"whole": {"cgen": "5 s"}}))

    def test_only_a_whole_build_of_a_large_tool_has_its_units(self):
        with mock.patch.dict(os.environ, {}):
            units = lambda *a: s.tool_env("loft", *a).get("LOFT_C_UNITS")
            self.assertEqual([units("whole", "lil_elab"), units("whole", "cgen"), units("files", "lil_elab")], ["16", None, "1"])

    def test_the_change_against_an_earlier_table(self):
        before = [self.ROWS[0], row("lil_vm", 400, 1, 1)]
        self.assertTrue(self.line(self.ROWS, base=before).endswith("| 2.00 | 4.00 |"))

    def test_a_program_the_earlier_table_lacks_has_no_change(self):
        other = [row("rust", 1, 1, 1, ("c", "y")), row("cgen", 1, 1, 1, ("c", "y"))]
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


class Installed(unittest.TestCase):
    """`lil_tools_fetch.py --ship`: which run a tool is taken from, and what replaces what stood there."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.got, self.dest = (os.path.join(self.tmp.name, d) for d in ("got", "dest"))

    def tool(self, body, **about):
        there = os.path.join(self.got, "lil_vm")
        os.makedirs(there, exist_ok=True)
        with open(os.path.join(there, "about.json"), "w", encoding="utf-8") as f:
            json.dump({"tool": "lil_vm", "commit": "c1", "digest": "d", "cost": "1 s", **about}, f)
        exe = os.path.join(there, "lil_vm")
        if body is None:
            if os.path.exists(exe):
                os.unlink(exe)
            return
        with open(exe, "w", encoding="utf-8") as f:
            f.write(body)
        os.chmod(exe, 0o755)

    def test_the_newest_run_of_this_repositorys_branches_is_taken_per_tool(self):
        def run(nr, at, repo):
            return {"id": nr, "created_at": at, "head_sha": f"sha{nr}", "head_repository": repo and {"full_name": repo}}
        runs = [run(1, "2026-01-01", fetch.REPO), run(2, "2026-01-02", fetch.REPO),
                run(3, "2026-01-03", "someone/loft"), run(4, "2026-01-04", None)]
        one, two, gone = s.TOOLS[-1], s.TOOLS[-2], s.TOOLS[0]
        kept = {1: [one, two], 2: [two], 3: [one, two], 4: [one]}

        def api(path):
            if path.startswith("workflows/"):
                return {"workflow_runs": runs}
            nr = int(re.search(r"runs/(\d+)/", path)[1])
            self.assertIn(nr, (1, 2), "the artifacts of a fork are not even asked for")
            return {"artifacts": [{"name": f"ship-tool-{t}", "expired": False} for t in kept[nr]] + [{"name": f"ship-tool-{gone}", "expired": True}, {"name": "ship-loft", "expired": False}]}
        self.assertEqual(fetch._ship_runs(api), {two: (2, "sha2"), one: (1, "sha1")})

    @unittest.skipIf(os.name == "nt", "the stand-in tools are shell scripts")
    def test_a_tool_replaces_the_one_before_and_a_bad_one_does_not(self):
        at = os.path.join(self.dest, "lil_vm", "lil_vm")
        self.tool("#!/bin/sh\n# one\n")
        self.assertEqual(fetch._install_ship(self.got, "lil_vm", self.dest)["commit"], "c1")
        self.tool("#!/bin/sh\n# two\n")
        fetch._install_ship(self.got, "lil_vm", self.dest)
        for body, about, why in (("#!/bin/sh\nexit 1\n", {}, "does not start"), (None, {}, "no program"),
                                 (None, {"not built": "cc1: out of memory"}, "out of memory")):
            self.tool(body, **about)
            with self.assertRaisesRegex(fetch.Refused, why):
                fetch._install_ship(self.got, "lil_vm", self.dest)
            with open(at, encoding="utf-8") as f:
                self.assertIn("# two", f.read())
        self.assertEqual(os.listdir(self.dest), ["lil_vm"], "nothing half done is left")

    def test_no_check_looks_where_they_are(self):
        with open(fetch.scratch.__file__, encoding="utf-8") as f:
            self.assertNotIn("ship-tools", f.read())


if __name__ == "__main__":
    unittest.main()
