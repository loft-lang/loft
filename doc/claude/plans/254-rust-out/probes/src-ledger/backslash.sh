#!/usr/bin/env bash
# Two sources, `weird\name.loft` and `weird/name.loft`, made here because a checkout on Windows
# cannot hold the first.  Usage: backslash.sh <loft>.  The Rust prints "backslash file".
set -euo pipefail
if [ "${1:-}" = --help ]; then
  echo "usage: backslash.sh <loft>"
  exit 0
fi
loft=$(realpath "$1")
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cd "$dir"
mkdir weird
echo 'fn main() { println("backslash file"); }' > 'weird\name.loft'
echo 'fn main() { println("slash file"); }' > weird/name.loft
"$loft" 'weird\name.loft'
