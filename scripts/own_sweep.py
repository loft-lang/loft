#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Does the static ownership checker see every store fault the runtime sees?

Runs language-suite cells on the interpreter with the static checker on
(`LOFT_OWN_ORACLE=check-records`, the store records and the scope check) and the runtime fault detectors armed
(`LOFT_LEAK_CHECK`, `LOFT_STRICT_STORES`, `LOFT_POISON`), once per lowering
switch asked for.  A `LOFT_NO_*` switch turns one of the compiler's ownership
lowerings off, so it re-creates a class of defect on today's build.

Each run gets one verdict:

  MISS    the runtime found a leak, a use after free, a refused wrong free or a value
          released twice,
          and the checker reported nothing: a hole in the checker
  CAUGHT  both found something
  MASKED  a switched run whose checker findings are all ones the same cell
          already has with no switch: the fault is new, the checker said
          nothing new — a MISS hidden behind a false finding
  STATIC  only the checker found something (a false finding, or a fault this
          run did not reach)
  CRASH   the run ended by a signal or a panic, and neither a detector nor the checker named
          a fault: what it would have found is unknown, so this is never CLEAN
  CLEAN   neither found anything

A refusal cell (`@EXPECT_ERROR`) never runs under --tests, so a switched run of one is
compiled only (`--emit-image`, the compile-only report): an expected refusal that the switch
lifts is the fault (kind `unrefused`), and the checker must report the defect the compiler
refused.

With --wrong a failed test counts as a run-time fault too (kind `wrong`), so a check
that reports a wrong answer before it runs (`store-out-of-scope`, @FR-B-Scope) is
scored; without it a wrong answer is no fault, as before.

A switched run is judged against the cell's no-switch run when the sweep has one
(`--switch ''` beside the others): only its NEW findings answer its faults.

  scripts/own_sweep.py --chapter ownership
  scripts/own_sweep.py --switch '' --switch LOFT_NO_JOIN_OWN --out sweep.tsv
  scripts/own_sweep.py --cell path/to/prog.loft     # any program, not only cells
  scripts/own_sweep.py --wrong --chapter binding     # a failed test is a fault too

The table goes to --out (TSV); the summary and every MISS and MASKED go to stdout.
"""

import argparse
import collections
import concurrent.futures
import os
import re
import subprocess
import sys
import tempfile

try:  # POSIX only: Windows has no `resource`, and runs without the memory cap
    import resource
except ImportError:
    resource = None
import json

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

FAULTS = [
    # A leak that grows per call and is released at exit crosses a cell's `@STORE_LIMIT`
    # ceiling (armed below, as the suite runner arms it) before the exit report can see it.
    ("leak", re.compile(r"store\(s\) not freed at exit|stores not freed at program exit"
                        r"|store table exhausted")),
    # A read through a freed store: named by strict stores, or caught by the poisoned
    # record number (`LOFT_POISON` fills a freed record, so its reference reads as corrupt).
    # The strict child-record check (`Stores::ref_from_child_rec`) is the same fault reached
    # through a child's number: under `LOFT_POISON` it can fire before any access report.
    # A vector whose backing record reads the poison fill as its size word (0xDEADBEEF, signed)
    # is the same fault reached through an append (`vector_append`'s refusal).
    ("uaf", re.compile(r"USE AFTER FREE|use-after-free \(LOFT_UAF\)|the reference is corrupt"
                       r"|strict stores: the child-record field|whose size word is -559038737")),
    ("wrong-free", re.compile(r"loft: BUG \(#(?:306|405)\)")),
    # A free of an already-freed store (`LOFT_DOUBLE_FREE`'s census): harmless only while
    # nothing takes the slot in between, so the compiler removes it (STORE_RECORDS.md).
    # A drop hook run again on a value already released (`@FR-H-DropOnce`'s run-time check,
    # the same words on both backends).
    ("drop-twice", re.compile(r"a value was released twice")),
    ("re-free", re.compile(r"\[double-free\] [1-9][0-9]* re-free"
                           # the C runtime's refusal of the same free (`loft_free_ref`)
                           r"|a store was freed twice")),
]
# The interpreter's own end, not a loft assertion's: a panic, or a signal it reports itself.
PANIC = re.compile(r"panicked at |caught signal|SIGSEGV|SIGABRT|overflowed its stack", re.I)
# A checker finding: the store records' (`RED`) or the heap graphs' (`SHAPE … store-<kind>`;
# a `SHAPE <fn>: gave up` line is none) — one checker, two layers (@PLN237 H1).
RED = re.compile(r"^(?:RED |SHAPE [^:]*: store-)", re.M)
# The kind of each checker finding (`RED <fn>: store-<kind> …`).
RED_KIND = re.compile(r"^(?:RED|SHAPE) [^:]*: store-([a-z-]+)", re.M)
# One finding's identity across two builds of one program: its line, with the numbers a
# lowering switch can shift (store numbers, compiler temporaries) taken out.
RED_LINE = re.compile(r"^(?:RED .*|SHAPE [^:]*: store-.*)$", re.M)
RED_VOLATILE = re.compile(r"#\d+|\b(_{1,3}[a-z][a-z0-9]*_)\d+\b")


def red_identity(line):
    return RED_VOLATILE.sub(lambda m: m.group(1) + "N" if m.group(1) else "#N", line)
# Which checker kinds answer a runtime fault kind: a CAUGHT whose findings answer none of the
# run's faults is a coincidence, and `matched` says so.
ANSWERS = {"uaf": {"use-after-end", "wrong-end", "re-free", "double-end", "unwritten-read"},
           "wrong": {"out-of-scope", "use-after-end", "copied-lease", "reset-read", "hook-lost", "null-buffer",
                     "read-emptied", "unwritten-read"},
           "re-free": {"re-free", "double-end", "wrong-end", "unwritten-free",
                       "parameter-answer"},
           # A bind the C writer lowered unlike the IR's decision (`store-diverge`,
           # @FR-O-NoDiverge): a store the records never see, so a leak or a free of it.
           "leak": {"leak", "reset-read", "diverge"},
           # A refusal the switch lifted: any store finding answers it (a refusal cell's
           # switched run is compiled only, so no run names the fault's kind).
           "unrefused": {"use-after-end", "wrong-end", "re-free", "double-end", "leak",
                         "unwritten-free", "out-of-scope", "copied-lease", "reset-read", "hook-lost"},
           # A release of a slot nothing wrote frees the frame's leftover: the stack store
           # (refused) or a stale reference's store (a re-free) — loft#2759.
           "wrong-free": {"wrong-end", "unwritten-free"},
           # One value whose hook runs twice: two hooks on one store, or a copy that shares
           # its source's lease.
           "drop-twice": {"hook-twice", "hook-unbuilt", "copied-lease", "double-end"}}


def matched(faults, red_kinds):
    """Does every runtime fault kind have a finding of a kind that answers it?

    A wrong value beside a store fault (`uaf,wrong`) is that fault's symptom: answering the
    store fault answers it."""
    rk = set(filter(None, red_kinds.split(",")))
    fs = [f for f in faults.split(",") if f]
    if "wrong" in fs and len(fs) > 1:
        fs.remove("wrong")
    return all(ANSWERS.get(f, set()) & rk for f in fs)
ARMED = re.compile(r"@ARMED:(.*)")
# A cell's `// @STORE_LIMIT: n`: the store ceiling its leak crosses (`loft-suite run` arms it).
STORE_LIMIT = re.compile(r"^\s*//\s*@STORE_LIMIT:\s*(\d+)", re.M)
# The checker mode: the store records (`check-records`, with the scope check).
ORACLE = ["check-records"]
# `--wrong`: a failed test is a run-time fault of kind `wrong`.
WRONG = [False]
# `--native`: each cell runs as a C program (`loft --native`, its `main`), so a defect only the
# C pipeline makes — a call's buffer minted before the call, then its guard removed
# (`opt::buffer_guards`) — is in the program the checker reads.  The interpreter's `--tests`
# never pools that buffer (1586's `built1586`, STORE_RECORDS.md § Every new defect).
NATIVE = [False]
FAILED_TEST = re.compile(r"^test result: FAILED", re.M)
ARMED_SWITCH = re.compile(r"\b(LOFT_[A-Z0-9_]+)=([^\s`.,;)]+)")


def cells_of(suite, chapter):
    base = os.path.join(suite, "rules", chapter) if chapter else os.path.join(suite, "rules")
    out = []
    for d, _, fs in os.walk(base):
        out += [os.path.join(d, f) for f in fs if f.endswith(".loft")]
    return sorted(out)


def cap_memory():
    """Each run gets 8 GB of address space: a runaway analysis fails its own run instead of
    pushing the machine into the out-of-memory killer."""
    if resource is None:
        return
    limit = 8 * 1024 ** 3
    try:
        resource.setrlimit(resource.RLIMIT_AS, (limit, limit))
    except ValueError:
        # macOS refuses an address-space cap ("current limit exceeds maximum limit"): the run
        # goes uncapped there rather than failing before it starts.
        pass


def run(loft, cell, switch, timeout):
    env = dict(os.environ)
    env.update(
        LOFT_TIMEOUT=str(timeout),
        LOFT_LEAK_CHECK="1",
        LOFT_STRICT_STORES="1",
        LOFT_POISON="1",
        LOFT_DOUBLE_FREE="1",
        LOFT_OWN_ORACLE=ORACLE[0],
        LOFT_NO_CACHE="1",
    )
    # The faults as data (`LOFT_FAULT_LOG`, src/fault_log.rs): one JSON line per fault, read
    # by kind.  The text patterns below stay as the fallback for a binary that predates it.
    fd, fault_log = tempfile.mkstemp(prefix="own_sweep_", suffix=".jsonl")
    os.close(fd)
    env["LOFT_FAULT_LOG"] = fault_log
    try:
        with open(cell, encoding="utf-8", errors="replace") as fh:
            src = fh.read()
        for line in ARMED.findall(src):
            env.update(ARMED_SWITCH.findall(line))
        limit = STORE_LIMIT.search(src)
        if limit:
            env["LOFT_STORE_LIMIT"] = limit.group(1)
            # The ceiling counts LIVE stores only where a freed number is reused; strict stores
            # never reuse one, so a clean loop would cross it and read as a leak.
            env.pop("LOFT_STRICT_STORES", None)
    except OSError:
        pass
    # `LOFT_NO_A+LOFT_NO_B`: a pairing that names two cures (`catches_records.py`) sets both.
    for sw in filter(None, (switch or "").split("+")):
        env[sw] = "1"
    try:
        with open(cell, encoding="utf-8", errors="replace") as fh:
            refusal = "@EXPECT_ERROR" in fh.read()
    except OSError:
        refusal = False
    if refusal and switch:
        return run_refusal(loft, cell, switch, timeout, env, fault_log)
    try:
        mode = ["--native"] if NATIVE[0] else ["--tests"]
        p = subprocess.run([loft, *mode, cell], env=env, capture_output=True, text=True,
                           errors="replace", timeout=timeout + 10, cwd=os.path.dirname(cell),
                           preexec_fn=cap_memory if resource is not None else None)
        out = p.stdout + p.stderr
    except subprocess.TimeoutExpired:
        os.unlink(fault_log)
        return cell, switch, "timeout", 0, "", "", ()
    kinds = [k for k, rx in FAULTS if rx.search(out)]
    # The checker itself panicked: the compile died, so no fault and no finding would read
    # CLEAN — a fault of the checker's own, which no finding answers (a MISS).
    if "panicked at src/store_records" in out:
        kinds.append("checker-panic")
    elif crashed(p.returncode, out):
        kinds.append("crash")
    if WRONG[0] and FAILED_TEST.search(out):
        kinds.append("wrong")
    for k in logged_kinds(fault_log):
        if k not in kinds:
            kinds.append(k)
    os.unlink(fault_log)
    reds = len(RED.findall(out))
    first_red = next((ln for ln in out.splitlines() if RED.match(ln)), "")
    red_kinds = ",".join(sorted(set(RED_KIND.findall(out))))
    red_lines = tuple(red_identity(ln) for ln in RED_LINE.findall(out))
    return cell, switch, ",".join(kinds), reds, first_red, red_kinds, red_lines


def crashed(returncode, out):
    """Did the run end by a signal (raw, or as a shell reports one) or a Rust panic?"""
    return returncode < 0 or 128 < returncode < 160 or returncode == 101 or PANIC.search(out)


def run_refusal(loft, cell, switch, timeout, env, fault_log):
    """A refusal cell's switched run: compiled only, each expected refusal it lifted the fault.

    Compiled without the switch as well: a cell holds many refusals, and one the switch leaves
    alone keeps the compile failing.  A compile that fails and names no error fell over, which
    is no reading of the cell."""
    os.unlink(fault_log)
    plain = {k: v for k, v in env.items() if k not in switch.split("+")}
    try:
        whole = compile_only(loft, cell, timeout, plain)
        p = compile_only(loft, cell, timeout, env)
    except subprocess.TimeoutExpired:
        return cell, switch, "timeout", 0, "", "", ()
    out = p.stdout + p.stderr
    with open(cell, encoding="utf-8", errors="replace") as fh:
        expected = EXPECTED.findall(fh.read())
    gone = p.returncode == 0 or lifted(expected, whole.stdout + whole.stderr, out)
    kinds = ["unrefused"] if gone else []
    if any(r.returncode != 0 and not REFUSED.search(r.stdout + r.stderr) for r in (whole, p)):
        kinds.append("crash")
    reds = len(RED.findall(out))
    first_red = next((ln for ln in out.splitlines() if RED.match(ln)), "")
    red_kinds = ",".join(sorted(set(RED_KIND.findall(out))))
    red_lines = tuple(red_identity(ln) for ln in RED_LINE.findall(out))
    return cell, switch, ",".join(kinds), reds, first_red, red_kinds, red_lines


def compile_only(loft, cell, timeout, env):
    """Compile `cell` and run nothing."""
    fd, image = tempfile.mkstemp(prefix="own_sweep_", suffix=".img")
    os.close(fd)
    try:
        return subprocess.run([loft, "--emit-image", image, cell], env=env, capture_output=True,
                              text=True, errors="replace", timeout=timeout + 10,
                              cwd=os.path.dirname(cell),
                              preexec_fn=cap_memory if resource is not None else None)
    finally:
        os.unlink(image)


# An error the compile names, and the text a cell expects of one.
REFUSED = re.compile(r"^error(?:\[[^\]]*\])?: .*", re.M | re.I)
EXPECTED = re.compile(r"^\s*// @EXPECT_ERROR: *(.*\S)", re.M)


def lifted(expected, before, after):
    """The `expected` texts that fewer errors of `after` hold than of `before`."""
    def count(text, out):
        return sum(text in ln for ln in REFUSED.findall(out))
    return [t for t in sorted(set(expected)) if count(t, after) < count(t, before)]


def new_findings(red_lines, baseline):
    """The findings in `red_lines` that `baseline` (the same cell, no switch) lacks."""
    left = collections.Counter(baseline)
    out = []
    for ln in red_lines:
        if left[ln]:
            left[ln] -= 1
        else:
            out.append(ln)
    return out


# A fault-log kind as this sweep names it.
LOGGED = {"use-after-free": "uaf", "corrupt-reference": "uaf", "leak": "leak",
          "wrong-free": "wrong-free", "re-free": "re-free"}


def logged_kinds(path):
    """The fault kinds a run wrote to its `LOFT_FAULT_LOG`, in this sweep's names."""
    kinds = []
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            for line in fh:
                try:
                    k = LOGGED.get(json.loads(line).get("kind", ""), "")
                except ValueError:
                    continue
                if k and k not in kinds:
                    kinds.append(k)
    except OSError:
        pass
    return kinds


def compare(before_path, rows):
    """Print every cell × switch whose verdict or red count differs from `before_path`."""
    before = {}
    with open(before_path, encoding="utf-8") as fh:
        for line in fh:
            f = line.rstrip("\n").split("\t")
            if len(f) >= 5 and f[0] != "verdict":
                before[(f[4], f[1])] = (f[0], f[3])
    worse = better = 0
    rank = {"CLEAN": 0, "CAUGHT": 1, "STATIC": 2, "MASKED": 3, "MISS": 3, "TIMEOUT": 4, "CRASH": 4}
    for cell, sw, _kinds, reds, _first, v, _rk in rows:
        key = (os.path.relpath(cell, ROOT), sw)
        old = before.get(key)
        if old is None or old == (v, str(reds)):
            continue
        was = rank.get(old[0], 9), int(old[1] or 0)
        now = rank.get(v, 9), reds
        mark = "better" if now < was else "WORSE"
        worse += mark == "WORSE"
        better += mark == "better"
        print(f"{mark:7} {old[0]}({old[1]}) -> {v}({reds})  {sw or '-'}  {key[0]}")
    print(f"compare: {better} better, {worse} worse against {before_path}")
    return worse


def verdict(kinds, reds):
    if kinds == "timeout":
        return "TIMEOUT"
    # A crash that a detector or the checker explains is their finding; alone it is no answer.
    if kinds == "crash" and not reds:
        return "CRASH"
    if kinds and reds:
        return "CAUGHT"
    if kinds:
        return "MISS"
    if reds:
        return "STATIC"
    return "CLEAN"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--suite", default=os.environ.get("LOFT_SUITE_DIR", os.path.join(ROOT, "..", "loft-suite")))
    ap.add_argument("--chapter", default="")
    ap.add_argument("--cell", action="append", default=[], help="a program to run (repeatable)")
    ap.add_argument("--switch", action="append", default=None,
                    help="a LOFT_NO_* switch to set ('' = none); repeatable, default: none")
    ap.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    ap.add_argument("--timeout", type=int, default=60)
    ap.add_argument("--out", default="")
    ap.add_argument("--compare", default="",
                    help="a previous --out table: print each run whose verdict or red count changed")
    ap.add_argument("--oracle", default="check-records", choices=["check-records"],
                    help="the static checker: the store records, the one there is")
    ap.add_argument("--wrong", action="store_true",
                    help="a failed test is a run-time fault (kind `wrong`)")
    ap.add_argument("--native", action="store_true",
                    help="run each cell as a C program (`loft --native`), not on the interpreter")
    a = ap.parse_args()
    WRONG[0] = a.wrong
    NATIVE[0] = a.native
    # Each cell runs from its own directory, so a relative binary path is resolved here.
    a.loft = os.path.abspath(a.loft)
    def resolve(c):
        # A cell is named from the working directory or from the suite (`rules/...`).
        for base in (os.getcwd(), os.path.abspath(a.suite)):
            path = os.path.join(base, c)
            if os.path.isfile(path):
                return os.path.abspath(path)
        sys.exit(f"own_sweep: no program {c} here or under {a.suite}")
    cells = [resolve(c) for c in a.cell] or cells_of(os.path.abspath(a.suite), a.chapter)
    switches = a.switch if a.switch is not None else [""]
    # One cell's runs go in sequence on one worker: a cell writes its files (a trace) beside
    # itself, so two of its switches at once read each other's writes and both answer wrong.
    def runs_of(c):
        return [run(a.loft, c, s, a.timeout) for s in switches]
    results = []
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as ex:
        results = [r for rs in ex.map(runs_of, cells) for r in rs]
    # A switched run answers its faults only with findings its cell's no-switch run lacks.
    baseline = {r[0]: r[6] for r in results if r[1] == "" and r[2] != "timeout"}
    rows = []
    for r in results:
        v, rk = verdict(r[2], r[3]), r[5]
        if v == "CAUGHT" and r[1] and r[0] in baseline:
            fresh = new_findings(r[6], baseline[r[0]])
            rk = ",".join(sorted({k for ln in fresh for k in RED_KIND.findall(ln)}))
            if not fresh:
                v = "MASKED"
        rows.append(r[:5] + (v, rk))
    if a.out:
        with open(a.out, "w", encoding="utf-8") as fh:
            fh.write("verdict\tswitch\tfaults\treds\tcell\tfirst_red\tred_kinds\tmatched\n")
            for cell, sw, kinds, reds, first, v, rk in rows:
                m = "" if v != "CAUGHT" else ("yes" if matched(kinds, rk) else "no")
                fh.write(f"{v}\t{sw}\t{kinds}\t{reds}\t{os.path.relpath(cell, ROOT)}\t{first}\t{rk}\t{m}\n")
    tally = {}
    for _c, _s, kinds, _r, _f, v, rk in rows:
        tally[v] = tally.get(v, 0) + 1
        if v == "CAUGHT" and not matched(kinds, rk):
            tally["UNMATCHED"] = tally.get("UNMATCHED", 0) + 1
    print("  ".join(f"{k}={tally[k]}" for k in sorted(tally)) + f"  over {len(rows)} run(s)")
    for cell, sw, kinds, reds, _, v, _rk in rows:
        if v in ("MISS", "MASKED", "TIMEOUT", "CRASH"):
            print(f"{v:7} {sw or '-':28} {kinds:16} {os.path.relpath(cell, ROOT)}")
    worse = compare(a.compare, rows) if a.compare else 0
    return 1 if tally.get("MISS") or tally.get("MASKED") or tally.get("CRASH") or worse else 0


if __name__ == "__main__":
    sys.exit(main())
