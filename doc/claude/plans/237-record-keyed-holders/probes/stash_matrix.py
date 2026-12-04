#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN237's instrument: the store records over 24 shapes of a closure kept in a fn-ref.

Each shape builds `f = fn() { w.v }` in a three-pass loop and keeps it in `first` (and, in
the two-fn-ref shapes, `second`), with `w` read after the loop beside a decoy:

    stash   every pass / pass 1 only / the pass a parameter names
    rebind  none / before the build on one pass / after it on one pass / before it every pass
    fn-refs one / two

For each shape it prints the store records' RED findings with every cure on (each one is
false: the runtime is clean, which the strict-store column shows) and the count with the
hand-over cure off (`LOFT_NO_KEPT_RECORD_HANDOVER`) beside the runtime faults it causes —
a fault with no finding is a MISS.

    doc/claude/plans/237-record-keyed-holders/probes/stash_matrix.py [--loft BIN] [--keep DIR]
"""

import os
import subprocess
import sys
import tempfile

STASH = {
    "every": ("first = f;", "first = f;"),
    "one": ("if i == 1 { first = f; }", "if i == 1 { first = f; } else { second = f; }"),
    "par": ("if i == s { first = f; }", "if i == s { first = f; } else { second = f; }"),
}
REBIND = {
    "none": ("", ""),
    "before": ("if i == r { w = mk(i * 10 + 5); }", ""),
    "after": ("", "if i == r { w = mk(i * 10 + 7); }"),
    "everyb": ("w = mk(i * 10 + 5);", ""),
}


def source(stash, pre, post, two):
    second = "  second = fn() -> integer { 0 };\n" if two else ""
    out = ('"{first()} {second()} {w.v} {decoy.v}"' if two
           else '"{first()} {w.v} {decoy.v}"')
    return f"""struct In {{ v: integer }}
fn mk(v: integer) -> In {{ In {{ v: v }} }}
fn run(s: integer, r: integer) -> text {{
  w = mk(0);
  first = fn() -> integer {{ 0 }};
{second}  for i in 0..3 {{
    {pre}
    f = fn() -> integer {{ w.v }};
    {stash}
    {post}
  }}
  decoy = mk(77);
  {out}
}}
fn main() {{ println("{{run(1, 1)}} | {{run(0, 2)}} | {{run(9, 9)}} | {{run(2, 0)}}"); }}
"""


def run(loft, path, env):
    full = dict(os.environ, LOFT_NO_CACHE="1", **env)
    cmd = f"ulimit -v 4000000; exec timeout 60 {loft} --interpret {path!r}"
    r = subprocess.run(["bash", "-c", cmd], env=full, capture_output=True, text=True,
                       errors="replace", check=False)
    return r.stdout + r.stderr


def reds(text):
    return [line for line in text.splitlines() if line.startswith("RED ")]


def faults(text):
    keys = ("USE AFTER FREE", "DOUBLE FREE", "FAILED")
    return sum(1 for line in text.splitlines() if any(k in line for k in keys))


def main():
    args = sys.argv[1:]
    if "-h" in args or "--help" in args:
        print(__doc__)
        print("usage: stash_matrix.py [--loft LOFT] [--keep DIR]")
        return
    loft = "target/debug/loft"
    keep = None
    if "--loft" in args:
        loft = args[args.index("--loft") + 1]
    if "--keep" in args:
        keep = args[args.index("--keep") + 1]
    work = keep or tempfile.mkdtemp(prefix="stash_matrix_")
    os.makedirs(work, exist_ok=True)
    records = {"LOFT_OWN_ORACLE": "check-records"}
    strict = {"LOFT_STRICT_STORES": "1"}
    off = {"LOFT_NO_KEPT_RECORD_HANDOVER": "1"}
    false_findings = misses = 0
    for sk, (one, two) in STASH.items():
        for rk, (pre, post) in REBIND.items():
            for n in (1, 2):
                name = f"{sk}_{rk}_{n}"
                path = os.path.join(work, name + ".loft")
                with open(path, "w", encoding="utf-8") as f:
                    f.write(source(two if n == 2 else one, pre, post, n == 2))
                on = reds(run(loft, path, records))
                rt_on = faults(run(loft, path, strict))
                off_reds = len(reds(run(loft, path, {**records, **off})))
                rt_off = faults(run(loft, path, {**strict, **off}))
                false_findings += len(on) if rt_on == 0 else 0
                misses += 1 if rt_off and not off_reds else 0
                kinds = ",".join(sorted({line.split()[2] for line in on})) or "-"
                print(f"{name:<16} on: {len(on)} {kinds:<28} runtime {rt_on}   "
                      f"hand-over off: {off_reds} finding(s), runtime {rt_off}")
    print(f"false findings with every cure on: {false_findings}; "
          f"misses with the hand-over off: {misses}")
    return 1 if false_findings else 0


if __name__ == "__main__":
    sys.exit(main())
