
# Library publishing and maintenance

Steps 4 and 5 of [LIBRARY_AUTHORING.md](LIBRARY_AUTHORING.md): publish a library, then maintain it.

---

## 4. Publish

The publish flow has four phases: tag → release source + binary →
emit registry entry → registry PR.

> **Two paths — pick by who owns the library.**
>
> - **A loft-lang family library** (`loft-libs-*`, maintained from a
>   `loft-lang/loft` checkout): don't paste-and-PR by hand.  Tag + release the
>   version (§4a–4b), then run
>   **[`scripts/registry_maintain.sh`](../../scripts/registry_maintain.sh)** — it
>   clones every family repo fresh, publishes each stale/missing version against
>   the live index (`loft publish` under the hood), **signs** the index (the
>   trust-root step — it shows the diff to review first), and pushes.  One
>   reviewed run catches up the whole registry; §4c–4d + §5a below are the
>   mechanism it automates.  Before it signs it re-downloads every tarball and
>   verifies the sha256 — on any mismatch it **refuses to sign** (so a stale
>   release artifact can never reach the signed index; fix that release and
>   re-run).
> - **An external contributor's library**: the manual tag → package → upload →
>   PR flow in §4a–4d (the maintainer signs the index on merge, you sign
>   nothing) — see [REGISTRY_SUBMIT.md](REGISTRY_SUBMIT.md).
>
> **Never hand-edit `index.json` for an own-lib release.**  `registry_maintain.sh`
> (or `registry-sign.sh` after a hand-merge) regenerates + re-signs it.  A hand
> edit that isn't re-signed leaves the published signature invalid and breaks
> `loft install` / `loft search` for everyone.

### 4a. Tag the version

Tag the MERGED `main`: a `loft-libs-*` `main` takes changes only through a PR (admins
included), merged by auto-merge once its required checks are green, so the version bump lands
that way and the tag goes on the merge commit.

```
$ git tag <name>-v<version>           # convention: name then dash-v
$ git push origin <name>-v<version>
```

Tag convention is `<name>-v<version>` (e.g. `gridmesh-v0.1.1`).
Required by the registry's gate-3 reproducible-build check —
the validator clones at this tag to re-package.  Set
`repository = "<monorepo>"` in `loft.toml` (e.g. `loft-libs-graphics`)
so `loft package` emits the matching `<name>-v<version>` tag + release
URL automatically (see PACKAGES.md § Manifest).

### 4b. Build + upload the release artifact

```
$ loft package                                          # writes <name>-<ver>.tar.gz
$ gh release create <name>-v<version> <name>-<version>.tar.gz \
    --title "<name> v<version>" \
    --notes "<release notes>"
```

`loft package` produces a deterministic tarball (zero mtimes
in gzip + tar headers).  The sha256 is stable across
machines; the registry's gate-3 re-runs `loft package` from
the tagged source to verify byte-for-byte equality.

**Compiled libraries need nothing from you.**  A library's compiled form is its hosted C
unit: each loft release builds the units of every published library with the loft it ships
(`scripts/release-lib-artifacts.sh`), and its registry row lists them, so `loft install` gives
a machine with no C compiler the compiled library.  A library's own native code is C (a
`[c] shim`); a native library of its own in Rust (`[library] native`) is refused, and no
prebuilt one is fetched ([PACKAGES.md](PACKAGES.md) § PKG.PREBUILT).

### 4c. Emit the registry entry

From the package dir:

```
$ loft publish
# Paste this entry into `loft-lang/registry/index.json` under
# `"packages": { "<name>": { "versions": { ... } } }`:

"0.1.0": {
  "url": "https://github.com/<org>/<chunk>/releases/download/<name>-v0.1.0/<name>-0.1.0.tar.gz",
  "sha256": "<sha>",
  "size": <bytes>,
  "loft": ">=2026.10.0",
  "api_compatible_with": "0.1.0",
  "data_compatible_with": "0.1.0",
  "subpath": "<name>",
  "deps": { ... the registry deps your loft.toml declares ... },
  "published": "<now ISO-8601>"
}

[publish] verified release <name>-v0.1.0 exists with asset <name>-0.1.0.tar.gz
[publish] next step: open registry PR with the entry above
```

`loft publish` auto-detects the chunk repo from `git remote
get-url origin`, verifies the GitHub release exists with the
expected asset, re-packages locally to compute the sha256 +
size (no chance of hash mismatch), and emits the
index.json-ready entry.

- **The compatibility levels are checked first.**  A package that has not declared its three
  levels ([LIBRARY_AUTHORING.md](LIBRARY_AUTHORING.md), "Declare your three compatibility
  levels first") is refused before the GitHub release is looked up, so the author learns it
  while the fix is still a commit, not after tagging and releasing.  The levels travel in the
  entry (`loft`, `api_compatible_with`, `data_compatible_with`), so a resolver reads a
  release's promises from the index without unpacking its tarball.
- **`deps` is read from `loft.toml` alone**, its registry dependencies only (a `path =` dep is
  left out).  An empty `deps` is a claim of "none", but in a multi-package repo it can mean
  "not stated here": such a repo keeps its registry deps out of `loft.toml` on purpose,
  because declared there they resolve from the registry instead of the `--lib` path.  So when
  the manifest declares none, `publish` reads the package's `src/*.loft` for a `use` of a
  package that is neither the package itself nor one of its own modules, and names each one
  it finds.  Copy `deps` from the package's earlier index entries before pasting
  then: an entry with empty deps installs a version that resolves none of them.
- **stdout is the entry, every note is on stderr.**  A script parses stdout as JSON, and JSON
  has no comments: a note between the members makes the whole entry unparseable, after the
  GitHub release has already been cut.  The first stderr line of the missing-deps note,
  `[publish] deps-incomplete: <a>, <b>`, is the machine-readable half —
  `registry_maintain.sh` reads it to reconcile `deps` against the previous entry; the rest is
  for whoever pastes by hand.

Flags:

- `--dry-run` — skip the GitHub-release verification (use
  when developing this loop locally).

### 4d. Open the registry PR

This is the route for an author who does not hold the signing key; our own
libraries publish through `registry_maintain.sh` (§ 4).  The recommended form
is a `submissions/<name>-<version>.json` staging file that never touches
`index.json` ([REGISTRY_SUBMIT.md § 4](REGISTRY_SUBMIT.md)); the direct edit
below is what the registry repo's own `SUBMITTING.md` still documents.  Either
way you sign nothing: a maintainer re-signs the index when folding it in, and
an `index.json` merged unsigned breaks every `loft install`.

To edit `index.json` directly, clone `loft-lang/registry`, paste the emitted
block into `index.json`, and open a PR:

```
$ git clone git@github.com:loft-lang/registry.git
$ cd registry
$ git checkout -b add-<name>-<version>
$ $EDITOR index.json   # paste the emitted entry
$ git commit -am "Add <name> <version>"
$ gh pr create --title "Add <name> <version>" --body "<rationale>"
```

The registry's CI runs three gates:

1. **Schema lint** — `index.json` validates against the
   schema.
2. **Tarball verify** — sha256 + size of the published
   tarball match what your PR claims.
3. **Reproducible-build re-check** — clones your source at
   the tag, runs `loft package`, compares the resulting
   sha256.  Catches "the GitHub release tarball is stale" +
   "the git tag was force-pushed" + supply-chain swaps.

Maintainer reviews + merges.  The new version is then live;
`loft install <name>` works.

If you're publishing a NEW package (no prior versions),
also add the package block above the versions:

```json
"<name>": {
  "description": "<one-liner>",
  "homepage": "https://github.com/<org>/<chunk>/tree/main/<name>",
  "categories": ["<category>"],
  "yanked": [],
  "versions": { ... your version block ... }
}
```

`loft publish` emits a commented-out stub for this — copy +
customize.

## 5. Maintain

**A library is healthy when it has no open branches, its `main` is green against the current
loft, and it builds with zero warnings.**  That is the bar `LIBRARY_BRANCHES.md` (generated)
and `scripts/revalidate_libs_local.sh` report against; a branch that never shipped is work
somebody still owes.

### 5a. Patch releases

For a `0.1.0` → `0.1.1` patch:

1. Bump `version` in `loft.toml`.
2. Commit + tag `<name>-v0.1.1`.
3. `loft package` + `gh release create <name>-v0.1.1 ...`.
4. Publish to the registry:
   - **Own (loft-lang family) lib:** run
     [`scripts/registry_maintain.sh`](../../scripts/registry_maintain.sh) from a
     `loft-lang/loft` checkout — it sees the new version as "stale", publishes it,
     signs, and pushes (review the diff at the prompt).  No manual PR.
   - **External lib:** `loft publish` + registry PR with the new block (under the
     same package, in `versions`).

The registry keeps all versions; old releases stay reachable
unless explicitly yanked.

### 5b. Yank a vulnerable version

When a CVE surfaces against a published version:

1. **Publish the fix first.**  Don't yank before the fixed
   version is available; that strands consumers.
2. Run `loft yank`:

   ```
   $ loft yank web@0.1.0 \
       --severity security_critical \
       --advisory GHSA-xxxx-yyyy-zzzz \
       --summary "TLS bypass in ws_client_connect" \
       --affected ">=0.1.0, <0.1.1" \
       --fixed-in "0.1.1"
   ```

3. The CLI emits two blocks:
   - **Edit 1**: typed `status` field for `index.json`'s
     affected version entry.
   - **Edit 2**: cross-referenced row for
     `advisories.json`'s `advisories[]` array.

4. Apply both edits to your local registry checkout, commit,
   open the PR:

   ```
   $ git checkout -b yank-web-0.1.0
   $ $EDITOR index.json advisories.json
   $ git commit -am 'yank: web 0.1.0 (GHSA-xxxx-yyyy-zzzz)'
   $ gh pr create --title 'yank: web 0.1.0' \
       --body "<advisory rationale + reference URLs>"
   ```

5. **Sign the feed.**  A client reads `advisories.json` only when `advisories.json.sig`
   verifies against the registry key, exactly as for `index.json`, so whoever holds the
   key signs both files after any edit:

   ```
   $ target/release/loft-keygen sign --in advisories.json \
       --key ~/.loft/trust-root/registry-signing-key.bin --out advisories.json.sig
   $ target/release/loft-keygen verify --in advisories.json --sig advisories.json.sig \
       --pub "$(cat ~/.loft/trust-root/registry-signing-key.pub)"
   ```

   The advisory alone already warns or refuses for every release in its `affected` range;
   the `index.json` status (Edit 1) is needed only to yank a release outright, and an
   index edit is signed with `scripts/registry-sign.sh`.

An advisory with no GHSA or CVE of its own takes the next `LOFT-<year>-<nnnn>` id, newest
first in the array.  Its `summary` is quoted mid-sentence in the install message, so it
ends without a full stop; name upstream CVEs in `references`.  Check one from a fresh home
before announcing it: `HOME=$(mktemp -d) loft install <pkg>@<affected version>` must warn
or refuse, naming the id.

Severity tiers — what installing a package release, and building or running a program that
loads it, does when an advisory names that release (@C167; one verdict for both,
`registry_advisories::assess`):

| Tier | Behaviour |
|---|---|
| `security_critical` | Refused: the install stops before fetching, a build is a compile error — naming the advisory and `loft install <pkg>@<fixed>`.  `LOFT_SECURITY_OVERRIDE=<id>[,<id>…]` lets it through with a warning. |
| `security_high` | Warning; refused like critical under `LOFT_STRICT_SECURITY=1` (CI gates). |
| `security_low` / `bug` | One-line warning.  A known hardware failure is a `bug` (or `security_high` if it can do damage). |
| `deprecated` | One-line note. |

The override is the way to keep running a vulnerable release while porting off it — security
fixes can break an API — and it names the advisory, so the choice is written down where it is
made.  Only a VERIFIED feed counts: a feed whose signature does not verify could refuse any
package or hide a refusal.  The install refreshes the cached feed when it is stale; a build or
run reads the cache and never fetches — except a build that ships (`--ship`), which refreshes
a stale cache before it reads it.

### 5c. Update the dep set

When a downstream consumer is on an old version that's been
patched:

```
$ loft update                 # refresh lockfile to latest in-range
$ loft update <pkg>           # scoped to one package
$ loft update --check         # CI gate: exit 1 if updates available
```

`loft update` auto-skips yanked versions via the same
`find_best_version` filter that picks installs.

### 5d. Re-sync the loft monorepo fixture (in-tree-tested libs only)

This step is **only** for libraries that the loft compiler's own
test-suite exercises through a pinned source mirror under
[`loft-lang/loft`](https://github.com/loft-lang/loft)'s
`tests/fixtures/libs/<pkg>/` — the dogfood libraries (`arguments`,
`graphics`, `gridmesh`, `shapes`, `imaging`, `game_protocol`, `web`,
`hex_world`, `time`, `assets`) — the list `scripts/sync-fixtures.sh`'s
`PINNED_REFS` owns.  A pure registry-only library has no fixture; skip to
§ 4d's registry PR and you're done.

The fixture is a **deliberate snapshot, not auto-latest** — so a
library change that affects the compiler tests is a reviewable commit in
the loft repo, never silent drift.  After the new tag exists in the
chunk repo (5a step 2):

1. In `loft-lang/loft`, bump the tag in `scripts/sync-fixtures.sh`'s
   `PINNED_REFS` table for your package
   (`graphics  graphics-v0.1.0` → `graphics  graphics-v0.1.1`).
2. Refresh the snapshot:
   ```
   $ scripts/sync-fixtures.sh            # clones the tag, copies <pkg>/ into the fixture
   ```
3. Run the suites the fixture feeds — at minimum `cargo test --release
   --test wrap` (interpreter) and any package-specific gold tests
   (e.g. `graphics_gold`) — to confirm the new snapshot still passes.
4. Commit the `PINNED_REFS` bump **and** the `tests/fixtures/libs/<pkg>/`
   diff together as one reviewable commit (per the branch policy: on a
   feature branch, PR to `main`).
5. The CI invariant `scripts/sync-fixtures.sh --check` (exit 1 on
   fixture-vs-tag drift) now passes for that package.

Why the fixture and not a registry install: zero network during `cargo
test`, reproducible across machines + CI, and it survives the eventual
removal of the in-monorepo `lib/<pkg>/` source.  Full rationale +
`PINNED_REFS` semantics live in the `scripts/sync-fixtures.sh` header.

### 5e. Fix a library bug — the clean dev-checkout flow

A library's source lives **only** in its chunk repo; loft consumes a pinned,
read-only **snapshot** under `tests/fixtures/libs/<pkg>/` (§ 5d).  So a library
fix never happens in the loft tree, and never by editing the fixture directly
(that's drift — `scripts/sync-fixtures.sh --check` fails).  This holds even when
a *language* change breaks the fixture: when @PLN22 removed flat-list
`use lib::a, b;`, `game_protocol`'s fixture stopped compiling — the right fix was
to re-release the lib (`game_protocol-v0.1.2`, grouped `use`) and bump the pin,
**not** to hand-patch the fixture to compile (that hides the drift and ships a
library whose own tests no longer build on current loft).  Work in the chunk
repo, **out of the loft tree**, so no stale artifacts accrue in loft:

1. **Issue home.** File / find the bug in the **chunk repo's** tracker
   (`loft-lang/loft-libs-<chunk>`), per
   [ISSUE_TRACKING.md § Convention](ISSUE_TRACKING.md) — so `Fixes #N` is
   same-repo and the `fixed-pending-merge` lifecycle works.  (A bug mis-filed in
   `loft-lang/loft` whose fix is library code gets re-homed there.)
2. **Checkout — out of tree, on the testbed** ([§ The testbed](LIBRARY_AUTHORING.md#the-testbed--a-library-tested-with-minimal-dependencies)):
   a worktree of the chunk repo's `origin/main` in a scratch directory *outside* the
   loft working tree, never the sibling checkout itself (another agent may be working
   there) and never `loft/lib/<pkg>/`.  The pre-extraction `lib/<pkg>/` layout is being removed;
   any leftover skeleton there (build cruft, no source, no `.git`) is **stale and
   should be deleted** — it only pollutes loft's `git status` and creates "is the
   source here?" ambiguity (the trap that hid `graphics/native/src/text.rs`
   during the @P340 / `@GH252` follow-up — the real source was in the fixture +
   chunk repo, never in `lib/graphics/`).
3. **Fix + test.** Edit the package source in the worktree and run the testbed's
   steps there: this tree's loft, the declared dependencies only, both backends with
   warnings denied.  The
   checkout shadows nothing in loft's tree and builds in its **own** `target/`.
4. **Tag + push.** Commit with `Fixes #N` (chunk-repo issue), tag
   `<pkg>-vX.Y.Z`, push.  The chunk repo's own apply/strip workflows label then
   close the issue on merge.
5. **Re-sync the loft fixture (§ 5d).** Bump `PINNED_REFS` + run
   `sync-fixtures.sh`, and commit the `tests/fixtures/libs/<pkg>/` diff in loft as
   **one reviewable commit** — separate from the issue close.  loft now tracks the
   fixed snapshot.
6. **Teardown.** `git worktree remove` the scratch worktree, then `loft cache prune` — it drops the
   generations this loft can no longer select and leaves the live one, so the next
   build does not start cold (`loft cache status` first if you want the figure).
   The loft tree is pristine; no stale artifacts remain.

The principle is the project's anti-stale-artifact rule ([GOALS_METHOD.md § The method
mirrors the goals](GOALS_METHOD.md#the-method-mirrors-the-goals)): one source of truth for where the code lives (the chunk
repo), isolated + disposable build artifacts (out-of-tree checkout, own
`target/`), and a clean teardown — so the shared medium (the build) can't drift
out of sync and lie.
