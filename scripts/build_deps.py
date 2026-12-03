#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The system packages the given manifests' `[native] build-deps` name, checked to be package
names, for a CI step to hand to `apt-get install`.

    build_deps.py PATH…          # each PATH a loft.toml, or a directory searched for them

Prints the names, sorted and space-separated, on one line (an empty line when none is
declared).  The field is read through `revalidate_matrix.native_policy`, its one reader.

A manifest is written by whoever publishes the package, and the step that installs these names
runs `sudo apt-get`: a value starting with `-` would reach apt as an option, and apt has options
that run a command.  So every name must be a Debian package name (lowercase letters, digits and
`+ . -`, starting with a letter or digit, at least two characters); one that is not is named
with its manifest on stderr and the script exits 1, installing nothing.  The step still passes
the names after `--`.  A path that does not exist (an unmatched shell glob) is skipped.
"""
import os
import pathlib
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from revalidate_matrix import native_policy  # noqa: E402

PACKAGE = re.compile(r"^[a-z0-9][a-z0-9+.-]+$")


def manifests(paths):
    for p in map(pathlib.Path, paths):
        if p.is_file():
            yield p
        elif p.is_dir():
            yield from sorted(p.rglob("loft.toml"))


def main(argv):
    if len(argv) < 2 or argv[1] in ("-h", "--help"):
        print(__doc__.strip())
        return 0 if len(argv) >= 2 else 2
    found, bad = set(), []
    for m in manifests(argv[1:]):
        try:
            _, deps = native_policy(m.read_text(encoding="utf-8"))
        except Exception:
            continue
        for d in (d.strip() for d in deps.split(",")):
            if not d:
                continue
            if PACKAGE.match(d):
                found.add(d)
            else:
                bad.append((m, d))
    for m, d in bad:
        print(f"::error file={m}::[native] build-deps names {d!r}, which is not a package name", file=sys.stderr)
    if bad:
        return 1
    print(" ".join(sorted(found)))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
