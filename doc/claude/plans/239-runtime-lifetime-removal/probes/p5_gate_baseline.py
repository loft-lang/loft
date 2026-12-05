#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""P5's gate set (@PLN239, design open question 7): every corpus function whose closure builds
are all Confined or OneHolder and that carries no run-time decider.

    p5_gate_baseline.py --bin LOFT [--root REPO] [--jobs N] > set.tsv

Diff the output against `../p5-gate-baseline.tsv`: a function that leaves the set, or whose
IR or C changes (`scripts/introspect_diff.sh --per-fn`, `--c`), fails P5's gate.
"""
import argparse, collections, concurrent.futures, os, re, subprocess

DEC = re.compile(r"\b(OpDistinctStore|OpFreeRefIfDistinct|OpStoreLive|OpFnRefDetachShared|OpReleaseRecIfDistinct)\(")
SUITE = os.environ.get("LOFT_SUITE_DIR", "")


def gate_fns(text):
    """The functions of one introspect dump that belong to the gate set."""
    if "=== ownership ===" not in text:
        return []
    body, own = text.split("=== ownership ===", 1)
    classes = collections.defaultdict(dict)
    fn = None
    for line in own.split("\n"):
        m = re.match(r"fn (\S+) ->", line)
        if m:
            fn = m.group(1)
            continue
        m = re.match(r"\s+build (\S+) class=(\w+)", line)
        if m and fn:
            classes[fn][m.group(1)] = m.group(2)
    bodies = collections.defaultdict(list)
    fn = None
    for line in body.split("\n"):
        m = re.match(r"fn ([^\s(:]+)\(", line)
        if m:
            fn = m.group(1)
            continue
        if line.startswith("byte-code for"):
            fn = None
            continue
        if fn:
            bodies[fn].append(line)
    return [f for f, cl in classes.items()
            if cl and all(c in ("Confined", "OneHolder") for c in cl.values())
            and not any(DEC.search(line) for line in bodies.get(f, []))]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", required=True)
    ap.add_argument("--root", default=".")
    ap.add_argument("--jobs", type=int, default=4)
    a = ap.parse_args()
    root = os.path.abspath(a.root)
    files = subprocess.run(["scripts/corpus_files.sh"], cwd=root, capture_output=True,
                           text=True, check=True).stdout.split()
    files = [f for f in files if re.search(r"fn *\(", open(os.path.join(root, f), encoding="utf-8", errors="replace").read())]
    env = dict(os.environ, LOFT_NO_CACHE="1", LOFT_TIMEOUT="120")

    def one(f):
        path = os.path.join(root, f)
        r = subprocess.run([os.path.abspath(a.bin), "--path", root, "introspect", "--all-fns",
                            "--show-bytecode", "--show-ownership", os.path.basename(path)],
                           cwd=os.path.dirname(path), capture_output=True, text=True, env=env,
                           check=False)
        name = os.path.realpath(path)
        if SUITE and name.startswith(os.path.realpath(SUITE) + "/"):
            name = "loft-suite/" + name[len(os.path.realpath(SUITE)) + 1:]
        else:
            name = os.path.relpath(name, root)
        return [(name, fn) for fn in gate_fns(r.stdout)]

    rows = []
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as ex:
        for got in ex.map(one, files):
            rows.extend(got)
    print("program\tfunction")
    for p, f in sorted(rows):
        print(f"{p}\t{f}")


if __name__ == "__main__":
    main()
