<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 C4 — does where an item is declared change what a program means?

The owner took candidate C4 on 2026-11-30: a program means the same whatever order its items
are declared in.  It is `formal/calls.md` `(F-Order)`, which extends `@C168` from functions to
every item.  This page records how loft fared when the rule was written.

**Answer: well.**  Of 44 cells, 42 answered the same in both orders, in value and in
diagnostics, on the interpreter (strict stores, poison, leak check) and on the C backend.  The
other two were one deliberate refusal at two sites, the deviation `D-call-33`
([loft#2717](https://github.com/loft-lang/loft/issues/2717)): a tuple return or a `&(…)`
parameter refused a member type declared later in the file.  It was fixed the same day, and
its own 15-cell matrix found two internal compiler errors of the same class (a generic
`-> (T, S)` instance, a `for` over `vector<(S, …)>`), fixed with it: every cell is now
order-independent ([formal/calls-history.md § D-call-33](../../formal/calls-history.md)).

## The matrix

Each cell is one program whose items are declared once AFTER their first use and once BEFORE
it, with a hand-computed expected output, run by `scripts/probe-matrix --backend both` with a
control cell that must fail.  The use sites were chosen from the shapes of the 17 closed
order-dependent defects listed in @C168's record, and from the plan's families.  Sources:
[probes/c4-declaration-order/](probes/c4-declaration-order/) (`gen.py` writes both orders).

| Item declared late | Used as |
|---|---|
| struct | field type, vector element, hash element, parameter, return, nullable return, tuple member of a return (refused), `&(…)` member (refused), method receiver, closure capture and result, `-> &T` and `-> &vector<T>` place, `!` discharge, nested pattern, comprehension, record update, `par` context argument |
| plain enum | field, `match`, variant ordering, default parameter |
| struct-enum | `is` with and without captures, `match`, literal in a vector, field default, vector field, interface implementation |
| recursive and mutually recursive types | recursion over a self-holding struct and a self-holding enum built by recursion; a `&Tree?` slot walk; two structs that hold each other |
| generic struct, generic enum, generic function | instance, bounded call, generic recursion |
| interface | bound, default body, implemented by an enum |
| function | a vector result grown and returned, a record result rebound in a loop that may return early, a result through a `match`, compound assignment of its result, a `[x; n]` count, a nullable join, a field default that calls it, a `par` worker |
| user operator, conversion | `a + b`, `"…" as Pt` |
| constant | a range bound, another constant's initialiser |

**Diagnostics** were compared per pair with line numbers removed: identical for every cell
except the two refused.

## What it does not cover yet

- Items in another FILE of the program (`use`, `#package`): the order of files is not
  item order, and P11 crosses it.
- Generic enums built through an out-of-line field rather than `reference<…>` (F1, P2).
- A `-> &T` accessor whose element type is declared after the accessor's own struct (one
  nesting level was crossed).
- Each pass from P2 on runs its probes in both orders (§ Rules and features), so this
  matrix grows with the plan.

## Links into a list

P3 met four more cells that answered by order, all `&` links into a list whose node struct is
declared below the function that links it: `cur = &l` with `l: L?` refused as a retype, a
stepped link written whole refused, `cur = &l.next; cur = null` writing nothing (silent), and
`cur = cur.next` through a field link not refused (`@C192`).  One cause: pass 1 decides what a
link is and which locals live in a head node from the binds as it parses them, and with `L`
below, `l.next` read as an unresolved value and a local bound to a later item's literal or call
had no type.  The binds are now judged at the end of pass 1 (`src/parser/forward_links.rs`).

Its matrix crossed six roots (a literal, an annotated `L?` and `L`, a call, a by-value and a
`&` parameter), four link shapes (to the local, to a field, stepped, walked in a loop) and five
writes (`null`, a record, a field, `#remove`, the refused `cur = cur.next`), each group in four
orders: the struct above or below, and the builder function above or below.  Of 120 groups, 83
answered by order; all 120 now agree in value and diagnostics on both backends.  Guards:
`loft-suite/rules/calls/F-Order/{a-link-into-a-list-answers,an-unlink-through-a-list-link-is-refused,a-null-through-a-link-to-a-non-null-local-is-refused}-whatever-order-its-type-is-declared-in-{below,above}.loft`.

## Guards

The 42 passing cells graduated as four programs in two orders each:
`loft-suite/rules/calls/F-Order/items-used-above-their-declaration-{structs,enums,functions,recursive-types}-{below,above}.loft`
(28 test functions per order, every one passing on both backends), and `D-call-33`'s matrix
as `items-used-above-their-declaration-tuple-signatures-{below,above}.loft`.
