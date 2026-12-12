<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Q9: `//` or `///` for a comment that documents a declaration

Ruling `Q9` of [the comment rules](comments.md#rulings-the-owner-makes): outside `default/`,
is one of the two spellings the right one, and does anything enforce it?  Nothing was
built: the blocks were counted from the source with the documentation reader's own rule,
over this repo at commit `c1c31eec1` and over the published libraries as they are checked
out beside it (`loft-libs-core` `401c304`, `-game` `d381cb9`, `-graphics` `628ced6`,
`-world` `e704cbe`), and the two readers were run on one probe package.

## What reads the spelling

| Reader | In `default/` | Anywhere else |
|---|---|---|
| `gendoc`, the published reference | `///` documents, `//` is a maintainer's note | not run |
| `loft def`, hover (`src/lsp.rs::doc_block_above`) | the same | both spellings document |
| `loft api`, the registry (`src/documentation.rs::parse_pkg_api`) | not run | both spellings document |
| `scripts/api_lint.py`, `scripts/doc_review.py` | `///` only | both |

So the two spellings mean two things in one tree and one thing in every other.  On the
probe package a `// note` under a `///` line of a `pub` item is printed by `loft api` and
by `loft def` as documentation.

## What is written

Declarations with a comment block above them, by the spelling of the block:

| | `//` | `///` | both in one block |
|---|---:|---:|---:|
| `selfhost/src` | 6,894 | 0 | 0 |
| `lib/` of this repo | 187 | 34 | 0 |
| `tools/` | 274 | 0 | 0 |
| cells and kernels | 113 | 0 | 0 |
| tests of this repo | 2,330 | 172 | 0 |
| published libraries, source | 1,800 | 641 | 30 |
| published libraries, tests | 1,058 | 7 | 0 |
| **outside `default/`** | **12,656** | **854** | **30** |
| `default/`, `pub` | 0 | 295 | 10 |
| `default/`, not `pub` | 198 | 4 | 0 |

- The compiler never writes `///`.  The 34 in `lib/` are in two files.
- **The published libraries write both**: 37 of the 47 packages use the two spellings
  side by side, 9 only `//`, 1 only `///`.  On `pub` items it is 1,274 to 362.
- The tests write `///` on 172 functions nothing publishes.
- `default/` is the one tree with a rule, and keeps it: every `pub` item is `///`.
- The 30 blocks that hold both are a `///` block closed by the machine-read citation
  `// Example: @AAA-###` (34 of their 46 `//` lines, the rest its continuation).  The
  same citation stands in 312 more `pub` blocks written in one spelling.

## The alternatives

- **A — no rule.**  The formatter changes no marker; outside `default/` the two spellings
  stay one thing and the writer's.  Today.
- **B — `//` is the spelling outside `default/`.**
- **C — the rule of `default/` everywhere**: `///` documents, `//` is a note.  Rust's.
- **D — `///` on a `pub` item, `//` on anything else**, in every tree.  A kind rule, and
  what `default/` writes now.
- **M — a block that holds a `///` line means it**: its `//` lines are notes; a block of
  `//` lines alone documents as now.  No block is respelled.

| | Blocks to respell | A reader changes | Can the formatter do it |
|---|---:|---|---|
| **A** | 0 | no | — |
| B | 884 | no | only by knowing it is not in `default/`, where the same rewrite unpublishes the reference |
| C | 12,656 | all four | no: it cannot tell a note from documentation |
| D | 4,905 | all four | the same |
| M | 0 | two | — |

## Premises

- **"The tree says `//` 7,863 times to 34."  Too narrow.**  That is the compiler and
  `lib/`.  With the libraries and the tests it is 12,656 to 884, and the libraries, which
  are published as the standard library is, write `///` on one documented declaration in
  four.
- **"The 34 are left to their authors."  Holds as far as it goes**: nothing reads them
  differently, so nothing breaks.
- **"A convention for writers is enough."  Does not hold.**  The tree is 93% `//` and 884
  blocks are written `///` all the same, in 37 packages and 172 tests; a convention that
  is not checked is not followed.
- **"Notes above a declaration reach the published documentation of a library."  Holds,
  rarely**: 39 of the 1,666 documented `pub` items of the libraries name a tracker item, a
  compiler source file or a TODO.  In `selfhost/src` it is 349 of 3,008, and nothing
  publishes those.
- **"In a block of both, the `//` lines are notes" (M).  Does not hold.**  They are the
  `Example:` citations; M would drop the citation from 30 items and leave it on 312.
- **"The formatter can enforce a spelling."  Does not hold.**  B makes its output depend
  on where the file lives, and C and D need to know what a comment is for.

## How the two enum rules fit

*Kind, count, then fit* is D: the kind is `pub`.  It is the rule `default/` already keeps,
and the dearest but one to bring to the other trees.  The second rule has nothing to say
about a marker.

## Recommendation

**Ruled (owner, 2026-12-11): A — no rule, and the formatter changes no marker.**  Under every alternative the
formatter leaves the marker alone, so that half is not in question.  A spelling rule
outside `default/` would change no answer any reader gives; it costs 884 blocks at the
least, and the one that has a reason behind it — a library is published as the standard
library is, so its notes should stay out as they do there — is C or D: every reader and
4,905 to 12,656 blocks over five repositories for 39 notes.  That is a change to what a
library's documentation is, and belongs in a plan of its own if it is wanted.
