<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Library authoring

End-to-end guide for publishing a loft library to the package
registry.  Walks through scaffolding a fresh library →
developing the API → packaging + publishing → maintaining
(yanking when a vulnerability surfaces).

This consolidates the author-facing surface that lives across
[`PACKAGES.md`](PACKAGES.md), [`PKG_REGISTRY.md`](PKG_REGISTRY.md),
and the `lib_plans/12-library-extraction/` topical files into
a single narrative.  The CLI commands referenced here all live
in the loft binary — no extra tooling install needed.

**Touching a library?  Read the contract below first**; the numbered sections are the how.  The dated measurements behind the rules are in [LIBRARY_AUTHORING-history.md](LIBRARY_AUTHORING-history.md).

---

## The library contract

The standing rules for every loft library, one line each.  Each names the place that owns
the detail, and that place wins if the two ever differ — fix this line, not the rule.

**Who and where**

1. **The loft stream builds and fixes libraries.**  A consumer reports a gap and never edits
   the library; consumer applications stay read-only to this stream.
   [§ Who a library belongs to](#who-a-library-belongs-to--the-standing-rule)
2. **One library, several consumers.**  Adding is free and breaking is not; whoever gets there
   first is the author; a consumer's private copy is the failure to fix.  (same section)
3. **Develop and test on the testbed** — a worktree of the library's `origin/main` outside
   the loft tree, this tree's loft, the declared dependencies only, both backends with warnings
   denied.  A consumer's gap becomes a test in the library.
   [§ The testbed](#the-testbed--a-library-tested-with-minimal-dependencies)
4. **The source lives in its `loft-libs-<chunk>` repo only.**  Never fix a library in the loft
   tree or its fixture; a file only the fixture has is a fork.
   [§ 2b](#2b-never-leave-a-capability-in-the-fixture-only),
   [§ 5e](LIBRARY_PUBLISH.md#5e-fix-a-library-bug--the-clean-dev-checkout-flow)
5. **Read a library's API from the catalogue**, never from a clone or an installed copy:
   `make libcatalogue`, then `doc/claude/LIBRARIES.md` (@PLN112).  The catalogue is a local,
   git-ignored build — a view of `published` plus each library's `origin/main`, breakage-flagged,
   rebuilt on demand so it cannot go stale — while a clone or `~/.loft/registry/<pkg>-<ver>/` can
   silently lag `origin/main`.  For the machine- and context-specific sources run the overlay:
   `scripts/lib-overlay.py <name>` (local checkout + this project's pin) or
   `scripts/proposal-review.py <name> <ref>` (a proposed candidate).  No copy is auto-deleted;
   each is a legitimate source.
   A consumer project reads the stubs of the version it locked (loft-write skill).
6. **Own your dependencies** — an external library is fine unless the stack already owns
   the capability.  [BUS_FACTOR.md](BUS_FACTOR.md)

**The source and its API**

7. **Written in loft, readable first.**  A slow routine is cured in the engine or in its own
   loft algorithm; a native rewrite is a per-routine exception with its reason beside it.
   A native part — a `[c] shim`, bound by `#c` — bridges a capability loft lacks, never speed;
   `#rust` is the standard library's own template and is refused in a library (@C87).  And a rewrite IN
   LOFT for speed is the last resort after the code generation, allowed only when an
   `advice` can name the faster API to a user.
   [formal/performance.md](formal/performance.md) `(Perf-Cure)`, `(Perf-Teach)`
8. **Every public routine pulls its weight**: measured per release against a same-hash
   reference twin in an industry language, within 3× per routine and 2× at the median.
   [formal/performance.md](formal/performance.md) `(Perf-Weight)`,
   [LIBRARY_CHECKLIST.md § Goal G](LIBRARY_CHECKLIST.md)
9. **A public function needs a production caller**, or is labelled "built for consumers,
   none yet".  [§ 2e](#2e-a-surface-proven-only-by-its-own-tests-is-a-surface-nobody-has-agreed-to)
10. **Written so it can be placed** — a `pub fn` is not itself a native; answer a value, not a
    cursor; closures do not cross; a returned view cannot be placed.
    [PLACEMENT.md](PLACEMENT.md)
11. **The exported API is the rewrite boundary**: rewrites are free inside a library, and
    anything that escapes keeps its promised representation.
    [formal/rewrites.md](formal/rewrites.md) `(R-Escape)`
12. **Declare the sandbox side** (trusted engine or admissible loft) while writing the API.
    [§ 2d](#2d-declare-which-side-of-the-sandbox-boundary-the-library-is-on)
13. **A clean surface** — no duplicates or confusable names, no footguns or hidden setup
    ([API_SURFACE.md](API_SURFACE.md) S1–S8); public names live under the library's module,
    so the stdlib can grow beside them, and a free function a same-named method would
    silently shadow is refused (DESIGN_DECISIONS.md @C95, @C97, @C101; `warning[shadowed-by-method]`);
    a parameter or field that is never written is `const` (loft-write skill).  The one way a
    library puts a bare name into a consumer's file is a **builder** it lists under
    `[triggers] builders` — a few free `pub fn`s worth a bare call (`set(words)`), never the
    whole surface; the consumer's own definition wins and `<pkg>::name` always resolves
    ([PACKAGES.md § Manifest](PACKAGES.md#manifest-lofttoml)).
14. **Only a browser-declared library knows JavaScript**; a platform-blind one carries bytes,
    and a blocking-looking primitive yields.  [BROWSER_INTEROP.md](BROWSER_INTEROP.md)

**Compatibility**

15. **Three declared levels** — `loft`, `api_compatible_with`, `data_compatible_with` — and
    raising a floor is the only way to declare a break.  The version number is not a
    compatibility signal.  `loft compat check` runs per PR; `levels` and `check --full` run
    before the tag.  [§ 3](#3-pre-release-checklist),
    [COMPATIBILITY.md](COMPATIBILITY.md)
16. **Call only what loft `origin/main` has**; a new loft symbol moves the `loft` floor in the
    same change.  [LIBRARY_CHECKLIST.md](LIBRARY_CHECKLIST.md) § Structure & packaging
    The same holds for a dependency: floor it in `[dependencies]` on the release your tests
    passed with.  An install keeps a published library's range in the API line of its floor
    (@C166), so `scripts/registry_maintain.sh` refuses a publish whose floor sits behind the
    dependency's declared break.
    The `loft` floor is the last release (`>=2026.12.0`), or a day after it when the package
    needs what only `main` has.  Library CI runs the tests on that release too (the job
    `tested on the last loft release`), and the publish script refuses an older floor.
    [PACKAGES.md](PACKAGES.md) § The `loft` floor
17. **Deprecation is a signal and a fold, never a removal.**  A yank is for a broken or
    vulnerable version, and a `versions` entry is never deleted.
    [COMPATIBILITY.md](COMPATIBILITY.md), [§ 5b](LIBRARY_PUBLISH.md#5b-yank-a-vulnerable-version)

**Diagnostics, targets and builds**

18. **`warning` gates, `advice` never does** — a diagnostic gates only when ignoring it can
    produce a wrong result; library CI runs with `LOFT_DENY_WARNINGS=1`.  A diagnostic reaches
    only whoever can act on its cure.  [DIAGNOSTICS.md](DIAGNOSTICS.md)
19. **Claim only the targets you have passed**: interpret, native, wasm and browser give one
    answer on every claimed target.  loft-library skill § the parity gate.  **The C backend is
    not optional**: every library's own CI runs its suite through `--native-c`
    (`library-ci-reusable.yml`) and is red where it fails; a library's native part is a
    `[c] shim` ([PACKAGES_C_BINDING.md](PACKAGES_C_BINDING.md)), and one written as a Rust crate
    keeps its library from being compiled.  The same CI builds the library's hosted C unit —
    what the interpreter runs of it — and runs its tests adopted from that unit with no C
    compiler, red where an answer differs ([C_BACKEND.md](C_BACKEND.md) § A library as a hosted
    unit).  The unit users run is built by each loft release, for every published library.
20. **Ship lean**: every library unit is built at the C ship tier (`-O3`), and a performance
    number comes from that tier only.  [NATIVE.md](NATIVE.md) § Optimisation tiers

**Documentation**

21. **A guide at `docs/01-getting-started.loft`** is owed by every library (CI runs it when it
    exists; the monthly doc review lists who still owes one), runs on both backends, and
    every number it asserts is measured.  [§ 2c](#2c-the-guide--docs01-getting-startedloft)
22. **A doc comment on every `pub` item** — present tense, why to use it.
    [DOC_QUALITY.md](DOC_QUALITY.md)
23. **User-facing text has one home, the library.**  The README is hand-written today; the
    generated one is [USER_DOCS.md](USER_DOCS.md)'s design.
24. **Worked examples** point at a real call site, and only where it teaches more than the
    signature.  [§ 2a](#2a-worked-examples--point-at-a-real-call-site)

**Publishing and health**

25. **Run the publish gate's own command before tagging**; `categories` is required and
    `description` overwrites the index; the package is deterministic; the tag is
    `<name>-v<version>`.  [§ 3](#3-pre-release-checklist), [§ 4](LIBRARY_PUBLISH.md#4-publish)
26. **A registry dependency must be in the live signed index** before anything that builds
    it is pushed.  [§ 3](#3-pre-release-checklist)
27. **Our libraries publish through `registry_maintain.sh`, signed by the maintainer**: the
    hardware key when present, else the key file after a typed `yes` or under a checked
    `--expect <pkg>@<ver>`.  An external author signs nothing.  [§ 4](LIBRARY_PUBLISH.md#4-publish),
    loft-library skill (`references/publish.md`)
28. **Healthy means** no open branches, `main` green against the current loft, zero warnings.
    [§ 5](LIBRARY_PUBLISH.md#5-maintain)
29. **Declare every third-party dependency in `loft.toml`**: vendored source, a system library
    it links or opens, with where it came from and the advisory registers that report on it.
    Library CI and the publish step refuse what is undeclared
    (`make thirdparty ARGS="--gate --repo <pkg-dir>"`).  [THIRDPARTY.md](THIRDPARTY.md)

The review side of the same rules — what a registry PR checks — is
[LIBRARY_CHECKLIST.md](LIBRARY_CHECKLIST.md).

---

## Who a library belongs to — the standing rule

**A library is used by MULTIPLE first projects, and the one obligation is to keep the
library contract in place.**

**Who does the library work (owner, 2026-09-25): the loft stream.**  Library development is
NOT delegated to a dogfood project's agent any more.  A consumer (moros, dryopea, crawler)
builds up a large suite for its PRIMARY function — a game, a crawler — which is right for it,
and the library work done there was being crowded out by that suite.  So:

- a consumer that needs something the library does not do **reports the gap** (an issue in the
  library's repo, or a message), and the loft stream builds it — in the library, for every
  consumer;
- the loft stream edits the `loft-libs-*` repos and republishes them (the **loft-library
  skill**) — through a PR per change, since every library `main` requires one (admins
  included): push a branch, `gh pr create`, `gh pr merge --auto --squash`, and publish from the
  merged `main`.  No owner wait: the required `ci / <pkg>` checks are the merge rule.  The
  consumer APPLICATIONS stay read-only to it;
- a library is developed and tested on its **testbed** (next section), never inside a consumer's
  tree and never against a consumer's suite.

There is still no single owning project: whichever consumer's need came first shaped the API,
and every consumer gets what any of them asked for.

**And a library is written IN loft, readable first.**  The libraries double as the
project's teaching corpus, so the "fast pass" pattern — readable code shadowed by an
optimized native twin nobody can follow — is refused as a matter of contract: a routine
that measures slow is fixed in the ENGINE (or in its own loft algorithm), and a native
rewrite is a per-routine edge case with its reason recorded beside it
([formal/performance.md](formal/performance.md) `(Perf-Cure)`; the measuring pass itself
is `(Perf-Weight)` — every routine against an industry-language reference twin,
per release).

Three things follow, and they are the whole rule in practice:

- **Adding is free; breaking is not.**  New functions, new types, new optional
  parameters, wider accepted input — all additive, all fine without ceremony.
  Changing what an existing call already promises is the one move that needs
  the compatibility process ([COMPATIBILITY.md](COMPATIBILITY.md)), because
  the other consumers did not ask for it and will not survive it.
- **Whichever project gets there first is the author.**  `hex_grid` and
  `hex_terrain` entered [`loft-libs-world`](https://github.com/loft-lang/loft-libs-world)
  from **crawler**, not from the game the plan expected — that is the rule
  working, not a process failure.  Do not read "another project wrote it" as
  drift.
- **A private copy IS the failure mode.**  A consumer keeping its own
  version of shared behaviour is the thing to fix, because it splits the
  contract in two and neither half gets the other's fixes.  Fold it in
  instead of forking it.

The corollary for planning: a plan that waits for "a second consumer to
justify extraction" has the economics backwards.  The library exists so that
several projects share one contract; the second consumer is the *point*, not
the *permission*.

## The testbed — a library tested with minimal dependencies

A library is tested on its own: its code, the loft under development, and the packages its
`loft.toml` declares — nothing else.  No consumer application is in the loop.  Its suite is
about its primary function, so it cannot say what the library promises, and a library that
only passes inside one consumer's tree has an undeclared dependency on that tree.

**The testbed is the library's own CI, run locally** (`library-ci-reusable.yml`: interpret,
native, guide, WASM cross-build, compatibility, transitive deps), set up in five steps:

1. **Checkout — a worktree of the library's `origin/main`, outside the loft tree** (§ 5e):
   `git -C ../loft-libs-<chunk> worktree add --detach <scratch>/<chunk> origin/main`.  Never the
   sibling checkout itself: another agent may have uncommitted work there.
2. **Loft — the one under development**: this tree's `target/release/loft`, not the installed
   one.
3. **Dependencies — only what `loft.toml` declares**, resolved from the registry at the declared
   version (`loft install` in the package directory).  A dependency you are changing in the same
   arc gets an explicit `--lib <its worktree>` for that run; `--lib` outranks every pin and
   declaration (`@C173`, PACKAGES.md § Resolution order), and `advice[lib-flag-override]`
   names each library it replaced.  `advice[undeclared-dependency]` is the testbed's own
   check: it means the run resolves something the manifest does not declare.
4. **The suite, both backends, warnings denied** — the steps the library's CI gates on:
   `LOFT_DENY_WARNINGS=1 loft --interpret --tests tests`, `… loft test --native`, every
   `docs/*.loft` guide with `--interpret` and `--native`, and `LOFT_DENY_WARNINGS=1 loft
   --check --native-c` over every `examples/*.loft` and `docs/*.loft` (an example is compiled
   through the C backend, not run:
   most need a peer, a window or a port).  A library that claims the browser
   also runs its `--native-wasm` / `--html` gate (loft-library skill § the parity gate).
   ⚠ A `use`d library with a fresh unit runs compiled **even under `--interpret`**, so
   the two runs measure one binary twice; set `LOFT_NO_NATIVE_LIBS=1` on the interpreter run
   when the question is the library's loft source.
5. **The published position** — `scripts/revalidate_libs_local.sh --native <pkg>` checks the
   RELEASED versions against this loft: the question a language change must answer before it
   ships.  Refresh `../loft-registry` first (a stale index validates old versions).

**A gap a consumer found becomes a test in the library**, written on the testbed from the
consumer's report, never a fix in the consumer's tree.  The library owns the test of its promise,
and every consumer then gets the fix and the test.

---

## Quick reference

```
loft new <name>           # scaffold a fresh library skeleton
loft new <name> --native  # also creates native/ cdylib skeleton
loft new <name> --chunk   # also creates .github/workflows/library-ci.yml
loft test                 # exercise tests/
loft package              # build a deterministic tarball
loft publish              # emit registry-PR index.json entry
loft yank <pkg>@<ver>     # emit yank PR blocks (security advisory)
```

The author loop, in five steps:

```
loft new my_lib                       1. scaffold
$EDITOR my_lib/src/my_lib.loft       2. develop
cd my_lib && loft test                3. test
git tag + push + gh release create    4. release source + binary
loft publish                          5. submit to registry
```

**Maintaining the loft-lang family libs** (`loft-libs-*`) — run from a
`loft-lang/loft` checkout, not a single package dir:

```
scripts/registry_maintain.sh   # publish every stale/missing own lib, sign the index, push
scripts/registry-sign.sh       # re-sign the index after a hand-merge (review-then-sign)
scripts/sync-fixtures.sh       # regenerate tests/fixtures/libs/<pkg>/ from the pinned tags
```

These automate the publish + sign + fixture steps (§4–§5) for our own
libraries; the per-package `loft publish` flow below is the mechanism they
wrap (and the path external contributors use — [REGISTRY_SUBMIT.md](REGISTRY_SUBMIT.md)).

---

## 1. Scaffold a fresh library

```
$ loft new my_lib
Created library `my_lib/`:
  loft.toml
  src/my_lib.loft
  tests/01-smoke.loft
  README.md
  release.sh
```

`loft new` validates the name (lowercase ascii + digits +
underscore), refuses a **reserved namespace name** (`std`, `core` — these resolve to a
built-in namespace, not a package; see [@C101](DESIGN_DECISIONS.md)), and refuses to
overwrite an existing dir.

`release.sh` (executable) is a one-command release: it reads name + version
from `loft.toml`, runs the test gate + a deterministic-package check, commits any
version bump, tags `<name>-v<version>`, pushes, packages, and `gh release
create`s.  `./release.sh` releases the current version; `./release.sh 0.2.0`
bumps first.  It refuses to re-cut an existing tag (releases are immutable —
bump instead).  Automates §4a–4b; afterwards an own lib is picked up by
`registry_maintain.sh`, an external lib opens a registry PR.

Flags:

- `--native` — adds a native part in C: `c/<name>.c`, listed under
  `[c] shim` in `loft.toml`, a `pub fn answer()` bound to it by a `#c`
  declaration, and a `test_answer` calling it.  loft builds the C with
  `cc`; no Rust crate (a package's own Rust native library is refused,
  PACKAGES.md § Goals).
- `--chunk` — adds `.github/workflows/library-ci.yml` with the
  canonical CI template (mold + loft source build +
  `loft --interpret --tests tests` + `loft --native --tests
  tests`).  Use when starting a fresh `loft-libs-<family>/`
  chunk repo whose first member is this library.

What the scaffold contains:

- `loft.toml` — `[package]` (name + version 0.1.0 + loft >=0.8)
  + `[library]` (entry = src/<name>.loft) + empty
  `[dependencies]`.
- `src/<name>.loft` — placeholder `pub fn hello() -> text`.
- `tests/01-smoke.loft` — single `test_hello` that asserts the
  placeholder's return value.  Passes immediately, so `loft
  test` is green from the first invocation.
- `README.md` — install + usage snippets.

## 2. Develop the API

Edit `src/<name>.loft`.  Add `[dependencies]` to `loft.toml`
as you need them (`loft install <dep>` to auto-populate the
lockfile).  Add more tests under `tests/`; loft runs every
function marked `#test` in `.loft` files there.

Resolution chain for `use X;` in your source:
1. Sidecar `<script>.loft.lock` (when you've `loft pin`'d a
   one-file script).
2. Walk-up `loft.toml` + adjacent `loft.lock` (the project
   mode you get from `loft new` — most common).
3. Cwd `loft.lock` (script-mode fallback).
4. Auto-install from the registry (when nothing else
   resolved).
5. Flat fallbacks.

Run tests:

```
$ loft test                            # interpreter, all tests in tests/
$ loft --native test                   # native codegen
$ LOFT_DENY_WARNINGS=1 loft test       # strict — fails on any warning
```

The `.allow_warnings` opt-out file at the package root lets a
package temporarily ship with warnings; remove it once the
warning count reaches zero.  Chunk CI flips the
`LOFT_DENY_WARNINGS` env to `0` when the opt-out file is
present.

`.wasm_exempt` is its sibling, and the same shape: a package
whose `[native] crate` cannot cross-build for `wasm32-wasip2`
puts one at the package root, with the REASON as its contents.
Without it, CI cross-builds every native crate and a failure is
red — because one dependency lacking a wasm32 target takes the
whole package off `--native-wasm`, the parts that never wanted a
device included.  Prefer fixing it to declaring it: usually only
one or two dependencies are the problem and they can be moved
under `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]`
([WASM.md § When the crate needs a device the target does not
have](WASM.md)).  An exemption is right where the unbuildable
part IS the package — the TLS in `server` / `web` / `ssh` — not
where it is a device the package merely touches.

`.macos_window` is the third marker, and it ADDS a run instead of
removing one: a package whose tests need a Mac's display (a Metal
backend, and the OpenGL one it is measured against) puts one at
the package root, with the reason as its contents.  On Linux such
a test finds no Mac and returns at once — green, having measured
nothing — so the library CI runs the marked packages' suites a
second time on a macOS runner, windows on (`GRAPHICS_TEST_WINDOW=1`),
on the interpreter and the C backend.  That runner is a virtual
machine: its Metal is a paravirtual GPU and its OpenGL is Apple's
software renderer, which rounds colours its own way; a test that
compares the two asks `gpu_gl::renderer()` which one it measures
against.

`.x11_window` is its Linux twin: a package whose tests draw into an
X11 window puts one at the package root, with the reason as its
contents.  A runner has no display, so such a test returns at once
there; a marked package's job gets an X server that draws in memory
(Xvfb) with Mesa's software OpenGL and Vulkan (llvmpipe, lavapipe)
before its tests run.

Both markers also set `GRAPHICS_TEST_MUST_DRAW=1` on the package's
own test steps, so a test that returns where it finds no display
can FAIL there instead: its `display()` helper asserts that it can
draw when the run says it must.  A test of a backend the machine
does not have (Metal on Linux) asks for the backend first and
still returns.  The macOS job runs the interpreter a second time
under Metal's validation (`MTL_DEBUG_LAYER=1`), which stops the
program at a call Metal's rules refuse.  What neither runner has
is a GPU of its own: a comparison that is exact on one is checked
by hand before a release, by the script the package's repository
keeps for it (`gpu_on_a_mac.sh` in loft-libs-graphics).

The Linux test steps overwrite memory as it is freed
(`MALLOC_PERTURB_`, with glibc's thread cache off so that small
blocks are covered): a C shim that reads a record it has released
crashes there, where the stale bytes would otherwise still read as
the record.  To see the same on a Linux machine, set
`MALLOC_PERTURB_=165 GLIBC_TUNABLES=glibc.malloc.tcache_count=0`
on the test run.

**Your warning count moves even when you don't touch the code** —
loft keeps adding deprecations (`not null`, the `&`-parameter
lint, null-flow), so a package that was clean at publish time
warns against a newer loft.  Nothing fails while you leave it
alone, and then your next PR goes red on code you never edited.
The nightly `revalidate-libs` job reports this in advance, per
package, in two columns:

| column | what it measures | how you clear it |
|---|---|---|
| **published** | the warnings a *user* of your library sees today | publish a fixed version |
| **source** | what your own CI will do on your next PR | clean the source on `main` |

Read it in the job summary of the latest `revalidate-libs` run
(loft repo → Actions), or reproduce a single reading locally:

```
$ LOFT=target/release/loft \
  scripts/lib_warning_scan.py scan <pkg-dir> --label source
```

### 2a. Worked examples — point at a real call site

When a function's **correct use is not obvious from its signature and doc**, point
the reader at a **real call site** instead of a prose snippet.  A snippet rots
silently at the first signature change; a tagged test cannot drift, because it **is**
working code that runs every CI.  This is the shared `@PLN141` convention — one tag
family, one gate, across the whole loft library ecosystem.

**Scope — the whole discipline.** Tag a function **only where a real call site
teaches more than its signature does**.  A one-line accessor, a function whose use is
self-evident from its type, needs none — the doc already suffices.  There is no
retroactive sweep of every `pub fn`; the gate would go red on hundreds of obvious
functions the day it landed.  The signal for *which* functions owe an example is
concrete: **a reader — often an AI agent — who knows the function exists but cannot
use it from its doc alone, and only succeeds once shown a program that already uses
it**, is exactly the case that owes a worked example.  Lift that usage into a tagged
test so the next reader never needs the pointer.

**How it works — two halves and a registry.**

- **Citation** — a comment `// Example: @AAA-###` directly above the documented
  `pub fn` in `src/`.
- **Definition** — the tag `// @AAA-###` in the comment block directly above the `fn`
  that demonstrates it: a `#test` function in your `tests/` (author one in retrospect if none
  is clear), or a real function in a first-class application's own source.
- **Naming a tag in prose** — a comment block directly above a `fn` *defines* the
  first tag it names, so a passing mention there ("see @ARG-004 for the failure
  path") would claim that tag.  Two rules keep ordinary cross-referencing safe: the
  **first** tag in a block is the one it defines, and a block containing an
  `// Example:` line is a **citation** — it defines nothing, before or after that
  line.  So mention a sibling freely inside an example's own prose or under a
  citation; just never open a block above a `fn` with a tag you do not mean to
  define.
- **Acronym** — `AAA` is three uppercase letters, hyphen, three digits — distinct
  from loft's `@P`/`@PLN`/`@F`/`@GH` families (none has that interior hyphen).  Each
  acronym names **one repo, ecosystem-globally**, registered once in loft's
  [`scripts/example_repos.tsv`](../../scripts/example_repos.tsv) (monorepos map several
  acronyms to one repo).  A citation can point *across* repos and is still validated +
  linked; a foreign repo is read-only, never a build edge.
  **Register the acronym in the same pass that writes the first tag** — the
  registration lives in a different repo from the tags, so it is the step that gets
  forgotten, and an unregistered acronym is a hard `unregistered` fault on every
  citation using it.  `loft-libs-game`'s `fixstep` carried thirteen tags for weeks
  with no `FIX` row; nothing said so, because the gate was not yet live in library
  CI.  If your CI is green and you never touched the registry, that is not evidence.
  It stopped being hypothetical on 2026-08-18: loft #971 made the gate live, and
  `loft-libs-game`'s `main` went red on those thirteen citations the same day, with
  `loft-libs-graphics` red beside it on an `examples-index.tsv` that was one line
  stale.  Neither repo had changed — the CHECK arrived.  So the rule has a second
  half, for whoever turns a ratchet on: **re-run the new gate against every repo that
  already adopted the convention, on the day it goes live.**  Until then those repos
  were green on a promise, and a promise and a check look identical in a CI badge.
  The gate also runs on `pull_request`, so an unregistered acronym reddens the very PR
  that would fix it: the registry row must merge FIRST, before any library PR carrying
  its tags.

**The gate runs in your CI already.**  Every `loft-libs-*` `library-ci.yml` is a thin
caller of loft's reusable workflow, which checks loft out into `loft-src/` — so the
shared gate `loft-src/scripts/check_doc_drift.sh examples` and the acronym registry
are present in your CI run with no per-repo copy.  It is **vacuously green until you
author your first citation**.  Faults: `dangling` (cited, no fn carries it),
`duplicate` (one tag on two fns here), `unregistered` (acronym missing from the
registry).

⚠ **It ADVISES here, it does not gate** — the findings go to your PR's job summary in
full, with the cure, and cannot block a merge.  The rules arrive from whatever loft
`main` is, so a gate would redden your PR for a change loft made; and by loft's own
tier rule a dangling doc citation cannot produce a wrong result.  It still gates inside
loft.  See [LIBRARY_DOC_REVIEW.md](LIBRARY_DOC_REVIEW.md) § Why a by-hand pass exists.

**To get a pass/fail back before you push**, from a loft checkout:

```
make examples-preflight REPO=/path/to/your-library
```

It gates exactly the citation faults CI would report — `dangling`, `duplicate`,
`unregistered` — and exits non-zero on any of them.  ⚠ It deliberately does NOT demand
an `examples-index.tsv`: libraries no longer commit one, so a preflight that insisted on
the file would fail for the correct state.  With no `EXAMPLES_CITE_ROOTS` set it scans
your `*/src` and `*/tests`; if it finds **zero** citations it says so rather than
reporting green, because a check that examined nothing is not a pass.

⚠⚠ **Do not commit `examples-index.tsv` — CI builds it.**  The index (`tag ⇥ file:line
⇥ fn ⇥ git-link`) is DERIVED, and its generator lives in loft, so a copy committed here
can only rot: you cannot regenerate it where it sits.  CI now emits it every run,
publishes it folded into the job summary and uploads it as an artifact, so a derived
file that is never committed cannot be stale.  A leftover committed copy is not an
error — CI says once that it is safe to delete.

⚠ One thing DOES read a leftover copy, and it is built not to depend on it: with no
sibling checkout, `EXAMPLES_ONLINE=1` fetches the owning repo's committed
`examples-index.tsv` to resolve a cross-repo citation it could otherwise not check at
all.  It may **confirm** a tag and never **refute** one, precisely because that file is
being retired — so deleting yours costs a link, never a red gate.

**Recording that a package owes nothing.**  Because there is no retroactive sweep, an
untagged package is ambiguous: nobody can tell *no function here needs an example* from
*nobody has looked yet*.  Resolve it in one line in `examples-exempt.tsv` at your repo
root — `package ⇥ exempt|deferred ⇥ reason` — where **exempt** means no function teaches
more from a call site than from its signature, and **deferred** means one does but not
yet, with the reason naming what unblocks it (the monthly review picks those up).
Nothing gates on this file; it is what lets a whole repo be called done.
`make examples-progress REPO=../<your-repo>` in a loft checkout lists every package as
tagged / exempt / deferred / TODO.

The automated gate only sees a citation that *dangles* or *duplicates* — staleness
(still resolves, no longer matches the code) and quality (valid but no longer the
clearest) are caught by the per-release by-hand pass in
[LIBRARY_DOC_REVIEW.md](LIBRARY_DOC_REVIEW.md).

### 2b. Never leave a capability in the fixture only

`tests/fixtures/libs/` snapshots each chunk repo at a pinned tag. A fixture that is **behind**
its tag is ordinary and recoverable — re-sync. A fixture carrying a **file the canonical repo
has never had** is a fork: nothing recovers it, an installed package silently lacks whatever it
provides, and the fixture's own tests stay green while saying nothing about that.

That is not hypothetical. @PLN106's Android GL backend (`android_gl.rs`) lived in the graphics
fixture and on no branch of `loft-libs-graphics`, so `--native-android` shipped while
`loft install graphics` had no Android rendering, input or audio at all — and the goldens that
proved it proved the fixture.

`scripts/sync-fixtures.sh --check-unreleased` gates this (CI job `fixtures-unreleased`, unlike
the advisory full-drift check). Either take the file upstream, or declare it in that script's
`UNRELEASED_FILES` **with a tracking reference** — a row without one is refused, since knowing
about it is what the previous arrangement already had.

### 2c. The guide — `docs/01-getting-started.loft`

A reference tells a reader what a function's type is. It does not tell them **where to
start**, and those are different questions asked by different people: one has already decided
to use the library, the other has not. The API reference is generated and complete; the guide
is written and short, and only one of them can be either.

**One file, in the package, in the topic format the language pages use** — `@NAME` / `@TITLE`,
prose in `//` comments, code between. That format is not decoration: the guide is a **running
loft program**, so an example that stops working stops compiling. A guide that cannot rot is
the only kind worth a reader's trust.

**Your CI runs it, in its own step.** Not `loft test` — that scans `tests/`, and a guide is a
program, not a suite, which is why the guides written before this rule existed were never
executed by anything. The `Guide` step in `library-ci-reusable.yml` runs every `docs/*.loft`
on **both backends** and diffs the two outputs.  CI does not check that a guide EXISTS — a
package with none says so and passes — so the obligation is kept by the monthly doc review,
which lists every library that still owes one ([LIBRARY_DOC_REVIEW.md](LIBRARY_DOC_REVIEW.md)).
Run it yourself the same way:

```sh
LOFT_DENY_WARNINGS=1 loft --check     docs/01-getting-started.loft
loft --interpret docs/01-getting-started.loft
loft --native    docs/01-getting-started.loft
```

Warnings are denied by the `--check`, which the `Examples and guides compile` step runs over
every guide and every `examples/*.loft`: the deny is read by `--check` and `--tests` only, and
a plain run prints its warnings and carries on.  So a guide or an example that teaches an
idiom the compiler warns about does not ship.

It is rendered in two places from that one file, with no further work: `loft doc <name>`
locally, and `doc/lib-<name>-guide.html` on the published site, linked from the library's
card. Writing the file is the whole of what it takes to appear there.

#### What goes in it, in order

1. **What it is, in one paragraph — and what it is not.** Name the neighbouring library a
   reader might have wanted instead. This is the paragraph that saves the wrong reader ten
   minutes, and it is the one most guides skip.
2. **The smallest complete program that does something**, with its real output. Not a
   fragment: something a reader can paste and run.
3. **The three or four calls that carry the library**, each with a worked example. Not the
   whole surface — that is the reference's job, and duplicating it here creates a second home
   that drifts.
4. **The one thing that surprises people.** Every library has one. `graphics`'s is that
   `rgb()` and a hand-written hex literal differ in the alpha byte; `markdown`'s is that three
   of `render`'s four arguments are URL rewriting and `""` turns each off. It is invisible
   from the signature, which is exactly why the reference cannot carry it.
5. **Where to go next** — the reference, and the package's own tests, which are the
   best-explained calls in it.

#### `main` must call every section

Split the guide into a function per section if you like — it reads better than one long
`main`. But **`main` has to call each of them**, because nothing else does. A zero-parameter
function that no one calls still compiles, so a renamed API is still caught; its **asserts
never run**, and those are the half that checks the example is *right* rather than merely
*spelled correctly*.

Measured, not hypothetical: `graphics`'s guide defines `drawing_shapes()` and `aa_example()`
and `main` calls neither, so two of its three sections have never executed an assertion. The
page reads as verified and one third of it is.

#### What it is not

Not the reference: no attempt at completeness, and no per-function catalogue. Not the README
either — the README is what GitHub shows and is read before installing; the guide is read
after, by someone with the package in hand. Where they overlap, the README is the shorter one.

### 2d. Declare which side of the sandbox boundary the library is on

Decide this **while the API is being written**. @PLN86 shipped admission control
(`src/sandbox.rs`, `[sandbox]` in `loft.toml`): a designated function is admitted only if
proven safe at load — capability, termination, data integrity, backend. A library is therefore
either

- **trusted engine** — internals may be unbounded, and it exposes an API an admitted caller
  can reach; or
- **admissible loft** — the library's own code passes admission.

The choice decides which internals may loop without a bound, so it is a **property of the
API**, not a deployment flag. Made up front it costs a sentence; made afterwards it is a
re-architecture. Getting it right is also what makes user scripting cheap later — a mod is
then just more admitted code, with no second code path to keep in step, and the negative gate
is writable: **remove a capability from the policy and the corresponding call must fail to
load.**

See [SANDBOX.md](SANDBOX.md).

### 2e. A surface proven only by its own tests is a surface nobody has agreed to

Before a `pub fn` is published, ask whether anything **outside the package's own test suite**
calls it. Not *"is it tested?"* — *"is it used?"*

⚠ **These are different questions and only one of them is usually asked.** A library grown
beside its own tests accumulates `pub` for reachability: a helper is made public so a test can
get at it, and it stays public for ever afterwards. The `pub` list then describes the **test
suite's** needs rather than a consumer's, and nothing in a green run says so.

So a promotion check of the form *"its own tests pass unchanged after the move"* verifies the
**move** and says nothing about whether the surface was ever **honoured**. Both are needed:

> **The bar:** every public function a consumer will depend on has at least one **production**
> caller in the tree that owns it, or is explicitly documented as a surface built *for*
> consumers with none yet.

The second clause is not a loophole — it is the honest label for a package published ahead of
its first consumer, and writing it down is what stops *"tested"* being read as *"agreed"*.

⚠ **This cuts our own trees too.** A library built in `loft-libs-*` before any game consumes it
is in exactly that position: every caller is a test. That is not a reason to delay it — the
dogfood loop deliberately builds the library first — but it IS a reason to say which functions
have never been used in anger, so a consumer knows which parts of the surface are a proposal.

### 2f. `use self::<m>` and a `m::` qualifier are mutually exclusive

loft#976's cure is `use self::<module>;` for a module your own package ships, and the
compiler suggests it. ⚠ **It cannot be applied to a file that QUALIFIES that module.**
`use self::x;` binds `x`'s names bare and gives no `x::` qualifier — deliberately, since
that slot is shared by the whole dependency graph — so a file writing `x::f()` must either
drop the qualifier or bind one with `use self::x as <alias>;`.

Measured (moros, 2026-08-20): a tree-wide rewrite of **129 `use` lines across 39 files and
7 packages** broke exactly the two files that qualified their own module, and the failure
arrived as `Unknown library 'surfaces'` plus cascading `Unknown variable` errors — which
reads as *that module is missing* rather than *bound under a name you cannot qualify*.
loft#1043 fixed the diagnostic; the planning point stands: **budget for the qualifying
files before starting the sweep**, because nothing marks them until they fail.

⚠⚠ An alias re-enters the shared slot, so choose one no other package would take
(`<pkg>_<module>`), not the module's own name — otherwise the sweep hands back the
capture it was performed to prevent.

## 3. Pre-release checklist

A change that other libraries build on (a record's layout, a removed name) is released as a
chain, base first: [LIBRARY_DEPENDENCIES.md](LIBRARY_DEPENDENCIES.md).  A library a 32-bit
device can use declares `width32 = true`: [LIBRARY_WIDTH32.md](LIBRARY_WIDTH32.md).

**Declare your three compatibility levels first.** They are required before a package may be
registered or open a registry PR, because they are what a consumer needs to decide whether an
upgrade is safe on each axis it can be hurt on:

```toml
[package]
version              = "0.7.0"
loft                 = ">=2026.10.0"    # which loft this needs: the one you build and test with
api_compatible_with  = "0.3.0"    # oldest release of THIS package it is a drop-in for
data_compatible_with = "0.1.0"    # oldest release whose stored data it still reads
```

All three are real versions, so each claim is checkable: `loft compat check` fetches the
release a floor names and runs that release's own tests against your working tree.

Two checks, asking different questions. `loft compat check` runs on every PR and pays O(1) —
the latest release, your declared floor, and one random release in between. `loft compat
check --full` runs at PUBLISH time and verifies the whole claim: every release, under a time
budget. If the budget runs out the release FAILS rather than reporting a partial pass, because
a release that claims a floor it did not check is worse than one that claims nothing. The cost
is proportional to your claim, so narrowing the floor is always the available remedy.

`loft package` and `loft publish` **refuse to emit a registry entry** without all three, and
report every missing or malformed one at once rather than one per attempt. For a **first
release** the two floors are that release itself (`api_compatible_with = "0.1.0"` on 0.1.0) —
trivially true, and the natural starting point. If you only want the tarball and are not
registering anything, `loft package --tarball-only` skips both the entry and the check.

**Raising a floor is how you declare a break** — it is the only way, and the release version is
deliberately not an indicator. It is also meant to be rare. The number is a promise to your
consumers, not a per-release chore: a library that raises it most releases has taught its
consumers that its numbers mean nothing. Keeping it still is the default; moving it is the
exception you write a CHANGELOG line for. Breaking is allowed — the registry keeps your older
releases installable, so a consumer that cannot follow you keeps resolving to the last version
that suits them — but it must be a choice you made, not one you shipped by accident.

**Run `--full` before the tag, even when the change feels additive — the check reads the
TYPE, not your reasoning.**  The trap is a struct gaining a field with a default.  It looks
like the safest change there is: every existing `Pixel { r, g, b }` still compiles, because a
declared default is exactly what makes the new field optional at construction.  That reasoning
is true and is not the whole claim.  Measured on `P3 { r, g, b }` versus
`P4 { r, g, b, a = 255 }`:

```
P3 writes: {"r":10,"g":2,"b":3}
P4 writes: {"r":10,"g":2,"b":3,"a":255}
```

Two different axes move, and only one of them is the one authors think about:

- **What you WRITE changes.**  `to_json()` gains a key, and so does any reflection walk
  (`fields`, `keys`).  A consumer comparing serialised output, or a reader that rejects
  unknown fields, sees a new document.  Reading in the other direction is fine — an old
  document parses into the new type and the default fills the gap (`a=255` above), which is
  why authors probe the read side, find it clean, and conclude the change was additive.
- **The record LAYOUT changes.**  A type has exactly one `(size, align, offset-vector)`
  ([formal/layout.md](formal/layout.md) `(L-Total)`), and that rule's own gloss is the
  warning: it is *"what makes a store written by one build readable by another **of the same
  layout**"*.  Add a field and it is no longer the same layout, so a record persisted under
  the old one is read at offsets computed for a different type.  That is a
  `data_compatible_with` break, and it is invisible from source entirely.

So the two floors move for different reasons and neither is implied by "existing source still
compiles".  `loft compat check --full` reports both, against every prior release, before the
release exists — which is the whole point of running it at PUBLISH time rather than after a
consumer finds out.  (Worked example: `imaging` 0.3.0 claimed `api_compatible_with = "0.1.0"`
on exactly this reasoning and the check answered API BREAK + DATA BREAK against all four prior
releases.  ⚠ Note that loft has **no positional struct construction** — `Pixel { 1, 2, 3 }` is
a parse error — so field ORDER is not one of the axes here, however plausible it sounds.)

**A pinned layout fingerprint moves on the edit you MEANT, and that is the step it exists
for.**  A pack is a store, so a library's struct definitions are its file layout; a test
pinning that layout's fingerprint fails both when the schema is edited (deliberate) and
when loft's layout rules move underneath it (no edit at all — which is why it is pinned
rather than merely computed).  When it fails on a change you meant, re-pin AND move
`data_compatible_with` in the SAME commit, keeping the old number written beside the new
one — a pin nobody can compare against says a format is *different*, not that it
*changed* — and `loft compat check --full` must then report `DECLARED BREAK (below the
floor)` rather than a bare BREAK.  The fingerprint is identical on `--interpret` and
`--native`, which is the other half of the claim: a pack built on one backend is readable
by the other.

**When loft moves the layout under an unchanged library**, the library ships the change as a
release whose `loft` floor names the first loft build that has it.  The steps, in order:

1. **Prove the delta is loft's change and nothing else.**  Diff the layout descriptor the pin
   is computed from, old loft against new: every changed line must be one the loft change
   explains (@C138's alignment, for example, rounds sizes up and moves no field).  A change you
   cannot explain is not re-pinned.
2. **Re-pin, move `data_compatible_with`, bump the version** — in one commit, as above.  Check
   whether the library ships persisted data in the old layout; such data is refused, not
   misread (`formal/layout.md`), so consumers rebuild it, and the CHANGELOG says so.
3. **Floor `loft` on the DAY that carries the change**, not on a release that does not exist
   yet: `loft = ">=<release>.<yyyymmdd>"`, the day of the first DAILY that contains it
   ([PACKAGES.md § The `loft` floor names a release or a DAY](PACKAGES.md)).  That is the first
   merge of a day, so a change that came with a later merge has the next day's date
   (`scripts/daily_release.py --plan 7` lists them).  A loft below the floor
   skips this release and keeps resolving to the previous one, whose layout matches it — from
   the loft whose resolver reads the floor (`registry_index::floor_admits`) on; an older loft
   resolves the release and its load refuses it, naming the floor, so a user there pins the
   previous version.
4. **Publish through a library PR with auto-merge**, then the loft-library skill.  A release that
   already went out with a floor too low is corrected by a follow-up release with the right
   floor, and the earlier one is yanked when lofts it does not fit would otherwise resolve to
   it ([LIBRARY_PUBLISH.md § 5b](LIBRARY_PUBLISH.md#5b-yank-a-vulnerable-version)).

The loft change that caused it carries the `libs:migration` label, listing the libraries it
moves ([.github/LABELS.md](../../.github/LABELS.md)).

The mechanical `[auto]` core of the full correctness bar — see
[LIBRARY_CHECKLIST.md](LIBRARY_CHECKLIST.md) for the Goal-by-Goal + doc-quality
`[review]` items and the registry `verified` administration.

Before you ship a version:

- [ ] All tests pass under both `loft test` and `loft --native test`.
- [ ] `LOFT_DENY_WARNINGS=1 loft test` is green (or you've
      kept `.allow_warnings` as an opt-out only when the
      package isn't ready yet).
- [ ] **The publish gate's own command is green** — it is a *different* gate
      from `loft test`, and it is the one that can stop a release:

      ```
      $ <loft-checkout>/target/release/loft --interpret --tests tests
      ```

      `loft test` runs the **installed** loft; `registry_maintain.sh` runs the
      loft built in the **checkout it is invoked from**, and the two can
      disagree while both report the same version, so a source the installed
      loft accepts can be refused by the loft the publish runs. The gate is the
      right authority: a published library must
      parse under whatever loft its **consumers** hold, not just the one on the
      publishing machine. Run it before tagging, not after.
- [ ] `loft.toml` has the new version under `[package] version`.
- [ ] `[package] description` is a real one-line summary (not the `loft new`
      placeholder) — it's the official registry catalog text (`loft search` /
      `loft api --registry`); registry tooling prefers it over the README.
      **⚠ Adding this field where there was none OVERWRITES the catalogue text
      already in the index.** A package that never declared one has its
      description living only in `loft-registry/index.json`, and the first
      `loft.toml` to declare one wins silently — the publish does not fail and
      nothing warns. `loft-libs-net` lost three good descriptions this way
      (which crate backs the library; `ssh`'s *"Native-only"*), caught only by
      reading the publish diff afterwards. So before adding the field, read
      what the index already says and merge rather than replace; if the text
      there is already right, copy it in verbatim so a later edit cannot drop
      it.
- [ ] `[package] categories = ["…"]` — **required for a package the registry
      index has never seen**, and the publish REFUSES without it.  The registry's
      own gate 1 rejects an empty `categories`, so a package that goes in without
      one leaves an index that turns every later submission PR red on a check
      that has nothing to do with that submission — and clearing it needs the
      signing key.  `zttext` and `fixstep` reached `main` that way.  Reuse a tag
      the catalogue already uses (`geometry` `graphics` `text` `net` `world`
      `game` `time` `math` `random` `crypto` `encoding` `cli` `plugins`
      `asset-format` `animation`) before minting a new one — a category nothing
      else carries groups nothing.  Same refresh rule as `description`: the
      manifest is authoritative and propagates on every publish, and a manifest
      that declares none leaves the index's curated list alone.
- [ ] `loft compat levels` and `loft compat check --full` pass **before the tag and
      the GitHub release exist**.  `levels` is the registry-admission gate for the
      three declared levels; a release that fails it must be re-cut, not amended.
- [ ] Every registry dependency the package declares is in the **live, signed**
      `index.json` — not only in a local cache or a registry PR.  A dependency that
      has not landed yet turns every consumer's install red; hold the push until it
      has.
- [ ] README, doc comments on every `pub fn` / `pub struct`.
- [ ] CHANGELOG note for the version (free-form).
- [ ] Local re-package produces a byte-identical sha256 across
      two runs (verifies deterministic packaging):

      ```
      $ loft package && shasum -a 256 *.tar.gz
      $ rm *.tar.gz && loft package && shasum -a 256 *.tar.gz
      # Both hashes must match.
      ```

Sections **4. Publish** (tag, build, registry entry, registry PR) and **5. Maintain** (patch releases, yank, dep set, fixture re-sync, library-bug flow) are in [LIBRARY_PUBLISH.md](LIBRARY_PUBLISH.md).

---

## Reference

| Topic | Source |
|---|---|
| Package format ([package] / [library] / [dependencies] / [native] / [wasm.bridge]) | [PACKAGES.md](PACKAGES.md) |
| Registry index.json + advisories.json schema | [PKG_REGISTRY.md](PKG_REGISTRY.md) |
| Air-gap deployment workflow | [`lib_plans/12-library-extraction/offline.md`](lib_plans/12-library-extraction/offline.md) |
| Security advisory channel (consumer side) | [`lib_plans/12-library-extraction/security.md`](lib_plans/12-library-extraction/security.md) |
| Canonical `library-ci.yml` template | [`lib_plans/12-library-extraction/library-ci.yml.example`](lib_plans/12-library-extraction/library-ci.yml.example) |
| Cross-package consumer matrix (moros / dryopea / bumper) | [`lib_plans/12-library-extraction/README.md` § Cross-project consumers](lib_plans/12-library-extraction/README.md#cross-project-consumers--moros--dryopea--bumper-airplanes) |
| Monorepo test-fixture re-sync (dogfood libs — step 5d) | [`scripts/sync-fixtures.sh`](../../scripts/sync-fixtures.sh) header (`PINNED_REFS`, `--check`) |

## Troubleshooting

**A test passes `loft test` and fails the CI command with `Library 'raster' not found`** —
`loft test` sets up the package context; the CI gate runs the raw
`loft --interpret --tests tests` (and its `--native` twin) from the package directory,
which does not.  A sibling MODULE (`src/raster.loft`) is reachable only once the package's
entry file has been loaded and pulled it in, so the `use` order is load-bearing:
`use <pkg>;` first, then `use <pkg>::raster;`.  Run the CI command itself before tagging
(§ 3).

**A library function is slower from a script than its `--native` run suggests** — a script
that `use`s a library runs the library's functions compiled, except those the native gate
leaves to the interpreter.  `LOFT_NO_CACHE=1 LOFT_TRACE_NATIVE_GATE=1 loft script.loft` names
both: per library, how many of its callable functions compiled, and for each one left
interpreted the rule that kept it there (`it calls `walk_from`, which uses a generator`, `it
returns `sorted<…>`, which the bridge cannot carry`, or that the library ships a native crate,
whose functions then all interpret).  The cache flag is needed because a warm load replays the
earlier decision instead of making it.  Guard:
`tests/n3_use_native.rs::the_native_gate_trace_names_what_stays_interpreted_and_why`.

**`native symbol 'loft_x' was not registered via loft_register!`** — a native crate registers
each C-ABI entry point in FOUR hand-maintained places in `native/src/lib.rs`: `pub use
m::{…}` at the crate root (what `--native` codegen calls — `pub`, because `--native-wasm`
links the rlib and writes the Rust PATH, so a private `use` compiles natively and fails
every wasm build with E0603 in code the author never sees), `use m::{…__loft_bridge}` for
the proc-macro's bridge idents, `loft_ffi::loft_register!{…}` (the legacy raw-pointer
registry, `loft_register_v1`) and `loft_ffi::loft_register_bridges!{…}` (the uniform-ABI
registry, `loft_register_bridges_v1`).  Missing the legacy one panics with the message
above although the build succeeded.

**`loft publish` says "release `<tag>` not found"** — you
haven't created the GitHub release yet, OR the asset name in
the release doesn't match `<name>-<version>.tar.gz`.  Re-run
`loft package` to ensure the filename is canonical; then
`gh release create <tag> <tarball>`.

**Registry CI's gate-3 fails with sha256 mismatch** — the
tarball on the GitHub release doesn't byte-for-byte match
what `loft package` produces from the tagged source tree.
Common causes:
- You ran `loft package` against a working tree with
  uncommitted changes, then committed + tagged afterwards.
  Re-run `loft package` from a clean checkout at the tag.
- You uploaded a manually-edited tarball.  Don't.

**`use <pkg>;` resolves to the wrong version** — check the
resolution chain via `loft list-installed` + the closest
`loft.lock`.  Sidecar `<script>.loft.lock` takes precedence
over walk-up `loft.lock`.  `LOFT_OFFLINE=1` blocks
auto-install.  That chain picks the VERSION; where the compiler looks for a
`use` at all, and which location wins, is [PACKAGES.md § Resolution order](PACKAGES.md#resolution-order).

**`use <pkg>;` refuses the package's `loft.toml` at `[library] native` or `[native] crate`**
— the package declares a native library of its own in Rust, which loft does not build or
load.  Write its native part in C under `[c] shim` (PACKAGES_C_BINDING.md), or install a
release of the package that has one.
