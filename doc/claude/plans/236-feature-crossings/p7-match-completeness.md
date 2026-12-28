<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# P7 — match completeness

**Status: the analysis is finished, 2026-12-17, on `tuxedo-loft2` at `15f252548` (a release
build in a cloud session, with that tree's `default/`); the pass is not, while what it found is
open.  198 cells: 109 by hand (87 right), 15 for the question, two generated matrices (36 for
the absent subject, 29 as ruled today; 34 for present values, 33 right), 4 through a library.
Every cell run again at 32 bits and as a browser page, and all but group `r` with `main` above
what it uses.  Eight defects: an absent
`boolean?` takes the last arm and a `null` arm takes `false` (P7-D1, silent); an absent enum's
null leaves a complete match unreported (P7-D2, silent); a rest in a generic slice match
crashes or is refused by the C backend (P7-D3); a pattern capture reads released storage or
another value when its subject is written (P7-D4); the slice arms' cover is seen only when the
last arm completes it (P7-D5); two programs depend on where a type is declared (P7-D6); a
float literal pattern is refused at 32 bits (P7-D7); the arm that takes an absent record is
refused after a pattern that takes every record (P7-D8).  One gap (P7-G1).  One question, ruled
(P7-R1), not built.  The catalogue's claims hold; two of the user doc's are stale.  Nothing in
loft was changed.**

**Built 2026-12-21 on `tuxedo-loft2`: every defect, the gap and the ruling — § Built.**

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
| `k` — a capture's boundary | 7 | P7-D4 by the kind of capture: a slice element, the record's own fields, the capture handed on, `whole:`, `is not`, a capture taken from a loop variable | 4 right; `k04`, `k05`, `k07` (P7-D4) |
| `c` — the catalogue | 10 | each claim of @F29 its example does not run (§ The docs check) | 10 right |
| `b` — below the top | 4 | an absent `boolean?` as a tuple element, a field, a slice element; a `null` arm after the complete slice arms | 2 right; `b03` (P7-G1), `b04` (P7-D5) |
| `d` — the user doc, claim by claim | 12 | `LOFT_CONTROL.md`'s match section: what a binding gives by element type, a rename in `is` and in `match`, the limit on multi-pattern slice arms, an element after a rest, a nested element, guards and cover, arm types | 10 right; `d02`, `d08` are stale claims (§ The docs check) |
| `u` — cursor matches | 9 | `(P-Cursor)`, `(P-Rule)`, `(P-Atomic)`: a prefix read from `pos`, the commit's write, a failed arm, two matches in turn, a guard refused, the cursor by a link and in a callee, a rule element that answers and one that fails | 9 right |
| `o` — declaration order | 4 | the two programs the order twins found, each with its control | 2 right; `o01`, `o03` (P7-D6) |
| `r` — the remainders | 17 | a match in a `par` worker and in a generator, a capture held across a `yield`; a match over the records of a `hash` and a `sorted`, and over a lookup that finds nothing; an optional group, `*`, `+`, an alternation at one position; patterns two variants deep | 13 right; `r05` (P7-D4), `r17` (P7-D2), `r08`, `r16` (P7-D8) |
| `lib/` — through a library | 4 | a library's enum covered and with a variant missing, its types named by the qualifier, a capture of its variant's field | 4 right |
| `present/` — generated | 34 | nine sets of arms over eight kinds of subject, every rotation of the arms, the answers worked out by `(M-Match)` in `present_matrix.py` | 33 right; the other is P7-D5 |
| `absent/` — generated | 36 | P7-R1: six kinds of subject by six forms of the arms, the answers worked out from the ruling by `absent_matrix.py` | 29 as ruled today (§ P7-R1's matrix) |

The choices the cures made, for the owner to confirm: [p7-questions.md](p7-questions.md).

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

**Below the top it holds.**  An absent `boolean?` as a tuple element or a field sub-pattern
falls to `_` (`b01`, `b02`): the defect is the top-level subject's lowering.

## P7-D2 — an absent enum falls through a complete match, unreported

The same sentence ends *"… the match answers null, which `(N-Store)` then reports at the slot
it reaches."*

`a14`: `c: Color? = null` under an arm for every variant answers null: as the rule says.
`a14b`: the same match as the body of `fn n(c: Color?) -> text` prints `null` and gives **no
warning** — a function typed `text` answers null and nothing says so.  `a18` is `a14` for an
enum with fields.  `(M-Exhaust)` calls a complete match one that *"can never fall through to
nothing at runtime"*; over an `E?` it can, and the report the rule relies on is not made at
a return.  `r17` is the same for a record: `match r { R { k, v } => k + v }` over an absent
`R?` in `-> integer` prints `null`, unreported.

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

**The boundary, by the kind of capture** (the write through a link unless said):

| Cell | The capture | Answers |
|---|---|---|
| `k01`, `k02` | a slice ELEMENT (`[first, ..rest]`), the vector cleared by a link and by name | `hello` — right |
| `k03` | the record's own fields, `Wrap { inner: Box { t, n } }` | `hello 7` — right: a text and a scalar are copies |
| `k06` | `if e is not Wrap { inner } { return; }`, the subject emptied by name | `hello` — right |
| `k04` | the capture handed to a function after the write | **`USE AFTER FREE (read)`** under the store checks |
| `k05` | `whole: Wrap { inner }` | **`USE AFTER FREE (read)`**, and the answer `false` |
| `k07` | taken from a loop variable, the vector's element replaced BY INDEX in the body (`es[0] = Empty`) | **`null`** on every configuration, no violation reported |

So it is a record capture of a variant's field (and the `whole:` name) that is at risk; a
slice element and a scalar or text field are not.  `k07` reaches it with no link at all: the
write names the vector, the capture came through the loop variable.

This is a store-lifetime defect, so it is owed in three places (STORE_RECORDS.md § Every new
defect): the compiler, the store records, and the static checker, which must report `f08`
with the cure switched off.

**The third finding of one class** in one evening: P13-D1 (a walk and an append by a link),
P6-E1 (a proof and a write by a link), and this.  Each check asks "is this place written?"
by the name it knows; `(B-Disturb)` and C13 already answer "which names are this place?" for
a link to an element.  A capture, a proof and a walk want the same answer.

`r05` is `k07` in a generator: the capture is read after a `yield`, the consumer writes
`es[0] = Empty` between the two steps, and the capture reads `0` for `7` — on every
configuration, and here the strict store checks say nothing either.

## P7-D5 — a `null` arm after the complete slice arms is refused

`match v { [] => …, [x, ..rest] => …, null => … }` over a `vector<integer>?` is refused:
*"match on vector is not exhaustive — a slice pattern can fail"* (`b04`, and the matrix's
`m_vector_null_last_no_wild`).  With the `null` arm written first it compiles (`q1/t2`).  The
two slice arms cover every length wherever the third arm stands; the check reads the LAST arm.
Under P7-R1 a `null` arm is the spelling a `vector?` match needs, so this is in its way.

**The same from the other side** (`present/n_vector_rest_1`): `[x, ..rest] => …, [] => …,
[..init, last] if last > 6 => …` is refused the same way, and compiles with the guarded arm
first or second.  The two covering arms are there in every order; a third arm after them —
a `null` arm, or a guarded one — unmakes the cover, where an arm after a complete set is at
most unreachable.  The check asks the last arm.

## P7-D6 — two programs depend on where a type is declared

`(F-Order)`: a program means the same whatever order its items are declared in.  Every hand
cell was run again with `fn main` moved above everything it uses: 83 twins, 80 with the same
verdict on the three configurations.  The three that differ are two defects, each refused only
with the type declared BELOW the function:

| Cell | The program | Declared above | Declared below |
|---|---|---|---|
| `o01` | `v: vector<Tok> = [Kw { k: 7 }, End]; match v { [Kw { k }, ..] => … }` | `7` | refused: *"Expect token }"* at the pattern |
| `o03` | `v = [Box { n: 7 }, Box { n: 1 }]; l = &v; len(l)` | `2` | refused: *"Variable 'l' cannot change type from &Box to vector<Box>"* |

`o01` needs both halves: the vector answered by a function (`o02`), or a plain enum subject,
compiles with the enum below.  `o03` is no match at all — a link to a vector literal of a
struct declared later — and was found only because the order twins ran `k01`.

## P7-D7 — a float literal pattern at 32 bits

All 177 cells were run with `--width 32`.  170 answer as at 64 bits.  The six `float?` cells
of the absent matrix are refused: `match v { 0.0 => … }` over a `float` subject says *"cannot
match single against pattern of type float"*.  At 32 bits a plain `float` is a `single`, and
a literal in an expression follows; a literal in a PATTERN stays 64-bit, so a program that
matches a float against a literal compiles at one width and not at the other (the same with a
non-null `float`).  The seventh difference is a message that names `vector<i32>`.

## P7-D8 — the arm for an absent record is refused after a pattern that takes every record

`r08`: `match h[9] { R { k, v } => …, _ => -1 }`, the lookup finding nothing.  By P7-R1 the
`_` arm is the one that takes an absent subject; the program is refused: *"this pattern
matches every R, so the arm after it can never be selected — move it to the end"*.  `r16`:
a `null` arm in that place, the subject a parameter `r: R?`, is refused with the same words.
The check that a struct pattern takes every `R` is asked of an `R?` too.

| Arms over an absent `R?` | Today |
|---|---|
| `null => …` FIRST, then `R { k, v }` (`r09`) | accepted, right |
| `R { k, v } if k > 0`, then `_` | accepted, right |
| `R { k: 1, v }`, then `_` | accepted, right |
| `R { k, v }`, then `_` or `null` (`r08`, `r16`) | refused |
| `R { k, v }` alone (`r17`) | accepted; answers null, unreported (P7-D2) |

An enum is not treated so: `Red`, `Green`, `Blue` and then `_` or `null` over a `Color?` is
accepted and takes the absent subject.  The message's advice cannot be followed (the arm is
at the end), and the form it leaves the author with is the last row.

## P7-G1 — a boolean literal is no slice element

`match v { [true] => …, [false] => …, _ => … }` over a `vector<boolean?>` is a parse error,
*"Expect token ,"* (`b03`).  An integer literal is a slice element (`[9, ..]`); a boolean one
is not, and the message names neither the literal nor a cure.

## The docs check

**The user doc, `LOFT_CONTROL.md` § Match, claim by claim** (`d01`–`d12`).  Ten hold: a struct
element's binding is a view and a text element's a copy; a text PAYLOAD of a variant is a
view; a `..rest` is fresh; `is Circle { radius: r }` is refused with the advice to use `match`,
and `match` binds it so; an element after a rest; a nested element; guards do not cover; the
arms' types agree.  Two are stale:

| Cell | The doc says | The build |
|---|---|---|
| `d02` | the example `match ns { [n, ..] => { n = 77; }, _ => { } }` shows a scalar element is a copy | refused: *"`n` is a pattern capture and is not assigned"* (VP-R1).  The doc's own example no longer compiles |
| `d08` | *"One limit worth knowing.  A multi-pattern arm … does not accept slice patterns"* | `[], [_] => "short"` is accepted and answers `short`: the limit is lifted |

**Cursor matches hold** (`u01`–`u09`): a slice pattern reads a prefix from `pos` and the
committing arm writes it; an arm that fails after its first element, and a rule element that
answers null, leave `pos` where it was; a guard on a cursor arm is refused with its reason; a
cursor matched through a link or in a callee moves for its owner.

**Through a library** (`lib/`): a library's enum is covered and refused as in one file, its
types are named by the qualifier in a pattern, and a scalar capture of its variant's field
keeps its value.

@F29's first example is run by the feature tests; the other claims of the page were run here,
and all ten hold (`c01`–`c10`): a hole returned into a declared `text` warns and one bound to
a local does not; a `null` arm first on an integer leaves zero to its own arm; `|` on scalars
and `,` on variants; an alternation over a tuple in either order, and inside a field; a name
only some options bind is nullable; `whole:` is a view a write reaches the original through; a
bare name with a guard; a tuple pattern that binds.  @F99's claims are each a worked example
the repository already runs (`tests/scripts/35h`–`35j`, @FTR-050 to @FTR-054); not run again.
The `loft-write` skill's match section says two things, both true (`d12`, and the arm
separator its error table names).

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

### P7-R1's matrix

`probes/p7-match-completeness/absent/absent_matrix.py` writes one program per kind of subject
(`boolean?`, `integer?`, `float?`, `text?`, an enum, a vector) and form of the arms (`_`
last; a `null` arm first; a `null` arm after the zero's arm; the value arms alone; a `null`
arm first or last with no `_`), each printing the answer for the absent value, the type's
zero and another value.  Its `EXPECT` is computed from the ruling.  36 programs, the same on
three configurations: **29 answer as ruled today.**

| Kind | As ruled | Not yet |
|---|---:|---|
| `integer?`, `float?`, `text?`, an enum | 24 of 24 | — a `null` arm takes the absent value and never the zero, in any position |
| `boolean?` | 3 of 6 | `null` first takes `false` (2 forms); the value arms alone send the absent one to the last arm — P7-D1 |
| a vector | 2 of 6 | `[]` takes the absent vector (3 forms) — the ruling, unbuilt; a `null` arm last is refused — P7-D5 |

One choice inside C is the owner's as well: a `vector?` or `E?` match with no `null` arm
and no `_` either answers null and is reported by `(N-Store)` (the enum's sentence today), or
is refused as incomplete, *"missing: null"*, as Rust refuses it.  The first changes no rule;
the second makes `(M-Exhaust)`'s *"can never fall through to nothing"* true for a `τ?`.

## The browser build

Every cell outside `lib/` built with `--html` and run in headless Chrome (clang 18,
`wasi-libc`, the wasm32 compiler-rt; the page's console read as the output): 194 cells, 168
print the interpreter's last line, 24 are refused by both, and 2 are `g03` and `g04`
(P7-D3: the C backend's refusal, so no page).  `g05`, which crashes the interpreter, prints
the right answer as a page.  Nothing is the browser's own.

## Not run

Group `r` with `main` above what it uses.  The `lib/` cells as browser pages.  A cursor match
in a `par` worker.

## Built

On `tuxedo-loft2`, 2026-12-21, on the 2026-12-21 join.  Every cell right on the interpreter with
the store checks on, `--native`, `--native --ship` and the static store checker: the 120 hand
cells (eight added: `k08`–`k15`), `q1/` 15, `absent/` 36, `present/` 34, `lib/` 4.  The cells
that were wrong carry their old answer on a `// WAS` line.

| | What was built | Rule |
|---|---|---|
| P7-R1 | an absent subject matches `null` and `_` only, every kind of subject | `(M-Absent)`, @C210 |
| P7-D1 | the `(M-Bool)` fallback for a non-null `boolean`, or a `boolean?` with a `null` arm beside `true` and `false`; a `null` arm on a `boolean?` tests absence with `==` | `(M-Bool)`, `(M-Absent)` |
| P7-D2 | a nullable subject's match that no `null` or `_` arm takes answers `τ?`, so `(N-Store)` reports it, naming the subject's cure (a `null` arm or `_`, or `!` after the subject); `examples/front_end.loft` writes `match nodes[i]! { … }` | `(M-Absent)`, `(N-Store)` |
| P7-D3 | a generic slice element reads at the instance's stride | `(G-Mono)` |
| P7-D4 | a whole write through a link to a local is the event on that local; an overwrite of an enum ends its payload's views, in the body, in a callee and at a generator's `yield` (switches `LOFT_NO_WHOLE_LINK_EVENT`, `LOFT_NO_VARIANT_VIEW_END`); the heap graphs read a link's write-back, so the checker reports `f08`, `f13`, `k04`, `k05` with the cure off (`own_sweep.py`: CAUGHT) | `(B-Disturb)`, `(G-Arg-Share)`, `(B-Ref-Write)` |
| P7-D5 | the slice cover is asked of the unguarded slice arms wherever they stand | `(M-Total)` |
| P7-D6 | fixed on the join by the (F-Order) work | `(F-Order)` |
| P7-D7 | a decimal literal pattern is a `single` at 32 bits | `(W-Lit)` |
| P7-D8 | a struct pattern over an `R?` does not take the absent record | `(M-Absent)` |
| P7-G1 | `true` and `false` are slice elements | — |
| P7-E1 | `(M-Fixed)` also refuses a guard that writes the subject through a closure's capture or a stack link | `(M-Fixed)` |
| found | a `[]` handed to a `vector<τ>?` parameter was an internal compiler error (the C backend refused it): the parameter seeds the literal's element type through the `?` | `(L-Null)` |
| found | `(M-Wild)` held for an enum and a scalar subject only: an arm after `_` over a slice or a tuple was refused as *"Expect token }"*, one after a tuple of only `_` and bindings or a rest-only slice compiled and was never selected, and loft in loft refused none of them (`a13` answered `0`).  Every unguarded arm that takes every value now refuses the arms after it, in both implementations; after a rest-only slice over a `vector?`, one arm that takes absence may follow.  Three corpus programs lost a dead trailing `_` (`35p-iterator-match`, two suite cells) | `(M-Wild)` |
| docs | `LOFT_CONTROL.md`: the scalar-copy example uses `+=` (a capture is never assigned, `(P-CapNoAssign)`); a multi-pattern arm takes slice patterns | — |

**The choice inside C, ruled by the owner:** a `vector?` or `E?` match with no `null` or `_`
arm answers null and is reported where the null lands; it is not refused.

## For the builder stream

1. P7-D4 in its three places, with `f08`, `f12`, `f13`, `k04`, `k05`, `k07`, `r05` right.
2. P7-D1: the `(M-Bool)` fallback asked only of a non-null `boolean`, and a `null` arm that
   tests absence, not "not true"; `a11`, `a11b`, `q1/c2`, the matrix's three `boolean` cells.
3. P7-D2: the null a complete match over `E?` answers reported at a return; `a14b`.
4. P7-D3: the rest's element type in a generic; `g03`–`g05` on both backends.
5. P7-D8: the every-`R` check not asked of an `R?`; `r08`, `r16` — it is P7-R1's rule for a
   record, and `r17` is P7-D2's.
6. P7-D5 (`b04`, `present/n_vector_rest_1`), P7-D6 (`o01`, `o03`), P7-D7 (the absent matrix's
   float cells at `--width 32`) and P7-G1 (`b03`).
7. The two stale claims of `LOFT_CONTROL.md` (`d02`, `d08`).
8. P7-R1 (ruled C): `[]` does not take an absent vector; `q1/t1` then answers null for it and
   `q1/t7`'s `null` arm is live; `matching.md`'s sentence on an absent subject says every kind.
   `q1/c2` is P7-D1's.  The choice inside C waits on the owner.
