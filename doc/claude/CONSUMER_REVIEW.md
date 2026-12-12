<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Consumer and library code review — the monthly pass over loft codebases

A codebase written in loft keeps the workarounds of the loft it was written against: the
closed defect, the retired flag or manifest section, the hand-written speed loop,
the helper a library gained later.  This page defines the per-release pass that finds and
retires them across **both** the consumer applications and the published `loft-libs-*`
repositories (plus `bench/` and in-tree `lib/`).

The tooling lives in `scripts/consumer_review.py` (`make consumer-review`), and the release
checklist reports its progress on `A-consumer-review` ([RELEASE.md](RELEASE.md)).  Evidence
from the initial survey lives in [@PLN231](plans/231-against-rust/README.md).

It runs FROM this repository, once per release cycle, in one sitting so a helper two games
wrote twice or a workaround shared across three libraries is seen as one finding.  `A-consumer-review`
is a `[report]` row on `make release-checklist` (`[mid+pre]`): the census guard (`--guard`)
gates structural drift, while applying findings follows each repository's ownership rule below.

## What the pass is for

| A loft codebase still carries | Because | The check |
|---|---|---|
| a workaround for a closed `loft#` issue, a retired CLI/manifest form, or a `len`/`byte_at` UTF-8 hazard | nothing tells downstream code that an issue closed or a surface retired | 1 — `lifted` |
| a rule in its notes about loft that cites neither an open issue nor a probe | a belief is written once and never re-measured | 2 — `beliefs` |
| a loop or data shape rewritten by hand for speed | an older compiler punished the natural form | 3 — `canon` |
| a helper the stdlib, a published library or a sibling project already has — or a silent target stub in a `[c] shim` | the author did not look, the routine arrived later, or a port stubbed `__wasm__` | 4 — `reinvented` |

Why **`loft-libs-*` and `lib/`** are in this pass alongside the consumer applications:
[LIBRARY_DOC_REVIEW.md](LIBRARY_DOC_REVIEW.md) checks `///` prose staleness and worked-example
quality, not code workarounds, hand-rolled speed loops, reinvented helpers or C-shim target
stubs.  The larger pure-loft libraries (`zttext`, `drawing`, `stage`, `markdown`, `cbor`,
`hex_*`, `tile_world`) are loft's teaching corpus (`(Perf-Teach)`), so stale workarounds in
them teach every reader the wrong idiom.

## Who changes what

- **`bench/` and `lib/` (in-tree) + `loft-libs-*` (published libraries):** owned by **this**
  stream ([CLAUDE.md § Dogfood loop](../../CLAUDE.md)).  Findings are fixed on the library's
  testbed, verified across its target matrix, merged via PR, and republished to `loft-lang/registry`
  before the target's `## Outcome` is stamped `--done`.
- **Owned consumer applications (`moros`, `dryopea`, `crawler`, `tile-world-game`, `hexbody`,
  `routing`, `zero-trust-shared-files`):** **read-only from here by default** during engine work
  ([CLAUDE.md § Dogfood loop](../../CLAUDE.md) — never touch a sibling working copy or run `loft test`
  inside it).  Either the consumer's own session applies `doc/claude/releases/<cycle>/consumers/<target>.md`,
  or on an explicit owner ask an isolated worktree PR lands the upgrade; once green on current
  `main`, add the repository to `.github/workflows/consumer-main-health.yml` (`gate = yes`).
- **External / third-party consumer repositories (`moros-economy`):** never merged from here.
  Record the handoff in `releases/<cycle>/consumers/<target>.md` (or deliver a review branch / PR
  when asked) so the external maintainers review and approve it separately.

## The four checks

Each check has a mechanical candidate pass in `scripts/consumer_review.py` followed by probe-backed
reading.  Settle any non-obvious candidate with a small probe on both backends (`--interpret` and
`--native`), never by guessing.

### 1 — `lifted`: closed issues, retired surfaces, and mechanical hazards

- **Source.**  Closed `loft#N` issues (`PROBLEMS.md`, `git log`, tracker), the cycle's
  `CHANGELOG.md` migration notes, and known mechanical traps.
- **Candidates (`make consumer-review ARGS="lifted <target>"`).**
  1. Every `loft#N` citation in notes, `CLAUDE.md` and code comments whose issue is closed, plus
     inline-index / temp-local / declaration-order workarounds written for it.
  2. Retired CLI flags and manifest keys (`--native-release` → `--ship`, `--native-rust`,
     `LOFT_NATIVE_BACKEND`, `LOFT_LIB_BACKEND`, `--show-rust`, Rust `[library] native` /
     `[native] crate` / `[wasm.bridge] crate`, `store_persist_bind` → `store_persist_copy`,
     `compile_and_start` → `new Game()`, `not null` field modifiers), pre-`@C98` bare `use`,
     pre-`@C140` private fields across files without `#package`, and lockfiles pinning deprecated
     Rust-native library releases.
  3. `for i in 0..len(s)` paired with `s.byte_at(i)` (truncates multi-byte UTF-8; must use
     `size(s)`).
- **Outcome.**  Retire the workaround and stale note (in `loft-libs-*` directly; in consumers via
  the cycle report).  If the natural form fails on current `main`, file a `regression` issue with
  the consumer's `hit-by:` label and keep the workaround until fixed.

### 2 — `beliefs`: notes about loft, re-measured

- **Source.**  Sentences in `CLAUDE.md`, `*GOTCHAS*`, `*HANDOFF*`, `*WORRIES*`, `*NOTES*` and
  doc headers claiming what loft cannot do or does slowly.
- **Candidates (`make consumer-review ARGS="beliefs <target>"`).**  Lines matching prohibition or
  workaround markers (`NEVER`, `WORKAROUND`, `blocked`, `gotcha`, `slow`, `cannot`) that carry
  no open `loft#N`.
- **Outcome.**  `holds` (probe confirms it; file if a defect), `lifted` (probe passes cleanly on
  both backends; drop the note), or `cost` (runs but slower — hand to check 3).

### 3 — `canon`: hot paths against the performance portal

- **Source.**  The benchmark routines of [PERF_PORTAL.md](PERF_PORTAL.md), written in natural
  loft under `(Perf-Teach)` and held against Rust twins.
- **Candidates (`make consumer-review ARGS="canon <target>"`).**  Hand-written `while i < len(v)`
  record walks, flattened parallel arrays, copy-avoidance contortions (now replaceable by
  `-> &T` / `-> const &T` place returns or `&Tree?` links), and sequential loops over read-only
  context structs (now eligible for `par` on native threads and `--html` Web Workers).
- **Outcome.**  Drop the hand rewrite when the natural form meets the bar; file a performance
  defect (`@C136`) if a natural form exceeds `3x`; add a `PERF_PORTAL` bench row (`@PLN158`) when
  a real hot shape has no coverage yet.  A hand rewrite kept to avoid allocating — a scratch passed in
  by the caller, a buffer reused by hand — is dropped when the natural form reads `clean` in
  `make alloc-census` (`bench/portal/alloc_steady.py`, the allocation census of
  [@PLN244](plans/244-steady-state-allocation-reuse/README.md)): the runtime keeps what an op gives
  back, so the rewrite buys nothing a reader should copy.

### 4 — `reinvented`: existing routines and C-shim target parity

- **Source.**  [STDLIB.md](STDLIB.md), the published library catalogue (`make libcatalogue` →
  `LIBRARIES.md`), sibling projects, and `[c] shim` sources (`c/*.c`).
- **Candidates (`make consumer-review ARGS="reinvented <target>"`).**
  1. Project functions whose name or short body duplicates a stdlib or library routine (`clamp`,
     `hex_distance`, `escape_html`, `slugify`, custom byte-wise `text_lt` now that `text`
     implements `<` and `compare`).
  2. `#if defined(__wasm__)` / `#ifdef __wasm__` stubs in `[c] shim`s returning `0` / empty where
     WASI libc (`loft-wasi.js` / `wasmtime`) or engine imports can supply real parity.
- **Outcome.**  Call the stdlib/library routine; extend the library when it lacks an edge; extract
  a helper shared by two consumers into the matching `loft-libs-*` package; eliminate silent wasm
  stubs or refuse unsupported targets explicitly at compile time.

## Running the pass and recording completion

```bash
make consumer-review                              # census status for Cargo.toml's cycle + guard
make consumer-review ARGS="--guard"               # check LABELS.md, consumer-main-health, libs
make consumer-review ARGS="lifted routing"        # check 1 candidates (or omit target for all)
make consumer-review ARGS="beliefs dryopea"       # check 2 candidates
make consumer-review ARGS="canon loft-libs-world" # check 3 candidates
make consumer-review ARGS="reinvented loft-libs-core" # check 4 + C-shim wasm-stub check
make consumer-review ARGS="--done routing"        # stamp watermark once report file exists
```

What a completed target leaves in THIS repository:
- **One report per target** at `doc/claude/releases/<cycle>/consumers/<target>.md`, ending with a
  **`## Outcome`** section that names the actioned disposition: for `in-tree` and `library-repo`
  targets, the merged PR / commit sha, open tracking issue (`loft#N` / `@PLN`), or `no code changes
  needed`; for consumer targets, the upgrade PR / branch, handoff, or `no code changes needed`.
  Because it lives under `releases/<cycle>/`, it is a record doc and keeps its exact dates, shas
  and probe numbers.
- **Updated watermark** in the table below (`--done <target>` and `status` both refuse unless the
  cycle's report file exists AND its `## Outcome` section records an actioned disposition without
  `TODO`/`TBD`/`pending`).  Stamp the watermark in its own commit after code/library fixes land,
  following [SKILLS_REVIEW.md § Do it early](SKILLS_REVIEW.md).

## Census and watermarks

`bench` is project zero (consumer benches lifted from earlier project code can carry stale
workarounds too), followed by in-tree `lib`, the eight `loft-libs-*` repositories, and every
code-bearing consumer application.  `gate = yes` marks consumers wired into
`.github/workflows/consumer-main-health.yml`; `scripts/consumer_review.py --guard` verifies that
every `hit-by:` project in [.github/LABELS.md](../../.github/LABELS.md) (`hit-by:loft` aside),
every `consumer-main-health.yml` matrix entry, and every `loft-libs-*` repository has a row here.

| target | kind | checkout | label | gate | reviewed at |
|---|---|---|---|---|---|
| `bench` | `in-tree` | `bench` | `hit-by:loft` | `ci` | `2026-12` |
| `lib` | `in-tree` | `lib` | `hit-by:loft` | `ci` | `2026-12` |
| `loft-libs-assets` | `library-repo` | `../loft-libs-assets` | `-` | `revalidate-libs` | `2026-12` |
| `loft-libs-core` | `library-repo` | `../loft-libs-core` | `-` | `revalidate-libs` | `2026-12` |
| `loft-libs-docs` | `library-repo` | `../loft-libs-docs` | `-` | `revalidate-libs` | `2026-12` |
| `loft-libs-game` | `library-repo` | `../loft-libs-game` | `-` | `revalidate-libs` | `2026-12` |
| `loft-libs-graphics` | `library-repo` | `../loft-libs-graphics` | `-` | `revalidate-libs` | `2026-12` |
| `loft-libs-net` | `library-repo` | `../loft-libs-net` | `-` | `revalidate-libs` | `2026-12` |
| `loft-libs-plugins` | `library-repo` | `../loft-libs-plugins` | `-` | `revalidate-libs` | `2026-12` |
| `loft-libs-world` | `library-repo` | `../loft-libs-world` | `-` | `revalidate-libs` | `2026-12` |
| `moros` | `game` | `../moros` | `hit-by:moros` | `yes` | `2026-12` |
| `dryopea` | `game` | `../dryopea` | `hit-by:dryopea` | `yes` | `2026-12` |
| `crawler` | `game` | `../crawler` | `hit-by:crawler` | `yes` | `2026-12` |
| `moros-economy` | `port` | `../Moros-Economy-Development` | `hit-by:planets` | `yes` | `2026-12` |
| `tile-world-game` | `game` | `../tile-world-game` | `hit-by:tile-world` | `yes` | `2026-12` |
| `hexbody` | `game` | `../hexbody` | `-` | `yes` | `2026-12` |
| `routing` | `service` | `../routing` | `hit-by:routing` | `yes` | `2026-12` |
| `zero-trust-shared-files` | `service` | `../zero-trust-shared-files` | `hit-by:zerotrust` | `yes` | `2026-12` |

Design-only repositories with no `.loft` code yet (such as `../crew_punk`) enter this table once
they gain their first `loft.toml` or `.loft` source file.

## See also

[plans/231-against-rust/README.md](plans/231-against-rust/README.md) ·
[LIBRARY_DOC_REVIEW.md](LIBRARY_DOC_REVIEW.md) · [SKILLS_REVIEW.md](SKILLS_REVIEW.md) ·
[BUG_REVIEW.md](BUG_REVIEW.md) · [PERF_PORTAL.md](PERF_PORTAL.md) ·
[RELEASE.md](RELEASE.md) · [STABILITY_METHOD.md](STABILITY_METHOD.md)
