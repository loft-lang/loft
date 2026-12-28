#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Which formal rules the open issues are about, added up per chapter and per rule.

An issue says it in one line of its body, the main rule first, by the bare names of
doc/claude/formal/:

    Rules: L-CapOwn, H-FreeTwice
    Rules: none               no rule states the behaviour, so one may be missing
    Rules: not applicable     work without language behaviour: CI, a tool, speed

The first rule is the one whose breach is the cause; hand work out by it.  `H-FreeTwice` is mostly
the symptom (a store freed twice), so it stands second.

Per chapter and rule: how many issues wait for a cure, how many of those answer wrong in
silence, how many are regressions, the oldest, and the numbers.  An issue with two rules
counts under both; a chapter and the total count it once.  Issues without the line, and names
that are no rule, are listed at the end.  Nothing is written.

    scripts/issue_rules.py                    every chapter
    scripts/issue_rules.py --rule Own-Move    one rule
    scripts/issue_rules.py --chapter heap     one chapter
    scripts/issue_rules.py --issue N          before fixing N: the other open issues under its
                                              rules, the ones cured lately, and the command
                                              that lists the places a rule should hold at
    scripts/issue_rules.py --cured            count the issues whose cure waits for a release too
    scripts/issue_rules.py --from FILE        read the issues, as `repos/…/issues` answers, from a file
"""

import argparse
import collections
import datetime
import json
import os
import re
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rule_tags  # noqa: E402

LINE = re.compile(r"^Rules:[ \t]*(.*?)[ \t]*$", re.M)
NONE, NOT = "none", "not applicable"
CURED = "fixed-pending-merge"
# A workflow files these, and writes the body of some anew, so a line in it would not stay.
REWRITTEN = {"ci-advisory", "weekly-work", "nightly-failure"}
LATELY = 60  # days: a rule cured within them and broken again is itself a finding


def rules_of(body):
    """The names on the issue's `Rules:` line, main rule first; None where it has no line.

    The LAST such line counts: it is added at the end, and a body may quote one before.  A
    `Rules:` line inside a code block is part of a program.
    """
    found = LINE.findall(re.sub(r"^```.*?^```", "", (body or "").replace("\r", ""), flags=re.M | re.S))
    if not found:
        return None
    text = found[-1].strip().rstrip(".")
    if text.lower() in (NONE, NOT):
        return [text.lower()]
    names = [n.strip().strip("`()").removeprefix("@FR-") for n in text.split(",")]
    return [n for n in dict.fromkeys(names) if n] or None


def chapters():
    """{rule: chapter}, by the names `rule_tags.py` reads; a `-history` companion counts as its doc."""
    return {rule: docs[0].removesuffix(".md").removesuffix("-history")
            for rule, docs in rule_tags.defined_rules().items()}


def labels(issue):
    return {label["name"] for label in issue["labels"]}


def sort_out(issues, chapter_of, cured=False):
    """The issues that count, with their rules; those without a line; the names that are no rule."""
    counted, bare, wrong = [], [], []
    for issue in sorted(issues, key=lambda i: i["number"]):
        has = labels(issue)
        if CURED in has and not cured:
            continue
        names = rules_of(issue["body"])
        if names is None:
            if not has & REWRITTEN:
                bare.append(issue)
            continue
        known = [n for n in names if n in chapter_of or n in (NONE, NOT)]
        wrong += [(issue, n) for n in names if n not in known]
        if known:
            counted.append((issue, known))
    return counted, bare, wrong


def row(name, issues, width):
    silent = sum("silent-wrong" in labels(i) for i in issues)
    back = sum("regression" in labels(i) for i in issues)
    oldest = min(issues, key=lambda i: i["created_at"])
    numbers = " ".join(f"#{i['number']}" for i in issues)
    return (f"{name:<{width}} {len(issues):>5} {silent or '-':>6} {back or '-':>10}  "
            f"{oldest['created_at'][:10]}  {numbers}")


def report(issues, chapter_of, only_rule=None, only_chapter=None, cured=False):
    """The lines to print."""
    counted, bare, wrong = sort_out(issues, chapter_of, cured)
    by_rule = collections.defaultdict(list)
    by_chapter = collections.defaultdict(dict)
    total = {}
    for issue, names in counted:
        for name in names:
            chapter = chapter_of.get(name, "")
            if (only_rule and name != only_rule) or (only_chapter and chapter != only_chapter):
                continue
            by_rule[name].append(issue)
            by_chapter[chapter][issue["number"]] = issue
            total[issue["number"]] = issue
    width = max([len(n) + 2 for n in by_rule] + [len(c) for c in by_chapter] + [14])
    out = []
    if total:
        out.append(f"{'':<{width}} {'open':>5} {'silent':>6} {'regression':>10}  {'oldest':<10}  issues")
    ranked = sorted((c for c in by_chapter if c), key=lambda c: (-len(by_chapter[c]), c))
    for chapter in ranked:
        out.append(row(chapter, list(by_chapter[chapter].values()), width))
        rules = [r for r in by_rule if chapter_of.get(r) == chapter]
        for rule in sorted(rules, key=lambda r: (-len(by_rule[r]), r)):
            out.append(row("  " + rule, by_rule[rule], width))
    for name in (NONE, NOT):
        if name in by_rule:
            out.append(row(name, by_rule[name], width))
    if total:
        out.append(row("total", [total[n] for n in sorted(total)], width).split("  #")[0].rstrip())
    elif only_rule or only_chapter:
        out.append(f"no open issue names {only_rule or only_chapter}")
    if not (only_rule or only_chapter):
        if bare:
            out += ["", "without a `Rules:` line:"]
            out += [f"  #{i['number']}  {i['title']}" for i in bare]
        if wrong:
            out += ["", "names that are no rule in doc/claude/formal/:"]
            out += [f"  #{i['number']}  {n}" for i, n in wrong]
    return out


def names_rule(issue, rule):
    """Whether a CLOSED issue is about `rule`: by its line, or by its text where it has none."""
    names = rules_of(issue["body"])
    if names is None:
        text = f"{issue['title']} {issue['body'] or ''}"
        return re.search(rf"(?<![\w-]){re.escape(rule)}(?![\w-])", text) is not None
    return rule in names


def set_of(number, issues, closed_for, chapter_of, today=None, most=8):
    """The lines about the issues that share a rule with `number`.

    `closed_for(rule)` answers the closed issues that may name the rule.
    """
    issue = next((i for i in issues if i["number"] == number), None)
    if issue is None:
        return [f"#{number} is not an open issue"]
    names = rules_of(issue["body"])
    if names is None:
        return [f"#{number} has no `Rules:` line: name the rule it breaks (doc/claude/formal/) as the last line of its body"]
    known = [n for n in names if n in chapter_of]
    if not known:
        return [f"#{number}: Rules: {', '.join(names)}"]
    since = (today or datetime.date.today()) - datetime.timedelta(days=LATELY)
    out = []
    for rule in known:
        others = [i for i in issues if i["number"] != number and rule in (rules_of(i["body"]) or [])]
        waiting = [i for i in others if CURED not in labels(i)]
        closed = [i for i in closed_for(rule) if i["number"] != number
                  and i["closed_at"][:10] >= since.isoformat() and names_rule(i, rule)]
        cured = [i for i in others if CURED in labels(i)] + sorted(closed, key=lambda i: i["closed_at"], reverse=True)
        out.append(f"{rule} ({chapter_of[rule]}): {len(waiting)} other open, {len(cured)} cured in the last {LATELY} days")
        for title, group in (("open", waiting), ("cured", cured)):
            out += [f"  {title:<6}#{i['number']}  {i['title']}" for i in group[:most]]
            if len(group) > most:
                out.append(f"  {title:<6}and {' '.join('#' + str(i['number']) for i in group[most:])}")
        out.append(f"  where it should hold: python3 scripts/rule_tags.py sites {rule}")
    return out


def ask(path, *args):
    """What GitHub answers for one plain request, every page of it; OSError where it does not answer.

    The `issue` command of `gh` goes through GraphQL, which an agent in the cloud may not use.
    """
    r = subprocess.run(["gh", "api", path, "-X", "GET", *args], capture_output=True, text=True, timeout=60)
    if r.returncode:
        raise OSError(r.stderr.strip())
    pages, at, text = [], 0, r.stdout.strip()
    while at < len(text):
        page, end = json.JSONDecoder().raw_decode(text, at)
        pages.append(page)
        at = end + len(text[end:]) - len(text[end:].lstrip())
    return pages


def open_issues(repo):
    pages = ask(f"repos/{repo}/issues?state=open&per_page=100", "--paginate")
    return [i for page in pages for i in page if "pull_request" not in i]


def closed_issues(repo, rule):
    query = f'repo:{repo} is:issue is:closed reason:completed in:title,body "{rule}"'
    pages = ask("search/issues", "-f", f"q={query}", "-f", "sort=updated", "-f", "per_page=60")
    return pages[0]["items"]


def look(repo, number, most=8):
    """What `--issue` prints, asked from GitHub."""
    return set_of(number, open_issues(repo), lambda rule: closed_issues(repo, rule), chapters(), most=most)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--repo", default="loft-lang/loft")
    p.add_argument("--rule", help="one rule, by its bare name")
    p.add_argument("--chapter", help="one chapter of doc/claude/formal/, such as `heap`")
    p.add_argument("--issue", type=int, metavar="N", help="the open and lately cured issues under the rules of N")
    p.add_argument("--cured", action="store_true", help=f"also count the issues labelled `{CURED}`")
    p.add_argument("--from", dest="source", metavar="FILE", help="issues as JSON, instead of asking GitHub")
    args = p.parse_args()
    chapter_of = chapters()
    if args.rule:
        args.rule = args.rule.removeprefix("@").removeprefix("FR-")
        if args.rule not in chapter_of and args.rule not in (NONE, NOT):
            sys.exit(f"issue_rules: {args.rule} is no rule in doc/claude/formal/ (`scripts/rule_tags.py list`)")
    if args.chapter:
        args.chapter = args.chapter.removesuffix(".md")
        if args.chapter not in chapter_of.values():
            sys.exit(f"issue_rules: no chapter {args.chapter}: {', '.join(sorted(set(chapter_of.values())))}")
    try:
        if args.source:
            with open(args.source, encoding="utf-8") as f:
                issues = json.load(f)
        else:
            issues = open_issues(args.repo)
        if args.issue:
            # Read from a file, the closed issues are the ones in it that say when they were closed.
            closed = [i for i in issues if i.get("closed_at")] if args.source else None
            print("\n".join(set_of(args.issue, [i for i in issues if not i.get("closed_at")],
                                   (lambda rule: closed) if args.source else (lambda rule: closed_issues(args.repo, rule)),
                                   chapter_of)))
            return
    except (OSError, subprocess.TimeoutExpired) as e:
        sys.exit(f"issue_rules: no answer: {e}")
    print("\n".join(report(issues, chapter_of, args.rule, args.chapter, args.cured)))


if __name__ == "__main__":
    main()
