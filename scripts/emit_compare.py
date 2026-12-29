#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The C two compilers write for the same loft programs: the Rust one and loft in loft.

    scripts/emit_compare.py PROG.loft…                 these programs
    scripts/emit_compare.py --sample 60 [--shard K/N]  a spread over the corpus, one part of it
    scripts/emit_compare.py --largest 4 [--shard K/N]  the corpus programs with the most lines
    scripts/emit_compare.py --merge DIR                one report of the tables the parts wrote

For each program: does each side write C, is it the same text, which functions differ and why, and
what each step cost in processor time and peak memory.  Only the same text is equal.  Loft in loft works in three steps, `lil_elab`
(source to IR), `lil_middle` (the scope pass) and `cgen` (C); Rust does it in one process.  `--form
emit-c` compares the C of `loft --emit-c`, a program closed for changes; `--form run` that of
`loft --native`, which can be reloaded while it runs and so keeps calls that the other puts inline;
`--form ship` that of `loft --ship`, which has no assertions and no checks of a development build.
Loft in loft learns the form `run` from the standard library's image, and `ship` from LOFT_SHIP.
The programs in `selfhost/compare/ship` hold every way an assertion stays or goes.  `--merge` tells
each form apart.  Rust starts without its caches, so
its figures hold the standard library's parse, which loft in loft takes prepared: they flatter
loft in loft a little, and are the same each time.  Programs run one at a time, so a step's
figures are its own.  The runtime both copy into the C (`src/c`) is not counted.

A difference is told by the step it comes from.  Rust's own image goes to the later tools: where
`cgen` writes other C from the image Rust's `cgen` had, the cause is there; else where
`lil_middle` does from what Rust's parser left, it is there; else it is in `lil_elab`.  (Rust writes
no image of the form `run`: there the first two are told as `lil_middle or cgen`.)  Its cause is
the first line that differs in the function, with names and numbers taken out; differences of one
cause and one step are one line in the report, with the smallest program that shows it.

`--out DIR` keeps `emit.tsv`, `functions.tsv` (a line per function that differs), `report.md`,
`ready.tsv` (the count for `scripts/ready_overview.py`) and each difference as
`<nr>-<program>.diff`.

It reports; a difference is no failure.  Exit 0 when the table was made, 1 when it was not.
"""
import argparse
import collections
import difflib
import hashlib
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
# How Rust is asked for each form of the C.
RUST = {"emit-c": ["--emit-c"], "run": ["--native", "--native-emit"], "ship": ["--ship", "--native-emit"]}
# `--ship` as the later steps are told it: loft in loft's switch, and Rust's own where it writes an image.
SHIPS = {"LOFT_SHIP": "1", "LOFT_RELEASE_PASS_PROBE": "1"}
# The tool behind each of loft in loft's steps.
TOOL_OF = {s: t for s in STEPS for t in scratch.tools() if t.split("_")[-1] == s}
COLS = ["program", "form", "lines", "tier", "answer", "functions", "differ", "only_rust", "only_loft", "lines_rust", "lines_loft", "lines_moved"]
COLS += [f"{s}_{k}" for s in STEPS for k in ("ms", "kib")] + ["why"]
# A function's first line in the emitted C: at the margin, a name and its parameters, no `;`.
FN_COLS = ["program", "form", "lines", "function", "step", "cause", "rust", "loft in loft"]
FOLLOWS = "other numbers alone, which follow from a function that one side has more"
SAME, NUMBERS, DIFFERS = "same", "differs in numbers or order only", "differs"
HEAD = re.compile(r"^(?!#|typedef|//|/\*)[A-Za-z_][^;={]*?\b(\w+)\([^;]*\)\s*\{?\s*$")
DECLARED = re.compile(r"\s+(?:const )?\w+ \**[tv]\d+\w*(?:\[\d+\])?(?: = [^()]*)?;$")
TABLE = re.compile(r"(?:static |const |extern )*[\w \*]*?\b(\w+)(?:\[[^\]]*\])* = ")


def step(cmd, env, timeout):
    """`(exit, processor ms, peak KiB, stderr)` of one process, by the kernel's own account."""
    with tempfile.TemporaryFile() as err:
        p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=err, env=env, cwd=ROOT)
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


def tables(lines):
    """`{"(name)": text}` of what a C text states outside its functions: its tables and values by
    name, and "(declarations)" for the rest, which follows from the functions."""
    out, name, inside = collections.defaultdict(list), None, False
    for line in lines:
        if inside:
            inside = not line.startswith("}")
            continue
        if name is None and HEAD.match(line):
            inside = True
            continue
        if name is None and (m := TABLE.match(line)):
            name = f"({m[1]})"
        out[name or "(declarations)"].append(line)
        if name and line.rstrip().endswith(";"):
            name = None
    return {n: "\n".join(x) for n, x in out.items()}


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


def general(line):
    """A line of C without what a program chose: its names, its numbers, its texts."""
    line = line.strip()
    line = re.sub(r'"(?:[^"\\]|\\.)*"', '"…"', line)
    line = re.sub(r"\bv\d+_(__?[a-z]\w*?)(?:_\d+)?\b", r"v#_\1", line)  # a variable the compiler made keeps its kind
    line = re.sub(r"\bv\d+_(?!_)\w+", "v#", line)
    line = re.sub(r"\b([ntf]_)(\d+\w+|(?!__)\w+)", r"\1F", line)
    line = re.sub(r"\b(n___[a-z]+_)\w+", r"\1F", line)
    return re.sub(r"\d+", "#", line)[:200]


def first_pair(a, b):
    """The first line that differs, on both sides: one that differs in more than a number or name
    where there is one.  In a table's row, the first entry that differs."""
    a, b = a.split("\n"), b.split("\n")
    # The variables stand first in a function and follow from its statements.
    x, y = ([i for i in t if not DECLARED.match(i)] for t in (a, b))
    if x != y:
        a, b = x, y
    both = range(min(len(a), len(b)))
    number = next((i for i in both if a[i] != b[i]), len(both))
    k = next((i for i in both if a[i] != b[i] and general(a[i]) != general(b[i])), number if len(a) == len(b) else len(both))
    x, y = (x[k].strip() if k < len(x) else "(end)" for x in (a, b))
    if TABLE.match(x) and TABLE.match(y) and " = {" in x and " = {" in y:
        ea, eb = (t.split(" = {", 1)[1].rstrip("}; ").strip().split(", ") for t in (x, y))
        k = next((i for i in range(min(len(ea), len(eb))) if ea[i] != eb[i]), min(len(ea), len(eb)))
        if k < max(len(ea), len(eb)):
            return tuple(f"entry {k} {e[k]}" if k < len(e) else f"no entry {k}" for e in (ea, eb))
    return x, y


def made_variables(text):
    """How many variables of each kind the compiler made in a function: `__ref`, `__vdisp`, …"""
    return collections.Counter(re.sub(r"_\d+$", "", n) for n in {m[1] for m in re.finditer(r"\bv\d+_(__?[a-z]\w*)", text)})


def cause_of(ta, tb):
    """`(cause, Rust's line, loft in loft's)` of one function; `None` is a side without it."""
    if ta is None or tb is None:
        head = (ta or tb).split("\n")[0]
        name = HEAD.match(head)
        return (f"only {'Rust' if tb is None else 'loft in loft'} writes {general(name[1] if name else head)}",
                head if tb is None else "", head if ta is None else "")
    a, b = first_pair(ta, tb)
    ga, gb = general(a), general(b)
    ma, mb = made_variables(ta), made_variables(tb)
    if ma != mb:
        told = [f"{side} has {n} more {kind}" for side, m in (("Rust", ma - mb), ("loft in loft", mb - ma)) for kind, n in sorted(m.items())]
        return "variables the compiler made: " + ", ".join(told), a, b
    if ga == gb:
        return f"another number or name in: {ga}", a, b
    return f"{ga}  ↔  {gb}", a, b


def parts_of(path, runtime):
    """A C text's own functions and, by the names `tables` gives, what stands outside them."""
    with open(path, encoding="utf-8", errors="replace") as f:
        lines = f.read().splitlines()
    return {**{n: t for n, t in functions(lines).items() if n not in runtime}, **tables(lines)}


def prog_flags(prog):
    """The `--lib` and `--project` directories a program's `// @ARGS:` header names."""
    with open(prog, encoding="utf-8", errors="replace") as f:
        found = re.findall(r"^// @ARGS:(.*)$", f.read(), re.M)
    joined = " ".join(found)
    out = []
    for flag in ("--lib", "--project"):
        for d in re.findall(rf"{flag}[ =](\S+)", joined):
            cand = d if os.path.isabs(d) else os.path.join(ROOT, d)
            if not os.path.exists(cand):
                cand = os.path.join(os.path.dirname(prog), d)
            out += [flag, cand]
    if "/attic/" in prog.replace("\\", "/"):
        repo_lib = os.path.join(ROOT, "lib")
        if os.path.isdir(repo_lib):
            out += ["--lib", repo_lib]
    return out


def later_steps(prog, tools, env, timeout, t, runtime):
    """What the later tools write from Rust's own images: `[("cgen", functions), ("middle", functions)]`,
    `None` for one that did not get there."""
    image, parsed, closed, c = (os.path.join(t, n) for n in ("r.image", "r.parsed", "r.closed", "r2.c"))
    src_c = os.path.join(ROOT, "src", "c")
    flags = prog_flags(prog)
    got = []
    closing = [([tools["loft"], "--emit-image", os.devnull, *flags, prog], {**env, "LOFT_EMIT_PARSED": parsed}),
               ([tools["lil_middle"], "--close", parsed, closed, tools["std"]], env), ([tools["cgen"], closed, c, src_c], env)]
    writing = [([tools["loft"], "--emit-image", image, *flags, prog], env), ([tools["cgen"], image, c, src_c], env)]
    for name, chain in ([("middle or cgen", closing)] if tools["form"] == "run" else [("cgen", writing), ("middle", closing)]):
        if os.path.exists(c):
            os.unlink(c)
        ok = all(step(cmd, e, timeout)[0] == 0 for cmd, e in chain) and os.path.exists(c)
        got.append((name, parts_of(c, runtime) if ok else None))
    return got


def why_functions(fa, fb, later):
    """A row per function that is not the same: its step, its cause, both lines.  Where one side has
    a function more, every later function has another number: that is no cause of its own."""
    names = set(fa), set(fb)
    more = {n for n in set(fa) ^ set(fb) if n[0] != "("}
    apart = {n for n in set(fa) | set(fb) if fa.get(n) != fb.get(n)}
    if apart != {"(declarations)"}:
        apart.discard("(declarations)")
    if "(loft_tnames)" in apart:
        apart.discard("(loft_ntnames)")  # the count of those names
    for n in sorted(apart):
        at = "elab"
        for name, fs in later:
            if fs is None:
                at = "not told"
                break
            if fs.get(n) != fa.get(n):
                at = name
                break
        cause, *lines = cause_of(fa.get(n), fb.get(n))
        if more and n in names[0] & names[1] and shape(fa[n].split("\n")) == shape(fb[n].split("\n")):
            cause = FOLLOWS
        if n[0] == "(" and cause != FOLLOWS:
            cause = f"{n} {cause}"
        yield (n, TOOL_OF.get(at, at.replace("middle", "lil_middle")), cause, *lines)


def why(said):
    lines = [x.strip() for x in said.splitlines() if x.strip()]
    told = [x for x in lines if re.search(r"error|refused|not carried|stopped after|stopped|cannot|panick", x)]
    return re.sub(r"\s+", " ", (told or lines or ["no message"])[-1])[:160]


def compare(nr, prog, tools, env, timeout, out, runtime, found):
    row = dict.fromkeys(COLS, "")
    row["program"], row["form"], row["tier"] = os.path.relpath(prog, ROOT), tools["form"], tools["tier"]
    env, plain = {**env, **(SHIPS if tools["form"] == "ship" else {})}, env
    with open(prog, encoding="utf-8", errors="replace") as f:
        row["lines"] = sum(1 for _ in f)
    with tempfile.TemporaryDirectory(prefix="emit-") as t:
        r, raw, closed, c = (os.path.join(t, n) for n in ("rust.c", "raw", "closed", "loft.c"))
        flags = prog_flags(prog)
        cmds = {"rust": [tools["loft"], *RUST[tools["form"]], r, *flags, prog],
                "elab": [tools["lil_elab"], "--emit-raw", raw, prog, tools["std"]],
                "middle": [tools["lil_middle"], "--close", raw, closed, tools["std"]],
                "cgen": [tools["cgen"], closed, c, os.path.join(ROOT, "src", "c")]}
        wrote = {"rust": r, "elab": raw, "middle": closed, "cgen": c}
        failed = {}
        for s in STEPS:
            if s in ("middle", "cgen") and "loft" in failed:
                continue
            code, ms, kib, said = step(cmds[s], plain if s == "rust" else env, timeout)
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
        fa, fb = ({n: x for n, x in functions(x).items() if n not in runtime} for x in (a, b))
        if a != b:
            rows = why_functions({**fa, **tables(a)}, {**fb, **tables(b)}, later_steps(prog, tools, env, timeout, t, runtime))
            found += [dict(zip(FN_COLS, (row["program"], row["form"], row["lines"], *(re.sub(r"\s+", " ", v)[:300] for v in x)))) for x in rows]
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


def causes(found, limit=40):
    """The differing functions by step and cause: the one that touches most programs first."""
    groups, per = collections.defaultdict(list), collections.defaultdict(set)
    for f in found:
        groups[f["step"], f["cause"]].append(f)
        if f["cause"] != FOLLOWS:
            per[f["program"]].add((f["step"], f["cause"]))
    if not groups:
        return []
    cell = lambda x: "`" + x.replace("|", "\\|").replace("`", "'") + "`"
    out = ["", f"### Why {len(found)} functions and tables differ: {len(groups)} causes", "",
           "`alone` counts the programs with no other cause: those are the same text once it is gone.", "",
           "| programs | alone | functions | step | first line that differs, Rust ↔ loft in loft | smallest program, function |",
           "|---|---|---|---|---|---|"]
    by_size = sorted(groups.items(), key=lambda g: (-len({f["program"] for f in g[1]}), -len(g[1]), g[0]))
    for (at, cause), fs in by_size[:limit]:
        progs = {f["program"] for f in fs}
        small = min(fs, key=lambda f: (int(f["lines"]), f["program"]))
        out.append(f"| {len(progs)} | {sum(per[p] == {(at, cause)} for p in progs)} | {len(fs)} | {at} | {cell(cause)} | "
                   f"{cell(small['program'])} {small['lines']} lines, {cell(small['function'])} |")
    if len(groups) > limit:
        out.append(f"\n{len(groups) - limit} more causes, each in as many programs as the last one or fewer, are in `functions.tsv`.")
    return out


def report(rows, found):
    """The report, a part of it per form."""
    forms = [f for f in RUST if any(r["form"] == f for r in rows)]
    return "\n".join(report_form(f, [r for r in rows if r["form"] == f], [x for x in found if x["form"] == f]) for f in forms)


def report_form(form, rows, found):
    both = [r for r in rows if r["answer"] in (SAME, NUMBERS, DIFFERS)]
    n = {a: sum(r["answer"] == a for r in rows) for a in sorted({r["answer"] for r in rows})}
    out = [f"## The C that Rust and loft in loft write for the same programs: `{form}`", "",
           f"{len(rows)} programs: " + ", ".join(f"{v} {k}" for k, v in n.items()) + "."]
    if both:
        fn, fd = (sum(int(r[k]) for r in both) for k in ("functions", "differ"))
        lone = [sum(int(r[k]) for r in both) for k in ("only_rust", "only_loft")]
        out += [f"Where both write C: {fd} of {fn} functions differ, {lone[0]} are only in Rust's, {lone[1]} only in loft in loft's.",
                *causes(found),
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


def table(path, cols, rows):
    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(["\t".join(cols)] + ["\t".join(str(r[c]).replace("\t", " ") for c in cols) for r in rows]) + "\n")


def write_tables(rows, found, out, part="0/1"):
    if not out:
        return
    table(os.path.join(out, "emit.tsv"), COLS, rows)
    table(os.path.join(out, "functions.tsv"), FN_COLS, found)
    ready = []
    for form in RUST:
        mine = [r for r in rows if r["form"] == form]
        if not mine:
            continue
        name = "" if form == "emit-c" else f"{form}-"
        total = sum(int(r["functions"] or 0) for r in mine)
        apart = sum(int(r[k] or 0) for r in mine for k in ("differ", "only_rust", "only_loft"))
        ready += [{"subject": f"{name}functions", "count": total - apart, "of": total, "part": part},
                  {"subject": f"{name}same-c", "count": sum(r["answer"] == SAME for r in mine),
                   "of": sum(r["answer"] != "neither writes C" for r in mine), "part": part}]
    table(os.path.join(out, "ready.tsv"), ["subject", "count", "of", "part"], ready)


def write(rows, found, out, part="0/1"):
    text = report(rows, found)
    write_tables(rows, found, out, part)
    if out:
        with open(os.path.join(out, "report.md"), "w", encoding="utf-8") as f:
            f.write(text)
    print(text)


def read_tables(top, name):
    rows = []
    for d, _, names in sorted(os.walk(top)):
        if name in names:
            with open(os.path.join(d, name), encoding="utf-8") as f:
                head, *lines = f.read().splitlines()
            rows += [dict(zip(head.split("\t"), x.split("\t"))) for x in lines]
    return rows


def named(prog):
    """A corpus program's name in its own repository, the same in every checkout."""
    m = re.search(r"/((?:rules|attic|tests|lib)/.*)$", prog)
    return m[1] if m else prog


def pick(every, sample, largest, size=os.path.getsize):
    """The largest programs, and `sample` others that stay the same while the corpus grows: they
    are the first by a hash of their name, so a new program takes the place of at most one."""
    picked = sorted(every, key=lambda p: (-size(p), p))[:largest]
    mixed = sorted(every, key=lambda p: hashlib.sha256(named(p).encode()).digest())
    return picked + [p for p in mixed[:sample] if p not in picked]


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
    ap.add_argument("--sample", type=int, default=0, metavar="N", help="N programs spread over the corpus, the same ones each time")
    ap.add_argument("--largest", type=int, default=0, metavar="N", help="the N corpus programs with the most lines")
    ap.add_argument("--shard", default="0/1", metavar="K/N", help="part K of N of all of them")
    ap.add_argument("--merge", metavar="DIR", help="report on every emit.tsv below DIR")
    ap.add_argument("--form", choices=tuple(RUST), default="emit-c", help="which C (default: %(default)s)")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--timeout", type=int, default=300, help="seconds for one step")
    ap.add_argument("--out", metavar="DIR", help="keep the table, the report and the differences here")
    o = ap.parse_args()
    if o.out:
        os.makedirs(o.out, exist_ok=True)
    if o.merge:
        rows = read_tables(o.merge, "emit.tsv")
        if not rows:
            sys.exit(f"no emit.tsv below {o.merge}")
        write(rows, read_tables(o.merge, "functions.tsv"), o.out)
        return 0
    programs = [os.path.realpath(p) for p in o.programs]
    if o.sample or o.largest:
        k, n = (int(x) for x in o.shard.split("/", 1))
        programs = (programs + pick(corpus(), o.sample, o.largest))[k::n]
    if not programs:
        ap.error("name a program, or --sample N or --largest N")
    import verdict_cache
    loft = os.path.abspath(o.loft)
    # Where a program finds its libraries is no part of what a tool is built from, so the tools
    # are looked up without it.
    here = {k: v for k, v in os.environ.items() if k != "LOFT_LIB_PATH"}
    env = {**scratch.shared_native_env(ROOT, loft, here), "LOFT_NO_WARNINGS": "1", "LOFT_NO_CACHE": "1"}
    tools = {"loft": loft, "form": o.form, "std": os.path.join(ROOT, "target", "selfhost-tools", "std.store")}
    scratch.allow_offered_loft()
    for t in TOOL_OF.values():
        src, tenv, opts = scratch.tool_spec(ROOT, t, env)
        tools["tier"] = "ship" if opts["ship"] else "semantics (-O1)"
        tools[t] = scratch.cached_tool(ROOT, loft, src, tenv, **opts)
    scratch.must_start(*(tools[t] for t in TOOL_OF.values()))
    verdict_cache.ensure_std_store(ROOT, loft, {**env, "LOFT_NO_TEXT_BORROW": "1"}, tools["std"])
    if o.form == "run":
        # The image of a program that does nothing, open to be reloaded as a run's is.
        tools["std"] = os.path.join(ROOT, "target", "selfhost-tools", "std-run.store")
        empty = os.path.join(ROOT, "target", "selfhost-tools", "empty.loft")
        with open(empty, "w", encoding="utf-8") as f:
            f.write("fn main() {}\n")
        code, _, _, said = step([loft, "--emit-image", tools["std"], empty], {**env, "LOFT_NO_TEXT_BORROW": "1", "LOFT_LIVE_RELOAD": "1"}, 180)
        if code != 0:
            sys.exit(f"no image of the standard library for a run: {why(said)}")
    if "LOFT_LIB_PATH" in os.environ:
        env["LOFT_LIB_PATH"] = os.environ["LOFT_LIB_PATH"]
    runtime = runtime_functions()
    rows, found = [], []
    for nr, p in enumerate(programs):
        rows.append(compare(nr, p, tools, env, o.timeout, o.out, runtime, found))
        write_tables(rows, found, o.out, o.shard)  # after each program: a run that is cut short keeps what it measured
        print(f"{rows[-1]['answer']:34} {rows[-1]['program']}", file=sys.stderr, flush=True)
    write(rows, found, o.out, o.shard)
    return 0


if __name__ == "__main__":
    sys.exit(main())
