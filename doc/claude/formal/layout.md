<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/layout.md — the store byte layout (strict)

**Catalogue:** @F3 (heap/store), @PLN97 (layout contract), #477 (the nested-vector stride that
motivated it), #399 (narrow-int storage).

> **Rules then deviations** (see [README](README.md)). This is the **layout relation** for loft's
> store — the function `layout(τ)` that turns a type into bytes: record size, field/element byte
> offsets, scalar widths, the reference encoding. It is the FORMAT counterpart to
> [heap.md](heap.md): heap.md gives the STEPS (`H-Read` reads at `pos + field_offset`), this doc
> DEFINES that `field_offset`. The two meet at every access — heap.md's semantics operate on the
> bytes this doc lays out.
>
> **One format — no in-memory / on-disk split.** A store image has the store's own format — the
> same frame and the same record bytes as the store in memory — so `layout(τ)` is a single
> relation, and its rules hold equally for the bytes in RAM and the bytes on disk.  An image is a
> rebuilt copy of one value rather than the live store's bytes; what it holds beside the records,
> and what a reader of one may rely on, is [structures.md](structures.md). `layout` is computed once, in `src/data/layout.rs`
> (`element_size` / `element_align` / `element_offsets`) and `Stores::finish` (struct positions);
> **both backends read the same offsets from the one type table** — a divergence is a bug, not a
> second layout.

## The store byte model (the ground the rules stand on)

- **`Store`** — a word-addressed byte region (`src/store.rs`): word 0 is a fixed header
  `[0 = SIGNATURE (4 B), 4 = written 1, read by no reader (4 B)]`, then records from word 1
  (structures.md `S-Frame`). `layout(τ)` governs the CONTENT bytes of a record; the header is a
  fixed store frame.
- **arena frame** — records live in one arena. **Record 0** is the header (above); **record 1 =
  PRIMARY** is the root container (the program's top `hash` / `sorted` / struct value), its type-id
  at `(rec = 1, pos = 8)`. Every record begins with an `i32` **size word** (in 8-byte words; a
  NEGATIVE size marks a free block), so the chain is walkable by `rec += |size|`. Addressing is
  **word-based**: `rec` is a word index, byte offset `= rec · 8`; a sub-reference is a `u32` at
  `(rec, pos)`. This frame is what makes a store file **self-describing and native-endian** (native ↔
  wasm, RAM ↔ disk) and lets a reader walk it by byte offset — the basis of the #522 remote
  working-set range-reader. The multi-byte words (the `i32` size, the `u32` sub-references, the
signature) are written **native-endian** (`store.rs` `to_ne_bytes`/`from_ne_bytes`), so a store
is portable among **like-endian** hosts — every current target (native and wasm) is
little-endian; a big-endian reader needs a byte-swap, and the layout identity's `@endian` line
refuses one that has none. Endianness is thus a **physical-encoding** detail, outside the frozen logical
layout contract (which pins field/enum identity + order, not byte encoding).
- **record** — a value of type τ occupies `size(τ)` contiguous bytes; a field/element sits at a
  fixed byte offset within it. `H[r ⊕ n]` (heap.md) reads at `r.pos + n`.
- **`DbRef`** = `(store_nr: u16, rec: u32, pos: u32)` (`src/keys.rs`) — the universal pointer. A
  STORED `reference<T>` field holds the whole 12-byte `DbRef` (`Parts::DbRef`), because the record
  it names may live in any store; a COLLECTION field is a **4-byte record pointer** into its own
  store.  An embedded struct field is no pointer at all: its record sits inline (L-Struct).
- **null is in-band** — a nullable field uses a SENTINEL inside its own bytes (`i64::MIN` for
  integer, `nullref` for a reference), not an extra byte. Nullability is therefore NOT a layout
  fact (rule `L-Null`).
- **the identity** — `layout_algo_hash` + the per-type `layout_dump` (`src/database/types.rs`) is
  the store's **layout identity**: a stable fingerprint of every rule below applied to the
  program's types. It is the version the `.dschema` sidecar records (`src/schema_sidecar.rs`).

## Notation

- `layout(τ) = (size(τ), align(τ), offs(τ))` — the total byte layout of τ: its record size,
  natural alignment, and the offset of each field/element.
- `off(τ, f)` — the byte offset of field/element `f` within a τ record (`offs(τ)` indexed).
- `width(τ)` — the stored width of τ as a FIELD of another record (a scalar's size, or 4 for a
  record pointer). `id(P)` — the layout identity of a program's type table `P`.
- `τ?` is the nullable form of τ; `τ ≈ σ` means "same byte layout" (`layout(τ) = layout(σ)`).

---

## Rules

### The layout function is total and shared

```
  (L-Total)   layout(τ) is a TOTAL function of the finished type τ AND the program it is part
              of: in one program every registered type has exactly one (size, align,
              offset-vector), computed in src/data/layout.rs + Stores::finish.  BOTH backends
              (interpreter store, native DbRef ABI) read these SAME offsets — a backend that
              computes a different offset is a bug (D-op-1), not a second layout.  The program
              chooses between layouts in two places, each the smallest layout its use admits:
              a fn-ref field's closure slot (L-Ref) and a record element's stride (H-LongRef).
```

**In words.** There is one layout per type in a program, decided by the type and by how the
program uses it — never by which backend, which run, or which call site reads it. The layout is
an optimisation of the program as a whole, and `sizeof` is where it shows: the same declaration
can measure differently in two programs. A store written by one program is readable by another
*of the same layout*, which the store's layout identity checks (@PLN97) rather than assumes.

### Scalar and narrow-int widths

```
  (L-Scalar)  width(boolean)=1  width(character)=4  width(single)=4
              width(float)=8    width(integer)=8    width(text)=4 (a Str handle)
              align(τ) = its natural alignment (1,4,4,8,8,4 respectively).
  (L-Narrow)  a range-annotated integer stores in the SMALLEST width that holds its range (#399):
              u8 → 1 B, u16/i16 → 2 B, i32/u32 → 4 B, else 8 B.  The narrowing is a WIDTH change,
              so it moves offsets and record size — a layout fact the golden pins.
  (L-Narrow-Alias)  a stored width is a property of a NAMED type.  `size(n)` is written in a
              `type` alias and nowhere else: `type Lim = integer limit(1000, 1100) size(1)`, never
              inline on a field or a vector element, and the parser refuses the inline spelling by
              name.  So a type whose declared range leaves a width's top code SPARE always
              reaches a slot through an alias — which is why that spareness is decidable at
              the DECLARATION and never at the slot, and why `(L-Narrow-Spare)` can say the
              same thing about every kind of slot.
  (L-Narrow-Spare)  and every kind of slot answers it the same way.  A local, a field, an
              element, a parameter and a return of a DECLARED narrow range without `?` all give
              the type's DEFAULT for a value that does not fit — zero where the range holds it,
              the bound nearest zero otherwise — never a null, because such a type has no null to
              hold (`DESIGN_DECISIONS.md` @C127, `(N-Reserve)`, `(E-Uncomp-NN)`).  A code left
              spare inside the storage width is not a place to put one: whether a declared range
              leaves one is arithmetic the author did not do, and two ranges one value apart
              would otherwise answer differently.  The plain `integer` and `i32` TEMPLATES are
              EXEMPT and keep @C85's sentinel — a pragmatic exemption and not a principled one:
              the rule reaches them, and reserving `i32::MIN` is allowed because it costs one
              value in 2^32 and buys the only narrow type whose overflow is detectable
              ([@C127](../DESIGN_DECISIONS_VALUES.md#c127--a-narrow-type-without--has-no-null-an-unfitting-value-takes-the-types-default-and-says-so)
              § Decision).  The exemption is not a line to extend: `u32`, `u8` and every
              other narrow alias hold their whole width and take the DEFAULT.  Where the language can
              demand the author say what an unfitting value becomes it refuses instead; where it
              cannot — the compound step `x += n`, whose written-out form IS refused — the
              default is the fallback and the `narrow-fallback` advice says so.  A DOCUMENT's
              number has no author to ask either: outside the declared range it is a misfit, whether
              or not the width codes it, and the field's row carries that range (`Field::range`).
  (L-Narrow-Enc) a width does NOT determine how its bytes decode.  At 2 and 4 bytes a
              non-negative range running past the signed maximum stores UNSIGNED, and its `τ?`
              form reserves the TOP code for absence; a signed range stores two's-complement and
              reserves its own minimum.  A field and an element decode alike: without `?` every
              code is a value (`(L-Narrow-Spare)`).  At 4 bytes the value itself is stored, not
              an offset, so a range running both below zero and past the signed maximum has no
              4-byte encoding and its `size(4)` is refused.  So the ENCODING is part of layout(τ)
              exactly as the width is, and every consumer of it — the schema `Parts`, the
              read/write ops, the sort's order, the key descriptor and the constructor generated
              `init()` emits — derives it from ONE choice.
  (L-Narrow-Linked)  a narrow local a `&` can REACH holds the FIELD encoding, not the wide
              local form.  An ordinary narrow local is an 8-byte frame slot holding the value;
              one whose address is taken — by a `&` bind, a `&` argument or a re-point — holds
              `value - start` in the type's stored width instead, exactly as a field does.  That
              is what lets ONE pointer or `DbRef` read a local and a field alike
              (`(B-Ref-Uniform)`): the link needs no kind and no branch, because there is one
              representation to reach.  Only a LINKED local changes (`@PLN167` decision 1), so
              the emitter holds two shapes and picks by a per-variable fact.
              ⚠ The obligation runs to EVERY reader of the slot, not only to the two emitters.
              A debugger's locals view, reflection through `stack_trace()`, a `setValue` edit and
              a watchpoint all read frame slots directly, and each must decode.  Four did not
              (@PLN167 A2) and none of them failed: they reported a plausible wrong number — `127`
              for an `i8` holding `-1`, `50` for a `limit(1000, 1100)` holding `1050` — and an
              edit of `-5` resumed the run with `123`.
              ⚠ `u8` and `u16` are the trap.  Their minimum is zero, so encoded and wide agree
              and a broken reader answers correctly for them alone; a cell that uses only those
              two proves nothing about this rule.  Every cell for it carries an `i8`, a
              `limit(1000, 1100)` or a `u8?` beside them.
  (L-Narrow-Decode)  those bytes hold `value - start`, where `start` is the declared range's
              MINIMUM.  So the width says how MANY bytes, the SIGN says how they are extended,
              and the minimum says what they MEAN: a reader needs all three.  Every decode of a
              narrow slot adds `start` back, and the reserved null CODE is a fact about the raw
              bytes, tested before the bias is undone and only where the slot reserves one.
```

**In words.** Each base type has a fixed stored width. A narrow integer (`i32`, `u8`, …) stores in
fewer bytes — which is exactly why a narrowing is a layout change: it shifts every following
field. (#399 is the change class; the golden test pins each width.)

`(L-Narrow-Enc)` is the half a width alone cannot carry. `i32` and `u32` occupy the same four
bytes and mean different numbers by them, so a reader that knows only *four bytes* has to guess,
and a guess is silent: it answers a plausible number rather than refusing. That is why the choice
is a single function of the type (`NarrowIntKind`) and not a `match` on the width repeated at each
consumer — a repeat is a place the two can disagree, and the disagreement never announces itself.

`(L-Narrow-Decode)` is the other half of the same sentence, and it is stated separately because
using one without the other is a defect that has now shipped five times over. A reader that takes
the width and drops the minimum returns the RAW STORED BYTE: correct for `u8` and `u16`, whose
declared range starts at zero and whose bias is therefore nothing, and wrong for `i8`, `i16` and
every `integer limit(a, b)` with a non-zero `a`. That is why it survives — the two widths a check
reaches for first are the two it cannot affect.

The question has FIVE readers, and three of them had it wrong: `keys::compare_ref`,
`keys::get_key` and `keys::hash_key` pass the minimum (`Key::start`) and are correct;
`radix_db::axis_i64` and `paged_reader::PagedSpatial::axis_value` did not, so a `spatial` point
lookup answered `null` for a record its own iteration yields (loft#1431); and
`native::reflect_field_at` did not, so `field_value` on an `i8` holding `-100` answered `28`
(loft#1438). The sentinel clause is that last one's second half: `255` is the null code only
where the field is NULLABLE, and reading it as null regardless reported a not-null `u8` holding
`255`, and a not-null `i8` holding `127`, as absent.

Three more readers joined the count, all of them the same sentence again and all
found by ONE probe of an `i8` holding `-1`.  `Parser::get_val` and `Parser::set_field_check` are
the field's read and write: a non-null type that kept a spare top code decoded every code as a
value, so @C85's overflow read back as `64535` at two bytes, and at ONE byte the write lost the
code entirely (`i64::MIN as i32` is `0`, a value inside the declared range) — loft#1615.  The
`min` operand of all twelve narrow ops was `const i16` while a minimum is an `i32`, so a bias
outside i16 was truncated at EMISSION and `limit(40000, 40100) size(1)` read one wrong number for
all 101 of its values — loft#1620.  And every FRAME reader of a linked narrow local —
`render_frame_local`, `read_variable_value`, `set_frame_literal`, the watchpoint — read the slot
as a wide `i64`, so a debugger reported `127` for `-1` and an edit of `-5` resumed the run with
`123` (@PLN167 A2).  `u8` and `u16` were right at every one of them, exactly as this rule's own
paragraph predicts.

*Anchors:* `Store::get_byte` / `get_short` / `get_short_full` take the minimum as their `min`
parameter and are the encoding's one home; `data::NarrowSlot` is the one home for WHICH kind a
slot takes, asked by the field's read and its write alike, and `crate::narrow` for the bytes
themselves on both backends; `database/structures.rs`'s `Enc::Byte(from) =>
set_byte(.., from, v)` is the WRITER, which is the oracle whenever two readers disagree.
The keyed refinement is [collections.md](collections.md) `(Col-Axis)`.

### References, collections, and child records

```
  (L-Ref)     a stored COLLECTION field (Vector, Hash, Sorted, Ordered, Index, Spatial, Trie)
              is a 4-byte RECORD POINTER into its own store.  A stored `reference<T>` field is
              the full 12-byte DbRef (Parts::DbRef, alignment 4): it may name a record in any
              store.  A ChildRec is a 4-byte co-located rec id.  A fn-typed slot in ANY record
              — a struct field, a tuple member, a struct-enum variant's field, a collection
              element, a field of a collection's row — is ONE holder: the 4-byte function id,
              followed by the ChildRec of the closure record where the program writes a
              capturing lambda at that slot, in the holding record's own store and typed by the
              id (4 bytes where it never does, 8 where it does; which holder the slot is never
              changes what the closure captures, how it is called, or that its record lives and
              dies with the record that holds the slot).  An embedded struct field is inline
              (L-Struct), not a pointer.  A
              collection's ELEMENT stride is width(element), which for a record element is its
              size (L-Align: a multiple of its alignment) — or the 4-byte record id where the
              program links the element type (heap.md H-LongRef).
  (L-Ref-Slot) a stored reference names its target's store by SLOT number, and a store
              image records the slot it was written from (its sidecar's `slot=`).  A
              whole-image load into slot s rewrites every reference naming the recorded slot
              to s.  It refuses the load when a reference names any other store (not part of
              the image), or when the image holds a reference and records no slot (nothing
              can tell its references apart).  Never a reference left naming the writer's
              slot in the reader.
```

**In words.** A collection field holds a small (4-byte) pointer, not the data inline, and a
`reference<T>` field holds a whole pointer because its target may be in another store. The data lives in the target store; the collection's per-element stride is the element's
own width — so a change to an element's width (e.g. the nested-vector stride, #477) is a layout
change even though the field pointer is unchanged.  A closure's record goes where its holder's
record is, whatever that holder is: the struct field and the tuple member carry it today, the
collection element is refused a capturing lambda (@C116, @C75) so its slot is the 4-byte form,
and [plans/252](../plans/252-closure-elements/README.md) gives the element the 8-byte form of
this same sentence rather than a layout of its own.

```
  (L-OutOfLine) a struct or struct-enum field whose type would contain its host — the field's
              type reaches the host again through embedded fields, tuple members or enum
              variants — is OUT OF LINE: the 4-byte record number of a child record in the
              HOST's store, `Parts::ChildRec(content)`, where `content` is the row of the
              field's own type.  Every field on such a cycle is out of line, which leaves no
              type of infinite size.  A cycle through a tuple member has no field to hold the
              number and stays refused.  Record 0 is absence, for `τ?` and `τ` alike.  A child
              claims its header word and its payload, an enum's at its largest variant.
              A NULLABLE field of a type on such a cycle is out of line wherever it sits, in a
              host on no cycle too (`h.u: Tree?`), so every place of `Tree?` is a slot of one
              shape (@PLN236 C18; `Data::field_is_out_of_line`).  For a STRUCT `τ` on such
              a cycle the slot of every `τ?` is that link word, `0` when absent: the field,
              a member of a record-backed tuple (read and written as the field is), and a
              `vector<τ?>` element too, whose vector holds `child_rec<τ>` slots (a
              `vector<τ>` of it is an `array<τ>`), so a field, an element and a link are
              written alike as @C182 asks (`Data::element_is_link_word`).
```

**In words.** `struct Tree { key: integer, left: Tree?, right: Tree? }` cannot store a `Tree`
inside a `Tree`, so `left` and `right` hold the number of a record in the same store as the
tree.  The field's type stays `Tree?`; only the bytes differ.  A `Holder` with a field
`u: Tree?` stores it the same way, though a `Holder` contains no `Holder`: a link, a place
return or a function value of `&Tree?` then names the same kind of slot whichever field it
came from, and a whole write or `null` through it fills or empties that slot.  Every walker — copy, release,
equality, rendering, the text parse — follows the number and then runs the content type's own
routine, so a child behaves exactly as a nested value.  The decision is @C159; the write is
binding.md `(B-OutOfLine)`.

### Structs, enums, tuples

```
  (L-Align)   every scalar a store holds sits at an offset its alignment divides.  align(τ) is a
              scalar's width (1, 2, 4 or 8; a text handle and a record pointer 4), a record's
              is the largest of its fields', and size(τ) is a multiple of align(τ) — so the
              element after it in a collection, and the field after it when it is inlined,
              start aligned too.  A record starts on an 8-byte word, so an aligned offset is an
              aligned address.  The compiler checks the rule once, over every finished layout
              (`Stores::validate_all_layouts`); no access re-tests it at run time, and the
              store's reads and writes claim no alignment, so a defect cannot become UB.  The
              bytes of a FOREIGN store (a producer's buffer), the interpreter's bytecode stream
              and its stack frames (laid out by the frame allocator) are outside the rule: all
              three are read unaligned.  (@C138)
  (L-ReadSize) `f#read(n) as τ` for a number type τ and a constant n is a program only where n is
              the size `f#read as τ` reads: fewer bytes hold no τ, and more would be taken from
              the file and dropped.  An n the program computes is judged when it runs — too few
              bytes answer null.
  (L-Struct)  a struct record packs its fields by DESCENDING alignment; off(τ, fᵢ) is the packed
              position; size(τ) is the packed total rounded up to align(τ) (L-Align).  A field
              access is H[r ⊕ off(τ, f)].  A fn field that can hold a closure is ONE block of
              8 bytes, its function's number and right after it its closure record's (L-Escape),
              so no other field comes between the two.
  (L-Enum)    an enum is a 1-byte discriminant; a data-carrying variant (EnumValue) is a
              record whose first 8-byte word holds the tag at offset 0; its fields fill the
              rest of that word and then follow it, each at an offset its alignment divides
              (`B { s: u8 }` puts `s` at 7 and is 8 bytes; calc::calculate_positions).  Variants are
              numbered from 1: 0 is the absent value (L-Null) and 255 is the null a write
              spells, so an enum holds at most 254 variants and the parser refuses the 255th.
  (L-Tuple)   a tuple (τ₀,…,τₙ) is a record (tuples.md T-Record), stored as a synthetic
              __tuple<…> struct packed by L-Struct — largest alignment first, the size rounded
              up to the largest member alignment (L-Align) — so the ORDER of its members in the
              bytes is the record's, not the written one.  That order has no effect on a
              member's name (`0` … `n` stay the written positions) or on `t.i` (@C139).  A
              tuple has no text form: formatting one is refused (TUPLES.md § Non-goals).  That placement is computed
              by calc::calculate_positions_with_groups (read back by data::stored_tuple_offsets)
              and restated by data::element_storage_offsets / element_storage_size for the par
              paths that copy a stored row without the type table; the two must agree.  The
              STACK form (data::element_stack_offsets / element_stack_size) is a different
              layout — one 8-byte-stepped slot per member, a text member a 16-byte Str — and
              is converted member by member at every boundary between the two, never read as
              stored bytes.
```

**In words.** Every field lands on its natural boundary. A struct packs its fields largest
alignment first, so padding only appears at the end, where the size is rounded up to the
record's alignment: `struct { n: integer, b: boolean }` is 9 bytes of fields and 16 bytes of
record. That rounding is what keeps element 1 of a `vector` aligned. Enums carry a 1-byte tag; a
variant with data is that tag plus the variant's own fields. A tuple is stored as a hidden
struct packed like any other, so `(u8, u32, u16)` places its `u32` first: members `1`, `2` and
`0` at 0, 4 and 6, 8 bytes in all.  Member `0` is still `t.0` and still prints first.

⚠ A tuple lives in two places — on the stack and in a record — and the two are computed by
different code. @PLN114 split the one ambiguous `element_offsets` into the two named views so a
site has to declare which it means: a site that picks the wrong one reads a plausible offset
from the wrong model. `tests/layout_alignment.rs` holds the restated storage view to the
struct's own layout.

### Nullability is a sentinel, not a layout

```
  (L-Null)    τ ≈ τ?  —  layout(τ) = layout(τ?).  A nullable field has the SAME bytes as its
              not-null form; absence is a sentinel IN those bytes (i64::MIN / nullref), never an
              extra byte or a moved offset.  Nullability is a SCHEMA fact (semantics), not a
              LAYOUT fact.
              Where τ reserves no value to spend, (L-Null-Tag) takes over — a struct stored
              INLINE: a `vector` or keyed element, an embedded field, a tuple member, a
              `value struct` — and nowhere else: a stored `reference<T>?` is still a pointer
              spending `nullref` (loft#1316), and a `value struct` is nullable through its
              tag (loft#1471).
```

**In words.** Making a field nullable does not change the bytes — the "missing" value is a
reserved bit pattern inside the field. So a nullable and a not-null integer have identical layout;
the difference is meaning, carried by the schema (`data_to_json`), not the layout hash. (Verified:
the golden renders both identically.)

⚠ **The rule as written is true for a SENTINEL type and false for an INLINE STRUCT, measured
2026-08-28 (loft#1134).** `LOFT_DUMP_TYPES=1` on two pairs of structs that differ only in a `?`:

```
IntD[16/8]   k:integer[0]  n:integer[8]        IntN[16/8]   k:integer[0]  n:integer[8]
Dense[24/8]  k:integer[0]  item:S[8]           Nble[32/8]   k:integer[0]  item:__nullable<S>[8]
```

The scalar pair is identical, exactly as the rule says. The struct pair is not: the record grows
by eight bytes and `S`'s own fields move from offset 8 to offset 16, behind a discriminant. That
is not a sentinel — a struct stored inline has no reserved bit pattern to spend, which is why
[types.md](types.md) gives it the tagged `__nullable<S>` (discriminant + payload) and calls the
property bought *"no collision"*. So `(L-Null)` holds for every type that HAS a sentinel and does
not hold for the one representation that needs a tag, and the two documents did not agree.

**The incomplete half is what licensed a defect.** A reader of this rule alone concludes that
`S?` and `S` share their offsets, which is precisely the belief that wrote a dense `S` into a
tagged slot: field `a` landed on the discriminant, presence became a data byte, and a present
`S { a: 0, … }` read back absent (loft#1134, and its layout-side account in
[tuples.md](tuples.md) § D-tup-6). A rule stated for four of its five cases is more expensive
than no rule, because it is CITED.

The rule wants splitting rather than weakening, and the split is decidable from the type alone:

```
  (L-Null)     τ ≈ τ?  for every τ that reserves a null VALUE  —  layout(τ) = layout(τ?);
               absence is a sentinel in those bytes (i64::MIN / NaN / 255 / nullref / codepoint
               0 / an ENUM's discriminant 0, which its variants are numbered away from), never
               an extra byte or a moved offset.  So a variant test over a `vector<E?>` element
               decides absence for free: an absence is discriminant 0 and every variant is 1 or
               above, which is `(M-Variant)` needing no null test of its own (loft#1410).
  (L-Null-Tag) a struct stored INLINE — a `vector`/keyed element, an embedded field, a tuple
               member — has no sentinel to spend, so `S?` is the tagged `__nullable<S>`:
               layout(S?) = discriminant ++ layout(S) at the payload base, and
               size(S?) > size(S).  Absence is discriminant 0.  Every writer and reader of such
               a slot goes through the tag; the pair that holds this is
               `Parser::emit_nullable_slot_write` / `emit_nullable_slot_read`.
               An `S` a stored `reference<S>` targets keeps its payload in a record of its own:
               layout(S?) = discriminant ++ the record's 4-byte id, so a null written into the
               slot ends that record and a reference to it reads null `(H-Removed)`.  A value
               written over a present payload writes into that record.  One home:
               `Data::payload_has_home` (`LOFT_NO_PAYLOAD_HOME=1` keeps the payload inline).
  (L-Null-Which) which of the two governs a FIELD is decided by the field, not by the type it
               names: `Type::Reference(S, deps)` is the IR spelling of BOTH an embedded `S`
               and a `reference<S>` pointer, and the `u16::MAX` share marker in `deps` (#328)
               is what tells them apart — the same bit `Data::has_value_cycle` reads to skip
               pointer edges.  Marked ⟹ `(L-Null)`, a 12-byte pointer with `nullref` for
               absence; unmarked ⟹ `(L-Null-Tag)`.  One home: `synth_nullable_struct_fields`.
               And what is NOT a slot takes `(L-Null)`: a local, a parameter, a return, the
               subject of `??` or `?` spell `S?` as the pointer, so a tagged value reaching one
               is read through its tag AT THAT POINT — `Parser::read_through_tag`, the read half
               of `(L-Null-Tag)` applied once, both passes.  Left in the slot's spelling, a
               local took whichever spelling its last assignment parsed (loft#1367).  A view
               taken this way holds the PAYLOAD's address: a later clear of the slot is not
               visible through it, exactly as through a `reference<S>?` field after the field
               is cleared; the slot's own reads see the tag.  A payload in a record of its own
               ends with the clear instead, so a call handed both the holder and that payload,
               whose callee writes the slot null, is refused `(B-OutOfLine)`.  The base of a FIELD READ or a
               METHOD CALL is not a slot either: `v[i].n` and `v[i].m()` on a tagged element
               read the receiver through its tag first, so an absent element's field is the
               typed null and its method receives `nullref`, as a `S?` local's would.  A JOIN
               is a value too: beside an `if`, `else if` or `match` arm that reads a tagged
               slot, an arm that builds a record builds it as itself, not as a slot record
               of the function (`Parser::sibling_arm_expectation`); only in a `-> &τ?` place
               return, where every arm is a slot the caller writes through, do the arms keep
               the slot's spelling.
               The same clause holds for a nullable STRUCT-ENUM slot, whose absence is
               `(L-Null)`'s discriminant 0 in its own bytes rather than a tag beside a
               payload: a field or `vector<E?>` element read, or a variable viewing one, is a
               sub-reference into the holder and never itself null, so a value leaving that
               slot for a non-slot position — a local, a parameter, a return, a `??`/`?`
               subject, a field-read base, a condition — is read through its discriminant AT
               THAT POINT and answers `nullref` when absent (`Parser::read_through_enum_slot`,
               whose slot question is `Parser::null_test`'s own).  The null TEST and `match`
               read the slot and need nothing.  The writer half is the same rule: a source
               that may be null, written into such a slot, zeroes the discriminant when it is
               null, where the record copy it took copied nothing and left the old variant
               (loft#1529).
               And the pointer half has ONE value spelling: a read that names no record — an
               index past the end or before the front, a keyed miss, a zero child pointer —
               answers `nullref` AT THE READ (`DbRef::or_null`, the exit of
               `vector::get_vector`, the two `vec_get_or_raise` twins, `Stores::get_ref`,
               `State::get_record` and the C's `OpGetRecord` lowering, `c/body/keyed.rs`).  The slot spellings
               (`ABSENT_REC`, discriminant 0, a zero pointer) never leave their slot; a
               `DbRef` carrying a live `store_nr` with `rec == 0` is a reference whose
               HOLDER has no record, not an absent value, and only the total `rec` tests
               (`OpEqRef`, `OpConvBoolFromRef`, `is_absent_collection`) read it.  Handed up
               instead, that shape was present to the handle test and garbage to the copy
               (loft#1374).  Read from the DESTINATION end the same clause says a write to a
               place naming no record is DROPPED: `v[i] = e` past the end changes nothing and
               raises nothing, so the record copy answers `nullref` on both sides and returns
               (`State::do_copy_record` and the C's `loft_copy_record`, `src/c/loft_rt.h`,
               each of which also copies nothing from a null SOURCE — without that guard the
               copy indexes past the stores and the process dies on a program the compiler
               accepts).
  (L-Null-Text) absence of a `text` is an IDENTITY, never a content: a text is null or a byte
               string, and a byte string may hold NUL bytes anywhere — `""` and `"\0"` are
               present values (@P375).  Each representation spells null one way:
                 stored  — the UNSET handle (str_rec 0, the `nullref` above), never a record;
                 Rust    — whatever points at `text_null::NULL_TEXT`: the zero-length `&str`
                           there and the owned `String` of capacity 0 there;
                 a view  — no pointer (`Str`, the C runtime's `loft_str`);
                 C owned — a pointer with neither length nor room (`loft_text`).
               The homes: `text_null` (Rust), `loft_str_is_null` / `loft_text_is_null` (C),
               `Store::text_is_null` (stored) — `@C171`.  An image whose sidecar predates version 3 may
               hold a null as a record of one NUL byte, which a load reads as null
               (`Store::legacy_nul`).
```

`(L-Null-Which)` is there because the split above is decidable from the type and the code still
got it wrong: both halves are reachable through ONE `Type` variant, so a site that reads the
variant and not the marker picks a representation by accident.  Measured (loft#1316): the field
rewrite discarded `deps`, `reference<Leaf>?` and `Leaf?` laid out byte-identically, and writing
`?` on a pointer field silently replaced sharing with an inline copy — while on a reference graph
that returns to its own struct the inline form has no finite size, so a linked list's terminator
could not be declared at all.  A rule that says WHICH half applies but not HOW a site decides is
the incomplete kind this doc has been bitten by twice already (see the ⚠ above).

`(L-Null-Text)` is the same kind of record for the one scalar whose absence is not a bit pattern
in its own slot.  A text slot holds a HANDLE, and a value in flight is a pointer and a length, so
absence has to be something no byte string can be: the unset handle, a pointer no text has, or a
view with none.  A content spelling — a byte string chosen to mean absence — is a value a
program can WRITE, so input holding it would null every text built from it, in every place it
is held (the null-text matrix below measures every value through every place).  `text` therefore
reserves no writable value, unlike `integer`, `float` and `character`; the readers ask the one
home of their representation and never a text's bytes.

Neither half of the tag split is a new decision — both are what the code has shipped since
@PLN25 — so this records the boundary rather than moving it. The falsifier below covers `(L-Null)`; `(L-Null-Tag)`
is covered behaviourally by
`loft-suite/attic/scripts/1134-a-nullable-tuple-element-is-stored-behind-its-tag.loft`, whose zero-valued
first field is the cell that a size-and-offset golden cannot see — the same blind spot the ⚠
under the falsifier list already records for the sentinel half.

### The soundness invariant — no silent cross-version misread

```
  (L-Sound)   a reader whose layout identity id(P) differs from a store's RECORDED identity MUST
              reject-or-migrate, NEVER read the bytes raw.  A raw handoff is admitted ONLY when the
              two identities are equal.  Discharged by the .dschema sidecar (schema_sidecar): the
              stored id is compared before a byte is read; a mismatch is converted by a
              whole-image load or refused by a paged one (structures.md S-Gate).  An image with
              NO sidecar records no identity and is refused.
```

**In words.** The layout is allowed to change between builds — but a store written under an old
layout must never be *read* under a new one as if nothing moved. The sidecar records the layout
identity the store was written with; on load it is compared, and a mismatch routes to
migrate-or-rebuild. This is the layout analogue of heap.md's `H-Sound`: this doc defines the
cliff (what the bytes mean under a given layout), and the sidecar keeps the program from walking
off it (reading bytes under the wrong layout). Its absence is exactly the #477 failure — a layout
change noticed only by broken data. The gate matters most across a boundary the reader cannot see
behind: the **#522** working-set loader range-reads a REMOTE store over HTTP — it MUST verify the
remote store's layout identity (its `.dschema` / `layout_algo_hash`) before walking the bytes, or
it silently misreads data fetched over the network. `schema_sidecar::check_beside` / `classify` is
that gate, now applied across a network boundary.

A layout change (`(L-Align)` was one) changes the identity, so a store written by an older
build is refused by this rule or converted by the upgrade map
([DATABASE.md § the store upgrade](../DATABASE.md#a-changed-definition-the-store-upgrade)); it is never read under the new offsets.

### Releases a store skipped

```
  (L-Release)         a store records the release that wrote it (the writing program's
                      loft.toml `version`, the sidecar's `version=`).  A reader whose manifest
                      declares data_compatible_with = m refuses a store written by a release
                      below m — whatever its layout — naming the release data_bridge records,
                      and leaves it byte for byte as it was.  A store that records no release
                      predates the recording and passes the floor.
  (L-Upgrade-Routine) a program may write, per record type T, one
                      fn upgrade(from: Release, old: O, item: T) with O a struct.  Each record
                      of T converted from a store whose release is older than the program's
                      (or unrecorded, when the program records one) is passed to it once,
                      after its carried fields and its added fields' defaults, with from =
                      the store's release.  For such a
                      store T may lose and gain fields in one upgrade: the routine is what
                      carries a moved value.  For any other store the rename refusal stands.
  (L-Upgrade-Old)     old is filled from the stored record by field name, through the same
                      conversion a carried field takes; a field of O the stored record lacks
                      takes the value a constructor gives an omitted field (O's default),
                      never a value from another field.  O holds no reference.
  (L-Upgrade-Null)    a value T declares without `?`, stored with one — a field, the elements
                      of a list at any level, a member of a tuple: a stored value is carried, and
                      a stored null becomes the default, the value a constructor gives an omitted
                      field (its declared `= expr`, else the type's zero, for an enum the
                      variant of D-Enum; for `S?` to `S` the struct with its defaults).  This needs no routine, and holds for a store of
                      any release, also where the two layouts are otherwise equal (`integer?` and
                      `integer` are one layout): such a store is converted, not read raw, and one
                      that lost no `?` is read raw as before.  An O that declares the field with
                      `?` reads the null in old, and what the routine writes stands; a routine
                      that never writes the field is warned about where it is written.
                      Where the type has no default (an enum none of whose variants comes to an
                      end, D-Enum) and the field declares none, a store that holds such a null is
                      refused by the field's name, unless a routine runs on its record.  The row
                      of a stored reference allows null whatever its field declares, so it keeps
                      one.  The `?` of a list's elements is the sidecar's `elements=` fact; a
                      store without it is judged by its layout alone.
                      A loader that reads page by page does the same to each entry it copies,
                      before it is filed, where the two layouts are otherwise equal.  It runs no
                      expression, so where an entry asked for needs a default that is computed,
                      the whole load is refused by the field's name before anything is filed; the
                      way out is to load the store whole and save it again.  Entries that need
                      none load.
                      Why: an old store stays readable without a routine (@C216).
                      A function value follows it: the store names each function (types.md
                      `(D-Function)`), a name this program has gives that function, and any other
                      gives the default.
  (L-Upgrade-Source)  a project baseline records, per computed field (a default that reads
                      the record), the stored fields it reads — through nested structs too —
                      and the release that first recorded that line, carried across later
                      accepts.  A build that drops one of them while the computed field
                      remains is refused, unless the build has an upgrade routine for that
                      struct or data_compatible_with is at or above that release: an older
                      store would otherwise lose the value with no record that it existed.
                      The refusal, and every other change the baseline's stores cannot be
                      upgraded across, is the compiler's `layout-upgrade-refused` warning at
                      the stored type, `loft layout check`'s exit 1, and `loft package`'s
                      refusal to release; the three ask one function.  The baseline and the
                      check cover the types whose values outlive the program: those a store
                      or swap call hands over, every pub type of the project, and what they
                      hold — all of them when a store call's argument is an untyped
                      reference.
```

**In words.** A user who skips releases opens a store two layouts back.  The one-step
conversion sees only the two ends, so a value an intermediate release moved and the next one
dropped would be lost without a word; the drop and the add in one record are refused as a
rename.  The routine is the programmer's account of the steps in between: it is told which
release the store came from and reads the old fields it names, so it runs the steps that
release still needs.  A routine branch is retired by raising the floor.  The one move the
store cannot show — a value an intermediate release computed from a field the next one
drops — is caught where the drop is written: the baseline remembers what each computed field
was made of, so `loft layout check` names the field, the computed one and the release, and
asks for the routine or the floor.  Versions compare as
numbers (`Release`, `default/02_files.loft`), so `10.0` comes after `9.0`. A binary file written with `f#write` is not a store: its records carry the WIRE width
— the sum of the field widths, with no padding — so its format does not follow the store
layout, and `f#read` infers a record count from the same width.

---

## Deviations

**OPEN: 1.**  The closed record — `D-layout-1` to `-12` — is in
[layout-history.md](layout-history.md).

### D-layout-13 — OPEN (loft#2959): a tuple element's closure record is dropped <!-- doc-lint: ok -->
- **Violates:** `L-Ref` (the holder sentence: a capturing lambda written at a fn-typed slot
  has its record beside the id, in the holding record's store).
- **Where:** `src/parser/collections.rs` (the vector literal) and `src/parser/vectors.rs`
  (`fn_ref_slot_set`): both refuse a capturing lambda only when the ELEMENT type is
  `Type::Function`, so a tuple element `(text, fn)` passes, and the tuple builder's
  `OpChildRecInPlace` member write (`src/parser/fields.rs:3275`) has no record to write into.
- **Effect:** `vector<(text, fn(integer) -> integer)>` holding a capturing lambda answers
  `null` from the member call, both backends, no diagnostic (silent-wrong).
- **Removal:** refuse the shape with @C116's text (the 4-byte form, as every collection
  element is today), or carry the record as plans/252 S12 says; either makes the slot one of
  the two forms the rule allows.

## Conformance

Every rule is a program-independent fact both backends must agree on, and each has a standing
falsifier ([@PLN97](../plans/97-layout-contract/README.md)):

- **`L-Total` / `L-Scalar` / `L-Narrow` / `L-Ref` / `L-Struct` / `L-Enum` / `L-Tuple`** — pinned
  byte-exact by the **golden layout test** (`tests/layout_golden.rs` + `tests/golden/layout/`):
  record size + every field position + narrow encoding + collection element stride, over a corpus
  spanning every storage kind. Any change is a red diff; proven to fail on a #477-class
  perturbation. The **coverage audit** (exhaustive over `Parts`) keeps a new storage kind from
  slipping in unpinned.
- **`L-Release` / `L-Upgrade-Routine` / `L-Upgrade-Old` / `L-Upgrade-Null`** — `tests/store_upgrade.rs`, the
  `cell_a_*` step-9 cells: a store two releases back converted through the routine on every
  element and on the root, read by `store_load` and after `loft layout upgrade`, both backends;
  the same change refused without a routine, naming the release; a store that already took a
  step, and one a later release wrote, left alone by the routine; an `old` field the store
  lacks read as its default; the routine in a separate upgrade module; a store below the floor
  refused naming the bridge, byte for byte untouched, with and without a layout change.
- **`L-Upgrade-Source`** — `tests/store_upgrade.rs` `layout_check_*`: the sources recorded
  (nested and in-record), a dropped source refused naming it, each cure (routine, floor)
  clearing it, the first release carried across a re-accept, and an unrelated drop allowed;
  `parser_warns_on_an_upgrade_the_baseline_refuses` (the warning at the type, a changed kind,
  the silent cures, a warm program cache, a removed baseline) and
  `loft_package_refuses_an_upgrade_the_baseline_refuses` (the 2.0 baseline kept),
  `parser_warns_only_for_types_that_outlive_the_program` (stored, held, untyped, pub, and the
  silent type nothing stores).
- **`L-Align`** — `tests/layout_alignment.rs` asks `Stores::alignment_violations` of every
  finished type (the standard library and a corpus of the spellings that reach the layout
  differently), compares the restated tuple storage view with the `__tuple<…>` record's own
  layout, and pins hand-computed sizes; `Store::read` / `write` panic on a misaligned offset
  in every build, so the whole suite is the falsifier of the store half.
- **`L-Tuple`, the two views AGREEING under either spelling** — a tuple type written both with a
  type annotation and left inferred, in one program, resolves to one def with ONE layout, and a
  read through either spelling answers the same value
  (`a-tuple-type-written-both-ways-has-one-layout.loft`, both orders × four member kinds ×
  both member positions, each cell reading the tail as well as member 0 because the two models
  it used to pick between put the tail at 8 and at 12).  The golden layout test above pins the
  offsets a given spelling produces; this is the other half — that the SPELLING does not
  choose them.  See D-layout-8.
- **`L-Narrow`, the DECLARED width** — a `size(…)` that cannot hold the declaration's own
  `limit(…)` is refused at the declaration, naming both halves and how many values each admits
  (`102b-pass1-expected-errors.loft`).  Checked at the boundary in both directions: every width
  the stdlib declares is a tight fit and must keep parsing, and `limit(0, 100000)` is refused at
  `size(1)` and `size(2)` and accepted at `size(4)` and `size(8)`.  A plain `integer size(1)`,
  which declares no range, is refused too; `integer size(4)` is not, because four bytes hold
  exactly that range.  See D-layout-7 for what the silence cost.
- **`L-Narrow-Enc`** — `loft-suite/rules/layout/L-Narrow/1437-an-unsigned-four-byte-slot-decodes-unsigned.loft`, on
  both backends: a `u32` field, element, key and spatial axis at and past `i32::MAX`, plus the
  absence code, each read through the SCHEMA (record render, keyed lookup, ordering) and through
  the field's own op, which must agree.  The golden cannot see this rule — the encoding does not
  move a byte — and neither can a same-backend comparison, because both backends read the schema
  through the same `Parts`.  What scores it is the two ROUTES to one field disagreeing.  Its
  controls are the load-bearing half: an `i32` element, field, and descending key must keep the
  SIGNED decode, which a cure that simply made four bytes unsigned fails and every unsigned cell
  passes.

- **Both backends** — `loft-suite/attic/scripts/509-layout-parity.loft` constructs the corpus and asserts the
  read-path (narrow widths, the nested-vector stride at runtime, tuple packing, enum tag+fields) on
  interpreter, `--native`, and wasm: a value-corrupting ABI divergence fails on the divergent
  backend. (D-op-1's differential falsifier applies here as elsewhere.)
- **`L-Null` / `L-Null-Which`** — the golden renders a nullable and a not-null field identically
  (same size, same offsets); nullability lives in the schema, not the hash.  The golden compares
  a `τ?` with its own dense twin, so it cannot see a `τ?` given the WRONG half's representation —
  `reference<Leaf>?` laid out as a well-formed `__nullable<Leaf>` and every size check passed.
  `loft-suite/rules/layout/L-Null/a-nullable-pointer-or-handle-keeps-its-representation-and-its-sentinel.loft` scores that on
  behaviour instead, on both backends: the marked field must SHARE (write through the source, read
  it through the field) and the unmarked one must COPY, which is the pair no layout dump
  distinguishes.  The VALUE spelling — a read that names no record answers `nullref` —
  is `loft-suite/attic/scripts/1374-an-absent-pointer-leaves-its-slot-as-nullref.loft`, both backends
  under strict stores: an index past the end and before the front, a `hash`, `sorted` and
  `index` miss, each through a local bind, a declared local, a `S?` argument, a `-> S?`
  return and its bind, a copy-bind, an inline test and a field read, with every source
  PRESENT as the control (a write through the handle must reach the container, which a fix
  that copied would fail).  The tagged receiver of a field read and a method call is
  `153-a-tagged-element-read-by-a-variable-index-is-one-null.loft` and
  `153-a-method-call-on-a-tagged-element-reports-the-undischarged-receiver.loft`.
  ⚠ **`L-Null-Tag`'s list of INLINE positions is what the cycle report has to reach, and it
  reached one of them (2026-09-10).**  This rule names *"a `vector`/keyed element, an embedded
  field, a tuple member"*, and `(L-Null-Which)` cites `Data::has_value_cycle` for reading the
  same share-marker bit — but that walk matched a BARE `Reference`, so four of the five routes a
  field reaches a record's bytes through were invisible to it.  A type it cannot see has no
  finite size, so the reader met the record builder instead of the diagnostic: `type layout: …
  field 'next' has no position (u16::MAX)` for `next: Node?` — the way a linked list is actually
  written — and, for a tuple member, an internal compiler error (`attempt to add with overflow`
  in the offset accumulator) on both backends.  The edge question has one home now
  (`Data::inline_field_defs`, exhaustive over `Type`), and the walk asks ENUMS as well, whose
  variants are children rather than attributes.  Guards: nine cells in `tests/parse_errors.rs`
  from `type_cycle_self_through_an_optional_field`, each measured failing beforehand, against
  seven controls that must keep compiling — `reference<S>?`, `vector<S>`, `vector<S?>`, a
  `reference` tuple member, a value-enum field, an acyclic struct-enum field, and
  `reference<E>` in a variant.  The controls are the load-bearing half: following an enum edge
  is what could start reporting a cycle for every program that puts an enum in a struct.

- **`L-Null-Text`** — the null-text matrix, `loft-suite/rules/layout/L-Null-Text/null-text-through-*.loft`
  (written by `scripts/null_text_matrix.py`, each answer computed by hand), on both backends: every
  value — null, `""`, `"x"`, a lone NUL as a literal, a slice and a byte buffer, two NULs, a
  trailing NUL — through every place a text is held (a parameter, a local, an accumulator, a
  field, a vector element, a hash and a sorted key, a tuple member, a yield, a `par` result, a
  saved image), read by every text operation, answers by its value alone.  An image written
  before the identity null still reads its nulls:
  `tests/store_upgrade.rs::cell_an_image_holding_the_nul_record_reads_null`.
- **`L-Null-Text`**, one document — `loft-suite/rules/formatting/F-Render/1270-an-absent-text-is-one-absence.loft`, on both backends:
  every way of SAYING absent (literal `null`, an omitted field, an assignment, a call, a parse)
  writes ONE document and round-trips to itself, while an allocated `""` stays a present value.
  The `""` cells are the control — a fix reading "no characters" as absence passes every null
  cell and fails those.  A layout golden cannot see this rule at all: both spellings occupy the
  same four bytes, so what differs is the VALUE in them.

  ⚠ **That falsifier covers the first half of the rule only, and the second half broke under
  it (2026-08-22).** `L-Null` says two things: a nullable field has the same BYTES as its
  not-null form, and absence is a SENTINEL in those bytes. The golden tests the first — sizes
  and offsets — and cannot see the second, because a sentinel is a value and the golden
  compares layout. So a writer may spell absence any way it likes and the golden stays green:
  loft's `JsonValue` JSON walker wrote the zero code into one-byte widths, so an absent `u8?`
  read back as the VALUE `0` and an absent `boolean?` as `false`, while every layout gate
  passed. The sentinel half is now enforced structurally instead — the encodings live at one
  address (`Stores::write_absent_value` / `Stores::write_narrow_value`, the write-side twins of
  `Stores::is_null`) and both JSON walkers call them, so a second spelling has nowhere to live.
  Behavioural guard: `loft-suite/attic/scripts/json-walker-absent-field.loft`, both backends.
- **`L-Sound`** — `src/schema_sidecar.rs` tests: an unchanged store → `Identical` (raw handoff); a
  changed layout → detected (`SchemaVerdict::Changed`), a garbage sidecar → `Unreadable`, each
  mapping to `CorruptReason::SchemaMismatch`. The layout identity a store records is
  `Stores::layout_algo_hash`, itself pinned by the golden.
