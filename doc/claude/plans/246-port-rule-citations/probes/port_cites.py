#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The baseline probe of @PLN246: what the port cites, held against the Rust it names.

For every `// port: <file>.rs fn <name>` marker in the port, what the named Rust function
cites (its body and the comment block above it) is compared with what the port function under
the marker cites, one row per kind of citation (KINDS).  A Rust function the port wrote as several functions is
counted once, against the union of what those functions cite.

    python3 doc/claude/plans/246-port-rule-citations/probes/port_cites.py [ROOT] [--list N]
    python3 doc/claude/plans/246-port-rule-citations/probes/port_cites.py [ROOT] --files [--list N]

`--files` is the per-file measure the plan's register is built on: each port file is given
to the Rust file its comments name most, and a Rust file's rule citations (either spelling)
are held against those of all its port files together.

ROOT is a checkout (default: the current directory).  Read-only.  The function bounds are
read from indentation, so a count is exact to a few functions, not to one.
"""
import collections
import os
import re
import sys

PORT = ["selfhost/src", "lib/loft_syntax", "lib/loft_ir", "lib/loft_opt", "lib/loft_bgen",
        "lib/loft_vm", "lib/loft_cgen"]
# Each kind of citation a comment carries, and the pattern that reads one.  A plan tag
# (`@PLN<n>`) and a `LOFT_*` switch name are counted for the census only: the first is often a
# stamp, the second is a surface, and neither is owed by the port.
KINDS = collections.OrderedDict([
    ("rule @FR-", re.compile(r"@FR-([A-Z][A-Za-z0-9-]{1,40})(?![-A-Za-z0-9])")),
    ("rule (Name), unprefixed", re.compile(r"\(((?:[A-Z][A-Za-z]*-)+[A-Za-z0-9-]+)\)")),
    ("decision @C<n>", re.compile(r"@(C\d+)\b")),
    ("feature @F<n> / @I<n>", re.compile(r"@([FI]\d+)\b")),
    ("issue loft#<n>", re.compile(r"\bloft#(\d+)")),
    ("doc X.md", re.compile(r"\b([A-Za-z_/]*[A-Z_]{3,}\.md|formal/\w+\.md)\b")),
    ("guard tests/…", re.compile(r"\b(tests/[\w/.-]+)")),
    ("diagnostic code", re.compile(r"\b([EWA]\d{3,4})\b")),
    ("(census) plan @PLN/@PLAN/@P", re.compile(r"@((?:PLN|PLAN|P)\d+)\b")),
    ("(census) LOFT_ switch", re.compile(r"\b(LOFT_[A-Z0-9_]{3,})")),
])
COMMENT = re.compile(r"//.*")
MARK = re.compile(r"//\s*port:\s*([A-Za-z_0-9/]+\.rs)\s+(?:fn\s+)?([A-Za-z_0-9]+)"
                  r"(?:::([A-Za-z_0-9]+))?")
FN = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+|unsafe\s+)*fn\s+(\w+)")
RS_NAME = re.compile(r"[A-Za-z_0-9/]+\.rs\b")


def body(lines, i):
    """The function starting at lines[i], with the comment block directly above it."""
    indent = len(lines[i]) - len(lines[i].lstrip())
    close = " " * indent + "}"
    j = i
    if not (lines[i].rstrip().endswith("}") and "{" in lines[i]):
        j = i + 1
        while j < len(lines) and not (lines[j].rstrip() == close
                                      or lines[j].startswith(close + " ")):
            j += 1
    k = i - 1
    while k >= 0 and lines[k].strip().startswith(("//", "#[", "#!")):
        k -= 1
    return "\n".join(lines[k + 1:j + 1])


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read().split("\n")


def walk(root, sub, ext):
    for dp, _, names in os.walk(os.path.join(root, sub)):
        if "/tests" in dp:
            continue
        for name in sorted(names):
            if name.endswith(ext):
                yield os.path.join(dp, name)


def rules(text):
    """The rules a file's comments cite, in either spelling."""
    comments = "\n".join(COMMENT.findall(text))
    return (set(KINDS["rule @FR-"].findall(comments))
            | set(KINDS["rule (Name), unprefixed"].findall(comments)))


def by_file(root, show):
    rust = {os.path.relpath(p, root): "\n".join(read(p)) for p in walk(root, "src", ".rs")}
    by_base = collections.defaultdict(list)
    for path in rust:
        by_base[os.path.basename(path)].append(path)
    port, names, unmapped = {}, collections.defaultdict(collections.Counter), []
    for sub in PORT:
        for path in walk(root, sub, ".loft"):
            rel = os.path.relpath(path, root)
            port[rel] = "\n".join(read(path))
            for name in RS_NAME.findall("\n".join(COMMENT.findall(port[rel]))):
                found = [r for r in by_base.get(os.path.basename(name), [])
                         if r.endswith("/" + name) or r == name]
                if len(found) == 1:
                    names[rel][found[0]] += 1
            if not names[rel]:
                unmapped.append(rel)
    answers = collections.defaultdict(list)     # Rust file -> the port files it is the main source of
    for rel, seen in names.items():
        if seen:
            answers[seen.most_common(1)[0][0]].append(rel)
    rows = []
    for rs, files in answers.items():
        want = rules(rust[rs])
        have = set().union(*[rules(port[f]) for f in files])
        rows.append((len(want - have), len(want), rs, sorted(files), sorted(want - have)))
    cited = sum(r[1] for r in rows)
    lacking = sum(r[0] for r in rows)
    print(f"port files\t{len(port)}\tnaming no Rust file that exists: {len(unmapped)}")
    print(f"Rust files\t{len(rust)}\tthe main source of a port file: {len(rows)}")
    print(f"rules cited by those Rust files, per file\t{cited}")
    print(f"found in their port files / not found\t{cited - lacking}\t{lacking}")
    print(f"Rust files whose port files lack nothing\t{sum(1 for r in rows if not r[0])}")
    for n, total, rs, files, gone in sorted(rows, reverse=True)[:show]:
        print(f"  {rs}: {n} of {total} not found in {len(files)} port files")


def main():
    if "--help" in sys.argv or "-h" in sys.argv:
        print(__doc__)
        return
    args = [a for a in sys.argv[1:] if not a.startswith("--") and not a.isdigit()]
    root = args[0] if args else "."
    show = int(sys.argv[sys.argv.index("--list") + 1]) if "--list" in sys.argv else 0
    if "--files" in sys.argv:
        by_file(root, show)
        return

    rust = collections.defaultdict(list)        # basename -> [(relpath, lines, {fn: [line]})]
    total = {k: [collections.Counter(), collections.Counter()] for k in KINDS}

    def count(side, lines):
        comments = "\n".join(COMMENT.findall("\n".join(lines)))
        for kind, pat in KINDS.items():
            total[kind][side].update(pat.findall(comments))

    for path in walk(root, "src", ".rs"):
        lines = read(path)
        index = collections.defaultdict(list)
        for i, line in enumerate(lines):
            m = FN.match(line)
            if m and not line.rstrip().endswith(";"):
                index[m.group(1)].append(i)
        rust[os.path.basename(path)].append((os.path.relpath(path, root), lines, index))
        count(0, lines)

    markers = odd = unresolved = rs_lines = rs_files = 0
    by_rust = {}                                # (rust path, fn) -> [rust text, port text, sites]
    for sub in PORT:
        for path in walk(root, sub, ".loft"):
            lines = read(path)
            rel = os.path.relpath(path, root)
            count(1, lines)
            named = sum(1 for line in lines if RS_NAME.search(line))
            rs_lines += named
            rs_files += 1 if named else 0
            for i, line in enumerate(lines):
                if "// port:" not in line:
                    continue
                markers += 1
                m = MARK.search(line)
                if not m:
                    odd += 1
                    continue
                rs_path, first, second = m.groups()
                name = second or first
                hits = [(c, c[2][name]) for c in rust.get(os.path.basename(rs_path), [])
                        if c[0].endswith(rs_path) and name in c[2]]
                if not hits:
                    unresolved += 1
                    continue
                j = i                           # the port fn: the next `fn`, else the enclosing one
                while j < len(lines) and j < i + 12 and not FN.match(lines[j]):
                    j += 1
                if not (j < len(lines) and FN.match(lines[j])):
                    j = i
                    while j >= 0 and not FN.match(lines[j]):
                        j -= 1
                row = by_rust.setdefault((hits[0][0][0], name), ["", "", []])
                for cand, starts in hits:
                    for s in starts:
                        row[0] += body(cand[1], s) + "\n"
                row[1] += (body(lines, j) if j >= 0 else line) + "\n"
                row[2].append(f"{rel}:{i + 1}")

    print(f"port lines naming a .rs file\t{rs_lines}\tin {rs_files} files")
    print(f"port markers\t{markers}\tunparsed {odd}, naming no Rust fn that exists {unresolved}")
    print(f"Rust functions the markers name\t{len(by_rust)}")
    print()
    print("kind\tsrc sites\tport sites\tsrc distinct\tport distinct"
          "\tmarked fns citing\tport lacks one\tcarried\tmissing")
    worst = []
    for kind, pat in KINDS.items():
        citing = lacking = carried = missing = 0
        for key, (rust_text, port_text, sites) in by_rust.items():
            want = set(pat.findall("\n".join(COMMENT.findall(rust_text))))
            have = set(pat.findall("\n".join(COMMENT.findall(port_text))))
            if kind.startswith("rule"):         # either spelling of a rule answers the other
                for other in ("rule @FR-", "rule (Name), unprefixed"):
                    have |= set(KINDS[other].findall("\n".join(COMMENT.findall(port_text))))
            if not want:
                continue
            citing += 1
            carried += len(want & have)
            missing += len(want - have)
            if want - have:
                lacking += 1
                if kind == "rule @FR-":
                    worst.append((len(want - have), key, sites, sorted(want - have)))
        src, port = total[kind]
        print(f"{kind}\t{sum(src.values())}\t{sum(port.values())}\t{len(src)}\t{len(port)}"
              f"\t{citing}\t{lacking}\t{carried}\t{missing}")
    for n, key, sites, gone in sorted(worst, reverse=True)[:show]:
        print(f"  {key[0]} fn {key[1]} ({len(sites)} port sites, first {sites[0]}): "
              + " ".join(gone))


if __name__ == "__main__":
    main()
