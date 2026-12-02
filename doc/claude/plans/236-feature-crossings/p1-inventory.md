<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 P1 — the inventory

What each pass P2–P12 crosses: the family's shipped surface (from the CHANGELOG `New` sections
of 2026-11 and 2026-12), the formal rules that govern it, how visible those rules are to the
rule-led walk, and the outside idioms that touch it.

## How it was measured

- **Surface**: the `New` headlines of CHANGELOG.md `## 2026-11` and `## 2026-12`.
- **Rules**: the rules defined at HEAD and not at `v2026.10.0`.  That is 217 rules for the
  2026-11 cycle and 53 for 2026-12, 123 of them outside the rewrite, store-format, fact,
  path and width chapters.  Each family's rules were then read from that set, plus the
  existing rules the feature leans on (`B-Copy`, `N-Store`, `F-Visible`).
- **`n`** is the number of rules the rule's formal text names (as `rule_tags.py pairs`
  counts them): how many crossings the walk can queue for it.  **`g`** is the number of
  guard files citing it.
- **Idioms**: the rows of `doc/00-vs-rust.html`, [OCAML_BAR.md](../../bars/OCAML_BAR.md) and
  [LUA_BAR.md](../../bars/LUA_BAR.md) that touch the family.

## The families

| Pass | Rules `[n g]` | Outside idioms |
|---|---|---|
| P2 recursive types, built in place | T-Recursive `[0 5]`, L-OutOfLine `[1 19]`, B-OutOfLine `[5 16]`, R-Demote `[3 6]` (the `Cons { next: l }` clause), R-CopyView `[2 10]` (the `match` walk), R-HostStore `[1 2]` (`simplify`) | OCAML A5 generic recursive enum (the bar still says *through `reference<Tree<T>>`*: is that stale now that T-Recursive allows an out-of-line field?), OCAML H9 mutually recursive types, Rust's `Box<List>` cons list and `Option<Box<Node>>` tree |
| P3 field links | B-OutOfLine `[5 16]`, B-Ref-Repoint `[1 10]`, L-Ref-Slot `[0 2]`, R-MoveChild `[2 1]` | `00-vs-rust` § 15 tree slots (`&mut Option<Box<Tree>>`) |
| P4 record update | E-Record `[0 2]`, B-Copy `[18 115]` | OCAML H1; Rust struct update syntax `..base` |
| P5 user operators | Op-Def `[3 6]`, Op-Back `[2 7]`, Op-Home `[3 9]`, Op-Order `[0 3]`, Op-Eq `[1 5]`, Op-Compound `[0 2]`, Op-Conv `[2 7]`, Op-Result `[0 3]`, Op-Iface `[0 2]`, Op-Bound `[1 6]` | LUA LF1; Rust `PartialOrd`/`Add`/`Neg`/`From` impls |
| P6 presence and narrowing | N-Present `[1 4]` (`x!`), N-Guard `[4 10]` (`assert`, `&&`), E-And `[0 4]`, E-Or `[0 2]`, E-Assert `[1 4]`, C-Never `[0 13]`, E-Coalesce `[1 4]`; `exit(n)` has **no rule** | OCAML H8 option chaining; `00-vs-rust` § 2; Rust `unwrap`/`expect`, `?`, `let … else` (@PLN231 W7d), `process::exit` |
| P7 match completeness | M-Total `[1 13]`, M-Bool `[0 1]`, P-Whole `[0 3]` | OCAML C6, C7, C8, F2 |
| P8 recursion depth | F-Rec `[1 7]`, R-TailSelf `[3 17]` | OCAML H6 recursion as the loop; Rust's lack of guaranteed tail calls |
| P9 writes that do not land | H-Write-Else `[6 9]`, N-Store `[14 51]`, B-View-Base `[3 6]` (the lost-write lint) | Rust `get_mut(i).map(…)`, the `entry` API |
| P10 collections | Col-Unordered `[1 3]`; `v.contains(x)` has **no rule** | Rust `HashMap` iteration order, `Vec::contains` |
| P11 libraries and packaging | F-Package `[2 8]`, F-Visible `[2 9]`, F-Surface `[2 27]`, L-Upgrade-Old/-Routine/-Source `[0 1]` each; bare-name library functions and a type that loads its library have **no rule found** | OCAML H3 abstract type; LUA LD2 a level as a module; Rust `pub(crate)` |
| P12 the cycle's rewrites | R-Range `[4 17]`, R-SpecChain `[4 2]`, R-GuardedChain `[4 6]`, R-RangedCall `[1 6]`, R-BoundedNest `[0 4]`, R-RecPtr `[10 33]`, R-Counter `[3 8]` — which rule owns each CHANGELOG item is confirmed at the start of P12 | the speed corpus's routines the items name: insertion sort, the hex neighbour walk, laid-out text, the sprite renderer |

## What the inventory says

1. **The walk is nearly blind to all of it.**  Of the 50 family rules, 35 name two or fewer
   neighbours and 16 name none.  So P0's finding is not special to @PLN231's features: the
   walk can queue almost none of this cycle's crossings.  Every pass writes the compositions
   it verifies into the formal text (STABILITY_METHOD.md § The feature crossing pass).
2. **Three additions have no rule.**  `exit(n)` (and `?? exit(n)`), `v.contains(x)`, and how
   naming a library's type or calling its bare-name function loads it.  A pass cannot call a
   probe's answer a defect without a rule to hold it against.  So each of these passes starts
   by writing the rule (`design-protocol`: tabulate the candidate meanings over real uses),
   and that rule is the owner's call where it settles something new.
3. **Thin guards.**  E-Record, Op-Compound, Op-Iface, E-Or, M-Bool, L-Ref-Slot, R-MoveChild,
   R-HostStore, R-SpecChain and the three L-Upgrade rules have one or two guard files each.  Their passes graduate cells under them.
4. **The feature catalogue is behind.**  Of this cycle's additions only @F124 (user
   operators), @F126 (a store's `else`), @F127 (store upgrade) and @F128 (compiled libraries)
   have their own catalogue issue.  Recursive types, field links, record
   update, `x!`, tail calls, `unordered`, `contains`, `#package` and `exit` have none, nor
   do @PLN231's `-> &T`, `par` context arguments and default bodies.  Each pass checks its
   family against the catalogue (`plans/README`'s catalogue check) and opens or updates the
   issue: a Documentation line of this plan.
5. **Out of scope.**  Many of the window's new rules formalise surface that had shipped
   before it: cursor matches (`P-Cursor`, `P-Rule`), `M-Sep`, `I-RangeNull`,
   `H-Removed`, `F-Read-Ref`, the `Disp-` dispatch rules and others.  They are not new
   surface, and the walk covers them.

## Debts from P0, cleared at the start of P2

- RULE_CROSSINGS rows for @PLN231's passes, one per pair in [p0-premise.md](p0-premise.md).
- The six uncrossed `@FR-B-RefType-Return` pairs in the walk's queue.
- The slot matrix's six `fits-rows` defects as falsified rows.
