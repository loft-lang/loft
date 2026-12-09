#!/bin/bash
# An explicit conversion to text of a missing number and of a missing string (families.md § `as text` on a nullable).
case "${1:-}" in -h|--help) sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0 ;; esac
cd "$(dirname "$0")"; T=$(mktemp -d)
echo "python $(python3 conv.py)"; echo "node   $(node conv.js)"; echo "ruby   $(ruby conv.rb)"
echo "java   $(java Conv.java 2>/dev/null)"
echo "rust   $(rustc -o $T/r conv.rs 2>&1 | grep -m1 -E '^error')"; rm -rf $T
