<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — One format for all loft code

Plan id `@PLN247` — [loft-lang/plans#247](https://github.com/loft-lang/plans/issues/247).

## Status

**Open — every ruling is made (`Q1`–`Q11`) and the build is designed in steps
([design.md](design.md)); none of it is built.**

`loft fmt` (`tools/fmt/whole.loft`, [FORMATTER.md](../../FORMATTER.md)) is safe and is not yet
a standard:

- **Safe.** Formatting a copy of `tests/scripts` and `tests/docs` (732 programs) changes 576
  files, breaks no compile, and is a fixpoint.
- **Not one layout.** It keeps the author's line structure, so three layouts of one function
  format to three results, and a line wider than the budget stays wide.
- **Often worse than the hand-written loft.** Over `selfhost/` and `lib/` it changes 552 of
  591 files in 27,492 hunks, and a read of the largest classes shows the hand-written form
  winning in most of them ([validation.md](validation.md)).

So nobody formats, and nothing can require it.  The format check is on PR CI as a red job
that holds no merge ([FORMATTER.md § The CI check](../../FORMATTER.md#the-ci-check)); this
plan turns it green and then makes it required.

It replaces the first design, [formatter-parser-driven.md](../formatter-parser-driven.md),
whose steps 0–4 built today's formatter.  The owner's rules stated there still hold and are
carried here: one canonical format with no configuration; a container breaks on what it
holds before it breaks on width; the hand-written tree validates the rules and is not the
definition of the style.

## Goal

`loft fmt` writes ONE layout for a program, that layout reads at least as well as the
hand-written loft it replaces, and every loft source tree is held to it by a required CI
check.

## Effort + design

- **Effort:** H over the four phases; V alone is M, in small steps.
- **Design:** ✓ — [design.md](design.md).  The probe phase T waited for is answered: the
  formatter keeps its bracket tree and gains statements and operator chains.

## Composition matrix

Not applicable: the plan adds no value, type or operation.  Its matrix is the validation
pass's census — the formatter against every form of loft the hand-written tree holds.

## Crossing pass

The plan ships no language surface.  What it ships is a tool's output over all loft source,
and the validation pass is that crossing; it runs again as the last step of phase C, over
the trees C formats.

## Sub-arcs

| Item | Source | Verify | Status |
|---|---|---|---|
| **Stage 0** — the net: the token check on the compiler's lexer (S), the golden runner, the delta between two formatters, the exemplars, the comment check, the one-layout count | [design.md § Stage 0](design.md#stage-0--the-net-before-any-rule-changes) | each instrument is shown red before a green from it counts | census built; the rest open |
| **Stage 1** — the chokepoints: one width test, one owner of the comma, `D1`, `D8` | [design.md § Stage 1](design.md#stage-1--the-chokepoints) | the step gate: a golden red first, a confined delta, a fixpoint, the token check, the ratchets | Open |
| **Stage 2** — statements in the tree: `D4`, `D5`, `D3` | [design.md § Stage 2](design.md#stage-2--statements) | the same gate; byte-identical where no statement shares a line | Open |
| **Stage 3** — the rulings on blocks and containers: `Q1`–`Q4`, `Q10`, `Q11` | [design.md § Stage 3](design.md#stage-3--the-rulings-on-blocks-and-containers) | the same gate; each ruling's predicted count | Open |
| **Stage 4** — comments and blank lines: `Q6`–`Q9`, `D9` | [design.md § Stage 4](design.md#stage-4--comments-and-blank-lines) | the same gate; `loft def` answers the same documentation before and after | Open |
| **Stage 5** — expressions join and break by rule: `D2` | [design.md § Stage 5](design.md#stage-5--expressions-join-and-break-by-rule) | the one-layout count is zero | Open — its rulings are still to be put |
| **Stage 6** — cutover | § Phase C | the two CI jobs green, then required | Blocked on stages 0–5 |

## Phase ordering

Stages 0, 1, 2, 3, 5, 6 in that order, stage 4 beside 3 and 5
([design.md § Order](design.md#order-and-what-may-run-beside-what)).  Phase V below is the
measuring the rulings were made on; phases T and S are the first sketch of what stages 2, 5
and 0 now build.

## Phase V — the validation pass

The formatter against the hand-written loft, class by class, until where they differ the
formatter's layout is the better one.  The measures, the census, the defects found on the
first read and the rulings wanted are in [validation.md](validation.md); the comment rules
are in [comments.md](comments.md).

## Phase T — statements and expressions in the tree

The formatter's tree nests brackets and nothing else.  It finds a statement by the source
line it was written on and cannot see an expression at all, which is why it keeps line
structure and why it breaks a wide condition inside a parenthesis or an index instead of at
an operator.

`selfhost/src/syntax.loft` is a surface syntax tree of loft, written in loft: every node
names its first token and every token has its line and column, start and end.  It holds no
comment; a comment is the source text between the end of one token and the start of the
next, so the tree and the source together are lossless.

**Answered ([design.md](design.md#what-was-probed-before-this-was-written)): the formatter
cannot run on that tree as it is embedded, and does not need to.**  What follows is the
question as it was put.

- **T0, the probe.**  That tree is fed by the C runtime's lexer (`crt::lex`), and `loft fmt`
  runs its formatter interpreted through `loft::host`, in the CLI and in the language server.
  Whether the interpreted formatter can reach that lexer is not known.  The probe answers it
  before anything is built: either one file formatted through the syntax tree inside
  `loft fmt`, or the list of what stops it and the cheaper tree to build instead (statement
  and operator nodes added to today's bracket tree).
- **A file that does not parse** is left as it is and reported, as `rustfmt` does.  Today's
  formatter formats it; that tolerance is what kept a parser out.
- **T2 before T3**: the layout engine that replaces direct string building is proved on
  output that must not change, then given the new rules.

## Phase S — the token invariant, checked independently

The invariant *formatting changes no token but a trailing comma* is checked by the
formatter's own lexer, and only when the self-check is run by hand.  A token that lexer
splits is split on both sides and the check passes: `<=>` was written `<= >` for as long as
the operator existed.  `loft fmt --write` compares the token streams of the file and of its
formatted text as the compiler's lexer reads them, and leaves the file untouched with a
message when they differ.

## Phase C — cutover

1. `LOFT_FMT_WIDTH` goes: a setting makes the canonical format depend on the environment.
2. `selfhost/`, `lib/`, `default/`, `tools/` and each `loft-libs-*` repository are formatted
   once, each in its own commit that changes nothing else.
3. The jobs `loft source format` (`ci.yml`) and `source format` (`library-ci-reusable.yml`)
   lose their `pull_request` condition and are added to the required checks.
4. The validation pass runs once more over what was formatted.

## Open design questions

The rulings are in [validation.md § Rulings](validation.md#rulings-the-owner-makes) (`Q1`–`Q5`, `Q10`, `Q11`)
and [comments.md § Rulings](comments.md#rulings-the-owner-makes) (`Q6`–`Q9`), all ruled.  The
rulings stage 5 needs are named in [design.md](design.md#stage-5--expressions-join-and-break-by-rule).
Two are open and belong here:

- **Q0 — which trees are held to the format?**  The CI check reads `selfhost/` and `lib/` and
  the libraries.  The test corpus (`tests/scripts`, `tests/docs`, the language suite) is
  deliberately written in many layouts, and a cell's layout is sometimes what it tests.
  Recommended: `default/` and `tools/` join the check at cutover; the test corpus never does.
- **Q12 — where a deviation marker stands.**  @PLN244's markers (`#long`, `#recursive`,
  `#allocates`, `#unmeasured` above a routine; `#ends`, `#bound`, `#endless` above a loop) came
  after the census, and no ruling names them.  `loft fmt` changes no line that holds one (40 of
  40 files in `selfhost/` and `lib/` tried), but leaves the 102 its first sweep wrote on the
  line of the statement before the loop (`v = mk(); #ends "…" for e in v {`).  Recommended: a
  marker stands on its own line directly above what it marks, as a doc comment does, with no
  blank line between them; the sweep moves the 102 there first (@PLN244).

## Cross-arc dependencies

- `@PLN91` (self-hosting) owns `selfhost/src/syntax.loft` and its lexer; T builds on them
  and changes neither.
- `@PLN63` (the language server): `textDocument/formatting` runs the same formatter, so
  every rule change here changes the editor's output.

## Documentation

- [FORMATTER.md](../../FORMATTER.md): § Rules applied for every ruling built; § Not
  implemented and § The CI check shrink as phases land; the prototype files section goes
  when `tools/fmt/` holds only what ships.
- [CI_BUDGET.md](../../CI_BUDGET.md): the two jobs' rows, when they become required.
- `CHANGELOG.md`: each change in what `loft fmt` writes, under New or Bug fixes.
- The feature catalogue: `@F52` documents `loft --format` and `--format-check`, which the
  binary no longer accepts; correct the issue, then `make features-fetch && make features-gen`.
- [LIBRARY_AUTHORING.md](../../LIBRARY_AUTHORING.md) and
  [LIBRARY_CHECKLIST.md](../../LIBRARY_CHECKLIST.md): a library is formatted, at cutover.
- [CODE.md § Doc Comments](../../CODE.md#doc-comments): the comment rules of
  [comments.md](comments.md) once ruled.
- The `loft-write` skill: one line, that `loft fmt --write` is run on new loft, at cutover.
- [formatter-parser-driven.md](../formatter-parser-driven.md): stays as the first design's
  record.

## See also

- [FORMATTER.md](../../FORMATTER.md) — what the formatter does now.
- [design.md](design.md) — the build, in steps.
- [validation.md](validation.md), [comments.md](comments.md) — phase V;
  [q1-statement-blocks.md](q1-statement-blocks.md) — a ruling prepared with its alternatives.
- `scripts/fmt_census.py` — the census.
- [plans/91-self-host/1a-parser.md](../91-self-host/1a-parser.md) — the syntax tree T reads.
