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
import concurrent.futures as cf
import hashlib
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import time

try:
    import fcntl
except ImportError:
    fcntl = None

STALE_SECONDS = 12 * 3600
CACHE_KEEP_PER_TOOL = 4
DOT_LOFT_BINARY_KEEP = 8
CACHE_MIN_AGE_SECONDS = 600
SOURCE_EXTS = (".loft", ".c", ".h", ".toml")
INERT_CACHE_VARS = {
    "LOFT_NO_VERDICT_CACHE",
    "LOFT_NO_TOOL_CACHE",
    "LOFT_NO_CACHE",
    "LOFT_NO_WARNINGS",
    "LOFT_NATIVE_CACHE_DIR",
    "LOFT_STDLIB_UNIT_DIR",
}
_BUILD_LOCKS_GUARD = threading.Lock()
_BUILD_LOCKS = {}
_LOFT_ID_GUARD = threading.Lock()
_LOFT_ID_MEMO = {}
_CC_ID_MEMO = {}
_RUNTIME_DIGEST_MEMO = {}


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


def loft_not_of_tree(root, loft):
    """Why `loft` may not be the compiler of the tree at `root`, or None.  A binary in this tree's
    `target/` is checked by time: a compiler source (`src/`, `default/`) newer than it means it was
    built before that edit.  A binary anywhere else — a copy, another checkout's — cannot be
    checked that way (a copy takes the time it was copied), so it is named as unverified.  Every
    loft-in-loft comparison reads the Rust side through this binary; a stale one makes the whole
    tree look broken (DEBUG_LOFT_IN_LOFT.md § First, the binary)."""
    root = os.path.abspath(root)
    loft = os.path.realpath(loft)
    if not os.path.isfile(loft):
        return f"no loft binary at {loft}"
    if not loft.startswith(os.path.join(root, "target") + os.sep):
        return f"{loft} is not a build in this tree's target/, so its sources cannot be checked"
    built = os.path.getmtime(loft)
    for top in ("src", "default"):
        for dp, dns, fns in os.walk(os.path.join(root, top)):
            dns.sort()
            for fn in sorted(fns):
                if fn.endswith((".rs", ".loft", ".h", ".c")):
                    full = os.path.join(dp, fn)
                    if os.path.getmtime(full) > built:
                        return f"{os.path.relpath(full, root)} is newer than {os.path.relpath(loft, root)}: rebuild it"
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
    cache_base = os.environ.get("LOFT_TOOL_CACHE") or os.path.join(os.path.abspath(root), "target", "selfhost-tools")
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


_TOOL_DIGEST_MEMO = {}


def tool_digest(root, loft, src, env, *, ship=False, libs=(), split_ship=False):
    """Content digest of `loft`, `default/`, `src/c/`, `selfhost/crt/`, and `src`'s `use` closure."""
    root = os.path.abspath(root)
    rel_src = os.path.relpath(os.path.abspath(src), root)
    rel_libs = tuple(os.path.relpath(os.path.abspath(d), root) for d in libs)
    build_switches = tuple(sorted((k, v) for k, v in env.items()
                                  if (k.startswith("LOFT_NO_") and k not in INERT_CACHE_VARS) or k == "LOFT_C_SPLIT_SHIP"))
    try:
        st_l = os.stat(os.path.abspath(loft))
        loft_sig = (os.path.abspath(loft), st_l.st_size, st_l.st_mtime_ns)
    except OSError:
        loft_sig = (os.path.abspath(loft), 0, 0)
    memo_key = (root, loft_sig, rel_src, bool(ship), bool(split_ship), rel_libs, build_switches)
    with _LOFT_ID_GUARD:
        hit = _TOOL_DIGEST_MEMO.get(memo_key)
    if hit is not None:
        return hit
    h = hashlib.sha256()
    h.update(repr((rel_src, bool(ship), bool(split_ship), list(rel_libs), list(build_switches))).encode())
    h.update(loft_compiler_identity(root, loft).encode())
    h.update(b"\0")
    for rel_manifest in (
        os.path.join("selfhost", "loft.toml"),
        *(os.path.join("lib", pkg, "loft.toml") for pkg in COMPILER_LIB_PKGS),
    ):
        manifest = os.path.join(root, rel_manifest)
        if os.path.isfile(manifest):
            h.update(rel_manifest.encode() + b"\0")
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
    dig = h.hexdigest()
    with _LOFT_ID_GUARD:
        _TOOL_DIGEST_MEMO[memo_key] = dig
    return dig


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


def _prune_tool_cache(cache_base, name, src_dir=None):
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
            elif entry.startswith((".lock-", ".loft-id-")) and os.path.isfile(full) \
                    and now - os.stat(full).st_mtime > STALE_SECONDS:
                try:
                    os.unlink(full)
                except OSError:
                    pass
    except OSError:
        return
    entries.sort(reverse=True)
    for mtime, full in entries[CACHE_KEEP_PER_TOOL:]:
        if now - mtime > CACHE_MIN_AGE_SECONDS:
            shutil.rmtree(full, ignore_errors=True)
    if src_dir is not None:
        _prune_dot_loft_cache(src_dir)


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
    """Shared C-build cache directory (`LOFT_NATIVE_CACHE_DIR`, `c_driver::shared_cache`),
    bounded by use (`scripts/native_cache_prune.py`) rather than per-directory count."""
    src_env = os.environ if env is None else env
    explicit = src_env.get("LOFT_NATIVE_CACHE_DIR") or os.environ.get("LOFT_NATIVE_CACHE_DIR")
    if explicit:
        return os.path.abspath(explicit)
    cache_base = src_env.get("LOFT_TOOL_CACHE") or os.environ.get("LOFT_TOOL_CACHE") \
        or os.path.join(os.path.abspath(root), "target", "selfhost-tools")
    return os.path.join(os.path.abspath(cache_base), "native-cache")


def shared_stdlib_unit_dir(root, loft, env=None):
    """Shared compiled-stdlib C unit directory (`LOFT_STDLIB_UNIT_DIR`, `platform_process.rs`)."""
    src_env = os.environ if env is None else env
    explicit = src_env.get("LOFT_STDLIB_UNIT_DIR") or os.environ.get("LOFT_STDLIB_UNIT_DIR")
    if explicit:
        return os.path.abspath(explicit)
    loft_dir = os.path.dirname(os.path.abspath(loft))
    if os.path.basename(os.path.dirname(loft_dir)) == "target":
        return os.path.join(loft_dir, "stdlib-units")
    cache_base = src_env.get("LOFT_TOOL_CACHE") or os.environ.get("LOFT_TOOL_CACHE") \
        or os.path.join(os.path.abspath(root), "target", "selfhost-tools")
    return os.path.join(os.path.abspath(cache_base), "stdlib-units")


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
                      cc=None, flags=("-O1", "-std=c11"), libs=("-lm", "-lpthread", "-ldl"), cwd=None):
    """Compile `c_path` or serve a cached binary from `LOFT_NATIVE_CACHE_DIR` keyed by emitted-C hash.

    Returns `(returncode, binary_path, stderr, c_key)`, recording `native-c-<c_key>` in
    `<cache_dir>/used-keys` so `scripts/native_cache_prune.py` retains what the run used.
    """
    cc_prog = cc or env.get("LOFT_CC") or env.get("CC") or "cc"
    with open(c_path, "rb") as fh:
        c_bytes = fh.read()
    c_key = emitted_c_key(c_bytes, runtime_dir, cc_prog, flags, libs)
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
                    p = subprocess.run(
                        [cc_prog, *flags, *objs, *libs, "-o", tmp_exe],
                        capture_output=True, text=True, errors="replace", env=env, timeout=timeout, cwd=cwd,
                    )
            else:
                p = subprocess.run(
                    [cc_prog, *flags, f"-I{runtime_dir}", c_path, *libs, "-o", tmp_exe],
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


def cached_tool(root, loft, src, env, *, ship=False, libs=(), split_ship=False, timeout=1800, out=None):
    """Build `src` with `loft --native-c` or return a content-addressed cached executable."""
    root = os.path.abspath(root)
    src_dir = os.path.dirname(os.path.abspath(src))
    name = os.path.splitext(os.path.basename(src))[0]
    exe_suffix = ".exe" if os.name == "nt" else ""
    bin_name = name + exe_suffix
    cmd = [loft, "--native-c", *(["--ship"] if ship else []), "--out"]
    lib_args = [a for d in libs for a in ("--lib", d)]
    benv = shared_native_env(root, loft, dict(env, LOFT_TIMEOUT=str(timeout)))
    if "PATH" not in benv and "PATH" in os.environ:
        benv["PATH"] = os.environ["PATH"]
    benv.pop("LOFT_NO_CACHE", None)
    if split_ship:
        benv["LOFT_C_SPLIT_SHIP"] = "1"
    digest_env = dict(benv)
    if not ship:
        benv.setdefault("LOFT_C_UNITS", "1")
        benv.setdefault("LOFT_C_UNITS_JOBS", str(min(os.cpu_count() or 4, 12)))
    if os.environ.get("LOFT_NO_TOOL_CACHE"):
        dest = out or run_dir(f"loft-tool-{name}-")
        os.makedirs(dest, exist_ok=True)
        p = subprocess.run([*cmd, dest, *lib_args, src], capture_output=True, text=True,
                           env=benv, timeout=timeout + 60)
        exe = os.path.join(dest, bin_name)
        if not os.path.exists(exe):
            sys.exit(f"{os.path.basename(src)} did not build:\n{_format_build_err(p.stderr)}")
        return exe
    cache_base = os.environ.get("LOFT_TOOL_CACHE") or os.path.join(root, "target", "selfhost-tools")
    os.makedirs(cache_base, exist_ok=True)
    digest = tool_digest(root, loft, src, digest_env, ship=ship, libs=libs, split_ship=split_ship)
    entry_dir = os.path.join(cache_base, f"{name}-{digest[:16]}")
    exe = os.path.join(entry_dir, bin_name)
    lock_path = os.path.join(cache_base, f".lock-{name}-{digest[:16]}")
    with _entry_lock(lock_path):
        lock_fh = open(lock_path, "wb")
        try:
            if fcntl is not None:
                fcntl.flock(lock_fh.fileno(), fcntl.LOCK_EX)
            if os.path.isfile(exe) and os.access(exe, os.X_OK):
                try:
                    os.utime(entry_dir, None)
                except OSError:
                    pass
                _prune_dot_loft_cache(src_dir)
            else:
                stage = tempfile.mkdtemp(prefix=f".build-{name}-", dir=cache_base)
                try:
                    p = subprocess.run([*cmd, stage, *lib_args, src], capture_output=True, text=True,
                                       env=benv, timeout=timeout + 60)
                    stage_exe = os.path.join(stage, bin_name)
                    if not os.path.exists(stage_exe):
                        shutil.rmtree(stage, ignore_errors=True)
                        sys.exit(f"{os.path.basename(src)} did not build:\n{_format_build_err(p.stderr)}")
                    try:
                        os.replace(stage, entry_dir)
                    except OSError:
                        shutil.rmtree(stage, ignore_errors=True)
                        if not os.path.isfile(exe):
                            raise
                except BaseException:
                    shutil.rmtree(stage, ignore_errors=True)
                    raise
                _prune_tool_cache(cache_base, name, src_dir=src_dir)
        finally:
            lock_fh.close()
    if out is not None:
        os.makedirs(out, exist_ok=True)
        for fn in os.listdir(entry_dir):
            src_f = os.path.join(entry_dir, fn)
            dst_f = os.path.join(out, fn)
            if os.path.isfile(src_f) and os.path.abspath(dst_f) != os.path.abspath(src_f):
                shutil.copy2(src_f, dst_f)
        return os.path.join(out, bin_name)
    return exe


def is_tool_cached(root, loft, src, env, *, ship=False, libs=(), split_ship=False):
    """Return the cached binary path for `src` when already built, else `None`."""
    if os.environ.get("LOFT_NO_TOOL_CACHE"):
        return None
    root = os.path.abspath(root)
    name = os.path.splitext(os.path.basename(src))[0]
    exe_suffix = ".exe" if os.name == "nt" else ""
    benv = shared_native_env(root, loft, dict(env))
    benv.pop("LOFT_NO_CACHE", None)
    if split_ship:
        benv["LOFT_C_SPLIT_SHIP"] = "1"
    cache_base = os.environ.get("LOFT_TOOL_CACHE") or os.path.join(root, "target", "selfhost-tools")
    digest = tool_digest(root, loft, src, benv, ship=ship, libs=libs, split_ship=split_ship)
    exe = os.path.join(cache_base, f"{name}-{digest[:16]}", name + exe_suffix)
    return exe if (os.path.isfile(exe) and os.access(exe, os.X_OK)) else None


def _stage_ship():
    """`LOFT_LIL_STAGE_TOOL_BUILD=ship` builds the stage tools at the shipped tier (`-O3`, lean
    frames) instead of the semantics tier: a longer build, a faster run."""
    return os.environ.get("LOFT_LIL_STAGE_TOOL_BUILD") == "ship"


def stage_tools(root, loft, env, *, timeout=3600):
    """Build or fetch the three decoupled self-host stage binaries `(lil_elab, lil_middle, lil_vm)`
    in parallel, scaling `LOFT_C_UNITS_JOBS` inversely to how many stages actually miss cache.
    `LOFT_LIL_BUILD_JOBS` bounds how many build at once: one takes about 3 GB."""
    root = os.path.abspath(root)
    libs = selfhost_lib_dirs(root)
    tool_env = {k: v for k, v in env.items() if k not in ("LOFT_NO_TEXT_BORROW", "LOFT_NO_CACHE")}
    tool_env["LOFT_NO_WARNINGS"] = "1"
    elab_src = os.path.join(root, "selfhost", "bench", "lil_elab.loft")
    mid_src = os.path.join(root, "selfhost", "bench", "lil_middle.loft")
    vm_src = os.path.join(root, "selfhost", "bench", "lil_vm.loft")
    misses = sum(1 for s in (elab_src, mid_src, vm_src) if not is_tool_cached(root, loft, s, tool_env, ship=_stage_ship(), split_ship=_stage_ship(), libs=libs))
    par_env = dict(tool_env)
    cpus = os.cpu_count() or 4
    par_env.setdefault("LOFT_C_UNITS_JOBS", str(max(2, min(cpus // max(1, misses), 16))))
    with cf.ThreadPoolExecutor(int(os.environ.get("LOFT_LIL_BUILD_JOBS", "3"))) as ex:
        f_el = ex.submit(cached_tool, root, loft, elab_src, par_env, ship=_stage_ship(), split_ship=_stage_ship(), libs=libs, timeout=timeout)
        f_mid = ex.submit(cached_tool, root, loft, mid_src, par_env, ship=_stage_ship(), split_ship=_stage_ship(), libs=libs, timeout=timeout)
        f_vm = ex.submit(cached_tool, root, loft, vm_src, par_env, ship=_stage_ship(), split_ship=_stage_ship(), libs=libs, timeout=timeout)
        return f_el.result(), f_mid.result(), f_vm.result()


def unified_front_tool(root, loft, role, env, *, timeout=3600, out=None):
    """Build only the needed decoupled self-host stage binary/binaries (`lil_elab`, `lil_middle`,
    `lil_vm`) in parallel and return an executable shim for `role` (`'run_front'`, `'elab'`,
    `'defs'`, `'scoped'`, or `'passed'`)."""
    root = os.path.abspath(root)
    libs = selfhost_lib_dirs(root)
    tool_env = {k: v for k, v in env.items() if k not in ("LOFT_NO_TEXT_BORROW", "LOFT_NO_CACHE")}
    tool_env["LOFT_NO_WARNINGS"] = "1"
    elab_src = os.path.join(root, "selfhost", "bench", "lil_elab.loft")
    mid_src = os.path.join(root, "selfhost", "bench", "lil_middle.loft")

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
        el_exe = cached_tool(root, loft, elab_src, tool_env, ship=_stage_ship(), split_ship=_stage_ship(), libs=libs, timeout=timeout)
        return _write_role_shim(os.path.dirname(el_exe), el_exe, "--elab")
    if role in ("defs", "scoped", "passed"):
        mid_exe = cached_tool(root, loft, mid_src, tool_env, ship=_stage_ship(), split_ship=_stage_ship(), libs=libs, timeout=timeout)
        return _write_role_shim(os.path.dirname(mid_exe), mid_exe, f"--{role}")

    el_exe, mid_exe, vm_exe = stage_tools(root, loft, env, timeout=timeout)

    driver_py = os.path.join(root, "selfhost", "bench", "lil_front_driver.py")
    h = hashlib.sha256()
    h.update(f"{el_exe}|{mid_exe}|{vm_exe}|".encode("utf-8"))
    _hash_file(h, driver_py)
    wrap_key = h.hexdigest()[:16]
    cache_base = os.environ.get("LOFT_TOOL_CACHE") or os.path.join(root, "target", "selfhost-tools")
    wrap_dir = os.path.join(cache_base, f"run_front-{wrap_key}")
    os.makedirs(wrap_dir, exist_ok=True)
    wrap_name = "run_front" + (".cmd" if os.name == "nt" else "")
    wrap_path = os.path.join(wrap_dir, wrap_name)
    if not os.path.isfile(wrap_path):
        tmp_w = os.path.join(wrap_dir, f".wrap-{os.getpid()}")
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
    _prune_tool_cache(cache_base, "run_front")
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
