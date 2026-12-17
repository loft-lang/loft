<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# P13 — "cannot" claims of the user docs: the first probe

**Status: a first probe, 2026-12-16, on `tuxedo-loft2` at `84317bd51` (a release build in a
cloud session).  The premise holds: of 28 claims run, 22 hold and 6 are stale, four of them
one passage.  Routes round the refusals that hold found one defect, a silent wrong answer
(P13-D1: an append through a link is not given by the walk), now fixed.  The lint and its
ratchet are not built.**  The pass is defined in
[README.md § P13](README.md#p13--cannot-claims-expire-xss); the cells and the counter are in
[probes/p13-cannot-claims/](probes/p13-cannot-claims/).

This file was written on `laptop-superinstructions`, whose docs are older than the build that
was measured.  Every line number below is the doc's at `84317bd51`.

**Run again on `15f252548`**, the same evening, with that tree's own `default/`: the same 53 of
57 right, the same four cells P13-D1, the same answer under `LOFT_NO_WALK_PLAIN=1`.  The first
runs of the `w` and `x` cells used the binary of `84317bd51` beside this branch's older
`default/` (a `loft` binary reads the standard library next to it), so this second run is the
receipt.

## What ran

| instrument | cells | interpreter | `--native` | `--native --ship` | store records |
|---|---:|---:|---:|---:|---:|
| hand cells, one claim each, the expected answer written first (`h`, `s`, `r`) | 31 | 31 | 31 | 31 | 31 |
| routes round a refusal that holds (`w`, `x`), the answer worked out from the rule | 26 | 22 | 22 | 22 | 26 |

`LOFT=target/release/loft probes/p3-field-links/run_probes.sh probes/p13-cannot-claims`.  A cell
that expects a refusal names the start of its message.  `h` cells are claims that hold, `s`
cells claims that are stale, `r` cells measure a ruling no user doc states yet; `w` and `x`
are § Routes round a refusal.  The four cells that are not right are P13-D1, each with its
answer of today on a `// TODAY:` line.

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

## Routes round a refusal

A claim that holds says the DIRECT spelling is refused.  It does not say the thing refused
cannot be reached another way, and a claim run in the doc's own form never asks.  So for the
refusals that hold, the second question is: by which other route does a program get there, and
what does it answer?  This is where the pass finds a fault of the language and not of a doc.

### A write to a vector while a walk runs over it — P13-D1

`LOFT_CONTROL.md` § Mutation guard: appending to a collection while iterating over it is a
compile error (`h13`).  The rule is wider than the refusal: `(I-Position)` says the walk follows
the element it gave last *"while v changes, whoever changes it"*, that an element appended ahead
*"is given in its turn"*, and that *"the route the write took makes no difference"*.

The matrix: `v = [1, 2]`, each round appends while fewer than ten rounds have run.  By the rule
every append is ahead of the walk and is given, so the walk makes 11 rounds over 11 elements.

| cell | the route of the write | answers | plain walk |
|---|---|---|---|
| `w00` | none (the control) | `2 2` | yes |
| `h13`, `w04` | `v += …`, `b.v += …` in the body | refused | — |
| `w01` | a called function | `11 11`, warns `loop-without-end` | no |
| `w05` | a second parameter handed the same vector | `11 11` | no |
| `w06` | a closure that captured the vector | `11 11` | no |
| `w07` | a method of the holder | `11 11`, warns | no |
| `w08` | a link bound INSIDE the body | `11 11` | no |
| `w16` | a link bound before the loop, `w.insert(len(w), e)` | `11 11` | no |
| **`w02`** | **a link bound before the loop, `w += [e]`** | **`4 2`** | **yes** |
| **`w03`** | **a link to the struct that holds the vector** | **`4 2`** | **yes** |
| **`w09`** | **the same link, one append in round 1** (rule: `3 3 10`) | **`3 2 3`** | **yes** |
| **`w17`** | **the same, the vector with room to grow in place** | **`3 2 3`** | **yes** |

The other operations through the same link are right: a removal ahead (`w10`), a removal of the
element just given (`w11`), a `clear` (`w12`), a write to the next element (`w13`), an insert
ahead (`w14`); a `sorted` walk gives a key added through a link (`w20`).  The link and the name
agree on the vector afterwards (`w18`): the append lands, the walk does not see it.

**The defect.**  An append through a link bound before the loop, or through a link to the
vector's holder, is not given by the walk.  The vector grows; the walk ends at the length it
had when the loop started.  No diagnostic, the same on the interpreter, `--native` and
`--native --ship`, the store records clean.  A silent wrong answer against `(I-Position)`.

**The cause, measured.**  The compiler chose the plain form of the walk for exactly the four
cells (the last column: `loft introspect` shows `_walk_len_N = OpLengthVector(…)` read once
before the loop).  With `LOFT_NO_WALK_PLAIN=1` `w02` answers `11 11` and `w09` `3 3 10`; none of
the other eighteen `LOFT_NO_WALK_*` switches changes either.  Room in the vector is not a factor
(`w17`).  So the fault is the plain walk's admission, `(R-WalkPlain)`
(`src/parser/walk_position.rs`): it does not count `link += …` as a write of the walked vector.

**The rule's own text has the same gap.**  `(R-WalkPlain)` lists what keeps a walk from the
plain form — `yield`, an unresolved call, *"an element-moving operation (`insert`, `remove`,
`clear`, `keep_range`, `prepend`, `rotate` …)"* — and an append is not in the list.  Its "in
words" says the plain step *"answers identically"*; with a length read once that holds only
while nothing appends.  The direct append is refused, so the list never needed it; a link
reaches it.  The rule wants the append named, and then the code follows the rule.

**Three checks share the blind spot.**  The refusal (`h13`), the `loop-without-end` warning
(`w01` warns, `w02` does not, though both loops end only by the `n < 10` guard) and the plain
walk's admission each ask "does the body add to the walked collection?" and none follows a
link bound outside the loop.  One answer to that question, read by all three, closes the
class; a fix in the admission alone leaves the warning silent on `w02`.

Not run: a slice walk (`for e in v[a..b]`), `rev`, a text walk, `#width 32`, `--html`; a link
handed in as a parameter; the append made by a callee that is given the LINK.  Not measured on
`main`: the build is `tuxedo-loft2`'s.  The slot matrix's reach is the builder's to state
(ISSUE_TRACKING.md § Every defect is held against the slot matrix).

### The other routes

| cell | the refusal | the route | answers |
|---|---|---|---|
| `x01` | `h04`: a capturing closure in a collection | inside a struct element | refused, by the rule for a closure held in a variable |
| `x02`, `x03` | VP-R1: `=` on a parameter, a loop variable | a tuple destructure | refused |
| `x04` | VP-R7: no link is made of a plain parameter | `l = &n; l = 9` | refused |
| `x05` | VP-R1: `=` on a parameter | inside a closure | accepted, as `LOFT_LITERALS.md` § Capture rules says; **expires with VP-R9** (ruled, not built) |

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

0. **P13-D1 — fixed.**  `(R-WalkPlain)` names the append; a grow that reaches the walked
   place declines the plain form (`walk_decline_reason`, `LOFT_NO_WALK_GROW_DECLINE`).  The four
   `w` cells give the rule's answer on both backends and every other `w` cell is unchanged; the
   guard is `loft-suite/rules/iteration/I-Position/an-element-appended-through-a-link-is-given-in-its-turn.loft`.

0b. **The `loop-without-end` warning does not follow a link.**  `w01` warns and `w02` does not,
   though both end only by their `n < 10` guard: `check_collection_walk` compares the grown
   place's variable with the walked one, and a link bound before the loop is another variable.
   The link is a fact of the whole function (`collect_local_links`,
   `collect_local_view_aliases`), so the decision belongs in `decide_loop_walks`, which runs
   after every body.

1. **The lint.**  `claims.py` is a counter with a crude pattern.  P13 asks for one that tells a
   restriction from a guarantee, reads a citation anywhere in the claim's paragraph, and fails
   when the count of uncited claims rises (`doc_lint.py` or `rule_tags.py fences`).
2. **A cell per claim, and its routes.**  The `h` cells are that for 22 claims, in the probe
   directory; a claim a rule states wants its cell in the suite under that rule, cited from the
   doc line.  Each refusal that holds also wants the routes round it tried: one refusal of the
   five tried had a way round.
3. **The stale text corrected**, where it lives: `LOFT_DATA.md` § Write `&`, the conversion
   table's row, and the skill's line.  Not done here: the docs on this branch are behind the
   build, so the edit belongs on `tuxedo-loft2`.
4. **The README's row** for P13 still reads "not started" on both branches; it is left to the
   join, since the status table differs between them.
