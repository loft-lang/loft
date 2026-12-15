<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN249 `P0` — what a build costs today, and what a file's unit depends on

The measurements the plan's phases are cut from.  The plan is [README.md](README.md); the
scripts are in [probes/](probes/).

Taken 2026-12-12 on a debug build of loft at `049aadd26`, gcc 13.3, four cores.  A debug
build's front end is slow, so read the ratios, not the milliseconds.

## The program

`probes/gen_program.py <dir>` writes it: eight files of forty functions and one struct each,
and a main file that uses all eight and calls eight functions of each.  2,332 lines; it prints
3553.  One file is 282 lines.

## The front end reads every file, every time

`loft --check`, one source line changed between runs so the program's own cache misses:

| Program | Wall |
|---|---|
| main, no file used | 50 ms |
| main using 1 file | 175 ms |
| main using 2 files | 280 ms |
| main using 4 files | 480 ms |
| main using 8 files | 850–900 ms |
| main using 8 files, every function body emptied (`{ 0 }`) | 90 ms |

About 105 ms for each used file, of which the declarations are about 5 ms: the bodies of
files that did not change are 95 % of what using them costs.

`LOFT_TIMING=1` on the eight-file run, where the cost falls:

| Step | Time |
|---|---|
| the stdlib, 908 definitions, from the startup cache | 6 ms |
| the stdlib, parsed (`LOFT_NO_CACHE=1`) | 140–146 ms |
| parsing the user's nine files | 232 ms |
| the scope pass | 225 ms |
| the lints | 20 ms |
| the rewrites (`close_program`) | 79 ms |
| the bytecode | 52 ms |

The stdlib is 5,536 lines against the program's 2,332 and loads in a fortieth of the time:
that is the cost of typed data read from a store against source parsed.

## The build, one unit against one unit per file

`loft --native main.loft`, the same program:

| Step | One unit | `LOFT_C_UNITS=1` |
|---|---|---|
| nothing built yet | 5,565 ms | 6,947 ms |
| nothing changed | 10 ms | 415 ms |
| one function body edited | 5,393 ms | 2,004 ms |
| front end alone (`--native-emit`) | 1,087 ms | 1,116 ms |

So more than half of the split build's 2 seconds is the front end reading files that did not
change.

## Which units an edit reaches

`LOFT_C_UNITS=1`, twelve units: the shared one, one for each of the ten files that hold code,
and the cold runtime.

| Edit | Units compiled | Build |
|---|---|---|
| a statement in main | 1 | 1,272 ms |
| a function body in one file | 1 | 2,004 ms |
| a function nothing calls, added to one file | 0 | 1,186 ms |
| a default parameter added to a function main calls | 3 | 1,703 ms |
| a field added to one file's struct | 9 | 2,275 ms |
| a struct added to the first file | 9 | 2,335 ms |

`probes/splitdiff.py` shows what carries the last two to every unit:

- **The type table.**  Every unit that makes a record holds the whole program's table: the
  nine field tables, `loft_types` and `loft_ntypes`, 25 lines.  A field added to `Rec3` changes
  4 of those lines in every such unit, and nothing else in any unit but the file that uses
  `Rec3` (56 lines).  Without the table (`--no-table`) the edit reaches 1 unit, plus the unit
  that owns the table: 2 instead of 9.
- **The type numbers.**  A struct added to the first file moves every later type's number, and
  a unit names a type by its number: `loft_database_typed(cx, &v10_r, 24, 103)` becomes
  `…, 104)`, 16 lines in each unit.  Without the table the edit still reaches 9 units.

## A unit does not need the table

A file's unit names the table in one way only: it hands `loft_types, loft_ntypes` to a runtime
call.  The runtime already holds that pair as state the shared unit sets (`loft_T`,
`loft_T_n`).

`probes/table_once.py` rewrites the eight units to name the runtime's pair and to hold no
table.  Compiled with the driver's own flags and linked with the unchanged shared unit, the
program prints 3553, the same bytes as the unchanged build.

## A unit's floor

Each unit of this program is 18,200 to 19,400 lines, of which its own code is under 1,000:
the rest is the hot runtime every unit carries.  One compile, `gcc -O1`, sequential:

| Unit | Time |
|---|---|
| a unit that holds little but the hot runtime | 190 ms |
| a file's unit, forty functions | 520–1,080 ms |
| the cold runtime, 40,841 lines | 5,980 ms |

The runtime's share of a unit's compile is therefore about 0.2 s; a precompiled header for it
is not measured.

## Does a definition have a name that no other file moves?

`probes/ids/`: one file, `x`, with a struct, two enums, a tuple result, a generic, two lambdas
and a closure, compiled inside two programs — alone (`p1`), and after a neighbour `y` that
makes lambdas, tuples and generic instances of its own first (`p2`).  `names.loft` prints every
definition of each image.

| What | Result |
|---|---|
| the 20 names `x` declares or the compiler makes for it | the same in both programs: `n___lambda_run_0`, `__closure_run_0`, `i_6text@x_n_first` count within their function or spell their type |
| `__tuple<integer,text>`, which both files spell | in `x` in `p1`, in `y` in `p2`: a type spelled from other types belongs to whichever file named it first |
| a name held twice in one file | `Dot`, a variant of two enums; `vector<float>`, made twice |
| a name two files hold (`Box`, `helper`) | told apart by the file's label only |

So a definition's text key is its file's label, its parent where it has one, and its name; a
type spelled from other types is its spelling alone and belongs to no file.  The label is the
file's `use` name today and `main` for the program's own file, so one file has two labels.

Hashed (BLAKE2b over the 2,875 distinct keys of three programs' images): no two keys share
a hash at 64 bits or at 32; at 16 bits 137 keys do, so the count can fail.  The chance of any
shared 64-bit hash among a million definitions is 3 in 10^8 — small, and not zero.

An image names a file by its absolute path today, so a key made from that would change with
the directory a tree is checked out in.

## A header read by another stage

`LOFT_WRITE_HEADERS=<dir>` in `lil_vm` and `lil_middle` (202 files), then `LOFT_CHECK_HEADERS`
in `lil_elab`: 89 files both sides hold, 59 read back equal.  The other 30 fall in three
classes, each a part of a header that depends on the program around the file:

| Class | Files | What differs |
|---|---|---|
| a file's label | 17 | one file is `opt_writes` where a program reaches it through a `--lib` directory and `loft_opt::opt_writes` where it reaches it through its package, so a key written in one program names nothing in the other |
| a type spelled from other types | 8 | `vector<Layout>` and the like belong to whichever file names them first, and carry a database type only in a program that uses them: one header holds a definition the other program's file does not |
| a function's hidden parameters | 6 | the `__ref_<n>` work buffers differ in number and name (`__ref_76` / `__ref_38` in `scope_phase::run_scan_phase`), and one program gives `scope_capture_adoption::prune_empty_cascades` a buffer the other does not |

So B1 is needed for a lil stage, though the `probes/ids/` programs never showed it; a spelled
type is keyed by its spelling and held by no file; and a hidden parameter is a fact of the
whole program today, which the header's rule does not allow (`Q11`).

With B1's file keys, a definition the program makes for its own calls held by no file (a
spelled type, a generic's instance, a function's `@cp` copy, and what such a definition
holds), a key two definitions share refused, and declarations matched by key rather than by
position (two programs order one file's definitions differently): 86 of the 90 files
`lil_middle` and `lil_elab` share read back equal.  The four left are `Q11`'s.

## Is a file current?

For one 8.8 KB source file: a `stat` is 1.2 µs, reading it and taking its SHA-256 is 10.4 µs.
Either is nothing beside the 105 ms of parsing it.

## Not measured

- A release build of loft: the front end's milliseconds, not its proportions.
- A program of the size the split build is for.  [@PLN229's record](../229-c-release-size.md)
  has one: the self-hosted elaborator, where one file's rebuild is 90 s of gcc.
- The parser's first pass apart from its second: `LOFT_TIMING` reports the two as one.
- A file used through a package (`loft.toml`, a dependency) instead of `--lib`.

With `Q11`'s rule, a hidden parameter named by its position in the header, and the trailing
work buffers compared as a set (their order is the body's numbering): 89 of the 90 files
read back equal.  The one left is `Q12`: `run_scan_phase` promotes one buffer more in
`lil_middle`, which reaches its callee's file first.

## Which rule decides a hidden parameter

A scratch switch in `runs_again` tried each rule of README `Q11` on `lil_elab --check`, the
result clause's promotions counted from `LOFT_TRACE_WORK_BUFFER=1`:

| rule | promoted | promoted onward | headers of `lil_middle` read in `lil_elab` |
|---|---|---|---|
| the whole program's loops | 214 | 1352 | 86 of 90 |
| the file's own loops | 142 | 1300 | 89 of 90 |
| always | 230 | 1356 | 88 of 90 |
| outside-callable always, the rest the file's own | 230 | – | 88 of 90 |
| never | 0 | 946 | – |

The sets nest: the file's own ⊂ the whole program's ⊂ always.  The cost of a buffer minted
per call was measured in `probes/q11/`: `main` loops over `outer` of another file, which
reads the vector `make` answers; both rules print the hand-computed total, and a mint per
call costs 8403 instructions against 7856 lent (interpreted) and 4724 against 4504 (`--native`).

