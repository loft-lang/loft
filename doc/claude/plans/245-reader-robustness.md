<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN245 — Every reader of outside data holds against malformed input

## Status

Open, `status:next` on [loft-lang/plans#245](https://github.com/loft-lang/plans/issues/245).  No phase built yet.  The
cells that guard the defects already fixed are the first entries of the P0 census:

| Reader | Rule | Cell |
|---|---|---|
| render, copy, `==`, typed parse of deep data | `@FR-F-Render-Child` | `rules/formatting/F-Render-Child/data-of-any-depth-renders-copies-and-compares.loft` |
| text slice bounds | `@FR-Slice-Value` | `rules/collections/Slice-Value/a-bound-past-the-integer-width-clamps-as-any-other.loft` |
| `f#read(n)` count | `@FR-R-TypedRead` | `rules/rewrites/R-TypedRead/a-count-that-is-not-the-width-reads-what-the-file-holds.loft` |
| `f#read as character` | `@FR-R-TypedRead` | `rules/rewrites/R-TypedRead/a-character-read-is-a-scalar-value-or-null.loft` |
| `reserve` count | `@FR-Col-Capacity` | `rules/collections/Col-Capacity/a-reservation-no-store-can-hold-reserves-nothing.loft` |
| `T.parse` into a narrow field | `@FR-L-Narrow-Spare` | `rules/layout/L-Narrow-Spare/a-parsed-number-the-width-cannot-hold-is-a-misfit.loft` |

## Goal

Every place loft reads data it did not write — a document, a file, a store image, a socket frame, an image or font or model — answers a malformed input as the language says it must, on both backends, within a time and memory bound linear in the input. Each reader carries a generator-driven test that holds it there.

## Why

The program fuzzers of @PLN53 drive SOURCE text through the compiler, and @PLN89's differential oracle compares programs the suite already holds. No harness drives the DATA readers. Hand probes of those readers found about twenty defects in one pass, in five classes:
- nesting depth that runs out of stack;
- counts trusted before they are checked against the bytes present;
- offsets narrowed to 32 bits;
- a missing range test on a narrow value;
- scans whose cost grows faster than the input.

The C backend and the interpreter often disagreed on the same bytes. Each of these defects is one generator away from a test.

## Phases

- **P0 — the reader census (S).** List every reader of outside input on both backends and in the published libraries, with the rule it answers to: `T.parse` / `json_parse`, `text as T`, `f#read` in its forms, `store_load` (whole and paged), `file_map`, the WebSocket and HTTP frames, `cbor`, and the library decoders (PNG, TTF, GLB, markdown, glob). Rows go in a companion `readers.md`. Validated by `make` listing each row's guard (none yet = an open row).
- **P1 — the budget oracle (M).** One harness runs an input through a reader on `--interpret` and `--native` (the C built with ASan and UBSan), under `LOFT_TIMEOUT` and the memory ceiling. It asserts that both backends answer the same, that nothing crashes or leaks, and that time and memory stay within a bound linear in the input. A probe first: the oracle must go red on a build with a known defect from the census (the `@falsified-at` receipts name them).
- **P2 — generators per format (M).** Structured generators, not byte flips: nesting depth and width, numbers at each width's edges, invalid UTF-8 and surrogates, counts at 0, past the remaining bytes and past 2^31/2^32, offsets past either end, shared and cyclic references for graph formats. One reader per step, each step with its own red-first cell.
- **P3 — the libraries (M).** Each decoding library's testbed gains the same oracle over its decoder, run by its own CI (LIBRARY_AUTHORING.md § The testbed).
- **P4 — continuous (S).** The generators run nightly at larger sizes. A new failure becomes a suite cell under its rule; nothing is kept only as a fuzz corpus.

## Documentation

- TESTING.md: where a reader's robustness cell goes and how to run the oracle.
- STDLIB_FILES.md / STDLIB.md: each reader's limits, stated where the reader is documented.
- formal: a rule for each reader limit that no rule states yet (the counted `f#read`), with its guard.
- LIBRARY_AUTHORING.md: a decoding library ships the oracle on its testbed.
- CHANGELOG.

## See also

@PLN53 (program-level fuzzing), @PLN89 (differential oracle), formal/stores.md `(S-Sound)`.
