<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/formatting.md — semantics for text formatting & interpolation (strict)

**Catalogue:** @F (text formatting), @PLN89 (differential oracle). Behaviour sources:
[LOFT.md § Strings](../LOFT.md), [STDLIB.md](../STDLIB.md); fault-safety is @C66 / @P376.

> **Rules then deviations** (see [README](README.md)). This is the relation for **string
> interpolation** — the `"…{e}…"` template — and the **value→text rendering** every scalar and
> heap type obeys. It extends [operational.md](operational.md) (eval order, the null sentinels,
> uncomputable→null) and [heap.md](heap.md) (a struct/vector renders by walking its store). Every
> rule is a **user-visible contract** verified on both backends.

## Notation

Uses [operational.md](operational.md)'s `⟨e, σ⟩ → ⟨e', σ'⟩`. Write `⟦v⟧_f` for the **text
rendering** of value `v` under an (optional) format spec `f` — the text that an interpolation
`{e:f}` produces once `e` has evaluated to `v`. A **template** is a string literal `"s₀{e₁:f₁}s₁…"`
of interleaved literal runs `sᵢ` and interpolations `{eᵢ:fᵢ}`.

---

## Rules

### Interpolation & escape — `{e}` splices a rendered expression

```
  (F-Interp)  a template "s₀{e₁:f₁}s₁…{eₙ:fₙ}sₙ" evaluates each eᵢ LEFT TO RIGHT
              (operational.md E-Left) and produces the text  s₀ · ⟦v₁⟧_f₁ · s₁ · … · ⟦vₙ⟧_fₙ · sₙ
              (`·` is concatenation).  eᵢ is an ARBITRARY expression — a variable, field access
              `a.b`, index `v[i]`, call `f(x)`, arithmetic — parsed at full language level.
  (F-Escape)  inside a template `{{` denotes a literal `{` and `}}` a literal `}`; a single `{`
              opens an interpolation.  Everything else outside `{…}` is copied verbatim.  A
              single `}` with no hole open, and a `{` whose hole does not close on its own line,
              are STATIC errors (`format-unescaped-brace`, `format-unclosed-hole`) — never
              copied, because either reading of the author's intent is a guess; the cure,
              doubling, is what `loft fix --apply` writes.  Both quote forms, `"…"` and
              `` `…` ``, and every position a text literal can stand in obey it alike; and
              in both, `` \` `` is a backtick, as `\"` is a quote.
```

**In words.** `"hi {name}, {a + b} left"` renders the literals unchanged and splices each
`{…}` by evaluating the expression and rendering its value; the pieces are concatenated in source
order. To put a real brace in the output, double it — `"{{lit}}"` renders `{lit}`.  A lone brace is
not quietly copied: `"a}b"` and `"a{b"` are refused, naming the fix. The braces
hold *any* expression, not just a bare name (verified: `{42:#x}`, `{col}`, `{a / b}`).

### Desugaring — a template is a text accumulator, one sink for both backends

```
  (F-Desugar)  a template compiles to a fresh TEXT accumulator: clear it, then for each piece
               append the literal run and append ⟦vᵢ⟧_fᵢ; the template's value is that text
               (type `text`).  Both backends route rendering through the SAME functions
               (`ops::format_*`, and the store walker for heap values), so ⟦v⟧_f is
               backend-independent by construction.
```

**In words.** `"…{e}…"` is not a hidden `+`-chain of separate strings; it builds one text buffer
by appending each rendered piece. Because the interpreter and `--native` call the identical
rendering code, the produced text is the same on both — this is what makes formatting a *rules*
doc (a written contract) rather than a place the backends can drift. `F-Desugar` is the DEFAULT
lowering; where the template's expected type is a **target** (`F-Target` below) the same syntax
lowers to method calls instead, and the template's value is that type rather than `text`.

### Targets — the same template builds a VALUE instead of text (@PLN124)

```
  (F-Target)     when a template is CHECKED AGAINST a type τ that opts in, it does NOT build text:
                 it lowers to a fresh τ and, in source order, runs τ's  operator lit(s)  for each
                 literal run and  operator hole_<kind>(v)  for each interpolation (Op-Hook).  The
                 template's value is the τ.  A type opts in by DEFINING those operators
                 (structural, like an interface — there is no annotation).  The kind is DERIVED from the hole's type, never chosen:
                   text/text? → hole_text · integer → hole_int · float → hole_float ·
                   single → hole_single · boolean → hole_boolean · character → hole_character ·
                   a struct/enum → hole_<type name in method case> (`SqlIdent` → hole_sql_ident,
                   an acronym run breaking at the last capital: `SQLIdent` → hole_sql_ident).
  (F-Target-Pos) the expected type is taken from every position that has one: an ANNOTATED
                 binding (`q: Query = "…"`) or a reassignment of a local typed τ, a struct-literal
                 FIELD, a call ARGUMENT (any position, a method's included) and a RETURN position
                 (the body's tail, an early `return`, either branch of an `if`, a lambda's body).
                 A HOLE is not a position: the template's own expected type does not reach into
                 it, so a literal in a hole is a value handed to `hole_text` — while a call
                 written in the hole targets its own parameter as it does outside one.
  (F-Target-Kind) a hole whose kind the target does not define is a STATIC error — "Query has no
                 `operator hole_int(self: Query, v: integer)` — declare one to accept this hole".
  (F-Target-Spec) a format SPEC on a hole of a target template is a STATIC error — "a format spec
                 has no meaning on a Query hole — the value is handed to the type, not rendered".
                 F-Spec applies to text templates only.
```

**In words.** The point is that a value which has been rendered into text can no longer be told
apart from text the author wrote. A target keeps them separate: the type sees the author's bytes
through `lit` and each interpolated value through a `hole_…` method, so an interpolated value has
no route into the syntax — which is what lets a library build a SQL statement, a shell command or
a path in which a value can never *become* syntax. Because the method name is derived from the
hole's type rather than chosen, a target and the parser cannot disagree about what a hole is
called, and the diagnostic names the exact method to add. There is no new syntax: the same
`"…{e}…"` either builds text or builds a `Query`, decided entirely by the type it is checked
against.

### Rendering per type — the default form, and null

```
  (F-Mode)    a value becomes text in one of TWO modes, chosen by the spelling and never by the
              type (@C177):
                DISPLAY  `"{x}"`, `x as text`, every display spec (width, alignment, a radix, a
                         type's own named spec)  — a type with its own `operator to_text` renders
                         by it at EVERY depth: the value, a vector's element, a struct's field,
                         a variant's field, a tuple member; a type without one by (F-Render).
                DATA     the `:j` spec (`:#j` pretty)  — (F-Render) at every depth; an override
                         is never called, the value itself included.
              Only DATA text reads back (`text as T`).  A type that has no `operator to_text`
              and holds none writes the same text in both modes.
  (F-Render)  ⟦v⟧ (no spec) renders by the value's type:
                integer / long      decimal digits            null (i64::MIN)  → "null"
                float / single      shortest round-trip form (F-Float-Text)  null (NaN) → "null"
                boolean             "true" / "false"          null (0xFF)      → "null"
                text                the characters as-is      null (no text)    → "null"
                character           the single codepoint      null (0)         → ""  (nothing)
                enum                the variant name          null (0xFF disc) → "null"
                struct-enum         "V {field:value,…}"  — the variant's name, then its fields
                vector              "[e₀,e₁,…]"  (compact, elements rendered by F-Render); a
                                    slice `v[a..b]` is the vector it makes (Slice-Value), so
                                    `"{v[a..b]}"` reads as `s = v[a..b]; "{s}"` does, a spec
                                    applying to the whole
                hash, sorted, index, spatial, trie
                                    "[r₀,r₁,…]"  — the list of its records, as a vector renders: a
                                    sorted / index in its key order, a hash in key order, a spatial
                                    or trie in its tree's order; the same as a struct's field of
                                    that type, and under every spec a vector takes (`:j`, `:#`)
                struct              "{field:value,…}"  (compact loft form; the `:j` spec → JSON)
              A text or character held INSIDE a vector, a collection or a struct renders
              quoted — `"bb"`, `'b'` — so `["a","b"]` and `["a,b"]` read apart; the quotes only
              delimit, and nothing inside them is escaped (the `:j` form escapes).  At the top
              of a hole it renders as-is, by the rows above.
              A struct-enum value renders by the value, never by the type it is held as: a
              variant held as itself (`c = NdInt { n: 7 }`, a `-> NdInt` result) renders as it
              does held as its enum (`NdInt {n:7}`), and it takes its enum's own
              `operator to_text` (F-Mode) — so a widening, a call or an annotation never
              changes what a value reads as (loft#2730).

  (F-Render-Fields)  a struct renders EVERY field it declares, in declaration order — a null
                field as `null`, and under `:j` as JSON `null` (@C143).  Nested records and the
                elements of a vector follow the same rule.  The only fields left out are the ones
                that are not values of the record: the `enum` discriminator of a variant, an
                internal `#`-named field, and a secondary view of records a sibling field owns.
```

**In words.** Each type has one canonical text form. A **null** of any type renders as the literal
word `null` — the single exception is a null **character** (codepoint 0), which renders as nothing
(so iterating text past its end appends no garbage). A vector is a compact bracketed list; a struct
is a compact `{field:value}` form, and the `:j` spec switches it to JSON with quoted keys (verified:
`{r:128,g:0,b:128}` vs `{"r":128,"g":0,"b":128}`).  A field holding null is shown, not dropped:
`Point { x: 3, y: null, label: null }` renders `{x:3,y:null,label:null}`, and under `:j`
`{"x":3,"y":null,"label":null}`, so a rendering says what the record holds and the JSON form
reads back to the same value.

**Display text and data text are different promises (F-Mode).**  Text a PERSON reads — `"{x}"`,
`println`, `x as text` — shows a type the way its author chose, through its own
`operator to_text`, wherever the value sits: a `DateTime` field prints as its author formats a date, not as
`{ms:1796…}`.  Text a PROGRAM reads back — the `:j` form — is the built-in rendering, always:
an author's `to_text` is written for people, and nothing checks that it can be parsed, so a
serializer that called it would write text no reader can take back.  Write `:j` wherever text is
stored or sent to be read again; for a type with no `to_text` of its own (and none inside it) the
two forms are the same text.  Inside a record or a vector a null of every type is the word
`null` — a null character too, since an empty spelling there would not read back.

> **A TUPLE has no row here, and its absence is a DECISION rather than a gap.**
> `"{t}"` on a `(integer, integer)` is `error: Cannot format type (integer, integer)`, and
> [TUPLES.md § Non-goals](../TUPLES.md) declares whole-tuple formatting a compile error, with
> the cure named: a named struct, or element-by-element access. The row is stated as absent
> because a reader checking `(F-Render)` against the compiler finds a refusal the rules do not
> mention and reads it as an unruled edge — which is a report, not a defect. Its neighbour
> `(T-Absent)` gives the reason a tuple is the type that keeps meeting this: *"a tuple has no
> faithful document form anyway"*, which is the same argument one level down. A tuple's
> MEMBERS render by their own rows, so `"{t.0}"` is the supported spelling.
>
> **The refusal reaches a tuple through an AGGREGATE too (2026-09-22).** It used to be asked
> of the formatted type alone, so `"{v}"` over a `vector<(integer, text)>`, and a struct with
> a tuple FIELD, took the record walker instead and rendered the synthetic `__tuple`'s member
> names: `[{_0:1,_1:"a"}]`, an internal spelling the language does not have. A rendering that
> reaches a tuple at any depth is refused, naming the tuple and the cure.
>
> ⚠ **`:j` is the exception, and it is one the documentation makes**: the JSON chapter states
> that *"a tuple is an object with `_0`, `_1` … keys, not a JSON array"* and pins it
> (`tests/docs/24-json.loft`). There `_0` is a key in a serialisation rather than a name shown
> to a reader, so it stays. That leaves this row's *"no faithful document form"* in tension
> with a documented document form — recorded as INCONSISTENCIES.md § 28 for the owner rather
> than settled by the code.

### An out-of-line child renders as its value

```
  (F-Render-Child) an out-of-line field (layout.md `L-OutOfLine`) renders as the value it
              holds — the nested record or variant, or `null` — in every mode, and the text
              parse reads that form back into a fresh child.  Data of any depth is read,
              rendered, copied, compared and released, whatever it nests through: a record's
              LAST field's child is walked as a loop, so a list of any length takes no stack per
              link, and so are a collection's elements when == or a copy meets them; a render
              and a typed read, which go one call deeper per other level, take no more of one
              stack than a bounded number of levels — past it the interpreter walks again on a
              stack sized to the data, and C continues on a fresh stack every segment.  The
              depth of a document read is the input's to choose, so no depth is refused.
              The one exception is a typed read on wasm, whose host gives a module one stack:
              it refuses a document nested more than 512 deep, counted as json_parse counts it,
              with an error in `#errors` and the defaults of any refused document (WASM.md).
              Where the machine gives no stack to go on with, a read answers a parse error and
              a render ends the program with "out of memory"; neither goes on in a stack that
              cannot carry it.
```

### A reference renders as a pointer to its target

```
  (F-Render-Ref)  a stored `reference<T>` (non-null) renders as a POINTER to the record it names,
              never as the store's own numbers: `{"$ref":"#/leaves/1"}` in every form — the reserved
              keys `$ref`, `$refs` and `$value` are quoted, being no loft names.  The pointer is an RFC 6901 JSON Pointer from the top of the
              document: a field contributes its name, an element of a vector, a hash, a sorted, an
              index, a spatial or a trie its POSITION in the list the collection renders as.
  (F-Render-Refs) a reference whose target the written value does not reach brings the target
              along: the document gains ONE reserved member, `$refs`, a list of those targets in the
              order a reference first meets them, each rendered as its own record (and by this rule,
              so a target's references are resolved the same way), and the reference points into
              it (`#/$refs/0`).  Without such a reference the document has no `$refs` and is what
              (F-Render) writes.  A value that renders as an object gains `$refs` as its last
              member; any other value is wrapped as `{"$value": …, "$refs": […]}`.  Nothing here
              is an error, at compile time or at run time: every reference names a record that
              can be written.
  (F-Read-Ref)    the text parse reads both forms back: `$refs` targets are built inside the
              result's own store, and every pointer resolves to the record it names, so two
              references to one target name one record again.
```

**In words.** A reference is a link, so its text form is a link: the place of the target in the
same document, written as a standard JSON Pointer.  A reference into another value's store (the
common case — every heap value owns its own store) has no place in the document until the writer
adds one: the target is written once more under `$refs`, at the end, and the reference points
there.  Only what the written value can reach is added, which is the target itself and what it in
turn refers to; the rest of the other value is not part of this document.  What a document cannot
carry is the identity of the original variable: read back, a `$refs` target is a record of the
result, shared by every reference to it, not the record in `other` it was written from.
Two consequences of writing the collection's list form: a pointer into a keyed collection is the
element's position in key order, and a group of collections over one element type
(collections.md `Col-Group`) is written, and pointed into, through the member that owns its records:
its first vector, or its first member where it has none.

### A float as text, and text as a float

```
  (F-Float-Text)  every conversion between a float (or single) and decimal text rounds
                  CORRECTLY to the nearest, an exact tie to the EVEN digit — IEEE 754's
                  roundTiesToEven — on every backend (@C156):
                    ⟦v⟧, no spec   the SHORTEST digit string that reads back as v; of the
                                   strings of that length that read back, the one nearest v;
                                   an exact tie between two to the even last digit, and when
                                   only one of the two reads back (just below a power of two
                                   the gap towards zero is the narrower) that one.  A single
                                   takes its own shortest form, at most 9 digits.  The digits
                                   are laid out without an exponent: `1e21` is
                                   `1000000000000000000000`, `1e-7` is `0.0000001`.
                    ⟦v⟧ with .P    the EXACT binary value rounded to P decimals, a tie to even:
                                   `{0.125:.2}` is `0.12`, `{2.5:.0}` is `2`, and `{2.675:.2}`
                                   is `2.67` — 2.675 is held as 2.67499999… .
                    t as float?    the float nearest the decimal t, a tie to even.  t is
                                   `[+-] digits [. digits] [(e|E) [+-] digits]` with at least one
                                   digit (`.5` and `5.` are numbers), or `inf`, `infinity` or
                                   `nan` in any case; any other text is null.
                  A sign is kept: `-0.0` renders `-0`, and a negative value that rounds to
                  zero keeps its minus (`{-0.0004:.2}` is `-0.00`).  An infinity renders
                  `inf` / `-inf`; NaN is the float null and renders `null` (F-Render).
```

**In words.** One rounding rule for the three conversions, the one IEEE 754 makes the default
because it has no bias: a value exactly halfway rounds to the even digit, so a long run of
such values rounds up as often as down.  The shortest form is what lets a float be written and
read back unchanged with the fewest digits; when two strings of that length are equally near,
the even one is taken, as `.P` and parsing already did.  The tie is rare — it needs the value's
exact binary expansion to end one digit past its shortest form — and a single is where it
shows: `1549.40625` as a single is `1549.4062`.  `.P` rounds the value the program HOLDS, not
the literal it was written as, which is why `2.675` with two decimals is `2.67`.

### Format spec — width, alignment, padding, precision, radix, sign

```
  (F-Spec)   after `:` a spec tunes ⟦v⟧_f:
               width N            minimum field width (numbers right-, text left-aligned by default);
                                  digits, or the name of an integer variable in scope (`{n:w}`)
               < > ^              force left / right / centre alignment
               0N                 zero-pad a number to width N
               .P                 fixed P fractional digits (float/single; F-Float-Text); on a
                                  text its maximum width: the rendering is cut to its first P
                                  characters before the width pads it (`{s:8.3}`)
               x  X  b  o  d     integer radix: hex / HEX / binary / octal / decimal
               #                  prefix the radix marker (`0x`, `0b`, `0o`)
               +                  always show a sign on a number — integer, float and single
                                  alike; a negative number keeps its own sign, and `null`
                                  (a sentinel, not a number) takes none
             width counts Unicode CODEPOINTS, not bytes, and a width at or below zero
             asks for no padding — the renderers reach one by subtracting a sign or a
             radix marker they emitted first.
             The flags may be written in any ORDER (`+<8.3` and `<+8.3` are the same spec).
             A type with an `operator to_text(self, spec: text)` OWNS the rest of its spec:
             the field-shaping front — a fill before an alignment, `<` `>` `^`, a width
             (digits not starting with `0`, or the name of an integer variable in scope) —
             pads what the operator returns, and the rest reaches the operator as written:
             `{dt:>12date}` is `to_text(dt, "date")` right-aligned in 12, `{m:0.00}` is
             `to_text(m, "0.00")`.  Any other word is the type's: `{t:compact}` hands it
             `"compact"`.  A rest of `j` or `#j` is the DATA form (F-Mode).  An
             `operator to_text(self, spec: text, width: integer)` also receives the hole's
             width — `0` when the hole names none — and the language still pads what it
             returns, so an answer that fills the width comes back unchanged: `{t:cols}` is
             `to_text(t, "", cols)` padded to `cols`.  A value with no hole of its own — a
             vector's element, a struct's field, `t as text` — receives `""` and `0`.  A hole
             in a generic instance hands both on as its hand-written twin does (G-Mono).  A
             `to_text(self)` owns no spec: its hole takes the grammar above, a width pads its
             text, and any other part is refused (F-Spec-Exec).
  (F-Spec-One)   a type has ONE `operator to_text`; a second is refused.  Its shape decides
                 what every hole hands it — `(self)` nothing, `(self, spec)` the spec,
                 `(self, spec, width)` the spec and the width — so no shape can hide another.
  (F-Spec-Block) a rendering of more than one line is padded as a BLOCK: the block is as wide
                 as its widest line (in codepoints; the empty remainder after a closing `\n`
                 is no line), the alignment places the block in the field, and every line is
                 filled out to the field's width, so a table keeps its shape.  A field no
                 wider than the block pads nothing.  One line is the case F-Spec states.
  (F-Spec-Zero)  the `0N` pad fills the NUMBER, so anything the renderer emitted ahead of
                 the digits stays in front of the zeros: `{-1:04}` is `-001` and
                 `{255:#06x}` is `0x00ff`.  Every OTHER pad character shapes the rendering
                 as a whole.  `null` is a sentinel rather than a number and so takes NO
                 zero pad on any type (`{n:08}` is four spaces and `null`), by the same
                 line F-Spec draws for the sign; a non-zero fill still applies to it.
  (F-Spec-Radix) which radixes a hole admits is decided by the renderer its TYPE has:
                 integer/long take `x X b o d` (and `#`), a vector/struct/enum takes the
                 JSON switch `j`, and every other type renders exactly one way and so takes
                 the decimal default alone.  A `.P` precision is admitted by `float` and
                 `single` — they are the types that HAVE fractional digits — and by `text`,
                 whose `.P` is a maximum width (F-Spec).
  (F-Spec-Fill)  a spec may open with a FILL character, which pads instead of a space
                 (`{s:*>6}` is `**​**ab`).  It comes FIRST, before the flags, and it is a
                 single token that is not itself a flag — so a DIGIT can never be one, and
                 `0>5` is not fill-`0` right-align-5 but the comparison `0 > 5`.  `0N`
                 (F-Spec above) is how a number is zero-padded.
  (F-Spec-Exec)  every part of a spec reaches the renderer for the hole's type, or the
                 program is REFUSED.  A part that type cannot execute — a radix or a
                 precision outside the sets F-Spec-Radix gives it — is a static error
                 naming the part; it is never dropped, because a dropped part is a wrong
                 rendering that nothing reports.  The refusal is stated per RENDERER and
                 not as a list of types, because a list is the shape that cannot say what
                 it left out.
```

**In words.** `{1:03}` is `001`, `{42:#x}` is `0x2a`, `{334.1:.2}` is `334.10`, `{"abc":>7}` is
`    abc`. Numbers pad on the left (right-aligned) and text pads on the right (left-aligned) unless
an explicit `<`/`>`/`^` overrides it; the width is measured in characters, so a multi-byte glyph
still counts as one column.

**A spec tunes ⟦v⟧, so it composes with `F-Render` for EVERY type — there is no type whose
rendering a width cannot pad.** `{c:>5}` on a character, `{v:>12}` on a vector and `{p:*^16}` on a
struct all pad the form `F-Render` gives them, exactly as `{"abc":>7}` pads text. Field-shaping
(width, `<`/`>`/`^`, the pad token) applies to the rendered result; the flags that choose the
RENDERING itself (`#`, the `:j` radix) belong to `F-Render` and are not field-shaping.

That composition decides the one edge worth stating: a **null character renders as nothing**
(`F-Render`), so `{nc:>3}` is three pad characters — a full field of them, not an empty string.
Nothing is still a rendering, and a width pads whatever the rendering is.

### Fault-safety — an uncomputable inside `{…}` renders `null`, never halts

```
  (F-FaultSafe)  a fault-prone operation inside an interpolation (÷0, index OOB, a field of null)
                 follows operational.md E-Uncomp: it yields the null VALUE, and the interpolation
                 renders it as `null` — the same rendering any null of its type gets (F-Render),
                 never annotated with the fault's cause (@C142).  The program continues: formatting
                 a value NEVER traps or halts — the template always produces text.
```

**In words.** `"{a / b}"` with `b = 0` renders `null` rather than crashing the program: no
operation halts (@C80), so building a diagnostic string can never itself fault.  The fault is
reported as it is anywhere else — one log line under `(E-Report)` — because the hole keeps the
plain operation; a `??` inside the hole takes the silent peer as it does outside.  The null a fault yields is the
null any other null is: `"{a / b}"`, `"{v[9]}"` and `"{c}"` after `c = a / b` all render `null`,
whatever type the hole has, so a rendering never depends on where in the expression the fault sat.
A null whose type has its own `operator to_text` renders `null` too: the hole tests for the null
first, so the user's function is never called with a null `self`.

---

## Deviations

**OPEN: 0.**

The full register — every entry, open and closed, with its dates and issue numbers — is
the companion [formatting-history.md](formatting-history.md).

## Conformance

- **Interpolation + escape (`F-Interp` / `F-Escape`)** — `"{{lit}}"` is `{lit}`; `"{40 + 2}"` is
  `42`; `"{col}"` renders the struct.
- **Per-type render + null (`F-Render`)** — `"{true}"` is `true`; `"{[1,2,3]}"` is `[1,2,3]`;
  `"{col}"` is `{r:128,g:0,b:128}` and `"{col:j}"` is `{"r":128,"g":0,"b":128}`; `null as integer?`
  renders `null`.
- **Null fields (`F-Render-Fields`)** — `Point { x: 3, y: null, label: null }` renders
  `{x:3,y:null,label:null}` and, under `:j`, `{"x":3,"y":null,"label":null}` on both backends,
  nested and inside a vector alike (`loft-suite/rules/formatting/F-Render-Fields/a-record-renders-its-null-fields.loft`).
- **Format spec (`F-Spec`)** — `"{1:03}"` is `001`, `"{42:#x}"` is `0x2a`, `"{334.1:.2}"` is
  `334.10`, `"{\"abc\":>7}"` is `    abc`, `"{0.5:+.3}"` is `+0.500`.  **A differential
  oracle cannot see a flag both backends drop** — `+` was honoured on an integer and
  ignored on a float for as long as the suites had no cell for it, and the two backends
  agreed throughout (loft#1087).  The `+`-on-a-float cells are in
  `tests/scripts/14-formatting.loft` for that reason: what pins a rule is a cell that
  spells out the expected string, not the agreement of two implementations.
- **Fault-safety (`F-FaultSafe`)** — `a = 5; b = 0; "{a / b}"` is `null` on both backends, and
  the program continues; so are `"{v[9]}"` on `v = [1, 2]` and `"{5.0 % 0.0}"` — no hole kind
  shows a fault's cause (`loft-suite/rules/formatting/F-FaultSafe/a-hole-whose-value-faults-or-is-null-renders-plain-null.loft`); a
  null `T?` whose type has an `operator to_text` renders `null` without calling it
  (`loft-suite/rules/formatting/F-FaultSafe/a-hole-whose-value-faults-or-is-null-renders-plain-null.loft`).
- **Target (`F-Target`)** — with `lit` + `hole_text` + `hole_int` on `Query`,
  `q: Query = "SELECT * FROM t WHERE name = {name} AND id = {n}"` leaves `len(q.parts) == 2` and
  `q.values == ["ada", "7"]` — identical on both backends; the same template assigned to `text`
  renders the ordinary string. The two refusals (`F-Target-Kind`, `F-Target-Spec`) reject on
  `--dump` / `--interpret` / `--native` alike (the D-op-2 driver-agreement facet).

D-op-1's falsifier applies: any program where the interpreter and `--native` disagree on a rendered
string is the definitional error this doc names.
