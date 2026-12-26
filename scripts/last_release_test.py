#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""A floor beside the last release, and a package's verdict on it.

    scripts/last_release_test.py
"""
import contextlib
import io
import os
import stat
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import last_release as lr  # noqa: E402

RELEASE = "2026.12.0"
MARKED = "#test\nfn a() { b(\"#test\"); }\n  #test \n#ends \"x\"\nfn c() { }\n"

NOTE = """#!/bin/sh
n=$(sed -n 's/^name = "\\(.*\\)"/\\1/p' loft.toml)
echo "$n $*" >> "{log}"
cp tests/t.loft "{seen}"
"""


class Floor(unittest.TestCase):
    def test_beside_the_release(self):
        for constraint, state in [
            (">=2026.12.0", "same"), ("2026.12", "same"), (">=2026.12", "same"), ("=2026.12.0", "same"),
            (">=2026.10.0", "older"), (">=2026.10.20261015", "older"), (">=0.8", "older"), ("", "older"),
            ("<2027", "older"), (">=2026.12.20261226", "newer"), (">=2027.1.0", "newer"),
            (">=2026.12.0, <2027", "same"), (">=0.8, >=2026.12.1", "newer"),
        ]:
            with self.subTest(constraint):
                self.assertEqual(lr.floor_is(constraint, RELEASE), state)

    def test_what_is_no_constraint_is_refused(self):
        for constraint in ("^2026.12", "~2026.12", ">=soon", ">=2026.12.0,", "2026.12.0.1"):
            with self.subTest(constraint), self.assertRaises(ValueError):
                lr.floor_is(constraint, RELEASE)

    def test_a_day_of_main(self):
        self.assertEqual(lr.day_floor(RELEASE, "20261226"), ">=2026.12.20261226")
        self.assertEqual(lr.floor_is(lr.day_floor(RELEASE, "20261226"), RELEASE), "newer")


class Packages(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.summary = os.path.join(self.tmp.name, "summary")
        self.log = os.path.join(self.tmp.name, "calls")

    def package(self, name, floor):
        path = os.path.join(self.tmp.name, name)
        os.makedirs(path)
        line = f'loft = "{floor}"\n' if floor else ""
        with open(os.path.join(path, "loft.toml"), "w", encoding="utf-8") as fh:
            fh.write(f'[package]\nname = "{name}"\n{line}')
        os.makedirs(os.path.join(path, "tests"))
        with open(os.path.join(path, "tests", "t.loft"), "w", encoding="utf-8") as fh:
            fh.write(MARKED)
        return path

    def loft(self, body):
        """A stand-in for the release's binary: notes the package and the call, then `body`."""
        path = os.path.join(self.tmp.name, "loft")
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(NOTE.format(log=self.log, seen=os.path.join(self.tmp.name, "seen")) + body + "\n")
        os.chmod(path, os.stat(path).st_mode | stat.S_IXUSR)
        return path

    def main(self, *args):
        out = io.StringIO()
        with mock.patch.dict(os.environ, {"GITHUB_STEP_SUMMARY": self.summary}), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = lr.main(list(args))
        return code, out.getvalue()

    def calls(self):
        with open(self.log, encoding="utf-8") as fh:
            return fh.read().splitlines()

    @unittest.skipIf(os.name == "nt", "the stand-in binary is a shell script")
    def test_every_package_is_tested_and_one_red_does_not_hide_the_next(self):
        a, b, c = self.package("a", ">=2026.10.0"), self.package("b", RELEASE), self.package("c", ">=2026.12.20261220")
        loft = self.loft('case "$n $1" in "a --interpret") echo "error: unknown name ends"; exit 1;; esac')
        code, out = self.main("run", a, b, c, "--loft", loft, "--release", RELEASE, "--day", "20261226")
        self.assertEqual(code, 1)
        self.assertEqual(self.calls(), ["a install", "a --interpret --tests tests",
                                        "b install", "b --interpret --tests tests"])
        self.assertIn('`a` says `loft = ">=2026.10.0"`', out)
        self.assertIn('write `loft = ">=2026.12.20261226"`', out)
        self.assertIn("error: unknown name ends", out)
        self.assertIn("b: its tests pass on loft 2026.12.0", out)
        self.assertIn("c: needs loft >=2026.12.20261220, newer than the last release", out)
        with open(self.summary, encoding="utf-8") as fh:
            said = fh.read()
        self.assertIn("`a`", said)
        self.assertNotIn("`b`", said)

    @unittest.skipIf(os.name == "nt", "the stand-in binary is a shell script")
    def test_a_release_older_than_the_test_mark_reads_the_tests_without_it(self):
        a, loft = self.package("a", RELEASE), self.loft("exit 0")
        for release, seen in ((RELEASE, "\nfn a() { b(\"#test\"); }\n\n#ends \"x\"\nfn c() { }\n"),
                              ("2026.12.20261210", MARKED)):
            with self.subTest(release):
                self.assertEqual(self.main("run", a, "--loft", loft, "--release", release)[0], 0)
                with open(os.path.join(self.tmp.name, "seen"), encoding="utf-8") as fh:
                    self.assertEqual(fh.read(), seen)
        with open(os.path.join(a, "tests", "t.loft"), encoding="utf-8") as fh:
            self.assertEqual(fh.read(), MARKED)
        self.assertEqual([n for n in os.listdir(self.tmp.name) if n.startswith(".last-release-")], [])

    @unittest.skipIf(os.name == "nt", "the stand-in binary is a shell script")
    def test_a_package_that_cannot_be_installed_is_red_and_not_run(self):
        a = self.package("a", RELEASE)
        code, out = self.main("run", a, "--loft", self.loft('echo "loft install: could not resolve:"; exit 1'),
                              "--release", RELEASE)
        self.assertEqual((code, self.calls()), (1, ["a install"]))
        self.assertIn("could not resolve", out)

    def test_an_older_floor_names_the_line_to_write(self):
        code, out = self.main("floor", self.package("a", ">=2026.10.0"), "--release", RELEASE)
        self.assertEqual(code, 1)
        self.assertIn('write `loft = ">=2026.12.0"`', out)
        code, out = self.main("floor", self.package("b", ""), "--release", RELEASE)
        self.assertEqual(code, 1)
        self.assertIn("names no `loft` floor", out)

    def test_the_release_and_a_day_after_it_are_let_through(self):
        for name, floor in (("a", ">=2026.12.0"), ("b", ">=2026.12.20261226")):
            self.assertEqual(self.main("floor", self.package(name, floor), "--release", RELEASE), (0, ""))

    def test_a_floor_that_cannot_be_read_is_an_error_of_its_own(self):
        self.assertEqual(self.main("floor", self.package("a", "^2026"), "--release", RELEASE)[0], 2)


if __name__ == "__main__":
    unittest.main()
