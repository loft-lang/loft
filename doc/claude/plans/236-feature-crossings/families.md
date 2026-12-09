<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 — the families of the whole language

[p1-inventory.md](p1-inventory.md) cuts the surface of the two latest cycles into the eleven
families passes P2–P12 cross.  This page is the list for the WHOLE language: every formal rule
assigned to exactly one family, every catalogue feature beside it, and what examination each
family has had.  It is what the owner's directive asks for
([STABILITY_ROADMAP.md § The owner's directive](../../STABILITY_ROADMAP.md)): a family is
locked when its crossing set has been crossed with nothing left open, and the base language is
a list of families.  Which families ARE the base is the owner's call; § The rings is a
ruled G (owner, 2026-12-09): the base is families 1–16 and 18.

## How it was built

- **Rules**: the 668 rules `scripts/rule_tags.py` reads from `doc/claude/formal/`, each
  assigned once.  A family is whole formal chapters, plus the named rules of the three
  chapters that hold several subjects (`types.md`, `operational.md`, `grammar.md`) and a few
  rules that sit in one chapter and belong to another family's surface.  The column `rules`
  below is that definition.
- **Features**: the 128 entries of the catalogue (`index/features.json`), by reading.  **No
  catalogue entry cites a rule** — 0 of 128 bodies carry an `@FR-` tag — so this half is a
  judgement, and a catalogue entry that named its family would make it a lookup.
- **`cited`**: rules a `src/` site cites.  **`cells`**: rules with at least one cell in the
  language suite, and the cells under them.  **`pairs`**: how many of the other 19 surface
  families this one has a row with in the crossings ledger
  ([RULE_CROSSINGS-history.md](../../RULE_CROSSINGS-history.md), 254 rows).
- Measured on main at `0526fcd0e`, the suite at `b98eece` (2026-12-03).

## The families

| # | Family | Rules it holds | n | cited | with cells / cells | pairs | Catalogue |
|---|---|---|---:|---:|---:|---:|---|
| 1 | Types and conversion | `types.md` C-, I-, T-, W- (less C-Never, C-Tuple, T-Recursive, T-Chk-Lam) | 25 | 25 | 18 / 43 | 4 | F3 F4 F5 F45 F46 F97 F107 |
| 2 | Absence: null, `??`, `x?`, `x!`, narrowing | `types.md` N-, C-Never; `operational.md` E-Coalesce, E-Default, E-Null, E-NullArg, E-Uncomp*, E-Truthy*, E-And, E-Or, E-Assert; `layout.md` L-Null*; `grammar.md` G-Lex-Coal, G-Post-Default | 43 | 42 | 41 / 195 | 12 | F1 F2 F38 F96 F129 |
| 3 | Records and enums | `types.md` D-, T-Recursive; E-Field, E-Record, E-Is; L-Struct, L-Enum, L-Tuple, L-OutOfLine, L-Ref-Slot; F-Default-Field | 19 | 19 | 15 / 32 | 7 | F12 F13 F14 F15 F95 |
| 4 | Tuples | `tuples.md`; C-Tuple | 12 | 11 | 8 / 27 | 4 | F11 |
| 5 | Binding, copies and `&` | `binding.md` B-, Const-; E-Asgn*, E-Once; G-Amp-* | 35 | 30 | 29 / 187 | 11 | F18 F21 F106 |
| 6 | Ownership and store lifetime | `ownership.md`; `heap.md` | 74 | 66 | 58 / 331 | 12 | F104 F115 F119 F126 |
| 7 | Functions, calls and dispatch | `calls.md` (less F-Package, F-Visible, F-Surface, F-Default-Field); `dispatch.md` | 33 | 27 | 31 / 130 | 11 | F16 F17 F19 F20 F109 F122 |
| 8 | Closures and function values | `closures.md`; T-Chk-Lam | 15 | 14 | 15 / 72 | 5 | F22 F23 |
| 9 | Generics and interfaces | `interfaces.md` | 15 | 13 | 15 / 79 | 6 | F25 F26 F113 |
| 10 | Operators on a program's own type | `operators.md` | 17 | 15 | 15 / 37 | 2 | F37 F114 F124 |
| 11 | Expressions and evaluation order | the rest of `operational.md` (E-Op, E-Left, E-IfT, E-Seq, E-Eq, E-Index, …) and of `grammar.md` (G-Prec, G-Assoc, G-Lex-Num) | 15 | 9 | 13 / 33 | 6 | F27 F31 F37 |
| 12 | Matching | `matching.md`; `types.md` P-; `binding.md` P-Cap-*; G-Pat-* | 41 | 33 | 35 / 84 | 5 | F29 F30 F99 |
| 13 | Iteration and the combinators | `iteration.md` | 19 | 17 | 16 / 55 | 3 | F10 F24 F28 F32 F111 |
| 14 | Collections and slices | `collections.md` | 35 | 33 | 29 / 68 | 6 | F6 F7 F8 F9 F98 |
| 15 | Text and formatting | `formatting.md` | 20 | 17 | 13 / 33 | 3 | F35 F36 F94 F105 F125 |
| 16 | Generators | `coroutines.md` | 13 | 11 | 12 / 42 | 4 | F34 |
| 17 | `par` and parallel arms | `concurrency.md` | 12 | 12 | 5 / 13 | 3 | F33 |
| 18 | Modules, packages and libraries | F-Package, F-Visible, F-Surface; `paths.md`; `artifacts.md` | 13 | 12 | 8 / 21 | 0 | F47 F55 F87 F92 F101 F128 |
| 19 | Stored data: layout, images, upgrade | the rest of `layout.md`; `structures.md`; `allocator.md` | 51 | 47 | 16 / 28 | 2 | F93 F108 F123 F127 |
| 20 | Capabilities | `capabilities.md` | 8 | 8 | 8 / 19 | 0 | F82 |
| — | The cost layer: rewrites, facts, performance | `rewrites.md`; `facts.md`; `performance.md` | 153 | 135 | 113 / 305 | — | — |

**Outside the rules altogether** (catalogue entries with no formal chapter):

| Group | Catalogue | What that means for a pass |
|---|---|---|
| The standard library's services | F39 math, F40 files and directories (their paths: `paths.md`, family 18), F41 environment and arguments, F42 JSON (one rule, `D-Json`), F44 logging, `assert` and `panic`, F88 stack traces, F118 time | a probe's answer cannot be called a defect without a rule to hold it against; their contract today is STDLIB.md's prose and their tests |
| The tools | F48 the CLI, F49 REPL, F50 introspection, F51 debugger, F52 formatter, F53/F54/F102 the targets, F56 live reload, F89 the test runner, F100 and F110 the lints and suggestions, F103 `deliver` | a command-line surface, frozen by [COMPATIBILITY.md](../../COMPATIBILITY.md), not a language family |
| The implementation | the 37 `infra` entries (F57–F91, F116, F117, F120, F121) | not surface |

## What each family has had

The rule-led walk built the cells above.  The crossing pass has reached this much:

| Family | Crossing pass so far | Queued here |
|---|---|---|
| 1 Types and conversion | none | P14 |
| 2 Absence | none | P6 presence and narrowing; P9 (`N-Store`) |
| 3 Records and enums | none | P2 recursive types, P3 field links, P4 record update |
| 4 Tuples | none | P16 |
| 5 Binding, copies and `&` | `-> &T` (@PLN231 W0a) | P3, P4 (`B-Copy`), P9 (`B-View-Base`); six `B-RefType-Return` pairs owed from P0 |
| 6 Ownership and store lifetime | none of its own; most defects of every pass land here | P9 (`H-Write-Else`) |
| 7 Functions, calls and dispatch | declaration order (C4) | P8 recursion depth |
| 8 Closures and function values | none | P17 |
| 9 Generics and interfaces | default bodies (@PLN231 W0c), the generics lifts (W8a–W8d) | — |
| 10 Operators on a program's own type | none | P5 |
| 11 Expressions and evaluation order | none | P15 |
| 12 Matching | none | P7 match completeness |
| 13 Iteration and the combinators | the combinators over every source (@PLN231 W0d), the shared cursor (C10) | — |
| 14 Collections and slices | none | P10 (`Col-Unordered`, `contains`) |
| 15 Text and formatting | one rendering (C11) | — |
| 16 Generators | none | P18 |
| 17 `par` and parallel arms | context arguments (@PLN231 W0b) | — |
| 18 Modules, packages and libraries | none | P11 |
| 19 Stored data | none | P19 |
| 20 Capabilities | none | — |
| The cost layer | — | P12, and with each family it acts on |

## What the list says

1. **No family is locked.**  Every pass so far crossed one FEATURE, not a family: `-> &T` is
   one rule of family 5's thirty-five.
2. **Six families have no pass done**, and had none queued until 2026-12-07: types and
   conversion, tuples, closures, expressions, generators and stored data.  P2–P12 were cut
   from the last two cycles' additions, and these families' surface is older.  They have
   had the rule-led walk only.  They are P14–P19
   ([p14-older-families.md](p14-older-families.md)).
3. **Most family pairs have never been crossed.**  Of the 190 pairs of surface families, 53
   have a row in the crossings ledger and 137 have none.  Absence and ownership each meet 12
   of their 19 neighbours; operators meet 2, iteration and text 3, and modules and capabilities
   meet none.  P0 found 28 of 30 defects by putting a feature beside a neighbour, so this
   column is where a pass's yield is.
4. **Four families are thin under the walk itself**: `par` (5 of 12 rules have a cell), stored
   data (16 of 51), text and formatting (13 of 20), types and conversion (18 of 25).
5. **The standard library's services have no chapter of their own** — files, JSON, math,
   time, the environment.  Their edge is under the base's rules all the same, and four
   functions break one of them (§ The services, below).
6. **The catalogue cannot be joined to the rules.**  No entry cites one.  A `family:` line in
   each feature issue would make this page's last column a generated one.

## A family's crossing set — what "crossed" counts

The directive needs a pass to end on a count.  With this list the count exists:

- **Neighbours**: one cell at least with each other family of its ring and of every ring inside
  it (below) — the family's
  value as the neighbour's operand, and the neighbour's as its own.  The `pairs` column is the
  starting position; a pass raises it to the size of the ring.
- **Idioms**: the rows of `00-vs-rust.html`, [OCAML_BAR.md](../../bars/OCAML_BAR.md) and
  [LUA_BAR.md](../../bars/LUA_BAR.md) that touch the family, each translated in its natural
  spelling.
- **Configurations**: every probe on every row of
  [STABILITY_METHOD.md § The feature crossing pass](../../STABILITY_METHOD.md#the-feature-crossing-pass--the-walk-that-starts-outside-loft),
  and, in the nightly `switch-ab` once the cells are in the suite, every both-backend rewrite
  switched off with the answer unchanged (§ The cost layer).
- **Its own rules**: none left without a cell, and each crossing written into the formal text
  and the ledger.

A family is LOCKED when those four are complete with nothing open.  A defect found is fixed
inside the pass and does not reopen what was crossed before it.

## The rings — ruled G

| Ring | Families | Why |
|---|---|---|
| **1 — the base** | 1–16 and 18 | what any program writes: values, absence, records, binding, ownership, calls, closures, generics, operators, expressions, matching, iteration, collections, text, generators, and how files become a program.  515 of the 668 rules are surface; these hold 444, ring 2 holds 71 |
| **2 — locked after the base** | 17 `par`, 19 stored data, 20 capabilities | each rests on ring 1 (a worker's stores, a record's layout, a call's gate), nothing in ring 1 rests on it, and no project writes it; `par` and stored data are the two thinnest under the walk, capabilities binds only designated code (§ Capabilities) |
| **outside** | the cost layer; the tools; what a service does (its edge is held by ring 1's rules and locks with it, § The services) | a rewrite is crossed with the family it acts on (P12) and promises speed, not meaning; a tool is a CLI surface |

### The proposal's two grounds, checked

The proposal put 16, 17 and 19 in ring 2 on two grounds: each *rests on ring 1*, and each is *used by fewer
programs*.  Both were measured against the code (main @ `3a1ff6f65`).

**Use.**  A family counts as used by a project when a non-test source of it writes the
family's marker: `yield` or `iterator<` for generators, `par(` for `par`, `operator` for
operators, `fn f<` / `struct S<` / `interface` for generics.  Units: the three consumer
projects with loft source (crawler, moros, tile-world-game; 76,274 lines) and the 47
published libraries (52,497 lines).  Script:
[`probes/families-rings/fam_use.py`](probes/families-rings/fam_use.py).

| Family | Ring proposed | Consumers writing it (of 3) | Libraries writing it (of 47) | Reached without writing it |
|---|---|---:|---:|---|
| 9 generics | 1 | 0 | 0 | all 3 consumers and 8 libraries call a stdlib generic (`sort`, `contains`, `map`, `sum`, …) |
| 10 operators | 1 | 0 | 1 (`time`) | no consumer uses `time` |
| 8 closures | 1 | 2 | 6 | — |
| 16 generators | 2 | 1 | 3 (`regex`, `script`, `time`) | every `x as iterator<T>` (below) |
| 17 `par` | 2 | 0 | 0 | — |
| 19 stored data (`reference<`) | 2 | 0 | 0 | — |

The use ground holds for `par` and stored data and fails for generators: more projects write a
generator than write an operator on their own type.

**Layering.**  The ground fails for generators the other way round: a ring-1 family rests on
them.  `(I-Cursor)` in `formal/iteration.md` defines `x as iterator<T>` as stepping *"the same
items in the same order, as the generator that is that `for`"*, and the compiler lowers it so
(`src/parser/convert.rs`, the stdlib's `__cursor_vector`, `__cursor_text`, `__cursor_steps`,
each a function that yields).  Cell
[`probes/families-rings/r01_vector_as_iterator.loft`](probes/families-rings/r01_vector_as_iterator.loft)
passes on both backends, and its bytecode calls the generator.  So family 13 cannot be locked
while family 16 is not: the cursor's answers are a generator's.  The same holds for operators
and iteration: a program's own type is stepped by `operator next` (C23-R9; cell
`c23-named-hooks/step/s08`), so family 10 cannot leave the base while 13 is in it.

`par` and stored data rest on ring 1 and nothing in ring 1 rests on them, as far as one reading
of `allocator.md` shows: *"No VALUE a program computes depends on these choices."*  Whether a
ring-1 rule is defined through `concurrency.md` was not checked rule by rule.

**A wording gap.**  § A family's crossing set asks for a cell with *"each other family of its
ring"*.  Read as written, a ring-2 family is never crossed with ring 1, though a generator
beside a closure is its first neighbour.

### The alternatives

| | Ring 1 | Ring 2 | Pairs to lock ring 1 | What the measurement says |
|---|---|---|---:|---|
| **P** the proposal | 1–15, 18 | 16, 17, 19 | 120 | both grounds fail for 16: used more than 10, and 13 rests on it |
| **U** by use | 1–9, 11–15, 18 | 10, 16, 17, 19 | 105 | fewest pairs, but 13 rests on 10 (`operator next`) and on 16 |
| **G** the base closed under "rests on" | 1–16, 18 | 17, 19 | 136 | every ring-1 family's rules are defined by ring-1 rules; both grounds hold for 17 and 19 |
| **F** flat | 1–19 | — | 171 | nothing locks until every pair is crossed |

**Ruled — the rings (owner, 2026-12-09): G.**  The table above is the ruled one; the
proposal's first table put generators in ring 2.  A lock is a claim that a family's answers are settled.  A family whose
rule is written in terms of another family's answer is settled only when that one is, so the
base must contain what its members are defined by.  Use decides only among families nothing
rests on, and there it agrees: no project writes `par` or a stored-data `reference<`.  G costs
16 pairs more than P, and the pass it needs is already queued (P18).  With it, § A family's
crossing set reads *"each other family of its ring and of every ring inside it"*.

Measured: the use counts, the `(I-Cursor)` text, the lowering and cell `r01` on both backends,
cell `s08`.  Assumed: the markers find a family's use (a regex over source, not a parse), and
no ring-1 rule is defined through `par`.

A suggested order inside ring 1, by where the neighbours are missing and the surface is
oldest: 1 types and conversion, 11 expressions, 4 tuples, 8 closures, then the families
P2–P11 already open.  As queued (owner, 2026-12-07), the four are P14–P17: P17 and P15
run ahead of P6, P14 and P16 follow P12.

## The services — ruled E

The question G leaves: is a service of the standard library — math, files, the environment,
JSON, time, logging — under rules, or under its prose and tests?  F43 random is not one: it
is the `random` package, outside the language already.

### What was measured

Main @ `3a1ff6f65`, both backends, cells in
[`probes/services/`](probes/services/).

- **The base's rules already reach a service's edge.**  `(N-Domain)` in `formal/types.md`:
  *"a PARTIAL OPERATION that can yield the reserved null from a REACHABLE input types its
  result τ?"*.  A stdlib function is an operation; `sqrt`, `ln`, `log`, `asin`, `acos`, `pow`
  and `as_bool` are declared `τ?` and answer as the rule says (`s06`).  Paths have a chapter
  (`paths.md`).  JSON's compiler-wired half has rules (`(D-Json)`, `(F-Mode)`'s `:j`).
- **Four functions break it, and nothing reports it.**  `as_text -> text`,
  `as_number -> float`, `as_long -> i64` (STDLIB.md: *"null on kind mismatch"*) and
  `env_variable -> text` (no doc says what a missing variable gives) each answer null in a
  non-null type: `s01`, `s03`, `s07`, both backends, no diagnostic.  The cost is a silent
  wrong answer: `"{env_variable("MISSING")}/cfg"` is `null/cfg` (`s08`).  Declaring `text?`
  does not by itself stop that line: a `text?` in a format hole renders `null` by
  `(F-Render)`, with no word (`s10`): § A nullable value in a format hole — ruled W.
- **Programs already treat them as nullable.**  The consumers write
  `env_variable("PWD") ?? "."`; the `??` on a non-null `text` is accepted without advice.
  Uses outside tests: `as_text` 55, `as_number` 18, `as_long` 5, `env_variable` 62 in the
  consumers; `env_variable` 3 in the libraries and 421 in the self-hosted compiler.
- **What the prose states holds where it was probed**: malformed JSON gives `JNull` (`s02`),
  `round` rounds half away from zero (`s05`), a missing file's `content()` is null (`s04`).

### The alternatives

| | What holds a service | Measured |
|---|---|---|
| **O** as now | STDLIB.md prose and tests; the services sit outside every ring | the four breaks above are invisible to it: the prose and the signature of `as_long` disagree and neither is checked |
| **E** the base at the edge | every stdlib `pub fn` is an operation under the base's rules (`(N-Domain)`, `(N-Store)`, the default rules, ownership); one guard reads each native's declaration against what it can answer; what a service DOES (which JSON it accepts, how it rounds) stays prose and tests, except where a chapter already exists | fixes the four at their signatures; locks with ring 1, because the rules it applies are ring 1's |
| **R** a chapter each | `math.md`, `json.md`, `env.md`, `time.md`, `logging.md`: the services join the base and are crossed with its families | the four are caught the same way as under E; five chapters and their cells more, and the services become part of what 1.0 freezes |
| **L** move them to packages | the language is the base; each service a library on its testbed, as `random` is | holds for none of the four measured: JSON is wired into the compiler (`Type.parse`, `#errors`, `:j`), files into `paths.md` and the capabilities, math into `(N-Domain)` |

**Ruled — the services (owner, 2026-12-09): E.**  The defect found is a service breaking a rule the base already has; E is
the alternative that checks exactly that, and the rules it applies lock with ring 1.  R adds
chapters for behaviour no probe found wrong; L does not fit the services that exist.

Under E the four take the rule's answer: `τ?`, or the type's default where a missing value
means empty — a choice of meaning, § Under E: null, or the type's default — ruled N.

Measured: cells `s01`–`s08` on both backends, the use counts, the declarations in
`default/*.loft`.  Assumed: these four are all; the guard E asks for is what would show it.

### Under E: null, or the type's default — ruled N

E left the choice to the builder; it is not one.  The two answers differ in meaning: with the
default, an unset variable and one set to `""` read the same, and a JSON `0` reads as a
mismatch does.

- **The run-time already answers null.**  `LOFT_S09_EMPTY=` and an unset `LOFT_S09_UNSET` read
  `""` and null on both backends (`s09`); a mismatched extractor reads null (`s07`).  Only the
  declared types say otherwise.
- **The callers.**  `env_variable`: the consumers write `??` after 48 of their 62 calls, the
  self-hosted compiler after 265 (and `==`/`!=` at 106, both right with a null); about 50
  sites pass the result on directly.  The extractors: 78 calls in the consumers, 2 with `??`
  — the rest read a field the program knows the kind of (`want_cells = gc.as_long()`).
- **Other languages, an unset variable and one set to `""`**
  ([`probes/services/langs/run.sh`](probes/services/langs/run.sh)): Python `None`, Ruby
  `nil`, Rust `Err(NotPresent)`, C `NULL`, Node `undefined`, Java `null`, each with `""` for
  the empty one; Go's `Getenv` answers `""` for both, and Go added `LookupEnv` to tell them
  apart.  For JSON (read, not run): Rust's `serde_json` `as_i64`, `as_str`, `as_f64`,
  `as_bool` answer an `Option`; Go's `gjson` answers `0` and `""`.

| | `env_variable`, `as_text`, `as_number`, `as_long` | Measured |
|---|---|---|
| **N** `τ?` for all four | the run-time's answer, declared; `as_bool` is already `boolean?` | the 313 `??` sites keep their meaning; the ~50 env sites and ~76 extractor sites that use the result directly get `(N-Store)`'s warning, each discharged once (`?? 0`, `!`) |
| **D** the default (`""`, `0`, `0.0`) for all four | the declarations stay; the run-time changes | the 313 `??` sites never take their default again, silently — `"{env_variable("PWD") ?? "."}/build"` becomes `/build`; unset and empty, `0` and a mismatch, become one answer; `as_bool` stays `boolean?` unless it changes too |
| **S** split: `env_variable` `text?`, the extractors their default | each where its callers are | the extractors' callers keep compiling; a mismatch is then a silent `0`, the one thing STDLIB.md says it is not |
| **T** two functions, as Go: `env_variable -> text` with `""`, and a `text?` lookup | both questions spelled | the 313 `??` sites change silently, as under D, unless moved to the lookup |

**Ruled — under E (owner, 2026-12-09): N.**  It is `(N-Domain)`'s answer, the run-time's present behaviour, what
STDLIB.md says of the extractors and what `as_bool` already declares; every warning it adds
sits where a missing value is today read without a check.  D and T change working code
without a word, which is the one cost the soft freeze does not take.

Measured: `s07`, `s09` on both backends, the call-site counts, the seven languages run.
Assumed: the JSON libraries as documented; the counts are a regex over source, so a site is
classified by the token after the call.

### A nullable value in a format hole — ruled W

N types `env_variable` `text?`, and the warning it buys lands where the result is stored.  A
format hole is not a store: `"{env_variable("MISSING")}/cfg"` still reads `null/cfg` (`s10`).
The question is whether a hole is one of `(N-Store)`'s slots.

- **The rules disagree, and the hole falls between them.**  `(N-Store)` lists its slots: a
  local, a field, an element, a tuple member, an argument, a return, an index; a hole is not on
  the list, nor on its list of reads.  `(F-Render)` gives every type's null a rendering
  (`null`; a character's is nothing).  The hole follows `(F-Render)`, both backends.
- **Every other way into text speaks.**  `println(t)` warns `(N-Store)` (`s11`);
  `R { p: t }`, `x: integer = a / b` and `show(t)` warn the same way; `t as text` is refused
  (`s13`), although `(F-Mode)` puts `"{x}"` and `x as text` in one DISPLAY mode.  The hole
  and `+` are silent, and `+` has a rule for it: `(N-Prop)`'s text concat, so `"a" + t` is null.
- **The typed literals already decided it for their targets.**  `format_hole` peels the `τ?`
  and lets the target's `hole_text` parameter decide: `v: text?` takes the null, `v: text`
  refuses it.  A plain string behaves as a target whose hole is `v: τ?`.
- **How often it happens** ([`hole_census.sh`](probes/services/hole_census.sh), a throwaway
  instrumented build of main @ `3a1ff6f65` that logs each hole's type):

  | tree | files compiled | distinct holes | nullable | what the nullable ones build |
  |---|---|---|---|---|
  | crawler, moros, tile-world-game | 289 of 309 | ~2,400 | 3, all `integer?`/`float?` | a `println`/`log` line; each null is unreachable (a guarded `/`, `sqrt` of ≥ 1) |
  | the self-hosted compiler | 2 entry points | 6,766 | 100: 55 `text?`, 43 `integer?`, 2 other | 99 build generated C, 1 a `println`; nearly all are reads like `w.push_heads[head].name`, an index the compiler cannot prove |
  | the standard library | — | — | 3 `text?` | a path, from `segs[n - 1 - i]` |

  So a hole's type does not tell a report from data: the compiler's `integer?` holes write C
  as its `text?` holes do.  A rule split by type (`text?` only) misses half the cases.
- **Other languages** ([`langs/hole_run.sh`](probes/services/langs/hole_run.sh), run):
  Python `None/cfg`, Node `undefined/cfg`, Go `<nil>/cfg`, Java `null/cfg`, Ruby `/cfg`;
  Rust refuses at compile time (`Option<&str>` has no `Display`).  Read, not run: C# renders
  nothing, Kotlin `null`, Swift renders `Optional(…)` and warns.

| | A nullable value in a hole | What changes |
|---|---|---|
| **S** a read, as now | `(F-Render)` renders `null`; the hole stays off `(N-Store)`'s list | nothing; `null/cfg` and the 99 compiler holes stay silent, and the hole stays the one silent way into text |
| **W** a slot under `(N-Store)` | the same warning as `println(t)`, the same discharge (`t!`, a guard, `?? d`, `?`); `(F-Render)`'s null row still renders a null field or element inside a value | the plain string becomes a target whose hole is `v: τ`; 106 holes warn (3 in consumers, 100 in the compiler, 3 in the library), each cured by one discharge; no spelling says "render the null on purpose", so a report that wants `null` writes a guard |
| **P** W, except a string that goes straight to `println`/`log`/`assert` | the report uses stay silent | the consumers' 3 stay silent, the compiler's 99 warn; but `println(t)` warns today (`s11`), so P makes a hole more lenient than the call it sits in, and a program's own logger is not on the list |
| **E** render nothing | change `(F-Render)`'s null rows to `""` | `"{t}/cfg"` becomes `/cfg`, the root directory, without a word; a null field still renders `null` (`(F-Render-Fields)`), so a value and its field disagree |
| **R** refuse | an error, as Rust does | stricter than every other slot (`(N-Store)` errors only on narrow widths); the consumers' 3 report lines stop compiling |

**Ruled — a nullable value in a format hole (owner, 2026-12-09): W.**  It is the rule loft
already has, applied to the one slot that skips it: the warning, its text and its cures are
`(N-Store)`'s, and the census puts 102 of its 106 hits where a broken invariant today writes
the word `null` into data or code.  It closes the gap N left: with `env_variable` typed
`text?`, W is what makes `"{env_variable("MISSING")}/cfg"` speak.  S keeps the gap, E moves
it, P contradicts `s11`, R is stricter than the rule.  `s03`, `s08`, `s10` and `s12` expect
the warning, today's answer kept as their `TODAY` line; the rule's text is `(N-Store)`'s slot
list with the hole added.

Measured: `s10`–`s13` on both backends, the census above, the six languages run.  Assumed:
the 20 consumer files that did not compile (library version skew, a missing native shim,
programs main now refuses) hold no more nullable holes than the 289 that did; the compiler census covers what
its two entry points load.

### Under W: printing a null on purpose — ruled G

W warns on `"n={n}"`.  A report that means to print the missing value needs a spelling for it,
and W's warning has to name it.  Is a new one wanted?

- **The spellings that exist already cover it** (both backends):
  - `n as text` is the DISPLAY conversion (`(F-Mode)`): a null `integer?` or `float?` becomes
    the four characters `null`, a present `text` (`s14`: length 4, not null).  The hole then
    holds a `text`, and W has nothing to say.
  - A `text?` takes a word with `??`, whose default has its own type: `{t ?? "-"}` (`s15`).
  - A word of one's own for a number: a guard, `{if n == null { "-" } else { "{n}" }}`; the
    `else` arm sees `n` as present, an argument there does not warn (`s18`).
  - The rest are `(N-Store)`'s cures: `n!`, `n ?? 0`, `n?`.
- **What the census asks for.**  Of the 106 nullable holes, one prints a null on purpose: the
  self-hosted front end's `println("{o.value}")`, the result of the program it ran.  The
  consumers' 3 have nulls that cannot happen (`!`); the other 102 build data.
- **Two candidate spellings collide with something.**  `{n ?? "-"}`, the form JavaScript,
  Ruby and Python use (run: [`langs/fallback_run.sh`](probes/services/langs/fallback_run.sh)),
  is refused: `??`'s default must have the value's type (`s16`).  `{n:?}` is taken: `?` after
  the colon is a fill character, `{n:?>5}` is `????3` (`s17`).  Java's
  `Objects.toString(n, "-")` and Rust's `map_or` are functions, Rust's `{:?}` prints `None`.

| | Printing a missing value on purpose | What it costs |
|---|---|---|
| **G** the spellings that exist | `as text` for a number (`null`), `?? "word"` for a text, a guard for a number with a word of one's own | nothing new; W's warning lists them; a number with its own word takes a guard (one site in ~9,200 holes wants a null printed at all) |
| **T** `??` with a text default, in a hole only | `{n ?? "-"}` | one expression types two ways by position: refused on a line of its own, accepted in a hole; `??`'s rule gains its first exception |
| **T′** `??` with a text default everywhere | `n ?? "-"` types `text` (the value rendered, or the default) | `??` stops being a discharge of `τ?` to `τ`: `x = n ?? "0"` silently makes `x` a `text`, which `(N-Store)` and every `??` reader assume it is not |
| **J** `:j` on a nullable scalar, exempt from W | `{n:j}` gives `3` or `null` | `:j` is refused on numbers and text today; it duplicates `as text` for a number, and on a text it quotes (`"ab"`), so it is not the same text with `null` added |
| **D** a new spec `{n:?}` | | collides with the fill character (`s17`) |

**Ruled — printing a null on purpose (owner, 2026-12-09): G.**  W needs no new syntax: every
case has a spelling today, each a conversion or a discharge the reader can see, and that is
W's invariant — a null reaches text only through a spelling that names it.  T and T′ change
what `??` means, J duplicates `as text`, D collides.  The one site the census found becomes
`{o.value as text}`; W's warning names the spellings of the table's G row.

Measured: `s14`–`s18` on both backends, five languages run.  Assumed: the census's single
on-purpose site is representative; more code that prints nulls on purpose would weigh for T.

### Under G: `as text` on a nullable — ruled K

G names `n as text` as the way to print a missing number.  On a `text?` the same spelling is
refused (`s13`).  Is that split the rule, or a gap?

- **What `as` does with a nullable today** (both backends):

  | the cast | answers |
  |---|---|
  | `as text` from `integer?`, `float?`, `boolean?`, an enum, a struct, a vector | the text `null`, present (`s19`); a `character?` gives nothing |
  | `text? as text` | refused, naming `as text?`, `?` and `?? d` (`s13`) |
  | `integer? as integer`, `float? as float`, `integer? as float` | refused, the same message |
  | `Col? as Col`, `P? as P` | **accepted**: the non-null value holds a null, an exhaustive `match` on it answers `null` (`s20`, `s21`) |
  | `integer? as text?` | the text `null`, so the null is lost and `?? "-"` never applies (`s22`) |

- **The rules say which rows are right.**  `(N-Cast)` makes `as τ` an assertion, and
  `formal/types.md` says *"there is NO implicit τ? ⤳ τ: a value leaves `τ?` by `??`, `?`, `!`
  or `match`"*: a cast to the value's own type is no way out, so `text? as text`,
  `integer? as integer` and `Col? as Col` are refused alike.  `(F-Mode)` makes `x as text` the
  DISPLAY conversion and `(F-Render)` renders a null as `null`; from another type the result is
  a new value, not the operand unwrapped.  `(N-Cast?)` makes `as τ?` *"value if it fits, else
  null"*.  So `s20`–`s22` are defects the rules already answer, both backends, silent; they are
  not part of this decision.
- **Other languages**, an explicit conversion of a missing number and a missing string
  ([`langs/conv_run.sh`](probes/services/langs/conv_run.sh), run): Python `'None'` for both,
  Node and Java `"null"` for both, Ruby `""` for both; Rust has no conversion for either.  None
  splits by the operand's type, as loft does; none has a cast that is also a discharge.

| | `t as text`, `t` a `text?` | What it costs |
|---|---|---|
| **K** as now: a cast to its own type | refused, as `integer? as integer` is; the cure for a text is `t ?? "null"` (`s15`) | `as text` reads two ways by its operand: a rendering from another type, a discharge from a text |
| **U** always the rendering | `"null"`, as `n as text` | `(N-Cast)`'s rule gains its one exception; `t as text` reads as a no-op and becomes a one-word cure for W's warning that writes `null` into a path — `s10`'s hazard, spelled |
| **C** always checked | `as text` on any `τ?` types `text?` | G's spelling for a number stops working: `"{n as text}"` warns under W again; contradicts G |
| **R** always refused | `as text` on any `τ?` refused | the same: G loses `n as text`, and a number needs a guard to print `null` |

**Ruled — `as text` on a nullable (owner, 2026-12-09): K.**  Two rules already split the
cases, without overlap: a cast to the value's own type is an assertion and never a way out of
`τ?` (`(N-Cast)`), and a cast to text from another type renders it (`(F-Mode)`).  U gives `(N-Cast)` its first exception and the one
spelling of the null-into-a-path line that reads as a no-op; C and R undo G.  The other
languages are uniform only because none of them has a cast that discharges.

Measured: `s13`, `s19`–`s22` on both backends, five languages run.  Assumed: no program writes
`t as text` today, since it is refused; the three defects fixed by the rules as written change
no ruling.

A fourth defect of the same kind, met while looking for the next question: `"a" + t` with `t`
null is null, as `(E-NullArg)` says, but it is typed `text` where `(N-Prop)` types it `text?`,
so `x: text = "a" + t` and `println("a" + t)` say nothing; `s += t` is typed `text?` (`s23`,
both backends).  The rules answer it; with it built, a concatenation warns where its result is
stored, as a hole does where it is written.

## Capabilities — ruled R2

The rings put family 20 outside, on the ground that *"the capability chapter calls itself
aspirational"*.  The chapter's own header now says *"Was aspirational, now BUILT"* (the call
gate, the field rights, the parameter lock, the owned-versus-host write classification;
deviations at 0); only its title still says aspirational.  What sets it apart is the other
half of that header: it is **conditional** — it binds only code a `[sandbox]` policy
designates, and trusted code satisfies it vacuously (`(Cap-Trusted)`).

### What was measured

Main @ `3a1ff6f65`, both backends.

- **Nothing in ring 1 rests on it.**  No other formal chapter cites a `Cap-` rule, and a
  trusted program meets a gate only as a mark: its own `fn probe() -> integer fs#read` and the
  stdlib's gated `exists` answer as ungated ones
  ([`probes/families-rings/r02_trusted_gate.loft`](probes/families-rings/r02_trusted_gate.loft)).
- **It rests on ring 1, and the gate follows ring 1's routes.**  The suite crosses a gated
  call made directly, inside a lambda and through a function value.  Five more routes were
  probed, each refused at load on both backends: a helper, an operator on the mod's own type,
  a generator, and a format hole that calls `operator to_text` —
  [`probes/capabilities-routes/routes.loft`](probes/capabilities-routes/routes.loft) (the
  functions designated one by one) and
  [`whole/mod.loft`](probes/capabilities-routes/whole/mod.loft) (the mod's file designated,
  the gated function in a host file).
- **No project uses it.**  No consumer or published library declares a `[sandbox]` policy;
  the only users are the suite's 19 cells under the 8 rules.
- **Found on the way, for the builder:** a refusal through an operator names the compiler's
  name for it — *"sandboxed `via_operator` reaches `t_1V_#plus`"*, and its fix line says to
  add `"fn:t_1V_#plus"` to the policy, a name the program never wrote (C23-R7: what the compiler makes is not found by a name a program writes).

### The alternatives

| | Where 20 goes | Measured |
|---|---|---|
| **O** outside, as proposed | never locked; no crossing pass owed | the stated ground is stale; outside, a route that slipped the gate would never be looked for |
| **R2** ring 2 | locked after the base, with `par` and stored data; crossed with ring 1 and ring 2 (19 neighbours: 17 and 2) | meets G's test exactly: it rests on ring 1 and generators, nothing in ring 1 rests on it, and no project writes it |
| **R1** ring 1 | locked with the base | fails G's test: no ring-1 rule is defined through it (`r02`) |
| **T** its own track | crossed only with the families that can reach a host function (calls, closures, generics, operators, records' fields, formatting, generators, `par`) | about 8 neighbours instead of 19, but an exception to the crossing set ruled with G |

**Ruled — capabilities (owner, 2026-12-09): R2.**  G's test places it there without an exception: built, layered on the
base, used by no program yet.  Its crossing pass then asks every route a mod can take — the
five probed here are the start of it, and all five already hold.

Measured: the chapter header, cells `r02`, `routes`, `whole/mod` on both backends, the
`[sandbox]` census.  Assumed: the eight families in T's row are all the routes to a host
function; R2's crossing set does not depend on that list.

## The cost layer — ruled C, in the nightly

The rings leave the cost layer outside: *"a rewrite is crossed with the family it acts on
(P12) and promises speed, not meaning"*.  Its three chapters are of two kinds.
`performance.md` (7 rules) binds the distribution — what "fast enough" means for a routine
loft ships — and is a release gate, not a language family.  `rewrites.md` (141 rules) and
`facts.md` (11, the fact source the rewrites read) state forms the compiler substitutes, each
promising the program's observable behaviour unchanged.  The complexity a program may rely on
is not here: `(Col-Hash)`'s O(1) lookup and `(Col-Len)` live in `collections.md`, family 14.

### What was measured

Main @ `3a1ff6f65`, the interpreter, every probe cell of this plan that expects output (1,260),
run twice plainly and once with each of 12 switches spread evenly over the 166 both-backend
ones (`BOTH_BACKEND_SWITCHES.md`); bytecode offsets and the five cells that crash on recorded
defects (P17-D7, the C23 compiler-name cells) masked.  Script:
[`probes/cost-layer/switch_sweep.sh`](probes/cost-layer/switch_sweep.sh).

- **11 of the 12 move no answer.**
- **`LOFT_NO_FORMAT_APPEND` moves three**, and the rewrite's answer is the wrong one.
  `(R-FormatAppend)` appends each piece of `x += "…{e}…"` to `x` directly; its side
  conditions miss a hole that leaves the statement.  Then the pieces before the hole are in
  `x` though the `+=` never completed (`(E-Asgn)`).  The C10 cells `break/k03`, `k13`, `k19`
  break a cursor from a callee inside a hole (`(I-Break)`: *"as if `c#break` were written
  there"*) and had been written with the rewritten answer; they now expect the rule's.  The
  smallest case, [`cost-layer/f01_hole_breaks_the_loop.loft`](probes/cost-layer/f01_hole_breaks_the_loop.loft):
  `for i in 0..3 { s += "<{v[i] ?? break}>"; }` gives `<1><2><` on both backends — a silent
  wrong answer, on by default — and `<1><2>` with the switch off.  `?? return s` is safe
  (`f02`): a hole that reads `x` keeps the work text.
- **The two backends agreeing told nothing**, as `(R-Switch)`'s both-backend clause says: a
  rewrite the parser or the scope pass applies runs on both.  The crossing pass's
  configurations (§ A family's crossing set) have no switch-off row, so every pass so far
  would have called these cells right.
- A GENERATOR rewrite (the C generator's, `NATIVE_SWITCHES.md`) needs no sweep: the
  interpreter applies none and is its oracle in the pass's native row.

### The alternatives

| | How the cost layer is held | Measured |
|---|---|---|
| **O** outside, as now | P12 crosses the cycle's rewrites with their switches; older rewrites never meet a family's cells switched off | the FORMAT_APPEND defect is in an older rewrite, on cells of families 13 and 15, and no pass would see it |
| **F** each rewrite with its family | each `R-` rule assigned to one family and locked with it | many rules act across families (`(R-Alias)`, `(R-Callee)`, `(R-View)`, `(R-FormatAppend)` itself: formatting, binding, iteration), so the assignment is a judgment, as the catalogue's is |
| **C** a configuration of every pass | a row in the crossing set: every family cell run with each both-backend switch off, one at a time, the answer equal; the cost layer needs no ring and no lock of its own | finds the defect above on the cells it hit, whatever family they are in; about 75 s a switch for 1,260 cells on four cores (a debug build), so a family's few hundred cells cost minutes a switch, the 166 a few hours a pass |
| **R3** a third ring | the cost layer locked last, with a pass of its own | a rewrite has no surface to cross; its answers are the cells of the families it acts on, which would by then be locked without it |

**Ruled — the cost layer (owner, 2026-12-09): C, validated in the nightly only, never in the
normal PR gate.**  A rewrite is right when every cell it touches answers as without it;
the only instrument that can say so for a both-backend rewrite is the switch, and the place
every cell already runs is the crossing pass.  `performance.md` stays outside as the release
gate it is; complexity promises lock with their family.

**Where the nightly run goes.**  A daily job already exists: `switch-ab`
(`.github/workflows/switch-ab.yml`, 06:45, `CI_BUDGET.md`), `scripts/switch_ab.sh` over the
corpus `scripts/corpus_files.sh` names (`tests/scripts`, `tests/docs`, every cell of the
language suite) and the public consumers' suites.  It did not see the FORMAT_APPEND defect
for two reasons, each a gap the ruling closes:

- its matrix holds 33 of the 166 both-backend switches — the ownership and buffer family,
  which has no in-process checking form — and `LOFT_NO_FORMAT_APPEND` is not among them;
- its corpus has no crossing-pass cells until they graduate into the suite; the C10 cells
  and `f01` are this plan's probes.

So under C the nightly `switch-ab` runs every both-backend switch, and a family's crossing
cells are in its corpus by the time the family locks (a pass graduates its cells to the
suite, which the job already reads).  A pass itself runs no switch sweep; the nightly's
report on the pass's cells is part of what LOCKED waits for.

Measured: the sweep (12 switches, 1,260 cells), `f01` and `f02` on both backends with the
switch on and off, the three C10 cells, the chapters' scope lines.  Assumed: the 12 sampled
switches say how often a switch moves an answer — one in twelve here; a full sweep is the
first run of C.

## See also

[README.md](README.md) · [p1-inventory.md](p1-inventory.md) · [p0-premise.md](p0-premise.md) ·
[../../formal/README.md](../../formal/README.md) · [../../RULE_CROSSINGS.md](../../RULE_CROSSINGS.md)
