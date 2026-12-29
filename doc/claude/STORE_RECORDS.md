<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# STORE_RECORDS.md — every store a function touches, from creation to its end

loft frees heap stores at compile time.  Whether a program leaks, frees a store twice or
reads one after its free is therefore decided before it runs, and should be **checked**
before it runs.  This doc defines the abstraction that makes that check possible: a
**store record** per store, attached to each function's IR, naming where the store is
created, every use of it, and how each path ends it.  It also states the rule every
store-lifetime fix follows: [§ Every new defect](#every-new-defect-updates-the-records-and-the-checker).

The ownership model these records describe is [OWNERSHIP_MODEL.md](OWNERSHIP_MODEL.md); its
formal rules are [formal/ownership.md](formal/ownership.md).  The checker that reads the
records grows out of the existing oracle in `src/ownership_cfg.rs`.
The lowerings of the retired rustc writer that this doc once described are in
[STORE_RECORDS-history.md](STORE_RECORDS-history.md).

## Why a record, and not more checks over `deps`

Today "who owns this store" is spread over several facts that must agree: the `deps` list on
each variable's type, the function signature (built over two parser passes), `skip_free`,
`owns_store`, and the scope passes under `src/scopes/` that each derive part of it.  The
code generator reads those facts to place the frees.  A checker that reads the same facts
agrees with every defect in them: `deps=[v]` on a local that holds a fresh store reads as
"a view, nothing to free" to both.

So the records follow one rule above all:

> **Independence.**  A store record is derived from the IR and from the callees' own
> records, never from a fact the code generator decided from (`deps`, `skip_free`,
> `owns_store`, `return_adopts_fresh_store`).  Where the two disagree, one of them is wrong,
> and the checker says so.

## The record

One record per store a function can hold.  It is built from the function's FINAL IR, after
the scope pass has placed the frees, so it describes exactly what both backends translate.

| Part | What it holds |
|---|---|
| **Origin** | how the store comes into being — see below |
| **Holders** | every variable whose value points into the store: its owner and every view |
| **Uses** | every IR node that reads or writes through a holder |
| **Ends** | per path, what ends this function's responsibility for the store — see below |

**Origins:**

- **Mint** — an `OpDatabase` or record construction into a variable of this function.
- **Call, fresh** — a call to a function whose return summary says it hands over a store
  of its own (read from the callee's records, never from the caller's `deps`).
- **Call, join** — a callee whose answer is a fresh store on some runs and a view of an
  argument on others; the record carries the condition its end is guarded by.
- **Call, generator frame** — a call to a generator: its handle holds a frame of its own, the
  one hold the call hands over (`@FR-G-Hold`).  Two releases, or a read after one, is a finding;
  a frame live at an exit is not, as a holder's cascade may release it.  A step (`g#next`)
  answers a record or vector the consumer owns; a look (`peek(g)`) answers a view of the
  cursor's store.  `LOFT_RECORDS_NO_GENERATOR_FRAME=1`, `…_NO_ADVANCE_MINT=1`, `…_NO_PEEK_VIEW=1`.
  A step after the end of a closure the frame reads is one too (`@FR-G-Call`, `…_NO_FRAME_CLOSURE=1`).
- **Call, factory** — a call to a function answering a closure that captures some of its
  parameters with an owner slot (@C180): the answer names those arguments' stores, so a call
  through the closure after the owner's release is a read after the end.  The fn-ref's own
  release frees its closure record, never those stores, and the graphs do not veto a finding
  about them.  The caller's take-over (`capture_takeover`) reads as the owner's store handed on,
  where the frame still names a closure made over it and the block asks after its lambda; else as
  the free it is (`takers_gone`, `LOFT_RECORDS_NO_TAKER_GONE=1`).
  `LOFT_RECORDS_NO_FACTORY_CAPTURE=1` and `LOFT_RECORDS_NO_TAKEOVER=1` read them as the ops.
  A captured FN-REF parameter's argument is the closure record the caller's fn-ref owns, so one
  store can be one fn-ref's own record and another's borrow: who borrows it is kept per holder
  (`fn_borrowed`, set where a fn-ref is bound to a factory's answer or to such a fn-ref, and kept
  where a loop makes the store anew, `LOFT_RECORDS_NO_OLDER_BORROW=1`; a record its own build made is
  no borrow, `LOFT_RECORDS_NO_OWN_BUILD=1`), and a borrowing fn-ref's release ends none of it, holds
  none of it for a drop, and is never the record an identity test (`OpDistinctStore`,
  `OpFnRefDetachShared`) compares — two records, one borrowing the other's store, are distinct.
- **Slot of a closure in a struct's field** — `OpGetDbRef(OpRefFromChildRec(OpGetField(h, …)), off)`
  reads the slot of the record `h` holds there, so the graphs decide a test of it (does the closure
  own a store yet?).  `LOFT_RECORDS_NO_HOSTED_SLOT=1` leaves it unknown.
- **Call through a value, keyed** — a call through a function value whose answer is a keyed
  collection answers a store of its own or one of its arguments' stores (@PLN239 P4 S7): a
  caller that copies the answer and frees nothing leaves that store live at its exit, a leak.
  The callee's half: a lambda answering a keyed collection its closure captured is a
  `wrong-end` finding, since the caller frees the answer and the closure frees it again.
  `LOFT_RECORDS_NO_VALUE_CALL_FRESH=1` reads the answer unknown, as any other value call
  is; `LOFT_RECORDS_NO_CAPTURE_ANSWER=1` silences the callee's half.
- **Call through a function value, a record or a vector** — answers a store of its own, for a
  vector the buffer the call hands its target, and never an argument's (`@FR-O-Opaque`'s exception), <!-- doc-lint: ok -->
  whatever the value's type says it borrows: a caller that binds or lifts the answer and frees
  nothing leaves it live, a leak.  A place return (`-> &…`) stays unknown, and so does a call
  whose target is known (`use_analysis::callee_of`): bound into a local that also takes a
  borrow, its answer's only holder is the run-time hand-up (`@PLN239` P4 S7 step 4).
- **A body a call through a value reaches, a record** (a lambda, a value body `__vb_…`)
  answers in the call's buffer, never a store a parameter holds: the caller frees the
  answer (`variants::value_call_answers_owned`), so such an answer is a `wrong-end` finding
  (`@FR-O-Opaque`).  `LOFT_RECORDS_NO_VALUE_ANSWER=1` stays silent.
- **Bind, a fn-ref known to hold one lambda** — the variable table's `fn_lambda_of(f) = L` says
  every value bound to `f` is `L`'s closure; `f`'s release then runs `L`'s record cascade and a
  call through `f` calls `L` directly.  A bind of any other value to such an `f` (null aside) is
  a `wrong-end`: the release would end that store as a record of the wrong type.
  The static escape move (a "capture escape move" block: the closure's owner slot takes the
  capture's store, then the owner lets go) reads the same way, and only where the block does
  that hand-over; from then on the owner's re-mint ends no alias of its store and its free —
  plain or guarded — reads as the store handed on: on the path the move ran the owner is null
  and the closure holds the store, on the others the owner is its only name.
- **Copy** — a deep copy into a new store.
- **Moved in** — a moved variant's moved parameter (`f@mv<mask>`, `variants`): the caller handed
  its store over, so in the variant it is a store of the frame's own, made at entry, ended on
  every exit that does not answer it, and an answer that is fresh to the caller.  At the call
  the argument's stores end for the caller under every name that held it; the heap graphs read
  the same, and a stashed free of such a store is a re-free.
- **Foreign** — a parameter's store, a constant or a global: held here, never ended here.
  A free of a foreign store is a fault.

**Ends:**

- **Free**, in any of the spellings `OpSets::frees` names, and the source of a copy that frees
  it (`OpSets::freed_source_arg`: `OpCopyRecord`, `OpReplaceKeyed` and `OpSetChildRec` under
  `COPY_FREE_SOURCE`), except a source in the destination's own store.
- **Transfer**: returned to the caller, stored into another store (which then owns it),
  captured by a closure, or handed to a call that consumes it.
- **Guarded free**: a free that is a no-op when this path's store is already ended, as in
  the free each arm of a value branch emits.  It is a separate kind, so a deliberate guarded
  re-free is never counted as a double free, and an unguarded one always is.
- **Stop at a yield**: a generator's consumer may stop it at any yield, and its frame then
  releases what its locals hold (`gen_facts::stopped_frame_release`, the one answer the C
  release reads too): each owned local whose block holds a yield, freed only where it does not
  name its witness's store when a guard or a bind (`v = f(…, w)`, `v = {…; w}`) says it may.
  The records run that release at each yield over a copy of the state, so a store it ends twice
  is a finding at the yield (`LOFT_NO_STOP_ENDED_LOCALS=1` brings one back), and the heap
  graphs, which follow no such stop, do not veto it.  A yield of a number, a boolean or a
  character hands the consumer a copy, so it keeps the function precise.  A yield of a fn value hands the consumer the closure record it names and forgets
  the temps a lambda written at the yield built (`yield_handed_temps`), as a record's yield does
  (a call's answer hands over its closure record, not the stores of the locals it borrowed:
  `fn_yield_stores`), so a fn value whose record the frame keeps and releases is ended twice
  (`LOFT_NO_YIELD_FN_REFUSE=1` lifts the refusal that prevents it).  A generator that yields
  its fn PARAMETER, or a local copied from it, hands the consumer the closure record its caller
  built: the generator's summary names those positions (`Carries::yields`), its call site records
  what the arguments named, and each advance answers it, so the consumer's release is the second
  end of a record the caller still releases (`LOFT_RECORDS_NO_PARAM_YIELD=1`, `…_NO_FN_PARAM_COPY=1`
  turn each off).  Any other yield still makes the function imprecise (`…_NO_SCALAR_YIELD=1`,
  `…_NO_FN_YIELD=1`, `…_NO_STOP_AT_YIELD=1` turn each part off).  A generator handle the frame was
  handed is held by it (`(G-Hold)`): its free there releases that hold, never the caller's store,
  and the stop leaves it to that cascade.  The stop runs each local's drop routine before its free
  (`gen_facts::stopped_cascade`), a fn local's closure with it (`stopped_fn_locals`); what it leaves
  live is a leak at the yield, judged as any exit is (`LOFT_RECORDS_NO_STOP_LEAK=1` skips that).

**Return summary.**  A function's records answer what its result is to a caller: a fresh
store, a view of parameter *i*, or a join of the two.  The summaries are the least fixpoint
over the call graph, so a recursive function gets the same answer whichever order the
parser reads it in.  A summary comes from the body, never from which parser pass ran.  The
compiler's own return protocol holds the same: every call reads its callee's final return,
declared above or below (`@FR-O-Borrow-Final`), so the records and the code they check read one
answer.

## The checks

One walk over the control-flow graph `src/ownership_cfg.rs` already builds:

| Fault | Reported when |
|---|---|
| **leak** | a path from a store's origin reaches the function's exit with no end |
| **double end** | a path passes two unguarded ends of one store |
| **re-free** | a double end whose second end is a free the runtime refuses (`@FR-H-FreeTwice`) |
| **use after end** | a use of a store is reachable from one of its ends |
| **wrong end** | a free of a foreign store, or of a view |
| **out of scope** | a use of a variable lies outside the variable's scope (`@FR-B-Scope`) |
| **unwritten free** | a release some path from the function's entry reaches before any write of the variable (`@FR-H-Free`) |
| **unwritten read** | a read of a local that holds a store, in front of every write of it on every path (`@FR-H-Read`) |
| **reset read** | a reassignment resets its local before the call that reads it, so the call is handed null and the store the local held has no owner (`@FR-O-Detach`) |

The last kind is not read off a record.  `src/scope_check.rs` walks the closed program's block
nesting against the variable table's scopes, under `LOFT_OWN_ORACLE=check-records` and in the
lifetime report.  A local's value ends with its scope, so a read after that end answers a
released value.  What the check does not report, and why:

- an initialisation to a constant and a release: neither reads the value;
- a variable that holds no store (an integer, a float, a boolean, a plain enum, a tuple of
  them): its scope's end releases nothing, and its slot is placed by its live range, so a later
  read answers what it holds;
- a block's tail variable after the block: it is the block's value, handed on, not released;
- a binder of an `if`'s condition read in its then branch: a pattern binds into its arm, its
  guard and its body (`(B-Scope)`).

The run-time fault this answers is a wrong value, which no detector sees, so
`own_sweep.py --wrong` counts a failed test as one.

The unwritten free is the same file's second walk (`unwritten_releases`), a must-write analysis
over the IR's control flow: an `if` keeps what both arms wrote, a loop body's writes do not reach
past the loop, and a `return`, `break` or `continue` ends its path.  A release reads the slot it
frees, so a path that never wrote it frees the frame's leftover bytes: the stack store, which the
interpreter refuses (`BUG (#306)`), or a stale reference's store, freed outright.  Two shapes
reach it: a local both arms of an `else if` bind, which belongs to the outer `if` — a null-init
inside the `else` with the release at the function's end — and a `!` discharge's temp on the
right of `&&`.  Only a release's FIRST
operand is checked (a witness the free compares against frees nothing of it); arguments,
variables that hold no store and ones never placed (scope `u16::MAX`) are not checked.

**One report: `LOFT_LIFETIME_CHECK=<file>`** (`-` for standard error) runs every check of this
table on any compile, `--emit-image` included, which runs no program, and writes one sorted line
per problem: the program file, the function, the rule it breaks, the kind, the site (`line N`, or
`-`) and a one-line reason, tab-separated; then `# N problem(s) in M function(s) (kind=count, …)`
or `# no problems` (`src/lifetime_check.rs`).  It is the form a gate reads: two runs of one program
print the same lines, so a change shows as the lines it adds or removes.

The runtime detects the same four, on the paths a run takes: the leak check
(`LOFT_LEAK_CHECK`), `LOFT_STRICT_STORES` for a use after free (it never reuses a slot), and
the refused-free reports (#306, #405).  A runtime fault the checker did not report is a hole
in the records or the checks.

**A re-free is a defect, not a tolerated case (owner).**  Both runtimes refuse a free of an
already-free slot (`Stores::free_named`, and `loft_rt.h` for the C output), but the slot
number is all they check: when anything allocates between the two frees it takes that slot,
and the second free releases the new owner's store.  The C backend ships what the compiler
emits, so the compiler emits each free once on every path wherever it can.  The records
report a re-free as its own kind, so the list of compiler sites still emitting one stays
visible, and `LOFT_DOUBLE_FREE` counts the ones a run reaches on either backend.
The interpreter, `--native` and the C output (`loft_rt.h` `loft_refree_fail`) fail the run
at a re-free, the interpreter giving the position of the free and of the one freeing it again; `LOFT_REFREE_FAILS=1` names each free's function, line and
variable too (a name table the compile otherwise skips), and `LOFT_ALLOW_REFREE=1` lets a
re-free pass on every backend (a `-DLOFT_DOUBLE_FREE` C build counts instead).  No suite cell
re-frees, under `LOFT_STRICT_STORES` either.  Every backend resets a variable to null after its
free, so a stale variable freed again is a free of null (`Codegen::generate_call` on the
interpreter); `LOFT_NO_FREE_RESET=1` limits the interpreter's reset to the variables that
took a pre-build free and to lift temps.  A compiler temporary reset to null frees nothing:
the compiler writes that null only after the temp's store was released or handed over
(`bind_lowering::re_bind`); `LOFT_TEMP_NULL_RESET_FREES=1` restores the free.  A `match`
subject temp borrows what its subject borrows (`parse_vector_match`; an iterator subject's
buffer views its `__vdb`); `LOFT_NO_MATCH_SUBJ_BORROWS=1` leaves it owning that store.  A slice
materialised where a vector is wanted (`a = v[..-1] + [9]`, `iterator_as_vector`) answers
the borrows of its hidden local; `LOFT_NO_SLICE_LEAF_BORROWS=1` types it dep-less.  A
literal handed to a callee that returns its parameter (`st = id(P { … })`) is paired with the
binding that adopts it (`adopted_work_refs`); `LOFT_NO_CALL_DELIVERED_PAIR=1` leaves it
unpaired.  A vector local that owns what it names through an append's guarded backing gets no
second owner for a call's fresh result (`own_fresh_binds`);
`LOFT_FRESH_BIND_OWNER_BESIDE_GUARDED=1` gives it one.  A work-ref whose deps name only
other bindings is a view and takes no scope-exit free (an update over a value branch,
`S { l: 7, ..(if c { p } else { q }) }`); `LOFT_WORK_REF_VIEW_FREES=1` frees it.  An append
whose copy frees a construction's store resets the construction's work-ref after it
(`v += [S { op: 0, ..n }]`); `LOFT_NO_APPEND_SOURCE_DISARM=1` leaves it naming the store.  A
nullable slot write's stash of a projection (`a.1` into a returned tuple) borrows the
projection's root (`emit_nullable_slot_write`); `LOFT_NO_STASH_VIEW_DEP=1` types it as an owner.
A tuple held from a record's unbox (a call's tuple returned or appended) borrows the work-ref
the unbox binds (`unboxed_member_types`); `LOFT_NO_UNBOX_MEMBER_DEPS=1` leaves its members owning.  A `(R-HostStore)` result is let
go after a field adopts it as a detach (`OpNullRefSentinel`), not a free of the store the node
was built in; the records see the free as a use after end of the node
(`LOFT_HOST_LETGO_FREES=1` restores it); a bare `null` written to a local displaces nothing
it owns (`Function::owns_displaced_store`), so a let-go or a compiler temporary's null reset after
its store was handed on frees nothing (`LOFT_NULL_LETGO_FREES=1` restores the second free).  A
whole write through a `&` link releases what it displaces only where the place the link names
owns its store (`Function::link_write_releases`, `@FR-B-Ref-Write`; a by-value parameter is
never linked whole, `@FR-B-Ref-Source`); the records follow a link installed on one variable
as a write to that variable, and a release of a parameter's store is a wrong end.  So is a copy
that releases its source (`COPY_FREE_SOURCE`) where the source may be a parameter's store and
neither the destination nor a bracket's protected argument names it: a call that answers its
argument on some path hands the caller's store to that free (`LOFT_RECORDS_NO_PARAM_SOURCE_FREE=1`
leaves it unreported).  A plain free of a variable that may name the caller's store beside
stores of the frame's own is one too: nothing at run time tells the paths apart
(`LOFT_RECORDS_NO_MAYBE_PARAM_END=1`), and so is one that may name the record a parameter's
stored reference links to (`h.link`, `@FR-H-RefHome`; `LOFT_RECORDS_NO_MAYBE_SLOT_END=1`).  A record written whole through a `&` parameter that is
another argument's store (`out = args[1]!`, a view of `x`) is a wrong end as well: the caller's
local then names a record it does not own, and its release frees it
(`LOFT_RECORDS_NO_AMP_PARAM_STORE=1` leaves it unreported).  A capture a lambda reads out of its own closure record
(`OpGetDbRef(__closure, off)`) is the caller's store, and a closure record this frame builds
that holds one in a slot its cascade frees releases the caller's store: a wrong end, the
record having adopted a capture it only relays (`@FR-L-CapOwn`; one built in a struct's fn field
or in what the frame answers has no release of its own here, so it is judged where the capture is
written, `Run::report_relay_into_leaving`;
`LOFT_RECORDS_NO_CLOSURE_SLOT_PARAM=1` reads the slot as unknown).  A stored reference read
off any other parameter (`h.link`) names the record that slot holds, a store of its own, not
the holder's: a callee answering it beside a fresh store answers `JoinSlot`, and the caller
reads the answer as what its records know that slot of the argument holds — so a join whose
witness is the holder adopts the record, and the two holders' frees are one store's
(`@FR-F-Ret`; `LOFT_RECORDS_NO_STORED_REF_PARAM=1` reads it as unknown).  A callee that answers
its hidden buffer on one path and an argument on another (`if … { return P { … }; } p`)
answers `BufArg`: where the call hands the buffer null, the argument's store, borrowed, or a fresh
store the answer owns, so a dropped answer the callee minted is a leak the records see; handed a
live buffer it is not followed (loft#2677; `LOFT_RECORDS_NO_BUF_ARG=1` reads it as unknown <!-- doc-lint: ok -->
everywhere).  Inside
the callee such a record is judged only where it is answered: who owns a field's value is not
one fact here (a record a stored reference names, a generator a hand-off flag guards).
A fn-ref a callee hands
back holds the closure record its caller built, though a function type names no store: a call
whose summary answers a view of its arguments (`fn pass(f) -> fn(…) { f }`) is read through
that summary, so the holder and the record's own local are two names for one store
(`LOFT_RECORDS_NO_FN_RETURN=1` reads such an answer as holding nothing).
A closure a callee builds and answers (`fn mkf(…) -> fn(…) { …; fn(…) { … } }`, summary
`Fresh`) is a store of its own, as a fn-ref copied out of a field is: the fn-ref bound to it
releases it or hands it on (`LOFT_RECORDS_NO_FN_FRESH=1` reads it as holding nothing, and
leaves every factory-shared store unowned by any fn-ref).  A call handed no function value, or one it only calls, is
followed wherever it stands, called through or handed on too (`LOFT_RECORDS_NO_DISPLACED_FN=1`).  An answer that keeps a closure behind another is such a store too, and names it (`Run::closures_deep`, `LOFT_RECORDS_NO_DEEP_CLOSURE=1`); a variant that takes it over takes its captures along (`LOFT_RECORDS_NO_HANDED_CAPTURES=1`).
A callee's answer may hold a store the callee made: a closure in a field or a payload of the
record it answers captured it (`fn mk() -> E { v = […]; F { f: fn() -> integer { len(v) } } }`).
Its records say so (`LOFT_STORE_TABLE` prints `holding a store it made`), and each caller mints
that store at the call, in a slot of every store the answer names (`Run::held_by_answer`).  A
record copy moves it to the copy's store, a field's or an element's host included.  A cascade
of a store holding it — the answer type's `_OpDropAll`, or a closure record's — ends it, and a
free of the answer before any path ended it is a leak (`Run::end_held`): an enum drop that skips
the variant holding the closure (`LOFT_NO_VARIANT_RELEASES_MEMBERS=1`, cell
`L-CapOwn/2873-a-closure-in-an-enum-payload-is-released-with-its-variant`).
`LOFT_RECORDS_NO_ANSWER_HOLDS=1` mints none.
A plain bind's copy of a record whose fn field holds a closure record (`h2 = o.h`) copies the
closure record with its slots, so the copy's store holds what its source's holds as well
(`Run::share_closure_captures`): the two cascades end one store, a double end the heap graphs
do not veto (`Run::copy_shared`) — the copy the copy rule refuses (`LOFT_NO_SETTLED_REFUSAL=1`,
cell `H-View-Drop/2879-a-copy-of-a-struct-whose-closure-captured-a-store-is-refused`;
`LOFT_RECORDS_NO_COPY_SHARES_CAPTURES=1` reads the copy as owning its own store only).  A copy of a call's answer whose source is freed takes over what the answer held (`Run::move_held`; `LOFT_RECORDS_NO_COPY_MOVES_HELD=1` leaves it).  An
ended store a named record's slot holds stays in the state, a record or not, so the second end
is seen (`LOFT_RECORDS_NO_SLOT_STORE_KEPT=1` keeps only the record ones).
A plain bind of a tuple local's member (`h2 = t.0`) is a projection of the tuple, copied where
the copy is observed (`@FR-B-Copy`); with that cure off (`LOFT_NO_TUPLE_MEMBER_PLACE=1`, cell
`B-Copy/2880-a-bind-of-a-tuple-member-copies-like-a-bind-of-a-field`) the binding aliases the
member, and the records report its read after the member's release (`use-after-end`).
The copy of a tuple a destructure or a tuple pattern reads (`(a, c) = t`) names, in each member
that borrows from `t`, the store `t`'s member names, so a read of `a` after `t.0` was replaced is
reported too (`LOFT_RECORDS_NO_TUPLE_VIEW=1` leaves those members unfollowed; cell
`B-Copy/3090-…` with `LOFT_NO_TUPLE_NAME_PLACE=1`).
A tuple held out of a tuple (`_tuphold_1 = s.0`) names the stores `s.0` names, joined, and so does
each heap member read off it.
The append that builds through a tuple member (`t.1 += [x]`) holds the member in an accumulator
and writes it back only where the member was absent; that put fills, so it ends no view and the
accumulator is not copied (`LOFT_NO_ABSENT_FILL=1` reads it as a reassignment, and the append is
lost: cells `T-Cons/1698-…` and `T-Cons/2253-…`).
A finding names the source line it was first seen at, and a re-free or a use after the end names
the free that ended the store (`(ended at line L by OpFreeRefIfDistinct(x))`).  Which statement
of a block is its value is one reading shared with the C writer
(`op_sets::is_release_statement`): a release after the value, a witness's with its reset
included, yields none.
A copy arm's source-free (F9c, F7-copy, R2b) and the keyed replace's (`OpReplaceKeyed`'s
trailing operands) release the answer's stores except those a reference argument holds after
the call, as both writers compare.  A callee that writes a fresh value through a `&` argument ends the caller's old store and binds the
argument to a new one — void- and scalar-returning callees and forwarded `&` calls included — while a plain parameter argument reports
`wrong-end` (`LOFT_RECORDS_NO_PARAM_WRITE_BACK_END=1` omits it); a sibling argument viewing an element of a vector that argument holds,
read by the callee after the write, is a use after its end (`LOFT_RECORDS_NO_SIBLING_WRITE_END=1`, `@FR-B-Ref-Reshape`); a closure
written through a `&` on every run leaves the one the name held with no release (`LOFT_RECORDS_NO_WRITTEN_CLOSURE=1`), and a
struct a call puts a closure in reads it where it is read (`LOFT_RECORDS_NO_PUT_CLOSURE=1`, `@FR-L-CapOwn`); a write inside a
branch joins the written and the kept state (`LOFT_RECORDS_NO_CALL_WRITE_BACK=1`, `LOFT_RECORDS_NO_BRANCH_WRITE_BACK=1`).  A read through a name
that may still point into a store ended on every path is a use after its end
(`LOFT_RECORDS_NO_STALE_READS=1`); the value `OpSetDbRef` writes into a slot is handed over, not
read (`LOFT_RECORDS_SET_DBREF_VALUE_USE=1`).  A call argument that is a value block answering a
variable (a null check's `{#ncr …; x}`, how a nullable local is read) reads that variable as the
bare spelling does (`LOFT_RECORDS_NO_TAIL_USE=1` counts the bare spelling only).
**The drop lease (`@PLN228` P9; `LOFT_RECORDS_NO_LEASE=1` turns it off).**  A type that owns a
droppable has a LEASE per value: its hook runs once.  The records follow, per path, the stores a
hook ran on (may and must), a hook guarded by `OpDistinctStore(v, w)` (settled except where `v` is
`w`), and where a lease moves: a record copy or an append hands its source's lease to the
destination (a displacement before a rebind, a tuple member's move — a member of a nested tuple
held whole reads what its holder names), and a re-mint gives fresh content a fresh lease.  A type
with no release function (a closure record that only borrows its captures) holds no lease, and a
free the code generator does not emit releases nothing.  A copy the code generator makes out of a
local takes its source's lease per STORE: a move while the source's store is freed bare, the
second drop where a hook still runs on it.  A copy of a MEMBER (`OpCopyRecord(OpGetField(w, …),
dst)`, or out of a block whose value is `w`, as a `!`-unwrapped call's) leaves `w` whole, so it
shares `w`'s lease: a hook on `w` after it is the second drop of the member.  Reported as `copied-lease`: that hook, and a copy
out of an argument or an element, of a type owning a droppable with no `OpCopy`
(`@FR-H-Lease`); a hook on a value its hand-off flag says moved; a return of a store every path
ran the hook on (`@FR-H-DropOnce`).  A hook that ran only where its store is not `w`'s
(`OpDistinctStore(v, w)`) spares the return temp too on the arm that answers `w` into it
(`answers_into`), so each arm of `return if c { f } else { g }` may release what `f` or `g` does
not hold.  Reported as `hook-twice`: a hook on a live store whose hook
already ran on every path since the current loop pass began, through any name of the store
(`hooked_this_pass`, cleared where a pass starts; `LOFT_RECORDS_NO_HOOK_TWICE_PASS=1` turns it off,
`LOFT_RECORDS_NO_HOOK_TWICE_NAMES=1` asks the hook's own name only) — the same question across a
loop's head is the opt-in `LOFT_RECORDS_HOOK_TWICE=1`.  Reported as `hook-unbuilt` (`store_records/unbuilt.rs`): a hook on the function's own return buffer on a path where no value was built in it (`LOFT_RECORDS_NO_UNBUILT_HOOK=1`); as `hook-lost`: a value emptied with no hook run on it — a call's vector, by the next call or at its scope's end, except where the backing is the store a closure record's slot holds, whose cascade runs them (`LOFT_RECORDS_NO_SLOT_OWES_HOOK=1`); the return buffer, for another answer; a record, by its next value (`LOFT_RECORDS_NO_OWED_HOOK=1`); a record behind a `&`, by a value written over it that nothing set aside (`LOFT_RECORDS_NO_WRITTEN_OVER=1`), and a value a closure's record takes over by a place in it (`Run::place_taken`, which also reports the `double-end` of a store taken in two slots, and the `use-after-end` of one two closure fields hold and one releases; `LOFT_RECORDS_NO_PLACE_TAKEN=1`); as `null-buffer`: a call handed a null buffer for its vector (`LOFT_RECORDS_NO_NULL_BUFFER=1`); as `read-emptied`: a vector emptied for an answer whose build reads it (`LOFT_RECORDS_NO_READ_EMPTIED=1`, `@FR-F-Ret`); as `parameter-answer`: a function that delivers into its buffer answers a list of a parameter its signature does not name, as an absent element handed back as it stands (`LOFT_RECORDS_NO_PARAMETER_ANSWER=1`, `@FR-F-Ret`).  And as `copied-lease`: an `OpFreeRef` of
such a store, a record's or a collection's (`Data::release_cascade_nr`;
`LOFT_RECORDS_NO_COLLECTION_HOOK=1` asks records only), no path ran the hook on (`@FR-H-Drop`), unless the store is a placeholder: minted into a
caller's call buffer, and answered by no call on any path here (the callee answered a store of
its own), it holds a record nobody built, as does a vector literal's backing no element was put in (`LOFT_RECORDS_NO_PLACEHOLDER=1` reads both as built).  An element copied out of such a backing shares its lease (`LOFT_RECORDS_NO_ELEMENT_LEASE=1` lets it be).
The answer of a call that is copied or appended whole hands its lease to the copy, and its buffer is
freed bare (`[mk(2), mk(3)]` of vectors; `LOFT_RECORDS_NO_COPIED_ANSWER_LEASE=1` leaves the lease there).
A stored reference's holder is rooted through field AND element reads (`b.hs[i].r = …`): an
element of a parameter's collection is the caller's record, so a reference written there naming
a record this frame releases is read by the caller after its end
(`LOFT_RECORDS_NO_ELEMENT_HOLDER=1` follows field reads only).  A callee that writes a
parameter's own record into another parameter — its return buffer (`fn made(w: Win) -> Mesh {
w.mesh(9) }`) or a `&` parameter (`m.win = w`) — carries that link to its callers
(`Carries::links`): at the call the holder argument names the store the linked argument holds,
and a local bound to the call's answer, or to a block whose value it is, names it too.  A `&`
argument (`OpCreateStack(m)`) is rooted at the variable it links.  A holder's own release — the
bare free, a cascade with no `drop` hook of its type — reads none of the records its references
name; a `drop` hook may, and is a read (`LOFT_RECORDS_NO_HELPER_LINK=1`,
`LOFT_RECORDS_RELEASE_READS_POINTS=1` turn each part off).  A refusal cell
(`@EXPECT_ERROR`) never reaches the program's close under `--tests`, so `own_sweep.py` cannot
score it; the compile-only report (`LOFT_LIFETIME_CHECK` with `--emit-image`) does.
A copy the code generator makes into a local lands in the store that local already names where
that one is live, and is minted only where the local is null (`alloc_record_at`), so a loop's
copy into one local is one store across its passes, as `OpDatabase`'s is
(`LOFT_RECORDS_NO_COPY_IN_PLACE=1` mints every copy).  The exception is a copy the writers make
after resetting the local's slot — the copy arm of a join bind (`OpBindOrCopy`), a witnessed
local's whole-value copy, a call copy not re-initialising a stashed store: it is a store of its
own on every pass, and an owner witness still naming the earlier pass's store names the older
generation, which its plain release ends (`LOFT_RECORDS_NO_RESET_COPY_FRESH=1` reads these in
place too).
A record built inside another variable's store (`r = OpPlaceRecord(h, …)`, `@FR-H-RefHome`) is
gone when that store is re-minted (`OpDatabase(h)` on a live store re-initialises it in place):
`r` names an ended generation from there, and writing it into a field is a use after its end —
every later read of that field finds the wiped record
(`LOFT_RECORDS_NO_REMINT_ENDS_PLACED=1` leaves such a record live).  The same re-mint ends the
record for every other name that may hold the store `h` alone holds (`@FR-O-Detach`): a binding
left naming a construction temporary's record, read after the temporary's next `OpDatabase`, reads
the cleared record (`LOFT_RECORDS_NO_REMINT_ENDS_ALIASES=1` leaves such a name live).  A KEYED
local's re-mint clears the whole store it names, since a keyed type has no place mint
(`Stores::mint_at_place` takes a vector wrapper only).  So a keyed name bound to an INLINE field
of another record (`x = OpGetField(r, …)`) ends that record: a local's is ended and read after
its end, and a `&` or by-value parameter's is a `wrong-end` of the caller's store.  A field read
through a stored reference (a closure's capture, `OpGetDbRef`) names the collection's own store,
and its re-mint is the replacement the write asks for.  The graph set follows the same re-mint from the names the
records ended (`LOFT_RECORDS_NO_KEYED_REMINT_ENDS=1` ends only the view).  A store key
that joins a live generation of its site with an ended one is correlated with the names its live
part holds, so an alias of one of those reads the live record and an alias of any other name reads
the end.
A bind that joins at run time, first or a reassignment, copies what lies in its witness's
store and adopts the rest, so a store the value names while another variable holds it (a branch arm's call that
answered into the frame's buffer) has both as holders, and a free through each is a second
free (`LOFT_RECORDS_NO_JOIN_ADOPT_HELD=1` reads every join as a copy).  The record a
parameter's stored reference names lies outside the witness's store unless the witness names
that record itself, so such a join adopts it, and the bound local then names the caller's
record (`@FR-H-RefHome`; `LOFT_RECORDS_NO_JOIN_ADOPT_SLOT=1` reads it as copied).
A native is read by its declaration: `-> T[p]` answers a view of parameter `p`, and a public
native none of whose parameters holds a store answers a store of its own; any other native's
answer is not followed (`LOFT_RECORDS_NO_NATIVE_ANSWERS=1` follows none).
A `par` row (`n_parallel_buf_get_ref`) of a worker answering its element (summary `Arg(0)`) is a
record of the vector the loop's `n_parallel_queue_ref` names, until `n_parallel_buf_drop_ref`: a
free of the row ends that vector.  Which loops a path is inside is part of its state
(`State::par_open`, every result kind), so an exit reached with one's results standing is a leak
(`LOFT_NO_PAR_EXIT_DROP=1` lowers such exits).  An arm of a `parallel` block is a
function of its own, followed as any other; one written out in the body is a leak (`Run::par_arms`,
`LOFT_NO_ARM_BODY=1`).  A row of a worker answering a store of its own lives in the
par buffer, which the records do not follow, and stays unknown.
A write through a `&fn` parameter hands the closure on, and outside a loop a later read of the
link names it (`LOFT_RECORDS_NO_LINK_READS_WRITE=1`), so `OpFnRefDetachShared(old, new)` nulls
`old` where both name that one store (`LOFT_RECORDS_NO_DETACH_SHARED=1`); a second write through
the link gives a closure the frame wrote there before back to the frame, which releases it
(`LOFT_RECORDS_NO_LINK_TAKE_BACK=1`).
A fn-ref's `OpDropFnRef` runs its record's cascade (`LOFT_RECORDS_NO_DROP_FNREF_CASCADE=1`): it ends
the capture slots the record type's live `_OpDropAll` frees (none for a retired one), except under the
emitter's stand-down guard (`if OpDistinctStore(OpFnRefClosure(f), …)`) or while another name may hold the
record (a `___clos_N` the frame releases, or a copy `k = h`), where that release, or the detach, decides it.
A local `&fn` link (`pd: &fn() = &g`) is followed like a link to a record (`LOFT_RECORDS_NO_FN_LINK_INSTALL=1`).
The shared detach also nulls a copy (`k = h`) wherever both names must-hold every store they
name.
A store keeps `ended` (the names pointing into it on EVERY path where it is freed) and its MAY twin
`stale` (on SOME such path); a re-free through a name that only MAY name the store needs the name in
`stale` — a name rebound or reset on the paths that freed it is no second free.  An alias made
after the end enters `stale`; unknown is every name (`LOFT_RECORDS_NO_STALE_NAMES=1`).
A loop's first three passes are analysed one by one, each from the state the pass before
left, before its head joins them (`LOFT_RECORDS_PEEL=<n>`; 1 joins after the first pass): a
buffer rotated through two passes and freed on the third is a use after end only there.  The two
arms of a branch start from one state, so where one arm minted at a site and the other did not,
the other's current store is renamed older before they join, and a current key names one
generation on both sides (`LOFT_RECORDS_NO_GENERATION_ALIGN=1`); a loop's head and its exits
are not renamed, as on each path the current key already names the latest store.
A store keeps a COVER: the variables that, on every path where it is live, name every live store
under its key (an older generation stands for several).  A bind adds its name and a rebind drops
it; a capture slot, a record field or a hand-over makes it unknown.  A certain free that empties
it leaves the key not live: its names are all freed (`LOFT_RECORDS_NO_COVER=1`).
A tuple value no tuple local takes (a function's answer, an argument) hands on what each member
names, and a later free of one is a `wrong-end` (`@FR-L-CapOwn`).  The heap graphs do not follow
a tuple's members (their value register reads unknown there), so they veto no finding about a
store a handed tuple names.  The compiler's cure is a frame that delivers a returned tuple's
closure members (`collect_tuple_fn_members`); `LOFT_NO_TUPLE_FN_DELIVERY=1` switches it off.
A tuple whose fn members are lambdas, fn locals or fn answers answers the closure records it
carries, and a tuple local bound from it holds them: a read of its fn member names what the
tuple names, and a whole bind nothing releases is a `leak` (`@FR-L-CapKeep`).  The
compiler's cure is a fn local per member, `__tfn_<t>_<i>`, that the frame's fn-local rules
release (`tuple_fn_mirror`); `LOFT_NO_TUPLE_FN_MIRROR=1` switches it off, and
`LOFT_RECORDS_NO_TUPLE_FN_FRESH=1` reads such an answer as holding nothing.  A fn-ref that
stands down (`OpFnRefDetachShared`) while null on some path stands down there too: a null
fn-ref releases nothing (`LOFT_RECORDS_NO_DETACH_NULL=1` asks for the store alone).
Where the other name holds exactly one store the standing-down fn-ref MAY hold among others (a
branch's binding, `pick = if c { fwd } else { fwd2 }`), the fn-ref names that store on no path
after it and keeps the rest (`LOFT_RECORDS_NO_DETACH_PART=1` reads it as keeping every store).
Where the other name holds that one store or one the fn-ref does not (null, a caller's) while it
holds it on every path, the two are its alternative holders: a release of the fn-ref ends it only
where the fn-ref still names it (`LOFT_RECORDS_NO_DETACH_MAYBE=1` keeps the fn-ref a certain
holder).  A guarded free whose witness is a fn-ref's closure record (`OpFnRefClosure(c)`, a join
capture's) declines where that record may be the store (`LOFT_RECORDS_NO_CLOSURE_WITNESS=1`
reads the witness as naming nothing).
A tuple member's free retires every work-ref an assignment made that member's claimant, where it
still names the store (a loop drops the per-assignment claimant, `tuple_claimants`;
`LOFT_NO_CLAIMANT_DISARM=1` leaves them naming it), and runs ahead of its claimants' releases
(`LOFT_NO_CLAIMANT_ORDER=1` keeps registration order).  What a call answers in a tuple INSIDE a
tuple, and what it may only hand back in any tuple, belongs to the work ref that holds it, never
to the tuple (`LOFT_NO_TUPLE_MEMBER_HOLD=1` leaves it without an owner).
A keyed walk's snapshot release (`OpFreeScratch`) is a use of the store the snapshot names, and
the scope sweep releases every snapshot before anything else it frees; `LOFT_NO_SCRATCH_FIRST=1`
keeps the registration order, which freed a walked `__lift_N` ahead of its snapshot on a `return`
out of the walk and in a format walk.
A nullable slot read off a call's answer (`f().0` of a `(S?, …)`) binds the call to a
function-scope work ref the view names, and a binding of that view is guarded by it as by a
lifted call; `LOFT_NO_SLOT_CALL_OWNER=1` leaves the call inline, where its lifted
temporary was released before the view was read and the `??` over it freed the view as an owner.  A collection a fn-ref call delivers into
a local that another assignment binds to a view gets a lift temporary as its owner, and the
local views it (`scan_set`); `LOFT_NO_CALLREF_LIFT=1` makes the local its owner again, whose
displaced free then releases the view's temporary store.  A nullable value stored into a
declared dense local keeps what it borrows (`dd: S = o.opt` views `o`);
`LOFT_NO_REPR_KEEPS_DEPS=1` types the local as the bare declaration, an owner.  An inline
`??` is lifted into an owner only where its subject temp owns nothing (loft#879's leak); <!-- doc-lint: ok -->
`LOFT_NCC_LIFT_BESIDE_OWNER=1` lifts beside a subject temp that owns the store too.  The
interpreter's reassignment copy goes into a fresh store wherever the displaced store waits
for its stashed free; `LOFT_NO_STASH_FRESH=1` writes into it, and a null answer then frees it
twice.  A captured local that only names its backings' stores stands its frame-end release
down (`rebound_captures`); `LOFT_NO_BACKED_CAPTURE_STAND_DOWN=1` keeps it beside theirs.  The
first bind of a record local assigned again later, from a value branch of whole variables, is
written out per arm as a reassignment is (`scan_set`'s `writes_out`);
`LOFT_NO_MULTI_FIRST_WRITES_OUT=1` keeps the per-arm lift the binding borrows.  A
reassignment copied into a fresh store keeps the local's old store protected across the copy
when the value reads the local (`ReBind::protects_old`, one answer for the code generator and
the records, beside `ReBind::copies_into_fresh`); `LOFT_NO_FRESH_PROTECTS_OLD=1` leaves it out,
and the copy's source-free and the stashed free both release it.  A reassignment copied from a
call that moves the local in (`t = f@mv(t)`) resets the local only after the call and copies
into a fresh store, unprotected, since the moved store is the callee's
(`ReBind::resets_after_call`); `LOFT_NO_MOVED_FRESH=1` resets it before the call, and the
records report `reset-read`.  A literal buffer adopted by
an owning local that is assigned again takes no scope-exit free (the local releases its store
on every path) — a local renamed onto the return buffer included, which releases at exit
through its entry witness, and a local the exit returns, which the return releases;
`LOFT_NO_REBOUND_ADOPTER_DISARM=1` keeps the pairing, `LOFT_NO_RETURNED_ADOPTER_DISARM=1` the
returned local's.  Such a renamed
buffer, rebound from a call that reads it, copies the call's answer where the copy lands in a
fresh store (`re_arm`); `LOFT_NO_BUFFER_FRESH_COPY=1` binds it plainly, aliasing what the call
answered.  A branch arm delivering a vector local into the return buffer frees only the
local's OWNING deps (`materialize_vector_arms_collect`); `LOFT_ARM_FREES_VIEW_DEPS=1` frees a
view dep too.  A tuple bound from a value branch — a `match` block ending in its `if` chain
included — joins its arms member by member, a `null` member blocking nothing
(`branch_tuple_call_mints`); `LOFT_NO_MATCH_TUPLE_JOIN=1` reads only a bare `if`, and
`LOFT_NO_NULL_ARM_TUPLE_JOIN=1` lets a `null` arm leave the member unjoined.  A `&` link
argument (`OpCreateStack(u)`) is protected across a copy's source-free as the store it reaches
(`protectable_ref_args`); `LOFT_NO_LINK_ARG_PROTECT=1` skips it, and the set reads complete while
protecting nothing.  A tuple argument's heap members are a callee's to hand back too: a tuple
literal protects each member's root, a member built inside the literal hoisted to give it a name
(`lift_tuple_call_members`), and any other tuple leaves the set incomplete; a call's result borrows
what the tuple's members borrow (`resolve_deps`); and the records read a member of a tuple
parameter as the caller's store.  `LOFT_NO_TUPLE_ARG_COVER=1` skips the tuple (the copy's
source-free releases the member its holder frees again), `LOFT_NO_TUPLE_ARG_DEPS=1` reads it as
borrowing nothing (a vector result adopts the member's store), and `LOFT_NO_TUPLE_ARG_NAME=1`
leaves the member unnamed (a callee's mint leaks).  A call result lifted as the value of a stored
reference is that record's home and lasts as long as the holder, not the block the write stands in
(`home_lasts_as_its_holder`); the records read a lift the function frees as the record's owner and
a holder handed to a call as a read of the records its references name.  `LOFT_NO_REF_HOME_LIFT=1`
keeps the block's scope: a literal built as a call argument releases the record before the call.  An explicit `return p` of a `&` parameter records the borrow as the tail
`{ p }` does; `LOFT_NO_RETURN_LINK_BORROW=1` declares the return fresh.  A generic instance
whose return leaves are its parameters through a mutual recursion over another generic
(`pick` → `pick_again` → `pick`) declares their borrow, as its concrete twin does
(`ViewWalk::template_call_views`); `LOFT_NO_TEMPLATE_CALL_VIEW=1` declares it fresh.  A
reassignment from a call that reads the local and answers a borrowed view copies where the answer
can never be the local's own store (`re_arm`); `LOFT_NO_FRESH_COPY_OF_VIEW=1` keeps the plain
pass-through.  A fresh-returning generic instance copies a NULLABLE parameter it hands back too
(`copy_param_returns_of_fresh_instance`); `LOFT_NO_NULLABLE_PARAM_RETURN_COPY=1` hands it back raw.
It copies every returned part of a store the instance keeps as well (`views_kept_store`): a member
of a tuple or a record, by whatever name, arm, block or handed-back call it reaches the return.
An owning record local rebound from a value that reads it and answers a view (`x = x.next ?? y`)
copies into a fresh store (`re_arm`, and the C writer's `reading_view_copy`, one test:
`bind_lowering::answers_a_view_to_copy`); `LOFT_NO_READING_VIEW_COPY=1` binds the view.  A diverging
coalesce bound in its buffer's own scope (`q = mq(4) ?? return`) frees `q` only where it names a
store other than the buffer; `LOFT_NO_COALESCE_SAME_SCOPE_WITNESS=1` frees both.  The same holds where the coalesce ends a
value block (`x = { f()! }`); `LOFT_NO_NESTED_COALESCE_WITNESS=1` frees both there.  A null test of a temp's
field (`Holder.parse(t).rows == null`) reads it in place, the temp's lift owning the store;
`LOFT_NO_NULL_TEST_PROJECTION_VIEW=1` captures it in a work-ref that frees it again.  The records
read an operator answering a heap value from a text (`OpCastVectorFromText`) as a mint.  A
struct-enum's null test (`OpRefIsNull(x) || tag(x) == 0`) rules out, on its absent side, every
store whose tag the path wrote a present variant into (a variant literal's `OpSetEnum`), so a
rebind under `if cond == null` loses no record an earlier pass built;
`LOFT_RECORDS_NO_TAGGED_NULL_TEST=1` keeps them.  A `__nullable<S>` pick's tag test
(`OpGetEnum(x, 0) == 0`) rules its absent side out where every store `x` names had a present
variant written on the path, so a whole write through a nullable link (`cur = L { … }`) drops no
copy at the pick's sentinel arm; `LOFT_RECORDS_NO_ENUM_TAG_TEST=1` follows both arms.  A link
write reads the store the link
named AFTER evaluating the value, so a value that re-mints the site in a loop is not mistaken for
the store it replaces; `LOFT_RECORDS_LINK_OLD_BEFORE_VALUE=1` reads it before.  A collection null test decides where the tested
value can name only null, a tuple's collection member included (`OpVectorIsNull(t.0)`), so a
lazily built keyed member is followed to the member it is handed to; `LOFT_RECORDS_NO_EXACT_NULL_TEST=1`
decides nothing there.  A literal
buffer adopted by a renamed return buffer that is assigned again takes no free, its guard against
the return included (`pair_literal_buffers`); `LOFT_NO_GUARDED_BUFFER_DISARM=1` keeps the guarded one.
A
record update built in a temporary (`Unit { hp: …, ..u }` as a value) gives the temporary a store
of its own and copies the base in, which on a return buffer is the caller's store, refilled
(`parse_object_update`); `LOFT_NO_UPDATE_TEMP_COPY=1` binds a whole-variable base instead, which
named onto the buffer freed the caller's store (the records: `store-wrong-end`).  A call
join whose base is a TUPLE argument is witnessed by the tuple's one heap member
(`use_analysis::join_witness_member`, read by every writer); a tuple with several has no single
witness and is copied.  `LOFT_NO_TUPLE_JOIN_WITNESS=1` compares against the tuple slot, which
holds no store: the records report the re-free (`store-re-free`, "a join's witness is a tuple").  A
fn-ref whose closure record a return releases inside its arms (`free_record_in_omitting_arms`)
takes no release of its own at that return (`if pick { return a; } return b;`);
`LOFT_NO_ARM_RELEASED_FNREF_STAND_DOWN=1` releases both.  That arm release is placed once per
`return`, by the return's own sweep: the body's tail sweep leaves an explicit `return` alone
(`LOFT_NO_RETURN_ARM_SWEPT_ONCE=1` places it a second time).  The records read the second
release as a free of the null its first left (every free of a variable resets it, `resets`), and
both backends reset to the whole null, `rec` included, so the hook its null test guards does not
run on the freed record.  A `match` of lambdas carries every
arm's closure record in its deps, as the `if` twin does (`arm_join_type`);
`LOFT_NO_MATCH_ARM_RECORD_DEP=1` keeps only the first arm's, and the fn-ref's release then pairs
with that record alone.  A template arm's record is its builder's (`__fmt_N`), so the join
borrows it there too; `LOFT_NO_MATCH_ARM_TEMPLATE_DEP=1` makes the join its owner, and
the binding and the builder both release it.  A collection
coalesce read inline (`(g ?? nr_h(i))[i]`) lifts its fallback call into a `__lift_N` inside the
arm (`Scopes::lift_owned_coalesce_arm`), handed off where the outer call consumes it;
`LOFT_NO_COALESCE_ARM_LIFT=1` leaves the call inline, and a keyed fallback leaks.  A discharged
call answering a keyed collection (`f()!`) is held by a work-ref the frame releases
(`null_coalesce_exit`); `LOFT_NO_KEYED_DISCHARGE_OWNER=1` leaves its store to no name.  A keyed member a destructure
binds (`(a, b) = (mk(1), mk(2))`) is copied into the local's own store (`keyed_member_bind`);
`LOFT_NO_KEYED_MEMBER_COPY=1` binds the tuple's handle, which both release.  A write through a link
to an absent keyed collection makes the link no store (`keyed_local_materialise`);
`LOFT_NO_LINK_WITHOUT_STORE=1` makes one, which nobody releases.  A discharged keyed
answer of a call through a function value (`f(1)!`) is lifted as the call read inline is
(`inline_struct_return`); `LOFT_NO_KEYED_VALUE_DISCHARGE_LIFT=1` leaves its store to no name.  A
captured view that is copied (`@FR-H-Materialise`) depends on the frame's buffer, and the closure's
record releases it (`note_materialised_backing`; `LOFT_NO_CAPTURED_COPY_BACKING=1` lets both
release it).  Where
the fn-ref lift makes a local a view (`v = h(k)`), an append backing the local's guarded mint
marked never-free releases its own store again (`scan_set`); `LOFT_NO_LIFT_BACKING_FREE=1` keeps
it never-free, and the C output leaks it.  A record of another type
than the return is never promoted onto the return buffer (`classify_ret_promotion_inner`: the
container a projection tail reads stays an inner work-ref); `LOFT_NO_RET_TYPE_MATCH=1` promotes
it, and the caller's buffer is freed under a record of the wrong type.  The reference delivery
asks the same question (`ls_can_be_record_buffer`), of a named local too (a `[a, ..]` binding of a
nullable element is a `__nullable<S>` record): such a container is no candidate, so the tail
is copied into the buffer and the container freed at exit; `LOFT_NO_RET_CONTAINER_COPY=1` keeps it
a candidate, and a `??` tail answering its default leaks the container (`def(e, 0).ts[i] ?? TyV`).
A vector field replaced from a
projection whose type carries no dep (a destructured tuple member, `(s.n, s.t, s.v) = trio(…)`)
copies it into the staging temp as a typed projection does (`__p154_rhs`);
`LOFT_NO_UNTYPED_PROJECTION_COPY=1` stages the projection itself, which the temp then frees.
A returned keyed collection that is a field of a local record is copied into a local of its own
before the record's free (`keyed_local_field_copy_out`); `LOFT_NO_KEYED_FIELD_RETURN_COPY=1`
returns the field itself, which the records report as a read by the return after the store's end.
A generic instance returning a COLLECTION through a local bound whole from its parameter
(`s = x; s`) declares the borrow its concrete twin does, since a collection's whole bind shares
the store (`collection_return_views_whole_binds`); `LOFT_NO_COLLECTION_LOCAL_VIEW=1` declares it
fresh, and the caller frees its argument's store twice.  A keyed work-ref whose null init mints
a store owns it whatever its deps name (`get_free_vars`, `keyed_owner`);
`LOFT_NO_KEYED_WORK_REF_OWNS=1` reads it as a view, and the store leaks.  Last-use reclaim,
moving a backing's null init down to its build, drops the free of that backing from an early
return ahead of the build, where the store does not exist yet (`lastuse_reclaim`);
`LOFT_RECLAIM_KEEPS_EARLY_FREES=1` keeps it, and the return frees whatever the slot held.
A `??` read inline whose default is a literal built in a function-scoped accumulator
(`ch(h() ?? [])`, `__kvb_N`) lifts the join with the accumulator as its witness: the lift frees
only where it holds the subject's store, and the accumulator keeps its own store for the
function's life (`Scopes::lift_set`); `LOFT_NO_NCC_LITERAL_WITNESS=1` frees the lift plainly,
and the accumulator's exit free releases that store again.
Where every leaf of a lift's value is a store one of its guards names (the accumulator, a
projection of the join witness) and nothing rebinds those variables before the lift ends, the
guards decline on every run, so the lift emits no hook and no free (`Scopes::lift_frees_nothing`,
`scan::lift_store_leaves`); `LOFT_NO_LIFT_LEAF_GUARDS=1` emits them.
A lifted call whose projection ends an ARM of a binding's value (`d = if c { mk(5).x } else {
fresh(6) }`) moves into the binding: the lift is reset behind the bind and the binding releases
plainly on every path (`scan_set`'s lift view move, `arm_tail_names_store_of`).  A lift the value only reads through a call answering a
store of its own (`np(mk(0))`) stays the lift's; so does a hooked type, and a witnessed, captured
or borrowing binding.  `LOFT_NO_LIFT_VIEW_MOVE=1` keeps the view; the binding's frees skip it.
A rebind of a binding that views a lift first nulls it where it names the lift's store, so the
displaced free finds nothing; a never-free binding (an owner witness's, a view: `re_bind`'s
`owned_ref`) lets go of nothing.  `LOFT_NO_LIFT_VIEW_NULL_SKIP=1` lets it go regardless.
The same holds for a viewer whose ownership is decided per rebind: on the closed program, a
let-go whose rebind `re_bind` answers with no displaced free, a plain bind or a slot-resetting
copy, is removed (`opt::viewer_let_go`); `LOFT_NO_VIEWER_LET_GO_CUT=1` keeps it.
A witness release (`@FR-O-Witness`) where the witness holds the null sentinel on every path
does nothing and goes with its store test (`opt::witness_null`, a forward fact; a whole-local
bind of the owner ends it, for the C writer's deferred copy; `LOFT_NO_WITNESS_NULL=1` keeps it).
A displaced free frees nothing where the slot holds no live store at the bind, and
`bind_lowering::re_bind` answers none for both writers: where the slot gets one store per frame
(one non-null bind outside every loop, no other write but a reference's null bind or a free;
`LOFT_NO_BOUND_ONCE=1`), and where its last write on every path is a reference's null bind or a
plain `OpFreeRef` (`released_binds`; a stash only at a plain bind; `LOFT_NO_RELEASED_BIND=1`).  A
vector's, keyed or tuple null bind mints a store.  A free's witness goes where it is a temporary
whose store reaches the local only through that bind, outside every loop (`sole_uses`): it cannot
hold the displaced store, so the free is plain (`LOFT_NO_SOLE_WITNESS=1` keeps the test).
A stashed free goes plain where the value can never name the stash.  After a copy arm (R2c,
R2d) with no entry or buffer witness, the local holds a store minted while the stash was held,
or null (`Codegen::free_stashed_after_copy`, a bytecode-writer choice; `LOFT_NO_FRESH_STASH_FREE=1`).
At a plain bind of a nullable local stashed only for its null, the value reads neither the local
nor a view of it, may not alias it, and no witness can hold the stash (`ReBind::stash_distinct`;
`LOFT_NO_STASH_DISTINCT=1`); the same where the value reads the local but is a store it mints
(the oracle's `Owned`, no S1 call; `LOFT_NO_STASH_DISTINCT_MINT=1`).  The records end every store
such a free's stash names, and the shapes free the old node where the value can be that store
(it reads the local, or the records ended a store it names), so a plain free the value does name
reads as a use after end.  A call handed the local as its return buffer, whose callee answers
that buffer on every exit (`use_analysis::answers_its_buffer`, which is the reuse summary
`opt::buffer_guards::answers_live_buffer`: the buffer found by the attribute's name, a result
local renamed onto it included), gives the local back its own store or one minted into its
null: there is no stashed free (`LOFT_NO_S1_STASH=1`).  A wrong answer there is a leak the
records cannot prove, since the value may still name the old store; the run's leak check is its
guard.
A call rebind whose free goes first with the call's hidden return buffer as its witness
(`d = mk(i)`, `FreeRefIfDistinct(d, __ref_N)`), or a nullable local's stash taken for its null
alone (the value reads neither `d` nor a view of it, may not name its store, and `d` is no
witnessed local), hands the local itself as that buffer, when the buffer is the call's alone (its other mentions only release or compare a store that stays null)
and the handed bind takes no free: `if OpRefIsNull(d) null else OpClear(d, tp); d = n_mk(i, d)`
(`opt::rebind_buffer`, ahead of the let-go cut).  The clear releases what the old record owns
before the callee refills it (`@FR-H-ClearRelease`'s record clause); without it every text or
element the callee writes is one more record in the store.  `LOFT_NO_REBIND_AS_BUFFER=1` keeps
the hoisted buffer, `LOFT_NO_REBIND_NULLABLE_AS_BUFFER=1` keeps it for a nullable local; `LOFT_TRACE_REBIND_BUFFER=1` names each candidate and the gate that kept it.
A keyed TUPLE MEMBER is the tuple's to release: a null member's materialise (`t.0[k] = …`)
mints through an accumulator that owns nothing (`Parser::keyed_place_materialise`,
`LOFT_NO_TUPLE_PLACE_VEHICLE=1` keeps it an owner), and a null literal member a later member
write fills is paired as a sole owner, so `member_write` releases what a write displaces and
disarms the work-ref or literal accumulator that built the new value (`member_mint`);
`LOFT_NO_NULL_MEMBER_OWNED=1` leaves it unpaired, and the work-ref frees the member again.
A `??` over a call answering a boxed TUPLE (`first(v) ?? (S { … }, 0)`) types the heap members
of its result as views of the subject temp, as a record result is (`frame_view_of`);
`LOFT_NO_NCC_TUPLE_VIEW=1` leaves them owning, and the binding frees a field of the box the temp
frees.  A value branch whose every arm is such a call (`(if c { f() } else { g() }) ?? d`) is an
owned subject as a bare call is (`every_tail_is_an_owned_call`); `LOFT_NO_NCC_BRANCH_SUBJECT=1`
reads only a bare call, and the unbox work-ref and the binding both free the box.
A value branch whose arm is itself a `??` (`p = if c { f(n) ?? P { … } }
else { P { … } }`) keeps the value form at a first bind of a local assigned again later
(`every_arm_tail_is_var`), so the closure build that captures it hands every store of that
`??` to its owner slot; `LOFT_NO_WRITE_OUT_NCC_ARM=1` writes the bind out per arm, and the frame
frees the `??`'s stores under the escaping closure: the records report a closure record handed
back whose capture slot names a store the frame already released (`leaving_captures`).
A collection walk or `as iterator<T>` cursor whose source place is replaced during the walk
(with `=` inline, through a `&` or holder callee, or through `CallRef`, or by a same-key insert
into the keyed collection holding it) copies the source into a store of the walk's own
(`Parser::isolate_replaced_walk_sources`, `@FR-I-Replace`): at the first statement that replaces
it where the body replaces it in sight (`isolate_at_the_replace`; a vector's store is made empty
before the walk and filled there, a keyed collection's made there), else at walk start.  The frame frees it at the walk's end, as a
local of the walk's block.  The records read the switch (`walk switch`, guarded by the walk's
`__walk_rep_N` flag) as the walk moving onto its copy on every path past the guard, since the
guard skips it only where an earlier pass made it; the copy's fill inside the switch replaces
no collection a walk is on.  The round's item still names the store the replace releases: a body that
gives a new value to a local that may hold the walked collection splits the item
(`Parser::disturbance_in`), which then takes its copy; without the split the records report its next
read as `store-use-after-end`.  `LOFT_NO_WALK_REPLACE_COPY=1` skips the copy, and the records follow a snapshot scratch (`n_hash_sorted`, `n_radix_sorted`,
`n_spatial_range`, `n_trie_prefix`) as placed in its collection's store so `OpReplaceKeyed`
(inline or through a `&` callee) ends the scratch's generation (`use-after-end`).
An inline generator or cursor handle argument (`step(gen())`, `step(held().v as iterator<T>)`, or
`(gen(), 1)`) is lifted into a `__lift_N` holder (`Scopes::inline_generator_return`, `@FR-G-Hold`);
`LOFT_NO_INLINE_GEN_LIFT=1` leaves the handle unlifted, and the records report `leak` on an
unlifted generator call at a non-generator callee (`check_unlifted_inline_generator_arg`).

A stored reference only points (`@FR-H-RefHome`): the holder the place is rooted at (`h`,
`h.f`, a struct enum's variant inline in `h`, the collection an element temporary was made in,
`Run::element_hosts`) records the store it names, a copy of the holder — a record's, a whole
collection's, `k = h`, a call answering `h` — points where its source did (`carry_points`), a
callee's copy between two arguments does so at the call (`Run::carries`, from the callee's
`carried`), and `OpEvacuate` drops the home's store from it.  The heap graphs follow no stored
reference, so they veto no such finding (`points_found`).  A holder that leaves the frame — a parameter, the return buffer, the variable handed
back — still pointing at a store the frame released is a use after end (`leaving_points`);
`LOFT_NO_REF_HOME=1` re-creates it.  A compiler temporary the frame frees, plainly or against the
variable that may have taken its store, stays the owner of a record a reference is written from:
`LOFT_NO_STAGED_REFERENCE=1` writes a reference to such a copy, and it reads as leaving.  A callee
makes its answer anew in the buffer it is handed, so what that record referred to before is gone
and what the call linked into it stays when the answer is bound to the buffer's own variable
(`h = f(s, h)`, `Run::refilled`).

A closure record HOLDS what it captures: each capture slot, keyed by the record's store and
offset, keeps the captured value, and the captured stores are handed on only when a value
naming the record leaves (a return, a store into another owner).  Which record owns a capture
is a per-run fact (`@FR-L-CapOne`) the code generator settles at each return by emptying the
slots of the records that stay, so the records read that choice instead of guessing it.  A
record built inside another store (a fn field) takes its captures over at the capture, unless
its cascade never frees that slot: two closures written into one fn field share the field's
union record type, so each borrows a store they all capture and the frame keeps its release
(`@FR-L-CapOwn`; `LOFT_NO_SHARED_SLOT_FRAME_RELEASE=1` demotes all but one owner, which marks
the TYPE's slot borrowed for the owner too, and the store leaks).  The records hold such a
capture (`LOFT_RECORDS_NO_BORROWED_CAPTURE_HOLD=1` hands it over, and that leak reads clean).  A
store the frame writes, at its release, into a slot the cascade of the record its fn field holds
frees (the exit hand-over, `OpSetDbRef(OpRefFromChildRec(field), off, v)`) is handed to that
record (`LOFT_RECORDS_NO_EXIT_SLOT_HAND=1` keeps it the frame's, a leak on a path the host is
dropped).  The cascade of the record a fn field's rewrite displaces (`___oldrec`) is no drop of
the host's store, which the frame may still return (`LOFT_RECORDS_NO_DISPLACED_NOT_HOST_DROP=1`
counts it as one).  After a call that writes a fn field of a struct again, a record local built in
that field may name a released record, and an identity test of it is a leak: a record minted in
its place matches it (`LOFT_RECORDS_NO_STALE_IDENTITY=1` turns it off).  Where
the frame frees a capture only on the paths a record does not hold it, the records keep the
correlation: the records at least one of which names a record wherever the store is live, and
those null there.

The closure records' releases, each switch bringing back one second free (doc strings in
`keys.rs`):

- `LOFT_NO_HELD_FN_SKIP_FREE`, `LOFT_NO_VALUE_NAMES`, `LOFT_NO_ONE_CAPTURE_SLOT` — a captured fn-ref's record released by the cascade and the frame; by two records that each captured one value of a local; a captured store released by each slot of one record that names it.
- `LOFT_NO_FIELD_WRITE_RELEASE`, `LOFT_NO_CALLED_ARGUMENT_ANSWER`, `LOFT_NO_LENT_CLOSURE_COPY` — a fn field written again leaves the record it replaces unreleased, and an unnamed answer of a call that was lent a closure is released by nobody (leaks).
- `LOFT_NO_BORROWED_DISPLACED_STRIP` — a borrowing record keeps its parse-time displaced release; `LOFT_NO_FN_VALUE_TAIL_LIFT` — no closure record, but the answer of a function value, released by nobody or twice.
- `LOFT_NO_NULL_SLOT_GENERATION` — two builds over one null local never group; both own it.
- `LOFT_NO_EVERY_BUILD_BACKING` — only the last build's backing is handed to a record.
- `LOFT_NO_STAYING_JOIN_CAPTURE_BORROWS` — a staying record owns a join-bound capture rebound later.
- `LOFT_NO_PASS_END_BACKING_DETACH` — a pass-end record release leaves the frame backing in place.  `LOFT_NO_PASS_HANDOVER` — a pass fills, or frees, what a kept or returned closure took.
- `LOFT_NO_PASS_END_CAPTURE_LET_GO`, `LOFT_NO_LOOP_RETURN_KEEPS_CAPTURES`, `LOFT_NO_ONE_CAPTURED_BACKING`, `LOFT_NO_CAPTURED_CLOSURE_COPY`, `LOFT_NO_LOOP_FN_NAMES`, `LOFT_NO_FRAME_HOST_BORROW`, `LOFT_NO_CAPTURED_FN_CONDITIONAL_RELEASE`, `LOFT_NO_DISPLACED_CLOSURE_RELEASE` — a dropped pass's record frees what the frame holds; a `return` in a loop frees what its closure captured; a captured vector bound again on some passes keeps two backings, and the exit frees the captured one; a closure kept from a loop shares the plain closure it captures, and both release it; a closure name bound in two loops is one local, and each loop's closures release what they captured; a closure in a struct that stays in the frame releases its captures with the struct, and the frame releases them again (seen where the struct's cascade runs, `LOFT_RECORDS_NO_HOST_CASCADE_END=1` reads that cascade as ending nothing); a closure captured by one that is built on some paths only is released nowhere on the others (seen where the frame built it, not where a call answered it); a closure an assignment displaces is released by nobody (a leak, seen where the call's closure is followed, `LOFT_RECORDS_NO_DISPLACED_FN`).
- `LOFT_RECORDS_NO_ARGUMENT_BUILD=1` — a closure built as an argument that the answer captures counts as the bound name's own.
- `LOFT_NO_PASS_END_VIEW_RESET` — a closure is held against the record a pass released.  `LOFT_NO_NULL_ARM_RELEASE` — a null arm in a loop drops what the last pass made.
- `LOFT_RECORDS_NO_FIELD_CAPTURE_FREE=1` — a closure released through a struct's field keeps its captures live; `LOFT_RECORDS_NO_HOST_VETO=1` — a finding on such a closure asks the graphs under its own name only.
- `LOFT_NO_LET_GO_ENTRY_INIT` — a let-go at the end of a statement reads a lift that no path has written (an unwritten read).
- `LOFT_NO_MIXED_NAME_BORROW` — a name given a closure built in the frame on one path and a call's on another releases the built one, and its record local releases it again (all of it with `LOFT_NO_KEEP_MOVE`).
- `LOFT_NO_REPLACED_BUILD_LET_GO` — a closure of the frame that a call's replaces on some paths is released by its name and by its record local on the others.
- `LOFT_NO_CAPTOR_LEAVER` — the frame releases a capture that a returned closure holds through another, or that the one a name was given on this run holds.  `LOFT_NO_MIXED_NAME_RELEASE` — a name that held a call's closure is released by nobody.
- `LOFT_NO_LOOP_CAPTURE_COPY` — a closure kept from a loop and the frame, or two closures of one pass, both release one value.  `LOFT_NO_STAYING_BORROWS_BESIDE_OWN` — the closure of a struct that stays releases what the frame releases.  `LOFT_NO_CAPTURED_LOCAL_COPY` — a captured local's record releases the vector its element came from.  `LOFT_NO_CAPTURED_BIND_COPY` — a captured local's record releases the argument a call answered a place of.  `LOFT_NO_BUILT_RECORD_LEAVES` — an exit releases the closure it returns.
- `LOFT_NO_CAPTURED_COPY_BACKING` — a captured copy of a container's vector lies in a buffer the record and the frame both free.
- `LOFT_NO_ARM_WRITTEN_JOIN` — a written-out branch is not read as a join of its arms' stores.
- `LOFT_NO_RECORD_SNAPSHOT_RELEASES` — a build releases a displaced slot the snapshot also releases.
- `LOFT_NO_SNAPSHOT_KEEPS_REFILL` — a snapshot rebuild releases a capture the record takes again.
- `LOFT_NO_STAYING_RECORD_TAKES_BACKING` — after one pass a backing and a staying record both free it.
- `LOFT_NO_CONFINED_RECORD_STAND_DOWN` — a pass-scoped fn-ref frees the confined record the frame frees.
- `LOFT_NO_CALL_BUFFER_REBIND_DETACH` — a call rebind refills the buffer a record captured (a wrong value).
- `LOFT_NO_ROTATED_CAPTURE_LEFT_TO_BUFFERS` — a rebuild frees a rotated capture a buffer still holds.
- `LOFT_NO_VIEWED_LIFT_HANDOFF` — a temp frees the record a leaving closure captured through a second bind.
- `LOFT_NO_PLAIN_REBIND_KEEP` — a record displaced by a plain lambda is released by nobody.
- `LOFT_NO_RECORD_RELEASE_DETACH` — a record's release leaves a local naming its capture's store.
- `LOFT_NO_FDISP_KEEP_TEMP` — a displaced fn-ref snapshot reads as a value use after the scope pass.
- `LOFT_NO_LOOP_BUFFER_CAPTURE_BORROWS` — a staying record owns a capture rebound from a call buffer.
- `LOFT_NO_VIEW_TEMP_TRANSITION_GUARD` — a rebind's displaced free releases a frame temporary's store.
- `LOFT_NO_CAPTURED_VIEW_BORROWS` — a record adopts a view the loop binds again; the frame frees a view.
- `LOFT_NO_PASS_CAPTURE_RECORD` — a record an earlier pass built keeps a pass's own capture from release (a leak).
- `LOFT_NO_VALUE_CALL_OWNER` — a borrowing local holds a value call's answer by a bare pointer (a leak per call).
- `LOFT_NO_FKEEP_REBUILD_DETACH` — a rebuild's release leaves the `__fkeep_N` snapshot naming the record.  Two closure records
built over a loop-reassigned capture between the same two assignments group by the store they
adopt, so one owns it (`capture_adoption`, `@FR-L-CapOne`); `LOFT_NO_LOOP_CAPTURE_GROUP=1` lets
each own it, and both cascades free it.  Two captures through different locals over one root (a
view `p = s.inner`, a fn alias `pick = fwd`) group by the root at its assignment;
`LOFT_NO_CAPTURE_ROOT_GROUP=1` groups them by their own names, and `LOFT_NO_BRANCH_SHARED_BORROW=1` a branch's choice by its own name, not its arms'.
`LOFT_NO_CHOSEN_CLOSURE_CAPTURE=1` lets a lambda capture a choice without what it was chosen from;
`LOFT_NO_ARM_CAPTURE_RELEASE=1` picks one owner for every arm.  A call that
delivers into the caller's hidden buffer gets no second owner from `own_fresh_binds`;
`LOFT_FRESH_BIND_BESIDE_BUFFER=1` gives it one.  A yielded tuple unboxed from a call's record
hands that record's work-ref to the consumer (`yield_handed_temps`), and one unboxed from an
existing value copies its record members (`yield_owned_value`); `LOFT_NO_UNBOX_YIELD_HANDOVER=1`
does neither.  The records model a handing-over `yield` (its stores are the consumer's, its handed
temps forgotten) instead of giving up on a generator.  A `&` link to a collection (`c = &h`) never
takes a free (every whole-value write goes through it); `LOFT_NO_LINK_NEVER_FREE=1` lets it free
as an owner.  A local bound once to a projection of a lifted call result (`own = mk(n).bounds`)
views the lift; `LOFT_NO_LIFT_PROJECTION_VIEW=1` keeps it owning.  A tagged-slot read off a call's
record (`x = fresh_h(k).e`) borrows the work-ref that holds the record (`read_through_enum_slot`);
`LOFT_NO_SLOT_READ_VIEW=1` types it as an owner. The records follow a tuple local's members as
variables of their own (`t.i`), so a member's release and a second name's release of the same
store meet.  At a scope's end the sweep releases one store once where two names hold it
(`scopes::get_free_vars`): a fn-ref and the local closure record it was built over
(`LOFT_NO_FNREF_STAND_DOWN=1` frees both), a record a capturing record's cascade adopts
(`LOFT_NO_CAPTURED_RECORD_STAND_DOWN=1`, ordered innermost-first ahead of the earliest
participating release unless `LOFT_NO_CAPTURED_STAND_DOWN_ORDER=1`), and a captured vector local
beside its `__vdb_N` backing (`LOFT_NO_CAPTURED_VIEW_STAND_DOWN=1`).  A **guarded** free (one that
asks first whether the store is live, as `OpStoreLive` does) is not a re-free.

## Measuring: the sweep

`scripts/own_sweep.py` runs language-suite cells with the checker on (the store records, the
heap graphs beside them and the scope check, `LOFT_OWN_ORACLE=check-records`) and the runtime
detectors armed, once per lowering switch asked for, and gives each run a verdict:
**MISS** (the runtime found a fault, the checker did not), **CAUGHT**, **STATIC** (the
checker reported something the runtime did not see) or **CLEAN**.  A panic of the checker
itself is a fault of its own (`checker-panic`, a MISS): the compile died, which would
otherwise read CLEAN.  A `LOFT_NO_*` switch from
[BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md) turns an ownership lowering off, so it
re-creates a class of defect on today's build.

```bash
scripts/own_sweep.py --suite ../loft-suite                 # the suite, no switch
scripts/own_sweep.py --suite ../loft-suite $(grep -o 'LOFT_NO_[A-Z0-9_]*' \
    doc/claude/BOTH_BACKEND_SWITCHES.md | sort -u | sed 's/^/--switch /') --out sweep.tsv
scripts/own_sweep.py --cell prog.loft                      # one program
scripts/own_sweep.py --out after.tsv --compare before.tsv  # each cell whose verdict changed
```

The goal is **MISS = 0 and STATIC = 0** over the suite under every switch.  A STATIC row is
either a false finding or a fault this run did not reach: run the cell with the switch that
reaches it before calling it false.

Each STATIC finding resolved is recorded as **gap** (a records error, cured in
`src/store_records.rs`) or **real** (a compiler defect the checker finds first, cured in the
three places below), in its commit and as a tally per batch.  Gaps per STATIC is
the checker's false-finding rate; reals per STATIC is how often it finds a defect first.  Both
are meant to improve over time.

## Every new defect updates the records and the checker

**Owner's rule.**  Every new store-lifetime defect — a leak, a double free, a use after free
or a wrong free — is fixed in three places, in the same change:

1. **The compiler**, as before: the cure, at the chokepoint the formal rules name.
2. **The store records**: the construct the defect flowed through gets a correct record (a
   new origin, use or end kind, or the shape the record builder did not follow).
3. **The checker**: with the cure switched off (its `LOFT_NO_*` switch, or the build `make
   falsify` uses), the checker reports the defect.  `scripts/own_sweep.py --cell <cell>`
   with that switch reads CAUGHT, not MISS.  A defect only the C pipeline makes (a call's
   buffer minted before the call, then its guard removed) is read with `--native`, which runs
   the cell's `main` as a C program.

A **scope defect** follows the same rule: a pass that leaves a use of a variable outside its
scope (`@FR-B-Scope`) is cured in the compiler, and with the cure switched off the check reports
it: `scripts/own_sweep.py --wrong --cell <cell>` reads CAUGHT, its finding `out-of-scope`.

A fix that makes the runtime clean while the checker stays silent on the defect is
incomplete: the next defect of the same shape is again found only by a run.  This holds for
a defect found by any route: a failing run, the sweep, an issue, a consumer's report.

CI holds all three on every PR, in the required `store lifetime scan` job: every program over
`tests/scripts`, `selfhost/front/cells` and the suite reads clean (`scripts/lifetime_scan.py`),
and every suite cell declaring `@catches: LOFT_NO_<CURE>` reads CAUGHT with that cure off
(`scripts/catches_records.py`; the cures whose defect the records cannot see yet are listed in
`tests/catches_records.baseline`, which only shrinks).  `ready-checks.yml` runs both on `integration-ready`.  Locally, `find_problems.sh --changed` runs
the first whenever the change touches the scope pass, the records or the value-record passes.

A `@caught-by: LOFT_NO_<CURE> — <what fails>` line beside the `@catches` is allowed only where the
switch changes an answer and no store: every store is made and freed as before, so the records have
nothing to report (a loop that halts at the end of the store table).  The script then holds the run
instead: with the cure off it must fail, and the records must stay silent; either one untrue is red.
A lost hook, a leak or a read of a freed store never carries the line: the records learn those.

A pair that reads CLEAN (no fault at all with the cure off, the `faults` column of
`own_sweep.py --wrong` empty) means a second rewrite now prevents the same defect.  The
`@catches` line then names both cures (`LOFT_NO_A+LOFT_NO_B`).  To find the second one, run
the cell once per `LOFT_NO_*` switch the change added, on top of its own: the one that reads
CAUGHT joins the line.  A rewrite with no switch gets one first.

## How an assignment is lowered

What an IR `Set` does to stores is decided once, by `bind_lowering`, and the lowering census holds the C
writer to it: [STORE_RECORDS_LOWERING.md](STORE_RECORDS_LOWERING.md).

## The pair relation

Which two names can hold one store at once: [STORE_RECORDS_PAIRS.md](STORE_RECORDS_PAIRS.md).

## The graph set beside the records

Each state of the records also carries a set of heap graphs, so facts about several names hold
on one path together: [STORE_GRAPHS.md](STORE_GRAPHS.md).

## Open work

- **The loft-in-loft checker** (`selfhost/src/store_records_*.loft`) does not follow a callee's
  fresh fn answer (`LOFT_RECORDS_NO_FN_FRESH`, `LOFT_RECORDS_NO_DISPLACED_FN`) nor the closure records a tuple answer carries
  (`LOFT_RECORDS_NO_TUPLE_FN_FRESH`); no gate compares the two checkers yet.
- **Many independent choices in one function are slow to check.**  Each `if` or `match` whose
  arms leave the frame's temps in different states doubles the heap graphs that follow it, and
  past a few the set stays at its cap (`CAP`, 256) for the whole walk, which is the cost, not the
  merge of the graphs ([measured](STORE_RECORDS-history.md#many-independent-choices-in-one-function)).
  Owed: fewer graphs, by letting a temp's state go where nothing reads it any more.  Until then a
  suite cell gives each kind of place a test function of its own.
- **These defects owe their records and checker half** (§ Every new defect; each has its
  compiler cure):
  - *A renamed return buffer's lifted tail* — cell `O-Oracle/a-rewritten-enum-tail-in-a-renamed-
    return-buffer-is-lifted-and-freed`.  `own_sweep.py --cell` reads **MISS** (leak).  Owed: a
    `LOFT_NO_*` switch on the cure (inline returns asking for the buffer by position, not by the
    name `__retbuf`), the record of the lift the inline-return pass makes for a callee whose
    buffer was renamed, and `@catches:` on the cell reading CAUGHT.
  - *A first bind's stale slot on the C backend* — cell `H-FreeTwice/a-temporary-first-bound-in-
    a-loop-takes-no-store-it-moved-on`, cure switch `LOFT_C_FIRST_KEEPS_SLOT=1`.  The sweep reads
    CLEAN: the double free is the C writer's assumption that a first bind's slot is its own, which
    the IR the records read does not carry.  Owed: a record of a local whose value moved on to
    another name, or a lowering-census row for a first bind lowered into its held store.
  - *A deferred copy taken in an exit release* — cell `R-DeferredCopy/no-deferred-copy-is-
    taken-in-an-exit-release-after-the-local-is-dead`, cure switch `LOFT_NO_SCAFFOLD_SITE=1`.
    The sweep reads **MISS** with `--native` (leak) and CLEAN without: the copy point is the C
    writer's own (`@FR-R-DeferredCopy`), placed from `lease` liveness, and the IR the records
    read is the same with the switch on.  Owed: a record of each copy point the C writer takes
    (a store minted into the witness), or the points decided in the IR where the records read them.
  - *Releases only the C writer makes*: `--native` reads **MISS**, the IR the records read is
    unchanged; owed: their records.  A discarded `par` answer in its row's buffer
    (`O-Owner/a-discarded-par-answer-…`, `LOFT_C_PAR_DISCARD_FREES_BUFFER=1`, re-free).
  - *A view temp joined into a rebound local's deps* (`covered_by_deps`) — seen only in lil's
    native elaborator (`walk_fn_lints` frees twice).  Owed: a cell, a switch on the cure, a reading.
  - *A `!` read's temp refilled out of itself, in a loop* — cell `O-Witness/3457-…`, cure switch
    `LOFT_NO_CHECKED_READ_TAIL=1`: **MISS** (use after free, interpreter).  Owed: a use that is
    past its store's end from the second pass on only.
  - *A witnessed local lowered to a value tuple* — `tests/scripts/2045-…` `g7`, cure switch
    `LOFT_NO_ALIASED_VALUE_LOCAL_DECLINE=1`.  An owner witness keeps a local's store
    (`__own_pv = OpRefAlias(pv)`) and `R-ValueLocal` lowered the local to scalars; the witness
    then read the tuple's words as a reference and freed an out-of-range store.  The sweep reads
    **MISS** (wrong-free): the records run in the scope pass, before `compile`'s value-record
    pass makes the tuple.  Owed: a record of the value-record lowering (the local holds no
    store), or the records' run moved after the passes that change what a local holds.
  - *A first-bound local that adopts its callee's answer* — cure switch
    `LOFT_NO_ADOPT_FIRST_BIND=1` (`BOTH_BACKEND_BUFFER_SWITCHES.md`), cells
    `H-Free/a-tail-match-answer-materialised-into-a-work-ref-is-freed-once`,
    `H-FreeTwice/a-temporary-first-bound-in-a-loop-takes-no-store-it-moved-on` and
    `O-Buffer/164-a-chain-of-chains-adopts-its-callees-answer`.  With the switch on, each run
    frees a store twice; `own_sweep.py --cell` reads **MISS**, because the records do not see
    the copy the switch restores beside the buffer's identity-guarded free.  Owed: the record of
    that copy and of the buffer's free, and the three rows leaving `tests/catches_records.baseline`.
  - *A droppable vector's identity rebind* (`tests/scripts/239-a-droppable-vector-rebind-…`,
    cure switch `LOFT_NO_PRODUCER_OWNED=1`).  Two defects:
    - `z0`, one value dropped twice, read only under the opt-in `LOFT_RECORDS_HOOK_TWICE=1`: a
      loop join leaves a store only maybe live, so 92 correct programs read as two drops under
      `dropped_must` ("hooked on every path where live").  Owed: a path-sensitive hook state.
    - `c1`, a leak.  Read as CLEAN.  On pass two the null buffer makes a new store; the records
      file it under the call site's role, joined with pass one's freed store, and the identity
      test that skips it reads as may.  Owed: an answer tied to the buffer's null state.
  - *`Optional(Unknown)` in the pass-1 view mark* (`reads_a_record_local`, `@FR-O-Borrow-Final`)
    — no program here fails without the cure.  Owed: the porter's shape as a cell, its reading.

- **The graphs beside the running program.**  At a line `loft debug` stops at, the frame's heap
  should match one graph of that line's state; none matching is a fault of the graphs.  Not built.

## Phases

Phases 1 and 2 are built ([STORE_RECORDS-history.md](STORE_RECORDS-history.md)).

3. **Checks on the records.**  Re-base the leak, double-end, use-after-end and wrong-end
   checks on the records; drive the sweep's MISS and STATIC counts to 0, one shape at a time,
   each with its suite cell.
4. **Gate.**  The suite runner and CI fail on a checker finding, as they do on a runtime one.
5. **Frees from the records**, once each assignment's lowering is a node of the IR: the code
   generator places frees from them, the `deps`-derived facts one input, not a second answer.
6. **The port's own decisions.**  The checks read only `Data` (`lifetime_check::observe`), and
   `ir_read::read_data` rebuilds a `Data` from a store image, so the self-hosted front end's IR
   can be checked directly once it carries the port's own scope pass: today gate E compares the
   PARSED stage, before any scope pass, and the records judge the frees that pass inserts.  First
   step then: compile, `ir_store::materialize_data`, `read_data`, and the findings equal the
   original's on every suite cell; then a `--lifetime-check-image` entry for the gate.
