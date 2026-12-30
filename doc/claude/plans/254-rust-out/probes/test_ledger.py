#!/usr/bin/env python3
"""@PLN254 P3 — the ledger of the Rust tests: one row per `tests/*.rs` file, and one per test.

    python3 doc/claude/plans/254-rust-out/probes/test_ledger.py [--suite ../loft-suite]

Writes `test-ledger.tsv` (files) and `test-ledger-tests.tsv` (tests) beside the plan and prints
the totals.  It is a FIRST CLASSING, from the text of each file: what the file does, and which
`.loft` tests name the same rule or issue.  A candidate is a place to look, never a closed row —
a row closes when `make falsify` shows the `.loft` test fails on the defect the Rust test
catches (R9), and that verdict is written into `test-ledger-closed.tsv` by hand, which this
script reads back and never overwrites.

A FILE's class is its majority.  A TEST is classed again from its own body and the helpers it
calls (`test_kind`): language (a loft program and the answer or refusal it must give), wrapper,
output, host, script, leaves.  Against 106 tests judged by hand the per-test class agrees for 77,
and for 84 on the split that sizes the work (needs a `.loft` equivalent / reads tool output /
host or leaves); the file's class agrees for 43.  It is a sizing, not a verdict.

The classes of a file, in the order the pass takes them:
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
# The attribute itself, and no mention of it in a comment or a text.
TEST = re.compile(r"^[ \t]*#\[test\](?=\s*$)", re.M)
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
        if m:
            out.append((m.group(1), body))
        else:
            # `fn $name`: the tests a macro of the file makes, as one row under its name.
            macro = re.findall(r"macro_rules!\s*(\w+)", text[:at])
            out.append((macro[-1] + "!" if macro else "?", body))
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


# ---- the class of ONE test -------------------------------------------------------------------
# A file's class is its majority; the tests in it differ.  A test is classed from its own body
# and the bodies of the file's helpers it calls, comments left out.
TOP = re.compile(r"^(?:pub(?:\([a-z]+\))? )?fn (\w+)|^#\[test\]|^macro_rules! (\w+)", re.M)
CALL = re.compile(r"\b([a-z_][a-z_0-9]*)!?\s*\(")
COMMENT = re.compile(r"^\s*//.*$", re.M)
T_INLINE = re.compile(r"\b(?:code!|expr!|cross_mode!|run_cross_mode\w*|testing_code|testing_expr)\s*\(")
T_RUNS = re.compile(r"harness_command|Command::new|CARGO_BIN_EXE_loft|loft_bin\b")
T_OUTPUT = re.compile(r"--emit-c|--native-emit|native_emit|tests/dumps|--dump|--introspect|\bintrospect\b"
                      r"|LOFT_(?:LOG|VAR_TABLE|TRACE_\w+|\w*DUMP|\w*CENSUS|\w*TRACE|REASONS?\w*|PER_FILE|C_UNITS|WRITE_HEADERS)\b"
                      r"|\.golden|goldens?/|expected\.txt|_census|n___\w+"
                      r"|read_to_string\([^)]*\.c\b|\"[\w./-]+\.c\"")
T_HOST = re.compile(r"bind_port|pick_free_port|TcpListener|TcpStream|--html|chrom|browser|cdylib|\.so\"|registry|\"install\""
                    r"|mtime|\"--(?:check|format|sandbox|profile|version|help)\b"
                    r"|\"(?:doc|debug|repl|new|init|publish)\"|catch_unwind|\.loft/|loft\.toml|loft\.lock|decode_rgba|compare_rgba")
T_HOST_NAME = re.compile(r"harness|(?:^|_)cli(?:_|$)|runner|command_line|exit_code")
T_SOURCE = re.compile(r"read_dir|\"src/|\"src\"|\"scripts/|\"doc/|\"\.github|\"Makefile|\"index/")
T_API = re.compile(r"\bloft::(?!platform::process)\w+|\bparse_str\(|\bbyte_code\(|\bState::|\bStores::|\bDbRef\b|\bexecute_argv\(")
T_LOFT_FILE = re.compile(r"\.loft\b|tests/(?:scripts|docs|reference|comparisons|suite|lib)\b|suite_programs\(|suite_dir\(")


def helpers(text):
    """name -> body, for every top-level fn or macro of a file that is not a test."""
    marks = [(m.start(), m.group(1) or m.group(2)) for m in TOP.finditer(text)]
    out = {}
    for i, (at, name) in enumerate(marks):
        if name:
            out[name] = text[at:marks[i + 1][0] if i + 1 < len(marks) else len(text)]
    return out


def reach(body, helps, depth=3):
    """The test's code with the code of the file's helpers it calls, comments out."""
    seen, code, frontier = set(), COMMENT.sub("", body), COMMENT.sub("", body)
    for _ in range(depth):
        nxt = ""
        for name in set(CALL.findall(frontier)):
            if name in helps and name not in seen:
                seen.add(name)
                nxt += COMMENT.sub("", helps[name])
        if not nxt:
            break
        code += nxt
        frontier = nxt
    return code


def test_kind(name, fk, body, text, helps=None, tname=""):
    """The class of one test: language (a loft program and its answer), wrapper, output, host,
    script or leaves.  `fk` is the class of its file, which decides only a tie."""
    if fk == "host":
        return "host"
    code = reach(body, helps if helps is not None else helpers(text))
    inline = bool(T_INLINE.search(code)) or len(LOFTY.findall(code)) >= 2
    runs = bool(T_RUNS.search(code))
    if not inline and not runs:
        if T_API.search(code):
            return "leaves"
        if T_SOURCE.search(code):
            return "script" if fk == "script" else "leaves"
        return "host" if fk not in ("script", "leaves", "output") else fk
    if T_OUTPUT.search(code):
        return "output"
    if T_HOST_NAME.search(tname) or len(T_HOST.findall(code)) >= 2:
        return "host"
    if inline:
        return "language"
    if T_LOFT_FILE.search(code):
        return "wrapper"
    return fk if fk in ("script", "output", "leaves") else "language"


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
        for line in open(closed_path, encoding="utf-8"):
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

    # A test binary keeps its tests in a folder too (`tests/issues.rs` has fifteen files of them): a file there
    # is a row when it holds a test, and `mod.rs` helpers are not.
    files = sorted(f for f in os.listdir(os.path.join(ROOT, "tests")) if f.endswith(".rs"))
    for folder, _, names in sorted(os.walk(os.path.join(ROOT, "tests"))):
        inside = os.path.relpath(folder, os.path.join(ROOT, "tests")).replace(os.sep, "/")
        if inside == "." or inside.startswith("fixtures"):
            continue
        for f in sorted(names):
            if f.endswith(".rs") and split_tests(open(os.path.join(folder, f), encoding="utf-8", errors="replace").read()):
                files.append(f"{inside}/{f}")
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
        helps = helpers(text)
        for name, body in tests:
            trules, tissues, tc = candidates(body)
            tk = test_kind(f, k, body, text, helps, name)
            trows.append((f, name, tk, " ".join(sorted(trules)) or "—",
                          " ".join(sorted(tissues, key=lambda x: int(x[1:]))[:6]) or "—",
                          len(tc), tc[0] if tc else "—", closed.get((f, name), status)))

    with open(os.path.join(PLAN, "test-ledger.tsv"), "w", encoding="utf-8") as out:
        out.write("file\tclass\ttests\tlines\trules\tissues\tequivalents\tfirst\tstatus\n")
        for r in frows:
            out.write("\t".join(str(x) for x in r) + "\n")
    with open(os.path.join(PLAN, "test-ledger-tests.tsv"), "w", encoding="utf-8") as out:
        out.write("file\ttest\tclass\trules\tissues\tequivalents\tfirst\tstatus\n")
        for r in trows:
            out.write("\t".join(str(x) for x in r) + "\n")

    print(f"{len(files)} files, {len(trows)} tests; {n_loft} .loft tests read for candidates")
    print("  files, by the class of the file:")
    for k in ("wrapper", "candidate", "owed", "output", "script", "host", "leaves"):
        print(f"    {k:10} {totals[k]:4} files  {tests_of[k]:5} tests in them")
    print("  tests, each by its own body:")
    for k in ("language", "wrapper", "output", "host", "script", "leaves"):
        n = sum(1 for r in trows if r[2] == k)
        with_c = sum(1 for r in trows if r[2] == k and r[5])
        print(f"    {k:10} {n:5} tests" + (f"  ({with_c} with a .loft test naming their rule or issue)" if k == "language" else ""))
    judged = collections.Counter(r[7].split(":")[0] for r in trows if r[7] != "open")
    print("  judged     " + (", ".join(f"{n} {k}" for k, n in judged.most_common()) or "none")
          + f"; {sum(1 for r in trows if r[7] == 'open')} open")


if __name__ == "__main__":
    main()
