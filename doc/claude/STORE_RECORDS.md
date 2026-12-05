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
  one hold the call hands over (`@FR-G-Hold`).  The records follow the frame to its releases —
  two releases, or a read after one, is a finding — but not through a hand-on into a field, an
  element, a tuple or another generator, whose cascade releases it; so a frame still live at an
  exit is not read as a leak.  `LOFT_RECORDS_NO_GENERATOR_FRAME=1` reads the call as no store.
- **Call, factory** — a call to a function answering a closure that captures some of its
  parameters with an owner slot (@C180): the answer names those arguments' stores, so a call
  through the closure after the owner's release is a read after the end.  The fn-ref's own
  release frees its closure record, never those stores, and the graphs do not veto a finding
  about them.  The caller's take-over (`capture_takeover`) reads as the owner's store handed on.
  `LOFT_RECORDS_NO_FACTORY_CAPTURE=1` and `LOFT_RECORDS_NO_TAKEOVER=1` read them as the ops.
- **Copy** — a deep copy into a new store.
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
interpreter refuses (`BUG (#306)`), or a stale reference's store, freed outright.  loft#2759 is
the shape: a local both arms of an `else if` bind is the outer `if`'s, and its null-init was
placed inside the `else` while its release sat at the function's end; loft#2761, the first the
check found over the corpus, a `!` discharge's temp on the right of `&&`.  Only a release's FIRST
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
whole write through a `&` link to a plain parameter
releases nothing it displaces (`Function::link_write_releases`, `@FR-F-ParamRebind`); the
records follow a link installed on one variable as a write to that variable, and a release of
a parameter's store is a wrong end (`LOFT_LINK_PARAM_RELEASES=1` restores it).  So is a copy
that releases its source (`COPY_FREE_SOURCE`) where the source may be a parameter's store and
neither the destination nor a bracket's protected argument names it: a call that answers its
argument on some path hands the caller's store to that free (`LOFT_RECORDS_NO_PARAM_SOURCE_FREE=1`
leaves it unreported).  A plain free of a variable that may name the caller's store beside
stores of the frame's own is one too: nothing at run time tells the paths apart
(`LOFT_RECORDS_NO_MAYBE_PARAM_END=1`).  A record written whole through a `&` parameter that is
another argument's store (`out = args[1]!`, a view of `x`) is a wrong end as well: the caller's
local then names a record it does not own, and its release frees it
(`LOFT_RECORDS_NO_AMP_PARAM_STORE=1` leaves it unreported).  A capture a lambda reads out of its own closure record
(`OpGetDbRef(__closure, off)`) is the caller's store, and a closure record this frame builds
that holds one in a slot its cascade frees releases the caller's store: a wrong end, the
record having adopted a capture it only relays (`@FR-L-CapOwn`;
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
A finding names the source line it was first seen at, and a re-free or a use after the end names
the free that ended the store (`(ended at line L by OpFreeRefIfDistinct(x))`).  Which statement
of a block is its value is one reading shared with the C writer
(`op_sets::is_release_statement`): a release after the value, a witness's with its reset
included, yields none.
A call the interpreter brackets only on its copy arm (F9c, F7-copy, R2b) is read bracketed there
alone (`LOFT_RECORDS_BRACKET_EVERY_BIND=1` reads every bind of a call bracketed).  A callee that
writes a fresh value through a `&` argument ends the caller's old store and binds the argument to
a new one — void- and scalar-returning callees and forwarded `&` calls included — while a plain
parameter argument with no `n_protect_store_frees` witness reports `wrong-end`
(`LOFT_RECORDS_NO_PARAM_WRITE_BACK_END=1` omits that `wrong-end`, and `LOFT_NO_AMP_PARAM_WITNESS=1`
leaves late-settled `&`-rebound parameters unwitnessed); a write inside a branch joins the written and the kept state
(`LOFT_RECORDS_NO_CALL_WRITE_BACK=1`, `LOFT_RECORDS_NO_BRANCH_WRITE_BACK=1`).  A read through a name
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
second drop where a hook still runs on it.  Reported as `copied-lease`: that hook, and a copy
out of an argument or an element, of a type owning a droppable with no `OpCopy`
(`@FR-H-Lease`); a hook on a value its hand-off flag says moved; a return of a store every path
ran the hook on (`@FR-H-DropOnce`); an `OpFreeRef` of such a store no path ran the hook on
(`@FR-H-Drop`).
A stored reference's holder is rooted through field AND element reads (`b.hs[i].r = …`): an
element of a parameter's collection is the caller's record, so a reference written there naming
a record this frame releases is read by the caller after its end
(`LOFT_RECORDS_NO_ELEMENT_HOLDER=1` follows field reads only).  A refusal cell
(`@EXPECT_ERROR`) never reaches the program's close under `--tests`, so `own_sweep.py` cannot
score it; the compile-only report (`LOFT_LIFETIME_CHECK` with `--emit-image`) does.
A copy the code generator makes into a local lands in the store that local already names where
that one is live, and is minted only where the local is null (`alloc_record_at`), so a loop's
copy into one local is one store across its passes, as `OpDatabase`'s is
(`LOFT_RECORDS_NO_COPY_IN_PLACE=1` mints every copy).
A record built inside another variable's store (`r = OpPlaceRecord(h, …)`, `@FR-H-RefHome`) is
gone when that store is re-minted (`OpDatabase(h)` on a live store re-initialises it in place):
`r` names an ended generation from there, and writing it into a field is a use after its end —
every later read of that field finds the wiped record
(`LOFT_RECORDS_NO_REMINT_ENDS_PLACED=1` leaves such a record live).  The same re-mint ends the
record for every other name that may hold the store `h` alone holds (`@FR-O-Detach`): a binding
left naming a construction temporary's record, read after the temporary's next `OpDatabase`, reads
the cleared record (`LOFT_RECORDS_NO_REMINT_ENDS_ALIASES=1` leaves such a name live).  A store key
that joins a live generation of its site with an ended one is correlated with the names its live
part holds, so an alias of one of those reads the live record and an alias of any other name reads
the end.
A bind that joins at run time, first or a reassignment, copies what lies in its witness's
store and adopts the rest, so a store the value names while another variable holds it (a branch arm's call that
answered into the frame's buffer) has both as holders, and a free through each is a second
free (`LOFT_RECORDS_NO_JOIN_ADOPT_HELD=1` reads every join as a copy).
A native is read by its declaration: `-> T[p]` answers a view of parameter `p`, and a public
native none of whose parameters holds a store answers a store of its own; any other native's
answer is not followed (`LOFT_RECORDS_NO_NATIVE_ANSWERS=1` follows none).
A `par` row (`n_parallel_buf_get_ref`) of a worker answering its element (summary `Arg(0)`) is a
record of the vector the loop's `n_parallel_queue_ref` names, until `n_parallel_buf_drop_ref`: a
free of the row ends that vector.  A row of a worker answering a store of its own lives in the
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
A tuple member's free retires every work-ref an assignment made that member's claimant, where
it still names the store (a loop drops the per-assignment claimant, `tuple_claimants`);
`LOFT_NO_CLAIMANT_DISARM=1` leaves them naming it.  A claimant is released after the tuple
whose member it claims; `LOFT_NO_CLAIMANT_ORDER=1` keeps the scope's registration
order, which released a literal member's `__kvb_N` ahead of its tuple and freed the store twice.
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
and the copy's source-free and the stashed free both release it.  A literal buffer adopted by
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
An owning record local rebound from a value that reads it and answers a view (`x = x.next ?? y`)
copies into a fresh store (`re_arm`, and the C writer's `reading_view_copy`, one test:
`bind_lowering::answers_a_view_to_copy`); `LOFT_NO_READING_VIEW_COPY=1` binds the view.  A diverging
coalesce bound in its buffer's own scope (`q = mq(4) ?? return`) frees `q` only where it names a
store other than the buffer; `LOFT_NO_COALESCE_SAME_SCOPE_WITNESS=1` frees both.  A null test of a temp's
field (`Holder.parse(t).rows == null`) reads it in place, the temp's lift owning the store;
`LOFT_NO_NULL_TEST_PROJECTION_VIEW=1` captures it in a work-ref that frees it again.  The records
read an operator answering a heap value from a text (`OpCastVectorFromText`) as a mint.  A
struct-enum's null test (`OpRefIsNull(x) || tag(x) == 0`) rules out, on its absent side, every
store whose tag the path wrote a present variant into (a variant literal's `OpSetEnum`), so a
rebind under `if cond == null` loses no record an earlier pass built;
`LOFT_RECORDS_NO_TAGGED_NULL_TEST=1` keeps them.  A collection null test decides where the tested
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
`LOFT_NO_ARM_RELEASED_FNREF_STAND_DOWN=1` releases both.  A `match` of lambdas carries every
arm's closure record in its deps, as the `if` twin does (`arm_join_type`);
`LOFT_NO_MATCH_ARM_RECORD_DEP=1` keeps only the first arm's, and the fn-ref's release then pairs
with that record alone.  A collection
coalesce read inline (`(g ?? nr_h(i))[i]`) lifts its fallback call into a `__lift_N` inside the
arm (`Scopes::lift_owned_coalesce_arm`), handed off where the outer call consumes it;
`LOFT_NO_COALESCE_ARM_LIFT=1` leaves the call inline, and a keyed fallback leaks.  Where
the fn-ref lift makes a local a view (`v = h(k)`), an append backing the local's guarded mint
marked never-free releases its own store again (`scan_set`); `LOFT_NO_LIFT_BACKING_FREE=1` keeps
it never-free, and the C output leaks it.  A whole write through a `&` link to a plain heap
parameter takes the direct rebind's entry witness (`Parser::rebind_param_through_link`);
`LOFT_NO_LINK_PARAM_REBIND=1` leaves the written record to nobody.  A record of another type
than the return is never promoted onto the return buffer (`classify_ret_promotion_inner`: the
container a projection tail reads stays an inner work-ref); `LOFT_NO_RET_TYPE_MATCH=1` promotes
it, and the caller's buffer is freed under a record of the wrong type.  The reference delivery
asks the same question (`ls_can_be_record_buffer`): such a container is no candidate, so the tail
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
A collection walk or `as iterator<T>` cursor whose source place is replaced with `=` during the
walk (inline, through a `&` or holder callee, or through `CallRef`) copies the source at walk
start (`Parser::isolate_replaced_walk_sources`, `@FR-I-Replace`); `LOFT_NO_WALK_REPLACE_COPY=1`
skips the copy, and the records follow a snapshot scratch (`n_hash_sorted`, `n_radix_sorted`,
`n_spatial_range`, `n_trie_prefix`) as placed in its collection's store so `OpReplaceKeyed`
(inline or through a `&` callee) ends the scratch's generation (`use-after-end`).
An inline generator or cursor handle argument (`step(gen())`, `step(held().v as iterator<T>)`, or
`(gen(), 1)`) is lifted into a `__lift_N` holder (`Scopes::inline_generator_return`, `@FR-G-Hold`);
`LOFT_NO_INLINE_GEN_LIFT=1` leaves the handle unlifted, and the records report `leak` on an
unlifted generator call at a non-generator callee (`check_unlifted_inline_generator_arg`).

A stored reference only points (`@FR-H-RefHome`): the holder the place is rooted at (`h`,
`h.f`, a struct enum's variant inline in `h`) records the store it names, a copy of the
holder (`OpCopyRecord`) points where its source did, and `OpEvacuate` drops the home's store
from it.  A holder that leaves the frame — a parameter, the return buffer, the variable handed
back — still pointing at a store the frame released is a use after end (`leaving_points`);
`LOFT_NO_REF_HOME=1` re-creates it.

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
capture (`LOFT_RECORDS_NO_BORROWED_CAPTURE_HOLD=1` hands it over, and that leak reads clean).  Where
the frame frees a capture only on the paths a record does not hold it, the records keep the
correlation: the records at least one of which names a record wherever the store is live, and
those null there.

The closure records' releases, each switch bringing back one second free (doc strings in
`keys.rs`):

- `LOFT_NO_HELD_FN_SKIP_FREE` — a captured fn-ref's record released by the cascade and the frame.
- `LOFT_NO_BORROWED_DISPLACED_STRIP` — a borrowing record keeps its parse-time displaced release.
- `LOFT_NO_NULL_SLOT_GENERATION` — two builds over one null local never group; both own it.
- `LOFT_NO_EVERY_BUILD_BACKING` — only the last build's backing is handed to a record.
- `LOFT_NO_STAYING_JOIN_CAPTURE_BORROWS` — a staying record owns a join-bound capture rebound later.
- `LOFT_NO_PASS_END_BACKING_DETACH` — a pass-end record release leaves the frame backing in place.
- `LOFT_NO_ARM_WRITTEN_JOIN` — a written-out branch is not read as a join of its arms' stores.
- `LOFT_NO_RECORD_SNAPSHOT_RELEASES` — a build releases a displaced slot the snapshot also releases.
- `LOFT_NO_SNAPSHOT_KEEPS_REFILL` — a snapshot rebuild releases a capture the record takes again.
- `LOFT_NO_STAYING_RECORD_TAKES_BACKING` — after one pass a backing and a staying record both free it.
- `LOFT_NO_CONFINED_RECORD_STAND_DOWN` — a pass-scoped fn-ref frees the confined record the frame frees.
- `LOFT_NO_CALL_BUFFER_REBIND_DETACH` — a call rebind refills the buffer a record captured (a wrong value).
- `LOFT_NO_ROTATED_CAPTURE_LEFT_TO_BUFFERS` — a rebuild frees a rotated capture a buffer still holds.
- `LOFT_NO_PLAIN_REBIND_KEEP` — a record displaced by a plain lambda is released by nobody.
- `LOFT_NO_RECORD_RELEASE_DETACH` — a record's release leaves a local naming its capture's store.
- `LOFT_NO_FDISP_KEEP_TEMP` — a displaced fn-ref snapshot reads as a value use after the scope pass.
- `LOFT_NO_LOOP_BUFFER_CAPTURE_BORROWS` — a staying record owns a capture rebound from a call buffer.
- `LOFT_NO_VIEW_TEMP_TRANSITION_GUARD` — a rebind's displaced free releases a frame temporary's store.
- `LOFT_NO_FKEEP_REBUILD_DETACH` — a rebuild's release leaves the `__fkeep_N` snapshot naming the record.  Two closure records
built over a loop-reassigned capture between the same two assignments group by the store
they adopt, so one owns it (`capture_adoption`, `@FR-L-CapOne`);
`LOFT_NO_LOOP_CAPTURE_GROUP=1` lets each own it, and both cascades free it.  A call that
delivers into the caller's hidden buffer gets no second owner from `own_fresh_binds`;
`LOFT_FRESH_BIND_BESIDE_BUFFER=1` gives it one.  A yielded tuple unboxed from a call's record
hands that record's work-ref to the consumer (`yield_handed_temps`), and one unboxed from an
existing value copies its record members (`yield_owned_value`); `LOFT_NO_UNBOX_YIELD_HANDOVER=1`
does neither.  The records model a handing-over `yield` (its stores are the consumer's, its
handed temps forgotten) instead of giving up on a generator.  A `&` link to a collection
(`c = &h`) never takes a free (every whole-value write goes through it);
`LOFT_NO_LINK_NEVER_FREE=1` lets it free as an owner.  A local bound once to a projection of
a lifted call result (`own = mk(n).bounds`) views the lift; `LOFT_NO_LIFT_PROJECTION_VIEW=1`
keeps it owning.  A tagged-slot read off a call's record (`x = fresh_h(k).e`) borrows the
work-ref that holds the record (`read_through_enum_slot`); `LOFT_NO_SLOT_READ_VIEW=1` types it
as an owner.
The records follow a tuple local's members as variables of their own (`t.i`), so a member's
release and a second name's release of the same store meet.  At a
scope's end the sweep releases one store once where two names hold it
(`scopes::get_free_vars`): a fn-ref and the local closure record it was built over
(`LOFT_NO_FNREF_STAND_DOWN=1` frees both), a record a capturing record's cascade adopts
(`LOFT_NO_CAPTURED_RECORD_STAND_DOWN=1`, ordered innermost-first ahead of the earliest
participating release unless `LOFT_NO_CAPTURED_STAND_DOWN_ORDER=1`), and a captured vector local beside its `__vdb_N`
backing (`LOFT_NO_CAPTURED_VIEW_STAND_DOWN=1`).  A
**guarded** free (one that asks first whether the store is live, as `OpStoreLive` does) is
not a re-free.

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
   with that switch reads CAUGHT, not MISS.

A **scope defect** follows the same rule: a pass that leaves a use of a variable outside its
scope (`@FR-B-Scope`) is cured in the compiler, and with the cure switched off the check reports
it: `scripts/own_sweep.py --wrong --cell <cell>` reads CAUGHT, its finding `out-of-scope`.

A fix that makes the runtime clean while the checker stays silent on the defect is
incomplete: the next defect of the same shape is again found only by a run.  This holds for
a defect found by any route: a failing run, the sweep, an issue, a consumer's report.

CI holds all three on every PR, in the required `store lifetime scan` job: every program over
`tests/scripts`, `selfhost/front/cells` and the suite reads clean (`records_lifetime_ratchet`),
and every suite cell declaring `@catches: LOFT_NO_<CURE>` reads CAUGHT with that cure off
(`scripts/catches_records.py`; the cures whose defect the records cannot see yet are listed in
`tests/catches_records.baseline`, which only shrinks).  Locally, `find_problems.sh --changed` runs
the first whenever the change touches the scope pass, the records or the value-record passes.

A pair that reads CLEAN (no fault at all with the cure off, the `faults` column of
`own_sweep.py --wrong` empty) means a second rewrite now prevents the same defect.  The
`@catches` line then names both cures (`LOFT_NO_A+LOFT_NO_B`).  To find the second one, run
the cell once per `LOFT_NO_*` switch the change added, on top of its own: the one that reads
CAUGHT joins the line.  A rewrite with no switch gets one first.

## What the IR does not say yet: how an assignment is lowered

An IR `Set(v, value)` does not say what happens to stores.  The code generator decides it:
`gen_set_first_at_tos` and the reassignment path in `src/state/codegen.rs` choose among about
30 named lowerings (`LOFT_TRACE_BIND` prints the one each assignment takes): bind `v` to the
value, deep-copy the value into a fresh store of `v`'s own and free the source, adopt the
store a callee minted, move, and more.  The choice reads the facts the records must not
trust (`deps`, `return_adopts_fresh_store`), and the C backend (`src/c/`) repeats it in its
own code.

So the IR is not yet a full description of a function's stores, and a record built from it
alone mis-reads every assignment whose lowering copies.  Measured: `x = f(e)` where `f`
answers its argument on some paths reads as "`x` views `e`'s store" in the IR, while the
emitted code copies into a fresh store, so the records report a double free that never
happens.

The store abstraction therefore has two halves: the records, and **the lowering choice moved
into the IR** — each assignment says, in the IR, whether it binds, copies, adopts or moves,
decided once and read by all three code generators and by the records.  Until then the
records can only read the choice the interpreter's code generator made.

The C writer already reads `bind_lowering` for six of these choices, each with a switch that
gives it back its own test: whether a rebind copies a call's answer into the variable's own
store (only where `re_bind` copies or joins; `LOFT_C_OWN_CALL_COPY=1`) or another
variable's record (only where `re_bind` copies it, R2c; `LOFT_C_OWN_VAR_COPY=1`), whether a
rebind joins at run time (also a kept local, where `re_bind` joins it, R1; `LOFT_C_OWN_JOIN=1`), a vector local's first null-init mint (`LOFT_C_OWN_VECTOR_NULL=1`),
a tuple member's first bind (`LOFT_C_OWN_TUPLE_MEMBER_BIND=1`), and whether a reassignment frees
the store it displaces at all (`re_bind`'s `DisplacedFree`; `LOFT_C_OWN_DISPLACED_FREE=1` frees a
compiler temporary's null reset again, a second free the writer's same-store guard makes a
no-op).  Where the two disagreed and the rules side with the C writer, the decision itself
moved: a rebind from a call whose answer is the store it minted in its buffer adopts that store
at every bind, as the first bind and C do (`@FR-O-Move`); `LOFT_NO_REBIND_ADOPTS_MINTED=1` copies
it into the local's own store again (the interpreter's arm R2b).  And a heap-enum local bound
from a call that answers fresh on one path and a view of an argument on another is joined at
run time as a record local is (F9a / R1, `OpBindOrCopy`); `LOFT_NO_ENUM_JOIN=1` deep-copies it at
every bind.  That join takes no protect bracket, so no bracket stands between a wrong
signature and the caller's store: a function's return is the join of every return site (`@FR-F-Ret`), and a mid-body
`return` never narrows the published deps while the rest of the body is read — the prune of a
stale parameter dep waits for the tail, or for the end of a body whose returns are all mid-body.
Narrowed at the site, a recursive call parsed after an early fresh `return` read "fresh", and its
append released the argument's store (`LOFT_MID_RETURN_PRUNE=1` prunes at the site again).  A renamed return buffer with an entry witness rebound from a closure call takes
the call's answer through the runtime copy-or-adopt (`@FR-O-Unknown`, R2a) as any local does, as
the C writer always did (`LOFT_NO_BUFFER_OPAQUE_CALL=1` binds it plain).  A rebound argument with
no entry witness frees nothing before the bind, as the C writer never did: a by-value parameter
is detached in the IR first, and a renamed return buffer holds the store its caller handed it,
which that free released under the caller (`LOFT_ARG_DISPLACED_FREE=1` emits it again; the
records report the free as a `store-wrong-end`).  The C writer's joined rebind (`join_stmt`) holds the
same line: a renamed return buffer frees what it displaces only with its entry witness, and
never the store the caller handed (loft#2686); `LOFT_NO_C_JOIN_ENTRY_GUARD=1` frees it bare <!-- doc-lint: ok -->
again, which the lowering census names `join-arg-bare`, an arm the interpreter never takes.  A nullable local, whose
displaced free waits until after the bind, joins too when
the value is a call that does not read it, with its slot reset first so the copy arm mints a
store of its own; `LOFT_NO_STASHED_JOIN=1` copies it.  A copied call result's bracket
protects the stores the reference arguments hold AFTER the call (`@FR-O-Move`), as the C
writer compares against them: a callee that re-points a `&` argument and answers its old
store hands that store to the copy, and one that answers the new store hands over a store the
argument still holds.  `LOFT_NO_PROTECT_AFTER_CALL=1` brackets the call itself again, which
leaks the first and frees the second while the argument holds it.  `re_bind` itself frees nothing a
keyed local displaces when its null init minted nothing and every value it is bound to is a null
or a borrow (`__kvb_N = b.0`): it never holds a store (`LOFT_KEYED_VIEW_DISPLACED_FREE=1`).  A writer row's `lowering=` asks
`bind_lowering` over the IR the writer reads; the bytecode writer changes some variables' deps
while it generates, so its own row can answer differently for the same assignment — the census
pairs against that row, never the `lowering=` field.  `scripts/bind_census.py` pairs every assignment's lowering on the interpreter and
on one writer (`--writer c|native`) and lists the arms the two decide differently.  Every row
names its source line, so the census pairs by site; an interpreter row carries the facts its
lowering read and a C row the arm `bind_lowering` decides beside its own (`lowering=R1/b2=stash
join`).

A block that hands over a local it bound itself — a discharge read in place, `{ t = f(b); if
!t { panic } t }` — is bound plainly on every writer (`bind_lowering::block_hands_over_its_own`,
`@FR-O-Move`): the local's own bind already joined, copied or adopted the call's answer, so a
second join at the outer bind had a copy arm that could not run.  `LOFT_DISCHARGE_BLOCK_JOIN=1`
joins it again on the interpreter.

### The lowering census is a gate

`make bind-census` runs the census over the language suite with `--check`: it fails when the C
writer lowers an assignment with a store effect other than the interpreter's, or meets an
interpreter arm it has no entry for.  The judgment is two tables in `scripts/bind_census.py`:

- `C_EXPECTED` — the C arm each interpreter arm becomes when both decide alike.  Three facts
  ride on the interpreter arm's name, each the one shared answer both writers read: the
  displaced free (`b2=`), whether a null init mints (`mint=`, `vector_null_mints` and
  `lazy_buffer_mints_at`), and whether a call copy releases its source (`srcfree=`,
  `call_return_frees_source`).
- `C_REPRESENTATION` — the C arms that choose how a value is HELD (a value record, a scalar
  kept across a chain, a rewritten bind, a write through a link) and are met under any
  interpreter arm.  The census cannot see inside these: that each takes its store effect from
  `bind_lowering` is checked by the C sweep and the store sweeps, not here.

A new arm on either side is added to the table it belongs in, with the rule that settles it.
The nightly `Lowering census` job runs the whole suite; `tests/bind_census.rs` holds one
program on every PR and proves the check can fail.

## The pair relation

The state keeps one value set per place, so a join pairs any value of one place with any value
of another.  Where a loop pass rebinds a captured local on one arm only (`w = mk(); for … { if
c { w = mk(); } … fn(…) { … w … } … }`), that pairing invents a path: "the record's owner slot
names the older store" from the rebinding arm beside "`w` names that store" from the other.  The
identity test that decides the record's give-back (`OpDistinctStore(OpGetDbRef(r, off), w)`,
`@FR-L-CapKeep`) then has a DISTINCT arm on which the cascade ends the store `w` still names.

`src/store_records/pairs.rs` keeps, for each pair of places an identity test in the function
compares (two locals, or a record's slot and a local), the COMBINATIONS of what they name that
occur together, each marked where the two are known to be one store (two equal keys of the older
generation may be two stores).  A slot is also paired with the local written into it
(`OpSetDbRef(r, off, __own_w)`), so the owner witness stays tied to the record: on the path
that ran no pass no record exists and the witness names `w`'s store, on every other the record
does and the witness is null.  Each combination carries the record its slot is read from,
so a write lands per combination even where the local may name several records:

| Event | The relation |
|---|---|
| a bind of a local | its pairs are forgotten (`bind`); a plain copy (`x = u`, `OpRefAlias(u)`) then takes `u`'s combinations, or the identity with `u` |
| a bind from a value branch an arm of which hands a local `t` over as its tail (`b = if c { …; _ncr_1 } else { g() }`), `t` assigned on no other arm | the pair of `b` and `t` takes the union: `b` IS `t` on that arm, and `t` names what it named before the branch beside anything `b` names on the others (`pairs_branch_bound`, loft#2756; `LOFT_RECORDS_NO_BRANCH_PAIRS=1` keeps the product) |
| a bind from a slot read (`x = OpGetDbRef(r, off)`, a give-back) | `x` takes the slot's combinations; where they show `x` and a local naming ONE store on every path, `x` is a copy of that local (`copies`, its must-holder sets) |
| a slot write `OpSetDbRef(r, off, u)` into one record | the slot's pairs take `u`'s combinations, read from that record |
| any other change of what a place names | the pairs are forgotten; a narrowing needs nothing, as every read filters by the places' current values |
| a join | each side's combinations, the product where a side kept none |
| `demote` | the keys are renamed; two places that both named the current store name ONE older store |
| the identity test | each arm keeps the combinations that can take it and narrows both places to them; an arm with none cannot run |
| a cascade that ends a store the slot holds on SOME combinations | a MAY end: the store stays live where another name holds it, and the pair's local is no stale name of it unless a combination has both naming it |

A join of a nulled slot with a held one keeps only the held stores (`join_slots`); the relation,
written where the null was, keeps a slot's null while its record is one the local names.  A
missing entry reads as the product of the two places' values, so the relation only ever
removes combinations a path cannot have.  `LOFT_RECORDS_NO_PAIRS=1` keeps none (the bisect
switch); `LOFT_STORE_TRACE` prints each kept pair as `pairs: (slot,w)[#2:#0=#0 #2:#1',#1]`
(`=` one store).  Guard: the suite cell
`rules/closures/L-CapKeep/2719-a-rebind-on-one-arm-of-the-pass-leaves-the-other-arm-its-store.loft`,
clean only with the relation.

Around the relation, the holder sets follow a record that outlives a pass which rebinds `w`:

- An owner-slot write `OpSetDbRef(r, off, __own_w)` copies the witness's membership of the
  holder sets and alternatives to the record, as a plain copy `x = u` does
  (`LOFT_RECORDS_NO_SLOT_COPIES_HOLDERS=1`).
- A null written into a slot drops the record from the holder sets of what the slot held,
  before `hold` reads the slot (`LOFT_RECORDS_NO_NULL_SLOT_FORGETS=1`).
- In the SAME arm of `OpDistinctStore(OpGetDbRef(r, off), q)`, `q` joins every holder set
  naming the record for a store no other owner slot holds (`LOFT_RECORDS_NO_SAME_SLOT_HOLDS=1`).
- A free that resets a record local to null drops `live_some` naming it, as a bind does
  (`LOFT_RECORDS_NO_RESET_FORGETS_SOME=1`).

Guard for these: the suite cell
`rules/closures/L-CapKeep/2719-a-bound-closure-rebuilt-after-a-rebind-on-one-arm-gives-the-store-back.loft`
(a build after the condition, on its other arm, and on another pass than the rebind).

A record a fn-ref keeps from an earlier pass is reached through a typed VIEW `__kept_N`
(`scopes::closure_keep_handover`), which the records read as a closure-record local
(`decide::is_record_name`): a slot write through it is a capture write, and it is no other
holder of a record a fn-ref's drop releases.

The HAND-OVER (`first = f` on two passes: the displaced record hands its owner slot to a live
record viewing the store) is judged by both layers.  The records keep one rule of their own: a
fn-ref names one record at run time, so its drop is ONE cascade, and a store the slots of two
records it may name both hold (two generations of one build site, after a loop) is ended once
(`LOFT_RECORDS_NO_DROP_ONCE=1` ends it per record, a false double end).  The rest is the
graphs': which record the displaced fn-ref names on each arm, and whether its slot still holds
the store a later record reads, are facts about several names on one path, which they follow
and the records' sets do not; a records finding they followed with every target known is
vetoed (§ The graph set beside the records).

Guards: `rules/closures/L-CapKeep/2719-a-closure-stashed-on-every-pass-leaves-one-owner-of-its-capture.loft`
(CAUGHT with `LOFT_NO_KEPT_RECORD_HANDOVER` or `LOFT_NO_KEPT_CAPTURE_WITNESS`, by the graphs),
`2719-a-closure-stashed-on-two-passes-hands-its-capture-to-the-record-that-reads-it.loft`
(rebinds before and after the build), `2719-a-closure-stashed-on-one-pass-keeps-its-capture-past-the-later-builds.loft`
(a stash on one pass, by a literal or a parameter) and
`2719-a-closure-stashed-on-every-pass-reads-the-local-a-pass-rebound.loft` (clean only with
the graphs' veto).

## The graph set beside the records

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
  expression (a coalesce block) is followed too;
- a join bind (`OpBindOrCopy`, `Run::join_bound`) adopts the value's store where it is not
  the witness's, and copies it where it is;
- a reassignment frees the store it displaces as its lowering does: before the value unless
  a witness names that store (`DisplacedFree::Pre`), or after it unless the value names it
  (`DisplacedFree::Stash`); a graph that cannot say keeps it.  A stashed free reaches a
  parameter's store only as the records judge it (`@FR-F-ParamRebind`, `Run::stashed_free`):
  a visible by-value parameter the local named alone before the bind, rebound to a value that
  cannot be that store
  (`LOFT_RECORDS_SHAPES_NO_DISPLACED=1` frees nothing);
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
- a statement that answers no value — a bind, a void call, a release, an inserted statement,
  a test whose arms are such statements — leaves the block's value as it was (the cleanup a
  coalesce block runs after its value, as the records' `seq` keeps it);
- a block's end forgets the locals scoped to it, so two graphs that differ only in a dead
  temp are one (`LOFT_RECORDS_SHAPES_NO_SCOPE_END=1` keeps them);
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
- a bind never takes a node of a site the records say the local cannot name: there it is
  unknown (`LOFT_RECORDS_SHAPES_NO_REDUCE=1` skips the check);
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
The graphs also VETO a records finding (`VETO <fn>:` in place of its `RED` line, counted in
`STORE-SHAPES:`): a `use-after-end`, `re-free`, `double-end` or `wrong-end` about a local (the
first name in its text) at a line where the graphs followed the whole function (none gave
up, none forgot a local), saw a free or read of that local with every graph knowing its
target (a store or null, never unknown or maybe freed), and found nothing at that line
(`ShapeRun::vetoes`; `LOFT_RECORDS_NO_VETO=1` vetoes none).  Guard:
`rules/closures/L-CapKeep/2719-a-closure-stashed-on-every-pass-reads-the-local-a-pass-rebound.loft`
reads clean only with the veto.  The graphs also veto a records LEAK of a store of site `s` (`ShapeRun::vetoes_leak`;
`LOFT_RECORDS_NO_LEAK_VETO=1` vetoes none): where they made stores of `s`, never let one go
while live (no name, argument or slot reaches it, `ShapeRun::lost`), and at every exit reach
each live one from the answer or a parameter (`exit_live`; `exit_unsure` where an unknown
target could be it).  A store whose local a call may write back over (`f(OpCreateStack(w))`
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

## Open work

- **Three defects owe their records and checker half** (§ Every new defect; each has its
  compiler cure):
  - *A renamed return buffer's lifted tail* — cell `O-Oracle/a-rewritten-enum-tail-in-a-renamed-
    return-buffer-is-lifted-and-freed`.  `own_sweep.py --cell` reads **MISS** (leak).  Owed: a
    `LOFT_NO_*` switch on the cure (inline returns asking for the buffer by position, not by the
    name `__retbuf`), the record of the lift the inline-return pass makes for a callee whose
    buffer was renamed, and `@catches:` on the cell reading CAUGHT.
  - *A first bind's stale slot on the C backend* — cell `H-FreeTwice/a-temporary-first-bound-in-
    a-loop-takes-no-store-it-moved-on`, cure switch `LOFT_C_FIRST_KEEPS_SLOT=1`.  The sweep reads
    CLEAN: the double free exists only in the C writer's assumption that a first bind's slot is
    its own, which the IR the records read does not carry.  Owed: decide its home — a record of
    a local whose value moved on to another name (the slot names a store it no longer owns), or
    a lowering-census row for a first bind the C writer lowers into its held store.
  - *`Optional(Unknown)` in the pass-1 view mark* (`reads_a_record_local`, `@FR-O-Borrow-Final`)
    — the cure follows the self-host porter's report; no program here fails without it.  Owed:
    the porter's failing shape as a suite cell, then its checker reading.

- **The graphs beside the running program.**  At a line `loft debug` stops at, the frame's
  real heap should match one graph of that line's state; none matching is a fault of the
  graphs, named there.  It would test the graphs against the run rather than the suite's
  runtime detectors.  Not built; no trigger yet.

## Phases

1. **Records beside the checker.**  Build the records as an observer (the shipped code stays
   byte-identical) and print them with `LOFT_STORE_TABLE=<fn>`; `LOFT_OWN_ORACLE=check-records`
   reports their findings, and `scripts/own_sweep.py --oracle check-records` measures them.
   Built: `src/store_records.rs`.
2. **The lowering decided once.**  Built for the store effect: `bind_lowering` decides every
   assignment's arm and displaced free, the bytecode writer and the records read only that,
   and the C writer is held to it by the census gate above.  Not built: the decision as a node
   of the IR, which phase 5 needs before a writer can stop asking `bind_lowering` per site.
3. **Checks on the records.**  Re-base the leak, double-end, use-after-end and wrong-end
   checks on the records; drive the sweep's MISS and STATIC counts to 0, one shape at a time,
   each with its suite cell.
4. **Gate.**  The suite runner and CI fail on a checker finding, as they do on a runtime one.
5. **Frees from the records.**  The code generator places frees from the records, and the
   `deps`-derived facts become one input to them rather than a second answer.
6. **The port's own decisions.**  The checks read only `Data` (`lifetime_check::observe`), and
   `ir_read::read_data` rebuilds a `Data` from a store image, so the self-hosted front end's IR
   can be checked directly once it carries the port's own scope pass: today gate E compares the
   PARSED stage, before any scope pass, and the records judge the frees that pass inserts.  First
   step then: compile, `ir_store::materialize_data`, `read_data`, and the findings equal the
   original's on every suite cell; then a `--lifetime-check-image` entry for the gate.
