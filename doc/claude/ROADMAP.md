<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Roadmap

The open plans, grouped by value category.  A plan's own issue in
[`loft-lang/plans`](https://github.com/loft-lang/plans/issues) is canonical — its phases, its
status and its dependencies live there — so this page holds only what the tracker does not:
which KIND of value each plan buys, in the order to pick from.  The methodology (categories,
no time projections, features need plans) lives in
[`plans/README.md` § Roadmap workflow](plans/README.md#roadmap-workflow).  What the roadmap
looked like before, and the narratives of past cycles, are in
[ROADMAP-history.md](ROADMAP-history.md).

| Legend | Meaning |
|---|---|
| **S / R / G / F / U / C / Q / N** | Value category (silent-failure / regression / goal / foundation / UX / clean / quality / niche).  Pick from the highest tier with open work. |
| **status** | The plan issue's `status:*` label: `active` (being worked), `next` (the next to start), `future` (designed or sketched, not scheduled), `parked` (stopped, with a reason in the issue). |

| Companion | Purpose |
|---|---|
| [`RELEASE.md`](RELEASE.md) | What must be true before tagging, and the per-cycle gate |
| [`STABILITY_ROADMAP.md`](STABILITY_ROADMAP.md) | The stability contract's open work and its floors |
| [`PLANNING.md`](PLANNING.md) | The priority-ordered backlog of work items that are not plans |
| `make work` | The open ISSUES that are pick-up work (bugs and small items; ISSUE_TRACKING.md) |

**Project goal:** browser games anyone can play via a shared link.  Native OpenGL is supported
for desktop enthusiasts; server/multiplayer comes after the single-player browser experience
works.

## The order of the large arcs

The project's stages are taken in an order, each standing on ground the one before settled (the
owner's sequence): **the C backend is the one compiled target; the language stable before
loft-in-loft** ([@PLN91](https://github.com/loft-lang/plans/issues/91)).  Each stage
hands the next a settled thing rather than one to finish: the speed corpus @PLN157 and @PLN210
built on the writers is harmonised into the front by [@PLN211](plans/211-rule-phases/README.md) (finished)
— every optimisation decided once, in the IR phase — so the C backend inherits it instead of
re-implementing it, and the loft-written compiler ports it once instead of once per writer.  A
plan that would carry unsettled work across a stage boundary — a rule built in one writer
only, a language shape still in flux under the self-hosted parser — is reordered or finished
first.  The self-hosted compiler is also the deepest check on what crosses: a second
implementation compared byte for byte with the Rust one at every level (@PLN91 § The path), so
whatever is decided at the front is verified twice, and the intrinsic problems a single
implementation hides surface as disagreements.

**One compiled backend: C.**  The C99 backend (`src/c/`, [C_BACKEND.md](C_BACKEND.md)) is the
compiled target: every performance bar is measured on its lanes ([PERFORMANCE.md](PERFORMANCE.md)
§ the lanes), an optimisation is decided once, in the IR phase
([@PLN211](plans/211-rule-phases/README.md), finished), or in the C writer, and a library an
interpreted program uses runs as its C unit, which each release ships
([@PLN206](https://github.com/loft-lang/plans/issues/206)).  A backend stays only while it answers
every program as the others do (`@C170`); the rustc writer did not, and is gone with every rewrite
only it applied ([@PLN225](plans/225-retire-rustc-writer/README.md), finished).
No backend keeps state in thread-locals: every function takes its context — the C runtime's
store context, the interpreter's `Stores` — and a `par` worker is handed its
own ([@PLN226](plans/226-loft-without-thread-locals.md), finished;
[THREADING.md § Each thread's own state](THREADING.md#each-threads-own-state)).  The reasons are measured in
[plans/203-c99-default-backend.md](plans/203-c99-default-backend.md) § The position; the order
as it read before is in
[ROADMAP-history.md § The rustc backend](ROADMAP-history.md#the-rustc-backend--the-order-as-it-read-until-2026-11-21).

**Games and the Tanmatsu: 2D first, 3D grown from it.**  The 3D stack exists, but using it to the
fullest needs a large body of consistent art: world models (buildings, trees, hills, roads,
bridges), characters and props.  The 2D work on the Tanmatsu gives results sooner, so it comes
first:
- the whole device from loft, multiplayer over Wi-Fi included ([@PLN213](https://github.com/loft-lang/plans/issues/213));
- its practice game, a 2.5D dogfighter ([@PLN214](https://github.com/loft-lang/plans/issues/214));
- glb import ([@PLN215](https://github.com/loft-lang/plans/issues/215));
- 60 fps: the landscape drawn when it changes, the actors every frame, in a C engine under
  `stage` ([@PLN218](https://github.com/loft-lang/plans/issues/218));
- the libraries' shared C rewritten in loft, the hardware calls and the engine kept C ([@PLN216](https://github.com/loft-lang/plans/issues/216)).

The Tanmatsu work leads the next game-engine work, and the 3D world grows out of it twice.  The
art: the dogfighter's sprites are rendered from a 3D model, so every model made for a 2D game is
also 3D content.  The world: the device's limited editor, a hex world editor in the frame tier
([@PLN209](https://github.com/loft-lang/plans/issues/209) F12), writes the worlds the 3D games
load, so it lays the base for the 3D hex world.  The order to start in:
1. @PLN213 T0.4: an app's start-up never erases the launcher's settings.  This is a defect in the
   released loft.
2. @PLN214 G0: the drawing budget on the device, measured before anything is built on it.
3. @PLN213 T0–T2: the BSP update, the build-time refusal, and the components a library names.

The language features @PLN216 finds come after loft-in-loft; its rewrites do not wait for them.

## Re-measuring this page

The plan list below is a copy of the tracker's open plans, so it is only as current as its
last check.  Re-measure it before relying on a row:

```sh
gh issue list -R loft-lang/plans --state open --limit 100 \
  --json number,title,labels -q '.[] | "\(.number)\t\([.labels[].name|select(startswith("status:"))]|join(","))\t\(.title)"'
```

A plan in that list and not below is a row to add; a row below that the list no longer carries
has closed and goes (its record stays in the issue).

## Scope during a cycle — the warm feature freeze

loft is stabilising toward a release that can be trusted, so a cycle's work is:

- **Making libraries work on loft** — the library system and what the libraries need from
  the language ([`lib_plans/README.md`](lib_plans/README.md)).
- **Optimisations** — libraries depend on performance, so speed and footprint work stays in
  scope.
- **Fixing existing language features** — stabilisation, bug fixes, and closing the
  deviations `doc/claude/formal/` lists (a rule that says a construct must work makes its
  absence a defect, not a feature).
- **New language features resume only once all language features are trusted to work.**

The per-cycle ship gate and the monthly branch model are
[`RELEASE.md § Release cadence`](RELEASE.md#release-cadence).  Demo applications (Brick Buster,
the moros editor) ship on their own cadence and gate no language work
([`RELEASE.md` § Explicitly out of scope here](RELEASE.md#explicitly-out-of-scope-here)); a
language bug a demo surfaces is fixed under its own category here.

## Open plans by value category

**S — Silent failure / data-loss prevention** and **R — Regression / release-blocker**: no
open plan.  Silent-wrong defects are issues, not plans: `gh issue list --label silent-wrong`.

### G — Goal-enabling

| Plan | status | What it is |
|---|---|---|
| [@PLN64](https://github.com/loft-lang/plans/issues/64) | future | Game client library |
| [@PLN65](https://github.com/loft-lang/plans/issues/65) | future | Scriptable scenes |
| [@PLN62](https://github.com/loft-lang/plans/issues/62) | future | Web IDE |
| [@PLN147](https://github.com/loft-lang/plans/issues/147) | future | The in-browser content editor — one store, edited and played by the same code |
| [@PLN168](https://github.com/loft-lang/plans/issues/168) | future | `hex_block` — the shared world query (blocked, raycast, floor height, movement resolution) |
| [@PLN169](https://github.com/loft-lang/plans/issues/169) | future | `camera` — the orbit / follow / overview camera, picker and view-cone occlusion, extracted from moros |
| [@PLN170](https://github.com/loft-lang/plans/issues/170) | future | 3D audio — spatialisation and occlusion over `audio_bus` |
| [@PLN230](https://github.com/loft-lang/plans/issues/230) | future | Zero-trust paged stores — pages encrypted and authenticated, read as cheaply as a mapped file |
| [@PLN75](https://github.com/loft-lang/plans/issues/75) | future | Physics — 2-body |
| [@PLN76](https://github.com/loft-lang/plans/issues/76) | future | Particle system |
| [@PLN56](https://github.com/loft-lang/plans/issues/56) | future | Rigged characters |
| [@PLN49](https://github.com/loft-lang/plans/issues/49) | future | dryopea — sci-fi free-build / tower-defence game |
| [@PLN209](https://github.com/loft-lang/plans/issues/209) | next | Platform-agnostic game libraries — one game source on the Tanmatsu, the web and the desktop; every game with a small-format version; a GPU layer that names no stack, with GL, Metal, Vulkan and console backends beneath it ([plan](plans/209-platform-agnostic-games/README.md), [GPU steps](plans/209-platform-agnostic-games/GPU_LAYER.md)) |
| [@PLN217](https://github.com/loft-lang/plans/issues/217) | active | One source, two widths — a 32-bit build computes in 64 bits only where the source asks; the runtime compiled at the build's width, the counters with it, and the wide ledger holding it ([plan](plans/217-one-source-two-widths.md)) |
| [@PLN218](https://github.com/loft-lang/plans/issues/218) | next | A Tanmatsu engine for `stage` — the landscape drawn when it changes, the actors every frame, one scene model for 2D and 3D; the engine in C, the game in loft; 60 fps |
| [@PLN213](https://github.com/loft-lang/plans/issues/213) | future | The whole Tanmatsu from loft — the board, the radios, add-ons, and multiplayer games over Wi-Fi through an outside server |
| [@PLN214](https://github.com/loft-lang/plans/issues/214) | future | A 2.5D arcade dogfighter with PvP over the network — Tanmatsu, desktop and browser; @PLN213's practice game, cheap fixed drawing so it measures the network and the game |
| [@PLN215](https://github.com/loft-lang/plans/issues/215) | future | glb import — read glTF 2.0 binary files into `mesh3d` scenes, tested on known CC0 models; FBX is converted offline, not read |
| [@PLN216](https://github.com/loft-lang/plans/issues/216) | future | The libraries' shared C rewritten in loft — only hardware calls (screen, audio device, keys, BSP) and the engine that models the hardware (memory placement, rotation, scaling, composition; @PLN218) stay C |
| [@PLN51](https://github.com/loft-lang/plans/issues/51) | future | Bumper-airplanes — the next audience demo |
| [@PLN111](https://github.com/loft-lang/plans/issues/111) | parked | `graphics` — browser (`--html`) port |
| [@PLN73](https://github.com/loft-lang/plans/issues/73) | parked | Universal editor |
| [@PLN34](https://github.com/loft-lang/plans/issues/34) | parked | Native debugging — GDB / LLDB integration for `--native` builds |

### F — Foundation

| Plan | status | What it is |
|---|---|---|
| [@PLN184](https://github.com/loft-lang/plans/issues/184) | future | loft fully functional on Windows — every routine, test and script, each count under a ratchet and proven by a Windows CI leg ([CODE.md § File access](CODE.md#file-access)) |
| [@PLN148](https://github.com/loft-lang/plans/issues/148) | next | Better PHP end to end — a web client, an HTTPS server that renews its own certificate, and the libraries between them ([WEB_STACK.md](WEB_STACK.md)) |
| [@PLN43](https://github.com/loft-lang/plans/issues/43) | parked | loft store durability — three-tier opt-in mmap durability |
| [@PLN199](https://github.com/loft-lang/plans/issues/199) | parked | A `use`d library compiles whole — only a generic keeps a loft function interpreted; a published library arrives compiled, as C (`LOFT_TRACE_NATIVE_GATE=1` shows what is left; [plan](plans/199-library-compiles-whole.md)) |

### U — Ease of use

| Plan | status | What it is |
|---|---|---|
| [@PLN192](https://github.com/loft-lang/plans/issues/192) | future | Regex captures, find-all and replace — a `Match` whose texts the compiler can keep a view of the subject ([plan](plans/192-regex-captures-as-spans.md)) |
| [@PLN171](https://github.com/loft-lang/plans/issues/171) | future | LSP / DAP follow-ups |
| [@PLN66](https://github.com/loft-lang/plans/issues/66) | future | Viewer ↔ LSP bridge |
| [@PLN70](https://github.com/loft-lang/plans/issues/70) | future | Viewer generalisation |
| [@PLN50](https://github.com/loft-lang/plans/issues/50) | future | eagleviewer — branch-aware code and docs review viewer |

### C — Clean features

| Plan | status | What it is |
|---|---|---|
| [@PLN177](https://github.com/loft-lang/plans/issues/177) | future | Growable call stack: recursion depth stops being a runtime halt |
| [@PLN15](https://github.com/loft-lang/plans/issues/15) | future | Serialisable cross-branch record references (same-store, generation-tagged) |
| [@PLN113](https://github.com/loft-lang/plans/issues/113) | parked | Contract-keyed semantics: carry both behaviours of a changed surface, keyed on the declared contract |

### Q — Internal quality

| Plan | status | What it is |
|---|---|---|
| [@PLN210](https://github.com/loft-lang/plans/issues/210) | active | The worst C ship routines to 2× their Rust twin — each hand-priced form kept as the target, then the mechanisms in yield order ([plan](plans/210-c-worst-to-2x/README.md)) |
| [@PLN185](https://github.com/loft-lang/plans/issues/185) | next | A slow routine is an ordinary bug — the measurement, the 3× bar and the classes before issue-driven performance work |
| [@PLN158](https://github.com/loft-lang/plans/issues/158) | future | Release performance pass — every routine against an industry reference twin ([PERF_PORTAL.md](PERF_PORTAL.md)) |
| [@PLN179](https://github.com/loft-lang/plans/issues/179) | future | Scripts in loft — the repo's Python/bash tooling ported, each port proven against its original |
| [@PLN191](https://github.com/loft-lang/plans/issues/191) | active | The loft crate split into a DAG of crates — an edit rebuilds its own layer, a clean release build compiles the layers in parallel (P0 measures incremental release first) |
| [@PLN242](https://github.com/loft-lang/plans/issues/242) | active | Settled compiler and runtime layers as Loft libraries — `loft_syntax`, `loft_ir`, `loft_testkit`, `loft_vm`, `loft_bgen`, `loft_opt`, and `loft_cgen` packaged with isolated testbeds and prebuilt hosted C units ([plan](plans/242-compiler-libraries.md)) |
| [@PLN243](https://github.com/loft-lang/plans/issues/243) | future | The C runtime's algorithms and collections rewritten in Loft — after `@PLN91`'s base port finishes, move Waves 1–3 (`~36.4k` lines of parsers, protocol state machines, and `#floor(1)` store collections) and then Wave 4 (`~7.3k` lines of Floor-0 allocator/text/FFI/target-shim logic over safe `lib/bits` + `lib/simd` and `native_ffi`-gated `lib/sys`) from `src/c/loft_*.h` to Loft compiled by `cgen`, leaving BearSSL and the `~2.2k`-line OS/ABI/macro skin in C ([plan](plans/243-c-runtime-in-loft.md)) |
| [@PLN244](https://github.com/loft-lang/plans/issues/244) | next | Steady-state high-water-mark allocation reuse across runtime and libraries (subordinate to language correctness) — score all `229` `cship` routines (`0–100`, `N0`–`N4`, `81.2%` already `>= 80`) across initial warm-up (`W`, `P`) vs steady-state (`S`, `stores/op`, `L`), gate `loft` and `loft-libs-*` PRs against raising allocation ceilings, retire the five OS/store churn mechanisms, and enforce mid-plan, closing, and `M-perf-pass` bar-preservation audits ([plan](plans/244-steady-state-allocation-reuse/README.md)) |
| [@PLN200](https://github.com/loft-lang/plans/issues/200) | next | The interpreter and the code generators as defined parts — `opt` (what every backend asks, the interpreter's optimisations), `interp` (a contract), `lower` (a compiled target's decisions as data) apart from any one writer: the base the C backend stands on ([plan](plans/200-backend-structure.md)) |
| [@PLN203](https://github.com/loft-lang/plans/issues/203) | active | The C99 backend as the only compiled target — the driver, diagnostics parity, the stdlib census, `par` with threads, libraries and hosts without rustc, the wasm and browser targets from C, the perf lane, three platforms, then the flip that makes it the default ([plan](plans/203-c99-default-backend.md)) |
| [@PLN236](plans/236-feature-crossings/README.md) | active | Feature crossings — the recent additions probed against idioms from outside loft, their neighbours and every configuration, each defect fixed before the next pass |
| [@PLN239](https://github.com/loft-lang/plans/issues/239) | parked | Every release placed by the compiler — no count, table of holders, thread local or per-run identity test picks a store's release ([plan](plans/239-runtime-lifetime-removal/README.md)); its rest is planned and built after @PLN254 |
| [@PLN246](plans/246-port-rule-citations/README.md) | next | The loft-in-loft port cites what its code answers to — rule, decision, feature, doc — and names no Rust source file; a Rust citation is a candidate judged live or historical before it is carried |
| [@PLN247](plans/247-formatter/README.md) | active | One format for all loft code — `loft fmt` validated against the hand-written tree until its layout is the better one, statements and expressions broken by rule, then the format check required on CI |
| [@PLN248](plans/248-analyzer/README.md) | active | A loft analyzer — the null answers nothing reads, discarded failures, outside data reaching a place that trusts it and order-dependent effects, listed before a program runs; assertions count as markers; loft's own source held to a count that only shrinks |
| [@PLN249](plans/249-per-file-compile/README.md) | active | One `.loft` file compiles on its own — a header per file (typed declarations in a loft store file, read instead of the source), a C unit that changes only with its source and the headers it reads, and what no file owns written at the link; the development build only; its lil gate waits on @PLN250 |
| [@PLN250](plans/250-every-body-after-every-header/README.md) | active | Every body is read after every header — a program means the same whatever order its items are declared in, across files and a `use` cycle (`@FR-F-Order`); @PLN249's lil gate depends on its header sweep |
| [@PLN251](plans/251-front-end-in-strata/README.md) | future | The front end in strata — declarations before bodies, every body walked after the bodies it calls, no read of a fact that can still change; a call's target read from declarations alone (two definitions that differ only by `?` refused); @PLN250's header sweep is its declarations stratum |
| [@PLN253](plans/253-cycle-member-alone/README.md) | next | Every file builds alone, in any order the tree of files allows — under [the strict rules](plans/253-cycle-member-alone/strict-rules.md): the tree first, a source parsed once, libraries from their headers, no IR kept, no fallback, and no files that `use` each other; @PLN249's open item 4, so the elaborator's files meet the 2-minute bar |
| [@PLN254](plans/254-rust-out/README.md) | next | Rust out of this repository — first the switch (loft in loft decides, the Rust runs beside it), then the cut; it waits for @PLN253, and until then only what measures how ready loft in loft is goes on |
| [@PLN255](plans/255-tools-as-packages.md) | active | Tools as packages — each tool the checks run has its own manifest, README and tests, is built and validated on GitHub, is fetched by what it was built from, and comes with the state that lets an edit build one file |
| [@PLN82](https://github.com/loft-lang/plans/issues/82) | parked | Constant store, phases B and C |

### N — Niche / opportunistic

| Plan | status | What it is |
|---|---|---|
| [@PLN60](https://github.com/loft-lang/plans/issues/60) | future | Asset pipeline |
| [@PLN68](https://github.com/loft-lang/plans/issues/68) | future | File-system watch |
| [@PLN69](https://github.com/loft-lang/plans/issues/69) | future | Caching library |
| [@PLN91](https://github.com/loft-lang/plans/issues/91) | future | Self-hosting epic — loft-in-loft, an ANSI-C backend, small-board portability |
