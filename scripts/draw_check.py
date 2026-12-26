#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Do programs that draw still draw?

Runs tests of the published drawing libraries (loft-libs-graphics) with this loft, on the
interpreter and compiled, on an X server that draws in memory: the painter of `graphics`, and every
test of `stage`.  A program of this repository opens no window, so only these tests see a change
of loft that breaks drawing.

  scripts/draw_check.py --libs DIR            DIR: a checkout of loft-lang/loft-libs-graphics
  scripts/draw_check.py --libs DIR --loft F   with the loft F (default target/release/loft)

Needs `Xvfb` and Mesa's software OpenGL.  A test that finds nothing to draw on fails here
(`GRAPHICS_TEST_MUST_DRAW`), where it would otherwise return at once and pass.

Exit 0: all pass.  1: a test failed.  2: a part this check needs is missing.
"""
import argparse
import contextlib
import os
import shutil
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# `(package, what `loft --tests` is given)`.
TESTS = (("graphics", "tests/painter.loft"), ("stage", "tests"))
# As the library's own CI runs them (`library-ci-reusable.yml`): a test that cannot draw fails, the
# store checks are armed, and memory is overwritten as it is freed.
ARMED = {"GRAPHICS_TEST_MUST_DRAW": "1", "LOFT_STORE_GUARD": "1", "LOFT_TIMEOUT": "240",
         "MALLOC_PERTURB_": "165", "GLIBC_TUNABLES": "glibc.malloc.tcache_count=0"}


def legs():
    return [(package, tests, mode) for mode in ("--interpret", "--native") for package, tests in TESTS]


@contextlib.contextmanager
def display():
    """The name of an X server that draws in memory, on a number that is free."""
    read, write = os.pipe()
    server = subprocess.Popen(["Xvfb", "-displayfd", str(write), "-screen", "0", "1920x1200x24", "-nolisten", "tcp"],
                              pass_fds=(write,), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    os.close(write)
    try:
        with os.fdopen(read) as fh:
            number = fh.readline().strip()   # empty when the server ended without one
        yield f":{number}" if number else None
    finally:
        server.terminate()
        server.wait()


def run(loft, libs, screen, package, tests, mode):
    """`(passed, output, seconds)` of one leg."""
    t = time.monotonic()
    done = subprocess.run([loft, mode, "--tests", tests], cwd=os.path.join(libs, package),
                          env={**os.environ, **ARMED, "DISPLAY": screen}, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True, errors="replace")
    # A leg that ran no test passed nothing.
    ran = "test result: ok." in done.stdout and "ok. 0 passed" not in done.stdout
    return done.returncode == 0 and ran, done.stdout, time.monotonic() - t


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--libs", required=True, metavar="DIR")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"), metavar="FILE")
    a = ap.parse_args()
    loft, libs = os.path.abspath(a.loft), os.path.abspath(a.libs)
    if not os.path.isfile(loft):
        print(f"no loft at {loft}")
        return 2
    if not shutil.which("Xvfb"):
        print("Xvfb is not installed")
        return 2
    missing = [p for p, t in TESTS if not os.path.exists(os.path.join(libs, p, t))]
    if missing:
        print(f"{libs} holds no tests of {', '.join(missing)}: is it a checkout of loft-libs-graphics?")
        return 2
    failed = []
    with display() as screen:
        if not screen:
            print("Xvfb did not start")
            return 2
        for package, tests, mode in legs():
            ok, said, took = run(loft, libs, screen, package, tests, mode)
            print(f"{'ok' if ok else 'FAILED':6}  {package} {tests} {mode}  {took:.0f} s", flush=True)
            if not ok:
                failed.append(f"{package} {mode}")
                print("\n".join(said.splitlines()[-40:]), flush=True)
    if failed:
        print(f"drawing is broken: {', '.join(failed)}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
