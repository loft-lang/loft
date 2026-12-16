<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# P7 — match completeness

**Status: analysis, 2026-12-16, on `tuxedo-loft2` at `15f252548` (a release build in a cloud
session, with that tree's `default/`).  46 cells on four configurations, 37 right; 15 more for
the question, its alternatives each run.  Four
defects: an absent `boolean?` takes the last arm (P7-D1, silent), an absent enum's null leaves
a complete match unreported (P7-D2, silent), a rest in a generic slice match crashes or is
refused by the C backend (P7-D3), and a pattern capture reads released storage when the
subject is written by another name (P7-D4).  One question, ruled (P7-R1: an absent subject
matches `null` and `_` only).  Nothing in loft was
changed.**

The pass is defined in [README.md § The families](README.md#the-families-in-risk-order):
`[]` and `[x, ..rest]` complete a match; a scalar `match` with a hole says so.  Rules:
`formal/matching.md`.  Cells: [probes/p7-match-completeness/](probes/p7-match-completeness/),
run with `LOFT=<binary> probes/p3-field-links/run_probes.sh probes/p7-match-completeness`
(the interpreter with the store checks on, `--native`, `--native --ship`, the static store
checker).  Every `EXPECT` was written before the run, from the rule its header names; a cell
that is not right carries its answer of today on a `// TODAY:` line.

| Group | Cells | What it crosses | Result |
|---|---:|---|---|
| `a` — completeness | 20 | the slice arms that cover every length, and each way they do not; a scalar hole; `true`/`false`; a missing variant, an arm after `_`, an arm twice; an ABSENT subject of each kind; declaration order | 17 right; `a11`, `a11b` (P7-D1), `a14b` (P7-D2) |
| `f` — the subject holds still | 13 | `(M-Fixed)` by each route a guard can write the subject: itself, a link, a closure, its holder; the arm's BODY writing the subject while a capture is in use, by name, by a link, by a callee | 10 right; `f08`, `f12`, `f13` (P7-D4) |
| `i` — idioms and neighbours | 7 | the first arm wins, a half-open range, text arms, a tuple subject, an alternation that binds, a link as the subject, an arm that leaves | 7 right |
| `g` — generics | 6 | a slice match in a function over `vector<T>`, by the kind of `T` | 3 right; `g03`, `g04`, `g05` (P7-D3) |

## What holds

The plan's two sentences hold as written.  `[]` with `[x, ..rest]`, an exact arm for each
short length with a rest arm, `[..rest]` alone, and a rest that is not last are complete
(`a01`, `a03`, `a05`, `a07`); a rest arm alone, a missing length and a guarded rest are refused
with the documented message (`a02`, `a04`, `a06`).  A scalar match with a hole answers null and
says so (`a09`).  A missing variant and an arm after `_` are refused (`a12`, `a13`); an arm
named twice is warned (`a15`).  The enum declared below the match answers the same (`a17`).

`(M-Fixed)` holds by every route for a subject that owns storage: a guard that reaches the
subject through its holder (`f04`), through a link to a vector (`f05`) or to an enum with
fields (`f10`) is refused, naming the subject — the link IS followed here.  For a plain enum
the guard by a link or by a closure is not refused (`f02`, `f03`, `f11`), and the arms after
it still test the value the match started with, which is what the rule promises.  So the
answers are right on all seven guard cells; the refusal `(M-Fixed)` words as a static error
is made for some subjects and not others.

## P7-D1 — an absent `boolean?` takes the last arm

`matching.md` § Patterns: *"A subject that is absent falls to the `_` arm, and where there is
none the match answers null."*

| Cell | The match, `w: boolean? = null` | Rule | Answers |
|---|---|---|---|
| `a11` | `match w { true => "y", false => "n" }` | null | **`n`** |
| `a11b` | `match w { false => "n", true => "y" }` | null | **`y`** |

An absent boolean answers `true`'s arm when that arm is written last.  A `null` arm written
FIRST takes `false` too (`q1/c2`, § P7-Q1): the two faces of one test, "not true".  No diagnostic, the same
on every configuration, and the same when the function is typed `-> text`.  `(M-Bool)` made
the last arm the fallback so a `boolean` match is not nullable; the subject's type is not
asked, so a `boolean?` gets the same lowering.  `null == false` is `false` everywhere else in
the language, so no reading makes `n` right, and none makes the answer depend on arm order.

## P7-D2 — an absent enum falls through a complete match, unreported

The same sentence ends *"… the match answers null, which `(N-Store)` then reports at the slot
it reaches."*

`a14`: `c: Color? = null` under an arm for every variant answers null: as the rule says.
`a14b`: the same match as the body of `fn n(c: Color?) -> text` prints `null` and gives **no
warning** — a function typed `text` answers null and nothing says so.  `a18` is `a14` for an
enum with fields.  `(M-Exhaust)` calls a complete match one that *"can never fall through to
nothing at runtime"*; over an `E?` it can, and the report the rule relies on is not made at
a return.

## P7-D3 — a rest in a generic slice match

`fn n<T>(v: vector<T>) -> integer { match v { [] => 0, [_, ..rest] => 1 + len(rest) } }`

| Cell | `T` | Interpreter | `--native`, `--ship` |
|---|---|---|---|
| `g02` | a record | `2` | `2` |
| `g03` | `integer` | `2` | refused: *"the C backend does not carry this program yet: n: an integer expected, a Ref found"* |
| `g04` | `float` | `2` | refused: *"a float expected, a Ref found"* |
| `g05` | `text` | **segmentation fault** | refused: *"a text expected, a Ref found"* |

`g01` (fixed lengths, no rest) and `g06` (the same match written for `vector<text>`) are right
everywhere.  So the fault is the rest's element type inside a generic: it is taken as a
record's where `T` is a scalar or a text.  Three faces of one defect: a crash, and a program
one backend runs and the other refuses (@C170).

## P7-D4 — a capture reads released storage when the subject is written by another name

`match e { Wrap { inner } => { <write e>; "{inner.t} {inner.n}" } … }`, `inner` a record.  A
pattern capture is a view of a part of the subject.  The body may write the subject
(`(M-Fixed)`: *"the tests are over by then"*); the question is what the capture reads after.

| Cell | The write in the body | Answers |
|---|---|---|
| `f06` | `s = Dot`, the capture a scalar | `7` — right |
| `f07` | `e = Empty`, by the subject's own name | `hello 7` — right: the capture keeps what it bound |
| `f12` | `wipe(e)`, a callee that empties it | **`null 0`** on every configuration |
| `f08` | `l = Empty`, through a link `l = &e` | **a read after free** |
| `f13` | the same, the capture made by `if e is Wrap { inner }` | **a read after free** |

`f08` and `f13`: with `LOFT_STRICT_STORES=1 LOFT_POISON=1` the interpreter reports *"2
store-lifetime violation(s)"* and prints poison.  Without the checks, and on `--native` and
`--ship`, the program prints `hello 7` — out of storage the write released, so it is right by
accident.  The static store checker (`LOFT_OWN_ORACLE=check-records`) reports nothing: a miss.
Replacing the subject through the link with another `Wrap` does the same.  Three routes to
one write, three answers; only the one the compiler can see under the subject's name is right.

This is a store-lifetime defect, so it is owed in three places (STORE_RECORDS.md § Every new
defect): the compiler, the store records, and the static checker, which must report `f08`
with the cure switched off.

**The third finding of one class** in one evening: P13-D1 (a walk and an append by a link),
P6-E1 (a proof and a write by a link), and this.  Each check asks "is this place written?"
by the name it knows; `(B-Disturb)` and C13 already answer "which names are this place?" for
a link to an element.  A capture, a proof and a walk want the same answer.

## P7-Q1 — an absent vector as a match subject: the alternatives, each run

`v: vector<integer>? = null` under `[]` and `[x, ..rest]` takes the `[]` arm, with no
diagnostic (`a08`).  Three kinds of absent subject give three answers: a vector is the empty
one, an enum falls through to null, a boolean takes the last arm.  The rule states the enum's.
Cells: [probes/p7-match-completeness/q1/](probes/p7-match-completeness/q1/), 15, the same on
the interpreter, `--native` and `--ship`.

**What the rest of the language says of the same value** — the neighbours a rule should agree
with:

| Read | Cell | Answers |
|---|---|---|
| `for x in v` | `n1` | refused: *"cannot iterate over vector<integer>? because it is NULLABLE … there is no implicit unwrap"* |
| `len(v)` | `n2` | `0`, with the `(N-Store)` warning |
| `v == e`, `e` the empty vector | `n3` | `false` — absent is not empty |
| a `text?` under a `""` arm | `n4` | not taken: falls to `_` |
| an `integer?` under a `0` arm | `n5` | not taken: falls to `_` |
| an `E?` under an arm for every variant | `a14` | not taken: the match answers null |
| **a `vector?` under a `[]` arm** | `t1` | **taken** |

The slice match is the one read that takes an absent value for its type's default.

**The alternatives.**  A: as now, and the rule says an absent vector is the empty one.  B: as
now, and a `vector?` subject is warned as `len` warns it.  C: `[]` does not take an absent
vector; it falls to a `null` arm or `_`, and where there is none the match answers null — the
enum's sentence, for every kind.

| Program | Cell | Today | A | B | C |
|---|---|---|---|---|---|
| `[]`, `[x, ..rest]` over absent, empty, two | `t1` | `empty \| empty \| has 7+1` | the same | the same, and a warning | absent takes no arm: the match answers null |
| a `null` arm first | `t2` | `absent \| empty \| has 7+1` | the same | the same, no warning | the same |
| a guard that leaves, then the match | `t3` | `absent \| empty \| has 7+1` | the same | the same, no warning | the same |
| `match v ?? []`, `match v?` — absent MEANT as empty | `t4`, `t5` | `empty \| empty \| has 7+1` | the same | the same, no warning | the same |
| a rest arm and `_` | `t6` | `none \| none \| has 7+1` | the same | the same | the same |
| a `null` arm written after `[]` | `t7` | `empty \| …` — **the `null` arm is dead, silently** | stays dead | stays dead | `absent \| empty \| has 7+1` |

Every spelling a program needs under B or C exists and runs today (`t2`–`t5`): nothing has to
be built for the cure, only the default changes.

**What each costs.**

| | A | B | C |
|---|---|---|---|
| Agrees with `==` (`n3`) | no | no | yes |
| Agrees with `for` and `len` (`n1`, `n2`) | no | yes | yes — a discharge or a `null` arm is asked for |
| Agrees with a `text?`, an `integer?`, an `E?` (`n4`, `n5`, `a14`) | no | no | yes |
| A written `null` arm is always live (`t7`) | no | no | yes |
| One sentence for every kind of subject | no — three | no | yes: *an absent subject matches `null` and `_` only* |
| Programs whose answer changes | none | none | a `vector?` under `[]` with no `null` arm, `_` or discharge |
| Such programs found | — | — | 0: of 82 files with a slice arm (the compiler in loft, `lib/`, `tests/`, the user docs, eight library repos, tile-world-game) none matches a nullable vector |
| Other languages, run | — | — | Python: `None` takes neither `[]` nor `[x, *rest]`.  Rust: `Some([])`, `Some([x, rest @ ..])` is refused, *"`None` not covered"* |

Not in the census: the language suite and the games other than tile-world-game.

**Ruled C (P7-R1, owner, 2026-12-16): an absent subject matches `null` and `_` only, for
every kind of subject.**  Not built.  The choice inside it (the last paragraph of this
section) is still open.

**Why C was recommended.**  It is the only one that agrees with every neighbour, and it makes the
three kinds one rule.  That rule is also P7-D1's cure (an absent boolean matches `null` and
`_` only) and gives P7-D2's its use (a match that answers null is reported where the null
lands).  The premise was probed before this was written, and one half of it failed:

| Cell | The premise | Answers |
|---|---|---|
| `c1` | a `null` arm on an `E?` takes the absent value and no other | holds: `absent \| green` |
| `c3` | the same on a `boolean?`, the `null` arm last | holds: `absent \| n \| y` |
| **`c2`** | **the same, the `null` arm FIRST** | **fails: `absent \| absent \| y` — the `null` arm takes `false`** |

So P7-D1 is wider than its first two cells: on a `boolean?` a `null` arm written first takes
`false` as well as the absent value, on every configuration, silently.  The `null` test of a
boolean subject reads "not true".  C needs that fixed first; it is a defect under A and B too.

One choice inside C is the owner's as well: a `vector?` or `E?` match with no `null` arm
and no `_` either answers null and is reported by `(N-Store)` (the enum's sentence today), or
is refused as incomplete, *"missing: null"*, as Rust refuses it.  The first changes no rule;
the second makes `(M-Exhaust)`'s *"can never fall through to nothing"* true for a `τ?`.

## Not run

`#width 32`, `--html`, through a library; a cursor match (`P-Cursor`, `P-Rule`); a match in a
`par` worker or a generator; nested patterns (C8 covers their totality); `P-Opt` and `P-Rep`
groups; a `match` over a `sorted` or `hash` element; the catalogue claims of @F29 and @F99.

## For the builder stream

1. P7-D4 in its three places, with `f08`, `f12`, `f13` right.
2. P7-D1: the `(M-Bool)` fallback asked only of a non-null `boolean`; `a11`, `a11b`.
3. P7-D2: the null a complete match over `E?` answers reported at a return; `a14b`.
4. P7-D3: the rest's element type in a generic; `g03`–`g05` on both backends.
5. P7-R1 (ruled C): `[]` does not take an absent vector; `q1/t1` then answers null for it and
   `q1/t7`'s `null` arm is live; `matching.md`'s sentence on an absent subject says every kind.
   `q1/c2` is P7-D1's.  The choice inside C waits on the owner.
