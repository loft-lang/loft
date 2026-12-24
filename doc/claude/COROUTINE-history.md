<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# COROUTINE-history.md — the implementation record

The timeline behind [COROUTINE.md](COROUTINE.md): the phased implementation plan (phases 1–5) as it was worked, all completed in 0.8.3.

## Implementation Phases

---

### Phase 1 — Infrastructure (`src/state/mod.rs`, `src/data.rs`)

Introduce all runtime data structures without any language surface.

1. Define `CoroutineStatus { Created, Suspended, Running, Exhausted }` in
   `src/data.rs`.

2. Define `CoroutineFrame` (all fields above) in `src/state/mod.rs`.

3. Add `coroutines: Vec<Option<Box<CoroutineFrame>>>` and
   `active_coroutines: Vec<usize>` to `State`; initialise both in the
   constructor. Pre-push one `None` at index 0 (null sentinel).

4. Add helper functions to `State`:
   - `allocate_coroutine(frame: CoroutineFrame) -> usize` — finds the first
     `None` slot at index ≥ 1 or pushes a new slot; returns the index.
   - `free_coroutine(idx: usize)` — sets the slot to `None` and zeroes the
     capacity hint.
   - `coroutine_frame_mut(db_ref: DbRef) -> &mut CoroutineFrame` — asserts
     `store_nr == COROUTINE_STORE` and `rec != 0`; panics on invalid index.

5. Define `COROUTINE_STORE: u16 = u16::MAX` (or another value that cannot
   clash with `Stores.allocations` indices, which are limited by `Stores.max`).

6. Add `serialise_text_slots` as described in the Runtime Design section.
   Leave `free_dynamic_str` as a stub (panics) until the text side-table API
   is confirmed.

#### Tests — Phase 1

| Test | What it verifies |
|---|---|
| `coroutine_allocate_nonzero` | `allocate_coroutine` never returns 0 |
| `coroutine_allocate_retrieve` | allocated frame is retrievable via `coroutine_frame_mut` |
| `coroutine_free_reuse` | after `free_coroutine`, the slot is `None`; next allocation reuses it |
| `coroutine_null_dbref` | DbRef with `rec == 0` is treated as null by `coroutine_frame_mut` |
| `serialise_static_text` | `serialise_text_slots` does not add to `text_owned` for static `Str` |
| `serialise_null_text` | `serialise_text_slots` skips null `Str` (ptr == STRING_NULL) |

---

### Phase 2 — Type and opcode declarations (`default/05_coroutine.loft`, `src/main.rs`)

1. Create `default/05_coroutine.loft` declaring:
   - `CoroutineStatus` enum
   - `next(gen: iterator<T>) -> T` bound to `OpCoroutineNext`
   - `exhausted(gen: iterator<T>) -> boolean` bound to `OpExhausted`

2. Add the file to the default load order in `src/main.rs` after
   `04_stacktrace.loft`.

3. Add all six coroutine opcodes to the `Op` enum in `src/data.rs` (or
   wherever opcodes are defined) with their operand types.

4. Add stub implementations in `fill.rs` for all opcodes (abort with
   "not yet implemented" to catch accidental emission during later phases).

5. Add parser recognition:
   - A function with return type `iterator<T>` is flagged as a generator.
   - `yield expr` is parsed as a new statement type; compile error if outside
     a generator function.
   - `yield from expr` is parsed as a new statement type.
   - `e#remove` on a generator iterator emits a compile error (SC-CO-11).
   - `yield` inside `par(...)` emits a compile error (SC-CO-4).

#### Tests — Phase 2

| Test | What it verifies |
|---|---|
| `gen_types_declared` | `CoroutineStatus`, `next`, `exhausted` resolve in a loft program |
| `yield_non_generator_error` | `yield` in a plain function is a compile error |
| `yield_par_error` | `yield` inside `par(...)` is a compile error |
| `remove_generator_error` | `e#remove` in a `for` loop over a generator is a compile error |

---

### Phase 3 — Creation and exhaustion (`src/fill.rs`, `src/state/mod.rs`)

Implement the frame lifecycle without the yield/resume cycle.

1. Implement `OpCoroutineCreate` as in the pseudocode above:
   - `serialise_text_slots` for the argument region.
   - Allocate frame; push DbRef.

2. Implement `OpCoroutineReturn` as above:
   - Clear `text_owned` and `stack_bytes`; truncate `call_stack`;
     mark `Exhausted`; push null; jump to `caller_return_pos`.

3. Implement `OpCoroutineNext` for `Created` and `Exhausted` cases only:
   - `Exhausted`: push null immediately.
   - `Created`: restore frame, push `call_frames`, jump to `code_pos`.
   - `Running` / re-entrant: runtime error.

4. Implement `OpExhausted`.

5. In `codegen.rs`, emit `OpCoroutineCreate` (instead of `OpCall`) when the
   called function is a generator; emit `OpCoroutineReturn` at each `return`
   and at the implicit end of a generator body.

#### Tests — Phase 3

| Test | What it verifies |
|---|---|
| `gen_create_returns_dbref` | calling a generator function returns a non-null `iterator<T>` DbRef |
| `gen_empty_body_null` | a generator with an empty body returns null on first `next()` |
| `gen_return_immediately` | a generator that returns without yielding is exhausted after one `next()` |
| `gen_exhausted_next_null` | `next()` on an exhausted generator always returns null |
| `gen_exhausted_flag` | `exhausted(gen)` returns true after the generator finishes |
| `gen_reentrant_error` | advancing a `Running` generator produces the expected runtime error message |
| `gen_null_iterator` | `next(null_gen)` returns null without crashing |

---

### Phase 4 — Yield and resume (`src/fill.rs`, `src/state/mod.rs`)

Implement the suspend/resume cycle.

1. Implement `OpYield`:
   - Serialise `stack[stack_base..stack_pos]` including the yielded value
     (SC-CO-10); split into `stack_bytes` and `updated_value`.
   - Save `call_frames`; truncate `call_stack`.
   - Mark `Suspended`; pop `active_coroutines`.
   - Slide `updated_value` to `stack_base`; jump to `caller_return_pos`.

2. Extend `OpCoroutineNext` for the `Suspended` case:
   - Save `caller_return_pos`, update `stack_base` and `call_depth` (SC-CO-7).
   - Patch `text_owned` pointers into `stack_bytes`; write to live stack.
   - Restore `call_frames`; mark `Running`; push to `active_coroutines`.
   - Jump to `frame.code_pos`.

3. In the compiler, emit `OpYield` at each `yield expr` statement.

4. In the for-loop code generator, emit `OpCoroutineNext` (instead of a
   collection-iterator advance) when the iterator is a generator (detected
   by the `COROUTINE_STORE` type tag on the `iterator<T>` value).

#### Tests — Phase 4

| Test | What it verifies |
|---|---|
| `gen_single_yield` | a generator that yields once produces exactly one value then exhausts |
| `gen_multiple_yield` | a generator that yields three values produces them in order |
| `gen_for_loop` | `for n in count_up(0)` with break at 5 produces 0..4 |
| `gen_resume_local` | the generator's local variable retains its value across a yield |
| `gen_text_local` | a text local is correctly preserved across a yield (SC-CO-1, SC-CO-8) |
| `gen_text_yield` | a generator that yields a `text` value does not dangle (SC-CO-10) |
| `gen_caller_local_intact` | a caller local pushed after creating the generator survives resumption (SC-CO-7) |
| `gen_infinite_break` | an infinite generator with a break in the consumer terminates cleanly |
| `gen_count_attribute` | `n#count` counts from 0 across iterations |
| `gen_first_attribute` | `n#first` is true only on the first iteration |

---

### Phase 5 — `yield from` (`src/fill.rs`, parser)

1. Implement `OpYieldFrom`:
   - Inner loop: `OpCoroutineNext` on sub-generator; if non-null, `OpYield` it;
     on outer resume, loop; if null (sub exhausted), exit loop.
   - `active_coroutines` naturally contains both outer and inner indices while
     both are active; the check in Phase 4 covers the nested case (SC-CO-9).

2. In the compiler, emit `OpYieldFrom` at each `yield from expr` statement.

#### Tests — Phase 5

| Test | What it verifies |
|---|---|
| `yield_from_flat` | `yield from range(0, 3)` produces 0, 1, 2 |
| `yield_from_chain` | two sequential `yield from` calls produce their values in order |
| `yield_from_recursive` | recursive `yield from` on a tree produces leaves in left-to-right order |
| `yield_from_empty` | `yield from` an already-exhausted sub-generator produces no values |
| `yield_from_reentrant` | advancing the outer generator while inside `yield from` produces the expected runtime error (SC-CO-9) |

## Moved from COROUTINE.md on 2026-11-24, when the rustc writer retired (`@C170`)

The status line read: "Status: completed in 0.8.3 … This line said "deferred to 1.1+" until
2026-09-25, long after it landed.  Native lazy loop yields: every loop whose yields are
statements is lazy on `--native` (loft#836, #1586, #1798).  One named limitation remains — a
`yield` inside an expression re-descent cannot hoist runs eagerly (CL-9 below); text-in-loop
interning (slice 4) is open."

### Known limitations closed with the writer

CL-3's native half, CL-8 and CL-9 were limitations of the rustc writer's generator lowering.
The C backend has none of them: its release frees an abandoned generator's locals, it yields a
tuple holding a text member by member, and its resume function jumps to the label after the
suspending `yield`, so every shape is lazy.  The rows as they last stood:

| ID | Limitation | Workaround |
|---|---|---|
| CL-3 | ~~Exhausted frames are not freed until the `iterator<T>` DbRef goes out of scope; without GC, frames are leaked if the variable is abandoned~~ **FIXED (loft#835).** A generator handle is freed at the end of the scope holding it, which releases the frame and every heap local the generator still owned; an exhausted frame is freed where it exhausts, and a generation stamp keeps the later scope-exit free off the slot's next occupant. Abandoning a generator needs no care from the author, on the interpreter. On `--native` the handle's free is still a no-op, so an abandoned native generator's own locals are not yet reclaimed | none needed on the interpreter |
| CL-8 | On `--native`, a generator yielding a tuple with a **text element** (`iterator<(text, integer)>`) does not yet compile — a yielded `text` is a `&str`, so riding the unified yield codec needs a store intern (`db_from_text`) with a lifetime question still open. Scalar and DbRef-ref tuple elements (`(integer, float)`, `(vector, integer)`, …) work on both backends. | Yield the text from a separate single-`text` generator, or wrap the pair in a record and yield its `reference<S>` |
| CL-9 | **Fixed for every loop whose yields are statements (loft#836, #1586, #1798); one named limitation.** `--native` lowers a generator loop lazily — one slice per advance, as the interpreter does. A loop with one `yield` on its body's straight line is ROTATED (header and body as states, statements after the yield run at the start of the next advance). Every other shape is RE-DESCENDED: two or more yields on one path, a statement after a yield inside its arm, a yield in a nested loop, a `continue` or `break` beside a yield, a loop over another generator, a yield inside a value (`x = if c { yield i; v } else { w }`) or behind stable operands (`x += { yield i; 5 }`) — for every yield type, records, tuples and fn-refs included. An endless or early-`break`-consumed generator stops when its consumer does. **Limitation — a `yield` inside an expression re-descent cannot hoist runs EAGERLY:** one in an operand beside another yielding operand, or behind an operand the suspend could change (a `text`, heap or store read, or a local the hoisted statements write — `s = s + { yield x; "b" }`). Re-descent re-enters the body from its top, so it can land only on a yield that is a statement; hoisting the yield's statements in front of the expression moves the reads of the operands before it past the suspend, and that is only invisible for literals and unwritten scalar locals, which no consumer can reach. Such a loop runs to its end before the first value is handed out, so an ENDLESS one never hands one out (it fills its buffer until memory runs out; `LOFT_TIMEOUT` does not stop it first); a struct / vector it yields is a per-yield SNAPSHOT in a store the generator owns (loft#1356), and a tuple carrying a store handle is refused at compile time. Values agree throughout. `LOFT_TRACE_REDESCENT=1` names each generator that stays eager. | Make each `yield` a statement of its own: bind the other operands to locals first, or yield before the expression that uses the value. |

### The rustc writer's yield codec — status (@PLAN16 phase 02)

The native value channel is **layout-driven**: a yielded tuple is flattened into
transport slots derived from `T`'s slot kinds (`src/coroutine_layout.rs`) — each
scalar slot inline as one `i64`, each reference slot as its full `DbRef` across
two — and *both* the producer (`generation/coroutine.rs`) and the consumer
(`generation/ops/coroutine.rs`) derive the **same** walk from the **same** `T`, so
they agree by construction (no per-shape template, no runtime shape tag).
`tests/coroutine_matrix.rs` is 18/18 green on both backends.  Open tail:
text-*element* tuples (CL-8), the tuple-through-higher-order / comprehension cells
(`y4_x3` / `y4_x4`), and deleting the legacy `next_i64` / `next_text` /
`next_dbref` channels once every shape routes through the codec (pure subtraction).
Full record: the @PLAN16 closure doc at
[`plans/finished/16-coroutine-validation/README.md`](plans/finished/16-coroutine-validation/README.md).


### The rustc writer and Rust's `gen` / `async gen` (upstream status)

Loft's coroutines do **not** depend on any unstable Rust feature.  The
native backend (`src/generation/coroutine.rs`) compiles each generator
function into a hand-written state machine: a Rust `enum` with one
variant per yield point plus `Exhausted`, a wrapping `struct` carrying
locals, and a `next()` method dispatching on the enum.  All on stable
Rust.

This is the same shape Rust's own `gen` blocks desugar to internally,
but done by loft's own codegen.  The trade-off is deliberate:

- **Pro:** ships on stable Rust *today*; no MSRV bump when the user's
  toolchain is behind; full control over frame layout, drop order, and
  error spans.
- **Con:** a small amount of state-machine code lives in
  `src/generation/` that rustc could eventually generate for us if we
  opted into `gen`.

#### Upstream timeline (checked April 2026)

- **Sync `gen` blocks** (rust-lang/rust#117078): active, not stabilised.
  Edition-2024 keyword reservation done; `gen fn` + `FusedIterator`
  implementation in place; unresolved design questions remain.  No
  public stabilisation date.
- **`AsyncIterator` / `Stream`** (rust-lang/rust#79024): still nightly.
  API is being redesigned (PR #119550: rename back to `Stream`,
  introduce AFIT-based `AsyncIterator`).  WG-async explicitly states
  "no internal consensus on the right API".
- **Async generators** (rust-lang/wg-async#301): "In Progress" under
  a slipped "DRAFT: Async 2024" milestone.  WG-async's own language:
  "far enough in the future that many details may change"; "if the
  team did prioritize async generators, they would have to pick
  something else to deprioritize".  **Realistic earliest: 2027+.**

#### Implication for loft

- No reason to wait for sync `gen`.  When it stabilises, revisit
  `src/generation/coroutine.rs` as a *maintenance* refactor — capability
  is unchanged.
- **Async gen is off the planning horizon.**  If loft adds async I/O
  (see [WEB_SERVER_LIB.md](lib_plans/future/08-server/README.md)), the implementation
  will hand-roll async state machines the same way sync coroutines do
  today — not wait for upstream.  The pattern is well understood.

---

## What a generator step costs, measured

Measured 2026-12-23 on the build with @C212.

One pipeline, three spellings, the same answer: the multiples of three below `n`, doubled and
summed.  *Inline* is the loop written by hand; *eager* is `map(filter(v, p), f)` over a vector
of the numbers; *lazy* is two generators over a generator of the numbers.

| build | inline | eager | lazy |
|---|---|---|---|
| C backend, the emitted C compiled `-O3`, 20 million numbers | 0.02 s | 0.13 s | 0.52 s |
| the same, instructions per number (callgrind, 300,000 numbers) | 11 | 39 | 260 |
| interpreter, release build, 2 million numbers | 0.09 s | 0.20 s | 1.23 s |

**C backend.**  Every step goes through `loft_gen_next`, and 500,000 steps serve 300,000
numbers.  Of the 260 instructions: the generator table is looked up three times a step
(`loft_gen_of`: on entry, after the resume, and in `loft_gen_exhausted`), 46; the walk
remainder a step hands on is cleared, copied and zeroed although no generator here sets one
(`pending_rem`, `taken_rem`, `loft_gen_clear_rem`), about 75; the peek stash, the end test and
the active-generator id, about 30; saving and loading each frame, about 45; the work itself,
about 45.  Two hand edits of the emitted C, measured: skipping the remainder work while both
remainders are empty, 0.52 s to 0.31 s; one lookup that also answers the end test, to 0.26 s.

**Interpreter.**  One step is about 2,800 instructions (callgrind, 200,000 steps against a
10-step run).  A yield copies the frame into two new heap blocks and the saved call frames
into a third, and the resume copies it back into another: the allocator is 34 %.
`coroutine_step` works out the frame's local size from the variable table on every resume
(`gen_facts::zone2_size`, 11 %).  `coroutine_next` hashes the cursor's key for the peek stash
on every step (10 %).  The step, yield and next routines themselves are 18 %, the bytecode
loop 17 %.

**What neither backend does.**  The eager chain is fused where the rule allows
(`@FR-R-Stream`); a generator is never inlined into the loop that consumes it, so each stage
stays a call through the table.  The inline column is what that inlining would give: a fifth
of the eager time on the C backend.

Reproduce: `loft --native-emit out.c prog.loft`, `cc -std=c11 -O3 -w out.c -lm -lpthread -ldl`,
`valgrind --tool=callgrind`.

### After the inlining and the step trims

Measured 2026-12-23, same programs, same machine, on the build with `@FR-R-GenInline`,
`@FR-R-GenFrame`, `@FR-R-GenStep` and the interpreter's step without allocation.  *Lazy, one
loop* is the chain as one `for` walks it, which the inlining turns into that loop; *lazy,
stepped* is the same chain with `LOFT_NO_GEN_INLINE=1`, what a cursor a program names pays.

| build | inline | eager | lazy, one loop | lazy, stepped | stepped before |
|---|---|---|---|---|---|
| C backend, `-O3`, 20 million numbers | 0.020 s | 0.078–0.105 s | 0.017 s | 0.200 s | 0.505 s |
| the same, instructions per number | 11 | 39 | — | 138 | 260 |
| interpreter, release build, 2 million numbers | 0.078 s | 0.182 s | 0.086 s | 0.51 s | 1.40 s |

**Where the stepped 138 go** (500,000 steps for 300,000 numbers): finding the cursor's slot
and its three flags 18 a step, the end test 3, the active-generator id and the note count 9,
the indirect call and its return 6, the test after it 9; the resume's own entry and exit about
8; the rest is the work.  A hand edit of the emitted C in which the consumer keeps the
generator's frame and calls its resume directly measures 0.125 s: the floor of a stepped
chain of three generators, each item crossing three indirect calls, where the eager chain runs
three tight loops.

**What the trims were worth in C**, each measured on the emitted C: remainder bookkeeping only
where a remainder exists, 0.505 s to 0.334 s; the frame writes cut to what a later step reads
and the one-call step, to 0.200 s.

**Interpreter.**  A yield writes into the frame's one buffer and moves the value on the stack;
a resume reads that buffer in place; the local zone's size is kept in the frame; an empty
stash or position table is not hashed.  2.7 times faster stepped; inlined, the chain runs at
the hand-written loop's speed, twice as fast as the eager chain.

### Over a vector

Measured 2026-12-23 on the same build.  The same pipeline with a vector of the numbers as
its source, the vector's build included (0.054 s of each C figure, 0.082 s of each
interpreter one):

| build | hand loop | eager `map(filter(v))` | lazy `map(filter(v as iterator))` |
|---|---|---|---|
| C backend, `-O3`, 20 million numbers, summed | 0.086 s | 0.084 s | 0.94 s |
| the same, collected into a vector | 0.104 s | 0.095 s | 0.98 s |
| interpreter, release build, 2 million, summed | 0.164 s | 0.174 s | 1.02 s |
| the same, collected | 0.176 s | 0.178 s | 1.04 s |

The eager chain over a vector IS the hand loop: `@FR-R-Stream` fuses it.  The lazy chain is
eleven times slower, and none of it is the stepping of `map` and `filter`: `map` is inlined,
and the vector cursor is not, because its parameter is a vector.  Per number the lazy chain
runs 566 instructions (callgrind, 300,000 numbers); 326 are the vector cursor's own resume,
which on every item steps a registered walk, notes its position for `#index`
(`OpCursorSetPos`) and stages a remainder for `#remove` (`OpCursorStageVecRemove`, which
opens an item walk), and about 100 more are the step taking those notes over
(`loft_gen_took`, `loft_gen_clear_rem`, `loft_gen_stepped`).  The cursor here is handed
straight to a parameter typed `iterator<T>`, through which nobody can ask for a position or
a removal.  It also walks a copy of the vector, made where the cursor is made.

**After the vector clause** (the same day, the same programs).  The cursor over a vector is
inlined where one loop owns the chain and its body does not name the vector, and a cursor
made in a loop's header no longer copies a source that only a write BEFORE the loop
assigned (every `for x in v as iterator<T>` after `v = …` made the copy):

| build | hand loop | eager chain | lazy chain |
|---|---|---|---|
| C backend, `-O3`, 20 million numbers, summed | 0.085 s | 0.082 s | 0.085 s (was 0.94 s) |
| the same, collected into a vector | 0.109 s | 0.096 s | 0.094 s (was 0.98 s) |

On the interpreter (the dev-profile binary, 2 million numbers, the three forms run by one
binary): hand loop 0.224 s, eager chain 0.237 s, lazy chain 0.229 s summed; 0.217 s,
0.238 s and 0.243 s collected.  The lazy chain was six times the hand loop there.

The emitted loop is the hand loop's: the vector's header held before the loop, a counted
index, the `filter` test and the `map` expression in the body.  A cursor that stays a value
(named again, or over a vector its loop's body names) is as slow as the table above says.

### Where the lazy form still loses (2026-12-23)

C at `-O3`, best of three, 20 million numbers unless said; each lazy shape beside the loop a
programmer would write by hand, after the field clause, the named cursor, the body that
names its vector and the narrowed copy landed:

| shape | hand loop | lazy | before that day |
|---|---|---|---|
| `map(filter(v as iterator<T>, p), f)` in a `for` | 0.094 s | 0.092 s | 0.94 s |
| the same over a field, `d.items as iterator<T>` | 0.094 s | 0.093 s | 1.0 s |
| the chain bound to a name, then walked | 0.094 s | 0.086 s | 1.03 s |
| the loop's body reads `len(v)` | 0.094 s | 0.113 s | 0.91 s |
| over a call's result, `f(v) as iterator<T>` | 0.171 s | 0.99 s | |
| the chain handed to a function that walks it | 0.094 s | 0.93 s | |
| a generator of the program walking a vector, two `yield`s | | 0.42 s | |
| a generator of the program walking a range, two `yield`s | 0.022 s | 0.14 s | |
| `filter` over 2 million texts | 0.117 s | 0.30 s (eager 0.21 s) | |
| `filter` over 5 million records | 0.081 s | 0.77 s (eager 0.17 s) | |
| `filter` over the characters of a 4 MB text | 0.018 s | 0.058 s | |

What a stepped item costs, from those rows and a profile of the chain handed on (300 000
numbers, 310 instructions an item after the two notes were removed by hand):

- A step of a generator that walks a range: 7 ns.  This is the floor of a step.
- A generator that walks a vector pays 12 ns more: its walk is registered, since a `yield`
  hands control to code that may move the vector's elements (`(R-WalkPlain)`).
- The standard library's vector cursor pays 25 ns more again: on every item it notes the
  position (`OpCursorSetPos`) and stages the remainder for `#remove`
  (`OpCursorStageVecRemove`, which registers a second walk), whether or not the cursor's
  type keeps `#index` or `#remove`.  Removing both notes from the emitted C by hand took the
  chain handed on from 0.98 s to 0.53 s; without the remainder alone it ran in 0.63 s.
- Items that are texts or records are never inlined: the pass after the scope pass refuses
  a generator that holds a store, and the vector clause takes numbers only.

The copy of a cursor's source was also narrowed that day: a cursor made in a loop copied its
source on every write to it in the function, the first assignment before the loop included.
A write now reaches a cursor only where it follows the cursor in the text or stands with it
in one loop (`LOFT_NO_WALK_LOOP_REACH=1` brings the old answer back); the guard's program
emits 15 copies with it and 49 without.

### A cursor over a call's answer (2026-12-24)

The vector clause of `(R-GenInline)` over `f(x) as iterator<T>`.  C at `-O3`, best of three,
20 million numbers, `for x in map(filter(same(v) as iterator<integer>, p), f)`: 0.99 s on
2026-12-23, 0.42 s once its cursor noted nothing (`(R-CursorPlain)`), 0.215 s with the
clause; the hand loop over `same(v)` runs in 0.214 s.

What the clause had to learn of the compiler: a function that answers a vector has a hidden
parameter, the buffer of the caller it delivers into, and its return type's dependencies
are positions among its ATTRIBUTES, not variable numbers (`Parser::call_dependencies`).  The
local the clause binds is typed as a view of that buffer.  Typed as the vector's owner on a
build made for it, the guard's program freed a store twice on both backends.

### A cursor that notes nothing (2026-12-24)

`(R-CursorPlain)`.  C at `-O3`, best of three, one machine, one run; the hand loop of the
first row runs in 0.094 s:

| shape | notes kept | notes dropped |
|---|---|---|
| `sum_all(map(filter(v as iterator<integer>, p), f))`, 20 million numbers | 0.69 s | 0.36 s |
| `count_all(filter(t as iterator<character>, p))`, a 4 MB text | 0.063 s | 0.038 s |
| `sum_all(filter(ps as iterator<P>, p))`, 5 million records | 0.60 s | 0.53 s |

The record row is held by the copy each `yield` places, which the view clause removes only
where one `for` owns the chain.

Before it was built, every route by which a parameter typed `iterator<T>` could get a note
back was tried and is refused by the compiler: `x#remove` and `x#index` in a `for` over it,
`c#remove`, `c#index`, handing it to a parameter that keeps either, a cast or a declared
variable that keeps either, a function value's parameter, a field, and a generator that
answers a cursor keeping `#remove`.

The guard's condition was switched off on a build made for it (every receiver taken to keep
nothing): five cases answered wrong on both backends (`n06_remove_param 5/150`,
`n07_index_param null`, `n08_text_index null`, `n09_remove_named 5/150`,
`n20_two_cursors 150/150`).  Taking a variable the compiler made for a receiver as well
changed no case: each such variable's type kept `#remove` where its cursor did.

Found beside it and not changed: a cursor answered by a generic identity function,
`rm(pass(ps as iterator<P>))` with `fn pass<C>(c: C) -> C { c }`, walks no item, on both
backends and with this rule off.

### Records and texts read in place (2026-12-24)

The view clause of `(R-GenInline)`.  What the early pass saw of a chain over records: each
generator's `yield` placed the copy `(G-Own)` asks for — a store minted, the record copied
into it, the store freed at the end of the turn — so `filter` over a cursor made two copies
of every record it passed and one of every record it dropped.  C at `-O3`, best of three,
one machine, one run:

| shape | hand loop | lazy, rule on | lazy, rule off |
|---|---|---|---|
| `filter` over 5 million records | 0.073 s | 0.080 s | 0.60 s |
| `filter(filter(…))` over 5 million records | 0.082 s | 0.090 s | 0.67 s |
| `filter` over 2 million texts | 0.096 s | 0.093 s | 0.23 s |

A chain that names one generator twice was kept before that day, numbers included: the plan
refused a generator already on the chain, which an argument chain cannot make endless.

Measured beside it, and not changed: a loop that binds its element by hand,
`for e in ps { x = e; if keep(x) { r = x; total += r.b } }`, ran in 0.33 s where the loop
without the binds ran in 0.073 s.  `(R-CopyView)` keeps both copies — "a source that is not a
view of the caller's records" — because `ps` is a local of the frame and the rule admits a
source that views PARAMETERS only.

The guard's two conditions were switched off in turn on a build made for it.  Without the
turn's disturbance test, four cells answered what a view answers (`r04_write_elem 35/35`,
`r21_yield_between 5015`, `r34_field_write 145/145`, `r35_fn_on_vec 140/140`).  Without the
read-only test no cell changed: every cell it declines also writes a record of the item's
type, and a bind of the item (`q = r`) is a copy by `(B-Copy)` whatever `r` is.

### A chain collected into a vector reads in place (2026-12-24)

The view clause of `(R-GenInline)` declined every chain whose items were COLLECTED: the
comprehension that builds the result copies each item into its own vector, and the clause
read that copy as a write of a record of the item's type, and the bind of the
comprehension's value (`_comp = { item }`) as keeping the item.  It declined `map` to a text
too: a callback that answers a text was no reader, and a text the generator builds was no
item it could hand on.  Such a chain stayed two generators, each copying every record.

One million `Row { n: integer, name: text }`, C at `-O3` (`--ship`), best of seven on one
pinned core, the 0.042 s that builds the rows included:

| shape | hand loop | eager code (removed) | lazy, before | lazy, now |
|---|---|---|---|---|
| `k = rows.filter(p)` | 0.065 s | 0.085 s | 0.171 s | 0.078 s |
| `names = rows.map(\|r\| { r.name })` | 0.067 s | 0.073 s | 0.171 s | 0.074 s |
| `for s in rows.map(\|r\| { r.name })` | 0.050 s | 0.084 s | 0.135 s | 0.058 s |
| `rows.filter(p).map(\|r\| { r.name })`, collected | 0.052 s | 0.090 s | 0.159 s | 0.058 s |

Twenty million integers, the same build, 0.041 s of setup included: `v.map(f)` 0.114 s (eager
0.115 s, hand `out += [x * 2]` 0.141 s), `v.filter(p)` 0.084 s (0.083 s, 0.089 s),
`v.filter(p).map(f)` 0.091 s (0.093 s, 0.123 s).

A call through a function parameter that the rule makes by number handed its target the text
buffers of the widest function of the signature: `rows.map(nm)` with `fn nm(r: Row) -> text
{ r.name }`, which declares none, was refused by the C backend ("a call whose arguments do
not match its parameters") once a text-answering callback was admitted.  The call now hands
over what its target declares.

Kept, and why: a chain collected straight into a function's return buffer (`fn odd(v:
vector<P>) -> vector<P> { v.filter(p) }`) — the buffer is the caller's and may be the store
`v` lives in; a chain whose turn writes the walked vector; `map` to a record.

### A chain that is a function's result reads in place (2026-12-24)

The shape the entry above kept: `fn odd(v: vector<P>) -> vector<P> { v.filter(p) }` collects
into the buffer its caller hands it.  It read 0.165 s on the million-record run, against
0.080 s for the eager code of the last release and 0.060 s for the hand loop.  Three ways out
were measured: leave it (0.165 s); build in a local and deliver that (`{ k = v.filter(p); k
}`, 0.093 s — a view, then a whole copy into the buffer); and read `v` in place on the
premise that the buffer is never a store an argument reaches (0.077 s).  A run-time compare
of the two stores, choosing between two loops, was not built.

The premise is not new: such a callee empties its buffer on entry, before it reads `v`, so
with the two in one store it reads an emptied argument, view or no view.  It was tried over
19 call shapes with hand-computed answers on both backends — a self-feeding bind in a `for`
and in a `while`, nested and forwarded calls, recursion, a field destination, `+=`, one
vector as two arguments, elements holding vectors.  Eighteen answered right with the view and
without it.  The nineteenth, `rows = if len(rows) > 2 { tail(rows) } else { rows }` in a loop,
answered an empty vector with no view at all, on the last release too: the caller's rotation
of two buffers read only the plain bind `v = f(v)`, so a call under a branch was handed its
own argument's store (loft#2988).  The bind is now lowered where its value is, and the
premise is written into `(O-Buffer)` as the caller's obligation.

A record buffer is left out: at `x = f(x)` it is the record the parameter names, on purpose
(`(H-CopySelf)`).  The same source shape through a FUNCTION VALUE (`f = halve; v = if c {
f(v) } else { v }`) answers wrong on the interpreter alone, by another lowering — a
temporary one site rebinds each pass (loft#2989); it answers the same with this change and
without it.

The first matrix held one axis fixed: no cell ANSWERED the local it rebinds.  The slot
matrix's sequence axis, given a row for a loop bind that reads its own local, found the
other half: a function that goes on to answer that local had it renamed onto its own result
buffer before the rotation was asked, because the rule that bars a branch-bound vector from
the rename read only the body's own statements, not a loop's.  It reads the whole body now.
The same rows found two defects of the last release that do not involve a branch: the plain
`x = f(x)` in a loop followed by `return x;` frees a store twice (loft#2990), and a local
bound twice from calls and answered through a branch beside a parameter leaks (loft#2991).

## A callback that captures (2026-12-24)

A chain whose callback captured anything was taken only by the pass after the scope pass:
the vector clause refused a function argument that is a value, so the source stayed a cursor
stepped through the generator table and each item was a call through the function value.
Measured on `--ship`, one core, best of five, 2 000 000 integers walked 40 times (building
the vector alone: 9 ms):

| chain | last release | before the clause | with it |
|---|---|---|---|
| `for y in v.map(\|x\| { x * 2 })` | 143 ms | 144 ms | 144 ms |
| `for y in v.map(\|x\| { x * 2 + k })` | 198 ms | 907 ms | 161 ms |
| `w = v.map(\|x\| { x * 2 + k })`, then walked | 283 ms | 1088 ms | 166 ms |
| `for y in v.filter(\|x\| { x % 3 == k })` | 186 ms | 873 ms | 155 ms |

Two designs were tried before the one kept.  Filling the closure's record in a block of its
own, without the function value, answered null for a chain inside a loop: the scope pass
releases a record a plain block mints at that block's end.  Binding the closure to a local
typed as the generator's parameter freed the record twice: that type names no owner, so the
local was taken to own the record the frame already releases.  The local is typed as the
closure's block is — a function that depends on the record — and the scope pass then treats
it as it treats `f = |x| { x + k }`.

The clause stops at values because the analysis that says what a callee writes through a
parameter leaves out every parameter the compiler made, the closure record among them: asked
of a callback that writes a captured record, it answers "writes nothing".

The same reading found that the pass took a function's body out while it judged that
function's sites, so a turn that reached its own function through a helper was judged
against an empty body, and a loop that wrote its item there was given the item in place: a
`filter` over `v` whose loop called `bump(x, v)`, which called back into the function and
wrote `x`, changed `v`.  The body now stays in place and a generator is never inlined into
itself.
