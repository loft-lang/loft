#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""A library's `loft` floor held against the last published release of loft.

    last_release.py newest                              the last release's version
    last_release.py floor PACKAGE [--release V]         exit 1 when the package's floor is older
    last_release.py run PACKAGE… --loft BIN [--release V] [--day YYYYMMDD]
                                                        each package's tests on that release

A floor (`[package] loft`) is a promise: every loft from it on runs the package.  Library CI
builds loft `main`, so it cannot see a name that only `main` has; `run` tests the package with
the release its users have.  A package whose floor is newer than the release makes no promise
about it, and passes with a line saying so.  A pre-release is never the last release.

`--day` is the day of the loft commit the package's own CI tests with: the floor a package that
needs something newer than the release may name (PACKAGES.md § The `loft` floor).
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

try:
    import tomllib
except ModuleNotFoundError:  # Python before 3.11
    import tomli as tomllib  # type: ignore[no-redef]

VERSION = re.compile(r"\d+(\.\d+){0,2}")
LATEST = "repos/loft-lang/loft/releases/latest"
TEST_SECONDS = 600
# The first loft that reads the `#test` mark (`@FR-F-Test`).  An older one runs every function
# without parameters as a test and refuses the mark, which says nothing about the package.
TEST_MARK_SINCE = "2026.12.20261210"


def parts(version):
    """`2026.12` as (2026, 12, 0), so that it orders beside a full version."""
    numbers = [int(n) for n in version.split(".")]
    return tuple(numbers + [0] * (3 - len(numbers)))


def predicates(constraint):
    """(operator, version) for each part of a `loft` constraint, a bare version being `>=`.

    The grammar of `manifest::check_version`; what it calls malformed raises here."""
    out = []
    for part in constraint.split(","):
        m = re.fullmatch(r"(>=|<=|>|<|=)?\s*(\S+)", part.strip())
        if not m or not VERSION.fullmatch(m.group(2)):
            raise ValueError(f"`{part.strip()}` is not a version constraint")
        out.append((m.group(1) or ">=", parts(m.group(2))))
    return out


def floor_is(constraint, release):
    """`older`, `same` or `newer`: the constraint's lower bound beside `release`.

    A constraint with no lower bound promises every loft, so it is `older`."""
    lower = [v for op, v in predicates(constraint) if op in (">=", ">", "=")] if constraint else []
    if not lower:
        return "older"
    top, at = max(lower), parts(release)
    return "older" if top < at else "same" if top == at else "newer"


def manifest_floor(package):
    """The `[package] loft` line's value, empty when there is none."""
    with open(os.path.join(package, "loft.toml"), "rb") as fh:
        value = tomllib.load(fh).get("package", {}).get("loft", "")
    if not isinstance(value, str):
        raise ValueError("`[package] loft` is not a text")
    return value.strip()


def newest():
    """The version of the release GitHub calls latest, which a draft or a pre-release never is."""
    out = subprocess.run(["gh", "api", LATEST], capture_output=True, text=True, timeout=60)
    if out.returncode != 0:
        raise RuntimeError(f"the last loft release cannot be read: {out.stderr.strip()[:200]}")
    tag = json.loads(out.stdout).get("tag_name", "").removeprefix("v")
    if not VERSION.fullmatch(tag):
        raise RuntimeError(f"the last loft release has the tag `{tag}`, which is no version")
    return tag


def day_floor(release, day):
    """The floor that names a day of loft `main` after `release`."""
    year, month, _ = parts(release)
    return f">={year}.{month}.{day}"


def problem_lines(output):
    """The lines a reader acts on; the end of the output when none is marked as one."""
    marked = [ln for ln in output.splitlines() if re.match(r"\s*(FAIL|[Ee]rror|fatal|loft install:)", ln)]
    return (marked or [ln for ln in output.splitlines() if ln.strip()][-10:])[:20]


def without_test_marks(tests):
    """Take the `#test` lines out of the test files below `tests`; an empty line keeps the count."""
    for folder, _, files in os.walk(tests):
        for name in files:
            if name.endswith(".loft"):
                path = os.path.join(folder, name)
                with open(path, encoding="utf-8", newline="") as fh:
                    text = fh.read()
                with open(path, "w", encoding="utf-8", newline="") as fh:
                    fh.write(re.sub(r"(?m)^[ \t]*#test[ \t]*(?=\r?$)", "", text))


def tests_pass(package, loft, release):
    """`tests_run` in a copy beside the package, which stays as it is."""
    package = os.path.abspath(package)
    with tempfile.TemporaryDirectory(prefix=".last-release-", dir=os.path.dirname(package)) as copy:
        shutil.copytree(package, copy, dirs_exist_ok=True, symlinks=True)
        if parts(release) < parts(TEST_MARK_SINCE):
            without_test_marks(os.path.join(copy, "tests"))
        passed, said = tests_run(copy, loft)
        return passed, said.replace(copy, os.path.basename(package))


def tests_run(package, loft):
    """(passed, what was said) for `loft install` and the package's tests, interpreted."""
    for args in (["install"], ["--interpret", "--tests", "tests"]):
        try:
            done = subprocess.run([loft, *args], cwd=package, text=True, errors="replace", timeout=TEST_SECONDS,
                                  stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        except subprocess.TimeoutExpired:
            return False, f"`loft {' '.join(args)}` was still running after {TEST_SECONDS} s"
        if done.returncode != 0:
            return False, done.stdout
    return True, done.stdout


def run(packages, loft, release, day):
    """Each package's verdict, all of them printed; True when none is red."""
    summary, red = [], 0
    for package in packages:
        name = os.path.basename(os.path.normpath(package))
        try:
            constraint = manifest_floor(package)
            state = floor_is(constraint, release)
        except (OSError, ValueError) as why:
            print(f"::error::`{name}`: its `loft` floor cannot be read: {why}")
            summary.append(f"- ❌ `{name}`: its `loft` floor cannot be read: {why}")
            red += 1
            continue
        if state == "newer":
            print(f"{name}: needs loft {constraint}, newer than the last release {release} — not tested on it")
            continue
        passed, said = tests_pass(package, loft, release)
        if passed:
            print(f"{name}: its tests pass on loft {release}")
            continue
        red += 1
        claim = f'says `loft = "{constraint}"`' if constraint else "names no `loft` floor"
        cure = (f'If it needs what only loft `main` has, write `loft = "{day_floor(release, day)}"`.' if day
                else "If it needs what only loft `main` has, name the day of that change as its floor.")
        print(f"::error::`{name}` {claim}, and its tests do not pass on loft {release}, the last release.  {cure}")
        lines = problem_lines(said)
        print("\n".join(f"    {ln[:300]}" for ln in lines))
        summary += [f"### ❌ `{name}` — on loft {release}, the last release", "", f"It {claim}.  {cure}", "",
                    "```", *[ln[:300] for ln in lines], "```", ""]
    path = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary and path:
        with open(path, "a", encoding="utf-8") as fh:
            fh.write("\n".join(summary) + "\n")
    return red == 0


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("newest")
    fl = sub.add_parser("floor")
    fl.add_argument("package")
    fl.add_argument("--release")
    rn = sub.add_parser("run")
    rn.add_argument("packages", nargs="+")
    rn.add_argument("--loft", required=True)
    rn.add_argument("--release")
    rn.add_argument("--day", default="", type=lambda d: d if re.fullmatch(r"(\d{8})?", d) else ap.error("--day YYYYMMDD"))
    a = ap.parse_args(argv)
    try:
        if a.cmd == "newest":
            print(newest())
            return 0
        release = a.release or newest()
        if a.cmd == "run":
            return 0 if run(a.packages, os.path.abspath(a.loft), release, a.day) else 1
        constraint = manifest_floor(a.package)
        if floor_is(constraint, release) != "older":
            return 0
        said = f'its floor is `loft = "{constraint}"`' if constraint else "it names no `loft` floor"
        print(f'{said}, older than the last release: write `loft = ">={release}"`, or a day after it '
              f"when it needs what only loft `main` has")
        return 1
    except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as why:
        print(f"last_release: {why}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
