<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend optimisation switches

Which switch turns off an optimisation that the interpreter AND `--native` both take, and
what checks it.  Two families: LOWERING rewrites, made at parse time or in the scope pass, so
both backends run the rewritten IR — here; and RUNTIME policies inside the store, keyed
collections and the free tree — [BOTH_BACKEND_RUNTIME_SWITCHES.md](BOTH_BACKEND_RUNTIME_SWITCHES.md).  A wrong answer on `--native` only belongs to
[NATIVE_SWITCHES.md](NATIVE_SWITCHES.md) instead.

Each entry names its switch (the first bisect step), the falsifiers that apply
(`LOFT_STRICT_STORES=1`, `LOFT_POISON=1`, `LOFT_POISON_CLAIM=1`, `LOFT_KEYED_VERIFY=1`, the
native leak check, `LOFT_POISON_HOST=windows` —
[WINDOWS.md § Falsifier](WINDOWS.md#falsifier-the-emulated-windows-host)) and its `LOFT_TRACE_*`
switch where one exists.  Because both backends
share the rewrite, agreement between them proves nothing here: hand-computed cell values and
the switch A/B are the evidence.  The store's design is [DATABASE.md](DATABASE.md); the rules
are in [formal/rewrites.md](formal/rewrites.md), [formal/heap.md](formal/heap.md) and
[formal/ownership.md](formal/ownership.md).  Past measurements:
[BOTH_BACKEND_SWITCHES-history.md](BOTH_BACKEND_SWITCHES-history.md).

## Lowering: format appends, record placement and buffers

**`LOFT_NO_FORMAT_APPEND=1`** (`@FR-R-FormatAppend`, default-ON, parse time, BOTH backends)
makes `out += "…{e}…"` build its work text again — with it off, every literal and hole of
the format is appended to `out` directly, in order, where no hole reads `out` and `out` is
a text variable (a field keeps the work text) — and is the first bisect step for a wrong,
missing or doubled part of a text built by appending format strings.
`LOFT_TRACE_FORMAT_APPEND=1` names each append written through and each kept, with the reason.

**`LOFT_NO_LITERAL_EXIT_BUFFER=1`** (@PLN164 B2, `@FR-R-Place`'s callee clause, parse
time, BOTH backends) makes a mid-body `return S { … }` build its record in a store of its
own again — with it off, every literal exit of a record function writes the `__retbuf`
the caller handed (a record enum's variants too, a unit variant included), through the same null-guarded mint the TAIL literal has used since
@PLN157 § V, so a callee with several literal exits answers ONE store; that includes a
buffer a CHAIN renamed (`return no_mk()` beside `return Mk { … }`, `parse_circle`'s
shape), and a literal tail beside chain exits — and is the first bisect step for a wrong
record out of a callee with more than one exit.
**`LOFT_NO_PLACE_RESULT=1`** (@PLN164 B2 units 2–3, `@FR-R-Place` + `@FR-R-MoveLast`, decided
after the scope pass, BOTH backends) keeps a call result minting its own store and deep-copying
into its destination again — with it off, a plain local bound from a callee whose every exit
writes the handed buffer, and whose ONE owning destination on every path is a record-literal
field of an element appended to a PARAMETER's collection (`sc.ops += [Op { paint: pp, … }]`),
gets that buffer CLAIMED IN the parameter's store (`OpPlaceRecord`), the field takes it by
RELOCATION (`OpMoveRecord`: the bytes move, the heap handles keep their claims, the source's
block is released on the spot), and the exit releases the record alone on the one path that
still holds it (`OpFreeRecordIn`) and nothing after a move — the path state is a compile-time
fact the pass writes into the IR, never a runtime stand-in (no zeroed source, no `v = null`,
which the interpreter lowers as a store-level free of what the local held).  It is the first
bisect step for a wrong field, a leak or a double free out of a record built by a call and
stored in an appended element; `LOFT_TRACE_PLACE=1` names each admission and each decline
(a read after the store, a hand-off to a call, a rebind, a second destination or host, a
destination in a local record, a loop, a rejoin of a stored and a held path all keep the copy).
The same switch covers `(R-Place)`'s LOOP clause: a bind inside a loop whose
result's ONE heap-owning field is stored into an element appended to a parameter or to a
local vector bound before the loop (`sub = read(…); items += [sub.value]; p = sub.next`)
gets its per-turn buffer claimed in the host's store (`OpPlaceRecord` in the lazy mint's
`then`, the turn's `OpClear` kept), the field moves by `OpMoveField` — the bytes relocate,
the source is ZEROED so the next turn's clear and the callee's refill find an empty record
— and each exit releases the placed record as a block (`OpFreeRecordIn`).
**`LOFT_NO_TAKE_LOCAL=1`** (`(R-MoveLast)`'s local clause, the scope pass, BOTH backends) keeps
`x = y` for a vector local `y` built afresh each pass (the double buffer `tmp = []; …; result =
tmp`) a deep copy — with it off, `y` is given up to `x`, the stores exchanged.  It is the first
bisect step for a wrong or emptied vector after such a rebind; `LOFT_TRACE_PLACE=1` names each
decision (`[take-local]`).
**`LOFT_NO_REBIND_DETACH=1`** (`@FR-O-Detach`, parse time, BOTH backends) re-initialises a
record literal's construction temporary in place again when the literal rebinds a local that
views (`x = v[i]` before it, `x = S { …, f: x }` in a loop the local was bound outside of) —
with it off, the temporary lets go
of its record (`OpRefAlias` + `OpInitRefSentinel`), builds in a fresh one and releases the old one
after the last initialiser (`OpFreeRefIfDistinct`), so every read of `x` in the literal sees the
value `x` holds.  The bisect step for a field that reads null, zero or empty after such a rebind
ran twice; it is a correctness switch, the falsifier of
`rules/ownership/O-Detach/2667-a-literal-rebinding-a-view-in-a-loop-reads-what-it-holds.loft` and
of the store records' re-mint clause (STORE_RECORDS.md).
**`LOFT_NO_KEYED_FIELD_RETURN_COPY=1`** (`@FR-F-Ret`, parse time, BOTH backends) returns a keyed
collection that is a field of a local record as the place it is — with it off
(`Parser::keyed_local_field_copy_out`), the field is copied into a local that owns its store
before the record is released.  The bisect step for a keyed result that reads wrong or a store
freed twice after such a return; the store records report the switched build
(`store-use-after-end`).
**`LOFT_NO_ENDED_CAPTURE_SCOPE=1`** (`@FR-B-Scope`, parse time, BOTH backends) offers a lambda
the locals whose block ended before it, so a closure written after a loop shares the loop body's
local — with it off (`Parser::enter_capture_scope`), such a name does not exist in the lambda:
an assignment there binds a local of the lambda's own and a read is refused.  The bisect step
for a closure after a block that reads or writes that block's local.
**`LOFT_AMP_FIELD_ONLY=1`** (`@FR-B-Ref-Write`, parse time, BOTH backends) copies a record written
whole through a `&` parameter or link only where the value is a field read or a bare variable —
with it off (`Parser::amp_rhs_is_place`), an element read is copied too, bare or
`!`-unwrapped.  The bisect step for a caller's local that aliases another
argument's record after a call.
**`LOFT_STRUCT_ELEMENT_SELF_READ_VIEW=1`** (`@FR-B-Copy`, parse time, BOTH backends) stages the
read of an element of the literal's own root (`e[0] = Node { v: 8, next: e[0] }`) as a VIEW when
an out-of-line field of the literal reads it — with it off (`Parser::parse_object`'s staging,
`staged_heap_copy`), the element is copied before the literal's first write.  The bisect step
for an element that embeds its own old value and reads the new one.
**`LOFT_NO_TEXT_TAIL_THROUGH_IF=1`** (`@FR-H-Free`, the scope pass, BOTH backends) homes a text
value block's tail local at the function scope only where the block's last operator is that
local — with it off (`scopes::scan`'s `tail_vars_through_arms`), every local an `if` arm of the
tail hands out is homed too, so its free runs at the function's end rather than right after
the block's value.  The bisect step for an interpreter text that reads back as garbage.
**`LOFT_TAIL_READS_WHOLE_STATEMENT=1`** (`@FR-F-Ret`, parse time, BOTH backends) declines a
record tail's copy into the return buffer whenever the function's whole last STATEMENT reads
the buffer local — with it off (`Parser::delivered_leaf_reads`), only a delivered leaf that
reads it declines, so a tail after an early `return` of that local is copied into the buffer.
The bisect step for a nullable-record function that answers an empty record from its tail.
**`LOFT_LOOP_LOCAL_CAPTURE_UNCONFINES=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) reads a
scalar capture, or a local the loop body binds, as a capture the loop REBINDS, so a closure
built as an argument in that loop is not confined to the pass — with it off
(`closure_keep::capture_set_in`), only a store-holding capture set both in the loop and outside
it unconfines the record, and a confined record borrows the function-scope stores it captures.
The bisect step for a closure built in a loop that frees an outer collection it captured.
**`LOFT_NO_REBOUND_CAPTURES=1`** (`@FR-L-CapKeep`, after the scope pass, BOTH backends) leaves
a closure built in a loop over a local the loop re-assigns with the releases the scope pass
placed alone — with it off (`scopes/rebound_captures.rs`), the re-mint of a backing a record
holds mints fresh, a rebuild frees the capture no other name holds, and the frame's end leaves a
returned record its capture, each by store identity.  Not an optimisation: it is the bisect step
for a stale or freed capture in that shape, and the A/B its emission diff is taken with.
**`LOFT_NO_OWNER_HANDOVER=1`** (`@FR-L-CapOne`, after the scope pass, BOTH backends) leaves a
closure record that owns a capture through its owner slot (`<capture>__own`) releasing it at its
cascade — with it off (`scopes/owner_handover.rs`), a record released while another live record
captures the same store hands the ownership over.  The bisect step for a closure that reads a
store an earlier sibling closure released.
**`LOFT_NO_EXIT_RECORD=1`** (`(R-ExitVector)`'s record clause, the scope pass right after it,
BOTH backends) keeps a local RECORD returned inside the exit literal (`lb = ListBox { … };
Panel { list: lb, … }`) in a store of its own, deep-copied into the return buffer's field —
with it off, the local is a view of that field, built there.  It is the first bisect step for
a wrong field or a stale default out of a callee that assembled its result from locals, and
`LOFT_TRACE_PLACE=1` names each admission and decline (`[exit-record]`).
**`LOFT_NO_EXIT_VECTOR=1`** (`(R-ExitVector)`, decided in the scope pass after the placements,
BOTH backends) keeps a local vector that is returned inside the exit literal (`items:
vector<T> = []; …; return Out { items: items, … }`) minting a wrapper store of its own and
the literal deep-copying it into the return buffer — with it off, the wrapper is claimed in
the return buffer's store (`OpPlaceRecord(__retbuf, …)` behind the exit's own ensure), the
literal takes the vector by a handle move (`OpMoveVector`: the slot's record number moves,
the source slot is zeroed) and every exit releases the wrapper's block (`OpFreeRecordIn`).
It is the first bisect step for a wrong or EMPTY vector field out of a callee that built it
in a local, and for a leak into a caller's store; `LOFT_TRACE_PLACE=1` names each admission
(`[exit-vector]`) and each decline (a rebind, an alias, a bare return, a copy elsewhere, a
mention after the move, a free outside an exit, a wrapper typed a level too deep — the
tuple-destructured local `tests/branch_join.rs::a_vector_local_is_backed_by_its_own_element_type`
guards).  A vector placed this way is not a fresh store root, so the native header and base hoists (`(R-LoopBuffer)`, `(R-CompleteWrite)`,
`(R-Base)`) decline the loops that fill it.
**`LOFT_NO_ZERO_COUNT=1`** (`@FR-R-ZeroCount`, on the closed program, BOTH backends) keeps
`len(t) > 0` and every other comparison of a text's character count with the zero boundary
counting characters — with it off, each reads the byte count (`size(t)`), which answers the
same: a text has no characters exactly when it has no bytes.  The first bisect step for a
wrong emptiness answer; `len(t) == 1` and `len(t) > 1` are never folded.
**`LOFT_NO_LITERAL_HOST=1`** (`(R-MoveLast)`'s host clause, `@FR-R-MoveLast`, decided in the
scope pass after the forwarded results, BOTH backends) keeps a record literal bound to a local
(`cur = Cur { src: toks, pos: 0 }`) minting a store of its own and deep-copying the vector
local its field takes, though that local is dead after it.  With it off, the literal is claimed
in the vector's store (`OpPlaceRecord(toks, …)` where `OpDatabase` stood), the field takes the
vector by a handle move (`OpMoveVector`) and the literal's exit free becomes
`OpFreeRefIfDistinct(cur, owner)` before the owner's own.  It is the first bisect step for an
EMPTY vector field of a local literal, or a vector local that reads empty after one;
`LOFT_TRACE_PLACE=1` names each admission and decline (`[literal-host]`).
**`LOFT_NO_RETURN_FIELD=1`** (`(R-ReturnField)`, `@FR-R-ReturnField`, decided in the scope
pass after the exit vector, BOTH backends) keeps the parser's copy at an exit that returns a
FIELD of an owned record local (`p = mk(n); return p.a`, or `v = p.a; return v`): the return
buffer minted, the field deep-copied into it, the local freed.  With it off, the exit hands
the local's store over at the field's position (`return OpGetField(p, …)` in a
`return_field_handover` block), the root's own free goes, and every other store free in the
exit is witnessed against the root — a pooled `__ref_N` the root adopted or an alias `q = p`
is then skipped, a distinct buffer freed as before.  A returned VIEW local is admitted only when
every bind of it is a field of that one root: a `??` bind's dep names its subject and never its
default, so `pv = maybe(a) ?? T {…}; pv` keeps the copy.  It is the first bisect step for a wrong
or freed record out of a callee that returns a field of a local, and for a caller reading a
store that was released under it; `LOFT_TRACE_PLACE=1` names each admission
(`[return-field]`) and each decline (a parameter's or a view's field, an element, a returned
record that owns no heap — the native value form's to answer — a statement in the exit that
is not a free, a buffer that is not the function's own).

**`LOFT_NO_REBIND_PLACE=1`** (`@FR-R-Rebind`, default-ON, parse time +
scope pass, BOTH backends) keeps `x = f(x, …)` minting the callee's exit record in a store
of its own and copying it over `x` again — with it off, the call's hidden buffer argument IS
`x`, so the callee's exit literal writes x's record in place (a vector field that views the
same field, `Doc { buf: d.buf, … }`, is `(H-CopySelf)` and costs nothing; a scalar the
literal reads off the parameter is STAGED ahead of the first write; `return d` answers the
buffer itself), and a body whose last statement is an explicit `return` takes the buffer
road at all (zttext `delete_range` 138× → 9.6×) — and is the first bisect step for a wrong
field, a leak or a double free out of a local rebound from a call that takes it.
`LOFT_TRACE_REBIND=1` names each admission and each decline (a text field or a vector read
at ANOTHER field of the parameter, a literal-list vector field, a chain exit, a promoted
buffer, the local handed in twice, a view or witnessed local each decline); the falsifiers
are `LOFT_STRICT_STORES` / `LOFT_POISON` / the native leak check on the cells.
**`LOFT_NO_CONST_VIEW=1`** (`@FR-R-Const`, default-ON, parse time + scope
pass, BOTH backends) makes a literal-bodied function build its vector on every call again —
with it off, a zero-parameter function whose whole body is ONE vector literal over literals
(`fn face_rows() -> vector<integer> { [0, 0, 0, 4, …] }`, the idiom the `const` diagnostics
themselves prescribe for what the constant store cannot paste) is given a synthetic constant
twin, pre-built ONCE in `CONST_STORE` like a top-level `NAMES = [ … ]`, and a call whose
result only lands in READ positions — the single bind of a local that is only indexed,
measured, iterated or copied into another such local, or the call itself under an index,
a `len` or an iteration — answers `OpConstRef`, the node a top-level constant's use site
emits; the call's lazy buffer is never minted.  Every other position keeps the call (a
write or append through the local, a hand-off to ANY user call, a store into a field or
element, a return, a `&` link), because the constant store is write-locked and the
program's copy must be its own — and is the first bisect step for a wrong element, a
"write to read-only store" panic or a stale table out of a call of such a function.
`LOFT_TRACE_CONST=1` names each function made a constant (and each that is not, with its
body's shape) and each call admitted or declined; the interpreter and native share the
rewrite, so the switch A/B and the cells' hand-computed values are the falsifier.
**`LOFT_NO_COPY_VIEW=1`** (`@FR-R-CopyView`, default-ON, scope pass, BOTH
backends) makes a read-only record copy copy again — with it off, `t = a` of a record, and a
join `t = if c { a } else { b }`, where t is only READ (a field read), every source is a VIEW
into a parameter's records (not the parameter itself, which `@FR-R-ValueRecord` may carry as
a tuple), and no operation in t's live range can write a record of that type (asked of the
operands' TYPES: a push into a `vector<integer>` cannot reach a record), binds t as a view —
`t = OpGetField(a, 0)`, or the join's arms answering their sources — so no store is minted,
copied or freed.  It is the first bisect step for a record local that reads a value its
source took after the bind, or a store released under it.  `LOFT_TRACE_COPY_VIEW=1` names
each local made a view and each candidate declined with the reason; both backends share the
rewrite, so the switch A/B and the cells' hand-computed values
(`tests/scripts/a-read-only-record-copy-is-a-view.loft`, pinned by `tests/copy_view.rs`) are
the falsifier.
**`LOFT_NO_COMPACT=1`** (`@FR-R-Compact`, default-ON, scope pass, BOTH
backends) makes a vector rebuilt from a contiguous run of its own elements copy again —
with it off, `t: vector<S> = []; for i in a..b { t += [V[i]?]; } V = t;` (a history
truncated to its cursor, its oldest entries dropped) is ONE guarded op: `if 0 <= lo &&
lo <= hi && hi <= len(V) { OpKeepVectorRange(V, tp, lo, hi) } else { the statements as
written }`, the op releasing every element outside the run where it stands, moving the
run to the front as one block and setting the length, and the fallback arm answering
exactly what the copy answered for any range the guard refuses (a negative start, an end
past the length that pads with default records, a null bound).  RECORD elements read
through `?` only — a scalar in range can hold the null its `??` replaces — and `t` named
nowhere else; the filter, prepend and identity forms of the rule keep their rebuild
(dryopea `truncate_to` 259× → 14×).  It is the first bisect step for a wrong, missing or
stale element after a vector is rebuilt from its own elements; `LOFT_TRACE_COMPACT=1`
names each rebuild admitted and each declined with the reason.
**`LOFT_NO_ELEMENT_IN_PLACE=1`** (@PLN164 C1, `@FR-R-InPlaceLiteral`, parse time, BOTH
backends) makes `v[i] = S { … }` build its record in a temp store and deep-copy it into the
slot again — with it off, the literal writes the slot's fields, as the FIELD destination
`o.f = S { … }` always has, with every field expression STAGED first (the language evaluates
a literal's fields before the assignment stores, so `El { a: o.f.b, b: o.f.a }` reads the
place it is about to overwrite) and an omitted field taking its declared default — and is the
first bisect step for a wrong element, a leak or a double free at an element assigned from a
literal.  A computed index keeps the copy (the receiver is re-derived per field write), as do
a collection-TYPED field and a linked-group member.
**`LOFT_NO_BUFFER_IS_PLACE=1`** (@PLN164 C2, `@FR-R-Place`, `@FR-O-Buffer`, parse time, BOTH
backends) makes `h.v = mkints(n)` and the literal `H { v: mkints(n) }` mint a buffer store,
fill it and copy every element into the field again — with it off, the call is handed the destination AS its return buffer: the
buffer stays the variable the call site mints and only what it holds changes, so the result's
deps and the free sweep are untouched, and `(O-Buffer)` gains the clause that such a buffer is
never freed — and is the first bisect step for a wrong, empty or stale vector field after an
assignment or a literal field from a call.  Declined where an argument reaches the destination,
where the callee MINTS a record into its buffer (a projection chain does; a returned
collection literal's wrapper mint answers the place, so it is placed), for a struct-enum
variant's field read through a variant check, and for a literal's `?` field (the replace is
what leaves it absent).  `loft-suite/rules/rewrites/R-Place/a-literal-vector-field-is-built-in-its-field.loft` is
the literal's guard.
**`LOFT_NO_PLACE_FOREIGN_EXIT=1`** (`@FR-R-Place`'s foreign-exit clause, parse time, BOTH
backends) gives a callee one of whose exits answers a global constant, a parameter or a field
of either its own buffer store again, filled and copied into the field — with it off, the call
is handed the field and the site copies the answer in only when it is not the field
(`palette_items_for_tool` answering `HEIGHT_STEP_LABELS`).  The first bisect step for a field
that holds the wrong one of a callee's answers.
`tests/scripts/a-placed-call-copies-an-answer-from-elsewhere.loft` is its guard.
The callee clause admits a CHAIN exit
(`return mk(n)` hands the buffer through; asked recursively, a cycle declines), so a result
that arrives through a chain is placed like a literal's; the switch covers it with the rest.

**`LOFT_NO_CALLEE_DISTURB=1`** (@PLN164 C3, `@FR-B-Disturb`, `@FR-B-Ref-Reshape`, BOTH
backends) makes the disturbance walk read THIS frame's ops only again — with it off, a
container a CALLEE grows or removes from disturbs the caller's live view of it, so
`match sc.els { [e, ..] => { grow(sc, 200); e.a + e.b } }` materialises the capture instead of
reading an element that moved, the reach closed over the call graph
(`disturbed_params_map`) and the copy notice naming the callee — and is the bisect step for a
wrong field read through a view across a call that appends to or removes from a container.
`LOFT_TRACE_DISTURB=1` names each disturbed place; a hidden `__retbuf` is an argument slot and
is excluded, or every record-returning function that fills a vector field would report one.
It also names every view copied out of its container (`[materialise] fn \`view\` out of
\`container\``) — the `view-copied` advice names only one something writes through.  A plain bind
needs no disturbance to copy (the entry below), so the switch moves only a view outside the
copy rule: a `match` capture or a loop variable (`tests/scripts/164-callee-disturb.loft`'s k
cells).

**`LOFT_NO_COPY_RULE=1`** (`@FR-B-Copy`, scope pass, BOTH backends) leaves a plain bind of a
projection or a place return the view it was before the copy rule: the walk takes neither of
the rule's two events, a write through the binding (`WrittenThrough`) and a write into its
place by another route while it is used (`Written`).  It is the falsifier of every guard the
rule owns and the A/B a corpus runs to find the programs whose answer the rule changes; a
program that answers the same both ways and binds a written copy may be a test the copy made
vacuous.  `LOFT_TRACE_DISTURB=1` names each such bind (`[copy-bind]`), and
`LOFT_TRACE_COPY_VERDICT=1` triages them (`[copy-verdict] … unobserved | observed:<why>`): an
`unobserved` copy cannot change an answer — its container is a local nothing reads after the
write — and only an `observed` one needs reading, to be spelled `&` or kept as a copy.

**`LOFT_NO_LINK_SPLIT=1`** (`@FR-B-Scope`, parser, BOTH backends) keeps ONE variable for a
name bound `&` in one scope and plainly in a later one, so the `&` mark rides from one binding
to the other: a plain bind writes through the ended link, and a `&` makes the earlier plain bind
a copy into an unbound variable.  It is the falsifier of
`binding/B-Scope/a-link-and-a-plain-bind-of-one-name-in-ended-scopes-are-two-bindings`.

The copy rule meets a CAPTURED local at three switches, each the falsifier of a cell in
`closures/L-CapHeap` or `closures/L-CapWrite`:

- **`LOFT_NO_CLOSURE_WRITE_THROUGH=1`** (scope pass, BOTH backends) leaves out the writes a
  closure makes to its captures (`use_analysis::closure_written_captures`): a bind only its
  closure writes stays a view, and the closure's write reaches the source.
- **`LOFT_NO_CAPTURED_ELEMENT_COPY=1`** (BOTH backends) answers no to
  `Function::copies_captured_projection`: a projection bound into a captured local the walk
  materialised stays the view the owner witness then reads it as — the view rule's values, no
  store fault.
- **`LOFT_NO_MATERIALISED_CAPTURE_WITNESS=1`** (scope pass, BOTH backends) leaves such a local
  out of the capture witness (`scopes::witness`): a rebind before the build leaks what it
  displaces, and a record kept across loop passes frees a store the frame's exit releases too.
  `LOFT_STRICT_STORES=1` and `LOFT_OWN_ORACLE=check-records` report both.
- **`LOFT_NO_BRANCH_COPY_WITNESS=1`** (scope pass, BOTH backends) leaves a materialised local
  bound from a value branch, and bound again, out of the owner witness (`scopes::witness`): the
  copy belongs to the arm's temp, and a rebind frees it or the exit frees the rebind's store a
  second time.  `LOFT_STRICT_STORES=1` and `LOFT_OWN_ORACLE=check-records` report it.
- **`LOFT_NO_UNCOPIED_BIND_WITNESS=1`** (scope pass, BOTH backends) leaves a materialised local
  that another bind hands a borrow the copy does not reach (a stored reference read,
  `s = a.next`) out of the owner witness (`scopes::witness`): the local frees the record it
  borrows.  `LOFT_STRICT_STORES=1` and `LOFT_OWN_ORACLE=check-records` report it.
- **`LOFT_NO_LINK_ARG_WRITE_BACK=1`** (scope pass, BOTH backends) leaves a record `&` link
  handed to a `&` parameter re-pointed by the callee's whole-value write
  (`scopes::args`): the link follows the new record and its source keeps the old value, where
  `(B-Ref-Write)` writes the source.
- **`LOFT_NO_BIND_SPELLING_REFUSE=1`** (parser, BOTH backends) accepts a `&` bind of a live
  binding bound plain (`link-of-a-copy`): the program reads the wrong record, a null or panics.
- **`LOFT_NO_ARG_BRANCH_ROOTS=1`** (scope pass, BOTH backends) reads no arm of a `??` or `if`
  argument as a place (`use_analysis::arg_roots`): the copy rule's walk misses a callee writing
  the local a branch argument chose, so `w = b.inner; set(find() ?? w)` stays a view and the
  write reaches `b`.
- **`LOFT_NO_BLOCK_TAIL_LIFT=1`** (scope pass, BOTH backends) leaves a plain block argument
  whose tail is a call inline (`vif({ mk(k) }, mk(1))`; `scopes::inline_returns`): the record
  the call made is owned by nothing, one store per evaluation (`@FR-H-Free`).
- **`LOFT_NO_WRITE_ROOT_INDEX=1`** (scope pass, BOTH backends) counts every variable of a written
  place as written, the locals of its index included (`parser::collect_write_roots`): a plain
  bind read only to choose the element (`op` in `stack[base + op.a] = x`) then copies
  (`@FR-B-Copy`).  The values hold either way; the copy is the cost.
- **`LOFT_NO_WRITE_BACK_VIEW=1`** (scope pass, BOTH backends) keeps the copy of every plain bind
  written through, the ones written back into their own place included (`(R-WriteBack)`,
  `scopes::view_walk::write_back`).  The values hold either way; the copy is the cost.
- **`LOFT_NO_WRITE_CALL_ORDER=1`** (scope pass, BOTH backends) leaves a call that writes through an
  argument in the view walk's coarse order (`ViewWalk::call_writes_below`): a plain bind read
  only into one of the call's scalar arguments counts as read after the write, and copies.
- **`LOFT_NO_PAYLOAD_VIEW_FRAME=1`** (`@FR-B-Disturb`, scope pass, BOTH backends) closes a `match`
  payload binding's view with its arm, so a bind of an element read through it
  (`bl = match code { V { block } => block[0], … }`) names no root of its own.
- **`LOFT_NO_TEMP_VIEW_PLACE=1`** (`@FR-B-Disturb`, scope pass, BOTH backends) leaves a read rooted
  at a compiler temp naming no place, where it otherwise views what the temp's bind views — the
  tag read of a linked `__nullable<S>` child (`@C182`) and a `match` payload binding.  The two
  reach the payload bind each on its own: a view of the subject reassigned while the bind is
  live reads a freed store only with both set.

## Lowering: branches, locals and counted loops

**A value branch of calls witnesses every arm's buffer (@PLN157 § V-af, BOTH backends,
parse time):** `v = if c { mk(i) } else { mk2(i) }` in a loop binds `v` to whichever arm's
hidden return buffer ran, so every arm's buffer is `v`'s witness — the buffers are
allocated once per activation and `v`'s per-iteration free declines against each.
**`LOFT_NO_JOIN_BUFFER_WITNESS=1`** restores the unpaired form and is the first bisect step
for a leak, a double free or a stale record out of a loop that binds a record from a branch
of calls; `LOFT_STRICT_STORES=1` and `LOFT_POISON=1` are the falsifiers.  Where an arm's
answer needs a temp of its own (a call answering a borrow, which the bind copies), `v`
borrows that temp and the temp releases it (`@FR-O-Complete`, `Scopes::lift_join_arm_tails`);
**`LOFT_NO_CALL_ARM_HOLDERS=1`** leaves `v` owning it too — a re-free per evaluation.
A literal built in a buffer the local adopts is freed only where the local moved off it
(`OpFreeRefIfDistinct(buffer, local)`, ahead of the local's own free, `@FR-O-Buffer`);
**`LOFT_NO_LITERAL_BUFFER_PAIR=1`** keeps both plain frees — a re-free per evaluation.
Where such a local is one answer of a join return (`if r != null { r! } else { node }`), the
temps it views and the buffers guarded against it are released unless they hold the value
returned (`@FR-O-Complete`, loft#2671); **`LOFT_NO_JOIN_RETURN_BACKINGS=1`** keeps them, keyed <!-- doc-lint: ok -->
on the local — a leak on the run answering the other arm, a double free where an always-fresh
arm's buffer is the answer.  Guards `loft-suite/rules/ownership/O-Complete/`.
A `??` tail (`palt(p) ?? p`) whose temp pass 1 renamed onto the return buffer is copied into
that buffer only where the joined value is a different store (`@FR-F-Ret`, loft#2673): <!-- doc-lint: ok -->
**`LOFT_NO_SELF_COPY_GUARD=1`** copies it onto itself — the re-mint clears the record first,
so the call's answer comes back zeroed.  That temp's rebind leaves the store the caller handed
in to the rebind's entry-witnessed free (`@FR-O-Buffer`); **`LOFT_NO_NCC_ENTRY_GUARD=1`** frees
it plainly, and the caller frees it a second time.  Guards `loft-suite/rules/calls/F-Ret/`.
A call that hands its literal argument back (`x = id(P { … })`) delivers that construction to
the binding, which adopts its store at a first bind as at a rebind (`@FR-O-Move`, loft#2674); <!-- doc-lint: ok -->
**`LOFT_NO_DELIVERED_FIRST_ADOPT=1`** copies at the first bind while the literal's buffer stays
paired with the binding — one leaked record per first bind.  Only a callee whose EVERY return
hands the parameter back delivers it; **`LOFT_NO_DELIVERED_EVERY_RETURN=1`** reads the tail
alone, so a rebind from `if p.v > 3 { return P { … }; } p` adopts plainly and the run answering
the fresh record leaves the literal to nobody.  Guards `loft-suite/rules/ownership/O-Move/`.
Where that binding is a WITNESSED local (another bind mixes its ownership: `x = alt(x) ?? x`),
its owner witness takes the delivered store, so the store moves and the literal's buffer is
reset to null behind the bind (`@FR-O-Witness`, loft#2689); <!-- doc-lint: ok -->
**`LOFT_NO_WITNESS_DELIVERED_MOVE=1`** leaves the buffer its exit free, and the buffer and the
witness both release the literal's store.  Guards `loft-suite/rules/ownership/O-Witness/2689-…`.
The delivered-literal move counts the binds of a local's FIRST BINDING, not of its name (`@FR-O-Buffer`,
`(B-Scope)`, loft#2688): a bind after that binding's block ended starts another binding <!-- doc-lint: ok -->
(`for … { x = P { … }; }  x = id(p)`), so the loop's literal is bound once and keeps the
pairing; **`LOFT_NO_MOVE_PER_BINDING=1`** counts every bind of the name again, the store moves
into the loop's binding, which the later bind typed as a view, and each pass's record leaks.
Guards `loft-suite/rules/ownership/O-Buffer/2688-…`.
An owning local assigned more than once that adopted a literal's store releases it on every
path, so the literal's buffer takes no exit free (`@FR-H-FreeTwice`), also where the exit
RETURNS that local — `x = id(P { … }); x = mk(…); alt(x) ?? x`, whose release is the return's
(`Scopes::pair_literal_buffers`); **`LOFT_NO_RETURNED_ADOPTER_DISARM=1`** keeps the buffer's
free guarded against the local, and after the rebind the two release the literal's store twice.
Guards `loft-suite/rules/ownership/O-Buffer/a-returned-adopter-of-a-delivered-literal-…`.
A renamed return buffer handed to a call as its buffer, where the call answers a LIFTED argument
whole (`x = id(mk(n))`), takes the lift's store, which moves: the lift is reset to null behind
the bind (`@FR-O-Move`, loft#2697); **`LOFT_NO_LIFT_DELIVERED_MOVE=1`** leaves the lift its exit <!-- doc-lint: ok -->
free, and after a rebind of the buffer both release the store.  Guards
`loft-suite/rules/ownership/O-Move/2697-…`.
A `??` bind whose every store a compiler temp holds (`x = alt(x) ?? P { … }`: the subject, the
default's work-ref) is recorded as a VIEW, not as the local's own (`@FR-O-Witness`, loft#2698); <!-- doc-lint: ok -->
**`LOFT_NO_TEMP_HELD_VIEW=1`** records it as owned, and a later bind of a view frees that store
as the displaced one while the temp frees it at exit.  Guards
`loft-suite/rules/ownership/O-Witness/2698-…`.
A local bound from a value join whose arms are constructions (`c: Node = if p { NdNull } else
{ NdVar { … } }`) remembers every arm's work-ref, and a later rebind to a view disarms them all
after it frees the record (`@FR-H-FreeTwice`, loft#2726); **`LOFT_NO_JOIN_BACKING_DISARM=1`** <!-- doc-lint: ok -->
remembers none, so the free is bare and the arm's work-ref frees the same store number again at
exit — by then, often, a store minted in between.  Guards
`loft-suite/rules/heap/H-FreeTwice/2726-…`.
A local declared `T?` and renamed onto the return buffer is a record source of a join return
and a candidate the early `return` of another store frees, as its dense twin is (`@FR-L-Null`,
loft#2727); **`LOFT_NO_NULLABLE_JOIN_SOURCE=1`** asks its type bare, so the run that hands out <!-- doc-lint: ok -->
another store leaves the one it minted owned by nobody.  Guards
`loft-suite/rules/ownership/O-Buffer/2727-…`.
A call to a generic given a nullable record VALUE (a field, an element read) binds its type
variable to `S?`, the author's spelling of the `__nullable<S>` storage (`@FR-L-Null`,
`@FR-G-Mono`, loft#2729, `Parser::resolve_type_var`); inside a collection's type the wrapper is <!-- doc-lint: ok -->
the element's own storage and stays bound, so an instance's `vector<T?>` is its twin's
`vector<__nullable<S>>`.  **`LOFT_NO_NULLABLE_WRAPPER_BIND=1`** binds the wrapper for a value
too, so the call's answer is a wrapper record the caller never releases, and a `T?` template
or a `Box<T>` built from it is refused.  Guards `loft-suite/rules/interfaces/G-Mono/2729-…`.
A nullable element of a generic instance (`vector<Idx<Tag>?>`) is tagged as a plain struct's
is: the element rewrite reads an instance's origin off its template (`@FR-N-Shape`,
`typedef::nullable_vector_elem`); **`LOFT_NO_INSTANCE_ELEM_ORIGIN=1`** reads the instance's own
source, the stdlib's, so the element stays dense and a stored `null` reads back present.
Guards `loft-suite/rules/types/N-Shape/a-nullable-element-of-a-generic-instance-holds-absence.loft`.
A local that outlives a loop pass, rebound in it from a `??` that reads it
(`for … { x = alt(x) ?? x }`), is witnessed, and on the run that takes the subject temp's store
the temp hands it to the witness and is reset (`@FR-O-Witness`, loft#2699); <!-- doc-lint: ok -->
**`LOFT_NO_NCC_WITNESS_HANDOVER=1`** leaves it the temp's, which frees it at its re-entry before
the next pass reads the local.  Guards `loft-suite/rules/ownership/O-Witness/2699-…`.
A witnessed local bound from a value block that hands out a view (`x = match f(…) { V { c } =>
c, … }`, `x = if k { b.f } else { … }`) joins what each tail views into its deps, so the `match`
subject temp holding the call's answer lives as long as the local (`@FR-O-Witness`,
`scopes::witness::view_bind_bases`); **`LOFT_NO_WITNESS_BLOCK_VIEW_BASE=1`** joins only a bare
projection's base, and the subject is released at the block's end before the local is read.
Guards `loft-suite/rules/ownership/O-Witness/a-witnessed-locals-view-through-a-value-block-keeps-its-holder-alive.loft`.
Four more `??` and view switches, each the falsifier of its guard: **`LOFT_NO_NCC_ADVANCE_SUBJECT=1`**
lifts a `next(g)` subject as a borrowed one (`@FR-G-Own`); **`LOFT_NO_NCC_BOUND_SCOPE=1`** keeps a
nested first bind's `??` temps at the function's end (`@FR-H-Drop`); **`LOFT_NO_NCC_TUPLE_VIEW=1`**
leaves a tuple subject's heap members owning; **`LOFT_NO_UNRESOLVED_PASS1_VIEW=1`** reads a pass-1
bind through an unresolved receiver as an owner, so a literal rebuilds in a viewed store
(`@FR-O-Borrow-Final`).
A discarded call whose result owns a store is bound to a temporary the scope frees, also where
an argument was lifted ahead of it (`pick(q, [i, 2]);`, the `Insert` that lift makes arrives in
the statement's `Span`) (`@FR-O-Derived`, loft#2677); **`LOFT_NO_DROP_SPAN_PEEL=1`** leaves the <!-- doc-lint: ok -->
span in place, and the record the callee minted is owned by nobody, one per evaluation.
Guards `loft-suite/rules/ownership/O-Derived/`.
A plain heap parameter handed to a `&` callee whose write-back body settles after the call site
is parsed — an interface `&Self` method in a bounded generic, or a `&` callee declared below its
caller — receives its entry witness in `scopes::check` (`@FR-F-ParamRebind`, `@FR-G-Mono`,
loft#2702); **`LOFT_NO_AMP_PARAM_WITNESS=1`** leaves the parameter unwitnessed, so the callee's <!-- doc-lint: ok -->
write-back releases the caller's store and the rebound store has no exit free.  The witness is
minted only where the callee REBINDS the parameter: under @C185 a whole write through a `&`
record parameter is written into its record, so it is reached only with
`LOFT_NO_PARAM_WRITE_INTO=1` (`tests/scripts/2702-an-interface-amp-self-method-rebinds-locally.loft`
under that switch).
A plain heap parameter handed to a `&` parameter its callee writes whole is copied into a local
of the forwarder's own at the statement that holds the first such hand-off, and every later use
names the copy (`@FR-F-ParamRebind`, @C188); **`LOFT_NO_PARAM_HANDOFF_COPY=1`** hands the <!-- doc-lint: ok -->
parameter itself, so the callee's write lands in the caller's record, and drops the refusals of
the hand-offs a copy cannot answer.  Guards
`tests/scripts/2702-an-interface-amp-self-method-rebinds-locally.loft` and
`loft-suite/rules/calls/F-ParamRebind/a-plain-parameter-*`.
An element and its container handed to a call through a function value — a local holding a
function, a lambda, a function parameter, a closure capturing the container — are refused where
the call by name would be, and a value that may hold any function is taken to grow or remove
from every argument reaching a collection (`@FR-B-Ref-Reshape`, @C187);
**`LOFT_NO_FN_VALUE_RESHAPE=1`** reads a call by name only, so `g = spawn; g(v[1], v)` compiles <!-- doc-lint: ok -->
and the callee's write through the element is lost or lands on the next one.  Guards
`loft-suite/rules/binding/B-Ref-Reshape/an-element-handed-with-its-container-through-a-function-value-is-refused.loft`.
A function-value parameter whose every call hands it a named function, directly or forwarded,
answers with those functions' facts (`@FR-B-Ref-Reshape`, @C187); **`LOFT_NO_FN_PARAM_TARGETS=1`** <!-- doc-lint: ok -->
reads it as one that may hold any, so a walk handed only readers refuses the element and
container it is handed beside them.  `LOFT_TRACE_FN_PARAM_TARGETS=1` prints each parameter's
answer, or why it may hold any.  Guards `loft-suite/rules/binding/B-Ref-Reshape/a-function-parameter-*`.
A match capture taken out of another capture, or bound by a nested sub-pattern, is a view of
the subject's place (`@FR-P-Cap-View`), so a whole write of the subject from it copies it first;
**`LOFT_NO_NESTED_CAPTURE_VIEW=1`** leaves such a capture naming no place, and `b.e = inner` <!-- doc-lint: ok -->
copies the record the write has just released (`null`).  Guards
`loft-suite/rules/binding/P-Cap-View/a-capture-nested-in-a-capture-is-a-view-of-the-subjects-place.loft`.
A whole write of a record to a loop variable — a call's result, another variable, an element of
another collection — is copied into a work reference the function owns, and the variable keeps
the view of its element (`@FR-I-Item`, `@FR-B-Copy`, @C194); **`LOFT_NO_LOOP_REBIND_APART=1`** <!-- doc-lint: ok -->
binds the value to the variable directly, which makes it an owner: the loop's free of it releases
the walked store (a store freed twice), and `e = u[0]` writes `u`'s record.  Guards
`loft-suite/rules/iteration/I-Item/a-loop-variable-rebound-to-a-call-or-a-variable-gets-a-record-of-its-own.loft`.
A statement that discards a fresh value whose type owns a droppable — `make(1);`, `D { n: 3 };`,
an `if`, `match` or `??` choosing between fresh values — binds it to a hidden local in a block of
its own, so its hook runs at the end of that statement (`@FR-H-Drop`, loft#2861);
**`LOFT_NO_DISCARD_SCOPE=1`** keeps the plain `drop`: the value then lives to the end of the <!-- doc-lint: ok -->
enclosing block, or to the function's end for a literal's work reference.  Guards
`loft-suite/rules/heap/H-Drop/2861-a-discarded-value-runs-its-hook-at-the-end-of-its-statement.loft`.
A value that may be absent rebound to such a variable is copied only when present, and an absent
one binds the variable null; a variable walking a `vector<S?>` takes a tagged `__nullable<S>`
record of its own, present or absent (`@FR-L-Null-Tag`); **`LOFT_NO_LOOP_REBIND_ABSENT=1`** binds <!-- doc-lint: ok -->
both directly: an `S` variable rebound to a call answering `S?` leaks each record, a variable
walking a `vector<S?>` so rebound frees a store twice, and a dense `S` written to it is refused as
a type change.  Guards
`loft-suite/rules/iteration/I-Item/a-loop-variable-rebound-to-a-value-that-may-be-absent-gets-a-record-of-its-own-or-null.loft`
and `a-loop-variable-over-a-vector-of-optional-records-takes-a-dense-record.loft` beside it.
A record update reads a `&` name as the record it links and writes through it
(`@FR-C-Ref`, `@FR-B-Ref-Write`, @C194): `u = Unit { hp: u.hp + 1, ..u }` with `u: &Unit` updates
the caller's record, and an update bound to a `&` parameter is built apart and copied into the
caller's record; **`LOFT_NO_UPDATE_THROUGH_LINK=1`** judges the base as declared (a `&Unit` base <!-- doc-lint: ok -->
is refused) and binds a `&` destination as the literal's own type, which re-points the parameter
at the base: the named fields land in the base and its store is freed twice.  Guards
`loft-suite/rules/binding/B-Copy/an-update-whose-base-is-a-link-*` and
`…/an-update-bound-to-a-link-parameter-copies-into-its-callers-record.loft`.
An update of a local from itself whose named fields read it (`u = Unit { hp: u.hp + 1, ..u }`), or of a place from itself (`v[i] = Unit { …, ..v[i] }`,
`@FR-B-Copy`, @PLN236 P4-N1) binds each value to a temporary, then writes the fields in place; the copy
rule covers each temporary as an author's bind (`Function::author_binds`), and a value that may write
the base, a function value's call included, keeps the copy (`Parser::stages_need_the_copy`).
**`LOFT_NO_UPDATE_STAGE=1`** builds every such update apart again: the same answers, a copy in and <!-- doc-lint: ok -->
a copy back.  Guards `loft-suite/rules/binding/B-Copy/a-self-update-whose-fields-read-it-*`, `…/an-update-into-a-place-*`.

**A growth's reach (`@FR-B-Disturb`, @C189, default-ON, both backends, scope pass):** a growth
ends the places one element read below its container and none deeper, in the walk (its
`reach`) and at a call handed the container and an element beside it (`arg_element_depth`).
**`LOFT_NO_GROWTH_REACH=1`** ends every place below a grown container again, which refuses
`e = &c.teams[1].parts[1]; c.teams += [t]; e.n = 20`.  It is the first bisect step for a link
or view into an inner collection that reads a wrong value after its holder's container grew.
Guards `loft-suite/rules/binding/B-Disturb/a-growth-leaves-a-place-inside-a-collection-an-element-holds.loft`
and `…/a-growth-ends-the-places-one-element-read-below-its-container.loft`.

**A link followed across an append in its frame (`@FR-B-Ref-Reshape`, @C191, default-ON, both
backends, parser rewrite):** a `&` element link bound by a pure projection is bound again by
that projection after an append the view walk can follow (`scopes::link_reaim`).
**`LOFT_NO_LINK_REAIM=1`** writes no re-bind, so `e = &v[1]; v += [x]; e.n = 20` is refused
again.  It is the first bisect step for a link that names the wrong element after an append,
or a refusal across an append that the rule says is followed.  Guards
`loft-suite/rules/binding/B-Ref-Reshape/a-link-follows-its-element-across-an-append-in-its-frame.loft`.

**An element handed with its container follows it across the callee's growth
(`@FR-B-Ref-Reshape`, @C193, default-ON, both backends, parser rewrite):** a call that hands a
callee an element and the container the callee only appends to names the callee's by-index
form `f@ix<j>_<n>`, which takes the element's indices and binds the link on entry
(`scopes::by_index`); a link open across a call whose callee only appends is bound again after
it (`ViewWalk::disturb_via_calls`).  **`LOFT_NO_BY_INDEX=1`** makes no form, so `spawn(v[1], v)`
is refused again; it is the first bisect step for a write through an element that lands in the
wrong element, or is lost, after a call that grows its container.  **`LOFT_BY_INDEX=report`**
prints one line per hazard call, `by-index<TAB>caller<TAB>callee<TAB>taken` or the reason it
was declined, and `withdrawn` for a form whose body stays refused.  Guards
`loft-suite/rules/binding/B-Ref-Reshape/an-element-handed-with-its-container-follows-it-across-the-callees-growth.loft`
and `…/an-element-handed-with-its-container-to-a-callee-it-cannot-follow-is-refused.loft`.

**A removal proved after the walk's current element (`@FR-I-Item`, @C190, default-ON, both
backends, scope pass):** a removal from the walked vector reached only where `x#index < k`
held, neither written since, leaves the loop variable a view (`scopes::index_proof`).
**`LOFT_NO_INDEX_PROOF=1`** copies the loop variable at every removal again, so the mark in
`while k > e#index { … v.remove(k) … } e.n += 100` is lost.  It is the first bisect step for a
loop variable that reads or writes the wrong element after a removal in its walk.  Guards
`loft-suite/rules/iteration/I-Item/a-removal-proved-after-the-current-element-leaves-the-loop-variable-a-view.loft`.

**A walk's index follows a move before its element (`@FR-I-Index`, default-ON, both backends,
parser):** each insert and removal in a registered walk's body that names the walked vector —
by the walk's own place resolution, so a literal, a parameter or a field source counts — gets
its fix-up beside it (`Parser::follow_moves_before_the_element`, `src/parser/walk_follow.rs`):
`x#index` one off where the move lies before `x`.  **`LOFT_NO_WALK_MOVE_FOLLOW=1`** writes no
fix-up, so `v.remove(0); v[e#index].n = 20` writes the element after `e`.  Guards
`loft-suite/rules/iteration/I-Index/a-walks-index-follows-a-move-before-its-element.loft`; the
removal proof keeping its facts across the fix-up (`index_proof::Prover::lowers`):
`…/I-Item/a-removal-proved-after-the-current-element-leaves-the-loop-variable-a-view.loft`.

**A walk's loop variable follows a move before its element (`@FR-I-Item`, default-ON, both
backends, parser and scope pass):** beside each followed move the loop variable is read again
at `x#index`, and a removal of its own element first copies it into the iteration's keep
local (`Parser::loop_views`, `src/parser/walk_follow.rs`); the scope pass then leaves the
variable a view across a move holding that re-read (`index_proof::followed_moves`).  Only
where every disturbance in the body is a followed move and a removal is the last move its pass
can make.  **`LOFT_NO_LOOP_VAR_FOLLOW=1`** keeps `(I-Item)`'s copy, so
`v.remove(0); e.n += 10` loses the write.  It is the first bisect step for a loop variable that
reads or writes the wrong element after an insert or a removal in its walk.  Guards
`loft-suite/rules/iteration/I-Item/a-loop-variable-follows-its-element-across-a-move-before-it.loft`.

**A match lowered once per arm (`@FR-M-Once`, default-ON, both backends, parse time):** a
guarded arm folds its guard into its own condition (`parser::control::guarded_arm`), so a
failed guard reaches the next arm by control flow and no arm is lowered twice;
**`LOFT_NO_GUARD_ARM=1`** builds the copying form, whose size grows exponentially with the
guards (`tests/match_once.rs` counts both).  It is the first bisect step for a wrong answer, a
leak or a crash in a `match` with guarded arms: a binding first written inside a folded
condition is the shape to suspect.  Guards `loft-suite/rules/matching/M-Once/`.  (An enum arm's
test as one op is the interpreter's alone, `LOFT_NO_TAG_JUMP`: `formal/rewrites.md` `(R-Fuse)`.)

**Store confinement across sibling blocks (default-ON, both backends):** a local reassigned
across sibling `if`/`else if`/`match` arms keeps only the store of the arm that ran:
`recover_backer` confines each block's store to its block, so the watermark grows with the
arms that run, not with the reassignment sites. **`LOFT_NO_CONF_RECOVER=1`** emits the pre-confinement form and is the first bisect
step for a wrong answer in a function that reassigns a local across sibling blocks. ⚠ The
soundness condition is `store_dead_after_block`, NOT the flag: a local READ after the blocks
does not confine, because freeing a confined store while the local still holds it returns the
wrong element on the branch NOT taken. QUALITY-history.md § Cluster III Route 2.

**Owner witness for a mixed-ownership local (loft#1336, default-ON, both backends):** a
heap-record local that OWNS after one assignment (a copy, a minting call) and VIEWS after
another carries a hidden `__own_<name>` naming the store it minted while it still holds it;
the IR releases it by store identity at the rebind or at scope exit, and the local itself is
never-free (`formal/ownership.md` @FR-O-Witness).  A bind of a store a compiler temp holds (an
element of a call's result, a `??` result) is a view to the witness, the lift temp of a call
whose field the local reads hands its store to the witness, and a call whose result the local
adopts never takes a pooled buffer, so every store the witness adopts has one owner.
**`LOFT_NO_OWNER_WITNESS=1`** emits the
pre-witness form: the first bisect step for a leak or a wrong answer in a local that is both
copy-bound and view-bound (a walker `cur: Node? = a; cur = cur.next`), and what the
`LOFT_NO_JOIN_OWN` positive controls set beside their own switch.

**The counted loop's second counter (@PLN157 § V-ab, default-ON, both backends):** a
`for i in a..b` whose start is not a literal runs a hidden `next` counter seeded AT `a`
(tested, yielded into `i#index`, then stepped) instead of a null-encoded counter that asked
`if !i#index { a } else { i#index + 1 }` on every iteration — a null test and a select LLVM
cannot fold, half the cost of a tight loop; a literal start already took P3b's single
counter seeded at `a - 1`, which a computed start cannot use because `a - 1` is the null
sentinel when `a` is the type's minimum.  **`LOFT_NO_NEXT_COUNTER=1`** emits the
null-encoded form again on both backends: the first bisect step for a wrong value out of a
counted loop whose start is a variable or an expression.  Every value the compare and the
step see is unchanged, so the edges are too — including loft#1525, an inclusive range to
the type MAXIMUM that never terminates on either form.

**`LOFT_NO_BYTE_COPY=1`** (`@FR-R-ByteCopy`, default-ON, scope pass, BOTH backends) makes
`for i in lo..hi { buf += [t.byte_at(i) as u8] }` push byte by byte again — with it off, the
loop is one append of the bytes `[lo, hi)` behind `0 <= lo && lo <= hi && hi <= size(t)`,
the loop as written running for a range the guard refuses — and is the first bisect step for
a wrong, missing or extra byte out of such a copy.  It turns off the rule's vector clause with it
(`for i in lo..hi { buf += [v[off + i] ?? d] }` as one slice append behind its in-range
guard) and `@FR-R-TextRun`, which builds on that clause: a byte vector filled only by such a
copy and read once by `text_from_bytes` is read in place by `text_from_byte_range`, so the
switch is also the first bisect step for a wrong text out of a decoder.
`LOFT_TRACE_BYTE_COPY=1` names each site admitted and each kept (`[byte-copy]`, `[text-run]`).

**`LOFT_NO_REPEAT_RUN=1`** (`@FR-R-RepeatRun`, default-ON, scope pass, BOTH backends) keeps a
literal that spells one constant four or more times (`[0.0, 0.0, 0.0, 0.0, …]`) as one push per
element — with it off, the run is a reservation, one template push and one doubling fill, as
`[0.0; n]` lowers — and is the first bisect step for a wrong element out of such a literal.
`LOFT_TRACE_REPEAT_RUN=1` names each run admitted.

**`LOFT_NO_STORE_SWAP=1`** (`@FR-H-SwapIn`, default-ON, runtime, BOTH backends) keeps the deep
copy of a rebind `x = f(…, x, …)` from a callee that minted its result — with it off, the two
stores' contents are exchanged and the released slot freed, where both records are their
store's root of the copied type and the type keeps its pointers inside its store — and is the
first bisect step for a wrong record after such a rebind.  Read at run time, so one binary
serves both arms.  `LOFT_TRACE_STORE_SWAP=1` names each exchange.

**`LOFT_NO_REBIND_OWN_BUFFER=1`** (`@FR-R-Rebind`'s own-buffer clause, default-ON, scope
pass, BOTH backends) keeps `(R-Rebind)` to plain locals: a builder's `d = step(d, …)`, where
`d` is the frame's own promoted return buffer, copies the step's result into `d` again — the
first bisect step for a wrong or stale record out of such a loop.  `LOFT_TRACE_REBIND=1` names
each site.

**`LOFT_NO_VEC_COPY=1`** (`@FR-R-VecCopy`, default-ON, scope pass, BOTH backends) makes
`for e in V { t += [e] }` push element by element again — with it off, the walk is
`t += V` where t is a local or the frame's hidden return or work buffer — and is the first
bisect step for a wrong, missing or extra element out of such a copy.  `LOFT_TRACE_VEC_COPY=1`
names each site admitted and each kept.

**`LOFT_NO_LITERAL_WALK=1`** (`@FR-R-LiteralWalk`, default-ON, parse time,
BOTH backends) makes `for x in [a, b, c]` build and walk the vector again — with it off, the
items are evaluated once into scalar temps and the loop is a counted select over them, no
vector on either backend — and is the first bisect step for a wrong value, order or count out of a loop over a literal of scalars.
`LOFT_REWRITE_CENSUS` counts its admissions as `R-LiteralWalk`.

**`LOFT_NO_FILL_LOOP=1`** (`@FR-R-PushFill`'s fill form, default-ON, IR phase, BOTH backends)
keeps `for _ in a..b { v += [c] }` a loop instead of one push and an `OpAppendCopy` — the
writers' reservation and window clauses then take it; `LOFT_NO_PUSH_FILL=1` turns the whole
rule off.  `LOFT_TRACE_IR_FILL=1` names each loop taken.

**`LOFT_NO_WRAPPER_INLINE=1`** (`@FR-R-Wrapper`, default-ON, scope pass, BOTH backends) keeps
a call to a stdlib one-op wrapper (`len(v)`, `sqrt(x)`, `v.clear()`) a CALL instead of its op —
the bisect step for a wrong length or libm value; it also keeps `(R-SplitTable)` from reading
`len` as its count.  `LOFT_TRACE_WRAPPER=1` names each call taken and each kept with why.

**`LOFT_NO_SLICE_TEXT=1`** (`@FR-R-SliceArg`'s range clause, default-ON, scope pass, BOTH
backends) keeps `text_from_bytes(v[lo..hi])` as a slice built in a store of its own and then
converted — with it off, the bytes are read where they lie, `text_from_byte_range(v, lo, hi)`
after the slice's bound statements — and is the first bisect step for a wrong text out of a
slice of bytes.  `LOFT_TRACE_SLICE_TEXT=1` names each site taken and each kept with why.

**`LOFT_NO_LITERAL_APPEND=1`** (`@FR-R-LiteralAppend`, default-ON, scope pass, BOTH backends)
keeps `t = T { … }; v += [t]` as a record minted for `t`, copied into the element and freed —
with it off, the literal is built in the element, as `v += [T { … }]` is — and is the first
bisect step for a wrong field in an element appended from a bound literal.
`LOFT_TRACE_LITERAL_APPEND=1` names each rewrite.  **`LOFT_NO_RET_ARM_COPY=1`** (`@FR-O-Complete`, default-ON, parse time, BOTH backends) copies a tail branch that can `return` from inside an arm WHOLE through a `_ret_src_N` local again, where each arm is otherwise copied into the return buffer where it ends: the first bisect step for a record freed twice, or left unfreed, at the exit of a function whose tail `match` has an early `return`.  **`LOFT_NO_NESTED_RETURN_DELIVERY=1`** (`@FR-F-Return`, default-ON, parse time, BOTH backends) delivers only a vector `return` that stands as a statement into the caller's buffer again, where a `return` inside an expression — a bind's value (`h = { if c { return []; } … }`, `h = x ?? return []`), a call's or a tuple's operand — is delivered the same way: the first bisect step for a vector store left unfreed by an early return from inside an expression.  **`LOFT_NO_LIFT_CALL_VIEW=1`** (`@FR-B-View`, default-ON, scope pass, BOTH backends) leaves a local bound from a declared view of a call's result (`json_parse(t).field("a")`, a `-> T[self]` native) typed an owner, beside the lifted temporary that holds the call's answer: the first bisect step for a store freed twice at such a bind.  **`LOFT_NO_ARGUMENT_CLOSURE_CONFINED=1`** (`@FR-L-CapOwn`, default-ON, scope pass, BOTH backends) lets a closure built as a call's argument inside a loop adopt what it captured, where it otherwise borrows (the callee only calls it, so its record ends with the statement): the first bisect step for a captured vector or record freed twice in a loop that passes a lambda.  **`LOFT_NO_RELAY_CAPTURE_BORROW=1`** (`@FR-L-CapOwn`, default-ON, scope pass, BOTH backends) lets a record that a nested lambda builds adopt a capture its enclosing lambda relays out of its own closure (asking the variable a write through the capture leaves behind, which the enclosing lambda never binds), where it otherwise borrows: the first bisect step for a captured store freed twice when a lambda that writes its capture builds an inner lambda over it.  **`LOFT_NO_ARGUMENT_BUILD_SHARE=1`** (`@FR-L-CapKeep`, default-ON, scope pass, BOTH backends) leaves a fn-ref set from a call whose argument builds a closure (`g = pass(fn(x) {…})`) out of the store-identity release that `g = pass(f)` takes, so the record the argument built and the fn-ref the callee hands back both release it: the first bisect step for a closure record freed twice where a callee returns the lambda it was given.  **`LOFT_NO_RETURNED_CLOSURE_CONFINED=1`** (`@FR-L-CapOwn`, default-ON, scope pass, BOTH backends) reads a fn-ref, or a closure built in the argument, that a loop pass hands to a callee returning it to a holder of the pass (`g = pass(f)`) as a value read, so its record adopts what it captured from outside the loop where it otherwise borrows: the first bisect step for a captured store freed twice in a loop that passes a lambda through a callee that hands it back.

**`LOFT_NO_PROMOTED_RETURN_IDENTITY_FREE=1`** (`@FR-O-Buffer`, default-ON, scope pass, BOTH
backends) withholds again, at an exit, the free of a local the returned argument names in its
deps — the local pass 1 renamed onto the caller's return buffer collects the deps of every bind
of it, so at an exit AHEAD of the bind that makes it view the local it names a store it does not
hold; with the switch off that local is released by store identity there
(`OpFreeRefIfDistinct(local, buffer)`, loft#2684).  The first bisect step for a double free at <!-- doc-lint: ok -->
an exit of a function that renames its buffer onto a local; guards
`loft-suite/rules/ownership/O-Buffer/2684-…` (`@catches:`).

**`LOFT_NO_LOOP_RECORD_RETURN_FREE=1`** (`@FR-R-LoopRecord`'s return paths, default-ON, the IR
phase, BOTH backends) leaves a `return` inside the nest of a kept loop record without its free,
where it otherwise frees the record first (loft#2681): a `return` written ahead of the record's <!-- doc-lint: ok -->
declaration — the head of a later pass, an outer loop of the nest — leaks the store an earlier
pass kept again.  It is the first bisect step for a double free at such a `return`, and the
cure switch of `loft-suite/rules/rewrites/R-LoopRecord/2681-…` (`@catches:`).  The family's
other switches are in [NATIVE_SWITCHES.md](NATIVE_SWITCHES.md) (`LOFT_NO_LOOP_RECORD`).

**`LOFT_NO_ARM_SCOPE_NEEDS_A_SCOPE=1`** (`@FR-H-Drop`, default-ON, the scope pass, BOTH backends)
declares a local in an `if` arm that opens no scope (an `else if`) as in one that does; a local
both inner arms bind is then pre-inited inside the `else` at the function's scope and released
at its end unwritten when an earlier arm ran.  **`LOFT_NO_COND_HOIST_ENTRY_INIT=1`**
(`@FR-H-Free`, the same pass) keeps a value block's hoisted temp's null-init in place on the
right of `&&` / `||`, where the other path skips it.  The records report both as
`store-unwritten-free`; guards `loft-suite/rules/heap/H-Drop/2759-…`, `H-Free/2761-…`.

**`LOFT_NO_SELF_UPDATE_REFILL=1`** (`@FR-H-Drop`, `(H-Spent)`, default-ON, the scope pass, BOTH
backends) treats a self-update (`r = Res { uses: r.uses + 1, ..r }`, built apart because it reads
`r`) as moving `r` away for good: the update's own snapshot runs the hook on the record still in
use, and `r`'s scope end frees it without one, so in a loop the hook never runs.  The cure is
`scopes::handoff::value_moves_its_target`: a statement whose value moves its own target refills
it, so the target keeps its release.  The records report it as `store-copied-lease` ("released
by OpFreeRef without its drop hook"); guard
`loft-suite/rules/heap/H-Drop/a-self-update-runs-its-hook-once-on-the-record-it-ends-with.loft`.

**`LOFT_NO_VIEW_RETURN_COPY=1`** (`@FR-F-Ret`, `@FR-B-Copy`, default-ON, generic instantiation,
BOTH backends) reads a whole record bind in a generic instance (`q = g`) as a view when the
instance returns a collection, and hands a returned projection up uncopied: `q.a` is answered as
a view of the record the instance frees, and `g.a` beside a minted path as an owned answer the
caller frees again.  The cure is `ViewWalk::binds_record` and
`Parser::owned_return_views`: a record bind copies, and an owned collection return copies every
leaf that projects a store into its one `__ret_copy`.  The records report it as use after end
and a second free; guard
`loft-suite/rules/calls/F-Ret/a-generic-returning-a-field-of-its-own-record-hands-up-a-copy.loft`.

**A rebound by-value parameter's store is released after its new value (`@FR-O-Detach`,
`@FR-F-ParamRebind`, BOTH backends, parse time):** `cur = cur.next` on a heap parameter that
already holds a store of its own hoists the value, keeps the old store in a keep, detaches,
copies, and only then releases the keep (`OpFreeRefIfDistinct(keep, w)`; the owner form,
`opt::param_rebind`, frees its witness at the same place).  **`LOFT_NO_DEFERRED_REBIND_FREE=1`**
frees before the copy — the copy then reads the freed store, a use after free that
`LOFT_POISON=1` shows and the store records report (`store-use-after-end`, "read by a copy").
The hoisted value's temporary takes the deps of the value, not the parameter's, so it frees what
the value made and leaves alone what it views; **`LOFT_NO_HOIST_VALUE_DEPS=1`** gives it the
parameter's — `cur = cur.next!` on `cur: L` freed twice, `cur = bump(cur.next)` leaked.
Guards `loft-suite/rules/calls/F-ParamRebind/`.

## Lowering: adopting and minting call buffers

The switches over a call's result buffer — minted, adopted, handed back — are in
[BOTH_BACKEND_BUFFER_SWITCHES.md](BOTH_BACKEND_BUFFER_SWITCHES.md).

## Lowering: slices

**`LOFT_NO_SLICE_COPY=1`** (@PLN174 F4a, `(Slice-Value)`'s block-copy form, default-ON, parse
time, BOTH backends) keeps the per-element loop for a SCALAR-element slice bound to a local
(`s = v[a..b]`, `s += v[a..b]`, and every vector-typed position the coercion serves) — with
it off the span is copied in ONE block (`OpSliceVector`, `Stores::vector_slice`) — the first bisect
step for a wrong slice of a scalar vector.  A heap, struct, type-variable or linked element
keeps the loop either way.  **`LOFT_TRACE_ITERVEC=1`** names an iterator that meets a
vector-typed position and is NOT materialised, with the value's shape — the instrument for
"expected vector, got iterator" surviving at a site the coercion should serve.

**`LOFT_NO_FOREIGN_VIEW=1`** (@PLN174 F4b, `(Slice-Value)`'s view clause, default-ON, RUNTIME,
both backends) copies a slice of a FOREIGN store (a mapped file, a
library's buffer) where a bind into the local's own store takes a VIEW of the bytes
(`OpSliceView` → `Stores::vector_slice_view`; under the switch the same op copies) — the
first bisect step for a wrong byte, a leak or a refused write out of a slice of `file_map`'s
result, and the A/B `tests/foreign_store.rs` runs both cell files under.  The one observable
difference between the forms is that the copy takes a write and the view refuses it.  The
same switch covers a `#native` bridge's whole vector answer bound to a local
(`OpAdoptVector` → `Stores::vector_adopt`, which views a foreign answer and copies under the
switch).  No test exercises that half: its A/B ran on a package's own Rust native library,
which is refused (@PLN225).

**`LOFT_NO_SLICE_INTO=1`** (`@FR-R-SliceInto`, default-ON, scope pass, BOTH backends) keeps a
scalar slice appended to a PLACE — a literal's field `R { f: v[a..b] }`, `x.f += v[a..b]` — as a
slice built in a store of its own and then appended; with it on, the span is appended onto the
place in one block, `OpSliceVector(P, v, lo, hi, tp)` after the slice's bound statements, the
form a local place takes at parse time.  It also turns off the C's transient clause, which
reads that form.  The first bisect step for a wrong or missing span in a vector field.
`LOFT_TRACE_SLICE_INTO=1` names each site taken and each kept with why.

**`LOFT_NO_RETBUF_ADOPT=1`** (`@FR-R-RetAdopt`, default-ON, every backend: the interpreter's
generator and both compiled writers apply `opt::ret_adopt`'s one decision) makes a
vector-returning function keep its delivery copies — with it on, a shape-A result local ADOPTS
the hidden return buffer: built where it must end up, the exits deliver nothing, the backing
reused across calls.  The bisect step for a wrong vector return, a leak at a vector-returning
call, or values accumulating across calls.  `LOFT_TRACE_ADOPT=1` names the declining gate.

## Lowering: store guards with one answer

A store guard tests at run time whether two names hold one store: `OpFreeRefIfDistinct(w, r)`
frees `w` unless it is `r`'s store, and `if OpDistinctStore(w, r) <hook>` runs a release on the
same test.  Each pass below proves a guard has one answer on every run and writes that answer
(@PLN239, [RUNTIME_LIFETIME.md](RUNTIME_LIFETIME.md) M3).  They run on the closed program
(`compile::close_program`), so both backends take the lowered form.  Each switch keeps every
guard its pass would lower, and is the first bisect step for a use after free or a missing
release that appeared with that pass.  The falsifiers are `LOFT_STRICT_STORES=1` and
`LOFT_POISON=1` against hand-computed values.

| switch | pass | lowers | report |
|---|---|---|---|
| `LOFT_NO_BUFFER_GUARDS=1` | `opt::buffer_guards` | a call-buffer guard over a buffer the caller never puts a store in: the guard goes, or becomes the plain free of the answer | `LOFT_BUFFER_GUARDS=report` |
| `LOFT_NO_ANSWER_GUARDS=1` | `opt::buffer_guards` | the guard over an answer that IS the buffer (`v = {…; buf}`, neither slot written before the guard): it goes; the guard over a local only ever minted into, against a witness only ever minted into or a by-value parameter: the plain free | `LOFT_BUFFER_GUARDS=report` |
| `LOFT_NO_LIVE_BUFFER_GUARDS=1` | `opt::buffer_guards` | the guard over `v = f(…, b)`, `b` the caller's buffer made live just before (minted or cleared), `f` answering its buffer on every exit (`answers_live_buffer`): it goes | `LOFT_BUFFER_GUARDS=trace` lists the ones it removes; `LOFT_LIVE_BUFFER_MISSES=1` the ones it keeps, and why |
| `LOFT_NO_BUFFER_AT_CALL=1` | `opt::buffer_guards` | the live-buffer guard where the call sits inside a statement (a format string, an `if` condition, an inline container) or `b` is made live in an enclosing list (the mint-if-absent `else null` form too): it goes; off, only the call bound as its own statement, `b` made live in the same list | `LOFT_LIVE_BUFFER_MISSES=1` names a buffer still null at the call apart (`null at the call`) |
| `LOFT_NO_PARAM_REBIND_OWNER=1` | `opt::param_rebind` | a heap parameter rebound to stores of the callee's own (a mint, a call answering a fresh buffer, a vector's new backing, `null`, a copy of another variable, a variant literal), read nowhere after its release: its entry witness owns the rebound store, and every `OpFreeRefIfDistinct(c, w)` is `OpFreeRef(w)` | `LOFT_PARAM_REBIND=report` lists the parameters, `=misses` the kept ones and why |
| `LOFT_NO_ANSWER_SLOT_GUARDS=1` | `opt::buffer_guards` | a guard over a slot that only ever holds null or its buffer's store: every write of it a null or a call handed the live buffer that answers it, the buffer only made again in place or released — the call in a loop's condition, `\|\|`'s right side, a `match` that leaves early | `LOFT_BUFFER_GUARDS=report` lists them as `only null or the buffer` |
| `LOFT_NO_REMINT_BUFFER_GUARDS=1` | `opt::buffer_guards` | a callee that mints its buffer's record without the null guard (an element copied into it, `t = v[i] ?? …; t`): over a live buffer the mint makes the same store again in place, so the callee still answers its caller's store — unless a generator frame holds it, which no hand-off of the buffer or an alias of it allows (`@FR-G-Arg-Rebind`) | `LOFT_LIVE_BUFFER_MISSES=1` lists `unguarded mint` for the ones kept |
| `LOFT_NO_NULL_ANSWER_GUARDS=1` | `opt::buffer_guards` | a call over a live buffer whose callee answers that buffer or null on every exit (a variant built into it beside `return null`, or a chain to such a callee): the answer's guard `OpFreeRefIfDistinct(v, b)` frees nothing on any run and goes; the buffer's guard `(b, v)` keeps the strict summary | `LOFT_BUFFER_GUARDS=report` lists it as `the live buffer`, `LOFT_LIVE_BUFFER_MISSES=1` the kept ones |
| `LOFT_NO_KEPT_PARAM_GUARDS=1` | `opt::param_rebind` | a heap parameter nothing in the body rebinds — a return buffer only handed on (`fn f(i) -> V { g(i) }`): every `OpDistinctStore` of it against its entry witness is false, so the guarded release is its `else` (`@FR-O-Buffer`) | `LOFT_PARAM_REBIND=report` lists them as `param-kept` |
| `LOFT_NO_MOVED_VARIANT=1` | `variants` | a local stored back, `t = f(t)` (a record, or a fn-ref and the closure it holds), names `f`'s moved variant `f@mv<mask>`, which owns the store `t` held and frees it on every exit that does not answer it, and the caller's bind displaces nothing; a non-null local handed to a callee that fills an unpromoted `__retbuf` is left to `@FR-R-Rebind`, which writes it in place | `LOFT_MOVED_VARIANT=report` names each site and why it was or was not moved |
| `LOFT_NO_BOUND_MOVE=1` | `variants::decide_bound` | a record local handed to a call whose result binds ANOTHER local, `u = f(t)`, and read nowhere after it, names `f`'s moved variant; after the statement the caller lets `t` go (and the call buffer `t` was bound from), so no run-time join decides whether `u` borrows `t` | `LOFT_MOVED_VARIANT=report`: the site's reason reads `LOFT_NO_BOUND_MOVE` |
| `LOFT_NO_COPY_VARIANT=1` | `variants::decide_copy` | a bound use whose result the caller would JOIN at run time (`OpBindOrCopy`), of a callee with a hidden return buffer that answers one record parameter whole, names `f`'s copy variant `f@cp<mask>`: each exit answering that parameter copies it into the buffer (`OpCopyRecord`), so the return names no parameter and the caller adopts plainly | `loft introspect`: `@cp` absent, the caller's `OpBindOrCopy` back; `LOFT_MOVED_VARIANT=report`: the reason reads `LOFT_NO_COPY_VARIANT` |
| `LOFT_NO_STATIC_SOURCE_FREE=1` | `use_analysis::bracketed_ref_args` | a copied call answer frees its source only where the callee may make the store: a callee whose every exit answers a visible parameter, a projection of one, null, or a view local over parameters (`never_mints`) keeps its source, and the call brackets no argument; off, every protectable argument keeps the run-time protect bracket (`n_protect_store_frees` … `n_unprotect_store_frees`) | `loft introspect`: the bracket calls back around the call |
| `LOFT_NO_COPY_BRACKET=1` | `variants::decide_copy` | a bound use whose copied answer would keep the protect bracket names the callee's copy variant: several answered parameters in one mask, and an exit answering a projection of one or a local typed as its view, copied into the buffer through the literal's guarded mint; a dense answer copies without a null test, so the caller's guard over the buffer it made live goes (`answers_live_buffer`) | `LOFT_MOVED_VARIANT=report`: the site reads `copied`; `loft introspect`: the bracket back around the call |
| `LOFT_NO_HOST_STORE_STATIC=1` | `host_store` | `h.f = g(h.f)` keeps no `if OpDistinctStore(r, h) OpFreeRefIfDistinct(r, buf)` after the adopt where `h` is not null at the call (by its type, or by a leading `if h == null { return … }` with no later write of `h`) and `g` never writes the argument's slot: the answer lives in `h`'s store | `LOFT_TRACE_HOST_STORE=1` names each site and why its release stays |
| `LOFT_NO_PRODUCER_OWNED=1` | `scopes::backings` | a vector local whose elements have a drop hook, bound from its own call buffers and literal backings, releases what a rebind displaces by name: the site's buffer is taken aside before the call and pointed at the new value after it, every other producer released through its own cascade; off, the rebind asks `OpDistinctStore` of every buffer | `loft introspect` shows `__vdisp_N` with `OpDistinctStore` tests where the switch is on or the local does not qualify |
| `LOFT_NO_FRESH_FNREF_REBIND=1` | `scopes::closure_keep` | a fn-ref rebind whose right-hand side is a function constant, null, or a call handed nothing that can hold a closure releases the displaced closure without comparing it with the new value; off, it keeps the `OpDistinctStore` / `OpFnRefDetachShared` test | `loft introspect`: the `__fkeep_N` / `__fdisp_N` release guarded by a test against the rebound local |
| `LOFT_NO_HOST_RESULT_STATIC=1` | `host_result::split_store_body` | a recursion that answers its own results (`@FR-R-HostStore`'s result clause) gets an entry body that makes the store and a store body `f@hs` that places and releases in it with no run-time test; off, one body asks the buffer's kind (`OpStoreBufOnly`) and each release which store a dropped result is in (`OpReleaseRecIfDistinct`) | `loft introspect`: `f@hs` absent, `OpReleaseRecIfDistinct` in `f` |
| `LOFT_NO_OTHER_BIND_DEP=1` | `scopes::scan_set` (the view walk's copy at a bind) | a view the walk orders copied, where the variable carries a dep its bind's value does not read (another bind's: a body local bound in two loops keeps the last bind's deps): it is declined and stays a view of a container it empties; on, it is copied (`@FR-B-Copy`) | the cell `loft-suite/rules/binding/B-Copy/a-body-local-bound-in-two-loops-copies-in-each.loft` (`@catches: LOFT_NO_OTHER_BIND_DEP`) |
| `LOFT_NO_WRITE_BACK_FOREIGN_ARG=1` | `Parser::write_back_call` | `h.f = g(a)` with `g` answering an argument outside `h`'s store (a local, a parameter, an element or field of another container, a call's temporary): it takes the borrowed write-back, whose release frees that argument under its owner; on, the plain assignment copies | the cell `loft-suite/rules/binding/B-OutOfLine/a-call-answering-an-argument-from-another-store-is-copied-into-the-field.loft` (`@catches: LOFT_NO_WRITE_BACK_FOREIGN_ARG`) |
| `LOFT_NO_NULL_VECTOR_PARAM_DETACH=1` | `Parser::rebind_local_heap_param` | a vector parameter rebound to `null` is detached and witnessed like every other heap parameter rebind (`@FR-F-ParamRebind`); off, the bare bind's stashed displaced free releases the caller's vector on the interpreter | the guard `tests/scripts/2774-a-vector-parameter-rebound-to-null-keeps-the-callers-vector.loft` |
| `LOFT_NO_PREBUILD_GUARDS=1` | `opt::prebuild_guards` | a closure build's displaced-capture release where the build runs once per frame: the guard goes | — |
| `LOFT_NO_ALIAS_GUARDS=1` | `opt::alias_guards` | a guard between two names that no route in the function can make one store (Sets, calls naming two stores, type deps; every argument and captured local counted as one): the free plain, the hook unguarded | `LOFT_ALIAS_GUARDS=report` |
| `LOFT_NO_ARM_RELEASE=1` | `Scopes::join_released_per_arm` (scope pass) | a return join of locals: each source released, hook then store, in the arms that do not hand it up, instead of after the join under a store test | — |
| `LOFT_NO_NCC_ARM_COPY=1` | `Parser::block_result` (parse time) | a `??` tail whose subject is the return buffer: its default arm copied into the buffer where it stands, instead of the join bound whole and copied under a store test | — |

## Layout: out-of-line fields

The switches of a field stored out of line, a child record (@C159, `@FR-L-OutOfLine`):
[BOTH_BACKEND_LAYOUT_SWITCHES.md](BOTH_BACKEND_LAYOUT_SWITCHES.md).

## Lowering: `??` chains and nested literals

**A `??` chain is RIGHT-associated (loft#1612, `@FR-G-Assoc`, `@FR-B-Copy`, default-ON, both
backends, parse time):** `x ?? y ?? d` parses as `x ?? (y ?? d)`, so every operand is an ARM of a
plain `if` and an arm's bind is the copy `(B-Copy)` describes.  Left-associated, `(x ?? y) ?? d`
has a subject that is not a variable, which is hoisted into a `__ncc_N` temp that VIEWS the
operand it chose — so the destination shared that operand's store (a record on the interpreter, a
vector and a call-first chain on both).  Either grouping answers the same operand in the same
order, so no program's value moves with it.  **`LOFT_COALESCE_LEFT_ASSOC=1`** parses the old form
and is the first bisect step for a wrong value, a leak or a double release out of a chain of three
or more operands.  A chain the AUTHOR parenthesised still hands the parser a hoisted subject, and
is right-associated in the SCOPES pass instead (**`LOFT_NO_COALESCE_REASSOC=1`** keeps loft#1591's
destination gate, the bisect step for that spelling).  A hoist that holds a whole LOCAL rather
than a projection — `(e as B?) ?? d`, `(if c { s } else { null }) ?? d` — is read by the arm lift
as that local, so the destination copies it as `(B-Copy)` says
(`loft-suite/rules/binding/B-Copy/1752-a-coalesce-over-a-whole-local-copies.loft`); a projection subject
keeps the view.  Beside them,
**`LOFT_NO_CHAIN_ARM_SINK=1`** stops a chain BLOCK being a sunk ARM of a branch — with it off,
`x: H = if c { s.h ?? b } else { mk(3) }` writes the chain out as a statement of its own, but ONLY
where every arm of that chain is owned, since an arm that views a place the program can still
reach owes the destination a copy the written-out `Set` cannot make — and is the bisect step for a
double release, a leak or an aliased record out of a branch with a `??` chain in one of its arms.
The destination of such a branch VIEWS each arm's chain temp (`@FR-H-FreeTwice`,
default-ON, scope pass, both backends): a `?? d` chain written out whole leaves the
destination's dependency on its `__ncc_N`, and a `?? return` chain's `_ncr_N`, released at an
outer scope, makes the destination's drop and free run only where it names another store.
**`LOFT_NO_CHAIN_ARM_VIEW=1`** reads the destination as an owner beside the temp again, and is
the bisect step for a record released twice out of `r = if c { f() ?? d } else { … }`
(`loft-suite/rules/heap/H-FreeTwice/2550-a-coalesce-arm-of-a-bound-branch-is-released-once.loft`).  When a closure captures that destination, its record takes the destination's release over from the build on, and the temp is let go with a null right after the build stores the destination, so every exit releases the temp plainly — the store before the build, nothing after it (`scopes::capture_builds::lift_viewed_capture`, `insert_lift_let_go`, `@FR-L-CapOwn`); **`LOFT_NO_LIFT_VIEW_CAPTURE=1`** frees it there again, the record's cascade and the temp each releasing it (`…/H-FreeTwice/2756-a-coalesce-return-arm-a-closure-captures-is-released-once.loft`).  The one-arm adoption is the same release: a captured local that adopted a literal's work-ref outside a join (`r = { …; G { … } }`, `r = id(G { … })`) has its record release that store, and the work-ref frees only where it holds another (`scopes::capture_builds::captured_adopter_released`, read by `pair_literal_buffers`); **`LOFT_NO_CAPTURED_ADOPTER_PAIR=1`** keeps the work-ref's plain free, the record's cascade and the work-ref each releasing it (`…/H-FreeTwice/2766-a-captured-adopter-of-a-literal-is-released-once.loft`).
Three more decide who runs the HOOK of such a value (`@FR-H-Drop`, default-ON, both backends).
**`LOFT_NO_NCR_ARM_MOVE=1`** joins the bind on a `?? return` chain's `_ncr_N` again, so the
binding takes a deep copy and the copy and the temp each run the type's `OpDrop`.
**`LOFT_NO_VIEW_WITNESS_BUFFER_HOOK=1`** lets a literal's buffer skip its hook for a witness that
only views the chain's temp and releases nothing, so `r = f() ?? S { .. }` in a block or a loop
body runs the literal's hook nowhere.  **`LOFT_NO_RETURNED_HOOK_GUARD=1`** leaves a hook bare
where the return site made its free conditional on the store not being the one returned, so a
temp whose record the returned local took runs the hook the caller runs again.  **`LOFT_NO_BUFFER_HOOK_SCOPE=1`** lets a call's vector buffer run its hook at the function's
end over a binding whose own block has ended (`if c { w = mkv(); }`): that binding ran the hook
at its block's end and emptied the vector, so the second run releases nothing, and it names a
local outside its block.  Each is the
bisect step for a hook that ran twice or not at all out of a `??` chain beside a plain record
(`loft-suite/rules/heap/H-Drop/2552-a-chain-arm-beside-a-plain-record-runs-each-hook-once.loft`).
**`LOFT_NO_NCC_PROJECTION_VIEW=1`** takes a `??` subject that is a projection of a call's
answer (`pick(5).d ?? [9]`) for an owned vector again whenever its type names only the call's
buffer, so the temp frees the field after the call's lift released the record: the bisect step
for a store freed twice out of a vector field read through `??` in place (`@FR-H-FreeTwice`,
`loft-suite/rules/heap/H-FreeTwice/a-vector-field-of-a-calls-answer-read-through-coalesce-is-freed-once.loft`).

**A return copy reads a call's answer once and tests it (`@FR-N-Road`, default-ON, parse time,
both backends).**  A `-> S?` whose value is a call — a tail call, a block ending in one or in the
work ref a join gave it, a `??` of calls — copies the answer into its buffer only where the
answer is there.  **`LOFT_NO_RET_CALL_TEST=1`** copies it untested, so a callee's `null` becomes a
record of defaults (for an enum with fields, a record whose tag is 0): the bisect step for a
`-> S?` that answers a record for a miss (`loft-suite/rules/types/N-Road/a-record-copied-from-a-calls-answer-is-absent-where-the-answer-is.loft`).

**A writable `-> &S?` of a record off every size cycle hands back its tagged slot (`@C182`,
`@FR-B-RefType-Return`, default-ON, parse time, both backends)**: the signature decides it
(`Parser::tagged_slot_form`, made between the passes and repeated where pass 2 parses the
definition), so `pin(h) = S { … }` fills an absent slot and `pin(h) = null` empties it, and a
call through a `fn(…) -> &S?` value decides the same from its type (`fnref_slot_return`).
**`LOFT_NO_SLOT_PLACE_RETURN=1`** reads the slot through its tag in the callee, as before: an
absent slot takes no write
(`loft-suite/rules/binding/B-RefType-Return/a-writable-place-return-fills-and-empties-its-slot.loft`).
**`LOFT_NO_SLOT_EXIT_CHECK=1`** admits every exit of a writable `-> &τ?`, the refusal of a place
that may be missing included (`Parser::missing_place_exit`;
`…/a-writable-place-return-of-a-place-that-may-be-missing-is-refused.loft`).

**A function value of an out-of-line place return calls a twin that takes the step to the
record (`@FR-B-RefType-Return`, `@FR-L-OutOfLine`, default-ON, parse time, both backends)**:
`g = rkid; g(t).key` reads the child, as `rkid(t).key` does (`Parser::fn_value_def`, the twin
`__pv_rkid`).  **`LOFT_NO_PLACE_VALUE_TWIN=1`** hands the value the callee itself, and its slot
is read as the record
(`loft-suite/rules/binding/B-RefType-Return/a-place-return-through-a-function-value-names-the-child.loft`).

**A whole write through a link to a tagged slot is written as the slot is (`@FR-B-Ref-Uniform`,
`@FR-B-Ref-Write`, default-ON, parse time, both backends)**: `r = &p.inner; r = I { … }` / `r =
null` set or clear the slot's tag, and the write leaves the link's type alone.
**`LOFT_NO_TAGGED_LINK_WRITE=1`** re-types the link to the value and copies the record where the
slot was meant, losing the write
(`loft-suite/rules/binding/B-Ref-Uniform/a-link-to-a-nullable-slot-fills-and-empties-it.loft`).

**A link to a struct-enum slot is read and emptied through its tag (`@FR-B-Ref-Uniform`,
`(L-Null)`, default-ON, parse time, both backends)**: `r = &h.e` with `e: E?`, a link to a
`vector<E?>` element and a `&E?` parameter hold the slot's record, so a read asks the tag word
and `r = null` clears it.  **`LOFT_NO_LINK_ENUM_SLOT=1`** reads the link as a handle (an absent
slot answers as a record of zeroes) and copies the null, which leaves the slot present.
**`LOFT_NO_MAYBE_SOURCE_OWNS=1`** names a call written into an `E?` slot through a source that
may be absent as a borrow, which leaks its record once per write
(`loft-suite/rules/binding/B-Ref-Uniform/a-link-to-a-struct-enum-slot-reads-and-empties-it.loft`).

**A writable place return of a struct-enum slot hands back the slot (`@FR-B-RefType-Return`,
@C182, `(L-Null)`, default-ON, parse time, both backends)**: `fn pl(h: H) -> &E? { h.e }` returns
the slot's record, decided from the signature, and the caller asks its tag word, so `pl(h) =
E { … }` fills an absent slot and `pl(h) = null` clears it.  **`LOFT_NO_ENUM_SLOT_RETURN=1`**
reads the slot through its tag in the callee, which refuses every such exit as a field that is
never null
(`loft-suite/rules/binding/B-RefType-Return/a-writable-place-return-of-a-struct-enum-slot-fills-and-empties-it.loft`).

**A nullable field of a type on a size cycle is out of line wherever it sits (`@FR-L-OutOfLine`,
@PLN236 C18 step 5, default-ON, layout, both backends)**: `h.u: Tree?` in a `Holder` that lies
on no cycle is a child record, so a link, a `-> &Tree?` place return and a link of one fill and
empty it.  **`LOFT_NO_HOLDER_OUT_OF_LINE=1`** keeps it a tagged in-line record, through which a
fill or a `null` is lost
(`loft-suite/rules/layout/L-OutOfLine/a-holders-field-of-a-recursive-type-is-a-child-wherever-it-sits.loft`).

**A generic enum's variant binds a type variable through its enum (`@FR-G-Type`, `@FR-C-Var`,
default-ON, parse time, both backends)**: `o = Yes { v: 5 }; has(o)` binds `has<T>(o: Opt<T>)`'s
`T` to `integer`, and `has(No)` is refused naming `T`.  **`LOFT_NO_VARIANT_TYPE_BIND=1`** matches
the variant as itself again and hands an unbound call the template, which refuses `has(o)` and
reports `has(No)` as an unknown definition
(`loft-suite/rules/interfaces/G-Type/a-generic-enums-variant-literal-names-its-type-argument.loft`).

**A `-> &(…)` is the `__tuple<…>` record whatever its members (`@FR-B-RefType-Return`,
`@FR-T-Ref-Rep`, default-ON, parse time, both backends)**, and in such a function a struct's tuple
field is read with its address.  **`LOFT_NO_TUPLE_PLACE_RETURN=1`** declares an all-scalar one a
stack tuple again, which refuses `fn pair(h: Holder) -> &(integer, integer) { h.p }`
(`loft-suite/rules/binding/B-RefType-Return/a-tuple-place-return-names-the-record-whatever-its-members.loft`).

**A variant on the left of an operator reads as its enum (`@FR-Op-Left`, `@FR-C-Var`,
default-ON, parse time, both backends)** where the variant declares no operator of its own:
`a = Num { v: 2 }; a + b` takes `Expr`'s `plus`.  **`LOFT_NO_VARIANT_OPERATOR=1`** asks the
variant alone again, which refuses the program — the bisect step for an operator call that
resolves to an enum's member where a variant's was meant
(`loft-suite/rules/operators/Op-Left/a-variant-on-the-left-takes-its-enums-operator.loft`).

**A `-> vector<T>?` whose tail is `null` delivers into its buffer (`@FR-N-Road`, `@FR-O-Buffer`,
default-ON, parse time, both backends)**, as every other vector return does: its early
`return [lit]` fills the caller's buffer and its signature names the buffer, so a caller declared
above it and one below lower the call alike.  **`LOFT_NO_NULL_TAIL_DELIVERY=1`** returns the
frame's own store again, and **`LOFT_NO_NCR_COLLAPSE=1`** leaves `x = f() ?? return null; x` on
the call's own work ref instead of handing it the buffer: the bisect steps for a store left per
call by a function that hands a nullable vector on
(`loft-suite/rules/ownership/O-Buffer/a-nullable-vector-answered-by-an-early-return-is-delivered-into-the-buffer.loft`).

**A nested literal is written into its field (@PLN164 C6, `@FR-R-InPlaceLiteral`, default-ON,
both backends, parse time):** `sc.ops += [Op { paint: Paint { … } }]` writes `Paint`'s fields
into the element's `paint` field instead of building a store of its own and copying it —
only where the outer record is fresh (an appended element, a construction temporary), so
nothing can read the place while it is written (parse row −6–7 %).
**`LOFT_NO_NESTED_IN_PLACE=1`** builds and copies again, and is the first bisect step for a
wrong field, a leak or a double free in a record built from a nested literal.
**`LOFT_NO_APPEND_STAGING=1`** (loft#1548, `(E-Asgn-Compound)`) lets an appended literal's
field expressions run between the element's mint and its finish again — with it off, a field
that reads or grows its own container (`s.qs += [Q { b: g(s) }]`) is evaluated first; it is
the bisect step for a lost or overwritten element out of such an append.

**A literal assigned to the record it reads reads the old record (`@FR-E-Record`, `@FR-B-Copy`,
default-ON, parse time, both backends):** a field that reads a PART of the target (`a = T {
left: a.right, right: a.left }`, `o = O { a: o.b, b: o.a }`) is copied into a temp of its own
before the build re-initialises the place; a read of the target place whole moves into the new
record (`@FR-R-Demote`'s place clause).  **`LOFT_NO_PART_READ_COPY=1`** stages the read as a view
of the place again, which the re-init frees or zeroes, and is the first bisect step for a lost
child or a zero field out of such a rebuild
(`loft-suite/rules/operational/E-Record/a-literal-assigned-to-the-record-it-reads-reads-the-old-record.loft`).

**`LOFT_NO_LIFT_CALL_VIEW=1`** (`@FR-B-RefType-Return`, `@FR-H-FreeTwice`, default-ON, scope pass,
BOTH backends) omits `returned_ref` user accessors (`make_holder().view_pool()`) from
`call_view_root`, leaving a single-bind local or `_par_ex` slot without its dep on `__lift_N` so
both release the store; it is the bisect step for a view bound directly to a lifted temporary's
place-returning call.  **`LOFT_NO_LITERAL_MEMBER_VIEW=1`** (`@FR-H-Drop`, `@FR-H-Copy-Refuse`, parse time, BOTH backends) copies a droppable member of a struct-literal temp out again where it is handed to a call or read through (`take(O { h: H { … } }.h)`, `O { … }.h.id`) — with it off, that member is read where it lives, through the work-ref the literal delivers into (`Parser::call_member_view`), and a copy of it placed in a new structure is refused as a member of the container (`lease::literal_member_root`) — and is the bisect step for a hook run twice out of such a temp.  **`LOFT_NO_LITERAL_MEMBER_COPY=1`** (`@FR-H-Drop`, binding.md B-Copy, parse time, BOTH backends) binds a member that owns no droppable out of a struct-literal temp as an alias again (`r = Q { g: G { … } }.g`): the binding takes the literal's record for its own and it and the literal's work-ref each free the store; with the cure the bind copies the member (`Parser::projects_a_literal_temp`) and a member handed on is read through the work-ref (`…/H-Drop/2765-a-member-of-a-struct-literal-temp-bound-is-released-once.loft`).

**`LOFT_NO_TUPLE_PAR_EX=1`** (`@FR-O-Borrow`, `@FR-C-Det`, default-ON, parse time, BOTH backends)
skips rooting inline store-carrying tuple context arguments (`par(r = w(x, (cfg, "p")), n)`) into a
frame `_par_ex` slot, leaving minted tuple member copies as unrooted call temporaries.

## Walks

Which walks the walk table registers, and how each walk it leaves out follows the moves that
reach it — `LOFT_NO_WALK_PLAIN`, the apart measures, the holder form, the fix-ups — is in
[BOTH_BACKEND_WALK_SWITCHES.md](BOTH_BACKEND_WALK_SWITCHES.md).

## Runtime policies

The runtime switches — repeat fills and self-appends, keyed collections, store claims and
clears, the free tree — and the test ledger (`LOFT_LEDGER`) are in
[BOTH_BACKEND_RUNTIME_SWITCHES.md](BOTH_BACKEND_RUNTIME_SWITCHES.md).
