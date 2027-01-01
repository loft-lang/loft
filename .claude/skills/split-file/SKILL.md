---
name: split-file
description: >-
  Split one over-bar source file in the loft repo into files that each hold ONE
  subject, or carve the small subjects out of a file that is mostly one. Use it for the
  release checklist's M-file-split row (the pick from `make file-sizes ARGS="--pick 2"`,
  one or two files per monthly release), for the WEEKLY split of a Rust file past the
  5000-line ceiling (`--pick 1 --ceiling 5000`), for a `.loft` source the moment it passes
  that ceiling (the doc_hygiene guard fails the PR — split it on the spot, the callers
  qualifying `<part>::name`), and when asked to "split", "break up" or "carve out" a file.
  A file a split would harm is marked `@no-split: <why>` in its header instead (in a
  generated file's GENERATOR). The result is always a PURE MOVE in its own
  commit: no signature, behaviour or comment changes. Not for refactoring — a long function
  found on the way is split only if the split is itself a move; otherwise it keeps or
  gains a `#[expect(clippy::too_many_lines, reason = …)]` and the finding becomes an
  issue.
user-invocable: true
---

# Split a file

The rules are CODE.md § Functions (function length) and RELEASE.md § File split per
release (the beat, the pick, the payoff check).  This skill is the judgment part: where
the seams are.

## Start from the pick

```bash
make file-sizes ARGS="--pick 2"        # this release's files, with the seams the script can see
make file-sizes ARGS="--all"           # every file over the bar
```

Take the top pick (the owner may name another).  **One file per commit** — it may ride in a
release branch's PR, but never in a commit with anything else.

## Two modes

**split** — the whole file.  Output is `path/<name>/` (or sibling files) with one file per
subject, the original keeping the type definition(s), shared private helpers, and a module
header that lists the parts and what each holds.

**carve** — the file is mostly one subject with small ones beside it: move the small ones
out and stop.  Same rules, same pure-move commit.  A move never shares a commit with a
behaviour change.

## Find the seams

Where a file splits depends on what it is about, so there is no fixed rule — these are
heuristics for reading this file's subject, not a procedure:

1. List the fns and what each one touches: the `self` fields it reads, the types in its
   signature, the fns it calls.  `--pick` prints a first grouping; refine it.
2. A subject is a cluster that reads the same fields and calls each other more than it
   calls out.  Name it by what it does for a caller (`lookup`, `declare`, `lifetime`),
   never by when it was written or which plan added it.
3. Where a formal doc already names the parts (`formal/rewrites.md` for `hoist.rs`, the
   grammar for `parser/`), those names are usually the right seam — the docs and the tree
   should agree.

**Never cut through a circle.**  The parts form a hierarchy: a part `use`s only parts below it, and
no two files `use` each other, directly or through others.  So functions that call each other
in a circle stay in one file.  Where such a circle is larger than a file may be, first find the few
functions the others call back (`expression` in a parser), keep those in the file at the top, and
let the parts below get them handed as a function value.  That is no pure move: it is a change of
its own, made and checked before the split.  After a split of `.loft` files look at the `use`
lines of each part: a line back to the file it came from means the cut is wrong.

Two or more clusters of comparable size → split.  One cluster is the file and the rest is
small → carve the small ones out and stop; a file that is one long subject is a long
chapter, not a defect.

## The move

- `impl X` blocks can be spread over files: each part gets its own `impl X { … }`.
  Helpers used by more than one part stay in the original with `pub(super)`; a helper used
  by one part moves with it.
- Every part starts with the copyright line and a one-paragraph header saying what the
  part is for (DOC_QUALITY: why to use it, not why it was written).  Add `mod` lines to
  the original.
- Change **nothing else**: not a signature, not a `pub`, not a comment, not a name.  A
  long function you pass is left as it is, or gains
  `#[expect(clippy::too_many_lines, reason = "…")]` with a reason a reader can check.  The
  one allowed exception: an `inherited` reason on a function you move must be replaced —
  split it (if that is a move too) or write the real reason.  Anything else you notice becomes an issue, not a diff.
- `rustfmt` runs; nothing is hand-formatted.

## Prove it

`<base>` is the commit the split started from.  `git add -N` the new part files first: an
untracked file is invisible to `git diff`, so every moved line would read as a removal
with no twin.

```bash
git diff -M --color-moved=dimmed-zebra <base>   # read it: moved lines dim, the rest stand out
# non-move lines — a line removed with no identical added twin, or the reverse (indent ignored):
diff <(git diff -U0 <base> | grep '^-[^-]' | cut -c2- | sed 's/^[[:space:]]*//' | sort) \
     <(git diff -U0 <base> | grep '^+[^+]' | cut -c2- | sed 's/^[[:space:]]*//' | sort) | grep -c '^[<>]'
scripts/ci-run.sh start                         # the full gate, both clippy legs
make file-sizes ARGS="--all"                    # the source shrank, no part is over the bar
make docs-lint-baseline                         # moved doc comments shift the baseline: re-pin it
python3 scripts/decisions.py check              # a decision whose site names a moved fn by file: re-locate it
scripts/receipts_after_split.py <orig> <part>…  # patch receipts naming the original: re-place each hunk
                                                #   where its code moved, regenerate; re-score the ones it lists
```

A plain `grep -c '^[+-]'` over the diff counts every moved line twice and says nothing.  If
the non-move count is more than the `mod` lines and part headers account for, something
changed that should not have; find it and undo it with the inverse edit.

## When to make it — inside a PR the owner has asked for

A split is no reason to open a PR (owner).  Left on a branch, though, it keeps every sibling that
edits the file conflicting until it is on `main`.  So make it as the last step before a PR the
owner has asked for opens, over the active branches already joined there; `scripts/join.py survey`
names a branch that still touches the file (RELEASE.md § File split).

## The commit

Subject `split <file> into N parts` or `carve <subject> out of <file>`; body is the parts and
one line each on what they hold.  Nothing else in the commit — it may travel in the release
branch's PR beside other work, including the re-pinned docs-lint baseline.  Tick the row
with the commit now and add the PR link at pre-tag, once the owner has opened the PR:
`scripts/release-checklist.py --done M-file-split --note "<commit> in <PR link>; pick at <sha>; non-move count <n>; gate <PASSED sha>"`
— a tick note says what ran, on which commit, and what it answered (RELEASE.md).
