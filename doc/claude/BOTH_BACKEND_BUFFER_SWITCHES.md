<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend switches: adopting and minting call buffers

The switches that turn off how a call's result buffer is minted, adopted and handed back, on
the interpreter and `--native` alike.  The conventions every entry follows — the switch as the
first bisect step, the falsifiers that apply, why agreement between the backends proves
nothing here — are in [BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md), which holds the
other lowering switches.

**`LOFT_NO_NULLABLE_RETBUF=1`** (`@FR-N-Road`, default-ON, parse time,
BOTH backends) takes the caller-allocated `__retbuf` away from a `-> τ?` return again — with
it on, a nullable collection, record or record enum takes the buffer its dense twin takes, and
its caller binds the result through the dense arm (`use_analysis::first_bind_shape`).  It is the
first bisect step for a wrong value, leak or use-after-free that appears only in the `τ?`
spelling of a function.  `LOFT_TRACE_RETPROMO=1` names each return promotion and its verdict;
`LOFT_STRICT_STORES=1` is the falsifier, since every value is right whether or not the delivery
was.  The pairs `scripts/nullable_road.py` measures are the coverage.

**`LOFT_NO_NULLABLE_INPLACE=1`** (`@FR-N-Road`, default-ON, parse time, BOTH backends) builds
a struct literal bound to a NULLABLE local (`x: S? = S { … }`, or an inferred local a later
`= null` widened) on a work reference again — with it on, the literal is built in the local
itself, as its dense twin's is, and the local owns the store.  It is the first bisect step
for a leak or a wrong value that appears only where a `τ?` local is bound from a literal.
`LOFT_STRICT_STORES=1` is the falsifier.

**`LOFT_NO_DEMOTE=1`** (`@FR-R-Demote`, default-ON, parse time, BOTH backends) copies the old
record into the field again where `h = T { …, f: h }` or `o.g = T { …, f: o.g }` moves it there
— the first bisect step for a wrong value or a leak in a list or tree built one node at a time.
**`LOFT_NO_VARIANT_INPLACE=1`** (`@FR-R-InPlaceLiteral`'s variant clause) builds a variant
literal rebinding an enum local or a return buffer on a work reference again, and so also
turns off `(R-Demote)`'s variant clause: the next bisect step for an enum list or tree.

Five switches turn off how a call's argument is named for the copy-or-adopt of its answer
(`@FR-H-Free`, `@FR-H-FreeTwice`, `@FR-O-Proxy`, scope pass, BOTH backends; the guards are
`heap/H-Free/a-call-frees-the-record-it-made-for-an-argument-however-it-was-built`,
`heap/H-FreeTwice/2638-…`, `heap/H-RefHome/2916-…` and `ownership/O-Proxy/2918-…`).
**`LOFT_NO_ORACLE_BORROW_LIFT=1`** names an argument the bracket cannot name only where the
callee's return DEPS show a borrow, not where the oracle alone reads one (`Join(base=?)`, a
recursive join): the argument stays unnamed, the bracket's set reads incomplete, and the record
the callee made leaks once per call.  **`LOFT_NO_LINK_ARG_LIFT=1`** leaves a
stored `reference<T>` read (`f(g.b, …)`) unbound: the answer is compared with `g`'s store
instead of the linked one, so a record of the linked store is adopted and freed twice, and where
no compare is made the record the callee made leaks.  **`LOFT_NO_RETBUF_ARG_LIFT=1`** leaves a call result delivered into
the caller's buffer (`first(none())`) unnamed: the copy of the answer loses its source-free and
the record the callee made leaks.  **`LOFT_NO_JOIN_ARG_LIFT=1`** leaves a `??`
argument whose default the caller builds in a buffer unbound: an answer that is that default is
adopted and freed again by the buffer.  **`LOFT_NO_SET_PREAMBLE_HOIST=1`** binds a
call whose literal arguments were hoisted through its preamble (`o = { INSERT …; f(…) }`) instead
of as the call: the bind adopts, and a second argument the callee answers is freed twice.  The
hoist is reached only under `LOFT_NO_DELIVERED_FIRST_ADOPT=1`: a call no argument is
delivered through is flattened by the bind itself (`scan_set`), and one that delivers adopts.  The
2638 cell's double free (`s2_join`, which answers its second argument on an early `return`) is
re-created by `LOFT_NO_DELIVERED_EVERY_RETURN=1` instead, which reads that callee as delivering.

**`LOFT_NO_VALUE_PARAM_DECLINE=1`** (`@FR-R-ValueRecord`, both value-record passes, BOTH backends)
admits a function whose record answer names a parameter into the tuple rewrite again (a value
struct in the IR pass, any plain record in `opt::value_records`, `o ?? s` included): its body's
copy of that parameter then has no owner and leaks once per call
(`rewrites/R-ValueRecord/2641-…`, `…/2646-…`).

**`LOFT_NO_NCC_LOCAL_ARM_WITNESS=1`** (`@FR-H-Free`, scope pass, BOTH backends) declines the
lift of an inline keyed `??` whose borrowed arm is one variable or a projection of it
(`ch(maybe(c) ?? d)`, `?? o.m`): the store the call answered on a present pass is then owned by
nothing (`heap/H-Free/2643-…`).

**`LOFT_NO_VIEW_TAIL_BIND=1`** (`@FR-F-Ret`, parse time, BOTH backends) answers an element read
of a local vector (`vv[k]`), or a vector member of a record no variable names (`f(i)!.w`), out of
a `vector<T>?` function raw again: a view into a store the frame frees before the caller reads it
(`calls/F-Ret/2644-…`, `…/3077-…`).

**`LOFT_NO_RECORD_TAIL_DELIVERY=1`** (`@FR-F-Ret`, parse time, BOTH backends) answers a record local
at the tail, with two or more child records, in its own store again where an earlier `return`
answered through the buffer: that store leaks once per call (`calls/F-Ret/3072-…`).

**`LOFT_NO_BLOCK_TAIL_DELIVERY=1`** (`@FR-F-Ret`, parse time, BOTH backends) answers a list that may
be absent raw again where it stands in a block of its own at the tail (`{ { …; v } }`): the block's
local keeps its store and one list leaks per call (`calls/F-Ret/a-list-that-may-be-absent-…`).

**`LOFT_NO_DEFAULT_AWAITS_BUFFER=1`** (`@FR-F-Ret`, parse time, BOTH backends) lets the function a
default became grow its buffer out of a local that may not be renamed (`{ v = if c { [7] } else
{ [8] }; v }`): the bind drops the caller's list for the arm's, one leaked per construction
(`calls/F-Default-Field/a-list-fields-default-…`).

**`LOFT_NO_APPENDED_RECORD_BUFFER=1`** (`@FR-O-Buffer`, parse time, BOTH backends) reads two
elements written into a list of a record local as a second value of that local again: answered from
an arm of the tail's `if`, the record is copied and the local's own leaks once per call
(`heap/H-FreeAll/3500-…`).

**`LOFT_NO_REBOUND_PART_COPY=1`** (`@FR-B-Copy`, parse time, BOTH backends) binds a local that has a
record of its own to a part of a call's answer (`keep = made(i).h!`) as the view it is again: its first
record leaks, and a function answering the local releases the answer twice
(`heap/H-FreeAll/3499-…`).

**`LOFT_NO_DISCHARGED_LITERAL_MOVE=1`** (`@FR-H-Move`, scope pass, BOTH backends) leaves the buffer of
a record written out behind `!` or `?? return`, by itself or as the argument a call hands back, naming the
store the bound local took: both release it (`heap/H-FreeTwice/3525-…`, `heap/H-FreeTwice/3589-…`).

**`LOFT_NO_TEMP_PART_COPY=1`** (`@FR-O-Move`, parse time, BOTH backends) answers what a call with
no loft body reads out of a temporary (`json_parse(raw).item(1)`) as the view it is again: the
frame frees the temporary and the caller frees the same store (`ownership/O-Move/3071-…`).

**`LOFT_NO_REBOUND_ARG_TEXT_COPY=1`** (`@FR-F-Ret`, the text-return oracle, BOTH backends) reads a
text taken from a parameter the body rebound (`v = o; v[0]`) as the argument's again: the
function gets no text buffer and answers a view into the copy it frees
(`calls/F-Ret/2645-…`).

**`LOFT_NO_NCC_CHAIN_FLAT=1`** (`@FR-H-FreeTwice`, scope pass, BOTH backends) reads a nested `??`
as one owned arm of the lift again: `ch(f() ?? g() ?? d)` then frees `d`, which the frame frees
again at exit (`heap/H-FreeTwice/2647-…`).

**`LOFT_NO_NCC_MULTI_WITNESS=1`** (`@FR-H-Free`, scope pass, BOTH backends) declines the lift of an
inline keyed `??` chain through two different variables (`ch(f() ?? dn ?? d)`), as it did when the
lift compared with one variable only: the store the call answered then leaks
(`heap/H-Free/2648-…`).

**`LOFT_NO_NCC_SUBJECT_ROOT=1`** (`@FR-H-Free`, scope pass, BOTH backends) declines the lift of an
inline keyed `??` chain whose middle arm is a field (`ch(f() ?? ob.m ?? d)`, a `for` over it): the
store the call answered then leaks (`heap/H-Free/2649-…`).

**`LOFT_NO_NCC_ARM_OWNER_BASE=1`** (`@FR-H-FreeTwice`, scope pass, BOTH backends) reads a `??`
default the parser gave its own buffer (`join-arm-owner`) as a store the lift owns: where it is
taken (`for r in on.m ?? mk(2)` with `on.m` absent) the lift frees it and the buffer frees it
again (`heap/H-Free/2650-…`).

**`LOFT_NO_STRUCT_LITERAL_ABSORB=1`** (`@FR-B-Scope`, scope pass, BOTH backends) moves a hoisted
literal's argument-block locals to the enclosing scope only for a vector literal: a struct
literal's vector field then leaves its element records at a scope no emitted code opens, which
the store records read as `out-of-scope`.

**`LOFT_NO_SPLIT_JOIN_STATEMENT_SCOPE=1`** (`@FR-B-Scope`, scope pass, BOTH backends) records a
join that starts a new binding of an ended name (`{ x = … } x = if c { lit } else { p }`) for the
rescan's per-arm rewrite again: the rescan reads the written-out arms as the author's own
`if c { x = a } else { x = b }`, splits the name inside each arm, and the read after the
statement finds the arm's released store — null on the interpreter, a crash natively
(`binding/B-Scope/2687-…`).

**`LOFT_NO_RESERVED_FIRST_LIFT=1`** (`@FR-B-Copy`, scope pass, BOTH backends) reads a record
local's first bind from a value branch as a reassignment again when a dependent's bind reserved
its slot first (a `??` on one of its fields, `t = if c { h.node } else { h.alt }; …; t.next ??
d`): the bind is written out per arm, each projection arm binds a view, and a write into the
chosen place after the bind is read back through `t` (`binding/B-Copy/2910-…`).

**`LOFT_RESERVED_LIFT_EVERY_ARM=1`** (`@FR-H-FreeTwice`, scope pass, BOTH backends) keeps such a
bind in its value form where no arm is a view too (`one = if c { S {…} } else { mk() }` in a loop,
with `out = first(out, one)` after it): `one` takes the literal arm's work store, the next pass
releases it as the displaced record and the exit releases it again (`heap/H-FreeTwice/a-local-bound-…`).

**`LOFT_NO_HANDLE_RETAIN=1`** (`(G-Hold)`, default-ON, scope pass, BOTH backends) takes no
hold for a generator handle a second holder takes while its source keeps one
(`scopes::handles::retain_shared_handles`, `OpCoroutineRetain`): the second holder's free
releases the source's frame.  The store records read that free as the caller's store
released (`wrong-end`; a `match` over an iterator parameter, `tests/scripts/35p-…`), and a
local bound from another local (`held = g`) as the frame released twice or read after its
release (`re-free`, `use-after-end`; suite `G-Hold/2748-…`).
**`LOFT_NO_INLINE_GEN_LIFT=1`** (`@FR-G-Hold`, default-ON, scope pass, BOTH backends) leaves an
inline generator or cursor handle argument (`step(gen())`, `step(held().v as iterator<T>)`, or a
tuple member `(gen(), 1)`) unlifted in `scopes::args::scan_args`, so an unexhausted coroutine
frame and the stores its `frame_holds` retain leak past the call (`unfreed` in the store records).

**`LOFT_NO_CAPREBIND_MINT=1`** (`@FR-L-CapRebind`, default-ON, parse time and scope pass, BOTH
backends) lets a rebind of a captured vector local that reads the local itself (`a = a + [3]`,
`a = a[0..1]`) work in the local's store again, and drops the detach that keeps a loop pass's
closure record on the store it was built with (`scopes::rebound_captures`, records confined to
the pass).  The closure then reads the new value.  The first bisect step for a closure that sees
its local's later rebind; `LOFT_STRICT_STORES=1` and the leak gate are the falsifiers, since an
escaping closure then reads a freed store.  **`LOFT_NO_READ_REBUILD_LET_GO=1`** (`@FR-E-Asgn`,
scope pass) leaves the store of a new record literal with the work record it was built in
(`x = P { k: f(fn… x.k …) }`): in a loop the lambda reads an emptied record from the second pass
on, and an enum is released twice.
**`LOFT_NO_CAPREBIND_KEEP=1`** lets the last-use pass free a store a captured
local was bound to at its last read here (`scopes::last_use`), while the closure record still
reads it: a use after free the next allocation exposes (`--native-c` under
`LOFT_STRICT_STORES=1` names it; the interpreter under `LOFT_POISON=1` reads a corrupt
reference).  The store records report it (`LOFT_LIFETIME_CHECK`, the L-CapRebind cell).  Four switches bring back
a re-free at a scope's end (`@FR-H-FreeTwice`, scope pass; `LOFT_DOUBLE_FREE` counts it): a fn-ref
freeing the local record it was built over (**`LOFT_NO_FNREF_STAND_DOWN=1`**), a record a
capturing record's cascade adopts (**`LOFT_NO_CAPTURED_RECORD_STAND_DOWN=1`**, or
**`LOFT_NO_CAPTURED_STAND_DOWN_ORDER=1`** to place each hand-over at the outer record's hook
instead of innermost-first ahead of the captured record's release), and a captured
vector local beside its `__vdb_N` backing (**`LOFT_NO_CAPTURED_VIEW_STAND_DOWN=1`**).

**Adopt at first bind (@PLN164 B1, `@FR-O-Move`, default-ON, both backends, parse time):**
a plain local first-bound from a callee that returns the local it promoted onto its buffer
(`fn mk() -> P { o = P { … }; …; o }`) adopts the store the callee minted — one mint and one
free per call where there were two mints, a deep copy and two frees — paired with the call's
buffer for an identity-guarded free exactly as a literal-returning callee's result is.  The
buffer stays null on purpose: pooled at function entry it is freed by the interpreter's
rebind of the promoted local (plan 51 cluster 3's shape; native guards that free with
`_rb_w_`), which is the plan's B1b.  **`LOFT_NO_ADOPT_FIRST_BIND=1`** restores the copy and
is the first bisect step for a leak, a double free or a wrong field out of a local bound
from such a callee; `LOFT_STRICT_STORES=1` and `LOFT_POISON=1` are the falsifiers.
A call through a function value whose one function is known adopts as the direct call does: both
dispatchers hand it a null record buffer, so it mints its answer.  **`LOFT_NO_FN_VALUE_ADOPTS=1`**
copies that answer and releases the original, and a stored reference the answer holds into itself
then names the released record (`@FR-H-RefHome`).

**Reuse the adopting call's buffer (@PLN164 B1b, `@FR-O-Buffer`, default-ON, both backends,
scopes pass):** the record-buffer pool now takes those buffers too, so such a callee is handed
the CALLER's store after the first call and fills it — one store per call site per activation
instead of one per call (the parse row's `Mark` class).  A callee's promoted buffer local then
holds either the caller's store or one it minted, so the scope pass snapshots the store handed
in (`__rbw_<buf> = OpRefAlias(buf)`) and every free of that local declines on it; and a local
first bound inside an `if` (whose pre-init makes the bind a rebind) adopts at that bind
(`Variable::deferred_first_bind`).  **`LOFT_NO_ADOPT_BUFFER_REUSE=1`** keeps those buffers
null again (its snapshot stays: a rebind frees what it displaces through it) — the first bisect step for a use-after-free or a wrong
field out of a callee that rebinds or returns past a local it promoted onto its buffer.
`LOFT_TRACE_POOL=1` names the gate that keeps each witnessed buffer out of the pool.

**Detach a literal buffer its owner took (`@FR-O-Owner`, default-ON, both backends, after
the scope pass):** a collection literal or copy is built in a `__vdb_N` buffer and handed to
its local through the buffer's field.  Where that local is an OWNER that releases the store
itself (a value branch whose other arm mints, `r = if c { m(0) } else { cp }`), the buffer is
set to the null sentinel after its last use in the block, so its next mint is fresh and its
exit free a no-op.  **`LOFT_NO_BUFFER_DETACH=1`** keeps the buffer naming the store; it is the
first bisect step for a store released twice, or cleared under another owner, out of a
branch's literal arm.  The store timeline (`LOFT_STORES=timeline`, more frees than
allocations) and `LOFT_STRICT_STORES=1` are the falsifiers.

**A displaced free asks the container its new value is read from (`@FR-O-Owner`, default-ON,
the interpreter's pre-`Set` free):** where an owning local is bound to a projection, the free of
the store it held spares the container's own.  **`LOFT_NO_DISPLACED_WITNESS=1`** makes the free
unconditional; it is the first bisect step for a leak or a use after free at such a local.
No program is known that needs it: the local it was written for owns a copy now.
The search, so that a removal can be judged without repeating it: `loft introspect` with the
switch on and off, `LOFT_NO_BUFFER_DETACH=1` set, over the suite's rules and attic and
`tests/scripts` (4149 programs, without the expected refusals and the `#native` ones; `lib/`
not read) differs in 35, and `LOFT_STRICT_STORES=1 loft --interpret` reports no use after free
in any of them with either or both defences off.  In the three whose bytecode was read, the
local takes a copy into a fresh store.  Of 43 shapes written for it, five carry the witness and
none needs it.  Two of them, and `tests/scripts/1523-…`, do report on a build whose
releases still read a rebuilt store, so the method finds the defect where it is.

**A reduction loop as one kernel call (@PLN180 § Kernels, `@FR-R-BoundedNest`'s reduction
clause, default-ON, both backends, scope pass):** `acc = acc + v[i]` over `0..v.len()` of an
integer vector — the stdlib `sum` over integers — is one call of the loop kernel
`vector_sum_int`, so the interpreter runs the whole sum in Rust instead of dispatching every
element.  **`LOFT_NO_LOOP_KERNELS=1`** keeps every loop a loop; it is the first bisect step
for a wrong sum on either backend.  `LOFT_HOIST_VERIFY=1` re-checks each plain block the
kernel admits against the checked add.

**A small record returned as a tuple (@PLN180, `@FR-R-ValueRecord`, default-ON, both
backends, at the top of `byte_code_from`, `src/value_record.rs`):** a function returning a
small record of scalars (flat, or with inline sub-records) from object literals returns a tuple
in schema order, and its callers' locals carry it (`@FR-R-ValueLocal`): a field read is a
`TupleGet`, a field write a `TuplePut`, and the local may be handed to a tuple parameter,
copied into a place field by field, or forwarded.  A site that owes a record — an argument a
record parameter takes among them — calls a TWIN that keeps it and runs what it ran before; it
declines the function nowhere else.  A return buffer followed by hidden work buffers is dropped
at its index.  The interpreter claims no store per call.  A program parsed against again (the
REPL, the debugger, live reload, a host calling by name, the live tier — plain `--native`)
keeps records (`Data::open_world`); `--ship` and `--interpret` run the pass.
**`LOFT_NO_IR_VALUE_RECORD=1`** restores the record form, leaving the case to `--native`'s own
rewrite (`LOFT_NO_VALUE_RECORD`); it is the first bisect step for a wrong field out of a
small-record call.  **`LOFT_NO_VR_TWIN_SITES=1`** makes a record-consuming site decline the
function again (the writers' gate); the second step.  **`LOFT_TRACE_IR_VALUEREC=1`** names each
carrier the pass declines and why.  The analysis (`opt::value_records`) skips, each round, a
caller with nothing to decline, and remembers a caller's value locals while the verdicts its
body reads are unchanged.  **`LOFT_NO_VR_SKIP=1`** walks every caller each round; the compiled
program is the same, so it is the control half of an A/B on compile time, never a bisect step.

**A scalar leaf's call is its body (`@FR-R-InlineLeaf`, default-ON, both backends, at the
top of `byte_code_from` after the value records):** a call of a function whose parameters,
locals and result are scalars and whose body is operators over them is replaced by that body
over fresh locals, literal and plain-variable arguments read in place.  Inside the inlined
body three reductions follow: a redundant all-ones mask and a provably non-null `??` go
(`@FR-R-MaskRange`), the last temporary moves into its one read (`@FR-R-SingleUse`), and a
power-of-two scale folds into a literal divisor (`@FR-R-ScaleFold`).  A program parsed against
again keeps the calls (`Data::open_world`), except the native live tier's lambda literals
(`Data::inline_open_lambdas`; **`LOFT_NO_INLINE_OPEN_LAMBDA=1`** keeps those too).
**`LOFT_NO_INLINE_LEAF=1`** keeps every call and
is the first bisect step for a wrong answer out of a small scalar function on either backend;
**`LOFT_NO_MASK_RANGE=1`**, **`LOFT_NO_SINGLE_USE=1`** and **`LOFT_NO_SCALE_FOLD=1`** keep one
reduction each; **`LOFT_NO_INLINE_APPENDER=1`** keeps the calls of a void leaf that appends to a
record parameter's vector fields (the appender clause); **`LOFT_NO_INLINE_READER=1`** keeps
the calls of a leaf that reads scalars from a `File` parameter (the reader clause — the first
bisect step for a wrong value or cursor out of a small function that reads a file);
**`LOFT_NO_TAIL_SELF=1`** keeps a scalar function's self-call in tail position a call instead
of the jump `(R-TailSelf)` makes of it — the first bisect step for a wrong answer out of a
recursion written as a loop, and the way to see the `MAX_CALL_DEPTH` cliff it removes;
`LOFT_TRACE_TAIL_SELF=1` names each rewrite and each decline;
**`LOFT_TAIL_JUMP_SKIPS_BLOCK=1`** leaves off that jump what the block around the call releases
after it writes the result, so each pass leaks it (the bisect step for a recursion that answers a
text and grows);
**`LOFT_TAIL_CALL_IN_NAMED_BUFFER=1`** writes a tail self-call's text straight into the author's own
local that a `return` made the result's buffer, where the jump cannot tell it from a written bind,
so the call stays one (the bisect step for a wrong text out of a recursion that also returns a
local);
**`LOFT_TRACE_INLINE_LEAF=1`** names every inlined call, every declined leaf
and every reduction, per function.

**`LOFT_NO_GEN_INLINE=1`** (`@FR-R-GenInline`) keeps every generator a generator: a `for` over
one steps it through the generator table instead of running its body as the loop.  The first
bisect step for a wrong answer, a wrong order of output or a store left unfreed out of a `for`
over a generator call or over `map`/`filter` of a cursor, a cursor over a vector included
(the rule's vector clause runs in the parser, before the walks are decided);
**`LOFT_TRACE_GEN_INLINE=1`** names each site inlined or kept, and why.
**`LOFT_NO_GEN_CAPTURE=1`** switches off the rule's capture clause alone: a callback that
captures a value (`v.map(|x| { x * 2 + k })`) is then called through its function value, as
one that captures a reference always is.  The step after `LOFT_NO_GEN_INLINE` clears a
symptom, when the chain's callback captures.

**`LOFT_NO_CURSOR_PLAIN=1`** (`@FR-R-CursorPlain`) has every cursor over a vector or a text
note its position and its removal at each item, whatever the type of its receiver keeps.  The
first bisect step for a wrong `#index`, a `#remove` that removes nothing or a wrong item out
of a cursor handed to a function; **`LOFT_TRACE_CURSOR_PLAIN=1`** names each fresh cursor a
receiver takes, and whether it notes.

**A constructor's call is its literal (`@FR-R-CtorLiteral`, default-ON, both backends, after
the leaf inliner):** `x = ctor(args)`, where `ctor`'s body is one record literal over its
parameters, is replaced by that literal written into `x`, a vector-literal argument built in
its field instead of in a buffer the callee copied from.  An open-world program keeps the
calls.  **`LOFT_NO_CTOR_LITERAL=1`** keeps every call and is the first bisect step for a wrong
field, a leak or a double free out of a constructor call on either backend;
**`LOFT_TRACE_CTOR_LITERAL=1`** names every rewritten call and every declined site.

**The IR-phase eliminations (default-ON, both backends, at the top of `byte_code_from` after
the leaf inliner):** each removes work the IR shows is redundant, and each has its switch and
its trace.  **`LOFT_NO_FORWARD_WALK=1`** keeps `for x in v` an iterator where the body cannot
resize `v` (`@FR-R-ForwardWalk`); **`LOFT_NO_SAME_READ=1`** keeps both of two equal discharged
reads in one statement (`@FR-R-SameRead`), and **`LOFT_NO_MATCH_READ=1`** alone its match
clause, so each arm test of a slice `match` reads the subject again, and
**`LOFT_NO_SEQUENCE_READ=1`** alone its sequence clause, so a store read the next statements
repeat across a fresh record's fill is read again each time; **`LOFT_NO_SELF_REPLACE=1`**
keeps the delivery of a buffer's own view into that buffer at every exit
(`@FR-R-SelfReplace`, trace `LOFT_TRACE_SELF_REPLACE=1`); **`LOFT_NO_IN_RANGE=1`** keeps the discharge of a
record element its loop proves in range (`@FR-R-InRange`), and **`LOFT_NO_LENGTH_LOCAL=1`** alone
its length-local form — a range end `n` bound by `n = len(v)` earlier than the statement before
the loop — together with `@FR-R-Base`'s counter clause reading the same local in the C writer;
**`LOFT_NO_SINGLE_USE=1`** also keeps
a comprehension's element temporary (`@FR-R-SingleUse`'s statement clause);
**`LOFT_NO_DISCHARGE_INTO=1`** keeps the temporary of a text discharge that assigns a local
(`@FR-R-DischargeInto`).  The `LOFT_TRACE_*` of the same name lists what each rewrote, per
function.  For a wrong answer out of a loop or a `??`, these are the bisect steps, one at a
time.

**The key list a keyed lookup pops is cached per type (`@FR-R-KeyList`, interpreter):**
**`LOFT_KEY_LIST_VERIFY=1`** re-derives every cached list from its type on each read and stops
the run on a disagreement, naming the type — the falsifier for a wrong-width key pop.

**Append in place (@PLN157 § V-d, default-ON, both backends, parse time):** a vector-literal
element that is a call to a loft-defined builder — `v += [mk(…)]`, the builder writing a
fresh literal into its hidden buffer on every exit and its return adopted raw — is handed
the element `OpNewRecord` just claimed as that buffer, so the record is written where it
lives: no temporary store, no copy, no free.  The record may carry text,
plain-vector and inline-record fields (the element is fresh, so nothing leaks under the
write); a keyed collection field, a struct-enum field and a synthetic-nullable field keep the
copy.  **`LOFT_NO_APPEND_IN_PLACE=1`** restores the lift + copy — the first bisect step for
a wrong field, a leak or a double free out of an appended call result; `LOFT_STRICT_STORES=1`,
`LOFT_POISON=1` and `LOFT_NATIVE_LEAK_CHECK=1` are the falsifiers.

**Mint at first use (@PLN164 A0, `@FR-O-LazyBuffer`, default-ON, both backends, scopes
pass):** a hidden return buffer (`__ref_N`) is minted in front of the statement that hands it
to a callee, behind `OpRefIsNull`, instead of at function entry — a scanner tried on every
line and matching one paid its buffers' mint and free on all the others (the drawing parse
row −7 %).  A vector buffer carries `Variable::lazy_buffer`, so its entry init is the null
sentinel on both backends and its guarded `Set(b, Null)` is the mint.
**`LOFT_NO_LAZY_BUFFER=1`** mints at entry again and is the first bisect step for a leak, a
double free or a wrong value at a call that takes a hidden buffer.

**`LOFT_NO_BOUND_APPEND=1`** (`@FR-R-BoundAppend`, default-ON, the scope pass's IR phase, BOTH
backends) keeps `k = f(…); …; dst += k` as written — with it off, the append is made where the
call is (`dst += f(…)`, so native builds the result in `dst` through the append twin) and the
statements between read the two lengths from before the growth.  The first bisect step for a
wrong length or element of a vector built by appending results that were bound first;
`LOFT_TRACE_BOUND_APPEND=1` names each append moved.
**`LOFT_NO_TEXT_LEN=1`** (`@FR-R-TextLen`, default-ON, the last of the compile phase's IR
passes, BOTH backends) counts `len(t)` at every use — with it on, a loop counts the
length of a text variable that borrows from nothing and does not escape once, keeps it in a
memo, and counts again only after a statement that may write the text.  The first bisect step
for a wrong length inside a loop that writes the text it measures;
`LOFT_TRACE_TEXT_LEN=1` names each memoised text.
**`LOFT_NO_WORK_BUFFER=1`** (`@FR-R-WorkBuffer`, default-ON, after pass 2, BOTH backends)
makes a vector local that never leaves its frame mint its store at the declaration and free
it at the exit again — with it off, `v: vector<τ> = []` (τ a scalar) whose every mention is
an operand of an in-place vector operator (push, append, length, clear, remove, an element
read or written as a scalar; `for x in v` included) or a by-value argument of a loft-bodied
callee whose answer carries no dep on that parameter is a hidden WORK-BUFFER parameter the
caller supplies as the per-site work-ref a return buffer already takes (minted once per
activation, freed at the caller's exit), and the callee CLEARS it where the declaration
stood; a callee handed the null sentinel takes the rebound-parameter road at that site (its
own store, released against the entry witness), so an entry the runtime builds by hand owes
it nothing (the probe 81 → 33 ns a call).  It is the first bisect step for a wrong, stale or
leaked vector inside a function that declares one, or for a frame-shape fault at a hand-built
entry.  `LOFT_TRACE_WORK_BUFFER=1` names each local promoted and each candidate declined with
the reason; `LOFT_WORK_BUFFER_NULL=1` is the positive control for the null road (every
caller-side buffer left null, both backends).  A hand-off to a `&` parameter or to a callee
answering a view, a local copied whole into any other place (a record's field, where the
emitter builds it in place or the move elision builds it straight into the field; the
return buffer, which adopts it; another local) or bound purely as a copy of another vector
(one copy in and no push, the borrow elision's), every local of a program that is edited while
it runs (`LOFT_LIVE_RELOAD`: a saved body may build one list more), a local declared
inside a loop (`@FR-R-LoopBuffer`'s length reset is cheaper than a clear), a local written
and never read (the dead-store lint's), a mention in a return, a literal, a link or a
capture, a record or text element, a body that suspends or forks, an entry point, a generic,
a lambda, a function a closure or a yielded function value names and a `par` worker keep the
mint (a function passed by name is promoted: its call through the function value hands a
buffer of the calling frame's, `LOFT_NO_FNREF_WORK_BUFFER` in NATIVE_SWITCHES.md).  A caller that
only hands such a buffer down is promoted in its turn (the trace's `ref=… PROMOTED onward`),
so the buffer is minted by the outermost frame that is not; a callee that reaches back to its
caller declines that (`stays a local`), and the same switch turns both halves off.

**`LOFT_NO_RESULT_BUFFER=1`** (`@FR-R-WorkBuffer`'s result clause, default-ON, after pass 2,
BOTH backends) keeps the buffer of a call's vector result in the frame that binds it.  With
it off, a function that binds `x = f(…)` — `f` answering a `vector<τ>` through its hidden
buffer — and only READS `x` (its length, its elements, their fields; `for e in x` included)
takes that buffer as a hidden work-buffer parameter, provided the function runs again (a
call of it stands in a loop, or in a function that does or that calls itself): the caller's
frame keeps the store across the calls, and a callee that refills a live buffer finds the
previous result's elements in it.  Handed no buffer — a call through a function value, a
`par` worker's frame — the function mints its own at entry and releases it at its exit.  A
result written, appended to, copied whole, stored, handed on or returned keeps the mint, as
do a function answering a text and a constant `split` (the native build reads that one
without a vector, `@FR-R-SplitTable`).  The bisect step between `LOFT_NO_WORK_BUFFER` (which turns
this off too) and the rest of that rule: a stale element or length in a vector a call
answered, in a function that only reads it.  `LOFT_TRACE_WORK_BUFFER=1` names each ref
(`result=… PROMOTED to a caller buffer`, `keeps its mint: <why>`).

**`LOFT_NO_WORK_BUFFER_POOL=1`** (loft#1697, default-ON, with `@FR-R-WorkBuffer`) gives every
call site a work buffer of its own again.  By default a frame POOLS them: the k-th work buffer
of element type τ in one call takes the frame's buffer `(τ, k)`, shared by every call site,
because calls in a frame never overlap and a callee clears its buffer on entry.  Per site,
the buffers climb one per call: a function of 150 calls takes 150 hidden parameters and its
caller 150 more per call, which the scope pass pays for.  The pool is disjoint from the frame's OWN promoted locals, the only buffers
that hold data across a call.  The bisect step between the rewrite and the pool: a wrong
value that goes away here and not under `LOFT_NO_WORK_BUFFER` is two buffers of one frame
sharing a store they must not.  A callee on the caller's cycle of calls, other than the caller
itself, pools apart (its own `(τ, k)`): a buffer shared with it would be declined whole, and its buffers can arrive a
round after the rest, so one pool made the caller's hidden parameters depend on the rounds,
and a file of a `use` cycle built alone differed from its cut.
`LOFT_NO_WORK_BUFFER_POOL_CYCLE=1` shares the one pool again (guard:
`a_callee_on_the_cycle_pools_its_work_buffers_apart_so_a_member_alone_equals_its_cut`).

**`LOFT_NO_RENUMBER_VARS=1`** (`@FR-F-Order`, `@FR-R-WorkBuffer`, default-ON, BOTH backends)
orders a function's variables by their numbers again.  A number is given on the first pass and
follows which functions were declared by then, so a file built alone would name and order its
variables otherwise than in the whole build.  By default the function's own code decides: the
arguments, then each local where the body first names it.  That order is the one of the C's names
and declarations, of the null inits of the work refs, and of the buffers a function takes from its
caller.  With the switch set, a result's buffer the first pass numbered before an argument also
stays in its frame (`keeps its mint: numbered before an argument`; guard:
`a_results_buffer_is_the_callers_whatever_the_first_pass_numbered_it`).  The bisect step for an
answer that moved with the order of a function's buffers.

**`LOFT_NO_PARAM_COPY_BUFFER=1`** (`@FR-R-Rebind`, `@FR-B-Copy`, default-ON, parse time, BOTH
backends) gives a returned local whose one bind copies a by-value parameter
(`r = self; r.tags += [t]; r`) a store of its own again, copied into the return buffer at the
exit.  By default that local IS the return buffer: the bind keeps the record the caller offers
(minting one where it offers none) and copies the parameter into it, a null parameter
leaving it null, so a plain call copies the record once instead of twice, and at `x = f(x)` the copy is onto itself and the writes land
in `x`'s record (`LOFT_TRACE_REBIND=1` names the admission, or the decline: the parameter or a
view of it read after the copy, a copy of another parameter than the one receiving `x`).  The
first bisect step for a wrong field or a leak out of such a callee.  The same switch keeps a
literal's vector field written as a parameter's same field extended (`S { f: p.f + [e], … }`)
as the concatenation it was; by default it is written as `p.f` copied in and each part appended,
the parts of plain values pushed, which a rebind admits as an append in place.

**`LOFT_NO_LINKED_PLACE_COPY=1`** (`@FR-H-RefHome`, `@FR-F-Ret`, default-ON, parse time, BOTH
backends) copies into the return buffer only a tail that reads a stored reference itself (`g.b`)
— with it off, a place read through one (`g.b.defs[d]!`, an element or a field of the linked
record, on any arm of a join) is copied into the buffer too (`Parser::reads_a_stored_reference`),
so a callee never answers a record whose home is the store a parameter's `reference<T>` field
names, and the caller's compare of the answer with its arguments' own stores stays sound.  It is
the first bisect step for a use after free of a store a `reference<T>` field names, after a call
answering a record read through it, or for a copy too many on that path (guard: the suite cell
`rules/heap/H-RefHome/2915-a-record-answered-through-a-link-is-the-callers-own.loft`).

**`LOFT_NO_RETURN_UNIT_ARMS=1`** (`@FR-F-Ret`, default-ON, scope pass, BOTH backends) declines
to write a returned branch out arm by arm where one arm is a struct literal or a `??` chain.  A
branch is written out so each arm binds the answer's own slot, and an arm answering a store of
the frame (`pass(n, member(n))`, which may hand back the lifted `member(n)`) is copied there
before the frame frees it; by default a literal or a chain beside such an arm is bound whole,
as a statement of its own binds it (`Scopes::sink_borrowing_branch`).  With the switch the
branch keeps its one bind and the frame frees the store it answers.  It is the first bisect
step for a double release out of a returned `if` or `match` (guard: the suite cell
`rules/calls/F-Ret/a-returned-branch-binds-each-arm-when-one-arm-is-a-literal-or-a-chain.loft`).

**`LOFT_NO_LIST_PART_ANSWER_COPY=1`** (`@FR-F-Ret`, default-ON, parse time and generic
instantiation, BOTH backends) answers a list that lies in an argument as the caller's own list: a
name bound to one and returned (`w = p[0]!; return w;`), and any part a generic instance answers
(`p[0]!`, `b.xs`), which it published as a borrow.  A list's bind takes the store it is handed, so
the caller's `+=` on the answer changed the argument.  By default both are copied into the return
buffer (`Parser::views_an_argument_list`, `Parser::lists_answered_whole`); a record answered out of
an argument stays a borrow, which its bind copies.  Guards: the suite cells
`rules/calls/F-Ret/3165-a-list-read-out-of-an-argument-and-answered-by-name-is-the-callers-own.loft`
and `rules/calls/F-Ret/3147-a-generic-answers-a-part-of-its-argument-as-a-list-of-its-own.loft`.

**`LOFT_NO_WRITTEN_BLOCK_TAIL=1`** (`@FR-F-Ret`, default-ON, parse time, BOTH backends) reads a block
written as a function's answer (`{ mk(x).xs }`) as the value itself, so a list of the record a call
gave the block is handed up after the block released it, and a name bound to such a block becomes the
return buffer.  By default the list is copied out inside the block (`Parser::written_tail`).  Guard:
`rules/calls/F-Ret/3165b-a-written-block-answers-a-list-of-a-calls-result.loft`.

**`LOFT_NO_LINK_REBOUND_UNPOOLED=1`** (`@FR-B-Ref-Write`, `@FR-H-FreeTwice`, default-ON, scope pass,
BOTH backends) keeps the pooled buffer of a call whose result local a `&` link writes whole
(`a = mk(i); l = &a; l = null;` in a loop).  The write releases the record the buffer still names,
so the next pass builds in a freed one.  By default such a local counts as rebound
(`amp_rebound_locals`), as one handed to a `&` parameter that writes it does, and the call makes a
record of its own on each pass.  Guard: the suite cell
`rules/binding/B-Ref-Write/3426-a-record-replaced-through-a-link-in-a-loop-is-released-once.loft`.

**`LOFT_NO_GROUP_RESET_AFTER_FILING=1`** (`@FR-Col-Group`, parse time, BOTH backends) re-indexes a
group after a list written in parts (`b.v = [x] + more`) without emptying its other members again: the
record the first part filed is in the hash twice.

**`LOFT_NO_CHOICE_RETURN_COPY=1`** (`@FR-O-Complete`, `@FR-H-Read`, default-ON, generic instantiation,
BOTH backends) hands up a generic's list local as it stands where a choice made in a loop, or beside
another bind, or a list built beside a copy (`o ?? [x, x]`), gave it its value.  The local may then lie
in one of several stores: the others stay behind, or the one handed up is released first.  By default
the return copies it into the instance's one `__ret_copy` (`Parser::locals_returned_from_another_store`).
Guard: the suite cell
`rules/ownership/O-Complete/3271-a-generic-that-answers-a-chosen-list-releases-the-others.loft`.

**`LOFT_NO_OWNED_LIST=1`** (`@FR-H-Drop`, `@FR-O-Owner`, `@FR-H-FreeTwice`, default-ON, parser and
scope pass, BOTH backends) leaves the list a generic answers without an owner.  Such a call is handed
no return buffer, so nothing names the store it answers: a list bound again never ran its elements'
hooks, and one handed on by a plain function was released twice.  By default the call is recognised
as one through a function value is (`Data::answers_own_list`): its list is held in a `__ref_p2_N`,
which runs the hooks and gives the store back.  Guard: the suite cell
`rules/heap/H-Drop/3554-the-list-a-generic-answers-runs-its-hooks-once.loft`.

**`LOFT_NO_FRAME_BUFFER_FOR_CALL=1`** (`@FR-H-FreeTwice`, `@FR-O-Buffer`, default-ON, parse time,
BOTH backends) hands a returned call whose answer is copied the buffer this frame got from its own
caller again, unless the copy fills that same buffer.  With it on the call gets a buffer of this
frame, which costs one store per such call and is released here.  It is the first bisect step for "a
store was freed twice" in a function that ends in a call.  The guard is
`heap/H-FreeTwice/a-call-whose-answer-is-copied-keeps-out-of-the-callers-buffer`.

**`LOFT_NO_COPIED_SUBJECT_KEPT=1`** (`@FR-H-Free`, default-ON, scope pass, BOTH backends) takes the
subject of a returned `??` for handed on where the function copied it into its buffer, so nobody
releases what the subject's call answered: the first bisect step for a leak in `return f(x) ?? y`.
The guard is `heap/H-Free/a-coalesce-copied-into-the-answers-buffer-frees-what-its-call-answered`.

**`LOFT_NO_COLLAPSE_BEHIND_CLEAR=1`** (`@FR-O-Buffer`, `return_collapse::nrvo_collapse_tail_set`) leaves the call that a
one-line lambda opens with (`fn() -> vector<integer> { r = f(3); r }`) a buffer of its own, because the statement stands
behind the clear of the lambda's buffer.  The first bisect step for one unreleased list per call of a closure.
