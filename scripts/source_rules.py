#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The rules about how loft's own source is written that need only its text, in seconds.

    scripts/source_rules.py            # every rule; exit 1 when one is broken
    scripts/source_rules.py RULE…      # these
    scripts/source_rules.py --list     # the rules, and the Rust test that also holds each

A Rust test holds all but `library-files`, and is the authority: it also re-pins a count that fell.
But a Rust test is reached after the compiler and an hour of queue, so a broken rule shows here
first.  The lists of words are read out of the Rust tests, and source_rules_test.py asks this
file the examples that the Rust tests ask theirs.
"""
import argparse
import functools
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RULES = {}


def rule(name, test):
    """Register a rule, with the Rust test that holds the same, or the test of this file."""
    def keep(fn):
        RULES[name] = (fn, test)
        return fn
    return keep


# ── reading the tree ──────────────────────────────────────────────────────────────────────

@functools.cache
def text(path):
    return (ROOT / path).read_bytes().decode("utf-8", "replace")


def files(*under, ends=(".rs",)):
    """The tracked and new files below `under` that end so; library fixtures and what a build
    wrote are no source."""
    got = subprocess.run(["git", "ls-files", "-co", "--exclude-standard", "--", *under], cwd=ROOT,
                         capture_output=True, text=True, encoding="utf-8", check=True).stdout.splitlines()
    return [f for f in got if f.endswith(tuple(ends)) and not f.startswith("tests/fixtures/")
            and not re.search(r"(^|/)(\.loft|node_modules|target[^/]*)/", f) and (ROOT / f).is_file()]


LITERAL = re.compile(r'r#"(.*?)"#|"((?:[^"\\]|\\.)*)"', re.S)
ESCAPES = {"n": "\n", "t": "\t", "\\": "\\", '"': '"', "'": "'", "0": "\0"}


def literal(m):
    """The text a Rust string literal stands for."""
    if m[1] is not None:
        return m[1]
    return re.sub(r"\\(\n\s*|.)", lambda e: ESCAPES.get(e[1], ""), m[2], flags=re.S)


@functools.cache
def words(path, name):
    """The strings of the Rust list `name` in `path`: the one place they are written."""
    m = re.search(rf"const {name}: [^=]+= &?\[(.*?)\n?\];", text(path), re.S)
    if not m:
        raise SystemExit(f"source_rules: no list {name} in {path}")
    code = "\n".join(line for line in m[1].split("\n") if not line.lstrip().startswith("//"))
    return [literal(s) for s in LITERAL.finditer(code)]


def counts(path):
    """A baseline of `<count> <file>` lines."""
    rows = (line.split(" ", 1) for line in text(path).splitlines() if line.strip() and not line.startswith("#"))
    return {f: int(n) for n, f in rows}


def moved(now, baseline, bless):
    """One line for each file whose count is not the committed one.  A count that fell is one too:
    the test wants the lower number committed."""
    base = counts(baseline)
    out = []
    for f in sorted(set(base) | set(now)):
        was, n = base.get(f, 0), now.get(f, 0)
        if n > was:
            out.append(f"{f}: {was} -> {n}")
        elif n < was:
            out.append(f"{f}: {was} -> {n}, lower: commit it with `{bless}`")
    return out


def counted(paths, hit):
    """{file: the number of its lines for which `hit` holds}."""
    got = ((f, sum(map(hit, text(f).splitlines()))) for f in paths)
    return {f: n for f, n in got if n}


# ── the rules ─────────────────────────────────────────────────────────────────────────────

GUARD = "src/file_access/guard.rs"
BLESS_FILES = "LOFT_BLESS_FILE_ACCESS=1 cargo test --lib file_access::guard"
CENSUS = "src/platform_census.rs"
BLESS_CENSUS = "LOFT_BLESS_PLATFORM_CENSUS=1 cargo test --lib platform_census"
PROCESS = "src/platform_process_guard.rs"
BLESS_PROCESS = "LOFT_BLESS_PLATFORM_PROCESS=1 cargo test --lib platform::process::guard"


def in_string(line, at):
    """Does `at` stand inside a string literal of this line?"""
    inside, i = False, 0
    while i < at:
        if line[i] == "\\" and inside:
            i += 1
        elif not inside and line.startswith("'\"'", i):
            i += 2
        elif line[i] == '"':
            inside = not inside
        i += 1
    return inside


def spelled(line, pattern):
    """The matches of `pattern` in this line's code."""
    if line.lstrip().startswith("//"):
        return 0
    return sum(not in_string(line, m.start()) for m in pattern.finditer(line))


@functools.cache
def accesses():
    return re.compile("|".join((r"(?<![A-Za-z0-9_:])" if w == "fs::" else "") + re.escape(w)
                               for w in words(GUARD, "PATTERNS")))


def line_accesses(line):
    return spelled(line, accesses()) > 0


@rule("file-access", f"{GUARD}: compiler_code_reaches_the_file_system_only_through_file_access")
def file_access():
    """The compiler reaches the file system through `file_access` alone (src/file_access/mod.rs)."""
    now = counted([f for f in files("src") if not f.startswith("src/file_access/")], line_accesses)
    return moved(now, "src/file_access/direct.baseline", BLESS_FILES)


@rule("file-access-opt-outs", f"{GUARD}: the_clippy_opt_outs_only_shrink")
def file_access_opt_outs():
    """No new file opts out of the file-access lints: reach files through `file_access`."""
    now = {f for f in files("src", "tests", "build.rs") if not f.startswith("src/file_access/")
           and re.search(r"(?m)^#!\[allow\(clippy::disallowed_methods", text(f))}
    base = {line for line in text("src/file_access/clippy_allow.baseline").splitlines()
            if line.strip() and not line.startswith("#")}
    return [f"{f}: a new opt-out" for f in sorted(now - base)] + [
        f"{f}: opts out no longer, commit it with `{BLESS_FILES}`" for f in sorted(base - now)]


@rule("processes", f"{PROCESS}: every_process_goes_through_platform_process")
def processes():
    """A process is started through `platform::process` (src/platform_process.rs)."""
    call = re.compile(r"(?<![A-Za-z0-9_])Command::new\(")
    now = {f: n for f in files("src", "tests", "build.rs") if f not in words(PROCESS, "HOME")
           and (n := sum(spelled(line, call) for line in text(f).splitlines()))}
    return moved(now, "src/platform_process_clippy_allow.baseline", BLESS_PROCESS)


@rule("harness-command", f"{PROCESS}: harness_command_stays_out_of_src")
def harness_command():
    """`harness_command` is for tests: src/ starts a process through `Spawn`."""
    call = re.compile(r"(?<![A-Za-z0-9_])harness_command\(")
    return [f"{f}:{n}: {line.strip()}" for f in files("src") if f not in words(PROCESS, "HOME")
            for n, line in enumerate(text(f).splitlines(), 1) if spelled(line, call)]


@rule("thread-locals", "tests/par_contexts.rs: no_state_is_a_thread_local")
def thread_locals():
    """No state is thread-local: make it a field of the context it describes (THREADING.md)."""
    spelling = re.compile("|".join(re.escape(w) + (r"(?![A-Za-z0-9_])" if w == "LOFT_TLS" else "")
                                   for w in words("tests/par_contexts.rs", "THREAD_LOCAL_SPELLINGS")))
    return [f"{f}:{n}: {line.strip()}" for f in files("src", ends=(".rs", ".h", ".c"))
            for n, line in enumerate(text(f).splitlines(), 1) if spelling.search(line)]


def only_in(home, *spellings):
    """The lines of src/ that hold one of `spellings`, when they are not one line of `home`."""
    found = [f"{f}:{n}: {line.strip()}" for f in files("src") for n, line in enumerate(text(f).splitlines(), 1)
             if not line.lstrip().startswith("//") and any(s in line for s in spellings)]
    return [] if len(found) == 1 and found[0].startswith(home + ":") else found or [f"nothing in {home}"]


@rule("bytecode-writer", "tests/code_base.rs: the_bytecode_is_written_only_by_its_writer")
def bytecode_writer():
    """The bytecode is written in `State::edit_code` alone (@FR-R-CodeBase)."""
    return only_in("src/state/mod.rs", "make_mut(&mut self.bytecode)", "make_mut(&mut state.bytecode)",
                   ".bytecode = ", "bytecode.as_mut_ptr()")


@rule("error-setter", "tests/dispatch_stop.rs: a_runtime_error_is_stored_only_by_its_setter")
def error_setter():
    """A runtime error is stored by `Stores::raise_runtime_error` alone (@FR-R-DispatchStop)."""
    return only_in("src/database/mod.rs", "runtime_error = Some(")


@rule("frame-push", "tests/frame_headroom.rs: a_frame_reaches_the_call_stack_only_through_push_frame")
def frame_push():
    """A frame is pushed by `State::push_frame` alone (@FR-R-FrameHeadroom)."""
    return only_in("src/state/mod.rs", "call_stack.push(")


@rule("store-type", "tests/hosted_unit.rs: the_c_runtime_reaches_a_stores_type_only_through_its_translation")
def store_type():
    """The C runtime reads a store's type through LOFT_KNOWN / LOFT_SET_KNOWN."""
    skip = re.compile(r"\s*(/\*|\*|#define LOFT_(SET_)?KNOWN)|.*LOFT_RAW_KNOWN")
    return [f"{f}:{n}: {line.strip()}" for f in files("src/c", ends=(".h",)) if f.count("/") == 2
            for n, line in enumerate(text(f).splitlines(), 1)
            if not skip.match(line) and re.search(r"(\.|->)known(?!\w)", line)]


def published_call(line):
    """A `LOFT_PUB_…` use in `line` with a call among what it is given."""
    for m in re.finditer(r"\bLOFT_PUB_[A-Z]+\(", line):
        depth, at = 1, m.end()
        while at < len(line) and depth:
            depth += {"(": 1, ")": -1}.get(line[at], 0)
            at += 1
        if re.search(r"\w\(", line[m.end():at]):
            return True
    return False


@rule("published-call", "tests/hosted_unit.rs: a_published_value_is_worked_out_before_the_lock")
def published_calls():
    """No call stands inside LOFT_PUB_SET and its siblings: they hold the lock while it runs."""
    return [f"{f}:{n}: {line.strip()}" for f in files("src/c", ends=(".h", ".rs"))
            for n, line in enumerate(text(f).splitlines(), 1)
            if not re.match(r"\s*(/\*|\*|//|#define)", line) and published_call(line)]


@functools.cache
def platform_words():
    return re.compile("|".join(re.escape(w) if '"' in w else rf"(?<![A-Za-z0-9_]){w}(?![A-Za-z0-9_])"
                               for w in words(CENSUS, "PLATFORM_WORDS")))


def line_gates(line):
    code = line.split("//")[0]
    return any(c in code for c in ("cfg(", "cfg!(", "cfg_attr(")) and bool(platform_words().search(code))


@rule("platform-gates", f"{CENSUS}: platform_gates_only_fall")
def platform_gates():
    """A difference between platforms is hidden in `platform` or `file_access`, not at a call."""
    hides = tuple(words(CENSUS, "HIDES_THE_PLATFORM"))
    now = counted([f for f in files("src", "tests") if not f.startswith(hides)], line_gates)
    return moved(now, "src/platform_census.baseline", BLESS_CENSUS)


@rule("python-utf8", f"{CENSUS}: every_python_reads_utf8")
def python_utf8():
    """Every workflow and the Makefile set PYTHONUTF8, or a script reads cp1252 on Windows."""
    out = []
    for f in files(".github/workflows", ends=(".yml",)):
        env = re.search(r"(?m)^env:\n((?:(?: .*)?\n)*)", text(f))
        if not env or not re.search(r"(?m)^\s*PYTHONUTF8: '1'\s*$", env[1]):
            out.append(f"{f}: put `PYTHONUTF8: '1'` in its top-level `env:`")
    if not re.search(r"(?m)^export PYTHONUTF8 := 1$", text("Makefile")):
        out.append("Makefile: `export PYTHONUTF8 := 1`")
    return out


def script_code(line):
    return "" if line.lstrip().startswith("#") else line.split(" #")[0]


def python_hazard(line):
    code = script_code(line)
    split = re.search(r"split\((['\"])/\1\)", code)
    if "encoding" in code:
        return bool(split)
    binary = re.search(r"(['\"])(rb|wb|ab|r\+b)\1", code)
    return bool(split or re.search(r"\.(read|write)_text\(", code)
                or re.search(r"(?<![A-Za-z0-9_.])open\(", code) and not binary)


def shell_hazard(line):
    code = script_code(line)
    return bool(re.search(r"(?<![\w.-])(flock|pgrep|pkill|xvfb-run|valgrind)(?![\w.-])", code, re.A)
                or re.search(r"(?<![\w.}-])/tmp/", code, re.A) or "sed -i" in code)


@rule("script-hazards", f"{CENSUS}: script_hazards_only_fall")
def script_hazards():
    """No script gains what fails on Windows: a text `open` without encoding, a path split on `/`,
    a Unix-only tool, a fixed temporary directory."""
    now = {**counted(files(".", ends=(".py",)), python_hazard), **counted(files(".", ends=(".sh",)), shell_hazard)}
    return moved(now, "src/platform_census_scripts.baseline", BLESS_CENSUS)


@rule("script-smoke", f"{CENSUS}: scripts_without_a_windows_smoke_only_fall")
def script_smoke():
    """Every new script has a line in scripts/windows_smoke.tsv."""
    listed = {line.split("\t")[0] for line in text("scripts/windows_smoke.tsv").splitlines()
              if line.strip() and not line.startswith("#")}
    without = [f for f in files(".", ends=(".py", ".sh")) if f not in listed]
    base = int(text("src/platform_census_smoke.baseline").split()[-1])
    out = [f"{f}: listed, and does not exist" for f in sorted(listed) if not (ROOT / f).is_file()]
    if len(without) > base:
        new = [f for f in without if subprocess.run(["git", "cat-file", "-e", f"origin/main:{f}"], cwd=ROOT,
                                                    capture_output=True).returncode]
        out.append(f"{len(without)} scripts have no line, {base} are allowed; not on main: {' '.join(new)}")
    elif len(without) < base:
        out.append(f"{len(without)} scripts have no line, lower than {base}: commit it with `{BLESS_CENSUS}`")
    return out


def uncovered_jobs(workflow):
    """The jobs without a Windows leg and without the comment that says why."""
    out, in_jobs, job, covered = [], False, None, True
    for line in workflow.splitlines() + ["end:"]:
        t = line.strip()
        indent = len(line) - len(line.lstrip())
        top = line and line[0] not in " #"
        if top or in_jobs and indent == 2 and t.endswith(":") and not t.startswith("#"):
            if job and not covered:
                out.append(job)
            job, covered = (None, True) if top else (t.rstrip(":"), False)
            in_jobs = line.rstrip() == "jobs:" if top else in_jobs
            continue
        code = t.split(" #")[0]
        covered |= (t.startswith(("# @windows-exempt:", "# @windows-leg:"))
                    or "os: windows" in code and not code.startswith("#")
                    or indent == 4 and code.startswith("uses:")
                    or code.startswith(("runs-on:", "os:", "- os:", "[", "- windows")) and "windows" in code)
    return out


@rule("ci-windows", f"{CENSUS}: ci_jobs_without_a_windows_verdict_only_fall")
def ci_windows():
    """A new job runs on Windows, or says `# @windows-exempt: <why>` under its name."""
    now = {f: len(uncovered_jobs(text(f))) for f in files(".github/workflows", ends=(".yml",))}
    return moved({f: n for f, n in now.items() if n}, "src/platform_census_ci.baseline", BLESS_CENSUS)


def uses(path):
    """The files and packages the loft file `path` names with `use`."""
    return set(re.findall(r"(?m)^(?:pub\s+)?use\s+(\w+)", text(path)))


def named_from(start, own):
    """What `start` reaches by `use`: its package's files (`own`), and the other names on the way."""
    seen, others, todo = set(), set(), [start]
    while todo:
        name = todo.pop()
        if name in own and name not in seen:
            seen.add(name)
            todo += uses(own[name])
        elif name not in own:
            others.add(name)
    return seen, others


@rule("library-files", "scripts/source_rules_test.py: test_each_rule_can_fail")
def library_files():
    """A file of a library in lib/ is named from the library's entry file, by `use`, itself or by
    way of another: a program that takes the library by its name finds no other file."""
    out = []
    for toml in files("lib", ends=("/loft.toml",)):
        home = toml.removesuffix("/loft.toml")
        entry = re.search(r'(?m)^entry\s*=\s*"(.*?)"', text(toml))
        entry = f"{home}/{entry[1]}" if entry else f"{home}/src/{Path(home).name}.loft"
        own = {Path(f).stem: f for f in files(f"{home}/src", ends=(".loft",))}
        found, given = named_from(Path(entry).stem, own)
        for name, at in re.findall(r'(?m)^(\w+)\s*=\s*\{\s*path\s*=\s*"(.*?)"', text(toml)):
            given |= {name} | {f.stem for f in (ROOT / home / at / "src").glob("*.loft")}
        for name in sorted(set(own) - found):
            # One that needs a package the library does not have is taken by its path (`--lib <dir>/src`).
            if named_from(name, own)[1] <= given:
                out.append(f"{own[name]}: {entry} does not name it, add `use {name};` there")
    return out


STARTS_BASH = re.compile(r'(?:\bCommand\s*=\s*|\[\s*)["`]bash(?=["`\s])')


@rule("bare-bash", "scripts/source_rules_test.py: test_each_rule_can_fail")
def bare_bash():
    """A test in loft starts bash by way of `shell::bash()` (lib/loft_testkit): the word `bash` names
    the one of WSL on Windows, and a test that only looks whether it starts then passes unrun."""
    return [f"{f}:{n}: {line.strip()[:120]}" for f in files("selfhost/tests", "lib", ends=(".loft",))
            for n, line in enumerate(text(f).splitlines(), 1)
            if STARTS_BASH.search(line)]


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("rules", nargs="*", metavar="RULE")
    ap.add_argument("--list", action="store_true", help="name the rules and stop")
    a = ap.parse_args(argv)
    if a.list:
        for name, (fn, test) in RULES.items():
            print(f"{name:<22} {' '.join(fn.__doc__.split())}\n{'':<22} {test}")
        return 0
    unknown = [r for r in a.rules if r not in RULES]
    if unknown:
        print(f"source_rules: no rule {', '.join(unknown)}; --list names them", file=sys.stderr)
        return 2
    red = 0
    for name in a.rules or RULES:
        fn, test = RULES[name]
        found = fn()
        if found:
            red += 1
            print(f"{name}: {' '.join(fn.__doc__.split())}")
            print("".join(f"  {line}\n" for line in found) + f"  (the test: {test})")
    return 1 if red else 0


if __name__ == "__main__":
    sys.exit(main())
