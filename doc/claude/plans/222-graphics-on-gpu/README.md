<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 222 — graphics draws through gpu

Tracker: [@PLN222](https://github.com/loft-lang/plans/issues/222).  The issue holds the design,
the 23 steps with their code references, and one comment per result; this file is the map.

## Status

**Steps 1–16 SHIPPED 2026-11-20** as `graphics` 0.14.0, `stage` 0.21.0, `gpu` 0.4.1 and
`gpu_gl` 0.3.2.  Steps 6c, 6d, 6f, 18–21 and 23 are built in loft-libs-graphics#120
(`graphics` 0.14.1, `stage` 0.21.1, `gpu` 0.4.2, `gpu_gl` 0.3.3, `gpu_vulkan` and `gpu_metal`
0.2.2).  Step 22 (the browser, which @PLN223 routed here as its C2) and a Metal source for
graphics' one shader of its own (the wipe: a clear inside a scissor) are built in
loft-libs-graphics#142 (`graphics` 0.16.1, `gpu_gl` 0.3.9).  The timings T1 and T3, the two that
could change the design, are measured on a Mac's real GPU and change nothing
([probes/README.md § Timings](probes/README.md#timings-timings)).  **Open: T2 and T4–T7.**
Step 17 moved to [@PLN223](../223-drawing-api/README.md) B2, done there.

## Goal

`graphics` keeps no OpenGL and no C of its own: its window is a `gpu` device, so what
`graphics` draws runs on every backend `gpu` has.  `gpu` stays lean — it holds only what two
backends implement differently — and `graphics` carries everything that does not depend on
the hardware.

## Effort + design

- **Effort:** L
- **Design:** ✓ (the issue's body)

## Sub-arcs

| Steps | What | State |
|---|---|---|
| 1–3 | Probes: a shader's loose uniforms into one block; window switches as pipeline state; cost per draw | done; the cost on a real GPU's OpenGL is unmeasured (T1 below) |
| 4–6 (A) | `gpu` 0.4.0: `DEPTH_WRITE`, which a clear inside a scissor needs | shipped |
| 6b | A checked build of `gpu_gl` (`GPU_GL_CHECKED`): KHR_debug, an error read per call, a handle register, freed pipelines poisoned | shipped, `gpu_gl` 0.3.1 |
| 6c | An AddressSanitizer leg: `asan/` (a compiler wrapper, a runner, a self-test that must see a use after free) and `.github/workflows/sanitize.yml` | built, #120; runs green on GitHub (#142's run) |
| 6d | The handle register as `gpu/c/gpu_register.h`; `GPU_VULKAN_CHECKED`, and a Metal twin | built, #120; the Metal twin runs on a Mac since #142 (`gpu_metal/tests/host.loft` under `GPU_METAL_CHECKED`) |
| 6e | A device keeps its backend, and so does what it makes | shipped, `gpu` 0.4.1 |
| 6f | 300 windows opened in a row fail some runs under load: an X server starts over when its last client leaves and drops the connection that arrives meanwhile; the retry missed EPIPE and a clean end of file | fixed in gpu_gl and gpu_vulkan, #120: 4 of 8 passing became 8 of 8 |
| 7–12 (B) | `shader_rewrite.loft`, `on_gpu.loft`: uniforms by name onto a block, kept state onto pipelines, a frame as passes | shipped |
| 13–16 | The GPU half of `graphics.loft` over `gpu`; `graphics_gl.c` deleted; `stage` ported; `gpu_gl` owns its window code | shipped |
| 17 | `Painter` and `Sprites` on `gpu_paint` | moved to @PLN223 B2: the painter's shader and quad are public, so the swap removes little while state lives on the window |
| 18 | graphics on `gpu_record` with no display: `open_window_on(table, …)`, every shader carrying a source for the recorder, `tests/recorded.loft` | built, #120 |
| 19, 20 | `open_window_native`, `shader_of(vertex, fragment, sources)`, `GPU_HOST`; `gpu_vulkan/spirv.py` writing a graphics shader's SPIR-V through the library's own rewrite | built, #120: graphics' tests on Vulkan 157 of 157, the same pixels |
| 21 | `stage` on Vulkan | built, #120: 166 of 166 under the validation layer.  `text2d` draws on a canvas and has no shader |
| 22 | The browser | built, #142.  A page's `gpu_gl` table claimed version 2, which refuses a depth write without a test, so graphics' clear (a quad that writes depth) was refused, silently; the page now has `depthFunc` and claims `GPU_BACKEND_WRITES_DEPTH`, and a refused clear leaves a line in `refused`.  `graphics/browser/check.loft` passes all of its checks in headless Chrome, and `.github/workflows/browser.yml` runs it.  A page still has no `polygonOffset`, so a depth bias stays refused there |
| 23 | The repository README as the stack map, its table written from the manifests (`./packages.py`) | built, #120 |
| T1–T7 | Timings, from @PLN223 (the list is in [its issue](https://github.com/loft-lang/plans/issues/223)): a draw with a uniform block on each backend, finding the pipeline, a whole `stage` frame, the consumers' frames, alternating materials, a cold native build, opening a window | T1 and T3 measured on an M3 Max (Apple's OpenGL and Metal): a block per draw on a real driver costs less than 0.13's named uniforms, and stage's 13 blocks a frame are ~15 µs of a 0.6 ms frame, so neither changes the design ([probes/README.md § Timings](probes/README.md#timings-timings)).  **T2 and T4–T7 open** |

## Rulings the build rests on

- `gpu` stays lean; a gap `graphics` exposes in it is filled in `gpu`, and that is the point of
  drawing `graphics` through it.
- No C is added to `graphics`.
- A `const` that is wrong is removed; no state is hidden to keep one.  So in 0.14 a draw names
  its window, and a parameter that draws or sets a uniform is not `const`.
- A check that costs at run time is a separate build (`#ifdef`), run in tests.

## What it found outside the libraries

| Finding | Where |
|---|---|
| A library's cached artifact carries the `__C_LIBS` of the program that built it first: a path dependency beside an installed copy loads both | loft#2595 |
| A `reference<T>` into a record a function answered writes elsewhere | loft#2596, fixed |
| A record with a `reference<T>` field runs T's `OpDrop` | loft#2597, fixed |
| `loft compat check` passes with an empty install cache; it holds a layout break against the API floor | loft#2599, loft#2598, fixed |
| A wasm build of a library's C is not given `loft_width.h` | loft#2601, fixed |

## What other backends ask of a shader

Found by running graphics' tests on Vulkan; `graphics/README.md` § Other backends states them.

- A shader's inputs are numbered in the order of the locations it wrote, so per-copy inputs
  are declared in the order of their offsets.
- A mesh gives every input its shader reads: OpenGL reads a missing one as zero, Vulkan
  refuses the pipeline.  Whether `gpu` should refuse it on OpenGL too is open.
- A SPIR-V source is for one PAIR of stages: the block is laid out from both stages' uniforms.

## Documentation

- `graphics/README.md` § Moving from 0.13 (in loft-libs-graphics) — every call that changes.
- [LIBRARY_DEPENDENCIES.md](../../LIBRARY_DEPENDENCIES.md) — the release chain a change to
  `gpu`'s records needs, written from `gpu` 0.4.1.
- `gpu_host`'s README (which backend answers where, a page included) and `graphics`' § Native
  code and targets (the browser check and its workflow) — done in loft-libs-graphics#142.

## See also

- The probes of steps 1–3: [`probes/`](probes/README.md) — four packages run against
  loft-libs-graphics by path (`--lib <its checkout>`), each with what it settled.
- The consumers' ports: jjstwerff/crawler#22, jjstwerff/dryopea#4.
