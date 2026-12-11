<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 246 — The port carries its own citations, and stops pointing into the Rust source

## Status

Open — the baseline is measured ([`probes/port_cites.py`](probes/port_cites.py)), no phase is
built.  Tracked as [@PLN246](https://github.com/loft-lang/plans/issues/246).

## Goal

Every function of the loft-in-loft port (`selfhost/src`, `lib/loft_*`) cites, at the site, what
its code answers to today — the formal rule, the design decision, the feature, the doc — and no
comment in the port names a Rust source file.  The Rust function it was written from is the
list of candidates, not the answer: a citation is carried only when it is about the current
code.

## Why

The source says what the code does; the reason lives outside it, in `doc/claude/formal/`, the
decision register, the feature catalogue and the issue tracker, and a comment's job is to point
there.  The port points somewhere else: at the Rust function it was transcribed from
(`// port: scan_set.rs fn scan_set`).  The Rust source is a reference today and retires as the
source of truth, so that pointer is a reference that ends with it — and the citations the Rust
function carries are reached only through it.

The checkers that read citations do not read the port at all:

| checker | reads | the port |
|---|---|---|
| `scripts/rule_tags.py` (`sites`, `check`, `coverage`) | `src/`, `default/` | not read |
| `scripts/feature_coverage.sh`, `feature_hygiene.sh` | `src/`, `default/`, `tools/` | not read |

So a port citation is checked by nothing.  One that names no rule sits in the tree now:
`@FR-R-char_walk::CharWalk` (`lib/loft_ir/src/lower.loft`, three sites) is a Rust path wearing
a rule's prefix.

## Effort + design

- **Effort:** MH — the instrument and the checkers are S; the catch-up is one reading per candidate, and
  wide (about 1,500 candidates among the marked functions, over 300 files).
- **Design:** ~ — the validation is built as a probe; the questions under § Open design
  questions are the owner's.

## Baseline

Measured on main @ 7d213fce5 (2026-12-11) by
`python3 doc/claude/plans/246-port-rule-citations/probes/port_cites.py`:

- 1,541 `// port:` markers; 25 in a spelling the probe cannot parse, 50 naming a Rust function
  that no longer exists under that name.
- 2,338 port lines in 298 files name a `.rs` file (the markers and about 800 others, most in
  file headers).
- The markers name 1,430 distinct Rust functions.

Per kind of citation — **sites** is every comment in the tree, **marked** is the Rust functions
a marker names:

| kind | src sites | port sites | distinct src / port | marked fns citing | port lacks one | carried | missing |
|---|---|---|---|---|---|---|---|
| rule, `@FR-<Rule>` | 6,551 | 1,650 | 623 / 368 | 393 | 321 | 213 | 582 |
| rule, unprefixed `` `(Rule)` `` | 1,517 | 201 | 307 / 95 | 121 | 110 | 45 | 190 |
| decision, `@C<n>` | 850 | 90 | 133 / 36 | 38 | 33 | 9 | 44 |
| feature, `@F<n>` / `@I<n>` | 584 | 9 | 89 / 7 | 6 | 5 | 1 | 5 |
| issue, `loft#<n>` | 5,069 | 546 | 1,389 / 302 | 346 | 303 | 157 | 698 |
| doc, `NAME.md` | 573 | 10 | 150 / 8 | 33 | 32 | 2 | 34 |
| guard, a `tests/…` path | 172 | 0 | 89 / 0 | 7 | 7 | 0 | 8 |
| diagnostic code | 112 | 1 | 17 / 1 | 15 | 15 | 0 | 17 |
| *(census)* plan tag `@PLN` / `@PLAN` / `@P` | 4,008 | 456 | 205 / 52 | 133 | 121 | 25 | 196 |
| *(census)* `LOFT_*` switch name | 2,468 | 210 | 1,195 / 161 | 102 | 96 | 11 | 168 |

Three things the table says:

1. **The marker comparison reaches a small part of the gap.**  The markers name 1,430 of about
   18,400 Rust functions.  For rules that is 795 of 6,551 citations; for decisions 53 of 850;
   for features 6 of 584.  The marked comparison is the exact check, but most of the catch-up
   is in code no marker names, and needs the second measure (P3).
2. **Features and docs are cited per file, not per function.**  A file's header carries its
   `@F` / `@I` tags and its home doc.  A function-level check does not see them; a file-level
   one does.
3. **A third of the port's functions already cite a rule under its old spelling** — the
   unprefixed `` `(B-Scope)` ``, which `rule_tags.py` does not count.  The probe lets either
   spelling answer the other; the catch-up writes `@FR-`.

## What is carried, and what is not

**A citation in the Rust is a candidate, judged before it is carried.**  Some are there for
historical reasons — the issue that once led to a line, a phase of a finished plan, a rule the
code stopped enforcing when it was reshaped — and say nothing about the code as it stands.
Copying those would move the history into the port under a fresh date.  So each candidate gets
one of two verdicts, and both lower the same count:

- **Live — carried.**  Delete the citation and the code would lose its reason: the rule this
  branch enforces, the decision that picked this shape, the feature the function implements.
  It is written at the port function.
- **Historical — removed from the Rust.**  The citation is about how the line came to be.  It
  is deleted from the Rust comment in the same commit, so the instrument has nothing left to
  ask for and the verdict is one a reviewer reads in the diff.  Where the history is worth
  keeping it already has a home: the issue, the commit, a `-history.md` companion.

The test for a rule: does this function's code, as it reads now, enforce or rely on the rule's
text in `doc/claude/formal/`?  For an issue: does a rule or a doc now state the property the
issue was about?  If yes, the rule is cited and the issue number is history.  An issue is live
only while it is the one place the property is written down — and that is a rule still to be
written, not a citation to keep.

A verdict is a reading of the code, not of the comment, so the catch-up is not a script's job:
the instrument lists the candidates and counts what is left, a reader decides each one.

- **Carried, when live:** a rule, a decision, a feature tag, an issue that explains the code, a doc and
  its section, the guard that tests the function, a diagnostic code the function raises.  Each
  is a pointer a reader follows to the reason ([DOC_CONTRACT.md](../../DOC_CONTRACT.md),
  `doc-quality` § Stamp or pointer).
- **Not carried as an obligation:** a plan tag that only says when a line was written (a
  stamp), and a `LOFT_*` switch name — the port has the switch or it does not, and naming it
  in a comment is not a citation.  Both stay in the table so the choice can be re-read (Q3).
- **Removed from the port:** the `// port:` marker and every other `.rs` name, once the function under it
  carries what the Rust function cites.  What follows the marker's dash — the sentence saying
  what the function does or answers — stays as the comment.

## Sub-arcs

| Item | What it builds | Verify — what goes red if it is done wrong | Status |
|---|---|---|---|
| **P0 — the instrument** | The probe graduates to `scripts/port_citations.py`: the table above, each candidate with what a script can know about it (the rule still exists in `formal/`; the issue is closed and the function also cites a rule; the plan is finished), `--against REF` (exit 1 when a kind's `missing` rises or a new `.rs` name appears in the port), `--sites <fn>` for one function's owed citations, and a shrink-only pin file.  Wired into `make ci` beside the loft-in-loft ratchet. | A planted marker over a function lacking its Rust twin's rule raises `missing` by one; a planted `.rs` name in a port comment fails `--against`.  Both recorded as the guard's `@falsified-at`. | Open |
| **P1 — the checkers read the port** | `rule_tags.py` scans `selfhost/src` and `lib/loft_*` (`CITE_DIRS`), so `sites <tag>` lists the port's sites and `check` resolves every port citation; `feature_coverage.sh` and `feature_hygiene.sh` list the port's files. | `rule_tags.py check` goes red on `@FR-R-char_walk::CharWalk` before it is corrected; `sites B-Copy` lists port sites; the feature coverage count rises by the port's untagged files, which become the pin P3 lowers. | Open |
| **P2 — the marked functions** | For each Rust function a marker names, every citation it carries is judged (§ What is carried): a live one is written at the port function, a historical one is deleted from the Rust.  One port subsystem per batch, largest gap first: the scope pass (`scope_*.loft`), the elaborator (`el_*.loft`), the IR and optimiser libraries, the two generators. | P0's `missing` falls by the batch's count and never rises; the commit names how many were carried and how many removed, and a batch that carried every candidate is re-read — no subsystem has none that are historical.  `rule_tags.py check` stays clean; `lil_check.py` on the batch's files reads as before (a comment-only change emits the same bytecode and C). | Open |
| **P3 — the functions no marker names** | The second measure: per rule, decision and feature, the Rust sites against the port sites, scoped to the Rust the port mirrors (Q4).  A rule with Rust sites and no port site is placed at the port function that enforces it, or recorded as out of the port's scope with the reason.  File headers gain their `@F` / `@I` tags and home doc. | `rule_tags.py coverage` over the port alone names no rule the mirrored Rust cites and the port does not; the feature coverage pin from P1 reaches zero. | Open |
| **P4 — the pointers into the Rust go** | Each marker whose function owes nothing is deleted, its description kept; file headers that say "`x.rs` transcribed" say what the file does.  The 50 dangling markers and 25 unparsed ones go first — they resolve to nothing now. | A guard in `tests/doc_hygiene.rs` pins the count of port lines naming a `.rs` file, shrink-only, to zero at the end.  `--against` refuses a marker deleted while its function still owes a citation. | Open |
| **P5 — what only the Rust says** | A census of the Rust comment prose that is no citation and has no home outside the source: a sample of functions per subsystem, each paragraph classed as *stated by a rule or doc*, *restates the code*, or *said only here*.  The third class is routed to its home — a formal rule's text, a decision, a reference doc — before the Rust retires. | The census is a table with a count per class and the sampled sites; a second reader re-classing a tenth of it agrees.  The routing is its own phases, cut once the count is known. | Open |

## Phase ordering

1. **P0 then P1.**  Nothing is edited in the port before a count can go red, and before the
   checkers see what is written there.
2. **P2 by subsystem**, each batch its own commit with the pin lowered in it.  The scope pass
   first: it holds the densest gaps (`scope_capture_adoption.loft`, `scope_scan_set.loft`,
   `scope_free_vars.loft`).
3. **P3 beside P2**, not after it: a rule placed by P3 in an unmarked function is one P2 does
   not have to guess at.
4. **P4 last per file** — the marker is the instrument P2 reads, so it goes only when its
   count is zero.
5. **P5 can start at any point**; it reads the Rust, not the port.

## Open design questions

1. **A Rust function written as several port functions.**  The probe counts the Rust function
   once, against the union of what its port functions cite.  Does each piece cite only the
   rules its own lines enforce (the probe's reading), or does every piece carry the whole set?
2. **Issues with no rule behind them.**  `loft#<n>` is the largest set of candidates (698
   among marked functions), and by the test above most are history.  Where an issue is the only
   statement of a property the code keeps, the plan's reading is that the rule is owed — written
   into `formal/` (the owner's call per rule), then cited.  Is that the route, or is the issue
   number carried until the rule exists?
3. **Plan tags and switch names.**  Not carried, by the reading above.  A plan tag that is the
   only pointer to a design (`@PLN239 P4 S1`) may be a live pointer; is it carried then?
4. **The mirrored scope.**  Which Rust does the port answer for?  The runtime rules (`H-…`,
   cited in `src/database`, `src/store.rs` and the C runtime's headers) have no port function
   where the port runs on the shared C runtime.  P3 needs the list of Rust directories whose
   citations the port owes.
5. **The marker's successor.**  After P4 nothing ties a port function to its Rust twin.  While
   both implementations live, is that tie still wanted — and if so, as a table outside the
   source (the way `selfhost/front/state-map.tsv` maps fields), not as a comment?

## Cross-arc dependencies

- [@PLN91](https://github.com/loft-lang/plans/issues/91) — the self-hosting epic this is part
  of; the port streams (`tuxedo-*`) write the files this plan edits, so a P2 batch lands
  through their branch or directly after a join, never beside an open one on the same files.
- [@PLN175](https://github.com/loft-lang/plans/issues/175) — the decision register: `make
  decisions` lists what each `@C` entry owes; a port site is a site.

## Composition matrix

Not applicable: the plan adds no value, type or operation.  It changes comments and what three
scripts read.

## Documentation

- `doc/claude/formal/README.md` § Rule tags — the port is a citation site; `CITE_DIRS`' default.
- `doc/claude/formal/IMPLEMENTATIONS.md` — a rule's sites list the port's.
- `doc/claude/TESTING.md` § Self-hosted test runner gate — the citation pin beside the
  loft-in-loft ratchet.
- `doc/claude/COMMANDS.md` — `scripts/port_citations.py`.
- `doc/claude/CODE.md` — the comment rule for port sources: cite the rule, name no `.rs` file.
- `CLAUDE.md` § Tracker tags — one line: a port function cites as a Rust one does.
- `.claude/skills/loft-codegen` and `loft-write` — a new port function carries its citations
  when written.

## See also

- [formal/README.md](../../formal/README.md) — the rule register and `rule_tags.py`.
- [DESIGN_DECISIONS.md](../../DESIGN_DECISIONS.md) — the `@C` register.
- [DOC_CONTRACT.md](../../DOC_CONTRACT.md) — what a comment is for.
- [91-self-host](../91-self-host) — the epic.
- [@PLN246](https://github.com/loft-lang/plans/issues/246) — this plan's issue.
