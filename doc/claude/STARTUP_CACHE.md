<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# The startup cache

What loft caches between runs so a program starts without re-parsing, how to turn it off, and
how to tell a warm run from a cold one.  Part of measuring performance:
[PERFORMANCE.md](PERFORMANCE.md).

The whole-program startup cache skips ALL parsing — stdlib + lazily-`use`d
libs + user file — on warm runs by writing a binary bundle (content-addressed
`.store` + `.manifest`) to `$XDG_CACHE_HOME/loft/` (or `$HOME/.cache/loft/`).
It is on by default, for development builds too (@C133); `LOFT_NO_CACHE=1` turns it off.
Its record: [STARTUP_CACHE-history.md](STARTUP_CACHE-history.md).

## What is cached

The bundle contains the fully-parsed IR (`Data`) for the entire program prefix:
every `default/*.loft` file, every `use`-d library, and the user script.  It is
keyed on a drift manifest holding a SHA-256 of each parsed source's bytes
(`cache::file_hash`), so any source edit invalidates the cache automatically.  The manifest
also hashes the nearest `loft.toml` above each source and every file a `[c] shim` is compiled
from — its sources and the headers they include (`c_shim::compiled_files`): the bundle names
the shim its cold parse built, so a warm load after a shim edit would bind the old library.
It also names what decided which files those are: the governing lock and the releases on the
machine (`rlsd`, `resolution_scope::resolved_by`), and every place a `use` looked at before the
one that answered (`seen`, `resolution_inputs`), so a `lib/<name>.loft` or a package that comes to
lie earlier in the search is a miss.  A warm run asks the registry nothing: a release that no cold
run and no `loft install` has fetched is not seen by it, until the registry's index on the machine
is renewed.
Beside the parse, the manifest carries what the cold run SAID: its diagnostics (`diag`
lines, the scope pass's `advice[view-copied]` among them), replayed on a warm load so a
program reports the same on every run — the parser and the scope pass do not run on one.

## Default-on behaviour and the off switch

`cache::program_cache_enabled()` (`src/cache.rs`, @C133) has one rule: the cache is **on** —
for an installed `loft`, `cargo run`, `cargo test` and a binary under `target/` alike — unless
**`LOFT_NO_CACHE`** is set (non-empty), which turns it **off**: no bundle is read or written.

A development build is safe to cache because both cache keys fold in
`binary_signature_tag`: a rebuilt compiler never reads a bundle an earlier build wrote.  Two
cases no key can see need the switch:

- **Instrumenting the compiler without rebuilding it.**  A warm run replaces the parse, so a
  parser diagnostic stays silent.  With `LOFT_LOG` or `LOFT_IR` armed, a warm run says so on
  stderr and names `LOFT_NO_CACHE=1`.
- **Measuring a cold compile.**  A test or benchmark that runs the `loft` binary and times,
  counts or traces the parse sets `LOFT_NO_CACHE=1` itself, as `tests/dump_determinism.rs`
  does.  A test that parses in process (`Parser::parse_dir`, as `tests/frontend_counts.rs`
  does) never consults the cache.

## Programs whose libraries build native, or have dependencies (loft#1684)

A program that `use`s a library with an auto-native build — every registry library, by
default — is cached like any other: the bundle carries the functions' native marks, and the
manifest records the cdylibs they dispatch to (`alib`) and the context that marked them
(`actx`: `LOFT_NO_NATIVE_LIBS`, `LOFT_REQUIRE_NATIVE`, `LOFT_FORCE_NATIVE_BUILD_FAIL`,
`--html`), and where the unit of each interpreted library would be (`amis`).  A warm load needs
a matching context, every recorded cdylib on disk and no `amis` unit built since, else it is a
miss before anything is committed.  The key names the search path AS GIVEN: registering a
library's `[dependencies]` appends directories mid-parse (the registry root, a path dep's
parent), and a key taken after the parse was one no warm load computes.  Before both, `use
graphics;` alone re-parsed the program and its libraries on every launch — 1.19 s and 81 MB
against 0.11 s and 25 MB warm.  A cold run also verifies and parses the registry index once
per process instead of once per `use` lookup (six times for graphics).

**`LOFT_TRACE_WARM=1`** names the verdict of every warm load — `[warm] hit: <bundle>`, or the
gate that missed (no manifest at the computed path, a build signature or stdlib key that
differs, a changed source, a native-library context that differs, a recorded cdylib that is
gone) — and at a save, the search path the key used beside the one the parse ended with, and the
manifest written with the writer's process id (`[warm] saved …`).

## Is this run warm or cold?

| invocation | program cache | a rerun of an unchanged program |
|---|---|---|
| `loft prog.loft`, `target/release/loft prog.loft`, `cargo run -- prog.loft` | on | warm — no parsing at all |
| the first run after loft is rebuilt | on | cold — the build signature moved, so the key did |
| `LOFT_NO_CACHE=1 loft prog.loft` | off | full stdlib parse, every run |

**How to tell which you got, in one command.**  `LOFT_TIMING=1` prints
`parse_default=<n>ms`: a couple of ms is a warm bundle load, tens of ms is a cold
parse of `default/`.  It is the cheapest hit/miss check there is, and it works on
any build.

**`LOFT_TIMING=1` also reports the EXTERNAL build tools, with a reason each** (loft#1238).
An `--html` build shells out to `wasm-opt`; the report is per-invocation, slowest first, and
names WHY each ran:

```
[loft-build] --html: 1 external invocation(s), 0.18s total
[loft-build]      0.18s  wasm-opt  prog_opt.wasm  always runs — --asyncify is required for frame yield, not an optimisation
```

**`loft cache warm` builds that set up front, and `make ci` runs it** (loft#1238).  The cost
of a first build is unavoidable per artifact, but WHO pays it is not: left alone it lands on whichever test
reaches the artifact first, while the rest queue on the global build lock, and the charge shows
up as that test blowing a per-test deadline it has nothing to do with.  `loft cache warm --from
tests` builds them once, before the parallel section, with the same calls a test would make — so
the artifacts are stamped with the same key and every test afterwards takes the ordinary hit
path.  0.3–0.5 s once warm, and it never fails the caller: a package that cannot be warmed is
simply built by the test that needs it, exactly as before.

**Scope is the whole design of that command.**  The first version warmed every stale tree under
`~/.loft/build-cache/`, which on this box is 61 of 71 — generations belonging to OTHER loft
builds, none of which the run would touch — and was still going minutes later.  The set that
costs a test its budget is the INTERSECTION of two smaller ones: packages the corpus actually
`use`s, and trees already on disk under a previous key.  Neither alone is right — used-but-absent
is a first build no warming can avoid, and stale-but-unused is somebody else's cache.

**The lock is timed apart from the build on purpose.**  Under a parallel runner every
wasm-shaped process reaches `/tmp/loft-native-build.lock` at once after a loft rebuild, so a
single run's wall-clock can be almost entirely SOMEONE ELSE'S build.  Folding the two together
would name a tool for time it did not spend in this process.

Silent unless armed, and silent when nothing ran — a build that reused every artifact prints
no report at all.

**`LOFT_STDLIB_CACHE` is the narrower fallback, not an addition.**  It caches
`default/` only, and `main.rs` engages it **just when the program cache is off** —
so with the default it changes nothing, while beside `LOFT_NO_CACHE=1` it brings back
the stdlib half of the warm start alone.  A measurable win from setting it is
therefore itself a signal that the program cache was disabled.

**`loft test` engages it too, and there it pays per FILE** (loft#925).  A suite
builds one parser per test file — deliberately, so one file's definitions cannot
leak into the next — and each of those parsers used to re-parse `default/` from
scratch.  For a directory of N test files that is N cold stdlib parses of a
directory that provably did not change between them.  `src/test_runner.rs` now asks
`warm_load_stdlib` first and falls through to the cold parse on a miss, exactly as
`main.rs` does; on a 21-file synthetic that is 2.33 s → 1.86 s.  The control matters
for reading that number: before the change, setting `LOFT_STDLIB_CACHE=1` on a
`loft test` run did **nothing at all**, because the runner never called the API.

## The shared library base (loft#925)

The larger half was NOT that cache: a `use`d LIBRARY was loaded from source once
per test file — *twice* per file, because both parse passes re-run the use region,
`Data::reset` having cleared the loaded-library map between them.

**Measured before the fix** (best of 3, idle box; the generator is on loft#925).  A
package of M modules behind an aggregator, N test files that all `use` it, beside a
control package whose N test files `use` nothing:

| N (M = 25) | `use` | control |   | M (N = 20) | per file |
|---|---|---|---|---|---|
| 1 | 0.10 s | 0.03 s |   | 10 modules | 0.039 s |
| 5 | 0.35 s | 0.13 s |   | 25 modules | 0.065 s |
| 10 | 0.66 s | 0.23 s |   | 50 modules | 0.122 s |
| 20 | 1.36 s | 0.45 s |   | | |

Dead linear in N with **zero amortization** — marginal 0.068 s/file against the
control's 0.022 s/file — and the per-file cost proportional to library size, so a
suite paid the **product** of the two.  That is what made it superlinear in project
growth: a new module slowed every test file, a new test file re-paid for every module.

**What it does now.**  Files are grouped by their leading `use` region *verbatim* —
the text, not an interpretation of it, so the parser stays the authority on what
those lines mean and a shared key is a shared library set by construction.  The
second file of a group triggers one parse of that region alone (`Parser::parse_as`,
the whole-program path fed a string instead of a file), and every file in the group
then starts from a copy of it: `Data` cloned, the schema re-installed, plus the
`use`-path and native-registration state a `use` would have produced.  `Data`
carries a `preloaded_uses` map that `reset` re-seeds, which is the one mechanism
that makes a `use` of an already-loaded library a no-op instead of a file read.

**After** (same box, same generator):

| N (M = 25) | before | after |   | M (N = 20) | before | after |
|---|---|---|---|---|---|---|
| 1 | 0.07 s | 0.06 s |   | 10 modules | 0.80 s | 0.23 s |
| 20 | 1.32 s | 0.43 s |   | 25 modules | 1.32 s | 0.43 s |
| 40 | 2.68 s | 0.74 s |   | 50 modules | 2.44 s | 0.81 s |

The marginal per-file cost drops from 0.068 s to 0.0155 s and stops tracking the
library — 3.0× at 25 modules, 3.6× at 40 files.  On the consumer that reported it
(dryopea: 81 test files, 1161 tests, one group) the suite went **238 s → 209 s**,
i.e. the ~31 s the issue predicted, with byte-identical output.

Three decisions are load-bearing and easy to undo by accident:

- **A group of one gets no base.**  The base is built when a SECOND file asks for
  the same region; before that the file parses exactly as it always did.  Building
  eagerly doubled `loft test <one-file>` (0.07 s → 0.13 s) — the tight inner loop of
  development, and a group of one by definition.
- **A seeded file skips the stdlib warm load.**  The base already holds the stdlib,
  so loading the bundle per file only decoded it for `seed_from` to discard —
  that redundant decode was most of what a seeded file still paid (it is the
  difference between the 3.0× above and the 1.5× without it).
- **A leading `#cwd` is part of the region, not a reason to refuse one.**  All 81
  of dryopea's test files open with it; a scanner that gave up there measured
  perfectly on the synthetic and saved the reporting consumer nothing.

`LOFT_NO_TEST_BASE=1` turns the sharing off — the control half of an A/B on one
binary, and what the equivalence guard in `tests/test_base_equivalence.rs` compares
against.  `LOFT_TEST_BASE_REPORT=1` says on stderr which regions got a shared base,
which is how that guard knows it is not comparing a run to itself.

Not covered, and still open: repeated `loft test <one-file>` invocations, which
need a keyed on-disk bundle whose key covers every library source plus the resolved
dependency graph (loft#930 is the reminder of what an incomplete key costs).

Two things had made this un-reproducible outside the reporting consumer, both worth
knowing when cutting a suite-shaped benchmark: `loft test` refuses multiple file
arguments (loft#916 — the suite form is a DIRECTORY, which only became nameable when
`resolve_test_target` stopped appending `.loft` to one), and a package needs
`[library] entry = …` or its own `src/` is not a library its tests can `use`.

## Invalidation

`build_signature()` folds together:

- The cache-format version constant, the loft version, git HEAD (`BUILD_ID`), the target and
  the features the binary was built with.
- The build's identity (`build_identity_tag()`): the content hash of the sources the compiler
  was built from, its flags, and whether debug assertions are compiled in.  `BUILD_ID` does
  not change across uncommitted edits, so this is what makes an *uncommitted* compiler rebuild
  invalidate bundles.  Every binary of one build answers the same, so the loft binary and each
  test binary share one stdlib image.

**A manifest validates only the image it was written with** (`@FR-S-Pair`).  Its
`bfid` line is the identity of that image (`cache::file_identity`: length, birth time, inode —
read off the writer's temp file before the rename; the modification time is the eviction clock
`touch_now` moves, so it is no identity), and a warm load whose image is another is a miss.
Several runs write one slot — the key holds no tier or mode, so a plain and a `--ship` emit of
one file share it — and each renames its image and then its manifest; two at once could leave
one's image beside the other's manifest, which validated, and the run read the other tier's
program.  `LOFT_NO_BUNDLE_IDENTITY=1` takes any image beside a valid manifest again: the bisect
step for a warm run that answers like another build's.  Both it and `LOFT_TRACE_WARM` are inert
(`cache::INERT_ENV`): they decide which image a load may take, or only report it, so a traced
run reads the slot the untraced one does.

## Eviction

`cache::prune_program_cache()` is called after each cold save.  It evicts the
oldest `(.store + .manifest)` pairs until the cache directory is under
`LOFT_CACHE_MAX_MB` (default **512 MiB**).

## Does a warm run answer as a cold one?  `make warm-diff`

Nothing under cargo exercises the cache (the corpus runner parses in process), so a warm
run that differs from a cold one is a user's to find.  `scripts/warm_diff.sh` runs every
corpus file (`tests/scripts`, `tests/docs`, `examples`) through five lanes in a private
cache seeded with the stdlib caches — `ref` (`LOFT_NO_CACHE=1`), `prime` (the cold save),
`warm` (the bundle load), and under `LOFT_CODEGEN_STORE=1` `sprime` (cold, codegen from a
materialised store) and `skel` (the skeleton load) — and compares each lane's exit code,
stdout and stderr with `ref`.  One line per differing file names the lanes; a file where
every lane differs is nondeterministic (a clock, a pid in its output) and reported apart,
and the differing outputs stay under the directory the verdict names.  A report, by hand,
after a change to the bundle, the manifest, the scope pass or what a run prints before its
first statement; exit 0 only when every deterministic file agrees.  The `skel` lane reads
the whole `Data` from the mapped store and takes only the generated body from it: codegen's
decisions about OTHER definitions — a call's dispatch, a callee's return ownership — read
those definitions' bodies, so a load that leaves them empty answers wrong (measured over 76
corpus files).  The body-less skeleton stays a timing measurement (`read_data_skeleton`),
not codegen's input.

`scripts/warm_diff.sh --emit --corpus ../loft-suite/rules` asks it of the compiler alone: the C that
`--native-emit` writes for each cell with no cache, and with only the standard library cached,
equal byte for byte.  No program runs.  A fact about a library function that the image does not
hold, or a last step that one of the two paths into an instance lacks, shows in every program that
depends on it, where a run shows it only if the answer changes.  The census job of
`ready-checks.yml` runs it over the whole language suite.

## See also — the startup-cache design

Full design, E1/E2/E3 arc, and the zero-copy follow-up: see
[`plans/11-data-as-store/README.md`](plans/11-data-as-store/README.md).

---
