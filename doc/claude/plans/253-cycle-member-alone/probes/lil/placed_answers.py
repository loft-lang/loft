#!/usr/bin/env python3
"""Does a program free what a function of a placed library answered it?

    placed_answers.py PORT

Each program is built per file from source, edited, and built again, so the second build reads its
library from the header.  Both must print the expected lines, and the second must leave no record
at exit (LOFT_STRICT_STORES=1).

PORT is the executable of `selfhost/front/loft.loft`, with LOFT_LIL_STD_STORE and LOFT_RUNTIME_DIR
set.  A build that writes no header is VOID: nothing was placed.
"""

import argparse
import concurrent.futures
import os
import pathlib
import subprocess
import sys
import tempfile

ROW = "pub struct Row { pub key: text, pub n: integer }\n"
PROGRAMS = {
    "a parameter or a new record": (
        ROW + 'pub fn pick(a: Row, c: boolean) -> Row { if c { a } else { Row { key: "new", n: 9 } } }\n',
        """use q;
fn go(i: integer) -> text { r = q::Row { key: "k{i}", n: i }; x = q::pick(r, i % 2 == 0); x.n += 100; y = q::pick(r, true); "{r} {x} {y}" }
fn main() { for i in 0..3 { println(go(i)); } }
""",
        [
            '{key:"k0",n:0} {key:"k0",n:100} {key:"k0",n:0}',
            '{key:"k1",n:1} {key:"new",n:109} {key:"k1",n:1}',
            '{key:"k2",n:2} {key:"k2",n:102} {key:"k2",n:2}',
        ],
    ),
    "an element returned from a loop": (
        ROW + "pub fn first(v: vector<Row>, d: Row) -> Row { for e in v { if e.n > 1 { return e; } } d }\n",
        """use q;
fn main() { for i in 0..3 { v = [q::Row { key: "a", n: i }]; d = q::Row { key: "d", n: 50 }; x = q::first(v, d); x.n += 7; println("{x} {v} {d}"); } }
""",
        [
            '{key:"d",n:57} [{key:"a",n:0}] {key:"d",n:50}',
            '{key:"d",n:57} [{key:"a",n:1}] {key:"d",n:50}',
            '{key:"a",n:9} [{key:"a",n:2}] {key:"d",n:50}',
        ],
    ),
    "a parameter or a new vector": (
        "pub fn some(v: vector<integer>, c: boolean) -> vector<integer> { if c { v } else { [1, 2] } }\n",
        """use q;
fn main() { for i in 0..3 { a = [i, 5]; b = q::some(a, i == 1); b += [9]; println("{a} {b}"); } }
""",
        ["[0,5] [1,2,9]", "[1,5] [1,5,9]", "[2,5] [1,2,9]"],
    ),
}


def check(port, name):
    library, program, expected = PROGRAMS[name]
    with tempfile.TemporaryDirectory() as tmp:
        home = pathlib.Path(tmp)
        (home / "lib").mkdir()
        (home / "lib" / "q.loft").write_text(library, encoding="utf-8")
        env = {**os.environ, "PWD": tmp, "LOFT_SELF_EXE": port, "LOFT_STRICT_STORES": "1"}
        for turn, text in (("from source", program), ("from the header", program + "// edited\n")):
            (home / "main.loft").write_text(text, encoding="utf-8")
            got = subprocess.run(
                [port, "--native", "--lib", "lib", "main.loft"],
                cwd=tmp, env=env, capture_output=True, text=True, timeout=300,
            )
            if got.returncode != 0 or got.stdout.splitlines() != expected:
                return f"{turn}: exit {got.returncode}\n{got.stdout}{got.stderr[-600:]}"
            if not list(home.glob(".loft/per-file/*/hdr/q.hdr.keys")):
                return "VOID: no header was written, so nothing is placed"
    return ""


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("port", help="the executable of selfhost/front/loft.loft")
    port = os.path.abspath(parser.parse_args().port)
    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        answers = list(pool.map(lambda name: check(port, name), PROGRAMS))
    for name, wrong in zip(PROGRAMS, answers):
        print(f"FAIL {name}: {wrong}" if wrong else f"ok   {name}")
    return 1 if any(answers) else 0


if __name__ == "__main__":
    sys.exit(main())
