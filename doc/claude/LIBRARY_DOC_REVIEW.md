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
| `default` | 2027-01 | `a297de5b` | read on its doc comments and signatures against the bodies that moved; the sections still open are the ones `scripts/doc_review.py` lists for `default/*.loft` |
| `lib/git` | 2027-01 | `a297de5b` | `@GIT-001..005` cite live callers in `scan.loft` and `refresh.loft`; 14 `pub fn`s match `src/git_query.rs` and `loft.toml` carries `description` |
| `lib/lexer.loft` | 2027-01 | `a297de5b` | `@LEX-001..002` cite `lib/parser.loft`; 26 `pub fn`s and token/escape docs match their bodies |
| `lib/parser.loft` | 2027-01 | `a297de5b` | `parse` (`@PAR-001` -> `tests/docs/16-parser.loft`) documents the supported grammar; results it does not use are discarded with `_ =` |
| `lib/code.loft` | 2027-01 | `a297de5b` | the comments say that a downcast binds a copy and is written back (`@FR-B-Copy`); `deferred` in `examples-exempt.tsv` pending an emitter caller |
| `lib/logger.loft` | 2027-01 | `a297de5b` | `Log` and `Level` (`Debug`, `Info`, `Warning`, `Error`, `Fatal`) documented on all 3 `pub fn`s (`warning`, `error`, `fatal`); `exempt` in `examples-exempt.tsv` as the internal sink of `lib/parser.loft` |
| `lib/testlib.loft` | 2027-01 | `a297de5b` | `exempt` in `examples-exempt.tsv` — a fixture for `tests/docs/17-libraries.loft` and `tests/diagnostic_reach.rs`, deliberately trivial, so a call site teaches nothing its signature does not. `Point` and `Bag` documented as the fixtures they are |
| `lib/docs.loft` | 2027-01 | `a297de5b` | `exempt` in `examples-exempt.tsv` — one unfinished function writing heading-only pages; it asserts that the directory and the page can be written |
| `lib/process` | 2027-01 | `a297de5b` | `Command`'s format doors are `operator lit` / `operator hole_*`; `Lines` has `read_line` for one line and `operator next` for a loop; `deferred` in `examples-exempt.tsv` pending an external caller |
| `lib/audience_crystal` | 2027-01 | `a297de5b` | `@ACR-001..003` cite `01-editor-helpers.loft`; floor `loft >=2026.12.20261212` |
| `lib/engine_host` | 2027-01 | `a297de5b` | `@EHK-001..004` cite audience-demo kernels; `swap_start`, per-connection UDP session keys, and `run_local` match their docs |
| `arguments` | 2027-01 | `950fab87` | 0.2.9: manifest `description`, `categories`, and `width32 = true` match the 22-item CLI parser surface and guide |
| `cbor` | 2027-01 | `950fab87` | 0.1.15: zero-copy `get(self: const CborValue, key: text) -> const &CborValue?` and bounded input lengths match README, `///` docs, and catalogue |
| `crypto` | 2027-01 | `950fab87` | 0.5.5: BearSSL + Monocypher `[c] shim`, Argon2id `password_hash`/`password_verify`, `hmac_sha256_verify`, `constant_time_equal`, and `@CRY-001..008` match README and guide; two `*_for_test` HPKE fns remain `pub` |
| `random` | 2027-01 | `950fab87` | 0.5.5: `rand_below` and the 32-bit `Rand32` xoshiro128** tier (`seed32`, `get32`, `bits31`, `unit32`, `indices32`, `rand32*`, `seed_hw`) match the three-tier README and source docs |
| `regex` | 2027-01 | `950fab87` | 0.6.5: C99 backtracking `[c] shim`, `Match` result of `search`, step-budget null return, and `@RGX-001..003` match README and `docs/01-getting-started.loft` |
| `script` | 2027-01 | `950fab87` | 0.4.1: `glob_match` keeps one resume point; README and `@SCP-001..002` match; owes a guide |
| `zttext` | 2027-01 | `950fab87` | 0.1.7: `zttext_version()` matches `loft.toml`; `insert_text`, `apply_bidi`, and `justify` match README and guide |
| `iter` | 2027-01 | `950fab87` | 0.1.0: first review: sources, adapters and answers match README; the guide still says that `map` and `filter` always build a whole answer; owes a citation or a verdict |
| `assets` | 2027-01 | `9b29326c` | 0.5.3: pack builder/reader surface, `--ship` benchmark notes, and guide match |
| `glb` | 2027-01 | `9b29326c` | 0.1.13: the readers (`load_scene_glb`, `load_glb`, `load_rig_glb`), `pose_glb` and `joint_glb` match README and `@GLB-010..012`; the guide still says that no skins are read |
| `mesh3d` | 2027-01 | `9b29326c` | 0.1.6: `width32 = true`, manifest metadata, `@MSH-001..005`, and guide match |
| `drawing` | 2027-01 | `10d94424` | 0.6.1: draws on `canvas::Canvas`, colours as `u32`; README, guide and `@DRW-001..003` match |
| `gpu` | 2027-01 | `10d94424` | 0.6.1: `Target.width` / `height` / `kind`, colours as `u32`; README and `@GPU-001..002` match; the guide's rule on file-scope constants is outdated |
| `gpu_gl` | 2027-01 | `10d94424` | 0.3.10: README names its consumers and the targets it is tested on; owes a guide and an `examples-exempt.tsv` verdict |
| `gpu_host` | 2027-01 | `10d94424` | 0.1.3: `open`, `open_fullscreen`, `open_on`, `backends` and `GPU_HOST` match README; owes a guide and a verdict |
| `gpu_metal` | 2027-01 | `10d94424` | 0.2.6: README says where its window code comes from; owes a guide and an `examples-exempt.tsv` verdict |
| `gpu_paint` | 2027-01 | `10d94424` | 0.2.7: README says that `graphics` paints through it; `@GPP-001` matches; owes a guide |
| `gpu_record` | 2027-01 | `10d94424` | 0.3.6: the five functions and the log's form match README; owes a guide and a verdict |
| `gpu_vulkan` | 2027-01 | `10d94424` | 0.2.6: README names the backends it is tested on and the differences from OpenGL; owes a guide and an `examples-exempt.tsv` verdict |
| `graphics` | 2027-01 | `10d94424` | 0.16.4: windows, passes, materials and `gpu::Target` framebuffers match README; its canvas is the `canvas` package, passed on by `pub use`; the `@GFX` worked examples moved there, so it owes a citation or a verdict of its own |
| `gridmesh` | 2027-01 | `10d94424` | 0.3.0: surface, README and guide match |
| `imaging` | 2027-01 | `10d94424` | 0.6.2: `value()` and `rgba()` answer `u32`; the decode's size budget matches README and guide |
| `scene3d` | 2027-01 | `10d94424` | 0.9.2: pictures of any size (`add_image`), decals and torches match README; owes an `@S3D` citation and a guide |
| `shapes` | 2027-01 | `10d94424` | 0.5.6: `width32 = true` and `loft.toml` metadata; collision/geometry docs and guide match |
| `stage` | 2027-01 | `10d94424` | 0.23.1: every colour is a `u32`; README and `@STG-001..008` match; the guide miscounts the fields of `Place` |
| `text2d` | 2027-01 | `10d94424` | 0.5.2: draws on `canvas::Canvas`; README, guide and `@TXD-001..003` match |
| `tiles` | 2027-01 | `10d94424` | 0.8.0: colours and pixels are `u32`; README and `@TIL-001` match; owes a guide |
| `tween` | 2027-01 | `10d94424` | 0.1.4: `width32 = true` with single-precision tolerances; README, guide, and `@TWN-001..003` match |
| `canvas` | 2027-01 | `10d94424` | 0.1.3: first review: the 2D canvas split out of `graphics`; README and `@GFX-001..005` match; owes a `docs/*.loft` guide |
| `audio` | 2027-01 | `52945bf3` | 0.2.9: all 23 `pub` items carry `///` docs (`clip_rate`, `clip_channels`), Vorbis and Web Audio target docs match `c/audio_miniaudio.c` (miniaudio 0.11.26), `test_render` and `@AUD-001` verified with guide |
| `audio_bus` | 2027-01 | `52945bf3` | 0.2.1: all 20 `pub` items, `width32 = true`, C-backend target prose, `@BUS-001`, README, and guide verified on both backends |
| `fixstep` | 2027-01 | `52945bf3` | 0.1.4: `categories = ["game", "time"]` in `loft.toml`; clock, bank, and timer guide and README match |
| `input` | 2027-01 | `52945bf3` | 0.3.5: `graphics >=0.16.1` and compatibility floors in `loft.toml`; README, guide, and catalogue match |
| `screen` | 2027-01 | `52945bf3` | 0.2.2: all 15 `pub` items carry `///` docs (`height`, pointer/`typed` helpers, `open(..., fill)`), `test_scale_helpers` and `@SCR-001` verified with README and guide |
| `time` | 2027-01 | `52945bf3` | 0.4.3: `at_time` and `combine` are in README; `@TIM-001..005` match |
| `replay` | 2027-01 | `52945bf3` | 0.1.0: first review: tape, recorder and player match README and guide |
| `game_protocol` | 2027-01 | `e0ba296f` | 0.1.10: wire JSON decoding via `text as GameEnvelope?` and `server >=0.8.1` / `web >=0.5.0` floors match README and guide |
| `server` | 2027-01 | `e0ba296f` | 0.8.2: `receive` on `Server` and `WebSocket`, `listen_on` and the TLS doors are in README; source comments and the guide still say `next` where `receive` is meant |
| `ssh` | 2027-01 | `e0ba296f` | 0.1.6: `connect_pinned(host, port, key)` and `session.host_key()` (`SHA256:...`) documented across README, `src/ssh.loft`, and `docs/01-getting-started.loft` |
| `web` | 2027-01 | `e0ba296f` | 0.5.0: `net` component on host and `fetch()`/`WebSocket` in `--html`, certificate-validated `wss://`, and all 23 `pub` items match README, guide, and `loft.toml` |
| `hex_body` | 2027-01 | `74961409` | 0.3.8: read-only parameters are `const`; README, `USAGE.md` and `@HXB-001..008` match |
| `hex_draw` | 2027-01 | `74961409` | 0.1.16: details, stairs, balustrades, shells and rings match README; `Spiral` is named there |
| `hex_edge` | 2027-01 | `74961409` | 0.2.14: wall faces, pictures, frames, tiles and composition match README |
| `hex_field` | 2027-01 | `74961409` | 0.1.14: the sub-lattice (`SUB`, `cell_at_sub`) is in README beside the outline contract |
| `hex_fit` | 2027-01 | `74961409` | 0.1.7: `width32 = true`, explicit `[dependencies]`, and `loft.toml` metadata; guide and docs match |
| `hex_form` | 2027-01 | `74961409` | 0.1.10: exact miter/dot helpers, explicit `[dependencies]`, and `loft.toml` metadata; README and `USAGE.md` match |
| `hex_grid` | 2027-01 | `74961409` | 0.1.5: `width32 = true` and `loft.toml` metadata; lattice docs match |
| `hex_ground` | 2027-01 | `74961409` | 0.1.8: outlines, seating and the drawn triangles match README and `USAGE.md`; owes an `@HGR` citation |
| `hex_place` | 2027-01 | `74961409` | 0.1.9: 30-degree structure/stencil turning (`cellturn`, `stenciltext`, `hexseat`) documented in `USAGE.md` and `docs/02-turning.loft`; `width32 = true` and `[dependencies]` match |
| `hex_recover` | 2027-01 | `74961409` | 0.1.8: `width32 = true`, explicit `[dependencies]`, and guide/surface docs match |
| `hex_roof` | 2027-01 | `74961409` | 0.1.15: faces, thickness, holes and details match README; `USAGE.md` states what `roof_match` tries and answers |
| `hex_shape` | 2027-01 | `74961409` | 0.1.13: `wall_write_run`, `wall_edge_agrees` and `wall_angle_milli` decide in whole numbers; README and `USAGE.md` match |
| `hex_terrain` | 2027-01 | `74961409` | 0.1.9: `width32 = true` and `loft.toml` metadata; guide and README match |
| `hex_way` | 2027-01 | `74961409` | 0.1.10: read-only parameters are `const`; README, `USAGE.md` and `@HXY-001..007` match |
| `hex_world` | 2027-01 | `74961409` | 0.2.7: surface, README and guide match; `MAPFILE.md` describes a JSON contract the package does not implement (owner) |
| `tile_world` | 2027-01 | `74961409` | 0.14.5: `lay_cell` and `lay_stack` match README; `@TLW-001..002` tagged; owes a guide |
| `hex_walk` | 2027-01 | `74961409` | 0.1.4: first review: README and guide match; owes a citation or a verdict |
| `pluginabi` | 2027-01 | `6d0a68cf` | 0.1.11: single-decode `reply_is_ok` and `check_request`, place-returning `pa_get`, `crypto >=0.5.1` floor, `@PAB-001..003`, and README match |
| `html` | 2027-01 | `d4e9f783` | 0.1.4: `width32 = true`, `loft.toml` metadata, and `@HTM-001..002` docs on `escape_html` match |
| `markdown` | 2027-01 | `d4e9f783` | 0.2.9: `width32 = true`, `byte_at` block scanners, and CommonMark `html_escape` doc (`@MKD-003`) match |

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
