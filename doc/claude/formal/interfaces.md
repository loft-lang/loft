<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/interfaces.md — semantics for interfaces & generics (strict)

**Catalogue:** @F25 (generics), @F26 (interfaces & bounds), @PLN89 (differential oracle).
Reference: [INTERFACES.md](../INTERFACES.md), [TYPING_RELATION.md](../TYPING_RELATION.md).

> **Rules then deviations** (see [README](README.md)). This is the relation for loft's
> **compile-time polymorphism**: an `interface` (a set of method signatures), **structural
> satisfaction** (a type meets an interface by having the methods — no `impl`), a **generic**
> function bounded by interfaces, and **monomorphization** (one specialised copy per concrete
> type). It is primarily a *static* area (extends [types.md](types.md)); dispatch is a call
> ([calls.md](calls.md)). Every rule is a **user-visible contract** verified on both backends.

## Notation

Uses [types.md](types.md)'s `Γ ⊢ e ⇒ τ` (e *has* type τ). An **interface** `I` is a finite set of
method signatures `fn m(self: Self, p̄) -> R`. A **type variable** `T` is a name bound by a
generic header; a **bound** `T: I₁ + … + Iₖ` constrains it. `C ⊨ I` reads "concrete type `C`
**satisfies** interface `I`". `[T ↦ C]` is the substitution of a concrete type for a type variable.

---

## Rules

### Interface declaration — method signatures and `fn` defaults, `self: Self`

```
  (G-Iface)   interface I [: J₁ + … + Jₘ] { fn m₁(self: Self, p̄₁) -> R₁  …  fn mₙ(self: Self, p̄ₙ) -> Rₙ }
              declares I as the union of its own members {m₁ … mₙ} and companions with the
              transitive closure of its superinterfaces J₁ … Jₘ (cycles and non-interface names
              are static errors).  Each member's first parameter is `self: Self` (or `self: const
              Self` / `self: &Self`; Self = the implementing type, filled in per instance).  A
              `fn` member is either a bare signature or carries a default `{ body }` (G-Default);
              a default on I overrides an inherited default of the same signature on any Jₖ, and
              `<T: I>` is strictly more specific than `<T: Jₖ>` in overload ranking (G-Select).
              Inherited members carry companion types (G-Companion), `-> &Self.R` place returns
              (binding.md (B-RefType-Return)), and `par` / combinator callers (concurrency.md
              (C-Shared), iteration.md (I-Filter), (I-Reduce)) identically to direct members.  A
              member requiring an operator is spelled as the signature-only `operator` definition
              that meets it (`<` ⟶ `operator compare(self: Self, other: Self) -> Ordering`,
              formal/operators.md (Op-Bound)); a `{ … }` body on an `operator` member is refused
              naming `fn`, and `op <tok>` is refused naming the `operator` spelling.

  (G-Default) a member `fn m(self: Self, p̄) -> R { body }` on interface I defines a DEFAULT
              template `m<Self: I>(self: Self, p̄) -> R { body }` typed at I's declaration against
              I's full member and companion list (independent of member order in I).
              · Inside `<T: … + I + …>`, a call to m specialises C's concrete m when C provides
                one, and specialises I's default template at C otherwise (G-Mono); if two bounds
                on T both supply an un-overridden default for m, instantiating at C is refused
                naming both interfaces.
              · At a concrete call `c.m(…)` or `m(c, …)`, each VISIBLE interface I (calls.md
                (F-Visible)) with C ⊨ I whose default m takes the arguments enters m's overload
                set at GENERIC rank (G-Select) — yielding to any concrete m on C, and refused as
                ambiguous when two unrelated visible interfaces tie.
```

**In words.** An interface is a named contract of method shapes — for example
`interface Ordered { operator compare(self: Self, other: Self) -> Ordering }`. `Self` stands for
whatever concrete type satisfies the interface. Plain `fn` members may also supply a default
`{ … }` body written in terms of `Self`'s other interface members; implementors inherit that
default automatically or override it by defining their own `fn m(self: C, …)` — including when
another default method in `I` calls `m` on `self`, which reaches `C`'s override in the specialised
copy. Operator requirements stay signature-only `operator` members (formal/operators.md
`(Op-Bound)`).

### Satisfaction — structural, at the use site

```
  (G-Sat)   C ⊨ I   iff at the point of use:
            · every bodyless member in I has a visible concrete definition on receiver C with
              signature [Self ↦ C](p̄ -> R); a parameter's `const` is part of p̄, so a
              definition taking plain what the member declares `const` does not meet it
              (binding.md (Const-Value): the generic body may hand it a `const` value), even
              where its body only reads — except a scalar or `text` parameter, which is a
              copy, and an `operator`'s operands, read-only however declared.  A struct
              enum's method meets it when every variant's implementation does;
            · every defaulted member in I that C ALSO defines matches [Self ↦ C](p̄ -> R);
            · every companion `type A` of I is bound by a concrete member C defines (G-Companion);
            · the call graph restricted to the defaulted members of I that C omits is ACYCLIC
              (satisfying I solely through mutually recursive defaults is a static error).
            No `impl` declaration is written or needed — having the methods IS satisfying.
  (G-Sat-Eq) every type satisfies `Equatable`: one with no `OpEq` of its own is compared by
            (E-Eq)'s content `==` in the monomorph, one with an `OpEq` by that.
  (G-Sat-Print) `Printable` is satisfied by exactly the types a format hole can render: every
            type (F-Render) formats (a scalar, `text`, a struct with no plain `fn to_text`, a
            tuple, an enum, a variant, a `vector`, a keyed collection) and any type with `operator
            to_text(self: C[, spec: text]) -> text`; the bound and the formatter ask the one
            predicate, so a type the bound admits always renders (a function value satisfies
            neither).  In the monomorph
            the mode is the spelling's (formatting.md (F-Mode)): DISPLAY (`"{x}"`, `x as text`)
            renders by the type's `operator to_text` where it has one, at every depth; DATA
            (`"{x:j}"`) by (F-Render), never the override — under both default and 32-bit
            integer/float widths (types.md (W-Name)).  A scalar, which takes no `:j` by name
            (F-Spec-Radix), is written in DATA as it is inside a list: a text and a character
            quoted and escaped.
```

**In words.** A type satisfies an interface when every required (bodyless) method exists for it with
the declared signature, any override of a defaulted method matches the interface's signature, and
un-overridden defaults do not form a cycle — loft reads the functions in scope with no `impl`
block. Symmetric defaults (`eq` calling `ne` and `ne` calling `eq`) are valid as long as `C`
implements at least one of them. Built-in types satisfy the stdlib interfaces (`Ordered`,
`Equatable`, `Addable`, `Numeric`, `Scalable`, `Printable`) through their existing operators.
Satisfaction is judged with the functions visible *where the generic is used*, not where the
interface was declared.

### Generic functions — a bounded type variable

```
  (G-Gen)   fn f<T>(x: …T…) -> …T…            introduces an UNBOUNDED type variable T.
            fn f<T: I₁ + … + Iₖ>(…)           bounds T: only a type C with C ⊨ Iⱼ for every j may
                                              instantiate f, and inside f the body may call exactly
                                              the methods the bounds Iⱼ provide on a T value.
            fn f<T>(h: hash<T[k]>)            REFUSED at the declaration, for every keyed former
                                              (hash, sorted, index, spatial, trie) in a parameter
                                              or the return: a key names a field, and T has none
                                              until it is instantiated.
            fn m<T>(self: vector<T>)          a method whose receiver is BUILT over T, keyed on the
                                              receiver's former; `self: T` itself is REFUSED at the
                                              declaration — a method is found on its receiver's
                                              type, and T is not one.

  (G-Gen-Scope)  a header's type variable is a NAME only inside the definition it heads:
            there the spelling means the variable before anything else the program declares;
            outside it the spelling means whatever the program declares.  The variable
            reserves no name, so a declaration spelled like it — of any kind, in any file,
            the stdlib's own `<K>` beside a REPL session's `enum K` — is neither refused nor
            mistaken for it.
```

**In words.** `fn total<T: Sizable>(xs: vector<T>) -> integer` is generic over any element type
that is `Sizable`; the body may call `.size()` on a `T` because the bound guarantees it. An
unbounded `<T>` may only move values around (store, pass, return) — with no bound there is no
method it is allowed to call on a `T`. Multiple bounds combine with `+`.

### Monomorphization — one specialised copy per concrete type, in the parser

```
  (G-Mono)   a call f(ā) with concrete argument types C̄ SPECIALISES f: the parser produces a
             per-C̄ copy of f with [T ↦ C] applied throughout (attribute, return, and body types;
             every CONSTANT derived from a type — a schema row, an element width, `type_of`,
             `field_value`, `type_name`, `for f in x#fields` unrolling, and the op a builtin
             lowers to; and every method call re-resolved to C's concrete function).
             A method template `x.m()` specialises the same way.  Inside another template the
             C̄ are that template's variables: the call names the instance at them, whichever
             spelling and bounds the two headers have, and each copy of the caller closes it.
             This happens ONCE, in
             the parser, before backend selection — so the interpreter and `--native` receive the
             SAME specialised IR.  There is NO runtime interface value and NO dynamic dispatch.
```

**In words.** When `total` is called with a `vector<Box>`, loft builds a `Box`-specialised copy of
`total` and dispatches `.size()` to `Box`'s concrete method. Because specialisation is a parser
step feeding one shared IR to both backends, generics behave identically under `--interpret` and
`--native` — the two cannot drift. This is static monomorphization, like Rust's, not a v-table.

### Generic types — an instance is an ordinary type

```
  (G-Type)   a struct or enum declared with type variables (`struct Grid<T> { … }`, `enum
             Slot<T> { … }`) is a TEMPLATE, never a type: `Grid<C₁ … Cₙ>` names an INSTANCE —
             an ordinary struct (enum) whose fields (variants) are the template's with every
             [Tᵢ ↦ Cᵢ] applied at once, laid out and behaving exactly as its hand-written twin.
             Inside a template, `Grid<T>` at the template's own variables is an OPEN instance:
             it has no layout, and each monomorph reads the instance its bindings close it to —
             its fields, its variants, its element width, the records it builds (G-Mono).
             A tuple of the template's variables (`vector<(T, U)>`) is an open instance of the
             anonymous tuple template, closed the same way to the tuple of their bindings.
             A literal takes its instance from the type expected of it (an annotation, a
             parameter, the field or the element it is written into, `τ?` as `τ`), or else
             binds each variable from the field values that name it; a
             variable bound nowhere — or only by `null` — is refused naming it.  A call binds a
             variable through an instance's arguments as through any other former, and through
             a callback's RETURN when no argument binds it earlier (`map_grid<T, U>(g, f: fn(T) ->
             U)` with `|t| { t.height }` is `U = integer`).
  (G-Regular) a template may name itself in its fields — an enum's are its variants' — only
             at its own variables, unchanged: `Tree<T>` inside `Tree<T>` (through a collection
             or a pointer) — `Bad<vector<T>>` inside `Bad<T>` has no finite set of instances
             and is refused at the declaration.
```

**In words.** `struct Grid<T> { w: integer, cells: vector<T> }` declares no type until it is
given arguments: `Grid<integer>` is a struct that answers exactly what `struct GridInteger { w:
integer, cells: vector<integer> }` would, on both backends, and `Grid<text>` is another.  A generic
function over `Grid<T>` sees the open instance `Grid<T>` while its body is typed, and each of its
instances reads its own `Grid<integer>`.  A generic enum's variants are its instance's (`Slot<integer>`
has its own `Full`).  A struct naming itself at other arguments would need `Bad<vector<vector<…>>>`
without end, so it is refused where it is declared rather than where it is first used.

### Satisfaction is checked at instantiation — a miss does not compile

```
  (G-Check)  at each instantiation f[T ↦ C], the checker verifies C ⊨ Iⱼ for every bound.  A
             missing method is a STATIC error — `'C' does not satisfy interface 'I': missing m` —
             and the program does NOT compile.  The check is at the USE, not the interface
             declaration (an unused interface constrains nothing).  A caller's own type
             variable is judged as any C is: `U ⊨ Iⱼ` where U's bounds give Iⱼ's methods, or
             where every type has them (`Equatable`), so an unbounded `<U>` may pass its values
             to `v.contains(x)` and not to a `T: Ordered` parameter.
```

**In words.** If you call a `T: Sizable` generic with a type lacking `size`, you get a compile
error naming the type, the interface, and the missing method — never a runtime failure. The check
fires where the generic is instantiated, so the same interface can be satisfied by different sets
of visible functions at different call sites.

```
  (G-Companion)  an interface may name a companion type: `type R` or `type R: J₁ + … + Jₖ` in its
             body, spelled `Self.R` in its own signatures and `T.R` on any header variable
             `<T: … + I + …>` in a generic's parameters, return type, and body (refused as
             ambiguous when two bounds on T both declare `type R`).  It is a type
             variable owned by the interface: inside a generic it dispatches through its bounds
             as `<T: J>` does, and at each instantiation it binds to the ONE concrete type the
             implementor's own signatures write where the interface writes `Self.R` — return and
             parameter positions alike, read for the type's shape, its deps stripped.  Two
             positions that name different types are a STATIC error, and so is a companion that
             does not satisfy every Jᵢ (G-Check, per monomorph).  A bound-less `type R` still
             binds; it authorises no method of its own.
```

**In words.** An interface can say "and the type my `open` returns" without naming it: `type
Rows: Cursor` plus `fn open(self: Self) -> Self.Rows`.  Each implementor answers it by its own
signature — `fn open(self: FileSource) -> FileRows` makes `FileRows` the companion — and a
generic holding one may call `Cursor`'s methods on it.  It is a compile-time name with no runtime
cost; the behaviour matrix is `tests/scripts/pln125-a2c-companion.loft`.

### Selection — a generic is a member of its name's overload set

```
  (G-Select)  a generic is a MEMBER of its name's overload set, beside concrete definitions,
              other generics and same-named methods, and the definition a call reaches is a
              function of the argument types alone:
              · a parameter naming a type variable ranks GENERIC where every variable binds
                and C ⊨ Iⱼ holds (asked without reporting) — worse than an exact, a widened or
                a nullable-discharging match, and INCOMPARABLE with an implicit conversion;
              · between two generics at one position, the one admitting strictly FEWER types
                is more specific: a pattern that is a substitution instance of the other's and
                not the reverse, a bound set that is a strict superset — the two orders must
                agree, or the pair is not ranked;
              · a call written inside a generic at its own type variable is decided again in
                each instance, with that instance's argument types — the call its concrete
                twin makes (G-Mono);
              · a decision by variant (a value held at an enum) reaches, for a variant only a
                generic takes, that generic's instance AT THE VARIANT.
              Two minimal members nothing ranks are refused naming both.
```

**In words.** `fn first<T>(v: vector<T>) -> T` beside `fn first(v: vector<integer>) -> integer` is
one name with two definitions: `first(ints)` reaches the concrete one, because a definition that
takes the argument as it is beats an instantiation, and `first(texts)` reaches the generic's
instance.  Where one definition needs a conversion (an enum into an `integer`) and another an
instantiation, nothing says which is more specific, so the call is refused naming both — a
refusal can be broadened later, a choice cannot.  `<T: A + B>` beats `<T: A>`, `vector<T>` beats
`T`; `<T: A>` against `<T: B>` at a type with both is refused.  A generic's body is typed once,
but a call in it that depends on the variable is decided per instance, so `wrap<U>` calling
`show(x)` reaches `show(x: Cat)` in the instance at `Cat`.

### Instances — a key of their own, naming the template and every bound type

```
  (G-Key)   a specialisation of the template g with its variables bound to τ₁ … τₙ — in the
            order the variables FIRST APPEAR in g's parameters — is keyed
                i_<LEN><τ₁#τ₂#…#τₙ>_<key of g>
            each τᵢ spelled by its full identity (a collection's element, an integer's width,
            a `τ?`'s nullability, a function type's signature, a library's type its library:
            `ma::Fill`).  One key per (template, bound types): two templates of one name, or
            one template at two types, are two keys — a name is unique only within its
            module, so a library's template adds its library (`…@ma`), and a program's template
            of a name the standard library has adds `@` alone (F-Std);
            an instance is never keyed as a METHOD on a bound type.
```

**In words.** `pair_up<K, V>` called at `(integer, text)` and at `(text, integer)` is two
functions, `i_12integer#text_n_pair_up` and `i_12text#integer_n_pair_up`; the template's own key
closes the name, so `f<T>(v: vector<T>)` and `f<T>(x: T)` bound at one type are two instances
too.  Two modules that each declare a `Fill` and sort a `vector<Fill>` mint
`i_16ma::Fill#integer_t_6vector_sort_by` and `i_16mb::Fill#integer_t_6vector_sort_by`, and two
modules' private `pick<T>` at
`integer` mint `i_10integer@ma_n_pick` and `i_10integer@mb_n_pick`; the program's own types and
templates, and the standard library's, keep their bare names.  Every reader of a key — the
emitter's identifier, the display name, the stack trace — goes through one decoder, so a new key
kind cannot be half-read.

### Scope — compile-time polymorphism only (decided boundaries)

```
  (G-Scope)  interfaces are COMPILE-TIME bounds, not runtime types.  Out of scope by design
             (each a decided edge, not a deviation): an interface-typed VALUE / variable
             (`x: I = …` — dynamic dispatch); a GENERIC method inside an interface; a FACTORY
             method (a `Self` return with no `self` parameter).
```

**In words.** You cannot store a value at its interface type and dispatch on it at runtime
(`x: Sizable = …` is rejected) — an interface only ever appears as a generic *bound* (or a
superinterface bound `interface Sub: Base`). Generic interface methods and no-`self` factory
methods are deliberately not in the language (see [INTERFACES.md § out of scope](../INTERFACES.md));
each is a decided boundary, so it belongs here as a scope rule, not as a deviation to close.

---

## Deviations

**OPEN: 0.**
The record, and every closed deviation, are in the companion
[interfaces-history.md](interfaces-history.md).

## Conformance

- **Declare, extend + structurally satisfy (`G-Iface` / `G-Sat`)** — `interface Sizable { fn size(self:
  Self) -> integer }` with `fn size(self: Box) -> integer` makes `Box ⊨ Sizable` — no `impl`;
  `interface Sub: Base₁ + Base₂` expands transitively onto required methods, operators, companions,
  default methods (sub-interface defaults overriding superinterface defaults), and `<T: Sub>` vs
  `<T: Base>` specificity (`loft-suite/rules/interfaces/G-Iface/`).
- **Structural `Printable` (`G-Sat-Print`)** — every scalar, `text`, struct without a plain
  `fn to_text`, tuple, enum, variant, `vector`, and 2-parameter `operator to_text(self, spec: text)`
  satisfies `Printable`, formatting via `(F-Render)` (`"{x}"`, `"{x:j}"`, `x as text`) unless
  overridden by `operator to_text`
  (`loft-suite/rules/interfaces/G-Sat-Print/`).
- **Companion types in generic signatures (`G-Companion`)** — `B.Item` parses and unifies across
  a generic's parameters (`x: B.Item`, `slot: &B.Item`, `xs: vector<B.Item>`, `opt: B.Item?`,
  including before `B` and under forward-declared or `+`-combined bounds), return type, overload
  ranking, and short-lambda hints (`loft-suite/rules/interfaces/G-Companion/`).
- **Reflection and `#fields` specialise per monomorph (`G-Mono`)** — `type_of`, `field_value`
  (single-position and path), `type_name`, and `for f in x#fields` inside `<T>` generics resolve
  against each monomorph's concrete type and refuse non-record / non-struct instantiations at
  compile time (`loft-suite/rules/interfaces/G-Mono/`).
- **Default `fn` bodies (`G-Default` / `G-Sat`)** — a defaulted `fn` member is checked at the
  interface declaration, satisfies `(G-Sat)` when omitted, yields to a concrete `fn` on `C` (both
  directly and when called from a sibling default), enters concrete `c.m(…)` / `m(c, …)` selection
  at `GENERIC` rank when `I` is visible (`@C98`), and refuses mutual-default cycles, conflicting
  diamond-bound defaults, and `{ … }` bodies on `operator` members
  (`loft-suite/rules/interfaces/G-Default/`).
- **An instance has a key of its own (`G-Key`)** — `an-instance-is-not-a-method-on-its-bound-type`,
  `a-generic-declares-several-type-variables` (two instances at swapped types),
  `a-narrower-pattern-is-the-more-specific-generic` (two templates at one type).
- **A generic in an overload set (`G-Select`)** — `a-template-takes-the-calls-no-concrete-member-of-its-set-takes`,
  `a-conversion-and-an-instantiation-are-not-ranked`, `a-generic-and-a-method-of-one-name-are-one-set`,
  `a-stronger-bound-is-the-more-specific-generic`, `two-bound-sets-neither-containing-the-other-are-not-ranked`,
  `a-narrower-pattern-is-the-more-specific-generic`, `two-patterns-neither-an-instance-are-not-ranked`,
  `a-set-called-inside-a-generic-is-decided-per-instance`,
  `a-set-member-reached-in-an-instance-returns-what-the-body-was-typed-with`,
  `a-concrete-set-is-not-called-at-a-type-variable`, `a-variant-decision-reaches-a-generic-at-the-variant`
  (`tests/scripts/`), and the `Disp-Match-Equiv` pair `tests/oracle/36-dispatch-set-with-a-generic*`.
- **A generic type's instance is its twin (`G-Type`)** — `a-literal-infers-its-instance-from-its-field-values`,
  `a-generic-function-takes-an-instance-of-a-generic-struct`, `a-generic-enum-is-an-enum-per-instance`,
  `a-generic-function-over-a-generic-enum-equals-its-twin`, `a-generic-struct-declares-several-type-variables`,
  `a-library-carries-generic-types-across-the-boundary`, `the-goal-program-of-flexible-generics`
  (`tests/scripts/`).
- **A template names itself regularly (`G-Regular`)** — `a-generic-struct-names-itself-regularly`,
  `a-generic-struct-that-names-itself-irregularly-is-refused`,
  `1928-a-generic-enum-that-names-itself-irregularly-is-refused` (`tests/scripts/`).
- **Bounded generic dispatch (`G-Gen` / `G-Mono`)** — `fn total<T: Sizable>(xs: vector<T>) ->
  integer { s=0; for x in xs { s += x.size() } s }` over `[Box{2,3}, Box{4,5}]` is `26`, identical
  on both backends.
- **Satisfaction failure is static (`G-Check`)** — calling a `T: Sizable` generic with a `struct
  Bare` lacking `size` fails to compile: `'Bare' does not satisfy interface 'Sizable': missing size`.
- **Satisfaction is per SIGNATURE, not per name (`G-Sat`)** — `(G-Sat)` judges against
  `[Self ↦ C](p̄ -> R)`, and the check asked `find_fn`, which takes a name and a receiver and no
  arity.  While no interface could declare one name twice that gap could not be reached; the
  moment `Subtractable` asked for a two-operand `OpMin`, a type providing only the UNARY one
  answered the name, satisfied the bound, and the monomorph called it with one operand too many
  and dropped the second — `diff(a, b)` computed `-a` on both backends with no diagnostic, which
  is loft#1274's defect at the satisfaction site.  The comparison is the VISIBLE parameter count
  on both sides (a struct return carries a hidden buffer an interface declaration does not), and
  the re-ask goes through `possible_with_signature`, the resolver monomorphisation already uses,
  so the two cannot disagree about which definition a signature names.  Oracle:
  `loft-suite/attic/scripts/1275-a-bound-offers-both-arities-of-minus.loft`.
- **The parameter LIST is part of the signature (`G-Sat`)** — a member of the right arity whose
  parameters are other types does not satisfy the bound: `operator minus(self: W, o: integer)`
  alone leaves `W` short of `Subtractable`, refused as *"'minus' takes 'integer' where the
  interface declares 'W'"*.  Each parameter is compared by its type definition after `[Self ↦ C]`; a
  nullable parameter takes its dense type, a variant and its enum take each other, and a
  parameter typed by the interface's own associated type, or by a type variable, asks nothing.
  Where the name carries an overload set, the member that takes the list is the one satisfying
  it and the one the monomorph binds (`Data::operator_member_with` answers both).  `==` is the
  content comparison for every type (`(G-Sat-Eq)`), as the concrete `a == b` is.  Oracle:
  `loft-suite/rules/interfaces/G-Sat/1818-a-bound-is-satisfied-only-by-a-member-that-takes-its-parameters.loft`.
- **The RETURN is part of the signature (`G-Sat`)** — `fn size(self: A) -> float` leaves `A` short
  of `interface Sz { fn size(self: Self) -> integer }`, refused as *"'size' returns 'float' but
  the interface declares 'integer'"*; the generic was typed with the interface's return and would
  read the member's answer as that type.  The return is compared as a parameter is, at every
  position of the type (a collection's element, a function type's signature), nullability
  peeled; a member returning nothing meets only a member declared to return nothing, and a
  member whose interface member returns nothing may return a value, which the generic discards.
  A return typed by the interface's associated type asks nothing.  Oracles:
  `loft-suite/attic/scripts/1927-a-member-returning-another-type-does-not-satisfy-a-bound.loft`,
  `loft-suite/attic/scripts/1927b-a-member-returning-the-declared-type-satisfies-a-bound.loft`.
- **A template member is not a concrete function (`G-Sat`)** — `operator plus<U>(self: W, o: U)`
  alone leaves `W` short of `Addable`, refused as *"'plus' is a template, and a bound takes a
  concrete 'plus' of its signature"*.  A concrete member of the set beside the template
  satisfies and is what the monomorph binds, in either declaration order.  At a CONCRETE site
  the operator reaches the template as its call spelling does, instantiated at the operand
  types (`F-Recv`).  Oracles: `loft-suite/rules/calls/F-Recv/1826-an-operator-reaches-a-template-member-as-its-call-does.loft`,
  `loft-suite/rules/interfaces/G-Sat/1826b-a-template-member-alone-does-not-satisfy-a-bound.loft`.
- **No dynamic dispatch (`G-Scope`)** — `x: Sizable = Box{…}` is rejected; an interface names a
  generic bound, never a variable's type.
- **A header binds its OWN variable (`G-Gen`)** — `fn one<T: HasSize1>(x: T)` beside
  `fn two<T: HasSize2>(x: T)`, where the two interfaces declare `sizer` with different
  signatures, compiles and each call resolves against its own bound.  The spelling is shared;
  the variable is not.  (Until 2026-09-02 one placeholder — and so one bound-method stub —
  stood for every `T` in the program, and the second header's calls were checked against the
  first's signatures; `D-gen-3`.)

D-op-1's falsifier applies: any program a monomorphized generic evaluates differently on the two
backends — or that one driver accepts and another rejects — is the definitional error this doc names.
