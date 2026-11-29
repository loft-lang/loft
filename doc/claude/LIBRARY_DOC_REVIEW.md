<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Library documentation review — the by-hand protocol

> Origin: [@PLN141](lib_plans/141-library-worked-examples/README.md) (worked
> examples). Run for **every release**, before the tag: it is part 1 of the release's
> documentation validation ([RELEASE.md § Documentation validation — required for EVERY
> release](RELEASE.md)): it runs in full halfway through the cycle (`M-doc-validation-mid`)
> and over what moved since then before the tag (`M-doc-validation`); both rows block the tag
> until they are done.  The automated `check_doc_drift.sh examples` gate additionally blocks dangling or
> duplicate citations inside loft, and only advises in a library repo (below).

## Why a by-hand pass exists

> ⚠ **The gate BLOCKS inside loft and ADVISES in a library repo**, and the asymmetry is
> deliberate. `examples` and `examples-index` are the only two checks that span
> repositories: a library's CI checks loft out as `loft-src` and runs *loft's* script
> against the library, so the rules arrive from whatever loft `main` happens to be. A
> blocking gate fails in both directions: a new rule in loft reddens a library's next PR
> for a file that PR never touched, and switching a *library checkout's branch* turns
> loft's own run red with dangling tags, a failure with no bad commit in either repo. A gate whose rules change
> under you, from a repo you do not control, lands its red on whoever opens the next PR.
>
> It follows this repo's own diagnostic rule: **a diagnostic gates if and only if ignoring
> it can produce a wrong result** ([CLAUDE.md](../../CLAUDE.md) § Two diagnostic tiers). A
> dangling doc citation is a broken link; it cannot. Inside loft — which owns the generator
> *and* the feature-doc citations, with no cross-repo coupling — it still gates, and the
> scanner's own selftests gate everywhere, because a scanner that stops following its
> documented rules is loft's bug whoever runs it.
>
> **Advisory does not mean quiet.** The findings go to the library PR's job summary in
> full — the same place a failing test writes its excerpt, so it is as visible as a red
> tick without being able to block a merge.
>
> **Advisory costs you a local pass/fail, so one command gives it back:** `make
> examples-preflight REPO=<library>` gates the citation faults CI reports and exits
> non-zero on them, without demanding the index, which is not committed.
> `EXAMPLES_GATE=hard` restores full blocking for a repo that wants it.
>
> ⚠⚠ **`examples-index.tsv` is not committed in a library repo at all — CI builds it.**
> The index is DERIVED and its generator is in loft, so a committed copy there can only
> rot: it cannot be regenerated where it sits, and "regenerate it" names a command that
> repo does not have. CI emits it per run (`check_doc_drift.sh emit-examples-index`),
> folds it into the job summary and uploads it as an artifact. **A derived file that is
> never committed cannot be stale** — that retires the failure mode rather than
> downgrading it. loft keeps its own committed copy: loft owns the generator, and a
> greppable offline index is what the agent development model runs on.


The automated gate (`scripts/check_doc_drift.sh examples`) catches the two failures a
machine can see: a worked-example tag that **dangles**
(cited, but no test carries it) or **duplicates** (one tag on two functions). It
cannot see the two failures that actually rot a library's docs over time:

- **Staleness** — a `///` doc comment that still resolves and still reads
  cleanly, but does not describe what the function *does now* (a parameter
  changed meaning, the return contract shifted, a behaviour note went out of
  date). The prose is internally consistent, so nothing flags it; only a human
  reading it against the current body notices.
- **Example quality** — a cited example that is valid and runs, but is not
  the *clearest* demonstration: a better real call site has since appeared in a
  consumer, or the tagged test drifted to exercise an edge case rather than the
  common path.

Both need judgment. This protocol is the monthly pass that supplies it, kept
cheap by a **watermark + changed-since worklist** so each month reviews what
actually moved, not all ~350 public functions.

## Cadence and scope

- **When:** every release, before tagging it. Libraries are not release-coupled for
  *publishing* (RELEASE.md § What forces a release), but their docs are reviewed with
  every release.
- **Who:** one reviewer per pass — a human, or an agent steered through the steps
  below. Splitting libraries across passes is fine; the watermark carries state.
- **What:** the whole distribution — the loft stdlib (`default/`), the in-tree
  libraries (`lib/*`), and every package in the registry. `make libraries-review`
  names the population and says which part of it this pass owes; you never pick
  the list by hand.  This pass covers **documentation and worked-example quality**;
  retired `loft#` code workarounds, speed rewrites, reinvented helpers and C-shim
  target stubs across `loft-libs-*` and `lib/*` are checked by
  [CONSUMER_REVIEW.md](CONSUMER_REVIEW.md) (`make consumer-review`).
- **The other half of the pass:** the feature catalogue (`@F`/`@I`) is reviewed with
  the same release through `make features-review SINCE=<previous release tag>`, with
  `make features-check` as its pre-flight — the previous tag is its watermark. Same two
  questions, and the same requirement: both halves are part of `M-doc-validation-mid` and `M-doc-validation`, so
  run both and treat the union as one worklist.

## The pass — per library

### 0. Pre-flight (automated — must be green first)

```bash
scripts/check_doc_drift.sh examples     # no dangling / duplicate citations
make features-check                     # feature-catalogue shadow in sync (if touched)
make libcatalogue                       # the catalogue builds without breakage
```

`make libcatalogue` is a hard precondition for step 1, not just hygiene: the library
aid reads the snapshots it writes, and those are a **local build by design** (@PLN112 —
a committed copy silently lagged `origin/main`). Skip it and the "what moved" answer is
last month's, which is worse than no answer.

Green here is **necessary, not sufficient** — it means no cheap failure remains,
so the manual budget goes entirely to staleness and quality.

### 1. Generate the worklist

Two steps, coarse then fine. First, which libraries does this pass owe anything?

```bash
make libraries-review
```

It answers the only two questions a program can: what is **structurally missing** (a
library with no watermark row, so it has never been reviewed; one whose source cites no
worked example and carries no `examples-exempt.tsv` verdict; a watermark row naming a
library that does not exist), and which reviewed libraries have **moved** since the
commit their watermark records — with the commit count and how many `pub fn` lines
changed, so "three commits, zero signatures" can be read and dismissed in seconds. It
is a report: it never fails, and it never judges whether a doc is *good*.  It also places
each registry description: at home in `loft.toml`, with no field behind it, or different
from it — where the text lives, never whether it is true (§ 2b).

Then, for each library the aid put on the list, the per-function worklist:

```bash
scripts/doc-review.sh --since <its-watermark-commit> <library-tree>
```

It prints three things: a **coverage** count (a health signal, not a target —
most functions are self-evident and correctly carry no example), the **citation
inventory** (every `// Example:` site), and the high-signal part — every public
function whose **signature changed** since the last review. A changed signature
is the number-one source of a stale doc.

### 2. Re-read the changed docs (staleness)

For each function on the changed-since list, read its `///` doc against its
current body: do the description, each parameter's meaning, the return contract,
and any inline example still match what the code does **now**? Doc edits are XS —
**fix drift on the spot**.

Then the README and the guide, the same way: **run every example in them**, and measure
every claim that names a target, a number or a limitation. The defect met most is an
example written as `use lib;` followed by a bare name — a bare `use` brings in only the
`lib::` qualifier (@C98), so it does not compile; the cure is `use lib::*;`. The next is a
limitation the code has since outgrown: "does not build on `--native-wasm`", "is not
drawn", "import it in this order". A limitation is a claim — run it before keeping it.

### 2b. Read the registry entry (description and categories)

The registry description is the first text a searcher reads, and nothing executes it.  Read
it, and the categories, against the library's API as it is now: **every capability it names
exists** as a public function or type, and the thing the library is chiefly for is in it.
crypto's named ChaCha20-Poly1305 and XChaCha20-Poly1305 for four months; the library never had
either.

Its home is `description` (and `categories`) in the library's `loft.toml`: a publish copies
the field into the index (`registry_maintain.sh --only <pkg>` signs that with `--expect-meta`).
`make libraries-review` lists every library whose index text has **no field behind it** — it
was written into the index by hand, and no publish will ever correct it — and every one whose
field differs from the index (published before its last edit).  The fix is the same either
way: write the true text into `loft.toml` in the library's PR; the library's next publish
carries it.  Never edit `index.json` for it — a description changed there has no home and
drifts again.

### 3. Fill the highest-value coverage gap (examples)

From the *uncited* public functions, pick the ones a reader "knows exists but
cannot use from the signature alone" — the ratchet's rule (@PLN141 § Scope
discipline).  **This step is where @PLN141's tail lives now that the plan is
closed:** a package that lands after a rollout owes a verdict like any other, and
step 1's "owe a worked-example verdict" list is what surfaces it.  ⚠ That list is
built from a local snapshot, so a stale one omits exactly the newest packages —
the aid states its age and warns past two days; refresh with `make libcatalogue`
before trusting the worklist. Author a worked example for **one or two per pass** (a tagged test,
or a citation to a real consumer call site). The ratchet only goes up; there is
no sweep, and a function whose use is self-evident is left alone.

### 3a. Write a guide for a library that owes one

**This step is where @PLN149's tail lives now that the plan is closed.**  The four
documentation tiers, the guide contract and the rendering all shipped; what remains is
CONTENT, one library at a time — and it never finishes, because a package published next
month owes a guide too.  A plan that cannot reach a done state is a standing practice
wearing a plan's clothes, so it lives here instead.

Step 1's aid reports the queue rather than a document listing it:

```
  -- guides (Tier 1: docs/*.loft, run by the library's own CI on both backends) --
    16 have one · 25 owe one · 0 not measured
```

⚠ **Three states, and the third is the one that matters.**  The `guide` flag is recorded
by `scripts/refresh-unreleased.py`, whose cache reuses any entry whose sha has not moved —
so an entry written before the field existed carries no flag.  Counted as *no guide* it
invents a worklist; counted as *has one* it hides real gaps.  Neither is a measurement, so
"not measured" is its own count and names the refresh.  The flag backfills on the next
ordinary run (it is one directory listing, independent of the API extractor), so the third
state should be 0 in practice; a non-zero one means the snapshot has not been refreshed.

Write **one per pass**, and pick by who is reached: a library other packages depend on is
one more readers arrive at, and the aid's dependants column ranks that.  The contract is
[LIBRARY_AUTHORING.md § 2c](LIBRARY_AUTHORING.md) — five parts, `main` calls every section,
green on both backends with identical output.  Two rules that are easy to skip and are what
make a guide worth trusting:

- **Measure every asserted number before writing it.**  A guide is a running program, so a
  recalled value is a red run at best and a confidently wrong page at worst.
- **Falsify it.**  Invert one load-bearing assertion, confirm the file goes red, restore.
  A section whose asserts cannot fail reads as verified and is not — which is exactly the
  defect that made `main` calling every section a rule.

### 4. Spot-check example quality (freshness)

For a **rotating handful** of already-cited functions (the inventory from step
1), open the cited test: is it still the *clearest* demonstration of the common
path? Has a new consumer usage become a better example? Re-point or improve if
so — a worked example is only worth its tag while it teaches.

### 5. Record and route findings

Fix XS/S (doc edits, a clearer example) in the same pass. File M+ — a function
whose doc drift reveals an actual behaviour bug, or a gap that needs design — as
a GitHub issue per the [bug-filing policy](../../CLAUDE.md) (`Fixes #N`), never
inline. Don't scope-creep the review into unrelated fixes.

### 6. Bump the watermark

Update the library's row in the table below — `reviewed through` to this cycle, `at
commit` to the ref this pass ended on (`git rev-parse --short HEAD` in that library's
repo). A library reviewed for the first time gets a **new row**; that is what moves it
out of the aid's "never reviewed" list.

Leaving `at commit` empty is not free: next month the aid can only say *reviewed, but
no commit recorded — nothing to diff against*, and that library falls back to a full
re-read. The watermark is the entire mechanism that keeps a quiet month cheap.

## Watermarks

"Reviewed through" = the last monthly pass that read this library's docs; "at
commit" = the ref that pass ended on — the baseline `make libraries-review` diffs
against to say what has moved since.

**A row means a review happened.** The libraries that have *not* been reviewed are
not listed here — `make libraries-review` derives that backlog from the actual
population (the in-tree trees plus every package in the registry snapshot), so a
placeholder row would be a second list of the same fact, drifting the moment a
library is published or renamed.

The **key column is machine-read** — one library per row, spelled exactly as the aid
keys it: the path for an in-tree tree (`default`, `lib/git`, `lib/lexer.loft`), the
package name for a published one (`graphics`). A key that matches nothing is reported
as a STALE ROW rather than ignored.

| library | reviewed through | at commit | notes |
|---|---|---|---|
| `default` | 2026-12 | `5a1cfc86` | `path_inside(root, path)` confines untrusted relative paths (`@FR-Path-Inside`); `store_load_url` pins `.dschema` with `schema_sha256`; refused paths return `FileResult.Other` (`@FR-Path-Refuse`); `exp` calls libm; all `///` prose verified on both backends |
| `lib/git` | 2026-12 | `5a1cfc86` | `@GIT-001..005` cite live callers in `scan.loft` and `refresh.loft`; 14 `pub fn`s match `src/git_query.rs` and `loft.toml` carries `description` |
| `lib/lexer.loft` | 2026-12 | `5a1cfc86` | `@LEX-001..002` cite `lib/parser.loft` (`16-parser.loft`); 26 `pub fn`s and token/escape docs match their bodies |
| `lib/parser.loft` | 2026-12 | `5a1cfc86` | `parse` (`@PAR-001` -> `tests/docs/16-parser.loft`) documents the supported grammar and matches `16-parser.loft` |
| `lib/code.loft` | 2026-12 | `5a1cfc86` | `type_name` and `def_type` guard out-of-range indices; `Code` and `Structure` documented; `deferred` in `examples-exempt.tsv` pending an emitter caller |
| `lib/logger.loft` | 2026-12 | `5a1cfc86` | `Log` and `Level` (`Debug`, `Info`, `Warning`, `Error`, `Fatal`) documented on all 3 `pub fn`s (`warning`, `error`, `fatal`); `exempt` in `examples-exempt.tsv` as the internal sink of `lib/parser.loft` |
| `lib/testlib.loft` | 2026-11 | `231a813a` | `exempt` in `examples-exempt.tsv` — a fixture for `tests/docs/17-libraries.loft` and `tests/diagnostic_reach.rs`, deliberately trivial, so a call site teaches nothing its signature does not. `Point` and `Bag` documented as the fixtures they are |
| `lib/docs.loft` | 2026-11 | `a8cc8a38` | `exempt` in `examples-exempt.tsv` — one unfinished function writing heading-only pages. Comments restated as rules instead of the loft#1339 story; its gating nullable warnings (and two in `lib/lexer.loft`) discharged |
| `lib/process` | 2026-12 | `5a1cfc86` | 20 `pub` items match `src/process_run.rs` and `loft.toml` carries `description`; `deferred` in `examples-exempt.tsv` pending an external caller |
| `lib/audience_crystal` | 2026-12 | `5a1cfc86` | `@ACR-001..003` cite `01-editor-helpers.loft`; `crystal_mesh_to_lines` documents `graphics` line upload and `loft.toml` carries `description` |
| `lib/engine_host` | 2026-12 | `5a1cfc86` | `@EHK-001..004` cite audience-demo kernels; `swap_start`, per-connection UDP session keys, and `run_local` match their docs |
| `arguments` | 2026-12 | `bd18dfe7` | 0.2.9: manifest `description`, `categories`, and `width32 = true` match the 22-item CLI parser surface and guide |
| `cbor` | 2026-12 | `bd18dfe7` | 0.1.15: zero-copy `get(self: const CborValue, key: text) -> const &CborValue?` and bounded input lengths match README, `///` docs, and catalogue |
| `crypto` | 2026-12 | `bd18dfe7` | 0.5.2: BearSSL + Monocypher `[c] shim`, Argon2id `password_hash`/`password_verify`, `hmac_sha256_verify`, `constant_time_equal`, and `@CRY-001..008` match README and guide; two `*_for_test` HPKE fns remain `pub` |
| `random` | 2026-12 | `bd18dfe7` | 0.5.3: `rand_below` and the 32-bit `Rand32` xoshiro128** tier (`seed32`, `get32`, `bits31`, `unit32`, `indices32`, `rand32*`, `seed_hw`) match the three-tier README and source docs |
| `regex` | 2026-12 | `276986c2` | 0.6.4: C99 backtracking `[c] shim`, `Match` result of `search`, step-budget null return, and `@RGX-001..003` match README and `docs/01-getting-started.loft` |
| `script` | 2026-12 | `276986c2` | 0.4.0: all 11 `pub` items documented, `set(words)` builder trigger and `use script;` import rule documented in README/source, `@SCP-001..002` tagged; owes `docs/*.loft` guide |
| `zttext` | 2026-12 | `bd18dfe7` | 0.1.7: `zttext_version()` matches `loft.toml`; `insert_text`, `apply_bidi`, and `justify` match README and guide |
| `assets` | 2026-12 | `52556752` | 0.5.3: pack builder/reader surface, `--ship` benchmark notes, and guide match |
| `glb` | 2026-12 | `52556752` | 0.1.9: `save_glb` and `save_scene_glb` surface, manifest metadata, and guide match |
| `mesh3d` | 2026-12 | `52556752` | 0.1.6: `width32 = true`, manifest metadata, `@MSH-001..005`, and guide match |
| `drawing` | 2026-12 | `0cb67ffb` | 0.5.4: `width32 = true`, `i64` colour fields for 32-bit parity, and `--ship` benchmark docs match API and guide |
| `gpu` | 2026-12 | `30b80cb9` | 0.4.3: all 73 `pub` items carry `///` docs (`pointer_y`, `present_into`, `capture`, `into`, `close`), README and new `docs/01-getting-started.loft` guide compile and run on both backends, `@GPU-001..002` tagged |
| `gpu_gl` | 2026-12 | `1a283f6d` | 0.3.6: all 6 `pub fn`s (`table`, `renderer`, `checked`, `check`, `faults`, `check_catches`) documented for the OpenGL 3.3 / GLES3 / WebGL2 backend; owes `examples-exempt.tsv` verdict and README Rust-backend cleanup |
| `gpu_host` | 2026-12 | `0cb67ffb` | 0.1.1: all 4 `pub fn`s (`backends`, `open`, `open_fullscreen`, `open_on`) documented (`Metal -> OpenGL -> Vulkan` order and `GPU_HOST` override); owes worked-example verdict and `docs/*.loft` guide |
| `gpu_metal` | 2026-12 | `5a3e66c3` | 0.2.3: all 5 `pub fn`s (`table`, `checked`, `check`, `faults`, `check_catches`) documented for the macOS Metal backend (`msl` + `gpu_position`); owes `examples-exempt.tsv` verdict and README Rust-backend cleanup |
| `gpu_paint` | 2026-12 | `30b80cb9` | 0.2.1: all 9 `pub` items, `p.resize` table row, C-backend target prose, and `@GPP-001` match README and tests; owes `docs/*.loft` guide |
| `gpu_record` | 2026-12 | `f2f1dd23` | 0.3.1: all 5 `pub fn`s (`table`, `log`, `reset`, `live`, `refuse_source`) documented for headless GPU call logging (exercised by `gpu/docs/01-getting-started.loft`); owes worked-example verdict |
| `gpu_vulkan` | 2026-12 | `1a283f6d` | 0.2.4: all 5 `pub fn`s (`table`, `checked`, `check`, `faults`, `check_catches`) documented for the Linux Vulkan 1.3 backend (`spirv` via `spirv.py`); owes `examples-exempt.tsv` verdict and README Rust-backend cleanup |
| `graphics` | 2026-12 | `30b80cb9` | 0.14.5: all 123 `pub` items carry `///` docs (including `blend_pixel`, `save_png`, `load_png`, `load_png_bytes`, `rgba`) over `gpu`, `width32 = true`, README and guide match |
| `gridmesh` | 2026-12 | `0cb67ffb` | 0.2.9: `width32 = true` and `loft.toml` metadata; 32-item surface and docs match |
| `imaging` | 2026-12 | `1cca065f` | 0.5.6: lodepng `[c] shim`, `width32 = true`, `Pixel.rgba() -> i64`, and `File.png(max_pixels = 67108864)` (`@IMG-006`) match README, guide, and manifest |
| `scene3d` | 2026-12 | `0cb67ffb` | 0.6.2: all 23 `pub` items (`Scene`, tiles, cell light, 64-torch reach/flicker, billboard cards, hero cut-away, fixed/free cameras) carry `///` docs matching README; owes `@S3D` citation and `docs/*.loft` guide |
| `shapes` | 2026-12 | `0cb67ffb` | 0.5.6: `width32 = true` and `loft.toml` metadata; collision/geometry docs and guide match |
| `stage` | 2026-12 | `30b80cb9` | 0.21.3: `gl_stage(w)` / `gl_render(g, w, ...)`, `i64` `opaque`, `width32 = true`, and the 6 place-returning `node`/`layer`/`view` (`_ref`) accessors match README and guide |
| `text2d` | 2026-12 | `0cb67ffb` | 0.4.9: `width32 = true` and `graphics >=0.14.3` floor; vector-glyph surface and docs match |
| `tiles` | 2026-12 | `30b80cb9` | 0.7.2: all 30 `pub` items carry `///` docs (`colour_count`, `free_sheet`, `free_surface`, `free_layer`, `get_cell`), `use tiles;` README example and `test_rgb565` verified, `@TIL-001` tagged; owes `docs/*.loft` guide |
| `tween` | 2026-12 | `0cb67ffb` | 0.1.3: `width32 = true` with single-precision tolerances; README, guide, and `@TWN-001..003` match |
| `audio` | 2026-12 | `f3cd1470` | 0.2.8: all 23 `pub` items carry `///` docs (`clip_rate`, `clip_channels`), Vorbis and Web Audio target docs match `c/audio_miniaudio.c` (miniaudio 0.11.26), `test_render` and `@AUD-001` verified with guide |
| `audio_bus` | 2026-12 | `f3cd1470` | 0.2.0: all 20 `pub` items, `width32 = true`, C-backend target prose, `@BUS-001`, README, and guide verified on both backends |
| `fixstep` | 2026-12 | `64596af1` | 0.1.4: `categories = ["game", "time"]` in `loft.toml`; clock, bank, and timer guide and README match |
| `input` | 2026-12 | `64596af1` | 0.3.2: `graphics >=0.14.4` and compatibility floors in `loft.toml`; README, guide, and catalogue match |
| `screen` | 2026-12 | `f3cd1470` | 0.2.2: all 15 `pub` items carry `///` docs (`height`, pointer/`typed` helpers, `open(..., fill)`), `test_scale_helpers` and `@SCR-001` verified with README and guide |
| `time` | 2026-12 | `64596af1` | 0.4.2: `categories = ["time", "game"]` in `loft.toml`; operator and proleptic-Gregorian docs and `@TIM-001..002` match |
| `game_protocol` | 2026-12 | `bb96bee1` | 0.1.8: wire JSON decoding via `text as GameEnvelope?` and `server >=0.7.6` / `web >=0.5.0` floors match README and guide |
| `server` | 2026-12 | `ab1806d1` | 0.8.0: `net` component works on both `--interpret` and `--native`, `srv.allow_origins` and `WsEvent.headers` / `ev.header(name)` documented in README and `src/server.loft` |
| `ssh` | 2026-12 | `ab1806d1` | 0.1.6: `connect_pinned(host, port, key)` and `session.host_key()` (`SHA256:...`) documented across README, `src/ssh.loft`, and `docs/01-getting-started.loft` |
| `web` | 2026-12 | `cd99f3a4` | 0.5.0: `net` component on host and `fetch()`/`WebSocket` in `--html`, certificate-validated `wss://`, and all 23 `pub` items match README, guide, and `loft.toml` |
| `hex_body` | 2026-12 | `9e5a1910` | 0.3.x: `width32 = true` and `loft.toml` metadata; guide and surface docs match |
| `hex_draw` | 2026-12 | `9e5a1910` | 0.1.10+: straight cell walls, openings, and rooms (`cellwalls`, `cellopen`, `cellrooms`) documented in `USAGE.md` and `docs/02-walls-from-cells.loft`; `width32 = true` and `[dependencies]` match |
| `hex_edge` | 2026-12 | `9e5a1910` | 0.2.7+: `loft.toml` metadata and explicit `[dependencies]`; guide and `passable` surface docs match |
| `hex_field` | 2026-12 | `9e5a1910` | 0.1.12: `trace_edges` (`EdgeMap`), stencil queries, `const` `height_get`/`label_get`, and `width32 = true` match README and guide |
| `hex_fit` | 2026-12 | `9e5a1910` | 0.1.6+: `width32 = true`, explicit `[dependencies]`, and `loft.toml` metadata; guide and docs match |
| `hex_form` | 2026-12 | `9e5a1910` | 0.1.9+: exact miter/dot helpers, explicit `[dependencies]`, and `loft.toml` metadata; README and `USAGE.md` match |
| `hex_grid` | 2026-12 | `9e5a1910` | 0.1.4+: `width32 = true` and `loft.toml` metadata; lattice docs match |
| `hex_ground` | 2026-12 | `9e5a1910` | 0.1.4: all 23 `pub` items (`Ground`, terraces, hill, seat, dig, `ground_cliffs`, `ground_sharpen`, `ground_height_on`), `USAGE.md`, and `docs/01-getting-started.loft` match; owes `@HGR` citation |
| `hex_place` | 2026-12 | `9e5a1910` | 0.1.7+: 30-degree structure/stencil turning (`cellturn`, `stenciltext`, `hexseat`) documented in `USAGE.md` and `docs/02-turning.loft`; `width32 = true` and `[dependencies]` match |
| `hex_recover` | 2026-12 | `9e5a1910` | 0.1.7+: `width32 = true`, explicit `[dependencies]`, and guide/surface docs match |
| `hex_roof` | 2026-12 | `9e5a1910` | 0.1.10+: `width32 = true`, explicit `[dependencies]`, and guide/surface docs match |
| `hex_shape` | 2026-12 | `9e5a1910` | 0.1.11: multi-rectangle `box_part` / `parts_fill` / `parts_reach` documented in `USAGE.md`; `[dependencies]` and `loft.toml` metadata match |
| `hex_terrain` | 2026-12 | `9e5a1910` | 0.1.x: `width32 = true` and `loft.toml` metadata; guide and README match |
| `hex_way` | 2026-12 | `9e5a1910` | 0.1.7+: `width32 = true` and explicit `[dependencies]`; guide and README match |
| `hex_world` | 2026-12 | `9e5a1910` | 0.2.x: `width32 = true`; guide and README match (unreached `src/overland.loft` and `src/wall.loft` remain for owner removal) |
| `tile_world` | 2026-12 | `da81b94a` | 0.14.2: all 60 `pub` items carry `///` docs (`changed_since` monotonic-counter contract, `shades`, `copy`, `walkable_kind`, `thing_height`, `VOID`), all 7 `tests/*.loft` run `test_*` functions, `@TLW-001..002` tagged; owes `docs/*.loft` guide |
| `pluginabi` | 2026-12 | `3e7c4dab` | 0.1.11: single-decode `reply_is_ok` and `check_request`, place-returning `pa_get`, `crypto >=0.5.1` floor, `@PAB-001..003`, and README match |
| `html` | 2026-12 | `cce32e41` | 0.1.4: `width32 = true`, `loft.toml` metadata, and `@HTM-001..002` docs on `escape_html` match |
| `markdown` | 2026-12 | `cce32e41` | 0.2.6: `width32 = true`, `byte_at` block scanners, and CommonMark `html_escape` doc (`@MKD-003`) match |

Each pass's notes, row by row, are in [LIBRARY_DOC_REVIEW-history.md](LIBRARY_DOC_REVIEW-history.md).

### Type descriptions owed a release

Every `pub struct`/`pub enum` in the published distribution has a one-line description
directly above its declaration on the `doc-types-2026-09` branch of each library repo
that had one — `loft-libs-graphics`, `-world`, `-net`, `-core`, `-assets` and `-docs`
(loft#1342).  `make libraries-review` counts over the REGISTRY's published surface, so
its `type` figure moves only once those branches merge and the libraries republish:
the branches are the fix, the release is the owner's step.

## What this is NOT

- **Not a gate on its own aids.** `make libraries-review` and `make features-review` are
  reports that never fail; what blocks the release is the checklist row
  `M-doc-validation-mid` and `M-doc-validation`, ticked once the reads they list are done.
- **Not a full re-sweep.** The watermark + changed-since worklist bound each
  pass to what moved. A month with no library changes is a five-minute pass.
- **Not a coverage mandate.** A low citation count is healthy when the uncited
  functions are self-evident. The target is "every *non-obvious* function has a
  *current, clear* example", never "every function has one".

## See also

- [@PLN141](lib_plans/141-library-worked-examples/README.md) — the worked-example
  mechanism (tag family, `check_doc_drift.sh examples`, `idx` ingestion).
- [DOC_QUALITY.md](DOC_QUALITY.md) — how the docs themselves should read.
- [RELEASE.md](RELEASE.md) — the monthly cadence this pass rides.
- `scripts/doc-review.sh` — the per-function worklist generator invoked in step 1.
- `make libraries-review` — the per-library worklist that picks what step 1 drills into
  (`scripts/check_doc_drift.sh libraries-progress`); `make features-review` is its
  feature-catalogue twin.
