#!/bin/sh
# Q14 in two library files (README § Open design questions, Q14): `apply` calls through a
# function value; `wide::three`, in a file `apply` does not use, takes three text buffers, so
# the whole build gives `apply`'s call three and `apply` built alone gives it one; C writes none.  Both answer
# `[4p] [7big] [2mid] 21 68` and read `apply: ... 0 differ`; LOFT_NO_FNREF_TEXT_DROP=1 shows the difference.
# Usage: run.sh <loft binary> <scratch dir>   (PYTHON names a python with tomllib, 3.11+)
if [ "$1" = "--help" ] || [ $# -lt 2 ]; then
  echo "usage: run.sh <loft binary> <scratch dir>"
  [ "$1" = "--help" ]; exit $?
fi
here=$(cd "$(dirname "$0")" && pwd)
cd "$here" && "${PYTHON:-python3}" ../unit_alone.py "$1" "$here/whole.loft" "$2" --lib lib -j 1 --show 8
