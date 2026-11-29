# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The temp directory a bench or cover run works in, and the sweep of the ones killed runs left.

A run builds tools and writes every program's image and output under one directory, a few GB
for the larger surveys.  `run_dir(prefix)` makes it under `$TMPDIR` and removes it when the
run exits; `LOFT_KEEP_TMP=1` keeps it for a look.  A run that is killed (a stopped task, a
full disk, a lost session) never reaches that exit, so each new run first removes the
directories with its own prefix that nothing has written to for `STALE_SECONDS`.  A run in
progress keeps its directory fresh, since it creates entries in it as it goes, so a sweep
from another checkout never touches it.
"""
import atexit
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

STALE_SECONDS = 12 * 3600
CACHE_KEEP_PER_TOOL = 4
CACHE_MIN_AGE_SECONDS = 600
SOURCE_EXTS = (".loft", ".c", ".h", ".toml")


def sweep(base, prefix):
    """Remove the directories under `base` named `prefix…` that are older than STALE_SECONDS."""
    now = time.time()
    try:
        names = os.listdir(base)
    except OSError:
        return
    for name in names:
        if not name.startswith(prefix):
            continue
        path = os.path.join(base, name)
        try:
            if os.path.isdir(path) and not os.path.islink(path) \
                    and now - os.stat(path).st_mtime > STALE_SECONDS:
                shutil.rmtree(path, ignore_errors=True)
        except OSError:
            pass


def run_dir(prefix):
    """A fresh directory for this run, removed at exit unless LOFT_KEEP_TMP=1."""
    base = tempfile.gettempdir()
    sweep(base, prefix)
    tmp = tempfile.mkdtemp(prefix=prefix, dir=base)
    if not os.environ.get("LOFT_KEEP_TMP"):
        atexit.register(shutil.rmtree, tmp, True)
    return tmp


def temp_stem(tmp, path):
    """A file stem under `tmp` for `path`, kept well below 255-byte filesystem limits."""
    stem = re.sub(r"[^A-Za-z0-9]", "_", path)
    if len(stem) > 150:
        stem = stem[-120:] + "_" + hashlib.sha1(stem.encode()).hexdigest()[:12]
    return os.path.join(tmp, stem)


USE_RE = re.compile(r"^\s*(?:pub\s+)?use\s+([A-Za-z0-9_]+)", re.M)


def _hash_file(h, path):
    with open(path, "rb") as fh:
        if hasattr(hashlib, "file_digest"):
            h.update(hashlib.file_digest(fh, "sha256").digest())
        else:
            sub = hashlib.sha256()
            for chunk in iter(lambda: fh.read(1 << 16), b""):
                sub.update(chunk)
            h.update(sub.digest())


def transitive_loft_sources(root, src, libs=()):
    """Sorted absolute paths of `src` and every `.loft` module reachable through `use`."""
    search_dirs = []
    for d in (os.path.dirname(os.path.abspath(src)), *(os.path.abspath(x) for x in libs),
              os.path.join(root, "selfhost", "src"),
              os.path.join(root, "selfhost", "crt", "src")):
        if os.path.isdir(d) and d not in search_dirs:
            search_dirs.append(d)
    seen = {os.path.abspath(src)}
    queue = [os.path.abspath(src)]
    while queue:
        cur = queue.pop()
        try:
            with open(cur, encoding="utf-8", errors="replace") as fh:
                text = fh.read()
        except OSError:
            continue
        for mod in USE_RE.findall(text):
            for d in search_dirs:
                cand = os.path.join(d, mod + ".loft")
                if cand not in seen and os.path.isfile(cand):
                    seen.add(cand)
                    queue.append(cand)
    return sorted(seen)


def tool_digest(root, loft, src, env, *, ship=False, libs=(), split_ship=False):
    """Content digest of `loft`, `default/`, `src/c/`, `selfhost/crt/`, and `src`'s `use` closure."""
    h = hashlib.sha256()
    rel_src = os.path.relpath(os.path.abspath(src), root)
    rel_libs = [os.path.relpath(os.path.abspath(d), root) for d in libs]
    build_switches = sorted((k, v) for k, v in env.items()
                            if k.startswith("LOFT_NO_") or k == "LOFT_C_SPLIT_SHIP")
    h.update(repr((rel_src, bool(ship), bool(split_ship), rel_libs, build_switches)).encode())
    _hash_file(h, loft)
    manifest = os.path.join(root, "selfhost", "loft.toml")
    if os.path.isfile(manifest):
        h.update(b"selfhost/loft.toml\0")
        _hash_file(h, manifest)
    for sub in ("default", os.path.join("src", "c"), os.path.join("selfhost", "crt")):
        top = os.path.join(root, sub)
        if not os.path.isdir(top):
            continue
        for dirpath, dirnames, filenames in os.walk(top):
            dirnames[:] = sorted(d for d in dirnames if not d.startswith(".") and d != "__pycache__")
            for fn in sorted(filenames):
                if fn.endswith(SOURCE_EXTS):
                    full = os.path.join(dirpath, fn)
                    h.update(os.path.relpath(full, root).encode())
                    h.update(b"\0")
                    _hash_file(h, full)
    for full in transitive_loft_sources(root, src, libs):
        h.update(os.path.relpath(full, root).encode())
        h.update(b"\0")
        _hash_file(h, full)
    return h.hexdigest()


def _prune_tool_cache(cache_base, name):
    now = time.time()
    prefix = name + "-"
    entries = []
    try:
        for entry in os.listdir(cache_base):
            full = os.path.join(cache_base, entry)
            if entry.startswith(prefix) and os.path.isdir(full) and not os.path.islink(full):
                entries.append((os.stat(full).st_mtime, full))
            elif entry.startswith(f".build-{name}-") and os.path.isdir(full) \
                    and now - os.stat(full).st_mtime > STALE_SECONDS:
                shutil.rmtree(full, ignore_errors=True)
    except OSError:
        return
    entries.sort(reverse=True)
    for mtime, full in entries[CACHE_KEEP_PER_TOOL:]:
        if now - mtime > CACHE_MIN_AGE_SECONDS:
            shutil.rmtree(full, ignore_errors=True)


def cached_tool(root, loft, src, env, *, ship=False, libs=(), split_ship=False, timeout=1800, out=None):
    """Build `src` with `loft --native-c` or return a content-addressed cached executable."""
    name = os.path.splitext(os.path.basename(src))[0]
    cmd = [loft, "--native-c", *(["--ship"] if ship else []), "--out"]
    lib_args = [a for d in libs for a in ("--lib", d)]
    benv = dict(env, LOFT_TIMEOUT=str(timeout))
    if split_ship:
        benv["LOFT_C_SPLIT_SHIP"] = "1"
    if os.environ.get("LOFT_NO_TOOL_CACHE"):
        dest = out or run_dir(f"loft-tool-{name}-")
        os.makedirs(dest, exist_ok=True)
        p = subprocess.run([*cmd, dest, *lib_args, src], capture_output=True, text=True,
                           env=benv, timeout=timeout + 60)
        exe = os.path.join(dest, name)
        if not os.path.exists(exe):
            sys.exit(f"{os.path.basename(src)} did not build:\n{p.stderr[-3000:]}")
        return exe
    cache_base = os.environ.get("LOFT_TOOL_CACHE") or os.path.join(root, "target", "selfhost-tools")
    os.makedirs(cache_base, exist_ok=True)
    digest = tool_digest(root, loft, src, benv, ship=ship, libs=libs, split_ship=split_ship)
    entry_dir = os.path.join(cache_base, f"{name}-{digest[:16]}")
    exe = os.path.join(entry_dir, name)
    if os.path.isfile(exe) and os.access(exe, os.X_OK):
        try:
            os.utime(entry_dir, None)
        except OSError:
            pass
    else:
        stage = tempfile.mkdtemp(prefix=f".build-{name}-", dir=cache_base)
        try:
            p = subprocess.run([*cmd, stage, *lib_args, src], capture_output=True, text=True,
                               env=benv, timeout=timeout + 60)
            stage_exe = os.path.join(stage, name)
            if not os.path.exists(stage_exe):
                shutil.rmtree(stage, ignore_errors=True)
                sys.exit(f"{os.path.basename(src)} did not build:\n{p.stderr[-3000:]}")
            try:
                os.replace(stage, entry_dir)
            except OSError:
                shutil.rmtree(stage, ignore_errors=True)
                if not os.path.isfile(exe):
                    raise
        except BaseException:
            shutil.rmtree(stage, ignore_errors=True)
            raise
        _prune_tool_cache(cache_base, name)
    if out is not None:
        os.makedirs(out, exist_ok=True)
        for fn in os.listdir(entry_dir):
            src_f = os.path.join(entry_dir, fn)
            dst_f = os.path.join(out, fn)
            if os.path.isfile(src_f) and os.path.abspath(dst_f) != os.path.abspath(src_f):
                shutil.copy2(src_f, dst_f)
        return os.path.join(out, name)
    return exe
