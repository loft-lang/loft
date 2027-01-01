#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Unit tests for `selfhost/bench/self_compile.py` (diff line reporting, not-run accounting, CLI)."""
import io
import os
import sys
import unittest
from contextlib import redirect_stdout

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import self_compile as sc  # noqa: E402


class SelfCompileUnitTests(unittest.TestCase):
    def test_first_diff_line_equal(self):
        self.assertIsNone(sc.first_diff_line("int a = 1;\nint b = 2;\n", "int a = 1;\nint b = 2;\n"))

    def test_first_diff_line_names_exact_line(self):
        got = sc.first_diff_line("l1\nl2\nrust_l3\nl4\n", "l1\nl2\nself_l3\nl4\n")
        self.assertEqual(got, (3, "rust_l3", "self_l3"))

    def test_first_diff_line_length_mismatch(self):
        got = sc.first_diff_line("l1\nl2\nextra\n", "l1\nl2\n")
        self.assertEqual(got, (3, "extra", "<EOF>"))

    def test_compare_pair_records_failure_and_line(self):
        failures = []
        buf = io.StringIO()
        with redirect_stdout(buf):
            ok = sc.compare_pair("01-integers", "tests/scripts/01-integers.loft", "a\nb\n", "a\nc\n", failures)
        self.assertFalse(ok)
        self.assertEqual(failures, ["01-integers (line 2)"])
        self.assertIn("first differing line 2", buf.getvalue())

    def test_finish_report_fails_on_missing_or_differing_and_prints_not_run(self):
        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = sc.finish_report("cgen", [("lil_elab(cgen)", 1.0, 128.0, 0)], [], ["cgen (--self: selfhost/front/cgen.loft) (pass --self)"], 0.0, False)
        self.assertEqual(rc, 0)
        self.assertIn("not run: cgen (--self: selfhost/front/cgen.loft) (pass --self)", buf.getvalue())

        buf2 = io.StringIO()
        with redirect_stdout(buf2):
            rc2 = sc.finish_report("cgen", [], [], ["slice-value (missing)"], 0.0, True)
        self.assertEqual(rc2, 2)
        self.assertIn("not run: slice-value (missing)", buf2.getvalue())

    def test_cli_accepts_each_tool_and_self_switch(self):
        for t in ("cgen", "lil_vm", "lil_middle", "lil_elab"):
            o = sc.parse_args([t, "--self"])
            self.assertEqual(o.tool, t)
            self.assertTrue(o.self_source)
            self.assertFalse(o.ship)


if __name__ == "__main__":
    unittest.main()
