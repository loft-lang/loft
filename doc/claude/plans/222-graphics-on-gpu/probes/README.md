# Probes of plan 222 (graphics draws through gpu)

Throwaway programs that measured the plan's premises; each becomes a test fixture when its
step is built (loft-lang/plans#222).  Run one from its directory under a display:

```
loft install
MESA_VK_WSI_DEBUG=sw xvfb-run -a loft --interpret src/main.loft
```

| Probe | Asks | Measured on loft main d268b48cc, graphics 0.13.3, gpu 0.3.1 |
|---|---|---|
| `uniforms_and_state` | Do loose named uniforms and window render state lower onto a block and pipelines? | OpenGL: 0 of 3,072 pixels differ from graphics. Vulkan: 31, all on colour edges |
| `instanced_locations` | Does crawler's instanced hex shader (per-copy inputs at locations 5, 6, 7) draw through gpu once the rewrite renumbers them? | OpenGL: 0 of 6,144 pixels differ. Vulkan: 592 differ by 1 in one channel (rounding), 55 by more, all on edges |
| `scissored_clear` | Can a quad stand in for a clear while a scissor is on? | No. OpenGL's clear resets the depth inside the scissor; a quad cannot, with any of gpu's three depth states (1,536 of 3,072 pixels differ each time) |
| `uniform_cost` | What does a draw cost when its uniforms changed? Microseconds for 1,000 draws, native | graphics 3,000. gpu_gl (llvmpipe) 41,000 with a block per draw, 900 with one shared. gpu_vulkan on lavapipe 6,400 / 600; on the GPU (RADV) 320 / 190 |

Run `uniform_cost` with `VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json` or `radeon_icd.json`
to pick the Vulkan driver.  Use registry dependencies only: a `path =` dependency on a package that
is also installed loaded both copies here, and the timing was of the wrong one.

The SPIR-V constants in each file are written by `gpu_vulkan/spirv.py`.

## Timings (`timings/`)

The figures of T1 and T3 from @PLN223's list, each a `new` package on the shipped versions
(graphics 0.16.1, stage 0.23.0, gpu 0.6.0, gpu_gl 0.3.9, gpu_metal 0.2.5) and an `old` one on
graphics 0.13.3 (stage 0.20.0 for T3).  Run on the build that ships, under a fresh `LOFT_HOME`
given as an ABSOLUTE path (a relative one leaves the libraries' C headers unfound), with
`scripts/mac_windows_aside.c` loaded on a Mac:

```
LOFT_HOME=/abs/home loft install
LOFT_HOME=/abs/home DYLD_INSERT_LIBRARIES=/abs/aside.dylib loft --ship src/main.loft
```

Measured on loft main 87befa6006, an Apple M3 Max (macOS 26.7.3): Apple's OpenGL 4.1 driver and
Metal, a real GPU's drivers.  Three runs each; the range is given.

| | Asks | Answer |
|---|---|---|
| T1 | One draw with a 5-field uniform block, 10,000 a frame | ns a draw: `gpu_gl` with the block written per draw 1,200–1,440, one block for all 300–350; `gpu_metal` 750–800 and 60–660 (two modes between runs); graphics 0.16 per draw 2,080–2,410 on OpenGL, 640–670 on Metal; graphics 0.13's named uniforms on its own OpenGL C 2,040–2,150.  A block per draw on a real driver is cheaper than the named uniforms it replaced, so `gpu_gl` keeps its one way of uploading a block.  Of graphics 0.16's cost on OpenGL, 550–700 ns is binding the pipeline and the mesh again on every draw (`gpu, block + rebind per draw`: 1,810–1,900), which Metal does not charge |
| T3 | A whole `stage` frame: 1,000 instances, 4 scissored views, the light pass, 50 nodes and every camera moved a frame | 13 draw calls a frame.  stage 0.23: 580–860 µs a frame, of which moving and composing 63–69, the clear and `gl_render` 131–147, `present` the rest; stage 0.20 on graphics 0.13: 640–840, of which 126–132, 132–154.  The 13 blocks a frame cost ~15 µs, so a material's block stays uploaded per draw.  On a Metal window `gl_stage` answers null: stage's shaders carry no `msl` source (a plain `open_window` opens on OpenGL here, so stage draws by default) |
