#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Build and run the C runtime's own tests (@PLN254 R17), with the C compiler alone.

    python3 src/c/tests/run.py [test ...]     every `src/c/tests/*.c`, or the ones named (`store`)

Each test file is built under each setting below and run; `CC` names the compiler (default `cc`).
The address and undefined-behaviour checkers are used where the compiler has them.  A line per build,
the failures in full, and 1 when one failed.
"""
import concurrent.futures
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
CC = os.environ.get("CC", "cc")
CHECKED = ["-fsanitize=address,undefined", "-fno-sanitize-recover=undefined"]

# What a test file is built with, beside the default: the switches that turn one policy of the
# allocator off, the poison that makes a stale address loud, and the build that checks its proofs.
SETTINGS = {
    # (No sanitizer in one of them: only there does a context keep a block.)
    "scratch": [["-fno-sanitize=all"], ["-DLOFT_STRICT"], ["-DLOFT_VERIFY"], ["-DLOFT_POISON", "-fno-sanitize=all"],
                ["-DLOFT_NO_TEXT_POOL", "-fno-sanitize=all"], ["-DLOFT_NO_KEEP", "-fno-sanitize=all"]],
    "replay": [["-DLOFT_NO_WILDERNESS"], ["-DLOFT_VERIFY"]],
    # (What macOS has for the program's end, on any POSIX host.)
    "process": [["-DLOFT_PROC_WATCHER"]],
    "store": [["-DLOFT_NO_WILDERNESS"], ["-DLOFT_NO_CARVE_IN_PLACE"], ["-DLOFT_POISON"]],
}
# Tests over sockets and child processes as Unix has them.
UNIX_ONLY = {"bytes", "told"}
# The builds whose `<test> layout` must print the same: they differ in the structure that holds a
# free block, never in which block a claim takes.
SAME_LAYOUT = {"store": [[], ["-DLOFT_NO_WILDERNESS"], ["-DLOFT_NO_CARVE_IN_PLACE"]]}


def run(cmd, **kw):
    return subprocess.run(cmd, capture_output=True, text=True, errors="replace", **kw)


def compile_test(test, flags, out, checked):
    libs = [] if sys.platform == "win32" else ["-lm", "-lpthread", "-ldl"]
    # -O1: the headers name routines a later header defines, and only the optimiser drops them.
    return run([CC, "-O1", "-g", "-w", *(CHECKED if checked else []), *flags, "-I", str(HERE.parent),
                "-I", str(HERE), str(HERE / f"{test}.c"), "-o", str(out), *libs])


def one(test, flags, out, checked):
    """The name of the build, whether it holds, what it said, and its layout."""
    name = " ".join([test, *flags])
    built = compile_test(test, flags, out, checked)
    if built.returncode:
        return name, False, "does not build:\n" + built.stderr, ""
    # A poison build keeps every buffer a growth leaves: that is its work, not a leak.
    env = {**os.environ, "TMPDIR": str(out.parent), "LOFT_TMPDIR": str(out.parent)}
    if "-DLOFT_POISON" in flags:
        env["ASAN_OPTIONS"] = "detect_leaks=0"
    try:
        ran = run([str(out)], timeout=600, env=env)
        layout = run([str(out), "layout"], timeout=600).stdout if flags in SAME_LAYOUT.get(test, []) else ""
    except subprocess.TimeoutExpired:
        return name, False, "does not end within ten minutes", ""
    return name, ran.returncode == 0, (ran.stdout if ran.returncode == 0 else ran.stdout + ran.stderr).strip(), layout


def main():
    if {"-h", "--help"} & set(sys.argv):
        print(__doc__)
        return 0
    names = sys.argv[1:] or sorted(p.stem for p in HERE.glob("*.c"))
    for n in names:
        if not (HERE / f"{n}.c").is_file():
            sys.exit(f"no test {n}.c in {HERE}")
    if sys.platform == "win32":
        for n in sorted(UNIX_ONLY & set(names)):
            print(f"skipped {n}: it needs Unix sockets and child processes")
        names = [n for n in names if n not in UNIX_ONLY]
    failed = 0
    with tempfile.TemporaryDirectory() as tmp:
        probe = Path(tmp) / "probe.c"
        probe.write_text("int main(void) { return 0; }\n", encoding="utf-8")
        built = run([CC, *CHECKED, str(probe), "-o", str(Path(tmp) / "probe")])
        checked = built.returncode == 0 and run([str(Path(tmp) / "probe")]).returncode == 0
        if not checked:
            print(f"{CC} has no address checker here: the tests run without it")
        jobs = [(t, f) for t in names for f in [[], *SETTINGS.get(t, [])]]
        with concurrent.futures.ThreadPoolExecutor(os.cpu_count() or 1) as pool:
            done = list(pool.map(lambda j: one(j[1][0], j[1][1], Path(tmp) / f"t{j[0]}", checked), enumerate(jobs)))
        for name, ok, said, _ in done:
            print(f"{'ok  ' if ok else 'FAIL'} {name}: {said if not ok else said.splitlines()[-1]}")
            failed += not ok
        for test in names:
            seen = {name: layout for name, ok, _, layout in done if ok and layout and name.split()[0] == test}
            if len(set(seen.values())) > 1:
                failed += 1
                (a, la), (b, lb) = next((x, y) for x in seen.items() for y in seen.items() if x[1] != y[1])
                at = next(i for i, (x, y) in enumerate(zip(la.splitlines(), lb.splitlines())) if x != y)
                print(f"FAIL {test}: `{a}` and `{b}` lay their blocks out differently from step {at}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
