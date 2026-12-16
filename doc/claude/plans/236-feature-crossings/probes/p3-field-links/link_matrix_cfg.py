#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 P3 — the link matrix in two more configurations: through a library, and in a browser.

    LOFT=<binary> link_matrix_cfg.py lib  [starts|tree] [--native] [-v] [--jobs N] [--cells FILE]
    LOFT=<binary> link_matrix_cfg.py html [starts|tree] [-v] [--jobs N] [--cells FILE] --runner html_run.js
    LOFT=<binary> link_matrix_cfg.py plain [starts|tree] [--native] [-v] [--jobs N]     the cells as link_matrix.py runs them

`lib`   every type, `show`, `mk`, the walker `w` and the place return `nx` are PUBLIC items of a
        library file beside the program, which imports them with `use mlib::*`.  A link walker
        and a lambda stay in the program and work on the library's types.
`html`  the cell is built with `loft --html` and its page is loaded in headless Chromium by the
        runner script, which prints what the page logs (html_run.js, beside this file).
`starts` takes the three start places of link_matrix_more.py instead of link_matrix.py's six;
`tree` link_matrix.py's six on link_matrix_more.py's node with a second child.  The runner
script needs the `playwright` package (`NODE_PATH` may name the `node_modules` it is in).

The expected lines are link_matrix.py's: a Python list, never a run.  One line per cell that is
not right, then the grid, as link_matrix.py prints them.
"""
import sys
if sys.argv[1:2] in (["-h"], ["--help"]):
    print(__doc__.strip())
    sys.exit(0)
import os, re, resource, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import link_matrix as m

def starts_variant():
    m.HEAD = m.HEAD + "enum E {{ Empty, Wrap {{ n: integer, head: L? }} }}\n"
    m.STARTS = {
      "variant": ("wr = Wrap { n: 7, head: mk() }; ", "wr.head", "", "an `L?` field of an enum variant held in a local"),
      "tuple":   ("t = (7, L { v: 0, next: mk() }); ", "t.1.next", "", "a child field of a record that is a tuple member"),
      "velemq":  ("vs: vector<L?> = [mk(), null]; ", "vs[0]", "", "an element of a `vector<L?>`"),
    }
    m.SHOW.update({"variant": "wr.head", "tuple": "t.1.next", "velemq": "vs[0]"})

def public(line):
    """A declaration line of the cell as a public item of the library."""
    if line.startswith(("struct ", "enum ")):
        line = re.sub(r"(\{ |, )(\w+): ", r"\1pub \2: ", line)
    return "pub " + line

def split(text):
    """The cell's text as (library, program): declarations to the library, `main` to the program."""
    head, lib, prog = [], [], []
    for line in text.splitlines():
        if line.startswith("//"):
            head.append(line)
        elif line.startswith("fn main"):
            prog.append(line)
        else:
            lib.append(public(line))
    return "\n".join(head[:2] + ["// @PLN236 P3 link matrix: the library of one cell (link_matrix_cfg.py)."] + lib) + "\n", \
           "\n".join(head + ["use mlib::*;"] + prog) + "\n"

def limit():
    resource.setrlimit(resource.RLIMIT_AS, (4 << 30, 4 << 30))

def verdict(expect, out, errs, rc):
    lines = [l for l in out.splitlines() if l.strip()]
    last = lines[-1] if lines else ""
    err = next((l for l in errs.splitlines() if l.startswith("error") or "panicked" in l or "memory allocation" in l or l == "TIMEOUT"), "")
    if expect.startswith("error:"):
        v = "ok" if err.startswith(expect) else ("WRONG" if rc == 0 else "CRASH")
    elif rc == 0 and last == expect:
        v = "ok"
    elif "memory allocation" in err or err == "TIMEOUT" or "store memory limit" in errs + out or "out of memory" in errs + out:
        v = "RUNAWAY"
    elif "crashed" in err or "panicked" in err:
        v = "CRASH"
    elif err.startswith("error:") and not lines:
        v = "REFUSED"
    elif rc != 0:
        v = "CRASH"
    else:
        v = "WRONG"
    return v, last, err

def one(job):
    mode, native, runner, loft, env, d, name, text, expect = job
    cd = os.path.join(d, name.replace(".", "_"))
    os.makedirs(cd)
    f = os.path.join(cd, "cell.loft")
    if mode == "lib":
        lib, text = split(text)
        open(os.path.join(cd, "mlib.loft"), "w", encoding="utf-8").write(lib)
    open(f, "w", encoding="utf-8").write(text)
    try:
        if mode == "html":
            p = subprocess.run([loft, "--html", "cell.html", "cell.loft"], env=env, capture_output=True, text=True, cwd=cd, timeout=300)
            errs = "\n".join(l for l in p.stderr.splitlines() if l.startswith("error"))
            if not os.path.exists(os.path.join(cd, "cell.html")):
                return name, verdict(expect, "", errs or "error: no page was written", 1)
            if expect.startswith("error:"):
                return name, ("WRONG", "", "a page was written")
            q = subprocess.run(["node", runner, os.path.join(cd, "cell.html")], capture_output=True, text=True,
                               cwd=os.path.dirname(runner), timeout=90)
            log = [l for l in q.stdout.splitlines() if l.strip()]
            if log and log[-1] == expect and not any("PAGEERROR" in l or "RuntimeError" in l for l in log):
                return name, ("ok", log[-1], "")
            bad = next((l for l in log if "PAGEERROR" in l or "RuntimeError" in l or "panicked" in l or "[loft]" in l), "")
            if not bad:
                return name, ("WRONG", log[-1] if log else "", "")
            kind = "RUNAWAY" if "memory" in " ".join(log).lower() and "out of bounds" not in " ".join(log) else "CRASH"
            return name, (kind, "", bad)
        p = subprocess.run([loft, "--native" if native else "--interpret", f], env=env, capture_output=True, text=True,
                           cwd=cd, preexec_fn=None if native else limit, timeout=300)
        return name, verdict(expect, p.stdout, p.stderr, p.returncode)
    except subprocess.TimeoutExpired:
        return name, ("RUNAWAY", "", "TIMEOUT")

def run(mode, native, verbose, jobs, pick, runner):
    loft = os.environ.get("LOFT", "loft")
    env = dict(os.environ, LOFT_NO_CACHE="1", LOFT_TIMEOUT="240", LOFT_MEMORY_LIMIT="512M")
    if mode != "html":
        env.update(LOFT_STRICT_STORES="1", LOFT_POISON="1")
    res = {}
    with tempfile.TemporaryDirectory() as d:
        work = [(mode, native, runner, loft, env, d, n, t, e) for n, t, e in m.cells() if not pick or n in pick]
        with ThreadPoolExecutor(jobs) as pool:
            for name, r in pool.map(one, work):
                res[name] = r
                if verbose and r[0] != "ok":
                    print(f"{name:28} {r[0]:8} got[{r[1][:34]}] {r[2][:110]}", flush=True)
    short = {"ok": ".", "WRONG": "W", "CRASH": "C", "REFUSED": "R", "RUNAWAY": "M"}
    print("\none column per operation: " + " ".join(m.OPS) + "   (. ok  W wrong  R refused  C crash  M runaway  - no cell)")
    for s in m.STARTS:
        print(f"\n{s} — {m.STARTS[s][3]}")
        for w in m.WALKERS:
            row = [f"depth {dp} " + "".join(short[res[f'{s}.{w}.{dp}.{o}'][0]] if f"{s}.{w}.{dp}.{o}" in res else "-" for o in m.OPS)
                   for dp in m.DEPTHS]
            if any(k.startswith(f"{s}.{w}.") for k in res):
                print(f"  {w:8} " + "   ".join(row))
    bad = sum(1 for v in res.values() if v[0] != "ok")
    print(f"\n{len(res)} cells, {bad} not ok")
    return 1 if bad else 0

if __name__ == "__main__":
    a = sys.argv[1:]
    if not a or a[0] not in ("lib", "html", "plain"):
        print(__doc__); sys.exit(2)
    if "starts" in a:
        starts_variant()
    if "tree" in a:
        import link_matrix_more
        link_matrix_more.tree_variant()
    pick = m.arg(a, "--cells")
    pick = set(open(pick, encoding="utf-8").read().split()) if pick else None
    runner = os.path.abspath(m.arg(a, "--runner") or os.path.join(os.path.dirname(os.path.abspath(__file__)), "html_run.js"))
    sys.exit(run(a[0], "--native" in a, "-v" in a, int(m.arg(a, "--jobs") or 3), pick, runner))
