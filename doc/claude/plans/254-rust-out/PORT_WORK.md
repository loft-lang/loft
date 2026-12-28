# The port's next work, in order

One list for whoever works on the port, so a part can be taken at once.  A part is done when it
is pushed; take the parts in this order, and inside a part the rows in theirs.  Remove a row in
the commit that ends it.  The goal behind all of it is [README § The switch](README.md).

**Before you start, and before each new part: move to the current base.**

```bash
git status --short                         # commit your own work first; nothing may be left open
git fetch origin
python3 scripts/integration.py update      # merges origin/integration-ready, moves the suite to its pin
```

- It is a merge, never a rebase: the receipts of the tests name commits (`@falsified-at`), and a rebase
  gives those other names.  A branch without commits of its own simply moves forward.
- The base is `integration-ready` at `a0f4d97ce1` or later, with the suite at `25d31b46` or later.
- One fault of that base is known and being cured: loft in loft refuses every program that loads
  `lib/loft_ir/src/binds.loft` ("cannot pass both a collection and the place holding it to
  `binds_an_owner`").  Seven large tests in `selfhost/tests` fail by it; do not look into it.
- The same command fetches loft and the check tools of that base ready built (Linux x86_64).  Build none
  of them for the base; a tool is built only once you have changed what it is made of.
- At a conflict it stops with the list: solve those, `git add` them and run it again.  Not `main`: that
  branch is behind this one.

Where this file is newer on the branch `tuxedo-merger`, that one counts:
`git show origin/tuxedo-merger:doc/claude/plans/254-rust-out/PORT_WORK.md`.  How to read the results of
the checks: [LOFT_IN_LOFT_WORKFLOW.md](../../LOFT_IN_LOFT_WORKFLOW.md).

## Who takes what

Two hands work from this file, so each part has one name.  A part without your name is not yours, also
when it looks free; an issue is claimed first (`scripts/claim.py take <n>`), and one that is claimed is left.

| Order for `tuxedo-porter` | Part 13 | Why here |
|---|---|---|
| 3 | [The C writer's time](#3-the-c-writers-time) | a slow port is a fault of its own; pieces 1 and 2 may be done first, on their own |

Its Parts 10, 3, 1 and 11 are done on `tuxedo-porter` at `603d5a6bc8`; their text here changes when that is
joined.

`cloud-no-rust` has Parts 5 to 8: the package tool, the sandbox, the C runtime and the safeguards, with
the ledger of the tests inside `src/`.  Parts 0, 2, 4 and 9 are done but for what they name.

## Part 0 — The check says "pass" for a program the port refuses

`selfhost/bench/lil_check.py` treats a plain program of the older homes (`tests/scripts` and the suite's
`attic/`: a `main`, no `fn test_…`) in another way than the rest: `_is_legacy_plain`.  Its compiled half
starts from the image of the Rust front end, so its "pass" says nothing of `lil_elab` and `lil_middle`.
1,394 programs go that way (S3 in [README § The switch](README.md#the-switch--loft-in-loft-decides-the-rust-runs-beside-it)).

Done.  `_is_legacy_plain` is gone from `selfhost/bench/lil_check.py`: every plain `main` program now
elaborates and closes through `lil_elab` and `lil_middle` in the existing 24-file warm-up batches, runs
on both `lil_vm` and `cgen`, and compares its printed text and diagnostics with Rust's.

Running all 4,880 defined and attic programs through that path exposed no wrong printed answer, two
lifetime leaks, and seventeen refusals or diagnostic mismatches — all cured with cells under their rules:

- **Leaks**: short lambdas with hinted heap-carrying tuple returns (`reduce` over `(integer, text)` in
  `I-Map`, 6 text buffers) and cooperative `par_block` arm work stores (`C-Arms`, 3 stores).
- **Runtime / VM marshaling**: `store_load` sidecar `rekey` (`,order=1`) and `LOFT_UPGRADE` converting
  loads (`L-Sound`: `2237`, `golden-images-whole`).
- **Front-end refusals**: loop variable over a `const` scalar or text list (`Const-Value`); diverging
  `panic(…)` tail and mid-body `return` inside a diverging tail branch of a vector function (`F-Ret`,
  `C-Never`); null fallback of text `??` on pass 1 (`N-Coalesce`); constant tuple-literal destructuring
  into place targets (`T-Destruct`); function-value and `vector<fn(…)>` type arguments in generic
  monomorphs (`G-Mono`); `tuple_hint_type` unwrapping `__nullable<S>` on boxed tuple returns (`F-Ret`);
  value-comprehension constant-fill folding into the constant store (`H-ConstRecord`); and indexed
  element check before copy-of-droppable on generator vectors.
- **Diagnostic parity**: read-only `&tuple` advice and spare scalar `-> &T`; local view of a
  `?`-discharged call member; `const` parameter bits preserved across `if`/`match` arm joins; closure
  write to a loop view of a `const` record collection (`Const-Value`); suppressing duplicate `map`
  callback-writes error after `const-to-plain-parameter` (`Const-Value`); and continuing to
  `@FR-C-ParInput` after a `par` worker element-type mismatch (`C-ParInput`).

## Part 1 — The same C as Rust, byte for byte

Done for the checked (`emit-c` and `--form run`) C units: rows 1 to 5 of [C_DIFFERENCES.md](C_DIFFERENCES.md)
and the corpus causes outside the excluded list below now emit byte-for-byte identical C in both forms,
and every program that showed a cause passes both halves of the port (`lil_vm` and `cgen`) with the
same answer:

- **Row 1** (items 14, 13, 1, 11): `__lift_N` return-value variable numbering (`2957`), unparked text
  working temporaries inside `parallel` arms (`C-Arms`), whole-struct-enum update literals built in their
  own work-ref (`2728`), and `LOFT_UNPARK_AT_RETURN` on `ValueRecord` returns (`1993`).
- **Row 2**: linked-element slice-pattern rests read through `OpVectorRefNullable` (`loft_array_get`)
  instead of `OpGetVectorNullable` (`H-Stride`).
- **Row 3**: compound non-droppable vector literals in tuple literals take their owned `_tupcopy_N` copy
  (including boxed tuple tails before `tuple_member_copy_source` unwrapping), and tuple member copies run
  in a post-element loop after all tuple elements are elaborated (`153-p4`, `a-tuple-member`, `a-chain-exit`).
- **Row 4**: keyed collection formatting skips `keyed_type` layout on pass 1 so `__nullable<S>` numbers
  in schema order, and return-buffer `OpDatabase` reuse is gated on `record_fully_written_by_literal` (`2949`).
- **Row 5**: struct literals assigned to an ended loop or scalar binding elaborate apart (`dest = None`)
  before splitting the binding, and `cgen` registers `"vector"` in `b.types` when any compiled function
  reads a keyed collection local (`OpVarVector`, `C-Arms`).
- **Corpus (`3139c`)**: `elem_stride` and `vector_store` avoid pass-1 `content_type` struct layout on
  nested vectors, and `hold_member_of_temp` wraps non-record projections off `"Object"` literals in an
  `inline ref` work-ref (`L-CapOwn`).

Not part of this: item 8 (the table of type names, with the type numbers of @PLN253), items 9
and 10 (speed).  Item 7 (`--ship`) is built; it stays listed until the comparison has run in
that form.

## Part 2 — The port's interpreter reports a defect when it is asked to

A condition of the switch (S7, R21).

Done, and checked four ways.  Under `LOFT_STRICT_STORES` the interpreter names a use after free,
with where the store was made, freed and read, and a store left at the end; `LOFT_POISON` and the
other check flags arm the same reads as in the C.  `selfhost/bench/lil_loft.py` passes the flags to
the C compiler, and a stage that a signal ends says so.

- Five programs whose cure can be switched off fail on both of the port's backends with it off and
  pass with it on, with and without the switch.
- With a fault planted at 40 places the Rust's report found, the port answers as the Rust does at
  each: the same runs fail, and the same ones name the use after free.
- `selfhost/crt/tests/store.loft` holds the report itself.
- 900 programs of the suite under both switches showed no new defect of the port.

## Part 3 — The test runner does what the Rust wrappers do

Done.  All seven features of [runner-handoff.md](runner-handoff.md) run in `selfhost/bench/lil_check.py`,
`selfhost/bench/lil_loft.py test` (`--interpret` and `--native`), and the pure-Loft CLI runner
(`selfhost/src/lil_test_armed.loft`), and every closed row of
[test-ledger-closed.tsv](test-ledger-closed.tsv) is verified to pass on both halves of the port and to
fail when its defect is planted:

- `@ARMED` multi-run (`default`, switches, `!VAR` unsets, and `--ship`), `@ARMED_FAIL` (`--interpret-only`,
  `--ship`, expected diagnostic/fault text), `@FRESH_PROCESS`, `.stdout`, `.log.conf` (isolated from the
  compiling stages in `lil_front_driver.py`), and `.log.expected` companions.
- Frame headroom (`LOFT_HEADROOM_VERIFY=1`), strict index lints (`LOFT_LINT_STRICT_INDEX=1` and default-on
  `text-index-char-bound` with `LOFT_NO_STRICT_INDEX_TEXT=1`), keyed fast-path disables, and the
  interpreter text-buffer leak guard (`LOFT_TEXT_TIMELINE=fail` / `LOFT_LEAK_CHECK=1`, verified red under
  `LOFT_NO_LOOP_TEXT_HOME=1`).
- `store_lifetime_1523.rs::the_default_of_a_coalesce_has_one_owner` is armed on
  `tests/scripts/1523-a-displaced-free-asks-the-container-it-came-from.loft` alongside `default` and
  `LOFT_STRICT_STORES=1`.

## Part 4 — Programs the port accepts or answers wrong

Done: the port refuses each of the six in the Rust's words and at its place (loft-lang/loft#3033 to
loft-lang/loft#3037).  The cells are under `cells/rules/`: a lone brace, an escape or a number that
is none, a tuple a value reaches, a sub-rule that calls itself, a `!` after a space.

The reading found more of the same, cured with them:

- The port asked for a `;` between statements nowhere, where the Rust refuses a statement without
  one in 16 of 28 forms tried.  It took a void call after a plain `return` too.
- Nesting is counted where the parser descends: 700 `(` are refused at once, where the time doubled
  per level before.
- A slice bound to the vector it reads came out empty in the second round of a loop, with nothing
  said, for records, texts and vectors (`v = v[1..]`, `v = w[..len(v)]`); in a function that
  returns that vector it was refused.  It is made apart first, as the Rust does:
  `loft-suite/rules/collections/Slice-Value/a-slice-that-replaces-what-it-reads-keeps-its-elements.loft`.
- A vector `if` that answers a variable was refused everywhere but at a direct bind:
  `loft-suite/rules/binding/B-View/a-vector-if-that-answers-a-variable-is-read-in-every-position.loft`.
- A `vector<T>?` answered by a comprehension or by a bare call, and a nullable vector proven present
  and written into a field, were refused:
  `loft-suite/rules/calls/F-Ret/a-nullable-vector-answer-is-delivered-from-every-tail.loft`.
- A `match` whose arms discharge a call, a vector member of a discharged call, and an early `return`
  beside two calls that take a buffer were refused; the last kept `loft_ir::own` itself out.  A
  vector function whose whole body is a `panic(…)` still is:
  `loft-suite/rules/calls/F-Ret/an-early-return-beside-two-calls-that-take-a-buffer.loft`.
- A library was used without a `use` (`@FR-Disp-Trigger`) nowhere: `el_triggers.loft`,
  `el_auto_use.loft`, `selfhost/tests/triggers_test.loft`.
- A `use` was looked for in fewer places than the Rust looks in (`LOFT_LIB`, `~/.loft/lib` and the
  newest copy in the registry's cache were missing), and a package that asks for another loft was
  loaded all the same: `library_road` in `el_def_package.loft`, `loft_version.loft`.
- A chain of 700 `else if` is legal and ended the elaborator on its call stack; the stages now get
  256 MB of it.
- A closure answered by a call and stored in a struct field was accepted and crashed when it was called;
  one held in a variable was refused by another message:
  `loft-suite/rules/closures/L-Escape/a-closure-that-reaches-a-field-by-a-call-or-a-variable-is-refused.loft`.

Left: `lil_middle` copies a node's children at each level of such a chain
([README § Where the port's time goes](README.md#where-the-ports-time-goes)); and a write through
`place!` (`r.n! += 1`) is refused, its meaning not ruled.

`({ c = w[i]; c })!` on an absent element stops with `{ c = w[i]; c } is null` in Rust and with
`a value is null` in the port: a `!` on a block names the block's text.

Done as well: outside its file a library's `type Handle = integer` is no number (@C140,
`selfhost/src/abstract_alias.loft`, with its test).

## Part 5 — The port's package tool does what it says

From the ledger of the tests inside `src/` ([README § The registry and
installing](README.md#the-registry-and-installing)).  Done: a signature decides whether an index or
an advisory feed is used, and the lock and the index decide the bytes; a release is chosen by range,
yank, deprecation, prerelease, floor and declared break; an advisory refuses or warns, and `audit`
reads the feed; `pin` writes the lock the compiler reads, under the home the compiler reads; the
cache and the lock are replaced whole; a manifest is read in the shapes the Rust reads; `search`
finds a function by its name, in the index and in the standard library; an install writes the stubs of
a library's API; the same tree packs to the same bytes; `api`, `api-surface`, `compat`, `yank` and
`publish` do what the Rust's do; `loft layout accept` and `check` keep and compare a release's
`layout.lock`, `loft package` records it, and a compile warns of what a store would lose; `loft layout
upgrade` carries a store file of an earlier release across, by the program's `upgrade` routines; and a `use` nothing nearer answers installs the release it needs.
The code is `selfhost/src/lil_*.loft`, the tests are in `selfhost/tests/`, one file for each: they need
no Rust, no network and no real key.

| Order | What is left | State |
|---|---|---|
| 1 | `loft self-update` is not ported: it says so and answers 1; it needs the build's day first (row 2) | run |
| 2 | The port names its version by the month (`LOFT_VERSION`), and a package may need a day of that month (`loft = ">=2026.12.20261207"`): such a floor is taken as met until the port is stamped with its day | run |
| 3 | The prebuilt library artifacts of a release (`loft_auto_*`) are not used: they hold what the Rust compiles, and the port keeps no compiled libraries | read |

**Done when** each row is ported with a test that needs no Rust, and the package tool's rows in
`src-ledger-judged.tsv` read `covered`.

## Part 6 — Refusals the port does not give: the sandbox and the lexer

From the ledger of the tests inside `src/` ([README § The compiler
front](README.md#the-compiler-front)).  Done: a number that is none, a letter after a float, an
unknown escape; and of the sandbox that a script must end (no unproved `while`, no recursion, no
call that aborts), that its memory fits the profile's budget, that a profile may not allow the
library its own script stands in, the path selectors `?`, `**/x.loft` and `*.loft`, the fix each
refusal names, that a text grown by formatting (`t += "{i}"`) grows as one appended to does, and
`sandbox-check` with its report of the worst-case time and memory.  The cells are under `cells/rules/capabilities/`.
The list of library functions without a gate is held by `selfhost/tests/load_test.loft`.
A function of a package compiled in Rust needs no rule of its own: the port loads no such package, and one
in C (`#c`) is refused without `native_ffi`.

A value of another type at a place that is declared: the port took one as a function's last value, in
a `return`, in a write through a `&` parameter, as the member of a tuple and in an update literal
(`Z { z: v, ..h }`), where the Rust refuses it.  Both now refuse
(`el_convert::apart`, `tests/scripts/3150-a-keyed-field-refuses-a-value-of-another-type.loft`), and so
does the Rust in the two places it did not (loft#3150, loft#3151).
A tuple written whole through a `&(…)` link and a member read as a `boolean` were wrong in both
(loft#3161, loft#3162), and are cured in both.  What the port still refuses and the Rust takes: a `!`
on a tuple, and a record asked as a `boolean` in a field, a `??` or a `return`.

Nothing is left here but the check below.

**Done when** each is refused with the Rust's words and is a cell that needs no Rust.

## Part 7 — What only the Rust produces, and one path the port reads otherwise

From the ledger of the tests inside `src/` ([README § The C writer, JSON, file access and the
IR readers](README.md#the-c-writer-json-file-access-and-the-ir-readers)).

| Order | What | State |
|---|---|---|
| 1 | A source path with a backslash on a host where it is a name: `probes/src-ledger/backslash.sh` makes `weird\name.loft` and `weird/name.loft`; the Rust runs the first, the port the second | **done**: refused by the port on every host (`backslash_path.loft`, `selfhost/tests/backslash_path_test.loft`) |
| 2 | The TLS sources: the port is handed ready `tls_lines` that `src/c/mod.rs` fills; nothing else lists the BearSSL files or builds the archive | **done** (`cgen_tls.loft`, `lil_tls.loft`, `selfhost/tests/cgen_tls_test.loft`) |
| 3 | The wide ledger: `scripts/wide_ledger.py` and its Makefile targets read `LOFT_WIDE_LEDGER` output of the Rust binary | **done**: `scripts/wide_ledger.py --port` (`cgen_wide_ledger.loft`) |
| 4 | The `.loft` tests in `selfhost/tests/` are run by `tests/selfhost.rs` alone | **done**: `selfhost/bench/run_selfhost_tests.py` |
| 5 | Splitting into units left the two heading comments of the link directives behind (`cgen_units.loft`) | **done**, with the tests of `units.rs` and `split.rs` in `selfhost/tests/cgen_units_test.loft` and `cgen_split_test.loft` |
| 6 | The steer away from a `#superseded` function goes by bare name over the entry file and one fixed name; one declared in a library is not steered (`post_scope_lints.loft`) | **done** (`selfhost/tests/superseded_lib_test.loft`) |
| 7 | A JSON number of more than 399 bytes was cut before it was read, in every compiled program (loft#3081) | **done** in the C runtime: `loft-suite/attic/scripts/a-json-number-is-read-to-its-last-digit.loft` |
| 8 | The port could not compile its own C runtime: a function marked `#c_twin` was refused, where the Rust takes the C one in its place | **done** (`cgen_clibs::bind_twins`): `selfhost/crt/tests/store.loft` |
| 9 | What no loft program sees of the C runtime had no test but the Rust's (R17) | **begun**: `src/c/tests/`.  13 rows of the ledger are left, among them a record number or a copy past the end of a store (a release build does not check them), and what a program shows only on another machine |
| 10 | The tool took Windows for another system: it asked whether `path_sep()` is a backslash, and that is `/` everywhere, so no `.exe` name, no Windows triple | **done**: `crt::windows()`; nothing ran on Windows |
| 11 | The port's interpreter had no production mode: a panic, a failed assertion and a second free ended the run, and none was logged (@C66) | **written**, not yet run on the port: `selfhost/tests/production_test.loft` |
| 12 | A default that the program computes, met by a store of an older layout: the loaders that read page by page give a stored null the type's own value where the Rust refuses the load (loft#3148), and a whole load gives a variant's new field 0 (loft#3249).  The C writer and the type rows carry the fact (`DbField.computed`); the elaborator does not set it yet, nor does it make the function for a variant's field (`el_schema.loft`, `el_upgrade.loft`) | read |

**Done when** the rest of row 9 has its tests, and a running program is told of a `\` in a path
(R18; how is question 4 of [QUESTIONS.md](QUESTIONS.md)).

## Part 8 — The tool's safeguards the port does not have

From the last tranches of the ledger of the tests inside `src/` ([README § The rest of the
tool](README.md#the-rest-of-the-tool)).  The security rows first.  "In the source" means the
line was read here; the rest is the ledger pass's reading.  No row is open; what they left stands
below the table.

Done, each with a test that is red on its fault:

| Row | What holds now | Test |
|---|---|---|
| 1 | A kept binary or shared library is run only when it is a file of this user's that nobody else can write, no link, not setuid (`lil_kept_file`) | `selfhost/tests/kept_file_test.loft` |
| 3 | A `#c` signature is read in one place, `loft_ir::c_signature`, for the front end's check, the C writer and the interpreter.  What Rust refuses is refused in its words; `long` and `char` are the machine's own.  The interpreter takes back a text and a pointer and passes 32 arguments | `lib/loft_ir/tests/c_signature_test.loft`; `loft-suite/rules/calls/F-Code/a-c-signature-that-does-not-fit-its-declaration-is-refused.loft`, `what-a-c-function-answers-is-held-as-its-declaration-says.loft` |
| 7 | A package's C shim is built from all its sources, under a key over them and every header they include (`lil_shim`) | `selfhost/tests/shim_test.loft` |
| 8 | A standard library whose operators are not the interpreter's own, number for number, is refused before anything runs (`op_names`; the names are generated beside the bodies) | `lib/loft_vm/tests/op_names_test.loft` |
| 10 | A stored name with more `..` than there are directories names no file | `lib/loft_ir/tests/loft_ir_test.loft` |
| 12 | A sidecar cut off before its facts is refused, as Rust's interpreter refuses it; a compiled program read the image | `loft-suite/rules/structures/S-Gate/a-sidecar-that-is-not-one-refuses-its-image.loft` |
| 13 | A GET is asked again on 502, 503 and 504, three times in all.  A program started and forgotten is let go of once it ends, its exit code kept: 300 of them left 301 dead entries in the process table, in Rust's interpreter too | `lib/process/tests-unix/many.loft` |
| 14 | A program that serves can be swapped for its edited source: it is told where the source, the libraries and the tool are (`LOFT_LIVE_*`), the build it asks for says where it left the program (`LOFT_CHECK_ARTIFACT`), and one that cannot take over its world fails (`LOFT_CHECK_WORLD`).  The swap itself was not run on the port | `selfhost/tests/layout_test.loft` |
| 4 | A diagnostic is shown with its source line, a caret and a count of the errors, in colour on a terminal, or one line each with `--errors=compact`: the Rust's text on 42 programs.  A program that is run is no longer judged as a test file: its `@EXPECT_…` comments expect nothing, and denied warnings stop a `--check` and not a run | `selfhost/tests/diagnostics_text_test.loft` |
| 15 | A compiled program has the terminal: what it writes is seen as it writes it, and it reads what is typed.  The tool kept all of it until the program ended, and gave it no input.  A crash is named | `selfhost/crt/tests/crt.loft` |
| 11 | The lifetime report knows a re-mint through a key | `selfhost/tests/lifetime_report_test.loft` |
| 5 | A diagnostic says what to write instead, at the place it stands, and `loft fix` applies those edits alone; it guessed its own from the message.  On every program of the comparison: 74 fixes the same, none the Rust's alone, 2 the port's alone.  Codes the port does not raise bring none (`view-copied`, `walk-or-write` and 20 more) | `selfhost/tests/diagnostics_text_test.loft`; `probes/diag_compare.py --fixes` |
| 6 | A fault that ends an interpreted program is shown with its source line and the calls that led there; a call too many names the function it was for, and what to write instead (`lil_fault`) | `tests/error_messages/cases/` 17–28: the 11 that compile give the Rust's text |

**C packages.**  Row 7 was larger than read: no package with a C shim worked on the port, neither
interpreted ("not found in the process") nor compiled (undefined references), and `optional-libs` was
read under another spelling.  A program written with `--out` now carries the libraries its packages ship
and opens them from beside itself (`selfhost/tests/out_libraries_test.loft`).  An
installed optional library was absent to every compiled program, the Rust's too, when its package names a
second one (loft#3145); done in the C runtime.  One thing is left: on an Apple ARM machine the interpreter
passes a ninth and later argument in 8 bytes each, where that machine packs them (Rust:
`c_call::stack_image`).  Nothing here can run it.

**Not a gap** (C packages): the interpreter looks a symbol up in the first library that has it.  The Rust
does so on purpose (`c_libs::resolve`), and a linked program does too.

**Not a gap** (row 12): the sidecar's facts say whether a field may be null, and neither compiler
compares them, so an image is read as it is after `integer` became `integer?`.  Rust has the comparison,
but no running program gives it its input.  The byte order is written as little: no target is big-endian.

Done with Part 5: a package name is checked before it is joined into a path
(`lil_manifest::is_package_name`; `loft new ../x` wrote outside the directory), `loft new` makes the
whole package the Rust makes (`selfhost/tests/new_test.loft`), and `verify-self` reads the manifest a release carries,
`SHA256SUMS` — it looked for another name and found nothing to check on any release — refuses a path
that leaves the bundle, names an added or a shadowing standard library and asks the signed index
where the manifest is from (`selfhost/tests/verify_self_test.loft`).

The kept image of the standard library is named by the content of its sources and by the program
(`lil_library_image`), so an edited `default/` is read.

`--migrate-long` changes code only (`selfhost/tests/migrate_long_test.loft`).  A string's `{ … }`
hole is code to it; the Rust leaves the hole as it is and changes a string inside one.

`loft develop` and `loft cache status|prune` are ported (`selfhost/tests/develop_test.loft`, `cache_gc_test.loft`).

**Done when** each row has a test that needs no Rust and goes red on the fault.

## Part 9 — The lifetime report finds what the Rust's finds, and the inspector shows it

A condition of the switch (S7, R21).  Both compilers have the report, `LOFT_LIFETIME_CHECK=-`.

1. **The same faults** — holds, measured on `406ea2f6` with the patch: the
   port reports the 40 and is quiet at the 88, as the Rust is.  [plant.patch](probes/planted-free/plant.patch) adds a switch to both
   compilers, in a scratch copy and never in a commit: `LOFT_SABOTAGE_PLAIN_FREE=<function>` makes each
   guarded free of that function a plain one.  [sites.tsv](probes/planted-free/sites.tsv) has
   128 places and what the Rust's checker says at each: `reported` for 40, `quiet` for 88.
   A quiet place is not always a miss: the plain free often harms nothing.
2. **The rule the port lacked** — done: a re-mint through a key that ends the record the caller's
   store held (off with `LOFT_RECORDS_NO_KEYED_REMINT_ENDS`).
3. **The inspector** — done in both compilers: `introspect --show-ownership` prints the report's lines
   for the function it shows.

The 15 rows of `use_analysis.rs` have their tests in `selfhost/tests/lifetime_report_test.loft`.

**Done when** item 1 still reads so, the port has a test for each of the 15 rows of
`use_analysis.rs`, and both compilers' inspectors show the lines.

## Part 10 — Messages the port does not give

A program answers the same, and the user is told less.  The words, the place, the code and the fix are the
Rust's; `selfhost/src/post_scope_lints.loft`, `el_diag.loft` and the refusal's own file are where they go.
`probes/diag_compare.py` compares both compilers over a set of programs, `--fixes` with their edits.

| Order | What is missing | Seen |
|---|---|---|
| 8 | `drop_in` takes a range's lower bound for the held release, so it keeps a deprecated release that carries that very number (loft#3023) | read |

**Done when** each has a cell with the expected message, or a test in `selfhost/tests/`, that both
compilers pass.  Rows 6 to 8 stand in files of the package tool, where `cloud-no-rust` works too: claim
the issue first, or say in the offer that you take them.

## Part 11 — The register of known gaps is true

`selfhost/citations/src/` has 130 lines whose reason starts with "the port owes it" (`owed.pin`).  Several
are closed: in small programs the port now gives Rust's answer or Rust's words for the lines of @C114,
@C213, `loft#663`, `loft#1094` and `omitted-field-zero`.

Leave the lines of the build of a file alone (@PLN249, @PLN253) and of the store records: about 44.  For
each of the others write the smallest program that shows the gap and run both compilers.  Same: remove the
line and lower the pin (`python3 scripts/port_citations.py pin`), with the rule cited at the port's site.
Different: cure it, wrong answers and refusals first, then a warning whose neglect gives a wrong result,
then advice.  A line about a second operator table or another speed device of the interpreter stays, with
the word "speed" in its reason.

Done.  `selfhost/citations/owed.pin` is lowered to `75` on the merged tree (`126` -> `78` on `tuxedo-porter`,
plus the `loft#3177` rows closed on `2351980682`): 48 closed or newly cured register rows
are removed or pointed to their port keepers with the rules cited at their port sites (`@C182`, `@C63`,
`@C114`, `@C161`, `@C213`, `@F106`, `@F126`, `@FR-B-Copy`, `@FR-E-Truthy-1`, `@FR-F-Order`, `@FR-H-FreeNull`,
`@FR-I-Comp`, `@FR-I-Replace`, `@FR-L-Narrow-Enc`, `@FR-N-Coal`, `@FR-O-Buffer`, `@FR-O-ViewField`,
`@FR-R-ValueLocal`, `@FR-R-ValueRecord`, `@FR-R-WriteBack`, `DIAGNOSTICS.md`, `loft#663`, `loft#850`,
`loft#923`, `loft#926`, `loft#953`, `loft#989`, `loft#1003`, `loft#1094`, `loft#1227`, `loft#1593`,
`loft#1742`, `loft#1828`, `loft#1837`, `loft#1888`, `loft#2393`, `loft#2832`, and the guard rows of
`data.rs`, `parser/imports.rs` and `use_analysis.rs`).  Nine gaps found by probing were cured in the port:
split-variable copy-rule materialisation (`@FR-B-Copy`), forward-declared integer vector element width
adoption (`loft#663`), keyed collection element refusal on struct fields (`@C114`, `loft#923`), same-named
type declaration hints on `else` / block arm mismatches (`loft#1094`), checked-narrowing exemption on
`redundant-coalesce` (`loft#1593`), struct-literal `linked-group-double-fill` warning (`loft#926`),
receiver method hints on bare unknown function calls (`loft#850`), field-capture-without-body refusal and
cascade recovery after `is Variant` (`loft#1828`, `loft#989`), and source-order sorting of sandbox
capability refusals (`@FR-F-Order`).  The 75 remaining owed lines are the 54 per-file / store-records rows,
the 8 compile/interpreter speed rows (each naming `speed`), the row claimed elsewhere (`loft#3023`),
and 12 verified structural or advice rows (`@C153`, `tests/issues.rs`, `@C67`, `loft#1806`,
`api-copies-collection` / `api-redoes-per-field`, `loft#2227`, `@FR-Disp-World`, `loft#773`,
`@FR-R-InlineLeaf`, `RUN_BOUNDS.md`).

**Done when** each line left was run on both compilers, and says what a program shows.

## Part 12 — Commands that answer without doing the work, and the host tools

A command the port has by name only is worse than one it lacks: it ends well.  Found by reading each
command beside its Rust (2026-12-27); "read" is that and no more.  The host tools are step 3d of
[README § Phase ordering](README.md#phase-ordering).

| Order | What | State |
|---|---|---|
| 1 | `loft build` made the native program whatever it was asked: a target nobody declared, `html`, an asset step and a declared `[[test]]` were passed over in silence, and `loft check` ran `tests/` instead | **done**: `lil_build_plan.loft`, `selfhost/tests/build_plan_test.loft`; its words are the Rust's |
| 2 | `loft doc` wrote the lines of a source in a `<pre>`: no guides, no members, no installed package | **done**: `doc_page.loft` and `lil_doc.loft`, `selfhost/tests/doc_test.loft`; the pages of four packages are the Rust's byte for byte |
| 3 | A page (`--html`) was a shell of the port's own over the WASI module: text out only, with no canvas, wait, declared file or font, or check of what the module imports | **done**: `cgen_page.loft`, `lil_wasm.loft`, `lil_html.loft`, `lil_app_files.loft` and the page itself in `doc/loft-page.html.in`; `selfhost/tests/html_test.loft`. Five programs were run in Chromium beside the page the Rust makes of them, with equal output. To do: a page on threads, run |
| 4 | `loft debug` pauses nothing: `break` and `step` move a line number over the source | read |
| 5 | The REPL: 14 tests of `repl.rs` have no counterpart | read |
| 6 | A 32-bit device image is not looked through for 64-bit work (`esp_width64.rs`) | read |
| 7 | Android packaging ends before the signed package (`android.rs`) | read |
| 8 | `LOFT_PROFILE` on the port's interpreter (`profiler.rs`) | read |
| 9 | `gendoc`: the site from `doc_page.loft`, with the Run panel, the index, the print sheet and the PDF source | read |
| 10 | The language server and the debug adapter | read |

**Done when** each row has a test that needs no Rust, or a ruling that the feature goes, taken in the
Rust first.

## Part 13 — The finished parts on the current base, over every program

For `tuxedo-porter`, in this order.

### 1. Bring the branch to the named base

Done at `711e42591b` (and updated onto `a0f4d97ce1`): `2351980682` (suite `5aa6d82e`) merged into
`tuxedo-porter` with all nine conflicts resolved, `selfhost/citations/owed.pin` recomputed to `75` (`0`
citations left to judge), all four check tools (`lil_elab`, `lil_middle`, `lil_vm`, `cgen`) built, 31/31
verification programs passing both halves, and 5/5 Part 1 C-parity programs byte-for-byte `same` (`0` of
`718` functions differing).

### 2. Every program, not a sample

Done across all eight shards (`0/8` to `7/8`) of the corpus, the attic, and `emit_compare.py --sample 200`,
with **0 branch-only failures**:

- **Corpus (`lil_check.py --shard 0/8..7/8`)**: `3,819 / 3,824` pass both halves (`0/8`: 448/448,
  `1/8`: 469/469, `2/8`: 475/476, `3/8`: 514/514, `4/8`: 476/478, `5/8`: 454/454, `6/8`: 487/487,
  `7/8`: 496/498).  The 5 failing programs (`selfhost/tests/bodies.loft`, `fill_test.loft`, `run_test.loft`,
  `scope_check_test.loft`, `store_records_test.loft`) all fail on base `2351980682` as well (`0/5` passing
  on `2351980682`).
- **Attic (`lil_check.py --attic --shard 0/8..7/8`)**: `1,194 / 1,200` pass both halves (`0/8`: 165/166
  [1 known], `1/8`: 130/132, `2/8`: 148/148, `3/8`: 151/151, `4/8`: 142/143, `5/8`: 161/162, `6/8`: 132/133
  [1 known], `7/8`: 165/165).  All 4 unexpected failures (`562-ncc-owned-subject-consumers.loft`,
  `a-json-document-reads-and-refuses-the-same-on-every-backend.loft`,
  `c131-a-cast-to-a-variant-is-refused-where-it-cannot-keep-its-promise.loft`,
  `the-reference-par-refuses-the-two-shapes-it-warns-about.loft`) fail identically on base `2351980682`
  (`0/4` passing on `2351980682`).
- **C comparison (`emit_compare.py --sample 200 --shard 0/8..7/8`, `--merge`)**: of 177 C-emitting corpus
  programs (23 of 200 are refusal tests where neither side writes C), `125` are `same`, `50` differ, and
  `2` are written by one side only; `7,084` of `7,187` functions are the same (`103` differ).
  [C_DIFFERENCES.md](C_DIFFERENCES.md) updated with the new counts.

### 3. The C writer's time

That loft in loft is too slow is a fault in itself, cured like a wrong answer: a program is never left out
of the check for its time, and no limit is raised.  These three are yours.  Pieces 1 and 2 can start at
once, before the merge above: make them on commit `2351980682` itself, and push that small cut to
`refs/keep/porter-c-writer-time`, so that it can be joined without the rest of the branch.

| Piece | Where | What it does too often | Share of the C writer | State |
|---|---|---|---|---|
| 1 | `lib/loft_opt/src/opt_vr_fresh.loft`, `opt_vr_shape.loft`, `opt_vr_view.loft` | each `for k in kids(…)` copies every child three times; walk the arms of the `match` in place | 3.6 % | **done** (`c34890cbf9`): 607/607 shard `0/8` corpus programs byte-for-byte `same`; `store_records_test.loft` `cgen` processor time `220.45 s` -> `189.45 s` |
| 2 | `lib/loft_ir/src/own.loft`: `def_reaches`, `type_reaches` | goes through all definitions for each type to find its variants; an index from parent to children, made once | 1.5 % | **done** (`6b0eb0b7b0`, pushed to `refs/keep/porter-c-writer-time`): 607/607 shard `0/8` corpus programs byte-for-byte `same`; `store_records_test.loft` `cgen` processor time `189.45 s` -> `185.04 s` |
| 3 | `lib/loft_opt/src/opt_range.loft`: `call_range`, `statements_raw` | copies the statements of the callee | 1.5 % | waiting on upstream work in `opt_range.loft` |

Two things to leave as they are: the function `kids` in `opt_vr_shape.loft` stays, as `wl_walk` in
`opt_vr_facts.loft` still calls it; and `is_release_statement` and `place_ref_call_inner` in `own.loft`
have other work in hand.

Piece 3 waits: the same file has other work in hand, and its commit comes first.  Leave every other walk in
`lib/loft_cgen` and `lib/loft_opt` alone for the same reason.

**Done when** each piece writes the same C, byte for byte, over a shard of the corpus, with the
processor time of `store_records_test.loft` before and after in the commit text.  The check gives each step of a program 300 seconds.

### 4. No test is left out

Loft in loft is to be the next loft, so a test it does not run is a test loft does not have.  Two lists
name such tests, and both go to empty:

| Order | List | Programs | Why they are on it | State |
|---|---|---|---|---|
| 1 | `selfhost/bench/loft_in_loft.attic.fails.tsv` | `a-variant-compared-in-a-condition-keeps-its-body`, `the-lexer-decodes-an-escape-once` | the check does not name this repository's `lib/`, where `parser` and `lexer` are; with `--lib lib` the Rust runs both | **done** (`56176f099b`): `--lib <ROOT>/lib` passed for `/attic/` cells in `lil_check.py` and `elab_gate.py`; 2/2 pass both halves; list emptied and `MAX_LIL_ATTIC_FAILS = 0` locked in `tests/doc_hygiene.rs` |
| 2 | `SLOW_PROGRAMS` in `selfhost/bench/lil_check.py` | `load_test.loft`, `op_names_test.loft`, `lifetime_report_test.loft` | a step takes longer than its 300 seconds; `op_names_test` is refused as well, and `load_test` wants images that `tests/selfhost.rs` writes | **done** (`f9b00e78d9`): aligned `el_walk_places::walk_local_links` with `walk_replace::collect_local_links` (`TyRefVar` only), curing the spurious `@FR-I-Replace` refusal on `binds_an_owner`; all three pass both halves within 300 s per step (`load_test` slowest 107.6 s, `op_names_test` slowest 204.4 s, `lifetime_report_test` slowest 186.2 s); `SLOW_PROGRAMS` emptied and locked to `set()` in `lil_check_test.py` |

For the second list: profile the step that is slow, name the function before changing it, and say so in the
offer, as two hands work on the same tools.

**Done when** both lists are empty and the check refuses a new entry.

### 5. Four older programs the port answers otherwise

Done (`dc819112` in `loft-suite`): all four `attic/scripts` programs and their `rules/` cells pass both
halves (`lil_vm` and `cgen`) with byte-for-byte identical C on every C-emitting program (`0` of `148`
functions differing):

- `562-ncc-owned-subject-consumers.loft`: vector literal / comprehension / `ncr` blocks on the left of
  `??` (from `(mkv() ?? [1]) ?? [2]` right-associating to `mkv() ?? ([1] ?? [2])`) hold a view `__ncc_N`
  of their backing store (`el_ex_binary.loft`, `el_ex_null.loft`); guarded by
  `rules/heap/H-FreeTwice/a-vector-default-after-a-chain-in-brackets-is-released-once.loft`.
- `a-json-document-reads-and-refuses-the-same-on-every-backend.loft`: `test_an_errors_offset_is_in_bytes`
  aligned with `ec301a26e6` (`loft#3149`, character-counted `col 16` at byte 16, covered by
  `rules/types/D-Json/3149-the-column-and-caret-of-a-parse-error-count-characters.loft`).
- `c131-a-cast-to-a-variant-is-refused-where-it-cannot-keep-its-promise.loft`: aligned with `@FR-D-Enum`
  (`694f54aeb7`) using a non-terminating enum field for the no-default `as Dot` refusal, and added
  `rules/types/N-Cast/c131-a-cast-to-a-variant-is-refused-where-it-cannot-keep-its-promise.loft`.
- `the-reference-par-refuses-the-two-shapes-it-warns-about.loft`: `check_known_operand` skips compiler-made
  and already-defined bindings (`_p_b_par1` after an invalid `par` worker) so no cascade `Unknown variable`
  blocks peeling (`el_ex_vector.loft`); guarded by
  `rules/concurrency/C-Det/a-free-function-called-as-a-method-in-par-is-refused-once.loft`.

`bodies.loft`, `fill_test.loft` and `run_test.loft` in `selfhost/tests` stop on their time in the
elaborator and the middle step: other hands have those.

### 6. A link parameter appended to a list in a field

Done (`0a81b4bd` in `loft-suite`, `loft#3318`): `el_ex_into::record_item` peels `TyRefVar`,
`el_convert::convert_store` peels `TyRefVar` ahead of its variant/optional/tuple arms and unboxes
`__tuple<…>` link referents into `TyTuple`, and `el_ex_append::field_append` converts non-scalar items
through `convert_store` before refusing.  The issue's program emits byte-for-byte identical C (`0`
functions differing), and
`rules/binding/B-Ref-Uniform/3318-a-link-parameter-appended-or-listed-into-a-field-copies-its-referent.loft`
passes both halves across single- and multi-item `+=` / `=`, `sorted`, `index`, and `hash` fields and
locals, record literals, and `&Shape`, `&Circle`, `&vector<integer>`, `&(integer, integer)`, `&integer`,
and `&text` items (all `65` user functions identical; `3` `@PLN253` type-table index lines differ).  Filed
`loft#3338` for `needs_nullable_wrap` on `&Record` into `vector<Record?>`.

### 7. A library that is not found is looked up once

Done (`loft#3321`): `AutoInstallRun` in `src/install.rs` / `Parser` and `Kept` in
`selfhost/src/el_ask_registry.loft` / `selfhost/src/lil_auto_install.loft` read and verify `index.json`
once per run, refresh from the registry at most once on an unresolved `use`, share the verified index with
hint and manifest lookups (`seed_cached_index` in `src/registry_index.rs`, `el_ask_registry::index_text` in
`el_registry_hint.loft` and `el_manifest.loft`), and keep all printed diagnostics byte-for-byte identical:

- `loft --check --lib selfhost/src --lib lib selfhost/bench/lil_elab.loft`: `index.json` `O_RDONLY` opens
  `95` -> `1` (network refresh rewrites `46` -> `1`), wall time `84.47 s` -> `25.39 s` (`user 34.48 s` ->
  `22.22 s`, `sys 24.77 s` -> `2.13 s`), `0` diagnostic lines differing across `13,120` lines.
- Issue `#3321` 12-missing-`use` `x12.loft`: `index.json` `O_RDONLY` opens `24` -> `1` (fetches `12` ->
  `1`), wall time `8.76 s` -> `0.94 s`.
- Guarded by `tests/registry_e2e.rs::unresolved_uses_read_and_ask_the_registry_index_once_per_run` and
  `selfhost/tests/auto_install_test.loft::test_unresolved_libraries_read_and_ask_the_index_once_in_a_run`.

An issue goes by age: take the oldest one you hold first, and file what you find on the way without
claiming it, unless the same commit cures it.

## What others have in hand

Do not take these up: the type numbers and a file compiled alone (@PLN253) — with it the nine
programs of [per-file-handoff.md](../246-port-rule-citations/per-file-handoff.md), where a callee
placed from a header is trusted as a native: all nine still go wrong on `61df71c2` — the time of
`lil_elab` and `lil_middle`, the constant vectors and `inline`, the `--ship` form of
`emit_compare.py`, and the store that
`rules/ownership/O-Complete/a-place-answer-discharged-with-a-default-owns-nothing.loft` leaks on
the port's interpreter.

## How to hand it over

```bash
python3 scripts/integration.py update      # the base may have moved
python3 scripts/integration.py check       # what this branch changed, against the base
git push origin HEAD:tuxedo-porter
python3 scripts/integration.py offer --note "Part 0 row 1: …"     # names the loft and the suite commit
```

`offer` replaces the word "finished": the joins take only what is offered.  A suite commit goes to
`loft-lang/loft-suite` under a ref of your own (`refs/keep/porter-<what>`), and a cell joins the suite when
both compilers pass it.

One push per row or per few rows, each with the C comparison of its programs in the commit text
and `Contract: settled — …` or `strained — …`.
