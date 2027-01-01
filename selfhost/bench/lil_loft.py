#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Self-hosted `loft` CLI driver (`doc/claude/plans/91-self-host/test-runner.md` Sub-arc E).

Provides CLI parity with the Rust `loft` binary for `loft test` and `loft --tests` across both
the self-hosted bytecode runner (`run_front`) and the self-hosted C emitter (`run_front --emit-image`
-> `cgen` -> `cc`), so `loft-suite run --loft <this-driver> --mode both-c` runs unmodified.
"""
import hashlib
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


_TOOL_BUILD_ENV = {
    "LOFT_HOST_BIN",
    "LOFT_STDLIB_UNIT_DIR",
    "LOFT_NATIVE_CACHE_DIR",
    "LOFT_CC",
    "LOFT_TIMEOUT",
    "LOFT_C_UNITS_JOBS",
    *scratch.NOT_THE_COMPILERS,
}


def _is_tool_build_env_key(k):
    return (
        not k.startswith("LOFT_")
        or k in _TOOL_BUILD_ENV
        or k.startswith("LOFT_LIL_")
        or k.startswith("LOFT_TOOLS_")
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
    tool_env = {k: v for k, v in env.items() if _is_tool_build_env_key(k)}
    runner = os.environ.get("LOFT_LIL_RUNNER")
    cgen = os.environ.get("LOFT_LIL_CGEN")
    std = os.environ.get("LOFT_LIL_STD_STORE")
    pre_stages = os.environ.get("LOFT_LIL_STAGES")
    if not runner and pre_stages:
        beside = os.path.join(os.path.dirname(os.path.abspath(pre_stages)), "run_front" + (".cmd" if os.name == "nt" else ""))
        if os.path.isfile(beside) and os.access(beside, os.X_OK):
            runner = beside
        else:
            exe_ext = ".exe" if os.name == "nt" else ""
            given = tuple(os.path.join(pre_stages, n, n + exe_ext) for n in scratch.STAGES)
            if all(os.path.isfile(g) and os.access(g, os.X_OK) for g in given):
                h = hashlib.sha256("|".join(given).encode("utf-8")).hexdigest()[:16]
                wrap_dir = os.path.join(scratch.own_cache_base(ROOT), f"run_front-stages-{h}")
                runner = scratch.write_runner_shim(ROOT, given, wrap_dir)
    if not runner:
        runner = lil_check.build_runner(loft_host, None, {**tool_env, "LOFT_NO_WARNINGS": "1"})
    if not cgen:
        cgen = lil_check.build_cgen(loft_host, None, {**tool_env, "LOFT_NO_WARNINGS": "1"})
    w32 = env.get("LOFT_WIDTH") == "32"
    if not std or not os.path.isfile(std):
        std_name = "std-w32.store" if w32 else "std.store"
        std_tag = os.path.basename(os.path.dirname(runner)) if runner else ""
        if std_tag:
            std_name = f"{std_tag}-{std_name}"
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


def _is_special_spec(spec):
    path_part = spec.split("::", 1)[0]
    if not os.path.isfile(path_part):
        return False
    try:
        src = open(path_part, encoding="utf-8", errors="replace").read()
    except OSError:
        return False
    return (
        lil_check._has_companions(path_part)
        or lil_check.FRESH_PROCESS_RE.search(src) is not None
        or lil_check.ARMED_FAIL_RE.search(src) is not None
        or lil_check.ARMED_LINE_RE.search(src) is not None
    )


def _worst_exit(a, b):
    rank = {0: 0, 101: 6, 3: 5, 4: 4, 124: 3, 2: 2}
    return b if rank.get(b, 1 if b else 0) > rank.get(a, 1 if a else 0) else a


def _run_one_special_interpret(runner, std, base_env, spec, cli_libs, cli_project, no_warn, deny_warn, timeout, tmp, idx):
    path_part, sel_part = (spec.split("::", 1) + [""])[:2]
    sel_names = [s.strip() for s in sel_part.split(",") if s.strip()]
    src = open(path_part, encoding="utf-8", errors="replace").read()
    ignore_file, ignore_fns, fail_file, fail_fns, user_args, _ = lil_check._parse_test_meta(src)
    sb = _has_sandbox_policy(path_part, cli_project)
    if ignore_file:
        return 0, 0, 1, 0, sb, f"  ok    {path_part}  (0 fns, 1 ignored)"

    exp_stdout, log_conf_p, exp_log = lil_check._companions_for(path_part)
    base_cenv = lil_check._base_cell_env_for(src, base_env)
    base_cenv["LOFT_LIL_STD_STORE"] = std
    if not no_warn:
        base_cenv.pop("LOFT_NO_WARNINGS", None)
    else:
        base_cenv["LOFT_NO_WARNINGS"] = "1"
    if deny_warn:
        base_cenv["LOFT_DENY_WARNINGS"] = "1"

    file_libs = list(cli_libs)
    for d in lil_check.elab_gate.lib_dirs(src, path_part):
        if d not in file_libs:
            file_libs.append(d)
    lib_flags = [a for lb in file_libs for a in ("--lib", lb)]
    proj_flags = ["--project", cli_project] if cli_project else []
    is_prog = (
        (exp_stdout is not None or log_conf_p is not None or exp_log is not None)
        and not sel_names
        and not any(ln.strip() == "#test" for ln in src.splitlines())
        and not fail_file
        and not fail_fns
    )
    has_cwd = lil_check.CWD_DIRECTIVE_RE.search(src) is not None
    abs_file = os.path.abspath(path_part)
    exec_cwd = os.getcwd() if has_cwd else (os.path.dirname(abs_file) or ".")

    runs = [r for r in lil_check._parse_armed_runs(src) if not r["ship"]] or lil_check._parse_armed_runs("")
    first_stdout = None
    file_pass = 0
    report_line = ""
    for r_idx, arun in enumerate(runs):
        job_tmp = tempfile.mkdtemp(prefix=f"sp-i-{idx}-{r_idx}-", dir=tmp)
        try:
            cenv = lil_check._apply_armed_run({**base_cenv, "TMPDIR": job_tmp}, arun)
            deny = deny_warn or cenv.get("LOFT_DENY_WARNINGS") in ("1", "true")
            staged_conf, log_txt = lil_check._stage_log_conf(log_conf_p, job_tmp)
            if staged_conf:
                cenv["LOFT_LOG_CONF"] = staged_conf
            if is_prog and not deny:
                rc_r, out_r, err_r = lil_check._proc(
                    [runner, "--pure", *lib_flags, *proj_flags, std, abs_file, *user_args],
                    cenv, timeout, cwd=exec_cwd,
                )
                got_out = lil_check.STORE_REPORT_RE.sub("", out_r)
                run_pass = 1
                if r_idx == 0:
                    if out_r:
                        sys.stdout.write(out_r)
                    report_line = f"  ok    {path_part}  (1 fn: main)"
            else:
                wflags = []
                if deny:
                    wflags.append("--deny-warnings")
                elif no_warn and not cenv.get("LOFT_LINT_STRICT_INDEX"):
                    wflags.append("--no-warnings")
                rc_r, out_r, err_r = lil_check._proc(
                    [runner, "test", *wflags, *lib_flags, *proj_flags, spec],
                    cenv, timeout,
                )
                got_out = lil_check._strip_test_noise(out_r)
                m_ok = re.search(r"^\s*ok\s+\S+\s+\((\d+)\s+fns?", out_r, re.M)
                run_pass = int(m_ok.group(1)) if m_ok else 1
                if r_idx == 0:
                    kept = [ln for ln in out_r.splitlines() if not ln.startswith("test result:") and not ln.startswith("coverage:") and not ln.startswith("  ") or ln.startswith("  ok ") or ln.startswith("  FAIL ")]
                    report_line = "\n".join(kept).rstrip() or f"  ok    {path_part}  ({run_pass} fn)"
            if rc_r != 0:
                if err_r.strip():
                    print(err_r.rstrip(), file=sys.stderr)
                return 0, 1, 0, rc_r, sb, f"  FAIL  {path_part}  —  armed run {r_idx + 1} exit {rc_r}"
            if cenv.get("LOFT_DOUBLE_FREE") and lil_check.DOUBLE_FREE_RE.search(out_r + err_r):
                return 0, 1, 0, 1, sb, f"  FAIL  {path_part}  —  double-free detected"
            if exp_stdout is not None and got_out != exp_stdout:
                return 0, 1, 0, 1, sb, f"  FAIL  {path_part}  —  stdout mismatch against .stdout"
            if exp_stdout is None and not fail_file and not fail_fns and not ignore_fns:
                if first_stdout is None:
                    first_stdout = got_out
                elif got_out != first_stdout:
                    return 0, 1, 0, 1, sb, f"  FAIL  {path_part}  —  armed run {r_idx + 1} stdout differed from run 1"
            if not lil_check._check_log_records(log_txt, exp_log):
                return 0, 1, 0, 1, sb, f"  FAIL  {path_part}  —  log records mismatch against .log.expected"
            if r_idx == 0:
                file_pass = run_pass
        finally:
            shutil.rmtree(job_tmp, ignore_errors=True)

    for f_idx, afail in enumerate(lil_check._parse_armed_fails(src)):
        if afail["ship"]:
            continue
        job_tmp = tempfile.mkdtemp(prefix=f"sp-if-{idx}-{f_idx}-", dir=tmp)
        try:
            fenv = lil_check._apply_armed_run({**base_cenv, "TMPDIR": job_tmp}, afail)
            fdeny = deny_warn or fenv.get("LOFT_DENY_WARNINGS") in ("1", "true")
            wflags = ["--deny-warnings"] if fdeny else []
            rc_f, out_f, err_f = lil_check._proc(
                [runner, "test", *wflags, *lib_flags, *proj_flags, spec],
                fenv, timeout,
            )
            combined = f"{out_f}\n{err_f}"
            if rc_f == 0:
                return 0, 1, 0, 1, sb, f"  FAIL  {path_part}  —  @ARMED_FAIL {f_idx + 1} unexpectedly passed"
            if afail["expected"] and afail["expected"] not in combined:
                return 0, 1, 0, 1, sb, f"  FAIL  {path_part}  —  @ARMED_FAIL {f_idx + 1} missing {afail['expected']!r}"
        finally:
            shutil.rmtree(job_tmp, ignore_errors=True)

    if file_pass == 0:
        file_pass = 1
        report_line = f"  ok    {path_part}  (1 fn)"
    return file_pass, 0, 0, 0, sb, report_line


def _run_interpret_tests(runner, std, base_env, specs, cli_libs, cli_project, no_warn, deny_warn, timeout):
    if not specs:
        print("loft: no test files found", file=sys.stderr)
        return 1
    run_env = dict(base_env, LOFT_LIL_STD_STORE=std)
    if not no_warn:
        run_env.pop("LOFT_NO_WARNINGS", None)
    base_flags = ["test"]
    if no_warn:
        base_flags.append("--no-warnings")
    if deny_warn:
        base_flags.append("--deny-warnings")
    for lb in cli_libs:
        base_flags.extend(["--lib", lb])
    if cli_project:
        base_flags.extend(["--project", cli_project])

    if not any(_is_special_spec(sp) for sp in specs):
        p = subprocess.run([runner, *base_flags, *specs], env=run_env, timeout=timeout)
        return p.returncode

    total_pass = 0
    total_fail = 0
    files_failed = 0
    worst_rc = 0
    sb_seen = False
    sb_files = 0
    tmp = scratch.run_dir("loft-lil-interp-test-")
    try:
        plain_chunk = []

        def _flush_plain():
            nonlocal total_pass, total_fail, files_failed, worst_rc, sb_seen, sb_files
            if not plain_chunk:
                return
            chunk = list(plain_chunk)
            plain_chunk.clear()
            for sp in chunk:
                p0 = sp.split("::", 1)[0]
                if _has_sandbox_policy(p0, cli_project):
                    sb_seen = True
                    sb_files += 1
            rc_c, out_c, err_c = lil_check._proc([runner, *base_flags, *chunk], run_env, timeout)
            for ln in out_c.splitlines():
                if ln.startswith("test result:"):
                    m_ok = re.search(r"test result: ok\.\s+(\d+)\s+passed", ln)
                    m_fl = re.search(r"test result: FAILED\.\s+(\d+)\s+failed;\s+(\d+)\s+passed", ln)
                    if m_ok:
                        total_pass += int(m_ok.group(1))
                    elif m_fl:
                        total_fail += int(m_fl.group(1))
                        total_pass += int(m_fl.group(2))
                    continue
                print(ln)
            if err_c.strip():
                print(err_c.rstrip(), file=sys.stderr)
            if rc_c != 0:
                files_failed += max(1, sum(1 for ln in out_c.splitlines() if ln.startswith("  FAIL  ") and "::" not in ln))
                worst_rc = _worst_exit(worst_rc, rc_c)

        for idx, sp in enumerate(specs):
            if _is_special_spec(sp):
                _flush_plain()
                fp, ff, _fi, rc_s, sb, rline = _run_one_special_interpret(
                    runner, std, base_env, sp, cli_libs, cli_project, no_warn, deny_warn, timeout, tmp, idx,
                )
                if sb:
                    sb_seen = True
                    sb_files += 1
                if rline:
                    print(rline)
                total_pass += fp
                total_fail += ff
                if ff > 0 or rc_s != 0:
                    files_failed += 1
                    worst_rc = _worst_exit(worst_rc, rc_s or 1)
            else:
                plain_chunk.append(sp)
        _flush_plain()
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    if sb_files > 0:
        adm_note = f"; admission checked on {sb_files} file{'' if sb_files == 1 else 's'}"
    elif sb_seen:
        adm_note = "; a [sandbox] policy is present but designated nothing here — admission covered NO code (check the selectors)"
    else:
        adm_note = "; no [sandbox] policy — admission not exercised"
    fword = "file" if len(specs) == 1 else "files"
    scope = f"[ran on the interpreter only — native not exercised: loft test --native{adm_note}]"
    if files_failed == 0 and total_fail == 0:
        print(f"\ntest result: ok. {total_pass} passed; {len(specs)} {fword}  {scope}")
        return 0
    tot = total_pass + total_fail
    print(f"\ntest result: FAILED. {total_fail} failed; {total_pass} passed; {tot} total; {len(specs)} {fword}  {scope}")
    if len(specs) == 1 and worst_rc >= 2:
        return worst_rc
    return _worst_exit(worst_rc, 1)


def _run_one_native_config(runner, cgen, std, cenv, spec, path_part, sel_names, src, cli_libs, cli_project, no_warn, deny_warn, timeout, tmp, tag, *, exp_stdout=None, log_conf_p=None, exp_log=None, quiet=False):
    ignore_file, ignore_fns, fail_file, fail_fns, user_args, _ = lil_check._parse_test_meta(src)
    st_path = os.path.join(tmp, f"p_{tag}.store")
    c_path = os.path.join(tmp, f"p_{tag}.c")
    deny = deny_warn or cenv.get("LOFT_DENY_WARNINGS") in ("1", "true")
    is_ship = bool(cenv.get("LOFT_SHIP"))
    eflags = []
    for lb in cli_libs:
        eflags.extend(["--lib", lb])
    if cli_project:
        eflags.extend(["--project", cli_project])
    if deny:
        eflags.append("--deny-warnings")
    elif no_warn and not cenv.get("LOFT_LINT_STRICT_INDEX"):
        eflags.append("--no-warnings")
    if is_ship:
        eflags.append("--ship")

    rc_e, out_e, err_e = lil_check._proc(
        [runner, "--emit-image", *eflags, st_path, spec, std], cenv, timeout
    )
    if rc_e != 0:
        return rc_e, 0, 1, 0, 0, "", f"{out_e}\n{err_e}", [f"  FAIL  {path_part}  —  compile exit {rc_e}"]

    if not os.path.exists(st_path):
        m_cnt = re.search(r"\((\d+)\s+fns?", out_e)
        cnt = int(m_cnt.group(1)) if m_cnt else 1
        return 0, cnt, 0, 0, 0, "", out_e, [out_e.rstrip()] if (out_e.strip() and not quiet) else []

    peeled_credited = []
    out_lines = []
    for ln in out_e.splitlines():
        if not quiet:
            out_lines.append(ln)
        m_peel = re.match(r"^\s*ok\s+\S+::([A-Za-z0-9_]+)\s+\(expected error", ln)
        if m_peel:
            peeled_credited.append(m_peel.group(1))

    if fail_file:
        return 0, 0, 0, 0, 1, "", "", out_lines

    is_prog = (
        lil_check.SCRIPT_ANN.search(src) is not None
        or (user_args and not sel_names)
        or ((exp_stdout is not None or log_conf_p is not None or exp_log is not None) and not sel_names and not any(ln.strip() == "#test" for ln in src.splitlines()) and not fail_fns)
    )
    has_cwd = lil_check.CWD_DIRECTIVE_RE.search(src) is not None
    abs_file = os.path.abspath(path_part)
    exec_cwd = os.getcwd() if has_cwd else (os.path.dirname(abs_file) or ".")
    staged_conf, log_txt = lil_check._stage_log_conf(log_conf_p, tmp)
    exec_env = {**cenv, "LOFT_SOURCE_DIR": os.path.dirname(abs_file)}
    if staged_conf:
        exec_env["LOFT_LOG_CONF"] = staged_conf

    cgen_cmd = [cgen]
    if is_ship:
        cgen_cmd.append("--ship")
    cgen_cmd.extend([st_path, c_path, lil_check.RUNTIME_DIR])
    if not is_prog:
        cgen_cmd.append("--tests")
        for sn in sel_names:
            cgen_cmd.extend(["--fn", sn])
    rc_c, _, err_c = lil_check._proc(cgen_cmd, cenv, timeout)
    if rc_c != 0 or not os.path.exists(c_path):
        err_txt = err_c.strip()
        if "no test functions" in err_txt and peeled_credited:
            plural = "" if len(peeled_credited) == 1 else "s"
            out_lines.append(f"  ok    {path_part}  ({len(peeled_credited)} fn{plural}: {', '.join(peeled_credited)})")
            return 0, len(peeled_credited), 0, 0, 0, "", "", out_lines
        return rc_c or 3, 0, 1, 0, 0, "", err_txt, [*out_lines, f"  FAIL  {path_part}  —  cgen exit {rc_c}"]

    file_libs = list(cli_libs)
    for d in lil_check.elab_gate.lib_dirs(src, path_part):
        if d not in file_libs:
            file_libs.append(d)
    shims = lil_check._pkg_shim_sos(path_part, file_libs)
    cc_libs = ("-lm", "-lpthread", "-ldl", *(x for s in shims for x in (s, f"-Wl,-rpath,{os.path.dirname(s)}")))
    rc_cc, bin_path, err_cc, _ = scratch.compile_emitted_c(
        ROOT, c_path, lil_check.RUNTIME_DIR, cenv, timeout, libs=cc_libs
    )
    if rc_cc != 0 or not bin_path:
        return rc_cc or 1, 0, 1, 0, 0, "", err_cc, [*out_lines, f"  FAIL  {path_part}  —  cc exit {rc_cc}"]

    check_leak = bool(cenv.get("LOFT_NATIVE_LEAK_CHECK") or cenv.get("LOFT_LEAK_CHECK"))
    check_df = bool(cenv.get("LOFT_DOUBLE_FREE"))

    if is_prog:
        rc_x, out_x, err_x = lil_check._proc([bin_path, *user_args], exec_env, timeout, cwd=exec_cwd)
        got_out = lil_check.STORE_REPORT_RE.sub("", out_x)
        combined = f"{out_x}\n{err_x}"
        if not quiet and out_x:
            sys.stdout.write(out_x)
        if rc_x != 0:
            return rc_x, 0, 1, 0, 0, got_out, combined, [*out_lines, f"  FAIL  {path_part}::main  —  exit {rc_x}", f"  FAIL  {path_part}  (1 failed, 0 passed)"]
        if check_df and lil_check.DOUBLE_FREE_RE.search(combined):
            return 1, 0, 1, 0, 0, got_out, combined, [*out_lines, f"  FAIL  {path_part}  —  double-free detected"]
        if check_leak and "stores not freed at program exit" in err_x:
            return 1, 0, 1, 0, 0, got_out, combined, [*out_lines, f"  FAIL  {path_part}  —  store leak detected"]
        if exp_stdout is not None and got_out != exp_stdout:
            return 1, 0, 1, 0, 0, got_out, combined, [*out_lines, f"  FAIL  {path_part}  —  stdout mismatch against .stdout"]
        if not lil_check._check_log_records(log_txt, exp_log):
            return 1, 0, 1, 0, 0, got_out, combined, [*out_lines, f"  FAIL  {path_part}  —  log records mismatch against .log.expected"]
        out_lines.append(f"  ok    {path_part}  (1 fn: main)")
        return 0, 1, 0, 0, 0, got_out, combined, out_lines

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
    file_skip = 0
    passed_names = list(peeled_credited)
    fail_lines = []
    outs = []
    errs = []
    for fn in emitted_fns:
        if fn in peeled_credited:
            continue
        if fn in ignore_fns:
            file_ign += 1
            continue
        if fn in fail_fns:
            file_skip += 1
            continue
        given = () if not user_args or lil_check._takes_nothing(path_part, fn) else user_args
        rc_x, out_x, err_x = lil_check._proc([bin_path, fn, *given], exec_env, timeout, cwd=exec_cwd)
        outs.append(lil_check.STORE_REPORT_RE.sub("", out_x))
        errs.append(f"{out_x}\n{err_x}")
        if rc_x != 0 or (check_df and lil_check.DOUBLE_FREE_RE.search(out_x + err_x)):
            file_fail += 1
            msg = (err_x.strip() or out_x.strip() or f"exit {rc_x}").splitlines()[-1]
            fail_lines.append(f"  FAIL  {path_part}::{fn}  —  {msg}")
        elif check_leak and "stores not freed at program exit" in err_x:
            file_fail += 1
            fail_lines.append(f"  FAIL  {path_part}::{fn}  —  store leak")
        else:
            file_pass += 1
            passed_names.append(fn)

    got_out = "".join(outs)
    combined = "\n".join(errs)
    if file_fail == 0:
        if exp_stdout is not None and got_out != exp_stdout:
            return 1, file_pass, 1, file_ign, file_skip, got_out, combined, [*out_lines, f"  FAIL  {path_part}  —  stdout mismatch against .stdout"]
        if not lil_check._check_log_records(log_txt, exp_log):
            return 1, file_pass, 1, file_ign, file_skip, got_out, combined, [*out_lines, f"  FAIL  {path_part}  —  log records mismatch against .log.expected"]
        plural = "" if file_pass == 1 else "s"
        ign_s = f", {file_ign} ignored" if file_ign > 0 else ""
        lst = f": {', '.join(passed_names)}" if passed_names else ""
        out_lines.append(f"  ok    {path_part}  ({file_pass} fn{plural}{ign_s}{lst})")
        return 0, file_pass, 0, file_ign, file_skip, got_out, combined, out_lines
    return 1, file_pass, file_fail, file_ign, file_skip, got_out, combined, [*out_lines, *fail_lines, f"  FAIL  {path_part}  ({file_fail} failed, {file_pass} passed)"]


def _run_native_tests(runner, cgen, std, base_env, specs, cli_libs, cli_project, no_warn, deny_warn, timeout):
    if not specs:
        print("loft: no test files found", file=sys.stderr)
        return 1
    total_pass = 0
    total_fail = 0
    total_ign = 0
    total_skipped = 0
    files_failed = 0
    worst_rc = 0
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
            ignore_file, ignore_fns, fail_file, fail_fns, _, _ = lil_check._parse_test_meta(src)
            if _has_sandbox_policy(path_part, cli_project):
                sb_seen = True
                sb_files += 1
            if ignore_file:
                total_ign += 1
                if len(specs) == 1:
                    print(f"  ok    {path_part}  (0 fns, 1 ignored)")
                continue

            exp_stdout, log_conf_p, exp_log = lil_check._companions_for(path_part)
            base_cenv = lil_check._base_cell_env_for(src, base_env)
            if not no_warn:
                base_cenv.pop("LOFT_NO_WARNINGS", None)
            else:
                base_cenv["LOFT_NO_WARNINGS"] = "1"
            if deny_warn:
                base_cenv["LOFT_DENY_WARNINGS"] = "1"

            runs = lil_check._parse_armed_runs(src)
            first_stdout = None
            file_failed = False
            first_lines = []
            fp0 = fi0 = fs0 = 0
            for r_idx, arun in enumerate(runs):
                cenv = lil_check._apply_armed_run(base_cenv, arun)
                rc_r, fp, ff, fi, fs, got_out, err_txt, lines = _run_one_native_config(
                    runner, cgen, std, cenv, spec, path_part, sel_names, src,
                    cli_libs, cli_project, no_warn, deny_warn, timeout, tmp,
                    f"{idx}_r{r_idx}", exp_stdout=exp_stdout, log_conf_p=log_conf_p,
                    exp_log=exp_log, quiet=(r_idx > 0),
                )
                if rc_r != 0 or ff > 0:
                    if err_txt.strip():
                        print(err_txt.rstrip(), file=sys.stderr)
                    for ln in lines:
                        print(ln)
                    file_failed = True
                    files_failed += 1
                    total_fail += max(1, ff)
                    worst_rc = _worst_exit(worst_rc, rc_r or 1)
                    if len(specs) == 1 and rc_r >= 2:
                        return rc_r
                    break
                if exp_stdout is None and not fail_file and not fail_fns and not ignore_fns:
                    if first_stdout is None:
                        first_stdout = got_out
                    elif got_out != first_stdout:
                        print(f"  FAIL  {path_part}  —  armed run {r_idx + 1} stdout differed from run 1")
                        file_failed = True
                        files_failed += 1
                        total_fail += 1
                        worst_rc = _worst_exit(worst_rc, 1)
                        break
                if r_idx == 0:
                    first_lines = lines
                    fp0, fi0, fs0 = fp, fi, fs

            if file_failed:
                continue

            for f_idx, afail in enumerate(lil_check._parse_armed_fails(src)):
                if afail["interp_only"]:
                    continue
                fenv = lil_check._apply_armed_run(base_cenv, afail)
                rc_f, _fp, ff, _fi, _fs, _go, combined_f, _lines = _run_one_native_config(
                    runner, cgen, std, fenv, spec, path_part, sel_names, src,
                    cli_libs, cli_project, no_warn, deny_warn, timeout, tmp,
                    f"{idx}_f{f_idx}", quiet=True,
                )
                if rc_f == 0 and ff == 0:
                    print(f"  FAIL  {path_part}  —  @ARMED_FAIL {f_idx + 1} unexpectedly passed")
                    file_failed = True
                    files_failed += 1
                    total_fail += 1
                    worst_rc = _worst_exit(worst_rc, 1)
                    break
                if afail["expected"] and afail["expected"] not in combined_f:
                    print(f"  FAIL  {path_part}  —  @ARMED_FAIL {f_idx + 1} missing {afail['expected']!r}")
                    file_failed = True
                    files_failed += 1
                    total_fail += 1
                    worst_rc = _worst_exit(worst_rc, 1)
                    break

            if file_failed:
                continue

            if fail_file and len(specs) == 1 and not first_lines:
                print(f"  ok    {path_part}  (0 fns)")
            else:
                for ln in first_lines:
                    print(ln)
            total_pass += fp0
            total_ign += fi0
            total_skipped += fs0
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


def _release_version():
    vpath = os.path.join(ROOT, "selfhost", "src", "loft_version.loft")
    try:
        m = re.search(r'LOFT_VERSION\s*=\s*"([^"]+)"', open(vpath, encoding="utf-8").read())
        if m:
            return m.group(1)
    except OSError:
        pass
    return "2026.12.0"


def _effective_version():
    ov = os.environ.get("LOFT_VERSION", "").strip()
    if ov:
        return ov
    release = _release_version()
    bi = os.path.join(ROOT, "BUILD-INFO")
    if os.path.isfile(bi):
        try:
            for ln in open(bi, encoding="utf-8", errors="replace"):
                if "=" in ln:
                    k, v = ln.split("=", 1)
                    if k.strip() == "version" and re.fullmatch(r"\d+\.\d+\.\d+", v.strip()):
                        return v.strip()
        except OSError:
            pass
    def _git(*gargs):
        try:
            p = subprocess.run(["git", "-C", ROOT, *gargs], capture_output=True, text=True,
                               env={**os.environ, "TZ": "UTC"}, timeout=5)
            return p.stdout.strip() if p.returncode == 0 else ""
        except (OSError, subprocess.SubprocessError):
            return ""
    top = _git("rev-parse", "--show-toplevel")
    try:
        if not top or os.path.realpath(top) != os.path.realpath(ROOT):
            return release
    except OSError:
        return release
    tagged = _git("tag", "--points-at", "HEAD")
    if any(t.strip() == f"v{release}" for t in tagged.splitlines()):
        return release
    day = _git("log", "-1", "--format=%cd", "--date=format-local:%Y%m%d")
    if len(day) != 8 or not day.isdigit():
        return release
    base = _git("describe", "--tags", "--abbrev=0", "--match", "v[0-9]*")
    if not base:
        tags = _git("tag", "-l", "v[0-9]*", "--sort=-v:refname").splitlines()
        base = tags[0] if tags else ""
    base = base[1:] if base.startswith("v") else (base or release)
    parts = base.split(".")
    if len(parts) >= 2 and parts[0].isdigit() and parts[1].isdigit():
        return f"{parts[0]}.{parts[1]}.{day}"
    return release


def _native_toolchain():
    cc = os.environ.get("LOFT_CC") or os.environ.get("CC") or ""
    if not cc:
        for cand in ("cc", "clang", "gcc"):
            if shutil.which(cand):
                cc = cand
                break
    if not cc:
        return "none (interpreting)"
    flag = "/?" if os.path.splitext(os.path.basename(cc))[0].lower() == "cl" else "--version"
    try:
        p = subprocess.run([cc, flag], capture_output=True, text=True, errors="replace", timeout=5)
        txt = p.stdout if p.stdout.strip() else p.stderr
        for ln in txt.splitlines():
            if ln.strip():
                return ln.strip()
    except (OSError, subprocess.SubprocessError):
        return f"none ({cc} unavailable)"
    return cc


def _has_prebuilt_port_tools():
    if (os.environ.get("LOFT_LIL_RUNNER") or os.environ.get("LOFT_LIL_STAGES")) and os.environ.get("LOFT_LIL_CGEN"):
        return True
    # A tool of other sources is no tool of this tree: taking its folder for one began an hour of
    # builds inside the first host call.
    loft_host = os.environ.get("LOFT_HOST_BIN") or os.path.join(ROOT, "target", "release", "loft")
    env = scratch.shared_native_env(ROOT, loft_host, dict(os.environ))
    tool_env = {**{k: v for k, v in env.items() if _is_tool_build_env_key(k)}, "LOFT_NO_WARNINGS": "1"}
    for name in ("cgen", *scratch.STAGES):
        src, tenv, opts = scratch.tool_spec(ROOT, name, tool_env)
        if not scratch.is_tool_cached(ROOT, loft_host, src, tenv, **opts):
            return False
    return True


def _parse_toml_pkg_name(toml_path):
    if not os.path.isfile(toml_path):
        return ""
    in_pkg = False
    try:
        for raw in open(toml_path, encoding="utf-8", errors="replace"):
            ln = raw.split("#", 1)[0].strip()
            if ln.startswith("["):
                in_pkg = ln == "[package]"
            elif in_pkg and "=" in ln:
                k, v = ln.split("=", 1)
                if k.strip() == "name":
                    m = re.search(r'"([^"]+)"', v)
                    if m:
                        return m.group(1)
    except OSError:
        pass
    return ""


def _emit_host_c_cli(raw_args):
    args, _ = _strip_global_flags(raw_args)
    out_c = ""
    lib_pkg_dir = ""
    stdlib_override = ""
    cli_libs = []
    cli_project = ""
    mono = False
    targets = []
    j = 0
    while j < len(args):
        tok = args[j]
        if tok == "--emit-host-c" and j + 1 < len(args):
            out_c = args[j + 1]
            j += 2
        elif tok == "--library-dir" and j + 1 < len(args):
            lib_pkg_dir = args[j + 1]
            j += 2
        elif tok == "--default" and j + 1 < len(args):
            stdlib_override = args[j + 1]
            j += 2
        elif tok == "--lib" and j + 1 < len(args):
            cli_libs.append(args[j + 1])
            j += 2
        elif tok == "--project" and j + 1 < len(args):
            cli_project = args[j + 1]
            j += 2
        elif tok == "--mono":
            mono = True
            j += 1
        elif tok.startswith("-"):
            j += 1
        else:
            targets.append(os.path.realpath(tok) if os.path.exists(tok) else tok)
            j += 1

    if not out_c or (not targets and not lib_pkg_dir):
        print("loft: usage: --emit-host-c <out.c> [--library-dir <pkg_dir> | <file.loft>]", file=sys.stderr)
        return 2

    hc_loft = os.path.join(ROOT, "selfhost", "front", "host_cgen.loft")
    hc_libs = [
        "--lib", os.path.join(ROOT, "selfhost", "src"),
        "--lib", os.path.join(ROOT, "selfhost", "crt", "src"),
        "--lib", os.path.join(ROOT, "lib", "loft_ir", "src"),
    ]
    timeout = int(os.environ.get("LOFT_TIMEOUT") or "300")
    fast_loft = os.environ.get("LOFT_HOST_FAST_LOFT", "")
    use_port = not fast_loft or _has_prebuilt_port_tools()

    tmp = scratch.run_dir("loft-lil-emit-host-c-")
    try:
        if use_port:
            _, runner, cgen, std, env = _find_tools()
            # The writer and the stored stdlib: the C of `crt` that `host_cgen` links is made with them.
            run_env = dict(env, PWD=os.getcwd(), LOFT_C_UNITS="0" if mono else "1", LOFT_LIL_CGEN=cgen)
            if stdlib_override and os.path.isdir(stdlib_override):
                std_ov = os.path.join(tmp, "ov_std.store")
                ps = subprocess.run([runner, "--emit-std", std_ov, stdlib_override], env=run_env, timeout=timeout)
                if ps.returncode != 0 or not os.path.isfile(std_ov):
                    return ps.returncode or 1
                std = std_ov
            run_env["LOFT_LIL_STD_STORE"] = std

            import hashlib
            hc_key_src = hashlib.sha256()
            for hf in (
                hc_loft,
                os.path.join(ROOT, "selfhost", "src", "lil_host_c.loft"),
                os.path.join(ROOT, "lib", "loft_ir", "src", "ir_c_names.loft"),
                os.path.join(ROOT, "selfhost", "crt", "src", "crt_os.loft"),
            ):
                with open(hf, "rb") as hfh:
                    hc_key_src.update(hfh.read())
            hc_hex = hc_key_src.hexdigest()[:16]
            hc_cache_dir = os.path.join(scratch.own_cache_base(ROOT), "host-cgen")
            os.makedirs(hc_cache_dir, mode=0o700, exist_ok=True)
            hc_bin = os.path.join(hc_cache_dir, f"host_cgen-{hc_hex}" + (".exe" if os.name == "nt" else ""))
            # Beside a loft that is there, the filter is interpreted: compiling it takes minutes, and
            # the first host call of a program would wait for that.
            if not fast_loft and not (os.path.isfile(hc_bin) and os.access(hc_bin, os.X_OK)):
                hc_build_env = dict(run_env, LOFT_C_UNITS="0")
                hc_st = os.path.join(tmp, "hc.store")
                hc_c = os.path.join(tmp, "hc.c")
                ph1 = subprocess.run([runner, "--emit-image", *hc_libs, hc_st, hc_loft, std], env=hc_build_env, timeout=timeout)
                if ph1.returncode == 0 and os.path.isfile(hc_st):
                    ph2 = subprocess.run([cgen, hc_st, hc_c, lil_check.RUNTIME_DIR], env=hc_build_env, timeout=timeout)
                    if ph2.returncode == 0 and os.path.isfile(hc_c):
                        rc_hc, built_hc, said_hc, _ = scratch.compile_emitted_c(ROOT, hc_c, lil_check.RUNTIME_DIR, hc_build_env, timeout)
                        if rc_hc == 0 and built_hc and os.path.isfile(built_hc):
                            tmp_hc = f"{hc_bin}.{os.getpid()}.tmp"
                            shutil.copy2(built_hc, tmp_hc)
                            os.replace(tmp_hc, hc_bin)
                        else:
                            print(f"loft: host_cgen is interpreted, many times slower: its C did not build\n{said_hc}", file=sys.stderr)

            def run_hc(*hc_args):
                if os.path.isfile(hc_bin) and os.access(hc_bin, os.X_OK):
                    return subprocess.run([hc_bin, *hc_args], env=run_env, capture_output=True, text=True, timeout=timeout)
                return subprocess.run(
                    [fast_loft, "--interpret", *hc_libs, hc_loft, *hc_args]
                    if fast_loft
                    else [runner, "--pure", *hc_libs, std, hc_loft, *hc_args],
                    env=run_env, capture_output=True, text=True, timeout=timeout,
                )

            lflags = [a for lb in cli_libs for a in ("--lib", lb)] + (["--project", cli_project] if cli_project else [])
            if lib_pkg_dir:
                abs_pkg = os.path.abspath(lib_pkg_dir)
                if not os.path.isdir(abs_pkg):
                    print(f"parse error: cannot read library at {lib_pkg_dir}: No such directory", file=sys.stderr)
                    return 1
                src_sub = os.path.join(abs_pkg, "src")
                scan_dir = src_sub if os.path.isdir(src_sub) else abs_pkg
                stems = sorted(
                    nm[:-5] for nm in os.listdir(scan_dir)
                    if nm.endswith(".loft") and not nm.startswith(".") and os.path.isfile(os.path.join(scan_dir, nm))
                )
                if not stems:
                    print(f"parse error: no .loft files in {scan_dir}", file=sys.stderr)
                    return 1
                probe_loft = os.path.join(tmp, "__host_lib_probe__.loft")
                with open(probe_loft, "w", encoding="utf-8") as fh:
                    for st in stems:
                        fh.write(f"use {st};\n")
                    fh.write("fn main() {}\n")
                pkg_libs = ["--lib", scan_dir]
                if scan_dir != abs_pkg:
                    pkg_libs.extend(["--lib", abs_pkg])
                pkg_libs.extend(["--lib", os.path.dirname(abs_pkg)])
                probe_st = os.path.join(tmp, "probe.store")
                pe = subprocess.run([runner, "--emit-image", "--open-world", *pkg_libs, *lflags, probe_st, probe_loft, std], env=run_env, timeout=timeout)
                if pe.returncode != 0 or not os.path.isfile(probe_st):
                    return pe.returncode or 1
                keep_loft = os.path.join(tmp, "__host_lib_keep__.loft")
                pk = run_hc("--library-keep", probe_st, keep_loft, "-", "0", *stems)
                if pk.returncode != 0:
                    sys.stderr.write(pk.stderr)
                    return pk.returncode or 1
                st_path = os.path.join(tmp, "prog.store")
                pe2 = subprocess.run([runner, "--emit-image", "--open-world", *pkg_libs, *lflags, st_path, keep_loft, std], env=run_env, timeout=timeout)
                if pe2.returncode != 0 or not os.path.isfile(st_path):
                    return pe2.returncode or 1
                raw_c = os.path.join(tmp, "raw.c")
                pc = subprocess.run([cgen, st_path, raw_c, lil_check.RUNTIME_DIR], env=run_env, timeout=timeout)
                if pc.returncode != 0 or not os.path.isfile(raw_c):
                    return pc.returncode or 1
                mflags = (["--mono"] if mono else []) + ["--library"]
                ph = run_hc(*mflags, st_path, raw_c, out_c)
                if ph.returncode != 0:
                    sys.stderr.write(ph.stderr)
                return ph.returncode

            cached_unit = ""
            if (
                not lib_pkg_dir
                and len(targets) == 1
                and os.path.isfile(targets[0])
                and not cli_libs
                and not cli_project
                and not stdlib_override
            ):
                try:
                    raw_target = open(targets[0], "rb").read()
                    if not re.search(rb"^\s*(?:pub\s+)?use\s+", raw_target, re.M):
                        uh = hashlib.sha256()
                        uh.update(f"{hc_hex}|{runner}|{cgen}|{std}|{int(mono)}|".encode("utf-8"))
                        uh.update(raw_target)
                        cached_unit = os.path.join(hc_cache_dir, f"unit-{uh.hexdigest()[:20]}.c")
                        if os.path.isfile(cached_unit):
                            shutil.copyfile(cached_unit, out_c)
                            return 0
                except OSError:
                    cached_unit = ""

            st_path = os.path.join(tmp, "prog.store")
            pe = subprocess.run([runner, "--emit-image", "--open-world", *lflags, st_path, targets[0], std], env=run_env, timeout=timeout)
            if pe.returncode != 0 or not os.path.isfile(st_path):
                return pe.returncode or 1
            pl = run_hc("--list-fns", st_path)
            if pl.returncode != 0:
                sys.stderr.write(pl.stderr)
                return pl.returncode or 1
            fn_names = [ln.strip() for ln in pl.stdout.splitlines() if ln.strip()]
            raw_c = os.path.join(tmp, "raw.c")
            if fn_names:
                fn_flags = ["--tests"]
                for fn in fn_names:
                    fn_flags.extend(["--fn", fn])
                pc = subprocess.run([cgen, st_path, raw_c, lil_check.RUNTIME_DIR, *fn_flags], env=run_env, timeout=timeout)
            else:
                empty_loft = os.path.join(tmp, "empty.loft")
                empty_st = os.path.join(tmp, "empty.store")
                with open(empty_loft, "w", encoding="utf-8") as fh:
                    fh.write("fn main() {}\n")
                subprocess.run([runner, "--emit-image", "--open-world", empty_st, empty_loft, std], env=run_env, timeout=timeout)
                pc = subprocess.run([cgen, empty_st, raw_c, lil_check.RUNTIME_DIR], env=run_env, timeout=timeout)
            if pc.returncode != 0 or not os.path.isfile(raw_c):
                return pc.returncode or 1
            mflags = ["--mono"] if mono else []
            ph = run_hc(*mflags, st_path, raw_c, out_c)
            if ph.returncode != 0:
                sys.stderr.write(ph.stderr)
            elif cached_unit and os.path.isfile(out_c):
                try:
                    tmp_cu = f"{cached_unit}.{os.getpid()}.tmp"
                    shutil.copyfile(out_c, tmp_cu)
                    os.replace(tmp_cu, cached_unit)
                except OSError:
                    pass
            return ph.returncode

        # Fallback when `LOFT_HOST_FAST_LOFT` is set and prebuilt stage tools are absent.
        run_env = dict(os.environ, LOFT_C_UNITS="0" if mono else "1")
        std_flags = ["--path", os.path.dirname(stdlib_override)] if stdlib_override else []
        lflags = [a for lb in cli_libs for a in ("--lib", lb)] + (["--project", cli_project] if cli_project else [])

        def run_hc_fast(*hc_args):
            return subprocess.run(
                [fast_loft, "--interpret", *hc_libs, hc_loft, *hc_args],
                env=run_env, capture_output=True, text=True, timeout=timeout,
            )

        if lib_pkg_dir:
            abs_pkg = os.path.abspath(lib_pkg_dir)
            src_sub = os.path.join(abs_pkg, "src")
            scan_dir = src_sub if os.path.isdir(src_sub) else abs_pkg
            stems = sorted(nm[:-5] for nm in os.listdir(scan_dir) if nm.endswith(".loft") and not nm.startswith("."))
            probe_loft = os.path.join(tmp, "__host_lib_probe__.loft")
            with open(probe_loft, "w", encoding="utf-8") as fh:
                for st in stems:
                    fh.write(f"use {st};\n")
                fh.write("fn main() {}\n")
            pkg_libs = ["--lib", scan_dir] + (["--lib", abs_pkg] if scan_dir != abs_pkg else []) + ["--lib", os.path.dirname(abs_pkg)]
            probe_st = os.path.join(tmp, "probe.store")
            pe = subprocess.run([fast_loft, *std_flags, "--emit-image", probe_st, *pkg_libs, *lflags, probe_loft], env=run_env, timeout=timeout)
            if pe.returncode != 0:
                return pe.returncode or 1
            keep_loft = os.path.join(tmp, "__host_lib_keep__.loft")
            if run_hc_fast("--library-keep", probe_st, keep_loft, "-", "0", *stems).returncode != 0:
                return 1
            st_path = os.path.join(tmp, "prog.store")
            raw_c = os.path.join(tmp, "raw.c")
            if subprocess.run([fast_loft, *std_flags, "--emit-image", st_path, *pkg_libs, *lflags, keep_loft], env=run_env, timeout=timeout).returncode != 0:
                return 1
            if subprocess.run([fast_loft, *std_flags, "--native-emit", raw_c, *pkg_libs, *lflags, keep_loft], env=run_env, timeout=timeout).returncode != 0:
                return 1
            mflags = (["--mono"] if mono else []) + ["--library"]
            return run_hc_fast(*mflags, st_path, raw_c, out_c).returncode

        probe_st = os.path.join(tmp, "probe.store")
        pe = subprocess.run([fast_loft, *std_flags, "--emit-image", probe_st, *lflags, targets[0]], env=run_env, timeout=timeout)
        if pe.returncode != 0:
            return pe.returncode or 1
        wrapped = os.path.join(tmp, "wrapped.loft")
        if run_hc_fast("--source-keep", probe_st, targets[0], wrapped).returncode != 0:
            return 1
        raw_c = os.path.join(tmp, "raw.c")
        if subprocess.run([fast_loft, *std_flags, "--native-emit", raw_c, *lflags, wrapped], env=run_env, timeout=timeout).returncode != 0:
            return 1
        mflags = ["--mono"] if mono else []
        return run_hc_fast(*mflags, probe_st, raw_c, out_c).returncode
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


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
        print(f"loft {_effective_version()}")
        print(f"native: {_native_toolchain()}")
        return 0
    if raw_args and raw_args[0] in ("--help", "-h"):
        print(__doc__.strip())
        return 0

    if "--emit-host-c" in raw_args:
        return _emit_host_c_cli(raw_args)

    # Standard error is the program's: a harness that reads it must not find the tools' lines.
    scratch.QUIET = not sys.stderr.isatty()
    if raw_args and raw_args[0] == "--lib-worker":
        std_idx = raw_args.index("--default") if "--default" in raw_args else -1
        stdlib_arg = raw_args[std_idx + 1] if 0 <= std_idx < len(raw_args) - 1 else ""
        w_arg = raw_args[1] if len(raw_args) > 1 else ""
        p_arg = raw_args[2] if len(raw_args) > 2 else ""
        if not w_arg or not p_arg or not stdlib_arg or w_arg == "--default" or p_arg == "--default":
            print("loft: --lib-worker is internal; usage: --lib-worker <wire> <pkg_dir> --default <stdlib_dir>", file=sys.stderr)
            return 2
        _, runner, _, std, env = _find_tools()
        env = dict(env, PWD=os.getcwd())
        env.setdefault("LOFT_WORKER_EXE", os.path.abspath(__file__))
        return subprocess.run([runner, "--lib-worker", std, w_arg, p_arg], env=env).returncode
    if raw_args and raw_args[0] == "--lib-server":
        a_arg = raw_args[1] if len(raw_args) > 1 else ""
        p_arg = raw_args[2] if len(raw_args) > 2 else ""
        if not a_arg or not p_arg or a_arg == "--default" or p_arg == "--default":
            print(
                "loft: usage: --lib-server <host:port> <pkg_dir> [--default <stdlib_dir>]\n\n"
                "Serves ONE library's `pub fn` surface to consumers that declare\n"
                "`placement = \"remote\"`.  Point them at it with\n"
                "LOFT_REMOTE_<NAME>=<host:port>.\n\n"
                "The address is yours to choose and there is no default.  This is\n"
                "not an authenticated or encrypted channel and it is not a sandbox:\n"
                "it runs the library's functions for whoever connects, so bind it\n"
                "where only what should reach it can — 127.0.0.1 for a local test,\n"
                "a private network or a tunnel otherwise.",
                file=sys.stderr,
            )
            return 2
        _, runner, _, std, env = _find_tools()
        env = dict(env, PWD=os.getcwd())
        env.setdefault("LOFT_WORKER_EXE", os.path.abspath(__file__))
        return subprocess.run([runner, "--lib-server", std, a_arg, p_arg], env=env).returncode
    args, _ = _strip_global_flags(raw_args)
    # Check CLI path arguments before building tools (`@PLN254` R18): stop at target program's user args.
    pre_paths = []
    idx_p = 0
    saw_prog = False
    while idx_p < len(args):
        tp = args[idx_p]
        if tp in ("--lib", "--project", "--out", "--emit-c", "--emit-host-c", "--library-dir", "--default", "--emit-c-bodies", "--emit-image", "--emit-run-image", "--slots-out", "--bytecode-out", "--types-out", "--log-conf") and idx_p + 1 < len(args):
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
    env.setdefault("LOFT_WORKER_EXE", os.path.abspath(__file__))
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
        specs = _collect_specs(targets)
        if not native_mode:
            return _run_interpret_tests(runner, std, env, specs, cli_libs, cli_project, no_warn, deny_warn, timeout)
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
    require_native = env.get("LOFT_REQUIRE_NATIVE", "").lower() in ("1", "true")
    if not native_prog:
        p = subprocess.run([runner, "--pure", *lflags, std, prog, *prog_args], env=env, timeout=timeout)
        return p.returncode
    if env.get("LOFT_FORCE_NATIVE_BUILD_FAIL") is not None:
        if require_native:
            print("loft: LOFT_REQUIRE_NATIVE is set, but native execution was unavailable (LOFT_FORCE_NATIVE_BUILD_FAIL); refusing to fall back to the interpreter.  Fix what that names, or unset LOFT_REQUIRE_NATIVE to allow interpreter fallback.", file=sys.stderr)
            return 2
        print("loft: native compilation failed (LOFT_FORCE_NATIVE_BUILD_FAIL)", file=sys.stderr)
        return 1
    run_env = dict(env)
    if ship_build:
        run_env["LOFT_SHIP"] = "1"
        lflags.append("--ship")
    elif not lean:
        lflags.append("--open-world")
        run_env["LOFT_INLINE_OPEN_LAMBDAS"] = "1"
    if env.get("LOFT_REQUIRE_PLACEMENT") in ("1", "true"):
        lflags.append("--require-placement-native")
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
            if require_native:
                print(f"loft: LOFT_REQUIRE_NATIVE is set, but native execution was unavailable ({(err_cc or 'no C compiler').strip()}); refusing to fall back to the interpreter.  Fix what that names, or unset LOFT_REQUIRE_NATIVE to allow interpreter fallback.", file=sys.stderr)
                return 2
            sys.stderr.write(err_cc)
            return rc_cc or 1
        abs_prog = os.path.abspath(prog)
        src_prog = open(abs_prog, encoding="utf-8", errors="replace").read() if os.path.isfile(abs_prog) else ""
        has_cwd = lil_check.CWD_DIRECTIVE_RE.search(src_prog) is not None
        exec_cwd = os.getcwd() if has_cwd else (os.path.dirname(abs_prog) or ".")
        exec_env = {**env, "LOFT_SOURCE_DIR": os.path.dirname(abs_prog)}
        p_x = subprocess.run([bin_path, *prog_args], env=exec_env, cwd=exec_cwd, timeout=timeout)
        return p_x.returncode
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
