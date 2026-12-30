#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`daily_release.py` on a stand-in for GitHub and one for git: a day's first merge makes its daily,
whose files stay; `daily` follows the newest one, and nothing there is taken back.
Run: python3 scripts/daily_release_test.py"""
import contextlib
import hashlib
import io
import json
import os
import re
import subprocess
import tempfile
import unittest
from unittest import mock

import daily_release as daily

LINUX, WINDOWS, MAC = "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc", "aarch64-apple-darwin"




class GitHub:
    """The releases as files in memory, each by its tag; `order` is what was done, `tags` the commits."""

    def __init__(self):
        self.releases, self.tags, self.order, self.last = {}, {}, [], 0

    def told(self, tag):
        held = self.releases[tag]
        return {"body": held["body"], "assets": [{"name": n, "id": i} for i, n in held["ids"].items()]}

    def by_id(self, i):
        return next(h for h in self.releases.values() if i in h["ids"])

    def api_read(self, path):
        """What `gh api PATH` answers, or `None` for its 404."""
        where, _, tag = path.rpartition("/")
        if where.endswith("/git/ref/tags"):
            return {"object": {"sha": self.tags[tag]}} if tag in self.tags else None
        assert where.endswith("/releases/tags"), path
        return self.told(tag) if tag in self.releases else None

    def out_of(self, cmd):
        if cmd[0] == "git":
            return self.head + "\n"
        tag = cmd[3] if cmd[1] == "release" else ""
        if cmd[1:3] == ["release", "create"]:
            self.releases[tag] = {"files": {}, "ids": {}, "body": cmd[cmd.index("--notes") + 1],
                                  "title": cmd[cmd.index("--title") + 1]}
            self.tags.setdefault(tag, cmd[cmd.index("--target") + 1])
            self.order.append(("create", tag, "--prerelease" in cmd and "--latest=false" in cmd))
        elif cmd[1:3] == ["release", "edit"]:
            self.releases[tag]["body"] = cmd[cmd.index("--notes") + 1]
        elif cmd[1:3] == ["release", "download"]:
            name = cmd[cmd.index("-p") + 1]
            if "-O" in cmd:
                return self.releases[tag]["files"][name].decode()
            with open(os.path.join(cmd[cmd.index("-D") + 1], name), "wb") as fh:
                fh.write(self.releases[tag]["files"][name])
        elif cmd[1:3] == ["release", "upload"]:
            for path in cmd[6:]:
                name, held = os.path.basename(path), self.releases[tag]
                assert name not in held["files"], name
                with open(path, "rb") as fh:
                    held["files"][name] = fh.read()
                self.last += 1
                held["ids"][self.last] = name
                self.order.append((tag, name))
        elif "DELETE" in cmd:
            i = int(cmd[-1].rpartition("/")[2])
            held = self.by_id(i)
            name = held["ids"].pop(i)
            del held["files"][name]
            self.order.append(("delete", next(t for t, h in self.releases.items() if h is held), name))
        elif "PATCH" in cmd:
            i, name = int(cmd[4].rpartition("/")[2]), cmd[-1].partition("=")[2]
            held = self.by_id(i)
            assert name not in held["files"], name
            held["files"][name] = held["files"].pop(held["ids"][i])
            held["ids"][i] = name
            self.order.append((daily.TAG, name))
        elif cmd[2].endswith("/git/refs"):
            fields = dict(f.split("=", 1) for f in cmd[4::2])
            self.tags[fields["ref"].removeprefix("refs/tags/")] = fields["sha"]
        else:
            return json.dumps(self.api_read(cmd[2]))
        return ""


# Commit number: the day it was merged on.  Three days, two merges on the second one.
DAYS = {0: "20261226", 1: "20261227", 2: "20261228", 3: "20261228", 4: "20261229"}


class Daily(unittest.TestCase):
    def setUp(self):
        self.gh = GitHub()

    def git(self, *args):
        """`git log -1 --format=%cd` and `git describe` over the commits above."""
        name = args[-1]
        at = int(name.removesuffix("^")) - name.endswith("^")
        return DAYS[at] if args[0] == "log" else "v2026.12.0"

    def run_(self, commit, built, *flags):
        """Commit number `commit` of main, for the targets of `built` with a text for their bundle."""
        self.gh.head = f"{commit:040d}"

        def run(cmd, **_):
            if cmd[0] == "git":  # merge-base --is-ancestor A B: a lower number is an ancestor
                return mock.Mock(returncode=0 if cmd[-1] == "origin/main" or int(cmd[-2]) <= int(cmd[-1]) else 1)
            told = self.gh.api_read(cmd[2])
            return mock.Mock(returncode=0 if told else 1, stdout=json.dumps(told), stderr="HTTP 404")

        said = io.StringIO()
        with tempfile.TemporaryDirectory() as top:
            for target, text in built.items():
                os.makedirs(os.path.join(top, target, "dist"))
                files = {f"dist/loft-2026.12.{DAYS[commit]}-{target}.zip": text}
                if target == LINUX:
                    files[f"loft-runtime-{target}.tar.gz"] = "runtime " + text
                for name, body in files.items():
                    with open(os.path.join(top, target, name), "w", encoding="utf-8") as fh:
                        fh.write(body)
            with mock.patch.object(daily, "out_of", self.gh.out_of), mock.patch.object(daily.subprocess, "run", run), \
                    mock.patch.object(daily, "git", self.git), \
                    mock.patch.object(daily.scratch, "source_stamp", lambda _: f"stamp{commit}"), \
                    mock.patch("sys.argv", ["daily_release.py", *([] if "--mark" in flags else ["--dir", top]), *flags]), \
                    contextlib.redirect_stdout(said):
                self.assertEqual(daily.main(), 0)
        return said.getvalue()

    def files(self, day=None):
        return self.gh.releases[f"daily-2026.12.{DAYS[day]}" if day is not None else "daily"]["files"]

    def text(self, name, day=None):
        return self.files(day)[name].decode()

    def test_the_first_merge_of_a_day_makes_a_release_of_its_own(self):
        self.run_(1, {LINUX: "one", WINDOWS: "win"})
        tag = "daily-2026.12.20261227"
        self.assertEqual(self.gh.order[:2], [("create", tag, True), ("create", "daily", True)])
        self.assertEqual(self.gh.tags[tag], f"{1:040d}")
        self.assertIn("2026.12.20261227", self.gh.releases[tag]["title"])
        self.assertEqual(set(self.files(1)), {f"loft-{t}{e}" for t in (LINUX, WINDOWS) for e in (".zip", ".zip.sha256", ".txt")}
                         | {f"loft-runtime-{LINUX}.tar.gz"})
        self.assertEqual(self.files(), self.files(1))
        digest = hashlib.sha256(b"one").hexdigest()
        self.assertEqual(self.text(f"loft-{LINUX}.zip.sha256"), f"{digest}  loft-{LINUX}.zip\n")
        said = self.text(f"loft-{LINUX}.txt")
        for line in (f"commit: {1:040d}\n", "version: 2026.12.20261227\n", "sources: stamp1\n",
                     f"sha256: {digest}  loft-{LINUX}.zip\n"):
            self.assertIn(line, said)

    def test_a_later_merge_of_the_day_changes_nothing(self):
        self.run_(2, {LINUX: "two"})
        before = json.dumps([self.gh.told(t) for t in self.gh.releases])
        self.assertIn("not the first merge of its day", self.run_(3, {LINUX: "three", WINDOWS: "win"}))
        self.assertEqual(json.dumps([self.gh.told(t) for t in self.gh.releases]), before)
        self.assertEqual((self.text(f"loft-{LINUX}.zip"), self.text(f"loft-{LINUX}.zip", 2)), ("two", "two"))

    def test_a_new_day_leaves_the_files_of_the_last_one(self):
        self.run_(1, {LINUX: "one"})
        self.run_(2, {LINUX: "two"})
        self.assertEqual([self.text(f"loft-{LINUX}.zip", d) for d in (1, 2, None)], ["one", "two", "two"])

    def test_a_rerun_adds_the_system_that_failed_and_replaces_none(self):
        self.run_(1, {LINUX: "one"})
        self.assertIn("they stay", self.run_(1, {LINUX: "built again", WINDOWS: "win"}))
        self.assertEqual([self.text(f"loft-{t}.zip", 1) for t in (LINUX, WINDOWS)], ["one", "win"])
        self.assertEqual(self.files(), self.files(1))

    def test_the_text_names_a_system_that_is_missing_until_a_rerun_adds_it(self):
        def body(day=None):
            return self.gh.releases[f"daily-2026.12.{DAYS[day]}" if day is not None else "daily"]["body"]
        self.run_(1, {LINUX: "one", WINDOWS: "win", MAC: "mac"})
        self.assertNotIn("**No ", body(1) + body())
        self.run_(2, {LINUX: "two", WINDOWS: "win two"})
        self.assertIn("**No macOS (Apple silicon) build:**", body(2))
        self.assertIn("**No macOS (Apple silicon) build of 2026.12.20261228:** the files here are still those of "
                      "2026.12.20261227.", body())
        self.assertEqual((body(2) + body()).count("**No "), 2)
        name = f"loft-{MAC}.txt"
        self.files()[name] = self.files()[name].replace(b"version: 2026.12.20261227\n", b"")
        self.gh.releases["daily"]["body"] = ""
        self.run_(2, {LINUX: "two"})
        self.assertIn("still those of 2026.12.20261227.", body())
        self.run_(2, {MAC: "mac two"})
        self.assertNotIn("**No ", body(2) + body())
        self.assertEqual([self.text(f"loft-{t}.zip", 2) for t in (LINUX, WINDOWS, MAC)], ["two", "win two", "mac two"])
        self.assertEqual(self.files(), self.files(2))

    def test_the_systems_are_those_the_workflow_builds(self):
        with open(os.path.join(daily.ROOT, ".github", "workflows", "daily-build.yml"), encoding="utf-8") as fh:
            built = re.findall(r"^ +- target: (\S+)$", fh.read(), re.M)
        self.assertEqual(sorted(built), sorted(daily.SYSTEMS))

    def test_a_rerun_gives_daily_the_released_files_not_the_new_ones(self):
        self.run_(1, {LINUX: "one"})
        del self.gh.releases["daily"]
        self.run_(1, {LINUX: "built again"})
        self.assertEqual(self.files(), self.files(1))

    def test_a_rerun_of_a_day_gone_by_leaves_daily(self):
        self.run_(1, {LINUX: "one"})
        self.run_(4, {LINUX: "four", WINDOWS: "win four"})
        self.assertIn("left alone", self.run_(1, {WINDOWS: "win"}))
        self.assertEqual((self.text(f"loft-{WINDOWS}.zip", 1), self.text(f"loft-{WINDOWS}.zip")), ("win", "win four"))

    def test_a_target_that_was_not_built_keeps_its_files_on_daily(self):
        self.run_(1, {LINUX: "one", WINDOWS: "win"})
        self.run_(2, {LINUX: "two"})
        self.assertEqual((self.text(f"loft-{LINUX}.zip"), self.text(f"loft-{WINDOWS}.zip")), ("two", "win"))
        self.assertIn(f"commit: {1:040d}\n", self.text(f"loft-{WINDOWS}.txt"))
        self.assertNotIn(f"loft-{WINDOWS}.zip", self.files(2))

    def test_the_file_that_says_complete_is_the_last(self):
        self.run_(1, {LINUX: "one"})
        for tag in ("daily", "daily-2026.12.20261227"):
            self.assertEqual([o for o in self.gh.order if o[0] == tag][-1], (tag, f"loft-{LINUX}.txt"))

    def test_what_a_stopped_run_left_is_cleared(self):
        self.run_(1, {LINUX: "one"})
        held = self.gh.releases["daily"]
        held["files"][f"new.loft-{LINUX}.zip"], held["ids"][99] = b"half", f"new.loft-{LINUX}.zip"
        day = self.gh.releases["daily-2026.12.20261227"]
        day["files"][f"loft-{WINDOWS}.zip"], day["ids"][98] = b"half", f"loft-{WINDOWS}.zip"
        self.run_(1, {WINDOWS: "win"})
        self.run_(2, {LINUX: "two"})
        self.assertEqual((self.text(f"loft-{LINUX}.zip"), self.text(f"loft-{WINDOWS}.zip", 1)), ("two", "win"))
        self.assertFalse([n for n in self.files() if n.startswith("new.")])

    def test_another_commit_is_not_let_in(self):
        self.gh.tags["daily-2026.12.20261227"] = f"{9:040d}"
        for flags in ([], ["--mark"]):
            with self.assertRaisesRegex(SystemExit, "is the build of"):
                self.run_(1, {LINUX: "one"}, *flags)
        self.assertEqual(self.gh.releases, {})

    def test_the_mark_names_every_build_and_tags_the_first(self):
        self.assertEqual(self.run_(2, {}, "--mark"), "version=2026.12.20261228\nfirst=yes\n")
        self.assertEqual(self.run_(3, {}, "--mark"), "version=2026.12.20261228\nfirst=no\n")
        self.assertEqual(self.gh.tags, {"daily-2026.12.20261228": f"{2:040d}"})
        self.run_(2, {}, "--mark")  # the run is started again
        self.run_(4, {}, "--mark", "--dry-run")
        self.assertEqual(len(self.gh.tags), 1)

    def test_a_dry_run_changes_nothing(self):
        self.assertIn("would be", self.run_(1, {LINUX: "one"}, "--dry-run"))
        self.assertEqual((self.gh.releases, self.gh.tags, self.gh.order), ({}, {}, []))


class InGit(unittest.TestCase):
    """The day and the version, read from a real history."""

    def test_the_day_is_in_utc_and_the_release_is_the_one_before(self):
        with tempfile.TemporaryDirectory() as top, mock.patch.object(daily, "ROOT", top):
            def git(*args, **env):
                subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", *args], cwd=top, check=True,
                               capture_output=True, env={**os.environ, **env})
            git("init", "-q")
            for n, when in enumerate(("2026-12-27T12:00:00Z", "2026-12-28T00:30:00+01:00", "2026-12-28T01:30:00+01:00",
                                      "2027-01-02T09:00:00Z", "2027-01-03T09:00:00Z")):
                git("commit", "-q", "--allow-empty", "-m", str(n), GIT_COMMITTER_DATE=when, GIT_AUTHOR_DATE=when)
                git("tag", f"c{n}")
            git("tag", "v2026.12.0", "c0")
            git("tag", "v2027.1.0", "c3")
            self.assertEqual([daily.first_of_day(f"c{n}") for n in range(5)], [True, False, True, True, True])
            self.assertEqual([daily.version_of(f"c{n}") for n in (1, 2, 3, 4)],
                             ["2026.12.20261227", "2026.12.20261228", "2026.12.20270102", "2027.1.20270103"])


if __name__ == "__main__":
    unittest.main()
