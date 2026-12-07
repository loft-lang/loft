<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 F7 — a tuple with a text member, carried by value: the measurements

The candidate: a returned `(text, integer)` is carried as a value, as a returned
`(integer, integer)` already is, instead of being boxed into a `__tuple<…>` store record.
Five measurements, taken 2026-12-03 before any design: three for the payoff, two for the risk.
Probes and their runner: [probes/f7-tuple-by-value/](probes/f7-tuple-by-value/) (`run.sh
[loft]`).

## Why a heap tuple is boxed

`boxed_tuple_return` (`src/parser/definitions.rs`) boxes every tuple return whose members
carry a lifetime concern (`data::has_lifetime_concern`: a text, a record, a collection).  The
reason is reuse, not layout: the boxed return goes through the struct return's delivery, so
`@FR-F-Ret`'s guarantee — the caller owns what comes back, every heap member COPIED out —
comes for free.  A tuple of scalars was boxed too until #808 measured it ~87× slower than the
same tuple as a local; it has been carried by value since.

## The answer in one line

The `--ship` cost is not the boxing, and is cheap to remove without changing how tuples are
carried; by-value returns would retire a body of special cases on both backends, and the one
place they can go wrong is already known — handing the members' ownership up to the caller.

## M1 — the code that exists only for the boxed return

Functions that exist for it alone (lines measured by brace span):

| function | file | lines |
|---|---|---|
| `rewrite_tail_tuple_with_work_ref` | `src/parser/control.rs` | 218 |
| `promote_forward_tuple_returns` | `src/parser/passes.rs` | 43 |
| `unbox_stored_tuple_tail` | `src/parser/control.rs` | 39 |
| `promote_monomorph_tuple_return` | `src/parser/control.rs` | 39 |
| `deliver_tuple_call_leaf` (D5) | `src/parser/control.rs` | 37 |
| `rewrite_tuple_returns_with_work_ref` | `src/parser/control.rs` | 27 |
| `boxed_tuple_return` | `src/parser/definitions.rs` | 19 |
| `rewrite_tail_tuple_to_synthetic_struct` | `src/parser/control.rs` | 18 |
| `box_fn_tuple_return` | `src/parser/generics.rs` | 11 |

About 450 lines, plus the DECISION: `boxed_tuple_return` is asked at 15 sites — a named
function, a function type, a return type, an interface member and its default body, a
default-value function, four lambda paths, the forward-declaration pass, a monomorph, a
nullable slot — and each site that was missed was a defect (#1349 a lambda, #2190 a function
type, #2717 a forward member).  The scope pass and `use_analysis` match the
`synthetic_tuple_return` block by name.

What would stay: a tuple STORED in a vector or a struct field is a `__tuple<…>` record
whatever its return does, so `tuple_unbox`, `unbox_tuple_from_dbref`, `read_stored_tuple_var`
and most of the 40 `__tuple<` name tests serve both and remain.  If EVERY tuple return were by
value, the decision and its 15 sites would go with the functions above; if only some were,
they would stay.

## M2 — the history

Of 136 tuple issues (`gh issue list --search 'tuple in:title'`), 16 sit at the boxed heap
return by their titles, three bodies checked: #549, #941, #1109, #1123, #1139, #1349, #1350,
#1509, #1594, #1675, #1742, #1764, #2190, #2201, #2356, #2717.  Five are `silent-wrong`
(#1123, #1349, #1509, #1594, #1675).  This plan's D5 is the seventeenth.

## M3 — the cost per call

2·10⁷ calls of a function answering the same two values, best of three, the empty loop
subtracted; installed main 2026.11.20261130 (release).  All answer the hand sum.

| answer | interpreter | `--ship` |
|---|---|---|
| `(integer, integer)` — by value | 23 ns | ~0.4 ns |
| `text`, and an integer call | 165 ns | 12 ns |
| struct `{s: text, n: integer}` — boxed | 203 ns | 2 ns |
| `(text, integer)` — boxed, destructured | 210 ns | 32 ns |
| `(text, integer)` — boxed, read as `x.0` / `x.1` | — | 36 ns |
| the same tuple inlined, by value, no call | 117 ns | 19 ns |

- **`--ship`: the struct is 16× cheaper than the tuple, and cheaper than the by-value
  inline.**  The emitted C shows why: the struct return takes `@FR-R-Transient`'s twin
  (`n_f__tr0r`, the record in the frame arena, its text an arena view, the arena rewound each
  iteration), and the tuple return takes none — it mints a store record, copies the text in,
  and the caller copies it out again and frees both.  The decline census
  (`LOFT_TRACE_TRANSIENT=1`, `LOFT_DECLINE_CENSUS_FN`) names the two refusals: destructured,
  the caller's site declines "a root read outside its bind's block"; read by projection, the
  callee's twin declines "a choice between two transient values".  So the native payoff
  needs R-Transient to take tuples, not a new representation.
- **Interpreter: the boxed tuple costs what the struct costs.**  By value could reach the
  inline figure at best, ~2× on this loop; most of the remainder is the text copy the tuple
  literal makes (`tuples.md` `(T-Cons)`).

## M4 — the risk where tuples are already by value: locals

A tuple local with a text member is a value today.  Eight cases, each at N = 10⁵ and 10⁶, on
both backends: the answer against the hand value, and the program's peak RSS (a native build
made with `--out` and run alone — timing `loft --native` reads the C compiler's peak, which
hid a growing control).  The control keeps every text alive and grows (interpreter 34 → 52 MB,
native 4 → 22 MB), so a leak per iteration would show.

| case | answer | RSS 10⁵ → 10⁶ (interpreter / native) |
|---|---|---|
| reassigned in a loop | 7·N | flat / flat |
| a member returned early | 3·N | flat / flat |
| captured by a lambda, called twice | 8·N | flat / flat |
| destructured, the copy appended to | 5·N, source unchanged | flat / flat |
| stored in a vector, the local rebound | the stored text kept | flat / flat |
| passed by value to a parameter | 4·N | flat / flat |
| nested `((text, integer), text)` | 5·N | flat / flat |
| a local returned (boxed), destructured | 3·N | flat / flat |

All hold.  The by-value form is sound as a local.

## M5 — the risk at the boundary

A heap tuple already goes INTO a function by value: `(F-ParamTuple)` binds the parameter to
the argument's value, a 24-byte frame slot for `(text, integer)`, with an owned shadow only
when the body writes it.  It comes OUT boxed.  A by-value return is the mirror, and needs the
one step a parameter does not: the callee's members become the caller's, freed by the caller
and not at the callee's scope exit.  That step is where a bare heap tuple has failed before —
`box_fn_tuple_return`'s doc ("the callee could only hand up orphaned" text) and #2356 (a
lambda's bare `(integer, text)` answer leaked its text every call).  The text return's work
twin (`__wr`, the caller's buffer) is the existing handover to copy.

## What it leaves for the owner

1. **R-Transient for tuple returns** — DONE: the two declines above are taken
   (`tr_choice_of_two` in `src/c/body/transient.rs`: a choice between two transient records
   answers a pointer to the taken arm's record; and an `OpFreeRefIfDistinct` witness is no
   read of a root).  `--ship`, the same loop: read by projection 37 → 3.0 ns, destructured
   32 → 8.6 ns — the rest is the destructure binding `s` as an owned text (a copy and a free
   per iteration), which a struct field bound to a local (`s = p.s`) pays too.  Guards: the
   suite cell `rewrites/R-Transient/a-tuple-answered-by-a-choice-reads-as-built.loft` (values
   and leaks, both backends) and `tests/transient_tuple.rs` (the form, by function).
2. **By-value heap tuple returns** — a design (`design-protocol`): the payoff is M1 and M2 and
   at most ~2× on the interpreter; the risk is M5's handover, on both backends and in the
   store checker.  Worth deciding only for ALL tuple returns, since a partial one keeps the
   decision and its 15 sites.
