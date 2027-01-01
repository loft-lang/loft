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

**`LOFT_NO_CONST=<list>`** (`@FR-Const-Value`, `@FR-Const-Bind`, parse time, BOTH backends) is for
MEASURING: what does a program need its `const` for, the answer, the speed, or neither?  `<list>` is
a text file with one source file on a line, from the list's own directory (an empty line and one
that starts with `#` name none).  In those files the word is read and taken as not written, on a
parameter, a local, a field, a type inside `fn(const T)` and a return type; the sources stay as they
are.  A constant at the top of a file is the same definition with and without the word, and stays.
It changes what a program may WRITE (a write through a `const` parameter is allowed there), so
nobody ships a build made with it.  A file outside the list may change as well, where it calls a
function of a listed one.  A list that does not read, or that names a file that is not there, stops
the run; the files it names are part of every cache key (`const_off::signature`).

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
copied or freed.  The same holds for a record or a struct-enum that is a parameter, a local of
the function, or what a call answered out of an argument (`t = f(a)`), decided after every body
is settled (`src/copy_view/held_by_another.rs`).  It is the first bisect step for a record local that reads a value its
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

The switches over a branch, a local and a counted loop are in
[BOTH_BACKEND_LOCAL_SWITCHES.md](BOTH_BACKEND_LOCAL_SWITCHES.md).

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
