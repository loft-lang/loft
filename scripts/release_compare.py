#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The programs that were right on the last release and answer otherwise now.

    scripts/release_compare.py --new BIN [--old BIN] [--native] [--shard i/n] [--jobs N] [PROGRAM …]

It runs each program on the last release's published binary and on the new build, and lists those
whose output or exit code changed, or that leave more stores behind at their end.  A job of
`ready-round.yml` runs it and reports to whoever merges; a leg of `release-gate.yml` runs it on both
backends.  A line of the report is one program with both answers:
that program is the whole test of a cure.

  programs   `tests/scripts`, `tests/docs`, `examples` and the suite's `rules/` (`LOFT_SUITE_DIR`),
             or those named.  A program that expects an error is no program of the release.
  copies     each side runs a copy of its own, so neither meets a file the other wrote.  Lines the
             release's compiler does not read and no run depends on (`MARKS`: `#test`, what a loop
             ends by) are blank in the release's copy.
  right      it ended with exit code 0 on the release: its own assertions held there.  One the
             release refuses, or where it fails, says nothing about a change: skipped, and counted.
  changed    the exit code or the standard output differs, and both sides gave the same answer
             twice.  A program that disagrees with itself (a time, an address) is counted apart.
             One that has no `main` runs as `--tests`, and only its exit code is compared.
  left       how many stores a program says are not freed when it ends: more than on the release is a
             change, as many or fewer is none.  A test that leaves one behind fails, so a file whose
             tests did that on the release already is compared without the question.
  --native   the compiled programs.  The new build runs each twice, the second time from what the first
             has kept in its cache, and a second run that fails is a change too.
  on purpose a line of `scripts/release_compare.known.tsv` (release, program, why) keeps a change
             quiet.  A line of another release is not read, so the list empties at each one.

The release is the latest that is published, fetched with `gh` and checked against its sha256;
`--old` takes a binary that is here already.  Exit code: 1 when a program changed.
"""
import argparse
import concurrent.futures
import glob
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REPO = "loft-lang/loft"
KNOWN = os.path.join(ROOT, "scripts", "release_compare.known.tsv")
EXPECTS = re.compile(r"^\s*//\s*@(?:EXPECT_ERROR|EXPECT_FAIL|IGNORE)\b", re.M)
ARGS = re.compile(r"^\s*//\s*@ARGS:(.*)$", re.M)
LIMITS = [(re.compile(rf"^\s*//\s*@{word}:\s*(\d+)", re.M), var) for word, var in
          (("STORE_LIMIT", "LOFT_STORE_LIMIT"), ("LIMIT", "LOFT_LIMIT"), ("FRAME_LIMIT", "LOFT_FRAME_LIMIT"))]
MARKS = re.compile(r"^[ \t]*#(?:test|ends|decreases)\b.*$", re.M)
LEFT = re.compile(r"(\d+) stores not freed at program exit")
MAIN = re.compile(r"^\s*(?:pub\s+)?fn main\s*\(", re.M)


def homes():
    """What a side copies: (where it is, the parts of it, where its programs are, its name in a report)."""
    suite = os.path.abspath(os.environ.get("LOFT_SUITE_DIR") or os.path.join(ROOT, "..", "loft-suite"))
    return [(ROOT, ["tests/scripts", "tests/docs", "tests/fixtures", "examples", "lib"],
             ["tests/scripts", "tests/docs", "examples"], ""),
            (suite, ["rules"], ["rules"], "loft-suite/")]


def programs():
    """Every program of the corpus: (its home, its path there, its name)."""
    out = []
    for home, (root, _, tops, prefix) in enumerate(homes()):
        for top in tops:
            for p in glob.glob(os.path.join(root, top, "**", "*.loft"), recursive=True):
                at = os.path.relpath(p, root)
                out.append((home, at, prefix + at))
    return sorted(out, key=lambda x: x[2])


def copies(into, named, blank):
    """A side's own copy of every home and of the programs named, a directory for each."""
    out = []
    for home, (root, parts, _, _) in enumerate(homes()):
        here = os.path.join(into, str(home))
        for part in parts if not named else []:
            if os.path.isdir(os.path.join(root, part)):
                shutil.copytree(os.path.join(root, part), os.path.join(here, part), symlinks=True,
                                ignore=shutil.ignore_patterns(".loft", "native-auto"))
        out.append(here)
    here = os.path.join(into, "named")
    os.makedirs(here)
    for n, path in enumerate(named):
        shutil.copy(path, os.path.join(here, f"{n}.loft"))
    for path in glob.glob(os.path.join(into, "**", "*.loft"), recursive=True) if blank else []:
        with open(path, encoding="utf-8", errors="replace") as f:
            src = f.read()
        if MARKS.search(src):
            with open(path, "w", encoding="utf-8") as f:
                f.write(MARKS.sub("", src))
    return out + [here]


def last_release(into):
    """The latest published release: (its number, its binary, unpacked under `into`)."""
    tag = json.loads(subprocess.run(["gh", "release", "view", "-R", REPO, "--json", "tagName"],
                                    check=True, capture_output=True, text=True).stdout)["tagName"]
    name = f"loft-{tag.removeprefix('v')}-x86_64-unknown-linux-gnu"
    subprocess.run(["gh", "release", "download", tag, "-R", REPO, "-D", into, "-p", f"{name}.zip*"], check=True)
    packed = os.path.join(into, f"{name}.zip")
    with open(packed, "rb") as f:
        found = hashlib.sha256(f.read()).hexdigest()
    with open(packed + ".sha256", encoding="utf-8") as f:
        if f.read().split()[0].lower() != found:
            sys.exit(f"{name}.zip is not what its sha256 says")
    with zipfile.ZipFile(packed) as z:
        z.extractall(into)
    binary = os.path.join(into, name, "bin", "loft")
    os.chmod(binary, 0o755)
    return tag.removeprefix("v"), binary


def version_of(binary):
    said = subprocess.run([binary, "--version"], capture_output=True, text=True).stdout
    m = re.search(r"\d{4}\.\d+\.\d+", said)
    return m[0] if m else "?"


def answer(side, program, src, limit, native=False, leaks=True):
    """What the program answers on `side` (a binary and its copies): (exit code, standard output,
    stores it left behind), or None out of time."""
    binary, roots = side
    cwd = roots[program[0]]
    env = {k: v for k, v in os.environ.items() if not k.startswith("LOFT_")}
    env["LOFT_TIMEOUT"] = str(limit)
    if native:
        env["XDG_CACHE_HOME"] = roots[-1] + ".cache"
    else:
        env["LOFT_NO_CACHE"] = "1"
    if leaks:
        env.update(LOFT_LEAK_CHECK="1", LOFT_NATIVE_LEAK_CHECK="1")
    for pattern, var in LIMITS:
        if m := pattern.search(src):
            env[var] = m[1]
    has_main = MAIN.search(src) is not None
    args = [w for line in ARGS.findall(src) for w in line.split()]
    how = ([] if has_main else ["--tests"]) + (["--native"] if native else ["--interpret"] if has_main else [])
    cmd = [binary, "--no-warnings", *how, *args, os.path.join(cwd, program[1])]
    try:
        p = subprocess.run(cmd, cwd=cwd, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=limit + 5)
    except subprocess.TimeoutExpired:
        return None
    left = LEFT.search(p.stderr.decode("utf-8", "replace")) if has_main else None
    said = p.stdout.decode("utf-8", "replace").replace(cwd, "") if has_main else ""
    return p.returncode, said, int(left[1]) if left else 0


def worse(before, now):
    """Is `now` another answer than `before`, or are there more stores left behind?"""
    return now is None or now[:2] != before[:2] or now[2] > before[2]


def compare(old, new, program, limit, native=False):
    """`same`, `skipped`, `unsteady`, or the two answers of a program that changed."""
    with open(os.path.join(new[1][program[0]], program[1]), encoding="utf-8", errors="replace") as f:
        src = f.read()
    if EXPECTS.search(src):
        return "skipped", None
    leaks = True
    before = answer(old, program, src, limit, native)
    if before is not None and before[0] != 0 and not MAIN.search(src):
        leaks = False
        before = answer(old, program, src, limit, native, leaks)
    if before is None or before[0] != 0:
        return "skipped", None
    now = answer(new, program, src, limit, native, leaks)
    again = None
    if native and not worse(before, now):
        again = now = answer(new, program, src, limit, native, leaks)
    if now is None:
        now = answer(new, program, src, limit, native, leaks)
    if not worse(before, now):
        return "same", None
    # Once more: a time or an address differs from itself.  A build that fails once has changed.
    if answer(old, program, src, limit, native, leaks) != before:
        return "unsteady", None
    if again is None and now and now[0] == 0 and answer(new, program, src, limit, native, leaks) != now:
        return "unsteady", None
    return "changed", (before, now)


def known_changes(release):
    out = {}
    if os.path.exists(KNOWN):
        with open(KNOWN, encoding="utf-8") as f:
            for line in f:
                row = line.rstrip("\n").split("\t")
                if not line.startswith("#") and len(row) == 3 and row[0] == release:
                    out[row[1]] = row[2]
    return out


def shown(release, name, before, now):
    """A changed program for the report: both answers from their first difference on."""
    lines = [f"### {name}"]
    if now is None:
        return "\n".join(lines + [f"right on {release}; out of time now"])
    a, b = before[1].splitlines(), now[1].splitlines()
    at = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
    if now[0] != 0:
        lines.append(f"right on {release}; exit code {now[0]} now")
    if now[2] > before[2]:
        lines.append(f"stores left behind: {before[2]} on {release}, {now[2]} now")
    if a != b:
        lines.append(f"output, from line {at + 1}:")
        lines += [f"    {release}: {x[:200]}" for x in a[at:at + 3] or ["(ends)"]]
        lines += [f"    now: {x[:200]}" for x in b[at:at + 3] or ["(ends)"]]
    return "\n".join(lines)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--new", required=True, help="the loft of this commit")
    p.add_argument("--old", help="the release's loft; fetched when not given")
    p.add_argument("--native", action="store_true", help="the compiled programs, not the interpreter")
    p.add_argument("--shard", default="0/1")
    p.add_argument("--jobs", type=int, default=os.cpu_count())
    p.add_argument("--timeout", type=int, help="seconds for one run: 30, with --native 60")
    p.add_argument("program", nargs="*")
    a = p.parse_args()
    a.timeout = a.timeout or (60 if a.native else 30)
    start = time.monotonic()
    index, _, of = a.shard.partition("/")
    index, of = int(index), int(of)
    chosen = [(len(homes()), f"{n}.loft", x) for n, x in enumerate(a.program)] or programs()[index::of]
    with tempfile.TemporaryDirectory() as into:
        release, old = (version_of(a.old), os.path.abspath(a.old)) if a.old else last_release(into)
        old = (old, copies(os.path.join(into, "old"), a.program, True))
        new = (os.path.abspath(a.new), copies(os.path.join(into, "new"), a.program, False))
        if a.native:   # the standard library once, before every program waits for it
            for side in (old, new):
                at = os.path.join(side[1][-1], "first.loft")
                with open(at, "w", encoding="utf-8") as f:
                    f.write("fn main() {}\n")
                answer(side, (len(homes()), "first.loft"), "fn main() {}", 300, True)
        with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
            found = list(pool.map(lambda x: compare(old, new, x, a.timeout, a.native), chosen))
    known = known_changes(release)
    changed = [(x[2], *f[1]) for x, f in zip(chosen, found) if f[0] == "changed"]
    count = {k: sum(f[0] == k for f in found) for k in ("same", "skipped", "unsteady")}
    if count["same"] + len(changed) == 0:
        sys.exit(f"no program was right on {release}: the binaries or the programs are not where they should be")
    report = [shown(release, *c) for c in changed if c[0] not in known]
    report.append(f"{len(chosen)} programs{' --native' if a.native else ''} beside {release}: {count['same']} answer the same, {len(report)} changed, "
                  f"{len(changed) - len(report)} changed on purpose, {count['skipped']} not right or refused there, "
                  f"{count['unsteady']} never answer the same twice; {time.monotonic() - start:.0f} s")
    text = "\n\n".join(report)
    print(text)
    if page := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(page, "a", encoding="utf-8") as f:
            f.write(text + "\n")
    sys.exit(len(report) > 1)


if __name__ == "__main__":
    main()
