#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The C two compilers write for the same loft programs: the Rust one and loft in loft.

    scripts/emit_compare.py PROG.loft…                 these programs
    scripts/emit_compare.py --sample 60 [--shard K/N]  a spread over the corpus, one part of it
    scripts/emit_compare.py --largest 4 [--shard K/N]  the corpus programs with the most lines
    scripts/emit_compare.py --merge DIR                one report of the tables the parts wrote

For each program: does each side write C, is it the same text, which functions differ, and what
each step cost in processor time and peak memory.  Loft in loft works in three steps, `lil_elab`
(source to IR), `lil_middle` (the scope pass) and `cgen` (C); Rust does it in one process.  Both
start from a prepared standard library.  Programs run one at a time, so a step's figures are its
own.  The runtime both copy into the C (`src/c`) is not counted among the functions.  `--out DIR` keeps `emit.tsv`, `report.md` and each difference as `<nr>-<program>.diff`.

It reports; a difference is no failure.  Exit 0 when the table was made, 1 when it was not.
"""
import argparse
import difflib
import os
import re
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "selfhost", "bench"))
import scratch  # noqa: E402
STEPS = ("rust", "elab", "middle", "cgen")
# The tool behind each of loft in loft's steps.
TOOL_OF = {s: t for s in STEPS for t in scratch.tools() if t.split("_")[-1] == s}
COLS = ["program", "lines", "tier", "answer", "functions", "differ", "only_rust", "only_loft", "lines_rust", "lines_loft", "lines_moved"]
COLS += [f"{s}_{k}" for s in STEPS for k in ("ms", "kib")] + ["why"]
# A function's first line in the emitted C: at the margin, a name and its parameters, no `;`.
SAME, NUMBERS, DIFFERS = "same", "differs in numbers or order only", "differs"
HEAD = re.compile(r"^(?!#|typedef|//|/\*)[A-Za-z_][^;={]*?\b(\w+)\([^;]*\)\s*\{?\s*$")


def step(cmd, env, timeout):
    """`(exit, processor ms, peak KiB, stderr)` of one process, by the kernel's own account."""
    with tempfile.TemporaryFile() as err:
        p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=err, env=env)
        end = time.monotonic() + timeout
        while True:
            pid, status, use = os.wait4(p.pid, os.WNOHANG)
            if pid:
                break
            if time.monotonic() > end:
                p.kill()
                _, status, use = os.wait4(p.pid, 0)
                err.write(f"\nstopped after {timeout} s\n".encode())
                break
            time.sleep(0.005)
        p.returncode = os.waitstatus_to_exitcode(status)
        err.seek(0)
        said = err.read().decode("utf-8", "replace")
    return p.returncode, round((use.ru_utime + use.ru_stime) * 1000), use.ru_maxrss, said


def functions(lines):
    """`{name: body}` of the functions a C text defines."""
    out, name, body = {}, None, []
    for line in lines:
        if name is None:
            m = HEAD.match(line)
            if m:
                name, body = m.group(1), [line]
        else:
            body.append(line)
            if line.startswith("}"):
                out[name], name = "\n".join(body), None
    return out


def runtime_functions():
    """The functions of the C runtime, which stand word for word in both texts."""
    out = set()
    for d, _, names in os.walk(os.path.join(ROOT, "src", "c")):
        for n in names:
            if n.endswith((".c", ".h")):
                with open(os.path.join(d, n), encoding="utf-8", errors="replace") as f:
                    out |= set(functions(f.read().splitlines()))
    return out


def shape(lines):
    """A text without its numbers and its order.  Two texts of one shape can differ in how types
    are numbered, which means nothing, or in a constant, which does: it sorts what to read."""
    return sorted(re.sub(r"\d+", "#", x) for x in lines)


def why(said):
    lines = [x.strip() for x in said.splitlines() if x.strip()]
    told = [x for x in lines if re.search(r"error|refused|not carried|stopped after|stopped|cannot|panick", x)]
    return re.sub(r"\s+", " ", (told or lines or ["no message"])[-1])[:160]


def compare(nr, prog, tools, env, timeout, out, runtime):
    row = dict.fromkeys(COLS, "")
    row["program"], row["tier"] = os.path.relpath(prog, ROOT), tools["tier"]
    with open(prog, encoding="utf-8", errors="replace") as f:
        row["lines"] = sum(1 for _ in f)
    with tempfile.TemporaryDirectory(prefix="emit-") as t:
        r, raw, closed, c = (os.path.join(t, n) for n in ("rust.c", "raw", "closed", "loft.c"))
        cmds = {"rust": [tools["loft"], "--native-emit", r, prog],
                "elab": [tools["lil_elab"], "--emit-raw", raw, prog, tools["std"]],
                "middle": [tools["lil_middle"], "--close", raw, closed, tools["std"]],
                "cgen": [tools["cgen"], closed, c, os.path.join(ROOT, "src", "c")]}
        wrote = {"rust": r, "elab": raw, "middle": closed, "cgen": c}
        failed = {}
        for s in STEPS:
            if s in ("middle", "cgen") and "loft" in failed:
                continue
            code, ms, kib, said = step(cmds[s], env, timeout)
            row[f"{s}_ms"], row[f"{s}_kib"] = ms, kib
            if code != 0 or not os.path.exists(wrote[s]):
                failed["rust" if s == "rust" else "loft"] = f"{s}: {why(said)}"
        row["why"] = "; ".join(failed.values())
        if failed:
            row["answer"] = "neither writes C" if len(failed) == 2 else "only " + ("loft in loft" if "rust" in failed else "Rust") + " writes C"
            return row
        texts = []
        for p in (r, c):
            with open(p, encoding="utf-8", errors="replace") as f:
                texts.append(f.read().splitlines())
    a, b = texts
    fa, fb = ({n: t for n, t in functions(x).items() if n not in runtime} for x in (a, b))
    row["functions"] = len(set(fa) | set(fb))
    row["differ"] = sum(fa[n] != fb[n] for n in set(fa) & set(fb))
    row["only_rust"], row["only_loft"] = len(set(fa) - set(fb)), len(set(fb) - set(fa))
    row["lines_rust"], row["lines_loft"] = len(a), len(b)
    diff = [] if a == b else list(difflib.unified_diff(a, b, "rust", "loft in loft", lineterm="", n=2))
    row["lines_moved"] = sum(x[:1] in "+-" and x[:3] not in ("+++", "---") for x in diff)
    row["answer"] = SAME if a == b else NUMBERS if shape(a) == shape(b) else DIFFERS
    if diff and out:
        with open(os.path.join(out, f"{nr:04d}-{os.path.basename(prog)[:80]}.diff"), "w", encoding="utf-8") as f:
            f.write("\n".join(diff) + "\n")
    return row


def report(rows):
    both = [r for r in rows if r["answer"] in (SAME, NUMBERS, DIFFERS)]
    n = {a: sum(r["answer"] == a for r in rows) for a in sorted({r["answer"] for r in rows})}
    out = ["## The C that Rust and loft in loft write for the same programs", "",
           f"{len(rows)} programs: " + ", ".join(f"{v} {k}" for k, v in n.items()) + "."]
    if both:
        fn, fd = (sum(int(r[k]) for r in both) for k in ("functions", "differ"))
        lone = [sum(int(r[k]) for r in both) for k in ("only_rust", "only_loft")]
        out += [f"Where both write C: {fd} of {fn} functions differ, {lone[0]} are only in Rust's, {lone[1]} only in loft in loft's.",
                "", "| step | processor time, median | in total | peak memory, median | highest |", "|---|---|---|---|---|"]

        def line(name, ms, kib):
            return (f"| {name} | {statistics.median(ms):.0f} ms | {sum(ms) / 1000:.1f} s | "
                    f"{statistics.median(kib) / 1024:.0f} MiB | {max(kib) / 1024:.0f} MiB |")
        got = {s: ([int(r[f"{s}_ms"]) for r in both], [int(r[f"{s}_kib"]) for r in both]) for s in STEPS}
        out.append(line("**Rust**, one process", *got["rust"]))
        loft = [[f(int(r[f"{s}_{k}"]) for s in STEPS[1:]) for r in both] for k, f in (("ms", sum), ("kib", max))]
        out.append(line("**loft in loft**, three steps", *loft))
        out += [line(f"&nbsp;&nbsp;`{t}`", *got[s]) for s, t in TOOL_OF.items()]
        out += ["", f"Loft in loft takes {sum(loft[0]) / max(1, sum(got['rust'][0])):.1f} times Rust's processor time on these programs.  "
                + (f"Its tools here are the `{both[0]['tier']}` build; Rust's is optimised in full."
                   if both[0]["tier"] != "ship" else "Both are optimised in full.")]
        big = sorted(both, key=lambda r: -int(r["lines"]))[:5]
        out += ["", "| most lines of loft | lines | Rust | loft in loft | times |", "|---|---|---|---|---|"]
        for r in big:
            a, b = int(r["rust_ms"]), sum(int(r[f"{s}_ms"]) for s in STEPS[1:])
            out.append(f"| `{r['program']}` | {r['lines']} | {a} ms | {b} ms | {b / max(1, a):.1f} |")
        far = sorted((r for r in both if r["answer"] == DIFFERS), key=lambda r: -int(r["lines_moved"]))[:15]
        if far:
            out += ["", "| furthest apart | lines that differ | functions that differ |", "|---|---|---|"]
            out += [f"| `{r['program']}` | {r['lines_moved']} | {r['differ']} |" for r in far]
    lone = [r for r in rows if r["answer"].startswith("only")][:15]
    if lone:
        out += ["", "| one side only | which | why |", "|---|---|---|"]
        out += [f"| `{r['program']}` | {r['answer']} | {r['why'].replace('|', '/')} |" for r in lone]
    return "\n".join(out) + "\n"


def write_table(rows, out):
    if out:
        with open(os.path.join(out, "emit.tsv"), "w", encoding="utf-8") as f:
            f.write("\n".join(["\t".join(COLS)] + ["\t".join(str(r[c]).replace("\t", " ") for c in COLS) for r in rows]) + "\n")


def write(rows, out):
    text = report(rows)
    write_table(rows, out)
    if out:
        with open(os.path.join(out, "report.md"), "w", encoding="utf-8") as f:
            f.write(text)
    print(text)


def corpus():
    """The corpus programs with a `main`: a program of tests alone has no C of its own."""
    listed = subprocess.run([os.path.join(ROOT, "scripts", "corpus_files.sh")], cwd=ROOT, check=True,
                            capture_output=True, text=True).stdout.split("\n")
    out = []
    for p in sorted(os.path.realpath(os.path.join(ROOT, x)) for x in listed if x.endswith(".loft")):
        with open(p, encoding="utf-8", errors="replace") as f:
            if re.search(r"^fn main\(\)", f.read(), re.M):
                out.append(p)
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("programs", nargs="*")
    ap.add_argument("--sample", type=int, default=0, metavar="N", help="N programs spread over the corpus")
    ap.add_argument("--largest", type=int, default=0, metavar="N", help="the N corpus programs with the most lines")
    ap.add_argument("--shard", default="0/1", metavar="K/N", help="part K of N of those")
    ap.add_argument("--merge", metavar="DIR", help="report on every emit.tsv below DIR")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--timeout", type=int, default=300, help="seconds for one step")
    ap.add_argument("--out", metavar="DIR", help="keep the table, the report and the differences here")
    o = ap.parse_args()
    if o.out:
        os.makedirs(o.out, exist_ok=True)
    if o.merge:
        rows = []
        for d, _, names in sorted(os.walk(o.merge)):
            if "emit.tsv" in names:
                with open(os.path.join(d, "emit.tsv"), encoding="utf-8") as f:
                    head, *lines = f.read().splitlines()
                rows += [dict(zip(head.split("\t"), x.split("\t"))) for x in lines]
        if not rows:
            sys.exit(f"no emit.tsv below {o.merge}")
        write(rows, o.out)
        return 0
    programs = [os.path.realpath(p) for p in o.programs]
    if o.sample or o.largest:
        every = corpus()
        k, n = (int(x) for x in o.shard.split("/"))
        picked = sorted(every, key=lambda p: (-os.path.getsize(p), p))[:o.largest]
        if o.sample:
            picked += [p for p in every[::max(1, len(every) // o.sample)][:o.sample] if p not in picked]
        programs += picked[k::n]
    if not programs:
        ap.error("name a program, or --sample N or --largest N")
    import verdict_cache
    loft = os.path.abspath(o.loft)
    # Where a program finds its libraries is no part of what a tool is built from, so the tools
    # are looked up without it.
    here = {k: v for k, v in os.environ.items() if k != "LOFT_LIB_PATH"}
    env = {**scratch.shared_native_env(ROOT, loft, here), "LOFT_NO_WARNINGS": "1"}
    tools = {"loft": loft, "std": os.path.join(ROOT, "target", "selfhost-tools", "std.store")}
    for t in TOOL_OF.values():
        src, tenv, opts = scratch.tool_spec(ROOT, t, env)
        tools["tier"] = "ship" if opts["ship"] else "semantics (-O1)"
        tools[t] = scratch.cached_tool(ROOT, loft, src, tenv, **opts)
    scratch.must_start(*(tools[t] for t in TOOL_OF.values()))
    if not os.path.isfile(tools["std"]):
        verdict_cache.ensure_std_store(ROOT, loft, {**env, "LOFT_NO_TEXT_BORROW": "1"}, tools["std"])
    if "LOFT_LIB_PATH" in os.environ:
        env["LOFT_LIB_PATH"] = os.environ["LOFT_LIB_PATH"]
    runtime = runtime_functions()
    rows = []
    for nr, p in enumerate(programs):
        rows.append(compare(nr, p, tools, env, o.timeout, o.out, runtime))
        write_table(rows, o.out)  # after each program: a run that is cut short keeps what it measured
        print(f"{rows[-1]['answer']:34} {rows[-1]['program']}", file=sys.stderr, flush=True)
    write(rows, o.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
