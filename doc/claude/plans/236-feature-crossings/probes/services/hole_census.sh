#!/bin/bash
# @PLN236 — count the format holes of a nullable type in a tree (families.md § A nullable value
# in a format hole).  The instrument is a throwaway build of loft, never committed: in a detached
# worktree, `src/parser/collections.rs` `append_data`, at the top, gets
#     if !self.first_pass && std::env::var_os("LOFT_PROBE_NULL_HOLE").is_some() {
#         eprintln!("NULLHOLE {} {}:{} {:?}", matches!(tp, Type::Optional(_)),
#                   self.lexer.pos().file, self.lexer.pos().line, tp);
#     }
# Usage: hole_census.sh <instrumented loft> <tree> [extra --lib args…]
# Compiles every non-test .loft of <tree> with --dump, every directory of the tree a --lib;
# prints files compiled / failed, distinct holes, and the nullable ones.
case "${1:-}" in -h|--help) sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0 ;; esac
L=$1; T=$(realpath "$2"); shift 2; cd "$T" || exit 1
own=$(find . -name '*.loft' -printf '%h\n' | sort -u | sed 's|^|--lib |' | tr '\n' ' ')
h=$(mktemp); ok=0; bad=0
for f in $(find . -name '*.loft' -not -path '*/tests/*' | sort); do
  out=$(LOFT_NO_CACHE=1 LOFT_PROBE_NULL_HOLE=1 timeout 300 "$L" "$@" $own --dump "$f" 2>&1 >/dev/null)
  if echo "$out" | grep -q '^error'; then bad=$((bad+1)); else ok=$((ok+1)); fi
  echo "$out" | grep '^NULLHOLE' | grep -F "$T/" >> "$h"
done
sort -u "$h" -o "$h"
echo "compiled $ok, failed $bad, holes $(wc -l < "$h"), nullable $(grep -c '^NULLHOLE true' "$h")"
grep '^NULLHOLE true' "$h" | sed "s|$T/||"; rm -f "$h"
