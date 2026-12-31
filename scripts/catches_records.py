#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Does every program that says it catches a cure's defect still catch it?

A language-suite cell that declares `// @catches: LOFT_NO_<CURE>` promises its output moves when
the cure is switched off.  With the cure off, the store records (the compile-time lifetime
check) must report the defect the cell was written for — `scripts/own_sweep.py` reads such a run
as CAUGHT.  A cure whose defect the records cannot see (a stale value rather than a store's
lifetime) is listed in the baseline with the verdict it reads today, and the list only shrinks.
A cell's failed assertion counts as the run's fault (`own_sweep.py --wrong`): a cure's defect is
often a wrong answer no store detector sees (a generator frame released under its holder), and
the records reporting it before the run is the catch.

A cell whose cure changes an answer and no store's lifetime (a loop that uses up the store table
while it frees every store) says so beside the claim, with what does catch it:

    // @caught-by: LOFT_NO_<CURE> — <what fails, and why no lifetime is wrong>

The run is then the check: with the cure off it must fail while the records report nothing.  A run
that passes, or one the records do report, makes the line false, and this script red.

A pair of the baseline is held as well.  Where the run itself fails (MISS), it must go on failing.
Where nothing fails (CLEAN, STATIC: the cure decides a refusal, a value a plain run prints, or
what only the C does) the program's output must move with the switch, on one backend or the other.
A pair whose output no longer moves stands as NOTHING: another cure covers the defect today, so
the program catches nothing by itself.  The programs outside `rules/` — tests/scripts and the
suite's attic — are held by that last question alone.

    scripts/catches_records.py                # check every pair against the baseline
    scripts/catches_records.py --update       # write today's non-CAUGHT verdicts as the baseline
    scripts/catches_records.py --loft BIN     # the loft binary (default target/release/loft)
    scripts/catches_records.py --only TEXT    # the pairs whose cell path or switch holds TEXT

Fails when a pair reads worse than the baseline says (a CAUGHT pair that no longer is, a new
`@catches` cell the records do not catch, a program nothing moves in any more), and names the
pairs the baseline can drop.
"""
import collections
import concurrent.futures
import glob
import os
import re
import subprocess
import sys
import tempfile

import switch_ab

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = os.path.join(HERE, "tests", "catches_records.baseline")
# A pairing may name SEVERAL cures joined by `+` (`LOFT_NO_A+LOFT_NO_B`): two cures that each
# remove the defect on their own, so only with both off does it come back.
CATCHES = re.compile(r"^// @catches: (LOFT_NO_[A-Z0-9_]+(?:\+LOFT_NO_[A-Z0-9_]+)*)", re.M)

CAUGHT_BY = re.compile(r"^// @caught-by: (LOFT_NO_[A-Z0-9_]+(?:\+LOFT_NO_[A-Z0-9_]+)*) — \S", re.M)


def suite_dir():
    return os.environ.get("LOFT_SUITE_DIR", os.path.join(HERE, "..", "loft-suite"))


def pairs(suite):
    """(cell relative to the suite, switch) for every `@catches` line under rules/, and those of
    them whose cell says the run catches the defect and not the records (`@caught-by`)."""
    out, by_run = [], set()
    for root, _, files in os.walk(os.path.join(suite, "rules")):
        for f in sorted(files):
            if not f.endswith(".loft"):
                continue
            path = os.path.join(root, f)
            with open(path, encoding="utf-8") as fh:
                text = fh.read()
            cell = os.path.relpath(path, suite)
            out += [(cell, sw) for sw in CATCHES.findall(text)]
            by_run |= {(cell, sw) for sw in CAUGHT_BY.findall(text)}
    return sorted(set(out) | by_run), by_run


def outside(suite):
    """(path, switch) for every `@catches` line of a program that is no cell under rules/."""
    out = []
    for base in (os.path.join(HERE, "tests", "scripts"), os.path.join(suite, "attic", "scripts")):
        for path in sorted(glob.glob(os.path.join(base, "*.loft"))):
            if os.path.isfile(path):
                with open(path, encoding="utf-8") as fh:
                    out += [(path, sw) for sw in CATCHES.findall(fh.read())]
    return out


def moves(loft, path, switches):
    """Does the program's output move with the switches off, on either backend?"""
    with open(path, encoding="utf-8") as fh:
        text = fh.read()
    tmp = switch_ab.temporary()
    for backend in ("--interpret", "--native-c"):
        on, off = (switch_ab.semantic(switch_ab.run(loft, path, text, s, True, backend=backend), tmp)
                   for s in ((), tuple(switches.split("+"))))
        if on != off:
            return True
    return False


def read_baseline():
    base = {}
    if os.path.exists(BASELINE):
        with open(BASELINE, encoding="utf-8") as fh:
            for line in fh:
                if line.strip() and not line.startswith("#"):
                    cell, sw, verdict = line.rstrip("\n").split("\t")[:3]
                    base[(cell, sw)] = verdict
    return base


def unmoved(loft, asked):
    """The (path, switch) pairs whose output is the same with the switch off."""
    with concurrent.futures.ThreadPoolExecutor(min(4, os.cpu_count() or 1)) as pool:
        return {k for k, m in zip(asked, pool.map(lambda k: moves(loft, *k), asked)) if not m}


def measure(loft, suite, todo):
    """The own_sweep verdict per pair, one run per switch over that switch's cells."""
    by_switch = collections.defaultdict(list)
    for cell, sw in todo:
        by_switch[sw].append(cell)
    verdicts = {}
    for sw, cells in sorted(by_switch.items()):
        with tempfile.NamedTemporaryFile(suffix=".tsv", delete=False) as tmp:
            out = tmp.name
        cmd = [sys.executable, os.path.join(HERE, "scripts", "own_sweep.py"), "--loft", loft,
               "--suite", suite, "--wrong", "--switch", sw, "--out", out]
        for c in cells:
            cmd += ["--cell", c]
        subprocess.run(cmd, cwd=HERE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        with open(out, encoding="utf-8") as fh:
            next(fh, None)
            for line in fh:
                cols = line.rstrip("\n").split("\t")
                if len(cols) >= 5:
                    verdicts[(os.path.relpath(os.path.abspath(cols[4]), suite), cols[1])] = cols[0]
        os.unlink(out)
    return verdicts


def main():
    args = sys.argv[1:]
    if "-h" in args or "--help" in args:
        print(__doc__)
        return 0
    loft = os.path.join(HERE, "target", "release", "loft")
    if "--loft" in args:
        loft = os.path.abspath(args[args.index("--loft") + 1])
    update = "--update" in args
    suite = os.path.abspath(suite_dir())
    todo, by_run = pairs(suite)
    if "--only" in args:
        only = args[args.index("--only") + 1]
        if update:
            sys.exit("catches_records: --update writes the whole baseline, so it takes no --only")
        todo = [key for key in todo if only in key[0] or only in key[1]]
        by_run &= set(todo)
        if not todo and not any(only in cell or only in sw for cell, sw in outside(suite)):
            sys.exit(f"catches_records: no pair holds {only!r}")
    apart = [k for k in outside(suite) if "--only" not in args or only in k[0] or only in k[1]]
    now = measure(loft, suite, todo)
    # Where no run failed, only the output can say that the program still sees the defect.
    ask = [k for k in todo if now.get(k) in ("CLEAN", "STATIC") and k not in by_run]
    still = unmoved(loft, [(os.path.join(suite, c), sw) for c, sw in ask] + apart)
    for cell, sw in ask:
        if (os.path.join(suite, cell), sw) in still:
            now[(cell, sw)] = "NOTHING"
    if update:
        with open(BASELINE, "w", encoding="utf-8") as fh:
            fh.write("# Suite cells whose @catches switch the store records do not read as CAUGHT today:\n"
                     "# <cell>\\t<switch>\\t<verdict>.  Written by scripts/catches_records.py --update; it only\n"
                     "# shrinks (a cure whose defect is a stale value, not a store's lifetime, stays here).\n")
            for key in todo:
                v = now.get(key, "NOT-RUN")
                if v != "CAUGHT" and key not in by_run:
                    fh.write(f"{key[0]}\t{key[1]}\t{v}\n")
        print(f"baseline written: {BASELINE}")
        return 0
    base = read_baseline()
    worse, better, untrue, lost = [], [], [], []
    for key in todo:
        v = now.get(key, "NOT-RUN")
        if key in by_run:
            # The run failed or crashed and the records said nothing, as the line claims.
            if v not in ("MISS", "CRASH"):
                untrue.append((key, v))
            continue
        was = base.get(key, "CAUGHT")
        if v != "CAUGHT" and was == "CAUGHT":
            worse.append((key, v))
        elif v == "NOTHING" and was != "NOTHING":
            lost.append((os.path.join(suite, key[0]), key[1]))
        elif v != was and (v == "CAUGHT" or was == "NOTHING"):
            better.append((key, v))
    lost += [k for k in apart if k in still]
    caught = sum(1 for k in todo if k not in by_run and now.get(k) == "CAUGHT")
    print(f"catches_records: {len(todo)} @catches pair(s), {caught} CAUGHT by the store records, "
          f"{len(by_run)} held by the run alone, {len(todo) - len(by_run) - caught} not caught; "
          f"{len(ask) + len(apart)} asked for their output, {len(apart)} of them outside rules/")
    for (cell, sw), v in worse:
        print(f"  NOT CAUGHT  {sw}  {cell}  ({v}) — the records no longer report the defect this cell catches")
    for (cell, sw), v in better:
        print(f"  now {v}  {sw}  {cell} — run --update, or edit its line in {os.path.relpath(BASELINE, HERE)}")
    for (cell, sw), v in untrue:
        why = ("the records do report it: drop the `@caught-by` line" if v == "CAUGHT"
               else "with the cure off the run does not fail: the cell catches nothing")
        print(f"  NOT TRUE    {sw}  {cell}  ({v}) — `@caught-by` says the run alone catches it, but {why}")
    for path, sw in lost:
        print(f"  NOTHING MOVES  {sw}  {os.path.relpath(path, HERE)} — with the cure off no backend's output differs: "
              "the program catches nothing")
    return 1 if worse or better or untrue or lost else 0


if __name__ == "__main__":
    sys.exit(main())
