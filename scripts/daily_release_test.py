#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`daily_release.py` on a stand-in for GitHub: fixed names, a target at a time, nothing taken back.
Run: python3 scripts/daily_release_test.py"""
import contextlib
import hashlib
import io
import json
import os
import tempfile
import unittest
from unittest import mock

import daily_release as daily

LINUX, WINDOWS = "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"


class GitHub:
    """The release as files in memory; `order` is what was done to it."""

    def __init__(self):
        self.files, self.ids, self.order, self.exists = {}, {}, [], False

    def told(self):
        return {"body": daily.NOTES, "assets": [{"name": n, "id": i} for i, n in self.ids.items()]}

    def out_of(self, cmd):
        if cmd[0] == "git":
            return self.head + "\n"
        if cmd[1:3] == ["release", "create"]:
            self.exists = True
            self.order.append(("create", "--prerelease" in cmd and "--latest=false" in cmd))
        elif cmd[1:3] == ["release", "download"]:
            return self.files[cmd[cmd.index("-p") + 1]].decode()
        elif cmd[1:3] == ["release", "upload"]:
            for path in cmd[6:]:
                name = os.path.basename(path)
                assert name not in self.files, name
                with open(path, "rb") as fh:
                    self.files[name] = fh.read()
                self.ids[max(self.ids, default=0) + 1] = name
        elif "DELETE" in cmd:
            name = self.ids.pop(int(cmd[-1].rpartition("/")[2]))
            del self.files[name]
        elif "PATCH" in cmd:
            i, name = int(cmd[4].rpartition("/")[2]), cmd[-1].partition("=")[2]
            assert name not in self.files, name
            self.files[name] = self.files.pop(self.ids[i])
            self.ids[i] = name
            self.order.append(name)
        else:
            return json.dumps(self.told())
        return ""


class Daily(unittest.TestCase):
    def setUp(self):
        self.gh = GitHub()

    def run_(self, commit, built, *flags):
        """Commit number `commit` of main, for the targets of `built` with a text for their bundle."""
        self.gh.head = f"{commit:040d}"

        def run(cmd, **_):
            if cmd[0] == "git":  # merge-base --is-ancestor A B: a lower number is an ancestor
                return mock.Mock(returncode=0 if cmd[-1] == "origin/main" or int(cmd[-2]) <= int(cmd[-1]) else 1)
            return mock.Mock(returncode=0 if self.gh.exists else 1, stdout=json.dumps(self.gh.told()), stderr="HTTP 404")

        said = io.StringIO()
        with tempfile.TemporaryDirectory() as top:
            for target, text in built.items():
                os.makedirs(os.path.join(top, target, "dist"))
                files = {f"dist/loft-2026.12.{commit}-{target}.zip": text}
                if target == LINUX:
                    files[f"loft-runtime-{target}.tar.gz"] = "runtime " + text
                for name, body in files.items():
                    with open(os.path.join(top, target, name), "w", encoding="utf-8") as fh:
                        fh.write(body)
            with mock.patch.object(daily, "out_of", self.gh.out_of), mock.patch.object(daily.subprocess, "run", run), \
                    mock.patch.object(daily.scratch, "source_stamp", lambda _: f"stamp{commit}"), \
                    mock.patch("sys.argv", ["daily_release.py", "--dir", top, *flags]), contextlib.redirect_stdout(said):
                self.assertEqual(daily.main(), 0)
        return said.getvalue()

    def text(self, name):
        return self.gh.files[name].decode()

    def test_the_first_fill_makes_a_prerelease_with_fixed_names(self):
        self.run_(1, {LINUX: "one", WINDOWS: "win"})
        self.assertEqual(self.gh.order[0], ("create", True))
        self.assertEqual(set(self.gh.files), {f"loft-{t}{e}" for t in (LINUX, WINDOWS) for e in (".zip", ".zip.sha256", ".txt")}
                         | {f"loft-runtime-{LINUX}.tar.gz"})
        digest = hashlib.sha256(b"one").hexdigest()
        self.assertEqual(self.text(f"loft-{LINUX}.zip.sha256"), f"{digest}  loft-{LINUX}.zip\n")
        said = self.text(f"loft-{LINUX}.txt")
        self.assertIn(f"commit: {1:040d}\n", said)
        self.assertIn("sources: stamp1\n", said)
        self.assertIn(f"sha256: {digest}  loft-{LINUX}.zip\n", said)

    def test_a_target_that_was_not_built_keeps_its_files_and_commit(self):
        self.run_(1, {LINUX: "one", WINDOWS: "win"})
        self.run_(2, {LINUX: "two"})
        self.assertEqual((self.text(f"loft-{LINUX}.zip"), self.text(f"loft-{WINDOWS}.zip")), ("two", "win"))
        self.assertIn(f"commit: {1:040d}\n", self.text(f"loft-{WINDOWS}.txt"))

    def test_an_older_run_that_ends_late_takes_nothing_back(self):
        self.run_(3, {LINUX: "three"})
        self.assertIn("left alone", self.run_(2, {LINUX: "two", WINDOWS: "win"}))
        self.assertEqual((self.text(f"loft-{LINUX}.zip"), self.text(f"loft-{WINDOWS}.zip")), ("three", "win"))

    def test_the_file_that_names_the_commit_is_the_last_to_change(self):
        self.run_(1, {LINUX: "one"})
        self.assertEqual(self.gh.order[-1], f"loft-{LINUX}.txt")

    def test_what_a_stopped_run_left_is_cleared(self):
        self.run_(1, {LINUX: "one"})
        self.gh.files[f"new.loft-{LINUX}.zip"], self.gh.ids[99] = b"half", f"new.loft-{LINUX}.zip"
        self.run_(2, {LINUX: "two"})
        self.assertEqual(self.text(f"loft-{LINUX}.zip"), "two")
        self.assertFalse([n for n in self.gh.files if n.startswith("new.")])

    def test_a_dry_run_changes_nothing(self):
        self.assertIn("would be", self.run_(1, {LINUX: "one"}, "--dry-run"))
        self.assertEqual((self.gh.files, self.gh.order), ({}, []))


if __name__ == "__main__":
    unittest.main()
