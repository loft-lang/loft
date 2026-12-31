#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Shared cross-tool oracle and stage-verdict cache for self-host gates and surveys (@PLN91).

Caches two content-addressed layers under `target/selfhost-tools/verdict-cache-v2/`:

  1. Oracle layer (`oracle/<oracle_key>/`):
     Rust front-end / interpreter / C-emitter outputs (`std.store`, `LOFT_EMIT_PARSED` + `defs`,
     `LOFT_EMIT_SCOPED` + `defs`, `--emit-image` / `--emit-run-image`, `--native-emit` C unit,
     and deterministic `--interpret` output), keyed by `(loft_binary, default/, src/c/, switches)`
     plus the program's source and `--lib` closure.  Shared across `elab_gate.py`, `elab_probe.py`,
     `scope_survey.py`, `run_image_survey.py`, `cgen_survey.py`, and `lil_check.py`.

  2. Stage-verdict layer (`verdicts/<oracle_key>/<shard>/<prog_key>.json`):
     Per-stage verdicts keyed by each tool's transitive `.loft` module closure (`D_elab`,
     `D_scope`, `D_backend`, `D_front`, `D_cgen`) so:
     - editing `el_*.loft` or `scope_*.loft` reuses 100% of `cgen` (`compiler` half) verdicts;
     - `elab_gate` / `elab_probe` refusals and exact-IR agreements flow directly into `lil_check`;
     - when `D_backend` (scope + IR passes + bgen + runner) is unchanged and `elab` agrees on a
       program that previously passed `run_front`, bytecode re-execution is skipped;
     - when `D_cgen` changes, programs whose emitted `got.c` SHA-256 is unchanged skip `cc` + run.

Set `LOFT_NO_VERDICT_CACHE=1` to bypass all reads and writes.

`LOFT_LIL_KEEP_STAGES=1` (`lil_check.py --keep-stages`) keys `lil_check`'s own stage records
(`lil_raw`, `lil_raw_mid`, `lil_closed*`, `lil_def_*`) on what the self-hosted stages read
instead of on the Rust binary that built them: the tools' `.loft` closures, `default/`,
`src/c/` and the stdlib image (`set_std_digest`).  They live under `stages/<epoch>/`, so a Rust
rebuild that leaves those inputs alone keeps them.  The assumption it opts into: a change to
the Rust compiler outside `default/` and `src/c/` does not change what the self-hosted tools
compute.  `lil_check.py --cache-audit N` re-derives every Nth cached verdict to check it.
The records that compare against Rust's output carry that output's digest (`lil_check`).
"""
import argparse
import hashlib
import json
import os
import pickle
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
import scratch  # noqa: E402

CACHE_VERSION = "v2"
# What a compiled half's verdict stands for.  Move it when `lil_check` runs more, or other, units
# of a program: a verdict recorded before says nothing about them.
COMPILED_RUN = "main+functions"
MAX_ORACLE_EPOCHS = 2
_MEMO_LOCK = threading.Lock()
_CLOSURES_MEMO = {}
_PROG_MEMO = {}
_FILE_LOCKS = {}
_STD_DIGEST = ""
_TOOLS_BY = ""
_CACHE_ROOT_OVERRIDE = None
# `(kind, key)` of every stage record this process wrote: what `lil_check --cache-report` counts
# as filled this run rather than carried from an earlier one.
_WRITTEN = set()


def set_cache_root(path):
    """Redirect `cache_root()` to `path` for an isolated single-run stage cache (`None` restores default)."""
    global _CACHE_ROOT_OVERRIDE
    with _MEMO_LOCK:
        _CACHE_ROOT_OVERRIDE = path


def enabled():
    return not os.environ.get("LOFT_NO_VERDICT_CACHE")


def keep_stages():
    """`LOFT_LIL_KEEP_STAGES`: stage records keyed on the stages' inputs, not the Rust binary."""
    return os.environ.get("LOFT_LIL_KEEP_STAGES", "") not in ("", "0")


def set_tools_by(commit):
    """The commit whose loft built the tools in place of the one checked: part of every stage key,
    so that no verdict of such tools is taken for one of tools the checked loft built."""
    global _TOOLS_BY
    with _MEMO_LOCK:
        _TOOLS_BY = commit


def set_std_digest(digest):
    """The stdlib image every stage reads; part of the stage key under `keep_stages()`."""
    global _STD_DIGEST
    with _MEMO_LOCK:
        _STD_DIGEST = digest


# `(path, stage, outcome, why)` → the caller's report (`lil_check --cache-report`); off by default.
OBSERVER = None
_LSIG = {}


def observe(path, stage, outcome, why=""):
    if OBSERVER is not None:
        OBSERVER(path, stage, outcome, why)


def _observe_rec(path, stage, kind, pk, ok, why):
    """Report one record lookup: `carried` / `filled` on a hit, `ran` with `why` on a miss."""
    if OBSERVER is None:
        return
    if ok:
        observe(path, stage, "filled" if written_this_run(kind, pk) else "carried")
    else:
        observe(path, stage, "ran", why)


def legacy_sig(root, loft, env, path, libs, timeout=300):
    """`keep_stages()`: the digest of what a legacy-plain program's self-host stages read from
    the Rust build — its run and program images — and of the interpreter output they are judged
    against.  `None` when Rust timed out: nothing is cached on it.  Memoized per process."""
    cl = closures(root, loft, env)
    memo_key = (os.path.realpath(path), tuple(libs), cl["oracle"])
    with _MEMO_LOCK:
        if memo_key in _LSIG:
            return _LSIG[memo_key]
    src_dir = os.path.dirname(path)
    h = hashlib.sha256(b"legacy\0")
    ok_img, run_pair, store_pair, err_tail = front_images_oracle(root, loft, path, libs, src_dir, env, timeout)
    h.update(repr((ok_img, err_tail)).encode("utf-8"))
    for pair in (run_pair, store_pair):
        for part in (pair or (b"", b"")):
            h.update(_sha256_bytes(part or b"").encode("utf-8"))
    sig = None
    with tempfile.TemporaryDirectory(prefix="loft-lsig-") as job_tmp:
        rc, out, _ = interpret_oracle(root, loft, path, libs, src_dir, (), {**env, "TMPDIR": job_tmp}, timeout, job_tmp=job_tmp)
    if rc != -9:
        h.update(f"{rc}\0{out}".encode("utf-8", errors="replace"))
        sig = h.hexdigest()[:24]
    with _MEMO_LOCK:
        _LSIG[memo_key] = sig
    return sig


def _legacy_loc(root, loft, env, path, libs):
    """`(cl, verdict file, pk)` of a legacy-plain program's records; under `keep_stages()` the
    program key carries `legacy_sig`, and `None` when that could not be taken."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    if not cl.get("keep"):
        return cl, _verdict_file(root, cl["oracle"], pk), pk
    lsig = legacy_sig(root, loft, env, path, libs)
    if lsig is None:
        return None
    pk = _sha256_bytes(f"{pk}|{lsig}".encode("utf-8"))[:24]
    return cl, _stage_verdict_file(root, cl, pk), pk


def _note_written(kind, key):
    with _MEMO_LOCK:
        _WRITTEN.add((kind, key))


def written_this_run(kind, key):
    """Did this process write the stage record `(kind, key)`?"""
    with _MEMO_LOCK:
        return (kind, key) in _WRITTEN


def cache_root(root=ROOT):
    """The checkout's own, never the tools' shared cache: a record's key names the program by its
    path and leaves out the C compiler and the checking scripts, and only the newest epochs stay."""
    with _MEMO_LOCK:
        override = _CACHE_ROOT_OVERRIDE
    if override:
        return override
    return os.path.join(scratch.own_cache_base(root), f"verdict-cache-{CACHE_VERSION}")


def _lock_for(key):
    with _MEMO_LOCK:
        lk = _FILE_LOCKS.get(key)
        if lk is None:
            lk = threading.Lock()
            _FILE_LOCKS[key] = lk
        return lk


def _sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def _hash_path(h, path):
    with open(path, "rb") as fh:
        while True:
            chunk = fh.read(1 << 16)
            if not chunk:
                break
            h.update(chunk)


def _walk_digest(h, root, top):
    if not os.path.isdir(top):
        return
    for dirpath, dirnames, filenames in os.walk(top):
        dirnames[:] = sorted(d for d in dirnames if not d.startswith(".") and d != "__pycache__")
        for fn in sorted(filenames):
            if fn.endswith(scratch.SOURCE_EXTS):
                full = os.path.join(dirpath, fn)
                h.update(os.path.relpath(full, root).encode("utf-8"))
                h.update(b"\0")
                _hash_path(h, full)


def _parser_switches(env):
    return tuple((k, v) for k, v in sorted(env.items()) if k == "LOFT_LINK_WIDEN")


def _scope_oracle_switches(env):
    ignore = {
        "LOFT_NO_CACHE", "LOFT_NO_WARNINGS", "LOFT_NO_VERDICT_CACHE",
        "LOFT_NO_TOOL_CACHE", "LOFT_NO_TEXT_BORROW",
        "LOFT_NATIVE_CACHE_DIR", "LOFT_STDLIB_UNIT_DIR",
    }
    return tuple(
        (k, v) for k, v in sorted(env.items())
        if (k.startswith("LOFT_NO_") and k not in ignore) or k == "LOFT_LINK_WIDEN"
    )


def _rust_switches(env):
    ignore = {
        "LOFT_NO_CACHE", "LOFT_NO_WARNINGS", "LOFT_NO_VERDICT_CACHE",
        "LOFT_NO_TOOL_CACHE", "LOFT_NATIVE_CACHE_DIR", "LOFT_STDLIB_UNIT_DIR",
    }
    return tuple(
        (k, v) for k, v in sorted(env.items())
        if (k.startswith("LOFT_NO_") and k not in ignore) or k in ("LOFT_C_SPLIT_SHIP", "LOFT_LINK_WIDEN")
    )


def _relevant_switches(env):
    return (
        _rust_switches(env),
        env.get("LOFT_SCOPE_PORT", "0") != "0",
        env.get("LOFT_CGEN_ASSUME", ""),
    )


def _tag(obj):
    return _sha256_bytes(repr(obj).encode("utf-8"))[:8]


def closures(root, loft, env):
    """Return memoized dict of content digests `{oracle, elab, scope, backend, front, cgen, ...}`."""
    loft_abs = os.path.abspath(loft)
    try:
        st = os.stat(loft_abs)
        loft_sig = (loft_abs, st.st_size, st.st_mtime_ns)
    except OSError:
        loft_sig = (loft_abs, 0, 0)
    sw = _relevant_switches(env)
    keep = keep_stages()
    memo_key = (os.path.abspath(root), loft_sig, sw, keep, _STD_DIGEST if keep else "", _TOOLS_BY)
    with _MEMO_LOCK:
        cached = _CLOSURES_MEMO.get(memo_key)
    if cached is not None:
        return cached

    ho = hashlib.sha256()
    ho.update(scratch.loft_compiler_identity(root, loft_abs).encode("utf-8"))
    ho.update(b"\0")
    # A compiler outside the checkout names the standard library's files another way in the images
    # it writes, so its records are never those of the same bytes inside it.
    if os.path.commonpath((os.path.realpath(root), os.path.realpath(loft_abs))) != os.path.realpath(root):
        ho.update(b"outside\0")
    _walk_digest(ho, root, os.path.join(root, "default"))
    _walk_digest(ho, root, os.path.join(root, "src", "c"))
    oracle_d = ho.hexdigest()[:24]
    # The base of every tool closure: the Rust binary's oracle epoch, or under `keep_stages()`
    # only what the self-hosted stages read of it.
    if keep:
        hs = hashlib.sha256(b"keep-stages\0")
        _walk_digest(hs, root, os.path.join(root, "default"))
        _walk_digest(hs, root, os.path.join(root, "src", "c"))
        hs.update(_STD_DIGEST.encode("utf-8"))
        stage_d = hs.hexdigest()[:24]
    else:
        stage_d = oracle_d
    if _TOOLS_BY:
        stage_d = _sha256_bytes(f"{stage_d} by {_TOOLS_BY}".encode("utf-8"))[:24]

    libs = scratch.selfhost_lib_dirs(root)
    psw = _parser_switches(env)
    ssw = _scope_oracle_switches(env)
    rsw = _rust_switches(env)
    scope_port = env.get("LOFT_SCOPE_PORT", "0") != "0"
    cgen_assume = env.get("LOFT_CGEN_ASSUME", "")

    def closure_hash(entry_rels, extra=()):
        if isinstance(entry_rels, str):
            entry_rels = (entry_rels,)
        entries = [os.path.join(root, rel) for rel in entry_rels if os.path.isfile(os.path.join(root, rel))]
        if not entries:
            return "none"
        h = hashlib.sha256()
        h.update(stage_d.encode("utf-8"))
        h.update(repr(extra).encode("utf-8"))
        all_sources = set()
        for entry in entries:
            all_sources.update(scratch.transitive_loft_sources(root, entry, libs))
        for full in sorted(all_sources):
            h.update(os.path.relpath(full, root).encode("utf-8"))
            h.update(b"\0")
            _hash_path(h, full)
        return h.hexdigest()[:24]

    source = lambda name: os.path.normpath(scratch.tools()[name]["source"])
    elab_rel, mid_rel, vm_rel = map(source, scratch.STAGES)
    res = {
        "oracle": oracle_d,
        "stage": stage_d,
        "keep": keep,
        "elab": closure_hash(elab_rel, extra=psw),
        "scope": closure_hash(mid_rel, extra=(ssw, scope_port)),
        "mid": closure_hash(mid_rel, extra=(rsw, scope_port)),
        "vm": closure_hash(vm_rel, extra=(rsw,)),
        "backend": closure_hash((mid_rel, vm_rel), extra=(rsw, scope_port)),
        "front": closure_hash((elab_rel, mid_rel, vm_rel), extra=(rsw, scope_port)),
        "cgen": closure_hash(source("cgen"), extra=(rsw, cgen_assume)),
        "psw_tag": _tag(psw),
        "ssw_tag": _tag(ssw),
        "rsw_tag": _tag(rsw),
        "scope_slot": f"scope:{_tag((ssw, scope_port))}",
        "front_slot": f"front:{_tag((rsw, scope_port))}",
        "backend_slot": f"front_on_rust_ir:{_tag((rsw, scope_port))}",
        "cgen_slot": f"cgen_run:{_tag((rsw, cgen_assume))}",
    }
    _prune_old_epochs(root, oracle_d)
    if keep:
        _prune_old_epochs(root, stage_d, tops=("stages",))
    with _MEMO_LOCK:
        _CLOSURES_MEMO[memo_key] = res
    return res


def _prune_old_epochs(root, current_oracle, tops=("oracle", "verdicts")):
    croot = cache_root(root)
    for sub in tops:
        top = os.path.join(croot, sub)
        if not os.path.isdir(top):
            continue
        try:
            entries = []
            for name in os.listdir(top):
                full = os.path.join(top, name)
                if os.path.isdir(full) and not os.path.islink(full):
                    entries.append((os.stat(full).st_mtime, name, full))
            entries.sort(reverse=True)
            kept = 0
            for _, name, full in entries:
                if name == current_oracle or kept < MAX_ORACLE_EPOCHS - 1:
                    if name != current_oracle:
                        kept += 1
                else:
                    shutil.rmtree(full, ignore_errors=True)
        except OSError:
            pass


_PKG_MEMO = {}


def _package_root(p):
    """The package `p` (a file or a directory) belongs to: the nearest directory at or above it
    holding a `loft.toml`, below the checkout's root (the directory with `.git`); `None` outside
    any package."""
    d = os.path.dirname(p) if os.path.isfile(p) else p
    while True:
        if os.path.exists(os.path.join(d, ".git")):
            return None
        if os.path.isfile(os.path.join(d, "loft.toml")):
            return d
        up = os.path.dirname(d)
        if up == d:
            return None
        d = up


def _package_digest(pkg):
    """A package's sources and its `loft.lock`, whose pins name the registry copies its
    dependencies load (a registry version's directory never changes)."""
    with _MEMO_LOCK:
        hit = _PKG_MEMO.get(pkg)
    if hit is not None:
        return hit
    h = hashlib.sha256()
    _walk_digest(h, pkg, pkg)
    lock = os.path.join(pkg, "loft.lock")
    if os.path.isfile(lock):
        h.update(b"loft.lock\0")
        _hash_path(h, lock)
    out = h.hexdigest()
    with _MEMO_LOCK:
        _PKG_MEMO[pkg] = out
    return out


def prog_digest(path, libs=()):
    """Content digest of `realpath(path)` (including canonical path string for assert literals) and `libs`,
    and of the package each of them lies in (`_package_digest`): a program inside a package loads
    the package's files and its locked dependencies with no `--lib` naming them."""
    rp = os.path.realpath(path)
    try:
        st = os.stat(rp)
        sig = (rp, st.st_size, st.st_mtime_ns, tuple(sorted(os.path.abspath(d) for d in libs)))
    except OSError:
        sig = None
    if sig is not None:
        with _MEMO_LOCK:
            hit = _PROG_MEMO.get(sig)
        if hit is not None:
            return hit
    h = hashlib.sha256()
    h.update(rp.encode("utf-8"))
    h.update(b"\0")
    if os.path.isfile(rp):
        _hash_path(h, rp)
    for lib in sorted(os.path.abspath(d) for d in libs):
        if os.path.isdir(lib):
            _walk_digest(h, lib, lib)
    pkgs = {_package_root(x) for x in (rp, *(os.path.abspath(d) for d in libs))}
    for pkg in sorted(x for x in pkgs if x):
        h.update(pkg.encode("utf-8"))
        h.update(_package_digest(pkg).encode("utf-8"))
    out = h.hexdigest()[:24]
    if sig is not None:
        with _MEMO_LOCK:
            _PROG_MEMO[sig] = out
    return out


def _atomic_write_bytes(dest, raw):
    parent = os.path.dirname(dest)
    os.makedirs(parent, exist_ok=True)
    fd, tmp = tempfile.mkstemp(prefix=".tmp-", dir=parent)
    try:
        with os.fdopen(fd, "wb") as fh:
            fh.write(raw)
        os.replace(tmp, dest)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def _read_zlib_pickle(path):
    if not enabled() or not os.path.isfile(path):
        return None
    try:
        with open(path, "rb") as fh:
            return pickle.loads(zlib.decompress(fh.read()))
    except Exception:
        return None


def _write_zlib_pickle(path, obj):
    if not enabled():
        return
    try:
        raw = zlib.compress(pickle.dumps(obj, protocol=pickle.HIGHEST_PROTOCOL), level=1)
        _atomic_write_bytes(path, raw)
    except OSError:
        pass


def read_image_pair(path):
    """Read `(store_bytes, dschema_bytes)` for a `.store` / `.run` image (`@FR-S-Pair`)."""
    with open(path, "rb") as fh:
        data = fh.read()
    side_path = path + ".dschema"
    side = b""
    if os.path.isfile(side_path):
        with open(side_path, "rb") as fh:
            side = fh.read()
    return data, side


def write_image_pair(path, pair):
    """Write `(store_bytes, dschema_bytes)` to `path` and `path + '.dschema'` (`@FR-S-Pair`)."""
    data, side = pair if isinstance(pair, tuple) else (pair, b"")
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "wb") as fh:
        fh.write(data)
    if side:
        with open(path + ".dschema", "wb") as fh:
            fh.write(side)


def _oracle_path(root, oracle_key, kind, key):
    return os.path.join(cache_root(root), "oracle", oracle_key, kind, key[:2], f"{key}.zp")


def ensure_std_store(root, loft, env, dest_path):
    """Populate `dest_path` (+ `.dschema`) with `LOFT_EMIT_PARSED` of an empty program, cached across tools."""
    cl = closures(root, loft, env)
    key = cl["oracle"]
    cpath = _oracle_path(root, key, "std", f"{key}-{cl['psw_tag']}")
    with _lock_for(cpath):
        pair = _read_zlib_pickle(cpath)
        if pair is not None:
            write_image_pair(dest_path, pair)
            return True
        os.makedirs(os.path.dirname(os.path.abspath(dest_path)), exist_ok=True)
        # The image records the empty program's path: one fixed path keeps it the same bytes
        # for the same Rust build, which `keep_stages()` keys the stage records on.
        empty = os.path.join(cache_root(root), "std-src", "empty.loft")
        if not os.path.isfile(empty):
            _atomic_write_bytes(empty, b"fn main() {}\n")
        subprocess.run([loft, empty], env={**env, "LOFT_EMIT_PARSED": dest_path},
                       capture_output=True, timeout=180, cwd=root)
        if not os.path.isfile(dest_path):
            return False
        _write_zlib_pickle(cpath, read_image_pair(dest_path))
        return True


def parsed_oracle(root, loft, defs_exe, path, libs, std_path, env, *, trace_retpromo=False, state_trace=False):
    """Return `(ok, img_pair, r_stderr_str, defs_stdout_str, defs_stderr_str)` for `LOFT_EMIT_PARSED` + `defs`."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    mode = f"{pk}-{cl['psw_tag']}-rp{int(trace_retpromo)}-st{int(state_trace)}-tp{int(env.get('LOFT_DEFS_TEMPLATES') == '1')}"
    cpath = _oracle_path(root, cl["oracle"], "parsed", _sha256_bytes(mode.encode("utf-8"))[:24])
    hit = _read_zlib_pickle(cpath)
    if hit is not None:
        return hit
    lib_args = [a for d in libs for a in ("--lib", d)]
    run_env = dict(env, LOFT_NO_CACHE="1", LOFT_REPORT_CONTRACT="1", LOFT_TRACE_VARFLAGS="*")
    if trace_retpromo:
        run_env["LOFT_TRACE_RETPROMO"] = "1"
    if state_trace:
        run_env["LOFT_STATE_TRACE"] = "1"
    with tempfile.TemporaryDirectory(prefix="loft-oc-parsed-") as tmp:
        img = os.path.join(tmp, "p.store")
        r = subprocess.run([loft, *lib_args, path], env={**run_env, "LOFT_EMIT_PARSED": img},
                           capture_output=True, timeout=180)
        if r.returncode != 0 or not os.path.isfile(img):
            res = (False, (b"", b""), "", "", "")
            _write_zlib_pickle(cpath, res)
            return res
        img_pair = read_image_pair(img)
        defs_cmd = [defs_exe] if isinstance(defs_exe, str) else list(defs_exe)
        dr = subprocess.run([*defs_cmd, img, "program", std_path],
                            env={**env, "LOFT_REPORT_STATE": "1"},
                            capture_output=True, text=True, errors="replace", timeout=300)
        res = (True, img_pair, r.stderr.decode("utf-8", "replace"), dr.stdout, dr.stderr)
        _write_zlib_pickle(cpath, res)
        return res


def scoped_oracle(root, loft, defs_exe, path, libs, std_path, env):
    """Return `(ok, pre_pair, defs_post_stdout_str)` for `scope_survey.py`."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    mode = f"{pk}-{cl['ssw_tag']}-tp{int(env.get('LOFT_DEFS_TEMPLATES') == '1')}"
    cpath = _oracle_path(root, cl["oracle"], "scoped", _sha256_bytes(mode.encode("utf-8"))[:24])
    hit = _read_zlib_pickle(cpath)
    if hit is not None:
        return hit
    lib_args = [a for d in libs for a in ("--lib", d)]
    with tempfile.TemporaryDirectory(prefix="loft-oc-scoped-") as tmp:
        pre, post = os.path.join(tmp, "p.pre"), os.path.join(tmp, "p.post")
        for var, out in (("LOFT_EMIT_PARSED", pre), ("LOFT_EMIT_SCOPED", post)):
            r = subprocess.run([loft, *lib_args, path], env={**env, "LOFT_NO_CACHE": "1", var: out},
                               capture_output=True, timeout=180)
            if r.returncode != 0 or not os.path.isfile(out):
                res = (False, (b"", b""), "")
                _write_zlib_pickle(cpath, res)
                return res
        pre_pair = read_image_pair(pre)
        defs_cmd = [defs_exe] if isinstance(defs_exe, str) else list(defs_exe)
        o = subprocess.run([*defs_cmd, post, "program", std_path], env=env,
                           capture_output=True, text=True, errors="replace", timeout=300)
        res = (True, pre_pair, o.stdout)
        _write_zlib_pickle(cpath, res)
        return res


def front_images_oracle(root, loft, path, libs, src_dir, env, timeout):
    """Return `(ok, run_pair, store_pair, err_tail)` for `--emit-run-image` + `--emit-image`."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    cpath = _oracle_path(root, cl["oracle"], "front_img", _sha256_bytes(f"{pk}-{cl['rsw_tag']}".encode("utf-8"))[:24])
    hit = _read_zlib_pickle(cpath)
    if hit is not None:
        return hit
    lib_args = [a for d in libs for a in ("--lib", d)]
    with tempfile.TemporaryDirectory(prefix="loft-oc-fimg-") as tmp:
        img = os.path.join(tmp, "p.run")
        store = os.path.join(tmp, "p.store")
        p1 = subprocess.run([loft, *lib_args, "--emit-run-image", img, path],
                            capture_output=True, text=True, env=env, timeout=timeout, cwd=src_dir)
        if p1.returncode != 0 or not os.path.isfile(img):
            tail = (p1.stderr.strip().splitlines() or [""])[-1]
            return False, (b"", b""), (b"", b""), tail
        p2 = subprocess.run([loft, *lib_args, "--emit-image", store, path],
                            capture_output=True, text=True, env=env, timeout=timeout, cwd=src_dir)
        if p2.returncode != 0 or not os.path.isfile(store):
            tail = (p2.stderr.strip().splitlines() or [""])[-1]
            return False, (b"", b""), (b"", b""), tail
        res = (True, read_image_pair(img), read_image_pair(store), "")
        _write_zlib_pickle(cpath, res)
        return res


def interpret_oracle(root, loft, path, libs, cwd, tail, env, timeout, job_tmp=""):
    """Return `(rc, stdout, stderr)` of `loft --interpret`, cached when deterministic `rc == 0`."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    key = _sha256_bytes(f"{pk}|{cl['rsw_tag']}|{tuple(tail)}|{os.path.abspath(cwd)}".encode("utf-8"))[:24]
    cpath = _oracle_path(root, cl["oracle"], "interp", key)
    hit = _read_zlib_pickle(cpath)
    if hit is not None:
        return hit
    lib_args = [a for d in libs for a in ("--lib", d)]
    try:
        p = subprocess.run([loft, *lib_args, "--interpret", path, *tail],
                           capture_output=True, text=True, env=env, timeout=timeout, cwd=cwd)
        rc, out, err = p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired:
        return -9, "", "timeout"
    if rc == 0 and (not job_tmp or job_tmp not in out) and str(os.getpid()) not in out:
        _write_zlib_pickle(cpath, (rc, out, err))
    return rc, out, err


def want_c_oracle(root, loft, path, cwd, env, timeout):
    """Return `bytes | None` of `loft --native-c --native-emit want.c path`."""
    cl = closures(root, loft, env)
    pk = prog_digest(path)
    cpath = _oracle_path(root, cl["oracle"], "want_c", _sha256_bytes(f"{pk}-{cl['rsw_tag']}".encode("utf-8"))[:24])
    hit = _read_zlib_pickle(cpath)
    if hit is not None:
        return hit
    with tempfile.TemporaryDirectory(prefix="loft-oc-wantc-") as tmp:
        want = os.path.join(tmp, "want.c")
        try:
            p = subprocess.run([loft, "--native-c", "--native-emit", want, path],
                               capture_output=True, text=True, env=env, timeout=timeout, cwd=cwd)
        except subprocess.TimeoutExpired:
            return None
        if p.returncode != 0 or not os.path.isfile(want):
            return None
        with open(want, "rb") as fh:
            data = fh.read()
        _write_zlib_pickle(cpath, data)
        return data


def _verdict_file(root, oracle_key, pk):
    return os.path.join(cache_root(root), "verdicts", oracle_key, pk[:2], f"{pk}.json")


def _stage_verdict_file(root, cl, pk):
    """Where `lil_check`'s stage records for program `pk` live: `stages/<epoch>/` under
    `keep_stages()`, else the oracle epoch's verdict file, as before."""
    if cl.get("keep"):
        return os.path.join(cache_root(root), "stages", cl["stage"], "verdicts", pk[:2], f"{pk}.json")
    return _verdict_file(root, cl["oracle"], pk)


def _stage_art_path(root, cl, kind, key):
    if cl.get("keep"):
        return os.path.join(cache_root(root), "stages", cl["stage"], "art", kind, key[:2], f"{key}.zp")
    return _oracle_path(root, cl["oracle"], kind, key)


def read_verdicts(root, oracle_key, pk):
    return _read_vfile(_verdict_file(root, oracle_key, pk))


def _read_vfile(vpath):
    if not enabled():
        return {}
    if not os.path.isfile(vpath):
        return {}
    with _lock_for(vpath):
        try:
            with open(vpath, encoding="utf-8") as fh:
                return json.load(fh)
        except Exception:
            return {}


def update_verdicts(root, oracle_key, pk, updates):
    _update_vfile(_verdict_file(root, oracle_key, pk), updates)


def _update_vfile(vpath, updates):
    if not enabled():
        return
    with _lock_for(vpath):
        cur = {}
        if os.path.isfile(vpath):
            try:
                with open(vpath, encoding="utf-8") as fh:
                    cur = json.load(fh)
            except Exception:
                cur = {}
        cur.update(updates)
        try:
            _atomic_write_bytes(vpath, json.dumps(cur, separators=(",", ":")).encode("utf-8"))
        except OSError:
            pass


def get_elab_verdict(root, loft, env, path, libs=()):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    rec = read_verdicts(root, cl["oracle"], pk).get("elab")
    if rec and rec.get("d") == cl["elab"]:
        return rec.get("v"), rec.get("why", "")
    return None, ""


def get_elab_full_verdict(root, loft, env, path, libs=()):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    rec = read_verdicts(root, cl["oracle"], pk).get("elab")
    if rec and rec.get("d") == cl["elab"] and "fns" in rec:
        fns = {k: tuple(v) if isinstance(v, list) else v for k, v in rec.get("fns", {}).items()}
        why = rec.get("whys")
        if why is None:
            w = rec.get("why", "")
            why = [w] if w else []
        return rec.get("v"), why, fns
    return None, None, None


def set_elab_verdict(root, loft, env, path, libs, verdict, why="", *, whys=None, fns=None):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    entry = {"d": cl["elab"], "v": verdict, "why": why}
    if whys is not None:
        entry["whys"] = list(whys)
    if fns is not None:
        entry["fns"] = fns
    update_verdicts(root, cl["oracle"], pk, {"elab": entry})


def get_scope_verdict(root, loft, env, path, libs=()):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    rec = read_verdicts(root, cl["oracle"], pk).get(cl["scope_slot"])
    if rec and rec.get("d") == cl["scope"]:
        fns = {k: tuple(v) if isinstance(v, list) else v for k, v in rec.get("fns", {}).items()}
        for k, (fv, detail) in list(fns.items()):
            if isinstance(detail, list):
                fns[k] = (fv, tuple(detail))
        return rec.get("v"), fns
    return None, None


def set_scope_verdict(root, loft, env, path, libs, verdict, fns):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    update_verdicts(root, cl["oracle"], pk, {cl["scope_slot"]: {"d": cl["scope"], "v": verdict, "fns": fns}})


def get_front_verdict(root, loft, env, path, libs=()):
    """Check cached `front` verdict, including cross-tool `elab` refusal / exact-IR bridge.
    Under `keep_stages()` only the front's own record answers: the `elab` bridge compares with
    Rust's pre-scope IR, which `legacy_sig` does not digest."""
    loc = _legacy_loc(root, loft, env, path, libs)
    if loc is None:
        observe(path, "l-front", "ran", "Rust run timed out")
        return None, None
    cl, vfile, pk = loc
    all_v = _read_vfile(vfile)
    frec = all_v.get(cl["front_slot"])
    if frec and frec.get("d") == cl["front"]:
        _observe_rec(path, "l-front", cl["front_slot"], pk, True, "")
        return frec.get("fv"), frec.get("what", [""])
    _observe_rec(path, "l-front", cl["front_slot"], pk, False,
                 "self-host tool changed" if frec else ("no record (or Rust images changed)" if cl.get("keep") else "no record"))
    if cl.get("keep"):
        return None, None
    erec = all_v.get("elab")
    if erec and erec.get("d") == cl["elab"]:
        ev = erec.get("v")
        if ev == "refused":
            return "refused", [erec.get("why", "")[:100]]
        if ev == "agree":
            brec = all_v.get(cl["backend_slot"])
            if brec and brec.get("d") == cl["backend"] and brec.get("fv") == "agree":
                return "agree", [""]
    return None, None


def can_fast_verify_via_elab(root, loft, env, path, libs=()):
    """True when `D_backend` already passed `run_front` on Rust's exact pre-scope IR for `path`."""
    cl = closures(root, loft, env)
    if cl.get("keep"):
        return False
    pk = prog_digest(path, libs)
    brec = read_verdicts(root, cl["oracle"], pk).get(cl["backend_slot"])
    return bool(brec and brec.get("d") == cl["backend"] and brec.get("fv") == "agree")


def set_front_verdict(root, loft, env, path, libs, fv, what, *, exact_elab=False):
    loc = _legacy_loc(root, loft, env, path, libs)
    if loc is None:
        return
    cl, vfile, pk = loc
    updates = {cl["front_slot"]: {"d": cl["front"], "fv": fv, "what": what}}
    _note_written(cl["front_slot"], pk)
    if cl.get("keep"):
        _update_vfile(vfile, updates)
        return
    all_v = read_verdicts(root, cl["oracle"], pk)
    erec = all_v.get("elab")
    is_exact = exact_elab or bool(erec and erec.get("d") == cl["elab"] and erec.get("v") == "agree")
    if fv == "agree" and is_exact:
        updates[cl["backend_slot"]] = {"d": cl["backend"], "fv": "agree"}
    elif fv == "refused" and what:
        updates["elab"] = {"d": cl["elab"], "v": "refused", "why": what[0]}
    update_verdicts(root, cl["oracle"], pk, updates)


def get_cgen_run_verdict(root, loft, env, path, quiet=False):
    cl = closures(root, loft, env)
    pk = prog_digest(path)
    rec = read_verdicts(root, cl["oracle"], pk).get(cl["cgen_slot"])
    ok = bool(rec and rec.get("d") == cl["cgen"])
    if not quiet:
        _observe_rec(path, "l-cgen", cl["cgen_slot"], pk, ok,
                     "no record for this Rust build" if not rec else "cgen tool changed")
    if ok:
        return rec.get("cv"), rec.get("cwhat", "")
    return None, None


def set_cgen_run_verdict(root, loft, env, path, cv, cwhat):
    cl = closures(root, loft, env)
    pk = prog_digest(path)
    update_verdicts(root, cl["oracle"], pk, {cl["cgen_slot"]: {"d": cl["cgen"], "cv": cv, "cwhat": cwhat}})
    _note_written(cl["cgen_slot"], pk)


def get_cgen_unit_exec(root, loft, env, path, got_c_sha):
    """The run of a generated C unit, keyed on the unit's bytes: under `keep_stages()` it
    outlives a Rust rebuild, as the run depends on the unit, `src/c/` and the C compiler."""
    cl = closures(root, loft, env)
    pk = prog_digest(path)
    rec = _read_vfile(_stage_verdict_file(root, cl, pk)).get("cgen_unit_exec")
    ok = bool(rec and rec.get("c_sha") == got_c_sha)
    _observe_rec(path, "l-cc", "cgen_unit_exec", pk, ok, "unit changed" if rec else "no record")
    if ok:
        return rec.get("nrc"), rec.get("nout", ""), rec.get("nerr", "")
    return None


def set_cgen_unit_exec(root, loft, env, path, got_c_sha, nrc, nout, nerr):
    if nrc != 0:
        return
    cl = closures(root, loft, env)
    pk = prog_digest(path)
    _update_vfile(_stage_verdict_file(root, cl, pk), {
        "cgen_unit_exec": {"c_sha": got_c_sha, "nrc": nrc, "nout": nout, "nerr": nerr}
    })
    _note_written("cgen_unit_exec", pk)


def lil_def_digests(cl, osig=""):
    """The keys of a program's final verdicts: the front's, and the compiler half's.  Under
    `keep_stages()` both carry `osig`, the digest of the Rust output they were judged against."""
    tail = f"|{osig}" if cl.get("keep") else ""
    return f"{cl['front']}{tail}", f"{cl['front']}:{cl['cgen']}:{COMPILED_RUN}{tail}"


def lil_def_why(rec, want):
    """Why a final-verdict record does not answer: `no record`, or the key field that moved."""
    if not rec:
        return "no record"
    got = rec.get("d", "")
    if got == want:
        return ""
    if "|" in want and got.split("|")[0] == want.split("|")[0]:
        return "Rust output changed"
    return "self-host tool changed"


def _of_a_failed_run(rec):
    """Says this kept record that a run broke off: Rust's own, a tool that ended by itself
    (`fault exit 2`, a stage's bare `exit 2`), or a unit that did not build?"""
    if not isinstance(rec, dict):
        return False
    said = str(rec.get("v") or rec.get("fr") or rec.get("co") or rec.get("stop") or "")
    return "oracle exit" in said or said.startswith(("oracle-fail", "not measured", "fault", "nobuild", "exit ", "refused (exit "))


def _stage_records(root, cl, pk):
    """A program's kept stage verdicts, without those of a run that broke off: they are asked
    again, since what that run lacked (time, memory, a tool handed on) stands in no key."""
    recs = _read_vfile(_stage_verdict_file(root, cl, pk))
    return {k: r for k, r in recs.items() if not _of_a_failed_run(r)}


def get_lil_defined_verdict(root, loft, env, path, libs=(), osig=""):
    cl = closures(root, loft, env)
    if cl.get("keep") and osig is None:
        return None, None
    pk = prog_digest(path, libs)
    all_v = _stage_records(root, cl, pk)
    frec = all_v.get("lil_def_front")
    crec = all_v.get("lil_def_comp")
    fd, cd = lil_def_digests(cl, osig)
    fr = frec.get("v") if frec and frec.get("d") == fd else None
    co = crec.get("v") if crec and crec.get("d") == cd else None
    return fr, co


def lil_defined_why(root, loft, env, path, libs=(), osig=""):
    """`lil_def_why` of the front's final verdict for a program."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    return lil_def_why(_read_vfile(_stage_verdict_file(root, cl, pk)).get("lil_def_front"), lil_def_digests(cl, osig)[0])


def set_lil_defined_verdict(root, loft, env, path, libs, fr, co, osig=""):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    fd, cd = lil_def_digests(cl, osig)
    updates = {}
    if fr is not None:
        updates["lil_def_front"] = {"d": fd, "v": fr}
    if co is not None:
        updates["lil_def_comp"] = {"d": cd, "v": co}
    if updates:
        _update_vfile(_stage_verdict_file(root, cl, pk), updates)
        for k in updates:
            _note_written(k, pk)


def image_pair_sha(path, prefix=b""):
    """Return 24-hex-char SHA-256 over `prefix`, `path`, and `path + '.dschema'` (`''` when missing)."""
    if not path or not os.path.isfile(path):
        return ""
    h = hashlib.sha256()
    if prefix:
        h.update(prefix)
        h.update(b"\0")
    _hash_path(h, path)
    h.update(b"\0")
    side = path + ".dschema"
    if os.path.isfile(side):
        _hash_path(h, side)
    return h.hexdigest()[:24]


# What `lil_check` hands every program it runs (its tools, the images a test reads), on the Rust
# side as on the port's: a test that runs `lil_loft.py` would build the compiler instead.
HANDED = {}
# This run's failed Rust runs.  They are not kept on disk: the key does not name `HANDED`, so a
# failure for want of a tool would outlive its cure.
_FAILED_RUNS = {}


def tests_oracle(root, loft, path, libs, is_script, cwd, cenv, timeout, job_tmp="", native=False, user_args=()):
    """Return `(rc, stdout, stderr)` of `loft --interpret` (script/plain) or `loft --tests`, with `native`
    of the program `loft` compiles, cached when deterministic."""
    cl = closures(root, loft, cenv)
    pk = prog_digest(path, libs)
    sw_keys = tuple(
        (k, v) for k, v in sorted(cenv.items())
        if k.startswith("LOFT_") and k not in (
            "LOFT_NO_CACHE", "LOFT_NO_VERDICT_CACHE", "LOFT_NO_TOOL_CACHE",
            "LOFT_NATIVE_CACHE_DIR", "LOFT_STDLIB_UNIT_DIR",
        )
    )
    mode = ("script" if is_script else "tests") + ("-native" if native else "")
    args_part = f"|{tuple(user_args)}" if (is_script and user_args) else ""
    key = _sha256_bytes(f"{pk}|{mode}{args_part}|{os.path.abspath(cwd)}|{sw_keys}".encode("utf-8"))[:24]
    cpath = _oracle_path(root, cl["oracle"], "tests_oc", key)
    hit = _FAILED_RUNS.get(cpath) or _read_zlib_pickle(cpath)
    if hit is not None and (hit[0] == 0 or cpath in _FAILED_RUNS):
        return hit
    # A test file's own `@ARGS` give way to a published package of the module's name; the flags do not.
    lib_flags = [a for d in libs for a in ("--lib", d)]
    tail_args = list(user_args) if is_script else []
    flags = [*lib_flags, *(["--tests"] if not is_script else []), *(["--native"] if native else ["--interpret"] if is_script else [])]
    try:
        p = subprocess.run([loft, *flags, path, *tail_args], capture_output=True, text=True, errors="replace",
                           env={**cenv, **HANDED}, timeout=timeout, cwd=cwd)
        rc, out, err = p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired:
        return -9, "", "timeout"
    combined = out + err
    if rc not in (0, -9):
        _FAILED_RUNS[cpath] = (rc, out, err)
    elif rc == 0 and (not job_tmp or job_tmp not in combined) and str(os.getpid()) not in combined:
        _write_zlib_pickle(cpath, (rc, out, err))
    return rc, out, err


def _lil_raw_key(cl, pk, elab_sig):
    return _sha256_bytes(f"{cl['elab']}|{pk}|{elab_sig}".encode("utf-8"))[:24]


def get_lil_raw_artifact(root, loft, env, path, libs, elab_sig):
    """Return `(row_line, raw_pair, raw_sha)` when `D_elab` and `elab_sig` match, else `None`."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    return _read_zlib_pickle(_stage_art_path(root, cl, "lil_raw", _lil_raw_key(cl, pk, elab_sig)))


def lil_raw_written_this_run(root, loft, env, path, libs, elab_sig):
    cl = closures(root, loft, env)
    return written_this_run("lil_raw", _lil_raw_key(cl, prog_digest(path, libs), elab_sig))


def set_lil_raw_artifact(root, loft, env, path, libs, elab_sig, row_line, raw_pair, raw_sha):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    key = _lil_raw_key(cl, pk, elab_sig)
    _write_zlib_pickle(_stage_art_path(root, cl, "lil_raw", key), (row_line, raw_pair, raw_sha))
    _note_written("lil_raw", key)


def get_lil_closed_artifact(root, loft, env, closed_sha):
    """Return `(store_bytes, dschema_bytes)` for `closed_sha`, or `None`."""
    if not closed_sha:
        return None
    cl = closures(root, loft, env)
    return _read_zlib_pickle(_stage_art_path(root, cl, "lil_closed", closed_sha))


def set_lil_closed_artifact(root, loft, env, closed_sha, closed_pair):
    if not closed_sha:
        return
    cl = closures(root, loft, env)
    cpath = _stage_art_path(root, cl, "lil_closed", closed_sha)
    if not os.path.isfile(cpath):
        _write_zlib_pickle(cpath, closed_pair)


def get_lil_stage_chain(root, loft, env, path, libs=()):
    """Return `(cl, verdicts_dict)` for content-addressed stage lookup in `lil_check`."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    return cl, _stage_records(root, cl, pk)


def update_lil_stage_chain(root, loft, env, path, libs, updates):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    _update_vfile(_stage_verdict_file(root, cl, pk), updates)
    for k in updates:
        _note_written(k, pk)


def stage_written_this_run(path, libs, kind):
    """Did this process write stage record `kind` of the program?"""
    return written_this_run(kind, prog_digest(path, libs))


def get_legacy_raw_artifact(root, loft, env, path, libs=()):
    """Return `(rc_el, err_el, raw_pair, raw_sha)` when `D_elab` matches for a legacy-plain file."""
    loc = _legacy_loc(root, loft, env, path, libs)
    if loc is None:
        return None
    cl, _, pk = loc
    key = _sha256_bytes(f"{cl['elab']}|{pk}".encode("utf-8"))[:24]
    hit = _read_zlib_pickle(_stage_art_path(root, cl, "leg_raw", key))
    _observe_rec(path, "l-elab", "leg_raw", key, hit is not None, "no record for this elaborator and program")
    return hit


def set_legacy_raw_artifact(root, loft, env, path, libs, rc_el, err_el, raw_pair, raw_sha):
    if rc_el == -9:
        return
    loc = _legacy_loc(root, loft, env, path, libs)
    if loc is None:
        return
    cl, _, pk = loc
    key = _sha256_bytes(f"{cl['elab']}|{pk}".encode("utf-8"))[:24]
    _write_zlib_pickle(_stage_art_path(root, cl, "leg_raw", key), (rc_el, err_el, raw_pair, raw_sha))
    _note_written("leg_raw", key)


def get_legacy_by_closed(root, loft, env, path, libs, closed_sha):
    """Return `(fv, what)` when `closed_sha` and `D_vm` match the last legacy-plain run."""
    if not closed_sha:
        return None, None
    loc = _legacy_loc(root, loft, env, path, libs)
    if loc is None:
        return None, None
    cl, vfile, pk = loc
    rec = _read_vfile(vfile).get("legacy_closed_vm")
    ok = bool(rec and rec.get("closed") == closed_sha and rec.get("vm_d") == cl["vm"])
    _observe_rec(path, "l-vm", "legacy_closed_vm", pk, ok,
                 "no record" if not rec else ("vm tool changed" if rec.get("vm_d") != cl["vm"] else "closed image changed"))
    if ok:
        return rec.get("fv"), rec.get("what", [""])
    return None, None


def set_legacy_by_closed(root, loft, env, path, libs, closed_sha, fv, what):
    if not closed_sha or (fv == "fault" and what == ["timeout"]):
        return
    loc = _legacy_loc(root, loft, env, path, libs)
    if loc is None:
        return
    cl, vfile, pk = loc
    _note_written("legacy_closed_vm", pk)
    _update_vfile(vfile, {
        "legacy_closed_vm": {"closed": closed_sha, "vm_d": cl["vm"], "fv": fv, "what": what},
    })


def get_legacy_by_raw(root, loft, env, path, libs, raw_sha):
    """Return `(fv, what)` when `raw_sha` and `D_backend` match the last legacy-plain run."""
    if not raw_sha:
        return None, None
    loc = _legacy_loc(root, loft, env, path, libs)
    if loc is None:
        return None, None
    cl, vfile, pk = loc
    rec = _read_vfile(vfile).get("legacy_raw_backend")
    ok = bool(rec and rec.get("raw") == raw_sha and rec.get("bd") == cl["backend"])
    _observe_rec(path, "l-mid", "legacy_raw_backend", pk, ok,
                 "no record" if not rec else ("middle or vm tool changed" if rec.get("bd") != cl["backend"] else "elaborated image changed"))
    if ok:
        return rec.get("fv"), rec.get("what", [""])
    return None, None


def set_legacy_by_raw(root, loft, env, path, libs, raw_sha, fv, what):
    if not raw_sha or (fv == "fault" and what == ["timeout"]):
        return
    loc = _legacy_loc(root, loft, env, path, libs)
    if loc is None:
        return
    cl, vfile, pk = loc
    _note_written("legacy_raw_backend", pk)
    _update_vfile(vfile, {
        "legacy_raw_backend": {"raw": raw_sha, "bd": cl["backend"], "fv": fv, "what": what},
    })


def get_lil_c_exec(root, loft, env, path, libs, c_key, exec_sig):
    """Return cached compiler-half verdict keyed by emitted-C hash `c_key` and `exec_sig`."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    rec = _read_vfile(_stage_verdict_file(root, cl, pk)).get("lil_c_exec")
    ok = bool(rec and rec.get("c_key") == c_key and rec.get("sig") == exec_sig)
    _observe_rec(path, "cc", "lil_c_exec", pk, ok,
                 "no record" if not rec else ("unit changed" if rec.get("c_key") != c_key else "run settings changed"))
    if ok:
        return rec.get("v")
    return None


def set_lil_c_exec(root, loft, env, path, libs, c_key, exec_sig, verdict):
    """Persist deterministic compiler-half verdict `verdict` under emitted-C hash `c_key`."""
    if not verdict or "timeout" in verdict:
        return
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    _update_vfile(_stage_verdict_file(root, cl, pk), {
        "lil_c_exec": {"c_key": c_key, "sig": exec_sig, "v": verdict},
    })
    _note_written("lil_c_exec", pk)


def _dir_stats(top):
    files, total = 0, 0
    if not os.path.isdir(top):
        return 0, 0
    for dirpath, _, filenames in os.walk(top):
        for fn in filenames:
            try:
                total += os.path.getsize(os.path.join(dirpath, fn))
                files += 1
            except OSError:
                pass
    return files, total


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("action", nargs="?", default="status", choices=["status", "clear"],
                    help="show cache size/entries or clear the cache")
    o = ap.parse_args()
    croot = cache_root(ROOT)
    if o.action == "clear":
        shutil.rmtree(croot, ignore_errors=True)
        print(f"cleared {os.path.relpath(croot, ROOT)}")
        return 0
    ofiles, obytes = _dir_stats(os.path.join(croot, "oracle"))
    vfiles, vbytes = _dir_stats(os.path.join(croot, "verdicts"))
    print(f"cache: {os.path.relpath(croot, ROOT)} (enabled={enabled()})")
    print(f"  oracle:   {ofiles:5d} entries, {obytes / (1024 * 1024):.1f} MiB")
    print(f"  verdicts: {vfiles:5d} programs, {vbytes / (1024 * 1024):.1f} MiB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
