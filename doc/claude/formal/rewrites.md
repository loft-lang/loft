<!-- size-exempt: a formal rule doc, read by rule tag and anchor (DOC_QUALITY § Maintainer docs 2) -->
<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Rewrites — the cheaper forms, which phase applies each, and what each one assumes

**Scope.** The forms a compiler phase substitutes for the plain one when a side condition
holds: a vector header derived once for a loop, a record scalar read once, a view's header
taken at its binding, a stdlib wrapper emitted as its op, a callee handed the values its caller
already holds, a loop tested at its bottom.  Each is a REWRITE — the program's observable
behaviour is unchanged.  ONE rule states one fact, whichever phase applies it: the IR phase
(parser and scope pass — both backends run the result), the C generator (`src/c/`), or the
INTERPRETER's bytecode generator and runtime (`src/state/`).  `(R-Phase)` names the three and
the oracle each has; a rule says which phase applies it when it is not the C generator, the
default for the rules that name no phase.  The rules only the retired rustc writer applied are
recorded in [rewrites-history.md § Retired with the rustc writer](rewrites-history.md#retired-with-the-rustc-writer-pln225-r5).
The runtime-side units of the same arc (the per-allocation and per-record
bookkeeping, the append path) are not rewrites and are not here; the IR lowerings
both backends share (the fused scalar append, append in place) belong to the
chapters of the constructs they lower.

**Why a chapter.** Every rewrite rests on ONE invariant, and a code site needs a name to cite it.  A rewrite that
COMPOSES others (R-Inputs takes R-Callee's admission, R-Scalar's and R-Header's
candidates, and moves them through a call) needs them as citation targets.

**How a rule is written.** Shape ⟹ emitted form, under a side condition; then the
switch that restores the previous emission and the falsifier that catches a stale
assumption.  A site enforcing a rule cites its `@FR-R-…` tag
([README.md § Rule tags](README.md)).

## Rules

### Every rewrite is switchable and falsifiable

```
  (R-Switch)     a rewrite ships with a GENERATION-TIME switch that emits the previous
                 form, and with a falsifier: a checking form that re-derives what the
                 rewrite assumed and panics when it is stale (LOFT_HOIST_VERIFY=1), or
                 an emission pin where there is nothing to re-derive.  The interpreter
                 applies no GENERATOR rewrite and is the oracle of every cell of one.
                 BOTH-BACKEND CLAUSE: a rewrite the parser or the scope pass applies —
                 so the interpreter runs it too — has no interpreter oracle, and where
                 it also has no checking form (the ownership / buffer family:
                 O-LazyBuffer, O-Move's adopt, O-Buffer's reuse, R-Place,
                 R-InPlaceLiteral, R-ValueRecord) its falsifier is the SWITCH A/B: the
                 script corpus and the language suite run with the switch off and
                 on, and any output difference is a defect.  Every switch has a word
                 in `scripts/switch_kinds.tsv`, and `optimisation` is the word this
                 clause asks about; a difference a rule was read for stands in
                 `scripts/switch_texts.tsv`.  The A/B of a rewrite runs before it lands, by hand
                 (`scripts/switch_ab.py`, or `.github/workflows/switch-ab.yml` with
                 `switch=`); in the gate's weekly run after it changed; and for every
                 release, with every other optimisation.  The A/B
                 compares SEMANTICS, per (R-Escape): an `advice[avoidable-copy]` and a
                 store dump's `bc:` offset report a representation and are not compared.
                 CURE CLAUSE: a switch whose off form is a DEFECT a cure removed (kept as
                 the first bisect step for it — LOFT_NO_OWNER_WITNESS, LOFT_NO_CALLEE_DISTURB,
                 LOFT_NO_APPEND_STAGING) cannot be A/B-clean.  Its falsifier is the
                 reverse: each guard written to catch that defect declares it
                 (`// @catches: LOFT_NO_<CURE>`) and MUST move with the switch, and a
                 declared guard that stops moving is a defect of its own
                 (`scripts/catches_records.py`, in every PR).  Its word is `fix`, and no
                 other program is run under it.
                 CENSUS CLAUSE: a rewrite counts each site it ADMITS
                 (`rewrite_census::fired("R-…", n)`, never at a decline), and the
                 counts over the benches, per compiled writer (the Rust and the C
                 emission), are a committed baseline
                 (`bench/portal/rewrite_census.tsv`): a later fix that tightens a
                 condition shows as a DROP, named by rule, bench and writer, in
                 `make rewrite-census` and on the PR — a loss no timing resolves.  A
                 deliberate decline lands with `make rewrite-census-bless` in its
                 own commit.  Counted: every entry of this register, under the name
                 `R-<Entry>` or `R-<Entry>/<clause>`, unless `CENSUS_EXEMPT`
                 (`scripts/rule_tags.py`) lists it with its kind and reason — a rule
                 about rules, a condition other admissions ask, the interpreter
                 executor's shape, a per-type runtime shape, or a rule not built.
                 `rule_tags.py phases --check` (in `make rewrite-census` and `make
                 ci`) fails on an entry neither counted nor listed and on a census
                 name that is no entry.  A parser or scope-pass rewrite counts at its
                 admission (the standard library's own admissions included, one
                 constant per program), the interpreter's bytecode generator per
                 function it generates, a writer where it emits.
                 INTERPRETER CLAUSE: a rewrite the interpreter's bytecode generator or
                 runtime applies — native never sees it — has NATIVE as its oracle, the
                 mirror of the generator rewrites: the guard's cells run on both
                 backends and agree, the switch off and on, an emission pin on the
                 bytecode (`loft introspect`), and the census, which counts the
                 generator's admissions under the `interp` phase.  A TIMING of such a rewrite is read on
                 two builds that differ only in it with the layout pinned
                 (INTERPRETER_PERFORMANCE.md § Measuring an interpreter change):
                 two ordinary builds differ by 15 % at identical instruction counts.
  (R-Phase)      every rule is APPLIED BY one phase, and the phase decides its oracle:
                 the IR phase (both backends run the rewritten IR — the switch A/B is
                 the oracle, BOTH-BACKEND CLAUSE), the C generator (the interpreter
                 is the oracle), or the interpreter's generator / runtime (the C is
                 the oracle, INTERPRETER CLAUSE).  One FACT may be applied by two
                 phases — the C's generator and the interpreter's generator each
                 dropping a reservation the append repeats — and is then one rule with
                 a clause per phase, never two rules.  The applied-by is MEASURED: the
                 census credits each admission to its phase (`parse`, `ir`, `interp`,
                 `c`), and `bench/portal/rule_phases.tsv` holds, per census
                 name, the phases that applied it over the benches
                 (`scripts/rule_phases.py`, which also derives where the rule is
                 decided), rendered as `## Applied by` below — the one place this
                 register states a rule's phase.  `make rewrite-census` fails when
                 that set changes, and the doc-drift check when the section and the
                 table disagree.  A rule
                 moved from a generator into the IR phase keeps its name; the move is
                 the table's change, blessed in its own commit.  ONE PLACE: a rule the
                 IR phase applies has no writer clause and no writer compensation —
                 a writer's site of it only SPELLS what the IR decided (the call it
                 emits, the form it renders) and its comment says so; a writer clause
                 for a form the IR does not take, a writer recognising another phase's
                 output so that a further rule still applies, or a decision each
                 consumer recomputes is the rule in two places (`rule_tags.py sites
                 @FR-R-<rule>` shows where it lives) — unless the rule states a
                 writer-only clause for shapes whose IR spelling would remove no
                 interpreter work (an open build that skips whole-program IR
                 rewriting, or a leaf form whose IR spelling costs what the buffer
                 form costs).
  (R-Escape)     the contract is SEMANTICS — what a program computes and can observe —
                 never a representation: how many stores or copies a value takes, or
                 where it lives, is the compiler's to change wherever the rule's
                 CONDITIONS are validated on the IR, and where they cannot be the
                 rewrite declines to the unrewritten form.  The one boundary is a
                 library's exported API, whose callers the compiler cannot see: a
                 construction that ESCAPES the unit — answered to, stored by, or
                 handed to code outside it — keeps the representation the API
                 promises, and the boundary materialises whatever an internal rewrite
                 made of it; one that does not escape may be rewritten in any way its
                 conditions allow.  (@C122.)
```

**`(R-Escape)` in words.** Every rule below asks for permission from nobody: it states
the conditions under which a program cannot tell the rewritten form from the written one,
and the compiler validates those conditions or declines.  What it may never do is change
a value, a fault or an effect (@C120 is the same principle from the other side), or hand a
representation of its own choosing across a library's API, where the callers that would
have to validate the conditions are not in the compilation.  The freedom rests on loft having
no construct that observes representation — no address, no raw buffer, no `unsafe` (@C135);
the two places representation IS observable, a package's native code and a store bound to a
file, are boundaries every rule here respects.  `(R-ValueRecord)`'s bridge
clause is the existing instance — a value tuple inside the library, the promised record
at the boundary — and `(O-ViewField)` takes its scope from here.  A user PROGRAM is a
closed unit (every use is in the compilation; a fn-ref call is a match over known
definitions), so every condition is decidable in it and the only boundaries left are
where a representation is turned back into the promised one: a call into a `use`d
library, the live-reload arm, and a record's layout in a store (@C122's corollary).
And the UNIT is a build decision: a release copy of a program (`--ship`)
emits its `use`d loft libraries' reachable functions into the one program it compiles,
so there a loft-to-loft library API is no boundary at all — a library is recompiled
with the game rather than reused as a binary — and what remains is a package's `#rust`
native (a C ABI), the live-reload arm, a stored record's layout and a placed library
(PLACEMENT.md § 4 is this rule at the wire).  A library's own published cdylib is the
build in which its API keeps the promised representation for callers it cannot see.

**In words.** The switch is the before-half of an A/B on one binary and the first
bisect step for a native-only wrong answer; the falsifier is what makes "the values
agree" a proof rather than a coincidence — a header-served read and a runtime read
of an unmoved vector answer the same number, so agreement alone cannot tell a sound
rewrite from a lucky one.  `PERFORMANCE-history.md § Design: P2` and `NATIVE.md` list the
switches; `hoist_verify` in `Output` is the one flag every checking form reads.

**The both-backend clause in words.**  `LOFT_STRICT_STORES` and `LOFT_POISON` catch a leak or
a double free; they do not catch a stale VALUE, and a rewrite the interpreter shares gives
the two backends the same wrong answer, so their agreement proves nothing.  For this family the switch is the
only second answer there is, so it is run over everything, every night, rather than only when
someone already suspects the rewrite.

### The copies a bind means, and the rewrites that spare them

`(B-Copy)` gives every plain bind, field store and element store the source's value AT THE
store, and `(H-Copy)` makes that a copy whenever the value lives on the heap (binding.md,
heap.md, @C181).  The copy is the meaning; the rewrites below omit it where no program can
tell, and each keeps the answer the copy gives.  Each names what it spares, when the copy
cannot be observed, and the switch that restores the copy.  A copy a rewrite spares is
observed exactly when the source's bytes change, move or are released while the spared
binding still reads them, or when something writes through that binding — so every condition
below is one of those events ruled out over the binding's live range.

| Rule | The copy spared | Unobservable when | Restores the copy |
|---|---|---|---|
| `(B-View)` (binding.md) | a plain PROJECTION bind (`c = o.inner`, `e = v[i]`, a place return, a value branch's arm) | nothing writes through the binding, nothing writes its place, and its container is not disturbed while it is in use (the view walk, `scopes::view_walk`) | `LOFT_NO_WRITE_ROOT_INDEX` (an index's locals count as written: `stack[base + op.a] = x` writes `op`), `LOFT_NO_WRITE_CALL_ORDER` (a binding read into a scalar argument counts as read after the call's write); `LOFT_NO_COPY_RULE=1` drops the two write events and is the falsifier of the rule's guards |
| `(R-CopyView)` | the copy of a record VIEW bound once into a local (`t = a`, a join of such views) | `t` is only read, every source closes over parameters, and nothing in `t`'s live range can change, move or free the record | `LOFT_NO_COPY_VIEW_WALK` |
| `(R-LentAnswer)` | the copy a function answers of a list inside its argument (`(F-Ret)`) | the caller only reads the answer, and nothing it runs up to the last of those reads can write, move or free a record the answer holds, or write a part of one, through a `&` link or another name; and no hook, file position or identity test can tell the place from a copy | `LOFT_NO_LENT_ANSWER` |
| `(R-DeferredCopy)` | a whole-value bind from a variable that is itself a view, read only | until a statement that may write the source's store: a guard takes the copy before it | `LOFT_NO_DEFERRED_COPY` |
| `(R-WriteBack)` | a plain bind written through and then written back whole into its own place (`e = v[i]?; …; v[i] = e`) | no exit skips the write-back, no variable of the place changes, no other route reads a field the binding wrote or writes the place | `LOFT_NO_WRITE_BACK_VIEW` |
| `(R-MoveLast)` | the copy of an OWNED local into a field, an element or a literal's field | the local is dead on every path after the store, and source and destination share a store (the bytes are relocated) | `LOFT_NO_TAKE_LOCAL`, `LOFT_NO_LITERAL_HOST`; `LOFT_NO_LITERAL_HOST_BINDS` and `LOFT_NO_MOVE_ONE_BUILD` admit a local bound more than once (`@FR-H-DropOnce`) |
| `(R-Place)` | the copy of a call's result into its one owning destination | the result has one owning destination on every path that keeps it, so it is built in that destination's store | `LOFT_NO_PLACE_RESULT` |
| `(R-InPlaceLiteral)` | the temporary a record literal is built in before it is copied into an existing place | every field is evaluated before the first write, and the old value's heap is released before its slot is reused | `LOFT_NO_ELEMENT_IN_PLACE`, `LOFT_NO_CHILD_LITERAL`, `LOFT_NO_KEYED_IN_PLACE` |
| `(R-MoveChild)` | the copy of a surviving subtree into a fresh record (`h.f = h.f.g`) | the subtree lay inside the record the write replaces, which nothing reads afterwards | `LOFT_NO_MOVE_CHILD` |
| `(R-Compact)` | the vector `t` built from `V`'s own elements in order, and its copy back (`V = t`) | `V` is neither written nor viewed between `t`'s declaration and the bind, and `t` is dead after it | `LOFT_NO_COMPACT` |
| `(R-SelfReplace)` | a vector replaced by itself (`OpReplaceVector(B, x)` with `x = B`'s field) | neither is assigned, handed to a slot parameter or freed between the bind and the replace | `LOFT_NO_SELF_REPLACE` |
| `(R-SliceBorrow)` | the copy of a text slice into a local | the sliced text is a parameter, or a borrowed local, that nothing rebinds or writes while the local is read | `LOFT_NO_SLICE_BORROW` (`LOFT_NO_TEXT_BORROW` for every text borrow) |
| `(R-WorkView)` | the copy of a text build's work buffer into a local | every binding builds into the same work buffer, and the buffer is not rebuilt while the local is read | `LOFT_NO_C_WORK_BORROW` |
| `(R-TextBorrow)` | the copy of each element of a walked `vector<text>` into the loop variable | the body only reads the variable, and writes no store the walked vector lives in | `LOFT_NO_TEXT_BORROW` |
| `(R-DecodeView)` | the copy of a byte span into a `text` or `vector<u8>` field at construction | the byte vector is not written from the construction to the field's last read | `LOFT_NO_DECODE_VIEW`, `LOFT_NO_DECODE_STRUCTURE` |

A cheaper COPY is not in this list: `(R-FlatCopy)` and `(R-ByteCopy)` still copy, by a faster
route.  A `&` link copies nothing to spare (`(B-Ref-Alias)`).

## Applied by

The phase that applies each rule (`(R-Phase)`), as the census measures it.

<!-- BEGIN applied-by: generated by scripts/rule_phases.py --render from bench/portal/rule_phases.tsv; do not edit -->

Per entry, each census name with the phases whose admissions over the bench
programs are not zero; `make rewrite-census` fails when a set changes.  The phases:

- `parse`: the parser
- `ir`: the scope pass, which both backends run
- `interp`: the interpreter's bytecode generator
- `c`: the C writer

| rule | applied by |
|---|---|
| `(R-Alias)` | `/versioned` c |
| `(R-Apart)` | `R-Apart` c · `/records` c · `/records/boundary` c · `/vector` c |
| `(R-AppendTwin)` | `R-AppendTwin` c · `/loop-window` c · `/mint` c |
| `(R-Base)` | `R-Base` c · `/counter` c · `/grid` c · `/guard` c · `/length-local` c · `/split` c · `/wrap-select` c |
| `(R-BoundAppend)` | `R-BoundAppend` parse |
| `(R-BoundedNest)` | `/kernel` parse |
| `(R-BufferReturn)` | `R-BufferReturn` c · `/bind` c |
| `(R-ByteCopy)` | `R-ByteCopy` ir |
| `(R-CSplit)` | `R-CSplit` c |
| `(R-CTable)` | `R-CTable` c |
| `(R-CTail)` | `R-CTail` c |
| `(R-CallLine)` | not counted — executor: a frame's line derived from its call position |
| `(R-Callee)` | `R-Callee` c |
| `(R-CharWalk)` | `R-CharWalk` c |
| `(R-CodeBase)` | not counted — executor: bytecode reads through a cached base |
| `(R-Cold)` | counted; admitted on no bench program |
| `(R-Compact)` | `R-Compact` ir · `/prepend` ir |
| `(R-CompleteWrite)` | `R-CompleteWrite` ir |
| `(R-Const)` | `R-Const` ir · `/fn` parse |
| `(R-CopyView)` | `R-CopyView` ir · `/walk` ir |
| `(R-Counter)` | `R-Counter` ir, c |
| `(R-CtorLiteral)` | `R-CtorLiteral` parse |
| `(R-CursorPlain)` | counted; admitted on no bench program |
| `(R-DeadResult)` | not counted — unbuilt: designed; its switch is planned |
| `(R-DecodeView)` | `R-DecodeView` c · `/structure` c |
| `(R-DeferredCopy)` | counted; admitted on no bench program |
| `(R-Demote)` | `R-Demote` parse · `/place` parse |
| `(R-Destination)` | `R-Destination` c |
| `(R-DischargeInto)` | `R-DischargeInto` parse |
| `(R-DispatchPublish)` | not counted — executor: the lean loop publishes one position per op |
| `(R-DispatchStop)` | not counted — executor: the lean loop tests one flag per op |
| `(R-ElemFirst)` | `R-ElemFirst` ir |
| `(R-ElementPath)` | not counted — executor: the interpreter's element read operator |
| `(R-Escape)` | not counted — meta: the contract every rewrite keeps |
| `(R-ExitVector)` | `R-ExitVector` ir · `/record` ir |
| `(R-ExpPow)` | counted; admitted on no bench program |
| `(R-FastTable)` | not counted — executor: the stack access mode fixed per run |
| `(R-FieldAppend)` | `R-FieldAppend` c · `/bare` c |
| `(R-FileHold)` | `R-FileHold` c |
| `(R-Fill)` | `R-Fill` c · `/guarded` c |
| `(R-FirstClaim)` | `R-FirstClaim` interp |
| `(R-FlatCopy)` | `R-FlatCopy` c |
| `(R-FnRefBuffer)` | `R-FnRefBuffer` c · `/frame` c |
| `(R-FnRefValue)` | not counted — unbuilt: the C declines a value-record plan with a fn-ref dispatch answering a tuple |
| `(R-FormatAppend)` | `R-FormatAppend` parse · `/c` c |
| `(R-ForwardResult)` | `R-ForwardResult` ir |
| `(R-ForwardWalk)` | `R-ForwardWalk` parse |
| `(R-FrameHeadroom)` | not counted — executor: one capacity test per frame entry |
| `(R-Fuse)` | `R-Fuse` interp · `/field` interp · `/jump` interp · `/tag` interp · `/text` interp |
| `(R-GenFrame)` | counted; admitted on no bench program |
| `(R-GenInline)` | counted; admitted on no bench program |
| `(R-GenStep)` | counted; admitted on no bench program |
| `(R-GuardedChain)` | `R-GuardedChain` c · `/operators` c · `/versions` c |
| `(R-HandOver)` | `/rotate` c |
| `(R-Header)` | `R-Header` c · `/apart` c · `/apart-param` c · `/grown` c · `/grown-held` c · `/kept-growth` c · `/kept-twin` c · `/narrow` c · `/rebind` c · `/text` c |
| `(R-HostStore)` | `R-HostStore` ir · `/static` parse |
| `(R-HotInline)` | not counted — executor: #hot operators inlined into the lean loop |
| `(R-InPlace)` | not counted — condition: the write test the header hoists ask; counted under them |
| `(R-InPlaceLiteral)` | `R-InPlaceLiteral` parse · `/child` parse |
| `(R-InRange)` | `R-InRange` parse · `/length-local` parse · `/wrapped` parse |
| `(R-Inline)` | `R-Inline` c · `/helper` c |
| `(R-InlineLeaf)` | `R-InlineLeaf` parse |
| `(R-Inputs)` | `R-Inputs` c |
| `(R-Invariant)` | `R-Invariant` c · `/hoist` c |
| `(R-KeyList)` | not counted — executor: key descriptors derived once per type |
| `(R-KeyedEntry)` | `R-KeyedEntry` ir · `/subscript` ir |
| `(R-LazySplit)` | `R-LazySplit` c |
| `(R-LentAnswer)` | counted; admitted on no bench program |
| `(R-LiftReuse)` | `R-LiftReuse` ir |
| `(R-LitHoist)` | not counted — condition: the invariant-literal analysis R-LoopBuffer's buffer owner reads; counted under it |
| `(R-LiteralAppend)` | `R-LiteralAppend` ir |
| `(R-LiteralWalk)` | `R-LiteralWalk` parse |
| `(R-LoopBuffer)` | `R-LoopBuffer` ir |
| `(R-LoopRecord)` | `R-LoopRecord` ir · `/literal` ir · `/refill` ir |
| `(R-LoopSlot)` | `R-LoopSlot` interp |
| `(R-MaskRange)` | `R-MaskRange` parse |
| `(R-Mint)` | `R-Mint` c |
| `(R-MoveChild)` | `R-MoveChild` parse |
| `(R-MoveLast)` | `R-MoveLast` ir · `/host` ir · `/local` ir |
| `(R-NoThreads)` | `R-NoThreads` c |
| `(R-NonSentinelParam)` | `R-NonSentinelParam` c · `/twin` c |
| `(R-NullSelect)` | `R-NullSelect` c |
| `(R-OpPriority)` | not counted — executor: opcode numbering by priority |
| `(R-OperandSpan)` | not counted — executor: fixed-width operands bounds-checked once |
| `(R-PathRelease)` | not counted — unbuilt: designed, not built |
| `(R-Peel)` | `R-Peel` c |
| `(R-Phase)` | not counted — meta: says which phase applies each rule |
| `(R-Place)` | `R-Place` ir |
| `(R-Prefill)` | not counted — runtime: admitted per TYPE at its first mint |
| `(R-PureReuse)` | counted; admitted on no bench program |
| `(R-Push)` | `R-Push` c · `/read` c · `/sole` c |
| `(R-PushFill)` | `R-PushFill` c · `/fill` ir · `/hash` c · `/held-run` c · `/run` c · `/run-header` c · `/several` ir · `/text` c |
| `(R-PushRec)` | `R-PushRec` c · `/apart` c |
| `(R-QuietLog)` | `R-QuietLog` parse |
| `(R-Range)` | `R-Range` c · `/index` c |
| `(R-RangedCall)` | `R-RangedCall` c · `/guard` c |
| `(R-Rebind)` | `R-Rebind` ir |
| `(R-RecPtr)` | `R-RecPtr` c · `/held` c · `/param` c · `/text` c |
| `(R-RefParam)` | `R-RefParam` c |
| `(R-Refresh)` | `/keep-header` c |
| `(R-RegisterTable)` | not counted — executor: position and stack top passed in registers |
| `(R-RepeatRun)` | `R-RepeatRun` ir |
| `(R-RetAdopt)` | `R-RetAdopt` interp, c |
| `(R-ReturnField)` | `R-ReturnField` ir |
| `(R-Reuse)` | `R-Reuse` ir |
| `(R-Rotate)` | `R-Rotate` interp |
| `(R-SameRead)` | `R-SameRead` parse · `/filed` c |
| `(R-Scalar)` | `R-Scalar` c |
| `(R-ScaleFold)` | `R-ScaleFold` parse |
| `(R-SelfReplace)` | `R-SelfReplace` parse |
| `(R-SharedCall)` | not counted — unbuilt: only its narrow case is built, counted as R-PureReuse/shared |
| `(R-SingleUse)` | `R-SingleUse` parse |
| `(R-SliceArg)` | `/range` ir |
| `(R-SliceBorrow)` | `R-SliceBorrow` interp, c |
| `(R-SliceInto)` | `R-SliceInto` ir · `/transient` c |
| `(R-SpecChain)` | `R-SpecChain` c |
| `(R-SplitTable)` | `R-SplitTable` c |
| `(R-StackBase)` | not counted — executor: a slot addressed from a cached base |
| `(R-StartStep)` | `R-StartStep` interp |
| `(R-State)` | not counted — condition: the hoist state the header rules share; counted under them |
| `(R-StickySum)` | `R-StickySum` c |
| `(R-Stream)` | counted; admitted on no bench program |
| `(R-Switch)` | not counted — meta: every rewrite's switch and falsifier |
| `(R-TableHandle)` | `R-TableHandle` c |
| `(R-Tabulate)` | `R-Tabulate` c |
| `(R-TailSelf)` | `R-TailSelf` parse |
| `(R-TextBorrow)` | `R-TextBorrow` interp, c · `/tested` c · `/versioned` c |
| `(R-TextLen)` | `R-TextLen` parse |
| `(R-TextRun)` | counted; admitted on no bench program |
| `(R-Transient)` | `R-Transient` c |
| `(R-TypedKeyed)` | `R-TypedKeyed` c · `/compound` c · `/remove` c · `/text` c |
| `(R-TypedRead)` | `R-TypedRead` c · `/float` c |
| `(R-ValueLocal)` | `R-ValueLocal` parse, c |
| `(R-ValueRecord)` | `R-ValueRecord` parse, c · `/view` c |
| `(R-VecCopy)` | `R-VecCopy` ir |
| `(R-Version)` | `R-Version` c · `/nest` c |
| `(R-View)` | `R-View` c |
| `(R-WalkPlain)` | `R-WalkPlain` parse |
| `(R-WorkBuffer)` | `R-WorkBuffer` parse · `/onward` parse · `/result` parse |
| `(R-WorkPark)` | `R-WorkPark` c · `/bind` c |
| `(R-WorkView)` | not counted — unbuilt: no code; the C's (R-TextBorrow) format clause covers the shape |
| `(R-WorkerLean)` | not counted — executor: par workers on the lean loop |
| `(R-Wrapper)` | `R-Wrapper` ir |
| `(R-WriteBack)` | `R-WriteBack` ir |
| `(R-ZeroCount)` | `R-ZeroCount` parse |

<!-- END applied-by -->

## The hoist state — what the rewrites compose through

A loop's rewrites do not compose pairwise.  They compose through ONE object, the loop's
HOIST STATE: the map from a vector path to the holder the loop keeps for it, plus the record
scalars it read once.  Each rewrite below is a claim on that state — what it may add, what it
may read, what it must keep current — and the three rules here are what make a combination of
rewrites decidable by a lookup instead of by the order their collectors happened to run in.
([rewrites-history.md](rewrites-history.md) records the first defect this state closed.)

### One path, one holder

```
  (R-State)      a loop's hoist state maps each vector path to AT MOST ONE holder per
                 frame — a plain header (R-Header), a push header (R-Push) or a value
                 handed in from outside (R-Inputs, a twin's parameter) — and every read,
                 write, length and push of that path in the loop serves from that
                 holder.  A nested loop re-uses an enclosing frame's holder for the
                 same path rather than deriving a second; a view of a held path copies
                 the holder (R-View).  Two holders for one path is a defect whatever
                 the values say.
```

**In words.** The holder is the ONE definition of the path's `(store, record, length)` for
the loop; a second one can only ever be the same or stale, and stale is silent.  The state
is built by `hoist::hoistable` — the read candidates, § V-p's callee inputs, then the push
paths, which REMOVE themselves from the read list — and `Output::begin_vector_hoist` binds
one local per entry; today the rule is held by that order, and the closure by construction is
the state-builder refactor queued in @PLN157 (one map, one insert path).  Sites:
`hoist::hoistable` (the push paths leave the read list), `Output::begin_vector_hoist` (the
frames), `Output::bind_view_header` (a view copies a held path's holder).

### The op that changes a held fact refreshes the holder at its own site

```
  (R-Refresh)    a held fact — a header's record and length, a push header's capacity,
                 a hoisted scalar — may be changed inside the loop ONLY by an op that
                 the gate admitted for that purpose, and that op refreshes the holder
                 at its own site before anything else can read it: a push bumps its
                 header's length and re-derives the whole header after a growth; a
                 self-slice pop (OpKeepRange, KEEP-RANGE CLAUSE) sets its header's
                 length to what the runtime wrote and re-derives the header when the
                 runtime moved the record instead; a scalar hoist is evicted at
                 analysis time by the (type, offset) its writes reach (R-Scalar).  An
                 op that could change a held fact and does not refresh it blocks the
                 loop.
```

**In words.** This is why a push may be admitted and an `OpAppendVector`, a remove or a
resize may not: not because they grow, but because only the push's emission refreshes what
it changes.  The refresh includes the RECORD, not only the local: the length is written
back per push so a runtime reader inside the loop (an admitted callee's `len(v)`) sees every
push.  Sites: `Stores::push_hoisted` (bump, write-back, re-derive), `hoist::WriteSet::evicts`
(the scalar half).

**The keep-range clause.**  `OpKeepRange(P, lo, hi, tp)` — `v = v[lo..hi]` over a scalar
element kind — on a pure path P is admitted under the push tier: the runtime keeps the
vector's record (the kept span copied within it, the length written) and answers whether it
did, so the emitter sets the held length at the op's site — the runtime's two clamps over
the length the holder carries — and, where the runtime took the copy form instead (a
foreign or read-only store released and re-appended, or `LOFT_NO_KEEP_RANGE`), re-derives
the whole push header as a push's growth step does.  The popped path holds a PUSH header
(the mutable holder) and joins the pushes' aliasing decision (`R-Alias`): an owned root or
the return buffer, else the loop declines; its root is a mover, so no element base is bound
over its store in that extent (`R-Base`'s growth clause).  A push window excludes it on its
own: the op names the pushed root, which the window's parts may not.  Without the clause
the op declined the WHOLE loop, and three rewrites with it — the stacks' headers, the push
header's appends and the callee's invariant inputs.  Sites: `hoist::keep_range_path` (the
one shape, asked by the gate, the collector and the emitter), `KeepRangeEmitter`,
`Stores::vector_keep_range` (the answer).  Switch `LOFT_NO_KEEP_RANGE_REFRESH` (the loop
declines as before); under `LOFT_NO_KEEP_RANGE` the runtime's copy form takes the
re-derive branch.  Falsifier `LOFT_HOIST_VERIFY=1` (`vector::verify_kept_header`: the
refreshed header against one derived from the record after every pop).  Guard
`loft-suite/rules/rewrites/R-Refresh/1014-keep-range-refresh.loft` (a stack popped while read, a `hi` past the
length, a pop to empty then pushes, two stacks in one body, a pop from both ends under
`len(v)`, a negative bound).

### Two paths may name one vector only where ownership cannot rule it out

```
  (R-Alias)      a rewrite that MOVES a held vector (a push's growth) is admitted beside
                 other holders only when no other held path can name the same vector,
                 decided by OWNERSHIP: a root that is a local owning its store (its dep
                 list empty or naming only its own `__vdb_N` witness, not a `&` link,
                 not captured, not a parameter) or the function's return buffer is
                 EXCLUSIVE; two exclusive roots are two stores.  A parameter cannot
                 alias an owned local but can alias a return buffer the caller offered
                 (§ V-d); a `&` link or a view can alias anything.  A single moving
                 rewrite beside no other holder has nothing to alias with and is
                 admitted whatever its root.  A held path whose store is proven
                 apart from every mover's (R-Base's growth clause — a `for` walk's
                 hidden vector over an owned local, a `&` view of one) cannot name a
                 pushed vector either, and is kept.
                 VERSIONED: a loop whose movers grow the function's return buffer — or
                 the result local that adopts it (R-RetAdopt), the buffer under another
                 name — while it reads a PARAMETER runs a second copy under a run-time
                 test that the buffer's store is not the parameter's; inside that copy the pair is
                 apart, and so is every view rooted in the parameter (its element views
                 included), so the parameter's headers and those views' record addresses
                 (R-RecPtr) are kept.  The original loop runs when the test fails.  The
                 copy is emitted only when it gains a header no enclosing frame holds, a
                 record address the plain loop declines, or a walk's borrowed element
                 (R-TextBorrow's versioned clause); a path counts for the PARAMETER its
                 dep chain ends at — `for e in v` walks a hidden local bound to `v`.
```

**In words.** The ownership facts are the ONE spelling (`@FR-O-Proxy`, the `__vdb`
witness, `is_argument`, `is_captured`, the hidden return-buffer attribute); this rule reads
them and no rewrite re-derives them.  A rewrite that fails it declines the WHOLE loop — a
mover left to its template would move a record a kept holder still describes.  Today only a
push moves; the rule is written for the next mover too.  Sites: `hoist::owned_local`,
`hoist::retbuf_var`, `hoist::StoreFacts`, the admission block in `hoist::hoistable`.  The
versioned clause: `Output::distinct_version` and `Output::record_ptr_gains` decide the copy,
`StoreFacts::distinct` reads its assumed pairs at the roots of both sides — an adopted local
and its `__vdb` witness among them, the witness assumed but never tested (the adoption leaves
it unallocated); switch `LOFT_NO_DISTINCT_VERSION`; guards
`loft-suite/rules/rewrites/R-Alias/a-parameter-element-view-keeps-its-address-beside-a-growing-result.loft`
(graphics' `polygon_crossings`: 8.1× → 5.4× of its twin) and
`loft-suite/rules/rewrites/R-Alias/a-result-local-that-adopts-its-buffer-versions-like-the-buffer.loft`
(`mesh_to_floats`'s shape) and `loft-suite/rules/rewrites/R-Alias/a-versioned-loop-sees-its-adopted-buffer.loft`
(the caller hands the parameter's own record as the buffer: the test fails, the plain loop runs).

### A vector reached by a pure path has one header for a loop that cannot move it

```
  (R-Base)       in a loop that GROWS no store — no push and no mint, WHETHER OR NOT
                 the mint emits through a push header (one left on its templates,
                 an element that is no struct or a tier switched off, appends
                 through the runtime and grows its store all the same); in-place
                 sets, store-free ops, store-free or in-place-only callees, frees
                 and a null-discharge buffer's mint (a FRESH store, or a clear of
                 the buffer's own — neither moves an element any header names) may run — a
                 hoisted header (R-Header) is accompanied by the address of its
                 vector's element 0, derived once beside it, and every fused element
                 read and write of the path in the loop is one bounds test against
                 the header's length and one load or store through that address.
                 The base is the header's address, never a second derivation of the
                 path (R-State counts it with its header), and an inner growth-free
                 loop may derive one from a header an enclosing, growing loop holds,
                 for the inner loop's extent alone: the enclosing loop's growth
                 happens outside it.  A base is valid exactly while no store's buffer
                 is reallocated, which is what "grows no store" secures; the verify
                 form re-derives it at every use.  A callee TWIN (R-Inputs) takes,
                 beside each header input, that header's base — the caller's held
                 base where its loop holds one, else a base derived from the held
                 header at the call — and every fused read and write of the path
                 inside the twin, a view of the path (R-View) included, goes through
                 it: an admitted callee (R-Callee) is store-free or writes only in
                 place, so no store reallocates for the call's duration, which is the
                 same condition the loop's base rests on.  THE JOIN CLAUSE: a scalar
                 field of a `?`-DISCHARGED element, `v[i]?.f` with `i` a variable, is
                 served the same way.  Its getter's operand is not the element
                 address but the JOIN the `?` lowers to — the element where it is
                 present, a default record minted into a discharge buffer where it
                 is not — and where the loop holds P's header and base the field is
                 one range test and one load through the base, the join run ONLY for
                 an index that test refuses, written once, in that fallback arm, its
                 result read by the runtime's one general typed read.  The join's
                 temp is assigned in range as well — the very element address the
                 join would have given it — so the rewrite drops no effect of the
                 join.  The fallback is never a constant: a negative index addresses
                 from the end there, and an absent element answers its default
                 RECORD's field, which a declared field default makes non-zero.
                 THE BOUND CLAUSE: a range end its prelude binds ONCE from the plain
                 length of a vector path P (`for i in 0..len(P)`, `@FR-I-Range`)
                 reads, inside a loop that holds P's element base, as the held
                 header's length.  The header is the length at loop entry, and a
                 loop holding a header admits no op that could shrink P and, holding
                 the base, none that grows it — so it is the length the prelude took,
                 on every round, and the bound the element accesses are tested
                 against, which the compiler may then drop.  An end that is anything
                 but the plain length keeps its local (`LOFT_NO_RANGE_END_HEADER`).
                 THE GROWTH CLAUSE: a loop that grows a store keeps the base of every
                 held path whose store is proven APART from each store it grows — a
                 store's buffer is reallocated only by a growth of a vector living in
                 it.  A variable's store is the END of its dep chain (a view borrows
                 from its source, a local vector from its `__vdb_N` witness, a
                 parameter from nothing), and two ends are apart when they differ and
                 one is FRESH: a `__vdb_N` witness, or a user-named local record
                 owning its store — minted by this activation, shared with nothing
                 but its borrowers.  Never fresh: the witness a return-buffer adoption
                 left unallocated (the local IS the caller's buffer), a buffer
                 (R-Place) claimed in another record's store, an emitter-owned buffer
                 or witness.  Two parameters, or a parameter beside the return buffer,
                 are never proven apart — a caller can hand two fields of one record
                 — and a chain that forks or leaves the table answers nothing.
                 `LOFT_NO_DISTINCT_GROWTH` keeps every base off under any growth; the
                 verify form re-derives the base at every use as before.
                 THE RESOLVE CLAUSE: a byte, boolean or character element read of a
                 path whose header is held WITHOUT a base — a loop that grows a
                 store not proven apart — is the same
                 range test and one load, the base taken from the store AT THE READ
                 (`elem_base` of the header's record).  The header alone proves the
                 vector's record and length, and the read takes the store's buffer as
                 it is now, so a store that grew since answers its new buffer.  No
                 condition beyond the header's.  `LOFT_NO_BYTE_RESOLVE` keeps the
                 template where no base is held; the falsifier is `LOFT_POISON=1`,
                 under which a store's growth moves its bytes and poisons the block it
                 leaves, so an address held across a growth reads the poison where a
                 `realloc` left the old bytes readable and equal.

  (R-Counter)    a counted range's counters — its `#index`, the `next` counter of a
                 computed start, and the loop variable — are never the sentinel: an
                 exclusive range steps its counter to at most its end, so the step
                 cannot overflow, and an inclusive range is admitted when its end is
                 a literal below the type's maximum.  The counters are seeded into
                 the non-sentinel proof from the one parser that reads a range's
                 shape, so the step emits as the non-null checked add and every
                 index built from the counter alone loses its operand pre-tests.
                 That parser reads the loop's ITERATOR — its first statement — and
                 nothing after it, because the counters are a fact about the
                 iterator: a `for` statement, one with a filter or a `#count`
                 step, and a comprehension `[for i in a..b { e }]` all step the
                 same counters under the same test, and all are counted ranges.
                 A rewrite that also reads the BODY as one block (R-Fill)
                 asks for the plain `[iterator, body]` shape
                 itself.  The
                 INTEGER CLOSURE — the result of `+`/`-`/`*` over non-sentinel
                 operands counted non-sentinel — is deliberately NOT taken: @C85 makes
                 an overflow's sentinel propagate onward as null on both backends,
                 and a native closure would answer a number there, a divergence after
                 a reported fault.  Its price is measured (§ V-aj), and it is the
                 owner's line to move.  THE ITERATION CLAUSE: the `#index` of a
                 `for e in v` loop is a counter of the same kind — it starts at the
                 parser's literal seed, its one step is the head's `idx + 1`, and
                 the loop's own bound `if len(v) <= idx { break }` stands between
                 every two steps, so it never exceeds a vector's length (a u32)
                 plus one, whatever the body does to the vector.  It is seeded
                 when the loop's first two statements are that head and that bound
                 over ONE vector operand, nothing else in the loop assigns it,
                 every other assignment in the function is a literal, and its
                 address is never taken.  THE PROBE CLAUSE: under the release-pass
                 probe, where `+ - *` of proven operands wrap and an overflow is a
                 fault (C120), the integer locals are proven as a GREATEST
                 fixpoint — every integer local that is no parameter and does not
                 escape is assumed, and one with an assignment the proof rejects
                 under the assumption is dropped, until none drops — so a local
                 stepped by proven values (`cx += sx`, `err -= dy`, `s += step`)
                 is proven though its step names it; and a `Nullable` `+ - *`
                 whose operands are proven is the plain operator and wraps.  Under
                 the probe `(R-StickySum)` and `(R-SpecChain)` decline: the
                 operators they guard are the wrapping ones already.

  (R-LoopBuffer) a per-site vector buffer (`__vdb_N`, the store a vector local
                 declared `[]` is backed by) whose mint stands INSIDE a loop keeps
                 its store and its vector across iterations: the first pass mints,
                 every later pass resets the vector's length to 0 and keeps its
                 record and capacity, and the literal's zero of the vector field is
                 not emitted.  Observably the same vector as a fresh one — a read is
                 bounded by the length, a push writes from 0 — with the capacity
                 retained, as a Rust `Vec` cleared in a loop retains its own.  Admitted
                 only where the record is exactly one vector of elements that OWN NO
                 HEAP (a length reset releases nothing; the clear is what releases
                 what an element owns, `@FR-H-ClearRelease`), where every mention of
                 the buffer is its own init family or a free (a callee reaching the
                 buffer could keep a handle into the record the reuse keeps), and
                 where the buffer's null declaration stands outside the loop (a
                 re-declaration would orphan the kept store).  A buffer another
                 rewrite owns — an invariant literal, an element-first pair, a move
                 host, the adopted result's witness — is left to that rewrite.
                 Decided and applied in the IR, for every backend
                 (`opt::loop_buffer`): `if OpRefIsNull(vdb) { the mint; the zero }
                 else { OpClearVector(the vector) }` in place of the mint; a
                 function that yields or calls a generator is declined, as a live
                 frame may hold the store the reset would empty.

  (R-PushFill)   a counted loop (`for … in lo..hi`, `lo..=hi`) whose body pushes k
                 scalars to ONE pure path at its top level every iteration — or to
                 SEVERAL paths with distinct roots, each judged on its own with the
                 others' pushes read as plain statements, which reserves every path
                 first and re-derives every header after (no fill; a window per path
                 under THE WINDOW CLAUSE's several-paths form) — nothing
                 in the body can leave the loop early or loop again, no push to the
                 path stands under a branch, no other write reaches the path, the
                 range's end is a simple invariant — RESERVES k times its trip count
                 once before it runs, over the push header the loop holds, and
                 re-derives that header (the reserve may move the record).  Observably
                 nothing: a reservation is capacity, and the pushes write as before.
                 When the body is that one push of a SIMPLE INVARIANT onto a vector
                 VARIABLE (non-nullable) and nothing else, the loop is ONE fill of the
                 vector's tail, decided and applied in the IR (`opt::fill_loop`, both
                 backends): `if 0 < n { the push; OpAppendCopy(v, n, tp) } else { the
                 loop }`, `n` the trip count read at entry — so an empty, negative or
                 null-ended range runs the loop as written.  THE SEVERAL CLAUSE: a body
                 that is ONE push of a simple invariant onto each of two or more vector
                 variables (with each push's own reservation) and nothing else is one
                 fill per vector — every push once, then each `OpAppendCopy` — where
                 the vectors are distinct plain locals none of which is a view of
                 another and no pushed value reads one; a byte push's encoded element
                 is what `OpAppendCopy` copies.  A `lit ?? d` over a literal that is not
                 the sentinel is the simple invariant `lit`.  The trip count is the range's
                 end less its start — the `next` counter's current value or `#index +
                 1` — plus one for an inclusive range, taken at loop entry.  The loop
                 is read in EITHER spelling — the statement `for i in a..b { v += [e] }`
                 and the comprehension `[for i in a..b { e }]` build one vector — and
                 the reservation is emitted IN FRONT of every guarded copy of the loop
                 (R-GuardedChain): each emits a whole copy ahead of its
                 `else`, so a reservation written after the guard stands in the arm
                 that does not run.  THE WINDOW CLAUSE: once the trip count is
                 reserved nothing in the loop can grow that vector, so where NOTHING
                 BUT THESE PUSHES REACHES IT the pushes go through a WINDOW — the
                 address of element 0, the length reached and the capacity in
                 elements, three scalars whose address never reaches a call — and a
                 push that fits is one comparison, one store through the held address
                 and a bump of the window's length.  The record's own length is
                 written when the window CLOSES, after every copy of the loop, and
                 before the runtime's append on the growth arm, which answers a fresh
                 window; between those the push header is frozen and still describes
                 the record exactly.  (R-Refresh) asks that a push's refresh reach the
                 RECORD so that a runtime reader inside the loop sees every push; the
                 window is admitted exactly where there is no such reader: the pushed
                 root is exclusive (R-Alias), the body never names it outside a counted
                 push's own vector operand, every other variable the body names cannot
                 name its store either by the ownership test (R-Alias) keeps a read
                 candidate under — a scalar or a text, a local that owns its own
                 store, a parameter while the root is no return buffer, a view of a
                 plain NO-HEAP record (it reads fields and never a length, and the
                 window's slots lie past every element it can name), a `File` named
                 only as the file of a scalar read (R-InPlace) beside roots that are
                 vectors of scalars; a vector view
                 taken before the loop fails it — and every other statement, and
                 every pushed value, GROWS no store (the header hoist's own
                 allowances: an in-place scalar set, a discharge buffer's mint and
                 defaults, a record free), so no buffer is reallocated under the
                 held address.  The single exit is the counted loop's own
                 (no `break`, `return`, `continue` or inner loop), so the close runs
                 on every path out.  A body that fails any of these keeps the header
                 push, which costs the window and never a value.  SEVERAL PATHS: a
                 loop pushing to several paths with distinct roots opens a window on
                 each when the loop holds every path's header (so every path was
                 reserved before any header was re-derived) and the conditions above
                 hold for the paths TOGETHER — every root exclusive, and the body
                 outside the pushes of ANY path names no root and no variable that
                 may view a root's store.  Two windows may address ONE store: every
                 push is counted and unconditional and every path is reserved for its
                 own count, so no push outgrows its window and no store reallocates
                 while they are open.  DEEP: a loop whose fused pushes reach ONE
                 path at ANY depth — under `if` arms, in loops nested inside — opens a
                 window on the push header it holds with NO reservation; a push that
                 does not fit takes the window's growth arm, the header push's own
                 growth step, which answers a fresh window, so what else the loop holds
                 is judged as it is for the header push.  The body outside those pushes
                 meets the window's naming and no-write conditions, with a variable the
                 store facts (R-Base's growth clause, a versioned copy's runtime test)
                 prove apart from the root admitted; no `return` or `yield` stands in
                 it and no `break` or `continue` leaves a loop enclosing it, so the
                 close after the loop runs on every way out.  ONE path only: an
                 unreserved growth moves every address into its store, a second
                 window's too.  A loop nested in a windowed one pushes through the
                 window — its own reservation or fill would move the record or write
                 its length under it, and steps aside.  THE RECORD CLAUSE:
                 the pushed values may be RECORD MINT GROUPS — the parser's
                 reservation, mint, field sets on the fresh element and finish —
                 standing at the body's top level or under `if` arms, each over ONE
                 plain vector whose element qualifies for the record push
                 (R-PushRec); the arms of a branch are exclusive, so the most groups
                 any one pass runs, times the trip count, bounds the appends and the
                 reservation holds.  The window's admission is the scalar clause's,
                 read over the groups' operands: a field set whose root is the fresh
                 element is a write through the window's slot (it can name no other
                 element), so is a whole-record copy INTO the fresh element (a
                 builder's tuple delivered), the finish's element operand is that
                 slot too, and any other mention of the vector — a read, a view of it or of an element
                 named in the body, a second pushed path, a group whose element's
                 own heap the literal fills (a claim in the store whose base the
                 window holds) — keeps the header mints.  A windowed mint takes its
                 slot from the window (`base + len·size`, zeroed through the held
                 address, the record's length untouched), the group's field sets and
                 the address (R-RecPtr)'s mint clause holds are that pointer, its
                 finish is the window's length bump, and the close writes the
                 record's length once after every copy of the loop.  THE RUN
                 CLAUSE: a STRAIGHT-LINE run of k >= 2 byte appends to one vector
                 path, `v += [a]; v += [b]; …` with only line markers between them,
                 is ONE append of the k bytes, built in a stack array — the vector's
                 header resolved once, not once per pre-allocation, reservation,
                 header and close.  No pushed value
                 may read v's root or any non-scalar local (a view could reach v's
                 store and read the length the window has not written back), nor
                 call anything but an operator; a path a loop already holds a push
                 header or window for keeps its pushes, and a vector with no record,
                 a reference at position 0 or a locked store (the append does not ask
                 the lock, @FR-H-WriteLocked) runs the appends as they stand.
                 THE TEXT CLAUSE (C): a loop that names a text local or `&text`
                 parameter only as the destination of CHARACTER pushes
                 (`t += "{c}"`, `OpAppendCharacter`) whose characters do not read it,
                 and that leaves only by its own end, holds the text's bytes, length
                 and room in a window for the loop: a push that fits is one store and
                 a bump, the length is written back around each growth and at the
                 loop's end.  A text an enclosing loop holds a window for keeps it.

  (R-Invariant)  an integer chain — `+`, `-`, `*`, negation, `&`, `|`, `^` (their
                 `Nullable` twins included) over literals and variables — that a loop
                 neither REBINDS (a `Set` or `TuplePut` anywhere in the loop, its own
                 counters included) nor lets ESCAPE (a bare or `OpCreateStack`-spelled
                 argument to a by-reference parameter or a fn-ref call, a tuple
                 destination, an iterator variable) holds one value for the loop's whole
                 extent, so it is evaluated at its FIRST use and answered from a memo
                 after.  The first-use evaluation is exactly the per-use one: the same
                 value on every path, the overflow note fired at the point the first
                 evaluation stands (once, where the per-use form notes once per use; a
                 zero-trip loop notes nothing).  The memo is declared at the INNERMOST
                 loop that spells the chain, so its flag is clear on every entry and the
                 test peels out of the loop.  A shift, a division and a remainder are
                 not chain ops (their templates raise through `stores`); a chain of
                 literals alone is the constant folder's; a field read is not a leaf (a
                 callee could write the record — R-Scalar answers that question); a body
                 that yields or runs arms in parallel memoises nothing.  Switch
                 `LOFT_NO_INVARIANT_HOIST`; falsifier `LOFT_HOIST_VERIFY=1` (every use
                 re-evaluates the chain and compares).  Sites: `hoist::invariant_chains`,
                 `hoist::arith_chain`, `non_sentinel::collect_escapes` (the one home for
                 the escape question, the proof's and this rule's), the emitter's
                 `begin_vector_hoist` and `emit_invariant_use`.

  (R-NonSentinelParam) a scalar PARAMETER (integer or float) of a loft function
                 holds a non-sentinel value on entry when the function is never a
                 function VALUE (an `FnRef`, or its number handed to a function-typed
                 parameter), has at least one direct call, never rebinds or lends the
                 parameter, and EVERY direct call in the program passes an argument
                 the non-sentinel proof accepts.  The fact is a greatest fixpoint over
                 the whole program: every candidate is assumed, each round re-reads
                 every call site under the assumption and drops a parameter one site
                 does not prove, until nothing drops; at the fixpoint each remaining
                 parameter is handed a proven value by every call, each proof resting
                 only on parameters that are themselves proven, so by induction on the
                 call depth it holds one on entry.  It seeds the proof for the body
                 (`non_sentinel_vars`), so `v % 32` on such a parameter ranges and is
                 the plain operator.  Under the release-pass probe the proof also
                 closes over the integer `+ - *` of proven operands: they WRAP, so the
                 result is the sentinel only after an overflow, which is a fault, and
                 the probe's contract already lets the values after a fault differ
                 (C120); the checked build does not close (`1246-…` pins that an
                 overflow reads as null there).  A miss costs the plain operator,
                 never a value.  The program-wide fact is the C backend's
                 (`non_sentinel::begin_c_generation`): the Rust generator's
                 ranged-call clause (`R-RangedCall`) weighs a twin's gain against the
                 unseeded proof, and a seeded proof made those twins look gainless —
                 measured on `game_protocol` and `assets`, where native lost its
                 ranged copies.  The C's twin clause: a call site whose arguments
                 prove more parameters than the program-wide fact calls a `__nn`
                 twin that seeds them, where the callee (or a function it calls
                 directly) divides or takes a remainder by a literal.  Switches
                 `LOFT_NO_NN_PARAMS=1`, `LOFT_NO_NN_TWINS=1`; `LOFT_TRACE_NN_PARAMS=1`
                 names the call site that drops a parameter; sites
                 `non_sentinel::proven_params`, `FnWriter::nn_twin_bits`.  Guard
                 `a-parameter-is-trusted-only-where-every-call-proves-it.loft` (three
                 of four cells fail when every argument is trusted, or when the
                 fixpoint never drops a parameter).
  (R-Header)     in a loop body that writes no store, a vector reached by a PURE
                 PATH P — a variable (a `&` parameter included: the link moves
                 neither the record nor the length), or const-offset fields over
                 one — has one
                 header (store, record, length) for the whole loop: the emitter
                 derives it once before the loop, and every element read, element
                 write and len(P) in the body uses it (R-State).  THE ROOM (@C178): a
                 vector's length always lies inside its record — the runtime writes it so,
                 and every loader walks an image before anything reads it (S-Sound) — so
                 an element access through the header is held to the LENGTH alone and the
                 header carries no room.  The safety of this rests on (S-Sound)'s every-load
                 walk; its RISK is stated there.
                 A rebind of P's root
                 inside the body removes P; a nested loop's prelude skips a path an
                 outer one already holds.
                 THE HASH CLAUSE: a counted loop inserting records into one hash
                 LOCAL reserves its table for len(h) + inserts × trip count before
                 it runs (the most inserts a pass can run: an `if` takes its larger
                 arm).  A reservation is capacity only, so no value changes; a pass
                 whose key is present leaves room unused, bounded by the trip count.
                 `size(h)` reports the representation, so it answers the reserved
                 table (@C150).
                 THE TEXT CLAUSE: a loop the gate declines only for its TEXT SETS —
                 a text field or element assigned (`OpSetText`, `OpSetTextReplace`,
                 `OpSetTextAppend`),
                 its target and value still judged as any operand — holds its
                 headers all the same: a text set claims the new text's record and
                 frees the old one, which changes no vector's record or length.  It
                 may grow the store it writes, so the loop is not growth-free: a
                 vector keeps its BASE only when its store is proven apart from the
                 ROOT of every text set's target (`@FR-R-Base`'s growth clause), and
                 none when a target's root is unnamed.  A loop that also pushes,
                 mints or reserves declines as before, and the clause is the loop
                 verdict's alone — a record view's address and a push header, which
                 hold the store's memory, keep declining a text set.  No scalar
                 hoists in such a loop (the write set does not type a text set).
                 HOIST CLAUSE (C): where the C's checked operators report nothing on an
                 overflow, a memoised chain is evaluated where its flag is reset — the
                 loop's prelude, where every variable it reads already holds the value the
                 loop sees — and its uses read the memo with no first-use test; the same
                 value, and nothing observable moves even where the loop runs no trip
                 (`LOFT_NO_MEMO_HOIST=1`).  stage `render_stage` 3.73× → 2.50×, `blur_region`
                 4.99× → 3.20× Rust.
                 FIELD CLAUSE (@PLN219): the window's root may also be a vector FIELD of an
                 owned local — set once in the function as `OpGetField(holder, …)`, `holder`
                 owning its store — where the push loop names `holder` nowhere: the inner row
                 of `[for y { [for x { … }] }]`, built in the element the outer comprehension
                 just carved.  Nothing in the loop can reach the record to read its lagging
                 length, and the window's own conditions keep every other store unwritten.
                 14_stdlib_vector `grid` 4.00× → 0.86× Rust (C); guard
                 `loft-suite/rules/rewrites/R-PushFill/a-nested-comprehension-pushes-each-row-through-a-window.loft`.
```

```
  (R-Header), the apart clause: where the gate declines a loop — a call that may
                 write a store this analysis cannot type, a `CallRef`, a mover whose
                 root is not provably its own — a vector reached by a BARE variable
                 still holds its header and its element base for that loop when (a)
                 the end of its dep chain OWNS its store alone: a store this
                 activation minted (R-Alias's exclusive root, its `__vdb` witness)
                 or a work buffer the caller lends (R-WorkBuffer); (b) no variable
                 that may name that store — every one whose dep chain reaches the
                 owner, each branch followed — is captured by a closure or is a `&`
                 link; and (c) every mention of such a variable in the loop body is
                 a READ in place: the vector as the first operand of a length, a
                 null test or an element address; an element address as the first
                 operand of a scalar or text getter or of a null test, or bound to
                 a local that borrows from the same store; a text value read out
                 of it anywhere.  The owner set in the body, a mention this does
                 not name, a `yield` or a `par` in the body: no header for that
                 store.  Nothing else of the loop is hoisted — no push header, no
                 scalar, no callee input: those rest on the gate's verdict about
                 the whole body.
  (R-Header), the apart clause's PARAMETER half: the same holds for a vector
                 a by-value PARAMETER reaches — bare, or a field path over it
                 (`d.pieces`) — where, beside (b) and (c), every variable the body
                 names outside a read is proven apart from the parameter's store:
                 its dep chain ends at a store this activation minted that is no
                 argument (a hidden vector buffer is an argument), or at a local
                 every binding of which is a null or a mint, or the pair is one
                 R-Alias's versioned copy tested at run time.  A field projection
                 read in place is a read of its base, and an argument handed to a
                 loft callee that writes no store and answers no reference is a
                 read.  Two arguments are never proven apart.  A SCALAR variable —
                 a number, a boolean, a character, a plain enum's byte — names no
                 store, whatever its type's deps record about where it was read
                 from (`match op.code` reads a byte out of the vector), so its
                 mentions are never judged.  A dep chain that forks ends where
                 every branch ends, when they all end at one variable (`ops` bound
                 to `first.ops` and to `callee.ops`, both views of `progs`).
  (R-Header), the apart clause's REBIND half (C): a BARE vector variable the
                 loop REBINDS still holds its header under the apart clause when
                 every rebind NAVIGATES (`v = x.f`, `v = w[i].f`: no mint, no call
                 and no block in the bound value) and the loop only reads it; the
                 store reasoning above already covers every bind, because the owner
                 is read off the variable's deps, which name what any of its binds
                 may view.  The header — record, length, element base — is derived
                 again right after each rebind (`FnWriter::refresh_rebound_header`),
                 so it always describes the vector the variable names now; a verify
                 build checks it against a fresh one at every use (`LOFT_PROVED`).
                 An interpreter switching between functions' code is the shape
                 (bench 20: -17 % cycles under Clang).  Switch
                 `LOFT_NO_REBOUND_HEADER=1`; guard
                 `a-vector-the-loop-rebinds-is-read-through-the-header-of-what-it-names-now.loft`
                 (fails all three cells with the re-derivation left out).
  (R-Header), the apart clause's GROWTH half (C): a BARE vector variable whose
                 store this activation owns alone (or a caller lends as a work
                 buffer) still holds its header — record, length, element base —
                 where the loop GROWS it, when every growth is a STATEMENT the one
                 predicate `apart::growth_args` recognises: a vector-growing op
                 (`OpPreAllocVector`, `OpPush*`, `OpAppendVector`) or a call to a
                 loft function, with the vector itself as a direct argument; inside
                 a nested loop only the call (that loop's own push window takes over
                 an op).  Beside the reads the apart clause admits, an in-place
                 SCALAR element write is admitted (no claim, no move, no length
                 change), and so is a release in a block that ends in `return` (the
                 activation's exit).  The store must be named in the loop by ONE
                 variable, because the refresh follows the variable a growth
                 statement names.  The emitter derives the header again right after
                 every statement the predicate recognises
                 (`FnWriter::refresh_grown_header`, also after a run a rewrite emits
                 whole), so a read always sees the vector's record, length and memory
                 as they are now; a verify build checks the header at every use
                 (`LOFT_PROVED`).  Asked only where the loop's verdict holds nothing
                 but apart headers.  An interpreter's value stack and frame vectors,
                 pushed through a helper and read every op, are the shape (bench 20).
                 Switch `LOFT_NO_GROWN_HEADER=1`; `LOFT_TRACE_GROWN=1` names the
                 mention that declines a store; guard
                 `a-vector-the-loop-grows-is-read-through-the-header-derived-after-each-growth.loft`
                 (four of its six cells fail with the refresh left out; the other two
                 are loops earlier clauses already hold).
                 THE KEPT-TWIN CLAUSE: a call that hands such a vector to a loft
                 function whose one vector parameter the growth walk admits over the
                 function's WHOLE body — every other parameter a scalar or a text, no
                 reference answered, no `yield`, `par`, `CallRef` or function value
                 (`apart::kept_growth_param`) — calls its `__kh` twin with the header
                 by POINTER (`loft_vh *khp`).  The twin reads and writes through
                 `(*khp)` and derives it again after each of its own growth
                 statements, so the caller's header is current when the call returns
                 and no refresh follows the call.  A callee that only reads keeps the
                 read-only `__inv` twin.  Bench 20 (`put` on the interpreter's value
                 stack): −27.5 % instructions under gcc, −17.6 % under clang.  Switch
                 `LOFT_NO_KEPT_GROWTH=1`; the same guard fails its four cells with only
                 the twin's refresh left out.
```

**The apart clause, in words.**  The gate answers for a loop, and one statement it cannot
type costs every vector of the loop its header.  That is right for a vector the statement
can reach and a cost for one it cannot: a store named by nothing but this frame's own
variables cannot be moved or grown by a statement that mentions none of them, whatever that
statement is — a callee that grows the buffer it is handed, a recursion, a call through a
function value.  So the clause asks nothing of the callee; the mention test IS the proof, as
it is for a work buffer.  A header's record and length are the vector's own, and a base is
the store's memory, which only a growth of THAT store reallocates (the table of stores may
grow under it: a store's buffer is its own allocation).  Switch `LOFT_NO_APART_HEADERS=1`;
`LOFT_TRACE_HOIST_DECLINE=1` names each loop's kept vectors beside what declined it;
falsifier `LOFT_HOIST_VERIFY=1`.  Sites: `generation::apart` (`apart_headers`, `ApartWalk`),
`hoist::apart_hoist` (the three whole-loop declines of `hoist::hoistable`).  Guard
`tests/scripts/a-vector-only-read-keeps-its-header-beside-a-writer.loft`; pin
`tests/apart_headers.rs`.  cbor `encode` (x86-64): 10.52 → 8.42 ms, hash unchanged — its
emit loop reads `ranks`, `koff`, `klen` and `keybuf` and calls the recursive `encode`.

**The parameter half, in words.**  A parameter's store is named by the caller too, so the
mention test alone proves nothing about it: another argument, or the return buffer, may be a
field of the same record.  What a loop can write or grow it names (a push's target, a
setter's, a mint's store, an argument handed to a writer), so the half asks that every such
variable be one the parameter cannot share a store with.  The return buffer is an argument a
caller may claim in the parameter's own store (`(R-Place)`), so a loop that grows it gains
the header only in R-Alias's versioned copy, which `distinct_version` now also opens for a
loop the gate declined whose movers end at the buffer.  zttext `slice_runs` (inside
`invert`): 4.51 → 3.75 ms per `invert` (−17 %, the hand price −16 %), hash unchanged; the
census counts it in twelve programs.  Switch `LOFT_NO_APART_PARAM=1`; falsifier
`LOFT_HOIST_VERIFY=1`.  Sites: `apart::apart_headers` (the `param` owners, `minted_here`,
`ApartWalk::store_free_call`), `StoreFacts::apart_from_argument`, `Output::grows_buffer`.
Guard `tests/scripts/a-parameters-vector-holds-its-header-where-the-buffer-is-apart.loft`
(h1–h7; h7 is the same record passed as both parameters and emptied through one, falsified
by a plant that takes every writer as apart: `h7 179400` where the file says 220); pin
`tests/apart_param.rs`.

**The several clause, in words.**  hex_field's `edgeset_new` zeroes two parallel vectors —
`m += [(0 as u8?) ?? 0]; sf += [(0 as i32?) ?? 0]` per slot — and the one-push fill could
not take it: two paths, and a `??` value.  Each vector ends as one fill would leave it.
`doc_read` on the ship lane: gcc-16 2.79× → 2.22×, clang 3.12× → 2.27×.  Census
`R-PushFill/several`; switch `LOFT_NO_FILL_LOOP` (with the one-push form); site
`fill_loop::several_fill`; guard
`loft-suite/rules/rewrites/R-PushFill/a-loop-pushing-to-several-vectors-fills-each-on-its-own.loft`.

**The text clause, in words.**  `parse`'s reset loop of `arguments` (`while ri <
self.results.len() { self.results[ri] = null; ri += 1 }`) read its length and resolved its
element per pass because a text write declined the gate, which is the right answer for an
address and the wrong one for a header.  arguments/parse 14.70 → 13.72 ms (−6.7 %, of a
−9.1 % hand price), hash unchanged, together with the null text written as its static bytes
rather than a `String` copy (`Output::text_value_unborrowed`).  Switch
`LOFT_NO_TEXT_SET_HEADER=1`; `LOFT_TRACE_HOIST_DECLINE=1` names a loop that writes a text and
also grows; falsifiers `LOFT_HOIST_VERIFY=1` and `LOFT_POISON=1`.  Sites: `hoist::hoistable`
(the second verdict, under `HoistTiers::text_set`), `hoist::text_set_roots`.  Guard
`tests/scripts/a-loop-holds-its-header-across-a-text-write.loft` (falsified under
`LOFT_POISON=1` by a plant that keeps the base: t2 reads `null`); pin
`tests/text_set_header.rs`.

**The text clause, in words.**  A `char` store may alias the text's own header, so a push
through the text reloaded its length and its bytes at every character — gcc and clang alike.
With the window they stay in registers; the length is unread between the pushes because the
loop names the text nowhere else.  zttext on the ship lane (clang): `materialise` 2.84× →
2.60×, `patch` 1.64× → 1.27× (gcc unchanged within the noise).  Switch `LOFT_NO_TEXT_WINDOW`;
census `R-PushFill/text`; site `FnWriter::open_text_windows`, runtime `loft_tw_*`; guard
`loft-suite/rules/rewrites/R-PushFill/a-loop-pushing-characters-holds-its-text-in-a-window.loft`.

**The probe clause, in words.**  By induction over the order the assignments run in, a local
whose every assignment is a literal, a proven read or a closed operator over such values holds
the sentinel only after an overflow — which the probe's contract already lets answer
differently.  The least fixpoint cannot see it, because the step names the local; the checked
build keeps the least one, where an overflow is an observable null.  Before it, the ship lane
was MORE checked than its straight-line code: a sum stepped in a loop kept `(R-StickySum)`'s
flag and a staged chain `(R-SpecChain)`'s checked fallback, both answering null for an overflow
the probe wraps everywhere else.  Measured on graphics (ship ÷ Rust): `draw_line` 1.76× →
1.32× (gcc-16), 2.23× → 1.42× (clang); `draw_bezier` 2.34× → 1.80×, 2.97× → 2.09×.  Switch
`LOFT_NO_PROBE_FIXPOINT`; census `R-Counter/probe`; guard `tests/c_emit.rs`
`under_the_probe_a_locally_stepped_accumulator_wraps_and_the_checked_c_keeps_its_flag`.

**In words.** loft#885 stage 1 (the header) and stage 2 (the element read fused onto
it), with @PLN157 P4d's path key (`lay.px` is `(lay, [32])`) and the hoisted loop
bound (`len(P)` served by the header, queue item 1).  The path is pure, so evaluating
it once in the prelude is exactly the evaluation the body repeats.  Switches
`LOFT_NO_VECTOR_HOIST` (no header at all) and `LOFT_NO_ELEM_FUSE` (the header, but
the element read unfused); falsifier `LOFT_HOIST_VERIFY=1`, whose checking form
re-derives the header at every access.  Sites: `hoist::vector_path`,
`hoist::vector_candidates`, `Output::begin_vector_hoist`, the registry's
`FusedElementReadEmitter`, `FusedElementWriteEmitter` and `HoistedLengthEmitter`.

**(R-PushFill)'s window clause, in words.**
(`bench/portal/analysis/vector-build.md`).  A push through the header cost a capacity test in
bytes, a store resolved through `allocations[store_nr]`, the element, the length bumped in
the header AND written back to the record — 2.3–3.1 ns an element against a Rust `Vec`'s
0.3–0.75 — in a loop that, once reserved, cannot grow.  Three things were true and unused:
the comprehension was no counted range to any rewrite (its loop has three statements and the
range parser asked for two, so its step stayed the null-aware add, its arithmetic fully
checked, and it reserved nothing); the reservation stood in the guard's `else` arm; and the
push resolved a store it could have held.
THE FORM IS LOAD-BEARING: the header's own `len` is not the counter and the header is not handed to the growth arm by reference — its address would escape, LLVM would keep it on the stack, and every push would load and store the length through memory.  The window is three scalars, the growth arm takes the length BY VALUE and answers a fresh window by value.  Switch `LOFT_NO_PUSH_WINDOW` (and `LOFT_NO_PUSH_FILL`, one rule); trace
`LOFT_TRACE_PUSH_FILL=1` names the clause that declined a window; falsifiers
`LOFT_HOIST_VERIFY=1` (every windowed push checks the frozen header against a fresh
derivation and the window's base and capacity against that header, and the close checks the
header it leaves) and `LOFT_STRICT_STORES` / `LOFT_POISON` / `LOFT_POISON_CLAIM` /
`LOFT_NATIVE_LEAK_CHECK`.  ⚠ `LOFT_HOIST_VERIFY` CANNOT see the defect this clause exists to
prevent: a runtime READER meeting the lagging length changes nothing, so there is no stale
fact to compare — the interpreter is the falsifier, through the cells.  The looser
reading of `owned_local` is (R-Alias)'s own and is recorded here, not narrowed on suspicion.
A parameter can name the return buffer the caller offered, so beside a pushed return buffer a
parameter read declines — except a vector of plain scalars whose element storage differs from
the pushed vector's (`Type::same_element_storage`, `hoist::scalar_vector_apart`): `(C-Refl)`
decides on storage, so the two are never one vector, and neither names a store through its
elements (cells s1–s4).  So does a `File` parameter the body names only as the file of a
scalar read (`(R-InPlace)`'s read clause, `hoist::names_beside_file_reads`), while every root
is a vector of scalars: the read writes the File record's own cursor fields in place, never a
vector's length, and claims nothing, and a record is never an element of such a vector.  Any
other mention — `bf#after`, `bf` handed to a call — keeps the header (cells f1–f4; the
crawler's `binary_read` −29.4 %).
Sites: `hoist::range_counters`, `hoist::plain_for_body`, `hoist::push_loop`,
`hoist::push_window_ok`, `Output::push_reserve` / `push_window_close` /
`active_push_window`, the `Value::Loop` emission in `emit.rs` (the order), the registry's
`HoistedPushEmitter`, `vector::PushWindow` / `push_window`, `Stores::push_windowed` /
`push_window_grow` / `push_window_close`.  Cells `tests/scripts/158-push-window.loft`
(w1–w12 a window; d1–d8 the declines; a1–b1 the aliasing cases; r1 the growth condition),
pins `tests/push_window.rs`.

**(R-PushFill)'s straight-line run clause (the C), in words.**  A RUN of two or more scalar
pushes of one element size onto one path P — consecutive statements, only line markers
between, each a bare push or the `OpPreAllocVector(P, 1, w)` a push onto a local is lowered
with — RESERVES room for the run's count before its first push, so P grows once instead of at
each step — where P is KNOWN EMPTY at the run: its slot was zeroed earlier in the same block
(`OpSetInt4(r, off, 0)` for the field, or for the wrapper field a local is bound to) and nothing
after that names P's root except to reach another field.  A run onto a vector that may already
hold elements usually has the room, and a reservation there is a call for nothing: cbor's
`head`, run as an append twin onto the caller's buffer, measured `encode_bytes` +7.4 % before
this condition.  Observably nothing, as the loop's reservation: the elements, the length and every
value read between the pushes are the pushes' own.  The runtime's `loft_vec_reserve_run` leaves
a null reference and a locked store alone, so a push refused there is refused where it was and
no extra refusal is raised; an empty vector is claimed at the reservation as its first push
would claim it.  A path a window, a push header, a value held apart (`(R-Apart)`) or a
deferred copy serves is left to it.  It reaches a constructor inlined into its record literal
— `Form { lens: [la, lb, lc], turns: [ea, eb, ec] }` is six pushes onto two empty fields —
which hex_recover's `forms_upto` builds per candidate: −7.3 % (gcc ship).  Switch
`LOFT_NO_PUSH_RUN_RESERVE=1`.  Cells `tests/scripts/a-run-of-pushes-reserves-its-room-once.loft`
(r1, r2, r4, r5 reach it; falsified by a reservation that also sets the length).  Sites:
`FnWriter::reserve_push_run` / `push_at` (`src/c/body.rs`, in both statement loops: `stmts_in`
and a value block's `assign_seq`), `loft_vec_reserve_run` (`src/c/loft_rt.h`).  Native's run
clause is the byte form above, which opens a window for the run.

**The run's header clause (the C).**  After the reservation, a
run whose every pushed value meets native's run conditions — it reads neither P's root nor any
non-scalar local, and calls nothing but an operator — writes its k elements through ONE push
header (`loft_ph_of` once, `loft_ph_putb<w>` per element: a bounds test against the held
capacity, the element and the length stored at the held record address), where the plain run
called `loft_vec_push_<w>` k times, each re-resolving the store, the vector's record, its length
and its claim and testing the lock.  Nothing between the header's derivation and the run's last
write can move the store's memory: the values are computed from scalars and operators, and the
run's own growth is the reservation before it.  A push the header has no room for takes the
header's growth step, which is the runtime's own append — so a vector the reservation could not
grow (absent, locked) refuses exactly where the plain push refused.  Priced in hex_recover's
`forms_upto` (gcc, a driver running only that routine): 0.30 s → 0.17 s, **−43 %**, the answer
unchanged — the six pushes of `Form { fm_len: [la, lb, lc], fm_turn: [ea, eb, ec] }` were
out-of-line calls around which gcc spilled the six loop counters of the enumeration.  Built
to the hand form (the same 0.17 s): `reserve_push_run` opens a one-path frame in `push_heads`
after the reservation, both statement loops close it at the run's end, and the pushes take the
header path they take in a loop.  The value test is native's, lifted to
`opt::hoist::run_value_plain` so both backends read one predicate.  Switch
`LOFT_NO_PUSH_RUN_HEADER=1`; census `R-PushFill/run-header`.  Guard: the run cells
(`a-run-of-pushes-reserves-its-room-once.loft`) — a header put that never bumps the length
fails r1 with lengths 0 for 3.  With a header the run derives it FIRST and reserves only when
it has no room for the run (`len + k > cap`), deriving it again after: a vector refilled with
its room kept — cleared, or a reused record buffer's field — takes no reservation call.
hex_recover `forms_upto` (two 3-element runs per candidate): gcc −16 %, clang −6 %.  The
reservation is capacity: no defect in it changes a value (a header left stale after it has too
little room, so every push takes the put's own growth step), so the run cells guard values.

**The run's held-header clause (the C).**  A run whose vector already has a push header
held by an enclosing loop is not reserved; the run clause above declines it.  With every
value plain (the same `run_value_plain`) it is written as ONE call, `loft_ph_put<w>_run(&h,
k, values)`: a single room test for all k elements, the elements stored past the length at
one record address, and one length bump in the header and the record.  Pushed one by one,
each element tested the room, resolved the store twice and wrote the length back.  The
values are computed into temporaries first, in the run's order (an array initialiser's
elements are unsequenced, and a checked operator's fault must keep its place), so reading them
before the first store changes nothing: a plain value reaches neither the vector nor its
store.  A run that does not fit pushes one element at a time, each through the header's own
growth step, so an absent vector or a locked store refuses where it did.  A line marker
ends the run.  Priced in the graphics library's `draw_bezier`, whose subdivision stack
refills two vectors with `v += [a, b, c, d]` per split (C ship lane, one core): gcc 3.33 →
2.95 ms (−11 %), clang 3.01 → 2.62 ms (−13 %), with the hash unchanged.  The three
spellings tried ran within 2 % of each other's instruction count (callgrind) but up to 9 %
apart on gcc — layout — and this one is the simplest and the fastest on clang.  Sites:
`FnWriter::held_push_run` and `push_bits` (`src/c/body.rs`, in `stmts_in` before the
reservation), `LOFT_PH_RUN` (`src/c/loft_rt.h`).  Switch `LOFT_NO_HELD_PUSH_RUN=1`; census
`R-PushFill/held-run`.  Guard: `tests/scripts/a-run-of-pushes-through-a-loops-header-tests-its-room-once.loft`
— a run that bumps the length by one less than it stored fails h1, h3 and h4.

**An operand's temporary, per variable (the C).**  `(E-Left)` (`operational.md`) reduces each
operand before the next, and the C keeps that order by holding an operand in a temporary when a
later operand may change it.  For a variable operand the question is whether a later operand may
write THAT variable (`FnWriter::may_write_var`): one that names it, assigns it, or calls through a
function value.  A later operand that never names it — a `??` block binding its own temporaries,
a call it is not handed to — leaves it read in place.  A parameter, which may share what it names
with another reference, and a borrowed text other than a view of a literal keep the temporary.
For a text the temporary is a copy of the whole text: `out += chars[(v / 64 ?? 0) % 64 ?? 0]` in a
base64 encoder copied its 64-byte alphabet once per output character.  That encoder, 4 KiB, one
core: gcc 44 → 6 µs, clang 9 → 3 µs — the index spelling now as fast as the slice
`chars[c..c + 1]` (6 / 4 µs).  The character read itself is inline for an ASCII byte
(`loft_text_char`, the decode of a wider character out of line in `loft_text_char_wide`): gcc
kept the whole decode a call per character — the index spelling 6.08 → 4.92 µs on gcc, clang
unchanged (guard `a-text-index-reads-the-character-holding-the-byte.loft`).  A text push window
on the same loop was priced and not built: clang −20 %, gcc +23 %.  Switch
`LOFT_NO_OPERAND_VAR_WRITE=1`.  Guard:
`tests/scripts/an-operand-is-copied-only-when-a-later-operand-can-write-it.loft` — the rule
answering "no" for every variable fails e2.

**Reads and cuts through a loop's push header (the C).**  A loop that holds a push header for
a path keeps the path's record and length current in it — every growth goes through it, and so
does every cut (below).  So an element READ of the path in the loop goes through the header:
`FnWriter::read_header` sees it as a held vector header (`loft_ph_vh`: the record and length,
the base derived from the record) for every read form, and the plain read (`v[i] ?? d`, no
report, no proven bound) calls `loft_ph_get_int` / `loft_ph_get_float` on the header itself,
without building the view.  Each keeps the read's meaning: a negative index from the end, null
outside.  Writes, lengths and the clauses that ask whether a path is held keep `held_vector`.
A CUT `v = v[lo..hi]` of the path takes the header too (`loft_ph_keep`): from 0 — the truncate —
it is the length set at the header and the record, clamped as `loft_vec_keep_range` clamps it;
any other range moves its span there and derives the header again.  graphics `draw_bezier`
(eight pops and two cuts per split of its stack), ship lane: gcc 2.94 → 2.43 ms (−17 %), clang
2.60 → 2.38 ms (−9 %), the hash unchanged; the view alone left clang at −4 %.  Switches
`LOFT_NO_PUSH_HEADER_READ=1`, `LOFT_NO_PUSH_HEADER_KEEP=1`; census `R-Push/read`,
`R-Refresh/keep-header`.  Guard:
`tests/scripts/a-loop-reads-and-cuts-its-pushed-vector-through-the-header.loft` — a header read
without the from-end wrap fails p2, a cut one short fails p1 and p6.

**(R-PushFill)'s record clause, in words.**
(`bench/portal/analysis/round-3.md` § Built).  The consumer bench's `enum_match` builds
its edits as `for i in 0..3000 { if i % 3 == 0 { edits += [SetHeight { … }] } else if … {
edits += [Paint { … }] } else { edits += [Wall { … }] } }`, and every record went through
the header push: a capacity test in bytes, a store resolved through
`allocations[store_nr]`, the slot zeroed, the length bumped in the header AND written back
to the record.  The window clause did not reach it for two reasons that are one — a mint
group is four statements the scalar push's recogniser does not read, and it stands under
an `if` arm, which the scalar clause declines — and neither matters to the window: the
arms are exclusive, so at most one group runs a pass, the trip count times that bounds the
appends, and the window never grows inside the loop.  The first
hand placement closed only the CHECKED copy of the loop and read hash `0`: a window whose
close does not run leaves the record's length at 0, and the consuming loop reads an empty
vector — which is why the close stands after every guarded copy, and why the VALUE channel
is the falsifier here (`LOFT_HOIST_VERIFY=1` compares the frozen header against a fresh
derivation at every mint and cannot see a length nothing wrote).  Two admissions the first build got
wrong, each a cell: a NESTED record element's field set (`pos.x` on the fresh element)
read as a view of the vector because its path had a field on the root — the root being
the fresh element decides, not the path's length (r5); and the finish's own element
operand counted as a mention of the vector (every group would have declined).  Switch
`LOFT_NO_PUSH_WINDOW` (and `LOFT_NO_PUSH_FILL`, one rule); trace `LOFT_TRACE_PUSH_FILL=1`
names the clause that declined; falsifiers `LOFT_HOIST_VERIFY=1`, `LOFT_POISON` /
`LOFT_POISON_CLAIM` (the slot's zero is the window's own, so a mint that skipped it reads
the poison), `LOFT_STRICT_STORES`, `LOFT_NATIVE_LEAK_CHECK`, and the interpreter through
the cells.  Sites: `hoist::mint_loop` / `MintLoop`, `hoist::mint_window_ok` (sharing
`window_parts_ok` with `push_window_ok`), `Output::mint_reserve` / `windowed_mint_of`, the
windowed-mint address in `Output::bind_record_ptr`, the registry's `NewRecordEmitter` and
`FinishRecordEmitter` windowed arms, `Stores::push_record_windowed` /
`push_record_window_grow`.  Cells `tests/scripts/158-record-window.loft` (r1–r3, r5, r9
and `build` a window; r4, r7, r8, r10, r11 the declines), pins `tests/record_window.rs`.

**(R-Base)'s join clause, in words.**
(`bench/portal/analysis/vector-build.md`).  `v[i].f` was already one load — the scalar
getter sits on the element address and the two fuse — but with the `?` the getter's operand
is a `Block`, so the fused read answered `None`, the join ran on every pass and its result was
read through the store again, in a loop holding the base.  The
result-identity form looked better on paper (it re-evaluates nothing and drops no effect) and
loses 40 % of the gain: the join stays in the loop, and with it a cold `OpDatabaseNP(cell, …)`
call that holds the whole body back.  Assigning the temp in range costs NOTHING, so the form
owes no proof that the temp is unread — a walker that did not have to be written.
⚠ TWO SITES, ONE RECOGNISER.  An emitter arm alone compiles, passes every value test and never
fires: the pre-eval collector lifts every `Block` argument into a `let _pre_N`, so the getter's
operand is a local by the time its emitter runs.  `hoist::fused_join_read` is asked by both
(as `fused_element_read` is), the collector leaving the join where it stands and the emitter
folding it; only a PIN can show they agree (`a_folded_join_is_written_once…`), no value can.
The index is a VARIABLE in this build: a computed one is evaluated for the range test and
again inside the fallback's join, and the second evaluation of a CHECKED operator can note
one overflow twice.  Switch `LOFT_NO_JOIN_READ` (and `LOFT_NO_ELEM_FUSE` / `LOFT_NO_VECTOR_BASE`,
one rule); falsifier `LOFT_HOIST_VERIFY=1` re-derives the header and the base at every such
read — and CANNOT see the defect this clause's design avoids: sabotaged to answer a constant
off the fast path, j3 reads `null null null` for `80 57.5 52.5` with no panic, because the
absent arm holds no fact the verifier compares.  The interpreter is the falsifier there.
Sites: `hoist::fused_join_read`, `Output::fused_join_read`, `pre_eval::collect_pre_evals_inner`
(the arm that leaves the join in place), `ops::vector_ops::emit_join_read` inside
`FusedElementReadEmitter`, `vector::elem_field_at`, `vector::field_of`.  Cells
`tests/scripts/158-join-read.loft` j1–j11, pins `tests/join_read.rs`.

**(R-Base)'s growth condition, in words.**
`growth_free` counted a loop's pushes and its MINT PUSHES — the mints that earned a push
header — so a mint left on its templates read as no growth, and a base was bound for a
sibling field of the record whose store that mint was growing.  Reachable in the default
configuration: `o.rows += [seed]` with `rows: vector<vector<integer>>` (an element that is no
struct never earns a header) beside `o.vals[i % 4]?` answered `null` on --native for
1 425 000, and `LOFT_HOIST_VERIFY=1` panicked "hoisted vector base is stale"; under
`LOFT_NO_RECORD_PUSH=1` a plain struct element answered 3 200 425 for it.  Every mint counts
now.  Cell r1, pin `a_mint_left_on_its_templates_is_still_a_growth`.

**The counter clause.**  In `for i in 0..len(v)` — the range's end read from `v`'s length in
the statement before the loop, its counter seeded at the start, the body assigning no counter —
with `v` held for the loop and its length fixed there, every counter value lies in
`[0, len(v))`, and an element read or field read of `v` at a counter takes no index test:
`loft_vh_at_ref`, `loft_vh_at_int`, `loft_vh_at_float`, `loft_vh_at_addr`, each proving the
index under `LOFT_VERIFY`.  An element WRITE of `v` at the counter takes no index test either: the same proof
covers it, and it is written as the proven write (`loft_vh_put_int`, `loft_vh_put_float`,
`loft_vh_put_bool`), which keeps the lock test where `(H-WriteLocked-Static)` keeps it (@C178;
guard `tests/c_emit.rs` `a_counter_write_inside_its_vector_takes_no_index_test`).  Held is not
fixed: a header taken again after a statement of the loop that hands `v` out ((R-Refresh)) says
the length changed, for a callee may remove as well as grow, and every access keeps its test
(`FnWriter::length_fixed`, which the split clause asks too).  A read or
write of ANOTHER held vector at the same counter keeps its test,
since nothing ties the counter to that vector's length — except in the stretch the split clause
below proves.  zttext `locate` with the field clause
of `(R-InRange)` and the held-element clause of `(R-RecPtr)`: 3.61× → 1.15× (clang), 1.26×
(gcc).  Switch `LOFT_NO_COUNTER_IN_RANGE`.  Site: `FnWriter::counters_in_range`.  Guard
`tests/scripts/an-element-at-a-range-counter-is-read-in-range.loft` (r9, falsified on the verify build's proof).

**The split clause.**  A read or write of ANOTHER vector `w` at the counter keeps its test in
the counter clause, because nothing ties the counter to `w`'s length — and a read past `w`'s
end answers null, a write there does nothing ((H-Index), (H-WriteOOB)), so the test is part of
the meaning.  When every such `w` is held for the loop as `v` is (its length fixed there, by
the same proof), the loop's range splits at `m = min(len(v), len(w₁), …)`, read once before it:
the counter runs `[0, m)` with no index test on any of them, then on through `[m, len(v))` in
the loop as it was, every test in place.  The same counter visits the same values in the same
order; in the first stretch every test the second keeps would have passed, so no read, write or
fault moves, and a `break` in the first stretch ends both.  Equal lengths leave the second
stretch empty.  Decided by the loop's own shape only: the counter loop the counter clause
admits, each `w` named at the counter itself and held for the loop; a loop that grows, shrinks
or rebinds a `w` is not split.  The body is written twice, so a body of more than 1200 IR nodes
is not split (the bound `(R-Peel)` puts on its copies).  Measured on the ship unit with the
clause on and off (ab.py): bench 14 `single_scale` (`dst[i] = (src[i] ?? 0.0f) * 0.5f + k`)
0.611×, bench 18 `sort_floats` 0.828×, every other routine of both unchanged — an element
address in range is never null, so the read's own null test folds as well.  Switch
`LOFT_NO_COUNTER_SPLIT`.  Site: `FnWriter::split_copies` (the port's `cgen_loop::split_copies`).
Census row `R-Base/split`.  Guard `tests/counter_split.rs` over
`tests/scripts/a-loop-over-a-shorter-vector-splits-its-range.loft`.

```
  (R-NullSelect) In a counted loop whose body is STRAIGHT — after its iterator nothing but
                 assignments and operators: no inner loop, no `break`, `continue`,
                 `return` or `yield`, no call of a function or through a function
                 value, and no `if` but the discharges this rule writes — a float's or a
                 single's `x ?? d` (`if x != null { x } else { d }`, `d` a literal or a
                 variable) whose `x` is the element the turn reads at the loop's counter
                 (`v[i]`, `v[i].f`) is written as a MASK select: `x` where `x == x`, `d`
                 where it is not (the float null is NaN), the bits chosen whole.  Each
                 answer is the branch's, bit for bit — a `-0.0` and an infinity are
                 numbers and kept, a null default stays null — and both sides are
                 evaluated, which a literal or a variable may be.  The branch the
                 discharge otherwise is (`(R-Cold)`'s `LOFT_COLD_PATH()`) is the control
                 flow that keeps such a loop from being vectorised; without it the C
                 compiler vectorises the loop.  A discharge of a value the loop computes —
                 an iteration's step, a function's answer — keeps its branch: there the
                 select lengthens the chain each turn waits on and no vector loop gains
                 (bench 11 `par` 1.48× slower with every float discharge a select).
```

Mask, not `? :`: under gcc's default `-ftrapping-math` a conditional of floats is not
if-converted, nor is one of their integer bits; a 64-bit integer compare has no SSE2 vector
form, so the mask is the float comparison `x == x` widened to all ones and applied to the
bits (`loft_nn_or_float`, `loft_nn_or_f32` in `loft_rt.h`).  bench 14 `single_scale` (with
`(R-Base)`'s split): 0.282× (ab.py, 0.278–0.284), gcc vectorising it with 16-byte vectors and
clang at width 4; bench 16's 24 such discharges and every other routine of 14 unchanged.
Switch `LOFT_NO_NULL_SELECT`.  Site: `FnWriter::null_select`, the loop's admission
`FnWriter::select_vars` (the port's `cgen_loop` twin).  Census row `R-NullSelect`.  Guard
`tests/null_select.rs` over `tests/scripts/a-number-discharged-in-a-straight-loop-is-a-select.loft`.

**The length-local form.**  The end may also be a copy of a local `n` that holds `len(v)` for
the rest of the function: `n = len(v)` its one assignment, and nothing that can run after it —
the rest of each enclosing statement list, and for a loop around it the whole loop — writing
`v` or a variable viewing it (`length_locals::own_length_locals`; a call's writes are its
callee's, a function value's call is a write).  The fact is this form's own: an optimisation
may read the bodies a call reaches, as it changes no type and no answer, and `(N-Index)` trusts
no length local (@PLN251 ruling R2).  Then `v`'s length at the loop is
`n`, and the clause holds as above.  `v` must be the frame's own vector: a local, or a
`@FR-R-WorkBuffer` parameter, viewing no declared parameter.  A declared parameter can name the
same vector as another parameter or as a field of one (`f(a, a)`, `f(s.items, s)`), and a
write through that other name shortens `v` where `length_locals` cannot see it.  hex_form
`boundary_loops` (`ne = len(ea)` taken before the loop nest): 11.18 → 9.24 ms (gcc), 18.26 →
12.37 ms (clang), twin 6.05 ms.  Switch `LOFT_NO_LENGTH_LOCAL`.  Sites:
`length_locals::own_length_locals` (the one answer, read by `(R-InRange)` too),
`FnWriter::length_locals`, `peel::range_lens`.  Census row `R-Base/length-local`.  Guard
`tests/scripts/a-counter-below-a-length-local-is-read-in-range.loft` (a2 falsified without the
write test, a6/a7 without the own-vector test).

**The lockstep form.**  A length local of `v` is one of `w` too when `w` moves in lockstep
with `v`: both the frame's own vectors, assigned once and not captured; their empty starts
adjacent statements of one list (a local's mint and zero, or a work buffer's `if
OpRefIsNull(x) { mint } else { clear }`); and every other write of either — `length_locals`'
own write test — one append (`OpPreAllocVector(x, 1, _)`, `OpPush*(x, e)`) to one, followed as
the very next statement by one append to the other, whose operand cannot leave between the two
pushes.  Then `len(w) == len(v)` at every statement boundary outside a pair, and `n = len(v)` is
a statement.  Each reader takes every vector a length local is the length of (the counter
clause, the guard clause, `(R-InRange)`).  hex_form `boundary_loops` (`eb` pushed beside `ea`):
9.24 → 7.38 ms (gcc), 12.45 → 10.23 ms (clang).  Switch `LOFT_NO_LOCKSTEP`.  Site:
`length_locals::lockstep_twins`.  Census row `R-Base/length-local`.  Guard
`tests/scripts/two-vectors-pushed-in-lockstep-share-a-length-local.loft` (t4 falsified with the
pair check struck, t3 with the starts' adjacency struck).  Not yet: an element write to either
(it does not resize, but the write test counts it), a vector or record append, starts apart.

**The wrapped form.**  A read at `(i + c) % n` — a counter of such a loop, `c` a literal from 0
up, `n` a local holding the held vector's length for the loop (the range end, or the local it
was copied from) — lies in `[0, n)` (`(R-InRange)`'s wrapped form gives the reason) and takes
no test either; it is written `((i + c) % n)`, `i` alone for `c = 0` and a compare for `c = 1`
(below).  Site:
`FnWriter::counter_index`, through `loop_shape::wrapped_counter`.  Census row `R-Base/counter`.
Guard `tests/scripts/a-counter-wrapped-at-the-length-is-read-in-range.loft`.

**The wrapped form's step-1 spelling (the C).**  `(i + 1) % n` at such a read is written
`i == n - 1 ? 0 : i + 1` — the same value, since `0 <= i < n`.  gcc keeps the `%` as a 64-bit
division on every turn; clang already turns it into a wrapping counter, which this
spelling leaves them free to keep (`i + 1 < n ? i + 1 : 0` cost clang 5 % more instructions).
graphics `fill_polygon` (`pc_pts[(i + 1) % pc_n ?? 0]?`, one wrap per edge), ship lane: gcc
485 → 325 µs (−33 %), clang unchanged, the hash unchanged.  A larger step keeps the `%`: `i + c`
can pass `n` more than once.  Switch `LOFT_NO_WRAP_SELECT=1`; census `R-Base/wrap-select`.
Guard: the same cells — a select that answers 1 at the wrap fails `main` (6898 for 6086).

**A clear with nothing to release (the C).**  `(H-ClearRelease)` (`heap.md`) releases what a
cleared vector's elements own; a vector of scalars owns nothing through them, so its clear is
the length reset.  The C writes `loft_vec_clear` for a local of type `vector<τ>`, `τ` a scalar
(`data::is_scalar`), and for a field whose vector type (`OpGetField`'s third operand) holds
elements that own no heap and are not linked — at `OpClearVector` and at the return-adopt
clear of a reused buffer — where `loft_vec_clear_release` walked the type descriptors per
clear to learn the same (for a record that is its store's root, a search of its fields).
hex_recover `forms_upto` clears a reused `Form` buffer's two `vector<integer>` fields per
candidate: gcc −9.5 %, clang −22 %.
graphics `polygon_crossings` clears its reused crossings buffer once per scanline: ship lane
gcc 327 → 308 µs (−6 %), clang 340 → 309 µs (−9 %), the hash unchanged.  A clear that names a
field of a local's store is typed by its `OpGetField`.  Sites: `FnWriter::clear_releases_nothing`
(`src/c/body.rs`).  Switch
`LOFT_NO_PLAIN_CLEAR=1`; census `H-ClearRelease/plain`.  Guard:
`tests/scripts/a-vector-of-scalars-clears-without-a-release-walk.loft` — a plain clear that
leaves the length fails k1 and k6 at `OpClearVector`, k3 and k5 at the return-adopt clear.

**The guard clause.**  An index a passed test keeps below the length: inside `if e < len(v)`
(its then-arm), after a `while e < n` loop's test (the rest of each turn), or either side of
`a && b`, with `n` a length local of `v` as above and `e` a variable or `+`, `-`, `*` over
variables and constants, matched structurally at the access.  The fact holds at `v[e]` while
nothing evaluated since the test can resize `v` or assign a variable of `e` —
`forward_walk::check_body`, applied in evaluation order and over a nested loop's whole body
before the loop (a later turn runs a kill before an earlier read) — and `v` is the frame's own
vector.  With `e >= 0` proved by `(R-Range)` the access takes no test (`loft_vh_at_*`,
`loft_vh_put_*`); with its sign unproved the from-the-end wrap and a sign test remain and only
the end test goes (the `_lt` accessors: an index below `-len` still names no element).  Each
proves the end bound again under `LOFT_VERIFY`.  crypto `b64_decode` under pluginabi `request`
(`while i < n`, `if i + k < n`, all four reads `_lt`): 1545.6 → 1496.1 µs (gcc), 1495.6 →
1453.1 µs (clang).  Switch `LOFT_NO_GUARD_BOUND`.  Sites: `opt::below_len::guarded_indices` (the
fact, shared), `FnWriter::guard_index`.  Census row `R-Base/guard`.  Guard
`tests/scripts/an-index-a-passed-test-keeps-below-the-length-is-read-in-range.loft` (g6
falsified with the kill struck: a wrong sum on `--native-c`, and the verify build stops on "a
guarded index").  Not yet: the else side, an early exit (`if e >= len(v) { return }`), a field
vector, a hidden return buffer (a caller may hand a call its own destination).

### A record local declared in a loop keeps its store

```
  (R-LoopRecord) a plain no-heap record local declared by a statement INSIDE a
                 loop and minted by a literal (`sub = Spec {…}` per pass) keeps
                 its store and its record across the loop's iterations: it is
                 declared at the loop's prelude, the per-pass mint is taken only
                 where the local holds no store (the first pass), a complete
                 literal writes every field over the kept record, a partial one
                 re-establishes the omitted fields' defaults first, and one free
                 follows the loop.  Observably the same record as a fresh one.
                 Admitted where the local's every mention is its init family —
                 the declaration, the mint, a fusable scalar field read or
                 in-place write, a free — or a hand-off to a loft callee whose
                 return does not borrow THAT parameter (O-Borrow: a callee keeps
                 a caller's record only by copy or through its return's deps,
                 which name the parameters they alias by index; a record
                 function's hidden buffer is named there too, and a first-bound
                 owned local whose bind copies a borrowed answer into its own
                 store under (B-Copy) leaves no borrow of the argument); a heap-owning
                 or nullable type, a second binding, a copy to another local, a
                 return, a capture, a native op taking it otherwise, `par` and
                 `yield` decline.  A free on a `return`/`continue` path stays, and
                 every `return` inside the nest frees the kept record (a pass may
                 return before its own mint, holding an earlier pass's record).
                 THE NEST CLAUSE: the loop that keeps the record is the OUTERMOST loop
                 around its declaration — every pass of every loop in the nest reaches
                 the declaration's mint, which takes the clear arm, so the argument is
                 the innermost loop's; the one free follows the outermost loop.
                 THE REFILL CLAUSE: a record whose heap is vectors of no-heap elements
                 is kept too, with its vectors,
                 where every mint heads a literal group that writes every field and every
                 zero of a vector field is one of those groups': each such zero empties the
                 kept vector in place (its length reset, its record kept), and a vector field read
                 in place as the operated-on vector of a native op (a push, a length, an
                 element read) is part of the init family, as is an append to one of
                 those fields named by field number (`OpNewRecord` / `OpFinishRecord`,
                 `e.v += [R {…}]`).  A partial literal keeps the plain mint — its prefill
                 would zero a kept vector's slot.
                 THE LITERAL CLAUSE: a literal's TEMPORARY — the local a record literal in
                 value position is built in (`f(P {…})`, `[for … { P {…} }]`), declared
                 null outside every loop and freed after them — minted inside a loop keeps
                 its store the same way: its mint is taken only where it holds no store.
                 A later pass's mint makes the same store again in place, so the record is
                 the same one at the same place either way, and the complete literal writes
                 every field over it.  Admitted for a no-heap record whose every literal is
                 complete (`@FR-R-CompleteWrite`), where every mention is the declaration,
                 the literal (the mint, the field writes, its value), a free outside every
                 loop or in a block that then returns, or the kept side of
                 `OpFreeRefIfDistinct`; and where the literal's value goes only where no
                 handle to it outlives the pass: a loft callee's parameter its return does
                 not borrow (O-Borrow), or a local `c` that is copied out (`OpCopyRecord`),
                 freed as the distinct side of `OpFreeRefIfDistinct(c, t)`, or viewed whole
                 (`p = OpGetField(c, 0, tp)`, the `(R-Stream)` element) by a view only
                 scalar fields are read through.  A native op taking the literal, a heap
                 field, a capture and a nullable type decline.
```

**In words.** The `(R-LoopBuffer)` shape for a record.  A record literal
bound inside a loop cost the free of its store at the body's end and a fresh store next
pass — `free_named`, the free-slot search, the re-init, the claim, the zero, the tag: 39 ns
per pass against 10 ns for a vector loop buffer's reset — where a local declared outside
the loop already kept its store through `OpDatabase`'s clear arm.  Switch `LOFT_NO_LOOP_RECORD`
(and `LOFT_NO_LOOP_BUFFER_REUSE`, one family; `LOFT_NO_LOOP_RECORD_REFILL` for the refill
clause alone); trace `LOFT_TRACE_LOOP_RECORD=1`; falsifiers
`LOFT_STRICT_STORES` / `LOFT_POISON` / `LOFT_POISON_CLAIM` / `LOFT_NATIVE_LEAK_CHECK` (a kept
store must still be freed exactly once).

**Where it is applied: the IR, once for every backend** (`@FR-R-Phase`).  The analysis is
`opt::loop_records::loop_records` (the admission above, the nest and refill clauses); the pass is
`opt::loop_record`, after `opt::loop_buffer` in `close_program`.  It declares the local `= null`
before the outermost loop (`Function::move_scope` to that loop's parent scope), drops the
declaring block's `Set(v, null)` and end-of-body free, and frees it once after the loop.  A
complete literal's mint becomes `if OpRefIsNull(v) { mint; its vector-field zeros } else
{ OpClearVector of each vector field }` (the block named `loop record mint`): a kept pass mints
nothing and empties the refill record's vectors in place, length 0, block kept.  A partial
literal keeps its mint, which takes `OpDatabase`'s clear arm.  A free on an early exit
(`continue`, `return`, `break`) stays and nulls the local, so the next pass mints afresh; a
`return` anywhere in the nest that frees none (one the source wrote ahead of the declaration, or
in an outer loop) frees the record first, since the free after the loop never runs on it.  A
record another rule owns (`opt::buffer_owner`: an apart record, `@FR-R-Apart` instance 4) is
left to it, and a function that calls a generator is skipped.  The writers spell the IR; neither
carries a clause.  The first pass's mint sits in the guard's arm, away from the literal group
that follows it, so the writers' `(R-CompleteWrite)` does not see it and prefills that one
store, once per loop; `(R-CompleteWrite)` applied in the IR ahead of this pass removes it.  Trace
`LOFT_TRACE_IR_LOOP_RECORD=1` (the pass), `LOFT_TRACE_LOOP_RECORD=1` (the admission).  Cells
`tests/scripts/157-loop-record.loft` l1–l17, `157-a-loop-record-keeps-its-vectors.loft`,
`a-loop-record-is-kept-across-its-whole-nest.loft`,
`a-loop-record-kept-in-the-ir-reads-as-a-fresh-record.loft`; pins `tests/loop_record.rs`
(counts the pass's trace and reads its IR), `tests/ctor_literal.rs`.  How the writers' clauses
were priced and ported: [rewrites-history.md § (R-LoopRecord) in the writers](rewrites-history.md#r-looprecord-in-the-writers).

### Lifted values whose lives do not overlap share one variable

```
  (R-LiftReuse)  a lifted call result (`__lift_N`) whose type is a tuple of scalars
                 shares its variable with another lift of the same type when their
                 LIVE RANGES do not overlap.  A lift's live range is the body's
                 top-level operators from its first mention (every spelling) to its
                 last, entry initialisations `v = <literal>` ahead of it skipped.
                 Admitted where that first mention WRITES before anything reads: a
                 direct `v = rhs` operator, `rhs` not naming `v` — the top-level
                 operators run in order, so it dominates every later mention however
                 nested — or one operator holding every mention, whose own first
                 mention is such a write in an operator list holding the rest.  A
                 tuple of scalars owns no store, no heap and borrows nothing, so the
                 next lift writing the shared variable disturbs nothing but the
                 variable.  A lift renumbered onto another's variable loses its entry
                 initialisation, which is dead; the shared variable keeps its own.
                 A lift of any other type (a record reference, a tuple with a view
                 leaf), a first mention that reads or sits under an `if`, a call
                 argument or a loop header, declines and keeps its variable and its
                 initialisation.  Observably nothing changes but the frame's size.
```

**In words.** A straight-line builder — `m.add_vertex(vertex(vec3(..), vec3(..),
vec2(..)))` per line — lifts three or four records per line, and `(R-ValueRecord)` makes
each a tuple of floats.  Each lift had a variable of its own, null-initialised at entry:
128 lines gave 512 locals and 4096 initialisations, which a C compiler pays for whether or
not the function is split (`@FR-R-CSplit` puts them in the frame, and the initialisations
fill its first parts).  Shared, the 512 lifts are 4 variables with 4 initialisations.
Switch `LOFT_NO_LIFT_REUSE=1`; trace `LOFT_TRACE_LIFT_REUSE=1` (one line per function: how
many lifts share how many variables).

**Where it is applied: the IR, once for every backend** (`@FR-R-Phase`).  The pass is
`opt::lift_reuse`, the last rewrite of `close_program`: it renumbers each admitted lift onto
the first lift of its shared variable (`Value::renumber_frame_var`, the variable table's
deps in tandem), drops the renumbered lifts' entry initialisations — the shared variable's
own stays at the top level — and lays the frame out
again.  It sees a
tuple lift only on a closed program (`(R-ValueRecord)` runs there); an open one's lifts are
record references and decline.  Guard
`tests/scripts/lifted-values-whose-lives-do-not-overlap-share-one-variable.loft`.

### An in-place scalar set disturbs no header

```
  (R-InPlace)    a fixed-width scalar set through an EXISTING address — an element,
                 a record field, a local — moves no record and changes no length,
                 so it cannot invalidate a header: a loop whose store writes are all
                 such sets keeps (R-Header).  What may run in such a loop is an
                 ALLOW-LIST (the store-free ops, IN_PLACE_SET_OPS); an op missing from
                 it costs the rewrite, never correctness.  THE SLOT CLAUSE: the list
                 is asked with the SLOT, not the op name — `OpSetInt4` also primes a
                 collection field empty (`OpSetInt4(rec, pos, 0)` for `v: []`), which
                 changes that vector's length, so it is on the list only where its slot
                 types as a 4-byte number (a record field, or an element of a vector of
                 numbers), where its record is YOUNGER than the loop's prelude (made by
                 an earlier statement of its list — `OpNewRecord`, `OpPlaceRecord`,
                 `OpDatabase` — or minted in this pass, or a buffer pool's record after
                 its mint), or where
                 the reader holds a record's ADDRESS only ((R-RecPtr): a primed field
                 moves no record).  A slot it cannot type is a writer.  THE COPY CLAUSE: a
                 flag-free OpCopyRecord(src, dst, tp) over a record type that owns no
                 heap is the same write at a larger width — size(tp) bytes stored
                 at dst's address, nothing claimed, released or moved — and is on
                 the list; (R-Scalar) reads it as a write of tp WHOLE, and
                 (R-RecPtr) reads a copy FROM a view as a read of it.  A copy of a
                 heap-owning type walks claims, and a flagged one frees its source
                 or marks a fresh destination: both stay store writers.  THE READ
                 CLAUSE: f#read(n) as a SCALAR writes that local and the File
                 record's cursor fields in place, and is on the list with the
                 address of its local; the scalar tier still reads it as a write
                 it cannot type.  A text, vector or record read stays a writer.
                 THE LINK CLAUSE: the address of a local naming a record that owns
                 no heap (`f(rows[i])` for `fn f(p: &(integer, integer))`) writes
                 nothing — through it a callee writes scalars in place or rebinds
                 the local, and its own summary judges those writes; a heap-owning
                 record's link stays a writer.  THE EXIT CLAUSE: the releases a
                 `return` runs on its way out — the frees between its computed answer
                 and the `return` of a variable or a constant — are on the list where
                 each frees a store the frame owns (a local's, or an argument's only
                 against a local snapshot of the store it was handed): after them
                 control leaves the frame, so no holder is read again, and nothing a
                 caller holds is released.  A `break` is no exit.
```

**In words.** @PLN157 P4a.  Aliasing is free for headers under this rule — an
in-place write moves nothing, so no header, aliased or not, can go stale; that is
why the header needs no write set while a scalar (R-Scalar) does.  Switch
`LOFT_NO_WRITE_HOIST`.  Sites: `hoist::IN_PLACE_SET_OPS`,
`loop_records::in_place_set` and `loop_records::sets_into_new_records` (the slot clause),
`hoist::blocks_header_hoist`.  Guard:
`rules/rewrites/R-InPlace/a-vector-field-rebuilt-in-place-in-a-loop-keeps-its-pushes.loft`
in the language suite.
**The text clause of (R-Base)**: a TEXT element read —
`OpGetText(OpGetVector*(P, 4, i), 0)`, a walk's element or an indexed `v[i]` — in a loop
that holds P's header and element base reads the element's record number through the
base (one bounds test, one `u32` load) and slices the text off the vector's store's DATA
SPAN, derived once beside the base (`vector::text_span_of`: the buffer's address and size,
not a pointer to the `Store` struct, which may move when the slot table grows while the
buffer cannot).  A text element is a record in the same store as its vector, so every
element's bytes lie in that span.  Past the end — where a walk's last read lands before
its length test breaks — is the null text without a call, as `get_vector` answers any
non-negative index at or beyond the length (a null vector's length is 0); a NEGATIVE index
counts from the end and takes the unfused path (`text_elem_cold`, outlined: folded in, the
hot half lost its inline and the walk its registers — the exception (R-Cold)'s fold clause
names).
`LOFT_HOIST_VERIFY=1` re-derives header, base and span at every read.  A twin's input
base carries no span, and such a read keeps the store-resolving form.  Switch
`LOFT_NO_TEXT_BASE`; cells `loft-suite/rules/rewrites/R-Base/158-text-base.loft` b1–b8 (falsified by the
past-the-end arm answering the element before it); pins `tests/text_borrow.rs`.  Sites:
`Output::fused_text_read`, the span beside each base in `Output::bind_loop_headers` and
`Output::bind_view_header`, the arm in `LazySplitNextEmitter`, the pre-eval exemption in
`Output::collect_pre_evals_inner`, `vector::text_elem_at`, `vector::text_at`,
`vector::text_span_of`, `Store::text_span`.
**The link clause**: a hoist's ROOT is loop-invariant only while nothing the
root LINKS to is rebound — `g = &e` reads whatever `e` holds now, so a rebind of `e` in
the body repoints every path rooted at `g`, and `g` counts as rebound (`hoist::rebound_vars`
closes the set over links, `hoist::rebinds_root` answers the single-root form for a view's
header, a record's address and a mint group's path).  Measured before it: `g.tags`' header
hoisted across `e = h[i]`, native read `h[0]`'s tags on every pass (15 for 16, every
switch on or off); cells `loft-suite/rules/rewrites/R-InPlace/a-link-is-rebound-and-hoisted-around-as-its-place-allows.loft` l1–l7.
**The hidden-buffer allowance** (@PLN157 § V-ad): the allow-list also admits
`OpDatabase`/`OpDatabaseNP` into a null-discharge buffer — the hidden `__ref_p2_N` that
`e = tbl[i]?` mints an ABSENT record element into — whatever the record holds.  The
allocation takes a store of its own from a null slot or clears the buffer's OWN store,
and that store is reachable only through the site's `__ncc_N` temp, which the site
rebinds on every run: no loop-invariant path names anything in it, so no header and no
base can go stale — and the buffer's own re-mint in a loop body counts as a REBIND of
the buffer (`hoist::rebound_vars`), so a path rooted at a pass-2 buffer the body re-mints
takes no holder either: a literal handed to a call (`s = me(Bx { v: [i], n: 7 })`) is
built in such a buffer and re-minted per pass, and a push header hoisted off its vector
field would push into the record the previous pass claimed (measured: `1575-…`'s c3
read `null(oob)` for `1` the moment the allowance took a heap-holding record); the field sets that follow are (R-InPlace) sets and walk on their own,
and the scalar tier reads the allocation as the record's type whole (R-Scalar).  A growth
of the buffer's own store from the body — an append to the absent element's vector
field — is a push through a non-pure path, which the gate declines on its own.  Only the pass-2
discharge buffers qualify: a `__ref_N` work-ref may be a return buffer, and a return
buffer may be a record the caller offered (R-Callee's second half carries that case).
Switch `LOFT_NO_NULL_BUFFER_HOIST`; falsifier `LOFT_HOIST_VERIFY=1`; cells
`tests/scripts/158-heap-discharge-buffer.loft`.  Site: `hoist::null_buffer_alloc`.
**The copy clause**.  A consumer writes the copy-out / mutate /
write-back a Rust or C author writes — `e = ents[i]?; e.energy += e.speed; …; ents[i] = e`.
In loft `e` is a VIEW of `ents[i]` (`(B-View)`), so the last statement copies the element
onto itself, which both backends already make a no-op (`data == to`).  But the whole-record
copy was an unclassified store writer: the loop held no header, `e` no address (*"the
remainder may grow a store"*), and each of the ~20 field accesses per pass resolved the
store.  The copy itself STAYS.  Eliding it
statically would need more than the alias proof: on the path where `ents[i]?` discharged an
absent element, `ents[i] = e` is an out-of-range store with a fault note of its own, and a
rewrite does not decide what is reported after a fault (@C120).  Two cells could not fail
when first sabotaged and were replaced by ones that can: with the copy contributing nothing
to the write set, a loop that also discharges with `?` stayed green — the discharge buffer
is itself a whole-type write of the same type and evicted the scalars on the copy's behalf —
while `c3b`, where the copy is the loop's ONLY whole-type write, answers `195 1 40` for
`255 1 40` and `LOFT_HOIST_VERIFY=1` panics *"hoisted record scalar is stale (hoisted 30,
now 40)"*.  Switch `LOFT_NO_COPY_IN_PLACE`.  Cells `tests/scripts/158-copy-in-place.loft`,
pins `tests/copy_in_place.rs`.  Sites: `hoist::in_place_copy`, `hoist::blocks_header_hoist`,
`hoist::body_writes`, `hoist::view_extent_verdict`.

**The exit clause**.  A loop that returns from inside — a decoder's `if bad { return null; }`
— frees the frame's vectors on that path, the one it pushes among them, and the free was a
store writer, so the loop held nothing: crypto's `b64_decode` pushed every input byte through
the store (`base64_to_bytes` 15x its Rust twin on the C ship lane; −71 % with the clause).  The
frees run after the answer is computed and before the frame leaves, so no holder the loop
derived is read after them, and every holder kind the gate admits is current at any point of
the body (a push header writes the length to the record at each push; a push WINDOW, which
keeps it in registers, has its own gate and refuses a loop with a `return`).  The ownership
test keeps the clause sound where the gate summarises a CALLEE for a caller's loop: a free of
an argument the frame was handed is never admitted, and `OpFreeRefIfDistinct(arg, snapshot)`
frees only a store the frame replaced it with.  Switch `LOFT_NO_EXIT_RELEASE`; cells
`tests/scripts/a-loop-that-returns-from-inside-keeps-its-holders.loft` c1–c8.  Sites:
`writes::exit_tail_frees`, `writes::blocks_header_hoist`.

**The read clause**.  `OpReadFile(f, OpCreateStack(t), n, tp)` with a
scalar `t` sets `t` and the File record's `#after` and `#pos` (and its handle number on the
first read), each in place; nothing is claimed, grown or freed, so no header, base or record
address can go stale across it.  `OpCreateStack(t)` of a scalar local is on the list with it:
taking the address writes nothing, and whatever writes through it is judged on its own.  The
scalar tier gets no exemption — `body_writes` still answers "untyped" for the read, because
it advances `f#after`, which is a field a loop may hoist: typing it as writing nothing reads
`[2,2,2,2]` for `[2,4,6,8]` in cell r3 (the patch receipt).  A text read builds a text and a
vector or record read fills a value in a store; each stays a writer.  Switch `LOFT_NO_WRITE_HOIST` (the tier); cells
`tests/scripts/158-scalar-file-read.loft`; pin `tests/scalar_file_read.rs`.  Sites:
`hoist::scalar_file_read`, `hoist::scalar_stack_ref`, `hoist::blocks_header_hoist`,
`hoist::in_place_only_writer`.

### A callee is admitted by what its body writes, one call deep

```
  (R-Callee)     a user callee whose store writes are all (R-InPlace) sets — through
                 any address, transitively through callees it admits the same way —
                 or whose only writes land fixed-width scalars in its own hidden
                 return buffer, is admitted under (R-InPlace) as a direct set is.
                 Its body is read with the header hoist's own allowances — a
                 null-discharge buffer's mint, its defaults and the SETS of its
                 fallback (a text field's included: the buffer's store is the
                 site's own, reached by nothing a caller holds), a lazy buffer's mint, a
                 record free, and its DEAD buffers (R-ValueRecord: a tuple answer's
                 buffer is never minted, so its mint, clear and frees are nothing;
                 the fact is per FUNCTION, read off one program-wide table) — since
                 none reallocates a store a caller's header describes.  A CallRef,
                 a Parallel, a Yield and a recursion keep the WRITER verdict.
```

**In words.** @PLN157 § V-l (`in_place_only_writer`) and § V-c
(`retbuf_only_writer`): the P4a argument applied to a whole body.  The arguments
still walk below the call node, so a growing op inside one blocks on its own.
Switches `LOFT_NO_INPLACE_CALLEE_HOIST`, `LOFT_NO_RETBUF_HOIST`.  Sites:
`hoist::in_place_only_writer`, `hoist::retbuf_only_writer`,
`hoist::call_writes_store`.
*The set half of the discharge allowance (`hoist::discharge_buffer_set`, under
`LOFT_NO_NULL_BUFFER_HOIST` with the mint):* a callee whose `??` fallback carries a text
field (`Sequence { …, q_name: "" }`) wrote it with `OpSetText`, the one op outside the
twelve scalar setters, and was a WRITING callee for it — stage's `pack_instances` called
three such and held no header at all.  Guard
`tests/scripts/a-discharge-buffers-text-set-keeps-the-callers-headers.loft` (c3 is the write
the allowance must not reach: a text set into an element of the walked vector, which grows
that store); pin `tests/discharge_set.rs`.  `pack_instances` 920 → 309 µs per op (24.3× →
8.4× of Rust) here, hash unchanged.

### A record scalar the body cannot write is read once

```
  (R-Scalar)     under the (R-InPlace) gate, a scalar field read v.f — v a plain-
                 struct record variable the body does not rebind — holds one value
                 for the whole loop unless the body's WRITE SET reaches
                 (type(v), f): every (record type, offset) its in-place sets target,
                 what an admitted callee writes (R-Callee) — an in-place-only
                 writer's own set, a return-buffer writer's record type WHOLE —
                 and the whole type of any record the body frees.  A write the walk
                 cannot type empties the loop's scalar candidates.  Keys carry the
                 TYPE, never the variable, because aliasing is decided by what a
                 write can reach.
```

**In words.** @PLN157 P4c.  The getter's own `#rust` template is emitted once in
the prelude — the `rec == 0` sentinel included — so the local holds exactly what a
per-iteration read would.  A `vector<integer>` element written at offset 0 reaches
no record's field; a `&`-bound alias, an element view and a callee's parameter all
write the same `(Lay, 0)`.  Switch `LOFT_NO_SCALAR_HOIST`; falsifier
`LOFT_HOIST_VERIFY=1` (`hoisted_scalar_verify` re-reads and compares).  Sites:
`hoist::hoistable`, `hoist::body_writes`, `hoist::callee_writes`,
`hoist::WriteSet::evicts`, `hoist::setter_target`, the registry's
`emit_hoisted_scalar_or_default`.

### A view's header is taken at its binding

```
  (R-View)       a view d = &P bound from a pure path P fixes d's DbRef, so d's
                 header may be derived once, right after the binding, and serve
                 every d[i] and len(d) in the rest of the block — when the remainder
                 passes (R-InPlace), never rebinds d, and indexes d at least once.
                 A rebind of P's ROOT afterwards does not matter: d keeps the DbRef
                 it was given.  Where P is already held by an enclosing frame, d's
                 header is a COPY of that holder, not a second derivation (R-State).
```

**In words.** @PLN157 § V-n: the loop hoist's promise applied to the statements
after a `Set(d, P)` instead of a loop body.  A length read alone earns no header (it
is cheaper through the runtime).  Switch `LOFT_NO_VIEW_HOIST`; falsifier
`LOFT_HOIST_VERIFY=1`.  Sites: `hoist::view_def_header`, `Output::bind_view_header`.

### A record view carries its address

```
  (R-RecPtr)     a plain-record local r bound by a statement — `e = tbl[i]?`,
                 `s = o.inner`, a copy of another view, or the put-ref
                 (R-ValueRecord) writes after declaring r null to name an
                 existing element or field without copying it — has its DbRef FIXED at
                 the bind (B-View), so the address of r's first byte is one
                 address for as long as the place lives.  It may be derived once,
                 right after the binding, and serve every fusable scalar field
                 read and in-place field write of r in the rest of the block —
                 and the scalar inputs of a twin (R-Inputs) r is handed to, read
                 through it at the call — when the remainder grows no store
                 (R-Base's condition; a null-discharge buffer's mint is not a
                 growth) or grows only stores proven apart from r's (R-Base's
                 growth clause: r's store is the end of its dep chain, `pr` for
                 `e = pr.items[i]?`), frees no record before a later use of r, never
                 rebinds r — a `Set`, and a NATIVE op taking r as its first
                 operand that is not a read (`OpGet…`), a comparison of the
                 reference (`r == null`, `r != s`) or an in-place scalar set
                 (R-InPlace; a kind the address does not serve keeps its store
                 write, to the same bytes): a mint into it, a copy into it, a
                 free — and reads, writes or hands r at least once.  THE LAST-USE
                 CLAUSE: the remainder ends at the last statement that reads or
                 writes a field of r through the address; what follows takes the
                 reference, not the address — an appended element's finish, which
                 may grow the store the element lives in, among it.  A binding to null (a buffer's pre-init,
                 minted later) is never a view.  A NULLABLE view — `e = v[i]`
                 without `?`, the loop variable of `for e in v`, whose null is the
                 loop's end signal — is admitted as its inner record: the null
                 record keeps its sentinel, the address is null and every read
                 tests it.  An enum payload and a synthetic `__nullable<S>` are
                 not plain records and are never bound.  THE PARAMETER CLAUSE: a
                 plain-record PARAMETER is a view the caller fixed before the first
                 statement, so the whole body is its remainder and takes the same
                 verdict — a twin call it is handed to counted as a use, as for a view
                 bound in the body, so the address serves that call's inputs; a
                 generator's parameters, which outlive a resumption, never do.  A TWIN (R-Inputs) runs the clause as its plain function does, over
                 the accesses its inputs leave: a field read from an input is no use of
                 the address.  THE TWIN CLAUSE: a record parameter the body reads or
                 writes through at least twice beyond its scalar inputs is itself an
                 input of the twin — its ADDRESS and lock.  The caller hands the address
                 its frames hold for the argument — a view's or its own parameter's — valid for the call for (R-Inputs)'s
                 reason (an admitted callee grows no store); for any other argument it
                 hands null, and the twin resolves the store at entry as the plain body
                 does.  Handing r to such a twin is a use of r's address.  A hidden
                 return buffer is the callee's own and is never such an input.  THE BASE CLAUSE: where
                 the binding is the head of `for e in v` — `e = { idx = idx + 1;
                 v[idx] }` — over a path whose header AND element base the loop
                 holds (R-Base), the address is `base + idx * size` when `idx` is
                 in range of the header's length, and null past the end (the null
                 record that ends the loop): no DbRef is consulted and no store is
                 resolved — in every copy of the loop, (R-GuardedChain)'s plain copy
                 as its checked one.  THE
                 CHOICE CLAUSE: a view bound from a choice between views — `lo = if c
                 { a } else { b }`, whose dep chain FORKS — lives in one of its
                 branches' stores, so it is apart from a store when every branch is;
                 an arm the parser lifts into `__lift_N` is a copy in a store of its
                 own and is judged as one.  THE TEXT CLAUSE: under the base clause, a TEXT field of r
                 (`OpGetText(r, off)`) is a fusable read too — its record number one
                 load at the address, the text sliced off the store span derived
                 beside the base (R-Base's text clause), since a record element's
                 texts are records of its vector's store; null past the end, as the
                 store read of the null record answers.  A view whose only use is
                 such a read takes its address on this clause alone.  An address
                 taken any other way serves no text read.  THE PATH CLAUSE: a scalar field of r reached through
                 INLINE sub-records — `r.pos.x`, OpGet<K>(OpGetField(r, off(pos), _),
                 off(x)) — is r's field at the SUMMED offset, a fusable read or
                 write like a direct one: OpGetField adds a constant to the DbRef's
                 position and leaves its record alone.  The clause serves the
                 ADDRESS only; (R-Scalar)'s hoisted scalars keep their
                 bare-variable key.  THE MINT CLAUSE: a minted plain-record
                 element `e = OpNewRecord(…)` holds its address over its own
                 WINDOW — from the mint (after its growth step, if it had one) up
                 to its `OpFinishRecord(…, e, …)` in the same block — when the
                 window meets the conditions above in the remainder's place; a copy
                 INTO e from a value local (R-ValueLocal) is a fusable write of e,
                 since it lowers to one typed setter per field, and grows nothing.
                 THE ORDER CLAUSE: "frees no record before a later use of r" is
                 asked in EXECUTION order through the extent's structure — a
                 block its statements in sequence, an `if` its condition then
                 either arm, a loop its body twice when the body frees — and a
                 block that ends in `return` and holds no `break` or `continue`
                 leaves the function on every path that reaches a free in it, so
                 it carries none past itself.  THE ENUM CLAUSE: a view of a USER
                 struct-enum value is a record view too — the tag byte at 0, read
                 through the address as one byte (0, no variant, for the null
                 record), and the variant's fields behind it at the offsets the
                 parser resolved for the arm that reads them.  The exclusion of
                 enum payloads is (R-Scalar)'s: a hoisted scalar is keyed by (type,
                 offset), and two variants put different fields at one offset.  The
                 synthetic `__nullable<S>` stays out: its absence is a discriminant,
                 not a null record.  THE TUPLE CLAUSE: a record carried as a VALUE
                 (R-ValueRecord) is read out of a store record — `return
                 v[i]?` of a value-returning function — and written into one — a
                 copy from a value local or a forward — through one address taken
                 where the copy starts: the record evaluated once, its address and
                 lock state once, then one load or store per field of a kind the
                 address serves (a `boolean` keeps its own accessor, to the same
                 bytes).  No block proof is needed: the copy's parts are tuple
                 elements or loads, so nothing between the address and its last
                 use grows, moves or frees a store.  A view part declines the
                 write (its append may grow the store), and a view whose block
                 already holds an address reads and writes through that one.
                 THE ELEMENT CLAUSE: a whole value record copied into an element
                 `P[i]` of a vector at a pure path derives the element where it
                 writes it — one header read, the in-range test, the element's
                 reference and its address both from the record and the index —
                 and an index out of range takes the element read itself, so its
                 raise and the null it answers are that read's.  Pre-evaluation
                 asks the same question and leaves the element read in place.
```

**In words.** The drawing library's crossing loop (`pg_cur = pg_table[i]?`,
then six field reads of `pg_cur` and three more inside `edge_x` per edge per row): each
read resolved the store — `stores.store(&db).get_int(db.rec, db.pos + off)` — where the
Rust reference's `let cur = table[i]` reads registers.  (R-View) hoists the HEADER of a
vector view; this is the same promise for a RECORD view, whose derivation is an address
rather than a header.  Sound for the reason (R-Base) is: nothing in the remainder can move
the record's bytes, and a freed record's read is excluded by order (the releases a block
ends with follow the last use).  Switch
`LOFT_NO_RECORD_PTR` (and `LOFT_NO_VECTOR_BASE`, one rule; `LOFT_NO_TEXT_FIELD` the text
clause alone, `vector::rec_text`, guard
`tests/scripts/a-text-field-of-a-held-element-reads-through-its-address.loft` — on
`arguments/parse`, whose option search compares each option's long name, 22.09 → 18.64 ms
native alone, −15.6 %);
falsifier `LOFT_HOIST_VERIFY=1` (`vector::rec_get` re-derives the address and re-reads
the store at every use); trace `LOFT_TRACE_RECPTR=1`.  In the C, the basic clause (a scalar
read or in-place write of a bound view, through inline sub-records), the last-use clause and
the parameter clause (`FnWriter::bind_param_ptrs`, a parameter used at least twice, as on
native — `build_vis` −12 % / −8.5 % instructions under GCC / Clang, `build_walls` −6.5 % /
−7.8 %): `FnWriter::bind_record_ptr` and `FnWriter::rec_ptr_access` over `loft_rec_ptr` / `loft_pa_*`,
the lock flag taken only where the block writes through the view.  An enum, byte, short or
4-byte field is read through the address by the decoder its store getter uses (`loft_dec_*`),
so the two reads cannot disagree; a value record copied into an inline sub-record of the view
is written at the address plus the sub-record's offset, and counts as a use of it; the
last-use clause is what binds a minted element, whose field writes precede the finish (`enum_match` −11 % under both compilers, `mesh_emit` −33 %
under Clang); trace `LOFT_TRACE_RECPTR=1` there too, each decline naming whether the bind
was a held element and the remainder read a text field.  The C's text clause
(`FnWriter::rec_ptr_text`, `loft_pa_text`): an address taken under the held-element clause —
the bind `p = v[i]`, a `for p in v` iterator's `{ i = i + 1; v[i] }` (the read is the block's
last operation, so the index after it is the one read), or the `?` discharge — reads a text
field as the string record one load at it, resolved in the element's store; `extra_use` enters
the verdict as on native, and the same `LOFT_NO_TEXT_FIELD` turns it off (`arguments/parse`
3.04× → 2.46× its twin under Clang, 2.08× → 2.02× under GCC).  The C's APART-CALL clause
(`apart_calls`, applied to the remainder before the verdict): a call to a loft function whose
every store-naming argument is proven apart from the view's store (`StoreFacts::distinct`) —
the view itself not among them, a scalar field read of any record passing a number — is
judged by its arguments alone, since a callee reaches only the stores its arguments name; a
release (`OpFreeRef`, `OpFreeRefIfDistinct`) of a store apart from the view's is dropped the
same way.  A view read while a helper appends to another collection keeps its address (bench
20's `op` beside `put(stack, sp, op.a)`: −5.5 % cycles under Clang).  A helper that grows the
view's own container disturbs it (`@FR-B-Disturb`, the view is a copy); one that grows a
SIBLING vector in the same store is not apart and declines.  Switch `LOFT_NO_APART_CALL=1`;
guard `loft-suite/rules/rewrites/R-RecPtr/a-view-keeps-its-address-across-a-helper-that-grows-another-store.loft`
(its sibling cell differs when every argument is taken as apart).  Sites: `hoist::record_view_ptr`,
`Output::bind_record_ptr`, `Output::rec_ptr_read` (the twin input),
`ops::vector_ops::emit_hoisted_scalar_or_default` and `FusedElementWriteEmitter`
(the read and the write), `Output::output_record_tuple` and
`Output::write_tuple_through_address` (the tuple clause), `Output::element_copy_dest` and
`OpCopyRecordEmitter::copy` (the element clause: one derivation of the reference and the
address, where a `vec_get_or_raise_runtime` reference and an address read out of it would be a
round trip — `map_set_hex` in `slope_path_with_undo` 200.9 → 189.6 µs native, −5.6 %, the hand-written form exactly;
switch `LOFT_NO_ELEMENT_ADDRESS`, guard
`tests/scripts/a-record-written-into-an-element-is-addressed-once.loft`), `vector::rec_ptr` / `rec_get` /
`rec_set`.  Cells `tests/scripts/157-record-ptr.loft` and
`loft-suite/rules/rewrites/R-RecPtr/a-value-record-is-copied-through-one-address.loft`, pins
`tests/record_ptr.rs`.  The `for e in v` loop
variable is a `Set(e, Iter…)` of the NULLABLE element type (its null ends the loop), so
the same gate admits it once the `Optional` is peeled — the loop body reads every field of
`e` through one address per iteration (`polygon_generic`'s first loop, `thin_line`; the
`forview` probe — `for e in v { t += e.a * 2 + e.b - (e.f as integer) }` over 100 000 records — 562–584 → 389–405 µs per pass, −31 %, the value hand-checked).  No lane row moved: the one such loop on the drawing bench (`polygon_generic`'s `for e in edges`) appends to `pg_table` and so declines by design.

*The base clause.*  A `for e in v` loop built a `DbRef` for its
element and then resolved the store a second time to turn that `DbRef` back into an address
— per element, in a loop that already held the address of element 0.  An explicit index binding (`e = v[i]?`)
is a JOIN — the element, or a discharge buffer in another store — and keeps `rec_ptr`.
Inside the in-range test the address is NOT NULL, and the emitted code says so
(`vector::held_elem_ptr`): a held base is null only for an absent vector, whose length is 0,
so `index < len` proves it real.  Every field read through the address tests it for the null
record; with the fact stated, those tests and the absent value they guard fold away for the
loop body — and with them the cost the null-aware float compare showed (`mesh_aabb` 28.3 →
17.0 µs, `entity_tick` −19 %).  Under `LOFT_HOIST_VERIFY=1` the fact is checked, not assumed:
an address built without its range test panics at the first empty or absent vector (cell w16).
Switch `LOFT_NO_BASE_RECPTR`; falsifier `LOFT_HOIST_VERIFY=1` (`rec_get`/`rec_set` compare
the address with a fresh `rec_ptr` at every use — a sabotaged `index + 1` panics there, and
answers `0 0 162 135 243` for `0 -7 155 135 250` without it).  Cells
`tests/scripts/158-iteration-base.loft`, pins `tests/iteration_base.rs`.  Sites:
`hoist::iteration_head`, `Output::held_iteration_base`, `Output::bind_record_ptr`, the
`BIND_RECPTR_BASE` rule in `scripts/emission_audit.py`.

*The path clause.*  Only a DIRECT field of a view counted as a
fusable access, so a loop over records of records — `for v in m.verts { … v.pos.x … }` —
bound no address at all, and each of its reads rebuilt a `DbRef` with two offset additions
and resolved the store (`mesh_aabb`: twelve per vertex, 9.2× the Rust reference).  **Emitter-local by design:** the fold
is sound for an ADDRESS, which loads the bytes where they are each time.  Done in the
parser it would turn `v.pos.x` into `OpGetFloat(v, 8)`, a `(R-Scalar)` candidate typed
`(Vertex, 8)` — and a write through a sub-record view (`p = v.pos; p.x = …`) is typed
`(V3, 0)`, which never evicts that key: a stale hoisted value, silently (the cell n4 is
that program).  The falsifier had a hole the sabotage found: `rec_get`'s own check re-reads
the store at the offset it is given, so an offset summed wrongly (`n1` answering
`0 57 0 15` for `5 21 15 15`) passed `LOFT_HOIST_VERIFY=1` untouched; the checking form of
a nested read now walks the path the unrewritten way and compares
(`vector::path_read_verify`), and the same sabotage panics naming both values.  Switch
`LOFT_NO_NESTED_FIELD`.  Cells `tests/scripts/158-nested-field.loft`, pins
`tests/nested_field.rs`.  Sites: `hoist::view_field`, `hoist::record_view_ptr` (the fusable
use), `ops::vector_ops::emit_hoisted_scalar_or_default` and `FusedElementWriteEmitter`,
`vector::path_read_verify`.

*The mint clause.*  An address is promised for the whole
remainder of a block, and a minted element never got one: its remainder holds the NEXT
append, which grows a store (`_elm_N`: *"the remainder may grow a store"*).  So every field
of an appended record resolved the store again — a store lookup, a record-validity read and
two bounds checks per field, 143 instructions for a three-field record against the Rust
reference's 18, even through a push header that had just produced the slot.  The element
needs the address only while it is filled.  The window is judged
by the verdict a remainder gets (`hoist::view_extent_verdict`, one definition for both
extents): a text set, a nested mint, a builder that appends and a delivery copy each
decline it; a field value that names the container runs BEFORE the mint (loft#1548) and so
leaves the window clean; an element handed to its builder as the return buffer has no write
left for the caller to serve.  Any mint form qualifies — a keyed collection's claimed
record is one `DbRef` too, and its finish files it by the key just written.  The shared
verdict also stopped reading an in-place set of a kind the address does not serve
(`OpSetBoolean`, the narrow integers) as a REBIND of the view: it is a fixed-width write to
the same bytes, and counting it had declined every record with such a field.  Switch
`LOFT_NO_MINT_WINDOW`.  Cells `tests/scripts/158-mint-window.loft`, pins
`tests/mint_window.rs`.  Sites: `hoist::mint_window`, `hoist::view_extent_verdict`,
`Output::bind_record_ptr`, `Output::close_ptr_windows_before`.

*The order clause.*  The free-before-use question was asked per
top-level STATEMENT of the extent, and a lookup loop's whole body is one statement — so
`for c in m.chunks { if c.cx == cx && … { return c.hexes[i]?.h } }`, where the `return`
releases the `?` discharge buffer after the last read of `c`, read as *"frees and uses in
one statement"* and `c` held no address (*"the remainder frees a record before a use of the
view"*).  It is the shape of every find-and-answer helper.  Asked in execution order it is
no free before a use at all.  A `break` or `continue` keeps running this function, so a block holding
one carries its frees on; and a loop variable's extent is ONE pass — it is rebound, and its
address re-derived, at the top of the next — which is why a returning block that also holds
a `break` still leaves `c` its address (cell q9: the prediction said decline, the rule and
the values said otherwise, and the rule was right).  **No program can make this clause
answer wrong**: the only frees that reach it are discharge-buffer frees, which the scope
pass places after the last use on every path, so a free-before-use inside an extent is
what a scope-pass defect would produce, not what a test can write — three cells written to
decline through it declined EARLIER, as a store growth (the literal that mints their
record local).  The walk is therefore falsified where it lives, over synthetic IR
(`hoist::free_order_tests`, five tests): with a returning block made to drop its frees even
when it holds a `break`, and a loop body's second pass removed, exactly the two tests that
state those facts fail.  No switch of its own — it refines `(R-RecPtr)`'s admission, which
`LOFT_NO_RECORD_PTR` turns off whole.  Cells `tests/scripts/158-leaving-free.loft`, pins
`tests/leaving_free.rs`.  Sites: `hoist::free_before_use`, `hoist::free_before_use_by`,
`hoist::view_extent_verdict`.

*The enum clause.*  `hoist::plain_record_type` answers `None` for
every enum, and its reason — *"their payload offsets are a layout question this key does not
model"* — is `(R-Scalar)`'s: a hoisted scalar is keyed by (type, offset), and two variants
put different fields at one offset.  But the predicate was read by every rewrite, so a
`vector<Edit>` got no push header on append and no address in the `match` that walks it:
each element paid `record_new` and `record_finish` (~420 of 969 instructions per edit), and
each arm re-read the TAG and then its fields through the store.  Neither question needs a
layout: the literal's lowering writes the tag and the variant's fields at explicit offsets,
and the parser resolves each arm's reads behind that arm's own tag test.  A minted element's
WINDOW (the mint clause) therefore asks only that the element be a record — a struct-enum
element's variable is typed by a placeholder record, not by the enum — and the iteration
head is seen through the `OpGetField(element, 0, _)` a struct-enum element is bound behind.  The tag's answer
for the null record is falsified by the ORACLE, not the checking form — flipped to the first
variant, a view bound past the end matches it and the cell answers `null 0` for `120 2`
under `LOFT_HOIST_VERIFY=1` as without it, since that form compares an address with a fresh
derivation and has nothing to compare an absent answer with.  The slot's zero is not
falsifiable by a program (an unwritten tail is bytes no arm reads, and a release walks a
slot by its tag); it is kept as the prefill it replaces.  Switch `LOFT_NO_ENUM_RECORD`.
Cells `tests/scripts/158-enum-record.loft`, pins `tests/enum_record.rs`.  Sites:
`Stores::is_struct_enum`, `hoist::mint_push_qualifies`, `hoist::struct_enum_view`,
`hoist::TAG_GETTER`, `hoist::iteration_head` (the wrapper), `hoist::mint_window`, the
registry's `NewRecordEmitter`, `Output::write_elem_first_mint`.

**The held-element clause (C).**  A record bound from an element of a vector held for the loop
— `p = v[i]`, its `?` discharge, or its `!` discharge — takes its address from the held base on
a hit (`loft_vh_addr`, or `loft_vh_at_addr` under `(R-Base)`'s counter clause), and the store
lookup only on a miss, where `?` minted a default record and `!` has halted; the two are the same
address, which `LOFT_VERIFY` checks.  The `!` form's halting statement reads the element and
writes nothing, so the block answers the element the read bound.  Without it clang reloaded the store table on every round after the miss
branch could have grown it.  Switch `LOFT_NO_RECPTR_HELD`.  Site: `FnWriter::held_element_bind`.
Guards `tests/scripts/an-element-at-a-range-counter-is-read-in-range.loft` (r7, r8) and
`loft-suite` `R-RecPtr/a-record-taken-by-index-with-bang-is-addressed-off-its-base.loft`.

### A stdlib one-op wrapper is its op

```
  (R-Wrapper)    a call to a STDLIB function whose whole body is one native op over
                 its own parameters and constants, with leaf arguments (a variable —
                 a reference variable too — or a literal) or a PURE VECTOR PATH
                 (constant field projections over a variable), no text operand or
                 result, and an op that answers the wrapper's kind of value, IS that
                 op with the arguments in the operand positions: decided and applied
                 in the scope pass, so both backends run it.  A USER function's call
                 is observable — the live tier may flip it to the interpreter, and its
                 frame is on the shadow call stack — and stays a call.
```

**In words.** @PLN157 § V-o.  The wrapper's body IS the op, so for a frameless, unflippable
stdlib method the op is the call; `len(d)` after a view binding then reads the header.  Leaf
arguments, because the op may name a parameter twice or in another order, and a leaf reads the
same however often and in whatever order it is read — a pure vector path too, side-effect free,
and as the op's operand it is what a held header serves.  The same kind of answer, because the
code generator reads the call's type.  The pass runs LAST in the scope pass, so the rewrites
before it see the call; the analyses after it that recognise a length or a clear by name read
both spellings (`opt::range`, `lower::hand_over`'s rotate clause, `lower::apart_vector`, the
C's transient length, the lost-write lint's length set).  On the interpreter the call goes: a
loop adding `len(v)` runs 921 → 479 instructions a pass.  Switch `LOFT_NO_WRAPPER_INLINE`
(both backends); trace `LOFT_TRACE_WRAPPER`; cells
`tests/scripts/a-stdlib-one-op-wrapper-is-its-op.loft`, pin `tests/wrapper_op.rs`.  Sites:
`ir_shape::one_op_wrapper`, `wrapper_inline::rewrite`.  The admission test is asked at every call, never cached
per function: it reads a few fields and allocates nothing, where a per-function cache
allocated in every function.

### A callee's invariant inputs cross the call

```
  (R-Inputs)     a callee admitted by (R-Callee), of a parameter p it never
                 rebinds, has INVARIANT INPUTS: for a plain-struct p, the scalar
                 fields p.f its own write set does not reach and the vector paths
                 p.g it views (R-View) or indexes (R-Header); for a vector p, its
                 own header when it indexes p (g empty).  A caller loop that holds,
                 for the argument a it passes for p — a leaf variable c, or a path of
                 INLINE sub-records over c, for a scalar input; a pure path (R-Header)
                 for a header input — the value of (c, f) under (R-Scalar), keyed on
                 the root and the field's SUMMED offset for a path and stale after a
                 write at the root's type and that offset or at any sub-record's type
                 and the offset within it, and the header of a.g under (R-Header) —
                 EVERY input of the callee — calls the callee's TWIN: the same body
                 emitted with those values as extra parameters, read in place of
                 the record — the caller's holders handed in (R-State: a path held
                 by a push header hands in that header, current at the call).  A
                 call missing any input keeps the plain form; the twin exists
                 beside the original, never instead of it.  A write into a SCALAR
                 vector element — a base value or a narrow integer — reaches no
                 record field, so it stales no held scalar.  A twin that runs no
                 loop, and calls nothing that runs one but a `for i in 0..k` with a
                 literal k of at most 16, is emitted `#[inline(always)]`: folding
                 into its hoisting caller is its worth.
```

**In words.** @PLN157 § V-p.  The pixel methods read `self.width` / `self.height`
and view `self.data` per call — single reads, so (R-Scalar) cannot hoist them
inside the callee, and the caller's hoisted values do not cross the call.  Handing
them over is sound for exactly the reason each was hoisted: the caller's loop proved
them invariant across the call (its write set includes what the callee writes), and
the callee's own write set proves it does not write them either.  Switch
`LOFT_NO_CALLEE_INPUTS`; falsifier `LOFT_HOIST_VERIFY=1`, which inside the twin
re-reads every input against the record.  Sites: `hoist::callee_inputs`,
`hoist::hoistable` (the mapping through the argument), the twin's emission in
`Output::output_function`, the twin call in `Output::user_fn_call_body` and in the
return-buffer delivery site of `dispatch.rs`.
**The path-argument half** (@PLN157 § V-ac): a header input is keyed on the
ARGUMENT's pure path, so `brush_sample(br.img, …)` over `img: const vector<integer>`
takes the header of `(br, img)` the loop already holds, and `rd(h.cv, i)` over
`c.data` takes `(h, cv, data)`; the callee's path is re-spelled over the argument by
`hoist::substitute_path` (a walk of its own — `map_nodes` descends into the
replacement, whose variable numbers are the caller's), the key by
`hoist::input_header_at`, the ONE definition both the loop's candidate and the twin
call ask.  A scalar input still needs a leaf variable — its key carries a variable,
not a path.  A return-buffer writer (R-Callee's second half) is admitted like any
other: its write set is its buffer's type whole, which no parameter's field shares.
**The address half** ((R-RecPtr)): a scalar input the caller holds no VALUE
for — the record changes per iteration — but whose record ADDRESS the caller's block holds
is read through that address at the call (`Output::rec_ptr_read`), so `edge_x(pg_cur, y)`
takes its twin with three loads for arguments where the plain call read three store
resolutions inside; and handing `r` to such a twin counts as a use of `r`'s address for
(R-RecPtr)'s admission.
**The base half** ((R-Base)'s twin clause): a header input alone left the
twin resolving the store per element — `composite`'s `get_pixel`/`set_pixel` twins ran
`get_elem_hoisted` through `allocations[k].ptr` on every pixel, and LLVM cannot hoist that
load (the pointer is loaded from memory the twin's own writes may alias; LTO and a
`noalias` ABI were both measured as no gain).  So the twin's signature carries `__ib_k:
*const u8` after its headers, `twin_call_inputs` passes the loop's `__vb_N` or
`vector::vec_base(&hdr, …)` at the call, `push_twin_frames` binds each base under the
header's key, and `bind_view_header` shares a held base with the view it binds
(`__vb_N = __ib_k`), so `ops::vector_ops`' fused read and write take `get_elem_at` /
`vec_set_at` through the base exactly as inside a growth-free loop.  Switch
`LOFT_NO_TWIN_BASE`; falsifier `LOFT_HOIST_VERIFY=1` (the base re-derived at every use);
cells `tests/scripts/157-twin-base.loft`, pins `tests/twin_base.rs`.

### A push keeps its own header current

```
  (R-Push)       in a loop whose store writes are (R-InPlace) sets and pushes of a
                 fusable scalar kind to pure paths, a pushed path P keeps a PUSH
                 header — (R-Header)'s triple plus the record's capacity — that the
                 push itself keeps current: a push that fits is a bounds test, one
                 store and a length bump written to the header AND the record; a
                 growth step is the runtime's own append followed by a fresh header
                 (R-Refresh).  Every read of P in the loop serves from that header
                 (R-State).  The push is a MOVER, admitted beside other holders under
                 (R-Alias); the OpPreAllocVector the parser emits before a push to a
                 local claims a record only for an absent vector, never moves one,
                 and is emitted as nothing under a held push header.
                 SOLE-GROWTH CLAUSE: where the loop's ONE store growth is the pushes
                 of its one pushed path P — no other push, no mint, no reservation of
                 another root, no text set, no rebound mover — the header also holds
                 the ADDRESS of P's record, and a push that fits stores the element
                 and the length at that address without resolving the store.  Only
                 P's own growth step can move the store's memory, and that step
                 derives the whole header again (R-Refresh), the address included.
```

**In words.** @PLN157 § V-q.  A growth moves the pushed vector's RECORD and nothing else
— the container record, every other vector's record and every scalar keep their numbers —
so the only holder a push can invalidate is one naming the SAME vector (R-Alias), and the
push's own is refreshed at the site, the record's length included (R-Refresh).  Switch
`LOFT_NO_PUSH_HOIST`; falsifier `LOFT_HOIST_VERIFY=1` (the push re-derives its header
before each fast-path store).  Sites: `hoist::FUSABLE_PUSHES`, `hoist::fused_push`,
`hoist::pre_alloc_path`, `Output::begin_vector_hoist`, the registry's `HoistedPushEmitter`
and `PreAllocEmitter`, `Stores::push_hoisted`.  The fusable kinds are `i64`, `f32`, `f64`, the
`i32` (`OpPushInt4`, the integer null kept as `i32::MIN`), the CHARACTER (`OpPushCharacter`,
the code point as `u32`) and the non-null BYTE (`vector<u8>` / `vector<i8>`, `OpPushByte`; a
nullable byte is not fusable — it keeps `OpSetByteNullable` and the general path,
`fusable_scalar_vector`), whose element is the encoded byte
`Store::byte_raw(min, val)` — the one encoding `OpSetByte` writes, so the header's raw store,
its growth step and the unfused path agree; `hoist::push_operands` is where every site reads a
push's value, so none can take the unencoded one.  A byte loop's one-value slice fill is not
admitted (it would write the value unencoded); its reserve and window are.  The BOOLEAN and
ENUM pushes (`OpPushBoolean`, `OpPushEnum`) are the byte kind at bias 0 — their templates are
`append_byte_min(r, 0, v)` — and `Store::byte_raw(0, v)` is `v` for every value a native `u8`
holds, the enum null 255 included, so their element is the value itself, spelled `as u8`
because a boolean's native value is a `bool` (`hoist::push_value_cast`); being unbiased, their
one-value slice fill IS admitted, and a `true`, `false` or enum literal is a simple invariant
for it.  Cells: `loft-suite/attic/scripts/a-boolean-and-enum-push-hold-a-header.loft`.
Its clause on the parser's `OpPreAllocVector` is one fact with
`(R-FirstClaim)`, which the interpreter's generator applies where no header is held.

**The sole-growth clause, in words.**  A push header without an address resolves the store
twice per push, for the slot and for the length, because a growth of ANY vector in the same
store may move the store's memory (the reason the C's `loft_ph` holds no pointer).  When the
loop grows nothing but this one path, nothing but this path's growth step can move it, and that
step re-derives the header.  crypto's `b64_decode` (`vals += [v]` in a loop with `continue`s
and `return null` exits, which the counted loop's window does not take) compiles to the loop a
hand-written address gives, instruction for instruction.  The conditions are read off the hoist
verdict (`LoopHoist::sole_push`): one pushed path, no mint, no dropped mover, no text growth,
and the movers exactly that path's root.  The last is conservative: it also refuses a
reservation of another root, which no admitted loop was found to contain.  Sites:
`loft_ph_putb*`, `loft_phb_same` under `LOFT_VERIFY`; native's push header holds no address.
Switch `LOFT_NO_PUSH_BASE=1`.  Cells
`tests/scripts/a-loop-whose-one-growth-is-its-push-writes-through-the-record.loft` (p8 and p9
are the declines; falsified by a growth step that keeps the old address and by admitting a push
beside a mint).  Sites: `hoist::LoopHoist::sole_push`, `FnWriter::hold_pushes` and
`FnWriter::pushed_mint` (`src/c/body.rs`).

### A minted element is a record no holder can name

```
  (R-Mint)       in a loop admitted under (R-InPlace), the record MINT group over a
                 plain vector P — OpPreAllocVector(P) · e = OpNewRecord(P) · writes
                 into e · OpFinishRecord(P, e) — is a MOVER like a push, admitted
                 beside other holders under (R-Alias); P itself earns no holder.  P
                 has two spellings and both are this one notion: a BARE variable that
                 types as a plain vector (OpNewRecord(v, vector_tp, MAX)), and a vector
                 FIELD of a plain record (OpNewRecord(R, parent_tp, fld)) — R a pure
                 path to a variable that types as a plain struct, parent_tp a plain
                 struct, fld a plain vector no sibling collection shares — whose key is
                 R's path extended by the field's position: the key a read of R.fld
                 (OpGetField(R, pos, tp)) already has, so the append and the reads
                 share ONE holder (R-State).  A write
                 whose target is the FRESH variable e — the literal element's
                 in-place sets, and § V-d's OpCopyRecord delivery of a builder's
                 result into e (its source-free included) — contributes nothing to
                 (R-Scalar)'s write set: a record minted inside the body cannot be
                 named by a variable whose getter the prelude already ran.  The
                 same op names over a KEYED collection are a keyed insert — a mover
                 of OTHER records — and stay blocking: admission asks the TYPE,
                 never the op shape.  A mover whose ROOT the body REBINDS takes no
                 holder (a holder describes what the root named on the way in);
                 it declines the loop unless every rebind is alias-free — a null,
                 or the projection OpGetField(b, …) of a buffer var b the EMITTER
                 owns the mint of (a § V-al loop buffer, a § V-z element-first
                 witness), which names a fresh store's root or a fresh element's
                 field slot that no kept header can describe.  Such a mover's ops
                 keep their templates, and the
                 loop is not growth-free.  The same clause admits OpDatabase(b, …)
                 on such a b (a fresh store, a length reset of its own, or nothing
                 at all) and the § V-z paired copy into the element's field slot
                 (emitted as nothing) as statements that move no held record.
                 THE TEXT CLAUSE: the first text written into the fresh e
                 (OpSetText(e, …) inside the group) is a claim in the store the mint
                 itself claims in, so it moves nothing the admitted mint cannot, and
                 the mint's aliasing decision covers it; a text written into any other
                 record stays blocking.  The address of a TEXT local (OpCreateStack(t),
                 a `&text` hand-off) writes nothing either: on `--native` a text local
                 is a Rust String outside every store.
```

**In words.** @PLN157 § V-s.  Before it, `OpNewRecord`/`OpFinishRecord` were
unclassified writers, so a loop appending a record element hoisted NOTHING — `smooth`'s
hot line reads eight loop-invariant parameter fields per sample, none lifted.  The fresh
window is tracked in the same preorder the write-set walk uses (`e` marked at its
`Set(e, OpNewRecord)`, cleared by any other assignment and by the group's own
`OpFinishRecord`), which is execution order for the straight-line group the parser emits
— the only producer of these ops.  Freshness over-applied is the falsified failure:
the sabotage turns the write-through-parameter and write-through-alias cells red and
`LOFT_HOIST_VERIFY=1` panics naming the stale scalar.  Switch `LOFT_NO_MINT_HOIST`;
falsifier `LOFT_HOIST_VERIFY=1`.  Sites: `hoist::mint_path`,
`hoist::blocks_header_hoist`, `hoist::body_writes`, the mint arm in `hoist::hoistable`.
*The text clause:* a loop building a vector of records with text fields while reading another
vector (`toks += [Pos { word: arg }]` in arguments' `classify`) declined on the element's text
write.  Switch `LOFT_NO_FRESH_TEXT_SET` (both halves); falsifiers `LOFT_HOIST_VERIFY=1` and
`LOFT_POISON=1`.  Sites `hoist::fresh_text_set`, `hoist::text_stack_ref`; cells
`tests/scripts/157-a-fresh-element-text-keeps-the-loop-hold.loft`, pins
`tests/fresh_text_hold.rs`.
*The rebound clause:* the drawing library's `fronds` declares its point and width
vectors per pass of the side loop, and every rebound mover declined the WHOLE loop — so
neither the side loop nor the `for i` around it hoisted anything (the `for i` was declined a
second way, by its per-pass `fd_sides` loop buffer's `OpDatabase`).  A rebind from the
emitter's own buffer is the one rebind that cannot alias a held vector, so it costs the mover
its holder and nothing else.  Falsified on the alias the clause refuses: a mover rebound to a
VIEW of a held vector (`w = &big; w += [...]` beside `len(big)`) must still decline the loop,
or the hoisted length answers the pre-push count (`tests/scripts/157-group-push.loft` g7).
Switch `LOFT_NO_REBOUND_MOVER`; trace `LOFT_TRACE_HOIST_DECLINE=1` names the first statement
that declines a loop.  *The own-buffer mint:* the guarded mint of the frame's own
hidden return buffer (`OpDatabase(__retbuf)`, which runs only where the caller offered no
record and then claims a fresh store) moves nothing a header describes, so a lookup loop
that returns `v[i]?` keeps its holders (`map_get_hex`, the `own_retbuf_mint` arm).  Sites: `hoist::HoistOwned`, `hoist::rebinds_alias_free`, the
`buffer_alloc`/`elided_copy` arms in `hoist::blocks_header_hoist`, the rebound arm in
`hoist::hoistable`, `Output::hoist_owned`.  *The same clause reaches `(R-Scalar)`'s write set
(the same day):* the loop the clause admitted still hoisted no scalar, because the write-set
walk answered "untyped" at the very statements the admission let through — the loop buffer's
`OpDatabase`, the `(R-LoopRecord)` local's mint, and the element-first copy into a fresh
element's field.  Each is now typed: a vector buffer's mint writes no record a hoisted scalar
can name, a loop record's mint is a write of its whole TYPE (evicting scalars hoisted off that
type — the type-keyed conservatism `(R-Scalar)` already has), and a copy into a fresh
element's field is `(R-Mint)`'s own exemption.  `fronds`' outer loop then reads its `sp`
parameter's twelve fields once per activation: 69.8 → 64.9 µs per call (`tests/scripts/
157-group-push.loft` g11, g12; trace `LOFT_TRACE_HOIST_DECLINE=1` now also names the node
that left a write set untyped).  Sites: the owned arms in `hoist::body_writes`.
*The field clause (@PLN158 R1):* every builder a consumer writes appends to a
vector that is a FIELD — `m.verts += […]`, `sc.ops += […]`, `world.items += […]` — and that
append names the PARENT record and a field number, so the gate, which asked whether the
operand typed as a vector, never admitted it: the loop held no header, and every element
paid `record_new` and `record_finish`, each a walk of the type table (`mesh_emit`, the
portal's worst row: ~1,500 of 2,314 instructions per vertex).  For a plain, unlinked vector
field those two calls ARE `vector_append` and `vector_finish` on the field's `DbRef` — the
calls the push header wraps — so the clause changes the gate and the operand the emitters
write, and nothing in the runtime.  The schema is asked (`Stores::plain_vector_field`): an
`array` member of a linked group and every keyed kind keep the general append, a struct-enum
variant's field and a nullable element's payload form no plain parent.  Two things the
matrix found: the § V-z element-first early mint looked its header up by the bare-variable
key, so a field-form element would have been minted by its template and finished through
the header — `0` elements for `20`, silently; both halves now resolve the holder through
`hoist::mint_target`.  And a NULL root handed to a parameter (`fill(h.ms[5], 3)`) is a
dropped append on the general path, where the header's finish indexed store 65535:
`Stores::push_record_finish` returns on an absent owner, as `vector_finish` does.  A field-form group
OUTSIDE a held header keeps its templates.  Switch `LOFT_NO_FIELD_MINT`; falsifier
`LOFT_HOIST_VERIFY=1`.  Cells `tests/scripts/158-field-mint.loft`, pins
`tests/field_mint.rs`.  Sites: `hoist::mint_target`, `Stores::plain_vector_field`, the
registry's `NewRecordEmitter` and `FinishRecordEmitter`, `Output::write_elem_first_mint`,
`Stores::push_record_finish`.

### A record append emits through its push header

```
  (R-PushRec)    a mint group admitted under (R-Mint) whose element type is a plain
                 STRUCT owning no heap, on a path that holds a PUSH header, emits
                 through it: the fresh element e is the header's next slot — a
                 bounds test against the capacity, no record_new dispatch and no
                 default prefill — the group's writes fill e as before (the IR's
                 literal lowering writes every field explicitly, omitted fields'
                 declared defaults and null sentinels included, and a declined
                 delivery lands as a whole-record OpCopyRecord), and the
                 OpFinishRecord is the length bump written to the header AND the
                 record — the one visibility step, exactly where record_finish's
                 vector_finish was.  A growth step is the runtime's own append
                 followed by a fresh header (R-Refresh), taken BEFORE the element's
                 writes so they land in the moved record.  Admission asks the TYPE:
                 the element must be a plain struct — a __nullable element's
                 discriminant is not a field the literal writes.  An element that
                 OWNS heap (text, a nested collection) takes the header too, its
                 slot ZEROED at the mint (push_record_hoisted_zero): the zero is the
                 whole of what the prefill did for its handles, and a raw slot's
                 stale handle is exactly what a reused buffer's slot carries.  The
                 § V-z element minted at its temp's declaration emits through the
                 same header when the container holds one.  THE ENUM CLAUSE: a USER
                 struct-enum element qualifies as a plain struct does — its literal
                 writes its own tag (OpSetEnum(e, 0, variant)) beside the variant's
                 fields — with its slot always zeroed, a narrower variant leaving a
                 wider one's tail unwritten.  THE APART-CALL CLAUSE: a loop the
                 (R-InPlace) gate declines — it calls a writer — still holds the
                 header for the ONE path P it mints into when nothing else in the
                 body can reach P: every variable it names whose type can hold an
                 element of P is FRESH this pass (an element minted on P, a placed
                 record, a pooled call buffer re-established by its pool statement,
                 the result of a call handed a fresh buffer as its return buffer, a
                 field view into a fresh record), P itself appears only as the
                 first operand of its own mint group or as the host a placement
                 claims beside, and the body runs no CallRef, Parallel or Yield.  A
                 claim anywhere in P's store moves no record number, length or
                 capacity, and a record is reached only through a value that names
                 it.  Under the clause the loop holds no other header, base or
                 scalar, and takes no reservation: the header grows by doubling,
                 since the trip count may be read from input.
  (R-FieldAppend)  a mint group over a vector FIELD of a struct that no push header
                 holds — a straight-line `r.f += [x]`, outside any loop (R-PushRec)
                 admits — whose parent type is a STRUCT and whose field is a plain
                 vector no sibling collection shares, is emitted as the field's own
                 append: OpNewRecord is `field_vector_append` at the field's offset
                 with the element's size (prefilled with the element's defaults
                 unless (R-CompleteWrite) covers the group), OpFinishRecord the
                 field's length bump.  The admission is exactly the test
                 `record_new`'s plain-field path makes on every call, made once by
                 the emitter, so the slot claimed, its prefill and the finish are
                 the ones the runtime would have produced — a null parent's
                 no-op, a locked store's refusal and a growth step included.  A
                 keyed collection, a linked group member and a `__nullable`
                 parent are not plain vector fields and keep the templates.
                 Native; the interpreter's own plain-field path is the oracle.
                 Switch `LOFT_NO_FIELD_APPEND` (and the runtime's own
                 `LOFT_NO_PLAIN_FIELD_APPEND`).  THE BARE CLAUSE: a mint group over
                 a BARE vector (`v += [x]`, `OpNewRecord(v, tp, MAX)`) that no push
                 header holds — in a loop whose header hoist declines, beside a
                 destination call (R-Destination), outside a group —
                 whose `tp` is a plain vector is emitted as the vector's own
                 append: OpNewRecord is `vector_record_append` with the element's
                 size, OpFinishRecord `vector_finish`.  The admission is the test
                 `record_new` and `record_finish` make first on every call, so the
                 slot, the growth step, an absent vector's no-op and a locked
                 store's refusal are the runtime's.  The prefill is the template's
                 (none where (R-CompleteWrite) covers the group): one zero fill of
                 the slot where the element's default is all zero bytes — the
                 store's own `zero_default`, under which an enum's default is its
                 zero tag and the bytes past it are read by no variant — else the
                 element's default walk.  A keyed collection keeps the templates.
                 Switch `LOFT_NO_BARE_APPEND`.
```

**In words.** @PLN157 § V-t.  Before it, an admitted mint still paid per element a
`record_new` dispatch, a `set_default_value` type walk over fields the group was about to
write, a `zero_range` and a `record_finish` dispatch — ~30 % of `smooth`'s row after every
other unit.  The prefill is redundant exactly where the write set is complete, and the IR
makes it complete: a partial literal (`P3 { a: x }`) emits explicit writes for the omitted
declared default, the omitted zero AND the omitted null sentinel, at the caller and in a
retbuf-delivered builder alike — the cells pin this from both sides.  The skipped refresh
is the falsified failure: the sabotage empties every growth cell (`c1 100 0 25 9801 2475`
→ `0 0 0 0 0`, the elements landing in the dead pre-growth record) and
`LOFT_HOIST_VERIFY=1` panics naming the stale header.  Switch `LOFT_NO_RECORD_PUSH`;
falsifier `LOFT_HOIST_VERIFY=1` (the header re-derived and compared at the slot and at
the finish).  Sites: `hoist::mint_push_qualifies`, the mint arm in `hoist::hoistable`,
`Output::begin_vector_hoist`, `Output::active_mint_push`, the registry's
`NewRecordEmitter`, `FinishRecordEmitter` and `PreAllocEmitter`,
`Stores::push_record_hoisted`, `Stores::push_record_finish`.
*The heap clause:* `fronds`' element is `Frond { fpts, fwid }`, two vector
handles, so every one of its 1 272 mints per call paid the dispatch and a `set_default_value`
walk whose whole effect was two zero words.  Falsified by sabotage: `push_record_hoisted_zero`
made to skip its `zero_range` turns the reused-buffer cell red on `--native` under
`LOFT_POISON_CLAIM=1` — the slot's poisoned handle is read as the element's `xs` vector, a
store guard panic naming the poisoned record — while a plain run can stay green on stale
bytes that happen to read as an empty handle, which is why that falsifier and not the plain
run guards the clause.  Switch
`LOFT_NO_HEAP_RECORD_PUSH`; cells `tests/scripts/157-group-push.loft` g2, g3, g8–g10; pins
`tests/group_push.rs`.  Sites: `hoist::mint_push_qualifies` (`heap`), `NewRecordEmitter`,
`Output::write_elem_first_mint`, `Stores::push_record_hoisted_zero`.
*The bare clause:* cbor's `read_value` appends each decoded child to `items` or `entries` in
a loop whose call claims in the vector's store (the child's pooled buffer, its own vectors
and texts); where no header holds the vector (the apart-call clause below declines, or is
switched off) every element paid `record_new`'s dispatch,
the default walk and `record_finish`'s — about 380 instructions where the append itself is
a slot and a length bump: `cbor/decode` 8.03 → 6.43 ms (−20 %), hashes equal.  The prefill
is unobservable in every shape the clause reaches today (a literal writes each field, an
appended copy is fresh, a destination twin writes the whole value — a skipped zero fill
stays green even under `LOFT_POISON_CLAIM=1`), so the falsified edge is the admission: a
`sorted` collection admitted as a plain vector lands each record at the end, `b7 5001234`
where 5043210 is due.  Cells
`tests/scripts/a-plain-vector-append-without-a-header-lands-in-its-slot.loft`, pins
`tests/field_append.rs`.  Sites: the `bare_append` arms of `NewRecordEmitter` and
`FinishRecordEmitter`, `Stores::vector_record_append`, `Stores::zero_default`.
*The apart-call clause:* the same decoder loops held no header at all, because the gate asks
whether the body's writes move NOTHING a holder describes, and a recursive call that builds a
tree in the vector's own store fails that for every holder at once.  A record-push header
needs less: its record number, length and capacity change only through an op that names the
vector's owner slot or record, so a body whose every value that could hold an element is
fresh this pass cannot reach them, whatever its calls claim.  The test is by TYPE as well as
by identity, because two parameters can name one vector — `fill(x, x)` hands the writing
call the very vector the loop builds (cell a5): refusing only the vector itself keeps a header
there, and each finish writes its stale length over the call's own appends, *a5 alias 7 12345*
where 9 elements are due.  `cbor/decode` 6.57 → 5.15 ms hand-priced,
hashes equal; the held window with the length written at the loop's end priced 4.73 ms and
is not built.  No up-front reservation: `arg` is read from the bytes, and reserving it would
turn a hostile header into one huge claim where the plain loop fails at its first child.
Switch `LOFT_NO_APART_MINT`; falsifier `LOFT_HOIST_VERIFY=1`.  Cells
`tests/scripts/a-vector-built-across-a-writing-call-keeps-its-elements.loft`, pins
`tests/apart_mint.rs`.  Sites: `hoist::apart_mint`, `hoist::apart_fresh`,
`hoist::apart_mentions_ok`, `hoist::type_reaches`, `hoist::placed_pool_of`,
`Output::mint_reserve` (its `apart_mint_paths` skip).

### An integer operator whose result provably fits emits the plain operator

```
  (R-Range)      an integer `+`, `-`, `*`, negation, `/` or `%` whose RESULT lies in a
                 range the emitter can prove — a literal by its value; `a & lit` (a
                 non-negative literal) in `0 ..= lit` when `a` is NON-SENTINEL; `&`
                 and `|` over two non-negative ranges; `>> k` of a range; `+ - *` and
                 negation by interval arithmetic over ranged operands whose result
                 fits `(i64::MIN, i64::MAX]`; `/` and `%` by a ranged divisor whose
                 range excludes zero; a text's size and a vector's length in `0 ..=
                 u32::MAX` (the store's length word); a text byte in `0 ..= 255`; an
                 `if` merge as the union of its arms; a counted range's counters from
                 ranged ends; a LOCAL whose every assignment is ranged, never handed
                 out by reference and never a self-step; a ONE-EXPRESSION callee
                 evaluated over its arguments' facts, three calls deep at most —
                 emits the processor's operator (`wrapping_*`, bare `/` `%`): no
                 operation can fault, so the plain answer IS the checked template's.
                 A range implies non-sentinel: the sentinel is never inside one, and
                 a parameter or a record/element read is never ranged BY SHAPE
                 (@C80).  THE TYPE CLAUSE: a value whose STATIC TYPE is a fact carries
                 that type's range as a leaf — a non-nullable `Integer[lo, hi]` whose
                 range fills its width (`u8`, `i8`, `u16`, `i16`, every user-written
                 `limit(lo, hi)`), whether it is a parameter, a local the compiler
                 typed so, or a block the compiler typed so (the join `v[i] ?? 0`
                 over a `vector<u8>` is `integer(0, 255)`).  It is a fact because,
                 since loft#1593, every store, call and literal into such a slot is
                 refused unless provably in range, a `?? d` fallback lands in
                 range, and the one run-time arrival — the slot's own arithmetic
                 stepping past the range — answers the type's default, in range.
                 Three specs are NOT facts and stay unranged: the two full-integer
                 templates (the plain `integer` reports a range it does not hold),
                 and a spec that keeps a code back for null which an overflow WRITES
                 — a signed narrow alias whose range leaves a spare bottom code
                 (`limit(-100, 100) size(1)`; `i32` is the same shape and is the
                 template) — because the slot then holds the sentinel and a plain
                 add over it answers a number for null.  A nullable `τ?` and a `&`
                 link are not facts either.  The fallback is the checked template,
                 always right.
```

**The type clause, in words.** The @C129/@C120 discussion with the `cbor` library as
the consumer (`bench/portal/analysis/vector-build.md` § The cbor library).  The proof ranged by
SHAPE and never by TYPE, so the cbor decoder's `(bytes[p] ?? 0) * 256 + (bytes[p + 1] ?? 0)`
was emitted checked although the compiler itself typed both joins `integer(0, 255)`, and a
library that declared `major: integer limit(0, 7)` — @C120's own stated route, *"a library opts
in by declaring the bounded element types it already knows"* — got nothing for it.  Probed on
four shapes: every op checked.  The clause could not be built until the declaration WAS a fact
(loft#1593: a user `limit` accepted an out-of-range store and read a wrong in-range number —
a proof trusting it would have run plain on a value the type says cannot exist), so that fix
came first, and this clause reads `Parser::is_narrowing_int`'s complement: what the narrowing
rules make true, the range proof may assume.  One helper (`range::type_range`) at the two
homes a fact is read from — `range_vars` seeds every variable of such a type before its
fixpoint, and `range()`'s block leaf reads `Block::result` before the tail.  Switch `LOFT_NO_RANGE_ARITH` (one rule); falsifier `LOFT_HOIST_VERIFY=1`.  A boxed capture is read through its box and stays
checked (c7, measured, a refinement not a defect); a bare-variable `??` over a nullable
parameter lowers to an `if` whose then arm is the parameter and stays checked (c5).  Cells
`tests/scripts/157-range-arith.loft` c1–c8, pins `tests/range_arith.rs`.

**In words.**  @C120 declined the CLOSURE of the non-sentinel proof over
arithmetic — an overflow's null must propagate on both backends — and named the admissible
successor: *"a PROOF, not a policy: arithmetic whose operands carry ranges such that the
result CANNOT overflow may emit the plain operator, because no fault can occur and no value
can differ."*  `(R-GuardedChain)` builds it for a counted loop with a run-time guard; this
is the same proof for straight-line arithmetic, decided at generation time
(`generation::range`, mirroring the non-sentinel proof's per-function fixpoint).  The one
rule that needed its own falsifier is the mask: `null & 255` is null
(`op_logical_and_int` propagates the sentinel), so `a & lit` is ranged only over a
non-sentinel `a` — the a9 cell holds a null read from past a vector's end, and the mask
rule without that requirement answers `1` for null.  Beside it the non-sentinel proof gained
a callee's RETURN summary (`callee_returns_non_sentinel`: every exit non-sentinel under the
callee's own facts, parameters trusted for nothing), which is what lets `color_a(get_pixel(…))`
range at all — the pixel is any integer, the accessor's `?? 0` makes it non-null, the mask
makes it a byte.  Operators with record-scalar or parameter operands (`j * lw + i`, `x0 + i`, `y0 + j`, the accessors' `by * width + bx`) have no static proof, and that is what `(R-GuardedChain)` is for.  Switch `LOFT_NO_RANGE_ARITH`; falsifier `LOFT_HOIST_VERIFY=1`
(`ops::range_verify` compares the plain answer with the checked one at every admitted
operator).  Cells `tests/scripts/157-range-arith.loft` a1–a9, pins `tests/range_arith.rs`.
Using the same facts in the IR to REMOVE a no-op mask or a
dead `??` is `(R-MaskRange)` (proposed).

**The counted-counter clause** (loft#1558).  The parser emits `index = <start>` as the statement BEFORE the loop, so the seed is looked for in the whole FUNCTION, which is what makes
it sound rather than merely wider — `v_seed` counts every non-step `Set` to that counter
anywhere, so a counter written from a second place declines on `seeds != 1` instead of taking
the first value it meets.  Cells b1–b6, of which b3/b4 are the BOUNDARY PAIR: they differ only in the range's
end (`0..=10` against `0..=9`, `i * 1e18` crossing i64::MAX between them), so the multiply's
verdict is a claim about the counter's top bound and nothing else — a top taken one too LOW
is the only unsound direction, and it turns b3 red and makes `LOFT_HOIST_VERIFY=1` panic
naming the operator.
**The accumulator clause** (@PLN158 round 4): a second self-stepping shape
read off a loop, after the counters.  A local seeded ONCE by a ranged value (`n = 0`) and
stepped only by LITERALS (`n += 1`, `n -= 2`), every step straight-line after the seed in the
seed's own block or under loops there whose TRIPS are bounded, is ranged.  A character walk
`(R-CharWalk)` over a text the body never writes makes at most `size(T)` trips (a `u32`
word); a counted loop makes at most `hi - lo + 1`, over the range `(R-Counter)`'s clause gave
its stepped counter.  A step under nested bounded loops moves `n` by `|c|` times the PRODUCT
of their bounds, so per run of the block `n` moves by at most the sum of those, and the seed
plus that bound is `n`'s range whenever it fits the type — the checked step cannot fault,
so the processor's operator answers what the template would.  An inner loop whose end is
an outer counter (`for _ in 0..i`, the insertion sort's `j -= 1`) is bounded once that
counter is ranged, so the clause is re-read where the fixpoint re-seeds counters.  The
seed's block may itself sit in a loop (each pass re-seeds); a step under a loop with no
bound (a `while`, a counted loop whose seed or end is unranged, a walk over a text the body
appends to), a step by a non-literal, a second seed, a write to `n` anywhere else, a
parameter seed or `n` handed out by reference declines.  `LOFT_HOIST_VERIFY=1` compares every
plain step with its template.  Cells `tests/scripts/158-walk-accumulator.loft` a1–a18 (a16/a17
the boundary pair across i64::MAX, a18 a step that really overflows), pins
`tests/walk_accumulator.rs`.  Site: `range::seed_accumulators`.
**The callee-step clause** (@PLN219).  A step may also be a CALL: `(q, r) = f(q, r, d)`
lowers to `t = f(q, r, d); q = t.0; r = t.1`, and `q = t.k` is a step of `|c|` when it follows
the call in the same block (only other `_ = t.j` reads between, so `t` holds that call's
result), `q` is the argument at parameter `p`, `f` never writes `p`, and every result of `f` —
each `return` and the tail — is a tuple whose element `k` is `p` or `p ± c` with a literal `c`
(`|c|` the largest).  The value read is the one `q` held at the call, moved once, so the
accumulator clause's sum over the steps bounds it.  An element that is another parameter, a
product, or a tuple read after another write of `q` declines.  Measured (C): `hex_grid`
`hex_neighbor` 4.15× → 1.23× Rust.  Site `range::call_step`; guard
`loft-suite/rules/rewrites/R-Range/a-call-that-moves-its-arguments-by-a-literal-steps-them.loft`.
**The relational step clause** (@PLN219).  The accumulator clause bounds a step by the
product of trip counts and so loses what the insertion sort knows: `j = i; for _ in 0..i { …
j -= 1 }` steps at most once per trip of a loop that makes at most `i` trips.  Where the seed
is a variable `x` whose range is non-negative, the loop's end is set from `x` itself, the one
step `j = j - 1` is the LAST statement on every path that holds it and under no nested loop,
and neither `x`, the end nor the loop's index is written in the loop, trip `t` starts with at
most `t` steps taken and runs only while `t < x`: before the step `j >= x - t >= 1`, after the
loop `j >= 0`.  So `j` is `min(0, x.lo) ..= x.hi` over the function, and `1 ..= x.hi` through
the loop's BODY (`Ranges::bodies`, which the C emitter pushes as the facts the body is written
under).  A read of `j` after the step in the same trip, a second step, a step under a nested
loop or a written end declines.  Site `range::step_down_by_trips`.
**The open-end counter clause** (@PLN219).  An exclusive counted loop over an end the proof
cannot range still steps its counter only after the exit test saw it below that end, itself at
most `i64::MAX`, so `counter + 1` cannot overflow: in the two-counter form (test, then step)
from any start, in the single-counter form (step, then test) from a seed below `i64::MAX`.
The STEP is written plain (`Ranges::steps`, answered by `range::op_range_at_site` where an
emitter writes the operator); the counter itself is left unranged — ranged `lo ..= i64::MAX`
it would leave `(R-RangedCall)`'s guard, whose run-time test bounds it far tighter (`sieve`
0.84× → 2.23× that way).  Measured (C): sum_loop 4.01× → 2.96×, drawing render_marks
4.38× → 3.36×, resize 4.32× → 3.33×, render_lock 3.49× → 2.77×.  `LOFT_NO_OPEN_END=1`;
guard `loft-suite/rules/rewrites/R-Range/a-counted-loops-step-is-plain-whatever-its-end.loft`.
**The abs clause and the end clause** (@PLN219).  `abs(x)` of a ranged `x` lies in `0 ..=
max(|lo|, |hi|)` (from `|lo|` or `|hi|` where `x` keeps one sign) — `i64::MIN` is outside every
range, so it cannot overflow.  Inside `for k in s..x`, where the end was copied from a variable
`x` the loop never writes, the body runs only while `k < x`, so there `x >= s + 1`
(`Ranges::bodies`): `for k in 1..n { … / n }` divides by an `n >= 2`, plain.  With them,
(R-GuardedChain) declines a loop whose admitted operators the static proof already covers —
no guard computed per entry.  Measured: 16_consumer_shapes `fov_rays` 3.06× → 2.18× Rust (C).
Guard `loft-suite/rules/rewrites/R-Range/abs-is-ranged-and-a-loop-end-is-above-its-counter-in-the-body.loft`.
**The index clause** (C).  A held element access whose index the proof shows non-negative is
written with the `_nn` accessors (`loft_vh_get_int_at_nn`, …: one unsigned compare, no
from-the-end wrap, the miss reported as before), the index wrapped in `loft_nonneg`, which
`-DLOFT_VERIFY` checks.  Measured: 10_sort `sort` 2.53× → 1.44× Rust (C), with the held
accessors computing their index once (6.72× before both).  Guard
`loft-suite/rules/rewrites/R-Range/a-counter-stepped-down-once-a-trip-indexes-without-the-wrap.loft`.
**The while-counter clause.**  A loop shaped `while i < E { …; i += 1 }` — its first statement
the test's break, `E` naming no `i`, its last the step `i = i + 1`, which is the loop's one
write of `i` — bounds its counter without bounding `E`.  Every statement of the loop runs after
the test passed and before the step, where `i < E <= i64::MAX`, so there `i` lies in
`[lo, i64::MAX - 1]` and the step, with every other use that fits from it, is plain.  A null
`E` is `i64::MIN` to the native compare, so the test fails and the loop ends.  Outside such
loops a local whose every self-step is one of their steps, and whose every other assignment is
ranged, lies in `[lo, i64::MAX]`, `lo` its lowest seed.  The decreasing form waits for a
non-null `E`: `i > E` holds for every `i` when `E` is null.  Switch `LOFT_NO_WHILE_COUNTER`;
sites `range::{while_counter_shape, seed_while_counters}`, `Output::while_counter_facts`, the
narrowing arm before the `Loop` arm in `emit.rs`.  Cell
`tests/scripts/a-while-counter-steps-plain-below-its-bound.loft`, pins `tests/while_counter.rs`.
Sites: `generation::range::{range, op_range, range_vars, plain_form}`, the range arm in
`ops::int_arith`, `Output::op_range`, `non_sentinel::callee_returns_non_sentinel`.

### A checked integer chain runs plain, falling back on any null

```
  (R-SpecChain)  an integer local assigned a CHAIN of the silent checked operators — `+`,
                 `-`, `*` and `&`, `|`, `^` — of two operators or more, one of them not
                 proven plain by (R-Range), is written as the processor's operators: each
                 operand evaluated once into a temp in the checked chain's order, the
                 overflow builtins (`LOFT_ADD_OVF`, …) and plain tests gathering into one flag
                 every event the checked chain answers null for — a null operand (one the
                 proofs do not show non-null), an overflow, an inner result equal to the
                 sentinel — and, on the flag, the chain recomputed checked from the same
                 temps.  A product by a literal keeps `loft_mul` (its bounds fold against the
                 constant) and tests its null answer.  An operator (R-GuardedChain) admitted
                 is that rule's; a memoised subchain ((R-Invariant)) is a leaf.  Only inside a
                 loop, and one operator only where the local carries itself (`acc = acc + e`);
                 the same for a chain over one value and literals: `l = 2 * i + 1` stays checked.
                 C only; not under the release-pass probe ((R-Counter)'s probe clause).

  (R-StickySum)  a loop's integer SUM — a local every mention of which inside the loop is its
                 own update `acc = acc + e` / `acc = acc - e` (`e` not reading `acc`), the loop
                 left by no `break` or `continue` past its own exit — is updated with the
                 processor's operator, one flag per loop gathering every event the checked sum
                 answers null for (`acc` null on entry, a null `e`, an overflow, the sentinel);
                 after the loop's exit a set flag makes `acc` null.  A READ of `acc` inside
                 the loop is `flag ? null : acc`, the checked value there.  A sum staged
                 through a temp (`t = acc + e; …; acc = t`, as (R-SameRead) writes it, `t`
                 written nowhere else) gives `t` a flag of its own — the sum's plus the step's
                 events — so `t` and `acc` each read their own checked value.  The `Nullable`
                 twins take part (the same silent arithmetic).  The outermost loop that admits
                 a sum takes it.  An update (R-Range) proves plain stays that rule's.  C only;
                 not under the release-pass probe ((R-Counter)'s probe clause).
```

**The sum, in words.**  The checked sum is null from its first event on — a null stays null
through every later `+` and `-`, and none reports — and nothing inside the loop reads the sum
but its own updates, so the value it carries after an event is never seen; at the exit, the one
place the loop's value is read, the flag makes it the checked answer.  Measured (C ÷ Rust):
stage `blur_region` 3.20× → 2.00× (with the hoist clause, from 4.98×), drawing `render_lock`
2.72× → 2.49×, `resize` 3.19× → 2.99×; with reads and staged temps zttext `locate` 3.82× →
1.95× (one test per step instead — the chain rule's form — measured 4.14×).  A sum the range proof already writes plain kept the
flag at first, and blocked a loop clang had vectorised (`byte_walk` 2.19× → 4.26×): those are
left to (R-Range).  `LOFT_NO_STICKY_SUM=1`; guard
`loft-suite/rules/rewrites/R-StickySum/a-loop-sum-runs-plain-and-is-null-from-its-first-event.loft`.

**In words.**  Each checked operator answers null for exactly the events the flag collects
and otherwise the bits of the processor's operator, and none of them reports anything; so
with no event the plain chain IS the checked answer, and with one the checked chain answers
itself.  What moves is the dependency chain: a checked operator compiles to selects on the
value it produces, and a loop carrying that value (`acc = ((acc ^ i) + (i & 7)) & M`) waits on
them every trip.  A product by a literal keeps `loft_mul` because the overflow builtin would put a
high multiply on the chain; the measurements are in
[rewrites-history.md § (R-SpecChain) measured](rewrites-history.md#r-specchain-measured).
`LOFT_NO_SPEC_CHAIN=1`; guard
`loft-suite/rules/rewrites/R-SpecChain/a-checked-integer-chain-runs-plain-and-falls-back-on-any-null.loft`.

### A counted loop's index chains run plain behind a guard

```
  (R-GuardedChain) a counted loop whose body holds CHAINS of `+`, `-`, `*` and negation
                 over literals, the loop's own counters, the counters of a counted loop
                 NESTED in it, integer locals the loop never writes (nor takes the
                 address of) and record scalars an enclosing frame hoisted, runs those
                 chains with the processor's PLAIN operators when a guard, evaluated
                 once at the loop's entry, proves that none can fault: the range's
                 ends are not the sentinel; every invariant leaf is not the sentinel
                 (`checked_abs` fails on `i64::MIN`); every nested loop's seed and end
                 are bounded over the same leaves; and the MAGNITUDE BOUND of every
                 chain — a literal by its value, a counter by the larger of its
                 range's ends plus one, an invariant by its absolute value, `+`/`-`
                 summing and `*` multiplying, each step checked — fits the type.  A
                 bound that fits means every true intermediate fits, so the plain
                 operator answers exactly what the checked template would; every
                 OTHER operator of the body is untouched.  An INNERMOST loop (no
                 loop inside it) is emitted twice, the guarded copy plain and the
                 checked loop as the `else` arm; a loop with loops inside is emitted
                 once, each admitted operator branching on the guard, so nothing below
                 it is duplicated — its nested loops guard their own chains.  A body
                 carrying a `Yield`, a `Parallel` or a `CallRef` is never copied: it
                 is not this rewrite's to run twice, and a generator's loop body
                 carries the native collector's REFUSAL, which copied reaches the
                 author twice.  Inside a COROUTINE's state machine the guard is
                 not emitted at all: a persistent local is spelled `self.var_…`
                 there, so a guard naming one emits an identifier that does not
                 exist, and the machine RE-ENTERS its loop across a `next_*`
                 call, so a fact proved once at entry is not proved for the
                 resumes after it.  A loop with ONE admitted operator declines on
                 PROFITABILITY: the guard is a fixed cost per loop ENTRY and the
                 saving is one null test per operator per ITERATION, and an
                 innermost loop is emitted twice — in a small hot function that
                 doubling costs the inline.  Measured against the guard off, the
                 one-operator loops in `pil_hline` and `matches_at` cost
                 `fill_circle` and `fill_star` ~50 %, `wide_line` 22 % and `parse`
                 18 %, while six-operator `composite_layer` gains 30 %.  An
                 INDEX OFFSET is not counted — a single `+` or `-` of two leaves that
                 is an element read's index (`kb[oa + t]`): the read tests its bounds
                 whatever the index, so the plain offset saves one predictable branch
                 and nothing of the read; cbor's `key_lt`, two offsets in a loop of a
                 few bytes entered per key pair, paid the guard on every compare
                 (`encode` −4.1 % declined, `encode_bytes` −3.6 %, `check_request`
                 −3.3 %; drawing `parse` +3.9 % with every function it runs
                 byte-identical — code placement).  An
                 UNDER-approximation, and the residual is stated rather than hidden:
                 `hair_brush` has the same six operators as `composite_layer` and
                 LOSES ~8 %, so operator count does not separate them — trip count
                 does, and that is not a compile-time fact here.  The
                 `*Nullable` twins of `+ - *` are chain operators too: a chain the
                 guard admits has no fault for them to be silent about.  A chain any
                 of whose leaves is not one of these is declined whole and its
                 sub-chains asked again.
```

**In words.**  A fact ESTABLISHED before the arithmetic runs, in magnitude-bound
arithmetic, for the index
chains of any counted loop, where the static `(R-Range)` proof stops: `composite_layer`'s
`j * lw + i`, `x0 + i`, `y0 + j` read record scalars (`lay.lw`, `lay.x0`) that a program
cannot bound at generation time and a guard can bound at the loop's entry in six checked
operations.  A leaf may be
a PARAMETER — the guard tests its value — where the static proofs never trust one.  The
two emission forms were measured against each other: the branch-per-operator form alone
keeps `composite` at −21 % (LLVM does not unswitch a body that calls), the innermost
loop's duplicated copy gives the full −35 % at +7 % emitted lines on the drawing probe;
duplicating every guarded loop cost +16 % and doubled every per-function pin, which is
why only the innermost loop — where the time is and the body is small — is copied.  Found by
the cells: a `(R-LoopRecord)` local declared at the loop's prelude must be declared before
the guard and freed after BOTH arms, or the plain arm neither sees it nor frees it.  Switch
`LOFT_NO_GUARDED_CHAIN`; trace `LOFT_TRACE_CHAIN=1`; falsifier `LOFT_HOIST_VERIFY=1`
(`ops::range_verify` at every admitted operator).  Cells `tests/scripts/157-guarded-chain.loft`
c1–c6, pins `tests/guarded_chain.rs`.  Sites: `Output::chain_fast_path`,
`Output::in_plain_chain`, `hoist::nested_counted_loops`, `hoist::written_vars`, the chain
arm in `ops::int_arith`, the loop hook in `emit.rs`; in the C, `FnWriter::chain_guard` and
`FnWriter::chain_operator` (`src/c/body/chain.rs`), the guard's bounds spelled with
`loft_gc_*`.  The C writes an innermost loop twice only when its body calls no loft function:
a doubled body with a call doubles what the C compiler inlines there, and crawler `vis` lost
36 % instructions that way under GCC, so such a loop branches per operator instead.

**The version clause** (@PLN219, C).  An innermost loop written once for its calls alone,
where EVERY call of a loft function in it is a site `(R-Version)` decided a flag for, is
written twice after all: under the chain guard AND every flag, a plain copy whose calls are
the fast twins, untested; otherwise the loop as written (each operator and call branching on
its own guard).  The fast copy doubles no inlined body — the once-written loop already calls
both twins at every site — and the flags are decided before the loop, so the copy is chosen
once per entry instead of tested per operator and call.  Measured (C): text2d `draw_quads`
4.56× → 2.69× Rust (the hand form unswitched the same way: 2.69×).  Census row
`R-GuardedChain/versions`; guard
`loft-suite/rules/rewrites/R-GuardedChain/a-loop-calling-only-versioned-functions-runs-a-plain-copy-of-their-fast-twins.loft`.
Site `FnWriter::version_unswitch`.

### A loop over a split takes its pieces from the text

```
  (R-LazySplit)  in `for p in T.split(c) { … }` where `split` is the standard library's
                 `split(self: text, separator: character)`, `c` is a character CONSTANT
                 other than the null character, and the loop is the plain forward
                 walk the parser gives a text vector — the hidden vector the call's
                 result is bound to is read by the loop's element read and by its
                 length test and by NOTHING else (a `rev`, a vector bound to a name
                 first, a third mention all decline) — the vector is never built:
                 the loop iterates the pieces of T as slices, in the order and with
                 the content `split` answers (none for an empty text; otherwise one
                 per separator plus the trailing piece, empty when T ends in a
                 separator; a NULL text answers no pieces, as `(L-Null-Text)` gives
                 it no characters), and binds each to `p` exactly as the element
                 read did, so `p` is still the loop's own text.  T is evaluated
                 ONCE, where the call stood.  A plain text PARAMETER the function
                 never writes is borrowed for the loop; every other T — a local, a
                 by-reference text, a field, a call, a slice — is iterated as a COPY
                 taken at that point, so no write in the body can reach what is
                 being walked: the pieces are those of T as it was, which is what
                 the vector held.  The call's hidden buffer, when it serves that
                 call alone, is never minted, and its frees release nothing.  A
                 generator declines whole: its loops are re-entered across `next`,
                 and the iterator is a local of the activation.
```

**In words.** A parser's outer loop is `for line in src.split('\n')`, and the vector it
walks has no other reader: `split` claimed a record and a text per line, the loop copied
each out again, and the buffer was freed at exit — the drawing bench's `parse` row spent
2.1 µs of 19.4 there, where its Rust reference's lazy `split` spends none.  `(R-Escape)`
is the licence: the vector never leaves the `For` block, so how many stores its pieces
take is the compiler's to change.  The conditions are the vector's TWO mentions (counted
over the whole function, so a shape this rule has not met declines rather than compiles to
a read of a vector nobody filled) and the separator's constancy — a null separator
compares equal to a NUL inside the text, which the iterator does not model.  The NULL
text is the edge that has to agree three ways: the iterator, `split` and its switch-off form
all answer it no pieces, as for the empty text — `(L-Null-Text)` gives an absent text no
characters, so `split`'s trailing-piece test `len > 0` does not fire.  The
cells that pin it pass a real null (s2, s21), not `nothing ?? ""`, which is an empty text
and cannot tell the two apart.  The source
needs no gate because the copy is always sound; the borrow is the one case where the
copy is provably unnecessary.  Two spellings of the `For` block reach it —
the buffer minted at function entry, and minted at first use inside the block
(`(O-LazyBuffer)`), where a `#count` seed may also stand before the bind — and both are
one shape to the matcher, which finds the bind and requires it, the index seed and the
loop to close the block.  Switch `LOFT_NO_LAZY_SPLIT`; trace `LOFT_TRACE_LAZY_SPLIT`
(each loop admitted, each declined with its reason, and whether the buffer is minted).
The falsifier is the emission pin with the value cells beside it — there is no assumption
to re-derive at run time, so `(R-Switch)`'s second form applies: cells
`tests/scripts/157-lazy-split.loft` s1–s21 (falsified by dropping the trailing piece:
`s1 3 7 ab|cde|` for `s1 4 6 ab|cde||f`), pins `tests/lazy_split.rs`.  Sites: `opt::lazy_split` the gate, the C's reader in
`src/c/body.rs` and `loft_rt.h` (`rule_tags.py sites @FR-R-LazySplit` lists every one).

### A split bound to a name is a table of its pieces

```
  (R-SplitTable) `V = T.split(c)` — the standard library's `split`, `c` a character
                 CONSTANT other than the null character — where V is a plain LOCAL
                 `vector<text>`, that bind is its only binding, and every other
                 mention of V is a READ the table can answer: `len(V)`, the element
                 read `V[i]` (bare, under `?`, under `?? d`, bound to a `text?`), or
                 the source of the walk `for p in V` (the hidden vector the parser
                 binds from V, itself read by nothing but its element read and its
                 length test), all of them inside the block that binds V and after
                 the bind — the vector is never built: at the bind ONE pass over T
                 records its pieces as a TABLE of slices, the pieces (R-LazySplit)
                 names in the order it names them; `len(V)` is the table's length,
                 `V[i]` is the slice at `i` (a negative `i` from the end, a null or
                 out-of-range `i` the null text — what the element read answers past
                 the end), and the walk iterates the table.  T is evaluated ONCE,
                 where the call stood: a plain text PARAMETER the function never
                 writes is borrowed for the block; every other T is copied there.
                 Every other mention — V returned, appended to, written, linked,
                 captured, tupled, handed to a call, rebound, a second binding, a
                 mention outside the binding block, a generator — DECLINES and
                 keeps the vector.  The call's hidden buffer, when it serves that
                 call alone, is never minted.
```

**In words.**  `parts = src.split('\n'); n = len(parts); for i in 0..len(parts) { … parts[i]? … }`
is how a library reads a line-oriented text when it needs the count or the i-th line, and it
is the ONE shape `(R-LazySplit)` declines — a vector bound to a name first.  Every such bind
in the repo and the library checkouts is a local that never leaves its function (14 binds,
walked, indexed or `len`'d: `round-3.md` § `split`), so `(R-Escape)` licenses the
representation and the API stays what it is.  The table is what the Rust reference does
(`split(c).collect::<Vec<&str>>()`), one pass over T with no record and no text copy per
piece; the readers are the three the analysis admits and the emitter answers, so a shape
the rule has not met declines rather than compiles to a read of a vector nobody filled.
The walk through the name is the parser's `_vector_N = V` followed by the two readers of
`(R-LazySplit)`'s loop, and is read as an ALIAS of the table — so `p` in `for p in parts`
borrows its slice under `(R-TextBorrow)` with no store condition, as a lazy split's piece
does; and because the table is random access, a `rev` and a comprehension over V are walks
too, where the lazy split's forward iterator has to decline them.  The element read comes
in the parser's two twins — the nullable read under `?`, `??` and a null-tested bind, and
the RAISING read of a bare `v[i]` — and the table answers each as its op does: the null
text and the out-of-bounds note for the first, the recoverable `IndexOutOfBounds` /
`NegativeIndex` fault for the second (`LOFT_DEV_SOFT_HALT` halts both forms alike).  The binding-block condition is the Rust scope of the `let` the table becomes; a
mention outside it would not compile.  `len` reaches the emitter through `(R-Wrapper)`,
so the switch that keeps the wrapper a call (`LOFT_NO_WRAPPER_INLINE`) keeps every table a
vector too.
Switch `LOFT_NO_SPLIT_TABLE`; trace `LOFT_TRACE_SPLIT_TABLE` (each table admitted, each
declined with its reason, and whether the buffer is minted).  The interpreter keeps the
vector and is the oracle; `LOFT_NO_SPLIT_TABLE=1` is the same-build oracle on native.
Cells `tests/scripts/158-split-table.loft`; pins `tests/split_table.rs`.  Sites:
`hoist::split_tables` the gate, the C's table in `src/c/body.rs` and `loft_rt.h`
(`rule_tags.py sites @FR-R-SplitTable` lists every one).

### A walk of texts borrows each element

```
  (R-TextBorrow) in `for p in W { … }` where W is a `vector<text>` — the plain forward
                 walk the parser gives a vector, `p` bound to the text of the element
                 at `p#index` — or a split the loop takes lazily (R-LazySplit), and
                 the body reads `p` only as a text VALUE (an operand of an op or a
                 call at a `text` position; the whole source of a bind or a tuple
                 write into ANOTHER slot; the walk's own release), never writes,
                 links (`&p`) or captures it, and — for a vector — writes no store
                 (R-Header's condition), `p` is a BORROW of the element for the
                 iteration: no copy is taken, and every read of `p` reads the text as
                 W holds it, which is what the copy held.  A text VALUE op — one
                 whose operands are scalars and texts and whose result is one or
                 nothing, or one that writes a text VARIABLE — writes no store: a
                 text value on native is a `&str` or a `String`, never a store.
                 Every other walk — a body that writes a store or `p`, a generator,
                 a body that runs arms in parallel — keeps the copy.
                 DISCHARGE CLAUSE: the temp of a `?` / `?? d` over a split TABLE's
                 element read (R-SplitTable) — `parts[i]?`, `parts[i] ?? d` — whose
                 every mention is a text-value read, its own null test and its
                 own value arm included, is likewise a BORROW of the slice, and
                 the discharge's value is that slice: the slice points into the
                 table's source, which outlives the temp's block and the
                 statement that consumes the value.  A rebind, a link, a capture
                 or a return declines it, as for `p`.
                 STORE-READ CLAUSE: a text read `OpGetText(R, f)` where R is a
                 PARAMETER the function never rebinds, reached through field and
                 element reads (`words[i]?`, `b.names[i] ?? d`), is BORROWED by the
                 `?` / `??` temp bound to it and by every text LOCAL whose each
                 binding is a text literal, such a read, a text parameter or
                 another variable this clause admits — each variable's every
                 other mention a text-value read (a trailing key of a keyed
                 lookup is one) — provided that over the innermost statement
                 block holding all of the variable's mentions, no step can grow,
                 free or rewrite a store the frame did not MINT: every native
                 store writer names only frame-minted stores (a store operand, or
                 a slot operand spelled as a variable, each rooted at a local
                 whose every binding is null, `OpDatabase`, or a field, element
                 or record read through another such local) or is a scalar set in
                 place; every user callee writes no store, or writes only in
                 place; and no fn-ref call, parallel arm or yield runs.  A writer
                 that names no store, or takes an operand of any other kind,
                 declines.
                 LOCAL-ROOT CLAUSE (the C writer's and the interpreter's): the `?` /
                 `??` temp of such a
                 read whose R is a frame LOCAL (`texts[si] ?? ""`, `f.names[i] ?? d`)
                 borrows on the stricter condition that over the same block NO store
                 writer runs at all — a frame-minted store counts as foreign here,
                 since the local names one — and the local is not rebound there; such
                 a temp is no source of a borrowing local.
                 FORMAT CLAUSE: a text LOCAL whose each binding is a text literal
                 or a format string `"…{x}…"` whose work text is that format's OWN
                 — named nowhere else in the body but its declaration and its
                 release among the function's outermost statements — BORROWS the
                 work text, provided no such format reads the local it binds and
                 no other variable is bound from the local; every other mention a
                 text-value read, as above.  Only another run of the same format
                 rewrites the work text, and that run rebinds the local.  No store
                 condition: the work text is the frame's own `String`.
                 VERSIONED CLAUSE: a walk the vector condition declines only for
                 its store writes keeps the borrow inside (R-Alias)'s versioned
                 copy when W's dep chain ends at a PARAMETER and every store writer
                 in the loop's rest names a frame-minted store or the return buffer
                 (or a local bound from it) — the store-read clause's writer test,
                 the buffer seeded as minted, and the address of a text local
                 (`OpCreateStack`, the slot a callee formats into) no writer.  The
                 copy runs only when the parameter's store is not the buffer's, so
                 no step of the loop can grow, free or rewrite the element's
                 bytes; the plain copy keeps the copy of `p`.  The C makes that
                 test at each bind of `p` instead, as the TESTED CLAUSE does: `p`
                 views the element while the stores differ and copies it into a
                 text of its own when they do not.
                 TESTED CLAUSE: a statement-bound text LOCAL the store-read clause
                 declines only because its scope also writes the function's RETURN
                 BUFFER is admitted when, over the innermost block holding its
                 non-literal mentions (a literal bind, the null text's bind and the
                 release do not count) whose value is no text, every writer names
                 a frame-minted store or the buffer — the buffer seeded as minted;
                 a user callee counts when its own body writes nothing but the
                 hidden buffer it is handed and that buffer is minted here (a call
                 back into a body under check answers yes); `OpPutRef` binds a
                 local and writes no store; `OpAppendVector`'s source is read — and
                 every binding's read is rooted in a parameter.  Each such bind
                 tests at run time that every root parameter's store is not the
                 buffer's: it borrows when they differ and copies into a backing
                 `String` when one does not.  A tested local is no source of
                 another borrow.
                 CALL CLAUSE: a text LOCAL bound to a call of a user function with
                 one hidden `&text` work buffer whose every return (and tail) is that
                 buffer, handed a `default ref` block over a work local of the
                 frame that nothing else names but its declaration and its releases,
                 BORROWS the work text as the format clause's local borrows its
                 format — under the same conditions on the local — and, holding no
                 store's bytes, is read in place by a store write.  No backend
                 applies this clause (`opt::store_text_borrow` decides it): its
                 premise — the call's answer IS the work text it was handed — is
                 no backend's calling convention, so the C and the interpreter
                 keep the copy.
                 OPERAND CLAUSE: a text read `OpGetText(R, f)` that is an operand
                 of a text VALUE op — or a `text` argument of a call that runs no
                 store write (F-ParamText) and hands no store place to a `&`
                 parameter — is a BORROW of the field for that
                 op or call, provided no operand after it may write (a call, or a
                 block, that is not a pure operator).  R is evaluated where it
                 stands, in program order.  Nothing between the read and its use
                 can grow, free or rewrite the field's store, so the bytes read are
                 the ones a copy would hold (F-ParamText).  An operand after it that
                 may write keeps the copy, and so does a call through a function
                 value, whose callee is unknown.
```

**On the interpreter, in words.**  The interpreter applies the walk, discharge, store-read,
local-root and format clauses from the same decision (`opt::text_borrow`,
`opt::store_text_borrow`, asked as the C asks it), in `State::mark_text_views`: an admitted
variable's slot holds a `Str` (`Function::holds_str`), every bind puts the bound `Str` whole —
the empty literal's too, since a view is never cleared and appended to — and its release emits
nothing.  The tested and call clauses keep the copy.  Every reader of a text slot's layout asks
`holds_str`, including the release of a halted frame's texts.  On the probe
(a record parameter's field bound to a local): 62 784 → 51 344 instructions an iteration,
−18.2 %.  Switch `LOFT_NO_TEXT_BORROW` (both backends).  Cell
`loft-suite/rules/rewrites/R-TextBorrow/a-borrowed-text-rebound-takes-each-bind-whole.loft`
(r1–r5: an empty and a literal rebind, a one-arm rebind, a first bind to `""` kept across
iterations, an early return, a break).

**The call clause, in words.**  zttext's `slice_runs` binds `s = buf_slice_text(…)`, whose
result is the work text the call fills, and sets it into a run: the bind copied the work text
into a `String` and the field set copied that again (a text set copies a borrowed text first,
in case the borrow names the store being written).  Both copies are gone.
`flow_layout_full` 10.90 → 10.25 ms (−5.9 %; the hand form −8.4 % runs the same 659 M
instructions, so the rest is layout), hashes unchanged.  Switch `LOFT_NO_CALL_TEXT_BORROW`.
Sites: `hoist::own_call_work`, `StoreTextBorrows::work` (`Output::work_text_locals`), the
bind's `.str()` in `Output::output_set`.  Guard
`tests/scripts/a-call-text-is-borrowed-from-its-work-buffer.loft` (falsified under
`LOFT_POISON=1` by a plant that drops the return test: w3 reads the scribble), pin
`tests/call_text_borrow.rs`.

**The operand clause, in words.**  A text read out of a store is a slice of that store's
buffer, so a backend that does not know what runs between the read and its use copies it: a
claim, a copy and a release per read.  An op that reads its operands at once — a comparison,
an append, a format, a print — needs no copy when nothing evaluated after the field can
disturb it, and the `may_write` test that already decides whether a text VARIABLE operand is
held decides that too.  A callee that writes no store cannot disturb it while it runs; the
verdict is `opt::writes::call_writes_store`, the one `(R-Inputs)` holds a vector's base
across a call on.  Native's operand is a `&str` read at
the op already; its argument is one too, but without the callee condition, which is
`calls.md`'s open `D-call-31`.  The clause is built in the C: dryopea `mapfile_to_painted`
−23 % instructions for the operand half (its palette scan compares a field per element) and
−3 % for the argument half.  Switch `LOFT_NO_FIELD_VIEW` (C).  Cell
`loft-suite/rules/rewrites/R-TextBorrow/a-compared-field-is-read-where-the-store-holds-it.loft`
(c2 a later operand that rewrites the field, c8 a reading callee).  Sites:
`FnWriter::text_reads` and the view arm of `OpGetText` in `FnWriter::field_operator`,
`Cx::call_keeps_stores` (`src/c/`).

**The tested clause, in words.**  cbor's `encode` binds `CText { value }` out of its
parameter and appends the text's bytes to the result, building the header through `head`,
which writes nothing but the buffer it is handed; the store-read clause declined the bind for
those two writers, so each text was copied into a `String` before the bytes were copied again.
`encode` also runs as its append twin, whose buffer is the caller's vector, so the store the
bind must be apart from is known only at run time — one compare, as the versioned clause makes
for a loop.  cbor `encode_bytes` 396.5 → 356.9 µs (−10 %, of a −10.5 % hand price), `encode`
−2.6 %, hashes unchanged.  Counting a call that builds into a minted buffer as a minted value,
and a callee's buffer argument as staying minted, also admits a borrow in glb's
`glb_light_node_json` under the plain clause.  Switch `LOFT_NO_TESTED_BORROW` (the copy
again); `LOFT_TRACE_TEXT_BORROW=1` names each tested borrow and, for a refused one, the writer
and the block it was judged over.  Sites: `hoist::borrowed_store_texts` (`tested`),
`hoist::tested_scope`, `hoist::callee_writes_only_its_buffer`, `hoist::param_roots_of`, the
bind in `Output::output_set`.  Guard
`tests/scripts/a-match-binding-borrows-its-text-while-the-stores-differ.loft` (falsified under
`LOFT_POISON=1` by a plant that drops the writer test: t3 reads the scribble), pin
`tests/tested_text_borrow.rs`.  On the C the local is a `loft_str` view with a backing text of its own (`loft_own<v>`): the bind tests each root parameter's store against the buffer's and copies into the backing text when they match (`borrowed_assign` in `src/c/body.rs`; cbor `encode_bytes` −16 % on the C ship lane).  No source shape found so far hands such a function a buffer in its parameter's store — every route to one is declined earlier — so on both backends the run-time test is the second line, not the one a cell falsifies.  `LOFT_NO_C_TESTED_BORROW=1` copies again.

**The local-root clause, in words.**  hex_recover's `forms_upto` keeps the texts it has seen
in a local `vector<text>` and tests each new one with `(texts[si] ?? "") == ct`; the temp of
that `??` copied each stored text (`loft_text_own`), the `??` arm copied it again, and both
were freed after one comparison.  Nothing in that expression writes a store, so the temp reads
the text where `texts` holds it: `forms_upto` 2.59× → 2.27× its twin on GCC, 1.60× → 1.37× on
Clang, hash unchanged.  A local's store is the frame's own, so the store-read clause's
condition (writers name only minted stores) would admit a write to it; this clause admits no
writer at all.  It is the analysis's own condition and not the only one: the C writer also
copies an operand a later operand may write, so either alone keeps a read held across a
growth from dangling (the guard's d4 fails only with both removed).  C only
(`borrowed_store_texts`' `local_roots`; native passes `false`).  Switch
`LOFT_NO_LOCAL_TEXT_BORROW`.  Site: `opt::store_text_borrow::local_root`.  Guard
`tests/scripts/a-text-discharge-of-a-local-borrows-where-nothing-writes.loft`.

**The versioned clause, in words.**  `arguments`' `classify` walks `argv`, a parameter, and
appends a token per word to its result, which a caller could hand in sharing `argv`'s store;
so the walk copied each word and held no header for `argv`.  Under the copy's test both hold:
the word is read off the held base and text span as a `&str`.  arguments/parse 13.68 →
12.94 ms (−5.4 %, of a −6.1 % hand price), hash unchanged; counting a walked path for the
parameter its dep chain ends at also versions two loops of `tween`'s `ease_sweep`, whose
`value` row moved 11.95 → 10.87 ms (−9.0 %).  Switches `LOFT_NO_DISTINCT_VERSION` (no copy,
so no borrow) and `LOFT_NO_TEXT_BORROW`; `LOFT_TRACE_TEXT_BORROW=1` names each versioned
borrow and why one declined.  Sites: `hoist::versioned_text_walks`, `Output::versioned_borrow`
(read by `Output::text_borrowed` and the walk's verify read), `Output::distinct_version`.
Guard `tests/scripts/a-walk-borrows-its-word-in-the-versioned-copy.loft`, pin
`tests/versioned_text_walk.rs` (its falsification is `none`, as for the versioned clause: no
caller reaches the plain copy, and an older gate declines every loop that writes the
parameter's store).

**In words.**  `for p in words` bound `p` as `{ … get_str(…) }.to_string()` — an
allocation and a copy per element — and the loop hoisted NOTHING, because its element read
`OpGetText` and every text op in its body (`size(p)`, `result += p`, `p == "x"`) read as
store writers to `(R-Header)`'s condition.  A text local's Rust slot is decided at every site
that spells it by ONE predicate (`Output::text_borrowed`: a text parameter, or a local this
rule admits), so the borrowed loop variable reads bare where an owned local reads `&var`,
converts with `.to_string()` where an owned local clones, and needs no site of its own.
The vector's condition is the one `(R-Header)` already states, sharpened by the text-value
clause: an op on text values touches no store, so `OpAppendText(result, p)` and
`OpEqText(p, "x")` are no longer writers, and the walk's header, length and base follow
from the rules that already hold them.  A lazy split's piece borrows the iterator's source
— a borrowed parameter or a loop-long copy — and needs no store condition at all.  The
escape conditions are what keeps the borrow a text VALUE: a `&p` link, a rebind or a
text-building op with `p` as its destination would need a `String` slot, and a capture or a
generator would carry it across the iteration.  The interpreter takes the copy the IR
spells and is the oracle.  Switch `LOFT_NO_TEXT_BORROW`; trace `LOFT_TRACE_TEXT_BORROW`
(each walk admitted and each declined with its reason); falsifier `LOFT_HOIST_VERIFY=1`,
whose checking form re-reads the element after the body and panics when the borrow no
longer names it.  The discharge clause is what takes the `split` row from 6.5 to 3.4 µs
(the twin 2.7): `parts[i]?` was one copy into the temp and a second at the block's tail,
where `_ret.to_string()` materialised a value that might borrow a block-local — the
temp is now the block-local it might have borrowed, and points outside the block.  It
has no runtime check to arm: the pins say what is emitted, and the cells of
`158-split-table.loft` that discharge (s1, s4, s6, s10, s13, s14, s16) are the values.
Sites: `hoist::borrowed_text_walks`, `hoist::text_walk_head`,
`hoist::native_op_is_store_free` (the text-value clause), `hoist::borrowed_discharge_temps`
and the discharge arm of `hoist::text_escapes_with`, `Output::text_borrowed`, the bind and
the discharge bind in `Output::output_set`, the `#ncc` tail in `Output::output_block`.
On the C the discharge's value — a text `if` choosing between views — also takes an arm that
is a SLICE of a literal, a borrowed text or a plain text parameter (`out += if last { "=" }
else { chars[k..k + 1] }`): nothing the consumer runs can move those bytes, and each arm is
written in its own branch so the arm not taken computes nothing (`view_choice` /
`viewable_arm` in `src/c/body.rs`; crypto's `b64_encode`, pluginabi `req_state_b64` −36 % on
the C ship lane).  `LOFT_NO_VIEW_CHOICE_SLICE=1` copies a slice arm again; cells
`tests/scripts/a-text-choice-between-slices-is-a-view.loft`.

**A returned loop variable.**  A `for` loop's own variable is never promoted to the function's
text return buffer (`classify_text_dep`: `was_loop_var` reads `SkipOwnedLocal`), so a function
that returns a slice of it, or it, copies the result out and the walk borrows its element:
server `Request.header` (`return h[wl + 1..].trim()` in `for h in self.headers`) −55 % on both
compilers.  Guard `tests/scripts/a-text-walks-loop-variable-returned-is-copied-out-and-borrowed.loft`.

**The store-read clause.**  `w = words[i]?` over a `const vector<text>` parameter bound `w`
through two copies (the temp's `.to_string()` and the bind's `.clone()`) and a third where
it became a hash key, while the Rust twin borrows `&str` throughout; `word_count` is that
loop 300 000 times.  A text read out of a store is a slice of that store's buffer, valid
until the buffer grows, is freed, or the text's own block is released — so the question is
which stores the borrow's scope can disturb.  The answer is read off the operands, because
of `(H-Alloc)`: a store the frame MINTS is distinct from every store live when it is
minted, so it is never a parameter's.  A stored reference names a record of its own store
(`layout.md` § DbRef — the one 12-byte exception is a fn-ref's closure half, reachable only
through the `CallRef` this clause refuses), so a place read through a frame-minted local is
in a frame-minted store.  A scalar set in place moves no block, so it may land anywhere.
The scope is the innermost statement block holding every mention of the variable: a value a
statement computes does not outlive its block unless it is bound, and a bound borrow is a
variable this clause judges on its own.  Cells
`tests/scripts/158-text-borrow-store.loft` (a1–a7 admitted, d1–d7 declined, d1 the one that
reads differently without the store condition); pins `tests/text_borrow.rs`.  Sites:
`hoist::borrowed_store_texts`, `hoist::param_rooted`, `hoist::frame_minted_locals`,
`hoist::mention_scope`, `hoist::foreign_store_writer`, the key arm of
`hoist::text_escapes_with`, the local bind in `Output::output_set`.

**The format clause.**  `char_str = "{c}"; out += char_str; i += char_str.size()` — the
markdown inline renderer's per-character path — built the text in the format's work text and
then copied it into a fresh `String` for the local: a `malloc` and a `free` per character, a
third of `render_inline`'s time.  The work text is a frame-long `String` the format clears
and refills, so the local can be a `&str` into it for as long as nothing refills it.  That
is what the clause's conditions secure: the work text is the format's own, so only the
format refills it, and each run of the format rebinds the local — the old borrow is dead by
then, unless the format reads the local itself (refused) or another variable took the
borrow over (refused).  The C holds such a local as a `loft_str` view of
the work text (`work_view_bind` in `c/body.rs`; markdown `render_inline` −28 %, `slugify`
−18 %): there no checker stands behind the analysis, so a wrong admission answers wrong, and
`tests/scripts/a-format-bound-text-is-a-view-of-its-work-text-on-c.loft` holds the uses that
could make the view outlive a refill.  The CALL clause stays a copy on the C (its view would
be of the callee's answer).  `LOFT_NO_C_WORK_BORROW=1` copies again.  Cells
`loft-suite/rules/rewrites/R-TextBorrow/a-format-bound-text-borrows-its-work-text.loft` (f1–f13; f4b fails to
compile with the copy refusal off).  Sites: `hoist::own_format_work`, the format arm of
`hoist::borrowed_store_texts`.

### A value that never reaches a store is not built in one

```
  (R-Transient)  a record or enum value — with the vectors and texts it holds, at any
                 depth — that is built, read and dropped without ever being WRITTEN
                 into a store record may be built as a SHORT-LIVED object outside the
                 store: its scalars in a C struct, its vectors and texts as views of
                 where their bytes already live (O-SliceView) or as short-lived buffers
                 of its own.  The store is unchanged and nothing can tell: every use
                 READS the value (a field, a length, an element, a comparison, a text
                 operand, a `const` argument); a use that would store it — a field set,
                 an append, a keyed insert, a return that escapes the unit (R-Escape),
                 a capture, a `yield`, a `parallel` arm, a by-value parameter that
                 keeps it — MATERIALISES it there, built into the store as the value it
                 always was, at that use (R-Place, R-InPlaceLiteral).  The short-lived
                 object dies with the last read: no identity, no release, nothing for
                 the leak report.  Its views obey O-SliceView's halves: the source is
                 not disturbed nor written while the object lives.
                 THE PRODUCER'S HALF: a function whose result is such a value — a
                 decoder's `decode(bytes) -> Decoded` — has a TRANSIENT twin, emitted
                 where every call site reads the result only (O-ViewField's sites'
                 half); the twin builds the tree outside the store, recursively, its
                 own recursive calls being transient twins too.  A site that keeps the
                 result calls the store-building function as before.
```

**In words.**  `check_request` decodes a CBOR frame twice and reads one field of the result;
the decoded tree is built as store records (a claim per node, a claim per key text, a copy per
payload) and dropped — ≈ 60 % of the row against a twin whose `Cbor<'a>` borrows the frame and
allocates one `Vec` per map.  Under @C125 as the owner clarified it (*"We cannot change
the store itself, but we can introduce short lived objects as long as the end result is the
same"*) the tree need not be in a store while nothing stores it.  `(R-ValueRecord)` already
returns a scalar record in registers and `(O-ViewField)` a record whose vector field is a view;
this rule is the same idea for a whole tree: depth, variants, vectors of records, and texts and
bytes that view the frame.

**As built (C, on by default).**  A twin `f__tr<params>[r]` is `f` written with its transient
locals as arena structs (`lt_<group>`, one member per `(offset, kind)` the twins touch) and its
vectors of records as arena vectors; a producer answers a record or a `vector` of records (the
latter through its `main_vector` record, whose field 0 the twin answers).  A ROOT SITE binds a
local from a producer whose twin can be written.  The frame takes ONE arena mark at entry and
gives it back at every root's bind and free.  The IR frees a root's backing store, not the
root, and a loft local lives until its function returns, so the free a site's writer sees is
its RETURN: the epilogue of a site that marked gives the mark back, after its answer is held
(guard `tests/c_emit.rs::a_site_gives_its_arena_back_when_it_returns`); a twin keeps it, its
answer being built after its own mark.  Sound because each root is bound once, every read
of it — and of a local derived from it, `v[i]?` included, whose miss reads a zero record nothing
writes — lies in the block of its bind and after it, and the roots' spans from bind to last read
are apart; a site that fails this keeps the store form.  A buffer the caller handed the
producer is dead at a transient site (its mint branch statically skipped).  A function
`(R-ValueRecord)` admits — its record result a struct already — gets no twin, and a twin keeps
the ordinary writer's shapes for its value-record locals and pointer parameters.  Two copies are
gone where the source is transient: a `text argument copy` of a transient text is the text
itself (nothing writes the tree while it lives), and a call whose callee answers the caller's
`&text` work buffer goes to that callee's `__wr` twin, its result read from the buffer, when it
is read in the bind's block before the buffer is touched again and never written there (a local
appended to or handed to a `&text` parameter after its bind keeps its own text:
`scopes::args::writes_var`; guard
`tests/scripts/a-transient-sites-text-local-keeps-a-write-after-its-bind.loft`).  The writer is the allow-list: an
operation on a transient value no arm answers declines the twin, and the function keeps the
store form.  Texts are COPIED into the arena (the views of the frame are a later step).  Two
consequences of sharing, enforced in the writer: a transient tree may share records the store
form copied — a reader handed back an element gets a pointer into the tree, and a record copy
shares its vectors' elements — so (1) a twin WRITES only the records it builds itself (every
binding a mint, or a field of such a record), and a site writes none; and (2) a record copy
SEALS its vectors (room cut to the length), so a push into the copy moves it rather than
writing into the source's spare room.  An element read counts a negative index from the end, as
a store vector's does.  `(R-Destination)`'s rewrite is not applied inside a twin: the placed
buffer and the move are what its arms answer.  Measured: pluginabi `check_request` 955 → 553 µs
on gcc (4.35× → 2.1× its twin), 965 → 673 µs on clang (3.82× → 2.6×); zttext
`flow_layout_full`, with `(R-FnRefBuffer)`'s frame clause and `(R-WorkPark)`, 6.55 → 3.98 ms on
gcc (4.51× → 2.74×), 6.83 → 4.01 ms on clang (4.50× → 2.76×); same hashes.  Switch
`LOFT_NO_TRANSIENT=1`; `LOFT_TRACE_TRANSIENT=1` names each twin and site written and each
declined, with the reason.  Sites: `c::body::transient`; guards
`tests/scripts/a-value-read-and-dropped-is-built-outside-the-store.loft`,
`tests/scripts/a-transient-twin-writes-only-what-it-built.loft`.  Priced by hand on
`read_value`: with texts as views of the frame and the arrays in the site's arena,
0.087× on gcc.  The design and the steps: `bench/portal/analysis/transient.md`.

### A slice handed to a `const` parameter needs no store of its own

```
  (R-SliceArg)   a slice VALUE — `{ OpDatabase(W, tp); T = OpGetField(W, 0, …);
                 OpSetInt4(W, 0, 0); <bounds>; OpSliceView(T, src, lo, hi, row); T }`,
                 the block a slice used as a value is lowered to — that is an argument
                 bound to a `const` parameter is materialised into a CARRIER: a store
                 kept across uses, whose vector record is reset to length 0 and copied
                 into, instead of a store minted for it.  The free that ended W's store
                 gives the carrier back.  Observably nothing: the slice holds the same
                 elements at the same length, a `const` parameter cannot write it, and
                 the carrier lives exactly as long as W's store did.  A variable that
                 still holds its carrier when the site runs again keeps it; when every
                 carrier is in use the store is minted as before.
```

**In words.**  A slice used as a value needs a vector record, and a record needs a store: the
lowering mints one per evaluation and frees it after (the "view" is a copy unless the source is
file-mapped).  For a decoder that reads each text of its frame as `text_from_bytes(bytes[a..b])`
the mint, its allocator set-up and the free cost far more than the few bytes copied — cbor's
`read_value` paid them for every map key.  The callee's parameter is `const`, so nothing it does
can write or keep the slice beyond what a fresh store allowed, and the carrier is given back at
the same free.  A copy rather than a foreign view over the source's bytes: a view needs the
foreign intercept in every store read of the unit (priced: `request` +2.2 %) and a source that
cannot move during the call; the copy needs neither and measured faster (`check_request` −20.7 %
against −16.8 %).  Slices are scalar-only, so a length reset is a complete reset.  An idle carrier
is PINNED: the leak report passes it by and a stray free leaves it alone.  Sites:
`loft_slice_take`, the give-back in `loft_free_ref`.  pluginabi `check_request` −19.5 %,
`req_state_b64` −3.4 % (gcc ship).  Switch `LOFT_NO_SLICE_ARG_POOL=1`.  Cells
`tests/scripts/a-slice-handed-to-a-const-parameter-needs-no-store-of-its-own.loft` (falsified by
a take that keeps the old length — c1, c2 — and by one that does not mark the carrier in use —
c4 reads "world+world").  Sites: `slice_carrier` and the `OpDatabase` / `OpSetInt4` arms of
`FnWriter::store_operator` (`src/c/body.rs`), the carrier registration in `FnWriter::call`,
`loft_slice_take` / `loft_slice_give` (`src/c/loft_rt.h`).

```
  (R-SliceArg)'s range clause
                 a slice value handed to `text_from_bytes` — `text_from_bytes(v[lo..hi])`
                 assigned to a variable or appended to one — is the bounds' statements
                 and `text_from_byte_range(v, lo, hi)`: the same bytes, under the slice's
                 own bounds (already clamped by the statements, which the range read
                 keeps), decoded by the same conversion, with no slice built.  Decided
                 and applied in the scope pass, so both backends run it.
```

**In words.**  @PLN210 P23.  The carrier above made the slice's store cheap; the range read
makes it absent — the slice's copy, the carrier's take and give, and the vector the conversion
then copied again.  `text_from_byte_range` is the native a decoder could have written itself
(`default/03_text.loft`), so the clause writes what the natural spelling means.  pluginabi
`check_request` 591 → 516 µs on gcc, 693 → 572 µs on clang with the clause alone.  Switch
`LOFT_NO_SLICE_TEXT`; trace `LOFT_TRACE_SLICE_TEXT`; cells
`tests/scripts/a-text-of-a-slice-reads-the-span-in-place.loft`.  Site: `slice_text::rewrite`
(the scope pass).  On the interpreter it takes 30.6 % of the instructions of a loop that reads a
32-byte text out of a byte vector (@PLN211's `slice_arg` probe, 7 779 → 5 397 per pass).

### A slice appended to a place is sliced into it

```
  (R-SliceInto)  `OpAppendVector(P, { mint T's store; T = its field; zero; <bounds>;
                 OpSliceView(T, src, lo, hi, row); T }, tp)` — a scalar vector slice used
                 as a value, converted to a temporary T of its own
                 (`Parser::materialise_slice_leaves`) and appended to a place P (a literal's
                 field, `x.f += v[a..b]`) — is the bounds' statements and one
                 `OpSliceVector(P, src, lo, hi, row)`: `[lo, hi)` clamped, appended onto P as
                 one block.  Nothing but T's own mint, bind, zero, clear and the one slice may
                 name T or its store, and outside the block T is never named and its store
                 only declared null and freed; P reads only variables and constant field
                 offsets, none of them assigned by a bound statement, since P is now evaluated
                 after the bounds; the append's element type is the slice's.  Anything else
                 declines.  T is never minted, and its scope-exit release sees the null it
                 starts as.
```

**In words.**  The append was the only reader of T, and `loft_vec_slice` appends exactly what
the temporary's fill and the append did together — the same clamped span, read before anything
is written, safe when P is the source (`v += v[a..b]`: the span lies below the length).  A
foreign source is COPIED, as the append copied the view's bytes before: P's store holds more
than this vector, so `@FR-Const-Foreign`'s view does not apply to it.  It is the form the parser
gives a LOCAL place (`p += v[a..b]`, `(Slice-Value)`'s block copy), extended to every place.
Decided and applied in the scope pass, after `(R-SliceArg)`'s range clause and on the same
slice-block test (`slice_text::admit`), so every backend runs it: on the interpreter the
`slice_into` probe (@PLN211) runs 10 292 → 7 536 instructions a pass, −26.8 %; cbor's
`CBytes { value: bytes[a..b] }`: pluginabi `check_request` −10 %, `req_state_b64` −4 % on the C
ship lane.  Switch
`LOFT_NO_SLICE_INTO`, trace `LOFT_TRACE_SLICE_INTO`; cells
`tests/scripts/a-slice-appended-to-a-place-is-sliced-into-it.loft`.  Site: `slice_into::rewrite`
(the scope pass).

```
  (R-SliceInto)'s transient clause
                 the same slice appended to a vector field of a value built outside the
                 store (`(R-Transient)`, a twin's `CBytes { value: bytes[a..b] }`), which the
                 IR form above has made `OpSliceVector(field, src, lo, hi, row)`, is the
                 bounds' statements and `loft_ta_vec_copy_range(field, src, lo, hi, size)`:
                 `[lo, hi)` clamped as `loft_vec_slice` clamps it, copied into the field's
                 own buffer, with no temporary store.  The element size of the slice must be
                 the field's; anything else keeps the slice.
```

**In words.**  A decoder's tree built outside the store holds no store vector at the place, so
the store form of this rule cannot fire there: each byte string would mint a store, slice
into it, copy the slice into the tree and free the store.  The copy from the source is the
one copy left.  pluginabi `check_request` 516 → 377 µs on gcc, 572 → 426 µs on clang, after
the range clause above (2.22× → 1.42× and 2.6× → 1.6× its twin).  No admitted site reads a
transient vector field yet (`(R-Transient)` declines an `OpGetField` of one), so no value shows
the copy; the cell `c10` of `tests/scripts/a-value-read-and-dropped-is-built-outside-the-store.loft`
runs it beside the text its site reads, under the sweeps' poison and ASan modes.  Switch
`LOFT_NO_SLICE_INTO` (both clauses: with the IR form off, the transient writer sees the slice
block, which it copies through a temporary).  Site: the `OpSliceVector` arm of the transient
writer (`src/c/body/transient.rs`), `loft_ta_vec_copy_range` (`src/c/loft_rt.h`).

### A slice of a parameter is read where it lies

```
  (R-SliceBorrow) a text LOCAL t whose every binding is a value slice s[a..b] (R-Slice-Value)
                  of a plain text PARAMETER s — not `&text`, not rebound by the body — or of a
                  local that itself borrows under this rule or (R-TextBorrow)'s store-read
                  clause, or (the WALK CLAUSE) of a walk variable (R-TextBorrow)'s walk or
                  versioned clause borrows, when t's every mention lies in that walk's loop
                  body — the word's bytes are replaced only at the loop's head, and the walk's
                  admission judged every writer of that body — and whose every mention is a text VALUE read by that clause's
                  reading (an operand at a `text` position, the source of a bind into another
                  slot, `size`, a comparison, a walk of its characters, its own release) —
                  never a rebind to a built text, an append, a `&t` link, a `&text` argument,
                  a tuple, a store, a return, a capture or a yield — is the `&str` the slice
                  answers: no `String` is built, and a slice of t reads the same bytes.  A
                  slice of a plain parameter names no store, so the store-read clause's store
                  condition is not asked of it.  Declines, keeping the copy: a slice of an
                  OWNED local (its buffer can grow under the borrow; the path condition is a
                  later clause), of a `&text` or rebound parameter, a record FIELD bound from
                  a slice (a store write), a generator.  The C views a slice whose source is a
                  VARIABLE that is itself a view (a parameter, a borrowed local): `loft_text_sub`
                  over it is a view of the same bytes; a slice of any other expression keeps the
                  copy, since the C may first copy that source into a statement temporary.
```

**In words.**  `t = line[2..5]` was `OpGetTextSub(line, 2, 5).to_string()`: the slice op
already answers a `&str` into the parameter, and the bind copied it into an owned `String`
for every script that cuts a field out of a line — the regex consumer's
`key = line[m.start..m.end]` (@PLN192), finding 002's tokenisers, every `find` followed by a
slice.  The parameter's bytes are the caller's for the whole frame, so the one condition that
makes a borrow of them wrong is the local escaping the frame or being written, which is what
(R-TextBorrow)'s reading already decides; the rule is that clause with a slice as one more
source.  No borrow checker stands behind the C's view, so a wrong admission — a slice of a
local that is appended to while the borrow lives — answers wrong; the planted
defect that widens the source to any text variable turns the emission pins red (2 of 3) while
every cell's VALUE holds.  Switch `LOFT_NO_SLICE_BORROW` (this clause alone;
`LOFT_NO_TEXT_BORROW` keeps the copy everywhere); trace `LOFT_TRACE_TEXT_BORROW=1`
names each local as "a slice of a parameter's or a walk's text" or its decline.  Cells
in `loft-suite` `rules/rewrites/R-SliceBorrow/` (`192-slice-borrow.loft` t1–t12, the
borrowed-text, escape and walk cells), both backends.
Sites: the slice arm of `hoist::borrowed_store_texts` (`plain_text_arg`, `slice_of`), the
store-condition skip beside the format clause's, `Output::slice_borrow_count` for the census.
What it does not do: the texts INSIDE a record — a `Match`'s `text`, a `Group`'s — are store
fields, which (R-DecodeView) answers with a span, not this rule.

### A character walk steps an ASCII byte in one move

```
  (R-CharWalk)   in `for c in T { … }` where T is a text VARIABLE, the walk's step — bind
                 `c` to the character at `c#after` and advance `c#after` by its width —
                 takes an ASCII byte other than NUL in ONE move: `c` is that byte and
                 `c#after` steps by one, which is exactly what the character read, the
                 width and the checked add answer for such a byte; every other byte (a
                 multi-byte lead, a continuation, a NUL — whose read notes a fault — or
                 an index at or past the end) takes the step as written.  And where no
                 statement of the loop writes T, the walk's null test — is T the null
                 text — is asked ONCE before the loop instead of on every iteration,
                 since nothing in the loop can change its answer; the size test stays
                 per iteration, because a body may grow T.  A generator declines
                 whole: its loop variables live on the state machine.
```

**In words.**  `for c in src` paid, per character, `text_character` (a bounds test, a
byte load, its own ASCII arm), a fault note, a CALL for the width the byte already told it,
a checked add, a `next <= index` guard, a content compare of the whole text against the
null sentinel, and a length test — 2.7 ns a character against the Rust twin's 0.6, with the
profile FLAT (`round-3.md` § W1: inlining the width or making the body's compares plain
moved nothing on its own; LLVM folded those already).  The fast arm is a re-spelling with
no condition: for a byte in `1..=0x7F` at an in-range index the step as written answers
that byte, width 1 and no fault, so the arm answers the same and the slow arm is the step
verbatim.  NUL is excluded on purpose — `text_character` answers it as the null character
and the walk's fault note fires, which the fast arm would silence.  The null test is a
CONTENT compare (`T != "\0"`) LLVM does not hoist past the step's calls; asked once it
costs one compare per walk, and the condition — T not written in the loop — is
`(R-LazySplit)`'s borrow condition over the loop's statements.  Switch `LOFT_NO_CHAR_WALK`; falsifier `LOFT_HOIST_VERIFY=1`,
whose checking form runs the step as written beside the fast arm and panics when the two
disagree, and keeps the per-iteration null test as an assertion.  Sites:
`hoist::char_walks`, `hoist::text_written` (shared with the lazy split's borrow), the bind
in `Output::output_set`, the guard in the `Loop` arm of `Output::output_code_inner`.

### A format appended to a text is written into it

```
  (R-FormatAppend) `x += "…{e₁}…{eₙ}…"` where x is a text VARIABLE (a local, a `&text`
                 parameter, a promoted return buffer) — lowered as a work text set to
                 the literal prefix, every literal and every hole appended to it, and
                 the work text appended to x — is the same appends made to x directly,
                 in order, PROVIDED no hole reads x (`x += "{x}!"` reads the text as it
                 stood before the statement, which only the work text gives it), x is
                 not one that may be absent (a `text?`, or the text of a `+` with an operand
                 that may be null: an absent text stays absent, and only the append of the
                 whole value asks) and
                 every part is a write of the format family on the work text (an
                 append of a text or a character, a formatted number, text or record).
                 A `for` hole, a part naming the work text anywhere but as its
                 target, and a FIELD or element destination keep the work text.  A
                 `&text` destination takes each write's STACK twin, the spelling
                 every write on such a target carries (the store-text instance of
                 the function reads it to write a linked field or element).
```

**In words.**  The work text existed to make the format a VALUE; appended and never read
again, it is a `String` cleared, grown and copied per statement — 13 ns a character in an
escape loop on native, against 3.4 for the push itself.  The value is unchanged by
construction (the same parts, in the same order, onto the same text) except where a part
reads the destination, which is the one decline the rule needs.

**BUILT** (`Parser::format_append_in_place`, `LOFT_NO_FORMAT_APPEND`; the
guard `tests/scripts/a-format-appended-to-a-text-is-written-into-it.loft` and the pin
`tests/format_append.rs`).
The stdlib's own `char_slice` takes it too.  The C also applies it where the parser left the
work text — `x = x + "{e}"` is lowered as an append of the format without the rewrite — in
`FnWriter::format_into_dest` (`LOFT_NO_FORMAT_INTO`): crawler `char_roundtrip` −28 %
instructions.

### A text call's result is read from its work buffer

```
  (R-BufferReturn) a call f(…, w) where f ANSWERS its `&text` work buffer w — every
                 `return` of f, and its tail, is w, a block whose last value is w, or the
                 null text (which the twin writes into w) —
                 is written as f's `__wr` twin, which fills w and returns nothing, and
                 the call's value is a VIEW of w.  That is what the text return is: the
                 caller's buffer holds the result (`scopes::free_vars`' buffer arm), and
                 the interpreter's call answers a view of it.  The view is read within
                 the statement the call stands in, and nothing else writes w there:
                 each call site is handed a buffer of its own (`caller_text_buf`'s
                 `__work_c<N>`, one per site per function), a later operand of the
                 statement cannot run this site again, and a recursive call fills a
                 buffer of its own frame.
                 THE BIND CLAUSE: where w is the call site's OWN buffer — the default
                 reference `{ w = ""; ref(w) }` the call was given, which nothing reads
                 after it — and the statement binds the value to a text target, the
                 target takes w's buffer rather than a copy; the next call at the site
                 starts w empty, as it does anyway.  A buffer the caller was handed
                 (its own `&text` parameter passed down) is never taken.
                 A callee whose signature the twin does not take, and a buffer argument
                 that is not a plain place, keep the copy.
```

**In words.**  A function returning a text writes it into the buffer its caller hands it; the
C then copied that buffer into a second text to return it by value, so every text-returning
call paid one whole-text copy on the way out, and a bind of the result paid nothing more only
because it moved that copy.  Read from the buffer, a result passed on, compared or appended
costs no copy, and a bound result costs none either.  The self-hosted interpreter's text read
(`crt::slot_text`, a text made from bytes and pushed on its stack, with a `return null`) loses
one of its whole-text copies.  Switch `LOFT_NO_BUFFER_RETURN=1`; census `R-BufferReturn`,
`R-BufferReturn/bind`.  Guard
`tests/scripts/a-text-call-result-is-read-from-its-work-buffer.loft`.  Sites: the
`@FR-R-BufferReturn` arms of `c::body` (the call and the text bind), `Cx::work_return` and
`answers_buffer` in `c::body::transient`.

### A text copied byte by byte is one append

```
  (R-ByteCopy)   `for i in lo..hi { buf += [t.byte_at(i) as u8] }` — a counted range over
                 `i` whose body is the one push of `t`'s byte at `i` into a byte vector
                 `buf` stored raw, the byte masked with 255 or not, `t` a text variable
                 and the bounds pure (a literal, a variable, `size(t)`) — is ONE append
                 of the bytes `[lo, hi)` of `t` behind the guard
                 `0 <= lo && lo <= hi && hi <= size(t)`, the loop as written running for
                 every range the guard refuses (an index past the text reads its null,
                 and the loop pushes what it always pushed).  A second statement in the
                 body, a text that is a field or an element, a destination whose element
                 is not a raw byte, and a bound that is any other call keep the loop.
                 THE VECTOR CLAUSE: `for i in lo..hi { buf += [v[off + i] ?? d] }` (or
                 `v[i]`, `i + off`) over a byte vector VARIABLE `v` whose element is
                 `buf`'s, `off` a literal or a variable, `d` a literal — is ONE slice
                 append of `v[off + lo .. off + hi]` behind `0 <= off && 0 <= lo &&
                 lo <= hi && hi <= len(v) - off`.  `buf` may be any vector, `v` itself
                 included: the guard reads `len(v)` once, every index the loop reads
                 lies below it and every push lands above it, so the loop reads only
                 elements present at entry — the span the append snapshots.  A raw
                 byte read in range is never null, so `?? d` never fires inside the
                 guard; outside it the loop runs as written (a negative index counts
                 from the end, one past the end reads null and pushes `d`).  An element
                 of any other kind — `integer`, `float`, a narrow bias — can hold the
                 null its `?? d` replaces, and keeps the loop.
```

**In words.**  A binary encoder copies a text payload into its byte buffer one byte at a
time because that is the only spelling the language offers; the per-byte read, mask and
push cost 4.3 ns a byte against a block copy.  The append grows the vector the way the push
grows it (`vector::append_bytes`, one home with `vector_append`'s doubling), because a
reservation to the exact length reallocated on every chunk.

The vector clause is the decoder's half of the same copy: `bs += [bytes[pos + k] ?? 0]` is
how a reader takes a byte string out of its frame, and the guard makes the slice exactly the
bytes the loop pushes.

**BUILT** (`src/byte_copy.rs` after the compaction pass, `LOFT_NO_BYTE_COPY`;
guards `tests/scripts/a-byte-wise-text-copy-is-one-append.loft` and
`tests/scripts/a-byte-range-of-a-vector-copied-one-at-a-time-is-one-append.loft`, pin
`tests/byte_copy.rs`).

### A run of one constant is one repeat fill

```
  (R-RepeatRun)  four or more consecutive pushes of the SAME literal into the SAME target —
                 `[c, c, c, c, …]` spelled out, the target a local or a field path over one
                 with literal operands, the element at least four bytes (`float`,
                 `integer`, `single`, `i32`), the literal compared by its bits — are the
                 repeat literal `[c; n]`: the reservation `OpPreAllocVector(target, n,
                 size)` (which claims n elements for an ABSENT vector and leaves one that
                 exists alone), one push of the template, and `OpAppendCopy(target, n, tp)`,
                 which copies the vector's LAST element — the template — `n - 1` more
                 times.  Elements appended before the run stay where they were.  A shorter
                 run, a narrower element, a computed value or target keep the pushes.
```

**In words.**  A matrix or a buffer zeroed by its literal is spelled with every element, and
each push paid a capacity test and a length bump, and a fresh vector grew partway.  The
repeat literal already fills by doubling block copies; this gives the spelled-out form the
same lowering.  **BUILT** (`src/repeat_run.rs`, scope pass, `LOFT_NO_REPEAT_RUN`; guard
`tests/scripts/a-run-of-one-constant-is-one-repeat-fill.loft`, pin `tests/repeat_run.rs`).

### A byte run read once as text is never built

```
  (R-TextRun)    `t: vector<u8> = []; for i in lo..hi { t += [v[off + i] ?? d] }; …;
                 x = text_from_bytes(t)` — a byte vector declared empty immediately
                 before a copy `(R-ByteCopy)`'s vector clause admits, and read once as
                 text as the direct value of an assignment — is never built on the
                 guard `g` of that copy: the declaration and the copy run only under
                 `!g`, and the read is `if g { x = text_from_byte_range(v, off + lo,
                 off + hi) } else { x = text_from_bytes(t) }`.  `g` is evaluated twice,
                 so every statement between the copy and the read may only read, mint
                 the frame's hidden return buffer or write a scalar field of it, and
                 assign no variable `g` reads.  A second mention of `t`, a mention of its
                 wrapper other than its declaration and its frees, a vector that is not
                 empty before the copy, a read that is not an assignment's value, and a
                 read under a loop keep the vector.
```

**In words.**  A decoder takes each text out of its frame by copying the bytes into a vector
and converting it, so every text cost two objects — the vector's wrapper and its element
record — claimed, filled and released only to be read once.  The range read decodes the same
bytes with the same conversion (`String::from_utf8`, invalid bytes answering `""`), so on the
guard's path the text is identical and neither object exists; the frees of the wrapper the
path never claimed pass a null by.  The choice sits above the assignment, not inside it,
because a text native assigned to its destination is lowered destination-passing and must be
the assignment's direct value.

**BUILT** (`src/text_run.rs`, called by `src/byte_copy.rs` on the copies it just guarded;
`LOFT_NO_BYTE_COPY` turns both off; guard
`tests/scripts/a-byte-run-read-once-as-text-is-read-in-place.loft`, pin `tests/text_run.rs`).

### A vector copied element by element is one append

```
  (R-VecCopy)    `for e in V { t += [e] }` — the forward walk of a vector PLACE V (a
                 local, or a field chain over one) whose body is the one push of the
                 loop value into t, the element a kind whose read and push are exact
                 inverses on the stored bytes (`integer`, `i32`, `float`, `single`,
                 `boolean`, an enum, `character`, a raw byte at the push's own bias),
                 V's element t's element — is `t += V`, where t is EXCLUSIVE: a local,
                 or the frame's hidden return or work buffer, every binding of which is
                 the field of a store minted in this frame.  A parameter destination —
                 a `&` link, a by-value vector — is not exclusive: a caller can hand V
                 in as t, and the walk then grows what it walks where the append takes
                 it once.  A second statement, a transformed value, an element that owns
                 heap or reads through a null sentinel, a source that is a call or a
                 slice, and a destination of another element width keep the loop.
```

**In words.**  "A copy of this buffer, then more" has no one-statement spelling a library
author reaches for first, so it is written as the walk — and the walk paid an element read,
a length re-read and a push per element.  Nothing in the body can move V's length, because
no push into an exclusive t reaches V, so the walk visits every element in index order
exactly as the append copies them.  No guard is needed: the conditions are all static.

**BUILT** (`src/vec_copy.rs` after the byte-copy pass, `LOFT_NO_VEC_COPY`; guard
`tests/scripts/a-vector-copied-element-by-element-is-one-append.loft`, pin
`tests/vec_copy.rs`).

### A fixed-width integer read is typed at its site

```
  (R-TypedRead)  `OpReadFile(f, OpCreateStack(t), n, τ)` into an `integer` local t, where
                 τ is a fixed-width integer and n its width — `integer` / `long` 8 signed,
                 a byte or short type 1 or 2 with the sign its range gives, a 4-byte type
                 signed — reads through the same format test, `#after` and handle as the
                 generic read, decoding W = n bytes at sign S fixed at the site, the bytes
                 taken by value.  A short read leaves t unchanged and `#after` where it
                 was, as the generic read does.  `boolean`, `character`, text, a
                 float, a collection, an n that is not τ's width and a slot that is not an
                 `i64` local keep the generic read.  Native only; the interpreter's read is
                 the reference the guard compares against.
```

**In words.**  The generic read asked, per call, whether τ is text and which width and sign
it decodes, and copied the bytes through a slice on the stack — facts the site has at
compile time, and a reload that stalled on the bytes just written.  The decode is the
generic one's, arm for arm, so the answer cannot differ; what moved is when it is decided.

**BUILT** in the C (`src/c/body/files.rs`, runtime `loft_io.h`; `rule_tags.py sites
@FR-R-TypedRead` lists the sites; guard `loft-suite/rules/rewrites/R-TypedRead/a-fixed-width-integer-read-is-typed-at-its-site.loft`).

**The float clause** (C, @PLN219).  `OpReadFile(f, OpCreateStack(t), 8, float)` into a float
local `t` is typed the same way: the eight bytes in the file's byte order, decoded as the
generic read decodes a `float` (`loft_f64`), a short read leaving `t` and `#after` as they were.
So `(R-FileHold)` admits a loop of float reads, which read through the held cursor
(`loft_fcur_readf`).  A `single`, and a float into a slot that is not a float local, keep the
generic read.  Measured: hex_field `doc_read` 8.64× → 3.84× Rust (C) — the per-value `fread`
with its lock and `ferror` was half the routine.  Guard
`loft-suite/rules/rewrites/R-TypedRead/a-float-read-is-decoded-at-its-site-through-a-held-cursor.loft`.

### A loop that alone sees its file holds the cursor

```
  (R-FileHold)   In a loop L and a variable f of type `File`: when f is the ONE variable
                 named in L whose type can hold a `File` — the type itself, a record with a
                 `File` field at any depth, a collection or tuple of one, a function value,
                 an iterator, a struct-enum — and every mention of f in L is the file
                 operand of an `(R-TypedRead)` read, and L holds no call through a function
                 value, no function value built, no `yield` and no parallel body, then the
                 reads of f in L move `#offset` and `#after` in two locals, and f's record is
                 given both when L is left: at its end, a `break`, a `return` out of it and
                 an unwinding panic alike.  Each read decodes as `(R-TypedRead)` does; a
                 short read leaves its local unchanged and `#after` where it was.  While f's
                 record names no open handle or no position — a file not read yet, an
                 absent one, a directory — nothing is held: the read goes through the
                 record, which opens the handle, and the hold begins after it.  A loop
                 inside L reads through L's hold.  Native only.
```

**In words.**  A read moves the cursor in the `File` record: it resolves the record's store,
reads its format, handle and `#after`, and writes `#offset` and `#after` back, per value.  What
makes those writes necessary is somebody else looking at the record between two reads, and
that is a question about TYPES: a `File` record is reached through a value whose type holds a
`File`, and a call reaches only what its arguments reach.  So when f is the only such value the
loop names, and the loop names it only to read, nothing in the loop — a callee included — can
ask for the cursor, seek, write or close the file, or free the record; the record is observed
again at the earliest when the loop is left, and it is correct there.  The gate counts, it does
not search: a second `File` variable declines even when it is another file, since two
parameters may name one record.  The holder is a guard value whose drop writes the record, so
no way out of the loop is a case the generator enumerates.

**BUILT** (`lower::file_hold` the gate, `src/c/body/files.rs` the loop's block and the read,
runtime the held cursor in `loft_io.h`; `LOFT_NO_FILE_HOLD=1`).  The falsifier is
`LOFT_HOIST_VERIFY=1`: every held read and the drop assert that the record still says what
it said when the hold began.  The reader that stands behind a one-statement helper
(`read_one(bf)`) is in the loop by `(R-InlineLeaf)`'s reader clause, on the builds that run
the IR rewrites.  Guard `tests/scripts/a-file-read-loop-holds-its-cursor.loft`, pins
`tests/file_hold.rs`.

### A record of fixed-length vectors travels as a value

```
  (R-Apart)      A value the compiler proves is never observed as a store value may be held
                 in a representation of the compiler's choosing — no DbRef, no identity, no
                 release a program can see — from its construction to its first BOUNDARY,
                 where the ordinary store constructor converts it into the value the
                 unrewritten program holds.  Every use between the two answers what the
                 store path answers, faults and their reports included (H-Index,
                 H-WriteOOB).  Instance 2, a RECORD OF FIXED-LENGTH FLOAT VECTORS: a struct
                 whose every field is a `vector<float>` is a `[f64; N]` per field when every
                 construction of it in admitted code builds each field as a literal of one
                 length.  A TWIN of a function answering such a record through its buffer
                 takes its record parameters as values, its numbers as themselves, and
                 answers the value; it exists when every variable of the type in its body is
                 apart or dead and every `return` answers an apart value.  In any body, a
                 component of such variables — joined by the calls that build one from
                 another, the buffers handed to those calls, the frees and aliases between
                 them — is apart when each mention is a construction, an element read or
                 write, a length, a twin call's destination or record argument, a free, a
                 null init or a `return`; a `return` from a body that is no twin converts the
                 value into the function's buffer.  Such a body is rewritten only when it calls
                 a twin: it is emitted with the vector hoists off, which a body that only builds
                 or writes a value in place would pay for in its store reads.  A record parameter is apart only in a
                 twin and only when nothing writes it; a variable only ever a twin call's
                 buffer, an alias, a null init or a free is DEAD and emits nothing.  A
                 component with any other mention stays in the store, and so does every
                 component of a body with a `yield` or a parallel block.  Native, and not in
                 a build that ships the live tier.  Instance 3, a `vector<float>` LOCAL: a
                 local, or a work-buffer parameter (`R-WorkBuffer`, whose incoming content the
                 body never reads), is an inline buffer with a heap spill when each mention is
                 its empty init, a push, a reservation, an element read or write, a length, a
                 `clear` or a free, and each variable serving it — the store a local is minted
                 into, the save of a work buffer's incoming value — has no other mention.
                 Nothing of it crosses into the store, so this instance needs no plan of the
                 whole program and is made in every native build.  Instance 4, a RECORD OF
                 RECORD VECTORS: a struct whose every field is a vector of a struct of
                 scalar fields (`integer`, `float`, `boolean`) is one byte buffer per field
                 in the element's own layout, kept across a loop's iterations, when it is a
                 local of a body (the OWNER) whose every mention is its null init, its mint,
                 a field emptied, a PUSH GROUP — the element minted on a field, every field
                 of the element written once, the element finished, the element named by
                 nothing else — a field's length, an argument of a TWIN, or its free, and it
                 reaches at least one twin.  A twin `n_<f>__apr` takes the parameter as a
                 reference to the value; it exists when every mention of that parameter is a
                 field's length, an argument of a twin (greatest fixpoint over the calls),
                 or the copy of an APPEND GROUP — the BOUNDARY, where the bytes are written
                 into fresh blocks of the appended element, or under `(R-HandOver)`'s
                 rotate clause into the oldest element's blocks.  Nothing writes the
                 parameter and nothing returns it.
```

**In words.**  The store protocol is for data that lasts.  A matrix built, multiplied and
rebound a hundred thousand times, and read once at the end, pays it per product: a buffer
refilled with zeros, three vector headers derived, every element read through a bounds test,
the two buffers exchanged.  None of that is observable while the value stays among the
functions that build it, read it and hand it on, so those functions get twins that work on a
Rust array, and the store sees the value once — where a function returns it to a caller that
keeps it.  The length is a fact about the TYPE: every admitted construction must agree on
it, and nothing the plan admits changes it (a push is no admitted mention), so an apart
parameter has the layout its twin assumes.  A read out of range reports exactly what the store
path reports (`Stores::index_or_raise_runtime`, the one definition) and answers null; `v[i]?`
answers null quietly.  The fallback costs the rewrite, never a value: a mention the gate does
not name keeps its whole component in the store, and an apart value is a distinct C type,
so a mention the emitter fails to rewrite is a type error in the generated C.  A build that ships the live
tier has no plan, since a twin's call would run the native body of a function flipped to the
interpreter.  A twin and a body holding a region are emitted with the vector hoists off, so no
loop in them plans a header, a base or an address on a variable the apart value replaced.

Instance 4 is the frame-local half of `(R-HandOver)`'s division: a value BUILT each iteration,
read by one callee and copied into a collection that keeps it, never needs a record of its own.
Its element bytes are the bytes the store would hold — each field written by the op the store
path runs, in the element's layout — so the boundary is a byte copy into the blocks it claims
(or reuses), and no field is left to a default: a push group that does not write every field
of the element declines, because the store path would have prefilled it.  The buffers are
cleared, not freed, at the mint of each iteration, so after the first iterations the build
allocates nothing.  Priced on dryopea `truncate_to` (the driver's `e` and `history_push`
edited by hand): 44.2 → 16.6 µs, −62.5 %, ≈ 1.2× the Rust twin.

An inline vector answers what the store's vector answers — empty at its init, an index from
the end, an index out of range reported or, for `v[i]?`, null — and its loops plan no header,
push header or base on it: the loop verdict (`Output::compute_loop_hoist`) drops every path
rooted at it, and a loop whose only growth was such a vector grows no store.

**BUILT** (`opt::apart` the gate, `src/c/body/apart_value.rs` the twins, the regions and the
boundary; instance 3: `lower::apart_vector::roles` the gate, runtime `loft_apvec`
(`loft_keyed.h`); instance 4: `lower::apart_records::plan` the gate, `src/c/body/apart.rs` the
owners, the `__apr` twins and the boundary; `rule_tags.py sites @FR-R-Apart` lists every site;
`LOFT_NO_APART=1` all, `LOFT_NO_APART_VECTOR=1` instance 3, `LOFT_NO_APART_RECORDS=1`
instance 4, `LOFT_TRACE_APART=1`).  Instance 4 measured on dryopea `truncate_to`: 43.8 →
25.6 µs (−41.7 %, ≈ 1.9× the Rust twin); `reload_and_record` −3.0 %.  The hand price's 16.6
µs inlined the boundary with the layout's constants; the built form asks the element type's
plan at run time.  Instance 4's guard `tests/scripts/158-apart-records.loft`, its pins
`tests/apart_records.rs`; like instance 2 it is made only where no live tier ships
(`--ship`).  The C takes instances 2, 3 and 4 from the same plans, in every C build (it has no
live tier), and declares no apart value as a record — `expr` answers its C value, so a mention
no clause rewrote is a C type error, never a wrong value.  Instance 2 (`c::body::apart_value`):
a `loft_ap_<T>` struct of `double[N]` fields; an `__apv` twin answers it through `loft_apo` and
takes record parameters as `const` pointers; a region's `return` is `loft_ap_store`, the
constructor's steps into the function's buffer.  Instance 3 (`c::body::apart`): a `loft_apvec`
of 64 inline elements and a spill the frame frees with its texts; only the paths rooted at an
apart value lose their headers and windows (`mesh_emit` −4 % / −6 % instructions under GCC /
Clang).  Instance 4: each field a `loft_text` byte buffer, an `__apr` twin taking them, and
the boundaries `loft_apart_write_fresh` and `loft_rotate_from_parts` (`truncate_to` −72 %
under GCC, −70 % under Clang).  The C's elements answer what its store path answers: an
index out of range reads null and writes nothing, without the report native's makes.  Not admitted yet: an
element or a field of another type, `len(v)` spelled through the stdlib wrapper, a twin's
text or record-of-another-type parameter, `return g(…)` forwarded through a hidden buffer.
Guards `tests/scripts/a-record-of-fixed-vectors-travels-as-a-value.loft` (`@falsify-tier:
ship`) and `a-local-float-vector-lives-in-an-inline-buffer.loft`; pins and both
out-of-range reports `tests/apart_value.rs`.  Design:
[APART_VALUES.md](../APART_VALUES.md).

### A walk of a scalar literal builds no vector

```
  (R-LiteralWalk) `for x in [e₀, …, eₙ₋₁] { … }` — a `for` whose iterable is a vector
                 LITERAL of 1..=16 items of one scalar element type (`integer` of any
                 width, `float`, `single`, `boolean`, `character`; an item a later item
                 widened counts at the widened type) evaluates each item once, in source
                 order, into its own scalar temp before the first iteration, and walks
                 the temps by a counted select: the loop variable at step i is temp i,
                 `x#index` is i, and the walk ends after step n−1.  No vector is built,
                 on either backend.  A `rev(…)` around the literal, a `par` walk, a
                 `[v; n]` repeat, a text, record or tuple item, and seventeen or more
                 items keep the vector walk.
```

**In words.**  "For each of these three" is written as a walk over a literal —
`for i in [tri.a, tri.b, tri.c]` — because that is the spelling the language offers, and
the literal cost what a vector costs: a buffer reset (or a mint), a reservation, one append
per item, and a length and an element read per step through the store, per execution of the
loop.  The values are fixed before the loop starts on the vector form too (the literal is
built, then walked), so holding them in scalar temps changes no value, no order and no count;
the select is what the vector's element read was, on a bound the compiler knows.  A body
that writes the loop variable writes its own copy either way, and a body that writes an
item's SOURCE after the loop began never reached the built vector either.  Both backends
take the lowering at parse time, which makes their agreement no evidence — the guard's cells
are hand-computed and the switch is the A/B.

**BUILT** (`Parser::literal_walk` at parse time, `LOFT_NO_LITERAL_WALK`; guard
`tests/scripts/a-walk-of-a-scalar-literal-builds-no-vector.loft` — 21 cells, falsified by a
one-off in the select, which the order-sensitive cells catch and the plain sums do not — pin
`tests/literal_walk.rs`).  mesh3d's `mesh_to_floats` (`for i in [t.a, t.b, t.c]` per
triangle): **2.85 → 1.84 ms per op, 15.8× → 10.5× of Rust** on this box, same hash; the
census loses the literal's own loop buffer, header and complete write in every program that
carries the two mesh3d walks, and gains the walk.  Building it surfaced a defect in the
literal itself: `[1, 2.5, 4]` in an iterable position converted the WIDENING item through
an integer conversion and left the earlier `1` an integer under a float vector (an
assignment's variable type repaired it on the second pass, so `v = [1, 2.5, 4]` was right
and `for f in [1, 2.5, 4]` read 2.5's bits as an integer) — fixed at the coercion site, cell
c21 keeps the vector form of it.

### A lookup by one integer key takes the typed entry

```
  (R-TypedKeyed)  c[k] where c's type is `hash<T[f]>` — a HASH, with exactly ONE key
                  field, of an integer width the hash's pre-resolved equality lists
                  (`integer`, `long`, `i32`, the unsigned 4-byte form) — is emitted
                  as the typed lookup `OpGetHashLong(c, type, k)` with `k` handed over
                  as the integer it is.  It answers what `OpGetRecord(c, type, [k])`
                  answers, by construction: the same digest of the same value under
                  the table's seed, the same home bucket, the same walk to the first
                  empty bucket, the same equality on the key field; and everything
                  that is not that plain answer — a holder with no record, an ABSENT
                  collection, a miss on a collection a lazy source is bound to — is
                  handed to the general entry with the same key, so there is no case
                  the two can answer differently.  Every other collection kind
                  (`index`, `sorted`, a vector), a compound key, and a width the
                  pre-resolved forms do not list keep the general call.
                  The TEXT clause: a single `text` key is emitted as
                  `OpGetHashText(c, type, k)` with `k` handed over as the text, hashed
                  as the general entry hashes a `Content::Str` (`keys::str_hash`) and
                  compared against each entry's key text in place (`hash::find_str`),
                  under the same exits.  The COMPOUND clause: two to four `integer` /
                  `long` parts are emitted as `OpGetHashInts(c, type, [k₁, …])`, hashed
                  as the general entry hashes their `Content::Long`s (`keys::ints_hash`)
                  and compared part by part (`hash::find_ints`).
                  The REMOVAL clause (C): `c[k] = null` — `OpHashRemove(c, OpGetRecord(c,
                  type, 1, k), type)`, the lookup on the removal's own collection by one
                  pure path, a single integer key, no lazy source — removes from where
                  the typed walk finds the key: one walk where finding the record and
                  removing it by its digest took two.  A miss changes nothing; an inline
                  table and a locked store take the general removal of the general find.
```

**In words.** `(R-Escape)` is not needed here — nothing is removed or reshaped, the
lookup is the same lookup.  What changes is how much of it is re-derived per call.  The
general entry is handed a slice of tagged key values and a type number, and learns from
them, per lookup, what the schema said once at generation time: that the collection is a
hash (a dispatch over its type row), that the key is one integer (a `Content` built to be
matched apart, a pre-resolved key chosen and then re-dispatched per bucket).  After the
walk itself was cut to ~1.2 buckets a lookup (`bench/portal/analysis/keyed.md`, L5) that
prologue had become most of a lookup: 613 instructions, of which the hash and the walk
are about 250.  The typed entry is the table's header reads, the digest inline, and the walk compiled for the key's kind.  The condition is read off the schema the emitter already
bakes type numbers from (`Output::stores`), and the runtime re-reads the key's position
and kind from the same row, so the emitter asserts only the SHAPE (hash, one key, integer)
and never an offset.  Switch `LOFT_NO_TYPED_KEYED`.  The falsifier is
`LOFT_KEYED_VERIFY=1`, which answers every typed lookup through the general entry as well
and panics where the two differ (a typed lookup sabotaged to hash the wrong value fails
the native run of the cells, panics under the verify naming both answers, and passes
under the switch).  Cells `tests/scripts/158-keyed-fast-paths.loft`; pin
`tests/keyed_fast_paths.rs::a_hash_lookup_by_one_integer_key_takes_the_typed_entry`.
Sites: the C's keyed lookup (`src/c/body/keyed.rs`, `loft_keys.h`), `hash::find_long` on the
interpreter.  The APPEND half is `(R-KeyedEntry)`
below, for an element that owns no heap.

**The removal clause.**  An LRU's eviction, `c.nodes[old] = null`, found the record by its key
and then `loft_h_remove` found its bucket again by the record's digest.  Site
`FnWriter::keyed_remove`, runtime `loft_hash_remove_i64` over `loft_h_remove_at` (the shift
half of the general removal); census `R-TypedKeyed/remove`; the falsifier is
`-DLOFT_KEYED_VERIFY`, under which every typed removal re-asks the general lookup and stops
the run where the two disagree.  With `(R-SameRead)`'s filed clause, a memo of the last integer
digest and inlined reference accessors, bench 23 `lru_mixed` on the ship lane: gcc-16 3.46× →
2.63×, clang 3.19× → 2.52×.  Guard
`loft-suite/rules/rewrites/R-TypedKeyed/a-keyed-removal-starts-where-the-key-is-found.loft`;
the filed clause's (`FnWriter::filed_record`, census `R-SameRead/filed`)
`loft-suite/rules/rewrites/R-SameRead/a-lookup-of-the-key-just-filed-is-the-record.loft`.

**The insert, in the C runtime.**  `loft_hash_insert` files a record under one integer key in
ONE probe (`loft_h_insert_int_fast`) when the table is tagged, holds arena or record entries,
is not due to grow, and the walk from the key's home meets an empty bucket before the key or
the record itself.  It writes what the general path writes there (`loft_h_probe_for_insert`'s
free bucket, then `loft_h_add_at` without a grow).  A duplicate, the record already filed, a
grow, an inline table or a locked store take the general path.  The falsifier is
`-DLOFT_KEYED_VERIFY`: after each one-probe insert the general lookup must find the record it
filed, or the run stops naming both.

### Several keyed operations on one hash share one decoded table

```
  (R-TableHandle) the keyed operations of one function on one hash place P — a variable,
                  or a field chain over one, of a hash with ONE 8-byte integer key whose
                  elements a link can name (records of their own, a tagged table) —
                  share a table handle when two or more of them name P, or one sits in
                  a loop: the lookup, the length, the typed removal and the insert.  The
                  handle holds P's decoded table (claim, slot count, seed, entries) and
                  answers only while P is the place it was resolved for, P's store has
                  the table generation it was resolved under, and P's collection slot
                  names the claim it was resolved from; any other use resolves it again,
                  and a table it does not cover (absent, inline, untagged) takes the
                  general operation.  Every runtime path that changes a table's claim,
                  size, slot width, entry kind, seed or entry directory, or replaces a
                  store's content, gives that store a new table generation.
```

**In words.**  Every keyed operation re-derived its table from the record before it probed —
the collection slot, the claim, the header, the seed, the entry directory — and bench 23's
`put` makes four on `c.nodes`.  Only a hash of linked elements takes a handle: an element the
table owns lives inline, a table the handle does not cover, and a handle there only adds its
check to the general operation.  The handle is checked, not proved: it is never wrong, only
stale, so the writer's one decision (which operations share a handle) is about speed, and no
statement between two uses has to be shown to leave the table alone.  What the check rests on
is the generation: a table emptied and made again can take the freed claim number with a new
seed, and a store freed and made again takes the same slot and the same layout, so the slot
check alone passes a stale handle.  `loft_h_set_header` is the only writer of the header
fields, and it, `loft_h_install_table`, store creation and in-place clear (`loft_st_init`),
`loft_st_resync`, binding a store to a file and `loft_swap_in` give the store a new generation.
The handle's address never leaves the inlined code (helpers are handed copies): escaped, the
compiler reloads every field after each call and the handle costs more than it saves.  Switch
`LOFT_NO_TABLE_HANDLE`; census `R-TableHandle` (one per handle declared); the falsifier is
`-DLOFT_KEYED_VERIFY`, under which every live handle is compared with a fresh resolve.  Cell
`tests/scripts/159-table-handle.loft` (t9 falsified: with no generation a stale handle hashes
the new table's keys with the old seed, 233 for 250); guards `tests/table_handle.rs` (no raw
header write, every store-content replacement classified; the writer's sharing pinned).  Sites:
`src/c/body/table_handle.rs` (`places`, `FnWriter::table_handle`), the four emission sites in
`src/c/body/keyed.rs`, `loft_hh` in `src/c/loft_hash.h`, `loft_h_reshaped` in
`src/c/loft_store.h`.  Design: `bench/portal/analysis/table-handle.md`.

### A keyed insert writes the entry its key names

```
  (R-KeyedEntry)  c += [T{k: e₀, f₁: e₁, …}] where c is a `hash<T[k]>` with ONE key of
                  `integer` width — or two to four `integer` parts — and T owns no heap; or ONE `text` key that is the only
                  heap T owns, every other field a plain value: the overwrite never
                  writes the key (the entry found carries the same text, a fresh one has
                  it written by the probe), so nothing is stranded — no linked group holds T's records
                  (`@FR-Col-Group`), and the literal writes EVERY field of T — the plain
                  claim (`OpNewRecord`), field writes and file (`OpFinishRecord`) — is
                  emitted as: the values e₀ … eₙ evaluated in source order into temps,
                  then ONE probe for e₀ that answers the entry already under that key or
                  a fresh one, its key written and filed in the bucket the probe ended
                  on, then the other temps written into that entry.  A repeated key
                  therefore overwrites the entry it finds: what `(Col-Insert)`'s
                  replacement leaves (every field of the new record, under the same key,
                  in the same bucket), with no slot claimed and none released.
```

**In words.** The plain form builds the record before it knows whether its key is
present, so a repeated key costs a claimed arena slot, zeroed and written, then the probe,
then the old entry released.  The rule asks the key first.  The order the program sees is
the plain form's: its values are evaluated while its entry is claimed but not filed, and
nothing a value can read sees an unfiled entry, so evaluating them before the probe
changes no value.  A held view of the old entry is not a witness either, because a view
taken while its collection grows is copied out (the advice says so).  Hash iteration runs
in key order through a sorted snapshot, so where the entry sits is not observable.  Where a
snapshot of the collection is LIVE, `Stores::keyed_entry_long` takes the general path at run
time so `(I-Snapshot)` updates `live_scratches` (`replace_in_scratches`) and any rehash updates
every live snapshot, and also where the collection has no table yet: it claims, writes the key
and files
the record through `record_finish` first, which a hash may do because it places an entry
by its key alone.  The heap-free condition is what makes an overwrite release nothing: a
replaced text or vector would otherwise be stranded.  A miss pays one walk and the arena
index the claim answers (no `arena::index_of` scan to recover it), so new keys gain too:
gridmesh `field_add_cell` 22.97 → 15.06 ms, `build_index` 10.16 → 7.49 ms (hand price of
the repeated-key half alone −26 %).  Switch `LOFT_NO_KEYED_ENTRY`.  Falsifier
`LOFT_KEYED_VERIFY=1`, which looks every answered entry up again through the general
entry and panics where the two differ.  Decided and applied in the IR, for every backend
(`opt::keyed_entry::rewrite_program`): the values staged into temporaries, then `B =
keyed_entry_ints(c, tp, fld, k₁, …)` or `keyed_entry_text(…)` — stdlib declarations, one
`OpStaticCall` on the interpreter, `loft_keyed_entry_ints` on the C — then the other fields written into `B`.  A text key is
read at the probe, so the IR admits one only when it is a literal or a variable no later
value rebinds.  Cells
`loft-suite/rules/rewrites/R-KeyedEntry/a-keyed-insert-writes-the-entry-its-key-names.loft`,
`tests/scripts/a-keyed-insert-stages-its-values-before-the-entry-is-found.loft`.  Sites:
`opt::keyed_entry::site` (the admission), `opt::keyed_entry::rewrite_program`,
`Stores::keyed_entry`, `Stores::keyed_entry_long`, `hash::entry_long`.

```
  (R-KeyedEntry)'s subscript clause
                  c[e₁, …, eₘ] = T{f₁: v₁, …} where c is a `hash<T[k₁, …, kₘ]>` whose
                  1 ≤ m ≤ 4 key parts are each of `integer` width, T owns no heap and no
                  linked group holds its records, `(R-InPlaceLiteral)`'s keyed clause admits
                  the assignment, and the literal writes, through scalar setters, every
                  field of T that is not a key part — is emitted as: the values evaluated
                  in source order into temps (that clause's staging), then ONE probe for
                  (e₁, …, eₘ) that answers the entry already under that key or a fresh one
                  filed with every part written, then the temps of the fields that are not
                  key parts written into it.  Decided and applied in the IR, for every
                  backend (`opt::keyed_entry`'s subscript form over
                  `opt::keyed_place::site`): the entry is a fresh variable, so the
                  literal's buffer is never minted and its frees see null.
```

**In words.** The keyed clause it replaces removes the entry under the key, claims a fresh
one, writes the literal into it and then the SUBSCRIPT's key over the literal's key fields
(`set_key`), so the entry always carries the subscript's key whatever the literal says.
The entry this clause answers carries that key already, found or filed, so the literal's
writes to key fields are dropped and the rest is the overwrite `(R-KeyedEntry)` argues
above: heap-free, every other field written, nothing of the old entry left.  The probe's
digest is `keys::ints_hash` over the parts, which is `keys::hash` over a record carrying
them, so a lookup by either route walks the same buckets.  `Stores::keyed_entry_ints`
takes the two-probe path at run time where `keyed_entry_long` does: no table yet, a
snapshot of the collection live.  dryopea `mapfile_to_painted` (`w.painted[q, r] =
PaintedHex{…}`) 4.76× → 2.81×, with the runtime changes beside it
(`bench/portal/analysis/over-9x.md`).  Same switch, same falsifier.  Cells
`tests/scripts/a-hash-written-by-a-compound-subscript-keeps-every-entry.loft`.  Sites:
`keyed_entry::subscript_keys` (the admission), `Output::output_keyed_entry_subscript`,
`Stores::keyed_entry_ints`, `hash::entry_ints`; in the C, `FnWriter::keyed_in_place`,
`loft_keyed_entry_ints`, `loft_h_entry_ints`.  Cell
`loft-suite/rules/rewrites/R-KeyedEntry/a-subscript-literal-is-staged-then-written-into-the-entry-one-probe-finds.loft`.

### A result vector adopts the return buffer

```
  (R-RetAdopt)   a function VALUE-returning a plain vector through a hidden buffer
                 (the shape-A ABI: a separate `__retbuf` attr; a borrow return
                 delivers nothing and declines), whose EVERY delivery into that
                 buffer sources ONE result local — bound once from its own
                 witness, never rebound, never captured, the buffer serving
                 nothing else, every Clear+Append delivery inside its
                 `one_buffer_vec_copy` block — has that local ADOPT the buffer:
                 the declaration aliases it (allocating one exactly as the
                 witness would have been when the caller offered none), the
                 witness store is never allocated, the delivery pair inside the
                 block emits as nothing while the block's OTHER statements — the
                 scope-exit frees, the returned value — stay, the bare ENTRY
                 clear stays (it is the buffer's reuse contract across calls),
                 and `OpReplaceVector` deliveries stay as emitted — they are
                 aliasing-safe at run time and self-detect the adopted no-op.
                 The witness-promoted ABI (the buffer parameter IS the witness)
                 already delivers copy-free through that same self-detection and
                 declines here.  A § V-j placement into the adopted local's
                 witness re-targets the return buffer.
```

**In words.** @PLN157 § V-u.  Before it, a shape-A function copied its WHOLE result
vector into the caller's buffer at every exit — per element a claim in the buffer's
store plus a deep copy, at every recursion level (`vector_add` → `copy_claims` was the
top inclusive chain of `fronds`' profile, carrying most of the claim/free-tree time
with it).  Adoption builds the result where it must end up, so the exits deliver
nothing and the buffer's backing capacity survives across calls.  Falsified LIVE,
twice, at the scoping that carries the rule: blanking every `OpClearVector(buf)`
(the entry clear included) corrupts the fronds probe — the reused buffer accumulates
across calls — and collapsing the delivery BLOCK whole drops its scope-exit frees
(2 stores leaked in the V-j corpus, caught by `LOFT_NATIVE_LEAK_CHECK`).  Switch
`LOFT_NO_RETBUF_ADOPT`; `LOFT_TRACE_ADOPT=1` names the gate that declined.  The decision is
`opt::ret_adopt::ret_adopt`, made once; each backend applies it at its own emission.  Rustc:
the init arm in `Output::output_set`, the witness skip in `OpDatabaseEmitter`, the scoped pair
blanking in `TextDispatchEmitter`, the `in_adopt_delivery` scope in `Output::output_block`, the
placement re-target in the § V-j hook.  The C: `FnWriter::adopted_init`, the witness arm of
`OpDatabase`, `delivery_block`.  The interpreter: `State::retbuf_adopt` in `def_code`,
`adopted_bind`, the witness skip in `generate_call`, `adopted_delivery` in `generate_block` —
an interpreter clause rather than an IR spelling, because the compiled writers build twins
(`__ap`, `__d`) of the same body that must NOT adopt: their buffer is the caller's vector.
On the interpreter drawing's `fronds` runs 7.5 % faster with it, mesh3d's `mesh_to_floats`
2.6 %; where the scope pass already promoted the result local onto the buffer there is
nothing for it to do.

### A returned local bound from a call is built in the return buffer

```
  (R-ForwardResult) a local L of a function value-returning a vector through its
                 hidden return buffer rb, bound in a block from a call that delivers
                 into its hidden buffer argument (a one-buffer return, never a borrowed
                 view) — `buf = head(…, __ref_N)` — and delivered later in the SAME
                 block by `OpClearVector(rb); OpAppendVector(rb, L)`, with nothing
                 between the bind and the delivery naming rb and nothing after it
                 naming L, hands the call rb instead: L is then rb, the delivery pair
                 is the identity and goes, and `__ref_N` — named only at its null
                 inits, its null guard, this call and its frees — is never minted.
                 L is judged across all its sites (the arms of one `match` bind one
                 `buf`): outside them it is named only at its null inits.  rb shares
                 no store with a parameter (every road that hands a buffer in refuses
                 one that does), and the callee's entry clear is the buffer's reuse
                 contract (R-RetAdopt), which is why the delivery's clear can go.
```

**In words.** cbor's `encode` arms (`buf = head(2, len(value)); buf += value; buf`)
minted a store per call, built the header and the payload in it, copied the whole vector
into the caller's buffer and freed the store; the other arms of the same `match` already
handed `head` the return buffer.  Switch `LOFT_NO_FORWARD_RESULT`;
`LOFT_TRACE_FORWARD_RESULT=1` names each admission and decline.  Site:
`forward_result::rewrite`, in the scope pass after `(R-ExitVector)`, so both backends
read it.  Guard
`loft-suite/attic/scripts/a-returned-local-bound-from-a-call-is-built-in-the-return-buffer.loft`.

### A helper's arithmetic is plain where its caller bounded the arguments

```
  (R-RangedCall) a counted `For` block whose loop hoists integer record fields — each
                 invariant over the loop by the hoist's write set, or read only in the
                 block's prelude, which calls no user function — is emitted twice: under
                 a run-time guard `|x| <= G` for each such field (G = 2^20) with those
                 field reads RANGED `[-G, G]`, and as before.  THE VARIABLE CLAUSE: an
                 integer VARIABLE a counted range's start or end in the block is built
                 from, which the block never assigns and the function never hands out
                 by reference — a window walk's bounds — is a guard leaf the same way,
                 ranged `[-G, G]` in the copy (a null fails the test: its magnitude is
                 2^63); one the facts bound only wider is tightened by the test.  The
                 copy is emitted only when it ranges some call the unguarded block
                 does not, leaves no call doing checked integer work checked, and uses
                 the fewest leaves that do (fields, then unranged variables, then wider
                 ones); a variable ranged both by the function and by the copy keeps
                 the intersection.  A variant counts as ranging a call only when it
                 turns at least three operators plain that the plain body keeps
                 checked — its own, and those of the callee variants it newly
                 ranges, three deep.  Where files are built apart, these counts read
                 only the bodies the writing unit holds: a callee of another file runs
                 and gains nothing.  Inside the guarded copy a
                 local's derived range is kept only when every assignment of it in the
                 whole function lies in the block and it never escapes by reference.  A
                 call there — or inside a ranged variant — whose every integer argument
                 and every twin scalar input is proven within `[-L, L]` (L = 2^30) calls
                 the callee's RANGED VARIANT: the same body with its integer parameters
                 (each one the body never assigns) and its scalar inputs ranged `[-L, L]`,
                 where (R-Range) then decides every operator by interval arithmetic.  A
                 longer callee's RESULT is ranged in context: its body analysed with the
                 parameters carrying the arguments' ranges, the union of every exit's.  The
                 copy runs only when it calls a variant of a callee doing checked integer
                 arithmetic; a `yield`, a `par` or a fn-ref call declines it.
```

**In words.** The checked operators' null and overflow branches are what keep a chain of
small grid helpers (`nb_q`, `eg_index`, `eg_dir_from`) from folding: hex_field's
`edgeset_count` was 18× its Rust twin.  The variable clause covers the same chain reached
from a window walk, `for wr in r0..r0 + hq { for wqq in q0..q0 + wq { … edge_mat(…) } }`
(hex_shape's `chain_marks`), whose bounds are parameters rather than record fields: plain
arithmetic in the helpers alone is −4 %, with the window's two range ends too −23 %, because
LLVM inlines and folds the walk only once no operator on it carries the overflow report.
Guarding any other variable, or a copy that leaves a checked call beside the ranged ones,
duplicates the loop for a few operators and cost the inlining it was for (`slope_path_with_undo`
+7 %, `stencil_rotate` +10 %, `edgeset_count` +65 % before these conditions).  The three
operators are counted on what the variant SAVES: a variant that plains one subtraction of a long
body still doubles that body, and on the C the second copy cost its callees their called-once
inlining — text2d's `atlas_cell` twin, one operator, ran the hot base +17 %, `layout` +15 %.
The variable clause's own switch is `LOFT_NO_RANGED_CALL_VARS=1`; cell
`tests/scripts/a-window-walk-guards-its-bounds-once-and-calls-plain-helpers.loft`, pins
`tests/ranged_call_vars.rs`.  `(R-Range)` cannot range a parameter or a field by
shape (@C80), so the bound comes from the caller, tested once per loop entry, and flows
into the helpers through variants.  With the byte read of `(R-Base)` the chain is free of
store calls and LLVM folds it: `edgeset_count` 18.2× → 1.9×.  Switch
`LOFT_NO_RANGED_CALLS`; `LOFT_TRACE_RANGED_CALL=1` names each copy, variant and decline;
`LOFT_HOIST_VERIFY=1` checks every plain operator.  Sites: `ranged_call.rs`
(`range_guard_for`, `ranged_call`, `variant_ranges`), `range.rs` (`Ranges`, the seeded
`range_vars`, `call_range`), the `For`-block arm in `emit.rs`, the variant loop in
`output_functions`.  Guard
`loft-suite/rules/rewrites/R-RangedCall/a-helper-runs-plain-only-where-the-callers-guard-bounds-its-arguments.loft`.

### A filling loop is one slice fill

```
  (R-Fill)       a counted loop `for i in lo..hi { v[base + i] = c }` — the body ONE
                 in-place scalar set (R-InPlace) at field 0 of a plain scalar vector
                 reached by a pure path a header is held for (R-Header), the index
                 the loop variable or an invariant plus it, the value and the bound
                 invariant — runs as ONE range test and one slice fill when every
                 index lands in [0, len) with no overflow on the way and the range is
                 non-empty; otherwise the per-element loop runs, unchanged.  The
                 counters are left where the loop leaves them.  THE GUARDED CLAUSE:
                 a body `t = base + i; if t < N { v[t] = c }`, t the body's own local
                 and N invariant, writes exactly the indexes below N; as t grows with
                 i, that is the fill of `lo..min(hi, N - base)`, taken when that span
                 holds at least FILL_MIN_SPAN elements.  The counters still end where
                 the whole range leaves them: the guard skips writes, not rounds.
                 The fill is tried before a guard that emits a second copy of the loop
                 (R-GuardedChain), so both copies are its fallback.
```

**In words.** @PLN157 § V-ae.  The elements the fill writes are exactly the elements the
loop would write, in the only case the fill takes: a contiguous run inside the vector.
Every other case — a negative index (which counts from the end), a range past either
end, an empty range, an overflow in `base + i` — is the loop's own, so the fill declines
at run time and the loop runs; the emitter never has to know which case it is.
`Stores::fill_hoisted` is the guard and the fill, `Store::fill` the primitive (one bounds
check at each end, an unaligned store per element the optimiser vectorises).  A body
that reads the vector, a value that depends on the loop variable, a strided index or a
second statement keep the loop.  Switch `LOFT_NO_FILL_HOIST`; falsifier
`LOFT_HOIST_VERIFY=1` (the fill re-derives the header) and the count sabotage recorded in
`tests/scripts/157-fill-hoist.loft`; `LOFT_TRACE_FILL=1` names the check that declined a
loop.  The guarded clause's span floor is a measurement, not a rule: every span through the
fill made graphics' `fill_triangle` slower (an empty one pays the fill's setup and then the
loop), spans from eight took it −27 %.  Switch `LOFT_NO_GUARDED_FILL`.  Sites:
`hoist::fill_loop`, `Output::fill_fast_path`, `Stores::fill_hoisted`; on the C writer
`FnWriter::fill_head` / `fill_tail` and `loft_vh_fill_*`, with the same switches.

### A sum whose blocks cannot fault runs them plain

```
  (R-BoundedNest) a counted, exclusive, literal-start loop that is ONE
                 integer accumulate of a scalar vector's elements — `acc = acc +
                 v[i]` (or the operands the other way round), an 8-byte `OpGetInt`
                 at field 0 over a pure path with `i` the loop variable, the
                 stdlib `sum`'s loop — in a loop that holds the path's header and
                 base, sums what it can PLAIN before the loop: a block of 1024
                 elements at a time, admitted when every element lies in
                 `[−2^40, 2^40)` and the running total is more than `2^50` from
                 the i64 edge — a magnitude-bound proof taken from the
                 DATA per block in the same pass — so no prefix inside the block
                 can leave the type and the plain block sum is the checked
                 answer; the first block that fails ends the plain part, the
                 `#index` is advanced to one below the first element not summed,
                 and the checked loop, emitted unchanged, resumes there (a null
                 element fails the bound and is left to it, which propagates
                 it).  Every answer is the loop's own on every input.  The bound
                 test is spelled `(x + B) as u64 >> 41`, OR-accumulated, and the
                 sum `wrapping_add`, because the baseline target has a packed
                 64-bit add and no packed 64-bit signed compare.  A float
                 accumulate, a `?`-discharged read, a second statement, a computed
                 index or a computed start keeps the checked loop.
```

**In words.**  @PLN158 (`bench/portal/analysis/vector-build.md`
§ `sum` re-priced).  The stdlib `sum` was 6.45× its Rust twin: every element paid the checked,
null-propagating add — a sentinel test on each operand and a `checked_add` — which cannot
vectorise, against a twin's wrapping add that runs 2-wide on SSE2.  The correct problem is the per-element check, and the answer is this rule's
own: prove from a bound that the checked answer is the plain one, then run plain — per block,
at run time, in the same pass.  The remaining 2× is the op count (add, shift, or, add per element against
the twin's add), and the owner has said 2× is fine for a routine an optimised program caches
the result of.  Switch `LOFT_NO_BOUNDED_SUM` (and `LOFT_NO_VECTOR_BASE` /
`LOFT_NO_VECTOR_HOIST`, one rule); trace `LOFT_TRACE_NEST=1` names each reduction admitted
and each counted loop declined with why; falsifier `LOFT_HOIST_VERIFY=1` re-runs every
admitted block through the checked add and panics on a disagreement — the proof itself,
re-run, so unlike the join clause's verifier it has no blind spot here: sabotaged on the ROOM
test, s5 answers `−9223372036854773861` for null (wrapped garbage, exactly what @C85 forbids)
and the verifier panics; sabotaged on the element BOUND, s2 answers `MAX` for null (the
`MAX + 1` prefix overflow summed plain and cancelled) and the verifier panics.  Three of the
cells' expectations were first written by hand and were wrong; every number stands as
computed, and the interpreter agreed with the computation each time.  Sites:
`hoist::bounded_sum` (the shape), `Output::sum_fast_path` (the prelude, emitted before the
guards so both copies of a guarded loop resume from the advanced counter),
`vector::sum_blocks_i64` with `SUM_BLOCK` / `SUM_BOUND`.  Cells
`tests/scripts/158-bounded-sum.loft` s1–s9, pins `tests/bounded_sum.rs`.  Next of the same
clause, not built: a dot product (`acc += a[i] * b[i]`, bound `2^20`); `min_of` / `max_of`
need no proof, and `product` is multiplicative and is not this.

**Both backends (@PLN180 § Kernels).**  The reduction is decided in the IR phase
(`loop_kernel_rewrite::rewrite_program`, after `(R-Stream)` — whose walker clause copies a
function's walk into the call that hands it a comprehension, so the walk must still be a loop
there — and before `(R-ForwardWalk)`), where it replaces the whole loop by ONE call of the loop kernel
`vector_sum_int(v, acc)` — an ordinary stdlib function, reached by the interpreter through its
single native-call operator and by the C through `loft_vector_sum_int` (`loft_rt.h`), whose body is this
clause (the plain blocks through `vector::sum_blocks_i64`, then the checked add).  The
interpreter stops dispatching every element: bench 14's `sum` went from 1,174,380 ns/op to
4,830 against native's 4,300 (273× → 1.1×).  Admitted narrower than the native shape: the loop
is exactly `end = len(v); idx = -1; loop { i = step; { acc = acc + v[i] } }` — or its walk
spelling, `w = v; idx = -1; loop { x = {idx += 1; w[idx]}; if len(w) <= idx break; { acc = acc +
x } }`, `for x in v { acc += x }` as the parser writes it — over 8-byte integer elements, the
summed vector the ranged one, the loop's own variables mentioned nowhere else.  Which standard
library function is worth compiling into its hosted unit (`native_gate::export_set`, a body
that loops) is judged by the same rule before the program closes
(`loop_kernel_rewrite::loops_beyond_kernels`): a body whose only loop is a kernel's runs the
kernel interpreted, not the unit's loop.  Switch `LOFT_NO_LOOP_KERNELS` (the loop stays, native's own clause then takes it);
cells `loft-suite/attic/scripts/a-reduction-loop-is-one-kernel-call.loft`.

### A witnessed buffer is allocated once, not minted per call

```
  (R-Reuse)      a hidden return buffer whose result local is WITNESSED (O-Buffer) is
                 allocated ONCE, right after its null-init, so a callee that builds
                 into it reuses one record per call SITE instead of minting a store
                 per CALL.  The witness is the whole condition: an allocated buffer
                 outlives the call, so a site that frees the result plainly would
                 release it and the next turn would write a record back in the pool.
                 Also required — the buffer is used ONCE and its result local is
                 assigned ONCE, since a second use has one guarded site and one this
                 did not read, and a reassignment frees the store it displaces.  The
                 count is of the VARIABLE: a sibling scope's split copy of a name is
                 one of its own and counts its own binds.  A local whose rebind
                 releases nothing it displaces (O-Buffer's adoption veto) is not
                 objected to, since the release is the whole objection.
                 A buffer whose callee MINTS the store its result adopts (O-Move at
                 a plain local's first bind, @PLN164 B1) is paired for the guarded
                 free alone and NOT allocated here: handed non-null to a callee that
                 rebinds its promoted local from a call, it is freed by that rebind.
                 Nor is a buffer whose record is copied out to the holder of a stored
                 reference (H-RefHome): the copy is made once in the life of a store,
                 so each call's record needs a store of its own (loft#3740).
                 Every other buffer keeps its per-call mint.  A reused record is
                 REFILLED, so each reuse releases what the record held first
                 (H-ClearRelease, its record clause).
```

```
  (R-Reuse), the reset clause: a reused buffer's release — the pool statement's
                 `OpClear(b, tp)` before every call after the first, for a type that
                 owns heap — RESETS b's store instead of walking its tree: the store is
                 re-initialised and its root claimed, zeroed, tagged and prefilled at
                 1@8 as `OpDatabase` mints it, and the records a stored reference named
                 are entombed, so such a reference reads null.  The walk frees exactly
                 the tree reachable from the root and keeps the root; the reset keeps
                 the same root and frees the store's every other block at once, which
                 is the same set because the pool's own conditions make the store the
                 previous result's alone: minted per activation, in a store of its own,
                 named by nothing but its pool statement, its one call and its
                 releases.  Spelled as the release with `POOL_RESET` on its type, so
                 every pass that reads an `OpClear` reads it as before; declined at run
                 time (the walk runs) for a record that is not its store's root, a
                 store pinned, locked, file-backed, serving a foreign view, or held by a
                 generator frame.
```

**In words.**  The walk paid one free per block and the next call one claim per block,
every call, for a store that held nothing else: `panel_build`'s per-frame panel tree is
−18.8 % reset rather than walked (hand-priced, hash unchanged).  A record that owns no
heap keeps the walk's own fast path, which a reset would not beat.  Both backends run it:
the bit is set on the IR (`scopes::reuse_record_buffers`) and acted on in
`Stores::reset_pool_root`, reached from `remove_claims`.  Switch
`LOFT_NO_POOL_RESET=1`.

**In words.** @PLN157 § V and § V-af.  `scopes::reuse_record_buffers` inserts the
`OpDatabase` and `scopes`'s pairing supplies the witness (`Scopes::minted_pairs` names the
adopt-at-bind pairings it skips — @PLN164 B1's matrix measured the use-after-free that
pooling one produces on the interpreter, plan 51 cluster 3's shape); the positive control
`LOFT_NO_RETBUF_WITNESS_GATE=1` allocates every buffer, guarded or not, and
`LOFT_STRICT_STORES=1` then reports the use-after-free at exactly the sites the gate
declines — which is how the condition is falsified rather than asserted.  Switches
`LOFT_NO_RETBUF_REUSE`, `LOFT_NO_JOIN_BUFFER_WITNESS`.  Sites:
`scopes::reuse_record_buffers`, `scopes::tail_calls`.

### A local that never leaves the frame is the caller's buffer

```
  (R-WorkBuffer) a vector local of a callee — `v: vector<τ> = []`, τ a scalar — whose
                 every mention, its own and its aliases' (`for x in v` binds one), is an
                 operand of a vector operator that reads or writes the vector IN PLACE
                 (a push, an append in either role, a reservation, the length, a clear,
                 a removal, an element read or written through a scalar getter or
                 setter) is STORAGE OF THE CALLER: a hidden `vector<τ>` parameter,
                 named as the local and marked a work buffer, that every call site
                 supplies from its frame's POOL — the k-th work buffer of element type τ
                 in ONE call is the frame's buffer (τ, k), shared by every site, because
                 calls in a frame never overlap and the callee clears it on entry — a
                 callee on the caller's own cycle of calls, other than the caller itself,
                 takes (τ, k) from a pool of its own, so which of the frame's buffers the caller hands on is decided
                 by the program's call graph and its callees' final buffers, never by the
                 order a cycle's buffers arrive in; the
                 pool is disjoint from the frame's own promoted locals, the only buffers
                 that hold data across a call — as the work-ref a hidden return buffer
                 takes (O-LazyBuffer: minted once per activation, on a path that makes
                 the call, freed at the caller's exit), and that the callee CLEARS where
                 the declaration stood.  A callee handed the null sentinel — an entry the
                 runtime enters, a host's call — takes the rebound-parameter road at
                 that same site: a store of its own, minted there and released at exit
                 against the entry witness (O-Buffer's callee half), so no route owes
                 the callee a buffer and a null is never a wrong answer.  A program that
                 is edited while it runs (Disp-World) lends no list: a saved body that
                 builds one more would need another frame of its call sites.  The mention
                 test IS the escape proof: with a scalar element every admitted operand
                 position yields a scalar or nothing, so no view, copy or link of the
                 store can leave the frame.  A loft-bodied callee may take the local BY
                 VALUE where its answer cannot hold it — the return type, through every
                 nested type, carries no dep naming that parameter and is no function
                 value — because a by-value heap parameter is a view for the call's
                 duration (F-ParamHeap) that no store of the callee's retains by
                 identity: a bind or a field store copies (B-Copy), a link cannot be
                 stored, and the parameter is never rebound (F-ParamNoAssign).  Declines, keeping the mint: a hand-off to a `&`
                 parameter (a rebind through it repoints the caller's variable), to a
                 callee answering a view or a function value, to a native or a parallel
                 builtin, or through a function value; a local copied WHOLE into any
                 other place — a record's field (`out += [Rec { pts: v }]`, which the
                 native emitter builds inside the appended element with no store at all,
                 R-ElemFirst; `a.items = v`, which the move elision builds straight into
                 the field through its staging local), the return buffer, which adopts
                 the local (R-RetAdopt), or another local — and a local bound PURELY as
                 a copy of another vector (`v = s.v`: one copy in, no push or insert,
                 and that copy outside every loop — a copy repeated by a loop is an
                 accumulator, `keybuf += k`, which no copy elision borrows),
                 which the copy elision's borrow tiers and the transparent link remove
                 outright — every one of those rewrites asks for a local, and a buffer
                 would turn a saved copy into a paid one; a local declared INSIDE a loop, whose
                 store the native emitter already keeps across the passes with a length
                 reset (R-LoopBuffer) cheaper than a clear, and whose invariant literal the
                 literal hoist builds once (R-LitHoist); a local written and never read, the
                 dead-store lint's subject; an ENTRY POINT, which no caller hands a buffer,
                 and a HOOK (`OpDrop`, the cascade that calls it, `OpCopy`), whose calls the
                 scope pass places after the rewrite with the record alone;
                 a mention in a return or a tail,
                 in a literal, a tuple, a link or a capture, a second assignment, a copy
                 into a local that is then not so used; an element type that is a
                 record or a text; a body that suspends or forks; `main`; a generic, a
                 synthetic, a lambda, a function a `FnRef` node names (a capturing
                 closure, a function value an iterator yields); a `par` worker.
                 NUMBERING: attributes follow argument numbers, so a local numbered before
                 an argument (a record that became the return buffer) first takes a new number
                 past them all.  The result types of the body's own value keep their deps,
                 which are attribute numbers.
                 TRANSITIVELY: a caller's work-ref minted for such a buffer, whose only
                 mentions are its entry null-init and work-buffer argument positions, is
                 itself a local that never leaves the frame and becomes a hidden
                 work-buffer parameter of the caller — no mint, no free there; the
                 POOL climbs round by round to the outermost frame that is not so
                 promoted, bounded by the widest single call rather than by the number
                 of sites, and a null handed down reaches the innermost callee's null
                 road unchanged.  Declined where the callee reaches back to the caller
                 through direct calls: a recursion wants a buffer per activation, which
                 the ref already is, and each round would only mint the next.  A call
                 through a function value needs no such edge — the calling frame hands
                 a buffer of its own (the function-value clause), and the chain stops
                 there.
```

```
  (R-WorkBuffer), the function-value clause: a function passed BY NAME — as an
                 argument, to a local, into a field or an element — is promoted like
                 any other, and a call through a function value hands each work
                 buffer of the function it reaches a store that is NEITHER the
                 return buffer's NOR another work buffer's of that call.  On the
                 interpreter the call mints one per hidden parameter and releases
                 it after the call.  On `--native` the calling frame LENDS it: one
                 store per (wrapper type, k) — the k-th work buffer of that type in
                 one candidate — minted the first time an arm asks and released
                 when the frame ends, shared by every candidate and every call of
                 the frame, because calls from a frame never overlap and a callee
                 clears or refills its buffer on entry.  A frame that declares no
                 lender — one emitted without the instrumented prologue — hands the
                 null sentinel, and the function takes its null road.
```

**In words.**  Which function a function value holds is not known where it is called, so no
caller's buffer can be named in the IR and the transitive clause has nothing to climb.  What
the call site still owes is the rule's own contract, a buffer nothing else is using: handed
the return buffer's store, the function's scratch vector and its result are one vector record
— a wrong answer, or a scratch value read as a record number.  Lending from the
frame is the pool read once more: a forwarder with a loop of its own, reached through a
function value and handed the sentinel, runs every leaf call down the null road, a store per
call; lent one, it mints one, as its direct call does.  The buffers do not climb: a
function value called once per activation of its frame mints once per activation, as the
null road did.  Switch `LOFT_NO_FNREF_WORK_BUFFER=1` (the sentinel again); sites: `rule_tags.py sites
@FR-R-WorkBuffer`.
Guard `tests/scripts/2001-a-work-buffer-through-a-function-value-is-its-own-store.loft`; pin
`tests/work_buffer.rs`.

**Its text buffers on `--native`, in words.**  A call through a function value that answers
text carries, in the IR, the hidden `&text` buffers the WIDEST function of its signature in the
whole program takes (`Data::fnref_text_buffers`); the interpreter trims the frame to what the
target declares.  The C call hands the visible arguments only, so a work text whose every
mention is in that hidden tail, a clear to `""` or an `OpFreeText` is never read, and the C
writer writes none of it — not declared, held, cleared or parked — and names every other
variable by its rank among the ones it writes (`Cx::c_rank`, `var_name`), a name a pass gave its
own number renumbered with it.  The count depends on files the function does not use, so
writing the buffers, or numbering past them, made a file's C differ built alone and with the
whole program.  Switch `LOFT_NO_FNREF_TEXT_DROP=1`; site `fnref_only_texts` (`c/body.rs`, its twin in
`lib/loft_cgen/src/cgen_fn.loft`).  Guard `tests/per_file_build.rs`
`a_call_through_a_function_value_writes_no_buffer_the_program_widens`.

```
  (R-WorkBuffer), the result clause: a work-ref `b` a function mints for a callee's
                 hidden `vector<τ>` RETURN buffer — any τ — is a hidden work-buffer
                 parameter of that function where (a) `b` is named once, at the buffer
                 position of ONE call of a loft-bodied callee that cannot reach back
                 to the function through direct calls; (b) that call is the whole
                 value of the one bind of a plain local `x`, a view of `b` and of
                 nothing else, and no `for` iterates the call itself; (c) `x`, every
                 local whose type borrows from it and every element read from it is
                 only READ where it stands: the vector as the first operand of a
                 length, a null test or an element read; an element as the first
                 operand of a scalar or text getter or of a null test, or bound to a
                 local that borrows — and a value that may yield one (a block's last
                 statement, an `if` arm) only where it is so bound; and (d) the
                 function RUNS AGAIN: a direct call of it stands in a loop, or in a
                 function that itself runs again or calls itself.  Handed the null
                 sentinel the function takes the rebound-parameter road: an entry
                 witness, a store of its own minted in front of the top-level
                 statement that makes the call, released at every exit against the
                 witness.  Declines, keeping the mint: a constant `split`, which
                 (R-LazySplit) and (R-SplitTable) read without its vector, leaving
                 the buffer unminted; any other mention of a
                 view — a write, an append, a removal, a whole copy into a local that
                 borrows nothing, a field, an argument, a return, a tuple, a capture;
                 a buffer handed to two calls; a result local bound twice or
                 nullable; a τ that owns a droppable, whose hooks run where `x`'s
                 scope ends (H-Drop), which no release of the caller's buffer does; a function answering a text, whose text buffer is numbered
                 after the ref; and every function the rule's own list declines.
```

**In words.**  `fn width(…) { runs = slice(…); for r in runs { … } }` never owns the value
`slice` builds in any way the source can see: it reads it and returns.  The store it is built
in was minted and freed per call of `width` all the same.  As the caller's buffer the store lives across the calls, and the transitive clause
carries it on.  The read walk IS the escape proof, as the mention test is for a local: a
view that is only read cannot be copied, moved, adopted or returned, so nothing of the store
outlives the activation, and a text or a scalar read out of it is a value.  The same callee
is handed the buffer whatever it last held — a longer result, a shorter one, another
callee's of the same element type through the frame's pool — which is the state the second
pass of a loop already hands it, so no callee needs a condition.  (d) is where the gain is
paid back and where the model is kept: a function entered once per activation of everything
above it would park its result in a frame that never uses it again, past the scope the
source ends it in.  Both backends.  Switch `LOFT_NO_RESULT_BUFFER=1`;
`LOFT_TRACE_WORK_BUFFER=1` names each ref promoted and each declined (`result=`).  Sites:
`src/parser/result_buffer.rs` (`promote_result_refs_in`, `admit_result_ref`, `ReadWalk`,
`runs_again`).  Guard `tests/scripts/a-result-read-in-place-is-a-caller-buffer.loft`, with a
planted defect under `tests/falsified/`; pin `tests/work_buffer.rs`.

**In words.**  The overview's largest language-side bucket is a value Rust keeps on the
stack and loft mints as a STORE: a vector made fresh per call and freed at its end, 67 ns on
the smallest such function against ~20 ns for a `Vec` created and dropped, and the whole cbor
bench binary spending ~45 % of its time in that bookkeeping.  What removes the mint is not a
cheaper mint but no mint: the store lives across calls, in the caller's frame, exactly as the
text work buffer and the hidden return buffer already do — the rule is those two read once
more for a LOCAL.  Decided after pass 2 on the settled IR (`Parser::promote_work_buffers`,
beside the targeted `__tret` promotion, whose caller-patching it shares), so a forward- or
backward-referenced caller is patched alike; the callee's shape is the one the parser already
emits for `if c { v = [] } else { v.clear() }` on a by-value vector parameter (entry witness,
guarded frees), with `OpRefIsNull(v)` as the condition.  The attribute carries an explicit
`work_buffer` mark because every route that builds a frame by hand — the argv entry, the par
worker, the shared-cdylib bridge, the engine host, placement — reads the hidden compound
attribute as THE return buffer, and a second one would have been pushed as a result or
refused.

**The pool** (loft#1697; `Parser::pooled_work_buffer`, opened by
`patch_work_buffer_callers`; `LOFT_NO_WORK_BUFFER_POOL`; guard
`loft-suite/rules/rewrites/R-WorkBuffer/a-frame-pools-its-work-buffers-across-call-sites.loft`).  Per site, the
transitive clause multiplied buffers up the call tree: a library of 100 functions of 150 calls
each gave every function 150 hidden parameters and `main` 15 002 locals, and the promotion
fixpoint re-ran the scope pass on each function up to twelve times — 96 s where the build
before the rule took 1.85 s in all.  Pooled, the same file takes 0.78 s and each function one
forwarded buffer.  A self-call now takes the forwarded buffer from the pool where it minted one
per activation (`tests/work_buffer.rs` `n_c18`): a forwarded buffer is only ever an argument,
so it holds nothing across the call; a frame's OWN promoted local, which does, is never in the
pool, and a self-call that must supply one still mints a buffer of its own.

**BUILT** (`src/parser/work_buffer.rs`, run from `after_pass2` beside the
targeted `__tret` promotion; `LOFT_NO_WORK_BUFFER`, `LOFT_TRACE_WORK_BUFFER`; guard
`tests/scripts/a-non-escaping-vector-local-is-a-caller-buffer.loft`, pin
`tests/work_buffer.rs`, and `LOFT_WORK_BUFFER_NULL` the positive control that runs every
promoted callee down its null road on both backends).  The attribute mark is
`Attribute::work_buffer` (serialised; cache format 13), read by the engine host (a null
where it offered its result record), placement (a function with one runs in-process) and
the shared-cdylib bridge (a fresh scratch, released after the call whatever was returned);
the argv entry, the native `main` and the par worker's queue already allocate one store per
hidden vector attribute and free it after.  A `par(…)` worker is declined by name of the
builtin's `func` operand: its scalar route builds the frame from the element alone.  A lazy mint for a callee's buffer lands in the arm
that makes the call, not before the whole value `if` (`scopes::place_in_if`) — cbor's
`encode` minted its map arm's four buffers on every call.  A promotion is only a gain
where the emitter still sees an owner and the form it replaces was a store at all.  The cure is the
TRANSITIVE clause above — the wrapper's own `__ref_N` work-refs are locals that never leave
its frame and are candidates in their turn, so the buffers climb to the outermost frame
that loops — Phase A once, then promotion of the work-refs and Phase B alternating until a
round promotes nothing (capped at sixteen rounds; stopping after any Phase B leaves every
buffer minted by its caller).  Without the cycle decline the fixpoint does not end rather
than answer wrong: each round hands the recursive callee one more parameter, so every
depth still has a buffer of its own (the pin's falsifier: `c2` grows seventeen).  A buffer lives as
long as its caller's
activation, so a promoted call site in `main` keeps its buffer for the run exactly as a
return buffer does; `LOFT_STORES=warn`'s high-water heuristic (more than 30 live stores)
reads such a `main` as a possible leak, and it is a working set.

### A function value's record answer fills its caller's store

```
  (R-FnRefBuffer) on the C, a function value whose call answers a record is
                 handed the binding's own store as its return buffer: the dispatcher
                 sees every target the program can pass (a closed world), and a target
                 that takes a hidden record buffer is passed the caller's where it was
                 passed null.  The bind keeps `(O-Unknown)`'s protocol for every other
                 answer — a store the call minted is adopted, one that predates the call
                 is copied — and adds the third: an answer IN the handed store is the
                 binding already, nothing to adopt or copy.  The binding — a local
                 bound only by such calls inside a loop, read in place or handed to a
                 call whose return cannot borrow it — keeps its store across the passes
                 (the per-pass free dropped, one free after the outermost loop), so the
                 target fills one store per frame instead of minting one per call.  A
                 target that keeps or returns some other record is unaffected: its
                 answer is not the handed store, and the protocol takes it as before.
                 THE FRAME CLAUSE: the kept store survives the call — taken from a slot of
                 the function's own (per thread) before the loop and parked there after
                 it, in place of the free; taking empties the slot, so a recursive or
                 re-entered frame mints its own, and parking into a full slot frees.
                 Nothing is parked on a `par` worker.

  (R-WorkPark)   on the C, a frame's WORK TEXTS — the `__work…` texts the parser builds
                 a text into, owned by the frame — keep their room between its calls:
                 taken EMPTY from a slot of the function's own (per thread) at entry, and
                 parked there at each release in place of the free.  A taken text is an
                 empty text, as a fresh one is; taking empties the slot, so a recursive
                 frame takes nothing.  Nothing is parked on a `par` worker, whose thread
                 ends with its job.  THE BIND CLAUSE: a frame local that takes a work
                 text's buffer at (R-BufferReturn)'s bind holds that room for the frame,
                 and its release parks it in the work text's slot in place of the free —
                 the local dies there, and a parked text is only taken back empty.
```

**(R-FnRefBuffer), in words.**  zttext's layout takes its style
resolver as a function value, `resolve: fn(integer) -> Style`, and calls it for every run of
every token, three times a token; each call minted a `Style` store (`default_style`'s
`loft_database`), adopted it and freed it at the end of the pass — 15 % of the routine.  The
Rust twin is generic over the resolver and calls it directly.  Priced by hand on the C
(`flow_layout_full`, gcc, after `(H-KeepRoom)`'s prologue clause): the dispatcher passing the
caller's store and every resolver site taking it, kept across the inner loop only, 0.31 → 0.29 s
(−6.5 %) — the inner loop walks a token's RUNS, one per token here — and kept across the whole
frame, 0.29 → 0.26 s: **−16 %** in all.  Not priced: the buffer handed down from caller to
callee across frames (`token_width` is called once per token), which is `(R-WorkBuffer)`'s
result clause made transitive.  Built (`src/c/fnval.rs` — the `loft_call{n}b` dispatcher,
asked for per signature through `Cx::fn_sigs_buf`; `FnWriter::opaque_callref_stmt` — the handed
store and the in-place branch; `src/c/body/loop_record.rs` `fnref_kept` — the admission, the
per-pass frees dropped, one free after the outermost loop): 0.27 s against the hand form's 0.26,
the difference the call site's adopt-or-copy branches, which a resolver answering a table
record needs.  Building to the hand form found three defects of the build's own: the target's
buffer slot was matched by its whole `Type` (the deps differ — no buffer was ever passed), the
in-place test compared store and record but not position (a vector's elements share one
record), and the buffer dispatcher kept the hold bookkeeping its caller does not need (−0.02 s
when dropped).  A record held apart (`@FR-R-Apart`) is no loop record to keep (`lr_kept`): the
sweep's strict mode found a flag used and never declared there.  Bench (A/B, gcc, both clauses
of this pass off against on): zttext `flow_layout_full` **0.735×** gcc, **0.777×** clang; all
libraries 2 faster, 112 the same; zttext `seg` and `locate` +3.5–5 % on gcc only (the whole
run executes 8 % FEWER instructions — the dropped clear's work moved, gcc inlined the mint into
`seg`; clang reads them the same).  Switch `LOFT_NO_FNREF_BUFFER=1`, trace
`LOFT_TRACE_FNREF_BUFFER=1`, census `R-FnRefBuffer`.  Guard
`tests/scripts/a-function-value-fills-its-callers-record.loft`.

**The frame clause and `(R-WorkPark)`, in words.**  @PLN210 P13.  zttext's `token_width` runs once
per token and mints the resolver's `Style` store each call, since `(R-FnRefBuffer)` kept it only
across the loop inside one call; and every text builder (`buf_slice_text`'s caller, the layout's
argument copies) freed its work text at exit and grew it again, character by character, on the
next call.  Both now keep their room in a per-function, per-thread slot.  The values cannot move:
the kept store is the binding's alone and the target refills it, as across passes; a taken work
text is empty, as a fresh one is.  A slot taken by one frame is empty for a frame below it, so
recursion and re-entry mint their own.  A `par` worker parks nothing (`loft_no_park`): its thread
ends with the job and the job runs on its own store table.  Measured on `flow_layout_full` by
hand: the work park −6.8 % instructions; the frame clause 88.7 → 78.5 M instructions a run (gcc).
Switches `LOFT_NO_FNREF_PARK`, `LOFT_NO_WORK_PARK`.  Sites: `FnWriter::loop_stmt`,
`FnWriter::park_work_texts`, `loft_park_*` / `loft_wpark_*` in the C runtime.

**The bind clause, in words.**  `(R-BufferReturn)`'s bind hands the work text's buffer to the
local the call's result is assigned to — a move, cheaper than the copy it replaced — and the
local's release freed it, so the slot got back an empty text and every call grew its result
from nothing again: the crawler's `lit_float_body` (`out = out + "{v:.9}"`, hundreds of KB a
call) ran 49 % slower than 2026.11, most of it `realloc` and the kernel's `mmap`.  The local now
parks what it took.  Priced by hand on the C: copying out instead (2026.11's form) 5.64 → 3.89 M
ns; keeping the move and parking at the release 5.64 → 3.54 M.  Census `R-WorkPark/bind`.

### An exit releases only what a path to it can hold

```
  (R-PathRelease) an exit releases only the temporaries that can HOLD a store on some
                 path reaching it.  A temporary whose every assignment on every path to
                 the exit is still ahead of it — or that is null there on every path
                 (O-Complete's per-path facts) — is released by nothing, so its release
                 at that exit is emitted as nothing; one that may hold a store on any
                 path keeps the release it has.  Observably nothing: the release of a
                 null is a no-op on both backends (OpFreeRefIfDistinct, OpFreeRef), so
                 dropping it changes no store, no value and no leak report.  A function
                 with many exits and many temporaries — a decoder's `read_value`, whose
                 every early `return` released ten wrappers no path to it had minted —
                 pays per exit only for what it made.  NOT BUILT (designed 2026-10-30,
                 `bench/portal/analysis/c-libraries.md` § `check_request`).
```

### A fast path inlines; its cold half is outlined

```
  (R-LitHoist)   a loop-body vector LITERAL whose parts are invariant builds ONCE
                 per activation: `v: vector<σ> = ℓ` under a `for`, σ a no-heap
                 scalar, ℓ's parts literals, pure scalar ops, never-reassigned
                 by-value scalar parameters, or scalar-getter reads of value-const
                 record parameters — the emitter pre-declares `v` at function top
                 and guards the declaration (the one wrapped Set, or the flat
                 `OpDatabase · Set · pushes` run) on `v` being UNBOUND, so the
                 build runs once and every later iteration and re-entry reuses the
                 store.  `(Const-Value)` is per-NAME, so const alone cannot carry
                 cross-iteration invariance: the alias gate requires every variable
                 whose type can reach a record type ℓ reads to be a fresh-store
                 local (its record is this activation's, never the caller's) or a
                 value-const parameter itself used ONLY as a scalar-getter base.
                 The local's other uses must be reads the analysis can see whole:
                 For-iteration binds, `len`, its scope-exit free — an indexed use
                 declines, because the same OpGetVector node is the lvalue base of
                 an element WRITE (context-blind); an append, an escape, a rebind,
                 a heap element, and two admitted locals sharing a sanitized name
                 (they would share the one fn-top binding) all decline.

  (R-CompleteWrite) a record built by a COMPLETE literal group skips the default
                 prefill: the parser's lowering writes EVERY field explicitly — a
                 named value, the declared default, the interned empty text, the
                 null sentinel of a nullable, `false`, the variant TAG — so where
                 the emitter proves coverage of every schema field position by the
                 group's contiguous `OpSet*`s (the tag through `OpSetEnum` at 0),
                 each write AS WIDE as its field (a struct-enum field primed by a
                 four-byte `OpSetInt4` keeps its out-of-line child slot to the
                 prefill: the `OpSetChildRec` that fills it reads the old slot),
                 `set_default_value`'s walk (or its all-zero `zero_range`) writes
                 nothing that survives, and
                 the site calls the no-prefill twin (`OpDatabaseNP` /
                 `OpNewRecordNP`).  A WHOLE-record `OpCopyRecord` into the element
                 itself (`self.items += [p]`, `p` a value of the element type)
                 covers every field when the element owns no heap, and also for a
                 heap-owning element when the copy is flagged FRESH for that very
                 type (`COPY_FRESH_DEST`): a fresh copy never reads its destination
                 — it releases nothing there, then writes every byte and every
                 handle anew, or zeroes every byte for a null source — so the
                 prefill's zeroed handles are read by nothing.  An UNFLAGGED copy
                 into a heap-owning element releases what the slot holds, and only
                 the prefill makes that nothing: it keeps it.  A record copy into
                 a FIELD of a minted element (`OpCopyRecord(src, OpGetField(e,
                 off, Sub), Sub)`, inside the group up to the element's
                 `OpFinishRecord`) carries a NULL ARM writing `Sub`'s default —
                 what the prefill writes there, so `@C137`'s just-created
                 destination holds it whichever mint made the element (loft#2044:
                 without it, a record push that skipped the prefill kept the
                 slot's old bytes for a null source).  With that arm the copy
                 covers its field when `Sub` owns no heap, or when the copy is
                 flagged FRESH for `Sub`.  The same copy as the ABSENT arm of
                 (R-ValueRecord)'s copy out of a nullable value record into that
                 field (`if <present> { each member of Sub set through OpGetField(e,
                 off) } else <the copy>`) is as fresh and is flagged so; the field is
                 covered when the present arm sets every member of `Sub` as wide as
                 it is.  An uncovered field — such a copy into
                 a declared local's field (a later `x.prev = p` writes a record
                 that exists, and the IR does not tell the two apart), a vector
                 field bound by an append, a `__nullable` element whose
                 discriminant no `OpSet` names — keeps the prefill: the check can
                 only DECLINE the elision.  BUFFER clauses: a return buffer's
                 GUARDED mint (`if <buffer holds a record> null else
                 OpDatabase(v, tp)`) heads its literal's group like a plain mint;
                 inside a group a bind of another variable whose value never names
                 the record (`__lift = f(…)`, the value a later set stores) is
                 passed over, and an inline record field written member by member
                 (`OpSet…(OpGetField(v, off, Sub), m, x)`) is covered when every
                 member of `Sub` is.  An element handed to a call AS ITS RETURN
                 BUFFER (`r = f(…, e)`, then `if OpDistinctStore(r, e)
                 OpCopyRecord(r, e, FRESH | tp)`) is covered when `f` writes every
                 field of the buffer it is handed — every mint of it covers and
                 every `return` of it follows one in its own block — since the
                 answer is then `e` itself, and the fresh copy writes every byte
                 of `e` otherwise.  A STRUCT-ENUM element is covered where the
                 group writes every field position of EVERY variant, no two
                 variants putting fields of different widths at one position:
                 whichever variant the literal builds, no byte any variant's field
                 reads is left to the prefill.  `db_vars`
                 is keyed by the local (every `OpDatabase` site must cover);
                 `mint_tps` by the element type (every mint group in the function
                 must).  APPLIED IN THE IR, once for every backend
                 (`opt::complete_write`, in `close_program` ahead of
                 `(R-LoopRecord)`): the two keys are stored on the function
                 (`Definition::no_prefill`), the IR keeps `OpDatabase` and
                 `OpNewRecord`, and each backend reads the fact where it writes
                 the mint — the interpreter's code generator emits the twin
                 opcode (`OpDatabaseNP`, `OpNewRecordNP`), the C its
                 no-prefill mint, which still zeroes the element's bytes: the group
                 writes every FIELD, not a type's padding, and a persisted image
                 holds the same bytes on every backend (`Stores::record_new_np`,
                 the C's mint).  The null arm above is SPELLED in the IR: each
                 copy into a field of an element a group builds is flagged
                 `COPY_FRESH_DEST`, whose null source every runtime writes as the
                 field type's default walk (`Stores::copy_null_into`, the C's
                 default image) — flagged whether the rule is on or off.  The oracles: the switch (`LOFT_NO_COMPLETE_WRITE=1`) and
                 `LOFT_POISON_CLAIM` (a field read before any write reads poison).

  (R-ElemFirst)  a local vector consumed EXACTLY ONCE as a record-literal field of
                 an append (`out += [R { f: v, … }]`) is built INSIDE the appended
                 element: the element is minted at the FIRST paired temp's
                 declaration site (the mint claims the slot; the LENGTH BUMP stays
                 at the append's finish, so the element is invisible until then —
                 and a re-mint overwrites the same invisible slot), each temp is
                 bound to the element's own field slot (a vector value IS the ref
                 to its handle slot), the build targets it in place — an adopted
                 callee then delivers its record DIRECTLY into the element — and
                 the append site keeps its scalar sets and finish while the
                 reservation, the mint, the paired handle-zeros and the paired
                 copies vanish.  The invariant: every field is written before the
                 finish — by the prelude mint's prefill, a paired build, or the
                 kept sets.  Gates: declaration and append are top-level
                 statements of ONE block (an if-arm append strands unfinished
                 elements per skipped iteration) — or (@PLN164 E-2b) the append
                 stands in EACH arm of an `if` that block holds, into the same
                 destination with the same temps, and the two arms share ONE early
                 element: the second arm's mint becomes an alias of the first's,
                 each arm keeping its own writes and its finish; no statement
                 between them jumps out of it (a `return`, `break` or `continue`
                 strands the element the same way, holding what the temp built);
                 nothing between them names `out` in a way that reaches its
                 collection (for a FIELD destination a naming that reaches only
                 another field moves nothing, `namings_avoid_place`); and nothing
                 between them READS A VIEW the early mint may have moved — the
                 mint is the append's GROWTH brought forward, and `(B-Disturb)`'s
                 copies were placed against the growth where the IR has it
                 (loft#1553): a local whose deps close over `out`'s store, and,
                 where that store is a caller's, any heap parameter (a caller may
                 hand an element in beside its container), decline — except a
                 local whose every binding views a SIBLING field, whose
                 collection the growth does not move; the temp's declaration is its ONLY
                 binding (a rebind points the temp at another store, and the
                 element keeps what the declaration built); the temp's
                 whole-function mentions reconcile to its build plus the one copy
                 (a later read or a second consuming append declines — though an
                 INTERVENING append merely reads the slot and the later one may
                 pair), where an admitted function's own EXIT copies are not
                 mentions (the value form drops them, `(O-ViewField)`); `out` is
                 never rebound, and its element a plain struct stored inline.
                 `out` is a local vector, or (@PLN164 E-2) a collection FIELD of a
                 record variable — a parser appending into `sc.ops` — and the temp
                 is a local built from a literal, or (E-2) the result of a call
                 handed a hidden buffer that serves it alone: the call is then
                 handed the element's field as that buffer, which is `(R-Place)`'s
                 "the buffer IS the place" with the place made to exist by the
                 early mint, and it needs `(R-Place)`'s callee condition — a
                 callee that FILLS its buffer and never mints into it — and its
                 argument condition — no other argument names `out`.  A value the
                 list does not declare keeps its copy into the early element.  The
                 literal-built temp, the call-filled temp and the joined arms are
                 applied in the IR, for every backend (`opt::elem_first`): the mint
                 and the vector-handle zeros at the first declaration, `t =
                 OpGetField(elm, off, ftp)` (or the call handed that field), the other
                 arms' element renamed to the minted one — an ALIAS would be a `Set`
                 between record variables, which binds a copy (`(B-Copy)`).  The
                 comprehension row and a function whose exits copy a temp (the view
                 plan) are still the writers' (`LOFT_NO_IR_ELEM_FIRST=1` hands them
                 every form).
                 THE COMPREHENSION CLAUSE: a row built by a comprehension and appended
                 as a WHOLE element of a local vector of vectors (`[for y { [for x {
                 … }] }]`) is the same build with a third declaration shape and a
                 whole-element destination — the row's vector, declared through its
                 `__vdb` buffer INSIDE the comprehension's block, is bound to the
                 element (the element of a vector of vectors IS the inner vector's
                 handle) and the `OpCopyRecord` into the element vanishes.  Gates: the
                 block's value is read by the copy alone, the row's vector and its
                 buffer are named only inside the block (the buffer also by its
                 declaration and frees), the block names neither `out` nor a view of
                 its elements and jumps nowhere outside itself, and the block LOOPS —
                 a body that loops again holds no push window on `out` (R-PushFill),
                 the one raw address into `out`'s store the row's growth could leave
                 stale; everything else held on that store is refreshed or declined per
                 pass already, because the element's own mint grows it.  The append
                 group stands in the body of the LOOP that builds the outer vector, so
                 a loop body's statements consult the same overrides a block's do.

  (R-ElemFirst)'s C clause
                 the C writer applies the literal-built temp appended into a local
                 vector: at the first temp's declaration the append site's own
                 reservation, mint and vector-field zeros run (a fresh C slot is not
                 zeroed, so the zeros move with the mint), each temp is bound to its
                 field slot, and the append site skips them and the paired copies.  A
                 pair whose container the writer holds a header, push header or window
                 for keeps the plain form, as do an append in each arm, a call-filled
                 temp and the comprehension clause.  `fronds` −39 % (gcc) / −40 %
                 (clang).  Site: `c::body::elem_first`; switch `LOFT_NO_ELEMENT_FIRST`.

  (R-LiteralAppend) a record literal bound to a local L whose one use is its append
                 (`t = T { … }; v += [t]`) is built in the appended element, as
                 `v += [T { … }]` already is: the element is minted first and the
                 literal's field writes go to it, then the finish; L's store, its
                 copy into the element and its free are gone.  Admitted per statement
                 list where the mint, the scalar field writes, the element's mint, the
                 copy, the finish and L's free are consecutive statements, L is named
                 nowhere else in the function, and every field value is SIMPLE — a
                 literal, a scalar variable, or a store-free scalar operator over
                 those — because the values now run after the element's mint, which
                 may move the vector's records, and a value that reads no record
                 cannot read a moved one.  Every decline keeps the copy.  Decided in
                 the scope pass, so both backends run the rewritten IR.  Site:
                 `literal_append::rewrite`; switch `LOFT_NO_LITERAL_APPEND`; trace
                 `LOFT_TRACE_LITERAL_APPEND`.

  (R-ValueRecord) a function whose result is a PLAIN NO-HEAP RECORD of at most eight
                 scalars (an `integer` only at its 8-byte width), an INLINE sub-record
                 contributing its own scalars at the summed offset, returns those
                 fields BY VALUE — a Rust tuple, in registers — instead of writing them
                 into a return buffer the caller then reads back.  Admission is a
                 FIXPOINT over two gates, because a tail may forward another admitted
                 function's result and a site may bind a branch of admitted calls:
                 the BODY gate asks that every result position be a VALUE LEAF — an
                 `Object` build of the function's own record (the tuple of its writes),
                 a call to an admitted function (its tuple, forwarded), a value local,
                 or a borrowed VIEW of the record (the tuple of its field reads; a view
                 is never freed, so reading it is all the value form owes), where a
                 DISCHARGED view returned through the buffer (`return v[i]?`: the copy
                 of the view-or-default into the buffer and the buffer's return) is the
                 leaf its copy SOURCE is, the mint, the copy and that return dropped
                 with it — a heap
                 field of the record that (O-ViewField) admits is a VIEW LEAF, the
                 reference to the place it views delivered in the tuple instead of a
                 claim of its own, and a record whose every heap field is such a leaf
                 counts as no-heap here — and that
                 the return buffer be mentioned only where the value form drops the
                 mention (a converted `Object`, a dropped buffer argument, a free); the
                 SITE gate asks that every admitted call stand where a tuple is
                 consumed as one: a result position of an admitted body, the right of
                 a VALUE LOCAL (a local whose every assignment is a value shape and
                 whose every use is a field read, a free, a store-identity test, a copy
                 FROM it, or a `return`), or a dropped statement; an argument, a field
                 value, a return from a non-admitted function or a local that also
                 takes a record declines the callee — except a FORWARD: a call handed a
                 buffer `b` whose answer is bound back into `b` (the lowering of
                 `return g(…)` in a function that keeps its record, and of a call arm of
                 a value branch whose join takes a record) writes the tuple
                 into `b` at the site exactly as `g`'s own exit would have — `b` minted
                 where it is absent, every scalar set, a view part's vector copied —
                 and evaluates to `b`, so `g` stays admitted everywhere else.  The record form's three guards
                 then read as the tuple says: a free of a value local is nothing, a
                 store-identity test against one is always distinct (so the free it
                 guards is unconditional — the ownership change a selecting tail
                 carries: the record form declined that free exactly when the buffer
                 was the result), and a copy FROM one MATERIALISES the tuple into the
                 destination with one typed write per field (a view part: the field
                 emptied, then the deep copy of what it views), which is how a builder
                 delivered into a push slot lands without a call or a buffer; and a
                 buffer local whose every mention is one of those drops — a dropped
                 argument, a free, the pool's release before a reuse, a test against a
                 value local — is DEAD, and its
                 mint and its frees emit as nothing.  An OWNED
                 record at a tail declines: the value form would have to mint per call
                 what the buffer form reuses.  Every function a fn-ref dispatch can
                 reach declines, read from the emitter's own arm scan
                 (`fnref::dispatch_arms`) so the two cannot drift.  Two boundaries keep
                 the record contract: the LIVE-RELOAD arm answers a `DbRef` and so
                 reads the fields back out of it, and a library's CDYLIB BRIDGE
                 materialises the tuple into the destination record it already owns —
                 so the C ABI is unchanged while loft-to-loft calls inside the library
                 take the value path.  A compiler `__lift_` temp is never a VIEW leaf:
                 it owns the store its whole-record bind mints (the record form hands
                 that store up as the result), so read as a view it leaks one record
                 per call; bound from a bare view it is a VALUE LOCAL — the tuple of the
                 view's reads — and a whole-value read of a value local at a value
                 position (the tail of a branch arm, the right of a value local, a
                 return) is a use the tuple serves.  A body's value locals are admitted
                 TOGETHER — the join local of a selecting branch and the lifts its arms
                 bind justify each other — by an optimistic growth from the body's
                 views, admitted calls and `Object` builds, pruned to a consistent set.
                 And a whole-record bind INTO a value local takes the plain assignment:
                 the mint and the deep copy `@FR-B-Copy` spells for a record local are
                 the store the value form exists to drop (a generic instance's
                 selecting tail lowers as a statement join whose arms each bind the
                 join local from a parameter's view).  The TUPLE lists its elements in
                 field order, but a literal's field values run in the order the literal
                 WRITES them: an out-of-order fill binds each value first, in that
                 order, so a field expression with an effect runs where the program put
                 it.  BOTH BACKENDS (@PLN180): where the whole shape is a flat record
                 (or one whose heap fields are `(O-ViewField)` view references)
                 returned from an object literal to callers that only read its fields,
                 the decision is made in the IR (`value_record::rewrite_program`, at the
                 top of `byte_code_from`, so the closed program only): the callee
                 returns `(a, b, …)` in fill order, the local is a tuple read by
                 `TupleGet`, and the buffer's null init, mint guard and frees leave the
                 IR, so the interpreter claims no store for the call.  Its candidates
                 are this rule's admissions with one gate left out: a site that
                 consumes the record as an OPERAND (an argument a record parameter
                 takes, a field value) declines nothing there, because the IR keeps
                 that site on the record form and serves the carriers with a TWIN
                 (`value_records_twinned`) — no site runs other code than before.  A
                 return buffer followed only by hidden WORK buffers (a callee's own
                 vector the caller hoists) is dropped at its index, the work buffers
                 kept.  Native finds only what the IR declined: an open build (where
                 whole-program IR rewriting is skipped) and the leaf shapes (narrow
                 scalar fields, inline sub-records, returned views, forwarding or
                 materialising exits) whose IR spelling would remove no interpreter
                 work.  Switches
                 `LOFT_NO_IR_VALUE_RECORD=1`, `LOFT_NO_VR_TWIN_SITES=1` (the operand
                 decline again); guards `a-small-record-returned-to-a-reader-is-a-tuple.loft`,
                 `a-small-record-handed-on-as-a-record-keeps-its-tuple-elsewhere.loft`,
                 and `make rewrite-census` for the admissions.
                 NULLABLE CLAUSE (`--native`, `(N-Road)`, C144): a `-> S?` of a record
                 this rule admits returns the tuple of `S`'s fields followed by a
                 PRESENCE word, `(f₁, …, fₙ, bool)`.  An ABSENT tuple holds every
                 field's null and `false`, so a field read is the same tuple index as
                 on the dense tuple and answers what a read off the null record
                 answers; `if x` and `x == null` read the presence word; a field write
                 through an absent tuple is dropped and reported (`@FR-E-Report`), as
                 the setter's `rec == 0` arm does.  The two layouts are two KEYS
                 (the record type, and the record type with `NULLABLE_LAYOUT`), so a
                 site, a leaf, a local and a parameter agree on a key or decline: a
                 nullable tuple is never handed where a dense one is expected (a dense
                 tuple parameter, a fn-ref hand-off).  A copy FROM a nullable tuple
                 into a record is the copy of a value that may be absent: present, one
                 typed write per field; absent, the record copy's own null arm — a
                 destination just created is written absent, an existing one keeps
                 what it held (`@C137`).  A copy from a DENSE tuple is that write only
                 where the tuple is surely present.  A presence test of a dense
                 COMPILER TEMPORARY is never served: its preamble `null` is what the
                 release machinery tests where no bind ran.  Leaves of
                 a `-> S?` body: its own `Object` build (present), the bare `null`
                 sentinel (absent), a `-> S?` call or `τ?` value local, and a leaf
                 whose own tuple is DENSE — a `-> S` call, a dense value local, and a
                 VIEW of the record, `S` or `S?` — WIDENED where it stands by
                 appending the presence word: for a view whether its reference names a
                 record, which is what the record form's null test reads, and `true`
                 for a dense tuple that is SURELY PRESENT.  PRESENCE CLAUSE
                 (`(N-Store)`): a dense tuple has no absent spelling, so a `null` a
                 program stored into a dense slot is gone once that slot is read into
                 one, and a constant `true` would answer "present" for it.  A dense
                 tuple is surely present when it is a build, the result of a function
                 whose every result is surely present, or a local bound only from
                 those; a view read in a dense body, a tuple parameter and the result
                 of a function that returns either are not.  What stands where a
                 nullable tuple is expected and is not surely present CARRIES its
                 presence: a dense tuple parameter takes the nullable layout (the call
                 site reads whether its argument names a record), a dense function
                 returns it, and a dense parameter handed such a tuple takes it too —
                 the layout follows the value, the source type does not change.  The
                 positions that ask are a result of a function that returns the
                 nullable layout, an argument of a nullable tuple parameter, the
                 source of a whole-record copy, a `null` among a dense function's
                 results, and — for parameters — a bind of a `τ?` local.  A
                 presence test of a surely present dense tuple is the constant.  A
                 function reached through a fn-ref keeps its ABI, and what cannot
                 carry its presence keeps the record.  Layouts JOIN: the arms of a value
                 branch, and the binds of one local, carry one key, or the dense and
                 the nullable key of one record, which is the nullable one — so a
                 `-> S?` that joins a `τ` with a `τ?` is admitted wherever its all-`τ`
                 twin is (`(N-Road)`).  A copy made under a presence test (`if x is
                 null { null } else { copy x into the buffer }`, the delivery
                 `(N-Road)` excepts) is the leaf its source is.  A `τ?` value local is
                 declared absent and a bind of `null` makes it absent again.  Declined,
                 costing the rewrite only: a nullable record that owns heap (a view
                 leaf's null is a REPORTED one, which the absent tuple does not spell),
                 a `??` whose default is a record LITERAL outside an admitted body (a
                 default that is a `-> S` call is a dense leaf, widened), and the IR
                 pass above (the interpreter keeps the record).  A cdylib bridge writes a present tuple into its destination
                 and answers the null record for an absent one.  Switch
                 `LOFT_NO_NULLABLE_VALUE_RECORD=1`; guards
                 `a-nullable-record-returns-its-fields-in-registers.loft`,
                 `1990-a-nullable-result-that-joins-a-dense-leaf-returns-in-registers.loft`,
                 `1993-a-nullable-record-parameter-crosses-as-its-fields.loft`,
                 `1994-a-null-stored-into-a-dense-record-slot-reads-back-null.loft` and
                 `1997-a-copy-of-a-dense-slot-that-holds-null-is-null.loft`.
                 The C's POINTER clause: a tuple parameter of three or more members
                 that the body only READS — every mention a field or sub-record read,
                 a presence test, a copy's source, a release (nothing, for a tuple), a
                 bind to another variable or a by-value argument — arrives as
                 `const loft_tupN *` and is read through it, the caller handing the
                 address of its own struct where the argument is a variable no other
                 argument of the call names, else of a temporary.  A struct over two
                 words otherwise crosses on the stack, written field by field and read
                 back wide, at every layer of a call chain.  A function with an `__apv`
                 twin keeps its tuples by value.  `Cx::vr_ptr_params` decides it once
                 for the signature, every call and every variant; switch
                 `LOFT_NO_VR_PTR=1`; guard
                 `a-read-only-record-parameter-reads-the-callers-value-at-the-call.loft`.
                 ARGUMENT ORDER CLAUSE: a tuple argument's fields are the values the
                 callee would read — the record as it stands when the call is made,
                 after every argument is evaluated, as the record form reads them in the
                 callee.  So where another argument may write and every tuple argument
                 only reads (variables and literals under the reading operators, no
                 variable another argument assigns), the writers are evaluated first, in
                 order and outside the call's own expression, and the fields read after
                 them; a call no argument of which may write keeps its order.  A tuple
                 argument with an effect of its own keeps its place among the arguments,
                 so its effects stay in order.  Guard `tests/value_record_args.rs`.

  (R-DeferredCopy) (C) a record local bound by a COPY under (B-Copy) — a whole-value bind
                 from a variable that is itself a VIEW (`prog = callee_prog`) — that the
                 function only READS is bound by a MOVE, and the copy is taken where it
                 could first be observed.  The bind takes the source's reference and raises
                 the local's flag; the local then views the source's place, and the copy is
                 owed only if that place changes while the flag is up.  Before each
                 statement that may write a store not proven apart from the source's
                 (`call_writes_store` says the operator or callee writes at all;
                 `StoreFacts::distinct`, or two owners this activation created, says the
                 store or the records it writes differ), a GUARD takes the copy:
                 INDEX GUARD where every deferred bind's source is an element view `V[e]`
                 (a `??` discharge allowed, no projection) and the statement writes a path
                 rooted at `V[k]` — a setter's first operand, `OpCopyRecord`'s second, the
                 root the outermost `OpGetVector` over a pure path, `k` a variable or a
                 literal: the copy is taken when the flag is up and `V[k]` resolves to the
                 element the local views (`loft_dc_is_elem`: positions, so a negative index
                 counts from the end as `get_vector` does).  Single ownership makes it exact:
                 a write rooted at another element changes no record a view of this one
                 reaches, and a growth, removal or rebind of `V` is a write no index names.
                 FLAG FALLBACK for every other such statement: the copy is taken when the
                 flag is up.  A source released under `COPY_FREE_SOURCE` is a callee's
                 fresh temporary and writes nothing the local views; a buffer that holds the
                 null reference at every mention (a callee's `__ref_N`, which it mints into)
                 names no store that exists, so a call handed one writes none of them.
                 A value whose type reaches a stored pointer (`reference<τ>`) is apart
                 from nothing — a pointer names a record in any store, so two stores
                 being different does not keep it out of the source.  A plain argument
                 whose record type reaches no pointer owns a tree the caller built,
                 disjoint from every record this activation minted or placed (single
                 ownership); a hidden buffer is left out, as its store can be cleared
                 whole.  A promoted work buffer is apart from every source not placed in
                 it, and a compiler temporary bound only as a path off a variable (a
                 call's destination) is judged as that variable.  Nothing changed the
                 place between the bind and the guard, so the values are the copy's:
                 the copy (B-Copy) owes holds, later.  Any other bind of the local lowers the flag: a view
                 bind must still see writes to its place (B-Disturb).  Required: an owner
                 witness (`@FR-O-Witness`, it records whether the local owns its copy, so a
                 deferred view is never released); every mention of the local and of each
                 reference derived from it (`op = prog.ops[pc]`) a read (`reads_only`); no
                 text borrowed from it; no bind that steps into the local's own place
                 (`t = t.kids[0]`), which would lower the flag of a local that still views
                 the source; a type whose records the remap follows (structs,
                 struct-enum variants, plain vectors).  At the copy point each derived
                 reference LIVE after it (`lease::Frame`'s per-path liveness) moves to the
                 same position in the copy (`loft_dc_remap`), each address held for one is
                 derived again (`@FR-R-RecPtr`), and a point after which the local and its
                 views are dead is not emitted — a point inside a guarded release included,
                 which reads nothing, so it is as live as the statement after it
                 (`LOFT_NO_SCAFFOLD_SITE=1` reads it as reached nowhere, and a copy taken
                 there, after the local's witness was released at exit, is never freed;
                 guard `loft-suite/rules/rewrites/R-DeferredCopy/no-deferred-copy-is-taken-in-an-exit-release-after-the-local-is-dead.loft`);
                 no header is held for a path rooted at either.  A static rule: one flag per local, no registry of views.  The copy
                 happens once per changed place instead of once per bind — in an
                 interpreter's call loop, once per function lowered instead of once per call
                 — and in the self-host's `run` not at all, since `prog` is bound again
                 before its old value is read on every path (fib(25): GCC 150 → 47 ms,
                 Clang 90 → 31 ms; `mix` and `collatz` within 1 %).  Switch
                 `LOFT_NO_DEFERRED_COPY=1`; trace `LOFT_TRACE_DEFERRED_COPY=1`; design
                 `bench/portal/analysis/deferred-copy.md`; guard
                 `loft-suite/rules/binding/B-Copy/a-deferred-copy-keeps-the-value-it-was-bound-to-whatever-the-source-does.loft`.

  (R-WriteBack)  (scope pass, both backends) a plain bind of a place under (B-Copy) —
                 `x = P`, `P` a vector element (`v[i]`, its `?` / `!` discharge) or a
                 field (`o.f`) — that the function writes through keeps the VIEW of `P`
                 when `x` is written back whole into `P` (`P = x`, the same spelling) as a
                 statement of the bind's own block, and between the bind and the write-back:
                 no exit leaves that block (a `return`; a `break` or `continue` whose loop
                 encloses the bind; the block's end; a rebind of `x`); no variable of `P`'s
                 spelling is assigned; no other route reads a field `x` has written — a
                 field read off an element of `P`'s container (a loop variable over it, a
                 projection spelled like `P`) is compared offset by offset, its length reads
                 none, and any other mention of the container or of a local bound to it
                 whole reads every field; and no other route writes `P` (the walk's
                 `Written` event: the write-back reads `x` after the write).  A write
                 through `x` that is not a scalar field set on `x` itself counts as every
                 field; a write through `x` after its write-back takes the copy.  The
                 binding's own reads see its writes either way, the place ends holding
                 `x`'s value either way (the write-back copies `x` home, or the view onto
                 itself), and nothing else reads what differs between them, so the copy is
                 unobservable.  `LOFT_NO_WRITE_BACK_VIEW=1` keeps every copy; trace
                 `LOFT_TRACE_DISTURB=1` (`[write-back]` names why a copy was kept); guard
                 `rules/binding/B-Copy/a-bind-written-back-into-its-place-answers-as-its-copy.loft`
                 and `tests/callee_disturb.rs`.

  (R-HostStore)  a write-back `t.f = g(t.f, …)` (`write_back_call`) whose callee answers, on
                 every return, only its argument handed the field's child or its return
                 buffer — and uses that buffer only as a buffer: minted by `OpDatabase`, its
                 fields written, tested, a release's witness, answered — hands the callee a
                 buffer naming `t`'s STORE and no record (`OpStoreBuf`, `keys::STORE_BUF_BIT`):
                 the callee's `OpDatabase` claims its record there and the field ADOPTS it by
                 its number (`OpAdoptChildRec`); the argument handed back is the child the field
                 already holds.  Before, every such call minted a store, the write-back copied
                 the record into `t`'s store and freed it.  A callee answering anything else —
                 a child of its argument (`return t.right`) — keeps the copy: adopting such a
                 record by number would make it a child twice.  Decided after every body is
                 settled, on the callee's final IR (`host_store::rewrite_program`).  Measured:
                 21_tree `build_rec` 3.14× → 1.92× Rust.  `LOFT_NO_HOST_STORE=1`,
                 `LOFT_TRACE_HOST_STORE=1`; guard
                 `loft-suite/rules/rewrites/R-HostStore/a-recursion-builds-its-result-in-the-field-it-is-written-to.loft`.
                 LITERAL CLAUSE: a record literal's out-of-line field handed a call's answer —
                 `Add { l: gen(…), r: gen(…) }`, `lift = gen(…)` then `OpSetChildRec` into
                 the node's field, the lift named nowhere else but by its frees — where every
                 answer of the callee is its buffer (its literal exits build there, (R-Place)'s
                 callee clause): the call is handed `OpStoreBuf(node)`, the field adopts the
                 answer by number, and the answer's store is freed only where it is not the
                 node's (`OpFreeRefIfDistinct`, a fallback copy).  The recursion then builds
                 the whole tree in the store its first caller names.  22_expr `expr_build`
                 9.07× → 0.66× Rust; guard `…/R-HostStore/a-result-built-in-its-hosts-store-is-adopted-and-released-once.loft`.
                 RESULT CLAUSE: a function whose every answer is a literal it builds or the
                 result of a call to itself — `simplify`: `a = simplify(l)`, `b =
                 simplify(r)`, then `b`, `a`, a node over both or a fresh literal — and whose
                 results are only read by a function answering a plain value, adopted by an
                 answered literal's field, answered or freed, each bound at most once on any
                 path and never in a loop, never handed to a call to itself: the function
                 gets two bodies (`LOFT_NO_HOST_RESULT_STATIC=1` keeps one that asks the
                 buffer's kind at run time).  The ENTRY body makes a store of its own,
                 calls the STORE body (`f@hs`) with a buffer naming it; the store goes with the
                 answer, which is never null.  The store body is only ever handed a live store
                 buffer: every call to itself is handed that buffer and every literal is
                 claimed in its store, so each result and literal of the recursion is a record
                 of that one store, never its root and never another result's record (a
                 record a caller offers is never written).  A function a caller hands a store
                 buffer of its own is declined.  `Add { l: dbl(l), r: dbl(r) }` with no result
                 bound before it never hands a child a buffer that names no store (guard
                 `…/R-HostStore/a-call-inside-an-answered-literal-is-built-in-the-literals-store.loft`);
                 a field adopts a result by number and the local
                 lets go of it (null), so each record has ONE owner — a field, the caller or
                 one local; a result a path drops is released as a record of the store, with
                 what it owns (`OpFreeRecordIn`, null-guarded); a
                 result is answered as it is — where the parser renamed the answered local
                 onto the buffer, the local is split off and the copy into the buffer
                 (`materialized_view_return`) becomes the answer of the local.  Each result's
                 one bind adopts the callee's record (`deferred_first_bind`).  A tail self-call
                 `(R-TailSelf)` goes with the others to the store body, which is the one that
                 loops: its buffer is the same on every pass, and a result the jump drops is
                 released as a record; the one-body form hands a call the store of an earlier
                 result, which a jump would lose, so it declines such a function.  Decided on the
                 function's own settled IR, its frame laid out again
                 (`host_result::rewrite_program`).  22_expr `expr_simplify` 11.7× → 1.04× Rust;
                 `LOFT_NO_HOST_RESULT=1`; guards `…/R-HostStore/a-result-built-in-its-hosts-store-is-adopted-and-released-once.loft`,
                 `tests/scripts/239-a-recursion-answering-its-own-results-builds-them-in-one-store.loft`.

  (R-MoveChild)  a whole write into an out-of-line field whose value is a chain of child reads
                 rooted at the field's OWN child — `h.f = h.f.g`, `cur = cur.left` through a
                 field link, `slot = slot.right` through a slot parameter — installs that
                 child's record by its number and releases only the record it replaces
                 (`OpMoveChildRec`; `OpMoveSlotRef` for the parameter), where `OpSetChildRec`
                 copied the surviving subtree into a fresh record, its claims too, and released
                 the old one.  The value is the copy's: the moved subtree lay inside the
                 replaced record, which nothing reads afterwards — a view of that record live
                 across the write is copied at its bind, as for any write that may be null
                 ((B-Disturb), `released_children` names the move).  A write-back to a whole
                 variable through a slot parameter takes the child's view and releases the
                 displaced store unless the child lies in it.  Measured: 21_tree `tree_delete`
                 3.65× → 0.68× Rust, with the out-of-line clause of (R-InPlaceLiteral).
                 `LOFT_NO_MOVE_CHILD=1`; guard
                 `loft-suite/rules/binding/B-OutOfLine/an-unlink-moves-and-a-literal-is-built-in-its-child.loft`.

  (R-NoThreads)  a C unit that runs no `par` loop on threads (`loft_par_run`), reaches no
                 engine kernel, and renders or typed-reads no type that nests (a deep walk
                 continues on a fresh thread stack, `loft_deep_call`) — the three ways loft
                 code runs on a second thread — is
                 compiled with `LOFT_NO_THREADS`: it starts no thread and links no thread
                 library (`LOFT_THREADS` stays undefined, `loft_cc.h`).  Its loft code runs on
                 one thread either way, so nothing observable changes.  Switch
                 `LOFT_NO_THREAD_FACT=1`.

  (R-CTail)      the C of a function writes each RELEASE TAIL two of its exits share once.
                 An exit's tail is the unbroken run of release statements straight before
                 its `return`: the scope pass's frees of what the function still owns
                 ((H-Free)), then the writer's own (its texts, its parked work buffers).
                 Written at every exit, a body grows as exits × owned locals, not with its
                 source.  Where the last eight or more statements of a tail are, text for
                 text, the end of a tail already written, the exit keeps its own
                 statements that differ and jumps into the written one.
                 THE INVARIANT: every exit runs the statements it ran before, in the order
                 it ran them, and returns the value it read where it read it.  The rule
                 moves where a statement is WRITTEN, never which statements run, so it
                 asks nothing about what a release does, holds in every tier and on every
                 C compiler, and changes no answer, no free and no leak.
                 PREMISES, each tested per exit, and an exit that fails one is written as
                 it was: (a) a tail statement names only what the function declares at
                 its top level — a name a nested block declares is another object in
                 another block; (b) the statement before the tail is complete, so nothing
                 brace-less governs the tail's first statement; (c) the value returned is
                 a plain name no release of the tail writes — it is read into the
                 function's one result slot before the tail when it was assigned earlier,
                 or when the tail's own read copies a name no other statement of the tail
                 names (a release writes only what it names, so the read sees what it saw
                 at its own place), and at its own place in the tail otherwise.  A body with a
                 preprocessor line stays whole, and so do the parts of (R-CSplit): a part
                 cannot jump into another.
                 WHAT IT DOES NOT DO: two exits whose tails differ in the middle — one
                 frees a local the other does not own yet — share only the end after the
                 difference.  Freeing the union at one epilogue would need the fact that
                 the local is unset on every path to the exit that omits it, which a
                 hand-over without a reset does not give; that is a rule of the scope
                 pass, not of this one.
                 Measured on the loft-written elaborator (6324 functions): the unit
                 72.0 → 65.5 MB, its largest function 80 529 → 37 576 lines, 253
                 functions shortened.  Switch `LOFT_NO_C_TAIL=1`; `LOFT_TRACE_C_TAIL=1`
                 names each function shortened.  Site `src/c/tail.rs`.

  (R-CTable)     the C of a function (R-CSplit) writes in parts writes each RUN of eight or
                 more releases as data: one call, `loft_release_run(cx, loft_fr, <alphabet>,
                 <run>, n)`, over two tables written once after the function's frame struct
                 — the alphabet holds each distinct release of the function (its kind, its
                 variable's offset in the frame, the witness offset of a distinct release,
                 the slot a work text is parked in), and a run is the indices of its
                 releases, a run that ends another reusing that run's tail.  A part keeps
                 every exit's releases ((R-CTail) cannot share them across parts), so a
                 long function's C is mostly releases: one statement each, at every exit.
                 THE INVARIANT: (R-CTail)'s — the loop runs the releases the run held, in
                 their order, so the rule moves where a release is WRITTEN, never which run;
                 it asks nothing about what a release does and changes no answer, free or
                 leak.
                 PREMISES, each tested per statement, and a statement that fails one ends
                 the run: (a) it is one of the four release forms the writer emits
                 (`loft_free_var`, `loft_free_var_distinct`, `loft_wpark_put`,
                 `loft_text_free`), alone on its line, its context `loft_fr->cx`; (b) every
                 variable it names is a field of the frame struct (`loft_fr->NAME`), and a
                 parking slot a file-scope static, so the tables name them by offset and
                 address.  Only parted functions: their code is large, so the straight-line
                 releases miss the instruction cache at each exit, where in a small hot
                 function the statements are faster than the loop (1.4x per release up to
                 64, the D0 measurement in plans/229-c-release-size.md).
                 Switch `LOFT_NO_C_RELTABLE=1`.  Site `src/c/reltable.rs`, the loop
                 `loft_release_run` (`loft_rt.h`).

  (R-CSplit)     the C of a function body over the SIZE BUDGET is written as a chain of
                 parts.  The budget is 300 runtime-call sites in one body — the measure
                 that follows a C compiler's optimiser time, which for MSVC's `cl /O1`
                 grows about with the square of it above 400 sites.  Consecutive
                 TOP-LEVEL statements of the body move into `LOFT_NOINLINE` functions
                 `<fn>__part<k>`, which the function calls in order; a parameter and a
                 local more than one part names live in one frame struct the function
                 owns and hands each part by pointer, and a local one part alone names
                 stays that part's own unless its address is taken.
                 THE INVARIANT: every statement of the body runs once, in the order it
                 ran, on the same objects.  The rule moves where a statement is WRITTEN,
                 never what it does, so a split changes no answer, no free and no leak.
                 A part that holds a `return` leaves the value in the frame and answers
                 1; the function returns it where the body did.
                 PREMISES: a cut falls only on a statement boundary of the body's top
                 level — never inside a loop, an `if`, a `match` or a block's value; a
                 `goto` and its label share a part; the hold list (`LOFT_HOLD`) stays in
                 the function; no cut falls inside a preprocessor conditional — one
                 inside a statement moves with it, a top-level `#if … #endif` region
                 that only acts moves as one unit, and a local a region declares is
                 declared under the region's condition wherever it is written.  A body
                 the pass cannot read for certain stays whole: a `setjmp`, a directive
                 other than a conditional or `#line`, a region with an `#else` or one
                 that both declares and acts, a block comment over lines, a label it
                 cannot place.
                 TIERS: every semantics build.  A shipped unit (`--ship`, an ESP app)
                 keeps every function whole, so its C is the C it is without the rule
                 (`functions_whole`), unless `LOFT_C_SPLIT_SHIP=1` asks for the parts.
                 The body is written both ways, the parts under `#if LOFT_C_SPLIT_ABOVE
                 > 0 && <its sites> > LOFT_C_SPLIT_ABOVE`, and each C compiler takes the
                 parts above its own size (`loft_cc.h`): MSVC above 300, for its
                 optimiser time; gcc and clang above 2000, for their memory, since below
                 that a split only costs a hot function its registers.  Either arm
                 holds the same statements, so the compiler's choice changes no answer.
                 Measured on `cl /O1`, the eight slowest programs of the C sweep: 592 s
                 whole, 98 s in parts, every answer the same.  Switch `LOFT_NO_C_SPLIT=1`;
                 `LOFT_C_SPLIT=<n>` sets the budget and writes the parts alone;
                 `LOFT_C_SPLIT_ABOVE=<n>` (or `-DLOFT_C_SPLIT_ABOVE=<n>`) the size; `LOFT_TRACE_C_SPLIT=1` names each function split.  Site
                 `src/c/split.rs`; guard `tests/c_split.rs`.

  (R-Inline)     a loft function the C writes in at most twelve statements is declared
                 `static inline`, its frame wrapper with it, and its body is ALWAYS
                 inlined into that wrapper (`LOFT_HOT_INLINE`): wrapper and body are one
                 unit, which the compiler takes into a caller or not as a whole.  Hinted
                 alike, gcc could take the wrapper into a loop and call the body out of
                 line, every argument handed over twice (stage `pack_instances` +25 %).
                 THE CYCLE CLAUSE: a body whose calls reach it again (`fact`, `is_even`
                 through `is_odd`) keeps the `static inline` hint and is not forced: forced,
                 its call through the wrapper is a cycle of forced inlining, which gcc 16 at
                 -O3 compiles wrong where the wrapper pushes a frame (`fact(10)` answered
                 181440 on Windows under `LOFT_STRICT_STORES`; `tests/leaf_chain.rs`).  Site
                 `on_call_cycle` (`src/c/mod.rs`).  The
                 hint changes no
                 observable behaviour; what it moves is the C compiler's inlining
                 budget, so a small helper a hot loop calls — a push through an
                 overwrite-or-append helper, an accessor — is taken into its caller,
                 whose locals then stay in registers across what was a call.  GCC
                 left such a helper out of line at -O3 and reloaded the caller's
                 spilled state after every call (bench 20's interpreter loop: -69 %
                 cycles); Clang decides without the hint.  The bound is SIZE because
                 hinting every function moved other rows 2-3 % either way, the
                 twelve-statement form none beyond noise.  Counted by the writer
                 (`FnWriter::write`), declarations, frame sites and the lines that
                 only close a block or open its `else` excluded — they are no
                 statements, and counted they kept a seven-statement accessor twin
                 (`hexset_get__inv`) out of line with eight arguments crossing on the
                 stack: hex_form `side_edges` −67 %, hex_place `combine_cut` −51 %,
                 hex_field `trace` −40 %, hex_roof `roof_match` −37 % when they stopped
                 counting (gcc ship lane, 119 library routines: 6 faster, 112 the same,
                 hex_world `get_cell` +2.8 %; clang: hex_edge `passable` −15 %, 118 the
                 same, none slower).  `LOFT_INLINE_COUNT_BRACES=1` counts
                 them again.
                 Switch `LOFT_NO_INLINE_HINT=1`.
                 THE TWIN CLAUSE: an `__inv` twin (R-Inputs) of at most 64 statements
                 is declared `static inline` too, its wrapper with it.  A twin exists
                 only because a LOOP holds its inputs for the call — every call of it
                 is a hot call by construction — so taking it into its caller keeps
                 those held inputs in registers, the twin's whole point, where an
                 out-of-line twin passes them, often on the stack.  And its HELPERS
                 with it: a plain function of at most 80 statements that the twin calls,
                 or that the LOOP calling the twin calls, is hinted too, and what those
                 call in turn.  Once the twin is taken in, the loop's function is
                 larger, and GCC stops taking in the other callees it took in on its own
                 before — the hint keeps them.  The root is the loop, never the function
                 around it: rooted at the caller, a `main` that prints rows through a
                 twin hinted the whole bench driver.  Decided once every twin is written
                 (`Cx::hot_helpers`), the candidates written with a storage marker the
                 unit resolves.  Switch
                 `LOFT_NO_INLINE_TWIN=1`.

  (R-Cold)       a runtime helper on the per-element fast path — an element read or
                 write through a holder, a length, a bounds test, a fault note, a
                 diagnostics hook — must INLINE into the emitted code, and whatever
                 shares its body but not its frequency (an error report, a growth
                 step, a watch/verify hook, the off-fast-path re-derivation) is
                 OUTLINED as its own `#[cold]` `#[inline(never)]` function.  The
                 split changes no observable behaviour; what it protects is the
                 compiler's SIZE decision (rustc's for the interpreter's runtime,
                 the C compiler's for `loft_rt.h`) — an inlinable body that carries
                 its cold half loses the inline at every call site, and the whole
                 fast path pays a call for a compare and a load.  `#[inline(never)]`
                 (`LOFT_NOINLINE` in the C) on the cold half is load-bearing, not a
                 hint: without it the compiler folds the halves back together.  So
                 is `#[cold]` (`LOFT_COLD`, `LOFT_COLD_PATH()`): it is the branch weight
                 that keeps the fast path's test a plain branch (except a discharge
                 `(R-NullSelect)` writes as a select in a straight loop) — without it LLVM
                 may turn that test into flag arithmetic paid on every element,
                 and which form it picks then moves with unrelated code nearby.
                 FOLD CLAUSE: an off-fast-path answer computable from what the
                 fast path already holds — no store resolution, no write, no
                 report — is FOLDED IN, never outlined: an element read resolves
                 every index with `vector::elem_index` (a negative index counts
                 from the end, anything else outside answers the sentinel), the
                 ONE definition `get_vector` uses too.  A call is opaque to LLVM
                 even when it is cold and only reads, so two reads of one element
                 stay two reads and the loop around them is too large to unswitch;
                 folded, the read is pure and both merge.  `LOFT_HOIST_VERIFY=1`
                 compares every folded answer with a fresh `get_vector` read
                 (`verify_folded_read`).  A fold is a layout choice like the
                 split, so it is kept only where the lanes show it pays: the
                 TEXT element read keeps its negative-index half outlined,
                 because folded in, in any arrangement, it slowed the text walk
                 of the `join` row and a reader of distinct elements has no
                 merge to gain.
                 ONE-READ CLAUSE: a checked element read resolves the vector's
                 store, collection slot and length ONCE (`vector::rec_and_len`),
                 and answers an in-range index from them inline; only an index
                 `@FR-H-Index` raises on reaches the outlined raise.  A read
                 that asked the length and then the element asked the header
                 twice.  The held walk's own out-of-range half
                 (`get_vector_hoisted` at the walk's end) stays outlined, since
                 the cheaper `get_vector` inlined there grows every held loop.
                 LOFT CLAUSE (the C writer): in a loft function, the `then` arm of
                 an `if` that builds a text in a work text and ends in its one
                 `return` — of a literal, or of a local the arm set to one — and
                 holds no loop, `break`, `continue`, `yield`, function reference
                 or `par` arm, is OUTLINED as a `LOFT_NOINLINE LOFT_COLD` helper
                 taking the function's own parameters, when every other variable
                 the arm names is named outside it only by an empty
                 initialisation or a free.  Those variables are the helper's;
                 the function declares, holds, parks and frees none of them, and
                 runs `if (LOFT_UNLIKELY(test)) { helper(params); return lit; }`.
                 The arm runs exactly as written — the parameters by value or,
                 `&` ones, by pointer; a write to a by-value parameter is read
                 only in the arm, which leaves the function — and its frame
                 sites name the function's own frame, which the helper does not
                 push.  What it protects is the C compiler's inline decision:
                 the arm's work text set up on every call, and the arm's
                 statements counted against `(R-Inline)`'s budget, kept a guard
                 that is two compares on its hot path out of line at every call.
```

**The loft clause, in words.**  The self-hosted bytecode runner checks every operand read and
stack access (`State::code_has`, `can_pop`, `slot_ok`) and reports a failure in a formatted
`fault`; written in place, each check ran 44–70 instructions a call and none was inlined.
Outlined, the shipped runner runs collatz in 2.54 s against 3.71 s, the same answer.  Priced
by hand first: scoping the work text to the arm gave −3.5 %, forcing the function inline with
an unlikely hint −1 %, the outlined helper −24 % on the unshipped build.  Switch
`LOFT_NO_COLD_EXIT=1`; census `R-Cold/loft`, one per arm; `LOFT_TRACE_COLD=1` names every
statement `if` arm that builds a text, outlined or why not.  Guard
`tests/scripts/an-early-exit-that-builds-a-text-is-written-as-a-cold-helper.loft`; pin
`c_emit` `an_early_exit_that_builds_a_text_is_a_cold_helper`.  Sites: `c::body::cold`
(`cold_plan`, `cold_arm`, `cold_if`), the `undeclared` checks in `c::body`, and
`Cx::plain_params`, which the `__wr` twin shares.

**The twin clause, in words.**  hex_field's `edgeset_count` walks every cell and calls
`edge_mat` → `eg_index` → `eg_dir_from` → `nb_q`/`nb_r` per edge; the loop holds the edge set's
scalars, so it calls `eg_index`'s `__inv` twin with nine arguments, four on the stack.  At 51
counted statements the twin was past the twelve-statement bound, and gcc kept it out of line:
3.1 ns an edge against the Rust twin's 0.43, 7.2×.  Priced by hand in the emitted C
(the hints added and nothing else, hashes unchanged): every `__inv` twin of at most 64 statements
hinted — hex_field `edgeset_count` **0.445×** under gcc (≈ 3.7× the twin), `stencil_rotate`
0.917×, `doc_read` 0.834×, `trace` the same; under clang nothing moves (clang inlines them
without the hint, and runs `edgeset_count` at 1.75× the twin already).  Hinting the plain chain
as well (`eg_dir_from`, `nb_q`) adds nothing there, and FLATTENING the whole call tree is 16 %
slower: what gcc leaves after the hint is its code for the search, not a call.  The helper half
is hex_shape's `wall_chain_walk`: with the twins alone it read **+10.5 %**, because `chain_marks`
now took in seven copies of `eg_index__inv` and gcc then left `hex_neighbor` (73 statements) out
of line in it — 8 calls of it in the disassembly, none without the twins.  It is not gcc's
growth budget (`inline-unit-growth`, `large-function-growth`, `large-function-insns` raised:
no change); it is gcc's own choice for a caller that grew, and hinting what the twin's LOOP
calls up to 80 statements restores it: `wall_chain_walk` **0.780×**, `edgeset_count` 0.450×
(at 32 statements `hex_neighbor` stays out and the row stays at +10.4 %).  Rooted at the whole
CALLER instead of its loop, the clause cost hex_way `track_distance` +18 %, hex_recover
`field_digest` +11 %, assets `keys_near` +5 % (gcc) and graphics `draw_line` +11 % (clang):
`main` calls `print_row__inv` in a loop, and from `main` the walk hinted every small function
of the bench.  Rooted at the loop, those four rows read the same.  `LOFT_TRACE_INLINE=1`
prints every function's statement count and whether it is hinted.

**In words.** @PLN157 § V-h found the class (`hash` paid a third of its row for the
un-inlined fault note BESIDE its checks, not for the checks); loft#1508 and its write
twin re-found it inside `get_elem_hoisted`/`vec_set_hoisted` (7.2 % + 3.2 % of the
`loft_planet` profile, out of line at all 1,302 call sites of one program); the
always-off watch hook cost 1.6 % of a real program the same way.  No switch — this is
a layout discipline, not a semantics rewrite, so (R-Switch) does not apply; the checks
are the instrument: `scripts/inline_audit.py` (which
`#[inline]` functions rustc declined in the loft binary — an `#[inline]` function with an out-of-line
symbol and self time is the candidate).  The fold clause's cells are
`loft-suite/rules/rewrites/R-Cold/fused-element-read-resolves-every-index.loft` e1–e7 (falsified by a fold
that drops the from-the-end resolution: `--native` fails e1, the verifier names index −2),
and `vector::elem_index`'s own unit tests.  The one-read clause took `arguments/parse` from
16.92 to 14.67 ms (−13.3 %) — `Stores::vec_get_or_raise_runtime` was 120 reads per parse at
180 instructions, each reading the length and then the header and length again through
`get_vector` — and `length_vector`, which LLVM kept out of line under `#[inline]`, is
`#[inline(always)]`; with `get_vector_hoisted`'s end-of-walk half inline instead, `mesh_aabb`
ran 68 % slower.  Its cells are `tests/scripts/a-checked-element-read-answers-from-one-header-read.loft`
c1–c8 (falsified by a checked read one element short: `--native` c5 reads `10,7,30`).
Fold sites: `vector::get_elem_at`,
`vector::get_elem_hoisted`, `vector::get_vector` and `Stores::vec_get_or_raise_runtime`
(through `vector::rec_and_len`).  Outlined sites: `vector::text_elem_cold`,
`vector::get_vector_cold`, `Stores::vec_get_raise_cold`,
`Stores::vec_set_hoisted_cold`, `Stores::note_format_fault`'s split,
`Store::raise_out_of_bounds`, `Store::shadow_write`, `State::verify_slot`,
`State::mark_stale_handles`, `Stores::watch_oob_text_report`, and `ops::text_character`
(the ASCII byte is answered inline; the multi-byte snap-back and decode are
`text_character_wide` — a `for c in text` walk paid a call per character, 580 per parse
on the drawing bench).

### A record that owns no heap is copied as its bytes

```
  (R-FlatCopy)   a record copy (`OpCopyRecord`) whose type is a struct or a struct-enum
                 variant that owns no heap, and that keeps its source, is the BLOCK
                 COPY alone: the release of the destination's claims and the walk of
                 the source's claims both find nothing for such a type, so neither
                 runs.  A copy that gives its source up (the exchange and the source
                 release are its own), a traced copy (`LOFT_TRACE_COPY`) and a
                 checked one (`LOFT_COPY_CHECK`) take the full path; the fn-ref
                 hand-off flag the full path consumes is consumed here too.
                 The interpreter keeps the full path.
```

**In words.**  Copying a three-integer `Piece` into a vector ran ten tests before its 24
bytes moved — the foreign-vector test, the trace switch, the exchange, the destination's
release (answered from the type's heap slots), the source's claims walk (absent-collection
test, then the type's heap facts), the copy-check switch — each one answering "nothing to
do" for a type that owns no heap.  zttext's `insert_text` makes one such copy per piece per
insert; the type's heap facts are cached, so the answer is one lookup.  `insert_text` 7.6–8.7
→ 4.0–5.0 ms (≈ −40 %) and `invert` −20 to −30 % on arm64 macOS, hashes unchanged.  Like
`(R-Cold)` it is the runtime's own shape and not counted by the census.  Switch
`LOFT_NO_FLAT_COPY`.  Sites: `OpCopyRecord`, `Stores::flat_record_type`.

```
  (R-FlatCopy)'s emitted clause
                 such a copy whose source is a VARIABLE — the fresh-destination mark of
                 a minted push slot (`COPY_FRESH_DEST`) admitted, since the type has no
                 claims to release in it — is emitted as its bytes, the width a
                 constant read off the schema: from the source's record address to the
                 destination's where the block holds both (`(R-RecPtr)`; a flat copy
                 into or out of a view is a use the address serves, so a minted slot
                 holds its address for its window), and through
                 `Stores::copy_flat_record` otherwise.  A null end, a locked
                 destination, and on the store path a foreign destination, an armed
                 shadow, a traced or a checked copy take `OpCopyRecord`.
```

**In words.**  The runtime clause still asked, per copy, what the type is: its size, its
heap facts, and the fn-ref hand-off flag, a read of the context.  The emitter knows the type
at the site, so it writes the copy as a few moves.  The flag is not consumed: it is set by
an unresolved fn-ref call and consumed by the bind of that call's result, and a copy whose
source is a variable is never that bind.  The address path writes past the copy
instruments, as `(R-RecPtr)`'s field writes do.  zttext `invert` 7.99 → 6.59 ms (−17.5 %,
the hand price), which is `insert_text`'s `np += [p]` per piece
(`bench/portal/analysis/over-9x.md`).  Same switch.  Cells
`tests/scripts/a-record-that-owns-no-heap-is-copied-as-its-bytes.loft`.  Sites:
`hoist::flat_copy` (the admission), `hoist::copy_serves_view`, `ref_ops::emit_flat_copy`,
`Stores::copy_flat_record`; on the C writer `loft_copy_flat`, the bytes from one record to the
other, a null end and a parse result's root taking `loft_copy_record`.

### A result is built where it will live, moved at its last use, and written over a place

```
  (R-Place)      a call whose result has ONE owning destination on every path that
                 keeps it — a field or element of a record living in store S, whether
                 or not that record exists yet — is handed a return buffer CLAIMED IN
                 S (R-Callee: a buffer may be a record the caller offered), so the
                 result is never minted in a store of its own and the later store into
                 the destination is a relocation within S (R-MoveLast).  The callee
                 writes that buffer on every exit: a fresh literal built into it — a
                 struct's, or a record enum's variant (a unit variant too: the buffer
                 has the enum's size, and a smaller variant leaves bytes nothing reads,
                 every read going through the variant its discriminant names) — or a
                 CHAIN exit that hands the same buffer to a callee of which this holds
                 (asked recursively; a cycle declines) — a chain function's buffer is
                 the `__ref_N` the chain renamed it to.  When the
                 destination place EXISTS at the call and no argument of the call
                 reaches it, the buffer IS the place and nothing moves — a field
                 assigned (`h.v = f(…)`) and a field of the record a struct literal
                 is building (`H { v: f(…) }`, which exists once the literal has
                 written its empty handle; a `?` field keeps the replace that leaves
                 it absent).  Declines: a
                 path that reads the result after a RELOCATING store (the destination
                 owns it then, and B-Copy would show — where the buffer IS the place, a
                 read of the result reads what was written and needs nothing); an
                 argument that reaches the destination's store (source and destination
                 alias); a callee that may hand back a store it did not mint (O-Opaque:
                 empty deps license nothing), and, where the buffer IS the place, a
                 callee that MINTS into its buffer on some exit (a projection chain
                 `return g().inner.v` does), which would mint over the place it was
                 handed — a returned collection LITERAL is not one: its wrapper mint
                 on a place answers the place, the collection it held released, so it
                 builds where it lives; a callee
                 that on some exit answers a store other than the buffer it was handed
                 and other than one the caller never owns (the destination would hold
                 the writes of the exit not taken) — THE FOREIGN-EXIT CLAUSE: where
                 every such exit answers a global constant, a parameter or a field of
                 either, the call is still handed the place and the site copies the
                 answer in when it is not the place (`if ans != place { clear(place);
                 place += ans }`: the copy the unplaced call made, now only on the exit
                 that answered elsewhere); a
                 `?`/`??` discharge on the result; a destination that does not
                 unconditionally EXIST at the call — a field of a struct-enum VARIANT
                 exists only while the value holds that variant.  A member of a linked
                 collection group is NOT a decline: the group's maintenance brackets
                 the fill (Col-Group), and a fill that arrives through the buffer
                 instead of an append is one it must see.  A bind INSIDE a loop is
                 admitted through the same argument when the destination is the ONE
                 heap-owning field of the result — its payload — stored into an
                 element appended to a host that is a parameter or a local vector
                 bound before the loop, with the result's scalars read after the
                 store: the buffer is claimed in the host's store on the first turn
                 and cleared on the next (the lazy mint keeps its shape), the field
                 moves by relocation with its source ZEROED — the turn's clear and
                 the callee's refill then find an empty record, and a later read of a
                 scalar reads what the callee wrote — and the exit releases the placed
                 record as a block, so a host that outlives the frame keeps nothing of
                 it.  Declines keep the copy: a read of the payload after the move, a
                 second destination, a nested loop, the local or the buffer named
                 outside the turn, a host bound after the loop or rebound.  Every
                 other call keeps its own buffer.
  (R-MoveLast)   a record-literal field or a field/element assignment whose source is
                 a LOCAL the ownership oracle marks OWNED (O-Owner: never a parameter,
                 a view, a `&` link or a witnessed local) and DEAD on every path after
                 the assignment (O-Complete: no read, no rebind, no hand-off, no
                 free-guard that names it, in this frame or through a callee it is
                 passed to) takes the source by RELOCATION when source and destination
                 share a store — the record's bytes move, its heap handles keep their
                 claims, the source's block is released at the move, and the exit of a
                 path that moved it frees NOTHING, because the state of the local at
                 every exit is a fact the rewrite establishes and writes into the IR;
                 no runtime stand-in (a zeroed source, a null rebind) is substituted
                 for it — and keeps B-Copy's deep copy when they do not: a cross-store
                 move copies every claim anyway, so the rewrite has no gain there, and
                 R-Place is what brings the source into the destination's store first.
                 THE LOCAL CLAUSE: `x = y` for vector locals, where `y` owns its store,
                 is built afresh EARLIER IN THE SAME STATEMENT LIST, is named there only
                 as the destination of writes, and is read only by the rebind, gives
                 `y` up to `x` — the free-source copy, which exchanges the two stores
                 where it can (@FR-H-SwapIn) — and nulls `y`'s witness; a source read
                 or grown after the rebind keeps the copy.
                 THE HOST CLAUSE: a record LITERAL bound to a fresh local, whose
                 vector field takes a vector local at its last use, is the cross-store
                 pair turned around — the literal is CLAIMED IN the vector's store,
                 where the vector already lives, and the field takes it by a HANDLE
                 MOVE (the slot's record number moves, the source slot is zeroed; no
                 element and no heap claim moves).  The vector's store must be OWNED
                 by this frame — the local itself, or the one local it depends on, a
                 work buffer a call filled — and the literal's exit free becomes a
                 store free only where the literal's store is not that one, standing
                 before the owner's free in the same statement list.  Asked on the
                 function's own statement list (the literal is minted once): after the
                 move neither the vector nor its owner is named but by the owner's
                 frees; the literal is bound only by its null init and its mint, never
                 aliased, returned or handed to an op that takes it as an owner.  A
                 later field of the same literal that reads the vector, a literal in
                 a loop, a parameter's vector, a reference naming a record of either
                 store (H-RefHome), and a VIEW of the vector named after the move
                 keep the copy: each would name the literal's element where B-Copy
                 owes the vector's own.  A view of the LITERAL does not — it names
                 the literal's own field under the move and under the copy alike,
                 so a cursor matched after the move (`match cur { … }`) is admitted.
                 THE BUILD-INTO CLAUSE: `a.f = y` for a vector field, where `y` owns
                 its store and is dead after the assignment, may build `y` IN `a.f` —
                 `a.f` cleared where `y`'s build begins, no copy at the assignment —
                 only where nothing in that build names `a.f`'s container: not `a`
                 itself (`s.v = s.v[1..]` slices the field it is about to replace), not
                 a local whose deps reach `a`'s store (`l = a.f; y = [for x in l
                 { … }]` walks the field after the clear emptied it), and no rebind of
                 `a` (the build would land in the record `a` named before it); where
                 nothing between the build's begin and the assignment reads `a.f` by
                 another path (E-Seq: until then it holds what it held); and where the
                 assignment ALWAYS RUNS once the build has begun — not in an arm the
                 build stands outside of, nor after an exit that skips it.  Any of
                 them keeps the build apart and the copy at the assignment.
  (R-ExitVector) a LOCAL VECTOR whose wrapper is minted once and that reaches the
                 function's exit only inside the literal built into the return
                 buffer — `xs: vector<T> = []; …; return Out { xs: xs, … }` — has its
                 wrapper CLAIMED IN the return buffer's store (the buffer ensured
                 first, exactly as the exit ensures it), the literal takes the vector
                 by a HANDLE MOVE — the slot's record number moves and the source slot
                 is zeroed, so no element and no heap claim moves — and every exit
                 releases the wrapper's block, which finds nothing on the path that
                 moved and the whole vector on one that did not.  Between its init
                 and the exit the local is only ever a RECEIVER (the first argument of
                 a native op: a push, a read, a placement host) or a borrowed argument
                 of a loft-defined call, and the wrapper is named only at its null
                 init, its mint, its length reset and its exit frees.  Declines keep
                 the wrapper store and the copy: a rebind or an alias of the local, a
                 bare `return xs`, a copy of it anywhere but the buffer's literal, a
                 mention of it in that literal AFTER the field that took it (the move
                 would be read as empty), a free outside an exit, a wrapper freed
                 nowhere, and a wrapper whose type is not `main_vector<T>` for the
                 local's `vector<T>` (a tuple-destructured local's is typed a level
                 too deep, loft#1757, and a release that walked it by that type would
                 read every element as a handle).  It composes with R-Place's loop clause: a loop whose host is
                 this local places its buffers in the return buffer's store too, so a
                 recursive decoder builds its whole tree in the store of the outermost
                 buffer and copies nothing on the way up.  The move is same-store and
                 into an empty slot by construction; the runtime keeps the copy for any
                 other pair, and `LOFT_HOIST_VERIFY=1` makes that pair fatal.  THE
                 DECLINES ARE ALSO ITS COST ANSWER: widening the rule to an exit that
                 REPLACES the field (the buffer may be a caller's live record, R-Rebind),
                 to a wrapper free before the mint (an early `return d`) and to an exit
                 that stages its scalars first was built and measured (2026-10-30) —
                 correct on every channel, and slower on every row it reached (zttext
                 `insert_text` +15 %, `patch` +6 %, `invert` +4 %, gcc ship), because
                 the wrapper's store is the cheapest place the vector can grow: a fresh
                 store grows at its tail, while in the buffer's store — which may be an
                 argument's — a growth relocates the vector, and every holder over an
                 argument in a loop that grows the local is lost (`opt::apart` cannot
                 prove the argument apart from it).  The exit copy it saves is one block
                 copy.  The cells are
                 `tests/scripts/a-local-built-for-the-returned-literal-is-built-in-its-buffers-store.loft`.
                 The RECORD clause: a LOCAL RECORD minted once in the body's own statement
                 list whose one fate is the copy into an inline field of the literal
                 of the function's ONE exit IS that field — its mint becomes the
                 buffer's ensure, the local a VIEW of the field (typed depending on
                 the buffer, B-View-Base) and a release of what the field held
                 (H-ClearRelease: a refilled buffer still owns its previous value's
                 heap); the copy and the local's frees go.  A fresh mint writes the
                 type's defaults and the field does not, so the construction must
                 write EVERY leaf field (an embedded record's fields flattened in)
                 before it reads one; a statement of that construction may name the
                 local only through fields it already wrote, and the return buffer
                 not at all — a field handed to a call as its buffer (R-Place, the
                 compiler's never-freed buffer variable bound to the field) is such a
                 statement, and a receiver.  Declines keep the store and the copy: the
                 local named outside a receiver position (an argument of a user
                 function, an alias), rebound, freed outside the exit, a second exit,
                 a struct-enum payload, anything else writing the field's bytes.
  (R-ReturnField) the returned FIELD of an OWNED local — `p = mk(…); return p.a`, its
                 view-local spelling `v = p.a; return v` (EVERY bind of `v` a field of that
                 one local: a `??` bind's dep names its subject and never its default, so
                 the dep list alone does not say what `v` holds), or the natural spelling
                 `mk(…).a`, whose call the parser lifts into a local — is answered as the local's own
                 store at the field's position, instead of a store minted for the return
                 and the field deep-copied into it.  The parser's copy stands where a view
                 of a frame local would dangle once the frame's free ran; here the local is
                 the frame's own store (a dep-empty record local, never a parameter or a
                 hidden buffer) and the exit is the last thing that names it, so the store
                 goes to the caller as it stands and the caller frees it whole as it frees
                 any adopted store — a store's release is keyed on the store and not on the
                 handle's type or position, and the wrapper's other fields go with it.  The
                 exit's other store frees are RE-WITNESSED against the root: a buffer that
                 aliases the handed store (a pooled `__ref_N` the root adopted, an alias
                 `q = p`) is skipped, one that does not is freed as before, and the root's
                 own free is dropped.  Admitted only where the returned record OWNS HEAP (a
                 scalar-only record is the native value form's to answer as a tuple, and its
                 copy is a few words), the exit block is the parser's materialised copy over
                 the function's own buffer, every statement between its mint and the copy
                 is a bind or the mint-or-release guard of a hidden buffer the lifted call is
                 handed (`@FR-O-LazyBuffer` — it names neither the function's buffer nor the
                 root), and every statement between the copy and the return is a store or
                 text free.  The copy reaches the rewrite bare, or under a PRESENCE TEST
                 of its source with the frees after it (`(N-Store)`: the field of a record
                 that is not there is not there); one admission reads both, and the
                 hand-over answers the test by itself — a field of a null root is null.
                 Declines keep the copy, and with it the test: a parameter's or a
                 view's field, an ELEMENT (`p.items[i]` — a slot inside a claimed block, not
                 a field of the root record), any other statement in the exit, a buffer that
                 is not the function's own.  A caller is not consulted: it binds what comes
                 back exactly as it binds any buffer-carrying return, adopting with the
                 witnessed free or copying with the source freed, so a callee whose other exit
                 writes the buffer is fine — the witness settles which store came back per
                 execution.
                 A hand-over of a NULL root is null: the copy a `return` makes of `o.inner`
                 tests its source, and the rewrite reads that test where it admits the exit, so
                 the field of a record that is not there is not there on either road (N-Road,
                 loft#2006).
  (R-InPlaceLiteral) an assignment of a record LITERAL to an existing place — an
                 element `v[i] = R { … }` or a field `o.f = R { … }` — writes the
                 literal's fields into that place instead of building the literal in
                 a temporary store and copying it: every field expression is
                 evaluated BEFORE the first write (a field may read the old value
                 through a view of the same place), the old value's owned heap is
                 released before its slot is reused (H-ClearRelease, per field), and
                 every field the literal omits is set to its declared default
                 (loft#914) — so the place holds exactly what the copy would have
                 left.  An absent element keeps the path the copy takes today; a
                 literal whose field reads the place through a call the walk cannot
                 see declines.  The place is written once per FIELD, so the ELEMENT
                 clause holds only where re-deriving the receiver for each write is
                 the same place with no effect the program can see — a repeatable base
                 and an index that is a literal or a bare variable (`v[bump()]` would
                 call `bump` per field; `v[len(v) - 2]` re-reads a length the writes
                 may move).  An element whose type owns a COLLECTION field declines:
                 staging a field read of the slot's own collection binds a VIEW
                 (B-View-Base), and the write releases what that view names before the
                 value is stored back.  A member of a linked collection group declines:
                 its unlink and relink bracket a whole-record write (Col-Group), and a
                 write straight into the slot leaves the keyed member holding the
                 record under its old key.  A NESTED literal that initialises an embedded record
                 field of a FRESH record — an appended element or a construction
                 temporary, `sc.ops += [Op { paint: Paint { … } }]` — is written into
                 that field the same way; nothing can read a fresh record while it
                 is built, so it needs no staging of its own.  A `reference<T>` field
                 is not such a place: its read is the record it points at, and an
                 assignment re-points it (H-RefSet), so a literal assigned to one is
                 built in a record of its own.  The VARIANT clause: a variant literal
                 rebinding a whole local of its struct-enum, or the function's return
                 buffer, is built there as a struct literal is (`OpDatabase` with the
                 variant's type re-inits the local's store), where it was built on a
                 work reference and copied over; a parameter the caller passed keeps
                 the copy (`LOFT_NO_VARIANT_INPLACE=1`).  The KEYED clause:
                 `h[k] = R { … }` with a FULL subscript of pure keys is written into
                 the record the collection claims for it — the literal's values and
                 the statements computing them run first, in program order (a value
                 may read the record under `k`), then that record is removed (Col-
                 Assign), a fresh one is claimed in the collection's store and
                 written, and the SUBSCRIPT's key is written and the record linked;
                 the plain form's order without its temporary store and its copy.
                 A text field declines (a staged text may borrow the store the claim
                 mutates), as does a partial subscript (its key is the literal's
                 own) and a literal whose buffer is named outside it.
  (R-Demote)     a struct LITERAL whose one out-of-line field (L-OutOfLine) is the
                 WHOLE old value of the literal's own destination — `h = T { …, f: h,
                 … }` for an owned local, `o.g = T { …, f: o.g, … }` for an out-of-line
                 field place — is written by MOVING that old record into `f`, never by
                 copying it: in the destination's own store a fresh child record takes
                 the old record's bytes (its heap handles keep their claims), the
                 destination's record — its number, so every link to it, kept — is
                 left with nothing it owns, and the literal's other fields are written
                 into it; where the destination is absent, the literal is built as
                 ever with `f` absent.  The program sees exactly the value the copy
                 would have built (B-OutOfLine, B-Copy: the old value is dead after the
                 assignment), at the cost of one record instead of the old value's
                 whole extent, so a list or a tree grown one node at a time costs
                 linear time.  Declines — the copy stands — where the literal reads the
                 destination anywhere but that one field (a view of the old record
                 would read the emptied one), names it twice, or writes a parameter
                 the caller passed.  VARIANT CLAUSE: `l = Cons { …, next: l }` for a
                 struct-enum whose variant holds the enum itself out of line moves the
                 same way — every record of the enum is the enum's size, so the old
                 record, whatever its variant, moves whole into a child typed as the
                 enum, and the variant's fields and tag are written into the zeroed
                 record.  21_tree `enum_list` (with (R-CopyView)'s walk over its
                 `match`): 5167× → 0.83× Rust; guard
                 `loft-suite/rules/rewrites/R-Demote/a-front-push-moves-the-old-node-whole-a-records-or-a-variants.loft`.  Decided in the parser (the
                 local form when the literal is parsed, the place form at the
                 out-of-line write); `LOFT_NO_DEMOTE=1` restores the copy.  The move is
                 one op, `OpDemoteRec`: one child record claimed in the destination's store,
                 the old record's bytes copied into it, the destination's record zeroed and
                 its field naming the child — no temporary record (measured on 21_tree
                 `list_ops`, C: 323 → 162 µs together with (R-NoThreads));
                 `LOFT_NO_DIRECT_DEMOTE=1` keeps the five-op form it replaces.
  (R-Prefill)    the default prefill of a minted record — the declared defaults, the
                 null sentinels and the variant tag a partial literal leaves to the
                 type — is ONE block write of a per-type IMAGE computed once from the
                 declaration, never a field-by-field walk; a field whose default is
                 not a fixed byte pattern keeps the walk for itself alone.  The image
                 is what the walk writes, so no value changes.
```
                 OUT-OF-LINE CLAUSE: a literal written whole into an out-of-line field
                 (`t.left = Tree { … }`, `cur = Tree { … }` through a field link) is built in
                 the field's child — `OpChildRecInPlace`: the present child's owned heap
                 released and its bytes reset to the type's defaults, its number kept (a view
                 of it reads the new value, (B-OutOfLine)), or a fresh child where the field is
                 absent — where it was built in a store of its own, copied in and the store
                 freed.  Only for a literal whose field values read no record or collection
                 and nest no literal: the child is reset before they run.  The disturbance
                 walk treats it as the overwrite it is.  `LOFT_NO_CHILD_LITERAL=1`.

**In words.** @PLN164's rewrite list (its README § *The rewrite list*), derived by
reading the drawing library's natural `parse_poly` beside the version a programmer
who knows the store model would write, and asking what the compiler must PROVE to
reach the second from the first without a line of the first changing.  (R-Place)
is C2 and the half of B2 that matters: `pp_paint = read_paint(s)` whose only owning
destination is `Op.paint` inside the scene gets a buffer claimed in the scene's
store, and `paint: pp_paint` at its last use is then (R-MoveLast)'s relocation
instead of a deep copy; `pts: smooth_pts(…)` with the op already appended is the
"buffer IS the place" clause.  In (R-Place)'s loop clause the turn's own release of
the local against the buffer (`OpFreeRefIfDistinct(local, buffer)`) stays where it stands:
once placed the local IS the buffer, so it releases nothing (`place_result`'s `LoopCx::stmt`).
(R-InPlaceLiteral) is C1 (`sc.elems[idx] = Elem {
… }` in `acc_pts`, whose `ename: ap_e.ename` reads the very slot it overwrites —
the staging clause) and C6 (the nested clause, `Parser::nested_literal_place`, switch
`LOFT_NO_NESTED_IN_PLACE`), (R-Prefill) is C4.  What each needs from the IR is in the plan's
table: the def-use classes of a value (its owning destinations against its read-only
uses), per-path liveness at a set (the `avoidable-copy` lint already computes it and
codegen does not yet read it), the disturbance walk `B-Ref-Reshape` runs for `&`,
and `R-Callee`'s writer summary.  (R-Place)'s callee clause — *a callee that on some
exit answers a store other than the buffer it was handed* declines — is what
`Parser::literal_exits_into_buffer` makes true for every callee whose exits are ALL
literals or CHAINS: once the tail's delivery is decided and the buffer is still the
unpromoted `__retbuf` — or a buffer only chains name (`return no_mk()`, a tail `no_mk()`,
which rename it after the chain's work ref; `Parser::chain_return_buffer_var`) — each
mid-body `return S { … }` builds into it as the tail literal does, and so does a literal
TAIL beside chain exits, and an exit whose value is a branch every arm of which ends in a
fresh literal (`if c { Add { … } } else { Mul { … } }`, each arm built into the buffer)
(switch `LOFT_NO_LITERAL_EXIT_BUFFER=1`), where before it minted a
store per exit and the caller adopted whichever came back.  A chain exit answers what its
callee wrote into the same buffer, and a chain always returns, so no literal exit meets a
value another statement put there.  A callee with a promoted named local beside a literal
exit keeps its per-exit stores.  (R-Prefill) is built (C4): its ONE site is
`Stores::prefill_from_image` in `src/database/structures.rs`, the image is READ BACK
from the walk's first run over a zeroed span rather than computed a second way, the
switch is `LOFT_NO_PREFILL_IMAGE=1` and the falsifier `LOFT_PREFILL_VERIFY=1` (the walk
re-run after every image write, a panic where they disagree).  (R-Place), (R-MoveLast) and (R-InPlaceLiteral) are built too, each
in the @PLN157 shape with its own switch and cells: the callee clause above
(`LOFT_NO_LITERAL_EXIT_BUFFER`), the relocation of a call's result into an appended element
(`LOFT_NO_PLACE_RESULT`, `OpPlaceRecord`/`OpMoveRecord`), the buffer that IS the place
(`LOFT_NO_BUFFER_IS_PLACE`), the element written in place (`LOFT_NO_ELEMENT_IN_PLACE`) and
the nested literal (`LOFT_NO_NESTED_IN_PLACE`), and the keyed literal (`LOFT_NO_KEYED_IN_PLACE`:
`lower::keyed_place::site` admits it for both compiled backends, written by
`Output::output_keyed_place` and `Stores::keyed_place_begin` / `_finish` on native and by
`FnWriter::keyed_in_place` and `loft_keyed_place_begin` / `_finish` in the C; cell
`loft-suite/rules/rewrites/R-InPlaceLiteral/a-keyed-literal-is-written-into-its-slot.loft`).  Each implementation admits less than its
rule — the B2 relocation only a destination in an element appended to a PARAMETER's
collection, outside a loop, with no second destination or host — and a narrower admission
costs the rewrite and never a value.  (R-MoveLast)'s host clause is built in `src/literal_host.rs`
(switch `LOFT_NO_LITERAL_HOST`, its admissions and declines under `LOFT_TRACE_PLACE=1`, guard
`tests/scripts/a-literal-takes-a-dead-vector-into-its-store.loft`): the cursor `cur = Cur {
src: toks, pos: 0 }` of `arguments/parse` measured 24.04 → 22.08 ms native (−8.2 %, about 90 %
of its −9.1 % hand price), interpreted −0.9 %, hash equal.  The declines written into the rules above are the
ones a MEASUREMENT bought (@PLN164's README § C1, § C2 *The restrictions, re-derived*).
*The chain form of the callee clause (`place_result::chain_writes_buffer`):*
`return mk(n)` hands the buffer through, and the exit test read it as an exit answering
another store, so every chain-built result cost a store of its own — the shape a decoder's
`decode` (`return d`) and every `return build(…)` wrapper has.  Guard
`tests/scripts/a-chain-exit-hands-the-placed-buffer-through.loft`, the placement MATRIX for a
decoder's shapes (the chains, the wrapper-field shapes the next clause must admit, the
placement sites and their three declines); pin `tests/place_result.rs`.  The matrix also
records what the decoder still needs and this rule does not yet admit: a bind INSIDE a loop
(the pass reads top-level binds only), a destination in a LOCAL's store, and the placed
thing being a heap-owning FIELD of a wrapper result whose scalars are read after the move.

The rules are written BEFORE the phases so that a question met while building one is
answered here rather than decided in the code.

### A value already home is not copied to a second one

```
  (R-Rebind)     `x = f(x, …)` — a whole-value bind to a plain OWNED local x (O-Owner:
                 never a parameter, a view, a `&` link or a witnessed local; a `τ?` only
                 where the parameter receiving it is a `τ?` too: on its null path the
                 callee is handed a null buffer, every literal exit mints, and x adopts
                 the minted store as it adopted the call's own) — or to the frame's OWN
                 return buffer promoted onto
                 a named local (`fn build() -> Doc { d = …; d = step(d, …); d }`), the
                 record the caller handed this frame to fill, which shares no store with
                 a sibling parameter because every road that hands a buffer in refuses
                 one that does — from a call that receives x BY VALUE as an
                 argument, where no OTHER argument reaches x's store (R-Place's alias
                 condition) and no view of x is live across the call (B-Disturb: the
                 CALL, not the bind, is now where x's store changes, so a view the
                 rebind would have materialised is materialised before the call) —
                 hands the callee x's OWN record as its return buffer.  The parameter
                 already IS that record (a by-value record parameter writes through,
                 B-Ref-Uniform), so the callee's reads and writes of it during the call
                 land where they always did; only its EXITS change.  An exit literal is
                 staged (R-InPlaceLiteral: every field expression evaluated before the
                 first write) and then written field by field into x's record: a field
                 whose staged value is a view of that same field (`Doc { buf: d.buf,
                 … }`) is H-CopySelf and costs nothing; a field whose value is an OWNED
                 DEAD local built in a store of its own (`pieces: np`) is delivered as
                 R-MoveLast delivers it — a relocation where the stores are one, the
                 deep copy where they are not — after the old field's owned heap is
                 released (H-ClearRelease); an exit `return d` answers the buffer
                 itself and moves nothing.  A local whose one bind, at the body's top
                 level, is the whole copy of d (`r = d; r.log += [e]; r`, B-Copy) and
                 that the body answers is built in the buffer at every call: the copy is
                 made once, and at a rebind it is the record copied onto itself
                 (H-CopySelf), so the writes to r are writes to x's record.  It is
                 admitted where nothing after that bind reads d or a view of d, which
                 would read those writes, and where d is the parameter that receives x.
                 A literal's vector field written as the same field of d extended,
                 `f: d.f + [e] + …`, is written as d.f copied into the field and each
                 part appended (a vector literal of plain values pushed): at a rebind the
                 copy is the field onto itself and the parts land in place.  A part that
                 reads d is a write that consults it, and declines.
                 A branch exit is judged arm by arm, each arm
                 one of these exits, however it is spelled: a tail `if c { d } else
                 { Doc { …, ..d } }`, `return if …`, a `return` in each arm, or `if c
                 { return d; }` before a tail literal (F-Ret: the literal arm builds
                 into the buffer as a lone literal exit does).  A CHAIN exit `g(…, a, …,
                 B)` answers what g writes into the buffer B: admitted where g is safe
                 with its parameter as its buffer and a is the parameter, or the result
                 of an inner call `f(…, d, …)` that is handed B too and is safe for d.
                 That inner hand-off — the COMPOSITION, `tick(score(d))` — holds at every
                 call, rebind or not: where f answers its buffer on every exit, g is safe
                 with its parameter as its buffer and its result is no view of a
                 parameter (a view the caller copies out leaves f's result, which is the
                 caller's store, to its own free — O-Buffer), nothing before f names B and no other
                 argument of f or g reads B or f's result, f fills B and g updates it in
                 place, one copy of the record where there were two.  The CHILD clause
                 holds at every call too: inside a literal built into B, a call whose
                 result the out-of-line child field `off` takes and gives up
                 (`Tree { left: ins(t.left, k), ..t }`) is handed B's child at `off` as
                 its buffer, where it answers its buffer on every exit and its result
                 is named nowhere else, no free included: the field write then finds
                 its own child and leaves it, and an absent child reads null, so the
                 call mints and the write takes that store.  At a rebind B's child is
                 the parameter's, so a literal holding such a call is admitted only
                 where the call comes before every write to B but the base copy, no
                 other argument reads
                 d, and the argument at the same field, `d.off`, is received by a
                 parameter the callee is safe for — the child's own rebind, judged by
                 this rule; the frame's own recursion on the same parameter is the
                 question being answered and is assumed, since every call that runs
                 ends.  So a persistent insert writes its path in place.  The call site binds nothing and frees
                 nothing: x's store stays x's, freed at x's scope exit as before, and
                 the call's own hidden buffer is never minted (O-LazyBuffer);
                 O-Buffer's destination clause is what makes this buffer no store of
                 the callee's to release.  Every write to the buffer must FOLLOW the
                 callee's last read of the parameter on that path — an exit literal
                 does; a local promoted onto the buffer and filled BEFORE the parameter
                 is read (`mat4_mul` builds its result at entry and reads `mb` after)
                 declines, because the fill would overwrite the argument it is about
                 to read; so does a view exit materialised into the buffer behind a bare
                 mint (`match t { …, _ => t }` over a struct enum), whose mint empties
                 the record the copied value then reads — only the guarded mint, which
                 does nothing where a record was handed in, and a copy of the parameter
                 onto itself (H-CopySelf) write the buffer whole outside a literal.
                 Declines also, keeping the call's own buffer and the copy: a
                 callee that on some exit answers a store other than the buffer
                 (R-Place); a callee that MINTS into its buffer (a returned vector
                 literal); a callee that stores or returns a view of a field of d into
                 a place that outlives the call while an exit overwrites that field; a
                 rebind of x inside f itself (the callee is the caller); a `?`/`??`
                 discharge on the result; and the field form
                 `o.f = f(o.f, …)` exactly as R-Place admits or declines the place.
  (R-Compact)    `V = t` — a whole-value bind of a plain vector place V (a local, a
                 field, an element) from a local t that was declared `[]`, filled ONLY
                 by appends of V's OWN elements taken in NON-DECREASING index order
                 (`for i in a..b { t += [V[i]] }`, `for e in V { if p { t += [e] } }`,
                 `t += V[a..b]`), interleaved with at most values that do not reach V,
                 such that at every append the count of elements already in t is at
                 most the index being read (no slot is written before its old value is
                 read), V neither written nor viewed between t's declaration and the
                 bind, and t dead after it — is performed IN V's OWN record: each kept
                 element is relocated to its new slot (H-CopySelf where the slot is its
                 own, a block move where it is lower), the length is set, and every
                 element not kept is released where it stands (H-ClearRelease, per
                 element, its owned heap included).  t is never allocated.  The IDENTITY
                 form — every element kept on its own slot, then more appended — is
                 `V += more`.  The PREPEND form `t += g; t += V; V = t` (g not reaching
                 V) is the same rule read backwards: V's elements move UP by len(g) as
                 one block, back to front, and g's are written in front.  Declines: an
                 append order the walk cannot prove monotone; an element of V appended
                 twice; V read after the bind through a view taken before it; an
                 element type that owns a droppable (H-Drop: a release here is a
                 resource release, which keeps the written order of frees).
  (R-Const)      a function whose body is ONE literal over literals — `fn codes() ->
                 vector<integer> { [ … ] }`, or a record literal of such — reading no
                 parameter, is a CONSTANT: its value is built ONCE, in the const store
                 (read-only, H-WriteLocked), and every call answers a VIEW of it
                 (O-Borrow: deps → the constant), never a fresh store.  A plain bind of
                 that view (`c = codes()`) is a view too (skip-free) where c is only
                 READ in its frame — indexed, iterated, handed to a `const` parameter or
                 to a callee that does not write its parameter (the callee's own fact,
                 one call deep, as R-Callee reads it) — and is B-Copy's copy the moment
                 c is written, rebound to a non-constant, returned, stored into a field
                 or element, captured, or handed to a parameter the callee writes: the
                 copy is placed at the bind, and the program cannot tell the two forms
                 apart (R-Escape).  A top-level `const` vector already lives in that
                 store; this rule gives a literal-bodied function the same home.
  (R-CopyView)   a record local t bound ONCE by B-Copy's copy of a record VIEW — `t = a`,
                 or a join `t = if c { a } else { b }` whose every arm is such a view — is
                 a VIEW of the chosen record (O-Borrow: t's deps name its sources; no
                 store minted, none freed) where no program can tell the two apart:
                 (1) t is only READ in its frame, in R-Const's sense (a field read, a
                 `const` argument, a copy into another such local) — never written,
                 rebound, returned, stored, captured or handed to a writing parameter;
                 (2) every source's view closes over PARAMETERS only, so the record
                 outlives the frame; and (3) nothing in t's live range — the statements
                 from the bind to t's last mention — can change the record's bytes, move
                 it or free it: every operation there whose heap operand's TYPE can
                 reach the source's record type (through fields, elements and an enum's
                 variants; a function names none of what it captured, so a type that can
                 carry one reaches every record) only reads, and every call to a
                 loft-bodied function handed such an operand hands it to a `const`
                 parameter whose type carries no function.  Reaching runs both ways: a
                 type that names a PART of the source's record (a record or a list in it,
                 at any depth, a `&` link of the kind of one of its fields) reaches it too,
                 since a write there changes the record.  An operand is a choice, a
                 block or a tuple as often as a name, and reaches what any part of it
                 does.  An operation reaches only the records its operands' types can
                 hold or be a part of, so a push into a `vector<integer>` in
                 range cannot disturb a `Coord`, whatever store it lives in — which is
                 why (3) is asked of types and not of stores (`store_viewers` is an upper
                 bound on stores, and a parameter may share the caller's return buffer's
                 store).  Declines, keeping the copy: a nullable t or source; a `&`
                 source (C-Ref's copy is its own question); a source that is an owned
                 local (its free is scoped, the frame's is not); a source that IS a
                 parameter — R-ValueRecord may carry a small record parameter as a
                 tuple, where its copy already costs nothing and a view would need the
                 store the tuple removed; a struct-enum.
                 WALK CLAUSE: a record local, nullable or not, a struct-enum too, whose every
                 set is either such a bind from a variable or a STEP to a child of itself
                 (`t = t.left`, `OpRefFromChildRec(OpGetField(t, …))`) is a view of what it
                 walks, its owner witness and frees gone, where it is only read (a getter, a
                 projection, a null test, its own step) or answered at an exit that (O-Move)
                 makes the borrow of a parameter it walks — and so is a STEP LOCAL, a local
                 whose every set is a step of the cursor and which is only read or handed
                 back to it (`match cur { Cons { v, next } => cur = next }`: `next` is the
                 step), its mentions all inside the cursor's live range — and, for each bind, the statements up to the next bind
                 neither rebind nor free that bind's source nor run an operation that can write
                 a record of its type — except one whose record operands are all OTHER owner
                 locals of the frame, which hold stores the source cannot live in.  A source
                 may be a parameter whose record holds out-of-line children (no value tuple
                 carries those).  Measured: 21_tree `lookup_copy` 1405× → 1.17× Rust and
                 `list_ops` 4.1× → 0.61× (with (R-NoThreads) and the one-op (R-Demote)).
                 `LOFT_NO_COPY_VIEW_WALK=1`; guards
                 `loft-suite/rules/rewrites/R-CopyView/a-cursor-that-only-walks-is-a-view.loft`,
                 `…/a-walk-over-a-list-is-a-view-of-the-list-it-was-bound-to.loft`.
                 HELD VALUE CLAUSE: a local that owns a record or a struct-enum, nullable or not (an
                 absent value is absent where it lies too), bound once,
                 by `t = a` of a whole value (a parameter and an owned local too) or by
                 `t = f(a)` where what `f` answers is on every path a place in an argument,
                 is a view of that place where (R-LentAnswer)'s
                 THE CALLER admits it: `t` and what borrows it are only read, and nothing up
                 to the last of those reads writes, moves or frees a record it may lie in or
                 gives such a place's holder a new value.  That a function makes no
                 store it answers is a fact of its own, which its header holds, so no body is
                 opened from the caller's side; one that answers a store it made, on every
                 path or on some, keeps the copy (`f(h) = same(part(h))`), and so does an argument that is a
                 value made for the call, a `&` parameter, a stored reference, a type with a
                 drop hook in reach, and a small record parameter that crosses as a tuple
                 ((R-ValueRecord)).  A copy that can be told from its place without a write, by
                 a hook, a file or an identity test, stays too, as (R-LentAnswer) asks it.
                 The releases of `t` go with the copy.
                 `LOFT_NO_COPY_VIEW=1`; guard
                 `…/3683-a-value-another-name-holds-is-a-copy-wherever-it-can-be-told.loft`.
  (R-LentAnswer) a call `f(…, buffer)` whose answer is a list of records names another body
                 of `f`, `f@ln<mask>`, in which an exit that copied a PLACE inside a parameter
                 of the mask into the return buffer answers that place, and every other exit
                 builds its answer in the buffer as before.  Only an exit whose VALUE is the
                 function's answer may do so: an arm that runs as a statement, with the
                 buffer answered after it, keeps its copy.  The caller frees its buffer and
                 never the answer, so nothing at run time asks which exit was taken; the
                 answer's deps name the locals its arguments are places in (O-Borrow).
                 `for c in children(n) { count(c) }` with `match n { Node { kids } => kids,
                 _ => [] }` then copies no tree below the nodes it visits.
                 THE CALLEE: some exit empties the buffer, copies a place rooted in a
                 parameter into it, releases locals and answers it; no parameter that can
                 hold a record of the answer's is written, by the body or by what it calls;
                 it neither suspends, forks nor calls a function value; and no type of the
                 program with a drop hook can hold such a record, since a hook runs where no
                 statement shows it.
                 THE CALLER: the buffer is its own and handed to this call alone; each lent
                 argument is a place in a local, not a value made for the call or a `&`
                 parameter's; the answer is bound to a local, or its length read in place;
                 that local and every local that borrows it are only READ (a getter, a
                 projection, `len`, a parameter the called function neither writes nor
                 answers), none of them captured or answered; and from the call to the last
                 of those reads nothing can write, move or free a record of the answer's
                 type, asked as (R-CopyView)'s clause (3) asks it, with a loft function's
                 parameter judged by what it writes rather than by `const`, and no local the
                 lent places lie in gets a new value.  A local that holds nothing those
                 borrow is apart: a call may fill it as its buffer, and it may be released.
                 Bound at one place only it may also be given its value there.
                 A part of such a record written under a name of its own (`x = &h.one.k;
                 x = 9`, `setn(h.one.k)`) writes the record, and a `&` parameter is taken to
                 be written.  A local of a part's type that is no link and borrows from no
                 other name is no part: the caller may write its own number, list or record.
                 In a per-file build a body is asked for only of the caller's own file or of
                 the standard library, and a function of another file reads none of its
                 parameters.  A place whose holder is absent reads as the empty list its copy
                 was.  Decided after every body is settled, on the final IR
                 (`lent_answer::rewrite_program`).
                 THE COPY THAT CAN BE TOLD: the answer stays a copy where a program can tell it
                 from its place without a write.  Its records have a copy or a drop hook, or
                 hold one that has (H-Copy-Lease); they hold a file, which is read from the
                 position its record keeps (H-Handle); or an identity test (`&a == &b`, not
                 against null) may compare such a record: one in the caller itself, and, where
                 the answer or a part of it is handed to a function, one anywhere in the program.
                 In a per-file build the last is read off the caller's file: its tests, and each
                 record it hands to a function of another file or to a function value, since the
                 test may come into that file later.
                 THE LIST OF PARTS: an exit that builds its answer out of PLACES inside its
                 parameters (`Bin { l, r } => [l, r]`, `[for k in kids if … { k }]`, `a + b`)
                 has no place to answer.  A body every exit of which builds such a list, or
                 answers one that lies in a parameter, gets the other body `f@lp<mask>`: its
                 buffer holds one LINK to each part, and the caller's loop or index follows
                 the link where it read the element.  The parameters, the writes and the reads
                 are asked as above, so no part moves or ends while a link to it is read.  An
                 element links only where it is a place that is there: a made value
                 (`[l, Leaf { v: 7 }]`), an element read by an index that no walk gave, and a
                 nullable member keep the copy of the whole answer, since one list holds
                 either links or records.  A LIST handed up beside them may have an absent
                 holder (`b[0].ops`): it gives no links, as its copy gave no elements.
                 `LOFT_NO_LENT_PARTS=1`.
                 Switches `LOFT_NO_LENT_ANSWER=1` (both parts),
                 `LOFT_TRACE_LENT_ANSWER=1`; guards
                 `loft-suite/rules/rewrites/R-LentAnswer/3171-an-answer-inside-an-argument-is-read-where-it-lies.loft`,
                 `…/3171-an-answer-the-caller-could-see-change-stays-a-copy.loft`,
                 `…/3171-a-list-of-parts-is-read-where-the-parts-lie.loft`,
                 `…/3171-a-list-of-parts-the-caller-could-see-change-stays-a-copy.loft`,
                 `…/3171-a-body-that-releases-something-of-its-own-answers-its-items.loft`,
                 `…/3171-a-part-written-under-another-name-while-the-list-lives.loft`,
                 `…/3171-a-value-of-the-reader-is-no-part-of-the-answer.loft`,
                 `…/3171-an-answer-whose-copy-can-be-told-is-copied.loft`.
  (R-ValueLocal) a plain local bound from a call R-ValueRecord admits — the result a
                 no-heap record of at most eight scalars, nested or flat — carries the
                 record's fields as its TUPLE in the binding frame too, where every use
                 of the local is a field read (`v.f`, or `v.pos.x` through inline
                 sub-records at the summed offset), a scalar field WRITE at a constant
                 offset (the tuple element's assignment), a hand-off of the local or of a
                 SUB-RECORD of it as a by-value or `const` argument to another admitted
                 function (the fields cross the call as scalars), a copy FROM such a
                 sub-record, or a
                 rebind from such a call (`p = mat4_transform(m, p)`); and an exit that
                 answers a VIEW of such a record (`for c in self.cells { if … { return
                 c } }`, `return self.inner`) answers the tuple by one load per field —
                 no store minted, no copy at the caller.  The record is materialised at
                 the one place a representation is owed — a store into a field or an
                 element, a return from a function R-ValueRecord declines, a library's
                 exported API (R-Escape) — and nowhere else.  A `p: S?` PARAMETER
                 (`(N-Road)`) is received as the fields followed by the PRESENCE word
                 of `(R-ValueRecord)`'s nullable clause: the call site reads the
                 fields and whether the argument names a record, a `null` argument is
                 the absent tuple, a tuple that already carries the layout crosses as
                 it is, and a surely present dense tuple is widened; the callee reads
                 it as a `τ?` value local.  Declines: a `&` link to the local; the
                 local handed to a fn-ref; a nullable parameter of a function a fn-ref
                 dispatch reaches.
```

**The nested clause** (cells `loft-suite/attic/scripts/158-nested-value-record.loft` n1–n14,
the moved pin `tests/nested_field.rs` n12).  A record whose fields are scalars and inline
sub-records of scalars — `Vertex { pos: Vec3, normal: Vec3, uv: Vec2 }`, eight floats two
structs deep — rides the tuple like a flat one: `hoist::type_layout` recurses into an inline
sub-record and keys its scalars by the PARENT type at the summed offset, the ONE home a
result, a local and a parameter read.  A site's nested read folds its `OpGetField` chain to
that key (`hoist::view_field`, the same fold `(R-RecPtr)`'s path clause uses); a builder's
literal takes a sub-record COPY from a tuple source as that source's elements and a nested
in-place write at its summed offset (`Output::value_record_parts`); a sub-record of a value
local handed to a tuple parameter, or copied into a literal, is a RANGE of the tuple
(`hoist::sub_record`).  A view leaf stays a top-level field: a sub-record's heap field would
be a place two records deep no site gate proves.  What the nesting changed in the SOUNDNESS
half: a write through a sub-record is a write into every enclosing record, so
`hoist::setter_target` answers the chain — `s.a.pos.x = …` is `(Vec3, 0)`, `(Vertex, 0)` and
`(Seg, 0)` — and a target whose parent is out of sight (a `&` link, a parameter's view)
reaches every type that holds its record inline (`inline_parents`), which only ever declines
more.  Sabotaged (the chain struck), cell n12 reads 1 where the write through the parent
made it 7.  A bind FROM a sub-record (`q = w.pos`) is a VIEW by the oracle and keeps the
local a record (n10).  Trade to know: a callee's nested tuple parameter is filled at the site by one read
per scalar, so a store record handed to one costs eight loads where the callee may read two
(`nested_field` n12's row moved 2 → 9 reads through the address) — the flat rule's trade at
the new width.

**The body clause** (loft#1697; cells
`loft-suite/rules/rewrites/R-Const/a-literal-table-is-built-from-its-constant.loft`, switch `LOFT_NO_CONST_VIEW`).
A call `(R-Const)` must decline — the result stored into a field, returned, written — still
ran the function, and the function built its vector one push per literal: a 115 000-element
terrain table was a 115 000-line function.  The function's own body now builds its fresh
vector as ONE copy of its constant twin (`OpAppendVector(v, OpConstRef(k), elem)`, what
`v += K` lowers to, deep-copying a text element), because the twin is built from that very
literal.  Admitted where the body's vector block is exactly the parser's literal — its
declaration, an optional reservation, and statements that build its elements from constant
arguments (no variable, no call but a built-in operator: what the twin's extractor folds);
an element kind the constant store does not pre-build (an enum, a narrow integer) has no twin
and keeps its pushes.  Beside it, native emits every constant table whose elements share one
field layout as one static array per field and one loop (`write_const_columns`), the
per-element form kept for a table of mixed shapes.

**The own-buffer clause** (`LOFT_NO_REBIND_OWN_BUFFER`; cells
`tests/scripts/a-builder-rebinds-into-its-own-return-buffer.loft`, pin
`tests/rebind_own_buffer.rs`).  A builder promotes the local it returns onto its hidden
buffer, which made it an argument, and every argument was refused — so each `d = step(d, …)`
filled a pooled buffer and the bind copied it whole into `d`.  Built beside it, the live-view
half of this rule as the code had not enforced it: a view of x read after the call — a loop
variable over one of x's fields, read after the body rebinds x — now declines (it had
answered 3004 where the rule says 4; `tests/fixtures/rebind-view-across-call.loft`), which
cost no library admission.

**In words.**  The rules above this section build NEW bytes where they will live:
`(R-Place)` hands a call the place its result is going, `(R-ElemFirst)` builds a vector
inside the element that consumes it, `(R-InPlaceLiteral)` writes a literal into its slot,
and `(R-RetAdopt)` builds a result in the buffer it is returned through.  The wide pass (`bench/portal/analysis/
libraries-wide.md`) measured a second class those cannot reach, and it holds the rows
furthest from Rust: bytes that ALREADY EXIST in a store the program still owns, copied
whole into a second store because the language's plain bind copies (`(B-Copy)`).  The
four rules here each name one shape in which the value's home is already there, so the
copy has no work to do — @C125's direction, *remove the temporary*, applied to a temporary
that is a copy rather than a mint.  Their common floor is `(H-CopySelf)`: a whole value
delivered onto the place that holds it is a no-op the runtime decides by identity, which
is what lets a rule hand a value's own home as its destination without a second answer
to bisect to.

- **`(R-Rebind)`** — the immutable-update idiom, `doc = delete_range(doc, a, b)` with the
  callee ending in `Doc { buf: d.buf, pieces: np }`: zttext `delete_range` **138×**,
  `set_style`, and `invert`'s `cur = apply_op(cur, op)` (118× with `(R-Compact)`); the
  `buf` field (100 000 characters) is copied per edit today — TWICE: the exit mints a fresh
  `Doc` and `vector_add`s `buf` into it, and the call site deep-copies that result into `doc`
  again — and is H-CopySelf under the rule, so an edit costs O(pieces) as the Rust twin's
  does.  `mat4_mul` (37×) DECLINES —
  it fills its result before reading `mb` — and stays where it is: its cost is the mint
  of a 16-float vector per call, which no copy rule removes.
  **BUILT** (`LOFT_NO_REBIND_PLACE`, `LOFT_TRACE_REBIND`), in three pieces.
  The parser (`Parser::rebind_safe_literal`, on every exit literal built into an offered
  buffer): a vector field's `OpAppendVector` into the buffer becomes `OpReplaceVector`,
  whose runtime self-test is `(H-CopySelf)` and whose clear releases (`(H-ClearRelease)`,
  `Stores::vector_replace`), and its zeroing default is dropped; a SCALAR field expression
  that reads a by-value parameter of the buffer's type is staged into a temp ahead of the
  first write, when every value the literal writes is a plain computation (`(E-Record)`:
  a value with an effect keeps its place after the base, and the site declines) (native's value-record tuple emits those temps ahead of the tuple); and a body whose LAST statement is an explicit `return` takes the buffer road as well as a bare tail.  `return <by-value
  parameter>` is admitted as an exit beside the literals.  The scope pass
  (`src/rebind_place.rs`, after `place_result`): at `x = f(x, …)` the hidden buffer
  argument becomes `x` — the one IR change; the `Set` stays, since the bind's identity
  test already frees nothing when the result is its argument.  Admission reads the
  callee's IR (the parser lowered it first): every exit answers the parameter or a literal
  into `__retbuf` whose writes consult the parameter only through the staged temps or the
  same-field self-view replace, and no vector field keeps a zeroing default; an update of
  that parameter, `S { f: e, ..p }`, is such a literal, its base copy ahead of every write a
  record copied onto itself at the site (left as it is on both backends), so a reducer
  `s = step(s)` writes its fields into `s` (@PLN236 C17 U4, guard
  `a-rebind-whose-callee-updates-its-parameter-writes-the-fields-in-place`).  DECLINES,
  measured on the cells: a text or reference field read off the parameter (not staged),
  a vector read at another of the parameter's fields (the two-vector swap), a vector
  field of texts built from a literal list (an empty, omitted or scalar-list vector field
  is cleared with `OpClearVector`, which releases the old vector at the site — guard
  `a-rebind-whose-callee-resets-a-vector-field-empties-it`), a chain exit, a promoted buffer, the local
  handed in twice, a view local, a witnessed local, recursion.  21 sites admitted across 6 corpus files; the cells
  `a-rebind-from-a-call-taking-the-same-local-keeps-its-values` c1–c20 pass on both
  backends under the falsifiers, and a build with the staging and the consults-the-
  parameter decline struck fails them.  **Found on the way, and fixed:** the interpreter's
  pre-Set free of a local rebound from a CALL released the store the local was displacing
  before the call ran — and once a callee builds into a pooled buffer (`OpClear` on
  re-entry), that store IS the buffer, so the second pass of `x = a ?? mk(i)` wrote its
  record into a freed store (`a-join-bound-local-owns-what-it-was-handed` jo2 read a stale
  id; garbage under `LOFT_POISON`).  Native had always freed by identity after the call.
  The Set now takes the guarded post-free (`state/codegen.rs`, `@FR-O-Buffer`); the
  bare-tail road had carried the defect since @PLN157 § V, pinned by
  `a-pooled-buffer-outlives-the-reassign-of-the-local-it-fills`.
- **`(R-Compact)`** — a vector rebuilt from its own elements, `te_new += [h.entries[i]]
  … h.entries = te_new`: dryopea `truncate_to` / `drop_oldest` **178×** (a prefix, a
  suffix; every entry owns two vectors, copied per push today, untouched in place),
  zttext `invert`'s prepend (118×) and `insert_text`'s identity copy (95×; its other
  half, a `character` push holding no push header on native, is closed — `OpPushCharacter`
  and `OpPushInt4` joined `hoist::FUSABLE_PUSHES` ).  The runtime lacks the primitive
  (a range compaction: `remove_vector` shifts one element and releases nothing,
  `clear_vector_release` releases all) and its parts all exist; the 22-line composition is
  what the build adds.  Found on the way: `clear_vector_release` derives the element type
  only under a one-field `main_vector<T>` root, so a rebind of a vector FIELD of a
  multi-field record released nothing and stranded every old element's owned heap in the
  store — fixed beside this price (see heap.md's register).
  **BUILT, the CONTIGUOUS-RANGE form** (`LOFT_NO_COMPACT`, `LOFT_TRACE_COMPACT`;
  scope pass, BOTH backends): `t: vector<S> = []; for i in a..b { t += [V[i]?]; } V = t;`
  becomes ONE guarded op — `if 0 <= lo && lo <= hi && hi <= len(V) { OpKeepVectorRange(V,
  tp, lo, hi) } else { the statements as written }` — where the op (`Stores::keep_vector_range`,
  one home for both backends through its `#rust` template, beside `remove_vector_at`)
  releases every element outside `[lo, hi)` where it stands, moves the run to the front as one
  block and sets the length.  The fallback arm is the program as the parser lowered it, so a
  range the guard refuses — a negative start, an end past the length (whose `?`-discharged
  reads pad with default records), an end below the start, a null bound — answers exactly
  what it always answered; the guard reads the range, not the walk, so the rule's "at every
  append the count already in t is at most the index being read" is a fact of the range
  itself here.  `src/compact.rs` matches, on the settled IR, the declaration `t = []` (a
  mint, the field read, the length word), a counted `for` over `a..b` in either range
  prelude (a literal or a variable end), a body appending exactly the `?`-discharged RECORD
  element `V[i]` of the loop variable, and the rebind `V = t` in its field form (snapshot,
  clear, copy back; the snapshot's free beside it or deferred to the block's end, in which
  case it joins the fallback arm) or its local form — with `t` named nowhere else in the
  function and the bounds a literal, a variable the loop does not write, or `len(V)`.
  A SCALAR element keeps the rebuild: an in-range scalar can hold the null its `??`
  replaces, where an in-range record element is never absent — the one difference between
  the two forms the guard cannot see.  Not yet built: the FILTER form (`for e in V { if p {
  t += [e] } }`, a loop rewrite with a write index) and the IDENTITY form (`insert_text`),
  which the rule states and this unit's recogniser does not reach.
  Cells: `tests/scripts/a-vector-rebuilt-from-a-run-of-its-own-elements-is-compacted-in-place.loft`
  (c1–c18, hand-computed, both backends under `LOFT_STRICT_STORES` / `LOFT_POISON` /
  `LOFT_POISON_CLAIM` / the native leak check, the switch A/B answering the same); the
  admission is pinned on the emitted Rust in `tests/compact.rs`.
  **The PREPEND form is BUILT** in the same unit: `t = []; t += g; t += V; V = t`, with `g`
  a LOCAL (the fallback arm evaluates it again, so it must be pure) that is not `t` and is
  `V` itself or no root of it, becomes `if !OpPrependVector(V, g, tp) { the statements as
  written }`.  `Stores::prepend_vector` appends `g` as `OpAppendVector` does (its elements
  copied with what they own, whichever store `g` is in, `g` being `V` included) and rotates
  the record's element bytes so they stand first: a rotation moves each element whole, the
  numbers of the records it owns among its bytes, so nothing is claimed or released.  It
  answers false, having done nothing, for a null or absent `V` and a linked element type,
  which keep the written-out statements.  The op moves every element of `V` to another
  index, so it is a RESHAPE of `V` (`scopes::disturbance`, beside `OpRemoveVector`): a view
  of `V` live across it is materialised first.  The rebind's local form now also accepts
  its `vdb = null` where the scan left it in the list (straight-line code); that init stays
  AHEAD of the guard, so the slot its later free names is set on the fast arm too.
  zttext `invert` 6.48 → 4.48 ms (−31 %; the hand price was −24 %).  Cells
  `tests/scripts/a-vector-prepended-to-is-rebuilt-in-place.loft` (p1–p7, both backends,
  the switch A/B, `LOFT_STORES` / `LOFT_POISON` / `LOFT_STRICT_STORES` /
  `LOFT_HOIST_VERIFY`).
- **`(R-Const)`** — text2d `write_text` **86×**: `face_codes()` / `face_rows()` return
  vector literals of 56 and 392 elements, rebuilt for every glyph drawn and read only;
  moros `panel_build` (19×) copies a constant `vector<text>` into a list box per frame,
  which is a STORE into a field and keeps its copy under the rule — the rule removes the
  rebuild, not the author's choice to store it.  The caller's bind had NOT
  copied — the emission binds the callee's buffer directly — so the second half of this
  rule strikes a BUFFER, never a copy, and its landing note must say so.  What remains is
  the per-pixel `set_pixel` (the call class) and one emitter waste found on the way: the
  fused element write derives `text_span_of` on every call for an INTEGER element and
  never uses it (9–13 % of the row).
  **BUILT** (`LOFT_NO_CONST_VIEW`, `LOFT_TRACE_CONST`; parse time + scope pass,
  BOTH backends), on the machinery a top-level constant already has rather than on a
  `OnceLock`: the parser gives a zero-parameter function whose whole body is ONE vector
  literal over literals a synthetic `DefType::Constant` twin holding that literal
  (`Parser::literal_body_constant`, linked through `Definition::literal_const`; the twin is
  added on pass 1 and its literal re-stored on pass 2 like `parse_constant`'s), which
  `compile::build_const_vectors` and the native `emit_const_vectors` pre-build ONCE in
  `CONST_STORE` from the same extractor — so an element the constant store cannot hold
  (`const_elem_unsupported`, `const_vector_blocker`) simply leaves the function a function.
  The scope pass (`const_fn::rewrite`, beside `(R-Place)` and `(R-Rebind)` on the settled
  IR) then answers each call whose result lands only in READ positions with `OpConstRef`,
  the node a top-level constant's use site emits, and removes the call's lazy mint guard
  where the buffer has no other user; the bind, the index, the `len` and the iteration that
  follow are the forms both backends already emit for `NAMES[i]`.  The admission is
  `use_analysis::read_only_uses`, the walk behind `(R-ValueRecord)`'s read-only record
  locals (`read_only_record_locals`, its plain form: no call marked, neither extension on) —
  an allow-list whose fallback is the point: an occurrence in ANY position it does not name
  removes the variable, so the set only SHRINKS on a shape the walk does not understand, and
  a variable that never occurs is read-only vacuously — generalised to classify a marked CALL node by the same positions — arg 0 of a
  scalar getter or of a projection chain ending in one, or the value of the single bind of
  a local that is read-only — with two extensions the plain form keeps off so its own
  answers never move: a block in argument position hands its tail on (the `__ref_p2_N`
  inline container of `codes()[i]`), and a bare copy `w = v` is an ALIAS of `v` rather than
  a reach, which is how `for x in c` (lowered to `_vector_N = c`) reads `c`.  Every other
  position keeps the call — a write or append through the local, a hand-off to ANY user
  call (a by-value vector parameter is written through), a store into a field or element, a
  return, a `?`-discharged record element (its absent arm mints), a `&` link — because the
  constant store is write-locked and a program's copy must be its own; a wrong decline is
  the build the program already paid.  The second half of the rule as written — the bind
  of the view is B-Copy's copy the moment the local is written — lands as that decline:
  the copy is the call's own store, so no copy road was added.  Cells: `tests/scripts/a-literal-bodied-function-is-a-constant.loft`
  (c1–c24, hand-computed, both backends under `LOFT_STRICT_STORES` / `LOFT_POISON` /
  `LOFT_POISON_CLAIM` / the native leak check, the switch A/B answering the same); the
  admission is pinned on the emitted Rust in `tests/const_fn.rs` (which calls read the
  constant store, which keep their call), since the values pass on either form.
- **`(R-CopyView)`** — graphics `fill_polygon` **22.6×**: `polygon_crossings` picks each
  crossing edge's top and bottom vertex with `pc_ty = if pc_a.py < pc_b.py { pc_a } else
  { pc_b }`, and each of the two binds minted a store, copied a `Coord` into it and freed it,
  per crossing per scanline — not the crossings vector the overview first blamed, which the
  return buffer already reuses.  **BUILT** (`src/copy_view.rs`, after `(R-Const)` on the settled IR; `LOFT_NO_COPY_VIEW`, `LOFT_TRACE_COPY_VIEW`).  Over the benches it admits exactly
  those two locals: the 303 record copies there are mostly a PARAMETER copied (declined —
  `(R-ValueRecord)`'s tuple already makes that copy free, and the rewrite census caught the
  first cut taking eight of `server`'s tuple parameters away, R-ValueLocal 15 → 7) or a
  source the frame owns.  Cells: `tests/scripts/a-read-only-record-copy-is-a-view.loft`
  (k1–k11, hand-computed, both backends, switch A/B, `LOFT_POISON` + `LOFT_STRICT_STORES`),
  the admission pinned by `tests/copy_view.rs`.
- **`(R-ValueLocal)`** — `(R-ValueRecord)` returns a small record in registers only where
  EVERY call site reads fields off it; a site that binds the whole record to a local, or
  rebinds its own argument, declined it and paid a store per call: mesh3d
  `mat4_transform` **22×** (`p = mat4_transform(m, p)`) and `sphere` (23×: `vec3`,
  `normalize3`, `vec2`, `vertex` per vertex), moros `resolve_move` (7.5×: `vec3`, a `Hex`
  answered as a VIEW of an element, a `HexAddress` from `world_to_hex`) and
  `emit_to_material` (14×), hex_body `bone_shape_has` (69×, three records per query).  The decline
  `(R-ValueRecord)` makes today is its SITE gate — *a site consumes its record*: the local is
  handed on as an argument — and what the site pays is not a deep copy but a store MINTED
  and the previous one FREED per call (the buffer handed in is the null sentinel every
  iteration), the same class.  What remains is twelve loop-invariant element reads of the
  unwritten matrix per call: an instrument that hoists them reads ~1.2–1.5×, so the rule
  that would own it — a loop-invariant ELEMENT read of a held, unwritten vector, where
  `(R-Invariant)` covers integer chains only — is the next one to write for this class.
  **BUILT** (`LOFT_NO_VALUE_LOCAL`, `LOFT_TRACE_VALUEREC`; generation time,
  `--native` only, the interpreter the values oracle), as the TUPLE PARAMETER: a by-value
  parameter of a plain no-heap record of at most eight scalars is received as the tuple of
  its fields (`hoist::tuple_param_candidates`, decided in `value_records`' fixpoint beside
  the value locals, the layout per TYPE in `ValueRecords::types` — one home for a result,
  a local and a parameter of the same record).  The callee reads it as a value local (a
  field read is a tuple index, a copy FROM it materialises, `return p` is the tuple), a
  call site hands a value local or an admitted call as it is and reads the fields off any
  other record expression at the site (`Output::emit_call_arg`, the same question the site
  gate asked through `hoist::tuple_arg_ready`), the `__inv` twin takes no input for it,
  the live-reload arm materialises it into a record for the parked call, and the cdylib
  bridge reads the tuple off the record the C boundary hands (`hoist::tuple_reads`, one
  spelling).  Its soundness is the parameter's ALIASING: a by-value record parameter is a
  VIEW of the argument's place — `fn bump(p: V3, w: V3) { w.x = 5.0; p.x }` called
  `bump(a, a)` answers 5, the `slow-reference-parameter` advice says as much — so the
  callee's body, with every function it calls, must write no record of that type through
  any route a caller could hold a view of: the write set keyed by record type
  (`hoist::body_writes`), with a callee's return buffer and this frame's own records
  (`WriteSet::retbufs`, `WriteSet::own`: a buffer minted from its sentinel, a discharge
  buffer, a loop record, a released record) set apart from the `whole` writes that reach
  an existing place — the parameter gate asks `reaches_record`, the loop hoist's `evicts`
  still counts all of them.  The frame's own return buffer is seeded FRESH for that walk,
  so a literal exit and its sub-record copies contribute nothing; `(R-Rebind)` is what
  makes that exemption hold, since it hands a callee the caller's record as its buffer
  only where every read of the parameter is staged ahead of the first write.  The walk a
  body `body_writes` cannot type falls back to (`hoist::may_write_existing`) carries the
  same exemptions: a CALLEE's own return buffer is fresh in the callee's
  walk too, the frame's buffer stays fresh through a rebind of the local it was promoted
  onto (`to = vec3(…)` where `to` is the buffer), and a mint into a local that OWNS its
  store (`hoist::owning_local`) makes that local fresh for what is written into it — so
  `resolve_move(from: Vec3, …)`, whose body only builds `Vec3`s through `vec3`, carries its
  parameters, and `vec3` stops being consumed as a record at those sites (the moros/dryopea
  lane: `vec3` and `hex_to_world` tuples, four mints and frees fewer per `resolve_move`).
  The walk keys a native's write by RECORD TYPE as the write set does: a text setter writes
  no byte of a no-heap record, `OpPutRef` writes a frame slot, and a non-`const` operand is
  a route only when its type — a variable's, or the schema type a field projection carries
  — can hold the parameter's type (`holds_schema_type`).  A call back into a function still
  being walked contributes nothing beyond that function's own walk (the least fixpoint; a
  result that leans on an open walk is not memoised), so a write-free recursion such as the
  runner's `show::write` chain carries its parameters.  A drop function and a type's
  `OpCopy` hook keep record parameters: the release and copy machinery hand them the
  record, through no call site this rule rewrites.
  Cells `loft-suite/rules/rewrites/R-ValueLocal/158-a-callees-own-buffer-is-a-fresh-record.loft` (c4b and c5b are
  the aliasing negatives: a parameter that names the record written reads the write back,
  which a tuple copy could not).  Declines:
  a parameter the body rebinds, a nullable or `&` one, a record with a view leaf, a
  function reached through a fn-ref dispatch, and any body the walk cannot type
  (recursion, a `CallRef`, a `par`, a local record literal written after its mint).  With
  it, a `__lift_` temp bound from a CALL is a value local (until then declined by shape),
  because a nested call argument — `vertex(vec3(…), …)` — is exactly such a lift and a
  tuple parameter is served only by a lift that is a tuple.  Two emitter facts the corpus
  walk found: the per-function value-local setup ran only for a program with an admitted
  FUNCTION, so a program with tuple parameters alone took the tuple in its signature and
  read the parameter through the store (E0609 over 75 scripts); and the three sites that
  spell a call themselves (`output_call_inner`, the adopt-or-copy bind, the hoisted-argument
  bind) each name the callee for the argument question, restored per argument because a
  nested call argument had left the outer call's callee naming the inner one.  A `(R-RecPtr)`
  view handed to a tuple parameter keeps its address for the hand-off, exactly as it did for
  the twin's inputs, and the site reads the fields through it.  The cells:
  `loft-suite/attic/scripts/a-small-record-parameter-is-carried-as-a-tuple.loft` (18, every alias
  route that must decline beside the shapes that admit; receipt: a sabotage of the
  write-set test fails c3 on native, `1` for `5`); the value-record pins
  (`tests/value_record.rs`) carry the three predictions the rule flips (a result passed to
  a read-only parameter, a chain to it, a lift into a field).  Falsified further by
  `LOFT_HOIST_VERIFY=1` on the bench (the twin clause: the tuple beside a held header),
  `LOFT_STRICT_STORES` / `LOFT_POISON` / the native leak check on every cell corpus, and
  the switch A/B.  Not yet: a parameter of a record with a view leaf, a copy of a
  parameter into a fresh local (`q = p` declines as an untyped mint), and the
  loop-invariant element reads the price named.

**The width, the discharged return, the field write and the terminal copy (@PLN158; cells `loft-suite/rules/rewrites/R-ValueRecord/158-a-seven-field-record-returns-by-value.loft`).**  Six
fields became eight — moros's `Hex` has seven, and a tuple past the register file is
returned through the caller's stack slot, still nothing beside a store record.  Three
admissions beside it, each the one thing that kept `map_get_hex` off the value path:
a `return v[i]?` exit (`materialized_view_return`) is the leaf its copy source is
(`hoist::mv_return_source`; the emitter returns that tuple and keeps the discharge
buffer's frees); a scalar field write on a value local is the tuple element's assignment
(`hoist::VALUE_RECORD_SETTERS`, the arm in `FusedElementWriteEmitter`); and the tuple
PARAMETER gate leaves out a whole-record copy that is the last statement before a bare
`return` (`hoist::without_terminal_copies`: nothing runs after it that could read the
parameter), and where `body_writes` cannot type the body — a callee that grows a
collection — asks the narrower question the tuple form needs, whether an EXISTING record
of the type may be written (`hoist::may_write_existing`: growth writes fresh slots only, a
set and a copy are asked their target's type, an unknown native answers yes).  The copy
FROM a value local derives its destination once (seven element lookups for one record,
`OpCopyRecordEmitter`).

**Landing (R-Switch).**  `(R-Rebind)`, `(R-Compact)` and `(R-Const)` are parse- or
scope-pass rewrites the interpreter shares, so their falsifier is the switch A/B over
the script corpus and the language suite — `LOFT_NO_REBIND_PLACE`, `LOFT_NO_COMPACT`,
`LOFT_NO_CONST_VIEW` — with `LOFT_POISON` / `LOFT_STRICT_STORES` / the native leak check
armed on every cell, since three of the four move a RELEASE (the old field's heap, the
dropped elements, the copy that is no longer made).  `(R-ValueLocal)` is generation-time
(`LOFT_NO_VALUE_LOCAL`), and the interpreter is its oracle.  Each rule carries a cell
that only its gate can fail, built before the rule: for `(R-Rebind)` a callee that reads
its parameter AFTER filling the buffer (admitting it answers the fill, not the argument),
and a view of x live across the call; for `(R-Compact)` an append order that is not
monotone (an every-second filter read backwards, whose in-place form overwrites an
element before it is read); for `(R-Const)` a write through the bound local, which must
copy — and H-WriteLocked is the runtime backstop, a fault rather than a silent write into
the constant; for `(R-ValueLocal)` a local whose address escapes.  Hand-price each on the
emitted Rust of its headline row before any emitter code: `delete_range` with `var_d`
handed as the buffer and the `buf` copy struck, `truncate_to` as a length set plus the
per-element release, `write_text` with the two tables hoisted to statics,
`mat4_transform` with `p` carried as three floats — the price the twin sets is the
ceiling each is measured against.

## The interpreter's emission — fewer ops for the same program

The interpreter's bytecode generator and runtime apply these (`## Applied by`); native never
sees them and is the oracle of every cell (`(R-Switch)`'s interpreter clause).  Each REMOVES ops
or work; none merges ops into a new one (INTERPRETER_PERFORMANCE.md § Why the interpreter is
optimised at all): an op merged per shape is fast for that shape only and grows the
instruction set.

### An integer operator over locals and literals is one op

```
  (R-Fuse)       an integer operator whose operands are frame locals or a literal —
                 `a op b`, `a op 7`, a store `x = a op 7`, an `if`/loop test and its
                 jump, a text walk's step and end tests, an integer element of a local
                 vector at a local index, `for x in v`'s end test — is emitted as ONE op
                 that reads its operands in place and calls the unfused operator's own
                 function: what is computed is unchanged, only where the operands come
                 from.  Every position is taken at the stack height the op STARTS at.
                 THE MIRROR CLAUSE: a COMPARISON whose literal stands on the LEFT is
                 mirrored so the local reads first — `c < v` is `v > c`, `c <= v` is
                 `v >= c`, `==`/`!=` swap — exact on `i64`, the null sentinel included,
                 because the unfused comparisons are plain `i64` compares.  An
                 ARITHMETIC operator is never mirrored: its overflow report names its
                 operands in the order written.
                 THE TAG CLAUSE: a variant test of a local — `OpEqInt(OpConvIntFromEnum(t),
                 c)` with `t` a plain-enum local or the tag `OpGetEnum(r, 0)` of a
                 struct-enum local — as an `if` test is ONE compare-and-jump,
                 `OpTagVCJump`, reading the tag as the unfused ops read it (an absent
                 record's is 0, the null enum the integer null).
```

**In words.** Sites: `fusable_int`, `gen_if_test`,
`emit_fused_vec`, `hoist::char_walks`).  The mirror clause is what makes the end test of a
counted range over a literal end (`if 100000 <= i break`) one compare-and-jump: it was four
ops a round in every `for … in 0..LITERAL`.  It extends the fused compare's KINDS (`GT`,
`GE`), not the op set.  Effect: 3 ops a round on a literal-ended loop; the `12_drawing` hash
loop −5 to −8 % (pinned layout).  Switch `LOFT_NO_FUSE`.  Guard
`loft-suite/rules/rewrites/R-Fuse/an-integer-operator-over-locals-runs-as-one-op.loft` (`test_literal_on_the_left`).
The tag clause (`tag_test_local`) is what every arm of an enum `match` over a local, and every
`x is V`, is lowered to: five or six ops a test became one, the cost an integer match already
had (@PLN91 X22).  Switch `LOFT_NO_TAG_JUMP` (and `LOFT_NO_FUSE`).  Guard
`tests/match_once.rs` (`each_enum_arm_is_one_tag_jump`, its control under the switch).

### A reservation the append repeats is not emitted

```
  (R-FirstClaim) an `OpPreAllocVector(v, n, size)` before a literal append to a plain
                 local `v` is emitted as nothing when n is the append's own first claim,
                 `grown_elems(1, size)` elements (11 of 8 bytes): the op claims a record
                 only for an ABSENT vector, exactly n elements wide (Col-Capacity: a known
                 count is reserved exactly), and does nothing to a vector that has one;
                 the append's first claim (`vector_append`, reached by `record_new` for
                 every vector element kind) is `grown_elems(1, size)` elements.  Any other
                 n keeps the op, because it decides the first block: `[1, 2]` is a
                 two-element record, where the append alone would claim eleven — the
                 C backend, which keeps every reservation, lays the store out so.  The IR
                 keeps it in every case: it is the head and the stride native's
                 append-group recognisers read.
```

**In words.** Site: `generate_call`.  The same FACT native's
generator applies under a held push header (`(R-Push)`: "emitted as nothing under a held
push header") — one rule per fact, a clause per phase (`(R-Phase)`).  Effect: two ops per
push, every iteration of a push loop; `push` −16 %, a record append −7 %.  Switch
`LOFT_NO_PREALLOC_ELIDE`.  Guard `tests/scripts/a-literal-append-claims-its-vector-once.loft`,
pin `tests/prealloc_elide.rs`.  What it would break: an append path that does NOT claim for
itself on an absent vector — the planted defect the guard catches.

### A counted loop's variable lives in its index's slot

```
  (R-LoopSlot)   `for i in a..b` steps a hidden index and copies it into `i` every
                 round.  Where nothing but that copy writes `i` — exactly one `Set`, its
                 iterator's, and no `OpCreateStack(i)` (a `&integer` argument or a `&`
                 link) — and nothing in the body writes the index or takes its
                 address, `i` and the index are ONE value under two names: `i` takes
                 the index's slot and the copy is not emitted.  The index is bound
                 before the loop and read by every round's test, so it straddles the
                 loop and I6 keeps every other local off its slot.  Every reader of the
                 layout reads the pair as one value: the slot validator (I1, I6), the
                 debugger's frame view (neither is `<reused by>` the other), an undo
                 entry across a step.
```

**In words.** Sites: the slot allocator and the generator
(`slot_alias::range_slot_aliases`, the one home, read by `assign_slots_v2`,
`validate_slots`, `frame_view`; the copy is dropped where the two POSITIONS agree, so a
table without the decision keeps it).  The one visible difference is in the live debugger:
editing `i` edits the loop's counter, as a C `for` would.  Effect: two ops a round; a tight
`for` −20 %, `push` −17 %.  Switch `LOFT_NO_LOOP_VAR_ALIAS`, trace
`LOFT_TRACE_LOOP_VAR_ALIAS`.  Guard
`tests/scripts/a-counted-loop-variable-shares-its-index-slot.loft`, pin
`tests/loop_layout.rs`.

### A loop whose first statement is its exit runs it at its bottom

```
  (R-Rotate)     a loop whose FIRST statement carries its exit test — a counted range's
                 iterator `v = {step; if c break; …; index}`, or a `while`'s
                 `if !c { break }` — is laid out with the test after the body: one jump
                 enters at the test, the test jumps back to the body while the loop goes
                 on, and falls through where the `break` would have jumped.  Earlier
                 `if … break`s of the iterator (an inclusive range's stop) are emitted as
                 they were, at the test; the statements after the test (a two-counter
                 iterator's steps, the loop variable's store unless `(R-LoopSlot)`
                 holds) open the body.  A `continue` jumps FORWARD to the test, patched
                 when it is emitted.  The test keeps the line the loop started on.
```

**In words.** Sites: `gen_rotated_loop`, `rotation`.  The round
count is what it could get wrong, and every guard cell counts rounds: a loop that must not
run at all, a `continue` that would skip the step, a `while` condition evaluated n + 1
times.  Effect: one jump a round; −5 to −7.5 % on tight loops.  Switch `LOFT_NO_LOOP_ROTATE`.
Guard `tests/scripts/a-loop-tests-at-its-bottom.loft`, pin `tests/loop_layout.rs`.

### A frame records where it was called from, not the line

```
  (R-CallLine)   an interpreted call records its call POSITION; the source line of a
                 frame is derived from it when a stack is rendered (`stack_trace()`, a
                 fault's frame chain, the debugger), by the same lookup the call made:
                 the nearest line entry strictly before the position (loft#1753).  A
                 frame with no call site (`call_pos` 0) answers line 0, as before.
```

**In words.** Site: `State::call_line`.  The line is a
representation of the position (`(R-Escape)`), so deriving it late changes nothing a
program or a report can observe.  Effect: one BTreeMap search per call; recursive
fibonacci −24 % (pinned layout).  No switch: there is no second form to keep.  Guards: the
stack-trace cells (`1753-…`, `55-stack-trace`, `117-deep-stack`, `1806-…`) and
`runtime_errors`, `frame_readers`.

### The dispatch loop tests one flag, set where each rare event happens

```
  (R-DispatchStop) the lean dispatch loop tests ONE flag after each op (`Stores::
                 dispatch_stop`) instead of each event that ends or diverts it, and
                 each event sets the flag where it happens: a runtime error in its one
                 store (`Stores::raise_runtime_error` — no other assignment of
                 `runtime_error` exists); a frame yield, a native's runtime error and a
                 `par` worker's fatal after a native returns (`State::invoke_native`, the
                 one path of every native call); a worker's fatal after the `parallel`
                 block's join; a debugger or profiler arming (`enable_debug`,
                 `arm_profiler`).  On the flag, a cold path does what the per-op tests
                 did, in their order — a frame yield returns, a worker's fatal is raised,
                 a runtime error halts with its frames, an attached debugger hands the run
                 to the full loop — and RE-DERIVES the flag from the events, so a nested
                 loop never clears one its caller still needs.  The end of the run needs
                 no test: a halt and the entry function's return set `code_pos` to
                 `u32::MAX`, which the loop condition ends.
```

**In words.** Sites: `execute_argv`'s lean loop, `State::lean_stop`.
The five events cannot start between two plain ops — each needs a native call, a raise, a join
or a `&mut State` method — so testing each after every op paid for nothing, and it was 15–24 %
of a loop's time.  What it could break is an event that does not reach the loop: a fault that
does not halt.  Effect (pinned layout): the `12_drawing` hash loop −21 %, `record_walk` −20 %,
`push` −17 %, `index_read` / `index_write` −13 %, recursive fibonacci −5 %.  No switch: the
per-op tests are not a form to keep.  Guards `tests/dispatch_stop.rs` (a native and an op raise
inside a loop halt at once; `runtime_error` is stored only by its setter), `dispatch_reentry`
(the frame yield), `runtime_errors`' worker-fault cases (a `par` worker's fault, a `parallel`
block's).  Not taken beside it: reading the op byte unchecked (−1 to −3 %), which drops the
operand bound's guarantee.  The flag is an `AtomicBool` (a relaxed load is the same instruction as a plain
one): the timeout's watchdog sets it at the deadline through a pointer the running loop
publishes (`timeout::publish_stop_flag`), and `lean_stop` exits gracefully, naming the frame
that runs — so a loop stops at the deadline whether or not it calls.  Guard
`tests/timeout_breadcrumb.rs` (a loop without calls stops gracefully; a native hang is still
hard-killed), falsified by the watchdog never setting the flag and by the loop never
publishing it.

### The stack is addressed through one cached base

```
  (R-StackBase)  the interpreter's fast stack path addresses a slot as ONE add to a base
                 pointer cached in `State` (`stack_base`), instead of re-deriving it
                 through the store table, the store and its buffer on every access.  The
                 base is re-derived wherever the stack store's buffer can move — at
                 construction, by `grow_stack`, by a checkpoint restore (which replaces
                 every store) — and every OTHER buffer move refuses the stack store
                 (`Store::stack_buffer`:
                 `claim_grow`, `adopt_image`, `reclaim_tail`, `take_slot`, `take_store`
                 panic on it), so a missed re-derivation is a refusal at the move, never a
                 read of a freed buffer.  A snapshot copy keeps the mark; a locked or
                 borrowed copy for a worker does not (the worker has its own stack).
                 The stack record is the store's only record: a frame is bounded by the
                 store's capacity, so anything else claimed there is run over by a deep
                 enough call — a `par` worker's or a host call's text work buffers sit
                 at the foot of the stack record instead (loft#2271).
```

**In words.** Sites: `State::stack_slot`, `stack_base_of`.  A simple
op is latency-bound: the three dependent loads per stack access were on its critical path, and
removing them took −10 % cycles with −16 % instructions where removing a third of the
re-derivations per op (−8 % instructions) took nothing.  The refusal found the convention false
on its first run: a `par` worker claims its text work buffers IN the stack store, which can grow
it — that path is `claim_in_stack` now.  A stale base is invisible while only the fast path
uses it (the freed buffer still holds what it wrote), so the guard reaches one slot both ways.
Effect (pinned layout): −8 to −17 % per routine.  Not available in a debug-assertions build,
which runs the checked stack path.  Guards `loft-suite/rules/rewrites/R-StackBase/a-stack-that-grows-mid-call-keeps-every-frame.loft`,
`rpc.rs`'s continue-after-step-back cell, `par_nested`, the `store::tests` refusal pair.

### A crash context is derived, not written per op

```
  (R-DispatchPublish)  the lean dispatch loop publishes ONE position per op — `alloc_pc`,
                       which the allocator reads anyway — and registers that field and its
                       bytecode with the crash report once per loop (`LeanSource`).  Every
                       reader of "the op this thread is on" (`last_context`, `last_op_name`,
                       the signal handler, the panic hook) derives the opcode from those two;
                       the registration's drop publishes the last op as a written context and
                       restores the registration it replaced, so a reader after the loop, and
                       a caller's loop after a nested one, still name their op.  The full loop
                       keeps writing its context per op (it tracks the function).
```

**In words.** Site: `crash_report::current_ctx`.  Allowed because
the position is already written per op for the allocator, and the bytecode the loop runs is a
field of the `State` that does not move while it runs.  Effect (pinned layout):
−4.6 to −6.4 % instructions and −2.4 to +1.2 % cycles — the write was retired by the store
buffer beside the op chain, not on it, the same latency-bound picture as removing a third of
the stack derivations.  Kept for the instructions it frees, not for time it bought.  Guard
`tests/dispatch_publish.rs`: a native asks mid-run which op it is called from (two calls, two
positions), and the last op is named after the run.

### The bytecode is read through one cached base

```
  (R-CodeBase)  every read of the bytecode on the run path — the opcode fetch, each operand
                (`State::code`), an inline text (`code_str`, `string_from_code`) — goes
                through a base pointer and a length cached in `State` (`code_base`,
                `code_len`) instead of `State::bytecode`'s `Arc` and `Vec`.  The cache is set
                at construction and re-derived by `State::edit_code`, the ONE writer of the
                bytecode: a write that grows the buffer, or copies it because a `par` worker
                still shares the `Arc`, moves it.  The length keeps its check on every read.
```

**In words.** Allowed because nothing else writes the bytecode
(`tests/code_base.rs` checks it over the source) and the cache lives in `State`, not in a loop
local, so code written while a loop runs (a REPL input, a live reload, a debugger `eval`) is read
as written.  Effect (pinned layout, against the same tree without it): the opcode
fetch went from four dependent loads to two and instructions fell 1–2 %; time moved by +0.9 %
at the geomean, inside the noise — the fetch chain was not the serial path, because the
indirect call is predicted and the core runs ahead of it.  Kept for the shorter code.  Guard
`tests/code_base.rs`: a REPL session defines 48 long functions after earlier runs (the buffer
has to grow) and reads old and new results back.

### The position and the stack top travel between ops in registers

```
  (R-RegisterTable)  the lean loop passes each operator the bytecode position and the stack
                     top as arguments and takes them back as its result (`fill::OPERATORS_REG`,
                     an entry `<op>_r` per operator).  The entry writes both into `State`
                     (`State::regs_in`), runs the operator's direct-path body inlined, and
                     returns what `State` then holds (`State::regs_out`), so `State` is in step
                     after every operator and nothing that reads it between ops changes.
```

**In words.** Site: the lean loop with the direct stack path
(`(R-FastTable)`); every other loop keeps the plain tables.  Allowed because the entry is the
plain operator with two stores in front: inlined beside them (`s: &mut State` is unaliased), the
body's reads of `code_pos` and `stack_pos` fold to the incoming registers, and the stores remain.
What it removes is the store-then-load of the two fields from one op to the next, which put every
op behind the previous op's write on the critical path.  Effect, against the plain table in the
same binary: the dispatch-bound bench rows −11 to −20 %, a call-bound row unchanged.
`LOFT_NO_REGISTER_TABLE=1` dispatches the plain table.  Guarded by every interpreted test, and
by `loft-suite/attic/scripts/a-hot-operator-answers-the-same-inline-as-through-the-table.loft` with
`LOFT_NO_HOT=1`, which runs every operator through these entries.

### An op's operands are checked once

```
  (R-OperandSpan)  an operator whose operands all have a fixed width bounds-checks them
                   ONCE against the bytecode's length and advances the position past them in
                   one step (`State::operands`); each operand is read at its constant offset
                   (`Operands::get`).  An operator with an operand of no fixed width reads each
                   operand on its own (`State::code`), as before.
```

**In words.** Site: the `fill.rs` generator (`create::generate_code_into`), so it holds for
every table.  Allowed because the operands are contiguous and their widths are known when the
operator is generated: one check over their sum fails exactly when one of the per-operand checks
would have, and the position the body sees is the same.  What it removes is a compare, a branch
and a `code_pos` store per operand — four of each in `OpIntVCPut` — and the stores mattered
most: each one has to happen before a check that can panic, because an unwinding `State` is
observable.  Effect: sum_loop's kernel 542 → 483 instructions an iteration, a call 656 → 604.
Guarded by `tests/issues.rs::fill_rs_up_to_date` (the generator's output is the committed
table) and by every interpreted test.

### A hot operator runs inline, on the loop's own registers

```
  (R-HotInline)  an operator marked `#hot` in `default/` is generated a second time against
                 `State::Hot`, whose position and stack top are LOCALS, and the lean loop runs
                 it inline (`fill::dispatch_lean`, a `match` on the opcode).  `Hot` offers only
                 the operands, the four stack accessors, the jump target and
                 `raise_recoverable`, so a template that needs more does not compile as hot.
                 `State` is brought up to the registers before anything else reads it: the
                 next non-hot operator's entry (`(R-RegisterTable)`), the stop path, the
                 loop's end, and inside `Hot::raise_recoverable`.
```

**In words.** Sites: the `fill.rs` generator and the lean loop (`State::lean_register_loop`,
its own function so its register allocation is not shared with the rest of `execute_argv`).
Allowed because a hot body is the same template as the table's body, written against an
interface that has nothing else in it, and because the only readers of `State` between ops are
the four named above.  What it removes is what `(R-RegisterTable)` cannot: `State`'s fields are
reloaded after every write through the stack's raw pointer, which for all the compiler can prove
may point into `State`, and a local is not; plus the call, its prologue and its return.  A
stack-underflow or operand report is out of line (`stack_underflow`, `code_out_of_range`): a
formatted `assert!` takes its argument's address and puts the whole view back in memory.
Effect, against `LOFT_NO_HOT=1` in the same binary: the dispatch-bound bench rows −15 to −22 %,
a call-bound row unchanged.  `LOFT_NO_HOT=1` runs every operator through the register table.
Guard `loft-suite/attic/scripts/a-hot-operator-answers-the-same-inline-as-through-the-table.loft`, with its
planted defects named in its header; the fused hot operators' own guard is
`loft-suite/rules/rewrites/R-Fuse/an-integer-operator-over-locals-runs-as-one-op.loft`.

### A `par` worker runs on the lean loop

```
  (R-WorkerLean)  a `par` worker's frame (`State::run_to_return`) runs on the lean register
                  loop whenever the main run's would (`State::worker_lean_ok`: no debugger,
                  no per-op instrument armed), with `#hot` operators inline as there.  A
                  worker's stop flag ends ITS loop only; a fault a worker raised is reported
                  by the main loop, not taken over by another worker.  A worker that asks for
                  a frame (`yield_frame`) goes on with its element.  The definition a
                  worker enters is found once per function position (`State::worker_d_nr`),
                  not by scanning every definition for each element.
```

**In words.** Site: the interpreter's worker entry.  Allowed because a worker frame
executes the same bytecode as the main run, and the lean loop differs from the checked one only
in the per-op instruments it leaves out — which `worker_lean_ok` requires to be off.  The stop
path is the one place they differ: the main run hands a frame to the host and is resumed, and
nothing resumes a worker, so the worker's loop leaves that test out (`lean_stop(true)`).  The two
are separate instantiations for a second reason: a browser compiles the loop on the operators it
has seen called and drops that code for every thread when another one turns up, and the main run
and a worker see different ones.  The remembered definition is
reset wherever `fn_positions` is rebuilt.  Effect on a one-thread `par` over a 1000-element
vector: 306 → 175 ms, the same as the loop without `par`; four threads 92 → 49 ms.
`LOFT_NO_WORKER_LEAN=1` runs a worker on the checked loop.  Guard
`loft-suite/rules/rewrites/R-WorkerLean/a-par-worker-runs-on-the-lean-loop.loft`; the stop path is falsified by
`runtime_errors::i1056_a_par_worker_fault_names_the_workers_own_frames` and the placement-parity
library-fault cells (the receipt is in the guard's header).

### An operator's priority decides its opcode's width

```
  (R-OpPriority)  opcodes are numbered by priority: the `#hot` operators take the first
                  slots, the unmarked ones the next, the `#cold` ones the last, each class in
                  declaration order.  The generator lays every table out in that order and
                  records the class sizes (`fill::OP_HOT`, `fill::OP_NORMAL`); `Data::op_code`
                  numbers a declaration from its class and those sizes.  A slot below 255 is a
                  one-byte opcode, so every hot operator has one; the generator refuses more
                  than 255.
```

**In words.** Sites: the parser (`Data::op_code`, at the declaration, after its annotations)
and the `fill.rs` generator (`create::operator_slots`).  Allowed because a number is only a slot
in the tables, and both sides compute the same order from the same annotations: every route that
parses `default/` (a directory, the embedded sources, the browser build) numbers it the same way.
`#cold` is for an operator whose own work dwarfs one byte — file I/O, whole-collection passes,
parsing, set-up — so that every unmarked operator still fits the one-byte range.  Effect:
sum_loop's kernel 424 → 408 instructions an iteration, a call 582 → 555 (its fused operators
lost their escape byte).  Guarded at every load by `stdlib_ops::verify`, which compares each
slot's declared name with the binary's table and refuses the run on the first that differs, and
by `tests/issues.rs::fill_rs_up_to_date`.

### An element in range is addressed in one straight path

```
  (R-ElementPath)  the interpreter's element read `v[i]` on a live vector with
                   `0 <= i < len` reads the collection record and the length ONCE each,
                   compares once (unsigned, so a negative index fails it too) and builds the
                   element's reference itself; an append whose element FITS reads the record,
                   the length and the capacity once each, writes the element in place and
                   derives the new length from the slot (`8 + len * size`) instead of reading
                   it again.  Everything else — null, absent, empty, counted from the end, out
                   of range, a new or full vector — takes the unchanged full path, so each
                   refusal keeps one home (`append_capacity`, `vec_get_or_raise_slow`).  And a
                   raw store read reads the record's size header only in a build that asserts
                   on it: the field read's own bound catches every failure that read did.
```

**In words.** Sites: `State::vec_get_or_raise`,
`vector::append_slot_in_capacity`, `Stores::append_with`, `Store::valid`).  Allowed because
the fast paths answer exactly what the full paths answer on the cases they take, and decline
the rest.  The short path is inlined whole: a helper that returns a `DbRef` (or an
`Option<DbRef>`) through memory writes it as narrow fields, and the caller reads `rec` and
`pos` back as one 8-byte load, which the store buffer cannot forward — a stall of a dozen
cycles on every element (measured: 22 M blocked loads in a 20 M-push loop, +8 %
cycles, until both helpers were `#[inline(always)]` and the two append branches stopped
meeting in one `Option`).  Effect (pinned layout, against R-CodeBase): matrix_mul −16 %,
sort −16 %, index_write −13 %, a single-precision append loop −18 %.  Guard
`loft-suite/rules/rewrites/R-ElementPath/an-element-read-in-range-answers-what-the-full-path-answers.loft`.

## A leaf's body in place of its call — four rules over one IR pass

Built in `src/leaf_inline.rs`, after `(R-ValueRecord)` at the top of
`byte_code_from`, so both backends see the result.  Found in the `12_drawing` hash loop, the
last routine above 100× its native time; each removes bytecode from the IR rather than cycles
from an op.  The loop's body went from 45 ops an element to 25 (+2 for the loop): the
inlined body, its literals folded, the second mask and the fallback gone, the last temporary
in its read, the scale in the divisor.  `hash` 146× → 79× native (pinned layout, the pass
switched off on the same binary as the baseline), `lock` −10 %, `fov_rays` −5 %; no other
routine's instruction count moved.  Hand-written forms had priced it at 72×: the difference is
two operands a correct fold may not regroup (below).

### A scalar leaf's call is its body

```
  (R-InlineLeaf) A call of a SCALAR LEAF — parameters, locals and result all integer,
                 float, single, boolean or character (never `τ?`); a body of assignments
                 and a result built only from operators, variables, literals, `if` and
                 nested blocks of assignments; a final `return` read as the result; at
                 most 120 nodes — is replaced in the IR by that body over fresh caller
                 locals.  An argument for a parameter the body never assigns is read IN
                 PLACE when it is a literal, or a plain variable when no argument holds a
                 call (none can then write it before the body reads it); any other
                 argument is bound to its local before the body, in argument order.
                 Literal operations the substitution makes adjacent fold — checked: an
                 overflow or a result equal to the sentinel is left to the operator — and
                 operands are never regrouped.  The body's line markers go.  Not in an
                 `open_world` program, not in one compiled for a run that observes
                 function entries (`Data::observes_entries`: `loft test`'s coverage), and
                 not into a generator or a `parallel` body.
  (R-InlineLeaf) + In an `open_world` program a LAMBDA LITERAL is still inlined where the
                 native live tier built it (`Data::inline_open_lambdas`): it is written in
                 the one function that calls it, so an edit replaces both and the copy is
                 never stale.  Never in a debugger session, which keeps the lambda's lines.
```

**In words.** Applies in: the IR phase, both backends.  The lambda clause is why `v.map(|x| e)`
costs its comprehension on `--native` too: there a call keeps a stack frame, which the inlined
body does not push, so a fault inside the lambda names the function that wrote it.
`LOFT_NO_INLINE_OPEN_LAMBDA=1` keeps those calls.
**Regrouping is not exact**: every integer operator tests its result for the sentinel, so
`(a ^ x) ^ b` and `(a ^ b) ^ x` disagree when an intermediate is `i64::MIN` — the fold takes
`1 * 73856093` and `7 * 83492791`, not their xor across `i * 19349663`.  Coverage counts a function <!-- doc-lint: ok -->
entered by a call, so the test runner compiles with the calls kept — the value guards run the
inlined form as programs, and `tests/function_coverage.rs` failed with the pass on before the
flag existed.  The body's `Span` wrappers stay, and a fault's position comes from them, so a
fault inside the body keeps its exact position and loses only the leaf's frame; with the line markers gone a frame's line is the call's; the debugger, which would want the
body's lines, runs `open_world` and keeps the call.  It reaches the stdlib too (`clamp`,
`approx` inline their `min`/`max`).  `LOFT_NO_INLINE_LEAF=1`; `LOFT_TRACE_INLINE_LEAF=1` names
each inlined call, each decline and each reduction below.

### An append loop holds one window

```
  (R-AppendTwin)'s loop clause
                 a loop that names a buffer X — a plain local or the return buffer —
                 only as the destination of its append sites (`X += f(…)`, each written
                 as the window twin `f__ap(…, X, &w)`) and that leaves only by its own
                 end holds ONE window over X from before the loop to after its end; every
                 site in it, an inner loop's included, takes that window.  A loop that
                 names X or a view of X anywhere else (a read, a length, a rebind, a fn-ref
                 call through it), or that can leave by a `return` or a jump past itself,
                 keeps a window per site.  A buffer an enclosing loop holds a window for
                 keeps that window.
```

**In words.**  @PLN210 P8.  A window holds the buffer's length in a register and writes it to
the record only when it grows or closes; between two sites of one loop nothing reads the
record, so the close and the reopen in between were all cost.  cbor's array arm calls
`encode__ap` per item; hand-priced, `encode_bytes` 2.37× → 1.59× its twin.  Every condition is
what keeps the record unread between the sites, or the close certain to run.  Switch
`LOFT_NO_APPEND_LOOP_WINDOW`.  Guard `tests/scripts/an-append-loop-keeps-one-window.loft`.  Site:
`FnWriter::open_loop_windows`.

### A branchy classifier of a byte is a table

```
  (R-Tabulate)   a loft function of ONE integer parameter answering an integer, whose body
                 the compiler can EVALUATE — literals, the parameter, `if`, blocks, `return`,
                 the integer comparisons, `+ - *` and negation with their checks, the bit
                 operators — answers from a 256-entry table for an argument in [0, 256) and
                 runs its body for every other argument, when for EVERY argument in that
                 range the evaluation answers a value that is not the null sentinel, with no
                 overflow on the way, and the body takes at least eight branches.  The
                 table is the evaluation's answers; the body is unchanged.
```

**In words.**  @PLN210 P9.  crypto's `b64_value` is a chain of range tests over a byte, and on
random base64 every test is a data-dependent branch: 36 M mispredictions per `request` run
where a table lookup has none (hand price: `request` 5.2× → 3.5× its twin).  The evaluation
replays the body in the compiler with loft's checked arithmetic, so an entry is exactly what
the body answers for that argument, and an argument whose evaluation would overflow, answer
null or reach anything the evaluator does not model declines the whole rewrite — no fault
moves from a call to compile time (@C120), and none is lost.  The domain is the byte because
the shape is a byte classifier: a lexer's character class, a hex or base64 digit, a table of
escapes.  The floor of eight branches is measured: the hex libraries' five- and six-branch
direction maps (`corner_k`, `between_k`, gridmesh's `axial_dq`) are called from loops that
walk the six directions in order, where the chain is predicted and the table's range test and
load are extra work — hex_field `trace` +7 % on gcc with them tabulated, the same as untouched
at eight.  `b64_value`'s ten branches on random input are not predicted: `request` −35 % (gcc),
−49 % (clang).  Switch `LOFT_NO_TABULATE`; `LOFT_TRACE_TABULATE=1` names each admitted function and
each decline.  Site: `opt::tabulate::table`.

### A leaf's bounds tests are taken once per loop

```
  (R-Version)    In an innermost counted loop `for t in a..b` (or `a..=b`), a call of the
                 held-inputs twin `(R-Inputs)` of a LEAF — a function with no loop and no
                 call but operators — calls its FAST TWIN when the leaf's PRECONDITION
                 holds at the call's arguments where the call first runs in this entry of
                 the loop, and at the arguments the counter's last value gives them, when
                 the range holds at least eight values.  Each
                 argument the precondition reads is invariant over the loop, or invariant
                 plus a literal multiple of the counter; the inputs it reads are the twin's
                 held scalars and held headers' lengths.  The guard is decided at the
                 loop's prelude, so each such argument is `X`, `X + i`, `i + X` or `X - i`
                 with `X` invariant.  The precondition is the leaf's
                 DECIDED TESTS — an `if` whose condition is integer comparisons of linear
                 expressions over the parameters and inputs (an `and` decided true, an `or`
                 decided false) and one of whose arms alone reads or writes an element of a
                 held vector, decided toward that arm — every element index on the way lying
                 in [0, len), and no operation of those expressions overflowing or taking a
                 null operand.  The fast twin is the leaf with each decided `if` its decided
                 arm, each such element read or written at its index, and each such
                 operation C's plain operator.
```

**In words.**  @PLN210 P5.  text2d's `draw_quads` reads the sheet with `get_pixel` and writes the
canvas with `set_pixel` per texel; each accessor tests both coordinates against its canvas,
checks the index arithmetic for overflow and tests the index against the data's length, and the
twin clips once per quad.  The arguments are `x0 + px` and an invariant row, so every expression
the tests read is LINEAR in the counter with a constant coefficient (a product of two
counter-dependent factors declines), and a linear value over an interval takes its extremes at
the ends: a comparison that holds at the counter's first value and at its last holds at every
value between, and an operation that fits at both ends fits between.  The guard is decided at
the loop's prelude, where `X` is evaluated and the argument at a counter value is `X ± i`
refused where it does not fit; the flag is then invariant in the loop and both compilers
unswitch on it (decided at the first call instead, inside the loop, it measured 2.8× / 3.1×).
A loop with fewer than eight values left is not versioned: asking the precondition twice per
entry cost drawing's short `fill_gradient` rows +3–4 % (gcc), and nothing at eight.  A null
operand is refused, since the checked operator answers null where the plain one would not; a
null compared is compared as the twin compares it.  The fast twin changes nothing else, so a
loop that breaks early, or a canvas that is the sheet, runs the same reads and writes in the
same order.  The call is `vg ? f__inv__vf(…) : f__inv(…)`.  Measured (switch A/B, gcc / clang):
text2d `draw_quads` −36 % / −52 % (≈ 2.0× / 2.2× its twin, from 3.16× / 3.50×), stage
`render_stage` −35 % / −49 %, `write_text` −13 % (gcc), drawing `composite` −19 % (clang); the
other rows unchanged but for code placement (stage `blur_region` +8 % on gcc with its kernel's C
identical, text2d `layout` and `atlas_cell` +5–7 % on clang with no versioned call in their timed
loops).  With the checked operator or the checked element access kept in the fast twin the hand
form measured 2.1× / 2.9×.  Switch `LOFT_NO_VERSION`; `LOFT_TRACE_VERSION=1` names each leaf
admitted or declined and each call versioned.  Sites: `opt::version::leaf`, `c::body::version`.
Guard `tests/scripts/a-leaf-bounds-test-is-taken-once-per-loop.loft`.

**The nest clause** (@PLN219).  A counted loop holding ONE innermost counted loop (no loop beside
it or below it), whose seed and end are set in the outer body from values invariant over the
outer loop, decides that inner loop's versioned calls once per entry of the OUTER loop.  Each
argument is `X ± i` over one of the two counters, `X` invariant over both, so every tested
expression is linear in the pair; a linear value over a box takes its extremes at the box's
corners, so the precondition is asked at all four (one loop moved by no argument leaves the two
ends).  The box holds at least eight points (`loft_vg_area`); an empty range refuses.  A box partly
outside the leaf's bounds runs every inner entry through the written twin: deciding the inner
flag again per entry where the box failed cost `draw_quads` 25 % in rows where it never ran.
Measured (C): text2d `draw_quads` 2.70× → 1.48× Rust (hand form 1.35×), nothing else past noise
across crawler, drawing, text2d, stage, graphics.  Census row `R-Version/nest`; guard
`loft-suite/rules/rewrites/R-Version/an-inner-loops-calls-are-decided-once-per-outer-entry-at-the-boxs-corners.loft`.
Site `FnWriter::version_level`, the corners in `FnWriter::version_site`.

**The element kinds.**  A float or boolean element read or written at a linear index is proven
like an integer one (`OpGetFloat`, `OpSetFloat`, `OpGetBoolean`, `OpSetBoolean`): its fast form
is `loft_vh_at_float`, `loft_vh_put_float`, `loft_pa_bool` at `loft_vh_at_addr`, and
`loft_vh_put_bool`.  Guard
`tests/scripts/a-leaf-reads-and-writes-float-and-boolean-elements-at-its-proven-index.loft`.

**The early exit.**  `if c { return x }` with no else, its arm holding no access while an access
follows on the path that goes on, is DECIDED toward going on: `!c` joins the precondition and the
fast twin drops the `if`.  Deciding is sound either way round (the test joins the
precondition); toward the exit the precondition would fail where the access runs, so it is
decided toward the access.  Guard `tests/scripts/a-leaf-early-exit-is-decided-toward-its-access.loft`
(W: a column past the window's right edge whose index wraps into the next row, kept out by the
exit's test alone).

**The callee clause.**  A leaf may call a leaf, one level deep: the walk enters the callee with its
integer parameters bound to the caller's linear arguments and its record parameter to the
caller's record, so the callee's own decided `if`s and accesses join the caller's plan and its
tests the caller's precondition, and the value it answers is the caller's local.  The C writes
the callee's fast twin `g__inv__vf` from the part of the caller's plan that lies in the callee's
IR, and the caller's fast twin calls it.  A callee that is a leaf of its own (its own plan would
write another fast twin), or that two callers would plan differently, declines the caller.  The
hex libraries' cell accessors are the shape: `hexset_get` calls `hs_index`.  Measured (gcc /
clang, the routines whose C changed): hex_place `field_union` −63 % / −52 %, hex_roof `roof_cone`
−52 % / −37 %, hex_place `combine_cut` −22 % / −21 %, hex_roof `roof_match` −16 % / −7 %, graphics
`blend_pixel` −7 % / −12 %; hex_fit `draft_fit_p` +1 % / +5 %: its one versioned call sits behind
an `edge_mat(…) != 0 &&` that rarely holds, and the guard asked per row (+7.6 % instructions)
is not repaid — a call in an `if` arm cannot be told from text2d `draw_quads`' hot one, so
restricting the guard to calls every turn reaches would undo that rule's own measured gain.
Guard `tests/scripts/a-leaf-that-calls-an-index-helper-takes-its-tests-once-per-loop.loft`.

### A short counted loop is written once per trip

```
  (R-Peel)       A counted loop `for t in a..b` whose `a` the statements just before it
                 seed with a constant, whose `b` is a constant, with 1 ≤ b − a ≤ 8 and a
                 body (times the trips) of at most 1200 IR nodes holding no inner loop,
                 yield or `par` and assigning no counter, is written as b − a blocks, block k setting the
                 counters to a + k and running the body; a `continue` of the loop ends its
                 block, a `break` of it leaves after the last block, an exit of an
                 enclosing loop leaves as from the loop; after the blocks the counters are
                 as the range leaves them, after a `break` as its trip set them.
```

**In words.**  hex_field's `edgeset_count` walks the three canonical edge slots of each cell
(`for s in 0..3`, a direction chosen by `s`) and finds each edge's slot with a six-way search
(`for i in 0..6`, comparing `nb_q`/`nb_r` at `i` with the edge's far cell).  With the counter a
constant the search folds to the one direction that matches; clang unrolls and folds such loops
itself, gcc unrolls them only after the passes that fold, so the comparisons survive
(`#pragma GCC unroll` measured −15 % of the instructions, the peel −43 %).  The copies are the
loop's own statements in order, so what each trip reads and writes is unchanged.  A body that
leaves its trip early (`break`, `continue`, a filter) is peeled too: each block is a loop of its
own to the jumps it holds — a `continue` lands at its end, a `break` past the last block — so no
trip runs a statement the loop would have skipped, and a `return` from a block returns as from
the loop.  hex_shape's `chain_marks` skips a direction with a `continue`; peeled, its direction
is a constant and the six-way search in `eg_dir_from` folds (`wall_chain_walk` 120.3M → 44.1M
instructions per op on clang, 75.6M → 59.8M on gcc, the twin 30.9M).  Measured with the narrow clause
of (R-Header) below (gcc / clang): `edgeset_count` 3.75× → 2.47× / 1.26× its twin.  Switch
`LOFT_NO_PEEL`.  Site: `c::body::peel`.  Guards
`tests/scripts/a-short-counted-loop-is-written-once-per-trip.loft`,
`tests/scripts/a-peeled-loop-leaves-its-trip-by-break-or-continue.loft`.

**The narrow clause of (R-Header).**  A `u8`, `i32`, `single` or enum element of a held vector,
or such a field of a held vector's element, is read at its address through the held base —
`loft_vh_addr` answering the null address outside the vector — and decoded by the reader a
record field at a known address uses (`loft_pa_*`), with no store lookup per read; `i64` and
`float` reads already were (`loft_vh_get_int`/`_float`).  `edgeset_count` reads its `vector<u8>`
of materials this way: 54.0M → 45.9M instructions per op alone (gcc).  Site:
`FnWriter::held_access`.  Guard
`tests/scripts/a-narrow-element-of-a-held-vector-is-read-through-its-base.loft`.

### A self-call in tail position is a jump

```
  (R-TailSelf)   In a function whose result is a scalar, nothing, a text, a store-held
                 value or a tuple of scalars, texts and store-held values (each delivered by
                 value, as the IR's value records answer a small record), the body is
                 wrapped in a loop and every SELF-call
                 in TAIL position — the value a `return` answers, the value an `if` arm or
                 a block answers in that position, the last statement of a void body, the
                 value of the temporary the scope pass hands to a `return` — binds its
                 arguments to fresh temporaries, RELEASES what the frame owns (its locals
                 held in a store, each declared afresh by the next iteration: the releases
                 the return would have run, a type's `operator drop` among them, after the
                 reads), binds the parameters from the
                 temporaries, and continues the loop; every other value in that position
                 returns.  A self-call anywhere else stays a call.  A tail call inside a
                 user loop continues the function's loop by the loops between.  In every
                 program — an `open_world` one and a coverage run included.
                 A scalar parameter is rebound by a copy, as a call binds it.  A parameter
                 held in a store (a record, a vector, a collection, an iterator) is a
                 pointer the frame never owned, which a call SHARES `(F-ParamHeap)`: it is
                 rebound when the argument is such a pointer — the parameter itself (then
                 nothing moves), another parameter, a projection rooted at one (`p.next`,
                 `v[i]`); a text or `&` parameter only as itself (a text's assignment owns,
                 a `&` assignment writes through: neither moves a pointer).  A parameter
                 the frame holds a COPY of — a value struct, a text the body writes — is
                 that copy in the body: a tail call that hands the copy on as itself hands
                 the parameter on, so the copy is made once, before the loop, the jump
                 leaves it as it is, and only the return releases it; every tail call then
                 hands it on so.  A copy that is also the result (the parser puts it in the
                 result's buffer) is delivered by the last pass where it stands; the call's
                 result, copied into it in two steps (`tmp = f(…); copy = tmp`), has no
                 value on the jump's path, so nothing of it is released there.  A result held
                 in a store is DELIVERED as the call would deliver it: through the place the
                 scope pass hands to the `return` — the `&text` buffer, the return buffer,
                 the `__ret_N` temporary, the join's two-step `tmp = E; x = tmp`, where `x`
                 may be the author's own text or record local that a `return x` made the buffer — which the
                 final arm writes, while the jump's path writes nothing (a `Set` on such a
                 place would release what it holds).  So is a tuple read out of the record the
                 call answers and put together again for the `return`: the call in it is the
                 tail call.  An ORDINARY CALL, with
                 `warning[tail-call-not-jumped]` (@C155) at the call — and for a generic at
                 each INSTANCE — naming the variable, the cost and the cure: a tail
                 self-call in a frame the jump cannot reuse — an argument that MAKES a
                 value (a call, a literal, an operator result) or names a local the jump
                 releases, a text or `&` parameter handed anything but itself, a copy the
                 frame holds handed on by one tail call and another value by another, or
                 handed to another parameter (a swap of copies, which needs a move), a
                 copy the jump cannot hand on (a tuple's, which brings its own backings), a
                 `&` local, a result of
                 another kind (a tuple holding a tuple or a closure, a closure), a
                 generator, a `parallel` block or a closure in the body.  It is never left a call silently: a
                 lowered body the jump cannot read keeps the call with the same warning, at
                 the function.  A self-call whose value is
                 bound to a local before it is returned (`r = f(…); r`) is not in tail
                 position: a call.  Two readers of a body learn the loop: `(O-Oracle)` reads
                 the jump's pointer writes as definitions (a parameter swapped there is one
                 of several caller stores, as the call's swapped argument made it) and a
                 `Loop` in tail position as no value site (the returns inside it are).
```

**In words.** Applies in: the IR phase, both backends, every lane.  The recursion a compiler's
loops are written as — a cursor and an accumulator carried through a self-call — runs to any
depth instead of stopping at `MAX_CALL_DEPTH`; the value is the recursion's own, because the
arguments are all read before any parameter is rebound.  Unlike `(R-InlineLeaf)` it does not
step aside for an `open_world` program or a coverage run: the depth a program reaches is a
property of the language and not of the lane, so an `--interpret` run, a `--native` semantics
run (which ships the live tier and is therefore `open_world`), a shipped binary and `loft test`
must agree on it.  A live flip reaches a tail-recursive function at its next entry from
outside, as it reaches a `while` loop; coverage still sees the function entered by the call
that starts the recursion.  A local held in a store is no obstacle: the body declares it
afresh on every iteration, so the jump runs the scope pass's own releases for it — the ops
that follow the `__ret_N` temporary or the void body's last statement — after the arguments
are read.  A parameter held in a store is a pointer the frame never owned, so a tail
call that passes it through — itself, a sibling parameter, a projection of one — rebinds the
pointer exactly as the call would, and a swap of two such parameters is two pointer moves.
What stays a call is what a call does not do either: an argument the frame MAKES (a call's
result, a literal, an operator result) would have to be handed into the frame's ownership; a
local as the argument is released by the jump under its own pointer (a parameter is never
rebound, `(F-ParamNoAssign)`, so none holds a store this frame owns); a text parameter handed another text has no pointer move (a text's
assignment owns), so a swap of two text parameters (`pick<text>`) stays a call where `pick<S>`
jumps — the one clause left (loft-lang/plans#202 P5b).  Those shapes stay ordinary calls and
are WARNED (@C155): the warning in the parser — for a generic at each instance, since the
template cannot decide a type variable — and the pass share `tail_frame::admit_frame`, so every
tail self-call that compiles without the warning jumps; `r = f(…); r` is the spelling that
keeps a call on purpose.  A result held in a store needs no runtime check: the scope pass already
delivers it through a place the final arm writes (`___acc_N = E`, `__retbuf`, `__ret_N`, the
join's `tmp = E; x = tmp`), so the jump's arm writes nothing and the caller reads what the call
would have put there.  What the caller then OWNS is the ownership oracle's answer about the
callee, and the oracle reads the loop as it read the recursion: a pointer write (`OpPutRef`) is a
definition, so a parameter swapped at the jump may hold any of the caller's stores and the caller
copies (`(O-Oracle)`, loft-suite 1888); a `Loop` in tail position is no value site.  `LOFT_NO_TAIL_SELF=1` keeps the calls;
`LOFT_TRACE_TAIL_SELF=1` names each rewrite and each decline, and the census (`make
rewrite-census`) records the admissions and the declines by reason.

### A value's range removes the operations it makes redundant

```
  (R-MaskRange)  Inside an inlined body: `e & m` with `m = 2^k - 1` is `e` when `e`
                 provably lies in `0 ..= m`; and `{t = x / c (nullable); if t is not
                 null then t else d}` is `x / c` when `x` converts a ranged — hence
                 non-sentinel — integer and `c` is a finite non-zero literal.  The facts
                 are `(R-Range)`'s, carried statement by statement through the body: each
                 assignment ranges its local from the facts before it, so a local that
                 reads itself (`hx = (hx ^ (hx >> 13)) & m`) is ranged at each step; an
                 `if` keeps only what both arms agree on.  It extends `(R-Range)` by one
                 operator, for both backends: `a ^ b` over two non-negative ranges lies in
                 `0 ..= 2^k - 1`, `2^k` the least power of two above both maxima.
```

**In words.** Applies in: the IR phase; the xor clause also widens native's plain operators.
**A range inside `0 ..= m` is not enough for any `m`**: `5 & 6` is `4`, so only an all-ones
mask is the identity on its range.  The fallback needs the NON-NULL proof, which a value built
from a parameter never has (@C80) — inside `seed_hash` alone it stays; after the inline, with
literal or ranged arguments, it goes.  `LOFT_NO_MASK_RANGE=1`.

### A value read once, right after it is written, is not stored

```
  (R-SingleUse)  An inlined body's last assignment `x = e`, to one of its fresh locals,
                 followed by the body's result reading `x` exactly once and as the first
                 thing that result evaluates: the result reads `e` in place of `x`, and
                 the store and the load go.
```

**In words.** Applies in: the IR phase.  "First" means no operator completes before the
read, so moving `e` crosses no effect; the fresh local is read nowhere outside the body.
A result that reads the local twice keeps it (substituting one read would leave the other
reading the value before).  `LOFT_NO_SINGLE_USE=1`.

**The statement clause** (`single_use::rewrite_program`): outside an inlined
body, a comprehension's element temporary `_comp_N` — assigned once, read once in the whole
function, never captured — whose value is pure (operators over locals and literals,
`same_read::pure`) is moved into the next statement's read when everything that statement
evaluates before the read is pure too.  A store and a load per element go.  The purity clause is
load-bearing: dropped, an element computed by a function that appends to a log moved as well —
the pin caught it.  `LOFT_TRACE_SINGLE_USE=1`.  Guards
`tests/scripts/a-comprehension-element-goes-straight-into-its-push.loft`,
`tests/single_use.rs`.

### A power-of-two scale folds into a literal divisor

```
  (R-ScaleFold)  Inside an inlined body: `x / c * m` (either operand order of the product)
                 and `x * m / c`, with `x` an integer conversion, `c` a finite non-zero
                 float literal with `|c| < 2^1021` and `m` a power of two of at least 2,
                 are `x / (c / m)` when `c / m` is exact and normal.  Then neither form
                 passes through a subnormal, and both round the one quotient `x·m / c`
                 once: scaling by a power of two is exact and commutes with rounding.
```

**In words.** Applies in: the IR phase; native gains too, because LLVM folds `fmul (fdiv x,
C1), C2` only under `reassoc`, which loft never grants.  It is not reassociation: `acc + (y -
1.0)` into `(acc + y) - 1.0` rounds differently and stays.  Checked bit-identical over the
hash's integer range; and the subnormal exclusion is real — an `x` whose quotient lies a
quarter grid step past a subnormal point answers `0x0.8000000000000p-1022` as `x / c * 2.0`
and `…0001p-1022` as `x / (c / 2)` (random samples miss it; a constructed one finds it).
`LOFT_NO_SCALE_FOLD=1`.

**Guards.** `tests/scripts/a-leaf-call-inlined-answers-what-the-call-answers.loft` (values,
both backends, the cells where each rule must NOT fire beside those where it does);
`tests/leaf_inline.rs` (which rule fires on which cell, read off the trace; every switch; the
hash loop calls no leaf); `leaf_inline::tests` (the fold never answers an overflow or the
sentinel; the scale fold's conditions).

### A constructor's call is its literal

```
  (R-CtorLiteral) A call of a CONSTRUCTOR — a function whose body is its return buffer's
                 mint followed by a literal group that writes every field (a scalar field
                 from operators over scalar parameters, a vector field's zero, a vector
                 parameter appended whole into its field), answering the buffer — at a
                 statement `x = ctor(args)` that is x's only assignment, is replaced in the
                 IR by that literal over `x`: `x` declared null and minted with the
                 callee's type, each write copied with the parameters read as their
                 arguments.  A vector-literal argument is built IN ITS FIELD — the
                 literal's pushes retargeted at the field, its own buffer left unminted —
                 and a vector-variable argument is appended whole, as the callee did.
                 Admitted where the record holds a vector field (a record of scalars
                 travels as a value record, `(R-ValueRecord)`, with no store to remove);
                 where, inside a loop, `x` is a loop record of the REWRITTEN body
                 (`(R-LoopRecord)`'s refill clause — otherwise the literal mints a store
                 every pass where the call reused a pooled one), decided by rewriting the
                 body, reading its loop records and restoring the call at each site whose
                 local is not one; where every argument is an operator expression over
                 variables and literals (no store read, no call), a vector literal of such
                 elements, or a vector variable, none reading `x`; where `x` is a plain record local,
                 not a parameter; and where the call's pooled return buffer is mentioned by
                 nothing but its declaration, its prep and its frees — the prep goes, the
                 target's free that skipped the buffer frees the target, and the buffer's
                 free that skipped the target goes.  Not in an `open_world` program, nor in
                 one compiled for a run that observes function entries.
```

**In words.** Applies in: the IR phase, both backends.  The call built each vector argument
in a store of its own and the callee copied it whole into its result — the copy a Rust move
does not make; the literal builds it where it lives, and in a loop the literal form is a
`(R-LoopRecord)` whose vectors are kept across passes (its refill clause).  The argument
condition is what makes the interleaving exact: the callee's writes now run between the
argument evaluations, so an argument may read nothing a write can change and do nothing a
reordering could expose.  A literal of at most eleven elements drops its reservation — the
first push claims as much, and a kept vector already has its record.  The loop-record
condition is what makes the rule profitable rather than only sound: a constructor called in a
loop whose result is copied out stays a call.  `LOFT_NO_LOOP_RECORD` or
`LOFT_NO_LOOP_RECORD_REFILL` therefore keeps every call inside a loop as well.
`LOFT_NO_CTOR_LITERAL=1` keeps every call; `LOFT_TRACE_CTOR_LITERAL=1` names each rewritten
call, each declined call site and each declined `*_new` constructor.  Site:
`ctor_literal::rewrite_program`.

**Guards.** `tests/scripts/157-a-constructor-call-builds-its-literal-in-place.loft` (values
and a live-record count, three modes); `tests/ctor_literal.rs` (which sites are rewritten and
which keep the call, read off the trace; every switch; the store falsifiers).

## Proposed — the next eliminations, by reach

### A result field no caller reads is never computed — PROPOSED

```
  (R-DeadResult) a call f(args) whose result R, a record, the caller reads only through
                 a set L of its fields (the LIVE fields; any other use of R — a copy, a
                 hand-off, a store, a return, a reference comparison — declines) may
                 call the twin f__L, in which every write of a field outside L is
                 dropped together with each computation whose value only a dropped
                 write reads.  DEAD is found backwards over f's body: a value is dead
                 when every read of it is dead; a dead value's construction (a mint, an
                 append to a vector only dead values reach, a call whose result is dead)
                 is dropped; and a recursive call whose result the twin reads only
                 through L calls f__L, so the recursion closes over the twin.
                 Admitted when ALL of:
                 (1) a dropped computation has no effect but building its value: no
                     output, no write to a store a live value or any caller reaches, no
                     native or bridge call, no yield, no `par`;
                 (2) a dropped computation cannot REPORT a fault: no operation whose
                     fault is logged, or answered as a value something live reads (a
                     division, a checked conversion, a parse).  A fault the plain form
                     reports is observable, and no rewrite changes what a fault shows
                     (@C120);
                 (3) every test, loop and branch stays as written: only statements whose
                     values are dead are dropped, never a condition, so the live fields
                     and termination are the plain form's;
                 (4) one twin per live set: L is the same at every call to f__L.
                 The twin answers R with each dead field at its default; no caller reads
                 one.  Declines: any use of R but a read of a field of L; a dead value
                 read through a holder the analysis cannot follow.
```

**In words.**  `pa_decode_ok(frame)` is `decode(frame).ok`: the decode builds the whole value
tree — every text, byte string, entry and map — and the caller reads one boolean.  The
`ok` and `next` fields of `read_value`'s result decide every refusal and every position, and
none of them reads `value`, so the twin `read_value__{ok,next}` builds nothing and walks the
same bytes with the same tests.  (1) and (2) are what "nothing observable is lost" means in
loft: an effect, or a fault the program would have reported.  (3) is what keeps the result:
the twin takes every branch the plain form takes.  It is the validation half of
`(R-DecodeView)`'s structure clause and a rule of its own: any caller that reads a status out
of a builder's result — a parser asked only whether input parses — is the same shape.
On `check_request` itself `(R-PureReuse)` already folds the two decodes into one whose `value`
is read, so this rule reaches it only as that clause's validation step.  Switch
`LOFT_NO_DEAD_RESULT` (planned); falsifier: under `LOFT_HOIST_VERIFY=1` the plain call runs
beside the twin and every live field is compared.  Priced in worklist.md: a validation walk
in place of the decode it guards is −5 % of `check_request`, and with the structure clause
−65 %.

### A call repeated on the same input answers its first result — PROPOSED

```
  (R-SharedCall) two calls f(a1..an) at sites S1 and S2, S1 reaching S2 on every path
                 to S2, with the same arguments — the same variables, or the same pure
                 expressions over them — answer the same value, and S2 reads S1's
                 result instead of calling f, when ALL of:
                 (1) f has no EFFECT: it writes no store its caller or any other holder
                     reaches (a store it mints and answers is its own), and makes no
                     output, native or bridge call, yield or `par`;
                 (2) f cannot REPORT a fault: the plain program reports a fault once per
                     call and the shared form once in all (@C120) — no logged fault, no
                     fault answered as a value;
                 (3) f's answer depends only on its arguments and what they reach: no
                     global it reads is written between S1 and S2, and it reads no
                     clock, random source, file or socket;
                 (4) no argument, nor anything an argument reaches, is written between
                     S1 and S2 — the proof (R-DecodeView)'s (1) makes for its frame;
                 (5) every site reads the result as a VALUE: no site writes it, links it
                     or hands it to a callee that writes it; a site that would is given
                     its own call, or a copy where a copy costs less than the call.
                 The sites may sit in different functions: a WRAPPER — a function whose
                 body hands its parameters to f and answers f's result or a field of it
                 (`pa_decode_ok(b)` is `decode(b).ok`, `pa_decode(b)` is
                 `decode(b).value`) — is seen through, so two wrapper calls in one body
                 share the call they wrap, and the holder is a local of that body.  The
                 result lives from S1 to the last site that reads it and is freed there,
                 as that site's own result would have been; its live set
                 ((R-DeadResult)) is the union of what every sharing site reads.
                 Declines: any of (1)-(5) unproved; a site in a loop whose argument the
                 loop changes; a recursive f's call to itself.
```

**In words.**  A program that inspects one result several times often computes it several
times: a plugin that reads a request's three fields decodes it three times.  `(R-PureReuse)`
is this rule's narrow case, built: two projection wrappers of one effect-free function on
the same argument variables, in one block, with nothing between them that writes — which is
why `check_request` decodes its frame once.  This rule widens each of those limits: the
sites may sit in different statements and branches (S1 reaching S2 on every path), there may
be more than two, an argument may be a pure expression, and a site may read the result
other than through one field.  When the
routine has no effect, cannot report a fault and its input has not changed, the second call
can only answer what the first answered, so it may read that answer instead.  (1)-(4) are
"the second call can observe nothing the first did not", and (5) keeps the shared result a
value: no site can change what another reads.  It changes WHEN memory is held — the result
lives from the first call to the last read rather than being built and dropped twice — and
the program states nothing about that, so the rule may choose it.  Together with
`(R-DeadResult)` it is the general form of "compute each result once, and only the parts
that are read", for any number of inspections; `(R-DecodeView)`'s structure clause is the
narrow case of a value inspected once and never built.  Switch `LOFT_NO_SHARED_CALL`
(planned); falsifier: under `LOFT_HOIST_VERIFY=1` S2 calls f again and compares the two
results field by field.  Not priced: no measured row repeats a call that `(R-PureReuse)`
leaves standing.

Found measuring what still keeps six routines near 100× native; ordered by how
many programs they reach, not by those six (the owner: *improve all loft scripts as
much as possible*).  Each carries **PROPOSED** until a site implements it; the two runtime
rules are priced before they are built.

### The fast-or-checked choice is made once per run

```
  (R-FastTable)  The stack access mode (`State::fast_stack`: the direct path,
                 or the checked path every debug instrument needs) is fixed for a run, yet
                 every push, pop and local read tests it.  Each operator body is compiled for
                 both modes (generic over a `const bool`) into two operator tables, and the
                 dispatch loop takes the one matching the run's mode.  The same operators,
                 never a new one; the mode never changes while a table is in use.
```

**In words.** Sites: the fill generator (`create::generate_code_into` writes each op as
`fn op<const F: bool>` and respells its stack accessors `get_stack_m::<F, _>` and siblings, and
emits `OPERATORS` and `OPERATORS_FAST`, both `static`) and `State::op_table`, which the lean
dispatch loop asks once.  Other loops dispatch `OPERATORS`, whose accessors decide at run time
and are valid in every mode; ops that are `State` methods keep the runtime test.  Built
Measured: −4.7 % instructions, −5.2 % cycles at the geomean over 17 benches (pinned layout);
the bound measured by deleting the test was −8.2 %, the rest is the doubled operator code —
`07_string_build` moved +4.9 % in cycles with −0.3 % in instructions.  Guards
`tests/fast_table.rs` (under the stack census the operators still write through `put_stack`:
92.6 % of the writes, 6.6 % with the direct path planted into the checked table; the direct
and checked paths answer alike) and `state::fast_table_tests` (the table follows the mode;
caught the fast table planted into every run).

### A frame reserves its stack once

```
  (R-FrameHeadroom) Codegen records each function's highest stack position (the frame-
                 relative position `remember_stack` sees at every op), and the room a frame
                 needs is that plus a 256-byte margin (`State::frame_headroom`, shared with
                 `par` workers).  Every frame enters through `State::push_frame`, which grows
                 the stack store, once, to the frame's base plus that room; the direct-path
                 push (`put_stack_m::<true, _>`) tests no capacity.  Every other push — the
                 checked path, and the `State` methods (a call's return address, a native's
                 result) — keeps its test.
```

**In words.** Sites: `State::record_frame_headroom` (at the end of `def_code`),
`State::push_frame` (the one site a `CallFrame` reaches `call_stack`), `put_stack_m`.  The
lean loop never runs under live reload, whose redirected function would carry another's
height.  The capacity compare was 18 % of the samples inside `get_float`.  Falsifier
**`LOFT_HEADROOM_VERIFY=1`**: the lean loop's stop flag is held set, so its cold path runs
after every op and checks the stack top against the running frame's room and the room
against the buffer — free when off.  The value cells cannot see a missing room on their
own: the store grows by 7/3 when it grows, so a push past the room usually lands in slack.
Guards `tests/scripts/a-frame-never-pushes-past-the-room-its-entry-made.loft` (a 100-deep
right-nested sum, position 608, atop a recursion 1500 deep and in a `par` worker) and
`tests/frame_headroom.rs` (only `push_frame` pushes a frame; the guard program under the
falsifier).

### A forward walk over a vector the body cannot resize is a counted loop

```
  (R-ForwardWalk) `for p in v`, walking forward, over a vector the body cannot resize,
                 runs as the counted range's loop: the length is read once before it, the
                 iterator is an `Iter range` block over the same `p#index`, the element
                 read — the reference, or a scalar's value read over it — opens the body,
                 and the `index < 0` test, which only the reverse step can make true, goes.
                 "Cannot resize", by shape: the walked vector (the source local and the
                 walk's `_vector_N` handle) appears in the body only as a direct argument of
                 an element read or of the length; neither they nor `p#index` is assigned;
                 no closure captures the source and the body calls nothing through a
                 reference; and when the source is a parameter, nothing in the body
                 receives a `&` parameter, which the caller may have passed the same vector
                 as.  Appending to the walked vector is refused by the compiler already.
                 FIELD CLAUSE: the source may be one field of a record local or parameter,
                 `for p in d.f`, under the body check of `(R-InRange)`'s field clause — `d`
                 named only through its fields (another field `d.g` in any role), never
                 assigned, handed whole to a call or captured, no vector local viewing `d`
                 used — with the walk's own handle held to element reads.  A record
                 parameter whose type holds scalars only (no vector, text or reference at
                 any depth) is not one that may be `d`: it owns no vector to resize.
                 COMPREHENSION CLAUSE: a comprehension's walk over its source, `[for p in v
                 …]`, is the same walk — the handle, `p#index = -1` and the loop among the
                 comprehension's own statements — under the same body check, and is counted
                 the same way; it carries no reverse-step test, since a comprehension cannot
                 `#remove`.  A walk `(R-Stream)` fused into it is part of its body.
```

**In words.** Site: `forward_walk::rewrite_program`, after the scope pass, re-laying out the
frame of each function it changes.  The length is
re-read today because `x#remove` shrinks the vector and steps the index back; the conditions
are exactly that no such write can reach the vector.  The `&` clause is load-bearing: without
it `both(w, w)` — a `const` parameter walked while the body appends to a `&` one — ran two
rounds instead of five and answered wrong with no diagnostic.  A result buffer the scope pass
promoted to a parameter is not a `&` parameter and does not decline (the caller fills it from
its own work buffer).  Native's held-base record address (`@FR-R-RecPtr`'s base clause) read
only the walk's own iterator, so it learned the counted form too (`hoist::element_binding`:
the element binding at any index local — the clause checks the index against the held length
itself); without it `entity_tick` ran +52 % and `record_walk` +28 % on native.  Built
Measured: the record walk −11 % instructions and −7.5 % cycles interpreted; on native
`record_walk` −12.7 %, −2.0 % at the geomean over benches 14 and 16 (the routines that moved
up hold no rewritten walk — emitted code placement).  `LOFT_NO_FORWARD_WALK=1`, `LOFT_TRACE_FORWARD_WALK=1`.  Guards
`tests/scripts/a-walk-the-body-cannot-resize-is-a-counted-loop.loft` (counted walks and the
walks that must keep re-reading, both backends) and `tests/forward_walk.rs` (which walk is
rewritten, read off the trace; the cells with the rewrite off).

**The field clause.**  `get_cell`'s chunk scan, `for c in self.chunks`, re-read the length and
tested the index below zero every element, and its counter ran checked under a fault flag (the
range proof cannot bound a walk counter whose end it re-reads).  Admitted, the scan is the
counted loop the local form gets: hex_world `get_cell` on the ship lane 3.23× → 1.73× (clang),
2.84× → 2.03× (gcc-16).  It declined at first on the routine's hidden `Cell` result buffer, a
record parameter; the scalar-only exemption, shared with `(R-InRange)`, is what admits it.
Guard `loft-suite/rules/rewrites/R-ForwardWalk/a-walk-over-a-field-reads-its-length-where-the-body-can-change-it.loft`.

### A vector built only to be walked once is not built

```
  (R-Stream)     A vector that a comprehension builds and ONE forward walk then reads, and
                 that nothing else names, is not built: the walk's body runs where each
                 element would have been pushed, its element bound to the pushed value.
                 `[for …]`, `map`, `filter` and `reduce` lower to such producers and walks,
                 and so does `for x in` over any of them, so a chain runs as one loop; the
                 rule names no combinator and applies wherever the shape is.  The shape:
                 - PRODUCER: `V = {comprehension}`, whose result `R` receives one push of a
                   scalar (`OpPushInt` and its kin), the LAST statement of a loop that lies
                   in no other loop of the comprehension — or one RECORD APPEND of a built
                   record `B` (`E = OpNewRecord(R, …)`, `OpCopyRecord(B, OpGetField(E, 0,
                   tp), …)`, `OpFinishRecord(R, E, …)`), the loop's last three statements or
                   those followed only by one free (`OpFreeRef`, `OpFreeRefIfDistinct`: of
                   `B`, or of the copy `B` was lifted into);
                 - WALK: next, `V#index = -1` and the walk over `V`, its element read the
                   same scalar kind (`OpGet<T>(OpGetVectorNullable(V, size, i), 0)`), or for
                   a record append the element itself (`OpGetVectorNullable(V, size, i)`);
                 - `V`, `R` and the walk's index are named nowhere else: not in the walk's
                   body, not after it.
                 ORDER.  Staged, every producer turn runs before the first walk turn; here
                 producer turn k+1 runs after walk turn k.  No program can see the
                 difference when the walk's body is LOCAL: it reads only the element,
                 scalar variables the producer never sets and variables it sets itself;
                 it sets only variables the producer never names; its one store write is
                 a push into the result of a comprehension that encloses the pattern; and
                 it calls only operators that neither write a store nor raise — reads,
                 comparisons, the arithmetic that does not divide, the widening
                 conversions, a division only by a non-zero literal — since a fault, too,
                 would move to between producer turns.  A `break` the walk takes leaves
                 the push's loop, skipping producer turns, so it is admitted only when the
                 producer is local as well: it calls only such operators, and writes only
                 `R`, its store and variables named nowhere outside it — judged by what
                 each operator does, never by the shape of the place it writes.  A
                 `continue` ends the push's turn, of which the push was the last
                 statement.  Anything else keeps the vector.
                 `R` is still made, empty: the store records see the same stores.
                 A RECORD element is bound to a VIEW of `B` — `OpGetField(B, 0, tp)`, the
                 projection a record view is spelled in, its deps naming `B` (`@FR-O-Borrow`)
                 — and the append's three statements go; the free stays, after the walk's
                 body.  The walk reads `B` in the turn that built it, as the staged walk read
                 the copy, and a local walk only reads: it keeps no element past its turn
                 (binding one names a variable that is not a scalar), so the free cannot reach
                 a record the walk still names.  A helper whose small record answer is handed
                 over as its fields (`@FR-R-ValueRecord`) builds no `B`, and keeps its vector.
                 WALKER CLAUSE.  A walk inside a called function reaches the rule through
                 the call.  A function `f` is a WALKER of its parameter `p` when `p` is a
                 `const vector` of scalars that `f`'s body names in exactly one place, the
                 source of one forward walk (`for x in p`, which binds `X = p` before the
                 walk), and `f` has a loft body that does not call `f` again, yields
                 nothing and returns only as its last statement.  A
                 call `f(…, A, …)` whose argument for `p` is a comprehension the call alone
                 names is replaced by `f`'s body over fresh caller locals — every other
                 argument bound first, in order, as the call bound it, a `null` default as
                 its parameter's typed null (a value type's sentinel; any other type
                 keeps the call) — with `V = A` placed right before the walk; the rule above then decides the fusion as
                 for any producer and walk.  The call is replaced only where that fusion
                 is then admitted, and only when no program can see the producer move from
                 before `f`'s first statement to its walk: the statements of `f` before the
                 walk and the arguments after `A` call only the operators a local walk may
                 call, and — unless the producer is local (it writes nothing outside
                 itself) — read no stored data and no variable the producer names.  A
                 parameter that is not a scalar names the caller's value, as the call's
                 does: its argument is read in place, so it must be a plain variable the
                 producer does not name and `f` never assigns; a copy would be a store
                 the scope pass never frees.  The clause names no
                 function: `sum` and a program's own reduction reach it alike (`sum_by`'s
                 walk calls its key function, so its walk is not local and it keeps its
                 vector).  A declined copy is dropped whole: the call and the caller's
                 variables stay as they were.
                 A walker by index (`for i in 0..len(p) { … p[i] … }`) is not one.
                 Switch `LOFT_NO_STREAM=1`; `LOFT_TRACE_STREAM=1` names each walk fused or
                 kept, and why.
```

**In words.**  A comprehension walked at once by a `for`, a fold or a called walker is its
own loop over a fresh vector (`@FR-I-Comp`, `@FR-I-Reduce`); that vector exists only to hand
elements from one loop to the next.  A chain of `map` and `filter` is one walk by its own
rule (`@FR-I-Map`, `@FR-I-Filter`) and leaves no vector here to remove.  The rule removes that hand-over and nothing else:
the producer's turns, the walk's body and their effects stay what they were, in an order no
local walk can tell apart.  Site: `opt::stream::rewrite_program`, after the constructor
literals and before `(R-ForwardWalk)`, bottom-up so a chain fuses stage by stage; it lays out
the frame of each function it changes again.  The walker clause brings a called function's
walk to its call, so `sum([for …])` and a program's own `total([for …])` fuse as the loop they
mean.  A record element is read in place: the record each turn builds is the one the walk
reads, so a comprehension of records costs its records and no vector or copy.  Not reached yet:
a walk by index (`for i in 0..len(V) { V[i] }`), a text element, and a chain whose outer
comprehension fills a buffer the function is handed.  Guard `tests/stream_fusion.rs` over
`tests/scripts/a-vector-built-only-to-be-walked-once-is-not-built.loft`: every case answers the
staged answer on every backend with the rule on and off, and the trace names exactly the walks
fused and kept.

### A generator one loop makes and walks runs as that loop

```
  (R-GenInline)  A generator that one `for` makes and walks, and that nothing else names,
                 is not made: its body runs where the loop stood, and the loop's body runs
                 at the `yield`, its element bound to the yielded value.  The shape, in one
                 statement list: `G = gen(args)`; later the loop whose first statements are
                 `x = OpCoroutineNext(G)` and the exhausted test, standing in that list or
                 in the block a `for` over a named cursor makes (`c = gen(args); for x in
                 c`); and `OpFreeRef(G)` where the scope pass released it.  `G` is named
                 nowhere else, so no program can step, peek, count or hand on the cursor.
                 ORDER.  A generator runs from one `yield` to the next between two turns of
                 the loop that walks it; here the same statements run in the same order, in
                 one frame.  The arguments are bound to fresh locals where `G` was made, in
                 their order.
                 SCOPE.  The loop's body at the `yield` stands in a block of the LOOP's own
                 scope: its locals were declared in that scope and end with that block, once
                 for each item, as they ended with each turn of the loop (`(B-Scope)`).  The
                 generator's own blocks and locals take the scope the loop stood in.
                 The CALLEE is admitted when what it holds needs no release: it is a loft
                 function (the chain may name one twice, `filter(filter(c, f), g)`); its
                 parameters are numbers, functions and cursors; it yields a number, at ONE
                 statement
                 (a statement of a block, a loop or an arm of an `if`); it frees nothing
                 but a cursor parameter; and it neither sets its cursor position nor holds
                 a parallel or raw statement.  Its `return` is the end of the walk.
                 A FUNCTION parameter whose argument is a function by number, and which the
                 callee only calls, is called directly; any other is bound as a value.
                 CAPTURE.  So is one whose argument is a closure made in place (`|x| { x *
                 2 + k }`) that captured VALUES alone — numbers and texts, each a copy
                 in its record: the closure is bound where `G` was made, as any function
                 value is, so its record lives as every closure's does, and each call
                 through the parameter calls its function by number with that record.
                 Such a call reaches no vector the loop walks and no record it reads.  A
                 record, a vector, or a variable the callback changes is captured as a
                 reference; what a write through one reaches is no fact of the call, so
                 that closure stays a function value, whose every call counts as
                 writing.  Switch `LOFT_NO_GEN_CAPTURE=1` for this clause alone.
                 A CURSOR parameter the callee walks in one loop outside every other loop,
                 and names nowhere else but its release, whose argument is itself an
                 admitted generator call, is inlined the same way: a chain becomes one
                 loop.  Any other cursor argument must be a call (a fresh cursor, never a
                 variable another holder shares) and stays a cursor; the callee's own
                 release then has to run, so the site is admitted only when the consuming
                 body cannot leave the loop early and the callee has no early `return`.
                 VECTOR CLAUSE.  A parameter that is a vector of numbers, of texts or of
                 plain records, which the callee never assigns and whose argument is a
                 variable of the caller or a field of one (`d.items`, `r.shelf.items`), is
                 that place, read where the
                 generator read its parameter: the generator's walk over it becomes a walk
                 of the caller, judged with the loop's body like a `for` the program wrote
                 (`(R-WalkPlain)`, `(R-ForwardWalk)`), and the position the generator
                 noted for its cursor is not noted, since no cursor is made.  The clause
                 is taken before the walks are decided and the scope pass places the
                 releases, so the loop's body may name the vector: an append, a removal or
                 a write the body makes is followed as in any walk of the caller
                 (`(I-Position)`).  At such a site every function argument is a function
                 by number and every cursor of the chain is inlined; a source a write can
                 replace under the walk is already its copy there (`(I-Replace)`).
                 An argument that is a CALL (`f(x) as iterator<T>`) is bound, where the
                 generator was made and in the arguments' order, to a fresh local, and
                 that local is the place: it views the buffer of the caller the call
                 delivers its answer into, as `t = f(x)` binds `t`.  A call whose answer
                 may be null, or views anything but such a buffer, keeps its cursor.
                 VIEW CLAUSE.  Under the vector clause the item may be a text or a plain
                 record (never a nullable one).  `(G-Own)` has a `yield` of an existing
                 value place a COPY; the copy is not made where no program can tell it
                 from the element the walk reads (`(B-View)`, `(R-CopyView)`): the
                 generator yields, as it is, the element of its walk of the vector or the
                 item of a cursor it walks in place, and the variable that receives it —
                 the loop's own, and at each generator of the chain the one its walk of
                 the cursor binds — IS that variable.  A TEXT item is then the value the
                 walk read at its step, as in a `for` the program wrote, where the
                 receiver reads it only as a text value (`(R-TextBorrow)`'s question).  A
                 text that is no such element — one the generator builds (`yield f(x)`),
                 or one the receiver does more with than read — is bound at the `yield`
                 as a number is: the receiver's variable owns the copy `(G-Own)` places.
                 A RECORD item is then a view, where (1) the receiver only reads it — a
                 field read, through inline sub-records; the SOURCE of a copy (`keep +=
                 [r]`, the element a comprehension builds from it); the bind, once, of a
                 second name for it (`_comp = { r }`), of which the same is asked; or an
                 argument to a loft function that writes nothing through that parameter
                 and answers a number, a text or nothing (a text is at most the value of
                 a text field, which a field read answers too) — and (2) nothing a turn
                 runs, in that receiver or in any receiver around it, can change, move
                 or free a record of the item's type: every operation there whose heap
                 operand's TYPE can reach it only reads, and every loft function handed
                 such an operand writes nothing through it; a call through a function
                 value and a `yield` count as writing.  One operand is not judged by its
                 type: a place an OPERATION of the consumer's own frame writes in a
                 store of ANOTHER OWNER — a local, or a field read rooted at one, whose
                 every dependency ends at a local that owns its store, none at a walked
                 vector, at anything one depends on, at the item or at a parameter.  Two
                 owners an activation holds never share a store (`(R-CopyView)`'s walk
                 clause), so that write cannot reach the walked vector: a chain
                 COLLECTED into a vector (`k = v.filter(p)`, `d.kept = d.rows.filter(p)`,
                 `v += v.filter(p)`: each builds a fresh vector first) reads every
                 element where `v` holds it and copies it once.  The function's own
                 VECTOR result buffer is such a place too, though it is a parameter:
                 a caller never hands a buffer one of the call's other arguments
                 reaches (`(O-Buffer)`), so a chain that IS the function's result
                 (`fn odd(v: vector<P>) -> vector<P> { v.filter(p) }`) reads `v` in
                 place as well.  So is the text buffer the function answers into (`out
                 += s`), and a `&text` parameter of the program's is not: it may name a
                 text of the item.  A record buffer is not: it may be the record a
                 by-value parameter names (`(H-CopySelf)`).  (2) is asked for a
                 vector of records whatever the generator yields: its own walk views
                 each element.  A site that fails keeps its copy, and with it the
                 generator.
                 A call through a function parameter, made by number, hands over the
                 text buffers its target declares; the call through the value handed
                 over those of the widest function of its signature.
                 JUMPS.  A `break` of the consuming loop leaves the generator's loops and
                 the rest of its body; a `continue` ends the turn at the `yield`; a jump to
                 a loop around the site, and a `return`, leave as they did.  Nothing the
                 generator held is skipped by them: an admitted callee holds no store.
                 Anything else keeps the generator.
                 Switch `LOFT_NO_GEN_INLINE=1`; `LOFT_TRACE_GEN_INLINE=1` names each site
                 inlined or kept, and why, and each callback called with its record.
```

**In words.**  A step of a generator is a call through the generator table: its frame is
loaded, run to the next `yield` and saved (`@FR-G-Next`).  Where one loop is the generator's
whole life, none of that can be observed, and the generator is the loop it describes.  The
standard library's `map` and `filter` over a cursor (`@FR-I-Map`, `@FR-I-Filter`) are such
generators, so a chain — over a generator, or over a vector, whose `map` and `filter` are
those generators over its cursor — is one loop that builds nothing between its stages.
Site: `gen_inline::rewrite_program`, after `(R-Stream)`; it lays out the frame of each
function it changes again.  The vector clause is `rewrite_program_early`, in the parser's
`after_pass2` between the isolation of replaced sources and the walk decision: the standard
library's cursor over a vector (`v as iterator<T>`, `@FR-I-Cursor`) is such a generator, so a
chain over a vector one loop owns is the counted loop over that vector, with no cursor, no
registered walk and no copy.  Under the view clause the same holds for a vector of records or
of texts: `for r in filter(ps as iterator<P>, keep) { total += r.b }` reads each record where
`ps` holds it, as `for r in ps { if keep(r) { total += r.b } }` does, and the trace says of a
site that keeps its copy which condition it failed (`copies its item: …`).  Not reached yet:
a generator that holds a store of its own (a text or a vector local), a vector argument that
is a literal or an element read, a generator that yields at two statements, a record
the generator builds (`map` to a record), and a record site that fails the view
clause, which stays a generator where it could be the loop with its copy.  Guards
`tests/coroutine_inline.rs`, `tests/coroutine_vector.rs`, `tests/coroutine_view.rs` and
`tests/coroutine_call.rs`: every
case answers the staged answer on both backends with the rule on and off, and the trace
names exactly the generators inlined and kept.

### A cursor notes its position only for a holder that can read it

```
  (R-CursorPlain)  A cursor made by `as` over a vector or a text notes, at every item, the
                 position `#index` answers and the item `#remove` takes.  `(I-Keep)` has a
                 holder read either only through a type that keeps it, and has no cursor
                 gain what its type does not keep.  So a fresh cursor (`v as
                 iterator<T>`, `rev(v) as iterator<T>`, `t as iterator<character>`) whose
                 RECEIVER is typed without `#index` and `#remove` is made by a generator
                 that notes neither: the same walk, the same items, the same order.  The
                 receiver is the parameter of the loft function the cast is an argument
                 of, or the variable of the program it is bound to.  A cast received
                 anywhere else — a generic parameter, a function value's argument, a
                 variable the compiler made, the header of a `for` — keeps its notes, and
                 so does a cursor over a slice.
                 Switch `LOFT_NO_CURSOR_PLAIN=1`; `LOFT_TRACE_CURSOR_PLAIN=1` names each
                 fresh cursor a receiver takes, and whether it notes.
```

**In words.**  `sum_all(filter(v as iterator<T>, p))` hands its cursor to `filter`, whose
parameter is `iterator<T>`: nothing in `filter`, or in anything it hands the cursor to, can ask
where the cursor stands or remove through it, so the cursor writes neither note.  A cursor
that one `for` owns is not made at all (`(R-GenInline)`); this rule is for the cursor that
stays a value.  Site: `opt::cursor_plain::rewrite_program`, in the parser's `after_pass2`
after the vector clause of `(R-GenInline)` and before the scope pass lifts a cursor argument
out of its call; the generators are `__cursor_vector_plain`, `__cursor_vector_rev_plain` and
`__cursor_text_plain` in `default/05_coroutine.loft`, instantiated by the cast beside the
noting ones.  Guard `tests/coroutine_plain.rs`: every case answers the staged answer on both
backends with the rule on and off, a receiver that keeps `#index` or `#remove` still reads
and removes, and the trace names exactly the cursors that note nothing.

### A yield writes to the frame what a later step reads

```
  (R-GenFrame)   A generator's C frame holds its locals between steps: a resume reads them
                 into C locals, a `yield` writes them back.  A `yield` writes a local only
                 where its field can differ from it and is read again:
                 - a PLAIN local (a number, a boolean, a character, a plain enum) is written
                   where it is LIVE after some `yield` of the body: read on a path from
                   there before it is set.  A set kills, any other mention reads, an `if`
                   joins its arms, a loop runs to a fixed point, a jump takes the set of its
                   target; a node the walk cannot order reads every variable it names, and a
                   `yield` inside one keeps every write.  An operand that suspends is
                   written ahead of its call, so the operands BEFORE it are read after its
                   `yield` and are live across it (`x += { yield i; 5 }` reads `x` on the
                   resume; `f(i, { yield i; 7 })` reads `i` there);
                 - a CURSOR or FUNCTION parameter the body only steps, tests, calls and
                   releases keeps the value the frame was made with, so it is not written —
                   unless a `yield` can follow its release, which would leave the field
                   naming a freed cursor for the frame's own release to free again;
                 - every other local (a text, a record, a tuple, a link) is written as before.
                 A temporary the writer makes for a cursor's step — its item, where that is
                 plain, and the end flag of `(R-GenStep)` — is written and read with no
                 `yield` between: it is a C local of the resume and no field of the frame.
                 Switch `LOFT_NO_GEN_FRAME=1`.
```

**In words.**  What a suspended generator is, is its frame; what a step changes of it is
usually one or two numbers.  The standard library's `map` and `filter` over a cursor change
nothing a later step reads, and write nothing at their `yield`.  Site: `c::body::gen_live`
decides, `FnWriter::write_gen` writes.  The interpreter keeps a frame as the bytes of its
stack span and moves them whole.  Guards `tests/coroutine_step.rs` and
`g_next_an_operand_before_a_suspending_operand_is_kept` in `tests/coroutine_matrix.rs`.

### A for over a cursor steps and tests it in one call

```
  (R-GenStep)    A loop that opens with `x = OpCoroutineNext(g, …)` and
                 `if OpCoroutineExhausted(g) { … }` over one cursor variable — every `for`
                 over a cursor — runs both as one call, `loft_gen_step`, whose answer the
                 test reads: the cursor's slot is found once.  The call does the step's
                 bookkeeping (`@FR-I-Keep`, `@FR-I-Peek`) only where there is some: before
                 the resume when the cursor was peeked, counts its items or holds a position
                 or remainder from its last step, and after it when the generator reached its
                 end or noted a position or remainder while it ran — its own note: each step
                 keeps the note of the step around it.  The test
                 reads the step's answer only in the statement right after the step; anywhere
                 else it asks the cursor.
                 Switch `LOFT_NO_GEN_STEP=1`.
```

**In words.**  A step and its end test ask one question of one slot, and most steps hand over
nothing but their item.  Site: `FnWriter::step_call` and the `OpCoroutineExhausted` arm of
`gen_operator`; `loft_gen_step` in `loft_rt.h`.  Guard `tests/coroutine_step.rs`.

### A log message without effect is formatted only when its record is written

```
  (R-QuietLog)   A log call `log_x(m, file, line)` whose message `m` has no effect runs as
                 `if __log_on(severity, file) { log_x(m, file, line) }`: below the level,
                 the message is not formatted.  `__log_on` answers the level test the call
                 itself makes, at the same moment, with the same configuration reload.  A
                 message has no effect when it is a `Formatted string` block that sets only
                 the work text it answers and the buffers its calls answer into, and calls
                 only QUIET callees: an operator that cannot raise and writes nothing else
                 (formatting and appending, reads, comparisons, the arithmetic that does not
                 divide, the widening conversions, and a division or remainder only by a
                 non-zero literal), or a function — the program's or the library's — that
                 sets only its own locals and text buffers, never through a parameter,
                 applies only those operators (so it claims no store: a helper answering a
                 record is never quiet), has no loop and no call through a reference, and
                 calls only quiet callees (the least fixed point: a recursive function is
                 never quiet).  A `#pure`
                 declaration does not make a function quiet: it promises that the value is
                 the only result, and a fault the body reports is not.  Skipping such a
                 message cannot be seen: it prints nothing, writes nothing another statement
                 reads, reports no fault and always finishes.  Any other message — one that
                 calls a function that loops, prints or may fault, or writes a variable — is
                 evaluated as before at every level, so the order and the reports a program
                 shows do not depend on the configuration.
                 Switch `LOFT_NO_QUIET_LOG=1`.
```

**In words.**  A log call below the level paid for building its message.  The level test is the
logger's own (`Logger::enabled`, `loft_log_on`), asked before the message instead of after it;
the record a written call makes is unchanged.  Site: `opt::quiet_log::rewrite_program`, after
the leaf inlining, so a message calling a scalar helper is judged on the operators it inlined
to; a message calling a helper that formats (`log_info("{describe(p)}")`) or the text's `len`
and `size` is judged on that callee's body.  Guard `tests/quiet_log.rs` over
`tests/scripts/a-log-message-without-effect-is-formatted-only-when-written.loft`: the output
and the log file are the same on every backend with the rule on and off — a `#pure` callee's
division-by-zero report included — and only the four quiet calls test the level first.

### A record element its loop proves in range is read plainly

```
  (R-InRange)    Inside `for i in 0..len(v)` whose body can neither resize `v` nor assign
                 `i` or `i#index` (`(R-ForwardWalk)`'s body check), a discharge block over
                 a RECORD element of `v` at `i` — `v[i]?`, `v[i] ?? d` — is its element read
                 alone: an in-range element of a vector of records is a record, so the read
                 never answers null and the fallback is never minted.  Not for a scalar
                 element: a scalar's `?` also discharges an element whose VALUE is null
                 (@C80), which no loop bound rules out.
```

**In words.** Site: `in_range::rewrite_program`.  Both
conditions are load-bearing, each falsified with a silent `null`: reading another vector at the
same index (`another_vector` read null for 15), and dropping the body check (`v.clear()` part-way
read null for 10).  The record-only clause is enforced twice: by the read's shape (a
scalar's read is a value read over the element, never the bare element read) and by the
conversion test — the second is defensive, its plant passes.  Measured on `record_update` by
the hand-written form: −20 % cycles.  `LOFT_NO_IN_RANGE=1`, `LOFT_TRACE_IN_RANGE=1`.  Guards
`tests/scripts/a-record-element-its-loop-proves-in-range-reads-plainly.loft` and
`tests/in_range.rs`.

**The field clause.**  The walked vector may be a FIELD of a variable, `for i in 0..len(d.f)`
reading `d.f[i]?`, when the body neither reassigns `d`, hands `d` whole to a call (which could
change `d.f`), names `d.f` other than as the vector a read operator reads, nor uses a vector
local that is a view into `d` (a write through it would name no `d` at all); a `&` parameter
that could be `d` declines, one holding a text or a scalar (a result buffer) does not, nor
does a record parameter whose type holds scalars only.  It
dropped the `?` in ten of zttext's walks over `d.pieces`.  Guard
`tests/scripts/an-element-at-a-range-counter-is-read-in-range.loft` (r1, r2, r4, r5).

**The length-local form.**  The range end may be a local `n` bound by `n = len(v)` as the
statement right before the loop, or anywhere before it when `n` holds the length of a vector of
the frame's own for the rest of the function — the same locals `(R-Base)`'s counter clause
reads (`length_locals::own_length_locals`: `n` assigned once, nothing after it writing `v`,
and `v` a local or a work buffer viewing no declared parameter).  The body check is the one
above.  drawing's `polygon_generic` (`pg_ec = len(pg_table)` taken before the row loop): the
element's `?` and its minted default are gone, fill_circle 14.47 → 12.84 µs (clang), 18.97 →
18.18 (gcc); wide_line 4.60 → 4.20 (clang), 4.31 → 4.19 (gcc).  The counter clause needs this
form beside it on a vector of records: its proven read alone leaves the discharge testing a
loop-invariant record number, which clang unswitches (those routines 4–6 % slower).  Switch
`LOFT_NO_LENGTH_LOCAL`.  Site: `in_range::length_local_aliases` (one alias per vector the
local is the length of: a lockstep twin shares it).  Census row
`R-InRange/length-local`.  Guard `tests/scripts/a-counter-below-a-length-local-is-read-in-range.loft`
(a8–a10; a10 falsified on `--interpret` with the own-vector test struck).

**The wrapped form.**  Inside such a loop — exclusive, the counter from 0, the end `len(v)` or
a local holding it — the index `(i + c) % n ?? d`, with `c` a literal from 0 up and `n` that
length (the local the end came from, or `len(v)` itself), is `(i + c) % n` alone: the body runs
only when `n >= 1`, so the divisor is not 0, and `%` takes the dividend's sign, so the value
lies in `[0, n)`.  A record element's `?` read at that index is then its read alone, as at
`i`.  A negative `c` is not the form: `(0 - 1) % n` is -1, and a vector read takes -1 from the
end.  Inclusive ranges decline (`0..=n` runs once when `n` is 0).  graphics `polygon_crossings`
(`pc_pts[(i + 1) % pc_n ?? 0]?`, with the counter form's test-free read): `fill_polygon` −39 % (clang),
−6.1 % (gcc), hand-priced −23 % / −3.9 %.  Site: `in_range::wrapped_discharge`, through
`loop_shape::wrapped_counter` (the one reading of the shape, `(R-Base)`'s counter clause asks
it too).  Census row `R-InRange/wrapped`.  Guard
`tests/scripts/a-counter-wrapped-at-the-length-is-read-in-range.loft`.

### A computed range start is one counter, stepped at the test

```
  (R-StartStep)  A range `s..e` whose start is not a literal (bound once to
                 `_range_start`, `@FR-I-Range`) iterates with two counters, `next` one
                 ahead of `i#index`: `{if e <= next break; i#index = next; next += 1;
                 i#index}`.  Where the loop rotates (`(R-Rotate)`) and nothing after the
                 iterator names `next` — nor `i#index`, unless `i` shares its slot
                 (`(R-LoopSlot)`) — the interpreter seeds `i#index = next` before the
                 loop, steps `i#index` at the test, and enters PAST the step: the first
                 round tests the start itself.  A `continue` jumps to the step.
```

**In words.** Applies in: the interpreter's bytecode generator (`start_step`,
`gen_rotated_loop`); the IR keeps both counters, so `--native` and every IR rewrite that reads
a range's shape see the form they always saw.  Allowed because after every round `next` equals
`i#index + 1`, and before the first it equals the start, so the test reads the same value it
read through `next`.  The step cannot overflow, since the round ran because `i#index < e`, and
a null start stays null under both steps.  An inclusive, reverse or filtered range keeps the two
counters.  What it removes is the copy from `next` into the index each round: `dot_product` 16
→ 14 operators a round, −15 % on the interpreter, with the same result.  The seeding is what an
IR form could not do: there, `start - 1` is the null sentinel for a start at `i64::MIN + 1`, and
a step at the bottom costs the jump it saves.  `LOFT_NO_START_STEP=1` keeps the copy;
`LOFT_TRACE_START_STEP=1` names each loop taken or declined.  Guard
`tests/scripts/a-computed-range-start-steps-one-counter.loft` (its planted defects named in its
header), pin `tests/start_step.rs`.

### An effect-free call made twice is made once

```
  (R-PureReuse)  A function is EFFECT-FREE when its result is its only effect: every
                 operator in its body reads, computes, or writes into a store the
                 function itself made (a write whose target is rooted at a parameter,
                 the function's own return buffer excepted, declines it); every function
                 it calls is effect-free (a fixed point over the call graph); and it
                 calls no function value, yields nothing and names no native outside a
                 short list of known value-only ones.  A PROJECTION WRAPPER is a function
                 whose body is one call of an effect-free function on its parameters
                 followed by a read of the result: `d = f(…); return d.k`,
                 `d = f(…); v = d.k; return v`, or the natural spelling, the read
                 written on the call (`f(…).k`, returned or as the body's value — a
                 record field through its materialised copy).  In one block, two calls of projection
                 wrappers of the same `f` on the same argument variables — the first in a
                 position its statement always evaluates (the statement, an `if`'s test,
                 an assignment's value, a call's arguments), nothing between them
                 writing a store, calling a function with effects or rebinding an
                 argument — are `f` called once into a fresh local before the first
                 statement, and each wrapper call is its read of that local.
```

**In words.** Applies in: the IR phase, at the start of the scope pass, both backends, so the
local it binds is owned and freed as any local the author wrote.  Allowed because an
effect-free call on unchanged arguments answers the same value each time and its only effect
is that value: the second call is the first call's value, read the second way.  The
wrapper's own copy of the field it handed back becomes a read of the local in place, which is
what the copy was of.  What it removes is the second call and everything it builds: a request
check that asked `pa_decode_ok(frame)` and then `pa_decode(frame)` decoded the frame twice.
The list of value-only natives is short on purpose — the `#impure` annotations do not mark every
effect (`print`, `file` and `env_variable` carry none) — so an unknown operator declines, which
costs the reuse and never an effect.  Effect, per `check_request` on the library as written,
native: 4 stores, 30 claims and 10 deletes → 3, 17 and 5, and −43 % time.  Switch
`LOFT_NO_PURE_REUSE=1`, trace `LOFT_TRACE_PURE_REUSE=1`.  Site: `pure_reuse.rs`.  Guard
`tests/scripts/a-pure-call-made-twice-is-computed-once.loft`, pin `tests/pure_reuse.rs`.

```
  (R-PureReuse)  THE SHARED-CALL CLAUSE.  A function is TOTAL when it is effect-free, has
  shared         no loop, reaches no call of itself, uses only operators that read,
                 compare or hand a buffer on (`OpClearVector`, `OpAdoptVector` into its
                 own buffer) — none that can report a fault, so no checked arithmetic —
                 and calls only total functions and natives declared `#pure`.  `#pure` on
                 a native declares exactly this: its value is its only effect.  A
                 SHARING WRAPPER of a total `f` whose result is a vector is an
                 effect-free function of the same load whose body makes ONE call of `f`,
                 on parameters it never assigns, into a buffer of its own.  In one block,
                 calls of a total `f` on the same argument variables — each a sharing
                 wrapper's call or a call of `f` itself, standing anywhere in their
                 statements, at least one where its statement always evaluates it —
                 with nothing between them, nor beside them in their statements, that
                 rebinds an argument or writes a store other than one the function made
                 itself (when every argument is a parameter or a scalar), are `f` called
                 once into a fresh local before the first.  A call of `f` reads that
                 local, or copies it into the buffer it was handed; a wrapper's call is
                 its VARIANT's: the wrapper taking the vector as one more parameter,
                 standing where its body called `f`.  An `if` arm that leaves the
                 function is not between: no later call is reached from it.
                 Where `f` answers a store a native made, and not the buffer it is
                 handed, no call of `f` is shared whose value a name or a `return`
                 takes, on any path of its arms: the taker releases that store, and
                 of a shared call it would be given the buffer.
```

**In words.** Applies in: the IR phase, beside the projection clause, both backends; not where a
definition can change after its calls are compiled (`open_world`) nor where a run reports the
functions it entered (`observes_entries`), since a variant is entered instead of its wrapper.
Allowed because a total call answers the same value wherever it runs on unchanged arguments
and adds neither an effect nor a report: computing it before a short circuit that would have
skipped it costs only the work.  Profitable because one call stands where its statement
always evaluates it — the path that reaches it makes that call anyway — so the extra call is
paid only on a path that leaves in between, an error return.  A store the function made
itself (assigned only `null`, a literal, or a field, element or new record of another such
local) was made after the arguments were bound, so no argument can live in it; a write there
cannot change what the call would answer.  What it removes: a request that validated each
base64 payload (`pa_is_base64`) and then decoded it again to use (`pa_cbytes`) decoded every
payload twice; native `request` 6.88 → 4.72 ms (−31 %), the hand-written form exactly.
Trace `LOFT_TRACE_PURE_REUSE=1` (`…, shared`).  Site: `shared_call.rs`.  Guard
`tests/scripts/a-call-two-wrappers-share-is-made-once.loft`, pin `tests/pure_reuse.rs`,
and for an answer that is taken the cell `3539-an-answer-a-name-takes-is-not-shared.loft`.

### A loop counts a text's length once, until the text is written

```
  (R-TextLen)    In a loop, len(t) of a text VARIABLE t — a local or a by-value parameter
                 whose type borrows from nothing (no deps) and that does not escape the
                 function (no address taken, no by-reference or fn-ref argument, no tuple
                 destination, no iterator variable) — is counted at its first use and
                 answered from a memo after, until a statement of the loop that may write t
                 has run (a rebind, an append, a clear or a format into it); the use after
                 that counts again.  The memo is cleared before every entry to the outermost
                 loop that reads len(t), so a write between two entries is seen.  A function
                 that yields or runs arms in parallel memoises nothing.
```

**In words.** Applies in: the last of the compile phase's IR passes, both backends — after
`(R-TailSelf)`, since a self-tail call is a loop only from there, after `(R-ZeroCount)`, which
already reads a count compared with zero as the byte size, and after every pass that reasons
about `len` itself.  Allowed because `len` of a text is total and effect-free: on an unchanged text
every count answers what the first did, and the memo is cleared by every statement that may
change it.  A text that borrows from another variable is left alone, since a write through
that variable changes it without naming it.  Profitable because `len` counts characters, so a
`while i < len(t)` loop — or a self-tail call turned into one — walks the whole text on every
iteration and is quadratic in its length; with the memo it walks it once per write.  The count
stands before the innermost statement that reads it, so a use in an arm the loop does not take
is never counted.  Switch `LOFT_NO_TEXT_LEN=1`, trace `LOFT_TRACE_TEXT_LEN=1`.  Site:
`text_len.rs`.  Guard `tests/scripts/a-loop-counts-a-text-length-once.loft`.

### Two equal reads in one statement are one read

```
  (R-SameRead)   Within one statement — an assignment's value, a `return`'s, or a block's
                 value — two discharge blocks (`v[i]?`, `v[i] ?? d`: `{t = <read>; if t
                 is not null then t else d}`) with the same read, the same conversion test
                 and the same default are bound once: the first block to a fresh local
                 before the statement, every equal one reads that local.  The read is built
                 only from read operators, locals and literals (compared with source
                 positions ignored); every call in the statement is a pure operator
                 (arithmetic, comparison, conversion, a read), so nothing assigns a local or
                 writes a store between the reads; a read inside an `if` arm is not
                 collected.  A discharged read raises no fault, so the faults reported are
                 the faults reported today.  THE GUARD CLAUSE: an `if` whose arm LEAVES
                 (its last statement a `return`, `break` or `continue`) and that has no
                 `else`, followed directly by an assignment, shares with it every pure
                 computation its condition evaluates outside a short circuit and the
                 assignment's value repeats — `if a < cum + c { return … }; cum += c`.
                 On the path that reaches the assignment nothing ran since the
                 condition, so the computation is bound once before the `if`, the
                 largest the two share; a variable with a literal (a counter's step,
                 which the counter rewrites read by its spelling) is not.  Checked
                 arithmetic is admitted: an overflow is still reported, once where the
                 program spelled it twice — a fault is owed a report, not a count
                 (owner, 2026-10-11).  A defended site's silent operator is another
                 operator than the reporting one and is never the same computation.
                 THE GET-OR-INSERT CLAUSE: `if !c[k] { … }` with no `else`, followed
                 directly by an assignment whose value is the same keyed read `c[k]` (a
                 plain read: read operators, locals and literals), moves the assignment
                 `b = c[k]` before the `if`, tests `b`, and ends the arm with `b = c[k]`.
                 On a hit nothing ran between the two reads; on a miss the arm's last read
                 is the plain second read, after everything the arm did (a key it changed,
                 a key it filed or did not).  The variable itself is bound — `b = t`
                 between two record locals is a copy, which would leave `b` no view of the
                 entry — so neither the condition nor the arm may name `b`.
                 THE MATCH CLAUSE: the pattern tests of a slice `match` (each `if` down
                 its arm chain's else-spine), when every one is pure, read the subject's
                 length once, and each INTEGER computation of one element `subject[b + k]`
                 (`b` the cursor's position or none, `k >= 0`: a variant number, a scalar
                 element) that two of them make, bound before the first test as
                 `t = if b + k + 1 <= len { e } else { 0 }`.  An occurrence is replaced
                 only where the tests enclosing it prove `b + n <= len` with `n > k` (a
                 length test, or an exact `len == n`), so the bound value is the read's own
                 value there and no read is made that the plain chain does not make.  The
                 tests run one after another with nothing between them; an arm's bindings,
                 its body and its guard are never changed, and the tests a failed guard
                 falls through to run inside that arm, as written.
```

**In words.** Site: `same_read::rewrite_program` (native gains nothing measurable: LLVM already
merged the reads).  Each `v[i]?` is the read plus a
five-op discharge.  Both clauses are load-bearing, each falsified with a silent wrong answer:
the default ignored made `(v[i] ?? 1) * 10 + (v[i] ?? 2)` read 11 for 12, and a user call
taken as pure made `v[0]? + set_first(v) + v[0]?` read 198 for 103.  The first
version compared reads exactly and bound nothing: the two spellings carry different source
positions.  Measured on `index_read` by the hand-written form: −31 % interpreted.
`LOFT_NO_SAME_READ=1`, `LOFT_TRACE_SAME_READ=1`.  Guards
`tests/scripts/a-read-a-statement-spells-twice-is-read-once.loft`,
`loft-suite/rules/rewrites/R-SameRead/a-sum-a-leaving-guard-shares-with-the-next-statement-is-computed-once.loft`
(the guard clause; zttext `locate`'s shape),
`tests/scripts/a-lookup-a-get-or-insert-repeats-is-made-once.loft` (the get-or-insert clause;
gridmesh `field_add_cell`'s bucket, whose two lookups were 18 % of what `(R-KeyedEntry)` left of the row) and
`loft-suite/rules/rewrites/R-SameRead/a-slice-match-reads-its-subject-once.loft` (the match clause; `arguments`'
`parse`, whose cursor match tested element 0's variant in up to five arms per token:
25.23 → 24.01 ms native, −0.8 % interpreted; `LOFT_NO_MATCH_READ=1` switches the clause off
alone) and
`tests/same_read.rs`
(which statements bind; the cells with the rewrite off).

### A store read a run of statements repeats is one read

```
  (R-SameRead) + THE SEQUENCE CLAUSE: a pure computation with a scalar result that reads a
                 store (a read operator, or a text's count, `t_4text_len` / `t_4text_size`,
                 over one), evaluated outside a short circuit by one statement — a local's
                 assignment or a field write — and again by later statements of the same
                 block, is bound once before the first.  Between them stand only (a)
                 assignments of pure values to locals the computation does not read, and
                 (b) field writes into a record the block minted earlier
                 (`e = OpNewRecord(…)`, `e` not assigned since) and its `OpFinishRecord`.
                 Every local the computation reads holds a scalar or a text, or names a
                 record of a type other than every minted one whose fields are all scalars
                 and texts — so no collection it reads can be one a minted record joins, and
                 no record it reads is a minted one.  An assignment to a local the
                 computation reads may be the last statement that uses it: its value is
                 computed before the assignment.  The largest shared computation is bound;
                 a variable and a literal is not.
  (R-SameRead) + THE FILED CLAUSE (C): `m = h[k]` as the statement right after an
                 `OpFinishRecord` that filed record `e` into `h` — a hash with one
                 integer key, reached by the same pure path, `k` a local — answers `e`
                 where the insert landed (the store takes writes, neither handle is null)
                 and `e`'s key is `k`: the latest insert wins (`@FR-Col-Insert`), so `e`
                 IS the entry under `k`.  Otherwise the lookup runs as written — a
                 discarded insert (`(H-WriteLocked-Whole)`) answers what was filed before.
```

**In words.** Site: `same_read::bind_sequences`.
`place_line` counts the characters of one unchanged run text three times — the box's end, the
line's end, the next offset (`roff + len(r.str)` each time), with the box's push between.
The backends cannot merge the three: the count walks the text's bytes, and the push writes the
store the text lives in.  The minted record is the only one written, so the count is the same
each time.  Measured on `flow_layout_full` with `(R-SelfReplace)`: below.
`LOFT_NO_SEQUENCE_READ=1` switches the clause off alone; `LOFT_TRACE_SAME_READ=1` names each
binding.  Guard `tests/scripts/a-count-a-run-of-statements-repeats-is-made-once.loft` — a push
between (bound), the read text replaced between (`r.str = w.str`, a write into a record not
minted: kept; the plant that sees through it reads the old count), the read vector grown
between (kept), a read local assigned between (only the count is shared); pin
`tests/same_read.rs`.  The type condition is defensive: the one read a minted record's
append can change is a collection's length, and that is a call (`t_6vector_len`) the clause
does not admit.

### A vector delivered into the buffer it already is

```
  (R-SelfReplace) `OpReplaceVector(B, x)` after `x = OpGetField(B, 0, …)` in the body's
                 own statement list is dropped when no statement after that binding assigns
                 `x` or `B`, hands either to an operator's slot parameter
                 (`OpDatabase(pos, …)` writes the slot) or frees either.  The two are then
                 the same reference at every such replace, and `Stores::vector_replace` of a
                 vector by itself changes nothing.
```

**In words.** Site: `self_replace::rewrite_program`.
A function that builds its result in its buffer names the vector as a view of it, and the
parser delivers that local at every exit (`return runs`), because it emits the delivery
wherever a local leaves.  The replace answers the identity case only after asking about parse
errors and reading both slots: in `slice_runs`, 17 M of the 126 M instructions per call.
Built with `(R-SameRead)`'s sequence clause: `flow_layout_full` 9.70 → 9.06 ms (−6.6 %,
985 → 923 M instructions), zttext's `materialise` −23.9 %; the price was −6.9 %.  Census:
19 admissions (zttext 17, cbor 1, pluginabi 1).  `LOFT_NO_SELF_REPLACE=1`,
`LOFT_TRACE_SELF_REPLACE=1`; pin `tests/self_replace.rs`.  Guard
`tests/scripts/a-vector-delivered-into-its-own-buffer-is-not-copied.loft` — a builder that
returns its buffer's view early and at the tail (dropped); one that rebinds its result to
another vector and one that returns one of two locals (kept: each replace names a buffer the
view is not, and a later statement rebinds or frees the view's store).

### `(R-InlineLeaf)` takes a tuple result

```
  (R-InlineLeaf) + A leaf whose result type is a tuple of scalars, built by tuple literals (an
                 `if` chain choosing among them included), is admitted; its call is replaced
                 by its body as a scalar leaf's is.
```

**In words.** Sites: `leaf_inline::admit` (the result clause) and `pure`/`remap` (a tuple
literal).  A tuple holding text or a record is not a tuple type to this check: the language
makes it a record with a result buffer (`__tuple<integer,text>`), which the scalar-result check
declines — so the all-scalars condition on a `Type::Tuple` is defensive, and the plant that
admits any tuple passes.  Built: `bfs_flow`'s `nbr` inlined, −12.8 %
instructions and −10.6 % cycles interpreted.  Guard cells in the leaf-inline file: an `if`-chain
tuple read in both elements and in a loop, and a text-holding tuple that stays a call; the pin
counts four inlined calls and the decline.

### `(R-InlineLeaf)` takes an appender

```
  (R-InlineLeaf) + A void leaf whose body is scalar assignments and appends of one scalar
                 element to a vector field of a record parameter (`r.f += [e]`, the fused
                 `OpPush…(OpGetField(r, …), …)`), reading each record parameter for nothing
                 but those appends, is admitted.  At a call whose record arguments are plain
                 variables holding the record and whose arguments call no user code, it is
                 replaced by its body with each record read in place; any other call stays.
```

**In words.** Sites: `leaf_inline::admit` (the appender branch, `push`, `record_uses`),
`appender_site` (the call) and `expand` (the record in place, no result).  Why it pays: a call
per element hides the appends from the caller's loop, so every append resolved the record's
field and its vector from the store again; inlined, the loop's push windows hold them.  Why the
call site is restricted: the call read the record variable before its arguments ran, and the
inlined body reads it after them — the same record only when no argument can rebind the
variable (no user call) and the variable IS the record (not a `&` link).  A parser temporary
the fused push leaves unread (`_elm_1`) is not copied into the caller.  Plain `--native`
ships a live tier and runs no IR rewrite, so its script corpus keeps the call; the release
build is checked by `tests/leaf_inline.rs`.  Built: gridmesh `emit_segment` 17.5 → 7.2 ms
(8.25× → 3.40× its Rust twin, native), the probe of four parallel appends 15 → 6 ms.
`LOFT_NO_INLINE_APPENDER=1` keeps every appender's calls.  Guard:
`tests/scripts/an-appending-leaf-is-inlined-into-its-callers-loop.loft`.

### `(R-InlineLeaf)` takes a reader

```
  (R-InlineLeaf) + A leaf with a scalar or scalar-tuple result may take `File` parameters,
                 when its body names each only as the file operand of a read into one of
                 its own scalar locals (`OpReadFile(f, OpCreateStack(t), n, τ)` as a
                 statement of a block).  At a call whose file arguments are plain
                 variables holding the record and whose arguments call no user code, it is
                 replaced by its body with each file read in place; any other call stays.
                 A local a read writes through its address carries no range into the
                 body's reductions.
```

**In words.** Sites: `leaf_inline::variables` (the `File` parameters), `read` (the
statement), `file_uses` (nothing but reads), `appender_site` (the call) and `expand` (the
file in place).  Why it pays: behind a call the file is an argument, and a loop that hands
its file to a call cannot hold the cursor (`(R-FileHold)`); inlined, the read is the loop's
own.  A leaf that asks its file for anything else — `bf#after`, a seek, a text read — keeps
its call.  The call-site restriction is the appender clause's, for the same reason.
`LOFT_NO_INLINE_READER=1` keeps every reader's calls.  Guard:
`tests/scripts/a-file-read-loop-holds-its-cursor.loft`, pins `tests/leaf_inline.rs`.

### A text discharge that assigns a local is read straight into it

```
  (R-DischargeInto)  A statement `w = r ?? d` over a TEXT read, lowered to
                     `{t = r; if t is not null then w = t else w = d}` and `free t`, is
                     `{w = r; if w is null then w = d}` when `w` appears in neither `r` nor
                     `d`, and `t` is named nowhere but its assignment, the test, the moving
                     arm and its free.
```

**In words.** Site: `discharge_into::rewrite_program`.
A text local owns its bytes, so the temporary cost the interpreter a second allocation and copy
per bind; native already held both as `&str`, and its locals stay borrowed (`tests/text_borrow.rs`
asks the locals of both emissions).  Why the three conditions: assigning a text CLEARS the
target before its value is evaluated, so a read naming `w` would see it emptied; the default now
runs after `w` holds the read rather than its old value; and a temporary named anywhere else
would lose its value.  All three are DEFENSIVE against today's parser, measured: an assignment
whose right-hand side names its target is lowered through a work buffer (`__work_p2_N`) and
never reaches this shape, so the two cells that name `w` in the read and in the default stay
green with each clause planted away, as does the single-use clause.  The rewrite itself is
caught: the null test inverted reads `[]` for `[yy]`, the default dropped reads `[null]` for
`[]` — both silent.  Measured (pinned layout, one tree): `word_count` 88.5 →
64.3 ms together with `(R-KeyList)`, of which this rule −19 %; hashes unchanged.
`LOFT_NO_DISCHARGE_INTO=1`, `LOFT_TRACE_DISCHARGE_INTO=1`.  Guards
`tests/scripts/a-text-discharge-reads-straight-into-its-local.loft`, `tests/discharge_into.rs`.

### A keyed type's key list is a fact of its schema

```
  (R-KeyList)    The key content types a keyed operation pops — `Stores::get_keys(tp)` — are
                 derived once per type, on the first lookup that asks, and read from the type
                 afterwards.  Deriving the type's key descriptors again (`determine_keys_for`)
                 resets the list, so it never outlives the descriptors it is derived beside.
                 A lookup copies the kinds onto its own stack (eight inline) before it pops
                 the key.
```

**In words.** Sites: `Stores::get_keys`, `Stores::compute_key_contents`,
`Stores::determine_keys_for`, `State::stack_keys` (the interpreter; native passes its key as a
`Content` slice and never asked).  LAZY on purpose: derived eagerly in `determine_keys_for`, it
cost the front end 171 allocations on the tiny program (`tests/frontend_counts.rs` caught it),
for types most programs never look up.  A `OnceLock` per type, like `TypeFacts`, and ignored by
the schema's equality for the same reason: a reloaded schema has not derived it yet.  Before it, every `OpGetRecord` / `OpSetKeyed` re-walked the
type's key fields through `key_field` / `key_contents_for_field` and allocated the list, about
7 % of `word_count`'s profile.  Measured (pinned layout, one tree, with `(R-DischargeInto)`):
`hash_find` −20 %, `hash_update` −22 %, `hash_text_keys` −15 %, `hash_remove` −10 %, every hash
unchanged.  The falsifier is **`LOFT_KEY_LIST_VERIFY=1`**: each cached read is re-derived from
the type's parts and a disagreement stops the run naming the type.  Swept over all 2020
`tests/scripts` and bench programs, eager and lazy: none.  Planted a stale cache (every key cached
as text): without the verify the keyed bench panics deep in `allocation.rs`; with it, at the
first lookup, `type 97 (hash<E[id]>) caches keys [5], its parts derive [0]`.

### `E` raised to a power is the exponential function

```
  (R-ExpPow)     `pow(E, x)` — the operator `OpPowFloat` / `OpPowSingle` or the stdlib
                 call `pow` / `t_5float_pow` / `t_6single_pow`, whose base is the
                 constant `E` (`OpMathEFloat()`, cast down for `single`) or a literal
                 with exactly its bits — IS `exp(x)`: computed by the platform's `exp`
                 (math function 10 of `OpMathFuncFloat` / `OpMathFuncSingle`) instead
                 of its general `pow`.  A null (NaN) operand answers null, `±0` answers
                 1, `-inf` answers 0, `+inf` and an overflow answer `+inf` — as `pow`
                 does.  The answer may move in its LAST bit, toward the reference's
                 (Rust's `f64::exp`, C's `exp`): an owner's decision recorded here.
                 The stdlib `exp` calls math function 10 itself; every other spelling
                 folds on every route that turns loft into code, a hosted C unit
                 included.  Any other base is left to `pow`.
```

**In words.** `pow(E, x)` and `exp(x)` name one function, but a general `pow` computes it as
`exp(x · ln E)` with the rounding of the double `E` carried in, while `exp` is the dedicated
routine every reference language calls: faster, and as close or closer to the true value.  A
user should not have to know the dedicated spelling.  One IR rewrite on the closed program
(`src/exp_pow.rs`, in `compile::close_program` after `(R-ZeroCount)`), so every backend runs
it; switch `LOFT_NO_EXP_POW`; guard
`loft-suite/rules/rewrites/R-ExpPow/e-raised-to-a-power-is-the-exponential.loft`.  Measured
on fixstep `approach` (§ the ship lane, `(Perf-Weight)`), where `exp` was the only operator
over 2.7× its Rust twin.

### A zero-length test counts no characters

```
  (R-ZeroCount)  a comparison of a text's CHARACTER count with the zero boundary —
                 `len(t) ⋈ 0` or `0 ⋈ len(t)` for ⋈ ∈ { ==, !=, <, <= } (`>` and `>=`
                 arrive swapped), `len(t) >= 1`, `len(t) < 1` — reads the BYTE count
                 `size(t)` instead: a text has no characters exactly when it has no
                 bytes, the absent text included (L-Null-Text: both answer 0), and
                 neither count is negative, so a comparison that only tells zero from
                 non-zero answers the same over either.  `len(t) == 1` and
                 `len(t) > 1` count characters and are not folded.
```

**In words.** (R-ZeroCount): `len(name) > 0` counted every character of the name to learn
whether there is one.  One IR rewrite on the closed program (`src/zero_count.rs`, switch
`LOFT_NO_ZERO_COUNT`, guard `tests/scripts/a-zero-length-test-counts-no-characters.loft`),
so both backends read the byte count; `arguments/parse` 22.09 → 20.50 ms native alone
(−7.2 %), interpreted −1.6 % on layout-pinned builds (INTERPRETER_PERFORMANCE.md § pin the
layout first — the unpinned pair read +8–13 % cycles on every lane at equal instructions,
the shift a compile-time-only module made to the dispatch loop's placement).

### A text local built in its work buffer is a view of it — PROPOSED

```
  (R-WorkView)   a text LOCAL x whose every binding is the value of a text BUILD
                 into one work buffer w — the parser's `Add text` or `Formatted
                 string` block, which clears w, appends to it and answers w — is a
                 VIEW of w (`&str` into w), not a copy of it, when ALL of:
                 (1) every binding of x builds into the SAME w, and w is a
                     `__work_*` text local of this function (not a parameter, not
                     a text-return buffer, not a `par` worker's buffer);
                 (2) on every path from a binding of x to a read of x, w is not
                     written: no other build into w, no clear, append, assignment
                     or format into it, no call handed w as a work buffer, no
                     release of w;
                 (3) x is read only as a text VALUE — an operand of an op or a
                     call at a `text` position, the source of a bind or a format
                     into ANOTHER slot — and never written (`x += …` would write
                     w), linked (`&x`), returned, stored, captured or yielded;
                 (4) a binding inside a loop reaches only reads in the same
                     iteration: a read that a later iteration's build into w can
                     reach declines;
                 (5) the function is not a generator.
                 w keeps its capacity across calls and iterations ((R-WorkBuffer)'s
                 text clause), so after the first build no binding of x allocates.
                 Declines, keeping the copy: any of (1)-(5) unproved.  The analysis
                 is a path question over the body; a branch or a loop it cannot
                 resolve declines.
```

**In words.**  Today the build fills w and then copies w into x (`.to_string()`), which is
one allocation for w and one for x on every binding.  A view drops the second, and the pooled
w drops the first after the first call.  The rule rests on ONE invariant, condition (2):
nothing writes w while x is live.  It is not local to x's own mentions: the condition ranges over
every site that can write w, and the parser shares one work buffer between expressions of a
function, so a missed writer leaves x reading another expression's text with no diagnostic.
Native only; the interpreter's text locals own their bytes and are the reference.  Reach:
every text local built by `+` or a format string (the text-build class: `map_json`,
`render_inline`, `format_iso`), unpriced.  Switch `LOFT_NO_C_WORK_BORROW`; trace
`LOFT_TRACE_TEXT_BORROW`, which names the store reads the text borrows admit.
Falsifier: `LOFT_HOIST_VERIFY=1` re-reads x as an owned copy at every read and compares;
cells on both backends — two locals built into one w with the first read after the second
build (declines, both values right); a build into w inside a callee handed w; x read in the
next iteration of a loop that rebuilds w; `x += "!"` after the binding (declines); and a
planted defect that admits a local with a later build into w must read the wrong text under
the verify switch.

### A call result appended to a vector is built in it

```
  (R-AppendTwin) `X += f(args)`, f returning a vector through its hidden buffer B, is
                 f's APPEND TWIN called with X as B: f's body with none of B's clears,
                 B minted only when null, and every call that hands B (or a view of it)
                 to a callee AS that callee's buffer calling the callee's own twin.
                 Admission asks the CALLEE, over its IR: every mention of B or of a
                 view of B (a local whose dependencies reach it, an alias the body
                 binds of it) is a clear, mint or length reset before the body's first
                 write to B; an append into it (OpAppendVector, OpAppendTextBytes,
                 OpPreAllocVector, OpSliceVector, an OpPush kind) whose values — a
                 slice's source among them — do not read it; the
                 self-replace of B by its own view; a call handing it on to an
                 admitted callee as that callee's buffer; or its value flowing out as
                 the result.  EVERY EXIT answers B — a view, a block or both arms of an
                 `if` ending in one, a call handed B, a match fallthrough's null —
                 because the twin's caller never reads the answer: an exit answering a
                 constant (a view-typed local bound to `OpConstRef`) declines.  Anything else — a length read, an index, a walk, B as an
                 ordinary argument, a free, an insert at an index — observes what B
                 held on entry, and declines; so do a fn-ref call, a `par` and a
                 yield.  Admission is a fixpoint over the call graph: a recursive
                 builder calls its own twin.  The CALLER asks that X's root be a local
                 or the frame's own buffer and that no argument name that root or a
                 local whose dependencies reach it: a caller never hands a buffer one
                 of its other arguments reaches (loft#1895).  A twin emits the IR's
                 own semantics — no adoption of B by a result local (R-RetAdopt) and
                 no refill — so what admission read is what runs.  A WORK BUFFER the
                 caller lends (R-WorkBuffer) is admitted as X like a local: each call
                 site lends its own, so no other argument can be a view of it.
```

**In words.**  A builder clears the buffer it is handed and writes its result into it, and a
caller that appends that result then copies it.  The twin starts writing after the
caller's elements instead, so the copy is gone — but only a body that never looks at what
the buffer held may run that way, which is what admission checks, mention by mention.
Both compiled backends write the twin (the C's is `f__ap`, `src/c/body.rs` `append_site` /
`append_call`, its mint and clears in `store_operator`; cbor `encode` −27 %, `encode_bytes`
−40 % on the C ship lane); the interpreter copies and is the reference.  The admission is one
analysis both read, `src/opt/append_twin.rs`.

**BUILT** (`src/opt/append_twin.rs`, the call path in `calls.rs`, the twin's hooks in
`emit.rs` / `text.rs`, and on the C `src/c/body.rs`; `LOFT_NO_APPEND_TWIN`,
`LOFT_TRACE_APPEND_TWIN`; guard
`loft-suite/rules/rewrites/R-AppendTwin/a-call-result-appended-is-built-in-the-destination-by-its-twin.loft`).

### An append twin writes through its caller's window

```
  (R-AppendTwin), the WINDOW clause: an append twin f__ap whose buffer B is
                 written only by APPENDS (OpAppendVector, OpAppendTextBytes,
                 OpPreAllocVector, an OpPush kind of a scalar element) and by
                 calls handing B to another append twin AS its buffer takes the
                 caller's PUSH WINDOW over B — B's record, length, capacity and
                 element base (`loft_win`) — by POINTER, and is written through it:
                 an append is one capacity test, a store or a `memcpy`, and a
                 length bump, the growth arm syncing the length, growing B the
                 ordinary way and deriving the window again; a call to another
                 admitted twin hands the SAME pointer down.  The window's length is
                 written back into B's record (a SYNC) before any other operation
                 of f that names B — a length read, a clear, a call taking B
                 without the window, a release — and before f returns where its
                 caller holds no window; the window is derived again after it.
                 The caller OPENS the window where it calls the twin (once before
                 a loop of such calls, not per call) and syncs it after.  An
                 operation that may CLAIM in B's store without naming B (a record
                 placed in it, a text put there) syncs before and derives after,
                 because a claim may move the store's memory and so the base.
```

**In words.**  `(R-AppendTwin)` removed the copy of a callee's result into the caller's
vector; what it left is the vector itself, which every append in every twin finds again
through its store — the record walk, the reservation, the length read and written back.
cbor's `encode_bytes` writes 64 texts of 256 bytes, each behind a 3-byte head written by
`head__ap`, and the profile is that finding: `loft_append_text_bytes` and
`loft_vec_prealloc` + `loft_vec_push_byte` per byte of the head, ≈ 66 ns an item against the
twin's ≈ 10.  A window is what `(R-PushFill)`'s windows and `(R-Push)`'s headers already are
for a loop; this clause hands one down a chain of calls, as `(R-Header)`'s kept-twin clause
hands a loop's header to a `__kh` callee.  Sound for the same reason as the kept twin:
admission already makes the chain the ONLY writer of B (no argument of a twin call reaches B,
loft#1895), so between two syncs nothing reads B's record but the window's owner, and every <!-- doc-lint: ok -->
operation that does read it — or may move the store under the base — is preceded by a sync.
The interpreter keeps its appends and is the reference.  Keep the window BY POINTER and the
twin's reads through it: copying it into a local per twin and back was priced and is SLOWER
(+20 %), the struct copy costing more than the reloads it saves.

**BUILT** (the C).  Admission is `opt::append_twin::window_size` beside `eligible`
(the writes a window takes, each with its element size: a scalar push, a reservation, a text's
bytes, a scalar vector's elements, a slice of one, and the self-replace a buffer's view
delivers, which writes nothing); the answer is cached per function in `Cx::ap_window`, which the
twin's signature (`loft_win *loft_apw`, `function`) and every call of the twin ask.  In the twin
(`FnWriter::append_twin`) the buffer, its views and the views the body binds are window paths:
pushes and reservations go through the existing window arms (`windowed`), a text, a vector and a
slice through `apw_operator` (`loft_win_text`, `loft_win_vec`, `loft_win_slice` over
`loft_win_copy` in `loft_rt.h`).  A call (`call`) hands its own `loft_apw` down where the buffer is
a window path, and otherwise opens a window over the buffer for the call and syncs it after.  A
counted push loop in a twin takes a LOCAL copy of the caller's window and gives it back at its
one exit (`open_window`), so the loop keeps it in registers.  Measured (gcc ship, `ab.py`, same
hashes): cbor `encode_bytes` **0.624×** of before with `(H-KeepRoom)` (≈ 4.4× the twin, from 7.2×),
`encode` 0.891×, `decode` unchanged.  The hand price reached 2.28× because it also INLINED the
small twins (`head` as a local `static inline`); built, the twins keep their calls and their
prologues, and the same C with gcc's inlining limits raised is another −35 % (≈ 2.9×) — the
call-overhead lever (`c-libraries.md` § the top three, `edgeset_count`), not this rule.  Switch
`LOFT_NO_APPEND_WINDOW=1`; trace `LOFT_TRACE_APPEND_TWIN=1` names each twin's window and the
first write that declined one.  Guard
`tests/scripts/an-append-twin-writes-through-its-callers-window.loft` (six cells; falsified by a
call whose window is never synced back and by a window copy that does not bump the length); pin
`tests/c_emit.rs` `a_loop_holds_its_callees_headers…` (a windowed twin holds no push header of
its own: four, five under the switch).

### A call result bound first and appended later is appended where it is made

```
  (R-BoundAppend) in one block, `k = f(args); S; dst += k` — k a local bound ONCE, to
                 a call of a function answering a vector through its hidden buffer;
                 dst a local or a parameter of vector type; every statement of S
                 mentioning k, dst and every local whose dependencies reach dst only as
                 the operand of a length, rebinding neither, and leaving nothing early
                 (no `return`, `break`, `continue`, `yield`); k mentioned nowhere else —
                 is `b0 = len(dst); dst += f(args); kl = len(dst) - b0; S'`, S' reading
                 `len(dst)` as b0 and `len(k)` as kl.
```

**In words.**  The append the original makes after S is made before it, which only a statement
of S could tell: by reading dst — which it does only through its length, served from before
the growth — or by never reaching the append, which no statement of S can.  The rewritten
append is (R-AppendTwin)'s shape, so on native f builds its result after dst's elements, and
neither k's buffer nor the copy exists; the interpreter makes the same calls in the same order
with one local fewer.  k's type stops naming the call's buffer, so where the elements run a drop
hook no release asks k (guard `loft-suite/rules/rewrites/R-BoundAppend/3098-a-bound-call-whose-elements-have-a-drop-hook-is-appended.loft`).
cbor's `encode_map` encodes each key into k, records its offset and
length, and appends it: `encode` 7.04 → 5.78 ms native (−17.9 %, the hand-written form exactly),
hash unchanged.  `LOFT_NO_BOUND_APPEND=1` keeps the bind and the copy;
`LOFT_TRACE_BOUND_APPEND=1` names each append moved.  Site: `src/bound_append.rs`, in the scope
pass's IR phase beside `(R-PureReuse)`.  Guard
`tests/scripts/a-bound-result-appended-later-is-appended-where-it-is-made.loft`, pin
`tests/bound_append.rs`.

### A call whose result is moved whole into an element builds it there

```
  (R-Destination) a call whose result record r the caller consumes ONLY by moving
                 its one heap field r.v (OpMoveField) into a fresh element e of a
                 container the caller owns, and by reading r's remaining fields as
                 scalars, is emitted as the callee's DESTINATION TWIN f__d: the twin
                 is f's body with its return buffer BOUND TO e's slot — r.v must sit
                 at offset 0 of r, so every write the body makes to r.v (its
                 sub-records, its placements in the buffer's store) lands at e as it
                 stands — and its scalar fields, which would land past e, written to
                 locals the twin answers as a tuple.  The caller mints e BEFORE the
                 call without its move (the twin's writes cover r.v whole), finishes
                 it (OpFinishRecord) only on the path where the plain form moved, and
                 on the failing path releases what the twin placed in e.  Admission
                 asks the CALLEE: every mention of its buffer is its mint guard, a
                 write or sub-record INSIDE r.v, a write to a scalar field by that
                 field's own setter, a placement in the buffer's store, a free
                 compared against it, or its `return` — counted mention by mention,
                 so a use no form accounts for declines.  It asks the CALLER: r is
                 read only by the `ok` test, the one move and scalar reads, every
                 mention of r lies in the window, the element is minted in the `ok`
                 arm, and no argument of the call reaches the container (the element
                 waits unfinished across the call).  THE CHAIN CLAUSE: calls whose
                 results fill ONE element together — a map entry's key and value,
                 each call guarded by the one before — are a chain of such windows:
                 each level's `ok` arm holds the next, the last holds the mint and one
                 move per result (straight, or through an alias local `kv = kd.v`),
                 each into its own field of e.  The mint is hoisted above the first
                 call, a later call reads an earlier result's scalars from its tuple,
                 and a failing level releases EVERY destination filled so far.
```

**In words.** `sub = read_value(…); if sub.ok { items += [sub.value]; p = sub.next }` builds
`value` in a pooled buffer, reads `ok`, mints an element, moves `value` in and reads `next`,
where the twin does one `push`: this is `(R-Place)` one call deeper — the child built where it
will live.  The ok-false path is the ownership question, and the answer is the one
`(R-PushRec)` already gives a minted element: an element minted but not finished is NOT a
member of the container (`vector_finish` is the one visibility step), and whatever heap the
failed child placed is released by the CALLER, the release walk freeing the discarded result
runs; a failure is then identical to the plain form's in every value, member and live record,
and only spare capacity differs, which is representation (@C122).  The offset-0 condition is
what binding the buffer to the element costs: a moved field anywhere else would be written
that far past the element.  The chain clause's release is visible only in LIVE RECORDS — a
key built into an element whose value then failed stays in the store the kept results live in,
and neither a value nor the store-level leak check sees it.  The live-reload arm hands the
parked interpreter call its own buffer (the element would be overrun by a whole record),
relocates the field into e and reads the scalars back.

**BUILT** (`src/lower/destination.rs` — `shape` for the callee, `site` for the chain, read by
both compiled writers; native's twin hooks in `emit.rs`, its call name in `calls.rs`, its
emission and live arm in `mod.rs`; the C's `__d` twin (`DS_BIT`) answering its scalars as a
tuple struct, `dest_scalar_set` / `dest_return` / `destination_site` in `src/c/body.rs` — cbor
`decode` −56 % on the C ship lane; `LOFT_NO_DESTINATION`, `LOFT_TRACE_DESTINATION`; guard
`loft-suite/rules/rewrites/R-Destination/a-call-result-moved-into-an-element-is-built-there.loft`, two patch receipts).
The interpreter moves as before and is the reference.

### A fn-ref whose every target answers a value record answers the tuple

```
  (R-FnRefValue) a call through a fn-ref of type `fn(…) -> R`, R a record that
                 (R-ValueRecord) admits, answers R's tuple when EVERY function of
                 that signature in the program — the arms of the dispatch `match`
                 the emitter writes — is (R-ValueRecord)-admitted; the `_ =>` arm
                 answers the null record's fields.  Its parameter i of a record type
                 is passed as a tuple when every arm receives parameter i as one
                 (R-ValueLocal).  Decided per dispatch over the whole program inside
                 (R-ValueRecord)'s fixpoint: the arms are one GROUP, so one arm the
                 fixpoint declines — its body, a site consuming its record — takes
                 the whole group back to the buffer road, and a group's result
                 consumed as a record at a fn-ref call site (an argument the callee
                 keeps as a record, a field it is not read through) declines it as a
                 direct call's would.  A capturing arm, an optional result, a `par`
                 worker, a `&text` argument that picks a store instance, a fn-ref
                 target no listed dispatch reaches, and — in a library artifact — a
                 dispatch whose `_ =>` arm calls back into the interpreter keep the
                 record outright.  An arm
                 is a function whose RECORD matches the signature's, not only its
                 Rust ABI: the type checker refuses any other in that slot.  The
                 interpreter is untouched: the tuple is native's representation of
                 the same record (@C122), so the IR pass leaves every arm's signature.
```

**In words.** `resolve(r.style)` minted a store, wrote four fields, adopted and freed it per
call, to hand back a record `default_style` had already answered in registers (the fn-ref
result ABI stops at the buffer road, `@FR-O-Unknown`).  The target set of a fn-ref is complete
in the emitted binary (the generator writes the `match`), so the admission
`(R-ValueRecord)` proves per function lifts to the signature.  A library artifact is the
exception: a value the script hands in names a callee the artifact does not carry, and the
`_ =>` arm calls it back in the interpreter (`HostTable::call_ref`), which takes and answers
records — so there the group is open, and its arms keep their records.  Sound where every arm is
admitted; a null fn-ref answers the null tuple exactly as the buffer road answers a null
record.  The parameter half is what makes the result half reach `flow_layout_full`: its
`measure(r.str, resolve(r.style))` hands the resolved record straight to a second dispatch,
which consumed it as a record while `measure`'s arms kept theirs.

**BUILT** (`hoist::value_records` — the site map `FnRefSites`, `close_fnref_groups`,
`fnref_value` / `fnref_param` read by `value_shape`, `site_walk` and `local_uses_ok`; the
dispatch's tuple mode in `emit.rs`; `fnref::dispatch_arms` narrowed to the record;
`value_record::rewrite_program` leaves the arms; `LOFT_NO_FNREF_VALUE`, `LOFT_TRACE_VALUEREC`;
guard `loft-suite/rules/rewrites/R-FnRefValue/a-fn-ref-dispatch-answers-the-tuple-its-arms-answer.loft`; measured in
`bench/portal/analysis/over-9x.md` § zttext).

### A decoded text or byte string is a view into the frame

```
  (R-DecodeView) (@C141) a `text` or `vector<u8>` FIELD f of a record R whose value
                 at R's construction is a span B[a..b] of a byte vector B — read by
                 (R-TextRun), copied by (R-ByteCopy)'s vector clause, or a slice —
                 holds the SPAN (B's
                 store, a, b - a) instead of an owned copy, when ALL of:
                 (1) B is not written from the construction of R to the last read
                     of f through any holder: no append, assignment, clear, element
                     write or `&` hand-off of B, and no release of B;
                 (2) R is CONFINED to frames that hold B: every holder of R — the
                     local it is bound to, a record or collection it is stored in,
                     each return that hands it up — lives in a frame whose activation
                     B outlives.  A return hands R to a caller only where that call
                     passed B (or a value B is reached from) as an argument, and the
                     condition is decided over EVERY call site in the unit (R-Escape);
                     one site that cannot be shown confined declines the function, and
                     every site keeps owned fields;
                 (3) no holder lets R cross a boundary: a return out of the frame that
                     owns B, a store into a collection or field that outlives B, a
                     native or bridge call, a `par` worker, a placed library, a yield,
                     a closure capture, a persisted or file-backed store (@C135);
                 (4) f is read only as a VALUE: an equality or ordering test, a
                     prefix or search test, a length, a per-character or per-byte
                     read or walk, a format, a copy into an owned slot (which builds
                     the owned value there).  An assignment to f, an append to it, a
                     `&f` link or an element write declines;
                 (5) for a `text` field, the span's bytes ARE the text the owned form
                     holds: text_from_bytes leaves them unchanged (valid UTF-8, tested
                     once at construction).  A span that would be converted builds the
                     owned text, so every read answers what the program as written
                     answers.
                 The representation is decided at COMPILE time.  R's type T is given a
                 twin layout in which each admitted field is a span, and every function
                 of the confined region that touches T is emitted as a twin over that
                 layout — the way (R-Callee) emits a twin over its inputs.  No code
                 outside the region ever sees the twin layout, so no other read of a
                 `text` or vector field pays a test.  R's release frees no bytes for a
                 span field; B is released by its owner as before.
                 Declines, keeping owned fields: any of (1)-(5) unproved; a recursive
                 type whose twin cannot be closed over the region; a generator.
```

**In words.**  The Rust reference decodes into `&str` and `&[u8]` slices of the frame; loft
copies four texts and two byte strings out of it per request to read one key.  @C139 permits
the slice form wherever the results are kept.  Its one invariant is that a span answers what
the owned copy would, which holds exactly when B outlives the span and does not change under
it: (1) and (2) are those two facts, (3) lists the places the compiler cannot follow, and (4)
keeps every use one that reads.  (5) is the one way a span and a copy can differ in content.
A run-time tag in the field ("owned or span?") was the other representation.  It is
declined here because every `text` field read in every program would test it (@C125).

**Instance 1, built** (`src/lower/decode_view.rs` decides, the C writes it:
`src/c/body/decode_view.rs`, the `DV_BIT` twin in `src/c/mod.rs`, the `loft_dv_*` helpers in
`loft_rt.h`; `rule_tags.py sites @FR-R-DecodeView` lists the sites).  The twin layout is the
record itself: an ENUM whose every text- or byte-string-carrying variant leaves the record's
last eight bytes free keeps the span there — two 32-bit words, the length and then the start
plus one under the top bit, both `0` for the owned form, so the store holds no 64-bit value
for it — with the field itself null, so a release frees nothing for it and a copy or a shallow
move carries the word with the record's bytes.  A variant minted as a record of its own is the
variant's size and has no such room: a region that mints one declines.
- The ROOT is a function whose one byte-vector parameter B (not `&`, no other parameter but
  numbers, texts and hidden buffers) it hands to a call answering a decoded value; it names B
  as the frame (`cx->dv_frame`) for the length of its call, in its frame wrapper — a root's
  `__wr` work twin under a wrapper of its own — and gives the previous one back after it.  A
  root takes no `(R-Transient)` site: its decoded values stay in the store, where the span
  words are.  (1) is the read-only
  walk: B and every parameter it is handed to may be read for a length, read under a getter,
  sliced or text-run, and handed to a region call — anything else, an element address outside
  a getter included, declines.  (2) and (3) are the region's closure: every loft function a
  value of the enum (or a record or collection holding one) reaches joins the region, the
  root may not return one, and a native, a function reference, a `yield` or a `par` declines.
- Every region function is written again as its `__dv` twin, beside its own body for the
  callers outside; every call a twin or a root makes to a region function names the twin,
  whatever other variant (`__rg`, `__d`) the call takes.  A text run of a parameter that is B
  at every call writes the span when its guard holds and the bytes are UTF-8 — (5) — and the
  owned text otherwise (`loft_dv_span_text`); a byte slice sets its local's span word
  (`loft_dvs<v>`), the local's move writes it, and the local's holder is placed only on the
  guard's fallback path.  Every other write of a span field clears the word.
- (4) in instance 1: a text field is read through `OpGetText` or a borrowed bind of it, which
  answers the frame's bytes for a span (`loft_dv_text`); a byte-string field is never READ in
  a region — a read declines the root.
- Not yet admitted: a frame held in a local of the root, a struct (no free bytes), a byte
  string read as a value.

pluginabi `check_request`, `req_op`, `reply_is_ok` and `reply_err_code` admit roots over
cbor's `read_value` (which writes byte-string spans directly through `(R-SliceInto)` into
`CBytes.value`); `req_state_b64`, `req_arg_b64` and `reply_out_b64` read a decoded byte
string, the third case above, and keep owned fields.  Switch `LOFT_NO_DECODE_VIEW`;
trace `LOFT_TRACE_DECODE_VIEW` names each root admitted and each one declined with the
mention that declined it.  Guard `tests/scripts/a-decoded-text-is-read-where-it-lies.loft`,
its value cells hand-computed on both backends — a lookup by key, a format, a length and a
character walk, invalid UTF-8, an empty text, unread byte strings, a nested map, a copy, an
owned value beside a decoded one, a pooled buffer refilled with an integer and then texts,
and the declines: a byte string read, the frame written after the decode, a decoded value
returned, a span variant minted alone.  Its planted defect reads a span one byte late; the
pin `tests/decode_view.rs` holds the roots, the region and the span writes on the emitted C.

**The structure clause (@C141, read once) — instance 1 BUILT.**  Instance 1 of the rule keeps a decoded value's
LEAVES in the frame and still builds its structure: `check_request` mints a map, a vector of
three entries and an enum value per key and per value, about 40 % of the call, to read one key.
The owner extended @C141 to that structure for a value read once:

```
  (R-DecodeView)'s STRUCTURE clause: a decoded value V — the result of a decode
                 call over B, its records, vectors and enum values built only from
                 B's bytes and from each other — is held as its POSITION in B (the
                 offset of its encoding) and nothing of it is built, when (1)-(3)
                 hold and its leaves meet (4) and (5), and ALL of:
                 (6) V is READ ONCE: across the region (2), V and each part of it is
                     reached by ONE chain of holders — a return hands it up, an
                     argument hands it down — and read by one walk; no holder is read
                     again after the walk has moved past it, and none stores it;
                 (7) every read of V or of a part of V is one the encoding answers at
                     the part's position: an enum tag (the head's major type), a
                     number field (the head's argument), a text or byte-string leaf (a
                     span, as instance 1), and a vector of parts walked IN ORDER from
                     its first element (a map's entries, an array's items), each step
                     decoding the next head from B.  An index, a length the encoding
                     does not state, a reverse walk or a second walk declines;
                 (8) VALIDATION is not deferred: whatever the decode answers about the
                     whole of B — that it decodes, where it ends, the refusal of a
                     truncated or non-canonical frame — is computed in full before the
                     first read of V (by the decode's (R-DeadResult) twin, which builds
                     nothing), and a refused frame gives V the value the decode answers
                     for one, so every read answers what the built value answers;
                 (9) a part that leaves the walk — a leaf copied into an owned slot, a
                     part returned (`return e.value`) to a holder outside the chain —
                     is BUILT there, from its position, as the plain decode builds it.
                 Declines, building V as written: any of (6)-(9) unproved; a decoded
                 value kept, handed out of the chain, or walked twice.
```

**In words.**  A value the program walks once, start to end, can be read off its encoding as
the walk goes: the encoding already holds every tag, number and leaf in the order the walk
asks for them.  (6) is what makes the position a faithful stand-in — one walk, so no part is
asked for twice or out of order — and (7) lists the reads an encoding answers at a position.
(8) keeps the one thing a lazy reading would change: a frame the decode refuses is refused
before anything reads it, so a malformed tail cannot hide behind an early match.  (9) builds
what escapes, so a value the program keeps costs what it costs today — the rule the owner set:
a kept value is a built one.  A value inspected more than once is the case of
`(R-SharedCall)` and `(R-DeadResult)`: built once, only the parts read.

**Instance 1 of the structure clause, built** (`src/lower/decode_structure.rs` and
`decode_structure_scan.rs` decide, the C writes it: `src/c/body/decode_structure.rs`,
`loft_ps_text` in `loft_rt.h`).  It rides on the view clause's roots, region and frame.  The POSITION of a value is the scalar arguments of the
decoder call that answers it: `decode(b).value` is `read_value(b, 0, 0).value`, a map entry's
key is `read_value(b, p, d + 1).value` for the `p` the loop handed that call.  The frame does
not change while a position lives ((1), the region's read-only walk), and the decoder answers
from its arguments and the frame alone, so running it again at a position takes the same path
and answers the same value.
- The PRODUCER is a recursive region function answering a record of one view-enum field and
  scalar fields, from one frame parameter and scalar parameters.  Its SHAPE TWIN `P__ps`
  drops every statement that only builds — a mint, a field write, an append, a release,
  whose operators are a closed list that report no fault — and keeps every test, loop and
  scalar, so its scalar fields are the plain form's; each `return` answers the variant's tag,
  ONE slot (a number, or a text run's span `(lo, hi)` when the run's guard holds) and the
  scalar fields.  A field only the built value holds — a text that is no run, a byte string
  — answers a marker, and a read of it calls the plain decoder at the position (`P__pst`)
  and takes the field from the value it builds: (9) for a leaf.  Its WALK TWIN `P__psw<k>`
  runs the same body and hands each element appended to the walked vector field — the
  positions of the calls its parts were moved from — to a closure, stopping at the closure's
  first answer.  The closure is a C function of its own (`G__psc<n>`, a `loft_ps_fn`), its
  statements written by the consumer's writer; it copies the locals it names in from the
  site's address array at its start and back at each of its exits, and a `return` inside it
  writes the site's answer and stops the walk.  A walked local may only be appended to and moved into its field, and a
  call's position must not be reassigned between its part's binding and the append.
- A CONSUMER is every other function of the root's chain, written as its twin `G__ps` taking
  the frame first; a root is written in that form under its own name.  It holds a value as a
  struct (`loft_tup<n>`): `(0, position…)`, or `(2, 0…, tag)` for a unit literal it returns;
  a decoded record as `(position, scalar fields…)`; an element as a struct of positions; a
  `null` answer from a `-> const &T?` consumer as `(2, 0…, 255)`.  The reads (7) admits:
  the tag (the shape, computed once per arm, including after an `is` prelude), a number,
  boolean or text field inside the arm that proved the variant, a scalar field of the record,
  an in-order walk of a vector field (`for e in v.entries`, or `for i in 0..len(entries)`
  where `entries` and `i` appear only as `entries[i]`, the loop's body becoming the walk
  twin's closure, which leaves only by `return`).  An arbitrary index, a length, a second
  walk, a value stored or handed to a non-loft function declines the root.
- (6) in instance 1: a tag test reads the head and a field read inside its arm is part of
  that match; a walk, a copy, a hand-off to a consumer or a return HANDS a position ON, and
  a position handed on twice declines.  No position made outside a loop or a walk is read
  inside it, and no consumer reaches itself, so each part is decoded a bounded number of
  times.
- (8) holds by construction: the record the root reads `ok` and `next` from is the decoder's
  own scalar answer, computed by the shape twin over the whole frame before the root reads a
  position, and a refused frame's position answers the decoder's value for it.
- A positional body is written statement by statement and keeps no vector hoist, so every
  statement meets the clause.  A twin the C cannot write takes the clause away from the whole
  unit, and a root it cannot write keeps its built form; the trace names either.
- Not yet admitted: a byte-string field read, an arbitrary index into a vector, a decoder
  with two slot fields in one variant, a consumer that is recursive, a walk inside a walk.

A position decoded where it was made — the decoder's own call in `decode`, each part a walk
appends — carries that decode's tag and slots, so no reader decodes its head again.  pluginabi
`check_request` reaches the clause through the view clause's roots; the measurements are in
[the companion](rewrites-history.md#r-decodeview-on-the-c).  Switch `LOFT_NO_DECODE_STRUCTURE` (instance 1 of the view clause alone); trace
`LOFT_TRACE_DECODE_STRUCTURE` names each producer and root admitted and each decline with its
reason, `=2` also prints each consumer's IR.  Guard
`tests/scripts/a-decoded-value-is-read-at-its-position.loft`, every cell hand-computed on both
backends — lookups found, absent, duplicated and under a number key, a number and a boolean, a
label only the built value holds, an array summed, a nested lookup, a find in an array of maps,
the status alone, invalid UTF-8, a frame one level too deep, truncated, or with a trailing
byte, an empty map, and the declines: a second hand-off, a read in a loop, a value returned.
Its planted defect hands every part of an entry at the key's position; the pin
`tests/decode_structure.rs` holds the roots, the twins, the walks and the switch on the emitted C.  The side-by-side run
of both forms under `LOFT_HOIST_VERIFY=1` the clause names is not built: the switch A/B and
the interpreter are its falsifiers.

### A dying value's blocks are handed to the value built after it

```
  (R-HandOver)   in one function, a VECTOR v that DIES at a statement D — a local rebound
                 or leaving scope, the field of a record that is dropped by a keep, a
                 remove or a truncation — and a vector w of the same element type BUILT at
                 a statement B in v's store, from empty: when D precedes B on every path,
                 nothing between them reads v, and v's owner is its only holder, w TAKES
                 v's block — the reference moves to w's slot, the owner's slot is set to 0
                 so its release frees nothing there, and w's length is set to 0 — and w's
                 elements are appended as written, growing the block where its capacity
                 does not hold them.  A record of vectors hands each vector field on in
                 turn.  THE ROTATE CLAUSE: in `v += [n]; S; drop the first k of v`, S
                 reading no element of v and k answered by `len(v)` alone, the pair is
                 decided at run time before the append: where k would be exactly the count
                 appended, v[0]'s vectors are handed to n's slot, n's elements are appended
                 into them, and v's slots rotate left by that count; otherwise the
                 statements run as written.
```

**In words.**  A vector released and a vector of the same element type claimed, back to back,
is the store handing a block to itself through its free lists — about 290 instructions a pair
where the hand-over is three writes: the reference moved, the old slot zeroed, the length
reset.  Nothing about the block's contents is assumed: the length is 0, so the old elements
are past it and are no part of the new value (`@FR-H-Claim`), and every element w holds is one
the append writes.  The capacity is the only thing carried over; a w longer than it grows as
any append grows.  Rust gets it from ownership (a `Vec` moved out of a dropped slot and
`clear()`ed, or `clone_from`); here the compiler proves it, because the death and the birth sit
in one function and the dying vector has one holder.  The ROTATE clause covers the
bounded-history shape — append the newest, drop the oldest — where the death comes AFTER the
birth in the source: when the drop takes exactly what the append added, both orders leave the
same vector, so the oldest entry's vectors take the newest one's elements and the slots rotate
instead of shifting.

**The rotate clause, as built** (`src/lower/hand_over.rs`, the C's rotate in `src/c/body/apart.rs`,
`Stores::rotate_into` on the interpreter).  The
site is the append group (`OpNewRecord` · a FRESH `OpCopyRecord` · `OpFinishRecord`), S, and
`if K < len(h.F) { g(h, len(h.F) - K) }` where `g`'s body is null inits, early returns
PROVED false at `n = 1, len = K >= 1`, ONE `(R-Compact)` keep `[n, len)` of its first
parameter's field, and statements that touch neither the field nor a call.  The emission is

```
if stores.rotate_into(&h.F, &src, elem_tp, K) { S; g__nk(h, 1) } else { <the range as written> }
```

`rotate_into` admits when the vector holds exactly K elements of a type whose owners are plain
vectors and nothing else, no block element 0 owns is in the referenced set, and `src` is a
record outside the vector; it copies `src`'s bytes into element 0, its vectors into element 0's
blocks (grown by `resize` where too small, freed where `src`'s is empty, claimed where element
0's is), and rotates the slots left by one.  `g__nk` is `g`'s body without its keep statement —
the rest of `g` (`h.cursor -= n`) runs.  A source INSIDE the vector cannot arrive here:
`history_push(t, t.es[1])` is refused at compile time (`push` grows `h` while `e` references
into it), and `rotate_into` declines it as a defence.

**Measured** (dryopea `truncate_to`, interleaved on one core, same runtime): 52.1 → 43.2 µs,
**−17.1 %**, hash unchanged; the routine looped alone 1.01 → 0.85 s.  The hand price, −34 %,
also removed the `truncate_to` call (a no-op on a steady push) and the build of `e`, which the
clause leaves.  The truncating take that preceded it measured a loss and is not built
(`rewrites-history.md`).

**What it may not do — the limitations** (written for the general rule; the rotate clause
meets each by the run-time test above).

- **One function, one store.**  v and w meet in one function body, and w is built in v's
  store.  A value that dies in one CALL and a value of its type built in the NEXT one
  (`truncate_to`'s oldest entry, dropped by push N, against push N+1's append) is out of
  reach: handing the blocks across the calls needs something to hold them between, a second
  kind of object `@C125` rules out.  The rotate clause exists because inside one call the
  same pair is reachable.
- **Death before birth, or a reorder the clause proves.**  Outside the rotate clause, D must
  precede B on every path.  The rotate clause proves its reorder from the shape alone (no
  element read between, the count from the length) and still decides at run time.
- **The only holder.**  v may have no outstanding view (`(R-View)`, a borrowed element) and
  no stored reference: a record a stored reference named keeps its position
  (`@FR-H-Removed`, the store's tombstones), so a block in the store's referenced set is
  released and w claims, as written.  The run-time test is that set's membership.
- **Vectors, of scalars or plain records.**  A vector whose elements own no heap is handed on
  whole; one whose elements own vectors or texts would hand on a block holding references the
  length reset abandons, so it declines until the elements are released first (their own
  hand-over is the next step).  Keyed collections are out: their tables are read through
  hashes and links a length does not reset.
- **No holder outlives the pair.**  The hand-over happens inside the one runtime call that
  makes it; a reused block is never free and never unowned, so no store walk, leak count or
  image sees a new state.

**The work to admit it into routines.**

1. **The death and birth sites, named in the IR.**  Deaths: `OpFreeRef` of a local, a
   rebind's release, `(R-Compact)`'s keep and its dropped range, a remove, a truncation.
   Births: `OpCopyRecord` into a `COPY_FRESH_DEST` slot, a literal mint.  One pass in the scope phase pairs them by element type and
   root store, with dominance (D before B on every path) and a use scan (no read of v
   between).
2. **Callee effects at the caller.**  `history_push`'s death is inside `drop_oldest` and
   `truncate_to`, calls whose bodies are one `(R-Compact)` keep each.  The pass needs the
   keep visible at the call: the callee inlined (`(R-InlineLeaf)` declines it today: "a
   non-scalar variable"), or a summary of the callee as `keep range [k, len) of
   h.entries`.
3. **The runtime half.**  None new for the hand-over itself: the reference move, the zeroed
   slot and `len = 0` are three writes, and the append is today's.  The rotate needs
   `keep_vector_range`'s rotate form, which moves the dropped slot's bytes to the tail
   instead of releasing what they own, and the referenced-set test (`@FR-H-Removed`) on the
   handed block.
4. **The rotate recogniser.**  `v += [n]; S; if len(v) > K { drop_first(v, len(v) - K) }`
   with S scalar-only on v: the guard `len(v) == K` (and, here, the cursor test that the
   truncation drops nothing) computed before the append, the hand-over form in its arm, the
   statements as written in the other.
5. **Guards.**  Cells: a view into the dying entry held past D (declines); a stored
   reference to it (tombstone, declines); a w longer than the handed capacity (the append
   grows it); a vector whose elements own heap (declines);
   a drop count that is not the appended count (rotate declines); the interpreter as
   oracle, `LOFT_POISON=1` and `LOFT_POISON_CLAIM=1`, the leak check, and the census showing
   the claims gone.  Switch `LOFT_NO_HAND_OVER=1`; trace `LOFT_TRACE_HAND_OVER=1` naming
   each pair admitted or declined.

**The division (an owner ruling).**  The vector hand-over is this rule's canonical case:
storage whose size is only known at run time, kept across statements, where the block and its
capacity are worth carrying from the dying value to the new one.  It may serve more shapes,
but a separate fixed-size object — a record whose fields are scalars, or a value whose size the
type fixes — is not one of them: it lives on the stack (`(R-Apart)`), where it needs no block
to hand over at all.

**Beside `(R-Apart)` — the store against the stack.**  The limits above are a stack slot's:
one function, the only holder, the old value dead before the new one is built.  They describe
the hand-over PAIR, not the value whose blocks change hands, and the two rules split on that.
A value that lives and dies inside one frame — built, read, handed down, never kept — needs no
store at all: `(R-Apart)` holds it in the frame (no claim, no release, no DbRef, no bounds test
per access) and converts it at its first boundary.  A value that outlives the frame — an entry
a collection keeps across calls — must be in a store, and only there can its blocks be handed
on.  In `truncate_to` both occur: the driver's `e` is frame-local (built each iteration, read by
`history_push`, copied into the timeline, refilled) and is a stack candidate, while the
timeline's entries live fifty pushes and are this rule's.  `e`'s build through the store
costs ~530 instructions a push
(~15 %: headers resolved per push, the refill's clears, the copy's reads of `e`'s blocks); held
apart it is a few writes, and the conversion is the copy into the timeline the rule already
makes (*est.* −12–15 % beside the hand-over's −34 %, ≈ 2.2–2.3×).  `(R-Apart)` does not reach `e`
because its instances are `float` vectors built by fixed-length literals; a record of vectors
of RECORDS, built by pushes, needs the instance-3 form (an inline buffer with a heap spill) for
record elements and a twin of `history_push` taking the apart value.  `panel_build` is the
purer case: its whole panel is frame-local (built, hit-tested, read, rebound each frame), so
the ~19 claims and ~19 deletes a frame vanish with `(R-Apart)` alone — once it holds texts and
vectors of texts, which it does not yet.

**The rotate clause is built** (switch `LOFT_NO_HAND_OVER=1`, trace
`LOFT_TRACE_HAND_OVER=1`; guard `tests/scripts/158-rotate.loft` — every cell hand-computed, the
interpreter as oracle, both switch states under `LOFT_POISON`, `LOFT_POISON_CLAIM`,
`LOFT_STRICT_STORES` and the leak check, falsified by sabotage; pin `tests/hand_over_rotate.rs`).
The general hand-over (a death before a birth, paired by the scope phase) stays PROPOSED, and
for the reason the truncating take measured: on the exact-size free lists a release followed by
a claim of the same plan already reuses the block, so a hand-over pays only where it also
removes bookkeeping — the slot claim, the record finish, the shift — as the rotate does.

### A reference parameter is a local the body copies in once

```
  (R-RefParam)   every `loft_ref` parameter `p` a written C function's body names is taken
                 as `p__in`, and the body's first statement makes the local `p` of it
                 (`LOFT_REF_IN(p)`): under gcc field by field, `store_nr`, `rec`, `pos` and
                 the pad each written on its own; under any other compiler the plain copy.
                 The body is unchanged, so it reads and writes the same values; nothing else
                 names `p__in`.  Site: the C writer's last pass over each function
                 (`tidy_unit`); the program is the same program on every backend.
```

**In words.**  @PLN210 P23.  A reference is 16 bytes and travels in two registers; gcc spills
them as the two eightbytes they are, and a body that then reads `rec` and `pos` together —
a held address, a compare of two references — reloads them with ONE 8-byte load across the
two stores, which the processor cannot forward: a stall of a dozen cycles on every call.  The
trailing pad (`loft_ref`'s comment in loft_rt.h) took `rec|pos` out of one register but not out
of one load.  Copied field by field, the local's `rec` and `pos` are values gcc keeps apart.
cbor `decode` 3.77 → 2.55 ms on gcc (2.47× → 1.67× its twin), hex_recover `forms_upto` −18 %,
zttext `materialise` +6 %, every other library routine within ±3 %.  clang never stalled
here and paid for the field-wise copy (cbor `encode_bytes` +31 %), so clang keeps the plain
copy, which it folds away.  Switch `LOFT_NO_REF_PARAM_COPY`; its guard is every program the C
sweep runs, since every function with a reference parameter takes the copy (a copy that drops a
field fails the corpus at once).  Site: `ref_params_copied` in `src/c/tidy.rs`, `LOFT_REF_IN`
in `src/c/loft_rt.h`.

### A vector or slice walk no element move can reach keeps its plain step

```
  (R-WalkPlain)  a walk over a vector or vector slice whose body and filter contain no `yield`,
                 no unresolved `CallRef` and no call of a function that makes one, no
                 element-moving operation (`insert`, `remove`,
                 `clear`, `keep_range`, `prepend`, `rotate`, or a `Col-Group` sibling removal —
                 except the walk's own inline `x#remove` on a whole-vector walk without `x#last`
                 that runs once in a pass, which rewinds its own counter in place, and an
                 insert, a removal or a `clear` the body of a vector or slice walk makes by a
                 name of the walked vector — a keyed lookup at a key the body keeps is one —
                 and a record leaving a linked group through any member on a whole-vector
                 walk, which it follows beside the move), no append to the walked vector
                 (through a link to it or to its holder, or a callee; the body cannot name it),
                 and no outer-holder growth on an enclosing vector of holders
                 that the walk cannot re-read, keeps its plain counter step without
                 registering in the active-walk table (`OpWalkBegin` / `OpWalkStep` /
                 `OpWalkEnd`).
```

**In words.**  `(I-Position)` requires a vector or slice walk to follow element shifts and halt
on an opaque reorder, which costs a walk-table slot and per-step lookup only when the body can
suspend (`yield`), call an opaque function value (`CallRef`), move elements of the walked vector
(inline or through any direct/monomorphised/forward-declared callee, `@FR-F-Order`), append to
it, or grow an enclosing vector of holders (`holders[0].items`).  The plain step reads the length
once, so an element appended ahead would not be given in its turn; the body cannot name the
walked vector to append (the mutation guard refuses it), but a link bound before the loop or a
link to its holder reaches it (`LOFT_NO_WALK_GROW_DECLINE=1`; guard
`loft-suite/rules/iteration/I-Position/an-element-appended-through-a-link-is-given-in-its-turn.loft`).
When none of those is reachable after pass 2, the plain counter step answers identically with zero frame-slot or runtime overhead, leaving
`(R-Header)`, `(R-ForwardWalk)` and `(R-Base)` untouched.  A move rooted at ANOTHER parameter
is a move of the walked vector only where the two may be one store (`(F-ParamHeap)`): not where
the moved place's declared type is apart from the walked vector's (`LOFT_NO_WALK_APART=1`), and
not where every call that can reach the function hands the two parameters stores that are
apart (`LOFT_NO_WALK_APART_CALLS=1`; a function taken as a value, one no call names, and one
a unit built without its callers exports — a library's `pub` function, the standard library —
are never shown so).  Two arguments read under one variable are apart where they read
different fields of one struct record, each its own storage, and a choice is apart where every
arm is (`LOFT_NO_WALK_APART_PARTS=1`, `LOFT_NO_WALK_APART_CHOICE=1`; guard
`loft-suite/rules/rewrites/R-WalkPlain/two-fields-of-one-record-are-apart-and-a-choice-is-apart-when-each-arm-is.loft`).
An argument that is new at the call is apart from the others: a call's
result delivered into the buffer its caller hands (`LOFT_NO_WALK_APART_RESULT=1`); a block is
where the place it ends in is, when each base of that place is a store the block opens or a
variable from outside it (`LOFT_NO_WALK_APART_BUILT=1`).  A `-> &` result, a block ending in a
temporary of its own and a value holding a stored reference are shown apart from nothing.  Nor does a move reach a step when every path after its statement reaches
a `return` before any `break` or `continue`: the walk takes no step after it
(`LOFT_NO_WALK_EXIT=1` reads the whole body).  A holder's growth moves the storage a view
taken before the loop names, but not a root above the holder: a walk that only growth reaches
re-reads its vector at each use through the expression that defined the view, down to such a
root, when that expression is field and element reads with constant, once-assigned or
unwrapped (`x!`) indices (`LOFT_NO_WALK_HOLDER=1`; guard
`loft-suite/rules/rewrites/R-WalkPlain/a-walk-only-a-holders-growth-reaches-re-reads-its-vector.loft`).
A move the walk's own body makes on the walked vector, by a name the body neither re-binds nor
hands on, is followed where it is made: beside an insert or a removal before the current
element the index moves one.  A forward walk steps to a cursor kept beside its index, one past
it, which each move shifts as it shifts the index; the removal of the current element leaves
the cursor on the index, where the element after it now is, and an insert there lands in the
gap the element left, behind the walk (`(I-Position)`; `LOFT_NO_WALK_FIXUP=1`, guard
`loft-suite/rules/rewrites/R-WalkPlain/a-walk-that-moves-its-own-vector-follows-each-move-without-the-table.loft`).
A walk over a slice is followed the same way, on the slice's own cursor; the bound its step
reads, the end forward and the start walking `rev`, moves with each move before it, so the
slice keeps its elements (`LOFT_NO_WALK_FIXUP_SLICE=1`).  A `clear` leaves nothing ahead: a
forward walk stands before the first place, `i = -1`, and gives what is added later; a reverse
walk ends.  A body that clears and reads `x#index` keeps the table, where `x#index` stays the
position x was removed at (`(I-Index)`).  `x#last` reads the cursor, which after the
element's own removal is the element that took its place.  The walk knows when its element
is gone (the cursor on the index forward, a flag walking `rev`, `i < 0` after a clear), and
an own removal then removes nothing (`(I-Remove)`), so an own removal that can run twice in a
pass, written twice or inside a loop of the body, takes this form (guards
`loft-suite/rules/rewrites/R-WalkPlain/a-walk-over-a-slice-or-one-that-clears-follows-its-moves-without-the-table.loft`,
`loft-suite/rules/iteration/I-Remove/2846-a-second-own-removal-in-one-pass-removes-nothing.loft`).
A keyed lookup at a constant key, or at a variable the body does not assign, names one record
for the whole walk: a key field cannot be written, and a removal, replacement or clear of the
keyed collection is a move of the walk's holder.  So a move through `db.bags["a"]!.items` is
one by the walked vector's name, and two lookups at two constant keys are apart (guard
`loft-suite/rules/iteration/I-Index/2852-a-walk-over-a-keyed-lookup-follows-a-move-through-the-same-lookup.loft`).
A record leaving a linked group through any member (`g.by_id[k] = null`, `(Col-Group)`) leaves
the walked vector at a place only the store knows.  The walk reads where the record lay from
its own element: the element itself, the one before it (its element then stands one lower),
or after it.  It follows the move as a removal there.  Over a slice, whose bound needs the true
place, the table keeps it; a walk on the table still has its `x#index` moved so (`(I-Index)`).
A keyed member's own unlink moves no vector (guard
`loft-suite/rules/iteration/I-Index/2851-a-walk-follows-a-record-leaving-its-linked-group-through-a-keyed-member.loft`).
A `&` bind at the walked vector (`bv = &buf`) is a name of it, and a move through either name
is followed (`(B-Ref-Alias)`).
A closure the body calls moves the caller's place each capture was built from, read off the
walk's own snapshot (`LOFT_NO_WALK_CLOSURE_BUILDS=1` reads none).  A function that calls its
function parameter runs what its caller hands it: the handed value's moves are mapped at the
call, through the places the function hands on to it.  A function that reaches a call of a
value no bind resolves and no parameter holds may move anything, so a walk that calls one stays
on the table (`LOFT_NO_WALK_OPAQUE_CALLEE=1`; guard
`loft-suite/rules/iteration/I-Position/2840-a-walk-follows-a-move-a-closure-over-the-walked-vector-makes.loft`).
A walk whose holder grows as well re-reads its vector past the growth too.  A walk over
`vv[k]` whose holder `vv` inserts or removes in the walk's body reads its vector at `vv[at]`,
`at` moved beside each such move by the same fix-up; the removal of the walked vector ends the
walk (`LOFT_NO_WALK_HOLDER_MOVES=1`); a walk over `vv[k]!` re-reads the chain the unwrap
checked.  A move is followed only where its expression is the walk's own: the place match
erases an element's index and reads a bind, a copy, as its source, so it says which vector a
move may be, not which it is.  A move of another element of the walk's holder at another
constant index (`vv[0]` beside a walk over `vv[1]`) reaches no walk the form follows, since the
form follows no move of the holder itself (guard
`loft-suite/rules/iteration/I-Position/2834-a-move-of-a-sibling-or-a-copy-leaves-the-walks-index.loft`).  Every other move — through
a callee, a function value, another parameter shared at a call, a sibling or a copy that may be
the walked vector, a vector read under a keyed lookup whose key the body assigns — keeps the
walk on the table, which
follows any move.  A walk's source read
through `x!`, a `??` default or a choice is where each value it can be is (guard
`loft-suite/rules/iteration/I-Position/2833-a-walk-over-an-unwrap-a-default-or-a-choice-follows-the-moves-of-what-it-walks.loft`).
The table is what the compiler falls back on where it cannot prove a form (`@C195`), and each class it
keeps has a case: a move through another parameter some call may hand the same store, a move
in a callee (two deep: `f6`), a function value that may hold any function, recursion under a
walk (`f1`), a generator that walks what its caller moves (`f4`), a cursor that leaves its
frame, and a reorder the compiler cannot see — the cases under
`loft-suite/rules/iteration/I-Position/`.  Switch `LOFT_NO_WALK_PLAIN=1`
registers every vector and slice walk (`both-backend` switch A/B); guard
`loft-suite/rules/rewrites/R-WalkPlain/a-walk-no-move-can-reach-keeps-its-plain-step.loft`.
Sites: `Parser::register_moved_vector_walks` in `src/parser/walk_position.rs`,
`Parser::after_pass2` in `src/parser/passes.rs`.  Its reach is held by the walk census
(`scripts/walk_census.py`, a PR step): it gives the self-hosted compiler's entry programs to the
compiler of `main` and to this one, and a walk that only this one leaves on the table fails it, since
every answer stays right and no test can.

### Proposed clauses on existing rules

Each extends a rule above with one admission the measured rows need; the rule's own switch,
trace and falsifiers apply, plus the cells named here.  Priced in
`bench/portal/analysis/over-9x.md`.

- **The split-table verdict, for `(R-TextBorrow)`.**  A `Set(t, split(…))` whose `t` is a
  split table `(R-SplitTable)` lowered is not a store write, and neither is the mint or a
  free of the buffer the table leaves dead.  **BUILT** for the walk: `borrowed_text_walks`
  reads each statement of the loop as emitted (`as_emitted_by_tables`, `src/opt/hoist.rs`),
  every other statement judged unchanged; guard
  `loft-suite/rules/rewrites/R-TextBorrow/a-walked-text-borrows-beside-a-split-table.loft`, whose element-replacing
  cell is the one a dangling borrow fails.  Still PROPOSED: `(R-Header)`'s loop clause
  admitting by the same verdict.
- **The match-binding clause, for `(R-TextBorrow)`.**  A text bound by a match pattern that
  the arm reads only as a text VALUE — an operand, a `text` argument the callee does not
  store, the source of a format into another slot, `size`, a comparison, a `Str` result —
  never writes, links, captures or stores it, and the arm writes no store of the subject's,
  is a borrow of the field (`&str` from `get_str`): no `String` is built.  The walk clause
  borrows an element for an iteration; this borrows a field for an arm under the same
  value-only reading.  Cells: an arm that appends to the subject's vector after reading the
  binding (declines); one that stores the binding into another record (copies).
- **Text-bearing elements and the work text, for `(R-WorkBuffer)`.**  `vector<τ>` with τ a
  record of scalars and texts is admitted under the mention test unchanged PROVIDED the
  callee refills it under the text clause (otherwise the per-call release is what the pool
  was meant to remove); and a function's `__work_*` text local is the same buffer one level
  down, pooled per frame, with an assignment of the empty literal to it emitted as `clear()`.
- **A field MOVE covers, for `(R-CompleteWrite)`.**  `group_covers_type` counts an
  `OpMoveField` whose destination is the whole element (offset 0, the element's own type) as
  covering every field, so the mint is the no-prefill form.  Cell: `LOFT_POISON_CLAIM=1` over
  the `(R-MoveLast)` corpus — a prefill skipped wrongly shows as poison.
- **A held push WINDOW across a writing call, for `(R-PushRec)`'s apart-call clause.**  The
  clause holds the header; the length kept in a local and written once at the loop's end
  (growth by doubling, the record number re-read after it) priced cbor `decode` 5.15 →
  4.73 ms beside it.  It needs the window's close on every exit of the loop.

## Validating the emitted routines against their assumptions

Every rule above is an ASSUMPTION the emitted Rust makes about the loop it sits in, and the
emitted routines grow with each rewrite — a push header beside a twin call beside a view.
Two instruments check the assumptions, and the chapter is not complete without both:

- **at run time**, the checking forms under `LOFT_HOIST_VERIFY=1` (R-Switch): every
  holder-served read, write and push re-derives what it assumed and panics on a stale
  value — the cell corpora and the script guards run under it;
- **at emission time**, the EMISSION AUDIT (`scripts/emission_audit.py`, @PLN157 § V-r):
  over a `--native-emit` output it reads each function's preludes and holder uses and
  checks R-State (one `let __vh_N` / `__ph_N` per path expression per frame, every
  `get_elem_hoisted` / `vec_set_hoisted` / `push_hoisted` / `.len` naming the holder bound
  for its path), R-Refresh (no template append or growing op on a path while a holder for
  it is live in an enclosing frame) and R-Inputs (a twin call hands in exactly the holders
  its parameters name).  It runs over the cell corpora and the consumer bench in the gate
  and is the instrument that would have flagged the double holder before any run.

## Deviations

**OPEN: 0.**  Every closed entry is recorded in [rewrites-history.md](rewrites-history.md).
