<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# STORE_RECORDS_OPEN.md — what the store records do not see yet

The open work of the store records and their checker ([STORE_RECORDS.md](STORE_RECORDS.md)): read it
before you take a `MISS` of the sweep in hand, and take an item out when its cell reads `CAUGHT`.

- **The loft-in-loft checker** (`selfhost/src/store_records_*.loft`) does not follow a callee's
  fresh fn answer (`LOFT_RECORDS_NO_FN_FRESH`, `LOFT_RECORDS_NO_DISPLACED_FN`) nor the closure records a tuple answer carries
  (`LOFT_RECORDS_NO_TUPLE_FN_FRESH`); no gate compares the two checkers yet.
- **A false `copied-lease` report for a nullable answer.**  `h.own = may(n)`, where `may` answers `D?` and ends in a
  call, is copied by the code generator, which frees the source bare and empties its name.  The records do not see
  that, and report two hooks for one value; the program runs one.
- **Many independent choices in one function are slow to check.**  Each `if` or `match` whose
  arms leave the frame's temps in different states doubles the heap graphs that follow it, and
  past a few the set stays at its cap (`CAP`, 256) for the whole walk, which is the cost, not the
  merge of the graphs ([measured](STORE_RECORDS-history.md#many-independent-choices-in-one-function)).
  Owed: fewer graphs, by letting a temp's state go where nothing reads it any more.  Until then a
  suite cell gives each kind of place a test function of its own.
- **These defects owe their records and checker half** ([STORE_RECORDS.md](STORE_RECORDS.md) § Every new defect; each has its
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
  - *An answer that refers to a record of its own* — cells `H-RefHome/3603-…`, cure switches
    `LOFT_NO_KEPT_ANSWER=1` and `LOFT_NO_ANSWER_HOME=1`: **MISS** (use after free).  Owed:
    `Carries::links` keeps a parameter's reference into itself (it drops `from == to`), so that a
    copy of the answer points at the answer's store, and a read through the reference
    (`OpGetDbRef` of a field of the holder) is a use of that store, as a call that reads the holder is.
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
    Six more cells move with the switch and read MISS for the same reason; each gets its
    `@catches` line together with that record: `F-Ret/3077-a-vector-member-of-a-discharged-call-…`,
    `H-FreeTwice/3077-a-collection-read-out-of-a-call-…`,
    `H-FreeTwice/3077-a-member-read-out-of-a-discharged-call-…`, `L-CapOwn/3139-…`,
    `L-CapOwn/3139c-…` and `L-CapOwn/a-closure-that-writes-a-part-of-a-value-without-a-name-…`.
  - *A call handed the caller's buffer, its answer copied* — cell
    `H-FreeTwice/a-call-whose-answer-is-copied-keeps-out-of-the-callers-buffer`, cure switch
    `LOFT_NO_FRAME_BUFFER_FOR_CALL=1`.  The sweep reads **MISS** (double free).  Inside a circle of
    calls the return class (`Ownership::return_ownership`) depends on which member was asked first:
    the generators bind the answer as a join on an argument and adopt the caller's buffer, the
    records ask alone, get a join on nothing and read a copy.  Owed: a class settled for the whole
    circle, the record of a join that adopts the caller's buffer, and `@catches:` on the cell.
    `refs/keep/tuxedo-loft2-circle-class-wip` holds both as an experiment that reads CAUGHT.
    With it belong the returns whose borrow the two passes of the parser still read apart
    (`scripts/return_drift.py`); neither kind answers wrong, and the first costs a copy.  In loft in
    loft's elaborator they are 15 where pass 1 names a parameter and pass 2 finds every exit copied
    (`deliver_arms`, `fill_return_copy`), and 3 where only pass 2 names one, through a local that
    holds a copy (`visit`, `held_slot`, `own_handed_binds`).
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
