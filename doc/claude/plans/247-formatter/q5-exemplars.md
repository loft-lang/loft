<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Q5: the exemplars, and the four rulings run together

Ruling `Q5` of [the validation pass](validation.md#rulings-the-owner-makes): which files
must come through the formatter unchanged?  To answer it the rulings made so far (`Q1`–`Q4`)
were put into one variant of the formatter and run over every file of the code that is not
a test (352 files) and every tenth test program (102).  `D4` is not in the variant.
Measured on the build of commit `5dc5ddbcf`.

## What the four rulings do together

Hunks: places where the formatted file differs from the file as written.

| Tree | Files | Lines | Hunks today | Hunks, rulings | Lines today | Lines, rulings | Unchanged today | Unchanged, rulings |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `selfhost/src` | 300 | 285,831 | 26,300 | **13,094** | 311,331 | 339,410 | 1 | 5 |
| `default/` | 7 | 5,535 | 388 | 417 | 5,590 | 5,678 | 4 | 3 |
| `lib/` | 11 | 4,685 | 196 | 221 | 4,509 | 5,027 | 0 | 0 |
| `tools/` | 34 | 13,568 | 877 | 1,023 | 14,459 | 15,975 | 0 | 0 |
| tests, every tenth | 102 | 8,733 | 415 | 593 | 9,799 | 10,160 | 22 | 10 |

- The rulings halve what the formatter changes in `selfhost/src`.
- They change more in `default/`, `lib/`, `tools/` and the tests: those trees write a guard
  on one line (`if pos < 0 { return false; }`), which `Q1` breaks.  That cost was in `Q1`'s
  table; this is it measured with the other rulings in place.
- `selfhost/src` grows by a fifth against the file as written under either formatter.  The
  growth is not from these rulings: 11,514 of its lines pass 100 columns and are broken, a
  container to one element per line.  That is `Q10`.

## The alternatives

| | The exemplars are | Checked now |
|---|---|---|
| **A** | the files the owner names as well laid out | no file is named |
| **B** | the four files of the standard library the formatter left unchanged — this plan's first recommendation | fails on `Q1`: `default/03_text.loft` now changes in 6 places, each a guard on one line |
| **C** | measured: every file that comes through unchanged is an exemplar, and stays one | 8 files of the code that is not a test, 1,083 lines |

C's list under the four rulings: `default/04_stacktrace.loft`, `06_json.loft` and
`07_reflect.loft`; `selfhost/src/cgen_natives.loft`, `cgen_switch.loft`, `frame.loft`,
`lil_test.loft` and `run_image.loft`.  Eight more files are one hunk away and twelve are
two away.

## Recommendation

**Ruled (owner, 2026-12-11): C, with A on top.**  The list is a file in the repository, written by the formatter's own
run and only ever growing: a change to the formatter that takes a file off it fails a test
and has to say which ruling did it.  It needs no judgement to start and it records each
ruling's effect as the list grows.  A file the owner names that is not yet unchanged is
entered as a target, with the hunks that separate it; those hunks are then read as defects
or as questions.

B is withdrawn: a ruling has already overruled one of its four files.

## Re-running it

The variant is the formatter with the four rulings' conditions set as ruled.  Each file is
formatted through the harness
(`LOFT_FMT_FILE=<file> LOFT_FMT_PRINT=1 loft --interpret <variant>.loft`); a hunk is a run
of lines that differ from the source, trailing white space aside.
