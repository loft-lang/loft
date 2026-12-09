#!/bin/bash
# Printing a missing number on purpose, with a text in its place (families.md § Under W).
cd "$(dirname "$0")"; T=$(mktemp -d)
echo "python $(python3 fallback.py)"; echo "node   $(node fallback.js)"; echo "ruby   $(ruby fallback.rb)"
echo "java   $(java Fallback.java 2>/dev/null)"
rustc -o $T/r fallback.rs 2>/dev/null && echo "rust   $($T/r)"; rm -rf $T
