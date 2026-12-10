#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""alloc_steady.py — what each bench routine asks of the OS heap once it is warm (@PLN244 A0).

    python3 bench/portal/alloc_steady.py [--only 13,07] [--routine split,join] [--sites N]
                                         [--libs] [--package DIR[=NAME]]... [--no-suite]
                                         [--bless] [--check] [--loft BIN] [--cc CC] [--keep]

Builds each bench as the ship lane builds it (`stats.py`'s `cship`: `loft --emit-c` under the
release-pass probe, `-O3`), links `alloc_probe.c` between the unit and libc, and runs it at
`--n 2`, `6` and `14`.  The probe counts the `malloc`/`calloc`/`realloc` calls inside each
routine's timed loop; the three runs give, per routine:

    I      calls in the loop at n = 2 (both input parities seen once)
    S      calls per op once warm: (calls(6) - calls(2)) / 4
    W      calls made once and never again: max(0, I - 2S)
    kB/op  bytes asked for per op once warm
    L      live blocks the loop leaves behind at n = 14, less at n = 2 (a leak when > 0)

and a verdict against NASA/JPL rule 3 (no allocation after initialisation):

    clean  once warm, no call reaches the OS heap and live blocks do not grow: the routine
           claims nothing, or older allocations serve every later op
    none   the OS heap is called on every op, or live blocks grow

Only OS heap calls are counted.  What a routine asks of the runtime's own recycled stores
and pooled texts costs time, not OS memory: that is the performance portal's question.

Every run is given the same hash seed (`LOFT_HASH_SEED`, unless the caller set one): a
hash table's growth depends on it, and with it the counts are the program's, not the
machine's.  Two runs give the same table, so
`--check` compares it with `bench/portal/alloc_steady.tsv` and `--bless` rewrites that file.

`--sites N` (default 3) lists, under each routine with `S > 0`, the N loft functions that
make the most steady-state calls, each as the loft line that made it (the unit is written
with `--emit-c-lines`), with the runtime routine the call went through.
`--warm N` lists the other kind as well: the calls made once while warming, which later
ops reuse.  A call stack is one or the other by whether its count grows with `--n`.  The
line is read from the unit's debug information, inlined frames included, so a closure
that claims inside an otherwise quiet routine is listed at its own line.  `--no-lines`
builds the unit unmarked; its counts must be the same, which is the check that the markers
change no code.

`--libs` adds every library's own bench that a checkout holds (`make perf-libs`), and
`--package DIR` one library's; a library's lane is its package name.  A library whose native
part is a `[c] shim` has that C counted with the unit; one that opens a shared library is
counted only up to the call into it.

A bench whose clock readings do not pair with its rows (a routine that reads the clock
itself) is reported and skipped; so is one the C backend does not carry.
"""
import argparse
import collections
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
BENCH = os.path.dirname(HERE)
ROOT = os.path.dirname(BENCH)
PROBE = os.path.join(HERE, "alloc_probe.c")
TSV = os.path.join(HERE, "alloc_steady.tsv")
WRAP = "-Wl," + ",".join(f"--wrap={f}" for f in
                         ("malloc", "calloc", "realloc", "free", "clock_gettime"))
sys.path.insert(0, BENCH)
import stats  # noqa: E402
from portal import library_packages  # noqa: E402

RUNS = (2, 6, 14)
SHIP_ENV = {**os.environ, "LOFT_RELEASE_PASS_PROBE": "1"}
# A frame of the runtime, of libc or of the probe: an allocation is charged to the first
# frame above these, the function the C backend wrote for a loft function.
RUNTIME = re.compile(r"^(loft_|__wrap_|record$|_?_?(m|c|re)alloc|\?\?)")
# A unit linked `-no-pie` has its code below this address, and every shared library above it.
OWN_TEXT = 1 << 40
CLONE = re.compile(r"(__fr)?(\.(constprop|isra|part|cold|lto_priv)(\.\d+)?)*$")
HEADER = "lane\troutine\tI\tS\tW\tkB_op\tL\tverdict"


class Skip(Exception):
    pass


def build(pkg_dir, bench, a, out):
    """The unit of an in-repo bench (`pkg_dir` None), or of a library's own bench, emitted from
    its package so that the manifest resolves its libraries — `stats.py`'s ship lane, with the
    probe linked in and, unless `--no-lines`, each statement marked with its loft line."""
    unit, exe = os.path.join(out, "alloc_steady.c"), os.path.join(out, "alloc_steady")
    lines = [] if a.no_lines else ["--emit-c-lines"]
    src = "bench/bench.loft" if pkg_dir else os.path.join(BENCH, bench, "bench.loft")
    p = subprocess.run([a.loft, "--emit-c", unit, *lines, "--path", ROOT + "/", src],
                       capture_output=True, text=True, env=SHIP_ENV, cwd=pkg_dir)
    if p.returncode != 0:
        lines = [l for l in (p.stderr or p.stdout).splitlines() if l.strip()]
        raise Skip(f"loft --emit-c: {lines[0] if lines else p.returncode}")
    links, lto = [], []
    if pkg_dir:
        # A library's native part: a `[c] shim` compiled with the unit, as `--ship` builds it,
        # or whatever else the unit's `/* link: */` lines name.
        with open(unit, encoding="utf-8", errors="replace") as f:
            text = f.read()
        links = [arg for line in re.findall(r"/\* link: (.*?) \*/", text)
                 for arg in shlex.split(line)]
        links, lto = stats.shims_as_sources(text, links, out)
        links.append("-ldl")
    p = subprocess.run([a.cc, "-std=gnu11", "-O3", "-g", "-no-pie", *lto, "-o", exe, unit, PROBE,
                        *links, WRAP, "-lm", "-pthread"], capture_output=True, text=True,
                       # Where `loft` ran: the unit names its loft files relative to it, and
                       # the debug information resolves them against the compiler's directory.
                       cwd=pkg_dir or os.path.join(BENCH, bench))
    if p.returncode != 0:
        err = next((l for l in p.stderr.splitlines() if "error" in l), p.stderr[-300:])
        raise Skip(f"{a.cc}: {err}")
    return exe


def run(exe, n, out, cwd):
    """The rows the bench printed, in order, and the probe's intervals and call stacks."""
    trace = os.path.join(out, f"probe_{n}.txt")
    p = subprocess.run([exe, "--n", str(n)], capture_output=True, text=True, timeout=600,
                       cwd=cwd, env={"LOFT_HASH_SEED": "1", **os.environ,
                                     "LOFT_ALLOC_PROBE_OUT": trace})
    if p.returncode != 0:
        raise Skip(f"--n {n} exited {p.returncode}: {(p.stderr or p.stdout)[-200:]}")
    rows = [(l.split("\t")[0], int(l.split("\t")[2])) for l in p.stdout.splitlines()
            if l.count("\t") == 6 and not l.startswith("routine\t")]
    intervals, stacks = {}, collections.defaultdict(dict)
    with open(trace) as f:
        for line in f:
            w = line.split()
            if w[0] == "I":
                intervals[int(w[1])] = (int(w[2]), int(w[3]), int(w[4]), int(w[5]))
            elif w[0] == "S":
                # Only the program's own frames name a stack: libc's sit at an address that
                # moves from run to run, and a stack must be the same one in all three.
                key = tuple(x for x in w[4:] if int(x, 16) < OWN_TEXT)
                seen = stacks[int(w[1])].get(key, (0, 0))
                stacks[int(w[1])][key] = (seen[0] + int(w[2]), seen[1] + int(w[3]))
            elif w[0] == "D":
                raise Skip(f"--n {n}: the probe's stack table overflowed ({w[1]} calls)")
    # Interval 0 ends at the runtime's own start reading; after it each routine is an
    # interval before its loop and the loop itself, and one more follows the last row.  A
    # bench that also times its whole `main` reads the clock once more before the first
    # routine and once after the last.  Either way a routine's interval is as long as the
    # time its row printed — both come from the same two readings — which is the check
    # that a row is paired with its own loop.
    first = {2 * len(rows) + 2: 2, 2 * len(rows) + 4: 3}.get(len(intervals))
    if first is None:
        raise Skip(f"--n {n}: {len(intervals)} clock intervals for {len(rows)} rows "
                   "(a routine reads the clock itself)")
    result = {}
    for i, (name, us) in enumerate(rows):
        calls, nbytes, live, length = intervals[first + 2 * i]
        if length != us:
            raise Skip(f"--n {n}: `{name}` printed {us} us and its interval is {length} us")
        result[name] = dict(calls=calls, bytes=nbytes, live=live,
                            stacks=stacks.get(first + 2 * i, {}))
    return result


def symbolize(exe, addrs):
    """Each return address as its frames, innermost first: [(function, file:line)]."""
    if not addrs:
        return {}
    # The address before a return address is inside the call, so its line is the call's.
    args = [hex(int(x, 16) - 1) for x in addrs]
    p = subprocess.run(["addr2line", "-a", "-f", "-i", "-e", exe, *args],
                       capture_output=True, text=True)
    frames, cur, lines = {}, None, p.stdout.splitlines()
    i = 0
    by_arg = dict(zip(args, addrs))
    while i < len(lines):
        if lines[i].startswith("0x"):
            cur = by_arg.get(hex(int(lines[i], 16)))
            frames[cur] = []
            i += 1
        else:
            frames[cur].append((lines[i], lines[i + 1].split(" ")[0]))
            i += 2
    return frames


def sites(exe, name, r2, r6, top, warm, src_dir):
    """The loft functions behind a routine's calls, most calls first: the steady-state ones
    (a stack whose count grows with `--n`, per op), or with `warm` the ones made while
    warming (a stack whose count is the same at n = 2 and n = 6, in all)."""
    per = {}
    for stack, (calls, nbytes) in r6[name]["stacks"].items():
        c2, b2 = r2[name]["stacks"].get(stack, (0, 0))
        if warm and calls == c2:
            per[stack] = (calls, nbytes)
        elif not warm and calls - c2 > 0:
            per[stack] = ((calls - c2) / 4, (nbytes - b2) / 4)
    frames = symbolize(exe, sorted({a for s in per for a in s}))
    charged = collections.defaultdict(lambda: [0.0, 0.0])
    for stack, (calls, nbytes) in per.items():
        flat = [fr for addr in stack for fr in frames.get(addr, [])]
        # The runtime routines the call went through, innermost first, up to the loft
        # function that asked: which of them took the memory, and for what.
        chain = []
        for fn, _ in flat:
            if not RUNTIME.match(fn):
                break
            fn = CLONE.sub("", fn)
            if fn.startswith("loft_") and fn not in chain:
                chain.append(fn)
        via = " < ".join(chain[:4]) or "-"
        # The innermost loft LINE where the unit carries them (`--emit-c-lines`), else the
        # innermost function the C backend wrote.
        line = next((at for _, at in flat if at.rsplit(":", 1)[0].endswith(".loft")), None)
        owner = next((fn for fn, _ in flat if not RUNTIME.match(fn)), "(runtime)")
        where = f"{shown(line, src_dir)}  {CLONE.sub('', owner)}" if line else CLONE.sub("", owner)
        key = (where, via)
        charged[key][0] += calls
        charged[key][1] += nbytes
    ranked = sorted(charged.items(), key=lambda kv: -kv[1][0])
    return [(fn, via, c, b) for (fn, via), (c, b) in ranked[:top]]


def shown(at, src_dir):
    """`file:line` with the file as a reader would name it: from the repository root, or
    from the directory that holds the library checkouts.  The unit names a file as `loft`
    knew it — the bench's own relative to `src_dir`, where both `loft` and the compiler ran,
    and the standard library's relative to the repository."""
    path, _, line = at.rpartition(":")
    rel = os.path.relpath(os.path.normpath(os.path.join(src_dir, path)), src_dir)
    path = next((c for c in (os.path.join(src_dir, rel), os.path.join(ROOT, rel))
                 if os.path.exists(c)), os.path.join(src_dir, rel))
    for base in (ROOT, os.path.dirname(ROOT)):
        if path.startswith(base + os.sep):
            path = os.path.relpath(path, base)
            break
    return f"{path}:{line}"


def fmt(x):
    return str(int(x)) if x == int(x) else f"{x:.2f}"


def measure(pkg_dir, bench, a):
    out = tempfile.mkdtemp(prefix="alloc_steady_")
    try:
        exe = build(pkg_dir, bench, a, out)
        r2, r6, r14 = (run(exe, n, out, pkg_dir) for n in RUNS)
        src_dir = pkg_dir or os.path.join(BENCH, bench)
        result = []
        for name in r2:
            if a.routine and name not in a.routine:
                continue
            i = r2[name]["calls"]
            s = (r6[name]["calls"] - i) / 4
            s_late = (r14[name]["calls"] - r6[name]["calls"]) / 8
            w = max(0.0, i - 2 * s)
            kb = (r6[name]["bytes"] - r2[name]["bytes"]) / 4 / 1024
            leak = r14[name]["live"] - r2[name]["live"]
            verdict = "none" if s > 0 or s_late > 0 or leak > 0 else "clean"
            row = dict(lane=bench, routine=name, I=i, S=max(s, s_late), W=w, kb=kb, L=leak,
                       verdict=verdict, uneven=s != s_late, sites=[], warm=[])
            if row["S"] > 0 and a.sites:
                row["sites"] = sites(exe, name, r2, r6, a.sites, False, src_dir)
            if a.warm and i > 0:
                row["warm"] = sites(exe, name, r2, r6, a.warm, True, src_dir)
            result.append(row)
        return result
    finally:
        if a.keep:
            print(f"  kept: {out}", file=sys.stderr)
        else:
            shutil.rmtree(out, ignore_errors=True)


def tsv_line(r):
    return "\t".join([r["lane"], r["routine"], fmt(r["I"]), fmt(r["S"]), fmt(r["W"]),
                      f"{r['kb']:.1f}", str(r["L"]), r["verdict"]])


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--only", help="bench numbers or name prefixes (with --libs: package "
                    "names too), comma-separated")
    ap.add_argument("--package", action="append", default=[], metavar="DIR[=NAME]",
                    help="a library's own bench, DIR/bench/bench.loft (repeatable)")
    ap.add_argument("--libs", action="store_true",
                    help="every library bench a checkout holds (make perf-libs)")
    ap.add_argument("--no-suite", action="store_true", help="measure no in-repo bench")
    ap.add_argument("--no-lines", action="store_true",
                    help="emit the unit without loft line markers: sites name functions only")
    ap.add_argument("--routine", help="only these routines, comma-separated")
    ap.add_argument("--sites", type=int, default=3)
    ap.add_argument("--sites-tsv", type=argparse.FileType("w"), metavar="FILE",
                    help="also write the steady-state sites there: lane, routine, calls per "
                         "op, bytes per call, loft line, loft function, runtime chain")
    ap.add_argument("--warm", type=int, default=0, metavar="N",
                    help="also list the N functions that claim most while warming")
    ap.add_argument("--bless", action="store_true", help=f"rewrite {os.path.relpath(TSV, ROOT)}")
    ap.add_argument("--check", action="store_true", help="fail when the table differs from it")
    ap.add_argument("--loft", default=os.environ.get("LOFT_BIN",
                                                     os.path.join(ROOT, "target/release/loft")))
    ap.add_argument("--cc", default=os.environ.get("CC", "cc"))
    ap.add_argument("--keep", action="store_true", help="keep each unit, binary and trace")
    a = ap.parse_args()
    a.routine = set(a.routine.split(",")) if a.routine else None
    only = a.only.split(",") if a.only else None
    benches = sorted(b for b in os.listdir(BENCH) if b[:2].isdigit()
                     and os.path.exists(os.path.join(BENCH, b, "bench.loft"))
                     and (not only or any(b.startswith(o) for o in only)))
    units = [] if a.no_suite else [(None, b) for b in benches]
    # `--only` picks among the library benches too, by package name; a `--package` is kept.
    held = [s for s in (library_packages()[1::2] if a.libs else [])
            if not only or any(s.partition("=")[2].startswith(o) for o in only)]
    for spec in a.package + held:
        pkg_dir, _, name = spec.partition("=")
        units.append((os.path.abspath(pkg_dir), name or os.path.basename(pkg_dir.rstrip("/"))))
    rows, skipped = [], []
    print(f"{'lane':<26}{'routine':<22}{'I':>8}{'S':>10}{'W':>7}{'kB/op':>10}{'L':>5}  verdict")
    for pkg_dir, bench in units:
        try:
            got = measure(pkg_dir, bench, a)
        except (Skip, subprocess.TimeoutExpired) as e:
            skipped.append((bench, str(e)))
            continue
        for r in got:
            rows.append(r)
            print(f"{r['lane']:<26}{r['routine']:<22}{fmt(r['I']):>8}{fmt(r['S']):>10}"
                  f"{fmt(r['W']):>7}{r['kb']:>10.1f}{r['L']:>5}  {r['verdict']}"
                  f"{'  (S differs between n=2..6 and n=6..14)' if r['uneven'] else ''}")
            for fn, via, calls, nbytes in r["sites"]:
                print(f"{'':<26}  {fmt(calls):>10}/op {nbytes / 1024:>9.1f} kB  {fn}  via {via}")
                if a.sites_tsv:
                    a.sites_tsv.write(f"{r['lane']}\t{r['routine']}\t{fmt(calls)}\t"
                                      f"{nbytes / calls:.0f}\t{fn.replace('  ', chr(9))}\t{via}\n")
            for fn, via, calls, nbytes in r["warm"]:
                print(f"{'':<26}  {fmt(calls):>7} once {nbytes / 1024:>9.1f} kB  {fn}  via {via}")
        sys.stdout.flush()
    count = collections.Counter(r["verdict"] for r in rows)
    print(f"\n{len(rows)} routines: {count['clean']} clean, {count['none']} none")
    for bench, why in skipped:
        print(f"skipped {bench}: {why}")
    table = [HEADER] + [tsv_line(r) for r in rows]
    if a.bless:
        with open(TSV, "w") as f:
            f.write("# GENERATED by bench/portal/alloc_steady.py --bless — never edited.\n")
            f.write("\n".join(table) + "\n")
    if a.check:
        with open(TSV) as f:
            known = {tuple(l.split("\t")[:2]): l for l in f.read().splitlines()
                     if l and not l.startswith("#") and l != HEADER}
        bad = [(known.get(tuple(l.split("\t")[:2]), "(no row)"), l) for l in table[1:]
               if known.get(tuple(l.split("\t")[:2])) != l]
        for was, now in bad:
            print(f"differs from {os.path.relpath(TSV, ROOT)}:\n  was {was}\n  now {now}")
        # A lane the table has rows for and this run could not measure is a difference too.
        lost = [bench for bench, _ in skipped if any(k[0] == bench for k in known)]
        for bench in lost:
            print(f"{os.path.relpath(TSV, ROOT)} has rows for {bench}, which was skipped")
        if bad or lost:
            sys.exit(1)


if __name__ == "__main__":
    main()
