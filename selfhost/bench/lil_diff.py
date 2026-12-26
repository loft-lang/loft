#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Every debug output of one program, from the Rust implementation and from loft in loft, compared.

    python3 selfhost/bench/lil_diff.py PROG.loft            # the summary and the first difference
    python3 selfhost/bench/lil_diff.py PROG.loft --show LOFT_STATE_TRACE   # one channel's diff
    make lil-diff P=PROG.loft [ARGS="--native --fn n_main"]

A CHANNEL is one debug output: a `LOFT_*` switch one of the two implementations reads (its
trace, dump or report), plus the program's own output and diagnostics.  Each channel runs on
both sides with the switch set and the same environment `lil_check.py` uses, and what the switch
ADDED to the run (the lines past the run without it, and the file a path-valued switch writes)
is compared.  The channels are listed in pipeline order — front end, scope, rewrites, bytecode,
run, C — and the first one that differs is where the two implementations part: read that one
first (DEBUG_LOFT_IN_LOFT.md).

The switches are found in the sources each run (`src/**/*.rs` for Rust; `selfhost/src`,
`lib/loft_*/src` for loft in loft), so a new trace is a channel the day it is written.  A switch
only one side reads is a channel with NO TWIN.  The score is the lines that differ plus the lines
with no twin: the parity work drives it down.
"""

import argparse
import concurrent.futures as cf
import difflib
import os
import re
import shutil
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)

import lil_check  # noqa: E402
import scratch  # noqa: E402
import verdict_cache  # noqa: E402

# A debug OUTPUT switch, as opposed to a behaviour switch (`LOFT_NO_*`, a limit, a mode).
SWITCH_RE = re.compile(
    r'"(LOFT_(?:TRACE(?:_[A-Z0-9_]+)?|LOG|DUMP(?:_[A-Z0-9_]+)?|STATE_TRACE(?:_[A-Z0-9_]+)?'
    r'|REPORT_[A-Z0-9_]+|VAR_TABLE|SLOT_LOG|EXPLAIN(?:_[A-Z0-9_]+)?|STORE_EXPLAIN(?:_[A-Z0-9_]+)?'
    r'|STORE_TRACE|FILL_TRACE|TEST_BASE_REPORT|IR|IR_CHECK|STORES))"')

# The value a switch takes when it is not a plain flag (`1`): `{out}` is a file the trace is
# written to, `{fn}` a function-name filter (`--fn`); a list makes one channel per value.
VALUES = {
    "LOFT_LOG": ["full", "static", "minimal"],
    "LOFT_VAR_TABLE": ["{fn}"],
    "LOFT_TRACE_VARFLAGS": ["{fn}"],
    "LOFT_TRACE_BIND": ["{out}"],
    "LOFT_TRACE_BYTECODE": ["{out}"],
    "LOFT_TRACE_BYTECODE_RAW": ["{out}"],
    "LOFT_TRACE_ASSERTS": ["{out}"],
    "LOFT_TRACE_ROWS": ["1", "all"],
}

# Switches that are not about compiling and running a program, so have no place in a comparison.
NOT_COMPARED = {
    "LOFT_DEBUG_TOKEN": "the engine host's debug channel",
    "LOFT_DEBUG_CONTROL": "the live-reload dispatch",
    "LOFT_TRACE_WARM": "the startup cache",
    "LOFT_DUMP_SNAPSHOT": "a debugger snapshot file",
    "LOFT_IR": "the program cache's key",
    "LOFT_TRACE_HOST_STORE": "the engine host's stores",
}

LAYERS = ["front", "scope", "rewrite", "image", "bytecode", "run", "c", "other"]

# The reports `selfhost/compare/reports.loft` prints of a program image.  Each side's own image
# (`loft --emit-image`, `run_front --emit-image`) is read by the SAME printer, so a difference
# is one the two pipelines made, never one of two printers.
IMAGE_REPORTS = ["ir", "types", "slots", "ownership", "schema", "ctable"]

RUST_LAYER = [
    (r"^src/(lexer\.rs|parser/|diagnostics|lint)", "front"),
    (r"^src/(scopes|variables/|typedef\.rs|lifetime|store_check|database/types)", "scope"),
    (r"^src/(opt/|ir|bind_lowering|hoist|walks|.*lowering|leaf_inline|forward_walk|value_record"
     r"|single_use|discharge_into|wrapper_inline|use_analysis)", "rewrite"),
    (r"^src/(compile\.rs|state/codegen)", "bytecode"),
    (r"^src/(state/|fill\.rs|store\.rs|database/|keys\.rs|trace\.rs|hash\.rs|log_config)", "run"),
    (r"^src/(c/|c_|native)", "c"),
]
LIL_LAYER = [
    (r"^selfhost/src/(el|lex|parse|post_scope_lints|diag)", "front"),
    (r"^selfhost/src/(scope|store_records)", "scope"),
    (r"^(selfhost/src/ir_|lib/loft_ir/)", "rewrite"),
    (r"^lib/loft_bgen/", "bytecode"),
    (r"^selfhost/src/(lil_|fill|vm|debug_log)", "run"),
    (r"^lib/loft_cgen/", "c"),
]

ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")
HEX_RE = re.compile(r"0x[0-9a-fA-F]+")
TIME_RE = re.compile(r"\b\d+(?:\.\d+)?\s?(?:ms|µs|us|ns|s)\b")
WRITES_FILES_RE = re.compile(r"\b(file|delete|mkdir|mkdir_all|move|copy_file)\s*\(")


def layer_of(path, table):
    for pat, layer in table:
        if re.search(pat, path):
            return layer
    return "other"


# A switch whose doc names its value a file (`LOFT_TRACE_TOKENS=<file>`): run with `1`, from the
# tree, it would write a file named `1` there, so it is pointed at the run's own `{out}`.
FILE_SWITCH_RE = re.compile(r"\b(LOFT_[A-Z0-9_]+)=<(?:file|path)>")
FILE_SWITCHES = set()


def scan(dirs, ext):
    """switch -> first file that reads it, over every `ext` file under `dirs`; a switch whose doc
    there takes a file is added to `FILE_SWITCHES`."""
    found = {}
    for d in dirs:
        for dp, dns, fns in os.walk(os.path.join(ROOT, d)):
            dns[:] = [n for n in dns if n not in ("target", "tests")]
            for fn in sorted(fns):
                if not fn.endswith(ext):
                    continue
                p = os.path.join(dp, fn)
                with open(p, encoding="utf-8", errors="replace") as fh:
                    text = fh.read()
                for m in SWITCH_RE.finditer(text):
                    found.setdefault(m.group(1), os.path.relpath(p, ROOT).replace(os.sep, "/"))
                FILE_SWITCHES.update(FILE_SWITCH_RE.findall(text))
    return found


def channels():
    """Every channel: (name, switch, value, layer, rust reads it, lil reads it)."""
    rust = scan(["src"], ".rs")
    lil = scan(["selfhost/src", "lib/loft_ir/src", "lib/loft_bgen/src", "lib/loft_cgen/src",
                "lib/loft_syntax/src", "lib/loft_testkit/src"], ".loft")
    out = []
    for sw in sorted(set(rust) | set(lil)):
        if sw in NOT_COMPARED:
            continue
        # The port's file names its pipeline stage more uniformly than the Rust one does.
        layer = layer_of(lil[sw], LIL_LAYER) if sw in lil else "other"
        if layer == "other" and sw in rust:
            layer = layer_of(rust[sw], RUST_LAYER)
        for v in VALUES.get(sw, ["{out}"] if sw in FILE_SWITCHES else ["1"]):
            name = sw if v in ("1", "{out}", "{fn}") else f"{sw}={v}"
            out.append((name, sw, v, layer, sw in rust, sw in lil))
    return out


def first_fn(src):
    """The function a name-filtered switch is pointed at when `--fn` is not given."""
    if re.search(r"^\s*(pub\s+)?fn\s+main\s*\(", src, re.M):
        return "n_main"
    m = re.search(r"#test[^\n]*\n\s*(?:pub\s+)?fn\s+(\w+)", src)
    return f"n_{m.group(1)}" if m else "n_main"


class Sides:
    """The command each implementation runs a program with, as `lil_check.py` runs it."""

    def __init__(self, loft, prog, native, tmp, env):
        self.loft, self.prog, self.native, self.tmp = loft, prog, native, tmp
        with open(prog, encoding="utf-8", errors="replace") as fh:
            self.src = fh.read()
        self.is_script = lil_check.SCRIPT_ANN.search(self.src) is not None
        self.env = lil_check._cell_env_for(self.src, env)
        tools = os.path.join(tmp, "tools")
        os.makedirs(tools, exist_ok=True)
        self.runner = lil_check.build_runner(loft, None, env)
        self.std = os.path.join(tools, "std.store")
        if not verdict_cache.ensure_std_store(ROOT, loft, {**env, "LOFT_NO_TEXT_BORROW": "1"}, self.std):
            sys.exit("lil_diff: the standard library image was not written")
        self.reports = scratch.cached_tool(
            ROOT, loft, os.path.join(ROOT, "selfhost", "compare", "reports.loft"), env,
            libs=scratch.selfhost_lib_dirs(ROOT), timeout=3600, out=None)
        self.cli_env = {"LOFT_LIL_STD_STORE": self.std}
        if native:
            cgen = lil_check.build_cgen(loft, None, env)
            self.cli_env = {"LOFT_LIL_RUNNER": self.runner, "LOFT_LIL_CGEN": cgen,
                            "LOFT_LIL_STD_STORE": self.std, "LOFT_HOST_BIN": loft}

    def cmd(self, side, layer):
        native = self.native and layer == "c"
        if side == "rust":
            mode = ["--native"] if native else []
            return [self.loft] + mode + (["--interpret"] if self.is_script and not native else
                                         [] if self.is_script else ["--tests"]) + [self.prog]
        if native:
            return [sys.executable, os.path.join(HERE, "lil_loft.py"), "--native"] + \
                ([] if self.is_script else ["--tests"]) + [self.prog]
        if self.is_script:
            return [self.runner, "--tests", self.std, self.prog]
        return [self.runner, "--tests", self.prog]

    def images(self, timeout, stdlib=False):
        """Each side's image of the program, and every report of it: report -> side -> text."""
        got = {k: {} for k in IMAGE_REPORTS}
        for side in ("rust", "lil"):
            img = os.path.join(self.tmp, f"{side}.store")
            cmd = [self.loft, "--emit-image", img, self.prog] if side == "rust" else \
                [self.runner, "--emit-image", img, self.prog, self.std]
            rc, _, err = lil_check._proc(cmd, self.env, timeout, cwd=ROOT)
            for k in IMAGE_REPORTS:
                if rc != 0 or not os.path.isfile(img):
                    got[k][side] = None
                    continue
                renv = {**self.env, "LOFT_REPORT_STDLIB": "1"} if stdlib else self.env
                rc2, out, err2 = lil_check._proc([self.reports, k, img], renv, timeout, cwd=ROOT)
                got[k][side] = out if rc2 == 0 else None
        return got

    def run(self, side, layer, switch, value, fn, timeout):
        rd = tempfile.mkdtemp(prefix=f"{side}-", dir=self.tmp)
        out_file = os.path.join(rd, "trace.out")
        env = {**self.env, **(self.cli_env if side == "lil" else {}), "TMPDIR": rd}
        if switch:
            env[switch] = value.replace("{out}", out_file).replace("{fn}", fn)
        rc, out, err = lil_check._proc(self.cmd(side, layer), env, timeout, cwd=ROOT)
        written = ""
        if os.path.isfile(out_file):
            with open(out_file, encoding="utf-8", errors="replace") as fh:
                written = fh.read()
        return rc, out, err, written, rd


def norm(text, subs):
    lines = []
    for ln in text.splitlines():
        ln = ANSI_RE.sub("", ln)
        for k, v in subs:
            ln = ln.replace(k, v)
        lines.append(TIME_RE.sub("<t>", HEX_RE.sub("0x_", ln)).rstrip())
    return lines


def minus(lines, base):
    """`lines` with each line of `base` taken out once: what a switch added to the run."""
    left = {}
    for b in base:
        left[b] = left.get(b, 0) + 1
    out = []
    for ln in lines:
        if left.get(ln, 0) > 0:
            left[ln] -= 1
        else:
            out.append(ln)
    return out


def diff_lines(a, b):
    return [d for d in difflib.unified_diff(a, b, "rust", "lil", lineterm="", n=1)
            if not d.startswith(("---", "+++"))]


def count(d):
    return sum(1 for x in d if x[:1] in "+-")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("prog")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--fn", help="the function a name-filtered switch shows (default: main, or the first test)")
    ap.add_argument("--stdlib", action="store_true",
                    help="the image reports list the standard library's functions too")
    ap.add_argument("--native", action="store_true", help="also the C layer, through both C writers")
    ap.add_argument("--channels", help="only the channels whose name matches this regex")
    ap.add_argument("--show", help="print the whole diff of the channels whose name matches this regex")
    ap.add_argument("--all", action="store_true", help="list the channels that agree or stay silent too")
    ap.add_argument("--jobs", type=int, default=6)
    ap.add_argument("--timeout", type=int, default=300)
    ap.add_argument("--keep", help="write each side's output per channel under this directory")
    ap.add_argument("--tsv", help="write one row per channel to this file")
    ap.add_argument("--any-loft", action="store_true",
                    help="compare with a loft binary that is not this tree's current build")
    scratch.add_tools_flag(ap)
    scratch.allow_offered_loft()
    o = ap.parse_args()
    why = scratch.loft_not_of_tree(ROOT, o.loft)
    if why and not o.any_loft:
        sys.exit(f"lil_diff: {why}.  The Rust side would not be this tree's (--any-loft to compare anyway).")

    prog = os.path.abspath(o.prog)
    if not os.path.isfile(prog):
        sys.exit(f"lil_diff: no program at {o.prog}")
    loft = os.path.abspath(o.loft)
    tmp = tempfile.mkdtemp(prefix="lil-diff-")
    try:
        env = scratch.shared_native_env(ROOT, loft, {**os.environ, "LOFT_NO_WARNINGS": "1"})
        sides = Sides(loft, prog, o.native, tmp, env)
        fn = o.fn or first_fn(sides.src)
        chans = [c for c in channels() if o.native or c[3] != "c"]
        if o.channels:
            chans = [c for c in chans if re.search(o.channels, c[0])]
        # A program that writes files under the checkout cannot run beside itself.
        jobs = 1 if WRITES_FILES_RE.search(sides.src) else max(1, o.jobs)
        subs = [(tmp, "<tmp>"), (ROOT, "<root>"), (os.path.expanduser("~"), "<home>")]

        layers_run = sorted({c[3] for c in chans} | {"front", "run"}, key=LAYERS.index)
        base = {}
        with cf.ThreadPoolExecutor(jobs) as ex:
            futs = {(side, lay): ex.submit(sides.run, side, lay, None, "", fn, o.timeout)
                    for side in ("rust", "lil") for lay in layers_run}
            for k, f in futs.items():
                rc, out, err, _, rd = f.result()
                s = subs + [(rd, "<run>")]
                base[k] = (norm(out, s), norm(err, s))

        rows = []

        def one(c):
            name, sw, val, layer, in_rust, in_lil = c
            got = {}
            for side in ("rust", "lil"):
                rc, out, err, written, rd = sides.run(side, layer, sw, val, fn, o.timeout)
                s = subs + [(rd, "<run>")]
                bo, be = base[(side, layer)]
                got[side] = minus(norm(out, s), bo) + minus(norm(err, s), be) + norm(written, s)
            return c, got

        with cf.ThreadPoolExecutor(jobs) as ex:
            results = list(ex.map(one, chans))

        # The image reports: no side that wrote no image is compared, it is named.
        for k, by_side in sides.images(o.timeout, o.stdlib).items():
            if by_side["rust"] is None or by_side["lil"] is None:
                missing = [sd for sd in ("rust", "lil") if by_side[sd] is None]
                print(f"lil_diff: image:{k} not compared — no image or report from {', '.join(missing)}",
                      file=sys.stderr)
                continue
            results.append(((f"image:{k}", "", "", "image", True, True),
                            {sd: norm(by_side[sd], subs) for sd in ("rust", "lil")}))

        # The program's own output and diagnostics are channels too.
        for name, idx, layer in (("diagnostics", 1, "front"), ("output", 0, "run")):
            results.append(((name, "", "", layer, True, True),
                            {side: base[(side, "run")][idx] for side in ("rust", "lil")}))

        for (name, sw, val, layer, in_rust, in_lil), got in results:
            r, l = got["rust"], got["lil"]
            d = diff_lines(r, l)
            if not r and not l:
                status = "silent"
            elif r == l:
                status = "agree"
            elif r and not l and not in_lil:
                status = "no twin"
            elif l and not r and not in_rust:
                status = "no rust"
            else:
                status = "differ"
            rows.append({"name": name, "layer": layer, "rust": len(r), "lil": len(l),
                         "diff": count(d) if status in ("differ", "agree") else len(r) + len(l),
                         "status": status, "d": d, "r": r, "l": l})
            if o.keep:
                os.makedirs(o.keep, exist_ok=True)
                for side, lines in got.items():
                    with open(os.path.join(o.keep, f"{name}.{side}.txt"), "w", encoding="utf-8") as fh:
                        fh.write("\n".join(lines) + "\n")

        rows.sort(key=lambda x: (LAYERS.index(x["layer"]), x["status"] != "differ", -x["diff"], x["name"]))
        by = {s: [x for x in rows if x["status"] == s] for s in ("differ", "no twin", "no rust", "agree", "silent")}
        score = sum(x["diff"] for x in rows if x["status"] in ("differ", "no twin", "no rust"))
        rel = os.path.relpath(prog, ROOT).replace(os.sep, "/")
        print(f"lil_diff {rel} — score {score}")
        print(f"  differ    {len(by['differ']):4} channels, {sum(x['diff'] for x in by['differ'])} lines")
        print(f"  no twin   {len(by['no twin']):4} channels, {sum(x['diff'] for x in by['no twin'])} lines"
              "  (Rust prints them; loft in loft reads no such switch)")
        if by["no rust"]:
            print(f"  no rust   {len(by['no rust']):4} channels, {sum(x['diff'] for x in by['no rust'])} lines"
                  "  (only loft in loft prints them)")
        print(f"  agree     {len(by['agree']):4} channels")
        print(f"  silent    {len(by['silent']):4} channels  (this program does not reach them)")
        print()
        print(f"  {'layer':9} {'channel':34} {'rust':>6} {'lil':>6} {'diff':>6}  status")
        for x in rows:
            if x["status"] in ("agree", "silent") and not o.all:
                continue
            print(f"  {x['layer']:9} {x['name']:34} {x['rust']:6} {x['lil']:6} {x['diff']:6}  {x['status']}")

        shown = [x for x in rows if o.show and re.search(o.show, x["name"])]
        symptom = [x for x in rows if x["name"] in ("diagnostics", "output") and x["status"] != "agree"]
        if symptom and not o.show:
            print("\nwhat the run answered differently (the symptom):")
            for x in symptom:
                for ln in x["d"][:12]:
                    print(f"  {x['name']}: {ln}")
        if not o.show:
            first = next((x for x in rows if x["status"] == "differ"), None)
            if first:
                print(f"\nthe first difference, in the earliest layer: {first['name']} ({first['layer']})")
                for ln in first["d"][:40]:
                    print("  " + ln)
                if len(first["d"]) > 40:
                    print(f"  … {len(first['d']) - 40} more lines: --show '^{re.escape(first['name'])}$'")
        for x in shown:
            print(f"\n== {x['name']} ({x['layer']}, {x['status']})")
            lines = x["d"] if x["status"] in ("differ", "agree") else \
                [f"- {ln}" for ln in x["r"]] + [f"+ {ln}" for ln in x["l"]]
            for ln in lines:
                print("  " + ln)

        if o.tsv:
            with open(o.tsv, "w", encoding="utf-8") as fh:
                fh.write("layer\tchannel\trust\tlil\tdiff\tstatus\n")
                for x in rows:
                    fh.write(f"{x['layer']}\t{x['name']}\t{x['rust']}\t{x['lil']}\t{x['diff']}\t{x['status']}\n")
        return 0
    finally:
        if not os.environ.get("LOFT_KEEP_TMP"):
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
