<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 P3 — a link to an element of a collection

Part of the P3 record ([p3-field-links.md](p3-field-links.md), which holds the batch, its
defects and the rules owed): what a link to an element means, the decision on growth, a
link that follows its element, and a link whose own element is removed.  Probes:
[probes/p3-field-links/element-link/](probes/p3-field-links/element-link/) and
[probes/p3-field-links/follow/](probes/p3-field-links/follow/).

## A link to an element — what the programmer means, and what can be built

Asked by the owner of the call the ruling would start to refuse (`q22`: a callee handed
an element together with its vector, which grows the vector and replaces the element):
*what is logical for the programmer, and can it be made to work?*  A meaning has no
formal answer to recover, so it is read off the programs people write
([probes/p3-field-links/element-link/](probes/p3-field-links/element-link/), 47 programs,
each link form beside the index kept by hand).

A link to `v[1]` can mean three things: the **address** of the element's bytes (what a
link is today), the **position** — element 1 of `v`, whatever stands there — or the
**identity**: the record `two`, wherever it goes.  The link names `two`; then the event;
then a write through the link.

| The event | Meant | Address — today | Position | Identity |
|---|---|---|---|---|
| the vector grows at its end (`c1a`); in a loop (`c8a`) | `two` | refused | right (`c1b`, `c8b`) | right |
| a callee grows it, then REPLACES the element (`c2a`, a thousand appends `c2c`) | `two` | right — by the copy of D5 | right (`c2b`) | right |
| a callee grows it, then writes ONE FIELD (`c2d`, `c2e`; a plain parameter `c2g`, `c2h`) | `two` | refused | right | right |
| an outer vector of a nested path grows (`c11a`, in a callee `c11c`) | `two` | refused | right (`c11b`) | right |
| a key is added to a keyed collection (`c10c`, in a callee `c10h`) | `two` | refused | — | right (`c10d`) |
| another key, a constant, is removed (`c10a`) | `two` | right | — | right (`c10b`) |
| an element after it is removed (`c3a`) | `two` | refused | right (`c3b`) | right |
| an element before it is removed (`c4a`) | `two` | refused | **`three`** (`c4b`) | right |
| it is removed itself (`c5a`) | nothing | refused | **`three`** (`c5b`) | absent |
| an element is inserted before it (`c6a`) | `two` | refused | **`one`** (`c6b`) | right |

**The reading.**  Position and identity give the same answer for every growth, and part
at every event that renumbers; the address agrees with neither, and refuses the rows on
which every meaning agrees.  The refusals of the upper half have no reason a programmer
can state from the program: nothing happened to `two`.  Their reason is in
`(B-Disturb)`'s own words — *"a container that outgrows its allocation is copied into a
larger record and every element moves"* — an allocator fact, promoted to a language
event.  The rule's next sentence is right, and argues the other way once the link is not
an address: *"whether it reallocates is an allocator fact the author cannot see"*, so
growth must answer alike on both sides of the capacity — and the answer that needs no
allocator fact is that growth at the end disturbs no element link.  Two rows show the
present line is not one a programmer could draw: after the same growth the callee may
replace the whole element and may not write one field of it (`c2a` against `c2d`); and
the form the refusal recommends, the index kept by hand, is silently wrong on the three
rows where a refusal is the right answer.

**What is logical**: a link to an element names the element its selector picks — an
index in a vector, a key in a keyed collection — and an event disturbs it exactly when
it can change WHICH element the selector picks.  Growth at the end and a keyed add never
do.  A removal, an insert, a sort, a re-key, a reassignment and an overwrite of the
holder can, and stay refused as they are; `c3a` stays refused with them, since the
compiler cannot place a removal against the link.  A program that needs a link to
survive a removal has the keyed collection, where the key is the identity (`c10a`).  The
`for` loop's own refusal (`c9a`) is untouched: whether new elements are visited is a
question of meaning, not of layout.

**Can it be built.**  Measured:

- The position form answers right in every configuration and on both builds, written by
  hand: `c1b`, `c2b`, `c8b`, `c9b`, `c11b`, `c10d`.
- The compiler already tells the events apart for a callee and for a container field
  (*"`spawn` grows `all`"*, *"`drop0` removes from `all`"*, *"cannot grow `b`"*).  For a
  LOCAL vector an append and an insert are reported as a reassignment (*"cannot give `v`
  a new value"*, `c1a`, `c6a`, `c8a`): that classification is owed first.
- The stored-back copy of D5 IS a position link, built at the call boundary — it is why
  `c2a` runs, across a thousand appends (`c2c`).  It is the wrong build of the right
  idea: stale during the call (D5) and resolving the position by running the expression
  again (D10).  The construction is the saved index VALUE, resolved at each use.
- The rules already hold one view that survives a realloc because it names a slot and
  not an address (`(B-View-Depth)`: `a = vv[0]; vv[0] += [9]`).

**What it does to the ruling.**  P3-R1 stands either way.  With an element link held by
position its build breaks nothing: `q22` and `c2a` keep running and become live, `c2d`
starts running, `q23` and `c2i` are refused for the removal, and D10 goes with the
store-back.  With an element link left an address, `q22` is refused.

### The decision, its alternatives validated (2026-12-03)

The first sketch of the build was a link value carrying its kind at run time; the owner
ruled run-time kinds out (they block optimisation), so the alternatives are compile-time
ones.  An earlier plan met the neighbouring question: @PLN130 F9 considered a link
that FOLLOWS its element across a removal and the maker declined it (run-time arithmetic
for each link).  The owner asked for it again after this table was written, and the
language has since built exactly that for a walk: X4 is measured in
[the next section](#a-link-that-follows-its-element--how-hard-measured-2026-12-03).
In X1–X3 a removal stays refused.

| | A link to an element, and its container grows | Validated | Where it stops |
|---|---|---|---|
| X1 | **Refused**, as today for a field write and a local link — and, with P3-R1, for `q22` too.  The programmer keeps the index by hand | existing code that hands an element over beside its container: 48 calls in 23 of 6,021 programs, every one a test or probe of this rule; none in `lib/`, `default/` or the core libraries | it ADDS an error to a call that runs (`q22`, `c2a`), where COMPATIBILITY.md asks first for *"a rewrite to correct function, not an error"*.  The index by hand has two silent traps: a removal (`c4b`–`c6b`), and a callee that gives its container parameter a new value, after which the index picks from that (`s6`: `one:1 two:2 three:3`, where the link form answers `TWO:20`).  And the refusal does not reach a function value at all (D13) |
| X2 | **The compiler writes the index form.**  In a frame, a use of the link after the growth is the element at the index saved at the bind.  Across a call, the callee is compiled in a second form that takes the container and the index in place of the element, chosen at the call site where the pair is passed | the form written by hand is right on both backends in every case tried: a field write and a read-back after one append and after a thousand (`s1`, `s2`), a nested path with one index a level (`s3`), a keyed element by its key (`s4`), handed on to a second callee that grows again (`s5`), in a frame and in a loop (`c1b`, `c8b`).  Cost at the ship tier, a hundred million accesses (medians of six): by address 505 ms, by index in the callee 487 ms, by index in the frame 484 ms, a local link 483 ms, a `&Rec` parameter 660 ms — the index costs nothing measurable | a callee that is not known where the pair is passed (a function parameter) has no second form: refused there.  An element named by a place return has no index to keep (`s8`): refused, as today.  The second form holds the container under a name of its own (`s6`), and the index is the VALUE at the bind (`s9`, D10).  **Not measured:** the code a second form adds; a keyed element's lookup at each use |
| X3 | **A wider `&Rec` for every link**: the container's place and an offset | not buildable by hand.  A bound from the same timing: the `&Rec` parameter is already the slowest form, 660 ms against 505 | every `&Rec` pays, the ones that never meet a growth included |
| X4 | The link follows its element (identity), as a walk's place does `(I-Position)` | the mechanism exists and holds in 10 walk and cursor probes; a registered step costs 5.3 ns against 1.0 ns; the fix-up written by hand is right in 6 cells (`follow/`) | a removal of the linked element itself has no answer for a `&Rec`; a use pays where the compiler cannot see the move — the next section |

**Recommended: X2**, with X1's refusal where no index exists or the callee is unknown.
It is the rewrite the compatibility rule asks for before an error, it is decided at the
call site at compile time, only a call that grows a container under a live element link
pays for it, and the ruling then breaks no running program.  **The owner's call — not
ruled, not built.**

### A link that follows its element — how hard, measured (2026-12-03)

The owner's question: can a link into a vector behave like an iterator, so that an insert
or a removal before it leaves it on the same record?  Three things were measured
(`probes/p3-field-links/follow/`, 19 programs and a census, `tuxedo-loft2` at `a441a9105`).

**1. The language already does this for a walk — on `tuxedo-loft2`, not on `main`.**
`(I-Position)`: *"the walk's place is the ELEMENT it gave last, and it follows that
element while v changes, whoever changes it"*.  A removal or an insert before the place,
made in the body, in a function the body calls or through a function value, skips nothing
and repeats nothing (`w1`–`w7`); a cursor is the same walk, and `it#remove` after a
removal before it removes the item it gave last (`c1`); a reorder is refused where the
compiler sees the walk and halts the program where it does not (`w8`, `w9`).  On `main`
the same programs skip an element (`w1`: `one three four`), do not end (`w2`) or write the
wrong element.  The mechanism is a table of running walks in each context
(`src/walks.rs`): every operation that moves a vector's elements reports to it — insert,
remove, clear, keep-range, prepend, rotate, the record a growing vector moves to, a holder
that moves when an outer vector grows — and each entry holds the current index of the
element given last (`item_at`).  It has an entry kind for ONE tracked element already
(`begin_item`), which the cursor uses.

**2. Its price, and the language's own answer to the price.**  Ship tier, a hundred
million steps, medians of five (`t1`, `t2`): a plain walk 103 ms over integers and 103 ms
over records; the same walk registered (`LOFT_NO_WALK_PLAIN=1`) 534 ms and 545 ms — 5.3 ns
a step against 1.0 ns.  That is the owner's objection to a run-time answer, in a number.
The walk does not pay it by default: `(R-WalkPlain)` keeps the plain step wherever the
compiler proves that no move can reach the walk — no moving operation in the body or in a
function it calls, no call through a function value, no `yield`.  Run time is paid only
where compile time cannot answer — the owner's own condition: where the vector is proved
unaltered, the code is today's code.  How often the proof holds, counted with
`follow/walk_census.sh`: in the self-hosted compiler (276 files, 247,627 lines of loft)
**54 of 2,607** vector and slice walks are registered, 2.1 %; in the sources of the seven
core libraries 2 of 26.  For a LINK the proof has less to cover — the statements between
the bind and the last use, not a loop body — and the same code shows what is at stake:
it binds no local link at all and declares 213 `&` parameters, so the links that matter
are an element handed to a `&Rec` parameter.  Every one of them compiles today, which is
the proof: `(B-Ref-Reshape)` refuses the rest.  The proof's one hole is a call through a
function value, which the refusal does not see (D13) and the walk's rule does.

**3. The fix-up without a table.**  A link held as its container and an index (X2) follows
a move the compiler can see by arithmetic at the MOVE, not at the use: a removal at `j`
takes one off when `j < i`, an insert at `j` adds one when `j <= i`.  Written by hand it
is right on both backends in five cells — a removal before and after, an insert before,
at and after (`h1`) — and behind a function value when the mover hands the shift back
(`h2`).  An inner element does not move when an OUTER vector grows (`n1`), so a nested
link needs the fix-up only at its own level.

| Part | Exists | To build | Hard? |
|---|---|---|---|
| Every mover reports its move | yes, both backends, for the walk | nothing | no |
| One tracked element | yes (`begin_item`, `item_at`) | a link registers at its bind and ends at its last use; a frame's entries already end with the frame | small |
| Which links register | the analysis exists twice: `(B-Ref-Reshape)` finds a move under a live link, `(R-WalkPlain)` finds a move that can reach a walk | a link is registered exactly where it is REFUSED today, and stays an address everywhere else.  No program that compiles today changes or slows | small; and the walk's clause for a function value closes D13 for an element in the same step |
| A move the frame sees | the index form (X2) | the fix-up emitted at the move: one compare and one add, nothing at the use | small |
| A use of a registered link | — | the element at `item_at`: a table read for each use.  **Assumed** near the walk's 4 ns from the step timing; not measured for a link | the price |
| The linked element ITSELF is removed | the walk does not give it; the cursor's `item_at` is `-1` | a `&Rec` has no absent state, and the index of a removal is a run-time value, so the compiler cannot tell "before" from "at": every removal under a following link carries a test and a halt, or the link's type becomes `&Rec?` | **the design question** |
| A `&Rec` parameter | an address | a callee that moves elements needs the second form of X2; a kind chosen at run time is ruled out (C18) | as X2 |
| A reorder | refused or halted for a walk | the same rule, word for word | no |

So the code is small, because the hard half — every mover reporting, on both backends —
is built.  What it costs is a decision in two places.  An INSERT (and growth) has no
removed case: following it is the fix-up of part 3 where the frame sees the move, and
needs no table.  A REMOVAL trades today's compile-time refusal for a run-time halt on one
path (the linked element was the one removed), and a use behind a call the compiler
cannot see pays the table.

**The owner's direction (2026-12-03): a link follows its element, and where the vector
is proved unaltered the code is today's.**  Taken into the plan as C13
([README.md § C13](README.md#c13--a-link-follows-its-element-the-owners-direction)), in
this order: growth and inserts at compile time (X2 with the fix-up, the second form
across a call); then the loop, where a walk that moves its own vector is registered
already, so its variable and `e#index` read the place it follows (`v1`, D15) at no price
that walk does not already pay; then a removal under a local link (`l1`).  **Not
measured:** whether a cheaper registered step exists (the 5.3 ns is this table's step, a
call into the runtime with a bounds and a generation check, not a floor); why each of
the 54 walks is registered.

### The next decision: a link whose own element is removed (2026-12-03)

Following answers every move but one: the element the link names is itself the one
removed.  The compiler cannot rule the case out — the index of a removal is a run-time
value — so the meaning has to be chosen.  Eight use-case programs, each run today
(`follow/u1`–`u8`), and each alternative written by hand (`follow/g*`):

| Use case | Today | G1 halt | G2 keeps the value | G3 refuse the removal | G4 absent |
|---|---|---|---|---|---|
| `u1` remove the later duplicates, then mark the current element | marks lost (`a:1 b:2`, an advice) | right | right | refused | a guard at every use, then right |
| `u8` a write after ANOTHER element was removed | lost in every turn | right | right | refused | a guard, then right |
| `u3` a call that may remove any element, the current one too; then count the strike | every count lost | **halts** in the turn the element removes itself | right; the count on the removed one goes to the kept value | refused | a guard, then right |
| `u2` the element removes itself and is then read | right (`gone:two`) | **halts** | right | — (`e#remove`) | **nothing to read** |
| `u4` remove the current element and insert it at the front | right | **halts** | right | refused | **nothing to insert** |
| `u7` clear the vector, then read the variable | right (`last:two`) | **halts** | right | refused | **nothing to read** |
| `u5` a callee removes the element its `&Rec` names, then writes it | refused | halts | the write goes to the kept value | refused | a guard in the callee |
| `u6` a cursor's item removed by index, then `it#remove` | removes nothing | — | the same | — | the same |

**G1 — halt at the next use.**  By hand: `g1`.  The test is at the move, and a use costs
nothing.  It halts three programs that run today (`u2`, `u4`, `u7`) and turns `u3` into a
crash that depends on the data.

**G2 — the link keeps the value.**  `(I-Item)` and `(H-Materialise)` already say this of
the loop variable; G2 keeps the rule and narrows its moment from ANY disturbance to the
removal of that one element.  By hand it is right in three cells on both backends (`g2`:
removed before, itself, after), with the following half as a link bound again at the
move (`g2_link_reaimed_at_move`) and, across a call, one callee given the element or the
kept value by its caller (`g2_param_given_either`).  The only column that breaks no
program that runs today, and it turns the three lost writes right.  Where it stops: a
write after the removal reaches the kept value and not the vector, which is what removal
means but is silent; the link has two states.  Held as an address that is re-aimed at
the move, a use costs nothing; held as a test at each use it costs 0.3 ns (`t3`, ship
tier, a hundred million uses, medians of five: 172 ms plain, 199 ms tested).  One local
link cannot go from an element to a variable today (`g2_one_link_two_places`), so the
re-aimed form has no hand-written probe in a frame.

**G3 — refuse a removal that can be the linked element.**  Inserts and growth follow, a
removal stays refused (`l1`, `u5`).  No run time and no second state; but `u1`, `u3` and
`u8` are the programs the direction is for, and a loop cannot be refused where it runs
today, so the loop keeps `(I-Item)`'s copy and its lost writes.  `u1` is the one of the three the compiler
can settle: its every removal runs only where `k > e#index` held, so it lies after the current
element and the loop variable stays a view (@C190, P3-D37).  `u3` and `u8` need the run-time
position.

**G4 — the link becomes absent.**  By hand: `g4`, right in three cells.  Explicit, and
a use is the programmer's own test.  It takes the value away from `u2`, `u4` and `u7`,
which run today, and asks for a guard at every use after any removal.

**Ruled (owner, 2026-12-03): G2.**  *"On the element itself the variable points to the
removed object.  So it can still be observed and even changed.  But those changes will
not land anywhere unless it is added again to the underlying structure before it ran
out of scope."*  Seven probes hold the ruling (`follow/k1`–`k7`), and all are right
today on both backends with the store records silent, because `(I-Item)` already keeps
the value: changed and added again, the change lands (`k1`, by calls `k4`, after
`e#remove` with the walk going on `k5`); changed and not added, the variable reads its
change and the vector has none of it (`k2`); a change made AFTER the adding does not
land, since an insert copies (`k3`); a thousand removed objects with a text field end
with their scope (`k6`).  They are the guards C13's step 4 must keep green when it
narrows the copy to this one case.

The three sub-points, settled by the owner's measure (2026-12-03) — the simplest rule
that reads as logical.  Where several views of one piece of data can be kept correct,
they are; the plan does not go all the way, since following every case of which change
is visible through which name is arduous:

1. **Two names of one element are one element while it is in the vector; after its
   removal, keeping them one is welcome where it comes at no extra machinery and is not
   required.**  Today each keeps its own value (`k7`: `a three:30 b three:3`); a build
   that keeps them together is as right.  A program relies on neither.
2. **The advice goes.**  `view-copied` fires today wherever a removal is reachable; under
   the ruling no write is lost unless the element is the one removed, so the compiler
   has no site to name.  The docs say what a write to a removed element is.
3. **`e#index` keeps the position the element was removed at**, which costs no change
   of type.

## A removal followed at compile time (2026-12-06)

The owner's direction for C13's steps 4 and 5: following a removal adds no run-time
behaviour.  No link or loop variable is registered and no use reads the walk table; the
table stays what it is on `tuxedo-loft2`, the walk's own next step where `(R-WalkPlain)`
has no proof.

**The lowering.**  The followed element is its container and an index, as in steps 1–3.
At each removal the compiler can see, it writes the fix-up beside the removal:

| the removal at `j`, the element at `i` | the fix-up | after it |
|---|---|---|
| `j > i` | nothing | the link names `v[i]` |
| `j < i` | `i -= 1` | the link names `v[i]`, bound again |
| `j == i` | the element's value is written to the keep place before the removal | the link names the keep place (C14, G2) |

The compare is on two positions, at the move; a use is a plain link use in every row.  The
keep place is owned by the frame that holds the link: one place per followed element, of the
element's own shape (C18 — a link to an element and a link to a plain local are two types
today, so a kept value in a local cannot take the link over), released where its frame
ends whether or not a removal filled it.  Nothing about it is decided at run time: it is
written or it is not, and its release is unconditional.

**Across a call.**  A callee that removes from the container is compiled in a second form
that takes the followed position by `&` and the keep place, and carries the fix-up at its
own removals; the caller binds its link again once, after the call.  It is the by-index form
of step 2 with a position the callee may change, and one mode of the variant registry
([p4-variant-registry.md](../239-runtime-lifetime-removal/p4-variant-registry.md)).

**Where it stops.**  A remover the compiler cannot see — a call through a function value
that may hold more than one function, a body outside the compilation — gets no second form.
There a link keeps `(B-Ref-Reshape)`'s refusal, and a loop variable keeps `(I-Item)`'s copy
with its advice: today's behaviour, and nothing new.

**By hand, both backends, `LOFT_STRICT_STORES=1`, branch tip e931d13f41:**

| probe | what | answer |
|---|---|---|
| `follow/h3_removal_fixup_in_frame` | `u8`'s loop with the fix-up in the frame, then the same loop removing its own element | `one:11 three:13 four:14` / `one:11 three:13 four:14 kept:two:12` |
| `follow/h4_removal_fixup_in_callee` | `u3`: the callee in its second form, the link bound again after the call | `one:11 three:13 four:14 kept:two:12` |

Both are the answers C14's table gives G2.  **Not measured:** the code the second form
adds; the fix-up under a loop that removes at more than one site; a keyed container, where
a removal changes no other element's key and only the `j == i` row is left.
