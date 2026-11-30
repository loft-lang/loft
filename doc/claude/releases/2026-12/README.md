<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `2026-12` — release state (mid-cycle ticks 2026-11-14; pre-tag prep 2026-11-29)

> The record of ONE release cycle — its blockers, the evidence each gate produced, and the
> decisions taken.  The process every cycle follows lives in
> [RELEASE.md](../../RELEASE.md); the index of cycles in [releases/README.md](../README.md).

`2026.11.0` shipped on 2026-11-03 (`096397bba`).  This cycle (`2026.12.0`) completes the move to C
as the sole compiled backend (`@PLN225`), ships place returns (`-> &T`, `@PLN232`), Web Worker
`par` in `--html` pages (`@PLN227`), compiled C library units by default (`@PLN206`), in-place
enum list/tree construction and rewrites (`@PLN229`), and the self-host toolchain (`@PLN91`
`loft_in_loft.list` gate).  It ships once the active compiler issue queue (`#2701`–`#2711`, `#1772`)
settles and the candidate's `release-gate.yml` is green.

## Mid-cycle view — ticked 2026-11-14 (`d242b2a49`..`6b1224bd1`)

| row | state | evidence |
|---|---|---|
| `M-monthly-bugs` | read | 766 bug issues (`#1195`–`#2485`): ownership/free is the one rising class (`19.8%`, `+2.2pp`); generalization in flight via IR store records and their static checker ([STORE_RECORDS.md](../../STORE_RECORDS.md)) |
| `M-ops-census` | read | 366 declared / 345 emitted / 21 unexercised / 0 orphan (2 562 of 2 935 `.loft` files emitted bytecode; unexercised down by 7 from `2026-11`) |
| `M-falsify-receipts` | read | 0 of 1 403 receipts unscored, none with an unreachable control; 8 stale patch receipts from `#2482` re-derived (`0f65e006a`, `32df480a0`) |
| `M-file-sizes` | read | 535 docs (17 > 1 000 lines, all exempt records/companions/formal chapters); 28 Rust/test files > 5 000 lines; `M-file-split` picks: `src/parser/control.rs` (split value 25 074; match subject split in `#2533` `a56f6f1fb1`) and `tests/issues.rs` (19 243) |
| `M-liveness` | read | 54 suppressions, 0 citing closed issues; `repro-build` and `revalidate-libs` (`audio 0.2.3`) green; `M-vscode` still never run in a recorded cycle (owner decision: run once or retire) |
| `M-ignores` | ✅ | 42/42 (now 43/43) `#[ignore]` rationales name an existing run that selects the test; four inert `html_wasm` skips removed (`5b54b2417`) |
| `M-libs` | ✅ | `revalidate-libs` run `43620538220` on `5330b3690`: every library leg green |

## Pre-tag prep — measured 2026-11-29 on `tuxedo-pr2700-next` (stacked on `origin/main` `bdb6f04214`)

### Cleared or read in this prep pass

| row | state | evidence |
|---|---|---|
| `A-main` | ✅ | HEAD contains `origin/main` (`bdb6f04214`) |
| `A-registry-prev` | ✅ | `v2026.11.0` present in signed registry index with 4 anchored binaries; `A-selfupdate-resolves` green |
| `A-audit` | ✅ | `cargo audit`: 0 advisories across 192 crates in `Cargo.lock` (`ed25519-dalek` `2.2.0 → 3.0.0` / `curve25519-dalek` `4.1.3 → 5.1.0`, clearing `RUSTSEC-2026-0620`; `9b4efb67ff`) |
| `A-thirdparty` | ✅ | Tier-2 semver patch updates (`78431fb130`) plus `ed25519-dalek` `3.0.0` (`9b4efb67ff`); `thirdparty.py --check --release` reports 0 actions needed |
| `A-docs-lint` | ✅ | Cleaned stale journey/workaround/stamp comments across 216 files (`5d85223b25`, `.lint_comments_baseline` `1930 → 665`) and re-pinned `docs-lint.baseline` (`3968 → 2471`, `-1497` findings, `0` new) |
| `A-skills-review` | ✅ | All 13 skills read on content / usability / conciseness; retired Rust-codegen / `rlib` / `--emit-c` claims and `v#remove` loop scope updated across `loft-library`, `loft-optimize`, `loft-debug`, `loft-test`, `loft-write`, and `engineering-rigor` (`a18a54b034`), watermarks stamped (`13/13` current) |
| `A-reference-review` | ✅ | All 30 moved chapters read and verified on both `--interpret` and `--native`; 14 chapters (`03`, `05`–`11`, `17`, `23`, `25`, `27`, `29`, `31`), `default/`, and user comparison/performance/install pages updated (`97f2764165`, `5a1cfc8633`), watermarks stamped (`40/40` current) |
| `A-consumer-review` | ✅ | All 18 consumer and library targets (`8` consumer repos, `8` `loft-libs-*` repos on `origin/main`, `lib/`, `bench/`) audited in `consumers/*.md`; newly migrated consumers gated in `consumer-main-health.yml` (`720468c484`) |
| `A-changelog` / `A-changelog-tech` | ✅ | `CHANGELOG.md` (`## 2026-12`, +212 lines) and `CHANGELOG_TECHNICAL.md` (+274 lines) populated |
| `A-release-notes` | ✅ | Written in [release-notes.md](release-notes.md) |
| `M-changelog-read` | ✅ | Read `CHANGELOG.md` `## 2026-12` in full: migration notes, new features, and user-visible fixes verified with no leftover `2026-11` items |
| `M-close-plans` | ✅ | Re-verified `v2026.11.0..HEAD`: `@PLN219` and `@PLN232` closed with `status:finished` |
| `M-doc-review` | ✅ | Brought [WINDOWS.md](../../WINDOWS.md) (84 lines, 0 findings; dated probes and closed gaps `G4`/`G5` moved to [WINDOWS-history.md](../../WINDOWS-history.md)) and [PACKAGES.md](../../PACKAGES.md) (single H1) under [DOC_CONTRACT.md](../../DOC_CONTRACT.md) in code-free commit `faaaa271d6` |
| `M-doc-validation-mid` / `M-doc-validation` | ✅ | *Libraries*: `67/67` reviewed (`0` never reviewed, `0` to re-read, `0` undocumented across `1,839` published `pub` items), new `gpu/docs/01-getting-started.loft` guide + 10 `@TAG` worked examples merged across `loft-libs-core` PR 67, `loft-libs-net` PR 40, `loft-libs-game` PR 45, `loft-libs-world` PR 64, and `loft-libs-graphics` PR 130; *User docs*: `264/264` `doc_review.py` sections cleared + `gendoc` refreshed across cached packages (`5a1cfc8633`); *Features*: all 24 moved `@F` entries verified on both backends, 17 upstream issues updated, `F128` exempted, `features-check` clean (`97f2764165`) |
| `M-ndb` | ✅ | C `--native-debug` (`-O0 -g`, `#line`) verified at `692325093c` with `objdump` and stock `gdb 17.2` (no plugin) on recursive single-file and multi-file packages: all 7 `.debug_*` sections present, `decodedline` resolves `.loft` files/lines directly, `break helper.loft:2` / `list` / `next` / `bt` / `info locals` step `.loft` lines, `--native` vs `--native-debug` caches separate binaries, `--out` strips ship binaries while `--out --native-debug` keeps DWARF, and `loft debug --native --rpc` hits conditional breakpoints, evaluates, and steps; `lldb` not installed on this host |
| `M-windows-parity` | read | `make windows-parity`: `0` migrating opt-outs (`A`), `18` `src/` gates (`B`), `50` `tests/` gates (`C`), `0` unexempted CI jobs (`E`), `0` gates without an approved exemption |
| `M-perf-pass` | read | `bench/portal/results/laptop.tsv` (`c3209a110`, 220 routines vs Rust twins, hashes agreeing): C-ship median `1.30x`, `198/220` (`90%`) ≤ `2x`, `0` > `3x` (worst: `23_lru/lru_mixed` `2.96x`), `0` > `5x` release bar. (`PERF_PORTAL.md` `arm64-darwin` snapshot is pre-`@PLN210`/`@PLN229` from 2026-10-19) |
| `M-docs-review` | read | Steps 1–4 + 8: `PLANNING.md` holds only open sketches; working `doc/claude/` docs have 0 broken `src/` paths, 0 broken links (`fix_broken_links.py`), and 100% ≤ 2-hop reachability from `CLAUDE.md`; `cargo clippy -- -D warnings` clean; `make clippy-review` across 3 CI legs measured 353 clippy attributes (288 live, 43 dead, 14 partly dead, 8 unmeasured, 36 redundant with crate-root `#![allow]`) and 319 `too_many_lines` expectations (96 explained, 223 `inherited`) |

### Still open before cutting the tag candidate

1. **Open issue queue (`make work` — blocks release per bug-filing policy):**
   - Compiler & lifetime fixes actively worked by `Fix issues` / surfaced by `Porter` and `Projects`: `#2701` (`self: &T` method), `#2702` (interface `&self` rebind), `#2703` (generic `&` param inference), `#2704` (`-> &T` call codegen), `#2705` (`silent-wrong`: enum `match` with `null` arm infers non-null `T`), `#2706` (tuple comprehension `__work_N` dep retention), `#2707` (whole-value place), `#2708` (reshaped store-lifetime), `#2709` (`-> &T?` out-of-bounds/null), `#2710` (synthesized parser def), `#2711` (associated type).
   - Scheduled workflow reds on `main`: `loft#1772` (`miri.yml` `Language suite with its attic (interpreter + C)`), `switch-ab.yml` (run `46161974790`), and `release-gate.yml` (last 3 scheduled runs red).
2. **`A-deviations` (4 open deviations a release can resolve):**
   - **`D-iter-19`** (`doc/claude/formal/iteration.md`): tracked by open `loft#2712` (non-vector `reduce` collection accumulator).
   - **`D-fact-1`, `D-fact-3`, `D-phase-5`** (`@PLN211` facts/phase harmonisation — owner shipped `D-fact-1..3` open in `2026.11.0`; confirm whether `@PLN211` closes before `2026.12.0` or carries the same ruling).
3. **Remaining pre-tag manual checks (`[mid]`):**
   - **`M-file-split`**: deferred per owner instruction; note `#2533` (`a56f6f1fb1`, *"Split control.rs's match subject into five parts"*) landed the first `M-file-sizes` pick (`src/parser/control.rs`); verify payoff and decide whether to tick `M-file-split` on `#2533` alone or take the second pick (`tests/issues.rs`).
4. **Candidate & release-window steps (wait until sibling fixes join and candidate freezes):**
   - Bump `Cargo.toml` to `2026.12.0` (`A-version`), run `cargo run --bin gendoc && make pdf` (`A-pdf`, `A-pdf-version` — deferred past `tuxedo-loft4` join to avoid generated-doc conflicts).
   - Run `make ci` (`A-ci`) and `make release-gate` (`A-release-gate`, which also satisfies `[cand]` rows `M-valgrind` and `M-wasm` on the candidate's commit), then open the single release-day PR (`A-release-pr`).
   - Tag, verify `A-draft` / `A-smoke` / `A-consumers`, run `M-install-sh`, `M-publish`, `M-registry-splice` (`A-registry-this`, `A-acquisition`), `M-self-update-win`, and `M-pages`.
