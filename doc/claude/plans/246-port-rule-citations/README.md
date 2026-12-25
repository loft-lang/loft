<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 246 — The port carries its own citations, and stops pointing into the Rust source

## Status

Built — every phase: 345 registers with no citation left to judge, and no comment in the port
names a `.rs` file (`rs_names.pin` 0).  What stays is the count that only falls: 147 register
lines say `the port owes it:` (`owed.pin`; 11 of them @PLN253's work in flight), each a difference between the port and the Rust that
@PLN91's parity work and @PLN254 close.  `probes/owed_worklist.py` writes them, classed, to
`owed-worklist.tsv`, with the 7 of `owed-displaced.tsv`: gaps whose citation a port file of the
register cites for another site, which a register cannot hold beside the carry.  `owed-probes.tsv` holds what a program on both toolchains showed for 111 of them, each gap
with its probe under `probes/owed-probes/`; the builds probed were those of ab954c5; all 33 probes were run again on a
build of `tuxedo-merger` @ `61df71c2`, where the gaps stand but the two of `@C182`, which are
cured (what stays is [PORT_WORK.md](../254-rust-out/PORT_WORK.md) Part 4).  `owed-read.tsv` holds the 39 instrument and driver lines read against the tree: what is
there, its size and the missing piece it waits on.  The 27 lines of `@PLN249` whose reason was that the port has no per-file build,
which it now has, are judged again in `owed-per-file.tsv`: 20 are owed, 14 of them a risk of a
wrong answer for a function placed from another file's header, because the header the port
writes carries few of the facts the passes ask of a callee without a body.  The 14 were probed with
two-file programs (`owed-per-file-probes.tsv`, `probes/per-file/`, built by `build.py` there with
`LOFT_PORT_CLI` naming the port's `loft`): 9 answer wrong, crash or accept a refused program
once the library is placed from its header.  The library unit is linked by hand, on the
builds of ab954c5, so each is run again through the per-file driver before it is fixed.  [per-file-handoff.md](per-file-handoff.md) hands the nine to the agent that builds the port.  Tracked as [@PLN246](https://github.com/loft-lang/plans/issues/246).

## Goal

Every function of the loft-in-loft port (`selfhost/src`, `lib/loft_*`) cites, at the site, what
its code answers to today — the formal rule, the design decision, the feature, the doc — each in the one spelling its checker reads, and
no comment in the port names a Rust source file.  The Rust function it was written from is the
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

- **Effort:** H — the instrument, the checkers and the respelling are S each; the catch-up is
  one reading per candidate (1,608 rule citations in 211 Rust files, and the other kinds).
- **Design:** ✓ — both measures are built as a probe, and the owner's rulings (§ Rulings)
  settle what is carried and the register's form.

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

Per file (`--files`): each port file is given to the Rust file its comments name most.

- 328 port files; 31 name no Rust file that exists.
- 211 of the 523 Rust files are the main source of a port file.
- Those Rust files cite 2,386 rules, counted per file in either spelling; 778 are found
  somewhere in their port files, 1,608 are not.  For 47 Rust files nothing is lacking.

Three things the numbers say:

1. **A function-by-function match cannot be the gate.**  The markers name 1,430 of about
   18,400 Rust functions — 795 of the 6,551 rule citations, 53 of the 850 decisions, 6 of the
   584 feature tags.  And a port function is not its Rust twin cut to size: one Rust function
   is several port functions, and each writes its own point (below).  The unit that holds on
   both sides is the file.
2. **Features and docs are cited per file already.**  A file's header carries its `@F` / `@I`
   tags and its home doc.
3. **A citation has more than one spelling**, and the checkers read one of them: a third of
   the port's rule citations are the unprefixed `` `(B-Scope)` ``, which `rule_tags.py` does
   not count.

## What is carried, and what is not

**A citation in the Rust is a candidate, judged before it is carried.**  Some are there for
historical reasons — the issue that once led to a line, a phase of a finished plan, a rule the
code stopped enforcing when it was reshaped — and say nothing about the code as it stands.
Copying those would move the history into the port under a fresh date.  Each candidate gets
one of three verdicts:

- **Live — carried.**  Delete the citation and the code would lose its reason: the rule this
  branch enforces, the decision that picked this shape, the feature the function implements.
  It is written at the port function whose lines it is about.
- **Historical — removed from the Rust.**  The citation is about how the line came to be.  It
  is deleted from the Rust comment in the same commit, so nothing is left to ask for and the
  verdict is one a reviewer reads in the diff.  Where the history is worth keeping it already
  has a home: the issue, the commit, a `-history.md` companion.
- **Live in the Rust, not owed by this port file — registered.**  The port is shaped
  differently: the rule is kept in another port file, the port refuses the shape the Rust
  handles, or the code runs on the shared C runtime and has no port function.  The citation
  stays in the Rust and gets a line in the file's register (below) with the reason.

The test for a rule: does this code, as it reads now, enforce or rely on the rule's text in
`doc/claude/formal/`?  For an issue: does a rule or a doc now state the property the issue was
about?  If yes, the rule is cited and the issue number is history.  Where none does, the issue
number is carried as it is: an older issue is a fine pointer where a rule would add little
(R1).  A rule is added only when it is needed, and then both sides move to it — the Rust
comment and the port function cite the new rule, and the issue number goes from both.

A verdict is a reading of the code, not of the comment, so the catch-up is not a script's job:
the instrument lists the candidates and what is left, a reader decides each one.

### A port function writes its own point

A port function's comment is its own: what THIS function does or answers, and the citations
its own lines answer to.  It is not the Rust function's comment carried over, and not the Rust
function's whole list.  Where one Rust function became five port functions, a rule it cites
lands at the one function whose lines enforce it — or at none of them, when that port file
does not keep the rule.  So no count of the form "the port function cites everything its twin
cites" can reach 100%, and none is asked for.

### What counts, and what goes

- **Carried, when live:** a rule, a decision, a feature tag, an issue that explains the code,
  a doc and its section, the guard that tests the function, a diagnostic code the function
  raises.  Each is a pointer a reader follows to the reason
  ([DOC_CONTRACT.md](../../DOC_CONTRACT.md), `doc-quality` § Stamp or pointer).
- **A plan tag is a citation of the plan's archive (R2).**  A plan's files stay in the repo as
  the record of the work done in it, and that record is cited where it is relevant: `@PLN<n>`
  is carried wherever the plan's file explains this code — beside a rule or alone, an open
  plan or a closed one.  The step after the tag (`@PLN229 B0`) is kept when the plan's file
  has that section, so the pointer lands in it.  A tag goes only when it is a stamp: the plan
  says nothing about this code that the comment does not, or no file of the plan is in the
  repo.
- **Not carried:** a `LOFT_*` switch name — the port has the switch or it does not, and naming
  it in a comment is not a citation.
- **Removed from the port:** the `// port:` marker and every other `.rs` name.  What follows
  the marker's dash — the sentence saying what the function does or answers — is the start of
  the function's own point.

## The register — one per Rust file

The gate is a register kept beside the port, one small file per Rust source file
(`selfhost/citations/<path of the Rust file>.tsv`, R4).  It holds the two things a script
cannot derive:

1. **Links to the port files that answer for this Rust file** — each a path from the
   repository root, so it opens from an editor or a terminal and the check can follow it.
   This is the tie between the two implementations, written outside the source: it replaces
   the `// port:` markers and the "`x.rs` transcribed" headers, and it is where the 31 port
   files that name no Rust file get one, or are recorded as having none.
2. **The citations this Rust file carries that its port files do not, each with its reason**
   — the third verdict above.  One line: the citation, the reason, and — when the port keeps
   the rule elsewhere — a link to the port file that keeps it.

Its first line holds the count of citations still to judge, so a batch lowers the pin in the
file it worked on and in no other.  The table over all registers is printed by the script and
never committed.

The check, per register: every citation in the Rust file is found in one of its port files, or
has a line in the register.  It reports three things, each a failure:

- a citation neither carried nor registered (the work still to do — pinned, shrink-only,
  while the catch-up runs);
- a register line with no reason;
- a stale line — its citation is gone from the Rust file, or is now found in a port file;
- a dead link — a port file a register names that is not in the tree, and a port file no
  register links to.

**Every Rust file is accounted for (R3).**  A Rust file with no register has one line in
`selfhost/citations/NONE.tsv`, with one of three reasons:

- `runtime` — the port runs this code on the shared C runtime and has no function for it;
- `host` — tooling around the compiler that the port does not replace;
- `not ported` — the port owes this code, and the file gets its register when the port
  reaches it.

The check fails on a Rust file with neither a register nor a line, so a new Rust file forces
the choice.  The third reason keeps two debts apart: the port lacking a citation, and the port
lacking the code.

A register per file, not one table: it moves and dies with the Rust file it speaks for, a
batch touches only its own registers, and the port streams working at once do not meet in one
file.  When a Rust file retires, its register's second part goes with it; the first part has
done its work.

## One spelling per kind

A citation is written one way, the way its checker reads:

| kind | written | not | sites to respell, src / port |
|---|---|---|---|
| rule | `@FR-B-Scope` | `` `(B-Scope)` `` | 1,517 / 201 |
| issue | `loft#2687` | a bare `#2687` | 689 / 26 |
| P-issue | `@P259` | a bare `P259` | 422 / 13 |
| decision | `@C170` | a bare `C170` | read by `decisions.py`'s bare-mention check |
| plan | `@PLN239` | `@PLAN22` | 123 / 1, as that tag's own migration goes |

The port is respelled whole, as its own phase, before the catch-up: the register check then
compares like with like.  The Rust is respelled where a batch judges a citation live — the
line is open in that commit anyway — and is not swept: it retires.  A name in parentheses that
is no rule (`rule_tags.py check` does not resolve it) is not a citation; it is reworded or
left, never prefixed.  `@FR-R-char_walk::CharWalk` is corrected here.

## Sub-arcs

| Item | What it builds | Verify — what goes red if it is done wrong | Status |
|---|---|---|---|
| **P0 — the instrument and the registers' frame** | The probe graduates to `scripts/port_citations.py`: the per-file check of § The register, `--file <rust file>` listing each candidate with what a script can know about it (the rule still exists in `formal/`; the issue is closed and a rule is cited beside it; the plan is finished), and `--against REF`.  Every Rust file a port file names gets its register with part 1 filled from the markers and headers, part 2 empty; every other Rust file gets its line in `NONE.tsv`, sorted into the three reasons by reading it (R3); the uncarried count per register is pinned.  Wired into `make ci` beside the loft-in-loft ratchet. | A planted rule citation in a Rust file raises that register's count by one; a planted register line with no reason, one whose citation the Rust file does not carry, and a link to a port file that does not exist, each fail; so does a new Rust file with no register and no line.  All five recorded as the guard's `@falsified-at`. | Done |
| **P1 — the checkers read the port** | `rule_tags.py` scans `selfhost/src` and `lib/loft_*` (`CITE_DIRS`), so `sites <tag>` lists the port's sites and `check` resolves every port citation; `feature_coverage.sh` and `feature_hygiene.sh` list the port's files; a `@PLN<n>` in the port resolves to a plan file in the repo (R2). | `rule_tags.py check` goes red on `@FR-R-char_walk::CharWalk` before it is corrected; `sites B-Copy` lists port sites; the feature coverage count rises by the port's untagged files, which become the pin P3 lowers. | Done |
| **P2 — one spelling per kind, in the port** | Every citation in the port is written as § One spelling per kind says. | The count of old spellings in the port is pinned at zero by a guard in `tests/doc_hygiene.rs` that fails on a planted `` `(B-Copy)` ``; `rule_tags.py sites` over the port rises by the number respelled and `check` resolves each one — a respelled name that is no rule goes red there. | | Done |
| **P3 — the catch-up, one Rust file at a time** | For each register: every candidate judged (§ What is carried) — carried to the port function whose lines it is about, deleted from the Rust, or given a register line.  The port functions touched get their own point, and the file's header its `@F` / `@I` tags and home doc.  One subsystem per batch, largest count first: the parser's files, then the scope pass, the IR and optimiser libraries, the two generators. | The register's uncarried count reaches zero and its pin is lowered in the same commit; the commit names how many were carried, removed and registered, and a batch with none removed is re-read — no subsystem has none that are historical.  `rule_tags.py check` stays clean; `lil_check.py` on the batch's files reads as before (a comment-only change emits the same bytecode and C). | Built: no citation left to judge |
| **P4 — the pointers into the Rust go** | In each port file whose registers are at zero: the markers are deleted, the header says what the file does.  The 50 markers naming a function that no longer exists and the 25 unparsed ones go first — they point at nothing now. | A guard in `tests/doc_hygiene.rs` pins the count of port lines naming a `.rs` file, shrink-only, to zero at the end.  `--against` refuses a `.rs` name removed from a port file whose register is not at zero. | Built (§ What P4 built): `rs_names.pin` is 0 |
| **P5 — what only the Rust says** | A census of the Rust comment prose that is no citation and has no home outside the source: a sample of functions per subsystem, each paragraph classed as *stated by a rule or doc*, *restates the code*, or *said only here*.  The third class is routed to its home — a formal rule's text, a decision, a reference doc — before the Rust retires. | The census is a table with a count per class and the sampled sites; a second reader re-classing a tenth of it agrees.  The routing is its own phases, cut once the count is known. | Built (§ What P5 built) |

## What P0 built

- **`scripts/port_citations.py`** — `check` (in `tests/doc_hygiene.rs`
  `every_rust_file_is_accounted_for_in_the_port_citations`), `table`, `file <rust>` with a hint
  per citation (the rule is defined; the plan's file and its status line), `pin`, `--against
  REF` (no pin rose), and `selftest`, which plants each failure in a copy of the tree and is run
  by the same test.  The kinds it reads are the probe's, less the `LOFT_*` switch names; a rule
  in the unprefixed spelling counts only when it names a defined rule.
- **The registers' first part** is every port file whose comments name the Rust file, plus
  nine read by hand from a module path in a header (`opt::ret_adopt` → `src/opt/ret_adopt.rs`).
  The links are the candidates the markers and headers give: P3 prunes a link that is a passing
  mention.
- **`NONE.tsv`** sorts the Rust files no port file names by their path and first doc line:
  `runtime` (the stores, collections, `par`, the file layer), `host` (the CLI, packaging,
  registry, LSP, wasm, tests) and `not ported`.  The `not ported` parser, scope-pass and
  optimiser files are mostly ones the port covers without naming them: P3 reads each and moves
  it to a register.  The port files with no Rust source say what they are: a package entry, the
  generated `fill.loft`, the front-end driver, or an elaborator part whose sources P3 links.
- **The pins**: run `scripts/port_citations.py table` for the count per register; the total
  covers every kind and every register, so it is larger than the baseline's rule column.

## What P1 built

- **`rule_tags.py`** scans the port (`selfhost/src`, `lib/loft_*/src`; a library's `tests/` stay
  guards).  `check` found five port citations that name no rule: `@FR-R-char_walk::CharWalk`
  (three sites, now `@FR-R-CharWalk`), `@FR-B-Ref` (a family, now `@FR-B-Ref-Intro`) and
  `@FR-D-*` (now `@FR-N-Default`, as the Rust twin cites).  `sites B-Copy` lists 32 port sites.
- **`feature_coverage.sh` and `feature_hygiene.sh`** list the port's files: 315 carry no
  `@F`/`@I` tag and are the coverage baseline P3 lowers; no tag in the port dangles.
- **R2 in `port_citations.py check`**: a `@PLN<n>` in the port names a plan with a file in
  `plans/` or `plans/finished/`.  Six plans had none (18 sites).  `@PLN204` became
  `WIDTH32.md`, `@PLN187` became `@C140` and `@PLN198` became `@FR-R-TextBorrow`, the
  homes those plans left.  `@PLN212`, `@PLN10` and `@PLN13` were stamps and are deleted.
  The Rust twins keep those tags with a register line saying why, so no pin rose.

## What P2 built

- **The port respelled:** 188 rule citations `` `(B-Scope)` `` → `` `@FR-B-Scope` ``, 26 bare
  issues → `loft#<n>`, 7 bare P-issues with a PROBLEMS.md row → `@P<n>` (five with none —
  `P135`, `P154`, `P179`, `P189`, `P191` — point at nothing and stay bare), and the three bare decision numbers that
  are register entries outside a plan's own numbering (`C124` twice, `C132`) → `@C<n>`.
  The port's `@FR-` sites went from 1,557 to 1,744: the 188, less one line that then cited
  `@FR-G-Own` twice.  A bracketed name that is no rule (`(F-T1)`, `(D-heap-3)`, `(B-Ref)`) is
  left; so is a plan's own question number (`@PLN236 C6`, `C18 step 5b`) and `C99`, the C
  standard.  `@PLAN59` waits for that tag's own migration.
- **The guard** is `port_citations.py check`: it reports a `(Rule)` naming a defined rule, a
  bare `#<n>` and a bare `P<n>` that has a PROBLEMS.md row, and `selftest` plants a `(B-Copy)`.  A
  bare decision number is left to `decisions.py`'s bare-mention check.

## What P3 built

- **Every register judged.**  `python3 scripts/port_citations.py table` lists the citations each
  register still has to judge; a citation is carried at the port function that does what it
  says, registered with its reason (kept in another port file, run on the C runtime, refused
  first, or owed), or deleted from the Rust as a stamp.
- **A gap is measured before it is registered.**  Each citation the port answers differently
  was turned into a probe, run on Rust and on both self-hosted halves; the answers are the
  evidence.  A gap small enough was fixed in the port, with a cell in
  [`probes/w/`](probes/w/) that fails before the fix and passes both halves after it.  A larger
  one is registered `the port owes it: …`, naming what the port does instead.
- **The owed lines only fall.**  `selfhost/citations/owed.pin` pins how many register lines say
  `the port owes it:`; `check` fails on a rise, and `selftest` plants one.  A new Rust check the
  port cannot carry yet raises it only with `--raise` and a commit that says why.
- **Rust defects the probes found are fixed, not filed for later:** loft#2905 (a test run by its
  name was handed its name as an argument), loft#2906 (a comprehension over a `&vector`
  parameter stopped at a null element), loft#2907 (a copy of a holder lost its stored
  references), loft#2908 (a yielded lambda's capture read as never read), loft#2909 (a yielded
  fn value freed its capture twice), loft#2910 (a join bind of a parameter's fields was a
  view), loft#2911 (`loft --tests` compiled a `#c` binding past the arity ceiling).  Each has
  its suite cell.

## What P4 built

- **The count of port comment lines naming a `.rs` file**, pinned in
  `selfhost/citations/rs_names.pin` and only falling, to zero (`port_citations.py rsnames`
  lists them).  A path under `tests/` names the guard a comment cites and is not counted.
- **`check --against REF`** refuses a `.rs` name removed from a port file whose register still
  has citations to judge: the marker goes only after its register is caught up.
- **A port function says what it does.**  A marker's description became the function's own
  comment, a marker with none went, and a file's header says what the file does for a caller,
  keeping its tags and its home-doc link.  Every pass is comment-only: each file's code, its
  comments stripped, is byte-identical.

## What P5 built

- **The census** — [`p5-census.tsv`](p5-census.tsv): 313 paragraphs of Rust comment prose
  sampled per subsystem, classed *stated by a rule or doc* (R, 104), *restates the code* (C,
  78), *the port states it* (P, 66) and *said only here* (O, 65).
- **The second reader** — [`p5-second-reader.tsv`](p5-second-reader.tsv): 32 rows re-classed
  blind; 24 agree on the class, 29 on whether a row is said only here.
- **The routing.**  64 of the 65 said-only-here rows are written into their home — mostly
  RUNTIME_LIFETIME.md, REPL.md, formal/rewrites.md, LIFETIME.md, INTERMEDIATE.md, DEBUG_FRAME.md
  (new), DATABASE.md and DATABASE_INDEXES.md; the census's routing column names each.  The
  65th (`type_layout`) has no home and goes with the Rust.  One row found
  `formal/ownership.md` stale against `ownership_cfg::meet`; the rule was corrected.

## Phase ordering

1. **P0, P1, P2 before any catch-up.**  Nothing is judged before a count can go red, before
   the checkers see what is written in the port, and before both sides spell a citation alike.
2. **P3 by subsystem**, each batch its own commit with its registers' pins lowered in it.
3. **P4 per port file**, once its registers are at zero — the markers are how P0 fills the
   registers' first part, so they go only after it is filled and the file is caught up.
4. **P5 can start at any point**; it reads the Rust, not the port.

## Open design questions

None open; the four the plan started with are R1–R4.

## Rulings

- **R1 — an issue with no rule behind it (owner, 2026-12-11).**  A rule is added only when it
  is needed, and both sides then move to it.  Pointing at an older issue stays fine where the
  added value of a rule is low.  So an issue number is not a debt: no register line marks it
  "rule owed", and the catch-up does not grow `doc/claude/formal/` by default.

- **R2 — plan tags (owner, 2026-12-11).**  Plans keep their docs in the repo as an archive of
  the work done in them; that archive is kept useful and cited in the relevant places.  So a
  plan tag is a citation in its own right, carried where the plan's file is relevant to the
  code, and removed only as a stamp.  A carried tag must resolve: P1's checkers refuse a
  `@PLN<n>` in the port with no plan file in the repo.  Measured on main @ 7d213fce5: about
  3,560 `@PLN` sites in the Rust, 3,109 naming a closed plan, 1,103 with a step name; 157 of
  the 186 closed plans have a file in the repo.
- **R3 — every Rust file is accounted for (owner, 2026-12-11).**  A Rust file has a register,
  or one line in the list of files that have none (§ The register).  Measured on main @
  7d213fce5: 211 Rust files are the main source of a port file (5,583 rule citations), 67 are
  named by a port file without being one's main source (1,688), 245 are named by none (797).

- **R4 — the register's form (owner, 2026-12-11).**  One file per Rust file, and it links to
  the relevant port files.  Single-file registers are where streams meet: of the three
  branches behind main on that day, `scripts/slot_reach.tsv` conflicted in all three and
  `loft_in_loft.fails.tsv` and `tests/loft-suite.pin` in two.

## Cross-arc dependencies

- [@PLN91](https://github.com/loft-lang/plans/issues/91) — the self-hosting epic this is part
  of; the port streams (`tuxedo-*`) write the files this plan edits, so a P3 batch lands
  through their branch or directly after a join, never beside an open one on the same files.
- [@PLN175](https://github.com/loft-lang/plans/issues/175) — the decision register: `make
  decisions` lists what each `@C` entry owes; a port site is a site.

## Composition matrix

Not applicable: the plan adds no value, type or operation.  It changes comments and what three
scripts read.

## Documentation

- `doc/claude/formal/README.md` § Rule tags — the port is a citation site; `CITE_DIRS`' default.
- `doc/claude/formal/IMPLEMENTATIONS.md` — a rule's sites list the port's.
- `doc/claude/TESTING.md` § Self-hosted test runner gate — the registers and their check
  beside the loft-in-loft ratchet.
- `doc/claude/COMMANDS.md` — `scripts/port_citations.py`.
- `doc/claude/CODE.md` — the comment rule for port sources: a function writes its own point,
  cites in the one spelling, names no `.rs` file; the register is where a difference from the
  Rust is written.
- `CLAUDE.md` § Tracker tags — one line: a port function cites as a Rust one does.
- `.claude/skills/loft-codegen` and `loft-write` — a new port function carries its citations
  when written.

## See also

- [formal/README.md](../../formal/README.md) — the rule register and `rule_tags.py`.
- [DESIGN_DECISIONS.md](../../DESIGN_DECISIONS.md) — the `@C` register.
- [DOC_CONTRACT.md](../../DOC_CONTRACT.md) — what a comment is for.
- [91-self-host](../91-self-host) — the epic.
- [@PLN246](https://github.com/loft-lang/plans/issues/246) — this plan's issue.
