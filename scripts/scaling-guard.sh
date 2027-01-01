#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# @PLN229 A3 — does loft's own work grow linearly with a program's size?  Writes a program of N,
# 2N and 4N functions, in two shapes — a call chain (each function calls the one before it) and
# the same functions called flat from `main` — and counts the instructions loft takes to write
# each one's C (`--native-c --native-emit`, no C compiler).  What the second step adds is held
# against what the first one added, which leaves out the standard library's own cost: twice as
# much where every function costs the same, four times where each one walks all the others.  The
# bound is 2.2x.
#
#   scripts/scaling-guard.sh [--loft BIN] [--n N] [--count-with CMD]
#
# Silent and exit 0 when every shape stays within the bound; otherwise names the shape, the
# counts and the ratio, and exits 1.  A count is the same on a busy machine, so a red is loft's.
# CMD runs the command behind it and says how many instructions it took, as `perf stat` does (what
# is used without one) or cachegrind.  A hosted runner lets `perf` count nothing, so the nightly names
# cachegrind, some fifty times slower: a few minutes.
#
# @falsified-at: f28e90b33d — the second step of the flat program cost 2.4x the first: the text on
#   the left of each `/` and `%` was looked up from the first line of the source.
# Before it: 92736ae85, where the chain of 4000 took 5.4x the time of the chain of 2000: each function's
#   ownership span, fn-ref guard and call-cycle questions re-walked every callee below it, and
#   the parser's `&`-parameter check walked the chain once per function.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
loft="$here/target/release/loft"
n=500
counter="perf stat -x, -e instructions:u"
case "${1:-}" in -h|--help) sed -n '5,/^$/p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;; esac
while [ $# -gt 0 ]; do
    case "$1" in
        --loft) loft=$2; shift 2 ;;
        --n) n=$2; shift 2 ;;
        --count-with) counter=$2; shift 2 ;;
        *) echo "scaling-guard: unknown argument $1"; exit 2 ;;
    esac
done
work=$(mktemp -d "${TMPDIR:-/tmp}/loft-scaling-XXXXXX")
trap 'rm -rf "$work"' EXIT

gen() { # SHAPE N > program
    python3 - "$1" "$2" <<'EOF'
import sys
shape, n = sys.argv[1], int(sys.argv[2])
out = ["struct R { a: integer, s: text }"]
for i in range(n):
    tail = f"step{i - 1}(x + 1)" if shape == "chain" and i > 0 else "x + 1"
    out.append(f"fn step{i}(x: integer) -> integer {{\n  r = R {{ a: x + {i}, s: \"v{i}\" }};\n"
               f"  if x > {i % 7} {{ r.a * 2 + len(r.s) }} else {{ {tail} }}\n}}")
if shape == "chain":
    out.append(f"fn main() {{\n  println(\"{{step{n - 1}(3)}}\");\n}}")
else:
    body = "\n".join(f"  t += step{i}(t % 9);" for i in range(n))
    out.append(f"fn main() {{\n  t = 0;\n{body}\n  println(\"{{t}}\");\n}}")
print("\n".join(out))
EOF
}

counted() { # COMMAND… — the instructions of its own code: `123,,instructions:u,…` or `==1== I refs: 1,234`
    # shellcheck disable=SC2086  # a command and its arguments
    $counter "$@" > "$work/log" 2>&1 || return 1
    awk -F, '$1 ~ /^[0-9]+$/ && $3 ~ /^instructions/ { print $1 }
             /I +refs:/ { sub(/.*refs: */, ""); gsub(",", ""); print }' "$work/log"
}

[ -n "$(counted true)" ] || { echo "scaling-guard: \`$counter\` counts no instructions here; name another with --count-with"; exit 2; }

cost() { # PROGRAM — what loft takes to write its C, in millions of instructions
    local c
    c=$(LOFT_NO_CACHE=1 LOFT_TIMEOUT=900 counted "$loft" --native-c --native-emit "$work/out.c" "$1")
    [ -n "$c" ] || { echo "scaling-guard: loft did not write $1:" >&2; tail -5 "$work/log" >&2; return 1; }
    echo $((c / 1000000))
}

bad=0
for shape in chain flat; do
    c=()
    for k in 1 2 4; do
        gen "$shape" $((k * n)) > "$work/$shape-$k.loft"
        c+=("$(cost "$work/$shape-$k.loft")") || exit 2
    done
    first=$((c[1] - c[0])) second=$((c[2] - c[1]))
    # ratio x100, integer: 220 is the bound
    r=$((second * 100 / (first > 0 ? first : 1)))
    if [ "$r" -gt 220 ]; then
        bad=1
        echo "scaling-guard: $shape: the step from $((2 * n)) to $((4 * n)) functions costs $((r / 100)).$((r % 100 / 10))x the step from $n to $((2 * n)) (${c[0]}, ${c[1]} and ${c[2]} million instructions; bound 2.2x)"
    fi
done
exit $bad
