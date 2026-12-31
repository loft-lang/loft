#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Every corpus program with an optimisation on and with it off: a difference is a defect.

    scripts/switch_ab.py LOFT_NO_LAZY_BUFFER                  # tests/scripts and the language suite
    scripts/switch_ab.py LOFT_NO_A LOFT_NO_B                  # two runs against one normal side
    scripts/switch_ab.py LOFT_NO_A+LOFT_NO_B                  # one run with both off
    scripts/switch_ab.py $(scripts/switch_kinds.py changed)   # what the gate's weekly run asks
    scripts/switch_ab.py LOFT_NO_X --consumer DIR             # and a consumer package's suite
    scripts/switch_ab.py LOFT_NO_X --only '1647-*' --loft BIN --loft-args '--path DIR/'

An optimisation the parser, the scope pass or the runtime applies gives the interpreter and
native the SAME answer, right or wrong, so their agreement proves nothing, and LOFT_STRICT_STORES
and LOFT_POISON catch a leak or a double free, not a stale value.  The switch is the only second
answer, and @C122 makes it a complete one: a rewrite is free exactly where its conditions hold,
so wherever the output moves with the switch, it changed a meaning (formal/rewrites.md,
(R-Switch)'s both-backend clause).

The normal side runs once, whatever the number of switches.  Where a run has several switches off
and a program differs, the program is asked again with each of them alone, and the report names
the one that moves it, or says that only the combination does.

Per program:
  DEFECT    the output moves with the switch
  NOISE     two normal runs differ, or a difference does not come back when asked again: the
            program is not checked, a finding to remove, which does not make the run red
  TIMEOUT   cut off by the watchdog at a point that depends on the load: not compared
  OBSERVED  the program measures what the switch changes (a table's size in bytes) and says so
            in its header with `// @observes: LOFT_NO_<REWRITE>`, or `scripts/switch_texts.tsv`
            lists the program with both texts and the rule that decides
  CAUGHT    the switch belongs to a CURE and the program says `// @catches: LOFT_NO_<CURE>` or
            `// @caught-by: LOFT_NO_<CURE>`: the off form is the defect, so its output
            must move
  VACUOUS   such a program whose output does not move: it stopped seeing the defect

A program that catches a cure's defect runs with the store checks armed on both sides, so a
restored early release or leak shows where no value moves; one with tests and no `main` runs its
tests as well, since a run executes `main` alone.  `// @catches:` lines are held in every PR by
`scripts/catches_records.py`; here they are read for a cure's switch given by hand.

The comparison is of SEMANTICS ((R-Escape)): an `advice[avoidable-copy]` block with the count it
feeds, a store dump's `bc:N`, a panic's thread id, and the clock in a name a program made up for
its own file are removed from both sides.  Every other diagnostic is a meaning.

A consumer package runs in a fresh copy of its directory beside links to its siblings, so nothing
is written into it and no run reads a file another left behind.

Exit 1 when a defect is found.
"""
import argparse
import concurrent.futures
import difflib
import fnmatch
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile

import switch_kinds

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ARMED = ("LOFT_POISON", "LOFT_STRICT_STORES", "LOFT_LEAK_CHECK")
CUT_OFF = "[timeout] deadline reached"
# The clock in milliseconds and a tick count, as a program names a file of its own.
OWN_NAME = re.compile(r"\b1\d{12}([-_])\d+")


def semantic(text, tmp):
    out, skip = [], False
    for line in text.split("\n"):
        if line.startswith("advice[avoidable-copy]"):
            skip = True
            continue
        if skip:
            skip = line != ""
            continue
        if re.match(r"note: \d+ diagnostics? above suggests? ", line):
            continue
        line = re.sub(r" bc:\d+", " bc:_", line)
        line = re.sub(r"thread .[^ ]*. \(\d+\)", "thread _", line)
        line = OWN_NAME.sub(r"#\1#", line)
        line = re.sub(re.escape(tmp) + r"[^ \t`\"'\]]*",
                      lambda m: "$TMP/" + re.sub(r"\d+", "#", m[0][len(tmp):]), line)
        out.append(line)
    return out


# The two header words by which a program says that it catches a cure's defect.
CAUGHT = "(?:catches|caught-by)"


def names(text, word, switch):
    """Does the header say `// @<word>: <switch>`?  A line joining several with `+` names none of
    them alone."""
    return re.search(rf"^// @{word}: (?:.*\s)?{switch}(?![+A-Z0-9_])", text, re.M) is not None


def run(loft, file, text, off=(), armed=False, args=(), backend="--interpret", timeout=300):
    """The output of one program with the switches of `off` set, the store checks on where `armed`."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("LOFT_NO_") and k not in ARMED}
    env.update({s: "1" for s in off}, LOFT_TIMEOUT=str(timeout))
    if armed:
        env.update({k: "1" for k in ARMED})
    m = re.search(r"^// @ARGS: *(.*)", text, re.M)
    runs = [m[1].split() if m else []]
    if armed and not re.search(r"^fn main\b", text, re.M) and re.search(r"^fn test", text, re.M):
        runs.append(["--tests"])
    out = ""
    for extra in runs:
        try:
            done = subprocess.run([loft, *args, backend, *extra, file], cwd=HERE, env=env, stdin=subprocess.DEVNULL,
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout + 60)
            out += done.stdout.decode("utf-8", "replace") + f"\nexit={done.returncode}\n"
        except subprocess.TimeoutExpired:
            out += CUT_OFF + "\n"
    return out


def temporary():
    return os.path.join(os.environ.get("TMPDIR", "/tmp").rstrip("/"), "")


class Corpus:
    def __init__(self, a, scratch):
        self.loft, self.args, self.jobs, self.timeout = a.loft, shlex.split(a.loft_args), a.jobs, a.timeout
        self.scratch = scratch
        self.tmp = temporary()
        listed = subprocess.run([os.path.join(HERE, "scripts", "corpus_files.sh"), "--no-docs"],
                                stdout=subprocess.PIPE, text=True, check=True).stdout.split("\n")
        only = (a.only or "*").removesuffix(".loft") + ".loft"
        self.files = [f for f in listed if fnmatch.fnmatch(os.path.basename(f), only)]
        if not self.files:
            sys.exit("switch_ab: no program to run")
        self.text = {}
        for f in self.files:
            with open(os.path.join(HERE, f), encoding="utf-8", errors="replace") as fh:
                self.text[f] = fh.read()
        self.normal = {}
        self.known = switch_kinds.texts()

    def run(self, file, off=(), armed=False):
        return run(self.loft, file, self.text[file], off, armed, self.args, timeout=self.timeout)

    def side(self, off=()):
        """{program: output} of the whole corpus."""
        with concurrent.futures.ThreadPoolExecutor(self.jobs) as pool:
            return dict(zip(self.files, pool.map(lambda f: self.run(f, off), self.files)))

    def same(self, a, b):
        return semantic(a, self.tmp) == semantic(b, self.tmp)


def moved_lines(corpus, a, b):
    """The first lines in which two outputs differ."""
    diff = difflib.unified_diff(semantic(a, corpus.tmp), semantic(b, corpus.tmp), lineterm="", n=0)
    return "\n".join("    " + line[:300] for line in list(diff)[2:14])


def verdict(corpus, file, switch, on, off):
    """What a program says of one switch: (word, text or None)."""
    catches = names(corpus.text[file], CAUGHT, switch)
    if catches:
        on, off = corpus.run(file, armed=True), corpus.run(file, (switch,), armed=True)
    if CUT_OFF in on or CUT_OFF in off:
        return "TIMEOUT", None
    if corpus.same(on, off):
        return ("VACUOUS" if catches else "same"), None
    again = corpus.run(file, armed=catches)
    if not corpus.same(on, again):
        return "NOISE", moved_lines(corpus, on, again)
    if catches:
        return "CAUGHT", None
    if corpus.same(on, corpus.run(file, (switch,))):
        return "NOISE", "    once, and not when asked again\n" + moved_lines(corpus, on, off)
    line = corpus.known.get((switch, os.path.basename(file)), "")
    if line.startswith("loft#"):
        return "DEFECT", f"    known, {line}\n" + moved_lines(corpus, on, off)
    if line or names(corpus.text[file], "observes", switch):
        return "OBSERVED", None
    return "DEFECT", moved_lines(corpus, on, off)


def together(corpus, file, group, off):
    """What a program says that differs with the whole group off and with no switch alone: asked
    once more, for a difference that does not come back is noise."""
    name, on = "+".join(group), corpus.normal[file]
    text = moved_lines(corpus, on, off)
    if corpus.same(on, corpus.run(file, group)) or not corpus.same(on, corpus.run(file)):
        return "NOISE", name, "    once, and not when asked again\n" + text
    return "DEFECT", name, "    only with all of them off\n" + text


def compare(corpus, group):
    """One run with every switch of the group off, and what each program says."""
    off = corpus.side(group)
    said = []
    for f in corpus.files:
        # A program that differs, or that names a switch of the group, is asked one by one.
        moved = not corpus.same(corpus.normal[f], off[f])
        cuts = CUT_OFF in corpus.normal[f] or CUT_OFF in off[f]
        alone = [s for s in group if moved or cuts or names(corpus.text[f], CAUGHT, s)]
        found = []
        for s in alone:
            one = off[f] if len(group) == 1 else corpus.run(f, (s,))
            word, text = verdict(corpus, f, s, corpus.normal[f], one)
            if word != "same":
                found.append((word, s, text))
        if moved and not cuts and not found:
            found.append(together(corpus, f, group, off[f]))
        said += [(word, f, s, text) for word, s, text in found]
    return said


def consumer(corpus, package, group):
    """The package's suite, on the interpreter, in a fresh copy: its PASS and FAIL lines."""
    package = os.path.abspath(package)
    parent, name = os.path.split(package)
    home = tempfile.mkdtemp(dir=corpus.scratch)
    for s in os.listdir(parent):
        if s != name:
            os.symlink(os.path.join(parent, s), os.path.join(home, s))
    shutil.copytree(package, os.path.join(home, name), symlinks=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith("LOFT_NO_")}
    env.update({s: "1" for s in group}, LOFT_TIMEOUT="600")
    done = subprocess.run([corpus.loft, "test", "--interpret"], cwd=os.path.join(home, name), env=env,
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    shutil.rmtree(home)
    lines = done.stdout.decode("utf-8", "replace").split("\n")
    return sorted(x for x in lines if "FAIL" in x or "test result" in x)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("switch", nargs="+", metavar="LOFT_NO_X[+LOFT_NO_Y…]")
    ap.add_argument("--loft", default=os.path.join(HERE, "target", "release", "loft"))
    ap.add_argument("--loft-args", default="", help="arguments every run gets")
    ap.add_argument("--jobs", type=int, default=os.cpu_count() or 4)
    ap.add_argument("--only", help="a pattern over the programs' file names")
    ap.add_argument("--consumer", action="append", default=[], metavar="DIR")
    # The corpus's slowest program takes about 80 s.
    ap.add_argument("--timeout", type=int, default=300, help="seconds a program may take")
    a = ap.parse_args()
    groups = [tuple(g.split("+")) for g in a.switch]
    for s in (s for g in groups for s in g):
        if not re.fullmatch(r"LOFT_NO_[A-Z0-9_]+", s):
            ap.error(f"{s} is not a LOFT_NO_ switch")
    a.loft = os.path.abspath(a.loft)
    if not os.access(a.loft, os.X_OK):
        sys.exit(f"switch_ab: no loft binary at {a.loft}: cargo build --release --bin loft")
    defects, noisy = 0, set()
    with tempfile.TemporaryDirectory(prefix="loft-switch-ab-") as scratch:
        corpus = Corpus(a, scratch)
        corpus.normal = corpus.side()
        suites = {d: consumer(corpus, d, ()) for d in a.consumer}
        for group in groups:
            said = compare(corpus, group)
            for d, on in suites.items():
                off = consumer(corpus, d, group)
                if on != off:
                    text = "\n".join("    " + x for x in list(difflib.unified_diff(on, off, lineterm="", n=0))[2:14])
                    said.append(("DEFECT", d, "+".join(group), text))
            count = dict.fromkeys(("DEFECT", "VACUOUS", "NOISE", "TIMEOUT", "OBSERVED", "CAUGHT"), 0)
            for word, f, s, text in said:
                count[word] += 1
                if word == "NOISE":
                    if f in noisy:
                        continue
                    noisy.add(f)
                print(f"{word:<8} {s}  {f}" + (f"\n{text}" if text else ""))
            defects += count["DEFECT"] + count["VACUOUS"]
            print(f"{'+'.join(group)}: {len(corpus.files)} programs, {count['DEFECT'] + count['VACUOUS']} defect(s), "
                  f"{count['OBSERVED']} observed, {count['CAUGHT']} caught, {count['NOISE']} noisy, "
                  f"{count['TIMEOUT']} timed out", flush=True)
    return 1 if defects else 0


if __name__ == "__main__":
    sys.exit(main())
