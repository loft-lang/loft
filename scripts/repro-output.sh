#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# @PLN229 — is what loft PRODUCES reproducible?  The same program, built by one loft binary,
# must give the same C and the same executable wherever it is built and however often.
# (`repro-verify.sh` asks the same of the loft binary itself.)
#
#   scripts/repro-output.sh [--loft BIN] [PROGRAM_DIR [MAIN]]
#
# Copies PROGRAM_DIR (default: a small built-in program: a library, a `[c] shim` package and two
# libraries defining one function name, all outside the main file's directory) to two
# directories of different path lengths, emits the C (`--native-c --native-emit`) and builds
# the executable (`--native-c --out`) in each, twice in the first, by absolute paths, and twice
# more in the first with the standard library copied where its path sorts before the program's
# and where it sorts after (`--path`), and compares all five byte for byte.
# Silent and exit 0 when they agree; otherwise names each artefact that differs, with its
# first differing lines, and exits 1.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
loft="$here/target/release/loft"
case "${1:-}" in -h|--help) sed -n '5,/^$/p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;; esac
if [ "${1:-}" = "--loft" ]; then loft=$2; shift 2; fi
src=${1:-}
main=${2:-main.loft}
work=$(mktemp -d "${TMPDIR:-/tmp}/loft-repro-XXXXXX")
[ -n "${REPRO_KEEP:-}" ] && echo "repro-output: kept $work" || trap 'rm -rf "$work"' EXIT

if [ -z "$src" ]; then
    src="$work/program"
    main=app/main.loft
    mkdir -p "$src/app" "$src/lib/twice/c" "$src/lib/twice/src"
    cat > "$src/lib/shapes.loft" <<'EOF'
pub struct Shape { pub name: text, pub sides: integer }
pub fn describe(s: Shape) -> text { "{s.name}:{s.sides}" }
EOF
    # one function name in two libraries: its C name carries a hash of the defining file's name
    echo 'pub fn helper(n: integer) -> integer { n + 1 }' > "$src/lib/alpha.loft"
    echo 'pub fn helper(n: integer) -> integer { n * 3 }' > "$src/lib/beta.loft"
    cat > "$src/lib/twice/loft.toml" <<'EOF'
[package]
name = "twice"
version = "0.1.0"
loft = ">=2026.10.0"

[library]
entry = "src/twice.loft"

[c]
shim = "c/twice.c"
EOF
    cat > "$src/lib/twice/c/twice.c" <<'EOF'
#include <stdint.h>
int64_t tw_twice(int64_t v);
int64_t tw_twice(int64_t v) { return v * 2; }
EOF
    cat > "$src/lib/twice/src/twice.loft" <<'EOF'
fn tw_twice(v: integer) -> integer;
#c "tw_twice" "int64_t(int64_t)"
pub fn twice(v: integer) -> integer { tw_twice(v) }
EOF
    cat > "$src/app/main.loft" <<'EOF'
use shapes;
use alpha;
use beta;
use twice;
struct Tally { key: text, n: integer }
struct Rec { n: integer, t: text }
// six links followed across a removal, each with a kept copy: their order is the compiler's
fn kept(j: integer) -> text {
  v = [Rec { n: 1, t: "a" }, Rec { n: 2, t: "b" }, Rec { n: 3, t: "c" }, Rec { n: 4, t: "d" }, Rec { n: 5, t: "e" }, Rec { n: 6, t: "f" }];
  a = &v[0];
  b = &v[1];
  c = &v[2];
  d = &v[3];
  e = &v[4];
  f = &v[5];
  v.remove(j);
  a.n += 10;
  f.n += 60;
  "{a.n}{b.n}{c.n}{d.n}{e.n}{f.n} {len(v)}"
}
fn main() {
  v = [shapes::Shape { name: "tri", sides: 3 }, shapes::Shape { name: "sq", sides: 4 }];
  h: hash<Tally[key]> = [];
  for s in v { h += [Tally { key: s.name, n: s.sides }]; }
  t = h["tri"];
  println("{shapes::describe(v[1])} {t.n} {alpha::helper(4)} {beta::helper(5)} {twice::twice(21)}");
  assert(len(v) == 2, "two shapes");
  assert(kept(2) == "11234566 5", "the removed element's link keeps its copy");
}
EOF
fi

# Two copies whose paths differ in length, so a path written into an artefact moves its bytes.
a="$work/a"
b="$work/bb/second-copy"
mkdir -p "$a" "$b"
cp -r "$src/." "$a/"
cp -r "$src/." "$b/"

# The standard library copied where its path sorts before both copies of the program and where
# it sorts after them: where the library lies must not order what the C holds.
std_dir=$(dirname "$(cd "$(dirname "$loft")" && pwd)")
for d in "$(dirname "$loft")" "$std_dir" "$here"; do [ -d "$d/default" ] && { std_dir=$d; break; }; done
for d in 0-standard-library zz-standard-library; do
    mkdir -p "$work/$d" && cp -r "$std_dir/default" "$work/$d/default"
done

build() { # DIR TAG [loft option…]
    local dir=$1 tag=$2; shift 2
    ( cd "$dir" && LOFT_TIMEOUT=300 "$loft" "$@" --native-c --lib "$dir/lib" --native-emit "$work/$tag.c" "$dir/$main" ) \
        > "$work/$tag.emit.log" 2>&1 || { echo "repro-output: the C of $tag was not written:"; tail -5 "$work/$tag.emit.log"; exit 2; }
    ( cd "$dir" && LOFT_TIMEOUT=300 "$loft" "$@" --native-c --lib "$dir/lib" --out "$work/$tag.out" "$dir/$main" ) \
        > "$work/$tag.build.log" 2>&1 || { echo "repro-output: $tag did not build:"; tail -5 "$work/$tag.build.log"; exit 2; }
}
build "$a" a1
build "$a" a2
build "$b" b
build "$a" s0 --path "$work/0-standard-library"
build "$a" s9 --path "$work/zz-standard-library"

exe() { find "$work/$1.out" -maxdepth 1 -type f -perm -u+x | head -1; }
bad=0
compare() { # WHAT X Y
    if ! cmp -s "$2" "$3"; then
        bad=1
        echo "repro-output: $1 differ ($(basename "$2") / $(basename "$3"))"
        case "$1" in
            C*) diff "$2" "$3" | grep '^[<>]' | head -6 | cut -c1-200 ;;
        esac
    fi
}
# The C driver's directive lines name where this checkout keeps a program's inputs (a shim's
# archive, sources and package, a library to link): instructions to the driver, never compiled.
# The C is compared without them; the executables, compared whole, hold what they led to.
program() { grep -v -E '^/\* (link|shim-archive|shim-source|bound): |^/\* `\[c\] shim` of package ' "$work/$1.c" > "$work/$1.program.c"; }
program a1; program a2; program b; program s0; program s9
compare "C, one directory twice:" "$work/a1.program.c" "$work/a2.program.c"
compare "C, two directories:" "$work/a1.program.c" "$work/b.program.c"
compare "executables, one directory twice:" "$(exe a1)" "$(exe a2)"
compare "executables, two directories:" "$(exe a1)" "$(exe b)"
compare "C, the standard library on either side of the program:" "$work/s0.program.c" "$work/s9.program.c"
compare "executables, the standard library on either side of the program:" "$(exe s0)" "$(exe s9)"
exit $bad
