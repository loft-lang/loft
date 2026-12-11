# C23 — A definition the compiler calls by its name

**Status: evaluated 2026-12-09; ruled the same day (C23-R1, C23-R2, and C23-R9: the step is `c#next`, the position `#after`, in two releases); C23-R10: a test is marked `#test`, its name means nothing; C23-D1 fixed with it.  Built: C23-R9's first release (`#after` on a text loop, a text cursor and a `File`; `#next` refused on each, naming `#after`) and C23-R11 (`f#offset`; `f#index` on a `File` that is no loop's variable refused), as `(I-After)` and `(I-Index)` in [formal/iteration.md](../../formal/iteration.md); `loft-libs-graphics` #147 and `loft-libs-world` #78 move off `f#next`.  C23-R1: `operator drop`, `operator copy`, `operator lit` and `operator hole_<kind>`, none called by name (`(Op-Hook)` in [formal/operators.md](../../formal/operators.md)); after the daily release of 2026-12-10 the old `fn OpDrop` / `fn OpCopy` spelling is refused (`hook-written-as-fn`, an error whose edit `loft fix --apply` makes), and `fn lit` / `fn hole_<kind>` are ordinary methods; the libraries moved to `operator drop` (branches + PRs of 2026-12-11).  C23-R10: `#test` marks a test (`(F-Test)` in [formal/calls.md](../../formal/calls.md)); `loft --tests`, the interpreter's run of a program without `main` and the C backend's ask one rule (`Data::narrow_to_tests`), which fixes C23-D1; a file that marks none runs every function — a name means nothing (built 2026-12-11, `test-by-name` gone); this repository's, the suite's and the libraries' tests carry the mark (`tests/t01`–`t05`).**  Measured on `main` at
`3a1ff6f65`, interpreter and `--native`.  The cells are in
[probes/c23-named-hooks/](probes/c23-named-hooks/); a cell with `// EXPECT:` has one right
answer and runs under `probes/p5-user-operators/one.sh`, a cell with `// TODAY:` records what
the build answers where the right answer waits on the ruling below.

**What "a release" means for the steps held here (owner, 2026-12-10).**  A daily release counts
([RELEASE.md § Release cadence](../../RELEASE.md#release-cadence)): a step held "for the release
after" or "until a release carries it" may go once a daily build carries the step before it.  The PR of 2026-12-10 is that daily
build for C23: after it the libraries' direction is settled, and the held steps continue on
2026-12-11 —
C23-R9's second half (`c#next` steps), the old `fn` hook spelling with its
`hook-written-as-fn` advice, the unmarked `test_*` fallback with its `test-by-name` advice,
and the libraries and consumers taking `#test` and `operator drop`.  Built 2026-12-11: all of
them.  C23-R9's second half: `#next` after any place that holds a cursor is its step (`c#next`,
`h.g#next`, `v[i]#next`, through a generic's bound too), on a generator as on a type with
`operator next` (owner, 2026-12-11: the place form too, so the step has one spelling);
`next(c)` and `c.next()` are refused (`step-written-as-call`, an edit `loft fix --apply` makes),
and the suite's and this repository's 505 step calls moved.  The consumers' `#test` marks are
pushed as branch `loft-2026-12-test-marks` in dryopea and tile-world-game (crawler had them);
dryopea's `scripts/examples.sh` now steps over a `#test` line between a tag and its `fn`.  Counted in their trees on 2026-12-11: none writes `fn Op…` or a `fn lit` / `fn
hole_<kind>` hook; dryopea has 102 test files and tile-world-game 176 that name `test_*`
functions without `#test`, so each such file now runs every zero-parameter function, its helpers
too (dryopea's `tests/20_a5_the_frame.loft` runs `pal()` and `grassy()`); the edit is a `#test`
line above each `fn test_`; crawler marks its tests already.

## The question

The owner (2026-12-09): *"we currently leak an internal detail in the fn OpDrop people can
define on their class. Evaluate how many other similar cases we still have here and the best
way to prevent this"* — and what the problem is: *"this defined function can look like an
ordinary function to someone that hasn't read the stdlib (and they should not need to) but
this is clearly not a normal function."*

So the class is **a plain `fn` whose meaning comes from its name alone**: nothing at the
definition says the compiler will call it.

## The class, counted

[INTERFACES.md § How first-grade a library type is](../../INTERFACES.md) lists every way a
program's type gives the language something to call.  Eight families; five are written with
`operator`, three with a plain `fn` and a fixed name.

| what the type gives | written | called by name? |
|---|---|---|
| render in `"{x}"` | `operator to_text` | refused (@C176) |
| order | `operator compare` | refused |
| `+ - * / %`, unary `-` | `operator plus` … `negate` | refused |
| `x as T` | `operator to_<t>` | refused |
| `for x in v` | `operator next` | the step call is its form |
| **run at the owner's death** | **`fn OpDrop(self: T)`** | **yes** |
| **lease a copy** | **`fn OpCopy(self: T)`** | **yes** |
| **receive the parts of `"{…}"`** | **`fn lit(self: T, s: text)`, `fn hole_<kind>(self: T, v: τ)`** | **yes** |

**Three families remain: `OpDrop`, `OpCopy`, and `lit` with its `hole_<kind>` methods.**  The
operator push (@C132, @C176) named the first two as left out: the parser's own comment reads
"`OpDrop`, `OpCopy` and `OpIterate` stay hooks" (`OpIterate` is a stdlib operator; a program
defines no such function).  The third was not named anywhere as an exception.

`fn main` and `fn test_*` are picked by name too, but the name only picks where a run starts:
the body is an ordinary function and nothing else in the program changes.  They are not
counted.

## What the plain spelling costs — measured

**It reads as an ordinary method.**  `fn OpDrop(self: H) { … }` has the grammar of every other
method.  `operator drop` is refused, and the refusal lists the operators without naming the
hook (`hook/h02`); a plain `fn drop` is accepted as an ordinary method and nothing points at
`OpDrop` (`hook/h03`).  A plain `fn to_text`, by contrast, is told to be written with
`operator` (`hook/h07`).

**It is callable by name, and the call releases a value twice.**  An `operator` definition is
refused when called by name (`hook/h06`); the hook is not.

| cell | program | today, both backends |
|---|---|---|
| `hook/h04` | `fn close(h: H) { h.OpDrop(); }` then the scope end | the run stops: "a value was released twice" |
| `hook/h05` | `for e in v { OpDrop(e); }` over a `vector<H>` | every hook runs twice; nothing is said |

`(H-DropOnce)` in `formal/heap.md` is the rule behind the first row, and its text states the
second: the check is made at run time, only "for a value that is the root record of a store of
its own type; one held inline or as an element is not", and not in a shipped build.  The rule
names two causes — "a fault of the program (it called `OpDrop` itself) or of the compiler".
The first cause exists only because the hook is a function a program can call.

**A method named `lit` changes what a text literal is.**  A type with
`fn lit(self: Lamp, s: text)` takes a format string wherever a `Lamp` is expected:
`show("kitchen {1 + 1} x")` compiles and calls `lit` and `hole_int` (`hook/h08`).  The same
type without `hole_int` is refused for the missing method, so the literal was already taken
for the type (`hook/h09`); without `lit` the literal is a `text` and the program is refused as
a type error (`hook/h10`).  `lit` is a name a program can choose for its own reasons, and the
definition gives no sign of the difference.

**The reason given for the spelling no longer holds.**  `Parser::check_drop_signature`
(`src/parser/definitions.rs`) says why `OpDrop` is a reserved name and not a marked
declaration: "for the same reason `to_text`, `OpAdd`, `next` and `OpIndex` are: every other
first-grade surface keys behaviour to a TYPE by the method's name".  All four have since
moved: three are `operator` definitions and `x[i]` on a program's type was removed (@C132).
The hook is the last surface keyed that way, with `lit` beside it.

## A second class: the compiler's own names, written by a program

Probing the first class showed three name spaces the compiler uses for itself and does not
keep to itself.

| cell | a program writes | today, both backends |
|---|---|---|
| `reach/r04` | `fn OpMine(a: integer)` | accepted: an `Op` prefix passes the lower_case rule that refuses `fn Other` |
| `reach/r01` | `OpAdd(1, 2)` | `3` — 18 of the 22 operator group names answer a call (`OpGe`, `OpGt`, `OpAppend` do not; `OpMin` reaches a message naming `OpMinSingleInt`) |
| `reach/r02` | `x = OpCast(3)` | compiles; `x` prints as an empty line |
| `reach/r03` | `OpAddInt(1, 2)` | refused, "Unknown function" — a single operator is hidden, its group name is not |
| `names/n01` | `__work_1 = "a"; println("x{__work_1}y")` | prints `xxy`; nothing is said |
| `names/n02` | `__work_1 = 5`, then two format strings | the run crashes |
| `names/n03` | `__ref_1 = P { a: 1 }`, then a call that returns a `P` | prints `4 4 4` for `1 4 4`, then "a store was freed twice" |
| `names/n04` | `fn __lambda_main_0()` beside a lambda in `main` | parse errors that name `f_7integer___lambda_main_0` |
| `names/n05` | `x: __word = 3` | accepted: the stdlib's internal word type is nameable |

`names/n01` and `names/n03` answer wrong without a word.  No program in this repository, the
suite, the libraries or the consumer applications writes a name starting with `__` in code,
so these were found by looking, not met.

## What a program is shown

The same question on the other side: does a diagnostic show a name only the compiler knows?
Every probe program of this plan was run on the interpreter and its messages searched for
compiler-made names (`__…`, `Op…`, `n_…`, `t_<N>…`), plan tags, "not yet" wording and Rust
source paths.

Of 1,799 programs, 601 were given a message and **10 of those show one**: 7 a compiler-made
name (`__retbuf`, `__lambda_keep_…`, `OpFormatInt`), 8 a process word (the C backend's "does
not carry this program yet", one plan tag), 5 a Rust source path from a crash — the three
overlap, and six of the ten are closure cells of [p17-closures.md](p17-closures.md).

The printed strings in `src/` were searched for the same words: two diagnostics carry a plan
tag and "not yet supported" (`src/parser/closures.rs`, the `(P215-deferred)` pair that
[p17-closures.md](p17-closures.md) G5 met), and one says "cannot yet" (`src/tail_frame.rs`).
The class is small and it sits on refusals; the names a program can **write** are where the
wrong answers are.

## Ruled — C23-R1 (owner, 2026-12-09)

*"I do not want any operator defined fn to be callable."*

**No `operator` definition is called by name.**  It is the rule @C176 states, taken without
exception, and it is what makes the first recommendation below worth having: a hook written
`operator drop` is a hook no program can run a second time.  Held against the build, every
operator name called both ways (`a.plus(b)`, `plus(a, b)`):

| definition | called by name today | under the ruling |
|---|---|---|
| `operator plus`, `minus`, `times`, `divided_by`, `remainder`, `negate`, `compare`, `to_text`, `to_<type>` | refused, naming the form to write | as today |
| the stdlib's operator group names (`OpAdd(1, 2)`, 18 of 22) | answers | refused in a program |
| the three hooks, once they are `operator drop`, `copy`, `lit` / `hole_<kind>` | `fn OpDrop` answers (`hook/h04`, `h05`) | refused |
| **`operator next`** | **answers: `c.next()` and `next(c)` both step the cursor (`hook/h11`, `h12`)** | **open — below** |

**Why (owner, the same day):** *"they are deliberately cut from the default namespace so any
fn can be defined by the user without interfering with normal operations. Both on the
definition and the calling side."*  An `operator` definition lives outside the names a
program calls.  Measured, both backends: a program's `fn plus` beside `operator plus` is its
own function and `a + b` still reaches the operator (`step/s03`), and the same holds for
`next` (`step/s01`, `s02`).

**Open: `next` is the one operator a call reaches.**  C9 refused `next(c)`; C10 lifted that
([c10-shared-cursor.md](c10-shared-cursor.md) L2), because a cursor of a program's own type
had no step outside `for`, and a consumer generic over its cursor could not be written.
@C176 as amended reads "`next`'s form is the step call itself".  On the calling side that is
the interference the owner names: `c.next()` steps the cursor until the program gives the
type a `fn next`, and from then on the same call reaches that function (`step/s01`).

**The owner's question: move the step to `#next` only?**  A `#` word is the right kind of
form: a cursor already has them, two of them act (`#remove`, `#break`), and none is a name a
program can define, so no call reaches an operator any more.  **The word `#next` is taken, twice.**  On a text loop and a text cursor it is the byte offset
after the item last taken (`step/s04`, `s05`), written beside `#index` to slice
(`t[c#index..c#next]`).  On a `File` it is the byte position the next read or write lands at,
and it is assignable: `f#next = pos` seeks ([STDLIB_FILES.md](../../STDLIB_FILES.md)).  On a
struct cursor and a generator it is refused today for the first reason (`step/s06`, `s07`).
A text cursor uses the step and the offset in one line (`a = it.next(); … t[0..it#next]`),
so the one word cannot carry both.

**The owner's second question: rename that one to `#after`?**  `#after` is unused — no
source, stdlib, suite or doc line writes it, and `c#after` is an unknown word today.  Both
meanings are "the position after what was last read", which is how STDLIB_FILES.md words the
file's.  Every `#next` written in code on this machine, by what it is read on:

| | file position | of those assigned (a seek) | text loop | text cursor | not classified | total |
|---|---|---|---|---|---|---|
| the stdlib (`default/`) | 0 | 0 | 4 | 0 | 0 | 4 |
| the self-hosted compiler | 0 | 0 | 2 | 0 | 0 | 2 |
| `tests/` | 89 | 24 | 3 | 0 | 6 | 98 |
| the suite | 57 | 10 | 21 | 13 | 23 | 114 |
| published libraries (`graphics` 6, `world` 4) | 10 | 8 | 0 | 0 | 0 | 10 |
| consumer applications (4) | 0 | 0 | 0 | 0 | 0 | 0 |

228 uses, 156 of them the file position.  The step itself is called on 399 lines of the
suite and 47 under `tests/`, and by no library, consumer, stdlib or self-hosted source (the
consumer's four `next(…)` calls reach its own function).

**The first recommendation was A, with `#after`**: the form carries the operator's word, as
every other operator's form names it.  It counted on three refusals to keep the rename loud —
`#next` on a `File` and on a text loop variable has no step to mean and is refused naming
`#after`; `f#next = pos` is refused, `seek(pos)` and `position()` staying; on a text cursor
the word turns from an offset into the item, which a slice bound, an addition and an integer
bind refuse — and left one hole to read: a format string.  Assumed then: that a `#` word can
step and answer the item, and that it reads through a generic's bound.

### The alternatives, re-checked (2026-12-09, `main` at `3a1ff6f65`)

| | the step | the position word | existing code that changes | an old use that changes meaning without a word |
|---|---|---|---|---|
| A | `c#next` | `#after`, on a text and on a `File` | the 228 position uses, 10 of them in two published libraries (`graphics`, `world`), and the 446 step calls | **yes**: a text cursor's offset in a format string; one suite line (`I-Keep/a-cursor-keeps-the-position-…`: `"{tok}@{start}..{it#next}"`) would then take a step and print a character; and the two refusals in `I-Keep/a-position-cannot-be-made-up-…` (`println("{it#next}")`) would compile |
| A in two releases | first `#after`, with `#next` refused on a text and a `File`, naming it; one release later `c#next` steps | `#after` | as A, a release apart | no: every old use is refused for one release; the step leaves the call one release later |
| B | a new word (`c#take`) beside `operator next` | `#next`, as today | the 446 step calls | no; but the form no longer carries the operator's word |
| B′ | `c#take`, with the operator renamed `operator take` | `#next`, as today | the 446 step calls; the 20 `operator next` bodies outside the attic (suite 13, tests and docs) and one in this repo's `lib/process`, whose `for line in c.lines()` callers do not change; the `Steps` interface | no |

What each rests on, checked:

- **A `#` word can lower to a call that answers a value.**  The `#` dispatch
  (`src/parser/collections.rs`, from line 3432) sets the expression and its type for each
  word; `#remove` already lowers to an emitted operation (`emit_cursor_remove_op`).
  Read, not built.
- **It works through a generic.**  The step through a bound works today, by the call
  (`step/s08`: `4 3 | 3`, both backends), and a `#` word on a generic parameter is resolved
  per concrete type (`x#fields`, `step/s09`: `3 1`).  A bound's `#` step would take that
  shape; not built.
- **`#take` is free**: no line in the stdlib, the compiler, the tests, the suite, the
  libraries or the consumers writes it.  A program's own `fn take` (one in `loft-libs-world`,
  three in a consumer game) stays its own beside `operator take`, as `fn plus` does beside
  `operator plus` (`step/s03`, C23-R1).
- **Where the silent case can be.**  Every `#next` inside a format string was listed: on a
  `File` (most of them) and on a text loop variable, A refuses it, since neither has a step;
  on a text cursor A compiles it.  That class has the one suite line and the two refusal
  cells above, and no line in a library, a consumer, the stdlib or the self-hosted compiler.

**Recommended then: B′** (withdrawn below, § Against other languages).  The form still carries the operator's own word, which was A's reason,
and no existing use changes its meaning: `#next` keeps both of its meanings, so the 228
uses and the 10 published lines stay.  What moves is the step (446 calls, which move under
every alternative) and the name of an operator that no published library outside this repo
defines.  A in two releases gives the same safety at the price of a release and of the
position word's rename.  A as one change has the silent case.  Not measured: the word
itself.  `take` reads as "take one item", C9's wording, and is the owner's to change.

### Ruled — C23-R9 (owner, 2026-12-09): A, in two releases

*"take A"*.  **The step of a cursor is `c#next`; the position after the item last taken is
`#after`, on a text and on a `File`.**  For the builder: the first release adds `#after` and
refuses `#next` on a text loop variable, a text cursor and a `File` (assignment included),
naming `#after`; the release after gives `c#next` the step, through a generic's bound as
`x#fields` is resolved; `next(c)` and `c.next()` stop reaching `operator next` (C23-R1).  It
changes a documented surface: the 10 lines in `loft-libs-graphics` and `loft-libs-world` move
to `#after` in the first release.

### Against other languages (owner: *"I think next is almost in all cases the active step"*)

Run on this machine (`probes/c23-named-hooks/langs/run.sh`); the rows marked *read* are from
each language's reference, not run.

| language | what `next` is | the position after the last item | a type's own `next` beside the protocol's |
|---|---|---|---|
| Python | the step: `next(it)` takes and answers an item | `f.tell()` | separate: the protocol is `__next__`, and `next(c)` reaches it while `c.next()` reaches the type's own |
| Rust | the step: `it.next()` | `Cursor::position()` | an inherent `fn next` takes `c.next()` over; `for` and `Iterator::next(&mut c)` still reach the trait — loft's `step/s01` today |
| Java | the step: `it.next()` | `ListIterator.nextIndex()` — "the index of the element a subsequent `next()` would return", exactly loft's text `#next` | — |
| JavaScript | the step: `it.next()` answers `{value, done}` | — | separate: the protocol lives on the object `[Symbol.iterator]()` answers |
| Go | the step: the `next` function `iter.Pull` hands out | `Seek(0, io.SeekCurrent)` | — |
| Ruby | the step: `e.next`, beside `e.peek` | `pos` | — |
| PHP | the step, answering nothing: `next()` moves, `current()` reads | `ftell` | — |
| C++ | **not a step**: `std::next(it)` answers a copy one further on and leaves `it`; the step is `++it` | `tellg` | — |
| Perl | — (`each`, `<$fh>`) | `tell` | — |
| Kotlin, Swift, Scala (*read*) | the step: `next()` | — | — |
| C#, Dart (*read*) | the step is `MoveNext()` / `moveNext()`, the item `Current` | `Position` | — |
| Lua (*read*) | **not a cursor step**: `next(t, k)` answers the key after `k` and changes nothing | — | — |

**The owner's premise holds.**  In every language run here but C++, `next` is the active
step (PHP's answers nothing, the rest answer the item), and C# and Dart name it in a compound.
**No language uses a bare `next` for a position.**  The position is `tell`, `position` or
`pos`; Java names the text cursor's meaning `nextIndex`.  So loft's `#next` as a position is
the outlier, and B′ (`operator take`, `c#take`) would put loft against all of them on the step.
Python is the model for the namespace: the definition (`__next__`) is not a name a program
calls, and the form (`next(it)`) reaches it whatever the type's own methods are — what
`operator next` and a `#` form do.

**Recommendation revised, and ruled (C23-R9): A, in two releases.**  The step is `c#next`, as `next` is
everywhere.  The position word becomes `#after`, which pairs with `#index`
(`t[c#index..c#after]`).  The first release adds `#after` and refuses `#next` on a text and a
`File`, naming `#after`, so the one silent case (a text cursor's offset in a format string)
is refused instead; the release after gives `c#next` the step.  B′ is withdrawn.

## `#index` on a `File` — ruled C23-R11, `#offset`

C23-R9 moves a File's position from `#next` to `#after`.  A File has more `#` words —
`#format` (read and written), `#read(n) as T`, `#index`, `#size`, `#exists` — and one of them
is also a loop word: `#index`.  On a File it is where the last read started (STDLIB.md); in a
loop body `x#index` is *"the position x was read at"* (`(I-Index)`).  No formal rule defines a
File's words; under the services ruling E their edge is held by the base's rules, `(I-Index)`
among them.

Measured on `main` at `3a1ff6f65`, both backends
([`probes/hash-words/`](probes/hash-words/)):

- A File read inside a loop over something else answers the File's words (`h03`:
  `513@0/2 7@2/4`).  The collision the crawler's `region_io.loft` works around — *"Loft's
  parser treats `<expr>#<id>` inside a loop body as a loop attribute … which collides with
  … `f#read(n)`"*, so each read sits in its own helper — no longer reproduces (`h02`); the
  helpers can go, for that project's agent to decide.
- **When the loop variable IS a File, `f#index` answers the File's offset** (`h04`: two files,
  one read each, `11:0 22:0`).  `(I-Index)` gives the loop's position, `11:0 22:1`, and that
  position cannot be reached at all.  Both answers are integers, so nothing says which was
  meant.
- Uses of a File's `#index`: none in working code (the self-hosted compiler, `lib/`, the
  consumers, the published libraries); 31 in `tests/`, 2 in the suite, 1 in `default/`'s
  docs.  The other words: `#read` 8 in the repo's sources and 38 in three consumer and
  library files, `#format =` 3 and 5; the method twins `seek` and `position` 2 and 0.

| | `f#index`, `f` a File loop variable | `f#index`, `f` a File elsewhere | Measured |
|---|---|---|---|
| **K** the type's word wins (today) | the File's offset; the loop's position unreachable | the File's offset | `h04`; `(I-Index)` takes an exception for one stdlib type |
| **L** the loop word wins | the loop's position; the File's offset unreachable there | the File's offset | one spelling, two meanings by where it stands — what C23-R9 removed for `#next` |
| **R** a File gets a word no loop has, as `#next` became `#after` | the loop's position | the File's offset, under its own word | `(I-Index)` holds unamended; 34 test and doc uses move; no working code |
| **M** a File's offsets as methods; `#` keeps only the language's words and the capability tokens | the loop's position | `f.last_read_at()`, beside `position()` | as R for `#index`; consistent only if `#format`, `#read`, `#size` follow — 313 + 187 + 80 uses in tests and the suite, 38 in consumers |

**Ruled — C23-R11 (owner, 2026-12-09): R, the File's word is `#offset`** (`f#offset`, where the
last read started; no `#` word of that name existed).  It is C23-R9's rule applied to the last shared word: the loop words are
the language's, and a stdlib type's words are ones no loop defines, so a `#` word has one
meaning on every value.  M is the larger question — whether a File's I/O belongs under `#` at
all — and nothing measured needs it answered: `#read`, `#format` and `#size` collide with no
loop word.

Measured: `h01`–`h04` on both backends, the use counts.  Assumed: the count of a File's
`#index` finds the variables bound by `file(…)` in a file that reads with `#read` or sets
`#format`; one bound another way is missed.

## The goal — C23-R2 (owner, 2026-12-09)

*"I want an as clean namespace as possible (main is the sole leftover) because the use
influence on it is already complex enough."*

**In the names a program gives its functions, `main` is the only one the language gives a
meaning.**  Held against the build, what else carries one today:

| a function named | the language's meaning | today | under the goal |
|---|---|---|---|
| `OpDrop`, `OpCopy`, `lit`, `hole_<kind>` | a hook the compiler calls | answers | an `operator` definition (C23-R1) |
| `next`, beside `operator next` | a call of it steps the cursor | answers | the step leaves the call; a `#` word (above) |
| `parallel_…` | taken for a parallel builtin at five places in the compiler and the C backend | **a wrong answer** — below | the builtins leave the namespace ([§ helpers](#the-stdlibs-compiler-only-helpers--why-parallel_-is-special)) |
| `len` as a method, `len` / `size` | taken for a collection's length (the trusted-index rule, a lint, the `#width 32` check) | no wrong answer found in three cells | the same |
| `__lambda_…` | taken for a lambda the compiler made | parse errors (`names/n04`) | what the compiler makes is not in the program's table (C23-R4) |
| `Op…` | an operator group of the stdlib's table | answers (`reach/r01`) | private to the stdlib, as every `Op…` function is (C23-R4) |
| `test_…` | `loft test` runs it | answers | **not settled by the sentence** — it is a second name with a meaning, given by a tool and not by the compiler |
| `main` | where the run starts | answers | the leftover |

`assert`, `panic`, `sizeof` and `debug_assert` are keywords and never enter this namespace.
The stdlib's own functions (`len`, `println`) are ordinary definitions of `std`; what a `use`
does to them is the complexity the sentence names, and is not counted here.

**A program's function named `parallel_…` has an argument rewritten.**  Inside a generic that
holds a parallel loop, the compiler renumbers the loop's worker in every call of a function
whose name starts with `parallel_` — the builtins' prefix — by replacing the integer argument
equal to the worker's definition number.  A program's own `fn parallel_mine(w: integer)` is
such a function: `parallel_mine(909)` answers `915` on both backends, and the same program
with the function named `pick_mine` answers `909` (`names/n06`, `n07`).  Nothing is said.
The value is the worker's definition number on this build, so the cell's `909` moves when
the stdlib gains a definition; a sweep of 0 to 5,999 found exactly that one value.

## `test_…` — ruled C23-R10 (the alternatives run 2026-12-09, `main` at `3a1ff6f65`)

**Ruled — C23-R10 (owner, 2026-12-09): M, a test is marked `#test` on its definition.**
*"take M"*.  For the builder: a program may write `#test` on the line before a
zero-parameter function; `loft --tests` and the C backend's run of a program without `main`
pick the marked functions; a name starting `test_` means nothing.  One release in which an
unmarked zero-parameter `test_*` is still run and says so; then the ~8,800 tests carry the
mark (names, selectors and keys unchanged).  C23-D1 is fixed with it: both backends run the
same functions.  `tests/t02` and `t04` then run their helpers as helpers.

**What the name does today.**  Two places give `test_` a meaning: `loft --tests`
(`src/test_runner.rs:1810`: once a file defines a `test_*`, only those run) and the C backend
(`src/c/mod.rs:6117`: a program without `main` is compiled to run its `test_*`).  Cells in
`probes/c23-named-hooks/tests/`, interpreter and `--native`:

| program | interpreter | `--native` | `--tests` |
|---|---|---|---|
| no `main`; `test_one` and a helper `setup` (`t01`) | both run | `test_one` only | `test_one` |
| `main` and a helper `test_mode` (`t02`) | `main` | `main` | `test_mode`, run as a test |
| no `main`, no `test_` (`t03`) | every zero-parameter function | the same | the same |
| no `main`; a helper `test_data` that `check` calls (`t04`) | `test_data`, `test_data`, `check` | `test_data` only | `test_data` |

**C23-D1, a defect whatever is ruled: a program without `main` runs different functions on
the two backends** (`t01`, `t04`).  The C backend narrows to `test_*`; the interpreter's plain
run does not.  @C170 asks one answer.

**How much uses it**: about 8,800 `test_` functions — the suite 4,817, `tests/` 1,460, the
self-hosted compiler 118, this repo's libraries 34, the published libraries 1,367
(`core` 206, `game` 93, `graphics` 666, `world` 402), and two consumer applications 1,051.
Test names are also keys: `file.loft::test_x` selectors, two self-hosted baselines, three Rust
test files.

**How other languages mark a test** (run here: Rust, Go, Python, Node):

| | the mark | a helper whose name looks like a test |
|---|---|---|
| Rust | `#[test]` on the function | `fn test_helper` is not a test |
| Go | the name `TestXxx` **and** a `*testing.T` parameter **and** a `_test.go` file | `TestHelperData()` is not run |
| Python `unittest` | the prefix `test` on a method of a `TestCase` | a module function `test_helper` is not run |
| Node | a call, `test("adds", fn)` | `testHelper` is not a test |
| Java, C#, Kotlin (*read*) | an annotation (`@Test`, `[Test]`) | not a test |
| Zig, D, Elixir (*read*) | a form: `test "name" { … }`, `unittest { … }`, `test "name" do` | — |

No language here takes a bare name prefix alone: Go adds a signature and a file, Python a
class.

**The alternatives:**

| | K — keep the prefix, for the test tool only | M — a mark on the definition: `#test` | F — a form: `test "label" { … }` |
|---|---|---|---|
| a function's name | `test_` keeps a meaning (against C23-R2) | ordinary | ordinary; a test has no name in the namespace |
| a helper named `test_data` (`t02`, `t04`) | still run as a test | a helper | a helper |
| new grammar | none | a definition mark in a program; today a file-scope `#word` in a program is a file directive (`#test` is refused as one), the stdlib's `#pure`/`#impure` are not open to programs | a declaration keyword, only at file scope before a string: `test` is an identifier 80 times, among them `assert(test: boolean, …)` |
| existing tests | unchanged | one line before each of the ~8,800; the names, selectors and keys stay | each rewritten; selectors and keys move from a name to a label |
| C23-D1 | fixed either way | fixed either way | fixed either way |

**Recommended, and ruled (C23-R10): M, `#test`.**  The name stops meaning anything, which is what C23-R2 asks, and
a test keeps its name, so the selectors, the baselines and the reports stay.  It is the form
Rust, Java, C# and Kotlin use.  The change to existing code is mechanical and can be given a
release with a warning: a zero-parameter `test_*` without the mark is still run, and says so.
F leaves no name at all, but it moves every test's identity.  K keeps a second name with a
meaning, and the cases where a helper is run because of its spelling (`t02`, `t04`).
Not measured: how the self-hosted front end parses a definition mark.

## The stdlib's compiler-only helpers — why `parallel_…` is special

The owner (2026-12-09): *"why is the parallel_ fn something special today? Where is it in
use? Can we push those uses out of the namespace too?"*

**Why.**  `par(...)` is not executed as written: the compiler rewrites it into calls of 20
functions the stdlib declares for that purpose (`parallel_for`, `parallel_fold`,
`parallel_discard`, and a `parallel_queue…` / `parallel_buf_get…` / `parallel_buf_drop…`
set per kind of result).  Five places in the compiler and the C backend then find those
calls again by the prefix of their name, and a program's function can carry that prefix
(`names/n06`).  The self-hosted compiler is such a program: it declares
`parallel_worker_arg`, `parallel_expr` and `parallel_block` of its own.

**Where.**  No program calls them: none in a library, a consumer application, `tests/` or the
self-hosted compiler, and one suite cell names `parallel_for` to show the name is reserved.
The compiler names them on 191 lines of 27 Rust files.  The stdlib's comment says "not
callable from user code"; the build disagrees, in both directions:

| cell | a program writes | today, both backends |
|---|---|---|
| `helpers/p01` | `x = parallel_buf_get(0)` | compiles; `x` is null |
| `helpers/p02` | `fn parallel_for(a: integer)` | refused: "a standard-library function, and its name is reserved" |

**They are 20 of 52.**  The stdlib declares 52 free functions that are not `pub`, each
described where it stands as the compiler's ("Compiler-generated; loft source never names
it", "not written directly from loft source").  All 52 names are reserved against a
program's definition, and the ones probed are callable: a store guard
(`protect_store_frees`, `helpers/p03`), a rewrite's helper (`vector_sum_int`, `p04`, `p05`),
a cursor constructor (`__cursor_text`, `p06`).  Nine of the 52 already carry the prefix the
compiler uses for its own names (`__cursor_…`, `__ledger`, `__log_on`); the prefix does not
close them today.

**Pushing them out — by C23-R4, without a rename.**  The owner ruled out a prefix kept for
the language: *"__ is nothing special.. we keep everything we define OUT of the namespace."*
All 52 are already declared without `pub`.  What puts them in a program's namespace is that
the stdlib is the one library whose private definitions a program can reach, and
[c23-internal-names.md § The mechanisms](c23-internal-names.md#the-mechanisms--the-first-ruled-c23-r6-the-second-recommended)
holds the mechanism that ends it: a program sees the stdlib's `pub` items, and the compiler
asks the stdlib's own table for what it lowers to.  A program's `parallel_for`,
`vector_sum_int` and `get_store_lock` are then its own names, and `names/n06` answers right
because the function it names is not the stdlib's.

## Recommendation — item 1 ruled by C23-R1, item 2 replaced by C23-R4, item 3 not ruled

**1. What the compiler calls on its own is written `operator`, never `fn`.**
`operator drop(self: T)`, `operator copy(self: T)`, `operator lit(self: T, s: text)` and
`operator hole_<kind>(self: T, v: τ)`.  The keyword already means "the language reaches this
through a form, not by its name" (@C176), and each of the three has a form: the owner's
death, the copy, the chunk of a format string.  What follows from the rule that exists, with
nothing new designed:

- A reader who has not read the stdlib sees that the definition is not an ordinary method.
- The definition is registered behind a `#` key and is refused when called by name.  Both
  rows of the table above become compile-time refusals, the element shape included, and
  `(H-DropOnce)` keeps only its second cause, a fault of the compiler.
- `drop`, `copy` and `lit` stay free as ordinary method names beside the definition.
- A plain `fn OpDrop` gets what a plain `fn to_text` gets today: a message naming what to
  write.  The mechanism is the one `retired-operator-function` uses.

What it changes for existing code, counted on this machine: `fn OpDrop` is in 1 published
library (`loft-libs-graphics`), 135 suite cells and 15 files under `tests/`; `fn OpCopy` in 7
suite cells; `fn lit` in 9 suite cells and one fixture.  No consumer application defines a
hook.  One (`tile-world-game`) has an ordinary `fn lit(sh: const Shades, …)` of its own for
lighting and an ordinary `next` of its own (`marbles::next`), neither a hook nor a step:
the two names the language also gives a meaning are names a consumer picked.  No suite cell or fixture calls `lit` or a `hole_` method by name; one suite cell
(`H-DropOnce/a-value-released-twice-ends-the-run`) calls `OpDrop` by name on purpose and
would turn into a refusal cell.  It is a change of a documented surface, so it is recorded as
one, and the old spelling needs a window in which it is told and still works.

**2. Withdrawn — ruled out by C23-R4.**  It read: an identifier starting with `__`, and a
function name or call starting with `Op` and a capital, are the standard library's.  The
owner: no spelling is special; what the language defines stays out of the namespace, so a
program defines any name freely.  What takes its place is in
[c23-internal-names.md](c23-internal-names.md#the-mechanisms--the-first-ruled-c23-r6-the-second-recommended).

**3. One census keeps the class at zero.**  The compiler finds the three hooks by a string
(`ends_with("_OpDrop")`, `ends_with("_OpCopy")`, `"lit"`, `"hole_"`), and the builtins by a
prefix a program's function can carry (`starts_with("n_parallel_")`, `ends_with("_len")`).  A guard that lists
every place the compiler looks a program's definition up by a fixed name, and only shrinks,
makes the next such hook a visible decision.

Measured: every row of both tables, on both backends; the counts of existing use; that an
`operator` definition is refused by name and the hook is not.  Assumed, not built: that
`operator` can carry a definition that answers nothing and takes `self` alone (every
operator today answers a value), and that no library outside this machine calls a hook by
name.

## Not probed

`OpCopy` called by name; the hooks inside a generic or a library seen from a caller; what
`--ship` does with `hook/h04` (the rule's text says the check is absent there); the 18
callable group names beyond one call each; `__` names as a parameter, a field or a type of a
program's own (three cells answered right: a parameter, a field, a field named `__closure`).
