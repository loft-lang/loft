#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The unguarded null-producing sites of loft programs, listed or counted (@PLN248).

Each program is compiled to its image (`loft --emit-image`) and the images are read by
`tools/analyze/listing.loft`, which lists every call of an operator that has a `Nullable`
twin (`@FR-E-Report`): a site whose null nothing reads.  A site is counted for the files
named here only, so a library two programs use is counted once and only when it is named.

  scripts/analyze_listing.py tools/fmt lib/code.loft      # counts by kind, per 1000 lines
  scripts/analyze_listing.py --list prog.loft             # file:line:column kind
  scripts/analyze_listing.py --max 40 tools/fmt           # exit 1 when the count passed 40
  scripts/analyze_listing.py --entry lib/loft_ir/src/loft_ir.loft lib/loft_ir   # a package

Without `--entry` every file named is compiled on its own.  A package's parts compile only
through its entry, and slowly one by one, so `--entry` names what is compiled and the paths
say which files' sites count.  Lines are counted over the files the images hold, and a file
the compiler refuses is named on stderr and left out; exit 2 when nothing could be read.
"""
import argparse
import os
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def sources(args: list[str]) -> list[Path]:
    out: list[Path] = []
    for a in args:
        p = Path(a).resolve()
        if p.is_dir():
            out += sorted(q for q in p.rglob("*.loft") if "native-auto" not in q.parts and ".loft" not in q.parts)
        else:
            out.append(p)
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("paths", nargs="+")
    ap.add_argument("--list", action="store_true", help="every site, not the counts")
    ap.add_argument("--entry", action="append", default=[], help="compile this, list the paths")
    ap.add_argument("--max", type=int, help="fail when the number of sites passes this")
    ap.add_argument("--loft", default=os.environ.get("LOFT_BIN") or str(ROOT / "target/debug/loft"))
    ap.add_argument("--timeout", type=int, default=120, help="seconds for one compile")
    a = ap.parse_args()
    files = sources(a.paths)
    entries = [Path(e).resolve() for e in a.entry] or files
    env = dict(os.environ, LOFT_TIMEOUT=str(a.timeout))
    lines = 0
    with tempfile.TemporaryDirectory(prefix="loft-analyze-") as tmp:
        images: list[str] = []
        for n, f in enumerate(entries):
            image = os.path.join(tmp, f"{n}.store")
            r = subprocess.run([a.loft, "--emit-image", image, str(f)], env=env, cwd=ROOT,
                               capture_output=True, text=True, check=False)
            if r.returncode != 0 or not os.path.exists(image):
                print(f"not read: {f}", file=sys.stderr)
                continue
            images.append(image)
        if not images:
            return 2
        # No startup cache for the tool: writing its entry costs minutes on a debug build, and
        # a run without one takes seconds.
        env["LOFT_NO_CACHE"] = "1"
        tool = [a.loft, "--lib", "lib/loft_ir/src", "tools/analyze/listing.loft"]
        env["LOFT_TIMEOUT"] = str(max(a.timeout, 60 + 20 * len(images)))
        names = [str(f) for f in files]
        r = subprocess.run(tool + images + names, env=env, cwd=ROOT,
                           capture_output=True, text=True, check=False)
        held = subprocess.run(tool + ["--files"] + images + names, env=env, cwd=ROOT,
                              capture_output=True, text=True, check=False)
        if r.returncode != 0 or held.returncode != 0:
            sys.stderr.write(r.stderr or held.stderr)
            return 2
    read = [f for f in held.stdout.splitlines() if f]
    for f in read:
        lines += sum(1 for _ in open(f, encoding="utf-8", errors="replace"))
    sites = [s for s in r.stdout.splitlines() if s]
    if a.list:
        for s in sites:
            print(os.path.relpath(s.split(":", 1)[0], ROOT) + ":" + s.split(":", 1)[1])
    else:
        kinds = Counter(s.rsplit(" ", 1)[1] for s in sites)
        for kind, n in kinds.most_common():
            print(f"{kind:12} {n:6}  {1000 * n / max(lines, 1):6.1f} per 1000 lines")
        print(f"{'all':12} {len(sites):6}  {1000 * len(sites) / max(lines, 1):6.1f} per 1000 lines"
              f"  ({len(read)} of {len(files)} files, {lines} lines)")
    if a.max is not None and len(sites) > a.max:
        print(f"{len(sites)} unguarded sites, over the {a.max} allowed", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
