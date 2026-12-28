#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# Build one check tool in an `ubuntu:26.10` container, for `tools-build.yml`.
#
#   docker run ... -v "$PWD:/loft" -w /loft -v <older libraries>:/older:ro ubuntu:26.10 \
#     bash scripts/tools_build_in_container.sh NAME
#
# The C compiler and the objects are the container's.  The link reads libc and libm from /older,
# the libraries of an older system: a program takes the newest version of each function that the
# library it is linked with has, and starts only where that version exists.
set -euo pipefail
case "${1:-}" in -h|--help|"") sed -n '5,/^set /{/^set /d;p}' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;; esac
[ -f /older/libc.so.6 ] || { echo "no C library in /older" >&2; exit 1; }
apt-get update -q
DEBIAN_FRONTEND=noninteractive apt-get install -qy --no-install-recommends \
  ca-certificates gcc git libc6-dev python3 zstd
cc --version | head -1
git config --global --add safe.directory "$PWD"
# These two are linker scripts that name the libraries.  `libc_nonshared.a` stays: it belongs to
# the headers.
for script in /usr/lib/x86_64-linux-gnu/lib{c,m}.so; do
  text=$(sed -E 's#[^ ]*/(libc\.so\.6|libm\.so\.6|libmvec\.so\.1|ld-linux-x86-64\.so\.2)#/older/\1#g' "$script")
  printf '%s\n' "$text" > "$script"
done
# The C compiler peaks near 9 GB on the generator; the cap leaves the 15 GB runner room.
ulimit -v 13000000
python3 scripts/lil_tools_publish.py --build "$1"
