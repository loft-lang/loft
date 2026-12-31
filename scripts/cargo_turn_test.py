#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""cargo_turn.py with a line of its own and processes that sleep in the place of a build.

    scripts/cargo_turn_test.py
"""
import argparse
import json
import os
import pathlib
import re
import shlex
import subprocess
import sys
import tempfile
import time

HERE = pathlib.Path(__file__).resolve().parent
TURN = str(HERE / "cargo_turn.py")
# cargo_turn itself on a machine of a stated size, where nobody else's cargo runs: a process counts as one
# typed by hand where its number is in the file `hand`.
MACHINE = """import json, os, sys, time
sys.path.insert(0, sys.argv[1])
import cargo_turn
machine = json.loads(sys.argv[2])
cargo_turn.MEMORY = 5
cargo_turn.rooms = lambda: machine["rooms"]
cargo_turn.free_memory = lambda: machine["free"]
real = cargo_turn.processes
def processes():
    try:
        hand = open(machine["hand"], encoding="utf-8").read().split()
    except FileNotFoundError:
        hand = []
    return {p: (up, "cargo" if str(p) in hand else "x", machine["held"]) for p, (up, _, _) in real().items()}
cargo_turn.processes = processes
if sys.argv[3] != "check":
    sys.argv[1:] = sys.argv[3:]
    sys.exit(cargo_turn.main())
place = cargo_turn.take("check", os.getpid(), "a check")
print(sys.argv[4], "has the turn", place, flush=True)
time.sleep(float(sys.argv[5]))
"""


class Line:
    """A line in a directory of its own, and what its processes said, in the order they said it."""

    def __init__(self, limit="1"):
        self.dir = tempfile.TemporaryDirectory()
        self.log = pathlib.Path(self.dir.name) / "log"
        self.env = {**{k: v for k, v in os.environ.items() if k != "LOFT_CARGO_TURN"},
                    "LOFT_CARGO_TURN_DIR": self.dir.name + "/line", "LOFT_CARGO_TURN_LIMIT": limit}
        self.procs = []
        self.machine = {"rooms": 1, "free": 100, "held": 0, "hand": self.dir.name + "/hand"}

    def turn(self, *args):
        return [sys.executable, "-c", MACHINE, str(HERE), json.dumps(self.machine), *args]

    def start(self, *cmd):
        with open(self.log, "ab") as fh:
            p = subprocess.Popen(cmd, env=self.env, stdout=fh, stderr=subprocess.STDOUT)
        self.procs.append(p)
        return p

    def check(self, name, seconds=0):
        return self.start(*self.turn("check", name, str(seconds)))

    def cargo(self, name, seconds=0):
        return self.start(*self.turn("run", "--", "sh", "-c", f"echo {name} has the turn; exec sleep {seconds}"))

    def by_hand(self, seconds):
        p = self.start("sleep", str(seconds))
        with open(self.machine["hand"], "a", encoding="utf-8") as fh:
            print(p.pid, file=fh)
        return p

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


def oldest_first(line):
    line.cargo("one", 2)
    line.until("one has the turn")
    for start, name in ((line.check, "two"), (line.cargo, "three"), (line.check, "four")):
        start(name, 0.5)
        time.sleep(0.4)
    line.until("four has the turn")
    assert line.turns() == ["one", "two", "three", "four"], line.said()


def as_many_as_there_is_room_for(line):
    line.machine["rooms"] = 3
    line.cargo("one", 3)
    line.until("one has the turn")
    line.check("two", 30)
    line.until("two has the turn", 2)
    line.by_hand(30)
    line.cargo("three")
    line.until("waiting (room for 3) for sh -c")
    assert "a check in" in line.said() and "cargo in" in line.said(), line.said()
    line.until("three has the turn")


def memory_decides_too(line):
    line.machine |= {"rooms": 3, "free": 9}
    line.cargo("one", 3)
    line.until("one has the turn")
    line.check("two")
    line.until("waiting (9 GB free, 10 needed)")
    line.until("two has the turn")


def what_a_compile_holds_already_is_not_asked_again(line):
    line.machine |= {"rooms": 3, "free": 9, "held": 3}
    line.cargo("one", 20)
    line.until("one has the turn")
    line.check("two")
    line.until("two has the turn", 5)


def the_first_one_starts_whatever_is_free(line):
    line.machine["free"] = 0
    line.check("one")
    line.until("one has the turn", 5)


def nobody_passes_a_check_that_waits(line):
    line.machine["rooms"] = 2
    line.cargo("long", 4)
    line.cargo("short", 1.5)
    line.until("short has the turn")
    line.until("long has the turn")
    line.check("check", 1)
    line.until("waiting (room for 2)")
    line.cargo("late")
    line.until("waiting (before it in the line)")
    line.until("late has the turn")
    assert line.turns()[2:] == ["check", "late"], line.said()


def a_cargo_under_a_cargo_does_not_wait_for_it(line):
    up = line.start("sh", "-c", 'sleep 1; "$@"; sleep 1', "sh", *line.turn("run", "--", "echo", "inner has the turn"))
    pathlib.Path(line.machine["hand"]).write_text(str(up.pid), encoding="utf-8")
    line.until("inner has the turn", 5)


def a_place_ends_with_its_process(line):
    gone = line.check("gone", 60)
    line.until("gone has the turn")
    line.cargo("next")
    line.until("waiting (room for 1) for a check")
    gone.kill()  # not waited for: until then the system keeps its number, and it is gone all the same
    line.until("next has the turn", 5)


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
    turn = shlex.join(line.turn())
    script = f'export LOFT_CARGO_TURN=$({turn} take --for $$ --what outer); {turn} list; {turn} run -- echo inner has the turn; {turn} list'
    line.start("sh", "-c", script + "; echo done")
    line.until("done")
    assert line.said().count("runs\touter in") == 2 and "waiting" not in line.said(), line.said()


def a_place_is_handed_over(line):
    turn = shlex.join(line.turn())
    script = f'export LOFT_CARGO_TURN=$({turn} take --for $$ --what outer); sleep 20 & {turn} pass --to $!; echo "for $!"'
    line.start("sh", "-c", script).wait()
    left = subprocess.run([sys.executable, TURN, "list"], env=line.env, capture_output=True, text=True).stdout
    pid = line.said().split()[-1]
    os.kill(int(pid), 9)
    assert f"process {pid}," in left, left


def an_older_script_takes_its_turn(line):
    """Its places do not say whether they run, and it waits only for a place that is a check."""
    def older(number, kind, *args):
        p = line.start(sys.executable, "-c", "import time; time.sleep(30)", *args)
        start = subprocess.run([sys.executable, "-c", "import sys; sys.path.insert(0, sys.argv[1]); import cargo_turn; "
                                "print(cargo_turn.started(int(sys.argv[2])))", str(HERE), str(p.pid)],
                               capture_output=True, text=True).stdout.strip()
        place = {"pid": p.pid, "start": start, "kind": kind, "what": "older", "in": "x", "since": time.time()}
        os.makedirs(line.env["LOFT_CARGO_TURN_DIR"], exist_ok=True)
        pathlib.Path(line.env["LOFT_CARGO_TURN_DIR"], f"{number:08d}").write_text(json.dumps(place), encoding="utf-8")
        return p

    line.machine["rooms"] = 2
    older(1, "cargo", "a build that runs")
    waits = older(2, "cargo", "cargo_turn.py run -- cargo build")
    line.cargo("one", 30)
    line.until("waiting (before it in the line) for older")
    one = json.loads(pathlib.Path(line.env["LOFT_CARGO_TURN_DIR"], "00000003").read_text(encoding="utf-8"))
    assert one["kind"] == "check", one
    waits.kill()
    line.until("one has the turn")
    line.cargo("two")
    line.until("waiting (room for 2) for older")


CASES = [(oldest_first, "1"), (as_many_as_there_is_room_for, "1"), (memory_decides_too, "1"),
         (what_a_compile_holds_already_is_not_asked_again, "1"), (the_first_one_starts_whatever_is_free, "1"),
         (nobody_passes_a_check_that_waits, "1"), (a_cargo_under_a_cargo_does_not_wait_for_it, "1"),
         (a_place_ends_with_its_process, "1"), (the_line_that_stands_still_names_who_holds_it, "0.03"),
         (what_a_place_starts_passes_on_it, "1"), (a_place_is_handed_over, "1"),
         (an_older_script_takes_its_turn, "1")]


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
