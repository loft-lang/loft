#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The loft-in-loft gate: all defined test programs held through both self-hosted halves.

Every defined `.loft` test program across the pinned language suite (`loft-suite/rules`),
`tests/scripts`, `tests/docs`, `tests/reference`, `tests/comparisons`, and `lib/*/tests` not listed in
`loft_in_loft.fails.tsv` beside this file must pass both halves of the loft-written toolchain
(@PLN91, doc/claude/plans/91-self-host/test-runner.md Sub-arcs C–E):

  interpreter  the whole loft path — script desugar, elaborator (`--lib`, `loft.toml`), structured
               diagnostics (`@EXPECT_ERROR`, `@EXPECT_WARNING`, `--deny-warnings`, function peeling,
               `[sandbox]` admission), scope pass, IR passes, bytecode writer and multi-function test
               runner (`run_front --tests` / `--pure`) — agrees with `loft --tests` / `--interpret`
               under `LOFT_LEAK_CHECK=1`, `@ARMED`, `@STORE_LIMIT`, `@EXPECT_FAIL`, `@IGNORE`, `@ARGS`;
  compiler     the loft front end writes the closed `ir::Bundle` (`run_front --emit-image`) and the
               C generator in loft (`selfhost/front/cgen.loft`) emits the C program or `--tests`
               unit, which compiles and passes every native-eligible test function.

`loft_in_loft.fails.tsv` is a shrink-only ratchet (`tests/doc_hygiene.rs`) recording only pre-existing
holdouts (`<program>\\t<interpreter>\\t<compiler>`):

  lil_check.py [--jobs N] [--shard K/N]         check the defined corpus (or shard K of N): exit 1
                                                on any unlisted failure or wrong-answer regression;
                                                a listed holdout that now passes prints FIXED
  lil_check.py --only-failing [--write]         re-check only the listed holdouts; --write prunes
                                                newly passing ones and refreshes changed reasons
  lil_check.py [FILE…] [--candidates FILE…] [--write] [--jobs N]
                                                check specific `.loft` test files (including newly
                                                added files outside the baseline); --write updates
                                                corpus entries in loft_in_loft.fails.tsv
  lil_check.py --write [--jobs N]               sweep the defined corpus and re-pin
                                                loft_in_loft.fails.tsv to what still fails
  lil_check.py --build-tool {runner,cgen,cli} [--out DIR]
                                                build one self-host tool (or full CLI dir) into DIR and exit

Tools are cached by content digest under `target/selfhost-tools/` (`LOFT_NO_TOOL_CACHE=1`
rebuilds); `LOFT_LIL_RUNNER=<exe>` and `LOFT_LIL_CGEN=<exe>` override with explicit binaries.
"""
import argparse, concurrent.futures as cf, glob, os, re, shutil, signal, subprocess, sys, tempfile
import scratch  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(ROOT, "selfhost", "cover"))
sys.path.insert(0, os.path.join(ROOT, "selfhost", "front"))
import baseline  # noqa: E402
import census  # noqa: E402
import cgen_survey  # noqa: E402
import elab_gate  # noqa: E402
import run_image_survey  # noqa: E402
import verdict_cache  # noqa: E402

FAILS = os.path.join(HERE, "loft_in_loft.fails.tsv")
RUNTIME_DIR = os.path.join(ROOT, "src", "c")
DIAGNOSTIC_ANN = re.compile(r"^\s*//\s*(?:@EXPECT_ERROR:|@EXPECT_WARNING:|#warn\s)", re.M)
SCRIPT_ANN = re.compile(r"^\s*//\s*@SCRIPT\b", re.M)
IGNORE_HEADER_RE = re.compile(r"^\s*//\s*@IGNORE\b")
EXPECT_FAIL_RE = re.compile(r"^\s*//\s*@EXPECT_FAIL:\s*(.+)$")
FN_HEAD_RE = re.compile(r"^\s*(?:pub\s+)?fn\s+([A-Za-z0-9_]+)")
TYPE_HEAD_RE = re.compile(r"^\s*(?:pub\s+)?(?:value\s+)?(?:struct|enum)\s+")
STORE_LIMIT_RE = re.compile(r"^\s*//\s*@STORE_LIMIT:\s*(\d+)", re.M)
COMPILE_LIMITS = (
    (re.compile(r"^\s*//\s*@LIMIT:\s*(\d+)", re.M), "LOFT_LIMIT"),
    (re.compile(r"^\s*//\s*@FRAME_LIMIT:\s*(\d+)", re.M), "LOFT_FRAME_LIMIT"),
)
ARMED_LINE_RE = re.compile(r"^\s*//\s*@ARMED:(.*)$", re.M)
ARMED_SWITCH_RE = re.compile(r"\b(LOFT_[A-Z0-9_]+)=([^\s`.,;)]+)")
DOUBLE_FREE_RE = re.compile(r"\[double-free\] ([1-9][0-9]*) re-free|\[double-free\] store #[0-9]+ freed again")
CWD_DIRECTIVE_RE = re.compile(r"^\s*#cwd\b", re.M)
STORE_REPORT_RE = re.compile(r"^\s*store #\d+:.*\n?", re.M)
OK_SUMMARY_RE = re.compile(r"^\s*ok\s+\S+\s+\((\d+)\s+fns?(?:,\s*\d+\s+ignored)?(?::\s*([^)]*))?\)\s*$")


def build_runner(loft, out, env):
    return scratch.unified_front_tool(ROOT, loft, "run_front", env, timeout=3600, out=out)


def build_cgen(loft, out, env):
    ship = os.environ.get("LOFT_CGEN_TOOL_BUILD") == "ship" or bool(os.environ.get("CI"))
    return scratch.cached_tool(
        ROOT, loft, os.path.join(ROOT, "selfhost", "front", "cgen.loft"), env,
        ship=ship, split_ship=ship,
        libs=scratch.selfhost_lib_dirs(ROOT),
        timeout=3600, out=out)


def build_cli(loft, out, env):
    os.makedirs(out, exist_ok=True)
    pre_runner = os.environ.get("LOFT_LIL_RUNNER")
    pre_cgen = os.environ.get("LOFT_LIL_CGEN")
    with cf.ThreadPoolExecutor(max_workers=2) as ex:
        fr = None if pre_runner else ex.submit(build_runner, loft, None, env)
        fc = None if pre_cgen else ex.submit(build_cgen, loft, None, env)
        runner = pre_runner or fr.result()
        cgen = pre_cgen or fc.result()
    std = os.path.join(out, "std.store")
    if not verdict_cache.ensure_std_store(ROOT, loft, {**env, "LOFT_NO_TEXT_BORROW": "1"}, std):
        sys.exit("the empty program wrote no image")
    cli_exe = os.path.join(out, "loft.cmd" if os.name == "nt" else "loft")
    lil_loft = os.path.join(HERE, "lil_loft.py")
    if os.name == "nt":
        body = (
            f'@set "LOFT_LIL_RUNNER={runner}"\r\n'
            f'@set "LOFT_LIL_CGEN={cgen}"\r\n'
            f'@set "LOFT_LIL_STD_STORE={std}"\r\n'
            f'@"{sys.executable}" "{lil_loft}" %*\r\n'
        )
    else:
        body = (
            "#!/bin/sh\n"
            f'export LOFT_LIL_RUNNER="{runner}"\n'
            f'export LOFT_LIL_CGEN="{cgen}"\n'
            f'export LOFT_LIL_STD_STORE="{std}"\n'
            f'exec "{sys.executable}" "{lil_loft}" "$@"\n'
        )
    with open(cli_exe, "w", encoding="utf-8") as fh:
        fh.write(body)
    if os.name != "nt":
        os.chmod(cli_exe, 0o755)
    return cli_exe


def path_of(name, suite):
    """The file a corpus name names: `loft-suite/…` under the suite checkout, the rest under the tree."""
    if name.startswith("loft-suite/"):
        return os.path.join(suite, name[len("loft-suite/"):])
    return os.path.join(ROOT, name)


def is_diagnostic_file(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            return DIAGNOSTIC_ANN.search(fh.read()) is not None
    except OSError:
        return False


def defined_corpus(suite):
    """Sorted machine-free names of every defined `.loft` test across all 6 corpora."""
    files = []
    if suite and os.path.isdir(os.path.join(suite, "rules")):
        for dp, _, fns in os.walk(os.path.join(suite, "rules")):
            for fn in fns:
                if fn.endswith(".loft"):
                    files.append(os.path.join(dp, fn))
    for rel_dir in (("tests", "scripts"), ("tests", "docs"), ("tests", "reference"), ("tests", "comparisons")):
        top = os.path.join(ROOT, *rel_dir)
        if os.path.isdir(top):
            for fn in os.listdir(top):
                if fn.endswith(".loft"):
                    files.append(os.path.join(top, fn))
    lib_top = os.path.join(ROOT, "lib")
    if os.path.isdir(lib_top):
        for pkg in os.listdir(lib_top):
            tdir = os.path.join(lib_top, pkg, "tests")
            if os.path.isdir(tdir):
                for dp, _, fns in os.walk(tdir):
                    for fn in fns:
                        if fn.endswith(".loft"):
                            files.append(os.path.join(dp, fn))
    return sorted({
        baseline.name_of(os.path.abspath(f), ROOT, suite)
        for f in files
        if os.path.isfile(f)
    })


def plain_corpus(suite):
    """Alias kept for callers importing `lil_check.plain_corpus`."""
    return defined_corpus(suite)


def read_fails():
    """Return `{program: (interpreter_verdict, compiler_verdict)}` from `loft_in_loft.fails.tsv`."""
    out = {}
    if not os.path.exists(FAILS):
        return out
    with open(FAILS, encoding="utf-8") as fh:
        for raw in fh:
            line = raw.rstrip("\r\n")
            if not line.strip() or line.startswith("#"):
                continue
            parts = line.split("\t")
            prog = parts[0].strip()
            fr = parts[1].strip() if len(parts) > 1 else "unknown"
            co = parts[2].strip() if len(parts) > 2 else "unknown"
            out[prog] = (fr, co)
    return out


def _clean_cell(s):
    text = " ".join((s or "").replace("\t", " ").splitlines()).strip()
    return re.sub(r"/(?:home|tmp|var|private|Users)/[^\s:]+/([^/\s:]+)", r"\1", text)


FAILS_HEADER = (
    "# Defined test programs that do not yet pass both halves of loft-in-loft:\n"
    "#   <program> <TAB> <interpreter> <TAB> <compiler>\n"
    "# Every defined test not listed here must pass both halves (`agree` and `pass`).\n"
    "# Shrink-only ratchet checked by `selfhost/bench/lil_check.py` and `tests/doc_hygiene.rs`.\n"
)
FAILS_HEADER_LINES = set(FAILS_HEADER.strip().splitlines())


def read_fail_notes():
    """Return `{program: [comment_line, ...]}` for per-row `#` attribution comments in `FAILS`."""
    notes, pending = {}, []
    if not os.path.exists(FAILS):
        return notes
    with open(FAILS, encoding="utf-8") as fh:
        for raw in fh:
            line = raw.rstrip("\r\n")
            if not line.strip():
                continue
            if line.startswith("#"):
                if line not in FAILS_HEADER_LINES:
                    pending.append(line)
                continue
            prog = line.split("\t", 1)[0].strip()
            if pending:
                notes[prog] = pending
                pending = []
    return notes


def write_fails(rows):
    """Write `rows` (`{program: (interpreter_verdict, compiler_verdict)}`) sorted by program."""
    notes = read_fail_notes()
    with open(FAILS, "w", encoding="utf-8", newline="\n") as fh:
        fh.write(FAILS_HEADER)
        for n in sorted(rows):
            for c in notes.get(n, ()):
                fh.write(f"{c}\n")
            fr, co = rows[n]
            fh.write(f"{n}\t{_clean_cell(fr)}\t{_clean_cell(co)}\n")


def _fmt_comp(cv, cwhat):
    return "pass" if cv == "pass" and cwhat.startswith("=") else (
        "pass, unit differs" if cv == "pass" else f"{cv} {cwhat.splitlines()[0] if cwhat else ''}".strip())


def _is_wrong_answer(fr, co):
    return fr.startswith("differ") or co.startswith("fail")


def _proc(cmd, env, timeout, cwd=None):
    with subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        errors="replace",
        env=env,
        cwd=cwd,
        start_new_session=(os.name != "nt"),
    ) as p:
        try:
            out, err = p.communicate(timeout=timeout)
            return p.returncode, out, err
        except subprocess.TimeoutExpired:
            if os.name != "nt":
                try:
                    os.killpg(p.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            else:
                p.kill()
            p.communicate()
            return -9, "", "timeout"


def _parse_test_meta(src):
    """Extract `(ignore_file, ignore_fns, fail_file, fail_fns, user_args, src_fns)` matching `lil_test_ann`."""
    in_header = True
    ignore_file = False
    ignore_fns = set()
    fail_file = []
    fail_fns = set()
    src_fns = []
    p_ignore = False
    p_fail = []
    user_args = []
    for raw in src.splitlines():
        tr = raw.strip()
        m_fn = FN_HEAD_RE.match(tr)
        if m_fn:
            in_header = False
            nm = m_fn.group(1)
            if not raw[:len(raw) - len(raw.lstrip())]:
                src_fns.append(nm)
            if p_ignore:
                ignore_fns.add(nm)
            if p_fail:
                fail_fns.add(nm)
            p_ignore, p_fail = False, []
            continue
        if TYPE_HEAD_RE.match(tr):
            in_header = False
            if p_fail:
                fail_file.extend(p_fail)
            p_ignore, p_fail = False, []
            continue
        if not tr.startswith("//"):
            if tr:
                if p_fail:
                    fail_file.extend(p_fail)
                p_ignore, p_fail = False, []
            continue
        c = tr[2:].strip()
        if c.startswith("@IGNORE"):
            if in_header:
                ignore_file = True
            else:
                p_ignore = True
        elif c.startswith("@EXPECT_FAIL:"):
            sub = c[len("@EXPECT_FAIL:"):].strip()
            if sub:
                if in_header:
                    fail_file.append(sub)
                else:
                    p_fail.append(sub)
        elif c.startswith("@ARGS:"):
            toks = c[len("@ARGS:"):].split()
            i = 0
            while i < len(toks):
                t = toks[i]
                i += 1
                if t in ("--lib", "--project", "--log-conf", "--width"):
                    i += 1
                elif t == "--production":
                    pass
                elif t.startswith("-"):
                    if i < len(toks) and not toks[i].startswith("-"):
                        i += 1
                else:
                    user_args.append(t)
                    user_args.extend(toks[i:])
                    break
    if p_fail:
        fail_file.extend(p_fail)
    if p_ignore:
        ignore_file = True
    test_fns = [fn for fn in src_fns if fn.startswith("test_")] or (["main"] if "main" in src_fns else [])
    return ignore_file, ignore_fns, bool(fail_file), fail_fns, user_args, test_fns


def _cell_env_for(src, base_env):
    cenv = {**base_env, "LOFT_LEAK_CHECK": "1", "LOFT_NATIVE_LEAK_CHECK": "1",
            "LOFT_NO_TEXT_BORROW": "1", "LOFT_SCOPE_PORT": "1"}
    if DIAGNOSTIC_ANN.search(src) is not None:
        cenv.pop("LOFT_NO_WARNINGS", None)
    m = STORE_LIMIT_RE.search(src)
    if m:
        cenv["LOFT_STORE_LIMIT"] = m.group(1)
    for pat, var in COMPILE_LIMITS:
        lm = pat.search(src)
        if lm:
            cenv[var] = lm.group(1)
    for line in ARMED_LINE_RE.findall(src):
        cenv.update(ARMED_SWITCH_RE.findall(line))
    return cenv


def _classify_runner_stop(rc2, out2, err2):
    if rc2 == 0:
        return ""
    text = (err2.strip() or out2.strip())
    first = _clean_cell((text.splitlines() or [""])[-1])
    m_ref = re.search(r"^\s*refused:\s*([^\n]+)", text, re.M)
    if rc2 == 4 or m_ref:
        return f"refused {_clean_cell(m_ref.group(1) if m_ref else first)[:100]}".strip()
    m_uns = re.search(r"^\s*unscoped:\s*([^\n]+)", text, re.M)
    if rc2 == 5 or m_uns:
        reason = _clean_cell((m_uns.group(1) if m_uns else first).split(": ", 1)[-1])[:100]
        return f"unscoped {reason}".strip()
    m_unp = re.search(r"^\s*unpassed:\s*([^\n]+)", text, re.M)
    if rc2 == 6 or m_unp:
        reason = _clean_cell((m_unp.group(1) if m_unp else first).split(": ", 1)[-1])[:100]
        return f"unpassed {reason}".strip()
    if "not carried by the bytecode writer in loft" in text:
        return "unwritten"
    m = re.search(r"^\s*(?:stopped:\s*)?not carried:\s*([^\n]+)", text, re.M)
    if m:
        return f"stopped {_clean_cell(m.group(1))[:100]}".strip()
    if rc2 == -9:
        return "fault timeout"
    return ""


def _fmt_runner_fault(out_g, err_g, rc_g):
    for raw in (out_g + "\n" + err_g).splitlines():
        tr = raw.strip()
        if tr.startswith("FAIL ") and "::" in tr:
            cleaned = _clean_cell(re.sub(r"^FAIL\s+\S+::", "FAIL ", tr))
            return f"fault {cleaned[:90]}".strip()
    return f"fault exit {rc_g}"


def _is_legacy_plain(f, suite):
    in_legacy_home = (
        f.startswith(os.path.join(ROOT, "tests", "scripts") + os.sep)
        or (suite and f.startswith(os.path.abspath(suite) + os.sep))
    )
    return in_legacy_home and census.plain(f)


def _exec_env_sig(cenv, check_df):
    """Execution-relevant switches for emitted-C verdict caching."""
    keys = (
        "LOFT_STORE_LIMIT", "LOFT_LIMIT", "LOFT_FRAME_LIMIT", "LOFT_MEMORY_LIMIT",
        "LOFT_POISON", "LOFT_STRICT_STORES", "LOFT_DOUBLE_FREE",
        "LOFT_LEAK_CHECK", "LOFT_NATIVE_LEAK_CHECK",
    )
    return (bool(check_df), tuple((k, cenv.get(k, "")) for k in keys if cenv.get(k)))


def _compile_and_run_emitted_c(f, libs, loft, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout, *,
                               mode, user_args, native_fns, out_w, check_df, cacheable):
    """Compile `got_c` via the shared emitted-C hash cache (`LOFT_NATIVE_CACHE_DIR`) and execute
    (or reuse the cached verdict when the emitted-C hash and execution signature match)."""
    with open(got_c, "rb") as fh:
        c_bytes = fh.read()
    cc_prog = cenv.get("LOFT_CC") or cenv.get("CC") or "cc"
    c_key = scratch.emitted_c_key(c_bytes, RUNTIME_DIR, cc_prog)
    exe_suffix = ".exe" if os.name == "nt" else ""
    rel_name = f"native-c-{c_key}{exe_suffix}"
    cache_dir = scratch.shared_native_cache_dir(ROOT, cenv)
    sig = [mode, list(user_args), list(native_fns), list(_exec_env_sig(cenv, check_df)),
           STORE_REPORT_RE.sub("", out_w) if mode == "script" else ""]
    if cacheable and verdict_cache.enabled():
        cached_v = verdict_cache.get_lil_c_exec(ROOT, loft, cenv, f, libs, c_key, sig)
        if cached_v is not None:
            if os.path.isfile(os.path.join(cache_dir, rel_name)):
                scratch.note_native_cache_use(cache_dir, rel_name)
            return cached_v

    rc_cc, exe, err_cc, _ = scratch.compile_emitted_c(
        ROOT, got_c, RUNTIME_DIR, cenv, timeout, cc=cc_prog, cwd=run_cwd,
    )
    no_cache = bool(cenv.get("LOFT_NO_CACHE") or cenv.get("LOFT_NATIVE_NO_CACHE"))
    try:
        if rc_cc != 0 or not exe:
            err_ln = _clean_cell(next((l for l in err_cc.splitlines() if "error:" in l), "cc error"))[:110]
            return f"nobuild {err_ln}"
        if mode == "script":
            rc_x, out_x, err_x = _proc([exe, *user_args], exec_env, timeout, cwd=exec_cwd)
            if check_df and DOUBLE_FREE_RE.search(out_x + err_x):
                comp = "fault double-free"
            elif rc_x == 0:
                if STORE_REPORT_RE.sub("", out_x) == STORE_REPORT_RE.sub("", out_w):
                    comp = "pass"
                else:
                    comp = "fail stdout mismatch"
            else:
                tail = _clean_cell((err_x.strip().splitlines() or [""])[-1])[:80]
                comp = f"fault exit {rc_x} {tail}".strip()
        elif mode == "main_args":
            rc_x, out_x, err_x = _proc([exe, *user_args], exec_env, timeout, cwd=exec_cwd)
            if check_df and DOUBLE_FREE_RE.search(out_x + err_x):
                comp = "fault double-free"
            elif rc_x == 0:
                comp = "pass"
            else:
                tail = _clean_cell((err_x.strip().splitlines() or [""])[-1])[:80]
                comp = f"fault exit {rc_x} {tail}".strip()
        else:
            failed_fn = ""
            for fn in native_fns:
                rc_x, out_x, err_x = _proc([exe, fn], exec_env, timeout, cwd=exec_cwd)
                if rc_x != 0 or (check_df and DOUBLE_FREE_RE.search(out_x + err_x)):
                    tail = _clean_cell((err_x.strip().splitlines() or out_x.strip().splitlines() or [f"exit {rc_x}"])[-1])[:80]
                    failed_fn = f"{fn}: {tail}"
                    break
            comp = f"fault {failed_fn}" if failed_fn else "pass"
        if cacheable and verdict_cache.enabled() and comp == "pass":
            verdict_cache.set_lil_c_exec(ROOT, loft, cenv, f, libs, c_key, sig, comp)
        return comp
    finally:
        if no_cache and exe and os.path.isfile(exe):
            try:
                os.unlink(exe)
            except OSError:
                pass


def _check_defined_non_plain(f, loft, runner, cgen, std, tmp, env, timeout, suite, *,
                             cacheable=True, skip_cgen_on_hold=False):
    with open(f, encoding="utf-8", errors="replace") as fh:
        src = fh.read()
    libs = tuple(elab_gate.lib_dirs(src, f))
    if cacheable and verdict_cache.enabled():
        cfr, cco = verdict_cache.get_lil_defined_verdict(ROOT, loft, env, f, libs)
        if cfr is not None and (cco is not None or (skip_cgen_on_hold and cfr != "agree")):
            return cfr, (cco if cco is not None else "skipped (front held)")
    ignore_file, ignore_fns, fail_file, fail_fns, user_args, src_test_fns = _parse_test_meta(src)
    if ignore_file:
        if cacheable and verdict_cache.enabled():
            verdict_cache.set_lil_defined_verdict(ROOT, loft, env, f, libs, "agree", "pass")
        return "agree", "pass"

    is_diag = DIAGNOSTIC_ANN.search(src) is not None
    cell_timeout = min(timeout, 30) if is_diag else timeout
    is_script = SCRIPT_ANN.search(src) is not None
    has_cwd = CWD_DIRECTIVE_RE.search(src) is not None
    suite_abs = os.path.abspath(suite) if suite else ""
    run_cwd = suite_abs if (suite_abs and f.startswith(suite_abs + os.sep)) else ROOT
    job_tmp = tempfile.mkdtemp(prefix="def-", dir=tmp)
    try:
        cenv = {**_cell_env_for(src, env), "TMPDIR": job_tmp}
        check_df = bool(cenv.get("LOFT_DOUBLE_FREE"))

        # ── Half 1: Self-hosted front end + bytecode runner ──
        discovered_fns = None
        if is_script:
            rc_w, out_w, err_w = _proc([loft, "--interpret", f], cenv, cell_timeout, cwd=run_cwd)
            rc_g, out_g, err_g = _proc([runner, "--tests", std, f], cenv, cell_timeout, cwd=run_cwd)
            stop = _classify_runner_stop(rc_g, out_g, err_g)
            if stop:
                front = stop
            elif check_df and DOUBLE_FREE_RE.search(out_g + err_g):
                front = "fault double-free"
            elif rc_w == 0 and rc_g == 0:
                g_lines = out_g.splitlines()
                kept_lines = []
                for gl in g_lines:
                    m_ok = OK_SUMMARY_RE.match(gl)
                    if m_ok:
                        discovered_fns = [x.strip() for x in (m_ok.group(2) or "").split(",") if x.strip()]
                        continue
                    if re.match(r"^\s*ok\s+\S+\s+\(expected (?:error|warning)", gl):
                        continue
                    kept_lines.append(gl)
                body_g = "\n".join(kept_lines) + ("\n" if kept_lines else "")
                if STORE_REPORT_RE.sub("", body_g) == STORE_REPORT_RE.sub("", out_w):
                    front = "agree"
                else:
                    front = "differ stdout mismatch"
            elif rc_w != 0:
                front = f"differ silent-pass (oracle exit {rc_w})" if rc_g == 0 else f"oracle-fail exit {rc_w}"
            else:
                front = _fmt_runner_fault(out_g, err_g, rc_g)
        else:
            rc_w, out_w, err_w = _proc([loft, "--tests", f], cenv, cell_timeout, cwd=run_cwd)
            rc_g, out_g, err_g = _proc([runner, "--tests", std, f], cenv, cell_timeout, cwd=run_cwd)
            stop = _classify_runner_stop(rc_g, out_g, err_g)
            if stop:
                front = stop
            elif check_df and DOUBLE_FREE_RE.search(out_g + err_g):
                front = "fault double-free"
            elif rc_w == 0 and rc_g == 0:
                for gl in reversed(out_g.splitlines()):
                    m_ok = OK_SUMMARY_RE.match(gl)
                    if m_ok:
                        discovered_fns = [x.strip() for x in (m_ok.group(2) or "").split(",") if x.strip()]
                        break
                front = "agree"
            elif rc_w != 0:
                front = f"differ silent-pass (oracle exit {rc_w})" if rc_g == 0 else f"oracle-fail exit {rc_w}"
            else:
                front = _fmt_runner_fault(out_g, err_g, rc_g)

        if skip_cgen_on_hold and front != "agree":
            if cacheable and verdict_cache.enabled():
                verdict_cache.set_lil_defined_verdict(ROOT, loft, env, f, libs, front, None)
            return front, "skipped (front held)"

        # ── Half 2: Pure Loft front end (`--emit-image`) -> Loft `cgen` -> `cc` -> execute ──
        if is_diag and front == "fault timeout":
            comp = "refused (fault timeout)"
            if cacheable and verdict_cache.enabled():
                verdict_cache.set_lil_defined_verdict(ROOT, loft, env, f, libs, front, comp)
            return front, comp
        st_path = os.path.join(job_tmp, "prog.store")
        got_c = os.path.join(job_tmp, "prog.c")
        rc_e, out_e, err_e = _proc([runner, "--emit-image", st_path, f, std], cenv, cell_timeout, cwd=run_cwd)
        if rc_e == 0 and not os.path.exists(st_path):
            comp = "pass"
            if cacheable and verdict_cache.enabled():
                verdict_cache.set_lil_defined_verdict(ROOT, loft, env, f, libs, front, comp)
            return front, comp
        if rc_e != 0 or not os.path.exists(st_path):
            stop_e = _classify_runner_stop(rc_e, out_e, err_e) or f"exit {rc_e}"
            comp = f"refused ({stop_e})"
            if cacheable and verdict_cache.enabled():
                verdict_cache.set_lil_defined_verdict(ROOT, loft, env, f, libs, front, comp)
            return front, comp

        peeled_fns = set(re.findall(r"^\s*ok\s+\S+::([A-Za-z0-9_]+)\s+\(expected error", out_e, re.M))
        exec_cwd = run_cwd if has_cwd else os.path.dirname(f)
        exec_env = {**cenv, "LOFT_SOURCE_DIR": os.path.dirname(f)}

        if is_script:
            if discovered_fns is not None and len(discovered_fns) == 0:
                comp = "pass"
            else:
                rc_c, _, err_c = _proc([cgen, st_path, got_c, RUNTIME_DIR], cenv, timeout, cwd=run_cwd)
                if rc_c != 0 or not os.path.exists(got_c):
                    cwhat = _clean_cell(re.sub(r"^.*cgen: not carried: (\w+: )?", "", (err_c.strip().splitlines() or ["no unit"])[-1]))[:100]
                    comp = f"refused {cwhat}".strip()
                else:
                    comp = _compile_and_run_emitted_c(
                        f, libs, loft, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout,
                        mode="script", user_args=user_args, native_fns=(), out_w=out_w,
                        check_df=check_df, cacheable=cacheable,
                    )
        else:
            # Native test mode skips @IGNORE, @EXPECT_FAIL, and peeled compile-time functions (`src/test_runner.rs:1869-1895`).
            if fail_file:
                comp = "pass"
            else:
                cand_fns = discovered_fns if discovered_fns is not None else src_test_fns
                native_fns = [fn for fn in cand_fns if fn not in ignore_fns and fn not in fail_fns and fn not in peeled_fns]
                if not native_fns:
                    comp = "pass"
                elif user_args and native_fns == ["main"]:
                    rc_c, _, err_c = _proc([cgen, st_path, got_c, RUNTIME_DIR], cenv, timeout, cwd=run_cwd)
                    if rc_c != 0 or not os.path.exists(got_c):
                        cwhat = _clean_cell(re.sub(r"^.*cgen: not carried: (\w+: )?", "", (err_c.strip().splitlines() or ["no unit"])[-1]))[:100]
                        comp = f"refused {cwhat}".strip()
                    else:
                        comp = _compile_and_run_emitted_c(
                            f, libs, loft, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout,
                            mode="main_args", user_args=user_args, native_fns=(), out_w=out_w,
                            check_df=check_df, cacheable=cacheable,
                        )
                else:
                    fn_flags = [arg for fn in native_fns for arg in ("--fn", fn)]
                    rc_c, _, err_c = _proc([cgen, st_path, got_c, RUNTIME_DIR, "--tests", *fn_flags], cenv, timeout, cwd=run_cwd)
                    if rc_c != 0 or not os.path.exists(got_c):
                        cwhat = _clean_cell(re.sub(r"^.*cgen: not carried: (\w+: )?", "", (err_c.strip().splitlines() or ["no unit"])[-1]))[:100]
                        if "no test functions" in cwhat:
                            comp = "pass"
                        else:
                            comp = f"refused {cwhat}".strip()
                    else:
                        comp = _compile_and_run_emitted_c(
                            f, libs, loft, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout,
                            mode="tests", user_args=(), native_fns=native_fns, out_w="",
                            check_df=check_df, cacheable=cacheable,
                        )

        if cacheable and verdict_cache.enabled():
            verdict_cache.set_lil_defined_verdict(ROOT, loft, env, f, libs, front, comp)
        return front, comp
    finally:
        shutil.rmtree(job_tmp, ignore_errors=True)


def check(f, loft, runner, cgen, std, tmp, env, timeout, *, suite=None, cacheable_cgen=True, skip_cgen_on_hold=False):
    """(interpreter verdict, compiler verdict): `agree`/`pass` when the half holds, else what it read."""
    if not os.path.isfile(f):
        return "missing: not in the suite this tree pins", "missing"
    if _is_legacy_plain(f, suite):
        front_env = {**env, "LOFT_NO_TEXT_BORROW": "1", "LOFT_SCOPE_PORT": "1"}
        _, fv, what = run_image_survey.one(f, loft, runner, tmp, front_env, timeout, front_std=std)
        front = "agree" if fv == "agree" else f"{fv} {what[0] if what else ''}".strip()
        if skip_cgen_on_hold and front != "agree":
            if cacheable_cgen and verdict_cache.enabled():
                ccv, ccwhat = verdict_cache.get_cgen_run_verdict(ROOT, loft, env, f)
                if ccv is not None:
                    return front, _fmt_comp(ccv, ccwhat)
            return front, "skipped (front held)"
        _, cv, cwhat = cgen_survey.run_one(f, loft, cgen, tmp, env, timeout, cacheable_gen=cacheable_cgen)
        return front, _fmt_comp(cv, cwhat)
    return _check_defined_non_plain(
        f, loft, runner, cgen, std, tmp, env, timeout, suite,
        cacheable=cacheable_cgen, skip_cgen_on_hold=skip_cgen_on_hold,
    )


def parse_shard(spec):
    k_str, sep, n_str = spec.partition("/")
    if sep != "/":
        sys.exit(f"--shard expects K/N, got {spec!r}")
    try:
        k, n = int(k_str), int(n_str)
    except ValueError:
        sys.exit(f"--shard expects integer K/N, got {spec!r}")
    if n < 1 or not (0 <= k < n):
        sys.exit(f"--shard K/N requires 0 <= K < N and N >= 1, got {spec!r}")
    return k, n


def resolve_candidates(raw_items, suite):
    """Resolve CLI paths or corpus names to `(entries, skipped_rows)` where each entry is `(name, abs_path)`."""
    entries, skipped, seen = [], [], set()
    for raw in raw_items:
        if raw.startswith("loft-suite/") and os.path.isfile(path_of(raw, suite)):
            abs_p = os.path.abspath(path_of(raw, suite))
            name = raw
        elif not os.path.isabs(raw) and os.path.isfile(os.path.join(ROOT, raw)):
            abs_p = os.path.realpath(os.path.join(ROOT, raw))
            name = baseline.name_of(abs_p, ROOT, suite)
        elif os.path.isfile(raw):
            abs_p = os.path.realpath(raw)
            name = baseline.name_of(abs_p, ROOT, suite) if (
                abs_p.startswith(os.path.realpath(ROOT) + os.sep)
                or (suite and abs_p.startswith(os.path.realpath(suite) + os.sep))
            ) else raw
        else:
            sys.exit(f"candidate not found: {raw}")
        if name in seen:
            continue
        seen.add(name)
        entries.append((name, abs_p))
    return entries, skipped


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("files", nargs="*", help="candidate or corpus programs to check")
    ap.add_argument("--candidates", nargs="+", action="extend", default=[],
                    help="candidate or corpus programs to check (updates loft_in_loft.fails.tsv with --write)")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--jobs", type=int, default=min(os.cpu_count() or 4, 6))
    ap.add_argument("--timeout", type=int, default=300)
    ap.add_argument("--shard", default=None, help="K/N: check every N-th defined corpus program from offset K")
    ap.add_argument("--only-failing", action="store_true",
                    help="re-check only the holdouts currently listed in loft_in_loft.fails.tsv")
    ap.add_argument("--build-tool", choices=("runner", "cgen", "cli"), default=None,
                    help="build only one self-host tool (or full CLI dir) into --out and exit")
    ap.add_argument("--out", default=None, help="output directory for --build-tool")
    ap.add_argument("--discover", action="store_true",
                    help="check the whole defined corpus (default when no files or --shard are given)")
    ap.add_argument("--both-halves", action="store_true",
                    help="kept for CLI compatibility (both halves now run on holdouts too)")
    ap.add_argument("--skip-cgen-on-hold", action="store_true",
                    help="skip the compiler half when the interpreter half does not agree")
    ap.add_argument("--no-verdict-cache", action="store_true", help="bypass the cross-tool verdict cache")
    ap.add_argument("--write", action="store_true",
                    help="update loft_in_loft.fails.tsv (prune newly passing programs and refresh reasons)")
    o = ap.parse_args()
    if o.no_verdict_cache:
        os.environ["LOFT_NO_VERDICT_CACHE"] = "1"
    cand_args = list(o.files) + list(o.candidates)
    if o.shard and (o.discover or o.only_failing or cand_args):
        sys.exit("--shard cannot be combined with --discover, --only-failing, or candidate files")
    if o.only_failing and (o.discover or cand_args):
        sys.exit("--only-failing cannot be combined with --discover or candidate files")
    if o.discover and cand_args:
        sys.exit("--discover cannot be combined with candidate files")
    shard = parse_shard(o.shard) if o.shard else None
    suite = os.path.realpath(run_image_survey.pinned_suite(ROOT))
    env = scratch.shared_native_env(ROOT, o.loft, {**os.environ, "LOFT_NO_WARNINGS": "1"})
    if o.build_tool:
        default_out = os.path.join(ROOT, "target", "selfhost-tools", "lil-cli") if o.build_tool == "cli" else scratch.run_dir("loft-lil-tool-")
        out = os.path.abspath(o.out or default_out)
        if o.build_tool == "runner":
            print(build_runner(o.loft, out, env))
        elif o.build_tool == "cgen":
            print(build_cgen(o.loft, out, env))
        else:
            print(build_cli(o.loft, out, env))
        return 0
    corpus = defined_corpus(suite)
    corpus_set = set(corpus)
    known_fails = read_fails()
    skipped = []
    explicit_paths = {}
    if cand_args:
        entries, skipped = resolve_candidates(cand_args, suite)
        for s, why in skipped:
            print(f"skip\t{s}\t{why}")
        if not entries:
            print("0 eligible non-diagnostic defined test candidates to check")
            return 0
        names = [n for n, _ in entries]
        explicit_paths = dict(entries)
    elif o.only_failing:
        names = [n for n in sorted(known_fails) if n in corpus_set]
        if not names:
            if o.write and known_fails:
                write_fails({})
            print("0 listed failing programs remain in the defined corpus")
            return 0
    else:
        names = [n for i, n in enumerate(corpus) if i % shard[1] == shard[0]] if shard else corpus
    tmp = scratch.run_dir("loft-lil-")
    try:
        pre_runner, pre_cgen = os.environ.get("LOFT_LIL_RUNNER"), os.environ.get("LOFT_LIL_CGEN")
        if pre_runner:
            os.environ["LOFT_NO_VERDICT_CACHE"] = "1"
        with cf.ThreadPoolExecutor(int(os.environ.get("LOFT_LIL_BUILD_JOBS", "2"))) as ex:
            fr = None if pre_runner else ex.submit(build_runner, o.loft, None, env)
            fc = None if pre_cgen else ex.submit(build_cgen, o.loft, None, env)
            runner = pre_runner or fr.result()
            cgen = pre_cgen or fc.result()
        std = os.path.join(tmp, "std.store")
        if not verdict_cache.ensure_std_store(ROOT, o.loft, {**env, "LOFT_NO_TEXT_BORROW": "1"}, std):
            sys.exit("the empty program wrote no image")
        results = {}
        with cf.ThreadPoolExecutor(o.jobs) as ex:
            futs = {
                ex.submit(
                    check, explicit_paths.get(n) or os.path.abspath(path_of(n, suite)),
                    o.loft, runner, cgen, std, tmp, env, o.timeout, suite=suite,
                    cacheable_cgen=not pre_cgen, skip_cgen_on_hold=o.skip_cgen_on_hold,
                ): n
                for n in names
            }
            for fut in cf.as_completed(futs):
                results[futs[fut]] = fut.result()
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    passing = {n for n, (fr, co) in results.items() if fr == "agree" and co == "pass"}
    unexpected = []
    fixed = []
    held = []
    for n in sorted(results):
        fr, co = results[n]
        if n in passing:
            if n in known_fails:
                fixed.append(n)
            continue
        if n not in known_fails:
            unexpected.append(n)
            continue
        old_fr, old_co = known_fails[n]
        if _is_wrong_answer(fr, co) and not _is_wrong_answer(old_fr, old_co):
            unexpected.append(n)
        else:
            held.append(n)

    for n in unexpected:
        fr, co = results[n]
        print(f"FAIL\t{n}\tinterpreter: {fr}\tcompiler: {co}")
    for n in fixed:
        old_fr, old_co = known_fails[n]
        print(f"FIXED\t{n}\twas interpreter: {old_fr}\tcompiler: {old_co}")
    if cand_args or o.only_failing:
        for n in held:
            fr, co = results[n]
            print(f"hold\t{n}\tinterpreter: {fr}\tcompiler: {co}")

    if not cand_args and not o.only_failing and not shard and o.no_verdict_cache:
        scratch.prune_shared_native_cache(ROOT, env)

    if o.write and not shard:
        if cand_args or o.only_failing:
            updated = {k: v for k, v in known_fails.items() if k in corpus_set and k not in results}
            for n, (fr, co) in results.items():
                if n in corpus_set and n not in passing:
                    updated[n] = (fr, co)
        else:
            updated = {n: results[n] for n in sorted(results) if n in corpus_set and n not in passing}
        write_fails(updated)
        print(f"{os.path.relpath(FAILS, ROOT)}: {len(updated)} failing program(s) recorded")
        return 0

    suffix = f" (shard {shard[0]}/{shard[1]})" if shard else ""
    extra = f", {len(skipped)} skipped" if skipped else ""
    print(f"{len(passing)} of {len(names)} program(s) pass both halves{suffix}; "
          f"{len(unexpected)} unexpected failure(s), {len(held)} known failing, {len(fixed)} newly fixed{extra}")
    return 1 if unexpected else 0


if __name__ == "__main__":
    sys.exit(main())
