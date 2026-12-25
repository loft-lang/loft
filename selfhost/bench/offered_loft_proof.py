#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Do check tools that the offered loft built judge an edited compiler as its own build of them does?

    selfhost/bench/offered_loft_proof.py --kind NAME [--profile P] [FILE…]
    selfhost/bench/offered_loft_proof.py --kind NAME --build, then --kind NAME --own [FILE…]
    selfhost/bench/offered_loft_proof.py --list

Two edits of the compiler are made for each kind, one after the other, and loft is built with each:

- a harmless one: every program passes with the tools of the offered loft (`offered_loft.py`);
- a defect: the check goes red, with no tool built.

`--own` asks of the harmless edit alone that tools the edited loft built give the same verdicts.
That builds all four, in most of an hour, so loft is built apart (`--build`, which leaves the edit
in the checkout) and the rest may run on the system the offered objects were compiled on.

For a kind where the offered loft does not serve, both edits must be refused with the reason, and
no tool is built here: what follows is the build of today.  The checkout keeps nothing of the edits
when all goes well; it has to hold a commit of `integration` and be otherwise unchanged.
"""
import argparse
import os
import re
import subprocess
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import offered_loft  # noqa: E402
import scratch  # noqa: E402
import tool_state  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PROGRAMS = ("tests/scripts/01-integers.loft", "tests/scripts/03-text.loft", "tests/scripts/06-structs.loft",
            "tests/scripts/07-control-flow.loft", "tests/scripts/11-vectors.loft", "tests/docs/07-vector.loft")
# kind: (file, the harmless edit, the defect, why the offered loft is refused or `None`)
KINDS = {
    "codegen": ("src/c/body.rs",
                ('"OpAddIntNullable" => Some("loft_add"),', '"OpAddIntNullable" => Some("(loft_add)"),'),
                ('"OpMulInt" | "OpMulLong" => Some("loft_mul_r"),', '"OpMulInt" | "OpMulLong" => Some("loft_add_r"),'),
                None),
    "operator": ("src/ops.rs",
                 ("pub fn op_mul_int(v1: i64, v2: i64) -> i64 {\n    op_mul_long(v1, v2)",
                  "pub fn op_mul_int(v1: i64, v2: i64) -> i64 {\n    op_mul_long(v2, v1)"),
                 ("pub fn op_mul_int(v1: i64, v2: i64) -> i64 {\n    op_mul_long(v1, v2)",
                  "pub fn op_mul_int(v1: i64, v2: i64) -> i64 {\n    op_add_long(v1, v2)"),
                 None),
    "headers": ("src/c/loft_rt.h",
                ("LOFT_HOT_INLINE int64_t loft_add(loft_cx *cx,", "LOFT_HOT_INLINE  int64_t loft_add(loft_cx *cx,"),
                None, "differ in what every tool is made of (1): src/c/loft_rt.h"),
    "stdlib": ("default/01_code.loft", ("\n", "\n// edited\n"), None,
               "differ in what every tool is made of (1): default/01_code.loft"),
    "image": ("src/ir_store.rs",
              ("v.push(stores).set_field_int(stores, 0, i64::from(*d));",
               "v.push(stores).set_field_int(stores, 0, i64::from(*d) + 1);"),
              None, "writes another image of the standard library"),
}


def run(cmd, **env):
    """The exit code and all that `cmd` printed, shown as it ends."""
    p = subprocess.run(cmd, cwd=ROOT, env={**os.environ, **env}, stdout=subprocess.PIPE,
                       stderr=subprocess.STDOUT, text=True, errors="replace")
    print(p.stdout, flush=True)
    return p.returncode, p.stdout


def check(loft, files, *more):
    """`(exit code, the verdict lines, all it said)` of `lil_check.py`."""
    code, said = run([sys.executable, os.path.join(ROOT, "selfhost", "bench", "lil_check.py"), "--loft", loft,
                      "--jobs", str(min(4, os.cpu_count() or 1)), *more, *files], LOFT_NO_VERDICT_CACHE="1")
    return code, re.findall(r"^(?:FAIL\t.*|hold\t.*|FIXED\t.*|\d+ of \d+ program.*)$", said, re.M), said


def offered_objects():
    """Lay the C objects GitHub offers beside each tool, so that only C the edit changed is compiled."""
    gh = scratch._fetcher(ROOT)
    for name, row in scratch.tools().items():
        if name not in scratch.STAGES:
            continue
        with tempfile.TemporaryDirectory(prefix="loft-objects-") as tmp:
            packed = os.path.join(tmp, "objects")
            if gh.download(gh.objects_asset(name), packed, replaced=True):
                print(f"{name}: {tool_state.place_objects(ROOT, row['source'], packed)} objects", flush=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--kind", choices=tuple(KINDS))
    ap.add_argument("--list", action="store_true", help="name the kinds of edit")
    ap.add_argument("--build", action="store_true", help="build loft with the harmless edit, and stop")
    ap.add_argument("--own", action="store_true",
                    help="after --build: compare with tools that the edited loft builds")
    ap.add_argument("--profile", default="release", help="the cargo profile loft is built with")
    ap.add_argument("files", nargs="*", help="the programs checked")
    o = ap.parse_args()
    if o.own and o.kind and KINDS[o.kind][3]:
        sys.exit(f"{o.kind}: the offered loft never serves, so there is nothing to compare")
    if o.list or not o.kind:
        print("\n".join(KINDS))
        return 0
    path, harmless, defect, refused = KINDS[o.kind]
    at, loft = os.path.join(ROOT, path), os.path.join(ROOT, "target", o.profile, "loft")
    files = o.files or list(PROGRAMS)
    with open(at, encoding="utf-8", newline="") as fh:
        text = fh.read()
    if o.own:
        if harmless[1] not in text:
            sys.exit(f"{path} does not hold the harmless edit: run --build first")
        text = text.replace(harmless[1], harmless[0], 1)
    wrong = []

    def edited(old, new):
        """The compiler with `old` in the file replaced by `new`."""
        if old not in text:
            sys.exit(f"{path} no longer holds {old!r}: name another edit")
        with open(at, "w", encoding="utf-8", newline="") as fh:
            fh.write(text.replace(old, new, 1))
        if run(["cargo", "build", "-q", "--profile", o.profile, "--bin", "loft", "-j4"])[0]:
            sys.exit(f"loft does not build with the edit of {path}")

    def wants(what, ok):
        print(f"{'ok' if ok else 'WRONG'}: {o.kind}: {what}", flush=True)
        if not ok:
            wrong.append(what)

    if o.build:
        edited(*harmless)
        return 0
    try:
        for name, edit in (("harmless edit", harmless), ("defect", None if o.own else defect)):
            if edit is None:
                continue
            if not o.own:
                edited(*edit)
            if refused:
                try:
                    why = f"it serves: {offered_loft.find(ROOT, loft)[1]}"
                except offered_loft.Refused as e:
                    why = str(e)
                wants(f"{name}: the offered loft is refused: {why}", refused in why)
                continue
            code, verdicts, said = check(loft, files)
            wants(f"{name}: the offered loft built the tools, and the run names its commit",
                  "your loft has not compiled them" in said)
            wants(f"{name}: no tool was built here", " built here" not in said)
            wants(f"{name}: the check is {'red' if edit is defect else 'green'}", bool(code) == (edit is defect))
            if o.own:
                offered_objects()
                own, theirs, said = check(loft, files, "--local-tools")
                wants("harmless edit: tools the edited loft built give the same verdicts",
                      (own, theirs) == (code, verdicts) and "your loft has not" not in said)
    finally:
        with open(at, "w", encoding="utf-8", newline="") as fh:
            fh.write(text)
    print(f"{o.kind}: " + ("; ".join(wrong) if wrong else "holds"))
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
