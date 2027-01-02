<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# STORE_GRAPHS.md — the heap graphs beside the store records

Wherever the records run, each state also carries a set of heap graphs beside them
(`src/store_records/shapes.rs`; `LOFT_RECORDS_NO_SHAPES=1` turns them off): in one graph a local names one node or null, a closure
slot names one node or null, and a node is freed or not, so facts about several names hold on
one path together.  A join keeps both sides' graphs, a node no local reaches is dropped, and
past 256 graphs a state gives up.  The records drive the walk; the graphs refine each test,
and go through an arm the records rule out only where they are sure it runs, on a throwaway
copy of the walk.  Past the cap, graphs that differ only in which nodes are freed merge into
one whose differing nodes are MAYBE freed — a finding needs a node certainly freed, so the
merge drops findings and never adds one (`LOFT_RECORDS_SHAPES_NO_WIDEN=1` gives up
instead); still past it, the graphs forget, one at a time, the local whose loss merges the
most of them — an unknown local draws no finding, so this too only drops findings
(`LOFT_RECORDS_SHAPES_NO_FORGET=1` gives up instead).  What they follow:

- a bind takes the value's node: a local, a slot read, null, a fn-ref's closure, a new node
  where the records mint a store AT the bind (a copy the lowering makes, a call's answer),
  or the value register — the value of the expression evaluated last, kept per graph, so an
  `if` or a call answers through it;
- a call to an analysed function or method answers through its summary (`Summary`): fresh,
  an argument's store, a slot, a filled buffer, or one graph per alternative of a join; each
  argument's value is kept per graph while the call is evaluated, so an argument that is an
  expression (a coalesce block) is followed too.  A node the answer mints is the store of the
  graph that answers it: in the graph of another alternative (a `-> T?` callee's null, an
  argument's store) it ends, since nothing was made on that path
  (`LOFT_RECORDS_SHAPES_NO_ALT_MINT_END=1` keeps it in every graph);
- a join bind (`OpBindOrCopy`, `Run::join_bound`) adopts the value's store where it is not
  the witness's, and copies it where it is;
- a reassignment frees the store it displaces as its lowering does: before the value unless
  a witness names that store (`DisplacedFree::Pre`), or after it unless the value names it
  (`DisplacedFree::Stash`); a graph that cannot say keeps it.  A stashed free reaches a
  parameter's store only as the records judge it (`@FR-F-ParamHeap`, `Run::stashed_free`):
  a visible by-value parameter the local named alone before the bind, rebound to a value that
  cannot be that store
  (`LOFT_RECORDS_SHAPES_NO_DISPLACED=1` frees nothing);
- a null written to a keyed local empties the store it holds (`ReArm::KeyedNull`): the local
  goes on naming it, so a later free of the local ends it
  (`LOFT_RECORDS_SHAPES_NO_KEYED_CLEAR=1` binds the local to null);
- a whole write through a `&` link to a local (`l = &e; l = Empty`) gives the target what the
  link was bound to and frees the store the target named where the graph knows it is not the
  value's, as the records' `link_write` releases it (`@FR-B-Ref-Write`,
  `Run::shapes_link_write`; `LOFT_RECORDS_SHAPES_NO_LINK_WRITE=1` leaves the target as it was);
- `OpInitRefSentinel(x)` nulls `x` (a lift let go once its store went on), and
  `OpPutRef(x, v)` binds `x` to `v` (a write-back witness);
- a lift temp or a reassigned owner is reset to null after its guarded free whether or not
  the free ran (`Run::resets`), as after an `OpFreeRef`;
- a return reads the value it hands out, and every capture of a closure record that value
  reaches (the caller reads them through it); a store this frame minted into a hidden return
  buffer, still live there and neither the value nor reached from it, is a `leak`: the caller
  gets the buffer's store back only through the answer (`@FR-O-Buffer`, loft#2727).  The <!-- doc-lint: ok -->
  joined records read every store a buffer holds as handed back (`exit`), so this one is
  judged per graph only (`LOFT_RECORDS_NO_BUFFER_LEFT=1` judges none);
- a store still live at an exit that only a displaced closure record holds (`___oldrec_N`) is a `leak`: another
  write of the field took that record's place, so the struct's cascade does not reach it, and the
  joined records read it as ended there (`@FR-L-CapOwn`, `shape_displaced_left`;
  `LOFT_RECORDS_NO_DISPLACED_LEFT=1` judges none).  Guard: `H-Drop/3803-…`;
- an exit reads the store each `&` parameter names: the name is the caller's binding, so a
  store this frame freed there is read by the caller after its end (`@FR-B-Ref-Write`).  A
  plain `u = w` re-pointing a `&` parameter at a local, which the frame then frees, is the
  fault it sees; the records report it as a `wrong-end` the graphs would otherwise veto
  (`LOFT_RECORDS_NO_REF_PARAM_EXIT=1` judges none);
- a statement that answers no value — a bind, a void call, a release, an inserted statement,
  a test whose arms are such statements — leaves the block's value as it was (the cleanup a
  coalesce block runs after its value, as the records' `seq` keeps it);
- a block's end forgets the locals scoped to it, so two graphs that differ only in a dead
  temp are one (`LOFT_RECORDS_SHAPES_NO_SCOPE_END=1` keeps them).  An inlined call's body carries
  the scope of the block it stands in, and ends none;
- a local tuple's members are locals of their own (the records' `member_key`): a tuple
  literal binds each from its element, `TuplePut` binds one, and `c.0` is read, freed and
  passed as a local is;
- a projection names its root's store, through a chain of projections (each reads its
  argument's value) and the nullable vector reads (`OpGetVectorNullable`,
  `OpVectorRefNullable`);
- each reference parameter — a struct, a vector, a struct-enum, a nullable one — is a node of
  the caller's: two of them may be one store, neither
  is one of the frame's, either may be null (a null test splits).  Freeing one is a
  `wrong-end` (`LOFT_RECORDS_SHAPES_NO_PARAM_ENDS=1` reports none), judged as the records judge
  it: at an `OpFreeRef(x)` only where the records' points-to of `x`, read before the free, has
  that parameter too; never at a guarded free (the guard asked its witness) or a cascade (the
  caller judges a slot's store); at a displaced free only where the records say the local
  names that store alone;
- a parameter's unwritten `reference<T>` slot, read at a bind (`x = g.b`, `OpGetDbRef`), names a
  node of the caller's made on that read (`param_slot`), not null: a guarded free of it IS judged,
  since the guard asks the parameter's store and the slot's record is in another one
  (`@FR-O-Move` V-g; `LOFT_RECORDS_NO_PARAM_SLOT=1` reads the slot as null);
- a closure record built in a struct's fn field (`OpChildRec(OpGetField(h, pos, tp))`) is a node
  the struct's node names in a slot of its own (`src/store_records/hosted.rs`): what it captured is
  reached from `h`, leaves with `h` and ends with the cascade of `h`, a read of the field's place
  names that node, and `OpEqRef` tells two such records apart.  A field no build here wrote stays
  unknown (`@FR-L-CapOwn`; `LOFT_RECORDS_NO_HOSTED_RECORD=1` keeps none).  A return that answers
  `h` hands that record out, so a capture its cascade frees must not be freed by then
  (`LOFT_RECORDS_NO_HOSTED_ANSWER=1` does not look), and `OpClearKeyed` of the field empties it;
- a local handed to a record's slot (`OpSetDbRef(r, off, x)`) or to another name
  (`OpRefAlias(x)`) is a read of `x`, as the records count it (a parameter's store is not
  judged there);
- a struct handed to a call may have a fn field written there, so what its closure records hold is
  maybe freed after the call (`shapes_hosted_handed`; its own `OpDropAll` is followed exactly);
- a bind never takes a node of a site the records say the local cannot name: there it is
  unknown (`LOFT_RECORDS_SHAPES_NO_REDUCE=1` skips the check); an identity test with one side
  unknown teaches that local the other's store under the same check, since a buffer forgotten past
  the cap is unknown and names no other buffer's store
  (`LOFT_RECORDS_SHAPES_NO_LEARN_ALLOWED=1` teaches it either way);
- a node the graphs do not follow (a call through a fn-ref, a tuple, a loop) leaves the value
  register unknown;
- frees, the code generator's reset after one, cascades (`OpDropFnRef`, `_OpDropAll`),
  `OpDatabase` (in place where the local names a store), `OpCopyRecord`,
  `OpFnRefDetachShared`, and reads (`OpGet*`, `OpSet*`, a user call's arguments, a call
  through a fn-ref).

Their findings print as `SHAPE <fn>: store-<kind>` beside the `RED` lines, with
`STORE-SHAPES:` counting them, the functions given up on, the most graphs one state held and
the arms the records rule out where a graph runs.  The checker is both layers: a `SHAPE`
finding counts as a `RED` one does — in `scripts/own_sweep.py` (so the catches gate), and in
the lifetime report (`LOFT_LIFETIME_CHECK`, the `leak-scan` job), tagged `(heap graphs)`.
One leak is the graphs' own: a store let go live (no name, argument or slot reaches it) that
no record's slot held before the statement, of a site whose older generation a closure
record captured (`ShapeRun::shapes_map`; `LOFT_RECORDS_NO_CAPTURED_LOST=1` reports none).
The records read a captured site's store as the record's on every path, so a later loop
pass's copy let go where no record took it is no records leak.  Guard:
`rules/closures/L-CapOwn/2835-a-closure-over-a-view-the-loop-binds-again-borrows-it.loft`
under `LOFT_NO_PASS_CAPTURE_RECORD=1`.
The graphs also VETO a records finding (`VETO <fn>:` in place of its `RED` line, counted in
`STORE-SHAPES:`): a `use-after-end`, `re-free`, `double-end` or `wrong-end` about a local (the
first name in its text) at a line where the graphs followed the whole function (none gave
up, none forgot a local), saw a free or read of that local with every graph knowing its
target (a store or null, never unknown or maybe freed), and found nothing at that line
(`ShapeRun::vetoes`; `LOFT_RECORDS_NO_VETO=1` vetoes none).  A call that may write back
through a `&` argument naming the local is no such evidence: the callee's release of the old
store (a `&R?` written null) happens where the graphs do not look, so a finding about that
local at that line is kept (`LOFT_RECORDS_NO_WRITE_BACK_EVENT=1` vetoes it).  The store is
maybe freed from there on, so a later free of it is kept too
(`LOFT_RECORDS_NO_WRITE_BACK_MAYBE=1` vetoes it).  Guard:
`rules/closures/L-CapKeep/2719-a-closure-stashed-on-every-pass-reads-the-local-a-pass-rebound.loft`
reads clean only with the veto.  A finding about a STORED REFERENCE is never vetoed — one
leaving the frame and one read through its holder after its record ended (`Run::points_found`):
the graphs follow no stored reference, so the holder's read at that line is one they judge
clean whatever the reference names (`LOFT_RECORDS_VETO_POINT_READS=1` vetoes the reads; guard
`rules/heap/H-RefHome/a-reference-kept-past-the-loop-pass-that-ended-its-record-is-refused.loft`
under `LOFT_NO_REF_HOME=1`).  The graphs also veto a records LEAK of a store of site `s` (`ShapeRun::vetoes_leak`;
`LOFT_RECORDS_NO_LEAK_VETO=1` vetoes none): where they made stores of `s`, never let one go
while live (no name, argument or slot reaches it, `ShapeRun::lost`), and at every exit reach
each live one from the answer or a parameter (`exit_live`; `exit_unsure` where an unknown
target could be it).  An exit leaves the calls it stands in, so the operands they hold are no
way to reach a store there (`shapes_operands_left`; `LOFT_RECORDS_NO_OPERANDS_LEFT=1` keeps them,
and then vetoes the leak of a copy an operand holds).  A store whose local a call may write back over (`f(OpCreateStack(w))`
with a callee that writes its `&` parameter) is one they cannot vouch for: lost.  Under
`LOFT_STORE_EXPLAIN` each kept leak says which of these kept it, and a store let go live
prints its path.  The records keep path precision only where the graphs read it back: the
pair relation (whose lift resets they take) and the null tests (a graph never binds what the
records rule out).  So each layer judges what it reads best: the records the lowering's own
decisions, the leaks the pair relation settles and the scope check; the graphs the facts of
several names on one path.  `doc/claude/plans/237-record-keyed-holders/probes/shapes_compare.py`
gives the combined checker's verdict per suite pair (`--extra LOFT_RECORDS_NO_<X>` measures a
narrowing switched off); [@PLN237's record](plans/237-record-keyed-holders/record.md) has each
narrowing's measurement.

**Debugging output.**  `LOFT_STORE_EXPLAIN=<fn>` (or `LOFT_STORE_TRACE=<fn>`) prints under
each graph finding one path the code's guards allow to it, and the heap there:

```text
SHAPE n_two: store-double-end the cascade of `first` frees a store already freed (line 47)
    a path the code's guards allow:
         39 `w` = mk@39#2
         43 `___clos_1` = a new record@43#3
            `___clos_1`@0 = mk@39#2
         44 `i == s` fails (not read)
            `second` = record@43#3
        ── back to line 43: the next pass
         43 `___clos_1` = a new record@43#4
         44 `i == s` holds (not read)
            `first` = record@43#4
         47 the cascade of `second` frees mk@39#2
            the cascade of `first` frees mk@39#2 (freed) AGAIN
    the heap there: w = mk@39#2 (freed);  first = record@43#4;  record@43#4 {@0 (w) = …}
```

A node reads `<origin>@<line>#<serial>`: `mk@39#2` the store `n_mk` answered at line 39,
`record@43#3` a closure record built at line 43, `copy`/`new` a copy or literal; a slot shows
the local written into it.  `(not read)`: a test the graphs cannot evaluate (an integer
condition), so the path may be one the data forbids.  The path shows the source's steps; with
`LOFT_STORE_EXPLAIN_ALL=1` also the lowering's own temps and guards.  Under
`LOFT_STORE_TRACE` each state prints its graphs in the same form; past six graphs it prints
the locals they differ on instead (`graphs[136], differing in: g ∈ {mk@102#4, mk@102#4
(freed)}; …`), which names what multiplies them.  A function whose graphs give up prints
`SHAPE <fn>: gave up at line <n>` (with `in an arm the records rule out` where it was in a
throwaway walk).

**A finding in the program's terms** (@PLN237 H5, `store_records::terms`).  Both layers judge
the lowered function, so their findings would name its temps and ops; each is said instead by
what it stands for in the source, at the line of the finding.  A temp is described by, in this
order: its own name (an owner witness `__own_x` is `x`); the source local whose type depends
on it (a vector's buffer is its local); the literal its block builds ("the `P {…}` literal at
line 5"); the fn-ref its closure is bound to ("`g`'s closure"); its first value-carrying bind
("`get(…)`'s answer", "the next item of `it`", "a part of `ts`", "… or its fallback" for a
`??`); the store made in it ("the `Ty` built at line 32", "a closure built at line 47"); or
where it first appears ("a value made at line 12").  The ops read as words ("freeing `x`",
"the guarded free of", "the rebind of", "a read of"), and a store's label says what made it
and where ("[the store `mk(…)` answers at line 37]").  Over every `@catches` pair with its cure
off (754 findings) no compiler temp, op name or store number is left.
`LOFT_STORE_EXPLAIN_ALL=1` keeps the lowering's text.  Guard:
`findings_name_the_programs_terms` in `tests/ownership_oracle.rs`.

**A walk keeps the collection it started with** (`@FR-I-Replace`, @PLN237 H4).  A graph keeps
the walks running in it (`Graph::holds`), keyed by the local a walk reads its collection
through: its hold (`Function::is_walk_hold` — `_vector_N`, a keyed snapshot) or its iteration
state (`p#iter_state = OpIterate(src, …)`).  The collection is the local the source is rooted
at, or the one a hold's type depends on; a local the graphs do not follow (a vector field read
out of its record) is followed to its record's node.  The collection is REPLACED where a callee
replaces the `&` argument it was passed (`Data::walk_replaced`, the parser's own map, or a
write-back), `OpReplaceKeyed` writes into it, or its holder is made again (`OpDatabase` on a
node a local names); a walk stepping the collection by name (an iteration state) also reads a
new store where the local is rebound.  A read through a replaced walk's local is a
`use-after-end` the graphs report in loft terms ("the walk over `h` reads it after `hreset`
replaced `h` at line 13").  Guard: `iteration/I-Replace/a-walk-keeps-the-collection-it-started-with.loft`
(`@catches: LOFT_NO_WALK_REPLACE_COPY`; every failing test function has findings, the vector
and ordered walks from the graphs alone).

**The stores' facts.**  `LOFT_STORE_FACTS=<fn>` (with the checker on; empty names every
function) prints, per function, what each store does over every path the graphs follow, in
the source's terms (`store_records::store_facts` hands the same text to a tool that keeps it
beside a function's other state):

```text
STATE n_every: store=mk@4 owners=w in=record@7 ends=10:end(w),10:with(record@7)
STATE n_every: store=record@7 owners=f,first holds=mk@4 ends=8:rebind(first),10:end(first)
```

A store is `<origin>@<line>` (each pass of a loop makes one, under the one name) or
`param:<name>`.  Who holds it is told in the rules' terms (`Hold`): `owners=` the source
locals that own it — a plain bind copies (`@FR-B-Copy`), a record built into a local and a
fn-ref's record (`@FR-L-CapKeep`: every name of a record holds it) are owned; `views=` those
that only view it — a struct-typed projection (`@FR-B-View`), a walk's element (`@FR-I-Item`)
or a `&` link (`@FR-B-Ref-Intro`) bound to a store a source name holds; `elided=` those the rules say own a copy that the lowering
shares with this store instead (sound only while nothing writes through either name or
disturbs the store); `unsure=` those the own-or-borrow oracle (`@FR-O-Oracle`) cannot place.
Whether a bind shares its source's store is read per path from the graph against the
oracle's base, so a `Join` is a view on one path and an owner on another.  `walks=<line>` the walks
that hold the store while they run (`@FR-I-Replace`: a walk goes on over the collection it
started with): a `for` or a comprehension binds its source to a hold local scoped to the walk
— a vector's source temp, a held ordered source, a keyed walk's scratch
(`Function::is_walk_hold`, set where the local is made) — whose type's deps are the
collection, and a walk over an ordered collection a local names takes that local in its
`OpIterate`.  The hold ends with the walk's scope, whichever way the loop is left.  `in=` the records whose slots hold
it, `holds=` what its own slots hold, `ends=<line>:<cause>` each place a path ends it:
`end(x)` where `x`'s life ends, `rebind(x)` where `x` was rebound away from it, `with(r)` by
record `r`'s cascade, `temp` for a value no source local ever named (one made for its
statement), `released` where a source local named it but none tells why it ends; `returned`
the function hands it out.  The lowering's temps never appear: a store a temp ends is named
by the source local that names it there, or by the rebind or scope end that left it
(`Meta::left`).  A function the graphs gave up on reads `stores=gave-up line=<n>`, one the
records lost `stores=unknown`.  Guard: `store_facts_tell_each_store_in_the_sources_terms`
in `tests/ownership_oracle.rs`.

An image written right after the scope pass (`LOFT_EMIT_SCOPED`) carries the same text per
function (`Definition::store_facts`), so the image's per-function state prints it beside the
variables (`report::state_report`, `LOFT_REPORT_STATE=1`, the `defs` tool) as
`[state] fn=n_every store=mk@4 owners=w …`.  No other image carries it.  Guard:
`tests/store_facts.rs`.
