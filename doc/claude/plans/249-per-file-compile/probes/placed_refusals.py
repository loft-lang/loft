#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Does a caller refuse and compile alike when its callees are placed from a header?  (@PLN249 B10)

    placed_refusals.py LOFT WORK CELL.loft... [--show]

Each CELL is one program.  It is split mechanically: every type, constant and function but
`main` moves to `lib/m.loft` and is made `pub` (struct and variant fields too), and the root
keeps `main` under `use m::*;`.  The library's header is written by a build of a root with an
empty `main` (a refused program writes none).  Then the root is built twice — whole, and with
`m` placed from its header — and the two are compared: the diagnostics (file and line dropped),
and, where both compile, the root's own unit of the split C.  A cell the split cannot carry
(the whole build of the split program fails where the cell did not refuse) is reported as
`skip`.  Exit 1 when any cell differs.
"""
import os
import re
import shutil
import subprocess
import sys

MARK = "/*@LOFT_UNIT "
ITEM = re.compile(r"^(pub\s+)?(struct|enum|fn|type|const)\b")
CONST = re.compile(r"^([A-Z][A-Z0-9_]*)\s*(:[^=]*)?=")


def items(text):
    """Top-level items as (kind, name, text); comments and blank lines between them dropped."""
    out, cur = [], None
    depth = 0
    for line in text.splitlines():
        if depth == 0 and cur is None:
            s = line.strip()
            if not s or s.startswith("//"):
                continue
            cur = [line]
        else:
            cur.append(line)
        depth += line.count("{") - line.count("}")
        if depth <= 0 and (line.rstrip().endswith("}") or line.rstrip().endswith(";")):
            out.append("\n".join(cur))
            cur, depth = None, 0
    if cur:
        out.append("\n".join(cur))
    return out


def publish(item):
    head = item.lstrip()
    if head.startswith("use "):
        return item
    m = ITEM.match(head)
    if m and not m.group(1):
        head = "pub " + head
    elif not m and CONST.match(head):
        head = "pub const " + head
    if re.match(r"pub\s+(struct|enum)\b", head):
        body_at = head.find("{")
        if body_at >= 0:
            head = head[:body_at] + re.sub(
                r"([{,]\s*)(?!pub\b)([a-z_][a-z0-9_]*)\s*:", r"\1pub \2:", head[body_at:]
            )
    return head


def split(cell, work):
    text = open(cell, encoding="utf-8").read()
    uses, lib, main = [], [], None
    for it in items(text):
        s = it.lstrip()
        if s.startswith("use "):
            uses.append(s)
        elif re.match(r"(pub\s+)?fn\s+main\s*\(", s):
            main = s
        else:
            lib.append(publish(it))
    if main is None:
        return False
    os.makedirs(os.path.join(work, "lib"), exist_ok=True)
    with open(os.path.join(work, "lib", "m.loft"), "w", encoding="utf-8") as f:
        f.write("\n".join(uses + lib) + "\n")
    head = "\n".join(uses + ["use m::*;"]) + "\n\n"
    with open(os.path.join(work, "main.loft"), "w", encoding="utf-8") as f:
        f.write(head + main + "\n")
    with open(os.path.join(work, "empty.loft"), "w", encoding="utf-8") as f:
        f.write(head + "fn main() {}\n")
    return True


def build(loft, work, root, out, env_pair):
    env = dict(os.environ, LOFT_NO_CACHE="1", LOFT_C_UNITS="1", LOFT_TIMEOUT="120")
    if env_pair:
        env[env_pair[0]] = env_pair[1]
    r = subprocess.run(
        [loft, "--lib", os.path.join(work, "lib"), "--native-emit", os.path.join(work, out),
         os.path.join(work, root)],
        cwd=work, env=env, capture_output=True, text=True, timeout=300,
    )
    path = os.path.join(work, out)
    c = open(path, encoding="utf-8").read() if r.returncode == 0 and os.path.exists(path) else ""
    return r.returncode, r.stderr, c


def diags(stderr):
    """The diagnostics, each without its file and line, as a sorted list."""
    out = []
    for line in stderr.splitlines():
        if line.startswith("header "):
            continue
        m = re.match(r"\s*(Error|Warning|Advice|error|warning|advice)\b[:\[]?(.*)", line)
        if m:
            msg = re.sub(r"\s+at\s+\S+:\d+(:\d+)?", "", m.group(2))
            out.append(f"{m.group(1).lower()}{msg}")
    return sorted(out)


def root_unit(c):
    for part in c.split(MARK):
        head = part[: part.find("*/")]
        if head.startswith("file ") and head.rstrip().endswith("main.loft"):
            return part
    return ""


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    show = "--show" in sys.argv
    loft, work, cells = os.path.abspath(args[0]), os.path.abspath(args[1]), args[2:]
    bad = 0
    for cell in cells:
        name = os.path.splitext(os.path.basename(cell))[0]
        w = os.path.join(work, name[:60])
        shutil.rmtree(w, ignore_errors=True)
        os.makedirs(w)
        if not split(cell, w):
            print(f"skip  {name}: no main")
            continue
        hdr = os.path.join(w, "hdr")
        os.makedirs(hdr)
        code, err, _ = build(loft, w, "empty.loft", "empty.c", ("LOFT_WRITE_HEADERS", hdr))
        if code != 0:
            print(f"skip  {name}: the split library does not compile")
            if show:
                print("   " + "\n   ".join(err.splitlines()[:6]))
            continue
        # The whole build is a per-file build too (it writes headers), so names are by key.
        whole_hdr = os.path.join(w, "hdr-whole")
        os.makedirs(whole_hdr)
        wc, we, wtext = build(loft, w, "main.loft", "whole.c", ("LOFT_WRITE_HEADERS", whole_hdr))
        pc, pe, ptext = build(loft, w, "main.loft", "placed.c", ("LOFT_HEADERS", hdr))
        if not os.path.exists(os.path.join(hdr, "m.hdr")):
            print(f"skip  {name}: no header written for the library")
            continue
        dw, dp = diags(we), diags(pe)
        same = wc == pc and dw == dp and (wc != 0 or root_unit(wtext) == root_unit(ptext))
        verdict = "same " if same else "DIFF "
        bad += not same
        print(f"{verdict} {name}: exit {wc}/{pc}, diagnostics {len(dw)}/{len(dp)}")
        if not same and show:
            for d in sorted(set(dw) ^ set(dp)):
                print(f"   {'whole ' if d in dw else 'placed'} {d[:150]}")
            if wc == 0 and pc == 0:
                a, b = root_unit(wtext).splitlines(), root_unit(ptext).splitlines()
                diff = [(x, y) for x, y in zip(a, b) if x != y][:3]
                print(f"   unit {len(a)}/{len(b)} lines: {diff}")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
