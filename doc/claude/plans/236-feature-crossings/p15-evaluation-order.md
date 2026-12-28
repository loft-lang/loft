# P15 — expressions and evaluation order

**Status: analysis finished 2026-12-09 on `main` at `3a1ff6f65`; its question ruled (C24-R1:
an operator's operand is a value); six defects and three gaps for the builder stream.  Built on
`tuxedo-loft2` (2026-12-14): the ruling, D1 to D7 and the three gaps — the pass is finished.**  The pass is
defined in [p14-older-families.md](p14-older-families.md#p15--expressions-and-evaluation-order);
the cells and both generators are in
[probes/p15-evaluation-order/](probes/p15-evaluation-order/).

## What ran

| instrument | cells | interpreter | `--native` | `#width 32` | `--native --ship` |
|---|---:|---:|---:|---:|---:|
| `prec_matrix.py` — every ordered pair of binary operators, `a op1 b op2 c` | 338 | 338 | 338 | 338 | 338 |
| `order_matrix.py` — one operand reads a variable, another writes it | 359 | 348 | 351 | 348 | 351 |
| hand cells with an expected answer (`idiom/`, `place/`, `alias/`) | 42 | 34 | 34 | 33 | 34 |

Four more hand cells carry `// TODAY:`: their right answer waits on the question below or is
a message.  One hand cell (`idiom/i18`) writes a 64-bit literal and is refused under
`#width 32` for that reason alone.

**The first thing the pass was to read.**  `scripts/slot_matrix.py` does count how often an
operand runs and in which order its effects come: 207 slots, 102 fillers, both backends, in
the PR gate.  It holds one axis constant: no operand READS what another operand WRITES.
Every defect below is on that axis, so none of them is reached by the slot matrix today;
the reach ledger line they ask for is "an operand that writes a variable another operand of
the same statement reads".

**The precedence matrix** takes its expected answer from the table of
`formal/grammar.md` `(G-Prec)` and `(G-Assoc)` and from `(E-Op-IntDivMod)`, computed in the
generator and never by a loft run.  Operand values are searched so that the two groupings
differ wherever both are typed (122 cells); in 180 the other grouping does not type, so a
wrong parse is a compile error; 36 are the comparison pairs, which must be refused.  103
pairs do not type under the table and are not cells.  The harness was shown to fail: with
`==` and `<<` swapped in the generator's table 18 cells differ.

**The order matrix** crosses four kinds of variable (integer, text, vector, struct), a
read of a part (`p.a`, `v[0]`, `len(v)`, `len(s)`) and a read through a link (`r = &x`,
`r = &s`) with eight forms (call arguments, a method's receiver, a record literal, a tuple,
a format string, a vector literal, a binary operator, a comparison), both orders, and the
routes a write takes (a `&` parameter or a block in the operand; replacing, changing a
part, growing).  The model is `(E-Left)`: an operand written before the writer answers the
old contents, one written after it the new.  One exception is taken from the rules and not
from the build: `(F-ParamHeap)` says a struct or vector PARAMETER shares the caller's
store, so a call's argument and a method's receiver of those kinds see a later write.

## What holds

- **Precedence and grouping: all of it**, on four configurations.  `&`, `|` and `^` bind
  tighter than a comparison, unlike C (`idiom/i05`); `**` groups right; a second comparison
  is refused; `as` is tightest and `??` loosest, and `n ?? 0 == 0` is refused by a message
  that says why (`idiom/i11`).
- **Division and remainder**: the six rows of `(E-Op-IntDivMod)` (`idiom/i06`).
- **An `if`, a block and a `match` are primaries** wherever an operand stands
  (`idiom/i13`, `i14`).
- **The short-circuit forms** run their right side at most once (`idiom/i19`).
- **Scalars and text by their own name**: 100 % of the order matrix.  **A read of a part**
  (`p.a`, `v[0]`, `len(v)`, `len(s)`): 100 %.
- **Assignment**: the place before the value, a compound's index once, a compound's
  integer place read first, a tuple swap (`place/a01`–`a06`, `a13`, `a14`).
- **A vector indexed by an expression that writes it** reads the vector as it was, by all
  three routes — the premise of the recommendation below.

## The question — is a struct or vector operand its contents, or its store?

**Ruled — C24-R1 (owner, 2026-12-09): A, an operator's operand is a value.**  *"A is good
here."*  For the builder: an operand of an operator call is copied first when a later operand
of the same call writes it (`writes_vector`), as `copy_written_text_operands` does for text
and `copy_written_vector_operands` does for the four index operators; a struct operand gets a
record copy beside the vector copy; a call keeps `(F-ParamHeap)`.  ✅ **Built (2026-12-14):**
`args::copy_heap_operand` copies a struct or vector operand of a content comparison or a
written `operator` into a store of its own when a later operand writes it
(`LOFT_NO_OPERAND_HEAP_COPY`; lil's `scope_args` the same); `alias/b05` and `b14` answer as
ruled.  Suite `E-Left/an-operator-operand-is-a-value-a-later-operand-cannot-change`.

`(E-Left)` says: *"An operand's value is its CONTENTS."*  `(F-ParamHeap)` says a parameter
shares the caller's store.  An operator on a struct or a vector is a function underneath,
and today the second rule wins there.  The same two operands, `v` and then an operand that
writes `v`, answer by the form they stand in — measured, the same on four configurations:

| `v`, then an operand that writes `v` | the earlier operand answers | cell |
|---|---|---|
| a tuple, a vector literal, a record literal, a format string | the contents as they were | `alias/b06` |
| `v[w(v)]` | as they were | above |
| a call's argument, a method's receiver | the contents as written afterwards — `(F-ParamHeap)`, stated | `alias/b07` |
| `v == w(v)`, a struct `p == w(p)`, a program's `p + w(p)` | **as written afterwards**: `false`, `false`, `905oldret` | `alias/b05` |

### The alternatives, each run (interpreter and `--native` agree on every row)

| program | A — an operator's operand is a value | B — an operator is a call (today) | C — the statement is refused |
|---|---|---|---|
| `v == w(v)`, `p == w(p)`, `q + w(q)` (`b05`) | `true true 12oldret`, what a bind in front gives today (`b13`) | `false false 905oldret` | refused: bind a copy first |
| the use case `changed = g != step(g)` (`b14`) | `true` | `false`, though `g` went from `[1,2]` to `[2,2]` | refused |
| `x == w(x)`, `s == w(s)`, `s + w(s)` (`b12`) | `true true oldold`, unchanged | the same, today | unchanged |
| a call `eqv(v, w(v))` (`b07`, `t5`) | shares, `false`: `(F-ParamHeap)` | the same | the same |
| `(E-Left)` | as written | its sentence narrowed: a struct or vector operand of an operator is its store | as written, plus one refusal |

The premises each alternative rests on, and how each was checked:

- **An operator call is known at compile time.**  An operator definition is not callable by
  name (`b15`: *"`plus` is an `operator` definition and is not called by name"*), so every call
  of one is an operator use.  A and C both decide there.
- **The write test exists and does not care about the type.**  `writes_vector`
  (`src/scopes/args.rs:125`) answers for an assignment, an `OpSet*` write reached from the
  operand, a `&` parameter, or a body that writes the parameter.  A field write of a struct
  is an `OpSet*`.  Read, not run, for a struct.
- **A is already the rule for text and for the index.**  `copy_written_text_operands` copies
  a text operand of any callee, operators included: with `LOFT_NO_COPY_WRITTEN_TEXT=1`,
  `s == w(s)` answers `false` on the interpreter.  `copy_written_vector_operands` copies the
  vector of the four index operators only: with `LOFT_NO_COPY_WRITTEN_VECTOR=1`, `v[w(v)]`
  answers `900` for `1` on both backends.  A widens the second from four callees to every
  operator, and adds a struct copy beside the vector copy.
- **A reader pays nothing.**  A later operand that only reads leaves the operand in place:
  `v[rvi(v)]` makes no copy and answers `1` (`t7`).
- **C has a precedent.**  `(B-Ref-Reshape)` already refuses one aliasing call shape at the
  call site (`f(v[i], v)`).

**Recommended, and ruled: A.**  The language already presents an operator as something other than a
call (`b15`), and A gives a struct and a vector what a scalar and a text already get
(`b12`).  C holds the rule as well, but it refuses a program whose meaning is not in doubt:
the program `b13` writes by hand.  B keeps a silent wrong answer in the use case (`b14`).
Not measured: the cost of the struct copy, which no copy routine here builds yet; and
whether any program in the suite or a consumer relies on today's answer (that census needs
the test placed in the compiler).

## Defects — the rules already answer

| # | what | rule | where | cells |
|---|---|---|---|---|
| P15-D1 | **A store is freed twice.**  A record literal whose earlier field assigns a vector variable in a block, and whose later field reads that variable, when the variable is not read again after the literal: `h = HV { w: { v = [9, 9]; 1 }, r: v }`.  In `main` and in any function.  ✅ **Fixed (2026-12-14):** `(R-MoveLast)`'s host clause claimed the literal in the store `v` held at the mint while the frame freed the store of `v`'s last bind; it now admits a vector local only when every bind of it stands in the function's own list before the mint (`literal_host::check`, `LOFT_NO_LITERAL_HOST_BINDS`; lil's `scope_literal_host` the same).  Suite `H-DropOnce/a-literal-whose-field-rebinds-the-vector-it-takes-frees-it-once` | heap.md `(H-DropOnce)` | all four | `alias/b01`, `b02`; control `b09` |
| P15-D2 | **An element write is lost, and nothing is said**, when the right side assigns the vector variable: `v[0] = { v = [9, 9]; 5 }` leaves `[9,9]`.  The same for a field of an element, a text element and `+=`.  The same replacement through a `&` parameter, or of a vector that is a field, keeps the write.  ✅ **Fixed (2026-12-14):** the element reference was taken before the right side rebound the root; where a later operand of a write binds the place's root, the indices and then the value are evaluated into temps and the place is reduced at the write (`args::lift_rebound_place`, `LOFT_NO_REBOUND_PLACE_LIFT`; lil's `scope_args` the same).  Suite `E-Asgn/a-write-whose-right-side-rebinds-its-root-lands-in-the-new-value` | `(E-Asgn)` | all four | `place/a07`–`a09`; control `a10` |
| P15-D3 | **A text or vector `+=` reads its place after the right side.**  `s += { s = "X"; "y" }` and `s = s + { … }` answer `Xy` for `oldy`; `v += { v = [9]; [4] }` answers `[9]`, the append lost.  An integer place is read first, as the rule says.  ✅ **Fixed (2026-12-14):** the append ops read their place when they ran; where the right side writes the place's root, a text variable's value and the right side are taken into temps first, and a vector place is copied, appended to and written back after the call (`args::read_compound_place_first`, `LOFT_NO_COMPOUND_OLD_VALUE`; lil's `scope_args` the same, and lil's refusal of a vector appended a value that reads it removed).  The vector half is out again: a published library appends to the list inside the right side, and the copy dropped its items (loft#3043).  A write a body shows is refused since (@C215); the temps remain for a `&text` handed to a function value.  Found beside it: a `&vector` written from a block that writes it (`v = { v = [9]; [4] }`) became a plain rebind into the block's store, freed at the return — now routed by the block's value (`assign_refvar_vector`, `LOFT_NO_AMP_BLOCK_VALUE`).  Suite `E-Asgn-Compound/a-right-side-no-body-shows-writing-its-place-answers-by-the-rule`, `B-Ref-Write/a-block-that-rewrites-the-amp-vector-it-answers-into-is-written-through` | `(E-Asgn-Compound)`, `(B-Ref-Write)` | all four | `place/a11`, `a12`; control `a03` |
| P15-D4 | **A text read through a link is read late.**  `r = &s`; `see(r, wt(s))`, the same with a block, a method's receiver, `r == w(s)`: the earlier operand answers the NEW text.  By its own name `s` it answers the old one   ✅ **Fixed with D5 (2026-12-14):** the scope pass copies a by-value text operand ahead of a later writer of any name its link reads — a local link's dependencies, and for a `&text` parameter every `&` parameter (`args::names_of_text`, `LOFT_NO_OPERAND_LINK_WRITE`; lil's `scope_args` the same).  Suite `E-Left/an-operand-read-through-a-link-is-read-before-a-later-write` | `(E-Left)`, `(F-Args)`, `(F-ParamText)` | **interpreter and `#width 32`; the compiled builds are right** | `alias/b03`; control `b04`; 5 matrix cells |
| P15-D5 | **A scalar read through a link is read late.**  `r = &x; q = r + wi(x)` answers `108` for `8`; the same for a float, a link to a field and to an element, and `==`.  Right when the link is read inside a larger operand or the writer goes through the link.  ✅ **Fixed with D4 (2026-12-14):** the C writer holds an earlier `&` local operand in a temp as it holds a parameter (`may_write_var`, the same switch; lil's `cgen_fn` the same).  The same suite cell | `(E-Left)` | **`--native` and `--ship`; the interpreter is right** | `alias/b10`; control `b11`; 2 matrix cells |
| P15-D6 | **An assignment in a later argument is seen for a struct and not for a vector.**  `see(v, { v = [9, 9]; 1 })` hands `see` the old vector; `seep(p, { p = P { … }; 1 })` the new struct; a vector replaced through `&` the new one.  Held against P4-R1 (*a plain name rebinds, only `&` writes its place*) the vector's answer is the ruled one.  ✅ **Fixed (2026-12-14):** a struct rebind re-mints the variable's store in place, so a struct argument a later argument rebinds is copied into a store of its own first; a write through the name stays shared (`args::copy_heap_operand`, the C24-R1 switch).  Found beside it: a copy of a parameter rebound there (`q = p; seep(q, { q = P { … }; 1 })`) read a freed store on the interpreter.  Suite `F-ParamHeap/a-struct-argument-a-later-argument-rebinds-is-handed-over-as-it-was` | P4-R1, `(F-ParamHeap)` | all four | `alias/b08`; 2 matrix cells |
| P15-D7 | **A vector bound twice is moved into a field as both builds, silently** (found beside D1, on `main` too).  `v = [1, 2, 3]; if c { v = [9, 9]; } h = HV { w: 1, r: v }` gives `h.r == [1,2,3,9,9]`; one bind per loop pass appends every pass; `v = mk()` in the branch leaves `[1,2,3]`; the same for `h.r = v`.  `(R-MoveLast)`'s build-into clauses found the buffer by one bind and retargeted every build onto the field.  ✅ **Fixed (2026-12-14):** a vector source is moved only when bound once (`use_analysis::move_elidable_source`, `construct_elide::try_replace_one`, `LOFT_NO_MOVE_ONE_BUILD`; lil the same).  Suite `R-MoveLast/a-vector-bound-twice-moves-into-a-field-as-it-stands` | `(R-MoveLast)`, `(B-Copy)` | all four | the suite cell |

D4 and D5 are one fault seen from each side: each backend takes an operand's value early
by a rule of its own, and a read through a link is outside both.  They are the pass's only
disagreement between backends, and each backend is the wrong one once.

D1 to D3 share a shape: an operand of a statement assigns a variable the statement is
already holding a place in.  None is a program anyone would write on purpose.  D2 and D3 are
silent; D1 ends the run with "a store was freed twice" on every configuration.

## Gaps

- **P15-G1 — the unary operators have no level in the formal grammar.**  `grammar.md` gives
  twelve levels, all binary.  The user doc states the level (tighter than every binary
  operator) and gives a reason that does not hold: *"the `-` is the sign of its operand,
  part of the primary expression"*.  `-2 ** 2` is `4`, and `-5.abs()` is `-5`: a method
  call, a field and an index bind tighter than the sign (`idiom/i01`, `i02`).  The build is
  consistent — postfix, then prefix, then `as` — and the rule to write is that one line.
  ✅ **Written (2026-12-14):** `grammar.md` `(G-Prefix)`, and `LOFT_OPERATORS.md`'s reason
  corrected.  Suite `G-Prefix/a-prefix-applies-to-its-operand-with-every-postfix`.
- **P15-G2 — `x = y = 5` is refused by "Expect token ;"** (`idiom/i16`), where
  `y = (x = 5)` gets a message that says an assignment answers no value (`idiom/i15`).
  ✅ **Fixed (2026-12-14):** an assignment followed by an assignment operator is refused once,
  at that operator, with the reason and the cure (`Parser::refuse_chained_assignment`).  Suite
  `E-Asgn/a-chained-assignment-is-refused-by-its-reason`.
- **P15-G3 — a write whose index the right side moved past the end lands nowhere,
  silently**: `v[2] = { v.remove(0); 5 }` (`place/a15`).  ✅ **Held (2026-12-14):** the rule
  gives this answer.  `(E-Asgn)` reduces the place while `v` holds three elements, and
  `layout.md` `(L-Null)` drops a write to a place that names no record, raising nothing.  A
  right side that grows the vector past a reallocation, or clears it, answers by the same two
  rules on both backends.  Suite
  `E-Asgn/an-element-write-whose-right-side-moves-the-end-past-its-index-is-dropped`.

## The docs and the catalogue, checked

`LOFT_OPERATORS.md`'s unary paragraph holds for every binary operator and its reason is
wrong against a postfix (G1).  The precedence table of `LOFT_OPERATORS.md` and of
`grammar.md` holds in all 338 cells.  @F27 (`if` as an expression), @F31 (`break`, the
labelled `x#break`: `idiom/i20`) and @F37 (the operator set) hold in what was run.

## Not probed

A keyed collection as the operand that is written.  A closure as the writer.  `par`.  A
generic.  A library.  The family's rules without a suite cell (`make rule-coverage` was not
read for this family).  `--html`.  The crossing with declaration order (C4).  Float and
`single` arithmetic beyond one row.  The 103 operator pairs that do not type under the
table: whether each is refused, and by what message.
