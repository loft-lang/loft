#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Does a checker still report a fault it is given?

    scripts/checker_control.py WORD COMMAND…     # e.g. AddressSanitizer cargo +nightly nextest run …

A check that is green for months says nothing when it cannot be red.  This runs the check's own command
over a fault made on purpose and wants it red FOR that fault: the command must fail and its output must
name WORD.  Exit: 0 it reported · 1 it did not, or it failed for another reason.
"""
import subprocess
import sys


def main():
    if len(sys.argv) < 3 or sys.argv[1] in ("-h", "--help"):
        print(__doc__)
        return 0 if "--help" in sys.argv or "-h" in sys.argv else 2
    word, command = sys.argv[1], sys.argv[2:]
    ran = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf-8", errors="replace")
    if ran.returncode != 0 and word in ran.stdout:
        print(f"ok: the fault made on purpose is reported ({word})")
        return 0
    print(ran.stdout[-6000:])
    print("::error::" + ("a fault made on purpose passes this check, so its green says nothing" if ran.returncode == 0
                         else f"the control failed for another reason than the fault: no `{word}` in its output"))
    return 1


if __name__ == "__main__":
    sys.exit(main())
