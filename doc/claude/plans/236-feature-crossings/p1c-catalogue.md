<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 P1c — the catalogue pass, and the feature & docs check of P0 and P1

Every claim the catalogue and the user docs make about this plan's families, run as a probe on
both backends with its answer written first (§ Feature & docs check), in four sweeps: recursive
types, field links and record update; user operators and collections; presence, narrowing and
match completeness; recursion depth, writes that do not land, and libraries.  Probes:
`scratchpad/docs-check/a1`–`a4` of the session that ran it; the ones that graduate are copied
here with their fixes.

## What it found

About 160 claims.  Most hold.  The rest:

- **Stale or wrong doc claims, fixed** (commits `c0b04cb3f9`, `52431a667e`): formal
  `(Op-Bound)` and `(E-Eq)`; `INTERFACES.md` (reserved `sum_of`, Python-style comprehensions,
  unary minus, Q6); `LOFT_DATA.md`, `LOFT_CONTROL.md`, `LOFT_OPERATORS.md`, `LOFT.md`,
  `LOFT_DECLARATIONS.md`, `LOFT_DESIGN.md`, `STDLIB.md`, `STDLIB_RUNTIME.md`, `CAVEATS.md`,
  `DIAGNOSTICS.md`, formal `(F-Package)`'s directive list, the vs-Rust page, the `loft-write`
  skill, OCAML_BAR A5 / C6 / H1 / H8, LUA_BAR LF1.
- **Catalogue**: @F2, @F6, @F7, @F21, @F29, @F37, @F44, @F47, @F128 edited; @F129 (`x!`) opened;
  @F53's depth sentence waits for D4's fix, since it is false on `--native` until then.
  @F12, @F14, @F16, @F26, @F30 hold claims about our families but are the `tuxedo-loft4`
  stream's to edit.
- **Language defects** — fixed in this plan before P2 (§ In-plan policy):

| ID | Defect | Backend | Probe |
|---|---|---|---|
| D1 | `loft test --native` reports an `exit(n)` test as `native run failed (exit 1)`, not `exit(n)` | C | `a3/p25_exit_in_test.loft` |
| D2 | a halt in a function returning `text` loses its `in fn … ← called from` chain | C | `a3/p26e_chain_text.loft` |
| D3 | a generic enum's variant as an update base: a cure that is itself refused, and a self-contradicting message (`…must be a P … got P`) | both | `a1/d09_generic_variant.loft`, `a1/d12_generic_variant_typed.loft` |
| D4 | a development `--native` build passes the 10 000-call limit when the result is a text, tuple or struct (`--native-debug`: SIGSEGV) | C | `a4/r12`–`r14_*_nontail.loft` |
| D5 | a tail self-call returning `(text, integer)` is neither jumped nor warned about, against `(R-TailSelf)` | both | `a4/r11_tuple_text.loft` |
| D6 | a narrow-slot store with `else` still logs `range_defaulted`, against `(E-Report)` | both | `a4/w8/w8_narrow_else_log.loft` |
| D7 | a bare library builder call whose result meets only stdlib operations is an internal compiler error (`Incorrect var w#index[65535]`) | both | `a4/bn/fx/app/q.loft` |

- **The owner's calls** — § Candidates C6, C7, C8.

## The retroactive check of P0

P0's subject was @PLN231's four features; their catalogue claims are the ten issues the
`tuxedo-loft4` stream is updating.  P0's own published claims — every command and flag the
method names — were run and hold.  One gap was this plan's own: `(F-Order)` named no
neighbour, so the walk could not queue its crossings; it now names fourteen, with fifteen
ledger rows (`b618aae2ed`).
