#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Keep, in a shared C-build cache, only what the last complete run used.

    scripts/native_cache_prune.py <dir> [--dry-run]

`<dir>` is a cache named by `LOFT_NATIVE_CACHE_DIR` (the test harness's is
`target/<profile>/native-cache`).  Every C build appends the entry it took or made to
`<dir>/used-keys` (`c_driver::note_cache_use`); this removes every `native-c-*` binary and
`units/unit-*.o` object the file does not name, then starts the next run's list.  Run it only
after a run that built everything it selects: after a partial run it would remove what the
tests it left out will ask for.  A staged file (`.…tmp`) older than an hour is a build that died
before its rename, and goes too.
"""
import os
import sys
import time


def entries(root):
    """Every cache entry under `root`, as a path relative to it."""
    for name in os.listdir(root):
        if name.startswith("native-c-"):
            yield name
    units = os.path.join(root, "units")
    if os.path.isdir(units):
        for name in os.listdir(units):
            if name.startswith("unit-") and name.endswith(".o"):
                yield f"units/{name}"


def stale_staged(root, now):
    for d in (root, os.path.join(root, "units")):
        if not os.path.isdir(d):
            continue
        for name in os.listdir(d):
            p = os.path.join(d, name)
            if name.startswith(".") and name.endswith(".tmp") and now - os.path.getmtime(p) > 3600:
                yield p


def main():
    if "--help" in sys.argv[1:] or "-h" in sys.argv[1:]:
        print(__doc__)
        return 0
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    dry = "--dry-run" in sys.argv[1:]
    if len(args) != 1:
        sys.exit(__doc__)
    root = args[0]
    used_file = os.path.join(root, "used-keys")
    if not os.path.isdir(root) or not os.path.isfile(used_file):
        return 0
    with open(used_file, encoding="utf-8", errors="replace") as f:
        used = {line.strip() for line in f if line.strip()}
    gone = [e for e in entries(root) if e not in used]
    gone_bytes = 0
    for rel in gone:
        p = os.path.join(root, rel)
        gone_bytes += os.path.getsize(p)
        if not dry:
            os.remove(p)
    staged = list(stale_staged(root, time.time()))
    if not dry:
        for p in staged:
            os.remove(p)
        # The next run's list starts empty; the last one stays beside it for a reader.
        os.replace(used_file, used_file + ".prev")
    kept = len(set(entries(root))) if not dry else len(used)
    if gone or staged:
        verb = "would remove" if dry else "removed"
        print(f"native cache: {verb} {len(gone)} entries ({gone_bytes // 1048576} MB) the last "
              f"run did not use, kept {kept}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
