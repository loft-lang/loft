<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 P2 — recursive types against their neighbours: the probe batches

A VALIDATION run, by a stream that changes nothing in loft: probes only, each with its answer
worked out from the formal rules before it ran.  The defects below wait for the builder
stream; nothing here is fixed.  Two batches: the first is §§ What was crossed to The docs
check, the second starts at [§ The second batch](#the-second-batch--the-neighbours-the-first-left).

- **Measured on** `tuxedo-loft2` at `b455543ba` (2026-12-03), built from source.  Defects 1
  and 2 answer the same on `main` at `0526fcd0e` ([return-matrix.md](return-matrix.md) ran
  on both).
- **Configurations**: the interpreter with `LOFT_STRICT_STORES=1 LOFT_POISON=1`, `--native`,
  `--native --ship`; the test runner's leak checks on both backends for the main shapes
  (`t_leaks.loft`); `#width 32` for one probe.
- **Probes**: [probes/p2-recursive/](probes/p2-recursive/), run by
  `LOFT=<binary> probes/p2-recursive/run_probes.sh probes/p2-recursive`.  The control
  `z00_control` carries a wrong expectation on purpose and reads `DIFF` on all three.

## What was crossed

| Probe | Neighbour or idiom | Expected | Result |
|---|---|---|---|
| `a01_walk`, `a02_order` | recursion with nullable narrowing; the same with every item declared BELOW its use (C4) | 28 | holds ×3 |
| `a03_eq` | `==` walks children as nested values | true false true | holds ×3 |
| `a04_copy` | `t.right = t.left` is a copy | 2 9 1 1 | holds ×3 |
| `a05_update`, `a07_swap_copy` | record update `..t` over a tree | 9 2 50 2 28 · 6 2 28 | holds ×3 |
| `a08_place` | `-> &Tree?` into a child, written through | 42 68 | holds ×3 |
| `a09_gen` | a generator with `yield from` over a tree | 1 2 3 4 5 6 7 | holds ×3 |
| `a10_closure` | a captured tree is shared (`L-CapHeap`) | 2 77 | holds ×3 |
| `a11_vec` | `vector<Tree>`, `map` | 3 84 4,4,4 | holds ×3 |
| `a12_tuple` | a tree as a tuple member returned by value | 2 4 99 2 | holds ×3 — broke when @C182 made the member a link word (a read in line: a corrupt reference, a crash; found by main's F1 replay, 2026-12-06), fixed by `Parser::out_of_line_tuple_member` and its write; suite `layout/L-OutOfLine/a-tuple-member-of-a-recursive-type-is-a-child-wherever-it-sits` |
| `a13_chain` | a read through an absent child, `??` | -1 1 | holds ×3 |
| `a14_default` | declared defaults on a recursive struct | 7 7 true | holds ×3 |
| `a15_roundtrip` | `{t:j}`, `{t}` and `Tree.parse` | true true | holds ×3 |
| `b01_expr` | `match` with nested sub-patterns over a recursive enum | 9 1 | holds ×3 |
| `c01_deep_tail` … `c04_deep_fmt` | a 200,000-node list: tail recursion, release at scope end, `==`, copy, rendering (20,000) | 200000 · true false · 200000 199999 5 · true | holds ×3 |
| `d01_width32` | `#width 32` | 28 9 | holds ×3 |
| `e01_operator` | `operator compare` on a tree, `<`, `sort` | true false 1 4 9 | holds ×3 |
| `e03_must` | `x!` on an absent child | 2, then a halt naming `t.right` | holds ×3 |
| `e12_reverse` | a loop taking a list apart with `match`, front-pushing it | 1 2 3 \| 3 2 1 | holds ×3 |
| `e14_simplify` | a rewriting recursion that reuses parts | 9 1 9 3 | holds ×3 |
| `t_leaks` (11 tests) | the shapes above under `LOFT_LEAK_CHECK=1` and `LOFT_NATIVE_LEAK_CHECK=1` | no store left | holds ×2 |
| `e13_rebuild` | a recursion that rebuilds every node | 18 9, no store left | **defect 1** |
| `e09_find_return` | a search answering `Tree?` with early returns | 5 50 5 true | **defect 2** |
| `b02_generic` | a generic recursive enum (candidate F1) | 3 6 | **gap 3** |
| `a06*` | the three-line swap through a temporary | — | **finding 4** |

## Defect 1 — a rebuilding recursion leaks every child's store

```loft
fn dbl(x: Expr) -> Expr { match x {
  Num { v } => Num { v: v * 2 },
  Add { l, r } => Add { l: dbl(l), r: dbl(r) },
  Neg { e } => Neg { e: dbl(e) } } }
```

The value is right (`18 9`) and the stores the child calls answered in are never freed: for a
tree of 8 nodes, 7 stores (`Num×3, Neg×3, Add×1`).  Both backends: the interpreter under
strict stores (exit 1), and the test runner's leak check on the interpreter and on `--native`
(`rebuild-leak/t_rebuild.loft`).

**The boundary** ([probes/p2-recursive/rebuild-leak/](probes/p2-recursive/rebuild-leak/), 18 cells):

| Shape | Leaks |
|---|---|
| every arm builds a variant, no catch-all, any value with a child (`m03`–`m09`, `k5`) | yes: each child call's result, the root's excepted |
| the same arms, a leaf value — no child call runs (`k7`) | no |
| a catch-all arm `_ => x` beside the building arms, to depth 2 (`m01`, `m02`, `k2`, `k3`) | no |
| the child results bound to locals first (`k4`) | no |
| the struct form `Tree { key: …, left: dbl(t.left), right: dbl(t.right) }` (`k6`) | no |
| binding the result or not at the call (`m03` against `k5`) | no difference |

**Bisect:** `LOFT_NO_HOST_RESULT=1` cures it, and so does `LOFT_NO_HOST_STORE=1`, which
switches the same pass off whole; `LOFT_NO_DEMOTE`, `LOFT_NO_IN_PLACE_LITERAL` and
`LOFT_NO_MOVE_CHILD` do not.  It sits in the RESULT clause of `(R-HostStore)`
(`host_result::rewrite_program`); `LOFT_TRACE_HOST_STORE=1` prints `result clause: n_dbl
admitted` for every leaking cell and `declined` for the catch-all cells, and the literal
clause declines all of them.

**The mechanism, read off the emitted code** (`loft introspect`, the rewrite on and off):

| | Rewrite off | Rewrite on |
|---|---|---|
| the node | `OpDatabase(node)` in a buffer of this frame | `node = OpStoreBufOnly(__retbuf); OpDatabase(node)` |
| the child call | `lift = dbl(e, __ref_3)` — a buffer of this frame | `lift = dbl(e, OpStoreBufOnly(__retbuf))` — the caller's buffer handed on |
| into the field | `OpSetChildRec(field, lift)` — a copy | `OpAdoptChildRec(field, lift)` — by number if the stores are one, else a copy |
| the lift afterwards | `lift = null`; its store is `__ref_3`'s | `lift = null`; its store is nobody's |
| the frees at the close | `OpFreeRefIfDistinct(__ref_3, node)` | the same line, and `__ref_3` was never used |

The clause was written for `a = simplify(l); b = simplify(r); Add { l: a, r: b }`: the first
result bound names the store, every later call and the literal are placed in it, and the
field takes its child by number.  Here the literal is allocated first and its children are
calls inside it, so no result is bound before the first call; it is handed the caller's
buffer, which is a store buffer only when a caller passed one.  `main` passes a plain
buffer, `OpStoreBufOnly` answers null for it, the child claims a store of its own, the adopt
falls to its copy branch (`adopt_child_rec`: `value.store_nr != field.store_nr`), and the
lift is nulled on the premise that the field now owns the record.  The second child of an
`Add` is handed `OpStoreBuf(__lift_1)` after `__lift_1` was nulled.

Predicted from that and measured: one leaked store per child call
(`r1_lifted_three_children`: three calls, three stores), none for the same tree with the
results bound first, which the same clause admits (`r2_bound_first_same_tree`).

**The static checker sees it.**  With `LOFT_OWN_ORACLE=check-records` the store records
report it at compile time: `RED n_dbl: store-leak … dbl(…)'s answer is rebound while it
holds the only reference`.  Over the 18 cells they report every function of the leaking form
and no other — `k7` among them, whose leaf value runs no child call, so the run is clean and
the function is not.  By
STORE_RECORDS.md's three places, the checker's is already paid; the compiler's is owed.
`e14_simplify`, the shape the clause was written for, is clean.

## Defect 2 — a `-> S?` search answers a default record for a miss (silent)

```loft
struct N { v: integer, next: N? }
fn find(n: N?, k: integer) -> N? {
  if n == null { return null; }
  if n.v == k { return n; }
  find(n.next, k)
}
```

`find(l, 9)` on a list without a 9 answers a NON-null record whose fields are defaults:
`b == null` is false and `b.v` is 0, where `(F-Ret)` and the function's own `return null` say
null.  Both backends agree on the wrong answer; nothing is reported and `loft check` says ok.
With a second recursive call bound first (`l = find(t.left, k); if l != null { return l; }`) a
HIT through that path answers key 0 as well.

**The boundary** ([probes/p2-recursive/nullable-return/](probes/p2-recursive/nullable-return/), 11 cells):

| Shape | Answer |
|---|---|
| early `return`s, the function's value a tail self-call (`n03`, `s1`) | a miss is non-null |
| the same, a bound recursive call before the tail call (`n01`, `n08`) | a miss is non-null, a hit through the bound call reads 0 |
| the tail a `??` of two calls (`n07`) | the same |
| the tail call bound first: `r = find(t.right, k); r` (`n04`) | right |
| the `if`/`else` expression form, no `return` statement (`n05`) | right |
| no recursion: the tail is `null` (`n02`) | right |
| a scalar result, `-> integer?`, same control flow (`n09`) | right |
| a non-recursive record built by a literal, same control flow (`s2`) | right |

**Bisect:** `LOFT_NO_NULLABLE_RETBUF=1` cures every cell; none of the other 24 return and
tail switches moves it, `LOFT_NO_TAIL_SELF` included.  So it sits in the nullable return
buffer's lowering, where the returned value is the parameter or a call's answer and the
function's tail is a self-call.  It answers wrong and says nothing: `silent-wrong`.

## Gap 3 — a generic enum's variant literal does not name its type argument

`o = Yes { v: 5 }; has(o)` with `enum Opt<T> { No, Yes { v: T } }` and `fn has<T>(o: Opt<T>)`
is refused on both backends: *"`has` cannot tell what T is — no argument's type names it"*.
The recursive form fails the same way (`b02_generic`), so this is the generics family's, not
P2's.  It works when the local is annotated (`t: Tr<integer> = …`, `b02b`), when a function's
return type names the instance (`b02c`), and when only a non-generic function takes the value
(`b02a`).  A generic STRUCT literal infers its argument (`b02e`).  No rule was found that says
which is meant; the message's reason is not true of the program, since the argument's field
does name T.

**Candidate F1 is classified by this:** a generic recursive enum needs no `reference<Tree<T>>`.
OCAML_BAR A5's row is stale, with the annotation as its condition.

## Finding 4 — the three-line swap answers by the field's `?`, silently

`tmp = a; a = b; b = tmp` is the swap every other language teaches.  Measured, both backends,
no diagnostic and `loft check` ok in every row:

| Places swapped | Answer | Why, by the rules |
|---|---|---|
| two scalar fields (`a06f`) | swapped | a scalar bind copies (`B-Copy`) |
| two local records (`a06g`) | swapped | a whole-value bind copies |
| two NULLABLE child fields (`a06`) | swapped | the write may be null, so the live view is copied out at its bind (`B-OutOfLine`) |
| two non-null record fields (`a06c`) | **both hold the old `b`** | the view names the slot and re-reads the new value (`B-Disturb`, OVERWRITING) |
| two record elements of a vector (`a06e`) | **both hold the old `v[1]`** | the same |

Every row follows its rule, and the last two lose a value without a word.  The same three
lines swap or do not by whether the field's type carries a `?`.  Two things for the owner:

- **A candidate diagnostic** (layer: semantic surface, a lint).  A view read after the slot it
  names was overwritten in the same block, where the overwritten value is then lost, is the
  shape; `lost-write` covers the mirror case.  Evidence that it bites: crawler's notes carry
  *"never swap struct elements through a held link"* (loft#338), and @PLN231's own probe 52
  writes the workaround `tmp = P { x: t.x }`.
- **A rule wording.**  `(B-View)` says that where a binding materialises *"the author is
  told"*.  In `a06` and in a view across a growth it materialises silently when the view is
  only READ; `advice[view-copied]` appears once the view is written through
  (`a06d_swap_written_through`).  Either the sentence says "when a write through it stops
  reaching the container", or the advice is owed for reads whose answer the copy changes.

### The owner's ruling on finding 4, and what it reaches (2026-12-03)

**Ruling: a bind semantically COPIES; the compiler optimises the copy away where it cannot be
observed.**  That makes `(B-View)` / `(H-View)` — today *"the one place aliasing is the
default"* — an optimisation instead of a meaning: the swap swaps in every row above, a bind
reads the same whatever is written below it, and `&` is the one way to alias.

Measured before it is written into the rules (`probes/p2-recursive/view_scan.py`, a regex
scan: an upper bound, types unknown), the places that WRITE THROUGH an un-`&`'d view today:

| Corpus | projection binds | later written through | collection loops | loop variable written through |
|---|---:|---:|---:|---:|
| `selfhost/` (the largest loft program) | 1,850 | 152, in 38 files | 7,766 | 14, in 11 files |
| the language suite's `rules/` | 913 | 141, in 55 files | 2,669 | 36, in 25 files |
| `tests/scripts` | 374 | 43 | 1,263 | 18 |
| `bench/` | 50 | 4 | 77 | 1 |
| `default/`, `lib/` | 24 | 0 | 57 | 0 |

- About one projection bind in twelve is written through.  Some of those mean the alias and
  some never did: `bl = block[0]; bl.result = […]; code = NdBlock { block: [bl] }` builds a new
  block from the changed value, which is the copy reading.  So each site is read, not
  rewritten by rule.
- **`selfhost/` holds no `x = &a.b` at all.**  Nobody writes the explicit link for a
  projection today, because the plain bind already aliases.
- Of the suite's hits, 114 are under `binding/`, `heap/` and `ownership/`: cells written to
  assert the alias, whose expectations change with the rule.
- It changes a documented surface (`c = o.i; c.v = 9` ⇒ `o.i.v == 9`, heap.md), so it is a
  `freeze:broken` change, and `lost-write` is the net under it: a write into a copy that is
  then dropped is what that lint reports.

**What the ruling covers** (owner, 2026-12-03):

| Form | Today | Under the ruling |
|---|---|---|
| a plain bind of a projection, `c = o.inner`, `e = v[0]` | a view | a copy; `&` links |
| a plain bind of a place return, `e = first(s)` | a view for a record (@PLN232 Q2, ruled 2026-11-27) — measured `9 9` on both backends (`a08b_place_bind`) | **a copy, and `e = &first(s)` is the link** — `2 9`.  This supersedes Q2's record half; the call in a place position (`first(s).hp = 3`, an argument) is unchanged |
| a loop variable, a match capture | names the element or the part it matched | **not binds, so not covered**: unchanged |
| a parameter, a closure's capture | shared with the caller, the source | not binds; unchanged |

**An edit the rule text owes.**  `(I-Item)` and `(P-Cap-View)` define the loop variable and the
match capture BY REFERENCE to `(B-View)` (*"such a view … materialises on the same terms"*).
When `(B-View)` becomes an optimisation they are restated to stand alone — the loop variable
names the element being visited, a capture names the part it matched, a write through either
reaches the collection or the subject — or an implementation of the new bind rule to the
letter carries the copy into loops by inheritance.

**Does the ruling solve the programmer's problem?  The reading half, yes; the writing half
once `never-read` stops counting a field write as a read.**  After the ruling, the commonest use of a
projection bind — take an element, change it — becomes a write into a copy.  Measured today on
the form that already IS a copy, a call's answer ([probes/p2-recursive/lost-write/](probes/p2-recursive/lost-write/)):

| Shape | Answer | Reported |
|---|---|---|
| `c = boss(w); c.hp = 1;` — written, never read (`c1`) | the write is lost | nothing |
| `c = boss(w); c.hp -= 50; if c.hp < 60 { … }` — written, then read (`c2`) | lost | nothing |
| `c = unit(w, 0); c.hp -= 5; println(c.hp)` (`c3`) | lost | nothing |
| `c = unit(w, 1); c.hp += 1; c.hp *= 2;` (`c4`) | lost | `warning[lost-write]` |
| the write inside a loop (`c5`) | lost | nothing |
| the copy written back, `w.units[0] = c` (`c6`) | lands | nothing, rightly |
| today's view, `c = w.units[0]; c.hp -= 5; …` (`c7`) | lands | — |

**The diagnostic exists; it stops one step short (owner, 2026-12-03).**  A local that is never
read and never written into anything does nothing, and updating one of its fields does not
change that.  `never-read` already says so for the bare bind, and a field write silences it:

| Program | Reported |
|---|---|
| `c = boss(w);` · `c = U { hp: 1 };` · `c = w.units[0];` — bound, unused (`d1`, `d3`, `d7`) | `warning[never-read]` |
| the same with `c.hp = 1;` after it (`d2`, `d4`), or in a loop (`d8`) | **nothing** |
| the scalar twin, `n = w.boss.hp; n = 5;` (`d6`) | `dead-assignment` and `never-read` |

So a field write into a local counts as a READ of it today, where a scalar's rewrite does not.
That is a defect of the lint as it stands — `c = U { hp: 1 }; c.hp = 2;` is dead code with no
report — and it is the whole of the writing half's safety net once a bind copies: with a field
write no longer counted as a use, `never-read` reports `c1`, `c5` and every "take an element,
change it, drop it" site, and no new diagnostic is needed.  What is left is the copy that IS
read after its write (`c2`, `c3`): a program that uses its copy, which is what the rule says it
is.

## The docs check — LOFT.md § Recursive types

| Claim | Probe | Class |
|---|---|---|
| a field may hold its own type; an enum's other variants end the recursion | `a01`, `b01` | holds |
| a write copies; `t.right = t.left` gives two independent subtrees | `a04` | holds |
| a null write releases the subtree | `t_leaks::test_null_write` | holds |
| `==`, `{t}`, `:j` and `Tree.parse` treat a child as a nested value | `a03`, `a15` | holds |
| `l = Cons { v, next: l }` moves the old list | `c01`, `e12` (200,000 nodes, no store left) | holds |
| a write into a present child replaces it in place, so a view reads the new child | `a06b` | holds |
| *missing:* the swap idiom's answers (finding 4); a generic recursive enum works when its instance is named (gap 3) | | missing |

Not re-run here: the two refusals (a non-null cycle, a cycle through a tuple member), which
existing cells hold, and the field-link paragraph, which is P3's.

## The second batch — the neighbours the first left

- **Measured on** `tuxedo-loft2` at `a441a9105` and `main` at `0526fcd0e`, both built from
  source (2026-12-03).  Where the two differ it is said; everything else answers the same.
- **Configurations**: the first batch's three, the store records
  (`LOFT_OWN_ORACLE=check-records`, the `records` column of `run_probes.sh`), every flat
  probe again as a `#width 32` file on both backends, and as a `--html` page read in a
  headless Chromium.

| Probe | Neighbour | Expected | Result |
|---|---|---|---|
| `f01_par_ctx` | `par`, a tree as the context argument of every worker | 280 28 | holds |
| `f02_par_items`, `f03_par_build` | `par` over a `vector<Tree>`; a worker that builds and releases a list | 28 10 3 · 6 15 55 | holds |
| `f04_par_result_tree` | `par` whose result is a tree | 18 2 4 6 | holds |
| `f05_nary` | recursion through `vector<Dir>`: append to a grandchild, copy, `==` | 31 3 129 false 1 | holds |
| `f06_keyed_self` | recursion through `hash<Node[name]>`, nested keyed reads | 15 ab 8 true | holds |
| `f07_keyed_enum` | a recursive enum as a field of a record two keyed collections share | -54 1000 1000 3 true | holds |
| `f08_interface` | an interface with a default method over a tree and an enum, a bounded generic | 28 21 false true | holds |
| `f09_operators`, `f10_list_plus` | user `plus`, `negate`, `compare`, `to_text` on a recursive enum; a recursive `plus` on a list | -20 -(8+12) -15 ((2+3)+-(8+12)) 2 3 · 3 6 2 1 9 | holds (`f09`'s `to_text` only on `tuxedo-loft2`) |
| `library/` | the family from a library: types, a place return, an operator and a generic, by `--lib` and as a sibling file | 37 4 true -3 15 0 | holds, `--native` and `--ship` too |
| `p01_place_link` | `-> &Tree?` with `l = &kid(t)` (`B-Ref-Alias`) | 42 65 true | holds |
| `p02_place_exits` | a place return with two exits, a field write and a null write through it (`F-Ret`) | 28 true 20 | holds |
| `p03_place_populate` | a whole write through a place into an absent child (`B-OutOfLine`) | 6 5 12 | holds |
| `p04_place_recursive` | a place return that recurses into its own parameter | 73 50 | holds |
| `p07_place_gen` | a place handed to a generator | 6 28 | holds |
| `p05_place_fnval` | a place return called through a function value (`O-Opaque`) | 101 20 61 | **defect 5** |
| `operator-variant/` | an operator whose left operand is a variant-typed local | — | **gap 7** |
| `place-tuple/` | a place return of a tuple (`T-Ref-Rep`, `T-Ref-El`) | — | **gap 8** |

"Holds" is all six configurations and no `RED` from the store records.  With these, P0's
six uncrossed pairs of `(B-RefType-Return)` are crossed: `(B-Ref-Alias)`, `(F-Ret)` and
`(G-NoRefParam)` hold, `(O-Opaque)` is defect 5, `(T-Ref-El)` and `(T-Ref-Rep)` are gap 8.

## The place matrix — defects 5 and 6

Defect 5 turned on what a place NAMES, so the question was asked of every slot that can hold
a record: [probes/p2-recursive/place-matrix/place_matrix.py](probes/p2-recursive/place-matrix/place_matrix.py)
generates one program per cell of slot × channel × operation — 126 cells, each with one
expected line.  The expectation needs no model: `(B-Ref-Uniform)` says a link is used
exactly as its source is, a nullable slot included; `(B-RefType-Return)` says `f(a)` is the
place it returns; `(F-ParamRef)` says a whole write to a `&` parameter writes the caller.
So every channel answers what the slot's own spelling answers, and that spelling is the
control row (`direct`), which holds in every cell.

```bash
LOFT=<binary> python3 probes/p2-recursive/place-matrix/place_matrix.py run -v [--native]
```

| Slot | `&` parameter | local link `r = &slot` | `f(h)`, `-> &Tree?` | `g = f; g(h)` | `r = &f(h)` |
|---|---|---|---|---|---|
| in line, non-null (`solid: Tree`) | holds | holds | holds | holds | holds |
| in line, tagged `S?` (`u: Tree?`) | holds | **whole write, fill, null write lost** | **fill, null write lost** | **fill, null write lost** | **fill, null write lost** |
| `vector<Tree?>` element, tagged | holds | **whole write, fill, null write lost** | **fill, null write lost** | **fill, null write lost** | **fill, null write lost** |
| out of line (`solid.right`, a child) | holds | holds | holds | **all six operations wrong** | holds |

Operations: read a field, write a field, write a whole record over a present one, the same
over an absent one (fill), write null, read an absent one.  102 of 126 hold; the 24 that do
not are two groups, the same cells on both builds and both backends.  Four of them fail
differently by backend: a whole write through a local link to a tagged slot is silently
lost on the interpreter and ends the compiled program in a segmentation fault, and a whole
write through a function value into a child stops the interpreter in a store assertion and
is silently wrong compiled.

### Defect 5 — a place in an out-of-line child, called through a function value

```loft
struct Tree { key: integer, left: Tree?, right: Tree? }
fn rkid(t: Tree) -> &Tree? { t.right }
fn main() { t = Tree { key: 4, right: Tree { key: 6 } }; f = rkid; println("{f(t).key ?? -1}"); }
```

Expected `6`; both backends print `12884901901`, and the page in a browser the same.  A
read of an absent child answers `0`; a field write lands outside the child, after which a
walk of the tree does not end (`place-fnvalue/q2` stops at the call limit, `q1` compiled
ends in a segmentation fault); a whole write stops in a store assertion.  Nothing is
reported: no diagnostic, and the store records are silent, since no store changes owner.

The boundary, in `place-fnvalue/`: a function-typed parameter (`q1`, `q4`), a local holding
the function (`q2`, `q3`), a lambda (`q9`) and a link of the call (`q14`) all fail; a scalar
place (`q5`), an in-line record (`q6`), a tagged `I?` field (`q7`), an enum-with-fields
field (`q8`) and an in-line `Tree?` field of another struct (`q10`) hold.  Two functions of
ONE type, `fn(Holder) -> &Tree?`, passed to the same parameter, answer `8` and `8589934600`
(`r4`): the first names an in-line field and the second a child.

`(B-RefType-Return)` says that for an out-of-line record type *"`f(a)` names the slot
itself, so a whole write populates an absent field"*: the place is the SLOT, and a use
takes one more step to the record.  The caller of a direct call takes that step because
the callee's DEFINITION says so (`returned_ref_ool` and `slot_place_return_param`, read at
`src/parser/calls.rs:1516`); a call through a function value has a type and no definition,
so the slot is used as the record (`12884901901` is `3·2³² + 13`: two 32-bit words read as one key).
The suite's function-value cell for this rule
(`rules/binding/B-RefType-Return/…generics-interfaces-fnrefs.loft`) passes an in-line
element only.

The kind is recorded once per FUNCTION, and it is a property of each EXIT.  A direct call
of a function whose two exits name a child and a tagged in-line field reads and writes
fields through both (`r5`) and writes a whole record over a present one (`r6`), but a fill
and a null write are lost through BOTH exits (`r9`: `-1 false -1 false` for
`7 true 9 true`), the child's included, which the one-exit function gets right (`r7`).

### Defect 6 — a whole write through a link or a place into a tagged slot is dropped

```loft
struct I { a: integer }
struct P { x: integer, inner: I? }
fn pin(p: P) -> &I? { p.inner }
fn main() { p = P { x: 2 }; pin(p) = I { a: 7 }; println("{p.inner.a ?? -1}"); }
```

Expected `7`; both backends print `-1`.  The same for `pin(p) = null` over a present field
(the field stays), for `r = &p.inner; r = I { a: 7 }` (lost even when the field is present)
and for `set(pin(p), 7)` into a `&I?` parameter.  No diagnostic.  Scalars, texts and vectors
through the same forms hold (`place-tagged/s15`–`s17`), as do the non-null twin (`s13`), the
`&` parameter given the field itself (`s4`, `s18`) and a FIELD write through any of them.

`(L-Null-Tag)` stores an in-line `S?` as a tag beside its payload, and says a VIEW of one
holds the payload's address.  A link and a place hold the same address: a whole write fills
the payload and leaves the tag absent, and a null write has no tag to clear.
`(B-Ref-Uniform)` rules the other way — *"a nullable slot is linked and written as its dense
twin is"* — and its cells cover a link to a nullable LOCAL
(`B-Ref-Intro/1372-…`) and a `&S?` PARAMETER given a nullable field
(`B-Ref-Lvalue/2146-…`), the two forms that hold.  The parameter holds because its write is
stored back after the call rather than made through an address.

This is the field-link family's (P3) as much as P2's; it is recorded here because P2's
crossing found it.

## Gap 7 — an operator is not chosen for a variant-typed left operand

```loft
enum Expr { Num { v: integer }, Add { l: Expr, r: Expr } }
operator plus(self: Expr, o: Expr) -> Expr { Add { l: self, r: o } }
fn main() { a = Num { v: 2 }; b = Num { v: 3 }; c = a + b; }
```

Refused: *No matching operator '+' on 'Num' and 'Num'*.  `a` is typed as its variant, and
`(C-Var)` widens a variant to its enum.  `(Op-Left)` says `a + b` is chosen *"as the call
`a.m(b)` chooses"*, and that call is chosen: a method on the same local works
(`operator-variant/g3`), as does a function argument (`g2`).  `<` (`g6`), unary `-` (`g7`)
and a literal operand (`g8`) are refused the same way; an `Expr`-annotated left operand with
a variant-typed right one (`g5`, `variant-type/v14`), `a += b` (`v15`) and a returned `Expr`
(`g9`) work.

The left operand of an operator is the only refusing consumer of sixteen
([probes/p2-recursive/variant-type/](probes/p2-recursive/variant-type/)): `==`, a vector
literal of two variants, the arms of an `if`, a rebind to another variant, a bounded and an
unbounded generic, an append, a field store, `??`, a `match` subject, a lambda argument, a
field read, a return and a format all take a variant-typed local.  So this is one site, a
refusal the rules settle, with the cure `a: Expr = …` — not a property of variant typing.
On `main` one more consumer answers wrong, silently: `"{a}"` prints `{v:2}` where the
`Expr`-typed twin prints `Num {v:2}` (`v16`); `tuxedo-loft2` prints the same for both.

## Gap 8 — a tuple place is refused where a tuple link is not

```loft
struct Holder { p: (integer, integer), n: integer }
fn pair(h: Holder) -> &(integer, integer) { h.p }
```

Refused: *'pair' is declared `-> &(integer, integer)`, which must return an addressable
place in one parameter, not a temporary or computed value*.  `(B-RefType-Return)` names the
tuple case (*"for a tuple `&(…)`, `f(a)` names the `__tuple<…>` record"*), and
`q = &h.p` links the same field (`place-tuple/u4`).  Refused: a struct's tuple field
(`u1`; with a text member the refusal is the link's own, which lists *a struct field* among
the places it accepts, `u8`), an element of a `vector<(…)>` parameter (`u2`) and the `&(…)`
parameter itself (`u3`).  Held: the suite's form, an element of a vector FIELD
(`p.items[0]`, `u5`), and a record or scalar element of a vector parameter (`u6`, `u7`).

## What the two batches did not cross

The return matrix's own extensions (a tuple result, `-> &T`, a generic, a closure as the
callee, `--ship`, `#width 32`); the place matrix on a nullable enum-with-fields slot, a
keyed element and a tuple member; a place return whose enum child is reached through a
`match`; `par` writing through a context tree.  Still owed from P0: the three pairs'
rows in RULE_CROSSINGS.md and the slot-matrix rows, which are the gathering stream's to
write once the defects are fixed.
