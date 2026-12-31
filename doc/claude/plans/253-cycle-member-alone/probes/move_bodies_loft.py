#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The loft half of move_bodies.py: every read of a definition's `code` or `variables` goes to its `Body` (@PLN253).

usage: move_bodies_loft.py SITES [--write]     turn the tree the sites were listed on
       move_bodies_loft.py --calls [--write]   after a merge: give each call the body argument it lacks

How a branch that is behind follows, both halves (Rust: move_bodies.py).  The change is three commits: the structure alone, what the
two scripts make of the tree, and the part done by hand.
  1. Merge the parent of the structure commit, so that only this change is left between the branch and it.
  2. List the sites.  Apply move_bodies_sites.patch, build loft, take the patch out again, and run that loft over each entry program:
       that/loft --path . --check --lib … selfhost/front/loft.loft 2>&1 | grep -aE '^@(FLD|CALL)' > SITES
     The lines of all entry programs go in one file.  They are complete when the last `@` line is out, long before the check ends.
  3. Cherry-pick the structure commit, run move_bodies.py (both scripts stand beside the hand part, in a checkout of it) and `move_bodies_loft.py SITES --write`, commit.
  4. Merge the script commit with `-s ours`: both trees went through the same scripts, and the branch's own is the one to keep.
     Then merge the hand commit.  What conflicts now is a place the branch itself changed.
  5. `move_bodies_loft.py --calls --write`, `cargo check --all-targets` and a `--check` of selfhost/front/loft.loft name what is
     still to do by hand.

SITES holds `@FLD` for each field read off a `Definition`, `@CALL` for each call argument that is one.  A site that is
not where the file says stops the run and nothing is written: the tree is another, or is turned already.  `--calls`
may be run any number of times.

A name whose fields are only these two becomes a `Body` where it is bound; one that is read both ways gets a second
name, `<name>_body`, beside it.  A parameter does the same, and its callers follow.  Without --write it only counts.
Each place it cannot turn is named: those are done by hand.
"""
import collections, os, re, subprocess, sys

IR = {"code", "variables"}
OWN = "lib/loft_ir/src/ir.loft:"
ROOT = os.getcwd()
PAIR = {")": "(", "]": "[", "}": "{"}


def blank(s):
    """`s` with comments and the literal parts of texts blanked, what stands in a text's `{…}` kept."""
    out = list(s); i = 0; n = len(s); stack = []
    def text(i):
        while i < n:
            c = s[i]
            if c == "\\": out[i] = " "; out[i+1] = " " if s[i+1] != "\n" else "\n"; i += 2; continue
            if c == '"': return i + 1
            if c == "{":
                if s[i+1] == "{": out[i] = out[i+1] = " "; i += 2; continue
                i = code(i + 1, True); continue
            if c == "}" : out[i] = " "
            if c != "\n": out[i] = " "
            i += 1
        return i
    def code(i, hole):
        depth = 0
        while i < n:
            c = s[i]
            if s.startswith("//", i):
                while i < n and s[i] != "\n": out[i] = " "; i += 1
                continue
            if c == '"': i = text(i + 1); continue
            if hole and s.startswith('\\"', i):       # a text inside a hole, its quotes escaped
                i += 2
                while not s.startswith('\\"', i): out[i] = " "; i += 1
                i += 2; continue
            if c == "'":
                m = re.match(r"'(\\u\{[^}]*\}|\\.|[^'\\])'", s[i:])
                if m:
                    for k in range(i + 1, i + m.end() - 1): out[k] = " "
                    i += m.end(); continue
            if hole and c == "{": depth += 1
            if hole and c == "}":
                if not depth: return i + 1
                depth -= 1
            i += 1
        return i
    code(0, False)
    return "".join(out)


def match(s, i):
    """The end of the bracket that opens at `i`."""
    d = 0
    for k in range(i, len(s)):
        if s[k] in "([{": d += 1
        elif s[k] in ")]}":
            d -= 1
            if not d: return k
    raise ValueError


def split(s, a, b):
    """The top-level comma parts of s[a:b] as (start, end)."""
    d = 0; at = a; out = []
    for k in range(a, b):
        if s[k] in "([{<" and not (s[k] == "<" and not re.match(r"\w", s[k-1])): d += 1 if s[k] != "<" else 0
        elif s[k] in ")]}": d -= 1
        elif s[k] == "," and not d: out.append((at, k)); at = k + 1
    if s[at:b].strip(): out.append((at, b))
    return out


def receiver(s, dot):
    i = dot
    while True:
        while i and s[i-1].isspace(): i -= 1
        if i and s[i-1] in "!?": i -= 1; continue
        if i and s[i-1] in ")]":
            d = 0; k = i - 1
            while True:
                if s[k] in ")]}": d += 1
                elif s[k] in "([{":
                    d -= 1
                    if not d: break
                k -= 1
            i = k
            if not re.match(r"[\w\])!?]", s[i-1]): return i
            continue
        j = i
        while j and re.match(r"[\w$]", s[j-1]): j -= 1
        i = j
        if s[i-2:i] == "::": i -= 2; continue
        if i and s[i-1] == "." and s[i-2] != ".": i -= 1; continue
        return i


class File:
    def __init__(self, path):
        self.path = path; self.src = open(path, encoding="utf-8").read(); self.s = blank(self.src)
        self.lines = [0]
        for m in re.finditer("\n", self.src): self.lines.append(m.end())
        self.edits = {}; self.fns = []
        for m in re.finditer(r"(?m)^(?:pub )?fn (\w+)(?:<[^>\n]*>)?\(", self.s):
            o = m.end() - 1; c = match(self.s, o); b = self.s.index("{", c); e = match(self.s, b)
            self.fns.append(Fn(self, m[1], m.start(1), o, c, b, e))
    def off(self, line, col): return self.lines[line-1] + col - 1
    def fn_at(self, off):
        for f in self.fns:
            if f.start <= off <= f.end: return f
    def edit(self, a, b, t):
        if (a, b) in self.edits and self.edits[(a, b)] != t:
            if a == b: t = self.edits[(a, b)] + t if t not in self.edits[(a, b)] else self.edits[(a, b)]
            else: raise ValueError((self.path, a, b, t, self.edits[(a, b)]))
        self.edits[(a, b)] = t


class Fn:
    def __init__(self, f, name, start, o, c, b, e):
        self.f, self.name, self.start, self.o, self.c, self.b, self.end = f, name, start, o, c, b, e
        self.params = []
        for a, z in split(f.s, o + 1, c):
            m = re.match(r"\s*(\w+)\s*:\s*(.*?)\s*$", f.s[a:z], re.S)
            self.params.append((m[1], m[2], a, z) if m else ("?", "", a, z))
    def line(self): return self.f.src.count("\n", 0, self.start) + 1


files = {}
def file(p):
    p = os.path.relpath(p, ROOT) if p.startswith("/") else p
    if p not in files: files[p] = File(p)
    return files[p]


def place(t):
    p, l, c = t.rsplit(":", 2)
    return p, int(l), int(c)


by_hand = []
def hand(f, off, why): by_hand.append((f.path, f.src.count("\n", 0, off) + 1, why, f.src[f.src.rfind("\n", 0, off)+1:].split("\n", 1)[0].strip()[:110]))


HELP = re.compile(r"^(&?)((?:\w+::)*)(def|def_of)\((.*)\)$", re.S)
ROAD = re.compile(r"^(&?)(.*?\bdata)\.definitions(\[.*)$", re.S)
def road(e):
    """The body's road beside the definition's road `e`, or None."""
    m = ROAD.match(e)
    if m and re.fullmatch(r"!|\?|\s*\?\?.*|", m[3][match(m[3], 0) + 1:], re.S): return f"{m[1]}{m[2]}.bodies{m[3]}"
    m = HELP.match(e)
    if m: return f"{m[1]}{m[2]}{'body' if m[3] == 'def' else 'body_of'}({m[4]})"


class Var:
    def __init__(self, fn, name):
        self.fn, self.name = fn, name; self.ir = []; self.passed = []; self.other = False
        self.param = next((i for i, p in enumerate(fn.params) if p[0] == name), None)
        s = fn.f.s; self.binds = []; self.loops = []; self.bad = None
        n = re.escape(name)
        if self.param is None:
            for m in re.finditer(rf"(?<![\w.$]){n}\s*(?::[^=;\n]*)?=(?!=)\s*", s[fn.b:fn.end]):
                a = fn.b + m.end(); z = a; d = 0
                while not (d == 0 and s[z] in ";}"):
                    if s[z] in "([{": d += 1
                    elif s[z] in ")]}": d -= 1
                    z += 1
                self.binds.append((fn.b + m.start(), a, z))
            for m in re.finditer(rf"\bfor\s+({n})\s+in\s+", s[fn.b:fn.end]):
                a = fn.b + m.end(); z = a; d = 0
                while not (d == 0 and s[z] == "{"):
                    if s[z] in "([": d += 1
                    elif s[z] in ")]": d -= 1
                    z += 1
                self.loops.append((fn.b + m.start(1), a, z))
        self.kind = None


vars_ = {}
def var(fn, name):
    k = (fn.f.path, fn.start, name)
    if k not in vars_: vars_[k] = Var(fn, name)
    return vars_[k]


def main():
    write = "--write" in sys.argv; log = [a for a in sys.argv[1:] if not a.startswith("--")]
    fld, calls = set(), {}
    for l in (l for p in log for l in open(p, encoding="utf-8", errors="replace")):
        w = l.rstrip("\n").split("\t")
        if len(w) < 2 or any(OWN in x for x in w[1:3]): continue     # the structure commit turned that file
        if w[0] == "@FLD": fld.add(place(w[1]))
        elif w[0] == "@CALL": calls[(w[1], w[2], w[3], w[5])] = w
    def there(p, l, c):
        f = file(p); o = f.off(l, c) if l <= len(f.lines) else len(f.src)
        return f.src[o-1:o] == "." and re.match(r"\w", f.src[o:o+1])
    moved = [f"{p}:{l}" for p, l, c in sorted(fld) if not there(p, l, c)]
    if len(moved) > len(fld) // 200:      # a few places inside a text are named one off; those are said below
        print(f"{len(moved)} sites are not where the list says ({", ".join(moved[:3])}): list them again on this tree"); sys.exit(1)
    seen = {}                       # every offset that is a known use of a Var
    direct = []
    for p, l, c in sorted(fld):
        f = file(p); o = f.off(l, c); m = re.compile(r"\w+").match(f.s, o)
        if not m: hand(f, o, "no name at the place"); continue
        fn = f.fn_at(o)
        if not fn: continue         # the structure's own file
        a = receiver(f.s, o - 1); e = f.s[a:o-1].strip(); nm = re.fullmatch(r"(\w+)[!?]?", e)
        if nm and not nm[1].isdigit():
            v = var(fn, nm[1]); seen[(f.path, a)] = v
            if m[0] in IR: v.ir.append((a, a + len(nm[1])))
            else: v.other = True
        elif m[0] in IR: direct.append((f, fn, a, o - 1, e))
    args = []                       # (callee, index, file, fn, start, end, text)
    for w in calls.values():
        p, l, _ = place(w[5]); g = file(p); callee = next((x for x in g.fns if x.line() == l and w[6].endswith(x.name)), None)
        if not callee: continue
        i = int(w[3]); p, l, c = place(w[1]); f = file(p)
        if not w[2]:
            args.append((callee, i, f, None, f.off(l, c), 0, "")); continue
        p, l, c = place(w[2]); a = f.off(l, c); fn = f.fn_at(a)
        z = a; d = 0
        while not (d == 0 and f.s[z] in ",)"):
            if f.s[z] in "([{": d += 1
            elif f.s[z] in ")]}": d -= 1
            z += 1
        # the position given may lie behind the argument's start
        k = a; d = 0
        while not (d == 0 and f.s[k-1] in ",("):
            k -= 1
            if f.s[k] in ")]}": d += 1
            elif f.s[k] in "([{": d -= 1
        while f.s[k].isspace(): k += 1
        args.append((callee, i, f, fn, k, z, f.s[k:z].strip()))
    byname = {}
    for t in args:
        callee, i, f, fn, a, z, e = t
        if fn is None: continue
        nm = re.fullmatch(r"(&?)(?:\w+: )?(\w+)!?", e)
        if nm: 
            v = var(fn, nm[2]); o = a + nm.start(2); seen[(f.path, o)] = v; v.passed.append((callee, i, o))
    # any other mention of the name is a use of the definition
    for v in vars_.values():
        f = v.fn.f; bound = {b[0] for b in v.binds} | {l[0] for l in v.loops}
        for m in re.finditer(rf"(?<![\w.$]){re.escape(v.name)}\b(?!\s*:[^:])(?!\s*#)", f.s[v.fn.b:v.fn.end]):
            o = v.fn.b + m.start()
            if o not in bound and (f.path, o) not in seen: v.other = True
    # what each parameter is asked for: its definition, its body, or both
    pv = {}
    for v in vars_.values():
        if v.param is not None: pv[(v.fn.f.path, v.fn.start, v.param)] = v
    asks = lambda c, i: pv.get((c.f.path, c.start, i))
    for v in vars_.values(): v.body = bool(v.ir); v.defn = v.other
    moved = True
    while moved:
        moved = False
        for v in vars_.values():
            for c, i, _ in v.passed:
                t = asks(c, i); b, d = (t.body, t.defn) if t else (False, True)
                if not b and not d: d = True
                if b and not v.body or d and not v.defn: v.body |= b; v.defn |= d; moved = True
    for v in vars_.values():
        v.new = v.name if not v.defn else v.name + "_body"
        # bound without `!`, the definition may be absent and so may its body
        v.sure = "!" if v.defn and any((road(v.fn.f.src[a:z].strip()) or "!").endswith("]") for _, a, z in v.binds) else ""
    n = collections.Counter()
    for v in vars_.values():
        if not v.body: continue
        f, fn = v.fn.f, v.fn; n["only body" if not v.defn else "both"] += 1
        if v.param is not None:
            _, tp, a, z = fn.params[v.param]
            nt = re.sub(r"\bDefinition\b", "Body", tp)
            if nt == tp: hand(f, a, f"parameter `{v.name}` is not written as a Definition"); continue
            if v.defn: f.edit(z, z, f", {v.new}: {nt}")
            else: k = f.s.rindex("Definition", a, z); f.edit(k, k + 10, "Body")
        for start, a, z in v.binds:
            e = f.src[a:z].strip(); r = road(e)
            if not r: hand(f, start, f"`{v.name}` is bound to something else"); continue
            if not v.defn: f.edit(a, a + len(e), r)
            else: f.edit(z + 1, z + 1, f" {v.new} = {r};")
        for start, a, z in v.loops:
            e = f.src[a:z].strip()
            if ".definitions" not in e or e.startswith("0.."): continue
            lst = f.s[:start].rstrip(); lst = lst[:-3].rstrip() if lst.endswith("for") else ""
            m = re.match(r"(.*?\bdata)\.definitions if\b", e)
            if m and lst.endswith("["):          # a list made from the definitions: its body by the same number
                if not v.defn: f.edit(a, a + len(m[1]) + 12, f"{m[1]}.bodies"); continue
                end = match(f.s, len(lst) - 1)
                for x, y in list(v.ir):
                    if start < x < end: f.edit(x, y, f"{m[1]}.bodies[{v.name}#index]!"); v.ir.remove((x, y))
                continue
            m = re.fullmatch(r"(.*\bdata)\.definitions(\[(\w+)\.\.\3 \+ 1\])?", e)
            if not m: hand(f, start, f"`{v.name}` goes over something else"); continue
            if not v.defn: f.edit(a, a + len(e), f"{m[1]}.bodies{m[2] or ''}")
            elif m[2]: f.edit(z + 1, z + 1, f" {v.new} = &{m[1]}.bodies[{m[3]}]!;")
            else: f.edit(z + 1, z + 1, f" {v.new} = &{m[1]}.bodies[{v.name}#index]!;")
        if v.param is None and not v.binds and not v.loops: hand(f, fn.start, f"`{v.name}` has no binding that is seen")
        if v.defn:
            for a, z in v.ir: f.edit(a, z + (v.sure != "" and f.s[z] in "!?"), v.new + v.sure)
    for f, fn, a, z, e in direct:
        r = road(f.src[a:z])
        if r: f.edit(a, z, r); n["direct"] += 1
        else: hand(f, a, "a road that is not known")
    for callee, i, f, fn, a, z, e in args:
        t = asks(callee, i)
        if not t or not t.body: continue
        if fn is None: hand(f, a, f"`{callee.name}` is called as a method or by an operator"); continue
        nm = re.fullmatch(r"(&?)(\w+)!?", e); src = f.src[a:z].rstrip()
        b = nm[1] + var(fn, nm[2]).new + ("!" if e.endswith("!") else var(fn, nm[2]).sure) if nm else road(src)
        if b is None: hand(f, a, f"the argument of `{callee.name}` has no road"); continue
        n["argument"] += 1
        if t.defn: f.edit(a + len(src), a + len(src), f", {b}")
        elif b != src: f.edit(a, a + len(src), b)
    for f in files.values():
        if not f.edits: continue
        n["file"] += 1; s = f.src; last = len(s) + 1
        for (a, z), t in sorted(f.edits.items(), reverse=True):
            if z > last: hand(f, a, "two edits over each other"); continue
            s = s[:a] + t + s[z:]; last = a
        if write: open(f.path, "w", encoding="utf-8").write(s)
    print(dict(n)); by_hand.sort()
    for h in sorted(set(by_hand)): print("by hand: {}:{} {} | {}".format(*h))


def tidy(paths):
    """Each added `X_body = …;` on a line of its own, and gone where nothing below it in its block reads it."""
    for p in paths:
        s = o = open(p, encoding="utf-8").read()
        s = re.sub(r"(?m)^([ ]*)(for .*\{) (\w+_body = [^{}\n]*;)$", r"\1\2\n\1  \3", s)
        s = re.sub(r"(?m)^([ ]*)(\w+(?:: [\w:?]+)? = [^{}\n]*;) (\w+_body = [^{}\n]*;)$", r"\1\2\n\1\3", s)
        b = blank(s); cuts = []
        for m in re.finditer(r"(?<![\w.])(\w+_body) = (&?[\w.]*bodies\[[^;]*|&?(?:\w+::)*body(?:_of)?\([^;]*);", b):
            d = 0; z = m.end()
            while z < len(b):
                d += b[z] in "{([" ; d -= b[z] in "})]"
                if d < 0: break
                z += 1
            if not re.search(r"(?<![\w.])" + m[1] + r"\b(?! = )", b[m.end():z]):
                a, e = m.span(); ls = s.rfind("\n", 0, a) + 1
                if not s[ls:a].strip() and s[e] == "\n": a = ls; e += 1
                elif s[a-1] == " ": a -= 1
                cuts.append((a, e))
        for a, e in reversed(cuts): s = s[:a] + s[e:]
        if s != o: open(p, "w", encoding="utf-8").write(s)


def lacking_calls(write):
    """A call of a function that takes a definition and its body beside it, with the body left out, gets it."""
    ls = subprocess.run(["git", "ls-files", "selfhost", "lib", "tools"], capture_output=True, text=True, encoding="utf-8").stdout
    for p in ls.split():
        if not p.endswith(".loft"): continue
        try: file(p)
        except (ValueError, IndexError): print(f"not read: {p}")
    sig = {}
    for p, f in files.items():
        for g in f.fns:
            k = [i for i, q in enumerate(g.params) if i and re.search(r"\bBody\b", q[1]) and "Definition" in g.params[i-1][1]]
            if k: sig[(p, g.name)] = (k[0], len(g.params), sum("=" in q[1] for q in g.params))
    n = 0
    for p, f in files.items():
        t = f.src; ed = []
        for m in re.finditer(r"(?<![\w:.])(?<!fn )(?:(\w+)::)?(\w+)\(", f.s):
            at = next((k for k in sig if k[1] == m[2] and (os.path.basename(k[0])[:-5] == m[1] if m[1] else k[0] == p)), None)
            if not at: continue
            k, c, df = sig[at]; a = split(f.s, m.end(), match(f.s, m.end() - 1))
            if not k <= len(a) < c - df or k < len(a) and re.search(r"_body\b|\bbod(y|ies)\b", t[a[k][0]:a[k][1]]): continue
            w = t[a[k-1][0]:a[k-1][1]].strip(); q = re.fullmatch(r"(&?)(\w+)(!?)", w)
            b = f"{q[1]}{q[2]}_body{q[3]}" if q else road(w)
            if not b: hand(f, a[k-1][0], f"the argument of `{m[2]}` has no road"); continue
            ed.append((a[k-1][1], ", " + b)); n += 1
        for o, x in sorted(ed, reverse=True): t = t[:o] + x + t[o:]
        if ed and write: open(p, "w", encoding="utf-8").write(t)
    print("calls", n)
    for h in sorted(set(by_hand)): print("by hand: {}:{} {} | {}".format(*h))


if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"): print(__doc__); sys.exit(0)
if "--calls" in sys.argv: lacking_calls("--write" in sys.argv)
else:
    main()
    if "--write" in sys.argv: tidy([p for p, f in files.items() if f.edits])
