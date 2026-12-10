<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 244 — Steady-state high-water-mark allocation reuse across runtime and libraries

## Status

Next (`@PLN244`, [loft-lang/plans#244](https://github.com/loft-lang/plans/issues/244)) — full
`61`-suite (`229`-routine) compiled `cship` steady-state allocation census completed and decomposed
into five root mechanisms; **not started**.  **Priority:** subordinate to pure language correctness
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

That work is a plan of its own, and the annotation's exact spelling is settled there.  What this
plan contributes is Rule 3's measured half: a routine whose verdict is **none** is one the
validation will ask an annotation for, and `--sites` names the line the mitigation has to speak
to.  The `waiver=loft#<issue>` receipt in `alloc_steady.tsv` answers another question — whether
a PR may raise a count — and is no mitigation.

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

## Two-phase Near-NASA measurement, `0–100` score, and PR anti-raise gate

Every benchmark routine across all `61` suites already brackets its timed loop `for r in 0..n` with
`t0 = ticks()` and `ticks() - t0`.  Hooking `loft_ticks(cx)` alongside
`-Wl,--wrap=malloc,calloc,realloc,free` — and flushing idle recycled pools (`cx->tp_blocks` and
`!s->live` store buffers in [`loft_rt.h`](../../../src/c/loft_rt.h)) at each routine's `t0` so
earlier routines in a suite cannot mask cold-start allocations — excludes fixture setup before `t0`
and `row()` printing after `t1` with zero `.loft` harness edits.  Running each binary at `n = 2, 6,
14` gives five deterministic, machine-independent counts (even `11_par` and `19_stdlib_par` pin `4`
threads in source):

- **`I` (`init_2ops`):** OS `malloc + calloc + realloc` calls in `[t0, t1]` at `n = 2` (both `r & 1` parities).
- **`S` (`steady_per_op`):** recurring OS allocations per op later, `(allocs(6) - allocs(2)) / 4`, cross-checked against `(allocs(14) - allocs(6)) / 8`.
- **`W = max(0, I - 2S)` (true one-time warm-up claims):** subtracting `2S` isolates the exact allocations claimed once at startup and reused forever after.
- **`P` (`parked_blocks`):** high-water blocks retained after `n = 2` (`W / max(P, 1)` directly scores initial default-capacity fit: `1.0` = sized right on first claim; `2.0` = default `800 B` + `1` resize; `6+` = geometric doubling climb).
- **`L` (`leak_drift`):** `live_blocks(14) - live_blocks(2)` (`L > 0` flags a post-warm-up leak).

**Each claim is charged to the loft line that made it.**  A row's count says that a routine
claims memory, not where.  `LOFT_ALLOC_TRACE` already writes every store event with the source
line it ran at ([`loft_store.h`](../../../src/c/loft_store.h)); **A0** gives the wrapped OS calls
the same line, so the report lists, per routine, the lines that claim in the steady-state
window with their `S` — a closure inside an otherwise clean routine shows as its own
line.

**Banded `0–100` score:** keeps steady-state OS freedom strictly primary (every **clean** routine
scores `>= 80`; every `S > 0` routine is capped at `<= 75`; any `L > 0` scores `0`):

- **`0`:** `L > 0`.
- **`100`:** `W = 0`, `S = 0` — no OS claim in the loop at all.
- **`80–99` (`S = 0`, `W > 0`):** `99 - min(19, round(3 * log2(1 + max(0, W - P))))` — how well the starting capacity fits (`split_walk` `W=2, P=2` = **`99`**; `record_append` `W=2, P=1` & `push` `W=3, P=2` = **`96`**; `stage/render_stage` `W=29, P=15` = **`87`**).
- **`1–75` (`S > 0`):** `max(1, round(75 - 12 * log10(1 + S) - 3 * log10(1 + steady_kb_per_op)))` (`join` `W=2, S=1` = **`67`**; `split` `W=0, S=6` = **`61`**; `string_build` `W=9, P=9, S=10` = **`51`**; `sha256_small` `S=50,000` = **`8`**; `form_read` `S=91,117` = **`2`**).

**PR gate that prevents raising the allocation ceiling (or dropping the score):** because counts are
deterministic (unlike `ns/op` timings on shared GitHub runners), **A0** wires them directly into PR
CI across both repository surfaces:

1. **Main `loft` PRs ([`.github/workflows/ci.yml`](../../../.github/workflows/ci.yml) Linux `corpus` leg + `make alloc-census` in `make ci`):** runs `python3 bench/portal/alloc_steady.py --core --check --ratchet-vs origin/main` over all `23` in-repo `bench/*` suites (`95` routines, `~15 s` parallel, right beside `rewrite_census.py` and `walk_census.py`).
2. **Library PRs ([`.github/workflows/library-ci-reusable.yml`](../../../.github/workflows/library-ci-reusable.yml)):** when `${{ matrix.package }}/bench/bench.loft` exists, runs `alloc_steady.py --package ${{ matrix.package }} --check --ratchet-vs origin/main` (`~2 s` per package) on every `loft-libs-*` PR.
3. **Anti-raise baseline diff check (`--ratchet-vs <base-ref>`):** compares **both** live counts against `bench/portal/alloc_steady.tsv` **and** the PR's `alloc_steady.tsv` against `<base-ref>:alloc_steady.tsv`.  `--bless` on a PR may only **tighten** rows (`S` or `W` falls, `score` rises, or a new routine enters **clean**); any commit that raises `S`, lowers `score`, or adds a new **none** routine fails the PR unless the TSV row carries an explicit `waiver=loft#<issue>` receipt with a reason.

### What of A0 is built

`python3 bench/portal/alloc_steady.py --libs` measures the in-repo benches (`bench/NN_*`) and
every library bench a checkout holds — `229` routines — and `--check`s them against
`bench/portal/alloc_steady.tsv`; `--sites N` names the loft LINES behind a routine's
steady-state calls and `--warm N` those behind its one-time ones.  A call stack is **initial**
or **later** by one test: its count is the same at `n = 2` and `n = 6`, or it grows with `n`.

- The probe ([`alloc_probe.c`](../../../bench/portal/alloc_probe.c)) stands between the ship
  lane's unchanged unit and libc, so no runtime header carries a hook.
- The line comes from the unit's debug information, inlined frames included: the unit is
  written with `loft --emit-c <out.c> --emit-c-lines`, which adds `#line` markers and changes
  no code (`tests/c_emit.rs`); `--no-lines` measures the unmarked unit, and its table is the
  same one.
- A row is paired with its loop by time: the interval between two clock readings is as long
  as the time the row printed, since both come from the same two readings.
- Every run gets one hash seed (`LOFT_HASH_SEED`): a hash table's growth depends on its seed,
  and without it a count moved between runs.

Still owed by A0, in the order they matter:

1. **The cold flush at `t0`** — a routine that runs after another in the same bench finds its
   pools warm, so its `I` and `W` are understated; `S` is not affected.
2. **A library's native part that is a shared library** is counted only up to the call into
   it; a `[c] shim` is compiled with the unit and counted.
3. The `P` figure, the score, the `--ratchet-vs` gate and its wiring into CI.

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
| **A0 — Two-phase Near-NASA score & PR anti-raise ratchet** | S | Add `bench/portal/alloc_steady.py` + `bench/portal/alloc_steady.tsv` measuring `(I, W, P, S, L, verdict, score)` via the cold-flushed `loft_ticks(cx)` window (`n = 2, 6, 14`) plus corpus `% Near-NASA`, median, and P10 score, and `--sites N` listing the loft source lines that claim in the steady-state window; wire `--core --check --ratchet-vs origin/main` into `ci.yml` / `make ci` and `--package` into `library-ci-reusable.yml`. | Planting a per-iteration `malloc`, a live-block leak, OR editing `alloc_steady.tsv` on a branch to raise `S` or lower `score` without `waiver=loft#<id>` fails `alloc_steady.py --check --ratchet-vs origin/main`; a closure planted in a clean routine that claims per call is named by `--sites` at its own line; the counts of a build with line attribution equal those of one without; baseline records `186 / 229` (`81.2%`) at `score >= 80`. | Next |
| **A1 — C1: a call's scratch lives in its frame** | S | One helper for inline room with a heap fall-back in `src/c/`; the split table's index (F1), the struct parser's frame stack (F4), the prepend scratch (F7), the `#c` text copy up to `512 B` (F3, in `src/c/mod.rs`), and file paths (F9) if it is one line per site. | `hex_form/form_read`, `hex_body/rig_read`, `map_json`, `zttext/invert` and `crypto/sha256_small` become **clean**; `markdown/render` falls to `17`/op; a call past each bound still answers right (a split of `33` pieces, a struct nested `9` deep, a `513 B` text) on both backends and under ASan. | Next |
| **A2 — C2: settled buffers kept by their context** | M | Kept large text blocks with capacity adoption in `src/c/loft_text.h` (F5), kept arena spill blocks (F8), a taken-and-given scratch for the ordered hash walk (F10), parking for frame-local record arrays (F11), and the large remainder of F1 and F3; every one bounded and off under `LOFT_TP_OFF`.  First: the F5 reason census, so that a rewrite takes the sites it can. | `07_string_build`, `html/escape_html_blob`, `crypto/base64_to_bytes`, `13_stdlib_text/{format_num,replace,join}`, `zttext/flow_layout_full`, `15_stdlib_keyed/hash_walk` and `catalog_churn` become **clean**; a `@falsified-at` use-after-free probe still faults under `--poison`; `live_bytes(n=64) == live_bytes(n=2)`. | Next |
| **A3 — C3: `par` state built once per context** | M | A worker pool, job tables and result buffers kept on the starter's `loft_cx` (F6, `src/c/loft_keyed.h`), preserving `@FR-C-Own`; a job-owned buffer for a worker's text results (F2), after its design question is answered. | The six `par` routines become **clean**; `tests/par_contexts.rs` (TSan + `no_state_is_a_thread_local`) passes. | Next |
| **A4 — What is left** | S | Re-measure; for each routine still **none** (F12, `expr_render`, whatever the cures missed) either a cure from the same three rules or the annotation with its mitigation. | No routine reads **none** without an annotation at its site. | Next |
| **A6 — Mid-plan & closing validation pass + standing `M-perf-pass` bar** | S | Run the five-gate bar-preservation audit twice — as a mid-plan checkpoint after **A2** and as a closing gate after **A4** — and wire `alloc_steady.py --check` into `M-perf-pass` ([RELEASE.md](../RELEASE.md)) so new stdlib and library routines cannot silently lower the bar after `@PLN244` closes. | All five validation gates below pass on `gcc` and `clang` with zero loosened `(Perf-Weight)` / `alloc_steady.tsv` thresholds, zero Valgrind/ASan/TSan leaks or masked UAFs, and zero un-advised `(Perf-Teach)` library rewrites. | Next |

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

1. **A0** first: pins the `229`-routine steady-state allocation and `n=64` live-byte ratchet so
   every later sub-arc ratchets `alloc_steady.tsv` strictly downward and no unrelated PR introduces
   new **none** routines.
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

1. **Cap on large-text high-water retention in `loft_cx` (A2):** keeping 2–4 large text buffers per
   `loft_cx` up to `4 MiB` each bounds worst-case idle retention per context to `<= 16 MiB` while
   covering every corpus and benchmark workload (`07_string_build` peaks at `4 MiB`); confirm
   against `LOFT_MEMORY_LIMIT` test ceilings before raising further.
2. **Nested `par` worker pool sizing (A3):** a top-level `loft_main_cx` pool of `N = cpu_threads - 1`
   persistent workers covers all non-nested `par` loops with zero spawns; nested `par` inside a
   worker (`@FR-C-Nest`) can either run inline when the outer pool is saturated or keep its current
   on-demand spawn path so thread count stays bounded.

3. **Recursive routines (Rule 1's memory side):** a recursion's claims settle only when the
   measured calls stay at or below the depth already reached.  Open: whether the benchmark rows
   with recursion (`01_fibonacci`, `21_tree`, `22_expr`) hold their depth constant across
   `n = 2, 6, 14`, or need a depth figure beside `S` to read their verdict.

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
