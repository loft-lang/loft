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
`43 / 229` (`18.8%`) benchmark routines and cutting internal store-slot churn on the portal's
remaining `OVER` rows, gated by an explicit mid-plan and post-plan validation pass (**A6**) so no
correctness, sanitizer, memory-ceiling, teaching-corpus, or wall-clock bar is lowered along the
way.

## Effort + design

- **Effort:** MH (seven `S`–`M` sub-arcs **A0–A6**, ordered by mechanism reach plus mandatory mid-plan and closing validation passes)
- **Design:** ✓ (all `61` core and `loft-bench-libs` suites measured post-warm-up; every Tier C offender attributed to its exact C runtime or library site)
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
validation will ask an annotation for, and `--lines` names the line the mitigation has to speak
to.  The `waiver=loft#<issue>` receipt in `alloc_steady.tsv` answers another question — whether
a PR may raise a count — and is no mitigation.

**Compliance classes for Rule 3.**  Each measured routine gets one of three verdicts, read off
the grade defined under [Two-phase Near-NASA measurement](#two-phase-near-nasa-measurement-0100-score-and-pr-anti-raise-gate):

| Verdict | Grade | What the run showed |
|---|---|---|
| **full** | `N0` | no claim after initialisation at all: `W = 0`, `S = 0`, `0` internal `stores/op` |
| **partial** | `N1`, `N2` | the near-NASA target: every steady-state claim is served by an older allocation, so `S = 0` and `L = 0` |
| **none** | `N3`, `N4`, `LEAK` | the OS heap is hit on every steady-state call (`S > 0`), or live blocks drift (`L > 0`) |

## Probed baseline and single-home invariant

**Invariant:** once a routine has warmed its working contexts over both input parities (`r = 0, 1`),
every subsequent steady-state invocation at or below its prior high-water workload performs **`0` OS
`malloc`/`calloc`/`realloc` calls** (except under explicit sanitizer/poison modes `-DLOFT_POISON` /
ASan / `-DLOFT_NO_TEXT_POOL`, which deliberately disable pooling so use-after-free faults stay
loud), and any `par` worker pool setup remains owned by the initiating context (`@FR-C-Own`, zero
thread-locals).

Instrumenting compiled `cship` units across all `61` suites (`95` core/stdlib/consumer + `134`
published library routines = `229` routines) with `-Wl,--wrap=malloc,calloc,realloc,free` plus
store/text hooks and measuring `(count(n=6) - count(n=2)) / 4` establishes three tiers:

1. **Tier A — Pure zero-alloc (`76 / 229`, `33.2%`: `34` core, `42` library):** `0` OS
   `malloc`/`realloc` **and** `0` internal store/record/text-pool claims per call (includes
   `14_stdlib_vector/{push,comprehension,single_scale}`, `graphics/{canvas,fill_polygon,draw_line}`,
   `stage/render_stage`, `mesh3d/mesh_to_floats`, and `game_protocol/msg_ping` via `(R-WorkBuffer)`
   and `(R-ValueRecord)`).
2. **Tier B — Near-NASA high-water reuse (`110 / 229`, `48.0%`: `39` core, `71` library):** `0` OS
   `malloc`/`realloc` per call because recycled `loft_store_t` slots keep `s->buf` / `claims.bits`
   and `tp_blocks` recycles `<= 4 KiB` texts (`81.2%` of all routines and `84.3%` of library
   routines are already Tier A + Tier B).  However, heavy *internal* store-slot mint/free churn
   still drives two of the portal's remaining `> 2.0×` `OVER` rows: `stage/compose` (`4,004`
   recycled stores/op, `3.07×` Rust) and `pluginabi/request` (`10,752` recycled stores/op, `2.34×`
   Rust), plus `cbor/encode` (`13,038` recycled stores/op).
3. **Tier C — Repeated OS heap churn (`43 / 229`, `18.8%`: `22` core, `21` library):** hits OS
   `malloc`/`realloc` on **every** steady-state invocation due to five specific mechanisms:
   - **M1 — `loft_text.h`'s 4 KiB pool cliff (`14` routines):**
     [`loft_tp_class`](../../../src/c/loft_text.h) pools freed texts only up to `4,096` bytes; any
     text `> 4 KiB` calls `free(p)` on drop and re-climbs `16 → 32 → … → N` via repeated
     `malloc`+`memcpy`+`free` every call (`07_string_build` `10` `malloc`s / `8.38 MB`;
     `html/escape_html_blob` `48` / `6.29 MB`; `markdown/{render,extract_headings}` `659` & `48`;
     `17_consumer/map_json` `4,159` / `6.12 MB` [`2.12×` `OVER`]; `zttext/flow_layout_full` `121` /
     `8.06 MB` [`2.62×` `OVER`]; `text2d/wrap`; `13_stdlib_text/{format_num,replace,join}`).
   - **M2 — `par` tearing down worker contexts (`loft_cx_end`) and `cx->no_park` (`6` routines):**
     [`loft_par_job_init` / `loft_cx_end`](../../../src/c/loft_keyed.h) `calloc`s `j->table`,
     spawns OS threads, allocates `64 KiB` `ta_base` arenas, and `free()`s them plus every worker's
     `tp_blocks` pool at every join (`11_par/par` [`2.37×` `OVER`] and
     `19_stdlib_par/par_{map_float,reduce,records}` = `6` `malloc`s / `0.85–1.65 MB` per loop;
     `par_small` = `1,536` `malloc`s / `12.66 MB`; `par_text` = `99,951` `malloc`s / `12.85 MB`
     because workers set `cx->no_park = 1`).
   - **M3 — Repeated `text.split()` materialisation in line parsers (`3+` routines):**
     [`split`](../../../default/02_files.loft) materialises a `vector<text>` costing `6` OS allocs
     per call (whereas `split_walk` costs `0`), and `hex_form::form_read` (`91,117` `realloc`s /
     `23.33 MB`) plus `hex_body::rig_read` (`36,240` `realloc`s / `12.73 MB`) re-split each line up
     to `10` times via `nth_word` / `word_count` / `word_int`.
   - **M4 — `#c` `text` NUL-copy `malloc(len + 1)` + `free` per call (`4+` routines):**
     [`c_binding`](../../../src/c/mod.rs) heap-allocates a NUL-terminated copy on every `#c` call
     taking a `text` (`crypto/sha256_small` = `50,000` `malloc`s/op; `crypto/base64_to_bytes` =
     `2,000`; `crypto/sha256_1m` = `4` / `4.19 MB`; `pluginabi/req_state_b64` = `64`).
   - **M5 — Keyed C side-tables freed on reset (`3+` routines):** recycled `loft_store_t` slots
     keep `s->buf` and `claims.bits`, but keyed C hash/radix bucket tables still `free()` and
     re-`malloc` across churn (`16_consumer_shapes/catalog_churn` `16` `malloc`s / `1.05 MB`;
     `15_stdlib_keyed/hash_walk` `3` / `895 KB`; `reload_and_record` `29` / `2.36 MB`).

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

**Reuse of older allocations is reported, not inferred.**  `S = 0` alone does not say whether a
routine reuses memory or simply claims none, and `S > 0` does not say how much of the routine
already reuses.  Two more figures per routine answer that:

- **`C` (`claims_per_op`):** every claim in the steady-state window per op, whoever serves it —
  OS `malloc`/`calloc`/`realloc`, a recycled `loft_store_t` slot, a pooled text block.
- **`U = (C - S) / C` (`reuse_share`):** the share of those claims an older allocation served
  (`-` when `C = 0`, the `N0` case).  `U = 1.0` is the near-NASA target; a routine at `S > 0`
  with `U = 0.98` has one unpooled path left, and one at `U = 0.0` reuses nothing.

**Each claim is charged to the loft line that made it.**  A row's count says that a routine
claims memory, not where.  `LOFT_ALLOC_TRACE` already writes every store event with the source
line it ran at ([`loft_store.h`](../../../src/c/loft_store.h)); **A0** gives the wrapped OS calls
the same line, so the report lists, per routine, the lines that claim in the steady-state
window with their `S` and `C` — a closure inside an otherwise clean routine shows as its own
line.

**Banded `0–100` Near-NASA Score (`N0`–`N4` / `LEAK`):** keeps steady-state OS freedom strictly
primary (every `S = 0, L = 0` routine scores `>= 80`; every `S > 0` routine is capped at `<= 75`;
any `L > 0` scores `0`):

- **`0` (`LEAK`):** `L > 0`.
- **`100` (`N0` — Exact NASA):** `W = 0`, `S = 0`, and `0` internal `stores/op` (`index_read`, `comprehension`, `cbor/encode_bytes`).
- **`80–99` (`N1` clean / `N2` internal store churn, `S = 0`):** `99 - min(10, round(3 * log2(1 + max(0, W - P)))) - min(9, floor(log2(1 + stores_per_op / 8)))` (`split_walk` = **`99`** [`W=2, P=2`]; `record_append` `W=2, P=1` & `push` `W=3, P=2` = **`96`**; `cbor/encode` `W=5, P=5, stores=13,038` = **`90`**; `stage/render_stage` `W=29, P=15` = **`89`**; `stage/compose` `W=18, P=2, stores=4,004` = **`80`**).
- **`1–75` (`N3` partial reuse `W > 0` / `N4` unpooled `W = 0`, `S > 0`):** `max(1, round(75 - 12 * log10(1 + S) - 3 * log10(1 + steady_kb_per_op)))` (`join` `W=2, S=1` = **`67`**; `split` `W=0, S=6` = **`61`**; `string_build` `W=9, P=9, S=10` = **`51`**; `sha256_small` `S=50,000` = **`8`**; `form_read` `S=91,117` = **`2`**).

**PR gate that prevents raising the allocation ceiling (or dropping the score):** because counts are
deterministic (unlike `ns/op` timings on shared GitHub runners), **A0** wires them directly into PR
CI across both repository surfaces:

1. **Main `loft` PRs ([`.github/workflows/ci.yml`](../../../.github/workflows/ci.yml) Linux `corpus` leg + `make alloc-census` in `make ci`):** runs `python3 bench/portal/alloc_steady.py --core --check --ratchet-vs origin/main` over all `23` in-repo `bench/*` suites (`95` routines, `~15 s` parallel, right beside `rewrite_census.py` and `walk_census.py`).
2. **Library PRs ([`.github/workflows/library-ci-reusable.yml`](../../../.github/workflows/library-ci-reusable.yml)):** when `${{ matrix.package }}/bench/bench.loft` exists, runs `alloc_steady.py --package ${{ matrix.package }} --check --ratchet-vs origin/main` (`~2 s` per package) on every `loft-libs-*` PR.
3. **Anti-raise baseline diff check (`--ratchet-vs <base-ref>`):** compares **both** live counts against `bench/portal/alloc_steady.tsv` **and** the PR's `alloc_steady.tsv` against `<base-ref>:alloc_steady.tsv`.  `--bless` on a PR may only **tighten** rows (`S`, `W`, or `stores/op` falls, `score` rises, or a new routine enters at `S = 0`, `score >= 80`); any commit that raises `S` or `stores/op`, lowers `score` / `grade`, or adds a new `N3`/`N4` routine fails the PR unless the TSV row carries an explicit `waiver=loft#<issue>` receipt with a reason.

### What of A0 is built

`python3 bench/portal/alloc_steady.py` measures the in-repo benches (`bench/NN_*`) and
`--check`s them against `bench/portal/alloc_steady.tsv`; `--sites N` names the loft functions
behind a routine's steady-state calls and `--warm N` those behind its one-time ones.  A call
stack is **initial** or **later** by one test: its count is the same at `n = 2` and `n = 6`, or
it grows with `n`.  The probe ([`alloc_probe.c`](../../../bench/portal/alloc_probe.c)) stands
between the ship lane's unchanged unit and libc, so no runtime header carries a hook.

Still owed by A0, in the order they matter:

1. **The runtime's own claims** — recycled store slots and pooled texts are not counted, so
   `C`, `U` and `stores/op` are absent and a routine with no OS call reads `full?`, not `full`.
2. **The cold flush at `t0`** — a routine that runs after another in the same bench finds its
   pools warm, so its `I` and `W` are understated; `S` is not affected.
3. **Charging to a loft LINE** — a call is charged to the loft FUNCTION (the unit's debug
   information, inlined frames included).  A line needs the unit written with `#line`
   markers, which `--emit-c` does not offer.
4. **The library benches** (`--package`), the `P` figure, the score, the `--ratchet-vs` gate and
   its wiring into CI.
5. **A bench with a timer around all its routines** (`12_drawing`) does not pair its clock
   readings with its rows and is skipped, by name.
6. **One count moved once**: `18_consumer_crawler/slice_shrink` read `I = 22` in one run of ten
   and `23` in the others.  Until that is explained the table is not a gate.

## Composition matrix

Every caching or high-water retention change in **A1–A5** is verified across five non-negotiable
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
| **A0 — Two-phase Near-NASA score & PR anti-raise ratchet** | S | Add `bench/portal/alloc_steady.py` + `bench/portal/alloc_steady.tsv` measuring `(I, W, P, S, C, U, stores/op, L, grade, verdict, score)` via the cold-flushed `loft_ticks(cx)` window (`n = 2, 6, 14`) plus corpus `% Near-NASA`, median, and P10 score, and `--lines <routine>` listing the loft source lines that claim in the steady-state window; wire `--core --check --ratchet-vs origin/main` into `ci.yml` / `make ci` and `--package` into `library-ci-reusable.yml`. | Planting a per-iteration `malloc`, a live-block leak, OR editing `alloc_steady.tsv` on a branch to raise `S` / `stores/op` or lower `score` without `waiver=loft#<id>` fails `alloc_steady.py --check --ratchet-vs origin/main`; a closure planted in a clean routine that claims per call is named by `--lines` at its own line; the counts of a build with line attribution equal those of one without; baseline records `186 / 229` (`81.2%`) at `score >= 80`. | Next |
| **A1 — `#c` `text` stack/high-water-scratch marshalling** | S | In `src/c/mod.rs`, marshal short `#c` `text` arguments (`<= 512` bytes) via a stack `char` buffer and longer ones via a take/give high-water scratch buffer on `loft_cx` (falling back to `malloc` only if re-entrantly held), keeping public library signatures untouched per `(Perf-Cure)`. | `crypto/sha256_small` (`50,000 → 0` OS allocs/op), `crypto/sha256_1m` (`4 → 0`), and `pluginabi/req_state_b64` (`64 → 0`) move to Tier B; `#c` embedded-NUL and callback re-entrancy guards pass on both backends + ASan. | Next |
| **A2 — High-water large-text buffer cache past 4 KiB** | S | Extend `loft_cx` / `src/c/loft_text.h` above `4,096` bytes with a bounded multi-slot large-text high-water cache (honouring `LOFT_TP_OFF` under ASan/`LOFT_POISON`) so freed large texts retain their settled capacity instead of climbing from `16` bytes every call. | `07_string_build`, `html/escape_html_blob`, `markdown/{render,extract_headings}`, `text2d/wrap`, and `13_stdlib_text/{format_num,replace,join}` reach `0` steady-state OS allocs/op; `map_json` and `zttext/flow_layout_full` OS `malloc`s and `cship` ratios drop on `gcc` and `clang`; `@falsified-at` UAF probe faults under `--poison`. | Next |
| **A3 — Persistent `par` worker pool & retained worker `loft_cx` high-water buffers** | M | Replace per-`par` `pthread_create` + `loft_cx_end` teardown in `src/c/loft_keyed.h` with a per-`loft_cx` persistent worker pool whose worker `loft_cx` contexts retain their high-water `stores` table, `ta_base`, `tp_blocks`, and per-worker work-text parks across `par` loops (synced on the initiator before dispatch per `@FR-C-Own`, freed when the starter `loft_cx` ends). | `11_par/par`, `19_stdlib_par/par_{map_float,reduce,records}` (`6 → 0`), `par_small` (`1,536 → 0`), and `par_text` (`99,951 → 0`) reach `0` steady-state OS allocs/op; `tests/par_contexts.rs` (TSan + `no_state_is_a_thread_local`) passes; `11_par` `cship` ratio improves. | Next |
| **A4 — Engine `split` reuse & keyed side-table high-water retention** | M | Retain keyed C hash/radix bucket allocations across `loft_store_t` clear/recycle (`LOFT_TP_OFF`-gated), extend `(R-LazySplit)` / `(R-WorkBuffer)` in the compiler so non-escaping `s.split(c)[k]` / `.len()` calls do not materialise a fresh heap `vector<text>` (`(Perf-Cure)`), and emit a compiler `advice` (`(Perf-Teach)`) before updating `hex_form::form_read` / `hex_body::rig_read` where a single-pass token walk is clearer. | `hex_form/form_read` (`91,117 → 0` `realloc`s/op), `hex_body/rig_read` (`36,240 → 0`), `catalog_churn` (`16 → 0`), and `hash_walk` (`3 → 0`) move to Tier B; `c_sweep.py --asan --poison` and `loft-libs-world` testbeds green. | Next |
| **A5 — Retire internal Tier B store-slot churn on `OVER` rows** | M | Extend `(R-WorkBuffer)` / `(R-Destination)` compiler scratch-store reuse to non-escaping record/text helpers (`(Perf-Cure)`, no manual scratch arguments added to public APIs) across `stage/compose` (`4,004` stores/op, `3.07×` `OVER`), `pluginabi/request` (`10,752` stores/op, `2.34×` `OVER`), and `cbor/encode` (`13,038` stores/op). | Internal `stores/op` on `stage/compose`, `pluginabi/request`, and `cbor/encode` drops by `> 90%`; `stage/compose` and `pluginabi/request` clear the `2.0×` `cship` bar on `bench/stats.py --lanes rust,c,cship`. | Next |
| **A6 — Mid-plan & closing validation pass + standing `M-perf-pass` bar** | S | Run the five-gate bar-preservation audit twice — as a mid-plan checkpoint after **A2** and as a closing gate after **A5** — and wire `alloc_steady.py --check` into `M-perf-pass` ([RELEASE.md](../RELEASE.md)) so new stdlib and library routines cannot silently lower the bar after `@PLN244` closes. | All five validation gates below pass on `gcc` and `clang` with zero loosened `(Perf-Weight)` / `alloc_steady.tsv` thresholds, zero Valgrind/ASan/TSan leaks or masked UAFs, and zero un-advised `(Perf-Teach)` library rewrites. | Next |

## Validation pass — keeping every bar intact during and after `@PLN244`

Run at the **mid-plan checkpoint** (after **A0–A2**) and in full before **closing `@PLN244`** (after
**A3–A5**), then kept alive per release through `M-perf-pass`:

1. **Correctness & sanitizer-sharpness sweep (`make suite`, `c_sweep.py`, `make falsify`):** run
   full interpreter + `--native-c` parity, `scripts/c_sweep.py` under `--asan`, `--poison`, and
   `--strict`, `tests/par_contexts.rs` under TSan, and `make falsify` over every `@falsified-at`
   receipt added in **A1–A5** — confirming that every new high-water cache drops completely out of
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
   fast Tier A/B routines did not regress from cache-lookup branches, and verify no `(Perf-Weight)`
   or `alloc_steady.tsv` threshold was softened or waived to force green.
5. **Post-plan drift guard in `M-perf-pass`:** add `alloc_steady.py --check` to the release
   performance pass (`doc/claude/RELEASE.md`) and `CONSUMER_REVIEW.md` speed-canon check so newly
   published libraries and stdlib additions inherit the steady-state bar instead of drifting back
   into Tier C after the plan closes.

## Phase ordering

1. **A0** first: pins the `229`-routine steady-state allocation and `n=64` live-byte ratchet so
   every later sub-arc ratchets `alloc_steady.tsv` strictly downward and no unrelated PR introduces
   new Tier C churn.
2. **A1 → A2 → A6 (mid-plan validation checkpoint):** small, isolated C-emission and `loft_text.h`
   changes that immediately retire `~20` of the `43` Tier C routines (`crypto`, `string_build`,
   `html`, `markdown`, `text2d`, `stdlib_text`, and the large-text half of `map_json` / `zttext`),
   verified by the mid-plan sanitizer, `LOFT_MEMORY_LIMIT`, and `gcc`/`clang` wall-clock pass before
   touching concurrency or compiler hoisting.
3. **A3** after the mid-plan checkpoint: eliminates the `par` thread/context/text teardown storm
   (`par_text` `99,951 → 0`, `par_small` `1,536 → 0`, `11_par` `OVER` row).
4. **A4 → A5 → A6 (closing validation pass & `M-perf-pass` wiring):** closes the `split` / keyed
   side-table realloc churn (`hex_form`, `hex_body`, `catalog_churn`) and the Tier B internal-store
   churn behind `stage/compose` and `pluginabi/request`, followed by the full five-gate closing
   audit and release-checklist hookup.

## Open design questions

1. **Cap on large-text high-water retention in `loft_cx` (A2):** keeping 2–4 large text buffers per
   `loft_cx` up to `4 MiB` each bounds worst-case idle retention per context to `<= 16 MiB` while
   covering every corpus and benchmark workload (`07_string_build` peaks at `4 MiB`); confirm
   against `LOFT_MEMORY_LIMIT` test ceilings before raising further.
2. **Nested `par` worker pool sizing (A3):** a top-level `loft_main_cx` pool of `N = cpu_threads - 1`
   persistent workers covers all non-nested `par` loops with zero spawns; nested `par` inside a
   worker (`@FR-C-Nest`) can either run inline when the outer pool is saturated or keep its current
   on-demand spawn path so thread count stays bounded.

3. **Line attribution in an optimised unit (A0):** the `cship` lane inlines, so the line a wrapped
   OS call is charged to must come from the unit's own line tracking, as `LOFT_ALLOC_TRACE`'s
   store events do, and not from the return address.  Open: whether that tracking can be on in
   the measured build without changing a count — A0's verify row is the check.
4. **Recursive routines (Rule 1's memory side):** a recursion's claims settle only when the
   measured calls stay at or below the depth already reached.  Open: whether the benchmark rows
   with recursion (`01_fibonacci`, `21_tree`, `22_expr`) hold their depth constant across
   `n = 2, 6, 14`, or need a depth figure beside `S` to read their verdict.

## Cross-arc dependencies

- **[@PLN210](210-c-worst-to-2x/README.md) (Worst C ship routines to 2× Rust):** A2, A3, and A5
  directly attack five of `@PLN210`'s remaining `OVER` rows (`stage/compose` `3.07×`,
  `zttext/flow_layout_full` `2.62×`, `11_par` `2.37×`, `pluginabi/request` `2.34×`, and `map_json`
  `2.12×`).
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
  ratchet and retired Tier C churn classes.

## See also

- [loft-lang/plans#244](https://github.com/loft-lang/plans/issues/244) (`@PLN244`)
- [PERFORMANCE.md § Reuse allocations from a sensible default](../PERFORMANCE.md#reuse-allocations-from-a-sensible-default-grow-only-at-a-new-high-water-mark)
- [GOALS_PERFORMANCE.md](../GOALS_PERFORMANCE.md) — legible cost and near-NASA steady-state goal
- [formal/performance.md](../formal/performance.md) — `(Perf-Like)`, `(Perf-Weight)`, `(Perf-Cure)`, and `(Perf-Teach)` rules
- [THREADING.md § Each thread's own state](../THREADING.md#each-threads-own-state) — `@FR-C-Own` cost-placement rule
- [plans/210-c-worst-to-2x/README.md](210-c-worst-to-2x/README.md) — `@PLN210` `cship` 2× bar worklist
