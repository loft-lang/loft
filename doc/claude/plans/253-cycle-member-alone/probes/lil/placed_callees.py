#!/usr/bin/env python3
"""Does a caller read a function placed from its header as it reads the function's body?

    placed_callees.py EXE [NAME…]

The programs are those of @PLN246's `probes/per-file/`, where a caller that took the placed
function for a native answered wrong or accepted what the rules refuse.  Each is built per file by
EXE from a main the rules accept, so its library's header is written, and then built again with the
main under test, which reads the library from that header.  The second build must print the
expected answer, or refuse the program with the expected message.

EXE is a Rust `loft`, or the executable of `selfhost/front/loft.loft` with LOFT_LIL_STD_STORE and
LOFT_RUNTIME_DIR set.  A build that writes no header is VOID: nothing was placed.
"""

import argparse
import concurrent.futures
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent
PROGRAMS = HERE.parents[2] / "246-port-rule-citations" / "probes" / "per-file"

# Name: the main that writes the headers, the main under test, its answer, a refusal's words.
CASES = {
    "capture_takeover": ("main.loft", "main.loft", "107", ""),
    "parser_closure_flow": ("hmain.loft", "main.loft", "", "cannot be passed to"),
    "parser_compound_place": ("hmain.loft", "main.loft", "", "writes `s` with `+=`"),
    "parser_length_locals": ("main.loft", "main.loft", "-1967 -1989", ""),
    "parser_walk_position": ("main.loft", "main.loft", "126 [5]", ""),
    "scopes_disturbance": ("main.loft", "main.loft", "3 3 30 2", ""),
    "scopes_handles": ("main.loft", "main.loft", "100 3 4 | 965 9000", ""),
    "scopes_link_reaim": ("main_ok.loft", "main_real.loft", "", "would remove from `v`"),
    "use_analysis": ("main.loft", "main.loft", "3 3 60 30", ""),
}


def check(exe, name):
    first, second, answer, refusal = CASES[name]
    with tempfile.TemporaryDirectory(prefix="placed-callees-") as tmp:
        home = pathlib.Path(os.path.realpath(tmp))
        for f in (PROGRAMS / name).glob("*.loft"):
            if not f.name.startswith(("main", "hmain")):
                shutil.copy(f, home)
        env = {**os.environ, "PWD": str(home), "LOFT_PER_FILE": "1", "LOFT_STRICT_STORES": "1"}

        def build(source, more=""):
            text = (PROGRAMS / name / source).read_text(encoding="utf-8")
            (home / "main.loft").write_text(text + more, encoding="utf-8")
            return subprocess.run([exe, "--native", "main.loft"], cwd=home, env=env,
                                  capture_output=True, text=True, timeout=300, check=False)

        got = build(first)
        if got.returncode != 0:
            return f"VOID: the main that writes the headers: exit {got.returncode}\n{got.stderr[-600:]}"
        if not list(home.glob(".loft/per-file/*/hdr/*.hdr.keys")):
            return "VOID: no header was written, so nothing is placed"
        got = build(second, "// edited\n")
    said = got.stdout + got.stderr
    if refusal:
        if got.returncode != 0 and refusal in said:
            return ""
        return f"accepted, or refused another way: exit {got.returncode}\n{said[-600:]}"
    if got.returncode == 0 and got.stdout.strip() == answer and "freed" not in got.stderr:
        return ""
    return f"expected {answer}, exit {got.returncode}\n{said[-600:]}"


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("exe")
    parser.add_argument("names", nargs="*", choices=[*CASES, []], help="only these programs")
    o = parser.parse_args()
    names = o.names or list(CASES)
    exe = os.path.abspath(o.exe)
    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        answers = list(pool.map(lambda name: check(exe, name), names))
    for name, wrong in zip(names, answers):
        print(f"FAIL {name}: {wrong}" if wrong else f"ok   {name}")
    return 1 if any(answers) else 0


if __name__ == "__main__":
    sys.exit(main())
