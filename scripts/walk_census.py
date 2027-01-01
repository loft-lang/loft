#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The walk census: fail when this compiler leaves a loop on the walk table that an earlier one stepped plainly.

    scripts/walk_census.py              # against the loft of the commit of main this tree stands on
    scripts/walk_census.py --base REF   # ...of REF instead
    scripts/walk_census.py --base-loft LOFT  # ...a build at hand, which finds its standard library itself
    LOFT_BIN=<loft> scripts/walk_census.py   # judge another build than target/release/loft

Why
---
A walk over a vector steps plainly where the compiler proves nothing can move the vector under
it, and on the run-time walk table where it cannot (`(R-WalkPlain)`, `@C195`).  A change that
proves less sends walks back to the table: every answer stays right, so no test fails, and the
program only gets slower.  This census is what notices.  The rewrite census cannot: its benches
leave no walk on the table with or without such a change (@PLN241 open question 4).

How
---
The programs are held fixed and two compilers read them, each with its own standard library: a
walk that only this tree's leaves on the table fails, named by program, reason, file, function and
loop variable.  A loop somebody writes that no compiler proves is in both, and is no finding.

The programs are the self-hosted compiler's entry programs and loft's own tools as they are in this tree: every
`selfhost/` and `tools/` file with a `fn main`, outside `front/cells/` and a tool's own `tests/` (the input it is
tested on), except those too large for this check (`TOO_LARGE`).  They hold the walks real code leaves on the table.  Each is compiled by the C writer, without compiling the C (`--native-emit /dev/null`),
with every library in the program (`LOFT_NO_NATIVE_LIBS=1`) and no cache, under `LOFT_WALK_LOUD`,
which names each walk the compiler leaves on the table.  The standard library's walks are left out:
they are one per instance of a generic, counted by the suite.  A library's own C is not compiled
either, so the C of this tree need not fit the older compiler's headers; the programs are read from a
copy, which keeps the empty objects that leaves out of the tree.

A function the older compiler refuses, where the sources use a newer rule, is named as NOT COMPARED
with its reason, and the walks of the rest of that program are compared: a compiler names the walks of
every function it could read.  A program it names no walk of is not compared at all, and so is one that
neither finishes in time; where that is most of them the census fails, since it says nothing then.
One that this tree's compiler refuses fails, whatever the older one says: a file they share has changed,
and nothing else here may compile it.  A tool that uses a library from the registry is compared where loft can
install it, and is NOT COMPARED where it cannot.  Where no source of the compiler changed since the older commit there is nothing to
compare, and the programs are only compiled.

The older loft is taken from GitHub (`scripts/lil_tools_fetch.py loft`), in a worktree of its own under
`target/walk-census`; where its commit has none, one of the five commits before it serves.
"""

import argparse
import io
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "selfhost" / "bench"))
import scratch  # noqa: E402
KEPT = ROOT / "target" / "walk-census"
# What a compiler is built from.
COMPILER = ("src", "default", "build.rs", "Cargo.toml", "Cargo.lock", "loft-ffi")
# A program's compile is bounded, to name a hang rather than to time it: CI compiles four at once on
# four cores, and the whole self-hosted front end is the largest.
BOUND_SECS = 600
# A program that holds the whole of one of the largest parts of the compiler: some minutes to a quarter of
# an hour for one compile.  What it shares with the programs below is read there; the walks of the
# elaborator's own files (`selfhost/src/el_*.loft`) are read nowhere here.
# The words say what else compiles the program.
TOOLS, NOTHING = "built by the tools build", "compiled by no check"
TOO_LARGE = {
    "selfhost/bench/lil_elab.loft": TOOLS, "selfhost/bench/lil_middle.loft": TOOLS, "selfhost/bench/lil_vm.loft": TOOLS,
    "selfhost/front/loft.loft": "its types are checked by `port-command`",
    "selfhost/front/elab.loft": "built by the workflow elab-gate.yml, which is started by hand",
    "selfhost/front/create.loft": NOTHING, "selfhost/bench/run_front.loft": NOTHING,
    "selfhost/bench/run_tests.loft": NOTHING, "selfhost/compare/passed.loft": NOTHING,
}
# A program this check cannot build, and why.
APART = {
    "tools/misuse/script_cells.loft": "its `script` is the registry's, and a module of the compiler has that name; "
                                      "`misuse_census.py` runs it",
    "tools/zt-c-web-staging/": "a library with a native part in Rust, which loft does not load",
}


def programs():
    """Every `selfhost/` and `tools/` file with a `fn main`, outside `front/cells/` and a tool's tests,
    largest first so the longest compiles start at once."""
    found = []
    tracked = subprocess.run(["git", "-C", str(ROOT), "ls-files", "selfhost/*.loft", "tools/*.loft"],
                             capture_output=True, text=True, check=True).stdout.split()
    for rel in sorted(tracked):
        path = ROOT / rel
        apart = rel.startswith("selfhost/front/cells/") or re.match(r"tools/[^/]+/tests/", rel)
        if apart or rel in TOO_LARGE or rel.startswith(tuple(APART)) or not path.is_file():
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        if any(re.match(r"fn main\s*\(", line) for line in text.splitlines()):
            found.append(rel)
    return sorted(found, key=lambda p: -(ROOT / p).stat().st_size)


def grown(progs, since):
    """`(program, files then, files now)` where a program that was there at `since` now reaches
    many more files: a `use` of one small function can bring in a whole front end."""
    out = []
    with tempfile.TemporaryDirectory() as tmp:
        packed = subprocess.run(["git", "-C", str(ROOT), "archive", since, "selfhost", "lib", "tools"], capture_output=True, check=True)
        with tarfile.open(fileobj=io.BytesIO(packed.stdout)) as tar:
            tar.extractall(tmp, filter="data")
        for p in progs:
            if (Path(tmp) / p).is_file():
                then, now = (len(scratch.transitive_loft_sources(str(r), str(Path(r) / p))) for r in (tmp, ROOT))
                if now >= then + 10 and now > then * 1.5:
                    out.append((p, then, now))
    return out


def reached(progs, since):
    """Those of `progs` with a file changed since `since` among their sources, or a `use` of one
    that is gone."""
    names = subprocess.run(["git", "-C", str(ROOT), "diff", "--name-only", since, "--", "*.loft"],
                           capture_output=True, text=True, check=True).stdout.splitlines()
    changed = {str(ROOT / n) for n in names}
    gone = {Path(n).stem for n in names if not (ROOT / n).is_file()}
    uses = re.compile(r"^\s*(?:pub\s+)?use\s+(\w+)", re.M)
    out = []
    for p in progs if changed else []:
        sources = scratch.transitive_loft_sources(str(ROOT), str(ROOT / p))
        if changed & set(sources) or gone and any(
                gone & set(uses.findall(Path(s).read_text(encoding="utf-8", errors="replace"))) for s in sources):
            out.append(p)
    return out


def lib_args(prog):
    """The `--lib` directories the program's `// @ARGS:` header names, as its own test passes them, and
    behind them those a build of the self-hosted tools passes."""
    text = (ROOT / prog).read_text(encoding="utf-8", errors="replace")
    words = [w for line in re.findall(r"(?m)^// @ARGS:(.*)$", text) for w in line.split()]
    named = [value for flag, value in zip(words, words[1:]) if flag == "--lib"]
    tools = [Path(d).relative_to(ROOT).as_posix() for d in scratch.selfhost_lib_dirs(ROOT)]
    return [a for value in named + tools for a in ("--lib", value)]


def git(*args, **kw):
    return subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True, text=True, encoding="utf-8", **kw)


def base_commit(name):
    """The commit whose compiler is the older one: `name`, or the commit of `main` this tree stands on,
    and on `main` itself the one before."""
    if name is None:
        head = git("rev-parse", "HEAD").stdout.strip()
        name = git("merge-base", "HEAD", "origin/main").stdout.strip()
        if name == head:
            name = "HEAD^1"
    sha = git("rev-parse", "--verify", "--quiet", f"{name}^{{commit}}").stdout.strip()
    if not sha:
        sys.exit(f"walk census: there is no commit {name or 'of origin/main'} here: fetch it, or name one with --base")
    return sha


def loft_of(sha):
    """The loft GitHub built of `sha`, or of one of the five commits before it, and that commit."""
    said = ""
    # A CI job fetches no loft of the sources it builds itself (`scratch.github_off`).  This one is
    # another commit's, which no step of the job builds.
    env = {name: value for name, value in os.environ.items() if name != "CI"}
    for at in git("rev-list", "--first-parent", "-n", "6", sha).stdout.split():
        there = KEPT / at[:12]
        loft = there / "target" / "release" / ("loft.exe" if os.name == "nt" else "loft")
        if not loft.exists():
            for old in KEPT.iterdir() if KEPT.is_dir() else ():
                git("worktree", "remove", "--force", str(old))
            git("worktree", "add", "--force", "--detach", str(there), at, check=True)
            got = subprocess.run([sys.executable, str(there / "scripts" / "lil_tools_fetch.py"), "loft"],
                                 cwd=there, env=env, capture_output=True, text=True, encoding="utf-8")
            said = said or (got.stdout + got.stderr).strip()
        if loft.exists():
            return str(loft), at
    sys.exit(f"walk census: no loft of {sha[:10]} or of the five commits before it to compare with: {said}\n"
             "Build one there and name it with --base-loft")


def copy_of_programs(to):
    """The tracked `.loft` programs and their libraries, as they are in this tree, below `to`."""
    for rel in git("ls-files", "-z", "selfhost", "lib", "tools", check=True).stdout.split("\0"):
        if rel and (ROOT / rel).is_file():
            (to / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / rel, to / rel)


def no_c(tmp):
    """A C compiler that writes what it is asked for, empty."""
    cc = Path(tmp) / "no-c"
    cc.write_text('#!/bin/sh\nwhile [ $# -gt 0 ]; do [ "$1" = -o ] && : > "$2"; shift; done\n', encoding="utf-8", newline="\n")
    cc.chmod(0o755)
    return str(cc)


LATE = "did not finish compiling"
# A library of the registry, which is not installed here.
ABSENT = re.compile(r"Library '\w+' not found")


class Said:
    """What one compiler said of one program: the walks on the table by file, line and loop variable, each with
    its reason, and, where it refused the program, its first error and the lines of all of them."""

    def __init__(self, walks=None, refused=None, at=()):
        self.walks, self.refused, self.at = walks or {}, refused, at


def census(loft, prog, tree, cc):
    """What `loft` says of `prog` in `tree`."""
    with tempfile.TemporaryDirectory() as tmp:
        loud = Path(tmp) / "loud.tsv"
        env = {**os.environ, "LOFT_NO_NATIVE_LIBS": "1", "LOFT_NO_CACHE": "1", "CC": cc,
               "LOFT_WALK_LOUD": str(loud), "LOFT_TIMEOUT": str(BOUND_SECS)}
        started = time.monotonic()
        late = Said(refused=f"{LATE} in {BOUND_SECS} s")
        try:
            proc = subprocess.run([loft, *lib_args(prog), "--native-emit", os.devnull, prog], cwd=tree, env=env,
                                  capture_output=True, text=True, encoding="utf-8", timeout=BOUND_SECS + 30)
        except subprocess.TimeoutExpired:
            return late
        if proc.returncode != 0 and time.monotonic() - started >= BOUND_SECS:
            return late
        walks = {}
        for line in loud.read_text(encoding="utf-8").splitlines() if loud.exists() else ():
            cols = line.split("\t")
            if len(cols) >= 4:
                reason, at, function, var = cols[:4]
                file, line_nr = place(tree, at)
                # The compiler's own standard library lies outside the tree.
                if file and not file.startswith("default/"):
                    # The line and the name in the source: a number behind the name, and the name of
                    # an instance, are the compiler's own.  A walk names itself once per compile of
                    # its function, so what stands there is a set.
                    walks.setdefault((file, line_nr, var.split("#")[0]), {})[function, var] = reason
        if proc.returncode == 0:
            return Said(walks)
        errors = re.findall(r"^error[^\n]*\n\s*--> (.+?:\d+):\d+$", proc.stderr, re.M)
        said = [l.strip() for l in proc.stderr.splitlines() if l.strip()]
        first = next((l for l in said if l.startswith("error")), said[-1] if said else "no output")
        return Said(walks, f"exit {proc.returncode}: {first[:160].strip()}", [place(tree, at) for at in errors])


def place(tree, at):
    """`file:line` as the file below `tree`, or None, and the line."""
    file, line = at.rsplit(":", 1)
    try:
        return (Path(tree) / file).resolve().relative_to(tree).as_posix(), int(line)
    except ValueError:
        return None, int(line)


def function_at(tree, file, line):
    """The function that line `line` of `file` stands in, as its name and where it begins."""
    lines = (Path(tree) / file).read_text(encoding="utf-8").splitlines()[:line]
    for nr in range(len(lines), 0, -1):
        if m := re.match(r"(?:pub\s+)?fn\s+(\w+)", lines[nr - 1]):
            return file, m[1], nr
    return file, "", 0


def judge(results, tree):
    """`results`: program -> (older, newer), each a `Said`.  The walks it lost, the programs this
    tree's compiler refuses, what is not compared, how many programs that leaves out whole, and how many walks left the table."""
    findings, broken, apart, whole, gone = [], [], [], 0, 0
    lost, unread_in = {}, {}  # A file that many programs hold is named once, with those programs.
    for prog, (was, now) in sorted(results.items()):
        if was.refused and now.refused and not (now.refused.startswith(LATE) or ABSENT.search(now.refused)):
            broken.append(f"  {prog}: {now.refused}")
            continue
        if was.refused and not (was.walks and was.at and all(f for f, _ in was.at)):
            apart.append(f"  {prog}: the older loft: {was.refused}" + (f"; this one: {now.refused}" if now.refused else ""))
            whole += 1
            continue
        if now.refused:
            broken.append(f"  {prog}: {now.refused}, where the older loft compiles " + ("the most of it" if was.refused else "it"))
            continue
        unread = {function_at(tree, *at) for at in was.at}
        for file, name, _ in unread:
            unread_in.setdefault((file, name or "the top level", was.refused), []).append(prog)
        for key in sorted(now.walks):
            file, line, var = key
            at = function_at(tree, file, line)
            more = 0 if at in unread else len(now.walks[key]) - len(was.walks.get(key, ()))
            why = " or ".join(sorted(set(now.walks[key].values())))
            if more > 0:
                lost.setdefault(f"  {why} — {file}:{line}, {at[1]}, loop variable {var}", []).append(prog)
        gone += sum(max(0, len(at) - len(now.walks.get(key, ()))) for key, at in was.walks.items())
    apart += [f"  {name} in {file}, reached by {named(at)}: the older loft: {why}" for (file, name, why), at in sorted(unread_in.items())]
    findings += [f"{loop}: in {named(at)}" for loop, at in lost.items()]
    return findings, broken, apart, whole, gone


def named(progs):
    return progs[0] + (f" and {len(progs) - 1} more" if len(progs) > 1 else "")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base", metavar="REF")
    ap.add_argument("--base-loft", metavar="LOFT")
    o = ap.parse_args()
    loft = os.path.abspath(os.environ.get("LOFT_BIN") or str(ROOT / "target" / "release" / "loft"))
    for exe in filter(None, (loft, o.base_loft)):
        if not Path(exe).exists():
            print(f"walk census: no loft at {exe}: build it, or name one with LOFT_BIN=<loft>.", file=sys.stderr)
            return 2
    base = base_commit(o.base)
    progs = programs()
    for p, then, now in grown(reached(progs, base), base):
        print(f"walk census: {p} now reaches {now} files, {then} at {base[:10]}: is that meant?  A small "
              f"function it needs may belong in a file of its own")
    same = not o.base_loft and git("diff", "--quiet", base, "--", *COMPILER).returncode == 0
    older, at = (loft, base) if same else (os.path.abspath(o.base_loft), o.base_loft) if o.base_loft else loft_of(base)
    with tempfile.TemporaryDirectory(prefix="loft-walk-census-") as tmp:
        tree = (Path(tmp) / "tree").resolve()
        tree.mkdir()
        copy_of_programs(tree)
        cc = no_c(tmp)
        with ThreadPoolExecutor(max_workers=4) as pool:
            asked = {p: [pool.submit(census, exe, p, tree, cc) for exe in ([loft] if same else [older, loft])] for p in progs}
            results = {p: (two[0].result(), two[-1].result()) for p, two in asked.items()}
        findings, broken, apart, whole, gone = judge(results, tree)
    if same:
        print(f"walk census: nothing to compare: the compiler is that of {base[:10]}; {len(progs)} programs compiled")
    else:
        print(f"walk census: {len(progs) - whole - len(broken)} of {len(progs)} programs compared with the loft of "
              f"{at[:10] if not o.base_loft else at}" + (f"; {gone} walk(s) left the table" if gone else ""))
    print("NOT COMPARED, too large for this check:\n"
          + "\n".join(f"  {prog}: {built}" for prog, built in sorted(TOO_LARGE.items())))
    print("NOT COMPARED, cannot be built here:\n" + "\n".join(f"  {at}: {why}" for at, why in sorted(APART.items())))
    if apart:
        print("NOT COMPARED:\n" + "\n".join(apart))
    if broken:
        print("walk census: these programs do not compile:\n" + "\n".join(broken), file=sys.stderr)
    if findings:
        print("walk census: this compiler proves less than the older one of the same programs; these loops "
              "now step on the run-time table (R-WalkPlain):", file=sys.stderr)
        print("\n".join(findings), file=sys.stderr)
        print("Find what stopped proving them with `LOFT_WALK_LOUD=1 loft --native-emit /dev/null "
              "<program>`, with both compilers.", file=sys.stderr)
    if findings or broken:
        return 1
    if whole * 2 > len(progs):
        print("walk census: most programs could not be compared, so this says nothing about the compiler", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
