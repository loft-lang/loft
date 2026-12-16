<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# P13 — "cannot" claims of the user docs: the first probe

**Status: a first probe, 2026-12-16, on `tuxedo-loft2` at `84317bd51` (a release build in a
cloud session).  The premise holds: of 28 claims run, 22 hold and 6 are stale, four of them
one passage.  The lint and its ratchet are not built.**  The pass is defined in
[README.md § P13](README.md#p13--cannot-claims-expire-xss); the cells and the counter are in
[probes/p13-cannot-claims/](probes/p13-cannot-claims/).

This file was written on `laptop-superinstructions`, whose docs are older than the build that
was measured.  Every line number below is the doc's at `84317bd51`.

## What ran

| instrument | cells | interpreter | `--native` | `--native --ship` | store records |
|---|---:|---:|---:|---:|---:|
| hand cells, one claim each, the expected answer written first (`h`, `s`, `r`) | 31 | 31 | 31 | 31 | 31 |

`LOFT=target/release/loft probes/p3-field-links/run_probes.sh probes/p13-cannot-claims`.  A cell
that expects a refusal names the start of its message.  `h` cells are claims that hold, `s`
cells claims that are stale, `r` cells measure a ruling no user doc states yet.

**The census.**  `probes/p13-cannot-claims/claims.py` lists the lines of the ten user docs that
state a restriction, and those that carry no citation on the same line:

| doc | lines with a claim | with no citation on the line |
|---|---:|---:|
| `LOFT.md` | 33 | 31 |
| `LOFT_CONTROL.md` | 44 | 38 |
| `LOFT_DATA.md` | 37 | 33 |
| `LOFT_DECLARATIONS.md` | 47 | 42 |
| `LOFT_DESIGN.md` | 20 | 20 |
| `LOFT_LITERALS.md` | 23 | 23 |
| `LOFT_OPERATORS.md` | 30 | 24 |
| `LOFT_TEST.md` | 14 | 13 |
| `STDLIB.md` | 14 | 14 |
| `CAVEATS.md` | 16 | 15 |
| total | 278 | 253 |

The second column is an upper bound: a citation on a neighbouring line of the same paragraph is
not seen.  About 150 of the 278 are refusals a program can show (`is refused`, `cannot`,
`compile error`); the rest are `never` and `has no` sentences, many of them guarantees and not
restrictions.  The lint P13 asks for has to tell the two apart, which this counter does not.

**The sample is not a rate.**  The 28 claims were picked toward what the rulings of 2026-12
touched, so 6 stale of 28 says the premise holds and nothing about the other 250.

## Stale

| cell | where | the doc says | the build answers |
|---|---|---|---|
| `s01` | `LOFT_DATA.md:156`–`160`, § Write `&` | growing the container ends a place: the program is refused | `5 4` — the write through the link lands |
| `s02` | `LOFT_DATA.md:163`–`167` | *"cannot remove from `v` while `c` references an element of it"* | `2 5` — the link follows its element |
| `s03`, `s04` | `LOFT_DATA.md:169`–`173` | an element handed with its container to a function that removes from it is rejected, *"so the write would be lost either way"* | `3 2` read, `2 99` written — the element follows, the write lands |
| `s05` | `LOFT_OPERATORS.md:327` | integer, float and boolean to `text` are "Format-only": assign through interpolation | `m as text` answers `7` |
| `s06` | the `loft-write` skill, `SKILL.md:692` | *"Reassigning a `text` parameter works — `msg = msg + "!"`"* | refused: `` `msg` is a parameter and is not assigned `` |

- **`s01`–`s04` are one passage**, and the largest finding.  It lists *"all five things that end
  a place"*; C13 (a link follows its element, @C191, @C193) took two of the five away, and the
  quoted error is one these programs no longer get.  Replacing the container is still refused
  (`h22`).  The other two of the five — a write to a key field through the link, and overwriting
  a record the link points into — were not run.
- **`s06` reaches furthest.**  Every agent loads that skill before it writes loft, so the line
  teaches a spelling the compiler now refuses (value-or-place VP-R1).
- **`s05` is stale by omission**: the row predates C6 (`x as text` is the shorthand for `"{x}"`).

## Hold

`h01`–`h22`: the claim's program is refused on every configuration, with the message the cell
names.  Three of them carry a note.

| cell | claim | note |
|---|---|---|
| `h01` | `LOFT_DECLARATIONS.md:77`, and `SKILL.md:200`: a `&` parameter that is never mutated is a compile error | **expires with VP-R11** (ruled, not built: `&` is a permission, never refused).  The day that step lands, both lines are stale and this cell turns red — the case P13's ratchet exists for |
| `h02` | `LOFT_DECLARATIONS.md:118`: a binding-const parameter (`const p: T`) is not wired | holds as `Expect token )`, a parse error that names no cure; the doc's reason is a plan phase ("Phase 1 ships …"), which a user doc does not say (DOC_QUALITY § D) |
| `h21` | `LOFT_DECLARATIONS.md:448`: built-in type keywords are reserved and cannot be shadowed | holds for a type (`struct integer`).  A VARIABLE named `integer` is accepted and prints its value, so "reserved" says more than the build does |

## Beside the claims

Three cells state a ruling the user docs do not carry yet, each as ruled on every configuration:
`r01` and `r02` (`=` on a parameter and on a loop variable, VP-R1), `r03` (a link whose own
element is removed names the removed object, C14).

**For P6** (presence and narrowing): `r01` is the idiom other languages bring, `x = x ?? 0` at
the top of a function.  It is refused as ruled, and the message offers two cures: a new name, or
`x: &integer?`.  For this idiom the second writes the default into the caller's variable.
Whether the message should offer it where the right side is `x ?? …` is a question for that
pass, not a finding here.

## Not run

- `LOFT_DATA.md:55`: a slice of read-only bytes is refused on write.  It needs a mapped file.
- The two remaining ends of a place (above).
- The roughly 120 other refusal claims, and every `never` and `has no` sentence.
- `#width 32` and `--html`.

## What P13 still needs

1. **The lint.**  `claims.py` is a counter with a crude pattern.  P13 asks for one that tells a
   restriction from a guarantee, reads a citation anywhere in the claim's paragraph, and fails
   when the count of uncited claims rises (`doc_lint.py` or `rule_tags.py fences`).
2. **A cell per claim.**  The `h` cells are that for 22 claims, in the probe directory; a claim
   a rule states wants its cell in the suite under that rule, cited from the doc line.
3. **The stale text corrected**, where it lives: `LOFT_DATA.md` § Write `&`, the conversion
   table's row, and the skill's line.  Not done here: the docs on this branch are behind the
   build, so the edit belongs on `tuxedo-loft2`.
4. **The README's row** for P13 still reads "not started" on both branches; it is left to the
   join, since the status table differs between them.
