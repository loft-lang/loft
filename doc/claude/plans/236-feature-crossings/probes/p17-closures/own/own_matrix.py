#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 P17 — who releases a capture: every kind of captured value x the edges
formal/closures.md names for a closure record's lifetime.

  own_matrix.py run [--mode M] [--jobs N] [--kind K] [--scene S]   run the cells, print each answer
  own_matrix.py show KIND SCENE                                    print one cell's program

M is interp (the default: the answer, with the store checks on), records (the static
store checker: a cell is right when it reports nothing), w32, native, ship or html.
The kinds are capture_matrix.py's.  Every cell has one answer under each candidate rule
of the capture matrix: a scene never reads the outer name after a closure wrote it.
LOFT names the binary.
"""
import concurrent.futures
import os
import subprocess
import sys
import tempfile

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "capture"))
import capture_matrix as cm   # noqa: E402

FN = cm.FN
SCENES = {
    # (L-CapKeep) each run of a build is its own record; a pass nobody kept releases at its end
    "loop-count": "69",
    "loop-keep": "11",
    "loop-keep-count": "12 13",
    # (L-CapOne) records in opposite arms each own; two sequential ifs can both run
    "arms": "10 11",
    "arms-return": "11 12 15",
    "two-ifs": "21 9",
    # (L-FieldCall): a closure read out of a struct field is called where it is read; kept
    # in a local or returned, it is refused.  `refused: <text>` wants a refusal naming <text>.
    "field-copy": "refused: can only be called where it is read",
    "field-return": "refused: can only be called where it is read",
}


def program(kind, scene):
    _, pre, decl, rd, _, bump, _ = cm.KINDS[kind]
    bp = cm.fmt(bump, 0)
    cnt = f"{FN} {{ {bp} {rd} }}"
    none = f"{FN} {{ -1 }}"
    h = f"struct H {{ f: {FN} }}\n"
    if scene == "loop-count":
        return (f"{pre}fn main() {{ t = 0; for _i in 0..3 {{ {decl} c = {cnt}; t += c() + c(); }} "
                'println("{t}"); }\n')
    if scene == "loop-keep":
        return (f"{pre}fn main() {{ keep = {none}; for i in 0..3 {{ {decl} c = {FN} {{ {rd} + i }}; "
                'if i == 1 { keep = c; } } a = keep(); println("{a}"); }\n')
    if scene == "loop-keep-count":
        return (f"{pre}fn main() {{ keep = {none}; for i in 0..3 {{ {decl} c = {cnt}; c(); "
                'if i == 1 { keep = c; } } a = keep(); b = keep(); println("{a} {b}"); }\n')
    if scene == "arms":
        return (f"{pre}fn pick(p: boolean) -> integer {{ {decl} c = {none}; "
                f"if p {{ c = {FN} {{ {rd} }}; }} else {{ c = {FN} {{ {rd} + 1 }}; }} c() }}\n"
                'fn main() { a = pick(true); b = pick(false); println("{a} {b}"); }\n')
    if scene == "arms-return":
        return (f"{pre}fn mk(p: boolean) -> {FN} {{ {decl} if p {{ return {cnt}; }} {FN} {{ {rd} + 5 }} }}\n"
                'fn main() { f = mk(true); g = mk(false); a = f(); b = f(); c = g(); println("{a} {b} {c}"); }\n')
    if scene == "two-ifs":
        return (f"{pre}fn pick(p: boolean, q: boolean) -> integer {{ {decl} c = {none}; d = {none}; "
                f"if p {{ c = {FN} {{ {rd} }}; }} if q {{ d = {FN} {{ {rd} + 1 }}; }} c() + d() }}\n"
                'fn main() { a = pick(true, true); b = pick(true, false); println("{a} {b}"); }\n')
    if scene == "field-copy":
        return (f"{pre}{h}fn main() {{ {decl} h = H {{ f: {cnt} }}; a = h.f(); g = h.f; b = g(); "
                f"h.f = {FN} {{ 0 }}; c = g(); d = h.f(); " 'println("{a} {b} {c} {d}"); }\n')
    if scene == "field-return":
        return (f"{pre}{h}fn mk() -> H {{ {decl} H {{ f: {cnt} }} }}\n"
                'fn main() { h = mk(); a = h.f(); g = h.f; h = mk(); b = g(); c = h.f(); '
                'println("{a} {b} {c}"); }\n')
    raise KeyError(scene)


def run(kind, scene, mode):
    loft = os.environ.get("LOFT", "loft")
    with tempfile.TemporaryDirectory() as d:
        p = os.path.join(d, "cell.loft")
        with open(p, "w", encoding="utf-8") as fh:
            fh.write(program(kind, scene))
        env = dict(os.environ, LOFT_TIMEOUT="300", LOFT_NO_CACHE="1")
        if mode == "records":
            env["LOFT_OWN_ORACLE"] = "check-records"
            r = subprocess.run([loft, "--interpret", p], capture_output=True, text=True, env=env, cwd=d)
            red = [ln for ln in r.stderr.splitlines() if ln.startswith("RED ")]
            return ("silent" if not red else f"RED={len(red)}"), (red[0][:150] if red else "")
        if mode in ("interp", "w32"):
            env.update(LOFT_STRICT_STORES="1", LOFT_POISON="1")
        r = subprocess.run([loft] + cm.MODES[mode] + [p], capture_output=True, text=True, env=env, cwd=d)
        out, err, rc = r.stdout, r.stderr + r.stdout, r.returncode
        if mode == "html" and rc == 0:
            pg = next((q for q in (os.path.join(d, "page.html"), os.path.join(d, ".loft", "page.html"))
                       if os.path.exists(q)), None)
            if pg is None:
                rc = 1
            else:
                hr = subprocess.run(["node", cm.HTML_RUN, pg], capture_output=True, text=True, timeout=90)
                out, err, rc = hr.stdout, err + hr.stderr + hr.stdout, hr.returncode
        outl = [ln for ln in out.splitlines() if ln.strip() and not ln.startswith("[strict-store]")]
        errl = [ln for ln in err.splitlines()
                if ln.startswith(("error", "Error", "panic", "thread", "loft:"))
                or "freed twice" in ln or "NEVER FREED" in ln or "SIGSEGV" in ln or "defect" in ln]
        ans = outl[-1].strip() if outl else ""
        if rc != 0 or errl:
            ans = f"{ans} rc={rc}".strip()
        return ans, (errl[0][:170] if errl else "")


def main():
    a = sys.argv[1:]
    if a[:1] == ["show"]:
        print(program(a[1], a[2]), end="")
        return 0
    if a[:1] != ["run"]:
        print(__doc__)
        return 0 if a[:1] in (["-h"], ["--help"]) else 2
    mode = a[a.index("--mode") + 1] if "--mode" in a else "interp"
    jobs = int(a[a.index("--jobs") + 1]) if "--jobs" in a else 1
    only_k = a[a.index("--kind") + 1] if "--kind" in a else None
    only_s = a[a.index("--scene") + 1] if "--scene" in a else None
    todo = [(k, sc) for k in cm.KINDS if not only_k or k == only_k
            for sc in SCENES if not only_s or sc == only_s]
    with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        got = list(pool.map(lambda c: run(c[0], c[1], mode), todo))
    right, per = 0, {}
    for (kind, scene), (ans, note) in zip(todo, got):
        want = "silent" if mode == "records" else SCENES[scene]
        ok = ans == want or (want.startswith("refused: ") and "rc=" in ans
                             and want[len("refused: "):] in note)
        right += ok
        n, r = per.get(scene, (0, 0))
        per[scene] = (n + 1, r + ok)
        print(f"{kind:9} {scene:16} {'ok  ' if ok else 'NOT '} got[{ans}] want[{want}]" + (f"  {note}" if note else ""))
    print("; ".join(f"{k} {r}/{n}" for k, (n, r) in per.items()))
    print(f"{len(todo)} cells, {right} right, {len(todo) - right} not")
    return 0


if __name__ == "__main__":
    sys.exit(main())
