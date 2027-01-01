<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/coroutines.md — small-step semantics for generators (strict)

**Catalogue:** @F34 (coroutines / generators, 0.8.3), @PLN89 (differential oracle).

> **Rules then deviations** (see [README](README.md)). This is the small-step relation for
> loft's **generators**: a function returning `iterator<T>` whose body may `yield`. It extends
> [operational.md](operational.md) (control flow), [heap.md](heap.md) (the suspended frame is a
> heap store), and [iteration.md](iteration.md) (a `for` over a generator advances it). It is the
> written contract for the "coroutines" part operational.md's D-op-1 named unwritten — and the
> single area where the two backends differ **most**: the interpreter suspends by serialising a
> frame, native compiles a resumable **state machine**.
>
> Scope: single-value `yield` (CO1.1–CO1.6, shipped 0.8.3) **and `yield from`** (delegation),
> which ships and is specified below as `(G-Delegate)`.  A scope line is a claim to re-read
> whenever the chapter is opened: a shipped construct declared out of scope has no rule, so
> nothing measures it.

## The model in one line

A generator is a function whose **entire call stack at the point of `yield` is preserved** on the
heap (STACKFUL), so `yield` may sit inside a helper called from the generator. Calling it does
**not** run the body — it allocates a suspended frame and returns it as an `iterator<T>` value;
the body runs, in slices, on each advance.

## Notation

Uses [operational.md](operational.md)'s `⟨e, σ⟩ → ⟨e', σ'⟩` and [heap.md](heap.md)'s heap `H`.

- **`fr`** — a suspended **coroutine frame**: a heap value ([heap.md](heap.md) `H-Alloc`) holding
  the generator's saved call stack (all locals of the generator AND of any active nested calls)
  plus a **resume point** `pc` (where to continue). An `iterator<T>` value IS a reference to `fr`.
- **`state(fr)`** ∈ `{ suspended@pc, running, done }`.
- `advance(fr)` runs the frame from its resume point until the next `yield` or the end.

---

## Rules

### Calling a generator suspends immediately

```
  (G-Call)   ⟨g(args), ⟨ρ, H⟩⟩ → ⟨fr, ⟨ρ, H'⟩⟩
               where g's return type is iterator<T>,  fr = fresh frame with g's args bound,
                     state(fr) = suspended@entry,  H' allocates fr.  The BODY DOES NOT RUN YET.
```

**In words.** Calling a generator function is **not** a normal call — it does not execute the
body. It allocates a suspended frame ([heap.md](heap.md)), binds the arguments, sets the resume
point to the entry, and returns the frame as an `iterator<T>` value. Nothing the body would do
(a side effect, a `yield`) has happened yet; the first slice runs on the first advance.  `g`
is any callee whose return type is `iterator<T>` — a named generator, a lambda with `yield`, or
either reached through a `fn(…) -> iterator<T>` value; the frame then binds the lambda's closure
record with the arguments, so a capture lives as long as the handle.

```
  (G-NoRefParam)  a generator declares no `&` parameter: refused at its definition, on both
                  backends.  Its body runs after the call has returned (G-Call), so a `&` —
                  which writes through to the caller's place (calls.md F-ParamRef) — could name
                  a place whose frame is gone.
```

**In words.** A generator cannot take a `&` parameter, because it keeps running after the call
that lent the reference has returned. Nothing is lost by the refusal: a struct or vector
argument is already shared with the caller (calls.md F-Param*), so a scanner that must leave its
position behind takes a cursor record and advances its field (`fn tokens(c: Cursor)`, writing
`c.pos`) — and that record lives in a store, where it cannot dangle.  No program in the
corpus, the libraries or the consumers uses the pattern (loft#1680); a real case can lift the
refusal later, which breaks nothing.

```
  (G-Arg-Share)   a heap argument (a struct, a vector, a collection, a text) is SHARED with the
                  frame, not copied (calls.md F-Param*): the caller and the frame name one
                  value, so a MUTATION by either — an append, a field write, an element write,
                  a removal — is seen by the other at the next advance.  For the frame the
                  consumer's write happens at a `yield`: an element or field it gives a whole
                  record there is (B-Disturb)'s overwrite, so a capture of a variant's payload
                  rooted at an argument ends at each `yield` and keeps what it bound.
  (G-Arg-Rebind)  a WHOLE rebind of the caller's variable after the call — `v = [..]`,
                  `lg = S { … }`, `lg = other` — is a NEW binding, and the frame keeps the
                  value it was handed:  ⟨x = e, ρ⟩ after fr = g(x) leaves  args(fr)  unchanged.
                  The handed value lives at least as long as the frame — a store a live frame
                  names is not released by the rebind (heap.md H-Free) — and is released when
                  both the frame and the caller's scope are done with it.
```

**In words.** A generator's body runs after its call has returned, so — unlike an ordinary call
— it can watch what the caller does to its arguments in between. Loft answers that the way an
ordinary call's parameter already means: the parameter is bound to a VALUE, not to the caller's
variable. Changing that value (`w += [2]`, `lg.n = 50`) is seen, because both sides hold it;
pointing the caller's variable at a different value (`lg = Log { n: 50 }`) is not, because the
frame never named the variable. That is the binding every parameter has (binding.md
`(B-Bound)`): a name shared with the place it was handed, never with the caller's variable. The alternative — the frame
tracking the caller's variable — would make a parameter an alias of a variable, which loft does
nowhere else. And because the frame still reads the old value, the rebind must not free it: the
release waits for the frame.

```loft
struct Log { n: integer }
fn bump(l: Log) -> iterator<integer> { yield l.n; yield l.n; }
fn main() {
  lg = Log { n: 5 };  h = bump(lg);  a = h#next;  
  lg.n = 6;                          b = h#next;     // 6 — a mutation of the shared value
  lg = Log { n: 50 };                c = h#next;     // 6 — the frame keeps what it was handed
}
```

### `next` / a `for` advance runs one slice, up to the next `yield`

```
  (G-Next)   ⟨next(fr), ⟨ρ, H⟩⟩ → ⟨v, ⟨ρ, H'⟩⟩
               when state(fr) = suspended@pc and advance(fr) reaches `yield v`:
                 v is produced, the FULL stack (generator + nested calls) is saved into fr,
                 state(fr) := suspended@(after that yield),  H' = the updated frame.
  (G-Done)   ⟨next(fr), ⟨ρ, H⟩⟩ → ⟨done, ⟨ρ, H'⟩⟩
               when advance(fr) reaches the generator's end without a further yield:
                 state(fr) := done.  Every later next(fr) is `done` (idempotent exhaustion).
  (G-Return) a generator has NO `return`.  Values leave a generator only through `yield`, so
             `return e` in a function whose return type is `iterator<T>` is a STATIC error —
             the value has nothing it could mean — and so is a bare `return;`, because
             ending early is what `break` does and the body then reaches its end (G-Done).
             The rule is asked at BOTH spellings of the same act: the `return` keyword, and
             a body whose TAIL is a value.
```

**In words.** Advancing a generator resumes its saved stack and runs until the **next** `yield`,
which produces one value and re-suspends — so a generator computes lazily, one value per advance,
and its side effects happen interleaved with the consumer's. When the body runs off the end
without yielding again, the iterator is **done**; advancing a done iterator stays done (it never
restarts and never faults).  A yielded value that happens to be its type's null — a faulted
`4 / 0`, an absent record — is a value like any other: only the end of the body is **done**,
so no backend may read the end from the value.

### `yield` produces one value and suspends the whole stack

```
  (G-Yield)  inside advance(fr), ⟨yield v, ⟨ρ, H⟩⟩ suspends:
               v becomes next's result, ρ (the generator's locals AND every active nested
               call's frame) is serialised into fr, and control returns to the consumer.
               Execution resumes at the statement AFTER this yield on the next G-Next.
             Statically, in a generator of  iterator<T> ,  yield v  is a STORE of v into T,
             exactly as  return v  is into a return type: v converts by the same face
             (C-Int, I-Narrow, N-Store) or is refused with the same message.  T is dense
             (`iterator<τ?>` is refused), so a refusal never offers  τ?  as its cure.
  (G-YieldDepth)  the FRAME is stackful: `fr` holds the generator's whole saved call stack,
                  so a nested call active across a suspension is preserved with it and
                  delegation needs no trampoline.  What this does NOT give is a `yield` in a
                  function that is not itself a generator: `(G-Yield)`'s static clause refuses
                  it, because a `yield` in a function whose return type is not iterator<T> has
                  no type to produce into.  The surface the stackful frame buys is
                  `(G-Delegate)` below, where the deeper frame is a generator of its own.

  (G-Delegate)   ⟨yield from g₂, ⟨ρ, H⟩⟩ where g₂ : iterator<T> —
                   the sub-generator is created ONCE, on the first advance that reaches this
                   point, and each later advance takes its next value (G-Next) and forwards
                   it unchanged.  When g₂ is done (G-Done) it is released and the outer body
                   continues after the `yield from`.
                   A delegation SUSPENDS, so it is a resume point like any other yield: the
                   statements that led to it belong to the slice BEFORE it and run once per
                   activation, never again on an advance the delegation serves.
```

**In words.** `yield v` hands `v` to whoever advanced the iterator and freezes the generator
exactly where it is — including any helper functions it was in the middle of calling (the
stackful property). On the next advance it thaws and continues from the statement right after the
`yield`, with every local restored. The yielded value is converted into the iterator's element type
the way a returned value is into the return type — an `integer` into `iterator<float>` widens,
one into `iterator<u8>` must be shown to fit — and `yield` is rejected by the compiler outside a
generator function (a `yield` where the return type is not `iterator<T>` is a static error, not a runtime
one) — and that includes a plain helper called from a generator, so "stackful" is a property of
the saved FRAME and not a licence to write `yield` anywhere.  `yield from g₂` is how a generator
hands a stretch of its sequence to another one: `g₂` is built on the first advance that reaches
the delegation, its values pass through unchanged, and when it is done the outer body carries on.
Because the delegation suspends, everything the generator did to reach it has already happened —
an advance that resumes a delegation resumes INSIDE it, and does not re-run the statements
that led there.

### A `for` over a generator is I-For over `next`

```
  (G-For)    for x in g(args) { body }
               ≡  fr := g(args) ;                    (G-Call — suspended)
                  loop { r := next(fr) ;             (G-Next — run one slice)
                         if r = done { break } ;     (G-Done)
                         x := r ; body }
```

**In words.** Consuming a generator with `for` is exactly [iteration.md](iteration.md)'s loop,
with `next(fr)` as the cursor's `next` and `done` as the stop signal. So a generator is
interchangeable with a vector at the `for` site — the difference is only that its elements are
computed lazily, on demand, rather than read from a store.

### What an advance produces is the consumer's

```
  (G-Own)    the value an advance produces is the CONSUMER's: `next(fr)` is a call and a call's
             result is FRESH (heap.md H-Move), so it moves into whatever binds it — a variable,
             a `for` variable (released when its iteration ends), the buffer a `match` over the
             generator collects into — and the generator keeps no hold on it.
               - `yield e` of a FRESH e — a literal, a constructor, a call result that views
                 none of the generator's variables — HANDS e over;
               - `yield e` of an EXISTING value — a local, a parameter, a member, a view —
                 places a COPY (H-Move lists no yield among the positions that move), so a
                 later change the generator makes does not reach the value the consumer holds;
                 for a type that owns a droppable that copy is refused (H-Copy-Refuse).
                 The compiler reads the item in place where the copy cannot be observed
                 (rewrites.md R-GenInline, the view clause); that changes no answer.
             Scope: a record, a struct-enum, a vector, and a tuple whose reference members
             are those (each member is handed over or copied on its own).
               - `yield` of a LAMBDA (@C128) hands over its closure record, and every HEAP value the
                 lambda captures is COPIED into a store the record owns and releases
                 (@FR-L-CapOwn) — at the yield, whatever the capture's source.  The lambda's
                 writes therefore reach its copy, not the generator's local, and two yielded
                 lambdas over one local hold two copies.  A capture whose type owns a droppable
                 is refused (H-Copy-Refuse); a `&` capture keeps aliasing (B-Ref-Alias).  An
                 implementation may share the store where no difference is observable.
               - `yield` of an EXISTING fn value that holds a closure — a local bound to a
                 lambda, to a call's closure or to another such local (closures.md L-Escape's
                 capturing fn local), or a fn member of a local tuple — is REFUSED, and so is a
                 yielded lambda that captures one: its record is the generator's, and no copy
                 of a closure record is made, so the consumer and the generator would both
                 release it.  A capturing closure passed to a generator that yields that
                 parameter is refused at the argument, as L-Escape refuses one a callee keeps.
                 The cure is the lambda written at the yield, or the call that makes it.  A fn
                 value with no closure (a named function) is a value and is yielded as one.
```

**In words.** A generator hands out values, not windows into its own state. What `next` answers
belongs to whoever received it: a record returned past the generator's life still reads, a
drained `for` releases each record once its iteration is done, and a value the consumer holds
does not change when the generator later rewrites the local it came from. A record built at the
yield is simply handed over; anything the generator keeps using is copied first. A type with a
drop hook cannot be copied, so yielding an existing one is a compile-time error that asks for a
value built at the yield instead.

### A generator held by a record or a collection is its holder's

```
  (G-Hold)   an iterator<T> value is a HANDLE: it names its frame (G-Call) and OWNS it — the
             frame, and every heap local the body allocated, are data the ownership model
             frees, not a resource with a hook.  A handle is a value like any other: a field,
             an element and a tuple member can hold one, and whatever holds it releases the
             frame, ONCE —
               - a local at its scope end, and at its REBIND the frame it held;
               - a field or an element given a new handle, the frame the old one named;
               - a record or a collection at its death, and an element at its REMOVAL
                 (`v.remove(i)`, `x#remove`, `h[k] = null`), every frame it holds, through
                 its inline records, its vectors and its keyed collections.
             No `OpDrop` hook runs for a frame, so (H-Drop-Not) does not bound these.
             A local given to a field, an element or a literal MOVES there (H-Move).  A handle
             READ out of a member — `h = t.g`, `h = tasks[i]`, a `for` over a collection of
             handles, a tuple binder — is a VIEW (binding.md B-View): advancing it advances
             the member's generator, and the member keeps it.
             A frame may have SEVERAL holders, and each releases its own hold once: the frame
             is released with the last.  A handle that lands in a holder while its source
             keeps its own hold takes a hold of its own — a parameter or a view stored in a
             field, an element or a tuple member, bound to a local that releases, or handed
             to a GENERATOR, whose frame holds every handle it is given until its end or its
             abandonment.  A fresh handle hands its one hold over, and a moved local gives
             its own up (H-Move), so neither takes another.  An inline handle argument is
             held by the call's temp, except one handed to a generator.
```

**In words.** A generator can be kept anywhere a value can: in a struct, in a vector, in a
tuple — which is what a scheduler needs, a set of live behaviours advanced once per tick.  The
holder owns the generator, and the generator is released exactly once, when its holder stops
holding it: the holder dies, gives the slot another generator, or the element is removed.
Reading a generator back out does not take it: it is the same generator, and advancing it
advances the one the container holds.

---

## Deviations

**OPEN: 1.**

- **D-cor-6** *(loft#2929)* — `(G-Call)` keeps no closure for a generator whose handle leaves the <!-- doc-lint: ok -->
  function its closure was made in, where that function goes on reading the closure or what it <!-- doc-lint: ok -->
  captured after the call: `f = mk(5); s = S { g: f(1) }; h = f(2); … s` and
  `x = [k]; f = fn(…) { … x … }; s = S { g: f(5) }; x[0]; s`.  Name and frame each need a closure
  of their own there, a copy, which the compiler does not make yet (@PLN239 P5 S8), so
  `s.g#next` reads a released store and answers wrong, identically on both backends.  The static
  checker reports both (`LOFT_STORE_RECORDS=1`).  The workaround: a closure built for the handle that leaves,
  read by nothing else.

The closed entries are in the companion [coroutines-history.md](coroutines-history.md).

## Conformance

- **Lazy, one-per-advance (`G-Call` / `G-Next`)** — a generator's side effects interleave with the
  consumer's, one value per advance. STRAIGHT-LINE yields obey this on both backends
  (`print("a"); yield 1; print("b"); yield 2` → `a g1 b g2`). A LOOP with one yield on its body's
  straight line — `for` or `while`, statements after the yield included — does too (`y0 g0 y1 g1`),
  so an endless one hands out each value as it is asked for — and so does every other loop whose
  yields are STATEMENTS: several per path, one under an `if`/`match` arm with statements after it,
  one in a nested loop, one beside a `continue`, for every yield type (`p0 g0 g10 p1 g1 g11`).
  One shape still runs EAGERLY on native (`y0 y1 g0 g1`): a `yield` inside an
  expression, behind an operand the suspend could change (`s = s + { yield x; "b" }`).  The values
  agree and the side effects do not — an interleaving difference COROUTINE.md § CL-9 records as a
  named limitation — and an ENDLESS loop of that shape never hands out a value on native, so make
  the yield a statement of its own.
- **The closure a generator reads (`G-Call`)** —
  `loft-suite/rules/coroutines/G-Call/a-closure-a-generator-reads-lives-as-long-as-its-handle.loft`: a
  closure called or handed on, its name bound again (before, between and after the steps, on one
  path, in a loop), ended with its block, ended while the handle leaves in a struct or a vector,
  or never there; captures of each kind; several handles at once.  The owner is placed by the
  text (`src/scopes/called_closures.rs`): the name where it lasts, a waiting local of the
  handle's block for a displaced closure, the frame where the handle leaves.  A frame that is
  stopped early releases the closures its own locals hold, a captured drop hook once:
  `loft-suite/rules/coroutines/G-Hold/a-generator-stopped-before-its-end-releases-the-closure-a-local-holds.loft`.
  One local is left out: one whose closure another name may hold too, asked at its end by
  store identity; a stopped frame cannot ask, and leaves that closure allocated.  It releases what
  the members of its tuple locals hold by the same reading:
  `loft-suite/rules/coroutines/G-Hold/3688-a-generator-left-early-releases-what-its-tuples-hold.loft`.
- **Stackful (`G-YieldDepth`)** — a nested non-yielding CALL active across a suspension is
  preserved with the frame and resumes correctly past it, on both backends.  A `yield` inside a
  helper that is not itself a generator is REFUSED, identically on both backends — *"yield is
  only allowed inside generator functions (return type must be iterator<T>)"*.
  [VERIFICATION.md](VERIFICATION.md) had said so in three places — *"deferred G-YieldDepth — a
  `yield` INSIDE a helper (true stackful) needs `yield from`"* — so the two records disagreed
  about the same rule, and this is the one a reader of the rules meets.  A conformance line is a
  measurement, not a restatement of the rule above it.
- **Delegation (`G-Delegate`)** —
  `loft-suite/rules/coroutines/G-Next/a-delegations-prefix-runs-once-per-activation.loft`: the statements before a
  `yield from` run once per activation (a counter, three statements, a loop, and an append to a
  vector the program reads afterwards), a delegation before and after a lazily-lowered loop, an
  prefix between two of them, and a consumer that stops after one value — values on both
  backends.  `a-delegation-beside-a-loop-compiles.loft` is the exit-channel half: a delegation
  after a lazily-lowered loop, after one with a resume slice, after an EAGER loop, and two of
  them around a loop.  `tests/scripts/1277-…` covers arguments and exhaustion, and
  `tests/coroutine_matrix.rs`'s X5 column crosses delegation with the yielded TYPE — integer,
  text, record, tuple, float, single and enum.
  A delegated FN-REF — `yield from` a generator yielding lambdas — is
  `loft-suite/attic/scripts/1676-a-yielded-lambda-owns-copies-of-what-it-captures.loft`, values on both
  backends.
- **Exhaustion (`G-Done`)** — a finite generator produces its sequence then reports done; further
  advances stay done (no restart, no fault).
- **Ownership (`G-Own`)** — `loft-suite/rules/coroutines/G-Own/what-an-advance-produces-is-the-consumers.loft`: a
  record returned past its generator, a drained and a broken `for`, a `match`, `yield from`, a
  loop-body yield, copies of a local, a member, a parameter, a text-holding record and a
  vector, and a tuple copied, drained and kept — values, drop traces and a clean store census
  on both backends.  The refused fn values — a local bound to a lambda (vector, text, record
  and scalar captures, once and in a loop, yielded twice, through a second local) or to a
  call's closure, a tuple member, a yielded lambda capturing one, and a closure handed to a
  generator that yields it — are
  `G-Own/2909-a-fn-value-holding-a-kept-closure-is-not-yielded.loft`; a named function
  yielded through a local passes there.
- **Holding (`G-Hold`)** — `loft-suite/rules/coroutines/G-Hold/a-generator-held-in-a-field-or-an-element-is-released-once-by-its-holder.loft`:
  a vector, a struct field, a nested record, a vector field and a tuple member holding a
  generator; the round-robin scheduler; a field, an element and a local given a new generator;
  a removal by index and by `#remove`, of a handle and of a record holding one; views out of a
  field, an element and a `for`; a local that views on one path and owns on another; records
  holding generators yielded and kept — values on both backends, and the leak gate says every
  frame was released once.  A vector of vectors of them, at death and with a row removed:
  `loft-suite/rules/heap/H-Drop/1597-a-vector-of-vectors-releases-its-inner-elements.loft` `c12`.  A keyed
  collection of records holding them — `sorted`, `hash`, `index`, `spatial`, as a local, a
  field, rebound, a record taken out, nested, and beside a hook that stays unrun:
  `loft-suite/rules/coroutines/G-Hold/1601-a-generator-held-in-a-keyed-collection-is-released.loft`.
- **Interchangeable at `for` (`G-For`)** — `for x in gen() { … }` and `for x in vec { … }`
  visit their elements by the same loop; swapping a generator for the equivalent vector changes
  only timing, not the values or their order.

D-op-1's falsifier applies: any program where the interpreter and `--native` disagree on a
generator's produced sequence, laziness, or exhaustion is the definitional error this doc names.
