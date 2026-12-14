#!/bin/bash
# A missing text in a string interpolation, in six languages (families.md § A nullable value in a hole).
case "${1:-}" in -h|--help) sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0 ;; esac
cd "$(dirname "$0")"; T=$(mktemp -d)
echo "python $(python3 hole.py)"; echo "node   $(node hole.js)"; echo "ruby   $(ruby hole.rb)"
echo "go     $(cd $T && cp "$OLDPWD/hole.go" . && go run hole.go 2>&1)"; echo "java   $(java Hole.java 2>/dev/null)"
echo "rust   $(rustc -o $T/r hole.rs 2>&1 | grep -m1 -E '^error' )"; rm -rf $T
