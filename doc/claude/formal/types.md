<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/types.md — type system & conversion relation (strict)

**Catalogue:** @F3 (scalar types), @F4 (width integers), @F5 (type conversions), @F1 (null / Optional). Roadmap: @PLN88, @PLN25.

> **Rules then deviations** (see [README](README.md)). The rules are the target loft's
> front end should satisfy; the deviations are where today's code breaks them, to be
> driven to zero. Analysis/rationale lives in [../TYPING_RELATION.md](../TYPING_RELATION.md)
> (the lens) — entries here link to it instead of re-explaining.

## Notation

- `Γ` — typing context (variable ⟼ type bindings).
- `τ, σ` — types (the `Type` enum, `src/data/types.rs`).
- `&τ` — a **reference type**: the type of a variable that is a live link to a τ-lvalue
  (read/write-through): a type constructor and one of the four bindings (binding.md `B-Bound`),
  introduced with its link semantics in [binding.md](binding.md).  In *this* doc it appears only
  in the conversion relation — it reads through to its referent (`C-Ref`).
- `Integer[a,b]` — an integer type with closed value range `[a, b]` (the `IntegerSpec`
  min/max). `integer` = `Integer[i64::MIN+1, i64::MAX]` outside the 32-bit regime and
  `Integer[i32::MIN+1, i32::MAX]` inside it (`(W-Name)`, § The 32-bit regime) (symmetric — the reserved null
  sentinel `i64::MIN` is EXCLUDED from the value range; see
  [operational.md `(E-Null)`](operational.md)); `u8` = `Integer[0, 255]` (a *non-null* `u8`;
  a nullable `u8?` reserves `255` for null, so its non-null values are `[0, 254]`); etc.
- `τ ⤳ σ` — **conversion**: a value of `τ` is accepted where `σ` is expected, with no
  explicit cast. This is the *only* implicit coercion in the language.
- `⊔` — the **join** (least type containing both); for integers, the range-union's
  enclosing `Integer[min a c, max b d]`.

---

## Rules

### Judgments — bidirectional, two modes only

```
  (T-Syn)   Γ ⊢ e ⇒ τ        e synthesises its own type τ
  (T-Chk)   Γ ⊢ e ⇐ τ        e is checked against an expected τ
  (T-Sub)   Γ ⊢ e ⇒ τ ,  τ ⤳ σ   ⟹   Γ ⊢ e ⇐ σ
```

**In words.** loft works out a type in one of two directions: either the expression tells
us its type (`⇒`, *synthesis*), or the surrounding code already expects a type and we
check the expression against it (`⇐`, *checking*). `(T-Chk)` is the **single** carrier of
"the expected type" — there is exactly one checking mode, pushed structurally into
sub-expressions (literals, lambda bodies, variant references, read targets). There is no
other channel for an expected type.

```
  (T-Chk-Vec)    Γ ⊢ [e₁ … eₙ] ⇐ vector<τ>   ⟸   ∀i. Γ ⊢ eᵢ ⇐ τ
  (T-Chk-Lam)    Γ ⊢ (\x.e) ⇐ fn(σ)→τ         ⟸   Γ, x:σ ⊢ e ⇐ τ
  (T-Chk-Var)    Γ ⊢ V ⇐ Enum E               ⟸   V ∈ variants(E)
```

See **§ Nullability** below for `τ?` (the optional former) and the rules that introduce /
eliminate it; indexing (`(N-Index)`) is one of the fallible operations that synthesise it.

### Conversion `τ ⤳ σ` — width folded in

```
  (C-Refl)    τ ⤳ τ
  (C-Never)   Never ⤳ τ
  (C-Tuple)   (σ₁…σₙ) ⤳ (τ₁…τₙ)        ⟸   ∀i. σᵢ ⤳ τᵢ
  (C-Var)     Reference(S) ⤳ Enum(E)   ⟸   S ∈ variants(E).  A plain enum's variant
              number is no conversion: `(Op-EnumNum)` asks for it by `as`.
              NB: the null INTRO `S ⤳ S?` is `(N-Intro)`; there is
              NO implicit `S? ⤳ S` unwrap (that is `(N-Store)`-illegal — discharge via `??`).
              A field read through `Enum(E)` answers the field of the variant the value
              HOLDS: each variant lays its fields out on its own, so where the declaring
              variants place it apart the read switches on the tag, and a variant that does
              not declare it reads the type's null; a WRITE there is refused (loft#2441).
              A value whose variant is known (its type, a match capture, an `is` test) reads
              the variant's field directly.
              `S` is written as a type for a PARAMETER alone: a local, constant, field, answer,
              element or type argument is `E`, also where it is inferred from an `S` (loft#3383).
              A type variable of a call is `S` while everything the call gives agrees on it, and
              `E` as soon as something given answers another (a lambda that ends in it, loft#3433).
  (C-Int)     Integer[a,b] ⤳ Integer[c,d]   ⟸   [a,b] ⊆ [c,d]         (see I-*)
  (C-Num)     Integer ⤳ float,  Integer ⤳ single,  single ⤳ float     (a numeric WIDENING;
              the value is converted, never reinterpreted — and through (C-Tuple) a tuple
              member is converted like any other slot.  `float ⤳ single` is not one: it
              narrows, and takes an explicit `as`.)
  (C-Ref)     &τ ⤳ σ   ⟸   τ ⤳ σ      (a reference reads through to its referent; there
              is NO  σ ⤳ &τ  — a reference is made only by `&` at a binding, never coerced)
```

**In words.** `τ ⤳ σ` is loft's *only* automatic conversion — "a `τ` value is fine where a
`σ` is wanted, no cast needed." The rules list the safe cases: the same type; a `Never`
(a `return`/`break`, or a call of `exit`/`panic` where a `??` fallback is wanted — a call
that never returns is a jump there, by name until a never-returning type is spellable; it
fits anywhere); tuples element-by-element; a struct used as one
of an enum's variants (and the nullable/tag duals); and an integer into a *wider* integer.
`(C-Num)` is the numeric table in [LOFT.md § Type-conversion rules](../LOFT.md) — it was
promised there and implemented at four of the five store sites before it was written here.
`(C-Int)` means **width lives inside `⤳`**: an integer flows into another integer iff its
range fits. There is no separate width authority. `is_equal` answers only the *width-free*
base-type question ("is this `integer`?" — correctly *yes* for every width); `convert` and
codegen read width from this one relation, never their own copy (see the integer model
below). `(C-Ref)` threads in
references: a `&τ` variable *has* type `&τ` and reads **through** to a `τ`, so it is
usable wherever a `τ` is, and `τ`'s own conversions then apply (e.g. `&u8` → `integer`).
The reverse never holds — you cannot coerce a plain value into a reference; a `&τ` is made
only by a `&` annotation at a binding. The link's introduction and its write-through
semantics live in [binding.md](binding.md); here it is just one more thing `⤳` accepts.

### Nullability — the optional former `τ?`

> **One former, representation derived — the integer model applied to null.** `τ?` is the
> *optional* type ("a `τ`, or `null`"). **Storage is non-null by default**: a binding,
> field, or `vector` element of type `τ` never holds `null` — `τ?` is the *only* way a slot
> admits it. `not null` still parses (kept for source back-compat) but is **deprecated**: it
> is a semantic no-op (non-null is already the default) and, since #546, WARNS ("`not null` is
> deprecated and has no effect… delete `not null`") rather than staying silent. Null enters
> values only through the **fallible operations**
> below, which synthesise `τ?`; it leaves only through an explicit **discharge** (`??` /
> `match`). There is no implicit unwrap.

```
  formation
  (N-Opt)      τ wf,  has_null(τ)  ⟹  τ? wf     τ? is a TYPE for every τ that has a value to
               spend on absence — a reserved sentinel (layout.md L-Null) or a discriminant
               (L-Null-Tag).  EITHER suffices, and which one a τ gets is layout's question, not
               this rule's: a `value struct` (@PLN101) has no sentinel and IS nullable, because
               stored inline is exactly the case (L-Null-Tag) governs — `Pt?` is the tagged
               `__nullable<Pt>` (owner ruling 2026-09-08: *a `Pt?` implementation is an enum
               variant of the record so it can be null*).
               What has NEITHER is a TUPLE: it is its members' bytes, with no reserved value and
               no room for a discriminant, and it is refused BY NAME at the declaration.  A tuple
               that ARRIVES absent is a present tuple of null members — tuples.md (T-Absent) — so
               no `(τ, τ)?` exists even in flight.  A FUNCTION type is the second:
               `(fn() -> integer)?` does not resolve and a yielded fn-ref has no sentinel to
               test, so (N-Chain) does not wrap one either — a fn-ref field read through an
               absent receiver stays a fn-ref.  What an out-of-range fn-ref read yields instead
               is the ABSENT function, callable and answering its return type's null, and
               `??` on a fn-ref is refused like `!= null` (closures.md `(L-FnAbsent)`).
               ⚠ `has_null(τ)` is a SIDE CONDITION on this rule, so every rule that CONSTRUCTS a
               `τ?` owes it — (N-Domain), (N-Chain), (Col-Lookup), (N-Join) — and enforcing it
               only where a type is DECLARED is what let a `τ?` be minted for a τ that had none
               (loft#1471).  It has ONE implementation since 2026-09-09: `data::has_null`
               (loft#1478).  Two of the four constructors asked nothing at all before that, and
               the index's silence was not latent — `v[i]` on a `vector<fn() -> integer>` by a
               plain variable index minted `fn?`, which no consumer expects, and an internal
               compiler error followed on both backends.  The FUNCTION former is closed by the
               predicate; the TUPLE is not, because its absence HAS a form — (T-Absent)'s
               member-nullable tuple — so the cure there is to build that form, not to stop
               marking absence.  `data::constructs_optional` carries that one carve-out, and
               the 2026-09-16 option-2 ruling on tuples.md D-tup-10 made it PERMANENT: a `τ?`
               may not be DECLARED for a tuple, while an absence that ARRIVES is carried with
               the `?` on the outside.  The two predicates answer two questions — may a `τ?` be
               declared, may absence be marked in flight — and both stay.
  (N-Idem)     τ?? ≡ τ?                 optional is idempotent — no double-null
  (N-Dense)    vector<τ> stores τ       elements are non-null unless written vector<τ?>
               so an element a TEXT gives is read as a field of type τ is: one that does not
               fit takes τ's default and is a misfit (@C148), a written `null` takes the default;
               at vector<τ?> both are null.  The `?` is the level's own: vector<vector<τ?>> has
               no null list.

  introduction (a non-null value flows into an optional slot)
  (N-Intro)    τ ⤳ τ?                   the ONLY null-direction conversion in ⤳

  "no representable result" → τ?.  null is the UNIVERSAL doesn't-fit / undefined value —
  NEVER wrap, saturate, or an out-of-range value (that would be UB).  Nullability is
  RANGE-DRIVEN: an op is non-null when its result provably fits, τ? when it could miss.
  (N-Index)    Γ ⊢ v ⇒ vector<τ>, Γ ⊢ i ⇒ Integer   ⟹   Γ ⊢ v[i]  ⇒ τ?       (OOB — no elem)
               EXCEPT an index trusted BY CONTRACT — a constant, an active `for` variable, the
               counter `x#index` of a `for x in v` over the SAME v, a read guarded by
               `i < len(v)`, integer arithmetic over those and over `len(v)` of the same v
               (@PLN102 D1, `index_provably_fit`) —
               which reads τ NON-NULL; a genuine overrun there
               faults to null at run time (@C80) and no rule above the runtime sees it.  So a
               nullability cell built on `v[9]` measures nothing: it must index by a plain
               variable.  A local holding a length is no such index (`n = len(v); v[n - 1]`
               is τ?): whether it still holds the length would be read from every body the
               calls after it reach, so the answer would follow declaration order (@PLN251
               ruling R2).  `v[-1]`, a test against `len(v)` or `!` says it at the site.
  (N-Div)      Γ ⊢ a,b ⇒ Integer                     ⟹   Γ ⊢ a/b, a%b ⇒ Integer?  (÷0 undefined)
  (N-Parse)    Γ ⊢ parse_τ(s)                          ⟹   Γ ⊢ …     ⇒ τ?           (invalid)
  (N-Arith)    Γ ⊢ a,b ⇒ Integer,  op ∈ {+,-,*,&,%}  ⟹   Γ ⊢ a op b ⇒ Integer
               the operator's own type: NO range is written into it.  The range r an
               expression's SHAPE proves is asked only where a narrow slot needs it — a store
               (N-Store), an argument, a return, an element, a cast (N-Cast) — and the
               narrowing is admitted iff r fits.  r: a constant is its value; a local, a
               parameter or a call is its DECLARED range; a narrow field or element read is
               its width; `+ - *` the interval arithmetic of the operands' r; `a & c` (one
               operand with r ⊆ [0, c]) is [0, c]; `a | b` and `a ^ b` (both r non-negative)
               are [0, 2ᵏ-1], k the bit length of the larger upper end; `a << c` (c a constant
               in 0..63) is a's r times 2ᶜ, nothing when an end passes i64; `a >> c` (c a
               constant, a's r non-negative) is a's r divided by 2ᶜ; a regime file's 32-bit
               operation (W-Op) is its operand's r when that r is inside i32, and nothing
               otherwise, since past i32 it reads null; `a % c` (c a non-zero constant) is
               [-(|c|-1), |c|-1], or [0, |c|-1] when a's r is non-negative; an `if` or
               `match` the union of its arms'.  So `lo: u8 = x & 255` is admitted and
               `m = x & 255; lo: u8 = m` is refused — `m` is an `integer`, and a local's
               range is its declaration, never its last value, but for a loop's variable
               between constants (N-Guard).  NON-null if r ⊆ i64 (the common bounded case —
               no `??`); else Integer? (overflow → null).
  (N-Cast)     Γ ⊢ e ⇒ Integer, r = the range e proves (N-Arith)   ⟹   Γ ⊢ (e as τ) ⇒ τ
               REQUIRES r ⊆ range(τ).  If the
               fit is NOT provable it is a COMPILE ERROR — `as τ` is an assertion of fit; the
               honest form for a maybe-miss is `as τ?`.  `as u32` is the one exception: it is
               the checked narrowing of (I-Narrow-U32), 0 where the value does not fit.  (`b: integer; b as u8` errors; `400
               as u8` errors — provably can't fit.)
  (N-Cast?)    Γ ⊢ (e as τ?) ⇒ τ?    the CHECKED cast — value if it fits, else null.  Always
               legal; NEVER yields an out-of-range value.  (`b as u8? ⇒ u8?`.)
               For `e : text` and τ a record, a struct enum or a `vector`, it fits if every value
               the text holds fits its place: one that does not, at any depth, makes the whole
               answer null, and `json_errors()` names it.  A field the text leaves out is no
               misfit where its type has a default.  `e as τ ?? d` is this form.
  (N-Json)     a JSON number x read as a whole-number type τ, or as the code of a `character`:
               with n the whole number nearest to x, it is n where |x − n| ≤ 0.000001 and
               n ∈ range(τ), and a misfit otherwise.  The nearness is for a writer that computes
               in floats (`28.999999999999996` is 29).  `as_long()` is no read into a type: it
               cuts the fraction off, and answers null where no `integer` holds the rest.
               As a `JsonValue`, x is x: written back it is the same number, whatever `integer`
               and `f64` hold.  `as_number()` is the `f64` nearest to it.

  elimination (discharge — REQUIRED; there is NO implicit  τ? ⤳ τ: a value leaves `τ?` by
  `??`, `?`, `!` or `match`, and a variable reads as `τ` where a guard proved it, (N-Guard))
  (N-Coal)     Γ ⊢ e ⇒ τ?,  Γ ⊢ d ⇐ τ                ⟹   Γ ⊢ (e ?? d) ⇒ τ
               An e whose form says it is always there (`f()!`, `x ?? return r`, a struct or a
               list that is written out) never takes d, and the site is warned
               (redundant-coalesce); behind a plain call d may still run, so that is silent.
  (N-Default)  Γ ⊢ e ⇒ τ?,  has_default(τ)           ⟹   Γ ⊢ e? ⇒ τ            (@PLN116)
               the TYPE's default discharges:  e?  ≡  e ?? construct_default(τ).
               `has_default(τ)` is a STATIC side-condition — where it fails, `e?` is a
               COMPILE error, never a runtime one (§ Defaults below).  The pairing is the
               mnemonic: `??` = the default YOU give, `?` = the default the TYPE gives.
  (N-Default-Div) a / b?,  a % b?,  a /= b?  and  a %= b?  over two numbers are no programs: the
               default of a number is 0, which no division takes, so the `?` helps neither a
               missing b nor one that is 0.  (a / b)? defaults the answer; (b?) in brackets is
               taken as written.  A type with a division of its own is not judged.
  (N-Present)  Γ ⊢ e ⇒ τ?                              ⟹   Γ ⊢ e! ⇒ τ            (C160)
               no default: present, or a halt that names it.  e!  ≡  e ?? panic("<e> is
               null"), the message quoting e's source text, the halt at the `!`.  No
               `has_default` side-condition, so it reaches a reference and a bare enum.  The
               third of the family: `??` yours, `?` the type's, `!` none — it must be there;
               `--production` reports it and goes on with the value absent (@C66).
               ONE write applies it implicitly, by design: `c += [ … ]` on an ABSENT nullable
               collection instantiates the empty collection first — collections.md
               (Col-Insert-Absent).  Every other position keeps the explicit discharge.
  (N-Guard)    a TEST whose failing side cannot continue proves its fact for the rest of the
               block, so a variable `v: τ?` it proves present reads as `τ` there:
                 · `if t { S }` with no `else`, where S cannot fall through (it ends in
                   `return`, `break`, `continue` or a halt), proves ¬t after it — and when `t` is
                   `e is not V₁ { f̄ } | … | Vₖ { f̄ }` (operational.md (E-Is)), binds `{ f̄ }`
                   and narrows `e` to `{V₁ … Vₖ}` for the rest of the block;
                 · `if v is V₁ | … | Vₖ` (and negated forms on the complementary side) narrows a
                   struct-enum variable `v` to the proven variant subset `{V₁ … Vₖ}`, silencing
                   `variant-field-unchecked` on any field declared by every variant in that set;
                   null is none of them, so it also proves a `v: τ?` local, `&` link or `&`
                   parameter present, and `&v.f` names the field of the record `v` holds;
                 · `assert(t, …)` proves t after it: a failed one HALTS a development or test
                   run; `--production` goes on (@C66), `--ship` does not check it (@C202), t then
                   possibly false and each read it proves still checked.  (`debug_assert`: none.)
                 · `if t₁ || … || tₙ { S }`, with S as above, proves every ¬tᵢ after it: the
                   fall-through is where each test failed;
                 · the right operand of `t && b` runs only where t holds, and of `t || b`
                   only where it fails: b reads with what `if t`'s then side, or its else
                   side, proves.  `i < len(v) && v[i] > 0` needs no discharge;
                 · a match arm's guard, `pat if t => body`: the body runs only where t holds
                   (matching.md (P-Guard)), so it reads with what t proves there —
                   `NLong { n: v } if v != null => take(v)` needs no discharge.  The guard
                   alone proves it, not a multi-pattern arm's field tests, which hold for one
                   of its patterns; the next arm reads with nothing the guard proved;
                 · the filter of a loop, `for x in c if t { … }`, a comprehension's and a
                   text's too: the body runs only where t holds, so it reads with what t proves;
                 · a `for` over a range, `for k in lo..n` with `lo` a constant: the body runs
                   only where `lo <= k < n`, so with `lo >= 0` the end `n` is at least 1, and
                   with `lo >= 1` (`lo..=n` too) the counter `k` is — each a divisor proven
                   non-zero (`(N-Div)`).  With `n` a constant as well, a store reads `k`'s r
                   as [lo, n-1] (`(N-Arith)`), in a comprehension and a text's loop too:
                   `for i in 0..10 { x: u8 = i }`.  Ended by a write of `n` or `k` in the body.
               A test of one name proves it: `v != null`, a bare `v` whose type has a `?`, or
               `v == null` / `!v` on the side where it fails.  `t₁ && t₂` proves, where it holds, what
               each tᵢ proves where it holds, and `t₁ || t₂`, where it fails, what each
               proves where it fails: `if len(c) >= cap && t != null { t.k }` reads `t`
               as present.  `!t` proves on each side what `t` proves on the other.  Any other
               compound proves nothing.  All facts are proved alike: a variant, an index in
               bounds, a divisor not zero, a math operand's sign (`(N-Domain)`).  The
               proof ends at the block's `}` and at any write to the place `v` names, by any
               of its names — `v` itself, a `&` link bound to it or to a link of it (either
               way: a proof made on the link ends at a write to `v`), and for a `&` parameter
               every other `&` parameter whose declared type can be the same place, which a
               caller may hand the same variable:
                 · an assignment, and a hand-off of `v` to a `&` parameter — the callee may
                   store anything there;
                 · a write inside the test itself: `v != null && clear(&v)` proves nothing
                   about `v` on its then side;
                 · a write anywhere in a loop's or comprehension's body ends, at its head, a proof made
                   before the loop, since the body runs again after the write.  A proof the
                   loop's own condition makes is made again each turn and holds until the
                   write;
                 · an update's `..base` is reduced before its field values (operational.md
                   (E-Record)), though it is written last: it reads the proofs where the
                   literal opens, and a write in it ends them for every field value.
               A lambda's parameters and locals are its own names: no proof of the enclosing
               function reaches them.  A capture is the value at the closure's build
               (closures.md (L-CapScalar), (L-CapHeap)), so a proof that holds there holds
               for the capture, and a guard in the body proves the capture as it proves a
               local.  A body that writes the capture, itself or in a lambda nested in it,
               gets neither: when the closure runs again it may meet its own write.  A
               variable a closure writes (closures.md (L-CapWrite)) is proven nowhere — in
               the function, before the closure's call or after it, and in any closure over
               it — since every call that can reach a writer may write it: a read of it that
               cannot be null says so with `v!` (N-Present).  Under
               `LOFT_DEV_SOFT_HALT` (opt-in log-and-continue for debugging) a failed assert
               continues, and the null it did not stop flows on as an un-narrowed one would.
  (N-Match)    match e { null ⇒ …,  x: _ ⇒ …(x:τ)… }   eliminates τ?, binds the τ arm.
               `x: _` binds at every τ (matching.md (P-Cap) at the arm root); the bare
               `x ⇒` spells it only where no variant or struct name can stand in the arm —
               a scalar, text or vector subject — and is a refused misspelling on a
               struct or enum one (matching.md (M-Unit)).
  (N-Store)    storing  e:τ?  into a  τ  slot without discharge is REJECTED — a WARNING for
               most τ (the null is representable-and-distinct in τ's non-null form), a hard
               ERROR only for narrow widths (u8…u32, § Null-flow below, where the null would
               collide with a real value); discharge first (`?? d` / `match`) either way.
               A SLOT is every position that holds a τ: a local, a field, a collection
               element, a tuple member, a call argument, a return, an INDEX (`v[i]`,
               `s[a..b]` — a null index reads null).  Reading a τ? is not storing it: a
               comparison, a null test, a condition, `??`'s subject, `match`, a
               null-transparent callee and an `if` arm meeting its sibling's type
               (`(N-Join)`) say nothing.  A body that ENDS in a `text?` local is a return of
               it, whatever buffer holds that local.
               What the warned store WRITES: a local, a parameter, a text slot and a plain-enum
               slot hold the null.  A DENSE slot — a record or struct-enum field or vector
               element, stored inline — has no null to hold, so the null is
               `construct_default(τ)` of the SLOT's τ, the answer `e?` gives (`(N-Default)`),
               and a τ outside `has_default` refuses the store at compile time (@C163).  A
               keyed collection's element is not a dense slot: absence under a key is a state
               the collection has, and `(Col-Assign)` / `(Col-Remove)` say what a write does.

  inference — declared vs inferred storage (the "by definition vs by use" split)
               The hard error for a narrow width is (I-Narrow)'s refusal seen from the slot:
               an `integer` value — plain, a `match` join, a value-`if`, an `else if` arm —
               stored into a `u8` is refused as an implicit narrowing before any null could
               collide (loft#1379, loft#1380).
  (N-Decl)     a DECLARED slot `x: τ` is a COMMITMENT: `x = e` checks `e ⇐ τ`. If e:τ? it is
               `(N-Store)`-illegal — declaring non-null FORBIDS a later nullable write.
               The check `e ⇐ τ` is (I-Narrow)'s where τ is a narrower integer than e's type —
               not implicit, so `c: u8 = a + b` is refused in its plain, `match` and value-`if`
               spellings alike (loft#1379) — and (N-Store)'s where e may be null.
  (N-Join)     an INFERRED `a = e₁ … a = eₙ` (no annotation) has type `⨆ᵢ τᵢ`, made OPTIONAL
               iff some `τᵢ` is optional.  `?` rides the SAME join as integer width `(I-Join)`
               — `integer ⊔ integer? = integer?`.
  (N-List)     Γ ⊢ [e₁ … eₙ] ⇒ vector<σ>, nothing written for the element:  σ = ⨆ᵢ τᵢ over ALL
               items, made OPTIONAL iff some `eᵢ` is `null` or some `τᵢ` is optional, whichever
               place it has.  REQUIRES has_null(σ) (N-Opt): a list of tuples or functions
               refuses an absent item.  A written element type counts first: (T-Chk-Vec), and
               (N-Store) reports the item.  A list inside a list is an item: the first one's
               element type holds for the later ones.

  @PLN102 (SHIPPED, default-on since 2026-07-11 — see § Null-flow, the general laws below):
   · (N-Prop)   null PROPAGATES through arithmetic (a:τ? op b ⇒ τ?), across every type.
   · (N-Parse)  FOLDS INTO (N-Cast): a parse is a cast — `s as τ` asserts (non-null), `s as
                τ?` checks.  The auto-`τ?` reading above is superseded.
   · (N-Store)  becomes a WARNING (not ill-typed) EXCEPT narrow widths (u8…u32), where the
                null collides with a real value and it stays a hard error.
```

> **The case that proves the declaration means something** (`do we allow a:integer=2; a=v[i]`?):
>
> | code | result | why |
> |---|---|---|
> | `a: integer = 2;  a = v[i]` | **warning**, `a` stays `integer` and holds the null | `a` declared non-null `(N-Decl)`; `v[i]:integer?` is `(N-Store)`'s store — a WARNING at full width (an ERROR for `a: u8`) — write `a = v[i] ?? 0` or declare `a: integer?` |
> | `a = 2;  a = v[i]`          | `a : integer?` | inferred → `(N-Join)` widens to optional |
>
> Exactly parallel to declared integer width (`a: u8 = 2; a = big` also errors — a declared
> type is a commitment; an inferred one widens by join).  The declared row's severity is
> `(N-Store)`'s own, not a stricter one: the declared local was the one slot the compiler
> refused at every width while every other slot warned (`D-Decl-Sev`, closed 2026-09-05).

**In words.** Nullability is a property of **operations, not storage**. `null` is the
**one universal value for "no representable result"** — division by zero, out-of-bounds
index, failed parse, integer overflow, and a cast that doesn't fit **all yield `null`**,
never a wrapped / saturated / out-of-range value. That single choice is what **roots out
the UB class**: a slot of type `τ` never holds a non-`τ` value — it either fits (and the
op is non-null) or it's `null` (and `(N-Store)` forces you to discharge it). We do **not**
fake non-null on an op that can miss.

> **The one decided exception — overflow arithmetic ([@C85](../DESIGN_DECISIONS_VALUES.md#c85--overflow-arithmetic-types-non-null-the-game-keeps-running-dont-force-integer-on-every--)).**
> `a+b` / `a*b` / `a-b` stay typed **non-null `integer`** (forcing `integer?` on every
> arithmetic op would poison the common path to guard a fault that essentially never fires),
> yet on overflow they write the reserved `i64::MIN` sentinel into that non-null slot — which
> then reads as `null`. So a non-null `integer` slot *can* observably hold `null` after an
> overflow: `(N-Store)` never fires because the op is typed non-null. This is a **deliberate,
> bounded soundness edge** (parallel to a non-null `float` holding a `NaN`), not a deviation to
> close — the reachable-fault ops (`/`, `%`, `v[i]`, parse) stay `τ?` as above.
>
> **A sentinel has to EXIST for that to be writable, and for the width aliases it sometimes
> does not.** The rule reaches exactly the specs that keep a code back for null and put it at
> the BOTTOM, which is the code a non-null read already reports as null:
>
> | spec | spare code? | overflow answers |
> |---|---|---|
> | `integer` (i64), `i32` | yes, and it is the bottom (`i32` is `i32::MIN + 1 ..= i32::MAX`, which is why `i32 = -2147483648` is refused) | `null` |
> | `u8`, `i8`, `u16`, `i16`, `u32` | no: the range FILLS the width, so all 256 / 65 536 / 2^32 codes are values | the type's default |
>
> The default is `(E-Uncomp-NN)`'s and is at least a legal value of the type, so nothing holds
> a non-`τ` value — but it is indistinguishable from a computed one, which is the price of a
> width with no code to spare. `τ?` is the spelling that always answers `null`, because a
> nullable narrow alias sacrifices an edge value to reserve one (`(N-Reserve)`). loft#1296.
>
> **And the answer does not depend on where the slot lives.** The collapse site
> (`OpRangeDefault`, shared by both backends) exempted the sentinel unconditionally, so a
> non-null narrow LOCAL — an `i64` until it is materialised — held it and read back `null`,
> while the same overflow reaching a FIELD or an ELEMENT narrowed to the default. One
> declared type, two answers, decided by whether the arithmetic landed exactly on the
> sentinel. The guard now reads the target's nullability off `dflt`, which
> `uncomputable_default` already sets to `i64::MIN` exactly when the slot can read back null,
> so a sentinel is passed through where null is representable and collapsed where it is not
> (loft#1305). The RETURN divergence closed with it — the interpreter kept the sentinel in an
> 8-byte slot and native emitted `as u8` — because the sentinel no longer survives the store
> (loft#1306).

Nullability is **range-driven**, so the discharge burden is proportional to *real* risk,
not theoretical: `a op b` and `e as τ` are **non-null when the result provably fits** the
target range — `b=4; b*100 ⇒ Integer[400]` fits i64, so it's non-null, **no `??`** — and
`τ?` only when the range could miss (a narrowing `as`, a declared-narrow slot, a genuinely
i64-overflowing product). So there is **no `??` "after every `a*x`"** — only where the op
can actually fail to produce an in-range value. `(N-Intro)` is the one implicit
null-direction step; the reverse is never implicit, so a null can't be lost by accident.

This unifies nullability with the **integer range model into one system**: a value's range
decides its storage width *and* whether a fit-failure yields `null`. Overflow-to-null is
therefore the *correct* runtime behavior (loft already does it for `a*b`); the work is to
**type** it (`Integer?` when the range exceeds i64) and require discharge — and to fix
`as` so `400 as u8` yields `null`, not the current `400`.

**Representation is derived, exactly like integer width.** `τ?` has one identity
(optional-of-τ); how the `null` is *stored* follows from the base type, not from `?`:

| base `τ` | `τ?` null representation (the reserved value, per width) |
|---|---|
| `Integer` (8-byte) | in-band sentinel `i64::MIN` |
| a narrow `Integer` (`u8`/`i8`/`u16`/`i16`/`i32`) | in-band sentinel = its top stored value (`u8` → `255`); excluded from `τ?`'s non-null range |
| `Bool` | in-band sentinel `255` |
| `Char` | in-band sentinel codepoint `0` (collides with a literal `'\0'`) |

> **The sentinel is the type's, not each reader's**: every site that writes, reads or sends a character
> agrees on codepoint 0.  In JSON a character is a one-character **string** (the defect this closed:
> [types-history.md](types-history.md#the-character-sentinel-has-one-spelling)).
| `Float` / `Single` | in-band sentinel = a reserved `NaN` |
| a reference | out-of-band `nullref` (a reserved `DbRef`; no collision) |
| an `enum` (plain or struct-enum) | in-band **discriminant `0`** — variants are numbered from 1, so `0` is a variant of no enum; a plain enum reads `255` as absent too (the byte an explicit `null` writes), which is why it holds at most 254 variants. No collision, and `size(E?) = size(E)` |
| a struct `S` as a `vector` element | the tagged **`__nullable<S>`** enum (discriminant + payload; no collision) |

> The in-band scalar sentinels are **observable, reserved values** — the base type's null is
> one specific bit-pattern, excluded from the non-null range (`(E-Null)`). This is the
> deliberate zero-overhead choice ([the null-model keystone](../plans/102-stability-contract/keystone-null-model.md),
> option B); its cost — a nullable narrow type cannot store its one reserved value — is a
> documented limitation, and the collision sites that could silently *produce* a sentinel are
> guarded (D-op-null-2). References and struct-in-vector already avoid the cost with an
> out-of-band tag.

So `bytes_for(τ?)` and the sentinel-vs-tag choice are *consequences* of `τ`, never declared
— the same discipline as `bytes_for_range` on integers. **Parametricity holds**: `τ?` and
`vector<τ>` formation commute with substitution (`⟦N?⟧[N:=S]=⟦S?⟧`,
`⟦vector<N>⟧[N:=S]=⟦vector<S>⟧`), because nothing is rewritten on the element's *shape*.

(Design + the evidence that the old implicit default-nullable rewrite broke parametricity
and forced materialisation: [../plans/25-nullable-sequences/storage-vs-access-nullability.md](../plans/25-nullable-sequences/storage-vs-access-nullability.md).)

### Defaults — `construct_default` and the `x?` discharge (@PLN116)

`(N-Default)` discharges a `τ?` with **the type's own** default. That default is ONE partial
function on types, shared with the `S{}` zero value (one home per fact,
[Goal E](../GOALS.md)) — so `x?` and `S{}` can never disagree about what a `τ` defaults to.

```
  construct_default : τ ⇀ value        PARTIAL — has_default(τ) is exactly its domain

  (D-Scalar)   construct_default(Integer[r]) = 0            (every width; the bound of r nearest
                                                             0 where r excludes it)
               construct_default(Float)   = 0.0
               construct_default(Single)  = 0.0f
               construct_default(Boolean) = false
               construct_default(Character) = '\0'
  (D-Text)     construct_default(text)      = ""
  (D-Coll)     construct_default(vector<τ>) = []            (likewise every keyed collection)
  (D-Opt)      construct_default(τ?)        = null          an optional's default IS null
  (D-Enum)     construct_default(Enum E)    = the first-declared variant of E whose own fields
                                              all have a default (D-Rec), those fields at it
                 A value of type E that is given none is that variant, and a value of type E?
                 that is given none is null, wherever the value stands.
  (D-Rec)      construct_default(S)         = S{f₁ = d₁ … fₙ = dₙ}
                 where dᵢ = the field's `= expr` when given, else construct_default(τᵢ)
                 REQUIRES  ∀i. has_default_field(fᵢ)

  where the domain STOPS — has_default = FALSE, so `x?` (and `S{}`) is a COMPILE error: here, and
  at an enum none of whose variants has a default (each leads back to the enum, or to a &τ)
  (D-NoRef)    has_default(&τ) = FALSE
                 a bare reference / non-null DbRef has no zero: there is no "the null pointer"
                 in a language whose storage is non-null by default.
  (D-Function) has_default(fn(τ…) → ρ) = FALSE, of a tuple that holds one too.  A field declares
                 one: `click: fn() = nothing`.  How a text names a function: closures.md § First-class.
  (D-Json)     construct_default(JsonValue) = JNull, its first-declared variant.
                 It is JSON's own absence, the value `json_parse` answers for malformed text and
                 `field` / `item` for a miss.  So a
                 BARE `JsonValue` that is given no value holds `JNull` — an omitted field of a
                 literal, a key a parse leaves out or spells `null` (both parse forms), an
                 element `null` in a `vector<JsonValue>`.  A field declared `JsonValue?` holds
                 `null` in those cases, by (D-Opt).
```

**In words.** Every type either has one obvious default or it has none, and `x?` is exactly
"discharge with that default". Scalars go to `0`/`false`/`'\0'`, `text` to `""`, collections to
empty, an enum to its first variant, a record to itself with every field defaulted. A bare
reference genuinely has none, and for that `x?` does not compile — you must say what you mean
with `??` or `match`.

**The partiality is a TYPE rule, not a runtime one.** This is what keeps `x?` consistent with
"no *runtime* errors, ever" ([@C80](../DESIGN_DECISIONS.md)): `x?` never fails at run time
because the cases where no default exists are rejected at *compile* time. `has_default` is a
static well-definedness condition on the operator, in the same family as `(N-Cast)`'s
provable-fit requirement — not a check that can fire on a value.

**An enum defaults positionally — say it out loud.** `(D-Enum)` makes the default of an enum
*the first-declared variant*, so **reordering the variants changes what `x?` answers and what an
omitted field holds**, while `x ?? Colour.Red` and `tint: Colour = Red` do not depend on the
order. Put the variant that stands for "nothing chosen" first, and declare the default where the
variant matters. Where a program must know that no value was given, the type is `E?`: that one is
null, never the first variant.

**One default for one enum, wherever it is asked.** `Tree { Node { left: Tree, right: Tree }, Leaf }`
defaults to `Leaf`: a `Node` would need another `Tree`, without end. When several enums lead to
each other, each one that is stuck moves to its next variant at the same time, so the answer does
not depend on which of them is asked first. A field with a declared `= expr` ends there.

**Every place that needs a value asks this one function.** A literal that omits a field, `x?`, a
stored value a loader has to fill, and a text parse. The parse fills what the text leaves out:
`text as T`, `T.parse(…)` and the checked `text as T?` alike, and the asserting two are refused only
for a `T` that has no default. A declared `= expr` fills in every one of these places, constant or
computed; a computed one once its record is read, and a loader that reads page by page refuses where
it would need one (layout.md `(L-Upgrade-Null)`). A `null` the text writes for a field that may not
be null, and a name the enum has no variant for, do not fit: the checked cast answers null, the
other forms take the default, and list the name under `#errors` (@C148).

**At a text parse, `?` composes with the CHECKED cast, not the asserting one.** A bare
`s as integer` on text is ill-typed under `(N-Cast)` — a parse cannot be *asserted* — so
`(s as integer)?` is rejected by the inner cast, before `(N-Default)` is ever reached; its
premise `Γ ⊢ e ⇒ τ?` simply does not hold. The composable form is the checked cast first:

```loft
(s as integer?)?          // integer   — checked cast ⇒ integer?, then `?` ⇒ 0 on a bad parse
s as integer ?? 0         // integer   — the assert-or-default form `(N-Cast)` licenses
s as integer              // COMPILE ERROR — an assertion a parse can't discharge
```

This is not a gap in `(N-Default)`: `?` discharges the parse result exactly like any other
`τ?`. Only the *asserting* spelling is refused, for reasons that have nothing to do with `?`.

**Falsifying programs.**

```loft
// (D-Enum) — obeying the rule and reordering the enum disagree
enum Colour { Red, Green, Blue }
c: Colour? = null;
c?                        // Red.  Swap Red/Green in the declaration and this becomes Green.

// (D-Rec), (D-Enum) — a record's enum field defaults as the enum does, and `Colour?` to null
struct Pixel { tint: Colour, edge: Colour?, x: integer }
p: Pixel? = null;
p?                        // Pixel { tint: Red, edge: null, x: 0 }

// (D-Enum) — a variant that needs the enum itself is passed over; with no other there is none
enum Tree { Node { left: Tree, right: Tree }, Leaf }
enum Chain { Link { next: Chain } }
t: Tree? = null;
t?                        // Leaf
c: Chain? = null;
c?                        // COMPILE ERROR: every variant of `Chain` holds a value without a default

// (D-Opt) — an optional defaults to null, so `?` on it is a no-op, not an unwrap
o: integer? = null;
o?                        // 0        (τ = integer here — `?` discharges the outer optional)

// (D-Rec) — the default is structural, not a shared instance (see operational.md E-Default)
struct P { x: integer, y: integer }
q: P? = null;
q?                        // P{x:0, y:0}
```

### Null-flow — the general laws, across EVERY type (@PLN102, 2026-07-11)

The `(N-*)` rules are stated on `τ` and hold for **every** type, not just `integer`. The null
model is ONE model: each type reserves exactly one null ([@C90](../DESIGN_DECISIONS.md); table
below), and four general laws govern how a null is *produced*, *propagated*, *asserted away*,
and *stored*. They are checked **throughout the stack** by a cross-type conformance matrix
(each type × each law, both backends), so a gap in any one type is a caught deviation.

**Shipped (2026-07-11, default-on — @PLN102 #559; `nullflow_enabled()` in `src/keys.rs`, opt-out
`LOFT_NO_NULLFLOW`):** (N-Prop), the (N-Store) warn/error split, the (N-Domain) generalisation,
and folding (N-Parse) into (N-Cast) are live across every type, verified both backends. Float
`/`/`%` and the domain-partial functions (`sqrt`, `ln`, `log`, `asin`, `acos`, `pow`) now type
`τ?` exactly like integer `/`/`%`: a variable-divisor `1.0 / b` stored into a non-null `float`
WARNS (the (N-Store) split above, not a uniform hard error); and a text parse `s as float` is
now a hard COMPILE ERROR ("a text parse `as float` may fail — use `float?`"), superseding the
old auto-`τ?` reading. Design record:
[../plans/102-stability-contract/float-null-domain-typing.md](../plans/102-stability-contract/float-null-domain-typing.md).

```
(N-Domain)  a PARTIAL OPERATION that can yield the reserved null from a REACHABLE input types
            its result τ?  —  ÷0 / %0 (Integer / Float / Single); sqrt(<0), ln·log(≤0),
            asin·acos(∉[-1,1]), pow(neg ^ frac) (Float / Single); v[i] / s[i] OOB (ANY element
            τ).  For Float / Single the null is the NaN IEEE produces inside that domain —
            `0.0 / 0.0`, `x % 0.0`, `ln(<0)` — while `x / 0.0` and `ln(0.0)` keep IEEE's
            infinity (operational.md (E-Uncomp)); the op still types τ? because it can miss.  Non-null when the input is PROVABLY in-domain (constant / range / guard) — the
            same "provably-fits" elision as (N-Arith) / (N-Cast).  Generalises (N-Div) /
            (N-Index) to every type + partial op.  Runtime = null + continue (@C80); the reserved
            null is the VALUE, NEVER a runtime error.

(N-Prop)    an operation with a NULLABLE operand whose runtime carries the null through types
            its result nullable:  a:τ? op b  ⟹  τ?  (either operand).  Arithmetic on
            Integer / Float / Single (the sentinel / NaN propagates), text `?`-concat, etc.
            The type tracks the propagation the runtime ALREADY performs (verified: `n+5`,
            `5-n`, `abs(n)` on a null n stay null).  @C85 is the COMPLEMENT — non-null operands
            stay non-null; a sentinel PRODUCED by overflow is a result, not a propagated INPUT.

(N-Chain)   a PROJECTION CHAIN carries absence to its END and discharges ONCE there.  If any
            link of `a.b.c` is nullable, the whole chain types `υ?` for the final member type
            υ, and one discharge at the tail covers every link: `a.b.c ?? d`, `a.b.c?`, a guard,
            or a `υ?` slot.  This is (N-Prop) read over projection rather than arithmetic — the
            type tracking a propagation the runtime ALREADY performs (verified: `a.b` absent,
            `a.b.c.v ?? -1` answers -1 two links later).
            There is deliberately no null-SAFE navigation spelling.  `a?.b?.c?` parses, but each
            `?` is (N-Default) at that link — "replace THIS structure with an empty one" — so
            the chain answers the default (0) instead of reporting the absence, and the trailing
            `?? d` is then flagged redundant.  Per-link is the wrong question: a chain is one
            projection with one absence, and `a.b.c?` is the spelling that asks it.

(N-Chain-Place)  a chain in PLACE position takes NO discharge and is TOTAL.  An assignment
            target (`a.b.c = v`) and the receiver of a MUTATING method (`a.b.c.remove(i)`) are
            admissible whatever the chain's nullability, and when a link is ABSENT the mutation
            DOES NOTHING — no diagnostic, no fault, neighbours untouched (verified both
            backends, every mutation kind).  A place is not a value read (types-history
            D-Null-Place), and an absent link is not a place, so skipping is the only answer
            that does not invent one.
            Contrast (Col-Insert-Absent), which INSTANTIATES rather than skipping: that rule's
            destination has a HOME to write the empty collection back into — a field, a local, a
            parameter — and an absent chain LINK has none.  The two answers differ because the
            question does: "which store does this insert use" has one sensible answer, and
            "where does this write land when there is nowhere" has none.
            A discharge in this position is therefore the wrong spelling, not the cure: `?`
            names what to READ when the slot is null, and a place has no read.  The assignment
            forms already peel it (loft#1205 `peel_place_discharge`, loft#1214 for a keyed
            receiver) so the write lands in the real place, and `??` on a place is refused
            outright — it names two values and no place.
(N-Shape)   a question about a type's SHAPE — which storage it uses, which definition it names,
            whether it reaches a store, what it borrows, which channel carries it — answers
            IDENTICALLY for τ and for τ?.  Only a NULLABILITY question may tell them apart, and
            it is spelled by READING the marker, never by the absence of a match arm.  Follows
            from @C90: `Optional(τ)` shares τ's storage and the `?` is a compile-time marker.
            Home: `Type::peel_optional` / `Type::base` (and `Type::data_shape`, which peels a
            `&` as well).  The compile-error guarantee the `Optional` VARIANT was added for
            covers an EXHAUSTIVE `match Type` and nothing else, so `matches!`, `if let` and a
            catch-all arm are where this rule is broken silently.

(N-Road)    a question about the LOWERING of a value — which delivery it takes, which ops are
            emitted, which mechanism tracks its ownership, whether a temporary stands between it
            and its destination — answers IDENTICALLY for τ and for τ?.  The LOWERING twin of
            (N-Shape), which rules the TYPE side, and it follows from @C90 for the same reason:
            the `?` is a compile-time marker over τ's own storage, so it cannot be the thing
            that selects a road.  A divergence between the two spellings' emitted IR is
            therefore an ACCIDENT of the site that introduced it, never a consequence of the
            marker.
            ⚠ **The dense spelling is NOT the oracle.**  This rule says only that the two must
            AGREE; what settles which answer they agree ON is a rule about the thing
            itself: `@FR-F-Ret` for a return, the store-lifetime rules for a free.  Reading the ordinary
            spelling as correct because it is the ordinary one is how loft#1468 closed on a
            premise that was false (calls-history.md D-call-17/18).
            ⚠ ONE exception: READING a `τ?` owes a test for its absence, and there is no way
            to read one without it.  The `??` operator is that read: its `__ncc_` ops are the
            OPERATOR's road and not the TYPE's.  A `null` ARM is the other thing only a `τ?`
            can write, and a delivery leaves it `null`: into a collection's return buffer that
            is the buffer marked ABSENT and answered, so every arm answers the buffer the
            caller owns (`null_exit::rewrite`).  A COPY is not excepted: a whole-record
            copy tests its source whatever the source is typed — a bind, a rebind, the copy a
            `return` makes of a local (`Parser::materialize_return_into`) — because a slot typed
            dense can hold the null `(N-Store)` let into it, and a copy of nothing is nothing.
            Nothing else is excepted: which buffer, which owner, which free and which temporary
            are the same for both spellings.
            Home: none single — a lowering is chosen per site, so the rule is enforced at each
            delivery selector and each ownership mechanism, and the way it is BROKEN is a shape
            test naming `Type::Reference` (or any bare former) where `Optional(Reference)` also
            arrives.  The instrument is `make nullable-road` (@PLN160): hand-written
            dense/nullable PAIRS, normalised for the `?` and diffed per MACHINERY CHANNEL,
            discounting `ncc(??)`.
            `tests/nullable_ret_buffer.rs::every_dense_and_nullable_pair_takes_one_road`
            gates it: a pair that differs outside those two places fails, unless its nullable
            half names the absence it handles (`@ABSENCE`) or the issue that tracks it (`@OPEN`).
            The copy (B-Copy) makes is one such road: a whole-record copy tests its source for
            absence whatever the two are typed, so a copy of a dense slot that (N-Store) let a
            null into under its warning is null (loft#1997), as the copy of a `τ?` local is.

(N-Cast)    an explicit cast `as τ` is an ASSERTION → non-null τ (compile error if the fit is
            not provable — use `as τ?` / `?? d`).  A text→numeric PARSE is a cast, so it obeys
            (N-Cast) / (N-Cast?): `s as float` asserts (non-null), `s as float?` checks (→
            float?), `s as float ?? d` is assert-or-default.  This SUPERSEDES the old auto-`τ?`
            reading of (N-Parse): the `?` on a cast is the programmer's explicit choice, never
            inferred, for EVERY τ.  (An OPERATION's `?` is inherent (N-Domain); a CAST's is not.)

(N-Store)   storing e:τ? into a non-null τ slot is —
            · a WARNING (nudge, compiles + runs, the slot holds null) when the null is
              REPRESENTABLE-AND-DISTINCT in τ's non-null form: a stored null reads back as null,
              spreadsheet model intact;
            · a hard ERROR when the null sentinel is a VALID non-null value of τ (a collision),
              so the null cannot be stored faithfully — discharge (`?? d`) or widen the slot to
              `τ?`.
            Representability is a property of τ (table).  REFINES the old uniform-error
            (N-Store): every type warns EXCEPT the narrow widths, which error.

(N-Reserve) a reserved null is a VALUE OF THE TYPE, so it is excluded from `τ?`'s non-null
            range — and excluded EVERYWHERE the value can be, not only where the bytes are
            packed.  `255` is a real `u8` and IS the null of a `u8?`, so a `u8?` ranges over
            `0..=254` in a local, a field, an element, a parameter and a return alike —
            and in a TUPLE MEMBER, which that list does not name because it was written
            before anyone asked — `layout.md` `(L-Tuple)` makes a member a field, and since
            loft#1640 it is bounded like one.  What
            spends the edge is a SLOT — a place a value is KEPT — and an expression in flight
            is not one: `e as u8?` yields `255` and `(e as u8?) ?? d` keeps it, because
            neither ever holds a `u8?`; assign the same cast into a `u8?` and it is null.
            A CONSTANT outside a nullable narrow slot's usable range (`255`, `300` or `-1`
            into a `u8?`, `12` into a `limit(0, 10)?`) is REFUSED at compile time, since it
            could only be stored as null — also as an arm of an `if` / `match` or the default
            of a `??`; a RUN-TIME value outside it reads null (loft#1796).
            Which types spend an edge follows from the table above: only a narrow width whose
            range exactly fills a fixed 1- or 2-byte storage — an `i32?` has a spare code
            outside its range and an `integer limit(0,255)?` widens to get one, so neither
            gives anything up.  The COMPLEMENT is the same statement: a NON-null narrow
            reserves nothing, because it has no null to encode — and that holds however much
            room its declared range leaves inside the width.  `limit(-100, 100) size(1)` is
            201 values in 256 and the 55 codes left over are NOT a place to keep a null:
            a value that does not fit takes the type's DEFAULT, by `(E-Uncomp-NN)`
            ([@C127](../DESIGN_DECISIONS_VALUES.md#c127--a-narrow-type-without--has-no-null-an-unfitting-value-takes-the-types-default-and-says-so)).
            Spareness is arithmetic the author did not do, so it cannot decide semantics.
            The plain `integer` and `i32` TEMPLATES keep their sentinel, and that is an
            EXEMPTION rather than a distinction the rule draws: it costs one value in 2^32
            and buys the only narrow type whose overflow is detectable, which is the whole
            reason it stands (@C127 § Decision); the table below records where the split
            falls and not a principle that puts it there.
```

**Per-type null + store verdict** — the verdict follows the *representability* test, not
per-type taste ([@C90](../DESIGN_DECISIONS.md) fixes the reserved value):

| τ | reserved null | distinct in the NON-null form? | `τ?` → `τ` store |
|---|---|---|---|
| `integer` (i64) | `i64::MIN` — reserved even non-null (`[MIN+1, MAX]`) | yes | **warn** |
| `float` / `single` | `NaN` | yes (`NaN` ≠ any real) | **warn** |
| `boolean` | `255` (three-state, @C73) | yes (non-null = 0 / 1) | **warn** |
| `character` | codepoint `0` / NUL — reserved even non-null (`0 as character` reads null) | yes | **warn** |
| `text` | out-of-band (heap) | yes | **warn** |
| reference | out-of-band `nullref` | yes | **warn** |
| struct in `vector` | tagged `__nullable<S>` | yes | **warn** |
| narrow `u8`/`i8`/`u16`/`i16`/`i32`/`u32` | top width value — reserved ONLY in the `τ?` form | **no** — non-null uses the full width (`255` is a real `u8`) | **error** |
| narrow `limit(lo, hi) size(n)` — a range with codes to spare | top width value — reserved ONLY in the `τ?` form, exactly as above | **no** — a spare code is not a reserved one (@C127) | **error** |

The narrow widths are the **sole error case**: they are the only types whose non-null form
spends the whole width on real values (@C90 gives them a sentinel only in `τ?`, to keep the
range full), so a null cannot sit in a non-null narrow slot. Every other type reserves its
null distinctly even non-null — the @C85 in-band-sentinel property — so a stored null is
observable and a warning suffices. (Composite `τ?` — tuples, multi-field aggregates — inherits
its elements' out-of-band tags and warns; per-element vs whole-tuple nullability is an open
gap, see [../plans/102-stability-contract/formal-audit.md](../plans/102-stability-contract/formal-audit.md).)

### The integer model — one type; the rest is notation

> **`integer` is the only integer type.** Its identity is its value range `[min, max]`
> (plus `not_null`). `u8` / `i8` / `u16` / `i16` / `i32` are **not** distinct types — they
> are **notation** for an `integer` whose range fits in fewer than 8 bytes. The value
> semantics have no per-width type; a width is a *consequence* of the range.
>
> **Storage width is derived, never declared.** The bytes a value occupies are a pure
> function of its range — `bytes_for_range(min, max)`: `[0,255]` ⟹ 1 byte, the full range
> ⟹ 8. `IntegerSpec.forced_size` is a **cache of that function**, not an independent fact:
> it must always equal `bytes_for_range(min, max)`. It is a storage hint, not a value-type
> (the field's own doc says exactly this).
>
> **Why this settles the width question.** Width has one home — the range, read through
> `⤳` / `(C-Int)`. So `is_equal` collapsing every `Integer(_)` to one type is **correct**
> ("is this `integer`?" carries no width); narrowing (`I-Narrow`) and the codegen cast both
> **derive from the range**, not from `forced_size`. A too-narrow range is then
> unambiguously a bug — undersized storage means a silent overflow, with no second
> authority to mask it — which is *why* range inference (`I-Join`, …) must be sound.
> Narrowing now decides by range containment (`is_narrowing_int`), in agreement with
> codegen's `narrow_int_cast` — so signedness is visible and the old split is closed. The
> one residual (D2) is that the *full integer* is still marked by `forced_size = None`,
> because `IntegerSpec`'s i32/u32 bounds cannot yet hold the i64 range.

### Integer width

```
  (I-Sub)     Integer[a,b] <: Integer[c,d]   ⟺   [a,b] ⊆ [c,d]
              and  <:  is exactly the implicit  ⤳  on integers (C-Int).
  (I-Widen)   widening (a superset target) is implicit.
  (I-Narrow)  narrowing (a non-superset target) is NOT implicit: it needs either
                – an explicit  e as σ , or
                – e is a literal whose value ∈ range(σ), or
                – σ is NULLABLE (σ = τ?), in which case the narrowing is implicit and
                  CHECKED: it is  e as τ?  , yielding the value when it fits and `null`
                  when it does not (I-Narrow-Opt, below), or
                – e is the number a comprehension gives to a list of σ, wherever the list goes:
                  CHECKED, a misfit taking σ's default (E-Uncomp-NN), or null where σ keeps
                  one (`i32`); `e ?? d` answers  d  for it.
  (I-Narrow-Opt)  a narrowing into  τ?  is the checked cast, not a refusal.  The reason the
                  first two clauses ask for an `as` is that a narrowing has no defined
                  answer for a value outside the range, and the author is the only one who
                  can supply it — but a NULLABLE target already carries that answer: `null`
                  means "this did not fit", it is visible, and `??` recovers from it.  So
                  the marker would ask for intent the type has already stated.  A
                  NON-nullable narrow target has no such value and is still refused, and
                  the refusal names `τ?` as the cure — except `u32` (I-Narrow-U32).
  (I-Narrow-U32)  a narrowing into a non-null `u32`, implicit or by `as u32`, is checked and
                  not refused: the value where it fits, and 0 where it does not.  A `u32`
                  spends its four bytes on values, so it has no null to answer with, and 0
                  is its default — what a null stored into one already becomes; the miss is
                  logged (@C80).  So `u32` is as easy to write as `integer` under either
                  width (@FR-W-Name), for colours, hashes and masks.  A CONSTANT outside
                  0..=4294967295 is still refused, and a value whose range is proven (N-Arith)
                  takes no check.
  (I-Lit)     an integer literal n  has every type Integer[a,b] with a ≤ n ≤ b
              (it checks at the expected width; it does not force i64).
  (I-Join)    a variable assigned e₁ … eₙ in a scope has type  ⨆ᵢ τᵢ  where τᵢ are the
              synthesised assignment types.  (Its width is the join of all writes,
              never just the first/narrowest.)
              An arm that is no number, beside one of a named width (`i32`, `u8`), is refused
              as beside a plain `integer`; a character there is its number.
```

**In words.** An integer's type is its value *range*. A narrower integer fits a wider one
for free (`u8` flows into `integer`); the other way round (wider into narrower) needs an
explicit `as`, unless the value is a literal that plainly fits — or unless the target is
NULLABLE, which already says what an out-of-range value becomes, or a `u32`, whose answer
for one is its default 0. A literal takes whatever
width is expected of it. And a variable written in several places gets the type big enough
for *all* its writes (the join) — not just its first one. That last point was the
#433-residual; `(I-Join)` is now implemented for inferred locals (an inferred local widens
to the join when a write would not fit; an annotated `x: u8` stays constrained), guarded by
`tests/scripts/433-ijoin-multiply-assigned.loft`.

**Why `(I-Narrow)`'s `as` is consistent with the maker-centric center.** The explicit `as` is
a *write-time intent marker* at a **rare, deliberate edge** — idiomatic code (a well-built
library used as intended) needs **none**, the bar Rust's `usize`-index `as`-tax breaks by
construction and loft holds by having **one integer type, no special index type**. It is the
*right* moment to ask intent (you are in the editor, choosing to drop bits), not the wrong one
(runtime, or the common path). And it coexists with the spreadsheet model: a narrowing that
overflows *at runtime* yields **null and keeps running** (operational.md `E-Uncomp`, @C80) —
`as` is compile-time intent, null is runtime keep-going. See
[GOALS_PURPOSE.md § the wrong moment](../GOALS_PURPOSE.md#the-deeper-aim--software-you-can-trust-and-forget-about) and [DESIGN_DECISIONS.md @C79/@C80](../DESIGN_DECISIONS.md).

### The 32-bit regime — which range a width-neutral name denotes

A number's width is decided once per build, by its type name: `integer` and `float` are the
build's width, and `i64` / `f64` are 64-bit everywhere.  On a 32-bit processor 64-bit work is
then a deliberate choice, never the default and never refused.  The rules decide what the
names denote and where a value crosses between the widths; the integer model above is
unchanged, since every type here is still an `Integer[a,b]`.

```
  (W-Regime)  each source file is under the 32-bit regime or not, decided once, before its
              first declaration: `#width 32` as its first line puts it under, `#width 64`
              keeps it out, and `LOFT_WIDTH=32` / `--width 32` puts every file under that has
              no `#width 64` line — the standard library with them; a `#width 32` line in
              a standard-library file does nothing, so it is under the regime only with
              the whole program.
  (W-Name)    in a file under the regime, `integer` denotes Integer[i32::MIN+1, i32::MAX]
              (null is i32::MIN) and `float` denotes `single`; outside it they denote the
              64-bit types.  `i64` and `f64` denote the 64-bit types in EVERY file, and are
              the one way a regime file asks for 64 bits.  A `limit(…)` range and a narrow
              alias (`u8`, `i16`, …) name their own range everywhere.  The name means the
              same in a CAST: `x as integer` of a float or a single in a regime file is
              the i32 of it, null where the number does not fit one — at the cast, not
              where its result is later stored.
  (W-Lit)     in a regime file an integer literal without a suffix has the i32 type and a
              float literal the `single` type.  An integer literal outside the i32 range is
              refused, and the refusal names the `l` suffix and an `i64` binding as its cure.
              `123l` and `2.5d` are 64-bit literals in every file.  This refines (I-Lit):
              the literal still checks at an expected width — and a binary operator's
              RIGHT operand is expected at its left operand's width when that type reaches
              past i32 (a `u32`, an `i64`), so `c | 0xFF000000` and `c == 0xFF0000FF` on a
              `u32` colour need no suffix.  A literal LEFT operand is read before the other
              operand's type is known and keeps its `l`.
  (W-Op)      in a regime file an integer operation (+ - * / % << >> & | ^, a compound
              assignment, unary -) whose operands are both 32-bit — of a type whose range is
              inside i32 — is a 32-bit operation: its result has the i32 type, and a value
              outside the i32 range reads null, as a 64-bit overflow does (operational.md
              (E-Uncomp)).  An operand whose type reaches past i32 — an `i64`, a `u32` —
              makes the operation 64-bit; that is how an expression widens.
  (W-Call)    where a call crosses between a regime file and a 64-bit file, a value of a
              width-neutral type crosses at the receiving side's width: a 64-bit callee's
              plain `integer` or `float` answer is narrowed where the call returns, and an
              argument for a parameter the regime made 32-bit is narrowed at the call — null
              when an integer does not fit, a float rounded to `single`.  An `i64`, `f64` or
              `u32` crosses unchanged.  A generic instance counts as its template's file.
  (W-Store)   in a regime file a plain 64-bit integer that is not a call (an element's
              `#index`, a 64-bit file's field) stored into a whole-range i32 slot is narrowed
              there, null when it does not fit.  This governs over (I-Narrow) for that one
              target, because the regime chose the slot's width and null is the answer an
              unchosen width gets.  A target narrower than i32 (`u8`, a `limit`) is still
              refused as (I-Narrow) says, and so is an `i64` or `u32` source.
  (W-Count)   in a regime file a count — a collection's `len`, a text's `size` — has the i32
              type, and so has every counter the compiler makes for a loop there: `x#index`,
              `x#count`, `x#after`, a walk's position and length, a comprehension's index.  No
              collection under the regime holds more elements than an i32 counts.
```

**In words.** Under `#width 32` the everyday names mean 32 bits, and a program that needs 64
bits says `i64` or `f64` where it needs them.  Arithmetic stays 32-bit until an `i64` joins
it, and where a 32-bit file meets a 64-bit one the value takes the receiving side's width.  A
value that does not fit reads null, the same keep-running answer as any overflow (@C80).  So
one program answers the same on every backend and every processor
([WIDTH32.md](../WIDTH32.md)); the guards are `tests/width32.rs` and the `@PLN204` probes in
`tests/scripts/`.

### Coercion closure

```
  (C-Only)    ⤳ is the only implicit coercion.  Every other type change is an explicit
              op or cast in the syntax: a `character` and a number are each other's only by an
              `as`, wherever a value is given or stored; `'a' + 1` and `c < 128` are (E-Concat)'s.
```

### Recursive types

```
  (T-Recursive) a type may contain itself through a collection, a `reference<T>`, or an
              out-of-line field (layout.md `L-OutOfLine`).  A STRUCT whose recursion runs
              through a non-null struct field has no finite value — every one contains another —
              and is refused at its declaration, naming the field and the cure `τ?`.  An enum's
              other variants end its recursion, so a variant's field may recur without `?`.
```

**In words.** `struct List { v: integer, next: List? }` and `enum Expr { Num { v: integer },
Add { l: Expr, r: Expr } }` are both well-formed; `struct Bad { next: Bad }` is refused with
`` `Bad.next: Bad` makes every Bad contain another Bad — make it `Bad?` ``.

### Pattern captures (@PLN35, SHIPPED)

> **@PLN35 · SHIPPED.** These rules were written spec-first, ahead of the code; the code
> landed with phases 1–7 + PC1–PC5 ([matching.md § Rules — PEG patterns](matching.md)) and now
> obeys them — verified both backends: an alternation binding a name in only SOME branches
> reads `null` in the branch that does not bind it (`P-Alt-Diff`), and a capture inside `(a)?`
> reads `null` when the optional is absent (`P-Opt-Ty`). Pinned per-phase by the @PLN89 oracle;
> design: [../plans/35-match-peg/FORMAL-DESIGN.md](../plans/35-match-peg/FORMAL-DESIGN.md).

A pattern capture binds a name to a matched sub-result. **The headline is that this introduces NO
new type former** — every capture lands on `τ`, `τ?`, or `vector<τ>`, unified by the SAME join `⊔`
and nullable-join `(N-Join)` that already run the integer / nullability model above.

```
  (P-Cap-Ty)     Γ ⊢ (name:p)  binds  name : τ         where Γ ⊢ p's result ⇒ τ
  (P-Alt-Same)   (a | b) both bind name : τ_a, τ_b     ⟹   name : τ_a ⊔ τ_b   (the join; if τ_a ⊔ τ_b
                 is undefined ⟹ STATIC ERROR "alternatives bind name at incompatible types")
  (P-Alt-Diff)   name bound in only SOME alternatives  ⟹   name : τ?           (via (N-Join))
  (P-Opt-Ty)     a capture inside (a)?                 ⟹   promoted to τ?       (via (N-Opt))
                 — a τ? that holds every value of τ: a narrow width filling its storage
                 (`u8`, `i16`) promotes to its range with a spare code (`integer limit(0,
                 255)?`), since `u8?` gives its top code to null (N-Reserve) and the
                 capture is a slot.
  (P-Rep-Ty)     the capture inside (a)* / (a)+        ⟹   vector<τ>            (via (N-Dense))
  (P-Rest-Ty)    ..name over a vector<τ> subject      ⟹   name : vector<τ>
```

**In words.** A named capture takes the type of whatever its sub-pattern produced. When two
alternatives bind the same name, the two types are joined (`integer` and `u8` → `integer`; no join
⟹ a compile error, exactly like an incompatible integer join). A name only *some* branches bind, or
a capture inside an optional, becomes nullable (`τ?`) — the same optional-join `(N-Join)` an
inferred `a = null; a = 5` uses. A repetition or `..rest` collects into a `vector<τ>`. So PEG
capture typing is a new *source* of the types loft already has; `match` also stays a `τ?` eliminator
(`(N-Match)` is unchanged — a `null` / `x` arm still discharges an optional).

---

## Deviations

**OPEN: 0.**

`D-types-36` (loft#2006) holds: the copy a `return` makes tests its source at every <!-- doc-lint: ok -->
root — a local, a field path, a call (bound first), an element or keyed read (re-read), a
read whose index calls (read once).  Its record is in [types-history.md](types-history.md).

## Conformance check (how we know a deviation is real)

Each deviation should have a falsifying program — the case where obeying the rule and
obeying the code disagree. Examples on record:

- **D1 (CLOSED):** the four `*_hint` side-channels (`lambda_hint` / `enum_hint` /
  `vector_hint` / `read_target_type`) are consolidated into one `Parser.expected` field with
  shape-dispatching reader methods — one `⇐` channel, not four. (#432's `vector_hint` was the
  symptom of the sprawl.)
- **D4 (CLOSED):** the cbor `read_value` cross-branch `arg` (`arg=bytes[i];
  arg=arg*256+…`) inferred `u8` and overflowed. `(I-Join)` now widens it; the falsifier
  graduated to `tests/scripts/433-ijoin-multiply-assigned.loft`.

When a deviation closes, its falsifying program graduates to `tests/scripts/` and the
entry here is deleted.
