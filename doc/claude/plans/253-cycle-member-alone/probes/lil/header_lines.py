#!/usr/bin/env python3
"""The header lines loft in loft writes, held against Rust's, for one program.

    header_lines.py RUST PORT PROGRAM_DIR [--lines]

PROGRAM_DIR holds `main.loft` and its libraries in `lib/`.  Each executable builds a copy of it per
file; the `.hdr.keys` files are then compared as sets of lines, counted by the line's first word.
`--lines` prints the lines that differ.  The exit code is 0 where every line is the same;
`@build`, `@api` and `@components` are left out: each is a compiler's own signature or hash, read
back by that compiler alone.

PORT is the executable of `selfhost/front/loft.loft`, with LOFT_LIL_STD_STORE and LOFT_RUNTIME_DIR
set.  An executable that writes no header is refused (VOID): nothing would be compared.
"""

import argparse
import collections
import os
import shutil
import subprocess
import sys
import tempfile


def headers(loft, program, work):
    """The `.hdr.keys` files that `loft` writes for a copy of `program`, by name."""
    shutil.copytree(program, work, ignore=shutil.ignore_patterns(".loft"))
    # The port names files from PWD, which a new working directory does not move.
    env = {**os.environ, "LOFT_PER_FILE": "1", "PWD": work}
    run = subprocess.run([loft, "--native", "--lib", "lib", "main.loft"], cwd=work, env=env,
                         capture_output=True, text=True, timeout=100, check=False)
    found = {}
    for top, _, names in os.walk(os.path.join(work, ".loft")):
        for name in names:
            if name.endswith(".hdr.keys"):
                with open(os.path.join(top, name), encoding="utf-8") as f:
                    found[name] = [x for x in f.read().splitlines() if not x.startswith(OWN)]
    if run.returncode != 0 or not found:
        sys.exit(f"VOID: {loft} exit {run.returncode}, {len(found)} headers\n{run.stderr[-400:]}")
    return found


OWN = ("@build ", "@api ", "@components ")


def kind(line):
    """What a line is counted under: its first word, or `(key)` for the count and a type key."""
    return line.split(" ")[0] if line.startswith("@") else "(key)"


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("rust")
    ap.add_argument("port")
    ap.add_argument("program")
    ap.add_argument("--lines", action="store_true", help="print the lines that differ")
    o = ap.parse_args()
    with tempfile.TemporaryDirectory(prefix="header-lines-") as tmp:
        tmp = os.path.realpath(tmp)
        rust = headers(os.path.abspath(o.rust), o.program, os.path.join(tmp, "rust"))
        port = headers(os.path.abspath(o.port), o.program, os.path.join(tmp, "port"))
    table = collections.defaultdict(lambda: [0, 0, 0])
    for name in sorted(set(rust) | set(port)):
        a = collections.Counter(rust.get(name, []))
        b = collections.Counter(port.get(name, []))
        for line in sorted(a | b):
            row = table[kind(line)]
            row[0] += min(a[line], b[line])
            row[1] += max(0, a[line] - b[line])
            row[2] += max(0, b[line] - a[line])
            if o.lines and a[line] != b[line]:
                print(f"{name} {'rust' if a[line] > b[line] else 'port'}: {line[:200]}")
    print(f"{'line':<16} same  rust only  port only")
    for name, (same, left, right) in sorted(table.items()):
        print(f"{name:<16} {same:4} {left:10} {right:10}")
    return 1 if any(r[1] or r[2] for r in table.values()) else 0


if __name__ == "__main__":
    sys.exit(main())
