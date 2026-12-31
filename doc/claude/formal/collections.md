<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/collections.md — collection kinds, indexing & slicing (strict) · **SCOPE**

> **STATUS: SCOPE (2026-07-10).** This is the *scoping* pass, not the finished rules. It
> inventories the shipped behavior of loft's collection kinds — `vector`, `hash`, `sorted`,
> `index`, `spatial` (`Radix`), `trie` — and the shared index/slice surface, names each rule with its
> intent + anchor, and lists what must be **both-backends-verified** before the rules graduate to
> the normal `## Rules` / `## Deviations` form at **0 deviations**. This is **describe-SHIPPED-
> behavior** mode (the usual `formal/` discipline — the opposite of the spec-first @PLN35 work).
>
> **Why this doc exists.** `spatial` shipped (PR #550) into an area the formal spec never covered:
> the collection **type formers** aren't in [types.md](types.md), and **indexing/slicing** is
> nowhere. Today the only keyed-collection rule is [concurrency.md](concurrency.md)'s `C-Order`
> (hash bucket-walk under `par`) plus passing mentions in [calls.md](calls.md) / [capabilities.md](capabilities.md).
> This doc closes that gap. It also firms up the ground [matching.md § PEG patterns](matching.md)
> (@PLN35) stands on — its pattern cursor reuses the same slice/`⟨i, src⟩` surface.

---

## 0. The shared slice mechanism (the load-bearing structural fact)

Slicing is **one type-directed mechanism**, not per-structure code. The index/slice parser
(`src/parser/fields.rs`, the `[...]` dispatch at ~`:660-717`) branches on the receiver type into
**two families** with different result kinds:

| family | receiver | form | result | anchor |
|---|---|---|---|---|
| **Value slice** | `vector<T>`, `text` | `v[a..b]` `[a..=b]` `[a..]` `[..b]` | a **fresh sub-collection VALUE** (`vector<T>` / `text`); bounds clamp | LOFT.md:1203-1206, :790-813; fields.rs:670-679 |
| **Keyed range-slice iterator** | `sorted`, `index`, `spatial`(`Radix`), `trie` | `c[lo..hi]`; spatial `c[(x,y)..(x,y)]` / `[(x,y)..]` / `[(x,y)..:n]`; trie `c[pre..]` | a **`for`-only iterator** (`Value::Iter`) over the raw KEY interval — **not a value** | fields.rs:688-717, :1228 (`D-key-1`), :779 (trie); STDLIB.md:277-281 |

`hash` has **point lookup only** (`h[key]`) — no order ⟹ no range slice. `spatial` is the
**multi-axis (tuple-key, Morton) instance** of the keyed-range-slice family; nothing about slicing
is spatial-specific except the tuple key and the Morton interval. `trie` is the **single-`text`-key
instance**, whose range is a PREFIX rather than a scalar interval (`parse_trie_slice`; a trie never
reaches the generic scalar-range branch). This split is the doc's spine.

---

## 1. Rule inventory (labels + intent; each grounded in shipped behavior)

### 1.1 Collection kinds & type formers — `Col-Type` (some land in [types.md](types.md))

```
  (Col-Vec)     vector<τ>                     ordered, 0-based integer index; the only value-sliceable collection.
  (Col-Hash)    hash<T[k…]>                   O(1) point lookup by key; iterates in KEY order (Col-Order);
                                              no range slice.
  (Col-Sorted)  sorted<T[k…]>                 a sorted vector of records; KEY-ORDERED iteration + range slices.
  (Col-Index)   index<T[k…]>                  a B+tree of key parts and record numbers in an arena of its
                                              own (@C147): O(log n) lookup, KEY-ORDERED iteration + range
                                              slices, O(1) len, no copy of a record on insert or removal,
                                              and nothing written into the record (@C145).
  (Col-Spatial) spatial<T[a]> / [a,b] / [a,b,c]   1–3 coordinate axes (MAX_AXES=3), Morton/Z-order radix tree;
                                              the runtime Parts variant is `Radix`.  integer-not-null coord keys;
                                              negative coords via offset-binary (signed axes order like sorted).
  (Col-Trie)    trie<T[k]>                    a radix tree over ONE `text` key field: exact lookup, KEY-ORDERED
                                              iteration, and a PREFIX slice — the operation the kind exists for.
                                              Every text is its own key: a key's bytes order as bytes, so a
                                              key and the same key with trailing NULs are two keys and the
                                              shorter comes first.  An absent key (`text?`, or a null text)
                                              is held in a slot of its own: first in a walk, found by an
                                              exact lookup, and in NO prefix slice — an absent text begins
                                              with nothing (`(E-NullArg)`).
                                              Shares `radix_tree` with `Radix` and nothing above it: `Radix` is
                                              GEOMETRIC (Morton interleave, boxes, nearest) and none of that
                                              means anything for a word, which is why `spatial` is not spelled
                                              `radix` at the surface.
```
**The one NOT-NULL key is the kind that keys on something other than the value.**  A spatial
interleaves its axes into a Morton code, and an absent coordinate has no position on the curve,
so it refuses a `?` on an axis at the declaration, naming it.  A trie walks the BYTES of its key
and an absent text has none either, but the trie keeps it apart from the bytes — in its own slot,
ordered first — so it admits a `?` key as the VALUE-keyed kinds do: `hash` keys on the value,
where an absent key is a value like any other, and `sorted` and `index` order by it, where
`(L-Null)`'s in-band sentinel puts an absence first, below every present key
(`loft-suite/attic/scripts/1429b-the-kinds-that-do-hold-an-absent-key.loft` measures those, and
`loft-suite/rules/collections/Col-Trie/2241-…` the trie's).  The kind test peels the `?` before
asking whether a key is a text: a `text?` is a text in the same four bytes, and must not pass for
"not a text" and take a spatial AXIS' place.

```
  (Col-Key)     a key field of hash / sorted / index has an IMMUTABLE VALUE type: a scalar
                (integer, float, single, text, character, boolean), a plain enum (a
                discriminant with no fields), a tuple whose members are all of these — or `?`
                of one.  A struct, a value struct, an enum variant with fields, a vector or any
                collection is REFUSED at the declaration, naming the field; a tuple is refused
                naming its first such member; `?` of a refused type is refused with it (`Dt?`),
                and a multi-key with one such field is refused at that field.
```
**Why: structs are mutable and keys are not** (owner).  A key decides where a
record sits — its bucket, its place in the order — and a key whose content can change under it
would have to move the record it keys, which nothing does.  So the rule is permanent, not a
form reserved for later.  The cure the refusal names is the shape every working program already
has: key on a scalar field the record carries (`hash<Event[ms]>`, looked up by `d.ms`).  The
plain enum, the tuple and the payload enum are applications of that reason (loft3, within the
owner's rule): a plain enum is a value with no fields, a tuple of values is a value, and a variant
with fields is a record.

*Anchors:* `Parser::check_key_is_value` / `mutable_key_part` (`src/parser/definitions.rs`),
asked from the `hash`, `sorted` and `index` arms of the type parser;
`loft-suite/rules/collections/Col-Key/a-key-field-is-an-immutable-value.loft` and
`…-a-struct-key-field-is-refused.loft`.

*Anchors:* `Type::{Vector,Hash,Sorted,Index,Radix,Trie}` (src/data/types.rs); DATABASE.md:693,:704; spatial
surface loft-suite/attic/scripts/48-spatial-construct-free.loft; trie `Parts::Trie` (database/mod.rs:194) + @PLN134. **To decide when writing:** which formers
live here vs in types.md's former list (recommend: types.md gains the one-line formers; collections.md
owns their *operations + order*).

### 1.2 Construction, insert, length — `Col-Cons` / `Col-Insert` / `Col-Len`

```
  (Col-Cons)    c: <kind><…> = []             empty-literal construction (all kinds).
  (Col-Insert)  c += [ rec, … ]               append/insert a record; keyed kinds place it by key.
                A record whose key is already present REPLACES the one there at `hash`, `sorted`,
                `index` and `trie` (@C68), so a key names at most one record.  `spatial` keeps both:
                two records may share a point, a point lookup answers one of them and a box
                answers every one.  What a replace does to a walk running over c: iteration.md's
                I-Resume for a sorted and an index, its I-Snapshot for a hash and a trie.
  (Col-Insert-Absent)  c: <kind><…>?  holding null,  c += [ rec, … ]
                ⟹  c is first instantiated with its default — the empty collection — and the
                records are then inserted exactly as (Col-Insert) says.  No diagnostic: to an
                insert, an absent collection and an empty one are the same place, so this is a
                DEFINED semantic and not a discharge the author forgot.  It is the ONE write
                that applies types.md (N-Default) implicitly (owner ruling 2026-09-07, loft#1434).
  (Col-Concat)  a + b  over  vector<τ>         a NEW vector: a's elements, then b's.  A value
                wherever an expression stands — an argument, a field's value, a return, a
                tuple member, the operand of a postfix (`(a + b).len()`, `(a + b)[i]`) — and
                neither operand is changed.  An operand literal written in a field's
                destination (`S { v: [1] + b }`) is that destination's first part.
                τ is ONE type: operands of unlike elements are refused, as `a += b` refuses
                them, since the elements are copied as bytes.  An operand literal on the right
                is a `vector<τ>` of the left operand (`f + [7]` is a list of floats).  A
                `vector<τ?>` on the left takes a `vector<τ>` where the two store an element
                alike (every τ but a record); a `vector<τ>` takes no `vector<τ?>`
                (`tests/scripts/a-sum-of-vectors-is-of-one-element-type.loft`).
  (Col-Len)     c.len()                        element count; O(1) (verified O(1) for spatial).
                An ABSENT collection counts 0 at every kind — a `<kind>?` handed to `len` is
                `(N-Store)`'s store (a warning), and 0 is the one value @C80 leaves it.
```
*Anchor:* loft-suite/attic/scripts/48-spatial-construct-free.loft (construct/append/len);
`rules/collections/Col-Concat/` (the concat in every expression position, both backends).

**An absent destination is instantiated, not refused (`Col-Insert-Absent`).**  `s.items:
vector<It>?` holding null and then `s.items += [x]` leaves `s.items` holding `[x]`; a local, an
element or a parameter of a nullable collection type behaves the same, and so does every keyed
kind (loft#1213 is the keyed FIELD half of it).  So does a LINK to a null local (a `&τ?`
parameter, `c = &a`, a closure capture) and a local set back to `null`: each reaches the same
slot, which the local is given, marked absent, before it is shared or re-nulled
(`loft-suite/attic/scripts/c118-an-append-reaches-an-absent-collection-through-a-link.loft`).  This is deliberately the opposite answer from
iteration: a `for` over a nullable collection is refused until discharged
([iteration.md](iteration.md)), because a loop body binds a dense element and the only way
there is an unwrap, while an insert has no such binding — its only question is *which store*,
and an absent collection has exactly one sensible answer to it.  Where an absent collection field comes from, and why the case is kept rather than
refused: nearly every path in a program starts a collection EMPTY, so the one producer of an
absent one is DECODING — a JSON document whose key is missing leaves a `vector<It>?` field
null, and the first thing the program then does with it is add to it.  Requiring
`s.items = s.items ?? []` before every such append would bill every decoder's consumer for a
distinction the insert cannot even observe.  The type of `c` is unchanged
by the append (still `<kind><…>?`); what changes is the value it holds.  Measured on both
backends before it was ruled (`n: vector<It>? = null; n += [It{…}]; len(n) == 1`), and the
refusal alternative is declined in [DESIGN_DECISIONS.md @C118](../DESIGN_DECISIONS.md).

**What `Col-Insert`'s source may BE, and what it may not.** The rule is written over one
spelling, `c += [ rec, … ]`, and three source shapes satisfy it: the collection ITSELF (for a
vector, concatenation), ONE element, and a `vector` OF elements (which a keyed kind places one
by one — loft#1159).  Anything else is not an insert at all and is refused, by
[types.md](types.md) `C-Only`: `⤳` is the only implicit coercion, so a value the collection
cannot hold has no reading here.  A source that IS holdable but is spelled another way is
still an insert — [types.md](types.md) `C-Var` makes a VARIANT one element of a vector over
its enum, and a nullable record reaches a keyed kind as `Reference(d)` and a vector as the
synthetic `Enum(d, true, …)`, which are two spellings of the same element and not two
questions (loft#1215, loft#1221).

Two source shapes the rule deliberately does NOT license, each with its own answer:

  * **a whole KEYED collection into another of the same type.**  `Col-Insert` is about records
    joining a collection and says nothing about merging two, so this is refused rather than
    implemented.  Not a permanent decision — the rule could grow a merge — but silence was
    never one of the options, and it is what shipped until loft#1221.

    What it did instead of merging is the reason refusing is rule-CONSISTENT rather than merely
    safe: at a keyed FIELD it emitted no write at all, and between two keyed LOCALS it REBOUND —
    the IR is a plain `b = a`, so the destination is repointed at the source's store and takes a
    dep on it.  From an empty destination that is indistinguishable from a successful merge;
    from a populated one the destination's own records are gone, and mutating the source
    afterwards moves the destination.  No rule in this document admits an aliasing rebind, and
    `(T-Cons)`'s independence requirement for a keyed tuple element says the opposite — so the
    behaviour was not an unwritten merge waiting to be documented.  A real merge would have to
    walk the source and insert each record with the dedup `Col-Insert` already performs; there
    is no such copy anywhere in the language today, which is what `tuples-history.md`'s
    `D-tup-4` keyed half has been waiting on (loft#1230).
  * **a bare element into a VECTOR.**  Legal by this rule and refused by @PLAN52's ambiguity
    rule instead: `vector<vector<T>> += vector<T>` is both "push one element" and "concatenate",
    so the brackets are required for every element type, not only the ambiguous ones — and for
    every SPELLING of an element type.  A `τ?` source is one, because [types.md](types.md)
    `N-Opt` gives it τ's storage plus one reserved null: nullability does not decide whether a
    bare element is ambiguous with a concat.  Asked unpeeled, `d.c += n` on an `integer?` was
    accepted where the dense `d.c += 9` is refused, which made the `?` spelling of a statement
    more permissive than the plain one (loft#1223).

### 1.2a Keyed assignment — `Col-Assign` (the SUBSCRIPT names the key)

```
  (Col-Assign)  c: <keyed kind><T[k₁,…,kₙ]>,  c[s₁,…,sₙ] = v   (every key given)
                ⟹  a COPY of v is placed under (s₁,…,sₙ): any record already there is
                replaced, and the copy's key fields are written to s₁,…,sₙ before it is
                linked.  Afterwards c[s₁,…,sₙ] reads the copy back; v itself is untouched.
                v's own key fields do not choose the place — they are overwritten on the
                copy.  So c[5] = c[30]; c[30] = null MOVES the record from 30 to 5.
                A NULL v (an absent lookup, a `T?` that is null) leaves the place reading
                null, as `c[k] = null` does (Col-Remove): the record under (s₁,…,sₙ) is
                removed, and an absent key stays absent.
                THROUGH A LINK, e = &c[s₁,…,sₙ]; e = v  is the same write at the
                element the link names: v is copied INTO that record and its key fields
                stay s₁,…,sₙ — the fields a write through the link may not change — so
                the link still names the element under its key.  A `&` parameter the
                callee writes whole cannot know its place is keyed: such a link is refused
                as its argument (@C186).
```
*Anchor:* `database/search.rs::set_keyed` (`insert_keyed_copy_at`, `keys::set_key`), both
backends — the subscript's keys ride the op exactly as `OpGetRecord`'s do; through a link
`Parser::keyed_link_write` (`src/parser/collections.rs`, switch `LOFT_NO_KEYED_LINK_WRITE`) and
the call refusal `keyed_link_refusal` (`src/scopes/nested_ref_args.rs`).  Guards
`loft-suite/rules/collections/Col-Assign/a-keyed-assignment-places-its-record-under-the-subscript.loft`,
`…/a-whole-write-through-a-link-to-a-keyed-element-keeps-its-key.loft` and
`…/a-link-to-a-keyed-element-handed-to-a-callee-that-writes-it-whole-is-refused.loft`.

**Why the subscript, and not the record's own key field (owner ruling 2026-09-28,
loft#1716).**  Until then the subscript was parsed and dropped: `c[5] = K { key: 9 }` landed
under 9, left `c[5]` untouched, and the move spelling above DELETED the record — a write
landing at a place other than the one it names, which no rule admits.  `(Col-Lookup)` makes
`c[k]` the record whose key is `k`, and an assignment to a place must leave that place reading
the value written, as `v[i] = x` does.  A refusal was not available: a mismatch depends on
values, so it cannot be judged from the line, and @C80 rules out a runtime error.  Re-keying
the COPY re-keys nothing that exists, so this does not collide with `(B-Ref-Reshape)`, which
refuses re-keying a LIVE element (`e = &c[30]; e.key = 5`).  A value that lives inside the
collection (`c[5] = c[30]`, `c[30] = c[30]`) is read before the collection moves under it.

### 1.2b Removal — `Col-Remove` (a vector RENUMBERS; a keyed kind does not)

```
  (Col-Remove)      v.remove(i)  ·  v#remove  ·  c[key] = null  ·  e#remove
                    delete one element.  The two kinds differ in what happens to the OTHERS:
  (Col-RemoveDense) a VECTOR stays DENSE.  Removing index i shifts every later element down
                    one, so len decreases by 1 and every position after i is RENUMBERED.  There
                    are no holes and no tombstones: index j > i now names what was at j+1.
  (Col-RemoveKeyed) a KEYED kind (hash / index / sorted / spatial / trie) removes BY KEY, and every
                    other key stays reachable and unchanged — keys are not positions, so nothing
                    is renumbered.
                    A removal a locked store discards (heap.md H-WriteLocked-Whole) removes
                    nothing and renumbers nothing; a walk's `e#remove` that was discarded
                    continues with the NEXT element, so the walk still visits each element once.
                    What a removal does to a walk running over the collection: iteration.md's
                    I-Remove for the walk's own `x#remove` and a cursor's `it#remove`, and its
                    I-Position, I-Resume and I-Snapshot for a removal by any other route.
```
*Anchor:* loft-suite/attic/scripts/200-vector-stays-dense.loft (density); measured for the keyed kinds —
`s[30] = null` on a `sorted<Elm[key]>` leaves `s[10]` and `s[50]` intact.

**Why this rule is load-bearing beyond collections.** `Col-RemoveDense` is exactly what makes a
held element reference go stale: a reference names a POSITION, and a removal renumbers positions,
so a reference taken before the removal names a different element after it. That is the fact
[binding.md](binding.md)'s `B-Disturb` / `B-Ref-Reshape` and [heap.md](heap.md)'s `H-Materialise`
rest on, and it is why density is a *contract* rather than an implementation detail: a
hole-punching vector would keep references valid and was decided against (@PLN130 F3) because
every read would then pay for the check.

### 1.3 Point lookup is nullable — `Col-Lookup` (reuses [types.md](types.md) `τ?`)

```
  (Col-Lookup)  Γ ⊢ c[key] ⇒ τ?              a keyed point lookup is NULLABLE — an absent key yields the
                                              null record (P285), discharged by `?? d` / `match` like any τ?.
```
*Anchor:* `fields.rs::wrap_keyed_lookup_nullable` — the ONE home both keyed arms
(`Hash|Radix|Trie`, `Sorted|Index`) call, which wraps the element type `Optional` for a POINT
lookup.  A RANGE slice (spatial box, trie prefix) answers the collection for an enclosing `for`
and takes no `?`: iterating one is total.  ⚠ **Point-ness is DERIVED, never asserted, and the
third slice spelling is why.**  Beside the spatial `(` and the trie prefix — both decidable from
the SHAPE before `parse_key` runs — a `sorted`/`index` subscript becomes an iterator INSIDE
`parse_key`, for a PARTIAL key (`m[1]` on a two-key index, rewritten `m[1..=1]`) and for the
`..` range form.  The `Sorted|Index` arm once asserted the opposite in a comment (*"no RANGE
form here, so every arrival is a point lookup"*) and wrapped both; the cost was not a wrong type
but a lost REFUSAL — `d.m[1] = null` stopped being *"Cannot assign null to a partial-key
lookup"*, while the partial-key READ stayed diagnosed, so the file read as covered.  Both arms
now ask `!matches!(code.unspan(), Value::Iter(..))`: the value `parse_key` produced answers for
every slice spelling at once, where a type test answers for none of them.
The `expr_not_null` clear beside it is the LINT half
and enforces nothing — it was this rule's anchor until loft#1450, which is how `OPEN: 0` could
read green over a live gap (`D-col-lookup`, closed).  The RECEIVER-absent case is a separate
rule, typed at `parse_index` (`@FR-N-Domain`).  Mirrors types.md `(N-Index)` for `v[i]`.

### 1.3b One field, one decode — `Col-Axis`

```
  (Col-Axis)    a key or coordinate field's VALUE is the one its DECLARED type decodes — layout.md
                `(L-Narrow-Decode)`, of which this is the KEYED refinement.  The kind of collection
                asking does not change what the bytes mean, and neither does the storage asked
                (resident `Store` or paged image), so a lookup answers a record for exactly the
                keys its own iteration yields.
```
*Anchor:* `keys::compare_ref` / `keys::get_key` / `keys::hash_key` (`src/keys.rs`) for the
value-keyed kinds; `radix_db::axis_i64` + `paged_reader::PagedSpatial::axis_value` for `spatial`.

**Arity is part of the key.** A point lookup supplies every field the declaration names, and
a SHORT key is refused — at `hash`, at `spatial` and at `trie`.  `index` and `sorted` are the
exception and not a hole in it: a partial key there is a real operation, rewritten to
`c[k..=k]` and iterated, refused only in a VALUE position.  A `spatial` is not that case even
though its Morton code has prefixes — a Z-order prefix is a QUADRANT, not a 1-D range — and a
raw Morton-code subscript is not a surface this doc admits: `(Col-Trie)` shows what it looks
like when a kind's own operation IS admitted (*"a PREFIX slice — the operation the kind exists
for"*), while `(Col-Spatial)` names axes and an internal representation and nothing more.  An
implementation detail is not a surface.  Stated as the COMPLEMENT of the iterating kinds, so a
kind added to the language refuses by default — the cost of an omission here is a lookup that
answers `null` from a malformed key, which no reader can tell from a genuine miss (loft#1457,
`1457-…` and `1457b-…`).

**In words.** A key's bytes are not its value. `(L-Narrow-Decode)` states that for every narrow
slot; what this rule adds is that a KEY is no exception, and that `Key::start` is where the
descriptor carries the minimum so a reader can undo it. It exists because a reader that
re-derives the decode instead of reading `Key::start` gets a different code for the same record
than the writer produced — which does not present as an error, but as `c[k]` answering `null` for
a record `for x in c` yields (loft#1431, the two `spatial` readers, where `u8` and `integer`
stayed correct because their bias is zero).

`(Col-Axis)` is about the DECODE only. Which values an axis may take is `(Col-Spatial)`'s
integer-not-null, and the 4-byte arm's signed/unsigned split is a storage-schema question one level
down (loft#1437).

### 1.4 Iteration order per kind — `Col-Order` (EXTENDS [concurrency.md](concurrency.md) `C-Order`)

```
  (Col-Order)   for x in c { … } visits in a per-kind ORDER, identical on both backends:
                  vector  → index order 0,1,2,… (iteration.md I-For)
                  hash    → KEY order, via the ordered snapshot the walk builds for it
                            (its `par` walk, and `unordered(h)`, take the SLOT-order one —
                            concurrency.md C-Order, Col-Unordered below)
                  sorted  → key order
                  index   → key order (its leaf chain)
                  spatial → Morton / Z-order
                  trie    → key order (lexicographic over the text key)
                KEY order is the order `<` answers on the key (operational.md E-NullArg): a null
                key FIRST — a `text` null before `""` — and last under a descending key, for every
                key type.  A stored `sorted` / `index` keyed by a `float`, `single` or `text` says
                so in its layout identity, so an image written in an earlier order is converted on
                load (DATABASE.md § the store upgrade).

  (Col-Unordered)   for x in unordered(c) { … } visits every element of c exactly once, in an
                    order the program leaves to loft.  For a hash it is SLOT order: ascending
                    by the arena index each entry was handed out at, so the key sort is skipped.
                    That order is FIXED — a function of the inserts and removes that made the
                    table, never of its seed — so two tables built alike walk alike, a copy
                    walks as its source, and a run repeats on both backends.  It is not
                    insertion order: an insert after a removal may take the removed slot.
                    A hash that holds a store RECORD as an entry — a linked type's entries
                    (Col-Inline's `linked` fact), or one handed in already built — has no
                    arena index for it, and walks in KEY order instead (Col-Order): a record
                    number follows the allocator, which no two backends share.
                    Every other kind already walks without a sort, and keeps its Col-Order
                    order.  The walk reads the same snapshot as the ordered one, so what the
                    body may do to c is what an ordered walk allows.  A range or a text is
                    refused: its order is its meaning.  (@C151)

  (Col-Order-Sign)  a `-` on a key field is applied by the COMPARATOR and by nothing else, so
                    exactly once.  The stored form (a B+tree, a sorted vector) is
                    therefore already in the declared order, and every reader walks it FORWARD:
                    no consumer of an ordered collection re-reads `keys[i].type_nr` to decide a
                    direction, and the iterator's reverse bit carries one fact only — did the
                    caller write `rev(...)`.  It follows that a range names its bounds in the
                    COLLECTION's key order (`ix[from..till]` starts at `from` and walks toward
                    `till` whichever way the keys are declared), and that `sorted` and `index`
                    answer identically for the same declaration.
```
*Anchor:* concurrency.md `C-Order` (hash); STDLIB.md/DATABASE.md (spatial Morton). **This is the
divergence-prone rule** (interp store-walk vs native emitted loop) — the whole reason the area needs
pinning. `C-Order` already states the hash edge; `Col-Order` generalises it to every kind.

**The hash line read the opposite of the rule it cites, and of what ships, until 2026-09-06.**
It said *"UNSORTED bucket walk (no key order) — the C-Order decided edge"*, and the edge
`C-Order` actually decides is the other one: the SEQUENTIAL walk is key-ordered and only the
`par` walk gives that up, "because the parallel queue has no use for key order". Measured on
both backends: a `hash<E[id]>` filled 49 down to 0 iterates 0,1,2,…,49, a `hash<E[k]>` on text
iterates alphabetically, and the same collection under `par(…, 4)` comes out scrambled. The
parser builds the ordered snapshot that makes it so (`parse_for`'s `hash_scratch`, an O(n log n)
key sort for a hash and nothing for a radix, which is already ordered), and LOFT.md and
STDLIB.md both describe it — *"hash iterates via its internal ordered index"*. So this was a
transcription inverted in one place, not a rule the code had drifted from: the code, `C-Order`
and the user-facing docs already agreed, and only this line dissented. Found in the
`@FR-Col-Order` walk (QUALITY-history.md B8g).

`Col-Order-Sign` is the half that was violated rather than merely unpinned. `index` applied the
sign a second time in two places — the iterator bit (`fill_iter`) and the range-cursor bound swap
(`tree::range_cursors`) — and reversing a total order twice is the identity, so every query on a
descending `index` answered the exact reverse of its declaration. One key hid it (`[-nr]` reversed
reads as `[nr]`); two keys did not, because `[-nr, key]` reversed is `[nr, -key]`. `sorted` never
carried either site, which is why it stayed correct and is the oracle a guard pairs against
(loft#1267).

### 1.5 Value slices (vector / text) — `Slice-Value`

```
  (Slice-Value)  v[a..b] / v[a..=b] / v[a..] / v[..b]  yields a FRESH sub-collection value:
                   vector<τ> → a fresh vector<τ> (H-Alloc); text → a text substring.
                 Bounds CLAMP: a partial-OOB slice returns the in-range part; a fully-OOB slice ⟹ [].
                 A NEGATIVE bound counts from the END — `size + bound`, floored at the start, so
                 v[-2..] is the last two and v[-99..] is the whole value.  EITHER end, BOTH kinds.
                 A reversed range (after that normalisation) ⟹ [].
                 `..` is end-EXCLUSIVE, `..=` end-INCLUSIVE.  (Index vs slice asymmetry for text:
                 v[i] ⇒ character, v[i..j] ⇒ text.)
                 The SUBJECT is evaluated EXACTLY ONCE.  A slice reads it for the length and
                 again for every element, so a subject with an EFFECT — a call, or a `??` / `?`
                 default arm that BUILDS a value — is named first and every read goes through
                 that name.
                 The value is owed at EVERY vector-typed position, not only a bind: an
                 argument, a return, a block tail, a struct field's value, a literal's
                 element and either operand of a vector `+` (`v[..-1] + [x]`, `(Col-Concat)`)
                 take the slice as the fresh vector a bind would make of it
                 (`Parser::iterator_as_vector`, one home).  A scalar-element slice is
                 copied in ONE block (`OpSliceVector`, `Stores::vector_slice`); any other
                 element kind is copied element by element; both are the same fresh value.
                 On a READ-ONLY source — a FOREIGN store (a mapped file, a library's
                 buffer) or a view of one — the fresh value bound to a local that OWNS its
                 backing store is a VIEW: that store serves the span of the source's bytes
                 under the same header contract (`OpSliceView`, `Stores::vector_slice_view`,
                 `Store::foreign_span` → `Store::make_foreign`), no copy, read-only like its
                 source, alive for as long as the local is bound (the span shares the
                 owner).  Every read answers what the copy answers; the ONE observable
                 difference is that the copy takes a write and the view refuses it with the
                 foreign refusal, whose cure is the bind `w = view` (B-Copy).  An append, an
                 argument, a field value and a return keep the copy: their store holds more
                 than the one vector.  `LOFT_NO_FOREIGN_VIEW=1` copies everywhere.
                 A `#native` bridge's whole vector answer bound to a local is the same
                 view (`OpAdoptVector`, `Stores::vector_adopt`; the answer is a foreign
                 store when the library handed its buffer over,
                 `loft_ffi::LoftStore::foreign_vector_from_owned`), and a foreign vector
                 HANDED to a bridge as an argument is copied for the call
                 (`Stores::bridge_args`): a cdylib reads a vector by pointer arithmetic
                 on the one store it is given.  For the same reason every OTHER heap
                 argument — a vector or a record — that lies in another store than that
                 one is deep-copied into it for the call, by its type, and written back
                 over the original after the call when its parameter is not `const`
                 (`Stores::bridge_copy_in` / `bridge_move_back`, the C's
                 `loft_ffi_move_in` / `loft_ffi_move_back`): `cat(v, w)` of two locals
                 concatenates the two, as a call of a loft function does.
```
*Anchors:* LOFT.md:1203-1206, :790-813; clamp behavior plans/25-nullable-sequences/README.md:234;
negative bounds LOFT_DATA.md § Vectors (@P384) + STDLIB.md § text slice.
**To verify when writing:** the exact clamp values on both backends; freshness (a value slice is
independent of the source — cross-link heap.md H-Alloc / iteration.md I-Comp).

> **`size` is the unit the bound counts in, and the two kinds count different things.** A
> `vector<τ>` bound is an ELEMENT index; a `text` bound is a BYTE offset (`size(s)`, not the
> character count `len(s)`), so counting from the end counts bytes and the boundary snap under
> it decides which character you get — `"héllo"[-4..]` lands inside the two-byte `é` and answers
> `"éllo"`. That is the same units split `char_slice` exists for (STDLIB.md), and it is why the
> negative bound is spelled `size + bound` here rather than `len + bound`.
>
> **The `from` end was the half that did not hold.** Until 2026-09-07 a text slice normalised
> only its `till`: `s[-2..]` answered `""` where `v[-2..]` answered the last two, on both
> backends, with `s[..-1]` right beside it — three implementations of one operation, and the one
> that had it right (`ops::sub_text`, which INTERNALS.md documents as end-relative on both ends)
> was the unused one. Pinned by `loft-suite/rules/collections/Slice-Value/a-negative-slice-bound-counts-from-the-end.loft`,
> which reads every text cell against the vector cell for the same bound.

> **The subject's evaluation count is part of this rule because leaving it out was silently
> wrong.** Until 2026-09-13 the BOUNDS were hoisted — `parse_in_range_body` says "evaluated
> once" about them in so many words — and the subject was not: `src(c)[0..2]` called `src`
> **four times** on both backends, and a slice of a discharge default rebuilt that default's
> work-ref store per read, the second build re-minting the store IN PLACE while the previous
> view of it was being freed, so the length write landed in a freed store (loft#1521, visible
> only under `LOFT_STRICT_STORES=1`).
>
> Neither the rule nor the mechanism had to be invented. The principle is written one construct
> over, in [operational.md](operational.md)'s `(E-Asgn-Compound)` — *the place evaluates exactly
> once* — for exactly this hazard: *"if one of them is side-effecting or divergent … the read
> and the write land on different slots — a plausible-looking, silently wrong result with no
> error."* And `Parser::is_repeatable_place` is the shared answer to *"is repeating this
> free?"*, already used by the nullable-slot read for the same reason; a variable and a
> projection chain ARE free to repeat, which is what keeps the ordinary `v[a..b]` from gaining a
> name or a copy. Pinned by `loft-suite/attic/scripts/1521-a-slice-evaluates-its-subject-once.loft`, whose
> first cell is an evaluation COUNT and so fails on the parent with no instrument armed.

### 1.6 Keyed range-slice iterators — `Slice-KeyedIter` (`D-key-1`, the shipped decided edge)

```
                 FRESH is the value's SEMANTICS, not its representation: a slice no
                 one can tell from a fresh vector may be carried by a pooled store
                 (R-SliceArg: a `const` argument) or be a VIEW of its source's bytes
                 (O-SliceView); a slice that initialises a place is sliced into it
                 (R-SliceInto).
  (Slice-KeyedIter)  a keyed range slice c[lo..hi] is a `for`-ONLY ITERATOR (Value::Iter) over the raw
                     KEY interval, in the collection's key order.  It is NOT a value: `x = idx[lo..hi]`
                     in value position is a STATIC ERROR ("a keyed range slice is a for-loop iterator,
                     not a value — iterate it").  (Applies to sorted / index / spatial / trie.)
```
*Anchors:* fields.rs:1228,:1237 (`D-key-1`); RELEASE.md (the D-key-1 crash-fix, value-position reject);
STDLIB.md:281. sorted-slice design: [../plans/38-sorted-slice/](../plans/38-sorted-slice/).

### 1.7 Spatial slices — `Slice-Spatial` (the Morton specialization of `Slice-KeyedIter`)

```
  (Slice-Box)    xs[(x1,y1)..(x2,y2)]   iterate EXACTLY the records inside the closed box — every axis
                                        within its two corners, both ends inclusive — each once.  A
                                        corner-swapped axis names the same interval.
  (Slice-Open)   xs[(x,y)..]            open outward walk from a point; the caller `break`s to stop.
  (Slice-Cap)    xs[(x,y)..:n]          same, capped at n records (k nearest-in-Morton).  EXACTLY
                                        n when the collection holds n — the cap does not vary with
                                        where the query sits (answers open question 4 below).
                                        AT MOST n: an n below one answers none, a negative or null
                                        n included.  The trie's `t[pre..:n]` is the same cap.
                 1–3 axes; lowers to n_spatial_range(...); the same scratch path as iteration.
```

> **`Slice-Box` was the Morton INTERVAL until loft#800** — `[code(x1,y1), code(x2,y2)]`, a superset
> Z-order threads out of the box and back, which this rule once stated as a deliberate contract
> (`INV-Superset`, now `INV-BoxExact`) for the caller to filter.  The surface (STDLIB.md, LOFT.md) has promised the
> exact box since, and `radix_db::box_range` walks it (@PLN136); `loft-suite/attic/scripts/800-spatial-box-containment.loft`
> pins it.  The rule text was the last place the superset survived (re-measured 2026-09-28).
>
> **`Slice-Open`/`Slice-Cap` HELD only from 2026-08-19** (loft#1002). Until then both lowered to
> `radix_db::range` — the one-directional walk — so they answered the Z-order **tail**: records
> at or after the query only. A record one code behind was unreachable however close it was
> (from `(12,11)`, `C` at distance 2.2 was never returned while `E` at ~12 was), and the cap
> under-delivered by however close the query sat to the end of the curve — measured 3, 3, 3, 2,
> 1, 0 over five records as the query moved along, with a query past every record answering
> nothing at all. The rule above is what settled it: the issue proposed *"keep the tail and
> rename it"* as an equal option, and it was not one — the code changes to match the rules.
> Now lowers to `radix_db::near_range`, the n-axis form of `spatial::near` (two cursors seeded
> either side of the query, each step yielding whichever is closer), which existed, was correct,
> was unit-tested, and no loft program could reach.
>
> **The walk is APPROXIMATE and the rule says so** — `k nearest-in-Morton`, not nearest-in-space.
> Morton distance tracks euclidean distance closely but jumps at quadrant boundaries, so a
> truly-near point can arrive a place late; `Slice-Box` is the exact form. Every record is
> yielded eventually, each once, which is what makes `break` the intended way to stop.
*Anchors:* fields.rs:688-696,:1558 (parse_spatial_slice); default/01_code.loft:1176
(`spatial_range`); STDLIB.md:272-281; DATABASE.md:668-674; radix_db.rs:238 (superset comment);
loft-suite/rules/collections/Slice-Open/a-spatial-slice-answers-the-records-its-form-names-from-every-origin.loft (the asserted box/open/cap slices). CAVEATS.md:593 (spatial op set).

### 1.8 Storage & whole-value copy — `Col-Store` / `Col-Copy` (cross-link [heap.md](heap.md))

```
  (Col-Store)   a collection is store-backed (Parts::{Vector,Hash,Sorted,Index,Radix,Trie}), its records and
                its own structure (a hash's buckets, an index's node arena) in the same store; addressed by
                DbRef.  (Layout/format ⟶ layout.md; steps ⟶ heap.md.)
  (Col-Copy)    a keyed whole-value bind COPIES (g = h; g += … leaves len(h)) — heap.md H-Copy for keyed.
  (Col-Capacity) a vector's room — the elements its record has space for beyond its length — is
                room its OWN growth asked for; the allocator gives exactly what is asked, in place
                or moved alike (allocator.md H-Exact).  A vector with no room, or none left for the
                length it must hold, takes the GROWTH STEP: room for twice that length, and never
                less than the START room of 88 bytes of elements, one element at the least (eleven
                8-byte elements).  The one step serves an append, a run of bytes, an insert and a
                sorted or ordered insert (which counts the scratch slot beside the new element).
                A KNOWN count — a literal bound whole, a reservation (`reserve`, a range's), a vector
                made from bytes — is reserved EXACTLY, and a growth past it takes the growth step (a
                literal written into a record's field is pushed element by element and so takes the
                growth step).  A clear
                KEEPS the room: the length goes to 0 and the record stays, so a loop that refills
                the vector with about as many elements claims nothing; a vector that is its store's
                root is cleared by resetting the whole store in one step and made again with the
                room it had reached.  A smaller reservation never shrinks the room, and one no
                store can hold — a negative count, or one whose bytes pass 32 bits — reserves
                nothing: a reservation is a hint, for a vector as for a hash.  A text has no
                room of its own: a stored text is written over its block when it fits and claimed
                again at exactly its size when it does not.  Room is never observable — length,
                indexing, copies and images read only the length.
  (Col-Bucket)  (@C146) a hash table's bucket count is a POWER OF TWO: it is created at 16, grows by
                doubling and is reserved to the next power of two past the load trigger.  A key's home
                bucket is `digest mod count` on every table — written now, written before, rounded up
                by the allocator — so placement never depends on the count's shape; for a power of two
                the remainder is a mask, the one division on a lookup's critical path gone.  A reserve
                rounds up as growth does, so it is never larger than the grown table and its fill never
                rebuilds — and can take up to twice the bucket array an exact size would.  The ONE
                place a digest becomes a bucket is `hash::home_bucket`, for the writer and the paged
                reader alike.
  (Col-Tag)     (@C105, @C152) a hash table's bucket slot carries, beside the entry it names, a
                TAG: the low 32 bits of the key's digest.  A probe compares the tag before it
                reads the entry, so a walk past other keys reads the bucket array only, and the
                one entry it reads is the one it answers; a rebuild places every entry from its
                tag alone (the home bucket of a power-of-two table is the tag's low bits),
                reading no key and hashing nothing.  Entries do not move — a stored reference,
                a view and a group member see what they saw — so it holds for every hash.  The
                table records its slot width in its header: a table with untagged 4-byte slots
                is read as it is written and rebuilt tagged when it next grows.
  (Col-Inline)  (@C105, @C152) a hash whose element type T is ADMITTED keeps its entries IN the
                bucket table's record, in insertion order, each bucket naming its entry by the
                insertion number beside its tag (S-Inline): a probe and the entry it answers
                share the record, and an empty bucket holds no entry space.  An entry MOVES only when the table is made again at a keyed
                add, which ends every view already (binding.md B-Disturb), and when a store is
                loaded or compacted; a removal leaves a tombstone, so a walk that removes as it
                goes sees no entry move.  The add makes the table again when its entry area is
                full, and when it is far too large for what was left in it: more than eight
                tombstones per live entry, and one or more per eight buckets.  The new table has
                four buckets per live entry: a full one doubles, one that lost most of its rows
                shrinks, and one whose rows come and go keeps its size.  T is admitted when its entries are the table's own: no
                `reference<T>` field in the program (heap.md H-LongRef: nothing stored names an
                entry) and no other collection sharing T's records (Col-Group) — the type's
                `linked` fact, decided when the program's types are finished.  A record handed
                to the table that it did not stage (a sibling view's, as Col-Group's other
                routes hand them) turns the table back into (Col-Tag)'s layout first and is
                filed borrowed: the condition costs the layout, never a value.  The record
                holding an entry names the collection's owner at field 4, in either layout.
  (Col-Layouts) (@C152) the layouts above live side by side: each table records its own in its
                header (untagged, tagged, inline wide or narrow; owning or borrowing), one store
                holds tables of every layout, and every build reads and writes every layout on
                both backends.  Which layout a NEW or REBUILT table takes is the writing build's
                policy (LOFT_NO_HASH_TAG, LOFT_NO_HASH_INLINE, LOFT_NO_HASH_NARROW); a table
                keeps its layout until it is rebuilt, and a value never depends on the layout.  The one order it decides
                is one the program left to loft: where `unordered(c)` gives a key added after
                a removal (Col-Unordered) — an arena table hands the removed slot out again,
                an inline one appends the entry and renumbers only when it rebuilds.
```
*Anchors:* DATABASE.md:693,:704; VERIFICATION.md heap.md "H-Copy (keyed)" (oracle `16`); `src/hash.rs` `STRIDE_FLD` flags `TAGGED`/`INLINE`;
(Col-Layouts) `tests/store_persist_loft.rs` `every_hash_layout_lives_beside_the_others_in_one_store`.
(Col-Capacity) `src/vector.rs` `capacity_policy_tests` (the start room per element size, the
growth step on append and on insert, exact reservations, a smaller reservation keeping the room),
`vector::grown_elems` and its C twin `loft_vec_grown` the one home of the step.

### 1.9 The linked GROUP — `Col-Group` (cross-link [DATABASE.md § Clearing one member](../DATABASE.md))

```
  (Col-Group)   two or more collections over ONE element type in ONE struct are several ROUTES
                to a single record set, provided at least one of them is keyed.  A record
                entering through any member is in every member, and a record LEAVING through
                any member leaves every member, by any write route — the element-level writes
                through the vector member included (v[i] = e, v[i] = null, v.remove(i),
                e#remove), where a replaced record keeps its identity and is indexed again
                under the key it now carries, and sort and sort_by, after which every member
                finds each record under its key.  A list read through `!`, `?` or `?? d` is the
                member where it is present; what a default gave in its place is of no group.
                coll[key] = e on a keyed member is refused by every path that names it: write
                coll += [e].  Membership is a fact about the PAIR — not about
                declaration order, not about which member is written first, and not about
                whether a MEMBER itself is nullable (hash<E[k]>? is a collection over E in
                that struct, so it is a member).
                The members must share one element LAYOUT, though: a nullable element is the
                tagged __nullable<E> (a discriminant plus the payload) and a dense one is E
                itself, so a dense vector<E> and a vector<E?> cannot both be routes to one
                record set, and a struct declaring both beside a keyed member is REFUSED
                (loft#1385).  Every member dense, or every member nullable, is one set.
                A COPY of the struct is a group of its own: a member that is a VIEW starts
                empty in the copy and indexes the copy's records, so a write through one copy
                never reaches the other.  Every member of the copy holds what that member of
                the source held, a vector its elements in their order.
                A struct LITERAL that gives records to several members puts all of them in every
                member, whatever each member is written from.
                A collection field of a struct enum's value is in the group of the VARIANT the
                value is: a write reaches that variant's members, and nothing of a variant that
                keeps the collection without a group.
                A write through a `&` link (binding.md B-Ref-Alias) to a member is such a
                route, whatever path the link was bound by, and the group is that of the
                record the path named AT THE BIND.  Where the binds that reach the write name
                lists of two structs, and one of them is in a group, which members are owed is
                not known: the write is REFUSED, and stands in the block that binds the link
                or goes through a link of its own.  A read through that link stays free.
                Where the binds name lists of ONE struct, the members owed are known whichever
                list the link names: the write reaches all of them.  A place in `w[i]`,
                `w.insert(i, r)` and `w.remove(i)` is a place in the list w names; in every
                other list a record that enters is the last.  So it is in a function that is
                handed w, and in a closure that captured it.
                A function handed a member by `&` (closures and libraries included) writes the
                group as its own text would, had it been written on the struct: `f(s.es, a)`
                is a call of f with `v = &s.es` in the place of its parameter v.  What that
                text may not do on the struct (coll[key] = e) it may not do here, and the
                CALL is refused, naming the line.  Handing a link over is a write through the
                link.  A member is not handed to a `&` parameter of a function VALUE, whose
                text is not known at the call; a `&const` parameter writes nothing and takes
                a member anywhere.
                The struct is written as text, compared, hashed and pointed into ($ref) through
                the member that owns the records, and the text may name any member when it is read.
                Membership is the whole SET, not a pair: *at least one of THEM* is a question
                about every collection over that element type in the struct, and the second
                sentence settles the rest by being applied twice — if a and h are one record
                set and b and h are one record set, a record entering through a is in h, and a
                record in h is in b.  Two members neither of which is keyed are INDEPENDENT
                exactly when the struct has NO keyed collection over their element type.
                A walk over one member sees a write through any other as a write INTO the
                member it walks (iteration.md I-Write): a key entering through the vector is
                given by a running index walk past its place (I-Resume), and a record entering
                through the index is given by a running vector walk when it reaches the end,
                as I-Position says.
  (Col-Group-Dup) a key already held by a keyed member, entering AGAIN through ANY member,
                displaces the OLDER record from every keyed member and leaves it in the
                vector, which has no key to refuse on: es += [E{k:7}]; es += [E{k:7,n:"dup"}]
                reads len(es) = 2, len(by_k) = 1, by_k[7].n = "dup", and the same through
                by_k — the group's dedup is unlink-only, never a free, while a vector member
                holds the record (loft#1226).  A group whose members are all keyed holds the
                displaced record nowhere, so there it is RELEASED (loft#1576).  One insert may
                displace two records, one per member keyed on a different field; each leaves
                every keyed member.  A whole-vector write settles to the same state: a record
                stays in the keyed members exactly when no LATER record in the vector shares one
                of its keys.
```

Seven fixes are all instances of this one rule, which is why it is written here rather than left
to the issues: `trie`/`spatial` were absent from the pairing test (loft#927); the `others` link
ran one way, so which member maintained the rest depended on declaration order (loft#843); the
test asked only whether the field being ADDED was keyed, so a plain `vector<E>` declared second
formed no group (loft#1158); only `hash` had its element rewritten to a nullable sibling's
`__nullable<E>`, so the other four kinds no longer matched by content; a whole vector VALUE
(`data = rows()`) reached only the member it was assigned to, because the bulk write never
passed the per-record chokepoint that maintains the group (loft#1152, and loft#1159 for the
same route into a KEYED member); the same nullable-element rewrite asked both of its halves
with a bare variant test, so a member spelled `hash<S[k]>?` — or a vector spelled
`vector<S?>?` — fell out of the set entirely (loft#1204); and the keyed test was asked of the
PAIR rather than of the STRUCT, so two plain vectors beside a keyed member skipped each other
and the keyed member became a HUB — a write through it reached both vectors, a write through
either vector reached only it (loft#1375).

Every one of them **failed silently** — the pairing was never refused, a second independent
collection was built instead, and `len` of the empty view is a legal value.  That is the shape
to test for: a group's failure mode is not an error, it is a zero.

**A group nobody meant is legal, so the compiler can only advise, and it does so where the group
is decidable: at the declaration.**  `advice[linked-group-apart]` names members declared with an
unrelated field between them; `advice[linked-group-same-key]` names two members of the same kind
over the same key, which hold the same records the same way and so are almost always two
separate tables that happen to share an element type.  The cure for either, when the tables were
meant apart, is a separate element type for one of them ([DIAGNOSTICS.md](../DIAGNOSTICS.md)).

**The demonstration, on real data, in one line of arithmetic.**  `tools/indexer/src/scan.loft`
declared its distinct-tag set and its distinct-link-target set over ONE element type, so they
were one set.  `make index` over this repo reported

```
before   1781 distinct tags   1781 link targets     ← identical, both are |tags ∪ links|
after    1002 distinct tags    779 link targets     ← 1002 + 779 = 1781
```

Two counts reading the same number is the suspicion; the two halves summing to it is the proof,
and it takes one line to state.  Reach for that shape whenever a group is suspected — a merged
set and a coincidence are hard to tell apart by eye and trivial to tell apart by addition.  The
same run shows why the zero is only half the failure mode: this group's members were both
NON-empty and both wrong, because each walk saw the union (every link target was emitted with a
tag bucket, and every tag with a link bucket).  A group that fails by over-filling reads as a
plausible number rather than as a zero.

Confirmed independently from a second checkout: 779 of that build's index entries are
path-shaped link targets, matching the after-count exactly from a tree built before the fix.

**The member that OWNS the records is the group's first vector, wherever it is declared**
(`Stores::mark_group_views`); a group without a vector is owned by its first keyed member.  The
rule decides it: a copy of the struct copies the owner and indexes the views over it, and only a
vector holds every record, in the order they came — a keyed member has its own order and has let
go of a displaced one (`Col-Group-Dup`).  So the owner is also the member the struct's text, `==`,
its hash and a `$ref` go through (`Field::group_written`): through a keyed member the text would
leave a displaced record out, and two structs that differ in one would compare equal.

**Which record a collection is a field of is one question with one home**
(`Parser::group_holders`, the port's `el_group`): a struct's field has one record type; a struct
enum's has one for each variant that keeps a collection of this type at this place, less those a tag
test, a match arm or a literal rules out.  Where the variants' groups differ, what a write owes the
other members stands under a test of the value's tag; where they agree it is written once.

*"By any write route"* is the clause the binding spellings broke and now hold to: a write
through a variant's `match` / `is` payload binding is resolved back to the field it projects,
so it reaches the group exactly as the direct spelling does (loft#1160, and loft#1161 for the
`is` capture, whose write did not even reach the subject).  A capture spanning ALTERNATIVES is
the one route still outside it, and not by omission — it picks its origin from the runtime tag,
so there is no one field to resolve it to.

⚠ **The resolution is scoped to a GROUP MEMBER, and that scoping is what the rule buys.**
Resolving a write back to the field replaces the destination and so erases the BINDING from the
statement — and `(B-Disturb)`'s fourth event then hands that binding a copy
([binding.md](binding.md) `(B-View)`), after which nothing downstream can redirect a write that
no longer names it: reads and write landed in two places, in silence (loft#1662).  A field with
no `other_indexes` has no sibling to reach, so the binding spelling answers exactly what the
field spelling answers AND keeps answering it after the materialise; the resolution is
therefore applied where the siblings are and nowhere else
(`Parser::origin_is_group_member`).  That leaves a payload binding onto a member itself —
`D-col-6` below, which is the SAME gap the `&` link route has.

**The element-level writes through the vector member were the routes that reached no
chokepoint** (2026-09-05, the `@FR-Col-Group` walk).  Every route that ADDS a record reaches
`record_finish`; a keyed removal and `e#remove` emit the unlinks (loft#900, loft#903).  But
`w.es[0] = E{k:11}` copied INTO the record in place, so the views kept it under the hash of
the OLD key — `by_k[11]` null, `by_k[7]` null, `len(by_k)` still 2; `w.es[0] = null` on a
`vector<E?>` left the view one entry long; `w.es.remove(0)` left the removed key findable and
a re-add of it counted twice.  Silent, both backends, one nesting level down too.  Now one
parser home, `Parser::group_elem_write`, binds the element once, emits
`Parser::group_sibling_unlinks` (the loop the two removal spellings already carried, now
shared), the write, and — for a replace — `OpLinkRecord`, which is `Stores::record_finish`'s
sibling half on its own (`link_record_siblings`).  The temporary is typed as the element PLACE
resolves, deps included: without them the native emitter reads the bind as owning and copies.

The walk that finds the holder is a walk over the READ, so it inherits whatever spelling the
read has.  A group one level inside a `vector<R?>` element (`rooms[0].items.remove(0)`) arrives
as `if <present> { payload } else { nullref }` — `(L-Null)`'s non-slot spelling — which is not a
vector read, so the holder resolved to nothing and the sibling unlinks were never emitted: the
removed record stayed findable under its key, silently, on both backends.  `keyed_field_site`,
`holder_type` and `vector_element_type` peel that read through `use_analysis::through_null_arm`,
which is the one home for *"what does a null-arm read answer?"*.  The DENSE twin was never
broken, which is what says the tag is the axis.

*Anchors:* `Stores::field` (`src/database/types.rs`, the pairing test + `other_indexes`);
`Parser::collection_groups` (`src/parser/objects.rs`, the parser's derivation of the same
question — measured agreeing with `Stores::field` on nine shapes: a forward-declared element,
an alias, a variant, a nullable member, a nullable element, three members, two groups in one
struct, a nullable vector member, two plain vectors);
`Parser::link_shared_nullable_views` (`src/parser/definitions.rs`, the nullable-element
rewrite); `Stores::record_finish` (`src/database/structures.rs`, the per-record sibling
insert) and `Stores::link_record_siblings` (its sibling half alone, `OpLinkRecord`);
`Parser::group_holders`, `Parser::group_sibling_unlinks`, `Parser::group_clear`
(`src/parser/group_holders.rs`, the records a collection is a field of, and what a write owes the
other members) / `Parser::group_elem_write` (`src/parser/collections.rs`, the element-level writes
through the vector member);
loft-suite/rules/collections/Col-Group/3405-a-write-to-a-variants-collection-reaches-the-group-of-its-own-variant.loft;
loft-suite/rules/collections/Col-Group/3203-a-group-is-written-and-compared-through-the-vector-that-holds-its-records.loft;
loft-suite/rules/collections/Col-Group/3203-a-literal-that-fills-several-members-of-a-group-fills-them-all.loft;
`Stores::insert_keyed_copy` (`src/database/search.rs`, the one keyed insert both the
point write and the bulk fill take); DATABASE.md § Clearing one member of a linked group;
loft-suite/rules/collections/Col-Group/a-write-through-any-member-of-a-linked-group-reaches-every-member.loft;
loft-suite/attic/scripts/a-keyed-view-joins-a-nullable-element-vector.loft;
loft-suite/attic/scripts/a-collection-group-does-not-depend-on-declaration-order.loft;
loft-suite/rules/collections/Col-Group/a-groups-members-are-found-by-their-element-type-whatever-the-order-or-the-nullability.loft;
loft-suite/rules/collections/Col-Group/a-write-through-any-member-of-a-linked-group-reaches-every-member.loft;
loft-suite/rules/collections/Col-Insert/1159-a-keyed-collection-filled-from-a-vector-value.loft;
loft-suite/rules/collections/Col-Group/a-groups-members-are-found-by-their-element-type-whatever-the-order-or-the-nullability.loft;
loft-suite/rules/collections/Col-Group/1160-a-variant-binding-write-means-the-field-write.loft;
tests/scripts/927-trie-spatial-linked-group.loft;
loft-suite/rules/collections/Col-Group/a-write-through-any-member-of-a-linked-group-reaches-every-member.loft;
`Parser::mint_group_versions` (`src/parser/group_versions.rs`, a function's version for the member
it is handed) with `Parser::hand_over_link` (`src/parser/link_records.rs`);
loft-suite/rules/collections/Col-Group/3466-a-helper-that-takes-a-member-by-link-writes-its-group.loft;
loft-suite/rules/collections/Col-Group/3466-a-library-and-a-generic-helper-write-the-group-they-are-handed.loft;
loft-suite/rules/collections/Col-Group/3466-a-member-of-a-group-is-not-handed-to-a-function-value.loft;
loft-suite/rules/collections/Col-Group/3466-a-link-that-may-name-two-lists-is-not-handed-over.loft;
loft-suite/rules/collections/Col-Group/3591-a-link-to-one-of-two-lists-writes-the-group.loft;
loft-suite/rules/collections/Col-Group/3591-a-function-and-a-closure-take-a-link-to-one-of-two-lists.loft;
`Parser::keyed_field_replace` / `Parser::keyed_group_fill` (`src/parser/expressions.rs`, a whole
keyed value written into a member: the source staged, the group clear, `OpFillKeyed` with
`FILL_KEYED_SOURCE`);
loft-suite/rules/collections/Col-Group/2563-a-keyed-value-into-a-group-member-reaches-every-member.loft.

---

## 2. Invariants (the both-backends contracts this doc pins)

- **INV-Order** — per-kind iteration order (`Col-Order`) is IDENTICAL on `--interpret` and `--native`.
  The load-bearing one: interp walks a store index, native emits a Rust loop, so a reordering in
  either is a definitional error (the `C-Order` precedent, generalised to every kind incl. spatial Morton).
- **INV-KeyedSlice** — a keyed range slice is a `for`-only iterator, never a value (`D-key-1`); a
  value-position use is rejected identically across `--dump`/`--interpret`/`--native` (driver-agreement).
- **INV-BoxExact** — a spatial box slice yields exactly the geometric box, each record once (it was
  `INV-Superset`, the raw Morton interval, until loft#800).  Both backends run one walk
  (`radix_db::box_range`), so agreement between them is no evidence: membership is checked against
  hand-computed boxes.
- **INV-LookupNull** — a keyed point lookup is `τ?` (absent ⟹ null); enforced by `(N-Store)` like any
  other nullable, both backends.
- **INV-SliceFresh** — a `vector`/`text` value slice is a FRESH, independent value (H-Alloc); mutating
  it never touches the source.  A VIEW of a read-only source is fresh in that sense too: neither
  side can be written, so no write anywhere reaches the other.

## 3. Deviations / decided edges

**OPEN: 0.**

`D-col-5` (loft#1576) was opened 2026-09-21 and CLOSED 2026-09-22: a repeated key displaced the
older record from the one MEMBER of a linked group it collided in, not from the group, and a group
with no vector member never released it, against `(Col-Group-Dup)` and `(Col-Group)`.

`D-col-4` (loft#1572) was opened and CLOSED 2026-09-21: an `ordered` — a `sorted` stored by
reference — stacked a repeated key instead of replacing it, against `(Col-Insert)`.

`D-col-lookup` (loft#1450, opened 2026-09-07) was CLOSED 2026-09-08: `(Col-Lookup)`
carried its `τ?` on the `expr_not_null` LINT flag its own anchor cited and never on a type, so a
lookup that missed in a PRESENT collection bound into a non-null slot in silence, on all four
keyed kinds.  `wrap_keyed_lookup_nullable` is the type now, in one home for both arms.  The
RECEIVER-absent half closed a day earlier (`D-Null-Recv`, [types-history.md](types-history.md)),
and the FIELD half — the same gap one projection out — is `D-Null-Chain`, closed 2026-09-08 under
the new `(N-Chain)`.  The rest of the record is in the companion
[collections-history.md](collections-history.md).

## 4. Conformance / oracle plan (how each rule gets pinned — [VERIFICATION.md](VERIFICATION.md))

Existing coverage: oracle `16` (keyed copy / hash behaviour). To add, as a `collections.md` block in
VERIFICATION.md (one ☐ row per rule, both-backends + leak + driver-agreement):
- `Col-Order` per kind (esp. spatial Morton order + hash unsorted vs sorted key-order).
- `Slice-Value` clamp + freshness (vector + text) + the subject evaluated exactly ONCE.
- `Slice-KeyedIter` value-position REJECT (driver-agreement) + iterate-in-key-order.
- `Slice-Box/Open/Cap` — exact box membership (`800-spatial-box-containment.loft`), the outward walk
  and `:n` from every origin (`a-spatial-slice-answers-the-records-its-form-names-from-every-origin.loft`), and a cap below one answering none
  (`a-slice-cap-below-zero-answers-no-records.loft`).
- `Col-Lookup` nullable (absent key ⟹ null, discharge required) — pinned by
  `loft-suite/attic/scripts/1120-one-null-question-for-a-collection.loft`, which scores `??`, `== null` and the
  condition position against each other so no two of them can drift apart again.  Its defaults are
  never `[]`: see `D-col-null` for why that is the whole difficulty.

## 5. Open questions / to-verify when writing the rules

1. **Former placement** — collection type formers in types.md (one-line each) vs here (recommend split:
   types.md = the former, collections.md = operations + order).
2. **Exact vector-slice clamp** — hand-verify the partial-OOB and fully-OOB values on both backends
   (plans/25 says partial → in-range part, fully-OOB → `[]`); pin the boundary.
3. **sorted vs index slice** — do they differ observably? Confirm both expose
   the same `Slice-KeyedIter` iterator; is a `hash` range slice a clean reject (no order)?
4. ~~**`:n` cap semantics** — exact count guarantee for `[(x,y)..:n]` (≤ n? exactly n if available?)~~
   **ANSWERED 2026-08-19 (loft#1002): exactly n when the collection holds n, from any origin.**
   The cap bounds the WALK, and the walk is outward from the query rather than onward from it, so
   the count no longer depends on where the query lands. Pinned in
   `loft-suite/rules/collections/Slice-Open/a-spatial-slice-answers-the-records-its-form-names-from-every-origin.loft`, which sweeps the origin along the curve (the axis the
   count-only cells above cannot see) and asserts WHICH records each origin answers, with the
   euclidean distances each expectation follows from. The superset interaction is `Slice-Box`'s
   only — the open forms do not filter, they order.
5. **Both-backends spatial order** — is Morton order proven identical interp-vs-native? (48b runs both +
   leak; confirm it also pins ORDER, not just set membership.)
6. **Scope boundary** — does this doc also state `for x in c` (iteration.md already owns `I-For`; here just
   the per-kind ORDER as `Col-Order`, cross-linking rather than restating)?

## 6. See also

- [types.md](types.md) — the type formers + `τ?` (lookup nullability, value-slice element type).
- [iteration.md](iteration.md) — `I-For` cursor; `Col-Order` fixes the per-kind order it iterates.
- [concurrency.md](concurrency.md) — `C-Order`, the hash edge this generalises.
- [heap.md](heap.md) — store steps (`H-Alloc` for fresh slices, `H-Copy` keyed), [layout.md](layout.md) — byte layout.
- [matching.md § PEG patterns](matching.md) — @PLN35 reuses the slice / `⟨i, src⟩` cursor surface.
- Code: `src/parser/fields.rs` (the shared index/slice dispatch, `parse_spatial_slice`, `D-key-1`);
  DATABASE.md / STDLIB.md (the user-facing surface); [../plans/38-sorted-slice/](../plans/38-sorted-slice/).
