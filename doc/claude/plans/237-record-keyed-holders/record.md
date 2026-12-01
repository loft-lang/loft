<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 237 — the full record: design, measurements, and each phase's evidence

The plan's working document as it stood when the plan closed (2026-12-01), kept as the record
of how each phase was cut and measured.  [README.md](README.md) is the closure summary; the
reference for what was built is [STORE_RECORDS.md](../../STORE_RECORDS.md).  The Status block
below is the last one the plan carried while active.

## Status

Active — P0 done: it FALSIFIED the record-keyed holder this plan opened with
([`probes/answer.md`](probes/answer.md)); re-cut around what the three shapes need.  Q1 done:
the two one-pass shapes read clean; it costs one CAUGHT pair that was caught only through a
path the program never takes (below).  Q3 built and measured: it adds false findings and is
withdrawn.  G0 done: a set of heap graphs carried beside the records
(`src/store_records/shapes.rs`, `LOFT_RECORDS_SHAPES=1`) and compared with them over the
stash shapes and the suite (below).  G1 active (owner: grow the graphs over the lowerings and
make them the checker): the value register, call summaries and the reduced product are in;
the lifts, the return buffers, the owner witness's cures and the coalesce temps are
modelled, and tuple members and the parameter rebind; the graphs read every clean suite
cell clean and catch every `@catches` pair the records catch (51 with a finding of the
fault's kind), and one the records miss; no function gives up.  Left: the graphs as the
checker.  The
directory keeps its first name.  Tracked by
[`loft-lang/plans#237`](https://github.com/loft-lang/plans/issues/237) (`@PLN237`).

The store records ([STORE_RECORDS.md](../../STORE_RECORDS.md)) say who holds a store by the
VARIABLE NAMES that point into it (`SInfo::live`, `alts`, `ended`, `stale`, `handed_by`,
`cover`).  A capture in a closure record's owner slot is held by the names that reach the
record — `___clos_N`, a fn-ref (`first`), a kept view (`__kept_N`), a displaced value
(`__fkeep_N`) — and that fact does not survive their rebinds, resets and joins.  Over the
24 shapes of `probes/stash_matrix.py` (a closure kept in a fn-ref across loop passes) three
shapes read a false use after end of the captured local with every cure on, all present on
main (loft#2719 family; STORE_RECORDS.md § The pair relation, Open):

| shape | what reads wrong |
|---|---|
| stash every pass, rebind on one (`every_before_*`) | the displaced record's cascade ends the store the hand-over moved |
| stash on one pass, no rebind, one fn-ref (`one_none_1`) | the same, through the record a later pass displaces |
| stash under a parameter, no rebind, one fn-ref (`par_none_1`) | the same |

Two cures were built and measured, and taken out: keeping a slot's null (`hold` keeps only a
slot's stores, so the take reads as unreachable) changed nothing alone; with a cascade that
ends the store only on the alternatives naming its record, the use after end stayed and
false leaks appeared, because after a join `[w, first, ___clos_1]` claims two records hold
one store and the end depended on which generation of the record the drop read first.  G1 done.  H active (owner): one
checker with two layers — the records keep the lowering's knowledge, leaks and the scope
check; the graphs judge what needs facts that hold together on one path — H1 first.

## Goal

The records decide every guard the hand-over runs (`scopes::closure_keep_handover`), so the
three shapes read clean, nothing in the suite moves, and no `@catches` pair stops reading
CAUGHT.

P0's verdict: neither false finding is a lost holder.  Both are hand-over guards the checker
cannot decide, so it follows arms the program never takes — a fn-ref's closure against a
local (`distinct(OpFnRefClosure(__fkeep_5), __kept_2)`: `pairs::place_of` has no place for
`OpFnRefClosure(x)`) and a slot against a slot (`distinct(slot(___clos_1, 0),
slot(__kept_2, 12))`: `pair_places` drops slot-to-slot pairs).  And one exit's certain end
runs through ONE earlier record (`one_none_1`: `first` names R1 after R2 was built), which an
older-generation key cannot carry and the name `first` can.

## Effort + design

- **Effort:** MH
- **Design:** ~ (the pair relation's two missing place kinds; Q1 decides their shape)

## Composition matrix — Stage A

The spec is `probes/stash_matrix.py`: stash (every pass / one pass / under a parameter) ×
rebind of the captured local (none / before the build / after it / before it every pass)
× one or two fn-refs.  Today: 2 false findings (`every_before_*`), 8 misses with the hand-over off.  Done
means 0 false findings, and every cell's runtime still clean.  Beside it, the whole suite
under the records (`scripts/own_sweep.py --switch ''`: CLEAN 1777/1777 today) and
`scripts/catches_records.py` (76 CAUGHT of 118 today; the witness-off pair Q1 lost is not in
the baseline).  The axes held fixed: one captured
local minted by a call, a `for` loop of three passes, a closure with no arguments.

No crossing pass: the work is internal to the checker and ships no language surface.

## Sub-arcs

| Item | Source | Verify | Status |
|---|---|---|---|
| **P0** — the answer by hand | [`probes/answer.md`](probes/answer.md) | falsified if a certain end rests on the older-generation summary | Done — falsified the record-keyed holder |
| ~~P1–P3~~ — a holder type, record holders, the name stand-ins retired | — | — | Withdrawn by P0 |
| **Q1** — a place for a fn-ref's closure | `pairs::place_of`, `copy_pairs`, `settle_vars`, `join_slots` | `one_none_1` and `par_none_1` read clean (stash matrix 4 → 2 false findings), each of the four parts needed (its switch off brings the finding back); sweep CLEAN; one CAUGHT pair lost (below) | Done |
| **Q2** — slot-to-slot pairs | `pair_places` (`(Slot, Slot) => {}`) | the hand-over's `distinct(slot(r, 0), slot(k, 12))` decided; `every_before_*` read clean, the same gates | Open |
| ~~Q3~~ — a slot keeps its null | `Run::hold`, `join_slots` | built: a mixed null-or-store write keeps the null, a join of a held slot with an empty one adds it.  It brings back the one-pass shapes' false finding, adds one to the suite cell `L-CapOne/2281-…`, and removes none | Withdrawn by measurement |
| **Q4** — the misses | the 8 misses of `stash_matrix.py` | re-scored; a rebind shape CAUGHT gets a cell and `@catches`, and the catches baseline only shrinks | Open |
| **G0** — a set of heap graphs beside the records | `shapes.rs`; the hooks in `eval` (bind, call, test, join) | `probes/shapes_compare.py` over the stash shapes and the suite: the records' results unchanged, every disagreement listed | Done — see below |
| **G1** — the graphs over the lowerings | `shapes.rs` | `shapes_compare.py`: the records-only catches go to 0, the graphs' false findings on clean cells to 0, every stash shape as G0, no function gives up | Done — see below |
| **H1** — one checker reports both layers | `shapes::on`, `lifetime_check`, `own_sweep.py` | the graphs run wherever the records do (`LOFT_RECORDS_NO_SHAPES=1` turns them off); a `SHAPE` finding counts as a finding for the sweep, the catches gate and the lifetime report; `records_lifetime_ratchet` (every program in `tests/scripts`, the selfhost cells and the suite) still reads clean, the sweep CLEAN, the catches gate green with the witness-off pair CAUGHT; the cost measured | Done — see below |
| **H2** — the graphs veto the records' false findings | `store_records.rs` (`analyse_all`), `ShapeRun::vetoes` | where a function's graphs ran fully (none gave up, none forgot a local), a records `use-after-end`, `double-end` or `wrong-end` no graph reproduces is dropped; each veto rule a cell that shows it drops only a false finding | Done — see below |
| **H3** — the records' patches retired | `pairs.rs`, copy pairs, the settle, the unreached-slot join, `alts` | each switched off on the combined checker, measured by the sweep and the catches gate, and removed only where nothing moves; the lowering's knowledge, leaks and the scope check stay | Done — 8 removed (below), 6 more by H3b |
| **H3b** — the graphs judge leaks | `shapes.rs` (`shapes_exit`, `shapes_map`, `vetoes_leak`) | the graphs' leak evidence per site; a records leak they vouch for is vetoed; the leak-guarding narrowings measured again | Done — 6 removed, 3 kept (below) |
| **H4** — coverage from real defects | the defect's own sub-arc | every new store-lifetime defect's cure pair reads CAUGHT by the combined checker (either layer); loft#2721's walk: the graphs' walks over `is_walk_hold` | Walk done (below); stays open for the defects that come |
| **H5** — findings in loft terms | `shapes.rs` (`witness`, `label`), `store_records.rs` | a finding and its path name the program's locals, calls and lines ("the walk at line 6 still reads `h`'s records; `hreset` at line 6 replaced them"); the lowering's temps and ops only under `LOFT_STORE_EXPLAIN_ALL` | Done — STORE_RECORDS.md § A finding in the program's terms |
| **G2** — the graphs beside the running program | `loft debug` | at a stopped line, the frame's real heap matches one graph of that line's state; none matching is a fault of the graphs, named there | Proposed |

## What Q1 built

The closure place alone moved nothing.  `one_none_1` needed four parts, each behind its own
switch, and each one's absence brings the finding back:

| Part | Switch | Why the shape needs it |
|---|---|---|
| `OpFnRefClosure(f)` is the place of `f`'s local | `LOFT_RECORDS_NO_CLOSURE_PLACE` | the hand-over's guards compare a fn-ref's closure |
| a compared copy pairs its source (`copy_pairs`) | `LOFT_RECORDS_NO_COPY_PAIRS` | `__fkeep_5 = first` and `__kept_2 = ___clos_1` are compared only through their copies |
| a test narrows the other local of a pair (`settle_vars`) | `LOFT_RECORDS_NO_VAR_SETTLE` | `OpRefIsNull(__kept_2)` must narrow `__fkeep_5` to null |
| an unreached record's slots do not widen a join | `LOFT_RECORDS_NO_UNREACHED_SLOTS` | the skip arm, where no name reaches the displaced record, kept its slot holding `w`'s store |

The fourth did what Q3 was meant to do: the take arm's null never has to survive the join,
because the other side's slot is dead.

The closure place cost one CAUGHT pair: the every-pass cell with `LOFT_NO_KEPT_CAPTURE_WITNESS`
had been caught only through a path the program never takes (the pass-end release with
`___clos_1` kept by neither fn-ref, though both arms of `if i == s` stash it).  The real defect
is a double free at the exit, through two cascades the records each see as a MAY end.  A check
at the build (a local written into an owner slot while another live record's owner slot holds
the store) caught it, and was withdrawn: it also fires on three suite cells where the code
generator owns a capture twice for a moment and gives one up before any cascade
(`L-CapOne/2281-…`, `L-CapOwn/1476-…`, `L-CapOwn/a-rebuild-in-a-loop-…`).

## G0 — the graph set beside the records

The records keep one value set per local and per slot and merge them at every join, so a
fact about several names on ONE path (`first` names R1, `second` names R2, both slots hold
`w`'s store) is lost; every mechanism Q1 needed puts a piece of that back.  G0 carries,
inside each `State`, a set of heap graphs instead: in one graph each local names one node or
null, each slot names one node or null, each node is freed or not.  A join keeps both sides'
graphs; a node no local reaches is dropped, so a record is told apart by the names that
reach it, not by its build site; past 256 graphs a state gives up.  The records still drive
the walk (which arms run, the loop fixpoint); the graphs refine each test by their own
reading, and where the records rule out an arm a graph is SURE runs, the graphs go through it
on a throwaway copy of the walk.  The records' own results do not move: off, nothing runs; on,
`own_sweep.py` still reads CLEAN 1777/1777 and `catches_records.py` 76 of 118.

Measured with `probes/shapes_compare.py` (a leak is not counted: the graphs do not look for
one):

| Group | Records and graphs agree | Graphs only | Records only |
|---|---|---|---|
| 24 stash shapes, cures on and hand-over off (48 runs) | 34 | CAUGHT 8 (every MISS of the records); 4 STATIC | 2 STATIC (`every_before_*`, the graphs read clean) |
| 118 `@catches` pairs, cure off | 74 | CAUGHT 1 (the witness-off pair Q1 lost); 2 STATIC; 1 gave up | CAUGHT 38; 5 STATIC |
| 1777 suite cells, no switch | 1763 CLEAN | 8 STATIC; 6 gave up | — |

What the numbers say:

- **On closures the graphs are what the records approximate.**  They catch the 8 misses, the
  witness-off double free (two cascades through `first` and `second` at the exit), and read
  the remaining `every_before_*` false finding clean, with no mechanism of their own for any
  of it.  At most 65 graphs in a stash shape.
- **The 4 stash STATIC are a policy question, not a modelling error.**  Traced (`one_before_1`
  with the hand-over off): the graph stashes on passes 0 and 1, which `if i == 1` forbids; the
  graphs do not read integer conditions.  A graph finding means "on a path the code's own
  guards allow".
- **The 38 records-only catches are lowerings the graphs do not model yet**: lifts, coalesce
  temps, buffer witnesses, retbufs, views of projections.  The graphs track locals, closure
  slots, `OpDatabase`, the frees and cascades, and a mint the records place at a bind.
- **The records rule out arms the graphs are sure run** (376 in the stash shapes): one traced
  is `OpFnRefDetachShared`, which nulls a fn-ref the records still read as naming its record.
  Each is a records arm-pruning the graphs contradict.
- Reading a value copy (`c = a` of a value struct) as an alias was the largest false-finding
  class (129 → 8): a bind takes a new node wherever the records mint a store AT it.

## G1 — progress

Built: the value register (each graph keeps the value of the expression evaluated last, so a
bind of an `if` or a call reads it), a user call's answer from its summary (one graph per
alternative), a projection naming its root's store, and the reduced product (a bind never
takes a node of a site the records rule out for that local).  The debugging output
(STORE_RECORDS.md § The graph set beside the records) is the instrument: each finding prints
a path to it.

The lifts: a node the graphs do not follow (a call through a fn-ref, a tuple, a loop) leaves
the value register unknown instead of the last inner value (a lift bound from `g(mint())`
had aliased the buffer `n_mint` filled); each argument's value is kept per graph for the
call; a join bind adopts or copies as `OpBindOrCopy` does; a reassignment's displaced free
(`Pre`, `Stash`); `OpInitRefSentinel`; and an analysed method answers through its summary as
a function does.  Every lift cure's `@catches` pair now reads CAUGHT by the graphs, and
clean with the cure on: `LOFT_NO_LIFT_LET_GO`, `_DELIVERED_MOVE`, `_CALL_VIEW`,
`_VIEW_GUARD` (two cells), `LOFT_NO_JOIN_ARG_LIFT`.

| `shapes_compare.py` | G0 | value register | lifts | return buffers | owner witness | coalesce | tuples | rebind | give-ups |
|---|---|---|---|---|---|---|---|---|---|
| `@catches` pairs the graphs catch | 15 | 32 | 39 | 39 | 48 | 49 | 50 | 51 | 51 |
| caught by the records only | 38 | 21 | 12 | 13 | 4 | 2 | 1 | 0 | 0 |
| caught by the graphs only | 1 | 2 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| graph false findings, 1777 clean cells | 8 | 20 | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| functions given up, clean cells | 6 | 3 | 7 | 3 | 4 | 4 | 4 | 4 | 0 |

From the coalesce column on, CAUGHT needs a finding whose kind answers the fault's
(`own_sweep.ANSWERS`); one of another kind only is `CAUGHT?` (2 pairs, for both checkers:
`use-after-end` beside a `re-free`), and a function that gave up no longer hides the others'
findings.  The 0 false findings are the suite's clean cells: the stash shapes keep 6 graph
STATIC runs of 48 — 4 on a path an integer condition forbids (the records read them clean),
2 where the records read STATIC too.

The return buffers: a lift temp's guarded free resets it whether or not it ran (the
records' `resets`), `OpPutRef` (a write-back witness), a return reads what it hands out, and
a parameter the graphs know nothing of is never one of this frame's nodes (every node is
made here) — the comparison against a callee's buffer no longer opens a SAME arm the run
cannot take.  Against the cap: a block's end forgets its locals, an unknown entry and a
missing one are one graph, and past the cap graphs that differ only in freed bits merge into
MAYBE freed.  The cures `LOFT_NO_JOIN_RETURN_BACKINGS` and
`LOFT_NO_PROMOTED_RETURN_IDENTITY_FREE` read CAUGHT by the graphs; `LOFT_NO_NCC_CHOICE_JOIN`
reads MISS where it had read CAUGHT only through the false finding its cell then had with
the cure on (a coalesce temp: the next step).

The owner witness: each reference parameter the source names is a node of the caller's
(two may be one store, neither is the frame's, either may be null), so freeing one is a
`wrong-end` — judged as the records judge it: not at a guarded free, and at a displaced free
only where the records say the local names that store alone; hidden buffer parameters stay
unknown.  A projection chain follows each link's argument value, and the nullable vector
reads are projections; a return hands out every capture of a closure record its value
reaches.  Eight of the ten `LOFT_NO_OWNER_WITNESS` cells read CAUGHT by the graphs, all ten
clean with the cure on.

The coalesce temps: a statement that answers no value (a bind, a void call, a release, an
inserted statement, a test of such) keeps the block's value, as the records' `seq` does — a
coalesce block's cleanup ran after its value and reset it; every reference parameter is a
node, hidden buffers too, with a free of one a `wrong-end` only where the records' points-to,
read before the free, agrees (a cascade judges the source's parameters, not hidden buffers).
`LOFT_NO_NCC_CHOICE_JOIN`, `LOFT_NO_NCC_ENTRY_GUARD` and the coalesce arm of `2550` read
CAUGHT by the graphs.

Tuple members: a local tuple's members are locals of their own (the records' `member_key`):
a tuple literal binds each from its element (at the records' own tuple bind in `assign`,
which reads the elements through the argument values), `TuplePut` binds one, and `c.0` is
read, freed and passed as a local is.  The mixed-local cell reads CAUGHT; one `@catches`
cell the records read STATIC with no runtime fault (`L-Null-Which/1367`, the owner witness
off) the graphs now read STATIC too.

The parameter rebind (`LOFT_REBIND_FLAG_EARLY`): a stashed free reaches a parameter's store
as the records judge it (`Run::stashed_free`) — a visible by-value parameter (the function's
parameter attribute, not its name: a promoted return buffer keeps a source name) the local
named alone before the bind, rebound to a value that cannot be that store.  The records'
points-to before the bind is passed per bind (a nested bind in the value had overwritten a
shared field).

The give-ups: four functions whose calls each answer a buffer or a fresh store (a summary's
join), so every statement doubled the graphs with aliasing facts nothing read again.  Past
the cap, after the freed-bit merge, the graphs now forget one local at a time — the one whose
loss merges the most graphs — until the set fits: an unknown local draws no finding, so the
function keeps every finding it can still make instead of losing all of them.  No function
gives up over the suite; no `@catches` pair was lost; the 1895-run comparison takes 69 s.

## H1 — one checker, two layers

The graphs run wherever the records do — the records themselves run only under
`LOFT_OWN_ORACLE=check-records`, `LOFT_LIFETIME_CHECK` and `LOFT_STORE_TABLE`, so an ordinary
compile pays nothing.  A `SHAPE` finding counts as a finding in `own_sweep.py` (so the catches
gate) and in the lifetime report, tagged `(heap graphs)`.

Measured: `records_lifetime_ratchet` reads every program clean (127 s against 109 s without
the graphs, 14.0 against 10.7 CPU minutes); all `ownership_oracle` tests pass; the sweep
reads CLEAN 1777/1777; `catches_records.py` is green — 77 CAUGHT, the witness-off pair Q1 lost
among them, 41 in the baseline.

Found on the way: a throwaway walk (`shapes_shadow`) made allocation sites the walk itself
did not have, so a node from such an arm named a site out of range (a panic in
`cascade_frees`, `tests/scripts/505` and the `1447b` cell); the walk now adopts the copy's
sites.  Since a checker panic kills the compile and would read CLEAN, `own_sweep.py` scores it
as a `checker-panic` fault (a MISS) and `shapes_compare.py` as CRASH; a scan of every suite
cell, `tests/scripts` and the selfhost cells finds none.

Built as H4 (below).  The bracket agreed with @PLN236 C10 changed on the way: `OpWalkBegin` /
`OpWalkEnd` register only the vector walks a move can reach, and `OpWalkEnd` does not run on a
`return` out of the loop.  The walk's scope is the lowering's own hold instead, marked where it
is made (`Function::is_walk_hold`, loft2's `90d36294d5`), whose scope ends on every exit.

## H2 — the graphs' veto

The evidence is per event, not per function: each free or read the graphs evaluate logs its
line, its local, and whether every graph knew that local's target there (a store or null,
never unknown or maybe freed).  A records `use-after-end`, `re-free`, `double-end` or
`wrong-end` about that local (the first name its text gives) at that line is dropped where the
function's graphs ran fully (no give-up, no local forgotten) and found nothing at the line;
it prints as `VETO` instead of `RED` (`LOFT_RECORDS_NO_VETO=1` vetoes none).

Measured: the `every_before_*` stash shapes read clean (the records' last false finding with
every cure on); every clean suite cell stays CLEAN; the catches gate stays green (119 pairs,
78 CAUGHT, with the new cell).  One veto drops a records finding in a run with a fault: the
every-pass cell with `LOFT_NO_KEPT_RECORD_HANDOVER`, a `double-end` at line 55 the graphs
followed with every target known and the runtime does not see (its fault is a use after
free, no re-free).  The fault is the read at line 57, which the graphs report, so the
checker still catches the pair.  Guard:
`L-CapKeep/2719-a-closure-stashed-on-every-pass-reads-the-local-a-pass-rebound.loft`, clean
only with the veto, its runtime half `@catches: LOFT_NO_KEPT_RECORD_HANDOVER`.

## H3 — the records' patches, measured

`probes/shapes_compare.py --extra LOFT_RECORDS_NO_<X>` scores the combined checker (the records'
findings the graphs did not veto, and the graphs' own) on the stash shapes, every `@catches`
pair and every clean suite cell; `records_lifetime_ratchet` (`tests/scripts`, the self-hosted
cells and the suite, ~3000 programs) on the lifetime report.  Baseline: stash 12 CAUGHT / 30
CLEAN / 6 STATIC, catches 53 CAUGHT, clean 1778 CLEAN, ratchet 0.  Each switch alone, then the
removable ones together:

| Switch | Combined checker | Ratchet | Outcome |
|---|---|---|---|
| `CLOSURE_PLACE`, `COPY_PAIRS`, `PAIR_SETTLE`, `VIEW_PAIRS` (with `VAR_TAIL_VIEW`), `VAR_SETTLE`, `UNREACHED_SLOTS`, `SLOT_NARROW`, `NULL_COPY_JOIN` | unchanged, alone and all eight together | 0 | removed (472 lines); every measure identical after |
| `PAIRS` | 1 clean cell STATIC: the graphs, given no pair, keep the lift temp `__ref_p2_1` after its store moved into `p` and free it twice | 6 (5 leaks) | kept |
| `CASCADE_ALTS`, `JOIN_ALT_MEET`, `SLOT_CORR_JOIN`, `SLOT_CORR_NARROW`, `SLOT_DEAD_ARM`, `SLOT_LIVE_NARROW`, `EXACT_NULL_TEST`, `TAGGED_NULL_TEST` | unchanged | 1–5, leaks only | kept: the graphs judge no leak (H3b) |

The line between the two groups is the class of finding a patch kept away: a false lifetime
finding the veto now drops, or a false leak nothing vetoes.  The four Q1 switches
(`CLOSURE_PLACE`, `COPY_PAIRS`, `VAR_SETTLE`, `UNREACHED_SLOTS`) were checked to reach the
run: switched off on the build that had them, `one_none_1` and `par_none_1` bring their records
finding back, as `VETO`.

## H3b — the graphs' leak evidence

Per site, over the whole walk (shadow arms included): `lost`, a live store of this frame no
name, argument or slot reaches any more (checked after every op, `shapes_map`); `exit_live`, a
live store the answer and the parameters do not reach at a return or the function's end
(`shapes_exit`, inside the records' `exit`), `exit_unsure` where an unknown target is among
them; `seen`, the graphs made a store of the site.  A records `leak` of site `s` is vetoed
where `s` is seen and in none of the three, and the graphs neither gave up nor forgot a local
(`vetoes_leak`; `LOFT_RECORDS_NO_LEAK_VETO`).  No graph leak FINDING is reported: the evidence
only vetoes.

Building it showed three gaps in the graphs, each a store they thought live that the runtime
frees, fixed where the runtime frees it:

| Gap | Fix |
|---|---|
| `OpCopyRecord(src, dst, tp)` with `tp & 0x8000` frees its source (a move of a fresh value, `state::io`) | the source node is freed after the slot copy |
| `OpFreeRef(OpGetDbRef(r, off))`, a rebuild's free of the old capture | a slot operand is freed as a tuple member is |
| a call that writes back through a `&` argument (`f(OpCreateStack(w))`) rebinds `w`, which the graphs do not follow | `w`'s store is `lost`: no veto (`call::may_write_back`) |

The third was found by the catches gate: without it the veto dropped the true leak of the
`LOFT_NO_PROTECT_AFTER_CALL` pair.  Then each leak narrowing H3 kept, switched off:

| Switch | Combined checker | Ratchet | Outcome |
|---|---|---|---|
| `CASCADE_ALTS`, `JOIN_ALT_MEET`, `SLOT_CORR_JOIN`, `SLOT_CORR_NARROW`, `SLOT_DEAD_ARM`, `SLOT_LIVE_NARROW` | unchanged, alone and all six together; catches_records 78 | 0 | removed (219 lines) |
| `TAGGED_NULL_TEST` | — | 2 leaks | kept: the graphs take the records' tag test (a graph never binds what the records rule out) and, without it, run the infeasible arm |
| `EXACT_NULL_TEST` | — | 1 leak | kept: the graphs forget a local in that function, so they vouch for nothing there |
| `PAIRS` | 1 clean cell STATIC (H3) | leaks vetoed | kept: the graphs read its lift resets back |

After the removals every measure is identical to before them: stash 12/30/6, catches 53
CAUGHT, clean 1778 CLEAN, catches_records 78, own_sweep 1778/1778, ownership_oracle 12/12
with the ratchet.  Guards — read clean only with the leak veto (`LOFT_RECORDS_NO_LEAK_VETO=1`
brings 5, 1, 1 and 2 records leaks back): the L-CapKeep cells
`2719-a-bound-closure-rebuilt-after-a-rebind-on-one-arm-gives-the-store-back.loft`,
`2719-a-closure-stashed-on-every-pass-leaves-one-owner-of-its-capture.loft`,
`2719-a-closure-stashed-on-two-passes-hands-its-capture-to-the-record-that-reads-it.loft` and
`each-run-of-a-build-in-a-loop-is-its-own-record-and-a-kept-closure-keeps-its-pass.loft`.

## H4 — a walk keeps the collection it started with

loft#2721 (`@FR-I-Replace`), joined from tuxedo-loft2 (the walk's hold marker) and
tuxedo-loft4 (the cure, `LOFT_NO_WALK_REPLACE_COPY`, which copies a source that may be replaced
at the walk's start).  With the cure off, by hand (each walk should give the items it started
with):

| Route | Run time | Before H4 | H4 |
|---|---|---|---|
| a vector replaced by a `&` callee | ` 1 7 7 7 7` | MISS | CAUGHT (graphs) |
| a sorted replaced by a callee / in the body / its holder replaced | ` 2 100` | MISS ×3 | CAUGHT (graphs) |
| a hash replaced by a callee | a freed-store read under poison | CAUGHT (records' snapshot rule, loft4) | both layers |
| a hash replaced in the body | the interpreter panics on the snapshot's second release | MISS | CAUGHT (graphs) |
| a hash's holder replaced | ` 2 0 6` | CAUGHT (records) | both layers |

With the cure on, none reports.  The graph keeps `holds` per walk (the collection's local and
node, and one "replaced since it began" bit — a bit, not a generation count, so a loop's
fixpoint stays finite); `Data::walk_replaced` carries the parser's map of the `&` arguments
each callee replaces (its fixpoint over calls included) to the checker, in memory only.

Found on the way, by the combined checker on the joined branches: a `??` whose subject is a
generator's `next`, read as a temporary, freed its fallback's store twice on the exhausted path
(both backends).  Fixed in `Scopes::lift_set` (the fallback's holder is the lift's join
witness); guard `heap/H-FreeTwice/a-generators-next-with-a-fallback-frees-the-fallback-once.loft`;
slot matrix ledger line `PLN237-H4-ncc`.

## H5 — findings in loft terms

Measured first: over every `@catches` pair with its cure off (136 pairs, 754 findings), the
names in the findings were mostly the lowering's — `__ref_p2_1` 78 times, `__ncc_1` 53,
`__lift_1` 32, `___clos_N`, `__ret_tail_N`, `_ncr_N`, `??.15` (a stash's key read as a tuple
member) — beside op names (`OpFreeRef(__lift_1)`, `OpFreeRefIfDistinct`, "`OpGetField` on")
and store numbers.  One rule covers every temp: say it by what it stands for in the source,
from the function's own IR, the bind nearest before the finding's line winning
(`Terms::of`); the ops and labels by a short vocabulary (`Terms::say`, `site_label`).  After:
the same 754 findings carry no temp, op or store number; left are loft's own hook names
(`OpCopy`, `OpDrop`, which a user writes) and two internal type names (`__cell_integer`,
`__nullable<S>`).  The injected-defect tests now expect the source names (`buf`, `adopted`,
`bview`).  Guard: `findings_name_the_programs_terms`, falsified by `terms::raw` answering
true.

## Phase ordering

1. H1: the gate it turns green unblocks the held commits.
2. H2 before H3: a patch is retired only once the graphs can veto what it guarded.
3. H4 and H5 as defects and readers ask; the walk waits on @PLN236 C10.
4. Q2 is not built — the graphs read `every_before_*` clean; Q4 was answered by G1 (the
   witness-off pair reads CAUGHT by the graphs).

Not in this plan: porting the records' rules into the graphs.  The comparison showed the
graphs went wrong exactly where they guessed at the lowering instead of reading the records'
own decision; each layer keeps what it judges best.

## Open design questions

1. **The closure's place.**  `Place::Var` of a fn-ref names the fn-ref, whose closure is a
   record store; `OpFnRefClosure(x)` compared by identity reads that store.  A place of its
   own (`Place::Closure(x)`), or the fn-ref's `Place::Var` read through its record — decided
   by which keeps the copy `__kept_N = ___clos_1` correlated with `first`.
2. **Slot-to-slot combinations.**  A combination today carries the record a SLOT place is
   read from (`Combo.0`); two slot places need both records.  Widening `Combo`, or a second
   relation for slot pairs — decided by how much of `pairs.rs` reads `Combo.0`.

## Cross-arc dependencies

- The hand-over and the witness (`scopes::closure_keep_handover`, `owner_witness_locals`,
  loft#2719) produce the IR these shapes read; this plan changes the checker only.
- [@PLN228](../228-scope-check-in-the-store-records.md) built the records' scope check
  beside them; no change to it is expected.

## Documentation

- `STORE_RECORDS.md` § The pair relation: the two new place kinds and their switches, and
  § Open: the first item removed, the second re-scored by Q4.  Q1's part is written: the
  closure place, the copy pairs, the settle of two locals, the unreached-slot join, the
  second-owner check; § Open keeps the every-pass shape.
- `../loft-suite/rules/closures/L-CapKeep/`: a cell for each of the three shapes, read clean
  by the records — the one-pass shapes:
  `2719-a-closure-stashed-on-one-pass-keeps-its-capture-past-the-later-builds.loft` (Q1).
- `tests/catches_records.baseline`: re-measured, shorter only.
- `formal/closures.md` (`L-CapKeep`): unchanged — the rule already says one owner, decided
  by store identity; its `OPEN:` line re-read.

## See also

- [STORE_RECORDS.md](../../STORE_RECORDS.md) — the records and the checker this plan changes.
- [formal/closures.md](../../formal/closures.md) — `@FR-L-CapKeep`.
- `probes/stash_matrix.py` — the instrument; run from the repo root.
- `probes/shapes_compare.py` — G0's comparison of the records and the graph set.
- loft#2719 — the kept-closure defect whose hand-over the records follow.
