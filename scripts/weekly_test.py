#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Weekly work: stale data opens one issue, fresh data closes it, a missing source is overdue.

    scripts/weekly_test.py
"""
import contextlib
import datetime as dt
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import weekly as w  # noqa: E402

NOW = w.moment("2026-12-25T12:00:00Z")


def row(source, limit=7, **more):
    return w.Row("a-row", "A row", limit, source, "do it", "it is done", "X.md § Y", **more)


def ago(days):
    return NOW - dt.timedelta(days=days)


def unread():
    raise w.Unreadable("gone")


class Hub:
    """GitHub as `gh` shows it: the issues with the label, and what was asked."""

    def __init__(self, *issues, runs=None, broken=False):
        self.issues, self.runs, self.broken, self.asked = list(issues), runs or [], broken, []

    def __call__(self, *args, input_text=None):
        if self.broken:
            raise RuntimeError("HTTP 502")
        self.asked.append(args[:2])
        if args[:2] == ("issue", "list"):
            return json.dumps(self.issues)
        if args[:2] == ("issue", "create"):
            self.issues.append({"number": 7, "body": input_text})
        if args[:2] == ("issue", "edit"):
            next(i for i in self.issues if str(i["number"]) == args[2])["body"] = input_text
        if args[:2] == ("issue", "close"):
            self.issues = [i for i in self.issues if str(i["number"]) != args[2]]
        if args[0] == "api" and "/jobs" in args[1]:
            return json.dumps({"jobs": [{"name": "validate (a@1.0.0)" if "/1/" in args[1] else "validate (a)"}]})
        return json.dumps({"workflow_runs": self.runs}) if args[0] == "api" else "url"

    def count(self, what):
        return self.asked.count(("issue", what))


def run(day, conclusion, event="schedule", ident=1):
    return {"id": ident, "created_at": f"{day}T10:00:00Z", "event": event, "conclusion": conclusion, "html_url": day}


class Judge(unittest.TestCase):
    def test_a_row_is_overdue_at_its_limit(self):
        self.assertTrue(w.judge(row(lambda: (ago(6.9), "")), NOW)[0])
        self.assertFalse(w.judge(row(lambda: (ago(7), "")), NOW)[0])
        self.assertFalse(w.judge(row(lambda: (ago(6), ""), limit=6), NOW)[0])

    def test_a_source_that_cannot_be_read_is_overdue(self):
        self.assertEqual(w.judge(row(unread), NOW), (False, None, "gone"))

    def test_a_date_in_the_future_is_overdue(self):
        self.assertFalse(w.judge(row(lambda: (ago(-300), "")), NOW)[0])

    def test_an_accepted_red_is_up_to_date_for_the_limit_only(self):
        for days, fine in ((1, True), (8, False)):
            text = w.HEAD + f"a-row\taccept\t{ago(days):%Y-%m-%d}\tabc\twaits for a fix\n"
            with mock.patch.object(w, "texts", lambda path, text=text: [text]):
                self.assertEqual(w.judge(row(unread, may_accept=True), NOW)[0], fine)
                self.assertFalse(w.judge(row(unread), NOW)[0])


class Sources(unittest.TestCase):
    def ask(self, hub, only=None):
        with mock.patch.object(w.digest, "gh", hub):
            return w.runs("x.yml", only)

    def said(self, hub, only=None):
        with self.assertRaises(w.Unreadable) as e:
            self.ask(hub, only)
        return str(e.exception)

    def test_the_newest_run_decides(self):
        green = Hub(runs=[run("2026-12-21", "success"), run("2026-12-14", "failure")])
        self.assertEqual(self.ask(green), (w.moment("2026-12-21T10:00:00Z"), ""))
        red = Hub(runs=[run("2026-12-21", "failure"), run("2026-12-14", "startup_failure"), run("2026-12-07", "success")])
        self.assertEqual(self.said(red), "not green on the last 2 weekly runs: 1 red and 1 not started "
                                         "([the newest](2026-12-21)).  Last green on 2026-12-07")

    def test_no_run_and_no_answer_are_not_up_to_date(self):
        self.assertIn("no finished weekly run", self.said(Hub()))
        self.assertIn("cannot be read", self.said(Hub(broken=True)))

    def test_a_weekly_night_counts_beside_the_runs_by_hand(self):
        def jobs(*pairs):
            return json.dumps({"jobs": [{"name": n, "conclusion": c} for n, c in pairs]})

        def hub(*args):
            if "/jobs" in args[1]:
                return jobs(("x.yml / a", "success"), ("y.yml / b", "failure")) if "/5/" in args[1] else jobs(("x.yml / a", "skipped"))
            night = "nightly.yml" in args[1]
            return json.dumps({"workflow_runs": [run("2026-12-24", "failure", ident=6), run("2026-12-20", "failure", ident=5)]
                               if night else [run("2026-12-15", "failure", "workflow_dispatch")]})
        with mock.patch.object(w.digest, "gh", hub):
            self.assertEqual(w.runs("x.yml", parts=("x.yml",))[0], w.moment("2026-12-20T10:00:00Z"))
            with self.assertRaises(w.Unreadable) as e:
                w.runs("x.yml", parts=("x.yml", "y.yml"))
        self.assertIn("last 1 weekly run: 1 red ([the newest](2026-12-20))", str(e.exception))

    def test_only_a_run_with_versions_is_the_contract_scope(self):
        runs = [run("2026-12-25", "success", ident=2), run("2026-12-20", "success", ident=2),
                run("2026-12-20", "failure", ident=1)]
        self.assertIn("1 red", self.said(Hub(runs=runs), w.contract_scope))

    def series(self, *weeks):
        text = "week_of\tpartial\tover_ceiling\n" + "".join(f"{a}\t{b}\t{c}\n" for a, b, c in weeks)
        return mock.patch.object(w, "texts", lambda path: [text])

    def test_the_weekly_series(self):
        with self.series(("2026-12-07", "no", 5), ("2026-12-14", "no", 4), ("2026-12-21", "yes", 4)):
            self.assertEqual(w.stability_row()[0], w.moment("2026-12-28"))
            self.assertEqual(w.file_split()[0], w.moment("2026-12-21"))
        with self.series(("2026-12-07", "no", 5), ("2026-12-14", "no", 5)), self.assertRaises(w.Unreadable):
            w.file_split()
        with self.series(("2026-12-14", "no", 0)):
            self.assertEqual(w.file_split()[0], w.moment("2026-12-21"))
        with self.series(), self.assertRaises(w.Unreadable):
            w.stability_row()

    def test_the_newest_record_of_any_branch_counts(self):
        a, b = (w.HEAD + f"code-scan\tdone\t{d}\t-\trecorded\n" for d in ("2026-12-03", "2026-12-24"))
        with mock.patch.object(w, "texts", lambda path: [a, b, a]):
            self.assertEqual(w.recorded("code-scan")[0], w.moment("2026-12-24"))
        with mock.patch.object(w, "texts", lambda path: [w.HEAD]), self.assertRaises(w.Unreadable):
            w.recorded("code-scan")
        with self.assertRaises(w.Unreadable):
            w.records("code-scan\tdone\tyesterday\t-\trecorded\n")

    def test_three_passes_close_a_week_and_a_part_is_a_pass(self):
        def passes(ledger, parts):
            def texts(path):
                if path == w.PARTS and parts is None:
                    raise w.Unreadable("none")
                return [ledger, ledger] if path == w.LEDGER else [parts]
            return mock.patch.object(w, "texts", texts)
        ledger = "# head\nA\th\tcurated\t1\t2027-01-05\tx\nB\th\tcurated\t1\t2027-01-10\tx\nC\th\ttodo\t\t\t\n"
        with mock.patch("suite_curate.suite_dir", lambda: "/nowhere"):
            with passes(ledger, None):
                self.assertEqual(w.suite_overlap()[0], w.moment("2026-12-28"))
            with passes(ledger, "Big\t2027-01-06\tMet\tx\ta\n"):
                when, said = w.suite_overlap()
                self.assertEqual(when, w.moment("2027-01-11"))
                self.assertIn("no language suite", said)
            with passes("A\th\tcurated\t1\tsoon\tx\n", None), self.assertRaises(w.Unreadable):
                w.suite_overlap()

    def test_no_grown_rule_leaves_nothing_due(self):
        with mock.patch("suite_curate.suite_dir", lambda: w.ROOT), mock.patch.object(w.os.path, "isdir", lambda p: True), \
                mock.patch("suite_curate.grown", lambda rows: []):
            self.assertLess(dt.datetime.now(w.UTC) - w.suite_overlap()[0], dt.timedelta(minutes=5))

    def test_a_file_on_no_branch_cannot_be_read(self):
        with self.assertRaises(w.Unreadable):
            w.texts("index/no-such-file.tsv")


class Fetch(unittest.TestCase):
    def test_a_full_clone_keeps_its_history(self):
        with tempfile.TemporaryDirectory() as d:
            def git(*args):
                return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args], cwd=d,
                                      check=True, capture_output=True, text=True).stdout.strip()
            git("init", "-q", "-b", "main", "there")
            for n in "ab":
                git("-C", "there", "commit", "-q", "--allow-empty", "-m", n)
            git("clone", "-q", f"file://{d}/there", "full")
            git("clone", "-q", "--depth", "1", f"file://{d}/there", "cut")
            for name in ("full", "cut"):
                git("-C", "there", "commit", "-q", "--allow-empty", "-m", name)
                with mock.patch.object(w, "ROOT", os.path.join(d, name)):
                    w.fetch()
                self.assertEqual(git("-C", name, "rev-parse", "origin/main"), git("-C", "there", "rev-parse", "HEAD"))
                self.assertEqual(git("-C", name, "rev-parse", "--is-shallow-repository"), str(name == "cut").lower())
                if name == "full":
                    self.assertEqual(git("-C", name, "rev-list", "--count", "origin/main"), "3")


class Issue(unittest.TestCase):
    LATE = [(row(unread), None, "gone")]

    def publish(self, hub, late):
        with mock.patch.object(w.digest, "gh", hub):
            return w.publish(late, NOW)

    def test_one_issue_opens_is_renewed_and_closes(self):
        hub = Hub()
        self.publish(hub, self.LATE)
        self.publish(hub, self.LATE)
        self.assertEqual((len(hub.issues), hub.count("create"), hub.count("comment")), (1, 1, 0))
        other = row(unread)
        other.id, other.title = "other", "Other"
        self.publish(hub, self.LATE + [(other, None, "gone")])
        self.assertEqual((hub.count("create"), hub.count("comment")), (1, 1))
        self.publish(hub, [])
        self.assertEqual(hub.issues, [])
        self.assertEqual(self.publish(hub, []), "nothing to do")

    def test_a_second_issue_is_closed(self):
        hub = Hub({"number": 9, "body": ""}, {"number": 8, "body": ""})
        self.publish(hub, self.LATE)
        self.assertEqual([i["number"] for i in hub.issues], [8])

    def test_a_list_that_cannot_be_read_opens_nothing(self):
        with self.assertRaises(RuntimeError):
            self.publish(Hub(broken=True), self.LATE)

    def test_the_text_names_what_is_needed(self):
        text = w.render([(row(unread), ago(10), "why")], NOW)
        for part in ("overdue since 2026-12-22 (3 days)", "do it", "it is done", "`doc/claude/X.md` § Y", "why"):
            self.assertIn(part, text)


class Record(unittest.TestCase):
    def test_what_may_be_recorded(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.object(w, "ROOT", d), \
                contextlib.redirect_stdout(io.StringIO()):
            os.mkdir(os.path.join(d, "index"))
            self.assertIn("measured", w.record("done", "codeql", None, "ran it", NOW))
            self.assertIn("cannot be accepted", w.record("accept", "registry-signature", None, "later", NOW))
            self.assertIn("--note", w.record("accept", "release-gate", None, " ", NOW))
            for ident in ("code-scan", "fix-write-ups"):
                self.assertIn("date only", w.record("done", ident, None, "found something", NOW))
                self.assertIn("date only", w.record("done", ident, "abc", None, NOW))
                self.assertIsNone(w.record("done", ident, None, None, NOW))
            self.assertIsNone(w.record("accept", "release-gate", "abc", "waits\tfor a fix", NOW))
            with open(os.path.join(d, w.DONE), encoding="utf-8") as f:
                got = list(w.records(f.read()))
            self.assertEqual([r[0] for r in got], ["code-scan", "fix-write-ups", "release-gate"])
            self.assertEqual([r[3:] for r in got[:2]], [("-", "recorded")] * 2)


if __name__ == "__main__":
    unittest.main()
