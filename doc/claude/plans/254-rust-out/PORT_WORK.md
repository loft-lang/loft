# The port's next work, in order

One list for whoever works on the port, so a part can be taken at once.  A part is done when it
is pushed; take the parts in this order, and inside a part the rows in theirs.  Remove a row in
the commit that ends it.  The goal behind all of it is [README § The switch](README.md).

**Before you start:** merge `origin/integration-ready` (`python3 scripts/integration.py update`;
never a rebase); it fetches loft and the check tools of that branch ready built
([DEVELOPMENT.md § The integration branch](../../DEVELOPMENT.md#the-integration-branch)).  Where
this file is newer on the branch `tuxedo-merger`, that one counts:
`git fetch origin && git show origin/tuxedo-merger:doc/claude/plans/254-rust-out/PORT_WORK.md`.
How to read the results of its checks:
[LOFT_IN_LOFT_WORKFLOW.md](../../LOFT_IN_LOFT_WORKFLOW.md).

## Part 0 — Programs that Rust runs and loft in loft does not

Rust is right on both backends for each.  The first one answers wrong and says nothing, so it
comes before everything else.  Each ends with a suite cell: the suite does not guard them yet.

| Order | Program | Loft in loft |
|---|---|---|
| 1 | in a loop, `v = if i == 2 { if c { break; } else { null } } else { mk(2) }` with `v: Res?` | drops the `break`: null where Rust answers 2 |
| 2 | `q = &v; q = if c { q } else { mk(3) }` | refuses an `if` arm that is itself a link |
| 3 | `a[0]! = <value>` | refuses the target |

## Part 1 — The same C as Rust, byte for byte

[C_DIFFERENCES.md](C_DIFFERENCES.md) has each cause with its smallest program.  In this order:

| Order | Item there | Why here |
|---|---|---|
| 1 | 14, "a reference expected, a Void found" | a correct program is refused |
| 2 | 1, other hidden variables | the most programs |
| 3 | 2, a default argument that calls a method | one missing lookup |
| 4 | 3, dispatch on an enum with a text answer | one buffer more in Rust |
| 5 | 5, a removal through a field | reads the element twice |
| 6 | 6, `d += e + [len(d)]` on a return buffer | other statements, not only other names |
| 7 | 4, an index or a field read written another way | |
| 8 | 11, 12 and 13 | the same answer already, only the text differs |

One difference in the IR has no program with other C yet: the work variable of `param_install`
names no source (`q`) in its deps here and is hoisted; Rust does neither.  Take it with row 2.

Not part of this: item 8 (the table of type names, with the type numbers of @PLN253), items 9
and 10 (speed).  Item 7 (`--ship`) is built; it stays listed until the comparison has run in
that form.

The comparison of `a214a43c2b` had 237 of 3611 functions with other C.  The programs with the
most of them, to see what a cause is worth:

| Program | Functions that differ |
|---|---|
| `tests/scripts/164-view-field.loft` | 43 of 139 |
| `tests/scripts/a-decoded-value-is-read-at-its-position.loft` | 41 of 125, and 40 that only loft in loft writes |
| `tests/scripts/164-element-place.loft` | 33 of 97 |
| `tests/scripts/1990-a-nullable-result-that-joins-a-dense-leaf-returns-in-registers.loft` | 30 of 78 |
| `rules/binding/B-Scope/1700c-a-later-bind-splits-where-pass-one-cannot-type-the-ended-binding.loft` | 11 of 43 |
| `rules/ownership/O-Buffer/1618-a-returned-nullable-vector-local-is-delivered.loft` | 8 of 41 |
| `rules/calls/F-Default/1758-a-text-tuple-default-answers-what-its-argument-would.loft` | 8 of 45 |

```bash
scripts/emit_compare.py --out DIR PROG.loft               # emit-c; DIR/<nr>-<program>.diff
scripts/emit_compare.py --form run --out DIR PROG.loft    # the C that a run compiles
```

**Done when** both forms say "same" for the programs of a row, and the program that showed the
cause runs with the same answer on both of the port's backends.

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

[runner-handoff.md](runner-handoff.md) has the seven features and the 31 Rust tests that wait on
them.  Feature 1 is there but for the switches its table still names, and two of the three
programs of feature 4 assert their answers.  Next: 3 (one file run several ways, the `--ship` tier
among them), 2 (a leak of a text buffer), 5, 6 and 7.

**Done when** the equivalent of a row fails on a build with its defect.  Mark the row in
[test-ledger-closed.tsv](test-ledger-closed.tsv).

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
  `tests/scripts/a-closure-that-reaches-a-field-by-a-call-or-a-variable-is-refused.loft`.

Left: `lil_middle` copies a node's children at each level of such a chain
([README § Where the port's time goes](README.md#where-the-ports-time-goes)); and a write through
`place!` (`r.n! += 1`) is refused, its meaning not ruled.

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

## Part 10 — Commands that answer without doing the work, and the host tools

A command the port has by name only is worse than one it lacks: it ends well.  Found by reading each
command beside its Rust (2026-12-27); "read" is that and no more.  The host tools are step 3d of
[README § Phase ordering](README.md#phase-ordering).

| Order | What | State |
|---|---|---|
| 1 | `loft build` made the native program whatever it was asked: a target nobody declared, `html`, an asset step and a declared `[[test]]` were passed over in silence, and `loft check` ran `tests/` instead | **done**: `lil_build_plan.loft`, `selfhost/tests/build_plan_test.loft`; its words are the Rust's |
| 2 | `loft doc` wrote the lines of a source in a `<pre>`: no guides, no members, no installed package | **done**: `doc_page.loft` and `lil_doc.loft`, `selfhost/tests/doc_test.loft`; the pages of four packages are the Rust's byte for byte |
| 3 | A page (`--html`) was a shell of the port's own over the WASI module: text out only, with no canvas, wait, declared file or font, or check of what the module imports | **done**: `cgen_page.loft`, `lil_wasm.loft`, `lil_html.loft`, `lil_app_files.loft` and the page itself in `doc/loft-page.html.in`; `selfhost/tests/html_test.loft`. Five programs were run in Chromium beside the page the Rust makes of them, with equal output. To do: a page on threads, run |
| 4 | `loft debug` paused nothing: `break` and `step` moved a line number over the source | **written**, its test passes on the Rust; to run on the port: `lil_debug.loft`, `lil_frame.loft`, `lil_literal.loft`, `selfhost/tests/debug_test.loft`. `--rpc` and stepping back are row 10, `--serve` is row 15; `--native` is not carried, as the debugger interprets every routine |
| 5 | The prompt ran every earlier statement again with each input, so what it printed was printed again; no completion, no editor, and a piped session was kept as if it were typed | **written**, its test passes on the Rust; to run on the port: `lil_session.loft` (on the debugger of row 4), `lil_line.loft`, `lil_complete.loft`, `selfhost/tests/repl_test.loft`, `prompt_line_test.loft`. To do: `:features`, `:libs`, `:api`, `:ops` and `:doc`, with row 9's catalogue |
| 6 | The Tanmatsu app: no entry, no board parts, no files, and a 32-bit image was not looked through for 64-bit work (`esp_width64.rs`) | **written**, its test passes on the Rust; to run on the port: `lil_esp.loft`, `lil_width64.loft`, `cgen_device.loft`, `selfhost/tests/esp_test.loft`, `width64_test.loft`, over a stand-in ESP-IDF |
| 7 | Android packaging ended before the signed package (`android.rs`) | **written**, its test passes on the Rust; to run on the port: `lil_android.loft`, `selfhost/tests/android_test.loft`, over a stand-in NDK, SDK and JDK. To do: a library whose `[native] component` is built for the device (`libloft_net`), which is refused by name; a build with a real NDK (`tests/android_target.rs`) |
| 8 | `LOFT_PROFILE` on the port's interpreter (`profiler.rs`) | **written**, its test passes on the Rust; to run on the port: `lil_profile.loft`, `selfhost/tests/profile_test.loft`. Not carried: question 26; the arms of a `par` are not sampled |
| 9 | `gendoc`: the site and the reference document | **done**: `selfhost/front/gendoc.loft` over `site.loft`, `site_std.loft`, `site_libs.loft`, `site_pages.loft` and `site_typst.loft`; `selfhost/tests/site_test.loft`. The 227 files it writes on this checkout are the Rust's byte for byte. The Rust stays the one that writes `doc/` until the switch: `make doc`, `scripts/` and the text of `tests/doc_hygiene.rs` name its command. Left for the prompt: the catalogue of features (`doc_catalogue.rs`, `doc_construct.rs`, `doc_site.rs`) |
| 10 | The language server and the debug adapter: no `loft-lsp`, no `loft-dap`, no `loft debug --rpc` | **written**, their tests pass on the Rust; to run on the port: `loft lsp` (`lang_server.loft` and the `lang_*` files, `selfhost/tests/lang_server_test.loft`), `loft debug --rpc` and `loft dap` (`lil_rpc.loft`, `lil_dap.loft`, `lil_wire.loft`, `selfhost/tests/debug_wire_test.loft`). Stepping back keeps a copy of the process for each stop, which Windows has no call for: it is not offered there. To do: the names `loft-lsp` and `loft-dap` for an editor that asks for a program |
| 11 | `loft-keygen`: a key for the registry, a signature made and asked after | **done**: `selfhost/front/keygen.loft` over `lil_keygen.loft`; `selfhost/tests/keygen_test.loft`, and `integrity_test.loft` holds the signature to RFC 8032. Each tool takes the other's signature |
| 12 | `loft-components`: the C libraries that ship beside the program | open. The port links them itself (`lil_c_driver.loft`); what is left is a command for `make install` |
| 13 | The port had never compiled its own standard library: its image came from the Rust. It refused `01_code.loft` at the first line, and past that lost an overload, a seek, every operator's number and every capability | **written**: `lil_library_image::made`; to run as the image of every test. Compared field by field with the Rust's image |
| 14 | A store kept by a program of another version: no version was written, no floor asked, no `upgrade` routine called | **written**; to run on the port: `lil_layout_base.loft`, `el_upgrade.loft`, the runtime's `crt.c` |
| 15 | `loft debug --serve`, the debugger in a browser (`serve.rs`): needs a listening socket in the port's runtime, and its game panel the live channel of a running program | open |
| 16 | `loft fmt` cut the spaces at a line's end and called that formatted; `--check` passed what the Rust refuses | **written**; to run on the port: the port takes the package `tools/fmt`, the one the Rust runs, so there is one formatter (@PLN247 works on it); `selfhost/tests/fmt_test.loft` |

**Done when** each row has a test that needs no Rust, or a ruling that the feature goes, taken in the
Rust first.

## What others have in hand

Do not take these up: the type numbers and a file compiled alone (@PLN253) — with it the nine
programs of [per-file-handoff.md](../246-port-rule-citations/per-file-handoff.md), where a callee
placed from a header is trusted as a native: all nine still go wrong on `61df71c2` — the time of
`lil_elab` and `lil_middle`, the constant vectors and `inline`, the `--ship` form of
`emit_compare.py`, and the store that
`rules/ownership/O-Complete/a-place-answer-discharged-with-a-default-owns-nothing.loft` leaks on
the port's interpreter.

## How to hand it over

One push per row or per few rows, each with the C comparison of its programs in the commit text
and `Contract: settled — …` or `strained — …`.  Say which commit is finished; only a commit
named finished is joined.
