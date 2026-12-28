#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Self-hosted `loft` CLI driver (`doc/claude/plans/91-self-host/test-runner.md` Sub-arc E).

Provides CLI parity with the Rust `loft` binary for `loft test` and `loft --tests` across both
the self-hosted bytecode runner (`run_front`) and the self-hosted C emitter (`run_front --emit-image`
-> `cgen` -> `cc`), so `loft-suite run --loft <this-driver> --mode both-c` runs unmodified.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
import lil_check  # noqa: E402
import scratch  # noqa: E402
import verdict_cache  # noqa: E402

DISPATCH_FN_RE = re.compile(r'!strcmp\(\s*loft_only\s*,\s*"([^"]+)"\s*\)')
SANDBOX_TOML_RE = re.compile(r"^\s*\[\s*sandbox\b", re.M)


_TARGET_ONLY_ENV = (
    "LOFT_HEADERS",
    "LOFT_WRITE_HEADERS",
    "LOFT_CHECK_HEADERS",
    "LOFT_LONE_MEMBER",
    "LOFT_UNIT_USE",
    "LOFT_C_LINK_SEED",
    "LOFT_C_UNITS",
    "LOFT_TRACE_HEADERS",
    "LOFT_SOURCE_ROOTS",
    "LOFT_PER_FILE",
    "LOFT_SHIP",
    "LOFT_INLINE_OPEN_LAMBDAS",
    "LOFT_WIDTH",
    "LOFT_WIDE_LEDGER",
    "LOFT_NO_CACHE",
    "LOFT_HOME",
    "LOFT_FIX_LINES",
)


def _check_no_backslash_paths(paths):
    for p in paths:
        if p and "\\" in p:
            print(f"loft: the path `{p}` contains `\\`; write `/` as the path separator", file=sys.stderr)
            return False
    return True


def _find_tools():
    loft_host = os.environ.get("LOFT_HOST_BIN") or os.path.join(ROOT, "target", "release", "loft")
    env = scratch.shared_native_env(ROOT, loft_host, dict(os.environ))
    tool_env = {k: v for k, v in env.items() if k not in _TARGET_ONLY_ENV}
    runner = os.environ.get("LOFT_LIL_RUNNER")
    cgen = os.environ.get("LOFT_LIL_CGEN")
    std = os.environ.get("LOFT_LIL_STD_STORE")
    if not runner:
        runner = lil_check.build_runner(loft_host, None, {**tool_env, "LOFT_NO_WARNINGS": "1"})
    if not cgen:
        cgen = lil_check.build_cgen(loft_host, None, {**tool_env, "LOFT_NO_WARNINGS": "1"})
    w32 = env.get("LOFT_WIDTH") == "32"
    if not std or not os.path.isfile(std):
        std_name = "std-w32.store" if w32 else "std.store"
        std = os.path.join(ROOT, "target", "selfhost-tools", std_name)
        os.makedirs(os.path.dirname(std), exist_ok=True)
        if not os.path.isfile(std):
            tmp_std = f"{std}.{os.getpid()}.tmp"
            std_env = {**tool_env, "LOFT_NO_TEXT_BORROW": "1", "LOFT_NO_WARNINGS": "1"}
            if w32:
                std_env["LOFT_WIDTH"] = "32"
            r = subprocess.run([runner, "--emit-std", tmp_std, os.path.join(ROOT, "default")], env=std_env)
            if r.returncode == 0 and os.path.isfile(tmp_std):
                for ext in ("", ".dschema"):
                    if os.path.isfile(tmp_std + ext):
                        os.replace(tmp_std + ext, std + ext)
            elif os.path.isfile(loft_host):
                verdict_cache.ensure_std_store(ROOT, loft_host, std_env, std)
    return loft_host, runner, cgen, std, env


def _collect_dir_loft(d, out):
    try:
        names = sorted(os.listdir(d))
    except OSError:
        return
    for nm in names:
        if nm.startswith("."):
            continue
        p = os.path.join(d, nm)
        if os.path.isfile(p) and nm.endswith(".loft"):
            out.append(p)
        elif os.path.isdir(p) and nm not in ("target", "node_modules"):
            _collect_dir_loft(p, out)


def _collect_specs(inputs):
    eff = inputs if inputs else ["."]
    out = []
    for inp in eff:
        if "::" in inp:
            out.append(inp)
        elif inp.endswith(".loft"):
            out.append(inp)
        elif os.path.isdir(os.path.join(inp, "tests")) and os.path.isfile(os.path.join(inp, "loft.toml")):
            _collect_dir_loft(os.path.join(inp, "tests"), out)
        elif os.path.isdir(inp):
            _collect_dir_loft(inp, out)
        else:
            out.append(inp)
    return out


def _has_sandbox_policy(file_path, cli_project):
    cands = []
    if cli_project:
        cands.append(os.path.join(cli_project, "loft.toml"))
    cur = os.path.dirname(os.path.abspath(file_path))
    for _ in range(12):
        cands.append(os.path.join(cur, "loft.toml"))
        parent = os.path.dirname(cur)
        if parent == cur:
            break
        cur = parent
    for toml in cands:
        if os.path.isfile(toml):
            try:
                txt = open(toml, encoding="utf-8", errors="replace").read()
            except OSError:
                return False
            return SANDBOX_TOML_RE.search(txt) is not None
    return False


def _run_native_tests(runner, cgen, std, base_env, specs, cli_libs, cli_project, no_warn, deny_warn, timeout):
    if not specs:
        print("loft: no test files found", file=sys.stderr)
        return 1
    total_pass = 0
    total_fail = 0
    total_ign = 0
    total_skipped = 0
    files_failed = 0
    sb_seen = False
    sb_files = 0
    tmp = scratch.run_dir("loft-lil-native-test-")
    try:
        for idx, spec in enumerate(specs):
            if "::" in spec:
                path_part, sel_part = spec.split("::", 1)
                sel_names = [s.strip() for s in sel_part.split(",") if s.strip()]
            else:
                path_part, sel_names = spec, []
            if not os.path.isfile(path_part):
                print(f"stopped: cannot read {path_part}", file=sys.stderr)
                return 2
            src = open(path_part, encoding="utf-8", errors="replace").read()
            ignore_file, ignore_fns, fail_file, fail_fns, user_args, _ = lil_check._parse_test_meta(src)
            if _has_sandbox_policy(path_part, cli_project):
                sb_seen = True
                sb_files += 1
            if ignore_file:
                total_ign += 1
                if len(specs) == 1:
                    print(f"  ok    {path_part}  (0 fns, 1 ignored)")
                continue
            cenv = lil_check._cell_env_for(src, base_env)
            if not no_warn:
                cenv.pop("LOFT_NO_WARNINGS", None)
            else:
                cenv["LOFT_NO_WARNINGS"] = "1"
            if deny_warn:
                cenv["LOFT_DENY_WARNINGS"] = "1"

            st_path = os.path.join(tmp, f"p_{idx}.store")
            c_path = os.path.join(tmp, f"p_{idx}.c")
            eflags = []
            for lb in cli_libs:
                eflags.extend(["--lib", lb])
            if cli_project:
                eflags.extend(["--project", cli_project])
            if no_warn:
                eflags.append("--no-warnings")
            if deny_warn:
                eflags.append("--deny-warnings")

            rc_e, out_e, err_e = lil_check._proc(
                [runner, "--emit-image", *eflags, st_path, spec, std], cenv, timeout
            )
            if rc_e != 0:
                if out_e.strip():
                    print(out_e.rstrip())
                if err_e.strip():
                    print(err_e.rstrip(), file=sys.stderr)
                files_failed += 1
                total_fail += 1
                if len(specs) == 1 and rc_e >= 2:
                    return rc_e
                continue

            if not os.path.exists(st_path):
                # Pure compile-time diagnostic test: all expected errors/warnings verified by run_front.
                if out_e.strip():
                    print(out_e.rstrip())
                m_cnt = re.search(r"\((\d+)\s+fns?", out_e)
                total_pass += int(m_cnt.group(1)) if m_cnt else 1
                continue

            # Print any peeled expectation lines emitted during `--emit-image`.
            peeled_credited = []
            for ln in out_e.splitlines():
                print(ln)
                m_peel = re.match(r"^\s*ok\s+\S+::([A-Za-z0-9_]+)\s+\(expected error", ln)
                if m_peel:
                    peeled_credited.append(m_peel.group(1))

            if fail_file:
                total_skipped += 1
                if len(specs) == 1:
                    print(f"  ok    {path_part}  (0 fns)")
                continue

            is_script = lil_check.SCRIPT_ANN.search(src) is not None
            has_cwd = lil_check.CWD_DIRECTIVE_RE.search(src) is not None
            abs_file = os.path.abspath(path_part)
            exec_cwd = os.getcwd() if has_cwd else (os.path.dirname(abs_file) or ".")
            exec_env = {**cenv, "LOFT_SOURCE_DIR": os.path.dirname(abs_file)}

            cgen_cmd = [cgen, st_path, c_path, lil_check.RUNTIME_DIR]
            if not is_script and not (user_args and not sel_names):
                cgen_cmd.append("--tests")
                for sn in sel_names:
                    cgen_cmd.extend(["--fn", sn])
            rc_c, _, err_c = lil_check._proc(cgen_cmd, cenv, timeout)
            if rc_c != 0 or not os.path.exists(c_path):
                err_txt = err_c.strip()
                if "no test functions" in err_txt and peeled_credited:
                    total_pass += len(peeled_credited)
                    plural = "" if len(peeled_credited) == 1 else "s"
                    print(f"  ok    {path_part}  ({len(peeled_credited)} fn{plural}: {', '.join(peeled_credited)})")
                    continue
                if err_txt:
                    print(err_txt, file=sys.stderr)
                print(f"  FAIL  {path_part}  —  cgen exit {rc_c}")
                files_failed += 1
                total_fail += 1
                continue

            rc_cc, bin_path, err_cc, _ = scratch.compile_emitted_c(
                ROOT, c_path, lil_check.RUNTIME_DIR, cenv, timeout
            )
            if rc_cc != 0 or not bin_path:
                if err_cc.strip():
                    print(err_cc.rstrip(), file=sys.stderr)
                print(f"  FAIL  {path_part}  —  cc exit {rc_cc}")
                files_failed += 1
                total_fail += 1
                continue

            if is_script or (user_args and "--tests" not in cgen_cmd):
                rc_x, out_x, err_x = lil_check._proc([bin_path, *user_args], exec_env, timeout, cwd=exec_cwd)
                if out_x:
                    sys.stdout.write(out_x)
                if rc_x == 0:
                    total_pass += 1
                    print(f"  ok    {path_part}  (1 fn: main)")
                else:
                    if err_x.strip():
                        print(err_x.rstrip(), file=sys.stderr)
                    print(f"  FAIL  {path_part}::main  —  exit {rc_x}")
                    print(f"  FAIL  {path_part}  (1 failed, 0 passed)")
                    total_fail += 1
                    files_failed += 1
                continue

            c_src = open(c_path, encoding="utf-8", errors="replace").read()
            emitted_fns = []
            for fn in DISPATCH_FN_RE.findall(c_src):
                if fn not in emitted_fns:
                    emitted_fns.append(fn)
            if sel_names:
                emitted_fns = [fn for fn in emitted_fns if fn in sel_names]

            file_pass = len(peeled_credited)
            file_fail = 0
            file_ign = 0
            passed_names = list(peeled_credited)
            fail_lines = []
            for fn in emitted_fns:
                if fn in peeled_credited:
                    continue
                if fn in ignore_fns:
                    file_ign += 1
                    continue
                if fn in fail_fns:
                    total_skipped += 1
                    continue
                rc_x, out_x, err_x = lil_check._proc([bin_path, fn], exec_env, timeout, cwd=exec_cwd)
                if rc_x == 0:
                    file_pass += 1
                    passed_names.append(fn)
                else:
                    file_fail += 1
                    msg = (err_x.strip() or out_x.strip() or f"exit {rc_x}").splitlines()[-1]
                    fail_lines.append(f"  FAIL  {path_part}::{fn}  —  {msg}")

            total_pass += file_pass
            total_fail += file_fail
            total_ign += file_ign
            if file_fail == 0:
                plural = "" if file_pass == 1 else "s"
                ign_s = f", {file_ign} ignored" if file_ign > 0 else ""
                lst = f": {', '.join(passed_names)}" if passed_names else ""
                print(f"  ok    {path_part}  ({file_pass} fn{plural}{ign_s}{lst})")
            else:
                files_failed += 1
                for fl in fail_lines:
                    print(fl)
                print(f"  FAIL  {path_part}  ({file_fail} failed, {file_pass} passed)")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    skip_note = f", {total_skipped} skipped" if total_skipped > 0 else ""
    if sb_files > 0:
        adm_note = f"; admission checked on {sb_files} file{'' if sb_files == 1 else 's'}"
    elif sb_seen:
        adm_note = "; a [sandbox] policy is present but designated nothing here — admission covered NO code (check the selectors)"
    else:
        adm_note = "; no [sandbox] policy — admission not exercised"
    fword = "file" if len(specs) == 1 else "files"
    scope = f"[ran on native only{skip_note} — the interpreter not exercised: loft test{adm_note}]"
    if files_failed == 0 and total_fail == 0:
        print(f"\ntest result: ok. {total_pass} passed; {len(specs)} {fword}  {scope}")
    else:
        tot = total_pass + total_fail
        print(f"\ntest result: FAILED. {total_fail} failed; {total_pass} passed; {tot} total; {len(specs)} {fword}  {scope}")
    return 1 if files_failed > 0 else 0


def _strip_global_flags(args):
    """Strip leading global CLI options (`--path <dir>`, `--errors[=...]`) before subcommand dispatch."""
    install_dir = ""
    cleaned = []
    i = 0
    while i < len(args):
        t = args[i]
        if t == "--path" and i + 1 < len(args):
            install_dir = args[i + 1]
            i += 2
        elif t.startswith("--errors="):
            i += 1
        elif t == "--errors" and i + 1 < len(args):
            i += 2
        else:
            cleaned.append(t)
            i += 1
    return cleaned, install_dir


def main(argv=None):
    raw_args = list(sys.argv[1:] if argv is None else argv)
    if "--local-tools" in raw_args:
        raw_args = [a for a in raw_args if a != "--local-tools"]
        os.environ["LOFT_LIL_TOOLS"] = "local"
    if raw_args and raw_args[0] in ("--version", "-V"):
        print("loft (self-hosted)")
        return 0
    if raw_args and raw_args[0] in ("--help", "-h"):
        print(__doc__.strip())
        return 0

    # Standard error is the program's: a harness that reads it must not find the tools' lines.
    scratch.QUIET = not sys.stderr.isatty()
    args, _ = _strip_global_flags(raw_args)
    # Check CLI path arguments before building tools (`@PLN254` R18): stop at target program's user args.
    pre_paths = []
    idx_p = 0
    saw_prog = False
    while idx_p < len(args):
        tp = args[idx_p]
        if tp in ("--lib", "--project", "--out", "--emit-c", "--emit-c-bodies", "--emit-image", "--emit-run-image", "--slots-out", "--bytecode-out", "--types-out", "--log-conf") and idx_p + 1 < len(args):
            pre_paths.append(args[idx_p + 1])
            idx_p += 2
            continue
        if tp in ("--fn", "--width", "--timeout", "--why", "--diff") and idx_p + 1 < len(args):
            idx_p += 2
            continue
        if tp.startswith("--out="):
            pre_paths.append(tp[6:])
        elif not tp.startswith("-") and tp not in ("test", "introspect"):
            pre_paths.append(tp)
            if args[0] != "test" and "--tests" not in args:
                saw_prog = True
                break
        idx_p += 1
    if not _check_no_backslash_paths(pre_paths):
        return 2
    for idx_w, tok_w in enumerate(args):
        if tok_w == "--width" and idx_w + 1 < len(args):
            if args[idx_w + 1] not in ("32", "64"):
                print("--width requires 32 or 64", file=sys.stderr)
                return 2
            os.environ["LOFT_WIDTH"] = args[idx_w + 1]
    _, runner, cgen, std, env = _find_tools()
    env = dict(env, PWD=os.getcwd())
    timeout = int(os.environ.get("LOFT_TIMEOUT") or "300")

    if "--emit-image" in args or "--emit-run-image" in args or "--check" in args:
        emit_flag = "--emit-image" if "--emit-image" in args else ("--emit-run-image" if "--emit-run-image" in args else "--check")
        out_img = ""
        cli_libs = []
        cli_project = ""
        targets = []
        no_warn = False
        deny_warn = False
        explain = False
        j = 0
        while j < len(args):
            tok = args[j]
            if tok in ("--emit-image", "--emit-run-image") and j + 1 < len(args):
                out_img = args[j + 1]
                j += 2
            elif tok == "--check":
                j += 1
            elif tok == "--explain":
                explain = True
                j += 1
            elif tok.startswith("--errors="):
                j += 1
            elif tok == "--no-warnings":
                no_warn = True
                j += 1
            elif tok == "--deny-warnings":
                deny_warn = True
                j += 1
            elif tok in ("--interpret", "--bytecode", "--production"):
                j += 1
            elif tok == "--lib" and j + 1 < len(args):
                cli_libs.append(args[j + 1])
                j += 2
            elif tok == "--project" and j + 1 < len(args):
                cli_project = args[j + 1]
                j += 2
            elif tok in ("--timeout", "--log-conf", "--width") and j + 1 < len(args):
                j += 2
            else:
                if not _check_no_backslash_paths([tok]):
                    return 2
                targets.append(os.path.realpath(tok) if os.path.exists(tok) else tok)
                j += 1
        if not _check_no_backslash_paths([out_img, cli_project, *cli_libs, *targets]):
            return 2
        if not targets or (emit_flag != "--check" and not out_img):
            print(f"loft: {emit_flag} needs an input `.loft` file", file=sys.stderr)
            return 2
        lflags = [a for lb in cli_libs for a in ("--lib", lb)] + (["--project", cli_project] if cli_project else [])
        if no_warn:
            lflags.append("--no-warnings")
        if deny_warn:
            lflags.append("--deny-warnings")
        run_env = dict(env, LOFT_EXPLAIN="1") if explain else env
        if emit_flag == "--check":
            tmp_c = scratch.run_dir("loft-lil-check-")
            try:
                out_st = os.path.join(tmp_c, "chk.store")
                p = subprocess.run([runner, "--emit-image", *lflags, out_st, targets[0], std], env=run_env, timeout=timeout)
                if p.returncode == 0:
                    print("ok")
                return p.returncode
            finally:
                shutil.rmtree(tmp_c, ignore_errors=True)
        p = subprocess.run([runner, emit_flag, *lflags, out_img, targets[0], std], env=run_env, timeout=timeout)
        return p.returncode

    if args and (args[0] in ("introspect", "--introspect") or "--introspect" in args):
        sub_args = [a for a in args if a not in ("introspect", "--introspect")]
        no_warn = os.environ.get("LOFT_NO_WARNINGS", "") in ("1", "true") or "--no-warnings" in sub_args
        canon_args = []
        j = 0
        while j < len(sub_args):
            tok = sub_args[j]
            if tok == "--no-warnings":
                j += 1
            elif tok in ("--fn", "--lib", "--project", "--why", "--diff", "--bytecode-out", "--slots-out", "--types-out") and j + 1 < len(sub_args):
                canon_args.extend([tok, sub_args[j + 1]])
                j += 2
            elif not tok.startswith("-") and os.path.exists(tok):
                canon_args.append(os.path.realpath(tok))
                j += 1
            else:
                canon_args.append(tok)
                j += 1
        run_env = dict(env, LOFT_LIL_STD_STORE=std)
        if no_warn:
            run_env["LOFT_NO_WARNINGS"] = "1"
        else:
            run_env.pop("LOFT_NO_WARNINGS", None)
        p = subprocess.run([runner, "introspect", *canon_args], env=run_env, timeout=timeout)
        return p.returncode

    if "--dump" in args:
        cli_libs = []
        cli_project = ""
        targets = []
        j = 0
        while j < len(args):
            tok = args[j]
            if tok in ("--dump", "--interpret", "--bytecode", "--no-warnings", "--deny-warnings", "--production"):
                j += 1
            elif tok == "--lib" and j + 1 < len(args):
                cli_libs.append(args[j + 1])
                j += 2
            elif tok == "--project" and j + 1 < len(args):
                cli_project = args[j + 1]
                j += 2
            elif tok in ("--timeout", "--log-conf", "--width") and j + 1 < len(args):
                j += 2
            else:
                targets.append(os.path.realpath(tok) if os.path.exists(tok) else tok)
                j += 1
        if not targets:
            print("usage: loft [--interpret] --dump [--lib <dir>]... <file.loft>", file=sys.stderr)
            return 2
        fwd = ["--dump"]
        for lb in cli_libs:
            fwd.extend(["--lib", lb])
        if cli_project:
            fwd.extend(["--project", cli_project])
        fwd.append(targets[0])
        run_env = dict(env, LOFT_LIL_STD_STORE=std)
        p = subprocess.run([runner, *fwd], env=run_env, timeout=timeout)
        return p.returncode

    if "--emit-c-bodies" in args:
        out_c = ""
        targets = []
        j = 0
        while j < len(args):
            tok = args[j]
            if tok == "--emit-c-bodies" and j + 1 < len(args):
                out_c = args[j + 1]
                j += 2
            elif tok in ("--lib", "--project", "--timeout", "--log-conf", "--width") and j + 1 < len(args):
                j += 2
            elif tok.startswith("-"):
                j += 1
            else:
                targets.append(os.path.realpath(tok) if os.path.exists(tok) else tok)
                j += 1
        if not out_c or out_c.startswith("-"):
            print("loft: --emit-c-bodies needs the path to write the C bodies to", file=sys.stderr)
            return 2
        if out_c.endswith(".loft"):
            print(f"loft: --emit-c-bodies needs an output `.c` path before `{out_c}`", file=sys.stderr)
            return 2
        if not _check_no_backslash_paths([out_c, *targets]):
            return 2
        tmp = scratch.run_dir("loft-lil-emit-bodies-")
        try:
            src_p = targets[0] if targets else os.path.join(tmp, "stub.loft")
            if not targets:
                with open(src_p, "w", encoding="utf-8") as fh:
                    fh.write("fn main() {}\n")
            st_path = os.path.join(tmp, "prog.store")
            p_e = subprocess.run([runner, "--emit-image", st_path, src_p, std], env=env, timeout=timeout)
            if p_e.returncode != 0 or not os.path.exists(st_path):
                return p_e.returncode or 1
            p_c = subprocess.run([cgen, st_path, out_c, lil_check.RUNTIME_DIR, "--bodies"], env=env, timeout=timeout)
            return p_c.returncode
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    if "--emit-c" in args or "--native-emit" in args:
        out_c = ""
        cli_libs = []
        cli_project = ""
        targets = []
        has_emit_c = False
        has_native_emit = False
        ship_build = False
        lean = False
        no_warn = False
        deny_warn = False
        j = 0
        while j < len(args):
            tok = args[j]
            if tok == "--emit-c" and j + 1 < len(args):
                has_emit_c = True
                out_c = args[j + 1]
                j += 2
            elif tok == "--native-emit":
                has_native_emit = True
                if j + 1 < len(args) and not args[j + 1].startswith("-") and not args[j + 1].endswith(".loft"):
                    out_c = args[j + 1]
                    j += 2
                else:
                    j += 1
            elif tok == "--ship":
                ship_build = True
                j += 1
            elif tok == "--lean":
                lean = True
                j += 1
            elif tok == "--no-warnings":
                no_warn = True
                j += 1
            elif tok == "--deny-warnings":
                deny_warn = True
                j += 1
            elif tok in ("--native", "--native-c", "--interpret", "--production"):
                j += 1
            elif tok == "--lib" and j + 1 < len(args):
                cli_libs.append(args[j + 1])
                j += 2
            elif tok == "--project" and j + 1 < len(args):
                cli_project = args[j + 1]
                j += 2
            elif tok in ("--timeout", "--log-conf", "--width") and j + 1 < len(args):
                j += 2
            else:
                if not _check_no_backslash_paths([tok]):
                    return 2
                targets.append(os.path.realpath(tok) if os.path.exists(tok) else tok)
                j += 1
        if not _check_no_backslash_paths([out_c, cli_project, *cli_libs, *targets]):
            return 2
        if ship_build and has_emit_c:
            print("loft: --ship: --emit-c writes C source only; compile it with your C compiler's release flags", file=sys.stderr)
            return 2
        if not targets:
            print("loft: --emit-c needs an output `.c` path and an input `.loft` file", file=sys.stderr)
            return 2
        if not out_c and has_native_emit:
            d = os.path.dirname(targets[0])
            st = os.path.splitext(os.path.basename(targets[0]))[0]
            ldir = os.path.join(d, ".loft") if d else ".loft"
            os.makedirs(ldir, exist_ok=True)
            out_c = os.path.join(ldir, f"{st}.c")
        if not out_c:
            print("loft: --emit-c needs an output `.c` path and an input `.loft` file", file=sys.stderr)
            return 2
        lflags = [a for lb in cli_libs for a in ("--lib", lb)] + (["--project", cli_project] if cli_project else [])
        if no_warn:
            lflags.append("--no-warnings")
        if deny_warn:
            lflags.append("--deny-warnings")
        run_env = dict(env)
        if ship_build:
            run_env["LOFT_SHIP"] = "1"
            lflags.append("--ship")
        elif has_native_emit and not lean:
            lflags.append("--open-world")
            run_env["LOFT_INLINE_OPEN_LAMBDAS"] = "1"
        tmp = scratch.run_dir("loft-lil-emit-c-")
        try:
            st_path = os.path.join(tmp, "prog.store")
            p_e = subprocess.run([runner, "--emit-image", *lflags, st_path, targets[0], std], env=run_env, timeout=timeout)
            if p_e.returncode != 0 or not os.path.exists(st_path):
                return p_e.returncode or 1
            scratch.ensure_tls_archive_for_source(targets[0], lil_check.RUNTIME_DIR, run_env)
            p_c = subprocess.run([cgen, st_path, out_c, lil_check.RUNTIME_DIR], env=run_env, timeout=timeout)
            return p_c.returncode
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    is_test_subcmd = bool(args and args[0] == "test")
    has_tests_flag = "--tests" in args
    if is_test_subcmd or has_tests_flag:
        native_mode = False
        no_warn = os.environ.get("LOFT_NO_WARNINGS", "") in ("1", "true")
        deny_warn = os.environ.get("LOFT_DENY_WARNINGS", "") in ("1", "true")
        cli_libs = []
        cli_project = ""
        targets = []
        i = 1 if is_test_subcmd else 0
        while i < len(args):
            t = args[i]
            if t in ("--tests", "--interpret", "--production"):
                i += 1
            elif t in ("--native", "--native-c"):
                native_mode = True
                i += 1
            elif t == "--no-warnings":
                no_warn = True
                i += 1
            elif t == "--deny-warnings":
                deny_warn = True
                i += 1
            elif t == "--lib" and i + 1 < len(args):
                cli_libs.append(args[i + 1])
                i += 2
            elif t == "--project" and i + 1 < len(args):
                cli_project = args[i + 1]
                i += 2
            elif t == "--timeout" and i + 1 < len(args):
                try:
                    timeout = int(args[i + 1])
                except ValueError:
                    pass
                i += 2
            elif t in ("--log-conf", "--width") and i + 1 < len(args):
                i += 2
            else:
                targets.append(t)
                i += 1

        if not _check_no_backslash_paths([cli_project, *cli_libs, *targets]):
            return 2
        if not native_mode:
            run_env = dict(env, LOFT_LIL_STD_STORE=std)
            if not no_warn:
                run_env.pop("LOFT_NO_WARNINGS", None)
            fwd = ["test"]
            if no_warn:
                fwd.append("--no-warnings")
            if deny_warn:
                fwd.append("--deny-warnings")
            for lb in cli_libs:
                fwd.extend(["--lib", lb])
            if cli_project:
                fwd.extend(["--project", cli_project])
            fwd.extend(_collect_specs(targets))
            p = subprocess.run([runner, *fwd], env=run_env, timeout=timeout)
            return p.returncode

        specs = _collect_specs(targets)
        return _run_native_tests(runner, cgen, std, env, specs, cli_libs, cli_project, no_warn, deny_warn, timeout)

    # Non-test execution (`loft [--interpret | --native | --native-c | --ship] [--lib <dir>]... <file.loft> [args...]`)
    native_prog = False
    ship_build = False
    lean = False
    interpret_explicit = False
    cli_libs = []
    cli_project = ""
    rest = []
    i = 0
    while i < len(args):
        t = args[i]
        if not rest and t in ("--interpret", "--bytecode"):
            interpret_explicit = True
            native_prog = False
            i += 1
        elif not rest and t in ("--native", "--native-c"):
            native_prog = True
            i += 1
        elif not rest and t == "--ship":
            ship_build = True
            if not interpret_explicit:
                native_prog = True
            i += 1
        elif not rest and t == "--lean":
            lean = True
            i += 1
        elif not rest and t == "--lib" and i + 1 < len(args):
            cli_libs.append(args[i + 1])
            i += 2
        elif not rest and t == "--project" and i + 1 < len(args):
            cli_project = args[i + 1]
            i += 2
        elif not rest and t == "--timeout" and i + 1 < len(args):
            try:
                timeout = int(args[i + 1])
            except ValueError:
                pass
            i += 2
        elif not rest and t in ("--no-warnings", "--deny-warnings", "--production"):
            i += 1
        else:
            rest.append(t)
            rest.extend(args[i + 1:])
            break
    if ship_build and interpret_explicit:
        print("loft: --ship: --interpret runs the program without building it; drop one of the two", file=sys.stderr)
        return 2
    if not rest:
        print("usage: loft [test | --tests] [--interpret | --native | --native-c] [options] [file_or_dir]", file=sys.stderr)
        return 2
    prog, prog_args = rest[0], rest[1:]
    if not _check_no_backslash_paths([prog, cli_project, *cli_libs]):
        return 2
    lflags = [a for lb in cli_libs for a in ("--lib", lb)] + (["--project", cli_project] if cli_project else [])
    if not native_prog:
        p = subprocess.run([runner, "--pure", *lflags, std, prog, *prog_args], env=env, timeout=timeout)
        return p.returncode
    run_env = dict(env)
    if ship_build:
        run_env["LOFT_SHIP"] = "1"
        lflags.append("--ship")
    elif not lean:
        lflags.append("--open-world")
        run_env["LOFT_INLINE_OPEN_LAMBDAS"] = "1"
    tmp = scratch.run_dir("loft-lil-native-prog-")
    try:
        st_path = os.path.join(tmp, "prog.store")
        c_path = os.path.join(tmp, "prog.c")
        p_e = subprocess.run([runner, "--emit-image", *lflags, st_path, prog, std], env=run_env, timeout=timeout)
        if p_e.returncode != 0 or not os.path.exists(st_path):
            return p_e.returncode or 1
        scratch.ensure_tls_archive_for_source(prog, lil_check.RUNTIME_DIR, run_env)
        p_c = subprocess.run([cgen, st_path, c_path, lil_check.RUNTIME_DIR], env=run_env, timeout=timeout)
        if p_c.returncode != 0 or not os.path.exists(c_path):
            return p_c.returncode or 3
        rc_cc, bin_path, err_cc, _ = scratch.compile_emitted_c(ROOT, c_path, lil_check.RUNTIME_DIR, run_env, timeout)
        if rc_cc != 0 or not bin_path:
            sys.stderr.write(err_cc)
            return rc_cc or 1
        p_x = subprocess.run([bin_path, *prog_args], env=env, timeout=timeout)
        return p_x.returncode
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
