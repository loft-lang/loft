# Where loft in loft writes other C than Rust

The goal is the same C, byte for byte, from the Rust compiler and from loft in loft, for a
whole program and for a file compiled alone, in every form ([README § The switch](README.md)).
The order they are taken in is [PORT_WORK.md](PORT_WORK.md).  This page holds the causes still open.  Remove a cause in the commit that ends it.

**State:** of 177 programs of the corpus 125 are the same, 50 differ and 2 are written by one side
only; of 7187 functions 7084 are the same.  Form `emit-c`, sources 711e42591b.

See one difference, with the step it comes from:

```bash
scripts/emit_compare.py --out DIR PROG.loft     # DIR/<nr>-<program>.diff and DIR/functions.tsv
scripts/emit_compare.py --out DIR --sample 60   # a spread over the corpus
```

A cell named by its rule is in the language suite (`rules/` or `attic/`).

## The table of type names

8. Rust's table ends with names loft in loft lacks (`short<0,true>`, `vector<short<0,true>>`):
   11 programs, 8 of them the same once it is gone.  Rust's compile to bytecode, which runs
   before `--emit-c`, may add them (`src/state/codegen.rs`, vector types); not proved.  Smallest:
   `2576-a-tuple-member-built-from-a-literal-is-freed-once`.  Belongs with the type numbers of
   @PLN253.

12. The same types under other numbers: the variants of a struct enum and the vectors over it
    (`a-walk-over-a-payload-a-record-returning-match-handed-down-keeps-its-vector`), the instance
    of a generic record (`a-generic-walk-copies-at-the-replace-as-its-concrete-twin-does`).
    Belongs with the type numbers of @PLN253.

## Differences that cost speed

9. **A constant vector answered by a function**: Rust keeps it as a constant store, loft in loft
   builds it on every call.  I-For cell `1695`, `tests/scripts/148`.  The compact layout of its
   records follows from it, which only loft in loft writes then.
10. **`inline` on different functions**: `1248b` has it only in loft in loft,
    `a-view-of-a-parameter-is-answered-as-its-borrow` only in Rust.
