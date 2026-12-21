#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 quiet-answers: run every probe here on both backends against its own header.

    python3 check.py LOFT [FILE…]        LOFT = the loft binary; seconds, no corpus

A probe states what it prints TODAY:
    // EXPECT: line              the program's output, line by line, on both backends
    // EXPECT-INTERPRET: line    the same, for --interpret only
    // REFUSED: text             the program does not compile; the message holds `text`
    // REFUSED-NATIVE: text      the same, for --native only
    // WARNS: text               a warning that holds `text` is printed
A row reads `ok` when the build answers as the header says, `MOVED` when it does not: a
ruling that is built moves its probes, and the header is then rewritten with the ruling.
"""
import pathlib
import shutil
import subprocess
import sys
import tempfile


def run(loft, mode, path):
    env = {"LOFT_TIMEOUT": "120", "PATH": "/usr/bin:/bin"}
    with tempfile.TemporaryDirectory() as tmp:  # a native run leaves a cache beside the file
        shutil.copy(path, tmp)
        p = subprocess.run([loft, mode, path.name], cwd=tmp, env=env, timeout=300,
                           capture_output=True, text=True)
    return p.returncode, p.stdout.splitlines(), p.stdout + p.stderr


def verdict(loft, mode, path):
    tags = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("// ") and ": " in line:
            key, text = line[3:].split(": ", 1)
            tags.setdefault(key, []).append(text)
    side = "INTERPRET" if mode == "--interpret" else "NATIVE"
    code, out, both = run(loft, mode, path)
    refused = tags.get("REFUSED", []) + tags.get("REFUSED-" + side, [])
    if refused:
        return code != 0 and all(t in both for t in refused)
    expect = tags.get("EXPECT", []) + tags.get("EXPECT-" + side, [])
    warned = all(t in both for t in tags.get("WARNS", []))
    return code == 0 and bool(expect) and out == expect and warned


def main():
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        print(__doc__)
        return
    loft = str(pathlib.Path(sys.argv[1]).resolve())
    here = pathlib.Path(__file__).resolve().parent
    files = [pathlib.Path(a).resolve() for a in sys.argv[2:]] or sorted(here.glob("*.loft"))
    moved = 0
    for path in files:
        row = [("ok" if verdict(loft, m, path) else "MOVED") for m in ("--interpret", "--native")]
        moved += row.count("MOVED")
        print(f"{path.name:52} interpret:{row[0]:6} native:{row[1]}")
    sys.exit(1 if moved else 0)


if __name__ == "__main__":
    main()
