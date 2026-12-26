#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""What `lil_check.py` leaves out and how it bounds a program; needs no tool and no loft.

  python3 selfhost/bench/lil_check_test.py
"""
import contextlib
import io
import os
import subprocess
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import lil_check  # noqa: E402


class SlowPrograms(unittest.TestCase):
    """What `lil_check.py --changed` leaves out."""

    def test_the_list_only_shrinks(self):
        """No program may join: one that is slow is a defect of the front end to cure."""
        self.assertLessEqual(set(lil_check.SLOW_PROGRAMS),
                             {"selfhost/tests/lifetime_report_test.loft", "selfhost/tests/op_names_test.loft"})
        for n, why in lil_check.SLOW_PROGRAMS.items():
            self.assertTrue(os.path.isfile(os.path.join(lil_check.ROOT, n)), f"{n}: gone, take it off the list")
            self.assertRegex(why, r"\d+ s\b", f"{n}: names no measured time")

    def test_what_is_left_out_is_said(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            kept = lil_check.leave_out_slow(["a.loft", *lil_check.SLOW_PROGRAMS])
        self.assertEqual(kept, ["a.loft"])
        for n in lil_check.SLOW_PROGRAMS:
            self.assertIn(f"NOT CHECKED\t{n}\t", out.getvalue())

    @unittest.skipUnless(sys.platform == "linux", "the bound is Linux's")
    def test_a_process_past_its_memory_fails_by_itself(self):
        """In a process of its own, since the bound stays on whoever sets it."""
        code = ("import subprocess, sys, lil_check; lil_check.bound_memory(); "
                "sys.exit(subprocess.run([sys.executable, '-c', 'bytearray(1 << 30)'], "
                "stderr=subprocess.DEVNULL).returncode)")
        for gib, rc in (("0.5", 1), ("4", 0), ("0", 0)):
            env = {**os.environ, "LOFT_CHECK_MEMORY": gib}
            p = subprocess.run([sys.executable, "-c", code], env=env, cwd=os.path.dirname(lil_check.__file__))
            self.assertEqual(p.returncode, rc, f"{gib} GiB")


if __name__ == "__main__":
    unittest.main()
