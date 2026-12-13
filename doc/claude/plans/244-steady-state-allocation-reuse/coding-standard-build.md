<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN244 — the coding standard: the build

**Status: steps 0–3 and 6 built (the markers parse, `@FR-F-Mark`, @C199; the census, `LOFT_CS_CENSUS`; a long routine is warned, `@FR-F-Long`; a loop with no end of its own is warned and `#bound` is checked, `@FR-F-Ends`, `@FR-F-Bound`; a dropped result is warned, `@FR-F-Unread`, @C201); step 7 next.**  What is built is ruled in
[coding-standard.md](coding-standard.md) (owner, 2026-12-11).  The sites are anchors found
by a `grep` on `tuxedo-main-next` at `d82d3e7b`, not a read diff: each step starts by
opening them.  This work wants a plan issue of its own; until one is filed these steps live
here.

- [What is built](#what-is-built)
- [How every step is done](#how-every-step-is-done)
- [The steps](#the-steps)
- [Order](#order)
- [Documentation](#documentation)

## What is built

| Id | The sentence | Rule |
|---|---|---|
| CS-1 | A routine that may call itself says `#recursive "<what bounds the depth>"`, or `#recursive unbounded "<why>"` | 1 |
| CS-2 | A loop with no end of its own says `#ends "<why>"`, `#bound <expression>` (checked) or `#endless "<why>"`; a `for` that ends says nothing | 2, 5 |
| CS-3 | A routine is measured for what it claims once warm, or says `#unmeasured "<why>"`; one measured to claim says `#allocates "<what keeps it safe>"` | 3 |
| CS-4 | A routine over 100 lines says `#long "<why>"` | 4 |
| CS-5 | A record or collection parameter its routine never writes says `const` | 6 |
| CS-6 | A call's result is used, or dropped with `_ = …` | 7 |
| CS-7 | A function type lists what the function it holds may do; a plain one only computes | 9 |
| CS-8 | Warnings are denied wherever our loft code is built; one named warning may be switched off by a user's project and by nothing else | 10 |
| CS-9 | The C that stays hand-written says its target on a conditional and its reason on a variadic or multi-line macro | 8 |

Each missing marker, each marker with no text and each marker on a routine that no longer
deviates is a `warning`.

## How every step is done

- **Count before gate.**  A step that adds a warning first lands it as a count
  (`LOFT_CS_CENSUS=1`, no answer changed), run over `lib/`, `selfhost/`, the libraries and
  copies of the projects, the way @PLN236's census ran
  (`../236-feature-crossings/probes/value-or-place/census_run.sh`).  The count is written
  into [coding-standard.md § What was found](coding-standard.md#what-was-found); then our
  own sources are cleaned; then the warning gates.
- **Both generators.**  A marker and a warning land in the Rust compiler and in `selfhost/`
  together, checked with `selfhost/bench/lil_check.py`.
- **A diagnostic says what the program expresses**, and names the marker or the word that
  clears it; its cure is run before the message ships.
- **A switch.**  Each new diagnostic has its `LOFT_NO_*` switch (DIAGNOSTICS.md § Switching
  a diagnostic off).
- **A marker is surface.**  Each lands with its formal sentence, its `@C` id and a falsified
  guard, and the PR carries `freeze:broken` where a program that compiled is now warned in
  a gated build.

## The steps

`Verify` is what goes red if the step is done wrong.

| Step | What | Sites (Rust; selfhost) | Verify | Size |
|---|---|---|---|---|
| **0 — the markers parse** ✅ | `#recursive`, `#long`, `#unmeasured`, `#allocates` above a routine; `#ends`, `#bound`, `#endless` above a loop.  Kept on the definition and on the loop node; they change no answer yet.  A marker in a place it does not belong, and one with no text where text is asked, are refused | `parser/mod.rs:3125` (*Unknown file directive*), `build_phase.rs:40` and `test_runner.rs:433` (how `#native` and `#test` are read), `parser/expressions.rs:1835` (`parse_while`), `parser/collections.rs:5520` (`parse_for`); the self-host's lexer and `el_*` statement parse | a cell per marker in each position compiles and answers as without it; `x#break` and `e#index` beside a marked loop still parse; `introspect` of an unmarked corpus program is byte-identical before and after | S |
| **1 — the count** ✅ | One census run of every deviation the later steps warn of: routines in a call cycle (a call through a function value counted as *may call anything*), loops with no end of their own, routines over 100 lines, read-only record parameters without `const`, dropped results, parameters and fields of function type | the call graph the tail-call lint already walks (`parser/generics.rs:2773`), `parser/advice.rs:122` (where `function-complexity` counts a routine at parse), `variables/mod.rs` (the write tracker `never-read` reads), `parser/places.rs:903` | each count against the text counts of coding-standard.md, which are floors or reading aids: 729 `while`, 321 routines over 100 lines, about 83 function-typed declarations; every site a reader opens is a real one | S–M |
| **2 — a long routine** (CS-4) ✅ | A loft routine over 100 lines without `#long` is warned; with it and no longer over, warned as stale | `parser/advice.rs` beside `function-complexity`; `post_scope_lints.loft` | a 101-line routine warns, 100 does not, `#long` clears it, `#long` on a short routine warns; `lib/` and `selfhost/` clean under `LOFT_DENY_WARNINGS=1` after 321 routines are split or marked | S, and the cleaning M |
| **3 — a loop with no end of its own** (CS-2) | `while`, an open range, a custom iterator and a `for` over what its body can grow, without `#ends`, `#bound` or `#endless`, are warned.  `#bound e` evaluates `e` once at entry and counts rounds: past it, a development run halts and names the loop, `--production` logs and goes on, a ship build carries no check | `parser/expressions.rs::parse_while`, `parser/collections.rs::parse_for`, `scopes/view_walk.rs` (which already knows a body that grows its collection), the `assert` lowering for the halt-or-log (`parser/control.rs:15696`); `el_*`, `scope_check.loft` | cells: each loop kind unmarked warns, marked does not; a `#bound 3` loop that runs four rounds halts in `--interpret` and `--native`, logs under `--production`, and a `--ship` build runs on; a `for` that ends draws nothing; the C the backend emits for a `#bound` loop in ship is byte-identical to the unmarked loop's | M, and the cleaning M (729 loops) |
| **3d — a loop that checks its progress** (CS-2, owner; @C203) | **Built.**  A marker that only names a reason makes no loop safer; one the program checks does.  `#decreases e` is a progress assertion: an integer measure read where each round starts, which must be at least 0 and below its value the round before, or a development run halts and names the loop (`--production` logs).  It proves the loop ends, where `#bound` only counts.  A shipped build pays nothing for any loop marker (owner): its C is the unmarked loop's, a marker's expression lowered to an assertion that @C202 strips (kept only for an effect).  A loop invariant is an `assert` that starts the body: checked every round, free when shipped, so it gets no marker of its own.  A `while` the compiler proves ends needs no marker, and one over it is stale: one integer counter stepped by a positive constant toward a literal or a variable the body never writes, by a statement of the body itself, with no `continue` in the body and nothing written in the condition (`sandbox::while_is_bounded`, whose `continue` and `&`-argument holes this closed).  `#ends "<why>"` narrows to ends the program cannot state (a worklist, a fixpoint, a walk down a finite tree, input exhausted), and every `inherited` one is converted: each open loop of the repository, its libraries and the suite carries a measure read against its body or a reason naming what ends it (`scripts/loop_marks.py stale` / `measure`; only the plan probe records keep theirs).  A cursor `match`'s sub-rule takes no `#decreases`: its check is an `assert`, which `@FR-WF-Pure` refuses there | `parser/expressions.rs::parse_while` (the proof after the body), `parser/mod.rs::loop_decreases_check` / `loop_mark_shipped`, `sandbox.rs`; `el_loop_walk.loft::while_counted`, `el_ex_assign.loft::decreases_check`, `loft_syntax` | suite `F-Decreases/` (falls, halts, refused) and `F-Counted/` (quiet, stale), both halves of the self-host; `tests/panic_halts_both_backends.rs`: the shipped C equals the unmarked loops' (falsified), a measure's effect kept, `--production` logs and goes on; the count of `#ends "inherited"` | M |
| **3e — a shipped build carries no assertion** (CS-5, CS-2; owner; @C202) | **Built.**  The standard may require an assertion only where it costs a shipped build nothing, so under `--ship` an `assert`, a field's `assert`, and a call of an assertion helper (a function answering nothing that is assertions once they are gone: `assert_eq`, `assert_ne`, a user's checker, matched through its generic instances) compile to nothing when nothing they evaluate has an effect, with the work buffers the parser reserved for them.  A condition with an effect keeps its evaluation and loses the halt, and a helper call with an effectful argument stays, so a shipped build answers as the program with its assertions deleted; no warning is needed.  A development or test run halts, `--production` logs and goes on (@C66).  Safe because an assertion's `@FR-N-Guard` facts move no check: the C for an index, a divide and a field read behind a proving assertion is the same checked call as without it.  An effect: a call whose gate updates or appends (`@FR-Cap-Safe`), a C binding or another library's ungated native, a write to a store the condition did not make, a call through a function value, a `yield`, a call of a loft function whose body has one; an unknown counts as one, which costs speed, never an answer.  The self-host has no shipped tier, so it has nothing to strip.  Step 3d's markers will follow the same rule | `parser/ship_assertions.rs` (run once by `Parser::parse_main` when the program's parse ends), `c/body.rs::unused_texts` | `tests/panic_halts_both_backends.rs`: the shipped C of a program with every form equals the program's without them up to local numbering, the development tier the control; an effectful condition and an effectful helper argument keep their calls.  Both falsified (strip off; effects stripped) | M |
| **4 — a recursion** (CS-1) | A routine on a call cycle without `#recursive` is warned, every routine of the cycle; a call through a function value puts its caller on a cycle unless the function type rules it out (step 7).  `#recursive` on a routine on no cycle is stale | the call graph of step 1; `parser/definitions.rs:4180` (`MAX_CALL_DEPTH`, unchanged) | direct, mutual (`even`/`odd`) and through-a-function-value cells warn unmarked; a tail self-call that runs as a loop still counts as recursion in the source; the development stop at 10,000 frames is unchanged; a ship build has no stop | M |
| **5 — a read-only parameter says `const`** (CS-5) | A record or collection parameter the routine never writes, hands to no writing callee and returns no place of, without `const`, is warned.  An implementation of an interface method and a function used as a function value keep their declared type | where the `&` check reads its write facts (`parser/places.rs:903`), `parser/hints.rs:179` (`const-to-plain-parameter`, the other direction of the same fact) | read-only, field-written, appended-to and handed-on cells; adding `const` where warned changes no answer (`lil_check.py` on the package); the count of step 1 falls to zero in `lib/` and `selfhost/` | M, and the cleaning H |
| **6 — a dropped result** (CS-6) ✅ | An expression statement that is a call of a non-void routine is warned; `_ = f()` and `_name = f()` are not.  A routine may be declared as answering only for chaining if the count shows such routines exist | the statement parse in `parser/expressions.rs`; `variables/mod.rs` | the five drops of the probe (a value, a record whose `ok` is false, an absent optional, a false status, a failed `delete`) each warn; `_ =` clears each; a void call draws nothing | S–M, and the cleaning sized by step 1 |
| **7 — a function type's list** (CS-7) | `fn(A) -> B[#write, …]` in a parameter's or a field's type: what the function held may do — write something it captured, reach a host capability, call back into the routine it is handed to.  Checked where a lambda or a named function is handed over; a plain function type refuses one that does any of them.  The parallel worker's refusal becomes this check | the function type's parse (where the capability suffix is read today), `parser/vectors.rs::reject_rebound_heap_parameter_captures` and `flip_scalars_to_box_types` (what a closure writes), `sandbox.rs::admit_capabilities`; `(I-Keep)` in formal/iteration.md as the model | cells: a counting closure handed to a plain type is refused and to `[#write]` accepted; the `par` cells of P17 answer as today; first, one cell that says what `f: fn(text) -> boolean fs#update` enforces today, which was not read | H |
| **8 — warnings denied for our own code** (CS-8) | `selfhost/` and `tools/` built under `LOFT_DENY_WARNINGS=1` in its gate; the blanket `.allow_warnings` removed from the compiler, `make test-packages` and the library workflow; an opt-out of one named warning in a project's `loft.toml`, refused in a package that is published and in this repository | `parser/definitions.rs:199`, `main.rs:3406`, `Makefile:1645`, `.github/workflows/library-ci-reusable.yml:200`, `.github/workflows/loft-in-loft.yml`; `manifest.rs` for the `loft.toml` key | a project with the key is silent on that warning and still told every other; a library with the key is refused; `selfhost/` gate red on a planted warning; reported to their streams: `dryopea` and `crawler` (no deny), `moros` (five `.allow_warnings`) | M |
| **9 — the measured set** (CS-3) | `bench/portal/alloc_steady.py` lists, beside its verdicts, the routines of a package no measurement reaches; such a routine carries `#unmeasured` or is added to a lane.  A frame of a game and a run of the compiler are lanes | `bench/portal/alloc_steady.py`, the lanes under `bench/`; [README.md § The measurement and the gate](README.md#the-measurement-and-the-gate-a0) | the list is empty for a package whose every public routine is measured or marked; a `none` verdict without `#allocates` fails the census; a frame lane for one project reads clean or names its sites | M |
| **10 — the C skin** (CS-9) | In the files @PLN243 leaves hand-written: `/* @target: … */` on every conditional, `/* @macro: … */` on every variadic or multi-line macro; a script lists a conditional or macro with none | `src/c/loft_cc.h`, `loft_width.h`, `loft_os.h`, `loft_cx.h`, `loft_sock.h`, `loft_mapped.h` (114 conditionals, 3 variadic, 20 multi-line macros across the runtime today); a script beside `scripts/` | the script reports zero on the six files and fails on a planted bare `#ifdef`; it also names what the `setjmp` in `loft_lazy.h` guards | S |
| **11 — the listing** | The markers reach the program image (`lib/loft_ir`'s `Bundle`, which carries none today: a routine's deviations and a loop's marks live only on the compiler's `Function`), so this listing and @PLN248's analyzer read one source.  One command prints, for a routine, its markers and those of what it calls, generated from the compiler's facts and never edited; it runs on the nightly schedule with the health runs | `main.rs` (a subcommand or an `introspect` mode); `.github/workflows/lib-main-health.yml` | for a routine with a known call chain the listing names each marker on the chain; a nightly on a planted unmarked recursion is red | S |
| **12 — the advices re-read** | The 22 `advice` codes read against the tier's test — a wrong result, or code that tells its reader what the program does not mean — and moved where it holds; `narrow-fallback` first (a step past a narrow type takes the default).  The same step as @PLN236's 10c: built once | DIAGNOSTICS.md's index; @PLN236's `value-or-place-build.md` | the table of codes, each kept or moved, in DIAGNOSTICS.md | M |

### Step 0 as built

- **Rust.**  `Parser::has_routine_mark`, `has_loop_mark` and `marker_reason`
  (`src/parser/mod.rs`); a routine's markers are kept in `Definition::marks`, a loop's in
  `Definition::loop_marks` with its position (`src/data.rs`).  Neither is written to the IR
  store: nothing reads them from a cached library yet.
- **Self-host.**  `routine_mark`, `loop_mark` and `mark_loop` in
  `lib/loft_syntax/src/syntax.loft` keep them on the `SFn` node (`marks`) and the loop node
  (`mark`); `el::marker_reason` and `el_ex_assign::loop_marker` refuse.  They stay on the
  syntax nodes rather than on `ir.loft`'s `Definition`, whose field positions
  `src/data_store.rs` asserts.
- **The script classifier** (`src/script.rs`, `lib/loft_syntax/src/script.loft`) skips the
  `unbounded` of `#recursive unbounded "…"`: without it a file with no `fn main` read the
  word as a loose statement and ran as a script.
- **Guards.**  `loft-suite/rules/calls/F-Mark/` (two cells, both backends);
  `tests/parse_errors.rs` `a_deviation_marker_*` (the @C199 guard).
- **Verified.**  Both cells pass `lil_check.py` on both self-hosted halves; `introspect` of
  the corpus is byte-identical before and after (`scripts/introspect_diff.sh`, 4093 files):
  the only differences are the two marked cells, plus one file whose existing panic changed
  its line number.

### Step 1 as built

- **`LOFT_CS_CENSUS=1`** (this is the switch's home) makes a compile print, on stderr, one
  `cs	<kind>	<file>:<line>	<routine>	<detail>` line per site, a `cs-file	<file>` line per
  source it counted and a `cs-total` line.  `<detail>` is `marked` where a @C199 marker
  already says the deviation, the parameter or the dropped callee where there is one.  The
  standard library and the definitions the compiler writes are not counted.  Off, nothing is
  recorded and nothing is printed.  `loft --check` reaches it.
- **Where each kind is read** (`src/cs_census.rs` holds the call graph, the report and the
  kinds' list):
  - `recursive`: a routine on a cycle of the call graph of user calls (Tarjan's strongly
    connected components); `calls-fn-value`: a routine that calls through a function value,
    which may call anything;
  - `while`, `while-true`: `parse_while`;
  - `for-open-range`, `for-iterator`, `for-generator`: `parse_for`, from what
    `parse_in_range` records (an `a..` before the loop's body, `@FR-I-RangeFrom`; a plain
    enum's open end is its last variant, so that range has one);
  - `long`: `parse_function`, from the `fn` line to the closing `}`;
  - `no-const`: the `&` check's write facts (`check_ref_mutations`): a record or collection
    parameter, nullable or not, that is not written, written by no lambda and returned as no
    place;
  - `dropped`: the statement parse, a call of a non-void routine whose value is dropped;
  - `fn-param`, `fn-field`: read off the finished definitions.
  A `for` over a collection its body grows through a call is NOT counted: that needs the scope
  pass's disturbance fact, and step 3 adds it.
- **A refused program is still counted** on what its second pass read: a part of a package
  that does not compile alone is reached through the tests that pull it in.
- **The runs:** [`probes/cs-census/cs_census_run.sh`](probes/cs-census/cs_census_run.sh) compiles
  every `.loft` file under a set of roots, keeps each site once and only those in a non-test
  file under a root, and lists the sources no compile reached;
  [`cs_census_table.py`](probes/cs-census/cs_census_table.py) makes the table in
  [coding-standard.md § The census](coding-standard.md#the-census).  Run it on COPIES of another project's tree: a compile
  writes caches beside its package.
- **Guard:** `tests/parse_errors.rs` `the_coding_standard_census_names_each_kind` — one site
  of each kind, a marked routine and a marked loop, two parameters on one line as two sites, a
  nullable parameter, and a closed range and an enum range that are not counted.

### Step 2 as built

- **The warnings** `long-routine` and `stale-long-mark` (`formal/calls.md` (F-Long)): a
  warning, not an advice, because @C199 says a missing or a stale marker gates
  (DIAGNOSTICS.md § Diagnostic tiers, the third ground).  `LOFT_NO_LONG_ROUTINE=1` switches
  both off.  The length runs from the `fn` line to the line of the `}` that ends the body; the
  standard library is not measured.
- **Rust.**  `Parser::check_routine_length` (`src/parser/advice.rs`), after the body is parsed,
  also notes the routine for the census; the bar is `cs_census::LONG_ROUTINE`.
- **Self-host.**  `check_routine_lengths` in `selfhost/src/post_scope_lints.loft`, over the main
  file's routines, measured from the line of the routine's name.
- **The cleaning.**  Every routine over the bar in this repository and the suite says
  `#long "inherited"`, the loft spelling of Rust's `reason = "inherited"` (CODE.md
  § Functions): 411 here, 35 in the suite.  The fixture copies of published libraries keep
  their release's text (their floors predate the markers).  The census counts only a file that compiles, so
  the count is taken by compiling every tracked loft program and, for one that does not
  compile alone, by its text (a column-0 `fn` to the next column-0 `}`), the two agreeing on
  every file both read.  The three a generator writes say their own reason,
  from `selfhost/src/create.loft` and `selfhost/bench/cgen_natives_gen.py`.  A marker between a
  doc and its `fn` keeps the doc (`lsp::doc_block_above` passes over a routine's head).
- **Guards.**  `loft-suite/rules/calls/F-Long/` (a marked 101-line routine and an unmarked
  100-line one are quiet; an unmarked 101-line one and a marked short one warn), both backends
  and both self-hosted halves; `tests/e1_code_set.rs` pins the two codes.
- **A package's floor decides it.**  A package whose `loft` floor predates the markers
  (`cs_census::MARKERS_SINCE`, the first loft that reads `#long`) is not measured: marking it
  would break every user of that floor.  So the published libraries stay quiet until each
  raises its floor, when it marks its routines (18 between them).  This repository's own
  packages that carry a marker declare that floor.  Guard: `tests/diagnostic_reach.rs`, a
  library under each floor.
- **Owed:** the counts for `crawler` (29) and `moros` (12) to their streams.

### Step 6 as built

- **The warning** `dropped-result` (`formal/calls.md` (F-Unread), @C201): a statement that
  calls a routine declared with a result, or calls through a function value, and reads none of
  it.  A routine declared with no result is never warned, whatever type the statement carries
  (a call through a nullable receiver is typed by its null branch).  `LOFT_NO_DROPPED_RESULT=1`
  switches it off.  It reaches a package as the length warnings do: once its `loft` floor
  states the standard (`cs_census::package_meets_standard`), so a published library is not
  warned over code it did not touch.  The cure `_ = ` is read by every released loft.
- **Rust.**  `Parser::warn_dropped_result` (`src/parser/advice.rs`), from the statement loop's
  drop path (`src/parser/control.rs`), which also notes the site for the census.  The fix is
  mechanical: `loft fix --apply` writes `_ = ` at the statement's first token.
- **Self-host.**  The same check in `selfhost/src/el_ex_assign.loft`'s statement loop; the
  floor test is `selfhost/src/el_standard.loft`, shared with the length warnings.
- **`_ = value` is the discard written out.**  Before, the `_` slot was a compiler temporary
  homed at the function's scope, so `_ = make(1)` ran its drop hook at the function's end
  where `make(1);` runs it at the statement's: the cure the warning names would have held a
  resource open.  `Parser::parse_assign` now binds a fresh droppable value taken by `_` in a
  block of its own, as the statement discard does (`formal/heap.md` (H-Drop)).  The
  self-host's port needed one more fix: a variable carried from the first pass lost its place
  among those whose `made` follows `user_named` (`el_vars::respell`), so pass 2's mark left a
  `_` slot made and its vector was released at the function's end.
- **The cleaning.**  939 sites in this repository and 532 in the suite.  Code whose output
  something else reads checks its write and stops when it fails: the self-hosted front ends,
  the doc, gallery and catalogue generators, the test kit's result files, the store-records
  report and `examples/files.loft`; the demo server reports a snapshot it could not save.
  Every other site says `_ = `.  The suite's `2861-…` cell keeps its bare drops, which are its
  subject, and expects the warning.
- **Guards.**  `loft-suite/rules/calls/F-Unread/` (seven kinds of dropped result warned; the
  same calls dropped with `_ =` quiet, a dropped vector released in a loop);
  `loft-suite/rules/heap/H-Drop/a-value-dropped-with-underscore-dies-at-its-statement.loft`;
  `tests/diagnostic_reach.rs` (a library under each floor).

### Step 3, the design

Three parts, each able to fail alone, in this order: the bound is a checked claim before any
warning tells an author to write it.

- **3a — `#bound e` is checked.**  The marker's expression is parsed where it stands, above
  the loop, and must be an integer.  Outside a shipped build the loop is lowered as if written
  `{ bound = e; rounds = 0; <loop> { rounds += 1; if rounds > bound { assert(false, …) } <body> } }`:
  `e` is read once, at entry; a round is counted where the body starts, so a `continue` counts
  and the test that ends the loop does not.  The failure is `n_assert`'s, at the loop's line, so
  a development run halts and names the loop and `--production` logs and goes on, as the
  ruling asks.  A shipped build (`ship_tier::shipped_units`) gets no lowering at all, as
  `arm_drop_marks` adds no development check there: its IR, and so its C, is the unmarked
  loop's.  The self-host has no ship tier and always lowers.  The check is carried to the loop
  the marker stands above, and each loop takes it before its own header, so a marked loop in a
  lambda in that header keeps its own.
- **3b — the warning.**  A `while`, a `for` over an open range, over a program's own iterator
  or generator, with none of `#ends`, `#bound`, `#endless`, is warned (`loop-without-end`); a
  marker on a loop that ends of its own is warned as stale (`stale-loop-mark`).  Both reach a
  package as the length warnings do.  The cleaning marks each existing site
  `#ends "inherited"`, as step 2 marked its routines `#long "inherited"`: a reason nobody has
  written yet, and a grep for the ones still owed.
- **3a as built.**  Rust: `Parser::loop_bound_check` (`src/parser/mod.rs`) builds the
  check where `expression_inner` takes the marker; `parse_while` and `parse_for` take the
  round (`Parser::loop_round`) before their header and put it first in the body.  The
  `#fields` unrolling and `par` loops end of their own and take none: a `#bound` there is the
  stale marker of 3b.  Self-host: `el_ex_assign::bound_check`, from `loop_marker`, keys the
  round by the body's syntax node (`el_vars::LoopRound`) and `parse_block` takes it, the one
  place every `for` builder's body passes.  Rule `formal/calls.md` (F-Bound).  Guards:
  `loft-suite/rules/calls/F-Bound/` (three cells); `tests/panic_halts_both_backends.rs` —
  the halt on both backends, a `bound` row of the production test, and the ship C byte for
  byte the unmarked loop's with the development C as its control.
- **3b as built.**  `loop-without-end` only: a stale marker on a `for` is decided with 3c,
  since a `for` over a collection its body grows has no end of its own, and a `while` is
  never stale.  Rust: `Parser::check_loop_end` (`src/parser/advice.rs`), from `parse_while`
  and `parse_for`'s classification, both at the loop's keyword; a program's own iterator is
  a type with an `operator next` (a keyed slice of a program's records is not one — the
  step 1 census had counted those).  Self-host: `el_ex_assign::check_loop_end`, the `while`
  from `loop_marker`, the `for` kinds from `el_ex_loop::for_expr`.  Rule `formal/calls.md`
  (F-Ends); switch `LOFT_NO_LOOP_WITHOUT_END`.  The cleaning:
  [`probes/cs-census/loop_mark_sweep.py`](probes/cs-census/loop_mark_sweep.py) marked 836
  loops in this repository `#ends "inherited"`; `doc/` is left, its probes are records no
  gate runs.  Guards: `loft-suite/rules/calls/F-Ends/` (each kind warned; the same loops
  marked are quiet); `tests/diagnostic_reach.rs` (a library under each floor).
- **3c — a `for` over what its body grows, and the stale marker.**  A walk over a vector (or a
  slice of one), a `sorted` or an `index` whose body ADDS to the collection it walks — an
  append, an insert, a record added — has no end of its own: an element added ahead of the
  walk is given in its turn (I-Position, I-Resume), so a body that adds on every round never
  ends.  The fact is the scope pass's disturbance fact, `Grown` only: the body's own growth
  (`grown_containers`) and a callee's through the place handed to it (`disturbed_params_map`,
  composed by `compose_param_at`, as `(B-Disturb)` reads it).  A removal adds nothing and is
  not counted; the direction is not read either (a reverse walk that appends ends, and is
  warned all the same: the warning reads what the body can do, not where it lands).  A
  function value handed the collection may add to it unseen (`opaque`), and counts as growth.
  Unmarked, such a walk is warned `loop-without-end`.  A marker on a loop that ends of its own
  is warned `stale-loop-mark`: a closed range, a hash, spatial or trie (a snapshot), a text, a
  `#fields` walk, a `par` loop, a collection its body cannot reach (a literal) or adds nothing
  to.  A `while`, an open range and a program's
  own iterator or generator are never stale; a standard-library cursor (`lines`, `files`) is
  neither warned nor stale, as nothing says whether its source ends.
  Probes (both backends, the values hand-computed): a call appending under the length 6 walks 6
  rounds; an insert at the end under 5 walks 5; an insert at 0 and a reverse walk with appends
  each walk the original 2; `x#remove` ends at 3 rounds.
  Where: `parse_for` records each collection walk (its place, its marker, the body's own
  growth, the body to read again); `after_pass2` decides it, building the callee map only when
  a body hands the walked place to a call.  The self-host does the same in `el_ex_loop` and
  `frontend.loft`'s after-pass steps, from `opt_vr_disturb`.
- **3c as built.**  Three findings shaped it.  A body that REPLACES the walked collection
  (`v = [x, 7]`, `o.items = [7]`) grows the replacement, which the walk never sees
  (`@FR-I-Replace`): a growth later in the same block as the replace, or a call handed the
  place there, is not counted (`scopes::walked_body`; a `clear` is no replace and its pushes
  count).  Nor is a block that leaves the walk, ending in a `return` or a `break` of the walk
  itself: `return [7]` from a function whose answer is the walked vector writes that vector.
  A walk whose body is refused (an add the parser forbids) gets no verdict.  A marker belongs to the loop at its exact position, not to every loop on its line
  (`Parser::loop_mark_detail`).  And the self-host's after-pass steps exist in five copies —
  `frontend.loft` and two each in `selfhost/bench/lil_elab.loft` and `run_front.loft` — which
  have already drifted from each other (`check_later_fresh_binds`, the `mark_width32`
  argument); each copy calls `el_loop_walk::decide`, and the copies want one home.
  Self-host: `selfhost/src/el_loop_walk.loft`.  Guards: `loft-suite/rules/calls/F-Ends/` (a
  grown walk on each route warned; the same walks marked quiet; a marker on each kind that
  ends of its own warned stale), and the F-Bound and F-Mark cells, rewritten off loops that
  end of their own.  The cleaning: 116 grown walks in 29 suite cells marked `#ends
  "inherited"` and 3 in `tests/scripts` with their reasons; no stale marker outside the stale
  cell.  `bench/` was never in 3b's sweep: 46 unmarked `while`s there are 3b's to mark.

## Crossings with other plans

Three plans written beside this one meet it; each reads this plan's markers and warnings
and adds no second vocabulary for the same rule.

- **[@PLN248](../248-analyzer/README.md), the analyzer.**  Rules 2 and 7 are this plan's, as
  compiler diagnostics in both compilers: `loop-without-end` (a `while` counted in floats is
  one of them, CERT_C's `FLP30-C`) and `dropped-result` (CERT_C's `ERR33-C`, a discarded
  `FileResult` among them).  The analyzer reads the markers as its *marked* state — `#invariant` and `#decreases` (step 3d) as
  facts it can use at a site — and lists what no diagnostic here sees: the sites with no `Nullable` twin, a parameter that reaches
  an unguarded site, outside data, the order of effects.  What it needs from here is step
  11's first half: the markers in the image.
- **[@PLN247](../247-formatter/README.md), the formatter.**  `loft fmt` changes no line that
  holds a marker (40 of 40 files in `selfhost/` and `lib/` tried), but its rulings name no
  deviation marker, and step 3b's sweep wrote 102 markers on the line of the statement before
  the loop (`v = mk(); #ends "…" for e in v {`).  The sweep writes a marker on its own line
  above what it marks; those 102 move there before the formatter's cutover.
- **[API_SURFACE.md](../../API_SURFACE.md)'s misuse cells** (`tools/misuse/`) were written
  before steps 2 and 6: 25 dropped results (setup calls, cured by `_ =`) and 6 routines over
  100 lines.  Step 8 takes `tools/` in with `selfhost/`.  The rungs a misuse lands on grade
  what a library answers; `dropped-result` grades whether its caller reads it, so a rung-4
  answer a caller drops is warned before the program runs.

## Order

`0` and `1` first: nothing else can be sized without them.  `2` and `6` are the simple
checks and go next.  `3` before `4`: the loop marker's halt-or-log is what `#bound` needs
and nothing in `4` depends on it, but a recursion's reason often cites a loop's.  `7` before
`4` gates, or every routine that takes a function value is warned as recursive with no way
to say otherwise.  `5` waits for @PLN236's own `&` warning (its step 10a), which reads the
same write facts and must not disagree with it.  `8` last among the warnings: it is what
makes the others bite, so it lands when `lib/` and `selfhost/` are clean of them.  `9`,
`10` and `11` are independent.

## Documentation

- [ ] `doc/claude/formal/` — a sentence per marker and per new warning; `(I-Keep)`'s
  sibling for a function type.
- [ ] LOFT_DECLARATIONS.md and LOFT_CONTROL.md — the markers on a routine and on a loop;
  LOFT_LITERALS.md § Closures and INTERFACES.md — the function type's list.
- [ ] [DIAGNOSTICS.md](../../DIAGNOSTICS.md) and [WARNING_FIXES.md](../../WARNING_FIXES.md) —
  every new code, its switch and its cure; the tier's second half; the opt-out of one named
  warning.
- [ ] [CODE.md](../../CODE.md) § Functions — the 100-line bar for a loft routine beside
  Rust's; the standard as the rule for our loft code, with a link here.
- [ ] [LIBRARY_AUTHORING.md](../../LIBRARY_AUTHORING.md) and LIBRARY_CHECKLIST.md —
  `.allow_warnings` gone, the markers a library carries, the dropped result and `const`.
- [ ] [CAVEATS.md](../../CAVEATS.md) § Recursion depth — `#recursive`, and that a ship
  build has no stop by ruling.
- [ ] [RUN_BOUNDS.md](../../RUN_BOUNDS.md) — `#bound` beside the hang guard.
- [ ] The `loft-write` skill — the markers, `_ = …`, `const`, the function type's list.
- [ ] @PLN243 — its own section on the standard already points here.
- [ ] CHANGELOG.md — the new warnings, each with its cure, under *May need a change*.
- [ ] The projects' handoffs — the counts of step 1 for `dryopea`, `moros` and `crawler`,
  and step 8's report.
