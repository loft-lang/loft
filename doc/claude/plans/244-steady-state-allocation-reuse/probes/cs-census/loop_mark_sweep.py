#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN244 step 3b — mark every loop the `loop-without-end` warning names (`@FR-F-Ends`).

    loop_mark_sweep.py LOFT ROOT… [--apply] [--reason TEXT] [--jobs N] [--refused FILE] [--code C]

Compiles every `.loft` file under each ROOT (or the ROOT itself, a file) with `loft --check`, from its package root (the
nearest directory with a `loft.toml`, else the file's own), as `cs_census_run.sh` does; a file
under `tests/` is compiled too, as an entry that pulls its package in.  Every
`warning[loop-without-end]` is kept once, by its position.  Without `--apply` it lists them;
with it, it writes `#ends "<reason>"` (default `inherited`: a reason nobody has written yet, and
a grep for the ones still owed) on a line of its own above each loop, at the loop's
indentation.  A loop that does not start its line takes the marker before its keyword, on the
same line, and is listed so a reader can move it.

The warning decides what is marked, not a text search: a package whose `loft` floor predates
the coding standard is not warned, and a marker there would break that floor's users.

A file that does not compile reports no warning, so it reads as having no unmarked loop: an
`--apply` that breaks a file hides the break from the next dry run.  `--refused FILE` lists
the files that do not compile; take that list before `--apply` and again after, and read
every file that is new on it.

Compiling writes caches beside a package: run it on COPIES of other projects' trees.
"""
import argparse
import concurrent.futures
import os
import re
import subprocess
import sys

AT = re.compile(r"^\s*--> (.+):(\d+):(\d+)\s*$")


def package_root(f):
    d = os.path.dirname(f)
    while d != "/" and not os.path.exists(os.path.join(d, "loft.toml")):
        d = os.path.dirname(d)
    return os.path.dirname(f) if d == "/" else d


def sources(roots):
    for root in roots:
        if os.path.isfile(root):
            yield os.path.realpath(root)
            continue
        for dirpath, dirs, files in os.walk(root):
            dirs[:] = [x for x in dirs if x not in (".loft", "native-auto", "target", ".git")]
            for name in files:
                if name.endswith(".loft"):
                    yield os.path.realpath(os.path.join(dirpath, name))


def check(loft, f, warn):
    env = dict(os.environ, LOFT_NO_CACHE="1", LOFT_TIMEOUT="120")
    try:
        out = subprocess.run([loft, "--check", f], cwd=package_root(f), env=env,
                             capture_output=True, text=True, timeout=300)
    except subprocess.TimeoutExpired:
        return [], False
    lines = (out.stdout + out.stderr).splitlines()
    found = []
    for i, line in enumerate(lines):
        if warn.search(line):
            for nxt in lines[i + 1:i + 4]:
                m = AT.match(nxt)
                if m:
                    found.append((os.path.realpath(m.group(1)), int(m.group(2)), int(m.group(3))))
                    break
    # A file that does not compile reports no warning at all, so "no unmarked loop" from it
    # is no answer: the caller names every refused file.
    return found, not any(line.startswith("error") for line in lines)


def apply(sites, reason):
    by_file = {}
    for f, line, col in sites:
        by_file.setdefault(f, set()).add((line, col))
    inline = []
    for f, at in sorted(by_file.items()):
        text = open(f, encoding="utf-8").read().split("\n")
        for line, col in sorted(at, reverse=True):
            src = text[line - 1]
            before = src[:col - 1]
            marker = f'#ends "{reason}"'
            if before.strip() == "":
                text.insert(line - 1, before + marker)
            else:
                text[line - 1] = before + marker + " " + src[col - 1:]
                inline.append(f"{f}:{line}")
        open(f, "w", encoding="utf-8").write("\n".join(text))
    return inline


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("loft")
    ap.add_argument("roots", nargs="+")
    ap.add_argument("--apply", action="store_true")
    ap.add_argument("--reason", default="inherited")
    ap.add_argument("--jobs", type=int, default=6)
    ap.add_argument("--code", default="loop-without-end",
                    help="the warning to list: `stale-loop-mark` lists the markers on loops that "
                    "end of their own (never with --apply: those markers are removed by hand)")
    ap.add_argument("--refused", help="write the files that do not compile here, one a line: "
                    "a sweep is checked by the same list before and after --apply")
    o = ap.parse_args()
    o.loft = os.path.realpath(o.loft)
    warn = re.compile(r"warning\[" + re.escape(o.code) + r"\]")
    files = sorted(set(sources(o.roots)))
    sites, refused = set(), []
    with concurrent.futures.ThreadPoolExecutor(o.jobs) as ex:
        for f, (found, ok) in zip(files, ex.map(lambda f: check(o.loft, f, warn), files)):
            sites.update(found)
            if not ok:
                refused.append(f)
    if o.refused:
        with open(o.refused, "w", encoding="utf-8") as out:
            out.writelines(f + "\n" for f in refused)
    roots = [os.path.realpath(r) + ("" if os.path.isfile(r) else "/") for r in o.roots]
    sites = sorted(s for s in sites if any(s[0] == r or s[0].startswith(r) for r in roots))
    for f, line, col in sites:
        print(f"{f}:{line}:{col}")
    print(f"{len(sites)} warned loop(s) in {len({s[0] for s in sites})} file(s), "
          f"{len(files) - len(refused)} of {len(files)} file(s) compiled, "
          f"{len(refused)} refused (unread: --refused names them)", file=sys.stderr)
    if o.apply:
        for at in apply(sites, o.reason):
            print(f"inline: {at}", file=sys.stderr)


if __name__ == "__main__":
    main()
