# lil_elab

Reads a loft program, checks its names and types, and writes its image as it is before the scope
pass.  It is the front end of loft in loft, and the first of its steps.

## Run it

```bash
lil_elab --emit-raw p.raw p.loft std.store    # the program's image, or its diagnostics
lil_elab --defs p.raw program std.store       # an image as text, to compare two of them
```

`std.store` is the image of an empty program before the scope pass; every program is read beside it:

```bash
LOFT_NO_TEXT_BORROW=1 LOFT_EMIT_PARSED=std.store loft empty.loft
```

| Mode | What it does |
|---|---|
| `--emit-raw` | writes the image; takes `--lib DIR`, `--project DIR`, `--no-warnings`, `--deny-warnings`, `--ship` |
| `--defs` | prints the program's functions and types in an image |
| `--batch-tests` | elaborates a list of programs, for `lil_check.py` |

| Exit | Meaning |
|---|---|
| 0 | the image is written |
| 1 | the program has errors, which are printed; no image is written |
| 2 | a file or an image cannot be read; the message names it |

## Its tests

```bash
selfhost/bench/tool_tests.py lil_elab    # tools/lil_elab/tests, on the lil_elab this checkout uses
```

Each program there has to give the functions and types that the Rust front end has for it, and a
program with a mistake its message and no image.  GitHub offers a build of `lil_elab` only when
they pass.  The whole corpus is checked by `selfhost/bench/lil_check.py`.

Its entry is `selfhost/bench/lil_elab.loft`, on `selfhost/src`.
