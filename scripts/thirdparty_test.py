#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Up to where upstream changes to a published library's vendored code count as read.

    scripts/thirdparty_test.py

An upstream of this test's own, with commits to the file the library ships, stands in for the
network; the published package pins its first commit.
"""
import contextlib
import io
import os
import re
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import thirdparty as tp  # noqa: E402


def git(repo, *args):
    r = subprocess.run(["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false",
                        "-c", "core.autocrlf=false", *args], capture_output=True, encoding="utf-8", check=True)
    return r.stdout.strip()


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


class ReadUpTo(unittest.TestCase):
    def setUp(self):
        dir_ = tempfile.TemporaryDirectory()
        self.addCleanup(dir_.cleanup)
        self.dir = dir_.name
        self.advisories = {}
        for name, value in (("CACHE", os.path.join(self.dir, "cache")), ("advisories_for", lambda *_: self.advisories)):
            patch = mock.patch.object(tp, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        self.up = os.path.join(self.dir, "up")
        os.makedirs(self.up)
        git(self.up, "init", "-q", "-b", "main")
        self.shas = [self.commit(self.up, f"int up{i};\n", f"fix {i}") for i in range(3)]
        write(os.path.join(self.dir, "lib", "vendor", "up", "up.c"), "int up0;\n")

    def commit(self, repo, text, subject):
        write(os.path.join(repo, "up.c"), text)
        git(repo, "add", "up.c")
        git(repo, "commit", "-q", "-m", subject)
        return git(repo, "rev-parse", "HEAD")

    def manifest(self, name, commit, more=""):
        digest = tp.tree_digest(os.path.join(self.dir, "lib", "vendor", "up"))
        path = os.path.join(self.dir, name, "loft.toml")
        write(path, f'[package]\nname = "l"\nversion = "0.1.0"\n\n[thirdparty.up]\nkind = "vendored"\n'
              f'path = "vendor/up"\nupstream = \'{self.up}\'\ncommit = "{commit}"\ndigest = "{digest}"\n'
              f'advisories = ["osv:commit"]\n{more}')
        return path

    def check(self, main=None, only=None):
        """What `--check` of the published package answers and says."""
        args = ["thirdparty.py", "--check", "--repo", os.path.join(self.dir, "lib")] + (["--only", only] if only else [])
        out = io.StringIO()
        with mock.patch.object(sys, "argv", args + (["--main", main] if main else [])), \
                contextlib.redirect_stdout(out):
            code = tp.main()
        return code, out.getvalue()

    def test_an_unread_change_needs_action(self):
        self.manifest("lib", self.shas[0])
        code, said = self.check()
        self.assertEqual(code, 1, said)
        self.assertIn("upstream changed 1 of our files", said)
        code, said = self.check(self.manifest("main", self.shas[0]))
        self.assertEqual(code, 1, said)

    def test_a_change_read_on_main_needs_no_release(self):
        self.manifest("lib", self.shas[0])
        read = f'upstream-reviewed = "{self.shas[2]}"\n'
        self.assertEqual(self.check(self.manifest("main", self.shas[0], read)), (0, ""))

    def test_the_pin_of_main_counts_as_read(self):
        self.manifest("lib", self.shas[0])
        self.assertEqual(self.check(self.manifest("main", self.shas[2])), (0, ""))
        older = f'upstream-reviewed = "{self.shas[1]}"\n'
        self.assertEqual(self.check(self.manifest("main", self.shas[2], older)), (0, ""))

    def test_a_change_after_what_was_read_needs_action(self):
        self.manifest("lib", self.shas[0])
        code, said = self.check(self.manifest("main", self.shas[1]))
        self.assertEqual(code, 1, said)
        self.assertIn(f"since {self.shas[1][:9]}", said)

    def test_a_commit_upstream_does_not_hold_reads_nothing(self):
        self.manifest("lib", self.shas[0])
        code, said = self.check(self.manifest("main", self.shas[0], f'upstream-reviewed = "{"0" * 40}"\n'))
        self.assertEqual(code, 1, said)

    def test_a_newer_version_and_an_advisory_are_asked_apart(self):
        self.manifest("lib", self.shas[0])
        self.advisories = {"CVE-1": ("2026-01-01", "a flaw")}
        code, said = self.check(only="newer")
        self.assertEqual((code, "upstream changed" in said, "CVE-1" in said), (1, True, False), said)
        code, said = self.check(only="advisories")
        self.assertEqual((code, "upstream changed" in said, "CVE-1" in said), (1, False, True), said)
        self.advisories = {}
        self.assertEqual(self.check(only="advisories"), (0, ""))

    def test_an_upstream_fix_of_a_security_class_is_an_advisory(self):
        self.manifest("lib", self.shas[0])
        with mock.patch.object(tp, "SECURITY_MSG", re.compile("")):
            self.assertEqual(self.check(only="newer"), (0, ""))
            self.assertIn("upstream changed", self.check(only="advisories")[1])

    def test_an_advisory_that_applies_stays(self):
        self.manifest("lib", self.shas[0], '[thirdparty.up.reviewed]\nCVE-1 = "applies: it is reached"\n')
        self.advisories = {"CVE-1": ("2026-01-01", "a flaw")}
        code, said = self.check(self.manifest("main", self.shas[2]))
        self.assertEqual(code, 1, said)
        self.assertIn("CVE-1 APPLIES", said)

    def test_the_original_of_a_fork_is_read_on_main_too(self):
        orig = os.path.join(self.dir, "orig")
        git(self.dir, "clone", "-q", self.up, orig)
        tip = self.commit(orig, "int up9;\n", "fix 9")
        fork = f'fork-of = \'{orig}\'\nfork-reason = "it is maintained"\n'
        self.manifest("lib", self.shas[2], fork + 'modified = ["up.c"]\n')
        code, said = self.check()
        self.assertEqual(code, 1, said)
        self.assertIn("1 commit(s) to our files the fork does not carry", said)
        main = self.manifest("main", self.shas[2], fork + f'fork-of-reviewed = "{tip}"\n')
        self.assertEqual(self.check(main), (0, ""))


if __name__ == "__main__":
    unittest.main()
