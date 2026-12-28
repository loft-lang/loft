#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`changed_cells.py`: which cells changed, and what is left out is said.  Run: python3 scripts/changed_cells_test.py"""
import contextlib
import io
import os
import subprocess
import tempfile
import unittest
from unittest import mock

import changed_cells as cells

SWEEP = "C backend over 4 programs: 1 match, 0 differ, 0 cc-error, 0 sanitizer, 0 slow, {} refused\n{}"


class Changed(unittest.TestCase):
    def test_new_and_changed_cells_and_no_others(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.object(cells, "SUITE", d):
            def commit(files, gone=()):
                for name, text in files.items():
                    os.makedirs(os.path.dirname(os.path.join(d, name)), exist_ok=True)
                    with open(os.path.join(d, name), "w", encoding="utf-8") as f:
                        f.write(text)
                for name in gone:
                    os.remove(os.path.join(d, name))
                cells.suite("add", "-A")
                cells.suite("-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "x")
                return cells.suite("rev-parse", "HEAD").stdout.strip()
            subprocess.run(["git", "init", "-q", d], check=True)
            old = commit({"rules/a/R/one.loft": "1", "rules/a/R/two.loft": "2", "rules/a/R/gone.loft": "3"})
            new = commit({"rules/a/R/two.loft": "changed", "rules/a/R/new.loft": "4", "attic/x.loft": "5", "rules/a/R/note.md": "6"},
                         gone=["rules/a/R/gone.loft"])
            self.assertEqual(cells.changed(old, new), ["rules/a/R/new.loft", "rules/a/R/two.loft"])

    def test_the_pin_is_the_line_that_is_no_comment(self):
        self.assertEqual(cells.pin_of("# why\n\nabc123\n"), "abc123")
        self.assertIsNone(cells.pin_of(""))


class Run(unittest.TestCase):
    def main(self, names, red, sweep, code=0, most="300"):
        done = subprocess.CompletedProcess([], code, sweep, "")
        text = io.StringIO()
        with mock.patch.object(cells, "changed", lambda old, new: names), mock.patch.object(cells, "interpreted", lambda l, c, j: red), \
             mock.patch.object(cells.pass_tests, "base_of", lambda s: ("b" * 40, None)), \
             mock.patch.object(cells.pass_tests, "git", lambda *a: subprocess.CompletedProcess(a, 0, "other\n", "")), \
             mock.patch.object(cells.subprocess, "run", lambda *a, **k: done), mock.patch.dict(os.environ, GITHUB_ACTIONS="true"), \
             mock.patch("sys.argv", ["changed_cells.py", "--loft", "loft", "--most", most]), contextlib.redirect_stdout(text):
            return cells.main(), text.getvalue()

    def test_either_side_makes_it_red(self):
        fine = SWEEP.format(0, "")
        self.assertEqual(self.main(["a"], 0, fine)[0], 0)
        self.assertEqual(self.main(["a"], 1, fine)[0], 1)
        self.assertEqual(self.main(["a"], 0, fine, code=1)[0], 1)

    def test_a_cell_left_out_is_said_and_one_that_is_there_to_be_refused_is_none(self):
        refused = "refused, by reason:\n      2  the program does not compile in loft\n"
        self.assertNotIn("NOT TESTED", self.main(["a"], 0, SWEEP.format(2, refused))[1])
        self.assertIn("title=NOT TESTED::1 changed cell(s) compiled", self.main(["a"], 0, SWEEP.format(3, refused))[1])
        self.assertIn("title=NOT TESTED::1 of the 2 changed cells", self.main(["a", "b"], 0, SWEEP.format(0, ""), most="1")[1])


if __name__ == "__main__":
    unittest.main()
