<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — The design: one layout, built in steps that can each fail alone

How the rulings `Q1`–`Q11`, the defects `D1`–`D10` and the statement half of the formatter
are built.  It replaces the sketch of phase T in the [README](README.md): the probe that
phase waited for has an answer, and the answer removes the new tree and the new layout
engine from the plan.  Measured on commit `88f4cfcf4`.

## The invariant

> **The formatted text of a file is a function of three things: its tokens in order, its
> comments with the token each one is attached to, and the blank lines its writer may
> place — none or one, between two statements or two top-level items.  The formatter
> decides the white space between two neighbouring tokens and adds or removes a trailing
> comma.  It reads nothing else of the source and changes nothing else.**

It has two halves, and each is held at one place.

- **Safe**: the token sequence, a trailing comma aside, is the same before and after.
  Held by a check in `loft fmt` itself, on the compiler's lexer (stage 0).
- **One layout**: two files with the same tokens, comments and blank lines format to the
  same text.  Held by the one-layout instrument, a count that may only fall and ends at
  zero (stage 5).

## Where the invariant is restated today

| What | Sites in `tools/fmt/whole.loft` | After |
|---|---|---|
| a token is written | every renderer walks the tree in token order; the comma is added in `render_elem` and never taken out (`D10`) | the same walk; one function owns the comma |
| "does it fit" | 4 (`pack_scalars`, `render_container` twice, `render_block`), by three different measures; one counts characters across line ends (`D7`) | 1, `fits` |
| a line end of the source is read | 3: a statement is a source line (`render_stmts`), a newline token inside a range (`render_range`), the comment that follows an element (`render_container`) | 2, both named: comment attachment and the writer's blank line |

## What was probed before this was written

| Claim | Probe | Result |
|---|---|---|
| The rulings compose and are a fixpoint | the variant that carries `Q1`–`Q4`, `Q10`, `Q11`, run on its own output, 30 files of the compiler | 30 of 30 the same text |
| A statement's end can be found from the tokens | a rule on the bracket tree (below), against how 135,450 statements of `selfhost/src` and `lib/` are written | after a block the rule ends a statement at, the next one starts on a new line 35,444 times and on the same line 27; 13 more places where rule and writer differ |
| A wrong statement end costs layout, never meaning | 67 test programs with every line end removed but those at a comment or a blank line, run beside the original | 66 answer the same; the 67th, on one line of 3,818 columns, makes the interpreter panic, and answers the same once that line is cut at its statement ends |
| How far from one layout | the same removal, formatted, against the formatted original, 30 files | 0 of 30 the same, about half of all lines differ, with or without the rulings |
| The tree writes one way to break an expression | lines that start or end with an operator, `selfhost/src` and `lib/` | 493 start with `&&`, `\|\|` or `+`; none ends with one; no chain is broken before a `.`; no line ends at `=` |
| `T0`: the formatter can run on `selfhost/src/syntax.loft` | read, not run | no — three things stop it (below) |

Two consequences of the third row.  The one-layout instrument formats the flattened text
and never compiles it.  And a source line of several thousand columns crashes the
interpreter — a compiler defect outside this plan, found here and not yet run down.

**`T0`, answered by reading.**  (a) `loft fmt` and the language server load the formatter
as one embedded source with the standard library and nothing else
(`src/main.rs::run_fmt_command`, `src/lsp.rs`).  (b) The syntax tree's lexer is a `#c`
binding into the C runtime shim (`selfhost/src/lex.loft` → `crt::lex`), which the `loft`
binary does not carry.  (c) A node of that tree holds its first token and not each of its
tokens, so every one of its 81 node kinds needs a printer that writes all its tokens: 81
places that can drop one, against the single walk the bracket tree has.  (b) is read from
the source and was not run.

So the formatter keeps its tree and gains the two things it lacks: **statements** inside a
block, and **operator chains** inside a statement.

**No new layout engine either.**  Every ruling was built as a variant in the renderer's
present style — render inline, measure, else break — and the two defects of that style are
the four width tests and the statement taken from a source line.  Both are repaired in
place (steps 1.1 and 2.1).  A document engine would be a second renderer to prove equal to
the first, for no rule it alone can express.

## The statement rule

Inside a block that holds a `;` at its top level, a statement ends

- at a top-level `;`,
- at the end of the block,
- after a top-level `}` when the next token can start a statement — a name, a literal, a
  keyword other than `else`, `as`, `is` — and not when it is `{`, `else`, an operator, a
  `.`, a `?`, a `,` or a closing bracket.

The third clause is the one a bracket tree cannot get from nesting alone: `if a == NdVar
{ n: v } { … }` and `if x is SJump { e } { … }` hold a literal or a pattern in the
condition, and the body is the block after it.

## The gate every step passes

A step changes one thing and is compared with the formatter before it.

1. **A golden, red first.**  A pair of files in `tests/fmt/` — the source and the text the
   step must produce — read by one runner, `tests/fmt_golden.rs`.  The pair is committed
   failing, then the step makes it pass.  The files are not `.loft`: they are not programs
   of the language suite.
2. **Confined.**  `scripts/fmt_delta.py OLD NEW TREE…` formats the trees with the formatter
   before the step and after it and lists every hunk that differs.  Each must hold the
   construct the step is about; a hunk that does not is a failure of the step.
3. **A fixpoint.**  Formatting the formatted trees changes nothing.
4. **Safe.**  The token check passes on every file of the trees.
5. **The ratchets.**  The exemplars are unchanged (`Q5`), the one-layout count does not
   rise, the census count of the step's class falls to what the step predicts.

The trees are `selfhost/`, `lib/`, `default/`, `tools/`, and `tests/scripts` with
`tests/docs` as the wide corpus.  At the end of each stage the same-answer run is added:
the test programs formatted, checked and run beside the originals.

## Stage 0 — the net, before any rule changes

| Step | Change | Goes red when |
|---|---|---|
| 0.1 | `loft fmt --write` and `--check` lex the file and its formatted text with the compiler's lexer and compare the token streams, a trailing comma aside; on a difference the file is left and named (README § Phase S) | the formatter is given back its `<=>` split: the test expects the refusal |
| 0.2 | the golden runner and `tests/fmt/`, seeded with one pair per construct of what the formatter writes today | an expected file is edited |
| 0.3 | `scripts/fmt_delta.py`, which runs any two formatter sources through the harness (`LOFT_FMT_FILE`, `LOFT_FMT_PRINT`) | a variant with a planted, unrelated spacing change: the delta lists hunks outside the class |
| 0.4 | `tests/fmt/exemplars.txt`: every file the formatter leaves unchanged, and a test that each still is | a listed file is edited out of format |
| 0.5 | the comment check: the comment texts of a file and of its formatted text are the same sequence, byte for byte (today the harness compares their number) | a variant that drops a space inside a comment |
| 0.6 | the one-layout instrument in the harness: flatten, format, compare; its count recorded as a ratchet | it is red now: 0 files the same |

Nothing in stage 0 changes what `loft fmt` writes.

## Stage 1 — the chokepoints

| Step | Change | Closes | Sites |
|---|---|---|---|
| 1.1 | `fits(text, col)`: a rendering fits when it is one line and ends within the width; the four width tests call it.  An element that spans lines no longer shares a line with a neighbour | `D7` | 85 |
| 1.2 | the comma has one owner: written after the last element of a broken container, taken out of a joined one.  Before it is built, a probe for any comma the grammar gives a meaning | `D10` | 27 lines |
| 1.3 | the pattern repetition `( V )*` is recognised by its place in a pattern, not by `)` before `*` or `+` | `D1` | 462 |
| 1.4 | a struct literal is a name followed by `{` in expression position; the lower-case test goes | `D8` | 405 vectors in the tests |

## Stage 2 — statements

| Step | Change | Closes | Compared with |
|---|---|---|---|
| 2.1 | a block's content is grouped into statements by the rule above, and each statement starts a line | `D4`; two statements written on one line (491 places in `selfhost/src` and `lib/`, 2,886 in the tests) | byte-identical to the step before on every file where no statement shares a line; elsewhere the delta is confined to those lines |
| 2.2 | a line that continues a statement is indented one step past the statement's first line | `D5` | the delta is indentation only, on continuation lines |
| 2.3 | an `if` / `else` chain is one statement with one shape: when one arm is broken every arm is, and `else` follows its `}` on the same line | `D3` | confined to chains |

After 2.1 the one-layout count is expected to fall from all files to the files that hold
a statement written over lines outside every bracket (130 such statements in formatted
`selfhost/` and `lib/`) or a construct a later step owns.  That prediction is checked
before stage 3 starts.

## Stage 3 — the rulings on blocks and containers

One step a ruling, in this order; each has its page, its golden and its predicted count.

| Step | Ruling | Page |
|---|---|---|
| 3.1 | `Q1`: a block that holds a statement is broken; a value block stays inline when it fits | [q1](q1-statement-blocks.md) |
| 3.2 | `Q2`: an enum of at most three variants, each of at most two fields, on one line when it fits | [q2](q2-enum-variants.md) |
| 3.3 | `Q4`: a struct definition of one field on one line when it fits | [q4](q4-bodies-and-definitions.md) |
| 3.4 | `Q4`: a lambda or an operator whose body is one value stays inline when it fits; a named `fn` is always broken.  Closes `D6` | [q4](q4-bodies-and-definitions.md) |
| 3.5 | `Q3`: a vector of struct literals, and a literal that holds one, on one line when no element spans lines and it fits | [q3](q3-vectors-of-literals.md) |
| 3.6 | `Q10`: a container too wide for its line is one element a line, a vector of scalars packed | [q10](q10-wide-containers.md) |
| 3.7 | `Q11`: a call keeps its opening line around a last argument that spans lines; a vector or a literal around an only element | [q11](q11-opening-line.md) |

`Q11` is last because it amends `Q3`.  `Q5` is step 0.4 and is checked by every step.

## Stage 4 — comments and blank lines

| Step | Change | Ruling |
|---|---|---|
| 4.1 | `src/lsp.rs::doc_block_above` does not take the comment that opens a file — the licence header, or the first block when a blank line follows it.  A test in `tests/lsp_doc_block.rs`, red first.  Closes `D9`; no formatter change | `Q6` |
| 4.2 | the blank line between a comment block and the declaration it documents is taken out, except under the comment that opens the file | `Q6` |
| 4.3 | one blank line between two top-level items when either has a body that spans lines, above the comment that belongs to the second; one above a section marker between top-level items | `Q8` |
| 4.4 | goldens that pin what is ruled to stay: one space before a trailing comment, a comment after `{` as the block's first line, no marker changed | `Q7`, `Q9` |

4.1 is independent and may land at any point.  4.3 needs 3.3 and 3.4, which decide
whether a body spans lines.

## Stage 5 — expressions join and break by rule

| Step | Change | Sites in `selfhost/` and `lib/`, formatted |
|---|---|---|
| 5.1 | a statement written over lines outside every bracket is joined when it fits | 58 of 130 |
| 5.2 | a statement too wide for its line breaks at the operators of its lowest precedence, each operand on a line that starts with the operator, as the tree writes it | the other 72 |
| 5.3 | a wide condition breaks at its operator before it breaks inside a parenthesis or an index | `D2`: 365 containers |
| 5.4 | the one-layout count is zero and the instrument becomes a test | — |

5.2 and 5.3 hold choices the tree does not settle — which operators form a chain, what an
operand that is itself too wide does, how a condition's `{` is placed after a broken
chain.  They are put to the owner as rulings, each with its alternatives built and
measured, before the step is built.  A break before a `.` and a break after `=` get no
rule: the tree has neither.

## Stage 6 — cutover

README § Phase C, unchanged: `LOFT_FMT_WIDTH` goes, each tree is formatted in a commit
that changes nothing else, the same-answer run and the validation pass run over what was
formatted, the two CI jobs become required, the prototype files leave `tools/fmt/`.

## Order and what may run beside what

```
0 → 1 → 2 → 3 → 5 → 6
            ↘ 4 ↗        4.1 at any point; 4.3 after 3.4
```

Stage 0 comes first because every later gate is one of its instruments.  Stage 2 comes
before the rulings because `Q1` is ruled "after `D4`" and three defects are statement
defects.  Stage 5 comes last because it needs rulings not yet made.

## The prediction this design is held to

- `tools/fmt/whole.loft` grows from 756 lines to about 1,500: statements 120, the rulings
  250, comments and blank lines 100, operator chains 200, the instruments in the harness
  the rest.  A stage that takes twice its share is stopped and re-read before it goes on.
- No step needs a second step to be testable, and no step changes a hunk outside its class.
- After stage 3 the compiler and the libraries change in about half the hunks they change
  in today ([q5](q5-exemplars.md): 26,300 to 13,094 for `selfhost/src`); after stage 5 a
  file that is formatted has one layout.

## Not decided here

- The rulings of stage 5.
- Whether the test corpus is ever held to the format (README `Q0`).
- The crash on a line of several thousand columns: a compiler defect to reproduce on
  `main` and fix or file on its own.
