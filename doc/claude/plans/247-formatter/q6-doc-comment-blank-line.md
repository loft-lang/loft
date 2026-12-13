<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Q6: the blank line under a comment that documents a declaration

Ruling `Q6` of [the comment rules](comments.md#rulings-the-owner-makes): a comment block,
a blank line, a declaration — does the formatter take the blank line out?  This rule moves
blank lines only, so nothing was built: the sites were counted from the source with the
documentation reader's own rule (`src/lsp.rs::doc_block_above`), and that count was checked
against `loft def` on four of them.  Measured on commit `5dc5ddbcf`.

## What the reader does now

It skips blank lines between the declaration and the comment above it, takes `//` and `///`
lines upward until code or a section marker, and calls that the documentation.  So a block
set apart by a blank line is already the declaration's documentation; the formatter cannot
change what is documented, only whether the source shows it.

The same rule reads a file's licence header as the documentation of its first declaration:

```
$ loft def TopItem selfhost/src/script.loft
struct TopItem { pub end: integer, pub item: text, pub start: integer }
    Copyright (c) 2026 Jurjen Stellingwerff
    SPDX-License-Identifier: LGPL-3.0-or-later
```

That is so in 6 files of the code that is not a test, 222 cells and kernels, and 480 test
programs (`D9`).

## The sites

Declarations with a comment the reader takes and a blank line between:

| | Code that is not a test | `default/` | Cells and kernels |
|---|---:|---:|---:|
| declarations | 12,190 | 770 | 1,058 |
| comment touches the declaration | 7,338 | 468 | 162 |
| **a blank line between** | **72** | **39** | **173** |
| … the licence header or the comment that opens the file | 6 | 0 | 173 |
| … a `///` block | 0 | 34 | 0 |
| … the block follows code with no blank line above it | 42 | 0 | 0 |
| … the lines under a section marker | 19 | 4 | 0 |
| … a `//` block with a blank line on both sides | 5 | 1 | 0 |

- The 34 in `default/` are the published reference of the standard library written
  `/// text`, blank, `pub fn`.
- The 42 are 41 in `lib/lexer.loft` and `lib/parser.loft`, an older layout: the comment
  sits under the closing `}` of the item before, then a blank line, then the declaration it
  describes (`// The last scanned thing`, blank, `enum Scanned {`).
- The 173 in the cells are the licence header.

## The alternatives

| | The formatter | The reader | What changes |
|---|---|---|---|
| **A** | leaves blank lines as written | as now | nothing; `D9` stays |
| **B** | takes the blank line out under every comment block above a declaration | as now | 284 sites; in 179 files the licence header is joined to the first declaration |
| **C** | takes it out, except under the comment that opens the file, which keeps one blank line after it; where the block followed code directly, the blank line goes above the block | does not take the comment that opens a file when a blank line follows it or it holds the licence | 105 blocks joined to their declaration, 42 of them with the blank line moved above; `D9` closed |
| **D** | leaves blank lines as written | a blank line ends the block, as in Rust | no line changes; 105 declarations lose their documentation, 34 of them in the standard library's reference; `D9` closed where a blank line follows the header (519 of 708 files) |

`rustfmt` is A: it leaves the blank line under `/// Doc of a.` where it is.

## The premises, probed

- **"The readers skip the blank line, so removing it changes no documentation."  Holds**:
  read in `doc_block_above` and seen on `Scanned`, `Parser.suffixes`, `single.exp` and
  `TopItem`, each answering the block the count predicted.
- **"A block set apart by a blank line is a note about the group, not documentation."  Does
  not hold.**  Outside the licence headers, 75 of the 105 are plainly the declaration's own
  text (the 34 `///` and the 41 in the two libraries); 23 are the lines under a section
  marker, where the note may be the group's.
- **"There is one reader."  Does not hold.**  The package reader that fills a library's
  published interface (`src/documentation.rs::parse_pkg_api`, behind `loft api`) ends a
  block at a blank line, where the one behind `loft def` and hover skips it.  The 41 blocks
  in `lib/lexer.loft` and `lib/parser.loft` are documentation to one and nothing to the
  other.  With the blank line taken out the two agree.
- **"The reader's rule is safe to copy into the formatter."  Does not hold as it stands**:
  copied as it is, it joins the licence header to the first declaration.  The reader and the
  formatter need the same exception.

## Recommendation

**Ruled (owner, 2026-12-11): C.**  A comment block above a declaration touches it, with one blank line above the
block; the comment that opens a file — the licence header, or the first block when a blank
line follows it — is the file's and keeps a blank line after it; and the reader is given
that same exception, which closes `D9`.  It changes 105 sites in the code and the standard
library, makes the source say what `loft def` already answers, and stops 708 declarations
from being documented by a licence.

A is the choice if the formatter should move no blank line; `D9` is then fixed in the reader
alone.  D changes the published reference.  B is not safe.

Not decided by this ruling: the 23 blocks under a section marker.  The marker ends the
block, so what is joined is the lines between the marker and the declaration; where those
describe the group, the writer moves them above the marker.
