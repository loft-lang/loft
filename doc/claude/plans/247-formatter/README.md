<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — One format for all loft code

Plan id `@PLN247` — [loft-lang/plans#247](https://github.com/loft-lang/plans/issues/247).

## Status

**Open — the validation pass (V) is the active phase; nothing of T, S or C is built.**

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
- **Design:** ✓ for V; ~ for T (a probe decides its shape); ✓ for S and C.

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
| **V0** — the instruments: census, exemplars, one-layout, same-answer | [validation.md § Instruments](validation.md#instruments) | each is shown red on today's formatter before it is trusted | census built; three to build |
| **V1** — defects: classes where the formatter is plainly wrong | [validation.md § Defects](validation.md#defects) | a `tests/host_call.rs` test per defect, red first; the class's count in the census | Open |
| **V2** — rulings: classes where the rule is a choice | [validation.md § Rulings](validation.md#rulings-the-owner-makes) | the ruling's golden test; the class's count; the exemplars stay fixpoints | Open — waits on the owner per ruling |
| **V3** — comments | [comments.md](comments.md) | a golden per rule; no comment's text changes (byte compare of every comment before and after) | Open |
| **T0** — probe: can the embedded formatter run `selfhost/src/syntax.loft`? | § Phase T | the probe formats one file through the syntax tree inside `loft fmt`, or names what stops it | Open |
| **T1** — the tree with its trivia, nothing re-laid | § Phase T | byte-identical round trip of every file in the tree | Blocked on T0 |
| **T2** — today's rules on the new tree | § Phase T | old and new renderer byte-identical on every file | Blocked on T1 |
| **T3** — statements and expressions break by rule | § Phase T | the one-layout instrument reads zero; no line over the budget but one unbreakable token | Blocked on T2 |
| **S** — the token invariant checked by the compiler's lexer | § Phase S | `--write` refuses a file on a formatter with a known token defect (the `<=>` split) | Open |
| **C** — cutover | § Phase C | the two CI jobs green, then required | Blocked on V, T, S |

## Phase ordering

1. **V0, then V1** — the defects need no ruling and no new tree.
2. **V2 and V3 on today's formatter**, for every ruling it can express.  A ruling that needs
   a statement or an expression broken by rule waits for T3 and is marked so.
3. **T0 → T3.**  T2 is the parallel run: the new renderer must reproduce the old one byte
   for byte before it is allowed to do anything the old one could not.
4. **V again**, over the classes T3 opened.
5. **S**, then **C**.

S is independent and small; it may land at any point before C.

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
and [comments.md § Rulings](comments.md#rulings-the-owner-makes) (`Q6`–`Q9`), each with a
recommendation.  One is structural and belongs here:

- **Q0 — which trees are held to the format?**  The CI check reads `selfhost/` and `lib/` and
  the libraries.  The test corpus (`tests/scripts`, `tests/docs`, the language suite) is
  deliberately written in many layouts, and a cell's layout is sometimes what it tests.
  Recommended: `default/` and `tools/` join the check at cutover; the test corpus never does.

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
- [validation.md](validation.md), [comments.md](comments.md) — phase V;
  [q1-statement-blocks.md](q1-statement-blocks.md) — a ruling prepared with its alternatives.
- `scripts/fmt_census.py` — the census.
- [plans/91-self-host/1a-parser.md](../91-self-host/1a-parser.md) — the syntax tree T reads.
