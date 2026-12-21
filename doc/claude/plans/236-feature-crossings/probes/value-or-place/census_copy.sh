#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN236 value-or-place census: copy the trees a package census reads into DEST, side by side
# as they sit in the workspace, so `path =` dependencies between them still resolve and no
# `loft --check` writes into another project's tree.  Usage: census_copy.sh DEST TREE...
case "${1:-}" in -h|--help|"") echo "usage: census_copy.sh DEST TREE..."; exit 0;; esac
dest="$1"; shift
mkdir -p "$dest"
for t in "$@"; do
  rsync -a --delete --exclude .git --exclude target --exclude native-auto --exclude .loft \
    "$t/" "$dest/$(basename "$t")/"
done
