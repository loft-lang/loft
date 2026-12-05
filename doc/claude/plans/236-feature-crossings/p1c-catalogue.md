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
  @F53's depth sentence waits for D4's fix to reach `main` (`3d095bda94`, after 2026.12.0), since
  it is false on `--native` there until then.
  @F12, @F14, @F16, @F26, @F30 hold claims about our families but are the `tuxedo-loft4`
  stream's to edit.
- **Language defects** — fixed in this plan before P2 (§ In-plan policy); all seven fixed on
  `tuxedo-loft2`, each on both backends with a guard that fails on main:

| ID | Defect | Backend | Probe | Fixed — guard |
|---|---|---|---|---|
| D1 | `loft test --native` reports an `exit(n)` test as `native run failed (exit 1)`, not `exit(n)` | C | `a3/p25_exit_in_test.loft` | `e1532310a9` — `tests/exit_codes.rs::an_exit_in_a_test_names_its_code_on_both_backends` |
| D2 | a halt in a function returning `text` loses its `in fn … ← called from` chain | C | `a3/p26e_chain_text.loft` | `3d095bda94` (with D4) — `tests/runtime_errors.rs::a_frame_is_kept_whatever_the_function_answers` |
| D3 | a generic enum's variant as an update base: a cure that is itself refused, and a self-contradicting message (`…must be a P … got P`) | both | `a1/d09_generic_variant.loft`, `a1/d12_generic_variant_typed.loft` | `2d8978a545` — suite `operational/E-Record/a-generic-variants-*.loft` (2) |
| D4 | a development `--native` build passes the 10 000-call limit when the result is a text, tuple or struct (`--native-debug`: SIGSEGV) | C | `a4/r12`–`r14_*_nontail.loft` | `3d095bda94` — the D2 guard's depth cells (9 998 answers, 9 999 halts) |
| D5 | a tail self-call returning `(text, integer)` is neither jumped nor warned about, against `(R-TailSelf)` | both | `a4/r11_tuple_text.loft` | `7a3b5b41d4` — suite `rewrites/R-TailSelf/a-tuple-tail-in-an-arm-is-a-jump-to-any-depth.loft` |
| D6 | a narrow-slot store with `else` still logs `range_defaulted`, against `(E-Report)` | both | `a4/w8/w8_narrow_else_log.loft` | `3fc54ce3b8` — `tests/runtime_logging.rs::a_narrow_store_with_an_else_reports_nothing` |
| D7 | a bare library builder call whose result meets only stdlib operations is an internal compiler error (`Incorrect var w#index[65535]`) | both | `a4/bn/fx/app/q.loft` | `d912adceb2` — `tests/builder_trigger.rs::a_bare_builder_alone_loads_the_library` |

- **The owner's calls** — § Candidates C6, C7, C8, all settled.

## loft4's issues — our families' claims

@F12, @F14, @F16, @F26 and @F30 were the `tuxedo-loft4` stream's to bring up to date first; all
five were edited by 2026-11-30, so their claims about our families were run on 2026-12-03, each
probe's answer written before it ran, on `main` 0526fcd0e2 (2026.11.20261201) and on
`tuxedo-loft2`, interpreter and `--native`, with the leak checks on.  Probes and runner:
[probes/p1c-loft4/](probes/p1c-loft4/) (`run.py <loft> …`).  The issues stay loft4's to edit;
the updates below go to that stream.

| Issue | Family | Claims run | Measured | Stale or missing | Update |
|---|---|---|---|---|---|
| @F12 | P4 record update | 10 — the example; the copy keeps its base and leaks nothing (a text and a vector field); a `const` field refused; `..base` last; a base of another type and a nullable base refused; a variant base as a local and as `..(s as Circle)` inside `if s is Circle`; an enum-typed base refused; shorthand inside an update | all hold | missing: a field holding its own type (P2) | none |
| @F14 | P2 recursive types | the example | holds | missing: a variant holding its own type (`Cons { next: List? }`) (P2) | none |
| @F16 | P8 recursion depth | the example; an ignored result is silent | both hold | missing: a tail self-call runs to any depth (P8) | none |
| @F26 | P5 user operators | 9 — the example; `operator compare` gives `<` `>` `<=` `>=`; `plus` / `minus` / `times` / `negate` under `Addable` / `Subtractable` / `Numeric`; `text` not `Addable`; `to_text` and `"{x:j}"`; collections `Printable`; the scalars satisfy all four; an interface is no type; a sub-interface with a default body | 6 hold.  The refusal is quoted short: it ends *"missing `operator plus(self: text, other: text) -> text`"*.  `"{x:j}"` beside `operator to_text` prints `to_text`'s answer on main, the JSON the issue promises on this branch (C11, 4f5f286475); a `hash` is not `Printable` on main, is here (F6, 0cf1d49f1e) | the quoted message | the quote now gives the whole message (owner, 2026-12-03).  The other two become true when C11 and F6 reach main |
| @F30 | P6 presence and narrowing | 11 — the example; the boolean forms; `as Circle?`; a bare cast warns; no warning in four narrowed positions; the expression form's message; the two working spellings; alternations binding different names or types refused; a capture's shadow handed back | 9 hold.  (a) "or after ruling out every other variant" does not hold: `if s is Square \| Dot { return … }`, its `else`, two guards, `\|\|` and nested `is not` all still warn; (N-Guard) narrows to the NAMED set only, so the sentence promises more than the rule — candidate F8.  (b) the `match` spelling `match c { Circle { radius } => radius, Square { side } => side }` is refused (`missing: Dot`) where its comment says `5` | (a), (b) | (a) dropped from @F30 (owner's ruling on F8, 2026-12-03); (b) `Dot => 0` added (owner, 2026-12-03; answers `5` on main and here, both backends) |

## The retroactive check of P0

P0's subject was @PLN231's four features; their catalogue claims are the ten issues the
`tuxedo-loft4` stream is updating.  P0's own published claims — every command and flag the
method names — were run and hold.  One gap was this plan's own: `(F-Order)` named no
neighbour, so the walk could not queue its crossings; it now names fourteen, with fifteen
ledger rows (`b618aae2ed`).
