#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The curation of the tests: what counts as a duplicate, what a combined cell must keep, and which
part of a large rule is next.  Needs the language suite's checkout (its runner), and no loft.

    scripts/suite_curate_test.py
"""
import contextlib
import datetime
import io
import os
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import suite_curate as c  # noqa: E402

CASES = "fn one() -> integer { 1 }\n\nfn test_a() {\n  assert(one() == 1, \"one: {one()}\");\n}\n"


class Files(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.dir = d.name

    def file(self, name, text):
        path = os.path.join(self.dir, name + ".loft")
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)
        return path

    def quiet(self, call, *args, **more):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            return call(*args, **more), out.getvalue()


class Apart(Files):
    """Two programs with equal code are a duplicate only when nothing around the code differs."""

    def why(self, a, b):
        return c.apart(self.file("a", a), self.file("b", b))

    def test_equal_programs_are_a_candidate(self):
        self.assertIsNone(self.why("// one\n" + CASES, "// other\n" + CASES))
        # A switch named in prose sets nothing.
        self.assertIsNone(self.why("// the `@ARMED: LOFT_NO_X=1` form is elsewhere\n" + CASES, CASES))

    def test_another_way_of_running_is_apart(self):
        for line in ("@ARMED: LOFT_NO_X=1", "@STORE_LIMIT: 9", "@LIMIT: 9", "@ARGS: --width 32"):
            self.assertIn("run with other", self.why(f"// {line}\n" + CASES, CASES), line)

    def test_a_refusal_and_a_file_without_tests_are_apart(self):
        self.assertIn("expects a refusal", self.why("// @EXPECT_ERROR: no\n" + CASES, CASES))
        self.assertIn("no test", self.why("pub fn one() -> integer { 1 }\n", CASES))

    def test_the_order_is_the_subject_only_under_its_rule(self):
        a, b = CASES.split("\n\n")
        turned = b + "\n" + a + "\n"
        self.assertIsNone(self.why(CASES, turned))
        self.assertIn("order", self.why("// @FR-F-Order\n" + CASES, "// @FR-F-Order\n" + turned))


class Combine(Files):
    OLD = ("// @catches: LOFT_NO_X+LOFT_NO_Y — a leak\n// @falsified-at: 0123456789 — by hand\n"
           "fn test_a() {\n  assert(f(\"a)\") == 1, \"m\");\n  assert(g() == 2, \"n\");\n}\n")

    def test_a_merge_keeps_all_and_a_rename_is_no_loss(self):
        new = self.OLD.replace("test_a", "test_s2_a").replace("g()", "s2_g()")
        self.assertEqual(c.lost({"old": self.OLD}, new, ""), [])

    def test_what_is_gone_is_named(self):
        new = "fn test_a() {\n  assert(f(\"a)\") == 1, \"m\");\n}\n"
        self.assertEqual(c.lost({"old": self.OLD}, new, ""),
                         ['old: assert(g() == 2, "n")', "old: the receipt 0123456789",
                          "old: @catches: LOFT_NO_X+LOFT_NO_Y"])
        said = c.lost({"old": self.OLD}, new, 'Replaced: assert(g() == 2, "n") — the loop over every g')
        self.assertEqual(said, ["old: the receipt 0123456789", "old: @catches: LOFT_NO_X+LOFT_NO_Y"])
        self.assertEqual(c.lost({"old": "// @EXPECT_ERROR: no such\n"}, CASES, ""), ["old: @EXPECT_ERROR: no such"])

    def test_the_same_assertion_in_two_cells_counts_twice(self):
        olds = {"a": CASES, "b": CASES}
        said = c.lost(olds, CASES, "")
        self.assertEqual(said, ['a: assert(one() == 1, "one: {one()}") (2 times, now 1)'])
        self.assertEqual(c.lost(olds, CASES + CASES, ""), [])
        self.assertEqual(c.lost(olds, CASES, 'Replaced: assert(one() == 1, "one: {one()}") — once is enough'), [])

    def proves(self, passed, verdicts, message=""):
        """New and old cells `n`, `a`, `b` with these passing functions and loft-in-loft verdicts."""
        cells = {k: self.file(k, f"fn test_{k}() {{\n}}\n") for k in "nab"}
        by_name = lambda path: os.path.basename(path)[0]  # noqa: E731
        with mock.patch.object(c, "run_cell", lambda p, *_: (0, f"test result: ok. {passed[by_name(p)]} passed")), \
                mock.patch.object(c, "halves", lambda ps: verdicts and {p: verdicts[by_name(p)] for p in ps}):
            return self.quiet(c.proves_as_much, cells["n"], [cells["a"], cells["b"]], message)[0]

    def test_a_merge_proves_as_much_as_the_old_cells(self):
        both, half, none = (True, True), (True, False), (False, False)
        agreed = {"n": both, "a": both, "b": both}
        self.assertTrue(self.proves({"n": 3, "a": 1, "b": 2}, agreed))
        self.assertFalse(self.proves({"n": 2, "a": 1, "b": 2}, agreed))
        self.assertTrue(self.proves({"n": 2, "a": 1, "b": 2}, agreed, "Replaced: test_a — the loop"))
        self.assertFalse(self.proves({"n": 2, "a": 1, "b": 2}, agreed, "Replaced: test_z — the loop"))
        self.assertFalse(self.proves({"n": 3, "a": 1, "b": 2}, {**agreed, "n": half}))
        self.assertFalse(self.proves({"n": 3, "a": 1, "b": 2}, {"n": half, "a": both, "b": half}))
        self.assertTrue(self.proves({"n": 3, "a": 1, "b": 2}, {"n": half, "a": half, "b": none}))
        self.assertFalse(self.proves({"n": 3, "a": 1, "b": 2}, None))

    def test_the_verdicts_are_read_per_half(self):
        cells = ["/x/rules/h/Big/a.loft", "/x/rules/h/Big/b.loft"]
        said = ("FAIL\tloft-suite/rules/h/Big/b.loft\tinterpreter: agree\tcompiler: refused no\n"
                "1 of 2 program(s) pass both halves; 1 unexpected failure(s), 0 known failing, 0 newly fixed\n")
        with mock.patch.object(c.subprocess, "run") as run:
            run.return_value = mock.Mock(stdout=said, stderr="", returncode=1)
            self.assertEqual(c.halves(cells), {cells[0]: (True, True), cells[1]: (True, False)})
            run.return_value = mock.Mock(stdout="", stderr="no tools", returncode=1)
            self.assertIsNone(self.quiet(c.halves, cells)[0])

    def test_cells_run_differently_are_not_combined(self):
        a, b = self.file("a", CASES), self.file("b", "// @ARMED: LOFT_NO_X=1\n" + CASES)
        self.assertFalse(self.quiet(c.run_alike, [a, b])[0])
        self.assertTrue(self.quiet(c.run_alike, [a, a])[0])

    def caught(self, answers):
        cell = self.file("new", self.OLD)
        with mock.patch.object(c, "loft_bin", lambda: sys.executable), \
                mock.patch.object(c, "run_cell", lambda _cell, mode, env: (answers(mode, env), "")):
            return self.quiet(c.still_caught, cell, [self.OLD])

    def test_a_switch_must_still_fail_the_combined_cell(self):
        self.assertTrue(self.caught(lambda _, env: "LOFT_NO_X" in env and "LOFT_NO_Y" in env)[0])
        self.assertTrue(self.caught(lambda mode, env: "LOFT_NO_X" in env and mode == "--native-c")[0])
        good, said = self.caught(lambda _mode, _env: 0)
        self.assertFalse(good)
        self.assertIn("LOFT_NO_X+LOFT_NO_Y: the merged cell passes with it", said)
        self.assertFalse(self.caught(lambda _mode, _env: 1)[0])

    def test_a_cell_runs_with_what_its_header_sets(self):
        cell = self.file("a", "// @ARMED: LOFT_NO_X=1\n// @STORE_LIMIT: 9\n" + CASES)
        with mock.patch.object(c.subprocess, "run") as run:
            run.return_value = mock.Mock(stdout="", stderr="", returncode=0)
            c.run_cell(cell, "--interpret")
        env = run.call_args.kwargs["env"]
        self.assertEqual((env["LOFT_NO_X"], env["LOFT_STORE_LIMIT"]), ("1", "9"))


class Land(Files):
    """`land` in a stand-in suite without a remote: what it refuses leaves the old cells in place."""

    def land(self, old, new, message="combined"):
        cells = os.path.join(self.dir, "rules", "h", "Big")
        os.makedirs(cells)
        runner = c.suite_runner()
        for name, text in {"one": old, "two": CASES}.items():
            self.file(os.path.join("rules", "h", "Big", name), text)
        real = subprocess.run

        def git(*args):
            real(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args], cwd=self.dir, check=True,
                 capture_output=True)
        git("init", "-q")
        git("add", "-A")
        git("commit", "-q", "-m", "cells")
        self.file(os.path.join("rules", "h", "Big", "new"), new)
        with mock.patch.dict(os.environ, LOFT_SUITE_DIR=self.dir), mock.patch.object(c, "_RUNNER", runner), \
                mock.patch.object(c, "cells_of", side_effect=AssertionError("got past the checks")):
            code, said = self.quiet(c.land, "Big", "h/Big", "new", ["one", "two"], message)
        self.assertEqual(sorted(os.listdir(cells)), ["new.loft", "one.loft", "two.loft"])
        self.assertEqual(code, 1)
        return said

    def test_cells_that_run_differently(self):
        self.assertIn("one.loft: LOFT_NO_X=1", self.land("// @ARMED: LOFT_NO_X=1\n" + CASES, CASES))

    def test_a_lost_assertion(self):
        old = CASES.replace("== 1", "== 2").replace("test_a", "test_b")
        said = self.land(old, CASES)
        self.assertIn('one: assert(one() == 2, "one: {one()}")', said)
        self.assertIn("Replaced: ", said)


class Parts(Files):
    """A large rule is read in parts, and no cell twice."""

    def setUp(self):
        super().setUp()
        big = [f"suite:rules/h/Big/{n}.loft" for n in "abcd"]
        met = [f"suite:rules/h/Met/{n}.loft" for n in "ef"]
        guard = {"Big": [(f, 1) for f in big + met], "Met": [(f, 1) for f in met + big[:2]], "Rare": [(big[1], 1)]}
        ledger = {"Big": ["Big", "h", "curated", "2", "2026-12-01", ""]}
        for name, value in (("guard", lambda: guard), ("rel", lambda p: p), ("read_ledger", lambda: ledger),
                            ("defined", lambda: {"Big": "h", "Met": "h", "Rare": "h"}),
                            ("PARTS", os.path.join(self.dir, "parts.tsv"))):
            p = mock.patch.object(c, name, value)
            p.start()
            self.addCleanup(p.stop)
        self.guard = guard

    def names(self):
        return {k: [os.path.basename(x)[0] for x in v] for k, v in c.parts_of("Big").items()}

    def test_a_part_that_was_read_does_not_come_back(self):
        self.assertEqual(self.names(), {"Met": ["a", "b", "e", "f"], "alone": ["c", "d"]})
        self.assertEqual(self.quiet(c.done_part, "Big", "Met", "two combined")[0], 0)
        self.assertEqual(self.names(), {"alone": ["c", "d"]})
        # A new cell of that part does.
        self.guard["Big"].append(("suite:rules/h/Met/g.loft", 1))
        self.assertEqual(self.names()["Met"], ["g"])
        rule, date, part, note, cells = c.read_parts()[0]
        self.assertEqual((rule, date, part, note, len(cells)),
                         ("Big", datetime.date.today().isoformat(), "Met", "two combined", 4))

    def test_a_part_needs_its_name_and_a_note(self):
        self.assertEqual(self.quiet(c.done_part, "Big", "Rare", "x")[0], 1)
        self.assertEqual(self.quiet(c.done_part, "Big", "Met", " ")[0], 1)
        self.assertEqual(c.read_parts(), [])

    def test_the_last_part_says_to_close_the_rule(self):
        self.assertIn("close the rule", self.quiet(c.done_part, "Big", "Met,alone", "all read")[1])


if __name__ == "__main__":
    unittest.main()
