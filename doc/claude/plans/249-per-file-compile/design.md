<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN249 — the design in steps: the quick path first, then the per-file build

The plan is [README.md](README.md); the toy program's measurements are [probe.md](probe.md).
This page has two parts.  **Part A** is the quick path: steps that make a development build of
a large program faster without the header, each small, each with a guard that can fail on its
own, ordered by the time they can save.  **Part B** is the whole design — the README's phases
cut into steps of the same size, with the code each one changes.

Every step in both parts follows one rule: **the compiler's output is checked, not trusted.**  A
step that must not change what is built proves the emitted C byte for byte equal before and
after (`--native-emit` on the suite's multi-file programs and on the self-hosted stages); a step
that changes what is built proves the linked program's output equal to the one-unit build's.

## What a rebuild of a large program costs

The program the plan is for: the self-hosted elaborator stage, `selfhost/bench/lil_elab.loft`
over its `--lib` directories (`scratch.selfhost_lib_dirs`), on a release loft, with
`LOFT_TIMING=1 LOFT_C_UNITS=1 loft --native-emit out.c …`.  11,411 definitions; the box was
under load (about 21), so the two runs differ and the proportions are what to read.

| Step | Run 1 | Run 2 | Where |
|---|---|---|---|
| parsing the program's files | 40.4 s | 34.4 s | `src/parser/` |
| the scope pass | 82.4 s | 80.8 s | `scopes::check`, `src/scopes.rs:744` |
| the lints | 6.1 s | 5.6 s | `use_analysis::post_scope_lints` |
| **front end, total** | **128.9 s** | **120.8 s** | `LOFT_TIMING … front_end`, `src/main.rs:9997` |
| loop records (`loop_records` 5.2 / 13.6 s) | 5.4 s | 13.9 s | `LOFT_TIMING loop_record` |
| the rewrites (`buffer_guards` 7–9 s, `param_rebind` 2–3 s, `stream` 1–1.5 s) | 31.5 s | 34.7 s | `compile::close_program`, `src/compile.rs:51` |
| bytecode, which the C build does not run | 7.2 s | 7.6 s | `compile::byte_code_from`, `src/compile.rs:238` |
| **the C writer and the unit cut** (the remainder; no timing line) | ≈ 1,880 s | **≈ 220 s** | `c::emit_program`, `src/c/mod.rs:3593`; `units::into_units`, `src/c/units.rs:556` |
| **total, nothing compiled by gcc** | 2,055 s | **400 s** | |

The C: 112 units, 264 MB.  The smallest unit is 893 KB — the hot runtime every unit carries.

**What gcc does after one edit.**  A statement changed inside one function body
(`report.loft`, one string literal) changes ONE of the 112 units, by two lines.  The object
cache (`c_driver::split_build`, `src/c_driver.rs:1121`, keyed by `build_key`,
`src/c_driver.rs:465`) compiles that unit and links the rest.  So for an edit to a body, gcc
is already cheap: **the cost is the 400 s above, paid in full for every edit, in each of the
three stage binaries the edit reaches.**

**What the three stages already save.**  The runner is three binaries (`lil_elab`,
`lil_middle`, `lil_vm`; `scratch.stage_tools`), each cached by a digest of its own `use` closure
(`scratch.tool_digest`, `selfhost/bench/scratch.py:231`).  An edit to a file only one stage
uses rebuilds that stage; an edit to a file all three use (`report.loft`) rebuilds all three.
That is the per-file idea at the size of a stage, and it stays.

## Part A — the quick path

Each step is independent of Part B and of the others unless it says so.  The effort letters are
the plans' (`XS` … `L`).

### A1 — time the C writer (XS)

The largest block has no timing line.  Add one `LOFT_TIMING c_write=… cut=… units=… bytes=…`
line beside the front end's (`src/main.rs:9997`), timing `c::emit_program` and
`units::into_units` apart, and per function the 20 slowest bodies under
`LOFT_TIMING=c_fns`.

- **Guard:** the timing lines of a `--native-emit` run sum to its wall time within 5 %, on the
  toy program and on `lil_elab` — a missing phase fails it.
- **Why first:** A2–A4 are ranked by what it shows.  Without it the 220 s is a guess.

### A2 — the unit cut, measured and made linear (S)

`into_units` works on the C as text: `head_items` (`src/c/units.rs:307`) splits the head into
items, `identifiers` (`:172`) collects the names each unit's text uses, `unit_head` (`:398`)
copies the items a unit names, and `split_runtime` (`:96`) cuts the runtime.  For 112 units of
a 264 MB program, a scan of the whole head for each unit is quadratic in practice.

- **Probe first:** `--native-emit` of `lil_elab` with `LOFT_C_UNITS=0` against `=1`: the
  difference is the cut's whole cost.  Under 10 s, stop here — the cut is not the problem.
- **The step, if it pays:** build the name → item index once (one pass over the head), and give
  each unit its items from the index by the names its bodies use.
- **Guard:** the units' text byte-identical before and after, on the suite under
  `LOFT_C_UNITS=1` and on the three stages.

### A3 — the C writer's slow bodies (S each)

What A1's per-function lines name.  Expected forms, each a hypothesis until A1 shows it: a
string built by repeated `format!` and copy, a lookup by linear search over definitions or
types (`data.def_nr` by name inside a loop), a type's C name computed again at every use.

- **One step per finding**, each with the emitted C byte-identical and the phase's time before
  and after in the commit message.

### A4 — no bytecode in a C build (S)

A C build writes the program's bytecode and never runs it: 7–8 s on `lil_elab`.

- **Probe first:** the C writer reads nothing the bytecode writer makes.  A sentinel: make
  `byte_code_from` (`src/compile.rs:238`) a no-op under `--native-emit` and diff the C on the
  suite's programs and the stages.  Any difference names the fact the C writer takes from it
  (a code position, a constant store); that fact moves to where both writers read it, first.
- **Guard:** the same diff, zero lines; and `LOFT_TIMING` shows no `byte_code_from` line on a C
  build.

### A5 — the scope pass on a large program (M)

82 s for 11,411 definitions, where the toy's 2,332 lines took 225 ms on a DEBUG build.  The
scope pass grows faster than the program.

- **Probe first:** time `scopes::check` per function (`LOFT_TIMING=scopes_fns`, the 20 slowest
  with their sizes).  A function whose time is out of proportion to its size names the walk to
  read; a uniform cost names the per-function setup.
- **The step:** the hot spot that probe names, nothing wider.
- **Guard:** the image after the scope pass (`LOFT_EMIT_SCOPED`, `src/main.rs`) byte-identical
  before and after on the suite and the three stages.

The same treatment, afterwards, for `close_program`'s `buffer_guards` (7–9 s) and for
`loop_records`, whose time doubled between two runs and so may depend on memory pressure.

### A6 — the type table in one unit (S) — README `P1`

For an edit that adds a field or a type.  Today every unit that makes a record holds the whole
table (`static const loft_tdesc loft_types[…]`, `src/c/mod.rs:1585`) and hands it to the
runtime, which already holds the same pair (`loft_T`, `loft_T_n`, `src/c/loft_rt.h:4739`, set
at `src/c/mod.rs:2703`).

- **The step:** a unit's call sites pass `loft_T, loft_T_n` (the runtime's state) instead of
  `loft_types, loft_ntypes`; the table is written only into the shared unit.  The call sites
  are the `loft_types` arguments of `src/c/body.rs` (`:2767`, `:5403`, `:6851`, `:6996`),
  `src/c/fnval.rs:501`, `src/c/parse.rs:281` and `src/c/mod.rs` (`:1018`, `:1023`, `:5308`,
  `:5313`, `:5407`).
- **Guard:** `a_split_build_compiles_only_the_units_a_change_reaches` (`tests/c_emit.rs`) gains
  the case "a field added to a struct compiles the unit that owns the table and the units that
  read the struct": 9 units today, 2 after (README P1, `probes/table_once.py`).  The suite
  under `LOFT_C_UNITS=1` stays green.

### A7 — a type by name in a unit (S) — README `P2`

A unit wrote a type's number as a literal, so a type added before it renumbered every later
unit, and a unit written with the program's other files placed from headers numbered them
otherwise.

- **Built:** in a split build only, a unit's code names a type through `loft_tp_<type>`, a
  constant the shared unit defines (`Cx::type_number`; the name is `Cx::type_ident`'s).  Every
  runtime call that takes the type table takes a type number right after it (the runtime's
  signatures: `uint16_t tp`, `elem`, `etp`, `kt`, `ctp`), and each such site of the C writer
  writes it through `type_number`, as do the record stores a unit makes
  (`loft_database_typed`, `loft_database_room`).  The one-unit build and `--ship` keep the
  literal.
- **Open:** a static table's initialiser needs the literal, and a table named by a type's
  number (`loft_sidecar<n>`, `loft_up<n>`) that a file's body names is still that number.
  Such tables belong to the shared unit alone, named by the type, as the type table is (B8).
- **Guard:** `a_file_unit_built_from_headers_equals_the_whole_builds_cut` (`tests/c_emit.rs`):
  a program's unit with its libraries placed from headers equals the whole build's cut; with
  `type_number` answering the literal it fails.

### A8 — the hot runtime compiled once (M) — README `Q8`

Every unit carries the hot runtime as text: 893 KB, about 0.2 s of each unit's compile.  For
an edit to a body this is one unit's 0.2 s; for a cold build of the three stages it is about
340 compiles.

- **The step:** the hot runtime becomes a header the units include, compiled once per flag set
  as a gcc precompiled header (`-include loft_hot.h`, `loft_hot.h.gch` in the object cache
  beside the units).
- **Probe first:** a cold build of `lil_elab` with and without it.  Under 20 % of the gcc time
  saved, drop the step — the cache keying it needs is not free.
- **Guard:** the linked binary's output equal on the suite; the object cache keys the header's
  identity (a changed runtime compiles every unit again).

### The order

A1, then A2–A5 by what A1 measures, then A6 and A7 (these pay for edits to types, not bodies),
then A8 if its probe says so.  None waits for Part B, and nothing in Part B undoes them: the
per-file build still writes C and still cuts it.

## Part B — the per-file build

The README's invariant: a file's header and its C unit are each a function of its own source
and the headers of the files it uses.  Part A makes each whole-program build cheaper; Part B
stops a build from reading what did not change.

### B1 — the file's identity (S) — README `Q10`

A definition's key is `lib_ids::fn_key` (`src/lib_ids.rs:178`) and `TypeKeys::key` (`:83`):
the file's label, then the name.  The label is the name the program reached the file by, so
one file of a lil stage is `opt_writes` in one program and `loft_opt::opt_writes` in another
([probe.md](probe.md#a-header-read-by-another-stage): 17 of 89 files).  A declaration's
position and the image's source table also name a file by its absolute path.

- **The step:** `file_key(data, source)`: the package's name and the path inside it, however
  the program reached the file; the program's own file keeps `main`, since no other file
  uses it.  `headers::def_key` and `TypeNames::key` build on it; `fn_key` stays the hosted
  library's key until the two are one.
- **Guard:** the cross-stage header check (B2) reads no label miss, and the keys of
  `probes/ids/` equal from two checkouts at different paths.

### B2 — the header, written and read back (M): the record and its one mapping function

B2 and B3 are one step: a header written alone has nothing that can go red, and the only
check of the record is reading it back into the program's numbering.

**The record is an image.**  A header is a `Data` in the image schema
(`lib/loft_ir/src/ir.loft`), so the self-hosted loader reads it with the code it has: the
file's own definitions first, numbered from zero, bodies left out; then one STUB definition
for each outside definition they name — its name, its source's label, its kind, nothing
else — so an outside name is a definition number like any other, and its key is `fn_key` of
the stub.  No new record type.  A tuple's stub keeps its fields, so a reader makes the tuple
as the parser does (B4).  Beside the image, `<file>.hdr.keys` holds the count of the file's
own definitions, the source's length (`@source`), the build signature (`@build`) and the
database type keys.

**One mapping function per kind of number** (`@C70`'s relocation, made one site):

| Kind | Where it is held | Written as | Read back through |
|---|---|---|---|
| definition number | `TypeT`'s `n`, a `Definition`'s `parent`, `closure_record`, `instance_of`, a `Node`'s call target | own: its index in the file; outside: its stub's | own: the program's number of the file's first definition plus the index; stub: `HostIds::fn_id` of its key |
| database type number | a `Definition`'s `known_type`, `native_answer_tp` | `TypeKeys::key` in a table beside the stubs | `HostIds::type_id` |
| variable number (`dep`) | `TypeT`'s `dep` | as it is: a parameter's number is the function's own | as it is |
| source number | a `Definition`'s `source` | 0 for the file itself; a stub's, its label | the program's source of the label |

- **The step:** `headers::write(data, stores, source)` builds the record in memory,
  `headers::read(record, data, stores)` maps it back.  `LOFT_WRITE_HEADERS=1` writes one per
  used file at the end of a run, with `save_data`'s temp-file-and-rename (`:851`).
- **Guard:** for every used file of the toy program, of `probes/ids/p2.loft` and of the
  three stages, the header read back equals that file's declarations in the whole-program
  `Data` (`ir_schema::DataDiff` on the skeleton, as `ir_roundtrip_check` compares).
  Falsified by leaving one kind of number unmapped: the diff names the field.
- **A second guard on the table:** `headers::NUMBERED_FIELDS` lists every number-holding
  field of the schema with its kind, and `every_number_a_header_holds_says_what_it_numbers`
  fails on a field added without an entry.  Falsified by removing one.
- **Loft in loft:** a test in `lib/loft_ir` loads a Rust-written header and prints the same
  declarations (the stubs included) as the Rust reader.

### B4 — a used file taken from its header (M) — README `P3a`

At the `use`, before `data.use_exists` decides whether a file is loaded, a fresh header is
placed instead of the file being parsed (`Parser::place_from_header`, `headers::place`).
Fresh: the header newer than the source, with the same build signature and source length.
`LOFT_HEADERS=<dir>`, read by `--check` only: a placed library has no bodies to run.
`LOFT_TRACE_HEADERS=1` names each file placed, why a header was not used, and what each `@api`
stamp is made of (`loft: api <file> <key> <input>`); a per-file job's own lines follow, each
marked `job: `.

- **Placing:** the declarations are appended and bound to the program's definitions by key;
  the library's source is registered and stays bound across the second pass
  (`Data::preload_use`); each tuple a declaration names is made with `Data::tuple_def` from
  its stub's fields, innermost first; the types are laid out between the passes with the
  program's own.  A header run does not use the program cache, whose key does not hold the
  headers.
- **Guard:** `--check` with the libraries placed and `LOFT_CHECK_HEADERS` on the same
  directory: every library reads back equal through the program's numbers, and the program's
  own file declares what it declares parsed whole (`main.hdr`).  Both programs of
  `probes/ids` (`a_program_checked_against_placed_headers_declares_what_it_parses`).  The
  plan's first guard, `--emit-image` compared on the skeleton, needs bodies: `--emit-image`
  closes the program.
- **What it does not give yet:** a build.  The rewrites and the C writer need every body; this
  step only proves the relocation.

### B5 — the facts a caller reads, one per step (S each) — README `P3b`, `Q4`

One field per fact, written when its file is compiled: the return type's dependencies,
result-not-null, result-is-a-reference and its kinds, the alias fact, purity, null-safety, the
hidden buffer parameters, the parameters a function writes through (`parser/closures.rs`'s
fixpoint), the class of the result's ownership (`use_analysis.rs`).

- **Each step's guard:** one composition-matrix cell (README § Composition matrix): the user's
  definitions typed through the header equal the whole-program ones, and differ when the fact
  is left out.
- **Built — the hidden buffers.**  A call takes a callee's trailing work buffers from Phase B
  (`patch_callers_in`) whatever declared them: `add_defaults` leaves them out while
  parsing, and every function declaring one when Phase B starts is patched.  So a caller's
  refs are numbered after the arguments Phase A adds and pooled per frame, as with the callee
  parsed.  What a caller asks of a callee's body is a declaration fact: `@bodied` in `.keys`
  gives `Data::has_loft_body`, and a parameter's attribute answers `heap_return_delivery`
  where no variable table came with the header.  Guard: `probes/ids/p3.loft` in
  `a_program_checked_against_placed_headers_declares_what_it_parses`.
- **A placed file uses placed files only** (`place_file`): a placed function has no body,
  so the call-graph questions (`work_buffer::reaches`) are sound only when nothing it can
  reach is parsed.  A file used by a parsed file that uses it back is parsed.  And a file
  keeps one source on both passes (`Parser::use_add_file`), whichever name reached it.
- **A caller takes a callee's buffers once, after the callee is final.**  A placed callee
  comes with every buffer it will have, so its caller takes them all in one patch.  The
  transitive clause runs callees first, one strongly connected group of the call graph at a
  time (`work_buffer::callee_first_groups`), so a parsed callee is final before its caller
  is patched too, and the caller's refs are numbered as with the callee placed.  When the
  clause went in definition order, a caller took a parsed callee's buffers in instalments,
  one per round; the refs then numbered differently and the cycle and "numbered before an
  argument" verdicts fell on different refs (lil_elab's `n_member_inner`, `n_scan_block`,
  `n_eval_remove`, `n_use_decl`).  `LOFT_TRACE_WORK_BUFFER=1` names the call path behind
  each "on a cycle" verdict.
- **A placed file that loads a store says so** (`@loads`): the program makes the upgrade
  drain and the fill functions of every computed field default only when some body calls a
  store loader (`Parser::synth_upgrade_drain`), and a placed body is not here to be read.
  lil loads its images only in `loft_ir::load`, which is placed, so the program made no fill
  function at all.  Guard: `probes/ids/p12.loft`.
- **Measured on lil_elab** (`--check`): 162 files placed, every one but the program's own,
  84 of them in cycles; 163 of 163 files declare what the whole parse declares.  A
  measurement counts the files placed (`LOFT_TRACE_HEADERS=1`, `placed from`): a header
  written by another build is not placed (`written by another build`), and every file then
  agrees because every file was parsed.
- **What a callee writes through** travels in the header too (`@writes`, from
  `use_analysis::callee_written_params`): a caller copies a view it hands to a callee that
  may write it.  A placed function has no code here, and `call_written_roots` read a
  function with no code as a native one that writes every argument: the view was copied, and
  a closure capturing it adopted the copy where the parse borrowed the view (lil_elab's four
  closures).  Guard: `probes/ids/p6.loft`; `p9.loft` for a closure handing a capture to a
  placed reader (`Data::is_native_callee`), `p7.loft` for an element read through a placed
  accessor's answer (`Data::loft_defined`).  Open: 103 sites in `src/` test a function's code
  against `Value::Null`.  Each asks one of three things — is it native (`Data::has_loft_body`
  answers that for a placed one), what does its body do (a header fact, as `@writes`), or is
  its body HERE (unchanged).  Each placed-file difference so far was one of them; the rest are
  sorted as lil_elab or a toy reaches them.

### B6 — generics, defaults, constants (S each) — README `P3c`

The bodies a user needs (`Q5`): a generic's body, a default's expression, a constant's value,
in the header.  One cell each.

- **A field default is numbered by nothing outside it.**  A placed file registers its declared
  types first and their `vector<…>` types after; a parse interleaves them.  So the program
  numbers every later type differently in the two runs.  A default's IR carries its type as
  a plain `Int` (an `OpDatabase` row), and the header maps those rows by type key
  (`headers::Rows`, read off each operator's `tp`/`*_tp` parameters by
  `Data::type_row_args`, the predicate the monomorph uses too).  A default's own work-ref
  sits in a table of the field's own, with `Var(0)` the record `$` reads
  (`Parser::parse_field`).  Guard: `probes/ids/p5.loft`.

### B7 — files that use each other (M) — README `P3d`, `Q3`

First count the cycles in loft's own tree and the libraries (a script over `use` lines); the
count decides between "a cycle compiles as one file with one header" and a refusal.

- **Counted in lil** (`selfhost/src`, 190 files): 76 files sit in 4 cycles — the
  elaborator's 48 (`el_*`), the scope pass's 24 (`scope_*`), and two pairs.  An elaborator
  recurses through expressions by nature, so a refusal would keep lil from ever building per
  file: **a cycle compiles as one unit**, its members placed together, each from its own
  header.
- **Placing a cycle.**  Each member keeps its own header: a header names every outside
  definition by key, and a member's keys name definitions of the other members.  So the
  group is placed in two steps (`headers::place_group`): every member's own declarations are
  appended first, which numbers them, and then each member's keys are read against the
  program's definitions and the group's.  The parser finds the groups as `work_buffer` does
  its call graph's: the use graph of the headers a `use` reaches that the program has not
  loaded, in strongly connected groups, callees first (`Parser::place_file`).  A group that
  uses a parsed file is parsed whole, as a single file is.  Guards: `probes/ids/p4.loft` (and
  with one header removed, the whole cycle and its user parsed), `probes/ids/p14.loft`.
- **A placed default's type is read after the layout.**  Files are placed in the first pass,
  before the program has laid out any type, so a field default that builds an enum value or
  a record (`node: Node = Nil`) was placed with its type row unset, whether the type is the
  file's own or another's.  The parser keeps each placed header and reads the declarations'
  values again once the types exist (`headers::read_values_again`, `between_passes`).
  Guard: `probes/ids/p13.loft`.
- **What a placed file's bodies decided about its closure records travels with them.**  Which
  capture of a closure record shares a vector is the body's fact
  (`Data::closure_shared_vectors`, the header's `@shared`), and a cascade the scope pass
  retired as releasing nothing (captures it found borrowed) arrives retired: the program
  makes no cascade of its own for the record (`Parser::cascade_declared`).
  Guard: `probes/ids/p15.loft`.

### B8 — one file's front end and C (L) — README `P4`

The front end, the rewrites and the C writer run on one file's bodies, with every outside
definition from headers.  The cut already exists in text form: `units::by_file`
(`src/c/units.rs:425`) groups the whole program's C by file.  This step makes that group the
only thing written.

- **The step, in three:** the parser stops at the file's own bodies; `close_program` runs on
  the file's definitions (its whole-program rewrites stay out of the development tier, which is
  `Data::open_world`); `emit_program` writes the file's unit.
- **Guard, per file of the toy program and of the three stages:** the unit equals the one cut
  from the whole build (`probes/splitdiff.py`: 0 lines).
- **A placed function is declared, never written.**  `--native-emit` reads `LOFT_HEADERS`: a
  function placed from its header has no body here, so the C writer declares it from the
  declaration alone (`c::placed_prototype`: the return and parameter shapes, each parameter
  named by its place as the header names it) and writes the prototype into its file's section
  behind `SPLIT_PLACED`.  The unit cut reads that mark as the definition of the file's unit,
  so a unit that calls the function gets the prototype with the linkage the whole build gives
  it.  Only an open program places a file: a closed one rewrites signatures from the bodies.
- **What a file's unit may name.**  A unit is compiled when its file changes and linked with
  units compiled at other times, so it names nothing the whole program numbers.  Each such
  number gets one name the link resolves, written by one site of the C writer, in a split
  build only:
  - the type table: the owning unit's alone, declared by the others (A6, below);
  - a type's number (A7, open: `probes/ids/p5`, `p7`, `p15` differ in it alone);
  - a function value's number: `loft_fnid_<name>`, a constant the shared unit defines
    (`Cx::fn_number`);
  - a dispatcher: named by the shapes it dispatches, `loft_call_<code>` (`Cx::sig_code`), and
    kept with external linkage, so the functions it names stay whether or not this build
    calls through it;
  - a prototype's parameters, named by place (`a<i>`, `proto_of`), and a unit's prototypes,
    in name order;
  - a file's unit, named by its file.
- **What a file's unit may read of another file.**  Its declarations, from the header: never
  what its bodies decide.  A question a caller asks of a callee's SIGNATURE — may it answer in
  a buffer it is handed, is its record result adopted, copied or lifted — asks
  `Data::loft_defined`, which answers the same whether the callee was parsed or placed.  A
  question asked of the callee's BODY is answered by a fact the header carries:
  - which parameters it writes (`@writes`, B5), read by `use_analysis` and the parser's
    constant-argument copy;
  - which of its functions keep no fn-ref buffer guard (`@guard_free`);
  - what it does with a parameter that can carry a closure (`@closure_params`): only calls
    it, or hands it back;
  - what each function answers through its hidden result buffer (`@buffer`): always the
    buffer it is handed, or that buffer or null — read by `buffer_guards::placed_verdict`, so
    a caller frees no buffer a placed callee answers;
  - and no twin of a callee in another file: the work-buffer, transient-producer,
    append, destination, buffer-return and ranged-call twins are taken only of a callee whose
    body the unit sees (`Cx::body_seen`).
- **The flag set is fixed in a split build.**  The runtime defines every unit carries
  (`c::unit_defines`) were decided by what the whole program reaches and by what the C writer
  collects while it writes the bodies, so a placed file changed them.  A split build turns on
  every feature that only adds runtime code and links nothing beyond the C library (`LOFT_JSON`,
  `LOFT_PARSE`, `LOFT_UPGRADE`, `LOFT_REFLECT`, `LOFT_FOREIGN`, `LOFT_PATH_FOLD`,
  `LOFT_PROCESS`) and never leaves threads out; the shared unit writes the callbacks they
  reach (`loft_parse_types`, `loft_up_ptypes`) whether the program parses or not.  The cost,
  measured on `p1`'s unit: no change in its compile time, 27 % more object.  The one-unit and
  the shipped build keep the smallest set.  Open: the features that link a library
  (`LOFT_ENGINE`, the fetch and TLS defines, `LOFT_FFI`) still follow the program.
- **A body is any code.**  A rewrite can root a body in an insert rather than a block (a
  library function answering a struct with an enum-vector field), so "has a loft body" asks
  for any code, or a header that says the body is elsewhere (`Data::has_loft_body`).
- **A placed signature's vectors have their wrapper types.**  A caller mints a lifted work
  buffer by the vector's wrapper type (`main_vector<T>`), which a parse makes for every vector
  it reads; placement makes the wrappers for every vector in a placed signature, or the
  buffer's type number is the absent one.
- **The type table** is defined by the shared unit with external linkage and declared
  (`extern`, no length) by every unit that names it (`units::unit_head`): its address stays a
  constant, which another unit's static table (an image's sidecar, a query plan) is
  initialised with.
- **Measured:** `probes/ids/p1`–`p4`, `p6`, `p9`, `p12`–`p14` and the toy program's unit equal
  the cut; `p5`, `p7`, `p15` differ only in type numbers.  The lil stage (`bench/lil_elab.loft`,
  162 functions placed from headers) equals the cut: 8 s against 384 s for the whole build.

### What B8 leaves whole-program

B8 proves the PROGRAM's file: its unit, written with the libraries placed, equals its cut.  A
library's unit and the shared unit are still facts of the whole program, and the per-file
build needs both.  The probe is the B8 toy program (`tests/c_emit.rs`
`a_file_unit_built_from_headers_equals_the_whole_builds_cut`), built whole, then with its
libraries placed, then with a root that only uses `ld`:

- **What a unit holds is what `main` reaches.**  `ld` built under a root that calls nothing
  writes no unit at all.  A file's unit must hold what ANOTHER file can call, whoever links it.
- **A name is decided over the whole program.**  A function's C name is qualified only when
  another definition shares it (`opt::names::disambiguated_fn_ident`), and a type's ident
  carries its number when another type shares its name (`Cx::type_ident`).  A file built with
  other siblings loaded would name its definitions otherwise.
- **The shared unit holds what the bodies asked for.**  With the libraries placed, the shared
  unit loses `loft_tp_Box`, `loft_tp_Gt` and `loft_tp_integer` (only `ld`'s bodies name them),
  the dispatcher `loft_call_0l_z` (`g::walk` calls its `fn` parameter) and the store-load
  table (`ld::load_into`).  The writer collects these while it writes bodies (`Cx::tp_ids`,
  `Cx::fn_ids`, `Cx::upgrades`, the dispatchers), so a build with no bodies writes none.
- **A function no file declares lands in the file of its template.**  An instance, a
  standard-library function and a generated twin go to the unit of the file at
  `position.file`, or to the shared unit; the upgrade drain (`__upgrade_drain`, made because
  `ld` loads a store) to `02_files.loft`'s.  Its body can be a fact of the whole program: the
  drain lists every type any file loads.

### The invariant of B9 and B10

A file's unit is a function of its own source and the headers of the files it uses.  Every
function it defines is one of two kinds:

- **owned:** declared in this file (with what its bodies make: a lambda, a field's default, a
  fill function).  Written once, in this unit, with external linkage, under a name that is a
  function of its key (README `Q10`).
- **copied:** a function whose body is the same in every unit that writes it — a
  standard-library function, an instance, a twin.  Written as a `static` definition in each
  unit that reaches it (`units::copies_for`), opened by a `/*@LOFT_COPY <name>*/` line.  Not
  a weak one: a static copy links the same under every object format, the C compiler inlines
  it, and no loft value compares the address of a C function (a function value is a number).
  The driver compares the copies' text at the link and refuses two that differ, naming the
  function and both units: a copy that is not the same everywhere is a whole-program fact
  this list missed.

Everything else is a fact of the whole program and belongs to the link unit (B9): the type
table and its `loft_tp_<type>` constants, the function numbers, the dispatchers, the
store-load tables, the upgrade drain, `main`'s glue.

### B9 — the link unit from headers (M) — README `P5`

The shared unit is written by the program file's build, every other file placed from its
header: that build runs whenever the program's file or a header it reads moves, and its own
unit is the program's.  Its input is the headers and what each other file's unit NAMES of it.
A unit already says that in its C: an `extern const` line per type constant and function
number.  The driver hands the link build those lines (`LOFT_C_LINK_SEED`, a file; `c::link`),
which makes each named type's constant and each named function value's number and dispatcher
arm, the function a root so it is declared; the upgrade drain and the store-load tables come
from the headers' `@loads`.  Measured on a three-file program (a library's closure called
through another's function value, a type only a library mints, a standard-library call and a
generic instance only a library makes): linked from three builds, it answers as the one-unit
build.

- **Guard:** the linked program's output equals the one-unit build's over the suite's multi-file
  programs, and a unit that names a constant the link unit does not define fails the link
  (the omission is loud, never a wrong number).

### B10 — the driver (M) — README `P6`

A program build walks its files: stale headers first (all at once, `Q9`'s declaration scan),
then each file whose source moved, and each file that uses a header whose API stamp moved,
then the link.  The object cache stays `split_build`'s.  The steps, each with its own guard:

- **B10a — a file's unit roots what another file can call.**  In a per-file build the writer
  starts from `main` and from every loft function of a parsed file that another file can call
  (`Data::callable_elsewhere`, the predicate `Q11`'s rule reads).  Guard: `ld` built alone
  writes its unit, and it equals its cut from the whole build rooted the same way.
- **B10b — names by key.**  In a per-file build a function's C name and a type's ident are
  functions of their keys, never of which other definitions the program holds.  Guard: two
  libraries that each define `walk`, each built alone, link.
- **B10c — copies are weak, and checked.**  The invariant above, in the unit cut.  Guard: two
  files that instantiate one generic link to one copy; a copy made to differ is refused by
  name.
- **What lil showed** (`probes/unit_alone.py` on `selfhost/bench/lil_elab.loft`, eight of its
  files built alone against the whole build's cut).  The probe builds what the driver builds:
  a file alone, and files that use each other together, as one job (`run_job`; B7), each
  member's unit held against its cut.  A member of a cycle built apart from the others is no
  build the driver makes: a body that reaches a function of another member reads it placed
  and final there, while in the whole build the two are one group of bodies, read in one
  order.  Each class, and where it is cured:
  - a function's name, a type's name and their labels: by key (B10b, `headers::type_names`
    labels a file as its header does);
  - the per-type helpers and tables (`loft_show`, `loft_eq`, `loft_ser`/`loft_de`,
    `loft_enum`, `loft_swap_show`, the sidecars): named by the type's ident in a split build
    (`Cx::table_suffix`);
  - the upgrade fills (`__fill_<S>__<f>`), called only by the program's drain: rooted as
    owned (`Parser::upgrade_fill_defs`);
  - the `inline` hint (`Cx::hot_helpers`), which follows the loops of every caller: in a
    per-file build every function another file can call seeds the walk;
  - the upgrade routine wrappers, made and rooted with the fills; the fills are made in
    every per-file build, since whether any file loads a store is no fact of the struct's;
  - the per-field show helper (`loft_showf`) and the order the helpers are written in, by
    name (`Cx::table_order`);
  - two types of one layout, `main_vector<Node>` beside `main_vector<Node?>` and `dbref`
    beside `dbref_borrow`: named apart by `TypeNames::ident`, the key plus what they differ
    by (the key itself stays, as libraries look types up by it);
  - **a callee's body facts.**  A caller's checks and lowering read facts of its callee's
    body: does it write a store, does it answer its buffer on every exit, what does its
    answer borrow, does it remove from, grow, reassign or swap a `&` parameter, does a `par`
    worker's helper write the parent, which records does a factory's closure hold.  The whole
    build reads the body; a file built alone has the callee placed from its header, with no
    code.  Answering "unknown" there costs the program speed and, where the answer decides
    a refusal, changes which programs compile — and an answer read as a native's ("writes
    nothing") is unsound: a `par` worker whose helper writes the parent was accepted, and an
    element handed beside a container its callee grows was let through.  So **the header
    carries each body fact a caller reads**, and the per-file build's code and diagnostics
    equal the whole build's:
    - parameter writes, reassigns, rebinds and whole writes, return ownership, never-mints,
      guard-freedom, buffers and closure parameters each have their own header line;
    - every other fact is one entry of `scopes/placed_facts.rs`: a name and the answer for
      one function as text, computed where the body is (per function, or once per header
      write for a summary closed over the call graph), carried as `@fact`, read back by
      `scopes::placed_fact`.  An answer naming a definition writes `#<nr>`, renumbered to
      the header's own;
    - `handed_on` is the parameters a function hands to the call it answers, with that call's function and
      parameter, and `held_by` the parameters that end up called by what another one holds after a call.
    - `hands_on` is the parameters a function hands to a call through a function value, itself
      or through a callee, as their positions (`@fact <n> hands_on 0 2`); a function that hands
      none on writes no line.  Which function such a call runs is no fact of the body, so the
      caller counts what it handed over as written, and its plain binds of a place in it take
      their copies (`@FR-B-Copy`, `use_analysis::hand_ons`).  Guard:
      `a_placed_callee_answers_what_it_hands_to_a_function_value` (`tests/per_file_build.rs`);
    - `runs_unseen` says that a call of the function may run code no body names: a function value, a
      generator, a native (`@FR-B-Copy`, `unseen_code`).  A function that runs none writes no line;
    - a fact can have readers before the scope pass and after it (`disturbed_params_map`
      answers the parser's reshape refusals and the scope pass), so the header carries the
      final body's answer, and beside it, under `<name>@p`, the body-as-parsed answer where
      that differs (`snapshot_parse_facts`, taken before the scope pass).  A placed callee
      answers a reader with the parsed one until the scope pass of the parse in hand starts
      (`Data::scoped`, cleared when a parse starts its first pass: the standard library's
      files were scope-checked before it);
    - a parser-only table a caller asks of its callee moves into `Data` to be carried
      (`compound_place_params`);
    - every carried fact joins `@api`'s stamp, so a caller rebuilds when one moves;
    - a caller that asks only whether a callee is a loft function asks
      `Data::loft_defined`, which a placed function answers yes;
    - every function another file can call keeps its record ABI (`R-Escape`'s twin
      split), since its callers are compiled apart from it;
    - a body a caller COPIES travels in the header as parsed (`Data::body_travels`): a
      generic template's, which is final from the moment it is placed
      (`Data::final_templates`, so its instances are not refilled), and that of a function
      with a declared `&text` parameter, which a caller handing it a text field copies into
      a store-text instance; the placing program keeps the latter aside
      (`bodies_elsewhere`), since its code is the other file's unit;
    - a method on another file's type (`fn fi(self: integer)`) is a member of that type,
      which a header names only by key: placing adds the member (`adopt_methods`).
    - a declaration keeps its parameters' variables (up to the trailing work buffers, whose
      order follows the build): a caller reads its callee's parameter slots from the
      variable table (`Function::leading_arguments`).

    The guard is `a_placed_callee_answers_its_callers_as_its_body_does`
    (`tests/ir_schema_roundtrip.rs`) over the cases in `probes/placed/`, each a suite cell
    split by the probe, naming the rule it guards.

    Measured by `probes/placed_refusals.py`: a program split into a library and a root
    gives the same diagnostics, and the same root unit, whole and with the library placed.
    A library function the library's own compile refuses moves back to the root, so the
    refusal stands in a caller whose callees are placed.  Over the 222 refusal cells of the
    suite, 178 split and agree; 26 leave nothing to place and 18 refuse outside a function.
    The store-records checker and the lifetime check (`LOFT_OWN_ORACLE`,
    `LOFT_LIFETIME_CHECK`) are whole-program observers that change no build: they are run
    on a whole build.
  - open: a `sqlite:` plan's static table, which holds type numbers.
- **B10d — the walk.**  Each file's unit from a front end over its source and the headers
  (a root that only uses the file, for a library), the link unit last (B9).

- **What a user recompiles for:** each header carries `@api`, a stamp of what the file shows
  other files (`headers::api_stamp`): the declarations another file can reach (`pub`, a
  name-only type a `pub` signature names, what those hold; all of a `#package` file's), with
  their hidden parameters and a constant's value, and the names its `pub use` passes on.
  Numbers are mapped to the sorted keys they name, and positions and file paths are left
  out.  Measured over nine edits of one library: a body, a private function added above,
  a comment, a private signature leave it; a `pub` parameter's type, a constant's value, a
  `pub` function added, a `pub` field renamed, and a private change in a `#package` file move
  it.  The users of a file come from the headers' `@use` lines.
- **A header is binary data, mapped, and every compile writes it (owner, 2026-12-15).**  Today
  the header is a store image (`ir_store::save_bundle`) that the reader maps
  (`ir_read::open_bundle`) and then DECODES whole into a `Data`, beside a text sidecar
  (`.keys`); it is written only under `LOFT_WRITE_HEADERS`.  The driver changes three things:
  - every front end of a file writes that file's header as it finishes, from the
    declarations it holds anyway, under a temporary name renamed into place, so a reader
    in another worker never maps half a file; the users rebuild only when its `@api`
    stamp moved.  A file no other file can reach writes none: the program's file, with
    `main` and nothing `pub` (a `#package` file reaches its siblings without `pub`, so it
    always writes one).  What the link unit needs of that file (B9: the store loads it
    calls, the types it mints) comes from its own front end, which runs in every build;
  - the sidecar's lines move into the image, so a header is one file and one mapping;
  - the reader decodes only the definitions its file names: the image carries an index of
    its definitions by key, and a lookup decodes one on its first use, as a lazy store
    fetches one record ([LAZY_STORES.md](../../LAZY_STORES.md)).  Measured first: how
    much of a file's front end is header decoding today, over lil's files, before the
    lazy reader is built.
- **Files are built side by side (owner, 2026-12-15).**  Two phases, each a pool of workers
  as `c_driver::compile_units` is for the C compiles today:
  - *headers*: a file's header needs the headers of the files it uses, so they are written
    in `@use` order, every file whose used headers exist at once; a cycle is one job, its
    members placed together (B6);
  - *units*: once the headers exist, each file's front end reads only its own source and
    headers, so EVERY changed file's front end and C compile can run at the same time, and
    the link unit (B9) last.
  A worker is a process, one `loft` per file: the front end keeps state in process-wide
  statics and thread-locals (565 sites in `src/`), so in-process threads would first need
  each front end to own all of its state, which this plan does not take on.  The pool's
  width follows the cores and the memory: a file's front end is measured with its time
  (below), and the width is chosen so the widest batch fits, with `LOFT_C_UNITS_JOBS` the
  ceiling as it is for the C compiles.
- **Each file's cost is kept (owner, 2026-12-15),** so the slow files can be found and made
  faster later: the driver records, per file key, its front end's time, its C compile's time,
  its peak memory, its unit's size in bytes and the program it was built for, replacing the file's last row
  in one table beside the headers (`times.tsv`).  Nothing is printed: a script lists the
  slowest files from it.  A file served from the cache keeps the row its last build wrote.
  Memory is the peak resident size of each process, its front end's and its C compile's
  apart: the kernel reports it when the process is reaped (`wait4`'s `ru_maxrss` on Unix,
  through the `libc` crate loft already depends on; the process's peak working set on
  Windows), so measuring costs no sampling and no slower build.  The same number sets the
  pool's width.
  The C half can be kept before the driver exists — today's split build already compiles one
  unit per file (`c_driver::compile_units`) — and is built first.
- **Guard:** a compiler wrapper counts — one body edited: one front end and one C compile; a
  field added: the file and its readers; nothing edited: none.  A parallel build's units are
  byte-identical to a sequential one's, and its wall-clock time on lil is measured against
  the sum of its files' times.

### B12 — a library rebuilt per file (M)

A library a program loads is compiled into one C unit per library today
(`c::hosted::build_artifact`, kept in `<pkg>/native-auto/`): one `cc` over the whole
library, so an edit to one file rebuilds all of it, and a run with an empty cache builds every
library before it starts (`loft-libs-world`'s `hex_ground` guide: seven units, `hex_draw`'s
125k lines of C; 40 s on a Mac, about four minutes on CI).

- **The step:** in development a library's unit is cut per file as B8 cuts a program's, each
  file's object kept under the key of its C and compiled several at a time (`split_build`'s
  jobs); an edit compiles that file again, and a file that uses it only when the used
  header's `@api` moved (B10).
- **What ships stays whole:** the published package and the PR's package build keep the
  full optimised build, one unit per library at `-O3` (NATIVE.md § Optimisation tiers): the
  per-file objects are the development tier and never ship.
- **Guard:** one body edited in a library: one file compiled; the program's output with the
  per-file objects equals the one-unit build's over the library's own tests; a cold build's
  wall time measured against the one-unit build's.
- **The tier:** a library unit built for development is the semantics tier (per file, `-O1`,
  named frames), as a program's is; today it is one `-O3` unit (`c::hosted::build_artifact`).
- **What it does not cure:** a run with an empty cache still compiles every file once; the
  gain there is the parallel compile.  An interpreted run builds no unit before it starts by
  B14, not by this step.

### B14 — an interpreted run starts at once (S) — README `Q13`, loft#2903

**Done.**  An interpreted run adopts a library's fresh unit and otherwise interprets the
library, as the test runner does; it builds nothing and writes nothing into the package.  Two
things build a unit: `loft build-native <lib>`, and a run under `LOFT_REQUIRE_NATIVE=1`.  No
build is started beside a run: it would write into a package nobody asked to build.

- **A — the cure:** `native_adopt::find_unit` looks for the unit and leaves it unbuilt.  The
  program image records where a missing unit would be, so a unit built later is a named miss
  and is adopted (`startup_cache::ManifestState`, `amis`).
- **B — the guard's key:** `LOFT_STORE_GUARD` is inert for `EnvKey::Unit` and keyed for
  `EnvKey::Parse`, whose cached parse would skip the checks the guard adds to the scope pass
  (`@FR-Art-Inert`, `src/cache.rs`).
- **C — the phase a timeout names:** a unit build sets the phase `library-unit`.
- **Guards:** `n3_parity::an_interpreted_run_adopts_a_fresh_unit_and_builds_none_2903`,
  `n3_use_native::a_library_build_failure_stops_only_the_run_that_asked_for_the_build`,
  `program_cache_libraries::a_program_whose_library_has_dependencies_or_builds_native_warms`.
- **Measured:** `hex_ground`'s guide on empty caches, one loaded box: 9 s, against 191 s when
  the run built its eight units first; the same output.

### B15 — a function's text does not depend on the order files load (M) — the lil gate

A file of a `use` cycle is parsed by the first pass while the file that used it is suspended at
that `use`, so its bodies are read before the other file has declared anything; the second
pass has every declaration.  What the first pass made from that missing knowledge stays: a
temp it created (`w.wstate = [for …]` with the field's type still unknown) keeps its number
though the second pass never uses it, and a closure's record keeps the capture fields the first
pass gave it.  So the same function compiles to different text by the order `main` names its
`use`s, and a file built alone, its partner placed from a header before any body, gives the
text of the other order.  Probe: `probes/use_cycle/run.sh LOFT` (two files, both orders, the C diffed: `sum_in`'s
closure record differs; empty output once B15 holds).

A `use` cycle is not needed.  A file's body is parsed on the first pass before the bodies of
the libraries it uses, so a callee of another file has no signature fact the first pass adds at
its definition: `narrow::slot_of`'s hidden return buffer (a `Slot` record) is missing at
`el_types::same_element_storage`'s first-pass call, and the second pass mints the caller's
buffer after every first-pass local.  Placed from its header, `slot_of` has the buffer from the
start, and the same call mints it in source order (`el_types`, 90 lines, every one a local's
number; loading `narrow` first from `main` changes nothing).

The cure is @PLN250's header sweep (its P1): no body is read before every item's header is
declared, so a swept cycle and a placed one reach the body sweep in the same state.  A patch at
the pass boundary (rebuilding the closure record in the second pass, dropping the unused
temps) would cure two of the carried artefacts and leave every other read of an undeclared
type.  The probe is @PLN250's `cyc` row in its C form; it reads empty once P1 is on.  It reads
empty now, in both walk orders (@PLN251 H2's header sweep); a build without the sweep differs in
three functions (`fill`'s and `sum_in`'s local numbers, `sum_in`'s closure record).

### B16 — no fact of a callee read from another file's body (M) — the lil gate

A placed function has no code, as a native has, so every test "is this callee a native?" asks
`Data::is_native_callee`, never the code (17 sites converted).  About 30 sites remain where
the other branch WALKS the callee's body itself rather than asking `Facts::ask`, which answers
"unknown" for a body out of sight: `pure_reuse::body_ok`, `effect_confined`, `frame_calls`'
guard walk, `rebind_place`'s chain, `hoist::fills_its_buffer`, `value_records::layout`'s
`callee_writes_existing`, `use_analysis`'s taint spread and `write_through_params`, the
twins and variants copied from a body, and others.  In the whole build they read another
file's body; in a file built alone the callee is placed and they take the conservative
branch.  So each is a gate difference in the whole build's favour, and none may simply ask
`is_native_callee` (an empty body would read as "writes nothing").  Each either reads a header
fact (as B5 carries what a caller asks of a body) or, for a callee of another file, takes the
branch a placed one takes — the whole build's `body_seen` (B8) applied to the walk.

Closed so far, each by one of the two answers:
- **a header fact** — `returns_non_sentinel` (`opt::non_sentinel`), so a non-null twin keyed on
  a callee's answer is the same alone (`opt_vr_fnvalue`);
- **out of reach** — the range proof (`range::call_range` with the writer's `enter_home`) and
  the moved and copy variants (`variants::in_reach`, `lower` and `opt_decode_view`): a callee
  of another file has its body in a unit compiled apart, so the per-file build reads none of it.

### B17 — a file names only what its `use`s reach (S) — the lil gate, @C209

A file built alone loads only what its own `use`s reach, so a qualifier `L::` on a library
another file of the program happened to load was refused alone and accepted whole (five lil
files).  The whole build now refuses it too, in either load order, naming the cure: `formal/calls.md`
`(F-Reach)`, checked after the second pass over the finished `use` graph
(`Parser::check_qualifier_reach`).  A file placed from its header records its `use`s as its
parse would, so what it reaches through a placed library is the same alone and whole
(`Parser::place_header_group`).  lil's files each name their own `use`s.

### B13 — the costliest files, made cheaper (ongoing, after B10d) (owner, 2026-12-15)

The per-file table (B10d: each file's front-end and C-compile time and peak memory) names the
files that cost most.  This step works down that list, a few files at a time, so the
numbers fall release by release:

- **Pick:** the top files of lil's table by time and by memory, front end and C compile
  apart (a file's C compile is the C writer's output, its front end is loft's own work).
- **Find where it goes, per file:** the front end's passes timed one by one over that file
  alone, and its memory by pass (the peak each pass leaves); a profile of the file's front
  end as PROFILING.md § loft's own compile time takes one; for the C compile, which
  functions of the unit `cc` spends on (`-ftime-report`) and how large each is.
- **Read the class, not the file:** a cost that grows faster than the file (a pass
  quadratic in its functions, a table copied per definition) is a compiler finding, cured
  in the compiler and guarded by `scripts/scaling-guard.sh` with a shape that has it; a
  file that is simply large is split as any other (`split-file`).
- **Ratchet:** the top file's time and memory and the sum over lil are recorded with each
  round, and a round that raises one says why.
- **Guard:** a measured fall in the table for the file a round worked on, with the
  build's output unchanged (byte-identical units).
- **The same files are lil's first per-file test (owner, 2026-12-15).**  B11's twin is held
  against these files before any other: lil's front end and C writer, given one of them and
  the headers it uses, write the same unit and the same header as the Rust compiler, byte
  for byte, so both compile to the same object (the object cache, keyed by the unit's C,
  holds one).  The costliest files exercise the most of both compilers, and a file both
  build identically is one whose speed-up in either is measured on equal output.

### B11 — loft in loft, and the crossing pass (M) — README `P7`

Every step above has its self-hosted twin (the plans' stage 2: the loft front end in
`selfhost/src`, the C writer in `lib/loft_cgen`).  The self-hosted C writer writes one unit
today; its unit cut is a step of its own before B8's twin.  The twins owed so far: the header
writer and reader (`src/headers.rs`), the file keys (`FileKeys`), `runs_again`'s per-file
seed (`selfhost/src/el_buffers.loft`, README `Q11`), and placing a header at a `use`
(`headers::place`, the tuples it makes), the API stamp (`headers::api_stamp`), and the
work buffers a placed callee declares (`seed_placed_work_buffers`, `add_defaults` leaving
them to Phase B, `Data::has_loft_body`), and a placed function's written parameters
(`@writes`, `Data::written_elsewhere`), a placed file's store loads (`@loads`,
`Data::loads_elsewhere`, read by `el_upgrade::synth_upgrade_drain`), its closure records'
shared vectors (`@shared`), the group placement of a cycle (`headers::place_group`) and the
second read of its values after the layout (`headers::read_values_again`).  A field default's table has its twin
(`el_definitions::field_table`), but a default lowered into a function of its own
(`__dflt_<S>_<f>`) numbers `__retbuf` first in lil and last in Rust.  The per-file twins are held file by file, the
costliest files of B13's table first: lil's unit and header of a file equal the Rust
compiler's, byte for byte.  Then the crossing pass: packages,
dependencies, `loft test`, the lints, the caches, a moved tree.

### B18 — a member of a `use` cycle built alone (M) — the gate's cost leg

A cycle is one job today, so a body edit in one member reruns every member's front end (lil's
elaborator cycle: 74 files, 781 s of an 875 s build).  Built alone, the member is parsed and
its partners are placed from their headers.

**The invariant.**  A member built alone reads of each partner what the whole build reads of
it: the partner's declarations and its body facts (B5), which its header holds.  That holds
when the partner's facts do not depend on what the edit changed.  A partner's fact that reads
a member's function is a function of that function's `@api`; the driver already rebuilds the
whole group when a member's `@api` moves.  It does not hold across a **cross-file call
cycle** — functions of two files that reach each other.  There the facts are one fixpoint
over every function of the loop, and a partner's old fact can hold up a value that the whole
build, reading the edited body, no longer reaches (a "may write" that only the loop itself
supports).  The member's unit would be sound but would differ from its cut.

**The rule.**  A dirty member is built alone when no function of its file is in a call cycle
with a function of another file; otherwise its group is built whole, as now.  The job knows
both: the member's new bodies and, from each partner's header, each partner function's
direct callees.  After the job, a member whose `@api` moved rebuilds the group (the existing
rule), which also covers a partner that calls an edited function.

**How it is built** — each part guarded in `tests/per_file_build.rs` by a two-file cycle whose
units, after the edit, equal a fresh build's:

1. **A function's calls in its header**: `@calls <i> <own key> <callee key>…`, operators left
   out.  A placed function's edges are read into the call graph (`Data::calls_elsewhere`,
   `work_buffer::static_calls`) — `a_header_names_what_its_functions_call`.
2. **The partner placed at the member's `use`, its references into the member bound late**
   (`LOFT_LONE_MEMBER=1`).  In a lone job (`Data::lone_sources`, the files `LOFT_UNIT_USE`
   binds) a partner may use the parsed member; a key of the member's that no definition
   answers yet is placed as a late mark (`headers::LATE_MARK`, the header's own number), and
   `headers::bind_late` binds every mark when the member's header sweep ends
   (`Parser::bind_late_places`).  The member's pass 1 sees the partner's types, and a key the
   member no longer declares refuses the job —
   `a_member_and_its_partner_naming_each_other_are_built_alone`.
3. **The cross-file cycle test in the job**: `Parser::refuse_lone_cycles` closes each final
   pass (`reparse_main`) and refuses with `per_file::LONE_REFUSED` when a group of the call
   graph joins a member function to another file's.
4. **The driver** (`per_file_build::build_level`): a group with one dirty member runs it alone
   unless the last headers' `@calls` put it in a cross-file call cycle (`in_call_cycles`), and
   builds the group when the lone job fails (any failure: a refusal, or a partner reached by
   no `use` — `@reaches`, a type a file names) or the member's `@api` moved.
   `LOFT_NO_LONE_MEMBER=1` builds every group whole —
   `a_member_whose_calls_stay_in_its_file_is_built_alone`,
   `a_member_in_a_cycle_of_calls_across_files_is_built_with_its_group`.

A unit is the same text whichever process wrote it: the C writer names a frame's file from
the program roots a job is handed (`source_name::program_roots`), and a stored unit's marker
names its file from the roots (`per_file_build::stored_unit`), not by the path its process
opened.

A function whose `&text` parameter is written carries its body in its header
(`Data::body_travels`), so an edit to that body moves the file's `@api` and builds its group.

`unit_alone.py --lone` builds each member of a use cycle by itself against the others' headers
and holds its unit against the whole build's cut; a member the headers put in a cross-file
call cycle is reported as built with its group.

**Measured reach** (a call graph read from the sources of lil's 74-file cycle,
2026-12-22): 3493 functions, 255 of them in cross-file call cycles — one of 251 functions
over 37 files and one of 4.  So 37 of the 74 files can be built alone; `el_ex_for`, with 6 of
its 19 functions in the large cycle, cannot.  Narrowing the rule from "a function of the
file" to "a function whose facts the edit reaches" needs every fixpoint fact computed twice
(the partners' loop facts seeded from the header and from nothing) — one site per fixpoint
analysis, each silent when omitted; not proposed.

## What each part buys, measured where it can be

| Edit | Today | After Part A (estimate, to be measured) | After Part B |
|---|---|---|---|
| one body, in a file one stage uses | ≈ 400 s, front end + rewrites + C writer, then 1 unit | the front end and rewrites (≈ 160 s) plus whatever A1–A3 leave of the C writer | that file's front end and C, then 1 unit |
| one body, in a file all three stages use | three times that | three times that | three files' worth |
| a field added | every unit of every stage | the file and its readers | the file and its readers |
| a cold build | three whole programs, every unit | the same, minus A8's share | the same |

The estimate column is filled in by each Part A step's commit; the README's Status names the
step that last changed it.
