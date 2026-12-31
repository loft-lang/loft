#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Rewrite every read of a definition's `code` or `variables` to its `Body` (@PLN253).

usage: move_bodies.py [--rounds N] [-- cargo check arguments]

Run in a checkout whose `Definition` has the two fields no more (src/data/body.rs).  `cargo check` names each
place; the road to the definition there gives the road to the body: `data.def(d)` is `data.body(d)`,
`data.definitions[i]` is `data.bodies[i]`, and beside a `let def = <one of those>` comes a `let def_body`.
It ends when no place is left that it can rewrite, and prints the errors that remain.
It may be run again: a tree that is turned already is left as it is.  A branch that is behind follows the steps in the head of
move_bodies_loft.py, which turns the loft half.
"""
import json, re, subprocess, sys

PAIR = {")": "(", "]": "[", "}": "{"}


def blank(s):
    """`s` with comments, strings and characters blanked, every offset kept."""
    pat = re.compile(r'//[^\n]*|/\*.*?\*/|r#"(?:.*?)"#|b?"(?:\\.|[^"\\])*"|b?\'(?:\\.[^\']*|[^\'\\])\'', re.S)
    return pat.sub(lambda m: re.sub(r"[^\n]", " ", m[0]), s)


def receiver(s, dot):
    """Where the expression that ends before the `.` at `dot` starts."""
    i = dot
    while True:
        while i and s[i - 1].isspace():
            i -= 1
        if i and s[i - 1] in ")]":
            depth, close = 0, i - 1
            while True:
                if s[close] in ")]}":
                    depth += 1
                elif s[close] in "([{":
                    depth -= 1
                    if not depth:
                        break
                close -= 1
            i = close
            if not re.match(r"[\w\])?]", s[i - 1]):
                return i
            continue
        if i and s[i - 1] == "?":
            i -= 1
            continue
        j = i
        while j and re.match(r"\w", s[j - 1]):
            j -= 1
        i = j
        k = i
        while k and s[k - 1].isspace():
            k -= 1
        if k and s[k - 1] == "." and s[k - 2] != ".":
            i = k - 1
            continue
        if s[max(0, k - 2) : k] == "::":
            i = k - 2
            continue
        return i


def last_open(e):
    depth = 0
    for i in range(len(e) - 1, -1, -1):
        if e[i] in ")]}":
            depth += 1
        elif e[i] in "([{":
            depth -= 1
            if not depth:
                return i
    return -1


def road(e):
    """The body's road for the definition's road `e`, or None."""
    e = e.strip()
    if e.endswith(".clone()"):
        r = road(e[: -len(".clone()")])
        return r and r + ".clone()"
    if not e or e[-1] not in ")]":
        return None
    i = last_open(e)
    head, arg = e[:i], e[i + 1 : -1]
    if head.endswith("def") and re.search(r"\.\s*def$", head) and e[-1] == ")":
        return head[:-3] + "body(" + arg + ")"
    if re.search(r"\.\s*def_mut$", head):
        return re.sub(r"\.\s*def_mut$", "", head) + ".bodies[" + (arg if re.fullmatch(r"\w+", arg) else "(" + arg + ")") + " as usize]"
    if re.search(r"\.\s*definitions$", head) and e[-1] == "]":
        return head[: -len("definitions")] + "bodies[" + arg + "]"
    return None


def local(s, b, name, at):
    """The `let` that gave local `name` its definition: (the end of it, its body's road, `mut`)."""
    for m in reversed(list(re.finditer(r"\b" + name + r"\b", b[:at]))):
        between = b[m.end() : at]
        depth = low = 0
        for c in between:
            depth += (c == "{") - (c == "}")
            low = min(low, depth)
        if low < 0:
            continue
        before = b[: m.start()]
        if re.search(r"\blet\s+$", before):
            m2 = re.match(r"\s*(?::[^=;]*)?=\s*", b[m.end() :])
            if not m2:
                return None
            start = m.end() + m2.end()
            i, depth = start, 0
            while depth or b[i] != ";":
                depth += (b[i] in "([{") - (b[i] in ")]}")
                i += 1
            e = s[start:i]
            pre = re.match(r"&(mut )?", e)
            r = road(e[pre.end() :] if pre else e)
            if not r:
                return None
            if ".def_mut(" in e:
                r = "&mut " + r
            return i + 1, (pre[0] if pre else "") + r
        if re.search(r"(\blet\s+mut\s+|\bfor\s+|[(|,]\s*)$", before) and re.match(r"\s*(:|\||\)\s*=|\bin\b|,)", b[m.end() :]):
            return None
    return None


def parameter(s, b, name, at, edits):
    """Give the function around `at` the body beside its parameter `name`, a definition."""
    for m in reversed(list(re.finditer(r"\bfn (\w+)", b[:at]))):
        o = b.index("(", m.end())
        i, depth = o, 0
        while True:
            depth += (b[i] in "([{") - (b[i] in ")]}")
            if not depth:
                break
            i += 1
        brace = b.find("{", i)
        inner = b[brace + 1 : at]
        depth = low = 0
        for c in inner:
            depth += (c == "{") - (c == "}")
            low = min(low, depth)
        if at < brace or low < 0:
            continue
        if re.search(r"\b" + name + r"_body:", b[o:i]):
            return name + "_body"
        k = re.search(r"\b" + name + r":\s*&(\'\w+ )?(mut )?((?:\w+::)*)Definition\b", b[o:i])
        if not k:
            return None
        end, depth = brace, 0
        while True:
            depth += (b[end] == "{") - (b[end] == "}")
            if not depth:
                break
            end += 1
        uses = len(re.findall(r"\b" + name + r"\b", b[brace:end]))
        reads = len(re.findall(r"\b" + name + r"\s*\.\s*(?:code|variables)\b", b[brace:end]))
        tp = name + "_body: &" + (k[1] or "") + (k[2] or "") + (k[3] or "crate::data::") + "Body"
        if uses == reads:
            edits.add((o + k.start(), o + k.end(), tp))
        else:
            edits.add((o + k.end(), o + k.end(), ", " + tp))
        return name + "_body"
    return None


def split(args):
    out, depth, last = [], 0, 0
    for i, c in enumerate(args):
        depth += (c in "([{") - (c in ")]}")
        if c == "," and not depth:
            out.append(args[last:i])
            last = i + 1
    return out + [args[last:]]


def body_of(s, b, r0, r1, edits):
    e = s[r0:r1]
    r = road(e)
    if r:
        return r
    if re.fullmatch(r"\w+", e.strip()) and e.strip() != "self":
        name = e.strip()
        got = local(s, b, name, r0)
        if got:
            indent = re.search(r"[ \t]*$", s[: s.rindex("let", 0, b.rfind(name, 0, got[0]) if False else got[0])])
            line = s.rfind("\n", 0, s.rindex("let ", 0, got[0])) + 1
            pad = re.match(r"\s*", s[line:])[0]
            edits.add((got[0], got[0], "\n" + pad + "let " + name + "_body = " + got[1] + ";"))
            return name + "_body"
        return parameter(s, b, name, r0, edits)
    return None


def argument(s, b, a, z, edits):
    """The body's road for an argument that is a reference to a definition."""
    pre = re.match(r"&(mut )?", s[a:z])
    new = body_of(s, b, a + (pre.end() if pre else 0), z, edits)
    if new and not new.endswith("_body") and ".body(" not in new:
        new = (pre[0] if pre else "&") + new
    return new


def errors(extra):
    run = subprocess.run(["cargo", "check", "--message-format", "json"] + extra, capture_output=True, text=True)
    out, plain = set(), []
    for line in run.stdout.splitlines():
        if not line.startswith("{"):
            continue
        m = json.loads(line)
        if m.get("reason") != "compiler-message" or m["message"]["level"] != "error":
            continue
        code = (m["message"]["code"] or {}).get("code", "")
        told = " ".join(x["label"] or "" for x in m["message"]["spans"]) + " ".join(c["message"] + " ".join(x["label"] or "" for x in c["spans"]) for c in m["message"]["children"])
        lost = re.search(r"argument #(\d+) of type `&[\w:]*Body` is missing", told)
        for sp in m["message"]["spans"]:
            if sp["is_primary"]:
                out.add((sp["file_name"], sp["byte_start"], sp["byte_end"], code, m["message"]["message"] + " " + (sp["label"] or "") + (" LOST " + lost[1] if lost else "")))
        plain.append(m["message"]["rendered"])
    return out, plain, run


def drop_unused(extra):
    """Take out each `let def = …;` that nothing reads now that its body has a `let` of its own."""
    run = subprocess.run(["cargo", "check", "--message-format", "json"] + extra, capture_output=True, text=True)
    per, left = {}, set()
    for line in run.stdout.splitlines():
        m = json.loads(line) if line.startswith("{") else {}
        if m.get("reason") != "compiler-message" or (m["message"]["code"] or {}).get("code") != "unused_variables":
            continue
        for sp in m["message"]["spans"]:
            if sp["is_primary"]:
                per.setdefault(sp["file_name"], set()).add((sp["byte_start"], sp["byte_end"]))
    n = 0
    for f, at in per.items():
        s = open(f, "rb").read().decode("latin-1")
        for a, z in sorted(at, reverse=True):
            b = blank(s)
            head = re.search(r"\n[ \t]*let $", b[:a])
            end = b.find(";", z)
            e = re.match(r"\s*=\s*(&(?:mut )?)?", b[z:end])
            if head and e and road(s[z + e.end() : end]):
                s = s[: head.start()] + s[end + 1 :]
                n += 1
            else:
                left.add(f"{f}:{s.count(chr(10), 0, a) + 1} {s[a:z]}")
        open(f, "wb").write(s.encode("latin-1"))
    # The compiler accepts a whole definition stored as another's, and its body stays behind.
    whole = re.compile(r"(\.def\([^()]*\)|\bdefinitions\[[^\]]*\])\.clone\(\)|\bdefinitions\[[^\]]*\] = |\bdefinitions\s*\.\s*(push|pop|truncate|insert|remove)\(")
    files = subprocess.run(["git", "ls-files", "src", "tests"], capture_output=True, text=True).stdout.split()
    for f in (f for f in files if f.endswith(".rs")):
        for i, l in enumerate(open(f, encoding="utf-8"), 1):
            if whole.search(l):
                print(f"look: does the body come along?  {f}:{i} {l.strip()[:90]}")
    print(f"unused: {n} taken out", *sorted(left), sep="\n  ")


def main():
    args = sys.argv[1:]
    if args[:1] in (["-h"], ["--help"]):
        print(__doc__)
        return
    extra = args[args.index("--") + 1 :] if "--" in args else ["--lib"]
    rounds = int(args[1]) if args[:1] == ["--rounds"] else 10
    for n in range(rounds):
        found, plain, run = errors(extra)
        print(f"round {n}: {len(found)} errors", flush=True)
        if not found:
            print(run.stderr[-1500:] if run.returncode else "clean")
            drop_unused(extra)
            return
        per = {}
        for f, a, z, code, msg in found:
            s = open(f, "rb").read().decode("latin-1")
            b = blank(s)
            edits = per.setdefault(f, set())
            name = s[a:z]
            if code in ("E0609", "E0599", "E0616") and name in ("code", "variables") and "Definition" in msg:
                dot = b.rindex(".", 0, a)
                r0 = receiver(b, dot)
                new = body_of(s, b, r0, dot, edits)
                if new:
                    edits.add((r0, dot, new))
            elif code == "E0308" and re.search(r"expected `&(mut )?Body`, found `&(mut )?Definition`", msg):
                new = argument(s, b, a, z, edits)
                if new:
                    edits.add((a, z, new))
            elif code == "E0061" and " LOST " in msg:
                o = b.index("(", z)
                i, depth = o, 0
                while True:
                    depth += (b[i] in "([{") - (b[i] in ")]}")
                    if not depth:
                        break
                    i += 1
                args = split(b[o + 1 : i])
                k = int(msg.rsplit(" LOST ", 1)[1]) - 2
                if not 0 <= k < len(args) or not args[k].strip():
                    continue
                start = o + 1 + sum(len(x) + 1 for x in args[:k])
                e0 = start + len(args[k]) - len(args[k].lstrip())
                e1 = e0 + len(args[k].strip())
                new = argument(s, b, e0, e1, edits)
                if new:
                    edits.add((e1, e1, ", " + new))
            elif code == "E0061" and b[a - 1] == "." and re.fullmatch(r"\w+", name) and b[z] == "(":
                dot = b.rindex(".", 0, a)
                r0 = receiver(b, dot)
                new = body_of(s, b, r0, dot, edits)
                if new:
                    new = new if new.endswith("_body") or ".body(" in new else "&" + new
                    edits.add((z + 1, z + 1, new + ("" if b[z + 1 :].lstrip()[0] == ")" else ", ")))
        done = 0
        for f, edits in per.items():
            s = open(f, "rb").read().decode("latin-1")
            last = len(s) + 1
            for a, z, t in sorted(edits, key=lambda e: (e[0], e[1]), reverse=True):
                if z > last:
                    continue
                s = s[:a] + t + s[z:]
                last = a
                done += 1
            open(f, "wb").write(s.encode("latin-1"))
        print(f"  {done} edits", flush=True)
        if not done:
            print("\n".join(plain))
            sys.exit(1)


if __name__ == "__main__":
    main()
