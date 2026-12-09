<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 242 — Settled compiler and runtime layers as Loft libraries

## Status

Active (`@PLN242`, [loft-lang/plans#242](https://github.com/loft-lang/plans/issues/242)) — L0–L5
landing alongside `@PLN91` Stage 1a; L6 open.

## Goal

Package the settled leaf and backend layers of `selfhost` (`loft_syntax`, `loft_ir`,
`loft_testkit`, `loft_vm`, `loft_bgen`, `loft_opt`, `loft_cgen`) as standalone Loft libraries
(`loft.toml`) with enforced `pub` contracts, fast isolated testbeds, prebuilt `@PLN206` hosted C
units, and per-library front-end IR caching, leaving the high-churn Stage 1a frontier (`el*`,
`scope*`, `store_records*`, `ir_*` passes) and parallel per-stage CLI tools (`lil_elab`,
`lil_middle`, `lil_vm`, `cgen`) as their consumers.

## Effort + design

- **Effort:** H (seven bounded `XS`–`M` sub-arcs, each shippable and verifiable independently)
- **Design:** ✓ (Tarjan SCC DAG + churn census over all `selfhost/src` modules + hosted-C extraction probed)
- **Last touched:** 2026-12-08

## Probed baseline and single-home invariant

**Invariant:** every settled compiler or runtime layer is an ordinary Loft library package
(`loft.toml`) whose public surface crosses only through `pub` declarations, verifies on its own
declared-dependencies testbed ([LIBRARY_AUTHORING.md](../LIBRARY_AUTHORING.md)), and executes under
`--interpret` / `loft test` / `loft debug` as a prebuilt `@PLN206` hosted C unit (`Adopt::Fresh`)
with zero C recompilation when downstream consumer packages are edited.

Five load-bearing facts were measured before cutting the phases:

1. **`selfhost/src` is already an acyclic subsystem DAG:** a Tarjan SCC census across all modules
   found **zero** cross-subsystem cycles.  Every multi-file SCC is strictly internal to one family
   (`cgen_*`, `el_*`, `scope_*`, `opt_*`, `bgen_*`, `ir_*`), with `cgen_types` and `cgen_natives`
   living alongside `opt_*` so `loft_opt` has zero upward imports into `loft_cgen`.
2. **Hosted C units work at 100% export coverage on the leaf cut:** extracting `loft_syntax`
   (`diagnostics`, `lex`, `lex_syntax_diag`, `syntax`, `script` — `5` files, `3,899` lines) into a
   standalone package dropped warm `loft --check` from `52+ s` (`elab.loft`) to **`0.95 s`**,
   compiled **`33/33` functions (`100%`)** of `loft_syntax` and **`300/300`** of `crt` via
   `loft build-native` with zero bridge declines under `LOFT_HOSTED_VERIFY=1`, and ran consecutive
   consumer edits in **`0.90 s`** wall-clock via `Adopt::Fresh`.
3. **Three concrete packaging seams surfaced in the probe:**
   - `selfhost/crt/shim/crt.c` used relative `#include "../../../src/c/loft_*.h"` paths; staging the
     embedded runtime headers in `src/c_shim.rs` when `"loft_crt.h"` is named removes the relative
     path seam cleanly;
   - `selfhost/src/ir.loft` used `#package` visibility and is pinned against `src/ir_schema_gen.rs`
     by `doc_hygiene::ir_schema_gen_matches_its_loft_source`, requiring promotion of its types,
     fields, enums, and constants to `pub`;
   - `fill.loft` (`6,530` lines) is a generated dispatch file already carrying `@no-split:`.
4. **Churn separates settled libraries from the active Stage 1a frontier:** `syntax`, `ir` schema,
   `lil_test_ann`, `bgen*`, `state*`/`fill*`, `opt_*`, and `cgen*` have low churn, whereas `el*` and
   `scope*` + `store_records*` + `ir_*` carry the active Stage 1a holdout drain and stay in
   `selfhost` until Stage 1a settles.
5. **Where libraries alone do not skip compiler work without L6:** `Adopt::Fresh` eliminates all C
   emission and `cc` time on `--interpret`, and `LOFT_C_UNITS=1` caches per-file `.o` objects on
   `--native-c`, but both modes still parse and scope-check reachable `.loft` library sources.
   Sub-arc **L6** extends `src/startup_cache.rs` from `default/` to clean, closed library packages
   so front-end time stays sub-second at full scale.

## Composition matrix — Stage A

Sub-arcs L0–L5 add no new language syntax, type, or operator ([Goal E](../GOALS.md) refactor over
existing package rules).  Every extracted library is gated across five execution cells, and **L6**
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
| **L0 — Portable `crt` header seam** | XS | Stage the runtime headers in `src/c_shim.rs` whenever a shim names `"loft_crt.h"` and drop `selfhost/crt/shim/crt.c`'s relative `../../../src/c/loft_*.h` paths so any package outside `selfhost/` can depend on `crt` and link its `[c] shim`. | External package outside `selfhost/` runs `loft build-native` + `LOFT_HOSTED_VERIFY=1` (`300/300` `crt` fns carried); `cargo test --release --test crt_bodies` green. | DONE |
| **L1 — `loft_syntax` and `loft_testkit` libraries** | S | Extract `diagnostics`, `lex`, `lex_syntax_diag`, `syntax`, `script` (`3,899` lines) into `lib/loft_syntax` and `lil_test_ann`, `lil_test_diag`, `lil_stage_wire` into `lib/loft_testkit`.  *(Note: `lib/{lexer,parser,testlib,code}.loft` remain in place until `@F120`, `@F121`, and doc chapters 15–17 migrate off them.)* | `loft test` + `--native` + `LOFT_HOSTED_VERIFY=1` on both new packages; `tokens_gate.py` and `lil_check.py` green. | DONE |
| **L2 — `loft_ir` library and `pub` schema promotion** | M | Promote `ir.loft` types, fields, enums, and constants to `pub`; package `ir`, `load`, `types`, `ptypes`, `consts`, `ops`, `eq`, `fold`, `narrow`, `show`, `el_ir`, `frame`, `own`, `binds`, `loop_shape`, `ret_adopt`, `lower`, `char_walk` (`18` files) as `lib/loft_ir`. | `cargo test --release --test ir_schema_roundtrip --test doc_hygiene`; `lib/loft_ir` testbed green on `--interpret`, `--native`, and `LOFT_HOSTED_VERIFY=1`. | DONE |
| **L3 — `loft_vm` and `loft_bgen` libraries** | M | Package `state`, `state_ops`, `fill`, `fill_run`, `natives`, `native_table`, `files`, `run` (`8` files) as `lib/loft_vm` and `bgen*` (`7` files) as `lib/loft_bgen` over `crt`, `loft_ir`, and `loft_opt`. | `lib/loft_vm` and `lib/loft_bgen` testbeds pass `--interpret`, `--native`, and `LOFT_HOSTED_VERIFY=1`; `doc_hygiene` file-size guard green. | DONE |
| **L4 — `loft_opt` and `loft_cgen` libraries** | M | Drop unused `opt_ranged_call -> cgen` import; package `cgen_types`, `cgen_natives`, and `opt_*` (`50` files) as `lib/loft_opt` and `cgen*` (`49` files) as `lib/loft_cgen` over `crt`, `loft_ir`, `loft_opt`, and `loft_bgen`. | Zero upward imports from `loft_opt` into `loft_cgen` or `selfhost`; `lib/loft_opt` and `lib/loft_cgen` testbeds green; `front/cgen.loft` builds standalone over the libraries. | DONE |
| **L5 — Hosted inner-loop and parallel stage wiring for `selfhost`** | S | Point `selfhost/loft.toml` `[dependencies]` at `crt`, `loft_syntax`, `loft_testkit`, `loft_ir`, `loft_opt`, `loft_bgen`, `loft_vm`, and `loft_cgen`; wire `lil_elab`, `lil_middle`, `lil_vm`, and `cgen` to build in parallel over narrow per-stage closures. | Single-stage edit rebuilds only that stage; `cargo test --release --test selfhost` and `lil_check.py` ratchet hold. | DONE |
| **L6 — Per-library cached front-end IR bundle** | M | Extend `src/startup_cache.rs` beyond `default/` (`stdlib-*.cache`) to persist closed per-library `Data` + schema layers (`lib-<pkg>-<fp>.cache`) keyed on transitive library sources, compiler stamp, and active switches, so consumer runs skip re-parsing and re-scoping unchanged libraries. | Cold (`LOFT_NO_CACHE=1`) vs warm `loft introspect` and `--emit-c` byte-identical across corpus + `selfhost`; Stage A cell-5 invalidation tests fail when cache key omits a source or switch; warm `selfhost` front-end load `< 2 s`. | Open |

## Phase ordering

1. **L0 → L1** first: smallest blast radius, zero IR schema touch, immediately gives `selfhost` and
   external Loft tools a hosted `loft_syntax` + `loft_testkit` library pair.
2. **L2** next: unlocks the shared `ir::Bundle` / `ir::RunImage` vocabulary as `pub` library types.
3. **L4 → L3**: `loft_opt` sits beneath both `loft_bgen` and `loft_cgen`; `loft_vm` sits directly
   above `crt` + `loft_ir`.
4. **L5** joins the extracted libraries under `selfhost/loft.toml` and wires the 4-stage parallel
   Loft-in-Loft toolchain (`lil_elab`, `lil_middle`, `lil_vm`, `cgen`).
5. **L6** lands once L1–L5 are wired, eliminating the remaining linear `.loft` parse/scope cost over
   the extracted library stack on both `--interpret` and `--native-c`.

## Open design questions

1. **Repository home (`lib/<pkg>` in-tree vs `loft-libs-*`):** keep `lib/loft_syntax`,
   `lib/loft_ir`, `lib/loft_testkit`, `lib/loft_vm`, `lib/loft_bgen`, `lib/loft_opt`, and
   `lib/loft_cgen` inside `loft` (`lib/`) while `@PLN91` moves daily so compiler + library changes
   land atomically in one PR; promote `loft_syntax` and `loft_testkit` to `loft-libs-core` /
   registry packages once `@PLN91` Stage 1a freezes.
2. **Retiring `lib/{lexer,parser,code,testlib}.loft`:** generated feature docs
   `tests/docs/features/{F120,F121}.loft`, `tests/docs/{15-lexer,16-parser,17-libraries}.loft`,
   `lib/docs.loft`, and five `tests/scripts/*.loft` files currently import those four prototypes.
   Migrate those docs and generated feature issues in a dedicated follow-up before deleting the four
   files.

## Cross-arc dependencies

- **[@PLN91](91-self-host/README.md) (Self-hosting epic):** L0–L5 land directly on the active
  self-host branch so zero Stage 1a edits conflict with file moves.
- **[@PLN206](206-one-store-model/README.md) (One store model — DONE):** provides the hosted C
  library unit (`parse_library_alone`, `Adopt::Fresh`, `LOFT_HOSTED_VERIFY=1`) that L0–L5 ride on.
- **[@PLN199](199-library-compiles-whole.md) (A `use`d library compiles whole):** any public
  signature in L2–L4 that `hosted::hosted_split` declines is reshaped to a `pub struct` at the
  library boundary or lifted under `@PLN199`'s standing trigger.
- **[@PLN200](200-backend-structure.md) (Backend structure):** L4 mirrors `@PLN200`'s `opt` vs
  writer split directly in Loft packages (`loft_opt` below `loft_cgen` and `loft_bgen`).

## Documentation

- `doc/claude/C_BACKEND.md` — note any hosted-unit or header-staging convention L0/L5 introduces.
- `doc/claude/PACKAGES.md` / `doc/claude/PACKAGES_BUILD.md` — document per-library IR cache
  behaviour and invalidation switches once L6 ships.
- `doc/claude/plans/91-self-host/README.md` and `1a-parser.md` — update package layout paths from
  `selfhost/src/*.loft` to `lib/loft_*` as L1–L5 land.

## See also

- [loft-lang/plans#242](https://github.com/loft-lang/plans/issues/242) (`@PLN242`)
- [plans/91-self-host/README.md](91-self-host/README.md) — `@PLN91` self-hosting epic
- [plans/206-one-store-model/README.md](206-one-store-model/README.md) — `@PLN206` hosted C library units
- [plans/199-library-compiles-whole.md](199-library-compiles-whole.md) — `@PLN199` native bridge coverage
- [plans/200-backend-structure.md](200-backend-structure.md) — `@PLN200` `opt` / writer separation
- [C_BACKEND.md](../C_BACKEND.md) § A library as a hosted unit
- [LIBRARY_AUTHORING.md](../LIBRARY_AUTHORING.md) § The testbed
