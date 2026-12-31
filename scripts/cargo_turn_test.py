#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""cargo_turn.py with a line of its own and processes that sleep in the place of a build.

    scripts/cargo_turn_test.py
"""
import argparse
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time

HERE = pathlib.Path(__file__).resolve().parent
TURN = str(HERE / "cargo_turn.py")
CHECK = """import os, sys, time
sys.path.insert(0, sys.argv[1])
import cargo_turn
cargo_turn.running_cargo = lambda: [{"pid": int(p), "start": cargo_turn.started(int(p)), "kind": "cargo",
                                     "what": "cargo", "in": "?", "since": None} for p in sys.argv[4:]]
place = cargo_turn.take("check", os.getpid(), "a check")
print(sys.argv[2], "has the turn", place, flush=True)
time.sleep(float(sys.argv[3]))
"""


class Line:
    """A line in a directory of its own, and what its processes said, in the order they said it."""

    def __init__(self, limit="1"):
        self.dir = tempfile.TemporaryDirectory()
        self.log = pathlib.Path(self.dir.name) / "log"
        self.env = {**{k: v for k, v in os.environ.items() if k != "LOFT_CARGO_TURN"},
                    "LOFT_CARGO_TURN_DIR": self.dir.name + "/line", "LOFT_CARGO_TURN_LIMIT": limit}
        self.procs = []

    def start(self, *cmd):
        with open(self.log, "ab") as fh:
            p = subprocess.Popen(cmd, env=self.env, stdout=fh, stderr=subprocess.STDOUT)
        self.procs.append(p)
        return p

    def check(self, name, seconds=0, *running):
        return self.start(sys.executable, "-c", CHECK, str(HERE), name, str(seconds), *map(str, running))

    def cargo(self, name, seconds=0):
        return self.start(sys.executable, TURN, "run", "--", "sh", "-c", f"echo {name} has the turn; exec sleep {seconds}")

    def said(self):
        return self.log.read_text(encoding="utf-8")

    def turns(self):
        return re.findall(r"^(\w+) has the turn", self.said(), re.M)

    def until(self, what, seconds=20):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if what in self.said():
                return
            time.sleep(0.05)
        raise AssertionError(f"never said {what!r}:\n{self.said()}")

    def end(self):
        for p in self.procs:
            p.kill()
            p.wait()
        self.dir.cleanup()


def a_check_and_the_cargo_before_and_after_it(line):
    line.cargo("first", 2)
    line.until("first has the turn")
    line.check("check", 2)
    line.until("waiting for sh -c")
    line.cargo("late")
    line.until("waiting for a check")
    line.until("late has the turn")
    assert line.turns() == ["first", "check", "late"], line.said()


def checks_go_oldest_first(line):
    line.check("one", 2)
    line.until("one has the turn")
    for name in ("two", "three"):
        line.check(name, 0.5)
        time.sleep(0.6)
    line.until("three has the turn")
    assert line.turns() == ["one", "two", "three"], line.said()


def builds_run_beside_each_other(line):
    line.cargo("one", 20)
    line.until("one has the turn")
    line.cargo("two")
    line.until("two has the turn", 5)


def a_check_waits_for_a_cargo_without_a_place(line):
    by_hand = subprocess.Popen(["sleep", "2"])
    line.check("check", 0, by_hand.pid)
    line.until("waiting for cargo in")
    assert not line.turns(), line.said()
    by_hand.wait()
    line.until("check has the turn")


def a_place_ends_with_its_process(line):
    gone = line.check("gone", 60)
    line.until("gone has the turn")
    line.cargo("next")
    line.until("waiting for a check")
    gone.kill()  # not waited for: until then the system keeps its number, and it is gone all the same
    line.until("next has the turn", 5)


def a_check_that_has_built_lets_the_line_go_on(line):
    fake = pathlib.Path(line.dir.name) / "cargo"
    fake.symlink_to(os.path.realpath(sys.executable))
    asleep = [str(fake), "-c", "import time; time.sleep(30)"]
    tests = f"""import os, subprocess, sys, time
sys.path.insert(0, {str(HERE)!r})
import cargo_turn
cargo_turn.running_cargo = list
os.environ[cargo_turn.PASSED_ON] = cargo_turn.take("check", os.getpid(), "a check")
print("one has the turn", flush=True)
time.sleep(1.5)
cargo_turn.built()
under = subprocess.Popen({asleep!r})
print("tests run", under.pid, flush=True)
under.wait()"""
    line.start(sys.executable, "-c", tests)
    line.until("one has the turn")
    line.cargo("build")
    line.until("waiting for a check")
    line.until("build has the turn", 5)
    line.until("tests run")
    pid = int(line.said().split("tests run ")[1].split()[0])
    seen = "import sys; sys.path.insert(0, sys.argv[1]); import cargo_turn; print([p['pid'] for p in cargo_turn.running_cargo()])"
    beside = subprocess.Popen(asleep)
    try:
        for _ in range(40):
            got = subprocess.run([sys.executable, "-c", seen, str(HERE)], env=line.env, capture_output=True, text=True).stdout
            if str(beside.pid) in got:
                break
            time.sleep(0.05)
        assert str(beside.pid) in got and str(pid) not in got, (got, pid, beside.pid)
    finally:
        beside.kill()
        beside.wait()
        os.kill(pid, 9)


def the_line_that_stands_still_names_who_holds_it(line):
    holder = line.check("holder", 60)
    line.until("holder has the turn")
    second = line.check("second")
    assert second.wait(20) == 2, line.said()
    line.until(f"has not moved for 0 minutes: a check in {os.getcwd()} (process {holder.pid}")
    line.cargo("build")
    line.until("starting beside it")
    line.until("build has the turn")
    assert line.turns() == ["holder", "build"], line.said()


def what_a_place_starts_passes_on_it(line):
    script = f'export LOFT_CARGO_TURN=$("{TURN}" take --for $$ --what outer); "{TURN}" list; "{TURN}" run -- echo inner has the turn; "{TURN}" list'
    line.start("sh", "-c", script + "; echo done")
    line.until("done")
    assert line.said().count("outer in") == 2 and "waiting" not in line.said(), line.said()


def a_place_is_handed_over(line):
    script = f'export LOFT_CARGO_TURN=$("{TURN}" take --for $$ --what outer); sleep 20 & "{TURN}" pass --to $!; echo "for $!"'
    line.start("sh", "-c", script).wait()
    left = subprocess.run([sys.executable, TURN, "list"], env=line.env, capture_output=True, text=True).stdout
    pid = line.said().split()[-1]
    os.kill(int(pid), 9)
    assert f"process {pid}," in left, left


CASES = [(a_check_and_the_cargo_before_and_after_it, "1"), (checks_go_oldest_first, "1"), (builds_run_beside_each_other, "1"),
         (a_check_waits_for_a_cargo_without_a_place, "1"), (a_place_ends_with_its_process, "1"),
         (a_check_that_has_built_lets_the_line_go_on, "1"), (the_line_that_stands_still_names_who_holds_it, "0.03"), (what_a_place_starts_passes_on_it, "1"),
         (a_place_is_handed_over, "1")]


def main():
    argparse.ArgumentParser(description=__doc__.split("\n\n")[0]).parse_args()
    if os.name == "nt":
        print("cargo_turn: Windows has no line, nothing to test")
        return 0
    for case, limit in CASES:
        line = Line(limit)
        try:
            case(line)
        finally:
            line.end()
    print(f"cargo_turn: {len(CASES)} cases ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
