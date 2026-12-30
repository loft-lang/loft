#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The walk census: fail when a program leaves a loop on the walk table that it did not before.

    scripts/walk_census.py              # census the self-hosted compiler's entry programs
    scripts/walk_census.py --changed REF    # …only the programs that a file changed since REF reaches
    scripts/walk_census.py --bless      # …and write what it counted as the new baseline
    LOFT_BIN=<loft> scripts/walk_census.py   # census another build (default target/release/loft)

Why
---
A walk over a vector steps plainly where the compiler proves nothing can move the vector under
it, and on the run-time walk table where it cannot (`(R-WalkPlain)`, `@C195`).  A change that
proves less sends walks back to the table: every answer stays right, so no test fails, and the
program only gets slower.  This census is what notices.  The rewrite census cannot: its benches
leave no walk on the table with or without such a change (@PLN241 open question 4).

How
---
The body is the self-hosted compiler's entry programs: every `selfhost/` file with a `fn main`,
outside `front/cells/`.  They hold the walks real code leaves on the table.  Each is compiled
once by the C writer, without compiling the C (`--native-emit /dev/null`), with every library in
the program (`LOFT_NO_NATIVE_LIBS=1`) and no cache, under `LOFT_WALK_LOUD`, which names each walk
the compiler leaves on the table: its reason, file, function and loop variable.  The standard
library's walks (`default/`) are left out: they are one per instance of a generic, counted by
the suite.  A walk is keyed without its line, so an edit above it moves nothing.

The baseline is `bench/portal/walk_census.tsv`, a row per walk of each program.  A walk the
baseline does not hold fails, named by program, reason, file, function and loop variable.  A
walk that left the table, a new program and a removed one are printed and pass; `--bless`
records them, in the same commit, so the change is visible in its review.  A program the
baseline marks `skip` is not compiled (its reason says why); one that fails to compile
otherwise fails the census, and `--bless` records it as a `skip` with its last error line.

`--changed` is what a branch runs before it is offered (`scripts/integration.py check`).  It reads
the `.loft` files a program reaches through `use`; a change of the compiler itself reaches every
program, and is counted on GitHub.  It also says which program reaches many more files than at REF.
"""

import io
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import time
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "bench" / "portal" / "walk_census.tsv"
# A program's compile is bounded, to name a hang rather than to time it: the largest
# (`selfhost/compare/scoped.loft`, the whole self-hosted front end) takes over two minutes on
# the debug build alone, and CI compiles four at once on four cores, so the bound is twice that.
BOUND_SECS = 600
HEADER = (
    "# The walk census baseline (scripts/walk_census.py): per program, each walk it leaves on the\n"
    "# walk table — reason, file, function, loop variable — or `-` for none, or `skip` and why.\n"
    "# Written by `scripts/walk_census.py --bless`; a rise fails the census.\n"
)


def programs():
    """Every `selfhost/` file with a `fn main`, outside `front/cells/`, largest first so the
    longest compiles start at once."""
    found = []
    tracked = subprocess.run(["git", "-C", str(ROOT), "ls-files", "selfhost/*.loft"],
                             capture_output=True, text=True, check=True).stdout.split()
    for rel in sorted(tracked):
        path = ROOT / rel
        if rel.startswith("selfhost/front/cells/") or not path.is_file():
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        if any(re.match(r"fn main\s*\(", line) for line in text.splitlines()):
            found.append(rel)
    return sorted(found, key=lambda p: -(ROOT / p).stat().st_size)


def grown(progs, since):
    """`(program, files then, files now)` where a program that was there at `since` now reaches
    many more files: a `use` of one small function can bring in a whole front end."""
    sys.path.insert(0, str(ROOT / "selfhost" / "bench"))
    import scratch
    out = []
    with tempfile.TemporaryDirectory() as tmp:
        packed = subprocess.run(["git", "-C", str(ROOT), "archive", since, "selfhost", "lib"], capture_output=True, check=True)
        with tarfile.open(fileobj=io.BytesIO(packed.stdout)) as tar:
            tar.extractall(tmp, filter="data")
        for p in progs:
            if (Path(tmp) / p).is_file():
                then, now = (len(scratch.transitive_loft_sources(str(r), str(Path(r) / p))) for r in (tmp, ROOT))
                if now >= then + 10 and now > then * 1.5:
                    out.append((p, then, now))
    return out


def reached(progs, since):
    """Those of `progs` with a file changed since `since` among their sources, or a `use` of one
    that is gone."""
    sys.path.insert(0, str(ROOT / "selfhost" / "bench"))
    import scratch
    names = subprocess.run(["git", "-C", str(ROOT), "diff", "--name-only", since, "--", "*.loft"],
                           capture_output=True, text=True, check=True).stdout.splitlines()
    changed = {str(ROOT / n) for n in names}
    gone = {Path(n).stem for n in names if not (ROOT / n).is_file()}
    uses = re.compile(r"^\s*(?:pub\s+)?use\s+(\w+)", re.M)
    out = []
    for p in progs if changed else []:
        sources = scratch.transitive_loft_sources(str(ROOT), str(ROOT / p))
        if changed & set(sources) or gone and any(
                gone & set(uses.findall(Path(s).read_text(encoding="utf-8", errors="replace"))) for s in sources):
            out.append(p)
    return out


def read_baseline():
    """program -> ("skip", reason) or ("walks", Counter of walk keys)."""
    base = {}
    if not BASELINE.exists():
        return base
    for line in BASELINE.read_text(encoding="utf-8").splitlines():
        if not line or line.startswith("#"):
            continue
        cols = line.split("\t")
        prog, rest = cols[0], cols[1:]
        if rest and rest[0] == "skip":
            base[prog] = ("skip", rest[1] if len(rest) > 1 else "")
            continue
        kind, walks = base.setdefault(prog, ("walks", Counter()))
        if rest and rest[0] != "-":
            walks[tuple(rest)] += 1
    return base


def lib_args(prog):
    """The `--lib` directories the program's `// @ARGS:` header names, as its own test passes them."""
    text = (ROOT / prog).read_text(encoding="utf-8", errors="replace")
    words = [w for line in re.findall(r"(?m)^// @ARGS:(.*)$", text) for w in line.split()]
    return [a for flag, value in zip(words, words[1:]) if flag == "--lib" for a in (flag, value)]


def census(loft, prog):
    """(prog, Counter of walk keys) or (prog, None, the last error line)."""
    with tempfile.TemporaryDirectory() as tmp:
        loud = Path(tmp) / "loud.tsv"
        env = {**os.environ, "LOFT_NO_NATIVE_LIBS": "1", "LOFT_NO_CACHE": "1",
               "LOFT_WALK_LOUD": str(loud), "LOFT_TIMEOUT": str(BOUND_SECS)}
        started = time.monotonic()
        try:
            proc = subprocess.run([loft, *lib_args(prog), "--native-emit", "/dev/null", prog], cwd=ROOT, env=env,
                                  capture_output=True, text=True, timeout=BOUND_SECS + 30)
        except subprocess.TimeoutExpired:
            return prog, None, f"did not finish compiling in {BOUND_SECS} s"
        if proc.returncode != 0 and time.monotonic() - started >= BOUND_SECS:
            return prog, None, f"did not finish compiling in {BOUND_SECS} s"
        if proc.returncode != 0:
            last = [l for l in proc.stderr.splitlines() if l.strip()][-1:] or ["no output"]
            return prog, None, f"exit {proc.returncode}: {last[0][:160]}"
        seen = set()
        if loud.exists():
            for line in loud.read_text(encoding="utf-8").splitlines():
                cols = line.split("\t")
                if len(cols) < 4:
                    continue
                reason, at, function, var = cols[:4]
                file = at.rsplit(":", 1)[0]
                try:
                    file = Path(file).resolve().relative_to(ROOT).as_posix()
                except ValueError:
                    pass
                if file.startswith("default/"):
                    continue
                seen.add(((reason, file, function, var), at))
        # A walk names itself once per compile of its function: a key counts the distinct
        # lines, so two loops of one function with one variable name stay two.
        return prog, Counter(key for key, _ in seen), None


def write_baseline(results, base):
    rows = []
    for prog in sorted(results):
        walks, err = results[prog]
        if walks is None:
            old = base.get(prog)
            reason = old[1] if old and old[0] == "skip" else err
            rows.append(f"{prog}\tskip\t{reason}")
        elif not walks:
            rows.append(f"{prog}\t-")
        else:
            for key in sorted(walks.elements()):
                rows.append("\t".join((prog, *key)))
    BASELINE.write_text(HEADER + "\n".join(rows) + "\n", encoding="utf-8")


def main():
    if {"-h", "--help"} & set(sys.argv[1:]):
        print(__doc__.split("\n\nWhy")[0])
        return 0
    args = sys.argv[1:]
    bless = "--bless" in args
    since = args[args.index("--changed") + 1] if "--changed" in args[:-1] else None
    if "--changed" in args and (bless or since is None):
        print("walk_census: --changed takes a commit, and a baseline is written from the whole census", file=sys.stderr)
        return 2
    loft = os.path.abspath(os.environ.get("LOFT_BIN") or str(ROOT / "target" / "release" / "loft"))
    if not Path(loft).exists():
        print(f"walk_census: no loft at {loft}: build it, or name one with LOFT_BIN=<loft>.",
              file=sys.stderr)
        return 2
    base = read_baseline()
    progs = programs()
    todo = [p for p in progs if base.get(p, ("walks",))[0] != "skip"]
    if since:
        todo = reached(todo, since)
        for p, then, now in grown(todo, since):
            print(f"walk census: {p} now reaches {now} files, {then} at {since[:10]}: is that meant?  A small "
                  f"function it needs may belong in a file of its own")
        print(f"walk census: {len(todo)} of {len(progs)} selfhost programs reach a changed file" + "".join(f"\n  {p}" for p in todo), flush=True)
    with ThreadPoolExecutor(max_workers=4) as pool:
        done = list(pool.map(lambda p: census(loft, p), todo))
    results = {prog: (walks, err) for prog, walks, err in done}
    for p in progs:
        if p not in results and p in base:
            results[p] = (None, base[p][1])

    rises, notes = [], []
    for prog, walks, err in done:
        old = base.get(prog)
        if walks is None:
            rises.append(f"  {prog}: {err} — the census cannot count it; `--bless` records it "
                         f"as skipped, with this reason")
            continue
        if old is None:
            notes.append(f"  new program {prog}: {sum(walks.values())} walk(s) on the table")
            continue
        for key in sorted((walks - old[1]).elements()):
            rises.append(f"  {prog}: {key[0]} — {key[1]}, {key[2]}, loop variable {key[3]}")
        gone = sum((old[1] - walks).values())
        if gone:
            notes.append(f"  {prog}: {gone} walk(s) left the table")
    for prog in sorted(set(base) - set(progs)):
        notes.append(f"  {prog}: no longer an entry program")

    if bless:
        write_baseline(results, base)
        print(f"walk census: wrote {BASELINE.relative_to(ROOT)} ({len(progs)} programs)")
        return 0
    if notes:
        print("walk census: changes that pass; record them with `make walk-census-bless`:")
        print("\n".join(notes))
    if rises:
        print("walk census: walks the baseline does not hold — a change proves less than before, "
              "and these loops now step on the run-time table (R-WalkPlain):", file=sys.stderr)
        print("\n".join(rises), file=sys.stderr)
        print("Find what stopped proving them with `LOFT_WALK_LOUD=1 loft --native-emit /dev/null "
              "<program>`; if the loss is deliberate, `make walk-census-bless` in the same commit.",
              file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
