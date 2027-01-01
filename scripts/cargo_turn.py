#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Room for compiles: one waiting line per machine, for the short check and for every cargo that a script starts.

    scripts/cargo_turn.py run -- cargo build …     # start cargo when there is room for it
    T=$(scripts/cargo_turn.py take --for $$)       # …or hold one place for a whole script:
    export LOFT_CARGO_TURN=$T                      #    what it starts passes on that place
    scripts/cargo_turn.py list                     # who has a place, oldest first

A compile of loft is for a large part one thread, so one at a time leaves most of a large machine idle;
too many at once run out of memory, and each becomes several times slower.  So up to ROOMS of them run
beside each other, each with its share of the threads, and one starts only where the free memory carries
what it needs and what the running ones still come to.  The oldest starts first: nobody passes a check
that waits.  A cargo typed by hand does not wait, and is counted.  With no compile running the next one
always starts.

A place is a numbered file that names its process, so it ends with that process, however it ended.  No
wait is endless: where the line has not moved for LOFT_CARGO_TURN_LIMIT minutes (90), a check stops and
names who holds it, and a build says so and starts.
"""
import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import time

LINE = os.environ.get("LOFT_CARGO_TURN_DIR", "/tmp/loft-cargo-turn")
PASSED_ON = "LOFT_CARGO_TURN"
PAUSE = 1.0
SAY_EVERY = 300
# Two compiles of loft at once.  Beside each other they are done only a little sooner than one after the other,
# since a compile uses about four threads and the tests of others take the rest of the machine; so more
# than two only make each of them wait longer.  The second place is there because a check keeps its own
# through its tests: a build then goes on beside it.
ROOMS = 2
THREADS = 8
# What one compile of loft comes to at its highest, in GB: clippy 3.3, release 6.3, dev 7.5.
MEMORY = 7.5
CARGO = ("cargo", "cargo-nextest", "cargo-clippy")


def limit():
    return 60 * float(os.environ.get("LOFT_CARGO_TURN_LIMIT", "90"))


def rooms():
    """How many compiles this machine carries at once."""
    try:
        memory = os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / 1e9
    except (ValueError, OSError, AttributeError):
        memory = MEMORY
    return max(1, min(ROOMS, (os.cpu_count() or 1) // THREADS, int(memory / MEMORY)))


def threads():
    """The threads of one of them; what the places leave of a large machine is for the runs outside the line."""
    return max(1, min(THREADS, (os.cpu_count() or 1) // rooms()))


def free_memory():
    """What is free for new work, in GB; None where the system does not say."""
    try:
        with open("/proc/meminfo", encoding="utf-8") as fh:
            return next(int(row.split()[1]) / 1e6 for row in fh if row.startswith("MemAvailable"))
    except (OSError, StopIteration):
        return None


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


def goes(place):
    """Whether the turn of `place` has come.  A checkout may still have the script that did not write this:
    its checks keep all that comes later waiting, its other places wait while this script runs in them."""
    if "goes" in place:
        return place["goes"]
    if place["kind"] != "cargo":
        return place["kind"] != "check"
    out = subprocess.run(["ps", "-Ao", "pid=,ppid=,args="], capture_output=True, text=True).stdout
    rows = [row.split(None, 2) for row in out.splitlines()]
    waits = re.compile(r"cargo_turn\.py (run|take) ")
    return not any(len(r) == 3 and str(place["pid"]) in r[:2] and waits.search(r[2]) for r in rows)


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
            found.append({**place, "kind": place.get("is", place["kind"]), "goes": goes(place), "n": n})
        elif n != all_of_them[-1]:
            try:
                os.unlink(path)
            except OSError:
                pass
    return found


def enter(kind, pid, what):
    """Take the next number: the file appears under it at once with all it says, or not at all."""
    os.makedirs(LINE, exist_ok=True)
    # The script of an older checkout waits for the checks before it and for nothing else: every place is
    # one to it, and `is` says what it is.
    place = {"pid": pid, "start": started(pid), "kind": "check", "is": kind, "what": what, "in": os.getcwd(),
             "since": time.time(), "goes": False}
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


def processes():
    """{process: (its parent, its name, its memory in GB)}"""
    out = subprocess.run(["ps", "-Ao", "pid=,ppid=,rss=,comm="], capture_output=True, text=True).stdout
    rows = [row.split(None, 3) for row in out.splitlines()]
    return {int(r[0]): (int(r[1]), os.path.basename(r[3].strip()), int(r[2]) / 1e6) for r in rows if len(r) == 4}


def above(pid, all_of_them):
    """The processes that started `pid`, nearest first."""
    seen = []
    while pid in all_of_them and all_of_them[pid][0] not in (0, pid, *seen):
        pid = all_of_them[pid][0]
        seen.append(pid)
    return seen


def compiling(but=0):
    """The compiles that run now: the places whose turn has come, and every cargo under no place, as it was
    typed by hand.  Each with the memory it holds."""
    now = processes()
    found = [p for p in places() if p["goes"] and p["n"] != but]
    held = {p["pid"] for p in found}
    for pid, (_, name, _) in now.items():
        if name in CARGO and pid not in held and not any(a in held or now.get(a, (0, ""))[1] in CARGO for a in above(pid, now)):
            place = {"pid": pid, "start": started(pid), "kind": "cargo", "what": name, "in": where(pid), "since": None, "goes": True}
            if place["start"]:
                found.append(place)
    top = {p["pid"]: p for p in found}
    for p in found:
        p["memory"] = 0.0
    for pid, (_, _, memory) in now.items():
        of = next((a for a in (pid, *above(pid, now)) if a in top), None)
        if of is not None:
            top[of]["memory"] += memory
    return found


def in_the_way(n):
    """(who keeps place `n` waiting, why); nobody where it may start."""
    waiting = [p for p in places() if p["n"] < n and not p["goes"]]
    if waiting:
        return waiting, "before it in the line"
    running = compiling(but=n)
    if len(running) >= rooms():
        return running, f"room for {rooms()}"
    free, need = free_memory(), MEMORY + sum(max(0.0, MEMORY - p["memory"]) for p in running)
    if running and free is not None and free < need:
        return running, f"{free:.0f} GB free, {need:.0f} needed"
    return [], ""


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


def wait_for(n):
    """Wait until place `n` may start.  Those still in its way where that line stood still too long."""
    moved, spoke, before = time.monotonic(), None, None
    while True:
        now, why = in_the_way(n)
        if not now:
            return []
        who = [(p["pid"], p["start"]) for p in now]
        t = time.monotonic()
        if who != before:
            moved, before = t, who
        if t - moved > limit():
            return now
        if spoke is None or t - spoke > SAY_EVERY:
            say(f"waiting ({why}) for " + "; ".join(told(p) for p in now))
            spoke = t
        time.sleep(PAUSE)


def part_of(pid):
    """Whether process `pid` was started by a cargo or under a place whose turn has come: then it is counted
    there, and waiting for that one would never end."""
    now = processes()
    held = {p["pid"] for p in places() if p["goes"]} if os.path.isdir(LINE) else set()
    return any(a in held or now[a][1] in CARGO for a in above(pid, now) if a in now)


def take(kind, pid, what):
    """A place in the line for process `pid`; returns when its turn has come, with the place's number.
    Where this process works under a place that was passed on to it, that is the one."""
    if os.name == "nt":
        return ""
    held = os.environ.get(PASSED_ON, "")
    if held.isdigit() and os.path.isdir(LINE) and any(p["n"] == int(held) for p in places()):
        return held
    if part_of(pid):
        return ""
    try:
        n = enter(kind, pid, what)
    except OSError as e:
        say(f"no waiting line on this machine ({e})")
        return ""
    stuck = wait_for(n)
    if stuck:
        say(f"the line has not moved for {limit() / 60:.0f} minutes: " + "; ".join(told(p) for p in stuck))
        if kind == "check":
            sys.exit(2)
        say("starting beside it")
    change(str(n), goes=True)
    return str(n)


def change(n, **now):
    """Rewrite place `n`."""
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


def shared(env):
    """`env` with the share of one compile, for cargo and for the programs a test starts itself."""
    n = str(threads())
    return {"CARGO_BUILD_JOBS": n, **env}


def hand_over(pid):
    """The place of this process belongs to process `pid` from here on."""
    if started(pid):
        change(os.environ.get(PASSED_ON, ""), pid=pid, start=started(pid))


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
    sub.add_parser("threads", help="the threads of one compile on this machine")
    sub.add_parser("list", help="the places in the line, oldest first")
    o = ap.parse_args()
    if o.cmd == "list":
        for p in places() if os.path.isdir(LINE) else []:
            print(f"{p['n']}\t{p['kind']}\t{'runs' if p['goes'] else 'waits'}\t{told(p)}")
        return 0
    if o.cmd == "threads":
        print(threads())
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
    os.environ.update(shared(os.environ))
    if os.name == "nt":
        return subprocess.run(command).returncode
    try:
        os.execvp(command[0], command)
    except OSError as e:
        sys.exit(f"{command[0]}: {e}")


if __name__ == "__main__":
    sys.exit(main())
