#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The loft-in-loft holdouts as a work order: `doc/claude/plans/91-self-host/holdout-worklist.md`.

Every program in `selfhost/bench/loft_in_loft.fails.tsv` lands under ONE item, and the items
are ordered as the porter works them: wrong answers first (they are silent), then the
refusals one port clears together, the diagnostics the port does not give, the errors it gives
a valid program, and the single-program refusals last.  Each item names where to work: the
port's refusal site for a refusal, the Rust check that writes the expected text for a missing
diagnostic.

A row the list records as a bare exit (`fault exit 1`) says nothing of why; this re-runs those
programs through the self-hosted CLI (`lil_check.py --build-tool cli` builds it) and reads the
first error they print.

  python3 selfhost/bench/holdout_worklist.py            # rewrite the worklist
  python3 selfhost/bench/holdout_worklist.py --check    # exit 1 when it is not current
"""
import argparse
import collections
import concurrent.futures as cf
import os
import pathlib
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
FAILS = os.path.join(HERE, "loft_in_loft.fails.tsv")
ATTIC_FAILS = os.path.join(HERE, "loft_in_loft.attic.fails.tsv")
OUT = os.path.join(ROOT, "doc", "claude", "plans", "91-self-host", "holdout-worklist.md")
ATTIC_OUT = os.path.join(ROOT, "doc", "claude", "plans", "91-self-host", "attic-holdout-worklist.md")
CLI_CANDIDATES = (
    os.path.join(ROOT, "target", "selfhost-tools", "loft-cli", "loft"),
    os.path.join(ROOT, "target", "selfhost-tools", "lil-cli", "loft"),
)

# The refusal topics of refusal-worklist.md: the refusals one port clears together.
TOPICS = [
    ("tuples", r"tuple"),
    ("lambdas and captures", r"lambda|closure|capture"),
    ("generics", r"generic|type with arguments|template|type variable|value struct|bound's method"),
    ("a vector answered from a tail", r"returning a vector|returning a nullable vector|return. with a value of this type|takes the return buffer|vector concatenation"),
    ("a record answered from something other than a literal", r"returning a record from something other than a literal|return. of a record that is not a literal|value block answering a record|record returned from a branch"),
    ("links: `&` and `reference<…>`", r"`&`|reference<|\blink\b"),
    ("`par` workers", r"\bpar\b"),
    ("record literals", r"literal of something other than a declared struct|struct field of this type|field the struct does not declare|record literal written|field value its type converts|omitted field|field default"),
    ("drop hooks", r"drop hook"),
    ("nullable places and locals that change type", r"nullable place|local that changes type|nullable records"),
    ("`if` and match arms", r"`if` arms|arms of different types|an arm of which|a match on this type|vector match"),
    ("keyed collections", r"keyed|hash|index"),
    ("conversions and operators", r"converted to its parameter|operator with no builtin|compound assignment"),
]


def suite_dir():
    sys.path.insert(0, os.path.join(ROOT, "scripts"))
    import suite_pin
    return suite_pin.ensure(quiet=True)


def find_cli():
    for c in CLI_CANDIDATES:
        if os.path.exists(c):
            return c
    return ""


def read_rows(fails_path):
    rows = []
    with open(fails_path, encoding="utf-8") as fh:
        for line in fh:
            if line.strip() and not line.startswith("#"):
                prog, interp, comp = line.rstrip("\n").split("\t")
                rows.append((prog, interp, comp))
    return rows


def path_of(prog, suite):
    return os.path.join(suite, prog[len("loft-suite/"):]) if prog.startswith("loft-suite/") else os.path.join(ROOT, prog)


ANSI = re.compile(r"\x1b\[[0-9;]*m")


def first_error(cli, path):
    """The first line a self-hosted run prints that says why it stopped."""
    try:
        p = subprocess.run([cli, "--tests", path], capture_output=True, text=True, errors="replace",
                           timeout=180, cwd=ROOT)
        out = ANSI.sub("", p.stdout + p.stderr)
    except subprocess.TimeoutExpired:
        return "timeout"
    lines = out.splitlines()
    for pat in (r"^\s*(error|fatal|thread|panicked)|refused|internal|^\s*Error", r"FAIL|fail|wrong|leak"):
        for ln in lines:
            if re.search(pat, ln):
                return ln.strip()
    return ""


def bare_exit(v):
    return re.fullmatch(r"fault exit \d+", v) is not None


def expected_error(path):
    try:
        src = open(path, encoding="utf-8", errors="replace").read()
    except OSError:
        return ""
    m = re.search(r"^\s*//\s*@EXPECT_(?:ERROR|WARNING):\s*(.+)$", src, re.M)
    return m.group(1).strip() if m else ""


def stem(text):
    """The longest fixed fragment of a message: the part no interpolation, name or type moves."""
    frags = re.split(r"`[^`]*`|\{[^}]*\}|: Ty\w*|\bTy\w+|'[^']*'|\b\d+\b", text)
    best = max((f.strip().strip(":,—.() ") for f in frags), key=len, default="")
    return best if len(best) >= 10 else ""


def grep_site(text, dirs, exts):
    """`file:line` of the first source line that spells `text`'s fixed head, or ''."""
    s = stem(text)
    if not s:
        return ""
    try:
        p = subprocess.run(["git", "grep", "-n", "-F", s, "--", *[os.path.join(d, "*" + e) for d in dirs for e in exts]],
                           capture_output=True, text=True, cwd=ROOT)
    except OSError:
        return ""
    for ln in p.stdout.splitlines():
        f, n = ln.split(":", 2)[:2]
        if "/tests/" not in f and not f.endswith("_test.loft"):
            return f"{f}:{n}"
    return ""


PORT_DIRS = ["selfhost/src", "lib"]


def norm(v):
    v = re.sub(r"`[^`]*`", "`X`", v)
    v = re.sub(r"\bTy[A-Za-z]+(<[^>]*>)?", "Ty", v)
    v = re.sub(r"(Ty, )+Ty", "Ty…", v)
    v = re.sub(r"\b\d+\b", "N", v)
    v = re.sub(r"(/[\w.@-]+)+", "PATH", v)
    return v[:110]


def rule_of(prog):
    """The rule a suite cell sits under (`B-Disturb`), or a test directory (`tests/scripts`).
    A program is keyed by its repo-relative POSIX path, whatever the host's separator."""
    p = pathlib.PurePosixPath(prog).parts
    if prog.startswith("loft-suite/rules/") and len(p) > 4:
        return f"{p[2]}/{p[3]}"
    if prog.startswith("loft-suite/attic/") and len(p) > 3:
        return "/".join(p[:3])
    return "/".join(p[:2])


def classify(prog, interp, comp, err, expect):
    """(section, item, detail) for one holdout."""
    half = " (interpreter half only)" if comp == "pass" else (" (compiler half only)" if interp == "agree" else "")
    why = err or interp
    if re.search(r"freed twice|not freed|store\(s\)|stores$", why + " " + interp):
        return 1, rule_of(prog), why + half
    if interp == "agree" or re.search(r"FAIL|assertion|exit -\d|unscoped|unwritten", interp) or re.search(r"assertion failed", err):
        return 2, rule_of(prog), why + half
    if "timeout" in why:
        return 7, "timeout", why + half
    if interp.startswith("refused"):
        r = interp[len("refused "):]
        for name, pat in TOPICS:
            if re.search(pat, r, re.I):
                return 3, name, r + half
        return 6, norm(r), r + half
    if "expected parse error but file parsed cleanly" in err:
        return 4, "the port compiles a program Rust refuses: " + norm(expect or "(no @EXPECT_ERROR text)"), expect + half
    if re.search(r"expected (warning|warnings|errors) (not found|for)", err):
        m = re.search(r"\((expected [^)]*)\)", err)
        return 4, "a diagnostic the port does not give: " + norm(m.group(1) if m else err), (m.group(1) if m else err) + half
    if re.search(r"Unknown (function|variable)|unexpected token|Unexpected|parse errors", err):
        return 5, "the port does not resolve or parse: " + norm(re.sub(r"^.*?(Error|error)(\[[^\]]*\])?:\s*", "", err)), err + half
    if err:
        return 5, "the port refuses a program Rust accepts: " + norm(re.sub(r"^.*?(Error|error)(\[[^\]]*\])?:\s*", "", err)), err + half
    return 6, norm(interp), interp + half


SECTIONS = {
    1: ("Store lifetime", "A store-lifetime defect is fixed in three places (CLAUDE.md § Bug-filing): the port, the store records, and the static checker, which must report it with the cure off."),
    2: ("Wrong answers and crashes", "Silent first: each is a port that answers differently from Rust.  Matrix first, then the Rust routine's port."),
    3: ("Refusal topics", "The refusals one port clears together, largest first.  The site is the port's refusal; the Rust routine it stands in for is the one to port."),
    4: ("Diagnostics the port does not give", "The test expects Rust's error or warning; the site is the Rust check that writes it."),
    5: ("Programs the port refuses or cannot read", "Rust accepts these; the port's check fires where Rust's does not, or it lacks the name or the syntax."),
    6: ("Single-program refusals", "One construct each."),
    7: ("Timeouts", "A whole library suite past the run's bound: profile the self-hosted run first."),
}


def build(jobs, fails_path):
    suite = suite_dir()
    rows = read_rows(fails_path)
    need = [r for r in rows if bare_exit(r[1])]
    errs = {}
    if need:
        cli = find_cli()
        if not cli:
            sys.exit(f"{CLI_CANDIDATES[-1]} is missing: python3 selfhost/bench/lil_check.py --build-tool cli")
        with cf.ThreadPoolExecutor(jobs) as ex:
            for prog, e in zip([r[0] for r in need], ex.map(lambda r: first_error(cli, path_of(r[0], suite)), need)):
                errs[prog] = e
    items = collections.defaultdict(list)
    for prog, interp, comp in rows:
        err = errs.get(prog, "")
        # The text a missing diagnostic should have said: the run names a missing warning, the
        # file's `@EXPECT_ERROR` / `@EXPECT_WARNING` names the rest.
        m = re.search(r"expected warnings? not found: ([^)]*)", err)
        expect = m.group(1).strip() if m else (expected_error(path_of(prog, suite)) if "expected" in err else "")
        sec, item, detail = classify(prog, interp, comp, err, expect)
        items[(sec, item)].append((prog, detail, interp, expect))
    return rows, items


def site_for(sec, prog_row):
    prog, detail, interp, expect = prog_row
    if sec in (3, 6) and interp.startswith("refused"):
        return grep_site(interp[len("refused "):], PORT_DIRS, [".loft"])
    if sec == 4 and expect:
        return grep_site(expect, ["src"], [".rs"])
    return ""


def clip(detail, n=150):
    d = re.sub(r"\s+", " ", detail).replace("|", "\\|")
    d = re.sub(r"(/[^\s`]+)+/", "", d)
    return d[:n]


def render(rows, items, attic=False):
    tsv_rel = "selfhost/bench/loft_in_loft.attic.fails.tsv" if attic else "selfhost/bench/loft_in_loft.fails.tsv"
    title = "# @PLN91 — the loft-in-loft attic holdouts, as a work order" if attic else "# @PLN91 — the loft-in-loft holdouts, as a work order"
    check_cmd = "lil_check.py --attic" if attic else "lil_check.py"
    cap_const = "MAX_LIL_ATTIC_FAILS" if attic else "MAX_LIL_FAILS"
    regen_cmd = "python3 selfhost/bench/holdout_worklist.py --attic" if attic else "python3 selfhost/bench/holdout_worklist.py"
    out = []
    w = out.append
    w("<!-- size-exempt: a generated report, read by item (DOC_QUALITY § Maintainer docs 2) -->")
    w(f"<!-- generated by selfhost/bench/holdout_worklist.py from {tsv_rel} — do not edit; re-run it -->")
    w(title)
    w("")
    w(f"Every program `{check_cmd}` holds ({len(rows)}, the list `tests/doc_hygiene.rs` caps), under the one")
    w("item that clears it.  Work top-down: an item's port admits its programs, and the next full")
    w(f"`{check_cmd} --write` drops them from the list (then lower `{cap_const}` to the count it")
    w(f"prints).  Regenerate this page after it: `{regen_cmd}`.")
    w("")
    w("Before porting an item, check the porter ledger ([porter-ledger.md](porter-ledger.md)) and the")
    w("other agents' branches: two agents on one item is the costliest duplicate.  The topics are")
    w("those of [refusal-worklist.md](refusal-worklist.md), which keeps the Rust routine behind each.")
    w("")
    w("| # | section | items | programs |")
    w("|---|---|---:|---:|")
    for sec, (title, _) in SECTIONS.items():
        its = [k for k in items if k[0] == sec]
        if its:
            w(f"| {sec} | [{title}](#{sec}-{re.sub(r'[^a-z0-9]+', '-', title.lower()).strip('-')}) | {len(its)} | {sum(len(items[k]) for k in its)} |")
    w("")
    for sec, (title, why) in SECTIONS.items():
        its = sorted((k for k in items if k[0] == sec), key=lambda k: (-len(items[k]), k[1]))
        if not its:
            continue
        w(f"## {sec}. {title}")
        w("")
        w(why)
        w("")
        multi = [k for k in its if len(items[k]) > 1 or sec in (1, 2, 3)]
        single = [k for k in its if k not in multi]
        for n, k in enumerate(multi, 1):
            progs = sorted(items[k])
            w(f"**{sec}.{n} {k[1]}** — {len(progs)} program{'s' if len(progs) != 1 else ''}")
            w("")
            if sec == 3:
                # A topic is cut by its refusal text: each text is one port, at its own site.
                subs = collections.defaultdict(list)
                for row in progs:
                    subs[norm(row[2][len("refused "):])].append(row)
                for text, rows_ in sorted(subs.items(), key=lambda t: (-len(t[1]), t[0])):
                    site = site_for(sec, rows_[0])
                    w(f"- {text.replace('|', chr(92) + '|')} ({len(rows_)})" + (f" — `{site}`" if site else ""))
                    for row in rows_:
                        half = " (interpreter half only)" if row[1].endswith("(interpreter half only)") else ""
                        w(f"  - `{row[0]}`{half}")
            else:
                site = site_for(sec, progs[0])
                if site:
                    w(f"Site: `{site}`")
                    w("")
                for prog, detail, _, _ in progs:
                    w(f"- `{prog}` — {clip(detail)}")
            w("")
        if single:
            w(f"**{sec}.{len(multi) + 1} one program each**")
            w("")
            w("| item | program | site |")
            w("|---|---|---|")
            for k in single:
                row = items[k][0]
                site = site_for(sec, row)
                w(f"| {clip(k[1], 120)} | `{row[0]}` | {('`' + site + '`') if site else ''} |")
            w("")
    return "\n".join(out).rstrip() + "\n"


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--attic", action="store_true",
                    help="render doc/claude/plans/91-self-host/attic-holdout-worklist.md from loft_in_loft.attic.fails.tsv")
    ap.add_argument("--check", action="store_true", help="exit 1 when the page is not current")
    ap.add_argument("--jobs", type=int, default=6)
    o = ap.parse_args()
    fails_path = ATTIC_FAILS if o.attic else FAILS
    out_path = ATTIC_OUT if o.attic else OUT
    regen_cmd = "python3 selfhost/bench/holdout_worklist.py --attic" if o.attic else "python3 selfhost/bench/holdout_worklist.py"
    rows, items = build(o.jobs, fails_path)
    text = render(rows, items, attic=o.attic)
    if o.check:
        cur = open(out_path, encoding="utf-8").read() if os.path.exists(out_path) else ""
        if cur != text:
            sys.exit(f"{os.path.relpath(out_path, ROOT)} is not current: {regen_cmd}")
        return 0
    with open(out_path, "w", encoding="utf-8") as fh:
        fh.write(text)
    print(f"{os.path.relpath(out_path, ROOT)}: {len(rows)} programs under {len(items)} items")
    return 0


if __name__ == "__main__":
    sys.exit(main())
