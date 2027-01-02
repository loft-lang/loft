// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

# The split and per-file builds

Two ways a development build of a native program spends less of its time in the C compiler: the
split build writes one C unit per source file and compiles only the units whose C changed; the
per-file build also runs the compiler's front end per file, so an edit to one library file parses
that file alone.  Both are for the edit–build–test loop.  A hosted unit, a page and a wasm module
always build one unit, and so does `--ship` unless it is asked for a number of them.  The C backend itself: [C_BACKEND.md](C_BACKEND.md).

## The split build: one unit per source file

A big program's edit–build–test loop spends most of its gcc time recompiling C that did not
change.  `LOFT_C_UNITS=1` writes one C unit per `.loft` file, plus a shared unit and a unit for
the cold runtime.  The C driver compiles each unit to an object and links the objects
(`src/c/units.rs`, `c_driver::split_build`).  It is for DEVELOPMENT passes.  It gives up
inlining between files and whole-program optimisation (`-flto`), so a program built this way
can run somewhat slower.  `--ship`, a hosted unit, a page and a wasm module build one unit with
`LOFT_C_UNITS=1` too.

- **What a unit holds:** its file's functions, and only the head items it names: types,
  tables, constants and prototypes, and what those name in turn.  Every unit carries the hot
  runtime (its types, macros and inline-hinted helpers).  The cold runtime, the plain `static`
  functions, is one unit of its own: the exception to @C169.  An item the cut misses is a
  compile error in that unit, never a different program.
- **The runtime's state is one:** a file-scope variable is declared through `LOFT_STATE`. It is
  defined in the shared unit (`-DLOFT_SPLIT_OWN`) and `extern` in every other unit
  (`-DLOFT_SPLIT_USE`).  A pointer to constant data (`static const T *p`) is state too.  A
  mutable `static` left outside `LOFT_STATE` stops the build with an `#error` that names it.
- **The object cache:** each object is kept in `.loft/cache/units/` beside the program.  It is
  keyed by the unit's C text, the compiler and its identity, every flag and the unit's role.
  Only a unit whose C changed is compiled.  The key is the C, never the sources it came from: a
  unit carries other files' types and prototypes, so an edit to one file changes the C of every
  unit that names what it changed.  A unit's source is written as `u-<key>.c`, so the same
  program links the same bytes whatever the cache held.  The directory keeps the 4096 most
  recently used objects.  `LOFT_NO_CACHE` and a lint (`LOFT_C_LINT`) compile every unit.
- **Builds at the same time:** those that share an object cache compile each distinct unit
  once.  A build claims an object before it compiles it (`unit-<key>.o.claim`, locked) and keeps
  the object as soon as it is made; one that finds a claim compiles its other units first, then
  waits and takes the object.  The system lets go of a killed build's claim, and a unit that
  failed is compiled, and refused, by each build that needs it (`c_driver::compile_units`).
- **What each file cost:** every unit compiled writes its file's row in `times.tsv`: the C
  compile's wall time, its peak resident size (the compiler's own and its `cc1`'s, reported
  by the kernel at the reap, `platform::process::Ran::peak_kib`), the unit's size and the
  program.  On Linux that report includes what the process that started the compiler held, so
  under `LOFT_BUILD_TIMES` each compile is started by a small process of its own
  (`platform::process::measured`); without the switch the memory column of a large build stays
  empty.  The switch also fills the front end's time per file, with a deadline armed
  (`LOFT_TIMEOUT`): every 5 ms the file whose function the compiler is at is counted, in the parse,
  the scope pass, the lints and the writing of the C (`timeout::file_samples`).  A pass over the
  whole program counts for no file, and that front end's memory is one figure, in the build's
  last line.  The table lies beside the headers (`LOFT_WRITE_HEADERS`, `LOFT_HEADERS`), else in
  the object cache; a unit served from the cache keeps its last row.
  `scripts/unit_times.py <dir> --by cc_ms` lists the costliest files (`src/unit_times.rs`),
  and `--against <table>` what moved since another build.  The builds of the check tools made on
  GitHub keep their tables in the `tools` pre-release (`scripts/unit_times.py github:lil_vm`).
- **What one build cost:** `LOFT_BUILD_TIMES=1` prints, when a split or per-file build ends, a
  line per phase: the library front ends, the program's parse, the facts its headers carry, its
  scope pass, its lints, its headers, the program closed (the whole-program rewrites, the types
  its bodies mint, its constants), the writing of its C, the C compiles and the link.  A run that
  listens to the bytecode generator (`compile::generation_is_observed`) generates the bytecode
  too, and its line says `bytecode` instead.  So does one with a function whose
  frame could pass 64 KiB, inside `program closed`: the generator measures it (@C149).  Each part of the program begins where the one before it ended, so the lines together
  are the total.  Each gives the phase's wall time, how many processes it ran and how many at
  once, the sum of their wall times (its ratio to the phase's is what running them side by side gained),
  their processor time, the largest peak resident size and the slowest process, and what was
  reused (objects from the cache, headers of files that did not change).  A last line gives
  the whole build's wall time and the loft process's own processor time and peak.  On a first
  per-file build the library line says none ran: one front end reads every file.  Compare
  widths with `LOFT_C_UNITS_JOBS` (`src/build_times.rs`).
- **A shipped program too large for the machine:** the C compiler's memory follows the size of
  its unit, about 130 MB for each MB of C at `-O3`.  `--ship` with `LOFT_C_UNITS=<n>`, 2 or more,
  divides the files over `n` units of about one size (`units::in_parts`).  Each is compiled as
  `--ship` compiles, and nothing is inlined between them.  `scripts/ship_compare.py` builds
  `lil_elab` so, and its table names the units.
- **Switches:** `LOFT_C_UNITS=1` turns it on.  `LOFT_C_UNITS_JOBS=<n>` sets how many units
  compile at once (default 4, largest first); a single large build sets it to its cores.
- **Guards:** `units::tests` (the cut, the linkage, the state check),
  `a_split_build_compiles_only_the_units_a_change_reaches` and
  `builds_at_the_same_time_compile_a_shared_unit_once` in `tests/c_emit.rs`, and the
  language suite run with `LOFT_C_UNITS=1`.

## The per-file build: each file built apart

A native program is built file by file (@PLN249): `--native` builds so by default, and
`LOFT_PER_FILE=0` builds the program whole.  `--production` and `--ship` build whole: a unit
compiled apart cannot inline across into another, and the benches run slower per file
(median routine 1.17x; a text search over the runtime's functions 5.6x).  A program or a test
file under a `[sandbox]` policy builds whole too: admission judges the body of each designated
function (`@FR-Cap-Deny`), and a library placed from its header has none.  The program's directory
keeps, per program, the headers of its library files and each library file's C unit
(`.loft/per-file/<program>/`: `hdr/`, `units/`, and `main.uses`, the files the program's own
file uses).  Where the user cannot write in the program's directory, the state, its lock and the
compiled binary lie in a directory of the program's own in the user's loft cache
(`~/.cache/loft/programs/<hash of the directory>/`), and where that cannot be written either, in
their private temporary directory (`native_utils::build_dirs`).  A build then runs:

1. **The files that moved.**  A library file whose source changed, and a file that uses a
   header whose `@api` stamp changed, is built in a process of its own: a root that only uses
   it, every other library placed from its header.  It writes the file's header and its unit.
   Files that use each other are one job; jobs whose files use nothing still to be built run
   side by side, `LOFT_C_UNITS_JOBS` at a time, each worker taking the next job as it ends its
   last, so a slow file holds back no other.  Each front end's time and peak memory go to
   the file's row of `times.tsv`.  A job that parses a file from source because the build
   holds no header for it — a file built beside it, or one a stopped build left without its
   header — leaves that file's header where the build holds none, with the unit it generated
   from the same source (a header is placed only with its file's stored unit), so the jobs
   after it place the file instead of parsing it again, and the next build reads its uses
   from it; the file's own job, where one runs, still writes its header and unit.
   `LOFT_NO_USED_HEADERS=1` keeps a member's header alone.
2. **The program's own file**, parsed in the program's process with every library placed.  Its
   front end runs in every build: its build writes the link unit, which defines what the other
   units name by constant — each type's number and its row of the type table, each function
   value's number and dispatcher arm, each dispatcher a unit calls (`src/c/link.rs`).
3. **The link.**  Each placed file's stored unit takes the place of what the build wrote for it
   (`per_file_build::splice`), and the units compile as the split build's do.  A function no
   one file owns (a standard-library function, a generic instance) is copied into each unit
   that reaches it; two copies that differ refuse the build by name.

The state holds in any checkout and from any working directory.  Its headers name every file
from the directory they lie in (`../../../../b.loft`; `default/…` for the standard library:
`source_name::Places`), and a stored name is that one file, looked for nowhere else.  A file is
unchanged when its text is: the header holds the length and content hash of what the parse read
(`@source`), and `headers::source_unchanged` notes the length and modification time a match
had in this checkout (`<header>.seen`), so an unchanged file is not read again.  Two
places keep a path of this machine: the directory of a job that failed (`jobs/<n>`, its
`rerun.sh`), which no build reads, and a unit whose C calls a component where this loft keeps
it, which is built again where the component lies elsewhere.

The finished program is served without a parse to the loft and the kind of build that made it
alone: `LOFT_PER_FILE=0` never answers with a per-file binary (`native_source_key_fingerprint`).

A fresh state, or one written by another loft, is a whole build that writes every header and
unit.  Another loft is one built from other sources, whatever commit it was built at
(`cache::header_signature`).  So is a state built with other library directories (`--lib`,
`LOFT_LIB`), where a `use` may find another file, and one with a file whose name from its root
is another by now (`@file`: a `loft.toml` came or went), since its functions' C names hold it.
So the first per-file run after loft itself is rebuilt places nothing: a check of the
per-file build runs the program twice, and only the second run tests placement.  A stored unit
is named by what it was generated from besides its source (`native_key::unit_inputs`: the
switches that change generated code, and the components its package binds, found or absent,
and where); a unit stored under other inputs is built again.  Where the C backend refuses any
part of a per-file build, `--native` stops with exit 2 and says the file, the function and the
reason.  The program is never built whole in its place: `LOFT_PER_FILE=0` asks for that.  A plain
run, which asked for no native code, is interpreted (@C102).  An error a library file's own
process finds stops a `--native` build with that process's diagnostics and exit code.  One case
still starts from an empty state: a library file that names a module, or a type, that only the file loading it gives.  A function a file's own build
leaves out of its unit, because the C refuses its reach and nothing that build runs reaches it,
is carried by the file's header as refused (`headers::add_c_refusals`): a build that reaches it
from another file is refused there, never linked to a unit that lacks it.  A check (`--check --native`) builds as
a run of the program builds, so a live rebuild finds the units the running build left; the
running world's layout it is handed (`LOFT_CHECK_WORLD`) is checked by the program's process,
never a library's.  The state is the program's: builds of one program in one directory take
turns on it (`.loft/per-file/<prog>.lock`, held until the program's C is whole, within the
run's time budget), and the second finds every file fresh.  The runtime unit's object is kept
once per user (`~/.cache/loft/c-units`) unless a shared cache is set, so a program in a fresh
directory compiles only its own units.  So one body edit of a library file costs that file's front end and one compile; a body
edit of the program's file costs its unit's compile.  A library process names every file as
the program does: by the program's label for it and from the program's roots, so its unit's C
names agree with every other unit's.

- **A type has one layout in every unit** (`@FR-L-Total`, `src/program_layouts.rs`).  Some of a
  type's layout is decided by files its readers never see, so the program's process stores what
  it found (`hdr/program.links`), each library process lays its types out from that, and each
  header keeps beside it the layouts its unit was generated with (`<header>.layouts`).  The
  program's process compares every placed file's layouts with its own before it writes C.
  Where one differs, the units of the files whose uses lead to the type's file are removed and
  the same command builds those again (`per_file_build::layouts_moved`; a test file is built
  whole, and its next run builds them).  Where that settles nothing, as with a hook in the
  program's own file after an edit of the type's file, the state is removed and every file is
  built again.  `LOFT_TRACE_PER_FILE` names
  the file, the type and both layouts.

  | Fact of the whole program | Decided by | How a unit holds it |
  |---|---|---|
  | a type's records are named by id, so its vectors hold ids | a keyed collection, a linked group or a stored reference over it, or over a type inside it, in any file | handed to the job, compared |
  | a `T?` slot keeps its payload in a record of its own | a stored `reference<T>` in any file | handed to the job, compared |
  | the drop and copy hooks of a type | its own file, or the program's (`@FR-Op-Hook`) | compared; an edit of the type's own file builds every file again where the hook is the program's |
  | size, alignment, field offsets, variants, value struct | the declaring file, through what its fields hold | `@api` rebuilds the users, compared |
  | the closure record beside a fn field of another file's type | every file that writes a capturing lambda into it, each noted in its header (`@fills`) | handed to the job (`program.fills`), compared; the record's release is in the link unit (`Parser::settle_field_fills`) |
  | the body a call through a value hands a closure to | the file of the function the value names | that file always writes the version that owns them, its header names it, and the dispatcher in the link unit calls it (`Definition::is_owning_version`) |
  | the body a function value calls, where the function answers a part of its parameter | the file that takes the value | made from the function's body, or, where its file is placed, as a call of it and a copy (`variants::record_forwarder`); the file's header names it (`Definition::is_value_body`) |
  | the record behind an untyped `reference` that is stored or loaded | the caller, in any file | the link unit tells the store's sidecar by its type (`c::sidecar_chooser`) |
  | type numbers, function values, dispatchers | the program | constants the link unit defines (`src/c/link.rs`) |
  | a function no one file owns | the files that reach it | copies compared (`check_copies`) |

  Guards: `tests/per_file_layouts.rs`.
- **A file asks the file that owns a function for a form of it** (`@FR-E-Place`, `src/program_asks.rs`).
  A written place, or a walk, whose list a function of another file moves needs the form of that
  function that carries the element's position along.  The caller's file reads in the function's
  header that the list may move, names the place it needs followed, and is built with the answer.  Asks
  and answers lie beside each header (`<header>.asks`), the program's own in `hdr/program.asks`.
  The driver builds a file again when it is asked for a form it has not made, when nothing asks
  for a form of it, and when an answer it was built with is another now, until every
  ask has its answer.  The asks are sorted and a file's forms follow from them alone, so a fresh build and a
  build after edits write the same C.  A fresh build reads every file together and needs no extra
  round.  A form that is still missing after its file was built for it stops the build with the
  file, the function and the place.  In a place of more than one level, or one reached through
  two parameters, the warning that a write is lost is not given for a function of another file.
  Guard: `tests/per_file_asks.rs`.
- **Why a file built apart equals its cut:** a placed function answers every question a
  caller asks of its body from its header (`@fact` lines, `src/scopes/placed_facts.rs`), with
  the answer its body gave where it was compiled.  The whole build asks the same answer of a
  finished body: the parser's walks read only final rows (`src/rows.rs`), and the scope pass
  walks callees first (`scopes::scope_order`), so only the members of one cycle of calls read
  each other unfinished, and a cycle never crosses a group of files built together.
  `LOFT_SCOPE_ORDER=def` walks the scope pass in definition order, for bisecting.
  `LOFT_TRACE_CALL_CYCLES=1` names each cycle of calls whose functions sit in more than one
  file: the files a build per file must build together, where a cycle of `use` between files
  is wider.  A placed function's header carries the functions its body calls (`@calls`,
  `headers::placed_calls`), so a cycle of calls through a placed file is the cycle the whole build
  finds; only the members of one cycle of `use` can close one, so the `@api` stamp leaves
  the calls out.
- **A file of a `use` cycle built alone** (@PLN253, not yet the driver's job):
  `LOFT_PLACE_OVER_PARSED=1` places a member's peers from their headers instead of parsing
  the whole cycle.  A name of the parsed file that a placed peer names is a stub its
  declaration adopts (`DefType::Unknown`, function or type).  Guard:
  `a_cycle_member_built_alone_finds_the_cycle_of_calls_through_its_placed_peer`; what is
  still to settle before the driver builds so: [plans/253-cycle-member-alone](plans/253-cycle-member-alone/README.md).  A name the compiler mints in a file is numbered by that file alone: a lambda is
  `__lambda_<fn>_<k>`, `k` counted per file and function, so a function of the same name in
  another file never moves it.  Two such names meet only in the type table, where the second
  closure record takes its file's qualifier (`c::__closure_count_0`); every test on a
  generated type's prefix reads the name without it (`database::types::declared_name`).
- **Switches:** it is on for a native C build (a check included) that is not emitted, shipped,
  debugged or built for a page, wasm, ESP or Android, and for each test file
  `loft --tests --native-c` builds, but not for a build whose C the loft-written generator
  writes (`LOFT_CGEN`), which writes the program as one unit; `LOFT_PER_FILE=0` turns it off, and so does a header
  directory handed in by hand (`LOFT_HEADERS`, `LOFT_WRITE_HEADERS`, `LOFT_CHECK_HEADERS`).  A run that builds per file
  loads no stdlib or program bundle: their keys hold no headers (`per_file::want`).
  `LOFT_TRACE_PER_FILE=1` names, on
  stderr, each library front end the build runs and each unit it compiles.  Each front end's command is
  written to `rerun.sh` in its job directory (`.loft/per-file/<program>/jobs/<n>/`), kept with
  the job's root after the build: `sh rerun.sh` runs that one job again, alone.  The build hands its
  library processes `LOFT_UNIT_USE=<id>=<label>=<file>` (the root's `use <id>;` is that file,
  labelled as the program labels it), `LOFT_SOURCE_ROOTS` ([REPRODUCIBLE_OUTPUT.md](REPRODUCIBLE_OUTPUT.md);
  its first line also says whose author the job's warnings speak to, `per_file::addressed_entry`),
  and the header directories (`LOFT_HEADERS`, `LOFT_WRITE_HEADERS`).  `LOFT_C_LINK_SEED=<file>`
  hands a link build the `extern const` lines and dispatcher prototypes of the units it links,
  when a build is driven by hand.  A header another `loft` binary wrote (its `@build` line) is
  not read: its file is parsed from source instead, silently.  A header directory handed to a
  build by hand must come from the same binary, or the "placed" files are not placed.
- **Guard:** `a_per_file_build_runs_again_only_what_an_edit_moved` in
  `tests/per_file_build.rs`.
- **Gate:** every self-hosted file built alone equals its cut (`probes/unit_alone.py` over
  `selfhost/bench/lil_elab.loft`), the language suite passes on C, and the `lil_check` corpus
  answers alike with lil's tools built per file — [plans/249-per-file-compile](plans/249-per-file-compile/README.md).
