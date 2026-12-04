#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The run-time lifetime mechanisms, counted: what each PR adds or removes.

loft decides who owns and who frees a value at compile time.  A mechanism that decides it at
RUN time — a count, a per-run identity or liveness test that picks the release, a thread
local — is a debt to remove (doc/claude/RUNTIME_LIFETIME.md).  This counts the source sites of
each registered mechanism in the working tree and, with `--against REF`, at REF, and fails
when any mechanism has MORE sites than at REF: run-time lifetime code was added.

A site is a line of compiler or runtime source naming the mechanism; the generated
`src/fill.rs` is left out (its `#rust` templates are counted in `default/`).  A count is a
trend instrument, not a proof: a site that moved counts once on each side.

⚠ This is a FLOOR, not the audit.  It finds only the names registered below; a new decider
under a new name, a new field, or a condition built from existing ops counts as zero.  The
audit is reading the diff (RUNTIME_LIFETIME.md § The PR phase); a decider found there is
added to MECHANISMS so the floor rises.

    scripts/runtime_lifetime.py                       # the census of the working tree
    scripts/runtime_lifetime.py --against origin/main # the delta; exit 1 when one grew
    scripts/runtime_lifetime.py --sites M2            # every site of one mechanism
"""

import argparse
import subprocess
import sys

# (id, name, git-grep extended regex).  The register's prose — what each decides at run time
# and what would replace it — is doc/claude/RUNTIME_LIFETIME.md, keyed by the same id.
MECHANISMS = [
    ("M1", "closure-copy share count",
     r"closure_share(s|_use)?\b|c_share_count|release_closure_share|share_with_closure_copy|loft_copy_closure"),
    ("M2", "store identity test (OpDistinctStore)", r'"OpDistinctStore"'),
    ("M3", "free unless a witness names it (OpFreeRefIfDistinct)",
     r'"OpFreeRefIfDistinct"|"OpReleaseRecIfDistinct"'
     r"|loft_free_var_distinct|loft_free_displaced|loft_release_rec_if_distinct"),
    ("M4", "store liveness test (OpStoreLive)", r'"OpStoreLive"'),
    ("M5", "shared fn-ref detach (OpFnRefDetachShared)", r'"OpFnRefDetachShared"'),
    ("M6", "capture take-over blocks (C180)", r'"capture takeover'),
    ("M7", "thread locals", r"thread_local!|#\[thread_local\]|_Thread_local"),
    # Found by the @PLN239 sweeps (doc/claude/plans/239-runtime-lifetime-removal/inventory.md).
    ("M8", "call-bracket free protection count",
     r"free_protect|loft_protect\b|loft_unprotect|protect_store_frees"),
    ("M9", "generator argument holds",
     r"frame_holds|hold_for_frame|release_frame_hold|(\.|->)orphaned\b|\borphaned:"),
    ("M10", "generator frame holds", r"OpCoroutineRetain|loft_gen_free|fn free_coroutine|\.holds\b[^(]"),
    ("M11", "fn-ref return hand-up table",
     r'fnref_bufs|hand_up_returned|fnref_borrowed_return|loft_fnref_(minted|mint|hold|adopt|release)'
     r'|"OpFreeRefOrHandUp"|"OpFreeRefUnlessEntry"'),
    # M12, the liveness skips that mask a defect, has no pattern: read the diff for them.
    ("M13", "allocator parking (slice carriers, fn-ref and work-text parks, the text pool)",
     r"loft_slice_(give|take)|loft_park_(put|take)|loft_wpark_(take|put)|loft_tp_(take|give)"),
    ("M14", "hash entry ownership flip", r"loft_hash_owns_entries|hash::owns_entries|hash_owns_entries|fn owns_entries\b"),
    ("M15", "referenced mark",
     # the field's reads and its C twin; `data.rs`'s `referenced` map is another thing
     r"note_referenced|referenced: Claims|\.referenced\.(remove|is_empty|clear|contains\()"
     r"|\]\.referenced\b|\.referenced\s*$"),
]

# Counted and reported, never a failure: rows that pick no release (RUNTIME_LIFETIME.md §
# Watched).  A change that makes one pick whether or where a store is released turns it into
# a decider, which the audit reads for.
WATCHED = {"M14", "M15"}

PATHS = ["src", "default"]
EXCLUDE = [":(exclude)src/fill.rs"]


def count(pattern, ref):
    """Lines matching `pattern` under PATHS at `ref` (None: the working tree)."""
    cmd = ["git", "grep", "-n", "-E", pattern]
    if ref:
        cmd.append(ref)
    cmd += ["--", *PATHS, *EXCLUDE]
    out = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if out.returncode not in (0, 1):
        sys.exit(f"runtime_lifetime: git grep failed: {out.stderr.strip()}")
    return [line for line in out.stdout.splitlines() if line]


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--against", metavar="REF", help="compare with REF; exit 1 when a mechanism grew")
    ap.add_argument("--sites", metavar="ID", help="list every site of one mechanism")
    args = ap.parse_args()

    if args.sites:
        found = [m for m in MECHANISMS if m[0] == args.sites]
        if not found:
            sys.exit(f"runtime_lifetime: no mechanism {args.sites}")
        for line in count(found[0][2], None):
            print(line)
        return 0

    grew = []
    print(f"{'id':4} {'sites':>6} {'at ref':>7} {'delta':>6}  mechanism")
    for mid, name, pattern in MECHANISMS:
        now = len(count(pattern, None))
        if args.against:
            then = len(count(pattern, args.against))
            delta = now - then
            mark = "  (watched)" if mid in WATCHED else ""
            print(f"{mid:4} {now:6} {then:7} {delta:+6}  {name}{mark}")
            if delta > 0 and mid not in WATCHED:
                grew.append(f"{mid} {name} (+{delta})")
        else:
            mark = "  (watched)" if mid in WATCHED else ""
            print(f"{mid:4} {now:6} {'':7} {'':6}  {name}{mark}")
    if grew:
        print("\nrun-time lifetime code was added — remove it, or record the owner's acceptance "
              "(doc/claude/RUNTIME_LIFETIME.md § Allowed):")
        for g in grew:
            print(f"  {g}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
