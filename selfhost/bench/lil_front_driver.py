#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Decoupled 3-stage front-end / middle-end / bytecode-VM driver (`@PLN91` + `@PLN242`).

Drop-in CLI replacement for the monolithic `run_front` binary that orchestrates the three
separately compiled, content-cached stage binaries:
  - `LOFT_LIL_ELAB`   (`selfhost/bench/lil_elab.loft`)
  - `LOFT_LIL_MIDDLE` (`selfhost/bench/lil_middle.loft`)
  - `LOFT_LIL_VM`     (`selfhost/bench/lil_vm.loft`)
"""
import os
import shutil
import signal
import subprocess
import sys
import tempfile


# The stack a stage walks its trees on: a chain of 700 `else if` is a legal program, and its
# syntax is nested as deep.
_STAGE_STACK = 256 << 20


def _raise_stack():
    # Windows has no such limit: a program's stack there is fixed when it is linked.
    try:
        import resource
    except ImportError:
        return
    soft, hard = resource.getrlimit(resource.RLIMIT_STACK)
    want = _STAGE_STACK if hard == resource.RLIM_INFINITY else min(_STAGE_STACK, hard)
    if soft != resource.RLIM_INFINITY and soft < want:
        resource.setrlimit(resource.RLIMIT_STACK, (want, hard))


_TARGET_RT_TRACES = ("LOFT_TRACE_STORE_SWAP", "LOFT_TRACE_HASH_LAYOUT", "LOFT_MEMORY_LIMIT")
# These ask for the program's stores or log file; a compiling stage would report or write into them itself.
_TARGET_VM_ONLY = (
    "LOFT_LEAK_CHECK",
    "LOFT_NATIVE_LEAK_CHECK",
    "LOFT_STRICT_STORES",
    "LOFT_POISON",
    "LOFT_POISON_CLAIM",
    "LOFT_HEADROOM_VERIFY",
    "LOFT_TEXT_TIMELINE",
    "LOFT_LOG_CONF",
    "LOFT_KEYED_VERIFY",
    "LOFT_DOUBLE_FREE",
)


def _stage_env(for_vm=False):
    env = dict(os.environ)
    for k in _TARGET_RT_TRACES:
        v = env.pop(k, None)
        if for_vm and v is not None:
            env["LOFT_CRT_" + k[5:]] = v
    if not for_vm:
        for k in _TARGET_VM_ONLY:
            env.pop(k, None)
    return env


def _run_passthrough(cmd, *, for_vm=False):
    rc = subprocess.run(cmd, env=_stage_env(for_vm)).returncode
    if rc >= 0:
        return rc
    # A stage that a signal ended says nothing itself (a poisoned read under `LOFT_POISON`).
    try:
        name = signal.Signals(-rc).name
    except ValueError:
        name = f"signal {-rc}"
    print(f"stopped: {os.path.basename(cmd[0])} ended on {name}", file=sys.stderr)
    return 128 - rc


def _default_std():
    env_std = os.environ.get("LOFT_LIL_STD_STORE", "")
    if env_std:
        return env_std
    cand = os.path.join("target", "selfhost-tools", "std.store")
    return cand if os.path.isfile(cand) else ""


def _read_pkg_name(pkg_dir):
    toml = os.path.join(pkg_dir, "loft.toml")
    if os.path.isfile(toml):
        in_pkg = False
        try:
            with open(toml, "r", encoding="utf-8") as fh:
                for raw in fh:
                    line = raw.split("#", 1)[0].strip()
                    if not line:
                        continue
                    if line.startswith("["):
                        in_pkg = line == "[package]"
                        continue
                    if in_pkg and "=" in line:
                        k, v = line.split("=", 1)
                        if k.strip() == "name":
                            return v.strip().strip('"')
        except OSError:
            pass
    return os.path.basename(os.path.abspath(pkg_dir))


def _compile_library_pkg(elab, middle, std_path, pkg_dir, tmp_dir):
    abs_pkg = os.path.realpath(pkg_dir)
    if not os.path.exists(abs_pkg):
        return None, f"cannot read library at {pkg_dir}: No such file or directory"
    src_sub = os.path.join(abs_pkg, "src")
    scan_dir = src_sub if os.path.isdir(src_sub) else abs_pkg
    try:
        stems = sorted(
            fn[:-5]
            for fn in os.listdir(scan_dir)
            if fn.endswith(".loft") and not fn.startswith(".") and fn[:-5]
        )
    except OSError as exc:
        return None, f"cannot read library at {scan_dir}: {exc}"
    if not stems:
        return None, f"cannot read library at {scan_dir}: no .loft files"
    has_toml = os.path.isfile(os.path.join(abs_pkg, "loft.toml"))
    pkg_name = _read_pkg_name(abs_pkg)
    lines = []
    if has_toml and pkg_name:
        lines.append(f"use {pkg_name};")
    for st in stems:
        if not has_toml or st != pkg_name:
            lines.append(f"use {st};")
    lines.append("fn main() {}")
    vpath = os.path.join(tmp_dir, "__placement_worker__.loft")
    with open(vpath, "w", encoding="utf-8") as fh:
        fh.write("\n".join(lines) + "\n")
    eflags = ["--no-warnings", "--open-world"]
    parent = os.path.dirname(abs_pkg)
    if parent:
        eflags.extend(["--lib", parent])
    eflags.extend(["--lib", abs_pkg])
    if scan_dir != abs_pkg:
        eflags.extend(["--lib", scan_dir])
    raw_p = os.path.join(tmp_dir, "lib.raw.store")
    closed_p = os.path.join(tmp_dir, "lib.closed.store")
    p1 = subprocess.run(
        [elab, "--emit-raw", "--mode", "image", *eflags, raw_p, vpath, std_path],
        env=_stage_env(False),
        capture_output=True,
        text=True,
    )
    if p1.returncode != 0 or not os.path.isfile(raw_p):
        msg = (p1.stderr or p1.stdout or f"failed to compile {pkg_dir}").strip()
        return None, msg
    p2 = subprocess.run(
        [middle, "--close", raw_p, closed_p, std_path],
        env=_stage_env(False),
        capture_output=True,
        text=True,
    )
    if p2.returncode != 0 or not os.path.isfile(closed_p):
        msg = (p2.stderr or p2.stdout or f"failed to close {pkg_dir}").strip()
        return None, msg
    return closed_p, ""


def main(argv=None):
    args = list(sys.argv[1:] if argv is None else argv)
    if args[:1] in (["--help"], ["-h"]):
        print(__doc__)
        return 0
    elab = os.environ.get("LOFT_LIL_ELAB", "")
    middle = os.environ.get("LOFT_LIL_MIDDLE", "")
    vm = os.environ.get("LOFT_LIL_VM", "")
    if not (elab and middle and vm):
        print("stopped: LOFT_LIL_ELAB / LOFT_LIL_MIDDLE / LOFT_LIL_VM must be set", file=sys.stderr)
        return 2
    _raise_stack()
    # A stage taken from the tools' shared cache counts as used now (`scratch._prune_tool_cache`).
    for exe in (elab, middle, vm):
        try:
            os.utime(os.path.dirname(exe))
        except OSError:
            pass
    if not args:
        print("usage: run_front (--elab | --defs | --scoped | --passed | --emit-image | --pure | --dump | introspect | test | --tests) ...", file=sys.stderr)
        return 2

    cmd0 = args[0]
    if cmd0 in ("--elab", "--emit-raw"):
        return _run_passthrough([elab, *args])
    if cmd0 in ("--defs", "--scoped", "--passed"):
        return _run_passthrough([middle, *args])

    tmp = tempfile.mkdtemp(prefix="loft-stage-")
    try:
        if cmd0 in ("--lib-worker", "--lib-server"):
            if len(args) < 4:
                print(f"usage: run_front {cmd0} <std.store> <wire_or_addr> <pkg_dir>", file=sys.stderr)
                return 2
            std_path, wire_or_addr, pkg_dir = args[1], args[2], args[3]
            closed_p, err = _compile_library_pkg(elab, middle, std_path, pkg_dir, tmp)
            if not closed_p:
                if cmd0 == "--lib-worker":
                    _run_passthrough([vm, "--worker-fail-load", wire_or_addr, f"parse error: {err}"], for_vm=True)
                else:
                    print(f"loft: cannot load {pkg_dir} — parse error: {err}", file=sys.stderr)
                return 1
            if cmd0 == "--lib-worker":
                return _run_passthrough([vm, "--serve-worker", closed_p, wire_or_addr], for_vm=True)
            return _run_passthrough([vm, "--serve-server", closed_p, wire_or_addr, pkg_dir], for_vm=True)

        if cmd0 == "--dump":
            eflags = []
            pos_args = []
            i = 1
            while i < len(args):
                tok = args[i]
                if tok in ("--lib", "--project") and i + 1 < len(args):
                    eflags.extend([tok, args[i + 1]])
                    i += 2
                elif tok in ("--interpret", "--bytecode"):
                    i += 1
                else:
                    pos_args.append(tok)
                    i += 1
            std_path = _default_std()
            if not std_path or not pos_args:
                print("usage: loft [--interpret] --dump [--lib <dir>]... <file.loft>", file=sys.stderr)
                return 2
            raw_p = os.path.join(tmp, "p.raw.store")
            closed_p = os.path.join(tmp, "p.closed.store")
            rc = _run_passthrough([elab, "--emit-raw", "--mode", "quiet", *eflags, raw_p, pos_args[0], std_path])
            if rc != 0:
                return rc
            rc = _run_passthrough([middle, "--close", raw_p, closed_p, std_path])
            if rc != 0:
                return rc
            return _run_passthrough([vm, "--dump", closed_p], for_vm=True)

        if cmd0 in ("introspect", "--introspect"):
            eflags = []
            vflags = []
            pos_args = []
            i = 1
            while i < len(args):
                tok = args[i]
                if tok in ("--show-bytecode", "--show-slots", "--show-types", "--show-ownership", "--all-fns", "--json"):
                    vflags.append(tok)
                    i += 1
                elif tok in ("--fn", "--slots-out", "--bytecode-out", "--types-out") and i + 1 < len(args):
                    vflags.extend([tok, args[i + 1]])
                    i += 2
                elif tok in ("--lib", "--project") and i + 1 < len(args):
                    eflags.extend([tok, args[i + 1]])
                    i += 2
                elif tok in ("--no-warnings", "--deny-warnings", "--open-world", "--ship"):
                    if tok == "--ship":
                        os.environ["LOFT_SHIP"] = "1"
                    eflags.append(tok)
                    i += 1
                else:
                    pos_args.append(tok)
                    i += 1
            std_path = _default_std()
            if not std_path or not pos_args:
                print("usage: loft introspect [--show-bytecode] [--show-slots] [--show-types] [--show-ownership] [--fn <name>] [--all-fns] [--json] [--lib <dir>]... <file.loft>", file=sys.stderr)
                return 2
            raw_p = os.path.join(tmp, "p.raw.store")
            closed_p = os.path.join(tmp, "p.closed.store")
            rc = _run_passthrough([elab, "--emit-raw", "--mode", "quiet", *eflags, raw_p, pos_args[0], std_path])
            if rc != 0:
                return rc
            rc = _run_passthrough([middle, "--close", raw_p, closed_p, std_path])
            if rc != 0:
                return rc
            return _run_passthrough([vm, "introspect", *vflags, closed_p], for_vm=True)

        if cmd0 == "--emit-image":
            eflags = []
            pos_args = []
            check_req_pl = False
            i = 1
            while i < len(args):
                tok = args[i]
                if tok in ("--lib", "--project") and i + 1 < len(args):
                    eflags.extend([tok, args[i + 1]])
                    i += 2
                elif tok == "--require-placement-native":
                    check_req_pl = True
                    i += 1
                elif tok in ("--no-warnings", "--deny-warnings", "--open-world", "--ship"):
                    if tok == "--ship":
                        os.environ["LOFT_SHIP"] = "1"
                    eflags.append(tok)
                    i += 1
                elif tok in ("--log-conf", "--timeout", "--width") and i + 1 < len(args):
                    i += 2
                elif tok == "--production":
                    i += 1
                else:
                    pos_args.append(tok)
                    i += 1
            if len(pos_args) < 3:
                print("usage: run_front --emit-image [--no-warnings] [--deny-warnings] [--lib <dir>]... [--project <dir>] <out.store> <program.loft> <std.store>", file=sys.stderr)
                return 2
            out_store, spec, std_path = pos_args[0], pos_args[1], pos_args[2]
            raw_p = os.path.join(tmp, "p.raw.store")
            rc = _run_passthrough([elab, "--emit-raw", "--mode", "image", *eflags, raw_p, spec, std_path])
            if rc != 0 or not os.path.isfile(raw_p):
                return rc
            rc = _run_passthrough([middle, "--close", raw_p, out_store, std_path])
            if rc != 0 or not os.path.isfile(out_store):
                return rc
            if check_req_pl:
                return _run_passthrough([vm, "--check-require-placement", out_store, spec], for_vm=True)
            return 0

        if cmd0 == "--emit-std":
            if len(args) < 3:
                print("usage: run_front --emit-std <out.store> <default_dir>", file=sys.stderr)
                return 2
            return _run_passthrough([elab, "--emit-std", args[1], args[2]])

        if cmd0 == "--emit-run-image":
            eflags = []
            pos_args = []
            i = 1
            while i < len(args):
                tok = args[i]
                if tok in ("--lib", "--project") and i + 1 < len(args):
                    eflags.extend([tok, args[i + 1]])
                    i += 2
                elif tok in ("--no-warnings", "--deny-warnings", "--open-world", "--ship"):
                    if tok == "--ship":
                        os.environ["LOFT_SHIP"] = "1"
                    eflags.append(tok)
                    i += 1
                elif tok in ("--log-conf", "--timeout", "--width") and i + 1 < len(args):
                    i += 2
                elif tok == "--production":
                    i += 1
                else:
                    pos_args.append(tok)
                    i += 1
            if len(pos_args) < 3:
                print("usage: run_front --emit-run-image [flags...] <out.run> <program.loft> <std.store>", file=sys.stderr)
                return 2
            out_run, spec, std_path = pos_args[0], pos_args[1], pos_args[2]
            raw_p = os.path.join(tmp, "p.raw.store")
            closed_p = os.path.join(tmp, "p.closed.store")
            rc = _run_passthrough([elab, "--emit-raw", "--mode", "image", *eflags, raw_p, spec, std_path])
            if rc != 0 or not os.path.isfile(raw_p):
                return rc
            rc = _run_passthrough([middle, "--close", raw_p, closed_p, std_path])
            if rc != 0 or not os.path.isfile(closed_p):
                return rc
            return _run_passthrough([vm, "--emit-run-image", closed_p, out_run], for_vm=True)

        if cmd0 == "--pure":
            eflags = []
            pos_args = []
            i = 1
            while i < len(args):
                tok = args[i]
                if len(pos_args) < 2 and tok in ("--lib", "--project") and i + 1 < len(args):
                    eflags.extend([tok, args[i + 1]])
                    i += 2
                else:
                    pos_args.append(tok)
                    i += 1
            if len(pos_args) < 2:
                print("usage: run_front --pure [--lib <dir>]... [--project <dir>] <std.store> <program.loft> [args...]", file=sys.stderr)
                return 2
            std_path, prog_path, uargs = pos_args[0], pos_args[1], pos_args[2:]
            raw_p = os.path.join(tmp, "p.raw.store")
            closed_p = os.path.join(tmp, "p.closed.store")
            rc = _run_passthrough([elab, "--emit-raw", "--mode", "pure", *eflags, raw_p, prog_path, std_path])
            if rc != 0 or not os.path.isfile(raw_p):
                return rc
            rc = _run_passthrough([middle, "--close", raw_p, closed_p, std_path])
            if rc != 0:
                return rc
            return _run_passthrough([vm, "--pure", closed_p, prog_path, *uargs], for_vm=True)

        has_test_cli = cmd0 == "test" or "--tests" in args
        if has_test_cli:
            if len(args) == 5 and cmd0 == "--tests" and args[1].endswith(".run"):
                run_img, prog_p, img_p, std_p = args[1], args[2], args[3], args[4]
                m1 = os.path.join(tmp, "m1.tsv")
                m2 = os.path.join(tmp, "m2.tsv")
                rc = _run_passthrough([elab, "--batch-tests", "--base", img_p, tmp, m1, std_p, prog_p])
                if rc != 0:
                    return rc
                rc = _run_passthrough([middle, "--batch-close", m1, m2, std_p])
                if rc != 0:
                    return rc
                return _run_passthrough([vm, "--batch-run", "--run-image", run_img, m2, std_p], for_vm=True)

            eflags = []
            pos_args = []
            is_subcmd = cmd0 == "test"
            i = 1 if is_subcmd else 0
            while i < len(args):
                tok = args[i]
                if tok in ("--tests", "--interpret", "--production"):
                    i += 1
                elif tok in ("--lib", "--project") and i + 1 < len(args):
                    eflags.extend([tok, args[i + 1]])
                    i += 2
                elif tok in ("--log-conf", "--timeout", "--width") and i + 1 < len(args):
                    i += 2
                elif tok in ("--no-warnings", "--deny-warnings", "--open-world", "--ship"):
                    if tok == "--ship":
                        os.environ["LOFT_SHIP"] = "1"
                    eflags.append(tok)
                    i += 1
                elif tok in ("--native", "--native-c"):
                    print("stopped: native test mode requires the `lil-loft` driver (`cgen` + `cc`)", file=sys.stderr)
                    return 2
                else:
                    pos_args.append(tok)
                    i += 1
            explicit_store = (not is_subcmd) and len(pos_args) >= 2 and pos_args[0].endswith(".store")
            std_path = pos_args[0] if explicit_store else _default_std()
            if not std_path:
                print("usage: loft test [--no-warnings] [--deny-warnings] [--lib <dir>]... [--project <dir>] [file_or_dir[::selector]...]", file=sys.stderr)
                return 2
            inputs = pos_args[1:] if explicit_store else pos_args
            m1 = os.path.join(tmp, "m1.tsv")
            m2 = os.path.join(tmp, "m2.tsv")
            rc = _run_passthrough([elab, "--batch-tests", *eflags, tmp, m1, std_path, *inputs])
            if rc != 0:
                return rc
            rc = _run_passthrough([middle, "--batch-close", m1, m2, std_path])
            if rc != 0:
                return rc
            vm_flags = [] if explicit_store else ["--cli-mode"]
            return _run_passthrough([vm, "--batch-run", *vm_flags, m2, std_path], for_vm=True)

        # Legacy 4-arg mode: `<run.run> <prog.loft> <image.store> <std.store>`
        if len(args) < 4:
            print("stopped: expected `<run.run> <prog.loft> <image.store> <std.store>`", file=sys.stderr)
            return 2
        run_path, prog_p, img_p, std_p = args[0], args[1], args[2], args[3]
        raw_p = os.path.join(tmp, "p.raw.store")
        closed_p = os.path.join(tmp, "p.closed.store")
        rc = _run_passthrough([elab, "--legacy-raw", raw_p, prog_p, img_p, std_p])
        if rc != 0:
            return rc
        rc = _run_passthrough([middle, "--close", "--legacy", raw_p, closed_p, std_p])
        if rc != 0 or not os.path.isfile(closed_p):
            return rc
        return _run_passthrough([vm, "--legacy-run", run_path, closed_p], for_vm=True)
    finally:
        if not os.environ.get("LOFT_KEEP_TMP"):
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
