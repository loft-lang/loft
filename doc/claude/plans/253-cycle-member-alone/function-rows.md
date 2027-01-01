# 253 — Design: one row per function

> "I want to be able to compile each function individually, in all cases (but we allow .c and .h split for glue). So
> build that. But we can allow within file and between file (with ship) to include them for optimizations."

(Owner: the goal of this design.)  Another function's body is therefore an optimisation's input and never an answer's: inside a
file, and between files under `--ship`.  The test is § The test: with every other body gone, each
function gives the same texts.

> "And that is independed of the eventual performance, this is vital for a lil version of loft."

> "And that is our short term goal. We can optimize the process later again when we need that but .c and .h split for
> glue code should already do most of it."

(Owner.)  So no step is weighed against speed, and none is done in Rust alone: loft in loft needs it as much.  What only makes
a build faster (R6's rebuild lists, R8's memory) comes after every function compiles alone.

**Status: being built, R0 first.**  § What would prove it wrong is the validation;
nothing large is built before its answers are in.  It would replace steps 6a and 6b of
[README.md](README.md), most of step 7, and the audit of step 8b.

## The rule

> **A file's C unit is made from its own source, the declarations it names, and the answers it
> asked about other functions.  Every such answer comes through one reader, from a row that is
> the same whether the other file was parsed or placed from its header.**

A caller knows nothing else about the functions it calls.  What a header does not say, no build
can use, the whole build included.  So a file built alone and the same file in a whole build
read the same things, and equal units follow from the construction instead of from a census.

> "So anything that is needed for correct code should be inside the header file"

(Owner.)  It holds for both kinds of header:

- **the loft header** (`.hdr` and its keys): the declarations and every fact.  A fact is worked out once, when its function is compiled,
  from its own body and the headers of the functions it calls (§ Circles).
- **the C header** (`.h`): what a function's C names of others.  A C text that needs anything besides its own body and the headers
  is wrong, also when the C compiler accepts it.

A body in a header is there for speed alone.  A fact that is missing is added to the header; it is never read from a body because the
body happens to be there.

### The loft header is the definitions, mapped, without their IR

> "And the header file should just be a mmap of the definition structure without the IR attached."

(Owner.)  So a fact is a FIELD of `Definition`, not a line of text, and a row is what the image holds of one function.

- **Today it is half that.**  `<unit>.hdr` is an image of the file's definitions, `code` and `variables` empty, and each
  definition of another file that they name is there as a stub.  Beside it lies `<unit>.hdr.keys`, a text: over the elaborator's 496
  files 133 MB of images and 27 MB of text, of which 17 MB are `@fact` lines, 4 MB `@calls` and 4 MB `@mentions`.
- **What goes into the definition**: every line of the text that is about one function (`@fact`, `@returns`, `@params`, `@writes`,
  `@swept`, `@buffer`, `@never_mints`, `@closure_params`, `@calls`, `@mentions`, `@declared`, `@bodied`).  What is about the file
  (`@use`, `@import`, `@alias`, `@source`, `@api`) becomes fields of the image's root.  The text file goes.
- **A callee is a definition number**, of a stub where it is another file's.  Placing a file renumbers it like every other number
  (`map_definition`), so a fact needs no name of its own for a function.  `@calls` spells keys only because it is text.
- **In the program the same field is read**, whether the function was parsed or placed.  That takes the `*_elsewhere`
  tables away, and the question "placed or parsed" with them.
- **Still IR in a header today**: a generic's template and the other three bodies that travel (§ The IR stays inside its file).
  Each needs its road before the sentence above is true; a constant's value and a default are values, and stay.
- **Open**: a mapped image has the file's own numbering, and the program another.  Today the definitions are copied out
  and renumbered.  Reading them where they lie needs the number of the file beside the number in it.

## What is wrong today

A header holds conclusions over the whole call graph.  In a circle of calls they support each
other:

```loft
// file a
fn f(e: E, n: integer) { e.ds.insert(0, D { n: n }); if n > 0 { g(e, n - 1); } }
// file b
fn g(e: E, n: integer) { f(e, n); }
```

Both headers say "disturbs parameter `e`".  Take the `insert` out of `f` and build file a alone:
`g`'s header still says it, `f` calls `g`, so `f` keeps it, and nothing supports it any more
(README finding 5).

`nulled_params_map` (`src/scopes/disturbance.rs`) shows that the information is there.  For a
parsed function it takes the places its body disturbs and a list of `forwards` (this parameter
is handed to that callee's parameter), and a work list closes them.  For a placed function it
reads the closed answer from the header, and the forwards are gone.

Three places hold what one function may know of another:

| Where | What is mixed |
|---|---|
| `Definition` (`src/data/definition.rs`) | the declaration; conclusions written back into it (`returned` and its deps, `returned_ref*`, `no_prefill`, `purity`, `store_facts`, hidden parameters in `attributes`); the body (`code`, `variables`), readable by all |
| `Data` (`src/data.rs`) | a second set of fields for placed and settled functions (`facts_elsewhere`, `params_elsewhere`, `returns_elsewhere`, `buffers_elsewhere`, `swept_borrows`, `pinned_classes`, `late_text`, …), so each reader must know which set to ask |
| `FACTS` (`src/scopes/placed_facts.rs`) | 32 named facts, own ones and closed ones alike |

## The row

| Part | Holds | Written by | In the header |
|---|---|---|---|
| **Declared** | the signature as the source has it; for a generic, its template as the parse left it | the declaration sweep | yes |
| **Facts** | per fact: the answer | the compile of this function, from its body and its callees' headers | yes, as fields |
| **Body** | `code`, `variables` | the parser and the passes | no |

Only the walk of the function itself reads its body.  With `code` and `variables` private to
that walk, a site that reads another function's body does not compile.  That makes the list of
step 8b complete, where an audit can miss a site.

### A fact is worked out once

A function's fact is its own body's part joined with what the headers of its callees say.  A callee off its circle
has its header already.  One on its circle answers by its declaration (§ Circles).  So nothing supports itself, nothing is
repeated, and a fact is final when its function is compiled.

A call through a function value has no callee to name: the safe answer of the fact, as inside a circle.

### Two stages

The compiler rewrites a body after the parse, and asks some facts before and after (`@p` lines in
today's headers).  A rewrite uses facts, so a fact taken afterwards depends on them.
The two are therefore separate fields, in a fixed order:

| Stage | Taken from | Read by |
|---|---|---|
| **P** | the body as parsed | the scope pass and every later rewrite before stage F; the hidden parameters |
| **F** | the body as the passes left it | the optimiser and the C writer |

For one function the compile runs *facts P, rewrite, facts F, write*, and nothing goes back.  Both read the finished
headers of the callees off the circle, and the declarations of those on it.

While bodies are still being parsed, functions that call each other read each other by
declaration, as @PLN251's group rule already says ([design.md](../251-front-end-in-strata/design.md)
§ The group rule).  This design adds nothing to that stage.

### Hidden buffers

A vector local a caller supplies (`@FR-R-WorkBuffer`) becomes a hidden parameter, so the callee's
answer changes the caller's signature.  It is a stage-P fact like the others: the
candidates in the body, and the buffers in the headers of the callees outside
the function's own circle of calls.  Inside a circle no buffer is handed on, so counting ends.
Today's `promote_work_buffers` already decides by the call graph; it reads bodies for it.

## The reader

`row(callee).ask(fact)` is the only way to an answer.  It records the question and the answer in the
list of the file being built.  That list is what decides a rebuild:

> A file is built again when its source changed, a declaration it names changed, or an answer on
> its list changed.

A site that forgets to record cannot exist, since the reader is the only road.  The driver after an
edit of file `m`:

1. compile `m` with every other file placed from its header;
2. compare its new header with the old one, field by field;
3. compile the files whose list holds a changed answer, callees before callers, and do the same with each.

Inside a circle a file reads only declarations of the others, so a changed fact does not travel around it: step 3 ends.
A file outside the marked ones is not opened.

## A whole build

It runs the same stages with every file parsed.  It has no shortcut through a body, and that is
the point: `unit == cut` can only break where a site does not use the reader, and such a site does not
compile.

## The IR stays inside its file

> **One thing reads a body besides the function itself: loft copying a function into its caller
> inside one file.  Nothing that crosses a file reads IR, and least of all a circle between files.**

(Owner.)  The unit of memory is therefore the file.  Its IR is made when the file is compiled and
released when its C or bytecode is written; what stays is its rows.  A circle between files needs
declarations only.  A circle inside a file needs nothing of its own: that file's bodies are there.

A function is visited once: its callees' headers are there before it starts, and nobody waits on its IR afterwards.

Four things cross a file as a body today (`Data::body_carried`, `body_travels`).  Each needs another
road:

| What | Why it travels | The road |
|---|---|---|
| a generic's template | the user's file makes the instance | its IR travels, as the parse left it ([below](#a-template-is-the-one-body-that-travels)); the instance is a function of the file that makes it, and its IR goes like any other's |
| a function its caller makes a version of (a `&text` or a group member handed over) | the version is the caller's | the same, or the version is asked for: the caller's rows name it, and the function's own file writes it |
| a lambda of a generic's instance | the instance names it | goes with the template |
| a default that may be a constant | the caller wants the value | the value is an answer in the row |

The standard library is no exception: a body every unit has is read as that unit's own text, or not
at all.  A copy across files is the C compiler's work, from the header text, in every build.  The
debugger, live reload and the prompt keep every feature they have; whatever they read of a body is
listed first (claim 11).

### One compile gives two texts and a definition

> "so we should compile into both C text and header text where the C text might be empty for the real glue functions. A
> function can even split in both glue and C code where more optimal."

> "So that is the way to let other files include the glue code via the C compiler. Inside the file we might directly
> include functions because we know that it might have a single user."

(Owner.)  A function is compiled alone, into header text (`.h`), C text (`.c`) and its definition with its facts.

| Function | Header text | C text |
|---|---|---|
| glue: a getter, a wrapper | the whole function, `static inline` | empty |
| ordinary | the prototype | the whole function |
| split | the short common path, `static inline` | the rest, called from the header text |

- **Between files the C compiler includes the glue**, from the `.h`, in every build.  The loft compiler reads no body of another
  file for it.  `--ship` may put the C texts together for more.
- **Inside a file loft may include a function directly.**  A function that is not `pub` and is never taken as a value has all its
  users in the file, so the file knows when there is one.  Included at its single user, it needs no text of its own.
  It stays an optimisation: with it off the function has its own text and the program means the same.
- **The split of a function other files can call is decided by the function alone**, never by its callers, so its texts are the same in
  every program.
- **Headers in a circle**: a file's `.h` gives all prototypes first and the inline functions after them.
- **Once in a program**: state, tables, the dispatch over function values and `main` have a C text of their own.
- **What no C text replaces is a fact.**  A caller's loft compile has to know that a callee may move a list, since that decides which
  copies and releases it writes.  Facts are fields of the mapped definition.

Not decided: what makes a function glue or split, and what of a private function's facts a header still needs.

### Inlining is never needed for the answer

> **A program means the same with every copy of a function into its caller turned off.  Copying
> only makes it faster.**

(Owner.)  So no answer, refusal, message or release may hang on a copy, and a design step that drops one
can only cost speed.  Two proofs, kept apart:

- **the meaning**: the whole suite ONCE with copying off, every kind at once, against the suite with it
  on; same output, same releases, no leak.  After that only the cells of the copying rules run both
  ways, plus each program that ever answered differently.  It checks that copying is done right; it is
  no second run of every test;
- **the speed**: the benches, on and off (claim 13).

A function on a circle of calls is never force-inlined: `on_call_cycle` (`src/c/mod.rs`) sees to that
today.  Inside a file it reads the file's own calls; for a circle across files the header's calls are
enough.  The switches exist per rewrite (`LOFT_NO_INLINE_LEAF`, `LOFT_NO_WRAPPER_INLINE`,
`LOFT_NO_GEN_INLINE`, `LOFT_NO_INLINE_READER`, `LOFT_NO_INLINE_APPENDER`, `LOFT_NO_INLINE_HOLDER_LINK`,
`LOFT_NO_INLINE_HINT`); the first proof sets them together.

## What goes

- the group job of the driver, `in_call_cycles` and `refuse_lone_cycles`;
- the `*_elsewhere` fields and the test "placed or parsed" at every reader;
- `LOFT_PLACE_OVER_PARSED`, `LOFT_NO_RENUMBER_VARS` and `LOFT_NO_PIN_RETURN_CLASS` as switches: what
  the last two turn off stays, as the only way.

## What it does not change

No program's meaning: an answer never changes without a word.  It does add refusals, on circles only (§ Circles), and each says what
to write instead.  `--ship` stays one unit.  A fact that reads the
callee's body for speed (`rebind_safe` "up to n callees deep") gets a field or is given up across files,
as a per-file build gives it up today; a program that gets slower by it is
the owner's decision.

## What would prove it wrong

Each row is a claim the design rests on, and the cheapest test that could break it.  A broken claim is
a result: send the case.

| # | Claim | Test | If it breaks |
|---|---|---|---|
| 1 | every fact is a term without "not" | go through the 32 facts, `@params`, `@swept`, `@returns` and the return class, and write the term of each; suspects: `dead_at` (hangs on the order of statements at the call), `buffer_complete` and `buffer_exits` (every exit), `return_class`, `rebind_safe` (a depth) | the fact stays closed, and names the files it keeps together |
| 2 | stage P's Own parts need no conclusion | under `LOFT_TRACE_ROWS`, list each question asked about another function before the parse snapshot; suspects: `forwards_foreign`, `buffer_exits`, `sub_rule_pure`, which the parser asks while it walks | a third stage, or the group rule for that fact |
| 3 | stage F's Own parts need no F conclusion | the same list, taken while the passes run | as 2 |
| 4 | solving from headers gives the whole build's facts | README finding 5's cycle, an edit that adds the fact and one that removes it, for `disturbs` and `appends_only`; then the buffers of finding 6 | the term is wrong or not complete |
| 5 | one answer whatever the order | the same with the functions and the files in shuffled order | a "not" is hidden in a term |
| 6 | a callee's fact never hangs on a caller in another file | `FnParamTargets` (`src/scopes/fn_param_targets.rs`) reads which functions a parameter may hold off every CALL of the function, and answers only for a private one: are all callers of a private function in its own file, instances of a generic and a `par` worker included | the fact belongs in the caller's term ("what parameter p does"), or takes the safe answer: count what that costs |
| 7 | few files are built again | an edit of one body in each of ten elaborator files, the changed answers counted | the facts are too fine; ask for less |
| 8 | it is cheap | the size of the headers over `lil_elab` with the terms of claim 1, and the time to solve them | store terms per file, solve only what an edit reaches |
| 9 | the reader reaches every site | make `code` and `variables` private in a scratch copy and count the errors by kind: own body, another's body, a carried body | the count is the size of the work |
| 10 | no IR has to be held for another file | on the elaborator: the peak of a whole build today, the share of `code` and `variables` in it, and the largest single file; then that file's visits with its IR kept, packed and parsed again | the visit that needs another file's body: name it |
| 11 | nothing needs a body after its C or bytecode is written | list every reader after that point: the debugger, `introspect`, live reload, the prompt, `loft test`, the store checker | that reader gets a row of its own, or that mode keeps its bodies |
| 12 | a template can travel as the parse left it | instances of the suite's and the libraries' generics made from the header against those of a whole build, the same C; with names, constants and private functions of its own file in it | the row carries what the template lacks |
| 13 | loft copies nothing across files that a program needs for its speed | the rewrites that copy a body (`body_seen`, `(R-InlineLeaf)`, the frame-result and store twins), each with "same file" as its condition, in a `--ship` build: the benches before and after | the routine and its loss go to the owner |
| 14 | no program needs a copy for its answer | one run of the suite with all switches of § Inlining set at once; afterwards the copying rules' own cells | that program is a defect of its own, cured before the copy across files goes |

Claims 1, 2 and 9 come first: they are read and counted, and nothing has to be built for them.

## Answers: claims 1, 2, 4, 5, 7, 9, 10, 11 and 13

Claims 1, 2, 4 and 5 were asked for a solver that is dropped (§ Circles).  What they counted stays of use: which
facts close over calls, which are promises, and how often a circle is met.

**1 holds for 30 of the 33 facts, and 2 falls.  4 holds for the three facts tried, 5 as far as it was tried.**
7 holds on 73 small edits, 9 is counted, 10 half measured, 11 read.  Claim 1 was read from the source; no term
was built.

### Claim 1: the facts as terms

| Form | Facts | What to know |
|---|---|---|
| own body only (8) | `compound`, `reassigns_ref`, `frame_records`, `handed_on`, `fills_buffer`, `host_answers`, `late_text`, `tuple_reads` | `handed_on` is a relation per callee already.  `tuple_reads` leaves out the functions a plan over the whole program twins (`apart_value::plan`): that exception hangs on callers.  `late_text` is what a parser pass did, not a reading of the body |
| `or` (12) | `swaps`, `whole_ref`, `removes`, `disturbs`, `keeps_closure`, `hands_on`, `runs_unseen`, `held_by`, `walk_effects`, `vector_writes`, `return_places`, `c_refuses` | see the bounds and the texts below |
| `and` (9) | `sub_rule_pure`, `appends_only`, `forwards_foreign`, `writes_buffer`, `keeps_offered`, `buffer_complete`, `buffer_exits`, `returns_non_sentinel`, `rebind_safe` | on a circle the first two answer yes today and the others no |
| join (1) | `return_class` | a term over exits, a callee's borrow replaced by the caller's argument; whether its join gives one answer in every order is not checked |
| text of a chain (1) | `par_write` | the first chain found is the refusal's words: a rule must choose one |
| **no term (2)** | `dead_at`, `stored_pairs` | below |

`@params` is an `or`, solved today by strongly connected groups (`ParamWalk`).  `@returns` is the return class
and a delivery read off the declaration.  `@swept` is the declaration as the first sweep left it.

- **`dead_at` breaks the claim.**  It walks the callee's body with the solved `disturbs` and `removes` as input, and
  compares that walk with one without the parameter.  It can be had in a later stratum, by the file's own walk.
- **`stored_pairs` probably does too.**  Each round walks the whole body again with the callees' pairs, and what a
  pair adds is carried on to later calls.  Its own part would be a function from pairs to pairs.
- **A promise does not always start at "holds".**  Seven promises answer "no" on a circle today.  Starting them
  at "holds" is a gain, and it changes C: each fact has to state its start.
- **Bounds.**  `vector_writes`, `return_places`, `forwards_foreign`, `buffer_complete` and `rebind_safe` stop
  after a number of calls.  The bound counts from the asker, and a placed callee starts it again, so a chain longer
  than the bound can answer otherwise alone than in a whole build (read, not run).  A term needs no bound, but for
  `return_places` and `walk_effects`, whose places can grow without end on a recursion.
- **Two answers depend on the order today.**  `callee_returns_non_sentinel` and `callee_appends_only` keep what
  they concluded about a function while a circle through it was still open.  Two probes of the second gave
  the same answers in both orders.  In `disturbs`, the cause that is met first stays, unless one is a reshape.
  `c_refuses` picks the least text among the callees answered so far.  The solver cures the first two; the
  other two need a rule that does not ask who came first.

### Claim 2: stage P's own parts do need conclusions

Counted over 686 suite programs (every sixth), front end only: questions asked about another function while
a body was being parsed, each once per program, asker and callee.

| Asked | Questions | Changes the body |
|---|---|---|
| the borrows of the callee's return (`call_dependencies`) | 13643 | yes |
| the return class | 283 | yes |
| `par_write`, `compound` | 76, 83 | a refusal only |
| the parameters written, rebound, linked | 46 | yes |
| `forwards_foreign`, `buffer_exits` | 36, 31 | yes |
| `return_places` | 26 | yes |
| `handed_on`, `frame_records` | 2, 2 | yes |

The sites are the ones that carry a trace, so this is a lower bound; `forwards_foreign` and `buffer_exits`
can be counted twice, as two traces see them.  `sub_rule_pure` was asked only after the walks.  Seven questions, six of `par_write` and one of
`return_places`, met a function whose own walk had not ended.

**The smallest change to the design** is one stage before P, for these answers, under the group rule of
@PLN251: a function outside the asker's circle answers with its conclusion.  One inside it answers with what its
first reading found, closed over the calls whose answer reaches the return (loft#3582); a list answered in a
buffer borrows no parameter (loft#3586).  Over the elaborator that misses no borrow the last reading finds (10
without it) and names 20 too many (69 without it): a local that looks into a parameter, which the last reading copies.
A call whose answer goes elsewhere must not count: a first form that counted every call added 3417 borrows, and the
elaborator was refused at 55 places for handing an answer on beside its container (`@FR-B-Disturb`).
They stay closed answers in the header, and the list of asked answers rebuilds a file when one moves.  Within a
circle nothing is taken from a conclusion, so nothing can support itself.  The price: an edit that moves
such an answer parses the files that asked again, callees first, instead of once.  Between the stages the facts
have an order too: `dead_at` comes after `disturbs` and `removes`.

**The borrows of a return, inside a circle.**  Counted: the calls whose caller and callee are in one circle,
where the callee's final return borrows a parameter the text names and the declaration says nothing of it.

| | functions in a circle | calls inside one | the declaration loses a borrow | of those, to another function |
|---|---|---|---|---|
| 686 suite programs | 97 | 100 | 2 | 0 |
| the elaborator | 4835 | 6554 | 334 | 123 |

So a stage that answers with the declaration would tell 123 calls of the elaborator that a list or record is
theirs when it is a view of what they handed in.  The first reading comes close and is not enough: of the 19062 functions it
differs from the end in 80, of which 12 are in a circle.  In 11 the end borrows MORE, 4 of them in a circle
(`convert_arm_tail`, `nested_first_pass`, `staged_arms`, `own_handed_binds`).

**Those are wrong answers, in the whole build of today too.**  A function that answers its parameter by way of a
member read later in its circle is taken to answer a fresh record; the caller copies it and frees it, and with it
its own list.  Of 800 generated programs of 3 to 5 functions that call each other, 194 had such a late borrow and
2 used a freed record, on both backends (loft#3582, `probes/late_borrow.loft`, twelve lines).  So the first reading is no
answer for a circle either.  What a return borrows has to be solved like the other facts: a function's own part
says which parameter it answers itself, and which call it answers with which of its parameters handed on; the
borrows are the smallest set that satisfies those of the whole circle.  Nothing in that has a "not".  When the
solved answer comes too late for the parser, that is the stage before P again.

### Claims 4 and 5: solving from the rows

Each function's own part was written to a file, and the answer solved from that file with no body
read.  It was compared exactly with the answer of the whole build.

| Fact | Solved over | Result |
|---|---|---|
| `disturbs`, with the slots a null is written into | finding 5's circle over two files, the edit that removes the fact and the one that adds it: new rows of the edited file, old rows of the others | equal to a fresh whole build, each in 20 of 20 orders |
| the same | 229 suite programs, three shuffled orders each | all equal |
| `appends_only` | the same circle and both edits, as a term on paper: own answer AND every callee's, started at "holds" | equal in 50 orders each; the own parts were written by hand |
| hidden buffers | 37 suite programs with one (of 1176) | all 74 functions equal |
| the same | the elaborator: 3526 functions with a buffer, 2265 of them only through what they call | all equal |

- **How far claim 5 goes**: the order was shuffled for `disturbs` on suite programs and the small circle, and for
  `appends_only` on paper.  The hidden buffers were solved again from the same rows in shuffled order: 20 orders of
  the elaborator (19233 functions) and 3 of each of the 37 suite programs, no function differs.
- **On the elaborator the order does show**, in one field: the `cause` of `disturbs` is `Overwritten` in one order and
  `Grown` in another (419 places, and 18 in a third order).  The merge keeps the cause it met first, unless the second
  is `Reshaped`.  Every other field is equal.  The cause is read (`end_variant_views`), so a header needs a fixed
  choice between the two; 14 pairs of small programs showed no difference in what they answer.
- **The rows need a function's file or number, not its name alone**: 4098 functions of the elaborator share a name
  with another.  A row found by name joins two functions into one, and the solver then did not stop.
- **The term of the hidden buffers** is, for each element type: a function's own number, plus the largest number
  among the callees outside its circle.  It is the largest and not the sum, as one frame lends the same buffer to
  each call in turn.  What a function shares with its own recursion is not handed on.  A function that can take no
  buffer keeps its own number.
- **One input of that rule reads callers, and there a file's code depends on its user**: "its address is taken"
  looks at every body of the program.  A function passed by name does not count, but the worker of a `par` loop
  does.  With a user that runs `sum_sq` as a worker the library's unit has `sum_sq(it)`, with any other user
  `sum_sq(it, v)` (`probes/par_worker/`).  The answers are right, only because each program keeps units of its own.
- **No declaration says it, and none has to.**  To take every public function as a worker costs the buffer of
  about 1470 of the elaborator's 3526 functions.  The cure is at the loop: the user's file writes a small function
  that hands the worker its buffers, as a call through a function value does, and the loop runs that one.  The
  question then goes from the rule, and what it costs is one call for each element of a `par` loop.

**A chain past each bound.**  Chains of 1 to 12 calls through one file, called from a second file that was built
alone and whole, for `vector_writes`, `forwards_foreign`, `return_places`, `rebind_safe` and `buffer_complete`:
every unit was equal, and so were the answers of the interpreter and of both C builds.  One HEADER differs: at 8 calls
`forwards_foreign` is "yes" alone and not answered in the whole build.  A third file built on that header had the
same unit.  The chain did not reach the bound of `buffer_complete`: only its last function is asked.

### Claim 10: how much memory the bodies are

The elaborator in one build to C, 488 files.

| | |
|---|---|
| peak of the whole build | 4.1 GB, in 967 seconds on a loaded machine |
| all bodies, before the rewrites | 234 MB, 5.9 million nodes |
| all variables | 104 MB, 466 thousand |
| the largest single file, bodies and variables | 5 MB (`el_ex_deliver.loft`) |

The bodies and variables are counted by the size of their records, so the lists inside them come on top.  They are
at least 340 MB of the 1.1 GB the process held at that moment.  What the other 3 GB of the peak are is not looked at,
and neither is the second half of the claim: a file's visits with its IR kept, packed and parsed again.

### Claim 11: who reads a body after its code is written

Read in the source, not measured.  The claim falls as it is worded, but no reader stands in the way.

| Reader | What it reads | What it needs instead |
|---|---|---|
| the run itself: `stack_trace()`, a stopped coroutine's closures, a compiled frame handed to the interpreter | the VARIABLES of a function: name, type, slot, whether the compiler made it | a variable table written with the bytecode |
| the debugger's frame view, the store checker's names | the same | the same table |
| the debugger, choosing what to interpret | only whether there is a body | one bit in the row |
| `introspect` | the body and the variables, to print them | nothing: it prints while the file's bodies are there |
| the C writer | every body, after the bytecode of the whole program | bytecode and C written in one visit to the file |
| the program's image (`--emit-image`) | every body | written file by file, or this mode keeps them |
| the prompt, and a debug session that starts again | writes the bytecode of EVERY function again on each line | keep the bytecode of what did not change, or parse those files again |
| `loft test` with a dump or `LOFT_TEST_RECOMPILE` | every body, once for each test | this mode keeps them |
| live reload | one new body, parsed against the running program | the rows of what it calls |

So the variables outlive the code, and the body does not have to.  They cannot travel as one thing.

Live reload has a question the rows would answer: a new body may do what its callers were compiled not to
expect.  With a row for each version, "does the new one promise what the old one did" is one comparison.

### Claim 7: how many files an edit builds again

**Few.**  Of 73 edits of December on the 54 files that build all 137 today, 54 move no answer another file asks.

| Edits | Other files that ask an answer it moves |
|---|---|
| the middle one | 0 |
| the 90% one | 2 |
| the worst | 14 |

All: 54 edits 0 files, 10 edits 1, 4 edits 2, 1 edit 3, 3 edits 4, 1 edit 14.  **The worst** (04a72c26b8, one line of code)
changes how `el_ex_object::tuple_field_set` binds a local; with it `disturbs` and `walk_effects` of that function
move, and 14 files call it.  Of the 19 edits that reach another file, 14 move what a function
writes, disturbs or leaves dead (`@writes`, `disturbs`, `dead_at`); the other five move `vector_writes` or `walk_effects`.

How: [edit_reach](probes/edit_reach/alone.sh).  The commit's change is undone in today's tree, the file's front end runs
alone over the headers of the whole build, and its header is compared with the one it gives unedited.  Nine edits were
also measured with two whole builds: the same files and the same number of functions in all nine, and no
answer of a function in another file moved.

What it does not say:
- the sample is the 80 commits that change ONE file on a circle and can still be undone cleanly, out of 295; 7 of
  them no longer compile by themselves.  Most commits change more files, and the edits here are small;
- a file that calls a function counts as asking all its answers: too many.  An answer asked without a call is missed: too few;
- one round: a file built again may move answers of its own.  In the nine whole builds none did, and eight of those reach no file;
- an answer two files hold up between them does not move when its own reason goes (finding 5).  The rows would move it.

### Claim 9: the sites

With `code` and `variables` private, and their two public readers with them, the library crate has **2672
sites**.  About 490, in 239 functions, read another function's body: 273 of the 1703 direct ones, 215 of the 969
through `code()` and `variables()`.  The rest is a function's own body, or a pass that visits every body in turn.

The split was made by following callee numbers through the names of variables.  Of 40 sites drawn at random from
the direct "own" ones, all 40 were right.  Of the direct 273, 29 only ask whether there is a body and 21 are
templates and defaults.  `src/main.rs` is not counted.

### Claim 13: small bodies in a header, tried on the crawler

**The split can be as fast as the one unit, where the owner also writes a version of a small file reader that takes the
held cursor, and the caller knows a small function has no effects.**  `bench/18_consumer_crawler` is cut into five
units with the routines and their callers on different sides (`probes/header_units/trial.sh`), at `-O3`, with loft's
own copying of bodies off in the split.  Every variant gives the same answers.  User instructions, against the unit `--ship` writes:

| | 60 lines | 60, `-flto` | 90 lines | 90 + edits | + edits, `-flto` | no bodies | nor versions |
|---|---|---|---|---|---|---|---|
| sum of the rows | +13 % | +10 % | +10 % | +0.1 % | -0.2 % | +22 % | +45 % |
| `build_walls` | +25 % | +3 % | +4 % | +4 % | -1 % | +30 % | +30 % |
| `build_vis` | +42 % | +47 % | +42 % | -17 % | 0 | +430 % | +874 % |
| `hydro_pitfill` | +5 % | +2 % | +5 % | +5 % | +2 % | +65 % | +176 % |
| `talus_relax` | 0 | +3 % | 0 | 0 | +3 % | +85 % | +450 % |
| `binary_read` | +258 % | +239 % | +243 % | -2 % | -2 % | +271 % | +271 % |

"60 lines" is the largest C body that goes into the header.  The last two columns are the control: declarations only.
`format_specs` costs 6 % without `-flto`; `quadratic_out` is 14 % less in the control, not looked into.

The two edits are by hand (`hand.py`):

- `binary_read`: a call of `read_one_i16` hides the read, so the loop holds no cursor.
  `LOFT_NO_INLINE_READER=1` alone costs the same +235 %.  The owner's version takes the held cursor, and the caller holds and releases it.
- `build_vis`: the caller does not split its loop where `rgba` is a call.  It lacks a fact, not the body.

**What the row names**, read from the code:

| Version | Its inputs | Can the owner write it without a caller |
|---|---|---|
| `__inv` | the fields it reads and does not write, the vectors it indexes, the record addresses | yes: its body, the field types, its callees' rows |
| `__vf` | linear comparisons over those inputs | yes |
| `__rg` | one fixed bound for every integer parameter | yes, with "worth it", which counts operators three calls deep |
| `__nn`, `_pl` | a mask of parameters | no, the caller picks it: a request, or one agreed mask; not tried |
| the reader | parameter `p` is a `File` it only reads scalars from, of these widths | yes; the caller tests that nothing else in its loop sees the file |
| (`rgba`) | writes no store, cannot fail, never null | a fact, no version |

**How many versions:** 13 on 12 functions of the crawler; 344 on 342 of the elaborator's 13 546 functions, at most two
of one (`versions.py`).  Those are the ones a caller asks for.  An owner that sees no caller writes more: not counted.

**What a changed small body rebuilds**, elaborator, 60 lines: 1633 of 3984 small functions are called from another
file.  Half of those from one file, nine in ten from at most 7, `len` of a vector from 240, `el::def` from 127.  A small
body that calls another in a header adds to that.  A changed large body rebuilds its own file.

**Limits.**  One program.  The callers' C was written with the whole program in view, so it is not shown that the facts
they use can come from rows.  The edits are by hand.  Each unit carries the whole runtime: five take 34 s to compile, the one 18 s.

### A template is the one body that travels

> **"All those passes: libraries and C code should be done with the headers and IR only."**
>
> **"Generics should work from IR, and we can keep those functions around."**

(Owner.)  A library is read from its header, and its source is not opened.  A generic's template travels in the header
as the parse left it (step 5h), its names already bound to what they mean in its own file, so the user's file finds the
template's `helper` and not its own, and a private function or constant as well.  It stands apart in the header's image,
and only a file that makes an instance reads it.

> **"I am fine with the generics and sandbox functions to keep their IR around (especially in mmap files we can
> load/unload) but there should be no reason to parse a file multiple times and to parse the generated C code."**

So two kinds of function keep their IR after their texts are written: a template, and a function a policy designates.  It
stands in an image file beside the header, mapped only by who needs it: a file that makes an instance, or the admission
of a program under a policy.  The header itself holds none.

### The order of a build

> **"So the dependencies are relatively easy, verify your libraries first and fix them in dependency order"**
>
> **"We can do a quick pass over the programs to build the dependency tree. Without building any headers and IR. But that
> result should be stable then."**

(Owner.)  One road for every build, a first one, an edit and a header that is missing:

1. **The tree.**  Each file is read by the lexer up to its first definition, since no `use` stands below one.  The pass
   resolves every `use` to a path, notes the content hash of every file, and gives the order and the circles.  A library
   that is not there is told here.
2. **The libraries**, lowest first: each header that is missing, old or moved is made again from its own file.  A circle is
   one step of that order, its declarations first.
3. **The program's own file**, from headers only.

Nothing later adds an edge or takes one away.  A job that finds a header missing, needs a file outside its branch or
meets a source with another hash is a fault of the build, which stops and says so.  The same sources and flags give the
same tree, whatever lies in the cache and however many jobs run.

**A file is parsed once** for each state of its source, over the whole build.  Where a circle's declarations come first
and its bodies later, one job does both, or the first step leaves what it parsed in an image.

**A library that loads by itself** (`src/triggers.rs`) loads only in a file without any `use`.  That file's text is
scanned for `lib::name`, method calls, type names and bare calls; the pass runs the same scan, and what it finds is an
edge like a `use`.  The registry index decides there, so its state is an input of the tree, as the lock file is.

**Still to find out:**

- a bare call is no trigger where its name is defined by a file that is loaded already (`written_def`): is there a program
  whose answer changes with the order of the files?
- does anything beside a `use`, the manifest and the triggers make a file depend on another?
- what does a first build cost when it takes this road, where today one front end reads every file?

### The ways back to a library's source

Each is a reason a used file is parsed (`Parser::place_at`, `place_file`, `reachable_headers`; `el_headers::try_place_library`
and `unfit`). Once nothing falls back (step 5s), each gets what it needs from a header, or stops and says why.

| When | What the header lacks |
|---|---|
| the program is under a `[sandbox]` policy | the answers of admission for the file's own functions ([below](#a-program-under-a-policy)) |
| there is no header, or it is older than the file, or another loft wrote it | nothing: the driver first brings that header up to date, from that file alone. One that is still missing stops the build |
| the library uses a file that this process parses | nothing: its own header is right, and it is parsed only because the other is not placed. With the other brought up to date first, every user reads headers. In a `use` circle the declarations come first (the row's **Declared**), so no job opens another file's source |
| a member of a circle of calls is built alone (`refuse_lone_cycles`) | facts that hold for the whole circle (§ Circles) |
| a header names something the program does not find | nothing: a fault of the build, which stops with the name |

To know whether a header is fresh, the source is read as bytes and hashed, and not parsed. **Not looked at yet:** the
standard library, which has no header of this kind.

### A program under a policy

> **"Than the sandbox implemention is wrong too, it should read the IR too"**
>
> **"a library should provide all data for its users directly"**

(Owner.)  Admission judges the functions a policy designates, on their IR.  The program's own job judges them all, a library's from
the image beside its header.  What the parser records of such a function (below) is written there too, whatever the
policy says, so a policy is no input of a library's job.  A library function that is not designated is not judged.  Read
from the code, nothing built or run:

| Question | Answer |
|---|---|
| can a function be designated from its header? | yes: `SandboxConfig::designation_for` asks its name and its file only |
| can a loop without a proven bound be read off the IR? | not as it is: the parser notes it where it parses a designated function (`sandbox_unbounded_loops`), and so the writes and the function references. It has to note them for every function whose IR is kept |
| a recursion over files? | only a circle of designated functions counts (`recursion_cycles`), and the build knows the circles between files |
| what does admission ask of a library function that is called? | its gate, its library, whether it is native or a `#c` binding: facts of its definition |

**What a definition does not say yet:**

- **A function the compiler wrote** (a computed default, a release with a hook, the load of a store) is judged as part of
  its caller, by what its body reaches (`referenced_defs`, `compiler_wrote`).  One that stands in a library's file needs
  that answer in the header: the gates, native calls and aborts it reaches.
- **A declared capability** (`capability <name>`) is a fact of a file, and no header names it.
- **The size of the data** (`data_envelope_violations`) is one figure over all designated functions: each file's part
  can be added up from the images.
- **`capability_totality_violations`** follows every callee of a gated function to an abort.  It needs one yes or no per
  function in the header: can it reach an abort.

## What it replaces of steps 6a, 6b, 7 and 8b

Step 4a makes the names and the return classes of a lone unit those of its cut.  It takes away none of
these four steps.

**How much hangs on 6b.**  Counted with [cycle_files.py](probes/cycle_files.py) over the headers of the elaborator's
whole build, by the driver's own two questions (`ordered_groups`, `in_call_cycles`): of the 137 files that use each
other, 83 are built alone after an edit of a body, and 54 build all 137, as they hold a function on a circle of
calls that crosses a file.  Those 54 have 112061 of the group's 187298 lines; each is listed with its circle
in [circle-files.md](circle-files.md).  Of the 15727 times a commit of December changed one of the program's files,
7048 (45%) fell on a file on such a circle, in this group or another.

| Step | With the rows | What stays |
|---|---|---|
| 6a, how many files have facts that hang on their circle | not needed: inside a circle the declaration answers, so nothing can support itself | nothing |
| 6b, such a file built alone after an edit of a body | R2 to R6 | the proof that one front end runs |
| 7, an edit that moves a header | the restart of P1 goes: nothing is worked out twice | the files that asked a changed answer are compiled again, callees first |
| 8b, every read of a callee's body | the audit: with R7 a site that is missed does not compile | the work: about 490 sites in 239 functions (claim 9) |

No file is built sooner before R6.  R2 is the first point where the design can fail on a real fact.

## The test: a function's IR is removed once its texts are written

> "can we introduce a flag that will just remove the IR of functions after a file is finished to more easily find the
> spots that still use them, in my opinion that should even work within a file because we should be able to work
> without that data" — "it is fine to allow a set of functions on that flag"

> "So the flag where we remove the IR totally after a function emitted its .h and .c code should only influence efficiency
> inside a file but never any semantics"

(Owner.)  With the flag on and off:

- **the same**: which programs are accepted, every message, every answer, every release;
- **may differ**: the C text inside a file, where a function was included directly in its user.  With direct including off, the texts are
  the same too, and that is the sharper comparison.

How it is held:

- A place that asks for removed IR stops loudly and names itself and the function.  It never gets an empty body, since "does nothing" is a
  right answer for nearly every fact.  Direct including asks first whether the IR is there, and goes without.
- Removing after writing catches only reads of functions written EARLIER.  A second compile that writes the functions in the reverse
  order catches a read of a function still to come, and both have to mean the same.

> "So for a full test we should add the flag and do a double compilation: one normal, one reversed. But that should not be
> part of our full tests, just a tool for you to validate situations. The flag itself can be run on the full set as a daily test."

| What | When |
|---|---|
| the flag, functions in their normal order | daily, over the full set |
| the double compile: normal and reversed, compared | a tool, run by hand on the program in question; no gate runs it |

- The set that is allowed is a list by reader, and only shrinks.
- A wrapper around `code` and `variables` that reports each read was tried and dropped: about 310 places read worse for it, and nothing
  is gained at run time.

### The structure (owner: "build the Body structure")

`Definition` is what a header maps, and holds no IR.  A constant's value stays there.  `Body { code, variables }` is one function's IR.
`Data` holds `definitions` and beside it `bodies`, under the same number, each there or gone.  A read says so at its place:
`data.body(d).code`.  Loft in loft has the same two.  The change comes as one commit in which the C and the bytecode stay the same.

### Circles: the compiler repeats nothing

> "We do not do any recursive operations ourselves. The header should contain everything we need from a function to make the
> correct code for circles."

(Owner.)  A compile reads the definitions of the functions it calls and goes no further: no solver over the program, no compiling
again until it settles.

> "do remove the circle walks, but we remember the situations we have to inspect without them, so we can try to optimize them
> there again. And find solutions for potential semantic traps."

> "I really dislike if a header should include all the functions it calls"

(Owner, passed on by the merger.)  So no header lists what its function calls.  Which functions form a circle is in a file of the
build's own, which decides the order of compiling and which callee answers by its declaration.  A lone file is handed the same list.

> "the problem with keeping calls and variable use around, is that is quickly devolves into just keeping the full IR around too
> (because it gets close to it) and i want a clean design here and that is just too messy"

(Owner.)  Once a function's texts are written, two things of it stay: its signature, and the result about itself.  Nothing stays
of whom it calls, which argument it hands to whom, or how it uses a variable: not in its header, and not in a file of the build.

> "we can always optimize later, this is mostly about semantics. It needs to be correct. Later we can still try to optimize many
> corner cases with the information we already have. And we can even add more info when we need it, just not the full IR or a
> degraded version of it."

(Owner.)  So the first version is judged on right answers alone.  A fact may be added later for a measured need, when it is a
conclusion about the function itself and not a piece of its body.

**Inside a circle the sum of the changes answers** (owner: "yes, add up the changes per circle").  A function's result says which
fields it changes itself.  The build adds these up into one sum for each circle, with no relation between its members.  A
callee off the circle is compiled first, so its header says what it does.  A callee on the caller's own circle has no finished
header: it counts as changing every field of the circle's sum, unless its signature says `const`.

- **The safe side**: a fact that says something MAY happen is assumed, a promise is not.
- **An assumption costs a copy, never an answer.**  A program is refused only where a value really would change and no copy
  gives the right one; the message names the circle.  Right code is not rewritten to get past this.
- `const` is no cure for a circle that only writes a field: `const` promises that nothing is written.  There the cure is to take the
  link again after the call.
- Whether two functions are on one circle may not hang on the order the functions are written in.
- The whole build assumes what a lone file assumes, also where the bodies are there.

### A callee whose header is not there yet

Two files can use each other with no function on a circle: `a.f` calls `b.g`, and `b.h` calls `a.k`.  83 of the elaborator's 137 files that
use each other are of this kind.  No order of files gives each callee its header first; an order of functions does (`k`, `h`, `g`, `f`).

- **The order of work is that of the functions, across files.**  A file's two texts are put together when its last function is done.
- **Off a circle nothing is assumed.**  The assumptions above are for a callee on the caller's own circle, and for no other.  A callee that is
  merely not compiled yet is a mistake of the order: the compile stops and names both functions.  Assuming there would make the
  answer depend on the order of building.
- **After an edit the other headers are there, and one may be old**: `h` was compiled when `k` did something else.  A header is read only while
  each answer on its list still holds.  When one moved, that function is compiled again before its caller, and its file is parsed for it.
  Each such step goes one call further up, so it ends.

Not tried yet: how many files such a step opens in the elaborator.  Of 73 edits counted, 54 moved no answer at all (claim 7).

### A function field filled from another file

`@FR-L-Escape`, `@FR-L-CapOwn` — a function field that a capturing closure is written into holds
the closure's record beside it, so the layout of its type follows from the files that write
closures.  Which files those are is a sum over the program, as the linked types are
(`program_layouts`), and it travels the same way:

- **The note.**  The header of a file says which of its closures it writes into which field
  (`@fills`): the closure, the record it captured into, the function it stands in, the type and
  the field.  The header of the type says nothing of it.
- **The sum.**  `program.fills` holds a line per closure that goes into another file's field,
  with the slots of its record.  A slot is a store, a captured function, a variable that closures
  share, or a value of a size and an alignment; a mark says whether it holds a hook or a
  generator.
- **The layout.**  Where all closures of a field stand in the file that declares it, they share a
  record as in any program.  As soon as another file writes one, the record is the program's: the
  slots of every closure, by the name of its file and then as written.  A job gives a slot whose
  file it does not read a stand-in type that lies there the same.
- **The release.**  The record's release is a function of the link unit, and every other unit only
  calls it.  Whether a slot is owned or borrowed is decided in the file whose closure captures it
  (a slot belongs to one frame, so to one file), and that file's header says it.
- **A new record starts as zeroes.**  A file knows where another's capture lies, not its null.
- **When the sum moves.**  The layouts stored beside each header differ from the program's, and
  the files that disagree are built again, as for a linked type.  The last closure taken away
  takes the record away by the same route.  A captured value that gets a hook or loses it counts
  as another layout, though no slot moves.

Each unit then has the same text as in a fresh build, whatever the edits before it were.  Held by
`tests/per_file_carried.rs`.

### The register: what is assumed on a circle

Every place where a walk around a circle answered.  Each is looked at again for speed or for fewer refusals once the walks are gone.
A compile can log each assumption that decided something: the function, the fact and the place.  The log is off by default.

| Fact | Assumed on a circle | It costs | Program (`probes/circles/`) | Way to do better |
|---|---|---|---|---|
| `disturbs`, a link is live | the list may move | a refusal | `link-held-circle-writes-a-field`, `link-held-inside-the-circle` | `const`, or the link taken after the call |
| `disturbs`, a loop variable or capture used after the call | the list may be replaced | **a trap**: today it becomes a copy and a write is lost, so it has to be a refusal | `loop-write-circle-harmless`, `loop-read-circle-writes`, `capture-write-circle-harmless` | `const`; a fact in the declaration that nothing is replaced |
| `removes` | more than one element may go | with the row above | `loop-write-circle-may-remove` | the same |
| `whole_ref`, `swaps`, `rebind_safe` | the parameter may be bound anew or swapped | a copy | `parameter-bound-anew-in-the-circle` | none known |
| `return_class` | the caller owns the answer: a part of a parameter is copied where it is returned | a copy | `return-is-a-copy`, `return-hooked-made-in-the-circle`, `return-link-through-a-circle` | `-> &T` |
| `return_places`, late borrows | the answer looks into no parameter, which the copy above makes true | none beside that copy | `node-link` | `-> &T` |
| `par_write`, `compound` | the worker writes | a refusal | `par-worker-plain`, `par-worker-const`, `compound-in-a-worker` | `const` |
| `appends_only`, `sub_rule_pure`, `keeps_offered`, `returns_non_sentinel` | no promise | a slower form | none yet | none known |
| `forwards_foreign` | **no safe side**, so a convention (below) | a copy into the buffer | `list-through-a-self-call`, `list-through-a-circle` | the last call of the circle writes into the buffer directly |
| `buffer_complete`, `buffer_exits`, `writes_buffer`, the hidden buffers | no buffer is handed on | an allocation | `buffer-list-made-in-the-circle`, `buffer-text-made-in-the-circle` | none known |
| `dead_at`, `stored_pairs` | nothing is dead; every pair may be stored | a copy, or a refusal | `parameter-dead-after-the-circle`, `stored-in-a-parameter-by-the-circle` | to be read first |
| `walk_effects`, `vector_writes`, `runs_unseen` | any effect; unseen code may run | a slower form | `function-value-on-the-circle` | none known |
| `only_reads` (`@FR-E-Place`): may a `-> &T` call stand at every use of its place | it may change something, so it runs once, where it was written | the place is found again behind a move, by the positions the call hands out (`…@pl`) | `tests/per_file_carried.rs` | the sum of the changed fields does **not** replace it: it must also say that nothing outside the program is done |
| what a form that was asked for does to its place (`program_asks`) | nothing is assumed: the bodies of the circle are read in rounds, each with what the round before found, until a round finds the same. All of them are at hand, as files in one circle of calls are built together | the rounds | `tests/per_file_asks.rs` | when a member of a circle is built alone, its answer is its own moves, and the build adds them up for the circle |
| `c_refuses` | not refused; the callee's own compile refuses | none | none yet | none needed |

**`forwards_foreign` is a convention, not an assumption.**  It says whether a function answers in the buffer it was handed or in
another store.  A wrong yes frees a list twice (loft#3656), a wrong no never releases one (loft#3360).  So neither side may be
assumed: every function on a circle answers in its buffer, its own compile sees to that, and its callers count on it.  What a function
does with its answer (`return_class`, `buffer_*`) is of the same kind: caller and callee follow one rule, read off the membership.

**`runs_unseen`** (`@FR-B-Copy`: may a call run code that is not known at the call) starts at yes on a circle, and is an `or` like
`disturbs`.  A function value handed to a function has the same answer on a circle and off it.

**The bare assumption is not enough by itself.**  Tried with a throwaway switch that calls every parameter changed that is not `const`
("may grow or remove", the event an unseen function value has today).  Three circle programs then lose a write or show an old value without a
word: `loop-write-circle-harmless`, `loop-read-circle-writes`, `circle-over-two-files`.  Under the owner's rule these have to be refused.
How many real programs the assumption refuses or changes is being counted.

**A structure the functions of a circle share, without copying** (owner: "even in loft-in-loft we can see if we just introduce a common
structure that can be used in de circles without copying") is one trial on one small, slow circle, after the Body structure.
`node-link` and `node-table` are the two shapes to try.

### What the new header is held against

- It is read by a build that has none of the other file's bodies, and files are placed in any order.
- A header of an older build is refused, never read wrongly.
- A new field moves the places in `data_store.rs`: the layout test runs before a push, and `src/data` and `ir.loft` change together.

The files of the elaborator that are not their cut when built alone (README row 5r), per kind; 12 more were
refused before a header said whether a call only reads, and are to be compared with their cut:

| Kind | What settles it |
|---|---|
| `el_ex_binary`: the growth of a callee's own return buffer is seen in its body and not in its header | the same: what a call moves is one field, read for a parsed and a placed callee alike |
| `el_ex_place`: the class of an answer; the whole build reads a callee outside the circle as parsed, a file alone reads its finished class | a compile has only definitions, so every build reads the same field; which of the two classes that is, is to be chosen |
| `el_ex_slot`: the borrows known late | equal with `LOFT_NO_LATE_BORROWS=1`: such a borrow belongs in the definition its callers read |
| the other 12 with other C | not traced to a cause; `el_ex_generic`, `el_ex_member` and `scope_scan` differ with either of the two switches tried |
| `el_ex_tuple`: a name clash | cured by another name |

## The order of building, if it holds

One run compares the old and the new answer over the suite's programs and the elaborator.  Off a circle they are
equal; on a circle every difference is a row of the register, with its count.  Each step is done in loft
in loft and in Rust in the same work.

| Step | What | Red when wrong |
|---|---|---|
| R0 | the IR of a function apart from its definition; a compile gets one function's IR, and the test above | a text differs from the whole build's |
| R1 | the reader, over today's data; it records its questions | a unit differs from before |
| R2 | `disturbs` as a field, and the circle rule for it, its trap refused | an answer differs off a circle; a program of `probes/circles/` prints something else; finding 5's edit |
| R3 | the other facts closed over calls (`swaps`, `whole_ref`, `dead_at`, `stored_pairs`, `removes`, `par_write`, `c_refuses`, `tuple_reads`), one at a time | the same, per fact |
| R4 | the facts asked of one function at a time, one by one | the same |
| R5 | the hidden buffers | finding 6's cell; every program's parameter lists |
| R6 | the driver takes its rebuild from the recorded lists; the group job goes | a wrapper counts the front ends; every unit equals a fresh whole build's |
| R7 | `code` and `variables` private; the `*_elsewhere` fields go | it does not compile |
| R8 | a file's IR is released once the file is written; the four bodies that travel take their other road | the peak memory of the elaborator's whole build, beside the same C |

One fact is owed to files that cannot be built alone today (README row 5r), and is done as a row, not patched
apart:

- **the class of an answer** (`return_class`), in R3: within a circle the whole build reads the partners' bodies and a file
  alone reads their headers.

After R2 the design has shown on one real fact that it works, or it has not.  That is the point to
stop and look again.
