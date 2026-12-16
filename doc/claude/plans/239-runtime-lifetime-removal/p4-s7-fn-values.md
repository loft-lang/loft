<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 P4 S7 — a call through a function value owns its answer

**Status: step 1 built, step 2 in progress (lambdas copied; six kept, and minting exits left); steps 3–4 left.**  The step that removes M11 (RUNTIME_LIFETIME.md § What M11
answers): `fnref_bufs`, `fnref_calls`, `release_fnref_bufs`, `fnref_borrowed_return`,
`disown_fnref_buf`, `hand_up_returned` and the hand-up leg of `OpFreeRefOrHandUp` in the
interpreter; `loft_fnref_minted`, `_hold`, `_buf`, `_mint`, `_adopt` and `_release` in the C
runtime, their emitters in `src/c/fnval.rs`, `src/c/body.rs` and the `par` workers
(`src/c/body/par.rs`); the port's twins of each.

## The invariant

**The body a function value names answers, on every exit, the store of the caller's return
buffer.**  A call through a value then has one static answer: the caller owns its buffer, and
the buffer is the result.  Nothing is compared, stamped or handed up at run time.

## What the probes show

[`a1-returned-values-never-alias.loft`](probes/p4s7/a1-returned-values-never-alias.loft) and
[`a2-exits-outside-the-buffer.loft`](probes/p4s7/a2-exits-outside-the-buffer.loft), both
hand-computed and measured on both backends (`1 2 0 0 0 | 11 22 33 44 55`, `2 3 7 0 7`):

- **A returned value never aliases its source**, through a direct call or a value: a write
  through the result leaves the argument and the capture as they were.  So a copy at an exit
  is not observable, and the copy the convention adds changes no answer (C122: the contract is
  the semantics).
- **A lambda answering its capture already copies into its buffer**
  (`materialized_view_return` in `n___lambda_main_0`).  Captures need nothing new.
- **A named function taken as a value borrows**: `proj` is `-> In["p"]`, `whole` is
  `-> H["p"]`.  Today the call's bind copies (`CopyRefOrNull`), and whether it may then free the
  source is the per-run marker `fnref_borrowed_return`.
- **Three exits answer a store outside the buffer:**
  - a parameter answered whole or by projection (`proj`, `whole`, `pick`'s first arm);
  - a returned local whose bind is a call handed another buffer (`local`: `r = mk(n, __ref_1)`
    where `r` is the hidden buffer itself);
  - an arm of a choice that mints into its own temp (`pick`'s second arm, `__ref_1`, released
    after by `OpFreeRefIfDistinct(__ref_1, __ret_1)`).

## How many

Over the corpus (`scripts/corpus_files.sh`, `introspect`), the functions named as a value
without a closure, one per program and definition: 535 answer a scalar, 56 a text, 16 a text
that borrows a parameter, 222 a heap value that borrows nothing, and **66 a heap value that
borrows a parameter (32 programs)** — the value bodies step 1 adds.  The function type of the
value carries the borrow (`reference(909, deps { items: [0] })`), so the count reads it there.

## The build

1. **The value body.**  A definition taken as a value is compiled, for that use, as the
   twin that answers in its buffer: `variants::copy_variant` over every parameter its return
   names (P4 S5's `Assumption::Copied`, registry key `(def, mask)`), so a parameter exit copies
   into `__retbuf`.  `FnRef` names that twin; a direct call keeps the shared body.  A function
   whose return names no parameter is its own value body.
   The site is `Parser::fn_value_def` (`src/parser/place_values.rs`), which already names a
   twin for a value of a place-returning function (`__pv_<name>`); the copy body is a second
   twin kind there.  `copy_variant` runs on the IR after parsing, so the parser names the
   twin and the variant pass gives it its body.
   *Record (2026-12-16) — built.*  The parser names `__vb_<name>` (a body calling the origin)
   for a function that is not a lambda, has no `&` parameter, was not compiled by another
   load, and answers a record whose deps name a visible parameter;
   `variants::fill_value_bodies` refills it with the origin's body and `copy_body` before the
   scope pass (`LOFT_NO_VALUE_BODY=1` names none; `LOFT_VALUE_BODY=report` prints each).  The
   port mirrors it in `scope_variants::fill_value_bodies`, finding the origin by the name.
   The runtime half (M11) still stands: the caller copies the answer from its own buffer.
   Measured: the language suite on both backends (4684 runs), the scope gate on the 25
   programs with a borrowing value (no new difference against the switch off), lil_check on
   those programs and on the cell `F-Return/a-function-value-that-answers-its-parameter-…`.
   Lambdas are left to step 2: their body is only called through a value, so it is rewritten
   in place rather than twinned.
   *Record (2026-12-16) — a leak in this step.*  The value's function type still named the
   parameter, so the caller read the copy as a borrow and released nothing: 1000 calls through
   `g = proj` held 1000 stores, which only a lowered ceiling shows (the cell now carries
   `@STORE_LIMIT: 200`).  The type of a value whose body answers a copy names no written
   parameter (`Parser::answers_its_buffer`, read by `published_ret_type` and
   `fn_value_return`; the port's `el_ex_closure::lambda_value_type`).
2. **Minting exits build into the buffer.**  In a value body, a call whose answer reaches an
   exit is handed `__retbuf` as its buffer (the rebind-as-buffer pass, `@FR-O-Buffer`), and a
   choice arm's temp is the buffer.  An exit that still answers another store after this
   copies, as a parameter exit does.  Measure first: the exits of every value body, by kind,
   over the corpus (`LOFT_LOG=static` lists lambda bodies, which `introspect` leaves out).
   *Record (2026-12-16) — the census, and lambdas.*  A probe in `release_fnref_bufs` classed
   each answer of a call through a value over the language suite on the interpreter: 55657
   the caller's buffer, 30903 minted by the callee, 24 null, **2433 borrowed** — 2364 of them
   from lambdas.  `fill_value_bodies` now copies a lambda's own body as it copies a value body
   (the lambda's type publishes no parameter either), and the borrowed answers fell to 551.
   What still borrows: lambdas whose answer is no record (a keyed or vector element, a
   collection — the `fn(v) -> vector<…>` and keyed-accumulator shapes), and named functions
   a value body does not take: a `&` parameter (`n_rkid`, `n_lkid`, `n_child`), a generic
   instance answering its keyed accumulator (`n_addi`, `n_adds`, `n_addh`), and an element
   read (`n_first`, `n_second`, `n_elem`).  `LOFT_VALUE_BODY=report` names the kept lambdas
   (six over the corpus: five answer a parameter that is no record, one writes the
   parameter's slot).  Each of these is closed before step 3, whose caller no longer asks the
   run time.
3. **The caller adopts.**  With every value body answering its buffer, the call site's buffer
   is the result: its bind takes it (no `CopyRefOrNull` from a borrowed source), and an unbound
   result is freed plainly.  Then M11's interpreter half goes, then the C half, the `par`
   workers with it, one commit each, each against the cells below.
4. **The rule.**  `(L-FnValue)` or the rule a function value's call cites gains the sentence:
   a call through a function value answers a value the caller owns.

## Cells

The loft#1185 and @PLN150 cells (a forwarder over a capture-returning lambda, the 70000-call
loop that exhausted the store table), the two probes above as suite cells, and one cell per
exit kind of step 2.  Red: a store a call through a value returned owned by nobody (a leak or a
watermark that grows per call) or freed by two frames.

## Cost

A copy at each borrowing exit of a function taken as a value, and only on calls through the
value.  P4's gate prices it on the tester laptop (`--ship`) before step 3 lands.
