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
**`LOFT_NO_CHILD_LITERAL_MOVE=1`** (`@FR-H-DropOnce` over `@FR-L-OutOfLine`, parse time, BOTH
backends) keeps a record literal built in a store of its own when it is written into an
out-of-line field (`n.next = N { … }`, a cycle member's literal): the field gets a copy and the
literal's store lives to the function's end, so its hooks run a second time there.  With it off,
the literal is moved into the child record (`OpSetChildRec` with `COPY_FREE_SOURCE`) and its work
variable reset.  The bisect step for a drop hook that runs twice on a recursive type; a
correctness switch, the falsifier of the `2890-…` cell.
**`LOFT_NO_VIEW_WITNESS_STORE=1`** (`@FR-O-Move`'s V-g elision, the scope pass, BOTH backends)
lets a record bind keep the view where the borrowed argument is read through a `reference<T>`
field (`x = pick(g.b, i)`): the local's end then releases by identity against `g`, whose store
is not the record's, and frees the record `x` borrowed.  With it on, such a bind keeps its copy
(`use_analysis::in_store_of`).  A correctness switch, the cure the store records' checker is
held to.
**`LOFT_NO_TUPLE_HELD_ONCE=1`** (`@FR-E-Once`, parse time, BOTH backends) reads each member of a
tuple out of an evaluation of its own: `m = made(4).t` calls `made` for every member.
**`LOFT_NO_WRITTEN_TUPLE_MEMBER=1`** (`@FR-T-Record`, parse time, BOTH backends) keeps the record
type of a tuple a call answers where it is a member of a tuple or an item of a list no type is
declared for: `[mk(1), (L { n: 2 }, 5)]` is refused.
**`LOFT_NO_TUPLE_CHOICE_COPY=1`** (`@FR-B-Copy`, parse time, BOTH backends) binds the tuple a branch,
a block, a `!` or a `??` answers as it is, its members shared with the place an arm names.
**`LOFT_NO_REBOUND_TUPLE_OWNS=1`**, **`LOFT_NO_BLOCK_TUPLE_MINT=1`** (`@FR-O-Owner`,
`@FR-H-FreeTwice`, scope pass, BOTH backends): the first types a tuple every bind mints by its last
bind's work-ref (a leak), the second reads no literal behind a block (a second release).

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
**`LOFT_NO_TEXT_APPEND=1`** (`@FR-H-TextAppend`, the scope pass, BOTH backends) spells every
`o.s += t` as a read of the whole field, the appends and a write back, instead of writing `t`
behind the text the field holds (`OpSetTextAppend`).  The first bisect step for a wrong text
after such an append; with it a text built by n appends copies O(n²) bytes.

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
**`LOFT_NO_LITERAL_HOST_BINDS=1`** (`@FR-H-DropOnce`, the same clause) admits a vector local
bound after the literal's mint or off the function's own list (`HV { w: { v = [9, 9]; 1 }, r: v }`,
a bind in a branch or a loop): the record is claimed in a store the owner's free does not
release, and the run ends "a store was freed twice".  **`LOFT_NO_MOVE_ONE_BUILD=1`**
(`@FR-H-DropOnce`, `(R-MoveLast)`'s build-into clauses, scope pass, BOTH backends) moves a
vector local bound more than once into a literal's field or a field written whole as if its
last buffer were its only build: a second bind appends to the first build, or the field keeps
the first build.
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
**`LOFT_NO_COMPOSE_VIEW_DECLINE=1`** (`@FR-R-Rebind`, `@FR-O-Buffer`, parse time) lets the
composition hand the inner call the caller's buffer even where the outer callee answers a view
of a parameter: the store checker's switch, which re-creates a use after free of the caller's
buffer.
**`LOFT_NO_NATIVE_HAND_OFF_WRITE=1`** (`@FR-R-Const`, default-ON, scope pass, BOTH
backends) reads a heap value handed to a native as only READ.  A native has no body to walk, so
with it off a vector, record or keyed collection handed to one that does not declare the
parameter `const` counts as written (`use_analysis::callee_written_params` and the program-wide
summary beside it): a function that passes its parameter on to C (`fill_in_place(out)` handing
`out` to `ns_fill`) writes it, and a literal-bodied function's constant is not given to it.  On,
the constant is admitted and the native fills the one shared copy, so every later call answers
the filled vector.  `tests/lib/c_scalar_pkg/tests/fill.loft` is its guard.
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
a copy into an unbound variable.  A name that was `const` stays so.  It is the falsifier of
`binding/B-Scope/a-link-and-a-plain-bind-of-one-name-in-ended-scopes-are-two-bindings`, of
`3693-a-link-ends-with-its-block-and-a-later-bind-is-plain` and of `3694-const-ends-with-its-block`.

**`LOFT_NO_LINK_NULL_IN_PLACE=1`** (`@FR-B-Ref-Uniform`, parser, BOTH backends) writes `p = null`
on a `&` collection as the null reference, not into the slot the link names: a local's store is
released twice and a field keeps its list.  It is the falsifier of
`binding/B-Ref-Uniform/a-null-written-through-a-link-to-a-collection-reaches-the-slot`.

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
- **`LOFT_NO_WITNESS_MOVE_DECLINE=1`** (variant pass, BOTH backends) lets a local whose binds
  mix ownership be moved into a callee that may answer it (`variants::SiteCx::mixes_ownership`):
  the callee frees `h`'s record on a run where the local viewed it, or a store its witness
  releases again.  `LOFT_STRICT_STORES=1` and `LOFT_OWN_ORACLE=check-records` report it.
- **`LOFT_NO_BIND_SPELLING_REFUSE=1`** (parser, BOTH backends) accepts a `&` bind of a live
  binding bound plain (`link-of-a-copy`): the program reads the wrong record, a null or panics.
- **`LOFT_NO_ARG_BRANCH_ROOTS=1`** (scope pass, BOTH backends) reads no arm of a `??` or `if`
  argument as a place (`use_analysis::arg_roots`): the copy rule's walk misses a callee writing
  the local a branch argument chose, so `w = b.inner; set(find() ?? w)` stays a view and the
  write reaches `b`.
- **`LOFT_NO_BLOCK_TAIL_LIFT=1`** (scope pass, BOTH backends) leaves a plain block argument
  whose tail is a call inline (`vif({ mk(k) }, mk(1))`; `scopes::inline_returns`): the record
  the call made is owned by nothing, one store per evaluation (`@FR-H-Free`).
- **`LOFT_NO_FN_VALUE_TAIL_LIFT=1`** (parser and scope pass, BOTH backends) gives the answer of a
  call through a function value no owner where it ends a block used inline, where nothing resolves
  the function an arm calls, or where the value is dropped: one store per evaluation leaks.  A
  vector local bound to such an arm is then bound as one value: the next append drops what it held
  (`w = if c { f() } else { w }; w += [0]`), two such arms free one store twice, and a call that
  reads the local it replaces reads it cleared (`Parser::vec_arm_copies`, `name_arm_owners`;
  `@FR-O-Complete`, `@FR-O-Detach`).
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
- **`LOFT_NO_WHOLE_LINK_EVENT=1`** (`@FR-B-Disturb`, scope pass, BOTH backends) leaves an event
  made through a `&` link to a whole local (`l = &e; l = Empty`, `wipe(l)`) on the link alone
  (`ViewWalk::through_whole_links`), so a capture of `e`'s payload reads the record the write
  released.
- **`LOFT_NO_VARIANT_VIEW_END=1`** (`@FR-B-Disturb`, `@FR-G-Arg-Share`, scope pass, BOTH backends)
  keeps a view of an enum variant's payload open across a whole overwrite of the enum and across
  a generator's `yield` (`ViewWalk::end_variant_views`), so `match e { Wrap { inner } => {
  wipe(e); inner.n } }` reads the fields of whatever variant the write left.
- **`LOFT_NO_SKIPPED_PATH_JOIN=1`** (`@FR-B-View`, `@FR-B-Disturb`, scope pass, BOTH backends)
  leaves the view walk's state after a loop at the body's end, and a plain bind after an `if` at
  the then-arm's, so a view the body or an arm rebinds is closed on the path that skipped it:
  `c = h.v[0] ?? d; while k > 0 { c = f(c) } h.v[0] = x; c` reads `x` with the loop not run.
- **`LOFT_NO_LEADING_VALUE_WALK=1`** (`@FR-B-Copy`, `@FR-B-Disturb`, `@FR-I-Replace`, scope
  pass, BOTH backends) reads a statement whose operands hold a value `if`, `match` or block as
  one step, so the views bound inside that value are never opened: a projection bound in an arm
  and written through (`keep(match n { V { block } => { bl = block[0]!; bl.ops = …; bl } })`)
  takes no copy and the write lands in the caller's record, and an arm of a `return match`
  handing its payload to a callee that replaces the payload's holder passes it uncopied, so the
  callee's walk follows the replacement.
- **`LOFT_NO_TEMP_VIEW_PLACE=1`** (`@FR-B-Disturb`, scope pass, BOTH backends) leaves a read rooted
  at a compiler temp naming no place, where it otherwise views what the temp's bind views — the
  tag read of a linked `__nullable<S>` child (`@C182`) and a `match` payload binding.  The two
  reach the payload bind each on its own: a view of the subject reassigned while the bind is
  live reads a freed store only with both set.
- **`LOFT_NO_DISCHARGED_PLACE=1`** (`@FR-B-View`, `@FR-B-Disturb`, scope pass and the copy's
  lowering, BOTH backends) leaves a `!` unwrap on a step of a path (`d[i]!.code[0]`,
  `h[k]!.f`, `w.o!.f`) naming no place (`use_analysis::projection_walk_depth`), so a view bound
  through it, or a write made through it, never meets the other: `c = d[i]!.code[0] ?? x;
  d[i].code[0] = y; c` reads `y`.
- **`LOFT_NO_CALL_PART_COPY=1`** (`@FR-B-Copy`, scope pass and the copy's lowering, BOTH backends)
  leaves a bind of a part of a call's or a choice's answer (`x = at(v, 0).o`,
  `x = (if c { mk(1) } else { mk(2) }).o`) a view where another bind made `x` an owner: `x` and the
  temporary of the answer release one store.
- **`LOFT_NO_DISCHARGED_STEP=1`** (`@FR-B-Copy`, parse time, BOTH backends) reads the local a path
  starts at as the whole value of the bind when a `?` or `!` follows it: `e = x?.sub[0]`, with `e`
  of the type of `x`, copies nothing and both names release one store.
- **`LOFT_NO_PLACE_REBIND_ENDS=1`** (`@FR-B-Disturb`, scope pass, BOTH backends) lets a view into a
  record local survive the local's rebind to a place (`x = mk(); k = x.sub[0]!; x = o.sub[0]`): `k`
  reads the store the rebind released.
- **`LOFT_NO_CAPTURE_KEEP=1`** (`@FR-P-Cap-View`, before the scope pass, BOTH backends) writes no
  copy in front of a new value of a captured place: `match b { B { k } => { b.k = mk(50); k.n } }`
  reads the new value (`scopes::capture_keep`).
- **`LOFT_NO_TEXT_CAPTURE_PLACE=1`** (`@FR-P-Cap-View`, before the scope pass, BOTH backends) drops
  a write to a captured text on every path once one path gave its place a new value: `if c { e = B; }
  t += "y"` reaches `e` on none (`scopes::capture_keep`).
- **`LOFT_NO_CAPTURE_BOUND_WITHIN=1`** (`@FR-P-Cap-View`, before the scope pass, BOTH backends)
  counts a read of a capture its own statement binds first as a read of what the last turn of a
  loop ended: the copy is written in front of the bind and reads an unwritten slot.
- **`LOFT_NO_VALUE_AFTER_EFFECT=1`** (`@FR-P-Cap-View`, same walk, BOTH backends) stops the walk of
  a call's operands at the first one with an effect: in `add(eff(1), match e { B { k } => { e =
  mk(1); k.n }, … })` the arm's change of `e` is not ordered before the read.
- **`LOFT_NO_INNER_STORE_COPY=1`** (`@FR-B-Copy`, scope pass, BOTH backends) keeps a plain bind of a
  place in a store that ends before the name does (a call's answer, a local of an inner block, the
  item of a loop over a call) a view: `for i in 0..2 { r = mk(i); x = r.sub[0]; } x` reads a
  released record (`ViewWalk::end_inner_stores`).  It also accepts a `&` link into a walk's own copy
  used after the loop (`@FR-I-Replace`), which is refused.
- **`LOFT_NO_TUPLE_NAME_PLACE=1`** (`@FR-B-Copy`, `@FR-P-Cap-View`, scope pass, BOTH backends)
  leaves the names a destructure or a tuple pattern takes out of a tuple naming no place of it:
  `(a, c) = t; t.0 = mk(50); a.n` reads the record the write released.
- **`LOFT_NO_UNWRAPPED_MEMBER_COPY=1`** (`@FR-T-Cons`, parse time, BOTH backends) puts a place read
  through `!`, `?` or `??` into a tuple as it is: `t = (y.b!, 2); t.0.n = 9` writes into `y`.
- **`LOFT_NO_NESTED_MEMBER_OWNER=1`** (`@FR-H-FreeTwice`, parse time, BOTH backends) leaves, in
  an instance of a generic, the copy of a tuple inside a returned tuple without its owner:
  `m = (v, 2); (m, 5)` releases the copy of `v` twice.
- **`LOFT_NO_HANDED_COPY=1`** (`@FR-B-Copy`, `@FR-T-Cons`, parse time, BOTH backends) leaves, in an
  instance of a generic, what a nested call lends uncopied: `y = id(x)` over a list, `(id(x), 2)`.
- **`LOFT_NO_BUFFERLESS_MINT=1`** (`@FR-F-Ret`, `@FR-O-Witness`, scope pass, BOTH backends) reads a call
  that takes no return buffer as one that lends: a local bound from it in one arm leaks.
- **`LOFT_NO_WITNESSED_COPY=1`** (`@FR-B-Copy`, scope pass, BOTH backends) leaves a plain bind a
  view when the name takes a branch in another bind: `x = k.o; x.n = 3; x = k.q ?? o` writes
  3 into `k.o`.
- **`LOFT_NO_CHOICE_PLACE=1`** (`@FR-B-View`, `@FR-B-Disturb`, `@FR-B-Copy`, scope pass and the
  copy's lowering, BOTH backends) leaves a part read out of a choice (`(v[0] ?? d).inner`,
  `(if c { a } else { b }).inner`) naming no place (`use_analysis::projects_from_choice`), so the
  binding stays an alias: after `v.remove(0)` it reads the record that moved up.

## Lowering: branches, locals and counted loops

**A value branch of calls witnesses every arm's buffer (@PLN157 § V-af, BOTH backends,
parse time):** `v = if c { mk(i) } else { mk2(i) }` in a loop binds `v` to whichever arm's
hidden return buffer ran, so every arm's buffer is `v`'s witness — the buffers are
allocated once per activation and `v`'s per-iteration free declines against each.
**`LOFT_NO_JOIN_BUFFER_WITNESS=1`** restores the unpaired form and is the first bisect step
for a leak, a double free or a stale record out of a loop that binds a record from a branch
of calls; `LOFT_STRICT_STORES=1` and `LOFT_POISON=1` are the falsifiers.  It is also a CURE's
switch: where the local is rebound to a checked answer in a loop (`x = f()!`), or a `match` or
`??` arm answers a temp, the unpaired form frees one store twice, so a program with such a shape
declares it (`@catches:`).  Where an arm's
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
The temp a `return` binds its value to while the frame's frees run (`__ret_N`) is released by no
scope's end, since the return hands it out on every path that writes it (`@FR-H-Free`, loft#3020, <!-- doc-lint: ok -->
`Scopes::returned_temp`); **`LOFT_NO_RETURN_TEMP_LEAVES=1`** sweeps it, so a match arm that goes on
beside a bare `return if c { E { .. } } else { null }` frees a slot nothing wrote: the interpreter
frees what an earlier value left there, and C reads null.  Guards
`loft-suite/rules/heap/H-Free/3020-…`.
A call to a generic given a nullable record VALUE (a field, an element read) binds its type
variable to `S?`, the author's spelling of the `__nullable<S>` storage (`@FR-L-Null`,
`@FR-G-Mono`, loft#2729, `Parser::resolve_type_var`); inside a collection's type the wrapper is <!-- doc-lint: ok -->
the element's own storage and stays bound, so an instance's `vector<T?>` is its twin's
`vector<__nullable<S>>`.  **`LOFT_NO_NULLABLE_WRAPPER_BIND=1`** binds the wrapper for a value
too, so the call's answer is a wrapper record the caller never releases, and a `T?` template
or a `Box<T>` built from it is refused.  Guards `loft-suite/rules/interfaces/G-Mono/2729-…`.
A short lambda that answers such an element answers the `S?` of its source (`@FR-N-Shape`,
`Data::slot_value_type`); **`LOFT_NO_LAMBDA_ANSWERS_VALUE=1`** makes it answer the wrapper, and
`map(n, |e| { e })` over a `vector<S?>` gives empty items or other data.
The default of a `??` is read through its tag as its value is;
**`LOFT_NO_COALESCE_DEFAULT_TAG=1`** reads the record alone, so an absent one is a record of zeroes.
A nullable element of a generic instance (`vector<Idx<Tag>?>`) is tagged as a plain struct's
is: the element rewrite reads an instance's origin off its template (`@FR-N-Shape`,
`Data::nullable_vector_elem`); **`LOFT_NO_INSTANCE_ELEM_ORIGIN=1`** reads the instance's own
source, the stdlib's, so the element stays dense and a stored `null` reads back present.
Guards `loft-suite/rules/types/N-Shape/a-nullable-element-of-a-generic-instance-holds-absence.loft`.
A local that outlives a loop pass, rebound in it from a `??` that reads it
(`for … { x = alt(x) ?? x }`), is witnessed, and on the run that takes the subject temp's store
the temp hands it to the witness and is reset (`@FR-O-Witness`, loft#2699); <!-- doc-lint: ok -->
**`LOFT_NO_NCC_WITNESS_HANDOVER=1`** leaves it the temp's, which frees it at its re-entry before
the next pass reads the local.  Guards `loft-suite/rules/ownership/O-Witness/2699-…`.
"Outlives the pass" is read from the shallowest bind before the rebind, not the first: a local
first bound in an earlier sibling loop and bound again before this one is witnessed too;
**`LOFT_NO_COALESCE_SHALLOW_BIND=1`** reads the first bind's depth, and that local reads a
released store.  Guards `loft-suite/rules/ownership/O-Witness/a-coalesce-rebind-in-a-loop-after-a-sibling-loops-bind-is-witnessed.loft`.
A vector local first bound inside an `if` is pre-inited at the `if` whatever its deps: its
null-init reads none (`@FR-B-Scope`, `scopes::branches::find_first_ref_vars`), where a later
`x = alt(x) ?? x` gives it a dep on a temp declared after the `if`;
**`LOFT_NO_VECTOR_PREINIT_ANY_DEP=1`** refuses it until its deps are in scope, so the local is
homed in the first arm and the binds after the `if` name a fresh variable no path bound.  Guards
`loft-suite/rules/binding/B-Scope/a-vector-first-bound-in-a-join-and-rebound-from-itself-is-one-local.loft`.
Every other store-backed local is pre-inited there whatever its deps too: a borrowed local's
null-init writes the null sentinel.  **`LOFT_NO_PREINIT_ANY_DEP=1`** holds it back until its deps
are in scope, so an `else if` arm writes the null of a match subject the end releases on every
path (`@FR-H-FreeNull`).  The static checker names it (`store-unwritten-free`).  Guards
`loft-suite/rules/heap/H-FreeNull/3313-a-subject-an-else-arm-binds-is-null-on-the-other-paths.loft`.
A capture's type inside a lambda keeps its shape and no deps: the enclosing function's dep
numbers name unrelated locals of the lambda (`@FR-L-CapScalar`, `@FR-L-CapHeap`;
`Parser::enter_capture_scope`).  **`LOFT_NO_CAPTURE_DEP_STRIP=1`** keeps them; no emitted
code reads them, so the switch shows only in `LOFT_STATE_TRACE`.  Guards
`tests/state_trace.rs::a_capture_borrows_no_local_of_the_lambda`.
A witnessed local bound from a value block that hands out a view (`x = match f(…) { V { c } =>
c, … }`, `x = if k { b.f } else { … }`) joins what each tail views into its deps, so the `match`
subject temp holding the call's answer lives as long as the local (`@FR-O-Witness`,
`scopes::witness::view_bind_bases`); **`LOFT_NO_WITNESS_BLOCK_VIEW_BASE=1`** joins only a bare
projection's base, and the subject is released at the block's end before the local is read.
Guards `loft-suite/rules/ownership/O-Witness/a-witnessed-locals-view-through-a-value-block-keeps-its-holder-alive.loft`.
Four more `??` and view switches, each the falsifier of its guard: **`LOFT_NO_NCC_ADVANCE_SUBJECT=1`**
lifts a `g#next` subject as a borrowed one (`@FR-G-Own`); **`LOFT_NO_NCC_BOUND_SCOPE=1`** keeps a
nested first bind's `??` temps at the function's end (`@FR-H-Drop`); **`LOFT_NO_NCC_TUPLE_VIEW=1`**
leaves a tuple subject's heap members owning; **`LOFT_NO_UNRESOLVED_PASS1_VIEW=1`** reads a pass-1
bind through an unresolved receiver as an owner, so a literal rebuilds in a viewed store
(`@FR-O-Borrow-Final`); **`LOFT_NO_UNRESOLVED_BIND=1`** lets pass 1 rename the return buffer
onto a local bound where it read a call to a function declared below, or a `match` over a value
it could not type, so pass 2 binds the buffer to a store the caller then reads after its end
(guards `loft-suite/rules/ownership/O-Borrow-Final/2912-…`).
A discarded call whose result owns a store is bound to a temporary the scope frees, also where
an argument was lifted ahead of it (`pick(q, [i, 2]);`, the `Insert` that lift makes arrives in
the statement's `Span`) (`@FR-O-Derived`, loft#2677); **`LOFT_NO_DROP_SPAN_PEEL=1`** leaves the <!-- doc-lint: ok -->
span in place, and the record the callee minted is owned by nobody, one per evaluation.
Guards `loft-suite/rules/ownership/O-Derived/`.
A whole write through a `&` record parameter is written INTO the record its link names, so the
caller's binding keeps its store (`@FR-F-ParamRef`, @C185); **`LOFT_NO_PARAM_WRITE_INTO=1`** swaps <!-- doc-lint: ok -->
the parameter's handle for the new record instead.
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
A statement that discards a fresh value whose type owns a droppable — `make(1);`, `D { n: 3 };`,
an `if`, `match` or `??` choosing between fresh values — binds it to a hidden local in a block of
its own, so its hook runs at the end of that statement (`@FR-H-Drop`);
**`LOFT_NO_DISCARD_SCOPE=1`** keeps the plain `drop`: the value then lives to the end of the <!-- doc-lint: ok -->
enclosing block, or to the function's end for a literal's work reference.  Guards
`loft-suite/rules/heap/H-Drop/2861-a-discarded-value-runs-its-hook-at-the-end-of-its-statement.loft`.
A fresh value whose type owns a droppable and which the program only READS — `len(mk())`,
`mk().h.n`, `for x in mk() { … }`, an `if` or `while` test — is bound to a hidden local in a
block around the expression, so its hook runs when that expression ends (`@FR-H-Drop`).  A value
handed on is not: a bind, a field store, an append, a copy that takes its source over, a return,
and a projection whose result is kept (`e = mk()[1]`).  Nor is the operand of a call whose
answer can hold it — a place return (`-> &T`), a closure that may capture it, an answer typed as
depending on a parameter — where that answer is kept; **`LOFT_NO_READ_KEEPER=1`** reads such an <!-- doc-lint: ok -->
operand as only read.  **`LOFT_NO_READ_SCOPE=1`** leaves the <!-- doc-lint: ok -->
value to the end of the function.  Guards
`loft-suite/rules/heap/H-Drop/2917-a-value-only-read-dies-at-the-end-of-its-expression.loft`.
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
**`LOFT_NO_LINK_REAIM=1`** writes no re-bind and no fix-up, so `e = &v[1]; v += [x]; e.n = 20`
is refused again, and so are the same link across `v.insert(0, x)` and `v.remove(0)`, a link to
a vector or text field of an element or to a text element, and every move in a loop under the
bind.  It is the first bisect step for a link that names the wrong element after an append, an
insert or a removal, a kept copy that took a write meant for the vector or the other way round,
or a refusal across one that the rule says is followed.  Guards
`loft-suite/rules/binding/B-Ref-Reshape/a-link-follows-its-element-across-an-append-in-its-frame.loft`
and `…/a-link-follows-its-element-across-a-removal-or-an-insert-in-its-block.loft`.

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
`loft-suite/rules/binding/B-Ref-Reshape/an-element-handed-with-its-container-follows-it-across-the-callees-growth-or-removal.loft`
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

**A tuple member's write copy (default-ON, both backends):** a heap value written into a tuple
member (`t.0 = x`) that may answer a store something else owns is copied in, as a field's write is
(`@FR-T-Record`, `@FR-B-Copy`).  **`LOFT_NO_TUPLE_WRITE_COPY=1`** stores the value itself: the
first bisect step for a caller's value that changes through a tuple, or a store released twice
beside one.

**A value no name owns has a holder in a tuple (default-ON, both backends):** in `t = ((mk(5), 2),
1)` and `t.0 = (mk(7), 3)` the record, enum or keyed collection a call answers is bound to a work
ref of the frame first (`__ref_p2_N`), which frees it once and runs its hooks, as `k = mk(5); ((k,
2), 1)` does, and so is what an `if`, a `match`, a block or `!` hands a member at any depth (`(if c
{ K { … } } else { mk(5) }, 2)`); a tuple releases its own members only (`@FR-H-Free`,
`Parser::hold_unowned_members`). So is what a call only hands back (`(id(k), 2)`), which the bind
copies (`@FR-T-Cons`), and a choice of calls that may hand back what they were given: the member is
a copy of it, as `k = if …; (k, 2)` makes one. Any other value whose type names an owner and a
vector, which fills a buffer of the frame, take none. **`LOFT_NO_TUPLE_MEMBER_HOLD=1`** leaves the
call as it is: the first bisect step for a leak or a second release beside a tuple's member.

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
`LOFT_TRACE_LITERAL_APPEND=1` names each rewrite.  **`LOFT_NO_STOP_ENDED_LOCALS=1`** (`@FR-H-FreeTwice`, default-ON, BOTH backends) makes a generator stopped at a `yield` also release the locals whose block holds no `yield`, which have ended by then (`gen_facts::owned_store_locals`).  **`LOFT_NO_RET_ARM_COPY=1`** (`@FR-O-Complete`, default-ON, parse time, BOTH backends) copies a tail branch that can `return` from inside an arm WHOLE through a `_ret_src_N` local again, where each arm is otherwise copied into the return buffer where it ends: the first bisect step for a record freed twice, or left unfreed, at the exit of a function whose tail `match` has an early `return`.  **`LOFT_NO_NESTED_RETURN_DELIVERY=1`** (`@FR-F-Return`, default-ON, parse time, BOTH backends) delivers only a vector `return` that stands as a statement into the caller's buffer again, where a `return` inside an expression — a bind's value (`h = { if c { return []; } … }`, `h = x ?? return []`), a call's or a tuple's operand — is delivered the same way: the first bisect step for a vector store left unfreed by an early return from inside an expression.  **`LOFT_NO_LIFT_CALL_VIEW=1`** (`@FR-B-View`, default-ON, scope pass, BOTH backends) leaves a local bound from a declared view of a call's result (`json_parse(t).field("a")`, a `-> T[self]` native) typed an owner, beside the lifted temporary that holds the call's answer: the first bisect step for a store freed twice at such a bind.  **`LOFT_NO_ARGUMENT_CLOSURE_CONFINED=1`** (`@FR-L-CapOwn`, default-ON, scope pass, BOTH backends) lets a closure built as a call's argument inside a loop adopt what it captured, where it otherwise borrows (the callee only calls it, so its record ends with the statement): the first bisect step for a captured vector or record freed twice in a loop that passes a lambda.  **`LOFT_NO_RELAY_CAPTURE_BORROW=1`** (`@FR-L-CapOwn`, default-ON, scope pass, BOTH backends) lets a record that a nested lambda builds adopt a capture its enclosing lambda relays out of its own closure (asking the variable a write through the capture leaves behind, which the enclosing lambda never binds), where it otherwise borrows: the first bisect step for a captured store freed twice when a lambda that writes its capture builds an inner lambda over it. A scalar's `__cell_` capture asks the same (guard: `loft-suite/rules/closures/L-CapOwn/a-closure-nested-in-a-closure-borrows-the-scalar-cell-it-relays.loft`), and so does a closure the lambda writes into a fn field, whose record the field's other writers share (guard: `loft-suite/rules/closures/L-CapOwn/3049-a-field-closure-borrows-what-its-lambda-relays-whoever-else-writes-the-field.loft`).  **`LOFT_NO_LAMBDA_CLOSURE_PARENT=1`** (`@FR-L-CapWrite`, default-ON, parse time, BOTH backends) treats a lambda's body as no parent of the closures built in it again: its locals a nested closure writes are not boxed in cells on pass 2, and the end-of-body steps that settle its closures' storage (and refuse two closures writing one scalar) do not run — the first bisect step for a lambda whose nested closures answer differently from the same lines in a function (guard: `loft-suite/rules/closures/L-CapWrite/a-lambdas-own-scalar-a-closure-nested-in-it-writes-is-a-cell.loft`).  **`LOFT_NO_OWN_CAPTURE_COUNT=1`** (`@FR-L-CapWrite`, default-ON, parse time, BOTH backends) counts the closures over a written scalar by the record a fn field's closures share again, so two counters over a variable each, kept in one struct type, are refused as two closures over each: the first bisect step for a @C74 refusal that names a variable no two closures capture (guard: `loft-suite/rules/closures/L-CapWrite/two-counters-kept-in-one-struct-type-are-two-closures-over-a-variable-each.loft`).  **`LOFT_NO_EXCLUSIVE_CAPTURERS=1`** (`@FR-L-CapOne`, default-ON, parse time, BOTH backends) refuses two closures over a written scalar however they are built, where closures that cannot both be built on one run are otherwise admitted (guard: `loft-suite/rules/closures/L-CapWrite/closures-that-cannot-both-be-built-may-write-one-scalar.loft`).  **`LOFT_NO_KEPT_PARAM_FIELD=1`** (`@FR-L-Escape`, default-ON, parse time, BOTH backends) refuses a fn parameter written into a field that can hold a closure, where it otherwise keeps the function's number as a named function does (guard: `loft-suite/rules/closures/L-Escape/a-function-parameter-kept-in-a-field-compiles-whatever-the-callers-build.loft`).  **`LOFT_NO_ARM_VARIANT_PROOF=1`** (`@FR-N-Guard`, default-ON, parse time, BOTH backends) leaves a match arm's subject unproven, so a field only the arm's variants declare is read through the tag guard and warns: the first bisect step for a wrong field read inside a match arm (guard: `loft-suite/rules/types/N-Guard/a-match-arm-proves-its-subject-holds-the-variants-its-patterns-name.loft`).  **`LOFT_NO_PLACE_PROOF_END=1`** (`@FR-N-Guard`, default-ON, parse time, BOTH backends) ends a proof only at a write to the name it was made for, where a write by any other name of the place — a `&` link to it, the name a link names, a second `&` parameter of the same type — otherwise ends it too: the first bisect step for a narrowing warning that appeared after a write through a link, or one that is missing (guard: `loft-suite/rules/types/N-Guard/a-write-by-any-name-of-the-place-ends-the-proof.loft`).  **`LOFT_NO_PAR_INPUT_WRITE=1`** (`@FR-C-ParInput`, default-ON, parse time, BOTH backends) admits a `par` body that writes the source or a context argument its workers read again, which then answers as `(C-Par)` runs it — every worker before the body — and not as the sequential loop: the first bisect step for a `par` loop refused where it was accepted before (guard: `loft-suite/rules/concurrency/C-ParInput/a-par-body-writes-nothing-its-workers-read.loft`).  **`LOFT_NO_STACK_KIND_CELLS=1`** (`@FR-L-CapWrite`, default-ON, parse time, BOTH backends) leaves a tuple a closure writes as the closure's own copy, where it otherwise takes a cell as a scalar does: the first bisect step for a tuple capture that answers differently inside and outside its closure (guard: `loft-suite/rules/closures/L-CapWrite/a-tuple-a-closure-writes-is-a-link-to-the-outer-variable.loft`).  **`LOFT_NO_STOPPED_FRAME_CASCADE=1`** (`@FR-G-Hold`, `@FR-L-CapOwn`, default-ON, run time and the C writer, BOTH backends) releases a generator frame stopped before its end by the locals' ownership flags again, freeing each one's store plainly: the frame then releases what its body's own end releases — the locals that end frees, each after the drop routine the body runs on it (`gen_facts::stopped_cascade`, a closure record's cascade releasing what it adopted, a value's `operator drop`), and only where the local's scope holds every yield.  The first bisect step for a store left allocated, or a hook run twice or never, when a consumer stops a generator early (guards: `loft-suite/rules/closures/L-CapOwn/a-generator-stopped-before-its-end-releases-what-its-closures-adopted.loft`, `loft-suite/rules/coroutines/G-Hold/a-generator-stopped-before-its-end-releases-each-heap-local-its-end-releases-once.loft`).  **`LOFT_NO_ARGUMENT_BUILD_SHARE=1`** (`@FR-L-CapKeep`, default-ON, scope pass, BOTH backends) leaves a fn-ref set from a call whose argument builds a closure (`g = pass(fn(x) {…})`) out of the store-identity release that `g = pass(f)` takes, so the record the argument built and the fn-ref the callee hands back both release it: the first bisect step for a closure record freed twice where a callee returns the lambda it was given.  **`LOFT_NO_BRANCH_JOIN_SHARE=1`** (`@FR-L-CapKeep`, default-ON, scope pass, BOTH backends) leaves a fn-ref set from a value branch (`pick = if c { fwd } else { inner }`, a `match`, a nested branch) out of the store-identity release that `pick = fwd` takes, so the branch's binding and the arm it read both release the record: the first bisect step for a closure record freed twice where a branch chose an existing fn-ref (loft#2923).  **`LOFT_NO_CAPTURE_STORE_CLOSURE=1`** (`@FR-L-CapHeap`, default-ON, scope pass, BOTH backends) compares an arm of a join a closure record captured against the captured fn-ref ITSELF instead of its closure half (`OpFnRefClosure`), the store it holds: the C backend then refuses the program ("a reference expected, a Fn found") and the interpreter reads the fn-ref as a store (loft#2925).  **`LOFT_NO_RETURNED_CLOSURE_CONFINED=1`** (`@FR-L-CapOwn`, default-ON, scope pass, BOTH backends) reads a fn-ref, or a closure built in the argument, that a loop pass hands to a callee returning it to a holder of the pass (`g = pass(f)`) as a value read, so its record adopts what it captured from outside the loop where it otherwise borrows: the first bisect step for a captured store freed twice in a loop that passes a lambda through a callee that hands it back. <!-- doc-lint: ok -->

**`LOFT_NO_CLOSURE_OUTLIVES=1`** (`@FR-G-Call`, default-ON, scope pass, BOTH backends) leaves the
closure a generator call reads with the name it was called through, where it otherwise waits in a
local of the handle's block when that name is bound again, or moves into the frame when the
handle leaves (`src/scopes/called_closures.rs`): the first bisect step for a generator that
answers garbage, or a closure freed twice, after its fn local was rebound or ended.
**`LOFT_NO_STOP_FN_LOCALS=1`** (`@FR-G-Hold`, default-ON, run time and the C writer, BOTH
backends) leaves the closures a stopped generator's fn locals hold allocated
(`gen_facts::stopped_fn_locals`): the first bisect step for a closure freed twice when a consumer
stops a generator early.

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

**`LOFT_NO_SELF_UPDATE_REFILL=1`** (`@FR-H-Drop`, `(H-Spent)`, default-ON, the scope pass, BOTH backends) treats a
self-update (`r = Res { uses: r.uses + 1, ..r }`, built apart because it reads `r`) as moving `r` away for good: the hook
runs on the record still in use, and never at `r`'s scope end.  The cure is `scopes::handoff::value_moves_its_target`;
the records report `store-copied-lease`; guard `H-Drop/a-self-update-runs-its-hook-once-on-the-record-it-ends-with.loft`.
**`LOFT_NO_REFILL_PER_PATH=1`** (same rule and pass) lets a move stop a local's release on every path although the local
gets a new value in an arm, a block or a loop: the hook of that value never runs.  The cure is
`scopes::handoff::refilled_deeper`, the report is the same, and the guard is `H-Spent/3605-….loft`.

**`LOFT_NO_VIEW_RETURN_COPY=1`** (`@FR-F-Ret`, `@FR-B-Copy`, default-ON, generic instantiation,
BOTH backends) reads a whole record bind in a generic instance (`q = g`) as a view when the
instance returns a collection, and hands a returned projection up uncopied: `q.a` is answered as
a view of the record the instance frees, and `g.a` beside a minted path as an owned answer the
caller frees again.  The cure is `ViewWalk::binds_record` and
`Parser::owned_return_views`: a record bind copies, and an owned collection return copies every
leaf that projects a store into its one `__ret_copy`.  The records report it as use after end
and a second free; guard
`loft-suite/rules/calls/F-Ret/a-generic-returning-a-field-of-its-own-record-hands-up-a-copy.loft`.

**`LOFT_NO_PAR_EXIT_DROP=1`** (`@FR-C-Par`, `@FR-O-Complete`, default-ON, the scope pass, BOTH
backends) drops a `par` loop's results past its last row alone, so a `return`, a `?? return` or
a break of a loop around it leaves them standing: an outer `par` loop then reads the wrong rows,
and records and vectors leak.  The cure is `Scopes::par_rows`: the loop's `par_len` owns the
results, and every sweep that ends it drops them.  The records report a leak ("the results of a
`par` loop standing"); guard `loft-suite/rules/concurrency/C-Par/3054-…`.

**`LOFT_NO_ARM_BODY=1`** (`@FR-C-Arms`, `@FR-O-Complete`, default-ON, the scope pass, BOTH
backends) leaves the arms of a `parallel { }` block in the body around them, which the sweeps
that place releases and hooks do not walk: what an arm makes is never released, no
`operator drop` runs in it, and two arms that use one name share a slot.  The cure is
`arm_bodies::arms_apart`: before any pass of the scope pass an arm becomes a function of its own,
called with the enclosing locals it reads.  The records report a leak ("what an arm of a
`parallel` block makes has no release"); guards `loft-suite/rules/concurrency/C-Arms/3213-…`,
`3214-…`, `3215-…` and `C-Par/3211-…`.

**`LOFT_NO_PAR_PACK=1`** (`@FR-C-Adopt`, default-ON, at lowering, BOTH backends) hands over a store
per row of a `par` loop whose worker answers a record or a vector, so a loop of more rows than the
store table has numbers stops.  The cure is `variants::par_packed_type`: each worker packs its rows
into one store; guard `loft-suite/rules/concurrency/C-Adopt/3048-…`.

**`LOFT_NO_PAR_ROW_HOOK=1`** (`@FR-H-Drop`, `@FR-C-Det`, default-ON, the scope pass, BOTH backends)
runs no `operator drop` for the rows of a `par` loop.  The cure is `Scopes::hooked_par_rows`: a
round's end runs the hook of its row, as the end of an ordinary loop's body does for the local
`r = worker(x)`, and where the loop ends `Scopes::par_unreached` runs those of the rows no round
reached.  The store itself stays the queue's, so no store leaks with the switch on; the records
report the lost hook of each row the body only reads (`Run::par_rows_unhooked`).  Guard
`loft-suite/rules/heap/H-Drop/3053-…`.

**A value-struct parameter is the argument's value (@C198, `@FR-F-ParamValue`, BOTH backends):**
the parser gives each plain value-struct parameter (`self` and `V?` included) a shadow `__tp_<n>`
seeded with a copy; `opt::param_value_copy` drops the copy where no call can write a store and
the shadow is only read.  **`LOFT_NO_PARAM_VALUE_COPY=1`** (both runners and loft-in-loft) makes
no shadow: a callee's write lands in the caller's value.  **`LOFT_KEEP_PARAM_VALUE_COPY=1`** keeps
every copy; **`LOFT_TRACE_PARAM_VALUE_COPY=1`** prints each function's verdict and why.
Guards `loft-suite/rules/calls/F-ParamValue/`.  A value-struct capture no closure writes is copied
at the build only where a write can follow it (`@FR-L-CapScalar`, `rules/closures/L-CapScalar/`):
**`LOFT_NO_VALUE_CAPTURE_COPY=1`** shares every one, **`LOFT_NO_VALUE_CAPTURE_SHARE=1`** copies all.
A struct-enum capture is shared as a struct is (`@FR-L-CapHeap`,
`rules/closures/L-CapHeap/a-captured-struct-enum-is-shared-as-a-struct-is.loft`):
**`LOFT_NO_ENUM_CAPTURE_SHARE=1`** copies it into the record at the build instead.

## Lowering: adopting and minting call buffers

The switches over a call's result buffer — minted, adopted, handed back — are in
[BOTH_BACKEND_BUFFER_SWITCHES.md](BOTH_BACKEND_BUFFER_SWITCHES.md).

## Lowering: slices

The switches over a slice and a vector result's delivery are in
[BOTH_BACKEND_SLICE_SWITCHES.md](BOTH_BACKEND_SLICE_SWITCHES.md).

## Lowering: store guards with one answer

The switches over a run-time store guard a pass proves has one answer are in
[BOTH_BACKEND_GUARD_SWITCHES.md](BOTH_BACKEND_GUARD_SWITCHES.md).

## Layout: out-of-line fields

The switches of a field stored out of line, a child record (@C159, `@FR-L-OutOfLine`):
[BOTH_BACKEND_LAYOUT_SWITCHES.md](BOTH_BACKEND_LAYOUT_SWITCHES.md).
## Lowering: `??` chains and nested literals

The switches over a `??` chain — its grouping, its subject and arm temps, a default copied into
the local it binds — and over nested literals are in
[BOTH_BACKEND_COALESCE_SWITCHES.md](BOTH_BACKEND_COALESCE_SWITCHES.md).

## Closures and captures

Which switch turns off a rewrite of a closure's captures — the scope a lambda sees, a closure
built in a loop, a record's owner slots and their release, a parameter handed to a record — is in
[BOTH_BACKEND_CLOSURE_SWITCHES.md](BOTH_BACKEND_CLOSURE_SWITCHES.md).

## Lowering: a write through a shared name

The switches of a write to a name that stands for a place — a concatenation into a `&vector`,
a compound write, `=` on a parameter — and of the order a write reduces its place against its
right side: [BOTH_BACKEND_PLACE_SWITCHES.md](BOTH_BACKEND_PLACE_SWITCHES.md).

## Operators

What an operator form reaches on a type, which types meet a bound, which reads log no fault:
[BOTH_BACKEND_OPERATOR_SWITCHES.md](BOTH_BACKEND_OPERATOR_SWITCHES.md).

## Walks

Which walks the walk table registers, and how each walk it leaves out follows the moves that
reach it — `LOFT_NO_WALK_PLAIN`, the apart measures, the holder form, the fix-ups — is in
[BOTH_BACKEND_WALK_SWITCHES.md](BOTH_BACKEND_WALK_SWITCHES.md).

## Runtime policies

The runtime switches — repeat fills and self-appends, keyed collections, store claims and
clears, the free tree — and the test ledger (`LOFT_LEDGER`) are in
[BOTH_BACKEND_RUNTIME_SWITCHES.md](BOTH_BACKEND_RUNTIME_SWITCHES.md).

## Parse order: the header sweep

Pass 1 reads a program in two walks (`@FR-F-Order`, `src/parser/header_sweep.rs`): the header
sweep declares every item of every file the program reaches and steps over each function body,
and the body sweep reads each body into the definition the header sweep made.  The standard
library is read in one walk.  **`LOFT_NO_HEADER_SWEEP=1`** reads every file in one walk, items in
file order, on both the Rust side and loft in loft: a program that answers differently with it
answers differently by the order its items are declared in.  Guards
`loft-suite/rules/calls/F-Order/` (each shape in both orders, and a `use` cycle entered from
either file).
