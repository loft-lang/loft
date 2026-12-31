#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# Run a guard against the tree it was written to catch, and say which CHANNEL saw the
# difference.
#
#   scripts/falsify.sh tests/scripts/<guard>.loft <control-ref>
#
# A guard that passes on the build it was written for proves nothing, and the ways that
# happens are not exotic — four turned up in one afternoon (QUALITY-history.md § B6m): the wrong
# ENTRY POINT (a `main`-less guard under `--interpret` runs no assertion; a `main`-ful one
# under `--tests` runs the helpers), a success marker the error report ECHOES, a leak gate
# that is monotone so an over-free reads as an improvement, and a cell whose shape never
# reaches the code path it was written for.
#
# So this does not ask "does it pass now".  It builds `<control-ref>`, runs the guard THERE
# and HERE through the entry point the corpus runner would pick, and compares six channels
# separately — exit code, assertion failures, leaked stores, panic, stack-store free refusals
# (`BUG (#306)`), and the guard's own `@EXPECT_ERROR` declarations.  The verdict names the
# channel that moved, which is the fact a bare pass/fail hides.
#
# A guard need only move ONE channel on ONE backend.  A backend-divergence guard cannot move
# both by construction, so an inert side is reported as expected rather than counted against
# it; what the gate is for is a guard that moves nothing anywhere (loft#1224).
#
# The control build is cached per ref under the scratch root, so a second guard against the
# same ref costs nothing.
#
# `--installed` takes the INSTALLED loft as the control instead of building one: the binary
# `make install-main` put on PATH, whose `share/loft/SOURCE` names the commit it was built
# from.  Every bug fixed on a branch exists on main (CLAUDE.md § Bug-filing policy), so while
# the fix is unmerged that one install is the control for every guard on the branch, and a
# check costs the guard's run and nothing else.  Score before the branch is joined: once main
# holds the fix, the installed build passes too and the guard reads INERT.
#
# ⚠ THE LEAK CHANNEL NEEDS ITS SWITCH.  A `main`-ful run under `--interpret` prints "stores not
# freed at program exit" by itself; `--tests` — the `main`-less guard, the standard form —
# checks each test's stores only under `LOFT_LEAK_CHECK=1` and then fails the test with "store(s)
# not freed at exit", which the suite runner arms for every cell.  So arm it the same way
# (`LOFT_LEAK_CHECK=1 make falsify …`); it is passed through like the arena instruments.
# Unarmed, a guard written to catch a LEAK reads `leak none` on both trees and is recorded
# INERT, i.e. mislabelled a lock (QUALITY-history.md B6p).
#
# ⚠ A SECOND CHANNEL IS BLIND, for the mirror-image reason.  `expect_channel` counts only
# `@EXPECT_ERROR` / `@EXPECT_FAIL`, and `entry_modes` routes only those two to `--tests`.  A
# guard whose subject is a WARNING declares `@EXPECT_WARNING` and, if it also has a `main`
# (which a leak or value guard wants), gets a direct run — where nothing matches warnings at
# all.  Both trees then read `expect -` and the guard is reported INERT however loudly it
# fires.  Measured 2026-09-06 on `a-payload-binding-warns-when-its-subject-is-given-another-\
# variant.loft`: INERT here, 0 -> 2 reports by hand.  Such a guard declares
# `// @falsify-entry: tests`: under `--tests` an expected warning that never fires, and a
# warning nothing claims under an armed `LOFT_DENY_WARNINGS=1`, each fail the run.
set -uo pipefail

usage() {
  echo "usage: scripts/falsify.sh <guard.loft> <control-ref>" >&2
  echo "       scripts/falsify.sh <guard.loft> --patch <file>  # control = HEAD + the patch" >&2
  echo "       scripts/falsify.sh <guard.loft> --installed [<loft>]  # control = the installed build" >&2
  echo "       scripts/falsify.sh --bulk <listfile>   # <guard>TAB<control-ref> per line" >&2
  echo "       scripts/falsify.sh --self-test         # the scorer's own parsing, on this machine's tools" >&2
  exit 2
}
BULK=""
SELF_TEST=""
REF=""
PATCHFILE=""
PATCH_ABS=""
INSTALLED_BIN=""
if [ "${1:-}" = "--self-test" ]; then
  SELF_TEST=1
elif [ "${1:-}" = "--bulk" ]; then
  [ $# -eq 2 ] || usage
  BULK="$2"; [ -f "$BULK" ] || { echo "no such list: $BULK" >&2; exit 2; }
elif [ "${2:-}" = "--installed" ]; then
  [ $# -eq 2 ] || [ $# -eq 3 ] || usage
  GUARD="$1"; INSTALLED_BIN="${3:-$(command -v loft || true)}"
  [ -f "$GUARD" ] || { echo "no such guard: $GUARD" >&2; exit 2; }
  [ -n "$INSTALLED_BIN" ] && [ -x "$INSTALLED_BIN" ] || {
    echo "no installed loft to use as the control — run: make install-main" >&2; exit 2; }
elif [ "${2:-}" = "--patch" ]; then
  # The control as a PATCH rather than a ref, for a guard whose control commit no longer
  # exists anywhere.  The patch reintroduces the defect on top of HEAD, so the receipt carries
  # the defect itself instead of a pointer to a build that once had it — nothing outside the
  # file has to survive for it to be re-run.
  [ $# -eq 3 ] || usage
  GUARD="$1"; PATCHFILE="$3"
  [ -f "$GUARD" ] || { echo "no such guard: $GUARD" >&2; exit 2; }
  [ -f "$PATCHFILE" ] || { echo "no such patch: $PATCHFILE" >&2; exit 2; }
  PATCH_ABS="$(cd "$(dirname "$PATCHFILE")" && pwd)/$(basename "$PATCHFILE")"
else
  [ $# -eq 2 ] || usage
  GUARD="$1"; REF="$2"
  [ -f "$GUARD" ] || { echo "no such guard: $GUARD" >&2; exit 2; }
fi

# A receipt armed for the retired rustc writer cannot be scored any more: it says so, rather
# than scoring the guard on the C leg it was never falsified on.
if [ "${FALSIFY_NATIVE:-c}" = rust ]; then
  echo "falsify: FALSIFY_NATIVE=rust names the rustc writer, which is gone; falsify the guard" >&2
  echo "  on the C leg or the interpreter and drop FALSIFY_NATIVE from its ARMED: label" >&2
  exit 2
fi

ROOT=$(git rev-parse --show-toplevel)
# On DISK, never in TMPDIR: a control plus the HERE build is a full debug `target/` each
# (~2 GB), and `/tmp` is a RAM tmpfs on many Linux boxes — one run filled a 7.5 GB one, and
# the build then failed as "this tree does not build" before the LRU below could run.
CACHE="${LOFT_FALSIFY_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/loft-falsify}"
# The guard as one path both trees can read: as given when it is absolute (a scratch copy, a
# sibling suite's cell), else under this checkout.  Prefixing the checkout to an absolute path
# named a file that does not exist; both trees then exited 1 on it, the guard scored INERT, and
# the run had spent its whole HERE build first.  Checked here, before anything is built.
GUARD_PATH=""
if [ -n "${GUARD:-}" ]; then
  case "$GUARD" in /*) GUARD_PATH="$GUARD" ;; *) GUARD_PATH="$ROOT/$GUARD" ;; esac
  [ -f "$GUARD_PATH" ] || { echo "no such guard: $GUARD_PATH" >&2; exit 2; }
fi

# Resolve a control ref to a commit, reaching into `refs/pull/*/head` when the clone does not
# already hold it.
#
# A control names the build a guard was written to catch, which is a commit on the branch that
# fixed it — and a squash-merge keeps none of those: the PR lands as ONE commit, so `main` never
# held the original and no branch points at it afterwards.  The object is usually still on the
# remote under the PR's own head, a namespace `git clone` and `git fetch` both skip by default,
# so the ref is missing HERE rather than missing everywhere.  Fetch that namespace once, on the
# first miss only, and retry.
#
# ⚠ This RECOVERS a control; it does not make one durable.  `refs/pull/*` is a GitHub
# convention with no retention contract, so a mirror, a host migration or a policy change drops
# every control that depends on it — and the receipts it cannot reach are already unreachable
# for everyone, not just here.  Measured 2026-09-09 across the 359 guards on `main` that carry a
# control sha: 11 resolve from `main`, 25 from another branch, 199 ONLY from a PR ref, and 124
# from no public ref at all.  So this answers about two thirds of the corpus and cannot answer
# the rest; a receipt whose control no longer exists needs a different FORM rather than a better
# lookup — GUARDS.md § What a receipt owes its next reader.
#
# Resolvability is also a property of the CHECKOUT, not of the guard: two clones disagree about
# whether the same receipt is checkable, because each keeps whichever loose objects its own gc
# spared.  Nothing in the file says which side you are on, which is why a miss here reports the
# ref rather than failing silently.
PR_REFS_FETCHED=0
RESOLVED_SHA=""
# The answer comes back in RESOLVED_SHA rather than on stdout so that the once-only fetch latch
# actually latches.  Read through `sha=$(resolve_control …)` the whole function runs in a
# SUBSHELL, where `PR_REFS_FETCHED=1` dies with it — every unresolvable control in a bulk sweep
# then re-fetches the entire PR namespace, once per ref, and the latch reads as working because
# a single call cannot show it failing.
resolve_control() {   # <ref>; sets RESOLVED_SHA; non-zero when the control is unreachable
  local ref="$1"
  # `git rev-parse --verify --quiet` is the form that stays SILENT on a miss.  Plain
  # `git rev-parse "$ref^{commit}"` exits non-zero but still ECHOES its own argument, so a
  # caller testing the output for emptiness reads a missing object as a resolved one.
  if RESOLVED_SHA=$(git rev-parse --verify --quiet "${ref}^{commit}"); then return 0; fi
  if [ "$PR_REFS_FETCHED" -eq 0 ]; then
    PR_REFS_FETCHED=1
    echo "control $ref is not in this clone — fetching refs/pull/*/head …" >&2
    git fetch origin 'refs/pull/*/head:refs/pull/*/head' --quiet >/dev/null 2>&1 </dev/null || true
  fi
  RESOLVED_SHA=$(git rev-parse --verify --quiet "${ref}^{commit}") || { RESOLVED_SHA=""; return 1; }
  echo "control $ref recovered from a PR ref — it is on no branch, so this receipt depends on" >&2
  echo "  GitHub retaining refs/pull/*; it is not durable.  GUARDS.md § The patch receipt." >&2
  return 0
}
if [ -n "$PATCHFILE" ]; then
  # The control is HEAD + the patch, so its cache is keyed on BOTH: the patch's content (an
  # edited patch rebuilds) and the commit it is applied to (a rebase, merge or new commit
  # rebuilds — keyed on the content alone, an unchanged patch re-used the control of a tree
  # the branch had left, and scored the guard against semantics HEAD no longer has).
  SHA="patch-$(git hash-object "$PATCHFILE" | cut -c1-12)-$(git rev-parse --short=12 HEAD)"
  WT="$CACHE/$SHA"; TGT="$CACHE/$SHA-target"
  # LOFT_FALSIFY_ONE_CONTROL=1: every patch control of this checkout is built in ONE worktree
  # and ONE target directory, reset to HEAD and re-patched each run.  A control then differs
  # from the last one by a patch, so cargo recompiles the loft crate alone, incrementally,
  # instead of building the whole dependency tree into a fresh directory per receipt.  For a
  # caller that scores receipts one after another (`receipts_ci.py`): two runs at once would
  # build over each other's control, so a hand run keeps the per-patch directory.
  if [ "${LOFT_FALSIFY_ONE_CONTROL:-0}" = "1" ]; then
    ONE_KEY=$(printf '%s' "$ROOT" | sha256sum | cut -c1-12)
    WT="$CACHE/patch-control-$ONE_KEY"; TGT="$CACHE/patch-control-$ONE_KEY-target"
  fi
elif [ -n "$INSTALLED_BIN" ]; then
  # The installed build is a control only when we know which commit it is: `make install`
  # writes `<prefix>/share/loft/SOURCE` ("<sha> clean|dirty").  A dirty install is a build of
  # no commit, so its receipt could name nothing anyone can rebuild.
  bin_real=$(readlink -f "$INSTALLED_BIN" 2>/dev/null || echo "$INSTALLED_BIN")
  src_file="$(dirname "$(dirname "$bin_real")")/share/loft/SOURCE"
  isha=""; istate=""
  [ -r "$src_file" ] && read -r isha istate < "$src_file"
  if [ -z "$isha" ]; then
    echo "$INSTALLED_BIN does not say which commit it was built from (no $src_file)." >&2
    echo "  Install it with: make install-main" >&2
    exit 2
  fi
  if [ "$istate" != clean ]; then
    echo "$INSTALLED_BIN was built from a tree with uncommitted changes, so it is no commit's" >&2
    echo "  build.  Reinstall from a clean tree: make install-main" >&2
    exit 2
  fi
  resolve_control "$isha" || { echo "the installed build's commit $isha is not in this clone" >&2; exit 2; }
  SHA=$(git rev-parse --short "$RESOLVED_SHA")
  WT="$CACHE/installed-wt"; TGT=""
  echo "control: the installed loft ($INSTALLED_BIN), built from $SHA" >&2
  main_sha=$(git rev-parse --verify -q origin/main 2>/dev/null || true)
  if [ -n "$main_sha" ] && [ "$main_sha" != "$RESOLVED_SHA" ]; then
    echo "  note: origin/main is $(git rev-parse --short "$main_sha") — make install-main refreshes it" >&2
  fi
  if ! git merge-base --is-ancestor "$RESOLVED_SHA" HEAD; then
    echo "  note: $SHA is not an ancestor of this tree, so the two sides also differ by commits" >&2
    echo "  this branch lacks; rebase onto it, or read a moved channel with that in mind" >&2
  fi
elif [ -z "$BULK" ] && [ -z "$SELF_TEST" ]; then
  resolve_control "$REF" || {
    echo "unknown ref: $REF" >&2
    echo "  The control is on no branch of this remote and under no refs/pull/*/head, so NO" >&2
    echo "  clone can build it — this receipt records a falsification nobody can re-run." >&2
    echo "  Re-falsify the guard against a control that still exists, or record the" >&2
    echo "  reintroducing patch instead of a ref: GUARDS.md § The patch receipt." >&2
    exit 2; }
  SHA=$(git rev-parse --short "$RESOLVED_SHA")
  WT="$CACHE/$SHA"; TGT="$CACHE/$SHA-target"
fi

# ⚠ TEMPORARY, and it should come out: every `--path` below carries a TRAILING SLASH because
# `run_tests` builds the stdlib directory as `default_dir.to_string() + "default"` — a join
# with no separator, so `--path /tree` looks for `/treedefault` and says "cannot load default
# library".  That exit 1 reads as a difference and scored every `main`-less guard as falsified
# by the TREE rather than by the invocation; the first sweep over the corpus lost a quarter of
# its verdicts to it.
#
# This is a caller compensating for a contract defect, which is the kind of thing that outlives
# the memory of why it is here.  It is loft#1112 — delete the slashes when that lands.
#
# The corpus runner (`tests/wrap.rs::run_test`) runs `main` when the file HAS one and every
# zero-parameter function otherwise.  Picking the wrong one is the failure this tool exists
# to stop, so it is derived from the file rather than passed in.
entry_modes() { # <guard> ; sets MODE_I / MODE_N
  # An ANNOTATION-SCORED guard is run THROUGH THE SUITE, whatever its entry point, because the
  # suite is the only thing that peels the file the way its annotations are written to be read.
  #
  # loft#1224 ran these as a plain program instead, reasoning that a direct run PRINTS the
  # diagnostic while `--tests` consumes it, so only the direct run's output carries the thing
  # being compared.  The premise is true and the conclusion does not follow, because a direct
  # run does not see the whole FILE: `Parser::parse` runs pass 2 only when pass 1 finished
  # clean, so ONE pass-1 refusal silences every pass-2 diagnostic in the file, and a mixed guard
  # scored `expect 1/5` with all five cells matching (loft#1253).  The suite has peeled that
  # since loft#1242 — it attributes each error to its enclosing function, blanks that cell and
  # re-parses, checking the UNION of every round.
  #
  # And `--tests` is COMPARABLE after all, on the channel that was thought unusable: a file
  # whose declared errors all occur exits 0, one with an unmatched declaration exits 1.
  # Measured on both guard shapes — the mixed one reads 0 -> 0 (genuinely INERT, which the
  # direct run reported as a misleading `1/5` on both trees) and an all-pass-2 one reads 1 -> 0.
  # The compiled leg is the C backend, the one compiled backend (`@C170`).
  local nat=--native-c
  # `// @falsify-entry: tests` puts a guard with a `main` under `--tests` too: a guard whose
  # subject is a diagnostic (an `@EXPECT_WARNING`, or a warning `LOFT_DENY_WARNINGS` gates)
  # moves the exit code only there, as a direct run reads neither.
  if grep -qE '@EXPECT_ERROR|@EXPECT_FAIL|^// @falsify-entry: tests' "$1"; then
    MODE_I=(--tests); MODE_N=(--tests "$nat")
  elif grep -qE '^[[:space:]]*fn main[[:space:]]*\(' "$1"; then
    MODE_I=(--interpret); MODE_N=("$nat")
  else
    MODE_I=(--tests); MODE_N=(--tests "$nat")
  fi
  # A guard of a rewrite that a build shipping the live tier never makes (an IR-phase rewrite,
  # `@FR-R-Apart`) names the release tier, or its native side runs code the defect is not in.
  if grep -qE '^// @falsify-tier: ship' "$1"; then
    MODE_N=(--ship)
  fi
}
[ -n "$BULK$SELF_TEST" ] || entry_modes "$GUARD_PATH"

# Every build here goes through this, and every build takes its target directory's LOCK.
#
# Two falsify runs are two cargo processes, and the target dirs are SHARED between runs by
# design — the HERE build (this checkout's `target/`, or `head-target-<checkout>` beside a running
# gate) serves both the bulk and single paths, and a control
# is cached per ref so a second guard against the same ref costs nothing.  That sharing is worth
# keeping; two concurrent writers into one of them is not.  Cargo does not serialise itself
# across processes, and what comes out is a partial or stale binary whose verdicts read as
# FINDINGS rather than as breakage: measured 2026-09-09, an overlapping bulk sweep and single
# run produced `this tree does not build` on a tree `cargo check` builds fine, a backend
# reported INERT with its `here` column unclean — indistinguishable from a native regression
# against a green suite — and an `exit 127`, a missing binary, in a bulk row.  Run serially
# afterwards, all three guards reproduced their receipts exactly.
#
# So a run arriving mid-build WAITS for the finished binary instead of racing it.  The lock is
# per target directory and held only across the one cargo invocation, so runs against different
# refs still proceed in parallel and nothing nests.
# `flock(1)` is a Linux tool; macOS ships without it.  The lock exists to serialise
# CONCURRENT sweeps writing one shared target dir — on a box without the tool a run
# proceeds unlocked rather than not at all, and the concurrency hazard it leaves open is
# the one the comment above describes: do not run two sweeps at once there.
have_flock() { command -v flock >/dev/null 2>&1; }
# One cargo invocation in <dir>, writing <target-dir>, under that directory's lock.
locked_cargo() { # <dir> <target-dir> <cargo subcommand> <its arguments…>
  local dir="$1" tgt="$2" sub="$3"; shift 3
  mkdir -p "$(dirname "$tgt")"
  # The checkout's own `target/` keeps its lock INSIDE it: beside it is the work tree.
  local lock="$tgt.lock"
  [ "$tgt" = "$ROOT/target" ] && mkdir -p "$tgt" && lock="$tgt/.falsify.lock"
  if have_flock; then
    ( flock 9 || exit 1
      cd "$dir" && "$ROOT/scripts/cargo_turn.py" run -- cargo "$sub" --target-dir "$tgt" "$@" >/dev/null 2>&1
    ) 9>"$lock"
  else
    ( cd "$dir" && "$ROOT/scripts/cargo_turn.py" run -- cargo "$sub" --target-dir "$tgt" "$@" >/dev/null 2>&1 )
  fi
}

# A receipt may carry a hunk of retired source (tests/falsified_retired_paths.txt: the
# generated compiled stdlib, the rustc writer): `git apply` leaves those hunks out, as
# `receipts_ci.py` does.
RETIRED_EXCLUDES=()
RETIRED_PATHSPECS=()
while IFS= read -r line; do
  case "$line" in ''|'#'*) continue ;; esac
  RETIRED_EXCLUDES+=("--exclude=$line")
  RETIRED_PATHSPECS+=(":(exclude)$line")
done < "$(cd "$(dirname "$0")/.." && pwd)/tests/falsified_retired_paths.txt"

# `timeout(1)` is coreutils; macOS ships without it (and often without `gtimeout`).  Fall
# back to loft's own `LOFT_TIMEOUT` watchdog alone — weaker (a hang OUTSIDE the runtime's
# reach is not killed) but the alternative was every row scoring `exit 127`, command not
# found, on both trees.  The wrapper keeps the Linux call shape: `bound -k 5 <secs> cmd…`.
if command -v timeout >/dev/null 2>&1; then
  bound() { timeout "$@"; }
elif command -v gtimeout >/dev/null 2>&1; then
  bound() { gtimeout "$@"; }
else
  bound() { shift 3; "$@"; }
fi

build() { # <dir> <target-dir> -> path to binary
  # `--lib` as well: the native leg links `<target>/debug/libloft.rlib`, which `--bin` alone
  # never refreshes — so a plant in the RUNTIME (src/database, src/store.rs) reached the
  # interpreter leg and not the native one, and a native-only runtime defect scored INERT.
  locked_cargo "$1" "$2" build --bin loft || return 1
  echo "$2/debug/loft"
}

# Six channels, read apart.  A guard scored on one of them can be silent on the others,
# and which one moved is the thing worth printing.
#
# The REFUSAL channel is here because `tests/wrap.rs` Part A2 already fails a corpus file on
# it and this script did not read it — so a guard for an ownership defect that moves only
# that channel scored INERT while `make ci` would have failed on the control.  Two
# consecutive rule-led walks (@FR-L-Null, @FR-O-Proxy) had to measure it by hand.  A
# `BUG (#306)` line means a whole-store free aimed at the eval-stack store that only the
# allocator's guard stopped, and the guard keeps the store alive — which is exactly why
# values, exit code and the leak report can all stay put while it fires.
#
# The EXPECT channel is the same lesson one guard-kind over: an annotation-scored file's
# channel is the diagnostic it declared, and reading only the five above scored it INERT
# whatever it did (loft#1224).

# What the SUITE made of a guard's own `@EXPECT_ERROR` / `@EXPECT_FAIL` declarations —
# "<matched>/<declared>" when it accepted them all, "FAIL/<declared>" when it did not, or "-"
# when the file declares none.
#
# Read off the suite's verdict rather than counted here, and that is the whole of loft#1253's
# fix.  Counting matches in a DIRECT run's output looks equivalent and is not: one pass-1
# refusal silences every pass-2 diagnostic in the file, so a mixed guard scored `1/5` with all
# five cells matching — a number not merely incomplete but readable as its own opposite, which
# sends a reviewer to repair four cells that were never broken.  The suite peels (loft#1242) and
# already knows the answer; asking it is both correct and less code than re-deriving it.
#
# Deliberately NOT a partial count on failure.  The suite reports the file, not the cell, so a
# fraction here would be a guess in exactly the position where a guessed fraction did the
# damage.  `FAIL/6 -> 6/6` says what moved without inventing which cells did.
expect_channel() { # <guard-path> <output> -> "<matched>/<declared>" | "FAIL/<declared>" | "-"
  local file="$1" out="$2" declared matched
  # `-E`: alternation in a BASIC expression (`\(a\|b\)`) is a GNU extension.  BSD sed (macOS)
  # matches it literally, so every guard read `declared 0` there and scored `expect -` on both
  # trees — the channel blind on one platform, silently (`--self-test` catches it).
  declared=$(sed -nE 's/.*@EXPECT_(ERROR|FAIL)://p' "$file" | grep -c .)
  [ "$declared" -eq 0 ] && { echo "-"; return; }
  # `error` / `errors` — the suite pluralises the noun, so a guard declaring exactly ONE
  # expectation prints "1 expected error:" and a plural-only pattern never matched it.  Every
  # single-cell guard therefore scored `FAIL/1` on both trees while the suite ran it green: a
  # column that reads as an unmatched declaration, in the one place a reviewer looks to find
  # out whether the guard is live.  24 of the corpus's guards declare exactly one.
  matched=$(echo "$out" | sed -n 's/.*(\([0-9]\{1,\}\) expected errors\{0,1\}:.*/\1/p' | head -1)
  # A file the suite PEELED — its refused cells set aside, the rest run — reports
  # `ok <file> (<n> fn: …)`, naming the functions that ran and not the errors matched.  The
  # suite fails a file whose declaration goes unmatched, so its `ok` is every one accepted.
  if [ -n "$matched" ]; then echo "$matched/$declared"
  elif echo "$out" | grep -qE '^  ok    .*\([0-9]+ fns?: '; then echo "$declared/$declared"
  else echo "FAIL/$declared"; fi
}

# Does a signature read as a PASSING run?  One home, asked by the single-guard path and the
# bulk sweep, because they had already drifted: the bulk one compared against the literal
# `0|0|none|none|0` and `signature` has produced SIX fields since loft#1224 added `expect`, so
# every guard in every sweep read `here-not-clean` — including a guard measured clean by the
# single path one line of shell away (loft#1253).  A hand-spelled shape of another function's
# return value is a restated predicate; this is the same class as the one loft#1250 closed.
is_clean() { # <signature> -> 0 when the run passed
  case "$1" in
    0\|0\|none\|none\|0\|FAIL/*) return 1 ;;
    0\|0\|none\|none\|0\|*) return 0 ;;
    *) return 1 ;;
  esac
}

# `--self-test` — the scorer's own parsing on THIS machine's tools.  The channels are read with
# sed and grep, whose dialects differ between GNU (Linux CI) and BSD (macOS); a construct one
# dialect lacks blinds a channel without an error, so the receipts recorded on that machine
# silently lose it.  Run by `tests/doc_hygiene.rs` on every platform the suite runs on.
if [ -n "$SELF_TEST" ]; then
  st_guard="$ROOT/tests/scripts/c87-a-rust-template-outside-the-stdlib-names-native.loft"
  st_fail=0
  st_check() { # <what> <got> <want>
    if [ "$2" != "$3" ]; then echo "falsify self-test: $1 answered '$2', expected '$3'" >&2; st_fail=1; fi
  }
  st_check "expect_channel, nothing matched" "$(expect_channel "$st_guard" "")" "FAIL/2"
  st_check "expect_channel, the suite's line" \
    "$(expect_channel "$st_guard" "ok (2 expected errors: …)")" "2/2"
  st_check "expect_channel, a peeled file's line" \
    "$(expect_channel "$st_guard" "  ok    g.loft  (1 fn: test_other)")" "2/2"
  st_check "expect_channel, a peeled file that failed" \
    "$(expect_channel "$st_guard" "  FAIL  g.loft  (expected error never emitted: x)")" "FAIL/2"
  st_check "is_clean on a passing run" "$(is_clean '0|0|none|none|0|2/2' && echo yes || echo no)" "yes"
  st_check "is_clean on an unmatched declaration" \
    "$(is_clean '0|0|none|none|0|FAIL/2' && echo yes || echo no)" "no"
  [ $st_fail -eq 0 ] && echo "falsify self-test: ok"
  exit $st_fail
fi

signature() { # <binary> <tree> <guard-path> <extra-args…> ; "exit|asserts|leak|panic|refusals|expect"
  local bin="$1" tree="$2" file="$3"; shift 3
  local out rc
  # A control built before `--ship` names the shipped tier `--native-release`: the same
  # build, asked for by the spelling that binary knows.
  if [[ " $* " == *" --ship "* ]] && ! "$bin" --help 2>/dev/null | grep -q -- '--ship '; then
    local a; local -a mapped=()
    for a in "$@"; do [ "$a" = "--ship" ] && mapped+=(--native-release) || mapped+=("$a"); done
    set -- "${mapped[@]}"
  fi
  # `timeout` as well as `LOFT_TIMEOUT`, and the outer one is not redundant: an OLD control
  # running a NEW guard can hang somewhere loft's own watchdog does not reach, and a bulk
  # sweep then stops silently on one file.  Measured — a control run sat for ten minutes
  # against a 180 s `LOFT_TIMEOUT`.  A run the outer bound kills scores `exit 124`, which is
  # a difference like any other and says plainly which side could not finish.
  local lim="${LOFT_FALSIFY_TIMEOUT:-180}"
  # Run IN the tree being scored, not merely with `--path` pointing at it.  A `use <lib>`
  # resolves `lib/` relative to the process CWD, so with both sides run from the checkout
  # the control read THIS tree's libraries and every guard whose subject is a `.loft`
  # library scored INERT — measured on the loft#1259 parser guard, which fails outright
  # against the pre-fix `lib/parser.loft` and reported "the control and this tree answer
  # the same".  A guard is scored against a tree by running it there.
  # The arena instruments pass through when the caller armed them.  A defect that only an
  # instrument can see — a stale work-ref reclaiming, in place, a store number another
  # record has since taken, which `LOFT_POISON=1` turns into a garbage read and plain mode
  # hides behind the allocator's reuse order — is scored on the channel that sees it, and
  # the guard's `@falsified-at` line says which one was armed.
  # Honour the guard's `// @ARGS:` line (`--lib <dir>`, relative to the tree) when the guard
  # runs as a PROGRAM.  The `--tests` runner reads the annotation itself; the program entry
  # does not, so a library-shaped guard with a `main` scored INERT on both trees — each side
  # refusing the `use` for want of the fixture, the same answer for the wrong reason.  A
  # worktree at an OLDER ref still lacks a fixture added since, so such a guard's meaningful
  # control is the `--patch` form, scored on this tree with the fix reverted.
  local extra=()
  case " $* " in
    *" --tests "*) ;;
    *)
      local ann
      ann=$(grep -m1 '^// @ARGS:' "$file" | sed 's|^// @ARGS:||')
      # shellcheck disable=SC2206
      [ -n "$ann" ] && extra=($ann)
      ;;
  esac
  # The guard's own `// @ARMED: LOFT_X=v …` line, as the suite runner and the receipts job arm
  # it (GUARDS.md § The patch receipt): a guard whose defect only that switch makes visible
  # (`LOFT_DENY_WARNINGS=1` for a false gating warning) scored INERT here otherwise.
  local armed=()
  local armed_line
  armed_line=$(grep -m1 '^// @ARMED:' "$file" | sed 's|^// @ARMED:||')
  for kv in $armed_line; do
    case "$kv" in LOFT_*=*) armed+=("$kv") ;; esac
  done
  # A cell's `// @STORE_LIMIT: n` lowers the store ceiling, as the suite runner arms it: a guard
  # whose witness is a store kept per call fails only under that ceiling.
  local store_limit
  store_limit=$(grep -m1 -oE '^\s*//\s*@STORE_LIMIT:\s*[0-9]+' "$file" | grep -oE '[0-9]+$')
  [ -n "$store_limit" ] && armed+=("LOFT_STORE_LIMIT=$store_limit")
  out=$(cd "$tree" && bound -k 5 "$((lim + 20))" env LOFT_NATIVE_LEAK_CHECK=1 LOFT_TIMEOUT="$lim" \
        ${LOFT_POISON:+LOFT_POISON="$LOFT_POISON"} \
        ${LOFT_STRICT_STORES:+LOFT_STRICT_STORES="$LOFT_STRICT_STORES"} \
        ${LOFT_LEAK_CHECK:+LOFT_LEAK_CHECK="$LOFT_LEAK_CHECK"} \
        ${armed[@]+"${armed[@]}"} \
        "$bin" "$@" ${extra[@]+"${extra[@]}"} "$file" 2>&1); rc=$?
  local asserts leak panic refusals
  asserts=$(echo "$out" | grep -c "assertion failed")
  # Two spellings of one report: a program's exit ("stores not freed at program exit: …") and
  # a test's under `LOFT_LEAK_CHECK=1` ("store(s) not freed at exit: …").
  leak=$(echo "$out" | grep -oE "store(s|\(s\)) not freed at (program )?exit: .*" | head -1 | sed 's/.*exit: //')
  panic=$(echo "$out" | grep -oE "panicked at [^:]*" | head -1)
  refusals=$(echo "$out" | grep -c "BUG (#306)")
  echo "$rc|$asserts|${leak:-none}|${panic:-none}|$refusals|$(expect_channel "$file" "$out")"
}

mkdir -p "$CACHE"
# The HERE build is keyed by CHECKOUT.  `$CACHE` is per user, and this box runs several
# checkouts at once: with one `head-target` between them, a sibling's run rebuilt it from ITS
# tree between this run's two legs, so the interpreter leg scored this tree and the native leg
# scored theirs (measured 2026-09-29 — `native here` exited 1 on a message the tree no longer
# had).  The lock serialises the builds, not the build-to-run window, so only separate target
# dirs keep a verdict about the tree it names.
HEAD_TGT="$CACHE/head-target-$(printf '%s' "$ROOT" | sha256sum | cut -c1-12)"
# ...but by default the HERE build is the checkout's OWN `target/` (debug profile), which the
# edit loop keeps warm: the separate one is warm only for the falsify runs, so after a change to
# the one large crate it recompiled all of it — measured 2026-10-25, 32 minutes on a loaded box
# for a tree whose `target/debug/loft` was already current — and each copy holds 2.5–4 GB.  A
# gate running in this checkout keeps the separate one: its clippy step writes the same debug
# profile, and a falsify build there would stall it.  `LOFT_FALSIFY_ISOLATED=1` always does.
# The build-to-run window is this checkout's own: rebuilding `target/` from an EDITED tree
# while a run is scoring mixes two trees, as editing mid-run always has.
if [ -z "${LOFT_FALSIFY_ISOLATED:-}" ] && [ -d "$ROOT/target/debug" ] \
  && ! "$ROOT/scripts/ci-run.sh" status 2>/dev/null | grep -qE '^(RUNNING|QUEUED)'; then
  HEAD_TGT="$ROOT/target"
fi

# ── bulk ─────────────────────────────────────────────────────────────────────────────────
# Retrofitting the corpus: one control build per REF rather than per guard, into a SHARED
# target dir so the dependency crates are compiled once (measured 61 s cold, 8.7 s warm).
# Interpret only — the native run costs a C compile per file and the question here is
# "did this guard ever fail", which one backend answers.
if [ -n "$BULK" ]; then
  HERE=$(build "$ROOT" "$HEAD_TGT") || { echo "this tree does not build" >&2; exit 1; }
  SHARED="$CACHE/shared-target"
  # Read the ref list on FD 3, not stdin.  `git worktree add` and `cargo build` both read
  # stdin, and inside a `… | while read` loop they swallow the rest of the list — the first
  # sweep stopped silently after 51 of 186 refs, in order, with an exit status of 0.
  while read -r ref <&3; do
    [ -n "$ref" ] || continue
    # A control the clone cannot resolve is reported APART from a worktree that would not
    # create.  "The receipt names a build nobody has" and "the build is here but unusable" call
    # for different repairs — re-falsify against a live control versus fix the tree — and one
    # status for both hid the first behind the second.
    resolve_control "$ref" || {
      awk -F'\t' -v r="$ref" '$2==r {printf "%s\t%s\tno-such-ref\t\n", $1, r}' "$BULK"; continue; }
    rsha="$RESOLVED_SHA"
    wt="$CACHE/wt-$ref"
    if [ ! -d "$wt" ]; then
      git worktree add --detach "$wt" "$rsha" >/dev/null 2>&1 </dev/null || {
        awk -F'\t' -v r="$ref" '$2==r {printf "%s\t%s\tno-worktree\t\n", $1, r}' "$BULK"; continue; }
    fi
    # Same lock as `build`: $SHARED is one target dir for every control in the sweep, so two
    # sweeps at once would write it together.
    if have_flock; then
      ( flock 9 || exit 1
        cd "$wt" && "$ROOT/scripts/cargo_turn.py" run -- cargo build --bin loft --target-dir "$SHARED" >/dev/null 2>&1 </dev/null
      ) 9>"$SHARED.lock"; bulk_built=$?
    else
      ( cd "$wt" && "$ROOT/scripts/cargo_turn.py" run -- cargo build --bin loft --target-dir "$SHARED" >/dev/null 2>&1 </dev/null ); bulk_built=$?
    fi
    if [ "$bulk_built" -ne 0 ]; then
      awk -F'\t' -v r="$ref" '$2==r {printf "%s\t%s\tno-build\t\n", $1, r}' "$BULK"
      git worktree remove --force "$wt" >/dev/null 2>&1
      continue
    fi
    while read -r g <&4; do
      # An annotation-scored file used to be skipped here, because run as a plain program its
      # PASSING answer is a refusal and its exit code is 1 on both trees.  `entry_modes` runs it
      # through the suite now (loft#1253), where a passing file exits 0 and an unmatched
      # declaration exits 1 — so it is scoreable like any other and the sweep no longer has a
      # blind category.
      entry_modes "$ROOT/$g"
      c=$(signature "$SHARED/debug/loft" "$wt" "$ROOT/$g" --path "$wt/" "${MODE_I[@]}")
      h=$(signature "$HERE" "$ROOT" "$ROOT/$g" --path "$ROOT/" "${MODE_I[@]}")
      if ! is_clean "$h"; then
        printf '%s\t%s\there-not-clean\t%s\n' "$g" "$ref" "$h"
      elif [ "$c" = "$h" ]; then
        printf '%s\t%s\tINERT\t%s\n' "$g" "$ref" "$c"
      else
        ch=""
        for i in 1 2 3 4 5 6; do
          cf=$(echo "$c" | cut -d'|' -f$i); hf=$(echo "$h" | cut -d'|' -f$i)
          [ "$cf" = "$hf" ] && continue
          case $i in
            1) d="exit $cf -> $hf";; 2) d="$cf assertion failures -> $hf";;
            3) d="leaked $cf -> clean";; 4) d="panicked -> clean";;
            5) d="$cf stack-store free refusal(s) (BUG #306) -> $hf";;
            6) d="expectations $cf -> $hf";;
          esac
          [ -n "$ch" ] && ch="$ch, "; ch="$ch$d"
        done
        printf '%s\t%s\tfalsified\t%s\n' "$g" "$ref" "$ch"
      fi
    done 4< <(awk -F'\t' -v r="$ref" '$2==r {print $1}' "$BULK")
    git worktree remove --force "$wt" >/dev/null 2>&1
  done 3< <(cut -f2 "$BULK" | sort -u)
  exit 0
fi
# ─────────────────────────────────────────────────────────────────────────────────────────

if [ -n "$INSTALLED_BIN" ]; then
  # No build: only the SOURCE tree at the installed commit, because a guard runs inside the
  # tree it is scored against (its `lib/`, its fixtures — `signature` says why).
  if [ -d "$WT" ]; then
    git -C "$WT" checkout -q --force --detach "$RESOLVED_SHA" || { echo "cannot check out $SHA" >&2; exit 1; }
  else
    git worktree add -q --detach "$WT" "$RESOLVED_SHA" || { echo "cannot create a worktree at $SHA" >&2; exit 1; }
  fi
  # The run directory mirrors the tree WITHOUT its `Cargo.toml`.  A loft that finds one in its
  # working directory takes it for its own source checkout and runs `cargo build --lib` there
  # before a native run — a full debug build of the tree, which the installed binary never
  # links (it links `share/loft/libloft.rlib`).  Everything a guard reads (`lib/`, fixtures)
  # is reached through the links.
  RUN_DIR="$CACHE/installed-run"
  rm -rf "$RUN_DIR" && mkdir -p "$RUN_DIR" || { echo "cannot create $RUN_DIR" >&2; exit 1; }
  for e in "$WT"/* "$WT"/.[!.]*; do
    [ -e "$e" ] || continue
    case "${e##*/}" in Cargo.toml|target|.git) continue ;; esac
    ln -s "$e" "$RUN_DIR/${e##*/}"
  done
elif [ ! -x "$TGT/debug/loft" ] || [ -n "${ONE_KEY:-}" ]; then
  if [ -n "$PATCHFILE" ]; then
    # The one shared control worktree goes back to HEAD, with the last patch's files gone,
    # before this patch is applied.
    if [ -n "${ONE_KEY:-}" ] && [ -d "$WT" ]; then
      git -C "$WT" checkout -q --force --detach "$(git rev-parse HEAD)" &&
        git -C "$WT" clean -fdq || { echo "cannot reset the control worktree $WT" >&2; exit 1; }
      ( cd "$WT" && git apply "${RETIRED_EXCLUDES[@]}" "$PATCH_ABS" ) || {
        echo "the recorded patch no longer applies to HEAD: $PATCHFILE" >&2
        echo "  The receipt still RECORDS the defect, but it can no longer be re-run here." >&2
        echo "  Re-derive it against a tree it applies to, or score the guard by hand." >&2
        exit 3; }
    fi
    [ -d "$WT" ] || {
      git worktree add --detach "$WT" HEAD >/dev/null 2>&1 || {
        echo "cannot create a worktree at HEAD" >&2; exit 1; }
      # A patch receipt is checked before it is trusted.  One records the fix as it was, so it
      # applies to the tree it was cut against and drifts out as that tree moves — refusing here
      # is the receipt telling you it has gone stale, which a dangling sha never gets to do.
      ( cd "$WT" && git apply "${RETIRED_EXCLUDES[@]}" "$PATCH_ABS" ) || {
        echo "the recorded patch no longer applies to HEAD: $PATCHFILE" >&2
        echo "  The receipt still RECORDS the defect, but it can no longer be re-run here." >&2
        echo "  Re-derive it against a tree it applies to, or score the guard by hand." >&2
        git worktree remove --force "$WT" >/dev/null 2>&1; exit 3; }
    }
    echo "building the control from $PATCHFILE (cached at $TGT) …" >&2
  else
    [ -d "$WT" ] || git worktree add --detach "$WT" "$SHA" >/dev/null 2>&1 || {
      echo "cannot create a worktree at $SHA" >&2; exit 1; }
    echo "building the control at $SHA (cached at $TGT) …" >&2
  fi
  build "$WT" "$TGT" >/dev/null || { echo "the control does not build" >&2; exit 1; }
fi
# The installed control runs WITHOUT `--path`: it loads the stdlib it was installed with.
if [ -n "$INSTALLED_BIN" ]; then
  CONTROL="$INSTALLED_BIN"; CONTROL_PATH=(); CONTROL_TREE="$RUN_DIR"
else
  CONTROL="$TGT/debug/loft"; CONTROL_PATH=(--path "$WT/"); CONTROL_TREE="$WT"
  touch "$TGT" "$WT" 2>/dev/null
fi
# The control build is a full debug `target/` (~2 GB: the native leg links `libloft.rlib` and
# its dependency rlibs, so the binary alone is not enough).  Kept per ref and never pruned,
# these reached 364 GB and filled the disk (2026-09-05).  Keep the LOFT_FALSIFY_KEEP most
# recently USED controls (default 4) — this one is stamped now — and remove the rest, their
# worktrees with them.
keep="${LOFT_FALSIFY_KEEP:-4}"
for old in $(ls -td "$CACHE"/*-target 2>/dev/null | tail -n +$((keep + 1))); do
  case "$old" in */head-target|*/shared-target|*/patch-control-*-target) continue;; esac
  sha=${old##*/}; sha=${sha%-target}
  git -C "$ROOT" worktree remove --force "$CACHE/$sha" >/dev/null 2>&1 || rm -rf "$CACHE/$sha"
  rm -rf "$old" "$old.lock" "$CACHE/$sha.stub"
done
git -C "$ROOT" worktree prune >/dev/null 2>&1
# The checkout's own `target/` unless a gate is running in it (`HEAD_TGT`, above): cargo's build
# lock is per target dir, and building into a gate's stalls it.
HERE=$(build "$ROOT" "$HEAD_TGT") || { echo "this tree does not build" >&2; exit 1; }

# loft#1224 — the verdict is an OR across backends, not an AND, and it names the inert side.
#
# A guard for a BACKEND DIVERGENCE can only move one channel by construction: if both backends
# moved it would not be a divergence.  Scoring `fail=1` on any inert backend therefore reported
# NOT FALSIFIED for every such guard — measured on the native-only loft#1217 and loft#1222,
# where native went 1 -> 0 and interpret was correctly identical on both trees.  What the gate
# is for is a guard that moves NOTHING, so that is what it now reports; a backend that stays put
# while its sibling moves is named rather than counted as a failure.
falsified_any=0
notclean=0
INERT_SIDES=""
CHANNELS=""
printf '%-12s %-10s %-46s %s\n' backend tree "exit|asserts|leak|panic|refusals|expect" verdict
for pair in "interpret ${MODE_I[*]}" "native ${MODE_N[*]}"; do
  name=${pair%% *}; args=${pair#* }
  # shellcheck disable=SC2086
  c=$(signature "$CONTROL" "$CONTROL_TREE" "$GUARD_PATH" ${CONTROL_PATH[@]+"${CONTROL_PATH[@]}"} $args)
  # `--path` for BOTH sides: the binary is built into its own target dir and has no
  # `default/` beside it, so without this it cannot load the stdlib and exits 1 — which
  # reads as a difference and would score every guard as falsified for the wrong reason.
  # shellcheck disable=SC2086
  h=$(signature "$HERE" "$ROOT" "$GUARD_PATH" --path "$ROOT/" $args)
  # loft#1224 — "clean" means the guard PASSES, and for an annotation-scored file passing is a
  # refusal: it exits 1 and prints the message it declared.  Judging it by exit code alone
  # reported THIS TREE IS NOT CLEAN for a guard that was working exactly as written.  So a file
  # that declares expectations is clean when it produced all of them, and every other file is
  # clean when it exits 0 with nothing leaked, asserted, panicked or refused.
  # An annotation-scored file needs no special case any more.  Under `--tests` its passing
  # answer is an ORDINARY pass — exit 0, nothing leaked, asserted, panicked or refused — because
  # the suite consumes the declared diagnostics instead of letting them fail the run.  loft#1224
  # needed the special case only because the file was run as a plain program, where a passing
  # refusal guard exits 1; loft#1253 moved it onto the suite and the exception went with it.
  clean_here="ok"
  is_clean "$h" || clean_here="NOT-CLEAN"
  if [ "$c" = "$h" ]; then
    verdict="INERT — the control and this tree answer the same"
    [ -n "$INERT_SIDES" ] && INERT_SIDES="$INERT_SIDES, "
    INERT_SIDES="$INERT_SIDES$name"
  elif [ "$clean_here" != "ok" ]; then
    verdict="THIS TREE IS NOT CLEAN"
    notclean=1
    # An unclean `here` is not one thing, and the columns already tell three of them apart.
    # Measured 2026-09-10, because two sessions in a row guessed at the same symptom:
    #
    #   exit 124                  a TIMEOUT.  Both bounds land here — loft's own watchdog
    #                             (`LOFT_TIMEOUT`) and the outer `timeout` in `signature`.
    #   exit 0, "running          NO C COMPILER.  `--native` does not fail when it cannot
    #   interpreted instead"      compile: it says so and falls back (`@C102`), so a missing
    #                             compiler cannot produce a non-zero exit at all.
    #   asserts > 0               the guard's OWN assertions, which is the ordinary case.
    #
    # So `exit 1` with ZERO assertions is none of those three.  The cause measured for it is
    # a second run of the SAME guard in flight in this checkout — a falsify started beside a
    # suite, most often.  SEVEN corpus guards write a trace file into the script's directory
    # to record their own hook calls (`grep -l trace_path tests/scripts/*.loft`), and two
    # concurrent runs clobber each other's: 4 of 8 concurrent runs of one such guard failed,
    # with interleaved traces in the messages.  The
    # guards' own note ("the trace file is this guard's own") is about a SIBLING guard and
    # does not cover a second copy of the same one.

  else
    verdict="falsified"
    falsified_any=1
    # Name the channel that moved, so the recorded line says what was measured rather
    # than only that something was.
    for i in 1 2 3 4 5 6; do
      cf=$(echo "$c" | cut -d'|' -f$i); hf=$(echo "$h" | cut -d'|' -f$i)
      [ "$cf" = "$hf" ] && continue
      case $i in
        1) d="exit $cf -> $hf";;
        2) d="$cf assertion failures -> $hf";;
        3) d="leaked $cf -> clean";;
        4) d="panicked -> clean";;
        5) d="$cf stack-store free refusal(s) (BUG #306) -> $hf";;
        6) d="expectations $cf -> $hf (the suite's verdict, not a count of matches)";;
      esac
      [ -n "$CHANNELS" ] && CHANNELS="$CHANNELS, "
      CHANNELS="$CHANNELS$name $d"
    done
  fi
  printf '%-12s %-10s %-46s %s\n' "$name" control "$c" ""
  printf '%-12s %-10s %-46s %s\n' "$name" here "$h" "$verdict"
done

echo
if [ $notclean -eq 1 ]; then
  echo "NOT falsified.  This tree does not pass the guard, so nothing here says whether the"
  echo "guard can CATCH anything — fix the tree first, then re-run."
  echo
  echo "  An unclean 'here' is not one thing.  Read the columns before concluding a regression:"
  echo "    exit 124 ............ a TIMEOUT (loft's watchdog and the outer bound both land here)"
  echo "    exit 0 + 'running interpreted instead' .. no C compiler; --native FELL BACK,"
  echo "                          it does not fail, so a missing compiler cannot exit non-zero"
  echo "    asserts > 0 ......... the guard's own assertions — the ordinary case"
  echo "    exit 1, asserts 0 ... none of those.  Measured cause: a second run of the SAME"
  echo "                          guard in flight here (a falsify started beside a suite).  Seven"
  echo "                          corpus guards write a trace file into the script's directory,"
  echo "                          and two concurrent runs clobber each other's."
  exit 1
elif [ $falsified_any -eq 1 ]; then
  # An inert backend beside a moved one is expected for a backend-divergence guard, so say so
  # in the recorded line rather than withholding the verdict (loft#1224).
  [ -n "$INERT_SIDES" ] && CHANNELS="$CHANNELS; $INERT_SIDES INERT (expected for a
  backend-divergence guard — only one side can move)"
  echo "Paste this into $GUARD:"
  if [ -n "$PATCHFILE" ]; then
    echo "// @falsified-by: $PATCHFILE — $CHANNELS"
  else
    echo "// @falsified-at: $SHA — $CHANNELS"
    # A ref receipt starts decaying the moment its PR merges: the squash keeps no branch
    # pointing at the control, and the count of unreachable ones grows on its own as merged
    # branches are pruned — 124 to 133 over a few hours of one afternoon.  The patch that would
    # rescue it is derivable exactly ONCE for free, here, where the control is still resolvable
    # and the diff applies by construction; later it is hand-reconstruction, and for two thirds
    # of the corpus it is already too late.  So the durable form is offered at the only moment
    # it costs nothing.
    #
    # A control that is a commit of MAIN — the installed build's — never decays: main keeps
    # every commit.  So there is nothing to rescue, and a per-fix patch would cost the very
    # control build `--installed` exists to avoid.
    if [ -n "$INSTALLED_BIN" ]; then
      echo
      echo "note: no patch written — the control is main's $SHA, which stays resolvable, so this"
      echo "      receipt does not decay."
      exit 0
    fi
    pdir="$ROOT/tests/falsified"
    pbase=$(basename "$GUARD" .loft)
    mkdir -p "$pdir"
    # Derive into a TEMP path, and move it into place only once it is ACCEPTED below.  Written
    # straight to the final name, a re-run against a distant control overwrote an EXISTING patch
    # and the reject branches then deleted it — the tool that exists to produce a receipt
    # destroying a committed one, while printing "no durable patch written", which a reader takes
    # to mean there never was one.  Measured 2026-09-17: a 19302-byte patch lost exactly that way
    # while re-deriving a guard's `@falsified-at` line, and recovered from HEAD by hand.  A
    # re-derivation must never be able to cost what it is re-deriving.
    new="$pdir/.$pbase.patch.new"
    kept=no
    if [ -s "$pdir/$pbase.patch" ]; then kept=yes; fi
    git -C "$ROOT" diff -R "$SHA" -- src/ default/ lib/ "${RETIRED_PATHSPECS[@]}" \
      > "$new" 2>/dev/null || true
    plines=$(wc -l < "$new" 2>/dev/null || echo 0)
    # A patch receipt is only a receipt while it isolates ONE defect.  Run against the commit
    # just before the fix — the documented use — the diff IS the fix and runs to a few dozen
    # lines; run against a DISTANT control it becomes the whole source difference since, which
    # reintroduces everything fixed in between and cannot say which one the guard caught.  A
    # measured 47079-line "receipt" is the shape of that mistake.  The recorded receipts run
    # 17 to 203 lines, so a bound well above them separates the two uses without tuning.
    if [ "${plines:-0}" -eq 0 ]; then
      rm -f "$new"
      echo
      echo "note: no durable patch written — the fix touches nothing under src/, default/ or lib/,"
      echo "      so the control cannot be reconstructed from a source diff alone."
      if [ "$kept" = yes ]; then
        echo "      The EXISTING tests/falsified/$pbase.patch is untouched."
      fi
    elif [ "$plines" -gt 800 ]; then
      rm -f "$new"
      echo
      echo "note: no durable patch written — $SHA is $plines source lines from this tree, so a"
      echo "      diff against it reintroduces everything fixed in between, not this defect."
      echo "      Re-run against the commit immediately before the fix to get one."
      if [ "$kept" = yes ]; then
        echo "      The EXISTING tests/falsified/$pbase.patch is untouched."
      fi
    else
      mv "$new" "$pdir/$pbase.patch"
      echo
      echo "…and the receipt that does not decay — written to tests/falsified/$pbase.patch."
      echo "Score it with: scripts/falsify.sh $GUARD --patch tests/falsified/$pbase.patch"
      echo "// @falsified-by: tests/falsified/$pbase.patch — $CHANNELS"
      # The patch is this TREE against the control, so with more than one fix since the control
      # it reverts them all.
      nfix=$(git -C "$ROOT" rev-list --count "$SHA"..HEAD -- src/ default/ lib/ 2>/dev/null || echo 0)
      if [ "${nfix:-0}" -gt 1 ]; then
        echo "note: $nfix commits since $SHA touch the source, so this patch reverts all of them."
        echo "      Keep only the fix's own diff (git diff -R <fix>^ <fix>) and score it with --patch"
        echo "      — GUARDS.md § The patch receipt."
      fi
    fi
  fi
  exit 0
else
  echo "NOT falsified.  A guard that answers the same on the build it was written for is"
  echo "measuring something other than the defect — check the ENTRY POINT above first."
  exit 1
fi
