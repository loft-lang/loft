<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/closures.md — semantics for lambdas, closures, and fn-refs (strict)

**Catalogue:** @F22 (closures & value capture), @F23 (function references), @PLN89 (oracle).

> **Rules then deviations** (see [README](README.md)). This is the relation for loft's
> **first-class functions**: the two lambda forms, closure **capture**, function references, and
> application. It extends [calls.md](calls.md) (application is a call) and [heap.md](heap.md) (a
> capturing closure's environment is a heap record). Unlike the other operational files, this one
> has **open deviations**: the two lambda forms differ in capture, and one combinator path
> crashes. The Rules below are the **intended contract** (what a user should be able to rely on);
> the Deviations are exactly where today's implementation falls short — written so they can be
> driven to zero.

## The two forms — pure syntactic sugar (both capture)

loft has two lambda syntaxes, and (since 2026-07-04, D-clo-1 closed) they are **pure syntactic
sugar for the same thing** — both capture outer variables identically. The only difference is
ergonomics:

| form | captures outer locals? | ergonomics |
|---|---|---|
| `fn(p: T, …) -> R { body }` | **yes** | explicit parameter + return types; use anywhere |
| `\|p, …\| { body }` / `\|\| { body }` | **yes** | parameter types INFERRED from context (a `map`/`filter` callee's element type); no `->` return annotation |

A lambda that needs a name and calls itself is written `fn name(p: T, …) -> R { body }` inside the
body: the same closure, bound to a local (L-FnNested).

A bare function name (`f`, not `f()`) is a **function reference** — a first-class value of type
`fn(T…) -> R`, a closure with an empty environment.

## Notation

Uses [calls.md](calls.md)'s call relation and [heap.md](heap.md)'s heap `H`. A **closure** is a
pair `⟨code, env⟩`: the lambda body plus a captured environment (the outer variables it names). A
**fn-ref** is a closure with an empty environment.

---

## Rules

### Construction — a closure captures the outer variables it names

```
  (L-Fn)     fn(p₁…pₙ) -> R { body }  AND  |p₁…pₙ| { body } / || { body }   both evaluate to a
             closure ⟨body, env⟩ where env captures every OUTER variable the body references but
             does not bind.  The two forms are equivalent modulo type-annotation ergonomics.
  (L-FnRef)  a bare function name f (in a value position / fn-typed context) is a fn-ref value —
             a closure with an empty environment.
  (L-FnNested)  fn name(p₁…pₙ) -> R { body }  written inside a body is the statement
             name = fn(p₁…pₙ) -> R { body };  whose `body` may use `name`.  There `name` is the
             function itself over the captures the RUNNING call was handed: calling it captures
             nothing again, and `name` is no capture of the closure, so a closure never holds
             itself.  Its captures, its escape and its release are therefore a lambda's
             (L-CapScalar … L-CapOwn).  `name` is a local bound where the definition stands: it
             is in scope from there to the end of its block (@FR-B-Scope), so nothing above it,
             the body of a sibling `fn` included, reaches it, and a name that already names a
             variable there is refused.  A generic `fn name<T>` and an `operator` stay
             definitions of the file scope (@C63).
  (L-FnAbsent)  a fn-ref read where nothing is — an element of a `vector<fn(…)>` out of range,
             or one that a text gives no function — is the ABSENT function.  A function type has no null (types.md `(N-Opt)`), so the
             absence is not a value a program can test: `f != null` and `f ?? g` are both
             refused, alike.  Calling the absent function is a fault in the sense of @C80: the
             call answers its return type's null (nothing for `void`) and the program goes on.
             Its arguments are evaluated first, exactly as for a call that dispatches.  To fall
             back to another function, check the index, or keep the function in a struct field
             and discharge the struct (`(acts[k] ?? fallback).f(x)`).
```

**In words.** Both `fn(y) -> integer { y + x }` and `|y| { y + x }` build a closure that
**captures** `x` from the surrounding scope — they are the same construct, differing only in that
the `|…|` form infers its parameter types from context (so it is the ergonomic `map`/`filter`
callback) while the `fn(){}` form spells them out (so it works where no type context is
available). A bare `f` (a function's name used as a value) is a first-class function reference.

### Capture semantics — scalar by value at creation, heap shared

```
  (L-CapScalar)  a captured SCALAR is captured BY VALUE at closure creation: the closure sees the
                 value the variable had when the closure was formed.  So is a VALUE STRUCT
                 (`V`, `V?`) the closure does not write — neither its body nor a lambda nested
                 in it: a value struct is a value (@C198), so a later write to the variable,
                 by the frame, another closure or a callee, does not reach the closure.  One the
                 closure writes, and a `&V` (L-CapRef), is shared by (L-CapHeap), so the write
                 reaches the variable.
  (L-CapHeap)    a captured HEAP value (struct/vector) is SHARED: a mutation-through the source
                 AFTER capture is visible inside the closure (consistent with calls.md
                 F-ParamHeap — capture, like a call, shares heap state, copies scalars).  A
                 captured FN-REF is such a value: its closure record is shared, and owned or
                 borrowed by (L-CapOwn) exactly as a captured struct is.
                 A closure built in a loop takes a COPY of a captured closure that itself captures
                 plain values it does not write (scalars, texts): nothing can tell that copy from
                 the original, and it has one owner (`src/scopes/capture_copy.rs`).
                 WHICH store is shared is (O-Latest)'s answer — the backing the capture named AT
                 THE BUILD — so a local rebound after the capture does not release the store it
                 displaces, since the closure still shares it (loft#1085), the record keeps that
                 store whatever the local is rebound to, a join chosen by an `if` (loft#1725) or
                 a null that arrived as a value (loft#1715) included, and the one release is
                 then (L-CapOwn)'s.  A CALL that may give the local a new record through a `&`
                 parameter — a null or a may-be-null value written whole, any whole write into
                 a nullable place — is refused while a closure built before it (its own
                 arguments, a loop around it) captures the local: which record the local holds
                 after it is a run-time fact (@C185).  A write INTO a non-null place lands in
                 the shared record and runs.  An enum with fields is a record in a store, and
                 is shared exactly as a struct is.
  (L-CapWrite)   a captured SCALAR the closure REASSIGNS is SHARED IN THE WRITE DIRECTION:
                 the closure's write reaches the outer variable, and a later call sees what
                 the previous one wrote.  This does not weaken (L-CapScalar) — the closure
                 still starts from the creation-time value and still does not see the outer's
                 later writes — it says only where the closure's OWN write lands.  The variable
                 is the one the name reaches where the closure is written: a name bound again
                 after its block is another variable (binding.md (B-Scope)).  Sharing one
                 such variable between TWO closures is refused (a decided limit, not a gap);
                 the cure the refusal names is a struct field, which is (L-CapHeap) and shares
                 in both directions.  A capture handed to a `&` parameter inside the closure
                 is such a write (calls.md F-ParamRef): the callee writes the caller's place.  The rule is nullability-agnostic: `Ï?` and `Ï` agree on
                 all of it, which is what loft#1408 restored.
                 A captured `S?` or enum-with-fields `E?` LOCAL a closure writes WHOLE is one
                 variable too, shared in BOTH directions: a null, a first record and a
                 replacement each reach the function, and the function's own writes reach the
                 closure.  Every closure over that name reads the same variable, a second writer
                 and a reader included, so none is refused.  What a write displaces is released
                 then, as for any local ((H-Drop)), and the call of a closure that writes a place
                 is a write of that place to a view or a bind held across it ((B-Copy),
                 (B-Disturb)).
                 A captured LIST a closure writes whole takes the whole value, its absence
                 included, in the store (L-CapHeap) says is shared.
  (L-CapBox)     a captured scalar the closure REASSIGNS keeps its declared type exactly.
                 Its WIDTH, its RANGE and its reserved null sentinel are what the declaration
                 says, whatever storage the write is routed through — so a narrow capture
                 refuses the stores its type refuses, takes its own range's default on one
                 out of range, and answers identically to the same variable never captured
                 at all.  The share (L-CapWrite) grants is about WHERE the write lands; it
                 grants nothing about what the variable may hold.
  (L-CapOwn)     a captured heap store is freed ONCE, by whichever of the two outlives the
                 other.  A closure record that LEAVES its defining frame takes the release over:
                 its cascade frees what it adopted, so the frame must not.  A record left BEHIND
                 never frees at all — the fn-ref type carries its frame dep so the scope sweep
                 skips it — so there the frame's release is the store's only one, and where a record
                 that may leave, on some path and under any name, captured the same value, the
                 one left behind only borrows it (loft#3254).  In a loop
                 the pass is the frame of what it binds: a record that ends with its pass
                 lets go of every capture bound outside it, and a `return` inside the loop is
                 the frame's end on that path, where the leaving record takes its captures.  A closure
                 kept past its pass that captures a value of the pass beside one from outside the
                 loop, or that two names from outside keep, owns a COPY of the outer value, made with
                 it, so the frame releases the value and each record its copy.  Where a program could
                 tell the copy, the closure is refused: the value is written after the build, a
                 `drop` runs at its release, or it is no struct, enum or vector (loft#3010).  So does
                 the closure of a pass that a name from outside keeps where another closure of the
                 pass captured the same value (loft#3371): a value of the pass, or one from outside
                 the loop where the function answers either closure.  A value that is written then
                 may be shared only where the next pass takes the kept closure's place; elsewhere the
                 closure is refused.  The closure of a struct that stays in the function BORROWS each
                 value the function names for as long as the struct lives, and releases what its own
                 pass made (loft#3365).  A struct
                 that the closures of several structs capture is the frame's to release, after the last
                 of those structs, whatever block made it (loft#3002).  Two closures of
                 one loop pass share no value the pass made where one of them writes it and two
                 structs keep them past the pass: the other has to see the write, and which of
                 the two reads the value last is a fact of the run, so the build is refused.
                 One of them gets a value of its own, or the value is made before the loop.  A captured
                 PART of a value that no name holds (`v = made(i).items`, a loop's variable over it, a
                 link into it) is a place in what only the statement keeps.  The record takes the value
                 over whole where that is one call's answer, made ahead of every loop or not kept past
                 its pass; elsewhere it owns a copy of the part, and of each view into it that it reads.
                 Where a named value would be shared — the closure is not kept past a loop's pass, and
                 the part is written, by either, or is a keyed collection — the local owns a copy of the
                 part from its bind on, and the two share that by (L-CapHeap).  A second `=` of such a
                 local is refused, with the same way out.
                 Where releasing the value runs a `drop`, the closure is refused: the program keeps the
                 whole value in a variable and reads the part through it (loft#3139).  A captured
                 view whose bind names one of several stores (`c = w[i] ?? d`, an `if`, a `match`, a
                 part of one, `c = b.t?.v`) is a copy from its bind on, by (B-Copy): the record owns
                 it on every path, and the container stays its owner's (loft#3198).  So is a
                 plain bind of a place in a parameter's value (loft#3016) and of a tuple's
                 member (loft#3074).  The record's
                 reach is its CASCADE: a capture attribute the cascade does not follow is not
                 covered by any adoption, whatever the free-suppression believes.
                 A record built in a fn field of a struct that stays in the frame is left
                 behind for a capture whose release its host's own leads back to: the struct
                 itself (`h.f = fn(n) { n + h.x }`), or a struct whose release waits in the same
                 way (two structs, each with a closure over the other).  Its cascade runs only
                 at its host's release, which waits on the capture's, so it lets go of the
                 capture and the frame releases the store.
                 The release a leaving closure takes over is the WHOLE of one — the
                 captures' (H-Drop) hooks as well as their stores, dispatched on the
                 record's own type ahead of the free (loft#1609).
                 Which record owns is (L-CapOne)'s pick: among records adopting one store that
                 can coexist exactly one owns it, and that one's release runs the captures'
                 hooks first, once (loft#1606).
                 A captured PARAMETER is the caller's store, so the defining frame has no
                 release to hand over — but the record can still outlive the store's owner.
                 A fn-ref parameter is one: the closure record it holds is the caller's, unless
                 the argument is a closure nothing names (`same(made(6))`).  That one is handed
                 over: the callee answers it, gives it to the one record that captures it, or
                 releases it, and what the call answers is the caller's own.
                 A function answers a closure it was GIVEN or one it MAKES, on every run the same.
                 REFUSED (@C219) is a function that answers one at an exit and the other at the next,
                 at its definition: its caller releases the second and not the first.  The answer of a
                 call through a function value is always the caller's own, as no callee is named there
                 to read: a function that hands a given closure back is no value, and a lambda answers
                 neither a closure it captured nor one it was given.  The cure is the same for all
                 three, a closure that calls it (`fn() -> integer { f() }`).  A call that always hands
                 back one of its arguments answers that argument's closure under the name it has there.
                 A LOCAL may be given the caller's closure on one path and one the function makes on
                 another, by name or as a member of a tuple: each that is made has an owner of its
                 own, which lives as long as the local, and the local views it.  REFUSED is the
                 function in which two names hand such closures on while a loop gives them the next:
                 which of them still holds the last one is a fact of the run.  The cure is
                 `own(f)`, a function that answers `fn() -> integer { f() }`, in place of `f`.
                 A call through a function value HANDS OVER a closure its caller names where the
                 answer may outlive that name and nothing reads the name after the call: the function
                 the value names lets its answer hold it, or releases it, and the caller does neither.
                 At every other call it is lent, as by name.  Which of the two a call does is read
                 from the text around it, and a function made a value has a body for each.
                 A function whose returned closure captures a heap parameter therefore
                 BORROWS that parameter: its return names it (@FR-O-Borrow), and at the call
                 the result borrows the ARGUMENT.  Where that result reaches a holder that
                 outlives the argument's owner, the closure TAKES THE STORE OVER on that run:
                 the owner's release is skipped and the record's cascade releases the store,
                 once; on a run where it does not, the owner releases as before and the record
                 borrows (@C180, loft#2747).  Sharing is unchanged: until the owner ends, a
                 write through it is seen inside the closure (L-CapHeap).  An argument that is
                 a FIELD or ELEMENT of a local (`mk(o.inner)`, `mk(vs[0])`) has that local as
                 its owner: the closure takes the local's store over.  The (H-Drop) hooks of
                 what the closure captured run at its release; the owner's end runs the rest.
  (L-CapKeep)    each RUN of a closure build is its own record.  A fn-ref that still names
                 the record an earlier run built (a pass of a loop kept in a local declared
                 outside it, a `&fn(…)` link, a copy in another local) goes on answering from
                 that run's captures, and the build makes a new record for the next run.  A
                 record, and each capture it reads, is released ONCE: by the LAST of the
                 frame's names for it to let go — a rebind of a fn-ref, or a scope's end.  A
                 fn-ref whose every mention lies in one block lets go at that block's `}`, so
                 a loop pass nobody kept releases what it captured at the end of THAT pass,
                 exactly as the same body without a closure would; only a record another name
                 still holds outlives the pass.  Which name is last is a per-run fact, so it
                 is decided by store identity when a name lets go, never by which pass the
                 program text says might keep it.  A bind `f = g` that nothing reads `g`
                 after is a move: `f` is the closure's one name, and no identity is asked.
                 So is a build `g = fn() {…}`: the record is `g`'s from the build on, and with
                 it the store of a literal it captured that nothing reads later.
                 One build cannot be kept past its pass: a build in a loop that captures a CLOSURE
                 holding more than plain values, made by this function or answered by a call.
                 That closure's record is shared by every pass (L-CapHeap), so its last name
                 cannot be read from the text.  Storing such a build in a variable from outside
                 the loop is refused, and so is returning it from a loop that gives the captured
                 local another closure (@C211).  A closure the caller passed in is the caller's
                 to release, and is not refused.
                 A closure read out of a struct FIELD is never such a copy: it is called
                 where it is read (L-FieldCall), so the field's record has one name, the
                 field.
                 A fn MEMBER of a tuple local is one of the frame's names too: `t = q()`
                 holds the record `q` built, `x = t.0` and `u = t` name it again, and a
                 rebind of `t` or its end lets go of it, by the same identity test as a fn
                 local's (`src/scopes/tuple_fn_mirror.rs`).  A member of a tuple PARAMETER
                 names the caller's record, which the caller releases.
  (L-CapOnce)    a name whose closure another closure captured is not bound again, and a name
                 that is given a closure over a closure is bound ONCE.  Either further bind is
                 REFUSED (@C218): in a sequence, in a branch, in a later pass of a loop where
                 the name was first bound ahead of that loop, and in another block of the
                 function that spells the name the same, unless the closures of both blocks
                 each hold a record of their own (B-Scope: they are two variables).  A loop that binds both names anew in
                 each pass binds each once.  A parameter counts as bound by its caller.  The
                 cure the refusal names is a name of its own for the second closure.  So each
                 closure a chain of closures holds has one name, and which record releases it
                 is read off the text.  A bind AHEAD of the capture, and any bind of a name
                 whose closure captures no closure and is not captured, is free.
  (L-CapName)    a captured name holds the closure of ONE owner.  REFUSED (@C217) is the capture
                 of a name that some bind gives the closure another name holds (an alias, an arm
                 of a branch, a parameter handed on), of a name that holds a closure written in
                 this function on one run and one a call answered on another, of a `&` parameter
                 this function gives another closure.  An arm that answers the name itself (`f = if c
                 { f } else { … }`) gives it nothing.  A function without captures
                 belongs to nobody and may stand beside either.  The cure the refusal names is a
                 name for each closure, with the choice inside the closure that calls them:
                 `twice = fn(x) { if member { off(x) * 2 } else { add(x) * 2 } }`.  That closure
                 captures both, each under the name that owns it, so (L-CapOne) has a name for
                 every store.
                 The mirror (loft#3274): a name whose closure another closure captured, ahead of
                 the choice or behind it, is no arm of a choice.  REFUSED is that name, a second
                 name of its closure, or a call handed it that answers a function, as an arm of an
                 `if` or a `match`, and its closure given to a name that a condition gives another
                 one.  The cure is the choice inside a closure, or a `return` for each.  A
                 parameter's closure is its caller's and one without captures is nobody's: both
                 may be chosen.
  (L-CapOne)     among records that adopt ONE store and can COEXIST, exactly one owns it — the
                 one that leaves the frame, or the first where none does — and the rest borrow.
                 Records that cannot coexist, each built in a different arm of one branch, EACH
                 own: at most one of them is ever built, so each is the sole owner on its own
                 run and a borrow there would leave that run's store with no release.  Being
                 CONDITIONAL is not being exclusive — two sequential `if`s over one store can
                 both run — so the condition is mutual exclusion, not "the build might not
                 happen".  In a loop two passes run two arms, so records built in opposite arms
                 of one coexist, unless the loop makes the captured value itself.
                 A record leaves by two routes, the RETURN and a `&fn(…)` LINK, and
                 they are symmetric for KEEPING it and asymmetric for RELEASING it: an arm is a
                 path, so an arm can witness that the return did not deliver, while nothing in
                 the arms speaks for the link.  A per-arm release therefore SUBTRACTS the link
                 route where a keep-decision would union it.  An arm that TERMINATES is exclusive with everything after the branch
                 and not only with its sibling: `if p { return |…| e.a; } return |…| e.a;`
                 builds one record inside the arm and one after it, never in opposite arms, and
                 the arm's return is what says the second cannot follow the first.
                 Which record leaves may be a fact of the run: a name bound to one closure and,
                 in a branch, to another hands out whichever it holds, whether the name itself
                 is returned or a closure that captured it is.  Every record of such a group
                 adopts, and at the exit those the returned value does not hold let go.
                 A capture whose value a BRANCH chose (`a = if c { fwd } else { inner }`, or
                 `if c { a = fwd }`) may hold any closure an arm names, so its record and one
                 that captures `fwd` may adopt one store.  Of the records that may, each that is
                 only called in the scope it was built in BORROWS, whichever arm ran; the one
                 that leaves owns, and where none leaves the frame releases the closure.  One
                 record that holds the closure both by its own name and through the branch owns
                 it through the name.  A lambda that captures such a choice therefore captures
                 the closures it was chosen from as well, each by its own name, and holds them
                 as long as it lives.  One the text gives no name of its own — a call's answer
                 in an arm, a local that ends with its arm, what `fwd` held before `if c { fwd =
                 oth; }` — is given one.
                 A lambda that captures a PLACE in a local's value — a link (`q = &o.i`), the
                 variable of a loop over it (`for q in o`; a vector with no name is held as
                 the same loop over a local would hold it), or a
                 bind of a place that owns a droppable (`q = o.i`, or a branch's choice of such
                 places), which cannot be copied — captures the value as well, each by its own
                 name: the slot of the value owns the store and runs every hook in it, and the
                 slot of the place borrows.  What holds of a captured value then holds of `o`:
                 it is not copied (H-Copy-Refuse), and two closure fields do not share it
                 (L-CapFields).  Any other plain bind is a copy (B-Copy), and a closure that may
                 outlive it captures that copy: it shares nothing with `o`.
                 Where a function answers one of several records, exactly one OWNS the store in
                 each arm: of the records that leave with that arm's value — the one handed
                 out, and every closure it reaches through its captures — one.  That is one
                 record in every arm where it can be, and different records in different arms
                 where it cannot (`g` reaches the store through `m`, `h` holds it: `m` owns it
                 where `g` leaves, `h` where `h` does).  A record that stays lets go, in that
                 arm, of what leaves, and releases the rest after the arm's value is made.
  (L-CapTuple)   a tuple LITERAL with two or more closure members that capture one shared value
                 is REFUSED.  A tuple's members are released one by one, so (L-CapOne) has no
                 owner to pick: whichever member owned the value, a member released before the
                 others would free it under them.  A member counts by what it captures, however
                 it is spelled — a lambda literal, a fn local holding one, or a call to a
                 function that answers a closure over its argument — and the tuple counts
                 whether it is returned or kept in the frame.  A SCALAR capture is copied into
                 each record (L-CapScalar) and is not shared.  The cures the refusal names: one
                 closure that takes a selector argument, or a struct that holds the value with
                 plain methods.  A member that calls `fwd` on one side of a choice only captures
                 `fwd` as well, here and in (L-CapFields).
  (L-CapFields)  two closure FIELDS of one struct that capture one shared value are REFUSED,
                 for the reason (L-CapTuple) gives: the fields are released apart — an
                 overwrite of one field releases that field's record alone — so no one of them
                 can own the value.  Every write into a closure field of one host local counts,
                 a struct literal and a field assignment alike, in sequence or in a loop, so a
                 literal followed by an assignment is judged as one host.  One field written
                 twice is a single field.  Two STRUCTS over one value are two records that
                 coexist in the frame, and (L-CapOne) picks their owner.  The cures: one
                 closure field that takes a selector argument, or the value held in a field
                 beside plain methods.
  (L-CapRef)     capturing a `&T` parameter (calls.md F-ParamRef) captures its POINTEE: the
                 `&` is a channel to the CALLER's slot, so the share-or-copy question is asked
                 of what it points at.  A `&S` / `&vector<τ>` is then SHARED by (L-CapHeap) —
                 the same DbRef either way, so a field write, an element write and an append
                 from inside the closure all reach the caller — and a `&integer` / `&text` is
                 COPIED at creation by (L-CapScalar).  For a COPIED pointee the `&` does not
                 survive into the closure, so a write that would replace it is REFUSED
                 (DESIGN_DECISIONS @C115: the copy is what (L-CapScalar) requires).  A SHARED
                 pointee is the caller's own record, so replacing it whole from inside the
                 closure (`p = S { … }`) reaches the caller exactly as a field write does.
                 A LOCAL link to a list or a keyed collection is captured the same way: the
                 closure reads and writes the list the link names at the build, and where that
                 list is a member of a linked group the capture is the record it is a field
                 of, so a write reaches the other members (collections.md Col-Group).
  (L-CapLink)    capturing a LOCAL link to a scalar (`q = &s`, `q = &o.a`, `q = &v[i]!`)
                 captures the VALUE it reads at creation (L-CapScalar): the link does not go
                 into the closure.  A WRITE through it from the closure — `q = v`, `q ⊕= v`, a
                 hand-off to a `&` parameter, in the closure or one nested in it — is REFUSED:
                 it would stay in the closure, where the same line outside writes the source
                 (binding.md B-Ref-Write).  The cure is the source by its own name (`s = 7`,
                 `o.a = 7`), a link made inside the closure, or a plain copy to count in.  A
                 link to a record or a collection is SHARED (L-CapHeap) and writes through.
                 A link to a FUNCTION, a `&fn(…)` parameter included, is captured as the
                 function it holds, and giving it another one from the closure is refused
                 alike (loft#3273).  The cure is a closure that answers the function, written
                 outside (`link = choose();`), or a named function that takes the link.
                 The NAME of a function, a parameter included, is captured and refused alike
                 (loft#3279): write `g = h();` outside, a new name where `g` is a parameter, or
                 keep the function in a field of a struct.
  (L-CapRebind)  a WHOLE-VALUE rebind of a captured heap local is not a mutation-through: a
                 record built before it keeps the store it was built with and answers the
                 build-time value; the local names a store of its own from the rebind on.  So
                 the rebind never clears or refills a store a record still holds — it moves
                 the local to a fresh one first, after reading the local for the right-hand
                 side (ownership.md O-Detach) — and the store the record keeps is released ONCE
                 (L-CapOwn): by the record's cascade where it adopted it, else at the local's
                 scope end.  A second rebind before the next build finds the local on its own
                 store and replaces it in place.  Every spelling of the rebind is one rule: a
                 literal, a call, a variable, a branch, a field and `[]`.
  (L-CapSelf)    a lambda built on the right-hand side of `name = …` does not capture `name`.
                 On a FIRST binding the name holds nothing yet.  On a rebinding of a FUNCTION
                 value the line reads as recursion (`fact = fn(n) { … fact(n - 1) }`), while
                 the capture would answer the PREVIOUS function and so wrap it; the line does
                 not say which is meant.  So a call or a read of `name` inside such a lambda
                 is refused, bound or not, and the refusal names both cures: writing
                 it as `fn name(…) { … }` (L-FnNested) for recursion, and a name of its own for the new function
                 (`log2 = fn(s) { log(…) }`), as (L-CapOnce) asks.  A rebinding of a DATA value is not
                 refused: a lambda there reads the previous value, as (L-CapScalar) and
                 (L-CapHeap) say.
                 A FIELD is no name: `h.f = fn(n) { … h.f(n - 1) }` captures `h`, which it
                 shares (L-CapHeap), so `h.f` inside reads the field when the lambda runs, by
                 then the lambda itself, and the line recurses.  A wrapper on a field names its
                 base as a file-scope `fn`.
```

⚠ **A REASSIGNMENT of the captured variable is not a mutation-through, and the two are worth
keeping apart.** `(L-CapHeap)` shares the store, so `b.v = 9` after the capture reads through;
`b = other` does not, because it rebinds the variable while the closure keeps the `DbRef` it was
built with. That is what a captured vector and a captured struct do — the closure answers the
build-time value. It is also the fact that decides which store the record takes over the free of
([ownership.md](ownership.md) `O-Latest`, loft#1324).

⚠ **A rebind INSIDE the closure now replaces at every keyed kind too (loft#1326).** `(L-CapHeap)`
shares the store, so `m = […]` written inside a closure over a captured `hash` / `sorted` /
`index` / `trie` replaces its contents, exactly as the captured vector spelling does and as the
same collection reached through a captured struct field always did. It used to EMPTY the
collection: the keyed replace is selected on the destination being a struct FIELD, and a capture
is an `OpGetDbRef` rather than an `OpGetField`, so the branch was skipped — the fourth time that
family of selector has been the narrow part while its lowering was already right.

⚠ **CLOSED 2026-09-08 (loft#1447): the keyed kinds now mint, and the rule said so all along.**
A rebind outside the closure reads the BUILD-time value at every kind, as the two paragraphs
above already state for a vector and a struct — `hash`, `sorted` and `index` answered the
reassigned value because `gen_keyed_null(first = false)` cleared the store in place and reused
`store_nr`, so the record's own handle saw the rebind.  The licence is POSITIONAL, which is why
the fix is in the PARSER: `is_captured` is a whole-FUNCTION fact, so minting on it alone orphans
the store a declaration just allocated.  The parser emits the mint at loft#895's local-replace
site, which only a NON-EMPTY keyed literal reaches, and keeps the `Set(v, Null)` after it so
`@FR-O-Latest`'s scan still learns the local was reassigned and the frame still frees what it
now names.  Guard `1447b-a-captured-keyed-local-rebinds-into-a-fresh-store.loft`;
`1324-…`'s keyed cell asserts the answer it used to leave open on purpose.

⚠ **Measured 2026-09-08 (loft#1447), and the shape of the fix is now known even though the
contract call is not.** Both emission sites are the same two lines wearing different names —
`state::codegen::gen_keyed_null` and `generation::dispatch::emit_null_dbref`, each `if first {
… }` then `OpDatabase`, the `!first` arm reusing `store_nr`. Asking `rebind_must_mint(v)`
beside `first` at both makes `hash`, `sorted` and `index` answer the build-time value on both
backends, with the struct and vector controls unmoved — so making the keyed kinds AGREE with
the other two is one term in two places. What blocks it is not the contract: it leaks five
stores, because **`is_captured` is a whole-FUNCTION fact and the licence question is
POSITIONAL.** `set_captured` runs when the closure BODY is parsed, so the predicate is true for
assignments that precede the build — and `h: hash<K[id]> = []` emits TWO `Set(v, Null)` (the
declaration, then the statement's own lowering) with the record built after both, so minting at
the second orphans the store the first allocated. The dense spelling is correct only because
`parse_object` is a parser site where position is known. Closing this needs the parser to record
where the capture is BUILT — not a wider predicate.

**Boxing is invisible, and that is the rule.** A scalar the closure writes to has to live
somewhere both sides can reach, so it moves off the stack into a one-field record.  That is a
change of ADDRESS, never of type: a `u8` capture is still a `u8`, one byte wide, refusing what
`u8` refuses.  Read `(L-CapBox)` as the thing you may assume when you cannot see where a
capture is stored — the declaration is still the whole truth about it.

**In words.** A closure that captures an `integer x` freezes `x`'s value at the moment the closure
is built (verified: capture, then `x = 20`, still yields `10`).  If the closure ASSIGNS to `x`,
that write is not lost: it reaches the outer `x` and the closure's next call sees it
((L-CapWrite), verified on both backends for `integer`, `text`, `float`, `boolean` and a plain
enum, in each spelling with and without `?`, including when the closure is called through
another function — `tests/scripts/1408-…`).  The two halves read as one sentence: the closure
owns the variable's value from the moment it is built, and hands it back. A closure that captures a struct or
vector shares it — mutating a field of the captured value afterwards shows up when the closure runs
(verified: `b.v = 9` after capture yields `9`). This mirrors the parameter contract in
[calls.md](calls.md): heap is shared, scalars are copied.

### First-class — store, pass, return; application is a call

**A function in a text** (types.md `(D-Function)`; a record written as text, as JSON or in a store
file).  A function is written as its full name, `save` or `buttons::save`; a closure or a lambda has
none, and its field is left out.  Read back, these limits hold:

1. Only a full name gives a function: no expression, closure, lambda or number.
2. The function's type is exactly the field's.
3. It is one the program defines, or a library of it as `pub`; never one of the standard library or
   a private one of a library.
4. That set is fixed when the program is compiled.
5. All else, and an absent field, takes the declared default, and is a misfit (@C148) unless absent.
   A type without that default cannot be read.
6. In a sandbox a load needs the grants of every function in the set and of the default.

```
  (L-Apply)   ⟨c(args), σ⟩   applies closure/fn-ref c: bind its parameters to args (calls.md
              F-Args/F-Param*), run body in ⟨code, env⟩, yield the return (calls.md F-Call).
  (L-Escape)  a closure is a VALUE: it may be stored in a variable or struct field, passed as an
              argument, and RETURNED from a function — a returned closure keeps its captures
              (it escapes cleanly).
              What a returned closure keeps, (L-CapOwn) decides: a struct whose fn field holds a
              capturing closure leaves the frame with the record built in its own store,
              adopting its captures, and the struct releases them once at its death (loft#1867);
              placed into another struct's field, overwriting that field releases what the
              displaced closure adopted (loft#1877).  An enum variant's payload field is a
              struct field here: the variant adopts what its closure captured, and the enum's
              release, through whichever variant it holds, releases it (loft#2873).  A fn field
              that several variants declare at one type is one field to `v.f`: the closures
              written into it share one record, and each variant has room for it, so a read, a
              call or a write asks nothing of the variant `v` holds (loft#3522).
              A COLLECTION element holds a plain fn-ref, never a capturing closure and never a
              struct or an enum value transitively carrying one (@C116, #318 — whether the collection type is
              spelled out or inferred from a literal, comprehension, `map` or generic instance);
              open-set per-element state lives in ordinary data fields beside a non-capturing
              `fn` field.
              A STORED tuple is such a holder: a tuple that is a collection element, a struct
              field, a capture, or a returned value with a text, a collection or a record in it
              keeps a function's number in its `fn` member, so a capturing closure is refused
              there, written in place, held in a tuple local, or handed to a callee that stores
              the tuple.  A tuple of the frame holds one, is copied and is handed on.
              A fn LOCAL is capturing for this rule and for a fn-ref struct field when it ever
              held a closure: one built in this frame, one a call minted and handed it, or one
              read out of a tuple of this frame.  Such a local goes into neither a
              collection element nor a struct field (an enum payload is one); the field takes
              the lambda written in place.  A copy of a fn PARAMETER is not judged here: the
              caller's value is checked where it is passed (the refusal at the argument, loft#2492).
              A function that stores a function it is given so is no VALUE, and a lambda does not
              store one: a call through a function value does not say whether what it hands over
              captures.  The way out is to store a closure that calls it, `fn() -> integer { f() }`.
  (L-FieldCall) a closure read out of a struct FIELD that can hold one is CALLED where it is
              read — `h.f(…)`, or `(h.f)(…)` — and every other use of the read is REFUSED:
              bound to a local, returned, yielded, passed as an argument, put in a tuple, a
              collection or another struct.  Kept, it would be a second name for the record
              the struct holds, which an overwrite of the field, a rebind of the host or the
              host's release lets go of under it (loft#2872).  The host may be any
              expression — a local, a parameter, a call's result, a nested field — and an
              enum variant's payload field is such a field (`e.f(…)`).  A PATTERN binding of
              the field (`H { f } =>`, `F { f } =>`) is a kept read and is refused; the field
              is matched as `f: _` and called on the matched value (loft#2873).  A field that
              only ever holds plain fns holds no record, so its fn is read out, bound and kept
              freely; the field as an assignment target and a comparison against `null` keep
              nothing.  The cures the refusal names: call it where it is read, or pass the
              struct itself.
```

**In words.** A closure is an ordinary value. You can put it in a variable or a struct field, pass
it to another function, and return it — and a returned closure still remembers what it captured
(verified: `fn mk(n) -> fn()->integer { fn()->integer { n } }`, then `mk(7)()` yields `7`; a
closure in a struct field `h.f()` yields `42`). Calling it is just a call ([calls.md](calls.md)),
with the closure's environment in scope.

---

## Deviations

**OPEN: 3.**  Every closed entry is recorded in [closures-history.md](closures-history.md).

- **D-clo-54** *(loft#2929, loft#3002)* — `(L-CapOwn)` / `(L-CapOne)` pick no owner where one name <!-- doc-lint: ok -->
  stands for a closure the frame wrote and one a call made.
  A name given both in statements (`f = fn() { r.a }; if c { f =
  made(2); }`) has one owner, the name.  Open there: `f` is returned and the frame reads `r` after the `if` (read
  after free), or `r` is given another value after the build (freed twice).  In `f = made(1); if c { f = fn() {
  r.a }; }` the hook of `r` runs ahead of that of the closure `f` holds, where `(H-Drop)` says the reverse.
  In a loop (loft#3002), a value that one closure writes, where a second closure over it is built in the <!-- doc-lint: ok -->
  opposite arm of a branch, or the struct is moved after the loop: a store leaks for each pass.
  A local that a branch gives either a call's closure or a lambda over a
  local, outside a loop: the call's closure is never released (`g = if c { made(k) } else { fn() {
  x[0]! } }`, leaked).  The workaround: a name of its own, bound once, for each closure, and for the
  answer of such a call; in a loop, build the closure in a function of its own.
  Closes with closures as values (@PLN239 P5), whose copy owns its state.
- **D-clo-58** *(loft#3016)* — `(L-CapHeap)` with `(B-Copy)`: a returned closure over a plain bind of a <!-- doc-lint: ok -->
  place in a PARAMETER's value (`q = o.i; fn() { q.a }`) sees what the caller writes into the value
  later.  The workaround: copy what the closure reads (`q = P { a: o.i.a }`).
- **D-clo-57** *(loft#3011, loft#3012)* — `(L-CapWrite)`: a write through a captured link to a <!-- doc-lint: ok -->
  scalar (`q = &s; fn() { q = 7; }`) reaches neither `q` nor `s`, and a captured link to a text
  field crashes the interpreter.  The workaround: name the variable or the field itself in the
  closure.

> **An `OPEN: 0` is a claim to re-measure, and this one moved four times in a day** — 0 → 1 → 2
> → 0 → 1, each step a probe pushed one axis off what the oracle below holds fixed, and each
> answer measured rather than argued.  The
> closing guards are `1248-…` (a fn-ref `??` join's argument witness and single capture witness),
> `1248b-…` (the capture SLOT: two store-bearing captures, a captured collection, a capture
> beside a pure mint, a capture returned directly), `1257b-…` (a collection return freed by
> identity, every kind and spelling) and `1320-…` (a branch-joined binding).  What they hold
> FIXED: **every closure is built in the frame that calls it**, every witness variable is assigned
> once, and no closure is stored in a container or in a struct a container holds (a decided
> refusal, @C115/#247).  ONE shape is still DECLINED and asserted by value only — `c ?? d`, where
> either capture may come back — and it keeps the leak it had.  The second, **a capture variable
> reassigned after the build, is no longer declined**: loft#1446 put it on store identity and
> `1446-…` asserts it, across one and two closures, one and two reassignments, a reassignment
> between the builds, `null` and a minting call as the source, a vector capture, and a build
> inside a loop.
>
> That first fixed axis is where loft#1439, loft#1440 and loft#1444 all live: a closure that
> OUTLIVES its frame.  `1439-an-escaping-closure-keeps-its-nullable-capture.loft` covers it now
> — the nullable capture that was read after release, with the dense, absent, collection, text,
> kept and record-enum cells beside it — and `1440-one-store-has-one-owner-among-two-closures.loft`
> covers two adopters, and `1444-the-returned-closure-is-the-one-that-keeps-its-capture.loft`
> moves the BUILD ORDER those two hold fixed — first, last and middle of three, delivered by a
> tail, by an `if` over two closures, by an explicit `return`, and written straight out.
> `an-escaping-capture-of-a-join-keeps-the-store-it-holds.loft` moves the CAPTURE'S SOURCE off a
> single owner (loft#1721): a capture bound from a `??` or a value branch holds one of several
> stores, and each arm's owner is released by store identity against it.  A join capture
> reassigned after the build is released against the record's capture slot instead
> (`1725-…loft`, loft#1725).
> `a-sunk-branch-bind-captured-by-an-escaping-closure-keeps-its-arm.loft` does the same for a
> bind written out per arm (`d = f(); c = d ?? [9]`, `c = d ?? e`, an `if` or `match` over a
> local and a literal): each arm builds into a store of its own, and every one of them is the
> local's join owner (loft#1726).

`D-clo-18` and `D-clo-20` are decided refusals ([DESIGN_DECISIONS @C115](../DESIGN_DECISIONS.md)),
not deviations: `(L-CapScalar)` gives a closure a COPY of a `&` scalar parameter, so a write to
it from inside the closure has no shared record to land in, and the heap twin takes the same
refusal one rule over.

The full register — every entry, open and closed, with its dates and issue numbers — is
the companion [closures-history.md](closures-history.md).

## Conformance

- **Both forms capture identically (`L-Fn`)** — `x=10; [1].map(|y| { y+x })[0]` is `11`, and the
  long form `[1].map(fn(y:integer)->integer{y+x})[0]` is also `11`; a captured heap value is shared
  (`b.v=8; [1].map(|z| { z+b.v })[0]` is `9`). A non-capturing `[1,2,3].map(|x| { x*2 })` is
  unchanged (`2`). (Guard `tests/scripts/85-short-lambda-capture.loft`.)
- **Capture semantics (`L-CapScalar` / `L-CapHeap`)** — a captured scalar reads its
  creation-time value; a captured struct reads its *current* field value (`b.v=9` ⇒ `9`); a
  captured value struct the closure only reads reads its creation-time value, and one it writes
  shares the variable (guards: the `loft-suite` cells under `closures/L-CapScalar`).
- **First-class (`L-Escape`)** — a closure returned from a function, or stored in a struct field,
  works: `mk(7)()` is `7`; `h.f()` is `42`.
- **A fn-ref reaches every CONTAINER (`L-Escape`, measured 2026-08-22)** — vector element by
  literal and by `+= [f]`, keyed-collection value, struct-enum variant payload read
  per-variant, and struct-in-vector all carry one and call it back out, on both backends.
- **…and a place that ALREADY holds one takes a new fn-ref (`L-Escape`, D-clo-3)** — a live
  local, a live tuple member (guard
  `loft-suite/attic/scripts/fn-ref-reassignment-tops-up-the-pair.loft`), and a struct field, a vector
  element, an element's field, a field's element and a `&`-parameter's field (guard
  `loft-suite/attic/scripts/fn-ref-assigned-into-a-field.loft`), from a bare name, an inline lambda
  (capturing or not), a non-capturing local and a call — including over a field that already
  owns a closure record, and 200 times in a loop without the store growing. A source the
  LITERAL refuses (an `if`/`match` arm, P215; a capturing source into a collection, #247)
  is refused identically here, by the same diagnostic.
- **No-crash on an un-inferrable stored lambda (D-clo-2)** — `g = |y|{…}; xs.map(g)` now emits a
  clean "cannot infer" diagnostic on both backends, not a panic (guard
  `tests/leak.rs::dclo2_stored_short_lambda_map_no_crash`). The same diagnostic covers
  `any` / `all` / `sort_by` / `filter`: it fires at the LAMBDA, not per combinator.

Closures are a full first-class contract: construction, every container measured above, and
re-assignment into a place that already holds one. What a closure may not do is bounded by
two decisions rather than by gaps — one capture shape per fn-ref attribute, and no capturing
closure inside a collection (DESIGN_DECISIONS.md @C116, loft#247) or inside a struct that a
collection holds (#318).  Both bounds hold through a call: a capturing closure passed to a
parameter its callee KEEPS — writes into a collection or a fn field, itself, through a local or
by handing it to a callee that keeps it — is refused at the argument, because the
callee's parameter type says nothing about what the caller passes and only the caller sees the
closure (`src/parser/closure_flow.rs`).  A callee that only calls its parameter, or hands it to
one that only calls, takes any closure.
