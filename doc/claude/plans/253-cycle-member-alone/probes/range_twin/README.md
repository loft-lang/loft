# A lone file lacks the second form of a function

`q::many` calls `mk` in a walk `for i in 0..n % 5`, and `mk` calls `p::use_it`, which calls `many`:
a circle over both files.  The whole build makes a second form of `mk` for small numbers
(`n_mk…__rg`, `@FR-R-Range`) and two forms of the walk; `q` built alone, with `p` placed from its
header, makes neither.  Both programs answer `18 9`.  Without the circle, `use_it` answering `n + 1`,
the two units are equal.

From the root of the repository; `U=q` answers "q: 82 lines differ", `U=p` "p: equal":

```bash
( L=$(realpath target/release/loft); U=q; here=$PWD/doc/claude/plans/253-cycle-member-alone/probes/range_twin; w=$(mktemp -d); mkdir "$w/hdr" "$w/held"
cp -r "$here/lib" "$here/main.loft" "$w/"; cd "$w"
printf 'use per_file_unit_0;\n\nfn main() {\n}\n' > alone.loft
export LOFT_NO_CACHE=1 LOFT_C_UNITS=1 LOFT_TIMEOUT=60
echo "answers: $("$L" --interpret --lib lib main.loft)"
LOFT_WRITE_HEADERS=$w/hdr "$L" --lib lib --native-emit whole.c main.loft
for f in hdr/*; do case $(basename "$f") in "$U".hdr*) ;; *) cp "$f" held/;; esac; done
LOFT_PLACE_OVER_PARSED=1 LOFT_LONE_MEMBER=1 LOFT_UNIT_USE="per_file_unit_0=$U=$w/lib/$U.loft" \
  LOFT_HEADERS=$w/held "$L" --lib lib --native-emit alone.c alone.loft
python3 "$here/../cycle_member/units.py" u whole whole.c > /dev/null; python3 "$here/../cycle_member/units.py" u alone alone.c > /dev/null
if [ ! -f "u/whole.$U.c" ] || [ ! -f "u/alone.$U.c" ]; then echo "$U: a unit is missing"
elif cmp -s "u/whole.$U.c" "u/alone.$U.c"; then echo "$U: equal"
else echo "$U: $(diff "u/whole.$U.c" "u/alone.$U.c" | grep -c '^[<>]') lines differ"; fi
rm -rf "$w" )
```
