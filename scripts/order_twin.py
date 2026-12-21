#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The order twin (`@FR-F-Order`, @PLN251 step T2): does a program answer the same whatever
order its functions are declared in?

For each program it writes TWINS whose top-level functions are in another order —
`all`: reversed over every slot a function had (a function can move above a struct or a
constant it was below); `runs`: reversed inside each run of adjacent functions, so only
functions change order — and compares each twin with the program, by NAME:

  value       what it prints and its exit code, on each backend
  diagnostic  its diagnostics, sorted, positions masked
  lowering    per function, the final walk's `fn-end` lines of `LOFT_STATE_TRACE` and its
              rows of `loft introspect --show-ownership`
  refused     the twin does not compile where the program does

A row's kind is the first of `refused`, `value`, `diagnostic`, `lowering` that differs;
`same` rows are not written.  `@FR-F-Order` lets numbers differ, so a bytecode position or a
store number a program prints of itself is masked.

    scripts/order_twin.py [FILE.loft …]            # the corpus, compared with the ratchet
    scripts/order_twin.py --write                  # record today's rows as the ratchet
    scripts/order_twin.py --list FILE.loft …       # the rows only, no ratchet
    options: --loft BIN  --jobs N  --backends interpret,native  --keep DIR

The ratchet is `index/order_twin.tsv`: per kind, the count may fall and may not rise, and a
program may not gain a row or a worse kind.  The CONTROLS (@PLN251's probes, each with the
kind it must read) run first on every run: a control that reads another kind fails the run,
so a harness that compares nothing cannot pass.  A `#test` program runs through `--tests`.
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TSV = os.path.join(ROOT, "index", "order_twin.tsv")
PROBES = os.path.join(ROOT, "doc", "claude", "plans", "251-front-end-in-strata", "probes")
KINDS = ("refused", "value", "diagnostic", "lowering")
RANK = {k: i for i, k in enumerate(KINDS)}

# Each control and the worst kind its twins must read (@PLN251 steps.md T2).  `hook_order` reads
# `same` once bodies are walked in mention order (O6); `LOFT_WALK_ORDER=source` reads `value`.
CONTROLS = {
    "hook_order.loft": "same",
    "hook_order_first.loft": "same",
    # `same` from @PLN250's header sweep on; the build before it reads `value` (`plainnull`
    # against `opt-null`), as @PLN251's design measured.
    "index_trust.loft": "same",
    "index_trust_first.loft": "same",
    "cycle_order.loft": "lowering",
    "const_arg_below.loft": "same",
    "local_join.loft": "same",
    "late_local_target.loft": "same",
    "declared_null.loft": "same",
}

TOK = re.compile(r'//[^\n]*|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'|[A-Za-z_][A-Za-z0-9_]*|\s+|.', re.S)


def spans(src):
    """(start, end) of every top-level `fn` / `operator` item that has a body, its `pub` and
    the `#`-lines above it included."""
    toks = [(m.group(0), m.start(), m.end()) for m in TOK.finditer(src)]
    out, i, depth, n = [], 0, 0, len(toks)
    while i < n:
        t = toks[i][0]
        if t == "{":
            depth += 1
        elif t == "}":
            depth -= 1
        elif depth == 0 and t in ("fn", "operator"):
            start = toks[i][1]
            b = i - 1
            while b >= 0 and toks[b][0].isspace():
                b -= 1
            if b >= 0 and toks[b][0] == "pub":
                start = toks[b][1]
            k, par = i + 1, 0
            while k < n and not (toks[k][0] in "{;" and par == 0):
                if toks[k][0] == "(":
                    par += 1
                elif toks[k][0] == ")":
                    par -= 1
                k += 1
            if k < n and toks[k][0] == "{":
                d, e = 0, k
                while e < n:
                    if toks[e][0] == "{":
                        d += 1
                    elif toks[e][0] == "}":
                        d -= 1
                        if d == 0:
                            break
                    e += 1
                if e < n:
                    out.append((annotated(src, start), toks[e][2]))
                    i = e
        i += 1
    return out


FN_ATTRS = ("test", "recursive", "long", "unmeasured", "allocates")


def annotated(src, start):
    """`start` moved back over what marks the function below it: its attribute lines
    (`#test`, `#long` …, `parse_file_directives`) and the comment block directly above it,
    which holds its doc and its `@EXPECT_FAIL`.  A file directive (`#cwd`, `#width`) and a
    blank line stay where they are."""
    while True:
        head = src[:start]
        if not head.endswith("\n"):
            return start
        prev = head[:-1]
        line = prev[prev.rfind("\n") + 1:]
        s = line.strip()
        attr = s.startswith("#") and re.match(r"#(\w+)", s) and re.match(r"#(\w+)", s).group(1) in FN_ATTRS
        if not (attr or s.startswith("//")):
            return start
        start = prev.rfind("\n") + 1


def twin(src, runs):
    """The program with its functions in another order, or None when no function moves."""
    sp = spans(src)
    if len(sp) < 2:
        return None
    orig = [src[a:b] for a, b in sp]
    if runs:
        texts, run = [], [orig[0]]
        for n in range(1, len(sp)):
            gap = re.sub(r"//[^\n]*", "", src[sp[n - 1][1]:sp[n][0]])
            if gap.strip():
                texts += run[::-1]
                run = []
            run.append(orig[n])
        texts += run[::-1]
    else:
        texts = orig[::-1]
    if texts == orig:
        return None
    out, at = [], 0
    for (a, b), t in zip(sp, texts):
        out.append(src[at:a])
        out.append(t)
        at = b
    out.append(src[at:])
    return "".join(out)


POS = re.compile(r"\b\d+:\d+\b")
SELF_NUMBERS = re.compile(r"\b(?:pos|position|store|rec|at|bc)[ =:#]+\d+\b")


def masked(text, path):
    """`text` with the program's own path and the numbers `@FR-F-Order` lets differ masked."""
    text = text.replace(path, "<prog>").replace(os.path.basename(path), "<prog>")
    # A diagnostic printed on stdout (`--tests` does) names its position in the program.
    text = re.sub(r"<prog>:\d+:\d+", "<prog>:<pos>", text)
    # …and a diagnostic's text may quote a line of the program (`line 26 gives it …`).
    text = "\n".join(re.sub(r"\bline \d+\b", "line <n>", l) if DIAG.match(l.strip().lower()) else l
                     for l in text.split("\n"))
    return SELF_NUMBERS.sub("<n>", text)


def run(loft, path, mode, backend, env_extra=None):
    """(exit code, stdout, stderr) of one run, from the program's own directory."""
    env = dict(os.environ, LOFT_TIMEOUT="120", LOFT_NO_CACHE="1")
    env.update(env_extra or {})
    cmd = [loft, "--" + backend, "--lib", os.path.dirname(path)]
    cmd += ["--tests", path] if mode == "tests" else [path]
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, errors="replace", timeout=300,
                           env=env, cwd=run_dir(path))
        return r.returncode, r.stdout, r.stderr
    except subprocess.TimeoutExpired:
        return 124, "", "timeout"


def run_dir(path):
    """Where a program runs: the repository's root for its own programs, as the test runner
    runs them (a `#cwd` program reads paths from there), else the program's directory."""
    return ROOT if os.path.abspath(path).startswith(ROOT + os.sep) else os.path.dirname(path)


DIAG = re.compile(r"^(error|warning|advice)\b")


def diagnostics(stderr, path):
    return sorted(POS.sub("<pos>", masked(l, path)) for l in stderr.splitlines() if DIAG.match(l))


def final_walk(stderr):
    """Per function, the `fn-end` lines of the last walk that reached it, by name: a local's
    slot number follows the order the walk minted it in, which `@FR-F-Order` lets differ."""
    per = {}
    for l in stderr.splitlines():
        m = re.match(r"state (\d+) \S+ fn-end (\S+) (.*)$", l)
        if m:
            line = re.sub(r"^var \d+ ", "var ", m.group(3))
            # A split local is named by the position of its binding (`e#at0@136:15`).
            line = re.sub(r"@\d+:\d+", "@<pos>", line)
            per.setdefault(m.group(2), {}).setdefault(int(m.group(1)), []).append(line)
    return {f: sorted(walks[max(walks)]) for f, walks in per.items()}


def ownership(loft, path):
    """Per function, its ownership verdict and its rows by name, slot numbers left out."""
    try:
        r = subprocess.run([loft, "introspect", "--show-ownership", "--lib", os.path.dirname(path), path],
                           capture_output=True, text=True, errors="replace", timeout=300,
                           env=dict(os.environ, LOFT_NO_CACHE="1"), cwd=run_dir(path))
    except subprocess.TimeoutExpired:
        return {}
    per, cur = {}, None
    for l in r.stdout.splitlines():
        m = re.match(r"fn (\S+) -> (.*):$", l)
        if m:
            cur = m.group(1)
            per[cur] = [m.group(2)]
        elif cur and re.match(r"\s+\d+\s", l):
            per[cur].append(re.sub(r"^\s+\d+\s+", "", l).rstrip())
    return {f: sorted(rows[1:]) + rows[:1] for f, rows in per.items()}


def observe(loft, path, mode, backends):
    obs = {"value": {}, "diag": [], "walk": {}, "own": {}, "ok": True}
    for b in backends:
        extra = {"LOFT_STATE_TRACE": "1"} if b == "interpret" else None
        code, out, err = run(loft, path, mode, b, extra)
        out = masked(out, path)
        if mode == "tests":
            # `--tests` runs and lists a file's tests in declaration order, which the twin
            # changes on purpose: its lines are compared as a sorted list.  The names on an
            # `ok` line (every test passed) are compared by count: a claim above the file's
            # first function is the file's own (`parse_annotations`), so a twin that puts
            # another function first moves one name off the list and the verdict not at all.
            out = re.sub(r"\((\d+) fns: ([^)]*)\)", lambda m: f"({m.group(1)} fns)", out)
            out = "\n".join(sorted(out.splitlines()))
        obs["value"][b] = (code, out)
        if b == backends[0]:
            obs["diag"] = diagnostics(err, path)
            obs["walk"] = final_walk(err)
            # The exit code names the phase that stopped the run: 3 is a refused compile, and
            # a compiler panic is no run either.  A failed assert (1) is a run that answered.
            obs["compiled"] = code != 3 and "panicked at" not in err
            # (`--tests` prints a file's errors on stdout.)
            said = [l.strip() for l in (err + "\n" + out).splitlines()]
            obs["first_err"] = next((l for l in said if l.lower().startswith("error") or "panicked" in l),
                                    next((l for l in said if DIAG.match(l.lower())), ""))
    obs["own"] = ownership(loft, path)
    return obs


def compare(a, b):
    """(kind, why) of twin `b` against program `a`, or ('same', '')."""
    if a["compiled"] and not b["compiled"]:
        return "refused", b["first_err"][:150]
    for be, va in a["value"].items():
        vb = b["value"].get(be)
        if va != vb:
            return "value", f"{be}: exit {va[0]} -> {vb[0]}" + ("" if va[1] == vb[1] else ", output")
    if a["diag"] != b["diag"]:
        gone = [d for d in a["diag"] if d not in b["diag"]]
        new = [d for d in b["diag"] if d not in a["diag"]]
        return "diagnostic", ((gone and "- " + gone[0]) or ("+ " + new[0]))[:150]
    for name in sorted(set(a["walk"]) | set(b["walk"])):
        if a["walk"].get(name) != b["walk"].get(name):
            return "lowering", f"state {name}"
    for name in sorted(set(a["own"]) | set(b["own"])):
        if a["own"].get(name) != b["own"].get(name):
            return "lowering", f"ownership {name}"
    return "same", ""


def one(loft, keep, backends, path):
    src = open(path, encoding="utf-8", errors="replace").read()
    if re.search(r"^(pub\s+)?fn main\b", src, re.M):
        mode = "main"
    elif re.search(r"^#test\b|^\s*fn test\w*\s*\(", src, re.M):
        mode = "tests"
    else:
        return []
    rows, a = [], None
    for kind in ("all", "runs"):
        tw = twin(src, kind == "runs")
        if tw is None:
            continue
        # The twin sits beside the program under a name of its own, so a `use` of a sibling
        # file and a relative data path resolve as they do for the program.
        tp = os.path.join(os.path.dirname(path), f".order-twin-{kind}-{os.getpid()}-{os.path.basename(path)}")
        try:
            with open(tp, "w", encoding="utf-8") as f:
                f.write(tw.replace(os.path.basename(path), os.path.basename(tp)))
            a = a or observe(loft, path, mode, backends)
            b = observe(loft, tp, mode, backends)
            if keep:
                shutil.copy(tp, os.path.join(keep, f"{kind}-{os.path.basename(path)}"))
        finally:
            if os.path.exists(tp):
                os.remove(tp)
        b = {**b, "value": {k: (c, o.replace(os.path.basename(tp), "<prog>")) for k, (c, o) in b["value"].items()}}
        verdict, why = compare(a, b)
        rows.append((os.path.relpath(path, ROOT), kind, verdict, why))
    return rows


def worst(rows):
    kinds = [k for _, _, k, _ in rows if k != "same"]
    return min(kinds, key=RANK.get) if kinds else "same"


def read_tsv():
    if not os.path.exists(TSV):
        return {}
    out = {}
    for l in open(TSV, encoding="utf-8"):
        if l.startswith("#") or not l.strip():
            continue
        path, kind, verdict, why = (l.rstrip("\n").split("\t") + ["", "", "", ""])[:4]
        out[(path, kind)] = (verdict, why)
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("files", nargs="*")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--backends", default="interpret,native")
    ap.add_argument("--write", action="store_true")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--keep")
    o = ap.parse_args()
    loft, backends = os.path.abspath(o.loft), o.backends.split(",")
    if o.keep:
        os.makedirs(o.keep, exist_ok=True)
    files = [os.path.abspath(f) for f in o.files] or sorted(
        os.path.join(ROOT, "tests", "scripts", f) for f in os.listdir(os.path.join(ROOT, "tests", "scripts"))
        if f.endswith(".loft") and not f.startswith("."))
    controls = [os.path.join(PROBES, c) for c in CONTROLS]
    with ThreadPoolExecutor(max_workers=o.jobs) as ex:
        results = dict(zip(controls + files, ex.map(lambda p: one(loft, o.keep, backends, p), controls + files)))
    failed = False
    for c, want in CONTROLS.items():
        got = worst(results[os.path.join(PROBES, c)])
        if got != want:
            print(f"control {c}: reads {got}, must read {want}", file=sys.stderr)
            failed = True
    rows = sorted(r for f in files for r in results[f] if r[2] != "same")
    counts = {k: sum(1 for r in rows if r[2] == k) for k in KINDS}
    programs = sum(1 for f in files if results[f])
    summary = f"# {programs} programs: " + ", ".join(f"{k} {counts[k]}" for k in KINDS)
    if o.list or o.write:
        for r in rows:
            print("\t".join(r))
        print(summary)
    if failed:
        sys.exit("order_twin: a control reads the wrong kind — the harness is not comparing what it says")
    if o.write:
        with open(TSV, "w", encoding="utf-8") as f:
            f.write("# The order twin's rows (scripts/order_twin.py, @FR-F-Order): every program whose\n"
                    "# functions in another order answer otherwise.  A ratchet: per kind the count may fall\n"
                    "# and may not rise.  Rewrite with `scripts/order_twin.py --write` over the whole corpus.\n")
            f.write(summary + "\n")
            for r in rows:
                f.write("\t".join(r) + "\n")
        return
    if o.list:
        return
    base = read_tsv()
    ran = {os.path.relpath(f, ROOT) for f in files}
    worse = [r for r in rows if (r[0], r[1]) not in base or RANK[r[2]] < RANK.get(base[(r[0], r[1])][0], 99)]
    fixed = [k for k in base if k[0] in ran and not any((r[0], r[1]) == k for r in rows)]
    for r in worse:
        print("new\t" + "\t".join(r))
    for k in fixed:
        print(f"same now\t{k[0]}\t{k[1]}\t(was {base[k][0]}: run --write to lower the ratchet)")
    print(summary)
    if worse:
        sys.exit(f"order_twin: {len(worse)} program(s) answer otherwise in another order and are not in {os.path.relpath(TSV, ROOT)}")


if __name__ == "__main__":
    main()
