#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Loft in loft built with `--ship`, beside the Rust loft: what the same work costs on both.

    scripts/ship_compare.py --loft target/release/loft [--tools DIR] [--out DIR] [--base TABLE.tsv]
    scripts/ship_compare.py --list             the programs (`selfhost/compare/ship-programs.tsv`)
    scripts/ship_compare.py --build TOOL --tools DIR     build one tool into DIR/TOOL
    scripts/ship_compare.py --key TOOL                   what names that build: the digest of its inputs

The bar: loft in loft, optimised, does not have to be quicker than the Rust loft, and it must not
be a lot slower.  The other checks run tools compiled file by file at a light level; their times
say whether a step meets its limit, and nothing about what ships.

Each program goes through the Rust loft as one process, and through `lil_elab`, `lil_middle` and
`lil_vm` (or `cgen`, for the C).  They run one at a time.  Rust's front end is one step, so the
ratio is of the whole chain; the steps of loft in loft stand apart beside it.

Without `--tools` each tool is built here with `--ship`, or taken from the cache.  `--tools DIR`
takes what `--build` left there: `DIR/<tool>/<tool>`, whose function names `perf` can read, and
`about.json` with its commit, the digest of its inputs and what the build cost.  A tool that is not there could not be built: the programs that
need it are told as not compared, with the reason `--build` kept, and the others are compared.

The first column that counts is instructions, in 10^9: they are the same in every run.  Where the
machine does not count them, as most of GitHub's do not, a dash stands there and the ratio is of the
processor time, the lowest of `--runs` runs; a step of more than 20 s runs once.  `--base` is the table of an earlier run; its change is
told in the same measure, and only where both have it.

Exit 0 when each program ran on both sides with the same answer, whatever the ratio; 1 when an
answer differs, a step fails, or there is no table.
"""
import argparse
import ctypes
import json
import os
import platform
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time

try:
    import resource
except ImportError:  # Windows has none: there only --help, --list and --key answer
    resource = None

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "selfhost", "bench"))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
import scratch  # noqa: E402

PROGRAMS = os.path.join(ROOT, "selfhost", "compare", "ship-programs.tsv")
LAST = {"run": "lil_vm", "tests": "lil_vm", "c": "cgen"}
# The stages every program passes, and what ends each kind of work.
TOOLS = tuple(dict.fromkeys([*scratch.STAGES, *LAST.values()]))
COLS = ["work", "program", "step", "instructions", "cpu_ms", "peak_kib"]
# The libraries a test of `selfhost/tests` is compiled with (`run_selfhost_tests.py`).
SELFHOST_LIBS = ["selfhost/src", "selfhost/crt/src",
                 *(f"lib/{n}/src" for n in ("loft_syntax", "loft_ir", "loft_opt", "loft_bgen", "loft_vm", "loft_cgen", "process", "loft_testkit"))]
STACK = 256 << 20
# `perf_event_open`'s number, by machine; elsewhere the instructions are not counted.
SYSCALL = {"x86_64": 298, "aarch64": 241}


def counter():
    """A counter of the instructions, in user space, of every process started from now on and its
    children: a file to read, or `None` where the machine or the kernel does not count them."""
    nr = SYSCALL.get(platform.machine()) if sys.platform == "linux" else None
    if nr is None:
        return None
    # `perf_event_attr`: a hardware event, 112 bytes, the instructions; then disabled until the
    # exec, inherited, without the kernel and the hypervisor.
    flags = 1 | 1 << 1 | 1 << 5 | 1 << 6 | 1 << 12
    attr = struct.pack("IIQQQQQ", 0, 112, 1, 0, 0, 0, flags).ljust(112, b"\0")
    fd = ctypes.CDLL(None, use_errno=True).syscall(nr, attr, 0, -1, -1, 8)
    return fd if fd >= 0 else None


def _raise_stack():
    _, hard = resource.getrlimit(resource.RLIMIT_STACK)
    resource.setrlimit(resource.RLIMIT_STACK, (STACK if hard == resource.RLIM_INFINITY else min(STACK, hard), hard))


def once(cmd, env, cwd, timeout):
    """One process: `(exit or None for one that was ended at `timeout`, instructions or None, processor ms, peak KiB, what it printed, what it said)`."""
    fd = counter()
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=out, stderr=err, env=env, cwd=cwd,
                             preexec_fn=_raise_stack)
        try:
            ended = threading.Event()
            timer = threading.Timer(timeout, lambda: (ended.set(), p.kill()))
            timer.start()
            _, status, use = os.wait4(p.pid, 0)
        finally:
            timer.cancel()
        p.returncode = os.waitstatus_to_exitcode(status)
        texts = []
        for f in (out, err):
            f.seek(0)
            texts.append(f.read().decode("utf-8", "replace"))
    count = None
    if fd is not None:
        count = struct.unpack("Q", os.read(fd, 8))[0]
        os.close(fd)
    return None if ended.is_set() else p.returncode, count or None, round((use.ru_utime + use.ru_stime) * 1000), use.ru_maxrss, *texts


# A step above this many processor ms runs once: the noise is small beside it.
LONG = 20_000


def measured(cmd, env, cwd, timeout, runs, warm):
    """`once`, repeated where nothing counts the instructions: the lowest processor time stands.
    `warm` runs it once before: the first run of a program with a C library compiles that library."""
    if warm:
        once(cmd, env, cwd, timeout)
    best = once(cmd, env, cwd, timeout)
    for _ in range(runs - 1 if best[1] is None and best[0] is not None and best[0] >= 0 and best[2] < LONG else 0):
        again = once(cmd, env, cwd, timeout)
        if again[2] < best[2]:
            best = again
    return best


def untimed(line):
    """A line of a program of `bench/` without the times it measured of itself."""
    cells = line.split("\t")
    if len(cells) == 7:  # routine, iters, us, ns_op, px, ns_px, hash
        return cells[0], cells[1], cells[4], cells[6]
    return re.sub(r"^time: \d+ms ", "time: ", line)


def answer(work, code, out):
    """What is compared: a program's exit and output; of a test run each test's verdict."""
    if work != "tests":
        return code, [untimed(x) for x in out.splitlines()]
    lines = [x.strip() for x in out.splitlines()]
    kept = [re.split(r"\s+[—(]", x)[0] for x in lines if re.match(r"(ok|FAIL)\b", x)]
    kept = [f"{x.split()[0]} {x.split()[1].rsplit('/', 1)[-1]}" for x in kept if len(x.split()) > 1]
    return code != 0, sorted(kept) + [m[0] for x in lines if (m := re.match(r"test result: .*? total", x))]


def commands(work, prog, tools, std, t):
    """`(Rust's command, [(step, command)])` of one row of the list."""
    tools = {t: "" for t in TOOLS} | tools
    raw, closed, c = (os.path.join(t, n) for n in ("raw", "closed", "loft.c"))
    if work == "tests":
        libs = [a for d in SELFHOST_LIBS for a in ("--lib", os.path.join(ROOT, d))]
        m1, m2 = os.path.join(t, "m1.tsv"), os.path.join(t, "m2.tsv")
        return ([tools["loft"], "--interpret", "--tests", *libs, prog],
                [("lil_elab", [tools["lil_elab"], "--batch-tests", *libs, t, m1, std, prog]),
                 ("lil_middle", [tools["lil_middle"], "--batch-close", m1, m2, std]),
                 ("lil_vm", [tools["lil_vm"], "--batch-run", "--cli-mode", m2, std])])
    mode = ["--mode", "pure"] if work == "run" else []
    chain = [("lil_elab", [tools["lil_elab"], "--emit-raw", *mode, raw, prog, std]),
             ("lil_middle", [tools["lil_middle"], "--close", raw, closed, std])]
    if work == "run":
        return [tools["loft"], "--interpret", prog], [*chain, ("lil_vm", [tools["lil_vm"], "--pure", closed, prog])]
    return ([tools["loft"], "--ship", "--native-emit", os.path.join(t, "rust.c"), prog],
            [*chain, ("cgen", [tools["cgen"], closed, c, os.path.join(ROOT, "src", "c")])])


def first_error(out, err):
    """The first line with which loft in loft says why its answer differs, or nothing."""
    told = [x.strip() for x in f"{err}\n{out}".splitlines() if re.match(r"\s*(error\b|FAIL\b|panicked)", x, re.I)]
    return re.sub(r"\s+", " ", next((x for x in told if not x.startswith("FAIL")), (told or [""])[0]))[:300]


def said(text):
    lines = [x.strip() for x in text.splitlines() if x.strip()]
    told = [x for x in lines if re.search(r"error|refused|stopped|cannot|panick", x)]
    return re.sub(r"\s+", " ", (told or lines or ["no message"])[-1])[:160]


def compare(work, prog, tools, missing, std, env, timeout, runs, warm):
    """The rows of one program and what is wrong with it: `None`, or a line."""
    lacks = [t for t in (*scratch.STAGES[:2], LAST[work]) if t in missing]
    rows, wrong, chain_out = [], None, None
    with tempfile.TemporaryDirectory(prefix="ship-") as t:
        there = os.path.join(ROOT, prog)
        cwd = os.path.join(ROOT, "selfhost") if work == "tests" else t
        rust, chain = commands(work, there, tools, std, t)
        loft_env = {**env, **({"LOFT_SHIP": "1", "LOFT_RELEASE_PASS_PROBE": "1"} if work == "c" else {})}

        def one(step, cmd, e):
            got = measured(cmd, e, cwd, timeout, runs, warm and step in ("rust", LAST[work]))
            rows.append(dict(zip(COLS, (work, prog, step, got[1] or "", got[2], got[3]))))
            return got
        code, *_, out, err = one("rust", rust, env)
        if code is None:
            return rows, f"the Rust loft was ended after {timeout} s"
        want = answer(work, code, out)
        if work == "c" and code != 0:
            return rows, f"the Rust loft writes no C: {said(err)}"
        if lacks:
            return rows, None
        for step, cmd in chain:
            code, *_, chain_out, err = one(step, cmd, loft_env)
            last = step == LAST[work]
            if code is None:
                return rows, f"{step} was ended after {timeout} s"
            if code < 0 or (code != 0 and (not last or work == "c")):
                return rows, f"{step} " + (f"ended on signal {-code}" if code < 0 else f"failed: {said(err)}")
        if work != "c" and answer(work, code, chain_out) != want:
            wrong = ": ".join(filter(None, ("another answer than the Rust loft", first_error(chain_out, err))))
    return rows, wrong


def cost(rows, step_filter):
    """The instructions, the processor ms and the peak of the rows `step_filter` keeps."""
    kept = [r for r in rows if step_filter(r["step"])]
    if not kept:
        return None
    count = sum(int(r["instructions"]) for r in kept) if all(r["instructions"] for r in kept) else None
    return count, sum(int(r["cpu_ms"]) for r in kept), max(int(r["peak_kib"]) for r in kept)


def ratio(a, b):
    """How many times `b` the cost `a` is, by instructions where both have them."""
    if a is None or b is None:
        return None
    k = 0 if a[0] and b[0] else 1
    return a[k] / b[k] if b[k] else None


def compared(rows, wrong):
    """What the table is worth, in one line, and whether a row of it compares nothing: a report
    without a single ratio is as green as a full one, so it says so where one looks first."""
    steps = {}
    for r in rows:
        steps.setdefault((r["work"], r["program"]), set()).add(r["step"])
    full = [k for k, got in steps.items() if LAST[k[0]] in got and k not in wrong]
    short = len(full) < len(steps) or not steps
    return (f"**{len(full)} of {len(steps)} programs were compared.**"
            + ("  The others say nothing about the ratio; the reason is under the tables." if short else "")), short


def report(rows, wrong, missing, builds, base):
    """The table, as a run's page shows it."""
    keys = list(dict.fromkeys((r["work"], r["program"]) for r in rows))
    by = lambda table, key: [r for r in table if (r["work"], r["program"]) == key]
    giga = lambda c: f"{c / 1e9:.1f}" if c else "–"
    times = lambda x: f"{x:.2f}" if x else "–"
    counted = any(r["instructions"] for r in rows)
    out = [compared(rows, wrong)[0], "", "## Loft in loft with `--ship`, beside the Rust loft", "",
           "Both are optimised in full.  `ratio` is loft in loft over Rust, of the "
           + ("instructions" if counted else "processor time: this machine does not count instructions, and each figure is the lowest of its runs") + ".",
           "", "| work | program | Rust: 10^9 instr. | CPU s | peak MB | loft in loft: 10^9 instr. | CPU s | peak MB | ratio |"
           + (" was |" if base else ""), "|---|---|---|---|---|---|---|---|---|" + ("---|" if base else "")]
    for key in keys:
        mine, before = by(rows, key), by(base, key)
        rust, loft = cost(mine, lambda s: s == "rust"), cost(mine, lambda s: s != "rust")
        cells = []
        for c in (rust, loft):
            cells += [giga(c[0]), f"{c[1] / 1000:.1f}", f"{c[2] / 1024:.0f}"] if c else ["–"] * 3
        line = f"| {key[0]} | `{key[1]}` | " + " | ".join(cells) + " | "
        if loft is None:
            line += "not compared |"
        elif LAST[key[0]] not in {r["step"] for r in mine}:
            line += "not finished |"
        else:
            line += "another answer |" if key in wrong else f"{times(ratio(loft, rust))} |"
        if base:
            line += f" {times(ratio(cost(before, lambda s: s != 'rust'), cost(before, lambda s: s == 'rust')))} |"
        out.append(line)
    out += ["", "| work | program | step | 10^9 instr. | CPU s | peak MB |", "|---|---|---|---|---|---|"]
    out += [f"| {r['work']} | `{r['program']}` | {r['step']} | {giga(int(r['instructions'] or 0))} | {int(r['cpu_ms']) / 1000:.1f} | {int(r['peak_kib']) / 1024:.0f} |"
            for r in rows if r["step"] != "rust"]
    if builds:
        out += ["", "| build | |", "|---|---|", *(f"| `{t}` | {b} |" for t, b in builds.items())]
    if missing:
        out += ["", "Not built, so not compared: " + "; ".join(f"`{t}`, {w}" for t, w in missing.items()) + "."]
    if wrong:
        out += ["", "**Wrong:**", "", *(f"- `{p}` ({w}): {x}" for (w, p), x in wrong.items())]
    return "\n".join(out) + "\n"


def programs():
    with open(PROGRAMS, encoding="utf-8") as f:
        lines = [x.rstrip("\n").split("\t") for x in f if x.strip() and not x.startswith("#")]
    return [tuple(x[:2]) for x in lines[1:]]


def read_table(path):
    with open(path, encoding="utf-8") as f:
        head, *lines = f.read().splitlines()
    return [dict(zip(head.split("\t"), x.split("\t"))) for x in lines]


def tool_env(loft):
    """The environment of a build and of a run.  The tier is set for this process, where `scratch`
    reads it: it then builds, and finds, the shipped tools."""
    os.environ["LOFT_LIL_STAGE_TOOL_BUILD"] = os.environ["LOFT_CGEN_TOOL_BUILD"] = "ship"
    return {**scratch.shared_native_env(ROOT, loft, dict(os.environ)), "LOFT_NO_WARNINGS": "1", "LOFT_NO_CACHE": "1"}


def digest(tool, loft, env):
    """What names the build of `tool`: the digest of everything it is built from."""
    src, tenv, opts = scratch.tool_spec(ROOT, tool, env)
    return scratch.tool_digest(ROOT, loft, src, tenv, **opts)


def build(tool, loft, top):
    """Build `tool` into `top/<tool>`, with an `about.json` beside it: its commit, the digest of
    its inputs, what the build cost and, when there is no tool, why.  `SHIP_COMMIT` names the commit
    where the checkout is a merge GitHub made for the run, which no branch holds."""
    there = os.path.join(top, tool)
    os.makedirs(there, exist_ok=True)
    env, began = tool_env(loft), time.monotonic()
    about = {"tool": tool, "commit": (os.environ.get("SHIP_COMMIT") or scratch._git_commit(ROOT))[:10], "digest": digest(tool, loft, env)}
    try:
        shutil.copy2(scratch.build_tool(ROOT, loft, tool, env), os.path.join(there, tool))
    except (SystemExit, subprocess.SubprocessError) as e:
        about["not built"] = said(str(e))
    use = resource.getrusage(resource.RUSAGE_CHILDREN)
    about["cost"] = (f"{time.monotonic() - began:.0f} s, {use.ru_utime + use.ru_stime:.0f} s of processor time, "
                     f"{use.ru_maxrss / 1024:.0f} MB in its largest process")
    with open(os.path.join(there, "about.json"), "w", encoding="utf-8") as f:
        json.dump(about, f, indent=1)
    print("\n".join(f"{k}: {v}" for k, v in about.items()))


def handed(top):
    """`(tools, missing, builds)` of the directory `--build` filled, each by the tool's name."""
    tools, missing, builds = {}, {}, {}
    for t in TOOLS:
        exe, note = (os.path.join(top, t, n) for n in (t, "about.json"))
        about = {}
        if os.path.isfile(note):
            with open(note, encoding="utf-8") as f:
                about = json.load(f)
        if os.path.isfile(exe):
            tools[t], builds[t] = os.path.abspath(exe), f"{about['cost']} ({about['commit']})" if about else "–"
        else:
            missing[t] = f"{about['not built']}; {about['cost']}" if about else "its build did not finish"
    return tools, missing, builds


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--tools", metavar="DIR", help="the shipped tools `--build` left, a directory each")
    ap.add_argument("--tool-list", action="store_true", help="print the tools that are compared, as JSON")
    ap.add_argument("--build", choices=TOOLS, help="build this tool into --tools, and compare nothing")
    ap.add_argument("--key", choices=TOOLS, help="print the digest of this tool's inputs")
    ap.add_argument("--base", metavar="TABLE", help="the table of an earlier run, to tell the change")
    ap.add_argument("--runs", type=int, default=3, help="runs of a step where instructions are not counted")
    ap.add_argument("--timeout", type=int, default=1800, help="seconds after which a step that hangs is ended")
    ap.add_argument("--only", metavar="TEXT", help="the programs whose name holds this")
    ap.add_argument("--out", metavar="DIR", help="keep ship.tsv and report.md here")
    ap.add_argument("--list", action="store_true")
    o = ap.parse_args()
    if o.tool_list:
        print(json.dumps(TOOLS))
        return 0
    asked = [p for p in programs() if not o.only or o.only in p[1]]
    if o.list:
        print("\n".join("\t".join(p) for p in asked))
        return 0
    loft = os.path.abspath(o.loft)
    env = tool_env(loft)
    if o.key:
        print(digest(o.key, loft, env))
        return 0
    if o.build:
        if not o.tools:
            ap.error("--build needs --tools DIR")
        build(o.build, loft, o.tools)
        return 0
    if o.tools:
        tools, missing, builds = handed(o.tools)
    else:
        tools, missing, builds = {t: scratch.build_tool(ROOT, loft, t, env) for t in TOOLS}, {}, {}
    tools["loft"] = loft
    import verdict_cache
    std = os.path.join(ROOT, "target", "selfhost-tools", "std.store")
    if not os.path.isfile(std):
        verdict_cache.ensure_std_store(ROOT, loft, {**env, "LOFT_NO_TEXT_BORROW": "1"}, std)
    rows, wrong, warm = [], {}, True
    for work, prog in asked:
        # The first test run compiles the C library they all use, before what is measured.
        got, bad = compare(work, prog, tools, missing, std, env, o.timeout, o.runs, warm and work == "tests")
        warm = warm and work != "tests"
        rows += got
        if bad:
            wrong[work, prog] = bad
        print(f"{work}\t{prog}\t{bad or 'compared'}", file=sys.stderr, flush=True)
    text = report(rows, wrong, missing, builds, read_table(o.base) if o.base else [])
    if o.out:
        os.makedirs(o.out, exist_ok=True)
        with open(os.path.join(o.out, "ship.tsv"), "w", encoding="utf-8") as f:
            f.write("\n".join(["\t".join(COLS)] + ["\t".join(str(r[c]) for c in COLS) for r in rows if (r["work"], r["program"]) not in wrong]) + "\n")
        with open(os.path.join(o.out, "report.md"), "w", encoding="utf-8") as f:
            f.write(text)
    print(text)
    line, short = compared(rows, wrong)
    if short and os.environ.get("GITHUB_ACTIONS"):
        why = "; ".join(f"{t}: {w}" for t, w in missing.items())
        print(f"::warning title=NOT COMPARED::{line.replace('*', '')}" + (f"  Not built: {why}" if why else ""))
    return 1 if wrong or not rows else 0


if __name__ == "__main__":
    sys.exit(main())
