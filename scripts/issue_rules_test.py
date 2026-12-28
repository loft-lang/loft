#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The cells of `issue_rules.py`, over stored issue texts; no cell asks GitHub.

    scripts/issue_rules_test.py

`claim_test.py` runs it as a command, and `claim.py`'s use of it, against a tracker in a file.
"""

import argparse
import datetime
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import issue_rules as ir  # noqa: E402

CHAPTERS = {"Own-A": "heap", "Own-B": "heap", "Cap-A": "closures"}


def issue(number, body, *labels, closed=None):
    out = {"number": number, "title": f"title {number}", "body": body, "created_at": f"2026-01-{number:02}T10:00:00Z",
           "labels": [{"name": name} for name in labels]}
    if closed:
        out["closed_at"] = closed
    return out


OPEN = [
    issue(1, "A program.\n\nRules: Own-A, Cap-A\n", "silent-wrong"),
    issue(2, "Rules: Own-B", "regression"),
    issue(3, "Rules: Own-A", ir.CURED),
    issue(4, "Rules: none"),
    issue(5, "Rules: not applicable"),
    issue(6, "no line here"),
    issue(7, "a report a workflow writes anew", "nightly-failure"),
    issue(8, "Rules: Own-A, Own-Typo"),
]


def counted(lines, name):
    """The columns after `name` on its line, or None."""
    return next((line.split()[1:] for line in lines if line.split() and line.split()[0] == name), None)


class TheLine(unittest.TestCase):
    def test_names_in_the_order_written(self):
        self.assertEqual(ir.rules_of("text\r\n\r\nRules: Own-B, Own-A\r\n"), ["Own-B", "Own-A"])

    def test_other_spellings_of_a_name(self):
        self.assertEqual(ir.rules_of("Rules: `Own-A`, @FR-Own-B, (Cap-A), Own-A."), ["Own-A", "Own-B", "Cap-A"])

    def test_the_last_line_counts_also_before_a_claim(self):
        self.assertEqual(ir.rules_of("Rules: Own-A\n\nRules: none\n\nclaim: host/tree@branch"), ["none"])

    def test_what_is_not_the_line(self):
        for body in (None, "", "Rules:\n", "The Rules: Own-A", "```\nRules: Own-A\n```\n"):
            self.assertIsNone(ir.rules_of(body), body)


class TheCount(unittest.TestCase):
    def test_two_rules_count_twice_and_the_chapter_and_total_once(self):
        two = [issue(1, "Rules: Own-A, Own-B")]
        lines = ir.report(two, CHAPTERS)
        self.assertEqual([counted(lines, n)[0] for n in ("Own-A", "Own-B", "heap", "total")], ["1"] * 4)

    def test_columns(self):
        lines = ir.report(OPEN, CHAPTERS)
        self.assertEqual(counted(lines, "heap"), ["3", "1", "1", "2026-01-01", "#1", "#2", "#8"])
        self.assertEqual(counted(lines, "Own-A"), ["2", "1", "-", "2026-01-01", "#1", "#8"])
        self.assertEqual(counted(lines, "total")[0], "5")

    def test_cured_ones_only_when_asked(self):
        self.assertEqual(counted(ir.report(OPEN, CHAPTERS, cured=True), "Own-A")[0], "3")

    def test_what_is_listed_at_the_end(self):
        text = "\n".join(ir.report(OPEN, CHAPTERS))
        self.assertIn("without a `Rules:` line:\n  #6  title 6\n", text)
        self.assertIn("#8  Own-Typo", text)
        self.assertNotIn("#7", text)

    def test_one_rule_and_one_chapter(self):
        self.assertIsNone(counted(ir.report(OPEN, CHAPTERS, only_rule="Cap-A"), "Own-A"))
        self.assertIsNone(counted(ir.report(OPEN, CHAPTERS, only_chapter="closures"), "heap"))


class TheSet(unittest.TestCase):
    TODAY = datetime.date(2026, 3, 1)
    CLOSED = [issue(11, "Rules: Own-A", closed="2026-02-20T10:00:00Z"),
              issue(12, "it breaks (`Own-A`)", closed="2026-02-21T10:00:00Z"),
              issue(13, "it breaks Own-A-Part", closed="2026-02-21T10:00:00Z"),
              issue(14, "Rules: Own-B\n\nbeside Own-A", closed="2026-02-21T10:00:00Z"),
              issue(15, "Rules: Own-A", closed="2025-02-21T10:00:00Z")]

    def lines(self, number, **how):
        return ir.set_of(number, OPEN, lambda rule: self.CLOSED, CHAPTERS, today=self.TODAY, **how)

    def test_open_and_cured_under_each_rule(self):
        lines = self.lines(1)
        self.assertEqual(lines[0], "Own-A (heap): 1 other open, 3 cured in the last 60 days")
        self.assertEqual([line.split()[1] for line in lines[1:5]], ["#8", "#3", "#12", "#11"])
        self.assertIn("rule_tags.py sites Own-A", lines[5])
        self.assertEqual(lines[6], "Cap-A (closures): 0 other open, 0 cured in the last 60 days")

    def test_a_long_set_keeps_its_numbers(self):
        self.assertIn("  cured and #12 #11", self.lines(1, most=1))

    def test_an_issue_without_a_set(self):
        self.assertIn("no `Rules:` line", self.lines(6)[0])
        self.assertEqual(self.lines(4), ["#4: Rules: none"])
        self.assertEqual(self.lines(99), ["#99 is not an open issue"])


class TheAsking(unittest.TestCase):
    def answers(self, text):
        self.addCleanup(setattr, ir.subprocess, "run", ir.subprocess.run)
        ir.subprocess.run = lambda command, **_: self.sent.append(command) or argparse.Namespace(
            returncode=0, stdout=text, stderr="")

    def test_every_page_is_read_and_pull_requests_left_out(self):
        self.sent = []
        self.answers('[{"number":1},{"number":2,"pull_request":{}}]\n[{"number":3}]')
        self.assertEqual([i["number"] for i in ir.open_issues("a/b")], [1, 3])
        self.assertEqual(self.sent[0][:2], ["gh", "api"])


if __name__ == "__main__":
    unittest.main()
