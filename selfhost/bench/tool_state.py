#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The per-file state of a check tool's build, taken from one checkout to another.

A build of a check tool keeps, per source file, a header and the C it became
(`src/per_file_build.rs`) and the object of that C (`c_driver`), so the next build does the edited
files alone.  A fresh checkout has none.  `pack` puts the state of a finished build in one
archive, each file under its path from the checkout's root; `place` unpacks it in another
checkout.  Which files are current there is the compiler's to say: it compares each source with
what its header was made from.

A state serves the loft of one source stamp, which its headers name (`@build`).

An object serves more: its name is a hash of its C, the flags and the compiler
(`c_driver::build_key`), so any build that comes to the same C may link it, of whatever tool or
loft.  `pack_objects` and `place_objects` carry the objects alone, from one tool's build to all.
"""
import os
import re
import shutil
import tarfile
import tempfile

try:
    import fcntl
except ImportError:
    fcntl = None

OBJECT = re.compile(r"unit-[0-9a-f]{16}\.o")


class Unfit(Exception):
    """This state does not serve here, and why."""


def _places(source):
    """The state and the objects of the program `source`, from the checkout's root
    (`per_file_build::state_dir`, `c_driver`)."""
    d, name = os.path.split(source)
    return f"{d}/.loft/per-file/{os.path.splitext(name)[0]}", f"{d}/.loft/cache/units"


def stamp_of(root, source):
    """The source stamp of the loft whose finished state of `source` lies in the checkout `root`,
    or `None` where there is none."""
    state = os.path.join(root, _places(source)[0])
    hdr, stamps = os.path.join(state, "hdr"), set()
    try:
        os.stat(os.path.join(state, "main.uses"))
        for name in os.listdir(hdr):
            if name.endswith(".keys"):
                with open(os.path.join(hdr, name), encoding="utf-8") as fh:
                    build = next((line for line in fh if line.startswith("@build ")), "")
                stamps.add(build.strip().rpartition("|")[2].partition("/")[0])
    except OSError:
        return None
    return stamps.pop() if len(stamps) == 1 else None


def _names(top):
    return sorted(os.listdir(top)) if os.path.isdir(top) else []


def pack(root, source, out):
    """Write the state of the finished build of `source` in the checkout `root` to the file `out`.
    Every object of its directory goes along: made for a checkout that built the one tool.  A
    `.seen` stays: it says when a source of this checkout was last read, and no other's."""
    if stamp_of(root, source) is None:
        raise Unfit(f"{root} holds no finished state of {source}")
    state, objects = _places(source)
    names = [f"{state}/main.uses",
             *(f"{state}/hdr/{n}" for n in _names(os.path.join(root, state, "hdr")) if not n.endswith((".tsv", ".seen"))),
             *(f"{state}/units/{n}" for n in _names(os.path.join(root, state, "units")) if n.endswith(".c")),
             *(f"{objects}/{n}" for n in _names(os.path.join(root, objects)) if OBJECT.fullmatch(n))]
    with tarfile.open(out, "w:gz", compresslevel=6) as tar:
        for name in names:
            tar.add(os.path.join(root, name), name)


def place(root, source, packed, stamp):
    """Unpack the state in the file `packed` for the program `source` of the checkout `root`, for
    the loft of the source stamp `stamp`: how many objects came with it.  A state the checkout has
    for that loft is never touched, nor an object it has."""
    state, objects = (os.path.join(root, p) for p in _places(source))
    for d in (os.path.dirname(state), objects):
        os.makedirs(d, exist_ok=True)
    tmp = tempfile.mkdtemp(prefix=".state-", dir=os.path.dirname(state))
    # The lock a build of the program holds (`per_file_build::hold_state`).
    with open(f"{state}.lock", "a+", encoding="utf-8") as lock:
        try:
            if fcntl is not None:
                fcntl.flock(lock.fileno(), fcntl.LOCK_EX)
            if stamp_of(root, source) == stamp:
                raise Unfit("the checkout has a state of its own")
            with tarfile.open(packed) as tar:
                tar.extractall(tmp, filter="data")
            theirs = stamp_of(tmp, source)
            if theirs != stamp:
                raise Unfit(f"it was made by the loft of {theirs}, not of {stamp}")
            new, got = (os.path.join(tmp, p) for p in _places(source))
            names = [n for n in _names(got) if OBJECT.fullmatch(n)]
            for name in names:
                if not os.path.exists(os.path.join(objects, name)):
                    os.replace(os.path.join(got, name), os.path.join(objects, name))
            shutil.rmtree(state, ignore_errors=True)
            os.replace(new, state)
            return len(names)
        except (OSError, tarfile.TarError, EOFError) as e:
            raise Unfit(f"it cannot be read: {e}")
        finally:
            shutil.rmtree(tmp, ignore_errors=True)


def place_objects(root, source, packed):
    """Lay the objects in the file `packed` beside the program `source`: how many are new there.
    Each is dated 1970, and a build that takes one dates it anew: so `pack_objects` tells them."""
    objects, count = os.path.join(root, _places(source)[1]), 0
    os.makedirs(objects, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".objects-", dir=os.path.dirname(objects)) as tmp:
        try:
            with tarfile.open(packed) as tar:
                tar.extractall(tmp, filter="data")
        except (OSError, tarfile.TarError, EOFError) as e:
            raise Unfit(f"it cannot be read: {e}")
        for name in _names(tmp):
            to = os.path.join(objects, name)
            if OBJECT.fullmatch(name) and not os.path.exists(to):
                os.utime(os.path.join(tmp, name), (0, 0))
                os.replace(os.path.join(tmp, name), to)
                count += 1
    return count


def pack_objects(root, source, out):
    """Write the objects a build of `source` made or took to the file `out`: how many.  One that
    was laid there and not taken is left out, so what is handed on does not grow."""
    objects = os.path.join(root, _places(source)[1])
    names = [n for n in _names(objects) if OBJECT.fullmatch(n) and os.stat(os.path.join(objects, n)).st_mtime > 0]
    if names:
        with tarfile.open(out, "w:gz", compresslevel=6) as tar:
            for name in names:
                tar.add(os.path.join(objects, name), name)
    return len(names)


def drop(root, source):
    """Remove the state of `source`: its next build is a whole one."""
    shutil.rmtree(os.path.join(root, _places(source)[0]), ignore_errors=True)
