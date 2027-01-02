<!-- size-exempt: a formal rule doc, read by rule tag and anchor (DOC_QUALITY § Maintainer docs 2) -->
<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/heap.md — small-step semantics for the store (strict)

**Catalogue:** @F3 (heap/store), @PLN85 (store-lifetime), @PLN89 (differential oracle).

> **Rules then deviations** (see [README](README.md)). This is the small-step evaluation
> relation for loft's **heap** — the store operations both backends must implement
> identically: allocation, field/element read + write, the whole-value COPY, and the free.
> It extends [operational.md](operational.md)'s scalar core with the heap `H`, and it is the
> written contract for exactly the part operational.md's D-op-1 named as *"unwritten … the
> interpreter remains their spec."*
>
> **Two docs, one heap, different questions.** [ownership.md](ownership.md) is the lifetime
> **CHECKER** — the static `deps` analysis that decides WHICH frees are sound (a value's
> `owns`/`borrows` fact). This doc is the **STEPS** — what `alloc`/`read`/`write`/`copy`/`free`
> actually DO to `H`, independent of whether a given free was wise. They meet at one theorem
> (`H-Sound` below): a `deps`-sound program never takes a step this semantics faults on (no
> use-after-free, no out-of-LIFO free, no aliased mutation of a copy). ownership.md proves the
> program only emits safe frees; this doc defines what a free is.

## The store model (the ground the rules stand on)

- **`H`** — the **heap**: a finite map `store_nr ⟼ Store`. `store_nr` is a `u16` slot index
  (`Stores.allocations`). Slot `0` is reserved for the interpreter's **evaluation stack**
  (`stack_store_at_zero`); it is never a freeable heap store.
- **`Store`** — a word-addressed byte region (`src/store.rs`): a header (signature,
  free-space index, record size) then content, with an intrusive free-block tree. It holds
  zero or more **records**, each a run of bytes at a record index.
- **`DbRef`** = `(store_nr: u16, rec: u32, pos: u32)` (`src/keys.rs`) — the **universal
  pointer** and a first-class runtime **value**: which store, which record, which byte
  offset within it. A field/element access is pointer arithmetic on `pos` — the byte offsets it
  adds are the [layout.md](layout.md) contract (heap.md gives the STEP, layout.md the FORMAT).
- **`nullref`** — `DbRef::NULL`, the reference null. It is the `E-Null` sentinel of the
  reference types (the same in-band discipline as `integer`'s `i64::MIN`).
- **locks** — a `Store` may be `read_only` (immutable: writes and frees fault) — set by the
  const store, the author's `#lock`, and worker borrows. Locks are part of the contract, not an implementation detail: a backend that
  ignores a lock steps differently.

## Notation

- `σ = ⟨ρ, H⟩` — the store/environment splits into the variable map `ρ` (operational.md's
  `σ(x)`) and the heap `H`. `⟨e, σ⟩ → ⟨e', σ'⟩` is one small step, as in operational.md.
- `r` ranges over `DbRef` values; `r ⊕ n` is `r` with `pos` advanced by byte offset `n`
  (same store + record). `H[r]` is the value stored at `r` (read at its width); `H[r ↦ v]`
  is `H` updated at `r`.
- `store(r)` is `r.store_nr`; `H ⊢ r live` means `store(r) ∈ dom(H)` and that store is not
  freed. `fresh(H)` is a `store_nr` not in `dom(H)`.
- `⊥` is the faulting configuration **only** where noted; per operational.md's @C80, most
  "can't" cases are the value `null` + continue, **not** a halt (see `H-ReadNull`).

---

## Rules

### Heap values and the reference null

```
  (H-RefVal)   a DbRef r is a value (a normal form); it does not step.  (Named apart from
               `H-Ref` below, the `&`-bind ALIASING rule, which other docs cite by that name.)
  (H-RefNull)  nullref is the reference null — the per-type SENTINEL (E-Null) of a
               reference type.  Two configs that agree on the abstract reference (a live
               record, or nullref) MUST agree, however a backend encodes the sentinel.
```

**In words.** A heap reference is a finished value, just like an integer. `nullref` is a real
value (a reference that points at nothing), not a separate error state — the reference-typed
analogue of `integer`'s `i64::MIN` null.

### Allocation — a fresh store, every field written

```
  (H-Alloc)    ⟨alloc τ, ⟨ρ, H⟩⟩ → ⟨r, ⟨ρ, H'⟩⟩
                 where s = fresh(H),  r = (s, 0, 0),
                       H' = H[s ↦ Store for τ, every field/element WRITTEN to its type's default]
  (H-NewRec)   ⟨new-record r_v, ⟨ρ, H⟩⟩ → ⟨r_e, ⟨ρ, H'⟩⟩
                 a fresh record inside the vector/collection store r_v; r_e points at it,
                 its fields written before any read, the container's length grown by one.
  (H-Claim)    the bytes of a claimed block are UNDEFINED until something writes them: a
                 claim promises no value, zero included.  Every field a construction does not
                 write from its source is written to the type's default (H-Alloc); a slot
                 read before it is written is a defect of the code that reads it, never of
                 the claim.  A zeroed claim is legitimate only as the implementation of a
                 write the program makes anyway — `[0; n]`, and a record whose every field's
                 default is zero built in place — and is requested at that site.  (@C137)
```

**In words.** Allocating a struct/vector reserves a **fresh** store slot (`OpDatabase`) whose
fields are WRITTEN to their defaults — a fresh `store_nr` distinct from every live store, so a
new value can never coincide with an existing one.  The defaults are a write, not the memory's
state: a type, a constructor or a release walk that reads a slot its own code has not written
relies on bytes nothing promised (H-Claim), and `LOFT_POISON_CLAIM=1` — which fills every claim
with 0xDEADBEEF — is the instrument that makes such a read fail; the nightly runs the suite
under it on both backends. Appending an element (`OpNewRecord` /
`OpFinishRecord`) claims a record inside the container's store. Construction is a pure
extension of `H`: it frees nothing and aliases nothing (this is why *constructing* a host
value is unrestricted under [capabilities.md](capabilities.md)'s `Cap-Own`).

### Read — through a live ref, or null-continue through nullref

```
  (H-Read)      ⟨read(r ⊕ n), ⟨ρ, H⟩⟩ → ⟨H[r ⊕ n], σ⟩            when H ⊢ r live
  (H-ReadNull)  ⟨read(nullref ⊕ n), σ⟩ → ⟨null, σ⟩               (deref of absent = null, CONTINUE)
  (H-Index)     ⟨read(r[i]), ⟨ρ, H⟩⟩ → ⟨H[r ⊕ stride·i], σ⟩       when 0 ≤ i < len(r)
                ⟨read(r[i]), σ⟩ → ⟨read(r[len(r) + i]), σ⟩         when -len(r) ≤ i < 0: a NEGATIVE
                                                                   index names the element that far
                                                                   from the END (v[-1] is the last)
                ⟨read(r[i]), σ⟩ → ⟨null, σ⟩                        when i out of bounds (OOB = null, CONTINUE)
  (H-Stride)    stride(τ) — the distance between consecutive elements, and the distance a dense
                removal slides by (collections.md `Col-RemoveDense`) — is fixed by the declared
                TYPE τ, NEVER by the DEFINITION τ resolves to.  A definition names a KIND; the
                width lives in the type's own spec, and one definition may serve many widths.
                And where the container is LINKED — its slots hold 4-byte record ids rather
                than the elements — the stride is FOUR, whatever τ's own record measures, and
                every element read — `v[i]`, a walk, a slice pattern — goes through the id.
```

**In words.** Reading a field/element is a read at the pointer's offset (`pos + field_offset`,
or `pos + stride·index`). Reading through **nullref**, or **out of bounds**, yields **null**
and execution **continues** — the same spreadsheet discipline as arithmetic (operational.md
`E-Uncomp`): an absent value degrades to null locally, it never halts the run.

**Why `stride` is read off the type.** Every primitive but one carries its width on its own
definition — `boolean` is a byte, `single` and `character` are four — so asking the definition
is right everywhere it is asked, except in the one place it silently is not: `integer` is a
SINGLE definition serving seven widths (`i8`/`u8`/`i16`/`u16`/`i32`/`u32` and the 8-byte
default), and the narrowing lives in the type's `IntegerSpec`, which the definition cannot see.
A site that asks the definition therefore answers **8 bytes for every narrow integer**, and
does so consistently enough to look correct: the wide default and every non-integer element
agree with it.

This has been re-derived wrongly **six** times, in five modules, which is why it is a rule and
not a comment; the six are in [heap-history.md](heap-history.md#the-stride-rules-six-re-derivations).

The shape is worth naming, because it is what makes this rule so easy to violate: each of these
sites converts a TYPE to a definition and back — `type_elm`, `type_def_nr`, `attr_type(_,
usize::MAX)` — and the round trip is lossy in exactly one place, for exactly one primitive.
Nothing at the call site looks like a width decision.

**And the LINKED layout is the same trap with a different handle.** A `vector<T>` holds its
elements inline until any keyed collection over `T` exists ANYWHERE in the program, at which
point every `vector<T>` becomes a vector of 4-byte record ids — a `vector`/`sorted` turning
into an `array`/`ordered`, `Stores::is_linked`'s answer. So the stride is not a property of the
declaration in front of the reader, and a site that reads the element's own width is wrong by a
factor for every program that keys that type. `Parser::element_store_size` is where the two
questions meet: it asks `is_linked` before it measures the record.

Two homes hold the answer. `Data::vector_element_type` names the element's storage TYPE, and
`Data::narrow_vector_element` names its `(spec, nullable, width)` — the latter being what
`narrow_vector_content` registers the storage through, so a site that measures with it cannot
disagree with the layout it is walking. A site that instead holds the declared type and needs a
value read or written passes THAT type down (`read_slice_elem`, `Parser::set_element`) rather
than recovering it from a def.

**An index is end-relative when it is negative**, so "out of bounds" is `i ≥ len(r)` or
`i < -len(r)`, not simply `i ∉ [0, len)` — `v[-1]` is the last element and `v[-len]` the first
(LOFT_DATA.md § Vectors, @P384; the value-slice bound follows the same rule,
[collections.md](collections.md) `Slice-Value`). The consequence is the one the language
reference names: because a negative index in range yields a **real element**, a computed index
that goes negative does not null-guard — `v[i] ?? d` catches `i ≥ len` and not a `-1`
"not-found" sentinel. Both backends normalise at one pair of twinned sites
(`State::vec_get_or_raise` / `Stores::vec_get_or_raise_runtime`), which is also where a still-out-of-range
index becomes `nullref` plus a recoverable fault rather than a silent read.

### Write — update in place; null/lock faults are values or rejects, never wild writes

```
  (H-Write)      ⟨write(r ⊕ n, v), ⟨ρ, H⟩⟩ → ⟨v, ⟨ρ, H[r ⊕ n ↦ v]⟩⟩   when H ⊢ r live, store(r) writable
  (H-WriteNull)  ⟨write(nullref ⊕ n, v), σ⟩ → ⟨v, σ⟩                    (no store to update; a no-op step)
  (H-WriteOOB)   ⟨write(r[i], v), σ⟩ → ⟨v, σ⟩                           when i out of bounds (no-op, CONTINUE)
                 A NEGATIVE i in [-len(r), -1) is NOT out of bounds — it names the element from
                 the END (H-Index), and the write LANDS there.
  (H-WriteLocked)  a write to a read_only store is a DEFECT of the program, never a feature: a
                   store is read-only by construction (H-WriteLocked-Static), refused when the
                   program is built, or because `expose` pinned it for a host, which the
                   program promises not to write until `release` (@C179).  A RELEASE build
                   does not test it: the write lands, and one that grows, inserts into or
                   clears a vector or a text may move the bytes the host reads.  The
                   interpreter and the C verify build (`LOFT_VERIFY`) test every write: a
                   DEVELOPMENT run halts with the report naming the cure, a PRODUCTION run
                   logs the write and DISCARDS it — the store keeps its bytes (@C80).
  (H-WriteLocked-Whole)  where the test runs, a discarded write is discarded WHOLE.  An operation of several
                   store steps — a text replaced in place, a removal (the element's claims, the
                   shift), an insert, a keyed filing, a sort, a reverse — changes nothing in a
                   locked store, not only the step the lock was met at.  It answers what a
                   write that did not take answers: a removal, that it removed nothing; a keyed
                   entry filed to be written, the entry already there or the null record; a
                   claim or a resize, a FRESH zeroed record of the size asked, in the same
                   store, which stays locked, the program's record unchanged.  So a walk whose
                   `#remove` was discarded goes on past the element still there (Col-Remove).
                   The log names the first discard and then every doubling of the count.
  (H-WriteLocked-Static)  @C178 — a constant and data the program does not own (a mapped
                   file's bytes, a native library's) are never written through: a write to one
                   is refused when the program is built (`const-to-plain-parameter`, the
                   constant-write refusal), and a constant handed to a writing parameter is a
                   COPY, so the locked store itself never reaches a write.  A `par` worker's
                   copy of its parent's data is refused the same way, through every call.
                   `#lock`, the lock a program could set at run time, is removed (@C179):
                   the one store still made read-only at run time is a value `expose` pins
                   for a host, under the program's no-write contract.  THE RISK: a new way
                   for a store to become read-only at run time, which no release build would
                   test — each source is listed in @C179 with its build-time guard.
  (H-ConstRecord)  a file-scope constant of a struct type (`ORIGIN = V2 { x: 0, y: 0 }`, a
                   `value struct` alike) is the ONE element of a constant vector: built in the
                   constant store from its literal's fields as a vector constant's element is,
                   and read at every use as that element (`C[0]`).  So a read reads it in
                   place, and a bind, a writing parameter, a return or a field initialiser
                   takes a COPY of it ((B-View-Base), (H-WriteLocked-Static)).  It holds what
                   such an element can hold: a field that holds a record or a collection, or a
                   value known only at run time, is refused at the declaration, with a function
                   of no arguments named as the cure.  A variant with fields (`A { n: 3 }`) is no
                   struct, and is refused there too.  A use above the declaration reads it as
                   one below does.
  (H-Write-Else)  an assignment STATEMENT may end in `else { B }`: `place = v else { B }`
                   (and `place op= v else { B }`).  The place and `v` are each evaluated ONCE,
                   the write is attempted, and B runs exactly when it did NOT take — (H-WriteNull)
                   or (H-WriteOOB) at the element, an absent key or a null view at any step of the
                   place's path, a value the slot cannot hold ((E-Uncomp-NN), a narrow non-nullable
                   slot), or a write (H-WriteLocked) discards where it is tested.  A write that landed never runs B,
                   whatever it wrote (a stored null is a landed write); a place discharged WITH A RECORD (`k[5]?.f`, (N-Default)) always lands, so its B never runs (warned `else-never-runs`).
                   An APPEND is such a store (`c += [v]`, `c += other`, `c += [for …]`, a keyed `h += [E { … }]`), and
                   B runs once however many of a comprehension's numbers do not fit the element: a locked or absent collection is left unchanged
                   (H-WriteLocked-Whole) and B runs.  `else` belongs to the nearest statement that
                   takes one (the `if`'s in `x = if c { 1 } else { 2 }`); `if place = v` is refused.
  (H-TextReplace)  an ASSIGNMENT to a text field (`o.s = t`, `v[i].s = t`, `o.s += t`)
                   releases the text the slot held, or writes `t` over its block when `t`
                   fits, once no borrow of that text is live.  A record LITERAL's write is
                   an initialisation: it never reads the slot it fills.
  (H-TextAppend)   `o.s += t` has the value of `o.s = o.s ++ t` with `o.s` read before `t` is
                   evaluated, null when either is null.  Where evaluating `t` can neither write
                   the field nor change which place it is, only `t` is written: behind the text,
                   in its block when there is room, else in a block with room for twice the
                   text.  Bytes already in the text are never written, so a borrow of it stays
                   right; the block left behind is released as (H-TextReplace) allows.
```

**In words.** A write updates the byte(s) at the target and yields the written value. A write
**through nullref** or **out of bounds** targets no live cell, so it is a no-op that continues
(it must never scribble on an arbitrary address — the null discipline extends to the write
side). Both are the SAME test at the same place: an out-of-range index produces `nullref`, and
every typed setter refuses to resolve a store for it, so `v[9] = x` on a three-element vector
and `absent.f = x` through a keyed miss take the identical step
(`loft-suite/rules/heap/H-WriteOOB/a-write-to-a-place-that-names-nothing-lands-nowhere.loft`). A write to a **locked** store — the author's `#lock`, a constant, bytes the program does
not own (`file_map`) — is refused, never silently applied: a development run halts with the
report, a production run logs it and discards it, so the program continues on the old bytes.
Discarding is a property of every write route, not of the op that started it: the value
writes, the span writes, the allocator (a production claim hands out a fresh record nothing
can reach, and never grows, moves or frees one the store holds) and the `--native` hoisted
writers all consult the same lock (`tests/locked_writes.rs`). The hoisted writers consult it
ONCE per loop, not once per element: no loop the hoist admits can lock or unlock a store (every
op that does is a writer it refuses), so the lock state is read with the vector header, the push
window or the record address the loop holds.  A locked store then has no room on any fast path —
a window over it has no capacity, a header over it no writable element, a record address in it
leaves the fast path by the same test as a null one — so every write to it takes the runtime's
refusing path, and the fast path carries no lock test of its own. An assignment to a text field frees what it replaces (`H-TextReplace`): the text a field held
belongs to that field alone, so nothing else is left pointing at it — except a BORROW.  A
`text` parameter is handed the field's bytes rather than a copy, and so is a walk over the
field's characters, so `g(r.a, r)` whose body writes `q.a` would read its own parameter
overwritten.  The release therefore waits for the borrows: it is taken where no borrow can be
live in this frame — no text variable of the frame borrows from the record's owner, and the
write is not inside another call's arguments — and in no frame above it.  The owner is then a
local of this function, or a parameter whose every caller is a visible direct call that keeps
the same property: every `text` parameter of the writer is only the value written, and at each
call the argument is not inside another call's arguments and is owned there by a local no text
variable borrows, or by a parameter of a caller that holds the same (a greatest fixpoint over
the program's calls, so recursion is covered).  A text VARIABLE is no borrow: a local `text`
is an owned copy (`x = r.a`, a `??` discharge, a `for c in r.a` walk temporary), and a native
slice of a store's text (`(R-TextBorrow)`) is declined over any block a release can run in.  So
an argument already evaluated is a borrow only when it can answer a text — a field read, a
slice, a call answering text, a `text` parameter.  The initialisation is a
different write because the slot it fills can hold bytes that are not a block: a record minted
without zero-filling (`(R-CompleteWrite)`) or an element slot handed to a callee
(`(R-Place)`).  The guard is
`loft-suite/rules/heap/H-TextReplace/1873-an-assigned-text-field-releases-the-text-it-replaces.loft`.
An append writes the addition alone (`H-TextAppend`), so a text built by n appends copies O(n)
bytes.  The scope pass decides it per site (`scopes::text_append`): the right side may read, call
functions that change nothing but their answer, and fill records and texts of its own; anything
else, such as a call through a function value, keeps the read of the whole text and the write
back.  `s.docs[i].out += f(e)` whose `f` writes that same text through another name is such a
site: the text read first counts, and the write `f` made is replaced.
Crucially, a write's target ROOT decides whose state it touches: a
write whose root is a **parameter** mutates the caller's value; a write to a **local** touches
only that local's own store (see `H-Copy`) — the exact fact [capabilities.md](capabilities.md)'s
`Cap-Own`/raw-write admission rests on.

### Copy vs view — a whole-value / vector bind COPIES; a struct-typed projection is a VIEW

```
  (H-Copy)   ⟨x = r, ⟨ρ, H⟩⟩ → ⟨r', ⟨ρ[x ↦ r'], H'⟩⟩            when x = r is a PLAIN bind — a
               whole value (a local variable) or a PROJECTION (`fv = e.items`, `c = o.i`,
               `s = v[0]`) — where r' = (fresh(H),0,0) and H'[store(r')] := deep-copy of the record
               graph at r.  x and the source are then INDEPENDENT (@C86, #415, binding.md B-Copy).
  (H-Ref)    ⟨x = &r, ⟨ρ, H⟩⟩ → ⟨r, ⟨ρ[x ↦ r], H⟩⟩              an EXPLICIT `&`-bind aliases: x
               shares r's backing (NO fresh store), so `x[0] = 99` mutates r (@C77).  This is the
               vector twin of a parameter — both reach the source; only a plain bind copies.
  (H-View)   ⟨x = r, ⟨ρ, H⟩⟩ → ⟨r, ⟨ρ[x ↦ r], H⟩⟩               when r is a PROJECTION and the
               copy H-Copy takes CANNOT BE OBSERVED (binding.md B-View): nothing writes through x,
               and nothing writes x's place, while x is used.  x is then a VIEW of the place inside
               the container and no store is allocated — the same answers H-Copy gives, without the
               copy.  This is an optimisation of H-Copy, not a meaning of its own.
  (H-Materialise)  H-View holds only while the PLACE does.  Where the container is DISTURBED
               ([binding.md](binding.md) B-Disturb — a removal, a re-key, or a reassignment of the
               container) while x is still LIVE, the bind takes the H-Copy step instead: x gets a
               fresh store holding the value at the bind, and the author is told.  Writes through
               x then stop reaching the container.  A view whose last use PRECEDES the disturbance
               is unaffected and keeps aliasing (@PLN130 F2/F4/F8).  This is the plain-bind
               answer; an explicit `&` is DECLINED at compile time instead (B-Ref-Reshape),
               because a copy is not what it asked for.
               The step is (B-View)'s own, so it is taken whatever the view is of — a struct, a
               struct-ENUM element (loft#1693) — and whichever frame disturbs the container, a
               callee's growth or removal included (the loft#164 cells), on both backends.
  (H-CopySelf)  ⟨write(p, read(p)), σ⟩ → ⟨(), σ⟩    a whole value delivered onto the PLACE that
               already holds it — a record copied onto itself, a vector delivered into the slot
               whose handle it is — is a no-op: the heap is unchanged, nothing is released and
               nothing is claimed.  The runtime decides it by IDENTITY at the delivery
               (`Stores::vector_replace`: same store and same record → return; the record copy's
               in-place arm the same), never by the type or by a compile-time bet, so a rewrite
               that hands a value's own home as its destination (rewrites.md R-Rebind, R-Place's
               "the buffer IS the place") writes exactly what a fresh copy would have left and
               pays for none of it.  The no-op holds ONLY for the whole place: a delivery whose
               source is a DIFFERENT place in the same store clears the destination first and
               copies (`vector_add` snapshots a same-store source), which is H-Copy.
```

**In words.** Whether a bind copies or aliases depends on **what is bound** — and the two backends
agree exactly (verified):

- **COPY** — a **plain** bind of a whole heap **value**: a local variable (`c = o`, `c = v`), or a
  **vector-typed** projection (`fv = e.items`). A fresh store is allocated and the graph
  duplicated, so the two are independent: `fv = e.items; fv[0] = 99` leaves `e.items[0] == 1`;
  `c = o; c.v = 9` leaves `o.v == 1`.
- **ALIAS** — an **explicit `&`-bind** (`r = &v`) binds a **live reference** ([@C77](../DESIGN_DECISIONS_OWNERSHIP.md#c77--binding-ownership-heap-aliases-by-default--binds-a-live-reference)),
  NOT a copy: `r = &v; r[0] = 99` makes `v[0] == 99` (verified both backends). This is why a `&`
  is written — to share the backing, not duplicate it. (A vector **parameter** likewise aliases
  the caller — see the invariant below.)
- **VIEW** — binding a **struct-typed projection**: a struct field (`c = o.i`) or a struct element
  of a vector (`s = v[0]`). `x` aliases the place, so a write through it mutates the container:
  `c = o.i; c.v = 9` makes `o.i.v == 9`; `s = v[0]; s.v = 9` makes `v[0].v == 9`.
- **…and a VIEW falls back to COPY when its place is destroyed under it** (`H-Materialise`). A
  container that is reshaped, re-keyed or reassigned while the view is still in use leaves the
  view pointing at nothing meaningful — a removal renumbers positions, so `c` starts naming a
  DIFFERENT element (measured: a read answered `44/444` where its element held `33/333`). The
  bind takes the copy step instead, and says so, so `c = v[0]; v.remove(2); c.n = 99` leaves
  `v[0].n == 11`. Order matters: `c = v[0]; c.n = 99; v.remove(2)` keeps the alias and lands the
  99, because the view is dead before the container changes.

This is the [DESIGN_DECISIONS.md @C86](../DESIGN_DECISIONS.md) (`#415`) copy vs [ownership.md](ownership.md)
`#426` view boundary, and it is **exactly** the struct-vs-vector split
[capabilities.md](capabilities.md)'s raw-write rule (D-cap-3) already encodes: a **vector** local is
owned (copies, so writing it is `Cap-Own`), a **struct-typed** local may be a view of host data (so
its writes are host-gated). The invariant a raw write rests on is therefore *the target ROOT*: a
write reaches another binding's state only when its root is a **parameter**, an **explicit
`&`-reference bind** (`r = &v`, whose dep chain reaches the aliased source — possibly a
parameter), OR a **struct-typed view** of one — never a plain copy. The capability gate
(D-cap-3) enforces this by **following the vector's dep chain**: a local vector that aliases a
parameter (via `&`) is host, a genuinely-copied one is script-owned.

### References — what a reference may point at, and what it holds still (C145)

```
  (H-LongRef)   a reference held in a store's record names a record with a home of its own,
                or a field of one.  A string or a vector is named by the field that holds it,
                never by its content.  A record inline in a `vector` or `sorted` has no home of
                its own; a link over its type (a keyed collection of it, anywhere in the
                program) lays every collection of that type out by reference — `array` /
                `ordered`, each element a record id, the records pushed out
                (`Stores::is_linked`, H-Stride's four-byte layout).  A linked type held
                INLINE in another record — an embedded field, a variant's field, the payload
                of the `__nullable<τ>` a `τ?` element is — has that record's home, so the
                holder is linked too, to a fixpoint: `vector<τ?>` and `vector<W>` with
                `W { p: τ }` are laid out by reference as `vector<τ>` is.  A tuple is not
                linked: a `vector<(τ, …)>` keeps its elements in line, so a stored reference
                is refused where it would name a record held in one — `v[i].0`, a loop
                variable's member, a member of a tuple parameter (passed borrowed, it may be
                such an element).
  (H-ShortRef)  a variable or a parameter may name string or vector content, or a record
                inline in a collection.  While it lives, the store it names into takes no
                addition to a string or a vector, and the collection no reordering.  A
                user-written view whose container is disturbed materialises or the disturbance
                is refused instead (binding.md B-Disturb, H-Materialise).  The exception is a
                call's return buffer, which `(R-Place)` may claim in a store a parameter names
                into and the callee may grow: a rewrite relies on this rule for a parameter's
                store only where it tested that store apart from the buffer's at run time
                (`(R-Alias)`'s versioned clause).
  (H-Removed)   removing a record a stored reference has named ends the record, not its
                position: the header word stays behind outside every claim, and no claim reuses
                it.  A stored reference to it reads null, at every read — equality included,
                so a holder of one equals a holder of null and a holder of any other removed
                record; the rest of the record is freed (its bytes: structures.md S-Tomb).
                Emptying a collection removes each of its records: a clear of a linked vector
                releases them one by one, and a store minted again in place — by `OpDatabase`
                or by the clear of a vector that is its store's whole root — keeps the marks.
                A null written into a `τ?` slot removes the τ it held, whatever writes it: the
                field or element itself, a `&` link to the slot, a `&τ?` parameter, a place
                return (layout.md L-Null-Tag keeps such a τ in a record of its own); a value
                written into the slot after it is a new τ.  A value written over a PRESENT τ
                is written into it, so a reference reads the new value.
  (H-RefElem)   a reference is a struct field, never a collection's element or a tuple's
                member: `vector`, `sorted` and the keyed kinds refuse `reference<T>` elements,
                and a tuple type refuses a `reference<T>` member wherever it is written.
                Wrapped in a struct (`struct Ref { r: reference<T> }`, `vector<Ref>`) it is a
                field again.
  (H-RefHome)   a record a stored reference names lives as long as the store of its holder.
                Where the record's home — the variable holding it — would end first, a named
                local held from an enclosing block moves out to that block (a loop pass
                refilling it removes its records, H-Removed); a literal, a call result whose
                callee builds into the record it is offered, or a refilled local's own record
                is built in the holder's store; and a record a parameter or the returned value
                names, or a named local holder minted again after the record's home was (its
                own literal in the same loop pass clears whatever was built in its store), is
                copied into that holder's store just before its home is freed, one copy per
                record and store; a copy of such a holder taken before then is judged by the
                home's own life.  What none of these keeps is refused where the
                reference is written, copied, or handed to a callee that links it: an element
                of a parameter's collection or a copy into one, two parameters naming one
                record, a record holding a stored reference, a callee answering a local.  What a
                function ANSWERS is judged as a write into the place it is answered to, by
                whatever road the reference came into the answer: a call, a local, an arm of a
                choice, a tuple's member, an optional.  A local that is answered in the store it
                has takes along what was built in that store, and the record of another local is
                copied into it ahead of the free.  Two locals that are answered at different
                exits are no two holders: one leaves and the other ends.  A record that lies in
                the answer itself goes with it, and lasts as long as the answer: a call's buffer until its next
                call, a variable that takes the answer over while each later assignment of it
                is such a call again, of a function that builds its answer in the buffer it is
                offered.  Any other assignment ends the record, so a second name
                that is still read after it is refused, unless that name is copied anew, or
                its reference written anew, after each such assignment, before anything reads
                through it.  Where no other assignment can follow, the variable is kept as
                long as the second name, whatever block declares it.  Each reference of a
                record is judged apart.  A field, an element or
                a list takes no answer over: it copies one that ends at its own statement.  A call through a function value answers what its function does;
                where any function may be meant, it is taken to keep a reference to every
                argument one could name.  Whether the answer of a function handed to a
                parameter refers to a record in itself is judged where that function is
                named: if the callee copies the answer, the call is refused.  A
                record reached through a parameter has its home in the caller.  A local
                collection a stored reference names into is emptied in place when reassigned.
                A named local whose own record a stored reference names is reassigned in place,
                so the reference reads the new value; a null written into it ends the record,
                and every reference that still names it reads null (H-Removed).  The compiler
                clears each such reference at the null; where it cannot tell whether one still
                names the record there — one at no variable's field, or one another path or
                another name may have re-pointed — the null is refused.  A tuple local's
                member is no named local: a whole write of one whose record a stored reference
                may name — the reference made before the write, or either in a loop — is
                refused; its fields are written as any record's.
  (H-RefSet)    assigning to a `reference<T>` field re-points it: `h.r = x` makes the field
                name `x`'s record, whether `x` is a place, a variable, a record literal or a
                call, and never writes into the record the field named before.  A variable
                bound plainly holds a copy (B-Copy): its record is that copy, and not
                the place it was read from, whatever is written or compared through `h.r`.
```

**In words.** A store keeps no back references: nothing records who points at what, so the
layout itself guarantees that a referenced thing does not move — a record keeps its home, a
field keeps its offset, and only content (a string's bytes, a vector's elements, an inline
record) moves, which no long-term reference names.  `(H-ShortRef)` is what lets a short-term
reference name content directly, and what a rewrite may rely on: a function's parameters name
stores that take no string or vector addition during the call.  `(H-Removed)` is the same
no-back-references rule applied to removal: nothing can tell a reference that its record is
gone, so the record leaves a mark where it was, and the reference checks the mark when it is
read.  The mark costs one word per removed record that a reference named.  A whole store freed
under a stored reference is no removal, so it may not happen: `(H-RefHome)` keeps the record
where its holder lives, or refuses.  It follows the reference through copies of its holder and
through calls: what it cannot see, no `deps` can.

**Where `(H-LongRef)` holds in the code.**
- *The link.* `Stores::finish` links the element type of every keyed collection field (`hash`,
  `radix`, `trie`, `index`), of every field group, and the target of every stored
  `reference<T>` (recorded by `typedef::record_reference_targets` / `set_field_target`);
  `Stores::link_inline_holders` then links every type that holds a linked one inline
  (`LOFT_NO_INLINE_HOLDER_LINK=1` leaves them inline: the bisect step);
  `finish_type` lays a linked type's `vector` / `sorted` out as `array` / `ordered`.  The
  native `init()` replays the reference targets before its own `finish`, so both backends lay
  the type out alike.
- *The record id.* `Stores::record_new` claims a record of its own for a linked element;
  `insert_record`'s array and ordered arms store its id (`array_add`, `vector::ordered_finish`);
  `remove_vector_at` unlinks an id where an inline element would be shifted.
- *The stride.* `Parser::element_store_size` and `vector_elem_read` read a linked element as a
  4-byte id through `OpVectorRef` (H-Stride), and so does a slice pattern
  (`Parser::read_slice_elem`, asking `Parser::element_is_linked`); `vector_slice` and
  `vector_keep_range` refuse one.
- *The field, not the content.* A field value is a `DbRef` to its slot (`get_field`,
  `Store::collection_rec`); `vector_append` and `vector_reserve` rewrite the owner slot when
  growth moves the vector's record; `set_text` and `refill_str` replace a text's block and
  write the slot.
- *The cross-store pointer.* A stored `reference<T>` is a 12-byte `DbRef` field
  (`typedef::fill_database`).
- *The one place records move:* `compact_slot`, on the load path only, where no reference into
  the store can be live yet.

**Where `(H-Removed)` holds in the code.**
- *The mark.* `Stores::set_db_ref` (`OpSetDbRef`, both backends) records the record a stored
  reference names in its store's `referenced` set (`Store::note_referenced`).  The set only
  grows: with no back references nothing can say when the last reference went.
- *The removal.* `Store::delete` entombs a record in that set (`Store::entomb`): the header
  word becomes a one-word block in `removed` and out of `claims`, and the rest of the record is
  freed as a record of its own.  Every removal reaches it: `remove_vector_at`, the keyed
  removals, a parent's release (`remove_claims`), and a clear of a linked vector:
  `Parser::clear_vector_at` is the one home of `v.clear()`, `clear(v)` and `v = …`, and
  `Parser::linked_clear_release` puts `OpKeepVectorRange(v, T, 0, 0)` before the length reset,
  which sends each record through `Store::delete` (`Stores::keep_vector_range`).  A group's
  view releases nothing (`Stores::clear_releases_records`).  `OpDatabase` on a live store keeps
  its marks: `Stores::clear` answers `Store::kept_positions`, which the mint marks removed after
  the root's claim (`Store::entomb_kept`).  `claims_rebuild` and `Store::usage` skip them.
- *A refill nothing outside names into.* Where the types say that no other variable of the function
  can hold a reference to a record of the store, every reference to one ends with what the store
  held.  A loop that refills it then releases the store and mints a new one, which has no mark
  (`scopes::fresh_passes`), so a pass costs what the first did.  Elsewhere the marks stay and
  their number grows with the passes; `entomb_kept` places them in one walk.
- *The null of a slot.* A `τ?` slot whose payload has a record of its own
  (`Data::payload_has_home`, set by `Data::note_stored_ref_targets` before the nullable wrappers
  are made) lays the payload out as a `ChildRec` link (`Data::field_is_out_of_line`): the
  slot's null releases it through `remove_claims`, and a value over a present payload goes
  in place (`Parser::towards_set`'s tagged-source arm, `nullable_slot_write_from`).
- *The clear of a root vector.* `Stores::clear_vector_release` (`loft_vec_clear_release_body`)
  makes the store again in place and keeps its marks as `OpDatabase` does.
- *The read.* `Stores::get_db_ref` (`OpGetDbRef`) and the formatter answer null for a removed
  record (`Stores::reference_removed`).
- `LOFT_NO_PAYLOAD_HOME=1` keeps a `τ?` payload inline, where its bytes outlive the slot's null:
  the bisect step for the null of a slot.
- `LOFT_NO_TOMBSTONE=1` frees such a record like any other: the bisect step
  ([BOTH_BACKEND_SWITCHES.md](../BOTH_BACKEND_SWITCHES.md)).

**Where `(H-RefHome)` holds in the code.**
- *The analysis.* `scopes::stored_reference_homes` (`src/scopes/stored_refs.rs`), run after
  pass 2 by `Parser::check_reshape_under_reference`, compares at every `OpSetDbRef` into a
  user's `reference<T>` field — a struct enum's variant field too, whose place is typed as the
  enum (`Stores::reference_field_name`) — the holder's life with the record's home (`Walk::holder_life`,
  `Walk::home_life`), through copies of the holder — a record's, a whole collection's, a call
  answering its argument (`Walk::answered_args`) — and calls (a per-callee summary, `ParamPair`,
  which holds what each `return` and the tail put in the return buffer, `Walk::answer`; a call
  through a function value reads its one function's, or `Walk::handed`;
  `carried` for a callee's copy of one argument into another; a return buffer holds only until its
  next call refills it).  An answer that holds a reference into itself is a pair of the buffer with
  itself (`Walk::holds_itself`); `Walk::taken_over` gives it the life of the variable that takes it,
  and `Walk::assigned_later` asks whether another value may still come.  `Walk::refills` reads
  whether the callee answers the buffer it is offered (`live_buffer::live_buffer_reason`), and
  `Walk::read_once_ended` (`src/scopes/stored_refs/ended_reads.rs`) runs over the body once for each
  reference that lies in the record of the second name (`Walk::slots`), and asks
  whether anything reads through the second name after its record ended; a use it does not know is a
  read.  `scopes::keep_answers` (`src/scopes/stored_refs/kept_answers.rs`) gives an answer that a copy
  or a part of it refers into to a local of the whole body, where the copy, or the end of its block,
  would release it; where the copied value is a choice (`o.b = f() ?? g()`), the buffer of each arm
  lasts as long as the body.
  `Walk::leaving_with` takes along what ends beside a local that is answered (`Walk::note_beside`), and
  `refers_into_its_own_store` keeps such a local out of the shared buffer, in which a copy would name the original.
  `Walk::resolve` keeps an outlived home (`hoist`, `place`, `place_own`, `evacuate`) or refuses it.
  `Walk::reassigned_after` (the walk's assignment order) declines `place_own` for a holder minted
  after the home and admits it to `evacuate`, as `Walk::holds_a_copy` does a home that is a copy,
  which each pass of a loop fills anew (a call's buffer is not kept from pass to pass there,
  `(R-Reuse)`); a hold kept that way carries `evacuated_from`, also where
  the holder is a parameter, so `Walk::holds_of` judges a copy of the holder, or a reference taken
  over from it, inside the home's block by the home's life.
- *A copy.* A local whose every bind is a plain one of a place is its record's home
  (`Walk::holds_a_copy`), not the variable the place lies in: it is marked as one, and the scope
  pass gives it its copy (`scopes::view_walk::copy_rule_locals`).  A value that owns a droppable
  cannot be copied, and stays a name of its place; a list the function builds (`o = [..]`) is no
  copy of a place.  What a copy refers to in its turn is what its source refers to: the
  reference inside `k = b.k` is judged as `b`'s (`Walk::holds_of`), beside those given to `k`.
- *The placement.* `scopes::apply_places` claims the record in the holder's store
  (`OpPlaceRecord`) for a variable borrowing the holder; `scopes::keep_placed_results` drops the
  free of a placed call result (callee test: `place_result::callee_keeps_an_offered_record`).
- *The copy-out.* `scopes::insert_evacuations` puts `OpEvacuate` (`Stores::evacuate`) before
  each free of the home's owner, and of a store that owner views since the scope pass put its copy
  there (an arm's temporary, a list's backing) or that the other arm of a choice made, also
  where the free stands under a test, unless the record has a drop hook; `(R-Place)` and
  `(R-ExitVector)` leave such an owner unplaced.
- *The move.* The parser marks each store owner on the home's dep chain (`mark_ref_home`),
  which store confinement and last-use reclaim leave in place, and null-inits one assigned
  deeper in the holder's block (`scopes::insert_hoists`), where the scope pass then scopes it.
- *The reassignment.* `Parser::referenced_locals` records, on both passes, the local vectors and
  keyed collections a stored reference was set into; `parse_assign_op_inner` lowers a
  reassignment of one as its clear (`Parser::referenced_local_clear`: `clear_vector_at`, or
  `OpClearKeyed`) followed by the `+=` lowering.  A local record a stored reference was set
  to, by a literal's field or `h.r = p` (`Parser::referenced_record_local`), is reassigned by
  `Parser::referenced_record_write`: the value is built in a temporary and copied into the
  local's record (`OpCopyRecord`), and a null goes in a `home_remove` block.  The walk logs
  every write that may change a holder's reference field (`Walk::log_write`) and, for each
  such null, `Walk::resolve_nulls` decides from the writes that reach it (`Walk::values_at`:
  the latest that always runs before it, the later ones, those of a loop around it) which
  fields name the record there; `scopes::insert_home_removals` sets each to null, with no test
  at run time.  A field that may name another record, or a holder another name reaches
  (`Walk::opaque_holder`), refuses the null.  `LOFT_NO_HOME_IN_PLACE=1` reassigns such a local
  as any other: the bisect step.
- *The tuple member.* `Parser::note_member_home` records, at the same two writes, a tuple
  local's member a stored reference was set to; `Parser::refuse_referenced_member_write`
  refuses a whole write of it where the reference may name its record
  (`LOFT_NO_MEMBER_HOME_REFUSAL=1` lets it through: the bisect step).
- A reference is followed through each value it may take (`Walk::answers`: every arm of a
  choice, a staged temp, a hidden view), through the reference another holder carries (`h.r`, in
  the caller too: `ParamPair::carried`), and from a call's answer or a view of a holder into the
  local or place that takes it (`Walk::view_bind`, `Walk::copy`).
- *A refilled temporary.* The record `xs[i]?` or `xs[i] ?? mk(i)` makes is refilled by the next
  pass.  A holder outside the loop keeps it only where that same statement writes the reference
  anew and nothing reads the old one after the refill (`Walk::refilled_with`,
  `Walk::reads_values`); its hold then ends in no block, so every other name it is copied to is
  refused.
- A name of a place holds no record of its own (a loop variable, a `&` link, the temporary of
  `xs[i]!`: `Walk::viewed`): what it names lasts as long as the variable that owns the place, of
  several the one that ends first (`Walk::home_life`).  A plain `s = xs[i]!` is a copy (`(B-Copy)`),
  whose record ends with `s`.
- `LOFT_NO_REF_HOME=1` withholds all of it: the bisect step ([BOTH_BACKEND_SWITCHES.md](../BOTH_BACKEND_SWITCHES.md)).

**Where `(H-RefSet)` holds in the code.** `Parser::towards_set` lowers an assignment to a
pointer field as `OpSetDbRef`.  A record literal reaches it as a record of its own:
`Parser::reads_a_pointer_field` keeps `(R-InPlaceLiteral)` off a pointer field, whose read is
the record it points at, not a place of the holder's.  A pointer field IN a literal stores the
record its value names: where the literal's own fields are computed ahead of its first write
(`(R-InPlaceLiteral)`), `Parser::stage_reference` holds the reference, never a copy of the record
(`LOFT_NO_STAGED_REFERENCE=1` copies: the bisect step).

**Where `(H-ShortRef)` holds in the code.**
- *User views.* The scope pass finds the views live across a disturbance
  (`scopes/view_walk.rs` `collect_views_to_materialise`, `scopes/disturbance.rs`) and
  materialises them or refuses the disturbance (`scopes/reshape_refusals.rs`: B-Ref-Reshape,
  H-View-Drop).
- *Compiler-held addresses.* `(R-Base)`, `(R-RecPtr)` and the push windows hold a vector base,
  a record address or a header only while no store they read from grows
  (`generation::hoist` `growth_free`, `StoreFacts::distinct`, `view_extent_verdict`);
  `(R-TextBorrow)`'s borrowed text holds on the same terms (`Store::text_span`).
- *The return buffer.* `Output::distinct_version` tests a loop's parameter stores apart from the
  return buffer's (and a result local that adopts it, `hoist::RetAdopt`), and passes the
  pairs it tested to `record_ptr_gains` as assumed distinct inside the versioned copy only.

### Free — release the store a reference NAMES, once, never the stack

```
  (H-Free)       ⟨free(r), ⟨ρ, H⟩⟩ → ⟨(), ⟨ρ, H \ store(r)⟩⟩
                   when H ⊢ r live, store(r) ≠ 0 (not the eval stack), and store(r) is not
                   PINNED.  A pinned store (const/global) lives for the whole program and its
                   free is a no-op.
  (H-FreeNull)   ⟨free(nullref), σ⟩ → ⟨(), σ⟩                      (freeing null is a no-op)
  (H-FreeAny)    the store released is the one `r` NAMES, whatever its allocation order — a
                 store may be freed while newer ones are live, and that is ordinary.  The
                 table is a slot vector recycled by a BITMAP (`Stores::free_bits`: allocate
                 takes the lowest free slot below the watermark), not a stack that unwinds.
                 Guard `heap_free_discipline.rs::lifo_order_is_not_a_fault`.
  (H-FreeStack)  freeing store 0 (the evaluation stack) is a FAULT (#306): a stack-record ref
                 is never an owned heap store.  REFUSED loudly at runtime.
  (H-FreeTwice)  freeing an already-freed store is REFUSED: a no-op that leaves the allocation
                 table undisturbed.  A refusal and not a halt, because the corrupting frees are
                 discharged STATICALLY by [ownership.md](ownership.md) — reaching one means
                 that system already failed, so the runtime's job is to not compound it.  The
                 danger it averts is slot REUSE: a freed slot is handed out again, so a second
                 free would release someone else's store.
  (H-FreeAll)    every store is freed exactly ONCE, by program exit.  The residue is reported
                 (`N stores not freed at program exit`; a `File` handle still open is one
                 more entry, `open File handles×N`, (H-Handle)) — a warning ordinarily and an
                 ERROR under `LOFT_STRICT_STORES`, which asks for exactly-once and so has to fail
                 both halves: a store used after its free, and a store never freed at all.
                 `loft test` asks it of each test: a notice of one line for the file, and a
                 failed test under `LOFT_LEAK_CHECK`.
  (H-RootExtent) a store whose ROOT record is the one-field collection wrapper
                 `OpDatabase` mints holds NOTHING ELSE: every record in it was
                 claimed for that collection — its elements, and whatever they own.
                 The collection's extent IS the store's extent, so a point at which
                 the collection is wholly dead is a point at which the store is, and
                 releasing it there is one store reset rather than a free per
                 element.  What would break the rule is a record placed into the
                 store from outside.  (R-ExitVector) claims a vector local's
                 wrapper in a return buffer's store, and (R-Place) a loop buffer in a
                 vector local's, and neither is an element.  The runtime knows the
                 store's root by its shape alone — a user struct of one vector field
                 is the wrapper's shape — so `OpPlaceRecord` records each non-element
                 it places, the record leaves that set when it is freed, and while
                 the set is not empty the store is neither reset by a clear nor
                 exchanged (H-SwapIn).  A field vector, a multi-field root and a
                 placed buffer are not store roots and carry no such claim.
  (H-ClearRelease) CLEARING a vector that OUTLIVES the clear releases what its
                 elements own.  `clear_vector` is a length reset — sound wherever
                 the vector's store dies straight after (every use it was written
                 for) and unsound for a vector the ABI REUSES: a shape-A hidden
                 return buffer, or any store-root vector cleared per call.  There
                 each clear strands the previous elements' owned heap in a store
                 that never dies, unbounded in the call count.  The release arm is
                 gated on the SHAPE and the ELEMENT TYPE, both read from the
                 layout: the store's root record is a one-field `main_vector<T>`
                 wrapper (what `OpDatabase` mints) and the element type OWNS HEAP
                 — or the vector is BY REFERENCE (`array<T>` / `ordered<T[k]>`,
                 an element a keyed collection links, @C145): its slots name
                 records of their own in the store, so it owns heap whatever its
                 element holds.
                 The wrapper's one field is at ONE position, `pos 8`, on every
                 backend and through every DbRef that names it — a vector local's
                 own mint, a buffer bound through `OpGetField(…, 0)`, a callee's
                 refill — so a clear reads the vector a fill wrote.  A no-heap
                 element pays exactly the old reset — the emitter decides that from
                 the vector type (`OpGetField`'s, or a local's of scalars), since asking
                 the layout at run time searched the record's fields per clear; a
                 field vector, a user-struct root and a placed buffer (never record 1)
                 keep it too.  Values are unaffected either way — this is a leak
                 rule, not a semantics rule.  The release is ONE STORE RESET, not a
                 walk: the shape above says the vector owns the store's whole
                 extent, so the store is re-initialised and its two records
                 re-established — the wrapper, and the vector's own record at
                 length zero — instead of deleting each element's owned blocks
                 into the free tree.  The cleared vector must stay PRESENT, since
                 an absent heap value is falsy where an empty one is true.
                 A RECORD the ABI refills is the same case: a hidden return
                 buffer REUSED across calls (R-Reuse hands one record to every
                 call of a site) is written by the callee's literal field by
                 field, and the literal overwrites every handle it writes, so
                 what the previous occupant owned is released before each call
                 after the first.  The release is the reuse's, at the call site
                 that reuses: a buffer offered once (a placed record, a return
                 arena) holds nothing yet and pays nothing.  A record buffer is
                 not a store root, so the release is the walk of its fields (or
                 its type's RELEASE PLAN, the walk's frees in its order, when its
                 heap is texts and vectors of text-owning elements), not a reset,
                 of its own type or a struct-enum's PARENT type: the variant the
                 buffer HOLDS.  A record of scalars releases and emits nothing.  A record whose every
                 heap slot is EMPTY at the release — each text and collection
                 slot zero, each struct-enum tag absent or naming a variant that
                 owns no heap, read from the type's cached slot list — releases
                 nothing and skips the walk; any slot the list cannot read takes
                 the walk.

  How ONE store places its blocks — the free footers, the wilderness, the carve, the lazy
  phase, the scan index, a read surface, parked blocks — is allocator.md: layout rules no
  program can observe, kept apart from the store steps above.

  (H-SwapIn)     the deep copy of a store's ROOT record into the root of another store
                 that holds nothing else, the source store given up after it (the copy's
                 free-source form — the rebind `x = f(…, x, …)` from a callee that minted
                 its result), is an EXCHANGE of the two stores' contents followed by the
                 release of the slot that ends up holding the destination's empty root.
                 A root is a record at `1@8` OF THE STORE'S OWN ROOT TYPE — a record's
                 first field shares its root's address, and only the type says the copy is
                 of the whole record.  Each slot keeps its number, so every reference to
                 the destination reads the source's records as it would read their copy,
                 and the released slot holds what the copy would have released.  Exact
                 only when the copied type keeps every pointer as a record number inside
                 its own store (scalars, texts, enums, inline structs and enum values, and
                 the vectors, arrays, keyed collections and child records of those, whose
                 own pointers are record numbers too — `(H-SwapKeyed)`'s reasoning): a
                 stored reference names a slot and keeps the copy.  A store pinned to its
                 slot — a file, foreign bytes, a recording, a lock, a borrow, a constant,
                 a lazy binding, the interpreter's stack — keeps the copy; a free
                 protection refuses only the side the exchange releases.  And no exchange
                 is made, in any store, while the program has a live walk scratch (a walk
                 of a hash or a radix tree names its source by store) or a lazy binding or
                 a lazy refusal recorded (each names a collection by store): those keep the
                 copy, whose answer the exchange's equals.
  (H-SwapRebind) on both compiled backends (`--native`, the C), the rebind `x = f(…)` whose
                 copy would follow a reset of `x`'s store is the exchange of `(H-SwapIn)`
                 WITHOUT the reset: `x`'s previous tree moves to the released slot with
                 the rest of `x`'s store and is freed with it, which is what the reset
                 releases.  The source is the call's own result, given up after the bind
                 (the free-source form): not a store an argument names, not one a fn-ref
                 call borrowed, never a pooled buffer (`(R-Reuse)` keeps its result in
                 place and copies nothing out).  A destination that is not its store's
                 typed root — a first bind, a witnessed local, one the copy re-mints —
                 takes the reset and the copy.  Every other condition is the exchange's;
                 where one fails, the reset and the copy run.
  (H-SwapKeyed)  a keyed LOCAL rebound from a call that gave its collection up (`h =
                 build(…)`, `OpReplaceKeyed`'s free-source form) is `(H-SwapRebind)`'s
                 exchange on both backends: a keyed local is a dedicated store with its
                 header at `1@8`, so the source's whole store is the value the copy would
                 rebuild.  A keyed collection's own pointers are record numbers inside its
                 store, so they survive; what keeps the copy is a stored reference in the
                 ELEMENT tree, which could name the source slot.  The released slot holds
                 the old collection and is freed, never parked for a buffer refill.
```

**`H-SwapIn` is the copy's own answer, delivered without the copy.** The copy it replaces
resets the destination to an empty root, rebuilds the source's tree inside it, and releases
the source store; the exchange ends in the same two states — the destination's slot holding
that tree, the released slot gone — and skips the rebuild.  Its conditions are the copy's
facts made checkable: "the destination holds nothing else" is `holds_only_root`, "the source
is given up" is the free-source flag the caller set, "nothing outside the tree points into it"
is the type walk.  `LOFT_NO_STORE_SWAP=1` keeps the copy; `LOFT_TRACE_STORE_SWAP=1` names
each exchange.  Site: `Stores::try_swap_in`, called by both backends' `OpCopyRecord`.  Guard
`tests/scripts/a-rebind-from-a-fresh-result-exchanges-the-stores.loft`, pin
`tests/store_swap.rs`.

**`H-ReadSurface` is why a cache can be shared.** The tree's links live in the free blocks'
own bodies, so building it is a write to the store's bytes, and for a mapped file those bytes
are the file's.  One start alone rewrites the same links each time, which is why the image
reads byte-identical after a run; two starts at once each read a link the other is halfway
through writing, as a record number.  The rule is a property of the OPEN, not of the caller:
`Store::open_read_surface` builds the in-memory claims set from the headers and nothing else,
and every cache loader goes through it (`ir_read::adopt_read_surface`).  A writable file store
opens with `Store::open` and rebuilds as before.  Guard `tests/concurrent_warm_start.rs`.

**`H-SwapRebind` is the same exchange, one statement earlier.** A reset clears the destination
store and claims a fresh root, and the exchange that follows moves that root out again: the
only thing the reset changed is what the released slot holds when it is freed — an empty root
instead of `x`'s previous tree.  Both are freed, so skipping the reset changes no reachable
value.  The source must still be given up and must not be a store the last fn-ref call
borrowed; a witnessed destination is reset as before, since its old store has to survive.
`LOFT_NO_SWAP_REBIND=1` keeps the reset.  Sites: the interpreter's rebind over
`Stores::try_swap_rebind` (`src/state/io.rs`); on the C, `loft_swap_rebind` over `loft_swap_in`,
emitted for a call-return rebind's copy arm (`c/body.rs`, the call-copy statement) and gated at
compile time by the type walk (`Cx::swap_safe`), with `-DLOFT_NO_SWAP_REBIND` the switch.  The C's copy mints its destination
TYPED (`loft_bind_copy` over `loft_database_typed`), as `OpDatabase(tp)` does, so the next
rebind finds the typed root the exchange asks for ([heap-history.md](heap-history.md) has the
pricing).  Guards `tests/scripts/a-rebind-exchanges-into-a-destination-it-does-not-reset.loft`
and `tests/scripts/a-rebind-from-a-fresh-result-moves-on-both-backends.loft` (the matrix: a
loop, a view of the old value, a stored reference, a callee answering its argument or a view
into one, a first bind, a fn-ref, a locked destination), pin `tests/swap_rebind.rs`.

**`H-RootExtent` is what makes `H-ClearRelease`'s release affordable.** The release has to
reach everything the cleared elements own, and it can do that two ways: walk the elements and
return each owned block to the free tree, or — knowing the collection owns the store's whole
extent — reset the store and re-establish the two records the walk would have left. The
second is O(1) where the first is a delete per element, and it also restores the allocator's
bump path, which a fragmented store never reaches again. The rule is what licenses it: without
"the store holds nothing else", a reset would drop a record someone still reaches. It is
ASSERTED by construction rather than proved — `OpDatabase` mints the wrapper and every later
claim in that store is made for the collection — so the gate that reads it also reads the
shape (`clear_vector_release`), and a shape that is not a store root keeps the walk.
The same extent is what lets the reset re-establish the vector at the capacity the previous
fill reached rather than at the fresh minimum (`vector::reached_capacity`, read off the
record before the reset): the space is the store's already, the buffer is reused across
calls (R-Reuse), and a ladder re-run per call would free a rung into the store each step
and take every later claim off the bump path (@PLN157 § V-ai).

```
  (H-KeepRoom)   MINTING a store again (`OpDatabase` on a variable that already names a
                 live store, `Stores::clear`) whose root is a one-field
                 `main_vector<T>` wrapper re-establishes the wrapper and its vector
                 at length ZERO inside the block the vector held — the capacity its
                 last fill reached — exactly as (H-ClearRelease)'s reset does, and
                 releases what the elements owned as that reset does.  The vector
                 reads empty and present; nothing else of the store survives.
                 THE PROLOGUE CLAUSE: a clear of the buffer (`OpClearVector(x)`) directly
                 before such a mint of it — line markers only between — is not written;
                 the mint empties the vector and releases what its elements owned.  A
                 buffer a live generator frame names is ORPHANED by the mint (G-Arg-Rebind);
                 its clear would empty the value that frame was handed, so it is dropped too.
```

**In words.**  A capacity is no value: a vector of length zero with room for 16 000 bytes and
one with none answer every operation alike, so the mint may keep the room the reset would.
The case is the reused hidden buffer (R-Reuse): one store handed to every call of a site, which
the callee's prologue clears (`loft_vec_clear_release`, already at the reached capacity per
`H-RootExtent`) and then MINTS again (`loft_database_wrapper` → `loft_database` →
`loft_st_init`), throwing the block away — so cbor's `encode_bytes`, whose buffer is reused
across its 100 calls, regrows 16 KiB from nothing on every call (`loft_st_resize`,
`loft_vec_reserve_more`, the `memmove` of each rung).  The mint keeps the same gate as the
reset — the SHAPE (a store-root `main_vector<T>`) read from the layout, never an offset — and
falls back to the plain re-initialisation for any other root.  The C mints with `loft_database_room` (`database_operator`) and skips the parser's re-zero of the
vector (`FnWriter::keep_room_operator`); the other backends keep the plain mint.  `-DLOFT_NO_KEEP_ROOM`;
guard `tests/scripts/a-reused-buffer-keeps-its-room.loft`; pricing in [heap-history.md](heap-history.md).

**In words.** `free` releases a store slot and everything in it. It is disciplined: (1) **LIFO** —
you free stores in reverse allocation order, because a store's lifetime is nested inside the
stores allocated before it; (2) never the **stack** store (a `#306` bug is exactly a
stack-record ref mistaken for an owned heap store); (3) never **twice** (a double-free), and
never a store still reachable from a live binding (a use-after-free); (4) never a store a
frame below the freeing one owns. `free(nullref)` is a harmless no-op.
Unlike a read/write, a bad free is a genuine **fault**, not a null-continue — it corrupts the
heap, so the discipline is a hard invariant, not a degradable value.

**A callee never frees a store a frame below it owns, and nothing at run time enforces that:
the compiler does, where the store is handed down.** One construct carries the belief "this
store is mine to free" across a frame boundary: a `&` parameter's whole write, which displaces
whatever the caller's binding named.  That binding is never a plain heap PARAMETER of the
caller, whose store belongs to a frame two below (`calls.md` F-ParamHeap): such a parameter is
not handed to a `&` parameter that can write it (`binding.md` B-Ref-Source).  A plain argument
naming the record a `&R?` swap releases is refused while it is live (`B-Ref-Reshape`).  The callee's free then always names a store its caller owns.  The run-time
marker that once carried this fact is in [heap-history.md](heap-history.md)
§ H-Free: the call-bracket marker.

> `(H-FreeLIFO)` is retired: a free needs no nesting order (`(H-FreeAny)`; completeness is `(H-FreeAll)`), and single
> ownership is [ownership.md](ownership.md)'s — [heap-history.md](heap-history.md) § D-heap-LIFO.

### Drop — a structure's lease is released once, at that structure's death

```
  (H-Drop)   a type that declares `operator drop` releases a RESOURCE the record holds (a handle,
             a lock, a file), and the hook runs ONCE per STRUCTURE that holds a lease on
             it (H-Lease), at that structure's death:
               - the owner's scope end (@PLN125 arc B), in reverse declaration order;
               - a REASSIGNMENT of the owner that displaces the record — a rebuild in
                 place, a call result, a rebind to null — after the new value has been
                 computed and before anything after the statement runs (loft#1362).  The
                 owner is a local, a FIELD, an ELEMENT, a tuple or variant member, or a
                 collection as a whole, reached by name or through a `&` link;
               - a REMOVAL from a collection that owns the record (`v.remove(i)`, a
                 `#remove`, a clear, `h[key] = null`), at that statement.  A `hash`,
                 `sorted` or `index` that stands alone owns its records;
               - a CONTAINER's death for what it holds, its own hook first and then its
                 members, through the synthesized cascade (@C111): the members last declared
                 first, and a child of the record's own type after every other member.  A
                 member whose type is the record's own, or reaches it through another type,
                 is a member like any other: it is out of line (`(L-OutOfLine)`) and its
                 hooks run once, as the child's.  Released last, the child of the record's
                 own type is the cascade's tail call (`(R-TailSelf)`), so a list of any
                 length releases with no frame per link (loft#2890);
               - the end of the STATEMENT that discarded it, for a fresh value (H-Move's
                 first position) that no structure holds — `make(1);`, `D { n: 3 };`,
                 `w.pass_into(t, c);`, an `if`, `match` or `??` choosing between fresh
                 values — before anything after the statement runs (loft#2861).  The
                 statement is that value's scope, as `{ _q = make(1); }` is: the compiler
                 binds it in a block of its own.  `_ = make(1)` is the same discard written
                 out (F-Unread, @C201), and its value dies at the same point.  A discarded variable or member read (`x;`,
                 `w.d;`) is no death: its owner still holds it;
               - the end of the EXPRESSION that made it, for a fresh value no name holds and
                 the program only READS — an argument (`len(mk())`, `cnt(mk())`), a
                 projection's base (`mk()[1].n`, `ms().h.n`), the collection a `for` or a list built by a walk
                 reads (once the walk is done), a test (`if len(mk()) > 1`, before an arm runs; a
                 loop's test at each evaluation).  A statement is that expression, and so is
                 a test: the value dies before anything after it runs, as if bound in a
                 block of its own (`x = { t = mk(); len(t) };`), which is how the compiler
                 holds it (loft#2917).  A value HANDED ON is not read: bound (`r = mk()`),
                 stored (`b.f = mk()`, a literal's field), appended (`w += mk()`, which
                 MOVES its elements, H-Move) or returned, it dies with its new holder.  A
                 bind that can still borrow from the value (`e = mk()[1]`) holds it: the
                 whole lives as long as that name.  A value an arm makes (`a || len(mk()) > 1`,
                 `x ?? mk()`) is made only when that arm runs, and dies at the same end.
             ⚠ **A DROP HAS NO SAFE DIRECTION, and a cure discussion that assumes one is
             already wrong.**  For a FREE there is one: never free what might still be held,
             because a leak costs memory and a double free corrupts.  A drop's two failures
             are not ordered that way — a hook that does not run leaves the resource open,
             and a hook that runs twice closes a handle the author already closed, which is
             the author's own use-after-free.  So a change that converts one into the other
             is not progress and must not be landed as an improvement.  The cures below
             cannot "err toward the safe side while the real fix is designed": a drop's fix
             has to be RIGHT on every path, which is why `(O-Complete)`'s per-path clause and
             this rule meet so often.
             A MOVE (H-Move) hands the lease on with the value, so the structure it moved out
             of releases nothing for it at its death: a returned tuple local's droppable
             member runs its hook once, in the caller (loft#1594).  WHICH record a
             reassignment displaces is (O-Latest)'s answer — the latest assignment to the
             binding at that loop depth, never the type's deps list — and the hook runs for
             that record (loft#1362).  A closure that leaves its frame takes the release of
             its captures over, hooks included (L-CapOwn, loft#1609).
             The ARM is the scope (B-Scope), so a local a statement binds inside an `if` arm, a
             loop body, a `match` arm or a block runs its hook at that block's `}` (loft#1600),
             and a vector bound in both arms of an `if` is each arm's own, released at the end
             of the arm that ran from the backing that arm's bind filled (loft#1607).
  (H-Lease)  a structure whose type OWNS a droppable — the type declares `operator drop`, or holds
             a member that does, at any depth, or a fn field whose closure adopted a store
             (closures.md L-CapOwn: the struct's release releases it, loft#2879) — holds its
             OWN lease on the resource, and
             two structures are two drops.  A copy makes a second structure, so it takes a
             second lease (H-Copy-Lease) or is refused (H-Copy-Refuse); only a MOVE (H-Move)
             hands a value to a new owner without one.  Moving bytes without making a
             structure — a vector's growth, a keyed collection's rebalance, a store's
             compaction — is not a copy.
  (H-Move)   a MOVE is WRITTEN, never inferred: whether a position moves is read off the
             line and the declared types alone, whatever the program does after that line.
             Four positions move a value:
               - a FRESH value — a call result, a constructor, a literal — placed where it
                 is produced: bound, written into a field, element or tuple member,
                 appended, or returned;
               - a value this function OWNS — a local it bound to a fresh value, and never a
                 parameter, a member of a container, or a captured variable — placed into a
                 new structure: bound, written into a field, element or tuple member,
                 appended, or returned.  Its lifetime ENDS there: the new structure releases
                 it, and the name is SPENT (H-Spent);
               - a `return` whose every possible value is a variable this function OWNS
                 (not a parameter, not a view) or a fresh value — `return a`,
                 `return a ?? mk()` — since the function's own variables end with it;
               - a block whose value is a variable declared in that block
                 (`if c { a = mk(); a } else { … }`).
             Every other position that places an existing value into a new structure is a
             COPY.
  (H-Spent)  a name whose value has MOVED to a new owner is SPENT from the END of the
             statement that moved it: reading it is a compile-time error, and the error names
             where the value went.  Reads inside that same statement are not late — the
             members of `Named { h: c, label: c.tag }` are read before the structure is
             built, so both are reads of a value the name still holds.  A reassignment
             REFILLS the name, which is spent again only if it moves again.  On a path where
             the move did not run the name is NOT spent and still owes its release, so a move
             written under a branch is decided PER PATH — one name may be spent on one path
             and live on another, and the release must run on exactly the paths that did not
             move it.
             Where (H-Move) moved it is where a name is spent: every position H-Move lists — a
             field, an element, a tuple member, an append, a return — spends the name from the
             end of that statement, an iterator handle (G-Hold) included, so `g#next` after
             `v += [g]` is refused rather than driving a frame its holder owns (loft#2043).
             With (H-Copy-Refuse) it partitions the shapes that would release a resource
             twice: a COPY of a value the function does not own is refused where it is
             written, a READ of a name an earlier statement moved is refused here, naming
             where the value went (loft#1506).
  (H-Copy-Lease) a copy of a type that declares `operator copy(self: τ)` copies the bytes and
             then runs `operator copy` on the NEW structure, which takes its own lease there.  A
             struct, an enum variant or a collection holding such a member gets a synthesized
             copy cascade, the mirror of the drop cascade: its own `operator copy` first, then its
             members'.  The copy is then a structure the function OWNS — a local it fills is
             not the caller's record, and placing or returning it is a move.
  (H-Copy-Refuse) a COPY of a type that owns a droppable without `operator copy` — the type itself,
             or a member at any depth — is a COMPILE-TIME ERROR on the line that writes it,
             whatever the program does after that line.  A copy places a value the function
             does NOT own — a parameter, or a local holding the caller's record, since the
             caller releases it; a member of a container (`s.h`, `v[i]`, `t.0`, `mk().h`),
             since the container releases it; a loop variable or a `match` binding over one;
             a captured variable — or a name already SPENT (H-Spent), into a new structure:
               - bound to a variable as a whole value (binding.md B-Copy: `x = p`);
               - written into a field, enum payload, element or tuple member of a literal,
                 or appended (`S { h: p }`, `v += [s.h]`, `(p, 1)`);
               - returned where (H-Move) does not allow it (`return p`, `return s.h`);
               - as an operand of `??` or an arm of a join in any of those positions
                 (`x = p ?? mk()`, `S { h: s.h ?? mk() }`).  A MEMBER chosen by an arm
                 and bound to a variable is not a copy: the arm is read on its own
                 (binding.md D-bind-16), and there it is a view (B-View, `x = s.h`).
             Legal, because no second structure is made: a fresh value anywhere, a value the
             function OWNS placed ONCE (H-Move — its lifetime ends there), passing a value as
             an argument (calls.md F-ParamHeap binds without copying), a `&` bind
             (binding.md B-Ref-Alias), and a view of a member of a variable (B-View,
             `x = s.h`).  The error names the copy and what to write instead: use the value
             where it is, pass it, build it where it belongs, or return the owner — and for a
             spent name, read it through the owner it moved to.
  (H-View-Drop) a VIEW of a member that owns a droppable without `operator copy` stays a view: the
             compiler never turns it into a copy.  Disturbing its container while the view
             is still used (binding.md B-Disturb) is a COMPILE-TIME ERROR reported at the
             disturbance and naming the view — (B-Ref-Reshape), for a view the author did
             not spell with `&`.
  (H-Drop-Value) a VALUE STRUCT that declares `operator drop` declares `operator copy` as well: the
             declaration of the drop is a COMPILE-TIME ERROR without it, naming the two cures —
             give it `operator copy`, or declare it a `struct`.  A value struct is copied where
             a struct is viewed: a parameter, `self` and an operator's operands (calls.md
             F-ParamValue), a field or element read out (B-Copy) — so a type that may not be
             copied (H-Copy-Refuse) is refused at almost every use, each time at the use
             instead of at the cause.  A plain struct is passed and read in place, so a drop
             without a copy stays legal there (@C207).
  (H-Elide)  the compiler may elide a copy of a type with `operator copy` together with the drop
             of the structure the copy would have made, where @C86's transparent-link
             conditions hold.  Neither hook may rely on running for an elided copy.
  (H-Drop-Not) what only NAMES a record releases nothing: a `reference<T>` field that is
             re-pointed or ends (H-RefSet), a `&` link that ends, and a `hash`, `sorted` or
             `index` that stands beside a list of the same records — the list owns them and
             releases each once.
  (H-DropOnce) a value is released ONCE: the outermost release of a type that declares
             `operator drop` (its cascade, or the hook alone) runs at most once on a value.  No
             program calls the hook (Op-Hook), so a second one is a fault of the compiler, and
             outside a production run and a shipped build it ends the run with "a value was
             released twice" — on every backend.  Checked for a value
             that is the root record of a store of its own type; one held inline or as an
             element is not.  The record keeps its bytes until its owner frees it.
  (H-Handle) a `File` holds a resource the RUNTIME declares — the OS handle its first read
             or write opened — and every `File` record that names the handle holds a lease
             on it (H-Lease): the record that opened it, and each deep copy of a record
             that names it.  A record returns its lease ONCE, at its death: its store
             freed, re-minted in place or parked for reuse, or the record released inside
             a store that lives on — that includes, as (H-Drop) says, an overwritten
             field or element, an element taken out and a keyed collection's record, since
             the runtime releases the record's claims there too.  The handle closes when
             the last lease returns, so a `File` placed where it MOVES (H-Move) keeps the
             handle open for the structure that holds it, and a handle still open at exit
             is a residue (H-FreeAll).  A handle belongs to the process that opened it, so a
             `File` read from an image — whole, by key, or converted from another layout —
             names none, and opens the file its path names on first use.
  (H-Handle-Copy) a COPY of a structure that holds a `File` is LEGAL and takes a lease of its
             own (H-Handle): the copies share the one OS handle, and each keeps its OWN
             position — an access starts at the record's `#after`, wherever another copy
             left the handle — so a copy reads the same before or after the source's
             first read, and the handle closes when the last copy returns its lease.
             (H-Copy-Refuse) does not reach it: a copy that keeps its own position and
             returns its own lease is sound, and a refusal would turn a working program
             away for no safety it buys.
```

**In words.** A drop is not a destructor of loft-side data — the ownership model pays for
that — it is the release of something outside the program. So the question every site asks is
*"which structures hold a lease on this resource?"*, and each of them is released once, at its
own death. Copying a droppable makes a second structure, and a second structure needs a lease
of its own. A type that can make one says so with `operator copy`. A type that cannot — an outward
connection, a writable file, a database cursor, whose duplicates would share one stream and one
position — has its copies refused at compile time. Whether a line copies is read off that line
and the declared types: no later line changes it. What makes no second structure stays legal: a
fresh value placed where it is made, passing a value to a function, a `&` link, a view, and
returning what the function owns.

A call such as `a = f(a)` is decided inside `f`.  `return p` of a parameter copies a structure
the caller still holds, so for a refusing type `f` is refused there.  The loft spelling of that
idiom does not return the value: `f` writes through its parameter, which aliases the caller's.

**Why the verdict is read off the line.**  A programmer must be able to judge from the code
whether it is valid, so no later line decides what an earlier one means: made by liveness,
`x = a; send(x)` would compile and `x = a; send(x); send(a)` fail at its FIRST line
(heap-history.md § The drop rule before the copy refusal).  Liveness may still decide an
optimisation (`(H-Elide)`), never validity.  A
droppable is a corner of the language with a clean workaround in nearly every case — build the
value where it belongs, pass it, borrow it — so the strict rule costs little.  It also keeps a
library that holds a connection readable: every use of `self.db` is a borrow in plain sight, and
the one line that would duplicate it is the line the error names.

**Why a refusal, and not a moved release, a warning or a mark.**  A release moved with a copy
goes with one structure while the other still uses the handle; a mark recording which member
moved out, or a static fact deciding which copy owns, leaves the programmer guessing which
structure still works.  Refusing the copy leaves no guess: a program that compiles has one
structure per lease (DESIGN_DECISIONS.md @C121; the earlier rule is in heap-history.md).

**Conformance.** `loft-suite/rules/heap/H-Drop/139-drop-cascade.loft` (the cascade),
`a-whole-value-copy-of-a-droppable-releases-once.loft` (a whole-value copy), and
`1362-a-rebind-releases-the-droppable-it-displaces.loft` (the reassignment), identical on both
backends.  `(H-Copy-Refuse)` and `(H-Spent)` are compile-time errors (`D-heap-8`), `(H-Copy-Lease)`
runs `operator copy` on every copy a leasing type makes (`D-heap-9`), `(H-View-Drop)` is `D-heap-11`.
`tests/ownership_drop_gate.rs` classifies every generated cell under these rules and ties each
cell that disagrees to its deviation; `tests/copy_lease.rs` holds the leasing cells.  Sites: the
deaths are `scopes::displaced_drop` and `scopes::scope_end_drop`; a release moves across a copy
only where `(H-Move)` moves the value — `scopes::copy_moves_drop_from` and `copy_hands_off` for a
source the function owns, per path through the hand-off flags.

**The built-in `File` (`(H-Handle)`).**  A `File` declares no `operator drop`; the runtime keeps its
rule.  Sites: a copy leases in `Stores::copy_claims` (`lease_if_file`); a death releases in
`Stores::free_named` and the two in-place re-mints (`Stores::clear`, `OpClearVector`'s root
path) through `release_file_leases`, which walks the store from its root, in `park_spare`, and
in `remove_claims` for a record dying inside a living store; `release_file_handle` detaches the
record as it releases, so a second walk over the same bytes returns nothing twice; the exit
residue is `open_file_handles_entry`.  The C runtime releases at the same two re-mints
(`loft_database` and the root reset of `loft_vec_clear_release_body`, through
`loft_release_file_leases_hook`), and its exit residue is the count `loft_fh_live`, printed as the
same leak-report row.  Guards, both backends:
`a-file-local-moved-into-a-structure-keeps-its-handle.loft` (a moved `File` keeps its handle),
`a-file-dying-anywhere-releases-its-handle.loft` (each death releases — the leak report is
its channel) and `2897-a-file-made-by-each-pass-of-a-loop-releases-its-handle-each-pass.loft`
(a `File` re-made in place by each pass of a loop releases the one before).  `(H-Copy-Refuse)` and `(H-Spent)` reach declared droppables and generator handles
(`(G-Hold)`) only, and a `File` copy whose two structures both stay in use compiles by
`(H-Handle-Copy)`.
The two share one handle, each with its OWN position: an access starts at the record's `#after`
wherever the other left the handle (`LoftFile::place`, once per `(R-FileHold)` hold), so a copy
means the same before or after the source's first read — `a-copied-file-reads-at-its-own-cursor.loft`.

### The soundness bridge — a well-typed program never faults a free

```
  (H-Sound)   if a program is `deps`-SOUND (ownership.md O-Derived + O-Complete: every free
              it emits is on an OWNED store at its last use), then no execution reaches a
              refused free — H-FreeStack / H-FreeTwice never fire, no read observes a freed
              store, and H-FreeAll's residue is empty.  The static checker discharges the
              dynamic invariant, which is why the runtime REFUSES rather than halts.
```

**In words.** These free rules describe what a free *does* and when it *would* corrupt the heap.
The promise that a real loft program never hits a corrupting free is **not** re-checked at
runtime — it is discharged statically by [ownership.md](ownership.md)'s `deps` checker: it only
emits a free on a store the value provably OWNS, at its last use, so LIFO holds, the stack is
never freed, and nothing freed is later read.

⚠ **That discharge is only as strong as the checker's register, so READ THAT REGISTER — do not
read a number restated here.**  Open [ownership.md](ownership.md)'s own `OPEN` line and its entries
before treating a free fault here as impossible; a count copied into this file goes stale.  This doc
defines the cliff; ownership.md proves the program walks the path beside it.  The
`LOFT_POISON` harness is the empirical cross-check: it overwrites freed stores with a poison
pattern so any surviving `H-FreeTwice` / use-after-free surfaces as a corrupted read.

---

## Deviations

OPEN: **1**.  The entries the register closed, and how each closed, are in
[heap-history.md](heap-history.md).

- **D-heap-54** (`(H-Drop)`, loft#3783): <!-- doc-lint: ok --> the compiler releases a displaced record of a LOCAL only.  The old value of a
  field or an element, an element taken out, the elements of a list in a field that is emptied, and the records of a keyed
  collection that stands alone lose their hook, on both backends and without a word.

`tests/ownership_drop_gate.rs` gives every generated cell a lease verdict and ties each cell
that must release once, and does not, to exactly one open entry.

Against [operational.md](operational.md)'s D-op-1 what remains is the SAME meta-deviation,
not a heap-specific one:

- **Conformance is differential, not definitional** — the heap steps here are enforced across
  the two backends by the @PLN89 **differential oracle** (D-op-1), whose corpus deliberately
  exercises the heap-heavy areas (collections, text, keyed collections, coroutines) where the
  interpreter's store and the native generator's `DbRef` ABI use the most different mechanisms.
  A program whose heap steps diverge is caught there. This doc does not add a new open row; it
  supplies the contract the oracle's heap-touching cases are read against.
- **The lifetime side has the strongest standing proof, and it is exactly as complete as
  ownership.md's register.** The free discipline's soundness (`H-Sound`) rests on
  [ownership.md](ownership.md): its `OPEN` line is the discharge, and a path-completeness gap
  there (the shape `D-own-8` had — a Join's ownership fact true on one path only) is what
  `H-Sound` consumes. A claim about another doc's register goes stale silently, so read that
  register rather than a restatement of it here.

## Conformance

The rules are checkable directly, and every check is a program both backends must agree on:

- **Copy vs alias vs view (`H-Copy` / `H-Ref` / `H-View`)** — proven both backends: a PLAIN
  whole-value / vector bind COPIES — `c = o; c.v = 9` ⇒ `o.v == 1`; `fv = e.items; fv[0] = 99` ⇒
  `e.items[0] == 1`. An EXPLICIT `&`-bind ALIASES — `r = &v; r[0] = 99` ⇒ `v[0] == 99` (a live
  reference, @C77; the vector twin of a parameter). A STRUCT-typed projection is a VIEW —
  `c = o.i; c.v = 9` ⇒ `o.i.v == 9`; `s = v[0]; s.v = 9` ⇒ `v[0].v == 9` (a struct element of a
  vector). capabilities.md's raw-write rule encodes this: a plain-copied vector is owned, a
  `&`-aliased or parameter-rooted vector is host (D-cap-3 follows the dep chain), a struct is a
  possible host view.  The guard: `loft-suite/rules/binding/B-Copy/201-bind-copies-projection-views.loft`, which
  reads every SOURCE back after the write (an unread source cannot tell a copy from an elided
  one), on both backends.
- **An elided copy is unobservable (`H-Elide`)** — a copy off a parameter is elided only where
  no write can reach a store the caller holds while the copy lives.  An aliasing parameter, a
  view of one, a closure capture, a function reference and a generator's suspension each keep
  the copy (`use_analysis::caller_stores_stable`), and an elided copy skips its `operator copy` and its
  drop together.  Guards: `tests/copy_lease.rs`
  `an_elided_copy_reads_its_own_value_when_the_callers_store_is_written` (the value, with
  controls that still elide) and `an_elided_copy_skips_its_hook_and_its_drop_together` (the
  hooks), on both backends.
- **The soundness bridge, on both backends (`H-Sound`, `H-FreeAll`)** — `tests/heap_sound.rs`
  runs each cell on both backends under `LOFT_POISON`, with either `LOFT_STRICT_STORES` (no slot
  is reused, so a read of a freed store is named and a store left at exit fails the run) or with
  slots reused and the exit leak check (the only way to see a free decided by a slot NUMBER a
  newer store now carries).  Its cells are the shapes that read or leaked a store on `--native`:
  a caller's buffer released by a rebind or an adopt, a loop buffer kept while a binder frees
  its store, a store handed up through a generic instance, a vector buffer bound to a forwarding
  call, a lifted result beside a value record, a copied result later rebound, and a minted store
  in a reused slot.  The nightly `native-poison` job sweeps the `--native` corpus the same way.
- **A disturbed view materialises (`H-Materialise`)** — a removal, a re-key, a reassignment and
  a GROWTH of the container while the view is live take the copy step, in this frame
  (`loft-suite/rules/binding/B-Disturb/growing-or-emptying-a-vector-ends-the-places-inside-it.loft`) and one frame
  down (`tests/scripts/164-callee-disturb.loft`, every cell paired with its inline twin).
- **Null/OOB continue (`H-ReadNull` / `H-Index`)** — reading a field of `nullref`, or `v[i]`
  with `i ≥ len(v)`, is **null** and the program continues; it never halts (operational.md
  @C80, extended to the heap).  The negative half of `H-Index` — an index counts from the END
  at EITHER layout — is `loft-suite/rules/heap/H-Index/1669-a-negative-index-removes-from-the-end-at-either-layout.loft`;
  no guard is dedicated to the read's null answer itself, which every `??` cell in the corpus
  exercises without naming it.
- **Null/OOB write is a no-op (`H-WriteNull` / `H-WriteOOB`)** — `v[9] = x`, `v[i] = x` with
  `i < -len` or `i` the integer null, `v[9].f = x`, `e = v[9]; e.f = x` and a keyed miss
  `h[7].f = x` change nothing (value, length, neighbours), a literal written there is
  released, and a negative `i ∈ [-len, -1]` LANDS at the element from the end; identical on
  both backends and on every native fast path —
  `loft-suite/rules/heap/H-WriteOOB/a-write-to-a-place-that-names-nothing-lands-nowhere.loft`.
- **Parameter-root write escapes, local-root write does not (`H-Write` / `H-Copy`)** —
  `fn f(v: vector<integer>) { v[0] = 99 }` mutates the caller's vector (`orig[0] == 99`);
  binding first, `fn f(v) { c = v; c[0] = 99 }`, does not (`orig[0] == 1`). This IS the
  capabilities raw-write boundary.
- **Free discipline (`H-Free*`)** — the `LOFT_POISON` suite + the ownership fuzz gate are the
  standing falsifiers: any `H-FreeTwice` / use-after-free / out-of-LIFO free surfaces as a
  poisoned read or a leak-count mismatch. The register that guarantees they never fire is
  [ownership.md](ownership.md)'s — read its own `OPEN` line rather than a restatement here.

D-op-1's falsifier applies here too: any program where the interpreter and `--native` diverge
on a heap step is the definitional error, and this doc is the definition it fails against.
