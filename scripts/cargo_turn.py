#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""One waiting line per machine for the short check and for every cargo that a script starts.

    scripts/cargo_turn.py run -- cargo build …     # start cargo when no check stands before it
    T=$(scripts/cargo_turn.py take --for $$)       # …or hold one place for a whole script:
    export LOFT_CARGO_TURN=$T                      #    what it starts passes on that place
    scripts/cargo_turn.py list                     # who has a place, oldest first

A check (`scripts/after.py`, which `scripts/integration.py check` runs) compiles for minutes, and a build
beside it makes both several times slower.  So a check waits for the places before its own, and then for
the cargo that is running at that moment, also one that was typed by hand; what is typed by hand later
does not hold it up.  Once the check has built its tests it lets the line go on.  A cargo that a script starts waits for the checks before it, not for other builds.

A place is a numbered file that names its process, so it ends with that process, however it ended.  No
wait is endless: where the line has not moved for LOFT_CARGO_TURN_LIMIT minutes (90), a check stops and
names who holds it, and a build says so and starts.
"""
import argparse
import json
import os
import subprocess
import sys
import tempfile
import time

LINE = os.environ.get("LOFT_CARGO_TURN_DIR", "/tmp/loft-cargo-turn")
PASSED_ON = "LOFT_CARGO_TURN"
PAUSE = 1.0
SAY_EVERY = 300


def limit():
    return 60 * float(os.environ.get("LOFT_CARGO_TURN_LIMIT", "90"))


def started(pid):
    """When process `pid` began, in the system's own words; None where it is gone.  With its number this
    names one process: the number alone is given out again."""
    try:
        with open(f"/proc/{pid}/stat", encoding="utf-8", errors="replace") as fh:
            rest = fh.read().rpartition(")")[2].split()
        return None if rest[0] in "ZX" else rest[19]
    except OSError:
        if os.path.isdir("/proc/self"):
            return None
    said = subprocess.run(["ps", "-o", "stat=,lstart=", "-p", str(pid)], capture_output=True, text=True).stdout.split()
    return None if not said or said[0].startswith("Z") else " ".join(said[1:])


def alive(place):
    return started(place["pid"]) == place["start"]


def numbers():
    return sorted(int(n) for n in os.listdir(LINE) if n.isdigit())


def places():
    """The places whose process lives, oldest first.  The files of the others are removed, except the
    newest: the next number is counted from it, so a number is never given twice."""
    found, all_of_them = [], numbers()
    for n in all_of_them:
        path = os.path.join(LINE, f"{n:08d}")
        try:
            with open(path, encoding="utf-8") as fh:
                place = json.load(fh)
        except FileNotFoundError:
            continue
        if alive(place):
            found.append({**place, "n": n})
        elif n != all_of_them[-1]:
            try:
                os.unlink(path)
            except OSError:
                pass
    return found


def enter(kind, pid, what):
    """Take the next number: the file appears under it at once with all it says, or not at all."""
    os.makedirs(LINE, exist_ok=True)
    place = {"pid": pid, "start": started(pid), "kind": kind, "what": what, "in": os.getcwd(), "since": time.time()}
    fd, new = tempfile.mkstemp(prefix="new-", dir=LINE)
    with os.fdopen(fd, "w", encoding="utf-8") as fh:
        json.dump(place, fh)
    try:
        while True:
            n = max(numbers(), default=0) + 1
            try:
                os.link(new, os.path.join(LINE, f"{n:08d}"))
                return n
            except FileExistsError:
                continue
    finally:
        os.unlink(new)


def running_cargo():
    """Every cargo of this machine as it runs now, however it was started, but those that only run tests
    under a place whose builds are done."""
    out = subprocess.run(["ps", "-Ao", "pid=,ppid=,comm="], capture_output=True, text=True).stdout
    rows = [row.split(None, 2) for row in out.splitlines()]
    parent = {int(r[0]): int(r[1]) for r in rows}
    done = {p["pid"] for p in places() if p["kind"] == "built"}
    found = []
    for pid, _, name in (r for r in rows if len(r) == 3):
        pid, name = int(pid), os.path.basename(name.strip())
        if name not in ("cargo", "cargo-nextest", "cargo-clippy", "clippy-driver"):
            continue
        above, seen = pid, set()
        while above in parent and above not in done and above not in seen:
            seen.add(above)
            above = parent[above]
        if above not in done:
            place = {"pid": pid, "start": started(pid), "kind": "cargo", "what": name, "in": where(pid), "since": None}
            if place["start"]:
                found.append(place)
    return found


def where(pid):
    try:
        return os.readlink(f"/proc/{pid}/cwd")
    except OSError:
        return "?"


def told(place):
    since = "" if place["since"] is None else f", {(time.time() - place['since']) / 60:.0f} min in the line"
    return f"{place['what']} in {place['in']} (process {place['pid']}{since})"


def say(text):
    print(f"cargo_turn: {text}", file=sys.stderr, flush=True)


def wait_for(left):
    """Wait until `left()` names nobody.  Those it still names where that line stood still too long."""
    moved, spoke, before = time.monotonic(), None, None
    while now := left():
        who = [(p["pid"], p["start"]) for p in now]
        t = time.monotonic()
        if who != before:
            moved, before = t, who
        if t - moved > limit():
            return now
        if spoke is None or t - spoke > SAY_EVERY:
            say("waiting for " + "; ".join(told(p) for p in now))
            spoke = t
        time.sleep(PAUSE)
    return []


def take(kind, pid, what):
    """A place in the line for process `pid`; returns when its turn has come, with the place's number.
    Where this process works under a place that was passed on to it, that is the one."""
    if os.name == "nt":
        return ""
    held = os.environ.get(PASSED_ON, "")
    if held.isdigit() and os.path.isdir(LINE) and any(p["n"] == int(held) for p in places()):
        return held
    try:
        n = enter(kind, pid, what)
    except OSError as e:
        say(f"no waiting line on this machine ({e})")
        return ""
    stuck = wait_for(lambda: [p for p in places() if p["n"] < n and p["kind"] in (("check", "cargo") if kind == "check" else ("check",))])
    if kind == "check" and not stuck:
        then = running_cargo()
        stuck = wait_for(lambda: [p for p in then if alive(p)])
    if stuck:
        say(f"the line has not moved for {limit() / 60:.0f} minutes: " + "; ".join(told(p) for p in stuck))
        if kind == "check":
            sys.exit(2)
        say("starting beside it")
    return str(n)


def change(**now):
    """Rewrite the place this process works under."""
    n = os.environ.get(PASSED_ON, "")
    if not n.isdigit():
        return
    path = os.path.join(LINE, f"{int(n):08d}")
    try:
        with open(path, encoding="utf-8") as fh:
            place = {**json.load(fh), **now}
        fd, new = tempfile.mkstemp(prefix="new-", dir=LINE)
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            json.dump(place, fh)
        os.replace(new, path)
    except OSError as e:
        say(f"the place could not be changed ({e})")


def built():
    """The builds of this place are behind it: nobody waits for it any more, nor for the cargo under it,
    which runs tests from here on."""
    change(kind="built")


def hand_over(pid):
    """The place of this process belongs to process `pid` from here on."""
    if started(pid):
        change(pid=pid, start=started(pid))


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run", help="wait for the turn, then become this command")
    r.add_argument("command", nargs=argparse.REMAINDER)
    t = sub.add_parser("take", help="wait for the turn, print the place; it ends with the process it is for")
    t.add_argument("--for", dest="pid", type=int, required=True)
    t.add_argument("--what", default="a script")
    g = sub.add_parser("pass", help="give the place of this process to another, which goes on after it")
    g.add_argument("--to", dest="pid", type=int, required=True)
    sub.add_parser("list", help="the places in the line, oldest first")
    o = ap.parse_args()
    if o.cmd == "list":
        for p in places() if os.path.isdir(LINE) else []:
            print(f"{p['n']}\t{p['kind']}\t{told(p)}")
        return 0
    if o.cmd == "take":
        print(take("cargo", o.pid, o.what))
        return 0
    if o.cmd == "pass":
        hand_over(o.pid)
        return 0
    command = o.command[1:] if o.command[:1] == ["--"] else o.command
    if not command:
        ap.error("run -- COMMAND")
    place = take("cargo", os.getpid(), " ".join(command)[:80])
    if place:
        os.environ[PASSED_ON] = place
    if os.name == "nt":
        return subprocess.run(command).returncode
    try:
        os.execvp(command[0], command)
    except OSError as e:
        sys.exit(f"{command[0]}: {e}")


if __name__ == "__main__":
    sys.exit(main())
