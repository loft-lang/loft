#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 Q28: which struct field defaults read a field declared BELOW them?

    python3 default_census.py DIR…        reads the text of every .loft file; seconds

Prints one row per default that reads `$.name` where `name` is declared below it in the
same struct: `own` when that field has a default of its own (the read answers 0 or null
unless the construction supplies it), `required` when it has none (the construction
always writes it first, so the read is right).  The last line is the totals.
"""
import pathlib
import re
import sys

STRUCT = re.compile(r"\bstruct\s+(\w+)[^{;]*\{")
FIELD = re.compile(r"^\s*(?:const\s+|pub\s+)*(\w+)\s*:")
READ = re.compile(r"\$\.(\w+)")


def body(text, start):
    depth = 0
    for i in range(start, len(text)):
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
            if depth == 0:
                return text[start + 1:i]
    return ""


def fields(src):
    out, depth, cur = [], 0, ""
    for ch in src:
        depth += ch in "([{<"
        depth -= ch in ")]}>"
        if ch == "," and depth == 0:
            out.append(cur)
            cur = ""
        else:
            cur += ch
    return out + [cur]


def main():
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        print(__doc__)
        return
    structs = with_read = own = required = 0
    for root in sys.argv[1:]:
        for path in sorted(pathlib.Path(root).rglob("*.loft")):
            if not path.is_file():
                continue
            text = re.sub(r"//[^\n]*", "", path.read_text(encoding="utf-8", errors="replace"))
            for m in STRUCT.finditer(text):
                structs += 1
                decl = []
                for part in fields(body(text, m.end() - 1)):
                    f = FIELD.match(part.strip())
                    if f:
                        decl.append((f.group(1), part.split("=", 1)[1] if "=" in part else None))
                with_read += any(d and READ.search(d) for _, d in decl)
                for i, (name, default) in enumerate(decl):
                    for read in READ.findall(default or ""):
                        below = [d for n, d in decl[i + 1:] if n == read]
                        if below:
                            kind = "own" if below[0] is not None else "required"
                            own += kind == "own"
                            required += kind == "required"
                            print(f"{kind}\t{path}\t{m.group(1)}.{name} reads {read}")
    print(f"structs {structs}\twith a `$` default {with_read}\treads below: "
          f"own default {own}, required {required}")


if __name__ == "__main__":
    main()
