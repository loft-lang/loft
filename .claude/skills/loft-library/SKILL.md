---
name: loft-library
description: >-
  Write, bridge, verify, and publish a loft library so it behaves IDENTICALLY on all four
  targets — the interpreter, --native, --native-wasm, and --html (browser). Use this skill
  whenever the user is creating, packaging, cross-compiling, or publishing a loft library or
  package; mentions loft.toml, the target matrix, a wasm bridge, `loft new` / `loft install`,
  the registry, the sha256/signature, or making a library "work in the browser" / "work in
  wasm"; or is debugging native-vs-wasm-vs-interpret divergence in a library. Trigger it even
  when the user doesn't say "all four platforms" — any loft library that has to ship beyond the
  interpreter belongs here, because the cross-target parity gate and the wasm-bridge pitfalls
  are exactly where this work silently goes wrong.
---

# loft-library — one source, four targets, identical behavior

**Read [LIBRARY_AUTHORING.md § The library contract](../../../doc/claude/LIBRARY_AUTHORING.md#the-library-contract)
first** — the standing rules for any library work, one line each.  Two of them shape every
change: a library is tested on its **testbed** (its own CI run locally, declared dependencies
only, no consumer in the loop), and every `loft-libs-*` change goes as a branch plus a PR with
auto-merge armed, published only from the merged `main`.

A loft library ships to **four targets**, and the runtime — not the consumer — picks the
variant ([PACKAGES_BUILD.md § Target matrix](../../../doc/claude/PACKAGES_BUILD.md); the `#c`
row is [PACKAGES_C_BINDING.md](../../../doc/claude/PACKAGES_C_BINDING.md)):

| | Interpreter | `--native` | `--native-wasm` | `--html` (browser) |
|---|---|---|---|---|
| Pure loft | ✓ bytecode | ✓ compiled C | ✓ compiled WASM (C, clang) | ✓ compiled WASM (C, clang) |
| `#c` over the package's own `[c] shim` (ANSI C) | ✓ dlopen the built shim | ✓ linked | ✓ linked (WASI) | ✓ linked (`LOFT_BROWSER` + engine `loft_gl` / `loft-wasi.js` or `host_js`) |
| `#c` over a system library (`[c] libs` / `optional-libs`) | ✓ `dlopen` | ✓ linked | **✗ refused at reachable call** | **✗ refused at reachable call** |

**The master invariant: `interpret == native == native-wasm == browser`** — where `native`
means the compiled C backend (`--native`). A library is not
shipped until it produces the *same observable result* on every target it claims. That
invariant is the whole job — everything below serves it.

## Do this first: the Tier gate (it decides how much work you're in for)

Before scaffolding anything, classify the library — this is the single most leverage-saving
step, because the tiers differ sharply in cost:

- **Tier 1 — pure loft.** The matrix is ✓ across all four columns: the compiler emits the
  variant for each target automatically. **There is no shim or bridge to build.** Shipping = write →
  `loft.toml` → cross-mode test → publish. Most libraries are here; keep them here.
  (`#rust"…"` is NOT a library route: it is the standard library's own template, and the
  parser refuses it outside `default/` — @C87.)
- **Tier 2 — a `[c] shim` (`#c`).** A package's native part is written in ANSI C under
  `[c] shim = "c/<file>.c"` and bound with `#c` ([PACKAGES_C_BINDING.md](../../../doc/claude/PACKAGES_C_BINDING.md);
  a package's own Rust `[library] native` / `[native] crate` is refused — @PLN225).
  loft builds the shim with `cc` for the host and with `clang` for both wasm targets, on the
  same WASI libc the program runs on (`doc/loft-wasi.js` in the browser; `LOFT_BROWSER` is
  defined on `--html` for engine `loft_gl` / `host_js` imports). No Rust crate, no rustc.
  A `#c` binding to an external system library (`[c] libs` / `optional-libs`) works on host
  targets and is refused at the call on wasm.
  Only add C when the library needs a CAPABILITY loft lacks (crypto primitives, codecs, GPU/audio/OS APIs) — never
  for speed on a routine loft can express (formal/performance.md `(Perf-Cure)`).

State which tier you're in out loud — it sets expectations and stops you from over-building a
Tier 1 library or under-estimating a Tier 2 one.

**And performance is never the reason to leave Tier 1.** A library is written in readable
loft on purpose — the libraries are the teaching corpus, and a slow routine is an engine
finding, not a licence for a native "fast pass"
([formal/performance.md](../../../doc/claude/formal/performance.md) `(Perf-Cure)`; the
per-release measurement against an industry-language twin is `(Perf-Weight)`, read across every
shipped library with `make perf-portal`; the drawing library's `bench/` is the model). A `#c`
shim is for a real host capability, and a native rewrite for speed is a per-routine edge case with its reason recorded.  So is a faster
spelling IN loft: it comes after the code generation, and reaches the library only as an
API an `advice` names (`(Perf-Teach)`).

## The workflow

1. **Scaffold** — `loft new <name>` (or copy a sibling library's `loft.toml`). See
   [LIBRARY_AUTHORING.md](../../../doc/claude/LIBRARY_AUTHORING.md) for the full author
   narrative (testbed → develop), [LIBRARY_PUBLISH.md](../../../doc/claude/LIBRARY_PUBLISH.md)
   for publish → maintain.
2. **Write the loft surface** — the `.loft` API. For naming/types/format-strings/known-bugs,
   use the **`loft-write` skill** (this skill is about *shipping*, that one is about *writing
   `.loft`*). Keep the public surface clean per
   [LIBRARY_CHECKLIST.md](../../../doc/claude/LIBRARY_CHECKLIST.md) (Goals A–G apply per
   library; the stdlib is just the library every program imports).
3. **Declare the target matrix in `loft.toml`** — there is NO `targets =` field; the real
   knobs are `[build] default-targets` / `[build.target.<name>]` and a `[[test]]` entry's
   `targets` (PACKAGES_BUILD.md § The build phase, § Test phase), plus a `.wasm_exempt` marker for a justified wasm
   opt-out (LIBRARY_CHECKLIST.md). The suite runs on `loft test`, `loft test --native` (`--native-c`,
   mandatory for every library, LIBRARY_AUTHORING.md contract rule 19), plus the library CI's
   WASM cross-build.  The test runner has no wasm mode (it compiles one program, and a suite is
   many): the wasm leg is a program over the library, `loft --native-wasm --lib <dir> p.loft`,
   run as `wasmtime -W exceptions=y .loft/p.wasm`, answering what the interpreter answers. Don't claim a target you haven't passed the parity gate on — a
   claimed-but-broken target is worse than an honestly-omitted one.
4. **(Tier 2 browser host imports, if needed)** — a `[c] shim` built for `--html` sees `LOFT_BROWSER`
   defined and links WASI libc (`doc/loft-wasi.js`) plus engine imports such as `loft_gl`
   ([PACKAGES_C_BINDING.md § The wasm and browser targets](../../../doc/claude/PACKAGES_C_BINDING.md#the-wasm-and-browser-targets--arc-e));
   engine-bundled capabilities (`web`, `server`) have their own host bridges (`references/wasm-bridge.md`).
5. **Run the parity gate** (below) — the definition of done.
6. **Publish** — build per target, sign, submit to the registry. The signing step has a
   foot-gun that breaks *every* install if missed → **read `references/publish.md`.**
   A release that breaks its API raises `api_compatible_with`: consumers' `loft update` then
   holds them at the older release until they opt across the break (PACKAGES.md).

## The parity gate — the definition of "shipped"

Run the library's own tests **on its testbed**
([LIBRARY_AUTHORING.md § The testbed](../../../doc/claude/LIBRARY_AUTHORING.md#the-testbed--a-library-tested-with-minimal-dependencies):
a worktree of the library's `origin/main`, this tree's loft, declared dependencies only,
warnings denied) on **every target it claims**, and confirm the *results match* — not just
that each exits 0.  The change then goes as a branch and a PR with `gh pr merge --auto
--squash` armed; publish only from the merged `main`. Bound any `--native`/wasm run with `LOFT_TIMEOUT` (the build can
hang). The gate, in order of how often each catches a real bug:

1. `--interpret` — the baseline (fastest; the reference result).
2. `--native` (`--native-c`) — compiled C, required of EVERY library (contract rule 19).
   Interp/native divergence is the #1 library bug class.
3. `--native-wasm` — headless wasm (WASI), a program over the library run under
   `wasmtime -W exceptions=y`. Catches VirtFS / no-threading / system-lib assumptions.
4. `--html` — the browser build (`LOFT_BROWSER` + WASI/WebGL/host JS).

A target passes only when its result *equals the interpreter's*. "Native works" or "the suite
is green" does **not** close a wasm/browser divergence — that divergence **is** the bug (it's
the same failure mode the stability red-flags chase: two generators reading one IR, drifting).
Add a leak check where the library allocates (`LOFT_STORES=warn`, `LOFT_NATIVE_LEAK_CHECK`).

## Pitfall index — the things that actually cost hours

Each of these has broken a real library. Skim them before you start, not after you're stuck.

- **The re-sign foot-gun (publish).** Editing the registry `index.json` *without re-signing*
  it breaks **all** `loft install`s — every install fails with "registry index
  signature INVALID" (`src/install.rs` verifies before anything else). Every change to
  `index.json` is re-signed by the maintainer (`registry_maintain.sh --only <pkg>`, which
  signs only what it published); an external author's submission signs nothing.
  → `references/publish.md`.
- **Asyncify for suspending calls (bridge).** A bridge function that yields/awaits (a socket
  read, a frame yield) needs asyncify wiring; `yield_frame()` does nothing in a compiled
  program, so it is no suspend — a dedicated suspend import (e.g. `loft_web.ws_yield`) is. → bridge ref.
- **Boundary-marshalling drift (bridge).** The value marshalling across the wasm boundary
  is where silent corruption hides; validate it with a round-trip *value* check, not "it
  didn't crash."
- **Index staleness (publish).** `loft install` reads `index.json` via the raw-GitHub CDN
  and keeps a local ~1h-TTL cache of its own (`~/.loft/registry/`). A just-published version may not resolve as `@latest` immediately — verify with
  `loft install --refresh <lib>@<version>`, and don't conclude "publish failed" from a stale edge.
- **A loft change moved your layout, and you floored on a release that does not have it.**  When
  loft's own rules move a library's layout or format (no edit in the library — @C138's alignment
  re-pinned `assets`), the fixing release floors `loft` on the DAILY build that carries the
  change (`loft = ">=2026.10.20261006"`), not on the last release: older lofts must keep
  resolving to the previous version, whose layout matches them.  Procedure:
  [LIBRARY_AUTHORING.md § 3](../../../doc/claude/LIBRARY_AUTHORING.md), *When loft moves the
  layout under an unchanged library*.
- **Claiming wasm/browser for a `[c] libs` system-library binding.** Wasm cannot `dlopen` a
  system shared library — any reachable call is refused at compile time. Either provide a
  `[c] shim` wasm implementation (plus `host_js` where page APIs are needed) or drop the
  `--native-wasm` / `--html` claim.

## References (read on demand — don't inline them)

- `references/wasm-bridge.md` — the Tier-2 `[wasm.bridge]` recipe: the shim's `LOFT_BROWSER`
  arm, `host.js`, the headless Node run, asyncify, the marshalling traps. Read it the
  moment a library needs the browser target.
- `references/publish.md` — the registry publish runbook: `loft.toml` targets, per-target
  build, Ed25519 sign + **re-sign**, sha256/size, the CDN gotcha. Read it before any registry
  submission.
- Canonical depth lives in the repo docs — this skill is the *procedure + the gate + the
  traps*; point into [PACKAGES.md](../../../doc/claude/PACKAGES.md),
  [WASM.md](../../../doc/claude/WASM.md), [HTML_EXPORT.md](../../../doc/claude/HTML_EXPORT.md),
  [PKG_REGISTRY.md](../../../doc/claude/PKG_REGISTRY.md),
  [REGISTRY_SUBMIT.md](../../../doc/claude/REGISTRY_SUBMIT.md) for the full reference rather
  than duplicating them.
