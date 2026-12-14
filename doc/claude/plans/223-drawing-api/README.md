<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 223 — The drawing API after 0.14

Tracker: [@PLN223](https://github.com/loft-lang/plans/issues/223).  The issue holds the design
in full (the objects, the calls that go, the frame before and after); this file holds the
state, the steps, and the probes the design rests on.

## Status

**DONE 2026-12-09** — built and merged in loft-libs-graphics#141: `graphics` 0.16.0, `gpu` 0.6.0, the new
`canvas` 0.1.0, and a release of every package that depends on them — `scene3d` 0.9.0 and
`stage` 0.23.0 declared breaks too (a field added to a record is one, private or not).  The surface now lives in
the libraries' docs: `graphics/README.md` § Surface and § Moving from 0.15, `canvas/README.md`,
`gpu/README.md` (`State.bias`, `GPU_BACKEND_BIAS`), `scene3d/README.md` (decals).

Routed, not this plan's: **B5** (crawler and dryopea onto 0.16) to the next monthly consumer
review ([CONSUMER_REVIEW.md](../../CONSUMER_REVIEW.md)), which applies § Moving from 0.15;
**C2** is @PLN222's open step 22 (the browser); **T1–T7** moved to
[@PLN222](../222-graphics-on-gpu/README.md) § Sub-arcs, where step 1–3's unmeasured cost already
pointed.  Found on the way and filed: loft#2863 (`lib::Enum::Variant` does not parse; under
`use lib;` a variant is written `lib::Enum.Variant`, one with fields `lib::Variant { … }`),
loft#2864 (`loft compat api` counts a `pub use` re-export as removed).

## Goal

A draw is `pass.draw(mesh, material)`, and nothing a draw reads is set anywhere else: a pass
is a value that lives exactly as long as it is drawn into; a material holds its shader, its
values, its textures and its depth, blend and cull; the window holds no setting a draw reads.
That is `gpu`'s own model with names instead of positions.

## Effort + design

- **Effort:** L (B1–B5), S each for A and C1
- **Design:** ✓ for the shape; the timing rows T1 and T3 can still change it

## Phase ordering

| # | Step | Goes red on | State |
|---|---|---|---|
| A1 | `gpu` 0.4.1 declares its break; every dependent asks for it | `loft compat check --full` | done: loft-libs-graphics#119, ten packages published |
| A2 | `graphics` 0.14.0, `stage` 0.21.0, `gpu_gl` 0.3.2 published; the consumers on 0.14 | their suites | done: crawler#22, dryopea#4 merged |
| B1 | `Material` and `Pass` beside the 0.14 calls, both through one core | graphics' tests written twice, same pixels | done |
| B2 | The window's 2D kit on `gpu_paint`; `Painter` calls become pass calls | `gpu_paint/tests/same_as_graphics.loft` | done |
| B3 | `stage` on the new calls | its tests | done: 168 of 168.  It found a pass rebound before the old value's drop ended the new pass (the light map 192 levels off): a pass now carries a serial, and the window ends only the pass that is open |
| B4 | The 0.14 calls removed; `gpu::Texture` and `gpu::Target` unwrapped | the four predictions below | done, as `graphics` **0.16.0**: 0.15.0 was taken by the colour release |
| B5 | crawler and dryopea on 0.16 | their pixel probes | routed: the consumer review |
| B6 | **Decals**: `gpu::State.bias`, each backend's own way (OpenGL's polygon offset, Vulkan's depth bias, Metal's `setDepthBias`); `Material.bias`; `scene3d.set_decals` | a decal on a wall at a grazing angle: no pixel of the wall shows through, none of it through a nearer wall; without the bias the wall shows through (96 of 96 in scene3d) | done: gpu_metal's and gpu_vulkan's same-as-OpenGL scenes, graphics' state suite, scene3d's pixels on every backend, the recorder's log |
| C1 | `canvas` split out of `graphics`, which hands its names on | a canvas-only program building without `gpu_gl` | done: `pub use canvas::*` hands every name on (`tests/canvas_handed_on.loft`, `canvas_by_glob.loft`); drawing and text2d depend on canvas alone |
| C2 | A window on any backend (@PLN222 steps 17–23) | — | routed: @PLN222 step 22 |

The predictions, measured: the pipeline key is an integer known when a material and a mesh are
made (`on_gpu.loft` `key_of`); no test changed its expected pixels; `graphics.loft` went from
3179 lines to 1166, of which 1817 moved to `canvas` (the GPU half alone 1362 → 1166).  The
fourth, each consumer's port removing more than it adds, waits for B5.

## Why decals want a step of their own

A decal as its own blended draw needs one texture, so the two textures a 0.14 draw takes do
not stop it; what does is that it lies exactly on its surface and fights it for depth.
`gpu`'s state has shape, depth mode, blend, cull and target, and no bias.  Until B6 a decal's
vertex stage moves it towards the eye by hand, tuned per game.  A bias is set differently by
each backend, so it belongs in `gpu`.  One draw that samples three textures or more (base,
light map, decal) waits for B1's material.

## The probes

[`probes/`](probes/) — stand-in types that print what they release, run on the interpreter
and `--native`.  Each file's header says what holds.

| Probe | What it settles |
|---|---|
| `pass_is_a_value.loft` | A pass holding its window ends where its value ends, in a block and in a helper |
| `pass_misuse_is_seen.loft` | An early `return` ends a pass; `present` inside a pass and a nested pass are detectable |
| `pass_ends_by_drop.loft`, `pass_ends_by_call.loft`, `pass_ends_by_closure.loft` | **A pass ends by its drop hook** (owner, 2026-12-09).  An explicit `end()` leaves the pass open where it is forgotten or an early `return` skips it; a closure ends it as surely but makes every caller draw inside a lambda.  The drop's one hazard, a pass bound at function level outliving a later `present`, is refused and recorded, never silent |
| `materials_share_textures.loft` | Materials share a shader and textures; each texture released once |
| `const_is_deep.loft` | A draw's receiver cannot be `const`: the receiver is what a draw changes |
| `reference_field_drops_once.loft` | loft#2597, the fix the materials stand on |
| `window_moved_into_a_record.loft` | **Why a mesh does not remember its window**: a moved window leaves the mesh naming the old record |
| `holder_outlives_its_window.loft` | A holder returned past its owner keeps its window open (loft#2859) |
| `census.sh <src dir>…` | Call sites by kind in a user's source: what each frame pays in state and target switches |

`window_moved_into_a_record` still fails, and decides where references are allowed: a
short-lived pass to its window, and a material to records that never change.

## Timing backlog

T1–T7 (the issue's list) moved to @PLN222: they need a real GPU's OpenGL and a shipped build,
and none can change this plan's design any more, which is built.

## Cross-arc dependencies

- loft: the three reference fixes in a release; `loft#2598` and `loft#2599` merged, so the
  library CI's compatibility step means something.
- @PLN222 steps 17–23 are this plan's C2.

## Documentation

- `graphics/README.md` § Surface rewritten, § Moving from 0.15 — loft-libs-graphics `287ebbe`.
- `canvas/README.md` (new), `gpu/README.md` (bias), `scene3d/README.md` (decals), the
  `stage`, `gpu_paint`, `drawing` and `text2d` READMEs — `287ebbe`.
- `LIBRARIES.md` through `make libcatalogue` — regenerated 2026-12-09 from the merged `main`
  (its unreleased tier); `canvas` gets its own entry once it is in the registry.

## See also

- [222-graphics-on-gpu](../222-graphics-on-gpu/README.md) — what 0.14 is built on.
- [LIBRARY_DEPENDENCIES.md](../../LIBRARY_DEPENDENCIES.md) — how A1 was released.
