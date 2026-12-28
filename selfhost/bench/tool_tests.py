#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run the tests that lie beside a tool, `tools/<name>/tests/`, on one built program of it.

    selfhost/bench/tool_tests.py NAME [--exe FILE] [--loft FILE]

GitHub offers a tool only when they pass (`scripts/lil_tools_publish.py`).  `--exe` takes any
program instead of this checkout's build, so a script that runs a changed tool in the interpreter
is one as well.

A test is a program, `tests/<test>.loft`.  What is done with it stands in `tests/<test>.steps`, or
in `tests/steps`, for each program that has no file of its own.  A step is a line:

    {loft} --emit-image {out}/p.img {program}     run this; it has to exit 0
    LOFT_X=1 {tool} {out}/p.img > {out}/said      the same with a variable set, its output in a file
    exit 2 {tool} {root}/Makefile {out}/p.c x     run this; it has to exit 2
    same {out}/p.c {out}/rust.c                   the two files hold the same bytes
    says no program image                         the step before printed this, line ends read as spaces

`{tool}` and `{loft}` are the two programs, `{program}` is the test, `{root}` the checkout, and
`{out}` a directory of the test's own, empty when it starts and the place each step runs in.  A line
that starts with `#` is a comment.
"""
import argparse
import concurrent.futures as cf
import glob
import os
import re
import shlex
import subprocess
import sys
import tempfile
import time

import scratch

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
STEP_SECONDS = 300


def _differ(a, b):
    """Where the files `a` and `b` part, or `None`."""
    with open(a, "rb") as x, open(b, "rb") as y:
        left, right = x.read(), y.read()
    if left == right:
        return None
    left, right = left.splitlines(), right.splitlines()
    at = next((i for i, (p, q) in enumerate(zip(left, right)) if p != q), min(len(left), len(right)))
    shown = [side[at].decode("utf-8", "replace").strip()[:160] if at < len(side) else "(the end)" for side in (left, right)]
    return f"line {at + 1} differs:\n  {os.path.basename(a)}: {shown[0]}\n  {os.path.basename(b)}: {shown[1]}"


def _steps(program):
    """The step lines for the test `program`."""
    own = program.removesuffix(".loft") + ".steps"
    path = own if os.path.isfile(own) else os.path.join(os.path.dirname(program), "steps")
    with open(path, encoding="utf-8") as fh:
        lines = [line.strip() for line in fh]
    return [line for line in lines if line and not line.startswith("#")]


def _run_test(program, exe, loft):
    """Why the test `program` fails, or `None`."""
    with tempfile.TemporaryDirectory(prefix="loft-tool-test-") as out:
        known = {"tool": exe, "loft": loft, "program": program, "root": ROOT, "out": out}
        env = {**os.environ, "LOFT_NO_WARNINGS": "1", "LOFT_NO_CACHE": "1"}
        printed = ""
        for step in _steps(program):
            try:
                words = [w.format_map(known) for w in shlex.split(step)]
            except (KeyError, ValueError, IndexError) as e:
                return f"{step}\n  is no step: {e}"
            if words[0] == "same" and len(words) == 3:
                try:
                    why = _differ(*words[1:])
                except OSError as e:
                    why = str(e)
            elif words[0] == "says":
                want = " ".join(words[1:])
                why = None if want in " ".join(printed.split()) else f"it printed:\n  {printed.strip()[-600:]}"
            else:
                want = 0
                if words[0] == "exit":
                    want, words = int(words[1]), words[2:]
                into = words.pop() if words[-2:-1] == [">"] else None
                given = dict(env)
                while re.match(r"[A-Z_]+=", words[0]):
                    given.update([words.pop(0).split("=", 1)])
                try:
                    p = subprocess.run(words[:-1] if into else words, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                       cwd=out, env=given, timeout=STEP_SECONDS)
                    printed = p.stdout.decode("utf-8", "replace")
                    if into:
                        with open(into, "wb") as fh:
                            fh.write(p.stdout)
                    why = None if p.returncode == want else f"exit {p.returncode}:\n  {printed.strip()[-600:]}"
                except (OSError, subprocess.TimeoutExpired) as e:
                    why = str(e)
            if why:
                return f"{step}\n  {why}"
    return None


def programs(name):
    """The tests of the tool `name`."""
    return sorted(glob.glob(os.path.join(ROOT, "tools", name, "tests", "*.loft")))


def failures(name, exe, loft, jobs=4):
    """`(test, why)` of each test of the tool `name` that `exe` fails."""
    tests = programs(name)
    with cf.ThreadPoolExecutor(jobs) as pool:
        got = pool.map(lambda t: _run_test(t, os.path.abspath(exe), os.path.abspath(loft)), tests)
        return [(os.path.basename(t), why) for t, why in zip(tests, got) if why]


def report(name, exe, loft):
    """Run them and say how it went: the exit code.  A tool without tests fails: nothing was shown."""
    begin = time.monotonic()
    count = len(programs(name))
    if not count:
        print(f"{name}: tools/{name}/tests holds no test")
        return 1
    failed = failures(name, exe, loft)
    for test, why in failed:
        print(f"{name}: {test} fails: {why}")
    print(f"{name}: {count - len(failed)} of its {count} tests pass ({time.monotonic() - begin:.0f} s)")
    return 1 if failed else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("name", choices=tuple(scratch.tools()))
    ap.add_argument("--exe", help="default: the build this checkout uses, made when there is none")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    o = ap.parse_args()
    exe = o.exe or scratch.build_tool(ROOT, os.path.abspath(o.loft), o.name, {**os.environ, "LOFT_NO_WARNINGS": "1"})
    return report(o.name, exe, o.loft)


if __name__ == "__main__":
    sys.exit(main())
