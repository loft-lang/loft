#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""user_docs_check.py — every program a user reads runs clean.

The code a user meets — the shipped examples, the guide pages, the programs the reference
docs' fences are windows of, the comparison pages — is run under `--interpret`, the mode the
bundle ships, and held to what it says it does:

  examples/*.loft            exits 0, prints something, and says nothing on stderr
  tests/docs/*.loft          prints no diagnostic it does not declare
  tests/reference/*.loft     (an `@EXPECT_WARNING: …`, `@EXPECT_ERROR: …` or `@EXPECT_FAIL`
  tests/comparisons/*.loft    line naming its text); one that declares an error or a
                              failure may exit non-zero

A diagnostic no file declares is allowed only while `scripts/user_docs_check.baseline` lists
it (`path<TAB>code<TAB>count`): the baseline only shrinks — a page that teaches code loft warns
about is fixed (the clean form, or the warning declared where the page teaches it), and a false
warning goes to the compiler (WARNING_FIXES.md).  `--strict-baseline` also fails on a baseline
row the run no longer needs, so the file cannot keep a stale allowance.

    scripts/user_docs_check.py                      # every set, the repo's release binary
    scripts/user_docs_check.py --loft BIN --root DIR --examples-only   # the bundle smoke
    scripts/user_docs_check.py --strict-baseline    # the PR test
    scripts/user_docs_check.py --write-baseline     # record what the run found (shrink only)

Runs in seconds (a hundred-odd small programs); `release.yml`'s bundle smoke and the PR test
`tests/user_docs.rs` both call it, so the two cannot drift.
"""
import argparse
import os
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "scripts" / "user_docs_check.baseline"
SETS = [("examples", True), ("tests/docs", False), ("tests/reference", False),
        ("tests/comparisons", False)]
DIAG = re.compile(r"^(warning|advice|error)(?:\[([a-z0-9-]+)\])?:")
DECL = re.compile(r"@EXPECT_(WARNING|ERROR|FAIL)\b:?\s*(.*)$")


def diagnostics(stderr: str) -> list[tuple[str, str]]:
    """(code, line) for each diagnostic head on stderr; an uncoded one is its level."""
    out = []
    for line in stderr.splitlines():
        m = DIAG.match(line)
        # The closing summary (`error: aborting due to 1 previous error`) is no diagnostic.
        if m and "aborting due to" not in line:
            out.append((m.group(2) or m.group(1), line))
    return out


def declared(text: str) -> tuple[list[str], bool]:
    """The diagnostic texts a file declares, and whether it may exit non-zero."""
    texts, may_fail = [], False
    for line in text.splitlines():
        m = DECL.search(line)
        if m:
            if m.group(1) in ("ERROR", "FAIL"):
                may_fail = True
            if m.group(2).strip():
                texts.append(m.group(2).strip())
    return texts, may_fail


def check(loft: str, root: Path, rel: str, strict: bool) -> tuple[list[str], Counter]:
    """Problems that no baseline can allow, and the undeclared diagnostics by code."""
    src = (root / rel).read_text(encoding="utf-8", errors="replace")
    try:
        r = subprocess.run([loft, "--interpret", rel], cwd=root, capture_output=True,
                           timeout=120, env={**os.environ, "LOFT_TIMEOUT": "60"})
    except subprocess.TimeoutExpired:
        return [f"{rel}: did not finish in 120 s"], Counter()
    stderr = r.stderr.decode(errors="replace")
    texts, may_fail = declared(src)
    problems = []
    if strict:
        if r.returncode != 0:
            problems.append(f"{rel}: exited {r.returncode}")
        if not r.stdout.strip():
            problems.append(f"{rel}: produced no output — it ran and did nothing")
    elif r.returncode != 0 and not may_fail:
        problems.append(f"{rel}: exited {r.returncode} and declares no error or failure")
    left = Counter()
    for code, line in diagnostics(stderr):
        hit = next((t for t in texts if t in line), None)
        if hit is not None:
            texts.remove(hit)
        else:
            left[code] += 1
    return problems, left


def load_baseline() -> dict:
    allowed = {}
    if BASELINE.exists():
        for line in BASELINE.read_text(encoding="utf-8").splitlines():
            if line and not line.startswith("#"):
                path, code, count = line.split("\t")
                allowed[(path, code)] = int(count)
    return allowed


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--loft", default=os.environ.get("LOFT_BIN") or str(ROOT / "target" / "release" / "loft"))
    ap.add_argument("--root", default=str(ROOT))
    ap.add_argument("--examples-only", action="store_true")
    ap.add_argument("--strict-baseline", action="store_true")
    ap.add_argument("--write-baseline", action="store_true")
    a = ap.parse_args(argv[1:])
    root = Path(a.root)
    sets = SETS[:1] if a.examples_only else SETS
    allowed = load_baseline()
    problems, found, ran = [], {}, 0
    for d, strict in sets:
        # A run leaves a `.loft/` cache directory beside the programs: files only.
        for f in sorted(p for p in (root / d).glob("*.loft") if p.is_file()):
            rel = f.relative_to(root).as_posix()
            p, left = check(a.loft, root, rel, strict)
            ran += 1
            problems += p
            for code, n in left.items():
                found[(rel, code)] = n
    if a.write_baseline:
        rows = sorted(found.items())
        body = "# user_docs_check.py: undeclared diagnostics allowed for now — this file only shrinks\n"
        body += "".join(f"{p}\t{c}\t{n}\n" for (p, c), n in rows)
        BASELINE.write_text(body, encoding="utf-8")
        print(f"wrote {BASELINE.relative_to(ROOT)}: {len(rows)} rows")
    for (rel, code), n in sorted(found.items()):
        if n > allowed.get((rel, code), 0):
            problems.append(f"{rel}: {n} undeclared `{code}` diagnostic(s), the baseline allows "
                            f"{allowed.get((rel, code), 0)} — fix the page (the clean form, or "
                            f"declare the warning it teaches), or the false warning in the compiler")
    if a.strict_baseline and not a.write_baseline:
        for (rel, code), n in sorted(allowed.items()):
            if (root / rel).exists() and found.get((rel, code), 0) < n and \
                    (not a.examples_only or rel.startswith("examples/")):
                problems.append(f"{rel}: the baseline allows {n} `{code}` but the run met "
                                f"{found.get((rel, code), 0)} — shrink the baseline")
    for p in problems:
        print(p)
    print(f"user docs: {ran} programs, {len(problems)} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
