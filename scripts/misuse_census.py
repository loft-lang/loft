#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""misuse_census — a library called wrongly on purpose, and how loudly it answers.

A target is a pair of files: `<name>.loft`, a program that prints one line per cell,
`cell|answer`, and `<name>.tsv`, the table that says for each cell which function it
misuses, the rung the answer lands on, the answer, and what must be reported.  The rungs,
best first (API_SURFACE.md § Open work):

  1  refused when the program is compiled      (no cell: a cell is a call that compiles)
  2  stops with a message that names the cure
  3  answers a failure value and reports it
  4  answers a failure value and reports nothing
  5  answers wrong, and nothing says so

The census runs the program in a scratch directory and holds every cell to its table row:
the answer, and for a row with a `report`, that text on stderr or in the run's log.  A cell
that answers differently has changed rung: read it again and correct its row.

  scripts/misuse_census.py                       the standard library (tools/misuse/stdlib)
  scripts/misuse_census.py <cells.loft> [--lib DIR]...
  scripts/misuse_census.py --native ...          on the C backend as well as the interpreter
  scripts/misuse_census.py --list ...            every cell with its rung and reason
  scripts/misuse_census.py --surface DIR ...     the functions api_lint's S4 names in DIR that
                                                 have no cell yet
  scripts/misuse_census.py --answers ...         what each cell answers, to write its row from

A row of rung `ok` is a control: a right call beside the wrong ones, held to its answer like
any cell and counted on no rung.

Prints one line per rung.  Exit 1 when a cell left its row, 2 when the program did not run.
"""
import os
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def loft_binary():
    for cand in (os.environ.get("LOFT"), os.path.join(ROOT, "target", "release", "loft"),
                 os.path.join(ROOT, "target", "debug", "loft"), shutil.which("loft")):
        if cand and os.path.exists(cand):
            return cand
    return None


def read_table(path):
    rows = []
    with open(path, encoding="utf-8") as fh:
        head = fh.readline().rstrip("\n").split("\t")
        for line in fh:
            if line.strip():
                rows.append(dict(zip(head, line.rstrip("\n").split("\t"))))
    return rows


def run(loft, mode, cells, libs, timeout):
    """The program's answers by cell, and everything it reported, run in a scratch copy."""
    with tempfile.TemporaryDirectory(prefix="loft-misuse-") as tmp:
        prog = os.path.join(tmp, os.path.basename(cells))
        shutil.copy(cells, prog)
        cmd = [loft]
        for lib in libs:
            cmd += ["--lib", os.path.abspath(lib)]
        cmd += [mode, prog]
        env = dict(os.environ, LOFT_TIMEOUT=str(timeout), LOFT_NO_CACHE="1")
        got = subprocess.run(cmd, cwd=tmp, env=env, capture_output=True, text=True,
                             timeout=timeout + 30, check=False)
        reported = got.stderr
        log = os.path.join(tmp, ".loft", "log.txt")
        if os.path.exists(log):
            with open(log, encoding="utf-8", errors="replace") as fh:
                reported += fh.read()
        answers = {}
        for line in got.stdout.splitlines():
            if "|" in line:
                cell, answer = line.split("|", 1)
                answers[cell] = answer
        return got.returncode, answers, reported


def main():
    args = sys.argv[1:]
    native = "--native" in args
    listing = "--list" in args
    show = "--answers" in args
    libs, surfaces, rest = [], [], []
    it = iter(a for a in args if a not in ("--native", "--list", "--answers"))
    for a in it:
        if a == "--lib":
            libs.append(next(it))
        elif a == "--surface":
            surfaces.append(next(it))
        elif a in ("-h", "--help"):
            print(__doc__.strip())
            return 0
        else:
            rest.append(a)
    cells = rest[0] if rest else os.path.join(ROOT, "tools", "misuse", "stdlib.loft")
    if not rest and not surfaces:
        surfaces = [os.path.join(ROOT, "default")]
    rows = os.path.splitext(cells)[0] + ".tsv"
    for path in (cells, rows):
        if not os.path.isfile(path):
            print(f"misuse_census: {path} is not there (a target is a .loft program and "
                  "its .tsv table)", file=sys.stderr)
            return 2
    table = read_table(rows)
    loft = loft_binary()
    if loft is None:
        print("misuse_census: no loft binary (set LOFT)", file=sys.stderr)
        return 2

    moved = []
    for mode in ["--interpret"] + (["--native"] if native else []):
        code, answers, reported = run(loft, mode, cells, libs, 300)
        if not answers:
            print(f"misuse_census: {cells} printed no cell under {mode} (exit {code})",
                  file=sys.stderr)
            print(reported[-2000:], file=sys.stderr)
            return 2
        if show:
            for cell, answer in answers.items():
                print(f"{mode}\t{cell}\t{answer}")
        for row in table:
            got = answers.get(row["cell"])
            if got != row["answer"]:
                moved.append(f"{row['cell']} ({mode}): answers `{got}`, its row says "
                             f"`{row['answer']}`")
            elif row["report"] != "-" and row["report"] not in reported:
                moved.append(f"{row['cell']} ({mode}): `{row['report']}` was not reported")
        for cell in answers:
            if all(row["cell"] != cell for row in table):
                moved.append(f"{cell} ({mode}): has no row")

    if listing:
        for row in sorted(table, key=lambda r: (r["rung"], r["cell"])):
            if row["rung"] == "ok":
                continue
            print(f"{row['rung']}  {row['cell']:<28} {row['function']:<22} {row['why']}")
    for rung in "2345":
        print(f"rung {rung}: {sum(1 for row in table if row['rung'] == rung)}")

    if surfaces:
        sys.path.insert(0, os.path.join(ROOT, "scripts"))
        import api_lint  # the one enumerator of a public surface
        have = {row["function"] for row in table}
        owed = set()
        for surface in surfaces:
            items = []
            for path in api_lint.collect_sources([surface]):
                items.extend(api_lint.enumerate_api(path))
            for finding in api_lint.compute_findings(items):
                if finding["check"] in ("S4", "S4f"):
                    owed.add(finding["key"].split("\t")[2].split("(")[0])
        owed -= have
        print(f"flagged by api_lint with no cell: {len(owed)}"
              + (f" — {', '.join(sorted(owed))}" if owed and listing else ""))

    for line in moved:
        print(f"moved: {line}")
    return 1 if moved else 0


if __name__ == "__main__":
    sys.exit(main())
