#!/usr/bin/env python3
# Copyright (c) 2027 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Which files of loft in loft name a module they have no `use` line for.

    nouse.py [PREFIX …]         each such file with the modules; only files whose name starts with a PREFIX
    nouse.py --add [PREFIX …]   write the missing lines, behind the last `use` line of the file

Such a file compiles, because another file of the program uses the module.  A tree of files built
from the `use` lines misses that edge, so it may build in a wrong order or leave a file unbuilt.
Run it from the root of the repository; it reads `selfhost` and `lib/loft_*`.  Exit 1: a line is missing.
"""
import glob
import os
import re
import sys


def code_of(text):
    """`text` with its comments and the literal part of its texts blanked; what stands in `{…}` is code."""
    out, i, n = [], 0, len(text)
    # What is open, the innermost last: a text as the mark that closes it (`"`, a backtick, or `\\"` for a text
    # inside the `{…}` of another), and a `{…}` of a text as the number of braces open inside it.
    opened = []
    while i < n:
        c, two = text[i], text[i : i + 2]
        if opened and isinstance(opened[-1], str):
            if text.startswith(opened[-1], i):
                i += len(opened.pop())
            elif c == "\\" or two in ("{{", "}}"):
                i += 2
            else:
                if c == "{":
                    opened.append(0)
                out.append("\n" if c == "\n" else " ")
                i += 1
            continue
        if two == "//":
            end = text.find("\n", i)
            i = n if end < 0 else end
        elif c == "'":
            i = text.index("'", i + (3 if text[i + 1] == "\\" else 2)) + 1
        elif c in '"`' or two == '\\"':
            opened.append(c if c in '"`' else two)
            out.append(" ")
            i += len(opened[-1])
        elif c == "}" and opened and opened[-1] == 0:
            opened.pop()
            out.append(" ")
            i += 1
        else:
            if opened and c in "{}":
                opened[-1] += 1 if c == "{" else -1
            out.append(c)
            i += 1
    return "".join(out)


def sources():
    found = []
    for pattern in ("selfhost/**/*.loft", "lib/loft_*/**/*.loft"):
        found += glob.glob(pattern, recursive=True)
    return sorted(p for p in found if "/." not in p)


def module_of(path):
    return os.path.basename(path)[: -len(".loft")]


def missing(path, modules):
    with open(path, encoding="utf-8") as fh:
        text = fh.read()
    code = code_of(text)
    used = set(re.findall(r"^\s*(?:pub )?use (\w+)", code, re.M))
    named = set(re.findall(r"(?<![\w:])([a-z]\w*)::(?=[A-Za-z_])", code))
    return text, sorted((named & modules) - used - {module_of(path)})


def add(path, text, names):
    lines = text.split("\n")
    at = max((i for i, line in enumerate(lines) if re.match(r"(pub )?use \w", line)), default=None)
    if at is None:
        sys.exit(f"{path} has no `use` line to put another behind")
    while ";" not in lines[at]:
        at += 1
    lines[at + 1 : at + 1] = [f"use {name};" for name in names]
    with open(path, "w", encoding="utf-8") as fh:
        fh.write("\n".join(lines))


def main(args):
    if "--help" in args or "-h" in args:
        print(__doc__)
        return 0
    write = "--add" in args
    prefixes = tuple(a for a in args if not a.startswith("-"))
    files = sources()
    modules = {module_of(p) for p in files}
    left = 0
    for path in files:
        if prefixes and not module_of(path).startswith(prefixes):
            continue
        text, names = missing(path, modules)
        if not names:
            continue
        print(path, *names)
        if write:
            add(path, text, names)
        else:
            left = 1
    return left


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
