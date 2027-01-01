<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/matching.md — semantics for `match` (strict)

**Catalogue:** @F3 (enum/match core), @PLN89 (differential oracle).

> **Rules then deviations** (see [README](README.md)). This is the relation for the `match`
> expression — enum-variant dispatch with payload binding. It is the second control form
> [operational.md](operational.md) pins only half of (`if`, not `match`). It extends
> operational.md (control flow, expressions) and [heap.md](heap.md) (an enum value is a tagged
> heap value; a variant pattern reads its payload). Every rule is a **user-visible contract**
> verified on both backends.
>
> A `match`'s headline guarantee is **compile-time exhaustiveness**: a `match` that forgets a
> variant does not compile. That is a promise to the user, checked before the program runs.
>
> **@PLN35 extension (SHIPPED):** the § *Rules — PEG patterns* below adds sequence / alternation /
> optional / repetition / capture patterns, built in phases 1–7 + PC1–PC5 and verified on both backends. It generalises this
> exhaustiveness guarantee to `M-Total`, so the promise survives patterns that can *fail*.

## Notation

Uses [operational.md](operational.md)'s `⟨e, σ⟩ → ⟨e', σ'⟩`. An enum value `v` has a **variant
tag** and, for a struct-payload variant, named payload **fields**. A `match` is
`match e { pat₁ => b₁, …, patₙ => bₙ }`; a pattern is a unit variant `V`, a struct-payload
variant `V { f₁, … }`, or the wildcard `_`.

---

## Rules

### `match` is an expression that selects the first matching arm

```
  (M-Match)   ⟨match e { pat₁ => b₁, … }, σ⟩ → ⟨e', σ⟩          when e → e'   (scrutinee first)
              ⟨match v { pat₁ => b₁, … }, σ⟩ → ⟨bₖ[binds], σ⟩
                where k is the SMALLEST index whose patₖ matches v, and binds is patₖ's bindings.
  (M-Expr)    match is an EXPRESSION: every arm body bᵢ has the match's result type, and the
              selected arm's value is the whole match's value (feeds directly into `r = match …`).
  (M-Sep)     arms are separated by `,`.  The comma may be left out before the closing `}` and
              after an arm whose body is a block (`pat => { … }`), as in Rust; after an arm
              whose body is an expression it is required, whatever that expression contains.
```

**In words.** `match` first reduces the scrutinee to a value, then picks the **first** arm (top to
bottom) whose pattern matches, binds that pattern's variables, and evaluates its body — the body's
value **is** the match's value, so `r = match c { … }` is normal (verified: it returns `100`).
Only the selected arm runs.

### Patterns — unit, struct-payload with field binding, wildcard

```
  (M-Unit)     pattern V     matches an enum value whose variant is the unit variant V.
  (M-Variant)  pattern V { f₁, …, fₘ }  matches a value whose variant is V, BINDING each fⱼ to the
               corresponding payload field of v (by name), in scope for that arm's body.
  (M-Wild)     pattern _     matches ANY value; it is the catch-all.  It must be the LAST arm —
               an arm after `_` is a STATIC error (unreachable).  So is an arm after any
               unguarded arm that takes every value of the subject: a bare name, `x: _`, a
               struct pattern of only bindings, a tuple pattern of only `_` and bindings.  A
               rest-only slice `[..r]` takes every PRESENT vector: after it an arm is selected
               only by the absent subject of a `vector?`, so only one arm that takes absence
               (`null`, `_`, a name) may follow, as after a struct pattern over an `R?`.
```

**In words.** A unit variant (`Dot`) matches by tag alone; a struct-payload variant
(`Circle { r }`, `Box { w, h }`) matches by tag AND binds its payload fields by name into the
arm, so `Circle { r } => r * r` uses the matched value's `r` (verified: `25` for `r = 5`). The
wildcard `_` matches everything and is the default — it must come last, because any arm written
after it could never run (loft rejects that at compile time).

**A NULLABLE subject or element names the same variants.** `E?` is `E`'s layout with the
reserved discriminant 0 for absence (`layout.md` `(L-Null)` / `(L-Enum)`), so `V` and `V { f }`
are asked of a `vector<E?>` element exactly as of a dense one, and an ABSENT value matches no
variant arm — a variant is 1 or above. That is `(M-Unit)` / `(M-Variant)` read literally, and
it needs no null test of its own. What the compiler did instead was ask `Type::Enum` of the
WRAPPER: `[Id { x }]` over a `vector<Tok?>` was a parse error naming nothing, and the unit
spelling `[Id]` degraded into a bare-name BINDING that matched every element, absent ones
included (loft#1410 — `Parser::pattern_variant_enum` is the one home that answers this
question now).

```
  (M-Absent)   an ABSENT subject — of any kind: a scalar, a text, an enum, a record, a vector —
               matches a `null` arm and `_` (or a bare name) only, never a value pattern: no
               literal (`false` included), no variant, no struct pattern and no slice pattern
               (`[]` included: an absent vector is no empty one).  Where neither arm is written
               the match answers null, its type is `τ?`, and `(N-Store)` reports it at the slot
               it reaches.  A `null` arm tests absence and nothing else.  Below the arm `null`
               says the same of the value at its position (a field, a tuple element, a slice
               element).  Everywhere it may stand alone, in a group or as one alternative
               (`1 | null`, P-Alt), where it binds none of the names the others bind, and behind
               a name, which is `τ?` where its pattern lists `null`: `w: null`, `w: R | null`.
```

**In words.**  Absence is a value of its own, as `==` already says (`null == false` is
`false`, an absent vector does not equal `[]`).  One sentence then holds for every kind of
subject: `null` takes the absent one wherever it is written, `_` takes it when no `null` arm
did, and a match with neither says in its type that it can answer null — over a `boolean?`, an
`E?`, an `R?` and a `vector?` alike (@C210).

### Exhaustiveness is checked at compile time

```
  (M-Exhaust)  a match on an enum must cover EVERY variant — each variant by its own arm, or a
               trailing `_`.  A match missing a variant is a STATIC ERROR
               ("match on E is not exhaustive — missing: …"), NOT a runtime fault.
  (M-Bool)     a match on a BOOLEAN whose arms name `true` and `false`, each unguarded, is
               exhaustive the same way: no value falls through, so nothing about the match is
               nullable.  A guarded arm can fail and is not part of the domain.  A `boolean?`
               has a third value, which `(M-Absent)` gives to `null` or `_` alone.
```

**In words.** The compiler proves a `match` handles every case: if you add a variant to an enum,
every `match` that forgot it stops compiling with a precise "missing: …" message (verified). This
is the load-bearing guarantee — a `match` can never fall through to nothing at runtime, so there
is no "unmatched value" runtime error in loft's model; the exhaustiveness is discharged
statically, before the program runs.  Over a `τ?` the arms for every value of `τ` still leave
the absent one (`(M-Absent)`): that match answers null, and its type says so.

`(M-Bool)` is the same guarantee for the one scalar whose whole domain a match can spell.  It
was written after the compiler answered the other way: a wildcard-less scalar match carries a
typed-null fall-through for the value no arm matched, and a `match w { true => …, false => … }`
kept it — so its join read as nullable and `-> text { match w { … } }` warned
nullable-into-non-null on both backends, whatever the arms held, while the same choice
spelled as an `if` was quiet (loft#1343).  The last arm is the fallback now, as a trailing
`_` would be.

### The subject holds still while the arms are tested

```
  (M-Fixed)   while a match's arms are TESTED — every pattern test, binding and guard before
              the selected arm's body starts — the subject is not written.  A guard that can
              write it is a STATIC ERROR: one that assigns the subject or a place inside it,
              hands it (or a place inside it) to a `&` parameter, or hands it to a parameter
              its callee writes through.  The SELECTED arm's body may write the subject; the
              tests are over by then.
```

**In words.**  A reader of a `match` may assume the subject is tested and not modified: each
arm is tried against the value the match started with.  A guard that changes the subject makes
the remaining arms test something else — what they test then depends on how the match is
lowered — so the language refuses it, as rustc refuses a guard that mutably borrows its
scrutinee.  The cure is to move the change into the arm's body, or to test a copy.  The
subject is the place the match reads (a variable, or a field or element of one); a computed
subject is held in a temporary no guard can name.

### A match is lowered once per arm

```
  (M-Once)    a match is lowered ONCE PER ARM: each arm's pattern test, its bindings, its guard
              and its body appear once in the lowered program, so the lowered match grows
              linearly with its source.  A failed guard reaches the next arm through control
              flow — the guard is part of its own arm's condition, evaluated after the pattern
              test holds and the bindings are made (P-Guard) — never through a copy of the arms
              after it.
```

**In words.**  How big a `match` becomes after lowering is the user's cost: it is compile time,
code size and, under the interpreter, the stretch of code a dispatch walks.  A rule about the
lowering belongs here because the shortcut it excludes is the obvious one: placing the
remaining arms into a failed guard's else-branch as well as the arm's own.  That copy compounds
— every guard copies everything after it, copies included — so k guards make about 2^k copies
of the tail.  With the guard folded into its arm's condition (`if (cmp && { bindings; guard })
{ body } else rest`), the rest is written once, and a guard's failure is the ordinary
fall-through to the next arm.  The bindings still run once, and only after the pattern
test, because a `..rest` materialisation or a cursor advance cannot run twice.

---

## Rules — PEG patterns (@PLN35, SHIPPED)

> **@PLN35 · SHIPPED, with one exception named below.** Phases 1–7 + PC1–PC5 of the PEG
> match-pattern extension in [../plans/35-match-peg/](../plans/35-match-peg/) landed, and `P-Seq`, `P-Alt`, `P-Opt`, `P-Rep`,
> `P-Cap`, `P-Rest`, `P-Multi`, `P-Atomic` are verified passing on both backends via
> `tests/scripts/35*.loft` (worklist: [VERIFICATION.md § matching.md — PEG patterns](VERIFICATION.md)).
>
> ⚠ **`P-Anchor` and `P-Revert` are NOT among them** — they describe a memoising cursor that
> was never built, and the ops they name exist nowhere in `src/`.  The shipped design
> materialises an iterator subject into a vector instead (§ How it is built, below), and
> `(P-IterBound)` holds by bounding that materialise: past `max_lookahead` the pull stops with
> the defined error on both backends (guard: `tests/exit_codes.rs`
> `a_match_over_an_iterator_stops_at_max_lookahead`; D-match-6 in
> [matching-history.md](matching-history.md)).  A section banner covers the rules a reader
> then reads under it, so it names its exceptions.
> Overview + phase↔rule map: [../plans/35-match-peg/FORMAL-DESIGN.md](../plans/35-match-peg/FORMAL-DESIGN.md).

PEG patterns generalise a *point* pattern (unit/struct variant, `_`) to a **sequence** that may
branch (`|`), skip (`?`), repeat (`*`/`+`), and **capture** sub-results — over a vector/slice or an
iterator. The load-bearing constraint is that they must **preserve `M-Exhaust`**: a structural
pattern can *fail*, so totality is re-secured by requiring a total final arm (`M-Total`).

### The pattern-match relation

An input is walked by a **cursor** `κ = ⟨i, src⟩` — [iteration.md](iteration.md)'s iterator: an
index `i` into a source `src`, with `elem(src,i)` / `len(src)` **null past the end, never a fault**
(`I-Done`). The relation:

```
  ⟨pat, κ, σ⟩ ⇓ Match(binds, κ')     pat matches, consuming κ→κ', binding binds
  ⟨pat, κ, σ⟩ ⇓ Fail                  pat does not match — κ and σ UNCHANGED (P-Atomic / INV-Pure)
```

```
  (P-Point)  a unit variant V, struct variant V{f…}, plain struct S{f…}, literal, `_`, or bare
             binding is a POINT pattern over one value (today's M-Unit/M-Variant/M-Wild lifted into
             ⇓).  A struct / variant FIELD may itself be a pattern (nested) — the recursion this
             extension adds — whether the field holds its record inline or points at it
             (`reference<T>`): the pattern asks the record either way.  A library's struct is
             named as anywhere else (F-Surface): `lib::S { f… }` after a bare `use lib;`, or `S`
             once the name is imported; a bare `S` the file does not import names nothing.
  (P-Position) ONE READING AT EVERY POSITION.  A pattern over one value is read the same
             wherever it stands: an arm, a field of a struct or variant pattern, an element of a
             tuple pattern, an element of a slice pattern before or after the rest.  What a
             pattern means is fixed by its own text and the type of the value it is asked of,
             never by the position: `7 | 8` lists two alternatives (P-Alt), `7..9` is one value
             in that range (P-Range), `( … )` groups (G-Pat-Group), `name: p` captures (P-Cap).
             A NAME alone is read by its case, as everywhere in the language: a lower_case name
             binds the value, a CamelCase name is a variant or a struct, an UPPER_CASE name is
             the constant and the value is compared with it; a capitalised name that is none of
             these is refused, it never binds.  A slice pattern's rest is a `..` with a
             lower_case name or nothing behind it and no value before it; a `..` beside a value is
             a range, open on its other side where nothing stands (`[..3, x]` is two elements,
             `[.., 3]` a rest and one).  A sequence pattern, `[ … ]` over a vector or `(p, q)` over a tuple, stands
             below the arm as any other.  What a position cannot take is REFUSED there by name,
             never given another meaning: a name before one of an arm's LATER alternatives (it
             belongs before the first), and a name bound inside a pattern that is itself one of
             several alternatives below the arm.
  (P-Range)  a RANGE pattern over a SCALAR value v (integer, float, single or character):
             `a..=b` (inclusive) matches iff a ≤ v ≤ b; `a..b` (half-open) matches iff a ≤ v < b —
             the upper bound is EXCLUSIVE.  One end may be left open: `a..` matches iff a ≤ v, the
             largest value too, and `..b` / `..=b` iff v is present and v < b / v ≤ b.  No range
             matches null.  Ranges never make a scalar's arms total (M-Total).  A POINT pattern (one value, no extra cursor advance);
             Fail otherwise.  Verified both backends: `2..=5` matches 2 and 5; `2..5` excludes 5.
  (P-Seq)    ⟨[p₁ … pₙ], κ⟩: run p₁ from κ→κ₁, …, pₙ from κ_{n-1}→κₙ; ANY pᵢ ⇓ Fail ⟹ the whole
             sequence ⇓ Fail (κ unchanged).  binds = ⋃ᵢ binds_i.
  (P-Whole)  an ARM's sequence pattern must consume the WHOLE input (κ' = ⟨len(src),src⟩); a proper
             PREFIX ⇓ Fail for arm-selection UNLESS the sequence CONTAINS a rest, which absorbs
             whatever the fixed elements around it do not take (`P-Rest`'s `t` counts the ones
             AFTER it, so the rest need not be last).  (This is why `[a,b,c]` needs exact length
             today.)
  (P-Alt)    ⟨(a | b), κ⟩: try a from κ; if Match, that; else try b from the SAME κ.  Ordered choice
             — FIRST success wins; both Fail ⟹ Fail.
  (P-Opt)    ⟨(a)?, κ⟩: try a; on Match(bs,κ') that; on Fail ⟹ Match(bs↦null, κ) — succeeds with a's
             captures null, cursor UNMOVED.  (P-Opt never Fails.)
  (P-Rep)    ⟨(a)*, κ⟩: greedily match a from κ→κ₁→…; on the first Fail at κ_m ⟹ Match(collected, κ_m).
             `(a)+` = a then (a)*.  A separator `*(s)` is consumed between iterations, not captured.
             BOUNDED by len(src) for slices ⟹ terminates; for iterators, by `max_lookahead` (P-IterBound).
  (P-Cap)    ⟨name:p, κ⟩: run p; on Match(bs,κ') ⟹ Match(bs ∪ {name ↦ p's result}, κ').
             `name: a | b` names the value whichever alternative took it, at every position; where
             a later alternative has a name of its own, each names its own (`a: V | b: W`, both
             `τ?` by P-Alt-Diff).  A name over several variants is proof of none of them.
             A POINT pattern's result is the element it matched.  A GROUP's result is the
             sub-slice it consumed, src[i .. i'] for κ = ⟨i,src⟩ and κ' = ⟨i',src⟩, a FRESH
             vector exactly as (P-Rest) gives one (@C161): `g:(a b | c)` binds the branch
             taken; `g:(a)?` binds null where (P-Opt) took its empty branch, as it nulls every
             capture inside; `g:(a)*` binds what (P-Rep) collected — the a's, without the
             separators a `*(s)` consumed — which is what `(g: a)*` binds.
  (P-Rest)   ⟨..name, κ=⟨i,src⟩⟩ ⟹ Match({name ↦ a FRESH vector of src[i .. len−t]}, ⟨len−t, src⟩),
             t = fixed patterns after the rest (H-Alloc — a new store, independent of src).
             A slice holds AT MOST ONE rest: a second has no length of its own (the first takes
             every element the fixed ones leave), so it is a STATIC ERROR.
  (P-Rep-Scalar) a SCALAR repetition `xs:T*` names the vector's own element type T, so every
             element matches it and (P-Rep)'s greedy run would take all of them.  It is instead
             the slice's ONE rest, typed: `xs:T*` ≡ `..xs`, and `xs:T+` ≡ `..xs` with ≥ 1
             element.  Whatever follows it is (P-Rest)'s fixed tail, read from the END — a
             literal, `_`, a bare name, a variant: `[xs:integer*, last]` binds last = v[len−1].
  (P-Cursor) a match whose subject is a CURSOR — a struct whose first `vector` field is the source
             and whose integer `pos` field is the position — reads each slice pattern from κ =
             ⟨pos, source⟩ as a PREFIX (no `P-Whole`), and the arm that commits writes pos = i' of
             its κ'; a failed arm leaves pos unchanged (P-Atomic).  The cursor reading belongs to
             that match's PATTERNS: a `match` written in one of its guards or arm bodies is a
             match of its own, read by its own subject's kind.
  (P-Rule)   in a cursor match, a slice element `name: rule` — `rule` a function taking the cursor
             and answering `τ?` — runs once every element before it in the pattern matched: it
             sets pos to the position those elements reached, calls rule(cursor), and on an
             answer v ≠ null binds name ↦ v (at type τ) and reads the next element from the
             position the rule left; a null answer is Fail.  A rule is called only when its arm
             is tried, in arm order (P-Alt), and an arm that fails after a rule moved the cursor
             puts pos back where the match started (P-Atomic).  A GROUP quantifies one rule:
             `(x: rule)?` binds x : τ? — the answer, or null with pos unmoved; `(xs: rule)*`
             binds xs : vector<τ> — the rule run while it answers, each answer moved into xs, a
             separator `*(Sep)` consumed between two answers and given back when none follows;
             `+` asks for one answer.  An answer that consumed nothing ends a run without being
             taken, so a rule that can match empty cannot loop.
  (WF-Term)  a cycle of sub-rule calls that can run before ANY token is consumed — no fixed element
             before the call in its pattern, and no arm on the same cursor around its match that
             took one — is left recursion and a STATIC error.  A call after a consumed token
             breaks the cycle's danger: every round consumes, so the recursion is bounded by the
             source's length.
  (WF-Pure)  a sub-rule is PURE — it advances the cursor and builds what it answers, and reaches no
             I/O, host state or randomness — because an arm that fails after it ran is undone by
             resetting pos alone.  An impure sub-rule is a STATIC error.  So is a check that
             can halt it (`assert`, `!`, `panic`): a sub-rule runs whenever its arm is TRIED,
             on input the arm may then reject, where a check stating the arm's own premise
             is false.  Except a loop marker's (F-Decreases, F-Bound, @C203): it states a fact
             of the loop that ran, true or false on any input that loop runs on, so it fails
             only where that loop really made no progress.
  (P-Multi)  a MULTI-PATTERN arm `pat_a | pat_b => body` (or `pat_a, pat_b`, the same arm): try
             pat_a from ⟨0,v⟩ (whole-match); else pat_b; the FIRST whole-match commits.  (P-Alt at
             arm granularity — no new cursor work.)  P-Alt holds at EVERY pattern position: the
             arm, a tuple element, a field sub-pattern, a slice element.  Where the arm carries a
             guard, (P-Guard) decides which listed pattern commits: the first whose bindings
             also pass the guard (@C162).
  (P-Linear) ONE PATTERN BINDS A NAME ONCE.  A second binding of a name in the same pattern, at
             any depth and by any form — a field, a tuple or slice element, `n: pat`, `..rest`,
             the arm's own `w:` — is refused; two values are compared in a guard,
             `(a, b) if a == b`.  Each alternative of a `|` binds its names afresh, beside those
             bound before the alternation (P-Alt-Same); a guard is no part of the pattern, so a
             `match` in it binds its own.
  (P-Guard)  a GUARDED arm `pat if cond => body`: run `pat` from κ; on Match(binds,κ') evaluate
             `cond` under σ extended with `binds`.  cond true ⟹ the arm commits (Match(binds,κ'));
             cond false ⟹ the arm ⇓ Fail — exactly as if `pat` had not matched (P-Atomic keeps the
             provisional binds invisible) — and selection moves to the NEXT arm.  The guard is the
             only way an already-matched pattern can still reject its arm.  On a multi-pattern arm
             (P-Multi) the guard is asked of each listed pattern that matches, in order, under
             that pattern's own bindings: the first whose guard holds commits, and the arm fails
             only when none does — so `p_a | p_b if g` answers as the two arms `p_a if g` and
             `p_b if g` would, and the guard may run once per matching pattern.  An alternation
             NESTED in a pattern (a tuple element, a field sub-pattern, a slice element) has
             committed to its first match before the guard runs, and a guard that fails it fails
             the arm (@C162).
  (P-Atomic) ⟨pat,κ,σ⟩ ⇓ Fail ⟹ σ UNCHANGED, κ not advanced (INV-Pure).  Provisional captures from a
             failed attempt are NEVER observable — the arm body runs ONLY after a committed whole-match.
```

**The parentheses above are METANOTATION, and the concrete syntax has two spellings.**  `⟨(a)*⟩`
says *"a repetition of the pattern a"*; it does not say the source contains a `(`.  A VARIANT
element is written with the parens — `[ (x: Num)*, ..rest ]`, `[ (Kw { k })? ]` — and a SCALAR
element is written without them, as a bare capture with the suffix on the type:
`[ xs:integer* ]`.  There is no parenthesised scalar form and no bare variant form; each kind
takes exactly one of the two, and the wrong one is a parse error that reports `Expect token ,`
rather than naming the spelling.  Reading `(a)*` as literal syntax is what a first reader does —
it cost four wrong probes in the walk that added this note (QUALITY-history.md B8i) — so the two forms
are written out here beside the rule they instantiate.

**In words.** A pattern either matches — moving the cursor forward and binding names — or fails,
leaving everything exactly as it was. A sequence runs its parts in order and fails as a whole if any
part fails; an arm's sequence must line up with the *entire* input unless it ends in `..rest`.
Alternation tries its branches left to right and takes the first that works; an optional either
matches or quietly binds its captures to null without moving; a repetition matches greedily and
stops at the first failure, collecting what it got. Crucially, a *failed* attempt is invisible — no
half-bound name, no half-moved cursor leaks to the next arm (`P-Atomic`), which is what makes
backtracking safe.

### `M-Exhaust` generalises to `M-Total` (the invariant this extension must not break)

```
  (M-Total)  total(pat):
               total(_) = total(bare name) = true
               total(V) / total(V{f…}) = true  iff every field sub-pattern is total — at an
                     ARM's top, where V names the variant the arm covers.  At a FIELD position a
                     variant sub-pattern is NEVER total, one-variant enum included: it tests the
                     field, so `Node { l: Leaf, r: _ }` and `Wrap { o: Only { v } }` are not total;
                     a STRUCT sub-pattern is total iff its own field sub-patterns are.
               total(sequence | alternation-not-covering | optional-in-required-pos | repetition |
                     length-constrained slice | literal | range) = false
               total(pat if cond) = false — a GUARD can reject, so a guarded arm NEVER secures
                     totality, whatever its pattern.
             ENFORCEMENT splits on whether coverage is DECIDABLE:
               • ENUM subject — the variant set is finite + known, so coverage IS checked.  A variant
                 counts as covered by one TOTAL arm (bare `Variant`, `Variant { … }` whose field
                 sub-patterns are total, `_`), or by several unguarded arms that TOGETHER name every
                 value of the fields they test, each arm a row and each field a column as in the
                 TUPLE clause below: `Pin { c: Red }` with `Pin { c: Green }` covers `Pin`.  A guarded
                 arm covers nothing.  A variant left uncovered with no `_` is a STATIC ERROR
                 ("match on T is not exhaustive — missing: X; add the missing variants or a `_ =>`
                 wildcard"), which names the value where only a part of the variant is left out
                 (`missing: Pin { c: Green }`), and an arm naming something that is NOT a variant of the subject's enum
                 is a static error at the arm (M-Unit) rather than an arm that never fires.
               • SCALAR subject (a number, a character, a text, a boolean) — a constant takes only
                 itself, so a value no unguarded arm takes is a STATIC ERROR as well: a boolean is
                 covered by `true` with `false`, any other scalar needs a total final arm (`_`, a
                 bare name).  The message names what is missing and the two ways to say that nothing
                 is meant there: `_ => null` for an answer that may be absent, `_ => {}` for a
                 statement.
               • TUPLE subject — each unguarded pattern is a row and each position a column, an
                 element of a tuple inside it and a field of a variant likewise.  A position over an
                 enum or a boolean has a finite domain (with `null`, where it is nullable), so arms
                 that together name all of it leave nothing out: `(A, _)` with `(B, _)` covers an
                 `(E, integer)`.  A bare name takes every value its position can have, `x: A | B`
                 those two; a literal and a range secure nothing.  A value left out is a STATIC
                 ERROR that names it (`missing: (Green, false)`).
               • plain STRUCT subject — a column for each field the arms name, read as a tuple's.  Where
                 a value is left out the match "falls through" to null, never to a fault: it is `τ?`
                 by the @C80 spreadsheet model ([DESIGN_DECISIONS.md @C80](../DESIGN_DECISIONS.md))
                 and carries the `match-scalar-hole` advice, which names the value.
               • The ABSENT value of a nullable subject is none of these: with no `null` arm and no
                 total arm the match answers null for it and is `τ?` (`M-Absent`).
               • VECTOR subject — one slice arm is length-constrained, so it never covers every length
                 on its own; the ARMS do when, each with total element patterns and no guard, an exact
                 arm covers its length and a rest arm every length from its minimum, and no length is
                 left out: `[]` with `[x, ..rest]`, or `[] | [x] | [x, y, ..r]` as three arms.  The
                 last arm is then the fallback, as a `_` is, and the join is not nullable.  Otherwise
                 a total final arm (`_`, a bare name) is required, and its absence is a STATIC ERROR
                 ("a slice pattern can fail").
```

**In words.** For an ENUM subject this keeps loft's promise that a `match` never falls through to
nothing: the compiler requires the arms to cover every variant (a TOTAL arm names it, or arms that
test its enum and boolean fields name every value of them between them; a guarded arm does not count), or a final `_`; otherwise the program does not compile.

> ⚠ **A bare binding is an ELEMENT pattern, never an enum ARM.** `total(bare name) = true` above is
> about a POINT pattern inside a sequence — `[a, b] => a + b` binds two elements — and the ARM
> position has no such form: the grammar is `pattern ::= '_' | 'null' | literal | range |
> CamelIdent [ '{' field_bind '}' ]` (LOFT.md § Grammar), so `match c { A => 1, other => 2 }` does
> not bind `c` to `other`; `other` is read as a variant name and there is no variant of that name.
> An arm whose name resolves NOWHERE is a compile error, never a skipped arm: a misspelled or
> renamed variant would otherwise fall to `_` and answer the wildcard's value
> (`loft-suite/rules/matching/M-Unit/a-match-arm-names-a-variant-that-exists.loft`). For a
SCALAR or a TUPLE subject the same promise holds: every value has an arm, or a catch-all says what the
rest answers. Only over a plain struct may a match still select nothing, and it then yields **null**
(the @C80 model), which makes its result type nullable. For a pure-enum match, nothing changes from
`M-Exhaust`.

### Iterator inputs add the only new operational primitive

For a **vector/slice**, anchor/revert is just save/restore of `i` — pure
[operational.md](operational.md) assignment, **no new op**. For an **iterator** (a source that
cannot be re-indexed), a failed alternative must *replay* pulled items, so two ops are added — the
`Lexer::memory` + `links`-refcount model (`src/lexer.rs`):

```
  (P-Anchor)    OpMatchAnchor: push ⟨i, epoch⟩; while any anchor is live, next(it) APPENDS the pulled
                item to a memo buffer instead of discarding it.
  (P-Revert)    OpMatchRevert: pop the anchor, rewind i (replaying from the memo), drop bindings
                written after epoch.  The buffer clears when the anchor stack empties (refcount 0).
  (P-IterBound) a repetition over an iterator is bounded by `max_lookahead`; exceeding it is a
                DEFINED runtime error (never a hang) — preserving termination.
```

**How it is built.**  `(P-Anchor)` and `(P-Revert)` describe a memoising cursor, and the ops they
name were never built: the shipped design MATERIALISES the subject into a buffer and runs the
vector-match machinery over it.  For a source without side effects the two agree on every
observable — every item a revert would replay is in the buffer — and `(P-IterBound)` is enforced
by bounding that materialise (D-match-6).

A side-effecting pull (a generator that mutates external state per item) cannot be reverted;
matching over such a source is UB-by-contract (documented in [../CAVEATS.md](../CAVEATS.md)) — the
same assumption `Lexer` makes about its token stream.

Captures follow [types.md § Pattern captures](types.md) (no new type former — `τ` / `τ?` /
`vector<τ>` via the join) and [binding.md § Pattern captures](binding.md) (a single interior capture
is a view; `..rest` / repetition are fresh vectors); the pattern grammar + precedence are in
[grammar.md § Pattern-operator precedence](grammar.md).

---

## Deviations

OPEN: **0** — the closed entries, `D-match-1` to `-31`, are in
[matching-history.md](matching-history.md).  `scripts/pattern_matrix.py` is the instrument for
`(P-Position)`: every pattern form at every position, each cell held to what the form fixes.

P-Alt and P-Cap hold at every position, over literals and variants alike.  A capture of a whole tuple views its place
(P-Cap-View) for every subject: a record's, a struct field's, a vector element's, the match's
own copy of a call's answer, and a tuple variable held on the stack, which the capture is a
second name for.


A cursor match is `(P-Cursor)`; a sub-rule invocation is `(P-Rule)`, held well-formed by
`(WF-Term)` and `(WF-Pure)`.

- **PEG patterns are SHIPPED (@PLN35)** — the shipped implementation (phases 1–7 + PC1–PC5,
  [plans/35-match-peg](../plans/35-match-peg/)) conforms to the stated rules on both backends,
  bar the three rules the section banner names. Each rule is pinned by the @PLN89 oracle in
  [VERIFICATION.md § matching.md — PEG patterns](VERIFICATION.md); a conformance line is only as
  strong as the oracle under it.
- **Conformance is differential** — `match` dispatch is enforced across the two backends by the
  @PLN89 oracle (D-op-1): `20-nested-enum-match` and `07-enum-match-dispatch` carry struct-payload
  variants, recursive walks, and matches whose arms return different variants, precisely because
  the native tag dispatch + payload layout differ from the interpreter's. A divergence in which
  arm fires, or in a bound payload value, is caught there.
- **Exhaustiveness is a STATIC judgment** — so it also participates in the oracle's
  *driver-agreement* facet (D-op-2): `--dump` / `--interpret` / `--native` must agree that a
  non-exhaustive match is rejected.

## Conformance

- **The subject is evaluated once (`M-Match`)** — `match next(lx) { Num { v } => …, … }` calls
  `next` once: the variant tested and the payload bound are the same token's.  A subject that is
  a place (a variable, a field or element of one) is read in place; anything else is bound
  once.  Guard `loft-suite/rules/matching/M-Match/a-match-evaluates-its-subject-once.loft` c1–c10.
- **Arm selection + payload bind (`M-Variant`)** — `match Sh::Circle { r: 5 } { Dot => 0,
  Circle { r } => r*r }` is `25`.
- **Wildcard default (`M-Wild`)** — `match C::D { A => 1, _ => 0 }` is `0`; an arm after `_` is a
  compile error, and so is one after any unguarded arm that takes every value, over every subject
  kind.  Guards `loft-suite/rules/matching/M-Wild/an-arm-after-an-arm-that-takes-every-value-is-refused.loft`
  (thirteen refusals) and its runnable twin `an-arm-after-a-partial-catch-all-is-selected.loft`.
- **An arm names a real variant (`M-Unit`)** — `match c { Red => …, Grean => …, _ => … }` over
  `enum Colour { Red, Green, Blue }` does NOT compile ("'Grean' is not a variant of Colour"),
  whether or not a definition of that name exists elsewhere, and whether or not a `_` would have
  absorbed the subject.
- **A guard covers nothing (`M-Total`)** — `match c { A if x => 1, B => 2 }` over `enum C { A, B }`
  does not compile ("missing: A"), and `match c { _ if x => 1 }` does not compile ("missing: A, B");
  a false guard moves selection to the next arm with no binding left behind (`P-Guard`,
  `P-Atomic`).
- **The subject holds still while the arms are tested (`M-Fixed`)** — a guard that rebinds
  the subject through a `&`, hands it to a callee that writes it, writes a view a pattern bound,
  or writes the record a field subject reads is refused; a guard that reads the subject, a body
  that writes it after the tests, a nested match and a guard writing a copy are admitted
  (`loft-suite/rules/matching/M-Fixed/`, both files).
- **A match is lowered once per arm (`M-Once`)** — an eight-arm match lowers to eight subject
  tests whether 0 or 6 of its arms carry a guard (`tests/match_once.rs`, which reads 191 on the
  copying lowering `LOFT_NO_GUARD_ARM=1` builds), and the guarded arms answer what the rules
  say for a scalar, text, record and `..rest` binding and over every subject of the eight-arm
  match (`loft-suite/rules/matching/M-Once/a-guarded-arm-falls-to-the-next-arm-without-a-copy.loft`).
- **A scalar needs its catch-all (`M-Total`)** — `match n { 1 => 10, 2 => 20 }` does not compile;
  with `_ => null` it is an `integer?`.  `match b { true => 1 }` names the `false` it misses.
- **A tuple's hole is refused by name (`M-Total`)** — `match (x, y) { (A, A) => 1, (B, B) => 2 }`
  names `(A, B)`; `(A, _)`, `(B, true)` and `(B, false)` name every value and answer an `integer`.
- **A struct's hole is null, and named (`M-Total`)** — `match s { S { e: A } => 1 }` is an `integer?`
  and its advice names `S { e: B }`.
- **Slice arms covering every length (`M-Total`)** — `match v { [] => 0, [x, ..rest] => x +
  total(rest) }` compiles with no `_`; `[x, ..rest]` alone, `[]` with `[x, y, ..rest]`, a guard on
  the rest arm or a variant element pattern does not ("a slice pattern can fail").
- **Exhaustiveness (`M-Exhaust`)** — `match c { A => 1 }` over `enum C { A, B }` does NOT compile
  ("missing: B"); adding a `B => …` arm or a trailing `_` makes it compile.
- **As an expression (`M-Expr`)** — `r = match c { A => 100, B => 200 }` binds `r` to the arm's
  value (`100`).
- **A rest need not be last (`P-Rest`)** — `match v { [a, ..mid, z] => … }` over `[1,2,3,4,5]`
  binds `a=1`, `mid=[2,3,4]`, `z=5`; over `[1,2]` it MATCHES with `mid` empty; over `[1]` it does
  not match at all (`head + tail` is 2).  `mid` is a fresh vector, so mutating it leaves `v`
  untouched.  A tail element is any point pattern `(P-Point)` admits — a bare name, `_`, a
  literal, or a variant sub-pattern: `[Kw { word }, .., End { e }]` and `[1, .., 9]` both
  match (`D-match-4`, [matching-history.md](matching-history.md)).
- **A tuple element is a point pattern (`P-Point`)** — `match (a, b) { (Fire, Wall { status })
  => … }` tag-tests both positions and binds `status` as a view of `b`'s payload; a swapped
  pair falls to `_`, and `(Bogus, _)` over an enum element is a compile error naming the enum
  (`D-match-5`, [matching-history.md](matching-history.md)).

D-op-1's falsifier applies: any program where the interpreter and `--native` disagree on which
arm a `match` selects, on a bound payload value, or on whether a match is exhaustive is the
definitional error this doc names.
