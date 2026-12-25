#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Does GitHub's per-file state spare a fresh checkout the whole build of a check tool?

    selfhost/bench/state_proof.py --loft FILE

Changes one letter in a message of one source file of `lil_vm`, so that its length stays, and
builds the tool.  The state offered on GitHub must leave one library front end and at most two C
compiles (the file and the unit that holds what the files share).  The checkout keeps the edit:
run it where nothing else is done, as the job `state` of tools-build.yml does.
"""
import argparse
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
TOOL = "lil_vm"
# Of the check tools `lil_vm` alone has this file, so the others are fetched as they are offered.
LEAF = "lib/loft_vm/src/files.loft"


def edited(text):
    """`text` with the case of one letter changed, in the longest message its code holds."""
    messages = [m for line in re.finditer(r"^(?!\s*//).*$", text, re.M)
                for m in re.finditer(r'"([^"{}\\]*[a-zA-Z] [^"{}\\]*)"', line[0])
                for m in [(len(m[1]), line.start() + m.start(1), m[1])]]
    if not messages:
        sys.exit(f"{LEAF} holds no message to change: name another file")
    _, at, message = max(messages)
    at += re.search("[a-zA-Z]", message).start()
    return text[:at] + text[at].swapcase() + text[at + 1:]


def ran(report, phase):
    """How many processes `LOFT_BUILD_TIMES` reports for `phase`, or `None` where it names none or
    says that the state held nothing."""
    line = re.search(rf"^\s*(?:check tools: )?{phase}\s+wall .*$", report, re.M)
    if line is None or ", none:" in line[0]:
        return None
    count = re.search(r"\b(\d+) process(?:es)? at most", line[0])
    return int(count[1]) if count else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--loft", required=True)
    o = ap.parse_args()
    leaf = os.path.join(ROOT, LEAF)
    with open(leaf, encoding="utf-8", newline="") as fh:
        text = fh.read()
    with open(leaf, "w", encoding="utf-8", newline="") as fh:
        fh.write(edited(text))
    p = subprocess.run([sys.executable, os.path.join(ROOT, "scripts", "lil_tools_publish.py"), "--loft",
                        os.path.abspath(o.loft), "--build", TOOL], stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                       text=True)
    print(p.stdout, flush=True)
    if p.returncode:
        return p.returncode
    fronts, compiles = ran(p.stdout, "library front ends"), ran(p.stdout, "C compiles")
    print(f"one file changed: {fronts} library front ends, {compiles} C compiles")
    if fronts != 1 or compiles not in (1, 2):
        print("wanted 1, and 1 or 2: the state offered does not hold in this checkout")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
