<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/binding.md — reference types & `&` (strict)

**Catalogue:** @F21 (references `&T`). Roadmap: @PLN87.

> **Rules then deviations** (see [README](README.md)). The governing rule: **`&` is a
> TYPE ANNOTATION, not an operator.** `&τ` is a *reference type* (a live link to a
> τ-lvalue); the `&` belongs to the **variable's type**, fixed at its binding — it is
> not something the expression grammar applies per use. The @PLN87 ladder (built in the
> `loft2` worktree, branch `tuxedo-work2`) **realises this model** and landed via PR#436
> (merged into this branch); D-bind-7, its last residual, was fixed that cycle. The open count
> is the one § Deviations states — `B-Ref-Reshape` (2026-08-05) declines a container disturbance
> under a live `&`, and all three of its disturbances are enforced. This doc's SECOND axis,
> `const` (@PLN40, shipped), completes the binding table alongside `&`/copy/view — its
> deviation list is now **closed (D-const: 0 open)**; D-const-1 (enum-variant enforcement
> scope) was fixed via @PLN102 K1 (see § Deviations), unrelated to the `&`-ladder.
>
> The model here is now also the one in [OWNERSHIP_MODEL.md § The law](../OWNERSHIP_MODEL.md) —
> @PLN87 rewrote it to the bind-site-link framing (the old "`&` = reassignment write-back"
> framing is gone). Design home: [OWNERSHIP_MODEL.md](../OWNERSHIP_MODEL.md),
> [DESIGN_DECISIONS.md @C77](../DESIGN_DECISIONS.md).
> This doc is the **binding surface**; the `deps`/borrow *checker* (lifetimes) stays in
> the deferred `ownership.md`.

## Notation

- **lvalue** — an assignable location: a variable `x`, a struct field `s.x`, a vector
  element `v[i]`.
- **`&τ`** — the **reference type**: the type of a variable that is a live link to a
  τ-lvalue (read- **and** write-through). A type constructor, like `vector<τ>`.
- **alias** — a binding that SHARES the source (field/element mutation writes through).
  A plain bind is NOT an alias (it copies, `B-Copy`); you get one with `&` (`d = &v`,
  `B-Ref-Alias`), or for free when reading a struct-typed projection (`B-View`).
- **binding-const** / **value-const** — the two `const` positions (@PLN40): `const`
  before the NAME freezes the *slot* (no re-bind, contents stay mutable); `const` before
  the TYPE freezes the *value* (no through-write; a field or a local is still rebound whole,
  a parameter is never assigned, `F-ParamNoAssign`). See
  `Const-Bind` / `Const-Value` below — orthogonal to `&`/alias, not a replacement for it.

---

## Rules

### `&τ` is a type; `&` is its annotation (NOT an operator)

```
  (B-RefType)        `&τ` is a TYPE — a live link to a τ-lvalue.  It is part of the
                     type system (a type constructor), written with a leading `&`.
                     There is NO `&` operator in the expression grammar.
  (B-RefType-OfVar)  a variable or parameter HAS type `&τ` for its whole lifetime; the
                     reference-ness is a property of the VARIABLE (its type), fixed at
                     the binding — never a per-expression operation.
  (B-Bound)          a variable's type is its value type AND how it is bound, and neither
                     changes during a function.  A name is bound in one of four ways:
                     · its OWN VALUE — a local, and a parameter, loop variable or pattern
                       capture of a value type (a scalar, text, a tuple, a value struct);
                     · SHARED — a parameter, loop variable or pattern capture of a record
                       type (a struct, an enum with fields, a vector, a keyed collection):
                       the name stands for the place it was handed;
                     · a LINK, `&τ` — a `&` parameter, a local `r = &place`: the name
                       stands for the place it names (B-RefType);
                     · `const` — a `const` parameter: what it was handed, read only
                       (Const-Value).
                     So `=` on a name changes its binding only where the binding is a
                     local's own: a link replaces the place it names (B-Ref-Write), and a
                     parameter, a loop variable or a capture is never the target of `=`
                     (calls.md F-ParamNoAssign, iteration.md I-LoopNoAssign, P-CapNoAssign)
                     nor made a link whole (B-Ref-Source).  `⊕=` and a write to a part
                     update what the name stands for, whatever the binding (operators.md
                     Op-Compound).  How a name is bound belongs to the VARIABLE: an
                     operator, a method and an assignment see the value type (operators.md
                     Op-Left).  @C194
  (B-RefType-Return) a function, method, interface method, generic or `fn(…) -> &τ`
                     type may declare its return `&τ`: the call IS the place its body
                     returns, each parameter replaced by its argument — in every
                     position a place can stand (an assignment or compound-assignment
                     target, a field or element chain, a `&` argument, a `&` link's
                     source, a plain bind, a value read).  Every place the body can
                     return (across branches, `match` arms and early `return`s) lives
                     in ONE parameter's lifetime, and names a parameter (never a local,
                     a capture or a fresh value); returning places in two parameters is
                     a compile-time error.  The place is a `&` parameter or a part of a
                     shared one (B-Bound): a parameter of a value type is a copy in the
                     callee's frame and roots no place, and a parameter that is not `&`,
                     a loop variable and a capture are not returned whole (B-Ref-Source,
                     naming the element `v[u#index]` for a loop variable).  A plain bind `x = f(a)` binds as that place
                     binds — a view for a record (B-View, materialised by B-Disturb
                     against the union of containers f's return sites reach) and a copy
                     for a scalar, text or owned-base vector (B-Copy) — while
                     `x = &f(a)` links (B-Ref-Alias, refused on disturbance by
                     B-Ref-Reshape).  A temporary argument (`f(mk())`) answers as the
                     place over that temporary answers (`&f(mk())` is refused; reads and
                     pass-through writes run).  For an out-of-line record type
                     (B-OutOfLine), `f(a)` names the slot itself so a whole write
                     populates an absent field; for a tuple `&(…)`, `f(a)` names the
                     `__tuple<…>` record (tuples.md T-Ref-Rep, T-Ref-El).  The `?` of a
                     writable `-> &τ?` is what the place HOLDS, never whether it exists:
                     every place its body returns holds a `τ?` (a nullable field, a
                     `vector<τ?>` element, a `&τ?` parameter or link, another such call)
                     or is `null`, no place; through it a whole write fills the slot and
                     `= null` empties it, by a call, a link and a function value alike.
                     A place of a `τ` that may be missing (an element by index, a keyed
                     lookup) is returned as `-> &τ`: when it misses it names no place, a
                     read gives null and a write is lost; no `τ?` value is stored into the
                     return, so `(N-Store)` does not ask it.  A `-> const &τ?` may name
                     either, as nothing writes through it and a read cannot tell a missing
                     place from an empty slot (@C182).  A `&τ`
                     return rooted in a value-const parameter requires `const` on the
                     return (`-> const &τ`, Const-Value).  A `fn(…) -> &τ` value
                     records which parameter the returned place lives in, and
                     assignment requires that parameter index to match (ownership.md
                     O-Opaque).  Generators keep `&` refused (coroutines.md
                     G-NoRefParam).
```

**In words.** `&integer` is a *type* — the type of a variable that is a live link to some
integer, the same way `vector<integer>` is the type of a vector. The `&` belongs to the
variable's or return's type and stays there for its whole life; it is never an action you
perform on a value. A `-> &τ` function returns an interior place inside one of its
parameters, and calling it stands for that place everywhere. There is no `&` operator.

### Introducing a reference (at a binding, not by evaluating an expression)

```
  (B-Ref-Intro)      a `&`-annotated binding gives the bound variable type `&τ` LINKED
                     to an lvalue:  fn f(b: &integer)  ·  b = &a  (b : &(typeof a)).
                     It records "b's type is a link to a" — it does NOT evaluate `a`
                     into a fresh value.
  (B-Ref-Lvalue)     the linked source is an lvalue (variable / field / element, or a
                     `-> &τ` call, B-RefType-Return).  An lvalue asserted present
                     (`x = &v[i]!`, N-Present) is one: the bind links the lvalue, then
                     halts where it is absent, and the rest of the block reads `x`
                     present, as after a guard (N-Guard).  What lies below one
                     (`x = &v[i]!.f`) is an lvalue too: the check runs at the bind.
  (B-Ref-Source)     a link is made of a local, of a part, or of a link — never of a
                     parameter that is not `&`, a loop variable or a pattern capture,
                     whole: not by a bind (`l = &p`, `l: &τ = p`), an argument to a `&`
                     parameter (`set(p)`, a function value's included), a receiver
                     `self: &τ` (`p.reset()`) or a `-> &τ` exit (`{ p }`).  A link is the
                     name that replaces what it names, and these three are never replaced
                     (calls.md F-ParamNoAssign, iteration.md I-LoopNoAssign,
                     P-CapNoAssign).  So only a link that can replace is refused: a
                     `&const τ` parameter or exit takes any of them, a `const` parameter
                     is refused by its own rule (Const-Value), and a `&` into a
                     `reference<τ>` field stores the record, which is no link of the
                     binder (B-Ref-StoredRef).  A part of one (`&p.inner`, `&u.inner`) is
                     a place of its own and links.  The program declares the parameter
                     `&τ`, links the element itself (`&v[u#index]`), or links a copy with
                     a name of its own (@C194; it supersedes @C188's copy at the hand-off).
  (B-Ref-AnnotationOnly)  ⚑ VITAL.  `&` occurs ONLY as a reference-type annotation — in a
                     type (`&τ`, including a parameter or `-> &τ` return signature) or at
                     the bind site that gives a variable that type.  A
                     unary `&` in ANY other position is a PARSE ERROR: an operand
                     (`x + &y`, and `1 + &y` — the position does not matter), a collection
                     element (`[&a]`), a call/format argument (`f(&a)` passes a value, not
                     a `&`-prefixed expression), a condition (`if &a > 0`), a bare
                     statement (`&a;`), a `return &a;` (even inside a `-> &τ` function,
                     whose body writes the plain place), a COMPOUND-assignment right-hand
                     side (`b += &a` — it mutates `b`, it does not give `b` a reference
                     type, so there is no binding to annotate), an assignment TARGET
                     (`&x = 3`).  There is NO `&` operator; permitting `&` as a
                     value-level prefix is precisely what lets the reference leak into
                     contexts that then mis-elaborate.
  (B-Ref-StoredRef)  the ONE position outside a `&τ` binding where a prefix `&` is legal
                     is a store into a field whose declared type is `reference<τ>` — in a
                     struct literal, `Linked { link: &pool[i] }`, or by assignment,
                     `n.link = &pool[i]`, which store the same pointer `n.link = pool[i]`
                     does.  That is a DIFFERENT type former from `&τ` — `Type::Reference`
                     with the pointer marker, a stored cross-store pointer, versus
                     `Type::RefVar`, the stack link the rest of this doc is about — and
                     the field's type is what admits the `&`: a `&` into a field of any
                     other type is refused.  Into a field that holds its record INLINE (a
                     field declared with the record type itself), an element or a tuple
                     member, it is refused as having nothing to bind, never read as a
                     copy (B-Ref-Reshape); into a scalar or text field it is still
                     B-Ref-AnnotationOnly's parse error.
  (B-Ref-NotTarget)  (instance of B-Ref-AnnotationOnly) `&x = 3` is an error — a type
                     annotation lives at a binding, not on an lvalue being written.
```

**In words.** You make a reference by writing `&` at a binding — `b = &a`, or a
`&integer` parameter — which gives `b` a link to `a`; it does *not* read a value out of
`a`. Because `&` is a type annotation and not an operator, it is allowed *only* there:
writing `&` anywhere else (`1 + &a`, `[&a]`, `f(&a)`, `&x = 3`, …) is a parse error. The
single other place the token is legal is a field declared `reference<τ>`, where it is a
different type former doing a different job (`B-Ref-StoredRef`).

### Using a `&τ` variable — the link is carried by the type

```
  (B-Ref-Read)    reading a `&τ` variable yields the source's CURRENT value (live):
                      a = 3; b = &a; a = 5;  b == 5
  (B-Ref-Write)   writing a `&τ` variable writes the SOURCE — the NORTH STAR:
                      a = 3; b = &a; b = 4;  a == 4
                  At a HEAP τ the write REPLACES the source's contents; it does not
                  re-point the link, and the value it displaces is released:
                      c = "a"; pc = &c; pc = "z";        c == "z"
                      d = S{n:1}; pd = &d; pd = S{n:2};  d.n == 2, the first record freed
                      e = [1]; pe = &e; pe = [2, 2];     len(e) == 2, in e's OWN store
                  That is this rule read at τ = a heap value rather than a second rule,
                  and it is what the `&τ` PARAMETER write-back has always done
                  ([calls.md](calls.md) F-ParamRef).  It went unstated long enough for the
                  LOCAL bind to answer three different ways — a silent copy for a text, a
                  re-point for a vector, an orphaned record for a struct (loft#1371).
  (B-Ref-Uniform) a `&τ` variable is used EXACTLY like a τ variable — read, write,
                  field/element mutate — and every operation goes through the link via
                  the EXISTING mutation code.  The TYPE carries the linkage; no
                  operation is special-cased and the mutation code is unchanged.
                  Every τ that (B-Ref-Intro) admits a `&τ` for is a τ this rule covers, so it
                  has no exception by type: a keyed collection parameter appends through its
                  link (loft#1445), and a nullable slot is linked and written as its dense twin
                  is (loft#1372).
```

**In words.** A linked variable is a window onto its source: read it and you see the
source's current value; write it and the source changes (`a=3; b=&a; b=4` leaves
`a==4`). You use it like any normal variable — the link is invisible at the use site
because it lives in the type. (In the type system, this read-through is the conversion
rule `C-Ref` in [types.md](types.md): a `&τ` is accepted wherever a `τ` is.)

### `&` vs the default — a plain bind COPIES; `&` links

```
  (B-Copy)        a PLAIN bind COPIES the source — a scalar (`d = a`), a heap WHOLE-VALUE
                  (`d = v`, `d = self.data`, a struct-enum `c = e`) AND a PROJECTION
                  (`c = o.inner`, `e = v[i]`, `e = v[i]?`, `e = h[k]`, `a = vv[0]`,
                  `c = o.inner.deep`, a place return `e = first(s)`, an arm of a value
                  branch, a tuple local's member `h = t.0` and a path through it
                  `c = t.0.v`, a destructured member `(d, x) = t` — a member is a place
                  inside its tuple as a field is inside its record, loft#2880): the binding
                  holds the source's value AT THE BIND.  Nothing
                  written after it — through the binding, or into the source place by any
                  route — is seen by the other side.  This is [heap.md](heap.md) H-Copy
                  (`fv = e.items; fv[0]=99` leaves `e.items[0]`; `c = o.i; c.v = 9` leaves
                  `o.i.v`).  The compiler keeps a projection a view where the copy cannot be
                  observed (B-View); that changes no answer (@C181).  A struct-enum value is a heap RECORD exactly as
                  a struct is — `Type::heap_def_nr` names both — and a `(C-Var)` widening
                  `c: E = s` from a variant is a copy like any other.  A record UPDATE
                  `S { f: e, ..b }` is this bind followed by the writes `d.f = e`: a copy
                  whatever shape `b` has (a view of a place is held, then copied).  A
                  variant literal `V { …, ..b }` takes `b` only when its static type IS
                  `V`, so the copy carries the tag and no runtime check is made; a `b`
                  typed as V's enum is refused.  A whole struct-enum is copied by naming
                  the enum, `E { ..b }` with `b` an `E` or one of its variants: the copy
                  carries whichever tag `b` holds, and names no fields (loft#2728) — so
                  every record type spells its whole-value copy `T { ..b }`.  For a type that
                  owns a droppable without `OpCopy`, such a bind is a compile-time error on
                  its own line, whatever follows it ([heap.md](heap.md) H-Copy-Refuse); with
                  `OpCopy` it takes a second lease (H-Copy-Lease).
                  The nullability of the bound value changes nothing: a nullable bind copies
                  like its dense twin (loft#1319), and the `&` of (B-Ref-Alias) makes either a
                  link.  NOT binds, so not reached: a loop variable (iteration.md I-Item), a
                  pattern capture (P-Cap-View), a parameter (calls.md F-ParamHeap) and a
                  closure's capture (closures.md L-CapHeap — it shares the store the LOCAL
                  names, which after a plain bind is the local's copy).  A tuple literal copies every
                  heap member the same way (T-Cons, loft#1674).
                  A copy of an ABSENT value is absent: (L-Null) keeps the sentinel in the same
                  bytes, so the copy carries it — a materialised `value struct` view keeps its
                  absence (loft#1472) — and (H-Copy) is the store side of the same bind: a local
                  bound from a vector constant copies it into a store of its own (loft#1686).
  (B-Ref-Alias)   the `&τ` annotation makes ANY binding — scalar OR heap — a live LINK
                  to the source instead of a copy.  `d = &v` / `d = &self.data` ALIAS the
                  vector: `d[i] = x` (and `d += …`) write THROUGH to the source, which is
                  NON-OWNING (the source frees the store).  `&` is how you OPT INTO
                  aliasing; without it a heap bind copies.  This is B-Ref-Write for a
                  vector lvalue.
                  A `&` projection is a LINK: it never becomes a copy — a disturbance of its
                  container is (B-Ref-Reshape)'s refusal instead — and the link and the copy are
                  the two answers a binding has, decided by the spelling alone (loft#201).
                  `&` cannot be spelled on a `!`-discharged element (`x[i]!`), on a `??` chain
                  or inside a `match` arm; there the copy is changed and written back
                  (`e = v[i]!; e.a = 5; v[i] = e`).
  (B-Ref-Repoint) `p = &q` on a variable that IS a `&τ` link RE-POINTS the link to `q`:
                  the link's own slot takes the new cell, the old source is neither
                  written nor released (a link owns nothing, B-Ref-Alias), and reads
                  and writes through `p` reach `q` from then on.  The `&` on the right
                  is what tells a re-point from B-Ref-Write's write-through:
                      a = S{n:2}; b = S{n:3}; p = &a; p = &b; p.n = 9;  a.n == 2, b.n == 9
                      c = "ab"; d = "cde"; pc = &c; pc = &d;           len(c) == 2, len(pc) == 3
                  Every τ alike — scalar, text, vector, record — and both backends.
                  A TEXT link also has a KIND, the kind of place it names: a text
                  VARIABLE (a frame slot) or a text FIELD or ELEMENT (a slot in a
                  store, `t = &o.s`, `t = &v[i]`).  The kind is part of the link's type,
                  so a re-point keeps it: binding one link to both kinds is a COMPILE
                  ERROR (`text-link-kind`), whichever order the binds come in and
                  across the arms of an `if`; a second link reaches the other place.
                      c = "ab"; o = O{s:"cd"}; t = &c; t = &o.s;       refused
                      t = &o.s; t = &o2.s;                             re-points
                  A RECORD link has a kind as well: a record VARIABLE, a field or a
                  vector element, and an element of a keyed collection are different
                  places to it, so a re-point between two of them is refused (the
                  keyed element `record-link-kind`, the rest as a retype; @C186).
  (B-View)        an OPTIMISATION of (B-Copy), not a meaning: a plain PROJECTION bind is
                  compiled as a VIEW of the place — no store, no copy — exactly where the copy
                  cannot be observed.  It can be observed, and the bind takes its copy, when
                  while the binding is in use
                    - something writes THROUGH it (a field or element write rooted at it, a
                      callee that writes that parameter, a `&` argument, a call through a
                      function value, a native, a closure that writes it as its capture —
                      what the walk cannot see into counts as a write);
                    - the place it names, or a place inside it, is WRITTEN by another route
                      (a field set, a record copied in, in this frame or by a callee);
                    - a closure that may outlive it captured it (closures.md L-CapOne): the
                      closure keeps the copy, and shares nothing with the place;
                    - something TELLS it from the place with nothing written, here or in a
                      function that is handed a value it may reach: `&a == &b`, which finds
                      two records; a file operation, since the position a file is read
                      from is the copy's own ((H-Handle-Copy)); a native that is given the
                      record itself (`tells_copy`); or
                    - its container is DISTURBED (B-Disturb).
                  A call counts as one the walk cannot see into only where the function called,
                  or one below it, runs a function value or a generator, or where neither its
                  body nor its header is at hand (`unseen_code`).  A native of the standard library is
                  seen into, but for those that run a function by its number (`parallel_*`).  One that keeps a function
                  value, or hands it on, writes nothing by that: the call that runs it does.  A
                  function that runs a parameter of its own counts, also where each caller names
                  the function it hands over: what that one writes is not looked up.
                  What a function is HANDED is judged finer: a place that goes only to a function
                  the call gives it, written out at the call, is written where that one writes
                  its parameter (`walk(s.list, |x| { n += [x.k] })` writes nothing of `s`); a
                  place that goes to any other function value counts as written.
                  A drop hook that runs a function value (`(H-Drop)`) is such code too: where the
                  block that binds its value ends, where a new value takes its place, and in the
                  function called.  A parameter that a closure made in the function captured,
                  and writes, counts as written by the call.
                  Every other projection bind stays a view: one only READ, whose source nothing
                  writes while it is live, costs nothing (heap.md H-View).  The decision is the
                  scope pass's view walk (`scopes::view_walk`); `LOFT_NO_COPY_RULE=1` keeps the
                  view for the two write events and is the falsifier of every guard of this rule.
                  A `?`-DISCHARGED element read (`e = v[i]?`) binds the PRESENT element on the
                  same terms, and an ABSENT one discharges to the type's DEFAULT RECORD, built in
                  a per-site buffer of this frame's (LOFT.md § `?`, `points[i]?` ⇒ `Point{}`):
                  there is nothing of the container on that arm, so the buffer is what the
                  binding holds, and no copy is taken.
                  A member that owns a droppable without `OpCopy` cannot be copied, so a bind of
                  one that the copy can be observed in is an error at its line ([heap.md](heap.md)
                  H-View-Drop, H-Copy-Refuse); `&` is the spelling that keeps the member where
                  it is.  A GENERATOR HANDLE read out of a member (`h = t.g`, `h = tasks[i]`)
                  names the member's frame, and the member releases it
                  ([coroutines.md](coroutines.md) G-Hold).
  (B-View-Base)   a projection off a BORROWED base — a loop variable, a view, a `&` binding, a
                  parameter — binds as any projection does: (B-Copy) is its meaning and
                  (B-View) its optimisation, at every element type.  `for b in bv { c = b.vecf;
                  c[0] = 9 }` leaves `bv`; `c = &b.vecf` is the spelling that writes through.
  (B-View-Depth)  a vector INDEX read (`a = vv[0]`) and a NESTED field read (`c = o.inner.v`)
                  are projections, so they bind as (B-View-Base) says, whatever the element type
                  and the collection kind.  A TUPLE element is not reached: a tuple is a value
                  (tuples.md `(T-Cons)`), its whole read is the tuple of its member reads, and
                  `t = v[i]` copies as `t = k.p` does — while `v[i].k` is a place.
  (B-Disturb)     five events END the place a reference names, and they are the same
                  five for every rule below: REMOVING from the container (`v.remove(i)`
                  renumbers every later position — collections.md Col-Remove),
                  GROWING it (an append, an insert or a keyed add: a container that
                  outgrows its allocation is copied into a larger record and every
                  element moves — its own bytes, inline fields with them; a place a
                  further element read reaches lies in a collection an element holds,
                  a record of its own that stays, layout.md L-Ref, so a growth ends the
                  places one element read below the container and none deeper, @C189),
                  RE-KEYING an element (writing a key field: the record
                  moves, or becomes reachable by no key), REASSIGNING the container
                  itself (`bx = T{…}` leaves the place with nothing to point at), and
                  OVERWRITING a record that holds the place (`o.inner = other`,
                  `v[0] = r`, `t.left = T{…}`, a `sort` writing each element): the new
                  value is copied INTO the place, and what the OLD value owned — its
                  vectors, its children, their elements — is released.
                  The overwritten place itself does not end: a `&` link OF it
                  (`c = &o.inner`, `e = &v[0]`) names the slot and reads the new value,
                  while a plain binding of it keeps the value it was bound to (B-Copy).  The
                  places INSIDE what it owned end, at any depth (`x = &o.inner.v[0]`,
                  `g = &t.left.left`); a place stored in the record's own bytes (`i =
                  &o.inner.a`, an in-line field) is not released and reads the new value as
                  the overwritten place does (@C185); a binding of a SIBLING field is
                  untouched.  A place inside an enum VARIANT's payload (`inner` of `match e {
                  Wrap { inner } => … }`) is in the record's own bytes only while the record
                  holds that variant: whether the new value holds the same one is a run-time
                  fact, so an overwrite of the enum ENDS it, as a reassignment does, and a
                  binding of it keeps the value it was bound to.
                  A whole write through a `&` parameter is this event at the place
                  the parameter links, in the caller as in the callee.  A
                  COLLECTION field given a new value (`sc.els = [x]`, `w.a = f()`) is the
                  same event on the field: a link OF the field (`c = &sc.els`) reads the new
                  one, a link into its elements ends.  The literal and the call spelling answer alike: `w.a = f()`
                  leaves the old elements freed, so a view into them cannot survive one
                  spelling and not the other.
                  FILLING an absent member or field (`if t.1 == null { t.1 = v }`, the
                  write-back of `t.1 += [x]`) overwrites nothing: the old value owned
                  nothing, so no place ends (`scopes::view_walk::absent_member_fills`).
                  ANY growth disturbs, not only one that provably crosses the capacity:
                  whether it reallocates is an allocator fact the author cannot see, and
                  a rule that answered differently on either side of it would give one
                  program two meanings (measured — `d: S = v[0]` read `1` after two
                  appends and `4294967296` after two hundred, loft#1373).
                  And an event disturbs WHEREVER IT HAPPENS — in this frame, or in
                  anything the frame CALLS, at any depth.  B-Ref-Reshape states this for
                  the refusal and B-View inherits it for the copy: the same
                  `e = sc.els[0]?; grow(sc); e.a` that answers `3` with the append written
                  inline read `4294967401` with it one frame down, on both backends, until
                  @PLN164 C3 gave the walk the callee's half of the question.  Which side
                  of a call a statement sits on is not one of the five events.
                  Nor is the spelling of the place: an event made THROUGH a view or a link
                  is the event on the place that view names.  With `w = t.left`, the write
                  `w.left = null` releases `t.left.left`, and ends a view `n = t.left.left`
                  exactly as `t.left.left = null` does.
                  A REMOVAL or a GROWTH does not end a link to an element, or a walk's
                  loop variable, where the compiler FOLLOWS the move: the place names its
                  element after it (B-Ref-Reshape says which moves a link follows,
                  iteration.md I-Position and I-Item which a walk follows; @C190, @C191,
                  @C193), and where the removal takes that element itself it names a copy
                  kept of it, whose changes land nowhere.  The events that end such a place
                  are the others: a re-key or a reorder, a replacement of the container, an
                  overwrite of the element, and a removal or a growth the compiler does not
                  follow.
  (B-Ref-Reshape) DISTURBING a container while a `&` reference into it is still LIVE is
                  a COMPILE-TIME ERROR.  These are the shapes where B-Ref-Alias could
                  not hold, and declining them is what makes B-Ref-Alias unconditional
                  with no runtime machinery.  Taking a `&` is the author's OWNERSHIP
                  DECISION, and this is its consequence: loft will not quietly downgrade
                  the reference to a copy, so where it cannot honour the write it
                  declines the program (@C79, revisited 2026-08-05).  LIVENESS is the
                  condition, not existence — `c = &v[0]; c.n = 1; v.remove(0);` is fine,
                  because the reference is dead at the disturbance.  The disturbance may
                  be in this frame or in anything the frame CALLS (`f(v[i], v)` where
                  `f` removes from its container parameter, at any depth).  A call through
                  a FUNCTION VALUE is the same call: where the value can hold one function
                  (`g = f`, a lambda bound once) that function answers, and a closure
                  disturbs what it CAPTURED as it disturbs a parameter (`g(v[i])` with `g`
                  removing from a captured `v`); where it can hold any (a parameter, a local
                  given two, or one bound anywhere from something that names no function),
                  the call may grow or remove from every argument that reaches a collection
                  or a record field, for a reference the call itself hands it — an element
                  read or a `&` link (@C187).  A function-value PARAMETER holds one of the
                  functions the calls of its function hand it, where the program sees every
                  call (the function is not `pub`, not from an interactive source, never
                  taken as a value) and each hands a named function with nothing captured
                  or forwards a function-value parameter of the caller's own that does;
                  those functions answer (@C187).  A callee's call through a function value is
                  read the same way, for what the callee hands it (@C193).  A walk reads the
                  same value the same way: a
                  reorder through a local holding one function is refused as the call by
                  name is (I-Position), one through a value that may hold any halts.
                  An APPEND in the link's own frame is honoured where the link can be
                  bound again: a link bound by a projection of element and field reads
                  over locals not written since is bound again by the compiler right
                  after the append — which changes no position — and names its element
                  there (`e = &v[1]; v += [x]; e.n = 20` sets the element).  It follows
                  an append made inline by a statement that does not name the link, a
                  loop's appends included; an integer index written after the bind is
                  read from a copy taken at the bind.  A REMOVAL by position made by a
                  statement of its own in the bind's block — or in an arm of an `if`,
                  a block of its own or a loop under it — from the vector the link
                  names an element of, a record field of one at a constant position,
                  or a vector or text field of the element itself, is honoured too:
                  the compiler moves the link's position beside it, and where it
                  takes the link's own element the link names a copy the frame owns
                  of what it named — the element, or the field's record, or that
                  field of a copy of the element — which can be read and changed
                  while its changes land nowhere (C14).  A link whose copy would own
                  a droppable follows a removal only where the compiler sees it lies
                  elsewhere, both positions constants that differ, and keeps the
                  refusal otherwise: the removed element is the author's to release
                  (@FR-H-Drop-Not), and a kept copy would add a release the author
                  never wrote.  An INSERT by
                  position made the same way is honoured likewise: the compiler moves
                  the link's position one up where the insert lay at or before it, and
                  an insert outside the vector, which inserts nothing, moves nothing.
                  Every such move after the bind is followed, two in a row and a loop's
                  every turn alike: the position, and whether the link's element is
                  gone, are one state the compiler writes beside the bind and moves at
                  each move, and once the element is gone the link stays on its copy.
                  The constant positions that let a droppable's link follow are those
                  of the first move made once after the bind.  A GROWTH after a
                  followed move keeps the refusal.  A link bound by a LITERAL KEY follows an add to
                  its keyed collection likewise, bound again once the add is filed,
                  where the add writes a key literal other than the link's; an add
                  under the link's own key replaces its element and stays refused.
                  A GROWTH a callee makes is honoured likewise where the callee, and
                  everything it calls, only appends: a call handed an element and its
                  container calls the callee's by-index form, which takes the
                  element's indices and binds the link in its own frame, and a link
                  open across such a call is bound again after it (@C193); an insert or
                  a removal by position the callee makes as a statement of its own
                  block, or of an arm under it, is followed in that form, as in a
                  frame — a removal of the element itself leaving the callee's link
                  on its kept copy (C14).  A move a callee makes anywhere else, a
                  container it gives a new value, and an index the compiler does not
                  evaluate again stay refused (@C191).
                  A plain LOCAL bind is exempt and keeps compiling — it holds its copy
                  (B-Copy).  A plain PARAMETER is NOT exempt: it aliases the caller's
                  element exactly as a `&` one does (calls.md F-ParamHeap), so the rule
                  keys on the aliasing relation, not on the token.
```

**In words.** A bind copies — a scalar, a whole vector and a field or element alike (`d = v`
and `c = o.inner` both give an independent value).  Writing `&` at the bind turns it into a
live link, so `d = &self.data; d[i] = x` and `c = &o.inner; c.n = 7` write through to the
source (a game can grab a sub-vector or a record and mutate it in place).  The compiler keeps
a projection as a view wherever nothing can tell the difference, so a bind only read costs no
copy (B-View).  The whole boundary — which spellings copy and which link — is pinned in one
place: `loft-suite/rules/layout/L-Null/bind-copies-or-views-the-whole-boundary.loft`.

A plain binding and a link both last as long as the place they name, and the five things that
end a place are the same for both (B-Disturb).  What differs is the answer: a plain binding
already holds its value, so nothing changes for it; a `&` gets an **error**, because the
author asked for a live link, and silently handing back a copy would make that request a lie.

**LIVENESS is not lexical.**  A binding lives as long as its VARIABLE, not as long as the
block the bind was written in: a re-bind of an outer local inside an `if` or a loop body still
names a place that the code after the block can read.  And a LOOP body's own writes and
disturbances precede every use on the NEXT turn, so the back edge is a second event a single
forward reading cannot see.  It is not one for a use AFTER the loop: the exit leaves from the
head without running the body again, so a binding read there is copied only where some path
through the body writes or disturbs its place after binding it.  `a = w.inner` inside
`for … { w = Outer{inner: a}; a = w.inner }` needs both halves.  Pinned by
`loft-suite/rules/binding/B-View/1184-a-view-assigned-back-onto-its-own-source.loft`.

### An out-of-line field — an inline field's values, a child record's bytes

```
  (B-OutOfLine) an out-of-line field (layout.md `L-OutOfLine`) binds as an inline field does.
              A read `h.f` is a view of the child with the host's store attached (B-View).  A
              write `h.f = v` copies v into the host's store: into a present child IN PLACE —
              the child keeps its record, so a `&` link of it reads the new value (a plain
              binding keeps its copy, B-Copy), while what the
              old child owned is released, so a view deeper than the child ends (B-Disturb's
              OVERWRITING event) — and into a fresh record where the field was absent.  The value is read before the old
              content is released, so `h.f = h.f.g` and `h.f = h` are defined.  A write of null
              releases the child all the way down and DISTURBS the field (B-Disturb): a view of
              the child live across a write that may be null is copied out at its bind, and a
              stored `reference<T>` to the child reads null after it (heap.md H-Removed).  A
              child is never shared: one node in two places is a `reference<T>`.
              An `S?` field stored INLINE (the tagged `__nullable<S>` of layout.md
              `L-Null-Tag`) answers the same, so the layout is not observable: a view of its
              payload (`c = h.g`) or deeper (`d = h.g.next`) is a place inside the host, an
              overwrite ends the deeper one and the view of the slot re-reads, and a write that
              may be null copies both out at their bind.  A `&` link to the slot itself
              (`c = &h.g`) names the slot and reads the absence.  Where the payload is a record
              of its own (layout.md `L-Null-Tag`), a null ends it as it ends an out-of-line
              child, so a call handed both the host and that payload, whose callee writes the
              slot null, is refused.
              A `&` link to an out-of-line field (`cur = &h.f`, re-pointed by `cur = &cur.g`)
              names the FIELD: it reads the child the field holds, and a WHOLE write through it
              — `cur = v`, `cur = null`, `cur = cur.g` — is the write `h.f = v` (B-Ref-Write),
              after which the link reads what the field holds now.  On a LIST node (one field
              of its own kind) a whole write from a field path that starts at the link itself
              (`cur = cur.next`, `cur = cur.next.next`) is a compile-time error: it differs
              from the step `cur = &cur.next` by one `&` and drops nothing a reader could see,
              so the removal is spelled `cur#remove` (iteration.md I-Remove, @C192).  On a
              tree the write stays, since it names which child takes the place.  A LOCAL of such a type
              that a link names and re-points into a field, or that a `&` parameter is handed,
              is a field too: it lives as the field of a head record of its own (@C183), so
              `cur = &head; cur = &cur.next` re-points from field to field and writes nothing,
              and `head` reads every write made through `cur`.  A struct-enum on a size cycle
              holds its own type out of line as a struct does, and its local lives in a head
              record where a link that names it is also re-pointed into a variant's child
              (`c = &x; while c is Neg { c = &c.e }`).  A link that never steps keeps the
              local's frame slot and reads the local's own type (B-Ref-Intro): `t = &a` of an
              `a: τ` reads `τ`, as for any other type.  A local that keeps
              its frame slot (a parameter, a local copied whole or captured), and a holder's
              dense field stored in line, with a link bound to it at one `&` bind and to a
              field at another have no one kind of place: a whole write through such a link
              is a compile-time error that names the cure (for the field: declare it `τ?`,
              which holds its record apart), and for a copied or captured local so is the
              bind; a field write through a parameter's link (`cur.k = 1`) is not affected.
              A `&` PARAMETER of a type held out of line names its caller's place the same way:
              handed an out-of-line field (`take_min(t.right)`, or a field link `cur`), a whole
              write through it is that field write, made when the callee makes it — before
              any re-point as after one — and `slot = &slot.left` re-points the parameter to
              the child's field (B-Ref-Repoint) without touching the caller's variable.  The
              call disturbs the field it hands over as a write that may be null does.
```

**In words.** `t.left = Tree { key: 4 }` builds the value and copies it into `t`'s store;
`t.right = t.left` copies again, so the two subtrees are independent; `t.left = null` releases
the subtree.  `l = t.left` is a view: it sees later writes to `t.left`, and is copied out where
`t.left` may become null while `l` is still used.

### `const` — the immutability axis (binding-const vs value-const, @PLN40, shipped)

`&` (above) and `const` are the two orthogonal axes of a binding: `&` opts a binding
*into* write-through aliasing; `const` opts a binding *out of* writes, at one of two
independent positions. The FIELD axis (`const v: T` / `v: const T` on a struct field) is
a struct-attribute property, documented in [LOFT.md § Fields](../LOFT.md) (the
four-quadrant table), not this doc's `&`-binding surface. The PARAM axis (`p: const T`) is
parameter-binding — see [calls.md](calls.md) (parameter binding) and
[LOFT_DECLARATIONS.md § Functions](../LOFT_DECLARATIONS.md) for the const-param prose; today only VALUE-const is
wired for parameters (binding-const params are not yet, see Const-Bind below). Design
source: [../plans/40-const-fields/const-model.md](../plans/40-const-fields/const-model.md).

```
  (Const-Bind)            `const` BEFORE THE NAME is binding-const: the SLOT never
                          re-points.  `const v: T` (field), `const x: T` (local); a
                          binding-const PARAMETER is not yet wired (Phase 1 shipped
                          value-const params + binding-const locals/fields only).
                          `t.v = other` is a compile error ("cannot reassign const
                          field '…' of struct '…' — const fields are
                          write-once-at-construction"); the CONTENTS stay mutable —
                          `t.v += […]` (append) and `t.v[i] = x` (element write) are
                          allowed.  The immutable-binding sibling of B-Copy: B-Copy's
                          copy is independent but still freely re-bindable;
                          Const-Bind additionally forbids re-binding it.
  (Const-Value)           `const` BEFORE THE TYPE is value-const: the VALUE is
                          read-only through this name.  `v: const T` (field),
                          `p: const T` (param), `x: const T` (local).  Every
                          through-write is rejected — a direct mutation
                          ("cannot mutate value-const field '…' of struct '…' — its
                          value is read-only (rebind with '=' to re-point, or drop
                          'const')") and a mutation reached BY DEREFERENCING THROUGH
                          a value-const field, `t.v[i] = …` / `t.r.x = …`
                          ("Cannot modify value-const field '…'; its value is
                          read-only") — but a WHOLE-VALUE rebind `t.v = other` is
                          ALLOWED (it re-points the slot; it does not touch the old
                          value).  A value-const PARAMETER is not the target of `=`
                          at all (calls.md F-ParamNoAssign).  The read-only dual of B-Ref-Alias: where `&` opts
                          a binding INTO write-through aliasing, `const` on the type
                          opts it OUT of every through-write.  "Every" includes a
                          write reached through a NULL DISCHARGE — `h.i?.x = …`
                          binds to `h` exactly as `h.i.x = …` does — because the rule
                          is about the write's ROOT, and a discharge changes what a
                          read ANSWERS, not which binding a write travels to
                          ([operational.md](operational.md) `E-Asgn-Discharge` is the
                          separate question of a discharge that IS the target).
                          While the resolver stopped at the discharge and answered
                          "no binding at all" this went unenforced and a `const`
                          parameter was mutated in silence (loft#1211).
                          "Through this name" includes every VIEW of the value —
                          a loop variable over its elements, an element or field
                          bound to a local, a `&` link — because a view names the
                          same place (`B-View`); a COPY out of it (`B-Copy`, a
                          scalar or `text` read) is the reader's own.  And the value
                          may not be handed to a `&` parameter, whose callee writes
                          it (D-bind-44; the plain-parameter half is D-bind-45).
  (Const-ScalarCollapse)  a by-value SCALAR (`integer` / `float` / `single` /
                          `boolean` / `character`) has no interior distinct from its
                          binding, so it freezes FULLY under EITHER axis:
                          `const n: integer` AND `n: const integer` both reject
                          `t.n = …` AND `t.n += …`.  (`text` is compound here, not
                          scalar — `const body: text` still allows `+=` append.)
  (Const-Compose)         `const v: const T` composes BOTH axes — Const-Bind rejects
                          the rebind, Const-Value rejects every through-write — so
                          the field is FULLY immutable: neither `t.v = other` nor
                          any mutation beneath it is accepted.
  (Const-Foreign)         FOREIGN data — a structure whose bytes loft does not own: a
                          native library's text, record, tuple or vector, a mapped
                          file, a producer's buffer — presents as an ordinary loft
                          type and is VALUE-CONST: its producer's declared type is
                          `const T`, so being read-only is static.  It is traversed
                          and read, whole or in parts, in place and without a copy;
                          a `&` link to a part is a VIEW (B-View), read-only like the
                          value; every write — through the value, a view or a link —
                          is Const-Value's compile-time error, never a runtime check
                          (@C80).  The cure is a copy, which is the reader's own:
                          `c = t.0 + "!"` where `c = &t.0; c += "!"` is refused,
                          `w = v` (B-Copy).  Foreign data is never presented as
                          writable (@C139).
  (Const-ConstructExempt) construction lowers via a SEPARATE path (`Value::Insert`),
                          not the reassignment guard (`validate_write` /
                          `const_write_blocked`), so write-once is SET at
                          construction, not CHECKED there — `T{ v: 1 }` never
                          reaches the reassignment guard regardless of `v`'s
                          const-ness.
  (Const-VirtualReject)   `const virtual(...)` is a compile error: a
                          `virtual`/computed field is already read-only (no storage
                          to freeze), so `const` on it is redundant and rejected
                          rather than silently accepted.
```

**In words.** `const` is orthogonal to `&`: writing `&` at a bind opts INTO write-through
aliasing (`B-Ref-Alias`); writing `const` opts OUT of writes, at one of two positions.
Put `const` before the NAME (`const v: T`) and the *slot* freezes — the field can never be
re-pointed, but if the slot holds a collection or text you can still grow it in place
(`t.v += …`, `t.v[i] = x`); this is the builder shape (a `Mesh.verts`-style accumulator
grown after construction). Put `const` before the TYPE (`v: const T`) and the *value*
freezes instead — you may swap in a whole new value (`t.v = other`), but you can never
reach in and mutate the one that is there, at any depth (`t.v[i]=`, `t.v.x=`, `t.r.x=` are
all rejected). A plain scalar has no "interior" apart from its binding, so the two
positions collapse to the same fully-frozen behaviour for it (`Const-ScalarCollapse`). The
two axes compose (`const v: const T`) into a genuinely immutable field. Construction is
exempt by construction, not by a special case: a struct literal writes through a
different lowering path (`Value::Insert`) that the reassignment guard never sees, so
"write-once" really means "unchecked during construction, checked on every write after."

### Pattern captures (@PLN35, SHIPPED)

> **@PLN35 · SHIPPED.** These two rules were written spec-first, ahead of the code; the code
> landed with phases 1–7 + PC1–PC5 ([matching.md § Rules — PEG patterns](matching.md)) and obeys
> both — verified on both backends: a `[first, ..rest]` capture of a struct element writes
> THROUGH to the subject (`P-Cap-View`), and mutating the captured `rest` leaves the subject
> untouched (`P-Cap-Fresh`). Design:
> [../plans/35-match-peg/FORMAL-DESIGN.md](../plans/35-match-peg/FORMAL-DESIGN.md).

```
  (P-Cap-View)   a SINGLE structural capture that names an INTERIOR place of the subject (a struct
                 field, a struct-typed element) is a VIEW of that place: a capture is not a bind,
                 so (B-Copy) does not reach it, and it aliases WITHOUT `&`, and carries the subject's borrow-dep (`Deps::frame1(subject)`) so both
                 backends agree on free.  A capture of the WHOLE subject at the arm root
                 (`whole: Rect { w, h }`, `other: _`) names the subject's own place and is a view
                 on the same terms: a write through it reaches the subject.
                 A capture answers the value it MATCHED: where the place, or a value that holds
                 it, is given a new value, the capture keeps the old one, and a write through it
                 from there on reaches that kept value only.  A disturbance of the container
                 (B-Disturb) ends the capture in the same way, and there the author is told
                 where a later write through the capture misses the subject
                 (`advice[view-copied]`); a write ahead of the disturbance reaches it, and one in
                 the statement that disturbs is (E-Place)'s.
                 A new value given through the
                 capture (`k ⊕= e`) is the subject's too, and the capture answers it.  A scalar
                 or `text` capture holds
                 its value in the same way; a write to the `text` of an enum's payload reaches
                 the subject until the place has a new value.
  (P-CapNoAssign) a pattern capture — of every type, a capture of the whole subject included —
                 is never the target of `=` in its arm: the program gives the new value a name
                 of its own (`next = …`), or writes the subject's field the capture names.  `⊕=`
                 and a write to a part stay (P-Cap-View; iteration.md I-LoopNoAssign says the
                 same of a loop variable, @C194).
  (P-Cap-Fresh)  a `..rest` sub-slice and a repetition `(a)*` accumulator are FRESH vectors
                 (heap.md H-Alloc), INDEPENDENT of the subject (B-Copy / iteration.md I-Comp).
```

**In words.** Binding a single interior piece of the matched value — a field, a struct element — is
a *view* onto that place — a capture is not a bind, so it is not copied — and a mutation writes
through.  It answers what the pattern matched, so an arm that gives the place a new value
(`match b { B { k } => { b.k = mk(50); k.n } }`) reads the old one: the compiler copies the value
in front of that write, and only where the capture is read afterwards (`scopes::capture_keep`). A `..rest` tail or a repetition's collected vector is instead a *fresh* vector,
independent of the subject — the same "fresh result vector" a comprehension builds (`I-Comp`) — so
mutating a captured `rest` never touches the original. This split keeps the cheap case cheap while
avoiding an interior-sub-slice lifetime that neither backend models cleanly.

### Scope — a local ends at the block that bound it

```
  (B-Scope)      a local bound by a STATEMENT inside a block — an `if` / `else` arm, a loop
                 body, a `match` arm body, a bare `{ }` — exists from that statement to the
                 block's `}`.  A read of it after the `}` is refused (`local-out-of-scope`),
                 also when every arm binds it.  A bind after the `}` starts a new binding in
                 the enclosing block, which may have ANOTHER TYPE than the ended one and
                 ends with that block (owner ruling, loft#1700); that the ended one was a
                 link or `const` is of that one, and not of the new.  A loop variable (and a destructured `for (a, b)`'s
                 binders) is bound by its `for` header into the loop's BODY, and ends with
                 it.  A `match` arm's PATTERN binds its names into that arm — its guard and
                 its body — and they end with it, whatever a later arm or `match` binds
                 under the same name.  Parameters are bound for the whole function.
                 A binding starts when its statement COMPLETES: a read of the name on that
                 statement's right-hand side is refused — `read-in-own-binding` on a first
                 binding, `local-out-of-scope` on a bind after the block ended — while a
                 rebind of a live binding reads the value it holds (loft#1955).
```

```
  (B-Declare)    `x: τ = e` declares a variable `x`: it is refused where a variable `x` still
                 exists, in the same block or an inner one, at the same type or another
                 (@C221).  `x = e` changes the variable that is there.  Where the block that
                 bound `x` has ended, `x: τ = e` is a new binding, (B-Scope).  A loop
                 variable, a pattern's name and a parameter without `&` take no `=` at all
                 and answer with that refusal: (I-LoopNoAssign), (P-CapNoAssign),
                 (F-ParamNoAssign).
```

**In words.** loft follows rustc here: a local lives in the block that binds it.
`if c { w = v; }` makes a `w` that ends with that arm, so its value is released at the arm's
`}` ([heap.md](heap.md) `(H-Drop)`), and `println(w)` after the `if` does not compile. A local
that must outlive the block is bound before it and assigned inside
(`w: T? = null; if c { w = v; }`), or is the block's own value
(`w = if c { a } else { b }`, a tuple for several). The refusal is deliberate and
one-directional ([COMPATIBILITY.md](../COMPATIBILITY.md) § The error surface): relaxing it
later breaks nothing, while the reverse would. Before 2026-09-23 such a local was
function-scoped, readable after its block, and on a path that never bound it, a read
answered a value no statement had assigned (loft#1600, owner ruling).

**Checked.**  The compiler can break this rule after the parser accepted the program: a pass
that homes a local in a narrower block than the one that reads it releases the value at that
block's `}` (`(H-Drop)`), and the read answers the released value.  The store-records checker
reports every use of a variable outside its scope as `store-out-of-scope`, on the closed
program's IR (`src/scope_check.rs`, [STORE_RECORDS.md](../STORE_RECORDS.md) § The
checks).

### A name the program writes reaches only what the program bound

```
  (B-Name)       a function's variables are named in two namespaces: the program's, which
                 holds every name the program writes (a local, a parameter, a loop
                 variable, a pattern binding), and the compiler's, which holds the variables
                 the compiler makes (a text work buffer, a return buffer, an element
                 temporary).  A name the program writes binds and reads in the program's
                 namespace only, whatever its spelling: a program's `__work_1` or `__ref_1`
                 is its own local, and the compiler's buffer of that label stays the
                 compiler's (C23-R7).  Nor does its spelling give it a meaning: a local or
                 parameter named `_e`, `_elm_1` or `__ref_1` is bound, copied, captured and
                 freed as one named `e`.  The one thing a leading `_` says is "unused on
                 purpose": a local, loop variable or parameter so named draws no
                 `never-read` (C23-R12).  The same holds one level up: the functions and
                 types the compiler makes (a lambda, its closure record, a boxed
                 capture's cell, a parameter default's function, a constant's twin) are
                 the compiler's definitions, and a name the program writes never reaches
                 one.  A program's own `fn __lambda_main_0` or `struct __cell_integer` is
                 its own, beside the compiler's of that name (C23-R7).
```

**In words.** The compiler names what it makes, and those names are spelled like identifiers,
so the namespace they live in is what keeps them apart, not their spelling.  Every question
the compiler asks of a name — is this an element temporary, a return buffer, one of mine —
reads the variable's label (`Function::label`, `Attribute::label`), which is empty for a name
the program wrote.  A program may call a local anything an identifier allows, and it
answers as it would under any other name.  The kind of a name lives in the compiler's types
(`VarName`, `NameKind` in `src/variables/mod.rs`) and in the image (`NameNr::made`,
`Attribute::name_made`, `Variable::made`), so a function read back from a cache keeps it.
A definition carries its kind the same way (`Definition::made`, in the image): the index
files a made definition under a key no written name can spell, `Data::def_nr` answers a
written name and `Data::made_nr` a made one, and the compiler's prefix tests read
`Definition::label`, empty for the program's own.  Where two definitions of one name both
reach the schema or the C writer, the second is registered under its qualified name and a
made function's C symbol says it was made.

---

## Deviations

**OPEN: 1.**

**D-bind-29 OPEN — a `&τ?` parameter handed back by a writable `-> &τ?` (@C182, @PLN236 C18
step 6).**  `(B-RefType-Return)` admits a `&τ?` parameter as a place a writable `-> &τ?`
returns.  For a record `τ` off every size cycle that function hands back its tagged slot, and
such a parameter is not one: it holds the caller's VALUE in a cell of the call, stored back into
a field when the call ends — after which a write through the returned place reaches neither.
Measured before the refusal, both backends: a field write through `e_link(l)` landed, `=
null` and a fill of `e_link(h.inner)` were lost.  Refused at compile time
(`Parser::missing_place_exit`) until a `&τ?` parameter holds the slot itself, which is C18 step
6; the refusal is dropped then.  A recursive `τ` is unaffected (its parameter is a slot cell).

**D-bind-28 CLOSED 2026-09-07, the collection half of `(B-Ref-Uniform)`.**
The rule says a `&τ` variable is used *exactly* like a `τ` variable and that no operation is
special-cased.  THREE independent mechanisms broke that for collections and all three are now
closed; the keyed PARAMETER took two attempts, and what closed it was splitting the overloaded
predicate into `keyed_kind` (peels) and `owns_keyed_store` (does not) rather than widening it.

* **CLOSED 2026-09-07 — the VECTOR surface.**  Four compiler special-cases (`insert`,
  `reverse`, `sort`, `reserve`) matched `Type::Vector` against the argument type with the `&`
  still on it, and `Parser::resolve_type_var` bound a type variable to the argument's shape
  without stripping the link — so every generic over `vector<T>` (`sum`, `min_of`, `max_of`,
  and any a USER writes) was unreachable through a reference.  Both now ask `Type::peel_link`,
  the one home for *what a value IS* as opposed to *how it is reached*.  `(C-Ref)` settled it:
  a reference reads through to its referent, so the refusals were deviations rather than design
  calls.  The ordinary operations (`.remove`, `v[i] = x`, `+=`, `len`, `.clear`, `for..in`,
  `v[a..b]`) went through the normal call path and were correct throughout, which is what
  localised the fault to the sites that re-derived the shape.
* **CLOSED 2026-09-07 (loft#1433) — the keyed BIND.**  `a = &h` on any of the five keyed kinds
  was a COPY rather than a link: the `&`-bind's source set was `matches!(source,
  Type::Vector(_, _))`, a set of ONE, so a keyed source took the deep-copy path and got its own
  store with `OpReplaceKeyed` filling it from the source.  The two collections were then
  independent — measured, after one write through each name `h` held `{1,3}` and `a` held
  `{1,2}`, *both reporting length 2*.  The set now comes from `data::is_collection`, which
  `(Col-Store)` already defines as the `is_keyed` set plus `Vector`.
  ⚠ **This was NOT the broken emission path below**, though loft#1433 was filed as if it were
  ("the alias silently drops every append", which is how an EMPTY source presents).  The append
  was never dropped: it landed in the alias's own store.  The bind and the append are two
  faults, and both are now closed.
* **OPEN — the keyed PARAMETER (loft#1445).**  ⚠ A first fix was landed and REVERTED the same
  day: it peeled the link in the SHARED `is_keyed` / `is_collection`, which are asked at 78
  sites and answer both *which collection kind* and *does this variable own a store*; a
  `&hash` parameter's `Set(v, Null)` then reached `gen_keyed_null` (which allocates a keyed
  LOCAL's store, resolving with the unpeeled `base()`) and ICEd, taking loft#1291's guard from
  8/8 green to 8/8 `unreachable!`.  The diagnosis below is unaffected and is what the narrow
  rework implements — peel at the `+=` ROUTE, not in the shared predicates.  `c += […]` on a `&hash` /
  `&sorted` / `&index` / `&trie` / `&spatial` PARAMETER was refused, naming a `vector<τ>` the
  program never wrote.  Closed by peeling the link at all THREE predicate sites — `is_keyed`,
  `is_collection` and `keyed_known_type` — plus the `+=` route's DESTINATION.
  ⚠ **The fourth is not optional and its omission fails in the CONTROL:** peeling the
  predicates alone hands `append_source` a `RefVar` that matches no arm, and the
  `&vector<Row>` twin that always worked starts refusing.  Separately, two of the five kinds
  (`trie`, `spatial`) were an ICE through `&` at all — a deref allow-list listing kinds instead
  of deriving them from `data::is_collection`.
  ⚠ **This entry previously said the refusal was the SAFER state and that "the fix belongs in
  the keyed emission path, not in the predicates".  That conclusion was exactly backwards, and
  the correction is worth more than the entry.**  The MEASUREMENTS behind it were real — the
  surface peel alone gives `len` 0 with no diagnostic, and on another build `len=1` with empty
  payload fields.  The ATTRIBUTION was invented: the emission path resolves a keyed store
  through a `&` parameter and always did, which a keyed INSERT one operator over
  (`c[7] = Row{…}`) demonstrates on both backends with the pre-existing key still readable.
  The real cause was a THIRD instance of the SAME predicate miss — `keyed_known_type` also
  opening with `base()` — so the fallback handed `OpNewRecord` the `vector<τ>` id and
  `record_finish` dispatched through `Parts::Vector`.  It presents as a wrong type NUMBER
  (`parent_tp` reading the `&vector` twin's id), not as a reachability failure, which is why a
  mechanism sentence could not tell the two apart and a `parent_tp` comparison could.  The peel
  was never the wrong move — it was half a move, and calling the remaining half "the emission
  path" sent the next reader to rebuild something that was not broken.

The closed ones: D-bind-25/26/27 CLOSED 2026-09-07: `(B-Disturb)` ends a place
for a `sorted` removal (`(Col-RemoveDense)` — the INLINE keyed kind), for a removal reached
through a FIELD, and for every place a branch's arms can name rather than only an agreed one;
D-bind-24 CLOSED 2026-09-06 (loft#1401): a projection
discharged with `??` is the view its plain spelling is, so it materialises where that one does;
D-bind-20 CLOSED 2026-09-06 (loft#1393): a view whose container is itself a
view is a place inside the OUTER container, so a disturbance of that one ends it; D-bind-19
CLOSED 2026-09-06 (the `@FR-O-Owner` walk): a struct-ENUM PAYLOAD view is a view like any
other, and `(B-View)` materialises it; D-bind-18 CLOSED 2026-09-06 (loft#1392): a VECTOR link
follows a rebind of its SOURCE, as `(B-Ref-Alias)` says a live link must.  D-bind-17 CLOSED
2026-09-06 (loft#1372): a `&` link now carries a NULLABLE
slot, so `(B-Ref-Intro)`'s *`&τ` for every τ* holds with no τ excluded.  `Optional(τ)` shares
`τ`'s storage, so a `&τ?` has the same representation as its `&τ` twin and the absence rides
the slot's own sentinel; what was missing was not a mechanism but one spelling of the SLOT
behind a link, at the nine sites that each asked the link's inner type bare.  The entry read:
*`&τ?` is declined — a link to a NULLABLE slot (`q = &x` with `x: integer?`,
`fn f(p: &integer?)`) is refused where its type is built, until the read and write lowerings
carry the wrapper on both backends; before the refusal the local bind was a silent copy.*

The record of the closed ones is in
[binding-history.md](binding-history.md).

> **A zero here is a claim to re-measure, and this is what the oracle covers.** The `&`
> ladder (`pln87_link_l*`), the const quadrants (`40-const-fields`), the copy-vs-view boundary
> (`bind-copies-or-views-the-whole-boundary`, whose subjects are all NON-nullable — loft#1319
> is the row it cannot see), the reference-tuple guards (`reference-tuple-local-binding`,
> `1006-…`, `reference-tuple-heap-elements-link`).  Held FIXED: every `&(…)` source is a tuple
> local or a loop variable, and a `&(…)` element is never nullable, a fn-ref or a nested
> tuple — those three are refused, not unmeasured.

The full register — every entry, open and closed, with its dates and issue numbers — is
the companion [binding-history.md](binding-history.md).

## Conformance

The rules' falsifying programs are the ladder lock-ins (`pln87_link_l*`); the north star
`a=3; b=&a; b=4; a==4` is `B-Ref-Write` (D-bind-2). As `loft2` lands a rung its lock-in
flips to PASS and the matching deviation is **deleted** here. D-bind-0 is the deepest:
closing it (a real `&τ` reference type) makes the others fall out of the type rather than
out of per-site flags. When OPEN reaches 0, `&`-binding is formal and feeds the deferred
`deps`/borrow `ownership.md`.

The `const` rules' falsifying programs are `tests/scripts/40-const-fields.loft` (positive
cells: construct/read/contents-mutation for every quadrant, struct **and** enum-variant)
plus the `pln40_const_*` / `pln40_vc_*` / `pln40_enum_variant_*` negatives in
`tests/issues.rs` — all graduated from the boundary matrix in
[../plans/40-const-fields/const-model.md](../plans/40-const-fields/const-model.md) and
[const-model-phase2.md](../plans/40-const-fields/const-model-phase2.md). D-const-1's
falsifier — the enum-variant write `s.radius = 9` after a `Circle` match — is now a pinned
regression (`pln40_enum_variant_const_reassign_rejected`), so a further regression fails
the suite.

⚠ **That oracle crosses `const` with the four quadrants and with struct-vs-enum, and with
nothing else** — in particular it contains no `&` cell and no keyed collection, so it read
green while `Const-Value` went unenforced on two whole append routes. The check used to sit
INSIDE each lowering route, one copy per route, which makes it exactly as complete as each
route's own target-shape test: `p: & const vector<T>` failed the vector route's
`Type::Vector` destructure (`Type::base()` peels `Optional`, not `RefVar`) and
`p: const hash<R[k]>` / `sorted` / `index` reached keyed append routes that carried no
check at all. Both appended into the CALLER on both backends while the parameter said
`const`. It is asked once now, ahead of the route dispatch, because whether a write is
allowed is a property of the BINDING and never of the route that lowers it —
`Parser::guard_const_write`, called from `parse_assign_op_inner`. The crossing the oracle
was missing is the every-append-route section of
`loft-suite/rules/binding/Const-Value/a-value-const-binding-refuses-a-write-whatever-name-or-route-reaches-it-refused.loft`.
