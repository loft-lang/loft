#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The names a loft.toml may hold: one list, `index/manifest_names.tsv`, for every reader.

    scripts/manifest_names.py write    after an edit of the list: its copy in the loft compiler
    scripts/manifest_names.py check    the copy is current, every name a reader asks for is on the
                                       list, and every name on the list has the reader it states

src/manifest_names.rs compiles the list in as it stands; `selfhost/src/manifest_names.loft` is
written from it.
"""

import glob
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LIST = os.path.join(ROOT, "index", "manifest_names.tsv")
PORT = os.path.join(ROOT, "selfhost", "src", "manifest_names.loft")
READERS = ("loft", "sandbox", "scripts", "nobody")


def read(*path):
    with open(os.path.join(ROOT, *path), encoding="utf-8") as fh:
        return fh.read()


def rows():
    out = []
    for n, line in enumerate(read(LIST).splitlines(), 1):
        if line.startswith("#"):
            continue
        f = line.split("\t")
        if len(f) != 6 or f[4] not in ("yes", "no") or f[5] not in READERS \
                or not (f[3] in ("first", "-") or re.fullmatch(r"\d+\.\d+\.\d+", f[3])) or (f[3] == "-" and f[4] == "yes"):
            sys.exit(f"index/manifest_names.tsv:{n}: a line is section, name, kind or values, since (a version, "
                     f"`first` or `-`), floor (yes or no) and read by ({', '.join(READERS)})")
        out.append(f)
    return out


def port_text():
    body = "\\n".join("\\t".join((s, n, since, floor)) for s, n, _, since, floor, _ in rows())
    return ("// Copyright (c) 2026 Jurjen Stellingwerff\n// SPDX-License-Identifier: LGPL-3.0-or-later\n//\n"
            "// @F16 @I77 — Functions & declarations, part: the names of a loft.toml, written by\n"
            "// `scripts/manifest_names.py write` from index/manifest_names.tsv.  Edit the list, not this file.\n\n"
            "// One line for each name: section, name, the loft it came with, and whether a package's floor\n"
            "// must reach that loft.\n"
            f'pub const ROWS = "{body}";\n')


def _body(text, start):
    """The source of the function that begins with `start`."""
    at = text.index(start)
    return text[at:text.index("\n}\n", at)]


def asked():
    """`(section, name, where)` of every name a reader asks a manifest for."""
    out = []
    rust = _body(read("src", "manifest.rs"), "fn apply_kv(")
    where = "src/manifest.rs"
    for section, block in re.findall(r'if section == "(\[\[[\w.]+\]\]|build)" \{(.*?)\n    \}\n', rust, re.S):
        names = re.findall(r'"([\w-]+)" =>', block) + re.findall(r'key == "([\w-]+)"', block)
        out += [(section, n, where) for n in names]
    target = rust[rust.index('strip_prefix("build.target.")'):rust.index("match (section, key)")]
    requires, plain = target.split("} else {")[:2]
    out += [("build.target.*.requires", n, where) for n in re.findall(r'"([\w-]+)" =>', requires)]
    out += [("build.target.*", n, where) for n in re.findall(r'"([\w-]+)" =>', plain)]
    out += [(s, n or "*", where) for s, n in re.findall(r'\("([\w.]+)", (?:"([\w-]+)"|_)\)', rust)]
    box = _body(read("src", "sandbox.rs"), "pub fn parse_sandbox_config(")
    out += [("sandbox", "*", "src/sandbox.rs")]
    out += [("profile.*", n, "src/sandbox.rs") for n in re.findall(r'"([a-z_]+)" =>', box)]
    box = _body(read("selfhost", "src", "sandbox_policy.loft"), "pub fn parse_sandbox_config(")
    out += [("profile.*", n, "selfhost/src/sandbox_policy.loft") for n in re.findall(r'\bk == "([a-z_]+)"', box)]
    for f in sorted(glob.glob(os.path.join(ROOT, "selfhost", "src", "*.loft"))):
        out += [(s, n, os.path.relpath(f, ROOT)) for s, n in
                re.findall(r'toml_raw\([^;]*?"\[([a-z.]+)\]", \w+, "([\w-]+)"\)', read(f))]
    for f in sorted(glob.glob(os.path.join(ROOT, "scripts", "*.py")) + glob.glob(os.path.join(ROOT, "selfhost", "bench", "*.py"))):
        text = read(f)
        if "tomllib" in text and not f.endswith("_test.py"):
            out += [(s, n, os.path.relpath(f, ROOT)) for s, n in re.findall(
                r'["\'](package|library|native|c|triggers|android)["\'](?:, \{\})?[\])](?: or \{\}\))?(?:\[|\.get\()["\']([\w-]+)["\']', text)]
    return out


def wrong():
    listed = {(s, n): by for s, n, _, _, _, by in rows()}
    found, out = set(), []
    for section, name, where in asked():
        if (section, name) in listed:
            found.add((section, name, "scripts" if where.endswith(".py") else "sandbox" if "sandbox" in where else "loft"))
        else:
            out.append(f"{where} reads `[{section}] {name}`: add it to index/manifest_names.tsv")
    for (section, name), by in listed.items():
        if by != "nobody" and (section, name, by) not in found and not section.startswith("thirdparty"):
            if by == "scripts" and any(f'"{name}"' in read(f) for f in glob.glob(os.path.join(ROOT, "scripts", "*.py"))
                                       if os.path.basename(f) != os.path.basename(__file__)):
                continue
            out.append(f"index/manifest_names.tsv: nothing in {by} reads `[{section}] {name}`")
    if not os.path.isfile(PORT) or read(PORT) != port_text():
        out.append("selfhost/src/manifest_names.loft is behind the list: run scripts/manifest_names.py write")
    return sorted(set(out))


def main():
    if sys.argv[1:] == ["write"]:
        with open(PORT, "w", encoding="utf-8") as fh:
            fh.write(port_text())
    elif sys.argv[1:] != ["check"]:
        sys.exit(__doc__)
    found = wrong()
    print("\n".join(found), end="\n" if found else "")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
