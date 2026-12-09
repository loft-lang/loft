<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 242 — Settled compiler and runtime layers as Loft libraries

## Status

Open (`@PLN242`, [loft-lang/plans#242](https://github.com/loft-lang/plans/issues/242)) — design and
falsification probes complete; no implementation landed.  `selfhost/src` holds `305` `.loft` files
(`290,349` lines) in one flat package (`selfhost/loft.toml`), with only `selfhost/crt` extracted as
a library.  Because rule `#460` (`src/main.rs`) never builds a hosted C unit for the package owning
the entry file, none of `selfhost/src` runs as a prebuilt `@PLN206` hosted C `.so` unit during
development, and per-stage entry binaries still pull massive transitive `use` closures (`elab.loft`
`121` files / `152,203` lines / `52+ s` `--check`, `scoped.loft` `96,607` lines, `cgen.loft`
`90,565` lines, `passed.loft` `63,889` lines, `run_front.loft` `246,577` lines).

## Goal

Package the settled leaf and backend layers of `selfhost` (`loft_syntax`, `loft_ir`,
`loft_testkit`, `loft_vm`, `loft_bgen`, `loft_opt`, `loft_cgen`) as standalone Loft libraries
(`loft.toml`) with enforced `pub` contracts, fast isolated testbeds, prebuilt `@PLN206` hosted C
units, and per-library front-end IR caching, while retiring the superseded
`lib/{lexer,parser,code,testlib}.loft` modules and leaving the high-churn Stage 1a frontier
(`el*`, `scope*`, `store_records*`, `ir_*` passes) as their consumer.

## Effort + design

- **Effort:** H (seven bounded `XS`–`M` sub-arcs, each shippable and verifiable independently)
- **Design:** ✓ (Tarjan SCC DAG + churn census over all `305` files + `/tmp` hosted-C extraction probed)
- **Last touched:** 2026-12-08

## Probed baseline and single-home invariant

**Invariant:** every settled compiler or runtime layer is an ordinary Loft library package
(`loft.toml`) whose public surface crosses only through `pub` declarations, verifies on its own
declared-dependencies testbed ([LIBRARY_AUTHORING.md](../LIBRARY_AUTHORING.md)), and executes under
`--interpret` / `loft test` / `loft debug` as a prebuilt `@PLN206` hosted C unit (`Adopt::Fresh`)
with zero C recompilation when downstream consumer packages are edited.

Five load-bearing facts were measured before cutting the phases:

1. **`selfhost/src` is already an acyclic subsystem DAG:** a Tarjan SCC census across all `305`
   modules found **zero** cross-subsystem cycles.  Every multi-file SCC is strictly internal to one
   family (`cgen_*` `44` files, `el_*` `34` files, `scope_*` `22` files, `opt_*` `7`+`2` files,
   `bgen_*` `7` files, `ir_*` `2` files), with only two upward `use` edges in `opt_*`
   (`opt_names -> cgen_natives` and `opt_ranged_call -> cgen`).
2. **Hosted C units work at 100% export coverage on the leaf cut:** extracting `loft_syntax`
   (`diagnostics`, `lex`, `lex_syntax_diag`, `syntax`, `script` — `5` files, `3,899` lines) into a
   standalone `/tmp` package dropped warm `loft --check` from `52+ s` (`elab.loft`) to **`0.95 s`**,
   compiled **`33/33` functions (`100%`)** of `loft_syntax` and **`300/300`** of `crt` via
   `loft build-native` with zero bridge declines under `LOFT_HOSTED_VERIFY=1`, and ran consecutive
   consumer edits in **`0.90 s`** wall-clock via `Adopt::Fresh`.
3. **Three concrete packaging seams surfaced in the probe:**
   - `selfhost/crt/shim/crt.c` uses a relative `#include "../../../src/c/loft_crt.h"` that breaks
     when `crt` is consumed from outside `selfhost/`;
   - `selfhost/src/ir.loft` uses `#package` visibility and is pinned against `src/ir_schema_gen.rs`
     by `doc_hygiene::ir_schema_gen_matches_its_loft_source`, requiring a lockstep promotion to
     `pub`;
   - `selfhost/src/fill.loft` is `6,530` lines, above the 5,000-line `.loft` ceiling enforced on
     library and non-selfhost sources.
4. **Churn separates settled libraries from the active Stage 1a frontier:** `syntax`, `ir` schema,
   `lil_test_ann`, `bgen*` (`8,506/8,611` byte-identical), `state*`/`fill*` (`3,234/3,303` corpus
   parity), and `27/48` `opt_*` + `cgen*` (`1,312/1,312` plain corpus parity) have low churn,
   whereas `el*` (`88.7k` lines) and `scope*` + `store_records*` + `ir_*` (`91.4k` lines) carry the
   active Stage 1a holdout drain and stay in `selfhost` until Stage 1a settles.
5. **Where libraries alone do not skip compiler work without L6:** `Adopt::Fresh` eliminates all C
   emission and `cc` time on `--interpret`, and `LOFT_C_UNITS=1` caches per-file `.o` objects on
   `--native-c`, but both modes still parse and scope-check reachable `.loft` library sources
   (`567 ms` for `3.9k` lines -> `~12–15 s` at `100k` library lines).  Sub-arc **L6** extends
   `src/startup_cache.rs` from `default/` to clean, closed library packages so front-end time stays
   sub-second at full scale.

## Composition matrix — Stage A

Sub-arcs L0–L5 add no new language syntax, type, or operator ([Goal E](../GOALS.md) refactor over
existing package rules).  Every extracted library is gated across six execution cells, and **L6**
adds a cache-coherence matrix:

1. **Testbed parity:** `loft test` (`--interpret`) == `loft test --native` (`--native-c`), warnings
   denied (`--deny-warnings`), outside `selfhost/` using declared `[dependencies]` only.
2. **Hosted C unit parity:** `loft build-native <pkg>` reports `0` unexpected declined exports, and
   consumer runs under `LOFT_HOSTED_VERIFY=1` match `LOFT_NO_NATIVE_LIBS=1` call for call and store
   for store.
3. **Whole-program C parity:** `loft --native-c` and `LOFT_C_UNITS=1` consumer builds produce
   byte-identical answers to `--interpret`.
4. **Self-host gate parity:** `selfhost/bench/lil_check.py`, `tokens_gate.py`, `elab_gate.py`,
   `bgen_survey.py --check`, `run_image_survey.py --check`, and `cgen_survey.py` keep or improve
   their committed baselines.
5. **L6 cache-invalidation matrix (when L6 runs):** unchanged library hit (`introspect` + emitted C
   byte-identical to cold `LOFT_NO_CACHE=1`), edited library `.loft` source (miss), edited
   transitive dependency (miss), changed `LOFT_NO_*` / `--width 32` / `[sandbox]` switch (distinct
   key or bypass), and library with a compile warning under `--deny-warnings` (replayed or not
   cached).

## Sub-arcs

| Item | Effort | Scope & design | Verify (goes red if wrong) | Status |
|---|---|---|---|---|
| **L0 — Portable `crt` header seam** | XS | Remove `selfhost/crt/shim/crt.c`'s hardcoded `../../../src/c/loft_crt.h` relative path (sync or stage the runtime header include cleanly) and move/expose `crt` so any package outside `selfhost/` can depend on `crt` and link its `[c] shim`. | External `/tmp` test package outside `selfhost/` runs `loft build-native` + `LOFT_HOSTED_VERIFY=1` (`300/300` `crt` fns carried); breaking the header path fails `cc`. | Open |
| **L1 — `loft_syntax` and `loft_testkit` libraries** | S | Extract `diagnostics`, `lex`, `lex_syntax_diag`, `syntax`, `script` (`3,899` lines) into `lib/loft_syntax` and `lil_test_ann` + pure diagnostic/annotation matching (`~1,200` lines) into `lib/loft_testkit`; wire `selfhost`, `tools/fmt`, and `tools/indexer` to canonic `loft_syntax`; retire superseded `lib/lexer.loft`, `lib/parser.loft`, and `lib/testlib.loft`. | `loft test` + `--native` + `LOFT_HOSTED_VERIFY=1` (`33/33` exports carried) on both new packages; warm `--check` `< 2 s`; `tokens_gate.py` and `lil_check.py` unchanged; stale `use lexer;` / `use parser;` callers fail if unmigrated. | Open |
| **L2 — `loft_ir` library and `pub` schema promotion** | M | Promote `selfhost/src/ir.loft` from `#package` to `pub` in lockstep with `src/ir_schema_gen.rs`; package `ir`, `load`, `types`, `ptypes`, `consts`, `ops`, `eq`, `fold`, `narrow`, `show`, `el_ir`, `frame` and low-level query facts (`own`, `binds`, `loop_shape`, `ret_adopt`, `lower`, `char_walk` — `18` files, `13.7k` lines) as `lib/loft_ir`; retire `lib/code.loft` and `tools/ir_schema`. | `cargo test --release --test ir_schema_roundtrip --test doc_hygiene`; `--emit-image` byte-identical across corpus; `lib/loft_ir` testbed green on `--interpret`, `--native`, and `LOFT_HOSTED_VERIFY=1`. | Open |
| **L3 — `loft_vm` and `loft_bgen` libraries** | M | Split `fill.loft` (`6,530` lines) into two files under the 5,000-line ceiling; package `state`, `state_ops`, `fill*`, `natives`, `native_table`, `files`, `run` (`15.8k` lines) as `lib/loft_vm` and `bgen*` (`6.5k` lines) as `lib/loft_bgen` depending only on `crt` + `loft_ir`. | `run_image_survey.py --check` and `bgen_survey.py --check` match committed baselines byte for byte; `lib/loft_vm` and `lib/loft_bgen` testbeds pass `--interpret`, `--native`, and `LOFT_HOSTED_VERIFY=1`; `doc_hygiene` file-size guard green. | Open |
| **L4 — `loft_opt` and `loft_cgen` libraries** | M | Invert the two upward imports (`opt_names -> cgen_natives`, `opt_ranged_call -> cgen`) into `opt` data/hooks; package `opt_*` (`48` files, `31.0k` lines) as `lib/loft_opt` (shared with `loft_bgen`) and `cgen*` (`51` files, `36.4k` lines) as `lib/loft_cgen` over `loft_ir` + `loft_opt`. | `cgen_survey.py` emitted C byte-identical over the corpus; DAG guard test asserts zero imports from `loft_opt` into `loft_cgen` or `selfhost`; `front/cgen.loft` becomes a thin CLI wrapper (`< 200` local lines). | Open |
| **L5 — Hosted inner-loop wiring for `selfhost` Stage 1a** | S | Re-point `selfhost/loft.toml` to `[dependencies]` `crt`, `loft_syntax`, `loft_ir`, `loft_opt`, `loft_bgen`, `loft_vm`, `loft_cgen`, and `loft_testkit`, leaving only the active Stage 1a modules (`el*`, `scope*`, `store_records*`, `ir_*` passes) and CLI drivers in `selfhost`. | Single-file edit in `el_ex_*.loft` followed by `loft --interpret` on an elaborator probe adopts all 8 libraries via `Adopt::Fresh` (zero `cc` invocations, verified by `LOFT_HOSTED_VERIFY=1`) and matches `--native-c`; `lil_check.py` ratchet holds. | Open |
| **L6 — Per-library cached front-end IR bundle** | M | Extend `src/startup_cache.rs` beyond `default/` (`stdlib-*.cache`) to persist closed per-library `Data` + schema layers (`lib-<pkg>-<fp>.cache`) keyed on transitive library sources, compiler stamp, and active switches, so consumer runs skip re-parsing and re-scoping unchanged libraries. | Cold (`LOFT_NO_CACHE=1`) vs warm `loft introspect` and `--emit-c` byte-identical across corpus + `selfhost`; Stage A cell-5 invalidation tests fail when cache key omits a source or switch; warm `selfhost` front-end load `< 2 s`. | Open |

## Phase ordering

1. **L0 → L1** first: smallest blast radius (`5.1k` lines), zero IR schema touch, immediately gives
   `selfhost` and external Loft tools a real hosted `loft_syntax` + `loft_testkit` library pair and
   retires `lib/{lexer,parser,testlib}.loft`.
2. **L2** next: unlocks the shared `ir::Bundle` / `ir::RunImage` vocabulary as `pub` library types,
   retiring `lib/code.loft`.
3. **L3** and **L4** in either order (or in parallel on sibling branches after L2 merges): `loft_vm`
   + `loft_bgen` and `loft_opt` + `loft_cgen` are independent leaves above `loft_ir`.
4. **L5** joins the extracted libraries under `selfhost/loft.toml`, shrinking `selfhost/src` from
   `290k` lines to the `~180k`-line active Stage 1a frontier with prebuilt hosted execution beneath
   it.
5. **L6** lands once L1–L5 are wired, eliminating the remaining linear `.loft` parse/scope cost over
   the extracted `~110k`-line library stack on both `--interpret` and `--native-c`.

## Open design questions

1. **Repository home (`lib/<pkg>` in-tree vs `loft-libs-*`):** keep `lib/loft_syntax`,
   `lib/loft_ir`, `lib/loft_testkit`, `lib/loft_vm`, `lib/loft_bgen`, `lib/loft_opt`, and
   `lib/loft_cgen` inside `loft` (`lib/`) while `@PLN91` moves daily so compiler + library changes
   land atomically in one PR; promote `loft_syntax` and `loft_testkit` to `loft-libs-core` /
   registry packages once `@PLN91` Stage 1a freezes.
2. **Sub-splitting `loft_ir` (`ir` schema vs `ir_facts`):** `ir.loft` + `load.loft` + `types.loft`
   (`~3k` lines) have near-zero churn while `own.loft` / `binds.loft` / `lower.loft` (`~10.7k`
   lines) still receive occasional Stage 1a helpers.  If `own`/`binds` churn invalidates
   `loft_ir`'s hosted `.so` too often during L2, split `loft_ir` (`ir`, `load`, `types`, `consts`,
   `ops`, `eq`, `fold`, `narrow`, `show`, `ptypes`) from `loft_ir_facts` (`el_ir`, `frame`, `own`,
   `binds`, `loop_shape`, `ret_adopt`, `lower`, `char_walk`).

## Cross-arc dependencies

- **[@PLN91](91-self-host/README.md) (Self-hosting epic):** coordinate L2–L5 cuts with active Porter
  commits so no in-flight Stage 1a batch conflicts on file moves; each library move is a pure move
  commit (`split-file` discipline).
- **[@PLN206](206-one-store-model/README.md) (One store model — DONE):** provides the hosted C
  library unit (`parse_library_alone`, `Adopt::Fresh`, `LOFT_HOSTED_VERIFY=1`) that L0–L5 ride on.
- **[@PLN199](199-library-compiles-whole.md) (A `use`d library compiles whole):** any public
  signature in L2–L4 that `hosted::hosted_split` declines (e.g., a tuple containing a text or
  record) is either reshaped to a `pub struct` at the library boundary or lifted under `@PLN199`'s
  standing trigger.
- **[@PLN200](200-backend-structure.md) (Backend structure):** L4 mirrors `@PLN200`'s `opt` vs
  writer split directly in Loft packages (`loft_opt` below `loft_cgen` and `loft_bgen`).

## Documentation

- `doc/claude/C_BACKEND.md` — note any hosted-unit or header-staging convention L0/L5 introduces.
- `doc/claude/PACKAGES.md` / `doc/claude/PACKAGES_BUILD.md` — document per-library IR cache
  behaviour and invalidation switches once L6 ships.
- `doc/claude/plans/91-self-host/README.md` and `1a-parser.md` — update package layout paths from
  `selfhost/src/*.loft` to `lib/loft_*` as L1–L5 land.
- `lib/loft_syntax/README.md` and `lib/loft_testkit/README.md` (plus `docs/01-getting-started.loft`
  if published) — user-facing API docs for the general-purpose libraries, and removal of references
  to retired `lib/{lexer,parser,code,testlib}.loft`.
- `CHANGELOG.md` and `doc/claude/CHANGELOG_TECHNICAL.md` — record the new compiler libraries,
  retired `lib/*.loft` prototypes, and L6 cache speedup.

## See also

- [loft-lang/plans#242](https://github.com/loft-lang/plans/issues/242) (`@PLN242`)
- [plans/91-self-host/README.md](91-self-host/README.md) — `@PLN91` self-hosting epic
- [plans/206-one-store-model/README.md](206-one-store-model/README.md) — `@PLN206` hosted C library units
- [plans/199-library-compiles-whole.md](199-library-compiles-whole.md) — `@PLN199` native bridge coverage
- [plans/200-backend-structure.md](200-backend-structure.md) — `@PLN200` `opt` / writer separation
- [C_BACKEND.md](../C_BACKEND.md) § A library as a hosted unit
- [LIBRARY_AUTHORING.md](../LIBRARY_AUTHORING.md) § The testbed
