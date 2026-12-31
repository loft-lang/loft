#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""What the loft-in-loft port cites, held against the Rust source it answers for (@PLN246).

Every Rust source file under `src/` is accounted for in `selfhost/citations/`:

- a REGISTER, `selfhost/citations/<path of the Rust file>.tsv`, when port files answer for it;
- else one line in `selfhost/citations/NONE.tsv` saying why it has none.

A register's lines, tab-separated (the first line is the pin):

    uncarried   <n>                       the citations still to judge, pinned exactly
    port        <port file>               a port file that answers for this Rust file
    registered  <citation>  <reason>  [<port file that keeps it>]

`registered` is a citation the Rust file carries that its port files do not, and why: the
port keeps the rule in another file, refuses the shape, or runs the code on the C runtime.
A citation is CARRIED when one of the register's port files cites it too.  The rest are
uncarried: the work plan 246's catch-up judges, one Rust file at a time
(doc/claude/plans/246-port-rule-citations/README.md § What is carried).

`NONE.tsv` lines are `<path>\t<reason>`.  A `.rs` path is a Rust file with no register, its
reason one of `runtime` (the port runs it on the shared C runtime), `host` (tooling the
port does not replace), `names only` (it re-exports what other files hold) or
`not ported: <what is missing, and a call that shows it>` (it gets a register when ported).
A `.loft` path is a port file no Rust file stands behind, its reason free text.

    scripts/port_citations.py check           # every failure below; exit 1 on any
    scripts/port_citations.py table [N]       # the uncarried count per register, largest first
    scripts/port_citations.py file <rust>     # one Rust file's uncarried citations, with hints
    scripts/port_citations.py pin [rust …]    # write the measured counts (a raise needs --raise)
    scripts/port_citations.py rsnames         # the port comment lines still naming a `.rs` file
    scripts/port_citations.py selftest        # each failure planted in a copy of the tree
    scripts/port_citations.py check --against REF   # also: no pin rose since REF, and no `.rs`
                                              # name left a file whose register is not caught up

`check` fails on: a count that differs from its pin; a `registered` line with no reason, or
one whose citation the Rust file no longer carries or a port file now carries; a link to a
port file that is not in the tree; a port file nothing links to and `NONE.tsv` does not list;
a Rust file with neither a register nor a line, or with both; a register or a line for a Rust
file that is gone; a `.rs` reason that is not one of the four, or a `not ported` that does not say
what is missing; a `@PLN<n>` in the port with no
plan file in the repo (R2); an old spelling in the port — `(Rule)`, a bare `#<n>`, a bare
`P<n>` (P2); more port comment lines naming a `.rs` file than `rs_names.pin` holds (P4).
"""
import collections
import functools
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

PORT_DIRS = ["selfhost/src", "lib/loft_syntax", "lib/loft_ir", "lib/loft_opt", "lib/loft_bgen",
             "lib/loft_vm", "lib/loft_cgen"]
REG_DIR = "selfhost/citations"
NONE = REG_DIR + "/NONE.tsv"
RS_PIN = REG_DIR + "/rs_names.pin"      # P4: the port comment lines still naming a `.rs` file
OWED_PIN = REG_DIR + "/owed.pin"        # the register lines whose reason is a gap the port owes
OWED = "the port owes it:"
RS_REASONS = ("runtime", "host", "names only")
NOT_PORTED = "not ported: "

COMMENT = re.compile(r"//.*")
PLAN_TAG = re.compile(r"@PLN(\d+)\b")
# The old spellings the port no longer uses (plan 246 § One spelling per kind, P2): a rule
# in parentheses (counted only when it names a defined rule), a bare issue and a bare
# P-issue.  A bare decision number is `decisions.py`'s check: `C99` is also the C standard.
OLD_ISSUE = re.compile(r"(?<![\w/#&])#(\d{2,5})\b")
OLD_PISSUE = re.compile(r"(?<![@\w-])P(\d{2,4})\b")
# A P-issue is a row of PROBLEMS.md (`| <n> |`, or `| ~~<n>~~ |` once fixed), as the indexer
# reads it: a bare `P<n>` with no row points at nothing and is left, never prefixed.
PROBLEM_ROW = re.compile(r"^\| (?:~~)?(\d+)(?:~~)? \|", re.M)
RS_NAME = re.compile(r"[A-Za-z_0-9/]+\.rs\b")


def names_rs(comment):
    """Does a port comment name a Rust source file?  A path under `tests/` names the guard a
    comment cites, not where the code came from, so it is not counted (plan 246 P4)."""
    return any(not m.startswith("tests/") for m in RS_NAME.findall(comment))
# Each kind of citation, and how one is read and keyed.  A `LOFT_*` switch name is no
# citation (plan 246 § What counts, and what goes) and is not read.
RULE = re.compile(r"@FR-([A-Z][A-Za-z0-9-]{1,40})(?![-A-Za-z0-9])")
RULE_BARE = re.compile(r"\(((?:[A-Z][A-Za-z]*-)+[A-Za-z0-9-]+)\)")
KINDS = [
    ("decision", re.compile(r"@(C\d+)\b"), "@{}"),
    ("feature", re.compile(r"@([FI]\d+)\b"), "@{}"),
    ("issue", re.compile(r"\bloft#(\d+)"), "loft#{}"),
    ("doc", re.compile(r"\b((?:formal/)?[A-Za-z_/]*?[A-Z][A-Z_]{2,}(?:-history)?\.md|formal/\w+\.md)\b"),
     "{}"),
    ("guard", re.compile(r"\b(tests/[\w/.-]*\w)"), "{}"),
    ("diagnostic", re.compile(r"\b([EWA]\d{3,4})\b"), "{}"),
    ("plan", re.compile(r"@((?:PLN|PLAN|P)\d+)\b"), "@{}"),
]


def _defined_rules():
    try:
        import rule_tags
        return frozenset(rule_tags.defined_rules())
    except Exception:                           # the check still runs; bare names then count
        return None                              #   only when they look like a rule


def comments(text):
    return "\n".join(COMMENT.findall(text))


@functools.lru_cache(maxsize=None)
def comment_lines(text):
    """(line number, its comments) of each line that has one.  Kept per text: `selftest` measures
    the tree once for every plant, and each plant changes one file."""
    return tuple((n, comments(line)) for n, line in enumerate(text.split("\n"), 1) if COMMENT.search(line))


def doc_key(name):
    """A doc is keyed by its basename, a formal chapter as `formal/<name>.md`."""
    if "formal/" in name:
        return "formal/" + name.rsplit("formal/", 1)[1]
    return os.path.basename(name)


@functools.lru_cache(maxsize=None)
def citations(text, rules):
    """The citations a source's comments carry, each in its one key form."""
    c = comments(text)
    out = {"@FR-" + r for r in RULE.findall(c)}
    for r in RULE_BARE.findall(c):              # `(B-Scope)` answers `@FR-B-Scope`
        if rules is None or r in rules:
            out.add("@FR-" + r)
    for kind, pat, form in KINDS:
        for m in pat.findall(c):
            out.add(doc_key(m) if kind == "doc" else form.format(m))
    return frozenset(out)


def slashed(path):
    """A repository path as the registers spell it: `/` between parts on every platform."""
    return path.replace(os.sep, "/")


def walk(root, sub, ext, skip_tests):
    for dp, dirs, names in os.walk(os.path.join(root, sub)):
        dirs.sort()
        rel_dp = slashed(dp[len(root):])
        if skip_tests and ("/tests/" in rel_dp + "/"):
            continue
        for name in sorted(names):
            if name.endswith(ext):
                yield slashed(os.path.relpath(os.path.join(dp, name), root))


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read()


class Tree:
    """The sources and registers of one checkout, as text, so a plant can edit a copy."""

    def __init__(self, root):
        self.root = root
        self.rust = {p: read(os.path.join(root, p)) for p in walk(root, "src", ".rs", False)}
        self.port = {}
        for sub in PORT_DIRS:
            for p in walk(root, sub, ".loft", True):
                self.port[p] = read(os.path.join(root, p))
        self.regs = {}                          # rust path -> register text
        base = os.path.join(root, REG_DIR)
        for dp, _, names in os.walk(base):
            for name in names:
                full = os.path.join(dp, name)
                rel = slashed(os.path.relpath(full, base))
                if rel != "NONE.tsv" and rel.endswith(".tsv"):
                    self.regs[rel[:-4]] = read(full)
        none = os.path.join(root, NONE)
        self.none = read(none) if os.path.exists(none) else ""
        rs_pin = os.path.join(root, RS_PIN)
        self.rs_pin = int(read(rs_pin).strip()) if os.path.exists(rs_pin) else None
        owed_pin = os.path.join(root, OWED_PIN)
        self.owed_pin = int(read(owed_pin).strip()) if os.path.exists(owed_pin) else None
        problems = os.path.join(root, "doc/claude/PROBLEMS.md")
        self.pids = set(PROBLEM_ROW.findall(read(problems))) if os.path.exists(problems) else set()


def owed_lines(regs):
    """How many register lines say the port owes the citation: a gap measured and routed, never
    carried yet.  Only falls: a new gap is fixed, not registered (plan 246)."""
    return sum(1 for text in regs.values() for line in text.split("\n")
               if line.startswith("registered\t") and len(line.split("\t")) > 2
               and line.split("\t")[2].startswith(OWED))


@functools.lru_cache(maxsize=None)
def rs_name_lines(text):
    """How many of a port file's lines name a `.rs` file in their comment (plan 246 P4)."""
    return sum(1 for _, c in comment_lines(text) if names_rs(c))


def rs_names_removed_early(tree, result, ref):
    """Port files whose `.rs` names fell since REF while a register they answer for still has
    citations to judge: a marker is how a file is matched to its Rust, so it goes only once the
    file is caught up (plan 246 P4)."""
    changed = subprocess.run(["git", "-C", tree.root, "diff", "--name-only", ref, "--"]
                             + PORT_DIRS, capture_output=True, text=True, check=True).stdout.split()
    out = []
    for p in changed:
        if p not in tree.port:
            continue
        was = subprocess.run(["git", "-C", tree.root, "show", f"{ref}:{p}"],
                             capture_output=True, text=True)
        if was.returncode != 0 or rs_name_lines(was.stdout) <= rs_name_lines(tree.port[p]):
            continue
        open_regs = [rs for rs, r in result.items() if p in r[3] and r[1] > 0]
        if open_regs:
            out.append(f"{p}: a `.rs` name was removed while {open_regs[0]} still has "
                       f"{result[open_regs[0]][1]} citations to judge: catch the register up first")
    return out


def parse_register(text):
    pin, ports, lines, bad = None, [], [], []
    for n, line in enumerate(text.split("\n"), 1):
        if not line.strip():
            continue
        f = line.split("\t")
        if n == 1 and f[0] == "uncarried" and len(f) == 2 and f[1].isdigit():
            pin = int(f[1])
        elif f[0] == "port" and len(f) == 2:
            ports.append(f[1])
        elif f[0] == "registered" and len(f) in (3, 4):
            lines.append((n, f[1], f[2].strip(), f[3] if len(f) == 4 else ""))
        elif f[0] == "registered" and len(f) == 2:
            lines.append((n, f[1], "", ""))
        else:
            bad.append((n, line))
    return pin, ports, lines, bad


def parse_none(text):
    out, bad = {}, []
    for n, line in enumerate(text.split("\n"), 1):
        if not line.strip() or line.startswith("#"):
            continue
        f = line.split("\t")
        if len(f) != 2 or not f[1].strip():
            bad.append((n, line))
        else:
            out[f[0]] = (n, f[1].strip())
    return out, bad


def measure(tree, rules):
    """Per register: (pin, measured uncarried, the uncarried set, problems)."""
    port_cites = {}
    result, problems = {}, []
    for rs, text in sorted(tree.regs.items()):
        pin, ports, lines, bad = parse_register(text)
        reg = f"{REG_DIR}/{rs}.tsv"
        for n, line in bad:
            problems.append(f"{reg}:{n}: not a register line: {line!r}")
        if pin is None:
            problems.append(f"{reg}:1: the first line must be `uncarried\\t<n>`")
        if rs not in tree.rust:
            problems.append(f"{reg}: the Rust file {rs} is gone: delete its register")
            continue
        have = set()
        for p in ports:
            if p not in tree.port:
                problems.append(f"{reg}: links to {p}, which is not a port file in the tree")
                continue
            if p not in port_cites:
                port_cites[p] = citations(tree.port[p], rules)
            have |= port_cites[p]
        want = citations(tree.rust[rs], rules)
        registered = set()
        for n, cite, reason, keeper in lines:
            if not reason:
                problems.append(f"{reg}:{n}: `{cite}` is registered without a reason")
            if cite not in want:
                problems.append(f"{reg}:{n}: `{cite}` is registered, but {rs} no longer cites "
                                "it: delete the line")
            elif cite in have:
                problems.append(f"{reg}:{n}: `{cite}` is registered, but a port file of this "
                                "register cites it now: delete the line")
            if keeper and keeper not in tree.port:
                problems.append(f"{reg}:{n}: links to {keeper}, which is not a port file in "
                                "the tree")
            registered.add(cite)
        left = want - have - registered
        result[rs] = (pin, len(left), left, ports)
        if pin is not None and pin != len(left):
            if len(left) > pin:
                problems.append(f"{reg}: {len(left)} citations neither carried nor registered, "
                                f"pinned at {pin}: carry, delete or register the new ones "
                                f"(`scripts/port_citations.py file {rs}`)")
            else:
                problems.append(f"{reg}: {len(left)} citations left to judge, pinned at {pin}: "
                                f"lower the pin (`scripts/port_citations.py pin {rs}`)")
    for p, text in sorted(tree.port.items()):    # one spelling per kind (P2)
        for n, c in comment_lines(text):
            old = [f"({r})" for r in RULE_BARE.findall(c) if rules is None or r in rules]
            old += [f"#{i}" for i in OLD_ISSUE.findall(c)]
            old += [f"P{i}" for i in OLD_PISSUE.findall(c) if i in tree.pids]
            for o in old:
                problems.append(f"{p}:{n}: `{o}` is an old spelling: the port writes "
                                "`@FR-<Rule>`, `loft#<n>`, `@P<n>` (plan 246 P2)")
    rs_lines = sum(rs_name_lines(text) for text in tree.port.values())
    if tree.rs_pin is None or rs_lines > tree.rs_pin:
        problems.append(f"{RS_PIN}: {rs_lines} port comment lines name a `.rs` file, pinned at "
                        f"{tree.rs_pin}: the port says what its own function does, never which "
                        "Rust file it came from (plan 246 P4); `rsnames` lists them")
    elif rs_lines < tree.rs_pin:
        problems.append(f"{RS_PIN}: {rs_lines} port comment lines name a `.rs` file, pinned at "
                        f"{tree.rs_pin}: lower the pin (`scripts/port_citations.py pin`)")
    owed = owed_lines(tree.regs)
    if tree.owed_pin is None or owed > tree.owed_pin:
        problems.append(f"{OWED_PIN}: {owed} register lines say `{OWED}`, pinned at "
                        f"{tree.owed_pin}: a gap the port answers differently is fixed, not "
                        "registered (plan 246); `grep -rh '" + OWED + "' selfhost/citations` lists them")
    elif owed < tree.owed_pin:
        problems.append(f"{OWED_PIN}: {owed} register lines say `{OWED}`, pinned at "
                        f"{tree.owed_pin}: lower the pin (`scripts/port_citations.py pin`)")
    for p, text in sorted(tree.port.items()):    # R2: a plan tag cites the plan's file
        for n, c in comment_lines(text):
            for num in PLAN_TAG.findall(c):
                if plan_file(num) is None:
                    problems.append(f"{p}:{n}: @PLN{num} has no plan file in the repo: point at "
                                    "what explains the code, or delete the stamp (plan 246 R2)")
    none, bad = parse_none(tree.none)
    for n, line in bad:
        problems.append(f"{NONE}:{n}: not `<path>\\t<reason>`: {line!r}")
    linked = {p for _, _, _, ports in result.values() for p in ports}
    for path, (n, reason) in sorted(none.items()):
        if path.endswith(".rs"):
            if path not in tree.rust:
                problems.append(f"{NONE}:{n}: {path} is gone: delete its line")
            elif path in tree.regs:
                problems.append(f"{NONE}:{n}: {path} has a register too: keep one")
            elif reason not in RS_REASONS and not (reason.startswith(NOT_PORTED)
                                                   and "`" in reason):
                problems.append(f"{NONE}:{n}: {path}: the reason is one of "
                                f"{', '.join(RS_REASONS)}, or `{NOT_PORTED}<what is missing, "
                                f"and the call that shows it, in backticks>`, not {reason!r}")
        elif path.endswith(".loft"):
            if path not in tree.port:
                problems.append(f"{NONE}:{n}: {path} is not a port file in the tree")
            elif path in linked:
                problems.append(f"{NONE}:{n}: {path} is linked from a register: delete its "
                                "line")
        else:
            problems.append(f"{NONE}:{n}: {path} is neither a Rust nor a port file")
    for rs in sorted(tree.rust):
        if rs not in tree.regs and rs not in none:
            problems.append(f"{rs}: no register and no line in {NONE}: a new Rust file is "
                            "given one or the other (plan 246 R3)")
    for p in sorted(tree.port):
        if p not in linked and p not in none:
            problems.append(f"{p}: no register links to this port file and {NONE} does not "
                            "list it")
    return result, problems


def pins_at(ref, root):
    """{rust path: pin} as the registers read at REF."""
    out = subprocess.run(["git", "-C", root, "ls-tree", "-r", "--name-only", ref, REG_DIR + "/"],
                         capture_output=True, text=True, check=True).stdout.split()
    pins = {}
    for path in out:
        if not path.endswith(".tsv") or path == NONE:
            continue
        text = subprocess.run(["git", "-C", root, "show", f"{ref}:{path}"],
                              capture_output=True, text=True, check=True).stdout
        pin = parse_register(text)[0]
        if pin is not None:
            pins[path[len(REG_DIR) + 1:-4]] = pin
    return pins


def write_pin(root, rs, n):
    path = os.path.join(root, REG_DIR, rs + ".tsv")
    lines = read(path).split("\n")
    lines[0] = f"uncarried\t{n}"
    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines))


# --- hints for one Rust file -------------------------------------------------------------

def plan_file(n):
    """The file of plan `n` in the repo — `plans/<n>-<slug>.md`, or a `<n>-<slug>/` directory's
    README (else its first `.md`) — open plans first, then `plans/finished/`; None if none."""
    for sub in ("doc/claude/plans", "doc/claude/plans/finished"):
        base = os.path.join(HERE, "..", sub)
        if not os.path.isdir(base):
            continue
        names = sorted(os.listdir(base), key=lambda x: not x.endswith(".md"))
        for name in names:
            if not re.match(rf"0*{n}-", name):
                continue
            p = os.path.join(base, name)
            if os.path.isfile(p) and name.endswith(".md"):
                return p
            if os.path.isdir(p):
                mds = sorted(f for f in os.listdir(p) if f.endswith(".md"))
                if mds:
                    return os.path.join(p, "README.md" if "README.md" in mds else mds[0])
    return None


def hint(cite, rules):
    if cite.startswith("@FR-"):
        if rules is not None and cite[4:] not in rules:
            return "no such rule in doc/claude/formal/"
        return "a rule"
    m = re.match(r"@PLN(\d+)$", cite)
    if m:
        p = plan_file(m.group(1))
        if not p or not os.path.exists(p):
            return "no plan file in the repo: a stamp (R2)"
        head = read(p)[:1500]
        st = re.search(r"## Status\s+(\S[^\n]*)", head)
        return "plan file " + os.path.relpath(p, os.path.join(HERE, "..")) + \
               (f" — {st.group(1)[:60]}" if st else "")
    if cite.startswith(("@PLAN", "@P")):
        return "an old plan or P-issue tag: respell or a stamp"
    return ""


def show_file(tree, rules, rs):
    result, _ = measure(tree, rules)
    if rs not in result:
        sys.exit(f"{rs}: no register (see {NONE})")
    pin, n, left, ports = result[rs]
    print(f"{rs}: {n} uncarried (pin {pin}); port files: {', '.join(ports) or 'none'}")
    lines = tree.rust[rs].split("\n")
    for cite in sorted(left):
        # The lines whose citations, read as `check` reads them, include this one: a substring
        # test would place `@PLN16` on a line holding only `@PLN164`.
        at = [i + 1 for i, line in enumerate(lines) if cite in citations(line, rules)]
        print(f"  {cite:<28} lines {','.join(map(str, at[:6]))}{' …' if len(at) > 6 else ''}"
              f"  {hint(cite, rules)}")


# --- the plants ----------------------------------------------------------------------------

def selftest(tree, rules):
    """Each failure `check` reports, planted in a copy of the tree: each must be reported."""
    import copy
    base_result, base = measure(tree, rules)
    if base:
        sys.exit("selftest: the tree itself fails `check`; fix that first")
    rs = max(base_result, key=lambda r: len(base_result[r][3]))
    port = base_result[rs][3][0]
    absent = "@FR-Selftest-Absent"          # a plant: no rule of that name exists
    # A register line kept for another reason, re-worded as owed: the owed count rises by one.
    owed_rs, owed_line = next((r, line) for r, text in sorted(tree.regs.items())
                              for line in text.split("\n")
                              if line.startswith("registered\t") and len(line.split("\t")) > 2
                              and not line.split("\t")[2].startswith(OWED))
    cite = owed_line.split("\t")
    owed_planted = "\t".join(cite[:2] + [f"{OWED} planted"] + cite[3:])
    plants = [
        ("a rule citation planted in a Rust file raises its count",
         lambda t: t.rust.__setitem__(rs, t.rust[rs] + "\n// @FR-Selftest-Planted\n")),
        ("a register line with no reason",
         lambda t: t.regs.__setitem__(rs, t.regs[rs] + "\nregistered\t@FR-Selftest-Planted\t\n")),
        ("a register line whose citation the Rust file does not carry",
         lambda t: t.regs.__setitem__(rs, t.regs[rs] + f"\nregistered\t{absent}\tplanted\n")),
        ("a link to a port file that does not exist",
         lambda t: t.regs.__setitem__(rs, t.regs[rs] + "\nport\tselfhost/src/no_such.loft\n")),
        ("a new Rust file with no register and no line",
         lambda t: t.rust.__setitem__("src/selftest_planted.rs", "// a planted file\n")),
        ("a plan tag in the port with no plan file",
         lambda t: t.port.__setitem__(port, t.port[port] + "\n// @" + "PLN" + "99999\n")),
        ("an old spelling of a rule in the port",
         lambda t: t.port.__setitem__(port, t.port[port] + "\n// (B-Copy)\n")),
        ("a `.rs` name written in a port comment",
         lambda t: t.port.__setitem__(port, t.port[port] + "\n// as src/selftest_planted.rs does\n")),
        ("a gap registered as owed",
         lambda t: t.regs.__setitem__(owed_rs, t.regs[owed_rs].replace(
             owed_line, owed_planted, 1))),
        ("a Rust file marked `not ported` without what is missing",
         lambda t: (t.rust.__setitem__("src/selftest_planted.rs", "// planted\n"),
                    setattr(t, "none", t.none + "\nsrc/selftest_planted.rs\tnot ported\n"))),
        ("a port file nothing links to",
         lambda t: t.port.__setitem__("selfhost/src/selftest_planted.loft", "// planted\n")),
    ]
    failed = 0
    for what, plant in plants:
        t = copy.copy(tree)
        t.rust, t.port, t.regs = dict(tree.rust), dict(tree.port), dict(tree.regs)
        plant(t)
        _, problems = measure(t, rules)
        ok = bool(problems)
        failed += 0 if ok else 1
        print(f"{'caught' if ok else 'MISSED'}  {what}" + (f": {problems[0]}" if ok else ""))
    return failed


def main():
    argv = sys.argv[1:]
    root = os.path.abspath(os.path.join(HERE, ".."))
    against = None
    if "--against" in argv:
        i = argv.index("--against")
        against = argv[i + 1]
        del argv[i:i + 2]
    raise_ok = "--raise" in argv
    argv = [a for a in argv if a != "--raise"]
    cmd = argv[0] if argv else "check"
    if cmd in ("-h", "--help"):
        print(__doc__)
        return
    rules = _defined_rules()
    tree = Tree(root)
    if cmd == "check":
        result, problems = measure(tree, rules)
        if against:
            before = pins_at(against, root)
            for rs, (pin, _, _, _) in sorted(result.items()):
                if pin is not None and rs in before and pin > before[rs]:
                    problems.append(f"{REG_DIR}/{rs}.tsv: the pin rose from {before[rs]} to "
                                    f"{pin} since {against}: it only falls")
            problems += rs_names_removed_early(tree, result, against)
        for p in problems:
            print(p)
        total = sum(r[1] for r in result.values())
        if problems:
            print(f"\n{len(problems)} problem(s); `scripts/port_citations.py check` reproduces")
            sys.exit(1)
        if "-q" not in argv:
            print(f"{len(result)} registers, {total} citations left to judge, "
                  f"{tree.rs_pin} port comment lines naming a `.rs` file")
    elif cmd == "table":
        show = int(argv[1]) if len(argv) > 1 else 30
        result, _ = measure(tree, rules)
        rows = sorted(result.items(), key=lambda kv: (-kv[1][1], kv[0]))
        print(f"{len(rows)} registers, {sum(r[1] for _, r in rows)} citations left to judge")
        for rs, (pin, n, _, ports) in rows[:show]:
            print(f"{n:6}  {rs}  ({len(ports)} port files)")
    elif cmd == "file":
        show_file(tree, rules, argv[1])
    elif cmd == "rsnames":
        for p, text in sorted(tree.port.items()):
            for n, line in enumerate(text.split("\n"), 1):
                if names_rs(comments(line)):
                    print(f"{p}:{n}: {line.strip()}")
    elif cmd == "pin":
        result, _ = measure(tree, rules)
        if not argv[1:]:
            n = sum(rs_name_lines(text) for text in tree.port.values())
            if tree.rs_pin is not None and n > tree.rs_pin and not raise_ok:
                sys.exit(f"{RS_PIN}: {n} > pin {tree.rs_pin}: a pin only falls (--raise to override)")
            if n != tree.rs_pin:
                with open(os.path.join(root, RS_PIN), "w", encoding="utf-8") as f:
                    f.write(f"{n}\n")
                print(f"{RS_PIN}: {tree.rs_pin} -> {n}")
            n = owed_lines(tree.regs)
            if tree.owed_pin is not None and n > tree.owed_pin and not raise_ok:
                sys.exit(f"{OWED_PIN}: {n} > pin {tree.owed_pin}: a pin only falls (--raise to override)")
            if n != tree.owed_pin:
                with open(os.path.join(root, OWED_PIN), "w", encoding="utf-8") as f:
                    f.write(f"{n}\n")
                print(f"{OWED_PIN}: {tree.owed_pin} -> {n}")
        which = argv[1:] or sorted(result)
        for rs in which:
            pin, n = result[rs][0], result[rs][1]
            if pin is not None and n > pin and not raise_ok:
                sys.exit(f"{rs}: {n} > pin {pin}: a pin only falls (--raise to override)")
            if pin != n:
                write_pin(root, rs, n)
                print(f"{rs}: {pin} -> {n}")
    elif cmd == "selftest":
        sys.exit(1 if selftest(tree, rules) else 0)
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
