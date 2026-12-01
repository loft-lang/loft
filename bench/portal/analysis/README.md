# Performance analyses — where the work stands, and how to resume it

The portal (`doc/claude/PERF_PORTAL.md`, `make perf-portal`) says WHICH classes are slow.
The files here say WHY, price what could be done about it, and record what was built.
@PLN158; the rewrites' rules are `doc/claude/formal/rewrites.md`.  Where an analysis finds
the twin winning by something loft cannot say, that is the unit to price — `(Perf-Gap)` in
`doc/claude/formal/performance.md` — and the twin stays as written.

**The goal (owner, 2026-10-30): fix the WORST performers** — the routines furthest above their
Rust twin on the C ship lane, library benches included ([`c-libraries.md`](c-libraries.md) holds
the current ranking).  They are fixed by GENERAL optimisations only, never a rewrite fitted to one
routine, and the MEMORY MODEL comes first: store resolutions, copies, claims and frees, buffers,
headers and record addresses before operator-level or call-overhead levers.  So a worst row is
profiled, its gap split into memory-model and other causes (as [`top5-memory.md`](top5-memory.md)
does), and the general mechanism behind the largest memory-model share is built first; a gap that
is a library's own algorithm goes to that library's stream.

**Start from [`worklist.md`](worklist.md)**: every routine over the 3× bar, sorted by what is
known about it — a priced path under the bar, a priced path that ends above it, or no price —
with the units in build order and the file below that priced each.

| file | class | state |
|---|---|---|
| `hosts-2026-11-09.md` | the laptop's full C ship pass after @PLN219, and why the Mac read its seven over-2.7× routines 0.3–1.4× higher than the laptop | **MEASURED 2026-11-09** — 220 routines, ship median 1.33×, one over 3× (`lru_mixed` 3.62×, never measured here before: core 23 is newer than the laptop's last table); the other six of the Mac's seven are the platform and a stale library checkout; `fibonacci` and `string_build` lost ground to the C's per-frame fn-ref mark |
| `table-handle.md` | the C runtime's keyed operations through one checked table handle per collection place (`R-TableHandle`): the invariant, the generation sites, the emitter's one decision, the failure paths and the build steps | **DESIGNED** — priced on `lru_mixed`: checked handle −7.7 %, proved handle −9.7 %, runtime memo −2 %; not built |
| `c-libraries.md` | every library bench on the C ship lane against its Rust twin | **MEASURED 2026-10-30** — median ≈ 1.6×, 13 rows over 3.5×; three BUILT the same day (`base64_to_bytes` −71 %, `keys_near` −78 %, `render_inline` −28 %); the order names the ports left (`R-AppendTwin`, `R-Destination`) |
| `c-3x-bar.md` | the C99 lane against the owner's next-release goal: 3× as the bug bar | **ASSESSED 2026-10-28** — both ship lanes under 3× (worst 2.93× gcc, 2.70× clang); the bar is reliable once every ship row is at or under ≈ 2.7×; the three rows left in order (`slope_path_with_undo`, `map_json`, `par`) and how to measure |
| `top5-memory.md` | the five worst C ship rows (`map_json`, `par`, `interp_fib`, `slope_path_with_undo`, `grouped_fill_find`), each gap split into memory-model and other causes | **PRICED 2026-10-29** — a header lost to the loop's own append is the shared mechanism (`interp_fib` −31 % gcc / −39 % clang cycles held); `grouped_fill_find` ≈ 85 % memory model, `par` ≈ 3 %; the build order closes the file |
| `c-store-gaps.md` | the C99 lane, every class | **MEASURED 2026-10-26, NOT PRICED** — 79 routines, median 3.40×, 37 over 3.5×; the C is 3–15× behind NATIVE on most of them, so each gap is a port of a rewrite or runtime routine native already has; the order starts with the push window |
| `keyed.md` | keyed (3.5×) | L1–L7 BUILT; what is left is store-format and data-structure work, priced there |
| `records.md` | record-field, record-build | analysed and **R1–R7 BUILT** (§ Built has the table and what the building found); **2026-09-27:** an appended builder's HEAP record lands in its element (`panel_build` −20 %) and the seven-field accessor rides the value path (`slope_path_with_undo` −49 %) — both in § Built (2026-09-27); `resolve_move` (10×, the same accessor) is the next row to re-read; **2026-09-28:** R8 BUILT — a NESTED record rides the tuple (`sphere`-shaped probe −37 %; § Built 2026-09-28), the rows it stands behind wait for the x86-64 re-measure; **2026-09-29:** the four slow rows PROFILED — half of each is store lifecycle, and each elimination rule's decline reason is named (§ The record lifecycle, profiled); the order there starts with callee write sets by store identity |
| `vector-build.md` | vector-build (7.5×, the worst class) + four levers beside it | **V1–V3 BUILT** (§ Built: push 0.47×, comprehension 1.70×, grid 2.81×, f32_build 1.49×) and **F1 BUILT** (record_update 4.62× → 1.60×; NOT chunk_lookup, whose loop hoists nothing); C1 priced, not built — the next work, ON ITS CORRECTED CONDITION ("no `CallRef` reachable" is not sufficient: `OpFreeRefOrHandUp`, in a capturing lambda's body, registers a store too — list every registrant as a blocker); T1 priced (−45 %) but RE-SIZED: it needs the "text variable is a `&str`" notion given one home first (six inline sites, three shipped bugs) |
| `libraries-wide.md` | every class, from eleven libraries' own benches | **MEASURED 2026-09-24, NOT PRICED** — 32 rows, median 3.80×; text-build (the per-character append) and a constant vector literal rebuilt per call are the two class-wide gaps it found |
| `alloc-temp.md` | alloc-temp (11.5×) and the vector-build rows that are a temporary minted per call | **MEASURED 2026-09-25, `(R-WorkBuffer)` BUILT** (§ Built: scalar-element vector locals, pooled per frame, promotion transitive); left: record and text elements, result buffers, the 28 hand-offs, the allocator shave and the fn-ref result buffer, priced there |
| `round-3.md` | after the five units — text walks, the call frame, a nested in-place write; two rows measured UNATTRIBUTABLE | **W1, W2, C1 (`(R-GuardFree)`) and P1 BUILT** (§ Built, § Order); the single-row harness attributed `mesh_aabb` and `enum_match`; `smooth`, `sort`, `grid`, `copy`, `catalog_churn` remain unpriced |
| `word-count.md` | the INTERPRETER against Python on `bench/08_word_count` (5.16×, the one row of the original suite Python still wins clearly) | **levers 1–2 BUILT 2026-10-02** (−27 %, now 3.8× Python: `(R-DischargeInto)`, `(R-KeyList)`); priced first — the `?? ""` text discharge copies each word twice (−24 %, an exact IR rewrite), the key list is rebuilt per lookup (~−7 %), the SipHash per lookup is structural; native's 3.23× is the generic `Content` lookup (`keyed.md`) |
| `under-10x.md` | the 15 routines at 10× or worse on the 2026-10-02 run, across eight classes | **PRICED, NOT BUILT** — fourteen fixes (F1–F14), each with its declining site and a hand price; F1 (`atan2` read as a store writer, `roof_match` −72 %) is two lines; the per-routine table says which fixes each row needs to clear 10× |
| `rules.md` | every rule, from the RULES' side: the declines traced on the benches, the shapes with no rule, the instruments' gaps | **AUDITED 2026-09-28**; its § Change is DONE the same day (the census counts 49 of 51 rewrites, the two native rewrites with no switch entry documented, seven homeless traces given a home, the `(R-Const)` panic filed as loft#1729 / D-rw-6); what is left is its § Optimise: the growth-blocked record pointer first, then the clauses each class file prices |
| `apart.md` | the (R-Apart) instances, priced on the rows the design named: `mat4_mul` (instance 2) and `rig_world_frame3` (instance 3), plus a triage of every other throwaway-shaped row | **PRICED 2026-10-04, NOT BUILT** — instance 2 `mat4_mul` 38 → 4.9 ns a product (4.8× → 0.63× Rust); instance 3 is an INLINE BUFFER, never a bare `Vec` (a `Vec` was +37 %, a stack buffer −48 %) |
| `refusals.md` + `refusals/` | the decline census's refusals priced in the hot functions of the slowest ship rows: which loosening of an existing rule would make a real program faster | **PRICED 2026-11-30 (instruction counts), NOT BUILT** — `(R-Header)` misses `&vector` parameters (`field_digest` −71 %), `(R-RecPtr)` misses the `!` discharge (`parts_fill` −20 %) and refuses `bound null` (`slope_path_with_undo` −9.4 %), `(R-TextBorrow)`'s versioned clause (`parse` −4.8 %); four of the five rule finds are invisible to the census; the largest refusal counts cost nothing |
| `recptr-remainder.md` | `(R-RecPtr)`'s growth refusals — the decline census's largest count — classified by cause and two forms hand-priced on `panel_build` and `composite_hash` | **MEASURED 2026-10-20, NOT BUILT**: neither form moved its row; the count is not the cost |
| `handoff-2026-10-16.md` | the stream's state at the laptop's reset: built since, next in order, local-only state, checks after the upgrade | superseded by `handoff-2026-10-20.md` |
| `deferred-copy.md` | `(R-DeferredCopy)`: the self-host's `prog = callee_prog` copy, 46 % of its run | **BUILT 2026-10-29, ON by default** — the owner's form: 3c (the bind is a move) + 3b (an index compare at a write rooted at the viewed vector), the flag as fallback; only views read after a copy point are moved; fib(25) gcc −69 %, clang −66 %, mix/collatz within 1 % |
| `handoff-2026-10-28.md` | the C backend toward 3× (checked and ship), today's rules, and the deferred copy half-built (opt-in; form settled 2026-10-28 → `deferred-copy.md`) | **CURRENT** resume point |
| `handoff-2026-10-20.md` + `gap-sweep/` | `make gap-report` across the 47 routines over 3×: each row in twin units, the inlined runtime by mechanism | superseded by `handoff-2026-10-28.md` |
| `static-link.md` | native-boundary: a library's Rust linked into the binary (`--static`), and the 2026-10-24 gap sweep on the ship form | **MEASURED 2026-10-24**: ship median of the class 1.45× static against 2.24× checked dynamic; loft#2162 fixed on the way; static only in the ship build (owner): development keeps the precompiled, dynamic libraries |
| `over-3.5x.md` | the eight rows over the proposed 3.5× cut (2026-10-23): where each gap lives (`gap_report.py --lean`) and the lever to ≈ 2.5×, which need the null-int decision | `par` PRICED (−39 % with its NaN test gone: the lost unroll); the rest estimated from instruction shares |
| `over-9x.md` | the five rows over 9× on the 2026-10-05 run (`header`, `decode`, `flow_layout_full`, `draw_bezier`, `check_request`), by MECHANISM | **PRICED 2026-10-05, NOT BUILT** — every row reaches 3.6–4.8× by hand except `check_request` (≈5.5× by `decode`'s ladder, clearly under only with texts kept in their slots); four new rules drafted in rewrites.md § Proposed (`(R-FoldCompare)`, `(R-Destination)`, `(R-FnRefValue)`, `(R-ViewReturn)`) and seven clauses on existing ones; the edit scripts under `over-9x/` |

## The method: an optimized example first, then the rule (owner, 2026-10-31)

A row is made faster by writing the target first, in the emitted code, and only then the rule.
Measured on two arcs the same night: `check_request` went design-first (two hours of plans and
plumbing for `(R-Transient)`, abandoned — it duplicated `(R-DecodeView)`), `encode_bytes`
example-first (30 minutes of hand edits, a rule written in three minutes, built in two hours,
−38 %).  The loop:

1. **Profile the row**, and ask the rules for each lever it suggests BEFORE any edit
   (`grep` `doc/claude/formal/rewrites.md`, `src/lower/`, `src/opt/`): a mechanism one backend
   already has is a port, not a design.
2. **Hand-edit the emitted code one lever at a time**, A/B each step against the previous one
   with the hashes unchanged.  A step that measures nothing has disproved a reading of the
   profile; keep it in the table.
3. **Price each lever in the form the generator will EMIT** — wrappers, prologues and calls
   left as they are.  An edit that also inlines or bypasses a call is a SEPARATE step: the
   `encode_bytes` price (1.94×) included `head` inlined, which the rules do not do, and the build
   landed at 4.4× until that lever is built too.
4. **Write the rule from the priced form**: the mechanism as the hand edit has it, the
   soundness argument, the price, the switch, the cells and their plants.
5. **Build to the hand form** and compare the emitted code against it; the price is the
   acceptance bar.

**Which compilers, when (owner, 2026-10-31).**  A row being optimised is priced and A/B'd on
**gcc and clang** — compiling one program twice is cheap, and it shows where clang lags or a
lever helps one compiler only (`(R-Inline)`'s twin clause: gcc −55 %, clang nothing).  The BIG
runs — `ab_all.sh` over every library, the full `bench/stats.py` table — are **gcc only**; a
full clang run is taken every couple of days, not per change.  A gcc table stores its rows in
`bench/portal/local/<library>/<routine>.tsv` (the history the next table is compared with).

## Where to resume (2026-09-28 evening, branch `157-native-4x`)

**Superseded by [`handoff-2026-10-20.md`](handoff-2026-10-20.md)** (and before it [`handoff-2026-10-16.md`](handoff-2026-10-16.md)) — the state when the laptop was
upgraded and restarted: what was built since, what is next, and what to check after.  The rest of this section is the 2026-09-28 resume point, kept as written.

**The rules are audited** (`rules.md`) and its § Change is done: the census counts 49 of
the 51 rewrites (`make rewrite-census` names a drop in any of them), the switch docs are
complete, and the `(R-Const)` panic is loft#1729 / D-rw-6 (open — fix it, the copy road the
rule names, before the PR).  Its § Order 2 is built: a growth is judged per STORE
(`(R-Base)`'s growth clause, `hoist::StoreFacts`, `LOFT_NO_DISTINCT_GROWTH`), six bench
functions gained bases: `bfs_flow` −27 %, `mesh_emit` −17 %, `sort_floats` −14 %, same hashes
(`rules.md`'s decline table has the row).  The four functions the audit named need two further clauses, both
in `rules.md`'s decline table: the heap-record rebind mint (`make_map`: `OpDatabase(ck, …)`
on a fresh local blocks the hoist) and the "bound null" window (`panel_build`: a buffer
pre-initialised null, minted later, takes no address).  Those are next — and before them, `records.md` § The record lifecycle, profiled (2026-09-29):
half of every slow record row is mint / claim / copy / free of records the Rust twin keeps on
the stack, each elimination rule declining on a NAMED condition; its § Order's first item is
BUILT the same day (§ Built 2026-09-29: the callee's own buffer is a fresh record —
`resolve_move` 14.0× → 5.3×, `emit_to_material` 10.6× → 8.1×); next in that order are the
destination-directed builds (`panel_build`'s three locals) and the appended tuple
(`vertex`); `smooth` of loft#1570 went 5.4× → **2.67×** here in four steps the same day
(`records.md`'s smooth paragraph: the window, the callee admission with the hoist's own
allowances, and two shaves on frees) — under the bar on this box, the x86-64 laptop's
measurement closes the issue.  `make perf-check` (before a commit) and `make perf-trend`
(the committed history) are the two instruments this arc added for the next mover.  The branch was A/B'd against
`origin/main` on this box on the way (`rules.md` § Measured on the way): 71 of 79 routines
within noise, the three movers explained, none a regression.

## Where to resume (2026-09-28, branch `157-native-4x`)

**R8 is built** (`records.md` § Built 2026-09-28; `formal/rewrites.md` `(R-ValueRecord)` § The
nested clause): a record of scalars and inline sub-records of scalars — mesh3d's `Vertex`,
game_protocol's nested message pair — is returned, bound and passed as its tuple.  Next in
that line: re-measure the portal on the x86-64 lane and read `msg_ping` (11×, a nested pair
returned by value, nothing else), `sphere` (14.5×) and `mesh_to_floats` (21×) first; then the
push-window delivery of a tuple into an appended slot (`(R-PushRec)`'s clause after this
one: `add_vertex` still mints, writes eight fields through `store_mut` and finishes).  Beside
it, unchanged from below: `resolve_move`, `panel_build`'s per-frame free, `(R-WorkBuffer)`
(`alloc-temp.md`).

## Where to resume (2026-09-27, branch `157-native-4x`)

**The two consumer rows moved today** are in `records.md` § Built (2026-09-27): `v += [mk(…)]`
over a record WITH heap fields builds in the element (`panel_build` 6.7 → 5.4 ms), and the
value-record family took a seven-field `Hex` through a `return v[i]?` exit, a field write on
the local and a setter's terminal copy (`slope_path_with_undo` 572 → 293 µs).  Next in that
line: `resolve_move` (10×) calls the same accessor — re-read its row; `panel_build`'s rest is
the per-frame free of the previous `Panel` and the constant list copied into `lb_items`.
The section below is the 2026-09-22 hand-off it extends.

## Where to resume (2026-09-22, branch `157-native-4x`)

**1. The gates are green.**  The local `make ci` cannot run on the measuring laptop (killed
for memory during its compile), so the gate is the GitHub one, run without a PR:

```bash
gh run list --workflow ci.yml --branch 157-native-4x --limit 3
gh run view <id> --json jobs --jq '.jobs[] | select(.conclusion=="failure") | .name'
gh run view <id> --log-failed | sed 's/\x1b\[[0-9;]*m//g' | grep -E "^\S.*\s+FAIL \["   # the test names
gh workflow run ci.yml --ref 157-native-4x -f os=ubuntu-latest                          # a fresh one
```

Green, 21 jobs each, ASan included: R1–R7 (`35654730666`), V1–V3 (`35660794064`, head
`ccfd90fd2`), F1 (`35663137897`, head `1e458f9f8`) and the bounded sum (`35691737133`, head
`87089b1fb`).  After that: loft#1593 + E + the `i32`-alias follow-up + the ratchet fix — the head
`43eff5517`, gate `35702651817`, GREEN 21/21.  (The first #1593 gate was red on two tests
outside the corpus runners — an `error_messages` golden that caught a real regression, and a
`runtime_logging` test — which is why a PARSER change runs `find_problems.sh --subject parser`
and `--subject runtime` before its push, not the corpus runners alone.)  ⚠ Read a run's `createdAt` beside `date -u` before calling it slow: a
healthy six-minute-old run was nearly reported as hung on a wrong sense of elapsed time.

If a new run is red, check these FIRST — each made an earlier run red:

- **pins moved by a LATER lever.**  A pin suite was last run before the lever that moved
  its counts (R4's mint windows on the R2/R3 cells' own appends, R5 on `v.nrm = v.pos`, R7
  on the enum cells, R1 on the two @PLN157 cells that pinned the old field-path boundary).
  Every VALUES test had passed throughout.  After any hoist-family change, re-run ALL of
  them, not the one being worked on:
  `for t in field_mint iteration_base nested_field mint_window copy_in_place leaving_free
  enum_record record_push group_push record_ptr mint_hoist element_first push_hoist
  vector_base twin_base scalar_hoist callee_inputs view_header emission_audit
  complete_write move_append retbuf_adopt loop_record loop_buffer literal_hoist; do cargo
  test --release --test $t 2>&1 | grep "^test result"; done` (seconds each once built).
- **`make optional-ratchet`** (`@FR-N-Shape`): a new function that names `Type` variants
  must peel the scrutinee (`.base()` / `.peel_link()`).  Advisory job, real finding.
- **a new `tests/*.rs` binary must be named by a subject** in `scripts/test_subjects.sh`
  (`doc_hygiene::every_test_binary_matches_a_subject`).
- **the browser bundle** (`doc/pkg`) is stale whenever `default/*.loft`, `src/compile.rs`,
  `src/native.rs`, `src/wasm.rs` or `src/engine_host.rs` change: `make wasm`, commit it.
- `browser_kernel_one_script_differential` failed ONCE on a first try and passed on retry
  in that run; treat a single first-try failure there as a flake, a repeated one as real.

**2. Then `round-3.md`, in its own order: W1 + W2 (the text walks; W2 carries T1's
refactor), the single-row harness, then C1+ and P1.**  The portal was re-measured at
`8009e8c5b` after all five units (every routine 1.85×, shipped 1.63×).  V1–V3, F1, the bounded sum and E are built; loft#1593 is fixed
on the way (a tightening — the `imaging` library's own tests owe seven `?? 0` cures, its src
none; reported in `types-history.md` D-Narrow-Limit, not edited there).  Build
each as the record-shapes levers were built — a clause of an existing rule, a switch, cells
(`tests/scripts/158-*.loft`), emission pins (`tests/*.rs`), a sabotage whose result is
written into the cell file as MEASURED.

**3. Not work** (priced negative or a design question; do not re-derive): ~~a guarded plain
`sum` is slower~~ — RE-PRICED at −69 % and BUILT 2026-09-22 (`(R-BoundedNest)`'s reduction
clause, `LOFT_NO_BOUNDED_SUM`; the first price was a separate checked pass on the wrong function); `split`'s collected pieces are a text-representation question; `keyed`'s
remainder is structural; `mesh_aabb`'s rest is the null-aware float compare.

## What this arc learned, that the next one should start from

- **Hand-price the emitted Rust BEFORE building.**  `bench/portal/hand_price.sh` compiles
  an edited emission with loft's own release flags.  R2's first build skipped this, took
  the address from the element's `DbRef`, and measured +46 % SLOWER; the hand-priced form
  (address from the INDEX) was −49 %.  Edit by script, one function, and keep the hash.
- **A cell that cannot fail proves nothing — run the sabotage, and believe a green one.**
  Three sabotages changed nothing on their first run: small cells never reallocate a store
  inside a window (R4 → cell `m4b`); a `?` discharge buffer is itself a whole-type write
  that evicts the same scalars (R5 → `c3b`); and one rule no program can make answer wrong,
  so it is falsified over synthetic IR (R6 → `hoist::free_order_tests`).
- **`LOFT_HOIST_VERIFY=1` has blind spots.**  It compares an ADDRESS or a HEADER with a fresh
  derivation: an offset summed wrongly re-reads the store at the same wrong offset (closed
  for nested fields: `vector::path_read_verify`), and an ABSENT answer has nothing to be
  compared with — there the interpreter is the falsifier.
- **Compute a cell's expected value; never write a plausible number.**  Every guessed
  expectation in this arc was wrong, and the interpreter was right each time.
- **An exclusion written for ONE rule's reason gets read by all of them.**
  `plain_record_type`'s refusal of enums is `(R-Scalar)`'s (type, offset) key problem; the
  push header and the record address never had it.  Ask whose reason a gate is.
- **A portal row that reads slower is a claim to A/B, not to explain.**  `fibonacci` +16 %
  and `replace` +23 % against the previous page were both between-session variation: the
  emission was byte-identical with every new switch off, and a build of the pre-arc commit
  measured the same in the same sitting (`git archive <commit> | tar -x -C <dir on DISK>`,
  `CARGO_TARGET_DIR=<dir>/target cargo build --release --bin loft`, then
  `bench/stats.py --only N --loft <dir>/target/release/loft`).
- **A row that reads slower on a function the change did not touch: compare the MACHINE CODE,
  not only the emission.**  `entity_tick` read +6 % after the push window, reproducibly, on
  one core, interleaved, on a same-build pair — with its emitted Rust byte-identical.  `nm -S`
  + `objdump` on both binaries: same size, same 990 instructions, same 26 loops, a different
  base address, every loop head shifted by 16 mod 64 (the hottest, 9 back-edges, from 16 to
  32 mod 64).  Code alignment, exposed by three OTHER functions changing size — not the
  rewrite's doing, and not a regression to chase in it.  Between-session drift is the other
  class (keyed +8–11 % on native with FLAT ratios: the Rust lane moved with it, and the lane's
  emission was byte-identical under the new switches).  Separate the two before explaining
  either: a flat ratio says machine, an identical function at a new address says layout.
- **The measuring laptop runs ONE heavy job at a time**, and `/tmp` is RAM: a build tree
  there is memory.  `scripts/find_problems.sh --changed` falls back to the long curated set
  while `loft-ffi/Cargo.lock` sits untracked in the tree; run named test binaries instead.

- **A slow path that takes a `&DbRef` keeps the record in memory for the whole loop.**  An
  outlined (`#[cold]`, `#[inline(never)]`) helper the optimiser cannot see into makes every
  `DbRef` handed to it by reference live in a stack slot; on x86-64 its fields are then
  written narrow and read back wide every pass, a store-forwarding stall per element that
  arm64 barely shows.  `rec_set`'s refusal path took one: `timer_spend` 13.9× on x86-64
  against 3.7× on the Mac, 3.2× once it took the fields by value.  A host gap in loft's own
  lane with the twin level is the tell; `perf annotate` shows the stall as the load after a
  narrower store to the same slot.

## Tools used here

`python3 bench/stats.py --only <lane>` (one lane as statistics; `--tsv` to keep a run) ·
`make perf-portal` (every lane, then the page) · `bench/portal/hand_price.sh` ·
`--ship --native-emit out.rs` · the rewrites' own traces (`LOFT_TRACE_RECPTR`,
`LOFT_TRACE_HOIST_DECLINE`, `LOFT_TRACE_BASE`, `LOFT_TRACE_CHAIN`, `LOFT_TRACE_PUSH_FILL`) ·
`scripts/emission_audit.py <emitted.rs>` (one holder per path, live headers and bases).
