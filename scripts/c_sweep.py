#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The C backend against the interpreter, over the corpus (@PLN200 B5).

    scripts/c_sweep.py                  # every program scripts/corpus_files.sh lists
    scripts/c_sweep.py FILE...          # these programs
    scripts/c_sweep.py --verbose        # also every differing program's two outputs
    scripts/c_sweep.py --asan           # build with AddressSanitizer and UBSan: a report is a defect
    scripts/c_sweep.py --all            # every refusal reason and every refused program, not the
                                        # top 25 reasons with five programs each
    scripts/c_sweep.py --mode default   # one macro mode (strict, default, verify) instead of all
    scripts/c_sweep.py --shard K/N      # shard K of N, balanced by scripts/c_sweep_costs.tsv (each
                                        # program's measured sweep time); every N-th program
                                        # from offset K where that file is absent
    scripts/c_sweep.py --write-costs    # after the sweep, file each program's total time into
                                        # scripts/c_sweep_costs.tsv (merged with the rows kept)
    LOFT_CSWEEP_CACHE=<dir>             # reuse each program's C result while its unit, links,
                                        # compiler and flags are unchanged (the interpreter
                                        # always runs); LOFT_CSWEEP_PRUNE=1 drops the rest
    scripts/c_sweep.py --stderr         # also compare stderr: a fault's message, its `-->` line,
                                        # excerpt and call chain (the oracle runs --no-warnings)
    scripts/c_sweep.py --log            # also compare the runtime log: each side writes its own
                                        # file (LOFT_LOG_CONF) and the records, timestamps aside,
                                        # must be the interpreter's — a recoverable fault's Warn
                                        # line (`@FR-E-Report`) included
    scripts/c_sweep.py --poison         # the store poison modes instead: the C built with
                                        # -DLOFT_POISON / -DLOFT_POISON_CLAIM against the
                                        # interpreter run under LOFT_POISON=1 / LOFT_POISON_CLAIM=1,
                                        # and claim-unwritten: poisoned C claims against the
                                        # plain interpreter (a read of a byte nobody wrote)
    scripts/c_sweep.py --strict-stores  # store lifetime made exact: the C built with
                                        # -DLOFT_STRICT_STORES against the interpreter under
                                        # LOFT_STRICT_STORES=1 (a use after free or a store never
                                        # freed exits 1 on either side)
    scripts/c_sweep.py --keyed-verify   # the keyed fast paths checked: the C built with
                                        # -DLOFT_KEYED_VERIFY against the interpreter under
                                        # LOFT_KEYED_VERIFY=1
    scripts/c_sweep.py --copy-check     # every deep copy's nested lengths compared with the
                                        # source's on both sides (LOFT_COPY_CHECK): a
                                        # `[copy_check]` warning on one side alone differs
    scripts/c_sweep.py --wasm           # the C built for wasm32-wasi by clang and run under
                                        # wasmtime instead (LOFT_WASM_CC names another clang)
    scripts/c_sweep.py --android        # each program built as an Android app through the C
                                        # (`loft --native-c --native-android`) and run on the
                                        # device `adb` reaches — an emulator — one at a time;
                                        # `--baseline FILE` fails on any change from the listed
                                        # programs that do not match yet, `--write-baseline FILE`
                                        # writes that list (doc/claude/plans/106-android-build-
                                        # target/c-backend.md, A1)
    scripts/c_sweep.py --m32            # the C built as 32-bit x86 (gcc -m32) and run natively
    scripts/c_sweep.py --riscv32        # the C built for 32-bit RISC-V Linux by zig cc and run
                                        # under qemu-riscv32 (LOFT_RISCV32_CC names another cc)
    LOFT_BIN=<loft> scripts/c_sweep.py  # another build (default target/release/loft)

Every run also files each program's times (bench/portal/local/c_sweep/<modes>.tsv) and lists
the programs much slower than the last sweep of the same modes, and the compiled ones slower
than the interpreter — a report beside the verdict, never part of it.  Those times also set
each run's time limit: three times its last (and at least ten seconds more); a run past it is
killed and counted `slow`, so a hang shows in seconds.  `--no-limit` runs everything to the
300 s bound.

For each program: `loft --emit-c` writes it as C, `cc` builds it in each macro mode of
src/c/loft_cc.h — `-DLOFT_STRICT` (pure C99, `-pedantic -Werror`), the default, and
`-DLOFT_VERIFY` (every proof the generator relied on checked again) — and each build's stdout
and exit status are compared with `loft --interpret`'s (a printed `store_memory()` report's
lines aside: they name the interpreter's own stores); a program without `main` is its tests,
and the C's exit status is compared with `loft --tests`'s.  A mode changes speed, never a
value, so a difference between modes is a defect of a macro's fallback.  Every program lands
in one bucket:

  match     the backend carries it and the C answers what the interpreter answers
  differ    carried, and the answers differ — a defect of the C backend
  cc-error  carried, and the C does not compile — a defect of the C backend
  sanitizer (--asan) carried, and the C program trips a sanitizer — a defect of the C backend
  refused   not carried yet; the reasons are ranked by count — the ranking is the next work —
            each with the programs it refused (all of them in <scratch>/refused.tsv)

Exit 1 when any program differs or fails to compile, else 0.  Needs `cc` on PATH.
"""
import concurrent.futures
import hashlib
import os
import pickle
import re
import subprocess
import sys
import tempfile
import threading
import time
import shutil
import zlib
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LOFT = os.environ.get("LOFT_BIN") or str(ROOT / "target" / "release" / "loft")
# The host's C compiler as the driver picks it (`c_driver::cc_program`): LOFT_CC, else CC, else cc.
HOST_CC = os.environ.get("LOFT_CC") or os.environ.get("CC") or "cc"
CC = [HOST_CC, "-std=c11", "-O1", "-DLOFT_CALL_CHAIN", "-pthread"] + (["-ldl"] if sys.platform.startswith("linux") else [])
# After the objects, where a gcc link resolves it (`platform::c_system_link_libs`).
SYSTEM_LIBS = ["-lws2_32", "-lcrypt32"] if sys.platform == "win32" else []
# MSVC's `cl` (or `clang-cl`), told apart by name as the driver tells it (`c_driver::dialect`):
# the same flags in its spelling (`c_driver::msvc_args`).  Run it from a developer prompt.
MSVC = Path(HOST_CC).stem.lower() in ("cl", "clang-cl")


def msvc_args(gnu: list[str]) -> list[str]:
    spelled = {"-std=c11": "/std:c11", "-w": "/W0", "-Wall": "/W3", "-Werror": "/WX",
               "-O0": "/Od", "-Og": "/O1", "-O1": "/O1", "-O2": "/O2", "-O3": "/O2", "-g": "/Z7"}
    out = []
    for f in gnu:
        if f in spelled:
            out.append(spelled[f])
        elif f in ("-pthread", "-ldl", "-lm", "-pedantic") or f.startswith("-W"):
            continue
        elif f.startswith("-D"):
            out.append("/D" + f[2:])
        elif f.startswith("-l"):
            out.append(f[2:] + ".lib")
        else:
            out.append(f)
    return out


def host_build(flags: list[str], c: str, exe: str, links: list[str]) -> list[str]:
    """The host compiler's command for `c` into `exe`."""
    # The main thread's stack the driver gives a program on Windows (`platform::c_main_stack_args`,
    # 8 MiB as on Linux): `cl` takes `/F<bytes>`, MinGW's linker `--stack`.
    if MSVC:
        return [HOST_CC, "/nologo", f"/F{8 << 20}"] + msvc_args(CC[1:] + flags) + \
            [c, f"/Fe:{exe}.exe", f"/Fo:{exe}.obj"] + msvc_args(links)
    stack = [f"-Wl,--stack,{8 << 20}"] if sys.platform == "win32" else []
    # `-lm` after the shim archives, as the driver links them: a static archive's math calls
    # (an OGG decoder's `cos`) resolve only against a library named after it.
    return CC + flags + [c, "-o", exe] + links + ["-lm"] + SYSTEM_LIBS + stack
# `default` is built as `loft --native` builds, at -O1.  The other two are about what the C MEANS
# (no compiler extension left, every proof checked again), and gcc's -Og compiles the same unit in
# half the time: the compiles are nearly all of a sweep.
MODES = {
    "strict": ["-Og", "-DLOFT_STRICT", "-pedantic", "-Werror"],
    "default": ["-w"],
    "verify": ["-Og", "-DLOFT_VERIFY", "-w"],
}
# The store's own falsifiers, which a sanitizer cannot be: a store is one allocation, so a read
# of a freed store, of a record a growth moved, or of a claim nothing wrote is valid memory to
# it.  Each mode is the C's build flag beside the switch the interpreter honours the same way.
POISON_MODES = {
    "poison": (["-DLOFT_POISON", "-w"], {"LOFT_POISON": "1"}),
    "poison-claim": (["-DLOFT_POISON_CLAIM", "-w"], {"LOFT_POISON_CLAIM": "1"}),
    # The C runtime zeroes no claim (`@FR-H-Claim`): its claims filled with poison against the
    # PLAIN interpreter, so a caller that reads a byte it never wrote answers the poison where
    # the interpreter answers its own bytes.  (`poison-claim` poisons both sides, and a read of
    # an unwritten byte then reads the same poison on each.)
    "claim-unwritten": (["-DLOFT_POISON_CLAIM", "-w"], None),
}
# `--strict-stores`: store lifetime made exact on both sides — no freed slot made again, an
# access through a freed store reported, a store live at exit reported, either one exit 1
# (`LOFT_STRICT_STORES`).  A program clean on the interpreter and failing on the C is a C
# store that died early or never died; the reverse, one the C does not see.
STRICT_MODES = {
    "strict-stores": (["-DLOFT_STRICT_STORES", "-w"], {"LOFT_STRICT_STORES": "1"}),
}
# `--keyed-verify`: every keyed fast path checked against its general form on both sides
# (`LOFT_KEYED_VERIFY`) — a disagreement stops the run, so a program that differs is one whose
# fast path answered what the general one does not.
VERIFY_MODES = {
    "keyed-verify": (["-DLOFT_KEYED_VERIFY", "-w"], {"LOFT_KEYED_VERIFY": "1"}),
    # `--copy-check`: after every deep copy each nested collection's length compared with its
    # source's (`LOFT_COPY_CHECK`); it warns and goes on, so a `[copy_check]` line on one side
    # alone is the difference.
    "copy-check": (["-DLOFT_COPY_CHECK", "-w"], {"LOFT_COPY_CHECK": "1"}),
}
# `-g1`: the line tables a report's `file:line` frames need, without the full debug info that
# doubled each compile (8.7 s against 4.5 s on a mid-size program) — and compiling is the whole
# of an ASan shard's time, its runs taking hundredths of a second.
ASAN = ["-g1", "-fsanitize=address,undefined", "-fno-omit-frame-pointer", "-fno-sanitize-recover=all"]
# `--wasm`: the same unit for wasm32-wasi.  The runtime's recoverable faults use setjmp, which
# wasm has through the exception-handling proposal (clang's `-wasm-enable-sjlj` in its standard
# encoding — clang 22's default is the legacy `try`, which wasmtime refuses — wasmtime's
# `exceptions`, wasi-libc's libsetjmp); `clock` and `signal` are WASI's emulation libraries.  Needs clang, lld,
# wasi-libc and the wasm32 compiler-rt (Ubuntu: clang lld wasi-libc libclang-rt-dev-wasm32).
WASM_CC = [os.environ.get("LOFT_WASM_CC") or "clang", "--target=wasm32-wasi", "-std=c11", "-O1", "-w",
           "-mllvm", "-wasm-enable-sjlj", "-mllvm", "-wasm-use-legacy-eh=false",
           "-D_WASI_EMULATED_PROCESS_CLOCKS", "-D_WASI_EMULATED_SIGNAL"]
# wasm-ld reserves a 64 KiB stack by default; a native program has Linux's 8 MiB, and a deep
# recursion that fits there ran off the bottom of the wasm one (a fault at an address past the
# end of linear memory).
WASM_LIBS = ["-Wl,-z,stack-size=8388608", "-lm", "-lsetjmp", "-lwasi-emulated-process-clocks",
             "-lwasi-emulated-signal"]
# @PLN204 — the two 32-bit legs.  `--m32`: the unit as ILP32 x86 (`gcc -m32`, Ubuntu's
# gcc-multilib), run natively.  `--riscv32`: as 32-bit RISC-V Linux, the Tanmatsu's ISA, by
# `zig cc -target riscv32-linux-musl` (LOFT_RISCV32_CC names another compiler) and run under
# `qemu-riscv32` (Ubuntu's qemu-user).  Both build the unit with its shims' sources, as wasm does.
M32_CC = ["cc", "-m32", "-std=c11", "-O1", "-DLOFT_CALL_CHAIN", "-pthread", "-w"] + \
    (["-ldl"] if sys.platform.startswith("linux") else [])
RV32_CC = (os.environ.get("LOFT_RISCV32_CC") or
           f"{shutil.which('zig') or '/snap/bin/zig'} cc -target riscv32-linux-musl").split() + \
    ["-std=c11", "-O1", "-DLOFT_CALL_CHAIN", "-w"]
CROSS = {"m32": M32_CC, "riscv32": RV32_CC}


def wasm_run(wasm: str, cwd: Path, tmpdir: str) -> list[str]:
    """wasmtime over `wasm`, with the program's directory reachable both as `.` and under its
    own absolute path — resolved, as the runtime normalises the directory it anchors a relative
    path at — the shared temporary directory and the program's own (`tmpdir`, its TMPDIR)
    under their own paths, and the host's environment, as a native run reaches them."""
    tmp = os.path.realpath(tempfile.gettempdir())
    cwd = cwd.resolve()
    # The host's environment, every variable inherited as a native run inherits it.
    env = [a for k in sorted(os.environ) if k not in ("TMPDIR", "LOFT_SOURCE_DIR") for a in ("--env", k)]
    return ["wasmtime", "-W", "exceptions=y", "--dir=.", f"--dir={cwd}::{cwd}",
            f"--dir={tmp}::{tmp}", f"--dir={tmpdir}::{tmpdir}", "--env", f"TMPDIR={tmpdir}",
            "--env", f"LOFT_SOURCE_DIR={cwd}",
            *env, wasm]
HAS_MAIN = re.compile(r"^\s*(pub\s+)?fn\s+main\s*\(", re.M)
# A `#cwd` program (`loft` @PLN9) opts out of program-relative paths: it reads and writes
# relative to the PROCESS's working directory, which the test harness sets to the workspace
# root.  Run from the program's own directory instead, every such path missed on BOTH sides,
# and an oracle and a C build that both fail every load scored as a match — the golden-image
# readers among them, whose whole point is what they load.
CWD_DIRECTIVE = re.compile(r"^\s*#cwd\b", re.M)


def corpus() -> list[str]:
    # `corpus.py`, the Python twin of `corpus_files.sh`: Windows resolves a bare `bash` to
    # System32's WSL launcher first, whose UTF-16 answer is no list of files.  Sorted whole,
    # as the shell list's `LC_ALL=C sort`.
    sys.path.insert(0, str(ROOT / "scripts"))
    from corpus import corpus_files
    # Each path relative to the root, the suite's as `../loft-suite/…` — the shell list's.
    from corpus import rel
    return sorted(rel(p).replace(os.sep, "/") for p in corpus_files())


# The interpreter is the oracle, and the slowest of the runs: a program near a minute on it
# (tests/scripts/2177-…, ~60 s alone) timed out under a full sweep's load and read as a differ.
ORACLE_TIMEOUT = 300


def run(cmd, timeout, cwd=None, env=None):
    try:
        r = subprocess.run(cmd, capture_output=True, timeout=timeout, cwd=cwd,
                           env={**os.environ, "LOFT_TIMEOUT": str(timeout), **(env or {})})
        return r.returncode, r.stdout, r.stderr
    except subprocess.TimeoutExpired:
        return "timeout", b"", b""


def timed(cmd, timeout, cwd=None, env=None):
    """`run`, and the wall seconds it took (the whole timeout for one that ran out)."""
    t0 = time.monotonic()
    out = run(cmd, timeout, cwd=cwd, env=env)
    return out, (timeout if out[0] == "timeout" else time.monotonic() - t0)


def reason(stderr: bytes) -> str:
    """The refusal without the function's name: `name: why` → `why`, numbers folded."""
    line = stderr.decode(errors="replace").strip().split("\n")[-1]
    why = line.split("yet: ", 1)[-1]
    why = why.split(": ", 1)[-1] if ": " in why else why
    return re.sub(r"\d+", "N", why)


REPORT = re.compile(rb"^stores: \d+ live \|.*(\n  #\d+ .* bc:\d+)*$", re.M)


def unreported(out: bytes) -> bytes:
    """A program's stdout without the lines of a printed `store_memory()` report: they name
    the interpreter's own stores (its value stack, its constants) and its bytecode positions,
    which no compiled program has.  The programs that read the report's counts check those
    themselves."""
    return REPORT.sub(b"<store report>", out)


# The lines only the interpreter's process writes: Rust's panic preamble around a fault it
# reports through a panic (the store ceiling), the backtrace hint after it, and the compile-time
# `advice:` notes the driver prints before a program runs (a `--native-c` run prints them too,
# from the driver, never from the binary the sweep runs).
INTERP_ONLY = re.compile(
    rb"^(thread '.*' \(\d+\) panicked at .*|note: run with `RUST_BACKTRACE.*|advice: .*)\n", re.M)


def scrubbed(err: bytes) -> bytes:
    return INTERP_ONLY.sub(b"", err).strip(b"\n")


def log_config(tmp: str, side: str) -> dict:
    """The environment that sends one side's runtime log to its own file in the program's
    scratch (the levels at their defaults: warning and up), with the file emptied."""
    conf, log = os.path.join(tmp, f"{side}.conf"), os.path.join(tmp, f"{side}.log")
    with open(conf, "w", encoding="utf-8") as f:
        f.write(f"[log]\nfile = {log}\n")
    if os.path.exists(log):
        os.remove(log)
    return {"LOFT_LOG_CONF": conf}


def log_records(tmp: str, side: str) -> list:
    """The records of one side's log, each without its leading timestamp."""
    try:
        text = Path(os.path.join(tmp, f"{side}.log")).read_bytes()
    except OSError:
        return []
    return [l.split(b" ", 1)[-1] for l in text.split(b"\n") if l.strip()]



# How long a run may take: three times what the same program took in the same mode in the
# last sweep of the same modes (the times report_times files), and never less than that time
# plus SLOW_FLOOR seconds — a full sweep runs one program per core, and a 20 ms program is not
# hung at 60 ms.  A run killed at that limit is bucketed `slow`, apart from a wrong answer,
# and its time is not filed, so the next sweep keeps the old limit.  No history, or
# `--no-limit`: ORACLE_TIMEOUT.
SLOW_FACTOR = 3.0
SLOW_FLOOR = 10.0
LAST: dict = {}
KILLED: set = set()
# The sweep's scratch (scripts/run_scratch.py): a directory per program — its unit, binary and
# TMPDIR — kept after the sweep for the programs that did not match, removed by the next sweep.
SCRATCH = None


def limit(path: str, mode: str) -> float:
    t = LAST.get((path, mode))
    return ORACLE_TIMEOUT if t is None else min(ORACLE_TIMEOUT, max(SLOW_FACTOR * t, t + SLOW_FLOOR))


def killed(path: str, mode: str, out) -> str:
    """The `slow` reason for a run its limit stopped, or "" for any other outcome."""
    if out[0] != "timeout" or limit(path, mode) >= ORACLE_TIMEOUT:
        return ""
    KILLED.add((path, mode))
    return f"[{mode}] killed at {limit(path, mode):.1f}s; its last sweep took {LAST[(path, mode)]:.2f}s"


# `LOFT_CSWEEP_CACHE=<dir>`: a C run's result, reused while nothing it depends on changed.  The
# interpreter is the oracle and changes with the compiler, so it always runs; the C side — a
# compile of seconds against the interpreter's hundredths — is keyed on everything that decides
# what it prints: the unit (it carries the whole runtime; only system headers are included), the
# archives and shim sources it links, the compiler, its version and flags, the program's source,
# and the directories it runs in (a program may print them).  Unset, nothing is cached.
CSWEEP_CACHE = os.environ.get("LOFT_CSWEEP_CACHE") or None
CACHE_HITS = [0]
CACHE_LOCK = threading.Lock()
# The keys this run read or wrote: `LOFT_CSWEEP_PRUNE=1` drops every other entry at the end, so
# a cache saved after the run holds only results the corpus still produces.
CACHE_USED = set()
_CC_VERSION = None


def cc_version() -> str:
    global _CC_VERSION
    if _CC_VERSION is None:
        try:
            out = subprocess.run([HOST_CC, "--version"], capture_output=True, timeout=30)
            _CC_VERSION = (out.stdout or out.stderr).decode(errors="replace")
        except (OSError, subprocess.SubprocessError):
            _CC_VERSION = "unknown"
    return _CC_VERSION


def cache_key(parts: list) -> str:
    h = hashlib.sha256()
    for part in parts:
        h.update(part if isinstance(part, bytes) else str(part).encode())
        h.update(b"\0")
    return h.hexdigest()


def file_bytes(path: str) -> bytes:
    try:
        return Path(path).read_bytes()
    except OSError:
        return path.encode()


def cache_get(key: str):
    if not CSWEEP_CACHE:
        return None
    with CACHE_LOCK:
        CACHE_USED.add(key)
    try:
        with open(os.path.join(CSWEEP_CACHE, key[:2], key), "rb") as f:
            return pickle.load(f)
    except (OSError, pickle.PickleError, EOFError):
        return None


def cache_put(key: str, value) -> None:
    if not CSWEEP_CACHE:
        return
    d = os.path.join(CSWEEP_CACHE, key[:2])
    os.makedirs(d, exist_ok=True)
    tmp = os.path.join(d, f"{key}.{os.getpid()}.{threading.get_ident()}")
    with open(tmp, "wb") as f:
        pickle.dump(value, f)
    os.replace(tmp, os.path.join(d, key))


def one(path: str, asan: bool = False, modes=tuple(MODES), stderr: bool = False,
        log: bool = False):
    src = ROOT / path
    # A directory per program, named for it; `main` drops the ones that matched or were
    # refused and reports the others' (a slow or differing program's C, binary and files).
    tmp = os.path.join(SCRATCH or tempfile.gettempdir(),
                       f"{Path(path).stem[:60]}-{zlib.crc32(path.encode()):08x}")
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp)
    # The program's own temporary directory, the same for every run of it: a program
    # that writes to TMPDIR then neither sees nor leaves files in the shared one — whose
    # size a WASI run pays for on every new name (`@FR-Path-Case` lists the directory a
    # missing name would go in, and wasmtime stats each entry it lists).
    tmpdir = os.path.realpath(os.path.join(tmp, "tmp"))
    os.mkdir(tmpdir)
    tenv = {"TMPDIR": tmpdir}
    c = os.path.join(tmp, "p.c")
    exe = os.path.join(tmp, "p")
    code, _, err = run([LOFT, "--emit-c", c, str(src)], 60, cwd=src.parent)  # emit: no I/O
    if code == 2:
        return path, "refused", reason(err), None, {}
    if code != 0:
        return path, "refused", "the program does not compile in loft", None, {}
    unit = Path(c).read_text(encoding="utf-8", errors="replace")
    # A `[c] shim` of several sources is a static archive the unit names (`/* link: … */`).
    links = re.findall(r"^/\* link: (.*) \*/$", unit, re.M)
    # A shared library the unit links is found at run time in its own directory.
    links += sorted({f"-Wl,-rpath,{os.path.dirname(l)}" for l in links
                     if l.endswith((".so", ".dylib")) or ".so." in l})
    # A wasm32 build compiles the shims' sources, which the unit names, instead of linking
    # the host archives; a declared system library has no wasm32 build.
    shim_sources = re.findall(r"^/\* shim-source: (.*) \*/$", unit, re.M)
    if "wasm" in modes and any(not l.endswith(".a") and not l.startswith("-Wl,") for l in links):
        return path, "refused", "a declared C library has no wasm32 build", None, {}
    if any(m in CROSS for m in modes) and any(not l.startswith("-Wl,") for l in links if not l.endswith(".a")):
        return path, "refused", "a declared C library has no 32-bit build", None, {}
    text = src.read_text(encoding="utf-8", errors="replace")
    tests = not HAS_MAIN.search(text)
    rundir = ROOT if CWD_DIRECTIVE.search(text) else src.parent
    # A program without `main` is its tests: the C runs them as `loft --tests` does,
    # and the two exit statuses say whether every test passed.
    # The interpreter reads its log config from `--log-conf`; the compiled program from
    # `LOFT_LOG_CONF`, as a shipped binary does.
    i_log = ["--log-conf", log_config(tmp, "interp")["LOFT_LOG_CONF"]] if log else []
    interp = [LOFT, "--tests" if tests else "--interpret"] + \
        (["--no-warnings"] if stderr else []) + i_log + [str(src)]
    i_plain = None
    times = {}
    for mode in modes:
        flags, env = {**POISON_MODES, **STRICT_MODES, **VERIFY_MODES}.get(mode, (MODES.get(mode), None))
        if env:
            i_out, times["interp"] = timed(interp, limit(path, "interp"), cwd=rundir,
                                           env={**env, **tenv})
        else:
            i_out = i_plain
        if i_out is None:
            i_out, times["interp"] = timed(interp, limit(path, "interp"), cwd=rundir, env=tenv)
            i_plain = i_out
        why = killed(path, "interp", i_out)
        if why:
            return path, "slow", why, None, times
        # A run that makes more stores than the checking mode can number is beyond it on
        # every backend (store_nr is u16 and the mode retires each freed number): skipped,
        # as the interpreter's own message says to.
        if mode in STRICT_MODES and b"exhausted by the checking mode" in i_out[2]:
            return path, "refused", "more stores than the checking mode can number", None, times
        key, hit = None, None
        if CSWEEP_CACHE and not log:
            # The scratch root carries the run's pid: the key names the program's directory
            # under it, and a hit from another run has its directory replaced in what it said.
            key = cache_key([unit, mode, flags, asan, HOST_CC, cc_version(), CC,
                             text, rundir, os.path.relpath(tmpdir, SCRATCH),
                             str(src.parent.resolve())]
                            + [file_bytes(l) for l in links + shim_sources])
            hit = cache_get(key)
        cached = hit is not None
        if cached:
            (c_code, c_stdout, c_stderr), times[mode], was = hit
            if was != tmpdir:
                old, new = was.encode(), tmpdir.encode()
                c_stdout, c_stderr = c_stdout.replace(old, new), c_stderr.replace(old, new)
            c_out = (c_code, c_stdout, c_stderr)
            code, err = 0, b""
            with CACHE_LOCK:
                CACHE_HITS[0] += 1
        elif mode == "wasm":
            code, _, err = run(WASM_CC + [c] + shim_sources + ["-o", exe + ".wasm"] + WASM_LIBS, 120)
        elif mode in CROSS:
            code, _, err = run(CROSS[mode] + [c] + shim_sources + ["-o", exe, "-lm"], 300)
        else:
            code, out, err = run(host_build(flags + (ASAN if asan else []), c, exe, links), 120)
            # `cl` says its errors on stdout, after a line naming the source.
            err = err or out
        if code == "timeout":
            return path, "cc-error", f"[{mode}] the compiler did not finish in its time limit", None, times
        if code != 0:
            lines = [l for l in err.decode(errors="replace").strip().split("\n") if l.strip()]
            first = next((l for l in lines if "error" in l), lines[0] if lines else "")
            return path, "cc-error", f"[{mode}] {first}", None, times
        # The program's directory, as the driver hands it to every run (`LOFT_SOURCE_DIR`).
        run_cmd = wasm_run(exe + ".wasm", src.parent, tmpdir) if mode == "wasm" else \
            ["qemu-riscv32", exe] if mode == "riscv32" else [exe]
        cenv = {**tenv, **log_config(tmp, "c")} if log else tenv
        if not cached:
            c_out, times[mode] = timed(run_cmd,
                                       limit(path, mode), cwd=rundir,
                                       env={**cenv, "LOFT_SOURCE_DIR": str(src.parent.resolve())})
        why = killed(path, mode, c_out)
        if why:
            return path, "slow", why, None, times
        if key is not None and not cached:
            cache_put(key, (c_out, times[mode], tmpdir))
        # The C past the mode's numbers where the interpreter is not: the interpreter's
        # exchange frees the top slot, which the mode makes again, and the C's adopted result
        # frees the one under it (STORE_MODEL.md D33) — not a lifetime fault either way.
        if mode in STRICT_MODES and b"exhausted by the checking mode" in c_out[2]:
            return path, "refused", "more stores than the checking mode can number (C, D33)", None, times
        if asan and (b"Sanitizer" in c_out[2] or b"runtime error:" in c_out[2]):
            line = next((l for l in c_out[2].decode(errors="replace").split("\n")
                         if "Sanitizer" in l or "runtime error:" in l), "")
            return path, "sanitizer", f"[{mode}] {line.strip()[:200]}", None, times
        same = c_out[0] == i_out[0] if tests else \
            (c_out[0], unreported(c_out[1])) == (i_out[0], unreported(i_out[1]))
        if same and stderr and not tests:
            same = scrubbed(c_out[2]) == scrubbed(i_out[2])
            # A stderr naming what changes per run (a temporary file built from the time
            # and the pid) cannot match: when the interpreter's own second run says
            # something else, the stream is not compared.
            if not same:
                again = run(interp, ORACLE_TIMEOUT, cwd=rundir, env={**(env or {}), **tenv})
                same = scrubbed(again[2]) != scrubbed(i_out[2])
        if same and mode == "copy-check" and \
                (b"[copy_check]" in c_out[2]) != (b"[copy_check]" in i_out[2]):
            same = False
        if same and log:
            i_log, c_log = log_records(tmp, "interp"), log_records(tmp, "c")
            if i_log != c_log:
                # The first record the two disagree on names the kind: `[divide_by_zero]` …
                at = next((k for k in range(max(len(i_log), len(c_log)))
                           if k >= len(i_log) or k >= len(c_log) or i_log[k] != c_log[k]), 0)
                first = i_log[at] if at < len(i_log) else c_log[at]
                kind = re.search(rb"\[(\w+)\]", first)
                why = kind.group(1).decode() if kind else "log"
                side = "C only" if at >= len(i_log) else \
                    "interpreter only" if at >= len(c_log) else "the record differs"
                return path, "differ", f"[{mode}] log: {why} ({side})", \
                    ((b"", b"\n".join(i_log), b""), (b"", b"\n".join(c_log), b"")), times
        if not same:
            return path, "differ", f"[{mode}]", (i_out, c_out), times
    return path, "match", "", None, times


# `--android`: the device is one, so its sessions take turns; the builds beside them do not.
ANDROID_LOCK = threading.Lock()
ANDROID_PKG = "loftsweep"
ANDROID_RUN_LIMIT = 120


def adb() -> str:
    home = os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT") or ""
    local = Path(home) / "platform-tools" / "adb"
    return str(local) if home and local.exists() else "adb"


def android_session(apk: str, limit_s: float):
    """Install `apk`, start its activity and wait for its exit code; (exit, stdout).  The exit
    is the code the entry wrote (`loft-exit.txt`) when the program returned or stopped the run
    (`exit`, a failed assertion: `LOFT_EXIT`), "died" when the process ended without one (a
    crash, a signal), or "timeout"."""
    pkg = f"com.loft.{ANDROID_PKG}"
    a = adb()
    run([a, "uninstall", pkg], 60)
    code, _, err = run([a, "install", apk], 120)
    if code != 0:
        return "install", err
    run([a, "shell", "am", "start", "-W", "-n", f"{pkg}/android.app.NativeActivity"], 60)
    t0 = time.monotonic()
    exit_text = b""
    # Died means the process was SEEN and is gone: under load an app can take seconds to
    # appear, and reading its absence before then as a death called 148 clean runs "died".
    seen = False
    while time.monotonic() - t0 < limit_s:
        # `run-as … cat` of a file that is not there yet answers `cat: …` on the same stream.
        _, said, _ = run([a, "exec-out", "run-as", pkg, "cat", "files/loft-exit.txt"], 30)
        exit_text = said.strip() if re.fullmatch(rb"-?\d+", said.strip()) else b""
        if exit_text:
            break
        _, pid, _ = run([a, "shell", "pidof", pkg], 30)
        if pid.strip():
            seen = True
        elif seen:
            # One more read: the exit code may have landed between the two looks.
            _, said, _ = run([a, "exec-out", "run-as", pkg, "cat", "files/loft-exit.txt"], 30)
            exit_text = said.strip() if re.fullmatch(rb"-?\d+", said.strip()) else b""
            break
        time.sleep(0.3)
    _, out, _ = run([a, "exec-out", "run-as", pkg, "cat", "files/loft-stdout.txt"], 60)
    if out.startswith(b"cat: files/loft-stdout.txt"):
        out = b""
    run([a, "shell", "am", "force-stop", pkg], 30)
    if exit_text:
        return int(exit_text), out
    return ("timeout" if time.monotonic() - t0 >= limit_s else "died"), out


def one_android(path: str):
    """`path` built as an Android app and run on the device, against `loft --interpret`."""
    src = ROOT / path
    text = src.read_text(encoding="utf-8", errors="replace")
    if not HAS_MAIN.search(text):
        return path, "refused", "no `fn main`: an Android app runs a program, not its tests", None, {}
    # A `#cwd` program reads and writes relative to the process's working directory — the
    # repository root here — which an app does not have: its files are the ones the program
    # names, packed beside it (@C164), and a `#cwd` program's are not.  A class, not a list.
    if CWD_DIRECTIVE.search(text):
        return path, "refused", "a `#cwd` program reads the working directory, which an app does not have (@C164)", None, {}
    tmp = os.path.join(SCRATCH or tempfile.gettempdir(),
                       f"{Path(path).stem[:60]}-{zlib.crc32(path.encode()):08x}")
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp)
    # The C first, as the host modes write it: a refusal and a program loft does not compile
    # are sorted before the Android build, which then fails only for a reason of its own.
    code, _, err = run([LOFT, "--emit-c", os.path.join(tmp, "p.c"), str(src)], 60, cwd=src.parent)
    if code == 2:
        return path, "refused", reason(err), None, {}
    if code != 0:
        return path, "refused", "the program does not compile in loft", None, {}
    apk = os.path.join(tmp, f"{ANDROID_PKG}.apk")
    env = {"LOFT_ANDROID_TARGET": os.environ.get("LOFT_ANDROID_TARGET", "x86_64-linux-android")}
    code, _, err = run([LOFT, "--native-c", "--native-android", apk, str(src)], 300,
                       cwd=src.parent, env=env)
    if code != 0:
        line = err.decode(errors="replace").strip().split("\n")[-1][:200]
        # A host archive the device cannot link (A0 compiles only a shim's sources) is not
        # carried yet; anything else is a defect of the Android build.
        bucket = "refused" if "a library built for this machine" in line else "cc-error"
        return path, bucket, line, None, {}
    rundir = ROOT if CWD_DIRECTIVE.search(text) else src.parent
    times = {}
    i_out, times["interp"] = timed([LOFT, "--interpret", str(src)], limit(path, "interp"),
                                   cwd=rundir)
    why = killed(path, "interp", i_out)
    if why:
        return path, "slow", why, None, times
    t0 = time.monotonic()
    with ANDROID_LOCK:
        a_code, a_out = android_session(apk, ANDROID_RUN_LIMIT)
    times["android"] = time.monotonic() - t0
    first = android_verdict(path, i_out, a_code, a_out, times)
    # A device session can fail on its own: an `adb exec-out` that answers nothing reads as a
    # program that printed nothing, an exit-code read that never succeeds as a hang.  Only those
    # two shapes are run once more, and a rerun that matches is reported FLAKY — listed, never a
    # silent pass; a program that answers wrong on the device answers wrong twice.
    suspect = a_code == "timeout" or (first[1] == "differ" and not a_out.strip()
                                      and unreported(i_out[1]).strip())
    if not suspect:
        return first
    with ANDROID_LOCK:
        a_code, a_out = android_session(apk, ANDROID_RUN_LIMIT)
    again = android_verdict(path, i_out, a_code, a_out, times)
    if again[1] == "match":
        return path, "flaky", f"{first[2]}; the rerun matched", None, times
    return again


def android_verdict(path, i_out, a_code, a_out, times):
    """One device session's verdict against the interpreter's `i_out`."""
    if a_code == "install":
        return path, "cc-error", f"[android] install: {a_out.decode(errors='replace').strip()[:150]}", None, times
    if a_code == "timeout":
        return path, "slow", "[android] no exit code within the time limit", None, times
    same = (i_out[0] == 0) == (a_code == 0) and unreported(i_out[1]) == unreported(a_out)
    if not same:
        return path, "differ", f"[android] exit {i_out[0]} vs {a_code}", \
            (i_out, (a_code, a_out, b"")), times
    return path, "match", "", None, times


TIMES = ROOT / "bench" / "portal" / "local" / "c_sweep"


def load_times(label: str) -> dict:
    """The times the last sweep of these modes filed, by (program, mode)."""
    path = TIMES / f"{label}.tsv"
    last = {}
    if path.exists():
        for line in path.read_text(encoding="utf-8").splitlines()[1:]:
            parts = line.split("\t")
            if len(parts) == 3:
                last[(parts[0], parts[1])] = float(parts[2])
    return last


def report_times(timings: dict, label: str) -> None:
    """Every program's run times, filed per mode set in the checkout's local results
    (`bench/portal/local/c_sweep/<modes>.tsv`, never committed), and two lists read off them —
    a REPORT, never a verdict: the programs whose C run got much slower than the last sweep
    of the same modes ran it (3x and a second more), and the compiled programs slower than
    the interpreter (3x and two seconds past it), which a compiled build should never be.  A
    timeout counts as the whole limit.  A sweep over a subset of files keeps the other
    programs' last times."""
    path = TIMES / f"{label}.tsv"
    last = load_times(label)
    now = dict(last)
    for prog, times in timings.items():
        for mode, secs in times.items():
            if (prog, mode) not in KILLED:
                now[(prog, mode)] = secs
    slower, past_interp = [], []
    for prog, times in timings.items():
        interp = times.get("interp")
        for mode, secs in times.items():
            if mode == "interp":
                continue
            before = last.get((prog, mode))
            if before is not None and secs > 3 * before and secs > before + 1.0:
                slower.append((secs / max(before, 1e-3), prog, mode, before, secs))
            if interp is not None and secs > 3 * interp and secs > interp + 2.0:
                past_interp.append((secs / max(interp, 1e-3), prog, mode, interp, secs))
    TIMES.mkdir(parents=True, exist_ok=True)
    body = "program\tmode\tseconds\n" + "".join(
        f"{p}\t{m}\t{v:.3f}\n" for (p, m), v in sorted(now.items()))
    path.write_text(body, encoding="utf-8")
    for title, rows in (("slower than the last sweep", slower),
                        ("slower than the interpreter", past_interp)):
        if rows:
            print(f"{title} ({len(rows)}):")
            for factor, prog, mode, a, b in sorted(rows, reverse=True)[:15]:
                print(f"  {factor:7.1f}x  [{mode}] {prog}  {a:.2f}s -> {b:.2f}s")


COSTS = ROOT / "scripts" / "c_sweep_costs.tsv"


def cost_name(path: str) -> str:
    """A program's name in the costs file: a suite cell from `loft-suite/` on, wherever the
    suite is checked out (`../loft-suite` here, `loft-suite` on a runner)."""
    at = path.find("loft-suite/")
    return path[at:] if at >= 0 else path


def load_costs() -> dict:
    """Each program's measured sweep time (`--write-costs`), the same file on every shard."""
    costs = {}
    if COSTS.exists():
        for line in COSTS.read_text(encoding="utf-8").splitlines()[1:]:
            name, _, secs = line.partition("\t")
            try:
                costs[name] = float(secs)
            except ValueError:
                pass
    return costs


def shard_files(files: list[str], k: int, n: int) -> list[str]:
    """Shard `k` of `n`: the programs dealt longest-first to the least-loaded shard, by the
    committed costs, so no shard drifts toward the job's limit as the corpus grows; a program
    the file does not know costs the median.  Every shard reads the same committed file and
    deals the same way, so each program lands in exactly one shard.  Without the file, every
    `n`-th program from offset `k`."""
    costs = load_costs()
    if not costs:
        return [f for i, f in enumerate(files) if i % n == k]
    known = sorted(costs.values())
    median = known[len(known) // 2]
    cost = lambda f: costs.get(cost_name(f), median)
    order = sorted(files, key=lambda f: (-cost(f), cost_name(f)))
    load = [0.0] * n
    mine = []
    for f in order:
        j = min(range(n), key=lambda s: (load[s], s))
        load[j] += cost(f)
        if j == k:
            mine.append(f)
    return sorted(mine)


def write_costs(totals: dict) -> None:
    costs = load_costs()
    costs.update({cost_name(f): round(secs, 2) for f, secs in totals.items()})
    body = "program\tseconds\n" + "".join(f"{f}\t{v:.2f}\n" for f, v in sorted(costs.items()))
    COSTS.write_text(body, encoding="utf-8")
    print(f"wrote {COSTS.relative_to(ROOT)}: {len(costs)} programs, {sum(costs.values()):.0f} s")


def main(argv: list[str]) -> int:
    if "-h" in argv or "--help" in argv:
        print(__doc__)
        return 0
    verbose = "--verbose" in argv
    modes = tuple(POISON_MODES) if "--poison" in argv else tuple(MODES)
    if "--strict-stores" in argv:
        modes = tuple(STRICT_MODES)
    if "--keyed-verify" in argv:
        modes = ("keyed-verify",)
    if "--copy-check" in argv:
        modes = ("copy-check",)
    if "--wasm" in argv:
        modes = ("wasm",)
    if "--m32" in argv:
        modes = ("m32",)
    if "--riscv32" in argv:
        modes = ("riscv32",)
    android = "--android" in argv
    if android:
        modes = ("android",)
    baseline_file = write_baseline = None
    for flag in ("--baseline", "--write-baseline"):
        if flag in argv:
            i = argv.index(flag)
            if flag == "--baseline":
                baseline_file = argv[i + 1]
            else:
                write_baseline = argv[i + 1]
            del argv[i:i + 2]
    if "--mode" in argv:
        i = argv.index("--mode")
        modes = (argv[i + 1],)
        del argv[i:i + 2]
    shard = None
    if "--shard" in argv:
        i = argv.index("--shard")
        k, _, n = argv[i + 1].partition("/")  # `K/N`, not a path
        k, n = int(k), int(n)
        shard = (k, n)
        del argv[i:i + 2]
    files = [a for a in argv[1:] if not a.startswith("--")] or corpus()
    if shard:
        files = shard_files(sorted(files), shard[0], shard[1])
    global SCRATCH
    sys.path.insert(0, str(ROOT / "scripts"))
    from run_scratch import run_root
    SCRATCH = run_root("c-sweep")
    label = "-".join(modes) + ("-asan" if "--asan" in argv else "")
    if "--no-limit" not in argv:
        LAST.update(load_times(label))
    buckets = Counter()
    reasons: dict = {}
    bad = []
    flaky = []
    timings = {}
    totals = {}
    # The emulator needs the cores too: beside it, a few builds keep its one queue fed.
    workers = min(4, os.cpu_count() or 4) if android else (os.cpu_count() or 4)
    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as ex:
        asan = "--asan" in argv
        stderr = "--stderr" in argv
        log = "--log" in argv
        inner = (lambda f: one_android(f)) if android else \
            (lambda f: one(f, asan, modes, stderr, log))

        def work(f):
            started = time.monotonic()
            result = inner(f)
            totals[f] = time.monotonic() - started
            return result
        for path, bucket, why, outs, times in ex.map(work, files):
            timings[path] = times
            buckets[bucket] += 1
            if bucket in ("match", "refused"):
                shutil.rmtree(os.path.join(SCRATCH, f"{Path(path).stem[:60]}-{zlib.crc32(path.encode()):08x}"),
                              ignore_errors=True)
            if bucket == "refused":
                reasons.setdefault(why, []).append(path)
            elif bucket == "flaky":
                flaky.append((path, why))
            elif bucket in ("differ", "cc-error", "sanitizer", "slow"):
                bad.append((path, bucket, why, outs))
    total = len(files)
    print(f"C backend over {total} programs: " + ", ".join(
        f"{buckets[b]} {b}" for b in ("match", "differ", "cc-error", "sanitizer", "slow", "refused")))
    for path, why in sorted(flaky):
        print(f"  flaky    {path} — {why}")
    for path, bucket, why, outs in sorted(bad):
        print(f"  {bucket:8} {path}" + (f" — {why}" if why else ""))
        print(f"           {os.path.join(SCRATCH, f'{Path(path).stem[:60]}-{zlib.crc32(path.encode()):08x}')}")
        if verbose and outs:
            (ic, io, ie), (cc, co, ce) = outs
            print(f"      interpreter exit {ic}: {io[:300]!r}")
            print(f"      C           exit {cc}: {co[:300]!r}")
            # Both stderrs under --verbose too: a side that exits 1 with no output says why
            # only there (an assertion, a fault), and the log is all a host this box does not
            # have leaves to read.
            if "--stderr" in argv or verbose:
                print(f"      interpreter stderr: {scrubbed(ie)[:400]!r}")
                print(f"      C           stderr: {scrubbed(ce)[:400]!r}")
    report_times(timings, label)
    if CSWEEP_CACHE:
        print(f"C results reused from the cache: {CACHE_HITS[0]} of the runs")
        if os.environ.get("LOFT_CSWEEP_PRUNE"):
            dropped = 0
            for d in Path(CSWEEP_CACHE).glob("*/"):
                for entry in d.iterdir():
                    if entry.name not in CACHE_USED:
                        entry.unlink(missing_ok=True)
                        dropped += 1
            print(f"C results dropped from the cache, no longer produced: {dropped}")
    if "--write-costs" in argv:
        write_costs(totals)
    if reasons:
        every = "--all" in argv
        listing = os.path.join(SCRATCH, "refused.tsv")
        with open(listing, "w", encoding="utf-8") as out:
            for why, paths in sorted(reasons.items()):
                for path in sorted(paths):
                    out.write(f"{path}\t{why}\n")
        ranked = sorted(reasons.items(), key=lambda kv: (-len(kv[1]), kv[0]))
        print(f"refused, by reason (every program in {listing}):")
        for why, paths in ranked if every else ranked[:25]:
            print(f"  {len(paths):5}  {why}")
            shown = sorted(paths) if every else sorted(paths)[:5]
            for path in shown:
                print(f"           {path}")
            if len(paths) > len(shown):
                print(f"           … and {len(paths) - len(shown)} more")
    if write_baseline or baseline_file:
        return baselined(bad, files, write_baseline, baseline_file)
    return 1 if bad else 0


def baseline_key(path: str) -> str:
    """A program's name in a baseline: its path from the root, a suite cell's as
    `loft-suite/<its path in the suite>`, so a list written beside one suite checkout reads the
    same beside another (`LOFT_SUITE_DIR`, or CI's)."""
    sys.path.insert(0, str(ROOT / "scripts"))
    from corpus import suite_dir
    full = Path(path) if os.path.isabs(path) else ROOT / path
    try:
        return "loft-suite/" + full.resolve().relative_to(Path(suite_dir()).resolve()).as_posix()
    except ValueError:
        return path.replace(os.sep, "/")


def baselined(bad, files, write_to, check_against) -> int:
    """The programs that do not match yet, as a committed list that only shrinks: written by
    `--write-baseline`, and `--baseline` fails both on a program that newly does not match and
    on a listed one that matches now (the list is then re-written, as a ratchet re-pins).
    Programs are named by `baseline_key`."""
    now = sorted({baseline_key(path) for path, _, _, _ in bad})
    if write_to:
        Path(write_to).write_text("".join(f"{p}\n" for p in now), encoding="utf-8")
        print(f"baseline: {len(now)} program(s) written to {write_to}")
        return 0
    listed = {l.strip() for l in Path(check_against).read_text(encoding="utf-8").splitlines()
              if l.strip() and not l.startswith("#")}
    swept = {baseline_key(f) for f in files}
    new = [p for p in now if p not in listed]
    fixed = sorted(p for p in listed if p in swept and p not in now)
    for p in new:
        print(f"  NEW      {p}")
    for p in fixed:
        print(f"  FIXED    {p} — drop it from {check_against} (--write-baseline)")
    print(f"baseline {check_against}: {len(new)} new, {len(fixed)} fixed, {len(listed)} listed")
    return 1 if new or fixed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
