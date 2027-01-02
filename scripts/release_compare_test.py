#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`scripts/release_compare.py`, with shell scripts for the two binaries."""
import contextlib
import io
import os
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import release_compare as rc  # noqa: E402


class Compare(unittest.TestCase):
    def setUp(self):
        held = tempfile.TemporaryDirectory()
        self.addCleanup(held.cleanup)
        self.dir = held.name

    def file(self, name, text):
        path = os.path.join(self.dir, name)
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)
        return path

    def loft(self, name, body):
        path = self.file(name, "#!/bin/sh\n[ \"$1\" = --version ] && { echo loft 2001.2.3; exit; }\n"
                               "for p; do :; done\n" + body)
        os.chmod(path, 0o755)
        return path

    def run_it(self, old, new, src="fn main() {}\n", known="", more=()):
        prog = self.file("p.loft", src)
        said = io.StringIO()
        args = ["x", "--old", self.loft("old", old), "--new", self.loft("new", new), *more, prog]
        with mock.patch.object(sys, "argv", args), mock.patch.object(rc, "KNOWN", self.file("known", known.replace("P", prog))), \
                mock.patch.dict(os.environ, {"GITHUB_STEP_SUMMARY": ""}), contextlib.redirect_stdout(said):
            with self.assertRaises(SystemExit) as end:
                rc.main()
        return end.exception.code, said.getvalue()

    def test_another_answer_is_reported_with_both(self):
        code, said = self.run_it("echo a; echo 6 8", "echo a; echo 51 8")
        self.assertEqual(code, 1)
        self.assertIn("from line 2:\n    2001.2.3: 6 8\n    now: 51 8", said)

    def test_another_exit_code_is_reported(self):
        code, said = self.run_it("echo a", "echo a; exit 3")
        self.assertEqual(code, 1)
        self.assertIn("exit code 3 now", said)

    def test_a_change_on_purpose_is_quiet_for_its_release_alone(self):
        code, said = self.run_it("echo 1", "echo 2", known="2001.2.3\tP\twhy\n")
        self.assertEqual(code, 0)
        self.assertIn("1 changed on purpose", said)
        self.assertEqual(self.run_it("echo 1", "echo 2", known="2001.1.0\tP\twhy\n")[0], 1)

    def test_a_program_that_is_not_steady_is_no_change(self):
        code, said = self.run_it("echo $$", "echo $$; date +%N")
        self.assertNotEqual(code, 1, said)

    def test_what_was_never_right_says_nothing_and_nothing_right_is_no_green(self):
        self.assertIn("no program was right", str(self.run_it("exit 1", "echo 1")[0]))
        self.assertIn("no program was right", str(self.run_it("echo 1", "echo 2", "// @EXPECT_ERROR: x\nfn main() {}\n")[0]))

    def test_the_release_reads_a_copy_without_the_marks(self):
        code, said = self.run_it('grep -c "#test" "$p"; true', 'grep -c "#test" "$p"; true', "#test\nfn main() {}\n")
        self.assertEqual(code, 1)
        self.assertIn("2001.2.3: 0", said)
        self.assertIn("now: 1", said)

    def test_more_stores_left_behind_are_a_change_and_fewer_are_none(self):
        def left(n):
            return f"echo a; echo 'Warning: {n} stores not freed at program exit: R' >&2"
        code, said = self.run_it(left(1), left(3))
        self.assertEqual(code, 1)
        self.assertIn("stores left behind: 1 on 2001.2.3, 3 now", said)
        self.assertEqual(self.run_it(left(3), left(1))[0], 0)

    def test_a_file_whose_tests_left_stores_on_the_release_is_still_compared(self):
        tests = "fn test_a() {}\n"
        fails = '[ -n "$LOFT_LEAK_CHECK" ] && exit 1; '
        self.assertIn("1 answer the same", self.run_it(fails + "exit 0", fails + "exit 0", tests)[1])
        self.assertEqual(self.run_it(fails + "exit 0", "exit 1", tests)[0], 1)

    def test_a_second_compiled_run_that_fails_is_a_change(self):
        again = 'case "$p" in *first.loft) exit;; esac; echo a; [ -e "$p.kept" ] && exit 3; : > "$p.kept"'
        code, said = self.run_it("echo a", again, more=["--native"])
        self.assertEqual(code, 1)
        self.assertIn("exit code 3 now", said)
        self.assertEqual(self.run_it("echo a", again)[0], 0)


if __name__ == "__main__":
    unittest.main()
