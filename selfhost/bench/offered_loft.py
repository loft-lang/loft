#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The loft of `integration` that builds the check tools of a checkout with edited Rust sources.

The check tools are loft programs, so every edit of the compiler gives them another key, though
nothing in them changed: a build of the four takes many minutes, a download seconds.  The loft
that GitHub offers for a commit the branch holds builds them the same, or has built them already,
and the edited loft is then what they are compared with.  That is so only while the two lofts put
the same things into the tools and hand them the same standard library, so `find` refuses when

- the checkout differs from that commit in the standard library (`default/`), the C runtime
  (`src/c`), the foreign-function crate, the dependencies or the build script;
- the two lofts write different images of the standard library: the image format, or the parser.

`scratch.cached_tool` asks for it where a script allows it (`scratch.allow_offered_loft`), says why
when it is refused, and then builds the tools with the edited loft.
"""
import os
import shutil
import subprocess
import tarfile
import tempfile

import scratch

# `src/c` holds the C runtime, which both lofts carry, beside the Rust that writes C.
SAME = ("default", "src/c", ":(exclude)src/c/**.rs", "loft-ffi", "Cargo.toml", "Cargo.lock", "build.rs")
BRANCHES = ("origin/integration-ready", "origin/integration")


class Refused(Exception):
    """The offered loft does not serve, and why, in one line."""


def _git(root, *args):
    """What git answers, or `None` where it fails."""
    try:
        p = subprocess.run(["git", "-C", root, *args], capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.SubprocessError):
        return None
    return None if p.returncode else p.stdout.strip()


def held(root):
    """The commits of `integration` this branch holds, the one whose checks passed first."""
    out = []
    for branch in BRANCHES:
        commit = _git(root, "merge-base", "HEAD", branch)
        if commit and commit not in out:
            out.append(commit)
    return out


def moved(root, commit):
    """The files of `SAME` that differ between `commit` and the checkout, uncommitted ones too."""
    diff = _git(root, "diff", "--name-only", commit, "--", *SAME)
    new = _git(root, "ls-files", "--others", "--exclude-standard", "--", *SAME)
    if diff is None or new is None:
        raise Refused(f"git does not compare the checkout with {commit[:10]}")
    return sorted({*diff.split("\n"), *new.split("\n")} - {""})


def stamp_of_commit(root, commit):
    """The stamp of a loft built from `commit` (`scratch.source_stamp`), kept once taken."""
    kept = os.path.join(scratch.own_cache_base(root), "commit-stamps", commit)
    try:
        with open(kept, encoding="utf-8") as fh:
            return fh.read().strip()
    except OSError:
        pass
    with tempfile.TemporaryDirectory(prefix="loft-commit-") as tmp:
        packed, tree = os.path.join(tmp, "tree.tar"), os.path.join(tmp, "tree")
        if _git(root, "archive", "-o", packed, commit, *scratch.STAMP_INPUTS) is None:
            raise Refused(f"git does not hand out the sources of {commit[:10]}")
        with tarfile.open(packed) as tar:
            tar.extractall(tree, filter="data")
        stamp = scratch.source_stamp(tree)
        os.makedirs(os.path.dirname(kept), exist_ok=True)
        with open(os.path.join(tmp, "stamp"), "w", encoding="utf-8") as fh:
            fh.write(stamp)
        shutil.copy(os.path.join(tmp, "stamp"), f"{kept}.{os.getpid()}")
        os.replace(f"{kept}.{os.getpid()}", kept)
    return stamp


def _fetched(root, stamp):
    """The offered loft of `stamp`, held for this process, or `None`.  It lies in the checkout,
    whatever tool cache is named, for a loft finds its standard library from where it lies."""
    base, entry = scratch.own_cache_base(root), f"loft-{stamp}"
    home, lock = os.path.join(base, entry), os.path.join(base, f".lock-{entry}")
    exe = os.path.join(home, "loft")
    os.makedirs(base, exist_ok=True)
    if scratch._hold_tool(lock, home, exe, wait=False):
        return exe
    gh = scratch._fetcher(root)
    if gh is None:
        raise Refused("the checkout has no scripts/lil_tools_fetch.py")
    tmp = tempfile.mkdtemp(prefix=".build-loft-", dir=base)
    try:
        if not gh.offered_loft(stamp, os.path.join(tmp, "loft")):
            return None
        try:
            os.replace(tmp, home)
        except OSError:
            if not os.path.isfile(exe):  # else another run was first
                raise
    except gh.Refused as e:
        raise Refused(str(e))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    scratch._hold_tool(lock, home, exe)
    return exe


def _std_image(loft, empty, root):
    """The image of the standard library `loft` writes, the only thing the tools read of it."""
    with tempfile.TemporaryDirectory(prefix="loft-std-") as tmp:
        out = os.path.join(tmp, "std.store")
        env = {k: v for k, v in os.environ.items() if not k.startswith("LOFT_")}
        subprocess.run([loft, empty], capture_output=True, timeout=180, cwd=root,
                       env={**env, "LOFT_NO_WARNINGS": "1", "LOFT_NO_TEXT_BORROW": "1", "LOFT_EMIT_PARSED": out})
        got = []
        for path in (out, out + ".dschema"):
            try:
                with open(path, "rb") as fh:
                    got.append(fh.read())
            except OSError:
                got.append(None)
        return got


def find(root, loft):
    """`(loft, commit)`: the offered loft that builds the check tools of the checkout `root`, whose
    own loft is `loft`.  Raises `Refused` where the tools have to be built with `loft`."""
    off = scratch.github_off()
    if off:
        raise Refused(off)
    stale = scratch.loft_not_of_tree(root, loft)
    if stale:
        raise Refused(stale)
    commits = held(root)
    if not commits:
        raise Refused(f"the branch holds no commit of {' or '.join(BRANCHES)}")
    why = ""
    for commit in commits:
        names = moved(root, commit)
        if names:
            why = why or (f"the checkout and {commit[:10]} differ in what every tool is made of"
                          + scratch._some(names))
            continue
        stamp = stamp_of_commit(root, commit)
        if stamp == scratch.source_stamp(root):
            raise Refused(f"the compiler is that of {commit[:10]}")
        try:
            base = _fetched(root, stamp)
        except OSError as e:
            raise Refused(f"the loft of {commit[:10]} was not kept: {e}")
        if base is None:
            why = why or f"GitHub does not offer the loft of {commit[:10]}"
            continue
        with tempfile.TemporaryDirectory(prefix="loft-empty-") as tmp:
            empty = os.path.join(tmp, "empty.loft")
            with open(empty, "w", encoding="utf-8") as fh:
                fh.write("fn main() {}\n")
            theirs, ours = _std_image(base, empty, root), _std_image(loft, empty, root)
        if theirs[0] is None:
            raise Refused(f"the loft of {commit[:10]} writes no image of the standard library here")
        if theirs != ours:
            raise Refused(f"your loft writes another image of the standard library than that of {commit[:10]}")
        return base, commit
    raise Refused(why)
