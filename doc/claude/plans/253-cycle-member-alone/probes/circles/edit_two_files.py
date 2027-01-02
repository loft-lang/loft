#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Edit one file of the circle over two files, and compare the build that follows with a whole build.

    python3 edit_two_files.py path/to/loft

Each edit starts from the unedited program with every unit kept.  Then one file is edited and the program is built again,
once with the kept units and once from nothing.  Both have to give the same exit code and the same words.  The edits:

  opens     `back` no longer calls `go`: the circle is gone
  closes    the way back: the circle is there again
  replaces  `back` may replace the list that is walked
"""
import argparse, concurrent.futures, os, pathlib, shutil, subprocess, sys, tempfile

HERE = pathlib.Path(__file__).resolve().parent
BODY = "{ circ_a::go(e, n) }"
OPEN = BODY.replace("circ_a::go(e, n)", "n")
REPLACE = BODY.replace("circ_a::go(e, n)", "if n > 90 { e.ds = []; } circ_a::go(e, n)")
EDITS = [("opens", BODY, OPEN), ("closes", OPEN, BODY), ("replaces", BODY, REPLACE)]


def build(loft, top, state, whole):
    """The exit code, what is printed without the folder's own name, and why the files were not built apart."""
    env = dict(os.environ, LOFT_TIMEOUT="50", LOFT_TOOL_CACHE=str(state), LOFT_NO_WARNINGS="1",
               LOFT_TRACE_PER_FILE="1")
    if whole:
        env["LOFT_PER_FILE"] = "0"
    r = subprocess.run([loft, "--native", "--lib", "two-files", "circle-over-two-files.loft"], cwd=top, env=env,
                       capture_output=True, text=True, encoding="utf-8")
    lines = (r.stdout + r.stderr).replace(str(top), "").strip().splitlines()
    refused = [x for x in lines if "does not carry this program yet" in x]
    return (r.returncode, "\n".join(x for x in lines if not x.startswith("per-file: "))), refused


def run(loft, tmp, name, before, after):
    """The answers of the first build, and after the edit of the build with kept units and of the whole build."""
    top = pathlib.Path(tmp, name)
    shutil.copytree(HERE / "two-files", top / "two-files")
    shutil.copy(HERE / "circle-over-two-files.loft", top)
    half = top / "two-files" / "circ_b.loft"
    text = half.read_text(encoding="utf-8")
    if text.count(BODY) != 1:
        sys.exit("circ_b.loft no longer has the body this script edits")
    half.write_text(text.replace(BODY, before), encoding="utf-8")
    first, _ = build(loft, top, top / "kept", False)
    half.write_text(text.replace(BODY, after), encoding="utf-8")
    kept, refused = build(loft, top, top / "kept", False)
    return first, kept, refused, build(loft, top, top / "new", True)[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("loft", help="the loft to run")
    loft = os.path.abspath(parser.parse_args().loft)
    bad = 0
    with tempfile.TemporaryDirectory() as tmp, concurrent.futures.ThreadPoolExecutor(3) as pool:
        for (name, *_), (first, kept, refused, whole) in zip(EDITS, pool.map(lambda e: run(loft, tmp, *e), EDITS)):
            same = kept == whole
            bad += not same
            print(f"{name}: {first[1].splitlines()[:1]} becomes {whole[1].splitlines()[:1]}, {'same' if same else 'DIFFERS'}")
            for line in refused:
                print(f"  not built apart, so this compares two whole builds: {line}")
            if not same:
                print(f"  kept units: {kept}\n  whole: {whole}")
    sys.exit(bad != 0)


if __name__ == "__main__":
    main()
