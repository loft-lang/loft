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

The tools a run builds (`cached_tool`) are kept in `tool_cache_base`: `<tool>-<digest>/` holds the program, the libraries it loads and
`MANIFEST`, the inputs the digest was taken over.  Equal inputs give an equal digest wherever
the checkout lies, so two checkouts on the same sources and compiler build a tool once.
"""
import argparse
import atexit
import concurrent.futures as cf
import contextlib
import ctypes
import glob
import hashlib
import os
import json
import re
import secrets
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import time
import tomllib

import tool_state

try:
    import fcntl
except ImportError:
    fcntl = None

STALE_SECONDS = 12 * 3600
WRAPPERS_KEEP = 4
DOT_LOFT_BINARY_KEEP = 8
CACHE_MIN_AGE_SECONDS = 600
TOOL_CACHE_MB = 20480
TOOL_IDLE_SECONDS = 24 * 3600
MANIFEST = "manifest.json"
SOURCE_EXTS = (".loft", ".c", ".h", ".toml")
# The `LOFT_*` variables that cannot change what a built tool is, so they stay out of its digest:
# those `src/cache.rs` `INERT_ENV` names inert for a parse, and this directory's own, with every
# `LOFT_LIL_*` (the compiler reads none).  Any other `LOFT_*` counts: an unlisted one costs a build, never a wrong tool.
INERT_CACHE_VARS = {
    "LOFT_NO_VERDICT_CACHE", "LOFT_NO_TOOL_CACHE", "LOFT_TOOL_CACHE", "LOFT_TOOL_CACHE_MB",
    "LOFT_NO_CACHE", "LOFT_NO_WARNINGS", "LOFT_KEEP_TMP", "LOFT_C_UNITS_JOBS",
    "LOFT_CGEN_TOOL_BUILD", "LOFT_SUITE_DIR", "LOFT_BUILD_TIMES",
    "LOFT_PER_FILE", "LOFT_TIMING", "LOFT_TIMING_LEDGER", "LOFT_TIMING_TEST", "LOFT_TIMEOUT",
    "LOFT_TIMEOUT_GRACE", "LOFT_MEMORY_LIMIT", "LOFT_PROGRAM_CACHE", "LOFT_STDLIB_CACHE",
    "LOFT_STDLIB_UNIT_DIR", "LOFT_NATIVE_CACHE_DIR", "LOFT_CACHE_MAX_MB", "LOFT_CACHE_TTL_HOURS",
    "LOFT_HOST_BIN", "LOFT_RUNNER_BIN", "LOFT_PASSES_BIN", "LOFT_SCOPE_BIN", "LOFT_SCOPE_DEFS",
    "LOFT_ELAB_TOOL_BUILD", "LOFT_UNIFIED_TOOL",
    "LOFT_NO_STEER", "LOFT_EXPLAIN", "LOFT_CHECK_TIMEOUT",
    "LOFT_ERRORS", "LOFT_TMPDIR", "LOFT_TMPFS_MIN_FREE_MB", "LOFT_SOURCE_DIR", "LOFT_TRACE_WARM",
}
# What the C compiler and the shim's archiver read from the environment.
CC_VARS = ("CC", "AR", "CPATH", "C_INCLUDE_PATH", "LIBRARY_PATH", "COMPILER_PATH", "GCC_EXEC_PREFIX")
# Read by the scripts, not by the compiler.
NOT_THE_COMPILERS = {"LOFT_NO_VERDICT_CACHE", "LOFT_NO_TOOL_CACHE", "LOFT_TOOL_CACHE", "LOFT_TOOL_CACHE_MB",
                     "LOFT_NO_CACHE", "LOFT_KEEP_TMP", "LOFT_CGEN_TOOL_BUILD", "LOFT_SUITE_DIR"}
_BUILD_LOCKS_GUARD = threading.Lock()
_BUILD_LOCKS = {}
_LOFT_ID_GUARD = threading.Lock()
_LOFT_ID_MEMO = {}
_CC_ID_MEMO = {}
_RUNTIME_DIGEST_MEMO = {}
_FILE_MEMO = {}
# The entry locks this process holds until it ends: the tools it may still run.
_HELD = {}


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


COMPILER_LIB_PKGS = (
    "loft_syntax",
    "loft_testkit",
    "loft_ir",
    "loft_opt",
    "loft_bgen",
    "loft_vm",
    "loft_cgen",
)


# What a compiler's stamp hashes (`build.rs` `source_stamp`).
STAMP_INPUTS = ("src", "default", "loft-ffi/src", "Cargo.toml", "Cargo.lock")


FNV_C = """#include <stddef.h>
unsigned long long fnv(const unsigned char *p, size_t n, unsigned long long h) {
  while (n--) { h ^= *p++; h *= 0x100000001b3ULL; }
  return h;
}
"""


def _fnv(root):
    """`f(bytes, h) -> h`, FNV-1a: through the C compiler, or in Python (hundreds of times slower)
    where there is none."""
    lib = os.path.join(own_cache_base(root), f"fnv-{hashlib.sha256(FNV_C.encode()).hexdigest()[:12]}.so")
    try:
        if not os.path.isfile(lib):
            os.makedirs(os.path.dirname(lib), exist_ok=True)
            tmp = f"{lib}.{os.getpid()}.tmp"
            subprocess.run(["cc", "-O2", "-shared", "-fPIC", "-x", "c", "-", "-o", tmp], input=FNV_C.encode(),
                           check=True, capture_output=True, timeout=60)
            os.replace(tmp, lib)
        f = ctypes.CDLL(lib).fnv
        f.argtypes, f.restype = (ctypes.c_char_p, ctypes.c_size_t, ctypes.c_ulonglong), ctypes.c_ulonglong
        return lambda data, h: f(data, len(data), h)
    except (OSError, subprocess.SubprocessError, AttributeError):
        def slow(data, h):
            for b in data:
                h = (h ^ b) * 0x100_0000_01B3 & 0xFFFF_FFFF_FFFF_FFFF
            return h
        return slow


def stamp_files(root):
    """The files a compiler's stamp is taken over, relative to `root`, in its order."""
    paths = []
    for top in STAMP_INPUTS:
        full = os.path.join(root, top)
        if os.path.isfile(full):
            paths.append(top)
        for dp, _, names in os.walk(full):
            paths += [os.path.relpath(os.path.join(dp, n), root) for n in names]
    return sorted(paths, key=lambda f: f.split(os.sep))  # the order of Rust's `Path`


def source_stamp(root):
    """The stamp a compiler built from the sources at `root` carries: `source_stamp` of
    `build.rs`.  It reads every source, so the answer is kept beside the sizes and times of the
    files it was taken over, and taken again when one moves."""
    root = os.path.abspath(root)
    paths = stamp_files(root)
    seen = hashlib.sha256()
    for path in paths:
        try:
            st = os.stat(os.path.join(root, path))
            seen.update(f"{path}\0{st.st_size}\0{st.st_mtime_ns}\n".encode())
        except OSError:
            seen.update(f"{path}\0gone\n".encode())
    memo = os.path.join(own_cache_base(root), "source-stamp")
    try:
        with open(memo, encoding="utf-8") as fh:
            key, _, stamp = fh.read().strip().partition(" ")
        if key == seen.hexdigest() and stamp:
            return stamp
    except OSError:
        pass
    fnv, h = _fnv(root), 0xCBF2_9CE4_8422_2325
    for path in paths:
        try:
            with open(os.path.join(root, path), "rb") as fh:
                body = fh.read()
            body = len(body).to_bytes(8, "little") + body
        except OSError:
            body = b""
        h = fnv(path.replace(os.sep, "/").encode() + body, h)
    stamp = f"{h:016x}"
    try:
        os.makedirs(os.path.dirname(memo), exist_ok=True)
        tmp = f"{memo}.{os.getpid()}.tmp"
        with open(tmp, "w", encoding="utf-8") as fh:
            fh.write(f"{seen.hexdigest()} {stamp}\n")
        os.replace(tmp, memo)
    except OSError:
        pass
    return stamp


GET_LOFT = "`scripts/lil_tools_fetch.py loft` fetches this tree's, or says to build it"


# The stamp of its sources in a compiler's identity.
STAMP = re.compile(r"^stamp:.*\|([0-9a-f]{16})/")


def loft_not_of_tree(root, loft):
    """Why `loft` is not the compiler of the tree at `root`, or None.  A binary carries a hash of
    the sources it was built from, so a copy, or a build of another checkout, is the tree's own
    exactly when that hash is the tree's (`source_stamp`).  Every loft-in-loft comparison reads
    the Rust side through this binary; a stale one makes the whole tree look broken
    (DEBUG_LOFT_IN_LOFT.md § First, the binary)."""
    loft = os.path.realpath(loft)
    if not os.path.isfile(loft):
        return f"no loft binary at {loft}: {GET_LOFT}"
    ident = loft_compiler_identity(root, loft)
    if not ident.startswith("stamp:"):
        return f"{loft} does not say which sources it was built from"
    if f"|{source_stamp(root)}/" not in ident:
        return f"{loft} was built from other sources than this tree's ({', '.join(STAMP_INPUTS)}): {GET_LOFT}"
    return None


def selfhost_lib_dirs(root):
    """All `.loft` module directories belonging to `selfhost` and extracted `@PLN242` compiler libraries."""
    root = os.path.abspath(root)
    dirs = [
        os.path.join(root, "selfhost", "src"),
        os.path.join(root, "selfhost", "crt", "src"),
    ]
    for pkg in COMPILER_LIB_PKGS:
        d = os.path.join(root, "lib", pkg, "src")
        if os.path.isdir(d):
            dirs.append(d)
    return tuple(dirs)


def transitive_loft_sources(root, src, libs=()):
    """Sorted absolute paths of `src` and every `.loft` module reachable through `use`."""
    root = os.path.abspath(root)
    search_dirs = []
    for d in (os.path.dirname(os.path.abspath(src)), *(os.path.abspath(x) for x in libs),
              *selfhost_lib_dirs(root)):
        if os.path.isdir(d) and d not in search_dirs:
            search_dirs.append(d)
    seen = {os.path.abspath(src)}
    queue = [os.path.abspath(src)]
    while queue:
        cur = queue.pop()
        try:
            uses = _file_facts(cur)[1]
        except OSError:
            continue
        for mod in uses:
            for d in search_dirs:
                cand = os.path.join(d, mod + ".loft")
                if cand not in seen and os.path.isfile(cand):
                    seen.add(cand)
                    queue.append(cand)
    return sorted(seen)


def loft_compiler_identity(root, loft):
    """Semantic identity of `loft` (format, target, features, `LOFT_BUILD_STAMP`/flags/debug),
    invariant across `.loft`-only commits (`BUILD_ID`) and non-semantic binary relinks."""
    loft_abs = os.path.abspath(loft)
    try:
        st = os.stat(loft_abs)
        sig_key = (loft_abs, st.st_size, st.st_mtime_ns)
    except OSError:
        return "missing"
    with _LOFT_ID_GUARD:
        hit = _LOFT_ID_MEMO.get(sig_key)
    if hit is not None:
        return hit
    bh = hashlib.sha256()
    _hash_file(bh, loft_abs)
    bin_sha = bh.hexdigest()
    cache_base = tool_cache_base(root)
    id_file = os.path.join(cache_base, f".loft-id-{bin_sha[:16]}")
    try:
        if os.path.isfile(id_file):
            val = open(id_file, encoding="utf-8").readline().strip()
            if val:
                with _LOFT_ID_GUARD:
                    _LOFT_ID_MEMO[sig_key] = val
                return val
    except OSError:
        pass
    ident = f"bin:{bin_sha}"
    real_cache = os.path.join(
        os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache"), "loft")
    try:
        with tempfile.TemporaryDirectory(prefix="loft-id-") as tmp:
            sub = os.path.join(tmp, "loft")
            os.makedirs(sub, exist_ok=True)
            if os.path.isdir(real_cache):
                for fn in os.listdir(real_cache):
                    if fn.startswith("stdlib-"):
                        try:
                            os.symlink(os.path.join(real_cache, fn), os.path.join(sub, fn))
                        except OSError:
                            pass
            probe = os.path.join(tmp, "m.loft")
            with open(probe, "w", encoding="utf-8") as fh:
                fh.write("fn main() {}\n")
            penv = {"PATH": os.environ.get("PATH", ""), "HOME": os.path.expanduser("~"),
                    "XDG_CACHE_HOME": tmp, "LOFT_NO_WARNINGS": "1"}
            for k in ("SYSTEMROOT", "TEMP", "TMP", "USERPROFILE"):
                if k in os.environ:
                    penv[k] = os.environ[k]
            r = subprocess.run([loft_abs, "--interpret", probe], env=penv,
                               capture_output=True, timeout=60)
            if r.returncode == 0 and os.path.isdir(sub):
                for fn in os.listdir(sub):
                    if fn.startswith("program-") and fn.endswith(".manifest"):
                        line = open(os.path.join(sub, fn), encoding="utf-8").readline().strip()
                        parts = line.removeprefix("sig ").split("|")
                        if line.startswith("sig ") and len(parts) >= 6:
                            ident = "stamp:" + "|".join([parts[0], *parts[3:]])
                        break
    except Exception:
        pass
    try:
        os.makedirs(cache_base, exist_ok=True)
        tmp_id = f"{id_file}.{os.getpid()}.tmp"
        with open(tmp_id, "w", encoding="utf-8") as fh:
            fh.write(ident + "\n")
        os.replace(tmp_id, id_file)
    except OSError:
        pass
    with _LOFT_ID_GUARD:
        _LOFT_ID_MEMO[sig_key] = ident
    return ident


def own_cache_base(root):
    """This checkout's own cache: what is keyed by its paths or pruned by its runs (the native
    cache, the verdicts, the `run_front` wrappers)."""
    return os.path.join(os.path.abspath(root), "target", "selfhost-tools")


def tool_cache_base(root):
    """Where built tools are kept: `LOFT_TOOL_CACHE`, else the checkout's own cache."""
    explicit = os.environ.get("LOFT_TOOL_CACHE")
    return os.path.abspath(explicit) if explicit else own_cache_base(root)


def _file_facts(path):
    """`(content sha256, names it uses, (mtime, size))` of a source, read again when either moves."""
    st = os.stat(path)
    sig = (st.st_mtime_ns, st.st_size)
    hit = _FILE_MEMO.get(path)
    if hit is None or hit[2] != sig:
        with open(path, "rb") as fh:
            data = fh.read()
        uses = USE_RE.findall(data.decode("utf-8", errors="replace")) if path.endswith(".loft") else []
        hit = (hashlib.sha256(data).hexdigest(), uses, sig)
        _FILE_MEMO[path] = hit
    return hit


def _tree_files(top):
    """The sources under `top` that a program using it can read: no build output (`native-auto`,
    which each checkout fills by what it ran, and dot directories) and no tests."""
    for dirpath, dirnames, filenames in os.walk(top):
        dirnames[:] = sorted(d for d in dirnames
                             if not d.startswith(".") and d not in ("__pycache__", "native-auto", "tests"))
        for fn in sorted(filenames):
            if fn.endswith(SOURCE_EXTS):
                yield os.path.join(dirpath, fn)


def stdlib_dir_of(loft):
    """The `default/` the binary `loft` reads: found from where the binary lies, whatever
    checkout runs it (`src/native_utils.rs` `project_root_for`).  `None` where it finds none."""
    d = os.path.dirname(os.path.realpath(loft))
    up = os.path.dirname(d)
    if os.path.basename(up) == "target" and os.path.basename(d) in ("release", "debug"):
        roots = [os.path.dirname(up)]
    elif os.path.basename(d) == "bin":
        share = os.path.join(up, "share", "loft")
        roots = [share if os.path.isdir(share) else up]
    else:
        roots = [d]
        while len(roots) < 6 and os.path.dirname(roots[-1]) != roots[-1]:
            roots.append(os.path.dirname(roots[-1]))
    for r in roots:
        if os.path.isdir(os.path.join(r, "default")):
            return os.path.join(r, "default")
    return None


def own_manifest(root, src):
    """The manifest of the tool whose package holds its program: it says where the libraries are."""
    parts = os.path.relpath(os.path.abspath(src), os.path.abspath(root)).split(os.sep)
    return [os.path.join(root, *parts[:2], "loft.toml")] if parts[0] == "tools" else []


def tool_inputs(root, loft, src, env, *, ship=False, libs=(), split_ship=False):
    """`(inputs, times)`: everything the build of `src` reads, by group, and the modification
    time of each file of it.  The C runtime is not a group: a compiler carries it, and its
    identity covers it.  A C compiler counts when one is named (`LOFT_CC`, `CC`); the system's
    own is recorded in `MANIFEST`, not counted: every version compiles the same program, and
    counting it would part this machine's tools from those built elsewhere.  No path of the checkout is in `inputs`, so equal sources answer
    alike wherever they lie; `times` tells whether a file was written while a build ran."""
    root = os.path.abspath(root)
    rel = lambda p: os.path.relpath(os.path.abspath(p), root).replace(os.sep, "/")
    times = {}

    def digest_of(files, base):
        out = {}
        for full in files:
            sha, _, times[full] = _file_facts(full)
            out[os.path.relpath(full, base).replace(os.sep, "/")] = sha
        return out

    options = {
        "source": rel(src), "ship": bool(ship), "split_ship": bool(split_ship),
        "libs": [rel(d) for d in libs],
        **{k: v for k, v in env.items()
           if (k.startswith("LOFT_") and not k.startswith("LOFT_LIL_") and k not in INERT_CACHE_VARS)
           or k in CC_VARS},
    }
    options.setdefault("LOFT_C_UNITS", "" if ship else "1")
    sources = transitive_loft_sources(root, src, libs)
    have = {os.path.splitext(os.path.basename(p))[0] for p in sources}
    packages, lost = {}, []
    wanted, looked = {u for p in sources for u in _file_facts(p)[1]} - have, set()
    while wanted - looked:
        name = min(wanted - looked)
        looked.add(name)
        pkg = os.path.join(root, "lib", name)
        if os.path.isfile(os.path.join(pkg, "loft.toml")):
            files = _tree_files(pkg)
            packages.update(digest_of(files, root))
            wanted |= {u for p in files if p.endswith(".loft") for u in _file_facts(p)[1]
                       if not os.path.isfile(os.path.join(pkg, "src", u + ".loft"))}
        else:
            lost.append(name)
    if lost:
        # A library found outside the sources read here: its content is not known, so the
        # tool is this checkout's alone.
        options["elsewhere"] = [root, *lost]
    std = stdlib_dir_of(loft) or os.path.join(root, "default")
    manifests = [m for m in (os.path.join(root, "selfhost", "loft.toml"),
                             *(os.path.join(root, "lib", p, "loft.toml") for p in COMPILER_LIB_PKGS),
                             *own_manifest(root, src))
                 if os.path.isfile(m)]
    inputs = {
        "loft binary": {"identity": loft_compiler_identity(root, loft)},
        "options": options,
        "default/": digest_of(_tree_files(std), std),
        "selfhost/crt": digest_of(_tree_files(os.path.join(root, "selfhost", "crt")), root),
        "selfhost and lib sources": {**digest_of([*manifests, *sources], root), **packages},
    }
    try:
        st = os.stat(loft)
        times[os.path.abspath(loft)] = (st.st_mtime_ns, st.st_size)
    except OSError:
        pass
    return inputs, times


def _cc_of(env):
    cc = env.get("LOFT_CC") or env.get("CC") or "cc"
    return _cc_identity(shutil.which(cc, path=env.get("PATH") or os.environ.get("PATH")) or cc)


def _digest_of(inputs):
    return hashlib.sha256(json.dumps(inputs, sort_keys=True).encode()).hexdigest()


def tool_digest(root, loft, src, env, *, ship=False, libs=(), split_ship=False):
    """The content digest of `tool_inputs`: what names a built tool."""
    return _digest_of(tool_inputs(root, loft, src, env, ship=ship, libs=libs, split_ship=split_ship)[0])


def _prune_dot_loft_cache(src_dir):
    """Bound `native-*` binaries in `<src_dir>/.loft/cache` (keeping `units/` intact)."""
    cdir = os.path.join(src_dir, ".loft", "cache")
    if not os.path.isdir(cdir):
        return
    now = time.time()
    bins = []
    try:
        for fn in os.listdir(cdir):
            if not fn.startswith("native-"):
                continue
            full = os.path.join(cdir, fn)
            if os.path.isfile(full) and not os.path.islink(full):
                bins.append((os.stat(full).st_mtime, full))
    except OSError:
        return
    bins.sort(reverse=True)
    for mtime, full in bins[DOT_LOFT_BINARY_KEEP:]:
        if now - mtime > CACHE_MIN_AGE_SECONDS:
            try:
                os.unlink(full)
            except OSError:
                pass


# `holds` parts them from fetched tools kept without the libraries they open.
GITHUB_BUILD = {"built by": {"GitHub": "loft-lang/loft", "holds": "program and libraries"}}


# The three stages a program passes on the loft side, in order; together they are the `runner`.
STAGES = ("lil_elab", "lil_middle", "lil_vm")


def tools():
    """The tools by name: each `tools/<name>/` with a `scripts.toml`, the file only these scripts
    read.  `source`, the program to build, is `[library] entry` of its `loft.toml`; `tier` of
    `scripts.toml`, `semantics` or `ship`, is what GitHub offers (a build here is the semantics
    one, ready sooner, unless the variable `tier_switch` names a tier);
    `artifact` and `in_artifact`, where the loft-in-loft workflow keeps it."""
    root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    if root in _TOOLS:
        return _TOOLS[root]
    out = {}
    for ours in sorted(glob.glob(os.path.join(root, "tools", "*", "scripts.toml"))):
        home = os.path.dirname(ours)
        name, path = os.path.basename(home), os.path.join(home, "loft.toml")
        with open(ours, "rb") as fh:
            row = tomllib.load(fh)
        with open(path, "rb") as fh:
            about = tomllib.load(fh)
        wrong = sorted(set(row) - {"tier"})
        tier = row.get("tier")
        src = os.path.normpath(os.path.join(home, about.get("library", {}).get("entry", "")))
        if wrong:
            sys.exit(f"{ours}: it has no key {wrong[0]}: it takes tier")
        if tier not in ("semantics", "ship"):
            sys.exit(f"{ours}: tier is {tier!r}: it is semantics or ship")
        if about["package"]["name"] != name:
            sys.exit(f"{path}: the directory and the package share one name")
        if not os.path.isfile(src):
            sys.exit(f"{path}: entry names no file: {src}")
        stage = name in STAGES
        out[name] = {
            "source": os.path.relpath(src, root).replace(os.sep, "/"), "tier": tier,
            "tier_switch": "LOFT_LIL_STAGE_TOOL_BUILD" if stage else f"LOFT_{name.upper()}_TOOL_BUILD",
            "artifact": f"lil-bin-{name}",
            "in_artifact": f"stages/{name}" if stage else "."}
    _TOOLS[root] = out
    return out


def workflow_builds():
    """What the loft-in-loft workflow builds, each on a machine of its own: the parts of the
    loft-written compiler, whose programs lie in `selfhost/`; no check runs the other tools."""
    return [n for n, t in tools().items() if t["source"].startswith("selfhost/")]


def build_tool(root, loft, name, env, *, out=None, timeout=3600):
    """The check tool `name`, as `cached_tool` gives it."""
    src, tenv, opts = tool_spec(root, name, env)
    return cached_tool(root, loft, src, tenv, timeout=timeout, out=out, **opts)


def tool_name(root, src):
    """What the build of `src` is called: the tool's name, or the program's own."""
    here = os.path.relpath(os.path.abspath(src), os.path.abspath(root)).replace(os.sep, "/")
    return next((n for n, t in tools().items() if t["source"] == here),
                os.path.splitext(os.path.basename(src))[0])


def _check_tool(root, src):
    """The row of `src` in `tools`, or `None` for any other program."""
    row = tools().get(tool_name(root, src))
    here = os.path.relpath(os.path.abspath(src), os.path.abspath(root)).replace(os.sep, "/")
    return row if row and row["source"] == here else None


def github_off():
    """Why no tool built on GitHub is taken, or None: `LOFT_LIL_TOOLS=local`, and CI, whose own
    builds are what GitHub keeps."""
    asked = os.environ.get("LOFT_LIL_TOOLS") or "github"
    if asked not in ("github", "local"):
        sys.exit(f"LOFT_LIL_TOOLS={asked}: it is `github` (the default) or `local`")
    if asked == "local":
        return "LOFT_LIL_TOOLS=local"
    return "CI builds its own" if os.environ.get("CI") else None


def add_tools_flag(ap):
    """`--local-tools` for a script that runs the check tools: `LOFT_LIL_TOOLS=local`."""
    class Local(argparse.Action):
        def __call__(self, parser, ns, values, option=None):
            os.environ["LOFT_LIL_TOOLS"] = "local"
    ap.add_argument("--local-tools", action=Local, nargs=0,
                    help="build the check tools here, never take GitHub's (LOFT_LIL_TOOLS=local)")


class _Variant:
    """One build that serves as the tool asked for: its inputs and where it is kept."""

    def __init__(self, root, loft, src, env, ship, split_ship, libs, timeout, fetched=False):
        self.name = tool_name(root, src)
        self.env = _build_env(root, loft, env, ship=ship, split_ship=split_ship, timeout=timeout)
        self.times_asked = bool(env.get("LOFT_BUILD_TIMES"))
        self.look = lambda: tool_inputs(root, loft, src, self.env, ship=ship, libs=libs, split_ship=split_ship)
        self.base, self.ship, self.fetched = tool_cache_base(root), ship, fetched
        self.again()

    def again(self):
        self.inputs, self.times = self.look()
        if self.fetched:
            self.inputs = {**self.inputs, **GITHUB_BUILD}
        self.entry = f"{self.name}-{_digest_of(self.inputs)[:16]}"
        self.dir = os.path.join(self.base, self.entry)
        self.exe = os.path.join(self.dir, self.name + (".exe" if os.name == "nt" else ""))
        self.lock = os.path.join(self.base, f".lock-{self.entry}")


def _variants(root, loft, src, env, ship, split_ship, libs, timeout=1800):
    """The builds that serve as the tool `src`, the one a build here makes first.  Where the
    tier's switch asks for nothing, a check tool of the shipped tier serves too: it answers the
    same, faster.  GitHub's builds are kept under keys of their own, never as a local one."""
    tiers = [(ship, split_ship)]
    row = _check_tool(root, src)
    if row is not None and not ship and not os.environ.get(row["tier_switch"]):
        tiers.append((True, True))
    make = lambda fetched: [_Variant(root, loft, src, env, *tier, libs, timeout, fetched) for tier in tiers]
    return make(False) + (make(True) if row is not None and not github_off() else [])


def local_builds(root, loft, name):
    """`(entry, program)` of the check tool `name` built here, for each tier: whether it is there
    or not.  The entry `<tool>-<key>` is also the name GitHub's `tools` pre-release offers it by."""
    src, env, opts = tool_spec(root, name, {})
    both = [_Variant(root, loft, src, env, ship, ship, opts["libs"], 1800) for ship in (False, True)]
    return [(v.entry, v.exe) for v in both]


_USED_GUARD = threading.RLock()
_TOOLS = {}
_USED = {}
_USERS = [0]
_GITHUB = {}
_GITHUB_GUARD = threading.Lock()
_OFFERED = {"allowed": False, "tools": set()}
_OFFERED_GUARD = threading.Lock()
# Set by a script whose standard error is a program's own (`lil_loft.py`).
QUIET = False
_TOLD = set()


def _say(line):
    if not QUIET:
        print(line, file=sys.stderr, flush=True)


@contextlib.contextmanager
def tools_in_use():
    """Around the calls that take a run's check tools: when the last ends, one line says where
    each came from."""
    with _USED_GUARD:
        _USERS[0] += 1
    try:
        yield
    finally:
        with _USED_GUARD:
            _USERS[0] -= 1
            if not _USERS[0] and _USED:
                by = {}
                for name, how in sorted(_USED.items()):
                    by.setdefault(how, []).append(name)
                _say("check tools: " + "; ".join(f"{', '.join(n)} {how}" for how, n in by.items()))
                _USED.clear()


def _used(name, how):
    with _USED_GUARD:
        if (name, how) not in _TOLD:
            _TOLD.add((name, how))
            _USED[name] = how


def _fetcher(root):
    """`scripts/lil_tools_fetch.py` of the checkout, or `None` where it has none."""
    d = os.path.join(root, "scripts")
    sys.path.insert(0, d)
    try:
        import lil_tools_fetch
        return lil_tools_fetch
    except ImportError:
        return None
    finally:
        sys.path.remove(d)


OFFERED_LOFT_NOTE = ("where the compiler was edited, a check first asks the loft GitHub offers for the commit "
                     "you started from (DEBUG_LOFT_IN_LOFT.md § Where the check's tools come from)")


def allow_offered_loft():
    """Called by a script that compares the edited loft with the check tools: in a checkout whose
    compiler was edited they may be built by the loft GitHub offers (`offered_loft.find`)."""
    _OFFERED["allowed"] = True


def offered_loft_used():
    """`(tools, loft, commit)`: the tools of this run that the offered loft built, or `None`."""
    return (sorted(_OFFERED["tools"]), *_OFFERED["found"]) if _OFFERED["tools"] else None


def _offered_loft(root, loft):
    """`(loft, commit)` of the loft that builds the tools in place of the edited `loft`, or `None`;
    looked for once, and why not is said."""
    if not _OFFERED["allowed"]:
        return None
    import offered_loft
    with _OFFERED_GUARD:
        if "found" not in _OFFERED:
            try:
                _OFFERED["found"] = offered_loft.find(root, loft)
            except (offered_loft.Refused, OSError, subprocess.SubprocessError) as e:
                _OFFERED["found"] = None
                _say(f"check tools: your loft builds them, the offered one does not serve: {e}")
        return _OFFERED["found"]


def from_github(root, loft, src, env, libs, ready, by=None):
    """The check tool `src` as GitHub has it, put in the tool cache: `(its directory, where it
    came from)`, or `(None, why not)`.  `ready` are the builds that serve (`_variants`).  First
    the `tools` pre-release, which offers a build by its key, then what the loft-in-loft workflow
    kept.  The workflow's builds are looked up once per process, and a GitHub that does not
    answer is not asked again; neither holds a run up for long (`lil_tools_fetch.LOOKUP_SECONDS`)."""
    name, gh = tool_name(root, src), _fetcher(root)
    if gh is None:
        return None, "the checkout has no scripts/lil_tools_fetch.py"
    kept = {v.ship: v for v in ready if v.fetched}
    ci_ship = _check_tool(root, src)["tier"] == "ship"
    why = ""
    try:
        if "unreachable" in _GITHUB:
            raise gh.Refused(_GITHUB["unreachable"])
        for v in ready:
            if v.fetched:
                continue
            with tempfile.TemporaryDirectory(prefix="loft-tool-get-") as tmp:
                try:
                    if gh.offered(v.entry, os.path.join(tmp, name)):
                        _place(kept[v.ship], tmp, f"GitHub's tools pre-release, {v.entry}", "")
                        return kept[v.ship].dir, "fetched from GitHub's tools pre-release"
                except gh.Unreachable as e:
                    _GITHUB["unreachable"] = str(e)
                    raise
                except gh.Refused as e:
                    why = f"{e}; "
        want = kept.get(ci_ship)
        if by:
            raise gh.Refused(f"the tools pre-release offers no {name} of these sources by the loft of {by[:10]}")
        if want is None:
            raise gh.Refused("GitHub has no build of the tier asked for")
        extra = [k for k in sorted(want.inputs["options"]) if k.startswith("LOFT_") or k in CC_VARS]
        extra = [k for k in extra if k not in ("LOFT_C_UNITS", "LOFT_C_SPLIT_SHIP")]
        if extra:
            raise gh.Refused(f"{', '.join(extra)} is set, and GitHub builds without")
        with _GITHUB_GUARD:
            if "found" not in _GITHUB:
                try:
                    _GITHUB["found"] = gh.look(root, loft)
                except gh.Refused as e:
                    _GITHUB["found"] = str(e)
            found = _GITHUB["found"]
            if isinstance(found, str) or found[name].why:
                raise gh.Refused(found if isinstance(found, str) else found[name].why)
            _place(want, gh.fetch(root, name, found[name], want.inputs), f"GitHub run {found[name].run}",
                   found[name].sha[:10])
        return want.dir, f"fetched, built on GitHub from {found[name].sha[:10]}"
    except (gh.Refused, OSError, subprocess.SubprocessError) as e:
        return None, why + str(e)


def wanted(root, loft, name, env):
    """The entries that serve as the check tool `name`, the one a check builds first."""
    src, env, opts = tool_spec(root, name, env)
    return [v.entry for v in _variants(root, loft, src, env, **opts) if not v.fetched]


def fetch_tool(root, loft, name, env):
    """`from_github` for the check tool `name`, then for the one the offered loft builds."""
    src, env, opts = tool_spec(root, name, env)
    got = from_github(root, loft, src, env, opts["libs"], _variants(root, loft, src, env, **opts))
    if got[0] is None and (offered := _offered_loft(root, loft)):
        base, by = offered
        at = is_tool_cached(root, base, src, env, **opts)
        return (os.path.dirname(at), f"ready here, by the loft of {by[:10]}") if at else from_github(
            root, base, src, env, opts["libs"], _variants(root, base, src, env, **opts), by)
    return got


def _runnable(exe):
    return os.path.isfile(exe) and os.access(exe, os.X_OK)


def _open_lock(path, shared, wait=True):
    """The lock file `path`, locked shared or alone; `None` when it is taken and `wait` is false.
    A lock file its pruner removed meanwhile is left for the one that took its place."""
    while True:
        fh = open(path, "a+", encoding="utf-8")
        if fcntl is None:
            return fh
        try:
            fcntl.flock(fh.fileno(), (fcntl.LOCK_SH if shared else fcntl.LOCK_EX) | (0 if wait else fcntl.LOCK_NB))
            if os.fstat(fh.fileno()).st_ino == os.stat(path).st_ino:
                return fh
        except BlockingIOError:
            fh.close()
            return None
        except FileNotFoundError:
            pass
        fh.close()


def _hold_tool(lock_path, entry_dir, exe, wait=True):
    """Is the entry's tool built?  Then hold it until this process ends, so that no checkout's
    pruning removes it under a run.  With `wait`, waits for the build in progress, naming it."""
    if lock_path in _HELD and _runnable(exe):
        return True
    if not wait and not _runnable(exe):
        return False
    fh = _open_lock(lock_path, shared=True, wait=False)
    if fh is None:
        with open(lock_path, encoding="utf-8") as who:
            _say(f"waiting for {os.path.basename(entry_dir)}, being built by {who.read().strip() or 'another run'}")
        fh = _open_lock(lock_path, shared=True)
    if not _runnable(exe):
        fh.close()
        return False
    try:
        os.utime(entry_dir, None)
    except OSError:
        pass
    _HELD[lock_path] = fh
    return True


def _running_under(base):
    """The entries of `base` a program runs from now (Linux), for the runs that hold no lock."""
    out = set()
    prefix = os.path.realpath(base) + os.sep
    try:
        pids = [p for p in os.listdir("/proc") if p.isdigit()]
    except OSError:
        return out
    for pid in pids:
        try:
            exe = os.readlink(f"/proc/{pid}/exe")
        except OSError:
            continue
        if exe.startswith(prefix):
            out.add(exe[len(prefix):].split(os.sep)[0])
    return out


def _prune_tool_cache(base, keep_mb=None):
    """Bring the tools under `base` to `keep_mb` (`LOFT_TOOL_CACHE_MB`), the longest unused
    first.  A tool used within `TOOL_IDLE_SECONDS`, held by a run or running stays, whatever the
    total; so does everything not a tool."""
    if keep_mb is None:
        keep_mb = int(os.environ.get("LOFT_TOOL_CACHE_MB") or TOOL_CACHE_MB)
    now = time.time()
    entries = []
    try:
        names = os.listdir(base)
    except OSError:
        return
    for entry in names:
        full = os.path.join(base, entry)
        try:
            age = now - os.stat(full).st_mtime
            if entry.startswith((".build-", ".gone-")):
                if age > STALE_SECONDS:
                    shutil.rmtree(full, ignore_errors=True)
            elif entry.startswith(".loft-id-"):
                if age > STALE_SECONDS:
                    os.unlink(full)
            elif re.fullmatch(r"\.lock-.+-[0-9a-f]{16}", entry):
                if age > STALE_SECONDS and not os.path.isdir(os.path.join(base, entry[len(".lock-"):])):
                    fh = _open_lock(full, shared=False, wait=False)
                    if fh is not None:
                        os.unlink(full)
                        fh.close()
            elif re.fullmatch(r".+-[0-9a-f]{16}", entry) and not entry.startswith("run_front-") \
                    and os.path.isdir(full) and not os.path.islink(full):
                size = sum(os.lstat(os.path.join(dp, f)).st_size for dp, _, fs in os.walk(full) for f in fs)
                entries.append((age, size, entry))
        except OSError:
            pass
    total = sum(size for _, size, _ in entries)
    entries.sort(reverse=True)
    running = None
    for age, size, entry in entries:
        if total <= keep_mb << 20 or age <= TOOL_IDLE_SECONDS:
            return
        running = _running_under(base) if running is None else running
        if entry in running:
            continue
        lock_path = os.path.join(base, f".lock-{entry}")
        full = os.path.join(base, entry)
        fh = _open_lock(lock_path, shared=False, wait=False)
        if fh is None:
            continue
        try:
            # Read again under the lock: a run may have taken the tool and ended since.
            if time.time() - os.stat(full).st_mtime > TOOL_IDLE_SECONDS:
                gone = os.path.join(base, f".gone-{entry}-{os.getpid()}")
                os.rename(full, gone)
                os.unlink(lock_path)
                shutil.rmtree(gone, ignore_errors=True)
                total -= size
        except OSError:
            pass
        finally:
            fh.close()


def _prune_wrappers(base):
    """Keep the newest `WRAPPERS_KEEP` `run_front` wrappers."""
    now = time.time()
    try:
        dirs = [os.path.join(base, e) for e in os.listdir(base) if e.startswith("run_front-")]
        aged = sorted(((now - os.stat(d).st_mtime, d) for d in dirs if os.path.isdir(d)))
    except OSError:
        return
    for age, d in aged[WRAPPERS_KEEP:]:
        if age > CACHE_MIN_AGE_SECONDS:
            shutil.rmtree(d, ignore_errors=True)


def _entry_lock(lock_path):
    with _BUILD_LOCKS_GUARD:
        tlk = _BUILD_LOCKS.get(lock_path)
        if tlk is None:
            tlk = threading.Lock()
            _BUILD_LOCKS[lock_path] = tlk
    return tlk


def _format_build_err(stderr):
    lines = stderr.splitlines()
    errs = []
    keep = 0
    for ln in lines:
        if ln.startswith("error"):
            keep = 5
        if keep > 0:
            errs.append(ln)
            keep -= 1
    if errs:
        return "\n".join(errs[-120:])
    return stderr[-3000:]


def shared_native_cache_dir(root, env=None):
    """This checkout's C-build cache directory (`LOFT_NATIVE_CACHE_DIR`,
    `c_driver::shared_cache`), bounded by use (`scripts/native_cache_prune.py`): a complete run
    removes what it did not use, so no other checkout's builds may lie in it."""
    src_env = os.environ if env is None else env
    explicit = src_env.get("LOFT_NATIVE_CACHE_DIR") or os.environ.get("LOFT_NATIVE_CACHE_DIR")
    if explicit:
        return os.path.abspath(explicit)
    return os.path.join(own_cache_base(root), "native-cache")


def shared_stdlib_unit_dir(root, loft, env=None):
    """Shared compiled-stdlib C unit directory (`LOFT_STDLIB_UNIT_DIR`, `platform_process.rs`)."""
    src_env = os.environ if env is None else env
    explicit = src_env.get("LOFT_STDLIB_UNIT_DIR") or os.environ.get("LOFT_STDLIB_UNIT_DIR")
    if explicit:
        return os.path.abspath(explicit)
    loft_dir = os.path.dirname(os.path.abspath(loft))
    if os.path.basename(os.path.dirname(loft_dir)) == "target":
        return os.path.join(loft_dir, "stdlib-units")
    return os.path.join(own_cache_base(root), "stdlib-units")


def shared_native_env(root, loft, env):
    """Return `env` augmented with `LOFT_NATIVE_CACHE_DIR` and `LOFT_STDLIB_UNIT_DIR` when unset."""
    out = dict(env)
    if not out.get("LOFT_NATIVE_CACHE_DIR"):
        out["LOFT_NATIVE_CACHE_DIR"] = shared_native_cache_dir(root, out)
    if not out.get("LOFT_STDLIB_UNIT_DIR"):
        out["LOFT_STDLIB_UNIT_DIR"] = shared_stdlib_unit_dir(root, loft, out)
    return out


def note_native_cache_use(cache_dir, rel_name):
    """Append `rel_name` to `<cache_dir>/used-keys` (`c_driver::note_used`)."""
    try:
        os.makedirs(cache_dir, mode=0o700, exist_ok=True)
        line = (rel_name.replace("\\", "/") + "\n").encode("utf-8")
        fd = os.open(os.path.join(cache_dir, "used-keys"), os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
        try:
            os.write(fd, line)
        finally:
            os.close(fd)
    except OSError:
        pass


def _cc_identity(cc):
    with _LOFT_ID_GUARD:
        hit = _CC_ID_MEMO.get(cc)
    if hit is not None:
        return hit
    ident = cc
    try:
        p = subprocess.run([cc, "--version"], capture_output=True, text=True, errors="replace", timeout=15)
        if p.returncode == 0 and p.stdout:
            ident = p.stdout.splitlines()[0].strip() or cc
    except Exception:
        pass
    with _LOFT_ID_GUARD:
        _CC_ID_MEMO[cc] = ident
    return ident


def _runtime_headers_digest(runtime_dir):
    rdir = os.path.abspath(runtime_dir)
    with _LOFT_ID_GUARD:
        hit = _RUNTIME_DIGEST_MEMO.get(rdir)
    if hit is not None:
        return hit
    h = hashlib.sha256()
    if os.path.isdir(rdir):
        for fn in sorted(os.listdir(rdir)):
            if fn.endswith((".h", ".c")):
                full = os.path.join(rdir, fn)
                if os.path.isfile(full):
                    h.update(fn.encode("utf-8"))
                    h.update(b"\0")
                    _hash_file(h, full)
    dig = h.digest()
    with _LOFT_ID_GUARD:
        _RUNTIME_DIGEST_MEMO[rdir] = dig
    return dig


# The runtime checks a run asks for, each a build of the C with it (`c_driver.rs::cc_flags`): on
# for `1` or `true`, or for any value.
C_CHECKS = (
    ("LOFT_POISON", False), ("LOFT_POISON_CLAIM", False), ("LOFT_STRICT_STORES", False),
    ("LOFT_DOUBLE_FREE", True), ("LOFT_KEYED_VERIFY", False), ("LOFT_COPY_CHECK", False),
    ("LOFT_LEAK_SITES", True),
)


def emitted_c_flags(env):
    """The C compiler's flags for a program run under `env`: a checked build names its frames too,
    so a report says which function it is about."""
    asked = [f"-D{name}" for name, any_value in C_CHECKS
             if name in env and (any_value or env[name].lower() in ("1", "true"))]
    return ("-O3" if env.get("LOFT_SHIP") else "-O1", "-std=c11", *asked, *(["-DLOFT_CALL_CHAIN"] if asked else []))


def emitted_c_key(c_bytes, runtime_dir, cc="cc", flags=("-O1", "-std=c11"), libs=("-lm", "-lpthread", "-ldl")):
    """16-hex-char build key over emitted C bytes, C runtime headers, compiler identity, and flags
    (mirroring `src/c_driver.rs::build_key`)."""
    h = hashlib.sha256()
    h.update(c_bytes)
    h.update(cc.encode("utf-8"))
    h.update(b"\0")
    h.update(_cc_identity(cc).encode("utf-8"))
    h.update(b"\0")
    h.update(_runtime_headers_digest(runtime_dir))
    for f in flags:
        h.update(f.encode("utf-8"))
        h.update(b"\0")
    for l in libs:
        h.update(l.encode("utf-8"))
        h.update(b"\0")
    return h.digest()[:8].hex()


def compile_emitted_c(root, c_path, runtime_dir, env, timeout, *,
                      cc=None, flags=None, libs=("-lm", "-lpthread", "-ldl"), cwd=None):
    """Compile `c_path` or serve a cached binary from `LOFT_NATIVE_CACHE_DIR` keyed by emitted-C hash.

    Returns `(returncode, binary_path, stderr, c_key)`, recording `native-c-<c_key>` in
    `<cache_dir>/used-keys` so `scripts/native_cache_prune.py` retains what the run used.
    """
    cc_prog = cc or env.get("LOFT_CC") or env.get("CC") or "cc"
    flags = flags or emitted_c_flags(env)
    with open(c_path, "rb") as fh:
        c_bytes = fh.read()
    unit_links = extract_unit_link_inputs(c_bytes, root=root, runtime_dir=runtime_dir, env=env)
    c_key = emitted_c_key(c_bytes, runtime_dir, cc_prog, flags, (*libs, *unit_links))
    cache_dir = shared_native_cache_dir(root, env)
    exe_suffix = ".exe" if os.name == "nt" else ""
    rel_name = f"native-c-{c_key}{exe_suffix}"
    cached = os.path.join(cache_dir, rel_name)
    no_cache = bool(env.get("LOFT_NO_CACHE") or env.get("LOFT_NATIVE_NO_CACHE"))
    if not no_cache and os.path.isfile(cached) and os.access(cached, os.X_OK):
        note_native_cache_use(cache_dir, rel_name)
        return 0, cached, "", c_key
    with _entry_lock(cached):
        if not no_cache and os.path.isfile(cached) and os.access(cached, os.X_OK):
            note_native_cache_use(cache_dir, rel_name)
            return 0, cached, "", c_key
        os.makedirs(cache_dir, mode=0o700, exist_ok=True)
        if os.name != "nt":
            try:
                os.chmod(cache_dir, 0o700)
            except OSError:
                pass
        tmp_exe = os.path.join(cache_dir, f".{rel_name}.{os.getpid()}.{threading.get_ident()}.tmp")
        split_dir = None
        try:
            if c_bytes.startswith(b"/*@LOFT_UNIT "):
                split_dir = tempfile.mkdtemp(prefix=".split-c-", dir=cache_dir)
                objs = []
                parts = c_bytes.decode("utf-8", errors="replace").split("/*@LOFT_UNIT ")
                for idx_u, part in enumerate(parts):
                    if not part:
                        continue
                    head, _, body = part.partition("*/\n")
                    role = head.strip()
                    define = "-DLOFT_SPLIT_OWN" if role in ("shared", "runtime") else "-DLOFT_SPLIT_USE"
                    uc = os.path.join(split_dir, f"u_{idx_u}.c")
                    uo = os.path.join(split_dir, f"u_{idx_u}.o")
                    with open(uc, "w", encoding="utf-8") as ufh:
                        ufh.write(body)
                    pc = subprocess.run(
                        [cc_prog, *flags, define, f"-I{runtime_dir}", "-c", uc, "-o", uo],
                        capture_output=True, text=True, errors="replace", env=env, timeout=timeout, cwd=cwd,
                    )
                    if pc.returncode != 0:
                        p = pc
                        break
                    objs.append(uo)
                else:
                    unit_links = extract_unit_link_inputs(c_bytes, root=root, runtime_dir=runtime_dir, env=env)
                    p = subprocess.run(
                        [cc_prog, *flags, *objs, *unit_links, *libs, "-o", tmp_exe],
                        capture_output=True, text=True, errors="replace", env=env, timeout=timeout, cwd=cwd,
                    )
            else:
                unit_links = extract_unit_link_inputs(c_bytes, root=root, runtime_dir=runtime_dir, env=env)
                p = subprocess.run(
                    [cc_prog, *flags, f"-I{runtime_dir}", c_path, *unit_links, *libs, "-o", tmp_exe],
                    capture_output=True, text=True, errors="replace", env=env, timeout=timeout, cwd=cwd,
                )
        except subprocess.TimeoutExpired:
            if split_dir:
                shutil.rmtree(split_dir, ignore_errors=True)
            try:
                os.unlink(tmp_exe)
            except OSError:
                pass
            return -9, "", "timeout", c_key
        finally:
            if split_dir:
                shutil.rmtree(split_dir, ignore_errors=True)
        if p.returncode != 0 or not os.path.isfile(tmp_exe):
            try:
                os.unlink(tmp_exe)
            except OSError:
                pass
            return (p.returncode or 1), "", p.stderr, c_key
        if no_cache:
            return 0, tmp_exe, p.stderr, c_key
        try:
            os.replace(tmp_exe, cached)
        except OSError:
            try:
                os.unlink(tmp_exe)
            except OSError:
                pass
            if not os.path.isfile(cached):
                raise
        note_native_cache_use(cache_dir, rel_name)
        return 0, cached, p.stderr, c_key


def prune_shared_native_cache(root, env=None):
    """Prune entries in `shared_native_cache_dir` not listed in `used-keys` after a complete run."""
    cdir = shared_native_cache_dir(root, env)
    prune_script = os.path.join(os.path.abspath(root), "scripts", "native_cache_prune.py")
    if os.path.isdir(cdir) and os.path.isfile(os.path.join(cdir, "used-keys")) and os.path.isfile(prune_script):
        subprocess.run([sys.executable, prune_script, cdir], check=False)


def _build_env(root, loft, env, *, ship=False, split_ship=False, timeout=1800):
    """The environment a tool is built in, the one its digest is taken over."""
    benv = shared_native_env(root, loft, dict(env, LOFT_TIMEOUT=str(timeout)))
    if "PATH" not in benv and "PATH" in os.environ:
        benv["PATH"] = os.environ["PATH"]
    # The per-file state names each unit by every `LOFT_*` variable the compiler does not know to
    # be inert (`cache::INERT_ENV`), so a build is given none that cannot change it, and the ones
    # it needs always alike: else an edit builds every file again.
    for k in [k for k in benv if k.startswith("LOFT_LIL_") or k in NOT_THE_COMPILERS]:
        del benv[k]
    benv["LOFT_BUILD_TIMES"] = "1"
    benv["LOFT_C_UNITS_JOBS"] = "4"
    if split_ship:
        benv["LOFT_C_SPLIT_SHIP"] = "1"
    if not ship:
        benv.setdefault("LOFT_C_UNITS", "1")
    return benv


def _write_manifest(entry_dir, name, inputs, commit, origin, cc, seconds):
    with open(os.path.join(entry_dir, MANIFEST), "w", encoding="utf-8") as fh:
        json.dump({"tool": name, "digest": _digest_of(inputs), "origin": origin, "commit": commit,
                   "built": time.strftime("%Y-%m-%d %H:%M"), "seconds": seconds, "C compiler": cc,
                   "inputs": inputs}, fh, indent=1)


def _git_commit(root):
    try:
        p = subprocess.run(["git", "-C", root, "rev-parse", "--short=10", "HEAD"], capture_output=True,
                           text=True, timeout=15)
        return p.stdout.strip()
    except (OSError, subprocess.SubprocessError):
        return ""


def _place(want, from_dir, origin, commit):
    """Put the tool in `from_dir` where `want` is looked for, held for this process."""
    os.makedirs(want.base, exist_ok=True)
    with _entry_lock(want.lock):
        if _hold_tool(want.lock, want.dir, want.exe):
            return
        lock_fh = _open_lock(want.lock, shared=False)
        stage = tempfile.mkdtemp(prefix=f".build-{want.name}-", dir=want.base)
        try:
            if not _runnable(want.exe):
                shutil.copytree(from_dir, stage, dirs_exist_ok=True)
                _write_manifest(stage, want.name, want.inputs, commit, origin, "", 0)
                shutil.rmtree(want.dir, ignore_errors=True)
                os.replace(stage, want.dir)
        finally:
            shutil.rmtree(stage, ignore_errors=True)
            lock_fh.close()
        _hold_tool(want.lock, want.dir, want.exe)
    _prune_tool_cache(want.base)


def cached_tool(root, loft, src, env, *, ship=False, libs=(), split_ship=False, timeout=1800, out=None, by=None):
    """The program `src` built with `loft --native-c`: taken from `tool_cache_base` where one
    was built from the same inputs; for a check tool (`tools`) then from GitHub, where that has
    a build from the same inputs (`from_github`); else built here.  Two runs that want
    the same tool at once build it once, the second waiting for the first.  Where the script
    allows it, the loft GitHub offers for the commit `by` takes the place of an edited `loft`."""
    root = os.path.abspath(root)
    if not os.path.isfile(loft):
        sys.exit(loft_not_of_tree(root, loft))
    name = tool_name(root, src)
    bin_name = name + (".exe" if os.name == "nt" else "")
    if os.environ.get("LOFT_NO_TOOL_CACHE"):
        dest = out or run_dir(f"loft-tool-{name}-")
        os.makedirs(dest, exist_ok=True)
        benv = _build_env(root, loft, env, ship=ship, split_ship=split_ship, timeout=timeout)
        return _build_tool(loft, src, name, benv, dest, ship, libs, timeout)
    checks = _check_tool(root, src) is not None
    with tools_in_use() if checks else contextlib.nullcontext():
        ready = _variants(root, loft, src, env, ship, split_ship, libs, timeout)
        entry_dir = next((v.dir for v in ready if _hold_tool(v.lock, v.dir, v.exe, wait=False)), None)
        how = "ready here"
        if entry_dir is None and any(v.fetched for v in ready):
            entry_dir, how = from_github(root, loft, src, env, libs, ready, by)
        if entry_dir is None and by is None and (offered := _offered_loft(root, loft)):
            try:
                exe = cached_tool(root, offered[0], src, env, ship=ship, libs=libs, split_ship=split_ship,
                                  timeout=timeout, out=out, by=offered[1])
                _OFFERED["tools"].add(name)
                return exe
            except SystemExit as e:
                _say(f"check tools: {name} does not build with the loft of {offered[1][:10]}, your loft builds it:\n{e}")
        if entry_dir is None:
            with _USED_GUARD:
                if any(v.fetched for v in ready) and how not in _TOLD:
                    _TOLD.add(how)
                    _say(f"check tools: {name} is built here: {how}")
            entry_dir, how = _build_here(root, loft, src, ready[0], libs, timeout)
        _prune_dot_loft_cache(os.path.dirname(os.path.abspath(src)))
        if checks:
            _used(name, how + (f", by the loft of {by[:10]}" if by else ""))
    if out is not None:
        os.makedirs(out, exist_ok=True)
        for fn in os.listdir(entry_dir):
            src_f = os.path.join(entry_dir, fn)
            dst_f = os.path.join(out, fn)
            if os.path.isfile(src_f) and os.path.abspath(dst_f) != os.path.abspath(src_f):
                shutil.copy2(src_f, dst_f)
        return os.path.join(out, bin_name)
    return os.path.join(entry_dir, bin_name)


def _build_tool(loft, src, name, benv, dest, ship, libs, timeout, times=False):
    # `LOFT_PRODUCTION`, which is of the tool's key, asks for `-O3` in the units of one file each.
    tier = ["--ship"] if ship else ["--production"] if benv.get("LOFT_PRODUCTION") else []
    cmd = [loft, "--native-c", *tier, "--out", dest,
           *(a for d in libs for a in ("--lib", d)), src]
    p = subprocess.run(cmd, capture_output=True, text=True, env=benv, timeout=timeout + 60)
    exe = os.path.join(dest, os.path.splitext(os.path.basename(src))[0] + (".exe" if os.name == "nt" else ""))
    if not os.path.exists(exe):
        shutil.rmtree(dest, ignore_errors=True)
        sys.exit(f"{os.path.basename(src)} did not build:\n{_format_build_err(p.stderr)}")
    if times:
        _say(p.stderr.rstrip())
    built, exe = exe, os.path.join(dest, name + (".exe" if os.name == "nt" else ""))
    os.replace(built, exe)
    return exe


def _get_state(root, loft, src, want):
    """Before the build `want`: where this checkout has no per-file state of the tool for this
    loft, take the one GitHub offers, so that only the edited files are built.  Whether it did."""
    row, gh = _check_tool(root, src), _fetcher(root)
    if row is None or gh is None or github_off() or want.ship or "unreachable" in _GITHUB or not gh.linux():
        return False
    stamp = STAMP.search(loft_compiler_identity(root, loft))
    stamp = stamp and stamp[1]
    if not stamp or tool_state.stamp_of(root, row["source"]) == stamp:
        return False
    try:
        with tempfile.TemporaryDirectory(prefix="loft-tool-state-") as tmp:
            packed = os.path.join(tmp, "state")
            if not gh.download(gh.state_asset(want.name, stamp), packed, replaced=True):
                return False
            tool_state.place(root, row["source"], packed, stamp)
        _say(f"check tools: {want.name} is built from GitHub's per-file state, the edited files alone")
        return True
    except (gh.Refused, tool_state.Unfit) as e:
        _say(f"check tools: {want.name} is built whole, GitHub's per-file state does not serve: {e}")
        return False


def _build_here(root, loft, src, want, libs, timeout):
    """Build `want`, or wait for the run that builds it: `(its directory, how it was come by)`."""
    own = own_cache_base(root)
    os.makedirs(want.base, exist_ok=True)
    while True:
        with _entry_lock(want.lock):
            if _hold_tool(want.lock, want.dir, want.exe):
                return want.dir, "ready here"
            lock_fh = _open_lock(want.lock, shared=False)
            try:
                # Built, or the sources edited, while this run waited for the lock: look again.
                if _runnable(want.exe):
                    continue
                if want.look()[1] != want.times:
                    want.again()
                    continue
                lock_fh.truncate(0)
                lock_fh.write(f"process {os.getpid()} of {root} since {time.strftime('%H:%M')}")
                lock_fh.flush()
                started = time.time()
                stage = tempfile.mkdtemp(prefix=f".build-{want.name}-", dir=want.base)
                try:
                    build = lambda: _build_tool(loft, src, want.name, want.env, stage, want.ship, libs, timeout,
                                                want.times_asked)
                    if _get_state(root, loft, src, want):
                        try:
                            build()
                        except SystemExit as e:
                            # Its sources' fault, or the state's: only a build without it can say.
                            _say(f"check tools: {want.name} did not build from GitHub's per-file state,"
                                 f" it is built whole:\n{e}")
                            tool_state.drop(root, _check_tool(root, src)["source"])
                            os.makedirs(stage, exist_ok=True)
                            build()
                    else:
                        build()
                    if want.look()[1] != want.times:
                        # Which text the compiler read is unknown, so no digest names this tool:
                        # it serves this run, and the verdicts it gives are not kept.
                        os.environ["LOFT_NO_VERDICT_CACHE"] = "1"
                        lone = os.path.join(own, f"{want.name}-{secrets.token_hex(8)}")
                        os.makedirs(own, exist_ok=True)
                        shutil.move(stage, lone)
                        return lone, "built here from sources written meanwhile, for this run alone"
                    _write_manifest(stage, want.name, want.inputs, _git_commit(root), root, _cc_of(want.env),
                                    round(time.time() - started))
                    shutil.rmtree(want.dir, ignore_errors=True)
                    os.replace(stage, want.dir)
                finally:
                    shutil.rmtree(stage, ignore_errors=True)
                _prune_tool_cache(want.base)
                if own != want.base:
                    _prune_tool_cache(own, 0)
            finally:
                lock_fh.close()
            # The tool just built is this run's, whatever was edited since.
            if _hold_tool(want.lock, want.dir, want.exe):
                return want.dir, "built here"


def is_tool_cached(root, loft, src, env, *, ship=False, libs=(), split_ship=False):
    """Return the cached binary path for `src` when already built, else `None`."""
    if os.environ.get("LOFT_NO_TOOL_CACHE"):
        return None
    return next((v.exe for v in _variants(root, loft, src, env, ship, split_ship, libs) if _runnable(v.exe)), None)


def tool_spec(root, name, env):
    """`(source, environment, build options)` of the check tool `name`, as `cached_tool`,
    `is_tool_cached` and `tool_report` take them, at the tier its switch asks for, else the one
    a check builds."""
    t = tools()[name]
    env = {**{k: v for k, v in env.items() if k not in ("LOFT_NO_TEXT_BORROW", "LOFT_NO_CACHE")},
           "LOFT_NO_WARNINGS": "1"}
    tier = os.environ.get(t["tier_switch"]) or (t["tier"] if os.environ.get("CI") else "semantics")
    return os.path.join(root, os.path.normpath(t["source"])), env, {
        "ship": tier == "ship", "split_ship": tier == "ship", "libs": selfhost_lib_dirs(root)}


def _compiler_moves(root, commit):
    """What of the compiler's sources differs between `commit` and the tree, as far as git knows."""
    if not commit:
        return ""
    p = subprocess.run(["git", "-C", root, "diff", "--name-only", commit, "--", *STAMP_INPUTS],
                       capture_output=True, text=True)
    names = p.stdout.split()
    return _some(names) if names else ""


def _some(names):
    return f" ({len(names)}): " + ", ".join(names[:5]) + (", …" if len(names) > 5 else "")


def tool_report(root, loft, src, env, *, ship=False, libs=(), split_ship=False):
    """The lines that say whether the tool `src` needs is ready, being built or to be built, and
    then what differs from the ready one built from the nearest inputs.  Changes no tool."""
    choices = _variants(root, loft, src, env, ship, split_ship, libs)
    name, base, inputs, entry = choices[0].name, choices[0].base, choices[0].inputs, choices[0].entry
    ready = {}
    try:
        names = [e for e in os.listdir(base) if re.fullmatch(re.escape(name) + r"-[0-9a-f]{16}", e)]
    except OSError:
        names = []
    for e in names:
        try:
            with open(os.path.join(base, e, MANIFEST), encoding="utf-8") as fh:
                ready[e] = json.load(fh)
        except (OSError, ValueError):
            pass
    said = lambda m: f"{m['built']}, commit {m['commit'] or '?'}, from {m['origin']}"
    for v in choices:
        if v.entry in ready:
            return [f"{name}: ready here: {v.dir} ({said(ready[v.entry])})"]
    lock_path = choices[0].lock
    if os.path.isfile(lock_path):
        fh = _open_lock(lock_path, shared=True, wait=False)
        if fh is None:
            with open(lock_path, encoding="utf-8") as who:
                return [f"{name}: {entry} is being built by {who.read().strip()}"]
        fh.close()
    if not ready:
        return [f"{name}: must be built here ({entry}); no other build is ready in {base}"]

    def moved(m):
        out = {}
        for group in sorted({*inputs, *m["inputs"]}):
            a, b = inputs.get(group, {}), m["inputs"].get(group, {})
            keys = sorted(k for k in {*a, *b} if a.get(k) != b.get(k))
            if keys:
                out[group] = keys
        return out

    # Another compiler builds every file again, so a build of the same one is always nearer.
    diffs = {e: moved(m) for e, m in ready.items()}
    near = min(ready, key=lambda e: ("loft binary" in diffs[e], sum(map(len, diffs[e].values()))))
    lines = [f"{name}: must be built here ({entry}); nearest is {near} ({said(ready[near])}), which differs in"]
    for group, keys in diffs[near].items():
        lines.append(f"    {group}" + (_compiler_moves(root, ready[near]["commit"]) if group == "loft binary" else _some(keys)))
    return lines


def stage_tools(root, loft, env, *, timeout=3600):
    """Build or fetch the three decoupled self-host stage binaries `(lil_elab, lil_middle, lil_vm)`
    in parallel.
    `LOFT_LIL_BUILD_JOBS` bounds how many build at once: one takes about 3 GB."""
    root = os.path.abspath(root)
    specs = [tool_spec(root, n, env) for n in STAGES]
    with tools_in_use(), cf.ThreadPoolExecutor(int(os.environ.get("LOFT_LIL_BUILD_JOBS", "3"))) as ex:
        built = [ex.submit(cached_tool, root, loft, src, tenv, timeout=timeout, **opts)
                 for src, tenv, opts in specs]
        return tuple(f.result() for f in built)


def not_started(exe):
    """Why the check tool `exe` does not run on this machine, or `None`.  Called without arguments
    each of them prints its usage; one the system could not load (a library or a C library it needs
    is not there) prints the loader's message instead, and its exit would read as an answer about
    the program it was given."""
    try:
        p = subprocess.run([exe], capture_output=True, text=True, errors="replace", stdin=subprocess.DEVNULL, timeout=60)
    except (OSError, subprocess.TimeoutExpired) as e:
        return str(e)
    said = (p.stderr + p.stdout).strip()
    return None if said.startswith("usage:") else (said.splitlines() or [f"exit {p.returncode} and no message"])[0]


def must_start(*exes):
    """End the run, with one line, before a tool that does not start is asked about a program."""
    for exe in exes:
        if why := not_started(exe):
            sys.exit(f"{os.path.basename(exe)} does not start here, so no program was checked: {why}\n  ({exe})")


def write_runner_shim(root, stages, out_dir):
    """Write an executable `run_front` shim in `out_dir` wrapping `(lil_elab, lil_middle, lil_vm)`."""
    el_exe, mid_exe, vm_exe = stages
    driver_py = os.path.join(os.path.abspath(root), "selfhost", "bench", "lil_front_driver.py")
    os.makedirs(out_dir, exist_ok=True)
    wrap_name = "run_front" + (".cmd" if os.name == "nt" else "")
    wrap_path = os.path.join(out_dir, wrap_name)
    if not os.path.isfile(wrap_path):
        tmp_w = os.path.join(out_dir, f".wrap-{os.getpid()}")
        if os.name == "nt":
            body = (
                f'@set "LOFT_LIL_ELAB={el_exe}"\r\n'
                f'@set "LOFT_LIL_MIDDLE={mid_exe}"\r\n'
                f'@set "LOFT_LIL_VM={vm_exe}"\r\n'
                f'@"{sys.executable}" "{driver_py}" %*\r\n'
            )
        else:
            body = (
                "#!/bin/sh\n"
                f'export LOFT_LIL_ELAB="{el_exe}"\n'
                f'export LOFT_LIL_MIDDLE="{mid_exe}"\n'
                f'export LOFT_LIL_VM="{vm_exe}"\n'
                f'exec "{sys.executable}" "{driver_py}" "$@"\n'
            )
        with open(tmp_w, "w", encoding="utf-8") as fh:
            fh.write(body)
        if os.name != "nt":
            os.chmod(tmp_w, 0o755)
        os.replace(tmp_w, wrap_path)
    return wrap_path


def unified_front_tool(root, loft, role, env, *, timeout=3600, out=None):
    """Build only the needed decoupled self-host stage binary/binaries (`lil_elab`, `lil_middle`,
    `lil_vm`) in parallel and return an executable shim for `role` (`'run_front'`, `'elab'`,
    `'defs'`, `'scoped'`, or `'passed'`)."""
    root = os.path.abspath(root)
    def _copy_out(src_dir, exe_name):
        if out is None:
            return os.path.join(src_dir, exe_name)
        os.makedirs(out, exist_ok=True)
        for fn in os.listdir(src_dir):
            sf = os.path.join(src_dir, fn)
            df = os.path.join(out, fn)
            if os.path.isfile(sf) and os.path.abspath(df) != os.path.abspath(sf):
                shutil.copy2(sf, df)
        return os.path.join(out, exe_name)

    def _write_role_shim(entry_dir, target_exe, flag):
        shim_name = role + (".cmd" if os.name == "nt" else "")
        shim_path = os.path.join(entry_dir, shim_name)
        if not os.path.isfile(shim_path):
            tmp_shim = os.path.join(entry_dir, f".shim-{role}-{os.getpid()}")
            if os.name == "nt":
                body = f'@"{target_exe}" {flag} %*\r\n'
            else:
                body = f'#!/bin/sh\nexec "{target_exe}" {flag} "$@"\n'
            with open(tmp_shim, "w", encoding="utf-8") as fh:
                fh.write(body)
            os.chmod(tmp_shim, stat.S_IRWXU | stat.S_IRGRP | stat.S_IXGRP | stat.S_IROTH | stat.S_IXOTH)
            os.replace(tmp_shim, shim_path)
        return _copy_out(entry_dir, shim_name)

    if role == "elab":
        el_exe = build_tool(root, loft, STAGES[0], env, timeout=timeout)
        return _write_role_shim(os.path.dirname(el_exe), el_exe, "--elab")
    if role in ("defs", "scoped", "passed"):
        mid_exe = build_tool(root, loft, STAGES[1], env, timeout=timeout)
        return _write_role_shim(os.path.dirname(mid_exe), mid_exe, f"--{role}")

    el_exe, mid_exe, vm_exe = stage_tools(root, loft, env, timeout=timeout)

    driver_py = os.path.join(root, "selfhost", "bench", "lil_front_driver.py")
    h = hashlib.sha256()
    h.update(f"{el_exe}|{mid_exe}|{vm_exe}|{driver_py}|".encode("utf-8"))
    _hash_file(h, driver_py)
    wrap_key = h.hexdigest()[:16]
    cache_base = own_cache_base(root)
    wrap_dir = os.path.join(cache_base, f"run_front-{wrap_key}")
    wrap_name = "run_front" + (".cmd" if os.name == "nt" else "")
    wrap_path = write_runner_shim(root, (el_exe, mid_exe, vm_exe), wrap_dir)
    _prune_wrappers(cache_base)
    if out is None:
        return wrap_path
    # An `--out` directory is shipped on its own (CI uploads it as an artifact), so the wrapper
    # written there carries the three stages beside it and names them from its own directory.
    os.makedirs(out, exist_ok=True)
    stages = []
    for exe in (el_exe, mid_exe, vm_exe):
        name = os.path.basename(exe)
        dst = os.path.join(out, "stages", name)
        if os.path.isdir(dst):
            shutil.rmtree(dst)
        shutil.copytree(os.path.dirname(exe), dst)
        stages.append(os.path.join("stages", name, name))
    out_path = os.path.join(out, wrap_name)
    if os.name == "nt":
        body = (
            f'@set "LOFT_LIL_ELAB=%~dp0{stages[0]}"\r\n'
            f'@set "LOFT_LIL_MIDDLE=%~dp0{stages[1]}"\r\n'
            f'@set "LOFT_LIL_VM=%~dp0{stages[2]}"\r\n'
            f'@"{sys.executable}" "{driver_py}" %*\r\n'
        )
    else:
        body = (
            "#!/bin/sh\n"
            'd=$(cd "$(dirname "$0")" && pwd)\n'
            f'export LOFT_LIL_ELAB="$d/{stages[0]}"\n'
            f'export LOFT_LIL_MIDDLE="$d/{stages[1]}"\n'
            f'export LOFT_LIL_VM="$d/{stages[2]}"\n'
            f'exec "{sys.executable}" "{driver_py}" "$@"\n'
        )
    with open(out_path, "w", encoding="utf-8") as fh:
        fh.write(body)
    if os.name != "nt":
        os.chmod(out_path, 0o755)
    return out_path


def _ensure_port_crt_archive(root, crt_c_path, runtime_dir, env):
    """Build a cached `libcrt_port_shim_<key>.a` compiling `crt.c` against `cgen --bodies` output
    from `LOFT_LIL_STD_STORE`, so `crt.c`'s `loft_types` matches the port's own stdlib type table."""
    cgen_bin = (env or {}).get("LOFT_LIL_CGEN", "")
    std_store = (env or {}).get("LOFT_LIL_STD_STORE", "")
    if not (cgen_bin and os.path.isfile(cgen_bin) and std_store and os.path.isfile(std_store)):
        return ""
    h = hashlib.sha256()
    _hash_file(h, crt_c_path)
    _hash_file(h, std_store)
    h.update(_runtime_headers_digest(runtime_dir))
    key = h.hexdigest()[:16]
    out_dir = os.path.join(own_cache_base(root or "."), "port-crt")
    os.makedirs(out_dir, mode=0o700, exist_ok=True)
    archive = os.path.join(out_dir, f"libcrt_port_shim_{key}.a")
    if os.path.isfile(archive):
        return archive
    with _entry_lock(archive):
        if os.path.isfile(archive):
            return archive
        work = tempfile.mkdtemp(prefix=f".crt-{key}-", dir=out_dir)
        try:
            bodies_c = os.path.join(work, "loft_bodies.c")
            rc = subprocess.run([cgen_bin, std_store, bodies_c, runtime_dir, "--bodies"],
                                env=env, capture_output=True, text=True, timeout=180)
            if rc.returncode != 0 or not os.path.isfile(bodies_c):
                return ""
            cc_prog = (env or {}).get("LOFT_CC") or (env or {}).get("CC") or "cc"
            ar_prog = (env or {}).get("AR") or "ar"
            obj = os.path.join(work, "crt.o")
            rc_cc = subprocess.run(
                [cc_prog, "-std=c11", "-O2", "-w", "-fPIC", "-DLOFT_BIND_LIBS",
                 f"-I{work}", f"-I{runtime_dir}",
                 f"-I{os.path.join(runtime_dir, '..', '..', 'loft-ffi', 'include')}", "-c", crt_c_path, "-o", obj],
                env=env, capture_output=True, text=True, timeout=180,
            )
            if rc_cc.returncode != 0 or not os.path.isfile(obj):
                return ""
            tmp_a = os.path.join(work, "libcrt.a")
            rc_ar = subprocess.run([ar_prog, "rcs", tmp_a, obj],
                                   env=env, capture_output=True, text=True, timeout=60)
            if rc_ar.returncode != 0 or not os.path.isfile(tmp_a):
                return ""
            os.replace(tmp_a, archive)
            return archive
        finally:
            shutil.rmtree(work, ignore_errors=True)


def extract_unit_link_inputs(c_bytes, root=None, runtime_dir=None, env=None):
    """Extract `/* link: <path> */` archive/object directives from emitted C.

    When a directive names a package's raw `[c] shim` `.c` source (from an image emitted
    before native archive resolution): under `lil_loft.py` (`LOFT_LIL_CGEN` + `LOFT_LIL_STD_STORE`),
    `crt.c` is compiled against the port's own `--bodies` output; otherwise use `<pkg>/native-auto/lib*_shim_*.a`.
    """
    out = []
    for line in c_bytes.decode("utf-8", errors="replace").splitlines():
        if line.startswith("/* link: ") and line.endswith(" */") and len(line) > 12:
            p = line[9:-3]
            if p and p.endswith(".c") and os.path.isfile(p):
                if os.path.basename(p) == "crt.c" and runtime_dir and env and env.get("LOFT_LIL_CGEN"):
                    port_a = _ensure_port_crt_archive(root, p, runtime_dir, env)
                    if port_a:
                        p = port_a
                if p.endswith(".c"):
                    cur = os.path.dirname(os.path.abspath(p))
                    for _ in range(3):
                        if os.path.isfile(os.path.join(cur, "loft.toml")):
                            built = glob.glob(os.path.join(cur, "native-auto", "lib*_shim_*.a"))
                            if built:
                                p = max(built, key=os.path.getmtime)
                            break
                        parent = os.path.dirname(cur)
                        if parent == cur:
                            break
                        cur = parent
            if p and p not in out:
                out.append(p)
    return out


def _fnv64_hex_texts(parts):
    h = 0xcbf29ce484222325
    for part in parts:
        for b in part.encode("utf-8"):
            h = ((h ^ b) * 0x100000001b3) & 0xffffffffffffffff
        h = ((h ^ 0) * 0x100000001b3) & 0xffffffffffffffff
    return f"{h:016x}"


def ensure_tls_archive(runtime_dir, env):
    """Stage BearSSL + TLS/SSH sources using `cgen_tls`'s FNV-1a key and build `libloft_tls.a` if absent."""
    tls_dir = os.path.join(runtime_dir, "tls")
    bearssl_dir = os.path.join(tls_dir, "bearssl")
    if not os.path.isdir(bearssl_dir):
        return ""
    bearssl_files = sorted(f for f in os.listdir(bearssl_dir) if f.endswith(".c") or f.endswith(".h"))
    all_names = ["loft_tls.c", "loft_ssh.c", *bearssl_files]
    parts = []
    contents = []
    for nm in all_names:
        sp = os.path.join(tls_dir, nm) if nm in ("loft_tls.c", "loft_ssh.c") else os.path.join(bearssl_dir, nm)
        if not os.path.isfile(sp):
            return ""
        txt = open(sp, encoding="utf-8", errors="replace").read()
        contents.append(txt)
        parts.extend([nm, txt])
    key = _fnv64_hex_texts(parts)
    home = env.get("LOFT_HOME") or env.get("HOME") or env.get("USERPROFILE") or tempfile.gettempdir()
    out_dir = os.path.join(home, ".loft", "c-tls", key)
    ar_path = os.path.join(out_dir, "libloft_tls.a")
    if os.path.isfile(ar_path):
        return ar_path
    os.makedirs(out_dir, exist_ok=True)
    with _entry_lock(ar_path):
        if os.path.isfile(ar_path):
            return ar_path
        for nm, txt in zip(all_names, contents):
            dst = os.path.join(out_dir, nm)
            if not os.path.isfile(dst):
                stg = f"{dst}.{os.getpid()}.tmp"
                with open(stg, "w", encoding="utf-8") as fh:
                    fh.write(txt)
                os.replace(stg, dst)
        cc_prog = env.get("LOFT_CC") or env.get("CC") or "cc"
        ar_prog = env.get("LOFT_AR") or env.get("AR") or "ar"
        w32 = ["-DLOFT_WIDTH32"] if env.get("LOFT_WIDTH") == "32" else []
        stage = tempfile.mkdtemp(prefix=".stage-a-", dir=out_dir)
        try:
            c_sources = [nm for nm in all_names if nm.endswith(".c")]
            objs = [os.path.join(stage, f"{i}.o") for i in range(len(c_sources))]
            import concurrent.futures
            def _comp(idx):
                src_p = os.path.join(out_dir, c_sources[idx])
                r = subprocess.run(
                    [cc_prog, "-std=c11", "-O2", "-fPIC", "-w", f"-I{out_dir}", *w32, "-c", src_p, "-o", objs[idx]],
                    capture_output=True, text=True,
                )
                return r.returncode == 0
            with concurrent.futures.ThreadPoolExecutor(min(8, os.cpu_count() or 2)) as pool:
                if not all(pool.map(_comp, range(len(c_sources)))):
                    return ""
            tmp_ar = os.path.join(stage, "libloft_tls.a")
            ra = subprocess.run([ar_prog, "rcs", tmp_ar, *objs], capture_output=True, text=True)
            if ra.returncode != 0 or not os.path.isfile(tmp_ar):
                return ""
            os.replace(tmp_ar, ar_path)
            return ar_path
        finally:
            shutil.rmtree(stage, ignore_errors=True)


def ensure_tls_archive_for_source(src_path, runtime_dir, env):
    try:
        txt = open(src_path, encoding="utf-8", errors="replace").read()
    except OSError:
        return
    if any(k in txt for k in ("store_load_url", "store_bind_lazy", "http_fetch", "use net", "use web", "use server", "use ssh")):
        ensure_tls_archive(runtime_dir, env)


if __name__ == "__main__":
    # For the shell and the workflows: `loft-in-loft.yml` builds the parts of the
    # compiler (`workflow-builds`), `tools-build.yml` every tool (`tools`).
    if sys.argv[1:2] == ["entry"] and len(sys.argv) == 3 and sys.argv[2] in tools():
        print(tools()[sys.argv[2]]["source"])
    elif sys.argv[1:] == ["libs"]:
        print(" ".join(f"--lib {d}" for d in selfhost_lib_dirs(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))))
    elif sys.argv[1:] == ["workflow-builds"]:
        print(json.dumps(workflow_builds()))
    elif sys.argv[1:] == ["tools"]:
        print(json.dumps(list(tools())))
    else:
        usage = "scratch.py entry TOOL | scratch.py tools | scratch.py workflow-builds"
        if sys.argv[1:] in (["--help"], ["-h"]):
            print(usage)
        else:
            sys.exit(usage)
