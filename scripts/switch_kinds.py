#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""What each `LOFT_NO_*` switch turns off, and which optimisations changed lately.

`scripts/switch_kinds.tsv` gives every switch the compiler or the runtime reads one word:

    optimisation   the interpreter runs it too and the program means the same without it, so
                   `scripts/switch_ab.py` compares the two forms
    compiled       only the C the compiler writes changes: the interpreter is its second answer
    fix            the off form is a defect a cure removed; the cells that say `@catches:` or `@caught-by:` hold it
    other          a checking mode, a diagnostic, a cache, an install or a build step: no program's code changes

An optimisation whose off form alone is refused has the reason in a third column and is not
compared.  `scripts/switch_texts.tsv` lists the programs whose text rightly differs with a compared
one, with both texts and the rule that decides.

    scripts/switch_kinds.py check                 # every switch has a word, and a true one
    scripts/switch_kinds.py list [KIND]           # the switches of one kind (optimisation)
    scripts/switch_kinds.py changed [--days N] [--since REV] [-v] [--size N]
                                                  # the optimisations added or changed since then
    scripts/switch_kinds.py all [--size N] [--part K/M]
                                                  # every optimisation, or part K of M of them

`--size N` writes up to N switches on a line, joined by `+`: one run of `switch_ab.py` with all of
them off, which asks a program again with each alone where the two answers differ.

An optimisation CHANGED when the code that asks its switch did: the lines naming the switch with
the function around them, and, where that function only answers whether the switch is set, every
function that calls it.  Of a function longer than LONG lines only the NEAR lines on each side of
the question count: a change at its other end is another subject.  Comments and layout do not
count, nor does a function that only moved.
"""
import argparse
import collections
import io
import os
import re
import subprocess
import sys
import tarfile

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REGISTER = os.path.join(HERE, "scripts", "switch_kinds.tsv")
TEXTS = os.path.join(HERE, "scripts", "switch_texts.tsv")
KINDS = ("optimisation", "compiled", "fix", "other")
SWITCH = re.compile(r"\bLOFT_NO_[A-Z0-9_]+\b")
CATCHES = re.compile(r"^// @(?:catches|caught-by): (LOFT_NO_[A-Z0-9_]+)(?![A-Z0-9_+])", re.M)
SOURCE = (".rs", ".c", ".h")
# A function that only answers "is it on?" is this short; a longer one does the work itself.
ACCESSOR_LINES = 12
LONG, NEAR = 80, 30
RUST_FN = re.compile(r"^(\s*)(?:pub(?:\([^)]*\))?\s+)?(?:const\s+|unsafe\s+|extern\s+\"C\"\s+)*fn\s+(\w+)")
C_FN = re.compile(r"^(?!\s|#|typedef|struct|enum|union)[\w\s\*]+?\b(\w+)\s*\([^;]*$")


def fail(text):
    sys.exit(f"switch_kinds: {text}")


def without_comments(text):
    """The code with every comment blanked, line numbers kept.  A string is read past, so a `//`
    inside one stays."""
    out = re.sub(r'"(?:\\.|[^"\\])*"|//[^\n]*|/\*.*?\*/',
                 lambda m: m[0] if m[0][0] == '"' else re.sub(r"[^\n]", "", m[0]), text, flags=re.S)
    return out


def tree_sources(rev=None):
    """{path: code without comments} of src/, of the working tree or of a commit."""
    out = {}
    if rev is None:
        for root, _, files in os.walk(os.path.join(HERE, "src")):
            for f in files:
                if f.endswith(SOURCE):
                    path = os.path.join(root, f)
                    with open(path, encoding="utf-8", errors="replace") as fh:
                        out[os.path.relpath(path, HERE)] = without_comments(fh.read())
        return out
    done = subprocess.run(["git", "archive", rev, "src"], cwd=HERE, stdout=subprocess.PIPE)
    if done.returncode:
        fail(f"cannot read src/ of {rev}")
    with tarfile.open(fileobj=io.BytesIO(done.stdout)) as tar:
        for m in tar:
            if m.isfile() and m.name.endswith(SOURCE):
                out[m.name] = without_comments(tar.extractfile(m).read().decode("utf-8", "replace"))
    return out


def functions(path, text):
    """(name, first line, last line) of each function, 0-based; a nested one is listed as well."""
    lines = text.split("\n")
    rust = path.endswith(".rs")
    found = []
    for i, line in enumerate(lines):
        m = RUST_FN.match(line) if rust else C_FN.match(line)
        if not m:
            continue
        indent = m[1] if rust else ""
        end = None
        for j in range(i, len(lines)):
            if (j > i or not rust) and lines[j].startswith(indent + "}"):
                end = j
                break
            stop = lines[j].rstrip()
            if "{" not in "".join(lines[i:j + 1]) and stop.endswith(";"):
                break                                   # a declaration: no body
            if j == i and stop.endswith("}"):
                end = j
                break
        if end is not None:
            found.append((m[2] if rust else m[1], i, end))
    return found


class Tree:
    """The code of one state of src/, by the places that ask each switch."""

    def __init__(self, rev=None):
        self.lines = {path: text.split("\n") for path, text in tree_sources(rev).items()}
        self.fns = {path: functions(path, "\n".join(lines)) for path, lines in self.lines.items()}
        self.homes = collections.defaultdict(set)        # a function's name -> the files defining it
        for path, fns in self.fns.items():
            for name, _, _ in fns:
                self.homes[name].add(path)
        self.named = collections.defaultdict(list)       # switch -> [(path, line)]
        self.words = collections.defaultdict(list)       # a called name -> [(path, line)]
        for path, lines in self.lines.items():
            for i, line in enumerate(lines):
                for s in SWITCH.findall(line):
                    self.named[s].append((path, i))
                for name in set(re.findall(r"\b(\w+)\s*\(", line)):
                    self.words[name].append((path, i))

    def around(self, path, line):
        """The innermost function holding the line, or None."""
        held = [f for f in self.fns[path] if f[1] <= line <= f[2]]
        return max(held, key=lambda f: f[1]) if held else None

    def callers(self, name, home):
        """The lines that call `name` of the file `home`.  A name several files define is read as
        that file's own where the call stands in it or names its module."""
        module = os.path.splitext(os.path.basename(home))[0]
        if module == "mod":
            module = os.path.basename(os.path.dirname(home))
        for path, i in self.words.get(name, ()):
            line = self.lines[path][i]
            if re.search(r"\bfn\s+" + name + r"\b", line):
                continue
            if len(self.homes[name]) == 1 or path == home or re.search(rf"\b{module}::{name}\s*\(", line):
                yield path, i

    def asked(self, switch):
        """The lines that ask the switch, by themselves or through a function that answers it."""
        out = set()
        for path, line in self.named.get(switch, ()):
            out.add((path, line))
            fn = self.around(path, line)
            if fn and fn[2] - fn[1] < ACCESSOR_LINES:
                out |= set(self.callers(fn[0], path))
        return out

    def text(self, path, line):
        fn = self.around(path, line)
        if fn is None:
            a, b = line, line
        elif fn[2] - fn[1] <= LONG:
            _, a, b = fn
        else:
            a, b = max(fn[1], line - NEAR), min(fn[2], line + NEAR)
        return " ".join(" ".join(self.lines[path][a:b + 1]).split())

    def code(self, switch):
        """The code at those lines, sorted, so what only moved reads the same."""
        return sorted({self.text(path, line) for path, line in self.asked(switch)})

    def files(self, switch):
        return {path for path, _ in self.asked(switch)}


def texts():
    """{(switch, program's file name): the rule, or the issue} of the differences that were read."""
    out = {}
    if not os.path.exists(TEXTS):
        return out
    with open(TEXTS, encoding="utf-8") as fh:
        for n, line in enumerate(fh, 1):
            if line.startswith("#") or not line.strip():
                continue
            cols = line.rstrip("\n").split("\t")
            if len(cols) != 5 or not all(cols) or not re.match(r"@FR-|loft#\d", cols[4]):
                fail(f"{os.path.relpath(TEXTS, HERE)}:{n}: want switch, program, both texts and the rule (`@FR-…`) or the issue (`loft#…`), by tabs")
            out[cols[0], cols[1]] = cols[4]
    return out


def register():
    """The word of each switch, the switches in the file's order, and those not compared."""
    kinds, order, apart = {}, [], set()
    with open(REGISTER, encoding="utf-8") as fh:
        for n, line in enumerate(fh, 1):
            if line.startswith("#") or not line.strip():
                continue
            cols = line.rstrip("\n").split("\t")
            if len(cols) not in (2, 3) or cols[1] not in KINDS or not cols[-1]:
                fail(f"{os.path.relpath(REGISTER, HERE)}:{n}: want `<switch><tab><{'|'.join(KINDS)}>`")
            if len(cols) == 3:
                if cols[1] != "optimisation":
                    fail(f"{os.path.relpath(REGISTER, HERE)}:{n}: only an optimisation says why it is not compared")
                apart.add(cols[0])
            if cols[0] in kinds:
                fail(f"{os.path.relpath(REGISTER, HERE)}:{n}: {cols[0]} is listed twice")
            kinds[cols[0]] = cols[1]
            order.append(cols[0])
    return kinds, order, apart


def caught():
    """The switches a program says it catches: {switch: one such program}."""
    suite = os.environ.get("LOFT_SUITE_DIR", os.path.join(HERE, "..", "loft-suite"))
    out = {}
    for base in (os.path.join(HERE, "tests"), os.path.join(suite, "rules"), os.path.join(suite, "attic")):
        for root, _, files in os.walk(base):
            for f in files:
                if f.endswith(".loft"):
                    with open(os.path.join(root, f), encoding="utf-8", errors="replace") as fh:
                        for s in CATCHES.findall(fh.read()):
                            out.setdefault(s, f)
    return out


def check():
    kinds, order, apart = register()
    asked = {s for text in tree_sources().values() for s in SWITCH.findall(text)}
    bad = []
    for s in sorted(asked - set(kinds)):
        bad.append(f"{s} has no word: add it to {os.path.relpath(REGISTER, HERE)}.  Off, does a program mean the same "
                   "(optimisation, or compiled where only the written C changes), or is a defect back (fix)?")
    for s in sorted(set(kinds) - asked):
        bad.append(f"{s} is read by nothing under src/: drop its line")
    if order != sorted(order):
        bad.append("the lines are not in the order of their names")
    for s, program in sorted(caught().items()):
        if kinds.get(s) == "optimisation":
            bad.append(f"{s} is called an optimisation, and {program} says it catches a defect with it off: a fix")
    for s, program in sorted(texts()):
        if kinds.get(s) != "optimisation" or s in apart:
            bad.append(f"{os.path.relpath(TEXTS, HERE)} lists {program} for {s}, which is not compared: drop the line")
    for line in bad:
        print(f"switch_kinds: {line}")
    return 1 if bad else 0


def optimisations():
    """The optimisations that are compared."""
    kinds, order, apart = register()
    return [s for s in order if kinds[s] == "optimisation" and s not in apart]


def before(days):
    """The newest commit of this history that is at least `days` old."""
    rev = subprocess.run(["git", "rev-list", "-1", "--first-parent", f"--before={days} days ago", "HEAD"],
                         cwd=HERE, stdout=subprocess.PIPE, text=True).stdout.strip()
    if not rev:
        fail(f"no commit here is {days} days old: the checkout needs its history (fetch-depth: 0)")
    return rev


def changed(since, verbose):
    old, new = Tree(since), Tree()
    out = []
    for s in optimisations():
        was, now = old.code(s), new.code(s)
        if was != now:
            out.append(s)
            if verbose:
                what = "new" if not old.named.get(s) else "changed"
                print(f"{s}\t{what}\t{' '.join(sorted(new.files(s)))}", file=sys.stderr)
    return out


def grouped(switches, size):
    """The switches at most `size` to a run.  Two that ask in one file, or that begin with
    the same word, never share a run: one of them may keep the other from being reached."""
    if size < 2:
        return switches
    tree, out = Tree(), []
    for s in switches:
        files, word = tree.files(s), s.split("_")[2]
        for g in out:
            if len(g[0]) < size and not g[1] & files and word not in g[2]:
                break
        else:
            g = ([], set(), set())
            out.append(g)
        g[0].append(s)
        g[1].update(files)
        g[2].add(word)
    return ["+".join(g[0]) for g in out]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("check")
    p = sub.add_parser("list")
    p.add_argument("kind", nargs="?", default="optimisation", choices=KINDS)
    p = sub.add_parser("changed")
    p.add_argument("--days", type=int, default=7)
    p.add_argument("--since", metavar="REV")
    p.add_argument("-v", "--verbose", action="store_true", help="say on stderr what is new and where")
    p.add_argument("--size", type=int, default=1)
    p = sub.add_parser("all")
    p.add_argument("--size", type=int, default=1)
    p.add_argument("--part", default="1/1", metavar="K/M")
    a = ap.parse_args()
    if a.cmd == "check":
        return check()
    if a.cmd == "list":
        kinds, order, _ = register()
        lines = [s for s in order if kinds[s] == a.kind]
    elif a.cmd == "changed":
        lines = grouped(changed(a.since or before(a.days), a.verbose), a.size)
    else:
        k, m = (int(x) for x in a.part.partition("/")[::2])
        lines = grouped(optimisations(), a.size)[k - 1::m]
    if lines:
        print("\n".join(lines))
    return 0


if __name__ == "__main__":
    sys.exit(main())
