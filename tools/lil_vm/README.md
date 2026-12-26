# lil_vm

Runs a program: it writes the bytecode of a closed image and executes it.  It is the interpreter of
loft in loft.

## Run it

```bash
loft --emit-image p.img p.loft        # a closed image, by the Rust compiler
lil_vm --pure p.img p.loft            # run it
lil_vm introspect p.img --fn main     # its bytecode, slots and types
```

| Mode | What it does |
|---|---|
| `--pure` | runs the program, with the arguments that follow it |
| `introspect` | prints the sections of `loft introspect`; `--fn NAME` picks a function |
| `--dump` | prints the bytecode as `LOFT_LOG` shows it |
| `--batch-run` | runs a list of programs and tests, for `lil_check.py` |

| Exit | Meaning |
|---|---|
| 0 | the program ended well |
| 1 | an assertion or a `panic` stopped it |
| 2 | the image cannot be read; the message names it |
| 3 | the image uses something the bytecode writer does not carry, which the message names |

## Its tests

```bash
selfhost/bench/tool_tests.py lil_vm    # tools/lil_vm/tests, on the lil_vm this checkout uses
```

Each program there has to print and exit as it does in the Rust interpreter.  GitHub offers a build of `lil_vm` only when
they pass.  The whole corpus is checked by `selfhost/bench/lil_check.py`.

Its entry is `selfhost/bench/lil_vm.loft`, on `selfhost/src`.
