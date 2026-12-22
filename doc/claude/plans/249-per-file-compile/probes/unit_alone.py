#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Is a library's unit, built alone, the unit the whole build cuts for it?  (@PLN249 B10a)

    unit_alone.py LOFT PROGRAM WORK [--lib DIR]... [--only LABEL]... [--show N] [-j N]
                  [--differing] [--lone]

Builds PROGRAM whole as a per-file build (`LOFT_C_UNITS=1 LOFT_WRITE_HEADERS`), which writes
every file's header and the split C.  Then, for each library the headers name, a root that
only uses it (`use <label>;` and an empty `main`) is built with that library's header held
back, so the library is parsed and everything it uses is placed.  Files that use each other
are built together, as the per-file build's driver builds them (`run_job`: one job, a root
that uses every member, every member's header held back), and each member's unit is held
against its cut.  `--lone` builds each member of such a group by itself instead, as the driver
builds a group's one edited member (`LOFT_LONE_MEMBER=1`, @PLN249 B18): only its header held
back, its partners placed; a member the headers' `@calls` put in a cycle of calls with another
file is reported as built with its group, not built.  Prints, per library, the
length of its unit in both builds and how many lines differ; `--show N` prints the first N.
A file refused when built alone is reported and counted as a difference.  Exit 1 when any
unit differs.

What a run keeps in WORK is reused by the next: the whole build while the binary, the program
and every library source are the same, and a file's alone build while the binary, the headers
it reads and its source are (`state.json` holds each file's key and result).  `--differing`
builds again only the files the last run found differing or refused and reports the others'
last results, marked `(kept)`: after a fix, the files it may have cured.  `-j N` builds N files
at once (default 4).
"""
import concurrent.futures
import difflib
import hashlib
import json
import os
import shutil
import subprocess
import tomllib
import sys

MARK = "/*@LOFT_UNIT "


def units(path):
    out = {}
    with open(path, encoding="utf-8") as f:
        for part in f.read().split(MARK):
            if part:
                head, _, body = part.partition("*/\n")
                out[head.strip()] = body.splitlines()
    return out


def call_cycle_headers(hdr):
    """The headers whose file has a function in a cycle of calls with another file's, by the
    `@calls <i> <own> <callee>...` lines (`per_file_build::in_call_cycles`)."""
    own_file, calls = {}, {}
    for name in os.listdir(hdr):
        if name.endswith(".hdr.keys"):
            with open(os.path.join(hdr, name), encoding="utf-8") as f:
                for line in f:
                    if line.startswith("@calls "):
                        words = line.split()
                        own_file[words[2]] = name[: -len(".keys")]
                        calls[words[2]] = words[3:]
    index, low, on, stack, out, counter = {}, {}, set(), [], set(), [0]
    for root in calls:
        if root in index:
            continue
        work = [(root, iter(calls[root]))]
        index[root] = low[root] = counter[0]
        counter[0] += 1
        stack.append(root)
        on.add(root)
        while work:
            v, it = work[-1]
            for w in it:
                if w not in calls:
                    continue
                if w not in index:
                    index[w] = low[w] = counter[0]
                    counter[0] += 1
                    stack.append(w)
                    on.add(w)
                    work.append((w, iter(calls[w])))
                    break
                if w in on:
                    low[v] = min(low[v], index[w])
            else:
                work.pop()
                if work:
                    low[work[-1][0]] = min(low[work[-1][0]], low[v])
                if low[v] == index[v]:
                    comp = []
                    while True:
                        w = stack.pop()
                        on.discard(w)
                        comp.append(w)
                        if w == v:
                            break
                    files = {own_file[k] for k in comp}
                    if len(files) > 1:
                        out |= files
    return out


def emit(loft, libs, program, out, env, cwd):
    cmd = [loft]
    for d in libs:
        cmd += ["--lib", d]
    cmd += ["--native-emit", out, program]
    e = {**os.environ, "LOFT_NO_CACHE": "1", "LOFT_C_UNITS": "1", **env}
    r = subprocess.run(cmd, cwd=cwd, env=e, capture_output=True, text=True)
    # Kept beside the C: what a `LOFT_LOG` asked for (an IR dump of one function) is read there.
    with open(out + ".err", "w", encoding="utf-8") as f:
        f.write(r.stderr)
    if r.returncode != 0:
        raise Refused(f"{' '.join(cmd)} failed:\n{r.stderr[-3000:]}")
    return r.stderr


class Refused(Exception):
    """A build that did not compile."""


def labels(hdr):
    """Each used file's label, from the `@use <label>\\t<file>` lines of every header."""
    out = {}
    for name in os.listdir(hdr):
        if name.endswith(".hdr.keys"):
            with open(os.path.join(hdr, name), encoding="utf-8") as f:
                for line in f:
                    if line.startswith("@use "):
                        label, _, file = line[5:].rstrip("\n").partition("\t")
                        out[os.path.abspath(file)] = (label, header_name(file, label))
    return out


def header_name(file, label):
    """`headers::header_path`: the header of `file` is named by its package key — the
    package's name and the file's path inside the entry's directory — else by its label."""
    d = os.path.dirname(os.path.abspath(file))
    for _ in range(8):
        manifest = os.path.join(d, "loft.toml")
        if os.path.isfile(manifest):
            with open(manifest, "rb") as f:
                m = tomllib.load(f)
            pkg = m.get("package", m)
            name = pkg.get("name")
            if not name:
                break
            entry = pkg.get("entry", f"src/{name}.loft")
            base = os.path.join(d, os.path.dirname(entry))
            rel = os.path.relpath(os.path.abspath(file), base)
            if rel.startswith(".."):
                break
            tail = os.path.splitext(rel)[0].replace(os.sep, "::")
            key = name if tail == name else f"{name}::{tail}"
            return key.replace("::", ".") + ".hdr"
        d = os.path.dirname(d)
    return label.replace("::", ".") + ".hdr"


def digest(*parts):
    h = hashlib.sha256()
    for p in parts:
        h.update(p if isinstance(p, bytes) else str(p).encode())
        h.update(b"\0")
    return h.hexdigest()


def file_bytes(path):
    with open(path, "rb") as f:
        return f.read()


def sources_key(loft_sum, program, libs):
    """The whole build's key: the binary, the program and every `.loft` file of a library
    directory, by content."""
    parts = [loft_sum, file_bytes(program)]
    for d in libs:
        for top, dirs, files in os.walk(d):
            dirs.sort()
            for n in sorted(files):
                if n.endswith(".loft"):
                    p = os.path.join(top, n)
                    parts += [p, file_bytes(p)]
    return digest(*parts)


def build_alone(loft, libs, program, work, hdr, members, lone=False):
    """One library, or files that use each other, built alone: its own held header directory
    and root, so builds run at once.  `members` is a list of (file, label, header); `lone`, one
    member of a group built by itself (`LOFT_LONE_MEMBER`)."""
    tag = members[0][1].replace("::", ".")
    held = os.path.join(work, f"held-{tag}")
    shutil.rmtree(held, ignore_errors=True)
    shutil.copytree(hdr, held)
    for _, _, header in members:
        for suffix in ("", ".keys", ".dschema"):
            p = os.path.join(held, header + suffix)
            if os.path.exists(p):
                os.remove(p)
    # Beside the program: a file is named from the program's directory in what a build
    # writes (`source_name`), and the driver builds a file's unit for that program.
    root = os.path.join(os.path.dirname(program), f".unit-alone-{os.getpid()}-{tag}.loft")
    binds = []
    with open(root, "w", encoding="utf-8") as f:
        # A program names a file of a library directory by its name alone; the label is the
        # package's (`selfhost::report`).  A lone member is named as the driver's job names
        # it (`run_job`): `per_file_unit_<n>` bound to the file by `LOFT_UNIT_USE`, which is
        # what tells the job which file it builds and which it places.
        for j, (file, label, _) in enumerate(members):
            if lone:
                f.write(f"use per_file_unit_{j};\n")
                binds.append(f"per_file_unit_{j}={label}={os.path.abspath(file)}")
            else:
                f.write(f"use {label.split('::')[-1]};\n")
        f.write("\nfn main() {\n}\n")
    alone = os.path.join(work, f"alone-{tag}.c")
    try:
        env = {"LOFT_HEADERS": held}
        if lone:
            env["LOFT_LONE_MEMBER"] = "1"
            env["LOFT_UNIT_USE"] = ";".join(binds)
        emit(loft, libs, root, alone, env, work)
        return alone, None
    except Refused as e:
        # A file its own header's users compile but that is refused alone: a header misses
        # what its build needs.
        return alone, next((l for l in str(e).splitlines() if l.startswith("error")), "?")
    finally:
        os.remove(root)
        shutil.rmtree(held, ignore_errors=True)


def held_key(loft_sum, hdr, members):
    """A group's alone key: the binary, every header but its members', and their sources."""
    parts = [loft_sum]
    for file, _, _ in members:
        parts += [file, file_bytes(file)]
    own = tuple(header for _, _, header in members)
    for n in sorted(os.listdir(hdr)):
        if not n.startswith(own):
            parts += [n, file_bytes(os.path.join(hdr, n))]
    return digest(*parts)


def use_groups(hdr, lab):
    """The files in groups of files that use each other (`ordered_groups`), from the `@use`
    lines of each file's header; a file that is in no cycle is a group of one."""
    uses = {}
    for file, (_, header) in lab.items():
        out = set()
        keys = os.path.join(hdr, header + ".keys")
        if os.path.isfile(keys):
            with open(keys, encoding="utf-8") as f:
                for line in f:
                    if line.startswith("@use "):
                        used = os.path.abspath(line[5:].rstrip("\n").partition("\t")[2])
                        if used in lab and used != file:
                            out.add(used)
        uses[file] = out

    def reach(start):
        seen, todo = {start}, [start]
        while todo:
            for g in uses[todo.pop()]:
                if g not in seen:
                    seen.add(g)
                    todo.append(g)
        return seen

    reached = {f: reach(f) for f in lab}
    groups, placed = [], set()
    for f in sorted(lab):
        if f not in placed:
            group = sorted(g for g in reached[f] if f in reached[g])
            placed.update(group)
            groups.append(group)
    return groups


def main():
    args = sys.argv[1:]
    if args[:1] in (["-h"], ["--help"]):
        print(__doc__.strip())
        return 0
    if len(args) < 3:
        print(__doc__.strip())
        return 2
    loft, program, work = (os.path.abspath(a) for a in args[:3])
    libs, only, show, jobs, differing, lone = [], [], 0, 4, False, False
    rest = args[3:]
    while rest:
        flag = rest.pop(0)
        if flag == "--lib":
            libs.append(os.path.abspath(rest.pop(0)))
        elif flag == "--only":
            only.append(rest.pop(0))
        elif flag == "--show":
            show = int(rest.pop(0))
        elif flag == "-j":
            jobs = int(rest.pop(0))
        elif flag == "--differing":
            differing = True
        elif flag == "--lone":
            lone = True
        elif flag == "--reuse":
            pass  # what a run keeps is always reused while its key holds
    hdr = os.path.join(work, "hdr")
    whole = os.path.join(work, "whole.c")
    state_path = os.path.join(work, "state.json")
    state = {}
    if os.path.isfile(state_path):
        with open(state_path, encoding="utf-8") as f:
            state = json.load(f)
    loft_sum = digest(file_bytes(loft))
    whole_key = sources_key(loft_sum, program, libs)
    if state.get("whole") != whole_key or not (os.path.isfile(whole) and os.path.isdir(hdr)):
        last = state.get("files", {})
        shutil.rmtree(work, ignore_errors=True)
        os.makedirs(hdr)
        try:
            emit(loft, libs, program, whole, {"LOFT_WRITE_HEADERS": hdr}, work)
        except Refused as e:
            sys.exit(str(e))
        state = {"whole": whole_key, "files": last}
        print("whole build: made", flush=True)
    else:
        print("whole build: kept", flush=True)
    files = state.setdefault("files", {})
    cut = units(whole)

    def save():
        with open(state_path, "w", encoding="utf-8") as f:
            json.dump(state, f, indent=1, sort_keys=True)

    def report(label, r, kept):
        mark = " (kept)" if kept else ""
        if r.get("refused") is not None:
            print(f"{label}: refused alone: {r['refused']}{mark}", flush=True)
        else:
            print(f"{label}: cut {r['cut']} lines, alone {r['alone']}, {r['differ']} differ{mark}",
                  flush=True)
            for line in r.get("first", [])[:show]:
                print(f"    {line[:200]}", flush=True)

    lab = labels(hdr)
    # A file only the program uses is named in no header's `@use` lines: every unit of the
    # whole build that has a header is a library file to build alone.
    for name in cut:
        file = name[5:] if name.startswith("file ") else ""
        if file.endswith(".loft") and file not in lab and os.path.abspath(file) != program:
            label = os.path.splitext(os.path.basename(file))[0]
            header = header_name(file, label)
            if os.path.isfile(os.path.join(hdr, header)):
                lab[os.path.abspath(file)] = (label, header)
    todo = []
    groups = [[(f, lab[f][0], lab[f][1]) for f in group] for group in use_groups(hdr, lab)]
    if lone:
        # Each member of a group of more than one by itself, under its own state entry.
        cycles = call_cycle_headers(hdr)
        singles = []
        for members in groups:
            if len(members) < 2:
                continue
            for file, label, header in members:
                if only and label not in only:
                    continue
                if header in cycles:
                    print(f"{label}: in a cycle of calls with another file: built with its group",
                          flush=True)
                    continue
                singles.append([(file, "lone " + label, header)])
        groups = singles
    for members in groups:
        if only and not any(label.removeprefix("lone ") in only for _, label, _ in members):
            continue
        last = [files.get(label) for _, label, _ in members]
        if differing and all(
            r and not (r.get("refused") is not None or r.get("differ")) for r in last
        ):
            for (_, label, _), r in zip(members, last):
                report(label, r, True)
            continue
        key = held_key(loft_sum, hdr, members) + ("lone" if lone else "")
        if all(r and r.get("key") == key for r in last):
            for (_, label, _), r in zip(members, last):
                report(label, r, True)
            continue
        todo.append((members, key))

    def one(item):
        members, key = item
        named = [(f, label.removeprefix("lone "), h) for f, label, h in members]
        alone, refused = build_alone(loft, libs, program, work, hdr, named, lone)
        if refused is not None:
            return [(label, {"key": key, "refused": refused}) for _, label, _ in members]
        built = units(alone)
        out = []
        for file, label, _ in members:
            mine = built.get(f"file {file}", [])
            theirs = cut.get(f"file {file}", [])
            diff = [
                line
                for line in difflib.unified_diff(theirs, mine, lineterm="", n=0)
                if line[:1] in "+-" and line[:3] not in ("+++", "---")
            ]
            out.append((label, {"key": key, "cut": len(theirs), "alone": len(mine),
                                "differ": len(diff), "first": diff[:40]}))
        return out

    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, jobs)) as pool:
        # Saved as each finishes, so a run stopped early keeps what it measured.
        for done in concurrent.futures.as_completed([pool.submit(one, t) for t in todo]):
            for label, r in done.result():
                files[label] = r
                save()
                report(label, r, False)
    save()
    shown = [
        files[k]
        for f, (l, h) in lab.items()
        for k in [("lone " + l) if lone else l]
        if k in files and (not only or l in only)
    ]
    differ = sum(1 for r in shown if r.get("refused") is not None or r.get("differ"))
    print(f"{len(shown) - differ} of {len(shown)} files equal their cut", flush=True)
    return 1 if differ else 0


if __name__ == "__main__":
    sys.exit(main())
