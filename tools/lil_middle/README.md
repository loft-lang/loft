# lil_middle

Decides when each value is released and which binds copy, and applies the rewrites: the scope pass
and the passes after it.  It takes the image `lil_elab` writes and closes it, for `cgen` and `lil_vm`.

## Run it

```bash
lil_middle --close p.raw p.closed std.store     # the closed image
lil_middle --defs p.closed program std.store    # an image as text, to compare two of them
```

`std.store` is the image of an empty program before the scope pass; every program is read beside it:

```bash
LOFT_NO_TEXT_BORROW=1 LOFT_EMIT_PARSED=std.store loft empty.loft
```

| Mode | What it does |
|---|---|
| `--close` | writes the closed image |
| `--defs` | prints the program's functions and types in an image |
| `--scoped`, `--passed` | print the program after the scope pass, and after the passes behind it |
| `--batch-close` | closes a list of images, for `lil_check.py` |

| Exit | Meaning |
|---|---|
| 0 | the closed image is written |
| 2 | an image cannot be read; the message names it |

## Its tests

```bash
selfhost/bench/tool_tests.py lil_middle    # tools/lil_middle/tests, on the lil_middle this checkout uses
```

Each program there has to close to the functions that the Rust compiler has after its own passes.  GitHub offers a build of `lil_middle` only when
they pass.  The whole corpus is checked by `selfhost/bench/lil_check.py`.

Its entry is `selfhost/bench/lil_middle.loft`, on `selfhost/src`.
