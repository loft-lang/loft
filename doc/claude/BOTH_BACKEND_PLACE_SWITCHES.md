<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend switches: the value or the place

Which switch gives back the previous meaning of a write to a name that stands for a place —
a parameter, a `&` parameter, a loop variable, a capture — and what checks it.  Each is the
first bisect step for the change @PLN236 made there ([value-or-place-build.md](plans/236-feature-crossings/value-or-place-build.md)).
The same holds for the order a write reduces its place against its right side — `(E-Asgn)`,
`(E-Asgn-Compound)` — when the right side writes the place
([p15-evaluation-order.md](plans/236-feature-crossings/p15-evaluation-order.md)).  Each change
is made at parse time or in the scope pass, so both backends run the same IR, and agreement
between them proves nothing: hand-computed cell values and the switch A/B are the evidence.  The other
lowering rewrites are in [BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md).

**`LOFT_NO_AMP_CONCAT_VALUE=1`** (`@FR-Col-Concat`, `@FR-B-Ref-Write`, parse time) refuses a
concatenation into a `&vector` parameter that does not start with it (`walls = other + [w]`) as
before; with it off the concatenation is a value of its own and the whole write replaces the
caller's vector (`amp_concat_is_a_value`).  The first bisect step for a wrong vector behind a
`&vector` parameter after a whole write.

**`LOFT_NO_SELF_SLICE_DEPS=1`** (`@FR-Col-Concat`, parse time) types the destination of a
concatenation whose first operand reads it — `v = v + [x]`, `out = out[0..at] + [g] + …` —
with the operand's dependencies again.  With it off the destination keeps its own, so it names
no store it does not own — not a slice's scratch store, which the exit frees, and not itself,
which a later `v += [y]` would read as no backing yet.  The first bisect step for elements
missing after a concatenation into its own operand, or a leaked scratch store per call.

**`LOFT_NO_VP_COMPOUND_PLACE=1`** (`@FR-Op-Compound`, parse time) makes `p ⊕= q` with a
program's operator rebind `p` to the operator's answer again, where `p` is a parameter, a `&`
parameter, a loop variable or a capture; with it off the answer is written into the place the
name stands for, key fields kept (`compound_into_place`, `copy_keeping_keys`).  The first
bisect step for a compound write through a shared name that the caller does not see, a keyed
element filed under its old key, or a leaked answer.  `own_sweep.py --cell` reads CAUGHT on
the cells that carry `@catches: LOFT_NO_VP_COMPOUND_PLACE`.

**`LOFT_NO_AMP_BLOCK_VALUE=1`** (`@FR-B-Ref-Write`, parse time) takes a block that writes a
`&vector` parameter for a build into it again: `v = { v = [9]; [4] }` and `v += { v = [9]; [4] }`
become a plain rebind that points the link into the block's store, freed when the function
returns.  With it off, a block counts as built into the parameter only when its value is the
parameter (`assign_refvar_vector`).  The first bisect step for a freed store or lost contents
behind a `&vector` written from a block.

**`LOFT_NO_REBOUND_PLACE_LIFT=1`** (`@FR-E-Asgn`, scope pass) leaves a write's place where it
stands when its right side rebinds the place's root (`v[0] = { v = [9, 9]; 5 }`): the element
reference is taken first and the write lands in the store `v` named before the right side ran
(`args::lift_rebound_place`).

**`LOFT_NO_MOVED_PLACE_LIFT=1`** (`@FR-E-Place`, scope pass) takes the address of a path through a
list where the path is written, before the later operands run: `e.defs[1]!.list[grow(e)]` reads the
room the list has left, and a write behind such a value is lost.  With it off, the indices are taken
into temps and the address after the last operand that may move a list (`args::lift_moved_places`,
`held_places::address_where_used`).  The first bisect step for a null, a stale value or a lost write
where one statement both names an element and calls a function that adds to its list.

**`LOFT_NO_LINK_IN_PLACE=1`** (`@FR-B-RefType-Return`, parse time) copies the record a `-> &T` call
answers before an index into one of its fields: `def(e, 1).list[0]!.n = 5` writes the copy.  With it
off, the index reads through the place, and depends on the variable that holds it
(`Parser::link_answer_holder`).

**`LOFT_NO_LINK_KEEP=1`** (`@FR-E-Place-Held`, `@FR-E-Place`, after parsing) hands an element of a called link's list
over in place where the function it goes to moves that list: `f(e, def(e, 0).list[1]!)`, with `f`
growing the list, reads the room the element left, or is refused.  With it off, a function that only
reads the element gets a copy (`scopes::link_keep`), and so does a read beside an index that moves the
list, `pick(e, 0).h[grow(e, 1)]`, where `pick` has an effect of its own.

**`LOFT_NO_RECORD_PLACE_TURN=1`** (`@FR-E-Asgn`) copies a record or a struct-enum into
an element with the value read before the place's index (`h.ps[next(h)] = made(h)` runs `made`
first).  With it off, an index that runs code or that the value can change is taken into an
`__index_N` ahead of the write (`Parser::record_place_turn`), and so are a call or a choice the place starts at
and the indices below it (`scopes::place_turn`).  Behind a `!` the indices and the test itself go ahead there
too: `v.rows[i(v)]![j(v)] = made(v)`.  A tuple's members all read the temps of one place; with the switch each runs
the indices again.  A local the value writes is
`fix_place_before_value`'s, which no switch turns off.

**`LOFT_NO_REMOVAL_PATH_ONCE=1`** (`@FR-E-Once`) leaves the path of a removal by key written at each place that
names it, `coll` and the lookup beside it: an index in it that runs a call runs twice, and once more for each
release of a generator the record holds (`scopes::place_turn::turned_removal`).

**`LOFT_NO_PLACE_HOLDER=1`** (`@FR-B-View`, parse time) types the name a write's place is bound to
(`mk().y[1] = [9]`) without the temp that holds the call's answer.  The name views that
temp (`Parser::held_answer`) otherwise; without it the scope pass releases the answer twice
(`@FR-H-FreeTwice`).

**`LOFT_NO_HELD_SLOT=1`** (`@FR-E-Once`, parse time) writes a `T?` record slot by naming its place
in every step, the clear, the tag and the payload: `slot(h) = null` calls `slot` twice, a present
value three times.  With it off, a place whose address runs code is bound to a view first
(`Parser::held_slot`).

**`LOFT_NO_CONSTANT_PLACE=1`** (`@FR-H-WriteLocked-Static`, parse time) knows a constant only by its name
and an element read off it: `ROWS[0]!.n = 9`, `PRIMES.remove(0)`, `for e in ROWS { e.n = 9 }` and `f(ROWS[0]!)`
with a function value that writes change the constant.  With it off one question answers for every
spelling (`Parser::constant_place`): a write is refused, a writing parameter gets a copy.

**`LOFT_NO_GROUP_VERSIONS=1`** (`@FR-Col-Group`, after parsing) calls the function as it was written where
it is handed a member of a linked group by `&`: `add(s.es, 2)` appends to the list and the hash beside
it misses the record, and `f(s.es, 2)` through a function value compiles.  With it off the
call goes to a version of the function for that field, read from the function's own text
(`Parser::mint_group_versions`): its key is the function's with `@of_<parameter>_<struct>_<field>`, one
for each file that calls it.  A program with no linked group makes none.

**`LOFT_NO_COMPOUND_OLD_VALUE=1`** (`@FR-E-Asgn-Compound`, scope pass) lets a text append read
its variable after a function VALUE its right side hands it to: `s += f(s)`, with `f` a held
`fn(&text)` that appends `x` and answers `y`, is `axy` where the rule says `ay`.  With it off the
variable's value is taken into a temp first and set back after the right side
(`args::read_compound_place_first`).  A write a body shows is refused before either (@C215).

## An operand read before a later operand writes it

`(E-Left)`: an operand's value is its contents when it is reduced, so an earlier operand reads
the place as it was before a later operand of the same call writes it.  These switches give back
the reads that came too late ([p15-evaluation-order.md](plans/236-feature-crossings/p15-evaluation-order.md)).
The first is made by each backend on its own, so there the two backends disagreed: a cell's
hand-computed value is the evidence, on both.

**`LOFT_NO_OPERAND_LINK_WRITE=1`** (`@FR-E-Left`, scope pass and C backend) decides by an
operand's own name alone whether a later operand writes it, so an operand read through a `&`
link is read after the write: on the interpreter a text (`r = &s; see(r, wt(s))` answers
`NEW/1`), on the C backend a scalar (`r = &x; r + wi(x)` answers `108`).  With it off a link
counts the place it reads: the scope pass's `names_of_text` counts a `&text` operand's
dependencies and, for a `&text` parameter, every `&` parameter; the C writer's `may_write_var`
holds a `&` local in a temp as it holds a parameter.

**`LOFT_NO_OPERAND_HEAP_COPY=1`** (`@FR-E-Left`, `@FR-F-ParamHeap`, scope pass) reads a struct
or vector operand where it stands.  An operator's operand then answers what a later operand
wrote into it (`v == step(v)` answers `false`, `q + wpp(q)` adds the written record), and a
struct argument a later argument rebinds is handed over as the new record
(`seep(p, { p = P { … }; 1 })`, since a struct rebind re-mints the variable's store in place).
With it off `args::copy_heap_operand` copies the operand into a store of its own first: for an
operator wherever a later operand writes it, for a call only where it is rebound.  A call's
argument written THROUGH its name stays shared (`@FR-F-ParamHeap`).

**`LOFT_NO_EXIT_LIFT_RELEASE=1`** (`@FR-O-Complete`, scope pass) leaves such a copy behind where a later
operand is left by a `return`, a `break` or a `continue`: `v == (if stop { return 7 } else { push(v) })`
leaks the copy of `v`.  The copy is made after the operands were scanned, so the releases of an exit in one
of them do not name it; with it off `exit_lifts::release_lifts_on_exits` adds its release to each.

**`LOFT_NO_CAPTURED_LIST_NULL=1`** (`@FR-L-CapWrite`, parser) writes the mark of a `null` that a closure
gives a captured `vector<T>?` into the closure's own record, over its pointer to the list: the function's
list stays there, empty, and its store is never released.

**`LOFT_NO_PLACE_FOLLOW=1`** (`@FR-E-Place`, before the scope pass, BOTH backends) leaves a written place at the
position the program wrote, where the right side moves the elements of its list: `v[1]!.n = f(v)`, with `f`
inserting in front, then writes the element that arrived there.  With it off the position is a local that is
changed beside each insert, removal or reverse, and a function that moves the list runs in a form handed that
local (`f@pf_…`).  The first bisect step for a write that lands in a neighbour.
It also keeps a call that answers a link where it is written, so a write behind one is refused where its key moves
the list (`parser::place_links`).
`LOFT_PLACE_FOLLOW=report` names each write that is not followed, with the reason.
