<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — The validation pass

Phase V of [the formatter plan](README.md): the formatter against the hand-written loft,
class by class, until where they differ the formatter's layout is the better one.

The hand-written tree is the instrument, not the standard.  A difference is read, and it has
one of two outcomes: the formatter's layout is the better one and stands, or the rule that
wrote it is wrong and changes.  The pass never edits the tree to agree with the formatter;
that is phase C.

## What "better than the hand-written loft" means

Four measures.  The pass is finished when all four hold on `selfhost/`, `lib/`, `default/`
and `tools/`.

| Measure | It holds when | Today |
|---|---|---|
| **The census** | every class of difference has a verdict, and no class judged against the formatter has a hunk left | 14 classes, no verdict recorded |
| **The exemplars** | every file the owner names as well laid out is a fixpoint | no file named (`Q5`) |
| **One layout** | a file with its layout removed formats to the same text as the file | three layouts of one function give three results |
| **Same answer, within the budget** | every program compiles and answers the same before and after, and no formatted line is over the budget but one that holds a single unbreakable token | 732 programs, none broken; 4,053 lines of formatted `selfhost/` and `lib/` are over 100 columns (12,229 as written) |

## Instruments

| Instrument | Command | State |
|---|---|---|
| Census | `scripts/fmt_census.py PATH…`; `--class NAME` lists a class's hunks | built |
| Exemplars | `loft fmt --check` over the named files | the command exists; the list does not |
| One layout | the formatter's harness flattens a file (every token on one line, a line end only after a comment), formats it, and compares with the formatted file | to build, in `tools/fmt/whole.loft`'s harness |
| Same answer | format a copy of `tests/scripts` and `tests/docs`; `loft check` and run each program on the original and on the copy | run by hand; to become a script |
| Budget | lines over 100 columns in the formatted copy, without the lines that are one string or one comment | to build, as a census row |

Each instrument is shown red on today's formatter before a green from it counts.  The census
is: it reports 27,492 hunks.  The same-answer run is: it named the two programs the `<=>`
split broke.

## The census — where the pass starts

`scripts/fmt_census.py selfhost lib`, on the build of commit `1c72c75a5`: 591 files, 552
changed, 27,492 hunks.

**The figures predate the rebase.**  The branch was rebased onto main `54e9fe880` on
2026-12-12.  Every figure in this plan, the table below and the `Q` pages included, was
counted before that, on a tree that held main as of `3a1ff6f65`; the commits the pages name
are the same changes as the rebase left them.  On the rebased tree the census reads 634
files, 582 changed, 30,903 hunks: main brought 43 files, and the fourteen classes keep their
order.  No ruling rests on a figure that this moves; design.md's stage 0
re-counts before any rule is built.

| Hunks | Files | Class | What a read of it shows | Verdict |
|---:|---:|---|---|---|
| 14,244 | 349 | join: container or block put on one line | 11,932 are a block of one statement written on three lines and joined (`if k == 88 { break; }`); 1,199 an `if`/`else` joined whole; 695 a chain left half joined | `Q1`, `D3` |
| 9,329 | 381 | split: container or call broken | a wide line broken; plain enum variants put one per line; a vector of small struct literals exploded | `D2`, `Q2`, `Q3` |
| 1,668 | 294 | spacing inside a line | a trailing comma added to a last field (stands); an operator after `)` glued | `D1` |
| 814 | 133 | other (tokens moved between hunks) | nested literals re-laid over many lines; the class wants splitting | open |
| 626 | 200 | split: one-line block broken | a wide one-line block | open |
| 325 | 104 | split: several statements in a one-line block | `{ a; b; }` broken, its statements left on one line | `D4` |
| 240 | 184 | split: one-line definition expanded | `struct P { x: integer }` over three lines | `Q4` |
| 92 | 45 | indent: continuation line flattened | a line that starts with `\|\|` or `&&` loses its extra indent | `D5` |
| 91 | 79 | split: one-line function body broken | `fn f() -> T { x }` over three lines | `Q4` |
| 38 | 28 | blank lines collapsed | two blank lines become one | stands |
| 10 | 7 | spacing: aligned trailing comments removed | | stands ([comments.md](comments.md) `Q7`) |
| 7 | 2 | indent only | | open |
| 5 | 4 | spacing: aligned columns removed | | open |
| 3 | 1 | split: block broken, `else` on its own line | | `D3` |

A class is a first sort by what the formatter did to the lines, not a parse.  When a verdict
needs two things in one class told apart, the class is split in the script, as the first
row already wants.

## Defects

Layouts no rule intends.  Each is fixed in the formatter with a test that is red first, and
its class is counted again.

| | Defect | Example |
|---|---|---|
| `D1` | A `+` or `*` after `)` is glued on both sides: `(a - b)+keep`, `(m - 1.0)*M`.  The rule that keeps a pattern's repetition `( V )*` tight fires on arithmetic.  462 places in formatted `selfhost/` and `lib/`. | `selfhost/src/bgen.loft:836` |
| `D2` | A wide condition is broken inside a parenthesis or an index, with a trailing comma in the index: `… \|\| (⏎ a && b ⏎) { return false; }`, `r.ecol[⏎ len(r.ecol) - 1,⏎ ]!`.  Needs T3 to break at the operator; until then the line is better left wide. | `selfhost/src/bgen.loft:985`, `selfhost/src/lex.loft:270` |
| `D3` | An `if`/`else` chain comes out in mixed shapes: one arm inline and the next broken, or `else` alone on a line after a block the formatter broke.  A chain has one shape. | `selfhost/src/lex.loft:245` |
| `D4` | A one-line block of several statements is broken, and its statements stay together on one line. | `selfhost/front/cells/a-lambda-appends-to-a-captured-vector.loft:9` |
| `D5` | A continuation line is indented as a new statement. | `selfhost/src/bgen.loft:1383` |
| `D6` | An `operator` body stays inline where the same `fn` body is broken. | `tests/scripts/the-reference-bounds-permit-what-it-lists.loft:37` |
| `D7` | An element that spans lines shares a line with the element after it, or with the other fields of a literal the formatter broke: `}), 2];`, `p: P { a: 1 }, v: [], n: apply(⏎`.  85 places in formatted `selfhost/`, `lib/`, `default/` and `tools/`.  The cause: a container is taken to fit when the characters of its inline form, line ends included, are within the width (`render_container`), so the same call is kept or broken by how long its closure's body is. | `selfhost/src/el_ex_deliver.loft:1801`, `selfhost/src/cgen_clibs.loft:300` (formatted) |
| `D8` | A struct literal is recognised by a type name that holds a lower-case letter (`is_camel`), so a literal of a type named `P` or `IO` is laid out by other rules than one named `Pt`: `[P { a: 1 }]` stays inline where `[Pt { a: 1 }]` is broken.  405 vectors in the test programs. | `selfhost/front/cells/a-field-of-a-struct-declared-below.loft:13` |
| `D9` | Not the formatter's: the documentation reader (`src/lsp.rs::doc_block_above`) answers a file's licence header as the documentation of its first declaration — `loft def TopItem selfhost/src/script.loft` prints the copyright line.  6 files of the code that is not a test, 222 cells and kernels, 480 test programs.  Closed with `Q6`. | `selfhost/src/script.loft:10` |
| `D10` | A container the formatter joins onto one line keeps the trailing comma it was written with, so one program has two layouts: `add(⏎ a,⏎ r,⏎)` comes back `add(a, r,)` where `add(a, r)` stays as it is.  The formatter adds the comma when it breaks and never takes it out.  27 lines in formatted `selfhost/` and `lib/`, most of them a one-line `match` written with it. | `selfhost/src/bgen.loft:79` |

## Rulings the owner makes

Classes where both layouts are defensible.  Each has a recommendation; the ruling becomes a
rule in FORMATTER.md, a golden test, and a verdict on its class.

**A recommendation is put to the owner with its alternatives verified.**  Each alternative
is built as a variant of the formatter and run over the trees — or, when a run over all of
them passes a few minutes, over a subset shown to have the proportions of the whole — so the
ruling is made on what each one changes and costs; and each premise the recommendation rests on is probed, not
stated.  Every ruling, `Q1`–`Q11`, is prepared this way.

**A ruling joins as well as splits.**  Each rule above is a rule on the tokens inside a
bracket, so a container written over lines that the rule keeps on one line comes back on
one line: a three-variant enum written over five lines, a one-field struct, a vector of
two short literals, a value block, a call's arguments.  What is outside every bracket is
not joined and not split: the formatter keeps the line ends a statement was written with.
In formatted `selfhost/` and `lib/` 130 statements are written over lines that way, 58 of
which fit on one line, and two statements written on one line stay on it.  That half is
phase T3, and the one-layout instrument is what reads it.

**Two rules the owner set for an enum definition (2026-12-11), each to be tried on the
structure a later ruling is about — neither is a standing rule for all of them.**

1. *Kind, count, then fit.*  "It stays on one line when it fits" is not the whole rule:
   what keeps a definition inline is the kind of element it holds, a bound on their number,
   and the width last.
2. *An element that is more than one line by nature breaks what holds it.*  A variant that
   carries a comment, or is itself broken, puts the definition one variant per line; no
   bound keeps it inline.

Each later ruling (`Q3`, `Q4`, `Q10`, `Q11`) builds an alternative in this shape beside the
others and reports whether the two rules fit that structure.

- **`Q1` — a block of one statement: on one line, or broken?**  The formatter joins
  `if k == 88 { break; }`; the tree writes it on three lines 11,932 times.
  **Ruled (owner, 2026-12-11): break a block that holds a statement; keep a block that is a
  value (`if a { 1 } else { 2 }`) inline when it fits — after `D4`.**  A statement on its own line
  is a line the debugger stops at and a line a diff shows alone, and it is `rustfmt`'s rule.
  It is how `selfhost/` is written and not how `default/` and `tools/` are.  The four
  alternatives, each built and run over the trees, and the premises probed:
  [q1-statement-blocks.md](q1-statement-blocks.md).  The owner's rule *simple content does
  not take a line for itself* then holds for values and data, not for statements.
- **`Q2` — the variants of an enum: one per line, packed to the width, or on one line?**
  **Ruled (owner, 2026-12-11): an enum stays on one line when it holds at most three
  variants, each of at most two fields, no comment and no variant that spans lines, and it
  fits; every other enum is one variant per line.**  The shape is the owner's, the bounds
  are the ones measured: it leaves 180 of the 254 definitions in the trees as written,
  against 107 for one per line always and 170 for "one line when it fits".  The first
  recommendation here, to pack variants without fields like scalars, rested on one enum
  (`Tok`, `selfhost/src/lex.loft:12`) and is withdrawn.  The alternatives measured:
  [q2-enum-variants.md](q2-enum-variants.md).
- **`Q3` — a vector that holds struct literals: always one per line?**  The rule turns
  `args: [buf, ir::NdInt { n: 0 }]` into four lines; it leaves 13 of the 3,189 such vectors
  in the code that is not a test as written and writes four times their lines.
  **Ruled (owner, 2026-12-11): the vector, and a struct literal that holds a struct literal,
  stays on one line when no element spans lines and it fits; otherwise one element per
  line.**  The
  owner's two rules tried here: rule 2 fits; rule 1 finds no bound — 2,614 of the 2,616
  vectors that fit a line are written on one, at every count and size, so a bound only
  rewrites them (the enum's bounds 492, four elements of four fields 72, a 60-column vector
  547).  The alternatives measured: [q3-vectors-of-literals.md](q3-vectors-of-literals.md).
- **`Q4` — a one-line function body and a one-line struct definition: always broken?**
  **Ruled (owner, 2026-12-11), a body: a lambda or an operator whose body is one value stays
  on one line when it fits; a named `fn` is always broken.**  The trees write it so: a named `fn` of one
  value is broken 1,162 times against 117, a lambda of one value is on its line 36 times of
  36, and the standard library writes an operator's one value on its line (which makes `D6`
  a rule, not a defect).  **Ruled, a struct: the enum's rule with a bound of one
  field** — the best bound for `selfhost/` and `lib/` (873 of 1,084 as written against 808
  now); two fields is the best only when `tests/` is counted, and puts 223 two-field
  structs of the code on one line.  The alternatives measured, on a subset of 161 files
  with the whole-tree figures counted from the source:
  [q4-bodies-and-definitions.md](q4-bodies-and-definitions.md).
- **`Q5` — which files are the exemplars?**  Files that must come through unchanged.
  **Ruled (owner, 2026-12-11): the list is measured — every file the formatter leaves
  unchanged is an exemplar and stays one, kept in a file that only grows — and a file the
  owner names is added to it as a target.**  With `Q1`–`Q4` in one variant that list is 8 files of the code
  that is not a test (1,083 lines).  The first recommendation, the four standard-library
  files the formatter left unchanged, is withdrawn: `Q1` changes `default/03_text.loft` in
  6 places.  The same run is the first of the rulings together: they halve what the
  formatter changes in `selfhost/src` (26,300 hunks to 13,094) and add a little in
  `default/`, `lib/` and `tools/` (1,461 to 1,661): [q5-exemplars.md](q5-exemplars.md).
- **`Q10` — a call, parameter list, literal or vector too wide for the line: one element per
  line, or packed to the width?**  **Ruled (owner, 2026-12-11): one element per line, with
  the vector of scalars packed as now.**  The code writes a container it breaks by hand one per line 490
  times against 31; packing elements without a bracket saves 2.4% of the lines and packing
  everything 4.3%, and the files stay 12% longer than written either way, because a wide
  line becomes an opening line, its elements and a closing line under any rule.  Measured
  on every fourth file of the code that is not a test:
  [q10-wide-containers.md](q10-wide-containers.md).
- **`Q11` — an element that spans lines as the only or the last element: does its container
  stay on the opening line?**  `walk(code, fn(n: ir::Node) {⏎ … ⏎});`, `[ir::Block {⏎ … ⏎}]`.
  **Ruled (owner, 2026-12-11): a call keeps its opening line around a last argument that
  spans lines when the arguments before it fit on that line; a vector or a struct literal
  keeps it around an only element; anything else that holds a spanning element is one
  element per line.**  The
  code writes a call or a vector that way 315 times of 318 and never breaks one around such
  an element; rule 2 read strictly leaves none of them as written; it is `rustfmt`'s rule.
  It amends `Q3` for a vector whose only element is a literal that spans lines.  The five
  alternatives measured: [q11-opening-line.md](q11-opening-line.md).

## How one class is worked

1. `scripts/fmt_census.py --class NAME PATH…`; read twenty hunks from at least five files.
2. Write the verdict in the census table: stands, a defect (`D`), or a question (`Q`).
3. For a defect or a ruling made: the hand-written form goes into a `tests/host_call.rs`
   test as input and as expected output, and is seen red.
4. Change the rule in `tools/fmt/whole.loft`.
5. Count again.  The class falls; a class that rises is read before the change is kept.
6. Run the same-answer instrument and the formatter's tests.

One rule a step.  A step that changes two rules cannot say which one moved a count.
