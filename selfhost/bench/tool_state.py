#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The objects of a check tool's build, taken from one checkout to another.

A build of a check tool compiles the C of each source file apart and keeps the object
(`c_driver`).  Its name is a hash of its C, the flags and the compiler (`c_driver::build_key`), so
any build that comes to the same C may link it, of whatever tool or loft; one that fits none is
only left unused.  `pack_objects` and `place_objects` carry them from one tool's build to all.
"""
import os
import re
import tarfile
import tempfile

OBJECT = re.compile(r"unit-[0-9a-f]{16}\.o")


class Unfit(Exception):
    """What was packed does not serve here, and why."""


def _objects(root, source):
    """Where the objects of the program `source` of the checkout `root` lie (`c_driver`)."""
    return os.path.join(root, os.path.dirname(source), ".loft", "cache", "units")


def _names(top):
    return sorted(os.listdir(top)) if os.path.isdir(top) else []


def place_objects(root, source, packed):
    """Lay the objects in the file `packed` beside the program `source`: how many are new there.
    Each is dated 1970, and a build that takes one dates it anew: so `pack_objects` tells them."""
    objects, count = _objects(root, source), 0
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
    objects = _objects(root, source)
    names = [n for n in _names(objects) if OBJECT.fullmatch(n) and os.stat(os.path.join(objects, n)).st_mtime > 0]
    if names:
        with tarfile.open(out, "w:gz", compresslevel=6) as tar:
            for name in names:
                tar.add(os.path.join(objects, name), name)
    return len(names)
