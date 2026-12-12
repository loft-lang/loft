<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Comments

Phase V3 of [the formatter plan](README.md): what `loft fmt` does with a comment, and how
loft source organises comments that run over several lines and comments that document a
declaration.

## What loft has

- **One comment form.**  `//` to the end of the line.  There is no block comment, so a
  comment of several lines is several `//` lines in a row.
- **A doc comment is a position, not a spelling.**  The comment block directly above a
  declaration documents it; `loft hover`, the language server and the library docs read it
  there.  Both `//` and `///` count.  In `default/` the two differ: `///` is published as the
  user's reference and `//` is a maintainer's note that never is
  ([CODE.md § Doc Comments](../../CODE.md#doc-comments)).
- **A section marker** (`// ── name ──`) names the group below it and belongs to no
  declaration.
- **Machine-read comments.**  `// @NAME:`, `@TITLE`, `@EXPECT_ERROR`, `@ARGS`, `// Example:
  @AAA-###`, the `@FR-` and `@C` citations, `@falsified-at`, `@no-split`, and the licence
  header are read by tools, some by line and column.

How the tree writes them (`selfhost/` and `lib/`, 304,713 lines; then `default/`):

| | `selfhost/` + `lib/` | `default/` |
|---|---:|---:|
| comment lines on their own line | 29,989 | 2,452 |
| trailing comments (after code) | 83 | 1 |
| … of those padded to a column | 15 | 0 |
| comment lines over 100 columns | 363 | 10 |
| a comment line continuing a trailing comment, aligned under it | 0 | 0 |
| section markers | 96 | 41 |
| declarations documented with `//` | 7,863 | 202 |
| declarations documented with `///` ([the libraries and the tests](q9-doc-comment-spelling.md) write more) | 34 | 305 |
| … with a blank line between the comment and the declaration | 336 | 39 |
| … of those, the licence header or the comment that opens the file | 179 | 0 |

A loft comment is a block above the code it speaks of.  The trailing comment is one line in
3,700.

## What the formatter does now

A comment's text is kept as written.  A comment alone on a line is indented with the code
around it.  A trailing comment stays on its line, one space after the code.  A comment
inside a container breaks the container, one element a line.  The blank line between a doc
comment and its declaration is kept, and so is a missing blank line before the comment.

## The rules proposed

1. **A comment's text never changes.**  No rewrapping, no joining of short lines, no space
   put after `//`, no `//` turned into `///`.  A tool reads some comments by line, a table or
   a drawing in a comment is laid out by hand, and commented-out code is code.  A comment
   line over the budget is reported by the census and is the writer's to shorten.
2. **A comment block stays whole.**  Consecutive comment lines stay consecutive, in order,
   at one indent, and nothing the formatter moves is put between them.
3. **A comment alone on a line takes the indent of the code that follows it.**  Before a
   closing `}` it takes the indent of the block's body.
4. **A doc comment touches its declaration** (`Q6`).  The blank line above the block follows
   the rule for the item it belongs to (`Q8`).
5. **A trailing comment stays after its statement's last token, one space after it**
   (`Q7`).  When phase T breaks the statement over lines, the comment follows the last line.
6. **A section marker between top-level items has a blank line above it** (`Q8`).  Below it,
   and around a marker inside a body, the blank line is the writer's.
7. **The licence header is the file's first lines and a blank line follows it.**

## Rulings the owner makes

- **`Q6` — the blank line between a doc comment and its declaration.**  **Ruled (owner,
  2026-12-11): the formatter takes it out and puts one blank line above the block; the
  comment that opens a file — the licence header, or the first block when a blank line
  follows it — is the file's and keeps a blank line after it; the reader
  (`src/lsp.rs::doc_block_above`) is given the same exception.**  The reader skips the blank line already, so 105 blocks in the code and
  the standard library are documentation the source shows as set apart (34 of them `///`
  lines of the published reference).  The same reader answers a licence header as the
  documentation of the first declaration in 708 files, which the exception closes
  ([validation.md](validation.md#defects) `D9`).  The four alternatives and the sites:
  [q6-doc-comment-blank-line.md](q6-doc-comment-blank-line.md).
- **`Q7` — trailing comments in a column.**  The first design aligned a run of trailing
  comments to one column.  **Ruled (owner, 2026-12-11): one space after the code, never a
  column.**  The
  code the check runs over has 77 trailing comments, 68 of them written that way, and no
  column; its 11 runs are written ragged.  `rustfmt` does line up the comments of
  consecutive fields, variants and list elements: that rule rewrites 29 more comments here,
  doubles the comment lines past 100 columns, and turns a one-line change into a rewrite
  of the run.  The 55 columns made by hand are in `tools/` and the tests, 52 of them on
  statements, where `rustfmt` makes none either.  The five alternatives and the counts:
  [q7-trailing-comments.md](q7-trailing-comments.md).
- **`Q8` — blank lines around a section marker and between top-level items.**  The formatter
  inserts no blank line anywhere, and neither does `rustfmt`.  **Ruled (owner, 2026-12-11): one blank
  line between two top-level items when either has a body that spans lines, above the
  comment that belongs to the second; one above a section marker between top-level items;
  anywhere else the blank line is the writer's, zero or one.**  The compiler and the libraries write
  the first in 11,217 of 11,305 pairs and the second above 246 of 253 markers; a rule that
  also wants a blank line below a marker splits 40 markers from the comment they head, and
  one that counts attribute lines puts 419 blank lines into the families of `default/`.
  The cost is 2,742 lines put into the cells and the tests, which pack.  The alternatives
  and the counts: [q8-blank-lines.md](q8-blank-lines.md).
- **`Q9` — `//` or `///` for a doc comment outside `default/`.**  **Ruled (owner, 2026-12-11): no
  rule, and the formatter changes no marker.**  Outside `default/` no reader tells the two spellings
  apart.  The compiler writes `//` only; the published libraries write both, in 37 of 47
  packages, and the tests write `///` on 172 functions — 12,656 blocks to 884 over all of
  it.  A spelling rule changes no answer a reader gives and costs 884 blocks at the least;
  the rule of `default/` brought to the libraries is every reader and 4,905 blocks or
  more, for 39 notes that reach a library's documentation.  The formatter can enforce none
  of them.  The five alternatives and the counts:
  [q9-doc-comment-spelling.md](q9-doc-comment-spelling.md).

## Verify

- **No comment's text changes**: the sequence of comment texts of a file and of its formatted
  text is byte-identical, over the whole tree.  Today's harness compares the count only.
- **Each rule**: a golden test in `tests/host_call.rs`, red first.
- **`Q6`**: `loft hover` on a sample of declarations answers the same documentation before
  and after formatting.
