<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 244 — Steady-state high-water-mark allocation reuse across runtime and libraries

## Status

Next (`@PLN244`, [loft-lang/plans#244](https://github.com/loft-lang/plans/issues/244)) — full
`61`-suite (`229`-routine) compiled `cship` steady-state allocation census completed and decomposed
into twelve families; the measurement and its gate (**A0**), the frame scratch (**A1**), the
kept blocks (**A2**), the `par` state (**A3**) and what was left (**A4**) are built: all `229`
routines are **clean**, and no routine leaves a block behind ([§ What A4
built](#what-a4-built)).  The mid-plan **A6** checkpoint ran its gates but the wall-clock one,
which waits for a quiet machine ([§ The mid-plan checkpoint](#the-mid-plan-checkpoint)).
Next: the closing **A6** pass.  **Priority:** subordinate to pure language correctness
(`@PLN236`, `@PLN239`, `@PLN203`, and semantic/lifetime defects) — `@PLN244` never preempts
correctness fixes and never trades safety, lifetime diagnostics, or readable library code for a
lower allocation count.

## Goal

Bring Loft's runtime, compiler hoisting passes, and published libraries to the pragmatic
**near-NASA steady state** ([PERFORMANCE.md § Reuse allocations from a sensible
default](../PERFORMANCE.md#reuse-allocations-from-a-sensible-default-grow-only-at-a-new-high-water-mark)):
start working buffers and stores with a sensible default capacity, reuse high-water-mark
allocations across iterations and calls, and claim OS memory only on the rare step that crosses a
new high-water mark — retiring steady-state OS `malloc`/`realloc` churn across the remaining
`43 / 229` (`18.8%`) benchmark routines, gated by an explicit mid-plan and post-plan validation pass (**A6**) so no
correctness, sanitizer, memory-ceiling, teaching-corpus, or wall-clock bar is lowered along the
way.

## Effort + design

- **Effort:** MH (six `S`–`M` sub-arcs **A0–A4** and **A6**, ordered by mechanism reach plus mandatory mid-plan and closing validation passes)
- **Design:** ✓ (all `61` core and `loft-bench-libs` suites measured post-warm-up; every **none** routine attributed to its exact C runtime or library site)
- **Last touched:** 2026-12-09

## The ten NASA/JPL rules, and the part this plan measures

The bar is JPL's ten rules for safety-critical code ("The Power of Ten").  The whole set is
listed so that the scope is a choice a reader can see; **this plan evaluates Rule 3 only, and
only by running the routine** — a routine's verdict is what its memory did in a measured
window, never what its source suggests.  A source that reads clean can still hold a closure
that claims memory on every call; only a run shows it.

| # | The rule | Loft's reading | Evaluated here |
|---|---|---|---|
| 1 | Simple control flow: no `goto`, no `setjmp`/`longjmp`, no direct or indirect recursion | Recursion is **allowed**; **unbounded** recursion is not | Memory side only: a recursive routine is measured like any other, so its claims must settle at its prior high-water depth.  Proving a depth bound is static work, outside this plan |
| 2 | Every loop has a fixed upper bound | A property of the source | No |
| 3 | No dynamic memory allocation after initialisation | Never imposed on the surface; the engine and the shipped libraries target the **near-NASA steady state** — claim at a new high-water mark, reuse older allocations below it | **Yes — the subject of this plan** |
| 4 | No function longer than one printed page (about 60 lines) | A property of the source | No |
| 5 | At least two assertions per function, on average | A property of the source | No |
| 6 | Every data object declared at the smallest possible scope | A property of the source | No |
| 7 | A caller checks every non-void return value; a callee checks its parameters | A property of the source | No |
| 8 | The preprocessor only includes headers and defines simple macros | Applies to the C runtime only | No |
| 9 | Pointers restricted: one level of dereference, no function pointers | Applies to the C runtime only | No |
| 10 | All warnings on from the first day, zero warnings, a static analyser run daily | A property of the project's gates | No |

**Out of scope, on purpose:** static analysis of rules 1, 2 and 4–10, and a claim of full
coverage — which routines no benchmark exercises is not a question this plan answers.  Both
can be taken up later without changing what is measured here.

**Where this leads (owner): the full standard is held against loft and its libraries as
annotated deviations, not as a rule to adhere to.**  A place that does not meet one of the ten
rules is not rewritten for it; it is ANNOTATED, and the annotation carries the mitigation — what
keeps the deviation safe (a recursion whose depth its input bounds, a claim that only happens at
a new high-water mark, a loop a store's size ends).

**The annotations live in the source of the routine, and nowhere else.**  There is no separate
register to keep in step with the code: the annotation sits on the routine it speaks for — a
loft routine, a C runtime function, a Rust one — moves with it, is reviewed in the diff that
changes it, and is deleted with it.  A listing of every deviation is GENERATED from the source
when someone wants one; it is never edited.  The precedent is `@no-split: <why>`: a marker in
the source that a guard reads.

**A validation points out where an annotation is missing.**  For each rule it can detect a
deviation from, it reports three things: a deviating routine with no annotation, an annotation
with no mitigation text, and an annotation on a routine that no longer deviates (a stale one
reads as a risk that is not there).  It can only ask for what it can detect: a static rule's
deviations come from the source, and Rule 3's come from the measurement in this plan — so for
Rule 3 a missing annotation is reported for the routines a benchmark runs, and a routine nothing
measures is not flagged.

**Why annotate instead of gate:** the annotations are read when the need arises.  When a
routine turns out to be the source of a problem, they say at once which rules it deviates from
and what was relied on to keep that safe — so the choice between replacing it with a better
implementation and strengthening its mitigations is made from what is written down, not from a
fresh audit.  Two requirements follow: the lookup is **by routine** (one query lists a routine's
annotations and those of what it calls), and a mitigation is written to be judged later — it
names the condition it relies on, so a reader can tell whether the problem at hand broke that
condition.

**Who is held to it, and how far (owner, 2026-12-11).**  The libraries, the loft-in-loft
code and our own projects are held to one standard, so every deviation from any of the ten
rules carries its annotation in all of them — a recursion with no depth bound above all, which
says so.  A `--ship` build is given no limit for any of it: *"we do not stop a running game,
never."*  So Rule 1's development stop at `limits::MAX_CALL_DEPTH` stays a development aid,
and what keeps a shipped recursion from ending the program is the growable stack (@PLN177),
not a check.

**Rule 2, as ruled (owner, 2026-12-11).**  The standard is about how we build our own
routines, not about what loft can express.  A loop with no end of its own — a `while`, an
open range, a custom iterator, a `for` over what its body grows — is annotated with what ends
it; one that is meant never to end (a game's main loop) is annotated as that.  The obvious
case has a spelling that is easy to write.  A `for` that ends is not a deviation and carries
nothing.

**Rule 3, as ruled (owner, 2026-12-11).**  It is judged per routine: a routine is in the
measured set, or it is added to it because it is worth measuring, or it carries an annotation
that says measuring it is unnecessary.  The set this plan measures is the current one, not
the limit — a game and our own compiler can be measured the same way.

**Rule 4, as ruled (owner, 2026-12-11).**  The bar is 100 lines, the one Rust's
`clippy::too_many_lines` already holds, for a loft routine as for a Rust one: a routine over
it carries its reason in the source, and one without is reported.  It is a simple check, so
it is added.

**Rule 5, as ruled (owner, 2026-12-11).**  Loft's typing is stricter than the ANSI C the
standard was written for, so fewer assertions are needed and no count per routine is held.
What states an assumption is counted as what it is: `e!` (`(N-Present)`), a record's own
validations (a field's `limit(…)`, a field's `assert(…)` checked on every write, a `const`
field, a narrow type) and `assert`.  A loop with no end of its own carries an annotation or
assertions.  More diagnostics may move to the warning tier.  The Rust source is left as it
is, its `debug_assert!`s included: the standard is held against loft code.

**Rule 6, as ruled (owner, 2026-12-11).**  A record or collection parameter its routine never
writes says `const`; one that does not is a warning, by the test a `&` nothing replaces is held
to.  The count is taken first.  A user's project can switch this warning off quickly; a
library and our own code cannot.

**Rule 7, as ruled (owner, 2026-12-11).**  A call whose result is dropped is a warning; the
result is dropped on purpose with `_ = …`.

**Rule 8, as ruled (owner, 2026-12-11).**  Loft code has no preprocessor and meets the rule.
Of the C runtime, the skin @PLN243 leaves in hand-written C is held to the standard, with
annotations; the rest is left as it is until @PLN243 rewrites it, and a routine arrives in loft
already meeting the standard.  Vendored BearSSL is third-party code and the emitted C is
generated: neither is held to it.

**Rule 9, as ruled (owner, 2026-12-11).**  The pointer half is met: `&` is the permission to
override and a link is made of a local, a part or a link (@PLN236), and a `reference<T>` is
one level.  The function-pointer half is answered in the language and not by an annotation: a
function type lists what the function it holds may do, as `iterator<T[…]>` lists what a
cursor keeps (`(I-Keep)`), a plain function type means *only computes*, and the check is made
where the function is handed over.  A parameter states the ceiling; no effect variable.  The
properties named so far: it writes something it captured, it reaches a host capability, it
may call back into the routine it is handed to.  Memory stays with rule 3's measurement.  A
lambda written at its call needs nothing.

**Rule 10, as ruled (owner, 2026-12-11).**  Warnings are denied wherever our own loft code is
built — `selfhost/` and our projects' own builds, as for the libraries.  The blanket
`.allow_warnings` file goes; in its place is the opt-out of one named warning, which a user's
project may use and a library and our own code may not.  The validation that lists missing
annotations runs on the nightly schedule with the other checks.

### The rules held against our loft code — what was found

Read on `tuxedo-main-next` at `d82d3e7b`, 2026-12-11; counts are text counts over `lib/` and
`selfhost/src` unless said, tests apart, and the probes ran on the interpreter and `--native`
of `tuxedo-loft2` at `a3d38b08`, which agree.

| # | What holds today | What does not | Asked by the ruling |
|---|---|---|---|
| 1 | No `goto` in the language.  A development build stops a call chain at 10,000 frames, direct or mutual, naming the function | A ship build has no stop and crashes (CAVEATS.md); no routine says what bounds its depth; only a self tail call runs as a loop | an annotation on every recursive routine; @PLN177 for the ship build |
| 2 | 9,738 `for` loops against 729 `while` (49 `while true`): the bounded form is nine in ten | nothing tells a `while` that ends from one that does not; a `for` over what a call grows runs on (probe: stopped by its own `break` at 100,000) | an annotation or assertions on every loop with no end of its own |
| 3 | 229 routines measured, all clean; the census gates in `make ci` | the measured set is the benchmarks': `lib/` has 4,934 routines, `selfhost/src` 7,014; no project is measured per frame | per routine: measured, or annotated as not needing it |
| 4 | Rust: `too_many_lines` at 100 gates, 247 functions carry a reason | no check on a loft routine: 321 are over 100 lines (100 in `lib/`, 221 in `selfhost/src`; 810 over 60), none says why.  A brace-matching script's count | the same bar and the same reason for a loft routine |
| 5 | `e!` is written 13,230 times, 1.1 a routine; a read past the end, a division by zero and a value past a narrow type answer null or the default and cannot corrupt (probe) | a relation between values has no check (`mid(v, 2, 0)` answers `2`); 3 of 729 `while` loops have an assertion near them; a field's `limit(…)` is written 10 times and a field `assert` relating two fields nowhere; a step past a narrow type is an advice | no count; loops annotated or asserted; the advice reconsidered for the warning tier |
| 6 | A local ends with its block (`local-out-of-scope`), nothing mutable sits at file level, a constant is not assigned (probe) | `const` is written on 5 parameters of 11,948 routines here; a read-only record parameter that does not say so is reported by nothing.  The refusal of an assignment to a constant reads *"Not implemented operation = for type integer"* | the warning above |
| 7 | A parameter's validity is its type's and its record's validations (rule 5).  `_ = f()` drops a result on purpose | a dropped result is reported by nothing: a plain value, a record whose `ok` is false, an absent optional, a false status and a failed `delete` all pass, and the program prints `done` (probe).  The standard library's file operations answer a `FileResult` nothing makes a caller read | the warning above; its count needs a line in the compiler |
| 8 | Loft code has no macro, no token pasting and no conditional compilation; `#rust` bodies (387) are confined to the standard library | the C runtime: 632 `#define` (172 function-like), 596 conditionals, 4 token-pasting and 8 variadic macros in 42 headers.  The six skin files @PLN243 keeps hold 114 conditionals, 3 variadic macros and 70 function-like macros in 1,659 lines today; the 482 conditionals of the part it rewrites follow the target-specific line into the skin | the skin annotated: a conditional names its target, a variadic or multi-line macro says why a function would not do |
| 9 | No pointer arithmetic, no pointer to a pointer; 6 `reference<T>` fields; no `interface` is declared in `lib/`, `selfhost/src` or the libraries read.  A function type already takes a capability suffix (`f: fn(text) -> boolean fs#update` compiles; what it enforces there was not checked), and whether a closure writes a capture is decided where it is compiled (P17-R1) | about 83 parameters or fields are typed `fn(…)` (`loft-libs-core` 38, `loft-libs-world` 23, `lib/` 17, `loft-libs-graphics` 4, `selfhost/src` 1).  A function value may write what it captured and may call back into the routine it was handed to, and no signature says so (probes) | the function type's list, above |
| 10 | Warnings are denied in the published libraries' CI and in `make test-packages` for `lib/`, where no package carries `.allow_warnings`; `miri`, the library and consumer health runs and the switch comparison run nightly, CodeQL weekly | no gate denies warnings for `selfhost/`; `dryopea` and `crawler` set no deny; `moros` sets it and switches it off with `.allow_warnings` in five of its packages; the 22 advice codes never gate.  How many warnings our own packages draw was not measured | the rulings above; the projects' part is reported to their streams |

That work is a plan of its own, and the annotation's exact spelling is settled there.  What this
plan contributes is Rule 3's measured half: a routine whose verdict is **none** is one the
validation will ask an annotation for, and `--sites` names the line the mitigation has to speak
to.  A row of `alloc_steady.raised.tsv` answers another question — whether a PR may raise a
count — and is no mitigation.

**Verdicts for Rule 3.**  Each measured routine gets one of two:

| Verdict | What the run showed |
|---|---|
| **clean** | once warm, no call reaches the OS heap (`S = 0`) and live blocks do not grow (`L = 0`): whatever the routine claims is served by an older allocation, or it claims nothing |
| **none** | the OS heap is hit on every steady-state call (`S > 0`), or live blocks drift (`L > 0`) |

A routine that claims nothing at all and one that reuses what it claimed are both **clean**:
both behave as intended, and the plan lists only what does not.

**Not measured, on purpose: churn inside the runtime.**  A routine can be **clean** and still
mint and free many recycled store slots or pooled texts per op.  That costs time, not OS
memory: it is a speed question, shown by the performance portal's ratio and worked under
[@PLN210](210-c-worst-to-2x/README.md), and no count of it is part of this plan.

## Probed baseline and single-home invariant

**Invariant:** once a routine has warmed its working contexts over both input parities (`r = 0, 1`),
every subsequent steady-state invocation at or below its prior high-water workload performs **`0` OS
`malloc`/`calloc`/`realloc` calls** (except under explicit sanitizer/poison modes `-DLOFT_POISON` /
ASan / `-DLOFT_NO_TEXT_POOL`, which deliberately disable pooling so use-after-free faults stay
loud), and any `par` worker pool setup remains owned by the initiating context (`@FR-C-Own`, zero
thread-locals).

Instrumenting compiled `cship` units across all `61` suites (`95` core/stdlib/consumer + `134`
published library routines = `229` routines) with `-Wl,--wrap=malloc,calloc,realloc,free` plus
measuring `(count(n=6) - count(n=2)) / 4` establishes two groups:

1. **Clean (`186 / 229`, `81.2%`: `73` core, `113` library):** `0` OS `malloc`/`realloc` per
   call once warm — the routine claims nothing, or recycled `loft_store_t` slots keep `s->buf` /
   `claims.bits` and `tp_blocks` recycles `<= 4 KiB` texts.
2. **None — repeated OS heap churn (`43 / 229`, `18.8%`: `22` core, `21` library):** hits OS
   `malloc`/`realloc` on **every** steady-state invocation.

### The complete picture: every steady-state call, by the runtime path it takes

`alloc_steady.py --libs --sites 99 --sites-tsv FILE` lists every steady-state site of the `41`
routines the tool reads as **none** — `120` sites — each with its loft line, its size per call
and the chain of runtime routines the call went through.  Grouped by that chain, they are twelve
families.  This table replaces the five mechanisms the plan first named: three of those were
attributed to the wrong path (`markdown/render`, `map_json` and `zttext/flow_layout_full` are
not the text pool's 4 KiB limit; `crypto/base64_to_bytes` is), and five families were not on
the list at all.

| # | Family (runtime path) | Calls/op | MB/op | Routines | What takes the memory |
|---|---|---:|---:|---:|---|
| F1 | Split table index — `loft_stab_fill` | `128,051` | `36.1` | `7` | A `text.split(c)` read by index or length is a table local to the function ([`loft_rt.h`](../../../src/c/loft_rt.h)); its index (`16` slices, `256 B`) is `realloc`ed on the first fill of every call.  `hex_form/form_read` (`89,117`, in `nth_word`), `hex_body/rig_read` (`36,160`), `markdown/render` (`650`), `markdown/extract_headings`, `13_stdlib_text/split`, `arguments/parse` |
| F2 | Small text that outlives its pool — `loft_tp_take`, `<= 4 KiB` | `99,965` | `3.1` | `2` | `19_stdlib_par/par_text`: each element's text (`32 B`) is made in a worker and handed to the caller, so it never returns to the worker's pool.  `22_expr/expr_render`: more texts alive at once than the pool keeps |
| F3 | C string for a native call — `loft_cstr_own` | `50,001` | `4.2` | `2` | A `#c` call that takes a `text` copies it with a NUL (`crypto/sha256_small`, `65 B` each; `sha256_1m`, `1 MiB`) |
| F4 | Parser frame stack — `loft_pr_struct` | `4,159` | `6.0` | `1` | Parsing a struct from text takes its stack of `8` frames (`1,472 B`) from the heap per struct ([`loft_parse.h`](../../../src/c/loft_parse.h)): `map_json` |
| F5 | Text past the pool's limit — `loft_tp_take`, `> 4 KiB` | `2,177` | `38.4` | `17` | A text that grows past `4 KiB` climbs by doubling and is freed on drop.  `crypto/base64_to_bytes` (`2,000`), `html/escape_html_blob`, `07_string_build`, `glb/save_*`, `13_stdlib_text/{format_num,replace,join}`, `text2d/wrap`, `zttext/{seg,patch}` and others |
| F6 | `par` setup — `loft_par_job_init`, `loft_par_run`, `loft_par_push*` | `1,566` | `26.5` | `6` | Each `par` loop builds its jobs, store tables, thread ids and result buffers and frees them at the join: `par_small` (`1,536`), the other five (`6` each) |
| F7 | Prepend scratch — `loft_vec_prepend` | `299` | `0.0` | `1` | A prepend rotates the vector through a heap copy of the moved bytes (`53 B`): `zttext/invert` |
| F8 | Transient arena spill — `loft_ta_alloc` | `135` | `8.7` | `3` | A transient value past the arena's `64 KiB` base takes a spill block per use, freed at the mark: `zttext/flow_layout_full` (`119`), `16_consumer_shapes/catalog_churn` (`16`) |
| F9 | File path resolution — `loft_normalize`, `loft_case_clash`, `loft_file_map` | `89` | `0.0` | `5` | Every file operation builds its resolved path (and a case-clash probe) on the heap: `hex_field/doc_read`, `glb/save_*`, `18_consumer_crawler/binary_{read,map}` |
| F10 | Ordered hash walk — `loft_hash_sorted_inline` | `21` | `3.5` | `4` | Walking a hash in key order builds its sorted pairs per walk: `reload_and_record`, `15_stdlib_keyed/hash_walk`, `mapfile_to_painted`, `gridmesh/collect_dirty_inputs` |
| F11 | Growable array outside a store — `loft_apr_push` | `19` | `0.5` | `2` | `reload_and_record`, `truncate_to` |
| F12 | Store growth — `loft_resize_store`, `loft_bits_grow` | `1.4` | `0.2` | `2` | A fraction of a call per op: a store that still grows on some ops (`gridmesh/collect_dirty_inputs`, `hex_field/stencil_rotate`) |

The counts, sizes and paths are measured.  The last column's reason is read from the runtime
source at that path; for F2 and F12 it is the likeliest reading and has not been probed.

How the families divide, which decides the kind of cure each one asks for:

- **A fixed small scratch per call** (F1, F3 for short texts, F4, F7): the size is known and
  small at the call; the memory is dead when the call returns.
- **A buffer whose settled size is known only after a run** (F5, F8, F10, F11): the routine
  climbs to the same size on every op and gives it back.
- **A value that crosses an owner** (F2): made by one context, released by another.
- **A structure rebuilt per loop** (F6).
- **An operation that is a system call anyway** (F9), and **real growth** (F12): candidates for
  an annotation with its mitigation rather than a cure.

### The cures, per family

Three rules cover ten of the twelve families.  Each is stated as the one thing that must hold,
so a routine not on today's list is cured for the same reason the listed ones are.

**C1 — A call's scratch lives in the call's frame.**  *A scratch whose size has a small bound
known at the call, and whose life ends when the call returns, is in the frame; the heap serves
only the call that exceeds the bound.*  Nothing is retained, so there is no cache to bound, to
switch off under a sanitizer or to keep apart per thread, and a `par` worker gains as much as
the main thread.  One helper holds the inline room and the fall-back, and every site uses it.

| Family | The change | Expected calls/op |
|---|---|---|
| F1 split table index | the table carries `32` slices inline; `realloc` only past them | `128,051 → 41` — **measured** with the change in place: `form_read` `91,117 → 0`, `rig_read` `36,240 → 0`, `markdown/render` `659 → 17`, `extract_headings` `48 → 40`, `split` `6 → 4`, `arguments/parse` `3 → 1` |
| F4 parser frame stack | its first `8` frames are an array in `loft_pr_struct`'s own frame | `4,159 → 0`: every call measured took exactly the `8`-frame block and never grew it |
| F7 prepend scratch | the moved bytes go through a frame buffer up to `256 B` | `299 → 0`: `53 B` per call |
| F3 C string, short | the emitted `#c` call holds a text up to `512 B` in its own frame | `50,001 → 1`: `sha256_small` is `65 B`; `sha256_1m` stays (C2) |
| F9 file paths | the resolved path is built in a frame buffer of the platform's path length | `89 →` a few; of little weight beside the system call it precedes, so done only if the helper makes it one line per site |

**C2 — A buffer an op grows and gives back is kept, at its settled size, by the context that
owns it.**  *The next request at or below that size is served from the kept block whole.*  The
second sentence is the point: a text past `4 KiB` reaches its size by doubling, so keeping the
last block only saves the last step.  The pool must hand out the kept block for the FIRST
request past `4 KiB` and the text must adopt the block's real capacity, so the climb does not
happen again.  This is a cache, and it carries what a cache owes: a bound on what it holds, off
in sanitizer and poison builds (as `LOFT_TP_OFF` is), take/give so a nested or re-entrant use
gets its own block, and owned by the `loft_cx` (`@FR-C-Own`).

| Family | The change | Expected calls/op |
|---|---|---|
| F5 text past `4 KiB` | a few kept large blocks per context; `loft_reserve` adopts the capacity it is handed | `2,177 → 0` where no more texts are alive at once than there are kept blocks — **not probed**: how many blocks the `17` routines need is the first thing to measure |
| F8 arena spill | a spill block returned at the mark is kept on the context's chain | `135 → 0` |
| F10 ordered hash walk | the sorted pairs are taken from, and given back to, a kept scratch | `21 → 0` |
| F11 frame-local record array | the existing parking of a frame's work texts between its calls (`loft_wpark_take` / `loft_wpark_put`, `park_work_texts`) covers this array too | `19 → 0` |
| F1 remainder, F3 long | a whole document split by line, a `1 MiB` text to a native call | `41 → 0`, `1 → 0` |

**C3 — What a `par` loop builds once per loop is built once per context.**  *The jobs, their
store tables, the threads and the result buffers belong to the starting context and outlive the
loop.*

| Family | The change | Expected calls/op |
|---|---|---|
| F6 `par` setup | a worker pool and its job tables kept on the starter's `loft_cx`; result buffers kept at their high-water size | `1,566 → 0` |
| F2 `par_text` | a worker writes its text results into one buffer its job owns, released whole after the caller has read them — today each `32 B` text is its own block, made by the worker and freed by the caller | `99,945 → 0` — **a design question, not probed**: it needs the caller's read to finish before the buffer goes |

**No cure planned:**

- **F12 store growth** — a fraction of a call per op; first establish whether the store really
  grows on those ops.  If it does, it is a new high-water mark, which the target allows.
- **`22_expr/expr_render`** (the rest of F2, `19.5`/op) — the reading that more texts are alive
  than the pool keeps (`32` per size) is unprobed; measure before choosing.

**What is a runtime change and what is a rewrite.**  Every cure above is a change to the C
runtime or to what the C writer emits around a call; none needs a new rewrite rule to remove
the allocation.  One rewrite question stays open for F5: a text a callee builds and returns
(`escape_html`, `join`, `replace`) allocates in the callee AND in the caller.  Built straight
into the caller's variable (`(R-Destination)`), with that variable keeping its capacity across
the loop (`(R-WorkBuffer)`), such a routine would need no cache at all.  Before C2 is built for
F5, read why those rules decline these sites (`make reason-census`, `bench/portal/decline_census.tsv`):
a rewrite that applies is the better cure, and the cache is for what it cannot reach.

**What the cures do not touch.**  A routine that stops allocating may still do the same work
again — `nth_word` splits its line once per word asked for.  That is time, not memory: the
performance portal's question.

## The measurement and the gate (A0)

Every benchmark routine brackets its timed loop `for r in 0..n` with `t0 = ticks()` and
`ticks() - t0`.  [`alloc_steady.py`](../../../bench/portal/alloc_steady.py) builds each bench
as the ship lane does, links a probe between the unit and libc, and runs it at `n = 2, 6, 14`.
The counts are the program's own: two runs, the debug and the release compiler, and gcc and
clang all give the same table.

- **`I`:** OS `malloc + calloc + realloc` calls in the loop at `n = 2` (both `r & 1` parities).
- **`S`:** the calls made on every op once warm, `(calls(14) - calls(6)) / 8`.  A routine is
  warm after `6` ops: a recycled store or a pooled block can reach its high-water mark only
  after a few ops, and such a claim is what Rule 3 allows.  A routine still warming at op `2`
  is marked in the report.
- **`W = max(0, calls(6) - 6S)`:** the calls made while warming, which later ops reuse.
- **`kB/op`:** the bytes asked for on every op once warm.
- **`L`:** live blocks the loop leaves behind at `n = 14`, less at `n = 6` (`L > 0` is a leak).

A call stack is **initial** or **later** by one test: its count is the same at `n = 6` and
`n = 14`, or it grows with `n`.  `--sites N` names the loft LINES behind a routine's later
calls and `--warm N` those behind its initial ones, with the runtime routines the call went
through; a closure inside an otherwise clean routine is listed at its own line.

- The probe ([`alloc_probe.c`](../../../bench/portal/alloc_probe.c)) stands between the ship
  lane's unchanged unit and libc, so no runtime header carries a hook.
- The line comes from the unit's debug information, inlined frames included: the unit is
  written with `loft --emit-c <out.c> --emit-c-lines`, which adds `#line` markers and changes
  no code (`tests/c_emit.rs`); `--no-lines` measures the unmarked unit, and its table is the
  same one.
- A row is paired with its loop by time: the interval between two clock readings is as long
  as the time the row printed, since both come from the same two readings.
- Every run gets one hash seed (`LOFT_HASH_SEED`): a hash table's growth depends on its seed.
- The program's clock and temp directory are the probe's, so the table depends on the program
  alone.  The monotonic clock advances a fixed `1 ms` per reading: the elapsed time a row
  prints is a text, and its length decides what the text pool and the kept blocks hold when
  the next routine starts.  `TMPDIR` is a fresh empty directory with a name of fixed length,
  and so is the directory holding the executable, whose path the program keeps as a text.
- `--whole-process` makes the probe the process's own `malloc` (glibc), so the calls libc
  and a library's shared native part make are counted too.  Over the `229` routines it moves
  no `S` and no `L`; two routines' `I` rise by `4` (`glb/save_glb`, `glb/save_scene_glb`).  It
  is a report: those calls differ between libc versions, so the table keeps the program's own.

**The gate.**  A routine may get better freely and worse only with a written reason.  *Worse*
is a higher `S` or `L` than the same routine's base row, or a routine the base does not know
that is not **clean** — so a rename does not launder a row.

| Where | Command | Base |
|---|---|---|
| `make alloc-census`, and inside `make ci` | `alloc_steady.py --check --ratchet-vs origin/main` | the table on `origin/main` |
| loft PR, Linux `corpus` leg ([`ci.yml`](../../../.github/workflows/ci.yml)), under a minute | `alloc_steady.py --check`, and on a PR `--ratchet-vs` its base branch | the table on the base branch |
| library PR ([`library-ci-reusable.yml`](../../../.github/workflows/library-ci-reusable.yml)), a package with `bench/bench.loft` | `alloc_steady.py --no-suite --package P --against <base checkout>/P` | the same bench, measured on the PR's base |

- `--check` fails when a measured row differs from
  [`alloc_steady.tsv`](../../../bench/portal/alloc_steady.tsv) in any figure, so the table is
  always what the tree measures; `make alloc-census-bless` rewrites it.
- `--ratchet-vs REF` then compares that table with the one at `REF`.  A row that must rise
  is given in `bench/portal/alloc_steady.raised.tsv` — lane, routine, the `S` and `L` it may
  reach, and the reason — and for a library in its package's `bench/alloc_raised.tsv`.  A row
  without a reason does not count.
- A library bench is held against its own base, measured in the same job, and not against
  loft's table: that table's library rows are as old as the checkout they were blessed from.
- `alloc_steady.py --self-test` runs the comparison's own cases.

**Left out on purpose.**

- *A cold flush of the runtime's pools before each routine.*  A routine that runs after
  another in the same bench finds its pools warm, so its `I` and `W` are lower than they
  would be alone.  `S`, `L` and the verdict do not depend on it, and they are all the gate
  reads; a flush would put a hook in the runtime for two figures nothing acts on.
- *A `0–100` score and the parked-block figure it needed.*  Above `S = 0` the score ranked
  clean routines by how well their first capacity fits, which is a speed question
  ([@PLN210](https://github.com/loft-lang/plans/issues/210)); below it, it was `S` and
  `kB/op` in another unit.  The gate reads `S` and `L` directly.

### What A1 and A2 built

| | Before | After |
|---|---:|---:|
| routines **clean** | `188` | `215` |
| routines with `L > 0` | `4` | `0` |

- **One helper for C1** (`loft_scratch`, `loft_scratch_grow`, `loft_scratch_end` in
  [`loft_text.h`](../../../src/c/loft_text.h)): the split table holds `32` pieces in itself,
  the struct parse `8` frames in its own frame, a prepend `256 B`, a `#c` text argument
  `512 B` (`loft_cstr_in`, emitted by both writers).  Past the room the helper takes a kept
  block.  As predicted: `form_read`, `rig_read`, `map_json`, `sha256_small` clean,
  `markdown/render` `659 → 17` before A2.
- **One store for C2** (`loft_keep_take` / `loft_keep_give`): every buffer an op grows and
  gives back — a text past the pool's `4 KiB`, an arena spill block, the split index and the
  parser frames past their room, the sorted hash walk's scratch, a frame-local record array, a
  long `#c` text — is kept by its context, at most `16` blocks and `16 MiB`, the smallest
  dropped first.  The taker adopts the block's real size.  Off where the text pool is off
  (sanitizers, `LOFT_POISON`, `-DLOFT_NO_TEXT_POOL`) and under `-DLOFT_NO_KEEP` alone.  One
  store rather than one cache per family: the rule is the same for each, and the store is the
  one place its bound and its switch live.
- **Best fit, not the largest block.**  The plan asked the first request past `4 KiB` to get
  the kept block, so a text never climbs again.  Handing out the largest block lets a small
  text that is then kept long pin a large block on every op, so memory grows; the smallest
  block that is large enough cannot.  A climbing text is served from kept blocks, so it makes
  no OS call; the copies of the climb are a speed question ([@PLN210](https://github.com/loft-lang/plans/issues/210)).
  For the same reason the F5 reason census was not run: whether `(R-Destination)` should take
  those sites is now a question of copies, not of OS calls.
- **The arena leak** (`L > 0` of `zttext/flow_layout_full`, `catalog_churn`, `zttext/invert`,
  `zttext/patch`) was a compiler defect, not a cache to add: a `(R-Transient)` site never gave
  its arena mark back when it returned, so each call left its last results in the arena.  The
  site's epilogue now gives it back, in both writers.
- **F9 file paths** stay for A4: the resolved path is returned on the heap to `21` callers, so
  frame room is not one line per site, and it precedes a system call.
- **Checked:** every bound crossed, below, at and past, repeated so kept blocks are reused, on
  both backends, under ASan and with the store off (`tests/c_emit.rs`); the arena guard reads the
  written C on every platform and rejects the unit as it was, and the census's `L` holds the
  blocks (on the fix's own build, `70` against `250` live blocks without it); the programs that reach the changed
  loft-in-loft writer paths pass both halves.  Not yet: the `LOFT_MEMORY_LIMIT` and wall-clock
  gates of the A6 checkpoint.

### What A3 built

| | Before | After |
|---|---:|---:|
| routines **clean** | `215` | `221` |

- **The loop's arrays come from the starter's kept blocks.**  The job table, the ids, each
  worker's store table and the row buffers are taken from the starter's keep store
  (`loft_par_alloc`) and given back at the join, so a loop that runs again takes the same blocks.
- **A worker's allocators outlive it in the starter** (`loft_cx_alloc` in
  [`loft_cx.h`](../../../src/c/loft_cx.h)): at the job's end the worker's text pool, kept
  blocks and arena block are saved into the starter's `par_wsave[k]`, and the worker that starts
  in place `k` of the next loop gets them back.  They hold no value, so `@FR-C-Own` and
  `@FR-C-Adopt` still hold; [formal/concurrency.md](../formal/concurrency.md) says so in
  `(C-Adopt)`.  Only the outermost loop saves (`par_sharing == 0`): a nested loop's workers
  belong to a worker that is itself saved.
- **A row's text result is copied into a slab the context keeps** (`loft_par_text_in`, emitted
  by both writers): the slot text becomes a view of it, and the slab is wound back to the mark
  the loop took at its start when the rows are dropped.  A worker's slab chain is attached on
  top of the starter's after the join, and `par_slab_hw` sizes the next loop's first block.
- **No persistent worker pool**: threads still start per loop.  With the allocators kept, every
  `par` routine is clean with `--whole-process` too, so a pool is a speed question
  ([@PLN210](https://github.com/loft-lang/plans/issues/210)), not one of steady-state memory.
- **Checked:** a text result that outlives a nested loop and its parts, over three rounds, texts
  past `4 KiB`, empty texts and `1`–`4` threads, plain, `LOFT_POISON`, ASan and TSan
  (`tests/c_emit.rs`, falsified with the slab given back per block); the suite's `par` cells on
  both backends; `tests/par_contexts.rs`; the changed loft-in-loft writer paths, both halves.

### The mid-plan checkpoint

| Gate | Result |
|---|---|
| 1 — sanitizers | `c_sweep.py --asan`: `3528` match, `0` sanitizer; `--poison`: `3530` match; `--strict-stores`: one difference, a store-lifetime defect already on `main` (below), fixed; the kept-block guard falsified |
| 2 — long horizon | `--horizon 64` (added to `alloc_steady.py`: blocks and bytes held after `64` ops against `2`) flags four routines, all A4's: `gridmesh/collect_dirty_inputs` and `gridmesh/emit_segment` (`±11 MB`, one buffer moved between the two), `hex_field/stencil_rotate` (`+44 KB`), `hex_field/doc_read` (`+74 KB`).  Valgrind over six benches: `0` lost, `0` invalid |
| 3 — teaching corpus | no `.loft` change in `default/` or a library |
| 4 — wall clock, `gcc` and `clang` | owed: needs a quiet machine |
| 5 — drift guard | `M-perf-pass` runs `make alloc-census ARGS='--libs --horizon 64'`; `CONSUMER_REVIEW.md` drops a hand-written allocation workaround once the natural form reads clean |

- **Valgrind's "still reachable"** is the ship `main`, which exits without `loft_cx_end`: the
  kept blocks and the text pool are still named by the context.
- **The strict sweep's difference**: a walk over a fresh keyed collection, left by a `return`
  or run inside a format string, freed the collection before the walk's snapshot, whose release
  then read the freed store.  The scope sweep now releases every snapshot first
  (`LOFT_NO_SCRATCH_FIRST` switches it off), the store records count the release as a use, and
  `tests/heap_sound.rs` guards it on both backends.

What is still **none**: F9 (`glb/save_*`, `hex_field/doc_read`,
`18_consumer_crawler/binary_{read,map}`), F12 (`gridmesh/collect_dirty_inputs`,
`hex_field/stencil_rotate`) and `22_expr/expr_render` (A4).

### What A4 built

The eight routines still **none** after A3, each measured before it was cured:

- **F9 file paths** (`glb/save_glb`, `glb/save_scene_glb`, `hex_field/doc_read`,
  `18_consumer_crawler/binary_{read,map}`): the resolved path is built in a `4 KiB` block the
  text pool keeps, and `loft_normalize`'s scratch is in its frame.
- **F12 `gridmesh/collect_dirty_inputs`** was real growth, and a defect: an element type a
  keyed collection links is laid out by reference, so the reused return buffer is an
  `array<T>`, and its clear reset the length alone and kept every record.  It now releases
  them (`@FR-H-ClearRelease`), on both backends.
- **F12 `hex_field/stencil_rotate`** was no growth: each call mints its turn buffer and frees
  it, and the recycled stores settle which one serves which use by op `3`.  The census now
  counts a routine as warm after `6` ops.
- **`22_expr/expr_render`** (F2): the recursion holds up to `52` texts of `16 B` at once, and
  a pool class kept `32`, so each op freed the rest and asked for them again.  A class now
  deepens at a give that finds it full, up to `16 KiB` of blocks.

No routine reads **none**, so no annotation is owed: the annotations' spelling stays with the
plan that settles it (§ Where this leads).

### What of A0 is built

All of it: the measurement over the in-repo benches and every library bench a checkout holds
(`--libs`), line attribution, the table, and the gate in the three places above.

## Composition matrix

Every caching or high-water retention change in **A1–A4** is verified across five non-negotiable
axes so optimizing steady-state allocations never lowers an existing project bar:

1. **Sanitizer & poison sharpness (no masked UAFs):** `-DLOFT_POISON`, `LOFT_STRICT_STORES`, ASan,
   and `-DLOFT_NO_TEXT_POOL` bypass every new high-water cache just as `LOFT_TP_OFF` does today, so
   retaining buffers in `cship` never hides a post-free read, stale slice, or double-free under
   check modes; each new cache ships with a `@falsified-at` negative probe (`make falsify`).
2. **Concurrency & `@FR-C-Own` cost placement:** persistent `par` worker pools belong to their
   owning `loft_cx` (never a thread-local or process global), sync their shared store table on the
   initiating thread before dispatch, and pass ThreadSanitizer under nested `par` and `parallel`
   arms (`tests/par_contexts.rs`).
3. **Re-entrancy & self-append safety:** `#c` scratch buffers and large-text high-water slots use
   take/give ownership so re-entrant callbacks and `t += t` self-appends cannot alias an in-use
   buffer.
4. **Bounded retention, zero leaks, & wall-clock non-regression:** reuse means `allocs(n=6) ==
   allocs(n=2)` **and** `live_bytes(n=64) == live_bytes(n=2)` with `0` leaked bytes at
   `loft_cx_end` (Valgrind/LSan), bounded RSS under `LOFT_MEMORY_LIMIT`, and no small-input Tier
   A/B wall-clock regression on `gcc` or `clang` (`bench/stats.py --lanes rust,c,cship`).
5. **`(Perf-Cure)` & `(Perf-Teach)` teaching-corpus integrity:** per
   [formal/performance.md](../formal/performance.md), allocation churn is closed in the **engine**
   first (C runtime high-water retention, `(R-LazySplit)`, `(R-WorkBuffer)`, `(R-Destination)`),
   never by polluting public library signatures with manual scratch parameters or private
   hand-written "fast passes"; any source-level rewrite in a library requires a matching compiler
   `advice` diagnostic so every user benefits.

## Sub-arcs

| Item | Effort | Scope & design | Verify (goes red if wrong) | Status |
|---|---|---|---|---|
| **A0 — Measurement and gate** | S | `bench/portal/alloc_steady.py` + `alloc_steady.tsv`: `(I, S, W, kB/op, L, verdict)` per routine at `n = 2, 6, 14`, `--sites N` naming the loft lines behind the steady-state calls, `--check --ratchet-vs` in `make ci` and `ci.yml`, `--package … --against` in `library-ci-reusable.yml` ([§ The measurement and the gate](#the-measurement-and-the-gate-a0)). | A row of the table edited to a higher `S` fails `--ratchet-vs` and passes with its reason given; a per-op allocation planted in a clean library routine fails `--against`, named at its loft line; a new bench with a routine that is not clean fails; the comparison's own cases are `--self-test`; the counts with line markers equal those without. | Done |
| **A1 — C1: a call's scratch lives in its frame** | S | One helper for inline room with a heap fall-back in `src/c/`; the split table's index (F1), the struct parser's frame stack (F4), the prepend scratch (F7), the `#c` text copy up to `512 B` (F3, in `src/c/mod.rs`), and file paths (F9) if it is one line per site. | `hex_form/form_read`, `hex_body/rig_read`, `map_json`, `zttext/invert` and `crypto/sha256_small` become **clean**; `markdown/render` falls to `17`/op; a call past each bound still answers right (a split of `33` pieces, a struct nested `9` deep, a `513 B` text) on both backends and under ASan. | Done ([§ What A1 and A2 built](#what-a1-and-a2-built)) |
| **A2 — C2: settled buffers kept by their context** | M | Kept large text blocks with capacity adoption in `src/c/loft_text.h` (F5), kept arena spill blocks (F8), a taken-and-given scratch for the ordered hash walk (F10), parking for frame-local record arrays (F11), and the large remainder of F1 and F3; every one bounded and off under `LOFT_TP_OFF`.  First: the F5 reason census, so that a rewrite takes the sites it can. | `07_string_build`, `html/escape_html_blob`, `crypto/base64_to_bytes`, `13_stdlib_text/{format_num,replace,join}`, `zttext/flow_layout_full`, `15_stdlib_keyed/hash_walk` and `catalog_churn` become **clean**; a `@falsified-at` use-after-free probe still faults under `--poison`; `live_bytes(n=64) == live_bytes(n=2)`. | Done ([§ What A1 and A2 built](#what-a1-and-a2-built)) |
| **A3 — C3: `par` state built once per context** | M | A worker pool, job tables and result buffers kept on the starter's `loft_cx` (F6, `src/c/loft_keyed.h`), preserving `@FR-C-Own`; a job-owned buffer for a worker's text results (F2), after its design question is answered. | The six `par` routines become **clean**; `tests/par_contexts.rs` (TSan + `no_state_is_a_thread_local`) passes. | Done ([§ What A3 built](#what-a3-built)) |
| **A4 — What is left** | S | Re-measure; for each routine still **none** (F12, `expr_render`, whatever the cures missed) either a cure from the same three rules or the annotation with its mitigation. | No routine reads **none** without an annotation at its site. | Done ([§ What A4 built](#what-a4-built)) |
| **A6 — Mid-plan & closing validation pass + standing `M-perf-pass` bar** | S | Run the five-gate bar-preservation audit twice — as a mid-plan checkpoint after **A2** and as a closing gate after **A4** — and wire `alloc_steady.py --check` into `M-perf-pass` ([RELEASE.md](../RELEASE.md)) so new stdlib and library routines cannot silently lower the bar after `@PLN244` closes. | All five validation gates below pass on `gcc` and `clang` with zero loosened `(Perf-Weight)` / `alloc_steady.tsv` thresholds, zero Valgrind/ASan/TSan leaks or masked UAFs, and zero un-advised `(Perf-Teach)` library rewrites. | Mid-plan run but gate 4 ([§ The mid-plan checkpoint](#the-mid-plan-checkpoint)); closing pass after A4 |

## Validation pass — keeping every bar intact during and after `@PLN244`

Run at the **mid-plan checkpoint** (after **A0–A2**) and in full before **closing `@PLN244`** (after
**A3–A4**), then kept alive per release through `M-perf-pass`:

1. **Correctness & sanitizer-sharpness sweep (`make suite`, `c_sweep.py`, `make falsify`):** run
   full interpreter + `--native-c` parity, `scripts/c_sweep.py` under `--asan`, `--poison`, and
   `--strict`, `tests/par_contexts.rs` under TSan, and `make falsify` over every `@falsified-at`
   receipt added in **A1–A4** — confirming that every new high-water cache drops completely out of
   the way in checked/poison builds and never masks a lifetime bug.
2. **Long-horizon non-leak & memory-ceiling audit (`n=64` + Valgrind + `LOFT_MEMORY_LIMIT`):** run
   `alloc_steady.py --horizon 64` across all `61` suites (`live_bytes(n=64) == live_bytes(n=2)` so
   monotonic retention cannot masquerade as reuse), Valgrind/LSan over representative suites (`0`
   bytes still-allocated past `loft_cx_end`), and the memory-capped test suite (`LOFT_MEMORY_LIMIT`)
   so idle high-water caps stay within small-host budgets.
3. **`(Perf-Cure)` / `(Perf-Teach)` teaching-corpus review:** audit every `.loft` diff across
   `default/` and `loft-libs-*` against [formal/performance.md](../formal/performance.md) — refuse
   any change that added scratch-buffer noise to a public library signature or introduced a private
   source workaround without an engine fix or compiler `advice` diagnostic.
4. **Full `229`-routine `gcc` + `clang` `(Perf-Weight)` & `(Perf-Like)` audit:** run
   `bench/stats.py --lanes rust,c,cship` under both `gcc` and `clang` across all `61` suites —
   verify identical `(Perf-Like)` output hashes across interpreter, `c`, `cship`, and Rust, confirm
   fast **clean** routines did not regress from cache-lookup branches, and verify no `(Perf-Weight)`
   or `alloc_steady.tsv` threshold was softened or waived to force green.
5. **Post-plan drift guard in `M-perf-pass`:** add `alloc_steady.py --check` to the release
   performance pass (`doc/claude/RELEASE.md`) and `CONSUMER_REVIEW.md` speed-canon check so newly
   published libraries and stdlib additions inherit the steady-state bar instead of drifting back
   to **none** after the plan closes.

## Phase ordering

1. **A0** first: pins the `229`-routine table, so every later sub-arc moves
   `alloc_steady.tsv` strictly downward and no unrelated PR introduces a new **none** routine.
2. **A1 → A2 → A6 (mid-plan validation checkpoint):** A1 first — it keeps nothing, so it needs
   no bound and no sanitizer switch, and it removes the three largest families but one by call
   count (F1, F3, F4).  A2 after it, starting with the reason census for F5.  Both are verified
   by the mid-plan sanitizer, `LOFT_MEMORY_LIMIT`, and `gcc`/`clang` wall-clock pass before
   touching concurrency.
3. **A3** after the mid-plan checkpoint: the `par` setup, then the worker text results once
   their design question is answered.
4. **A4 → A6 (closing validation pass & `M-perf-pass` wiring):** what is still **none** gets a
   cure or its annotation, followed by the full five-gate closing audit and release-checklist
   hookup.

## Open design questions

1. **The kept blocks' bound (A2):** built as `16` blocks and `16 MiB` per context, which covers
   every benchmark routine.  The blocks are outside the stores, so `LOFT_MEMORY_LIMIT` does not
   count them, and a `par` loop of `t` workers can keep `t × 16 MiB` in the starter.  Open:
   whether the bound is shared by the starter and the workers it keeps for.
2. **A persistent worker pool:** not needed for steady-state memory (A3 keeps a worker's
   allocators without keeping its thread); whether one pays for itself is
   [@PLN210](https://github.com/loft-lang/plans/issues/210)'s question.

3. **Recursive routines (Rule 1's memory side):** a recursion's claims settle only when the
   measured calls stay at or below the depth already reached.  The benchmark rows with
   recursion (`01_fibonacci`, `21_tree`, `22_expr`) recurse to the same depth on every op, so
   their verdict reads without a depth figure.  Open: whether a routine whose depth grows with
   its input needs one beside `S`.

## Cross-arc dependencies

- **[@PLN210](210-c-worst-to-2x/README.md) (Worst C ship routines to 2× Rust):** A2 and A3
  attack three of `@PLN210`'s remaining `OVER` rows where the cost is OS heap churn
  (`zttext/flow_layout_full` `2.62×`, `11_par` `2.37×`, and `map_json` `2.12×`).  The rows whose
  cost is churn inside the runtime (`stage/compose`, `pluginabi/request`) are `@PLN210`'s alone.
- **[@PLN226](https://github.com/loft-lang/plans/issues/226) (`@FR-C-Own` per-context runtime state):**
  A3 builds directly on `loft_cx` ownership — the persistent worker pool lives on the starter's
  `loft_cx`, never in thread-local storage.
- **[@PLN158](https://github.com/loft-lang/plans/issues/158) (Release performance pass):** A0's
  `alloc_steady.py` complements `bench/stats.py` by guarding steady-state allocation counts
  (machine-independent!) alongside wall-clock ratios.
- **[@PLN243](243-c-runtime-in-loft.md) (C runtime rewritten in Loft):** the high-water retention
  invariants settled in A2–A4 carry straight into `@PLN243`'s Wave 3/4 Loft collection and
  allocator ports.

## Documentation

- `doc/claude/PERFORMANCE.md` and `doc/claude/GOALS_PERFORMANCE.md` — document `alloc_steady.py`
  commands alongside the near-NASA high-water-mark reuse rule (rule text landed 2026-12-09).
- `doc/claude/THREADING.md` and `doc/claude/formal/concurrency.md` — update the `(C-Own)` worker
  lifecycle table once A3 keeps persistent worker contexts on the starter `loft_cx`.
- `doc/claude/PACKAGES_C_BINDING.md` — note stack/high-water-scratch `#c` text marshalling once A1
  lands.
- `doc/claude/LIBRARY_AUTHORING.md` — add guidance matching A4's compiler `advice` diagnostic on
  single-pass `for part in s.split(c)` scanning over repeated `s.split(c)[k]` materialisation.
- `doc/claude/RELEASE.md` and `doc/claude/CONSUMER_REVIEW.md` — wire `alloc_steady.py --check` into
  `M-perf-pass` and the consumer/library speed-canon check during A6 so the bar stays guarded after
  `@PLN244` closes.
- `CHANGELOG.md` and `doc/claude/CHANGELOG_TECHNICAL.md` — record the steady-state allocation
  ratchet and retired OS heap churn classes.

## See also

- [loft-lang/plans#244](https://github.com/loft-lang/plans/issues/244) (`@PLN244`)
- [PERFORMANCE.md § Reuse allocations from a sensible default](../PERFORMANCE.md#reuse-allocations-from-a-sensible-default-grow-only-at-a-new-high-water-mark)
- [GOALS_PERFORMANCE.md](../GOALS_PERFORMANCE.md) — legible cost and near-NASA steady-state goal
- [formal/performance.md](../formal/performance.md) — `(Perf-Like)`, `(Perf-Weight)`, `(Perf-Cure)`, and `(Perf-Teach)` rules
- [THREADING.md § Each thread's own state](../THREADING.md#each-threads-own-state) — `@FR-C-Own` cost-placement rule
- [plans/210-c-worst-to-2x/README.md](210-c-worst-to-2x/README.md) — `@PLN210` `cship` 2× bar worklist
