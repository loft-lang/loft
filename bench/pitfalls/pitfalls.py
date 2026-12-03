#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The Python twin of pitfalls.loft: the same routines on the same data, the same checksums,
printing `name<TAB>ps per unit<TAB>checksum`.  A log row formats its message as Python does
(an f-string is built before `logging` drops it) — the cost the loft rule skips."""
import argparse
import logging
import time

logging.basicConfig(level=logging.WARNING)
log = logging.getLogger("pitfalls")


def make_text(lines):
    return "".join(f"  Item-{i}: alpha,beta;GAMMA delta={(i * 7) % 1000}.{i % 100}  \n"
                   for i in range(lines))


def text_index(s):
    n = 0
    for i in range(len(s)):
        n += ord(s[i])
    return n


def slice_lines(b, at):
    return sum(len(b[at[k]:at[k + 1] - 1].decode()) for k in range(len(at) - 1))


def contains_call(s):
    return sum(1 for line in s.split("\n") if "GAMMA" in line)


def hex_state(s, q, r):
    lw, lh, vis, seen = s
    if q < 0 or q >= lw or r < 0 or r >= lh:
        return 0
    idx = r * lw + q
    if vis[idx]:
        return 2
    if seen[idx]:
        return 1
    return 0


def accessor(s):
    return sum(hex_state(s, q, r) for r in range(s[1]) for q in range(s[0]))


def text_built(words):
    return sum(len(t) for t in [f"{w}!" for w in words])


def records_built(c):
    return sum(x + y for (x, y) in [(i, i * 2) for i in range(c)])


def log_record(c):
    for i in range(c):
        log.info(f"record helper {i}/{i + 1}")
    return c


def row(name, units, secs, check):
    print(f"{name}\t{int(secs * 1e12 / units)}\t{check}")


def timed(f, reps):
    t0 = time.perf_counter()
    c = None
    for _ in range(reps):
        c = f()
    return time.perf_counter() - t0, c


def main():
    s = make_text(200)
    b = s.encode()
    at = [0] + [i + 1 for i, x in enumerate(b) if x == 10]
    words = [f"w{i % 97}" for i in range(1000)]
    n = 101
    sim = (n, n, [1 if i % 7 == 0 else 0 for i in range(n * n)],
           [1 if i % 3 == 0 else 0 for i in range(n * n)])
    reps = 200
    t, c = timed(lambda: text_index(s), reps); row("text_index", reps * len(s), t, c)
    t, c = timed(lambda: slice_lines(b, at), reps); row("bytes_slice", reps * (len(at) - 1), t, c)
    t, c = timed(lambda: contains_call(s), reps); row("contains", reps * 201, t, c)
    t, c = timed(lambda: accessor(sim), 20); row("accessor", 20 * n * n, t, c)
    t, c = timed(lambda: text_built(words), reps); row("fusion_text", reps * len(words), t, c)
    t, c = timed(lambda: records_built(1000), reps); row("fusion_records", reps * 1000, t, c)
    t, c = timed(lambda: log_record(1000), reps); row("log_record", reps * 1000, t, c)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__.split("\n\n", maxsplit=1)[0]).parse_args()
    main()
