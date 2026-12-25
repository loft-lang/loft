#!/usr/bin/env python3
"""@PLN254 P3 — the ledger of the Rust tests: one row per `tests/*.rs` file, and one per test.

    python3 doc/claude/plans/254-rust-out/probes/test_ledger.py [--suite ../loft-suite]

Writes `test-ledger.tsv` (files) and `test-ledger-tests.tsv` (tests) beside the plan and prints
the totals.  It is a FIRST CLASSING, from the text of each file: what the file does, and which
`.loft` tests name the same rule or issue.  A candidate is a place to look, never a closed row —
a row closes when `make falsify` shows the `.loft` test fails on the defect the Rust test
catches (R9), and that verdict is written into `test-ledger-closed.tsv` by hand, which this
script reads back and never overwrites.

The classes, in the order the pass takes them:
  wrapper    runs named `.loft` files or a directory of them and holds no loft source of its
             own: the `.loft` files are the tests; what remains is that the loft runner runs them
  candidate  holds loft source in the Rust, and a `.loft` test names the same rule or issue
  owed       holds loft source in the Rust, and no `.loft` test names its rule or issue
  output     compares text the compiler prints (emitted C, a dump, a census, a diagnostic
             listing): its equivalent is the same output of the loft toolchain (waits on P2)
  script     runs a script or reads the tree (docs, the index, workflows): goes with the
             ledger of scripts (R6)
  host       tests a host tool (language server, debug adapter, REPL, registry, installer,
             Android): moves with that tool's port (P4)
  leaves     tests a Rust type or function directly: nothing to make
"""
import argparse
import collections
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PLAN = os.path.dirname(HERE)
ROOT = os.path.abspath(os.path.join(PLAN, "..", "..", "..", ".."))

RULE = re.compile(r"@FR-[A-Za-z0-9]+(?:-[A-Za-z0-9]+)*")
ISSUE = re.compile(r"(?<![\w&/])#(\d{3,5})\b|@P(\d{2,5})\b|\bissue[ _-]?(\d{3,5})\b", re.I)
TEST = re.compile(r"#\[test\]")
LOFT_PATH = re.compile(r'"((?:tests|lib|default|bench|selfhost|doc|tools)/[^"\s]*\.loft)"')
LOFT_DIR = re.compile(r'"(tests/(?:scripts|docs|reference|comparisons|suite|lib)[^"\s]*|lib/[a-z_0-9]+/tests)/?"')
# Loft source held in the Rust: the harness macros, or a literal with a loft function in it.
INLINE = re.compile(r"\b(?:code!|expr!|cross_mode!|run_cross_mode\w*|testing_code|testing_expr)\s*\("
                    r"|\bfn (?:main|test)\s*\(\s*\)\s*\{[^\n]*\\n"
                    r'|r#*"[^"]*?\bfn \w+\s*\([^)]*\)[^"]*?\{', re.S)
# Loft source anywhere in the file's literals: a Rust test has no `fn main()` of its own, and
# these type spellings are loft's.
LOFTY = re.compile(r"\bfn main\s*\(\s*\)|\bpub fn test\s*\(\)|-> (?:integer|text|boolean|float)\b"
                   r"|: (?:integer|text|boolean)\b|\bvector<\w+>")
PINS = re.compile(r"\bPINNED\b|\bpins?\b|\bEMISSION\b|\bemission\b|the IR of|\bemitted\b|\bbytecode\b|\bopcodes?\b"
                  r"|\bintrospect\b|\bdump\b")
HOST = re.compile(r"^(?:lsp|dap|repl|registry|mock_registry|install|android|gendoc|playground|keygen|doc_gen|api)(?:_|\.)")
OUTPUT = re.compile(r"\bintrospect\b|--emit-c|--native-emit|native_emit|LOFT_LOG|tests/dumps|--dump|LOFT_TRACE_\w+|LOFT_VAR_TABLE"
                    r"|\.golden|goldens?/|insta::|expected\.txt|--introspect|LOFT_\w*CENSUS|_census")
SCRIPT = re.compile(r'Command::new\(\s*"(?:python3?|bash|sh|make|git)"|"scripts/[\w./-]+"|scripts/[\w-]+\.(?:py|sh)')
TREE = re.compile(r'"(?:doc/|index/|\.github/|CHANGELOG|Makefile|CLAUDE\.md|README)')
SUITE_WALK = re.compile(r"suite_programs\(|suite_dir\(|LOFT_SUITE_DIR")
RUST_API = re.compile(r"\buse loft::|\bloft::(?!platform::process)\w+::")
RUNS_BINARY = re.compile(r"CARGO_BIN_EXE_loft|harness_command|target/(?:release|debug)/loft")


def refs(text):
    rules = set(RULE.findall(text))
    issues = set()
    for m in ISSUE.finditer(text):
        issues.add("#" + next(g for g in m.groups() if g))
    return rules, issues


def loft_tests(suite):
    """Every `.loft` test, with the rules and issues it names (header and body)."""
    roots = [os.path.join(ROOT, "tests"), os.path.join(ROOT, "lib")]
    if suite and os.path.isdir(suite):
        roots.append(suite)
    by_ref = collections.defaultdict(list)
    n = 0
    for root in roots:
        for d, dirs, files in os.walk(root):
            dirs[:] = [x for x in dirs if x not in (".git", ".loft", "native-auto", "target", "dumps")]
            in_lib = root.endswith("/lib")
            if in_lib and "/tests" not in d + "/":
                continue
            for f in files:
                if not f.endswith(".loft"):
                    continue
                p = os.path.join(d, f)
                try:
                    text = open(p, encoding="utf-8", errors="replace").read()
                except OSError:
                    continue
                n += 1
                rel = os.path.relpath(p, ROOT) if not p.startswith(str(suite)) else \
                    "loft-suite/" + os.path.relpath(p, suite)
                # The number a suite cell's name starts with is the issue it was written for.
                lead = re.match(r"(\d{3,5})-", f)
                rules, issues = refs(text)
                if lead:
                    issues.add("#" + lead.group(1))
                for r in rules | issues:
                    by_ref[r].append(rel)
    return by_ref, n


def split_tests(text):
    """(name, text of the test with its doc comment) for every #[test] of a file."""
    out = []
    marks = [m.start() for m in TEST.finditer(text)]
    for i, at in enumerate(marks):
        end = marks[i + 1] if i + 1 < len(marks) else len(text)
        # The doc comment above the attribute belongs to the test.
        head = text.rfind("\n\n", 0, at)
        body = text[max(head, marks[i - 1] if i else 0):end]
        m = re.search(r"\bfn\s+(\w+)", text[at:end])
        out.append((m.group(1) if m else "?", body))
    return out


def klass(name, text, candidates):
    if HOST.match(name):
        return "host"
    # What the file says of itself: a pin on what the compiler emits is an output test, whatever
    # cells it reads the emission of.
    header = "\n".join(l for l in text.split("\n")[:40] if l.startswith("//!"))
    if PINS.search(header):
        return "output"
    n_lofty, n_tree = len(LOFTY.findall(text)), len(TREE.findall(text))
    if n_tree >= 5 and n_tree > n_lofty:
        return "script"
    inline = bool(INLINE.search(text)) or n_lofty >= 2
    paths = LOFT_PATH.findall(text)
    dirs = LOFT_DIR.findall(text)
    walks = bool(SUITE_WALK.search(text))
    output = len(OUTPUT.findall(text))
    script = bool(SCRIPT.search(text))
    tree = bool(TREE.search(text))
    api = bool(RUST_API.search(text))
    runs = bool(RUNS_BINARY.search(text))
    if inline:
        if output >= 3 and not candidates:
            return "output"
        return "candidate" if candidates else "owed"
    if (paths or dirs or walks) and output >= 3:
        return "output"
    if paths or dirs or walks:
        return "wrapper"
    if script or (tree and not api):
        return "script"
    if output and runs:
        return "output"
    if api:
        return "leaves"
    if runs:
        return "owed"
    return "script" if tree else "leaves"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--suite", default=os.environ.get("LOFT_SUITE_DIR", os.path.join(ROOT, "..", "loft-suite")))
    a = ap.parse_args()
    suite = os.path.abspath(a.suite)
    by_ref, n_loft = loft_tests(suite)
    if not os.path.isdir(suite):
        print(f"test_ledger: no suite checkout at {suite}: candidates are from this tree only", file=sys.stderr)

    closed = {}
    closed_path = os.path.join(PLAN, "test-ledger-closed.tsv")
    if os.path.exists(closed_path):
        for line in open(closed_path):
            parts = line.rstrip("\n").split("\t")
            if len(parts) >= 3 and not line.startswith("#"):
                closed[(parts[0], parts[1])] = parts[2]

    def candidates(text):
        rules, issues = refs(text)
        found = collections.Counter()
        for r in rules | issues:
            for p in by_ref.get(r, ()):
                found[p] += 1
        return rules, issues, [p for p, _ in found.most_common()]

    files = sorted(f for f in os.listdir(os.path.join(ROOT, "tests")) if f.endswith(".rs"))
    frows, trows = [], []
    totals = collections.Counter()
    tests_of = collections.Counter()
    for f in files:
        text = open(os.path.join(ROOT, "tests", f), encoding="utf-8", errors="replace").read()
        rules, issues, cands = candidates(text)
        k = klass(f, text, cands)
        tests = split_tests(text)
        named = sorted(set(LOFT_PATH.findall(text)) | set(LOFT_DIR.findall(text)))
        equivalent = named if k == "wrapper" else cands
        status = closed.get((f, "*"), "open")
        frows.append((f, k, len(tests), text.count("\n"), " ".join(sorted(rules)) or "—",
                      " ".join(sorted(issues, key=lambda x: int(x[1:]))[:12]) or "—",
                      len(equivalent), " ".join(equivalent[:3]) or "—", status))
        totals[k] += 1
        tests_of[k] += len(tests)
        for name, body in tests:
            trules, tissues, tc = candidates(body)
            if k in ("candidate", "owed"):
                tk = "candidate" if tc else "owed"
            else:
                tk = k
            trows.append((f, name, tk, " ".join(sorted(trules)) or "—",
                          " ".join(sorted(tissues, key=lambda x: int(x[1:]))[:6]) or "—",
                          len(tc), tc[0] if tc else "—", closed.get((f, name), status)))

    with open(os.path.join(PLAN, "test-ledger.tsv"), "w") as out:
        out.write("file\tclass\ttests\tlines\trules\tissues\tequivalents\tfirst\tstatus\n")
        for r in frows:
            out.write("\t".join(str(x) for x in r) + "\n")
    with open(os.path.join(PLAN, "test-ledger-tests.tsv"), "w") as out:
        out.write("file\ttest\tclass\trules\tissues\tequivalents\tfirst\tstatus\n")
        for r in trows:
            out.write("\t".join(str(x) for x in r) + "\n")

    print(f"{len(files)} files, {len(trows)} tests; {n_loft} .loft tests read for candidates")
    for k in ("wrapper", "candidate", "owed", "output", "script", "host", "leaves"):
        per_test = sum(1 for r in trows if r[2] == k)
        print(f"  {k:10} {totals[k]:4} files  {tests_of[k]:5} tests in them  ({per_test} tests classed {k})")
    judged = collections.Counter(r[7].split(":")[0] for r in trows if r[7] != "open")
    print("  judged     " + (", ".join(f"{n} {k}" for k, n in judged.most_common()) or "none")
          + f"; {sum(1 for r in trows if r[7] == 'open')} open")


if __name__ == "__main__":
    main()
