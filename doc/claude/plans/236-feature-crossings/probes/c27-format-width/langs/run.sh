#!/bin/bash
# What a type's own formatting receives of a hole's spec, and where a size goes (c27-format-width.md).
cd "$(dirname "$0")"; T=$(mktemp -d)
echo "python $(python3 formatter.py)"
cp formatter.go $T/ && (cd $T && echo "go     $(go run formatter.go 2>&1 | tr '\n' ' ')")
rustc -o $T/r formatter.rs 2>/dev/null && echo "rust   $($T/r)"
echo "java   $(java Formatter.java 2>/dev/null)"; rm -rf $T
