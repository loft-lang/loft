#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Shared cross-tool oracle and stage-verdict cache for self-host gates and surveys (@PLN91).

Caches two content-addressed layers under `target/selfhost-tools/verdict-cache-v1/`:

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
"""
import argparse
import hashlib
import json
import os
import pickle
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
MAX_ORACLE_EPOCHS = 2
_MEMO_LOCK = threading.Lock()
_CLOSURES_MEMO = {}
_PROG_MEMO = {}
_FILE_LOCKS = {}


def enabled():
    return not os.environ.get("LOFT_NO_VERDICT_CACHE")


def cache_root(root=ROOT):
    base = os.environ.get("LOFT_TOOL_CACHE") or os.path.join(root, "target", "selfhost-tools")
    return os.path.join(base, f"verdict-cache-{CACHE_VERSION}")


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
    memo_key = (os.path.abspath(root), loft_sig, sw)
    with _MEMO_LOCK:
        cached = _CLOSURES_MEMO.get(memo_key)
    if cached is not None:
        return cached

    ho = hashlib.sha256()
    ho.update(scratch.loft_compiler_identity(root, loft_abs).encode("utf-8"))
    ho.update(b"\0")
    _walk_digest(ho, root, os.path.join(root, "default"))
    _walk_digest(ho, root, os.path.join(root, "src", "c"))
    oracle_d = ho.hexdigest()[:24]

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
        h.update(oracle_d.encode("utf-8"))
        h.update(repr(extra).encode("utf-8"))
        all_sources = set()
        for entry in entries:
            all_sources.update(scratch.transitive_loft_sources(root, entry, libs))
        for full in sorted(all_sources):
            h.update(os.path.relpath(full, root).encode("utf-8"))
            h.update(b"\0")
            _hash_path(h, full)
        return h.hexdigest()[:24]

    elab_rel = os.path.join("selfhost", "bench", "lil_elab.loft")
    mid_rel = os.path.join("selfhost", "bench", "lil_middle.loft")
    vm_rel = os.path.join("selfhost", "bench", "lil_vm.loft")
    res = {
        "oracle": oracle_d,
        "elab": closure_hash(elab_rel, extra=psw),
        "scope": closure_hash(mid_rel, extra=(ssw, scope_port)),
        "mid": closure_hash(mid_rel, extra=(rsw, scope_port)),
        "vm": closure_hash(vm_rel, extra=(rsw,)),
        "backend": closure_hash((mid_rel, vm_rel), extra=(rsw, scope_port)),
        "front": closure_hash((elab_rel, mid_rel, vm_rel), extra=(rsw, scope_port)),
        "cgen": closure_hash(os.path.join("selfhost", "front", "cgen.loft"), extra=(rsw, cgen_assume)),
        "psw_tag": _tag(psw),
        "ssw_tag": _tag(ssw),
        "rsw_tag": _tag(rsw),
        "scope_slot": f"scope:{_tag((ssw, scope_port))}",
        "front_slot": f"front:{_tag((rsw, scope_port))}",
        "backend_slot": f"front_on_rust_ir:{_tag((rsw, scope_port))}",
        "cgen_slot": f"cgen_run:{_tag((rsw, cgen_assume))}",
    }
    _prune_old_epochs(root, oracle_d)
    with _MEMO_LOCK:
        _CLOSURES_MEMO[memo_key] = res
    return res


def _prune_old_epochs(root, current_oracle):
    croot = cache_root(root)
    for sub in ("oracle", "verdicts"):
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


def prog_digest(path, libs=()):
    """Content digest of `realpath(path)` (including canonical path string for assert literals) and `libs`."""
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
        tmp_dir = os.path.dirname(os.path.abspath(dest_path))
        os.makedirs(tmp_dir, exist_ok=True)
        empty = os.path.join(tmp_dir, f".empty-{os.getpid()}.loft")
        with open(empty, "w", encoding="utf-8") as fh:
            fh.write("fn main() {}\n")
        try:
            subprocess.run([loft, empty], env={**env, "LOFT_EMIT_PARSED": dest_path},
                           capture_output=True, timeout=180)
        finally:
            if os.path.exists(empty):
                os.unlink(empty)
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


def read_verdicts(root, oracle_key, pk):
    if not enabled():
        return {}
    vpath = _verdict_file(root, oracle_key, pk)
    if not os.path.isfile(vpath):
        return {}
    with _lock_for(vpath):
        try:
            with open(vpath, encoding="utf-8") as fh:
                return json.load(fh)
        except Exception:
            return {}


def update_verdicts(root, oracle_key, pk, updates):
    if not enabled():
        return
    vpath = _verdict_file(root, oracle_key, pk)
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
    """Check cached `front` verdict, including cross-tool `elab` refusal / exact-IR bridge."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    all_v = read_verdicts(root, cl["oracle"], pk)
    frec = all_v.get(cl["front_slot"])
    if frec and frec.get("d") == cl["front"]:
        return frec.get("fv"), frec.get("what", [""])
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
    pk = prog_digest(path, libs)
    brec = read_verdicts(root, cl["oracle"], pk).get(cl["backend_slot"])
    return bool(brec and brec.get("d") == cl["backend"] and brec.get("fv") == "agree")


def set_front_verdict(root, loft, env, path, libs, fv, what, *, exact_elab=False):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    all_v = read_verdicts(root, cl["oracle"], pk)
    updates = {cl["front_slot"]: {"d": cl["front"], "fv": fv, "what": what}}
    erec = all_v.get("elab")
    is_exact = exact_elab or bool(erec and erec.get("d") == cl["elab"] and erec.get("v") == "agree")
    if fv == "agree" and is_exact:
        updates[cl["backend_slot"]] = {"d": cl["backend"], "fv": "agree"}
    elif fv == "refused" and what:
        updates["elab"] = {"d": cl["elab"], "v": "refused", "why": what[0]}
    update_verdicts(root, cl["oracle"], pk, updates)


def get_cgen_run_verdict(root, loft, env, path):
    cl = closures(root, loft, env)
    pk = prog_digest(path)
    rec = read_verdicts(root, cl["oracle"], pk).get(cl["cgen_slot"])
    if rec and rec.get("d") == cl["cgen"]:
        return rec.get("cv"), rec.get("cwhat", "")
    return None, None


def set_cgen_run_verdict(root, loft, env, path, cv, cwhat):
    cl = closures(root, loft, env)
    pk = prog_digest(path)
    update_verdicts(root, cl["oracle"], pk, {cl["cgen_slot"]: {"d": cl["cgen"], "cv": cv, "cwhat": cwhat}})


def get_cgen_unit_exec(root, loft, env, path, got_c_sha):
    cl = closures(root, loft, env)
    pk = prog_digest(path)
    rec = read_verdicts(root, cl["oracle"], pk).get("cgen_unit_exec")
    if rec and rec.get("c_sha") == got_c_sha:
        return rec.get("nrc"), rec.get("nout", ""), rec.get("nerr", "")
    return None


def set_cgen_unit_exec(root, loft, env, path, got_c_sha, nrc, nout, nerr):
    if nrc != 0:
        return
    cl = closures(root, loft, env)
    pk = prog_digest(path)
    update_verdicts(root, cl["oracle"], pk, {
        "cgen_unit_exec": {"c_sha": got_c_sha, "nrc": nrc, "nout": nout, "nerr": nerr}
    })


def get_lil_defined_verdict(root, loft, env, path, libs=()):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    all_v = read_verdicts(root, cl["oracle"], pk)
    frec = all_v.get("lil_def_front")
    crec = all_v.get("lil_def_comp")
    fr = frec.get("v") if frec and frec.get("d") == cl["front"] else None
    co_dig = f"{cl['front']}:{cl['cgen']}"
    co = crec.get("v") if crec and crec.get("d") == co_dig else None
    return fr, co


def set_lil_defined_verdict(root, loft, env, path, libs, fr, co):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    updates = {}
    if fr is not None:
        updates["lil_def_front"] = {"d": cl["front"], "v": fr}
    if co is not None:
        updates["lil_def_comp"] = {"d": f"{cl['front']}:{cl['cgen']}", "v": co}
    if updates:
        update_verdicts(root, cl["oracle"], pk, updates)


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


def tests_oracle(root, loft, path, libs, is_script, cwd, cenv, timeout, job_tmp=""):
    """Return `(rc, stdout, stderr)` of `loft --interpret` (script) or `loft --tests`, cached when deterministic."""
    cl = closures(root, loft, cenv)
    pk = prog_digest(path, libs)
    sw_keys = tuple(
        (k, v) for k, v in sorted(cenv.items())
        if k.startswith("LOFT_") and k not in (
            "LOFT_NO_CACHE", "LOFT_NO_VERDICT_CACHE", "LOFT_NO_TOOL_CACHE",
            "LOFT_NATIVE_CACHE_DIR", "LOFT_STDLIB_UNIT_DIR",
        )
    )
    mode = "script" if is_script else "tests"
    key = _sha256_bytes(f"{pk}|{mode}|{os.path.abspath(cwd)}|{sw_keys}".encode("utf-8"))[:24]
    cpath = _oracle_path(root, cl["oracle"], "tests_oc", key)
    hit = _read_zlib_pickle(cpath)
    if hit is not None:
        return hit
    flag = "--interpret" if is_script else "--tests"
    try:
        p = subprocess.run([loft, flag, path], capture_output=True, text=True, errors="replace",
                           env=cenv, timeout=timeout, cwd=cwd)
        rc, out, err = p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired:
        return -9, "", "timeout"
    combined = out + err
    if rc != -9 and (not job_tmp or job_tmp not in combined) and str(os.getpid()) not in combined:
        _write_zlib_pickle(cpath, (rc, out, err))
    return rc, out, err


def get_lil_raw_artifact(root, loft, env, path, libs, elab_sig):
    """Return `(row_line, raw_pair, raw_sha)` when `D_elab` and `elab_sig` match, else `None`."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    key = _sha256_bytes(f"{cl['elab']}|{pk}|{elab_sig}".encode("utf-8"))[:24]
    return _read_zlib_pickle(_oracle_path(root, cl["oracle"], "lil_raw", key))


def set_lil_raw_artifact(root, loft, env, path, libs, elab_sig, row_line, raw_pair, raw_sha):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    key = _sha256_bytes(f"{cl['elab']}|{pk}|{elab_sig}".encode("utf-8"))[:24]
    _write_zlib_pickle(_oracle_path(root, cl["oracle"], "lil_raw", key), (row_line, raw_pair, raw_sha))


def get_lil_closed_artifact(root, loft, env, closed_sha):
    """Return `(store_bytes, dschema_bytes)` for `closed_sha`, or `None`."""
    if not closed_sha:
        return None
    cl = closures(root, loft, env)
    return _read_zlib_pickle(_oracle_path(root, cl["oracle"], "lil_closed", closed_sha))


def set_lil_closed_artifact(root, loft, env, closed_sha, closed_pair):
    if not closed_sha:
        return
    cl = closures(root, loft, env)
    cpath = _oracle_path(root, cl["oracle"], "lil_closed", closed_sha)
    if not os.path.isfile(cpath):
        _write_zlib_pickle(cpath, closed_pair)


def get_lil_stage_chain(root, loft, env, path, libs=()):
    """Return `(cl, verdicts_dict)` for content-addressed stage lookup in `lil_check`."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    return cl, read_verdicts(root, cl["oracle"], pk)


def update_lil_stage_chain(root, loft, env, path, libs, updates):
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    update_verdicts(root, cl["oracle"], pk, updates)


def get_legacy_raw_artifact(root, loft, env, path, libs=()):
    """Return `(rc_el, err_el, raw_pair, raw_sha)` when `D_elab` matches for a legacy-plain file."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    key = _sha256_bytes(f"{cl['elab']}|{pk}".encode("utf-8"))[:24]
    return _read_zlib_pickle(_oracle_path(root, cl["oracle"], "leg_raw", key))


def set_legacy_raw_artifact(root, loft, env, path, libs, rc_el, err_el, raw_pair, raw_sha):
    if rc_el == -9:
        return
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    key = _sha256_bytes(f"{cl['elab']}|{pk}".encode("utf-8"))[:24]
    _write_zlib_pickle(_oracle_path(root, cl["oracle"], "leg_raw", key), (rc_el, err_el, raw_pair, raw_sha))


def get_legacy_by_closed(root, loft, env, path, libs, closed_sha):
    """Return `(fv, what)` when `closed_sha` and `D_vm` match the last legacy-plain run."""
    if not closed_sha:
        return None, None
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    rec = read_verdicts(root, cl["oracle"], pk).get("legacy_closed_vm")
    if rec and rec.get("closed") == closed_sha and rec.get("vm_d") == cl["vm"]:
        return rec.get("fv"), rec.get("what", [""])
    return None, None


def set_legacy_by_closed(root, loft, env, path, libs, closed_sha, fv, what):
    if not closed_sha or (fv == "fault" and what == ["timeout"]):
        return
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    update_verdicts(root, cl["oracle"], pk, {
        "legacy_closed_vm": {"closed": closed_sha, "vm_d": cl["vm"], "fv": fv, "what": what},
    })


def get_legacy_by_raw(root, loft, env, path, libs, raw_sha):
    """Return `(fv, what)` when `raw_sha` and `D_backend` match the last legacy-plain run."""
    if not raw_sha:
        return None, None
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    rec = read_verdicts(root, cl["oracle"], pk).get("legacy_raw_backend")
    if rec and rec.get("raw") == raw_sha and rec.get("bd") == cl["backend"]:
        return rec.get("fv"), rec.get("what", [""])
    return None, None


def set_legacy_by_raw(root, loft, env, path, libs, raw_sha, fv, what):
    if not raw_sha or (fv == "fault" and what == ["timeout"]):
        return
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    update_verdicts(root, cl["oracle"], pk, {
        "legacy_raw_backend": {"raw": raw_sha, "bd": cl["backend"], "fv": fv, "what": what},
    })


def get_lil_c_exec(root, loft, env, path, libs, c_key, exec_sig):
    """Return cached compiler-half verdict keyed by emitted-C hash `c_key` and `exec_sig`."""
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    rec = read_verdicts(root, cl["oracle"], pk).get("lil_c_exec")
    if rec and rec.get("c_key") == c_key and rec.get("sig") == exec_sig:
        return rec.get("v")
    return None


def set_lil_c_exec(root, loft, env, path, libs, c_key, exec_sig, verdict):
    """Persist deterministic compiler-half verdict `verdict` under emitted-C hash `c_key`."""
    if not verdict or "timeout" in verdict:
        return
    cl = closures(root, loft, env)
    pk = prog_digest(path, libs)
    update_verdicts(root, cl["oracle"], pk, {
        "lil_c_exec": {"c_key": c_key, "sig": exec_sig, "v": verdict},
    })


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
