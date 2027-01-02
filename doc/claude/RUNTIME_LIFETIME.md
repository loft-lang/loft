# RUNTIME_LIFETIME.md — run-time lifetime mechanisms, and their removal

loft decides who owns a value and where it is freed **at compile time**.  This document is
the register of the places where that decision is still made at **run time**, why each one is
a debt, and the check every PR runs so that no new one comes in.

## The rule (owner)

**No run-time mechanism decides a lifetime.**  Who owns a store, and where it is freed, is the
compiler's decision.  A reference count, a garbage collector, a thread local, or a test that
runs on each execution to pick which holder releases a store, is not a cure for a lifetime
question.  It is allowed only in a very outward circumstance that is almost impossible to
determine any other way, and only with the owner's explicit acceptance (§ Allowed).

**Replacing one run-time mechanism with another is not a removal.**  A count swapped for a
per-run identity test still decides the lifetime at run time, and breaks the rule the same
way.

## Why these mechanisms are not wanted

1. **They cost at run time, in every program that reaches them.**  The price is paid on
   every execution of the code they guard, not once when the program is compiled.
2. **They make optimisations impossible in many cases.**  An optimiser can move, merge or
   elide a release only when it knows where the release is.  A release that depends on a
   count or a run-time test cannot be reasoned about, so the code around it stays as written.
   The data structures themselves depend on it: a record can be placed in stack memory, and
   the C backend can emit plain `malloc`/`free` code for a vector, only where the compiler
   knows when the value ends.  Once a run-time mechanism takes over a data structure's
   lifetime, those representations are out of reach for every value it touches.
3. **They slow every parallel routine.**  The bookkeeping — a count, a table of holders, a
   flag — is written whenever a value is shared or let go, and under `par` several cores
   write it.  Each write invalidates that cache line in every other core's cache.  There is
   no good place in memory for it: kept beside the data, it shares the data's cache lines;
   kept apart, it is one more line every core contends for; kept per thread, it is a thread
   local and still has to be reconciled.  A release the compiler placed writes nothing shared.
4. **They hide bugs in the lifetime code.**  A wrong ownership decision in the compiler
   becomes invisible: the mechanism absorbs it at run time instead of surfacing it as a
   refused program, a failing test or a checker finding.  The defect stays, and only its
   symptom moves; a mechanism can even get its own case wrong with nothing reporting it
   ([RUNTIME_LIFETIME-history.md](RUNTIME_LIFETIME-history.md) has one).
5. **Each one invites the next.**  A mechanism that already exists is the easiest answer to
   the next lifetime bug, so it spreads one "just this case" at a time.  Its presence is a
   reason to remove it, not a pattern to follow.

## What counts

A **decider** — code that, on each run, chooses whether or where a store is released — counts.
A **check** does not: a detector that only reports a fault (`LOFT_STRICT_STORES`, `LOFT_POISON`,
the `@FR-H-DropOnce` marks `OpDropEnter`/`OpDropLeave`, which run outside a production run and
a shipped build) changes no release, and stays.
**A comparison of what is there already** is no mechanic either (owner), where it decides no release.  `&a == &b`, put in
by the compiler to see whether two names are one record, reads two places and keeps nothing.  What is not wanted is state
that loft adds for itself, a count, a table or a mark: every site has to keep it right, and one that forgets makes it
wrong.  A test that chooses whether a store is released stays a decider, and has its row below.
**Teardown** does not either: when a fault jumps out of a test or a lazy driver call, every
store that call made and did not free is released at the call's end, as a process exit releases
everything.  It chooses no owner among holders, so it needs no § Allowed row (@C196).

## The register

`scripts/runtime_lifetime.py` counts each mechanism's source sites; its ids are the rows below.
⚠ It counts this compiler's source, not what the compiler emits: a change that gives an emitted copy a comparison it did
not have moves no row.  Compare the emitted C before and after (`--native-emit`) for that.
Its `loft` and `own` columns count the compiler written in loft (`selfhost/src`, `lib/loft_*`),
under the same names and under names of its own; they are reported and fail nothing.

| Id | Mechanism | What it decides at run time | Where |
|---|---|---|---|
| M1 | The closure-copy share count | — none: a closure read out of a struct field is called where it is read (`@FR-L-FieldCall`), so no copy is made and no store is shared; the row keeps it at zero | — |
| M2 | Store identity test (`OpDistinctStore`) | whether two references name the same store, to skip or move a release: a fn-ref let go while another name holds the record (`@FR-L-CapKeep`), an owner witness (`@FR-O-Witness`), a stored `reference<T>` released only in its holder's store (`@FR-H-RefHome`), the capture take-over | `src/scopes/` (scan_set, get_free_vars, closure_keep, …), `src/capture_takeover.rs`, the cascades in `src/parser/definitions.rs`; its sibling `OpBindOrCopy`, the `@PLN85` join bind that adopts a call's fresh answer and copies one in the witness's store (`state/io.rs` `bind_or_copy`, counted as M2-J; the C writer's compare is in M2-w).  M2-J also counts the whole-value copy of a local, which uses the op with its source as its own witness for its null test and decides no lifetime |
| M3 | Free unless a witness names it (`OpFreeRefIfDistinct`), and its siblings `OpReleaseRecIfDistinct` (a record released unless it is the answer), `OpFreeRefUnlessEntry` (a promoted return buffer's displaced store, kept also when it is the one the caller handed in, @FR-O-Buffer) and the frees the writers synthesise with no IR node (the interpreter's `generate_set_inner`, `free_stashed`, `release_caller_hidden_arg`, `generate_call`, `set_var` in `src/state/codegen.rs`; the C writer's `link_rebind` in `src/c/body.rs`) | whether a call's result buffer was used by the callee or left as an orphan to free | `src/scopes/get_free_vars.rs`, `free_vars.rs`, `src/opt/`; C: `loft_free_var_distinct`, `loft_free_displaced`, `loft_release_rec_if_distinct` |
| M4 | Store liveness test (`OpStoreLive`) | whether a store is still allocated before it is read, handed on or freed | `src/capture_takeover.rs`, `src/scopes/` (capture_adoption, owner_handover, drops, …) |
| M5 | Shared fn-ref detach (`OpFnRefDetachShared`) | whether a rebind hands the same closure back, so the displaced value releases nothing | `src/scopes/closure_keep.rs` |
| M6 | The capture take-over (`@C180`) | whether a closure kept past its argument's owner takes that store over, tested at each release of the owner | `src/capture_takeover.rs` |
| M7 | Thread locals | — nothing: there is none in the tree, for a lifetime or anything else (`tests/par_contexts.rs::no_state_is_a_thread_local`; [THREADING.md](THREADING.md)) | — |
| M8 | Call-bracket free protection, a per-store count | — none: no store carries the count and no free reads it; each case is answered by the compiler (the `B-Ref-Source` refusal of a plain parameter's hand-off, the `B-Ref-Reshape` refusal).  The row keeps the floor at the two no-op natives the self-host port's native numbering still names | `protect_store_frees` / `unprotect_store_frees` (`default/01_code.loft`, `src/native.rs`) |
| M9 | Generator argument holds, a count | a free deferred to the last of the caller's scope and the generator frame (`@FR-G-Arg-Rebind`) | `Store.frame_holds`, `hold_for_frame` (`src/database/allocation.rs`), `loft_hold_for_frame` |
| M10 | Generator frame holds, a count | a generator frame and its heap locals freed by the last holder (`@FR-G-Hold`) | `OpCoroutineRetain`, `free_coroutine`, `loft_gen_free` |
| M11 | Fn-ref return hand-up, a table and an allocation-serial test | — none left: both backends take it from the compiler (`@FR-O-Opaque`: every function made a value, and every `par` worker, answers a store its caller owns); the row keeps it at zero | — |
| M12 | Liveness skips that mask a defect | a cascade or free skipped because another path already released the store | `drop_fn_ref` (`src/state/mod.rs`), `loft_drop_closure` (`src/c/fnval.rs`), `free_coroutine`'s locals — no pattern counts them: read the diff |
| M13 | Allocator parking: five caches | park or pool a freed carrier instead of freeing it, by a table: the slice carriers (`loft_slice_take`/`give`), the fn-ref park (`loft_park_take`/`put`), the work-text park (`loft_wpark_take`/`put`), the text pool (`loft_tp_take`/`give`), the kept blocks (`loft_keep_take`/`give`) | `src/c/loft_rt.h`, `src/c/loft_text.h` (C only) |
| M16 | `par` worker store boundary, a store-number test | whether a store a `par` worker's answer names is the queue's to free or the caller's: by its number against the stores the caller had before the dispatch (the interpreter), by its serial (loft in loft's runner); the C backend reads it from the compiler (`@FR-O-Opaque`: a worker borrowing an argument is called through its value body) | `revive_record_chain` (`src/parallel.rs`), `ParJob.since` (`lib/loft_vm/src/natives.loft`) |

### Watched — counted, not deciders

Two rows the script counts and reports, but which pick no release.  A change that makes one
pick whether or where a store is released turns it into a decider.

| Id | Mechanism | Why it is not a decider | Where |
|---|---|---|---|
| M14 | A hash table's entry ownership, set at run time | the release point is the compiler's; the bit picks only the ROUTE — an arena slot freed in place, or the entry's own record deleted (`@FR-Col-Inline`) | `loft_h_release_removed`, `loft_hash_owns_entries` (`src/c/loft_hash.h`), `hash::owns_entries` (`src/hash.rs`), `Stores::hash_owns_entries` (`src/database/search.rs`) |
| M15 | A removed record's `referenced` mark | it releases nothing: it is how `(H-Removed)` is met — a link to a removed record reads null, and which record a removal ends is data, so the mark is set where a link is stored and read where a record is removed | `Store::note_referenced` and its field (`src/store.rs`), `loft_st_note_referenced` (`src/c/loft_store.h`) |

### Rows a static rule already answers in part

**M2, a vector local fed only by its own producers** (`@FR-O-Owner`).  A vector local whose
elements have a drop cascade is released by NAME at a rebind (`producer_owned_vectors`, then
`Scopes::producer_owned_rebind`) when every value it holds comes from a producer of its own: a
call buffer its binds hand their callee, or a literal backing.  Exactly one producer then names
the value at a time and every other holds the sentinel, so nothing asks at run time which one
held it.  A local qualifies only when it is a plain local (no argument, capture or compiler
temporary), every bind is a call handed one of its buffers, a literal backing or the null
pre-init, its deps name only its producers, and no other statement hands its buffers to a
call — a buffer shared with another bind could hold that bind's value, which a release by name
would take.  Every other vector local keeps the run-time release (`Scopes::vector_call_rebind`),
which asks store identity: right for these shapes too, only slower and opaque.

### What M11 answers, which its replacement must keep

When a frame entered through a function value returns a store, the compiler now answers each
point below on both backends (the `par` queue's own question is M16's):

- **The call site's return buffers are freed, except the one handed back.**  `fn_call_ref`
  allocates them; the kept one is matched by STORE, not by the whole `DbRef`, because a callee
  may answer a record or a position inside the buffer.  The buffer variable is compiler-made
  and appears only in return-delivery code, so nothing outside the callee can hold the rest.
- **A store minted during the call moves up one frame.**  Its allocation serial is above the
  snapshot taken when the call began; the callee does not free what it returns, and the caller
  may be a forwarding function whose return type says nothing about it.
- **A store that predates the call is a borrowed return.**  It is a capture or an argument of a
  frame further up, and no caller may free it as the callee's fresh temporary.  The frame does
  not act on it: it sets `fnref_borrowed_return`, which the caller's next bind consumes,
  because the free to refuse is the caller's.  Every other return clears the field, so no
  stale marker outlives the value it describes and clears the free-source bit of an unrelated
  copy.
- **…except the call site's own buffers.**  They are recorded before the snapshot, so their
  serials read like a capture's, yet the caller owns them outright and its `OpCopyRecord`
  releases them.  Read as captures, each call's buffer would survive to the caller's own
  return: the allocation and free counts stay equal and only the number of live stores grows,
  until the store table runs out — a shape no leak gate reports.
- **Entries of a frame that unwound another way** (a coroutine truncation) are dropped, not
  freed: the value they name is not that frame's to judge any more, and a leak is the recoverable
  direction.

How each row goes, by root cause and phase:
[plans/239-runtime-lifetime-removal](plans/239-runtime-lifetime-removal/README.md) (@PLN239).
Every row is owed a static replacement: the rule that lets the compiler place the release
itself.  Where the formal rules already state the owner — `(L-CapOne)` and `(L-CapKeep)` in
[formal/closures.md](formal/closures.md) for M1, M5 and M6 — the replacement starts from that
rule, not from a new mechanism.

## Allowed

A run-time decider is kept only when the owner has accepted it, for a circumstance outside
the program that the compiler cannot know (for example, what a foreign library or another
process does with a store).  The acceptance is a `@C` decision
([DESIGN_DECISIONS.md](DESIGN_DECISIONS.md)) whose **Why** names that circumstance, and a row
here that cites it.  No row carries one now.

### Accepted until their phase removes them

The owner let these through ONE PR as temporary, each owned by the @PLN239 phase that removes
it; none is a circumstance outside the program.  **No decider is added this way again**: a new
one is removed before its PR opens, and a stream that needs one adds the case to @PLN239 instead.

| site | mechanism | what it decides at run time | removed by |
|---|---|---|---|
| `src/capture_takeover.rs` (@C180) | M6, with its M2–M5 tests | whether a kept closure takes its owner's store at the owner's end | @PLN239 P5 S9 |

## The PR phase

Every PR runs the run-time lifetime audit before it opens
([DEVELOPMENT.md § The PR cycle](DEVELOPMENT.md#the-pr-cycle), step 4).  It is an
**analysis by reading**, and the script is only its floor.

**No test or count catches every mechanism.**  The script finds the names it was told about.
A new decider is easily hidden from it: a new op, a new field in a store or a record, a
condition built from ops that already exist, a check moved inside a runtime function, a free
that simply does not happen on some path.  A passing count proves only that the KNOWN
mechanisms did not grow.  So the audit reads the PR's diff for the thing itself:

1. **Read every changed site that releases or keeps a store** — a free, a drop hook or
   cascade call, an owner slot written, a release skipped or moved — in the compiler
   (`src/scopes/`, `src/parser/`, `src/capture_takeover.rs`, the cascades), the runtimes
   (`src/database/`, `src/store.rs`, `src/c/`) and the `#rust` templates in `default/`.
2. **Ask of each one: is the release decided by the compiler, or by a value only the run
   knows?**  A condition on a store's identity, liveness, a count, a flag set on another
   path, or a lookup in a table, makes it a run-time decider.  A decider is removed before
   the PR opens, or carries the owner's acceptance (§ Allowed).  A new one goes into the
   register and into the script, so the floor rises.
3. **Run the floor:**

   ```bash
   scripts/runtime_lifetime.py --against origin/main   # exit 1: a known mechanism has more sites
   scripts/runtime_lifetime.py --sites M2              # every site of one mechanism
   ```

   A site count is a trend, not a proof: a moved site counts once on each side, and a site
   that only RECOGNISES an op (a pattern match in an optimiser) counts like one that emits it,
   so a delta is read with `--sites` and a recogniser is reported as +0.
4. **Analyse one register row toward its removal**, and put it in a comment on the PR with
   the census table: the row's sites, the static rule that would replace it, and the probe that
   shows the rule holds.  The PR text itself describes only the PR's code
   ([DEVELOPMENT.md § Writing the PR text](DEVELOPMENT.md#writing-the-pr-text)).
