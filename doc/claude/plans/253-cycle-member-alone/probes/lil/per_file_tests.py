#!/usr/bin/env python3
"""Rust's own tests of the per-file build, run over another executable.

    per_file_tests.py EXE [--target DIR] [--jobs N] [--known FILE] [--log FILE] [FILTER…]

`tests/per_file_build.rs` runs the `loft` cargo built beside it, by a path fixed when it is
compiled.  This builds the tests in a target directory of their own, puts a script that runs EXE at
that path, runs the tests, and puts the Rust binary back.  With EXE the executable of
`selfhost/front/loft.loft` (LOFT_LIL_STD_STORE and LOFT_RUNTIME_DIR set) a test that passes shows
one property of the per-file build the port has.

--known names a file of tests known to fail, one a line; the exit is 1 when a test outside it
fails, or when one in it passes.  Without it the failing tests are printed and the exit is 0.
--log keeps what the tests printed.
"""

import argparse
import os
import pathlib
import re
import shlex
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[6]


def test_binary(target):
    cargo = ["cargo", "test", "--test", "per_file_build", "--no-run"]
    env = {**os.environ, "CARGO_TARGET_DIR": str(target)}
    got = subprocess.run(cargo, cwd=ROOT, env=env, capture_output=True, text=True, check=False)
    found = re.search(r"Executable .*\((.*per_file_build-[0-9a-f]+[^)]*)\)", got.stderr)
    if got.returncode != 0 or not found:
        sys.exit(got.stderr[-3000:])
    return (ROOT / found.group(1)).resolve()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("exe")
    ap.add_argument("filters", nargs="*")
    ap.add_argument("--target", default=str(ROOT / "target" / "per-file-tests"))
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--known")
    ap.add_argument("--log")
    a = ap.parse_args()
    exe = pathlib.Path(a.exe).resolve()
    target = pathlib.Path(a.target).resolve()
    loft = target / "debug" / "loft"
    held = target / "debug" / "loft.rust"
    if held.exists():
        os.replace(held, loft)
    tests = test_binary(target)
    os.replace(loft, held)
    try:
        # The tests clear `LOFT_*`, so the script sets what EXE needs.
        needs = {"LOFT_SELF_EXE": str(exe),
                 **{k: os.environ[k] for k in ("LOFT_LIL_STD_STORE", "LOFT_RUNTIME_DIR") if k in os.environ}}
        sets = " ".join(f"{k}={shlex.quote(v)}" for k, v in needs.items())
        shim = (f'#!/bin/sh\nexport {sets} PWD="$(pwd -P)"\n'
                f'exec {shlex.quote(str(exe))} "$@"\n')
        loft.write_text(shim, encoding="utf-8")
        loft.chmod(0o755)
        run = subprocess.run([str(tests), "--test-threads", str(a.jobs), *a.filters], cwd=ROOT,
                             capture_output=True, text=True, errors="replace", check=False)
    finally:
        loft.unlink(missing_ok=True)
        shutil.move(held, loft)
    if a.log:
        pathlib.Path(a.log).write_text(run.stdout + run.stderr, encoding="utf-8")
    verdicts = dict(re.findall(r"^test (\S+) \.\.\. (ok|FAILED)$", run.stdout, re.M))
    if not verdicts:
        sys.exit("VOID: no test ran\n" + run.stderr[-2000:])
    failed = {t for t, v in verdicts.items() if v == "FAILED"}
    print(f"{len(verdicts) - len(failed)} of {len(verdicts)} pass")
    if a.filters:
        print(run.stdout[run.stdout.find("failures:"):] if failed else "", end="")
    if not a.known:
        for t in sorted(failed):
            print(f"fails  {t}")
        return 0
    lines = pathlib.Path(a.known).read_text(encoding="utf-8").splitlines()
    known = {x for x in lines if x and not x.startswith("#")}
    new = sorted(failed - known)
    cured = sorted(t for t in known if verdicts.get(t) == "ok")
    for t in new:
        print(f"fails, not known  {t}")
    for t in cured:
        print(f"passes, take it off the list  {t}")
    return 1 if new or cured else 0


if __name__ == "__main__":
    sys.exit(main())
