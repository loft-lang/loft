#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The type table and the default images of an emitted C program, as rows a test compares with.

`c_tables.py PROG.c` writes `PROG.ctypes` and `PROG.cdflt` beside it, for the port's own tests
(`selfhost/tests/types_test.loft`).  `tests/selfhost.rs` and `lil_check.py` both make them here.
"""
import os
import re
import sys

KINDS = ["SCALAR", "TEXT", "STRUCT", "VECTOR", "ENUM", "CHILD", "HASH", "INDEX", "ORDERED",
         "RADIX", "TRIE", "DBREF"]


def _numbers(text):
    return [t.strip() for t in re.split(r"[{},]", text) if t.strip()]


def _table(line, prefix):
    """The name and the numbers of `<prefix><name>[] = …;`, or None."""
    if not line.startswith(prefix) or "[] = " not in line:
        return None
    name, body = line[len(prefix):].split("[] = ", 1)
    return name, _numbers(body.rstrip(";"))


def _groups(numbers, n):
    return [",".join(numbers[i:i + n]) for i in range(0, len(numbers), n)]


def type_table(c):
    """The rows of `loft_types`, one line per type in the form `selfhost/src/types.loft`'s
    `render` writes: `tp kind size elem n owns_heap linked`, then each field as
    `pos,type,view,hidden,group`, then a struct enum's variants as `variants=a,b,…`, then a keyed
    collection's key parts as `keys=type,pos,start;…`."""
    fields, variants, keys, rows = {}, {}, {}, []
    for line in c.splitlines():
        if key := _table(line, "static const loft_key "):
            keys[key[0]] = _groups(key[1], 3)
            continue
        if (var := _table(line, "static const uint16_t ")) and var[0].startswith("loft_variants"):
            variants[var[0]] = var[1]
            continue
        if fld := _table(line, "static const loft_fld "):
            fields[fld[0]] = _groups(fld[1], 6)
            continue
        t = line.lstrip()
        if not t.startswith("[") or "] = {" not in t:
            continue
        tp, body = t[1:].split("] = {", 1)
        if "LOFT_T_" not in body:
            continue
        p = _numbers(body.rstrip(","))
        out = [tp, str(KINDS.index(p[0].removeprefix("LOFT_T_"))), p[1], p[2], p[3], p[6], p[9]]
        out += fields.get(p[4], [])[:int(p[3]) if p[3].isdigit() else 0]
        if variants.get(p[5]):
            out.append("variants=" + ",".join(variants[p[5]]))
        if keys.get(p[7]):
            out.append("keys=" + ";".join(keys[p[7]]))
        rows.append(" ".join(out))
    return "\n".join(rows)


def default_images(c):
    """The default images (`static const uint8_t loft_dflt_<ident>[n] = { … };`), one line per
    type: the type's C name, then its bytes."""
    rows = []
    for line in c.splitlines():
        m = re.match(r"static const uint8_t loft_dflt_([^\[]*)\[.*?= \{(.*)", line)
        if m:
            data = m.group(2).rstrip(";").rstrip("}")
            rows.append(f"{m.group(1)} {' '.join(b.strip() for b in data.split(',') if b.strip())}")
    return "\n".join(rows)


def write_beside(path):
    with open(path, encoding="utf-8") as fh:
        c = fh.read()
    stem = os.path.splitext(path)[0]
    for ext, text in ((".ctypes", type_table(c)), (".cdflt", default_images(c))):
        with open(stem + ext, "w", encoding="utf-8", newline="\n") as fh:
            fh.write(text)


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    if sys.argv[1] in ("-h", "--help"):
        print(__doc__)
        sys.exit(0)
    for prog in sys.argv[1:]:
        write_beside(prog)
