#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Is a library's unit, built alone, the unit the whole build cuts for it?  (@PLN249 B10a)

    unit_alone.py LOFT PROGRAM WORK [--lib DIR]... [--only LABEL]... [--show N] [--reuse]

Builds PROGRAM whole as a per-file build (`LOFT_C_UNITS=1 LOFT_WRITE_HEADERS`), which writes
every file's header and the split C.  Then, for each library the headers name, a root that
only uses it (`use <label>;` and an empty `main`) is built with that library's header held
back, so the library is parsed and everything it uses is placed.  Prints, per library, the
length of its unit in both builds and how many lines differ; `--show N` prints the first N.
`--reuse` keeps a WORK the last run left (its whole build and headers).  A file refused when
built alone is reported and counted as a difference.  Exit 1 when any unit differs.
"""
import difflib
import os
import shutil
import subprocess
import tomllib
import sys

MARK = "/*@LOFT_UNIT "


def units(path):
    out = {}
    with open(path, encoding="utf-8") as f:
        for part in f.read().split(MARK):
            if part:
                head, _, body = part.partition("*/\n")
                out[head.strip()] = body.splitlines()
    return out


def emit(loft, libs, program, out, env, cwd):
    cmd = [loft]
    for d in libs:
        cmd += ["--lib", d]
    cmd += ["--native-emit", out, program]
    e = {**os.environ, "LOFT_NO_CACHE": "1", "LOFT_C_UNITS": "1", **env}
    r = subprocess.run(cmd, cwd=cwd, env=e, capture_output=True, text=True)
    # Kept beside the C: what a `LOFT_LOG` asked for (an IR dump of one function) is read there.
    with open(out + ".err", "w", encoding="utf-8") as f:
        f.write(r.stderr)
    if r.returncode != 0:
        raise Refused(f"{' '.join(cmd)} failed:\n{r.stderr[-3000:]}")
    return r.stderr


class Refused(Exception):
    """A build that did not compile."""


def labels(hdr):
    """Each used file's label, from the `@use <label>\\t<file>` lines of every header."""
    out = {}
    for name in os.listdir(hdr):
        if name.endswith(".hdr.keys"):
            with open(os.path.join(hdr, name), encoding="utf-8") as f:
                for line in f:
                    if line.startswith("@use "):
                        label, _, file = line[5:].rstrip("\n").partition("\t")
                        out[os.path.abspath(file)] = (label, header_name(file, label))
    return out


def header_name(file, label):
    """`headers::header_path`: the header of `file` is named by its package key — the
    package's name and the file's path inside the entry's directory — else by its label."""
    d = os.path.dirname(os.path.abspath(file))
    for _ in range(8):
        manifest = os.path.join(d, "loft.toml")
        if os.path.isfile(manifest):
            with open(manifest, "rb") as f:
                m = tomllib.load(f)
            pkg = m.get("package", m)
            name = pkg.get("name")
            if not name:
                break
            entry = pkg.get("entry", f"src/{name}.loft")
            base = os.path.join(d, os.path.dirname(entry))
            rel = os.path.relpath(os.path.abspath(file), base)
            if rel.startswith(".."):
                break
            tail = os.path.splitext(rel)[0].replace(os.sep, "::")
            key = name if tail == name else f"{name}::{tail}"
            return key.replace("::", ".") + ".hdr"
        d = os.path.dirname(d)
    return label.replace("::", ".") + ".hdr"


def main():
    args = sys.argv[1:]
    if args[:1] in (["-h"], ["--help"]):
        print(__doc__.strip())
        return 0
    if len(args) < 3:
        print(__doc__.strip())
        return 2
    loft, program, work = (os.path.abspath(a) for a in args[:3])
    libs, only, show, reuse = [], [], 0, False
    rest = args[3:]
    while rest:
        flag = rest.pop(0)
        if flag == "--lib":
            libs.append(os.path.abspath(rest.pop(0)))
        elif flag == "--only":
            only.append(rest.pop(0))
        elif flag == "--show":
            show = int(rest.pop(0))
        elif flag == "--reuse":
            reuse = True
    hdr = os.path.join(work, "hdr")
    whole = os.path.join(work, "whole.c")
    if not (reuse and os.path.isfile(whole) and os.path.isdir(hdr)):
        shutil.rmtree(work, ignore_errors=True)
        os.makedirs(hdr)
        try:
            emit(loft, libs, program, whole, {"LOFT_WRITE_HEADERS": hdr}, work)
        except Refused as e:
            sys.exit(str(e))
    cut = units(whole)
    differ = 0
    for file, (label, header) in sorted(labels(hdr).items()):
        if only and label not in only:
            continue
        held = os.path.join(work, "held")
        shutil.rmtree(held, ignore_errors=True)
        shutil.copytree(hdr, held)
        for suffix in ("", ".keys", ".dschema"):
            p = os.path.join(held, header + suffix)
            if os.path.exists(p):
                os.remove(p)
        # Beside the program: a file is named from the program's directory in what a build
        # writes (`source_name`), and the driver builds a file's unit for that program.
        root = os.path.join(os.path.dirname(program), f".unit-alone-{os.getpid()}.loft")
        with open(root, "w", encoding="utf-8") as f:
            # A program names a file of a library directory by its name alone; the label is
            # the package's (`selfhost::report`).
            f.write(f"use {label.split('::')[-1]};\n\nfn main() {{\n}}\n")
        alone = os.path.join(work, f"alone-{label.replace('::', '.')}.c")
        try:
            emit(loft, libs, root, alone, {"LOFT_HEADERS": held}, work)
        except Refused as e:
            # A file its own header's users compile but that is refused alone: a header
            # misses what its build needs.  Counted as a difference; the walk goes on.
            first = next((l for l in str(e).splitlines() if l.startswith("error")), "")
            print(f"{label}: refused alone: {first}")
            differ += 1
            continue
        finally:
            os.remove(root)
        mine = units(alone).get(f"file {file}", [])
        theirs = cut.get(f"file {file}", [])
        diff = [
            line
            for line in difflib.unified_diff(theirs, mine, lineterm="", n=0)
            if line[:1] in "+-" and line[:3] not in ("+++", "---")
        ]
        differ += bool(diff)
        print(f"{label}: cut {len(theirs)} lines, alone {len(mine)}, {len(diff)} differ")
        for line in diff[:show]:
            print(f"    {line[:200]}")
    return 1 if differ else 0


if __name__ == "__main__":
    sys.exit(main())
