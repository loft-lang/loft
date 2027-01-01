<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/iteration.md — small-step semantics for iteration (strict)

**Catalogue:** @F3 (scalar/collection core), @PLN89 (differential oracle).

> **Rules then deviations** (see [README](README.md)). This is the small-step relation for
> loft's **iteration**: the `for … in …` loop, the iterator protocol it desugars to, ranges
> and text iteration, and the collection **combinators** (`map` / `filter` / `reduce` and the
> `[for … { … }]` comprehension). It extends [operational.md](operational.md)'s scalar core
> and reads/writes the heap via [heap.md](heap.md). It is another written contract for a part
> operational.md's D-op-1 named unwritten — the piece where the two backends differ most
> (interp walks a store index; native emits a Rust loop).
>
> Scope: **sequential** iteration. The parallel form `par(…)` reorders and is its own contract
> — see [concurrency.md](concurrency.md).

## Notation

Uses [operational.md](operational.md)'s `⟨e, σ⟩ → ⟨e', σ'⟩` and [heap.md](heap.md)'s heap `H`.

- An **iterator** is a pair `it = ⟨i, src⟩`: a cursor `i` (an integer index, or a text byte
  position) into a source `src` (a vector/collection reference, a range, or a text value).
- `len(src)` is the element count; `elem(src, i)` reads the `i`-th element via `H-Index`
  ([heap.md](heap.md)); both are `null` past the end (they never fault).
- `x` is the loop variable, bound fresh each round; `body` is the loop body.
- **Also backs pattern matching** ([matching.md § PEG patterns](matching.md), @PLN35 SPEC-FIRST):
  the same `⟨i, src⟩` cursor walks a slice pattern — *anchor* = save `i`, *revert* = restore `i` —
  so backtracking over a vector needs no new primitive; a read past the end is `null` (`I-Done`),
  never a fault. (An *iterator* pattern cursor cannot re-index, so it adds a memo buffer + two ops —
  matching.md `P-Anchor`/`P-Revert`.)

---

## Rules

### The `for` loop desugars to an index cursor

```
  (I-For)      for x in src { body }
                 ≡  it := ⟨0, src⟩ ;
                    loop { if i ≥ len(src) { break } ;
                           x := elem(src, i) ; i := i + 1 ;
                           body }
  (I-Next)     ⟨next(it), σ⟩ → ⟨elem(src, i), σ⟩   then i ← i+1        when i < len(src)
  (I-Done)     ⟨next(it), σ⟩ → ⟨done, σ⟩                                when i ≥ len(src)
  (I-Index)    in the body, x#index is the position x was read at: the cursor i of (I-Next)
               over a vector; over a slice v[a..b] — and rev of either — the position in v,
               so v[x#index] reads x whichever part of v is walked.  An insert or a
               removal in the body on the walked vector moves x#index with x where it lies
               before x — the compiler writes the fix-up beside the move, so a use reads
               nothing at run time; the removal of x itself leaves x#index the position x
               was removed at.  A move inside a function the body calls is followed
               alike, through whatever hands it the walked vector — the vector, a record
               that holds it, a call further down — where the call makes nothing but
               inserts, however many, or one removal outside a loop: the function runs in a
               form that moves x#index beside its move, the walk's cursor keeps its distance
               from x, and x is read again after the call (C13).  Any other move inside a
               callee is not followed.  The position a
               program writes in the place of a write follows alike, and also through a
               callee's inserts and reverses (operational.md, E-Place).  (A text's or text
               slice's c#index and c#after are its byte offsets in the underlying text t,
               (I-Text).)  The word is the loop's on every value a loop walks: on a File loop
               variable f, f#index is the loop's position, and the File's own offset is
               f#offset — a `#` word has one meaning on every value.
  (I-LoopWord) x#index, x#count, x#first, x#last and a text loop's x#after are values the
               loop answers, never places: assigning one (`=`, `+=`), handing it to a `&`
               parameter and linking it (`i = &x#index`) are refused when the program is
               built.  A jump through a vector is written with `while` and an index of the
               program's own.  (A File's f#after is no loop word: it is the File's seek
               position, and `f#after = pos` seeks.  f#offset, where the last read started, is a
               value the File answers: assigning or linking it is refused.)
  (I-Count)    in the body, x#count is the number of passes of THIS loop before this one, and
               x#first ≡ x#count == 0 — on every loop: a collection, a slice, a range, a text,
               a keyed collection, a generator, a type's `operator next`, a filtered loop (its
               passes count the elements that matched), and the unrolled `for f in x#fields`
               (the fields it walks).  It counts the loop's passes, not a cursor's items: one
               a handler takes from the same cursor inside the body is not a pass.
```

**In words.** `for x in src { … }` runs the body once per element, **in index order 0, 1, 2, …**,
binding `x` to each element, and stops exactly when the cursor reaches the length. The cursor is
re-read each round, so it observes the length **as it is at that step** (loft does not snapshot
the length of a collection it walks).  What a write made while the walk runs does to it is
*Writes while a walk runs* below, per kind: a vector is walked by POSITION (I-Position), a
`sorted` or an `index` by KEY (I-Resume), a `hash`, `spatial` or `trie` through a snapshot of
its records (I-Snapshot).  The SOURCE is not
re-read: see *The source is evaluated ONCE* below. The loop is a pure desugaring to
[operational.md](operational.md)'s `loop`/`break`/`if`, so its control flow is already pinned;
`I-For` only fixes the ORDER and the stop condition.

### A walk over a sorted or an index resumes by key

```
  (I-Resume)   for x in c { body }      over a `sorted` or an `index` — a key range `c[a..b]`, a
                                        partial-key match `c[k]` and `rev` of each included: once
                                        the walk gave key k, its next step gives the least key
                                        ABOVE k (below k, walking `rev`) that c holds AT THAT STEP,
                                        and the walk ends past c's last key or past its range's
                                        end bound, compared by key (a bound shorter than the key
                                        compares its prefix).  So a write between two steps — in
                                        the body, through a call, by another holder of a cursor
                                        over c — is defined: a key inserted past the walk's place
                                        is given in its turn, one inserted behind it is not, a
                                        removed one is not, and no key is given twice.  So the
                                        body may append to c (`c += [r]`), which the other kinds
                                        refuse.  These are writes INTO c (I-Write); a c that is
                                        REPLACED is walked as it was (I-Replace).
```

**In words.** The walk's place is the KEY it gave last, not a position: removing that record,
removing or inserting before it, or growing the collection by many keys moves nothing the walk
gives.  It keeps the key beside its state and steps from where it stands while that place still
holds the key — one compare — and seeks the key otherwise.  A body that cannot write a keyed
collection (no call, no function value, no `yield`, only operators that read, compute, format
or write a scalar or text field) walks by position, which gives the same items there.  A
`hash`, a `spatial` and a `trie` have no order to resume in and walk their snapshot (I-For).
Guards: `loft-suite/rules/iteration/I-Resume/`.

### Writes while a walk runs

```
  (I-Write)    a write made while a walk over a collection c runs — between two of its steps — is
                                        either INTO c (an insert, a removal, a same-key replace,
                                        `clear`, a write to an element's fields) or REPLACES c (an
                                        assignment to the place the source read, or to a place
                                        holding it: `c = …`, `db = …` while walking `db.c`).  The
                                        ROUTE never matters: the body, a function it calls at any
                                        depth, another holder of a cursor over c, and a member of
                                        c's linked group (collections.md Col-Group: a write through
                                        any member is a write to every member) all make the same
                                        write, and the walk answers it the same way.
  (I-Replace)  a REPLACED c                the walk goes on over the collection it started with,
                                        as (I-For) evaluates the source once: it gives what that
                                        collection holds, and the replacement is not seen.  The
                                        collection it started with lives until the walk ends, as
                                        it stood at the replace: the writes INTO c before it are
                                        followed as the kind's rule says (I-Position, I-Resume).
                                        A same-key insert into a keyed collection replaces the
                                        element it lands on, and so every place inside that
                                        element.  A cursor made over c (I-Cursor) is that walk:
                                        rebinding the place that held c leaves the cursor on c.
                                        A CALL that hands a callee c beside a place holding it
                                        (`f(h.r.items, h)`, `f(v[1], v)`, links to `hs[i]` and
                                        `hs[j]`), where the callee walks c or steps a cursor over
                                        it and gives that place a new value meanwhile, is refused
                                        at compile time: in the callee nothing ties the two
                                        parameters, so its walk could not keep c.  Two elements
                                        of one collection may be one place whatever their
                                        indices.  A caller handing both its own parameters on is
                                        judged at its callers; arguments proved apart (other
                                        variables, other fields, a copy — a plain bind is one,
                                        B-Copy) run.
  (I-Position) for x in v, v a vector or a slice v[a..b] (and rev of each) — the walk's
                                        place is the ELEMENT it gave last, and it follows that
                                        element while v changes, whoever changes it (I-Write: the
                                        body, a call, a cursor's other holder, a linked member).
                                        An element removed is not given; a removal at or before
                                        the place — x#remove, `remove`, `clear` — leaves the next
                                        step on the element that followed, so none is skipped.
                                        An element inserted behind the walk (`i <= place` forward;
                                        `i > place` walking `rev`, since `insert(i, x)` inserts
                                        before index `i`) is not given, and the element given last
                                        is not given again; one inserted or appended ahead of the
                                        walk (`i > place` forward; `i <= place` walking `rev`) is
                                        given in its turn, so a forward walk whose every step
                                        appends does not end.  Where the element given last was
                                        removed, the walk stands in the gap it left until its
                                        next step: an element inserted into that gap is behind
                                        the walk, as if inserted before the removed element.  So
                                        a removal and an insert at its index — a replacement, in
                                        either order — give the replacement no turn, as
                                        `v[i] = x` gives it none.  After `clear` nothing is ahead, and
                                        an element appended later is given by a forward walk.
                                        A slice's end follows the element it ends before: an insert
                                        or a removal ahead of it moves it.
                                        A REORDER — `sort`, `sort_by`, `reverse` — moves elements
                                        across the place, which no walk can follow: it is refused
                                        at compile time where the walk can step again after it
                                        (in the body, in a function the body calls with v, through
                                        a member of v's linked group).  A reorder followed
                                        directly by `return`, or by `break` of that loop, is
                                        allowed.  Where the compiler cannot see the walk — a
                                        cursor stored in a field or an element, a call through a
                                        function value — the reorder halts the program, naming
                                        the walk it would break.
                                        A CURSOR over v (`v as iterator<T>`, I-Cursor) is the same
                                        walk, and follows v's elements the same way, stored or
                                        not.  The parser also refuses `v += …` written directly
                                        in the body to the vector it walks — a diagnostic against
                                        the walk that never ends, not a part of this rule.
  (I-Snapshot) for x in c, c a hash, a spatial or a trie — the walk takes a snapshot of c's
                                        records at its FIRST step (for a cursor, its first
                                        `next`, not the `as`), and gives, in Col-Order order, each
                                        snapshot record c still holds at its turn, as it is then.
                                        A record removed before its turn is not given; a record
                                        added after the snapshot is not given; a same-key REPLACE
                                        (collections.md Col-Insert) puts the replacing record in
                                        the replaced one's place, so that key is given once,
                                        with the record that holds it at its turn.  A removal
                                        followed by an add of the same key is a removal and an
                                        add: the key is not given.  `#remove` and `clear` are
                                        removals.  A spatial has no same-key replace (two
                                        records may share a point).
  (I-Remove)   x#remove                 in the body of a walk over a collection — a vector, a
                                        slice of one, and each keyed kind; never a range, a
                                        text, a generator or a type's `next` — removes x from the
                                        collection, and the walk goes on with the element that
                                        followed x: none skipped, none given twice.  A walk over
                                        l?, l! or l ?? d that removes is over l itself where l is
                                        present, whether l is a field, a local or a link.  Over a slice
                                        the slice's end moves back by one, so it still ends at
                                        the element it would have ended at.
               it#remove                on a cursor made by `as` over such a collection
                                        (I-Cursor), removes the item the cursor gave last; its
                                        next step gives what followed it; in a loop over the
                                        cursor, x#remove is it#remove.  Refused on a cursor over
                                        anything else.  Before the cursor gave an item, and a
                                        second time for one item, it removes nothing.  A
                                        removal a locked store discards
                                        removes nothing, and the walk still goes on with the
                                        next element (collections.md Col-Remove).
               l#remove                 on a `&` link to a node of a LIST — a struct with
                                        exactly one field of its own kind, `next` — removes the
                                        node l names: the place l names takes l.next, and l
                                        still names that place, so it names the node that
                                        followed (binding.md B-OutOfLine).  On an empty place
                                        it removes nothing.  Refused on a link to a record of
                                        any other shape: on a tree, which child takes the place
                                        is the program's to write (`l = l.left`).  @C192
  (I-Item)     the loop variable x of a walk over a collection of records is a VIEW of the
                                        element it was given: a loop variable is not a bind, so
                                        binding.md B-Copy does not reach it.  When the
                                        collection is disturbed while x is still used (B-Disturb:
                                        a removal, an insert, a same-key replace, a replacement —
                                        any route, I-Write), x keeps the value it had when it was
                                        bound (heap.md H-Materialise): a read gives that value, a
                                        write reaches x's own copy and not the collection, and
                                        the author is told.  A write made BEFORE the disturbance
                                        reaches the collection.  This holds whatever x's place is
                                        underneath — a position (vector, slice, sorted) or a
                                        record (index, hash) — so the kinds cannot differ here.
                                        A removal the compiler proves lies AFTER x's position
                                        — `v.remove(k)` reached only where `x#index < k` held,
                                        neither written since — renumbers no position up to x's
                                        (B-Disturb), so it does not disturb x: x stays a view
                                        and a write through it lands (@C190).
                                        A move of the walked vector written in the body — an
                                        insert, a removal — does not disturb x either where
                                        x follows it (C13): x is read again at x#index (I-Index)
                                        beside the move, so a write through it lands in its
                                        element.  A removal of x's own element leaves x a copy
                                        of it: x can be read and changed, and the changes land
                                        nowhere (C14).  A call whose moves are
                                        followed (I-Index) is such a move: x is read again
                                        after the call, or names the copy where the callee
                                        removed x's own element.  x follows only where every
                                        disturbance in the body is such a move and no move can
                                        run after a removal in one step — no move written
                                        after it, no removal inside a loop of the body;
                                        anywhere else x keeps the copy above.
  (I-LoopNoAssign) a loop variable — of every type, over every source — is never the target
                                        of `=` in the body: how a name is bound is part of its
                                        type, as calls.md F-ParamNoAssign says of a parameter.
                                        The program gives the new value a name of its own
                                        (`next = …`), or replaces the element where the
                                        collection is to hold it: `v[x#index] = …` in a
                                        vector, or a link by the key in a keyed collection
                                        (`l = &c[x.k]; l = …`, which keeps the key,
                                        collections.md Col-Assign, and does not disturb the
                                        walk).  `⊕=` and a write to a part stay (I-Item,
                                        operators.md Op-Compound).  Only a `&` name writes its
                                        place (@C194).
```

**In words.** A loop and a cursor are one walk, and a write between its steps is classified
first: into the collection, or replacing it.  Replacing it never changes the walk: it keeps
the collection it started with, as it keeps a text or a range's bounds.  A write into it is
answered by the kind's own order — a vector's position, a sorted or index's key, a hash,
spatial or trie's snapshot — and the route the write took makes no difference, a call or a
linked sibling included.  The two consequences a reader trips on are stated, not left to be
derived: a vector walk follows the element it gave last, so a removal, an insert or a `clear`
by any route skips nothing and gives nothing twice — the vector's twin of a `sorted` or
`index` resuming by key (I-Resume) — and only a reorder, which no walk can follow, is refused;
it walks every append, so an append on every step never ends.  A `hash`, `spatial` or `trie`
walks its snapshot, so a removal there only means the record is not given.  The loop variable is a view of the element and keeps its value
when that element is moved or removed under it, the same promise every view carries.

### `while` tests before every round

```
  (I-While)    while c { body }
                 ≡  loop { if !c { break } ; body }
```

**In words.** The condition is reduced before every round, the last one included: a loop
that runs its body N times reduces `c` N + 1 times, and a loop whose condition is false at
once reduces it once and runs nothing.  It is the one loop whose test is an operand the
author wrote, so it is the one place a loop's own operand runs once a step
([operational.md](operational.md) `(E-Once)`); the condition is a truthiness position
(`(E-Truthy)`).

### Ranges and text iterate the same shape

```
  (I-Range)    for x in a..b { body }   iterates the integers a, a+1, …, b-1 (empty if a ≥ b);
                                        x is the value, not an index.  A range starts at an
                                        integer, a character or a variant of an enum without
                                        fields (I-Enum); any other start — a float, a text, a
                                        boolean, a record, a collection, a variant that carries
                                        fields — is refused at compile time, in a loop and as
                                        a cursor alike.
  (I-RangeIncl) for x in a..=b { body } iterates a, a+1, …, b — b INCLUDED (empty if a > b).
                                        The stop is decided on the value just YIELDED, so the
                                        sequence is exact when b is the type's MAXIMUM and the
                                        loop never has to represent b + 1.
  (I-RangeFrom) for x in a.. { body }   iterates a, a+1, … with NO end: only the body leaves it
                                        (`break`, `return`).  It stops after yielding the type's
                                        MAXIMUM, as `a..=MAX` does, so the counter never
                                        overflows.  The `{` after `..` is the body, never a bound.
                                        Reversed, it has no last value to start from: `rev(a..)`
                                        over integers or characters is refused, in a loop and as
                                        a cursor alike.  An enum's `A..` ends at its last variant
                                        (I-Enum) and a slice's `v[a..]` at the subject's length,
                                        so both reverse.
  (I-RangeNull) a range bound that is `null` makes the range EMPTY in every form above (`a..b`,
                                        `a..=b`, `a..`, `rev(a..b)`, `rev(a..=b)`): the body runs zero
                                        times.  A bound WRITTEN as `null` is refused at compile
                                        time — that loop can never run; a bound only known at
                                        run time is tested once, before the first round.
  (I-Enum)     for c in E { body }      for a plain enum E (no variant carries fields) iterates
                                        its variants in declaration order, the order of
                                        (Op-EnumNum); a range of its variants (`A..B`, `A..=B`,
                                        `A..`, reversed) iterates that run of them, `A..` to the
                                        last.  Both ends are variants of ONE enum.  An enum whose
                                        variants carry fields is refused: such a variant has no
                                        value until its fields are given.
  (I-Cursor)   a CURSOR — a generator, or a value whose type has `operator next` — is a
                                        place.  `for x in c` steps c itself, as a handler
                                        holding c and a later `c#next` see: after the loop c is
                                        where the loop left it (past its last item, or where a
                                        `break` stopped it).  `p#next` steps the cursor held at
                                        the place p once — a variable `c#next`, a field
                                        `h.g#next`, an element `v[i]#next` — and answers its
                                        item, null past the end; `for` is the walk.  `next(c)`
                                        and `c.next()` are no step: they are refused, naming
                                        `c#next`, so a type's `operator next` is reached only
                                        by `#next` and `for` (Op-Name).  In a generic, a bound
                                        that declares `operator next` steps T the same way.  A
                                        value-`const` cursor is refused: walk a copy,
                                        `d = c; for x in d`.
                                        `x as iterator<T>` makes a cursor of any source a `for`
                                        walks — a vector (a slice, a literal, `rev`), a range
                                        (`(a..b)`, `(a..=b)`, `(a..)`, `rev(a..b)`, `rev(a..=b)`;
                                        the parentheses are needed, as `as` binds tighter than
                                        `..`, and `a..b as iterator<T>` is refused),
                                        a plain enum or variant range (`E`, `rev(E)`, `(A..B)`),
                                        a text or text slice (`T` is `character`), a type with
                                        `operator next` (stepped in place) — stepping the same
                                        items in the same order, as the generator that is that
                                        `for`; `T` must be what the source walks.  A keyed
                                        collection (a sorted, an index,
                                        a hash, a spatial, a trie) is a cursor over its records in
                                        key order, the generator that is the `for` over it, so a
                                        sorted or an index resumes by key (I-Resume) and a hash
                                        walks its snapshot (I-Snapshot); `it#remove` removes what
                                        it gave last, at the statement that asks (I-Remove).  Its
                                        frame holds the store of every heap source for its life
                                        (coroutines.md G-Arg-Rebind), so it may outlive the scope
                                        that made the source and ignores a whole rebind of the
                                        caller's variable.
                                        A generic bounds on `Steps` (`type
                                        Item; operator next`) to walk any type with `operator
                                        next`.
  (I-Break)    c#break                  ends the loop that walks the cursor VARIABLE c.  Inside
                                        that loop it is `break` at its level.  In a function that
                                        took c as a parameter, outside any loop of its own over
                                        c, it ends the CALLER's loop: the function returns at
                                        once (a value it owes is null, and the caller never reads
                                        it), and the caller leaves the loop walking c right after
                                        the call, as if `c#break` were written there.  A function
                                        that hands its parameter c to one that breaks it, outside
                                        its own loop over c, breaks it too; inside such a loop the
                                        break ends that loop.  Refused: a call that can break a
                                        cursor no loop around it walks; `#break` on a field or an
                                        element; a `pub` function, a lambda or a function value
                                        that ends its caller's loop without its parameter saying
                                        so (I-Keep): `p: iterator<T[#break]>` declares it, and
                                        then each of them may.  A type with `operator next`
                                        cannot say it in a parameter.
  (I-Last)     x#last                   in the body of the loop binding x, true when x is the
                                        loop's last element: the loop's end test with its
                                        position stepped once more, computed where it is read —
                                        a loop that never reads it pays nothing.  Answered for a
                                        vector (a field's, a slice, reversed), a literal, a range
                                        (`..`, `..=`, reversed) and a text (the next character's
                                        byte offset at the text's end).  A sorted or an index
                                        answers it by the walk's own seek from the key it gave
                                        (I-Resume), without moving the walk.  Refused where the
                                        end is known only by taking the next element: a filtered
                                        loop (`for x in v if c`), a hash, a spatial or a trie
                                        (their snapshot walk).  Over a cursor
                                        variable whose type keeps `#last` it is that cursor's
                                        `c#last` (I-Peek); a generator walked unbound is refused.
  (I-Peek)     peek(c), c.peek()        the item the next step gives, LEFT in the cursor: every
                                        holder's next step takes it (no resume), a second peek
                                        answers it again, and the end is null to the look and to
                                        the step.  The look is a view — a record it answers is
                                        handed over by the step that takes it (G-Own), a text is a
                                        copy; `#count` counts the take; a cursor released with an
                                        item looked at releases it.  `c#last` is `peek(c) ==
                                        null`, read where asked, on a cursor whose type keeps
                                        `#last`.  A tuple item is refused (no null to show the
                                        end); a type with `operator next` is looked into as `c as
                                        iterator<T[#last]>`.
  (I-Keep)     iterator<T[k, …]>        lists what a cursor's type keeps, each `k` one of
                                        `#count`, `#index`, `#last`, `#break`, `#remove`.  `#count` is KEPT by the cursor:
                                        `it#count` is the items taken from it by any holder since
                                        it was made, read only through a type that keeps it.
                                        `#index` is KEPT the same way on a cursor made by `as` from
                                        a positioned source (vector, slice, text, text slice, `rev`):
                                        `it#index` is the position of the item last TAKEN (`null`
                                        before the first take and after the end; never a peeked one,
                                        I-Peek), on a text cursor `it#after` is the byte offset past
                                        that codepoint (`it#index + width`, I-Text), and in `for x in
                                        it` `x#index` and `c#after` read them.  `it#next` is no
                                        position but the step (I-After, I-Cursor).
                                        `#remove` is KEPT on a cursor made by `as` from a mutable
                                        collection (vector, slice, sorted, index, hash, spatial,
                                        trie): `it#remove` and `x#remove` in `for x in it` remove
                                        the item last TAKEN immediately at the statement that asks
                                        (I-Remove), and are refused on a read-only (`const`) or
                                        non-collection cursor.
                                        A generator is made by a call — the generator's return
                                        type, a binding's declared type or `gen() as
                                        iterator<T[#count]>` may say it keeps the count there;
                                        any other cursor arriving where more is kept than it
                                        keeps is refused (a count or remove capability cannot be
                                        made up), and a cursor keeping more passes where less is asked.
                                        `#break` is the parameter's declaration (I-Break): no
                                        state, no part in that order, and a function type agrees
                                        on it exactly.  `#last` keeps no state either — it looks
                                        ahead when read (I-Peek) — so any cursor may be declared
                                        to answer it; it says, where the cursor is typed, that
                                        reading it runs the source one item early.  A type with
                                        `operator next` keeps no attributes.
  (I-Text)     for c in t { body }      binds c : character to each Unicode CODEPOINT of t, left
                                        to right — one iteration PER CODEPOINT, NOT per grapheme
                                        cluster.  The cursor is a BYTE position advanced by the
                                        codepoint's UTF-8 width (1–4), so `c#index` is that
                                        codepoint's starting byte offset in t and `c#after = c#index
                                        + width`.  Over a slice `t[a..b]`, `c#index` and `c#after`
                                        are the byte offsets in `t` (`t[c#index..c#after] == "{c}"`),
                                        matching `v[a..b]` under (I-Index).
  (I-After)    x#after is the position after the item last taken: a text loop variable's
                                        and a text cursor's byte offset, and a File's position
                                        the next read or write lands at.  `#next` names no
                                        position on any value: it is refused, naming `#after`,
                                        and on a cursor it is the step (I-Cursor).
```

**In words.** A range `a..b` yields the half-open integer sequence (never includes `b`); an
empty range (`a ≥ b`) runs the body zero times. `a..=b` is the same sequence with `b` included,
and empty when `a > b`.  `a..` counts up until the body breaks out, as Rust's `for i in 0..`
does.  A `null` bound yields nothing (`I-RangeNull`) rather than following the order: under
`(E-NullArg)` `null` sorts below every value and `null + 1` stays `null`, so a null start would
neither advance nor reach its end.

> **Why the inclusive form states WHERE it stops, and not only what it yields.** Until
> 2026-09-13 it had no rule at all, and its implementation ended the loop with the same
> overshoot compare the half-open form uses — a test on the value about to be yielded. That
> cannot end a range whose end is the type's maximum: the step past `b` overflows to the null
> sentinel (`i64::MIN` for `integer`), and `till < null` is false under the plain order. So
> `for i in (m - 2)..=m` with `m = i64::MAX` did not terminate on either backend — it RESTARTED
> (the null-init counter reads the sentinel as "not started yet" and re-seeds at the start), and
> after @PLN157 § V-ab removed that null test it ran on forever with `i = null` instead
> (loft#1525). Deciding the stop on the value just YIELDED removes the need for `b + 1` to exist,
> which is why the rule says it. The half-open form is unaffected — its test fires before the
> step — and so is any inclusive range whose end is below the maximum. Pinned by
> `loft-suite/attic/scripts/1525-an-inclusive-range-stops-on-the-value-it-yielded.loft`. Text iterates by **Unicode codepoint** — each
`c` is a `character` (a scalar value), and a combining sequence is **multiple** iterations, NOT
one: `for c in "e" + U+0301 + "X"` runs **three** times with `c#index = 0, 1, 3` (the combining
accent is its own codepoint at byte 1, 2 bytes wide), because loft iterates **codepoints, not
grapheme clusters**. This is the load-bearing text choice — it is what both backends must agree
on (a grapheme-cluster walk in either one would be a divergence). The cursor is a byte position
that jumps by each codepoint's UTF-8 width (a 4-byte emoji advances by 4), so `c#index`/`c#after`
expose byte offsets and the offset sequence is not `0,1,2,…` for non-ASCII text. Same cursor
shape as a vector, differing only in `elem` (decode one codepoint) and the stride (its width).

**The source is evaluated ONCE.** `it := ⟨0, src⟩` — the `for` evaluates `src` before the
first round and never again; only the cursor is re-read.  That holds for every spelling of the
source: a text source (a call, a literal, an expression, and a PLACE — a variable or a field
path) is bound to a hidden local in the walk's prelude (`Parser::iterator`, cited
`@FR-I-Text`), and a range's bounds that are not literals are bound the same way
(`parse_in_range_body`, cited `@FR-I-Range`), so `a` and `b` in `(I-Range)` are the values they
had when the loop started.  A body that writes a place the source read therefore changes the
place and not the loop: `m = 3; for i in 0..m { m = 10 }` runs three rounds, `for c in s { s =
"zz" }` walks every character `s` held, and `for i in 0..=f()` calls `f` once.  Such a write is
reported (`loop-source-written`, a warning: a loop written to follow a moving end computes
something else), because the program that wrote it expected otherwise — a loop whose end moves
is a `while`.  The warning reads the write's TARGET against the places the source read: the
place itself, or a place holding it (`st` holds `st.n`); a write into the place (`w[0] = …`
under `len(w)`), a sibling field, and a write through a callee are not reported, and the loop's
answer is the rule's in all of them.  A COLLECTION source is evaluated once in the same sense:
a body, or a function it calls, that replaces the collection leaves the walk on the one it
started with (I-Replace); what is re-read is the collection's CONTENTS, as each kind's rule
under *Writes while a walk runs* says.  Pinned by `loft-suite/attic/scripts/iter-text-source-once.loft` and
`loft-suite/attic/scripts/1619-a-loop-reads-its-bounds-and-its-text-once.loft`.

> **Combinators are vector methods, not text methods.** `t.map(…)` / `t.filter(…)` are **not**
> valid — `.map`/`.filter`/`.reduce` (`I-Map`/`I-Filter`/`I-Reduce`) dispatch on a vector, a
> keyed collection or a cursor, and text is `Unknown field text.map`. Text participates in the combinator
> world only as a **comprehension source**: `[for c in t { f(c) }]` builds a `vector<…>` of
> per-codepoint results (this IS how you "map over text"). So text is a first-class `for` /
> comprehension source but never a `.method` combinator receiver.

### Combinators desugar to a comprehension over the same loop

```
  (I-Map)      cur.map(f)         ≡  gen { for x in cur { yield f(x) } }      cur a cursor (iterator<T>)
               src.map(f)         ≡  [ for y in (src as cursor).map(f) { y } ]     src a vector or a keyed collection
  (I-Filter)   cur.filter(p)      ≡  gen { for x in cur { if p(x) { yield x } } }   (keeps x where p(x))
               src.filter(p)      ≡  [ for y in (src as cursor).filter(p) { y } ]
  (I-Reduce)   src.reduce(a, g)   ≡  { acc := a ; for x in src { acc := g(acc, x) } ; acc }
  (I-Comp)     [ for x in src { e } ]
                 ≡  out := alloc(vector) ;                    (a FRESH store, heap.md H-Alloc)
                    for x in src { append(out, e) } ;         (per element, heap.md H-NewRec)
                    out
```

**In words.** The combinators are not primitive — each is the same left-to-right `for` loop.
`map` and `filter` give back the KIND they were given (@C212).  Over a cursor the loop
is a generator (`gen { … }` above: the standard library's `map` and `filter` on `iterator<T>`),
so the answer is a cursor: `f` runs for an item when a step takes it, and never for an item no
step reaches.  Over a vector or a keyed collection the answer is that cursor COLLECTED
(`I-Comp`): a **fresh** result vector, built where the result is stored.  A vector slice
(`v[1..3]`) is a vector here.  `reduce` folds a running accumulator over either kind and
yields it (not a vector).

**A chain is one walk.**  Where a stage's vector is walked at once by the next stage, by a
`for`, by a comprehension or by a `reduce` — `for x in v.filter(p).map(f)`,
`v.filter(p).map(f).reduce(a, g)`, `w = map(filter(v, p), f)` — the walk takes the stage's
cursor and the vector between is never built: each item passes every stage before the next is
read, and a `for` that is left stops the stages with it.  A stage the program stores
(`s = filter(v, p);`), hands to a function, walks in reverse (`rev(…)`) or walks in a format
loop is collected there, whole.  A `for` over a chain is a walk over a cursor, so its loop
variable has `#count` and `#first` and no `#index`, `#last` or `#remove`
(`(I-Index)`, `(I-LoopWord)`).

**A combinator never changes its source.**  The callback is handed what the cursor yields —
the item, a copy of a record (`(G-Own)`, [coroutines.md](coroutines.md)) — and the result is a
new store ([heap.md](heap.md) `H-Alloc`), so `xs.map(f)` never mutates `xs`.  A write through
the callback's parameter would land in that copy and be lost, so a callback NAMED at the call
— a function, declared above or below, or a lambda — that writes through its record or
collection parameter, itself or in a function it calls, is refused there, naming the
parameter.  A changed record is built from a copy (`c = r; c.n = 9; c`); the elements of a
collection are changed in a `for` loop.  A callback held in a variable names no function at
the call: it runs, and its write is to its own copy.  Because they all lower to `I-For`, they inherit its
**deterministic order**: `map` preserves order, `filter` preserves relative order, `reduce`
folds left. The lambda `f`/`p`/`g` is an ordinary closure ([capabilities.md](capabilities.md)
gates its body when sandboxed). A combinator on a LITERAL receiver (`[1,2,3].map(f)`) is the
same rule — the literal is a fresh source value (`#501` fixed the parser so the literal is a
self-contained receiver, not a reuse of the assignment target).

### Empty and null sources

```
  (I-Empty)    for x in src { body }   runs body ZERO times when len(src) = 0.
  (I-NullSrc)  for x in nullref { body }   runs body ZERO times (a null source is empty,
                                           consistent with heap.md H-ReadNull — no halt).
```

**In words.** An empty vector, an empty range, or a **null** source all iterate zero times and
fall through — never a fault. A null source is treated as empty (the same null-continue
discipline as a read through `nullref`).

**`nullref` is a RUNTIME null of a NON-nullable type, and the distinction is the whole content
of this rule.** A collection field never filled, or a call whose declared `vector<τ>` return
answers null, is a `nullref`: it iterates zero times with no guard and no fault (measured, both
sources). A source whose TYPE is `τ?` is a different question and is REFUSED — `for x in v` with
`v: vector<integer>?` does not compile, because [types.md](types.md) `(N-Coal)`/`(N-Default)`
admit no implicit unwrap and a `for` is not an exception to that. The discharge is one character
and gives exactly this rule's answer: `for x in v?` and `for x in v ?? []` each run zero times.

Until 2026-09-07 this paragraph ended *"so a `for` over a possibly-null collection is safe
without a guard"*, which reads as a promise about the `?` spelling — the one spelling the rule
does not cover and the compiler refuses. The formal line was right and its gloss reached one
case past it (QUALITY-history.md B8i).

---

## Deviations

**OPEN: 0.**  The record of the closed entries is in the companion
[iteration-history.md](iteration-history.md).

## Conformance

- **Order + length (`I-For` / `I-Map`)** — `[1,2,3,4,5,6].map(|x| x*2)` is `[2,4,6,8,10,12]` in
  that order, length 6, on both backends; `filter(|x| x%2==0)` is `[2,4,6]`, relative order kept.
  A `for` directly over either reads an item that is a tuple as a value, whatever it holds:
  `loft-suite/rules/iteration/I-Filter/3688-a-walk-over-a-filter-or-map-of-tuples-reads-each-item.loft`.
- **Left fold (`I-Reduce`)** — `[1,2,3,4].reduce(0, |a,x| a+x)` is `10`; a non-commutative `g`
  (e.g. subtraction) exposes the fold direction and must match.
- **Text codepoints + byte cursor (`I-Text`)** — `for c in "1😊8"` visits 3 codepoints whose
  `c#index` values are `0, 1, 5` (the emoji is 4 bytes), not `0,1,2`. And the codepoint-vs-grapheme
  case: `for c in "e" + U+0301 + "X"` visits **3** codepoints (`c#index = 0, 1, 3`), not 2
  graphemes — proven identical on both backends. `t.map(…)` is a static error (`Unknown field
  text.map`); `[for c in t { … }]` is how you map over text.
- **An inclusive range to the maximum (`I-RangeIncl`)** — `for i in (m-2)..=m` with `m` the
  `integer` maximum runs three rounds and stops, on both backends, whether the loop runs as
  written or a native rewrite replaces it: the slice fill, the push fill, the push window and
  the comprehension answer the same elements and leave no `m + 1` behind.  Guards
  `loft-suite/attic/scripts/1525-an-inclusive-range-stops-on-the-value-it-yielded.loft` (the loop) and
  `loft-suite/rules/iteration/I-RangeIncl/an-inclusive-fast-path-never-forms-the-end-plus-one.loft` (the rewrites).
- **Empty/null (`I-Empty` / `I-NullSrc`)** — `for x in [] { … }` and a `for` over a null
  collection both run the body zero times and continue.
- **Fresh result (`I-Comp`)** — `ys = xs.map(f)` leaves `xs` unchanged (a new store, `H-Alloc`).
- **The destination is a legal source (`I-Comp`)** — `a = [for i in 0..a.len() { a[i]*2 }]`
  reads what `a` held when the statement began, never the result being built, whichever part
  does the reading (source, range bound, `if` guard, body) and however many times the
  statement is executed. The cell to run is a comprehension whose source is a FOREIGN vector
  and whose BODY reads the destination: it keeps the right length while every value is wrong,
  so a length- or emptiness-only check passes on it. **Run it for all three destination
  kinds** — a local, a struct field, and `+=` — because one mechanism serves them and they
  broke together; and run each inside a surrounding LOOP, since a buffer reused across
  executions of the same site fails only on the second one. A LITERAL is the same build without the loop and is held to the same
  sentence: `v = [v[1], v[0]]` reverses, `v += [len(v), len(v)]` appends the length twice, on a
  local, a parameter and a struct field alike (D-iter-4).
- **A comprehension and its combinator agree** — `xs = xs.map(f)` and
  `xs = [for x in xs { f(x) }]` answer the same thing, on the same destination kinds. The
  combinators were correct while the comprehension was not, for every cell above, so this
  pairing is the cheapest oracle the doc has for this rule.

Any program where the interpreter and `--native` disagree on an iteration's order, length,
element values, or the source's immutability is the definitional error this doc names.
