#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The return matrix — every way of returning, with every kind of nullable result
(@PLN236, doc/claude/plans/236-feature-crossings/README.md § P2).

A function hands a value back by a tail expression, an early `return`, a call in tail
position, a bound local, the arms of an `if` or a `match`, a `??` chain, out of a loop.
Each of those is lowered per KIND of result — a scalar, a text, a vector, a record, an enum
with fields, a record that holds its own type — and a pair nobody wrote a test for can
answer wrong without a word: a miss that comes back as a record of defaults reads as a hit.
`@FR-F-Ret` says what a function answers and `@FR-N-Road` that `T?` takes the road `T`
takes; this tool runs the product and compares every answer with a model.

    list       the axes and the count of cells.
    gen DIR    write the programs and, beside each, the lines the model expects.
    run        run cells and say which fail.  `--kind`, `--origin`, `--way` narrow it (each
               may repeat); `--backend interp|c|both`; `-v` prints every cell; `--tsv FILE`
               keeps every verdict; `--keep DIR` keeps the programs.
    cell ID    one cell alone (`node.view.tailself`): its program printed, run on both
               backends, each field that differs named.
    selftest   prove a run can fail: a planted function that answers a hit for every key
               must be reported WRONG, and the cells beside it must not inherit its verdict.
    gate       both backends against scripts/return_matrix.baseline: a cell that is not ok
               and not listed fails (BROKEN), and so does a listed one that now passes
               (FIXED).  `--update` rewrites the baseline from this run.

The axes:
    kind     the result's type, declared `T?`: int, flt, bool, col (a plain enum), txt, vec,
             pt (a two-integer record), item (a record with a text and a vector), shape (an
             enum with fields), node (the record the function walks).
    origin   where a hit's value comes from: `view` a part of the argument, `fresh` built in
             the function, and for node `child` — the argument's `next`, null at the last.
    way      how the function hands it back (WAYS below).

The world is a list of three cells with keys 3, 5, 7.  The cell with key 5 holds every
type's DEFAULT (0, false, the first variant, "", [], a record of zeros), so a hit that
answers a default and a miss that answers null are told apart only by `== null`.

What a cell asserts, per backend:
    value   at two USE SITES, a line each.  `bound`: for the keys 3, 5, 7, a key that is
            absent and an absent argument, whether the answer is null and, through `??`,
            what it holds; then one local assigned three times.  `inline`: the call used
            with no local.  Each ends with the list the function was handed, read again;
    leak    the interpreter under `LOFT_STRICT_STORES` and `LOFT_POISON` reports nothing;
    static  the store records (`LOFT_OWN_ORACLE=check-records`) report no RED finding in
            the cell's functions — a fault the run's values do not reach.
A cell the compiler refuses is REFUSED.  The expected values come from MODEL below, written
from the world's definition and not from a run; every program first prints the world as
loft reads it with no function return involved (`ctl`), and a run whose `ctl` differs from
the model fails as a whole — the model is checked before it is believed.

The cells of one kind and origin are the functions of one program; a program a backend
refuses or crashes on is run again cell by cell, so one cell cannot hide the others.

@falsified-at: hand-measured — on a build of main 0526fcd0e, which answers a record of
defaults for a miss in a `-> S?` walk, `return_matrix.py run --kind node` reports
`node.view.tailself` WRONG on both backends; with `LOFT_NO_NULLABLE_RETBUF=1`, which takes
that lowering out, the same cell is ok.  `selftest` plants a wrong answer and a wrong model.
"""
import argparse
import concurrent.futures
import os
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = os.path.join(ROOT, "scripts", "return_matrix.baseline")
KEYS = (3, 5, 7)
MISS = 99


def loft_binary():
    if os.environ.get("LOFT"):
        return os.environ["LOFT"]
    built = os.path.join(ROOT, "target", "release", "loft")
    return built if os.path.exists(built) else "loft"


def fnum(x):
    return str(int(x)) if x == int(x) else repr(x)


def tf(b):
    return "true" if b else "false"


# ---- the world --------------------------------------------------------------------------
PRELUDE = """enum Color { Red, Green, Blue, Gray }
enum Shape { Dot { r: integer }, Box { w: integer, h: integer } }
enum Sel { Hit, Miss }
struct Pt { x: integer, y: integer }
struct Item { a: integer, b: text, c: float, d: vector<integer> }
struct Cell { key: integer, n: integer, f: float, ok: boolean, col: Color, s: text, xs: vector<integer>, pt: Pt, item: Item, shape: Shape, next: Cell? }
fn area(s: Shape) -> integer { match s { Dot { r } => r, Box { w, h } => w * h } }
fn tsum(v: vector<integer>) -> integer { t = 0; for x in v { t += x; } t }
fn col_of(k: integer) -> Color { if k == 3 { Green } else if k == 5 { Red } else { Blue } }
fn xs_of(k: integer) -> vector<integer> { e: vector<integer> = []; if k == 5 { return e; } [k, k + 1] }
fn shape_of(k: integer) -> Shape { if k == 5 { Dot { r: 0 } } else { Box { w: k, h: 2 } } }
fn mk(k: integer, nx: Cell?) -> Cell { Cell { key: k, n: (k - 5) * 10, f: (k - 5) as float * 1.5, ok: k != 5, col: col_of(k), s: if k == 5 { "" } else { "s{k}" }, xs: xs_of(k), pt: Pt { x: k - 5, y: (k - 5) * 2 }, item: Item { a: (k - 5) * 3, b: if k == 5 { "" } else { "b{k}" }, c: 0.5, d: xs_of(k) }, shape: shape_of(k), next: nx } }
fn chain() -> Cell { mk(3, mk(5, mk(7, null))) }
fn cells() -> vector<Cell> { [mk(3, null), mk(5, null), mk(7, null)] }
fn sel(c: Cell?, k: integer) -> Sel { if c == null { return Miss; } if c.key == k { Hit } else { Miss } }
"""
# The list a cell was handed, read again after every call; the same for every cell.
WORLD = '{l.key}:{l.next.key ?? -1}:{l.next.next.key ?? -1}:{l.n}:{l.pt.y}:[{l.s}]:{len(l.xs)}:{l.next.next.n ?? -1}'
WORLD_MODEL = "3:5:7:-20:-4:[s3]:2:20"


def vec_fp(v):
    return f"{len(v)}:{sum(v)}"


def xs_of(k):
    return [] if k == 5 else [k, k + 1]


def node_fp(k):
    return f"{k}:{(k - 5) * 10}"


# kind -> the type, `fp` (what a result holds, read through `??`; `<R>` the result), the
# model's text for null, and per origin the loft expression of a hit (`<c>` the cell) with
# the model of what `fp` then prints for the cell with key k (None: the hit is null).
KINDS = {
    "int": dict(type="integer", fp="{<R> ?? -1}", null="-1", origins={
        "view": ("<c>.n", lambda k: str((k - 5) * 10)),
        "fresh": ("<c>.key * 100", lambda k: str(k * 100))}),
    "flt": dict(type="float", fp="{<R> ?? -99.5}", null="-99.5", origins={
        "view": ("<c>.f", lambda k: fnum((k - 5) * 1.5)),
        "fresh": ("<c>.f + 0.25", lambda k: fnum((k - 5) * 1.5 + 0.25))}),
    "bool": dict(type="boolean", fp="{<R> ?? false}{<R> ?? true}", null="falsetrue", origins={
        "view": ("<c>.ok", lambda k: tf(k != 5) * 2),
        "fresh": ("<c>.key > 4", lambda k: tf(k > 4) * 2)}),
    "col": dict(type="Color", fp="{<R> ?? Gray}", null="Gray", origins={
        "view": ("<c>.col", lambda k: {3: "Green", 5: "Red", 7: "Blue"}[k]),
        "fresh": ("if <c>.key > 4 { Blue } else { Red }", lambda k: "Blue" if k > 4 else "Red")}),
    "txt": dict(type="text", fp='[{<R> ?? "none"}]', null="[none]", origins={
        "view": ("<c>.s", lambda k: "[]" if k == 5 else f"[s{k}]"),
        "fresh": ('"t{<c>.key}"', lambda k: f"[t{k}]")}),
    "vec": dict(type="vector<integer>", fp="{len(<R> ?? [9, 9, 9])}:{tsum(<R> ?? [9, 9, 9])}", null="3:27", origins={
        "view": ("<c>.xs", lambda k: vec_fp(xs_of(k))),
        "fresh": ("[<c>.key, 1]", lambda k: vec_fp([k, 1]))}),
    "pt": dict(type="Pt", fp="{<R>.x ?? -1}:{<R>.y ?? -1}", null="-1:-1", origins={
        "view": ("<c>.pt", lambda k: f"{k - 5}:{(k - 5) * 2}"),
        "fresh": ("Pt { x: <c>.key, y: 1 }", lambda k: f"{k}:1")}),
    "item": dict(type="Item", fp='{<R>.a ?? -1}:[{<R>.b ?? "none"}]:{len(<R>.d ?? [9, 9, 9])}', null="-1:[none]:3", origins={
        "view": ("<c>.item", lambda k: f"{(k - 5) * 3}:[{'' if k == 5 else f'b{k}'}]:{len(xs_of(k))}"),
        "fresh": ('Item { a: <c>.key, b: "f", c: 0.5, d: [1, 2] }', lambda k: f"{k}:[f]:2")}),
    "shape": dict(type="Shape", fp="{area(<R> ?? Box { w: -1, h: 1 })}", null="-1", origins={
        "view": ("<c>.shape", lambda k: str(0 if k == 5 else k * 2)),
        "fresh": ("Box { w: <c>.key, h: 3 }", lambda k: str(k * 3))}),
    "node": dict(type="Cell", fp="{<R>.key ?? -1}:{<R>.n ?? -1}", null="-1:-1", origins={
        "view": ("<c>", node_fp),
        "fresh": ("mk(<c>.key + 100, null)", lambda k: node_fp(k + 100)),
        "child": ("<c>.next", lambda k: node_fp(KEYS[KEYS.index(k) + 1]) if k != KEYS[-1] else None)}),
}

# way -> (which cells it can reach, the function's body).  `{F}` the function itself, `{B}`
# the base function of the batch (the body of `tailnull`), `{H}` a hit on `c`.
WAYS = {
    "tailnull": ("head", "{{ if c == null {{ return null; }} if c.key == k {{ return {H}; }} null }}"),
    "early": ("head", "{{ if c == null {{ return null; }} if c.key == k {{ return {H}; }} return null; }}"),
    "tail": ("head", "{{ if c == null {{ return null; }} if c.key != k {{ return null; }} {H} }}"),
    "ifarms": ("head", "{{ if c == null {{ null }} else if c.key == k {{ {H} }} else {{ null }} }}"),
    "match": ("head", "{{ match sel(c, k) {{ Hit => {H}, Miss => null }} }}"),
    "forward": ("head", "{{ {B}(c, k) }}"),
    "bound": ("head", "{{ r = {B}(c, k); r }}"),
    "boundret": ("head", "{{ r = {B}(c, k); return r; }}"),
    "guard": ("head", "{{ x = {B}(c, k) ?? return null; x }}"),
    "coalesce": ("two", "{{ {B}(c, k) ?? {B}(c.next, k) }}"),
    "tailself": ("walk", "{{ if c == null {{ return null; }} if c.key == k {{ return {H}; }} {F}(c.next, k) }}"),
    "boundself": ("walk", "{{ if c == null {{ return null; }} if c.key == k {{ return {H}; }} r = {F}(c.next, k); r }}"),
    "ifself": ("walk", "{{ if c == null {{ null }} else if c.key == k {{ {H} }} else {{ {F}(c.next, k) }} }}"),
    "coalself": ("walk", "{{ if c == null {{ return null; }} {B}(c, k) ?? {F}(c.next, k) }}"),
    "loop": ("walk", "{{ for e in cs {{ if e.key == k {{ return {HE}; }} }} null }}"),
}
REACH = {"head": 1, "two": 2, "walk": 3}
# A cell prints two lines, one per USE SITE: its answers bound to locals, and the call used
# with no local (`f(l, 5).x ?? -1`), which is a lowering of its own.
SITES = {"bound": ("k3", "k5", "k7", "miss", "noarg", "q3", "q99", "q7", "world"),
         "inline": ("inl99", "inl5", "world")}


def cells_of(kinds=None, origins=None, ways=None):
    """Every (kind, origin, way) asked for; the `child` origin of node has no loop way."""
    for kind, spec in KINDS.items():
        if kinds and kind not in kinds:
            continue
        for origin in spec["origins"]:
            if origins and origin not in origins:
                continue
            for way in WAYS:
                if ways and way not in ways:
                    continue
                if origin == "child" and way == "loop":
                    continue  # a vector's element has no `next` to answer
                yield kind, origin, way


def cell_id(kind, origin, way):
    return f"{kind}.{origin}.{way}"


# ---- the model --------------------------------------------------------------------------
def answer(kind, origin, way, k, present=True):
    """What `fp` prints for the call with key k, `null/…` first; from the definitions only."""
    spec = KINDS[kind]
    reach = KEYS[:REACH[WAYS[way][0]]] if present else ()
    held = spec["origins"][origin][1](k) if k in reach else None
    return f"{tf(held is None)}/{spec['null'] if held is None else held}"


def expected(kind, origin, way):
    a = lambda k, present=True: answer(kind, origin, way, k, present)
    return {"k3": a(3), "k5": a(5), "k7": a(7), "miss": a(MISS), "noarg": a(3, False),
            "q3": a(3), "q99": a(MISS), "q7": a(7), "inl99": a(MISS), "inl5": a(5), "world": WORLD_MODEL}


def ctl_expected(kind, origin):
    spec = KINDS[kind]
    out = []
    for k in KEYS:
        held = spec["origins"][origin][1](k)
        out.append(f"{tf(held is None)}/{spec['null'] if held is None else held}")
    return " ".join(out)


# ---- the programs -----------------------------------------------------------------------
def fn_name(way):
    return "b_" if way == "tailnull" else f"w_{way}"


def way_fn(kind, origin, way, body=None):
    spec = KINDS[kind]
    hit = spec["origins"][origin][0]
    text = (body or WAYS[way][1]).format(F=fn_name(way), B="b_", H=hit.replace("<c>", "c"), HE=hit.replace("<c>", "e"))
    arg = "cs: vector<Cell>" if way == "loop" else "c: Cell?"
    return f"fn {fn_name(way)}({arg}, k: integer) -> {spec['type']}? {text}"


def test_fn(kind, origin, way, name=None):
    """The two functions of a cell: `t_` binds every answer to a local, `u_` uses the call
    in place.  Each builds its own world and prints one line."""
    spec = KINDS[kind]
    f = fn_name(way)
    loop = way == "loop"
    a, none = ("cs", "ev") if loop else ("l", "nl")
    show = lambda r: "{" + r + " == null}/" + spec["fp"].replace("<R>", r)
    cid = cell_id(kind, origin, name or way)
    world = "  l = chain();" + (" cs = cells();" if loop else "")
    t = [f"fn t_{name or way}() {{", world + (" ev: vector<Cell> = [];" if loop else " nl: Cell? = null;"),
         f'  print("{cid}@bound|");']
    for i, (arg, k) in enumerate(((a, 3), (a, 5), (a, 7), (a, MISS), (none, 3)), 1):
        t.append(f'  r{i} = {f}({arg}, {k}); print("{show(f"r{i}")} ");')
    t.append(f'  q = {f}({a}, 3); print("{show("q")} "); q = {f}({a}, {MISS}); print("{show("q")} "); '
             f'q = {f}({a}, 7); print("{show("q")} ");')
    t += [f'  println("{WORLD}");', "}"]
    u = [f"fn u_{name or way}() {{", world, f'  print("{cid}@inline|");',
         f'  print("{show(f"{f}({a}, {MISS})")} {show(f"{f}({a}, 5)")} ");', f'  println("{WORLD}");', "}"]
    return "\n".join(t + u)


def ctl_fn(kind, origin):
    spec = KINDS[kind]
    hit = spec["origins"][origin][0].replace("<c>", "c")
    show = "{v == null}/" + spec["fp"].replace("<R>", "v")
    return (f'fn ctl_one(c: Cell) {{ v: {spec["type"]}? = {hit}; print("{show} "); }}\n'
            f'fn ctl() {{ print("ctl|"); ctl_one(chain()); ctl_one(mk(5, mk(7, null))); ctl_one(mk(7, null)); println(""); }}')


def program(kind, origin, ways, extra=()):
    """One program: the world, the base function, each way's function and its test.
    `extra` is (name, body) pairs of planted functions the selftest adds."""
    out = ["// Copyright (c) 2026 Jurjen Stellingwerff", "// SPDX-License-Identifier: LGPL-3.0-or-later",
           f"// @FR-F-Ret @FR-N-Road — the return matrix, kind `{kind}`, origin `{origin}`.",
           "// GENERATED by scripts/return_matrix.py; edit the generator, not this file.",
           PRELUDE.rstrip(), way_fn(kind, origin, "tailnull")]
    calls = []
    for way in ways:
        if way != "tailnull":
            out.append(way_fn(kind, origin, way))
        out.append(test_fn(kind, origin, way))
        calls.append(f"t_{way}(); u_{way}();")
    for name, body in extra:
        out.append(way_fn(kind, origin, "early", body).replace("fn w_early(", f"fn w_{name}("))
        out.append(test_fn(kind, origin, "early", name).replace("w_early(", f"w_{name}("))
        calls.append(f"t_{name}(); u_{name}();")
    out.append(ctl_fn(kind, origin))
    out.append("fn main() { ctl(); " + " ".join(calls) + " }")
    return "\n".join(out) + "\n"


# ---- running ----------------------------------------------------------------------------
TIME = {"interp": 120, "c": 300}


def run_loft(path, backend, records=False):
    env = dict(os.environ, LOFT_TIMEOUT=str(TIME[backend]), LOFT_NO_CACHE="1")
    if records:
        env["LOFT_OWN_ORACLE"] = "check-records"
    elif backend == "interp":
        env.update(LOFT_STRICT_STORES="1", LOFT_POISON="1")
    cmd = [loft_binary(), "--interpret" if backend == "interp" else "--native", path]
    try:
        p = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=TIME[backend] + 60)
        return p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired:
        return 124, "", "return_matrix: no answer within the time limit"


def first_error(stderr):
    for line in stderr.splitlines():
        if re.match(r"\s*(error|Error|thread|panicked|\[strict-store\]|return_matrix:)", line):
            return line.strip()[:160]
    return (stderr.strip().splitlines() or ["no output"])[-1][:160]


def judge(got, want, names):
    """ok, or the fields that differ as `field got≠want`."""
    parts = got.split(" ")
    if len(parts) != len(names):
        return f"{len(parts)} field(s) of {len(names)}"
    bad = [f"{n} {g}≠{want[n]}" for n, g in zip(names, parts) if g != want[n]]
    return "ok" if not bad else "; ".join(bad)


RANK = ("ok", "LEAK", "WRONG", "CRASH", "REFUSED")


def run_batch(workdir, kind, origin, ways, backend, extra=()):
    """{cell id: (verdict, detail)} for one program on one backend; a program the backend
    refuses or dies on is run again one cell at a time."""
    names = list(ways) + [n for n, _ in extra]
    tag = f"{kind}.{origin}" + ("" if len(names) > 1 else f".{names[0]}")
    d = os.path.join(workdir, f"{tag}.{backend}")
    os.makedirs(d, exist_ok=True)
    path = os.path.join(d, f"{tag.replace('.', '_')}.loft")
    with open(path, "w", encoding="utf-8") as f:
        f.write(program(kind, origin, ways, extra))
    rc, out, err = run_loft(path, backend)
    lines = dict(l.split("|", 1) for l in out.splitlines() if "|" in l)
    res = {}
    if lines.get("ctl", "").strip() != ctl_expected(kind, origin) and "ctl" in lines:
        return {cell_id(kind, origin, n): ("MODEL", f"ctl {lines['ctl'].strip()}≠{ctl_expected(kind, origin)}") for n in names}
    missing = [n for n in names if any(f"{cell_id(kind, origin, n)}@{site}" not in lines for site in SITES)]
    leak = backend == "interp" and "[strict-store]" in err
    if (missing or leak or rc != 0) and len(names) > 1:
        for n in names:  # one cell stops the program, or leaks: each alone, to say which
            one = [(x, b) for x, b in extra if x == n]
            res.update(run_batch(workdir, kind, origin, [] if one else [n], backend, one))
        return res
    for n in names:
        cid = cell_id(kind, origin, n)
        want = expected(kind, origin, n if n in WAYS else "early")
        verdict, notes = "ok", []
        for site, fields in SITES.items():
            line = lines.get(f"{cid}@{site}")
            if line is None:
                refused = re.search(r"^\s*error", err, re.M) and not out.strip()
                v, note = ("REFUSED" if refused else "CRASH"), first_error(err)
            else:
                note = judge(line.strip(), want, fields)
                v = "ok" if note == "ok" else "CRASH" if "field(s) of" in note else "WRONG"
                if v == "CRASH":
                    note = f"{note}: {first_error(err)}"
            if v != "ok":
                notes.append(f"{site}: {note}")
                verdict = max(verdict, v, key=RANK.index)
            if v in ("REFUSED", "CRASH"):
                break  # nothing after it ran
        if verdict == "ok" and leak:
            verdict, notes = "LEAK", [first_error(err)]
        elif verdict == "ok" and rc != 0:
            verdict, notes = "CRASH", [f"exit {rc}: {first_error(err)}"]
        res[cid] = (verdict, " || ".join(notes))
    return res


def run_records(workdir, kind, origin, ways):
    """{cell id: count} of the store records' RED findings, by the function each names."""
    d = os.path.join(workdir, f"{kind}.{origin}.records")
    os.makedirs(d, exist_ok=True)
    path = os.path.join(d, f"{kind}_{origin}.loft")
    with open(path, "w", encoding="utf-8") as f:
        f.write(program(kind, origin, ways))
    _, out, err = run_loft(path, "interp", records=True)
    red = {}
    for m in re.finditer(r"^RED n_(\w+): (\S+)", out + "\n" + err, re.M):
        fn, what = m.group(1), m.group(2)
        way = "tailnull" if fn == "b_" else fn[2:]
        where = {"t_": "bound site", "u_": "inline site"}.get(fn[:2], "the function")
        if way in ways:
            red.setdefault(cell_id(kind, origin, way), []).append(f"{what} at the {where}" if where != "the function" else f"{what} in the function")
    return {cid: "; ".join(f"{n}× {w}" for w, n in sorted({w: v.count(w) for w in v}.items())) for cid, v in red.items()}


def run_matrix(args, backends):
    """{(cell id, backend): (verdict, detail)}; the `static` backend is the store records."""
    groups = {}
    for kind, origin, way in cells_of(args.kind, args.origin, args.way):
        groups.setdefault((kind, origin), []).append(way)
    workdir = args.keep or tempfile.mkdtemp(prefix="return_matrix.")
    os.makedirs(workdir, exist_ok=True)
    results = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
        jobs = {}
        for (kind, origin), ways in groups.items():
            for b in backends:
                jobs[pool.submit(run_batch, workdir, kind, origin, ways, b)] = b
            if "interp" in backends:
                jobs[pool.submit(run_records, workdir, kind, origin, ways)] = "static"
        for fut in concurrent.futures.as_completed(jobs):
            b = jobs[fut]
            if b == "static":
                for cid, what in fut.result().items():
                    results[(cid, "static")] = ("RED", what)
            else:
                for cid, v in fut.result().items():
                    results[(cid, b)] = v
    if not args.keep:
        shutil.rmtree(workdir, ignore_errors=True)
    return results


def backends_of(name):
    return ["interp", "c"] if name == "both" else [name]


def report(results, verbose):
    bad = {k: v for k, v in results.items() if v[0] != "ok"}
    for (cid, b), (verdict, detail) in sorted(results.items()):
        if verbose or verdict != "ok":
            print(f"{cid:28} {b:7} {verdict:8} {detail}")
    cells = {cid for cid, _ in results}
    failing = {cid for cid, _ in bad}
    print(f"return_matrix: {len(cells)} cell(s), {len(failing)} not ok"
          + ("" if not bad else " — " + ", ".join(
              f"{v} {sum(1 for x in bad.values() if x[0] == v)}" for v in sorted({x[0] for x in bad.values()}))))
    return bad


def cmd_list(args):
    n = sum(1 for _ in cells_of())
    print(f"kinds   {' '.join(KINDS)}")
    print("origins view fresh (node: child)")
    print(f"ways    {' '.join(WAYS)}")
    print(f"cells   {n}")


def cmd_gen(args):
    os.makedirs(args.dir, exist_ok=True)
    groups = {}
    for kind, origin, way in cells_of():
        groups.setdefault((kind, origin), []).append(way)
    for (kind, origin), ways in groups.items():
        base = os.path.join(args.dir, f"{kind}_{origin}")
        with open(base + ".loft", "w", encoding="utf-8") as f:
            f.write(program(kind, origin, ways))
        with open(base + ".expect", "w", encoding="utf-8") as f:
            f.write(f"ctl|{ctl_expected(kind, origin)}\n")
            for way in ways:
                e = expected(kind, origin, way)
                for site, fields in SITES.items():
                    f.write(f"{cell_id(kind, origin, way)}@{site}|{' '.join(e[n] for n in fields)}\n")
    print(f"return_matrix: {len(groups)} program(s) in {args.dir}")


def cmd_run(args):
    results = run_matrix(args, backends_of(args.backend))
    if args.tsv:
        with open(args.tsv, "w", encoding="utf-8") as f:
            for (cid, b), (verdict, detail) in sorted(results.items()):
                f.write(f"{cid}\t{b}\t{verdict}\t{detail}\n")
    return 1 if report(results, args.verbose) else 0


def cmd_cell(args):
    kind, origin, way = args.cell.split(".")
    ways = [way]
    print(program(kind, origin, ways))
    workdir = tempfile.mkdtemp(prefix="return_matrix.")
    bad = 0
    for b in ("interp", "c"):
        v = run_batch(workdir, kind, origin, ways, b)[args.cell]
        print(f"{b:7} {v[0]:8} {v[1]}")
        bad += v[0] != "ok"
    red = run_records(workdir, kind, origin, ways).get(args.cell)
    print(f"static  {'RED      ' + red if red else 'ok'}")
    shutil.rmtree(workdir, ignore_errors=True)
    return 1 if bad or red else 0


def cmd_selftest(args):
    """A planted function that answers a hit whatever the key must read WRONG, the cell
    beside it must keep its own verdict, and a model that disagrees with the world must
    stop the run."""
    workdir = tempfile.mkdtemp(prefix="return_matrix.")
    planted = [("planted", "{{ if c == null {{ return null; }} {H} }}")]
    res = run_batch(workdir, "pt", "fresh", ["early"], "interp", planted)
    ok = True
    v = res.get("pt.fresh.planted", ("missing", ""))
    if v[0] != "WRONG" or "k5" not in v[1] or "miss" not in v[1] or "inl99" not in v[1]:
        print(f"FAIL: the planted function reads {v}"),
        ok = False
    if res.get("pt.fresh.early", ("missing", ""))[0] != "ok":
        print(f"FAIL: the cell beside the planted one reads {res.get('pt.fresh.early')}")
        ok = False
    saved = KINDS["pt"]["origins"]["fresh"]
    KINDS["pt"]["origins"]["fresh"] = (saved[0], lambda k: f"{k}:2")  # a model that is wrong
    try:
        res = run_batch(workdir, "pt", "fresh", ["early"], "interp")
    finally:
        KINDS["pt"]["origins"]["fresh"] = saved
    if res.get("pt.fresh.early", ("missing", ""))[0] != "MODEL":
        print(f"FAIL: a wrong model reads {res.get('pt.fresh.early')}")
        ok = False
    shutil.rmtree(workdir, ignore_errors=True)
    print("return_matrix selftest: " + ("ok — a planted wrong answer and a wrong model are both reported" if ok else "FAILED"))
    return 0 if ok else 1


def read_baseline():
    known = {}
    if os.path.exists(BASELINE):
        for line in open(BASELINE, encoding="utf-8"):
            line = line.split("#")[0].split()
            if len(line) >= 3:
                known[(line[0], line[1])] = line[2]
    return known


def cmd_gate(args):
    results = run_matrix(args, ["interp", "c"])
    now = {k: v[0] for k, v in results.items() if v[0] != "ok"}
    if args.update:
        with open(BASELINE, "w", encoding="utf-8") as f:
            f.write("# The cells of scripts/return_matrix.py that are not ok, by backend (`static`: the store\n"
                    "# records).  Written by `return_matrix.py gate --update`; a line leaves with its fix.\n")
            for (cid, b), verdict in sorted(now.items()):
                f.write(f"{cid} {b} {verdict}\n")
        print(f"return_matrix: baseline written, {len(now)} line(s)")
        return 0
    known = read_baseline()
    scope = {cid for cid, _ in results}
    broken = sorted(k for k in now if k not in known)
    fixed = sorted(k for k in known if k[0] in scope and k not in now)
    for cid, b in broken:
        print(f"BROKEN {cid} {b}: {results[(cid, b)][0]} {results[(cid, b)][1]}")
    for cid, b in fixed:
        print(f"FIXED  {cid} {b}: remove its line from scripts/return_matrix.baseline")
    print(f"return_matrix gate: {len(scope)} cell(s), {len(now)} known not ok, {len(broken)} broken, {len(fixed)} fixed")
    return 1 if broken or fixed else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0], formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--jobs", type=int, default=int(os.environ.get("RETURN_MATRIX_JOBS", "4")))
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("list")
    p = sub.add_parser("gen")
    p.add_argument("dir")
    narrow = lambda p: (p.add_argument("--kind", action="append", choices=list(KINDS)),
                        p.add_argument("--origin", action="append", choices=("view", "fresh", "child")),
                        p.add_argument("--way", action="append", choices=list(WAYS)),
                        p.add_argument("--keep", metavar="DIR", help="keep the programs and their outputs here"))
    p = sub.add_parser("run")
    narrow(p)
    p.add_argument("--backend", choices=("interp", "c", "both"), default="interp")
    p.add_argument("-v", "--verbose", action="store_true")
    p.add_argument("--tsv", metavar="FILE")
    p = sub.add_parser("cell")
    p.add_argument("cell", help="kind.origin.way")
    sub.add_parser("selftest")
    p = sub.add_parser("gate")
    narrow(p)
    p.add_argument("--update", action="store_true")
    args = ap.parse_args()
    return {"list": cmd_list, "gen": cmd_gen, "run": cmd_run, "cell": cmd_cell,
            "selftest": cmd_selftest, "gate": cmd_gate}[args.cmd](args) or 0


if __name__ == "__main__":
    sys.exit(main())
