# Answers that hold the record their reference names

286 programs: 22 callees (the first half of a name) by 13 ways to take the answer (the second half).
Each is right when it prints `r=70 12 10`, or when it is refused with "would outlive the record it names"
((H-RefHome), doc/claude/formal/heap.md).

`verdicts.tsv` has each program's verdict on the interpreter with `LOFT_STRICT_STORES=1 LOFT_POISON=1`:
118 `ok`, 147 `refused`, 21 `WRONG` (accepted, and another value or a read after a release).
`gen.py` writes the programs again.
