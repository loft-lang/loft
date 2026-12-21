<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Joining branches

How to bring another line's work into this branch without losing any of it: a rebase onto a
`main` that squash-merged your commits, or a join of a sibling checkout's branch.  Several
checkouts of this repo work in parallel and pick from one another, so a join is a routine
task.  Each rule below was measured on a join; the incidents are in
[DEVELOPMENT-history.md](DEVELOPMENT-history.md).  Why to stay close to `main` in the first
place: [DEVELOPMENT.md § Stay close to `main`](DEVELOPMENT.md#stay-close-to-main--rebase-rigorously).

## Contents
- [The script](#the-script)
- [Derived artefacts on a runner](#derived-artefacts-on-a-runner)
- [Does this tree already have that change?](#does-this-tree-already-have-that-change)
- [Rebasing onto a squash that carried your commits](#rebasing-onto-a-squash-that-carried-your-commits)
- [Joining a sibling checkout](#joining-a-sibling-checkout)
- [Merge resolutions](#merge-resolutions)
- [Resolving a conflict](#resolving-a-conflict)
- [Verifying a join](#verifying-a-join)

## The script

`scripts/join.py` is the mechanical half of this page; the judgment below stays yours.

```bash
scripts/join.py survey [SRC …]   # per source, per commit: pick NEW/PARTIAL, skip the rest
scripts/join.py apply            # cherry-pick source by source, `cargo check` after each
scripts/join.py rederive         # re-measure every derived artefact on the union (--commit)
scripts/join.py verify           # the cheap checks a gate or a PR stops on: pre-flight, clippy ×2,
                                 #   the hygiene tests, feature coverage, the PR's doc gate
scripts/join.py guards           # the tests/scripts guards the join brought in, both backends
scripts/join.py run [SRC …]      # all five, stopping at the first decision; then the gate
scripts/after.py join            # what the joined diff calls for and nothing more, timed:
                                 #   `make after-join`; `make after-fix` is the same after a fix
```

`scripts/after.py` is the bounded form of `rederive` + `verify` + `guards`: it reads the
changed files from git, runs only the steps they call for on the dev binary, prints each
step's reason and seconds, and reports what needs a release build or a runner as the
dispatch it needs (`--dispatch` sends them once the branch is pushed).  `--dry-run` shows
the plan.  A join runs no test binaries unless `--tests`: the gate runs them on the sha.

The survey needs the whole history: in a shallow clone (`.git/shallow` exists) the branch-off
points are lost and it fails on the root commit.  `git fetch --unshallow origin` first.  A squash
whose body is prose rather than a `* <subject>` list hides what it carried, so its commits read
as `NEW`/`PARTIAL`: survey against a base that merged those branches, or match subjects by hand.

A SRC is a ref or `name=<sha>`; with none, every `origin/*` branch that moved in the last two
days and has commits this tree lacks.  The survey classes each commit by the ladder below, in
this order: `DERIVED` (it touches only derived artefacts), `DUP` (an earlier source carries its
subject), `HERE` (its diff applies in reverse to this tree, file by file), `SUBJECT` (this
branch has a commit of that subject — a sibling's pick of our own work, resolved against its
tree), `SQUASHED` (a squash on the base lists it as a `* <subject>` line), `WIP` (a `wip` /
`fixup!` / `squash!` checkpoint the source ENDS on, left out while the rest is taken), `UNDONE-PAIR`
(a pending commit and a later one that exactly inverts it — the self-reverting run below, skipped
whole), else `NEW`, or `PARTIAL` when only some of its files are here.

Only that trailing run is left out.  A checkpoint with any commit after it is in the middle of
the branch and is classified like every other commit: the commits after it were written on top
of it, and joining them without it gives a tree no conflict reports when they touch other files
(`trailing_wip` in `scripts/join.py`).  The survey, and `run` again at its end, lists what it
left out under `LEFT OUT` with the command that takes it as well: `survey --take-wip <source>`,
once per source whose checkpoints are wanted.  `scripts/join.py skipped` prints each left-out
commit's full message and the files it changes (`--all`: every skipped commit).

A source NOT on the base (a pre-squash branch) is cut first at its **squash point**: the
newest of its commits that a squash on the base lists, read from every squash since the branch
left the base.  A squash of the branch itself carries its tree, so a commit up to that point is
in — `SQUASHED` when a squash lists it, `CARRIED` when it does not (a commit the squash's body
left out) — and the ladder classifies the commits after it.  A JOIN's squash carries only what
the join picked: it left the WIP checkpoints the source ended on out (an older join left the run
after one out too), below a squash point a later pick moved past them.  So a commit below the point
whose diff applies forward and not in reverse, or one that changes a file such a commit
changes, goes through the ladder as well, and its WIP checkpoints are left out there in plain
view.

The suite-backed checks of `verify` and `after.py` read the suite the tree PINS:
`scripts/suite_pin.py` keeps an explicit `LOFT_SUITE_DIR`, else takes `../loft-suite` when it is
at the pin, else a cached worktree at the pin (`loft-suite-pin` in the checkout's git directory) — so a sibling checkout on
another commit cannot hide a guard (index hygiene's "decision has no guard").

`HERE` is measured on this tree as it stands, so a commit that reads as here is picked all the
same when an earlier pending commit of its source changes one of its files.  A partial revert
is the case: this tree never had what it removes, and skipping it leaves the reverted change
in.  A commit that really is here comes out empty when picked, and `apply` drops it.

**Every step is bounded at twenty minutes**, and the bound is kept by not building what the
runner builds.  `rederive` re-measures the ratchets with the dev binary (the census counts
admissions, which no profile changes) and leaves every `ci` artefact to `derive.yml` unless
`--with-ci` is passed; `verify` runs its test rows in the dev profile and asks the optional
ratchet once (the pre-flight already does).  A release build of the crate is the cost that
breaks the bound, and every release-build check here is one the PR's gate repeats on the
exact sha: that gate is the release-build verdict.  The measurement that set the bound is in
[JOINING-history.md](JOINING-history.md).

`apply` resolves a conflict itself only in a derived artefact (either side, re-derived later)
and in an append-only changelog (both sides); a conflict in anything else STOPS with the file
named, and `apply` resumes after your `git cherry-pick --continue`.  `rederive` reads its list
from `scripts/derived_artefacts.json` — each artefact's paths, the inputs that make it stale,
its writer and its check — and refuses to re-pin a count that GREW beyond the growth each
source pinned on its own tree, naming the source or, for the `@FR-N-Shape` ratchet, the new
opaque shape tests.  One pass names every decision the cheap artefacts can and commits
nothing when any stopped; an artefact marked `"heavy": true` (the ownership drop gate) is
skipped once one has, since its cure is a code change that runs it again.  A new derived
artefact is one entry in that file.

## Derived artefacts on a runner

An artefact that is a pure function of the tree carries `"ci": true` in
`scripts/derived_artefacts.json`: the compiled stdlib, the target surface, the browser
bundle, the gallery's sprite pack, the feature shadow, the ignored-tests baseline and the
reference pages.
`.github/workflows/derive.yml` regenerates exactly those (`scripts/derive_ci.py`) and commits
the result back to the branch, so a checkout does not have to.  It runs one runner per `job`
the registry names (each `ci` entry carries its `job` and what it `needs` installed), in
parallel, and one commit job applies what each moved; so a new entry joins a job, and no
entry may read what another job writes.  A check runs only when its regen moved a file.  To
run it:

```bash
scripts/derive-ci.sh             # this branch: dispatch, wait, fast-forward onto the bot's commit
gh workflow run derive.yml --ref <branch>
git push origin HEAD:derive-probe   # before derive.yml is on main, or to try a change to it
```

The runner is the better writer for these: `make doc` there fetches every published package into a
clean cache.  Two steps cost a wasm build of the whole crate, and neither runs every time: the
browser bundle rebuilds only when its source stamp moved, and the target surface only when
`default/` (where builtins and ops are declared) differs from `main`.  The PR's `gallery` job
checks the surface on every change, so a surface that moved for another reason fails there.  Each step's seconds are in the run's log and its
job summary.  Dispatch it where the branch stops moving: after a join, and before opening a
PR.  It refuses `main`, and it never force-pushes; when the branch moved during the run, it
fails and asks for a new dispatch.  A ratchet (a `pin`, the census, the drop gate) never
carries `ci`: a moved count is a decision, so it stays with `join.py rederive`.

The falsification patch receipts follow the same route: a join does not stop on a receipt the
code moved under.  The nightly receipts run on `main` refreshes and re-scores the stale ones;
`scripts/derive-ci.sh --workflow receipts.yml` on a work branch commits them back
(GUARDS.md § The patch receipt).

## Does this tree already have that change?

Ancestry answers about COMMITS; a join asks about CHANGES, and the two diverge after the first
cherry-pick.  The ladder, cheapest first, none sufficient alone:

1. `git merge-base --is-ancestor <sha> HEAD` — blind after any pick.
2. `git show <sha> | git patch-id --stable`, compared on both sides — blind after a pick that
   RESOLVED a conflict, and blind against a SQUASH, whose one patch is the sum of its inputs.
3. Subject match — finds those, but cannot tell a rework from the original it replaced.
4. Grep the tree for the change's own new names — the only real test.

Run it as a table over the whole source branch before picking anything.  The commits you
already carry are usually a contiguous PREFIX, which turns a join into a range instead of one
decision per commit.  Verifying a peer's "missing" claim by re-running the peer's method can
only confirm it; change the instrument ([CODE.md § shell](CODE.md)).

**Against a pre-squash ref, rungs 1 and 2 invent work.**  `git cherry` reports every
constituent of the squash as missing.  The tell: `git merge-base --is-ancestor <squash> <ref>`
answers no.  What survives a squash is file content, so compare trees:
`git merge-tree --write-tree origin/main <branch>` against `origin/main^{tree}` — identical
means the branch is a no-op however many commits it is "ahead".  Where that conflicts, score
`git diff origin/main...<branch> --name-only` on the files missing from `main`, especially
under `tests/`.

**A fetch reporting `(forced update)` on a sibling's branch is often your own stale ref.**
After you rebase onto a squash-merged `main`, your remote-tracking refs still sit on the
pre-squash chain, so a peer's ordinary push arrives as a forced update.  A bare `git push`
cannot force; establish whose ref is stale before reporting overwritten work.

## Rebasing onto a squash that carried your commits

1. **Test "already upstream" BEFORE resolving a conflict.**  Patch-id dedup drops the commits
   the carrier left unchanged, but one it EDITED conflicts, and resolving it applies your
   version on top of the one already in `main` — duplicate definitions, a tree that does not
   compile.  Build the skip list from the squash's own body
   (`git show --format=%b -s <squash> | grep '^\* '`); subject matching there is approximate,
   so a build is still the verdict.
2. **A completed rebase is not a verified rebase.**  `git rebase` prints *Successfully rebased*
   on a tree that does not compile, and `git status` is clean.  Build, and re-run the change's
   own probes, between the rebase and the push.
3. **Where both sides touched one region, keep `main`'s side** — it is almost always the later
   state of the same work.  Keep both sides only in append-only files such as `CHANGELOG.md`,
   where the two sides are independent entries.

## Joining a sibling checkout

- **Join a source only when it has something finished.**  Take the sha its agent reports as a
  finished slice, never the running tip: a tip that is still moving gets joined again and
  again, each time with its own conflict and probe pass.  The sibling agents join each other's
  work themselves, so an early join adds nothing.
- **Build after EACH source, not once at the end.**  A join can hold a defect neither branch
  could see: one gives an enum a new variant and makes every reader handle it, the other adds
  a reader, and only the union fails to compile.  `cargo check --all-targets` between sources
  names the source that caused it.
- **Skip a source's self-reverting run whole.**  A revert written against the source's tree,
  replayed onto a tree that closed the same issue another way, deletes the JOINING branch's
  fix.  The test: `git diff <commit-before-the-run> <revert>` is empty.  Run it before choosing
  a range, and cut the range around the run.
- **New commits from a source are a new join.**  Commits taken after a join that passed the
  gate need the gate again, not only a build, a ratchet and a bundle stamp.

## Merge resolutions

`apply` picks commits and never a merge, so what a merge's own resolution added — the lines
`git show --remerge-diff <merge>` shows beyond the automatic merge — reaches the joined tree only
when some picked commit also carries it.  Once every source is picked, `apply` asks each
skipped merge whether its resolution added a line the source's tip still holds and the joined
tree lacks (derived files left out: `rederive` measures them), and STOPS naming the file and
the first line.  Carry those lines by hand in a commit of their own, then run `apply` again.
The check runs after the picks, not in the survey, because a line a merge chose from the
source's own side arrives with a later pick: asked earlier, it would read as lost.

## Resolving a conflict

- **`git checkout --theirs <file>` takes the WHOLE file, not the conflicted hunk.**  Every
  other change your side made to that file is reverted with it, and the result reads as a
  resolution.  Resolve a source file by editing the markers and keeping both halves; use
  `--ours`/`--theirs` only on generated artefacts, which you then regenerate.  The tell: a diff
  far larger than the conflict was.
- **A number both sides changed is a MEASUREMENT, not a merge.**  An audit row or a site census
  holds two true numbers, and neither is the merged tree's.  Resolve to either side to unblock,
  keep a list, and re-run every instrument once at the end in one commit, so the baseline in
  the diff is the receipt: `scripts/join.py rederive` runs every artefact in
  `scripts/derived_artefacts.json`, and `scripts/join.py verify` the checks beside them.
- **`git show --cc` cannot audit a join.**  A combined diff prints only lines that differ from
  BOTH parents, so a conflict resolved by taking one side wholesale — the commonest resolution
  — appears nowhere in it.  Recompute the merge instead: `git merge-tree --write-tree <p1> <p2>`
  names every conflicted file and writes both sides' markers; check each resolution against
  `git show <parent>:<file>`.  A conflicted file that IS in the `--cc` output was edited by
  hand; one that is NOT was chosen silently and is the one to read.  A derived artefact has no
  side to choose: re-derive it.

## Verifying a join

`make ci` is not the whole verification.  A join of store-lifetime or codegen work also needs:

- the `LOFT_POISON` / `LOFT_VERIFY_STACK` sweeps ([CI_BUDGET.md](CI_BUDGET.md));
- the shipped libraries ([REVALIDATE_LIBS.md](REVALIDATE_LIBS.md));
- the debug-assertions variant, where a `cfg(debug_assertions)` item that only one side's
  types reach fails to compile:
  `RUSTFLAGS='-C debug-assertions=on' cargo build --release --target-dir target/dbgassert --lib`;
- `scripts/feature_coverage.sh --check` and `make optional-ratchet`.
