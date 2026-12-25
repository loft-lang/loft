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

The compiler written in loft (`selfhost/src`, `lib/loft_*`) is counted beside it: `loft` by the
same names, `own` by the names it gives a mechanism itself (LOFT_NAMES).  Both are reported and
fail nothing: only the Rust side is held to REF.

⚠ This is a FLOOR, not the audit.  It finds only the names registered below; a new decider
under a new name, a new field, or a condition built from existing ops counts as zero.  The
audit is reading the diff (RUNTIME_LIFETIME.md § The PR phase); a decider found there is
added to MECHANISMS so the floor rises.

    scripts/runtime_lifetime.py                       # the census of the working tree
    scripts/runtime_lifetime.py --against origin/main # the delta; exit 1 when one grew
    scripts/runtime_lifetime.py --sites M2            # every site of one mechanism

The second instrument counts what the compiler EMITS, per program and function, over the corpus
(`scripts/corpus_files.sh`): the deciders a program runs, where the source census counts the
code that can write them.  Each phase of @PLN239 compares two binaries with it.

    scripts/runtime_lifetime.py --emitted --bin LOFT [--c] [--out TSV] [--jobs N] [FILE...]
    scripts/runtime_lifetime.py --emitted --bin LOFT --against OLD.tsv [--falls M3,M2]
"""

import argparse
import collections
import concurrent.futures
import os
import re
import subprocess
import sys
import tempfile

# (id, name, git-grep extended regex).  The register's prose — what each decides at run time
# and what would replace it — is doc/claude/RUNTIME_LIFETIME.md, keyed by the same id.
MECHANISMS = [
    ("M1", "closure-copy share count",
     r"closure_share(s|_use)?\b|c_share_count|release_closure_share|share_with_closure_copy|loft_copy_closure"),
    ("M2", "store identity test (OpDistinctStore)", r'"OpDistinctStore"'),
    ("M3", "free unless a witness names it (OpFreeRefIfDistinct)",
     r'"OpFreeRefIfDistinct"|"OpReleaseRecIfDistinct"|"OpFreeRefUnlessEntry"'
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
    # `.holds` only on the run-time holders: a generator slot (`cx->gens[i]`), the coroutine
    # table (`run`) and a frame (`frame`, `f`).  The static analyses' own `holds` maps (the scope
    # pass, the store records and their heap graphs) decide nothing at run time.
    ("M10", "generator frame holds",
     r"OpCoroutineRetain|loft_gen_free|fn free_coroutine|(gens\[[^]]*\]|\brun|\bframe|\bf)\.holds\b[^(]"),
    ("M11", "fn-ref return hand-up table",
     r'fnref_bufs|hand_up_returned|fnref_borrowed_return|loft_fnref_(minted|mint|hold|adopt|release)'
     r'|"OpFreeRefOrHandUp"'),
    # M12, the liveness skips that mask a defect, has no pattern: read the diff for them.
    ("M13", "allocator parking (slice carriers, fn-ref and work-text parks, the text pool, kept blocks)",
     r"loft_slice_(give|take)|loft_park_(put|take)|loft_wpark_(take|put)|loft_tp_(take|give)"
     r"|loft_keep_(take|give)"),
    ("M16", "par worker store boundary", r"parent_store_count|worker_made"),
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
# The compiler in loft; `fill.loft` is generated, as `src/fill.rs` is.
LOFT_PATHS = ["selfhost/src", "lib/loft_*/src/*.loft"]
LOFT_EXCLUDE = [":(exclude)lib/loft_vm/src/fill.loft"]
# What the compiler in loft spells its own way, so no registered name finds it.  M4's is the
# bytecode runner asking a store's liveness itself: Rust's twins of those tests are M12, which
# has no pattern, so that column has no Rust number to stand beside.
LOFT_NAMES = {
    "M4": r"crt::store_live\(",
    "M10": r"cos\[.*\]\??\.holds\b",
    "M16": r"store_serial\(|\bsince: integer|\.since\b",
}


def count(pattern, ref, paths=None):
    """Lines matching `pattern` under `paths` (PATHS) at `ref` (None: the working tree)."""
    cmd = ["git", "grep", "-n", "-E", pattern]
    if ref:
        cmd.append(ref)
    cmd += ["--", *(paths or PATHS + EXCLUDE)]
    out = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if out.returncode not in (0, 1):
        sys.exit(f"runtime_lifetime: git grep failed: {out.stderr.strip()}")
    return [line for line in out.stdout.splitlines() if line]


def loft_sites(mid, pattern):
    """The sites of a mechanism in the compiler written in loft, under either spelling."""
    own = LOFT_NAMES.get(mid)
    return count(f"{pattern}|{own}" if own else pattern, None, LOFT_PATHS + LOFT_EXCLUDE)


# The emitted deciders, by group, in each dump.  `ir` is `loft introspect`'s IR, `bc` its
# bytecode (an op loses its `Op` prefix there), `c` the C writer's output.  `builds` is the
# denominator P1c and P5 read: a closure record built into its `___clos_N` local, counted in the
# IR only (the bytecode names a slot, not the local, and a displaced copy of the record has the
# same type).  M3-G8 is the KEPT free, `OpFreeRefIfDistinct(v, OpNullRefSentinel())`: both
# writers lower it to the plain free (@PLN239 P1 S1), so it is reported on its own and not
# counted in the IR's M3; the bytecode and C see it as the free it is.
EMITTED = {
    "ir": [
        ("M2", r"\bOpDistinctStore\("),
        ("M3", r"\bOp(FreeRefIfDistinct|ReleaseRecIfDistinct)\("),
        ("M3-G8", r"\bOpFreeRefIfDistinct\((?:[^()]|\([^()]*\))*,\s*OpNullRefSentinel\(\)\)"),
        ("M4", r"\bOpStoreLive\("),
        ("M5", r"\bOpFnRefDetachShared\("),
        ("M8", r"\bn_protect_store_frees\("),
        ("M10", r"\bOpCoroutineRetain\("),
        ("M11", r"\bOp(FreeRefOrHandUp|FreeRefUnlessEntry)\("),
        ("builds", r"\bOpDatabase\(___clos_\d+\("),
    ],
    "bc": [
        ("M2", r": DistinctStore\("),
        # the join bind's adopt-or-copy compare (`bind_or_copy`), with no IR node
        ("M2-J", r": BindOrCopy\("),
        ("M3", r": (FreeRefIfDistinct|ReleaseRecIfDistinct)\("),
        ("M4", r": StoreLive\("),
        ("M5", r": FnRefDetachShared\("),
        ("M8", r"n_protect_store_frees"),
        ("M10", r": CoroutineRetain\("),
        ("M11", r": (FreeRefOrHandUp|FreeRefUnlessEntry)\("),
    ],
    "c": [
        ("M2", r"\bLOFT_DISTINCT_STORE\("),
        ("M3", r"\bloft_(free_var_distinct|free_displaced|release_rec_if_distinct)\("),
        ("M4", r"\bloft_store_live\("),
        ("M5", r"\.clos\.rec == 0 \|\| \S+\.clos\.store_nr == "),
        ("M8", r"\bloft_protect\("),
        ("M10", r"\bloft_gen_retain\("),
        ("M11", r"\bloft_fnref_\w+\("),
        ("M13", r"\bloft_(slice_take|park_take|park_put|wpark_take|wpark_put)\("),
        # The C writer's own store-identity tests, with no IR node: the keep lists of its
        # synthesized frees (`src/c/body.rs` link_rebind, the displaced-store frees, `par.rs`,
        # `generator.rs`).  A TREND, not exact: it also counts `@FR-R-Alias`'s versioned loop
        # test (`loop_stmt_inner`), which picks a loop version and decides no lifetime.
        ("M2-w", r"[\w>.\[\]-]+\.store_nr [!=]= (?!0x)[\w>.\[\]-]+\.store_nr\b"),
    ],
}
STDLIB = "<stdlib>"
# The C runtime's own functions (`loft_*`), copied into every unit: one row per census.
RUNTIME = "<runtime>"


def split_dump(text):
    """`loft introspect` output -> {(function, part): lines}, part `ir` or `bc`, and the
    file each function came from.  A function's IR opens `fn NAME(` at the margin and runs to
    its `byte-code for FILE:NAME(` header; the bytecode runs to the next `fn ` or `===`."""
    parts = collections.defaultdict(list)
    origin = {}
    name, part = None, None
    for line in text.split("\n"):
        if line.startswith("=== ") and line.strip() != "=== bytecode ===":
            break
        m = re.match(r"fn ([^\s(:]+)\(", line)
        if m:
            name, part = m.group(1), "ir"
            continue
        m = re.match(r"byte-code for (.*):([^\s(:]+)\(", line)
        if m:
            name, part = m.group(2), "bc"
            origin[name] = m.group(1)
            continue
        if line.startswith("fn "):
            name = None
            continue
        if name:
            parts[(name, part)].append(line)
    return parts, origin


def split_c(text):
    """The C writer's output -> {function: lines}: a definition opens at the margin and ends
    in `{`; everything up to the next one is its body.  A large function is written twice, whole
    and as `__partN` pieces with a dispatcher of the same name under `#if LOFT_C_SPLIT_ABOVE`
    (`src/c/split.rs`): only the whole form — the last definition of the name — counts, or
    its deciders would count twice."""
    parts = collections.defaultdict(list)
    name = None
    for line in text.split("\n"):
        m = re.match(r"[A-Za-z_][\w\s\*]*?\b(\w+)\([^;]*\)\s*\{\s*$", line)
        if m:
            name = None if re.search(r"__part\d+$", m.group(1)) else m.group(1)
            # A split function's dispatcher (under `#if`) and its whole form (under `#else`)
            # share one name: the last definition, the whole form, is the one counted.
            if name:
                parts[name] = []
            continue
        if name:
            parts[name].append(line)
    return parts


def tally(lines, groups):
    found = collections.Counter()
    body = "\n".join(lines)
    for group, pattern in groups:
        n = len(re.findall(pattern, body))
        if n:
            found[group] += n
    return found


def run_one(binary, root, prog, c_too):
    """Every (backend, function, group, count) of one program, and the origin map."""
    prog_dir, name = os.path.split(prog)
    env = dict(os.environ, LOFT_NO_CACHE="1", LOFT_TIMEOUT="120")
    out = subprocess.run([binary, "--path", root, "introspect", "--all-fns", "--show-bytecode", "--show-ownership", name],
                         cwd=prog_dir or ".", capture_output=True, text=True, env=env, check=False)
    parts, origin = split_dump(out.stdout)
    rows = []
    for (fn, part), lines in parts.items():
        found = tally(lines, EMITTED[part])
        found["M3"] -= found.get("M3-G8", 0)
        for group, n in found.items():
            if n:
                rows.append((part, fn, group, n))
    # @PLN239 P1c — the class of each closure build (`build ___clos_N class=…` in the
    # ownership section), one row per class and function: the denominator the closure
    # phases read their deciders against.
    owner_fn = None
    in_ownership = False
    for line in out.stdout.split("\n"):
        if line.startswith("=== "):
            in_ownership = line.strip() == "=== ownership ==="
            continue
        if not in_ownership:
            continue
        m = re.match(r"fn (\S+) ->", line)
        if m:
            owner_fn = m.group(1)
            continue
        m = re.match(r"\s+build ___clos_\d+ class=(\w+)", line)
        if m and owner_fn:
            rows.append(("ir", owner_fn, f"class-{m.group(1)}", 1))
    if c_too:
        with tempfile.TemporaryDirectory() as tmp:
            target = os.path.join(tmp, "out.c")
            subprocess.run([binary, "--path", root, "--emit-c", target, name], cwd=prog_dir or ".",
                           capture_output=True, text=True, env=env, check=False)
            if os.path.exists(target):
                with open(target, encoding="utf-8", errors="replace") as fh:
                    for fn, lines in split_c(fh.read()).items():
                        for group, n in tally(lines, EMITTED["c"]).items():
                            rows.append(("c", fn, group, n))
    return prog, rows, origin, bool(parts)


def emitted(args):
    root = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
    binary = os.path.abspath(args.bin)
    if args.files:
        progs = [os.path.abspath(f) for f in args.files]
    else:
        listing = subprocess.run([os.path.join(root, "scripts", "corpus_files.sh"), "--root", root, "--examples"],
                                 capture_output=True, text=True, check=True).stdout.split()
        progs = [p if os.path.isabs(p) else os.path.join(root, p) for p in listing]
    shared = {}
    rows = []
    empty = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for prog, found, origin, any_fn in pool.map(lambda p: run_one(binary, root, p, args.c), progs):
            if not any_fn:
                empty.append(prog)
            rel = os.path.relpath(prog, root)
            for part, fn, group, n in found:
                base = fn[:-4] if fn.endswith("__fr") else fn
                if part == "c" and fn.startswith("loft_"):
                    shared[(RUNTIME, part, fn, group)] = n
                elif "/default/" in origin.get(base, ""):
                    shared[(STDLIB, part, fn, group)] = n
                else:
                    rows.append((rel, part, fn, group, n))
    rows += [(*key, n) for key, n in shared.items()]
    rows.sort()
    out = open(args.out, "w", encoding="utf-8") if args.out else sys.stdout
    out.write("program\tbackend\tfunction\tgroup\tcount\n")
    for r in rows:
        out.write("\t".join(str(x) for x in r) + "\n")
    if args.out:
        out.close()
    if empty:
        print(f"runtime_lifetime: {len(empty)} program(s) produced no introspection "
              f"(a compile error, or no stdlib under the root)", file=sys.stderr)
    if args.against:
        return compare(args.against, rows, args.falls)
    return 0


def totals(rows):
    by_group = collections.Counter()
    by_prog = collections.Counter()
    for prog, part, _fn, group, n in rows:
        by_group[(part, group)] += n
        by_prog[(prog, part, group)] += n
    return by_group, by_prog


def compare(old_path, rows, falls):
    with open(old_path, encoding="utf-8") as fh:
        old = [l.rstrip("\n").split("\t") for l in fh.readlines()[1:] if l.strip()]
    old_rows = [(p, b, f, g, int(n)) for p, b, f, g, n in old]
    og, op = totals(old_rows)
    ng, np_ = totals(rows)
    allowed = set(falls.split(",")) if falls else set()
    rose = []
    print(f"{'backend':7} {'group':7} {'old':>7} {'new':>7} {'delta':>7}", file=sys.stderr)
    for key in sorted(set(og) | set(ng)):
        d = ng[key] - og[key]
        print(f"{key[0]:7} {key[1]:7} {og[key]:7} {ng[key]:7} {d:+7}", file=sys.stderr)
        # `builds` and `class-*` count closure builds, not deciders.
        if d > 0 and key[1] not in allowed and key[1] != "builds" and not key[1].startswith("class-"):
            rose.append(key)
    for key in sorted(set(op) | set(np_)):
        d = np_[key] - op[key]
        if d:
            print(f"  {key[0]} {key[1]} {key[2]}: {op[key]} -> {np_[key]}", file=sys.stderr)
    if rose:
        print("emitted deciders rose: " + ", ".join(f"{b}/{g}" for b, g in rose), file=sys.stderr)
        return 1
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--against", metavar="REF", help="compare with REF; exit 1 when a mechanism grew")
    ap.add_argument("--sites", metavar="ID", help="list every site of one mechanism")
    ap.add_argument("--emitted", action="store_true", help="count the deciders a binary emits over the corpus")
    ap.add_argument("--bin", metavar="LOFT", help="the binary --emitted runs")
    ap.add_argument("--c", action="store_true", help="--emitted: also count the C writer's output")
    ap.add_argument("--out", metavar="TSV", help="--emitted: write the rows here")
    ap.add_argument("--jobs", type=int, default=4, help="--emitted: programs in parallel")
    ap.add_argument("--falls", metavar="G,G", help="--emitted --against: groups allowed to rise")
    ap.add_argument("files", nargs="*", help="--emitted: these programs instead of the corpus")
    args = ap.parse_args()

    if args.emitted:
        if not args.bin:
            sys.exit("runtime_lifetime: --emitted needs --bin LOFT")
        return emitted(args)

    if args.sites:
        found = [m for m in MECHANISMS if m[0] == args.sites]
        if not found:
            sys.exit(f"runtime_lifetime: no mechanism {args.sites}")
        for line in count(found[0][2], None) + loft_sites(*found[0][::2]):
            print(line)
        return 0

    grew = []
    ref = f" {'at ref':>7} {'delta':>6}" if args.against else ""
    print(f"{'id':4} {'rust':>6}{ref} {'loft':>6} {'own':>5}  mechanism")
    for mid, name, pattern in MECHANISMS:
        now = len(count(pattern, None))
        loft = len(count(pattern, None, LOFT_PATHS + LOFT_EXCLUDE))
        own = len(loft_sites(mid, pattern)) - loft
        ref = ""
        if args.against:
            then = len(count(pattern, args.against))
            delta = now - then
            ref = f" {then:7} {delta:+6}"
            if delta > 0 and mid not in WATCHED:
                grew.append(f"{mid} {name} (+{delta})")
        mark = "  (watched)" if mid in WATCHED else ""
        print(f"{mid:4} {now:6}{ref} {loft:6} {own or '':>5}  {name}{mark}")
    if grew:
        print("\nrun-time lifetime code was added — remove it, or record the owner's acceptance "
              "(doc/claude/RUNTIME_LIFETIME.md § Allowed):")
        for g in grew:
            print(f"  {g}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
