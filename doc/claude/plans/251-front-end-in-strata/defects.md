# @PLN251 — what the measurements found wrong

Every defect a probe of this plan met, in one list: the program, what each backend does, and
the step that removes it.  Measured on a debug build of the plan's branch
(`laptop-superinstructions`, 2026-12-18), `--interpret` and `--native`; a row says so where
only one was run.  Each probe is in [`probes/`](probes/) and carries its output in its header.

## By declaration order

The program is the same; only the order of its functions differs.  `@FR-F-Order` says the
order is not part of the program.

| # | Program | With the callee above | With the callee below | Step |
|---|---|---|---|---|
| 1 | `index_trust`, `index_trust_first`: `w[j - 1]` with `j = len(w)`, and a call between them that writes `w` | the read is `integer?`, `h(x: integer?)` is reached | the read is `integer`, `h(x: integer)` is reached and handed null: a wrong answer nothing reports | S2 |
| 2 | `hook_order`, `hook_order_first`: a function that returns a copy of a struct with a drop hook | four lines: the copy is dropped | three lines: the copy's hook never runs | O6 |
| 3 | `call_of_call_below`, `call_of_call_first`: `mk(3)()` | `c\|4\|5` | refused, `Expect token ;` | H2 |
| 4 | `const_arg_below`, `const_arg_first`: a constant handed to a function that only reads it | handed over in place | copied per call: a store, an append, a free.  The answer is the same | O6 |
| 5 | `cycle_order`, `cycle_order_swapped`: two functions that call each other | — | the member declared first takes the hidden result buffer; swapped, the roles swap.  The answer is the same | O3 |
| 12 | `param_default_below`, `param_default_first`: a parameter default that calls a function, `t: integer = twice(k)` | `p\|3:6\|3:40` | refused, `Unknown variable 'k'` | H2 |
| 13 | `field_default_below`, `field_default_first`: a vector field default that calls a function, `ids: vector<integer> = mk()`, the struct above the function | `f\|1\|3\|9` | refused, `Tuple types require at least 2 elements`.  A scalar default (`y: integer = base() + 1`) runs in this order | H2 |
| 14 | `par_worker_below`, `par_worker_first`: a `par` worker that writes its own copy of its input | `w\|204\|1\|3` | refused, "par() worker whole writes captured `e`": a write the worker does not make | O6 |

Rows 12 to 14 were met by the walk-order twins of step O0 (the numbers go on from the
second table).

The order twin ([`probes/order_twin.py`](probes/order_twin.py)) reverses the functions of
every program and compares what it prints, on `--interpret` only:

- `tests/scripts`: 10 of 400 programs differ, 6 of 394 with only adjacent functions swapped
  ([`order_twin.scripts.tsv`](probes/order_twin.scripts.tsv)).  Read by hand: a compiler
  panic `Unknown definition` (`1357-…`), an exit code 0 that becomes 1 (`157-range-arith`),
  `f#read` refused as an unknown loop attribute; `store_iter_scratch` differs only by a
  bytecode position it prints, which the tool has to mask.
- the language suite: 108 of 1,819 runnable cells differ
  ([`order_twin.suite.tsv`](probes/order_twin.suite.tsv)), sorted by the first line each
  prints and not read further: 18 parse refusals, 10 names not known, 15 locals given
  another type, 23 gained diagnostics, 15 failed assertions of the cell's own, 9 wrong
  releases of a store (`a store was freed twice`), 15 compiler panics (10 at one line of
  `state/codegen.rs`), 5 changed exit codes.  Two read by hand: a generic called from a
  function above it, at a `text` instance, stops the compiler with `Too few parameters on
  i_4text_n_pick`; an enum value written bare is `Unknown variable` when the enum and the
  callee that types it lie below.

Steps H2 and O6 remove these; step T2 keeps the count as a ratchet, each row read before it
is counted.

## By where a value is stored

One pair of types, stored without an `as` at different places
([`probes/conv_matrix.py`](probes/conv_matrix.py), results in
[`conv_matrix.tsv`](probes/conv_matrix.tsv); the matrix ran on `--interpret`, the cells below
on both).

| # | Program | What happens | Step |
|---|---|---|---|
| 6 | an integer, float, text, character or enum into a `boolean` parameter, return, yield, field or element (`bool_char_slots`) | taken as "is not null": `flag(0)` is `true`.  The same store into a declared local is refused | S5 |
| 7 | an integer into a `character` parameter, return, field or element | taken; `55296`, no code point, is an empty character.  Refused at a local | S5 |
| 8 | a character into an `integer` local | refused, though every other store takes it | S6 |
| 9 | a character into a `u8` slot, `'€'` (8364) | a parameter and a return hold 8364; a field, an element and an assignment hold 0; a local refuses.  Only the nullable slots answer null, as `(I-Narrow-Opt)` says | S6 |
| 10 | an assignment to a NULLABLE field, `x.f = a`, where the value needs a conversion | no conversion is made.  `--interpret`: an integer into `float?` stores its bits (`0.000…`), a `single` into `float?` reads `null`, an enum or a character into `integer?` reads `i64::MIN + n`, a number into `boolean?` reads `false`, a text into `boolean?` panics (`index out of bounds`, `database/allocation.rs`).  `--native`: each is refused, `a float expected, a Int found`, but for the character, which reads 8364.  The dense field and the literal `F { f: a }` convert on both | S7 |
| 11 | a character into a `text` local, `b: text = ch` | `--interpret` prints `null`; `--native` refuses, `a text expected, a Char found`.  Every other store refuses the pair | S7 |

LOFT_OPERATORS.md § Type-conversion rules says a conversion's mode "depends on the types
involved, not on the context".  Rows 6 to 11 are where that is false today; after S5 to S7
the matrix is its check.

## Not explained

- `selfhost/bench/lil_elab.loft` aborts (SIGABRT) under this debug build's `--check`, with or
  without any measurement switch.  Not looked into; it is why `lil_elab` is "not measured" in
  the censuses of steps S2 and S4.

## Not defects, but found beside them

- Two definitions that differ only by an integer's range (`t(u16)` beside `t(integer)`) make
  every call with a narrower argument `ambiguous-call` (`range_tie`): by design today, and
  what alternative E of step S4 moves to the declaration.
- An integer into `float` rounds above 2^53 and into `single` above 2^24
  (`implicit_conversions`): accepted, ruling R4.
