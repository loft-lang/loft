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
  lil_check.py --changed [BASE] [--shard K/N]   check every corpus program the branch changed since
                                                its merge base with BASE (default origin/main): its
                                                own `.loft` tests and the suite cells between the two
                                                pins; what a change must hold on loft-in-loft
                                                (any run leaves out `SLOW_PROGRAMS`, each named);
                                                --shard takes one part of them, by a hash of the path
  lil_check.py --write [--jobs N]               sweep the defined corpus and re-pin
                                                loft_in_loft.fails.tsv to what still fails
  lil_check.py --build-tool {runner,<tool>,cli} [--out DIR]
                                                build one self-host tool (or full CLI dir) into DIR and exit
  lil_check.py --tools [--loft BIN]             say per tool whether the build this checkout needs is
                                                ready, being built, or what differs from the nearest

Tools are cached by content digest under `target/selfhost-tools/` (`LOFT_TOOL_CACHE=<dir>`
names another place, `LOFT_NO_TOOL_CACHE=1` rebuilds).  One that is missing is taken from GitHub
where the loft-in-loft workflow built it from the same inputs, else built here
(`--local-tools` or `LOFT_LIL_TOOLS=local`: always built here, by `--loft`).  In a checkout whose
compiler was edited, the loft of the newest `integration` commit it holds builds them, or has built
them already on GitHub (`offered_loft.py`); your loft is then what they are compared with, and it
compiles and runs each program itself.  The C your loft writes is then tested on the checked
programs alone, not on the tools' own large sources: `--local-tools` tests that too, and so does
the next pass on `integration`.  Every such run names the commit; where that loft does
not serve, the run says why and yours builds them.  `LOFT_LIL_RUNNER=<exe>` and `LOFT_LIL_CGEN=<exe>` override with explicit binaries.
`LOFT_LIL_STAGES=<dir>` hands the three stage binaries `--build-tool runner` writes under its
`stages/` (`lil_elab/lil_elab`, `lil_middle/lil_middle`, `lil_vm/lil_vm`): each program is then
elaborated once for both halves, where the `run_front` shim elaborates it once per half.  Either
override turns the verdict cache off: it keys a record by the tools it built itself.
"""
import argparse, concurrent.futures as cf, glob, hashlib, os, re, shlex, shutil, signal, subprocess, sys, tempfile, threading, time, zlib
import c_tables
import scratch  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(ROOT, "selfhost", "cover"))
sys.path.insert(0, os.path.join(ROOT, "selfhost", "front"))
import baseline  # noqa: E402
import elab_gate  # noqa: E402
import run_image_survey  # noqa: E402
import step_timings  # noqa: E402
import verdict_cache  # noqa: E402

FAILS = os.path.join(HERE, "loft_in_loft.fails.tsv")
ATTIC_FAILS = os.path.join(HERE, "loft_in_loft.attic.fails.tsv")
RUNTIME_DIR = os.path.join(ROOT, "src", "c")
# This run's check tools and standard-library image, by the names `lil_loft.py` and the C build
# read.  A checked program that runs `lil_loft.py` takes them instead of building the compiler
# inside its own test, and a program that links the runner's shim (`selfhost/crt`) gets that
# shim made from them: it includes `loft_bodies.c`, which no checkout holds
# (`scratch._ensure_port_crt_archive`).  No part of a kept verdict's key: a run hands over the
# tools that key already names.
RUN_TOOLS = verdict_cache.HANDED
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
ARMED_FAIL_RE = re.compile(r"^\s*//\s*@ARMED_FAIL:(.*)$", re.M)
ARMED_SWITCH_RE = re.compile(r"\b(LOFT_[A-Z0-9_]+)=([^\s`.,;)]+)")
FRESH_PROCESS_RE = re.compile(r"^\s*//\s*@FRESH_PROCESS\b", re.M)
DOUBLE_FREE_RE = re.compile(r"\[double-free\] ([1-9][0-9]*) re-free|\[double-free\] store #[0-9]+ freed again")
CWD_DIRECTIVE_RE = re.compile(r"^\s*#cwd\b", re.M)
STORE_REPORT_RE = re.compile(r"^(?:\s*store #\d+:|stores: \d+ live|  #\d+ ).*\n?", re.M)
OK_SUMMARY_RE = re.compile(r"^\s*ok\s+\S+\s+\((\d+)\s+fns?(?:,\s*\d+\s+ignored)?(?::\s*([^)]*))?\)\s*$")
OK_SUMMARY_TAIL_RE = re.compile(r"  ok    \S+  \((\d+) fns?(?:, \d+ ignored)?(?:: ([^)]*))?\)\r?\n?(?:[\s\S]*)$")
TEST_TRAILER_RE = re.compile(r"  (?:ok|FAIL)    \S+  \([^\n]*\)\r?\n?(?:[\s\S]*)$")
DIAG_STDOUT_LINE_RE = re.compile(r"^\s*(?:Warning|Advice|Error)(?:\[|:)")
PLAIN_MAIN_RE = re.compile(r"^\s*(?:pub\s+)?fn\s+main\s*\(", re.M)
TEST_DECL_RE = re.compile(r"^\s*#test\s*$|^\s*(?:pub\s+)?fn\s+test[A-Za-z0-9_]*\s*\(", re.M)


def _is_plain_prog(src, fail_file=False, fail_fns=()):
    """True when `src` runs as a standalone `main` program (`// @SCRIPT`, or `fn main` with no
    `#test` / `fn test…`, diagnostic assertions, or `@EXPECT_FAIL`)."""
    if SCRIPT_ANN.search(src) is not None:
        return True
    if DIAGNOSTIC_ANN.search(src) is not None or fail_file or fail_fns:
        return False
    return PLAIN_MAIN_RE.search(src) is not None and TEST_DECL_RE.search(src) is None


def _wants_stdout_compare(src, fail_file=False, fail_fns=(), ignore_fns=()):
    """Plain `main` programs (including `@EXPECT_WARNING` plain `main` programs) compare printed text;
    `#test` / `fn test…` suites and 0-function helper files do not."""
    if fail_file or fail_fns or ignore_fns:
        return False
    return PLAIN_MAIN_RE.search(src) is not None and TEST_DECL_RE.search(src) is None


def _strip_test_noise(raw):
    """Program stdout from a `--tests` run, without per-file summary, coverage footer, or compiler warnings."""
    trimmed = TEST_TRAILER_RE.sub("", raw or "")
    kept = []
    for ln in trimmed.splitlines(True):
        if re.match(r"^\s*ok\s+\S+\s+\(expected (?:error|warning)", ln):
            continue
        if DIAG_STDOUT_LINE_RE.match(ln):
            continue
        kept.append(ln)
    return STORE_REPORT_RE.sub("", "".join(kept))


def build_runner(loft, out, env):
    return scratch.unified_front_tool(ROOT, loft, "run_front", env, timeout=3600, out=out)


def build_cgen(loft, out, env):
    return scratch.build_tool(ROOT, loft, "cgen", env, out=out)


def report_tools(loft, env):
    """`--tools`: per tool, is the build this checkout needs ready, and what differs if not."""
    for name in scratch.tools():
        src, tenv, opts = scratch.tool_spec(ROOT, name, env)
        print("\n".join(scratch.tool_report(ROOT, loft, src, tenv, **opts)))
    print(f"note: {scratch.OFFERED_LOFT_NOTE}")


def build_cli(loft, out, env):
    os.makedirs(out, exist_ok=True)
    pre_runner = os.environ.get("LOFT_LIL_RUNNER")
    pre_cgen = os.environ.get("LOFT_LIL_CGEN")
    with scratch.tools_in_use(), cf.ThreadPoolExecutor(max_workers=2) as ex:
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
    """Sorted machine-free names of every defined `.loft` test of the directories swept."""
    files = []
    if suite and os.path.isdir(os.path.join(suite, "rules")):
        for dp, _, fns in os.walk(os.path.join(suite, "rules")):
            for fn in fns:
                if fn.endswith(".loft"):
                    files.append(os.path.join(dp, fn))
    for rel_dir in (("tests", "scripts"), ("tests", "c_tail"), ("tests", "armed"), ("tests", "docs"), ("tests", "reference"),
                    ("tests", "comparisons"), ("selfhost", "tests"), ("selfhost", "crt", "tests")):
        top = os.path.join(ROOT, *rel_dir)
        if os.path.isdir(top):
            for fn in os.listdir(top):
                if fn.endswith(".loft"):
                    files.append(os.path.join(top, fn))
    lib_top = os.path.join(ROOT, "lib")
    if os.path.isdir(lib_top):
        for pkg in os.listdir(lib_top):
            # A dot directory is no package: a test's scratch copy (`.loft_test_tmp_*`) links
            # the package's own files, so its programs share their realpath — and with it their
            # cached verdicts — with the real ones, and a run through the copy files its answer
            # under the real program.
            if pkg.startswith("."):
                continue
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


def attic_corpus(suite):
    """Sorted machine-free names of every `.loft` test in the suite's inherited attic (`loft-suite/attic/scripts`)."""
    files = []
    if suite and os.path.isdir(os.path.join(suite, "attic", "scripts")):
        top = os.path.join(suite, "attic", "scripts")
        for fn in os.listdir(top):
            if fn.endswith(".loft"):
                files.append(os.path.join(top, fn))
    return sorted({
        baseline.name_of(os.path.abspath(f), ROOT, suite)
        for f in files
        if os.path.isfile(f)
    })


def plain_corpus(suite):
    """Alias kept for callers importing `lil_check.plain_corpus`."""
    return defined_corpus(suite)


def read_fails(fails_path=FAILS):
    """Return `{program: (interpreter_verdict, compiler_verdict)}` from `fails_path`."""
    out = {}
    if not os.path.exists(fails_path):
        return out
    with open(fails_path, encoding="utf-8") as fh:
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
ATTIC_FAILS_HEADER = (
    "# Attic test programs (`loft-suite/attic/scripts`) that do not yet pass both halves of loft-in-loft:\n"
    "#   <program> <TAB> <interpreter> <TAB> <compiler>\n"
    "# Every attic test not listed here must pass both halves (`agree` and `pass`).\n"
    "# Shrink-only ratchet checked by `selfhost/bench/lil_check.py --attic` and `tests/doc_hygiene.rs`.\n"
)
FAILS_HEADER_LINES = set(FAILS_HEADER.strip().splitlines()) | set(ATTIC_FAILS_HEADER.strip().splitlines())


def read_fail_notes(fails_path=FAILS):
    """Return `{program: [comment_line, ...]}` for per-row `#` attribution comments in `fails_path`."""
    notes, pending = {}, []
    if not os.path.exists(fails_path):
        return notes
    with open(fails_path, encoding="utf-8") as fh:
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


def write_fails(rows, fails_path=FAILS, header=FAILS_HEADER):
    """Write `rows` (`{program: (interpreter_verdict, compiler_verdict)}`) sorted by program."""
    notes = read_fail_notes(fails_path)
    with open(fails_path, "w", encoding="utf-8", newline="\n") as fh:
        fh.write(header)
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


def _of_oracle_exit(rc, passes_here):
    """The verdict where the Rust loft ended with `rc`, not 0.  One that was killed (-9)
    answered nothing, so there is nothing to differ from."""
    if rc == -9:
        return "not measured (the Rust loft was stopped: timeout or out of memory)"
    return f"differ silent-pass (oracle exit {rc})" if passes_here else f"oracle-fail exit {rc}"


def _proc(cmd, env, timeout, cwd=None):
    start = time.monotonic()
    rc, out, err = _proc_untimed(cmd, env, timeout, cwd)
    step_timings.record(cmd, time.monotonic() - start, rc, timed_out=(rc == -9 and err == "timeout"), start=start)
    SAID.note(_who(cmd), rc, out, err)
    return rc, out, err


def _oracle(root, loft, *a, **kw):
    """`verdict_cache.tests_oracle`, what a failed run of it said kept for the report."""
    rc, out, err = verdict_cache.tests_oracle(root, loft, *a, **kw)
    SAID.note(_who([loft]), rc, out, err)
    return rc, out, err


def _who(cmd):
    """Which half a command belongs to, as the report names it."""
    if HARNESS_LOFT and cmd[0] == HARNESS_LOFT:
        return "the Rust loft"
    name = os.path.splitext(os.path.basename(cmd[0]))[0]
    return {"lil_elab": "both halves (lil_elab)", "lil_middle": "both halves (lil_middle)", "lil_vm": "interpreter",
            "lil_cgen": "compiler (lil_cgen)"}.get(name, "compiler (the compiled program)")


class Said:
    """What the runs of a program printed that did not end well.  A check runs all its commands in
    one thread, so what was said there since `begin` is that program's."""

    LINES = 4
    HELD = 40
    TELLS = re.compile(r"FAIL|error|panick|assert|refused|unscoped|unpassed|not carried|stopped|not freed|got ", re.I)

    def __init__(self):
        self.here = threading.local()

    def begin(self):
        self.here.runs = []

    def note(self, who, rc, out, err):
        runs = getattr(self.here, "runs", None)
        if runs is not None and rc != 0:
            runs.append((who, rc, self.told(out + "\n" + err) or [f"exit {rc}"]))

    def differ(self, want, got):
        """Two outputs that should be equal: the first line they part at."""
        a, b = want.splitlines(), got.splitlines()
        at = next((k for k, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        line = lambda part: repr(part[at][:200]) if at < len(part) else "nothing"
        runs = getattr(self.here, "runs", None)
        if runs is not None:
            runs.append((f"output line {at + 1}", 0, [f"the Rust loft prints {line(a)}, the port {line(b)}"]))

    def told(self, text):
        """The first lines of `text` that name the failure, or its last ones."""
        lines = [re.sub(r"\s+", " ", x).strip()[:300] for x in text.replace(ROOT + os.sep, "").splitlines()
                 if x.strip() and not x.startswith("test result:")]
        at = next((k for k, x in enumerate(lines) if x.startswith("== ")), None)
        if at is not None:  # a held call that differs: the case, what was said and what was not
            left = len(lines) - (at + self.HELD)
            return lines[max(at - 1, 0):at + self.HELD] + ([f"… cut here, {left} more lines"] if left > 0 else [])
        return (list(dict.fromkeys(x for x in lines if self.TELLS.search(x))) or lines[-self.LINES:])[:self.LINES]

    def lines(self):
        """`who: line`, each once; from the `== ` of a held call on every line as often as it was said,
        for a log that says a thing twice is another log."""
        out, blocks, seen = [], set(), set()
        for who, _, told in getattr(self.here, "runs", None) or []:
            at = next((k for k, x in enumerate(told) if x.startswith("== ")), len(told))
            for x in told[:at]:
                if (who, x) not in seen:
                    seen.add((who, x))
                    out.append(f"{who}: {x}")
            block = (who, *told[at:])
            if block not in blocks:  # the same run said twice
                blocks.add(block)
                out += [f"{who}: {x}" for x in told[at:]]
        return out


SAID = Said()
RUNNING = {}  # what a worker is at -> when it began


def _timed(name, phase, fn, *a, **kw):
    """`fn(*a, **kw)`, with the commands it runs filed under `name` for `--timings`."""
    RUNNING[name] = time.monotonic()
    try:
        if not step_timings.on():
            return fn(*a, **kw)
        with step_timings.program(name, phase):
            return fn(*a, **kw)
    finally:
        RUNNING.pop(name, None)


class Progress:
    """Says how far a long run is, a line a minute, with what has been running for a minute or
    more: a run that is cut off has then named the program it was at.  A run under a minute says
    nothing."""

    EVERY = 60

    def __init__(self, what, total):
        self.what, self.total, self.done = what, total, 0
        self.began = time.monotonic()
        self.stop = threading.Event()

    def line(self):
        now = time.monotonic()
        slow = sorted(((now - t, n) for n, t in list(RUNNING.items()) if now - t >= self.EVERY), reverse=True)
        at = "; ".join(f"{_short(n)} for {s:.0f} s" for s, n in slow)
        return f"{(now - self.began) / 60:.0f} min: {self.done} of {self.total} {self.what}" + (f"; at {at}" if at else "")

    def _run(self):
        while not self.stop.wait(self.EVERY):
            print(self.line(), flush=True)

    def __enter__(self):
        threading.Thread(target=self._run, daemon=True).start()
        return self

    def __exit__(self, *_):
        self.stop.set()


def _short(name):
    return name if len(name) < 160 else name[:157] + "..."


def _chunk_name(chunk):
    """A warm-up batch as `--timings` names it: its programs, which ran in one process."""
    files = [c[0] if isinstance(c, tuple) else c for c in chunk]
    names = [os.path.relpath(f, ROOT) for f in files]
    return "batch of " + str(len(names)) + ": " + ", ".join(names)


def bound_memory():
    """Hold every process started from here on to 8 GiB of address space where the platform can
    (Linux), so that a program that grows without end fails by itself.  Address space is more than
    the memory a program uses: a walk over a deeply nested document reserves over 4 GiB of stacks
    it hardly touches.  `LOFT_CHECK_MEMORY` names another number of GiB, 0 for none.  Called once
    the tools are built, since a tool's own build takes more."""
    gib = float(os.environ.get("LOFT_CHECK_MEMORY") or 8)
    if gib and sys.platform == "linux":
        import resource
        limit, (_, hard) = int(gib * (1 << 30)), resource.getrlimit(resource.RLIMIT_AS)
        resource.setrlimit(resource.RLIMIT_AS, (limit if hard < 0 else min(limit, hard), hard))


class Budget:
    """`--budget`: the seconds a whole run may take.  Once they are over no command starts, the
    running ones end, and each program without a verdict is named, so that a run which a CI job
    would cut off gives the verdicts it has."""

    ends = None

    def start(self, seconds):
        self.ends = time.monotonic() + seconds if seconds else None

    def over(self):
        return self.ends is not None and time.monotonic() >= self.ends

    def bound(self, timeout):
        return timeout if self.ends is None else max(1, min(timeout, self.ends - time.monotonic()))


BUDGET = Budget()


def _proc_untimed(cmd, env, timeout, cwd=None):
    if BUDGET.over():
        return -9, "", "timeout"
    timeout = BUDGET.bound(timeout)
    with subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        errors="replace",
        env={**env, **RUN_TOOLS},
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
    zero_arg_fns = []
    marked_fns = []
    p_ignore = False
    p_fail = []
    p_test = False
    user_args = []
    for raw in src.splitlines():
        tr = raw.strip()
        # `#test` stands between a function's annotations and its `fn`: it marks the function
        # (@FR-F-Test) and keeps what the comments above it said.
        if tr == "#test":
            p_test = True
            continue
        m_fn = FN_HEAD_RE.match(tr)
        if m_fn:
            in_header = False
            nm = m_fn.group(1)
            if not raw[:len(raw) - len(raw.lstrip())]:
                src_fns.append(nm)
                # (One that answers a text has a hidden buffer, so it is no test: `Data::program_tests`.)
                if re.match(r"^(?:pub\s+)?fn\s+[A-Za-z_][A-Za-z0-9_]*\s*\(\s*\)(?!\s*->\s*text\b)", tr):
                    zero_arg_fns.append(nm)
                if p_test:
                    marked_fns.append(nm)
            p_test = False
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
    test_fns = marked_fns or (["main"] if "main" in src_fns else zero_arg_fns)
    return ignore_file, ignore_fns, bool(fail_file), fail_fns, user_args, test_fns


def _companions_for(f):
    stem = f[:-5] if f.endswith(".loft") else os.path.splitext(f)[0]
    exp_stdout = None
    stdout_p = stem + ".stdout"
    if os.path.isfile(stdout_p):
        with open(stdout_p, encoding="utf-8", errors="replace") as fh:
            exp_stdout = fh.read()
    log_conf_p = stem + ".log.conf"
    if not os.path.isfile(log_conf_p):
        log_conf_p = None
    exp_log = None
    log_exp_p = stem + ".log.expected"
    if os.path.isfile(log_exp_p):
        with open(log_exp_p, encoding="utf-8", errors="replace") as fh:
            exp_log = [ln.rstrip("\r") for ln in fh.read().splitlines()]
    return exp_stdout, log_conf_p, exp_log


def _has_companions(f):
    stem = f[:-5] if f.endswith(".loft") else os.path.splitext(f)[0]
    return any(os.path.isfile(stem + ext) for ext in (".stdout", ".log.conf", ".log.expected"))


def _stage_log_conf(log_conf_p, parent_tmp):
    if not log_conf_p:
        return None, None
    ldir = tempfile.mkdtemp(prefix="log-", dir=parent_tmp)
    dst = os.path.join(ldir, "log.conf")
    shutil.copy2(log_conf_p, dst)
    return dst, os.path.join(ldir, "log.txt")


def _check_log_records(log_txt, exp_log):
    if exp_log is None:
        return True
    raw = ""
    if log_txt and os.path.isfile(log_txt):
        with open(log_txt, encoding="utf-8", errors="replace") as fh:
            raw = fh.read()
    got = [(ln.split(" ", 1)[1] if " " in ln else ln) for ln in raw.splitlines()]
    return got == exp_log


def _parse_armed_fails(src):
    lines = ARMED_FAIL_RE.findall(src)
    fails = []
    for line in lines:
        spec_s, sep, exp_s = line.partition(" -- ")
        exp_s = exp_s.strip() if sep else ""
        interp_only = False
        ship = False
        sets = {}
        unsets = []
        for tok in spec_s.split():
            if tok == "--interpret-only":
                interp_only = True
                continue
            if tok == "--ship":
                ship = True
                continue
            if tok.startswith("!LOFT_") and re.fullmatch(r"LOFT_[A-Z0-9_]+", tok[1:]):
                unsets.append(tok[1:])
                continue
            eq = tok.find("=")
            if eq > 0:
                k, v = tok[:eq], tok[eq + 1:]
                if re.fullmatch(r"LOFT_[A-Z0-9_]+", k):
                    sets[k] = v
        fails.append({"interp_only": interp_only, "ship": ship, "set": sets, "unset": tuple(unsets), "expected": exp_s})
    return fails


def _parse_armed_runs(src):
    lines = ARMED_LINE_RE.findall(src)
    if not lines:
        return [{"ship": False, "set": {}, "unset": ()}]
    runs = []
    for line in lines:
        ship = False
        sets = {}
        unsets = []
        for tok in line.split():
            if tok == "default":
                continue
            if tok == "--ship":
                ship = True
                continue
            if tok.startswith("!LOFT_") and re.fullmatch(r"LOFT_[A-Z0-9_]+", tok[1:]):
                unsets.append(tok[1:])
                continue
            eq = tok.find("=")
            if eq > 0:
                k, v = tok[:eq], tok[eq + 1:]
                if re.fullmatch(r"LOFT_[A-Z0-9_]+", k):
                    sets[k] = v
        runs.append({"ship": ship, "set": sets, "unset": tuple(unsets)})
    return runs


def _apply_armed_run(base_cenv, run_spec):
    cenv = dict(base_cenv)
    for uk in run_spec.get("unset", ()):
        cenv.pop(uk, None)
    for k, v in run_spec.get("set", {}).items():
        cenv[k] = v
    if run_spec.get("ship"):
        cenv["LOFT_SHIP"] = "1"
    if cenv.get("LOFT_DENY_WARNINGS") or cenv.get("LOFT_LINT_STRICT_INDEX"):
        cenv.pop("LOFT_NO_WARNINGS", None)
    return cenv


HARNESS_LOFT = None
_HARNESS_LOCK = threading.Lock()
_HARNESS_MEMO = {}
HARNESS_PROGRAM = "fn twice(n: integer) -> integer { n * 2 }\nfn main() { println(\"{twice(21)}\"); }\n"


def _made_once(name, made_from, make):
    """`target/selfhost-tools/<name>-<key>`, filled by `make(directory)` the first time.  One
    directory per loft and `made_from`, so a test's environment, which its stage records are keyed
    by, is the same in every run."""
    with open(HARNESS_LOFT, "rb") as fh:
        key = hashlib.sha256(fh.read() + made_from).hexdigest()[:16]
    where = os.path.join(ROOT, "target", "selfhost-tools", f"{name}-{key}")
    if not os.path.isdir(where):
        os.makedirs(os.path.dirname(where), exist_ok=True)
        tmp = tempfile.mkdtemp(prefix=".harness-", dir=os.path.dirname(where))
        failure = make(tmp)
        if failure:
            shutil.rmtree(tmp, ignore_errors=True)
            sys.exit(failure)
        try:
            os.rename(tmp, where)
        except OSError:
            # Another check on this tree made it first.
            shutil.rmtree(tmp, ignore_errors=True)
            if not os.path.isdir(where):
                raise
    return where


def _harness_images(env):
    """The image pair `tests/selfhost.rs` hands the port's own tests: the image of a program with
    `fn twice` and `fn main`, and a file that is no image."""
    def make(tmp):
        prog = os.path.join(tmp, "prog.loft")
        with open(prog, "w", encoding="utf-8", newline="\n") as fh:
            fh.write(HARNESS_PROGRAM)
        with open(os.path.join(tmp, "not.store"), "wb") as fh:
            fh.write(b"not a store")
        r = subprocess.run([HARNESS_LOFT, "--emit-image", os.path.join(tmp, "prog.store"), prog],
                           env={**env, "LOFT_NO_CACHE": "1"}, capture_output=True, text=True)
        return "" if r.returncode == 0 else (
            f"loft --emit-image wrote no image for the port's tests: {r.stderr.strip()}")

    with _HARNESS_LOCK:
        if "images" not in _HARNESS_MEMO:
            where = _made_once("harness-images", HARNESS_PROGRAM.encode("utf-8"), make)
            _HARNESS_MEMO["images"] = {
                "LOFT_SELFHOST_IMAGE": os.path.join(where, "prog.store"),
                "LOFT_SELFHOST_NOT_AN_IMAGE": os.path.join(where, "not.store"),
            }
    return _HARNESS_MEMO["images"]


def _harness_kernels(env):
    """`LOFT_SELFHOST_KERNELS` for the port's own tests: what the Rust compiler makes of each
    program of `selfhost/kernels/`, as `tests/selfhost.rs` makes it — its image, its run image,
    its slots, its C, and the C's type table and default images."""
    kernels = sorted(glob.glob(os.path.join(ROOT, "selfhost", "kernels", "*.loft")))
    kinds = [("--emit-image", ".store"), ("--emit-run-image", ".run"),
             ("introspect --show-slots --slots-out", ".slots"), ("--emit-c", ".c")]

    def one(tmp, kernel):
        stem = os.path.join(tmp, os.path.splitext(os.path.basename(kernel))[0])
        for flags, ext in kinds:
            r = subprocess.run([HARNESS_LOFT, *flags.split(), stem + ext, kernel], cwd=ROOT,
                               env={**env, "LOFT_NO_CACHE": "1", "LOFT_NO_COMPLETE_WRITE": "1"},
                               capture_output=True, text=True)
            if r.returncode != 0:
                return (f"loft made no {os.path.basename(stem)}{ext} of the kernel the port's tests "
                        f"read: {r.stderr.strip()}")
        c_tables.write_beside(stem + ".c")
        return ""

    def make(tmp):
        with cf.ThreadPoolExecutor(4) as pool:
            return next(filter(None, pool.map(lambda k: one(tmp, k), kernels)), "")

    with _HARNESS_LOCK:
        if "kernels" not in _HARNESS_MEMO:
            made_from = b""
            for source in [*kernels, *sorted(glob.glob(os.path.join(ROOT, "default", "*.loft"))),
                           c_tables.__file__]:
                with open(source, "rb") as fh:
                    made_from += source.encode("utf-8") + b"\0" + fh.read() + b"\0"
            _HARNESS_MEMO["kernels"] = {
                "LOFT_SELFHOST_KERNELS": _made_once("harness-kernels", made_from, make)}
    return _HARNESS_MEMO["kernels"]


def _base_cell_env_for(src, base_env):
    cenv = {**base_env, "LOFT_LEAK_CHECK": "1", "LOFT_NATIVE_LEAK_CHECK": "1",
            "LOFT_NO_TEXT_BORROW": "1", "LOFT_SCOPE_PORT": "1"}
    if DIAGNOSTIC_ANN.search(src) is not None:
        cenv.pop("LOFT_NO_WARNINGS", None)
    if "LOFT_SELFHOST_IMAGE" in src:
        cenv.update(_harness_images(base_env))
    if "LOFT_SELFHOST_KERNELS" in src:
        cenv.update(_harness_kernels(base_env))
    if "LOFT_SELFHOST_LOFT" in src:
        # The program running such a test is a tool of the port, with no `loft` beside it.
        cenv["LOFT_SELFHOST_LOFT"] = os.path.abspath(HARNESS_LOFT)
    m = STORE_LIMIT_RE.search(src)
    if m:
        cenv["LOFT_STORE_LIMIT"] = m.group(1)
    for pat, var in COMPILE_LIMITS:
        lm = pat.search(src)
        if lm:
            cenv[var] = lm.group(1)
    return cenv


def _cell_env_for(src, base_env):
    cenv = _base_cell_env_for(src, base_env)
    runs = _parse_armed_runs(src)
    if len(runs) == 1:
        cenv = _apply_armed_run(cenv, runs[0])
    else:
        for line in ARMED_LINE_RE.findall(src):
            cenv.update(ARMED_SWITCH_RE.findall(line))
        if cenv.get("LOFT_DENY_WARNINGS") or cenv.get("LOFT_LINT_STRICT_INDEX"):
            cenv.pop("LOFT_NO_WARNINGS", None)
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


def _exec_env_sig(cenv, check_df):
    """Execution-relevant switches for emitted-C and VM verdict caching (pure lists so JSON round-trips equal)."""
    keys = (
        "LOFT_STORE_LIMIT", "LOFT_LIMIT", "LOFT_FRAME_LIMIT", "LOFT_MEMORY_LIMIT",
        *(name for name, _ in scratch.C_CHECKS),
        "LOFT_LEAK_CHECK", "LOFT_NATIVE_LEAK_CHECK", "LOFT_TEXT_TIMELINE", "LOFT_NO_FAST_ORDER",
        "LOFT_NO_ONE_PROBE_INSERT", "LOFT_NO_HALF_LOAD", "LOFT_NO_TYPED_KEYED", "LOFT_SHIP", "LOFT_HEADROOM_VERIFY",
    )
    return [bool(check_df), [[k, cenv.get(k, "")] for k in keys if cenv.get(k)]]


def _package_dir(d):
    """The directory of the package `d` lies in, or None."""
    cur = os.path.abspath(d)
    for _ in range(3):
        if os.path.isfile(os.path.join(cur, "loft.toml")):
            return cur
        cur = os.path.dirname(cur)
    return None


def _pkg_shim_sos(f, libs):
    """The built `[c] shim` of `f`'s package, of every package it depends on by path, and of any
    `--lib` package.  Of a package's builds only the newest: each is made of other sources, and two
    in one process are two runtimes, each with stores of its own."""
    todo = [d for d in (_package_dir(os.path.dirname(os.path.abspath(f))), *(_package_dir(d) for d in libs)) if d]
    seen, out = set(), []
    while todo:
        p = os.path.realpath(todo.pop(0))
        if p in seen:
            continue
        seen.add(p)
        with open(os.path.join(p, "loft.toml"), encoding="utf-8") as fh:
            manifest = fh.read()
        for rel in re.findall(r'^\s*[\w-]+\s*=\s*\{[^}\n]*\bpath\s*=\s*"([^"]+)"', manifest, re.M):
            if os.path.isfile(os.path.join(p, rel, "loft.toml")):
                todo.append(os.path.join(p, rel))
        built = [so for pat in ("lib*_shim_*.so", "lib*_shim_*.dylib", "*_shim_*.dll")
                 for so in glob.glob(os.path.join(p, "native-auto", pat))]
        if built:
            out.append(max(built, key=os.path.getmtime))
    return tuple(out)


def _with_preload_shims(vm_env, shims):
    # `lil_vm` already carries `selfhost/crt` and opens its own `libcrt_shim_*` with `RTLD_LOCAL`;
    # preloading another `libcrt_shim_*` via `LD_PRELOAD` interposes ELF PLT calls across two
    # copies of `crt.c` (each with its own `loft_main_cx` and `loft_crt_types`).
    shims = tuple(s for s in shims if not os.path.basename(s).startswith(("libcrt_shim_", "crt_shim_")))
    if not shims or os.name == "nt":
        return vm_env
    key = "DYLD_INSERT_LIBRARIES" if sys.platform == "darwin" else "LD_PRELOAD"
    sep = ":"
    prev = [x for x in vm_env.get(key, "").split(sep) if x]
    merged = list(prev) + [s for s in shims if s not in prev]
    return {**vm_env, key: sep.join(merged)}


def _compile_and_run_emitted_c(f, libs, loft, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout, *,
                               mode, user_args, native_fns, out_w, check_df, cacheable,
                               exp_stdout=None, log_conf_p=None, exp_log=None, job_tmp=None,
                               compare_stdout=False):
    """Compile `got_c` via the shared emitted-C hash cache (`LOFT_NATIVE_CACHE_DIR`) and execute
    (or reuse the cached verdict when the emitted-C hash and execution signature match)."""
    with open(got_c, "rb") as fh:
        c_bytes = fh.read()
    cc_prog = cenv.get("LOFT_CC") or cenv.get("CC") or "cc"
    cc_flags = scratch.emitted_c_flags(cenv)
    shims = _pkg_shim_sos(f, libs)
    cc_libs = ("-lm", "-lpthread", "-ldl", *(x for s in shims for x in (s, f"-Wl,-rpath,{os.path.dirname(s)}")))
    c_key = scratch.emitted_c_key(c_bytes, RUNTIME_DIR, cc_prog, flags=cc_flags, libs=cc_libs)
    exe_suffix = ".exe" if os.name == "nt" else ""
    rel_name = f"native-c-{c_key}{exe_suffix}"
    cache_dir = scratch.shared_native_cache_dir(ROOT, cenv)
    use_cache = cacheable and exp_stdout is None and log_conf_p is None and exp_log is None
    want_std = (
        STORE_REPORT_RE.sub("", out_w) if mode == "script"
        else (_strip_test_noise(out_w) if compare_stdout else "")
    )
    sig = [mode, list(user_args), list(native_fns), list(_exec_env_sig(cenv, check_df)), want_std, bool(compare_stdout)]
    if use_cache and verdict_cache.enabled():
        cached_v = verdict_cache.get_lil_c_exec(ROOT, loft, cenv, f, libs, c_key, sig)
        if cached_v is not None:
            if os.path.isfile(os.path.join(cache_dir, rel_name)):
                scratch.note_native_cache_use(cache_dir, rel_name)
            return cached_v

    rc_cc, exe, err_cc, _ = scratch.compile_emitted_c(
        ROOT, got_c, RUNTIME_DIR, {**cenv, **RUN_TOOLS}, timeout, cc=cc_prog, flags=cc_flags, libs=cc_libs, cwd=run_cwd,
    )
    no_cache = bool(cenv.get("LOFT_NO_CACHE") or cenv.get("LOFT_NATIVE_NO_CACHE"))
    check_leak = bool(cenv.get("LOFT_NATIVE_LEAK_CHECK") or cenv.get("LOFT_LEAK_CHECK"))
    try:
        if rc_cc != 0 or not exe:
            err_ln = _clean_cell(next((l for l in err_cc.splitlines() if "error:" in l), "cc error"))[:110]
            return f"nobuild {err_ln}"
        staged_conf, log_txt = _stage_log_conf(log_conf_p, job_tmp or os.path.dirname(got_c))
        run_exec_env = {**exec_env, "LOFT_LOG_CONF": staged_conf} if staged_conf else exec_env
        if mode == "script":
            rc_x, out_x, err_x = _proc([exe, *user_args], run_exec_env, timeout, cwd=exec_cwd)
            if check_df and DOUBLE_FREE_RE.search(out_x + err_x):
                comp = "fault double-free"
            elif check_leak and "stores not freed at program exit" in err_x:
                comp = "fault store leak"
            elif rc_x == 0:
                want_out = exp_stdout if exp_stdout is not None else want_std
                if STORE_REPORT_RE.sub("", out_x) != want_out:
                    comp = "fail stdout mismatch"
                elif not _check_log_records(log_txt, exp_log):
                    comp = "fail log mismatch"
                else:
                    comp = "pass"
            else:
                tail = _clean_cell((err_x.strip().splitlines() or [""])[-1])[:80]
                comp = f"fault exit {rc_x} {tail}".strip()
        elif mode == "main_args":
            rc_x, out_x, err_x = _proc([exe, *user_args], run_exec_env, timeout, cwd=exec_cwd)
            if check_df and DOUBLE_FREE_RE.search(out_x + err_x):
                comp = "fault double-free"
            elif check_leak and "stores not freed at program exit" in err_x:
                comp = "fault store leak"
            elif rc_x == 0:
                if exp_stdout is not None and STORE_REPORT_RE.sub("", out_x) != exp_stdout:
                    comp = "fail stdout mismatch"
                elif exp_stdout is None and compare_stdout and STORE_REPORT_RE.sub("", out_x) != want_std:
                    comp = "fail stdout mismatch"
                elif not _check_log_records(log_txt, exp_log):
                    comp = "fail log mismatch"
                else:
                    comp = "pass"
            else:
                tail = _clean_cell((err_x.strip().splitlines() or [""])[-1])[:80]
                comp = f"fault exit {rc_x} {tail}".strip()
        else:
            failed_fn = ""
            outs = []
            for fn in native_fns:
                # The file's `@ARGS` go to a function that takes them, as on the interpreter.
                given = () if not user_args or _takes_nothing(f, fn) else user_args
                rc_x, out_x, err_x = _proc([exe, fn, *given], run_exec_env, timeout, cwd=exec_cwd)
                if rc_x != 0 or (check_df and DOUBLE_FREE_RE.search(out_x + err_x)):
                    tail = _clean_cell((err_x.strip().splitlines() or out_x.strip().splitlines() or [f"exit {rc_x}"])[-1])[:80]
                    failed_fn = f"{fn}: {tail}"
                    break
                if check_leak and "stores not freed at program exit" in err_x:
                    failed_fn = f"{fn}: store leak"
                    break
                outs.append(out_x)
            if failed_fn:
                comp = f"fault {failed_fn}"
            elif exp_stdout is None and compare_stdout and STORE_REPORT_RE.sub("", "".join(outs)) != want_std:
                comp = "fail stdout mismatch"
            elif not _check_log_records(log_txt, exp_log):
                comp = "fail log mismatch"
            else:
                comp = "pass"
        if use_cache and verdict_cache.enabled() and comp == "pass":
            verdict_cache.set_lil_c_exec(ROOT, loft, cenv, f, libs, c_key, sig, comp)
        return comp
    finally:
        if no_cache and exe and os.path.isfile(exe):
            try:
                os.unlink(exe)
            except OSError:
                pass


def _unescape_wire(s):
    if "\\" not in s:
        return s
    out, i, n = [], 0, len(s)
    while i < n:
        if s[i] == "\\" and i + 1 < n:
            nb = s[i + 1]
            out.append({"\\": "\\", "t": "\t", "n": "\n", "r": "\r", "p": "|"}.get(nb, nb))
            i += 2
        else:
            out.append(s[i])
            i += 1
    return "".join(out)


def _decode_wire_list(raw):
    if not raw or raw == "0":
        return []
    colon = raw.find(":")
    if colon < 0:
        return []
    try:
        cnt = int(raw[:colon])
    except ValueError:
        return []
    if cnt <= 0:
        return []
    body = raw[colon + 1:]
    if cnt == 1 and body == "":
        return [""]
    return [_unescape_wire(p) for p in body.split("|")]


def _encode_wire_item(s):
    return (s.replace("\\", "\\\\")
             .replace("\t", "\\t")
             .replace("\n", "\\n")
             .replace("\r", "\\r")
             .replace("|", "\\p"))


def _attic_cli_lib_flags(f):
    if "/attic/" in f.replace("\\", "/"):
        repo_lib = os.path.join(ROOT, "lib")
        if os.path.isdir(repo_lib):
            return ["--lib", repo_lib]
    return []


def _lib_flags(f):
    """The `--lib` directories the file's `@ARGS` names: without them a downloaded package of the same
    name as the module it uses is taken in its place."""
    src = open(f, encoding="utf-8", errors="replace").read()
    return [x for d in elab_gate.lib_dirs(src, f) for x in ("--lib", d)]


def _parse_stage_row(line):
    cols = line.rstrip("\r\n").split("\t")
    get = lambda idx, d="": cols[idx] if idx < len(cols) else d
    return {
        "spec": _unescape_wire(get(0)),
        "path": _unescape_wire(get(1)),
        "raw_store": _unescape_wire(get(2)),
        "closed_store": _unescape_wire(get(3)),
        "stop_code": int(get(4, "0") or "0"),
        "stop_reason": _unescape_wire(get(5)),
        "failed": int(get(6, "0") or "0"),
        "ignored": int(get(7, "0") or "0"),
        "is_script": get(8, "0") == "1",
        "diag_done": get(9, "0") == "1",
        "sb_seen": get(10, "0") == "1",
        "sb_checked": get(11, "0") == "1",
        "credited_fns": _decode_wire_list(get(12, "0")),
        "diag_lines": _decode_wire_list(get(13, "0")),
        "raw_cols": cols,
    }


def _rewrite_stage_row_paths(cols, raw_store="", closed_store="", is_script=None):
    patched = list(cols) + [""] * max(0, 14 - len(cols))
    patched[2] = _encode_wire_item(raw_store)
    patched[3] = _encode_wire_item(closed_store)
    if is_script is not None:
        patched[8] = "1" if is_script else "0"
    return "\t".join(patched[:14])


def _elab_env_sig(cenv, run_cwd):
    keys = tuple(
        (k, v) for k, v in sorted(cenv.items())
        if k.startswith("LOFT_") and k not in (
            "LOFT_NO_CACHE", "LOFT_NO_VERDICT_CACHE", "LOFT_NO_TOOL_CACHE",
            "LOFT_NATIVE_CACHE_DIR", "LOFT_STDLIB_UNIT_DIR",
            "LOFT_LEAK_CHECK", "LOFT_NATIVE_LEAK_CHECK", "LOFT_STORE_LIMIT",
            "LOFT_STRICT_STORES", "LOFT_POISON", "LOFT_DOUBLE_FREE",
            "LOFT_MEMORY_LIMIT", "LOFT_FRAME_LIMIT",
        )
    )
    return (os.path.abspath(run_cwd), keys)


def _eval_vm_output(is_script, check_df, rc_w, out_w, rc_g, out_g, err_g, *,
                    exp_stdout=None, log_txt=None, exp_log=None, pure_prog=False,
                    compare_stdout=False):
    discovered_fns = ["main"] if pure_prog else None
    stop = _classify_runner_stop(rc_g, out_g, err_g)
    if stop:
        return stop, None
    if check_df and DOUBLE_FREE_RE.search(out_g + err_g):
        return "fault double-free", None
    if rc_w == 0 and rc_g == 0:
        if pure_prog:
            body_g = out_g
        else:
            m_tail = OK_SUMMARY_TAIL_RE.search(out_g)
            trimmed_g = out_g[:m_tail.start()] if m_tail else out_g
            if m_tail:
                discovered_fns = [x.strip() for x in (m_tail.group(2) or "").split(",") if x.strip()]
            kept_lines = []
            for gl in trimmed_g.splitlines(True):
                m_ok = OK_SUMMARY_RE.match(gl.rstrip("\r\n"))
                if m_ok:
                    discovered_fns = [x.strip() for x in (m_ok.group(2) or "").split(",") if x.strip()]
                    continue
                if re.match(r"^\s*ok\s+\S+\s+\(expected (?:error|warning)", gl):
                    continue
                if is_script and DIAG_STDOUT_LINE_RE.match(gl):
                    continue
                kept_lines.append(gl)
            body_g = "".join(kept_lines)
        if is_script and exp_stdout is None and STORE_REPORT_RE.sub("", body_g) != STORE_REPORT_RE.sub("", out_w):
            SAID.differ(STORE_REPORT_RE.sub("", out_w), STORE_REPORT_RE.sub("", body_g))
            return "differ stdout mismatch", discovered_fns
        if not is_script and compare_stdout and exp_stdout is None and _strip_test_noise(body_g) != _strip_test_noise(out_w):
            SAID.differ(_strip_test_noise(out_w), _strip_test_noise(body_g))
            return "differ stdout mismatch", discovered_fns
        if exp_stdout is not None and STORE_REPORT_RE.sub("", body_g) != exp_stdout:
            return "differ stdout mismatch", discovered_fns
        if not _check_log_records(log_txt, exp_log):
            return "differ log mismatch", discovered_fns
        return "agree", discovered_fns
    if rc_w != 0:
        return _of_oracle_exit(rc_w, rc_g == 0), None
    return _fmt_runner_fault(out_g, err_g, rc_g), None


def _tool_stage_envs(cenv):
    """Host environment for stage compiler binaries (`tool_env`) and `lil_vm` (`vm_env`), keeping
    target-only store bounds (`LOFT_MEMORY_LIMIT`) on the target program rather than the compiler."""
    tool_env = {k: v for k, v in cenv.items() if k != "LOFT_MEMORY_LIMIT"}
    vm_env = dict(tool_env)
    if "LOFT_MEMORY_LIMIT" in cenv:
        vm_env["LOFT_CRT_MEMORY_LIMIT"] = cenv["LOFT_MEMORY_LIMIT"]
    if HARNESS_LOFT:
        # `lil_vm` has no `loft` beside it, and needs one to write the compiled bodies of a shim it
        # builds.  Without them the shim in the package's `native-auto` carries none, for every later
        # program too.
        vm_env["LOFT_SELFHOST_LOFT"] = os.path.abspath(HARNESS_LOFT)
    return tool_env, vm_env


def _check_defined_non_plain_legacy(f, loft, runner, cgen, std, tmp, env, timeout, suite, *,
                                    cacheable=True, skip_cgen_on_hold=False):
    """Fallback path when an external `LOFT_LIL_RUNNER` binary override is supplied."""
    with open(f, encoding="utf-8", errors="replace") as fh:
        src = fh.read()
    libs = tuple(elab_gate.lib_dirs(src, f))
    ignore_file, ignore_fns, fail_file, fail_fns, user_args, src_test_fns = _parse_test_meta(src)
    if ignore_file:
        return "agree", "pass"
    is_diag = DIAGNOSTIC_ANN.search(src) is not None
    cell_timeout = min(timeout, 30) if is_diag else timeout
    is_script = _is_plain_prog(src, fail_file, fail_fns)
    compare_stdout = _wants_stdout_compare(src, fail_file, fail_fns, ignore_fns)
    has_cwd = CWD_DIRECTIVE_RE.search(src) is not None
    suite_abs = os.path.abspath(suite) if suite else ""
    run_cwd = suite_abs if (suite_abs and f.startswith(suite_abs + os.sep)) else ROOT
    job_tmp = tempfile.mkdtemp(prefix="def-", dir=tmp)
    try:
        cenv = {**_cell_env_for(src, env), "TMPDIR": job_tmp}
        tool_env, vm_env = _tool_stage_envs(cenv)
        check_df = bool(cenv.get("LOFT_DOUBLE_FREE"))
        lib_flags = [a for d in libs for a in ("--lib", d)]
        if is_script:
            rc_w, out_w, _ = _proc([loft, *lib_flags, "--interpret", f, *user_args], cenv, cell_timeout, cwd=run_cwd)
            rc_g, out_g, err_g = _proc([runner, "--pure", *lib_flags, std, f, *user_args], vm_env, cell_timeout, cwd=run_cwd)
            front, discovered_fns = _eval_vm_output(is_script, check_df, rc_w, out_w, rc_g, out_g, err_g, pure_prog=True)
        else:
            rc_w, out_w, _ = _proc([loft, *lib_flags, "--tests", f], cenv, cell_timeout, cwd=run_cwd)
            rc_g, out_g, err_g = _proc([runner, "--tests", *lib_flags, std, f], vm_env, cell_timeout, cwd=run_cwd)
            front, discovered_fns = _eval_vm_output(
                is_script, check_df, rc_w, out_w, rc_g, out_g, err_g, compare_stdout=compare_stdout,
            )
        if skip_cgen_on_hold and front != "agree":
            return front, "skipped (front held)"
        if is_diag and front == "fault timeout":
            return front, "refused (fault timeout)"
        st_path = os.path.join(job_tmp, "prog.store")
        got_c = os.path.join(job_tmp, "prog.c")
        rc_e, out_e, err_e = _proc([runner, "--emit-image", *lib_flags, st_path, f, std], tool_env, cell_timeout, cwd=run_cwd)
        if rc_e == 0 and not os.path.exists(st_path):
            return front, "pass"
        if rc_e != 0 or not os.path.exists(st_path):
            stop_e = _classify_runner_stop(rc_e, out_e, err_e) or f"exit {rc_e}"
            return front, f"refused ({stop_e})"
        peeled_fns = set(re.findall(r"^\s*ok\s+\S+::([A-Za-z0-9_]+)\s+\(expected error", out_e, re.M))
        exec_cwd = run_cwd if has_cwd else os.path.dirname(f)
        exec_env = {**cenv, "LOFT_SOURCE_DIR": os.path.dirname(f)}
        comp = _run_cgen_half(
            f, libs, loft, cgen, st_path, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout,
            is_script=is_script, fail_file=fail_file, user_args=user_args,
            discovered_fns=discovered_fns, src_test_fns=src_test_fns,
            ignore_fns=ignore_fns, fail_fns=fail_fns, peeled_fns=peeled_fns,
            out_w=out_w, check_df=check_df, cacheable=cacheable,
            compare_stdout=(compare_stdout and not peeled_fns),
        )
        return front, comp
    finally:
        shutil.rmtree(job_tmp, ignore_errors=True)


def _run_cgen_half(f, libs, loft, cgen, st_path, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout, *,
                   is_script, fail_file, user_args, discovered_fns, src_test_fns,
                   ignore_fns, fail_fns, peeled_fns, out_w, check_df, cacheable,
                   exp_stdout=None, log_conf_p=None, exp_log=None, job_tmp=None,
                   compare_stdout=False):
    tool_env, _ = _tool_stage_envs(cenv)
    ship_flag = ["--ship"] if cenv.get("LOFT_SHIP") else []
    if is_script:
        if discovered_fns is not None and len(discovered_fns) == 0:
            return "pass"
        return _run_cgen_unit([cgen, *ship_flag], st_path, got_c, (), tool_env, timeout, run_cwd) or _compile_and_run_emitted_c(
            f, libs, loft, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout,
            mode="script", user_args=user_args, native_fns=(), out_w=out_w,
            check_df=check_df, cacheable=cacheable,
            exp_stdout=exp_stdout, log_conf_p=log_conf_p, exp_log=exp_log, job_tmp=job_tmp,
        )
    if fail_file:
        return "pass"
    cand_fns = discovered_fns if discovered_fns is not None else src_test_fns
    native_fns = [fn for fn in cand_fns if fn not in ignore_fns and fn not in fail_fns and fn not in peeled_fns]
    if not native_fns:
        return "pass"
    # No function takes another's verdict (`test_runner::c_file_tests`): each runs on its own.  A
    # `main` that is alone, or takes arguments, is the program and gets a unit of its own; one
    # that takes none runs from the unit of the other functions, which spares compiling the file
    # twice.
    others = [fn for fn in native_fns if fn != "main"]
    if "main" in native_fns and others and _takes_nothing(f, "main"):
        others = native_fns
    elif "main" in native_fns:
        comp = _run_cgen_unit([cgen, *ship_flag], st_path, got_c, (), tool_env, timeout, run_cwd) or _compile_and_run_emitted_c(
            f, libs, loft, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout,
            mode="main_args", user_args=user_args, native_fns=(), out_w=out_w,
            check_df=check_df, cacheable=cacheable,
            exp_stdout=exp_stdout, log_conf_p=log_conf_p, exp_log=exp_log, job_tmp=job_tmp,
            compare_stdout=(compare_stdout and not others),
        )
        if comp != "pass" or not others:
            return comp
    fn_flags = [arg for fn in others for arg in ("--fn", fn)]
    refused = _run_cgen_unit([cgen, *ship_flag], st_path, got_c, ("--tests", *fn_flags), tool_env, timeout, run_cwd)
    if refused:
        return "pass" if "no test functions" in refused else refused
    return _compile_and_run_emitted_c(
        f, libs, loft, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout,
        mode="tests", user_args=user_args, native_fns=others, out_w=out_w,
        check_df=check_df, cacheable=cacheable,
        exp_stdout=exp_stdout, log_conf_p=log_conf_p, exp_log=exp_log, job_tmp=job_tmp,
        compare_stdout=(compare_stdout and ("main" not in native_fns or "main" in others)),
    )


def _takes_nothing(f, fn):
    """The program's function `fn` is declared without a parameter."""
    with open(f, encoding="utf-8", errors="replace") as fh:
        return re.search(rf"(?m)^(?:pub )?fn {re.escape(fn)}\(\s*\)", fh.read()) is not None


def _run_cgen_unit(cgen, st_path, got_c, flags, tool_env, timeout, run_cwd):
    """The command `cgen` writes the unit `got_c`: "" when it did, else its refusal as the verdict."""
    if os.path.exists(got_c):
        os.unlink(got_c)
    rc_c, _, err_c = _proc([*cgen, st_path, got_c, RUNTIME_DIR, *flags], tool_env, timeout, cwd=run_cwd)
    if rc_c == 0 and os.path.exists(got_c):
        return ""
    cwhat = _clean_cell(re.sub(r"^.*cgen: not carried: (\w+: )?", "", (err_c.strip().splitlines() or ["no unit"])[-1]))[:100]
    return f"refused {cwhat}".strip()


class CacheStats:
    """What each stage of each program took from the cache (`--cache-report`): `carried` (a
    record from an earlier run), `filled` (one this run wrote, mostly the batched prewarm) or
    `ran`, with the key field that made it run."""

    # The defined route's own stages, then the legacy-plain route's (`l-`, the record lookups
    # `verdict_cache` reports through its observer); `cc` is a compiled unit's run.
    STAGES = ("verdict", "elab", "mid", "vm", "cgen", "cc",
              "l-front", "l-elab", "l-mid", "l-vm", "l-cgen", "l-cc")

    def __init__(self):
        import threading
        self.lock = threading.Lock()
        self.rows = []
        self.on = False

    def note(self, f, stage, outcome, why=""):
        if not self.on:
            return
        with self.lock:
            self.rows.append((f, stage, outcome, why))

    def answered(self):
        """The programs whose final verdict a cache record gave."""
        with self.lock:
            return {r[0] for r in self.rows if r[1] in ("verdict", "l-front") and r[2] != "ran"}

    def hit(self, f, stage, written):
        self.note(f, stage, "filled" if written else "carried")

    def table(self):
        lines = []
        with self.lock:
            rows = list(self.rows)
        for st in self.STAGES:
            got = [r for r in rows if r[1] == st]
            if not got:
                continue
            c = sum(1 for r in got if r[2] == "carried")
            fl = sum(1 for r in got if r[2] == "filled")
            ran = [r for r in got if r[2] == "ran"]
            whys = {}
            for r in ran:
                whys[r[3] or "?"] = whys.get(r[3] or "?", 0) + 1
            why = ", ".join(f"{k} {v}" for k, v in sorted(whys.items(), key=lambda kv: -kv[1]))
            lines.append(f"  {st:<8} {c:>8} {fl:>7} {len(ran):>6}   {why}")
        return lines

    def write(self, path, base):
        with self.lock:
            rows = sorted(self.rows)
        with open(path, "w", encoding="utf-8", newline="\n") as fh:
            fh.write("program\tstage\toutcome\twhy\n")
            for f, st, out, why in rows:
                fh.write(f"{os.path.relpath(f, base)}\t{st}\t{out}\t{why}\n")


STATS = CacheStats()
# `--keep-stages`: each defined program's `_oracle_sig`, taken for all of them at once up front.
OSIG = {}


def _take_oracle_sigs(paths, loft, env, suite, tmp, timeout, jobs):
    """`--keep-stages`: run Rust on every program (or read its cached run) in parallel before
    the checks, so the stage keys that carry its output are ready; `(programs, seconds)`."""
    import time
    t0 = time.monotonic()

    def one(f):
        try:
            with open(f, encoding="utf-8", errors="replace") as fh:
                src = fh.read()
        except OSError:
            return
        OSIG[f] = _oracle_sig(f, tuple(elab_gate.lib_dirs(src, f)), loft, src, env, suite, tmp, timeout)
    with cf.ThreadPoolExecutor(jobs) as ex:
        list(ex.map(lambda p: _timed(os.path.relpath(p, ROOT), "oracle", one, p), [p for p in paths if os.path.isfile(p)]))
    return len(paths), time.monotonic() - t0


def _rec_why(rec, fields):
    """Why a stage record does not answer: `no record`, or the first key field that moved —
    `fields` is `[(name, recorded key, wanted value, why)]`."""
    if not rec:
        return "no record"
    for name, want, why in fields:
        if rec.get(name) != want:
            return why
    return ""


def _sig_why(rec_sig, want_sig, keep):
    """A run signature that moved: the Rust output its last element digests, or the run's
    settings."""
    if keep and isinstance(rec_sig, list) and rec_sig[:-1] == want_sig[:-1]:
        return "Rust output changed"
    return "run settings changed"


def _own_compiled_run(f, loft, base, env, suite, tmp, timeout):
    """Where `base`, the offered loft, built the check tools, the C that `loft` writes was not run
    by any of them: so `loft` compiles the program `f` itself.  Why that answers otherwise than
    its interpreter does, or `""`.  A program that `base` too answers so is no fault of the edit."""
    with open(f, encoding="utf-8", errors="replace") as fh:
        src = fh.read()
    ignore_file, _, fail_file, fail_fns, user_args, _ = _parse_test_meta(src)
    if ignore_file:
        return ""
    libs = tuple(elab_gate.lib_dirs(src, f))
    lib_flags = [a for d in libs for a in ("--lib", d)]
    is_script = _is_plain_prog(src, fail_file, fail_fns)
    suite_abs = os.path.abspath(suite) if suite else ""
    run_cwd = suite_abs if (suite_abs and f.startswith(suite_abs + os.sep)) else ROOT
    job_tmp = tempfile.mkdtemp(prefix="own-", dir=tmp)
    try:
        cenv = {**_cell_env_for(src, env), "TMPDIR": job_tmp}

        def differs(of, native):
            if of is loft:
                run = lambda n: _oracle(ROOT, of, f, libs, is_script, run_cwd, cenv, timeout,
                                                           job_tmp=job_tmp, native=n, user_args=user_args)
            else:
                flags = lambda n: [*lib_flags, "--native" if n else "--interpret"] if is_script else [*lib_flags, "--tests", *(["--native"] if n else [])]
                tail = user_args if is_script else ()
                run = lambda n: _proc([of, *flags(n), f, *tail], cenv, timeout, cwd=run_cwd)
            (rc, out, err), (rc_n, out_n, err_n) = run(False), run(native)
            if rc_n == -9:
                return "timeout"
            if (rc == 0) != (rc_n == 0):
                said = [s.strip() for s in (err_n + out_n if rc_n else err + out).splitlines() if s.strip()]
                said = [s for s in said if re.search(r"error|panic|FAIL", s)] or said[-1:] or ["no message"]
                return f"exit {rc_n}, interpreted exit {rc}: {said[0][:160]}"
            if is_script and STORE_REPORT_RE.sub("", out) != STORE_REPORT_RE.sub("", out_n):
                return "another output than interpreted"
            return ""

        why = differs(loft, True)
        return "" if why and differs(base, True) else why
    finally:
        shutil.rmtree(job_tmp, ignore_errors=True)


def _oracle_sig(f, libs, loft, src, env, suite, tmp, timeout):
    """`--keep-stages`: the digest of Rust's own run of the program (`rc`, stdout), which every
    verdict compares against; `None` when it timed out, so nothing is cached on it."""
    _, _, fail_file, fail_fns, user_args, _ = _parse_test_meta(src)
    is_script = _is_plain_prog(src, fail_file, fail_fns)
    is_diag = DIAGNOSTIC_ANN.search(src) is not None
    cell_timeout = min(timeout, 30) if is_diag else timeout
    suite_abs = os.path.abspath(suite) if suite else ""
    run_cwd = suite_abs if (suite_abs and f.startswith(suite_abs + os.sep)) else ROOT
    job_tmp = tempfile.mkdtemp(prefix="osig-", dir=tmp)
    try:
        cenv = {**_cell_env_for(src, env), "TMPDIR": job_tmp}
        rc, out, _ = verdict_cache.tests_oracle(
            ROOT, loft, f, libs, is_script, run_cwd, cenv, cell_timeout, job_tmp=job_tmp, user_args=user_args,
        )
    finally:
        shutil.rmtree(job_tmp, ignore_errors=True)
    if rc == -9:
        return None
    return hashlib.sha256(f"{rc}\0{out}".encode("utf-8", errors="replace")).hexdigest()[:24]


def _run_armed_fail_one(f, src, libs, loft, cgen, std, stages, job_tmp, base_cenv, fail_spec,
                        cell_timeout, timeout, run_cwd, has_cwd, is_prog, user_args, src_test_fns,
                        ignore_fns, fail_fns):
    """Execute one `// @ARMED_FAIL:` control run; return `(front_err, comp_err)` (empty strings = passed control)."""
    elab_exe, mid_exe, vm_exe = stages
    exp = fail_spec["expected"]
    interp_only = fail_spec["interp_only"]
    cenv = _apply_armed_run({**base_cenv, "TMPDIR": job_tmp}, fail_spec)
    tool_env, vm_env = _tool_stage_envs(cenv)
    elab_flags = [*_attic_cli_lib_flags(f), *(["--ship"] if fail_spec.get("ship") else [])]
    m1_path = os.path.join(job_tmp, "m1.tsv")
    rc_el, out_el, err_el = _proc(
        [elab_exe, "--batch-tests", *elab_flags, job_tmp, m1_path, std, f],
        tool_env, cell_timeout, cwd=run_cwd,
    )
    row = None
    if os.path.isfile(m1_path):
        with open(m1_path, encoding="utf-8", errors="replace") as mfh:
            row = _parse_stage_row((mfh.read().splitlines() or [""])[0])
    if rc_el != 0 or row is None or not row["raw_store"] or not os.path.isfile(row["raw_store"]) or row["failed"] > 0 or row["stop_code"] != 0:
        combined = "\n".join([
            out_el, err_el,
            *(row["diag_lines"] if row else ()),
            (row["stop_reason"] if row else ""),
        ])
        if not exp or exp in combined:
            return "", ""
        miss = f"armed-fail elab missed '{exp[:36]}'"
        return miss, ("" if interp_only else miss)

    m2_out = os.path.join(job_tmp, "m2.tsv")
    rc_m, out_m, err_m = _proc([mid_exe, "--batch-close", m1_path, m2_out, std], tool_env, cell_timeout, cwd=run_cwd)
    m2_row = None
    if os.path.isfile(m2_out):
        with open(m2_out, encoding="utf-8", errors="replace") as mfh:
            m2_row = _parse_stage_row((mfh.read().splitlines() or [""])[0])
    if rc_m != 0 or m2_row is None or m2_row["stop_code"] != 0 or not m2_row["closed_store"] or not os.path.isfile(m2_row["closed_store"]):
        combined_m = "\n".join([out_m, err_m, (m2_row["stop_reason"] if m2_row else "")])
        if not exp or exp in combined_m:
            return "", ""
        miss = f"armed-fail middle missed '{exp[:36]}'"
        return miss, ("" if interp_only else miss)

    cp_path = m2_row["closed_store"]
    peeled_fns = set(m2_row["credited_fns"])
    vm_run_env = _with_preload_shims(vm_env, _pkg_shim_sos(f, libs))
    if is_prog:
        rc_g, out_g, err_g = _proc([vm_exe, "--pure", cp_path, f, *user_args], vm_run_env, cell_timeout, cwd=run_cwd)
    else:
        rc_g, out_g, err_g = _proc([vm_exe, "--batch-run", m2_out, std], vm_run_env, cell_timeout, cwd=run_cwd)
    all_vm = out_g + "\n" + err_g
    lib_flags = [a for d in libs for a in ("--lib", d)]
    front_err = ""
    if rc_g == 0 or (exp and exp not in all_vm):
        oracle_cmd = [loft, *lib_flags, "--interpret", f, *user_args] if is_prog else [loft, *lib_flags, "--tests", f]
        rc_w, out_w, err_w = _proc(oracle_cmd, cenv, cell_timeout, cwd=run_cwd)
        all_w = out_w + "\n" + err_w
        if rc_w != 0 and (not exp or exp in all_w):
            front_err = f"armed-fail {'passed' if rc_g == 0 else 'missed'} '{exp[:36]}'"

    if interp_only:
        return front_err, ""

    got_c = os.path.join(job_tmp, "prog.c")
    exec_cwd = run_cwd if has_cwd else os.path.dirname(f)
    exec_env = {**cenv, "LOFT_SOURCE_DIR": os.path.dirname(f)}
    ship_flag = ["--ship"] if cenv.get("LOFT_SHIP") else []
    native_fns = [fn for fn in src_test_fns if fn not in ignore_fns and fn not in fail_fns and fn not in peeled_fns]
    if is_prog or "main" in native_fns:
        rc_c, _, err_c = _proc([cgen, *ship_flag, cp_path, got_c, RUNTIME_DIR], tool_env, timeout, cwd=run_cwd)
        run_targets = [user_args]
    else:
        fn_flags = [arg for fn in native_fns for arg in ("--fn", fn)]
        rc_c, _, err_c = _proc([cgen, *ship_flag, cp_path, got_c, RUNTIME_DIR, "--tests", *fn_flags], tool_env, timeout, cwd=run_cwd)
        run_targets = [[fn] for fn in native_fns]
    if rc_c != 0 or not os.path.isfile(got_c):
        return front_err, ("" if (not exp or exp in err_c) else f"armed-fail cgen missed '{exp[:36]}'")
    cc_prog = cenv.get("LOFT_CC") or cenv.get("CC") or "cc"
    cc_flags = scratch.emitted_c_flags(cenv)
    shims = _pkg_shim_sos(f, libs)
    cc_libs = ("-lm", "-lpthread", "-ldl", *(x for s in shims for x in (s, f"-Wl,-rpath,{os.path.dirname(s)}")))
    rc_cc, exe, err_cc, _ = scratch.compile_emitted_c(
        ROOT, got_c, RUNTIME_DIR, {**cenv, **RUN_TOOLS}, timeout, cc=cc_prog, flags=cc_flags, libs=cc_libs, cwd=run_cwd,
    )
    if rc_cc != 0 or not exe:
        return front_err, f"armed-fail nobuild {err_cc[:40]}"
    any_failed = False
    all_c_out = []
    for targs in run_targets:
        rc_x, out_x, err_x = _proc([exe, *targs], exec_env, timeout, cwd=exec_cwd)
        all_c_out.append(out_x + "\n" + err_x)
        if rc_x != 0 or "stores not freed at program exit" in err_x:
            any_failed = True
    joined_c = "\n".join(all_c_out)
    comp_err = ""
    if not any_failed or (exp and exp not in joined_c):
        comp_err = f"armed-fail {'passed' if not any_failed else 'missed'} '{exp[:36]}'"
    return front_err, comp_err


def _run_special_defined(f, src, libs, loft, cgen, std, stages, tmp, env, timeout, suite, *,
                         skip_cgen_on_hold=False):
    """Uncached multi-run / `--ship` / companion (`.stdout`, `.log.conf`, `.log.expected`) execution."""
    elab_exe, mid_exe, vm_exe = stages
    ignore_file, ignore_fns, fail_file, fail_fns, user_args, src_test_fns = _parse_test_meta(src)
    if ignore_file:
        return "agree", "pass"
    exp_stdout, log_conf_p, exp_log = _companions_for(f)
    runs = _parse_armed_runs(src)
    is_diag = DIAGNOSTIC_ANN.search(src) is not None
    cell_timeout = min(timeout, 30) if is_diag else timeout
    is_script = _is_plain_prog(src, fail_file, fail_fns)
    is_prog = is_script or (exp_stdout is not None and not any(ln.strip() == "#test" for ln in src.splitlines()))
    compare_stdout = not fail_file and not fail_fns and not ignore_fns
    lib_flags = [a for d in libs for a in ("--lib", d)]
    has_cwd = CWD_DIRECTIVE_RE.search(src) is not None
    suite_abs = os.path.abspath(suite) if suite else ""
    run_cwd = suite_abs if (suite_abs and f.startswith(suite_abs + os.sep)) else ROOT
    base_cenv = _base_cell_env_for(src, env)
    agg_front = "agree"
    agg_comp = "pass"
    for r_idx, run_spec in enumerate(runs):
        job_tmp = tempfile.mkdtemp(prefix=f"def-r{r_idx}-", dir=tmp)
        try:
            cenv = _apply_armed_run({**base_cenv, "TMPDIR": job_tmp}, run_spec)
            tool_env, vm_env = _tool_stage_envs(cenv)
            check_df = bool(cenv.get("LOFT_DOUBLE_FREE"))
            is_ship = bool(run_spec.get("ship"))
            elab_flags = [*_attic_cli_lib_flags(f), *(["--ship"] if is_ship else [])]
            m1_path = os.path.join(job_tmp, "m1.tsv")
            rc_el, out_el, err_el = _proc(
                [elab_exe, "--batch-tests", *elab_flags, job_tmp, m1_path, std, f],
                tool_env, cell_timeout, cwd=run_cwd,
            )
            if rc_el != 0 or not os.path.isfile(m1_path):
                stop_el = _classify_runner_stop(rc_el, out_el, err_el) or f"exit {rc_el}"
                if not is_ship and agg_front == "agree":
                    agg_front = stop_el
                if agg_comp == "pass":
                    agg_comp = f"refused ({stop_el})"
                break
            with open(m1_path, encoding="utf-8", errors="replace") as mfh:
                first_line = (mfh.read().splitlines() or [""])[0]
            row = _parse_stage_row(first_line)
            if not row["raw_store"] or not os.path.isfile(row["raw_store"]):
                stop_1 = _classify_runner_stop(row["stop_code"], "", row["stop_reason"]) if row["stop_code"] else ""
                if stop_1:
                    if not is_ship and agg_front == "agree":
                        agg_front = stop_1
                    if agg_comp == "pass":
                        agg_comp = f"refused ({stop_1})"
                    break
                if not is_ship:
                    oracle_cmd = [loft]
                    if cenv.get("LOFT_DENY_WARNINGS") == "1":
                        oracle_cmd.append("--deny-warnings")
                    oracle_cmd.extend([*lib_flags, "--interpret", f, *user_args] if is_prog else [*_lib_flags(f), "--tests", f])
                    rc_w, out_w, _ = _proc(oracle_cmd, cenv, cell_timeout, cwd=run_cwd)
                    if row["diag_done"] and row["failed"] == 0 and row["stop_code"] == 0:
                        fr = "agree" if rc_w == 0 else _of_oracle_exit(rc_w, True)
                        co = "pass"
                    else:
                        rc_sim = row["stop_code"] if row["stop_code"] >= 2 else 1
                        fr = _of_oracle_exit(rc_w, False) if rc_w != 0 else _fmt_runner_fault("\n".join(row["diag_lines"]), "", rc_sim)
                        co = f"refused (exit {rc_sim})"
                    if fr != "agree" and agg_front == "agree":
                        agg_front = fr
                    if co != "pass" and agg_comp == "pass":
                        agg_comp = co
                continue

            m2_out = os.path.join(job_tmp, "m2.tsv")
            rc_m, out_m, err_m = _proc([mid_exe, "--batch-close", m1_path, m2_out, std], tool_env, cell_timeout, cwd=run_cwd)
            if rc_m != 0 or not os.path.isfile(m2_out):
                mid_stop = _classify_runner_stop(rc_m, out_m, err_m) or f"exit {rc_m}"
                if not is_ship and agg_front == "agree":
                    agg_front = mid_stop
                if agg_comp == "pass":
                    agg_comp = f"refused ({mid_stop})"
                break
            with open(m2_out, encoding="utf-8", errors="replace") as mfh:
                m2_row = _parse_stage_row((mfh.read().splitlines() or [""])[0])
            if m2_row["stop_code"] != 0 or not m2_row["closed_store"] or not os.path.isfile(m2_row["closed_store"]):
                mid_stop = _classify_runner_stop(m2_row["stop_code"], "", m2_row["stop_reason"]) or f"exit {m2_row['stop_code'] or 2}"
                if not is_ship and agg_front == "agree":
                    agg_front = mid_stop
                if agg_comp == "pass":
                    agg_comp = f"refused ({mid_stop})"
                break

            cp_path = m2_row["closed_store"]
            peeled_fns = set(m2_row["credited_fns"])
            discovered_fns = None
            out_w = ""
            if not is_ship:
                w_conf, _ = _stage_log_conf(log_conf_p, job_tmp)
                oracle_cmd = [loft]
                if w_conf:
                    oracle_cmd.extend(["--log-conf", w_conf])
                if cenv.get("LOFT_DENY_WARNINGS") == "1":
                    oracle_cmd.append("--deny-warnings")
                oracle_cmd.extend([*lib_flags, "--interpret", f, *user_args] if is_prog else [*_lib_flags(f), "--tests", f])
                w_env = {**cenv, "LOFT_LOG_CONF": w_conf} if w_conf else cenv
                rc_w, out_w, _ = _proc(oracle_cmd, w_env, cell_timeout, cwd=run_cwd)
                vm_conf, vm_log_txt = _stage_log_conf(log_conf_p, job_tmp)
                vm_run_env = _with_preload_shims(vm_env, _pkg_shim_sos(f, libs))
                if vm_conf:
                    vm_run_env = {**vm_run_env, "LOFT_LOG_CONF": vm_conf}
                if is_prog:
                    rc_g, out_g, err_g = _proc([vm_exe, "--pure", cp_path, f, *user_args], vm_run_env, cell_timeout, cwd=run_cwd)
                else:
                    rc_g, out_g, err_g = _proc([vm_exe, "--batch-run", m2_out, std], vm_run_env, cell_timeout, cwd=run_cwd)
                fr, discovered_fns = _eval_vm_output(
                    is_prog, check_df, rc_w, out_w, rc_g, out_g, err_g,
                    exp_stdout=exp_stdout, log_txt=vm_log_txt, exp_log=exp_log,
                    pure_prog=is_prog, compare_stdout=(compare_stdout and not peeled_fns),
                )
                if fr != "agree" and agg_front == "agree":
                    agg_front = fr
                    if skip_cgen_on_hold:
                        return agg_front, "skipped (front held)"
            elif is_prog and exp_stdout is None:
                w_conf, _ = _stage_log_conf(log_conf_p, job_tmp)
                oracle_cmd = [loft, *(["--log-conf", w_conf] if w_conf else []), *lib_flags, "--interpret", f, *user_args]
                _, out_w, _ = _proc(oracle_cmd, cenv, cell_timeout, cwd=run_cwd)

            got_c = os.path.join(job_tmp, "prog.c")
            exec_cwd = run_cwd if has_cwd else os.path.dirname(f)
            exec_env = {**cenv, "LOFT_SOURCE_DIR": os.path.dirname(f)}
            co = _run_cgen_half(
                f, libs, loft, cgen, cp_path, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout,
                is_script=is_prog, fail_file=fail_file, user_args=user_args,
                discovered_fns=discovered_fns, src_test_fns=src_test_fns,
                ignore_fns=ignore_fns, fail_fns=fail_fns, peeled_fns=peeled_fns,
                out_w=out_w, check_df=check_df, cacheable=False,
                exp_stdout=exp_stdout, log_conf_p=log_conf_p, exp_log=exp_log, job_tmp=job_tmp,
                compare_stdout=(compare_stdout and not peeled_fns),
            )
            if co != "pass" and agg_comp == "pass":
                agg_comp = co
        finally:
            shutil.rmtree(job_tmp, ignore_errors=True)
    for f_idx, fail_spec in enumerate(_parse_armed_fails(src)):
        job_tmp = tempfile.mkdtemp(prefix=f"def-f{f_idx}-", dir=tmp)
        try:
            fe, ce = _run_armed_fail_one(
                f, src, libs, loft, cgen, std, stages, job_tmp, base_cenv, fail_spec,
                cell_timeout, timeout, run_cwd, has_cwd, is_prog, user_args, src_test_fns,
                ignore_fns, fail_fns,
            )
            if fe and agg_front == "agree":
                agg_front = fe
            if ce and agg_comp == "pass":
                agg_comp = ce
        finally:
            shutil.rmtree(job_tmp, ignore_errors=True)
    return agg_front, agg_comp


def _is_special_defined(f, src):
    if _has_companions(f) or FRESH_PROCESS_RE.search(src) is not None or ARMED_FAIL_RE.search(src) is not None:
        return True
    runs = _parse_armed_runs(src)
    if len(runs) > 1:
        return True
    r0 = runs[0]
    return bool(r0["ship"] or r0["unset"] or "" in r0["set"].values() or r0["set"].get("LOFT_DENY_WARNINGS") == "1")


def _check_defined_non_plain(f, loft, runner, cgen, std, tmp, env, timeout, suite, *,
                             cacheable=True, skip_cgen_on_hold=False, stages=None):
    if not stages:
        return _check_defined_non_plain_legacy(
            f, loft, runner, cgen, std, tmp, env, timeout, suite,
            cacheable=cacheable, skip_cgen_on_hold=skip_cgen_on_hold,
        )
    elab_exe, mid_exe, vm_exe = stages
    use_vc = cacheable and verdict_cache.enabled()
    with open(f, encoding="utf-8", errors="replace") as fh:
        src = fh.read()
    libs = tuple(elab_gate.lib_dirs(src, f))
    if _is_special_defined(f, src):
        return _run_special_defined(
            f, src, libs, loft, cgen, std, stages, tmp, env, timeout, suite,
            skip_cgen_on_hold=skip_cgen_on_hold,
        )
    keep = use_vc and verdict_cache.keep_stages()
    osig = (OSIG[f] if f in OSIG else _oracle_sig(f, libs, loft, src, env, suite, tmp, timeout)) if keep else ""
    if keep and osig is None:
        use_vc = False
        STATS.note(f, "verdict", "ran", "Rust run timed out")
    if use_vc:
        cfr, cco = verdict_cache.get_lil_defined_verdict(ROOT, loft, env, f, libs, osig=osig)
        if cfr is not None and (cco is not None or (skip_cgen_on_hold and cfr != "agree")):
            STATS.hit(f, "verdict", verdict_cache.stage_written_this_run(f, libs, "lil_def_front"))
            return cfr, (cco if cco is not None else "skipped (front held)")
        STATS.note(f, "verdict", "ran", verdict_cache.lil_defined_why(ROOT, loft, env, f, libs, osig=osig) or "compiler half missing")
    ignore_file, ignore_fns, fail_file, fail_fns, user_args, src_test_fns = _parse_test_meta(src)
    if ignore_file:
        if use_vc:
            verdict_cache.set_lil_defined_verdict(ROOT, loft, env, f, libs, "agree", "pass", osig=osig)
        return "agree", "pass"

    is_diag = DIAGNOSTIC_ANN.search(src) is not None
    cell_timeout = min(timeout, 30) if is_diag else timeout
    is_script = _is_plain_prog(src, fail_file, fail_fns)
    compare_stdout = _wants_stdout_compare(src, fail_file, fail_fns, ignore_fns)
    lib_flags = [a for d in libs for a in ("--lib", d)]
    has_cwd = CWD_DIRECTIVE_RE.search(src) is not None
    suite_abs = os.path.abspath(suite) if suite else ""
    run_cwd = suite_abs if (suite_abs and f.startswith(suite_abs + os.sep)) else ROOT
    job_tmp = tempfile.mkdtemp(prefix="def-", dir=tmp)
    try:
        cenv = {**_cell_env_for(src, env), "TMPDIR": job_tmp}
        tool_env, vm_env = _tool_stage_envs(cenv)
        check_df = bool(cenv.get("LOFT_DOUBLE_FREE"))
        esig = _elab_env_sig(cenv, run_cwd)
        cl, vdict = verdict_cache.get_lil_stage_chain(ROOT, loft, env, f, libs) if use_vc else ({}, {})
        stage_updates = {}

        def _run_oracle():
            if use_vc:
                return _oracle(
                    ROOT, loft, f, libs, is_script, run_cwd, cenv, cell_timeout, job_tmp=job_tmp, user_args=user_args,
                )
            cmd = [loft, *lib_flags, "--interpret", f, *user_args] if is_script else [loft, *lib_flags, "--tests", f]
            return _proc(cmd, cenv, cell_timeout, cwd=run_cwd)

        # ── Stage 1 (`lil_elab`, executed at most once per file) ──
        raw_hit = verdict_cache.get_lil_raw_artifact(ROOT, loft, env, f, libs, esig) if use_vc else None
        raw_path_disk = ""
        if raw_hit is not None:
            STATS.hit(f, "elab", verdict_cache.lil_raw_written_this_run(ROOT, loft, env, f, libs, esig))
            row_line_norm, raw_pair, raw_sha = raw_hit
            row = _parse_stage_row(row_line_norm)
        else:
            STATS.note(f, "elab", "ran", "no record for this elaborator and program")
            m1_path = os.path.join(job_tmp, "m1.tsv")
            rc_el, out_el, err_el = _proc(
                [elab_exe, "--batch-tests", *_attic_cli_lib_flags(f), job_tmp, m1_path, std, f], tool_env, cell_timeout, cwd=run_cwd,
            )
            if rc_el != 0 or not os.path.isfile(m1_path):
                stop_el = _classify_runner_stop(rc_el, out_el, err_el)
                if stop_el:
                    front = stop_el
                    comp = "skipped (front held)" if skip_cgen_on_hold else f"refused ({stop_el})"
                else:
                    rc_w, out_w, _ = _run_oracle()
                    front, _ = _eval_vm_output(
                        is_script, check_df, rc_w, out_w, rc_el, out_el, err_el, compare_stdout=compare_stdout,
                    )
                    comp = "skipped (front held)" if (skip_cgen_on_hold and front != "agree") else f"refused (exit {rc_el})"
                if use_vc and "timeout" not in front and "timeout" not in comp:
                    verdict_cache.set_lil_defined_verdict(ROOT, loft, env, f, libs, front, None if comp.startswith("skipped") else comp, osig=osig)
                return front, comp
            with open(m1_path, encoding="utf-8", errors="replace") as mfh:
                first_line = (mfh.read().splitlines() or [""])[0]
            row = _parse_stage_row(first_line)
            has_raw = bool(row["raw_store"] and os.path.isfile(row["raw_store"]))
            raw_path_disk = row["raw_store"] if has_raw else ""
            row_line_norm = _rewrite_stage_row_paths(row["raw_cols"], raw_store=("RAW" if has_raw else ""), closed_store="")
            if has_raw:
                raw_pair = verdict_cache.read_image_pair(raw_path_disk)
                raw_sha = verdict_cache.image_pair_sha(raw_path_disk, prefix=row_line_norm.encode("utf-8"))
            else:
                raw_pair = None
                raw_sha = hashlib.sha256(row_line_norm.encode("utf-8")).hexdigest()[:24]
            row = _parse_stage_row(row_line_norm)
            if use_vc:
                verdict_cache.set_lil_raw_artifact(ROOT, loft, env, f, libs, esig, row_line_norm, raw_pair, raw_sha)

        # Short-circuit elaborator refusals / diagnostic-only files with zero `lil_middle` or `cgen` spawns.
        if not row["raw_store"]:
            stop_1 = _classify_runner_stop(row["stop_code"], "", row["stop_reason"]) if row["stop_code"] else ""
            if stop_1:
                front = stop_1
                comp = "skipped (front held)" if skip_cgen_on_hold else f"refused ({stop_1})"
            else:
                rc_w, out_w, _ = _run_oracle()
                if row["diag_done"]:
                    if row["failed"] == 0 and row["stop_code"] == 0:
                        front = "agree" if rc_w == 0 else _of_oracle_exit(rc_w, True)
                        comp = "skipped (front held)" if (skip_cgen_on_hold and front != "agree") else "pass"
                    else:
                        rc_sim = row["stop_code"] if row["stop_code"] >= 2 else 1
                        front = _of_oracle_exit(rc_w, False) if rc_w != 0 else _fmt_runner_fault("\n".join(row["diag_lines"]), "", rc_sim)
                        comp = "skipped (front held)" if skip_cgen_on_hold else f"refused (exit {rc_sim})"
                else:
                    m2_diag = os.path.join(job_tmp, "m2_diag.tsv")
                    with open(m2_diag, "w", encoding="utf-8", newline="\n") as mfh:
                        mfh.write(row_line_norm + "\n")
                    rc_g, out_g, err_g = _proc([vm_exe, "--batch-run", m2_diag, std], vm_env, cell_timeout, cwd=run_cwd)
                    front, _ = _eval_vm_output(
                        is_script, check_df, rc_w, out_w, rc_g, out_g, err_g, compare_stdout=compare_stdout,
                    )
                    if skip_cgen_on_hold and front != "agree":
                        comp = "skipped (front held)"
                    elif row["diag_done"] and row["failed"] == 0 and row["stop_code"] == 0:
                        comp = "pass"
                    else:
                        rc_sim = row["stop_code"] if row["stop_code"] != 0 else 1
                        comp = f"refused (exit {rc_sim})"
            if use_vc and "timeout" not in front and "timeout" not in comp:
                verdict_cache.set_lil_defined_verdict(ROOT, loft, env, f, libs, front, None if comp.startswith("skipped") else comp, osig=osig)
            return front, comp

        # ── Stage 2 (`lil_middle`, keyed by `raw_sha` + `D_mid`) ──
        mid_rec = vdict.get("lil_raw_mid") if use_vc else None
        closed_path_disk = ""
        if mid_rec and mid_rec.get("raw") == raw_sha and mid_rec.get("mid_d") == cl.get("mid"):
            STATS.hit(f, "mid", verdict_cache.stage_written_this_run(f, libs, "lil_raw_mid"))
            mid_stop = mid_rec.get("stop", "")
            closed_sha = mid_rec.get("closed", "")
            peeled_fns = set(mid_rec.get("peeled", ()))
            m2_cols = mid_rec.get("cols") or row["raw_cols"]
        else:
            STATS.note(f, "mid", "ran", _rec_why(mid_rec, [
                ("mid_d", cl.get("mid"), "middle tool changed"), ("raw", raw_sha, "elaborated image changed"),
            ]) if use_vc else "cache off")
            if not raw_path_disk:
                raw_path_disk = os.path.join(job_tmp, "s_0.raw.store")
                verdict_cache.write_image_pair(raw_path_disk, raw_pair)
            m1_in = os.path.join(job_tmp, "m1_in.tsv")
            m2_out = os.path.join(job_tmp, "m2_out.tsv")
            with open(m1_in, "w", encoding="utf-8", newline="\n") as mfh:
                mfh.write(_rewrite_stage_row_paths(row["raw_cols"], raw_store=raw_path_disk, closed_store="") + "\n")
            rc_m, out_m, err_m = _proc([mid_exe, "--batch-close", m1_in, m2_out, std], tool_env, cell_timeout, cwd=run_cwd)
            if rc_m != 0 or not os.path.isfile(m2_out):
                mid_stop = _classify_runner_stop(rc_m, out_m, err_m) or f"exit {rc_m}"
                closed_sha = ""
                peeled_fns = set(row["credited_fns"])
                m2_cols = row["raw_cols"]
            else:
                with open(m2_out, encoding="utf-8", errors="replace") as mfh:
                    m2_line = (mfh.read().splitlines() or [""])[0]
                m2_row = _parse_stage_row(m2_line)
                m2_cols = m2_row["raw_cols"]
                peeled_fns = set(m2_row["credited_fns"])
                if m2_row["stop_code"] != 0 or not m2_row["closed_store"] or not os.path.isfile(m2_row["closed_store"]):
                    mid_stop = _classify_runner_stop(m2_row["stop_code"], "", m2_row["stop_reason"]) or f"exit {m2_row['stop_code'] or 2}"
                    closed_sha = ""
                else:
                    mid_stop = ""
                    closed_path_disk = m2_row["closed_store"]
                    closed_sha = verdict_cache.image_pair_sha(closed_path_disk)
                    if use_vc:
                        verdict_cache.set_lil_closed_artifact(
                            ROOT, loft, env, closed_sha, verdict_cache.read_image_pair(closed_path_disk),
                        )
            if use_vc and "timeout" not in mid_stop and "cannot write closed image" not in mid_stop and "cannot load" not in mid_stop:
                stage_updates["lil_raw_mid"] = {
                    "raw": raw_sha, "mid_d": cl["mid"], "stop": mid_stop,
                    "closed": closed_sha, "peeled": sorted(peeled_fns),
                    "cols": _rewrite_stage_row_paths(m2_cols, raw_store="", closed_store=("CLOSED" if closed_sha else "")).split("\t"),
                }

        if mid_stop:
            if mid_stop.startswith(("refused", "unscoped", "unpassed", "stopped", "unwritten")):
                front = mid_stop
            else:
                rc_w, _, _ = _run_oracle()
                front = _of_oracle_exit(rc_w, False) if rc_w != 0 else f"fault {mid_stop}"
            comp = "skipped (front held)" if skip_cgen_on_hold else f"refused ({mid_stop})"
            if use_vc and "timeout" not in front and "timeout" not in comp:
                fd, cd = verdict_cache.lil_def_digests(cl, osig)
                stage_updates["lil_def_front"] = {"d": fd, "v": front}
                if not comp.startswith("skipped"):
                    stage_updates["lil_def_comp"] = {"d": cd, "v": comp}
                verdict_cache.update_lil_stage_chain(ROOT, loft, env, f, libs, stage_updates)
            return front, comp

        def _ensure_closed_on_disk():
            nonlocal closed_path_disk
            if closed_path_disk and os.path.isfile(closed_path_disk):
                return closed_path_disk
            cpair = verdict_cache.get_lil_closed_artifact(ROOT, loft, env, closed_sha) if use_vc else None
            if cpair is None:
                if not raw_path_disk or not os.path.isfile(raw_path_disk):
                    rp = os.path.join(job_tmp, "s_0.raw.store")
                    verdict_cache.write_image_pair(rp, raw_pair)
                else:
                    rp = raw_path_disk
                cp = os.path.join(job_tmp, "s_0.closed.store")
                _proc([mid_exe, "--close", rp, cp, std], tool_env, cell_timeout, cwd=run_cwd)
                closed_path_disk = cp
                return cp
            cp = os.path.join(job_tmp, "s_0.closed.store")
            verdict_cache.write_image_pair(cp, cpair)
            closed_path_disk = cp
            return cp

        # ── Stage 3A (`lil_vm` + cached Rust `tests_oracle`, keyed by `closed_sha` + `D_vm`) ──
        eff_compare_stdout = compare_stdout and not peeled_fns
        vm_sig = [is_script, eff_compare_stdout, list(user_args), list(_exec_env_sig(cenv, check_df))] + ([osig] if keep else [])
        vm_rec = vdict.get("lil_closed_vm") if use_vc else None
        out_w_cached = None
        if vm_rec and vm_rec.get("closed") == closed_sha and vm_rec.get("vm_d") == cl.get("vm") and vm_rec.get("sig") == vm_sig:
            STATS.hit(f, "vm", verdict_cache.stage_written_this_run(f, libs, "lil_closed_vm"))
            front = vm_rec["fr"]
            discovered_fns = vm_rec.get("disc")
        else:
            STATS.note(f, "vm", "ran", (_rec_why(vm_rec, [
                ("vm_d", cl.get("vm"), "vm tool changed"), ("closed", closed_sha, "closed image changed"),
            ]) or _sig_why(vm_rec.get("sig"), vm_sig, keep)) if use_vc else "cache off")
            cp_path = _ensure_closed_on_disk()
            m2_run = os.path.join(job_tmp, "m2_run.tsv")
            with open(m2_run, "w", encoding="utf-8", newline="\n") as mfh:
                mfh.write(_rewrite_stage_row_paths(m2_cols, raw_store="", closed_store=cp_path, is_script=is_script) + "\n")
            rc_w, out_w_cached, _ = _run_oracle()
            vm_run_env = _with_preload_shims(vm_env, _pkg_shim_sos(f, libs))
            rc_g, out_g, err_g = _proc([vm_exe, "--batch-run", m2_run, std], vm_run_env, cell_timeout, cwd=run_cwd)
            front, discovered_fns = _eval_vm_output(
                is_script, check_df, rc_w, out_w_cached, rc_g, out_g, err_g, compare_stdout=eff_compare_stdout,
            )
            if use_vc and "timeout" not in front:
                stage_updates["lil_closed_vm"] = {
                    "closed": closed_sha, "vm_d": cl["vm"], "sig": vm_sig,
                    "fr": front, "disc": discovered_fns,
                }

        if skip_cgen_on_hold and front != "agree":
            if use_vc and "timeout" not in front:
                stage_updates["lil_def_front"] = {"d": verdict_cache.lil_def_digests(cl, osig)[0], "v": front}
                verdict_cache.update_lil_stage_chain(ROOT, loft, env, f, libs, stage_updates)
            return front, "skipped (front held)"

        if is_diag and front == "fault timeout":
            return front, "refused (fault timeout)"

        # ── Stage 3B (`cgen`, keyed by `closed_sha` + `D_cgen`, reusing the SAME closed `.store`!) ──
        cand_fns = discovered_fns if discovered_fns is not None else src_test_fns
        native_fns = [fn for fn in cand_fns if fn not in ignore_fns and fn not in fail_fns and fn not in peeled_fns]
        comp_sig = [verdict_cache.COMPILED_RUN, is_script, eff_compare_stdout, bool(fail_file), list(user_args), list(native_fns), list(_exec_env_sig(cenv, check_df))] + ([osig] if keep else [])
        cg_rec = vdict.get("lil_closed_cgen") if use_vc else None
        if cg_rec and cg_rec.get("closed") == closed_sha and cg_rec.get("cgen_d") == cl.get("cgen") and cg_rec.get("sig") == comp_sig:
            STATS.hit(f, "cgen", verdict_cache.stage_written_this_run(f, libs, "lil_closed_cgen"))
            comp = cg_rec["co"]
        else:
            STATS.note(f, "cgen", "ran", (_rec_why(cg_rec, [
                ("cgen_d", cl.get("cgen"), "cgen tool changed"), ("closed", closed_sha, "closed image changed"),
            ]) or _sig_why(cg_rec.get("sig"), comp_sig, keep)) if use_vc else "cache off")
            if (is_script or eff_compare_stdout) and out_w_cached is None:
                _, out_w_cached, _ = _run_oracle()
            cp_path = _ensure_closed_on_disk()
            got_c = os.path.join(job_tmp, "prog.c")
            exec_cwd = run_cwd if has_cwd else os.path.dirname(f)
            exec_env = {**cenv, "LOFT_SOURCE_DIR": os.path.dirname(f)}
            comp = _run_cgen_half(
                f, libs, loft, cgen, cp_path, got_c, cenv, exec_env, exec_cwd, run_cwd, timeout,
                is_script=is_script, fail_file=fail_file, user_args=user_args,
                discovered_fns=discovered_fns, src_test_fns=src_test_fns,
                ignore_fns=ignore_fns, fail_fns=fail_fns, peeled_fns=peeled_fns,
                out_w=(out_w_cached or ""), check_df=check_df, cacheable=cacheable,
                compare_stdout=eff_compare_stdout,
            )
            if use_vc and "timeout" not in comp:
                stage_updates["lil_closed_cgen"] = {
                    "closed": closed_sha, "cgen_d": cl["cgen"], "sig": comp_sig, "co": comp,
                }

        if use_vc and "timeout" not in front and "timeout" not in comp:
            fd, cd = verdict_cache.lil_def_digests(cl, osig)
            stage_updates["lil_def_front"] = {"d": fd, "v": front}
            stage_updates["lil_def_comp"] = {"d": cd, "v": comp}
            verdict_cache.update_lil_stage_chain(ROOT, loft, env, f, libs, stage_updates)
        return front, comp
    finally:
        shutil.rmtree(job_tmp, ignore_errors=True)


BATCH_SIZE = 24


def _prewarm_non_plain_chunk(chunk, run_cwd, cenv_base, loft, elab_exe, mid_exe, std, tmp, env, timeout):
    """Elaborate up to `BATCH_SIZE` non-plain files in ONE `lil_elab --batch-tests` invocation
    (loading `std.store` once), and close any changed `raw.store`s in ONE `lil_middle --batch-close`."""
    chunk_dir = tempfile.mkdtemp(prefix="bnp-", dir=tmp)
    try:
        cenv = {**cenv_base, "TMPDIR": chunk_dir}
        tool_env, _ = _tool_stage_envs(cenv)
        esig = _elab_env_sig(cenv, run_cwd)
        need_elab = []
        cached_rows = []
        for f, libs in chunk:
            hit = verdict_cache.get_lil_raw_artifact(ROOT, loft, env, f, libs, esig) if verdict_cache.enabled() else None
            if hit is not None:
                cached_rows.append((f, libs, hit[0], hit[1], hit[2], ""))
            else:
                need_elab.append((f, libs))
        if need_elab:
            m1_path = os.path.join(chunk_dir, "m1.tsv")
            btimeout = min(timeout, WARM_UP_LIMIT)
            rc_el, _, _ = _proc(
                [elab_exe, "--batch-tests", *_attic_cli_lib_flags(need_elab[0][0]), chunk_dir, m1_path, std, *(f for f, _ in need_elab)],
                tool_env, btimeout, cwd=run_cwd,
            )
            if rc_el == 0 and os.path.isfile(m1_path):
                with open(m1_path, encoding="utf-8", errors="replace") as mfh:
                    raw_lines = [ln for ln in mfh.read().splitlines() if ln.strip()]
                if len(raw_lines) == len(need_elab):
                    for (f, libs), first_line in zip(need_elab, raw_lines):
                        row = _parse_stage_row(first_line)
                        has_raw = bool(row["raw_store"] and os.path.isfile(row["raw_store"]))
                        rpath = row["raw_store"] if has_raw else ""
                        row_line_norm = _rewrite_stage_row_paths(
                            row["raw_cols"], raw_store=("RAW" if has_raw else ""), closed_store="",
                        )
                        if has_raw:
                            rpair = verdict_cache.read_image_pair(rpath)
                            rsha = verdict_cache.image_pair_sha(rpath, prefix=row_line_norm.encode("utf-8"))
                        else:
                            rpair = None
                            rsha = hashlib.sha256(row_line_norm.encode("utf-8")).hexdigest()[:24]
                        if verdict_cache.enabled():
                            verdict_cache.set_lil_raw_artifact(ROOT, loft, env, f, libs, esig, row_line_norm, rpair, rsha)
                        cached_rows.append((f, libs, row_line_norm, rpair, rsha, rpath))

        if not verdict_cache.enabled():
            return
        need_mid = []
        for idx, (f, libs, row_line_norm, rpair, rsha, rpath) in enumerate(cached_rows):
            if rpair is None:
                continue
            cl, vdict = verdict_cache.get_lil_stage_chain(ROOT, loft, env, f, libs)
            mid_rec = vdict.get("lil_raw_mid")
            if mid_rec and mid_rec.get("raw") == rsha and mid_rec.get("mid_d") == cl.get("mid"):
                continue
            if not rpath or not os.path.isfile(rpath):
                rpath = os.path.join(chunk_dir, f"r_{idx}.raw.store")
                verdict_cache.write_image_pair(rpath, rpair)
            row = _parse_stage_row(row_line_norm)
            need_mid.append((f, libs, cl, rsha, _rewrite_stage_row_paths(row["raw_cols"], raw_store=rpath, closed_store="")))
        if not need_mid:
            return
        m1_mid = os.path.join(chunk_dir, "m1_mid.tsv")
        m2_mid = os.path.join(chunk_dir, "m2_mid.tsv")
        with open(m1_mid, "w", encoding="utf-8", newline="\n") as mfh:
            for _, _, _, _, rline in need_mid:
                mfh.write(rline + "\n")
        rc_m, _, _ = _proc([mid_exe, "--batch-close", m1_mid, m2_mid, std], tool_env, min(timeout, WARM_UP_LIMIT), cwd=run_cwd)
        if rc_m == 0 and os.path.isfile(m2_mid):
            with open(m2_mid, encoding="utf-8", errors="replace") as mfh:
                m2_lines = [ln for ln in mfh.read().splitlines() if ln.strip()]
            if len(m2_lines) == len(need_mid):
                for (f, libs, cl, rsha, _), m2_line in zip(need_mid, m2_lines):
                    m2_row = _parse_stage_row(m2_line)
                    peeled_fns = set(m2_row["credited_fns"])
                    if m2_row["stop_code"] != 0 or not m2_row["closed_store"] or not os.path.isfile(m2_row["closed_store"]):
                        if "cannot write closed image" in m2_row["stop_reason"] or "cannot load" in m2_row["stop_reason"]:
                            continue
                        mid_stop = _classify_runner_stop(m2_row["stop_code"], "", m2_row["stop_reason"]) or f"exit {m2_row['stop_code'] or 2}"
                        closed_sha = ""
                    else:
                        mid_stop = ""
                        cpath = m2_row["closed_store"]
                        closed_sha = verdict_cache.image_pair_sha(cpath)
                        verdict_cache.set_lil_closed_artifact(
                            ROOT, loft, env, closed_sha, verdict_cache.read_image_pair(cpath),
                        )
                        for p_rm in (cpath, f"{cpath}.dschema"):
                            try:
                                os.unlink(p_rm)
                            except OSError:
                                pass
                    if "timeout" not in mid_stop:
                        verdict_cache.update_lil_stage_chain(ROOT, loft, env, f, libs, {
                            "lil_raw_mid": {
                                "raw": rsha, "mid_d": cl["mid"], "stop": mid_stop,
                                "closed": closed_sha, "peeled": sorted(peeled_fns),
                                "cols": _rewrite_stage_row_paths(
                                    m2_row["raw_cols"], raw_store="", closed_store=("CLOSED" if closed_sha else ""),
                                ).split("\t"),
                            }
                        })
    finally:
        shutil.rmtree(chunk_dir, ignore_errors=True)


# The seconds one step of a warm-up batch may take.  A batch of ordinary cells takes under a
# minute a step; one that does not end holds up the check of every program, and its work is done
# again there.
WARM_UP_LIMIT = 150


def _reads_the_compiler(f):
    """Is `f` a test of the loft-written compiler itself?  It elaborates that compiler's sources,
    minutes of work beside which the load of the standard library, all a batch saves, is nothing."""
    rel = os.path.relpath(f, ROOT).replace(os.sep, "/")
    return rel.startswith(("selfhost/", "lib/loft_"))


def _prewarm_batches(file_paths, loft, stages, std, tmp, env, timeout, suite, jobs, skip_cgen_on_hold):
    """Amortize `std.store` loading across multi-file batches before the per-file check pool."""
    if not stages or not verdict_cache.enabled() or len(file_paths) < 4:
        return
    elab_exe, mid_exe, _ = stages
    suite_abs = os.path.abspath(suite) if suite else ""
    np_groups = {}
    for f in file_paths:
        if not os.path.isfile(f) or _reads_the_compiler(f):
            continue
        try:
            with open(f, encoding="utf-8", errors="replace") as fh:
                src = fh.read()
        except OSError:
            continue
        if _is_special_defined(f, src):
            continue
        libs = tuple(elab_gate.lib_dirs(src, f))
        cfr, cco = verdict_cache.get_lil_defined_verdict(ROOT, loft, env, f, libs, osig=OSIG.get(f, ""))
        if cfr is not None and (cco is not None or (skip_cgen_on_hold and cfr != "agree")):
            continue
        ignore_file, _, _, _, _, _ = _parse_test_meta(src)
        if ignore_file:
            continue
        run_cwd = suite_abs if (suite_abs and f.startswith(suite_abs + os.sep)) else ROOT
        cenv_base = _cell_env_for(src, env)
        esig = _elab_env_sig(cenv_base, run_cwd)
        np_groups.setdefault((run_cwd, esig, bool(_attic_cli_lib_flags(f))), (cenv_base, []))[1].append((f, libs))

    tasks = []
    total_np = sum(len(items) for _, items in np_groups.values())
    np_chunk = max(3, min(BATCH_SIZE, (total_np + max(1, jobs) - 1) // max(1, jobs))) if total_np else BATCH_SIZE
    for (run_cwd, _, _), (cenv_base, items) in np_groups.items():
        if len(items) >= 2:
            for k in range(0, len(items), np_chunk):
                tasks.append((items[k:k + np_chunk], run_cwd, cenv_base))
    if not tasks:
        return
    with cf.ThreadPoolExecutor(jobs) as ex:
        futs = [
            ex.submit(
                _timed, _chunk_name(chunk), "prewarm",
                _prewarm_non_plain_chunk, chunk, run_cwd, cenv_base, loft, elab_exe, mid_exe, std, tmp, env, timeout,
            )
            for chunk, run_cwd, cenv_base in tasks
        ]
        with Progress("warm-up batches done", len(futs)) as said:
            for fut in cf.as_completed(futs):
                fut.result()
                said.done += 1


def check(f, loft, runner, cgen, std, tmp, env, timeout, *, suite=None, cacheable_cgen=True, skip_cgen_on_hold=False, stages=None):
    """(interpreter verdict, compiler verdict): `agree`/`pass` when the half holds, else what it read."""
    if BUDGET.over():
        return "not reached", "not reached"
    timeout = BUDGET.bound(timeout)
    if not os.path.isfile(f):
        return "missing: not in the suite this tree pins", "missing"
    return _check_defined_non_plain(
        f, loft, runner, cgen, std, tmp, env, timeout, suite,
        cacheable=cacheable_cgen, skip_cgen_on_hold=skip_cgen_on_hold, stages=stages,
    )


def _checked(f, *a, **kw):
    """`check`, with the seconds it took and what its runs said where it is not right."""
    begun = time.monotonic()
    SAID.begin()
    verdict = check(f, *a, **kw)
    return verdict, time.monotonic() - begun, [] if verdict == ("agree", "pass") else SAID.lines()


def is_own_test(name):
    """Is the corpus program `name` one of the loft-written compiler's own tests?  The others are
    the ordinary ones."""
    return name.startswith("selfhost/")


def check_order(names, paths, budget, day=0):
    """The order a run takes its programs in.  With a budget the ordinary ones come first, then the
    compiler's own tests, the shorter before the longer, so that a run that is cut off has the most
    verdicts; where the own tests begin moves with `day`, so that what one day leaves out another one
    reaches.  Without one the long ones do: one of them begun last would alone keep the run going."""
    if budget:
        by_time = sorted(names, key=lambda n: (_reads_the_compiler(paths[n]), LONG_PROGRAMS.get(n, 0)))
        own = [n for n in by_time if is_own_test(n)]
        at = own_start(day, len(own))
        return [n for n in by_time if not is_own_test(n)] + own[at:] + own[:at]
    return sorted(names, key=lambda n: not _reads_the_compiler(paths[n]))


def own_start(day, count):
    """Which of `count` own tests is the first on `day`.  A step of 0.382 of them a day: the starts of
    any few days in a row lie far apart."""
    return day * count * 382 // 1000 % count if count else 0


def today():
    return int(time.time() // 86400)


def same_order(argv, day):
    """The call that takes the programs in the order of this one on any day."""
    given = any(a == "--day" or a.startswith("--day=") for a in argv)
    return shlex.join(["python3", *argv, *([] if given else ["--day", str(day)])])


def by_kind(names, passing, not_reached):
    """The two numbers a cut-off run leaves: of the ordinary programs, and of the compiler's own tests."""
    said = []
    for what, own in (("ordinary", False), ("its own tests", True)):
        of = [n for n in names if is_own_test(n) == own]
        if of:
            missed = sum(1 for n in of if n in not_reached)
            said.append(f"{what}: {sum(1 for n in of if n in passing)} of {len(of)} right"
                        + (f", {missed} not reached" if missed else ""))
    return "; ".join(said)


# A program that takes longer is named with its time.
LONG = 60


def long_ones(took, not_reached):
    """The programs over `LONG` seconds, the slowest first."""
    return [f"TIME\t{n}\t{s:.0f} s" + (", then cut off by --budget" if n in not_reached else "")
            for n, s in sorted(took.items(), key=lambda kv: (-kv[1], kv[0])) if s > LONG]


def _package_with_deps(f):
    """The directory of the `loft.toml` that owns `f` when it declares `[dependencies]`, else None."""
    d = os.path.dirname(os.path.abspath(f))
    while True:
        toml = os.path.join(d, "loft.toml")
        if os.path.isfile(toml):
            with open(toml, encoding="utf-8") as fh:
                section, deps = "", False
                for line in fh:
                    line = line.strip()
                    if line.startswith("["):
                        section = line
                    elif section == "[dependencies]" and line and not line.startswith("#"):
                        deps = True
            return d if deps else None
        up = os.path.dirname(d)
        if up == d:
            return None
        d = up


def _fetch_package_deps(paths, loft, env, timeout):
    """Fetch the registry dependencies of every package a target belongs to, before any stage runs.

    The self-hosted elaborator reads a declared dependency from the registry cache and does not
    fetch it; the Rust `loft` does, on its first run of the package.  The stage path elaborates
    every program (`_prewarm_batches`, stage 1) before Rust runs it, so on a fresh cache a
    program whose package uses a registry library failed on the loft side alone.  One
    `loft --check` per package fetches what its `loft.lock` pins; a refusal is left to the check
    of the program itself."""
    first = {}
    for f in paths:
        pkg = _package_with_deps(f)
        if pkg and pkg not in first:
            first[pkg] = f
    for f in first.values():
        _proc([loft, "--check", f], env, timeout, cwd=os.path.dirname(f))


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


# The programs that take a minute or more through both halves, with the seconds one job spends on them
# on GitHub (a round's `times-corpus-*`, on one kind of machine).  A hash puts several of them in one
# part, which then ends minutes after the others.  A time that is off costs balance, never a program.
# 300 is a program that runs into its limit.
LONG_PROGRAMS = {
    "selfhost/tests/fill_test.loft": 740,
    "selfhost/tests/scope_check_test.loft": 700,
    "selfhost/tests/said_test.loft": 600,
    "selfhost/tests/slot_check_test.loft": 460,
    "selfhost/tests/release_order_test.loft": 450,
    "selfhost/tests/op_names_test.loft": 440,
    "selfhost/tests/bodies.loft": 380,
    "selfhost/tests/types_test.loft": 320,
    "selfhost/tests/debug_reverse_test.loft": 300,
    "selfhost/tests/load_test.loft": 290,
    "selfhost/tests/lang_server_test.loft": 280,
    "selfhost/tests/lower_test.loft": 250,
    "selfhost/tests/lifetime_report_test.loft": 300,
    "selfhost/tests/profile_test.loft": 300,
    "selfhost/tests/run_test.loft": 300,
    "selfhost/tests/run_stores_test.loft": 300,
    "selfhost/tests/store_records_test.loft": 300,
    "selfhost/tests/frame_test.loft": 200,
    "selfhost/tests/auto_install_test.loft": 180,
    "selfhost/tests/narrow_test.loft": 160,
    "selfhost/tests/build_plan_test.loft": 150,
    "selfhost/tests/free_order_test.loft": 150,
    "selfhost/tests/superseded_lib_test.loft": 150,
    "selfhost/tests/frame_step_test.loft": 130,
    "selfhost/tests/type_shape_test.loft": 130,
    "selfhost/tests/registry_cmd_test.loft": 120,
    "selfhost/tests/source_name_test.loft": 120,
    "lib/loft_syntax/tests/loft_syntax_test.loft": 110,
    "selfhost/tests/registry_cache_test.loft": 110,
    "selfhost/tests/compat_test.loft": 100,
    "selfhost/tests/type_deps_test.loft": 100,
    "selfhost/tests/type_names_test.loft": 100,
    "lib/loft_ir/tests/c_signature_test.loft": 90,
    "selfhost/tests/cgen_wide_ledger_test.loft": 90,
    "lib/loft_ir/tests/loft_ir_test.loft": 80,
    "lib/loft_testkit/tests/loft_testkit_test.loft": 70,
    "selfhost/crt/tests/crt.loft": 70,
    "selfhost/crt/tests/store.loft": 70,
    "selfhost/tests/key_names_test.loft": 70,
    "selfhost/tests/out_libraries_test.loft": 70,
    "selfhost/tests/search_test.loft": 70,
    "selfhost/tests/debug_test.loft": 60,
    "selfhost/tests/publish_test.loft": 60,
    "selfhost/tests/self_update_test.loft": 60,
}

# More parts than this are a sample.
MOST_PARTS = 8


def dealt(n):
    """`{program: part}` for `LONG_PROGRAMS` over `n` parts: the longest first, each to the part with
    the least so far."""
    load, part = [0] * n, {}
    for name in sorted(LONG_PROGRAMS, key=lambda p: (-LONG_PROGRAMS[p], p)):
        part[name] = load.index(min(load))
        load[part[name]] += LONG_PROGRAMS[name]
    return part


def in_shard(names, shard):
    """The programs of shard `(k, n)`, by a hash of the path: a new program joins one shard and moves
    no other program, so a shard is the same sample from one commit to the next."""
    k, n = shard
    # A sample (a shard of many) keeps the hash: dealt, one long program would stand in every sample.
    long = dealt(n) if n <= MOST_PARTS else {}
    return [name for name in names
            if (long[name] if name in long else zlib.crc32(name.encode()) % n) == k]


def _git(args, cwd):
    p = subprocess.run(["git", *args], capture_output=True, text=True, encoding="utf-8", cwd=cwd)
    if p.returncode != 0:
        sys.exit(f"git {' '.join(args)}: {p.stderr.strip()}")
    return p.stdout


# Programs no run checks through the port's two halves unless it is given them by name, and says
# so.  Empty and locked (`lil_check_test.py`): a slow program is a defect of the front end to cure.
SLOW_PROGRAMS = {
}


def leave_out_slow(names):
    """`names` without `SLOW_PROGRAMS`, each one left out named with its reason."""
    for n in names:
        if n in SLOW_PROGRAMS:
            print(f"NOT CHECKED\t{n}\t{SLOW_PROGRAMS[n]}; Rust runs it in tests/selfhost.rs, name it to check it here")
    return [n for n in names if n not in SLOW_PROGRAMS]


def changed_part(names, shard):
    """What one part of a `--changed` run checks: `names` without the slow programs, which every
    part names, and of the rest those of `shard`, or all where there is none."""
    names = leave_out_slow(names)
    return in_shard(names, shard) if shard else names


def changed_programs(base, suite, corpus_set, attic=False):
    """The corpus programs the branch changed since its merge base with `base`: the tree's own
    `.loft` tests (committed or not) and the suite cells between the base's pin and the
    current one.  A deleted program is not listed."""
    mb = _git(["merge-base", base, "HEAD"], ROOT).strip()
    names = set()
    for rel in _git(["diff", "--name-only", "--diff-filter=AMR", mb], ROOT).splitlines():
        if rel.endswith(".loft"):
            names.add(baseline.name_of(os.path.realpath(os.path.join(ROOT, rel)), ROOT, suite))
    for rel in _git(["ls-files", "--others", "--exclude-standard", "--", "*.loft"], ROOT).splitlines():
        names.add(baseline.name_of(os.path.realpath(os.path.join(ROOT, rel)), ROOT, suite))
    old_pin = _git(["show", f"{mb}:tests/loft-suite.pin"], ROOT).strip()
    with open(os.path.join(ROOT, "tests", "loft-suite.pin"), encoding="utf-8") as fh:
        new_pin = fh.read().strip()
    if old_pin != new_pin:
        suite_sub = "attic/scripts" if attic else "rules"
        for rel in _git(["diff", "--name-only", "--diff-filter=AMR", old_pin, new_pin, "--", suite_sub],
                        suite).splitlines():
            if rel.endswith(".loft"):
                names.add(baseline.name_of(os.path.realpath(os.path.join(suite, rel)), ROOT, suite))
    return sorted(n for n in names if n in corpus_set)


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


def _audit(o, names, target_paths, results, runner, cgen, std, tmp, env, suite, stages):
    """`--cache-audit N`: every N-th program whose verdict the cache answered, checked again
    with the cache off; `(checked, [(name, cached, fresh)])`.  The run then reports the fresh
    verdicts and fails when any differ."""
    answered = STATS.answered()
    pick = [n for n in names if target_paths[n] in answered][::o.cache_audit]
    differ = []
    observer, STATS.on, verdict_cache.OBSERVER = verdict_cache.OBSERVER, False, None
    os.environ["LOFT_NO_VERDICT_CACHE"] = "1"
    try:
        with cf.ThreadPoolExecutor(o.jobs) as ex:
            futs = {
                ex.submit(check, target_paths[n], o.loft, runner, cgen, std, tmp, env, o.timeout, suite=suite,
                          cacheable_cgen=False, skip_cgen_on_hold=o.skip_cgen_on_hold, stages=stages): n
                for n in pick
            }
            for fut in cf.as_completed(futs):
                n = futs[fut]
                fresh = fut.result()
                if fresh != results[n]:
                    differ.append((n, results[n], fresh))
    finally:
        del os.environ["LOFT_NO_VERDICT_CACHE"]
        STATS.on, verdict_cache.OBSERVER = True, observer
    return len(pick), sorted(differ)


def _report_cache(o, audit, suite, oracle_phase):
    keyed = "the stages' own inputs (--keep-stages)" if verdict_cache.keep_stages() else "the Rust build"
    print(f"cache, stage records keyed on {keyed}:")
    if oracle_phase:
        print(f"  Rust's own runs of {oracle_phase[0]} program(s), the keys' input: {oracle_phase[1]:.0f} s")
    print(f"  {'stage':<8} {'carried':>8} {'filled':>7} {'ran':>6}   why it ran")
    for line in STATS.table():
        print(line)
    if o.cache_report_tsv:
        STATS.write(o.cache_report_tsv, suite)
        print(f"  per program: {o.cache_report_tsv}")
    if audit is not None:
        checked, differ = audit
        print(f"audit: {checked} cached verdict(s) re-derived without the cache, {len(differ)} differ")
        for n, cached, fresh in differ:
            print(f"AUDIT\t{n}\tcached: {cached[0]} / {cached[1]}\tfresh: {fresh[0]} / {fresh[1]}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("files", nargs="*", help="candidate or corpus programs to check")
    ap.add_argument("--candidates", nargs="+", action="extend", default=[],
                    help="candidate or corpus programs to check (updates loft_in_loft.fails.tsv with --write)")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--jobs", type=int, default=min(os.cpu_count() or 4, 16))
    ap.add_argument("--timeout", type=int, default=int(os.environ.get("LOFT_CHECK_TIMEOUT") or 300),
                    help="seconds one program may take; LOFT_CHECK_TIMEOUT gives a slower machine more")
    ap.add_argument("--budget", type=int, default=0, metavar="SECONDS",
                    help="end the run after SECONDS with the verdicts it has, and fail naming the programs without one; "
                         "a CI job gives less than its own limit, past which nothing would be said")
    ap.add_argument("--day", type=int, default=None, metavar="N",
                    help="with --budget: the day whose first own test the run takes (default: today, in days since "
                         "1970); a run prints its number, and the same number gives the same order")
    ap.add_argument("--shard", default=None, help="K/N: check one of N parts of the defined corpus, a program's part by a hash of its path")
    ap.add_argument("--changed", nargs="?", const="origin/main", default=None, metavar="BASE",
                    help="check the corpus programs changed since the merge base with BASE (origin/main)")
    ap.add_argument("--only-failing", action="store_true",
                    help="re-check only the holdouts currently listed in loft_in_loft[.attic].fails.tsv")
    ap.add_argument("--attic", action="store_true",
                    help="check the inherited attic corpus (loft-suite/attic/scripts) against loft_in_loft.attic.fails.tsv")
    ap.add_argument("--build-tool", choices=("runner", *scratch.tools(), "cli"), default=None,
                    help="build only one self-host tool (or full CLI dir) into --out and exit")
    ap.add_argument("--out", default=None, help="output directory for --build-tool")
    scratch.add_tools_flag(ap)
    ap.add_argument("--tools", action="store_true",
                    help="print per self-host tool whether the build this checkout needs is ready, and exit")
    ap.add_argument("--discover", action="store_true",
                    help="check the whole defined corpus (default when no files or --shard are given)")
    ap.add_argument("--both-halves", action="store_true",
                    help="kept for CLI compatibility (both halves now run on holdouts too)")
    ap.add_argument("--skip-cgen-on-hold", action="store_true",
                    help="skip the compiler half when the interpreter half does not agree")
    ap.add_argument("--no-verdict-cache", action="store_true", help="bypass the cross-tool verdict cache")
    ap.add_argument("--keep-stages", action="store_true",
                    help="key the self-host stage records on what the stages read (their sources, default/, src/c, "
                         "the stdlib image, Rust's output), not on the Rust binary: a Rust rebuild keeps them")
    ap.add_argument("--cache-report", action="store_true",
                    help="print per stage what came from the cache and why the rest ran")
    ap.add_argument("--timings", action="store_true",
                    help="time every step of every program (Rust, the loft-in-loft stages, the C generator, "
                         "the C compiler, the program) and print them per program, slowest first")
    ap.add_argument("--timings-tsv", metavar="FILE", default="",
                    help="write those steps to FILE, a line each, with processor time and peak memory")
    ap.add_argument("--cache-report-tsv", metavar="FILE", default="",
                    help="with --cache-report: also write one line per program and stage to FILE")
    ap.add_argument("--cache-audit", type=int, default=0, metavar="N",
                    help="re-derive every N-th verdict the cache answered, without the cache, and report any that differ")
    ap.add_argument("--write", action="store_true",
                    help="update loft_in_loft.fails.tsv (prune newly passing programs and refresh reasons); "
                         "builds the stage tools at -O3 unless LOFT_LIL_STAGE_TOOL_BUILD says otherwise")
    o = ap.parse_args()
    BUDGET.start(o.budget)
    if o.timings or o.timings_tsv:
        step_timings.enable()
        if o.timings_tsv:
            step_timings.stream(o.timings_tsv)
    # Helpers run the binary from other directories (a program's own, a scratch one).
    o.loft = os.path.abspath(o.loft)
    if o.no_verdict_cache:
        os.environ["LOFT_NO_VERDICT_CACHE"] = "1"
    if o.keep_stages:
        os.environ["LOFT_LIL_KEEP_STAGES"] = "1"
    # A `--write` run rewrites the holdout list, so it runs the whole corpus or its failing
    # part: the stage tools build at the shipped tier (`-O3`), whose longer build the faster
    # run pays back.  An explicit `LOFT_LIL_STAGE_TOOL_BUILD` (`semantics` for `-O1`) is kept.
    if o.write:
        os.environ.setdefault("LOFT_LIL_STAGE_TOOL_BUILD", "ship")
    if o.cache_report_tsv and not o.cache_report:
        sys.exit("--cache-report-tsv needs --cache-report")
    STATS.on = bool(o.cache_report or o.cache_audit)
    if STATS.on:
        verdict_cache.OBSERVER = STATS.note
    cand_args = list(o.files) + list(o.candidates)
    if o.changed and (o.discover or o.only_failing or cand_args):
        sys.exit("--changed cannot be combined with --discover, --only-failing, or candidate files")
    if o.shard and (o.discover or o.only_failing or cand_args):
        sys.exit("--shard cannot be combined with --discover, --only-failing, or candidate files")
    if o.only_failing and (o.discover or cand_args):
        sys.exit("--only-failing cannot be combined with --discover or candidate files")
    if o.discover and cand_args:
        sys.exit("--discover cannot be combined with candidate files")
    shard = parse_shard(o.shard) if o.shard else None
    if o.tools:
        report_tools(o.loft, {**os.environ, "LOFT_NO_WARNINGS": "1"})
        return 0
    suite = os.path.realpath(run_image_survey.pinned_suite(ROOT))
    if not o.build_tool:
        scratch.allow_offered_loft()
    stale = scratch.loft_not_of_tree(ROOT, o.loft)
    if not os.path.isfile(o.loft):
        sys.exit(f"lil_check: {stale}")
    if stale:
        print(f"lil_check: warning: {stale}; every program reads its Rust side through it", file=sys.stderr)
    env = scratch.shared_native_env(ROOT, o.loft, {**os.environ, "LOFT_NO_WARNINGS": "1"})
    if o.build_tool:
        default_out = os.path.join(ROOT, "target", "selfhost-tools", "lil-cli") if o.build_tool == "cli" else scratch.run_dir("loft-lil-tool-")
        out = os.path.abspath(o.out or default_out)
        if o.build_tool == "runner":
            print(build_runner(o.loft, out, env))
        elif o.build_tool != "cli":
            print(scratch.build_tool(ROOT, o.loft, o.build_tool, env, out=out))
        else:
            print(build_cli(o.loft, out, env))
        return 0
    fails_path = ATTIC_FAILS if o.attic else FAILS
    fails_header = ATTIC_FAILS_HEADER if o.attic else FAILS_HEADER
    corpus_label = "attic" if o.attic else "defined"
    corpus = attic_corpus(suite) if o.attic else defined_corpus(suite)
    corpus_set = set(corpus)
    known_fails = read_fails(fails_path)
    skipped = []
    explicit_paths = {}
    if o.changed:
        changed = changed_programs(o.changed, suite, corpus_set, attic=o.attic)
        cand_args = changed_part(changed, shard)
        part = f" (part {o.shard})" if shard else ""
        print(f"{len(cand_args)} corpus programs to check of {len(changed)} changed since {o.changed}{part}", flush=True)
        if not cand_args:
            return 0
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
                write_fails({}, fails_path, fails_header)
            print(f"0 listed failing programs remain in the {corpus_label} corpus")
            return 0
    else:
        names = leave_out_slow(in_shard(corpus, shard) if shard else corpus)
    global HARNESS_LOFT
    HARNESS_LOFT = o.loft
    tmp = scratch.run_dir("loft-lil-")
    try:
        pre_runner, pre_cgen = os.environ.get("LOFT_LIL_RUNNER"), os.environ.get("LOFT_LIL_CGEN")
        pre_stages = os.environ.get("LOFT_LIL_STAGES")
        ephemeral_vc = bool(pre_runner or pre_stages or pre_cgen) and not os.environ.get("LOFT_NO_VERDICT_CACHE")
        if ephemeral_vc:
            # Explicit stage binaries may not match what the persistent verdict cache keys on:
            # isolate warm-up batch stage artifacts in this run's scratch directory so 24-file
            # `lil_elab --batch-tests` and `lil_middle --batch-close` batches still amortize
            # `std.store` loading without reading or writing the checkout's persistent cache.
            verdict_cache.set_cache_root(os.path.join(tmp, "verdict-cache"))
        given = None
        if pre_stages and not pre_runner:
            given = tuple(os.path.join(pre_stages, n, n) for n in scratch.STAGES)
            missing = [g for g in given if not os.access(g, os.X_OK)]
            if missing:
                sys.exit(f"LOFT_LIL_STAGES: no executable {missing[0]}")
        with scratch.tools_in_use(), cf.ThreadPoolExecutor(int(os.environ.get("LOFT_LIL_BUILD_JOBS", "2"))) as ex:
            fs = None if (pre_runner or given) else ex.submit(scratch.stage_tools, ROOT, o.loft, env, timeout=3600)
            fc = None if pre_cgen else ex.submit(build_cgen, o.loft, None, env)
            stages = None if pre_runner else (given or fs.result())
            runner = pre_runner or ""
            cgen = pre_cgen or fc.result()
        scratch.must_start(*(stages or ()), cgen)
        by = scratch.offered_loft_used()
        if by:
            verdict_cache.set_tools_by(by[2])
            tools_by = (f"check tools: {', '.join(by[0])} built by the loft of {by[2][:10]}, "
                        "your loft has not compiled them; it compiles and runs each program itself")
            print(tools_by, flush=True)
        std = os.path.join(tmp, "std.store")
        if not verdict_cache.ensure_std_store(ROOT, o.loft, {**env, "LOFT_NO_TEXT_BORROW": "1"}, std):
            sys.exit("the empty program wrote no image")
        if verdict_cache.keep_stages():
            verdict_cache.set_std_digest(verdict_cache.image_pair_sha(std))
        RUN_TOOLS.update(LOFT_LIL_CGEN=cgen, LOFT_LIL_STD_STORE=std)
        # A program that runs the loft-written compiler itself (`lil_loft.py`) needs `LOFT_LIL_RUNNER`:
        # use `run_front` beside `LOFT_LIL_STAGES` when present, else write a `run_front` shim in
        # `tmp` wrapping `given` so child `lil_loft.py` invocations reuse the given stages instead
        # of rebuilding all three compiler stages from scratch.
        beside = os.path.join(os.path.dirname(os.path.abspath(pre_stages)), "run_front") if given else ""
        if not given:
            RUN_TOOLS["LOFT_LIL_RUNNER"] = pre_runner or build_runner(o.loft, None, env)
        elif os.access(beside, os.X_OK):
            RUN_TOOLS["LOFT_LIL_RUNNER"] = beside
        else:
            RUN_TOOLS["LOFT_LIL_RUNNER"] = scratch.write_runner_shim(ROOT, given, tmp)
        bound_memory()
        target_paths = {n: (explicit_paths.get(n) or os.path.abspath(path_of(n, suite))) for n in names}
        _fetch_package_deps(target_paths.values(), o.loft, env, o.timeout)
        oracle_phase = None
        if verdict_cache.keep_stages() and verdict_cache.enabled():
            oracle_phase = _take_oracle_sigs(
                [target_paths[n] for n in names], o.loft, env, suite, tmp, o.timeout, o.jobs)
        if stages:
            verdict_cache.OBSERVER = None
            prewarm_targets = [
                target_paths[n]
                for n in names
                if "timeout" not in " ".join(known_fails.get(n, ()))
            ]
            _prewarm_batches(
                prewarm_targets, o.loft, stages, std, tmp, env,
                o.timeout, suite, o.jobs, o.skip_cgen_on_hold,
            )
            if STATS.on:
                verdict_cache.OBSERVER = STATS.note
        results = {}
        not_reached = []
        took, said_by = {}, {}
        day = today() if o.day is None else o.day
        order = check_order(names, target_paths, o.budget, day)
        if first := next((n for n in order if o.budget and is_own_test(n)), None):
            print(f"the compiler's own tests begin at {first}; the same order again: {same_order(sys.argv, day)}", flush=True)
        with cf.ThreadPoolExecutor(o.jobs) as ex:
            futs = {
                ex.submit(
                    _timed, os.path.relpath(target_paths[n], ROOT), "check",
                    _checked, target_paths[n],
                    o.loft, runner, cgen, std, tmp, env,
                    min(o.timeout, 15) if (not o.write and "timeout" in " ".join(known_fails.get(n, ()))) else o.timeout,
                    suite=suite,
                    cacheable_cgen=(not pre_cgen) or ephemeral_vc, skip_cgen_on_hold=o.skip_cgen_on_hold,
                    stages=stages,
                ): n
                for n in order
            }
            with Progress("programs checked", len(futs)) as said:
                for fut in cf.as_completed(futs):
                    n = futs[fut]
                    verdict, took[n], said_by[n] = fut.result()
                    said.done += 1
                    if BUDGET.over() and verdict != ("agree", "pass"):
                        not_reached.append(n)
                        continue
                    results[n] = verdict
                    if verdict != ("agree", "pass") and n not in known_fails:
                        print(f"not right\t{n}\tinterpreter: {verdict[0]}\tcompiler: {verdict[1]}", flush=True)
        own = {}
        if by:
            with cf.ThreadPoolExecutor(o.jobs) as ex:
                runs = {n: ex.submit(_own_compiled_run, target_paths[n], o.loft, by[1], env, suite, tmp, o.timeout)
                        for n in names}
                own = {n: why for n, r in runs.items() if (why := r.result())}
        audit = _audit(o, names, target_paths, results, runner, cgen, std, tmp, env, suite, stages) if o.cache_audit > 0 else None
        for n, _, fresh in (audit[1] if audit else ()):
            results[n] = fresh
    finally:
        verdict_cache.set_cache_root(None)
        shutil.rmtree(tmp, ignore_errors=True)
    if o.cache_report or o.cache_audit:
        _report_cache(o, audit, suite, oracle_phase)
    if o.timings_tsv:
        step_timings.write(o.timings_tsv)
    if o.timings:
        step_timings.report({os.path.relpath(target_paths[n], ROOT): v for n, v in results.items()}, bound=o.timeout)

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
        for line in said_by.get(n, ()):
            print(f"      {line}")
    for n in sorted(own):
        print(f"FAIL\t{n}\tcompiled by your loft: {own[n]} (the loft of {by[2][:10]} answers alike both ways)")
    if unexpected:
        print(f"where the two implementations part: make lil-diff P={unexpected[0]}  (DEBUG_LOFT_IN_LOFT.md)")
    for n in sorted(not_reached):
        print(f"NOT REACHED\t{n}\tthe {o.budget} s of --budget were over")
    for n in fixed:
        old_fr, old_co = known_fails[n]
        print(f"FIXED\t{n}\twas interpreter: {old_fr}\tcompiler: {old_co}")
    for line in long_ones(took, set(not_reached)):
        print(line)
    if cand_args or o.only_failing:
        for n in held:
            fr, co = results[n]
            print(f"hold\t{n}\tinterpreter: {fr}\tcompiler: {co}")

    if not cand_args and not o.only_failing and not shard and o.no_verdict_cache:
        scratch.prune_shared_native_cache(ROOT, env)

    if o.write and not shard and not not_reached:
        if cand_args or o.only_failing:
            updated = {k: v for k, v in known_fails.items() if k in corpus_set and k not in results}
            for n, (fr, co) in results.items():
                if n in corpus_set and n not in passing:
                    updated[n] = (fr, co)
        else:
            updated = {n: results[n] for n in sorted(results) if n in corpus_set and n not in passing}
        write_fails(updated, fails_path, fails_header)
        print(f"{os.path.relpath(fails_path, ROOT)}: {len(updated)} failing program(s) recorded")
        return 1 if own else 0

    suffix = f" (shard {shard[0]}/{shard[1]})" if shard else ""
    extra = f", {len(skipped)} skipped" if skipped else ""
    extra += f", {len(not_reached)} not reached" if not_reached else ""
    if not cand_args:
        print(by_kind(names, passing, set(not_reached)))
    print(f"{len(passing)} of {len(names)} program(s) pass both halves{suffix}; "
          f"{len(unexpected)} unexpected failure(s), {len(held)} known failing, {len(fixed)} newly fixed{extra}")
    if by:
        print(tools_by + (f": {len(own)} answer(s) wrong" if own else ""))
    if stale and unexpected:
        # Said again beside the count it may explain: a compiler source newer than the binary
        # makes nearly every program read "unit differs", and the first warning is long scrolled away.
        print(f"lil_check: these verdicts read the Rust side through a binary that may not be this "
              f"tree's: {stale}")
    if audit and audit[1]:
        print(f"{len(audit[1])} cached verdict(s) differ from a fresh check: the cache is not to be trusted")
        return 1
    return 1 if unexpected or own or not_reached else 0


if __name__ == "__main__":
    sys.exit(main())
