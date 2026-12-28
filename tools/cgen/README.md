# cgen

Writes the C of a loft program.  It is the C generator of loft in loft: the last of the steps that
the Rust compiler does in one (`loft --native-emit`).

## Run it

```bash
loft --emit-image p.img p.loft          # the program as an image, by the Rust compiler
cgen p.img p.c src/c                    # its C; src/c holds the runtime headers it reads
```

An image of the loft tools serves as well: `lil_elab --emit-raw`, then `lil_middle --close`.

| Option | What it writes |
|---|---|
| `--ship` | the unit of a shipped program (`loft --ship`) |
| `--tests` (after `src/c`) | the program's tests instead of its `main`; `--fn NAME` picks one, `--expect-fail NAME:TEXT` names one that has to fail |
| `<image> <out> --layer NAME` | what one analysis of the generator found, a line for each function, for `cgen_survey.py --layer` |

| Exit | Meaning |
|---|---|
| 0 | the C is written |
| 2 | an image, a header or a directory cannot be read; the message names it |
| 3 | the program uses a construct the generator does not carry, which the message names, or the file cannot be written |

## Its tests

```bash
selfhost/bench/tool_tests.py cgen       # tools/cgen/tests, on the cgen this checkout uses
```

Each program there has to give the C that the Rust compiler writes for it, byte for byte.  GitHub
offers a build of `cgen` only when they pass.  The whole corpus is checked by
`selfhost/bench/cgen_survey.py` and `lil_check.py`.

Its source is `selfhost/front/cgen.loft`, on the library `lib/loft_cgen`.
