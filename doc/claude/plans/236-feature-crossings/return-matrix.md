# @PLN236 P2 — the return matrix: every way of returning × every kind of nullable result

**What this is.** The first run of `scripts/return_matrix.py`, step 1 of the proposal in
[README.md § P2](README.md): 314 generated cells, each a function that answers `T?`, compared
with a model.  Measured on `main` at `0526fcd0e` and on `tuxedo-loft2` at `b455543ba`,
interpreter and C backend; the two builds give the same verdict for every cell.  Nothing in
loft was changed.  The tool's own reference is its docstring; where it sits among the tests is
[TESTING.md § The return matrix](../../TESTING.md#the-return-matrix--a-new-way-of-returning-adds-a-row).

## The axes

| Axis | Values |
|---|---|
| kind of result | `int` `flt` `bool` `col` (plain enum) `txt` `vec` `pt` (two integers) `item` (a record with a text and a vector) `shape` (an enum with fields) `node` (the record the function walks) |
| origin of a hit | `view` a part of the argument · `fresh` built in the function · `child` the argument's `next` (node only) |
| way of returning | 15: early `return`, tail expression, tail `null`, `if` arms, `match` arms, a tail call, a bound call, `x = f() ?? return null`, a `??` of two calls, and the recursive forms — tail self-call, bound self-call, `if`-expression recursion, a recursive `??`, a `return` out of a `for` |
| use site | the answer bound to a local · the call used in place (`f(l, 5).x ?? -1`) |

Each cell asks for three keys that hit, one that misses and an absent argument.  The middle
cell of the world holds every type's default, so a hit that answers 0 and a miss that answers
null differ only in `== null`.  The first two axes are the proposal's; **origin and use site
were added while building, and every finding below turns on one of them.**

## The result: 278 of 314 cells hold, 36 do not, in four groups

| ID | What | Cells | Backends | Hand repro |
|---|---|---|---|---|
| RM-1 | **A miss answers a record of defaults** (`silent-wrong`): `m == null` is false, `m.x` is 0 | `pt` `item` `node` × `view` (and node `child`) × tail self-call and `??` of two calls: 8 | both, the same wrong answer | `h4_pt_coalesce` |
| RM-2 | **`f(…) == null` on the call in place is false for an enum with fields**, where the same answer bound to a local is null and `??` on the call takes the default (`silent-wrong`) | `shape.view` × tail self-call, `if` recursion, both `??` forms: 4 | both | `h1_shape_inline` |
| RM-3 | **`f(…).field ?? d` on the call in place frees a store twice** when the record holds a text and a vector | `item`: the store records report all 15 `fresh` cells and 7 `view` cells at the inline site; 9 stop at run time | both | `h2_item_inline`, `h5_item_walk_inline` |
| RM-4 | **A fresh `vector<integer>?` through `??`**: `a() ?? b()` and `x = a() ?? return null` leak a store; the recursive `??` frees one twice on the interpreter (with no strict stores: a corrupt reference) while the C backend answers right | `vec.fresh` × 3 | interpreter; C says nothing | `h3_vec_coalesce`, `h6_vec_coalself` |

The hand repros are in [probes/return-matrix/](probes/return-matrix/); each was written and
its answer computed before the matrix cell was read again.  The failing cells, by backend,
are `scripts/return_matrix.baseline`.

**RM-1 widens P2-D2.**  [p2-recursive-types.md § Defect 2](p2-recursive-types.md) drew its
boundary at a recursive type and a tail self-call.  The matrix puts it at: a record result
that is a VIEW of the argument, handed back through a call in the function's tail.  `Pt`
is not recursive and `b(c, k) ?? b(c.next, k)` does not recurse (`h4`).  A fresh record is
never answered this way, and neither is a scalar, a text or a vector.

**What holds.**  Every scalar kind, the plain enum and text, in both origins, all 15 ways,
both use sites, both backends, with no leak: 150 cells.  `vec.view`, `pt.fresh`,
`node.fresh` and `shape.fresh` hold in full as well.  No cell changed the list it was handed.

## What the matrix says about the design

- **The crossing has four axes, not two.**  "Way of returning × kind of result" predicted
  none of the four groups: RM-1 needs origin `view`, RM-2 and RM-3 need the inline use site,
  RM-4 needs origin `fresh`.  A return is finished by the caller — the bind or the
  expression the call stands in — and the caller's half is lowered per kind as well.
- **`??` over a call is in three of the four groups**, as the way of returning (RM-1, RM-4)
  and as the reader at the use site (RM-3).  Six issues on `??` over a call are open as
  fixed on `tuxedo-loft2` (loft#2736–#2743); the measured build has those fixes and the three
  groups remain.  The class re-cuts instead of shrinking, which by `design-protocol` is the
  sign to stop patching sites and state the rule: one sentence for who owns the answer of a
  call that `??` reads, checked at every site.
- **The static checker reports the store groups and neither value group.**  RM-3 and RM-4's
  leaks are RED in the store records with no run; RM-1 and RM-2 are wrong VALUES, which no
  instrument other than a model sees.  That is the case for step 2 of the proposal: a
  static rule that a buffered `T?` return of a view tests its source.

## Not crossed

Tuple results, `-> &T` place returns, generic functions, a result that is a keyed
collection, closures as the callee, `par`, and the three configurations beyond the two
backends (`--ship`, `#width 32`, `--html`).  `LOFT_NO_NULLABLE_RETBUF=1` cures RM-1's tail
self-call cells and not its `??` cells, and with it the `vec.view` kind fails in every way,
so it is not a workaround.
