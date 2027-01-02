#!/usr/bin/env python3
# Copyright (c) 2027 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`scripts/release_issues.py`, with shell scripts for the two binaries."""
import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import release_issues as ri  # noqa: E402

WHOLE = "text\n```loft\nfn main() {}\n```\n"


class Issues(unittest.TestCase):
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

    def run_it(self, old, new, body=WHOLE, more=(), author="jjstwerff"):
        found = [{"number": 7, "title": "a fault", "body": body, "labels": [{"name": "regression"}],
                  "author": {"login": author}}]
        said = io.StringIO()
        args = ["x", "--old", self.loft("old", old), "--new", self.loft("new", new),
                "--issues", self.file("issues", json.dumps(found)), *more]
        with mock.patch.object(sys, "argv", args), contextlib.redirect_stdout(said):
            ri.main()
        return said.getvalue()

    def verdict(self, *args, **more):
        said = self.run_it(*args, **more)
        return next(k for k in ("same", "differs", "refused", "none") if f"## {k}: 1" in said)

    def test_another_answer_is_shown_from_both_sides(self):
        said = self.run_it("echo right", "echo wrong")
        self.assertIn("## differs: 1\n\n#7 a fault  [regression]", said)
        self.assertIn("| right", said)
        self.assertIn("| wrong", said)
        self.assertIn("1 open bugs beside 2001.2.3: 0 same, 1 differs, 0 refused, 0 none, 0 other", said)

    def test_a_leak_is_another_answer(self):
        leak = "echo a; echo 'Warning: 2 stores not freed at program exit' >&2"
        self.assertEqual(self.verdict("echo a", leak), "differs")

    def test_a_refusal_is_the_same_whatever_its_exit_code_and_advice(self):
        self.assertEqual(self.verdict("echo 'error: no — do this' >&2; exit 1", "echo 'error: no — do that' >&2; exit 3"), "same")

    def test_a_program_only_the_release_refuses_says_nothing(self):
        self.assertEqual(self.verdict("echo 'error: no' >&2; exit 1", "echo a"), "refused")

    def test_a_program_that_stops_while_it_runs_is_not_refused(self):
        self.assertEqual(self.verdict("echo 'error: panic: f is null' >&2; exit 1", "echo a"), "differs")

    def test_a_block_that_is_no_program_is_no_example(self):
        self.assertEqual(self.verdict("echo a", "echo b", body="```loft\nfn f() {}\n```\n"), "none")

    def test_the_release_gets_its_own_spelling_of_a_hook(self):
        body = "```rust\noperator drop(self: D) {}\nfn main() {}\n```\n"
        said = self.run_it('grep -o "fn OpDrop" "$p"', 'grep -o "operator drop" "$p"', body=body)
        self.assertIn("| fn OpDrop", said)
        self.assertIn("| operator drop", said)

    def test_a_stopped_run_goes_on_from_the_answers_it_kept(self):
        keep = ("--keep", os.path.join(self.dir, "kept"))
        self.run_it("echo a", "echo b", more=keep)
        self.assertIn("## differs: 1", self.run_it("echo a", "echo a", more=keep))

    def test_a_program_from_another_account_runs_only_when_it_was_read(self):
        ran = os.path.join(self.dir, "ran")
        for who in ("somebody", "", "github-actions"):
            said = self.run_it(f"touch {ran}", f"touch {ran}", author=who, more=("7",))
            self.assertIn("## other: 1\n\nfrom another account, not run: #7\n", said)
            self.assertFalse(os.path.exists(ran))
        said = self.run_it("echo a", "echo b", author="somebody", more=("--read", "7"))
        self.assertIn("## differs: 1", said)

    def test_a_kept_answer_does_not_stand_in_for_reading(self):
        keep = ("--keep", os.path.join(self.dir, "kept"))
        self.run_it("echo a", "echo b", author="somebody", more=keep)
        self.assertIn("## differs: 1", self.run_it("echo a", "echo b", author="somebody", more=(*keep, "--read", "7")))

    def test_the_repository_s_own_workflow_counts_as_ours(self):
        self.assertIn("## differs: 1", self.run_it("echo a", "echo b", author="app/github-actions"))


if __name__ == "__main__":
    unittest.main()
