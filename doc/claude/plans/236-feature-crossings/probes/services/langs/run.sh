#!/bin/bash
# One variable set to the empty text, one unset, read in eight languages (families.md § The services).
case "${1:-}" in -h|--help) sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0 ;; esac
cd "$(dirname "$0")"; T=$(mktemp -d); export LOFT_S09_EMPTY=; unset LOFT_S09_UNSET
echo "python $(python3 env.py)"; echo "ruby   $(ruby env.rb | tr '\n' ' ')"
rustc -o $T/r env.rs 2>/dev/null && echo "rust   $($T/r)"; gcc -o $T/c env.c && echo "c      $($T/c)"
echo "go     $(cd $T && cp "$OLDPWD/env.go" . && GOFLAGS=-mod=mod go run env.go 2>&1)"; echo "node   $(node env.js)"
echo "java   $(java Env.java 2>/dev/null)"; rm -rf $T
