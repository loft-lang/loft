#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Claim an issue before fixing it, on the one channel every machine shares: the issue itself.

    scripts/claim.py take N [--why TEXT] [--take-over]   claim an existing issue before starting;
                                                          prints the other issues under its rules
    scripts/claim.py file --title T --body-file F [--label L …] [--why TEXT]
                                                          file a bug you found AND will fix now:
                                                          it is born claimed, so no other machine
                                                          can pick it up in between; the body
                                                          names the rule it breaks in a `Rules:`
                                                          line (scripts/issue_rules.py)
    scripts/claim.py release N [--why TEXT]              hand a claim back (work stopped, moved)
    scripts/claim.py check N                             who holds it, if anyone
    scripts/claim.py mine                                the open issues THIS checkout holds a
                                                          claim on and has pushed no fix for —
                                                          `make work` hides a claimed issue from
                                                          everyone, its claimer included, so a
                                                          claim set aside drops out of sight

    --repo loft-lang/loft (default) | loft-lang/plans    LOFT_STREAM=<name> overrides the stream

A claim is a comment (or, for `file`, a body line) whose first line starts `claim: <stream>`, and
a release one that starts `release: <stream>`.  The stream is `<host>/<checkout>@<branch>`, so two
checkouts on one machine, and two machines, are told apart.  The live claim is the EARLIEST claim
not released by its own stream: when two streams claim at once both see it, and the later one
withdraws.  The `in-progress` label mirrors a live claim, and `make work` skips it.

A claim with no comment on the issue for STALE_HOURS can be taken over with `--take-over`; the
take-over is written on the issue, so the old holder finds it.  An issue already labelled
`fixed-pending-merge` is refused: its fix has landed on a branch.  Exit 0 = claimed / released /
free, 1 = held by another stream (its claim is printed), 2 = could not ask, or a body to file
names no rule.

Every request is a plain one, `gh api repos/…`: an agent in the cloud reaches GitHub through a proxy
that refuses GraphQL, which `gh issue`, `gh label` and `gh pr` use.
"""

import argparse
import concurrent.futures
import datetime
import json
import os
import socket
import subprocess
import sys
import urllib.parse

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import issue_rules  # noqa: E402

ISSUES = "loft-lang/loft"
STALE_HOURS = 48
LABEL = "in-progress"


def api(path, *args):
    """The answer of one request, as text."""
    r = subprocess.run(["gh", "api", path, *args], capture_output=True, text=True)
    if r.returncode != 0:
        print(f"claim: gh api {path} failed: {r.stderr.strip()}", file=sys.stderr)
        sys.exit(2)
    return r.stdout


def every(path):
    """Every item of a list that comes in pages."""
    return [json.loads(line) for line in api(path, "--paginate", "--jq", ".[]").splitlines() if line]


def comment(args, body):
    api(f"repos/{args.repo}/issues/{args.n}/comments", "-X", "POST", "-f", f"body={body}")


def known_labels(repo, names):
    """GitHub makes a label it does not know, so a misspelled one is refused here."""
    known = {label["name"] for label in every(f"repos/{repo}/labels?per_page=100")}
    for name in names:
        if name not in known:
            print(f"claim: no such label '{name}' in {repo}", file=sys.stderr)
            sys.exit(2)


def add_label(args):
    api(f"repos/{args.repo}/issues/{args.n}/labels", "-X", "POST", "-f", f"labels[]={LABEL}")


def drop_label(args, issue):
    if LABEL in labels(issue):
        api(f"repos/{args.repo}/issues/{args.n}/labels/{urllib.parse.quote(LABEL)}", "-X", "DELETE")


def stream_name():
    if os.environ.get("LOFT_STREAM"):
        return os.environ["LOFT_STREAM"]
    top = subprocess.run(["git", "rev-parse", "--show-toplevel"], capture_output=True, text=True)
    branch = subprocess.run(["git", "branch", "--show-current"], capture_output=True, text=True)
    checkout = os.path.basename(top.stdout.strip()) or "?"
    return f"{socket.gethostname()}/{checkout}@{branch.stdout.strip() or 'detached'}"


def when(stamp):
    return datetime.datetime.fromisoformat(stamp.replace("Z", "+00:00"))


def with_comments(repo, issue):
    issue["comments"] = []
    if issue["comments_count"]:
        issue["comments"] = every(f"repos/{repo}/issues/{issue['number']}/comments?per_page=100")
    return issue


def shaped(raw):
    """The fields used here, of an issue as GitHub answers it."""
    issue = {key: raw[key] for key in ("number", "title", "state", "labels", "body", "created_at")}
    issue["comments_count"] = raw["comments"]
    return issue


def read_issue(repo, n):
    return with_comments(repo, shaped(json.loads(api(f"repos/{repo}/issues/{n}"))))


def events(issue):
    """Every claim / release on the issue, oldest first: (time, kind, stream, text)."""
    out = []
    posts = [(issue["created_at"], issue.get("body") or "")]
    posts += [(c["created_at"], c.get("body") or "") for c in issue.get("comments", [])]
    for stamp, body in posts:
        for line in body.splitlines():
            line = line.strip()
            for kind in ("claim", "release"):
                if line.startswith(f"{kind}: "):
                    stream = line[len(kind) + 2:].split(" — ")[0].split()[0]
                    out.append((when(stamp), kind, stream, line))
    return sorted(out, key=lambda e: e[0])


def live_claims(issue):
    """Claims not released by their own stream, earliest first."""
    held = {}
    for stamp, kind, stream, text in events(issue):
        if kind == "claim" and stream not in held:
            held[stream] = (stamp, text)
        elif kind == "release":
            held.pop(stream, None)
    return sorted(held.items(), key=lambda kv: kv[1][0])


def last_activity(issue):
    stamps = [when(issue["created_at"])] + [when(c["created_at"]) for c in issue.get("comments", [])]
    return max(stamps)


def labels(issue):
    return {l["name"] for l in issue.get("labels", [])}


def take(args, me):
    issue = read_issue(args.repo, args.n)
    if issue["state"] != "open":
        print(f"claim: #{args.n} is {issue['state']}")
        return 1
    if "fixed-pending-merge" in labels(issue):
        print(f"claim: #{args.n} already has a fix on a branch (fixed-pending-merge) — join it, do not refix")
        return 1
    others = [(s, v) for s, v in live_claims(issue) if s != me]
    if others and not args.take_over:
        stream, (stamp, text) = others[0]
        idle = datetime.datetime.now(datetime.timezone.utc) - last_activity(issue)
        stale = idle.total_seconds() > STALE_HOURS * 3600
        print(f"claim: #{args.n} is held — {text} ({stamp:%Y-%m-%d %H:%M} UTC)")
        if stale:
            print(f"  no activity for {idle.days}d {idle.seconds // 3600}h: `--take-over` may take it")
        return 1
    why = f" — {args.why}" if args.why else ""
    note = ""
    if others:
        note = f" (taken over from {', '.join(s for s, _ in others)}: no activity for {STALE_HOURS}h+)"
    comment(args, f"claim: {me}{why}{note}")
    add_label(args)
    # Two streams claiming in the same minute both posted; the earliest live claim wins.
    after = live_claims(read_issue(args.repo, args.n))
    if after and after[0][0] != me and not args.take_over:
        winner = after[0][1][1]
        comment(args, f"release: {me} — withdrawn, an earlier claim holds it")
        print(f"claim: lost the race to — {winner}")
        return 1
    print(f"claim: #{args.n} claimed by {me}")
    if args.repo == ISSUES:
        print("\n".join(set_under_its_rules(args)))
    return 0


def set_under_its_rules(args):
    """The issues to look at before the fix.  The claim stands, so no failure here undoes it."""
    try:
        return issue_rules.look(args.repo, args.n, most=4)
    except (OSError, ValueError, subprocess.TimeoutExpired) as e:
        return [f"  the issues under its rules were not read ({e}): python3 scripts/issue_rules.py --issue {args.n}"]


def file_claimed(args, me):
    body = open(args.body_file, encoding="utf-8").read().rstrip() + "\n\n"
    if args.repo == ISSUES and issue_rules.rules_of(body) is None:
        print("claim: not filed: the body has no `Rules:` line.  End it with the rule the defect breaks\n"
              "  (doc/claude/formal/), the main one first: `Rules: L-CapOwn, H-FreeTwice`; `Rules: none`\n"
              "  where no rule states the behaviour, `Rules: not applicable` for CI, a tool or speed")
        return 2
    why = f" — {args.why}" if args.why else " — found while working nearby; fixing it now"
    body += f"claim: {me}{why}\n"
    names = [LABEL, *(name for given in args.label or [] for name in given.split(","))]
    known_labels(args.repo, names)
    fields = [part for name in names for part in ("-f", f"labels[]={name}")]
    url = api(f"repos/{args.repo}/issues", "-X", "POST", "-f", f"title={args.title}", "-f", f"body={body}",
              *fields, "--jq", ".html_url").strip()
    print(f"claim: filed and claimed {url}")
    return 0


def release(args, me):
    why = f" — {args.why}" if args.why else ""
    comment(args, f"release: {me}{why}")
    issue = read_issue(args.repo, args.n)
    if not [s for s, _ in live_claims(issue) if s != me]:
        drop_label(args, issue)
    print(f"claim: #{args.n} released by {me}")
    return 0


def check(args, me):
    issue = read_issue(args.repo, args.n)
    claims = live_claims(issue)
    if not claims:
        print(f"claim: #{args.n} is free")
        return 0
    for stream, (stamp, text) in claims:
        mine = " (this stream)" if stream == me else ""
        print(f"claim: #{args.n} — {text} ({stamp:%Y-%m-%d %H:%M} UTC){mine}")
    return 0 if claims[0][0] == me else 1


def mine(args, me):
    """The open, claimed issues with no fix pushed, split into this checkout's and the rest.
    A claim's stream carries its branch, and a claim outlives the branch it was taken on, so
    "this checkout" is the `<host>/<checkout>` part alone."""
    here = me.split("@")[0]
    found = every(f"repos/{args.repo}/issues?state=open&labels={urllib.parse.quote(LABEL)}&per_page=100")
    waiting = [shaped(raw) for raw in found if "pull_request" not in raw]
    waiting = [issue for issue in waiting if "fixed-pending-merge" not in labels(issue)]
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        issues = list(pool.map(lambda issue: with_comments(args.repo, issue), waiting))
    own, others = [], 0
    for issue in issues:
        claims = live_claims(issue)
        if claims and claims[0][0].split("@")[0] == here:
            stream, (stamp, _) = claims[0]
            own.append((stamp, issue["number"], issue["title"], stream))
        elif claims:
            others += 1
    now = datetime.datetime.now(datetime.timezone.utc)
    if own:
        print(f"claimed by this checkout, no fix pushed: {len(own)} — fix it, or `scripts/claim.py release N`")
        for stamp, n, title, stream in sorted(own):
            days = (now - stamp).days
            age = f"{days} d" if days else "today"
            print(f"#{n}  claimed {age} ago on {stream.split('@')[-1]}  {title}")
    if others:
        print(f"claimed by another stream, no fix pushed: {others}")
    return 0


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--repo", default=ISSUES)
    sub = p.add_subparsers(dest="cmd", required=True)
    t = sub.add_parser("take")
    t.add_argument("n", type=int)
    t.add_argument("--why")
    t.add_argument("--take-over", action="store_true")
    f = sub.add_parser("file")
    f.add_argument("--title", required=True)
    f.add_argument("--body-file", required=True)
    f.add_argument("--label", action="append")
    f.add_argument("--why")
    r = sub.add_parser("release")
    r.add_argument("n", type=int)
    r.add_argument("--why")
    c = sub.add_parser("check")
    c.add_argument("n", type=int)
    sub.add_parser("mine")
    args = p.parse_args()
    me = stream_name()
    return {"take": take, "file": file_claimed, "release": release, "check": check, "mine": mine}[args.cmd](args, me)


if __name__ == "__main__":
    sys.exit(main())
