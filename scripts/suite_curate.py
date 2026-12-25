#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Work through every formal rule's suite cells, one rule at a time, towards a small set that
still covers the rule totally — and record which rules are done.

    scripts/suite_curate.py status            # how far: rules done, per state and chapter, and the
                                              # rules that GREW since their pass (more citing files)
    scripts/suite_curate.py next [N]          # the next N rules: `todo` in the fixed order, then the
                                              # grown ones, most grown first (default 3)
    scripts/suite_curate.py week [<rule>]     # the pick of the week: the most grown rules, a large one
                                              # by part, each with its `dups` and its `plan`
    scripts/suite_curate.py plan <rule>       # one rule's evidence and the proposed core
    scripts/suite_curate.py related <rule> <regex>   # every test home's programs matching the rule's
                                              # construct, and the code sites that enforce it
    scripts/suite_curate.py merge <target> <intro> <cell>…   # one clause's cells into one, every
                                              # case and receipt kept (gate E verdicts must agree)
    scripts/suite_curate.py verify <cell>…       # interpreter + C, leak-checked and strict + poison
    scripts/suite_curate.py vacuity <cell>…      # break one expectation per test: exactly it fails?
    scripts/suite_curate.py switches <cell>…     # which LOFT_NO_* cure switches move each cell
    scripts/suite_curate.py land <rule> <chapter/dir> <new> <msg-file|text> <old>…  # retire merged
                                              # cells: checks (a lost feature, assertion, receipt or
                                              # switch is named), repoints every reference, suite
                                              # commit, gate E rows, pin
    scripts/suite_curate.py done <rule> [note]   # record the rule as curated (after the commit)
    scripts/suite_curate.py done <rule> --part <part> <note>   # one part of a large rule was read
    scripts/suite_curate.py done <rule> --structural <why>   # a rule no program can observe
    scripts/suite_curate.py init              # (re)write the ledger's rows for every defined rule
    scripts/suite_curate.py uncited [--list] [--check | --write-baseline]   # the test programs that
                                              # cite no rule, per home; --check fails when a home has
                                              # more than index/uncited_tests.baseline records
    scripts/suite_curate.py attribute [--home H] [--tsv]   # for each program that cites no rule and
                                              # has no verdict yet, the rules the rule-citing programs
                                              # it most resembles test, and the rules its defect's
                                              # fix cites: the leads for reading it
    scripts/suite_curate.py verdict <program> link <Rule>… | new-rule <Name> | attic  <why>
                                              # record what reading it found (index/attribution.tsv)
    scripts/suite_curate.py verdicts          # how far the evaluation is, per home and verdict
    scripts/suite_curate.py dups [<rule>] [--min F] [--all]   # programs whose code is mostly inside
                                              # ANOTHER test program (a duplicate to fold or retire),
                                              # with whether that one passes gate E; <rule>: its cells
                                              # only; --all: also the pairs that are apart on purpose

THE LEDGER is `index/suite_curation.tsv`: one row per defined rule (`rule_tags.py list`, all of
them — not only the cited ones), with its state, the cell count when it was done, and a note.
States: `todo`; `curated` (the rule's cells are its core, each one needed); `needs-cell` (no cell
names the rule: it goes to the rule-led walk's queue, `rule_tags.py worklist`); `structural` (a
rule about how the compiler is organised — one routine, what a kind declares, how a reach is
chosen — that no program can observe: no cell can guard it, and the note says why and what
exercises its answers instead).

WHAT "COVERS THE RULE TOTALLY" MEANS HERE — the features a rule's cells reach today, which the
core must keep, every one:
  * each composition-axis value the cells reach, over the axes the rule's chapter quantifies
    over (`rule_axes.tsv`, measured by `matrix_axes.census`, as `rule_depth.py` reads them);
  * each defect a cell names (its file name's issue number, a `loft#N` in its header): a past
    defect stays guarded by some cell.
`plan` picks the core greedily — the cell adding the most features not yet held, ties to the
shorter file — and lists every other cell with the route that would retire it:
  * `patch` — the cell has a `@falsified-by` patch receipt: re-score the core against that patch
    (`scripts/falsify.sh <core cell> --patch <patch>`); a core cell that reads `falsified`
    proves the defect is still caught, and the cell may go;
  * `fold`  — no patch receipt: its cases are not proven covered, so they MOVE into a core cell
    (its `test_*` functions), never vanish;
  * `unit`  — a Rust test: the home for what loft cannot observe (a heap layout, an image's
    bytes); its features are not measured, so it is weighed by reading it and by breaking the
    cure it guards (a mutation run) — never folded into a cell;
  * `keep`  — it reaches a feature no core cell does (then it IS core; listed for completeness).
A rule is `done` only after the suite passes on both backends with the curated cells and every
`patch` route was re-scored; the note says what was retired or folded.

THE ORDER is fixed — chapter, then rule, alphabetically — so a pass over the 642 rules is
complete by construction and its position is one row.  A rule with one cell or none is quick
(confirm, or mark `needs-cell`); the effort sits in the ~60 rules with eight cells or more.

CURATION IS CONTINUOUS, NOT ONE PASS.  A defect adds a cell, so a curated rule grows again; a rule
whose citing files outnumber the count `done` recorded is back in the queue (`status` lists them,
`next` takes them after the `todo` rules, most grown first), and `done` re-records it.

EVERY WEEK at least WEEK_PASSES grown rules are taken through a pass (`week` picks them;
`scripts/weekly.py`, row `suite-overlap`, says when a week went by without).  A rule with more than
PART_CELLS cells to read goes in parts, each a week's pass of its own: a part is the cells in which
the rule meets one other rule (`B-Copy with O-Witness`), as far as they were not read before.
`index/suite_curation_parts.tsv` holds which cells each part read, so a cell is read once, and only
what is new comes back.  `done <rule>` closes the rule when no part is left.

NO TEST RUNS WITHOUT A LINK TO A RULE (owner).  `uncited` counts the test programs that cite no
`@FR-` rule — `tests/scripts`, `tests/docs`, `selfhost/front/cells` — against a baseline that may
only go down, to zero.  A program whose rule cannot be found moves to the suite's attic, which
runs nightly as a report and never gates, and leaves it only when a rule claims it.
Nothing moves before it is READ (owner): a program may describe a rule whose link was missed,
or one no formal chapter states yet.  Each reading is recorded with `verdict` in
`index/attribution.tsv` — `link <Rule>…` (it tests that rule: name it in the header),
`new-rule <Name>` (it describes behaviour no rule states: write the rule, then link), or
`attic` (read, and no rule describes it: it moves) — and only an `attic` verdict moves a
program.  `attribute` gives the leads for the programs not yet read: the rules the rule-citing
programs it most resembles test, and for a defect's regression (`<issue>-…`) the rules its fix
commit cites.  `dups` is the evidence for a fold: a program whose code (5-token windows, comments off)
sits mostly inside another one.  It leaves out what stands apart on purpose (`apart`): a file that
others `use` and that tests nothing, a program run with other switches, limits or arguments, one
that expects a refusal, and a pair whose subject is the order of its declarations.

COMBINING PROGRAMS LOSES NOTHING, and `land` proves it before it commits: the new cell is run as the
old ones were; it holds every assertion, expectation and receipt of them; and with each switch an
old `@catches` names it still fails.  An assertion that a more general case replaces is named in the
commit message, on a line `Replaced: <the assertion as land prints it> — <the case that covers it>`.
"""
import collections
import datetime
import importlib.machinery
import importlib.util
import os
import re
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
import matrix_axes  # noqa: E402
import rule_depth  # noqa: E402
import rule_tags  # noqa: E402

PARTS = os.path.join(ROOT, "index", "suite_curation_parts.tsv")
PARTS_HEAD = ("# The parts of large rules that were read (scripts/suite_curate.py done <rule> --part).\n"
              "# rule\tdate\tpart\tnote\tcells\n")
WEEK_PASSES, PART_CELLS = 3, 25
LEDGER = os.path.join(ROOT, "index", "suite_curation.tsv")
HEADER = "# rule\tchapter\tstate\tcells\tdate\tnote\n"
ISSUE_STEM = re.compile(r"^(\d{3,4})-")
ISSUE = re.compile(r"loft#(\d+)")
PATCH = re.compile(r"@falsified-by:\s*tests/falsified/(\S+\.patch)")


def defined():
    """Every defined rule and its chapter, `rule_tags.py list`'s set."""
    return {t: rule_depth.chapter_of(files) for t, files in rule_tags.defined_rules().items()}


def read_ledger():
    rows = {}
    if os.path.exists(LEDGER):
        for line in open(LEDGER, encoding="utf-8"):
            if line.startswith("#") or not line.strip():
                continue
            f = line.rstrip("\n").split("\t")
            f += [""] * (6 - len(f))
            rows[f[0]] = f
    return rows


def write_ledger(rows):
    with open(LEDGER, "w", encoding="utf-8") as out:
        out.write("# The suite-curation pass over every formal rule (scripts/suite_curate.py; "
                  "TESTING.md § Curating the suite).\n")
        out.write(HEADER)
        for key in order(rows):
            out.write("\t".join(rows[key]) + "\n")


def order(rows):
    return sorted(rows, key=lambda t: (rows[t][1], t))


_GUARD = None


def guard():
    """`rule_tags.guard_citations()`, read once per run: it walks every test home, and `next`,
    `status` and `uncited` ask it for every rule."""
    global _GUARD
    if _GUARD is None:
        _GUARD = rule_tags.guard_citations()
    return _GUARD


def cells_of(tag):
    """The cells (and other guard files) that cite `@FR-<tag>`."""
    return sorted({f for f, _ in guard().get(tag, [])})


def grown(rows):
    """[(added, rule, then, now)] for every worked-through rule with more citing files than `done`
    recorded, most grown first: the re-curation queue."""
    out = []
    for t, r in rows.items():
        if r[2] in ("curated", "needs-cell") and r[3].isdigit():
            now = len(cells_of(t))
            if now > int(r[3]):
                out.append((now - int(r[3]), t, int(r[3]), now))
    return sorted(out, key=lambda g: (-g[0], g[1]))


def read_parts():
    """[(rule, date, part, note, {cell})] of `index/suite_curation_parts.tsv`."""
    out = []
    if os.path.exists(PARTS):
        for line in rule_depth.read(PARTS).splitlines():
            if not line.startswith("#") and line.strip():
                rule, date, part, note, cells = line.rstrip("\n").split("\t")
                out.append((rule, date, part, note, set(cells.split(" "))))
    return out


def parts_of(tag):
    """{the rule it meets: [cell]} for the cells of `tag` that no part has read yet.  A cell under
    another rule meets that one; a cell of the rule's own, or outside the suite, the one of the
    rules it cites that most of the cells here cite too; one that cites no other stands `alone`."""
    read = set().union(*(cells for rule, _, _, _, cells in read_parts() if rule == tag), set())
    cells = [c for c in cells_of(tag) if rel(c) not in read]
    cites = collections.defaultdict(set)
    known = set(defined())
    for rule, where in guard().items():
        if rule in known and rule != tag:
            for f, _ in where:
                cites[f].add(rule)
    common = collections.Counter(r for c in cells for r in cites[c])
    out = collections.defaultdict(list)
    for c in cells:
        home = rel(c).split("/")
        if home[0] == "suite:rules" and len(home) > 3 and home[2] != tag:
            out[home[2]].append(c)
        else:
            out[min(cites[c], key=lambda r: (-common[r], r), default="alone")].append(c)
    return dict(out)


def features(path, axes):
    """What one cell contributes to its rule's coverage: axis values and defects named."""
    full = rule_depth.abs_path(path)
    text = rule_depth.read(full)
    out = set()
    if path.endswith(rule_depth.LOFT_CELL):
        try:
            census = matrix_axes.census(full)
        except OSError:
            census = {}
        for a in axes:
            out |= {f"{a}={v}" for v in census.get(a, set())}
    m = ISSUE_STEM.match(os.path.basename(path))
    if m:
        out.add(f"defect#{m.group(1)}")
    header = "\n".join(text.split("\n")[:40])
    out |= {f"defect#{n}" for n in ISSUE.findall(header)}
    return out, text


features_of = features  # land() names its own `features`
def plan(tag, only=None):
    """`only`: say it of these cells alone, against the core of all of them."""
    chapters = defined()
    if tag not in chapters:
        print(f"no rule @FR-{tag}")
        return 1
    ch = chapters[tag]
    axes = rule_depth.chapter_axes().get(ch, [])
    cells = cells_of(tag)
    print(f"@FR-{tag} ({ch}) — {len(cells)} citing file(s); axes measured: "
          f"{', '.join(axes) or 'none for this chapter'}")
    if not cells:
        print("  no cell names it: mark `needs-cell` (the rule-led walk adds its first guard)")
        return 0
    feats, texts = {}, {}
    for c in cells:
        feats[c], texts[c] = features(c, axes)
    want = set().union(*feats.values())
    core, held = [], set()
    while held != want:
        best = max(cells, key=lambda c: (len(feats[c] - held), -len(texts[c])))
        if not feats[best] - held:
            break
        core.append(best)
        held |= feats[best]
    # A cell that adds nothing (no axis value, no defect) still guards SOMETHING the measured
    # features cannot see — its own cases.  It is never silently dropped: it takes a route.
    print(f"  features the cells reach today: {len(want)}  ({sum(1 for f in want if f.startswith('defect'))} "
          f"defects, {sum(1 for f in want if not f.startswith('defect'))} axis values)")
    print(f"  core: {len(core)} of {len(cells)} cell(s) hold every feature")
    for c in core:
        if only is None or c in only:
            print(f"    core   {rel(c)}  (+{len(feats[c])})")
    rest = [c for c in cells if c not in core and (only is None or c in only)]
    for c in rest:
        m = PATCH.search(texts[c])
        if c.endswith(".rs"):
            # A Rust test (a `#[cfg(test)]` unit test or a tests/*.rs one) is a home of its
            # own for what loft cannot observe — a layout, an image's bytes: it is weighed by
            # reading it and by breaking its cure (a mutation run), not folded into a cell.
            route = "unit   (Rust: read it, break its cure)"
        elif m:
            route = f"patch  tests/falsified/{m.group(1)}"
        else:
            route = "fold   (no patch receipt)"
        print(f"    {route:<46} {rel(c)}")
    if rest and only is None:
        print("\n  Retire a `patch` cell only after a core cell re-scores falsified against its patch;\n"
              "  fold a `fold` cell's test_* functions into a core cell.  Then run the rule's cells on\n"
              f"  both backends (make suite ARGS=\"@FR-{tag} --mode both-c\") and record it: done {tag} <note>.")
    return 0


def test_homes():
    """Every place a loft test lives, beyond the rule's own citing cells: the suite's other
    chapters and its attic (the inherited corpus no rule claims yet), this tree's scripts and
    docs, the Rust tests' embedded programs, and the libraries' own test suites."""
    suite = os.environ.get("LOFT_SUITE_DIR") or os.path.join(os.path.dirname(ROOT), "loft-suite")
    homes = [os.path.join(suite, "rules"), os.path.join(suite, "attic"),
             os.path.join(ROOT, "tests", "scripts"), os.path.join(ROOT, "tests", "docs"),
             os.path.join(ROOT, "tests")]
    for d in sorted(os.listdir(os.path.dirname(ROOT))):
        if d.startswith("loft-libs-"):
            homes.append(os.path.join(os.path.dirname(ROOT), d))
    return homes


def related(tag, pattern):
    """The lead list for a thorough pass: programs anywhere that match the rule's construct
    (`pattern`, a regex the curator writes from reading the rule), whether or not they cite it,
    and the code sites that enforce it.  A lead, not a verdict: read each before it counts."""
    rx = re.compile(pattern)
    cited = {os.path.normpath(rule_depth.abs_path(c)) for c in cells_of(tag)}
    hits = collections.defaultdict(list)
    for home in test_homes():
        for dirpath, _dirs, files in os.walk(home):
            if "/target" in dirpath or "/.git" in dirpath or "/native-auto" in dirpath:
                continue
            for name in files:
                if not name.endswith((".loft", ".rs")):
                    continue
                path = os.path.normpath(os.path.join(dirpath, name))
                if home.endswith(os.sep + "tests") and not name.endswith(".rs"):
                    continue
                try:
                    lines = open(path, encoding="utf-8", errors="replace").read().split("\n")
                except OSError:
                    continue
                for i, line in enumerate(lines, 1):
                    if rx.search(line) and not line.lstrip().startswith("//"):
                        hits[path].append(i)
    print(f"@FR-{tag}: {len(cells_of(tag))} citing file(s); /{pattern}/ matches "
          f"{len(hits)} file(s) across every test home")
    for path in sorted(hits, key=lambda p: (p in cited, rel(p))):
        mark = "cites" if path in cited else "     "
        lines = hits[path]
        print(f"  {mark} {rel(path)}:{lines[0]}" + (f"  (+{len(lines) - 1})" if len(lines) > 1 else ""))
    sites = rule_tags.citations_in([rule_tags.SRC, rule_tags.DEFAULT], rule_tags.CITE_EXTS).get(tag, [])
    print(f"\n  enforcing sites ({len(sites)}):")
    for f, n in sorted(sites)[:40]:
        print(f"    {os.path.relpath(rule_depth.abs_path(f), ROOT)}:{n}")
    return 0


GATE_E = os.path.join(ROOT, "selfhost", "front", "elab_gate.baseline.tsv")


def gate_e_verdict(cell):
    """Gate E's verdict on a suite cell: its baseline row's, or `agree` when it has none (the
    baseline lists only the programs the self-hosted elaborator does not agree with yet)."""
    suite = os.path.normpath(os.environ.get("LOFT_SUITE_DIR") or os.path.join(os.path.dirname(ROOT), "loft-suite"))
    item = "loft-suite/" + os.path.relpath(os.path.normpath(os.path.abspath(cell)), suite)
    for line in open(GATE_E, encoding="utf-8"):
        f = line.rstrip("\n").split("\t")
        if len(f) == 3 and f[2] == item:
            return f[1]
    return "agree"


def merge(target, intro_file, cells):
    """Merge suite cells of ONE clause into `target`, every case and receipt kept: each cell's
    header (license lines off) is a section of its own, its code follows verbatim, a `main`
    becomes `test_<the cell's name>`, and a top-level name or enum variant that another section
    already declares takes a per-section prefix (whole word, strings included, so a printed
    variant and its expected text change together).  Refused when gate E's verdicts differ: the
    merged file is refused whole if any part is, and the gate would lose a program it handled.
    Writes `target` only; retiring the cells, gate E's rows and the pin are the caller's."""
    verdicts = {c: gate_e_verdict(c) for c in cells}
    if len(set(verdicts.values())) > 1:
        print("gate E's verdicts differ — not merged:")
        for c, v in verdicts.items():
            print(f"  {v:<8} {os.path.basename(c)}")
        return 1
    if not run_alike(cells):
        return 1
    intro = open(intro_file, encoding="utf-8").read().rstrip("\n").split("\n")

    def declared(code):
        # A method (`fn OpDrop(self: T)`, `fn len(self: T)`) is keyed by its `self` type, so two
        # sections' methods of one name on two types never clash, and renaming one (`S2OpDrop`)
        # breaks it; if its type clashes, the type's rename carries it.  Only free names count.
        top = set(re.findall(r"^(?:pub )?(?:struct|enum|value struct|type) ([A-Za-z_0-9]+)", code, re.M))
        top |= set(re.findall(r"^(?:pub )?fn ([A-Za-z_0-9]+)\s*(?:<[^>]*>)?\(\s*(?!self\b)", code, re.M))
        variants = set()
        for m in re.finditer(r"^enum [A-Za-z_0-9]+(?:<[^>]*>)?\s*\{", code, re.M):
            # The enum's body, brace-matched: a variant may carry a braced payload.
            depth, j = 1, m.end()
            while j < len(code) and depth:
                depth += {"{": 1, "}": -1}.get(code[j], 0)
                j += 1
            body = code[m.end():j - 1]
            depth, cur, parts = 0, "", []
            for ch in body:
                if ch == "{":
                    depth += 1
                elif ch == "}":
                    depth -= 1
                elif ch == "," and depth == 0:
                    parts.append(cur)
                    cur = ""
                elif depth == 0:
                    cur += ch
            parts.append(cur)
            variants |= {x.strip().split()[0] for x in parts if x.strip() and x.strip()[0].isupper()}
        return top, variants

    taken_top, taken_var = set(), set()
    tests_seen, decls_seen, methods_seen = {}, {}, set()

    def method_texts(code):
        # Each top-level method's whole text (`fn name(self: T …) { … }`, and an operator written
        # as one: `pub operator next(self: T) …`), brace-matched.
        out = []
        for m in re.finditer(r"(?m)^(?:pub )?(?:fn|operator) [A-Za-z_0-9]+\s*(?:<[^>]*>)?\(\s*self\b", code):
            i = m.end()
            while i < len(code) and code[i] not in "{;":
                i += 1
            if i < len(code) and code[i] == "{":
                depth = 0
                while i < len(code):
                    depth += {"{": 1, "}": -1}.get(code[i], 0)
                    i += 1
                    if depth == 0:
                        break
            else:
                i += 1
            if i < len(code) and code[i] == "\n":
                i += 1
            out.append(code[m.start():i])
        return out

    def decl_text(code, name):
        # A top-level declaration's whole text: from its line to its brace-matched end (or the
        # `;` of a body-less one), with its newline.
        m = re.search(r"(?m)^(?:pub )?(?:fn|struct|enum|value struct|type) " + re.escape(name) + r"\b", code)
        if not m:
            return None
        i = m.end()
        while i < len(code) and code[i] not in "{;":
            i += 1
        if i >= len(code):
            return None
        if code[i] == "{":
            depth = 0
            while i < len(code):
                depth += {"{": 1, "}": -1}.get(code[i], 0)
                i += 1
                if depth == 0:
                    break
        else:
            i += 1
        if i < len(code) and code[i] == "\n":
            i += 1
        return code[m.start():i]
    heads, codes = [], []
    for k, cell in enumerate(cells):
        lines = open(cell, encoding="utf-8").read().split("\n")
        i = next(j for j, l in enumerate(lines) if l and not l.startswith("//"))
        # The license lines by their content, not their position: a cell written without them
        # would otherwise lose the first two lines of its description.
        head = [l for l in lines[:i] if "Copyright (c)" not in l and "SPDX-License-Identifier" not in l]
        while head and head[0].strip() in ("//", ""):
            head.pop(0)
        while head and head[-1].strip() in ("//", ""):
            head.pop()
        # A receipt label written ABOVE its receipt reads, in a merged file, as a label of the
        # previous section's receipt (the receipt check attaches a label to the receipt it
        # follows); move such labels to just after this section's first receipt block.
        first = next((j for j, l in enumerate(head) if "@falsified-at:" in l or "@falsified-by:" in l), None)
        if first is not None:
            early = [j for j in range(first) if re.match(r"^// (CHANNEL|ARMED|WITNESS|HOLDS):", head[j])]
            if early:
                moved = ["//   " + head[j][3:] for j in early]
                end = first + 1
                while end < len(head) and (head[end].startswith("//   ") or "@falsified-by:" in head[end]):
                    end += 1
                keep = [l for j, l in enumerate(head) if j not in early]
                end -= len(early)
                head = keep[:end] + moved + keep[end:]
        code = "\n".join(lines[i:]).strip() + "\n"
        stem = os.path.basename(cell)[:-5]
        top, var = declared(code)
        px = "s" + str(k + 1)
        ren = {}
        # Enum variants and type names share one namespace (a struct `A` beside a variant `A` is
        # refused), so each set clashes with both.  A clashing declaration identical, word for word,
        # to an earlier section's is the SAME item (two cells of one directory each declaring the
        # host function its `[sandbox]` policy names): it is dropped, not renamed — a rename would
        # move it out of the policy that names it.
        # "Identical" is judged AFTER this section's other renames: `fn mk() -> Node { NdInt … }`
        # reads the same in two sections, yet in the second `Node` and `NdInt` are renamed, so it
        # is another function — dropped as a duplicate, its callers reached the first section's
        # and were refused.  Dropping one declaration un-renames its names (and its variants), so
        # another may become identical: decided to a fixpoint.
        def rename_of(n):
            return (px.upper() + n) if n[0].isupper() else (px + "_" + n)

        def apply(text, rmap):
            for o, nw in sorted(rmap.items(), key=lambda x: -len(x[0])):
                text = re.sub(r"\b" + re.escape(o) + r"\b", nw, text)
            return text
        clash = {n for n in top if (n in taken_top or n in taken_var) and not n.startswith("test_")}
        dropped, shared_vars = set(), set()   # identical items, and the variants of a dropped enum
        while True:
            vren = {v: px.upper() + v for v in var - shared_vars if v in taken_var or v in taken_top}
            tren = {n: rename_of(n) for n in clash - dropped}
            more = False
            for n in sorted(clash - dropped):
                mine = decl_text(code, n)
                if mine is None or n not in decls_seen:
                    continue
                own = declared(mine)[1] | {n}
                others = {k: v for k, v in {**tren, **vren}.items() if k not in own}
                if apply(mine, others) == decls_seen[n]:
                    dropped.add(n)
                    shared_vars |= declared(mine)[1]
                    more = True
            if not more:
                break
        for n in sorted(dropped):
            code = code.replace(decl_text(code, n), "", 1)
            print(f"  {stem}: dropped {n} — identical to an earlier section's")
        ren.update(tren)
        ren.update(vren)
        for o, nw in sorted(ren.items(), key=lambda x: -len(x[0])):
            # An expectation — in the header or beside its function — quotes the diagnostic, which
            # names the renamed thing as CODE, against a backtick, a quote or a bracket (`grow(…)`,
            # (AFire, u8)).  A word with a space on both sides is the sentence's own: `cannot grow
            # `v`` keeps its verb when a function `grow` is renamed.
            in_expect = re.compile(r"\b" + re.escape(o) + r"\b(?<! " + re.escape(o) + r"(?= ))")
            plain = re.compile(r"\b" + re.escape(o) + r"\b")
            code = "\n".join(in_expect.sub(nw, l) if l.startswith("// @EXPECT_") else plain.sub(nw, l)
                             for l in code.split("\n"))
            head = [in_expect.sub(nw, l) if l.startswith("// @EXPECT_") else l for l in head]
        # A method word for word an earlier section's (after the renames) is the same method of a
        # type both declare identically — the type was dropped above, so it goes too, or the type
        # would have two (`fn OpDrop(self: H)` twice is a redefinition).
        for mt in method_texts(code):
            if mt in methods_seen:
                code = code.replace(mt, "", 1)
                print(f"  {stem}: dropped {mt.split('(')[0].split()[-1]}({mt.split('(')[1].split(')')[0]}) — identical to an earlier section's")
        methods_seen.update(method_texts(code))
        mm = re.search(r"(?ms)^fn main\(\) \{\n(.*?)^\}\n", code)
        if mm and all(re.fullmatch(r'\s*(test_[a-z_0-9]+\(\);|print(ln)?\("[^"{}]*"\);)?\s*', l)
                      for l in mm.group(1).split("\n")):
            # A `main` that only calls the file's own tests (and perhaps prints a fixed line): in
            # a merged file the tests run themselves, so it would run each twice.
            code = code[:mm.start()] + code[mm.end():].lstrip("\n")
            print(f"  {stem}: dropped its main (it only called the tests)")
        elif "fn main()" in code:
            tname = "test_" + re.sub(r"[^a-z0-9_]", "_", re.sub(r"^[0-9]+-", "", stem).replace("-", "_"))[:70]
            code = code.replace("fn main()", f"fn {tname}()", 1)
        for t in re.findall(r"^fn (test_[a-z_0-9]+)", code, re.M):
            if t not in taken_top:
                continue
            m = re.search(r"(?ms)^fn " + re.escape(t) + r"\(.*?^\}\n", code)
            if m and m.group(0) == tests_seen.get(t):
                # The same test, word for word, in an earlier section: a duplicated control.
                code = code[:m.start()] + code[m.end():].lstrip("\n")
                print(f"  {stem}: dropped {t} — identical to an earlier section's")
            else:
                code = re.sub(r"(?m)^fn " + re.escape(t) + r"\(", f"fn test_{px}_{t[5:]}(", code, count=1)
                print(f"  {stem}: renamed {t} -> test_{px}_{t[5:]} (same name, another body)")
        for m in re.finditer(r"(?ms)^fn (test_[a-z_0-9]+)\(.*?^\}\n", code):
            tests_seen.setdefault(m.group(1), m.group(0))
        for n in declared(code)[0]:
            t = decl_text(code, n)
            if t is not None:
                decls_seen.setdefault(n, t)
        t2, v2 = declared(code)
        taken_top |= t2
        taken_var |= v2
        if ren:
            print(f"  {stem}: renamed {ren}")
        heads.append(f"// ── {stem} ──\n//\n" + "\n".join(head))
        codes.append(code)
    # `use` statements must stand before every definition: lift each section's, once each.
    uses = []
    for k, c in enumerate(codes):
        mine = re.findall(r"(?m)^(?:pub )?use [^;\n]+;[ \t]*\n", c)
        uses += [u for u in mine if u not in uses]
        codes[k] = re.sub(r"(?m)^(?:pub )?use [^;\n]+;[ \t]*\n", "", c)
    out = ("\n".join(intro) + "\n//\n" + "\n//\n".join(heads) + "\n\n" + "".join(uses)
           + ("\n" if uses else "") + "\n".join(codes))
    open(target, "w", encoding="utf-8").write(out)
    print(f"merged {len(cells)} cell(s) into {os.path.basename(target)} (gate E: {next(iter(verdicts.values()))})")
    return 0


# ---------------------------------------------------------------- the per-cell instruments

def loft_bin():
    """The loft binary the instruments run: `$LOFT`, else this tree's debug build."""
    return os.environ.get("LOFT") or os.path.join(ROOT, "target", "debug", "loft")


def run_cell(cell, mode, env=None):
    """`loft --tests <mode> <cell>` — (exit code, the result line).  The program cache is off
    (a cached image once answered for the wrong build), and the cell's `.loft/` cache beside it
    is removed afterwards so it never reads as a reference or reaches a commit."""
    e = dict(os.environ, LOFT_NO_CACHE="1", **{**dict(armed_with(rule_depth.read(cell))), **(env or {})})
    r = subprocess.run([loft_bin(), "--tests", mode, cell], env=e, capture_output=True, text=True,
                       timeout=int(os.environ.get("CURATE_TIMEOUT", "600")))
    shutil.rmtree(os.path.join(os.path.dirname(cell), ".loft"), ignore_errors=True)
    line = next((l for l in r.stdout.splitlines() + r.stderr.splitlines() if "test result" in l), "")
    return r.returncode, line.strip()


def suite_dir():
    """The language suite's checkout: `$LOFT_SUITE_DIR`, else the one beside this tree."""
    return os.path.normpath(os.environ.get("LOFT_SUITE_DIR") or os.path.join(os.path.dirname(ROOT), "loft-suite"))


def suite_runner():
    """The language suite's own runner, as a module: its reading of a cell's annotations is the one
    a cell is run by."""
    global _RUNNER
    if _RUNNER is None:
        path = os.path.join(suite_dir(), "loft-suite")
        loader = importlib.machinery.SourceFileLoader("loft_suite_runner", path)
        _RUNNER = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
        was, sys.dont_write_bytecode = sys.dont_write_bytecode, True
        try:
            loader.exec_module(_RUNNER)
        finally:
            sys.dont_write_bytecode = was
    return _RUNNER


_RUNNER = None


def armed_with(text):
    """The switches and limits a program's header sets for its run, as (variable, value)."""
    r = suite_runner()
    out = {}
    if m := r.STORE_LIMIT.search(text):
        out["LOFT_STORE_LIMIT"] = m[1]
    for pattern, var in r.COMPILE_LIMITS:
        if m := pattern.search(text):
            out[var] = m[1]
    for line in r.ARMED.findall(text):
        out.update(r.ARMED_SWITCH.findall(line))
    return sorted(out.items())


def run_as(path):
    """What a program is run with: its switches and limits, and its arguments (`@ARGS`)."""
    text = rule_depth.read(path)
    args = sorted(" ".join(a.split()) for a in re.findall(r"(?m)^\s*//\s*@ARGS:(.*)$", text))
    return tuple([f"{k}={v}" for k, v in armed_with(text)] + args)


def run_alike(cells):
    """Are these run in one way?  Two that are not test two things, however equal their code."""
    ways = {c: run_as(c) for c in cells}
    if len(set(ways.values())) < 2:
        return True
    print("these are not run the same way, so one cell cannot stand for them:")
    for c, w in ways.items():
        print(f"  {os.path.basename(c)}: {' '.join(w) or 'nothing set'}")
    return False


ARMINGS = {"leak": {"LOFT_LEAK_CHECK": "1"}, "strict": {"LOFT_STRICT_STORES": "1", "LOFT_POISON": "1"}}


def verify(cells):
    """Each cell on the interpreter and C, under the suite's own arming (the leak check) and the
    one a `@catches` file gets (strict stores + poison)."""
    bad = 0
    for c in cells:
        for arm, env in ARMINGS.items():
            for mode in ("--interpret", "--native-c"):
                code, line = run_cell(c, mode, env)
                bad += code != 0
                print(f"{'ok  ' if code == 0 else 'FAIL'} {arm:<6} {mode:<12} {os.path.basename(c)}  {line[:60]}")
    return 1 if bad else 0


def _break_one(text, fn):
    """The cell with ONE expectation of test `fn` broken: the first `== <literal>` in its body, or,
    when the test has none of its own, in the code of its section (from the end of the previous
    test function to this one — a helper it calls).  None when there is none to break."""
    a = text.index("fn " + fn + "(")
    b = text.find("\n}\n", a)
    b = len(text) if b < 0 else b                  # the file's last test may end the file
    # The expectation spellings: `assert(… == <literal>`, `assert_eq(<got>, <literal>…`, and a
    # `check("<name>", <got>, <want>)` helper, whose want may be an expression (`r * 10 + 2`).
    # A literal is a text, a number, or a flat non-empty vector literal (`[4, 2, 0]`).
    forms = [re.compile(r'assert\((.*?)==\s*("[^"]*"|-?\d+|\[[^\[\]\n]+\])'),
             re.compile(r'assert_eq\(([^,]*),\s*("[^"]*"|-?\d+)\s*[,)]'),
             re.compile(r'\b(?:check|ok)\(("[^"]*",\s*[^,]+),\s*([^;\n]+)\);')]

    def first(lo, hi):
        hits = [(m.start(2), m.end(2), m.group(2)) for rx in forms for m in [rx.search(text, lo, hi)] if m]
        return min(hits) if hits else None
    hit = first(a, b)
    if not hit:
        prev = [x.start() for x in re.finditer(r"(?m)^fn test_", text) if x.start() < a]
        lo = text.find("\n}\n", prev[-1]) if prev else next(x.start() for x in re.finditer(r"(?m)^[^/\n]", text))
        hit = first(max(lo, 0), a)
        if not hit:
            return None
    s, e, v = hit
    if v.startswith("["):
        # Its last element once more: the length differs, and the element keeps its type.
        inner = v[1:-1].rstrip()
        last = re.search(r'("[^"]*"|[^,]+)$', inner).group(1).strip()
        nv = "[" + inner + ", " + last + "]"
    elif v.startswith('"'):
        nv = '"X' + v[1:]
    elif re.fullmatch(r"-?\d+", v.strip()):
        nv = str(int(v) + 1)
    else:
        nv = f"({v}) + 1"
    return text[:s] + nv + text[e:]


def vacuity(cells):
    """Can each test fail?  Break one expectation per test and require exactly that one test to
    fail — a test no broken expectation moves proves nothing (TESTING.md § Curating the suite)."""
    bad = 0
    for c in cells:
        text = open(c, encoding="utf-8").read()
        # A refusal cell: corrupt each expectation in turn — the file must then fail, or that
        # expectation is credited by nothing it names.
        for k, m in enumerate(re.finditer(r"(?m)^// @EXPECT_(?:ERROR|WARNING): ", text)):
            probe = os.path.join(os.path.dirname(c), ".curate-vacuity.loft")
            open(probe, "w", encoding="utf-8").write(text[:m.end()] + "XQZ-never-said " + text[m.end():])
            try:
                code, line = run_cell(probe, "--interpret")
            finally:
                os.remove(probe)
            bad += code == 0
            print(f"{'ok  ' if code != 0 else 'VAC '} {os.path.basename(c)} expectation {k + 1}  {line[:50]}")
        tests = re.findall(r"(?m)^fn (test_[a-z_0-9]+)", text) or (["main"] if "fn main()" in text else [])
        if "@EXPECT_ERROR" in text:
            continue
        for t in tests:
            broken = _break_one(text, t) if t != "main" else None
            if broken is None:
                print(f"?    {os.path.basename(c)}::{t} — no `==` expectation to break; read it by hand")
                continue
            probe = os.path.join(os.path.dirname(c), ".curate-vacuity.loft")
            open(probe, "w", encoding="utf-8").write(broken)
            try:
                code, line = run_cell(probe, "--interpret")
            finally:
                os.remove(probe)
            one = re.search(r"\b1 failed\b", line) is not None
            bad += not one
            print(f"{'ok  ' if one else 'VAC '} {os.path.basename(c)}::{t}  {line[:50]}")
    return 1 if bad else 0


def cure_switches():
    text = open(os.path.join(ROOT, "src", "keys.rs"), encoding="utf-8").read()
    return sorted(set(re.findall(r'env_set\("(LOFT_NO_[A-Z0-9_]+)"\)', text)))


def switches(cells):
    """Which cure switches make each cell fail: the interpreter over every `LOFT_NO_*` switch, then
    C for a cell the interpreter sweep left unmoved.  A switch that moves a cell is its receipt;
    a cell no switch moves is asked whether it CAN fail (TESTING.md § Curating the suite)."""
    sw = cure_switches()
    for c in cells:
        if run_cell(c, "--interpret", ARMINGS["leak"])[0] != 0:
            print(f"{os.path.basename(c)}: fails with every cure ON — fix it first")
            continue
        hit = [s for s in sw if run_cell(c, "--interpret", {**ARMINGS["leak"], s: "1"})[0] != 0]
        if not hit:
            hit = ["C:" + s for s in sw if run_cell(c, "--native-c", {**ARMINGS["leak"], s: "1"})[0] != 0]
        print(f"{os.path.basename(c)}: {' '.join(hit) if hit else 'NONE — no cure switch moves it'}")
    return 0


PREFIX = re.compile(r"\b(?:test_s\d+_|s\d+_|S\d+(?=[A-Z]))")
CATCHES = re.compile(r"@catches:\s*(LOFT_[A-Z0-9_]+(?:\+LOFT_[A-Z0-9_]+)*)")
RECEIPT = re.compile(r"@falsified-(?:at:\s*([0-9a-f]{7,40})\b|by:\s*(\S+))")


def assertions(text):
    """What a program claims: each `assert…(…)` and `check(…)` call, and each `@EXPECT_` line, with
    the prefixes `merge` gives a name taken off."""
    code = re.sub(r"(?m)^\s*//[^\n]*", "", text)
    out = collections.Counter()
    for m in re.finditer(r"\b(?:assert\w*|check|ok)\(", code):
        if re.search(r"\bfn\s+$", code[:m.start()]):
            continue
        depth, i, quoted = 1, m.end(), False
        while i < len(code) and depth:
            ch = code[i]
            if quoted:
                i += ch == "\\"
                quoted = ch != '"'
            elif ch == '"':
                quoted = True
            else:
                depth += {"(": 1, ")": -1}.get(ch, 0)
            i += 1
        out[PREFIX.sub("", " ".join(code[m.start():i].split()))] += 1
    for line in re.findall(r"(?m)^\s*//\s*(@EXPECT_[^\n]*\S)", text):
        out[PREFIX.sub("", " ".join(line.split()))] += 1
    return out


def replaced_by(message):
    """What a land's message says a more general case covers: an assertion, or a test's name."""
    return {" ".join(r.split()) for r in re.findall(r"(?m)^Replaced: (.*?) — \S", message)}


def lost(olds, new, message):
    """What the merged text `new` no longer holds of the texts `olds`, one line each: an assertion
    or expectation (`message` may name what replaces it), a receipt, a switch."""
    has, need, first, out = assertions(new), collections.Counter(), {}, []
    for name, text in olds.items():
        for a, n in assertions(text).items():
            need[a] += n
            first.setdefault(a, name)
    # Counted, not only looked up: the same assertion in two old cells asks about two programs.
    out += [f"{first[a]}: {a}" + (f" ({n} times, now {has[a]})" if has[a] else "")
            for a, n in need.items() if has[a] < n and a not in replaced_by(message)]
    for name, text in olds.items():
        out += [f"{name}: the receipt {r}" for r in sorted({a or b for a, b in RECEIPT.findall(text)}
                                                          - {a or b for a, b in RECEIPT.findall(new)})]
        out += [f"{name}: @catches: {s}" for s in sorted(set(CATCHES.findall(text)) - set(CATCHES.findall(new)))]
    return out


def halves(cells):
    """{cell: (interpreter agrees, compiler passes)}: loft in loft's two verdicts on each program,
    or None where the check gave none."""
    r = subprocess.run([sys.executable, os.path.join(ROOT, "selfhost", "bench", "lil_check.py"), "--loft",
                        os.path.abspath(loft_bin()), "--jobs", "4", *cells], capture_output=True, text=True)
    if r.returncode not in (0, 1) or f" of {len(cells)} program(s) pass both halves" not in r.stdout:
        print("loft in loft gave no verdict:\n" + "\n".join((r.stdout + r.stderr).splitlines()[-8:]))
        return None
    out = {c: (True, True) for c in cells}
    for line in r.stdout.splitlines():
        f = line.split("\t")
        if f[0] in ("FAIL", "hold") and len(f) == 4:
            cell = next(c for c in cells if c.endswith(f[1].removeprefix("loft-suite")))
            out[cell] = (f[2] == "interpreter: agree", f[3] == "compiler: pass")
    return out


def proves_as_much(cell, olds, message):
    """The merged cell agrees in each half in which an old one agreed, and passes at least as many
    test functions as the old ones together, less those the message says are replaced."""
    def passed(c):
        code, line = run_cell(c, "--interpret", ARMINGS["leak"])
        m = re.search(r"\b(\d+) passed", line)
        return int(m.group(1)) if m and not code else 0
    names = {n for o in olds for n in re.findall(r"(?m)^\s*fn (\w+)\(\s*\)", rule_depth.read(o))}
    now, was = passed(cell), sum(map(passed, olds))
    dropped = len(names & replaced_by(message))
    if now < was - dropped:
        print(f"the merged cell passes {now} test functions, the old ones {was}: keep each, or say in the "
              "message what covers it: `Replaced: <test function> — <the case>`")
        return False
    verdict = halves([cell, *olds])
    if verdict is None:
        return False
    for k, half in enumerate(("interpreter", "compiler")):
        if not verdict[cell][k] and any(verdict[o][k] for o in olds):
            print(f"loft in loft agreed with an old cell in the {half} half and does not with the merged one")
            return False
    print(f"  {now} test functions pass (the old cells: {was}), loft in loft agrees in the halves it did")
    return True


def still_caught(cell, texts):
    """The merged cell passes as it is, and fails with each switch an `@catches` of `texts` names."""
    if not os.access(loft_bin(), os.X_OK):
        print(f"no loft to run the merged cell with: set LOFT, or build {loft_bin()}")
        return False
    modes = ("--interpret", "--native-c")
    good = True
    for mode in modes:
        code, line = run_cell(cell, mode, ARMINGS["leak"])
        if code:
            print(f"the merged cell fails, {mode}: {line}")
            good = False
    if not good:
        return False
    for names in sorted({s for t in texts for s in CATCHES.findall(t)}):
        off = {**ARMINGS["leak"], **{n: "1" for n in names.split("+")}}
        hit = next((m for m in modes if run_cell(cell, m, off)[0]), None)
        print(f"  {names}: {f'fails, {hit}' if hit else 'the merged cell passes with it, so it no longer catches this'}")
        good = good and hit is not None
    return good


def _git(args, cwd, check=True):
    r = subprocess.run(["git"] + args, cwd=cwd, capture_output=True, text=True)
    if check and r.returncode:
        raise SystemExit(f"git {' '.join(args)}: {r.stderr.strip()}")
    return r.stdout


def land(rule, chapter_dir, new, olds, message):
    """Retire `olds` (cell stems under rules/<chapter_dir>/) for the merged cell `new`: refuse while
    anything still names a retired cell; require the rule's features unchanged, the same way of
    running, every assertion and receipt kept, every switch still caught, no fewer test functions
    and loft in loft's agreement in the halves it had; commit and push the suite; replace gate E's
    rows (one row for the merged cell, or none when gate E agreed);
    re-pin loft's suite pin; commit loft.  Every step is the one the curation pass ran by hand."""
    suite = os.path.normpath(os.environ.get("LOFT_SUITE_DIR") or os.path.join(os.path.dirname(ROOT), "loft-suite"))
    d = os.path.join(suite, "rules", chapter_dir)
    # Recorded material keeps the names it was written with: history, changelogs, censuses,
    # handoffs, and fixtures — a captured CI log a test parses is a record, not a reference.
    skip = re.compile(r"/\.loft/|history|CHANGELOG|census-data|handoff|/fixtures/|\.log$|/" + re.escape(new) + r"\.loft$|" +
                      "|".join("/" + re.escape(o) + r"\.loft$" for o in olds))
    def repoint():
        # Every reference to a retired cell names the merged cell instead.  A merge keeps its
        # cells in one rule directory, so the repoint is the stem alone, matched as a whole name;
        # a patch receipt's file keeps the retired cell's name (`tests/falsified/<stem>.patch`,
        # which the merged cell's receipt names by that path), so a `.patch` name is no
        # reference.  It runs only once nothing can refuse any more — a refused land must leave no
        # staged edit behind for another commit to carry.  Each rewritten file is staged in its
        # own repository and listed: read the list, a sentence may want rewording.  Two retired
        # cells cited side by side (`A and B`) become the merged cell named twice in a row; that
        # is reported, not rewritten — the sentence around it decides the rewording.
        touched = set()
        twice = re.compile(re.escape(new) + r"(?:\.loft)?`?\s*(?:and|or|,|·|/)?\s*`?[\w./-]*?"
                           + re.escape(new))
        for o in olds:
            named = re.compile(r"(?<![A-Za-z0-9_-])" + re.escape(o) + r"(?![A-Za-z0-9_-]|\.patch)")
            for base in (os.path.join(suite, "rules"), os.path.join(ROOT, "doc"), os.path.join(ROOT, "tests"),
                         os.path.join(ROOT, "scripts"), os.path.join(ROOT, "src")):
                r = subprocess.run(["grep", "-rlF", o, base], capture_output=True, text=True)
                for x in r.stdout.split():
                    if skip.search(x):
                        continue
                    text = open(x, encoding="utf-8", errors="replace").read()
                    if not named.search(text):
                        continue
                    repo = suite if os.path.abspath(x).startswith(os.path.abspath(suite) + os.sep) else ROOT
                    # An UNTRACKED file is another merge still in progress: staged here it would
                    # be committed under this land's message.  Its own land repoints it.
                    if subprocess.run(["git", "ls-files", "--error-unmatch", os.path.relpath(x, repo)],
                                      cwd=repo, capture_output=True).returncode != 0:
                        continue
                    open(x, "w", encoding="utf-8").write(named.sub(new, text))
                    _git(["add", os.path.relpath(x, repo)], repo)
                    touched.add(x)
                    print(f"  repointed  {o} -> {new}  in {os.path.relpath(x, repo)}")
        for x in sorted(touched):
            text = open(x, encoding="utf-8", errors="replace").read()
            for m in twice.finditer(text):
                line = text.count("\n", 0, m.start()) + 1
                print(f"  twice      {os.path.relpath(x, ROOT)}:{line} names {new} twice in a row — reword it")
        return sorted(os.path.relpath(x, ROOT) for x in touched
                      if not os.path.abspath(x).startswith(os.path.abspath(suite) + os.sep))

    def features():
        # The SET of what the rule's cells reach (the union `plan` counts), so a refusal can name
        # what a merge lost instead of only that the count moved.
        axes = rule_depth.chapter_axes().get(defined().get(rule, ""), [])
        got = set()
        for c in cells_of(rule):
            got |= features_of(c, axes)[0]
        return got
    def restore():
        # Put the retired cells back exactly as committed (they were removed by this run, so the
        # committed text is all there is), so a refused land can simply be run again.
        _git(["restore", "--staged", "--worktree", "--source=HEAD", "--"] + [o + ".loft" for o in olds], d)
    if any(not os.path.exists(os.path.join(d, o + ".loft")) for o in olds):
        restore()                           # an earlier refused run removed them
    # Before anything changes: an edit made after its file was staged would miss the commit and
    # pass every check that reads the working tree (a moved cell committed without the citation
    # added after the `git mv`), and anything staged that is not this land's would be committed
    # under its message (another rule's refused land once rode in that way).
    if subprocess.run(["git", "diff", "--quiet"], cwd=suite).returncode != 0:
        print("the suite has unstaged changes — stage or drop them first:")
        print(_git(["diff", "--stat"], suite))
        return 1
    def only_repoints(path):
        # A file an EARLIER, refused run of this land repointed is staged with nothing but
        # retired-name → merged-name swaps: every removed line, so rewritten, is its added twin.
        diff = _git(["diff", "--cached", "-U0", "--", path], suite).split("\n")
        minus = [l[1:] for l in diff if l.startswith("-") and not l.startswith("---")]
        plus = [l[1:] for l in diff if l.startswith("+") and not l.startswith("+++")]
        swap = lambda l: re.sub(r"(?<![A-Za-z0-9_-])(" + "|".join(map(re.escape, olds)) +
                                r")(?![A-Za-z0-9_-]|\.patch)", new, l)
        return bool(minus) and [swap(l) for l in minus] == plus
    mine = {os.path.join("rules", chapter_dir, n + ".loft") for n in [new, *olds]}
    others = [p for p in _git(["diff", "--cached", "--name-only"], suite).split()
              if p not in mine and not only_repoints(p)]
    if others:
        print("the suite has staged changes that are not this land's — commit or unstage them first:")
        print("  " + "\n  ".join(others))
        return 1
    old_paths = [os.path.join(d, o + ".loft") for o in olds]
    if not run_alike([*old_paths, os.path.join(d, new + ".loft")]):
        return 1
    old_texts = {o: rule_depth.read(p) for o, p in zip(olds, old_paths)}
    # A merged cell that keeps one input's name: what stood there is an old cell as well.
    was = _git(["show", f"HEAD:rules/{chapter_dir}/{new}.loft"], suite, check=False)
    if was:
        old_texts[new] = was
    gone = lost(old_texts, rule_depth.read(os.path.join(d, new + ".loft")), message)
    if gone:
        print("the merged cell does not hold all of the old ones:")
        print("  " + "\n  ".join(gone))
        print("  put it in, or say in the message what covers an assertion: "
              "`Replaced: <the assertion as printed> — <the case>`")
        return 1
    if not still_caught(os.path.join(d, new + ".loft"), old_texts.values()):
        return 1
    listed = sum(l.endswith(tuple(f"/{chapter_dir}/{o}.loft" for o in olds))
                 for l in rule_depth.read(GATE_E).splitlines())
    if listed not in (0, len(olds)):
        print(f"gate E lists {listed} of the {len(olds)} retired cells: the verdicts differ")
        return 1
    beside = os.path.join(d, new + "__was.loft")    # a cell that stood under the merged one's name
    try:
        if was:
            with open(beside, "w", encoding="utf-8") as fh:
                fh.write(was)
        if not proves_as_much(os.path.join(d, new + ".loft"), old_paths + ([beside] if was else []), message):
            return 1
    finally:
        if os.path.exists(beside):
            os.remove(beside)
    before = features()
    _git(["rm", "-q"] + [o + ".loft" for o in olds], d)
    _git(["add", new + ".loft"], d)
    after = features()
    if before != after:
        restore()
        # Unstage the new cell too: left staged, it reads as another land's change and blocks
        # the next one (the cell itself stays in the working tree, to be fixed and landed again).
        _git(["restore", "--staged", "--", new + ".loft"], d)
        print(f"the rule's features moved {len(before)} -> {len(after)}: "
              f"lost {sorted(before - after) or 'nothing'}, gained {sorted(after - before) or 'nothing'}\n"
              "  a `defect#N` is a `loft#N` the merged header (its first 40 lines) no longer names; an "
              "axis value is a case the merged cell no longer reaches")
        return 1
    loft_repointed = repoint()
    trailer = "\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
    _git(["commit", "-q", "-m", message + trailer], suite)
    _git(["push", "-q", "origin", "HEAD:main"], suite)
    head = _git(["rev-parse", "HEAD"], suite).strip()
    rows_path = GATE_E
    lines = open(rows_path, encoding="utf-8").read().split("\n")
    ends = tuple(f"/{chapter_dir}/{o}.loft" for o in olds)
    rows = [l for l in lines if l.endswith(ends)]
    lines = [l for l in lines if l not in rows]
    # The merged cell may keep one input's name (a patch receipt is tied to it): then it was a
    # program of the corpus already, its own row (if any) stays, and every retired cell leaves.
    existed = subprocess.run(["git", "cat-file", "-e", f"HEAD~1:rules/{chapter_dir}/{new}.loft"],
                             cwd=suite, capture_output=True).returncode == 0
    gone = len(olds) if existed else len(olds) - 1
    # A refusal file (a file-level `@EXPECT_ERROR`) is a program the Rust front end refuses, and
    # gate E counts only the programs it accepts ("N the Rust front end refuses" stand apart), so
    # retiring refusal cells moves none of its counts.
    new_text = open(os.path.join(d, new + ".loft"), encoding="utf-8").read()
    if not rows and re.search(r"(?m)^// @EXPECT_ERROR: ", new_text) and "fn main()" not in new_text.split("@EXPECT_ERROR")[0]:
        gone = 0
    own = f"loft-suite/rules/{chapter_dir}/{new}.loft"
    if rows and not any(l.endswith("\t" + own) for l in lines):
        verdict = rows[0].split("\t")[1]
        row = f"elab\t{verdict}\t{own}"
        idx = [i for i, l in enumerate(lines) if l.startswith("elab\t")]
        lines.insert(next((i for i in idx if lines[i].split("\t", 2)[2] > row.split("\t", 2)[2]), idx[-1] + 1), row)
    text = "\n".join(lines)
    m = re.search(r"agree\t(\d+)\tof\t(\d+)", text)
    agree = int(m.group(1)) - (0 if rows else gone)
    text = text.replace(m.group(0), f"agree\t{agree}\tof\t{int(m.group(2)) - gone}")
    text = re.sub(r"(?m)^suite\t[0-9a-f]{40}$", "suite\t" + head, text)
    open(rows_path, "w", encoding="utf-8").write(text)
    open(os.path.join(ROOT, "tests", "loft-suite.pin"), "w", encoding="utf-8").write(head + "\n")
    own_paths = ["tests/loft-suite.pin", "selfhost/front/elab_gate.baseline.tsv"] + loft_repointed
    _git(["add", "--"] + own_paths, ROOT)
    # Only this land's own paths: anything else staged meanwhile (a fix staged while a land runs
    # in the background) is not this commit's — it once rode into a pin commit under its message.
    _git(["commit", "-q", "-m", f"Suite pin {head[:7]}: {message.splitlines()[0]}" + trailer, "--"]
         + own_paths, ROOT)
    print(f"landed: suite {head[:7]}, features {len(after)}, gate E {m.group(0).replace(chr(9), ' ')} -> agree {agree}")
    return 0


def rel(p):
    """A cell's place: `suite:rules/<chapter>/<rule>/<file>` for the language suite, else the
    path under this tree."""
    full = os.path.normpath(rule_depth.abs_path(p))
    suite = os.environ.get("LOFT_SUITE_DIR") or os.path.join(os.path.dirname(ROOT), "loft-suite")
    suite = os.path.normpath(os.path.abspath(suite))
    if full.startswith(suite + os.sep):
        return "suite:" + os.path.relpath(full, suite)
    return os.path.relpath(full, ROOT)


def init():
    rows = read_ledger()
    chapters = defined()
    added = 0
    for tag, ch in chapters.items():
        if tag not in rows:
            rows[tag] = [tag, ch, "todo", "", "", ""]
            added += 1
    gone = [t for t in rows if t not in chapters]
    for t in gone:
        del rows[t]
    write_ledger(rows)
    print(f"ledger: {len(rows)} rules ({added} added, {len(gone)} no longer defined)")
    return 0


def status():
    rows = read_ledger()
    if not rows:
        print("no ledger yet: scripts/suite_curate.py init")
        return 1
    by_state = collections.Counter(r[2] for r in rows.values())
    done = len(rows) - by_state.get("todo", 0)
    print(f"{done} of {len(rows)} rules worked through — " +
          ", ".join(f"{n} {s}" for s, n in sorted(by_state.items())))
    per = collections.defaultdict(lambda: [0, 0])
    for r in rows.values():
        per[r[1]][1] += 1
        if r[2] != "todo":
            per[r[1]][0] += 1
    for ch, (d, n) in sorted(per.items()):
        if 0 < d < n:
            print(f"  {ch:<14} {d}/{n}")
    g = grown(rows)
    if g:
        print(f"grown since their pass: {len(g)} rules, +{sum(x[0] for x in g)} citing files "
              "(back in the queue; `next` takes them after the todo rules)")
        for added, t, then, now in g[:10]:
            print(f"  @FR-{t:<26} {then:>4} -> {now:<4} {rows[t][1]}")
    queue = [t for t in order(rows) if rows[t][2] == "todo"] + [x[1] for x in g]
    if queue:
        print(f"next: @FR-{queue[0]} ({rows[queue[0]][1]})")
    return 0


def nxt(n):
    rows = read_ledger()
    todo = [t for t in order(rows) if rows[t][2] == "todo"]
    for t in todo[:n]:
        print(f"@FR-{t:<28} {rows[t][1]:<14} {len(cells_of(t))} cell(s)")
    for added, t, then, now in grown(rows)[:max(0, n - len(todo))]:
        print(f"@FR-{t:<28} {rows[t][1]:<14} {now} cell(s), {then} when curated (+{added})")
    return 0


# ---- the programs no rule claims ----

UNCITED_BASELINE = os.path.join(ROOT, "index", "uncited_tests.baseline")


def program_homes():
    """The in-tree homes of loft test programs, by name: each program in them should name the
    rule it tests (the language suite's cells live under their rule, and are curated there)."""
    return {
        "tests/scripts": os.path.join(ROOT, "tests", "scripts"),
        "tests/docs": os.path.join(ROOT, "tests", "docs"),
        "selfhost/front/cells": os.path.join(ROOT, "selfhost", "front", "cells"),
    }


def uncited_programs():
    """{home: [path]} — the programs in each home that cite no `@FR-` rule."""
    homes = {h: d for h, d in program_homes().items() if os.path.isdir(d)}
    cited = set()
    for where in rule_tags.citations_in(list(homes.values()), [".loft"]).values():
        cited |= {os.path.normpath(rule_depth.abs_path(f)) for f, _ in where}
    out = {}
    for h, d in homes.items():
        out[h] = []
        for name in sorted(os.listdir(d)):
            path = os.path.normpath(os.path.join(d, name))
            # A program is a FILE: a run leaves a `.loft/` cache directory beside the programs.
            if name.endswith(".loft") and os.path.isfile(path) and path not in cited:
                out[h].append(path)
    return out


def read_uncited_baseline():
    base = {}
    if os.path.exists(UNCITED_BASELINE):
        for line in open(UNCITED_BASELINE, encoding="utf-8"):
            if line.startswith("#") or not line.strip():
                continue
            h, n = line.rstrip("\n").split("\t")
            base[h] = int(n)
    return base


def uncited(args):
    found = uncited_programs()
    if "--write-baseline" in args:
        with open(UNCITED_BASELINE, "w", encoding="utf-8") as out:
            out.write("# Test programs that cite no @FR- rule, per home (scripts/suite_curate.py uncited).\n"
                      "# A ratchet: a home may hold fewer, never more.  Lower a number in the commit that\n"
                      "# makes a program name its rule, or moves it to the suite's attic.\n")
            for h, paths in found.items():
                out.write(f"{h}\t{len(paths)}\n")
        print(f"wrote {os.path.relpath(UNCITED_BASELINE, ROOT)}")
        return 0
    base = read_uncited_baseline()
    worse = []
    for h, paths in found.items():
        total = len([n for n in os.listdir(program_homes()[h])
                     if n.endswith(".loft") and os.path.isfile(os.path.join(program_homes()[h], n))])
        b = base.get(h)
        mark = "" if b is None else f"   (baseline {b})"
        print(f"{h:<22} {len(paths):>4} of {total} cite no rule{mark}")
        if b is not None and len(paths) > b:
            worse.append(h)
        elif b is not None and len(paths) < b:
            print(f"  progress: lower its baseline to {len(paths)} (uncited --write-baseline)")
        if "--list" in args:
            for p in paths:
                print(f"    {rel(p)}")
    if "--check" in args and worse:
        print("\nmore programs cite no rule than the baseline allows, in: " + ", ".join(worse) +
              "\nNo test runs without a link to a rule: a new test program names the rule it tests\n"
              "(`@FR-<Rule>` in its header; `suite_curate.py attribute` gives the lead), and a test of a\n"
              "language rule belongs in the suite under that rule.")
        return 1
    return 0


# ---- where an uncited program fits ----

def rules_by_file():
    """{normalised path: {rule}} — every rule each guard file cites, plus the rule a suite cell
    sits under (`rules/<chapter>/<Rule>/`)."""
    out = collections.defaultdict(set)
    for tag, where in guard().items():
        for f, _ in where:
            out[os.path.normpath(rule_depth.abs_path(f))].add(tag)
    defined_rules = set(defined())
    for p in corpus_programs():
        parts = p.split(os.sep)
        if "rules" in parts:
            i = len(parts) - 1 - parts[::-1].index("rules")
            if i + 2 < len(parts) and parts[i + 2] in defined_rules:
                out[p].add(parts[i + 2])
    return out


ATTRIBUTION = os.path.join(ROOT, "index", "attribution.tsv")
VERDICTS = ("link", "new-rule", "attic")


def read_verdicts():
    out = {}
    if os.path.exists(ATTRIBUTION):
        for line in open(ATTRIBUTION, encoding="utf-8"):
            if line.startswith("#") or not line.strip():
                continue
            f = line.rstrip("\n").split("\t")
            f += [""] * (5 - len(f))
            out[f[0]] = f
    return out


def write_verdicts(rows):
    with open(ATTRIBUTION, "w", encoding="utf-8") as out:
        out.write("# What reading each test program that cited no rule found (scripts/suite_curate.py verdict;\n"
                  "# TESTING.md § Curating the suite).  link: it tests these rules; new-rule: it describes\n"
                  "# behaviour no rule states yet; attic: read, no rule describes it — only these move.\n"
                  "# program\tverdict\trules\tdate\tnote\n")
        for k in sorted(rows):
            out.write("\t".join(rows[k]) + "\n")


def verdict(args):
    if len(args) < 3 or args[1] not in VERDICTS:
        print("verdict <program> link <Rule>… <why> | new-rule <Name> <why> | attic <why>")
        return 2
    program, kind = rel(os.path.abspath(args[0])) if os.path.exists(args[0]) else args[0], args[1]
    rest = args[2:]
    known = set(defined())
    rules = []
    if kind == "link":
        while rest and rest[0].removeprefix("@FR-") in known:
            rules.append(rest.pop(0).removeprefix("@FR-"))
        if not rules:
            print("link names at least one defined rule (rule_tags.py list)")
            return 2
    elif kind == "new-rule":
        rules = [rest.pop(0)] if rest else []
    note = " ".join(rest).replace("\t", " ")
    if not note:
        print("a verdict says WHY: what the program checks, against which rule text")
        return 2
    rows = read_verdicts()
    rows[program] = [program, kind, ",".join(rules), datetime.date.today().isoformat(), note]
    write_verdicts(rows)
    print(f"{program}: {kind} {' '.join(rules)}")
    return 0


def verdicts_status():
    rows = read_verdicts()
    found = uncited_programs()
    for h, paths in found.items():
        done = collections.Counter(rows[rel(p)][1] for p in paths if rel(p) in rows)
        open_ = len(paths) - sum(done.values())
        print(f"{h:<22} {len(paths):>4} cite no rule: {open_} not read yet"
              + "".join(f", {n} {k}" for k, n in sorted(done.items())))
    return 0


def fix_rules(path):
    """The rules the fix of a defect's regression cites: for `<issue>-…`, the `@FR-` tags on the
    lines added by the commits that carry a `Fixes #<issue>` trailer — not merges, not joins, and
    not a commit citing more than a dozen rules (a sweep says nothing about one defect)."""
    m = re.match(r"^(\d{3,4})[a-z]?-", os.path.basename(path))
    if not m:
        return set()
    n = m.group(1)
    log = subprocess.run(["git", "log", "--all", "--no-merges", "-E", f"--grep=Fixes:? #{n}([^0-9]|$)",
                          "--format=%H%x09%s"], cwd=ROOT, capture_output=True, text=True).stdout
    known = set(defined())
    tags = set()
    for line in log.split("\n"):
        if not line.strip() or "\t" not in line:
            continue
        sha, subject = line.split("\t", 1)
        if subject.startswith("Join"):
            continue
        diff = subprocess.run(["git", "show", "--format=", sha, "--", "src", "default", "doc/claude/formal"],
                              cwd=ROOT, capture_output=True, text=True).stdout
        mine = set()
        for d in diff.split("\n"):
            if d.startswith("+") and not d.startswith("+++"):
                mine |= set(re.findall(r"@FR-([A-Za-z][A-Za-z0-9-]*[A-Za-z0-9])", d))
        mine &= known
        if len(mine) <= 12:
            tags |= mine
    return tags


def attribute(args):
    """For each program that cites no rule, the rules most likely to be its: each rule-citing
    program scores by the share of the uncited program's 5-token windows it holds, and a rule
    scores the best of its programs.  A LEAD: the link is made by reading the program against
    the rule's formal text, then naming it (`@FR-<Rule>` in the header) — or the program moves
    to the attic."""
    home = args[args.index("--home") + 1] if "--home" in args else None
    tsv = "--tsv" in args
    by_file = rules_by_file()
    cited = [p for p in by_file if p.endswith(".loft") and os.path.exists(p)]
    sh = {p: shingles(p) for p in cited}
    index = collections.defaultdict(set)
    for p, s in sh.items():
        for x in s:
            index[x].add(p)
    found = uncited_programs()
    read = read_verdicts()
    found = {h: [p for p in ps if rel(p) not in read] for h, ps in found.items()}
    if tsv:
        print("program\tbest_rule\tscore\tevidence\tother_rules\tfix_rules")
    strong = weak = 0
    for h, paths in found.items():
        if home and h != home:
            continue
        if not tsv:
            print(f"== {h}: {len(paths)} program(s) cite no rule")
        for p in paths:
            mine = shingles(p)
            hits = collections.Counter()
            for x in mine:
                for q in index.get(x, ()):
                    hits[q] += 1
            score = {}
            for q, n in hits.items():
                share = n / max(1, len(mine))
                for r in by_file[q]:
                    if share > score.get(r, (0, ""))[0]:
                        score[r] = (share, q)
            ranked = sorted(score.items(), key=lambda kv: -kv[1][0])[:3]
            fixed = sorted(fix_rules(p))
            if (ranked and ranked[0][1][0] >= 0.3) or fixed:
                strong += 1
            else:
                weak += 1
            if tsv:
                best = ranked[0] if ranked else ("", (0, ""))
                print(f"{rel(p)}\t{best[0]}\t{best[1][0]:.2f}\t{rel(best[1][1]) if best[1][1] else ''}\t"
                      + ",".join(f"{r}:{v[0]:.2f}" for r, v in ranked[1:]) + "\t" + ",".join(fixed))
            else:
                lead = ", ".join(f"@FR-{r} {v[0]:.0%}" for r, v in ranked) or "no lead"
                print(f"  {rel(p)}\n      {lead}" + (f"   (via {rel(ranked[0][1][1])})" if ranked else ""))
                if fixed:
                    print(f"      its fix cites: {', '.join('@FR-' + t for t in fixed)}")
    if not tsv:
        print(f"\n{strong} with a lead (30% shared code or more, or a fix that cites rules); {weak} "
              "without — read every one before its verdict (`verdict`); only `attic` moves")
    return 0


# ---- programs whose code sits inside another program ----

TOKEN = re.compile(r'"(?:\\.|[^"\\])*"|[A-Za-z_][A-Za-z0-9_]*|\d+(?:\.\d+)?|==|!=|<=|>=|->|=>|\?\?|&&|\|\||\S')


def shingles(path, k=5):
    try:
        src = open(path, encoding="utf-8", errors="replace").read()
    except OSError:
        return set()
    toks = TOKEN.findall(re.sub(r"//[^\n]*", "", src))
    return {tuple(toks[i:i + k]) for i in range(max(0, len(toks) - k + 1))}


def corpus_programs():
    """Every loft test program the curation weighs: the suite's rule cells and attic, and the
    in-tree program homes."""
    suite = os.environ.get("LOFT_SUITE_DIR") or os.path.join(os.path.dirname(ROOT), "loft-suite")
    dirs = [os.path.join(suite, "rules"), os.path.join(suite, "attic")] + list(program_homes().values())
    out = []
    for d in dirs:
        for dirpath, _dirs, files in os.walk(d):
            out += [os.path.normpath(os.path.join(dirpath, f)) for f in files if f.endswith(".loft")]
    return sorted(set(out))


def gate_e_refused():
    """The programs gate E does not agree on as a whole (its baseline's `elab` layer)."""
    out = set()
    if os.path.exists(GATE_E):
        for line in open(GATE_E, encoding="utf-8"):
            p = line.rstrip("\n").split("\t")
            if len(p) == 3 and p[0] == "elab":
                out.add(p[2].split("::")[0])
    return out


EXPECTS = re.compile(r"@EXPECT_ERROR|@EXPECT_FAIL|@EXPECT_WARNING")
CITES_ORDER = re.compile(r"@FR-F-Order(?![A-Za-z0-9-])")


def declarations(code):
    """The top-level items of a program, in their order, each with its white space evened out."""
    code = re.sub(r"(?m)//[^\n]*", "", code)
    return [" ".join(p.split()) for p in re.split(r"(?m)^(?=[A-Za-z#])", code) if p.strip()]


def helper(text):
    """A file that others `use`: it runs nothing and expects nothing by itself."""
    return not re.search(r"(?m)^\s*(?:pub )?fn (?:main|test_\w*)\s*\(", text) and not EXPECTS.search(text)


def apart(p, q):
    """Why `p` stands beside `q` on purpose, however much code they share; None: a real candidate."""
    a, b = (rule_depth.read(x) for x in (p, q))
    if helper(a):
        return "a file that others use, no test"
    if bool(EXPECTS.search(a)) != bool(EXPECTS.search(b)):
        return "one expects a refusal, a warning or a failure"
    if run_as(p) != run_as(q):
        return "run with other switches, limits or arguments"
    if CITES_ORDER.search(a) and CITES_ORDER.search(b):
        x, y = declarations(a), declarations(b)
        if [d for d in x if d in y] != [d for d in y if d in x]:
            return "the order of the declarations is what they test"
    return None


def overlaps(rule=None, minimum=0.6):
    """[(share, program, the one that holds it, why they are apart or None)], most first; and the
    number of programs weighed.  `rule`: its cells only, held against every program."""
    global _SHINGLES
    if _SHINGLES is None:
        sh = {p: shingles(p) for p in corpus_programs()}
        index = collections.defaultdict(set)
        for p, s in sh.items():
            for x in s:
                index[x].add(p)
        _SHINGLES = sh, index
    sh, index = _SHINGLES
    subjects = sh
    if rule:
        subjects = [os.path.normpath(rule_depth.abs_path(c)) for c in cells_of(rule) if c.endswith(".loft")]
    rows = []
    for p in subjects:
        mine = sh.get(p) or shingles(p)
        if len(mine) < 8:
            continue
        hits = collections.Counter()
        for x in mine:
            hits.update(index.get(x, ()))
        hits.pop(p, None)
        close = sorted(((q, n) for q, n in hits.items() if n / len(mine) >= minimum), key=lambda h: (-h[1], h[0]))
        if not close:
            continue
        # The closest one it could be folded into, before a closer one it stands apart from.
        q, n = next(((q, n) for q, n in close if apart(p, q) is None), close[0])
        rows.append((n / len(mine), p, q, apart(p, q)))
    return sorted(rows, key=lambda r: (-r[0], rel(r[1]))), len(sh)


_SHINGLES = None


def show_overlaps(rows, everything=False):
    refused = gate_e_refused()
    for share, p, q, why in rows:
        if why and not everything:
            continue
        passes = not any(r.endswith(rel(q).removeprefix("suite:")) or rel(q) == r for r in refused)
        notes = ([] if passes else ["gate E refuses it"]) + ([f"apart: {why}"] if why else [])
        print(f"  {share:4.0%}  {rel(p)}\n          inside {rel(q)}" + (f"  ({'; '.join(notes)})" if notes else ""))


def dups(args):
    """A program whose code is mostly inside another — the share of its 5-token windows that
    other program holds (`--min`, default 0.6) — is a fold or retire candidate: read the part it
    does NOT share before deciding.  `gate E refuses it` marks a larger program the self-host gate
    does not compile whole, so folding into it loses there."""
    minimum = 0.6
    if "--min" in args:
        minimum = float(args[args.index("--min") + 1])
    rule = next((a.removeprefix("@FR-") for a in args if not a.startswith("--")
                 and not re.fullmatch(r"[0-9.]+", a)), None)
    rows, total = overlaps(rule, minimum)
    why = collections.Counter(r[3] for r in rows)
    scope = f"@FR-{rule}'s cells" if rule else f"{total} programs"
    print(f"{why.pop(None, 0)} of {scope} have >= {minimum:.0%} of their code inside another program"
          + (f"; {sum(why.values())} more stand apart on purpose:" if why else ""))
    for reason, n in why.most_common():
        print(f"  {n:4}  {reason}")
    show_overlaps(rows, "--all" in args)
    return 0


def week(only):
    """The pick of the week, ready to work on."""
    picks = [only] if only else [g[1] for g in grown(read_ledger())[:WEEK_PASSES]]
    if not picks:
        print("no rule has grown since its pass: nothing is left for this week")
    for tag in picks:
        if tag not in defined():
            print(f"no rule @FR-{tag}")
            return 1
        parts = parts_of(tag)
        left = sum(map(len, parts.values()))
        cells, note = None, ""
        rows = [r for r in overlaps(tag)[0] if r[3] is None]
        if len(cells_of(tag)) > PART_CELLS and left:
            # The part with most cells inside another program first, then the largest; small ones
            # join it up to what one pass can read.
            inside = {os.path.normpath(p) for _, p, _, _ in rows}
            weight = {n: sum(os.path.normpath(rule_depth.abs_path(c)) in inside for c in cs) for n, cs in parts.items()}
            names, cells = [], []
            for name, more in sorted(parts.items(), key=lambda p: (-weight[p[0]], -len(p[1]), p[0])):
                if not names or len(cells) + len(more) <= PART_CELLS:
                    names, cells = names + [name], cells + more
            if len(names) == 1:
                cells = cells[:PART_CELLS]
            note = f" --part {','.join(names)}"
            print(f"── @FR-{tag}, the part with {', '.join(names)}: {len(cells)} of the {left} cells not read yet")
            mine = {os.path.normpath(rule_depth.abs_path(c)) for c in cells}
            rows = [r for r in rows if r[1] in mine]
        else:
            print(f"── @FR-{tag}, whole: {len(cells_of(tag))} cells")
        print(f"  {len(rows)} of these sit mostly inside another program" + (":" if rows else ""))
        show_overlaps(rows)
        plan(tag, cells)
        print(f"  when it is done:  scripts/suite_curate.py done {tag}{note} '<what was kept, combined, retired>'\n")
    return 0


def done_part(tag, part, note):
    """Record a part as read: its cells as they stand after the work, a combined one included."""
    if tag not in read_ledger():
        print(f"no ledger row for {tag} (init first)")
        return 1
    parts = parts_of(tag)
    names = part.split(",")
    unknown = [n for n in names if n not in parts]
    if unknown or not note.strip():
        print(f"@FR-{tag} has no unread part {', '.join(unknown)}; it has: {', '.join(sorted(parts)) or 'none'}"
              if unknown else "say what was kept, combined and retired")
        return 1
    cells = [c for n in names for c in parts[n]]
    if len(names) == 1:
        cells = cells[:PART_CELLS]
    text = rule_depth.read(PARTS) if os.path.exists(PARTS) else PARTS_HEAD
    with open(PARTS, "w", encoding="utf-8") as out:
        out.write(text + "\t".join((tag, datetime.date.today().isoformat(), part, " ".join(note.split()),
                                    " ".join(sorted(rel(c) for c in cells)))) + "\n")
    left = sum(map(len, parts_of(tag).values()))
    print(f"@FR-{tag} with {part}: {len(cells)} cells read, " +
          (f"{left} left" if left else f"none left: close the rule with `done {tag} '<note>'`"))
    return 0


def done(tag, note, structural=False):
    rows = read_ledger()
    if tag not in rows:
        print(f"no ledger row for {tag} (init first)")
        return 1
    cells = cells_of(tag)
    n = len(cells)
    in_suite = [c for c in cells if c.startswith("suite:") or "/rules/" in c or c.startswith("rules/")]
    if structural and not note.strip():
        print(f"@FR-{tag}: --structural needs the reason no program can observe the rule")
        return 1
    if n and not in_suite and not structural:
        # Guarded only outside the language suite (a Rust test, a source comment): the owner's
        # rule is a first suite cell from the formal text, or a note that says why none can be.
        print(f"  note  no SUITE cell cites @FR-{tag} ({n} citing file(s), none a cell): write its "
              "first cell from the formal text, or say in the note why a program cannot observe it")
    rows[tag][2] = "structural" if structural else "needs-cell" if n == 0 else "curated"
    rows[tag][3] = str(n)
    rows[tag][4] = datetime.date.today().isoformat()
    rows[tag][5] = note.replace("\t", " ")
    write_ledger(rows)
    print(f"@FR-{tag}: {rows[tag][2]} with {n} cell(s)")
    return 0


def main():
    a = sys.argv[1:]
    if not a or a[0] in ("-h", "--help"):
        print(__doc__)
        return 0
    cmd = a[0]
    tag = a[1].removeprefix("@FR-") if len(a) > 1 else ""
    if cmd == "init":
        return init()
    if cmd == "status":
        return status()
    if cmd == "uncited":
        return uncited(a[1:])
    if cmd == "dups":
        return dups(a[1:])
    if cmd == "attribute":
        return attribute(a[1:])
    if cmd == "verdict" and len(a) > 1:
        return verdict(a[1:])
    if cmd == "verdicts":
        return verdicts_status()
    if cmd == "next":
        return nxt(int(a[1]) if len(a) > 1 else 3)
    if cmd == "week":
        return week(tag)
    if cmd == "plan" and tag:
        return plan(tag)
    if cmd == "verify" and len(a) > 1:
        return verify(a[1:])
    if cmd == "vacuity" and len(a) > 1:
        return vacuity(a[1:])
    if cmd == "switches" and len(a) > 1:
        return switches(a[1:])
    if cmd == "land" and len(a) > 5:
        # land <rule> <chapter/rule-dir> <new-stem> <message-file | message text> <old-stem>…
        msg = open(a[4], encoding="utf-8").read() if os.path.isfile(a[4]) else a[4]
        return land(a[1].removeprefix("@FR-"), a[2], a[3], a[5:], msg.strip())
    if cmd == "merge" and len(a) > 4:
        return merge(a[1], a[2], a[3:])
    if cmd == "related" and tag and len(a) > 2:
        return related(tag, a[2])
    if cmd == "done" and tag:
        if len(a) > 2 and a[2] == "--structural":
            return done(tag, " ".join(a[3:]), structural=True)
        if len(a) > 3 and a[2] == "--part":
            return done_part(tag, a[3], " ".join(a[4:]))
        return done(tag, " ".join(a[2:]))
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
