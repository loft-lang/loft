<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 249 — One `.loft` file compiles on its own

## Status

**[The strict rules](../253-cycle-member-alone/strict-rules.md) of @PLN253 bind this plan, and its § The order of the work is the
one order for the plans 249, 250, 251 and 253.**  Files that `use` each other are not accepted any more once the
compiler's own are untangled (S11), so the group job of B7 goes then.  The whole build as a silent way out goes too (S9).

Active — a program builds and links per file (`LOFT_PER_FILE=1`,
[SPLIT_BUILD.md](../../SPLIT_BUILD.md) § The per-file build).  Built: the split build's
quick path up to A7, and Part B through B10d — a file's identity and its header (B1, B2), a
used file placed from its header (B4) with the body facts its callers read (B5), generics,
defaults and constants (B6), use-cycles placed as one group (B7), one file's front end and C
(B8), the link unit (B9), units that root what another file can call (B10a), names by key
(B10b), checked copies (B10c) and the driver (B10d).  On a three-file program a library body
edit runs one front end and one compile, a body edit of the program's file one compile, each
answer as the one-unit build (`tests/per_file_build.rs`).

Open, in order:

1. **The lil gate.**  Every lil file built alone equals its cut of the whole build
   (`probes/unit_alone.py` over `selfhost/bench/lil_elab.loft`, `LOFT_WALK_ORDER=mention`):
   196 of 196 (2026-12-21).  The classes cured are in [design.md](design.md) § B10.
2. **The gate** over the suite and `lil_check`.  The language suite passes on the C backend
   built per file, 2467 of 2467.  lil's tools built per file answer the `lil_check` corpus as
   the whole-built ones: 3144 of 3207 pass, 63 known, none unexpected (2026-12-21; the one
   unexpected before, `audience_crystal/tests/03-crystal-incr.loft`, was lil's call
   conversion converting the hidden work buffers past a callee's arity).  Built again after
   edits, the per-file build met nine defects, each fixed with a guard in
   `tests/per_file_build.rs`: a group job whose second pass read no member again, a
   function's work and transient twins and its body's helpers (`parallel` arms, `par`
   workers, cold exits) written to the shared unit, a vector only a body holds with no wrapper
   in the link unit, a library with no function body taken for unbuilt; a body that travels
   in its header (a `&text` parameter) naming the vector wrappers and the generic instances
   its parse made, which no placing program had, so the file and every file using it were
   parsed whole; a body vector of a type the header makes left with its mark; the closure
   release a placed unit calls dropped from the link unit; and a job storing a placed file's
   unit over the file's own.  An edit of one body of `el_drop` (outside the cycles) builds in
   51 s where the whole build of `lil_elab` takes 874 s: its front end 10.7 s, the program's
   37.6 s, its C compile 1.6 s, 195 headers and 198 units reused; its unit is the whole
   build's cut byte for byte (2026-12-21).  The Rust test suite built per file met more,
   each fixed with a guard (2026-12-21): a placed generic struct's field default naming its
   template by the header's number (with loft#2948, a fill function reading the template's
   default unbound); an open instance given a fill; the reflection table's scratch stores
   left alive; a lazy driver handing a placed callee's work buffer on; a refused build that
   did not fall back to the whole interpreted run; a `#c` binding clash reported from the
   whole text, not the refused unit; a placed associated type that lost its bound's methods;
   a placed dependency's auto-used names left unimported; a library function the C refuses
   (a native with only a Rust part) refusing programs that never reach it, and, placed,
   reached without the refusal (the `c_refuses` fact); and a package's component — its
   install, its build and its place — missing from the header's key, its natives
   unregistered in the library's process, `loft_ffi_sym` missing from the program's runtime.
   Built a second and a third time over the native script and library suites (2026-12-22),
   the per-file build met eight more, each fixed with a guard: a test file's libraries'
   units missing on a later run (a job kept a header it stored no unit for); a placed generic
   calling a generic at its own bound type variables (the bound's method stubs were never
   made for a placed holder); a test's unit laid out without the halt-release frame fields
   its program's units have; a package's `#c` bindings and in-binary natives undefined in a
   unit (a declaration-only function is a copy in every unit that calls it); a placed
   function's keyed locals (`hash`, `index`, `sorted`, `spatial`) with no database type in
   the program (the header's `@keyed` lines); a test file's first build writing no headers,
   with a file that names its importer's type (`@FR-F-Surface`) left out of `@reaches`; and
   runs of one program at the same time removing each other's state; and a library placed
   from its header missing from the sources a native run is keyed by, so an edit of it was
   served the old binary (per file, the program's sources are now recorded and keyed;
   the whole-program cache stays off).  The native script, directory and library suites pass
   three times over from a cold state, and the full test run has no red of its own.  A body
   edit inside lil's elaborator cycle (2026-12-22) met five more, each fixed with a guard: a
   package file's header never kept by its job (written `pk.h.hdr`, kept as `pk::h`), so every
   later build ran the file's users again and each of their jobs parsed the file whole; and
   an `@api` that moved on a body-only edit — a scalar parameter given `vector_writes`, the
   stored pairs in the order the walk found them, a `par_write` answer's witness chain, and a
   constant's temporaries numbered after the constants parsed before it.  The full test run
   after them met one more: a placed file read again between the passes found the stubs its
   placement had made by key, and a type variable's vector wrapper shares its key with every
   other generic's (`PlacedFile::made`).
3. **The production tier** (`--production`, `-O3`, named frames).  The default switch is
   made: per file is the default of the semantics build and of
   `selfhost/bench/scratch.py::cached_tool`, `LOFT_PER_FILE=0` the way to turn it off.
4. **An edit inside a `use` cycle.**  A cycle is one job, so an edit of one body of
   `el_ex_for` reruns the front end of lil's 74-file elaborator cycle: 470 s, where the whole
   build of `lil_elab` takes 504 s — the group job 430 s, and no file outside the cycle (the
   `@api` holds nothing a body-only edit moves; 2026-12-22).  The whole build was 865 s and
   its headers 387 s; they are 168 s (`LOFT_BUILD_TIMES`' `headers` line).  Walks no longer
   clone bodies or re-walk them per parameter, place, root, call or name (e6672f928d,
   500a35aa9b, 37d52d6530, 4eda9e6012; every header and unit byte-identical).  What is left
   in the job: `dead_at` — about 40 000 seeded view walks over 72 000 places, 46 s before the
   scope pass (`snapshot_parse_facts`) and 81 s in the headers — the parameter walks inside
   call cycles, and the C emission.  @PLN250's sweep makes a member
   buildable alone (its § With @PLN249: B7 subsumed); the driver builds the edited member
   alone against the other members' headers, and the whole group only when its `@api` moves.
   `unit_alone.py --lone` builds each member of lil's cycle alone, as the driver does, and
   holds it against its cut: of the 69 members that may be built alone, 49 equal their cut
   and 20 differ; the cycle's other members are in a cycle of calls across files and are
   built with their group, as the design says.  Each class cured has a case in
   `tests/per_file_build.rs` (`a_member_and_its_partner_naming_each_other_are_built_alone`,
   `a_group_job_reads_each_file_under_one_name`).  `LOFT_TRACE_HEADERS` prints what each
   `@api` stamp is made of, so a stamp that moves names its fact; `LOFT_TRACE_WORK_BUFFER`,
   `LOFT_TRACE_RETOWN` and `LOFT_VAR_TABLE` show a differing function's decisions in both
   builds.  The design, its rule (a member none of whose functions is in a cross-file call
   cycle) and its steps: [design.md § B18](design.md).
   A member in a cross-file call cycle built alone, its peers placed, is
   [@PLN253](../253-cycle-member-alone/README.md).
5. **The header image** — mapped, a sidecar in the image, decoded lazily.
6. **B14** (loft#2903): done — an interpreted run builds no library unit before it starts, the
   store guard leaves a unit's key alone, and a unit build names its phase.  It stands on
   nothing above and keeps `loft-libs-world`'s `hex_ground` guide inside its CI bound.
7. **A6** (the type table in one unit), **A8** (the hot runtime compiled once), a `sqlite:`
   plan's static table (it holds type numbers), **B12** (a library rebuilt per file), **B13**
   (the costliest files; lil's first per-file test is byte-identical) and **B11** (the
   loft-in-loft twin: lil's unit and header byte-identical to Rust's, the twins it owes, the
   crossing pass).
8. The Documentation lines below, then the close.

[probe.md](probe.md) holds what a build cost before; the scripts are in [probes/](probes/).

**Where it applies (owner, 2026-12-15).**  Every build but the closed ones, once the per-file
build passes its gate (every lil file built alone equals its cut, the linked program answers as
the one-unit build over the suite and `lil_check`, one edited body costs one front end and one C
compile):

| build | per file | C | a fault |
|---|---|---|---|
| semantics (`--native`) | yes | `-O1`, named frames | stops |
| production (`--native --production`) | no (measured: see below) | `-O3`, named frames | logged, the run goes on |
| performance lanes | no | `-O3` | stops |
| shipped (`--ship`) | no | `-O3`, lean | stops |

**The switch (owner, 2026-12-15): it becomes the default once everything works.**  The push
that passes the gate also makes it the default of these two builds, the lil tool builds
(`selfhost/bench/scratch.py::cached_tool`) included, with `LOFT_C_UNITS` and the header
switches left as the way to turn it off.

**Production stays whole (measured 2026-12-21 on 2da78c0762).**  The owner's gate for a
per-file production build was no run-time cost.  Over the 95 routines of `bench/01`–`23`,
built `--native --production` whole and per file, interleaved rounds on one pinned core: the
median routine ran 1.17x slower per file, 70 routines more than 2 % slower, 3 faster.  Pure
arithmetic loops held at 1.00x; loops calling into the runtime or a library lost most (text
search 5.6x, a hash fill 1.4x, `bench/20` 3.4x): each unit is compiled without `-flto`, so
nothing inlines across units.  A per-file build linked with `-flto` is the untested way back.

The production row was new: before it `--production` builds in the semantics tier at `-O1`
(`c_driver::Tier::Check`).  It keeps its frames, so a fault it logs names its call chain, and
gets its own `Tier`, chosen with B10d's driver; its flags are in each unit's cache key.  The
performance lanes stay whole because they measure exactly what `--ship` ships.  A plain native-emit of lil_elab takes 32 minutes and 6.9 GB; one of its files
built alone takes one to two.

Today the unit of compilation is the program.  `LOFT_C_UNITS=1` cuts the C into one unit per
file, but only after the whole program is parsed, typed and written; and each unit's text
changes with types its file never names.  This plan makes the file the unit, as it is for a
`.c` file under gcc, for the development build.

## Goal

A `.loft` file is compiled from its own source and the **headers** of the files it uses — one
small record per file, holding typed declarations and nothing else — into one C unit that
changes only when that source or one of those headers does.

## Effort + design

- **Effort:** H
- **Design:** ~ (the invariant and the phases are set; `Q1`–`Q10` and `Q12` are open, `Q11` and `Q13` are answered)

## The design in one rule

> A file's header is a function of its own source and the headers of the files it uses.
> A file's C unit is a function of the same two things.  Nothing else reaches either.

Everything below is that rule applied to what breaks it today.

**The header is header data, not a cache of the compiled file.**  It holds what a user of the
file needs in order to type a call or a field access and to write the C for it:

| In the header | Not in the header |
|---|---|
| each type: its kind, fields, layout, variants | function bodies |
| each function: parameters, defaults, return type and what the result depends on | variable tables |
| the facts about a function that its callers read (`Q4`) | bytecode, C text |
| the hidden parameters a caller must pass (a result buffer, a work buffer) | positions, but for the declaration's own |
| constants | diagnostics of the file itself |
| a generic's body, since a user instantiates it (`Q5`) | anything that is not `pub`, unless a `pub` item names it |

A file that did not change, and whose headers did not change, is not read at all: its header
and its object are taken as they are.  So no cache of bodies is needed, and none is built.

**The header is a loft store file, read the way the stdlib image is.**  The startup cache
already writes typed declarations to a file and reads them back: the image is a loft `Store`
— the runtime's own heap, written to a file — with the schema of
[`lib/loft_ir/src/ir.loft`](../../../../lib/loft_ir/src/ir.loft) (`Bundle`, `Data`,
`Definition`), written by `src/ir_store.rs`, and read by `src/ir_read.rs`, which maps the file,
decodes it into the compiler's own structures and lets the mapping go.  A reader that skips
bodies exists (`read_data_skeleton`).  The stdlib's 908 definitions, bodies included, load in
6 ms where parsing them takes 140 ([probe.md](probe.md)).  The header reuses that format, the
writer's and reader's per-field code, the temp-file-and-rename write and the build signature;
it adds one record type to the schema, so the loft-in-loft side reads a header with the loader
it has.

**A header whose source is unchanged is loaded; nobody asks for it.**  Unchanged is by
content: the header holds the length and hash of the text it was written from.  A file with the
length and modification time it had when it last matched in this checkout is not read again, so
the test costs one `stat` (1 µs a file, against 10 µs to read and hash it and 105 ms to parse
it — [probe.md](probe.md)).  A header's own time says nothing, since a state is also copied
from another checkout.  Two things keep that test honest:

- the header holds the compiler's signature and its source's length and hash, checked on the
  load: a header another build wrote, or a source swapped for an older file, is made again;
- a file's OWN compile is current when its object is newer than its source AND holds the
  content stamp of every header it read.  The stamp, not the header's time, is what a user
  compares: a header written again with the same bytes gets a new time, so it loads, and the
  same stamp, so no user of it is compiled again.  Without that, every body edit would reach
  every user, which is the cascade this plan removes.

**Making a header again is the cheap part of compiling its file, and is cut smaller still.**
In order of what is spent:

1. **Nothing** — the header is newer.
2. **A declaration scan** — the file's declarations alone, bodies stepped over.  It needs no
   other file: what a signature names in another file is written as a key and resolved by
   whoever loads the header.  So every stale header of a program can be made at once, in
   parallel, before any file is compiled, and two files that use each other need no order
   (`Q3`).  The declarations of a 282-line file cost 5 ms where the file costs 105; the
   parser's first pass walks bodies today, so the scan is new code (`Q9`).
3. **The facts that come from bodies** (`Q4`) — written into the header when its file is
   compiled, which happens anyway when its source changed.  A user needs them to write its C,
   not to be typed, so only this step follows the order of use.
4. **A header whose bytes did not change** is the usual result of an edit — a body, a comment
   — and ends the work: no user is touched.

An ordinary run of the whole program (the interpreter, `--check`, a test run) holds everything
a header needs, so it writes the stale ones as it goes; a per-file build then mostly finds
them made.

**What the image cannot do today, and the header must: be loaded into another program.**
Every number in the image is the program's own — a definition's number, a type's number, a
source's — and depends on what was parsed before it.  That is why only whole-prefix images are
cached (`@C70`).  The header keeps numbers inside itself **local**, and names everything
outside itself by **key**:

- its own definitions and types are numbered from zero;
- what it names in another file is an entry in its table of outside names, each a key
  (`src/lib_ids.rs`: a type's key, a function's source label and name — what a hosted unit
  already links by);
- the reader has ONE mapping function for a definition number and one for a type number, and
  every field that holds a number is read through it.

`@C70` asks for exactly this before it is reopened: the cost measured, and a relocation
prototyped without the brittleness of a global index.  `P3` is that prototype and its guard is
exact: the image of the program typed through headers is the image of the program parsed
whole, byte for byte.

**The C unit names nothing that is numbered by the program.**  Two things do today
([probe.md § Which units an edit reaches](probe.md#which-units-an-edit-reaches)): the
program's type table, which every unit that makes a record carries whole, and a type's number,
which a unit writes as a literal.  The table moves to the one unit that owns it — a file's
unit only ever handed it on to the runtime, which holds it already; built by hand and run in
`P0`.  A type's number becomes a name the link resolves (`Q2`).

**What no file owns is written at the link.**  The dispatchers, the drop cascades, the type
table and `main` are over the whole program.  They are the shared unit today; they become the
link step's unit, written from the headers alone.

**The development build only.**  `--ship`, a hosted unit, a page and a wasm module build one
unit from the whole program, as now: they are closed programs and their rewrites need it.
The per-file build stands on the semantics tier being an open program (`Data::open_world`,
[NATIVE.md § Optimisation tiers](../../NATIVE.md)), where no rewrite changes a signature.

## Composition matrix

The cells are the kinds of declaration a file can export, each used from another file, each
with a program where the header's content decides the user's C:

| Declaration | The cell's question |
|---|---|
| a struct, a field added | the user's unit changes if and only if it reads the layout |
| a plain enum, an enum with fields, a variant added | a `match` in the user stays exhaustive or reports |
| a function with a default parameter | the default is evaluated in the caller |
| a function returning text, a vector, a record | the caller passes the hidden buffer |
| a function returning a view of a parameter | the caller keeps the parameter alive |
| a function that writes through a parameter | the caller's copy elision is the whole-program one |
| a method, an operator | resolved by the receiver's type from the header |
| a generic function | instantiated in the user's unit from the header |
| a constant | the user's C holds the value, and changes with it |
| an interface and a type that satisfies it | checked in the user from headers alone |
| a file that uses a file that uses a third | the third's header is read only if the second's names it |
| two files that use each other | `Q3` |

Each is green when the user's unit, compiled from headers, equals the unit cut from the
whole-program build, on the interpreter's image and in the C.

## Sub-arcs

| Item | What | Verify | Status |
|---|---|---|---|
| **P0** — the probe | what a build costs, which units an edit reaches, a unit built without the table | [probe.md](probe.md); `probes/table_once.py` answers 3553 | Done |
| **P1** — the type table in one unit | a file's unit hands the runtime its own pointer to the table and holds no table | `a_split_build_compiles_only_the_units_a_change_reaches` gains "a field added to a struct compiles the unit that owns the table and the units that read the struct" — 9 units today, 2 after; the suite under `LOFT_C_UNITS=1` | Open (design.md A6) |
| **P2** — a type by name in a unit | a unit names a type by a name the link resolves (`Q2`) | the same guard, "a struct added to the first file compiles the units that name it" — 9 today; `probes/splitdiff.py --no-table` reads 0 changed lines for the others | Built in a split build (A7); open: a static table's initialiser |
| **P3a** — a header written and read, types and plain functions | the record type, local numbers, the table of outside names, the one mapping function, the freshness test; a used file is taken from its header at the `use` (`data.use_exists`, `parser/mod.rs`) | `--emit-image` of the probe program typed through headers equals the image parsed whole; with one number field read unmapped the images differ (the falsifying run); a source made newer than its header is parsed, one made older is not opened (`LOFT_TIMING` counts the parses) | Built (B1, B2, B4) |
| **P3b** — the facts a caller reads | each fact of `Q4` in the header | one cell per fact from the matrix: the user's definitions equal the whole-program ones, and differ when the fact is left out of the header | Built (B5) |
| **P3c** — generics, defaults, constants | the bodies a user must hold | the generic, default and constant cells | Built (B6) |
| **P3d** — files that use each other | `Q3`'s answer built | the cyclic cell; the count of cycles in loft's own tree | Built (B7): a cycle is placed as one group |
| **P4** — a file's unit from its source and headers | the front end runs on one file; its rewrites and its C see that file's bodies only | for every file of the probe program and of the self-hosted compiler: the unit equals the one cut from the whole build (`splitdiff.py`: 0 lines) | Built (B8); the lil gate is open: 65 of 126 files differ |
| **P5** — the link step | the shared unit written from headers alone | the linked program's output equals the one-unit build's over the suite's multi-file programs | Built (B9) |
| **P6** — the driver, and the default | one file in, one object and one header out; a program build walks its files and compiles those whose source or headers moved (`Q6`) | a compiler wrapper counts: one body edited → one front-end run and one C compile; a field added → the file and its readers; nothing edited → none | Driver built (B10a–d); the default is open |
| **P7** — the crossing pass | the command crossed with packages, dependencies, `loft test`, the lints, the caches, a moved tree | [probes/](probes/) | Open (B11) |
| **P8** — an interpreted run starts at once (loft#2903) | a run builds no library unit before it starts; it adopts a fresh one or interprets; the store guard does not key a unit apart; a unit build names its phase | design.md B14: a cold `--interpret` run writes no `native-auto/` and answers as `--native`; the `hex_ground` guide cold | Done (B14) |

## Phase ordering

1. **P1, then P2.**  They need no header and pay at once: with both, a type edit under
   `LOFT_C_UNITS=1` stops recompiling every unit.  P1 is small — the units were built and run
   that way by hand.
2. **P3a.**  The relocation is the one part `@C70` calls brittle, so it is proven before
   anything stands on it, on the simplest declarations.
3. **P3b–P3d**, one kind of declaration at a time, each with its own cell.
4. **P4**, which is where the front end first runs on less than a program.
5. **P5, P6**, then the default; **P7** last.

P3 may ship before P4 as a faster front end only if `Q7` says a program build may read
headers while it still parses every body.  The measured cost says it would not pay — the
bodies are 95 % of a used file — so the plan does not count on it.

## Open design questions

1. **`Q1` — where a header lives.**  The freshness test needs one header for one source at a
   place both name: beside the source (`<file>.loft` → a sibling), or under the program's
   `.loft/cache/` by the source's path.  Beside the source is found by any program that uses
   the file, from any directory; it also puts a built file in the source tree, to be ignored
   by git and by packaging.  A library installed read-only needs the cache place either way.
2. **`Q2` — how a unit names a type.**  A constant the owning unit defines and others read
   (`extern const`), or a number fixed by the type's key.  The first costs a load where there
   was a literal, in the development build only.  Probe both on the probe program.
3. **`Q3` — two files that use each other.**  Today a type crosses by adoption of a
   forward-reference stub ([PACKAGES.md](../../PACKAGES.md)), which the docs say not to build
   on.  Either the group compiles as one file with one header, or the per-file build refuses
   it.  Count the cycles in loft's own tree and the libraries first.
4. **`Q4` — the facts a caller reads, in full.**  Known: the return type's dependencies,
   result-not-null, result-is-a-reference and its two kinds, the alias fact, purity,
   null-safety, the hidden buffer parameters, which parameters a function writes through
   (a fixpoint over the call graph today, `parser/closures.rs`), and the class of the result's
   ownership (`use_analysis.rs`).  Some are stored in the image, some are derived from the
   callee's body when asked.  Each becomes a field, written once when its file is compiled.
   The list is closed by `P3b`'s cells, not by reading.
5. **`Q5` — a generic's body.**  Instantiation clones the stored body today.  The header
   holds it, as a C++ header holds a template; the alternative, the source span parsed again
   at the first instantiation, keeps the header free of bodies and costs a second parser entry.
6. **`Q6` — the command.**  What a user types to compile one file, and whether the program
   build under the development tier becomes the walk over files by default or stays behind
   `LOFT_C_UNITS`.
7. **`Q7` — is a header of use to the whole-program build.**  See § Phase ordering.
8. **`Q8` — the hot runtime in every unit.**  About 0.2 s of each unit's compile; a
   precompiled header is the C answer.  Measure before deciding.
9. **`Q9` — the declaration scan.**  A parser entry that reads a file's declarations and
   steps over its bodies, or the first pass run with bodies skipped.  And which of `Q4`'s
   facts can become declared, or be derived from the signature, so that fewer wait for step 3.
10. **`Q10` — a definition's identifier.**  Its identity is its key TEXT: the file — its
    package and its path inside the package, never an absolute path — its parent where it
    has one, and its name ([probe.md](probe.md#does-a-definition-have-a-name-that-no-other-file-moves)).
    A name therefore need not be unique outside its file.  A 64-bit hash of the key is
    carried beside it as the fast way to FIND it, the way a hash table uses one: a lookup
    that hits compares the text, so two keys with one hash cost a second compare and can
    never be taken for each other.  That is what makes 64 bits enough — nothing rests on the
    hash being unique.  Where a fixed-width number must stand alone (none is known yet: a C
    symbol is text, a header's own records hold local numbers), the same compare at the load
    turns a shared hash into a refusal that names both keys.
    A second hash, of the declaration as the header holds it with other definitions written
    as their keys, is the definition's SHAPE.  A user records the shape of each definition it
    names, so a function added to a file reaches no user that does not call it — finer than a
    stamp over the whole header.  One hash for both would give a definition a new identity at
    every edit.
    Inside the compiler a definition keeps its dense number: the key is looked up once for
    each outside name a header holds.

11. **`Q11` — a hidden parameter is a fact of the whole program.**  The work buffers a
    function takes (`__ref_<n>`) differ between two lil stages compiling the same file
    ([probe.md](probe.md#a-header-read-by-another-stage)).  The cause is one rule: a result
    buffer becomes a parameter only when `runs_again` (`src/parser/result_buffer.rs`) finds a
    call of the function inside a loop, anywhere in the program (`LOFT_TRACE_WORK_BUFFER=1`:
    "keeps its mint: no call of this function stands in a loop" in one stage, promoted in the
    other).
    **Answer (built, `Data::per_file`):** a function another file can call (`pub`, or in a
    `#package` file) is taken to run again; a function only its own file can call is decided
    from that file's calls, which are all of its calls, so exactly as today.  The shipped
    build, compiled whole, keeps today's rule.  The rules measured on lil
    ([probe.md](probe.md#which-rule-decides-a-hidden-parameter)):

    | rule | buffers promoted | cost against today |
    |---|---|---|
    | today, the whole program's loops | 214 | a file's signature depends on the files that use it |
    | the file's own loops only | 142, a subset | a mint per call where the loop is in another file: +7 % per call interpreted, +5 % native |
    | always, when the buffer qualifies | 230, a superset | 16 buffers a caller holds until it returns |
    | **the answer** | 230, the same set | as above; a file-private function keeps today's answer |
    | never | 0 | every one minted per call |
    | today's, carried in the header | 214 | a loop added in a using file rebuilds the used file and its users |

    No file of lil takes a function of another file as a value, the other fact a hidden
    parameter reads from outside its file (`address_taken_defs`, `src/parser/work_buffer.rs`).

12. **`Q12` — a whole-program build's buffers depend on the order it reaches files.**  A
    caller parsed before its callee's declaration (pass 1 cannot see the callee's return
    buffer) takes the buffer on pass 2: its own return buffer becomes an argument with a late
    number, and every result buffer numbered before it is declined ("numbered before an
    argument", `admit_result_ref`, `src/parser/result_buffer.rs`).  `lil_middle` reaches
    `scope_handles` before `scope_witness` and `lil_elab` after, so `run_scan_phase` promotes
    one buffer more in `lil_middle`, and `owner_witness_locals` numbers its buffers in
    another order.  A per-file build has one order — a used file's header is read before the
    file that uses it — so this is the whole-program build's loss, not the header's.  Open: whether
    pass 1 should see every callee's return buffer, so that the whole-program build promotes
    as the per-file one does.  The transitive clause no longer depends on the order: it runs
    callees first (design.md § B5, `callee_first_groups`).
13. **`Q13` — an interpreted run builds every library's unit before it starts.**  A plain
    `loft --interpret prog.loft` compiles each library it loads from the package's own tree
    into a C unit and links it (`native_artifact::adopt_for_session`,
    `c::hosted::build_artifact`); on an empty cache that is the whole cost of the run
    (`hex_ground`'s guide: 40 s cold, 1.65 s without the units, about four minutes on CI),
    while the test runner's `--interpret --tests` on the same libraries takes 9–10 s.  B12
    makes a rebuild after an edit cheap; it does not remove the first build.  Answered by
    design.md B14 (loft#2903): the test runner interprets the libraries and builds nothing,
    and an interpreted run does the same unless a fresh unit is in the cache.
14. **`Q14` — a call through a function value pushes the program's widest text buffers.**
    Closed without changing the IR: the C writer names each variable by its rank among the
    ones it writes (`Cx::c_rank`, `var_name`), so the buffers' count no longer reaches a C
    name and `opt_names` equals its cut.  What the question weighed:  A
    text-returning call through a function value cannot know its target, so the IR gives it as
    many hidden `&text` work buffers as the widest function of that signature in the program
    takes (`Data::fnref_text_buffers`, loft#1116), and the interpreter trims the excess at the
    call (`State::fn_call_ref`).  A file built apart sees only the files it uses, so it can mint
    fewer: lil's `opt_names` mints three where the whole program mints four.
    The C call hands none of them, and the C writer writes none (`fnref_only_texts`, the
    `(R-WorkBuffer)` function-value clause's `--native` paragraph): `probes/q14` and every
    function whose buffers come last equal their cut.  What is left is NUMBERING: a local a
    later pass adds after the buffers (`forward_walk`'s `__walk_len_<n>`, whose name holds its
    own number) is numbered after them, so `opt_names`' unit differs from its cut in 24 lines,
    four locals renamed (`v77__walk_len_77` against `v76__walk_len_76`) and nothing else.
    Each cure changes how a function's variables are numbered or how the call is compiled —
    the owner's call:
    - the buffers left out of the IR and reserved by the bytecode compile, which sees the
      whole program: the parser mints none (`fnref_text_buffer_vars`' five sites and the
      selfhost parser), and codegen, on its own copy of the variable table
      (`Stack::function`), finds every text call through a function value before it writes
      the head, defines that call's buffers there (a call per statement its own, as the
      parser's counter gives them today: an argument's answer is a view of its buffer), and
      frees them at every exit, the work the scope pass does for them now; `fn_call_ref`'s
      trim is unchanged.  The same in `loft_bgen`.  Slots are assigned before codegen
      (`assign_slots`), so the buffers take slots past them;
    - the buffers minted by a last IR pass, after every pass that adds a local: it does the
      scope pass's work for them (the clear at entry, the frees at each exit, a function
      answering its target's text as its own), or a renumbering moves the parser's buffers to
      the end and the late passes name their locals without their number — 59 fields of the
      variable table hold variable numbers, so a renumbering that misses one answers wrong;
    - a count that depends on the signature alone, a function value of a wider function made
      through a thunk that takes the fixed count.  No one site makes a function value, and a
      thunk returning `f`'s text takes `f`'s buffers back through the promotions.
    Ruled out: the call supplying them at run time (a buffer lent per frame and call site,
    released at frame end, is a run-time lifetime mechanism), and the program's widest count
    handed to each file built apart (every header before any unit, and a unit that follows
    files it does not use — what this plan removes).

## Cross-arc dependencies

- **@PLN253** — a file of a `use` cycle built alone: open item 4 is its plan.
- **@PLN250** — depends on its P1, the header sweep: a file of a `use` cycle compiles to the
  text of its declared-first order only once no body is read before every header (§ B15);
  the lil gate (Status, open item 1) closes after it.
- **@PLN229** — the split build (`src/c/units.rs`, `c_driver::split_build`) is what P1, P2 and
  P4 change; its guards are the ones extended.
- **@PLN91, @PLN242** — every change is also made in loft-in-loft.  The header's schema is in
  `lib/loft_ir`, so the self-hosted front end reads and writes the same record; the
  self-hosted compiler is the large program P4 is checked on.
- **@PLN203, @PLN201** — the C backend's tiers.  This plan is the semantics tier's; the ship
  tier is untouched.
- **`@C70`** — reopened by P3a, on its own terms.
- **loft#925's shared library base** (`seed_from`, `preloaded_uses`) — the whole-prefix answer
  to the same cost for test files.  It stays; a header makes the group of one cheap too.

## Documentation

- `SPLIT_BUILD.md` — what a unit holds (P1, P2), then the per-file build (B10d: written, 44b58e5321).
- `STARTUP_CACHE.md` — the header beside the two images: what it holds, its key, its off
  switch.
- `DESIGN_DECISIONS_PLATFORM.md` `@C70` — the decision as P3a leaves it, its guard and sites;
  `python3 scripts/decisions.py sync`.
- `NATIVE.md` § Optimisation tiers — the development build compiles per file.
- `COMMANDS.md`, `loft --help` — the command of `Q6`.
- `BOTH_BACKEND_SWITCHES.md` or `NATIVE_SWITCHES.md` — the switch that turns headers off, the
  first bisect step.
- `PACKAGES.md` — files that use each other, as `Q3` rules.
- `CHANGELOG.md`; `CHANGELOG_TECHNICAL.md` for the format.
- `lib/loft_ir` — the schema's new record, and its README.
- The feature catalogue: a `kind:infra` issue for the per-file build.

## See also

- [design.md](design.md) — the steps, the quick path first, and the self-hosted elaborator's costs.
- [probe.md](probe.md) — the measurements.
- [SPLIT_BUILD.md](../../SPLIT_BUILD.md).
- [STARTUP_CACHE.md](../../STARTUP_CACHE.md) — the image format the header reuses.
- [229-c-release-size.md](../229-c-release-size.md) — the size of a large program's units.
- [loft-lang/plans#249](https://github.com/loft-lang/plans/issues/249).
