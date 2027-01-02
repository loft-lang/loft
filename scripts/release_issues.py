#!/usr/bin/env python3
# Copyright (c) 2027 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The examples of the open bugs, each run on the last release and on the new build.

    scripts/release_issues.py --new BIN [--old BIN] [--issues FILE] [--jobs N] [--read N] [NUMBER …]

A release may not be worse than the one before it, so a known bug blocks it when the last release
does not have that bug.  This runs the example of every open bug on both, interpreted and with
`--native`, and says for each what can be read off:

  same       both sides answer the same on both backends: the release has the fault too
  differs    they answer otherwise.  Right on the release means a regression; a fault with another
             face is none.  The report shows both answers, and the reader decides
  refused    the release refuses the program and the new build runs it: it says nothing
  none       no `loft` or `rust` block of the issue is a whole program: it has no `main` and no test
  other      filed from another account, so not run: anyone may file an issue, and its program runs
             on this machine.  Read the program first, then name the issue with `--read`

An answer is the exit code, the standard output, the error lines and the number of stores left
behind: a leak changes no output.  An error is kept without the place it names.  The release reads
a drop hook as `fn OpDrop(…)`, so its copy of a program spells it that way (`OLD_SPELLING`).

  --issues   a file that holds what `gh issue list --json number,title,body,labels,author` prints; asked of
             GitHub when not given
  --keep     a file that holds the answers; a run that was stopped goes on from it
  --read     an issue of another account whose program was read and may run; may be repeated
  NUMBER     only these issues; the author still counts

Left to a person: an issue that needs more than one file, a second run or another command, and a
program that only takes more memory or time than it did; none of these shows here.

Each run has a time limit and a memory limit.  Exit code 0: the report is for a person to read.
"""
import argparse
import concurrent.futures
import json
import os
import re
import resource
import subprocess
import tempfile

import release_compare as rc

BLOCK = re.compile(r"^[ \t]*```(?:loft|rust)[^\n]*\n(.*?)^[ \t]*```", re.M | re.S)
WHOLE = re.compile(r"^\s*(?:pub\s+)?fn (?:main|test\w*)\s*\(", re.M)
OLD_SPELLING = [(re.compile(r"\boperator drop\s*\("), "fn OpDrop("), (re.compile(r"\boperator copy\s*\("), "fn OpCopy(")]
ERROR = re.compile(r"^\s*(?:Error|error|panic|FAIL|Fatal)\b.*$", re.M | re.I)
REFUSED = re.compile(r"^\s*(?:Error|error|Fatal)(?:\[[\w-]+\])?:", re.M)
RAN = re.compile(r"assertion failed|panicked|panic: |freed twice|released twice|runtime error", re.I)
MEMORY = 6 << 30
# Whose programs run unread: the owner, and the repository's own workflows as `gh` and the API name them
# (no person can have a name with a `/` or a `[`).
OURS = {"jjstwerff", "app/github-actions", "github-actions[bot]"}


def issues(path, only):
    if path:
        with open(path, encoding="utf-8") as f:
            found = json.load(f)
    else:
        found = json.loads(subprocess.run(
            ["gh", "issue", "list", "-R", rc.REPO, "--label", "bug", "--state", "open", "--limit", "1000",
             "--json", "number,title,body,labels,author"], check=True, capture_output=True, text=True).stdout)
    return sorted((i for i in found if not only or i["number"] in only), key=lambda i: i["number"])


def ours(issue):
    """Is the issue filed by an account whose programs run unread?  One without an author is not."""
    return ((issue.get("author") or {}).get("login") or "") in OURS


def examples(body):
    """The whole programs among the `loft` and `rust` blocks of an issue."""
    return [b for b in BLOCK.findall((body or "").replace("\r\n", "\n")) if WHOLE.search(b)]


def bound():
    resource.setrlimit(resource.RLIMIT_AS, (MEMORY, MEMORY))


def answer(binary, src, native, limit):
    """What `binary` makes of `src`: {exit, said, errors, left, refused}."""
    with tempfile.TemporaryDirectory() as here:
        at = os.path.join(here, "example.loft")
        with open(at, "w", encoding="utf-8") as f:
            f.write(src)
        env = {k: v for k, v in os.environ.items() if not k.startswith("LOFT_")}
        env.update(LOFT_TIMEOUT=str(limit), LOFT_LEAK_CHECK="1", LOFT_NATIVE_LEAK_CHECK="1",
                   XDG_CACHE_HOME=os.path.join(here, "cache"), LOFT_MEMORY_LIMIT="1G")
        how = [] if rc.MAIN.search(src) else ["--tests"]
        cmd = [binary, "--no-warnings", *how, "--native" if native else "--interpret", at]
        try:
            p = subprocess.run(cmd, cwd=here, env=env, stdin=subprocess.DEVNULL, capture_output=True,
                               timeout=limit + 30, preexec_fn=bound)
        except subprocess.TimeoutExpired:
            return {"exit": None, "said": "", "errors": ["out of time"], "left": 0, "refused": False}
        out, err = (t.decode("utf-8", "replace").replace(here, "") for t in (p.stdout, p.stderr))
    left = rc.LEFT.search(err)
    errors = [re.sub(r"\s+at /?\S*example\.loft[:\d]*|pc=\d+|#\d+", "", e).strip() for e in ERROR.findall(err)]
    return {"exit": p.returncode, "said": out, "errors": errors, "left": int(left[1]) if left else 0,
            "refused": p.returncode != 0 and not out.strip() and bool(REFUSED.search(err)) and not RAN.search(err)}


def old_spelling(src):
    for new, old in OLD_SPELLING:
        src = new.sub(old, src)
    return rc.MARKS.sub("", src)


def kind_of(a):
    """What two answers are compared by.  Of an error its first clause, since its advice is reworded;
    a refusal is one whatever its exit code, which differs between releases."""
    return "refused" if a["refused"] else a["exit"], a["said"], a["left"], [re.split(r" — |; | \(", e)[0].strip() for e in a["errors"]]


def judge(old, new):
    """The verdict over the pairs (release, new build), one for each example and backend."""
    if all(kind_of(a) == kind_of(b) for a, b in zip(old, new)):
        return "same"
    if all(a["refused"] and not b["refused"] for a, b in zip(old, new) if kind_of(a) != kind_of(b)):
        return "refused"
    return "differs"


def shown(a):
    lines = [f"exit {a['exit']}" + (f", {a['left']} stores left" if a["left"] else "") + (", refused" if a["refused"] else "")]
    lines += [f"| {x[:160]}" for x in a["said"].splitlines()[:12]] + [f"! {x[:220]}" for x in a["errors"][:4]]
    return "\n".join("      " + x for x in lines)


def one(issue, old, new, limit):
    programs = examples(issue["body"])
    if not programs:
        return "none", []
    runs = [(n, native, answer(old, old_spelling(src), native, limit), answer(new, src, native, limit))
            for n, src in enumerate(programs, 1) for native in (False, True)]
    return judge([r[2] for r in runs], [r[3] for r in runs]), runs


def kept(path):
    """The answers an earlier run left in `path`: {number: (verdict, runs)}."""
    out = {}
    if path and os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            for line in f:
                number, verdict, runs = json.loads(line)
                out[number] = (verdict, runs)
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--new", required=True, help="the loft of this commit")
    p.add_argument("--old", help="the release's loft; fetched when not given")
    p.add_argument("--issues", help="the issues as JSON; asked of GitHub when not given")
    p.add_argument("--keep", help="the file the answers are kept in, one line for each issue")
    p.add_argument("--jobs", type=int, default=2)
    p.add_argument("--timeout", type=int, default=60, help="seconds for one run")
    p.add_argument("--read", type=int, action="append", default=[], metavar="N",
                   help="run this issue of another account: its program was read")
    p.add_argument("number", nargs="*", type=int)
    a = p.parse_args()
    found = issues(a.issues, set(a.number))
    with tempfile.TemporaryDirectory() as into:
        release, old = (rc.version_of(a.old), os.path.abspath(a.old)) if a.old else rc.last_release(into)
        done = kept(a.keep)

        def ask(issue):
            if not ours(issue) and issue["number"] not in a.read:
                return "other", []
            if issue["number"] in done:
                return done[issue["number"]]
            verdict, runs = one(issue, old, os.path.abspath(a.new), a.timeout)
            if a.keep:
                with open(a.keep, "a", encoding="utf-8") as f:
                    f.write(json.dumps([issue["number"], verdict, runs]) + "\n")
            return verdict, runs

        with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
            got = list(pool.map(ask, found))
    for kind in ("differs", "refused", "same", "none"):
        rows = [(i, runs) for i, (k, runs) in zip(found, got) if k == kind]
        print(f"\n## {kind}: {len(rows)}\n")
        for i, runs in rows:
            labels = {x["name"] for x in i["labels"]} & {"regression", "fixed-pending-merge"}
            print(f"#{i['number']} {i['title']}" + (f"  [{', '.join(sorted(labels))}]" if labels else ""))
            for n, native, before, now in runs:
                where = f"example {n}, {'--native' if native else 'interpreter'}"
                if kind_of(before) == kind_of(now):
                    print(f"   {where}, both:\n{shown(now)}")
                else:
                    print(f"   {where}, {release}:\n{shown(before)}\n   {where}, now:\n{shown(now)}")
    others = [f"#{i['number']}" for i, (k, _) in zip(found, got) if k == "other"]
    if others:
        print(f"\n## other: {len(others)}\n\nfrom another account, not run: {' '.join(others)}")
    print(f"\n{len(found)} open bugs beside {release}: " + ", ".join(
        f"{sum(k == kind for k, _ in got)} {kind}" for kind in ("same", "differs", "refused", "none", "other")))


if __name__ == "__main__":
    main()
