#!/bin/bash
# @PLN253 B8, @FR-F-Order: `p` built alone walks its bodies in another order than the whole
# build.  The whole build walks `pu`, `pin` and `q::qu` as one group in source order; alone,
# the placed `qu` brings no mentions, so `pin` is walked before `pu`, its row is final when
# `pu` is read, and `pu` takes a `&text` return buffer its cut does not.
# Usage: run.sh <loft binary>.  Prints both walks and `n_pu`'s prototype in each build.
case "${1:-}" in -h|--help) grep "^#" "$0" | tail -n +2; exit 0;; esac
set -e
B=${1:?a loft binary}; here=$(cd "$(dirname "$0")" && pwd); w=$(mktemp -d)
cp -r "$here/lib" "$here/whole.loft" "$w/"; cd "$w"; mkdir hdr held
printf 'use p;\n\nfn main() {\n}\n' > alone_p.loft
export LOFT_NO_CACHE=1 LOFT_C_UNITS=1 LOFT_TRACE_WALK=1
echo "== whole (prints p2q1: $($B --lib lib whole.loft 2>/dev/null))"
LOFT_WRITE_HEADERS=hdr $B --lib lib --native-emit whole.c whole.loft
grep -o "^loft_text n_pu_m[0-9a-f]*(loft_cx[^)]*)" whole.c | head -1
cp hdr/q.hdr* held/
echo "== p alone"
LOFT_PLACE_OVER_PARSED=1 LOFT_HEADERS=held $B --lib lib --native-emit alone.c alone_p.loft
grep -o "^loft_text n_pu_m[0-9a-f]*(loft_cx[^)]*)" alone.c | head -1
rm -rf "$w"
