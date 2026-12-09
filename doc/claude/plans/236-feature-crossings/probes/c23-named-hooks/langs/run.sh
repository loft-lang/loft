#!/bin/sh
# @PLN236 C23 — what `next` is in other languages (c23-named-hooks.md § Against other languages).
# Each program prints whether `next` steps (two calls, two items), the word for the position
# after the last item, and whether a type's own `next` method takes the step over.
case "${1:-}" in -h|--help) sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0 ;; esac
set -e
cd "$(dirname "$0")"; T=$(mktemp -d)
python3 p.py; node p.js
rustc -O -o "$T/prs" p.rs 2>/dev/null; "$T/prs"
g++ -std=c++17 -o "$T/pcpp" p.cpp; "$T/pcpp"
javac -d "$T" P.java 2>/dev/null; java -cp "$T" P 2>/dev/null
go run p.go; ruby -rstringio p.rb; php p.php
perl -e 'open(my $f, "<", \"abc"); my $c = getc($f); print "perl getc $c | tell ", tell($f), "\n"'
rm -rf "$T"
