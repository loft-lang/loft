#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Rust-free runner for `selfhost/tests/*.loft` (@PLN254 Part 7 row 4).

Builds the loader fixture (`prog.store` and `not.store`) and — when a test reads
`LOFT_SELFHOST_KERNELS` — the 35 kernel artefacts (`.store`, `.run`, `.slots`, `.c`,
`.ctypes`, `.cdflt`) exclusively through the self-hosted CLI (`selfhost/bench/lil_loft.py`:
`lil_elab`, `lil_middle`, `lil_vm`, and `cgen`), then runs every `selfhost/tests/*.loft`
file on the self-hosted runner (or `--native-c` when `LOFT_SELFHOST_BACKEND=--native-c`).
"""
import argparse
import concurrent.futures
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

try:
    import fcntl
except ImportError:  # Windows has none: two runs at once may both build.
    fcntl = None

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
LIL_LOFT = HERE / "lil_loft.py"
SELFHOST_DIR = ROOT / "selfhost"
TESTS_DIR = SELFHOST_DIR / "tests"
KERNELS_DIR = SELFHOST_DIR / "kernels"
DEFAULT_DIR = ROOT / "default"

KINDS = (
    "SCALAR", "TEXT", "STRUCT", "VECTOR", "ENUM", "CHILD",
    "HASH", "INDEX", "ORDERED", "RADIX", "TRIE", "DBREF",
)


def _numbers(text: str) -> list[str]:
    out = []
    for tok in text.replace("{", ",").replace("}", ",").split(","):
        s = tok.strip()
        if s:
            out.append(s)
    return out


def c_default_images(c_text: str) -> str:
    rows = []
    for line in c_text.splitlines():
        if not line.startswith("static const uint8_t loft_dflt_"):
            continue
        rest = line[len("static const uint8_t loft_dflt_"):]
        if "[" not in rest or "= {" not in rest:
            continue
        tp, rest2 = rest.split("[", 1)
        _, list_part = rest2.split("= {", 1)
        bytes_list = [
            t.strip()
            for t in list_part.rstrip(";").rstrip("}").split(",")
            if t.strip()
        ]
        rows.append(f"{tp} {' '.join(bytes_list)}")
    return "\n".join(rows)


def c_type_table(c_text: str) -> str:
    fields: dict[str, list[str]] = {}
    variants: dict[str, list[str]] = {}
    keys: dict[str, list[str]] = {}
    rows: list[str] = []
    for line in c_text.splitlines():
        if line.startswith("static const loft_key ") and "[] = " in line:
            name, list_s = line[len("static const loft_key "):].split("[] = ", 1)
            n = _numbers(list_s.rstrip(";"))
            keys[name] = [",".join(n[i:i + 3]) for i in range(0, len(n), 3)]
            continue
        if line.startswith("static const uint16_t ") and "[] = " in line:
            name, list_s = line[len("static const uint16_t "):].split("[] = ", 1)
            if name.startswith("loft_variants"):
                variants[name] = _numbers(list_s.rstrip(";"))
            continue
        if line.startswith("static const loft_fld ") and "[] = " in line:
            name, list_s = line[len("static const loft_fld "):].split("[] = ", 1)
            n = _numbers(list_s.rstrip(";"))
            fields[name] = [",".join(n[i:i + 6]) for i in range(0, len(n), 6)]
            continue
        t = line.lstrip()
        if t.startswith("[") and "] = {" in t and "LOFT_T_" in t:
            tp, body = t[1:].split("] = {", 1)
            parts = _numbers(body.rstrip(","))
            kind_name = parts[0].removeprefix("LOFT_T_")
            kind_idx = KINDS.index(kind_name)
            out = f"{tp} {kind_idx} {parts[1]} {parts[2]} {parts[3]} {parts[6]} {parts[9]}"
            if parts[4] in fields:
                cnt = int(parts[3]) if parts[3].isdigit() else 0
                for fld in fields[parts[4]][:cnt]:
                    out += f" {fld}"
            if parts[5] in variants and variants[parts[5]]:
                out += " variants=" + ",".join(variants[parts[5]])
            if parts[7] in keys and keys[parts[7]]:
                out += " keys=" + ";".join(keys[parts[7]])
            rows.append(out)
    return "\n".join(rows)


def _lil_cmd(*args: str) -> list[str]:
    return [sys.executable, str(LIL_LOFT), "--local-tools", *args]


def _built_once(cache_dir: Path, build_fn) -> Path:
    cache_dir.parent.mkdir(parents=True, exist_ok=True)
    lock_path = cache_dir.with_suffix(".lock")
    with open(lock_path, "w", encoding="utf-8") as lf:
        if fcntl is not None:
            fcntl.flock(lf.fileno(), fcntl.LOCK_EX)
        try:
            ready = cache_dir / "READY"
            if not ready.is_file():
                if cache_dir.exists():
                    shutil.rmtree(cache_dir, ignore_errors=True)
                cache_dir.mkdir(parents=True, exist_ok=True)
                build_fn(cache_dir)
                ready.write_bytes(b"")
        finally:
            if fcntl is not None:
                fcntl.flock(lf.fileno(), fcntl.LOCK_UN)
    return cache_dir


def _kernels_key() -> str:
    h = hashlib.sha256()
    for folder in (KERNELS_DIR, DEFAULT_DIR):
        for p in sorted(f for f in folder.glob("*.loft") if f.is_file()):
            h.update(str(p.relative_to(ROOT)).encode("utf-8"))
            h.update(b"\0")
            h.update(p.read_bytes())
            h.update(b"\0")
    return h.hexdigest()[:16]


def _emit_one_kernel(source: Path, kernels_out: Path, base_env: dict[str, str]) -> None:
    stem = source.stem
    env = {**base_env, "LOFT_NO_CACHE": "1"}
    for cmd, label in (
        (_lil_cmd("--emit-image", str(kernels_out / f"{stem}.store"), str(source)), f"emit-image {stem}"),
        (_lil_cmd("--emit-run-image", str(kernels_out / f"{stem}.run"), str(source)), f"emit-run-image {stem}"),
        (_lil_cmd("introspect", "--show-slots", "--slots-out", str(kernels_out / f"{stem}.slots"), str(source)), f"introspect {stem}"),
    ):
        r = subprocess.run(cmd, cwd=ROOT, env=env, capture_output=True, text=True)
        if r.returncode != 0:
            raise RuntimeError(f"{label} failed (exit {r.returncode}):\n{r.stdout}\n{r.stderr}")
    c_path = kernels_out / f"{stem}.c"
    c_env = {**env, "LOFT_NO_COMPLETE_WRITE": "1"}
    rc_c = subprocess.run(_lil_cmd("--emit-c", str(c_path), str(source)), cwd=ROOT, env=c_env, capture_output=True, text=True)
    if rc_c.returncode != 0 or not c_path.is_file():
        raise RuntimeError(f"emit-c {stem} failed (exit {rc_c.returncode}):\n{rc_c.stdout}\n{rc_c.stderr}")
    c_src = c_path.read_text(encoding="utf-8", errors="replace")
    (kernels_out / f"{stem}.ctypes").write_text(c_type_table(c_src), encoding="utf-8")
    (kernels_out / f"{stem}.cdflt").write_text(c_default_images(c_src), encoding="utf-8")


def ensure_kernel_images(base_env: dict[str, str], jobs: int) -> Path:
    tmp_root = Path(os.environ.get("TMPDIR") or tempfile.gettempdir())
    cache_dir = tmp_root / f"lil-selfhost-kernels-{_kernels_key()}"

    def _build(out_dir: Path) -> None:
        sources = sorted(f for f in KERNELS_DIR.glob("*.loft") if f.is_file())
        workers = max(1, min(jobs, 8, len(sources)))
        with concurrent.futures.ThreadPoolExecutor(workers) as pool:
            futs = [pool.submit(_emit_one_kernel, src, out_dir, base_env) for src in sources]
            for fut in futs:
                fut.result()

    return _built_once(cache_dir, _build)


def _module_libs_for(test_path: Path, shim_lib: Path) -> list[str]:
    file_name = test_path.name
    src = test_path.read_text(encoding="utf-8", errors="replace")
    args_out: list[str] = []
    for m in re.finditer(r"^\s*//\s*@ARGS:\s*(.+)$", src, re.M):
        toks = m.group(1).split()
        i = 0
        while i < len(toks):
            if toks[i] == "--lib" and i + 1 < len(toks):
                p = Path(toks[i + 1])
                args_out.extend(["--lib", str(p if p.is_absolute() else (ROOT / p))])
                i += 2
            else:
                args_out.append(toks[i])
                i += 1
    if args_out:
        return args_out
    if file_name == "cgen_wide_ledger_test.loft":
        return ["--lib", str(ROOT / "lib" / "loft_ir" / "src"), "--lib", str(ROOT / "lib" / "loft_cgen" / "src")]
    if file_name.startswith("cgen_"):
        return ["--lib", str(ROOT / "lib" / "loft_cgen" / "src")]
    if file_name == "backslash_path_test.loft":
        return ["--lib", str(ROOT / "selfhost" / "src"), "--lib", str(ROOT / "lib" / "process" / "src")]
    if file_name == "superseded_lib_test.loft":
        return ["--lib", str(ROOT / "lib" / "process" / "src")]
    if file_name.startswith("registry_"):
        return ["--lib", str(ROOT / "selfhost" / "src")]
    uses = {m.group(1) for m in re.finditer(r"^\s*use\s+([A-Za-z0-9_]+)\s*;", src, re.M)}
    dirs: list[Path] = []
    def _add(p: Path) -> None:
        if p not in dirs:
            dirs.append(p)
    if "loft_ir" in uses or "loft_vm" in uses:
        _add(shim_lib)
    pkg_map = {
        "crt": ROOT / "selfhost" / "crt" / "src",
        "loft_syntax": ROOT / "lib" / "loft_syntax" / "src",
        "loft_testkit": ROOT / "lib" / "loft_testkit" / "src",
        "loft_ir": ROOT / "lib" / "loft_ir" / "src",
        "loft_opt": ROOT / "lib" / "loft_opt" / "src",
        "loft_bgen": ROOT / "lib" / "loft_bgen" / "src",
        "loft_vm": ROOT / "lib" / "loft_vm" / "src",
        "loft_cgen": ROOT / "lib" / "loft_cgen" / "src",
        "process": ROOT / "lib" / "process" / "src",
    }
    for u in sorted(uses):
        if u in pkg_map:
            _add(pkg_map[u])
    if "loft_ir" in uses or "loft_vm" in uses:
        _add(ROOT / "selfhost" / "crt" / "src")
        _add(ROOT / "lib" / "loft_ir" / "src")
    if "loft_cgen" in uses:
        _add(ROOT / "lib" / "loft_ir" / "src")
        _add(ROOT / "lib" / "loft_opt" / "src")
    if "loft_bgen" in uses or "loft_opt" in uses:
        _add(ROOT / "lib" / "loft_ir" / "src")
    known_mods = set(pkg_map) | {"ir", "load", "lower", "frame", "narrow", "types", "run", "state", "fill_run"}
    if any(u not in known_mods and (ROOT / "selfhost" / "src" / f"{u}.loft").is_file() for u in uses):
        _add(ROOT / "selfhost" / "src")
        _add(ROOT / "selfhost" / "crt" / "src")
        _add(ROOT / "lib" / "loft_syntax" / "src")
        _add(ROOT / "lib" / "loft_ir" / "src")
        _add(ROOT / "lib" / "process" / "src")
    if not dirs:
        dirs = list(pkg_map.values()) + [ROOT / "selfhost" / "src"]
    out: list[str] = []
    for d in dirs:
        out.extend(["--lib", str(d)])
    return out


def run_one_test_file(test_path: Path, base_env: dict[str, str], shim_lib: Path, shared_image: Path, shared_not_image: Path, kernels_dir: Path | None, backend: str) -> tuple[str, bool, str]:
    file_name = test_path.name
    tmp = Path(tempfile.mkdtemp(prefix=f"lil_selfhost_{test_path.stem}_"))
    try:
        kdir = kernels_dir if kernels_dir is not None else (tmp / "no-kernels")
        cmd = _lil_cmd("test")
        if backend:
            cmd.append(backend)
        cmd.extend(_module_libs_for(test_path, shim_lib))
        cmd.append(f"tests/{file_name}")
        env = {
            **base_env,
            "LOFT_SELFHOST_IMAGE": str(shared_image),
            "LOFT_SELFHOST_KERNELS": str(kdir),
            "LOFT_SELFHOST_NOT_AN_IMAGE": str(shared_not_image),
            "LOFT_TIMEOUT": os.environ.get("LOFT_TIMEOUT", "600"),
        }
        res = subprocess.run(cmd, cwd=SELFHOST_DIR, env=env, capture_output=True, text=True)
        combined = f"{res.stdout}\n{res.stderr}"
        ok = res.returncode == 0 and ("passed" in res.stdout or "\tok\t" in res.stdout or "ok " in res.stdout) and "FAIL" not in combined
        return file_name, ok, combined.strip()
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main() -> int:
    ap = argparse.ArgumentParser(description="Run selfhost/tests/*.loft without Rust.")
    ap.add_argument("files", nargs="*", help="Specific test filenames (default: all selfhost/tests/*.loft)")
    ap.add_argument("--backend", default=os.environ.get("LOFT_SELFHOST_BACKEND", "--native"), help="Backend flag (default: --native; pass '' for interpreter)")
    ap.add_argument("--jobs", type=int, default=max(1, min(8, (os.cpu_count() or 2) - 1)))
    a = ap.parse_args()

    all_on_disk = sorted(p for p in TESTS_DIR.glob("*.loft") if p.is_file())
    if a.files:
        wanted = set(a.files)
        selected = [
            p for p in all_on_disk
            if p.name in wanted or str(p) in wanted or f"selfhost/tests/{p.name}" in wanted or f"tests/{p.name}" in wanted
        ]
    else:
        selected = all_on_disk

    if not selected:
        print("run_selfhost_tests: no matching test files found", file=sys.stderr)
        return 1

    os.environ.setdefault("LOFT_LIL_STAGE_TOOL_BUILD", "ship")
    base_env = dict(os.environ)
    if not os.environ.get("LOFT_LIL_BIN"):
        sys.path.insert(0, str(HERE))
        import lil_loft  # noqa: E402
        _, runner, cgen, std, _ = lil_loft._find_tools()
        base_env["LOFT_LIL_RUNNER"] = runner
        base_env["LOFT_LIL_CGEN"] = cgen
        base_env["LOFT_LIL_STD_STORE"] = std
    else:
        warm_res = subprocess.run(_lil_cmd("--version"), cwd=ROOT, env=base_env, capture_output=True, text=True)
        if warm_res.returncode != 0:
            print(warm_res.stderr, file=sys.stderr)
            return 1

    needs_kernels = any("LOFT_SELFHOST_KERNELS" in p.read_text(encoding="utf-8", errors="replace") for p in selected)
    kernels_dir = ensure_kernel_images(base_env, a.jobs) if needs_kernels else None

    shared_tmp = Path(tempfile.mkdtemp(prefix="lil_selfhost_prog_"))
    try:
        shim_lib = shared_tmp / "shim_lib"
        shim_lib.mkdir(parents=True, exist_ok=True)
        (shim_lib / "loft_ir.loft").write_text("pub use ir::*;\n", encoding="utf-8")
        (shim_lib / "loft_vm.loft").write_text("use crt;\nuse state_ops;\n", encoding="utf-8")
        prog = shared_tmp / "prog.loft"
        prog.write_text('fn twice(n: integer) -> integer { n * 2 }\nfn main() { println("{twice(21)}"); }\n', encoding="utf-8")
        shared_image = shared_tmp / "prog.store"
        shared_not_image = shared_tmp / "not.store"
        shared_not_image.write_bytes(b"not a store")
        em = subprocess.run(
            _lil_cmd("--emit-image", str(shared_image), str(prog)),
            cwd=ROOT, env={**base_env, "LOFT_NO_CACHE": "1"}, capture_output=True, text=True,
        )
        if em.returncode != 0:
            print(f"run_selfhost_tests: emit-image failed:\n{em.stdout}\n{em.stderr}", file=sys.stderr)
            return 1

        failures = 0
        workers = max(1, min(a.jobs, len(selected)))
        with concurrent.futures.ThreadPoolExecutor(workers) as pool:
            futs = [pool.submit(run_one_test_file, p, base_env, shim_lib, shared_image, shared_not_image, kernels_dir, a.backend) for p in selected]
            for fut in futs:
                fname, ok, detail = fut.result()
                if ok:
                    print(f"  ok    selfhost/tests/{fname}")
                else:
                    failures += 1
                    print(f"  FAIL  selfhost/tests/{fname}\n{detail}", file=sys.stderr)
    finally:
        shutil.rmtree(shared_tmp, ignore_errors=True)

    print(f"selfhost tests: {len(selected) - failures} of {len(selected)} file(s) passed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
